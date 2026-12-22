//! Ordered guard release. A failed transport never licenses a second mutation.
use super::*;

fn append(out: &mut String, text: &str) {
    out.push_str(text);
    if !text.is_empty() && !text.ends_with('\n') {
        out.push('\n');
    }
}

fn one<'a>(raw: &'a str, prefix: &str) -> Option<&'a str> {
    let mut rows = raw.lines().filter(|line| line.starts_with(prefix));
    let line = rows.next()?;
    rows.next().is_none().then_some(line)
}

fn receipt<'a>(raw: &'a str, op: &str, token: i32) -> Option<Vec<&'a str>> {
    let mut rows = raw
        .lines()
        .filter(|row| row.starts_with("SBRESULT\t") && row.split('\t').nth(2) == Some(op));
    let f: Vec<_> = rows.next()?.split('\t').collect();
    let number = |v: &str| v == "-" || v.parse::<i32>().is_ok_and(|n| n >= 0 && n.to_string() == v);
    if rows.next().is_some()
        || f.len() != 15
        || f[1] != "1"
        || !matches!((f[3], f[4]), ("ok", "0") | ("failed", "1"))
        || (token >= 0 && f[5] != token.to_string())
        || !f[5..11].iter().all(|n| number(n))
        || !f[11..13]
            .iter()
            .all(|v| matches!(*v, "true" | "false" | "-"))
        || !number(f[13])
        || f[14].is_empty()
        || !f[14]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
    {
        return None;
    }
    Some(f)
}

pub(super) fn restored(raw: &str, op: &str, token: i32) -> bool {
    is_ok(raw, op)
        && receipt(raw, op, token).is_some_and(|row| row[11] == "true" && row[12] == "true")
}

pub(super) fn observer_restored(raw: &str) -> bool {
    ![
        "_FAILED",
        "_REJECTED",
        "stateRetained=true",
        "stateDeleted=false",
    ]
    .iter()
    .any(|s| raw.contains(*s))
        && ([
            "PROCESS_OBSERVER_DONE ",
            "PROCESS_OBSERVER_STOP_MISSING",
            "APP_WAKE_BLOCK_STOP_MISSING",
            "APP_WAKE_BLOCK_PERSISTENT_RESTORE_MISSING",
        ]
        .iter()
        .any(|s| raw.contains(*s))
            || (raw.contains("stateDeleted=true")
                && [
                    "APP_WAKE_BLOCK_STOP_OK",
                    "APP_WAKE_BLOCK_PERSISTENT_RESTORE_DONE",
                    "PROCESS_OBSERVER_STOP",
                ]
                .iter()
                .any(|s| raw.contains(*s))))
}

pub(super) fn kill_ok(raw: &str) -> bool {
    one(raw, "CGROUP_NATIVE_KILL_DONE ").is_some_and(|line| {
        line.starts_with("CGROUP_NATIVE_KILL_DONE ok=true ")
            && field(line, "remain") == "0"
            && field(line, "timedOut") == "false"
    })
}

pub(super) fn kill(
    _state: &mut State,
    user: i32,
    pkg: &str,
    pid: i32,
    timeout: i32,
    owner: &str,
) -> Out {
    if user < 0 || !valid_pkg(pkg) {
        return Err(invalid());
    }
    if audio(user, pkg).unwrap_or(true) {
        return Ok(
            "CGROUP_NATIVE_KILL_DONE ok=false reason=audio_playback_guard remain=-1\n".into(),
        );
    }
    let start = Instant::now();
    let timeout = if (100..=3000).contains(&timeout) {
        timeout
    } else {
        700
    };
    let pid = if pid > 0 { pid } else { -1 };
    let owner = sanitize(&safe_word(if owner.trim().is_empty() {
        "native-kill"
    } else {
        owner
    }));
    let mut out=format!("CGROUP_NATIVE_KILL_BEGIN user={user} package={pkg} eventPid={pid} timeoutMs={timeout} owner={owner} requiredCap=kill-package-live-rescan-v1\n");
    let raw = native(
        &format!("KILL_PKG {pkg} {user} {pid} {timeout}"),
        (timeout + 900).max(1200) as u64,
    );
    let r = match raw {
        Ok(r) => r,
        Err(_) => {
            let _=writeln!(out,"CGROUP_NATIVE_KILL_DONE ok=false package={pkg} user={user} eventPid={pid} owner={owner} reason=native_command_failed remain=-1 noRetry=true elapsedMs={}", start.elapsed().as_millis());
            return Ok(out);
        }
    };
    append(&mut out, &r);
    let done = one(&r, "CGFREEZER_KILL_PKG_DONE ").unwrap_or_default();
    let remain = field(done, "remain").parse::<i32>().unwrap_or(-1);
    let signaled = field(done, "signaled").parse::<u32>().unwrap_or_default();
    let passes = field(done, "passes").parse::<u32>().unwrap_or_default();
    let ok = field(done, "ok") == "true"
        && remain == 0
        && field(done, "package") == pkg
        && field(done, "user") == user.to_string()
        && field(done, "eventPid") == pid.to_string();
    let reason = match field(done, "reason") {
        "" => "native_command_failed",
        v => v,
    };
    let _=writeln!(out,"CGROUP_NATIVE_KILL_DONE ok={ok} package={pkg} user={user} eventPid={pid} owner={owner} helper=cgfreezer viaDaemon=true exit=0 timedOut=false remain={remain} signaled={signaled} passes={passes} reason={} elapsedMs={}",sanitize(reason),start.elapsed().as_millis());
    Ok(out)
}

fn pids(csv: &str) -> bool {
    !csv.is_empty()
        && csv.split(',').all(|v| {
            v.parse::<i32>()
                .is_ok_and(|pid| pid > 0 && pid.to_string() == v)
        })
}

pub(super) fn resume(user: i32, pkg: &str, csv: &str) -> io::Result<bool> {
    if user < 0 || !valid_pkg(pkg) || !pids(csv) {
        return Err(invalid());
    }
    let command = format!("RESUME_PIDS {pkg} {user} {csv}");
    if command.len() >= 4095 {
        return Err(invalid());
    }
    Ok(native(&command, 1500)?.trim() == "CGFREEZER_RESUME_DONE ok=true pidfdRequired=true")
}

pub(super) fn wchan(user: i32, pkg: &str, expect: &str) -> Out {
    if user < 0 || !valid_pkg(pkg) || !matches!(expect, "thawed" | "frozen" | "not-frozen" | "any")
    {
        return Err(invalid());
    }
    let csv = dex("wchan", &[&user.to_string(), pkg, expect])?;
    let csv = csv.trim();
    let mut raw = String::new();
    if csv != "none" {
        append(&mut raw, &wchan_pids(user, csv, expect)?);
    }
    let _ = writeln!(
        raw,
        "PROCESS_OBSERVER_WCHAN_READY user={user} package={pkg} expect={expect} pids={csv}"
    );
    Ok(raw)
}

pub(super) fn wchan_pids(user: i32, csv: &str, expect: &str) -> Out {
    if user < 0 || !pids(csv) || !matches!(expect, "thawed" | "frozen" | "not-frozen" | "any") {
        return Err(invalid());
    }
    let command = format!("WCHAN_PID_LIST {user} {csv} {expect}");
    if command.len() >= 4095 {
        return Err(invalid());
    }
    let reply = native(&command, 1500)?;
    let done = one(&reply, "CGFREEZER_WCHAN_DONE ").ok_or_else(invalid)?;
    let user = user.to_string();
    let mut expected = csv.split(',');
    for row in reply
        .lines()
        .filter(|r| r.starts_with("CGFREEZER_WCHAN_ENTRY "))
    {
        if expected.next() != Some(field(row, "pid"))
            || field(row, "user") != user
            || field(row, "expect") != expect
            || !matches!(field(row, "match"), "true" | "false")
        {
            return Err(invalid());
        }
    }
    if expected.next().is_some()
        || reply.lines().last() != Some(done)
        || field(done, "user") != user
        || field(done, "expect") != expect
        || !matches!(field(done, "ok"), "true" | "false")
    {
        return Err(invalid());
    }
    Ok(reply)
}

fn mismatch(raw: &str) -> bool {
    one(raw, "CGFREEZER_WCHAN_DONE ").is_some_and(|line| field(line, "ok") == "false")
}

fn mismatched_leaf(row: &str, pid: i32, uid: i32) -> bool {
    row.starts_with("CGFREEZER_WCHAN_ENTRY ")
        && field(row, "match") == "false"
        && field(row, "freezeKind") == "v2"
        && field(row, "pid") == pid.to_string()
        && field(row, "uid") == uid.to_string()
}

fn preserved(s: &Session, raw: &str) -> io::Result<bool> {
    let done = one(raw, "CGFREEZER_WCHAN_DONE ").ok_or_else(invalid)?;
    let expected = field(done, "mismatch")
        .parse::<usize>()
        .map_err(|_| invalid())?;
    let mut seen = BTreeSet::new();
    if field(done, "reason") != "expect_mismatch" || expected == 0 {
        return Err(invalid());
    }
    for row in raw
        .lines()
        .filter(|r| r.starts_with("CGFREEZER_WCHAN_ENTRY ") && field(r, "match") == "false")
    {
        let pid = field(row, "pid").parse::<i32>().map_err(|_| invalid())?;
        let uid = field(row, "uid").parse::<i32>().map_err(|_| invalid())?;
        if !mismatched_leaf(row, pid, uid) || !seen.insert(pid) {
            return Ok(false);
        }
        let Some(e) = s
            .entries
            .iter()
            .find(|e| e.kept && e.pid == pid && e.uid == uid && e.birth > 0)
        else {
            return Ok(false);
        };
        if journal(&format!("PROC {pid}"), &[])?.trim() != format!("{uid} {}", e.birth) {
            return Ok(false);
        }
    }
    Ok(seen.len() == expected)
}

pub(super) fn correct(user: i32, pkg: &str, timeout: i32) -> Out {
    if user < 0 || !valid_pkg(pkg) || !(0..=60000).contains(&timeout) {
        return Err(invalid());
    }
    let mut state = locked()?;
    if !state.active(user, pkg, -1).is_empty() {
        return Err(invalid());
    }
    let mut out = release::restore_package(&mut state, user, pkg, "local-read-corrective", false)?;
    if !restored(&out, "cgroup-restore-package", -1) {
        return Ok(out);
    }
    let reply = native(
        &format!("THAW_PKG {pkg} {user} {timeout}"),
        (timeout + 500).max(1500) as u64,
    )?;
    let done = one(&reply, "CGFREEZER_THAW_PKG_DONE ").ok_or_else(invalid)?;
    if field(done, "package") != pkg
        || field(done, "user") != user.to_string()
        || field(done, "ok") != "true"
    {
        return Err(invalid());
    }
    append(&mut out, &reply);
    Ok(out)
}

// A backup may correct only the exact v2 leaf it previously saw thawed,
// never the whole package or parent. The native worker checks birth again.
fn corrective_leaf(
    s: &Session,
    raw: &str,
    timeout: i32,
    verify: bool,
    out: &mut String,
) -> io::Result<bool> {
    if s.owner != "backup_app_scope" || !mismatch(raw) {
        return Ok(false);
    }
    let state = locked()?;
    if !state.active(s.user, &s.pkg, -1).is_empty() {
        return Ok(false);
    }
    let mut corrected = false;
    for e in &s.entries {
        let (pid, uid, birth, path) = (e.pid, e.uid, e.birth, e.path.as_str());
        if !e.saw_thaw
            || e.kept
            || e.original != "0"
            || pid <= 1
            || uid < 10000
            || uid / 100000 != s.user
            || birth <= 0
            || !path.ends_with(&format!("/pid_{pid}/cgroup.freeze"))
            || path
                .bytes()
                .any(|b| b.is_ascii_whitespace() || matches!(b, b',' | b':' | 0))
            || !raw.lines().any(|row| mismatched_leaf(row, pid, uid))
        {
            continue;
        }
        let control = format!("CORRECT\n{pid}\t{uid}\t{birth}\t{}\t{path}\t\t", s.pkg);
        match journal(&control, &[])?.as_str() {
            "true" => (),
            "false" => continue,
            _ => return Err(invalid()),
        }
        if verify {
            let _ = writeln!(out, "CGROUP_BACKUP_CORRECTIVE_STILL_FROZEN pid={pid}");
            return Ok(true);
        }
        let plan = format!("{pid}:{uid}:{birth}:{path}");
        if plan.len() > 3600
            || !Path::new(path).exists()
            || journal(&format!("CHECK_PIDS\n{pid} {uid} {birth}"), &[])?.trim() != "1"
        {
            return Err(invalid());
        }
        let reply = native(
            &format!("THAW_BATCH {} {} {timeout} {plan}", s.pkg, s.user),
            timeout as u64 + 2700,
        )?;
        let _ = writeln!(
            out,
            "CGROUP_BACKUP_CORRECTIVE_NATIVE_BATCH output={}",
            sanitize(&reply)
        );
        if one(&reply, "CGFREEZER_THAW_BATCH_ENTRY ")
            != Some(format!("CGFREEZER_THAW_BATCH_ENTRY index=0 pid={pid} ok=true").as_str())
            || one(&reply, "CGFREEZER_THAW_BATCH_DONE ")
                != Some("CGFREEZER_THAW_BATCH_DONE ok=true checked=1 restored=1 failed=0")
        {
            let _ = writeln!(out, "CGROUP_BACKUP_CORRECTIVE_FAILED pid={pid}");
            return Err(invalid());
        }
        corrected = true;
    }
    Ok(corrected)
}

fn number(value: &str, max: i32) -> io::Result<i32> {
    value
        .parse::<i32>()
        .ok()
        .filter(|v| (0..=max).contains(v))
        .ok_or_else(invalid)
}

struct Request<'a> {
    user: i32,
    pkg: &'a str,
    observer: i32,
    cgroup: i32,
    net: i32,
    timeout: i32,
    attempts: i32,
    paused: &'a str,
    sample: bool,
    thaw: i32,
    verify: bool,
}

impl<'a> Request<'a> {
    fn parse(args: &'a [String]) -> io::Result<Self> {
        if !matches!(args.len(), 9 | 12)
            || !valid_pkg(&args[2])
            || args[2].split('.').any(str::is_empty)
            || (args[8] != "-" && !pids(&args[8]))
        {
            return Err(invalid());
        }
        let n = |i: usize, max, default| args.get(i).map_or(Ok(default), |s| number(s, max));
        Ok(Self {
            user: n(1, i32::MAX, 0)?,
            pkg: &args[2],
            observer: n(3, i32::MAX, 0)?,
            cgroup: n(4, i32::MAX, 0)?,
            net: n(5, i32::MAX, 0)?,
            timeout: n(6, 60000, 0)?,
            attempts: n(7, 2, 0)?,
            paused: &args[8],
            sample: n(9, 1, 1)? == 1,
            thaw: n(10, 60000, 700)?,
            verify: n(11, 1, 0)? == 1,
        })
    }

    fn observer(&self, out: &mut String) -> io::Result<bool> {
        if self.observer == 0 {
            return Ok(true);
        }
        let raw = dex(
            "observerStop",
            &[&self.observer.to_string(), &self.user.to_string(), self.pkg],
        )?;
        append(out, &raw);
        let ok = if raw.starts_with("PROCESS_OBSERVER_STOP_MISSING ") {
            is_ok(&raw, "wake-restore-observer")
                && receipt(&raw, "wake-restore-observer", self.observer).is_some()
        } else {
            restored(&raw, "observer-stop", self.observer)
        };
        Ok(ok && observer_restored(&raw))
    }

    fn network(&self, out: &mut String) -> io::Result<bool> {
        if self.net == 0 {
            return Ok(true);
        }
        let user = self.user.to_string();
        let raw = dex("netStop", &[&self.net.to_string(), &user, self.pkg])?;
        append(out, &raw);
        if restored(&raw, "uidnet-stop", self.net) {
            return Ok(true);
        }
        // Only an explicit failure receipt permits the persisted recovery
        // path. A lost reply may have already released this guard.
        if !receipt(&raw, "uidnet-stop", self.net).is_some_and(|f| f[3] == "failed" && f[4] == "1")
            || raw.contains("_REJECTED")
        {
            return Ok(false);
        }
        let recovery = dex("netRestore", &[&user, self.pkg])?;
        append(out, &recovery);
        Ok(restored(&recovery, "uidnet-stop", -1))
    }

    fn thawed(&self, out: &mut String) -> Out {
        let w = wchan(self.user, self.pkg, "thawed").inspect_err(|_| {
            out.push_str("PROCESS_OBSERVER_WCHAN_ERROR reason=native_response\n")
        })?;
        append(out, &w);
        Ok(w)
    }

    fn cgroup(&self, out: &mut String) -> io::Result<bool> {
        if self.cgroup == 0 {
            return Ok(true);
        }
        let (raw, scope) = {
            let mut state = locked()?;
            release::stop_snapshot(&mut state, self.cgroup, self.user, self.pkg)?
        };
        append(out, &raw);
        // Even when no leaf was armed the stop must have acknowledged END.
        // No second stop, rescue or corrective mutation on an uncertain reply.
        if !restored(&raw, "cgroup-stop", self.cgroup) {
            return Ok(false);
        }
        let scope = scope.filter(|s| {
            s.primary() && s.token == self.cgroup && s.user == self.user && s.pkg == self.pkg
        });
        let restore = scope
            .as_ref()
            .is_some_and(|s| s.owner == "restore_app_scope");
        if self.sample {
            let mut w = self.thawed(out)?;
            if let Some(s) = scope.as_ref() {
                if restore {
                    let mut attempts = self.attempts;
                    while mismatch(&w) && !preserved(s, &w)? {
                        if attempts == 0 {
                            out.push_str("GUARD_RELEASE_WCHAN_MISMATCH_RETAINED\n");
                            return Ok(false);
                        }
                        attempts -= 1;
                        let correction = correct(self.user, self.pkg, self.thaw)?;
                        append(out, &correction);
                        if !restored(&correction, "cgroup-restore-package", -1) {
                            return Ok(false);
                        }
                        w = self.thawed(out)?;
                    }
                } else {
                    let mut corrected = false;
                    for _ in 0..self.attempts {
                        if !corrective_leaf(s, &w, self.thaw, false, out)? {
                            break;
                        }
                        corrected = true;
                        w = self.thawed(out)?;
                    }
                    if corrected && corrective_leaf(s, &w, self.thaw, true, out)? {
                        out.push_str("GUARD_BACKUP_CORRECTIVE_UNCONFIRMED\n");
                        return Ok(false);
                    }
                }
            }
        }
        if !restore {
            let _ = writeln!(out, "GUARD_RELEASE_VERIFIED_BASELINE token={}", self.cgroup);
        }
        Ok(true)
    }
}

fn timing(out: &mut String, stage: &str, previous: &mut Instant) {
    let now = Instant::now();
    let _ = writeln!(
        out,
        "GUARD_RELEASE_STAGE stage={stage} elapsedMs={}",
        now.duration_since(*previous).as_millis()
    );
    *previous = now;
}

pub(super) fn release(args: &[String]) -> Out {
    let op = "backup-guard-release";
    let Ok(r) = Request::parse(args) else {
        return Ok(
            "GUARD_RELEASE_REJECTED\n".to_owned() + &result(op, false, -1, [-1; 5], None, None)
        );
    };
    let mut out = String::new();
    let start = Instant::now();
    let mut last = start;
    if r.cgroup != 0 {
        match locked().and_then(|mut state| {
            refresh::run(
                &mut state,
                r.user,
                r.pkg,
                "local_read_complete",
                r.timeout,
                -1,
                false,
                0,
                None,
            )
        }) {
            Ok(raw) => append(&mut out, &raw),
            Err(_) => out.push_str("GUARD_REFRESH_UNAVAILABLE\n"),
        }
    }
    timing(&mut out, "refresh", &mut last);
    // A mismatch before stop is observation only: never refreeze here.
    if r.cgroup != 0 && r.sample {
        match wchan(r.user, r.pkg, "frozen") {
            Ok(raw) => append(&mut out, &raw),
            Err(_) => out.push_str("PROCESS_OBSERVER_WCHAN_ERROR reason=native_response\n"),
        }
    }
    timing(&mut out, "preConfirm", &mut last);
    let observer_ok = r.observer(&mut out).unwrap_or_else(|_| {
        out.push_str("GUARD_OBSERVER_EXCEPTION\n");
        false
    });
    timing(&mut out, "observer", &mut last);
    if r.verify {
        match dex("verify", &[&r.user.to_string(), r.pkg]) {
            Ok(raw) => append(&mut out, &raw),
            Err(_) => out.push_str("GUARD_STATUS_UNAVAILABLE\n"),
        }
    }
    // Always unwind independent guards even if an earlier stage failed.
    let cgroup_ok = r.cgroup(&mut out).unwrap_or_else(|_| {
        out.push_str("GUARD_CGROUP_EXCEPTION\n");
        false
    });
    timing(&mut out, "cgroup", &mut last);
    let net_ok = r.network(&mut out).unwrap_or_else(|_| {
        out.push_str("GUARD_NET_EXCEPTION\n");
        false
    });
    timing(&mut out, "net", &mut last);
    let resume_ok = r.paused == "-" || resume(r.user, r.pkg, r.paused).unwrap_or(false);
    timing(&mut out, "resume", &mut last);
    let ok = observer_ok && cgroup_ok && net_ok && resume_ok;
    let _=writeln!(out,"GUARD_RELEASE_RECEIPT user={} package={} observer={} cgroup={} net={} observerOk={observer_ok} cgroupOk={cgroup_ok} netOk={net_ok} resumeOk={resume_ok} totalMs={}",r.user,r.pkg,r.observer,r.cgroup,r.net,start.elapsed().as_millis());
    out.push_str(&result(
        op,
        ok,
        -1,
        [-1; 5],
        Some((ok, ok)),
        Some((r.user, r.pkg)),
    ));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validate_before_any_release() {
        let args = "backupGuardRelease 0 example.app 1 2 3 1000 1 11,12 1 700 0"
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        assert!(Request::parse(&args).is_ok());
        for (i, bad) in [
            (1, "-1"),
            (2, "example..app"),
            (3, "-1"),
            (6, "60001"),
            (7, "3"),
            (8, "11,0"),
            (8, "11,2147483648"),
            (9, "2"),
            (10, "-1"),
            (11, "-1"),
        ] {
            let mut changed = args.clone();
            changed[i] = bad.into();
            assert!(Request::parse(&changed).is_err());
        }
    }
    #[test]
    fn require_exact_receipts() {
        let done = "CGROUP_NATIVE_KILL_DONE ok=true package=example.app remain=0 timedOut=false\n";
        assert!(kill_ok(done));
        assert!(!kill_ok(&format!("{done}{done}")));
        assert!(!kill_ok(&done.replace("remain=0", "remain=1")));
        let w = "CGFREEZER_WCHAN_ENTRY match=false freezeKind=v2 pid=123 uid=10123";
        assert!(mismatched_leaf(w, 123, 10123));
        assert!(!mismatched_leaf(w, 12, 10123));
        assert!(!mismatched_leaf(w, 123, 1012));
        assert!(!mismatched_leaf(&w.replace("v2", "v1"), 123, 10123));
        assert!(!observer_restored(
            "PROCESS_OBSERVER_STOP_MISSING stateRetained=true"
        ));
        let r = result("cgroup-stop", true, 2, [-1; 5], Some((true, true)), None);
        assert!(restored(&r, "cgroup-stop", 2));
        assert!(!restored(
            &r.replace("\t2\t-", "\t2\tbad"),
            "cgroup-stop",
            2
        ));
        assert!(!restored(
            &format!("{r}SBRESULT\t2\tcgroup-stop"),
            "cgroup-stop",
            2
        ));
        assert!(!restored(&r, "cgroup-stop", 3));
        assert!(!restored(&format!("{r}{r}"), "cgroup-stop", 2));
    }
}
