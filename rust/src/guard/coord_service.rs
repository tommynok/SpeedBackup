//! One root-only coordinator per private run. Clients never replay a submitted
//! request. Binder callbacks from Android events run on the originating thread.
use super::*;
use std::os::unix::process::CommandExt;
use std::{
    cell::RefCell,
    io::{BufRead, BufReader},
    net::Shutdown,
    os::unix::{fs::FileTypeExt, net::UnixListener},
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    thread,
};
const LIMIT: usize = 4 * 1024 * 1024;
static FACTS_STREAM: Mutex<Option<UnixStream>> = Mutex::new(None);

pub(super) fn streaming() -> bool {
    ROOT.get().is_some_and(|p| p != "stale-recovery") && CALLBACK.with(|c| c.borrow().is_none())
}

// Captured after cg-owner has bound its listener, before g accepts
// requests. Never learn a replacement endpoint from a later batch.
static BOUND: OnceLock<(u64, u64)> = OnceLock::new();
pub(super) fn bound_socket() -> Option<(u64, u64)> {
    let m = fs::symlink_metadata(endpoint().ok()?).ok()?;
    (m.file_type().is_socket() && m.uid() == 0).then_some((m.dev(), m.ino()))
}
pub(super) fn binding() -> Option<(u64, u64)> {
    BOUND.get().copied().filter(|id| Some(*id) == bound_socket())
}
static ROOT: OnceLock<String> = OnceLock::new();
static PEER: OnceLock<(i32, i64)> = OnceLock::new();
static OWNER: OnceLock<(i32, i64)> = OnceLock::new();
static STOP: AtomicBool = AtomicBool::new(false);
thread_local! { static CALLBACK:RefCell<Option<UnixStream>>=const { RefCell::new(None) }; }
pub(super) fn run_dir() -> PathBuf {
    std::env::var_os("SPEEDBACKUP_RUN_TMPDIR")
        .unwrap_or_default()
        .into()
}
fn checked() -> io::Result<PathBuf> {
    checked_dir(run_dir())
}
// The controller passes the task environment to children only. Verify
// both live endpoints of that explicit run without bootstrapping a new host.
pub(crate) fn reuse_integrity(run: &Path) -> Out {
    let dir = checked_dir(run.to_path_buf())?;
    let mut idle = Vec::new();
    let mut host = None;
    let rc = crate::unixsock::root_daemon_client::checked_control(
        dir.join("cg.sock").to_str().ok_or_else(invalid)?, "REUSE_CHECK", &mut idle,
        |s| {
            host = crate::cgfreezer::root_peer_pid(s.as_raw_fd())
                .filter(|pid| *pid > 1)
                .map(|pid| (pid, proc_birth(pid)))
                .filter(|(_, birth)| *birth > 0);
            host.is_some()
        },
    );
    require(rc == 0 && idle == b"CGFREEZER_IDLE ok=true\n")?;
    let (expected, birth) = host.ok_or_else(invalid)?;
    let until = Instant::now() + Duration::from_secs(5);
    let (s, pid) = connect(&dir.join("g"), 1000)?;
    require(pid == expected && proc_birth(pid) == birth)?;
    let raw = exchange_until(s, br#"["rust","cgroupFreezeIntegrity"]"#, until)?;
    require(raw == format!("CGROUP_INTEGRITY_OK session={pid}-{birth}\n")
        && proc_birth(pid) == birth)?;
    Ok(raw)
}
fn checked_dir(d: PathBuf) -> io::Result<PathBuf> {
    let m = d.symlink_metadata()?;
    require(
        d.is_absolute()
            && m.is_dir()
            && m.uid() == 0
            && m.mode() & 0o077 == 0
            && speedbackup_native_rs::host_identity(&d)?,
    )?;
    Ok(d)
}
pub(super) fn endpoint() -> Out {
    let d = run_dir();
    let p = std::env::var_os("SPEEDBACKUP_CGROUP_FREEZER_SOCKET")
        .map(PathBuf::from)
        .unwrap_or_else(|| d.join("cg.sock"));
    require(p == d.join("cg.sock") || p == d.join("c"))?;
    p.to_str().map(str::to_owned).ok_or_else(invalid)
}
fn connect(p: &Path, ms: u64) -> io::Result<(UnixStream, i32)> {
    let s = crate::unixsock::connect_unix_socket_timeout(
        p.to_str().ok_or_else(invalid)?,
        Some(Duration::from_millis(ms)),
    )?;
    let pid = crate::cgfreezer::root_peer_pid(s.as_raw_fd())
        .filter(|p| *p > 1)
        .ok_or_else(invalid)?;
    Ok((s, pid))
}
fn cg(raw: &[u8], ms: u64) -> Out {
    require(raw.len() <= 240 * 1024 && !raw.contains(&0))?;
    let reply = super::super::local_core::call(
        &endpoint()?,
        raw,
        Instant::now() + Duration::from_millis(ms),
    )?;
    Ok(String::from_utf8(reply)
        .map_err(|_| invalid())?
        .trim()
        .to_owned())
}
pub(super) fn native(command: &str, ms: u64) -> Out {
    require(!command.contains(['\r', '\n', '\0']) && command.len() < 4095)?;
    cg(format!("{command}\n").as_bytes(), ms)
}
fn encoded(op: &str, rows: &[Entry]) -> Out {
    let mut s = format!("{op}\n");
    for e in rows {
        writeln!(s, "{}", e.encode()).map_err(|_| invalid())?;
    }
    s.push_str(".\n");
    require(s.len() <= 240 * 1024 && !s.as_bytes().contains(&0))?;
    Ok(s)
}
pub(super) fn frame(op: &str, rows: &[Entry], ms: u64) -> Out {
    cg(encoded(op, rows)?.as_bytes(), ms)
}
pub(super) fn journal(op: &str, rows: &[Entry]) -> Out {
    // LEASES alone preserves the legacy connect-before-send fallback. All
    // other journal operations enter the original flock-protected transaction
    // in-process. Never call a second implementation on failure.
    if op == "LEASES" && rows.is_empty() {
        return scope::leases(&endpoint()?).map(|b| b.to_string());
    }
    let timeline = op.starts_with("TIMELINE_BEGIN ");
    if timeline || op.starts_with("PREVIOUS ") {
        require(rows.is_empty() && !op.contains(['\n', '\r', '\0']))?;
    } else {
        require(PEER.get().is_some_and(|&(pid, birth)| pinned(pid, birth)))?;
    }
    let root = checked()?;
    let path = std::env::var_os("SPEEDBACKUP_CGROUP_FREEZER_STATE_FILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join(super::super::freezer_sessions::NAME));
    if timeline {
        require(path == root.join("freeze.state") && Path::new(&endpoint()?) == root.join("c"))?;
    }
    let frame = encoded(&format!("SESSION_V1 {op}"), rows)?;
    let reply = super::super::freezer_sessions::transaction(&path, &frame)?;
    require(reply.len() <= 262144 - "SESSION_OK\n\nSESSION_END\n".len())?;
    Ok(reply)
}

#[test]
fn local_session_frame_keeps_transaction_limits() {
    assert_eq!(
        encoded("SESSION_V1 OPEN", &[]).unwrap(),
        "SESSION_V1 OPEN\n.\n"
    );
    assert!(encoded("SESSION_V1 READ\0", &[]).is_err());
    assert!(encoded(&"x".repeat(240 * 1024), &[]).is_err());
}

fn write_frame(s: &mut UnixStream, data: &[u8], callback: bool) -> io::Result<()> {
    require(data.len() <= LIMIT)?;
    let size = data.len() as i32 + 1;
    let mut b = Vec::with_capacity(4 + data.len());
    b.extend_from_slice(&(if callback { -size } else { size }).to_be_bytes());
    b.extend_from_slice(data);
    s.write_all(&b)
}
fn read_frame(s: &mut UnixStream) -> io::Result<Vec<u8>> {
    let mut a = [0; 4];
    s.read_exact(&mut a)?;
    let n = i32::from_be_bytes(a);
    require(n > 0 && n as usize <= LIMIT + 1)?;
    let mut b = vec![0; n as usize - 1];
    s.read_exact(&mut b)?;
    Ok(b)
}
pub(super) fn dex(op: &str, args: &[&str]) -> Out {
    let mut a = vec![op.to_owned()];
    a.extend(args.iter().map(|v| v.to_string()));
    CALLBACK.with(|c| {
        if let Some(s) = c.borrow_mut().as_mut() {
            write_frame(s, &serde_json::to_vec(&a)?, true)?;
            return String::from_utf8(read_frame(s)?).map_err(|_| invalid());
        }
        let path = ROOT.get().ok_or_else(invalid)?;
        if path == "stale-recovery" {
            require(op == "wake" && args.len() == 3 && valid_pkg(args[1]))?;
            let mut command = Command::new("/system/bin/app_process");
            command
                .args(["/system/bin", "com.xayah.dex.RunStateCleanup"])
                .args(args);
            let (code, data, complete) =
                crate::pm_process::capture_command(command, Duration::from_secs(30))?;
            require(complete && code == 0)?;
            return String::from_utf8(data).map_err(|_| invalid());
        }
        let mut slot = FACTS_STREAM.lock().map_err(|_| invalid())?;
        root::facts(&mut slot, &a, || {
            let (peer, pid) = connect(Path::new(path), 2000)?;
            require(
                OWNER
                    .get()
                    .is_some_and(|&(p, b)| pid == p && proc_birth(pid) == b),
            )?;
            Ok(peer)
        })
    })
}
fn timeout(s: &UnixStream) -> io::Result<()> {
    let t = Some(Duration::from_secs(300));
    s.set_write_timeout(t)?;
    s.set_read_timeout(t)
}

fn subscribe(client: &mut UnixStream, args: &[String]) -> io::Result<()> {
    let [pkg, user, remaining] = args else {
        return Err(invalid());
    };
    let user: i32 = int(user)?;
    let ms: i64 = int(remaining)?;
    require(valid_pkg(pkg) && user >= 0 && ms >= 0)?;
    super::super::local_core::subscribe(client, format!("SUBSCRIBE {pkg} {user} {ms}\n"))
}
fn handle(mut s: UnixStream) -> io::Result<()> {
    timeout(&s)?;
    let req: Vec<String> = serde_json::from_slice(&read_frame(&mut s)?)?;
    let [origin, op, args @ ..] = req.as_slice() else {
        return Err(invalid());
    };
    require(!STOP.load(Ordering::Acquire) && matches!(origin.as_str(), "dex" | "rust"))?;
    if op == "guard-owner" && origin == "rust" && args.is_empty() {
        let &(pid, start) = OWNER.get().ok_or_else(invalid)?;
        require(
            pinned(pid, start)
                && super::super::local_core::live()
                && PEER.get().is_some_and(|&(p, b)| pinned(p, b)),
        )?;
        return write_frame(&mut s, format!("{pid} {start}").as_bytes(), false);
    }
    let &(owner, birth) = OWNER.get().ok_or_else(invalid)?;
    require(
        pinned(owner, birth)
            && super::super::local_core::live()
            && PEER.get().is_some_and(|&(p, b)| pinned(p, b)),
    )?;
    if origin == "rust" && op == "lifecycle" {
        let [_, _, pid, start] = args else {
            return Err(invalid());
        };
        require(int::<i32>(pid)? == owner && int::<i64>(start)? == birth)?;
    }
    if op == "subscribe" {
        require(origin == "dex")?;
        return subscribe(&mut s, args);
    }
    if origin == "dex" {
        let channel = s.try_clone()?;
        CALLBACK.with(|c| *c.borrow_mut() = Some(channel));
    }
    let r = super::dispatch(op, args);
    CALLBACK.with(|c| c.borrow_mut().take());
    match r {
        Ok(raw) => write_frame(&mut s, raw.as_bytes(), false),
        Err(e) => {
            eprintln!("guard operation {} failed: {e}", sanitize(op));
            s.write_all(&[0; 4])
        }
    }
}
fn pinned(pid: i32, birth: i64) -> bool {
    pid > 1
        && birth > 0
        && proc_birth(pid) == birth
        && !matches!(super::super::proc_state_char_rs(pid), 'Z' | 'X' | 'x')
}
// A root socket alone is not proof of ownership. An old host can still be
// accepting connections while the JVM's independent watchdog takes over.
fn owns(path: &Path, pid: i32, birth: i64) -> io::Result<bool> {
    let (mut s, _) = connect(path, 200)?;
    let timeout = Some(Duration::from_millis(300));
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    write_frame(&mut s, br#"["rust","guard-owner"]"#, false)?;
    s.shutdown(Shutdown::Write)?;
    Ok(read_frame(&mut s)? == format!("{pid} {birth}").as_bytes() && s.read(&mut [0])? == 0)
}
fn wait_for_host_lock(
    file: &fs::File,
    path: &Path,
    pid: i32,
    birth: i64,
    deadline: Instant,
) -> io::Result<()> {
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(()),
            Err(fs::TryLockError::WouldBlock) => {}
            Err(e) => return Err(io::Error::other(e)),
        }
        if owns(path, pid, birth).unwrap_or(false) {
            return Err(io::ErrorKind::AlreadyExists.into());
        }
        require(pinned(pid, birth) && Instant::now() < deadline)?;
        thread::sleep(Duration::from_millis(20));
    }
}
// The cg daemon's lifetime lock survives loss of the coordinator. Wait
// for its owner-death recovery instead of replacing the live socket.
fn wait_for_child_lock(path: &str, deadline: Instant) -> io::Result<()> {
    loop {
        match super::super::daemon_owner_lock(path) {
            Ok(_lock) => return Ok(()),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20))
            }
            Err(e) => return Err(e),
        }
    }
}
struct Core {
    thread: thread::JoinHandle<i32>,
    reaper: std::process::Child,
}
fn start_cg() -> io::Result<Core> {
    let path = endpoint()?;
    let pid = std::process::id() as i32;
    let birth = proc_birth(pid);
    require(birth > 0)?;
    let mut reaper = Command::new("/proc/self/exe")
        .arg0("speednative")
        .args([
            "cgfreezer",
            "guard-reaper",
            &pid.to_string(),
            &birth.to_string(),
            &path,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut ready = [0];
    reaper
        .stdout
        .take()
        .ok_or_else(invalid)?
        .read_exact(&mut ready)?;
    require(ready == [b'R'])?;
    let thread = super::super::local_core::start(path)?;
    // The reaper is the remaining independent owner. Loss of this
    // protection closes admission and starts the normal host drain.
    let watcher = reaper.id() as i32;
    let start = proc_birth(watcher);
    require(pinned(watcher, start))?;
    PEER.set((watcher, start)).map_err(|_| invalid())?;
    Ok(Core { thread, reaper })
}
fn claim(pid: i32, birth: i64, root: &str) -> io::Result<(fs::File, PathBuf)> {
    let dir = checked()?;
    let path = dir.join("g");
    require(pinned(pid, birth))?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .mode(0o600)
        .custom_flags(speedbackup_native_rs::O_NOFOLLOW_NATIVE)
        .open(dir.join(".guard.lock"))?;
    let m = file.metadata()?;
    require(m.uid() == 0 && m.nlink() == 1 && m.is_file() && m.mode() & 0o077 == 0)?;
    let deadline = Instant::now() + Duration::from_secs(3);
    wait_for_host_lock(&file, &path, pid, birth, deadline)?;
    wait_for_child_lock(&endpoint()?, deadline)?;
    require(pinned(pid, birth))?;
    OWNER.set((pid, birth)).map_err(|_| invalid())?;
    ROOT.set(root.to_string()).map_err(|_| invalid())?;
    if let Ok(m) = path.symlink_metadata() {
        require(m.file_type().is_socket() && m.uid() == 0)?;
        fs::remove_file(&path)?;
    }
    Ok((file, path))
}
fn stall_wait(start: u64, now: u64) -> i32 {
    if start == 0 { return -1; }
    120_000_000_000u64.saturating_sub(now.saturating_sub(start)).div_ceil(1_000_000) as i32
}
#[test]
fn stall_requires_one_continuous_operation() {
    assert_eq!(stall_wait(0, u64::MAX), -1);
    assert_eq!(stall_wait(1, 120_000_000_000), 1);
    assert_eq!(stall_wait(1, 120_000_000_001), 0);
    assert_eq!(stall_wait(120_000_000_000, 120_000_000_001), 120_000);
}

fn supervise(wake: UnixListener, owner: (i32,i64), peer: (i32,i64), ordinary: bool) {
    use super::super::local_core as core;
    use speedbackup_native_rs::ExitEvent;
    let ids = [owner, peer];
    let mut events = ids.map(|(pid,_)| ExitEvent::open(pid));
    let mut alive = ids.map(|(pid,birth)| pinned(pid,birth));
    let mut closing = false;
    loop {
        let start = if ordinary { core::arm() } else { 0 };
        if !closing && (STOP.load(Ordering::Acquire) || !alive[0] || !alive[1] || !core::live()) {
            closing = true;
            STOP.store(true, Ordering::Release);
            unsafe { libc::shutdown(wake.as_raw_fd(), libc::SHUT_RDWR); }
        }
        if closing && (!ordinary || !alive[1] || !core::live()) { return; }
        let mut timeout = stall_wait(start, core::tick());
        if timeout == 0 {
            if pinned(peer.0,peer.1) && core::claim_stall(start) {
                // No clean marker. Recovery waits for host death and the lease lock.
                unsafe { libc::_exit(74) }
            }
            alive[1] = pinned(peer.0,peer.1);
            continue;
        }
        let mut fds = [libc::pollfd{fd:-1,events:libc::POLLIN,revents:0};3];
        fds[2].fd = core::activity();
        for i in 0..2 {
            if !alive[i] { continue; }
            if let Some(fd) = &events[i] {
                fds[i].fd = fd.as_raw_fd();
            } else if timeout < 0 || timeout > 500 {
                // Old kernels without pidfd or perf exit notifications.
                timeout = 500;
            }
        }
        let rc = unsafe { libc::poll(fds.as_mut_ptr(), 3, timeout) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted { continue; }
            alive[1] = false;
            continue;
        }
        if fds[2].revents != 0 {
            let mut count = 0u64;
            if unsafe { libc::read(fds[2].fd, (&mut count as *mut u64).cast(), 8) } != 8
                && io::Error::last_os_error().kind() != io::ErrorKind::Interrupted {
                alive[1] = false;
            }
        }
        for i in 0..2 {
            if !alive[i] || (fds[i].revents == 0 && events[i].is_some()) { continue; }
            let (pid,birth) = ids[i];
            // Perf is only a hint. Re-arm before rechecking birth to close the race.
            if events[i].as_ref().is_some_and(ExitEvent::is_hint) {
                events[i] = ExitEvent::open(pid);
            } else if events[i].is_some() {
                alive[i] = false;
                continue;
            }
            alive[i] = pinned(pid,birth);
        }
    }
}
// The launcher may time out after bind. The host belongs to the
// supervised owner, not the short-lived reader of the readiness pipe.
fn announce_ready(mut out: impl Write) -> io::Result<()> {
    match out.write_all(b"READY\n").and_then(|_| out.flush()) {
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        result => result,
    }
}
#[test]
fn ready_survives_launcher_exit() {
    let mut data = Vec::new();
    announce_ready(&mut data).unwrap();
    assert_eq!(data, b"READY\n");
    let (writer, reader) = UnixStream::pair().unwrap();
    drop(reader);
    announce_ready(writer).unwrap();
}
fn serve(pid: i32, birth: i64, root: &str) -> io::Result<()> {
    let (_lock, path) = claim(pid, birth, root)?;
    crate::cpu_affinity::worker(crate::cpu_affinity::Job::Guard);
    let child = start_cg()?;
    let work = (|| {
        if let Some(id) = bound_socket() { let _ = BOUND.set(id); }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let ino = path.symlink_metadata()?.ino();
        let wake = listener.try_clone()?;
        // Timeline uses its own watchdog and must retain the barrier during rollback.
        let ordinary = Path::new(&endpoint()?).file_name() == Some("cg.sock".as_ref());
        let peer = *PEER.get().ok_or_else(invalid)?;
        thread::Builder::new().spawn(move || supervise(wake, (pid,birth), peer, ordinary))?;
        announce_ready(io::stdout().lock())?;
        for stream in listener.incoming() {
            if STOP.load(Ordering::Acquire) {
                break;
            }
            let Ok(s) = stream else { break };
            if crate::cgfreezer::root_peer_pid(s.as_raw_fd()).is_none() {
                continue;
            }
            let _ = thread::Builder::new().spawn(move || {
                let _ = handle(s);
            });
        }
        if path.symlink_metadata().is_ok_and(|m| m.ino() == ino) {
            let _ = fs::remove_file(path);
        }
        Ok(())
    })();
    STOP.store(true, Ordering::Release);
    let mut clean = true;
    if let Ok(mut state) = locked() {
        // The Timeline watchdog restores SQLite while its UID parent is
        // still frozen, then explicitly releases the durable token. An exit
        // (including JVM death) cannot substitute for that acknowledgement.
        let tokens: Vec<_> = state
            .sessions
            .values()
            .filter(|s| s.owner != "timeline")
            .map(|s| s.token)
            .collect();
        for token in tokens {
            clean &=
                release::stop(&mut state, token, -1, "").is_ok_and(|v| is_ok(&v, "cgroup-stop"));
        }
    } else {
        clean = false;
    }
    drain(child, clean)?;
    work
}
fn drain(mut core: Core, clean: bool) -> io::Result<()> {
    let receipt = native("STOP", 4000).is_ok_and(|r| {
        r.starts_with("CGFREEZER_DAEMON_EXIT ok=true ")
            && !r.contains('\n')
            && field(&r, "pid").parse::<u32>().ok() == Some(std::process::id())
            && field(&r, "activeChildren") == "0"
            && field(&r, "cleanupVerified") == "true"
    });
    let until = Instant::now() + Duration::from_secs(2);
    while !core.thread.is_finished() && Instant::now() < until {
        thread::sleep(Duration::from_millis(10))
    }
    require(core.thread.is_finished() && core.thread.join().ok() == Some(0))?;
    require(clean && receipt)?;
    core.reaper
        .stdin
        .take()
        .ok_or_else(invalid)?
        .write_all(&[1])?;
    require(core.reaper.wait()?.success())
}
fn init(pid: i32, socket: &str) -> io::Result<()> {
    let dir = checked()?;
    let path = dir.join("g");
    let birth = proc_birth(pid);
    require(pid > 1 && birth > 0)?;
    if owns(&path, pid, birth).unwrap_or(false) {
        return Ok(());
    }
    let started = Instant::now();
    let mut child = Command::new("/proc/self/exe")
        .arg0("speednative")
        .args([
            "speedscan",
            "guard-host",
            &pid.to_string(),
            &birth.to_string(),
            socket,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut ready = String::new();
    BufReader::new(child.stdout.take().ok_or_else(invalid)?).read_line(&mut ready)?;
    if ready.trim() != "READY" {
        let _ = child.wait();
        return require(owns(&path, pid, birth).unwrap_or(false));
    }
    eprintln!("GUARD_COLD_START ownerPid={pid} hostPid={} elapsedUs={}", child.id(), started.elapsed().as_micros());
    // Long-lived controller callers must also reap their own helper.
    let _ = thread::Builder::new().spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}
fn prewarm() -> io::Result<()> {
    let dir = checked()?;
    let root = dir.join(".rd.sock");
    require(Path::new(&endpoint()?) == dir.join("cg.sock"))?;
    let (peer, pid) = connect(&root, 500)?;
    let birth = proc_birth(pid);
    require(pinned(pid, birth))?;
    drop(peer);
    let path = dir.join("g");
    if !owns(&path, pid, birth).unwrap_or(false) {
        init(pid, root.to_str().ok_or_else(invalid)?)?;
    }
    let (_, current) = connect(&root, 500)?;
    require(current == pid && pinned(pid, birth) && owns(&path, pid, birth)?)
}
pub(crate) fn boot(args: &[String]) -> i32 {
    let r = (|| match args {
        [cmd, pid, birth, root] if cmd == "guard-host" => serve(int(pid)?, int(birth)?, root),
        [cmd] if cmd == "guard-prewarm" => prewarm(),
        [cmd, pid, root] if cmd == "guard-init" => init(int(pid)?, root),
        _ => Err(invalid()),
    })();
    if let Err(e) = r {
        eprintln!("guard bootstrap failed: {e}");
        74
    } else {
        0
    }
}
pub(crate) fn recover_stale() -> Out {
    // Owner is the standalone recovery process. Binder is only needed
    // for an individual persisted wake restriction.
    let pid = std::process::id() as i32;
    let (_lock, _path) = claim(pid, proc_birth(pid), "stale-recovery")?;
    let child = start_cg()?;
    let result = super::dispatch(
        "cgroupFreezeCleanupStale",
        &["startup-recover".into(), "0".into()],
    );
    drain(child, true)?;
    result
}
pub(crate) fn call(root: &str, op: &str, args: &[String]) -> Out {
    request(root, op, args, None)
}

pub(crate) fn call_until(root: &str, op: &str, args: &[String], until: Instant) -> Out {
    require(matches!(op, "cgroupFreezeDaemonEnsure" | "cgroupFreezeIntegrity"))?;
    request(root, op, args, Some(until))
}

fn budget(until: Instant) -> io::Result<Duration> {
    until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())
        .ok_or_else(|| io::ErrorKind::TimedOut.into())
}

// Exactly one request. Recompute the absolute budget on every partial
// read, including the final EOF. An ambiguous reply is never replayed.
fn exchange_until(mut s: UnixStream, data: &[u8], until: Instant) -> Out {
    require(data.len() <= LIMIT)?;
    let mut frame = Vec::with_capacity(4 + data.len());
    frame.extend_from_slice(&((data.len() as i32 + 1).to_be_bytes()));
    frame.extend_from_slice(data);
    // Continue only the unsent suffix on this connection. A fresh write_all
    // timeout per partial write would outlive the caller's absolute deadline.
    let mut rest = frame.as_slice();
    while !rest.is_empty() {
        s.set_write_timeout(Some(budget(until)?))?;
        match s.write(rest) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => rest = &rest[n..],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    s.shutdown(Shutdown::Write)?;
    let mut read = |mut dst: &mut [u8]| -> io::Result<()> {
        while !dst.is_empty() {
            s.set_read_timeout(Some(budget(until)?))?;
            let n = s.read(dst)?;
            if n == 0 { return Err(io::ErrorKind::UnexpectedEof.into()); }
            dst = &mut dst[n..];
        }
        Ok(())
    };
    let mut size = [0; 4];
    read(&mut size)?;
    let n = i32::from_be_bytes(size);
    require(n > 0 && n as usize <= LIMIT + 1)?;
    let mut raw = vec![0; n as usize - 1];
    read(&mut raw)?;
    s.set_read_timeout(Some(budget(until)?))?;
    require(s.read(&mut [0])? == 0)?;
    budget(until)?;
    String::from_utf8(raw).map_err(|_| invalid())
}

#[test]
fn guard_deadline_partial_write_never_restarts_frame() {
    let (s, mut peer) = UnixStream::pair().unwrap();
    let size: libc::c_int = 4096;
    assert_eq!(unsafe { libc::setsockopt(s.as_raw_fd(),libc::SOL_SOCKET,libc::SO_SNDBUF,
        (&size as *const libc::c_int).cast(),std::mem::size_of_val(&size) as _) }, 0);
    let data = vec![37; 512 * 1024];
    let start = Instant::now();
    assert!(exchange_until(s,&data,start+Duration::from_millis(40)).is_err());
    assert!(start.elapsed() < Duration::from_secs(1));
    let mut sent = Vec::new();
    peer.read_to_end(&mut sent).unwrap();
    assert!(sent.len()>4 && sent.len()<data.len()+4);
    assert_eq!(&sent[..4], &((data.len() as i32 + 1).to_be_bytes()));
    assert!(sent[4..].iter().all(|b| *b==37));
}

#[test]
fn guard_deadline_includes_partial_frame_and_eof() {
    for prefix in [&b""[..], &[0,0], &[0,0,0,2], &[0,0,0,2,65]] {
        let (s, mut peer) = UnixStream::pair().unwrap();
        peer.write_all(prefix).unwrap();
        let start = Instant::now();
        assert!(exchange_until(s,b"once",start+Duration::from_millis(25)).is_err());
        assert!(start.elapsed() < Duration::from_secs(1));
        let mut sent=Vec::new();
        peer.read_to_end(&mut sent).unwrap();
        assert_eq!(sent,b"\0\0\0\x05once");
    }
    let (s, mut peer) = UnixStream::pair().unwrap();
    write_frame(&mut peer,b"ok",false).unwrap();
    peer.shutdown(Shutdown::Write).unwrap();
    assert_eq!(exchange_until(s,b"once",Instant::now()+Duration::from_secs(1)).unwrap(),"ok");
}

fn request(root: &str, op: &str, args: &[String], until: Option<Instant>) -> Out {
    let open = |p: &Path, ms: u64| {
        let cap = match until {
            Some(end) => ms.min(budget(end)?.as_millis().max(1) as u64),
            None => ms,
        };
        connect(p, cap)
    };
    let path = checked()?.join("g");
    let warm_end = Instant::now() + Duration::from_secs(2);
    let mut cold = false;
    let (mut s, _) = match open(&path, 1000) {
        Ok(v) => v,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            cold = true;
            let (_, pid) = open(Path::new(root), 2000)?;
            if let Some(end) = until {
                // Cold path only. Bound the bootstrap READY pipe and owner
                // check as well as the actual RPC. Never kill a live host.
                use crate::speedscan::command_lifecycle::{OwnedChild, wait_checked};
                budget(end)?;
                let exe = std::env::current_exe()?;
                #[cfg(test)]
                let exe = exe.with_file_name("speednative");
                let mut child = OwnedChild::spawn(Command::new(exe).arg0("speednative")
                    .args(["speedscan","guard-init",&pid.to_string(),root])
                    .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()))?;
                require(wait_checked(&mut child, budget(end)?, || Ok(()))?.success())?;
            } else {
                init(pid, root)?;
            }
            open(&path, 2000)?
        }
        Err(e) => return Err(e),
    };
    if op == "cgroupFreezeIntegrity" {
        s.set_read_timeout(Some(Duration::from_secs(2)))?;
        s.set_write_timeout(Some(Duration::from_secs(1)))?;
    } else {
        timeout(&s)?;
    }
    let mut req = vec!["rust".to_owned(), op.to_owned()];
    req.extend_from_slice(args);
    let data = serde_json::to_vec(&req)?;
    if let Some(end) = until {
        // Only cold bootstrap can use the extra idle allowance. An existing
        // unresponsive host must still fail quickly, even after a slow boot.
        let end = if op == "cgroupFreezeDaemonEnsure" {
            end.min(if cold { Instant::now() + Duration::from_secs(2) } else { warm_end })
        } else { end };
        return exchange_until(s, &data, end);
    }
    write_frame(&mut s, &data, false)?;
    s.shutdown(Shutdown::Write)?;
    let raw = read_frame(&mut s)?;
    require(s.read(&mut [0])? == 0)?;
    String::from_utf8(raw).map_err(|_| invalid())
}
