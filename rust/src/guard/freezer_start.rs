//! One worker owns admission, the complete freeze pass and durable receipt.
//! The per-leaf lease remains in force until an acknowledged release.
use super::*;
use crate::cgfreezer as cg;

fn part<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.split_ascii_whitespace()
        .find_map(|item| item.split_once('=').filter(|p| p.0 == key).map(|p| p.1))
}
fn num(line: &str, key: &str) -> io::Result<usize> {
    part(line, key)
        .and_then(|s| s.parse().ok())
        .ok_or_else(invalid)
}
fn quote(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\t', "%09")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}
struct Start<'a> {
    pkg: &'a str,
    user: i32,
    timeout: i64,
    pid: i32,
    owner: &'a str,
    stamp: u64,
    token: i32,
}
impl Start<'_> {
    fn primary(&self) -> bool {
        matches!(self.owner, "backup_app_scope" | "restore_app_scope")
    }
    fn parse<'a>(args: &'a [String]) -> io::Result<Start<'a>> {
        let [_, pkg, user, timeout, pid, owner, stamp, token] = args else {
            return Err(invalid());
        };
        let s = Start {
            pkg,
            user: user.parse().map_err(|_| invalid())?,
            timeout: timeout.parse().map_err(|_| invalid())?,
            pid: pid.parse().map_err(|_| invalid())?,
            owner,
            stamp: stamp.parse().map_err(|_| invalid())?,
            token: token.parse().map_err(|_| invalid())?,
        };
        if !cg::is_valid_pkg_name(pkg)
            || s.user < 0
            || s.token <= 0
            || s.stamp == 0
            || !(100..=5000).contains(&s.timeout)
            || owner.is_empty()
            || owner.len() > 256
            || owner.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(invalid());
        }
        Ok(s)
    }
    fn rows(&self, report: &str) -> io::Result<String> {
        let mut rows = String::new();
        for line in report
            .lines()
            .filter(|s| s.starts_with("CGFREEZER_FREEZE_PKG_ENTRY ok=true "))
        {
            let pid = num(line, "pid")?;
            let uid = num(line, "uid")?;
            let birth = num(line, "startTime")?;
            let process = part(line, "process").ok_or_else(invalid)?;
            let path = part(line, "path").ok_or_else(invalid)?;
            if pid < 2
                || uid / 100000 != self.user as usize
                || birth == 0
                || !path.starts_with('/')
                || part(line, "package") != Some(self.pkg)
            {
                return Err(invalid());
            }
            let before = part(line, "beforeFreeze") == Some("1");
            let frozen = before || part(line, "beforeFrozen") == Some("1");
            use std::fmt::Write as _;
            writeln!(
                rows,
                "{}\t{}\t{}\t{pid}\t{uid}\t{}\t{}\t{}\t{}\t{}\t{}\t{birth}",
                self.token,
                self.user,
                self.pkg,
                self.stamp,
                self.owner,
                before as u8,
                frozen as u8,
                quote(path),
                quote(process)
            )
            .map_err(|_| invalid())?;
        }
        Ok(rows)
    }
    // A second v1 token sees our managed destination. It must inherit
    // the original destination, never restore back into that frozen group.
    fn origins(&self, raw: &str, rows: &str) -> io::Result<String> {
        if !rows.contains("/cgroup.procs") {
            return Ok(rows.to_owned());
        }
        let mut result = String::new();
        for line in rows.lines() {
            let r = Row::parse(line).ok_or_else(invalid)?;
            if r.path
                .ends_with(&format!("/speedbackup_frozen_{}/cgroup.procs", r.pid))
            {
                let prior = raw
                    .lines()
                    .filter_map(Row::parse)
                    .filter(|o| {
                        (o.user, o.pkg, o.pid, o.uid, o.birth)
                            == (r.user, r.pkg, r.pid, r.uid, r.birth)
                            && o.path.ends_with("/cgroup.procs")
                            && !o.path.contains("/speedbackup_frozen_")
                    })
                    .min_by_key(|o| o.started)
                    .ok_or_else(invalid)?;
                let mut fields = line.split('\t').collect::<Vec<_>>();
                fields[7] = prior.original;
                fields[9] = prior.path;
                result.push_str(&fields.join("\t"))
            } else {
                result.push_str(line)
            }
            result.push('\n');
        }
        Ok(result)
    }
    fn execute(&self, state: &Path) -> io::Result<i32> {
        // Serialize admission with final release. Reject an ambiguous journal
        // before touching any cgroup, even on a standalone helper.
        let _guard = journal_lock(state)?;
        let original = read(state)?;
        if (!original.is_empty() && !original.ends_with('\n'))
            || original
                .lines()
                .any(|l| !l.is_empty() && Row::parse(l).is_none_or(|r| r.token == self.token))
        {
            return Err(invalid());
        }
        // A primary request always covers the package. A departed callback PID
        // re-enters the full package scan instead of certifying absence.
        let target = if self.pid > 1 && !self.primary() {
            cg::snapshot_package_target(self.pid, self.pkg, self.user)
        } else {
            None
        };
        let selected = target.as_ref().map(|t| (t.pid, t.start_time));
        let mut trace = Vec::with_capacity(4096);
        let rc = cg::with_cgfreezer_output(&mut trace, || {
            cg::freeze_package_pass(
                self.pkg,
                self.user,
                self.timeout,
                false,
                false,
                selected,
                target,
                false,
            )
        });
        let report = std::str::from_utf8(&trace).map_err(|_| invalid())?;
        let done = report
            .lines()
            .rev()
            .find(|s| s.starts_with("CGFREEZER_FREEZE_PKG_DONE "))
            .ok_or_else(invalid)?;
        let checked = num(done, "checked")?;
        let frozen = num(done, "frozen")?;
        let failed = num(done, "failed")?;
        let already = num(done, "alreadyFrozen").unwrap_or(0);
        let actual = self.rows(report)?;
        let rows = self.origins(&original, &actual)?;
        let idle = rc == 10
            && part(done, "reason") == Some("no_alive_pid")
            && num(done, "scanned")? == 0
            && checked == 0
            && frozen == 0
            && failed == 0;
        let uncertain = rows.lines().count() != frozen
            || report.contains("noRetry=true")
            || (!idle && (rc != 0 || frozen == 0 || part(done, "ok") != Some("true")));
        let partial = self.primary() && (failed > 0 || checked != frozen);
        let mut next = original.clone();
        next.push_str(&rows);
        let committed = !rows.is_empty()
            && publish(state, &next)
                .inspect_err(|e| {
                    eprintln!(
                        "CGFREEZER_SESSION_JOURNAL ok=false op=publish errno={}",
                        e.raw_os_error().unwrap_or(0)
                    );
                })
                .is_ok();
        if uncertain {
            // Successful entries remain durable evidence even if a later
            // target failed. Worker failure also triggers lease recovery.
            return Err(invalid());
        }
        let mut status = if idle { "idle" } else { "ok" };
        if !idle && (!committed || partial || cg::freeze_peer_closed()) {
            let undo = actual
                .lines()
                .map(|l| Row::parse(l).ok_or_else(invalid))
                .collect::<io::Result<Vec<_>>>()?;
            let mut complete = true;
            let mut missing = false;
            for row in undo.iter().rev() {
                match restore(row, self.timeout) {
                    Ok("missing") => missing = true,
                    Ok(_) => (),
                    Err(_) => complete = false,
                }
            }
            if complete && publish(state, &original).is_ok() {
                status = if !committed {
                    "state_write_failed"
                } else if partial && !missing && self.owner == "backup_app_scope" {
                    "rescan"
                } else {
                    "partial_package_freeze"
                };
            } else {
                // Preserve both layers of evidence. A failed write may have completed
                // rename before the directory sync failed.
                let _ = publish(state, &next);
                status = "rollback_pending";
            }
        }
        cg::cgfreezer_write_bytes(&trace);
        cg::cgfreezer_println(format_args!("CGFREEZER_SESSION_START token={} status={status} checked={checked} frozen={frozen} failed={failed} alreadyFrozen={already}",self.token));
        cg::cgfreezer_write_bytes(rows.as_bytes());
        cg::cgfreezer_println(format_args!("CGFREEZER_SESSION_END token={}", self.token));
        Ok(if status == "rollback_pending" { 74 } else { 0 })
    }
}
pub(crate) fn run(socket: &str, args: &[String]) -> i32 {
    match Start::parse(args).and_then(|start| start.execute(&state(socket)?)) {
        Ok(rc) => rc,
        Err(_) => {
            cg::cgfreezer_println(format_args!(
                "CGFREEZER_COMMAND_UNCERTAIN noRetry=true reason=session_start"
            ));
            74
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_and_receipt() {
        let args = "FREEZE_SESSION org.example 0 1500 123 backup_app_scope 1234567 998"
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        let request = Start::parse(&args).unwrap();
        assert!(request.primary());
        let old="4\t0\torg.example\t123\t10111\t1\tmanual\t0\t0\t/freezer/old/cgroup.procs\torg.example\t784\n";
        let new="998\t0\torg.example\t123\t10111\t2\tmanual\t1\t1\t/freezer/speedbackup_frozen_123/cgroup.procs\torg.example\t784\n";
        assert!(request
            .origins(old, new)
            .unwrap()
            .contains("\t0\t1\t/freezer/old/"));
        assert!(request.origins(&old.replace("784", "785"), new).is_err());
        let receipt="CGFREEZER_FREEZE_PKG_ENTRY ok=true package=org.example user=0 pid=123 uid=10111 process=org.example backend=v2 path=/sys/fs/cgroup/uid_10111/pid_123/cgroup.freeze beforeFreeze=0 beforeFrozen=1 startTime=784 rc=0";
        let rows = request.rows(receipt).unwrap();
        let row = Row::parse(rows.trim_end()).unwrap();
        assert_eq!(
            (row.token, row.pid, row.uid, row.birth, row.original),
            (998, 123, 10111, 784, "0")
        );
        assert!(request.rows(&receipt.replace("784", "0")).is_err());
        assert!(request.rows(&receipt.replace("10111", "110111")).is_err());
    }
}
