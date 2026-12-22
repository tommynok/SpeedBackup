//! Require an exact release receipt before retiring a session.
use super::*;

fn collect(raw: &str, tolerant: bool) -> io::Result<(Vec<Session>, bool)> {
    // READ orders primary tokens before observers. Never turn a damaged
    // token into a partial stop while recovering other valid tokens.
    let mut sessions: Vec<Session> = Vec::new();
    let mut slots = BTreeMap::new();
    let mut damaged = BTreeSet::new();
    let mut corrupt = false;
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(e) = Entry::decode(line) else {
            if !tolerant {
                return Err(invalid());
            }
            corrupt = true;
            if let Some(t) = line.split('\t').next().and_then(|v| v.parse::<i32>().ok()) {
                damaged.insert(t);
            }
            continue;
        };
        let pos = *slots.entry(e.token).or_insert_with(|| {
            sessions.push(Session {
                token: e.token,
                user: e.user,
                pkg: e.pkg.clone(),
                started: e.started,
                owner: e.owner.clone(),
                ..Session::default()
            });
            sessions.len() - 1
        });
        let s = &mut sessions[pos];
        if e.token <= 0 || s.user != e.user || s.pkg != e.pkg || s.owner != e.owner {
            if !tolerant {
                return Err(invalid());
            }
            damaged.insert(e.token);
            corrupt = true;
        }
        s.entries.push(e);
    }
    sessions.retain(|s| !damaged.contains(&s.token));
    Ok((sessions, corrupt))
}

pub(super) fn persisted() -> io::Result<Vec<Session>> {
    Ok(collect(&journal("READ", &[])?, false)?.0)
}

pub(super) fn lookup(state: &State, token: i32) -> io::Result<Option<Session>> {
    if token <= 0 {
        return Err(invalid());
    }
    if let Some(s) = state.sessions.get(&token) {
        return Ok(Some(s.clone()));
    }
    let raw = journal(&format!("READ {token}"), &[])?;
    let (mut sessions, corrupt) = collect(&raw, true)?;
    if sessions.len() > 1
        || sessions.first().is_some_and(|s| s.token != token)
        || (sessions.is_empty() && corrupt)
    {
        return Err(invalid());
    }
    Ok(sessions.pop())
}

fn target(state: &State, s: &Session) -> Option<i32> {
    if !(s.primary() || s.owner.starts_with("processObserver")) {
        return None;
    }
    state.active(s.user, &s.pkg, s.token).into_iter().next()
}

fn transfer(state: &mut State, donor: &Session, target: i32, out: &mut String) -> io::Result<()> {
    let recipient = state.sessions.get_mut(&target).ok_or_else(invalid)?;
    if !recipient.primary()
        || !recipient.active
        || recipient.token == donor.token
        || recipient.user != donor.user
        || recipient.pkg != donor.pkg
    {
        return Err(invalid());
    }
    let mut candidates = recipient.entries.clone();
    candidates.extend_from_slice(&donor.entries);
    let request = format!(
        "TRANSFER {} {} {}",
        recipient.token, donor.token, recipient.owner
    );
    // One exchange retires the donor and applies the v1/v2 baseline rule.
    let selected = journal(&request, &candidates)?;
    let mut merged = Vec::new();
    let mut keys = BTreeSet::new();
    fn key(e: &Entry) -> (i32, i32, i64, &str) {
        (e.pid, e.uid, e.birth, &e.path)
    }
    let evidence: BTreeSet<_> = candidates.iter().filter(|e| e.saw_thaw).map(key).collect();
    if !selected.is_empty() {
        for idx in selected.split(',') {
            let i = idx.parse::<usize>().map_err(|_| invalid())?;
            let original = candidates.get(i).ok_or_else(invalid)?;
            if !keys.insert(key(original)) {
                return Err(invalid());
            }
            let mut copy = original.clone();
            copy.saw_thaw = evidence.contains(&key(original));
            copy.token = recipient.token;
            copy.owner.clone_from(&recipient.owner);
            merged.push(copy);
        }
    }
    if candidates.iter().any(|e| !keys.contains(&key(e))) {
        return Err(invalid());
    }
    recipient.entries = merged;
    let _ = writeln!(
        out,
        "CGROUP_FREEZE_OWNERSHIP_TRANSFER donor={} recipient={} entries={}",
        donor.token,
        target,
        recipient.entries.len()
    );
    let _=writeln!(out,"CGROUP_FREEZE_STOP_RESTORE_DEFER_TO_PRIMARY_SCOPE token={} user={} package={} owner={} entries={} reason=primary_app_scope_still_active mode=durable_ownership_transfer", donor.token,donor.user,donor.pkg,donor.owner,donor.entries.len());
    Ok(())
}

pub(super) fn defer(state: &mut State, token: i32, user: i32, pkg: &str, reason: &str) -> Out {
    let mut out=format!("CGROUP_FREEZE_STOP_PROCESS_OBSERVER_DEFER_BEGIN token={token} expectedUser={user} expectedPackage={pkg} reason={}\n",safe_word(reason));
    let Some(s) = lookup(state, token)? else {
        return Ok(format!("{out}CGROUP_FREEZE_STOP_PROCESS_OBSERVER_DEFER_OK token={token} reason=missing stateDeleted=true\n"));
    };
    let recipient = target(state, &s);
    let reject = if user >= 0 && user != s.user {
        "user_mismatch"
    } else if !pkg.is_empty() && pkg != s.pkg {
        "package_mismatch"
    } else if !s.owner.starts_with("processObserver") {
        "owner_not_process_observer"
    } else if recipient.is_none() {
        "primary_app_scope_not_active"
    } else {
        ""
    };
    if !reject.is_empty() {
        return Ok(format!("{out}CGROUP_FREEZE_STOP_PROCESS_OBSERVER_DEFER_REJECTED token={token} reason={reject} owner={}\n",s.owner));
    }
    let ok = transfer(state, &s, recipient.ok_or_else(invalid)?, &mut out).is_ok();
    let status = if ok {
        state.sessions.remove(&token);
        "OK"
    } else {
        state.poison(s.user, &s.pkg, "observer_transfer_unconfirmed");
        state.sessions.insert(token, s);
        "FAILED"
    };
    let _=writeln!(out,"CGROUP_FREEZE_STOP_PROCESS_OBSERVER_DEFER_{status} token={token} user={user} package={pkg} stateDeleted={ok} restored=0 missingPath=0 failed={}",i32::from(!ok));
    Ok(out)
}

pub(super) fn thaw(
    s: &mut Session,
    timeout: i32,
    out: &mut String,
    tag: &str,
) -> io::Result<(i32, i32, i32, bool)> {
    if s.entries.is_empty() {
        return Ok((0, 0, 0, false));
    }
    let final_stop = tag == "CGROUP_FREEZE_STOP";
    let suffix = if final_stop { " FINAL" } else { "" };
    let wait = 1500 + s.entries.len() as u64 * (timeout.clamp(100, 5000) as u64 + 1200);
    let raw = frame(
        &format!("THAW_SESSION {timeout}{suffix}"),
        &s.entries,
        wait.min(300000),
    )?;
    verify(s, &raw, out, tag, final_stop)
}

fn verify(
    s: &mut Session,
    raw: &str,
    out: &mut String,
    tag: &str,
    final_stop: bool,
) -> io::Result<(i32, i32, i32, bool)> {
    let mut lines = raw.lines();
    let mut flags = Vec::new();
    let mut restored = 0;
    let mut missing = 0;
    let mut failed = 0;
    let count = s.entries.len();
    loop {
        let line = lines.next().ok_or_else(invalid)?;
        if let Some(fields) = line.strip_prefix("CGFREEZER_SESSION_ENTRY ") {
            let i = flags.len();
            let e = s.entries.get(i).ok_or_else(invalid)?;
            let status = fields
                .strip_prefix(&format!("index={i} pid={} result=", e.pid))
                .ok_or_else(invalid)?;
            match status {
                "cleared" | "kept" | "shared" | "restored" => restored += 1,
                "missing" => missing += 1,
                "failed" => failed += 1,
                _ => return Err(invalid()),
            }
            flags.push(status);
        } else if line.starts_with("CGFREEZER_SESSION_") {
            if line != format!("CGFREEZER_SESSION_DONE checked={count} failed={failed}")
                || flags.len() != count
            {
                return Err(invalid());
            }
            break;
        } else if line.starts_with("CGFREEZER_THAW") {
            let _ = writeln!(out, "{tag}_NATIVE_HELPER_RESTORE output={}", sanitize(line));
        }
    }
    let retired = final_stop && failed == 0 && !s.primary();
    if final_stop
        && failed == 0
        && lines.next().ok_or_else(invalid)?
            != format!(
                "CGFREEZER_SESSION_COMMIT token={} retired={retired}",
                s.token
            )
    {
        return Err(invalid());
    }
    if lines.next().is_some() {
        return Err(invalid());
    }
    for (e, status) in s.entries.iter_mut().zip(flags) {
        match status {
            "kept" | "cleared" => {
                e.kept = status == "kept";
                e.saw_thaw |= !e.kept;
                let label = if e.kept {
                    "BASELINE_CONFIRMED"
                } else {
                    "KEEP_SYSTEM_THAW"
                };
                let _ = writeln!(
                    out,
                    "{tag}_{label} pid={} original=1 current={} mutation=false",
                    e.pid,
                    u8::from(e.kept)
                );
            }
            "missing" => {
                let _ = writeln!(
                    out,
                    "{tag}_RESTORE_PATH_MISSING ok=true reason=original_scope_gone"
                );
            }
            "failed" => {
                let _ = writeln!(out, "{tag}_RESTORE_FAILED pid={} stateRetained=true", e.pid);
            }
            _ => {}
        }
    }
    Ok((restored, missing, failed, retired))
}

fn wake(s: &Session, out: &mut String) -> io::Result<()> {
    let response = if service::streaming() {
        // Only an acknowledged finally discharges the local obligation.
        // Otherwise stop_events still releases the CPU lock by token. It
        // never repeats wake restoration or the composite request.
        let reply = dex(
            "stopPostflight",
            &[&s.user.to_string(), &s.pkg, &s.owner, &s.token.to_string()],
        )?;
        events::postflight_owns_lock(s);
        reply
    } else {
        dex("wake", &[&s.user.to_string(), &s.pkg, &s.owner])?
    };
    let skipped = response.trim() == "SKIP";
    let label = if skipped { "RESTORE_SKIP" } else { "RESTORE" };
    let _ = writeln!(
        out,
        "CGROUP_FREEZE_STOP_PRIMARY_WAKE_BLOCK_{label} user={} package={} owner={} result={}",
        s.user,
        s.pkg,
        s.owner,
        sanitize(&response)
    );
    if skipped || is_ok(&response, "wake-restore-package") {
        Ok(())
    } else {
        Err(invalid())
    }
}

pub(super) fn stop(state: &mut State, token: i32, user: i32, pkg: &str) -> Out {
    stop_snapshot(state, token, user, pkg).map(|(out, _)| out)
}

pub(super) fn stop_snapshot(
    state: &mut State,
    token: i32,
    user: i32,
    pkg: &str,
) -> io::Result<(String, Option<Session>)> {
    let start = Instant::now();
    let mut out = format!(
        "CGROUP_FREEZE_STOP_BEGIN token={token} expectedUser={user} expectedPackage={pkg}\n"
    );
    let Some(mut s) = lookup(state, token)? else {
        // READ proved absence. Do not race a new journal writer with DEL.
        let _=writeln!(out,"CGROUP_FREEZE_STOP_MISSING token={token} stateDeleted=true\nCGROUP_FREEZE_STOP_DONE ok=true token={token} restored=0 missingPath=0 failed=0 stateDeleted=true reason=missing elapsedMs={}",start.elapsed().as_millis());
        out.push_str(&result(
            "cgroup-stop",
            true,
            token,
            [-1; 5],
            Some((true, true)),
            None,
        ));
        return Ok((out, None));
    };
    if (user >= 0 && s.user != user) || (!pkg.is_empty() && pkg != s.pkg) {
        let why = if user >= 0 && s.user != user {
            "user_mismatch"
        } else {
            "package_mismatch"
        };
        let _=writeln!(out,"CGROUP_FREEZE_STOP_REJECTED token={token} reason={why} actualUser={} actualPackage={} stateRetained=true\nCGROUP_FREEZE_STOP_DONE ok=false token={token} stateDeleted=false reason={why}",s.user,s.pkg);
        out.push_str(&result(
            "cgroup-stop",
            false,
            token,
            [-1; 5],
            Some((false, false)),
            None,
        ));
        return Ok((out, None));
    }
    s.active = false;
    if let Some(live) = state.sessions.get_mut(&token) {
        live.active = false;
    }
    let mut restored = 0;
    let mut missing = 0;
    let mut failed = 0;
    let mut reason = "ok";
    let mut thawed = false;
    let work = (|| -> io::Result<()> {
        // Even an idle restore can acquire the UID parent during promote-write.
        if s.needs_end() {
            reason = "backup_scope_release_unconfirmed";
            end_scope(&s)?;
            let _=writeln!(out,"CGROUP_FREEZE_SCOPE command=SCOPE_END uid=-1 token={token} reply=CGFREEZER_SCOPE result=RELEASED");
        }
        if let Some(to) = target(state, &s) {
            reason = "ownership_transfer_unconfirmed";
            transfer(state, &s, to, &mut out)?;
            thawed = true;
            return Ok(());
        }
        reason = "restore_or_delete_failed";
        let retired;
        (restored, missing, failed, retired) = thaw(&mut s, 1500, &mut out, "CGROUP_FREEZE_STOP")?;
        if failed != 0 {
            return Err(invalid());
        }
        if s.primary() {
            reason = "wake_restore_unconfirmed";
            wake(&s, &mut out)?;
        }
        thawed = true;
        reason = "token_retirement_unconfirmed";
        if !retired && !s.entries.is_empty() {
            if !journal(&format!("DEL {token}"), &[])?.is_empty() {
                return Err(invalid());
            }
        }
        Ok(())
    })();
    stop_events(&s);
    let ok = work.is_ok();
    if ok {
        reason = "ok";
        state.sessions.remove(&token);
    } else {
        failed = failed.max(1);
        if matches!(
            reason,
            "backup_scope_release_unconfirmed" | "ownership_transfer_unconfirmed"
        ) {
            state.poison(s.user, &s.pkg, reason);
        }
        state.sessions.insert(token, s.clone());
        let _ = writeln!(
            out,
            "CGROUP_FREEZE_STOP_ERROR token={token} reason={reason} stateRetained=true"
        );
    }
    let status = if ok { "OK" } else { "FAILED" };
    let _=writeln!(out,"CGROUP_FREEZE_STOP_{status} token={token} user={} package={} restored={restored} missingPath={missing} failed={failed} stateDeleted={ok}",s.user,s.pkg);
    let ms = start.elapsed().as_millis();
    let _=writeln!(out,"CGROUP_FREEZER_SUMMARY stage=stop ok={ok} token={token} user={} package={} checked={} frozenCount=0 alreadyFrozen=0 skipped=0 restored={restored} missingPath={missing} failed={failed} stateFlag={ok} elapsedMs={ms}",s.user,s.pkg,s.entries.len());
    let _=writeln!(out,"CGROUP_FREEZE_STOP_DONE ok={ok} token={token} restored={restored} missingPath={missing} failed={failed} stateDeleted={ok} reason={reason} elapsedMs={ms}");
    out.push_str(&result(
        "cgroup-stop",
        ok,
        token,
        [s.entries.len() as i32, restored, 0, failed, missing],
        Some((thawed, ok)),
        None,
    ));
    Ok((out, Some(s)))
}

fn attempt(state: &mut State, token: i32, user: i32, pkg: &str, out: &mut String) -> bool {
    match stop(state, token, user, pkg) {
        Ok(raw) => {
            out.push_str(&raw);
            is_ok(&raw, "cgroup-stop")
        }
        Err(_) => {
            let _ = writeln!(
                out,
                "CGROUP_FREEZE_STATE_UNREADABLE token={token} stateRetained=true retry=true"
            );
            false
        }
    }
}

pub(super) fn restore_package(
    state: &mut State,
    user: i32,
    pkg: &str,
    reason: &str,
    observer: bool,
) -> Out {
    if user < 0 || !valid_pkg(pkg) {
        return Err(invalid());
    }
    let mut out = format!(
        "CGROUP_FREEZE_PERSISTENT_RESTORE_PACKAGE_BEGIN user={user} package={pkg} reason={}\n",
        sanitize(reason)
    );
    let mut total = 0;
    let mut completed = 0;
    let mut skipped = 0;
    for s in persisted()? {
        if s.user != user || s.pkg != pkg {
            continue;
        }
        if observer {
            if !s.owner.starts_with("processObserver-") {
                continue;
            }
            if state.sessions.get(&s.token).is_some_and(|live| {
                live.user != user
                    || live.pkg != pkg
                    || live.owner != s.owner
                    || live.entries.is_empty()
                    || live.entries.iter().any(|e| e.owner != s.owner)
            }) {
                skipped += 1;
                continue;
            }
        }
        total += 1;
        completed += i32::from(attempt(state, s.token, user, pkg, &mut out));
    }
    let failed = total - completed;
    let ok = failed == 0 && skipped == 0;
    let _=writeln!(out,"CGROUP_FREEZE_PERSISTENT_RESTORE_PACKAGE_DONE user={user} package={pkg} tokens={total} ok={completed} skipped={skipped} fail={failed} stateDeleted={ok}");
    out.push_str(&result(
        "cgroup-restore-package",
        ok,
        -1,
        [total + skipped, completed, skipped, failed, 0],
        Some((ok, ok)),
        Some((user, pkg)),
    ));
    Ok(out)
}

fn recover_leases() -> io::Result<()> {
    match journal("LEASES", &[])?.as_str() {
        "false" => return Ok(()),
        "true" => {}
        _ => return Err(invalid()),
    }
    let raw = native("RECOVER_LEASES", 30000)?;
    // The worker checks active mutators independently. A read-only probe
    // can legitimately still be counted as a live child.
    require(
        raw.trim()
            .strip_prefix("CGFREEZER_LEASE_RECOVERY_DONE ok=true activeChildren=")
            .is_some_and(|n| n.parse::<usize>().is_ok()),
    )
}

pub(super) fn cleanup(state: &mut State, reason: &str, ttl: Option<i64>) -> Out {
    let stale = ttl.is_some();
    let ttl = ttl.unwrap_or_default().max(0);
    let (op, label) = if stale {
        ("cgroup-cleanup", "CLEANUP_STALE")
    } else {
        ("cgroup-restore-all", "PERSISTENT_RESTORE_ALL")
    };
    let mut out = format!(
        "CGROUP_FREEZE_{label}_BEGIN reason={} ttlMs={ttl}\n",
        sanitize(reason)
    );
    let Ok((sessions, corrupt)) = journal("READ", &[]).and_then(|raw| collect(&raw, true)) else {
        out.push_str("CGROUP_FREEZE_STATE_UNREADABLE stateRetained=true retry=true\n");
        out.push_str(&result(op, false, -1, [1, 0, 0, 1, 0], None, None));
        return Ok(out);
    };
    if corrupt {
        out.push_str("CGROUP_FREEZE_STATE_INVALID stateRetained=true\n");
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| invalid())?
        .as_millis() as i64;
    let mut total = 0;
    let mut completed = 0;
    for s in &sessions {
        if ttl > 0 && now.saturating_sub(s.started) < ttl {
            continue;
        }
        total += 1;
        if state
            .sessions
            .get(&s.token)
            .is_some_and(|live| live.owner != s.owner)
        {
            let _ = writeln!(
                out,
                "CGROUP_FREEZE_STATE_INVALID token={} stateRetained=true",
                s.token
            );
            continue;
        }
        completed += i32::from(attempt(state, s.token, s.user, &s.pkg, &mut out));
    }
    let mut failed = total - completed;
    if stale && ttl == 0 {
        if recover_leases().is_err() {
            failed += 1;
            out.push_str("CGROUP_FREEZE_NATIVE_LEASE_CLEANUP_FAILED stateRetained=true\n");
        } else {
            out.push_str("CGROUP_FREEZE_NATIVE_LEASE_CLEANUP_OK\n");
        }
    }
    let ok = failed == 0 && !corrupt;
    if stale {
        let _=writeln!(out,"CGROUP_FREEZE_CLEANUP_STALE_DONE scanned={} stale={total} ok={completed} fail={failed}",sessions.len());
    } else {
        let _=writeln!(out,"CGROUP_FREEZE_PERSISTENT_RESTORE_ALL_DONE tokens={total} ok={completed} fail={failed} stateDeleted={ok}");
    }
    out.push_str(&result(
        op,
        ok,
        -1,
        [total, completed, 0, failed, 0],
        None,
        None,
    ));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROW: &str =
        "1\t0\torg.test\t234\t10001\t1\tbackup_app_scope\t1\t1\t/leaf/cgroup.freeze\torg.test\t847";
    const ACK:&str="CGFREEZER_SESSION_ENTRY index=0 pid=234 result=kept\nCGFREEZER_SESSION_DONE checked=1 failed=0\nCGFREEZER_SESSION_COMMIT token=1 retired=false\n";

    #[test]
    fn strict_receipt_precedes_callbacks() {
        let mut s = collect(ROW, false).unwrap().0.remove(0);
        let mut out = String::new();
        for raw in [
            ACK.replace("pid=234", "pid=235"),
            ACK.replace("index=0", "index=1"),
            ACK.replace("retired=false", "retired=true"),
            ACK.replace("token=1", "token=11"),
            ACK.replace("kept", "missing_extra"),
            ACK.replace("checked=1", "checked=0"),
            format!("{ACK}{ACK}"),
            ACK.lines().take(2).collect::<Vec<_>>().join("\n"),
        ] {
            assert!(verify(&mut s, &raw, &mut out, "TEST", true).is_err());
            assert!(!s.entries[0].kept);
        }
        assert_eq!(
            verify(&mut s, ACK, &mut out, "TEST", true).unwrap(),
            (1, 0, 0, false)
        );
        assert!(s.entries[0].kept);
        assert_eq!(
            verify(
                &mut s,
                &ACK.replace("kept", "cleared"),
                &mut out,
                "TEST",
                true
            )
            .unwrap(),
            (1, 0, 0, false)
        );
        assert!(s.entries[0].saw_thaw && !s.entries[0].kept);
    }

    #[test]
    fn independent_recovery_only() {
        let other = ROW.replacen("1\t0", "2\t0", 1);
        let raw = format!("{ROW}\n1\tbroken\n{other}");
        assert!(collect(&raw, false).is_err());
        let (rows, corrupt) = collect(&raw, true).unwrap();
        assert!(corrupt);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].token, 2);
        assert!(!rows[0].active);
        let mixed = format!("{ROW}\n{}", ROW.replace("org.test", "org.other"));
        assert!(collect(&mixed, true).unwrap().0.is_empty());
    }

    #[test]
    fn zero_leaf_submitted_scope_still_requires_end() {
        let s = Session {
            owner: "restore_app_scope".into(),
            submitted: true,
            ..Default::default()
        };
        assert!(s.needs_end());
    }
}
