//! Observer policy. A transport error is not a refusal and never licenses a retry.
use super::*;

fn ids(raw: &str) -> io::Result<Vec<i32>> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    raw.split(',')
        .map(|p| {
            let n: i32 = int(p)?;
            require(n > 0 && n.to_string() == p)?;
            Ok(n)
        })
        .collect()
}

fn detail(text: &str) -> String {
    text.chars()
        .take(220)
        .map(|c| {
            if matches!(c, '\n' | '\r' | '\0') {
                ' '
            } else {
                c
            }
        })
        .collect()
}

fn unprotected(state: &State, user: i32, pkg: &str) -> io::Result<()> {
    require(!state.poisoned && !state.sessions.values().any(|s|
        s.active && s.primary() && s.user == user && s.pkg == pkg))
}

struct StopPermit((i32, String));
impl StopPermit {
    fn acquire(user: i32, pkg: &str) -> io::Result<Self> {
        let mut state = locked()?;
        unprotected(&state, user, pkg)?;
        let key = (user, pkg.to_owned());
        require(state.observer_stops.insert(key.clone()))?;
        Ok(Self(key))
    }
}
impl Drop for StopPermit {
    fn drop(&mut self) {
        if let Ok(mut state) = locked() {
            state.observer_stops.remove(&self.0);
        }
    }
}

#[test]
fn observer_stop_rechecks_primary_ownership() {
    let mut state = State::default();
    for owner in ["backup_app_scope", "restore_app_scope"] {
        state.sessions.insert(7, Session { user: 10, pkg: "a.b".into(), active: true,
            owner: owner.into(), token: 7, ..Default::default() });
        assert!(unprotected(&state, 10, "a.b").is_err());
        assert!(unprotected(&state, 0, "a.b").is_ok());
        assert!(unprotected(&state, 10, "b.c").is_ok());
        state.sessions.get_mut(&7).unwrap().active = false;
        assert!(unprotected(&state, 10, "a.b").is_ok());
        state.observer_stops.insert((10, "a.b".into()));
        assert!(start(&mut state, 10, "a.b", -1, 100, owner, true, false).is_err());
    }
    state.poisoned = true;
    assert!(unprotected(&state, 0, "b.c").is_err());
}

struct Action<'a> {
    observer: i32,
    user: i32,
    pkg: &'a str,
    uid: i32,
    mode: &'a str,
    callback: &'a str,
    pid: i32,
    before: &'a str,
    top: bool,
    prefer: bool,
    dead: bool,
    token: i32,
    skipped: bool,
    lines: String,
}

impl Action<'_> {
    fn facts(&self, op: &str, extra: &str) -> Out {
        dex(
            "observerFacts",
            &[
                op,
                &self.user.to_string(),
                self.pkg,
                &self.uid.to_string(),
                extra,
            ],
        )
    }
    fn snapshot(&mut self, stage: &str) -> io::Result<(bool, String)> {
        let raw = self.facts("snapshot", stage)?;
        let (row, trace) = raw.split_once('\n').ok_or_else(invalid)?;
        let (top, pids) = row.split_once('\t').ok_or_else(invalid)?;
        ids(pids)?;
        if stage != "final" {
            let _ = writeln!(self.lines, "{trace}");
        }
        Ok((int(top)?, pids.into()))
    }
    fn pending(&self) -> io::Result<bool> {
        let mut requested = ids(self.before)?;
        if self.pid > 0 && !requested.contains(&self.pid) {
            requested.push(self.pid);
        }
        if requested.is_empty() {
            return Ok(false);
        }
        let csv = requested
            .iter()
            .map(i32::to_string)
            .collect::<Vec<_>>()
            .join(",");
        let r = self.facts("coverage", &csv)?;
        if r == "none" {
            return Ok(false);
        }
        let pending = ids(&r)?;
        require(!pending.is_empty() && pending.iter().all(|p| requested.contains(p)))?;
        let state = locked()?;
        Ok(pending
            .iter()
            .any(|p| !events::owned(&state, self.user, self.pkg, *p)))
    }

    // true means covered or an acknowledged no-live-target skip.
    fn freeze(&mut self, retry: bool) -> io::Result<bool> {
        let pid = if !retry && self.pid > 0 { self.pid } else { -1 };
        let (stage, scope, owner, reason) = if retry {
            (
                "cgroup-freeze-package-retry",
                "package",
                "processObserver-package-retry-after-dead-pid",
                " reason=dead-event-pid",
            )
        } else if pid > 0 {
            ("cgroup-freeze", "pid", "processObserver-pid", "")
        } else {
            ("cgroup-freeze", "package", "processObserver-package", "")
        };
        let raw = {
            let mut state = locked()?;
            observer::start_guard(
                &mut state,
                self.observer,
                self.user,
                self.pkg,
                pid,
                1500,
                owner,
            )?
        };
        let mut rows = raw
            .lines()
            .filter(|s| s.starts_with("SBRESULT\t1\tcgroup-start\t"));
        let f = rows
            .next()
            .ok_or_else(invalid)?
            .split('\t')
            .collect::<Vec<_>>();
        require(rows.next().is_none() && f.len() == 15)?;
        let token = if f[5] == "-" { -1 } else { int(f[5])? };
        let done = raw
            .lines()
            .find(|s| s.starts_with("CGROUP_FREEZE_START_DONE "))
            .ok_or_else(invalid)?;
        let why = field(done, "reason");
        // A pending primary guard belongs to its existing owner. Never attach
        // that token to a callback, even if start returned it for diagnostics.
        if token > 0 && why != "pending_primary_recovery" {
            self.token = token;
        }
        let ok = f[3] == "ok" && f[4] == "0" && token > 0;
        let skipped =
            f[3] == "skipped" && f[4] == "0" && f[9] == "0" && why == "no_alive_pid" && token < 0;
        let outcome = if ok {
            "ok"
        } else if skipped {
            "skipped"
        } else {
            "failed"
        };
        let _=writeln!(self.lines,"ACTION_RESULT stage={stage} outcome={outcome} ok={ok} token={token} pid={pid} scope={scope} trigger={}{reason} detail={}",self.callback,detail(&raw));
        if ok {
            let (top, _) = self.snapshot(&format!("after-{stage}"))?;
            let _=writeln!(self.lines,"FINAL result=ok alive=false frozen=true topTarget={top} finalStage={stage} scope={scope} token={token} frozenPids={} fallback=not-needed{reason}",self.before);
            return Ok(true);
        }
        if skipped && !self.pending()? {
            self.skipped = true;
            self.lines
                .push_str("FINAL result=skipped finalStage=no_alive_pid monitoring=active\n");
            return Ok(true);
        }
        // Only positive evidence of no mutation or a completed rollback.
        require(
            skipped
                || (f[3] == "failed"
                    && f[4] == "1"
                    && token < 0
                    && matches!(
                        why,
                        "no_cgroup_root" | "partial_package_freeze" | "state_write_failed"
                    )),
        )?;
        Ok(false)
    }

    fn perform(&mut self) -> io::Result<bool> {
        let died = self.callback.contains("ProcessDied");
        if self.dead && died && self.before.is_empty() {
            let _=writeln!(self.lines,"ACTION_RESULT stage=already-dead-skip ok=true pid={} noCgroup=true noForceStop=true reason=dead-event-no-alive",self.pid);
            let _=writeln!(self.lines,"FINAL result=ok alive=false topTarget={} finalStage=already-dead-skip forceStopOk=skipped directKillOk=skipped",self.top);
            return Ok(false);
        }
        let package =
            !self.before.is_empty() && (self.top || self.callback.contains("target-alive-not-top"));
        let fallback = self.prefer && (self.pid > 0 || package);
        if fallback {
            if self.freeze(false)? {
                return Ok(false);
            }
            if self.pid > 0 && died && !self.before.is_empty() && self.freeze(true)? {
                return Ok(false);
            }
            let scope = if self.pid > 0 { "pid" } else { "package" };
            let _=writeln!(self.lines,"CGROUP_FREEZER_FALLBACK reason=barrier_unestablished next=native-kill-package-live-rescan scope={scope} eventPid={} order=force-stop,native-kill-live-rescan numericPidFallback=false",self.pid);
        }
        let both = fallback || matches!(self.mode, "guard-stop" | "kill-stop" | "guard-kill");
        let force = if both || self.mode == "stop-app" {
            require(!audio(self.user, self.pkg)?)?;
            let _permit = StopPermit::acquire(self.user, self.pkg)?;
            let ok: bool = int(&self.facts("force", "-")?)?;
            let _ = writeln!(self.lines, "ACTION_RESULT stage=force-stop ok={ok}");
            ok
        } else {
            true
        };
        let kill = if both || self.mode == "kill" {
            let raw = {
                let mut state = locked()?;
                unprotected(&state, self.user, self.pkg)?;
                actions::kill(
                    &mut state,
                    self.user,
                    self.pkg,
                    -1,
                    700,
                    "processObserver-live-rescan",
                )?
            };
            let ok = actions::kill_ok(&raw);
            let _ = writeln!(
                self.lines,
                "ACTION_RESULT stage=native-kill-package ok={ok} detail={}",
                detail(&raw)
            );
            ok
        } else {
            true
        };
        let (top, pids) = self.snapshot("final")?;
        let alive = !kill || !force || top || !pids.is_empty();
        let _ = writeln!(
            self.lines,
            "FINAL result={} alive={alive} pids={pids} nativeIdentityChecked=true",
            if alive {
                "still-alive-or-unverified"
            } else {
                "ok"
            }
        );
        Ok(alive)
    }
}

pub(super) fn run(args: &[String]) -> Out {
    let [token, user, pkg, uid, mode, callback, pid, before, top, prefer, kill_state] = args else {
        return Err(invalid());
    };
    let mut a = Action {
        observer: int(token)?,
        user: int(user)?,
        pkg,
        uid: int(uid)?,
        mode,
        callback,
        pid: int(pid)?,
        before,
        top: int(top)?,
        prefer: int(prefer)?,
        dead: kill_state == "already-dead",
        token: -1,
        skipped: false,
        lines: String::new(),
    };
    require(
        a.user >= 0
            && valid_pkg(pkg)
            && (a.observer == -1 || a.observer > 0)
            && !callback.contains(['\r', '\n', '\0']),
    )?;
    ids(before)?;
    let alive = a.perform().unwrap_or_else(|_| {
        let _ = writeln!(
            a.lines,
            "ACTION_RESULT stage=observation-error ok=false stateRetained={} token={} noRetry=true",
            a.token > 0,
            a.token
        );
        true
    });
    Ok(format!("{}\t{alive}\t{}\n{}", a.token, a.skipped, a.lines))
}
