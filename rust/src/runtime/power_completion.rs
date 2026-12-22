//! Job lifecycle and one-shot shutdown coordination. The Android bridge retains
//! URI policy, JCA keys, TLS validation and the claim immediately before POST.
use super::super::{
    command_lifecycle::{wait_activity, wait_events},
    publish_file, run_scope,
};
use super::{bad, ensure, localized, parent_guard, Context, OwnedChild, Result, SignalWake};
use speedbackup_native_rs::{O_NOFOLLOW_NATIVE, O_NONBLOCK};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn valid_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_digit() || matches!(b, b'a'..=b'f')
            }
        })
}
fn private(dir: &Path) -> Result {
    let m = dir.symlink_metadata()?;
    ensure(
        m.is_dir()
            && m.uid() == 0
            && m.mode() & 0o7077 == 0
            && speedbackup_native_rs::host_identity(dir)?,
    )
}
fn job(id: &str) -> Result<PathBuf> {
    ensure(valid_id(id))?;
    let root = Path::new("/data/adb/speedbackup-power");
    private(root)?;
    let dir = root.join(id);
    private(&dir)?;
    Ok(dir)
}
fn read(path: &Path, max: usize, mask: u32) -> Result<String> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW_NATIVE | O_NONBLOCK)
        .open(path)?;
    let m = file.metadata()?;
    ensure(
        m.is_file()
            && m.uid() == 0
            && m.nlink() == 1
            && m.mode() & mask == 0
            && m.len() <= max as u64,
    )?;
    let mut data = String::new();
    file.take(max as u64 + 1).read_to_string(&mut data)?;
    ensure(data.len() <= max && data.len() as u64 == m.len())?;
    Ok(data)
}
fn pid(s: &str) -> Result<u32> {
    let id = s.parse::<u32>().map_err(|_| bad())?;
    ensure(id > 1 && id <= i32::MAX as u32 && id.to_string() == s)?;
    Ok(id)
}
fn descendants(owner: u32, parents: &BTreeMap<u32, u32>) -> Result<BTreeSet<u32>> {
    let mut workers = BTreeSet::new();
    for &p in parents.keys() {
        if p == owner {
            continue;
        }
        let mut cursor = p;
        for depth in 0..=100 {
            let Some(&next) = parents.get(&cursor) else {
                break;
            };
            if next == owner {
                workers.insert(p);
                break;
            }
            if next <= 1 {
                break;
            }
            ensure(next != cursor && depth < 100)?;
            cursor = next;
        }
    }
    Ok(workers)
}

pub(super) fn prepare(c: &Context, id: &str, origin: &str) -> Result {
    let dir = job(id)?;
    if let Err(e) = fs::remove_file(dir.join("ready")) {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
    }
    ensure(c.power(&["match-origin", id, origin])? == "MATCH")?;
    let run = Path::new(c.get("TMPDIR"));
    let owner = pid(c.get("SPEEDBACKUP_MAIN_PID"))?;
    ensure(owner == std::process::id())?;
    run_scope::owner(run, &owner.to_string())?;
    let mut parents = BTreeMap::new();
    for item in fs::read_dir("/proc")? {
        let item = item?;
        let Ok(p) = item.file_name().to_string_lossy().parse::<u32>() else {
            continue;
        };
        let stat = match fs::read(item.path().join("stat")) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound || !item.path().try_exists()? => continue,
            Err(e) => return Err(e),
        };
        // comm may contain ')' or non-UTF8 bytes.
        let tail = stat.rsplitn(2, |b| *b == b')').next().ok_or_else(bad)?;
        let parent = std::str::from_utf8(tail)
            .ok()
            .and_then(|s| s.split_ascii_whitespace().nth(1)?.parse::<u32>().ok())
            .ok_or_else(bad)?;
        parents.insert(p, parent);
    }
    ensure(parents.contains_key(&owner))?;
    let mut workers = descendants(owner, &parents)?;
    for key in ["_ROOT_DAEMON_PID_FILE", "_WEBDAV_DAEMON_PID_FILE"] {
        let path = Path::new(c.get(key));
        ensure(path.parent() == Some(run))?;
        if !path.try_exists()? {
            continue;
        }
        ensure(speedbackup_native_rs::host_identity(path)?)?;
        let extra = pid(read(path, 64, 0o7022)?.trim())?;
        ensure(extra != owner)?;
        workers.insert(extra);
    }
    let data = workers
        .into_iter()
        .map(|p| format!("{p}\n"))
        .collect::<String>();
    ensure(data.len() <= 65536)?;
    publish_file::publish_bytes_guarded(
        data.as_bytes(),
        &dir.join("workers"),
        Some(0o600),
        false,
        &mut || private(&dir),
    )?;
    Ok(())
}

fn log(dir: &Path, text: &str) {
    if let Ok(mut f) = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(O_NOFOLLOW_NATIVE | O_NONBLOCK)
        .open(dir.join("ui.log"))
    {
        if f.metadata()
            .is_ok_and(|m| m.is_file() && m.nlink() == 1 && m.uid() == 0 && m.mode() & 0o7077 == 0)
        {
            let _ = f.write_all(text.as_bytes());
        }
    }
}
fn ui(c: &Context, dir: &Path, text: &str) {
    log(dir, text);
    let output = text
        .split('\n')
        .map(|s| localized(c, s))
        .collect::<Vec<_>>()
        .join("\n");
    // Console output is best effort and must never delay the decision.
    let (tx, rx) = std::sync::mpsc::channel();
    if std::thread::Builder::new()
        .spawn(move || {
            let _ = io::stdout().lock().write_all(output.as_bytes());
            let _ = tx.send(());
        })
        .is_ok()
    {
        let _ = rx.recv_timeout(Duration::from_secs(1));
    }
}
struct Wake(String);
impl Drop for Wake {
    fn drop(&mut self) {
        let _ = fs::write("/sys/power/wake_unlock", format!("{}\n", self.0));
    }
}
fn active(deadline: Instant) -> Result {
    ensure(SignalWake::received() == 0 && Instant::now() < deadline)
}
fn bounded(cmd: &mut Command, deadline: Instant, output: bool) -> Result<String> {
    active(deadline)?;
    cmd.stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(if output {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = OwnedChild::spawn(cmd)?;
    let status = wait_events(
        &mut child,
        deadline.saturating_duration_since(Instant::now()),
        &[SignalWake::controller_fd()],
        || active(deadline),
    )?;
    ensure(status.success())?;
    let mut raw = String::new();
    if output {
        // PowerNotifyUtil emits a single short fixed-format receipt.
        child
            .stdout
            .take()
            .ok_or_else(bad)?
            .take(257)
            .read_to_string(&mut raw)?;
        ensure(raw.len() <= 256)?;
    }
    active(deadline)?;
    Ok(raw.trim_end_matches(['\n', '\r']).to_owned())
}
fn call(c: &Context, stage: &str, id: &str, deadline: Instant) -> Result<String> {
    let mut cmd = Command::new(c.get("DEX_APP_PROCESS_BIN"));
    cmd.envs(&c.vars)
        .args(["/system/bin", "com.xayah.dex.PowerNotifyUtil", stage, id]);
    parent_guard(&mut cmd);
    bounded(
        &mut cmd,
        deadline.min(Instant::now() + Duration::from_secs(55)),
        true,
    )
}
fn countdown(c: &Context, dir: &Path, deadline: Instant) -> Result<bool> {
    let work = dir.join("web-countdown");
    fs::DirBuilder::new().mode(0o700).create(&work)?;
    private(&work)?;
    let input = work.join("input");
    let result = work.join("result");
    let decision = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&input)?;
        file.write_all(
            "電腦關機倒數\nMODE\tpower-countdown\t30\nCHOICE\t1\t立即送出\nCHOICE\t0\t取消\n"
                .as_bytes(),
        )?;
        drop(file);
        let mut cmd = c.command(
            "speedscan",
            &[
                "menu-web",
                input.to_str().ok_or_else(bad)?,
                result.to_str().ok_or_else(bad)?,
                "--open",
            ],
        );
        for key in [
            "SPEEDBACKUP_WEB_CANCEL_ON_PAUSE",
            "SPEEDBACKUP_WEB_OWNER_PID",
            "SPEEDBACKUP_WEB_ORIGIN_SOCKET",
        ] {
            cmd.env_remove(key);
        }
        bounded(
            &mut cmd,
            deadline.min(Instant::now() + Duration::from_secs(100)),
            false,
        )?;
        Ok(read(&result, 16, 0o7077)? == "1\n")
    })();
    let _ = fs::remove_file(result);
    let _ = fs::remove_file(input);
    fs::remove_dir(work)?;
    decision
}
fn pairing(reply: &str) -> Result<Option<&str>> {
    let Some(fingerprint) = reply.strip_prefix("PAIRING_REQUIRED ") else {
        return Ok(None);
    };
    ensure(
        fingerprint.len() == 64
            && fingerprint
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f')),
    )?;
    Ok(Some(fingerprint))
}
fn notice(reply: &str) -> &'static str {
    match reply {
        "PAIRING_REQUIRED" => "首次使用請在電腦 Server 允許此手機配對；本次未送出關機。\n",
        "STATE waiting" | "STATE countdown" | "STATE deferred" => {
            "電腦已接受關機請求，可在電腦上取消或延後；尚未確認關機。\n"
        }
        "STATE shutting_down" => "電腦已提交關機操作；尚未確認電源關閉。\n",
        "NOTIFICATION_UNCERTAIN" => {
            "關機請求回覆未確認，為避免重複操作不會重送；請在電腦上確認狀態。\n"
        }
        "STATE simulated" => "Server 已完成預覽請求，不會真的關機。\n",
        "STATE cancelled" | "STATE closed" => "此請求已取消或結束，不會重新安排關機。\n",
        _ => "電腦關機通知未成功；已完成的備份／恢復結果不受影響。\n",
    }
}
pub(super) fn coordinate(c: &Context, id: &str) -> Result {
    let dir = job(id)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dir.join("coordinator"))?;
    let deadline = Instant::now() + Duration::from_secs(250);
    let show = |text: &str| ui(c, &dir, text);
    let mut attempted = false;
    let result = (|| -> Result {
        for worker in read(&dir.join("workers"), 65536, 0o7077)?.lines() {
            if Path::new("/proc")
                .join(pid(worker)?.to_string())
                .try_exists()?
            {
                show("無法確認工作程序已收尾，本次略過關機提示。\n");
                return Ok(());
            }
        }
        let ready = read(&dir.join("ready"), 32, 0o7077)?;
        let outcome = ready.trim();
        if outcome == "cancelled" {
            show("本輪作業已取消，本次不發送電腦關機請求。\n");
            return Ok(());
        }
        ensure(matches!(outcome, "success" | "partial" | "failed"))?;
        let tag = format!("speedbackup-power-{}-{id}", std::process::id());
        let _wake = if fs::write("/sys/power/wake_lock", format!("{tag} 300000000000\n")).is_ok() {
            Some(Wake(tag))
        } else {
            show("無法取得短期 CPU 喚醒鎖；熄屏可能延後關機倒數。\n");
            None
        };
        ensure(call(c, "offer", id, deadline)? == "AVAILABLE")?;
        show(if outcome == "success" {
            "\n本輪作業已完成。\n"
        } else {
            "\n本輪有失敗、部分完成或中斷，請先確認上述結果。\n"
        });
        show("已啟用備份／恢復後電腦關機。30 秒內可取消。\nApp 可選取消或立即送出；熄屏或切到背景仍會倒數，到期送出關機請求。\n");
        if !countdown(c, &dir, deadline)? {
            show("已取消本次電腦關機。\n");
            return Ok(());
        }
        show("送出電腦關機請求。\n");
        let until = deadline.min(Instant::now() + Duration::from_secs(120));
        let mut shown = None;
        while Instant::now() < until {
            ensure(read(&dir.join("ready"), 32, 0o7077)? == ready)?;
            attempted = true;
            let reply = call(c, "complete", id, until)?;
            let Some(fp) = pairing(&reply)? else {
                show(notice(&reply));
                return Ok(());
            };
            if let Some(ref previous) = shown {
                ensure(previous == fp)?;
            } else {
                shown = Some(fp.to_owned());
                show("首次配對：請在電腦 Server 核對並允許此手機。裝置指紋：\n");
                show(&format!("{fp}\n"));
                show("等待最長 120 秒；之後不需重複批准。\n");
            }
            active(deadline)?;
            wait_activity(
                &[],
                &[SignalWake::controller_fd()],
                Duration::from_secs(3).min(until.saturating_duration_since(Instant::now())),
                20,
            )?;
        }
        show(notice("PAIRING_REQUIRED"));
        Ok(())
    })();
    if result.is_err() {
        show(if attempted {
            "關機請求逾時或回覆未確認，可能已送達；請在電腦端確認，不會自動重送。\n"
        } else {
            "電腦關機服務檢查失敗或逾時，本次未發送關機請求；備份／恢復結果不受影響。\n"
        });
    }
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_explicit_pairing_can_poll_again() {
        for reply in [
            "",
            "NOTIFICATION_UNCERTAIN",
            "STATE waiting",
            "STATE cancelled",
            "REJECTED 500",
            "ALREADY_ATTEMPTED",
        ] {
            assert_eq!(pairing(reply).unwrap(), None);
        }
        assert!(pairing("PAIRING_REQUIRED bad").is_err());
        assert!(pairing(&format!("PAIRING_REQUIRED {}", "a".repeat(64)))
            .unwrap()
            .is_some());
    }
    #[test]
    fn worker_boundary() {
        let tree = BTreeMap::from([(50, 1), (9, 50), (51, 50), (60, 51), (5, 1)]);
        assert_eq!(descendants(50, &tree).unwrap(), BTreeSet::from([9, 51, 60]));
        assert!(descendants(50, &BTreeMap::from([(7, 8), (8, 7)])).is_err());
        for invalid in ["1", "0", "-1", "123/", "../22", " 4", "04"] {
            assert!(pid(invalid).is_err());
        }
        assert!(valid_id("01234567-89ab-cdef-0123-456789abcdef"));
        assert!(!valid_id("../01234567-89ab-cdef-0123-456789abcdef"));
    }
}
