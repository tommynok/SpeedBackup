//! Durable session table. Leaf writes are separately protected by cgroup_lease
//! before mutation, including the gap between a worker and SESSION_V1 ADD.
use speedbackup_native_rs::{O_DIRECTORY_NATIVE, O_NOFOLLOW_NATIVE, O_NONBLOCK};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::fd::AsRawFd,
    os::unix::{
        fs::{MetadataExt, OpenOptionsExt},
        net::UnixStream,
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
#[path = "freezer_start.rs"]
pub(super) mod start;
const MAX: usize = 240 * 1024;
pub(super) const NAME: &str = ".speedbackup_cgroup_freezer_state";
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid freezer session")
}
fn checked(file: &File) -> io::Result<()> {
    let m = file.metadata()?;
    if !m.is_file() || m.nlink() != 1 || m.uid() != unsafe { geteuid() } || m.mode() & 0o022 != 0 {
        return Err(invalid());
    }
    Ok(())
}
extern "C" {
    fn geteuid() -> u32;
}
pub(super) fn read_frame(stream: &mut UnixStream, first: &[u8]) -> io::Result<String> {
    let mut bytes = first.to_vec();
    let end = Instant::now() + Duration::from_secs(2);
    while !bytes.ends_with(b"\n.\n") {
        // A short first read can be shared by legacy commands such as STOP.
        // Once disambiguated they have no multi-line terminator.
        if ![b"SESSION_V1 ".as_slice(), b"THAW_SESSION ", b"FREEZE_SESSION "]
            .iter().any(|prefix| bytes.starts_with(prefix) || prefix.starts_with(&bytes))
        {
            bytes.truncate(bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len()));
            break;
        }
        if bytes.len() > MAX || Instant::now() >= end {
            return Err(invalid());
        }
        stream.set_read_timeout(Some(end.saturating_duration_since(Instant::now())))?;
        let mut buf = [0; 8192];
        let n = stream.read(&mut buf)?;
        if n == 0 {
            return Err(invalid());
        }
        bytes.extend_from_slice(&buf[..n]);
    }
    String::from_utf8(bytes).map_err(|_| invalid())
}
#[test]
fn split_prefix_resolves_both_legacy_and_framed_requests() -> io::Result<()> {
    use std::io::Write;
    for data in ["STOP", "SESSION_V1 READ\n.\n", "FREEZE_SESSION org.test 0 500 34 manual 1 2\n.\n"] {
        let (mut a, mut b) = UnixStream::pair()?;
        b.write_all(&data.as_bytes()[1..])?;
        assert_eq!(read_frame(&mut a, &data.as_bytes()[..1])?, data);
    }
    Ok(())
}
#[derive(Debug)]
struct Row<'a> {
    token: i32,
    user: i32,
    pkg: &'a str,
    pid: i32,
    uid: i32,
    started: i64,
    owner: &'a str,
    original: &'a str,
    path: &'a str,
    birth: u64,
}
impl<'a> Row<'a> {
    fn parse(line: &'a str) -> Option<Self> {
        let mut parts = line.split('\t');
        let token = parts.next()?.parse().ok()?;
        let user = parts.next()?.parse().ok()?;
        let pkg = parts.next()?;
        let pid = parts.next()?.parse().ok()?;
        let uid = parts.next()?.parse().ok()?;
        let started = parts.next()?.parse().ok()?;
        let owner = parts.next()?;
        let original = parts.next()?;
        parts.next()?;
        let path = parts.next()?;
        parts.next()?;
        let birth = parts.next().unwrap_or("0").parse::<i64>().ok()?.max(0) as u64;
        if parts.next().is_some() || token <= 0 || pkg.is_empty() || path.is_empty() {
            return None;
        }
        Some(Self {
            token,
            user,
            pkg,
            pid,
            uid,
            started,
            owner,
            original,
            path,
            birth,
        })
    }
    fn primary(&self) -> bool {
        matches!(self.owner, "backup_app_scope" | "restore_app_scope")
    }
    fn key(&self) -> (i32, i32, u64, &'a str) {
        (self.pid, self.uid, self.birth, self.path)
    }
}
// Match v1 move ownership to the earliest origin. A v2 zero always supersedes
// a stale one. Return input indexes to retain Binder-local annotations in Dex.
fn transfer(input: &str, token: i32, owner: &str) -> io::Result<(String, String)> {
    if !matches!(owner, "backup_app_scope" | "restore_app_scope") {
        return Err(invalid());
    }
    let rows = input
        .lines()
        .map(|l| Row::parse(l).ok_or_else(invalid))
        .collect::<io::Result<Vec<_>>>()?;
    let mut index = BTreeMap::new();
    let mut selected: Vec<usize> = vec![];
    for (i, row) in rows.iter().enumerate() {
        if (row.user, row.pkg) != (rows[0].user, rows[0].pkg) {
            return Err(invalid());
        }
        let slot = *index.entry(row.key()).or_insert_with(|| {
            selected.push(i);
            selected.len() - 1
        });
        let prev = &rows[selected[slot]];
        if if row.path.contains("cgroup.procs") && !row.path.ends_with("cgroup.freeze") {
            row.started < prev.started || (row.started == prev.started && prev.original != "0")
        } else {
            row.original == "0" && prev.original != "0"
        } {
            selected[slot] = i
        }
    }
    let mut lines = String::new();
    let mut indices = vec![];
    let id = token.to_string();
    let raw = input.lines().collect::<Vec<_>>();
    for i in selected {
        let mut fields = raw[i].split('\t').collect::<Vec<_>>();
        fields[0] = &id;
        fields[6] = owner;
        lines.push_str(&fields.join("\t"));
        lines.push('\n');
        indices.push(i.to_string());
    }
    Ok((lines, indices.join(",")))
}
fn read(path: &Path) -> io::Result<String> {
    let f = match OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW_NATIVE | O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(e) => return Err(e),
    };
    checked(&f)?;
    let mut raw = String::new();
    f.take(MAX as u64 + 1).read_to_string(&mut raw)?;
    if raw.len() > MAX || raw.contains('\0') {
        return Err(invalid());
    }
    Ok(raw)
}
// Only the canonical path is authoritative. Exchange reuses the other inode
// for the next update. Old kernels and filesystems still get atomic rename.
fn commit(tmp: &Path, path: &Path) -> io::Result<()> {
    #[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let from = std::ffi::CString::new(tmp.as_os_str().as_bytes())?;
        let to = std::ffi::CString::new(path.as_os_str().as_bytes())?;
        let nr = if cfg!(target_arch = "aarch64") {
            276
        } else {
            316
        };
        if unsafe {
            speedbackup_native_rs::syscall(nr, -100i32, from.as_ptr(), -100i32, to.as_ptr(), 2u32)
        } == 0
        {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if !matches!(e.raw_os_error(), Some(1 | 2 | 22 | 38 | 95)) {
            return Err(e);
        }
    }
    fs::rename(tmp, path)
}
fn publish(path: &Path, raw: &str) -> io::Result<()> {
    if raw.len() > MAX {
        return Err(invalid());
    }
    let root = path.parent().ok_or_else(invalid)?;
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(O_NOFOLLOW_NATIVE | O_DIRECTORY_NATIVE)
        .open(root)?;
    let tmp = root.join(".cg-session.pending");
    if tmp == path {
        return Err(invalid());
    }
    if raw.is_empty() {
        match fs::remove_file(&tmp) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            Err(e) => return Err(e),
        }
        match fs::remove_file(path) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    } else {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .custom_flags(O_NOFOLLOW_NATIVE | O_NONBLOCK)
            .mode(0o600)
            .open(&tmp)?;
        checked(&f)?;
        let old_len = f.metadata()?.len();
        f.write_all(raw.as_bytes())?;
        if old_len > raw.len() as u64 {
            f.set_len(raw.len() as u64)?;
        }
        f.sync_all()?;
        commit(&tmp, path)?;
    }
    dir.sync_all()
}
fn journal_lock(path: &Path) -> io::Result<File> {
    let root = path.parent().ok_or_else(invalid)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(O_NOFOLLOW_NATIVE | O_NONBLOCK)
        .mode(0o600)
        .open(root.join(".cg-session.lock"))?;
    checked(&lock)?;
    if unsafe { super::flock(lock.as_raw_fd(), 2 | 4) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(lock)
}
// A callback submits only newly observed leaves. A stale Binder mirror
// may not replace the journal or reset a previous owner's baseline.
fn refresh(raw: &str, input: &str, token: i32) -> io::Result<(String, String)> {
    let mut leaves = Vec::new();
    let mut index = BTreeMap::new();
    for line in raw.lines() {
        let row = Row::parse(line).ok_or_else(invalid)?;
        if row.token == token {
            if !row.primary() || index.insert(row.key(), leaves.len()).is_some() {
                return Err(invalid());
            }
            leaves.push(line);
        }
    }
    for line in input.lines() {
        let row = Row::parse(line).ok_or_else(invalid)?;
        if row.token != token
            || !row.primary()
            || row.pid <= 1
            || row.birth == 0
            || row.uid < 10000
            || row.uid / 100000 != row.user
            || !matches!(row.original, "0" | "1")
        {
            return Err(invalid());
        }
        if let Some(&i) = index.get(&row.key()) {
            let prev = Row::parse(leaves[i]).ok_or_else(invalid)?;
            if (row.user, row.pkg, row.owner, row.started)
                != (prev.user, prev.pkg, prev.owner, prev.started)
            {
                return Err(invalid());
            }
            // Only a proven refreeze after a system thaw changes ownership.
            if row.path.ends_with("/cgroup.freeze")
                && row.original == "0"
                && line.split('\t').nth(8) == Some("0")
                && prev.original == "1"
            {
                leaves[i] = line
            }
        } else {
            index.insert(row.key(), leaves.len());
            leaves.push(line);
        }
    }
    if leaves.is_empty() {
        return Err(invalid());
    }
    let rows = leaves.join("\n") + "\n";
    Ok((rows.clone(), rows))
}
pub(super) fn transaction(path: &Path, frame: &str) -> io::Result<String> {
    if frame.len() > MAX || frame.contains('\0') {
        return Err(invalid());
    }
    let (header, input) = frame
        .strip_suffix(".\n")
        .and_then(|s| s.split_once('\n'))
        .ok_or_else(invalid)?;
    let mut words = header.split_ascii_whitespace();
    if words.next() != Some("SESSION_V1") {
        return Err(invalid());
    }
    let op = words.next().ok_or_else(invalid)?;
    if matches!(op, "V1" | "V2" | "CORRECT" | "INHERITED") {
        return check_leaf(op, input).map(|ok| ok.to_string());
    }
    if op == "CHECK_PIDS" {
        let mut count = 0;
        for line in input.lines() {
            let mut split = line.split_ascii_whitespace();
            let pid = split
                .next()
                .and_then(|n| n.parse::<i32>().ok())
                .ok_or_else(invalid)?;
            let uid = split
                .next()
                .and_then(|n| n.parse::<i32>().ok())
                .ok_or_else(invalid)?;
            let birth = split
                .next()
                .and_then(|n| n.parse::<u64>().ok())
                .ok_or_else(invalid)?;
            if pid <= 1
                || uid < 10000
                || birth == 0
                || split.next().is_some()
                || identity(pid) != Some((uid, birth))
            {
                return Err(invalid());
            }
            count += 1;
        }
        return Ok(count.to_string());
    }
    if matches!(op, "CMDLINE" | "DEPARTED" | "PACKAGE") {
        let pid = words
            .next()
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|&n| n > 1)
            .ok_or_else(invalid)?;
        let gone = || {
            Path::new(&format!("/proc/{pid}"))
                .try_exists()
                .map(|present| !present)
        };
        if op == "DEPARTED" {
            return Ok(
                (matches!(super::proc_state_char_rs(pid), 'Z' | 'X' | 'x') || gone()?).to_string(),
            );
        }
        if op == "PACKAGE" {
            let uid = words
                .next()
                .and_then(|v| v.parse::<i32>().ok())
                .ok_or_else(invalid)?;
            let pkg = words.next().ok_or_else(invalid)?;
            let name = words.next().ok_or_else(invalid)?;
            return Ok(super::package_process_identity(pid, uid, name, pkg).to_string());
        }
        return match super::read_cmdline_c(pid, 8192) {
            Some(s) if !s.contains(['\r', '\n']) => Ok(s.trim().to_string()),
            None if gone()? => Ok(String::new()),
            _ => Err(invalid()),
        };
    }
    if op == "LEASES" {
        let dir = path.parent().ok_or_else(invalid)?.join(".cgroup_leases");
        if !dir.try_exists()? {
            return Ok("false".into());
        }
        for e in fs::read_dir(dir)? {
            let e = e?;
            let file = e.file_name();
            let name = file.to_string_lossy();
            if name.ends_with(".lease")
                || name.ends_with(".hold")
                || name.ends_with(".intent")
                || (name.starts_with(".leaf-slot") && e.metadata()?.len() != 0)
            {
                return Ok("true".into());
            }
        }
        return Ok("false".into());
    }
    if op == "PREVIOUS" {
        let pid = words
            .next()
            .and_then(|v| v.parse::<i32>().ok())
            .filter(|&n| n > 1)
            .ok_or_else(invalid)?;
        let expected = words
            .next()
            .and_then(|v| v.parse::<i64>().ok())
            .ok_or_else(invalid)?;
        if !Path::new(&format!("/proc/{pid}")).try_exists()?
            || matches!(super::proc_state_char_rs(pid), 'Z' | 'X' | 'x')
        {
            return Ok("gone".into());
        }
        let current = super::read_proc_start_time(pid).ok_or_else(invalid)?;
        return Ok(
            if current > 0 && expected > 0 && current != expected as u64 {
                "gone"
            } else {
                "live"
            }
            .into(),
        );
    }
    if op == "PROC" {
        let pid = words
            .next()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|n| *n > 0)
            .ok_or_else(invalid)?;
        let (uid, birth) = identity(pid).ok_or_else(invalid)?;
        return Ok(format!("{uid} {birth}"));
    }
    if matches!(op, "TIMELINE" | "TIMELINE_READY" | "TIMELINE_CHECK") {
        let uid = words
            .next()
            .and_then(|s| s.parse::<i32>().ok())
            .ok_or_else(invalid)?;
        let control = timeline(Path::new("/sys/fs/cgroup"), uid)?;
        let dir = control.parent().ok_or_else(invalid)?;
        if op == "TIMELINE_READY" && fs::read_to_string(&control)?.trim() != "0" {
            return Err(invalid());
        }
        if op == "TIMELINE_CHECK"
            && (fs::read_to_string(&control)?.trim() != "1" || !frozen(dir, false)?)
        {
            return Err(invalid());
        }
        return Ok(dir.to_string_lossy().into_owned());
    }
    let _guard = journal_lock(path)?;
    let raw = read(path)?;
    let mut out = String::new();
    if op == "TIMELINE_BEGIN" {
        let token = words
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(invalid)?;
        let uid = words
            .next()
            .and_then(|s| s.parse().ok())
            .ok_or_else(invalid)?;
        timeline_begin(&raw, token, uid)?;
        return Ok(String::new());
    }
    if op == "READ" {
        let selected = words
            .next()
            .map(str::parse::<i32>)
            .transpose()
            .map_err(|_| invalid())?;
        // Report primary rows before wake-block rows while preserving each session's order.
        for primary in [true, false] {
            for line in raw.lines().filter(|s| !s.trim().is_empty()) {
                let row = Row::parse(line);
                if selected.is_some_and(|token| row.as_ref().is_some_and(|r| r.token != token)) {
                    continue;
                }
                if row.is_some_and(|r| r.primary()) == primary {
                    out.push_str(line);
                    out.push('\n')
                }
            }
        }
        return Ok(out);
    }
    if matches!(op, "TOKEN" | "OPEN") {
        let reserved = raw
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| Row::parse(l).map(|r| r.token).ok_or_else(invalid))
            .collect::<io::Result<BTreeSet<_>>>()?;
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let mut seed = [0u8; 4];
        if NEXT.load(std::sync::atomic::Ordering::Relaxed) == 0 {
            File::open("/dev/urandom")?.read_exact(&mut seed)?;
            NEXT.store(
                u32::from_ne_bytes(seed) | 1,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        loop {
            let n = (NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed) & 0x3fffffff) as i32
                + 1001;
            if !reserved.contains(&n) {
                return Ok(if op == "OPEN" {
                    format!("{n}\t{}", root_info())
                } else {
                    n.to_string()
                });
            }
        }
    }
    let token = words
        .next()
        .and_then(|s| s.parse::<i32>().ok())
        .filter(|n| *n > 0)
        .ok_or_else(invalid)?;
    let donor = if op == "TRANSFER" {
        let id = words
            .next()
            .and_then(|s| s.parse::<i32>().ok())
            .filter(|&n| n > 0 && n != token)
            .ok_or_else(invalid)?;
        // Refuse stale clients that would silently drop a persisted leaf.
        let mut supplied = BTreeSet::new();
        for line in input.lines() {
            let r = Row::parse(line).ok_or_else(invalid)?;
            if r.token != id && r.token != token {
                return Err(invalid());
            }
            supplied.insert((r.token, r.user, r.pkg, r.owner, r.key(), r.original));
        }
        for r in raw
            .lines()
            .filter_map(Row::parse)
            .filter(|r| r.token == id || r.token == token)
        {
            if !supplied.contains(&(r.token, r.user, r.pkg, r.owner, r.key(), r.original)) {
                return Err(invalid());
            }
        }
        Some(id)
    } else {
        None
    };
    let (incoming, result) = match op {
        "REFRESH" => refresh(&raw, input, token)?,
        "TRANSFER" | "MERGE" => transfer(input, token, words.next().ok_or_else(invalid)?)?,
        "ADD" | "SET" => (input.to_string(), String::new()),
        "DEL" if input.is_empty() => (String::new(), String::new()),
        _ => return Err(invalid()),
    };
    if words.next().is_some() {
        return Err(invalid());
    }
    let mut identity = None;
    for line in incoming.lines() {
        let row = Row::parse(line).ok_or_else(invalid)?;
        let key = (row.user, row.pkg, row.owner);
        if row.token != token || identity.replace(key).is_some_and(|prev| prev != key) {
            return Err(invalid());
        }
    }
    let mut next = String::new();
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        // Never discard unrecognized rows, even during partial crash recovery.
        if let Some(row) = Row::parse(line) {
            if donor == Some(row.token) {
                continue;
            }
            if row.token == token {
                if identity.is_some_and(|id| id != (row.user, row.pkg, row.owner)) {
                    return Err(invalid());
                }
                if op != "ADD" {
                    continue;
                }
            }
        }
        next.push_str(line);
        next.push('\n');
    }
    next.push_str(&incoming);
    if raw != next {
        publish(path, &next)?
    }
    Ok(result)
}
fn state(socket: &str) -> io::Result<PathBuf> {
    let path = std::env::var_os("SPEEDBACKUP_CGROUP_FREEZER_STATE_FILE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or(Path::new(socket).parent().ok_or_else(invalid)?.join(NAME));
    Ok(path)
}
pub(super) fn reply(socket: &str, frame: &str) -> String {
    match state(socket).and_then(|p| transaction(&p, frame)) {
        Ok(data) => format!("SESSION_OK\n{data}\nSESSION_END\n"),
        Err(_) => "SESSION_FAILED stateRetained=true\n".into(),
    }
}

pub(super) fn standalone(socket: &str) -> i32 {
    let mut request = String::new();
    if io::stdin()
        .take(MAX as u64 + 1)
        .read_to_string(&mut request)
        .is_err()
    {
        return 74;
    }
    if request.starts_with("FREEZE_SESSION ") {
        let args = request
            .trim_end_matches(".\n")
            .split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>();
        return start::run(socket, &args);
    }
    if request.starts_with("THAW_SESSION ") {
        if request
            .lines()
            .next()
            .is_some_and(|l| l.ends_with(" FINAL"))
        {
            return finish(socket, &request);
        }
        return thaw(&request);
    }
    let output = reply(socket, &request);
    if io::stdout().write_all(output.as_bytes()).is_err() || !output.starts_with("SESSION_OK\n") {
        74
    } else {
        0
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("cg-session-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir.join(NAME)
    }
    fn row(t: i32, start: i32, origin: i32, path: &str) -> String {
        format!("{t}\t0\torg.test\t234\t10001\t{start}\tbackup_app_scope\t{origin}\t0\t{path}\torg.test\t847\n")
    }
    #[test]
    fn timeline_unconfirmed_freeze_is_cancelled() -> io::Result<()> {
        let journal = fixture("timeline-rollback");
        let dir = journal.parent().unwrap();
        let control = dir.join("cgroup.freeze");
        fs::write(&control, "0\n")?;
        fs::write(&journal, "undo")?;
        fs::write(dir.join("cgroup.events"), "frozen 0\n")?;
        assert!(freeze_timeline_control(&control, 1).is_err());
        assert_eq!(fs::read_to_string(&control)?, "0\n");
        assert_eq!(fs::read_to_string(&journal)?, "undo");
        fs::write(dir.join("cgroup.events"), "frozen 1\n")?;
        freeze_timeline_control(&control, 1)?;
        assert_eq!(fs::read_to_string(&control)?, "1\n");
        fs::remove_dir_all(dir)
    }
    #[test]
    fn journal_rejects_symlinks_without_modifying_target() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let path = fixture("nofollow");
        let dir = path.parent().unwrap();
        let target = dir.join("target");
        fs::write(&target, "unchanged")?;
        symlink(&target, &path)?;
        assert!(read(&path).is_err());
        fs::remove_file(&path)?;
        symlink(&target, dir.join(".cg-session.lock"))?;
        assert!(journal_lock(&path).is_err());
        symlink(&target, dir.join(".cg-session.pending"))?;
        assert!(publish(&path, "new").is_err());
        assert_eq!(fs::read_to_string(&target)?, "unchanged");
        let alias = dir.join("alias");
        symlink(dir, &alias)?;
        assert!(publish(&alias.join(NAME), "new").is_err());
        fs::remove_dir_all(dir)
    }
    #[test]
    fn interrupted_publish_and_recovery() -> io::Result<()> {
        let path = fixture("recovery");
        let r = row(1, 1, 0, "/uid_10001/pid_234/cgroup.freeze");
        transaction(&path, &format!("SESSION_V1 ADD 1\n{r}.\n"))?;
        assert!(transaction(&path, "SESSION_V1 DEL 1\n").is_err());
        assert_eq!(read(&path)?, r);
        fs::write(&path, format!("damaged\n{r}"))?;
        assert_eq!(
            transaction(&path, "SESSION_V1 READ\n.\n")?,
            format!("{r}damaged\n")
        );
        assert!(transaction(&path, "SESSION_V1 TOKEN\n.\n").is_err());
        transaction(&path, "SESSION_V1 DEL 1\n.\n")?;
        assert_eq!(read(&path)?, "damaged\n");
        fs::remove_dir_all(path.parent().unwrap())
    }
    #[test]
    fn overlapping_tokens_preserve_first_v1_and_zero_v2() -> io::Result<()> {
        let path = fixture("overlap");
        for (leaf, expected) in [("cgroup.procs", "0"), ("cgroup.freeze", "1")] {
            let a = row(1, 10, 1, leaf);
            let b = row(2, 11, 0, leaf);
            transaction(&path, &format!("SESSION_V1 ADD 1\n{a}.\n"))?;
            transaction(&path, &format!("SESSION_V1 ADD 2\n{b}.\n"))?;
            assert_eq!(
                transaction(
                    &path,
                    &format!("SESSION_V1 MERGE 1 backup_app_scope\n{a}{b}.\n")
                )?,
                expected
            );
            assert_eq!(read(&path)?.lines().count(), 2);
            transaction(&path, "SESSION_V1 DEL 2\n.\n")?;
            assert_eq!(read(&path)?.lines().count(), 1);
            transaction(&path, "SESSION_V1 DEL 1\n.\n")?;
            assert!(!path.exists());
        }
        fs::remove_dir_all(path.parent().unwrap())
    }
    #[test]
    fn refresh_preserves_unrelated_rows_and_refreeze_baseline() -> io::Result<()> {
        let path = fixture("refresh");
        let a = row(1, 1, 1, "/leaf/cgroup.freeze");
        let b = row(1, 1, 0, "/other/cgroup.freeze");
        publish(&path, &a)?;
        let commit = |s: &str| transaction(&path, &format!("SESSION_V1 REFRESH 1\n{s}.\n"));
        assert_eq!(commit(&b)?, format!("{a}{b}"));
        let cleared = row(1, 1, 0, "/leaf/cgroup.freeze");
        assert_eq!(commit(&cleared)?, format!("{cleared}{b}"));
        assert_eq!(commit(&a)?, format!("{cleared}{b}"));
        assert!(commit(&a.replace("org.test", "org.other")).is_err());
        assert_eq!(read(&path)?, format!("{cleared}{b}"));
        fs::remove_dir_all(path.parent().unwrap())
    }
    #[test]
    fn transfer_commits_once_and_refuses_lost_rows() -> io::Result<()> {
        let path = fixture("handoff");
        let a = row(1, 1, 1, "/leaf/cgroup.freeze");
        let b = row(2, 2, 0, "/leaf/cgroup.freeze");
        let original = format!("{a}{b}");
        publish(&path, &original)?;
        assert!(transaction(
            &path,
            &format!("SESSION_V1 TRANSFER 1 2 backup_app_scope\n{a}.\n")
        )
        .is_err());
        assert_eq!(read(&path)?, original);
        assert_eq!(
            transaction(
                &path,
                &format!("SESSION_V1 TRANSFER 1 2 backup_app_scope\n{original}.\n")
            )?,
            "1"
        );
        let raw = read(&path)?;
        assert_eq!(raw.lines().count(), 1);
        let r = Row::parse(raw.trim_end()).unwrap();
        assert_eq!((r.token, r.original), (1, "0"));
        assert_eq!(transaction(&path, "SESSION_V1 READ 2\n.\n")?, "");
        fs::remove_dir_all(path.parent().unwrap())
    }
    #[test]
    fn a_torn_staging_inode_is_never_recovery_input() -> io::Result<()> {
        let path = fixture("staging");
        let staging = path.with_file_name(".cg-session.pending");
        let first = row(1, 1, 0, "cgroup.freeze");
        let second = row(2, 1, 0, "cgroup.freeze");
        publish(&path, &first)?;
        fs::write(&staging, "incomplete".repeat(128))?;
        assert_eq!(read(&path)?, first);
        publish(&path, &second)?;
        assert_eq!(read(&path)?, second);
        publish(&path, "")?;
        assert!(!staging.exists());
        fs::remove_dir_all(path.parent().unwrap())
    }
    #[test]
    fn reused_pid_distinct_birth() {
        let a = row(1, 10, 0, "cgroup.freeze");
        let b = a.replace("847\n", "848\n");
        assert_eq!(
            transfer(&format!("{a}{b}"), 1, "backup_app_scope")
                .unwrap()
                .1,
            "0,1"
        );
    }
}

fn decode(field: &str) -> String {
    field
        .replace("%0D", "\r")
        .replace("%0A", "\n")
        .replace("%09", "\t")
        .replace("%25", "%")
}
fn frame_rows(frame: &str) -> io::Result<(i64, Vec<Row<'_>>)> {
    let (header, input) = frame
        .strip_suffix(".\n")
        .and_then(|s| s.split_once('\n'))
        .ok_or_else(invalid)?;
    let timeout = header
        .trim_end_matches(" FINAL")
        .strip_prefix("THAW_SESSION ")
        .and_then(|s| s.parse::<i64>().ok())
        .filter(|n| (100..=5000).contains(n))
        .ok_or_else(invalid)?;
    let rows = input
        .lines()
        .map(|l| Row::parse(l).ok_or_else(invalid))
        .collect::<io::Result<Vec<_>>>()?;
    let first = rows.first().ok_or_else(invalid)?;
    if rows.iter().any(|r| {
        (r.token, r.pkg, r.user, r.owner) != (first.token, first.pkg, first.user, first.owner)
    }) {
        return Err(invalid());
    }
    Ok((timeout, rows))
}
pub(super) fn release_paths(frame: &str) -> Vec<String> {
    frame_rows(frame)
        .map(|(_, rows)| {
            rows.into_iter()
                .filter(|r| r.original == "0")
                .map(|r| decode(r.path))
                .collect()
        })
        .unwrap_or_default()
}
fn timeline(root: &Path, uid: i32) -> io::Result<PathBuf> {
    if !super::is_app_uid_value(uid) {
        return Err(invalid());
    }
    let mut found = None;
    for name in ["apps", "app", ""] {
        let control = root.join(name).join(format!("uid_{uid}/cgroup.freeze"));
        match fs::metadata(&control) {
            Ok(m) if m.is_file() && found.is_none() && fs::canonicalize(&control)? == control => {
                found = Some(control)
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => (),
            _ => return Err(invalid()),
        }
    }
    found.ok_or_else(invalid)
}
fn identity(pid: i32) -> Option<(i32, u64)> {
    let birth = super::read_proc_start_time(pid)?;
    let uid = super::parse_status_uid_c(pid);
    (uid >= 0 && birth > 0 && super::read_proc_start_time(pid) == Some(birth))
        .then_some((uid, birth))
}
fn restore(row: &Row<'_>, timeout: i64) -> io::Result<&'static str> {
    let path = decode(row.path);
    let file = Path::new(&path);
    let target = match row.original {
        "0" => "0",
        "1" => "1",
        _ => return Err(invalid()),
    };
    if row.pid == -1
        && row.owner == "timeline"
        && row.pkg == "com.google.android.gms"
        && target == "0"
    {
        if row.uid / 100000 != row.user || timeline(Path::new("/sys/fs/cgroup"), row.uid)? != file {
            return Err(invalid());
        }
        return (super::cmd_thaw_path(&path, "0", timeout) == 0)
            .then_some("restored")
            .ok_or_else(invalid);
    }
    if row.pid <= 1 || row.uid < 10000 || row.uid / 100000 != row.user {
        return Err(invalid());
    }
    let pid = PathBuf::from(format!("/proc/{}", row.pid));
    if pid.try_exists()? {
        if row.birth == 0 {
            return Err(invalid());
        }
        if identity(row.pid).ok_or_else(invalid)? != (row.uid, row.birth) {
            return Ok("missing");
        }
    } else if !file.try_exists()? || file.ends_with("cgroup.freeze") {
        // A leaf which survived process death may now be owned by a different task.
        return if !file.try_exists()? {
            Ok("missing")
        } else {
            Err(invalid())
        };
    }
    if file.ends_with("cgroup.freeze") {
        if !super::valid_thaw_control(&path, true) {
            return Err(invalid());
        }
        if target == "1" && (row.primary() || row.owner.starts_with("processObserver")) {
            return match fs::read_to_string(file)?.trim() {
                "0" => Ok("cleared"),
                "1" => Ok("kept"),
                _ => Err(invalid()),
            };
        }
        if target == "0"
            && !super::snapshot_package_target(row.pid, row.pkg, row.user)
                .is_some_and(|p| p.uid == row.uid && p.start_time == row.birth)
        {
            return super::cgroup_lease::rollback_renamed_leaf(
                row.pid, row.uid, row.birth, &path, row.pkg, timeout,
            )
            .then_some("restored")
            .ok_or_else(invalid);
        }
        let group = super::cg_v2_dir_for_pid(row.pid).ok_or_else(invalid)?;
        if group.join("cgroup.freeze") != file || identity(row.pid) != Some((row.uid, row.birth)) {
            return Err(invalid());
        }
    } else if !file.ends_with("cgroup.procs") {
        return Err(invalid());
    }
    if super::cmd_thaw_pid(row.pid, &path, target, timeout) == 0 {
        Ok("restored")
    } else {
        Err(invalid())
    }
}
pub(super) fn thaw(frame: &str) -> i32 {
    let Ok((timeout, rows)) = frame_rows(frame) else {
        return 64;
    };
    restore_rows(timeout, &rows, &vec![false; rows.len()])
}
fn restore_rows(timeout: i64, rows: &[Row<'_>], held: &[bool]) -> i32 {
    let mut order = (0..rows.len()).collect::<Vec<_>>();
    order.sort_by_key(|i| rows[*i].pid >= 0);
    let mut results = vec!["failed"; rows.len()];
    for i in order {
        results[i] = if held[i] {
            "shared"
        } else {
            restore(&rows[i], timeout).unwrap_or("failed")
        };
    }
    let mut failed = 0;
    for (i, result) in results.iter().enumerate() {
        if *result == "failed" {
            failed += 1
        }
        super::cgfreezer_println(format_args!(
            "CGFREEZER_SESSION_ENTRY index={i} pid={} result={result}",
            rows[i].pid
        ));
    }
    super::cgfreezer_println(format_args!(
        "CGFREEZER_SESSION_DONE checked={} failed={failed}",
        rows.len()
    ));
    if failed == 0 {
        0
    } else {
        4
    }
}

fn root_info() -> String {
    use std::cell::RefCell;
    thread_local! {static CACHE:RefCell<Option<(Instant,String)>>=const{RefCell::new(None)};}
    CACHE.with(|cache|{
 if let Some((when,text))=cache.borrow().as_ref(){if when.elapsed()<Duration::from_secs(60){return text.clone()}}
 let base=Path::new("/sys/fs/cgroup");
 let file=base.join("cgroup.controllers");
 let list=fs::read_to_string(&file);
 let names=list.as_deref().unwrap_or("").trim();
 let info=format!("CGROUP_FREEZE_CHECK exists={} controllersFile={} controllersReadable={} hasFreezerController={} controllers={}",base.is_dir(),file.exists(),list.is_ok(),names.split_whitespace().any(|v|v=="freezer"),names.replace(['\r','\n']," "));
 cache.replace(Some((Instant::now(),info.clone())));
 info
 })
}
fn timeline_begin(raw: &str, token: i32, uid: i32) -> io::Result<()> {
    let control = timeline(Path::new("/sys/fs/cgroup"), uid)?;
    let name = control.to_str().ok_or_else(invalid)?;
    if !raw.lines().filter_map(Row::parse).any(|r| {
        r.token == token
            && r.pid == -1
            && r.uid == uid
            && r.user == uid / 100000
            && r.path == name
            && r.owner == "timeline"
            && r.pkg == "com.google.android.gms"
            && r.original == "0"
    }) || !super::valid_thaw_control(name, false)
        || fs::read_to_string(&control)?.trim() != "0"
    {
        return Err(invalid());
    }
    freeze_timeline_control(&control, 2500)
}

fn freeze_timeline_control(control: &Path, timeout_ms: i64) -> io::Result<()> {
    let name = control.to_str().ok_or_else(invalid)?;
    super::write_file_c(name, "1\n")?;
    if !super::wait_frozen(control, '1', timeout_ms).0 {
        // Cancel even a pending freeze under the journal lock. Never retire the
        // durable undo record here: stopLocked/recovery must still verify thaw.
        super::write_file_c(name, "0\n")?;
        return Err(io::Error::new(io::ErrorKind::TimedOut, "timeline freeze unconfirmed"));
    }
    Ok(())
}

fn frozen(group: &Path, v1: bool) -> io::Result<bool> {
    if v1 {
        return Ok(fs::read_to_string(group.join("freezer.state"))?.trim() == "FROZEN");
    }
    Ok(
        super::parse_events_value(&fs::read_to_string(group.join("cgroup.events"))?, "frozen")
            == '1',
    )
}
fn check_leaf(op: &str, fields: &str) -> io::Result<bool> {
    let [pid, uid, birth, pkg, control, parent, name] = fields
        .trim_end_matches('\n')
        .split('\t')
        .collect::<Vec<_>>()
        .try_into()
        .map_err(|_| invalid())?;
    let pid: i32 = pid.parse().map_err(|_| invalid())?;
    let uid: i32 = uid.parse().map_err(|_| invalid())?;
    let birth: u64 = birth.parse().map_err(|_| invalid())?;
    if pid <= 1 || uid < 10000 || birth == 0 || !super::is_valid_pkg_name(pkg) {
        return Err(invalid());
    }
    let target =
        super::snapshot_for_uid(pid, pkg, uid / 100000, Some(uid)).map_err(|_| invalid())?;
    if target.start_time != birth || (!name.is_empty() && name != target.process) {
        return Ok(false);
    }
    let file = Path::new(control);
    if fs::canonicalize(file)? != file {
        return Err(invalid());
    }
    let group = file.parent().ok_or_else(invalid)?;
    let members = || -> io::Result<bool> {
        Ok(fs::read_to_string(group.join("cgroup.procs"))?
            .split_ascii_whitespace()
            .any(|s| s.parse::<i32>() == Ok(pid)))
    };
    let result = if op == "V1" {
        let leaf = format!("/speedbackup_frozen_{pid}");
        file.ends_with("cgroup.procs")
            && group.ends_with(&leaf[1..])
            && members()?
            && frozen(group, true)?
            && super::parse_v1_freezer_relpath(pid).as_deref() == Some(leaf.as_str())
    } else {
        if !file.ends_with("cgroup.freeze")
            || super::cg_v2_dir_for_pid(pid).as_deref() != Some(group)
        {
            return Ok(false);
        }
        let uid_root = |p: &Path| {
            ["", "apps", "app"].iter().any(|dir| {
                p == Path::new("/sys/fs/cgroup")
                    .join(dir)
                    .join(format!("uid_{uid}"))
            })
        };
        let requested = |p: &Path| -> io::Result<bool> {
            Ok(fs::read_to_string(p.join("cgroup.freeze"))?.trim() == "1")
        };
        match op {
            "INHERITED" => {
                let parent = Path::new(parent);
                uid_root(parent)
                    && group != parent
                    && group.starts_with(parent)
                    && requested(parent)?
                    && frozen(parent, false)?
                    && frozen(group, false)?
            }
            "CORRECT" => {
                group.parent().is_some_and(uid_root)
                    && group.ends_with(format!("pid_{pid}"))
                    && requested(group)?
            }
            "V2" => members()? && requested(group)? && frozen(group, false)?,
            _ => false,
        }
    };
    Ok(result && identity(pid) == Some((uid, birth)))
}
#[cfg(test)]
mod controls {
    use super::*;
    #[test]
    fn v1_v2_freeze_and_thaw() -> io::Result<()> {
        let root = std::env::temp_dir().join(format!("cg-test-{}", std::process::id()));
        let group = root.join("apps/uid_10001");
        fs::create_dir_all(&group)?;
        for state in [true, false] {
            fs::write(group.join("cgroup.freeze"), if state { "1" } else { "0" })?;
            fs::write(
                group.join("cgroup.events"),
                if state {
                    "populated 1\nfrozen 1\n"
                } else {
                    "populated 1\nfrozen 0\n"
                },
            )?;
            fs::write(
                group.join("freezer.state"),
                if state { "FROZEN" } else { "THAWED" },
            )?;
            assert_eq!(frozen(&group, true)?, state);
            assert_eq!(frozen(&group, false)?, state);
            let control = timeline(&root, 10001)?;
            let target = if state { '1' } else { '0' };
            assert!(super::super::wait_frozen(&control, target, 100).0);
            assert!(
                super::super::wait_v1_state(
                    group.join("freezer.state").to_str().unwrap(),
                    target,
                    100
                )
                .0
            );
        }
        fs::create_dir(root.join("uid_10001"))?;
        fs::write(root.join("uid_10001/cgroup.freeze"), "0")?;
        assert!(timeline(&root, 10001).is_err());
        fs::remove_dir_all(root)
    }
    #[test]
    fn process_birth_is_bound_to_real_pid() {
        let pid = std::process::id() as i32;
        let actual = identity(pid).unwrap();
        assert_eq!(actual.0, unsafe { geteuid() } as i32);
        assert_eq!(actual.1, super::super::read_proc_start_time(pid).unwrap());
        assert!(identity(-1).is_none());
    }
}

// Treat the on-disk journal as authoritative. The client's receipt orders
// responses but cannot introduce a new path, PID birth or original value.
fn release_plan<'a>(
    raw: &'a str,
    requested: &[Row<'_>],
) -> io::Result<(Vec<Row<'a>>, Vec<bool>, String)> {
    let first = requested.first().ok_or_else(invalid)?;
    let mut own = std::collections::BTreeMap::new();
    for line in raw.lines() {
        if let Some(r) = Row::parse(line) {
            if r.token == first.token {
                if (r.pkg, r.user, r.owner) != (first.pkg, first.user, first.owner)
                    || own.insert(r.key(), r).is_some()
                {
                    return Err(invalid());
                }
            }
        }
    }
    let mut rows = Vec::new();
    let mut index = std::collections::BTreeMap::new();
    for req in requested {
        let r = own.remove(&req.key()).ok_or_else(invalid)?;
        index.insert(r.key(), rows.len());
        rows.push(r)
    }
    if !own.is_empty() {
        return Err(invalid());
    }
    let mut held = vec![false; rows.len()];
    let mut next = String::new();
    for line in raw.lines() {
        if let Some(other) = Row::parse(line) {
            if other.token != first.token
                && other.pkg == first.pkg
                && other.user == first.user
                && other.pid > 1
            {
                if let Some(&i) = index.get(&other.key()) {
                    held[i] = true;
                    // Carry the original unfrozen baseline to every remaining
                    // owner before allowing the caller to retire this token.
                    if rows[i].original == "0" && other.original == "1" {
                        let mut fields = line.split('\t').collect::<Vec<_>>();
                        fields[7] = "0";
                        fields[8] = "0";
                        next.push_str(&fields.join("\t"));
                        next.push('\n');
                        continue;
                    }
                }
            }
        }
        next.push_str(line);
        next.push('\n');
    }
    Ok((rows, held, next))
}
pub(super) fn finish(socket: &str, frame: &str) -> i32 {
    let release = || -> io::Result<i32> {
        let (timeout, requested) = frame_rows(frame)?;
        let path = state(socket)?;
        let _guard = journal_lock(&path)?;
        let raw = read(&path)?;
        let (rows, held, next) = release_plan(&raw, &requested)?;
        let rc = restore_rows(timeout, &rows, &held);
        if rc != 0 {
            return Ok(rc);
        }
        // Primary rows are the durable retry handle for Android wake-block
        // cleanup. Only Binder's subsequent DEL may retire them.
        if rows[0].primary() {
            if next != raw {
                publish(&path, &next)?
            }
        } else {
            let rest = next
                .lines()
                .filter(|l| !Row::parse(l).is_some_and(|r| r.token == rows[0].token))
                .fold(String::new(), |mut s, l| {
                    s.push_str(l);
                    s.push('\n');
                    s
                });
            publish(&path, &rest)?;
        }
        super::cgfreezer_println(format_args!(
            "CGFREEZER_SESSION_COMMIT token={} retired={}",
            rows[0].token,
            !rows[0].primary()
        ));
        Ok(0)
    };
    release().unwrap_or(74)
}
#[cfg(test)]
#[test]
fn overlapping_release_carries_original_until_last_birth() {
    let a = "1\t0\torg.test\t234\t10001\t1\tmanual\t0\t0\t/leaf\torg.test\t847\n";
    let b = "2\t0\torg.test\t234\t10001\t2\tmanual\t1\t1\t/leaf\torg.test\t847\n";
    let raw = format!("{a}{b}");
    let request = [Row::parse(a.trim_end()).unwrap()];
    let (_, held, next) = release_plan(&raw, &request).unwrap();
    assert!(held[0]);
    let remaining = next.strip_prefix(a).unwrap();
    let (r, held, _) = release_plan(remaining, &[Row::parse(b.trim_end()).unwrap()]).unwrap();
    assert!(!held[0]);
    assert_eq!(r[0].original, "0");
    assert!(
        !release_plan(
            &raw.replace(
                "2\tmanual\t1\t1\t/leaf\torg.test\t847",
                "2\tmanual\t1\t1\t/leaf\torg.test\t848"
            ),
            &request
        )
        .unwrap()
        .1[0]
    );
    assert!(release_plan(b, &request).is_err());
}
