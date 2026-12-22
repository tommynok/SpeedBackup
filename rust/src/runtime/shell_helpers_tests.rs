//! Regression fixtures for controller parsers and legacy data formats.
use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn restore_facts_extract_list(src: &Path, out: &Path) -> io::Result<usize> {
    let mut pkgs: BTreeSet<String> = BTreeSet::new();
    if src == Path::new("-") {
        let stdin = io::stdin();
        for raw in stdin.lock().lines() {
            let line = raw?;
            if let Some(pkg) = extract_restore_pkg_from_line(&line) {
                pkgs.insert(pkg.to_owned());
            }
        }
    } else {
        let f = File::open(src)?;
        for raw in BufReader::new(f).lines() {
            let line = raw?;
            if let Some(pkg) = extract_restore_pkg_from_line(&line) {
                pkgs.insert(pkg.to_owned());
            }
        }
    }
    let f = File::create(out)?;
    let mut w = BufWriter::new(f);
    for pkg in &pkgs {
        w.write_all(pkg.as_bytes())?;
        w.write_all(b"\n")?;
    }
    w.flush()?;
    Ok(pkgs.len())
}

fn restore_facts_counts(file: &Path) -> io::Result<(usize, usize, usize)> {
    let f = File::open(file)?;
    let mut ok = 0usize;
    let mut missing = 0usize;
    let mut total = 0usize;
    for raw in BufReader::new(f).lines() {
        let line = raw?;
        let mut it = line.split('\t');
        let c1 = it.next().unwrap_or("");
        let _c2 = it.next();
        let c3 = it.next().unwrap_or("");
        if c1 == "OK" && c3 == "true" {
            ok += 1;
        }
        if c1 != "#schema" && c1 != "#fields" {
            total += 1;
            if c1 != "OK" {
                missing += 1;
            }
        }
    }
    Ok((ok, missing, total))
}

fn tsv_col_has(file: &Path, col_1based: usize, needle: &str) -> io::Result<bool> {
    if col_1based == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "col must be >= 1",
        ));
    }
    let f = File::open(file)?;
    for raw in BufReader::new(f).lines() {
        let line = raw?;
        if line.split('\t').nth(col_1based - 1) == Some(needle) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn smb_entries_filter(mode: &str, file: &Path) -> io::Result<Vec<String>> {
    if mode != "dirs" && mode != "top" {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "unknown smb_entries_filter mode",
        ));
    }
    let mut out = Vec::new();
    let mut handle = |line: &str| {
        let mut it = line.split('\t');
        let flags = it.next().unwrap_or("");
        let _size = it.next();
        let name = it.next().unwrap_or("");
        if name.is_empty() {
            return;
        }
        match mode {
            "dirs" => {
                if flags.contains('D') && name != "." && name != ".." {
                    out.push(name.to_owned());
                }
            }
            "top" => {
                if name.contains('/') {
                    return;
                }
                if flags.contains('D') {
                    out.push(format!("D {name}"));
                } else {
                    out.push(format!("N {name}"));
                }
            }
            _ => {}
        }
    };
    if file == Path::new("-") {
        let stdin = io::stdin();
        for raw in stdin.lock().lines() {
            let line = raw?;
            handle(&line);
        }
    } else {
        let f = File::open(file)?;
        for raw in BufReader::new(f).lines() {
            let line = raw?;
            handle(&line);
        }
    }
    Ok(out)
}

fn tsv_col_filter_out(src: &Path, col_1based: usize, exclude: &str, dst: &Path) -> io::Result<()> {
    if col_1based == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "col must be >= 1",
        ));
    }
    let kept: Vec<String> = {
        let input = File::open(src)?;
        let mut lines = Vec::new();
        for raw in BufReader::new(input).lines() {
            let line = raw?;
            if line.split('\t').nth(col_1based - 1) != Some(exclude) {
                lines.push(line);
            }
        }
        lines
    };
    let output = File::create(dst)?;
    let mut w = BufWriter::new(output);
    for line in kept {
        w.write_all(line.as_bytes())?;
        w.write_all(b"\n")?;
    }
    w.flush()
}

fn count_valid_pkg_col(file: &Path, col_1based: usize, skip_header: bool) -> io::Result<usize> {
    if col_1based == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "col must be >= 1",
        ));
    }
    let f = File::open(file)?;
    let mut count = 0usize;
    for (idx, raw) in BufReader::new(f).lines().enumerate() {
        let line = raw?;
        if skip_header && idx == 0 {
            continue;
        }
        if let Some(col) = line.split('\t').nth(col_1based - 1) {
            if is_valid_pkg_name(col) {
                count += 1;
            }
        }
    }
    Ok(count)
}

fn restore_guard_collect_pkgs(
    cg_state: &Path,
    obs_state: &Path,
    net_state: &Path,
    out_path: &Path,
) -> io::Result<()> {
    let rows = restore_guard_rows(cg_state, obs_state, net_state)?;
    let mut w = BufWriter::new(File::create(out_path)?);
    for (pkg, label) in rows {
        w.write_all(pkg.as_bytes())?;
        w.write_all(b"\t")?;
        w.write_all(label.as_bytes())?;
        w.write_all(b"\n")?;
    }
    w.flush()
}

fn remote_rel_children(prefix: &str, file: &Path, depth1_only: bool) -> io::Result<Vec<String>> {
    let mut items: BTreeSet<String> = BTreeSet::new();
    let prefix_trimmed = prefix.trim_end_matches('/');
    let prefix_slash = if prefix_trimmed.is_empty() {
        String::new()
    } else {
        format!("{prefix_trimmed}/")
    };
    let mut handle = |line: &str| {
        let rel = if prefix_slash.is_empty() {
            line
        } else if let Some(rest) = line.strip_prefix(&prefix_slash) {
            rest
        } else {
            return;
        };
        if rel.is_empty() {
            return;
        }
        if depth1_only && rel.contains('/') {
            return;
        }
        items.insert(rel.to_owned());
    };
    if file == Path::new("-") {
        let stdin = io::stdin();
        for raw in stdin.lock().lines() {
            let line = raw?;
            handle(&line);
        }
    } else {
        let f = File::open(file)?;
        for raw in BufReader::new(f).lines() {
            let line = raw?;
            handle(&line);
        }
    }
    Ok(items.into_iter().collect())
}

fn appstate_mux_split(mux_path: &Path, states_out: &Path, errors_out: &Path) -> io::Result<String> {
    let raw = fs::read_to_string(mux_path)?;
    let mut states: Vec<&str> = Vec::new();
    let mut errors: Vec<&str> = Vec::new();
    let mut summary_count = 0usize;
    let mut bad = false;
    let mut workers = "";
    let mut elapsed = "";
    let mut policy = "";
    let mut order = "";

    for line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some((tag, rest)) = line.split_once('\t') {
            match tag {
                "STATE" => states.push(rest),
                "ERROR" => errors.push(rest),
                "SUMMARY" => {
                    let cols: Vec<&str> = rest.split('\t').collect();
                    if cols.len() < 4 {
                        bad = true;
                    } else {
                        summary_count += 1;
                        workers = cols[0];
                        elapsed = cols[1];
                        policy = cols[2];
                        order = cols[3];
                    }
                }
                _ => bad = true,
            }
        } else {
            bad = true;
        }
    }

    if bad || summary_count < 1 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid mux stream",
        ));
    }

    let mut s_out = BufWriter::new(File::create(states_out)?);
    for row in states {
        writeln!(s_out, "{row}")?;
    }
    s_out.flush()?;

    let mut e_out = BufWriter::new(File::create(errors_out)?);
    for row in errors {
        writeln!(e_out, "{row}")?;
    }
    e_out.flush()?;

    Ok(format!("{workers}\t{elapsed}\t{policy}\t{order}"))
}

fn telephony_restore_filter(
    list_path: &Path,
    selected_out: &Path,
    filtered_out: &Path,
) -> Result<(), i32> {
    let raw = fs::read_to_string(list_path).map_err(|_| 1)?;
    let (selected, filtered) = communication_rows(&raw)?;
    let mut sel_w = BufWriter::new(File::create(selected_out).map_err(|_| 1)?);
    for k in selected {
        writeln!(sel_w, "{k}").map_err(|_| 1)?;
    }
    sel_w.flush().map_err(|_| 1)?;

    let mut filt_w = BufWriter::new(File::create(filtered_out).map_err(|_| 1)?);
    filt_w.write_all(filtered.as_bytes()).map_err(|_| 1)?;
    filt_w.flush().map_err(|_| 1)?;

    Ok(())
}

fn unescape_mountinfo_path(s: &str) -> String {
    s.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
}

fn mountinfo_fs_type(mountinfo_path: &Path, target: &str) -> io::Result<Option<String>> {
    let raw = fs::read_to_string(mountinfo_path)?;
    let mut best_len = 0usize;
    let mut best: Option<String> = None;

    for line in raw.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        let Some(sep) = cols.iter().position(|&c| c == "-") else {
            continue;
        };
        if sep + 1 >= cols.len() || cols.len() < 5 {
            continue;
        }
        let mp = unescape_mountinfo_path(cols[4]);
        let fs_type = cols[sep + 1];
        let is_prefix = mp == "/"
            || target == mp
            || (target.starts_with(&mp) && target.as_bytes().get(mp.len()) == Some(&b'/'));
        if is_prefix && mp.len() >= best_len {
            best_len = mp.len();
            best = Some(fs_type.to_owned());
        }
    }
    Ok(best)
}

fn decimal_add_str(a: &str, b: &str) -> String {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    let mut i = ab.len();
    let mut j = bb.len();
    let mut carry = 0u8;
    let mut out = Vec::with_capacity(ab.len().max(bb.len()) + 1);
    while i > 0 || j > 0 || carry > 0 {
        let da = if i > 0 {
            i -= 1;
            ab[i] - b'0'
        } else {
            0
        };
        let db = if j > 0 {
            j -= 1;
            bb[j] - b'0'
        } else {
            0
        };
        let sum = da + db + carry;
        out.push(b'0' + (sum % 10));
        carry = sum / 10;
    }
    while out.len() > 1 && out.last() == Some(&b'0') {
        out.pop();
    }
    out.reverse();
    String::from_utf8(out).unwrap_or_else(|_| "0".to_owned())
}

fn decimal_sum_uint(input: &str) -> String {
    let mut sum = String::from("0");
    for line in input.lines() {
        if !line.is_empty() && line.bytes().all(|b| b.is_ascii_digit()) {
            sum = decimal_add_str(&sum, line);
        }
    }
    sum
}

fn ps_descendants(root: &str, ps_output: &str) -> Vec<String> {
    use std::collections::HashMap;
    let mut ppid_map: HashMap<&str, &str> = HashMap::new();
    for line in ps_output.lines() {
        let mut it = line.split_whitespace();
        if let (Some(pid), Some(ppid)) = (it.next(), it.next()) {
            ppid_map.insert(pid, ppid);
        }
    }
    let mut marked: HashSet<&str> = HashSet::new();
    marked.insert(root);
    let mut changed = true;
    while changed {
        changed = false;
        for (&p, &pp) in &ppid_map {
            if !marked.contains(p) && marked.contains(pp) {
                marked.insert(p);
                changed = true;
            }
        }
    }
    let mut out: Vec<String> = marked
        .into_iter()
        .filter(|&p| p != root)
        .map(str::to_owned)
        .collect();
    out.sort();
    out
}

fn tmp_dir(prefix: &str) -> std::path::PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}", std::process::id()));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

#[test]
fn webdav_fail_summary_binds_latest_begin_for_exact_rel() {
    let dir = tmp_dir("sb_webdav_fail");
    let log = dir.join("webdav_daemon_info.log");
    fs::write(
        &log,
        concat!(
            "WEBDAV_STREAM_BEGIN tag=t1 rel=Backup/a/user.tar.zst target=http://x\n",
            "WEBDAV_STREAM_FAIL tag=t1 kind=io tcpFirst=rx_rst sentBytes=100 elapsedMs=50 http=500 error=old\n",
            "WEBDAV_STREAM_BEGIN tag=t2 rel=Backup/a/user.tar.zst target=http://x\n",
            "WEBDAV_STREAM_FAIL tag=t2 kind=timeout tcpFirst=tx_rst sentBytes=4096 elapsedMs=1200 http=503 error=reset\n",
            "WEBDAV_STREAM_BEGIN tag=t3 rel=Backup/other/user.tar.zst target=http://x\n",
            "WEBDAV_STREAM_FAIL tag=t3 kind=other tcpFirst=rx_fin sentBytes=1\n",
        ),
    )
    .expect("write log");
    let got = webdav_last_fail_summary(&log, "Backup/a/user.tar.zst")
        .expect("ok")
        .expect("some");
    assert_eq!(
        got,
        "kind=timeout tcpFirst=tx_rst sentBytes=4096 elapsedMs=1200 http=503 error=reset"
    );
    assert!(webdav_last_fail_summary(&log, "Backup/missing")
        .expect("ok")
        .is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn appstate_prescan_prep_dedupes_and_checks_cache() {
    let dir = tmp_dir("sb_appstate_prep");
    let pkgs_out = dir.join("pkgs.lst");
    let cache = dir.join("pkg_appstate");
    fs::write(&cache, "com.a\t{}\ncom.b\t{}\n").expect("write cache");
    let res = appstate_prescan_prep(
        &pkgs_out,
        &cache,
        &["com.b".into(), "com.a".into(), "com.b".into()],
    )
    .expect("ok");
    assert_eq!(res, "total=2 bodyBytes=12 cacheHit=1 firstMissing=-");
    assert_eq!(
        fs::read_to_string(&pkgs_out).expect("read"),
        "com.a\ncom.b\n"
    );

    let miss =
        appstate_prescan_prep(&pkgs_out, &cache, &["com.a".into(), "com.c".into()]).expect("ok");
    assert_eq!(miss, "total=2 bodyBytes=12 cacheHit=0 firstMissing=com.c");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn file_has_exact_line_and_display_cache_valid_work() {
    let dir = tmp_dir("sb_exact_line");
    let f = dir.join("remote_files.txt");
    fs::write(&f, "AppA/apk.tar.zst\nAppB/user.tar.zst\n").expect("write");
    assert!(
        file_has_exact_line(&f, &["AppA/apk.tar".into(), "AppA/apk.tar.zst".into()]).expect("ok")
    );
    assert!(!file_has_exact_line(&f, &["AppA/apk.ta".into()]).expect("ok"));

    let plan = dir.join("plan.tsv");
    fs::write(
        &plan,
        "DIR\tAppA\tcom.a\tuser\t123\nAPK\tAppA\tcom.a\tapk\t456\n",
    )
    .expect("write");
    assert!(display_cache_valid(&plan).expect("ok"));
    fs::write(
        &plan,
        "DIR\tAppA\tcom.a\tuser\t123\nDIR\tAppA\tcom.a2\tuser\t789\n",
    )
    .expect("write");
    assert!(!display_cache_valid(&plan).expect("ok"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tcp_counters_and_delta_work() {
    let dir = tmp_dir("sb_tcp");
    let snmp = dir.join("snmp");
    let netstat = dir.join("netstat");
    fs::write(&snmp, "Tcp: RtoAlgorithm RetransSegs\nTcp: 1 42\n").expect("write");
    fs::write(&netstat, "TcpExt: TCPTimeouts TCPOFOQueue\nTcpExt: 7 3\n").expect("write");
    let before = tcp_counters(&snmp, &netstat).expect("ok").join("\n");
    assert_eq!(before, "RetransSegs 42\nTCPOFOQueue 3\nTCPTimeouts 7");
    let after = "RetransSegs 50\nTCPOFOQueue 3\nTCPTimeouts 9";
    assert_eq!(
        tcp_delta(&before, after),
        "RetransSegs=8 TCPOFOQueue=0 TCPTimeouts=2"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn restore_facts_extract_and_counts_work() {
    let dir = tmp_dir("sb_rfacts");
    let src = dir.join("appList.txt");
    let out = dir.join("pkgs.lst");
    fs::write(
        &src,
        "# comment\n!play AppOne com.one\n！AppTwo com.two\nAppOne com.one\nLabelOnly\n",
    )
    .expect("write");
    let n = restore_facts_extract_list(&src, &out).expect("ok");
    assert_eq!(n, 2);
    assert_eq!(
        fs::read_to_string(&out).expect("read"),
        "com.one\ncom.two\n"
    );

    let facts = dir.join("facts.tsv");
    fs::write(
        &facts,
        "#schema\tv1\n#fields\tstatus\tpkg\tinstalled\nOK\tcom.one\ttrue\nOK\tcom.two\tfalse\nMISS\tcom.three\tfalse\n",
    )
    .expect("write");
    assert_eq!(restore_facts_counts(&facts).expect("ok"), (1, 1, 3));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tsv_col_has_count_nonempty_and_smb_filter_work() {
    let dir = tmp_dir("sb_batch2");
    let tsv = dir.join("tokens.tsv");
    fs::write(
        &tsv,
        "1\t0\tpkg\trestore_app_scope\n\n   \n2\t0\tpkg2\tbackup\n",
    )
    .expect("write");
    assert!(tsv_col_has(&tsv, 4, "restore_app_scope").expect("ok"));
    assert!(!tsv_col_has(&tsv, 5, "restore_app_scope").expect("ok"));
    assert_eq!(count_nonempty(&tsv).expect("ok"), 2);

    let smb = dir.join("smb.tsv");
    fs::write(
        &smb,
        "D\t0\t.\nD\t0\t..\nD\t0\tAppA\nA\t123\tapp_details.json\nD\t0\tAppA/sub\n",
    )
    .expect("write");
    assert_eq!(
        smb_entries_filter("dirs", &smb).expect("ok"),
        vec!["AppA", "AppA/sub"]
    );
    assert_eq!(
        smb_entries_filter("top", &smb).expect("ok"),
        vec!["D .", "D ..", "D AppA", "N app_details.json"]
    );

    let filtered = dir.join("filtered.tsv");
    tsv_col_filter_out(&tsv, 3, "pkg", &filtered).expect("ok");
    let got = fs::read_to_string(&filtered).expect("read");
    assert!(!got.contains("\tpkg\t"));
    assert!(got.contains("\tpkg2\t"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn batch4_observer_and_applist_drop_work() {
    let dir = tmp_dir("sb_batch4");
    let raw = dir.join("raw.out");
    let state = dir.join("state.tsv");
    fs::write(
        &raw,
        "OTHER line|PROCESS_OBSERVER_BATCH_START_ITEM token=42 package=com.a label=AppA log=/tmp/a action=freeze actionReason=high_risk\n",
    )
    .expect("write");
    assert_eq!(
        observer_parse_batch_start(&raw, &state, "restore_action").expect("ok"),
        1
    );
    assert_eq!(
        fs::read_to_string(&state).expect("read"),
        "42\tcom.a\tAppA\tapp\trestore_app_scope\t/tmp/a\trestore_session\tfreeze\thigh_risk\n"
    );
    assert_eq!(count_noncomment(&state).expect("ok"), 1);
    assert_eq!(count_valid_pkg_col(&state, 2, false).expect("ok"), 1);

    let drop = dir.join("drop.lst");
    let list_in = dir.join("applist.txt");
    let list_out = dir.join("applist.out");
    fs::write(&drop, "com.drop\n").expect("write");
    fs::write(&list_in, "# hdr\nKeep com.keep\nDrop com.drop\n").expect("write");
    filter_applist_drop(&drop, &list_in, &list_out).expect("ok");
    assert_eq!(
        fs::read_to_string(&list_out).expect("read"),
        "# hdr\nKeep com.keep\n"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn batch6_guard_collect_compare_scope_and_rel_children_work() {
    let dir = tmp_dir("sb_batch6");
    let cg = dir.join("cg.tsv");
    let obs = dir.join("obs.tsv");
    let out = dir.join("out.tsv");
    fs::write(
        &cg,
        "1\tcom.a\tAppA\trestore_app_scope\n2\tcom.b\t\tbackup\n",
    )
    .expect("write");
    fs::write(&obs, "3\tcom.c\t\tapp\trestore_app_scope\n").expect("write");
    restore_guard_collect_pkgs(&cg, &obs, Path::new("-"), &out).expect("ok");
    assert_eq!(
        fs::read_to_string(&out).expect("read"),
        "com.a\tAppA\ncom.c\tcom.c\n"
    );

    let cmp = dir.join("cmp.tsv");
    fs::write(&cmp, "idx\tlabel\tpackage\n1\tAppA\tcom.a\n").expect("write");
    let (rc, _) = restore_compare_scope_ok(&cmp, "AppA com.a\n").expect("ok");
    assert_eq!(rc, 0);
    let (rc_bad, _) = restore_compare_scope_ok(&cmp, "AppB com.b\n").expect("ok");
    assert_eq!(rc_bad, 42);

    let rfiles = dir.join("rfiles.txt");
    fs::write(
        &rfiles,
        "Media/a.tar.zst\nMedia/sub/b.tar.zst\nMedia/a.tar.zst\n",
    )
    .expect("write");
    assert_eq!(
        remote_rel_children("Media", &rfiles, true).expect("ok"),
        vec!["a.tar.zst"]
    );

    let reordered = applist_home_last(
        "com.home.app",
        Path::new("-"),
        "com.ime.app",
        "Home com.home.app\nNormal com.norm.app\nIME com.ime.app\nNormal com.norm.app\n",
    )
    .expect("ok");
    assert_eq!(
        reordered,
        vec![
            "Normal com.norm.app",
            "IME com.ime.app",
            "Home com.home.app"
        ]
    );

    let cmp_f = dir.join("cmp_filter.tsv");
    let cmp_out = dir.join("cmp_filter_out.tsv");
    fs::write(
        &cmp_f,
        "idx\tlabel\tpackage\tlocalSystem\n1\tNormal\tcom.norm.app\tfalse\n2\tHome\tcom.home.app\tfalse\n3\tSys\tcom.sys.app\ttrue\n",
    )
    .expect("write");
    let (kept, skipped, total, sample) =
        restore_filter_compare_map(&cmp_f, &cmp_out, "com.home.app", "", false).expect("ok");
    assert_eq!((kept, skipped, total), (1, 2, 3));
    assert!(sample.contains("com.home.app:default_home_defer_scoped"));
    assert!(sample.contains("com.sys.app:system_flag_defer_scoped"));

    let dedup_out = dir.join("dedup.tsv");
    restore_compare_dedupe_pkgs(&cmp_f, &dedup_out).expect("ok");
    assert_eq!(
        fs::read_to_string(&dedup_out).expect("read"),
        "com.norm.app\tNormal\ncom.home.app\tHome\ncom.sys.app\tSys\n"
    );

    let facts = dir.join("facts.tsv");
    let inst = dir.join("installed");
    let uids = dir.join("uids");
    let vers = dir.join("vers");
    fs::write(
        &facts,
        "OK\tcom.b\ttrue\t10002\t20\nOK\tcom.a\ttrue\t10001\t10\nMISSING\tcom.c\tfalse\t\t\n",
    )
    .expect("write");
    restore_facts_build_maps(&facts, &inst, &uids, &vers).expect("ok");
    assert_eq!(fs::read_to_string(&inst).expect("read"), "com.a\ncom.b\n");
    assert_eq!(
        fs::read_to_string(&uids).expect("read"),
        "com.a\t10001\ncom.b\t10002\n"
    );
    assert_eq!(
        fs::read_to_string(&vers).expect("read"),
        "com.a\t10\ncom.b\t20\n"
    );

    let vout = dir.join("verify.out");
    let vbad = dir.join("verify.bad");
    fs::write(&vout, "MISSING\tAppA/data.tar.zst\nSUMMARY\ttotal=2\tverified=1\tmissing=1\tmismatch=0\tunverifiable=0\tstate=failed\n").expect("write");
    let vsum = webdav_verify_parse(&vout, &vbad).expect("ok");
    assert_eq!(vsum, "2\t1\t1\t0\t0\tfailed");
    assert_eq!(
        fs::read_to_string(&vbad).expect("read"),
        "AppA/data.tar.zst\n"
    );

    let mux = dir.join("mux.tsv");
    let st = dir.join("states.tsv");
    let er = dir.join("errors.tsv");
    fs::write(
        &mux,
        "STATE\tcom.a\tok\nERROR\tcom.b\tfail\nSUMMARY\t4\t12\tauto\tsize\n",
    )
    .expect("write");
    let meta = appstate_mux_split(&mux, &st, &er).expect("ok");
    assert_eq!(meta, "4\t12\tauto\tsize");
    assert_eq!(fs::read_to_string(&st).expect("read"), "com.a\tok\n");
    assert_eq!(fs::read_to_string(&er).expect("read"), "com.b\tfail\n");

    let sel_cmp = dir.join("sel_cmp.tsv");
    let sel_out = dir.join("sel_out.tsv");
    fs::write(
        &sel_cmp,
        "idx\tlabel\tpackage\n1\tAppA\tcom.a\n2\tAppB\tcom.b\n",
    )
    .expect("write");
    assert_eq!(
        restore_select_compare(&sel_cmp, &sel_out, "!play AppA\n# skip\n").expect("ok"),
        1
    );
    assert_eq!(
        fs::read_to_string(&sel_out).expect("read"),
        "idx\tlabel\tpackage\n1\tAppA\tcom.a\n"
    );
    assert_eq!(
        restore_select_compare(&sel_cmp, &sel_out, "bad/path\n"),
        Err(42)
    );

    let pd_out = dir.join("pd.tsv");
    let pd_cache = dir.join("pd.cache");
    let pd_meta = dir.join("pd.meta");
    let pd_sum = dir.join("pd.sum");
    fs::write(
        &pd_out,
        "EXISTING\tAppA\nCREATED\tAppB\nSUMMARY\tworkers=4\ttotalMs=55\tcreateMs=12\n",
    )
    .expect("write");
    webdav_prepare_dirs_reduce("http://h/b", &pd_out, &pd_cache, &pd_meta, &pd_sum).expect("ok");
    assert_eq!(
        fs::read_to_string(&pd_cache).expect("read"),
        "http://h/b\tAppA\nhttp://h/b\tAppB\n"
    );
    assert!(fs::read_to_string(&pd_meta)
        .expect("read")
        .starts_with("1\t1\t2\t0\t4\t55\t2\t0\t0\t12\tfull"));

    let inv_raw = dir.join("inv.raw");
    let inv_stage = dir.join("inv_stage");
    fs::create_dir_all(&inv_stage).expect("mkdir");
    fs::write(
        &inv_raw,
        "BACKUP_MAPS_1\t0\ncom.a\t10001\t10\t/data/app/a.apk\nEND_BACKUP_MAPS_1\t1\n",
    )
    .expect("write");
    prepare_inventory_maps(&inv_raw, "0", &inv_stage, "BACKUP_MAPS_1").expect("ok");
    assert_eq!(
        fs::read_to_string(inv_stage.join(".pkg_apk_paths")).expect("read"),
        "com.a\t/data/app/a.apk\n"
    );

    let raw_list = dir.join("raw_list.tsv");
    fs::write(
        &raw_list,
        "D\t0\tMedia\nF\t12345\thttp://h/dav/Backup/Media/foo.tar.zst\n",
    )
    .expect("write");
    assert_eq!(
        restore_raw_payload_size(&raw_list, "Media/foo.tar.zst").expect("ok"),
        Some("12345".to_owned())
    );

    let tel_in = dir.join("tel.in");
    let tel_sel = dir.join("tel.sel");
    let tel_flt = dir.join("tel.flt");
    fs::write(&tel_in, "\u{feff}@telephony:messages # sms\nAppA com.a\n").expect("write");
    telephony_restore_filter(&tel_in, &tel_sel, &tel_flt).expect("ok");
    assert_eq!(fs::read_to_string(&tel_sel).expect("read"), "messages\n");
    assert_eq!(fs::read_to_string(&tel_flt).expect("read"), "AppA com.a\n");

    let mi = dir.join("mountinfo");
    fs::write(
        &mi,
        "1 0 8:1 / / rw - ext4 /dev/root rw\n2 1 8:2 / /data rw - f2fs /dev/data rw\n",
    )
    .expect("write");
    assert_eq!(
        mountinfo_fs_type(&mi, "/data/media/0").expect("ok"),
        Some("f2fs".to_owned())
    );

    assert_eq!(
        decimal_sum_uint("999999999999999999999999999999\n1\nbad\n0005\n"),
        "1000000000000000000000000000005"
    );
    let mounts = dir.join("mounts");
    fs::write(
        &mounts,
        "/dev/a /data ext4 rw 0 0\n/dev/b /data/media f2fs rw 0 0\n",
    )
    .expect("write");
    assert_eq!(
        mounts_fs_type(&mounts, "/data/media/0").expect("ok"),
        Some("f2fs".to_owned())
    );

    let vi = dir.join("v.issues");
    let ri = dir.join("r.issues");
    fs::write(
        &vi,
        "VERIFY\tcom.a\tVERIFY_MISMATCH\nVERIFY_VENDOR\tcom.b\tVENDOR_LIMIT\n",
    )
    .expect("write");
    fs::write(&ri, "RESTORE\tcom.a\tPARTIAL\nRESTORE\tcom.c\tPARTIAL\n").expect("write");
    assert_eq!(
        appstate_format_issues(&vi, &ri).expect("ok"),
        vec![
            "AppState 驗證不一致：com.a",
            "AppState 疑似系統限制：com.b",
            "AppState 套用時未能確認：com.c",
        ]
    );

    fs::write(&vi, "VERIFY\tcom.a\tVERIFY_MISMATCH\n").unwrap();
    fs::write(&ri, "RESTORE\tcom.a\tPERMISSION_DENIED\trestore signing identity mismatch\nRESTORE\tcom.b\tPARTIAL\tshared UID: skipped UID-sensitive AppState\nRESTORE\tcom.c\tPARTIAL\tUID membership unavailable: skipped AppState\n").unwrap();
    assert_eq!(appstate_format_issues(&vi, &ri).unwrap(), vec![
        "備份與已安裝 App 的簽章不符，未還原 AppState：com.a",
        "AppState 共用 UID，已略過：com.b",
        "AppState 無法確認 UID，已略過：com.c",
    ]);

    let tr = dir.join("trace");
    fs::write(
        &tr,
        "smbclient-1234 [001] .... 10.000: inet_sock_set_state: sport=40000 dport=445 saddr=10.0.0.2 daddr=10.0.0.1 newstate=TCP_SYN_SENT\n\
         smbclient-1234 [001] .... 10.010: tcp_receive_reset: sport=40000 dport=445 saddr=10.0.0.2 daddr=10.0.0.1\n",
    )
    .expect("write");
    assert_eq!(
        smb_tcp_trace(&tr, "1234").expect("ok"),
        Some("first=rx_rst states=SYN_SENT>RX_RST".to_owned())
    );

    assert_eq!(
        transfer_link_events(
            "wlan0",
            "aa:bb",
            100.0,
            110.0,
            "105.000 hostapd: wlan0: AP-STA-DISCONNECTED aa:bb\n__complete__\n"
        ),
        Some("none_seen left none_seen".to_owned())
    );
    assert_eq!(
        df_parse(
            "summary",
            "Filesystem Size Used Avail Use% Mounted\n/dev/a 100G 40G 60G 40% /data\n"
        )
        .expect("ok"),
        Some("總共:100G已用:40G剩餘:60G使用率:40%".to_owned())
    );
    assert_eq!(
        df_parse("fstype", "/dev/a f2fs 100G 40G 60G 40% /data\n").expect("ok"),
        Some("f2fs".to_owned())
    );
    assert_eq!(
        redact_diag_line(
            "pass=s3cr3t url=http://127.0.0.1:8080/tok?a=1 ok",
            &["s3cr3t".to_owned()]
        ),
        "pass=[REDACTED] url=[URL REDACTED] ok"
    );
    assert_eq!(format_hms(90061), "1天 1小時 1分鐘 1秒");
    assert!(remote_bench_report(104_857_600.0, 1000.0, 2000.0).contains("高速"));
    assert_eq!(
        ps_descendants("10", "10 1\n11 10\n12 11\n99 1\n"),
        vec!["11", "12"]
    );
    assert_eq!(format_human_bytes(0.0), "0.00 B");
    assert_eq!(format_human_bytes(1048576.0), "1.00 MB");
    assert_eq!(
        smb_existing_child_dirs("Backup/", "D\t0\tAppA\nD\t0\t.\nA\t10\tfoo\nD\t0\ta/b\n"),
        vec!["Backup/AppA"]
    );
    let _ = fs::remove_dir_all(&dir);
}
