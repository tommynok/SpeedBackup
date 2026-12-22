//! Process-local kernel capabilities for the display snapshot only.
use serde_json::{json, Value};
use speedbackup_native_rs::{inotify_init1, pidfd_open, O_CLOEXEC, O_NONBLOCK};
use std::{
    fs, io,
    os::{
        fd::{AsRawFd, FromRawFd, OwnedFd},
        unix::net::UnixStream,
    },
    path::Path,
    sync::OnceLock,
};

unsafe extern "C" {
    fn eventfd(initial: u32, flags: i32) -> i32;
    fn epoll_create1(flags: i32) -> i32;
    fn geteuid() -> u32;
    fn getegid() -> u32;
    fn getsockopt(
        fd: i32,
        level: i32,
        opt: i32,
        value: *mut std::ffi::c_void,
        len: *mut u32,
    ) -> i32;
}

fn row(status: &str, label: &str, detail: &str) -> Value {
    json!({"status": status, "label": label, "detail": detail})
}

fn supported(detail: &str) -> Value {
    row("supported", "原生支援", detail)
}

fn fallback(detail: &str) -> Value {
    row("fallback", "備援方案", detail)
}

// Only called with newly created descriptors. Never retain an fd in the cache.
fn close_probe(fd: i32) -> bool {
    if fd < 0 {
        return false;
    }
    drop(unsafe { OwnedFd::from_raw_fd(fd) });
    true
}

fn pid_status(result: io::Result<i32>) -> Value {
    match result {
        Ok(fd) => {
            close_probe(fd);
            supported("pidfd_open 可用 · 可監聽程序退出事件")
        }
        Err(e) if matches!(e.raw_os_error(), Some(38 | 1)) => {
            fallback("pidfd_open 不可用 · 依程序關係選擇退出監聽方式")
        }
        Err(_) => fallback("pidfd_open 探測失敗 · 依程序關係選擇退出監聽方式"),
    }
}

fn peer_credentials() -> bool {
    const SOL_SOCKET: i32 = 1;
    const SO_PEERCRED: i32 = 17;
    let Ok((rx, _tx)) = UnixStream::pair() else {
        return false;
    };
    // Linux ucred: pid_t, uid_t, gid_t (three 32-bit fields on Android).
    let mut cred = [0u32; 3];
    let size = std::mem::size_of_val(&cred) as u32;
    let mut len = size;
    unsafe {
        getsockopt(
            rx.as_raw_fd(),
            SOL_SOCKET,
            SO_PEERCRED,
            cred.as_mut_ptr().cast(),
            &mut len,
        ) == 0
            && len == size
            && cred == [std::process::id(), geteuid(), getegid()]
    }
}

fn control(dir: &Path, v2: bool) -> bool {
    let file = if v2 { "cgroup.freeze" } else { "freezer.state" };
    fs::read_to_string(dir.join(file)).is_ok_and(|value| {
        if v2 {
            matches!(value.trim(), "0" | "1")
        } else {
            matches!(value.trim(), "THAWED" | "FREEZING" | "FROZEN")
        }
    })
}

// Hierarchy roots generally lack a freezer control. Look at the current
// membership and a bounded sample of existing groups, never create a group.
fn freezer(mounts: &str, membership: &str) -> Value {
    let mut v1 = false;
    for line in mounts.lines() {
        let Some((left, right)) = line.split_once(" - ") else {
            continue;
        };
        let mut fs_fields = right.split_ascii_whitespace();
        let v2 = match fs_fields.next() {
            Some("cgroup2") => true,
            Some("cgroup")
                if fs_fields
                    .nth(1)
                    .is_some_and(|s| s.split(',').any(|c| c == "freezer")) =>
            {
                false
            }
            _ => continue,
        };
        let mut fields = left.split_ascii_whitespace().skip(3);
        let (Some(root), Some(mount), Some(options)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        if !options.split(',').any(|s| s == "rw") {
            continue;
        }
        let base = Path::new(mount);
        let member = membership.lines().find_map(|s| {
            let mut parts = s.splitn(3, ':');
            parts.next()?;
            let names = parts.next()?;
            if (v2 && names.is_empty()) || (!v2 && names.split(',').any(|c| c == "freezer")) {
                let rel = Path::new(parts.next()?).strip_prefix(root).ok()?;
                if rel
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
                {
                    return Some(base.join(rel));
                }
            }
            None
        });
        let found = control(base, v2)
            || member.is_some_and(|p| p != base && control(&p, v2))
            || fs::read_dir(base).is_ok_and(|entries| {
                entries
                    .take(64)
                    .flatten()
                    .any(|e| e.file_type().is_ok_and(|t| t.is_dir()) && control(&e.path(), v2))
            });
        if found && v2 {
            return row(
                "supported",
                "v2 原生",
                "已讀取 cgroup v2 的 cgroup.freeze 控制檔",
            );
        }
        // An empty v1 freezer hierarchy exposes the controller in mountinfo
        // and tasks at its root, even before its first child exists.
        v1 |= !v2 && (found || (root == "/" && base.join("tasks").is_file()));
    }
    if v1 {
        row(
            "fallback",
            "v1 備援",
            "可用的凍結控制器為 cgroup v1 freezer",
        )
    } else {
        row(
            "fallback",
            "SIGSTOP 備援",
            "未偵測到可用的 cgroup 凍結控制器",
        )
    }
}

fn probe() -> Value {
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    let flags = O_CLOEXEC | O_NONBLOCK;
    // Linux EFD_CLOEXEC/EFD_NONBLOCK and EPOLL_CLOEXEC use the O_* bits.
    json!({
        "kernelRelease": kernel.trim(),
        "pidfd": pid_status(pidfd_open(std::process::id() as i32)),
        "perfEvent": if speedbackup_native_rs::ExitEvent::perf_probe() {
            supported("退出事件與緩衝區可用 · 收到提示後再核對程序身分")
        } else {
            fallback("無法建立退出監聽 · 其他程序可能需要定期檢查")
        },
        "inotify": if close_probe(unsafe { inotify_init1(flags) }) {
            supported("inotify_init1 可用 · 可監聽檔案與目錄變更")
        } else { row("unsupported", "不支援", "inotify_init1 探測失敗") },
        "eventfd": if close_probe(unsafe { eventfd(0, flags) }) {
            supported("eventfd 可用 · 可用事件喚醒執行緒")
        } else { fallback("eventfd 探測失敗 · 使用管線或條件等待") },
        "epoll": if close_probe(unsafe { epoll_create1(O_CLOEXEC) }) {
            supported("epoll_create1 可用 · 可同時監聽多個事件來源")
        } else { fallback("epoll_create1 探測失敗 · 使用 poll 備援") },
        "cgroupFreezer": freezer(&fs::read_to_string("/proc/self/mountinfo").unwrap_or_default(),
                                  &fs::read_to_string("/proc/self/cgroup").unwrap_or_default()),
        "unixPeercred": if peer_credentials() {
            supported("SO_PEERCRED 已核對 Unix Socket 的 PID、UID 和 GID")
        } else { row("unsupported", "不支援", "無法透過 SO_PEERCRED 核對 Unix Socket 對端身分") }
    })
}

pub(crate) fn snapshot() -> &'static Value {
    static RESULT: OnceLock<Value> = OnceLock::new();
    RESULT.get_or_init(probe)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_driver_json_and_cached_snapshot() {
        let missing = Path::new("/proc/self/nonexistent-speedbackup-health");
        let health = super::super::super::remote_health::snapshot(missing, missing);
        let drivers = &health["eventDrivers"];
        assert_eq!(drivers, snapshot());
        eprintln!("exit probes: {} {}", drivers["pidfd"], drivers["perfEvent"]);
        assert_eq!(
            drivers["perfEvent"]["status"] == "supported",
            speedbackup_native_rs::ExitEvent::perf_probe()
        );
        assert!(std::ptr::eq(snapshot(), snapshot()));
        assert!(health["daemons"].get("eventDrivers").is_none());
        assert_eq!(drivers.as_object().unwrap().len(), 8);
        assert_eq!(
            drivers["kernelRelease"],
            fs::read_to_string("/proc/sys/kernel/osrelease")
                .unwrap()
                .trim()
        );
        for name in [
            "pidfd",
            "perfEvent",
            "inotify",
            "eventfd",
            "epoll",
            "cgroupFreezer",
            "unixPeercred",
        ] {
            let item = &drivers[name];
            assert_eq!(item.as_object().unwrap().len(), 3);
            for field in ["status", "label", "detail"] {
                assert!(!item[field].as_str().unwrap().is_empty());
            }
            let other = if matches!(name, "inotify" | "unixPeercred") {
                "unsupported"
            } else {
                "fallback"
            };
            assert!(item["status"] == "supported" || item["status"] == other);
        }
        for errno in [1, 38] {
            assert_eq!(
                pid_status(Err(io::Error::from_raw_os_error(errno))),
                row(
                    "fallback",
                    "備援方案",
                    "pidfd_open 不可用 · 依程序關係選擇退出監聽方式"
                )
            );
        }
        println!("{drivers}");
    }

    #[test]
    fn freezer_prefers_real_v2_control_over_v1() -> io::Result<()> {
        let tmp = std::env::temp_dir().join(format!("sb-freezer-test-{}", std::process::id()));
        fs::create_dir(&tmp)?;
        let group = tmp.join("child");
        fs::create_dir(&group)?;
        let mounts = format!(
            "1 0 0:1 / {} rw - cgroup none rw,freezer\n2 0 0:2 / {} rw - cgroup2 none rw",
            tmp.display(),
            tmp.display()
        );
        assert_eq!(freezer(&mounts, "")["label"], "SIGSTOP 備援");
        fs::write(group.join("freezer.state"), "THAWED\n")?;
        assert_eq!(freezer(&mounts, "")["label"], "v1 備援");
        fs::write(group.join("cgroup.freeze"), "0\n")?;
        assert_eq!(freezer(&mounts, "0::/child")["label"], "v2 原生");
        fs::remove_dir_all(tmp)
    }

    #[test]
    fn event_driver_probes_close_all_descriptors() {
        // Keep other parallel test cases from affecting the process fd count.
        const CHILD: &str = "SB_TEST_EVENT_DRIVERS_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "event_driver_probes_close_all_descriptors",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("fd-count-verified"),
                "{output:?}"
            );
            return;
        }
        let count = || fs::read_dir("/proc/self/fd").unwrap().count();
        let before = count();
        for _ in 0..32 {
            drop(probe());
            assert_eq!(count(), before);
        }
        println!("fd-count-verified");
    }
}
