//! Event-driven display controls. Input forwarding never waits on Android display calls.
#[path = "power_guard.rs"]
mod guard;
use speedbackup_native_rs::{
    inotify_add_watch, inotify_init1, poll, PollFd, IN_ATTRIB, IN_CLOEXEC, IN_CREATE,
    IN_DELETE_SELF, IN_IGNORED, IN_MOVED_TO, IN_MOVE_SELF, IN_NONBLOCK, O_NOFOLLOW_NATIVE, POLLIN,
};
use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use std::sync::mpsc;
use std::time::Instant;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Key {
    Short,
    Up,
    Down,
    Unavailable,
}

const DOWN: u8 = 1 << 2;
const UP: u8 = 1 << 3;
// Linux arm64 input_event is two 64-bit time fields followed by type/code/value.
fn press(event: &[u8]) -> Option<Key> {
    if event.len() != 24 || event[16..18] != 1u16.to_ne_bytes() || event[20..] != 1i32.to_ne_bytes()
    {
        return None;
    }
    match u16::from_ne_bytes([event[18], event[19]]) {
        115 => Some(Key::Up),
        114 => Some(Key::Down),
        _ => None,
    }
}

fn volume_device(path: &Path) -> Option<(File, u8)> {
    extern "C" {
        fn ioctl(fd: i32, request: std::ffi::c_ulong, argp: *mut std::ffi::c_void) -> i32;
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(IN_NONBLOCK | IN_CLOEXEC | O_NOFOLLOW_NATIVE)
        .open(path)
        .ok()?;
    if !file.metadata().ok()?.file_type().is_char_device() || guard::virtual_keypad(&file) {
        return None;
    }
    let mut keys = [0u8; 96];
    // EVIOCGBIT(EV_KEY, 96), including devices implementing only one direction.
    if unsafe { ioctl(file.as_raw_fd(), 0x80604521, keys.as_mut_ptr().cast()) } < 15 {
        return None;
    }
    let mask = keys[14] & (UP | DOWN);
    if mask == 0 {
        return None;
    }
    // Ask evdev to filter at the source. Older kernels may lack EVIOCSMASK.
    #[repr(C)]
    struct Mask {
        kind: u32,
        bytes: u32,
        ptr: u64,
    }
    keys.fill(0);
    keys[14] = mask;
    let mut filter = Mask {
        kind: 1,
        bytes: 96,
        ptr: keys.as_ptr() as u64,
    };
    unsafe {
        ioctl(
            file.as_raw_fd(),
            0x40104593,
            std::ptr::from_mut(&mut filter).cast(),
        );
    }
    Some((file, mask))
}

struct Monitor {
    changes: File,
    state_watch: i32,
    power_toggle: bool,
    proxy: Option<guard::Proxy>,
    devices: Vec<File>,
    polls: Vec<PollFd>,
}
fn interest(file: &File) -> PollFd {
    PollFd {
        fd: file.as_raw_fd(),
        events: POLLIN,
        revents: 0,
    }
}
impl Monitor {
    fn open(state: &Path, proxy: Option<guard::Proxy>, power_toggle: bool) -> io::Result<Self> {
        let fd = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let changes = unsafe { File::from_raw_fd(fd) };
        let marker = CString::new(state.as_os_str().as_encoded_bytes())?;
        let state_watch =
            unsafe { inotify_add_watch(fd, marker.as_ptr(), IN_DELETE_SELF | IN_MOVE_SELF) };
        const DELETE: u32 = 0x200;
        const MOVED_FROM: u32 = 0x40;
        if state_watch < 0
            || unsafe {
                inotify_add_watch(
                    fd,
                    c"/dev/input".as_ptr(),
                    IN_CREATE
                        | IN_MOVED_TO
                        | IN_ATTRIB
                        | DELETE
                        | MOVED_FROM
                        | IN_DELETE_SELF
                        | IN_MOVE_SELF,
                )
            } < 0
        {
            return Err(io::Error::last_os_error());
        }
        let mut watcher = Self {
            changes,
            state_watch,
            power_toggle,
            proxy,
            devices: Vec::new(),
            polls: Vec::new(),
        };
        watcher.scan()?;
        if watcher.devices.is_empty() {
            return Err(io::Error::other(if power_toggle {
                "power key unavailable"
            } else {
                "volume up unavailable"
            }));
        }
        Ok(watcher)
    }
    fn scan(&mut self) -> io::Result<()> {
        self.devices.clear();
        self.polls.clear();
        self.polls.push(interest(&self.changes));
        let mut supported = 0;
        let mut grabbed = None;
        if let Some(p) = &self.proxy {
            grabbed = Some(p.input.metadata()?.rdev());
            supported |= p.mask;
            self.polls.push(interest(&p.input));
            self.devices.push(p.input.try_clone()?);
        }
        for e in fs::read_dir("/dev/input")? {
            let entry = e?;
            let name = entry.file_name();
            let Some(id) = name.as_encoded_bytes().strip_prefix(b"event") else {
                continue;
            };
            if id.is_empty() || !id.iter().all(u8::is_ascii_digit) {
                continue;
            }
            // EVIOCSMASK is per open file description. Never apply it to the grab.
            if grabbed.is_some() && entry.metadata().ok().map(|m| m.rdev()) == grabbed {
                continue;
            }
            if let Some((file, mask)) = volume_device(&entry.path()) {
                supported |= mask;
                self.polls.push(interest(&file));
                self.devices.push(file);
            }
        }
        if self.power_toggle {
            if self.proxy.is_none() {
                self.suspend();
            }
        } else if supported & UP == 0 {
            self.suspend();
        }
        Ok(())
    }
    // Never arm volume-down by itself. Keep inotify alive while nodes are
    // renumbered, and remove failed descriptors before blocking again.
    fn suspend(&mut self) {
        self.proxy.take();
        self.devices.clear();
        self.polls.truncate(1);
    }
    fn next(&mut self) -> io::Result<Option<Key>> {
        loop {
            let timeout = self.proxy.as_ref().map_or(-1, guard::Proxy::timeout);
            if unsafe { poll(self.polls.as_mut_ptr(), self.polls.len() as _, timeout) } < 0 {
                let e = io::Error::last_os_error();
                if e.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(e);
            }
            if let Some(p) = &mut self.proxy {
                p.timer()?;
            }
            if self.polls[0].revents != 0 {
                let mut b = [0u8; 4096];
                let n = self.changes.read(&mut b)?;
                let mut records = &b[..n];
                while records.len() >= 16 {
                    let i = |p| {
                        u32::from_ne_bytes([
                            records[p],
                            records[p + 1],
                            records[p + 2],
                            records[p + 3],
                        ])
                    };
                    if i(0) as i32 == self.state_watch {
                        return Ok(None);
                    }
                    if i(4) & (IN_IGNORED | IN_DELETE_SELF | IN_MOVE_SELF) != 0 {
                        return Err(io::Error::other("input directory gone"));
                    }
                    records = records
                        .get(16 + i(12) as usize..)
                        .ok_or_else(|| io::Error::other("invalid watch frame"))?;
                }
                let was_armed = !self.devices.is_empty();
                self.scan()?;
                if was_armed && self.devices.is_empty() {
                    return Ok(Some(Key::Unavailable));
                }
                continue;
            }
            let mut pressed = None;
            for (index, (fd, file)) in self.polls[1..].iter().zip(&mut self.devices).enumerate() {
                if fd.revents == 0 {
                    continue;
                }
                if fd.revents != POLLIN {
                    self.suspend();
                    return Ok(Some(Key::Unavailable));
                }
                let mut buf = [0u8; 24 * 32];
                match file.read(&mut buf) {
                    Ok(n) if n > 0 && n % 24 == 0 => {
                        for frame in buf[..n].chunks_exact(24) {
                            if let Some(proxy) = &mut self.proxy {
                                if proxy.frame(frame, index == 0)? {
                                    pressed = Some(Key::Short);
                                }
                            }
                            if !self.power_toggle {
                                if let Some(k) = press(frame) {
                                    pressed = Some(k);
                                }
                            }
                        }
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) =>
                    {
                        continue
                    }
                    Err(e) if e.raw_os_error() == Some(19) => {
                        self.suspend();
                        return Ok(Some(Key::Unavailable));
                    }
                    Ok(0) => {
                        self.suspend();
                        return Ok(Some(Key::Unavailable));
                    }
                    Err(e) => return Err(e),
                    _ => return Err(io::Error::other("invalid volume frame")),
                }
            }
            if pressed.is_some() {
                return Ok(pressed);
            }
        }
    }
}
fn log(path: &str, offset: i64, text: &str) {
    if path.is_empty() || path == "/dev/null" {
        return;
    }
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let t = (t + offset).rem_euclid(86400);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let line = format!(
            "[{:02}:{:02}:{:02}] {text}\n",
            t / 3600,
            t / 60 % 60,
            t % 60
        );
        let _ = f.write_all(line.as_bytes());
    }
}

fn dim_confirmed(mut input: impl Read) -> bool {
    let mut byte = [0];
    input.read_exact(&mut byte).is_ok() && byte == [b'D']
}

#[test]
fn require_positive_dim_ack() {
    assert!(dim_confirmed(&b"D"[..]));
    assert!(!dim_confirmed(&b""[..]));
    assert!(!dim_confirmed(&b"X"[..]));
}

// Mirror the daemon's single-panel observation.
fn panel_lit() -> Option<bool> {
    let mut found = None;
    for entry in fs::read_dir("/sys/class/drm").ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let Some((card, port)) = name.to_str()?.strip_prefix("card").and_then(|s| s.split_once("-DSI-")) else {continue};
        if card.parse::<u32>().is_err() || port.parse::<u32>().is_err() {continue}
        if found.is_some() {return None}
        found = Some(match fs::read_to_string(entry.path().join("dpms")).ok()?.trim() {
            "On" => true, "Off" => false, _ => return None,
        });
    }
    found
}

fn recover_toggle(want_lit: bool, read: impl Fn() -> Option<bool>, wake: impl FnOnce() -> bool) -> Option<bool> {
    if read() == Some(want_lit) {return Some(want_lit)}
    // Never repeat an ambiguous blank. A confirmed wake is a safe baseline.
    if wake() && read() != Some(false) {Some(true)} else {None}
}

#[test]
fn late_display_receipt_preserves_toggle_ownership() {
    for lit in [true, false] {
        assert_eq!(recover_toggle(lit, || Some(lit), || panic!("duplicate")), Some(lit));
    }
    assert_eq!(recover_toggle(false, || Some(true), || true), Some(true));
    assert_eq!(recover_toggle(true, || Some(false), || true), None);
    assert_eq!(recover_toggle(true, || None, || false), None);
    assert_eq!(recover_toggle(false, || None, || true), Some(true));
}

pub fn run(args: &[String]) -> i32 {
    let [state, mode, _classpath, app, _base, main_log, offset, options @ ..] = args else {
        return 2;
    };
    let offset = offset
        .parse()
        .ok()
        .filter(|n: &i64| n.abs_diff(0) <= 86400)
        .unwrap_or(0);
    let path = Path::new(state);
    let Ok(marker) = path.symlink_metadata() else {
        return 1;
    };
    if !marker.is_file() || !Path::new(app).is_absolute() {
        return 2;
    }
    let active = || {
        path.symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.dev() == marker.dev() && m.ino() == marker.ino())
    };
    let task = match options.first().map(String::as_str) {
        Some("backup") => "backup",
        Some("restore") => "restore",
        _ => "generic",
    };
    let handshake = options.get(2).is_some_and(|v| v == "sync");
    let requested = options.get(1).is_some_and(|v| v == "power");
    let proxy = if mode != "2" {
        match guard::Proxy::open() {
            Ok(p) => {
                log(
                    main_log,
                    offset,
                    if requested {
                        "POWER_KEY_TOGGLE armed"
                    } else {
                        "POWER_KEY_GUARD armed"
                    },
                );
                Some(p)
            }
            Err(e) => {
                log(
                    main_log,
                    offset,
                    &format!("POWER_KEY_GUARD fallback reason={e}"),
                );
                None
            }
        }
    } else {
        None
    };
    let power_toggle = requested && proxy.is_some();
    let mut monitor = match Monitor::open(path, proxy, power_toggle) {
        Ok(m) => m,
        Err(e) => {
            log(
                main_log,
                offset,
                &format!("DISPLAY_VOLUME_WATCH_SKIP error={e}"),
            );
            return 1;
        }
    };
    let count = monitor.devices.len();
    let (tx, rx) = mpsc::channel();
    // A blocked Binder/display operation must never hold up power or volume forwarding.
    if std::thread::Builder::new()
        .name("display-input".into())
        .spawn(move || loop {
            let result = monitor.next();
            let done = !matches!(result, Ok(Some(_)));
            if tx.send(result).is_err() || done {
                break;
            }
        })
        .is_err()
    {
        return 1;
    }
    if !active()
        || io::stdout()
            .write_all(if handshake && !power_toggle {
                b"V\n"
            } else {
                b"1\n"
            })
            .is_err()
    {
        return 1;
    }
    log(
        main_log,
        offset,
        &format!(
            "DISPLAY_VOLUME_WATCH_START backend=rust control={} devices={} displayMode={mode}",
            if power_toggle { "power" } else { "volume" },
            count
        ),
    );
    // Keep forwarding physical input, but serialize pending toggles after initial dim.
    if handshake {
        let mut ack = PollFd {
            fd: 0,
            events: POLLIN,
            revents: 0,
        };
        if unsafe { poll(&mut ack, 1, 8000) } != 1 || !dim_confirmed(io::stdin().lock()) {
            return 1;
        }
    }
    let mut wake = guard::Wake::default();
    wake.dark = mode != "2";
    wake.power_toggle = power_toggle;
    while active() {
        let event = rx
            .recv()
            .unwrap_or_else(|_| Err(io::Error::other("input worker lost")));
        if !active() {
            break;
        }
        // EOF hands the single wake attempt to the owner, including its
        // bounded fallback. Exit first so the keypad grab is released.
        if event.is_err() || matches!(event, Ok(Some(Key::Unavailable))) {
            log(main_log, offset, "DISPLAY_VOLUME_WATCH_STOP reason=input_unavailable");
            return 1;
        }
        let mut want_lit = true;
        if let Ok(Some(key)) = &event {
            let Some(lit) = wake.key(*key, Instant::now()) else {
                continue;
            };
            want_lit = lit;
            if !power_toggle && *key == Key::Short && !wake.dark {
                let _ = writeln!(io::stdout(), "P{task}");
                continue;
            }
        }
        let (action, button, value) = match &event {
            Ok(Some(Key::Short)) if power_toggle && !want_lit => {
                ("display_off", "power-short", mode.as_str())
            }
            Ok(Some(Key::Short)) => ("screen_on", "power-short", "2"),
            Ok(Some(Key::Up)) => ("screen_on", "vol+", "2"),
            Ok(Some(Key::Down)) => ("display_off", "vol-", mode.as_str()),
            Ok(Some(Key::Unavailable)) => ("screen_on", "input_unavailable", "2"),
            Ok(None) => break,
            Err(e) => {
                log(
                    main_log,
                    offset,
                    &format!("DISPLAY_VOLUME_WATCH_STOP error={e}"),
                );
                ("screen_on", "unavailable", "2")
            }
        };
        let started = Instant::now();
        let reply = crate::unixsock::root_daemon_client::display_toggle(value);
        let uncertain = matches!(&reply, Err(e) if e.kind() == io::ErrorKind::TimedOut);
        let rc = reply.unwrap_or_else(|e| {
            log(
                main_log,
                offset,
                &format!("DISPLAY_DAEMON_ERROR kind={:?}", e.kind()),
            );
            1
        });
        log(main_log, offset, &format!(
            "DISPLAY_VOLUME_EVENT action={action} input={button} displayRc={rc} backend=daemon elapsedUs={}",
            started.elapsed().as_micros()
        ));
        if !active() {break}
        let lit = if rc == 0 {
            value == "2"
        } else if uncertain || rc == 125 {
            let Some(lit) = recover_toggle(value == "2", panel_lit, || {
                active() && matches!(crate::unixsock::root_daemon_client::display_power("2"), Ok(0))
            }) else {
                return 1;
            };
            log(main_log, offset, &format!("DISPLAY_TOGGLE_RECOVERED lit={lit} input={button}"));
            lit
        } else {
            return 1;
        };
        wake.dark = !lit;
        if !power_toggle && matches!(event, Ok(Some(Key::Short))) {
            let _ = writeln!(io::stdout(), "P{task}");
        }
        let _ = io::stdout().write_all(if lit { b"L\n" } else { b"D\n" });
    }
    log(
        main_log,
        offset,
        "DISPLAY_VOLUME_WATCH_STOP reason=state_removed",
    );
    0
}
#[test]
fn volume_press_only() {
    let mut event = [0u8; 24];
    event[16] = 1;
    event[18] = 115;
    event[20] = 1;
    assert_eq!(press(&event), Some(Key::Up));
    event[18] = 114;
    assert_eq!(press(&event), Some(Key::Down));
    for i in [0, 2, 3] {
        event[20] = i;
        assert_eq!(press(&event), None);
    }
    event[20] = 1;
    event[16] = 3;
    assert_eq!(press(&event), None);
    event[16] = 1;
    event[18] = 116;
    assert_eq!(press(&event), None);
    assert_eq!(press(&event[..23]), None);
}

#[test]
fn detached_listener_still_observes_cancellation() -> io::Result<()> {
    use std::os::{fd::OwnedFd, unix::net::UnixStream};
    let (change, mut cancel) = UnixStream::pair()?;
    let changes = File::from(OwnedFd::from(change));
    let (input, writer) = UnixStream::pair()?;
    let device = File::from(OwnedFd::from(input));
    let polls = vec![interest(&changes), interest(&device)];
    let mut m = Monitor {
        changes,
        state_watch: 17,
        power_toggle: false,
        proxy: None,
        devices: vec![device],
        polls,
    };
    drop(writer);
    assert_eq!(m.next()?, Some(Key::Unavailable));
    assert!(m.devices.is_empty());
    assert_eq!(m.polls.len(), 1);
    let mut marker = [0; 16];
    marker[..4].copy_from_slice(&17i32.to_ne_bytes());
    cancel.write_all(&marker)?;
    assert_eq!(m.next()?, None);
    Ok(())
}
