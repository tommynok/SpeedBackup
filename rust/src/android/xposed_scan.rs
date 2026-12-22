//! Bulk negative Xposed scan. An ambiguous archive always falls back to
//! Android's ZipFile. Never inflate untrusted ZIP content in the native helper.
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

fn word(bytes: &[u8], offset: usize) -> Option<usize> {
    Some(u16::from_le_bytes(bytes.get(offset..offset + 2)?.try_into().ok()?) as usize)
}
fn dword(bytes: &[u8], offset: usize) -> Option<u64> {
    Some(u32::from_le_bytes(bytes.get(offset..offset + 4)?.try_into().ok()?) as u64)
}
fn directory(mut data: &[u8], entries: usize, start: u64) -> Option<()> {
    if entries == 0 || entries >= 65535 || entries > data.len() / 46 {
        return None;
    }
    let mut names = HashSet::with_capacity(entries);
    for _ in 0..entries {
        if !data.starts_with(b"PK\x01\x02")
            || word(data, 34)? != 0
            || word(data, 8)? & 1 != 0
            || !matches!(word(data, 10)?, 0 | 8)
            || dword(data, 42)? + 30 + dword(data, 20)? > start
        {
            return None;
        }
        let end = 46 + word(data, 28)?;
        let name = std::str::from_utf8(data.get(46..end)?).ok()?;
        if name.is_empty()
            || name.contains('\0')
            || !names.insert(name)
            || matches!(
                name,
                "assets/xposed_init"
                    | "META-INF/xposed/java_init.list"
                    | "META-INF/xposed/native_init.list"
                    | "META-INF/xposed/module.prop"
                    | "META-INF/xposed/scope.list"
            )
        {
            return None;
        }
        data = data.get(end + word(data, 30)? + word(data, 32)?..)?;
    }
    data.is_empty().then_some(())
}

fn negative(path: &str) -> Option<()> {
    if !Path::new(path).is_absolute() || !path.ends_with(".apk") {
        return None;
    }
    let mut f = OpenOptions::new()
        .read(true)
        .custom_flags(speedbackup_native_rs::O_NOFOLLOW_NATIVE | speedbackup_native_rs::O_NONBLOCK)
        .open(path)
        .ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.uid() > 1000 || m.mode() & 0o022 != 0 || m.len() > u32::MAX as u64 {
        return None;
    }
    let mut end = [0u8; 22];
    let pos = f.seek(SeekFrom::End(-22)).ok()?;
    f.read_exact(&mut end).ok()?;
    if &end[..8] != b"PK\x05\x06\0\0\0\0"
        || word(&end, 20)? != 0
        || word(&end, 8)? != word(&end, 10)?
    {
        return None;
    }
    let start = dword(&end, 16)?;
    let size = dword(&end, 12)?;
    if size > 8 * 1024 * 1024 || start + size != pos {
        return None;
    }
    let mut bytes = vec![0; size as usize];
    f.seek(SeekFrom::Start(start)).ok()?;
    f.read_exact(&mut bytes).ok()?;
    directory(&bytes, word(&end, 10)?, start)?;
    let after = std::fs::symlink_metadata(path).ok()?;
    let stamp = |s: &std::fs::Metadata| {
        (
            s.dev(),
            s.ino(),
            s.len(),
            s.ctime(),
            s.ctime_nsec(),
            s.mtime(),
            s.mtime_nsec(),
        )
    };
    (stamp(&m) == stamp(&after)).then_some(())
}

// One bounded request for the entire snapshot. Reply is one bit character
// per package and fits the minimum Linux pipe capacity.
pub(super) fn scan() -> Option<String> {
    let mut data = Vec::new();
    io::stdin().take(2_097_153).read_to_end(&mut data).ok()?;
    if data.len() > 2_097_152 {
        return None;
    }
    let rows: Vec<Vec<String>> = serde_json::from_slice(&data).ok()?;
    if rows.is_empty() || rows.len() > 4000 {
        return None;
    }
    let mut result = vec![b'0'; rows.len()];
    let block = rows.len().div_ceil(4);
    std::thread::scope(|scope| -> Option<()> {
        for (group, out) in rows.chunks(block).zip(result.chunks_mut(block)) {
            std::thread::Builder::new()
                .spawn_scoped(scope, move || {
                    for (paths, flag) in group.iter().zip(out) {
                        if !paths.is_empty()
                            && paths.len() <= 128
                            && paths.iter().all(|path| negative(path).is_some())
                        {
                            *flag = b'1';
                        }
                    }
                })
                .ok()?;
        }
        Some(())
    })?;
    String::from_utf8(result).ok()
}

#[test]
fn xposed_negative_requires_complete_unambiguous_directory() {
    let record = |name: &str| {
        let mut v = vec![0; 46];
        v[..4].copy_from_slice(b"PK\x01\x02");
        v[28..30].copy_from_slice(&(name.len() as u16).to_le_bytes());
        v.extend_from_slice(name.as_bytes());
        v
    };
    let ok = record("classes.dex");
    assert!(directory(&ok, 1, 128).is_some());
    assert!(directory(&ok, 2, 128).is_none());
    assert!(directory(&ok, 1, 29).is_none());
    for name in [
        "classes.dex",
        "assets/xposed_init",
        "META-INF/xposed/java_init.list",
        "META-INF/xposed/native_init.list",
        "META-INF/xposed/module.prop",
        "META-INF/xposed/scope.list",
        "bad\0name",
    ] {
        let data = [ok.clone(), record(name)].concat();
        assert!(directory(&data, 2, 128).is_none());
    }
}
