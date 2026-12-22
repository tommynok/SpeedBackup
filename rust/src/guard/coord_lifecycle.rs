//! Guard release owns only the requesting run's token maps. Android observer
//! operations stay in Dex. Never prune a token on an uncertain reply.
use super::*;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Weak,
};
const MAPS: [&str; 3] = [
    ".speedbackup_process_observer_tokens",
    ".speedbackup_cgroup_freezer_tokens",
    ".speedbackup_uid_netblock_tokens",
];
const KINDS: [&str; 3] = ["observer", "cgroup", "net"];
const BATCH: &str = ".speedbackup_process_observer_batch_tokens";
const PACKAGES: &str = ".speedbackup_process_observer_batch_pkgs";
const LIMIT: u64 = 8 * 1024 * 1024;

fn private_dir(d: &Path) -> io::Result<()> {
    let m = d.symlink_metadata()?;
    require(
        m.is_dir()
            && m.uid() == 0
            && m.mode() & 0o077 == 0
            && speedbackup_native_rs::host_identity(d)?,
    )
}

fn validate_dir(d: &Path) -> io::Result<()> {
    let root = run_dir();
    require(
        root.is_absolute()
            && d.is_absolute()
            && root
                .file_name()
                .is_some_and(|s| s.as_encoded_bytes().starts_with(b".run_")),
    )?;
    let parent = root.parent().ok_or_else(invalid)?;
    require(
        parent == Path::new(speedbackup_native_rs::host_path!("/.r/t"))
            || parent == Path::new(speedbackup_native_rs::host_path!("/.speedbackup_tmp"))
            || parent == Path::new("/data/local/tmp"),
    )?;
    private_dir(&root)?;
    if d == root {
        return Ok(());
    }
    let pool = d.parent().ok_or_else(invalid)?;
    let index = d.file_name().and_then(|n| n.to_str()).ok_or_else(invalid)?;
    require(
        pool.parent() == Some(&root)
            && matches!(
                pool.file_name().and_then(|x| x.to_str()),
                Some("local-backup" | "local-restore")
            )
            && (1..=9).contains(&index.len())
            && !index.starts_with('0')
            && index.bytes().all(|v| v.is_ascii_digit()),
    )?;
    private_dir(pool)?;
    private_dir(d)
}

fn gate(d: &Path) -> io::Result<Arc<Mutex<()>>> {
    type Gates = Mutex<BTreeMap<PathBuf, Weak<Mutex<()>>>>;
    static GATES: OnceLock<Gates> = OnceLock::new();
    let mut gates = GATES
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| invalid())?;
    gates.retain(|_, v| v.strong_count() > 0);
    if let Some(g) = gates.get(d).and_then(Weak::upgrade) {
        return Ok(g);
    }
    let g = Arc::new(Mutex::new(()));
    gates.insert(d.to_path_buf(), Arc::downgrade(&g));
    Ok(g)
}

fn read(path: &Path) -> io::Result<Option<String>> {
    let file = match fs::OpenOptions::new()
        .read(true)
        .custom_flags(speedbackup_native_rs::O_NOFOLLOW_NATIVE | speedbackup_native_rs::O_NONBLOCK)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let m = file.metadata()?;
    require(
        m.is_file() && m.uid() == 0 && m.nlink() == 1 && m.mode() & 0o022 == 0 && m.len() <= LIMIT,
    )?;
    let mut raw = String::new();
    file.take(LIMIT + 1).read_to_string(&mut raw)?;
    require(raw.len() as u64 == m.len() && !raw.contains('\0'))?;
    Ok(Some(raw))
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
fn temp(dir: &Path, raw: &str) -> io::Result<Temporary> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    for _ in 0..16 {
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!(".guard_batch_{}_{id}", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .mode(0o600)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                let t = Temporary(path);
                f.write_all(raw.as_bytes())?;
                f.flush()?;
                return Ok(t);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(invalid())
}
fn replace(path: &Path, raw: &str) -> io::Result<()> {
    let t = temp(path.parent().ok_or_else(invalid)?, raw)?;
    fs::rename(&t.0, path)
}

fn data(row: &str) -> bool {
    !row.is_empty() && !row.starts_with('#')
}
fn pair(row: &str) -> io::Result<(i32, &str)> {
    let mut f = row.split('\t');
    let id = int::<i32>(f.next().ok_or_else(invalid)?)?;
    let pkg = f.next().ok_or_else(invalid)?;
    require(id > 0 && valid_pkg(pkg))?;
    Ok((id, pkg))
}
fn selected(raw: &str, pkg: &str) -> io::Result<Vec<(i32, String)>> {
    let mut seen = BTreeMap::new();
    let mut v = Vec::new();
    for row in raw.lines().filter(|r| data(r)) {
        let (id, name) = pair(row)?;
        if let Some(prev) = seen.insert(id, name) {
            require(prev == name)?;
        } else if pkg == "-" || pkg == name {
            v.push((id, name.to_string()));
        }
    }
    Ok(v)
}

fn prune(path: &Path, ids: &BTreeSet<i32>) -> io::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    let Some(raw) = read(path)? else {
        return Ok(());
    };
    let mut keep = String::new();
    for row in raw.lines() {
        if !data(row) || !ids.contains(&pair(row)?.0) {
            let _ = writeln!(keep, "{row}");
        }
    }
    if keep != raw {
        replace(path, &keep)?;
    }
    Ok(())
}

struct Request<'a> {
    user: i32,
    pkg: &'a str,
    mode: &'a str,
    ids: [i32; 3],
    paused: &'a str,
    timeout: i32,
    corrective: i32,
    wchan: i32,
    thaw: i32,
    verify: i32,
    batch: bool,
    packages: bool,
    marker: Option<PathBuf>,
}

impl<'a> Request<'a> {
    fn parse(d: &Path, properties: &'a str) -> io::Result<Self> {
        require(
            !properties.is_empty()
                && properties.len() <= 65536
                && !properties.contains(['\0', '\r', '\\']),
        )?;
        let mut fields = BTreeMap::new();
        for line in properties.lines() {
            let (name, value) = line.split_once('=').ok_or_else(invalid)?;
            require(fields.insert(name, value).is_none())?;
        }
        let get = |field: &str| fields.get(field).copied().ok_or_else(invalid);
        let n = |field: &str, max: i32| -> io::Result<i32> {
            let raw = get(field)?;
            let value = int::<i32>(raw)?;
            require((0..=max).contains(&value) && raw.bytes().all(|v| v.is_ascii_digit()))?;
            Ok(value)
        };
        let optional = |field: &str, leaf: &str| -> io::Result<bool> {
            let raw = get(field)?;
            if raw == "-" {
                return Ok(false);
            }
            require(raw == format!("{}/{leaf}", d.to_str().ok_or_else(invalid)?))?;
            Ok(true)
        };
        let mode = get("mode")?;
        let pkg = get("package")?;
        require(
            matches!(mode, "app" | "all" | "observer" | "cgroup" | "net")
                && if mode == "all" {
                    pkg == "-"
                } else {
                    valid_pkg(pkg)
                },
        )?;
        let paused = get("paused")?;
        if paused != "-" {
            for part in paused.split(',') {
                let pid = int::<i32>(part)?;
                require(pid > 1 && pid.to_string() == part)?;
            }
        }
        let mut ids = [0; 3];
        for (i, kind) in KINDS.iter().enumerate() {
            let id = n(kind, i32::MAX)?;
            if mode == "app" || mode == *kind {
                ids[i] = id;
            }
        }
        let name = format!(".app_local_read_released_{}", pkg.replace('.', "_"));
        let marker = optional("marker", &name)?.then(|| d.join(name));
        Ok(Self {
            user: n("user", i32::MAX)?,
            pkg,
            mode,
            paused,
            ids,
            timeout: n("timeout", 60000)?,
            corrective: n("corrective", 2)?,
            wchan: n("wchan", 1)?,
            thaw: n("thawTimeout", 60000)?,
            verify: n("verify", 1)?,
            batch: optional("batch", BATCH)?,
            packages: optional("batchPackages", PACKAGES)?,
            marker,
        })
    }
    fn issue(&self, target: &str, ids: [i32; 3], out: &mut String) -> io::Result<bool> {
        let r = actions::release(&[
            "backupGuardRelease".into(),
            self.user.to_string(),
            target.into(),
            ids[0].to_string(),
            ids[1].to_string(),
            ids[2].to_string(),
            self.timeout.to_string(),
            self.corrective.to_string(),
            if self.mode == "all" {
                "-".into()
            } else {
                self.paused.into()
            },
            self.wchan.to_string(),
            self.thaw.to_string(),
            self.verify.to_string(),
        ])?;
        out.push_str(&r);
        Ok(actions::restored(&r, "backup-guard-release", -1))
    }
}

fn confirmed_batch(raw: &str, user: i32, requested: usize) -> io::Result<bool> {
    let mut rows = raw
        .lines()
        .filter(|l| l.starts_with("SBRESULT\t1\tobserver-batch-stop\t"));
    let f: Vec<_> = rows.next().ok_or_else(invalid)?.split('\t').collect();
    require(rows.next().is_none() && f.len() == 15)?;
    if f[3] == "failed" && f[4] == "1" && f[11] == "false" && f[12] == "false" {
        return Ok(false);
    }
    require(
        f[3] == "ok"
            && f[4] == "0"
            && f[5] == "-"
            && int::<usize>(f[6])? == requested
            && int::<usize>(f[7])?.checked_add(int::<usize>(f[8])?) == Some(requested)
            && f[9] == "0"
            && f[10] == "0"
            && f[11] == "true"
            && f[12] == "true"
            && int::<i32>(f[13])? == user
            && f[14] == "-",
    )?;
    Ok(true)
}

fn release_batch(d: &Path, r: &Request<'_>, out: &mut String) -> io::Result<(BTreeSet<i32>, bool)> {
    let mut ids = BTreeSet::new();
    if !r.batch || !matches!(r.mode, "app" | "all" | "observer") {
        return Ok((ids, true));
    }
    let path = d.join(BATCH);
    let raw = read(&path)?.unwrap_or_default();
    let mut subset = String::new();
    for row in raw.lines().filter(|r| data(r)) {
        let (id, pkg) = pair(row)?;
        if r.pkg == "-" || pkg == r.pkg {
            require(ids.insert(id))?;
            let _ = writeln!(subset, "{row}");
        }
    }
    if ids.is_empty() {
        return Ok((ids, true));
    }
    let temp = temp(d, &subset)?;
    let response = dex(
        "batchStop",
        &[temp.0.to_str().ok_or_else(invalid)?, &r.user.to_string()],
    )?;
    out.push_str(&response);
    if !response.ends_with('\n') {
        out.push('\n');
    }
    if !confirmed_batch(&response, r.user, ids.len())? {
        // These IDs were attempted. Do not issue a second individual stop.
        return Ok((ids, false));
    }
    prune(&path, &ids)?;
    prune(&d.join(MAPS[0]), &ids)?;
    if r.packages {
        let raw = read(&path)?.unwrap_or_default();
        let left: BTreeSet<_> = raw.lines().filter_map(|s| s.split('\t').nth(1)).collect();
        let package_path = d.join(PACKAGES);
        if let Some(names) = read(&package_path)? {
            let mut keep = String::new();
            for row in names.lines() {
                if row.split('\t').next().is_some_and(|pkg| left.contains(pkg)) {
                    let _ = writeln!(keep, "{row}");
                }
            }
            if keep != names {
                replace(&package_path, &keep)?;
            }
        }
    }
    Ok((ids, true))
}

fn execute(d: &Path, r: &Request<'_>, out: &mut String) -> io::Result<bool> {
    let mut groups: [Vec<(i32, String)>; 3] = Default::default();
    // Validate all selected rows, owners and optional targets before mutation.
    for (i, name) in MAPS.iter().enumerate() {
        if r.mode == "all" || r.ids[i] > 0 || (i == 0 && r.batch) {
            let raw = read(&d.join(name))?.unwrap_or_default();
            let rows = selected(&raw, "-")?;
            if r.mode == "all" {
                groups[i] = rows;
            } else if r.ids[i] > 0 {
                require(!rows.iter().any(|(id, pkg)| *id == r.ids[i] && pkg != r.pkg))?;
            }
        }
    }
    if r.packages {
        read(&d.join(PACKAGES))?;
    }
    if let Some(p) = &r.marker {
        read(p)?;
    }
    let (attempted, mut ok) = release_batch(d, r, out)?;
    if r.mode == "all" {
        // Observers first, then frozen processes, then network restrictions.
        for (i, rows) in groups.iter().enumerate() {
            for (id, pkg) in rows {
                if i == 0 && attempted.contains(id) {
                    continue;
                }
                let mut ids = [0; 3];
                ids[i] = *id;
                if r.issue(pkg, ids, out)? {
                    prune(&d.join(MAPS[i]), &BTreeSet::from([*id]))?;
                } else {
                    ok = false;
                }
            }
        }
    } else {
        let mut ids = r.ids;
        if attempted.contains(&ids[0]) {
            ids[0] = 0;
        }
        if r.issue(r.pkg, ids, out)? {
            for (id, name) in ids.into_iter().zip(MAPS) {
                if id > 0 {
                    prune(&d.join(name), &BTreeSet::from([id]))?;
                }
            }
        } else {
            ok = false;
        }
    }
    if ok {
        if let Some(marker) = &r.marker {
            replace(marker, &format!("package={}\nreleased=1\n", r.pkg))?;
        }
    }
    Ok(ok)
}

pub(super) fn run(dir: &str, properties: &str) -> Out {
    let d = Path::new(dir);
    validate_dir(d)?;
    let req = Request::parse(d, properties)?;
    let g = gate(d)?;
    let _guard = g.lock().map_err(|_| invalid())?;
    let mut out = String::new();
    let ok = execute(d, &req, &mut out)?;
    // IO/protocol errors return Err. Never turn an uncertain reply into a
    // typed negative acknowledgement that authorizes recovery replay.
    out.push_str(&result(
        "guard-lifecycle",
        ok,
        -1,
        [-1; 5],
        Some((ok, ok)),
        Some((req.user, req.pkg)),
    ));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_injected_or_unbound_properties() {
        let d = Path::new("/run");
        let p="user=0\npackage=org.test\nmode=app\nobserver=1\ncgroup=0\nnet=2\npaused=-\nbatch=-\nbatchPackages=-\ntimeout=1000\nthawTimeout=700\nwchan=1\nverify=0\ncorrective=1\nmarker=/run/.app_local_read_released_org_test\n";
        assert_eq!(Request::parse(d, p).unwrap().ids, [1, 0, 2]);
        for bad in [
            p.replace("user=0", "user=0\nuser=1"),
            p.replace("/run/", "/other/"),
            p.replace("paused=-", "paused=5,1"),
            p.replace("mode=app", "mode=all"),
            p.replace("wchan=1", "wchan=2"),
            p.replace("batch=-", "batch=/run/other"),
        ] {
            assert!(Request::parse(d, &bad).is_err());
        }
    }
    #[test]
    fn batch_stop_requires_exact_totals_and_user() {
        let ack = "SBRESULT\t1\tobserver-batch-stop\tok\t0\t-\t3\t2\t1\t0\t0\ttrue\ttrue\t10\t-\n";
        assert!(confirmed_batch(ack, 10, 3).unwrap());
        assert!(confirmed_batch(ack, 0, 3).is_err());
        assert!(confirmed_batch(ack, 10, 1).is_err());
        assert!(confirmed_batch(&format!("{ack}{ack}"), 10, 3).is_err());
        assert!(confirmed_batch(&ack.replace("2\t1", "1\t1"), 10, 3).is_err());
    }
    #[test]
    fn token_order_and_owner() {
        let raw = "#header\n42\torg.test\tx\n1\torg.other\ty\n42\torg.test\tz\n";
        assert_eq!(
            selected(raw, "-").unwrap(),
            vec![(42, "org.test".into()), (1, "org.other".into())]
        );
        assert!(selected(&format!("{raw}42\torg.other\n"), "-").is_err());
        assert!(selected("broken\n", "-").is_err());
    }
}
