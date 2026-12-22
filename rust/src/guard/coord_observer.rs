//! Bind the Android callback id to the existing freezer journal owner.
//! The session entries themselves are the only PID and token authority.
use super::*;

fn belongs(s: &Session, id: i32, user: i32, pkg: &str) -> bool {
    s.user == user
        && s.pkg == pkg
        && s.owner.starts_with("processObserver-")
        && s.owner
            .rsplit_once("-watch-")
            .is_some_and(|(_, n)| n.parse::<i32>() == Ok(id))
}

pub(super) fn start_guard(
    state: &mut State,
    id: i32,
    user: i32,
    pkg: &str,
    pid: i32,
    timeout: i32,
    owner: &str,
) -> Out {
    require(
        (id > 0 || id == -1) && owner.starts_with("processObserver-") && !owner.contains("-watch-"),
    )?;
    // The native start transaction persists this association before returning
    // the receipt. No follow-up registration request can be lost.
    let owner = if id > 0 {
        format!("{owner}-watch-{id}")
    } else {
        owner.to_owned()
    };
    start(state, user, pkg, pid, timeout, &owner, false, false)
}
fn selected<'a>(
    state: &'a State,
    id: i32,
    user: i32,
    pkg: &'a str,
) -> impl Iterator<Item = &'a Session> {
    state
        .sessions
        .values()
        .filter(move |s| belongs(s, id, user, pkg))
}

fn covers(state: &State, id: i32, user: i32, pkg: &str, pid: i32) -> bool {
    let birth = proc_birth(pid);
    birth > 0
        && selected(state, id, user, pkg)
            .any(|s| s.entries.iter().any(|e| e.pid == pid && e.birth == birth))
        && events::owned(state, user, pkg, pid)
        && proc_birth(pid) == birth
}

fn probe(state: &mut State, id: i32, user: i32, pkg: &str, pid: i32, csv: &str) -> Out {
    let n = selected(state, id, user, pkg).count();
    if n == 0 {
        return Ok("none\t0".into());
    }
    if pid > 1 && covers(state, id, user, pkg, pid) {
        return Ok(format!("event\t{n}"));
    }
    if csv.is_empty() {
        return Ok(format!("none\t{n}"));
    }
    let live = csv
        .split(',')
        .map(int::<i32>)
        .collect::<io::Result<BTreeSet<_>>>()?;
    require(!live.is_empty() && live.iter().all(|v| *v > 1))?;
    let stale: Vec<_> = selected(state, id, user, pkg)
        .filter(|s| !s.entries.is_empty() && s.entries.iter().all(|e| !live.contains(&e.pid)))
        .map(|s| s.token)
        .collect();
    let mut details = String::new();
    for token in stale {
        let receipt = release::stop(state, token, user, pkg)?;
        let ok = actions::restored(&receipt, "cgroup-stop", token);
        let _=writeln!(details,"PROCESS_OBSERVER_CGROUP_TOKEN_PRUNE reason=stale-frozen-pids-gone token={token} alivePids={csv} released={ok} result={}",sanitize(&receipt));
        if !ok {
            return Err(invalid());
        }
    }
    let count = selected(state, id, user, pkg).count();
    let covered = pid <= 0 && count > 0 && live.iter().all(|&p| covers(state, id, user, pkg, p));
    Ok(format!(
        "{}\t{count}\n{details}",
        if covered { "all" } else { "none" }
    ))
}

fn finish(state: &mut State, id: i32, user: i32, pkg: &str, reason: &str) -> Out {
    let tokens: Vec<_> = selected(state, id, user, pkg).map(|s| s.token).collect();
    let mut details = String::new();
    let mut complete = true;
    for token in tokens {
        // A failed transfer can already have reached the durable journal.
        // Never substitute a second mutation or thaw shared leaves on doubt.
        let defer = !state.active(user, pkg, token).is_empty();
        let result = if defer {
            release::defer(state, token, user, pkg, reason)
        } else {
            release::stop(state, token, user, pkg)
        };
        let ok = result.as_ref().is_ok_and(|raw| {
            if defer {
                raw.lines().any(|l| {
                    l.starts_with("CGROUP_FREEZE_STOP_PROCESS_OBSERVER_DEFER_OK ")
                        && field(l, "token").parse::<i32>().ok() == Some(token)
                        && field(l, "stateDeleted") == "true"
                })
            } else {
                actions::restored(raw, "cgroup-stop", token)
            }
        }) && !state.sessions.contains_key(&token);
        complete &= ok;
        let _=writeln!(details,"PROCESS_OBSERVER_CGROUP_FREEZER_STOP{} integrated=1 token={token} reason={} released={ok}",if defer{"_DEFER"}else{""},safe_word(reason));
        if let Ok(raw) = result {
            details.push_str(&raw);
        }
    }
    // A coordinator restart can leave a journal without a live session.
    // Never infer completion from an empty memory table in that case.
    let mut remaining: BTreeMap<i32, BTreeSet<i32>> = BTreeMap::new();
    let mut record = |s: &Session| {
        remaining
            .entry(s.token)
            .or_default()
            .extend(s.entries.iter().map(|e| e.pid).filter(|p| *p > 1));
    };
    for s in selected(state, id, user, pkg) {
        record(s)
    }
    match release::persisted() {
        Ok(saved) => {
            for s in saved.iter().filter(|s| belongs(s, id, user, pkg)) {
                record(s)
            }
        }
        Err(_) => complete = false,
    }
    let pids = remaining
        .values()
        .flatten()
        .copied()
        .collect::<BTreeSet<_>>();
    let complete = complete && remaining.is_empty();
    Ok(format!(
        "cgroupFreezeTokens={} cgroupFrozenPids={} stateRetained={}\n{details}",
        remaining.len(),
        pids.len(),
        !complete
    ))
}

pub(super) fn run(state: &mut State, op: &str, args: &[String]) -> Out {
    let [id, u, pkg, rest @ ..] = args else {
        return Err(invalid());
    };
    let id: i32 = int(id)?;
    let user: i32 = int(u)?;
    require(id > 0 && user >= 0 && valid_pkg(pkg))?;
    match (op, rest) {
        ("observerStart", [pid, timeout, owner]) => {
            start_guard(state, id, user, pkg, int(pid)?, int(timeout)?, owner)
        }
        ("observerProbe", [pid, alive]) => probe(state, id, user, pkg, int(pid)?, alive),
        ("observerFinish", [reason]) => finish(state, id, user, pkg, reason),
        _ => Err(invalid()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn observer_has_one_authority_and_exact_scope() {
        let mut state = State::default();
        let s = Session {
            token: 17,
            user: 10,
            pkg: "a.b".into(),
            owner: "processObserver-pid-watch-13".into(),
            ..Session::default()
        };
        assert!(belongs(&s, 13, 10, "a.b"));
        assert!(!belongs(&s, 3, 10, "a.b"));
        assert!(!belongs(&s, 13, 0, "a.b"));
        assert!(!belongs(&s, 13, 10, "a.c"));
        state.sessions.insert(17, s);
        assert_eq!(probe(&mut state, 13, 10, "a.b", -1, "").unwrap(), "none\t1");
        state.sessions.remove(&17);
        assert_eq!(probe(&mut state, 13, 10, "a.b", -1, "").unwrap(), "none\t0");
    }
}
