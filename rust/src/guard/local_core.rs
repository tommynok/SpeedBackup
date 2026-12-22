//! Run-owned freezer. The coordinator shares this process, never the scope
//! ledger. One owner serializes native admission and services kernel watches.
use super::*;
use std::{
    collections::VecDeque,
    io::{PipeReader, PipeWriter},
    sync::{mpsc, Mutex, OnceLock},
    thread,
};

struct Bus {
    path: String,
    queue: Mutex<VecDeque<(Reply, String)>>,
    wake: PipeWriter,
    live: AtomicBool,
    activity: std::os::fd::OwnedFd,
    armed: AtomicBool,
}
static BUS: OnceLock<Bus> = OnceLock::new();
// The owner serializes operations. Publish the monotonic start time
// before waking the supervisor. A completed operation cannot be claimed.
static OPERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
const STALLED: u64 = u64::MAX;
pub(crate) fn tick() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_nanos() as u64 + 1
}
pub(crate) fn activity() -> i32 {
    BUS.get().unwrap().activity.as_raw_fd()
}
fn signal(b: &Bus) {
    let one = 1u64;
    loop {
        if unsafe { libc::write(b.activity.as_raw_fd(), (&one as *const u64).cast(), 8) } == 8 {
            return;
        }
        match io::Error::last_os_error().kind() {
            io::ErrorKind::Interrupted => continue,
            io::ErrorKind::WouldBlock => return,
            _ => unsafe { libc::_exit(74) },
        }
    }
}
pub(crate) fn arm() -> u64 {
    let b = BUS.get().unwrap();
    b.armed.store(true, Ordering::SeqCst);
    let start = OPERATION.load(Ordering::SeqCst);
    if start != 0 { b.armed.store(false, Ordering::SeqCst); }
    start
}
pub(crate) fn claim_stall(start: u64) -> bool {
    start != 0 && start != STALLED &&
        OPERATION.compare_exchange(start, STALLED, Ordering::AcqRel, Ordering::Acquire).is_ok()
}
pub(crate) fn installed() -> bool {
    BUS.get().is_some()
}
pub(crate) fn live() -> bool {
    BUS.get().is_some_and(|b| b.live.load(Ordering::Acquire))
}
fn error() -> io::Error {
    io::ErrorKind::BrokenPipe.into()
}

pub(super) struct Inbox {
    wake: PipeReader,
    ready: Option<mpsc::Sender<()>>,
}
impl Inbox {
    pub(super) fn ready(&mut self) {
        BUS.get().unwrap().live.store(true, Ordering::Release);
        let _ = self.ready.take().unwrap().send(());
    }
    pub(super) fn fd(&self) -> i32 {
        self.wake.as_raw_fd()
    }
    pub(super) fn next(&mut self) -> io::Result<(Reply, String)> {
        self.wake.read_exact(&mut [0])?;
        BUS.get()
            .unwrap()
            .queue
            .lock()
            .map_err(|_| error())?
            .pop_front()
            .ok_or_else(error)
    }
}
impl Drop for Inbox {
    fn drop(&mut self) {
        if let Some(b) = BUS.get() {
            b.live.store(false, Ordering::Release);
            signal(b);
            if let Ok(mut q) = b.queue.lock() {
                q.clear()
            }
        }
    }
}
pub(super) fn start(path: String) -> io::Result<thread::JoinHandle<i32>> {
    let (read, wake) = io::pipe()?;
    let (tx, rx) = mpsc::channel();
    let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
    if fd < 0 { return Err(io::Error::last_os_error()); }
    use std::os::fd::FromRawFd;
    BUS.set(Bus {
        activity: unsafe { std::os::fd::OwnedFd::from_raw_fd(fd) },
        armed: AtomicBool::new(false),
        path: path.clone(),
        queue: Mutex::new(VecDeque::new()),
        wake,
        live: AtomicBool::new(false),
    })
    .map_err(|_| error())?;
    let mut input = Inbox {
        wake: read,
        ready: Some(tx),
    };
    let handle = thread::Builder::new()
        .name("cg-owner".into())
        .spawn(move || {
            let status = cmd_daemon(&path, Some(&mut input));
            drop(input);
            status
        })?;
    rx.recv_timeout(Duration::from_secs(6))
        .map_err(|_| error())?;
    Ok(handle)
}

// A pipe provides HUP cancellation to the same poll checks as a lost
// external peer. No command or receipt is serialized through the pipe.
pub(super) enum Reply {
    Wire(UnixStream),
    Local {
        cancel: PipeReader,
        result: Option<mpsc::Sender<Vec<u8>>>,
        bytes: Vec<u8>,
    },
}
impl Reply {
    pub(super) fn as_raw_fd(&self) -> i32 {
        match self {
            Self::Wire(s) => s.as_raw_fd(),
            Self::Local { cancel, .. } => cancel.as_raw_fd(),
        }
    }
    pub(super) fn finish(&mut self) -> io::Result<()> {
        match self {
            Self::Wire(s) => s.shutdown(Shutdown::Write),
            Self::Local { result, bytes, .. } => match result.take() {
                Some(tx) => tx.send(std::mem::take(bytes)).map_err(|_| error()),
                None => Ok(()),
            },
        }
    }
}
impl Write for Reply {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Wire(s) => s.write(data),
            Self::Local { result, bytes, .. } => {
                if bytes.len() + data.len() > 262144 || result.is_none() {
                    *result = None;
                    return Err(error());
                }
                bytes.extend_from_slice(data);
                Ok(data.len())
            }
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Wire(s) => s.flush(),
            _ => Ok(()),
        }
    }
}
impl Drop for Reply {
    fn drop(&mut self) {
        if matches!(self, Self::Local { .. }) && !thread::panicking() {
            let _ = self.finish();
        }
    }
}
pub(crate) fn call(path: &str, raw: &[u8], deadline: Instant) -> io::Result<Vec<u8>> {
    let bus = BUS.get().ok_or_else(error)?;
    if path != bus.path || raw.is_empty() || raw.len() > 240 * 1024 || raw.contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let line = std::str::from_utf8(raw).map_err(|_| error())?.to_owned();
    let (cancel, keep) = io::pipe()?;
    let (tx, rx) = mpsc::channel();
    {
        let mut q = bus.queue.lock().map_err(|_| error())?;
        if !live() || q.len() >= 64 || Instant::now() >= deadline {
            return Err(error());
        }
        q.push_back((
            Reply::Local {
                cancel,
                result: Some(tx),
                bytes: Vec::new(),
            },
            line,
        ));
        if let Err(e) = (&bus.wake).write_all(&[1]) {
            q.pop_back();
            return Err(e);
        }
    }
    let answer = rx
        .recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .map_err(|e| match e {
            mpsc::RecvTimeoutError::Timeout => io::Error::from(io::ErrorKind::TimedOut),
            _ => error(),
        })?;
    drop(keep);
    if answer.is_empty() {
        return Err(error());
    }
    Ok(answer)
}

pub(super) fn operation(
    out: &mut Reply,
    socket: &str,
    line: &str,
    args: &[String],
    admitted: Option<KillTarget>,
    stats: &mut DaemonStats,
    class: usize,
    started: Instant,
) {
    let op = &args[0];
    let fd = out.as_raw_fd();
    let backend = G_FREEZE_BACKEND.with(|c| *c.borrow());
    let reason = G_FREEZE_BACKEND_REASON.with(|c| c.borrow().clone());
    let mount = G_FREEZE_BACKEND_V1_MOUNT.with(|c| c.borrow().clone());
    let generation = tick();
    OPERATION.store(generation, Ordering::SeqCst);
    if let Some(b) = BUS.get() {
        if b.armed.swap(false, Ordering::SeqCst) { signal(b); }
    }
    let result = cgroup_lease::operation(move || {
        G_FREEZE_BACKEND.with(|c| c.replace(backend));
        G_FREEZE_BACKEND_REASON.with(|c| c.replace(reason));
        G_FREEZE_BACKEND_V1_MOUNT.with(|c| c.replace(mount));
        FREEZE_PEER.with(|p| p.set(fd));
        let mut bytes = Vec::with_capacity(4096);
        let rc =
            if op == "THAW_SESSION" && line.lines().next().is_some_and(|l| l.ends_with(" FINAL")) {
                with_cgfreezer_output(&mut bytes, || freezer_sessions::finish(socket, line))
            } else if op == "FREEZE_SESSION" {
                with_cgfreezer_output(&mut bytes, || freezer_sessions::start::run(socket, args))
            } else {
                handle_worker_to(args, &mut bytes, admitted)
            };
        (bytes, worker_exit_status(op, rc))
    });
    if OPERATION.compare_exchange(generation, 0,
        Ordering::AcqRel, Ordering::Acquire).is_err() {
        // A watchdog claim must never be followed by a successful receipt.
        unsafe { libc::_exit(74) }
    }
    let Ok((tid, birth, (bytes, rc))) = result else {
        daemon_stat_note_done(stats, class, started.elapsed().as_millis() as i64, true);
        return;
    };
    let mutation = op.starts_with("FREEZE") || op.starts_with("THAW");
    if mutation {
        cgroup_lease::dirty()
    }
    let delivered = !bytes.is_empty() && out.write_all(&bytes).and_then(|_| out.finish()).is_ok();
    let failed = rc != 0 || !delivered;
    if failed && mutation {
        let paths = match op.as_str() {
            "THAW_PID" if args.get(3).is_some_and(|s| s == "0") => {
                args.get(2).cloned().into_iter().collect()
            }
            "THAW_SESSION" if !line.lines().next().is_some_and(|l| l.ends_with(" FINAL")) => {
                freezer_sessions::release_paths(line)
            }
            "THAW_BATCH" => args
                .get(4)
                .into_iter()
                .flat_map(|rows| rows.split(','))
                .filter_map(|r| r.split(':').nth(3).map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        };
        if paths.is_empty() {
            cgroup_lease::queue_recovery(tid, birth)
        } else {
            cgroup_lease::queue_release_recovery(paths)
        }
    }
    stats.direct += 1;
    daemon_stat_note_done(
        stats,
        class,
        started.elapsed().as_millis() as i64,
        failed && rc != 10,
    );
}

pub(super) fn subscribe(peer: &UnixStream, cmd: String) -> io::Result<()> {
    let bus = BUS.get().ok_or_else(error)?;
    let mut q = bus.queue.lock().map_err(|_| error())?;
    if !live() || q.len() >= 64 {
        return Err(error());
    }
    q.push_back((Reply::Wire(peer.try_clone()?), cmd));
    if let Err(e) = (&bus.wake).write_all(&[1]) {
        q.pop_back();
        return Err(e);
    }
    Ok(())
}

// Pass the original external client to an isolated, cancellable logd reader.
// SubscriptionWatch can call _exit, so it must never run in the owner process.
pub(super) fn subscriber(peer: &UnixStream, args: &[String]) -> io::Result<std::process::Child> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    if args.len() != 4 {
        return Err(error());
    }
    let fd: std::os::fd::OwnedFd = peer.try_clone()?.into();
    Command::new("/proc/self/exe")
        .arg0("speednative")
        .args(["cgfreezer", "watch-peer", &std::process::id().to_string()])
        .args(&args[1..])
        .stdin(Stdio::from(fd))
        .stdout(Stdio::null())
        .spawn()
}
pub(super) fn watch_peer(args: &[String]) -> i32 {
    unsafe extern "C" {
        fn getppid() -> i32;
        fn prctl(
            op: i32,
            a: std::os::raw::c_ulong,
            b: std::os::raw::c_ulong,
            c: std::os::raw::c_ulong,
            d: std::os::raw::c_ulong,
        ) -> i32;
    }
    let parent = parse_i(args.first(), 0);
    // Guard against an orphaned log reader if the host is killed.
    if parent <= 1
        || unsafe { prctl(1, 9, 0, 0, 0) } != 0
        || unsafe { getppid() } != parent
        || root_peer_pid(0).is_none()
    {
        return 74;
    }
    let args = &args[1..];
    let mut peer = unsafe { UnixStream::from_raw_fd(0) };
    let ms = parse_ms(args.get(2), 0).max(0);
    let Ok(_watch) = subscription_watch::SubscriptionWatch::start(&peer, &G_RUNNING, ms as u64)
    else {
        return 74;
    };
    with_cgfreezer_output(&mut peer, || {
        cmd_watch_logd(&args[0], parse_i(args.get(1), 0), ms)
    })
}

// A separate process owns no live session state. Its sole task is to
// acquire the daemon lock after fatal host loss and replay durable intents.
pub(super) fn reap_host(args: &[String]) -> io::Result<()> {
    let pid: i32 = args[0].parse().map_err(|_| error())?;
    let birth: u64 = args[1].parse().map_err(|_| error())?;
    let path = &args[2];
    let dir = Path::new(path).parent().ok_or_else(error)?;
    cgroup_lease::private_dir(dir)?;
    unsafe extern "C" {
        fn getppid() -> i32;
    }
    if pid <= 1
        || unsafe { getppid() } != pid
        || birth == 0
        || read_proc_start_time(pid) != Some(birth)
        || !matches!(
            Path::new(path).file_name().and_then(|v| v.to_str()),
            Some("cg.sock" | "c")
        )
    {
        return Err(error());
    }
    std::io::stdout().write_all(b"R")?;
    std::io::stdout().flush()?;
    let mut marker = [0];
    if std::io::stdin().read_exact(&mut marker).is_ok() && marker == [1] {
        return Ok(());
    }
    while read_proc_start_time(pid) == Some(birth)
        && !matches!(proc_state_char_rs(pid), 'Z' | 'X' | 'x')
    {
        thread::sleep(Duration::from_millis(10))
    }
    let _lock = daemon_owner_lock(path)?;
    if !daemon_socket_available(path)? {
        return Err(error());
    }
    cgroup_lease::configure_owned(path, std::process::id() as i32)
}

#[test]
fn local_receipt_is_single_use_and_cancel_is_visible() -> io::Result<()> {
    let (cancel, keep) = io::pipe()?;
    let (tx, rx) = mpsc::channel();
    let mut peer = Reply::Local {
        cancel,
        result: Some(tx),
        bytes: Vec::new(),
    };
    FREEZE_PEER.with(|f| f.set(peer.as_raw_fd()));
    assert!(!freeze_peer_closed());
    peer.write_all(b"first")?;
    peer.finish()?;
    assert_eq!(rx.recv().unwrap(), b"first");
    assert!(peer.write_all(b"again").is_err());
    drop(keep);
    assert!(freeze_peer_closed());
    FREEZE_PEER.with(|f| f.set(-1));
    Ok(())
}
