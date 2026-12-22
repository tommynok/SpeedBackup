//! Owner-bound native watchdog. Only the supervised Binder service uses app_process.
use super::{birth, env, line, output, write_record, Watch};
use crate::speedscan::process_helpers::protect_worker;
use speedbackup_native_rs::{poll, ExitEvent, PollFd, POLLIN};
use std::{
    fs,
    io::{self, Read, Write},
    os::fd::AsRawFd,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Identity(u32, u64);
impl Identity {
    fn current(pid: u32) -> Option<Self> {
        Some(Self(pid, birth(pid)?))
    }
    fn live(self) -> bool {
        birth(self.0) == Some(self.1)
    }
    fn pin(self) -> Option<ExitEvent> {
        let file = ExitEvent::open(self.0 as i32)?;
        self.live().then_some(file)
    }
}
fn matches_daemon(data: &[u8], class: &str, socket: &str) -> bool {
    let args = data.split(|&v| v == 0).collect::<Vec<_>>();
    args.windows(3)
        .any(|s| s[0] == class.as_bytes() && s[1] == b"daemonunix" && s[2] == socket.as_bytes())
}
fn wait(
    owner: Option<&ExitEvent>,
    child: Option<&ExitEvent>,
    delay: Duration,
    stable: bool,
) -> io::Result<bool> {
    let mut fds = [owner, child].map(|f| PollFd {
        fd: f.map_or(-1, AsRawFd::as_raw_fd),
        events: POLLIN,
        revents: 0,
    });
    // A bound service cannot outlive either pinned identity. Older kernels
    // retain the original bounded birth check, including the delayed-bind case.
    let ms = if stable && owner.is_some() && child.is_some() {
        -1
    } else {
        delay.as_millis().clamp(1, i32::MAX as u128) as i32
    };
    if unsafe { poll(fds.as_mut_ptr(), 2, ms) } < 0 {
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
    Ok(fds[0].revents != 0)
}
fn log(tag: &str, old: u32, n: u64, pid: u32) {
    if n > 3 && n % 10 != 0 {
        return;
    }
    let Some(dir) = std::env::var_os("SPEED_DEBUG_RUN_DIR").filter(|s| !s.is_empty()) else {
        return;
    };
    if let Ok(mut f) = output(&Path::new(&dir).join("daemon_health.log"), true) {
        if f.metadata().is_ok_and(|m| m.len() < 1048576) {
            let ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis();
            let _=writeln!(f,"[DEBUG] DAEMON_RESTART epochMs={ms} component={tag} previousPid={} attempt={n} spawnedPid={}",if old>1{old as i64}else{-1},if pid>1{pid as i64}else{-1});
        }
    }
}
fn backoff(failures: u32) -> Duration {
    Duration::from_millis((1500u64 << failures.min(5)).min(30000))
}
pub(super) fn run(args: &[String]) -> io::Result<()> {
    let [_, tag, pid_file, socket, owner, interval, sep, tick] = args else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let watch = Watch {
        dir: Path::new("/"),
        tag,
        pid_file,
        socket,
        owner,
    };
    let class = watch.class()?;
    let owner_id = Identity(
        owner.parse().map_err(|_| io::ErrorKind::InvalidInput)?,
        tick.parse().map_err(|_| io::ErrorKind::InvalidInput)?,
    );
    if interval != "1500"
        || sep != "--"
        || !Path::new(pid_file).is_absolute()
        || !Path::new(socket).is_absolute()
    {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut gate = [0u8];
    if io::stdin().read(&mut gate)? != 1 || gate != *b"1" || !owner_id.live() {
        return Ok(());
    }
    let mut owner_fd = owner_id.pin();
    protect_worker(std::process::id(), &format!("{tag}_watchdog"));
    let mut tracked: Option<Identity> = None;
    let mut child: Option<Child> = None;
    let mut attempts = 0u64;
    let mut failures = 0u32;
    let mut last = None::<Instant>;
    let period = Duration::from_millis(1500);
    let mut delay = period;
    let mut stable = false;
    loop {
        let pinned = tracked.and_then(Identity::pin);
        if wait(owner_fd.as_ref(), pinned.as_ref(), delay, stable)? {
            // A perf hangup is not identity proof. Do not spin on a stale descriptor.
            owner_fd = None;
        }
        if !owner_id.live() {
            return Ok(());
        }
        if let Some(c) = child.as_mut() {
            if c.try_wait()?.is_some() {
                child = None
            }
        }
        let pid = line(Path::new(pid_file))
            .and_then(|s| s.parse::<u32>().ok())
            .unwrap_or(0);
        let current = Identity::current(pid).filter(|id| {
            fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|cmd| matches_daemon(&cmd, class, socket))
                && id.live()
        });
        stable = false;
        delay = period;
        if let Some(id) = current {
            if tracked != Some(id) {
                protect_worker(
                    pid,
                    if tag == "webdav" {
                        "webdav_daemon"
                    } else {
                        "root_daemon"
                    },
                )
            }
            tracked = Some(id);
            if Path::new(socket).exists() {
                failures = 0;
                stable = true
            }
            continue;
        }
        // Never duplicate a live owner during pidfile replacement or a slow bind.
        if tracked.is_some_and(Identity::live) || child.is_some() {
            continue;
        }
        tracked = None;
        if let Some(remaining) = last.and_then(|t| backoff(failures).checked_sub(t.elapsed())) {
            delay = period.min(remaining);
            continue;
        }
        if !owner_id.live() {
            return Ok(());
        }
        attempts += 1;
        failures = failures.saturating_add(1);
        last = Some(Instant::now());
        let spawned = Command::new(env("DEX_APP_PROCESS_BIN", "/system/bin/app_process"))
            .arg(env("DEX_APP_PROCESS_BASE", "/system/bin"))
            .args([class, "daemonunix", socket, "1800", owner])
            .stdin(speedbackup_native_rs::daemon_owner_input(owner))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut c) = spawned {
            let id = c.id();
            if !owner_id.live() {
                let _ = c.kill();
                let _ = c.wait();
                return Ok(());
            }
            tracked = Identity::current(id);
            child = Some(c);
            if write_record(Path::new(pid_file), &id.to_string()).is_err() {
                eprintln!("DAEMON_PID_PUBLISH_FAILED component={tag}")
            }
            protect_worker(
                id,
                if tag == "webdav" {
                    "webdav_daemon"
                } else {
                    "root_daemon"
                },
            );
            log(tag, pid, attempts, id);
        } else {
            log(tag, pid, attempts, 0)
        }
    }
}
#[test]
fn exact_argv_and_bounded_repair() {
    let cmd = b"app_process\0/a\0com.x.Dex\0daemonunix\0/sock\0";
    assert!(matches_daemon(cmd, "com.x.Dex", "/sock"));
    assert!(!matches_daemon(cmd, "com.x", "/sock"));
    assert!(!matches_daemon(cmd, "com.x.Dex", "/so"));
    assert_eq!(backoff(1).as_millis(), 3000);
    assert_eq!(backoff(100).as_secs(), 30);
    let me = Identity::current(std::process::id()).unwrap();
    assert!(me.live());
    assert!(!Identity(me.0, me.1 + 1).live());
}
