//! Refresh the active owner. Re-submit an exact event only after the
//! daemon explicitly reports that it rejected the target before mutation.
use super::*;

const NOT_READY: &str = "CGFREEZER_FREEZE_PKG_DONE ok=false reason=target_not_ready";
const ENTRY: &str = "CGFREEZER_FREEZE_PKG_ENTRY ";
const DONE: &str = "CGFREEZER_FREEZE_PKG_DONE ";

fn attr<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_ascii_whitespace()
        .find_map(|s| s.split_once('=').filter(|p| p.0 == key).map(|p| p.1))
}

fn count(line: &str, key: &str) -> Option<usize> {
    attr(line, key)?.parse().ok()
}

#[derive(Debug, PartialEq, Eq)]
enum Status {
    Idle,
    Complete,
    Partial,
}

fn classify(done: &str, verified: usize) -> Status {
    if count(done, "failed") != Some(0)
        || count(done, "frozen") != Some(verified)
        || count(done, "checked") != Some(verified)
        || attr(done, "noRetry") == Some("true")
    {
        return Status::Partial;
    }
    if verified == 0
        && attr(done, "reason") == Some("no_alive_pid")
        && attr(done, "ok") == Some("false")
        && count(done, "scanned") == Some(0)
    {
        Status::Idle
    } else if verified > 0
        && attr(done, "ok") == Some("true")
        && count(done, "scanned").is_some_and(|n| n >= verified)
    {
        Status::Complete
    } else {
        Status::Partial
    }
}
fn mode(main: bool, v1: bool) -> &'static str {
    match (main, v1) {
        (true, true) => "observer-main-v1",
        (true, false) => "observer-main-v2",
        (false, true) => "observer-v1",
        (false, false) => "observer-v2",
    }
}

fn event(s: &Session, uid: i32, pid: i32) -> Out {
    let value = native(
        &format!(
            "SCOPE_OBSERVER_EVENT {} {} {uid} {} {pid} refresh",
            s.user, s.pkg, s.token
        ),
        3000,
    )?;
    match value.strip_prefix("CGFREEZER_SCOPE result=") {
        Some(v @ ("INVALIDATED" | "COVERED" | "TARGET" | "RESCAN")) => Ok(v.into()),
        _ => Err(invalid()),
    }
}
fn same_main(pid: i32, birth: i64, uid: i32, pkg: &str) -> bool {
    if proc_birth(pid) != birth {
        return false;
    }
    let Ok(status) = fs::read_to_string(format!("/proc/{pid}/status")) else {
        return false;
    };
    let actual = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|line| line.split_ascii_whitespace().next()?.parse::<i32>().ok());
    actual == Some(uid)
        && fs::read(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|v| v.split(|&b| b == 0).next() == Some(pkg.as_bytes()))
        && proc_birth(pid) == birth
}

// Only INVALIDATED may defer a pending logd start until argv rename.
fn request(
    s: &Session,
    timeout: i32,
    pid: i32,
    exact: bool,
    birth: i64,
    main: bool,
    logd_start: bool,
) -> io::Result<Option<String>> {
    let base = format!("FREEZE_PKG_REFRESH {} {} {timeout}", s.pkg, s.user);
    let birth = if exact {
        birth
    } else if pid > 1 {
        proc_birth(pid)
    } else {
        -1
    };
    if pid <= 1 || birth <= 0 {
        return if exact {
            Err(invalid())
        } else {
            native(&base, 30000).map(Some)
        };
    }
    let target = format!("{base} {pid} {birth} {}", s.token);
    let command = if exact {
        format!("{target} {}", mode(main, s.v1))
    } else {
        target.clone()
    };
    let mut raw = native(&command, 30000)?;
    if raw == NOT_READY {
        if exact {
            let uid = s.entries.first().ok_or_else(invalid)?.uid;
            if !same_main(pid, birth, uid, &s.pkg) {
                return Err(invalid());
            }
            raw = if main && s.v1 {
                native(&format!("{target} observer-reconcile-v1"), 30000)?
            } else if matches!(event(s, uid, pid)?.as_str(), "TARGET" | "RESCAN") {
                native(&command, 30000)?
            } else {
                return Err(invalid());
            };
            if raw == NOT_READY {
                return Err(invalid());
            }
        } else {
            if logd_start && (s.v1 || s.v2) {
                if let Some(first) = s.entries.first() {
                    if event(s, first.uid, pid)? == "INVALIDATED" {
                        return Ok(None);
                    }
                }
            }
            raw = native(&base, 30000)?;
        }
    }
    Ok(Some(raw))
}

fn key(e: &Entry) -> (i32, i32, i64, &str) {
    (e.pid, e.uid, e.birth, &e.path)
}

fn verified_row(s: &Session, line: &str) -> io::Result<Entry> {
    let pid: i32 = field(line, "pid").parse().map_err(|_| invalid())?;
    let uid: i32 = field(line, "uid").parse().map_err(|_| invalid())?;
    let birth: i64 = field(line, "startTime").parse().map_err(|_| invalid())?;
    let path = field(line, "path");
    let process = field(line, "process");
    if pid <= 1
        || uid < 10000
        || uid / 100000 != s.user
        || birth <= 0
        || field(line, "user").parse::<i32>().ok() != Some(s.user)
        || field(line, "package") != s.pkg
        || !path.starts_with('/')
        || process.is_empty()
        || field(line, "rc") != "0"
    {
        return Err(invalid());
    }
    if process != s.pkg
        && !process
            .strip_prefix(s.pkg.as_str())
            .is_some_and(|v| v.starts_with(':'))
        && journal(&format!("PACKAGE {pid} {uid} {} {process}", s.pkg), &[])? != "true"
    {
        return Err(invalid());
    }
    let before = field(line, "beforeFreeze") == "1";
    let frozen = before || field(line, "beforeFrozen") == "1";
    Ok(Entry {
        token: s.token,
        user: s.user,
        pkg: s.pkg.clone(),
        started: s.started,
        owner: s.owner.clone(),
        pid,
        uid,
        birth,
        path: path.into(),
        process: process.into(),
        original: if before { "1" } else { "0" }.into(),
        frozen: if frozen { "1" } else { "0" }.into(),
        ..Entry::default()
    })
}

fn inherited(s: &Session, e: &Entry, line: &str) -> bool {
    if !s.primary()
        || field(line, "mutation") != "false"
        || field(line, "beforeFreeze") != "0"
        || field(line, "beforeFrozen") != "1"
        || field(line, "scopeToken").parse::<i32>().ok() != Some(s.token)
        || !field(line, "parent").starts_with('/')
    {
        return false;
    }
    let op = format!(
        "INHERITED\n{}\t{}\t{}\t{}\t{}\t{}\t{}",
        e.pid,
        e.uid,
        e.birth,
        s.pkg,
        e.path,
        field(line, "parent"),
        e.process
    );
    journal(&op, &[]).is_ok_and(|v| v == "true")
}

// Already-managed v1 leaves never replace their original restore path.
fn observe(s: &mut Session, line: &str, raw: &str, changes: &mut Vec<Entry>) -> io::Result<i32> {
    let mut e = verified_row(s, line)?;
    let pid = e.pid;
    if field(line, "inheritedManaged") == "true" {
        if !inherited(s, &e, line) {
            return Err(invalid());
        }
        for old in &mut s.entries {
            if key(old) == key(&e) && old.original == "1" {
                old.saw_thaw = true
            }
        }
        return Ok(pid);
    }
    if field(line, "existingManaged") == "true" {
        if field(line, "mutation") != "false"
            || !e
                .path
                .ends_with(&format!("/speedbackup_frozen_{pid}/cgroup.procs"))
        {
            return Err(invalid());
        }
        let old = s
            .entries
            .iter_mut()
            .find(|old| {
                old.pid == pid
                    && old.uid == e.uid
                    && old.birth == e.birth
                    && old.path.ends_with("/cgroup.procs")
                    && old.process == e.process
            })
            .ok_or_else(invalid)?;
        old.managed = e.path;
        return Ok(pid);
    }
    if e.path.ends_with("/cgroup.procs") {
        e.managed = managed_path(raw, pid);
    }
    if let Some(old) = s.entries.iter().find(|old| key(old) == key(&e)) {
        if old.original == e.original || e.original != "0" {
            return Ok(pid);
        }
        // A transferred journal may predate the active recipient.
        e.started = old.started;
    }
    changes.push(e);
    Ok(pid)
}

fn restore_annotations(s: &Session, changes: &[Entry], receipt: &str) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for line in receipt.lines() {
        let mut e = Entry::decode(line)?;
        if e.token != s.token
            || e.user != s.user
            || e.pkg != s.pkg
            || e.owner != s.owner
            || entries.iter().any(|v| key(v) == key(&e))
        {
            return Err(invalid());
        }
        if let Some(old) = s.entries.iter().chain(changes).find(|v| key(v) == key(&e)) {
            e.managed = old.managed.clone();
            e.saw_thaw = old.saw_thaw || old.original == "1" && e.original == "0";
            e.kept = old.kept;
        }
        entries.push(e);
    }
    Ok(entries)
}
fn commit(s: &mut Session, changes: &[Entry], out: &mut String) -> io::Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let receipt = journal(&format!("REFRESH {}", s.token), changes)?;
    let entries = restore_annotations(s, changes, &receipt)?;
    for prior in s.entries.iter().chain(changes) {
        let row = entries
            .iter()
            .find(|v| key(v) == key(prior))
            .ok_or_else(invalid)?;
        if prior.process != row.process
            || prior.started != row.started
            || (prior.original == "0"
                && prior.frozen == "0"
                && row.original != "0"
                && prior.path.ends_with("/cgroup.freeze"))
        {
            return Err(invalid());
        }
    }
    for entry in &entries {
        if entry.saw_thaw
            && s.entries
                .iter()
                .any(|v| key(v) == key(entry) && v.original == "1" && entry.original == "0")
        {
            let _ = writeln!(
                out,
                "CGROUP_REFRESH_THAW_OBSERVED pid={} release=0",
                entry.pid
            );
        }
    }
    s.entries = entries;
    Ok(())
}

// A failed publish may already have committed. Read back first. Never
// roll back a shared leaf, replay REFRESH, or discard the durable journal.
fn recover(s: &mut Session, changes: &[Entry], timeout: i32, out: &mut String) -> io::Result<()> {
    let saved = journal(&format!("READ {}", s.token), &[])?;
    let durable = restore_annotations(s, changes, &saved)?;
    if s.entries
        .iter()
        .any(|e| !durable.iter().any(|d| key(e) == key(d)))
    {
        return Err(invalid());
    }
    let mut rollback = Session::default();
    for e in changes {
        if !durable.iter().any(|d| key(e) == key(d)) {
            rollback.entries.push(e.clone());
        }
    }
    s.entries = durable;
    if !rollback.entries.is_empty() {
        if !matches!(
            release::thaw(
                &mut rollback,
                timeout,
                out,
                "CGROUP_FREEZE_REFRESH_ROLLBACK"
            ),
            Ok((_, _, 0, _))
        ) {
            // Retain every unresolved birth in the coordinator and on disk.
            s.entries.extend(rollback.entries.iter().cloned());
            journal(&format!("ADD {}", s.token), &rollback.entries)?;
            return Err(invalid());
        }
    }
    Ok(())
}

struct Observations<'a> {
    done: &'a str,
    status: Status,
    changes: Vec<Entry>,
    alive: BTreeSet<i32>,
}
fn parse<'a>(s: &mut Session, raw: &'a str) -> Observations<'a> {
    let mut done = "";
    let mut alive = BTreeSet::new();
    let mut changes = Vec::new();
    let mut valid = !raw.contains("noRetry=true");
    for line in raw.lines() {
        if line.starts_with(DONE) {
            valid &= done.is_empty()
                && field(line, "package") == s.pkg
                && field(line, "user").parse::<i32>().ok() == Some(s.user);
            done = line;
        } else if line.starts_with(ENTRY) {
            valid &= done.is_empty() && field(line, "ok") == "true";
            if field(line, "ok") == "true" {
                match observe(s, line, raw, &mut changes) {
                    Ok(pid) => valid &= alive.insert(pid),
                    Err(_) => valid = false,
                }
            }
        }
    }
    // Partial responses still contain real mutations and must be committed.
    let status = if valid {
        classify(done, alive.len())
    } else {
        Status::Partial
    };
    Observations {
        done,
        status,
        changes,
        alive,
    }
}

fn failure(reason: &str) -> String {
    format!(
        "CGROUP_FREEZE_PRIMARY_REFRESH_DONE ok=false reason={reason}\n{}",
        result("cgroup-refresh", false, -1, [-1; 5], None, None)
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn run(
    state: &mut State,
    user: i32,
    pkg: &str,
    reason: &str,
    timeout: i32,
    pid: i32,
    exact: bool,
    birth: i64,
    main_token: Option<i32>,
) -> Out {
    if user < 0 || !valid_pkg(pkg) {
        return Ok(failure("bad_args"));
    }
    if audio(user, pkg).unwrap_or(true) {
        return Ok(failure("audio_playback_guard"));
    }
    let start = Instant::now();
    let timeout = if (100..=5000).contains(&timeout) {
        timeout
    } else {
        1000
    };
    let tokens = state.active(user, pkg, -1);
    if main_token.is_some_and(|t| !exact || tokens.as_slice() != [t])
        || exact && (pid <= 1 || birth <= 0 || tokens.len() != 1)
    {
        return Ok(failure("invalid_owner"));
    }
    let mut out = String::new();
    if !exact {
        let _=writeln!(out,"CGROUP_FREEZE_PRIMARY_REFRESH_BEGIN user={user} package={pkg} reason={} timeoutMs={timeout}",safe_word(reason));
    }
    if tokens.is_empty() {
        let _=writeln!(out,"CGROUP_FREEZE_PRIMARY_REFRESH_DONE ok=true reason=no_primary_session refreshed=0 added=0 elapsedMs={}",start.elapsed().as_millis());
        out.push_str(&result("cgroup-refresh", true, -1, [-1; 5], None, None));
        return Ok(out);
    }
    let (mut refreshed, mut added, mut skipped, mut failed) = (0i32, 0usize, 0usize, 0i32);
    let mut alive = BTreeSet::new();
    for &token in &tokens {
        let s = state.sessions.get_mut(&token).ok_or_else(invalid)?;
        let target = if tokens.len() == 1 && s.native_uid && s.leaf_events() {
            pid
        } else {
            -1
        };
        let raw = match request(
            s,
            timeout,
            target,
            exact,
            birth,
            main_token.is_some(),
            reason.ends_with("native-logd-am_proc_start"),
        ) {
            Ok(Some(raw)) => raw,
            Ok(None) => {
                skipped += 1;
                let _ = writeln!(out, "CGROUP_LEAF_START_PENDING pid={pid}");
                continue;
            }
            Err(e) => {
                failed += 1;
                let _ = writeln!(
                    out,
                    "CGROUP_FREEZE_PRIMARY_REFRESH_NATIVE_PACKAGE_ERROR token={token} error={:?}",
                    e.kind()
                );
                continue;
            }
        };
        let rows = parse(s, &raw);
        let scanned = field(rows.done, "scanned");
        match rows.status {
            Status::Idle => skipped += 1,
            Status::Complete => (),
            Status::Partial => {
                failed += 1;
                let _=writeln!(out,"CGROUP_FREEZE_PRIMARY_REFRESH_RECEIPT verified={} scanned={scanned} checked={} frozen={} failed={} nativeReason={}",rows.alive.len(),field(rows.done,"checked"),field(rows.done,"frozen"),field(rows.done,"failed"),sanitize(field(rows.done,"reason")));
            }
        }
        refreshed += rows.alive.len() as i32;
        alive.extend(rows.alive);
        let before = s.entries.len();
        if commit(s, &rows.changes, &mut out).is_err() {
            failed += 1;
            let _ = writeln!(
                out,
                "CGROUP_FREEZE_STATE_WRITE_FAILED token={token} stateRetained=true"
            );
            if recover(s, &rows.changes, timeout, &mut out).is_err() {
                out.push_str("CGROUP_FREEZE_REFRESH_ROLLBACK_FAILED stateRetained=true\n");
            }
            state.poison(user, pkg, "refresh_commit_uncertain");
            break;
        }
        let delta = s.entries.len().saturating_sub(before);
        added += delta;
        let _=writeln!(out,"CGROUP_FREEZE_PRIMARY_REFRESH_SESSION token={token} user={user} package={pkg} owner={} alive={scanned} entries={} delta={delta}",s.owner,s.entries.len());
    }
    let ok = failed == 0;
    let idle = ok && skipped > 0 && refreshed == 0;
    let (why, outcome) = if idle {
        ("no_alive_pid", "skipped")
    } else if ok {
        ("ok", "ok")
    } else {
        ("partial_or_no_refresh", "failed")
    };
    let _=writeln!(out,"CGROUP_FREEZE_PRIMARY_REFRESH_DONE ok={ok} reason={why} outcome={outcome} skipped={skipped} sessions={} alive={} refreshed={refreshed} added={added} failed={failed} elapsedMs={}",tokens.len(),alive.len(),start.elapsed().as_millis());
    if idle {
        out.push_str("SBRESULT\t1\tcgroup-refresh\tskipped\t0\t-\t-\t0\t0\t0\t-\t-\t-\t-\t-\n");
    } else {
        out.push_str(&result(
            "cgroup-refresh",
            ok,
            -1,
            [-1, refreshed, 0, failed, -1],
            None,
            None,
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROW:&str="CGFREEZER_FREEZE_PKG_ENTRY ok=true package=a.b user=0 pid=32 uid=10088 process=a.b backend=v2 path=/sys/fs/cgroup/uid_10088/pid_32/cgroup.freeze beforeFreeze=0 beforeFrozen=0 startTime=234 rc=0";
    const FINISH:&str="CGFREEZER_FREEZE_PKG_DONE ok=true package=a.b user=0 scanned=1 checked=1 frozen=1 failed=0 reason=ok";
    fn owner() -> Session {
        Session {
            user: 0,
            pkg: "a.b".into(),
            token: 12,
            started: 78,
            owner: "backup_app_scope".into(),
            ..Session::default()
        }
    }
    #[test]
    fn complete_rows_require_one_valid_receipt() {
        let mut s = owner();
        let raw = format!("{ROW}\n{FINISH}");
        let receipt = parse(&mut s, &raw);
        assert_eq!(receipt.status, Status::Complete);
        assert_eq!(receipt.changes.len(), 1);
        s.entries = receipt.changes;
        assert!(parse(&mut s, &raw).changes.is_empty());
        for bad in [
            format!("{raw}\n{FINISH}"),
            format!("{ROW}\n{raw}"),
            raw.replace("checked=1", "checked=2"),
            raw.replace("user=0", "user=1"),
            raw.replace("startTime=234", "startTime=0"),
            raw.replace("failed=0", "failed=1"),
        ] {
            assert_eq!(parse(&mut s, &bad).status, Status::Partial);
        }
    }
    #[test]
    fn uncertain_rows_remain_recovery_evidence() {
        for raw in [
            ROW.to_owned(),
            format!("{ROW}\n{FINISH} noRetry=true"),
            format!("{ROW}\nCGFREEZER_FREEZE_PKG_ENTRY ok=false pid=37\n{FINISH}"),
        ] {
            let rows = parse(&mut owner(), &raw);
            assert_eq!(rows.status, Status::Partial);
            assert_eq!(rows.changes.len(), 1);
        }
    }
    #[test]
    fn no_alive_requires_all_zeroes() {
        let idle="CGFREEZER_FREEZE_PKG_DONE ok=false package=a.b user=0 scanned=0 checked=0 frozen=0 failed=0 reason=no_alive_pid";
        assert_eq!(parse(&mut owner(), idle).status, Status::Idle);
        for key in ["scanned", "checked", "frozen", "failed"] {
            assert_eq!(
                parse(
                    &mut owner(),
                    &idle.replace(&format!("{key}=0"), &format!("{key}=1"))
                )
                .status,
                Status::Partial
            )
        }
    }
    #[test]
    fn refreeze_retains_thaw_annotation_and_rejects_unowned_receipts() {
        let mut s = owner();
        let mut old = verified_row(&s, ROW).unwrap();
        old.original = "1".into();
        old.frozen = "1".into();
        s.entries.push(old);
        let rows = parse(&mut s, ROW);
        assert_eq!(rows.changes.len(), 1);
        let confirmed = restore_annotations(&s, &rows.changes, &rows.changes[0].encode()).unwrap();
        assert!(confirmed[0].saw_thaw);
        for extra in [
            "existingManaged=true mutation=false",
            "inheritedManaged=true scopeToken=13 mutation=false",
        ] {
            let raw = format!("{ROW} {extra}\n{FINISH}");
            let rows = parse(&mut s, &raw);
            assert_eq!(rows.status, Status::Partial);
            assert!(rows.changes.is_empty() && rows.alive.is_empty());
        }
    }
}
