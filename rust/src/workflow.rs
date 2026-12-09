//! Shared payload presence rules and bounded streaming transport. No Android APIs.
use std::{
    collections::HashSet,
    fs,
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn lines(path: &str) -> io::Result<HashSet<String>> {
    if path == "-" {
        return Ok(HashSet::new());
    }
    Ok(fs::read_to_string(path)?
        .lines()
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect())
}
fn safe(rel: &str) -> bool {
    !rel.is_empty()
        && !rel.contains(['\0', '\n', '\r'])
        && rel
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..")
}
fn present(
    mode: &str,
    rel: &str,
    remote: &HashSet<String>,
    receipts: &HashSet<String>,
    root: &Path,
) -> bool {
    match mode {
        "remote" | "restore" => remote.contains(rel),
        "local" => root.join(rel).is_file() || (receipts.contains(rel) && remote.contains(rel)),
        _ => false,
    }
}
fn select_codec<'a>(remote: &str, preferred: &'a str, alternate: &'a str) -> &'a str {
    if remote.lines().any(|r| r == preferred) { preferred }
    else if remote.lines().any(|r| r == alternate) { alternate }
    else { preferred }
}

pub fn frame(mut input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut buf = [0u8; 65536];
    loop {
        let n = match input.read(&mut buf) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            other => other?,
        };
        output.write_all(&(n as u32).to_be_bytes())?;
        if n == 0 {
            return output.flush();
        }
        output.write_all(&buf[..n])?;
    }
}

fn valid_package(package: &str) -> bool {
    !package.is_empty()
        && package.len() <= 255
        && !package.starts_with('.')
        && !package.ends_with('.')
        && !package.contains("..")
        && package.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._".contains(&byte))
}

fn app_identity(user: &str, package: &str) -> io::Result<String> {
    if user.parse::<u32>().is_err() || !user.bytes().all(|byte| byte.is_ascii_digit()) || !valid_package(package) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid restore app"));
    }
    let metadata = fs::symlink_metadata(Path::new("/data/user").join(user).join(package))?;
    if !metadata.is_dir() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid app directory"));
    }
    Ok(format!("{}:{}:{}", metadata.dev(), metadata.ino(), metadata.uid()))
}

fn read_regular(path: &Path) -> io::Result<fs::File> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(speedbackup_native_rs::O_NOFOLLOW_NATIVE | speedbackup_native_rs::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected regular file"));
    }
    Ok(file)
}

fn receipt_json(package: &str, tag: &str, identity: &str) -> String {
    format!("{{\"schema\":1,\"package\":\"{package}\",\"stage\":\"{tag}\",\"identity\":\"{identity}\",\"data\":true}}\n")
}

pub(super) fn restore_receipt_matches(dir: &Path, package: &str, metadata: &Path, user: &str) -> io::Result<bool> {
    match check_restore_receipt(dir, package, metadata, user) {
        // The app may have been uninstalled or an old receipt retired between runs.
        // Missing state cannot authorize skipping data restore.
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        result => result,
    }
}

fn check_restore_receipt(dir: &Path, package: &str, metadata: &Path, user: &str) -> io::Result<bool> {
    let identity = app_identity(user, package)?;
    let receipt = dir.join(format!("{package}.restored"));
    if !fs::symlink_metadata(&receipt)?.is_dir() {
        return Ok(false);
    }
    let mut marker = String::new();
    read_regular(&receipt.join("record.json"))?.take(1024).read_to_string(&mut marker)?;
    if marker != receipt_json(package, "restored", &identity) {
        return Ok(false);
    }
    let mut original = read_regular(&receipt.join("app_details.json"))?;
    let mut current = read_regular(metadata)?;
    let size = original.metadata()?.len();
    if size == 0 || current.metadata()?.len() != size {
        return Ok(false);
    }
    let mut left = [0; 8192];
    let mut right = [0; 8192];
    let mut remaining = size;
    while remaining != 0 {
        let count = remaining.min(left.len() as u64) as usize;
        original.read_exact(&mut left[..count])?;
        current.read_exact(&mut right[..count])?;
        if left[..count] != right[..count] {
            return Ok(false);
        }
        remaining -= count as u64;
    }
    Ok(original.read(&mut left[..1])? == 0
        && current.read(&mut right[..1])? == 0
        && app_identity(user, package)? == identity)
}

pub(super) fn save_resume_receipt(
    dir: &Path,
    package: &str,
    metadata: &Path,
    tag: &str,
    identity: &str,
    payloads: &str,
) -> io::Result<()> {
    if !valid_package(package)
        || !matches!(tag, "restored" | "backup_local" | "backup_stream" | "backup_remote")
        || !identity.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._:-".contains(&byte))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid resume receipt identity"));
    }
    let live_identity;
    let identity = if let ("restored", Some(user)) = (tag, identity.strip_prefix("user:")) {
        live_identity = app_identity(user, package)?;
        live_identity.as_str()
    } else {
        identity
    };
    if !fs::symlink_metadata(dir)?.is_dir() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid resume receipt directory"));
    }
    let destination = dir.join(format!("{package}.{tag}"));
    match fs::symlink_metadata(&destination) {
        Ok(existing) if existing.is_dir() => return Ok(()),
        Ok(_) => return Err(io::Error::new(io::ErrorKind::AlreadyExists, "resume receipt path occupied")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    // Open the metadata without following a symlink or waiting on a special file.
    let mut source = read_regular(metadata)?;
    let metadata = source.metadata()?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid resume metadata"));
    }
    let nonce = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let stage = dir.join(format!(".record.{}.{nonce}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&stage)?;
    let publication = (|| -> io::Result<()> {
        let open = |name| {
            fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(stage.join(name))
        };
        io::copy(&mut source, &mut open("app_details.json")?)?;
        open("record.json")?.write_all(receipt_json(package, tag, identity).as_bytes())?;
        open("payloads")?.write_all(payloads.as_bytes())?;
        // The operation owns the scope and invalidates any stale receipt before changing payloads.
        fs::rename(&stage, &destination)
    })();
    if publication.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    publication
}

// Use the same codec preference as the old remote receipt path. Validate all
// entries before returning any result so a partial match cannot be published.
pub(super) fn resume_payloads(expected: &Path, remote: &HashSet<String>) -> io::Result<Option<String>> {
    let mut keys = String::new();
    read_regular(expected)?.take(65537).read_to_string(&mut keys)?;
    if keys.is_empty() || keys.len() > 65536 {
        return Ok(None);
    }
    let mut matches = Vec::new();
    // Receipts use LF and may end without LF. Reject other control characters
    // as unsafe through the same relative-path validation as payload-presence.
    for key in keys.split('\n').filter(|key| !key.is_empty()) {
        if !safe(key) {
            return Ok(None);
        }
        let compressed = format!("{key}.tar.zst");
        let plain = format!("{key}.tar");
        if remote.contains(&compressed) {
            matches.push(compressed);
        } else if remote.contains(&plain) {
            matches.push(plain);
        } else {
            return Ok(None);
        }
    }
    Ok((!matches.is_empty()).then(|| matches.join("\n")))
}

type FileVersion = (u64, u64, u64, i64, i64, i64, i64);

fn file_version(meta: &fs::Metadata) -> FileVersion {
    (meta.dev(), meta.ino(), meta.len(), meta.mtime(), meta.mtime_nsec(), meta.ctime(), meta.ctime_nsec())
}

#[derive(Default)]
pub(super) struct ResumeIndex {
    cached: Option<(String, FileVersion, HashSet<String>)>,
}

impl ResumeIndex {
    pub(super) fn select(&mut self, listing: &str, receipt: &Path) -> io::Result<Option<String>> {
        let mut file = read_regular(Path::new(listing))?;
        let version = file_version(&file.metadata()?);
        if !self.cached.as_ref().is_some_and(|(name, previous, _)| name == listing && *previous == version) {
            let mut raw = String::new();
            Read::by_ref(&mut file).take(32 * 1024 * 1024 + 1).read_to_string(&mut raw)?;
            if raw.len() > 32 * 1024 * 1024 || file_version(&file.metadata()?) != version {
                return Ok(None);
            }
            self.cached = Some((listing.to_owned(), version, raw.lines().filter(|line| !line.is_empty()).map(str::to_owned).collect()));
        }
        let result = resume_payloads(receipt, &self.cached.as_ref().expect("cached listing").2)?;
        if file_version(&fs::symlink_metadata(listing)?) != version {
            return Ok(None);
        }
        Ok(result)
    }
}

fn webdav_upload_stats(path: &str) -> io::Result<()> {
    use std::io::{BufRead, BufReader, BufWriter};
    let input = BufReader::new(read_regular(Path::new(path))?);
    let mut output = BufWriter::new(io::stdout().lock());
    for row in input.split(b'\n') {
        let row = row?;
        let path = std::str::from_utf8(&row).map_err(io::Error::other)?.trim_matches([' ', '\t']);
        if path.is_empty() { continue; }
        let bytes = fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let display = super::live_query::display_size_native(&bytes.to_string())
            .ok_or_else(|| io::Error::other("legacy upload size formatting"))?;
        writeln!(output, "{bytes}\t{display}\t{path}")?;
    }
    output.flush()
}

pub fn run(args: &[String]) -> i32 {
    let result = (|| -> io::Result<i32> {
        let invalid = || io::Error::new(io::ErrorKind::InvalidInput, "invalid workflow arguments");
        match args.get(1).map(String::as_str) {
            Some("resume-receipt") if args.len() == 8 => {
                let [dir, package, metadata, tag, identity, payloads] = &args[2..] else {
                    return Err(invalid());
                };
                save_resume_receipt(Path::new(dir), package, Path::new(metadata), tag, identity, payloads)?;
                Ok(0)
            }
            Some("resume-match") if args.len() == 6 => {
                let matched = restore_receipt_matches(Path::new(&args[2]), &args[3], Path::new(&args[4]), &args[5])?;
                Ok(if matched { 0 } else { 1 })
            }
            Some("resume-payloads") if args.len() == 4 => {
                if let Some(matches) = ResumeIndex::default().select(&args[2], Path::new(&args[3]))? {
                    println!("{matches}");
                    Ok(0)
                } else { Ok(1) }
            }
            Some("webdav-upload-stats") if args.len() == 3 => {
                webdav_upload_stats(&args[2])?;
                Ok(0)
            }
            Some("frame-stream") if args.len() == 2 => {
                frame(io::stdin().lock(), io::stdout().lock())?;
                Ok(0)
            }
            Some("payload-presence") if args.len() == 7 && args[2] == "select" && args[3] == "v1" => {
                // Select both codecs from one authoritative read. Unknown/unreadable
                // indexes leave the caller's preferred source unchanged.
                let preferred = &args[5];
                let alternate = &args[6];
                if !safe(preferred) || !safe(alternate) { return Err(invalid()); }
                let remote = fs::read_to_string(&args[4])?;
                let selected = select_codec(&remote, preferred, alternate);
                println!("{}", selected);
                Ok(0)
            }
            Some("payload-presence") if args.len() == 7 && args[2] == "any" => {
                // This operation is valid for streamed backup OR streamed restore.
                if args[3] != "1" && args[4] != "1" {
                    return Ok(1);
                }
                let targets: Vec<_> = args[6].split('\n').collect();
                if targets.iter().any(|rel| !safe(rel)) {
                    return Err(invalid());
                }
                // A one-off lookup needs no index allocation. Batch verification below
                // still builds one shared set for all expected payloads.
                let remote = fs::read_to_string(&args[5])?;
                let found = remote.lines().any(|rel| targets.contains(&rel));
                Ok(if found { 0 } else { 1 })
            }
            Some("payload-presence") if args.len() == 9 => {
                let mode = args[2].as_str();
                if !matches!(mode, "local" | "remote" | "restore")
                    || !matches!(args[8].as_str(), ".tar" | ".tar.zst")
                {
                    return Err(invalid());
                }
                let expected = fs::read_to_string(&args[3])?;
                let remote = lines(&args[4])?;
                let receipts = lines(&args[5])?;
                let root = Path::new(&args[6]);
                if args[7] != "v1" {
                    return Err(invalid());
                }
                let mut missing = String::new();
                for rel in expected.lines().filter(|s| !s.is_empty()) {
                    if !safe(rel) {
                        return Err(invalid());
                    }
                    let a = format!("{rel}.tar.zst");
                    let b = format!("{rel}.tar");
                    if !present(mode, &a, &remote, &receipts, root)
                        && !present(mode, &b, &remote, &receipts, root)
                    {
                        missing.push_str(&format!("{rel}{}", args[8]));
                        missing.push('\n');
                    }
                }
                // No partial plan is published on malformed input or I/O failure.
                io::stdout().lock().write_all(missing.as_bytes())?;
                Ok(0)
            }
            _ => Err(invalid()),
        }
    })();
    match result {
        Ok(rc) => rc,
        Err(e) => {
            eprintln!("WORKFLOW_ERROR {}", e.kind());
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_app_does_not_match_a_restore_receipt() {
        let missing = Path::new("/nonexistent");
        assert!(!restore_receipt_matches(missing, "local.speedbackup.missing", missing, "4294967295").unwrap());
        assert_eq!(
            restore_receipt_matches(missing, "local.speedbackup.missing", missing, "invalid")
                .unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
    }

    #[test]
    fn codec_selection_preserves_preference_and_empty_index_default() {
        let p = "App/user.tar.zst";
        let a = "App/user.tar";
        assert_eq!(select_codec("", p, a), p);
        assert_eq!(select_codec(&format!("{a}\n{p}\n"), p, a), p);
        assert_eq!(select_codec(&format!("{a}\r\n"), p, a), a);
        assert_eq!(select_codec(a, p, a), a);
        assert_eq!(select_codec("Other/user.tar", p, a), p);
        assert_eq!(select_codec(p, a, p), p);
    }
    #[test]
    fn receipt_requires_remote_confirmation() {
        let r = HashSet::from(["A/user.tar".to_owned()]);
        let empty = HashSet::new();
        assert!(!present(
            "local",
            "A/user.tar",
            &r,
            &empty,
            Path::new("/nonexistent")
        ));
        assert!(!present(
            "local",
            "A/user.tar",
            &empty,
            &r,
            Path::new("/nonexistent")
        ));
        assert!(present(
            "local",
            "A/user.tar",
            &r,
            &r,
            Path::new("/nonexistent")
        ));
        assert!(present(
            "restore",
            "A/user.tar",
            &r,
            &empty,
            Path::new("/nonexistent")
        ));
    }
    #[test]
    fn rejects_escaping_paths() {
        for p in ["/a", "../a", "a//b", "a/./b", "a\nb", ""] {
            assert!(!safe(p));
        }
        assert!(safe("中文 App/user"));
    }
    #[test]
    fn framing_is_bounded_and_preserves_bytes() {
        let data = vec![37u8; 131073];
        let mut encoded = vec![];
        frame(&data[..], &mut encoded).unwrap();
        let mut stream = &encoded[..];
        let mut decoded = vec![];
        loop {
            let mut len = [0; 4];
            stream.read_exact(&mut len).unwrap();
            let n = u32::from_be_bytes(len) as usize;
            if n == 0 {
                break;
            }
            assert!(n <= 65536);
            let mut part = vec![0; n];
            stream.read_exact(&mut part).unwrap();
            decoded.extend(part);
        }
        assert!(stream.is_empty());
        assert_eq!(decoded, data);
    }
    #[test]
    fn framing_propagates_read_failure() {
        struct Fail;
        impl Read for Fail {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("test"))
            }
        }
        let mut output = vec![];
        assert!(frame(Fail, &mut output).is_err());
        assert!(output.is_empty());
    }
}
