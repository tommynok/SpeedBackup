//! One watcher belongs to its session. Completion hints only wake waiters.
//! A positive answer still requires a live token, birth and kernel receipt.
use super::*;
use std::io::{BufRead, BufReader};
use std::process::{Child, Stdio};
use std::sync::{Arc, Condvar};

#[derive(Debug, Default)]
struct Watch {
    child: Option<Child>,
    ready: bool,
    rename: bool,
    closed: bool,
    wake: bool,
    completed: [(i32, i64); 32],
    next: usize,
}
#[derive(Debug, Default)]
pub(super) struct Observer {
    inner: Mutex<Watch>,
    signal: Condvar,
}
impl Watch {
    fn completed(&self, pid: i32, birth: i64) -> bool {
        pid > 1 && birth > 0 && self.completed.contains(&(pid, birth))
    }
    fn write_hint(&mut self, pid: i32, birth: i64) -> bool {
        if self.closed || !self.ready || pid <= 1 {
            return false;
        }
        let mut frame = [0; 12];
        frame[..4].copy_from_slice(&pid.to_be_bytes());
        frame[4..].copy_from_slice(&birth.to_be_bytes());
        self.child
            .as_mut()
            .and_then(|c| c.stdin.as_mut())
            .is_some_and(|stdin| stdin.write(&frame).is_ok_and(|n| n == 12))
    }
}
impl Observer {
    fn watch(&self) -> MutexGuard<'_, Watch> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
    fn publish(&self, pid: i32, birth: i64) {
        let mut w = self.watch();
        if w.closed || pid <= 1 || birth <= 0 || w.completed(pid, birth) {
            return;
        }
        let index = w.next;
        w.completed[index] = (pid, birth);
        w.next = (index + 1) % w.completed.len();
        self.signal.notify_all();
    }
    fn hint(&self, pid: i32, birth: i64) -> bool {
        self.watch().write_hint(pid, birth)
    }
    fn await_rename(&self, pid: i32, birth: i64) {
        let mut w = self.watch();
        if birth <= 0 || w.completed(pid, birth) || !w.write_hint(pid, birth) {
            return;
        }
        // The state mutex must not be held during this bounded wait.
        drop(
            self.signal
                .wait_timeout_while(w, Duration::from_millis(500), |w| {
                    w.ready && w.rename && !w.closed && !w.completed(pid, birth)
                }),
        );
    }
    fn close_reader(&self) {
        let child = {
            let mut w = self.watch();
            w.ready = false;
            w.closed = true;
            self.signal.notify_all();
            w.child.take()
        };
        if let Some(mut child) = child {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub(super) fn start_events(s: &Session, out: &mut String, already_held: bool) {
    if !s.active || !s.leaf_events() {
        return;
    }
    let token = s.token;
    // A lost acquisition response still requires a release by token.
    adopt_pending_lock(s);
    let held =
        already_held || dex("wakeLock", &[&token.to_string(), "true"]).is_ok_and(|v| v != "false");
    let _ = writeln!(out, "CGROUP_FREEZE_CPU_LOCK held={held} token={token}");
    if !s.v1 && !s.v2 {
        return;
    }
    let (owner, user, pkg, uid) = (Arc::clone(&s.events), s.user, s.pkg.clone(), s.observed_uid);
    // Linux ties PDEATHSIG to the spawning thread. Create and consume the
    // child on this same reader, never on the short-lived request thread.
    if std::thread::Builder::new()
        .name(format!("rename-{token}"))
        .spawn(move || {
            let _ = watch_rename(&owner, token, user, &pkg, uid);
            owner.close_reader();
        })
        .is_err()
    {
        out.push_str("CGROUP_FREEZE_RENAME_OBSERVER unavailable=true\n");
    }
}
pub(super) fn adopt_pending_lock(s: &Session) {
    s.events.watch().wake = true;
}
pub(super) fn postflight_owns_lock(s: &Session) {
    s.events.watch().wake = false;
}
pub(super) fn stop_events(s: &Session) {
    s.events.close_reader();
    let release = std::mem::take(&mut s.events.watch().wake);
    if release {
        let _ = dex("wakeLock", &[&s.token.to_string(), "false"]);
    }
}

fn parse_rename(line: &str, user: i32) -> Option<(bool, i32, i32, i64)> {
    let mut fields = line.split(' ');
    let candidate = match fields.next()? {
        "CGFREEZER_RENAME_CANDIDATE" => true,
        "CGFREEZER_RENAME_PID" => false,
        _ => return None,
    };
    let mut next = || {
        fields
            .next()
            .filter(|x| x.bytes().all(|b| b.is_ascii_digit()))
    };
    let pid = next()?.parse::<i32>().ok()?;
    let uid = next()?.parse::<i32>().ok()?;
    let birth = next()?.parse::<i64>().ok()?;
    (fields.next().is_none()
        && pid > 1
        && birth > 0
        && uid / 100000 == user
        && uid % 100000 >= 10000)
        .then_some((candidate, pid, uid, birth))
}

fn watch_rename(
    owner: &Arc<Observer>,
    token: i32,
    user: i32,
    pkg: &str,
    uid: i32,
) -> io::Result<()> {
    if owner.watch().closed {
        return Ok(());
    }
    let child = crate::multicall::native_command("/proc/self/exe")
        .args([
            "cgfreezer",
            "watch-rename",
            pkg,
            &user.to_string(),
            &std::process::id().to_string(),
            &uid.to_string(),
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let stdout = {
        let mut w = owner.watch();
        let closed = w.closed;
        let child = w.child.insert(child);
        if closed {
            return Ok(());
        }
        let fd = child.stdin.as_ref().ok_or_else(invalid)?.as_raw_fd();
        // Atomic 12-byte pipe frames. A full pipe drops a speculative hint,
        // never blocking release or the authoritative callback behind it.
        unsafe extern "C" {
            fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        }
        let flags = unsafe { fcntl(fd, 3) };
        if flags < 0 || unsafe { fcntl(fd, 4, flags | speedbackup_native_rs::O_NONBLOCK) } < 0 {
            return Err(io::Error::last_os_error());
        }
        child.stdout.take().ok_or_else(invalid)?
    };
    let mut reader = BufReader::new(stdout);
    let mut line = String::new();
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        let text = line.trim_end_matches('\n');
        if matches!(text, "CGFREEZER_RENAME_READY" | "CGFREEZER_HINT_READY") {
            let mut w = owner.watch();
            if w.closed {
                break;
            }
            w.ready = true;
            w.rename = text == "CGFREEZER_RENAME_READY";
            continue;
        }
        let Some((candidate, pid, hinted, birth)) = parse_rename(text, user) else {
            continue;
        };
        if hinted != uid || audio(user, pkg).unwrap_or(true) {
            continue;
        }
        let covered = {
            let mut state = locked()?;
            let Some(s) = leaf(&state, user, pkg) else {
                continue;
            };
            if s.token != token || s.observed_uid != hinted || !Arc::ptr_eq(&s.events, owner) {
                continue;
            }
            if has_birth(&state, s, pid, birth)
                && (!candidate || cmdline(pid) == pkg && proc_birth(pid) == birth)
            {
                true
            } else {
                refresh::run(
                    &mut state,
                    user,
                    pkg,
                    "native-leaf-main-event",
                    1000,
                    pid,
                    true,
                    birth,
                    Some(token),
                )
                .is_ok_and(|raw| is_ok(&raw, "cgroup-refresh"))
                    && proc_birth(pid) == birth
                    && owned(&state, user, pkg, pid)
            }
        };
        if covered {
            owner.publish(pid, birth)
        } else if candidate {
            owner.hint(pid, birth);
        }
    }
    Ok(())
}

fn cmdline(pid: i32) -> String {
    super::super::read_cmdline_c(pid, 512).unwrap_or_default()
}
fn uid_of(pid: i32) -> i32 {
    super::super::parse_status_uid_c(pid)
}

fn primary<'a>(state: &'a State, user: i32, pkg: &str) -> Option<&'a Session> {
    state.unique(user, pkg).filter(|s| s.native_uid)
}
fn leaf<'a>(state: &'a State, user: i32, pkg: &str) -> Option<&'a Session> {
    primary(state, user, pkg).filter(|s| !state.poisoned && s.leaf_events() && (s.v1 || s.v2))
}

fn leaf_check(e: &Entry) -> Option<String> {
    if e.pid <= 1 || e.birth <= 0 {
        return None;
    }
    let (op, path) = if e.legacy() {
        ("V1", &e.managed)
    } else {
        ("V2", &e.path)
    };
    if !path.starts_with('/') || path.contains(['\n', '\r', '\t', '\0']) {
        return None;
    }
    Some(format!(
        "{op}\n{}\t{}\t{}\t{}\t{path}\t\t",
        e.pid, e.uid, e.birth, e.pkg
    ))
}
pub(super) fn owned(state: &State, user: i32, pkg: &str, pid: i32) -> bool {
    if pid <= 1 {
        return false;
    }
    for s in state
        .sessions
        .values()
        .filter(|s| s.user == user && s.pkg == pkg)
    {
        if s.entries
            .iter()
            .filter(|e| e.pid == pid && e.pkg == pkg && e.user == user)
            .filter_map(leaf_check)
            .any(|op| journal(&op, &[]).is_ok_and(|r| r == "true"))
        {
            return true;
        }
    }
    // UID-parent holds may have no owned leaf request. Only the daemon
    // can attest to coverage of that precise process birth.
    let Some(s) = state.unique(user, pkg) else {
        return false;
    };
    let birth = proc_birth(pid);
    birth > 0
        && native(
            &format!("SCOPE_PID_COVERED {user} {pkg} {} {pid} {birth}", s.token),
            1000,
        )
        .is_ok_and(|v| v == "CGFREEZER_SCOPE result=COVERED")
}
fn has_birth(state: &State, s: &Session, pid: i32, birth: i64) -> bool {
    s.entries.iter().any(|e| e.pid == pid && e.birth == birth)
        && owned(state, s.user, &s.pkg, pid)
        && proc_birth(pid) == birth
}
fn exact(user: i32, pkg: &str, pid: i32, token: i32) -> io::Result<bool> {
    if pid <= 1 || !cmdline(pid).starts_with(pkg) {
        return Ok(false);
    }
    let birth = proc_birth(pid);
    if birth <= 0 {
        return Ok(false);
    }
    let mut state = locked()?;
    let Some(s) = leaf(&state, user, pkg).filter(|s| s.token == token) else {
        return Ok(false);
    };
    if has_birth(&state, s, pid, birth) {
        return Ok(true);
    }
    let result = refresh::run(
        &mut state,
        user,
        pkg,
        "native-leaf-pid-event",
        1000,
        pid,
        true,
        birth,
        None,
    )?;
    Ok(is_ok(&result, "cgroup-refresh")
        && proc_birth(pid) == birth
        && owned(&state, user, pkg, pid))
}

fn reconcile(user: i32, pkg: &str, uid: i32, pid: i32, main: bool) -> io::Result<bool> {
    if uid <= 0 || pid <= 1 {
        return Ok(false);
    }
    let (token, watcher, v2) = {
        let state = locked()?;
        let Some(s) = leaf(&state, user, pkg).filter(|s| s.observed_uid == uid) else {
            return Ok(false);
        };
        (s.token, Arc::clone(&s.events), s.v2)
    };
    let birth = proc_birth(pid);
    if birth <= 0 {
        return Ok(false);
    }
    let observed = uid_of(pid);
    let early = main && v2 && observed == 0;
    if observed != uid && !(early && watcher.hint(pid, 0)) {
        return Ok(false);
    }
    let name = if early { String::new() } else { cmdline(pid) };
    if name.is_empty()
        || name == "<pre-initialized>"
        || name.starts_with("zygote")
        || main && matches!(name.as_str(), "usap64" | "usap32")
        || name.ends_with("app_process64")
        || name.ends_with("app_process32")
    {
        watcher.await_rename(pid, birth)
    }
    let state = locked()?;
    Ok(leaf(&state, user, pkg).is_some_and(|s| {
        s.token == token && Arc::ptr_eq(&s.events, &watcher) && s.observed_uid == uid
    }) && uid_of(pid) == uid
        && proc_birth(pid) == birth
        && owned(&state, user, pkg, pid))
}

fn send(
    user: i32,
    pkg: &str,
    uid: i32,
    pid: i32,
    event: &str,
    token: i32,
    birth: i64,
) -> &'static str {
    let mut command = format!("SCOPE_OBSERVER_EVENT {user} {pkg} {uid} {token} {pid} {event}");
    if birth > 0 {
        let _ = write!(command, " {birth}");
    }
    match native(&command, 3000).as_deref() {
        Ok("CGFREEZER_SCOPE result=COVERED") => "COVERED",
        Ok("CGFREEZER_SCOPE result=INVALIDATED") => "INVALIDATED",
        Ok("CGFREEZER_SCOPE result=RESCAN") => "RESCAN",
        Ok("CGFREEZER_SCOPE result=TARGET") => "TARGET",
        _ => "HARD",
    }
}
fn outcome(v: &str) -> String {
    if v == "TARGET" {
        "RESCAN".into()
    } else {
        v.into()
    }
}

fn fast(user: i32, pkg: &str, uid: i32, pid: i32, event: &str) -> Out {
    require(matches!(event, "bound" | "death" | "refresh"))?;
    let (token, attempt, owned_birth) = {
        let state = locked()?;
        let Some(s) =
            primary(&state, user, pkg).filter(|s| pid > 1 && !state.poisoned && s.leaf_events())
        else {
            return Ok("null".into());
        };
        let birth = if event == "death" && s.entries.iter().all(Entry::legacy) {
            s.entries
                .iter()
                .find(|e| {
                    e.pid == pid
                        && e.uid == uid
                        && e.birth > 0
                        && e.original == "0"
                        && e.frozen == "0"
                        && e.birth == proc_birth(pid)
                })
                .map_or(-1, |e| e.birth)
        } else {
            -1
        };
        (s.token, event != "death" && (s.v1 || s.v2), birth)
    };
    if attempt && exact(user, pkg, pid, token)? {
        return Ok("COVERED".into());
    }
    // No coordinator lock across this socket wait. The owner daemon
    // checks its own active token again, including concurrent release.
    let verdict = send(user, pkg, uid, pid, event, token, owned_birth);
    if verdict != "TARGET" {
        return Ok(verdict.into());
    }
    if attempt {
        if exact(user, pkg, pid, token)? {
            return Ok("COVERED".into());
        }
        return Ok(outcome(send(user, pkg, uid, pid, "refresh", token, -1)));
    }
    let mut state = locked()?;
    if state.poisoned || !primary(&state, user, pkg).is_some_and(|s| s.token == token) {
        return Ok("RESCAN".into());
    }
    let receipt = refresh::run(
        &mut state,
        user,
        pkg,
        &format!("native-leaf-event-{event}"),
        1000,
        pid,
        false,
        -1,
        None,
    )?;
    Ok(
        if is_ok(&receipt, "cgroup-refresh") && owned(&state, user, pkg, pid) {
            "COVERED"
        } else {
            "RESCAN"
        }
        .into(),
    )
}

fn flag(v: &str) -> io::Result<bool> {
    v.parse().map_err(|_| invalid())
}
pub(super) fn run(op: &str, a: &[String]) -> Out {
    let [u, pkg, rest @ ..] = a else {
        return Err(invalid());
    };
    let user: i32 = int(u)?;
    require(user >= 0 && valid_pkg(pkg))?;
    if op == "isOwnedPidFrozen" {
        let [p] = rest else { return Err(invalid()) };
        let state = locked()?;
        return Ok(owned(&state, user, pkg, int(p)?).to_string());
    }
    if op == "observeLeafProcessHint" {
        let [p, extra @ ..] = rest else {
            return Err(invalid());
        };
        require(extra.len() <= 1)?;
        let prepare = extra.first().map(|v| flag(v)).transpose()?.unwrap_or(false);
        let pid: i32 = int(p)?;
        if pid <= 1 || audio(user, pkg).unwrap_or(true) {
            return Ok("false".into());
        }
        let (token, v1) = {
            let state = locked()?;
            let Some(s) = leaf(&state, user, pkg) else {
                return Ok("false".into());
            };
            s.events.hint(pid, 0);
            (s.token, s.v1)
        };
        if prepare && v1 {
            dex("prepareLeaf", &[])?;
        }
        return Ok(exact(user, pkg, pid, token)?.to_string());
    }
    let [id, p, extra @ ..] = rest else {
        return Err(invalid());
    };
    let uid: i32 = int(id)?;
    let pid: i32 = int(p)?;
    match (op, extra) {
        ("observeBackupProcessFast", [event]) => return fast(user, pkg, uid, pid, event),
        ("reconcileBoundRename", args) if args.len() <= 1 => {
            let main = args.first().map(|v| flag(v)).transpose()?.unwrap_or(false);
            return Ok(reconcile(user, pkg, uid, pid, main)?.to_string());
        }
        ("observePrimaryUid", [_]) | (_, []) => (),
        _ => return Err(invalid()),
    }
    let state = locked()?;
    let selected = primary(&state, user, pkg);
    match op {
        "recordPrimaryProcessDeath" => {
            let ok = pid > 1
                && state.unique(user, pkg).is_some_and(|s| {
                    matches!(
                        native(
                            &format!("SCOPE_PROCESS_DIED {user} {pkg} {uid} {} {pid}", s.token),
                            1000
                        )
                        .as_deref(),
                        Ok("CGFREEZER_SCOPE result=COVERED" | "CGFREEZER_SCOPE result=INVALIDATED")
                    )
                });
            Ok(ok.to_string())
        }
        "hintMainBirth" => {
            if pid > 1 && uid > 0 && uid / 100000 == user && uid % 100000 >= 10000 {
                if let Some(s) = leaf(&state, user, pkg).filter(|s| s.observed_uid == uid) {
                    s.events.hint(pid, -i64::from(uid));
                }
            }
            Ok("true".into())
        }
        "observeDepartedBackupPid" => {
            let ok = pid > 1
                && selected.is_some_and(|s| {
                    s.owner == "backup_app_scope"
                        && journal(&format!("DEPARTED {pid}"), &[]).is_ok_and(|v| v == "true")
                        && matches!(
                            send(user, pkg, uid, pid, "death", s.token, -1),
                            "COVERED" | "INVALIDATED"
                        )
                });
            Ok(ok.to_string())
        }
        "reconcileBackupObserverRefresh" => {
            let Some(s) = selected.filter(|s| s.owner == "backup_app_scope") else {
                return Ok("HARD".into());
            };
            let status = outcome(send(user, pkg, uid, pid, "refresh", s.token, -1));
            if status == "RESCAN" {
                state.warn(user, pkg, "observer-refresh-pending");
            }
            Ok(status)
        }
        "observePrimaryUidBound" | "observePrimaryUid" => {
            let event = if op == "observePrimaryUidBound" {
                "bound"
            } else if flag(extra.first().ok_or_else(invalid)?)? {
                "death"
            } else {
                "refresh"
            };
            let Some(s) = selected else {
                return Ok("RESCAN".into());
            };
            Ok(outcome(send(user, pkg, uid, pid, event, s.token, -1)))
        }
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rename_hint_is_bounded_and_birth_specific() {
        let o = Observer::default();
        o.publish(23, 100);
        o.publish(23, 101);
        for _ in 0..40 {
            o.publish(23, 101)
        }
        assert!(o.watch().completed(23, 100));
        assert!(o.watch().completed(23, 101));
        assert!(!o.watch().completed(24, 100));
        for pid in 100..132 {
            o.publish(pid, 101)
        }
        assert!(!o.watch().completed(23, 101));
        o.close_reader();
        o.publish(42, 111);
        assert!(!o.watch().completed(42, 111));
    }
    #[test]
    fn strict_main_hint() {
        assert_eq!(
            parse_rename("CGFREEZER_RENAME_CANDIDATE 21 110123 47", 1),
            Some((true, 21, 110123, 47))
        );
        for tail in [
            "21 110123 0",
            "21 10123 47",
            "21 100100 44",
            "11 110111 +43",
            "32 110032 12 extra",
            "2147483648 110032 99",
        ] {
            assert!(parse_rename(&format!("CGFREEZER_RENAME_PID {tail}"), 1).is_none())
        }
    }
    #[test]
    fn v1_requires_a_managed_destination() {
        let mut e = Entry {
            user: 0,
            pid: 23,
            uid: 10111,
            birth: 88,
            pkg: "app.a".into(),
            path: "/original/cgroup.procs".into(),
            ..Entry::default()
        };
        assert!(leaf_check(&e).is_none());
        e.managed = "/speedbackup_frozen_23/cgroup.procs".into();
        assert_eq!(
            leaf_check(&e).unwrap(),
            "V1\n23\t10111\t88\tapp.a\t/speedbackup_frozen_23/cgroup.procs\t\t"
        );
        e.path = "/leaf/cgroup.freeze".into();
        assert_eq!(
            leaf_check(&e).unwrap(),
            "V2\n23\t10111\t88\tapp.a\t/leaf/cgroup.freeze\t\t"
        );
    }
}
