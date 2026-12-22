//! A new /proc enumeration for each decision. No session-global PID cache.
use super::*;
use std::ffi::CStr;
use std::sync::atomic::AtomicUsize;

#[derive(Copy, Clone)]
pub(super) struct Task {
    pub pid: i32,
    name: [u8; 11],
    len: usize,
}

fn parse(name: &[u8]) -> Option<Task> {
    if name.is_empty() || name.len() > 10 || name[0] == b'0' {
        return None;
    }
    let mut pid = 0i32;
    for &c in name {
        if !c.is_ascii_digit() {
            return None;
        }
        pid = pid.checked_mul(10)?.checked_add((c - b'0') as i32)?;
    }
    let mut task = Task {
        pid,
        name: [0; 11],
        len: name.len(),
    };
    task.name[..name.len()].copy_from_slice(name);
    Some(task)
}

pub(super) struct Scan {
    root: File,
    pub tasks: Vec<Task>,
}

struct Directory(*mut libc::DIR);
impl Drop for Directory {
    fn drop(&mut self) {
        unsafe {
            libc::closedir(self.0);
        }
    }
}

impl Scan {
    pub fn new() -> io::Result<Self> {
        let raw = unsafe { libc::opendir(c"/proc".as_ptr()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let dir = Directory(raw);
        // Keep a CLOEXEC duplicate for relative reads after closedir.
        let fd = unsafe { libc::fcntl(libc::dirfd(dir.0), libc::F_DUPFD_CLOEXEC, 3) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let root = unsafe { File::from_raw_fd(fd) };
        let mut tasks = Vec::with_capacity(1024);
        loop {
            #[cfg(target_os = "android")]
            let errno = unsafe { libc::__errno() };
            #[cfg(not(target_os = "android"))]
            let errno = unsafe { libc::__errno_location() };
            unsafe { *errno = 0 };
            let ent = unsafe { libc::readdir(dir.0) };
            if ent.is_null() {
                let e = unsafe { *errno };
                if e != 0 {
                    return Err(io::Error::from_raw_os_error(e));
                }
                break;
            }
            // readdir owns the NUL-terminated entry until the next call.
            let name = unsafe { CStr::from_ptr(std::ptr::addr_of!((*ent).d_name).cast()) };
            if let Some(t) = parse(name.to_bytes()) {
                tasks.push(t)
            }
        }
        Ok(Self { root, tasks })
    }

    // Work stealing avoids a single slow chunk setting the scan latency.
    // No changes to cgroups or process state before all readers have joined.
    pub fn inspect<T: Send>(
        &self,
        visit: impl Fn(Task) -> io::Result<Option<T>> + Sync,
    ) -> io::Result<Vec<T>> {
        let cursor = AtomicUsize::new(0);
        let run = || -> io::Result<Vec<_>> {
            let mut rows = Vec::new();
            loop {
                let b = cursor.fetch_add(16, Ordering::Relaxed);
                if b >= self.tasks.len() {
                    break;
                }
                for i in b..(b + 16).min(self.tasks.len()) {
                    if let Some(row) = visit(self.tasks[i])? {
                        rows.push((i, row));
                    }
                }
            }
            Ok(rows)
        };
        let width = if self.tasks.len() < 128 { 1 } else { 8 };
        let mut rows = std::thread::scope(|s| -> io::Result<Vec<_>> {
            let mut workers = Vec::new();
            for _ in 1..width {
                if let Ok(w) = std::thread::Builder::new().spawn_scoped(s, &run) {
                    workers.push(w)
                }
            }
            let mut rows = run();
            for w in workers {
                let more = w
                    .join()
                    .map_err(|_| io::Error::from(io::ErrorKind::Other))
                    .and_then(|x| x);
                match (&mut rows, more) {
                    (Ok(v), Ok(m)) => v.extend(m),
                    (_, Err(e)) => rows = Err(e),
                    _ => {}
                }
            }
            rows
        })?;
        rows.sort_unstable_by_key(|x| x.0);
        Ok(rows.into_iter().map(|(_, v)| v).collect())
    }

    pub fn identity(&self, t: Task) -> io::Result<Option<(u32, [u32; 4])>> {
        let Some(owner) = self.owner(t)? else {
            return Ok(None);
        };
        Ok(self.creds(t)?.map(|ids| (owner, ids)))
    }
    pub fn real(&self, t: Task) -> io::Result<Option<i32>> {
        let Some((owner, ids)) = self.identity(t)? else {
            return Ok(None);
        };
        // A proc inode tracks effective, not real, ownership.
        if ids[1] != owner {
            return Err(bad());
        }
        Ok(Some(i32::try_from(ids[0]).map_err(|_| bad())?))
    }
    pub fn owner(&self, t: Task) -> io::Result<Option<u32>> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::uninit();
        // name is digits followed by NUL; no symlink traversal or heap paths.
        if unsafe {
            libc::fstatat(
                self.root.as_raw_fd(),
                t.name.as_ptr().cast(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        } != 0
        {
            return vanished(io::Error::last_os_error());
        }
        let st = unsafe { st.assume_init() };
        if st.st_mode & libc::S_IFMT != libc::S_IFDIR {
            return Err(bad());
        }
        Ok(Some(st.st_uid))
    }
    fn file(&self, t: Task, suffix: &[u8]) -> io::Result<Option<File>> {
        let mut path = [0u8; 24];
        path[..t.len].copy_from_slice(&t.name[..t.len]);
        path[t.len..t.len + suffix.len()].copy_from_slice(suffix);
        let fd = unsafe {
            libc::openat(
                self.root.as_raw_fd(),
                path.as_ptr().cast(),
                libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return vanished(io::Error::last_os_error());
        }
        Ok(Some(unsafe { File::from_raw_fd(fd) }))
    }

    pub fn creds(&self, t: Task) -> io::Result<Option<[u32; 4]>> {
        let Some(mut f) = self.file(t, b"/status")? else {
            return Ok(None);
        };
        let mut buf = [0u8; 4096];
        let mut n = 0;
        loop {
            let end = (n + 512).min(buf.len());
            if n == end {
                return Err(bad());
            }
            match f.read(&mut buf[n..end]) {
                Ok(0) => return Err(bad()),
                Ok(m) => n += m,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.raw_os_error() == Some(libc::ESRCH) && self.owner(t)?.is_none() => {
                    return Ok(None)
                }
                Err(e) => return vanished(e),
            }
            if let Some(uid) = uids(&buf[..n])? {
                return Ok(Some(uid));
            }
        }
    }

    // All legacy name matches start with pkg. Only materialise matching names.
    pub fn name(&self, t: Task, pkg: &str) -> io::Result<Option<String>> {
        let Some(f) = self.file(t, b"/cmdline")? else {
            return Ok(None);
        };
        let mut buf = [0; 512];
        let Some(raw) = read_proc_bounded(f, &mut buf) else {
            return Ok(None);
        };
        if !raw.starts_with(pkg.as_bytes()) {
            return Ok(None);
        }
        let end = raw.iter().position(|&c| c == 0).unwrap_or(raw.len());
        Ok(Some(String::from_utf8_lossy(&raw[..end]).into_owned()))
    }
}

pub fn stable(owner: u32, ids: [u32; 4]) -> io::Result<()> {
    if ids == [owner; 4] {
        Ok(())
    } else {
        Err(bad())
    }
}
fn bad() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
fn vanished<T>(e: io::Error) -> io::Result<Option<T>> {
    if e.raw_os_error() == Some(libc::ENOENT) {
        Ok(None)
    } else {
        Err(e)
    }
}
fn uids(raw: &[u8]) -> io::Result<Option<[u32; 4]>> {
    let Some(line) = raw
        .split_inclusive(|&c| c == b'\n')
        .find_map(|l| l.strip_prefix(b"Uid:").and_then(|l| l.strip_suffix(b"\n")))
    else {
        return Ok(None);
    };
    let mut fields = std::str::from_utf8(line)
        .map_err(|_| bad())?
        .split_ascii_whitespace();
    let mut ids = [0; 4];
    for uid in &mut ids {
        *uid = fields.next().ok_or_else(bad)?.parse().map_err(|_| bad())?;
    }
    if fields.next().is_some() {
        return Err(bad());
    }
    Ok(Some(ids))
}

// /proc/<pid> reports effective ownership, not necessarily the real UID.
// A negative hint never certifies absence (setuid, SDK sandbox, same-name UID).
pub fn candidate(owner: u32, target: u32, package: bool) -> bool {
    owner == target
        || (package
            && owner / 100000 == target / 100000
            && (owner % 100000 >= 90000 || owner.checked_sub(10000) == Some(target)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inode_hints_and_uid_boundaries() {
        for uid in [110001, 120001, 190000, 199999] {
            assert!(candidate(uid, 110001, true))
        }
        for uid in [0, 1000, 110002, 189999, 90000, 99999, 290000] {
            assert!(!candidate(uid, 110001, true))
        }
        assert!(!candidate(190000, 110001, false));
        assert!(candidate(110001, 110001, false));
        assert!(parse(b"2147483648").is_none() && parse(b"4/5").is_none());
        assert_eq!(
            uids(b"Uid:\t10100 0 0 0\n").unwrap(),
            Some([10100, 0, 0, 0])
        );
        assert!(uids(b"Uid: 1 2 3\n").is_err());
        assert_eq!(uids(b"Uid: 1 2 3 4").unwrap(), None);
    }
    #[test]
    fn setuid_and_sdk_are_not_discarded_as_unrelated() {
        let ids = uids(b"Uid: 10123 1000 1000 1000\n").unwrap().unwrap();
        assert!(!candidate(1000, 10123, true));
        assert!(ids.contains(&10123));
        assert!(stable(1000, ids).is_err());
        assert!(stable(10123, [10123; 4]).is_ok());
        assert!(stable(10123, [10123, 10123, 10123, 0]).is_err());
        assert!(candidate(20123, 10123, true));
    }
    #[test]
    fn only_enoent_is_vanished() {
        assert!(vanished::<()>(io::Error::from_raw_os_error(libc::ENOENT))
            .unwrap()
            .is_none());
        for code in [libc::EPERM, libc::EACCES, libc::EIO] {
            assert!(vanished::<()>(io::Error::from_raw_os_error(code)).is_err());
        }
    }
    #[test]
    fn proc_scan_matches_self() -> io::Result<()> {
        let scan = Scan::new()?;
        let t = scan
            .tasks
            .iter()
            .find(|t| t.pid == std::process::id() as i32)
            .unwrap();
        assert_eq!(scan.owner(*t)?, Some(unsafe { libc::geteuid() }));
        assert_eq!(scan.creds(*t)?.unwrap()[0], unsafe { libc::getuid() });
        Ok(())
    }
}
