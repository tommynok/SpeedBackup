//! Timeline's whole-UID barrier is independent of regular app scope policy.
//! Record the parent undo row before asking the worker to mutate the parent.
use super::*;

fn checked_start(raw: &str) -> io::Result<(i32, bool)> {
    let mut lines = raw
        .lines()
        .filter(|l| l.starts_with("SBRESULT\t1\tcgroup-start\t"));
    let row = lines.next().ok_or_else(invalid)?;
    let f: Vec<_> = row.split('\t').collect();
    require(lines.next().is_none() && f.len() == 15)?;
    let token = if f[5] == "-" { -1 } else { int::<i32>(f[5])? };
    let complete = token > 0
        && matches!(f[3], "ok" | "skipped")
        && f[4] == "0"
        && f[6].parse::<usize>().is_ok()
        && f[6] == f[7]
        && raw.split_whitespace().any(|w| w == "stateWritten=true");
    Ok((token, complete))
}

fn extend(
    state: &mut State,
    token: i32,
    user: i32,
    uid: i32,
    pkg: &str,
    root: &str,
) -> io::Result<()> {
    let s = state.sessions.get_mut(&token).ok_or_else(invalid)?;
    require(s.user == user && s.pkg == pkg && s.owner == "timeline")?;
    let prefix = format!("{root}/");
    require(
        s.entries
            .iter()
            .all(|e| e.uid == uid && e.path.starts_with(&prefix)),
    )?;
    let scope = Entry {
        token,
        user,
        pkg: pkg.into(),
        uid,
        pid: -1,
        process: pkg.into(),
        owner: "timeline".into(),
        path: format!("{prefix}cgroup.freeze"),
        original: "0".into(),
        frozen: "0".into(),
        started: s.started,
        ..Entry::default()
    };
    // Include the parent in a rollback even if the ADD reply is lost. The
    // worker checks the full journal before it can release any submitted row.
    s.entries.insert(0, scope);
    require(journal(&format!("ADD {token}"), &s.entries[..1])?.is_empty())?;
    require(journal(&format!("TIMELINE_BEGIN {token} {uid}"), &[])?.is_empty())
}

fn begin(state: &mut State, user: i32, uid: i32, pkg: &str) -> Out {
    require(
        user >= 0
            && uid / 100000 == user
            && (10000..99000).contains(&(uid % 100000))
            && valid_pkg(pkg),
    )?;
    let root = journal(&format!("TIMELINE_READY {uid}"), &[])?;
    require(Path::new(&root).is_absolute())?;
    let conflicts = |s: &Session| s.user == user && s.pkg == pkg;
    require(
        !state.sessions.values().any(conflicts) && !release::persisted()?.iter().any(conflicts),
    )?;
    for attempt in 0..2 {
        let raw = start(state, user, pkg, -1, 3000, "timeline", false, false)?;
        let (token, complete) = checked_start(&raw)?;
        if complete {
            if let Err(e) = extend(state, token, user, uid, pkg, &root) {
                let _ = release::stop(state, token, user, pkg);
                return Err(e);
            }
            return Ok(token.to_string());
        }
        if token > 0 {
            let released = release::stop(state, token, user, pkg)?;
            require(is_ok(&released, "cgroup-stop"))?;
        }
        if state.poisoned || attempt != 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err(invalid())
}

fn check(state: &State, token: i32, user: i32, uid: i32) -> Out {
    let s = state.sessions.get(&token).ok_or_else(invalid)?;
    require(s.user == user && s.owner == "timeline" && uid / 100000 == user)?;
    let control = s.entries.first().ok_or_else(invalid)?;
    require(control.pid == -1 && control.uid == uid && control.token == token)?;
    let root = journal(&format!("TIMELINE_CHECK {uid}"), &[])?;
    require(control.path == format!("{root}/cgroup.freeze"))?;
    Ok("OK".into())
}

fn parent_baseline(uid: i32) -> Out {
    let root = journal(&format!("TIMELINE {uid}"), &[])?;
    require(root == format!("/sys/fs/cgroup/apps/uid_{uid}"))?;
    let path = format!("{root}/cgroup.freeze");
    match fs::read_to_string(&path)?.trim() {
        "0" => {}
        "1" => {
            let rc = super::super::with_cgfreezer_output(&mut io::sink(), || {
                super::super::cmd_thaw_path(&path, "0", 1000)
            });
            require(rc == 0 && fs::read_to_string(&path)?.trim() == "0")?;
        }
        _ => return Err(invalid()),
    }
    Ok("OK".into())
}

fn baseline(pid: i32, path: &str, before: &str, birth: i64) -> Out {
    require(pid > 1 && birth > 0 && matches!(before, "0" | "1"))?;
    // Ignore exited tasks or a reused PID. Never thaw its replacement.
    let observed = proc_birth(pid);
    if observed != birth {
        require(observed > 0 || !Path::new(&format!("/proc/{pid}")).try_exists()?)?;
        return Ok("OK".into());
    }
    let uid = super::super::parse_status_uid_c(pid);
    require(
        uid >= 10000 && path == format!("/sys/fs/cgroup/apps/uid_{uid}/pid_{pid}/cgroup.freeze"),
    )?;
    let dir = super::super::cg_v2_dir_for_pid(pid).ok_or_else(invalid)?;
    require(dir.join("cgroup.freeze") == Path::new(path) && proc_birth(pid) == birth)?;
    let rc = super::super::with_cgfreezer_output(&mut io::sink(), || {
        super::super::cmd_thaw_pid(pid, path, before, 1000)
    });
    require(rc == 0)?;
    Ok("OK".into())
}

pub(super) fn run(state: &mut State, op: &str, a: &[String]) -> Out {
    match (op, a) {
        ("timelineStart", [user, uid, pkg]) => begin(state, int(user)?, int(uid)?, pkg),
        ("timelineCheck", [token, user, uid]) => check(state, int(token)?, int(user)?, int(uid)?),
        ("timelineCheck", [uid]) => {
            let root = journal(&format!("TIMELINE_CHECK {}", int::<i32>(uid)?), &[])?;
            require(Path::new(&root).is_absolute())?;
            Ok("OK".into())
        }
        ("timelineBaseline", [op, uid]) if op == "save" => snapshot_baseline(int(uid)?),
        ("timelineBaseline", [op, uid]) if op == "restore" => restore_baseline(int(uid)?),
        _ => Err(invalid()),
    }
}

// Keep the legacy watchdog JSON schema. The baseline lives inside the same
// private work directory used for the timeline journal, never a supplied path.
fn snapshot_baseline(uid: i32) -> Out {
    let root = journal(&format!("TIMELINE_READY {uid}"), &[])?;
    require(root == format!("/sys/fs/cgroup/apps/uid_{uid}"))?;
    let mut rows = Vec::new();
    for item in fs::read_dir(&root)? {
        let dir = item?;
        let name = dir.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|n| n.strip_prefix("pid_"))
            .and_then(|n| n.parse::<i32>().ok())
        else {
            continue;
        };
        let birth = proc_birth(pid);
        if birth <= 0 || matches!(super::super::proc_state_char_rs(pid), 'X' | 'Z' | 'x') {
            continue;
        }
        let path = dir.path().join("cgroup.freeze");
        require(
            path == Path::new(&format!("{root}/pid_{pid}/cgroup.freeze"))
                && path.canonicalize()? == path,
        )?;
        let before = fs::read_to_string(&path)?;
        require(
            matches!(before.trim(), "0" | "1")
                && proc_birth(pid) == birth
                && super::super::parse_status_uid_c(pid) == uid,
        )?;
        rows.push(serde_json::json!({"pid":pid,"start":birth.to_string(),"path":path,"before":before.trim()}));
    }
    let raw = serde_json::to_vec(&serde_json::json!({"uid":uid,"pids":rows}))?;
    let work = run_dir();
    let tmp = work.join(".baseline.pending");
    let mut pending = fs::OpenOptions::new()
        .write(true)
        .mode(0o600)
        .create_new(true)
        .open(&tmp)?;
    let published = (|| -> io::Result<()> {
        pending.write_all(&raw)?;
        pending.sync_all()?;
        fs::rename(&tmp, work.join("baseline.json"))?;
        fs::File::open(&work)?.sync_all()
    })();
    if published.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    published?;
    Ok("OK".into())
}

fn restore_baseline(uid: i32) -> Out {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(speedbackup_native_rs::O_NOFOLLOW_NATIVE | speedbackup_native_rs::O_NONBLOCK)
        .open(run_dir().join("baseline.json"))?;
    let meta = file.metadata()?;
    require(
        meta.is_file()
            && meta.nlink() == 1
            && meta.uid() == 0
            && meta.mode() & 0o022 == 0
            && meta.len() <= 8 * 1024 * 1024,
    )?;
    let saved: serde_json::Value = serde_json::from_reader(file.take(8 * 1024 * 1024))?;
    require(saved["uid"].as_i64() == Some(i64::from(uid)))?;
    let mut rows = Vec::new();
    for item in saved["pids"].as_array().ok_or_else(invalid)? {
        let pid =
            i32::try_from(item["pid"].as_i64().ok_or_else(invalid)?).map_err(|_| invalid())?;
        let birth = int::<i64>(item["start"].as_str().ok_or_else(invalid)?)?;
        let path = item["path"].as_str().ok_or_else(invalid)?;
        let before = item["before"].as_str().ok_or_else(invalid)?;
        require(
            pid > 1
                && birth > 0
                && matches!(before, "0" | "1")
                && path == format!("/sys/fs/cgroup/apps/uid_{uid}/pid_{pid}/cgroup.freeze"),
        )?;
        rows.push((pid, path, before, birth));
    }
    parent_baseline(uid)?;
    for (pid, path, before, birth) in rows {
        baseline(pid, path, before, birth)?;
    }
    Ok("OK".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timeline_requires_complete_start_and_written_state() {
        let ack="CGROUP_FREEZE_IDLE_SESSION stateWritten=true\nSBRESULT\t1\tcgroup-start\tskipped\t0\t123\t0\t0\t0\t0\t-\t-\t-\t-\t-\n";
        assert_eq!(checked_start(ack).unwrap(), (123, true));
        assert!(
            !checked_start(&ack.replace("stateWritten=true", "stateWritten=false"))
                .unwrap()
                .1
        );
        assert!(
            !checked_start(&ack.replace("123\t0\t0", "123\t1\t0"))
                .unwrap()
                .1
        );
        assert!(checked_start(&format!("{ack}{ack}")).is_err());
        assert!(checked_start("CGROUP_FREEZE_IDLE_SESSION stateWritten=true\n").is_err());
    }
}
