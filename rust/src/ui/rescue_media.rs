//! One-shot recovery choices live in the private selection receipt only.
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};
pub(crate) type Offers = BTreeMap<String, u64>;
fn invalid() -> io::Error {
    io::Error::other("無索引媒體的路徑或檔案已變更，請重新選擇")
}
fn stem(name: &str) -> Option<&str> {
    super::super::restore_item::downloadable_media_stem(name).filter(|s| {
        !matches!(
            *s,
            "" | "." | ".." | "Backup time" | "PackageName" | "app_state"
        ) && s.trim() == *s
            && !s.starts_with(['!', '#', '＃'])
            && super::selection_plan::payload(name)
    })
}
pub(crate) fn candidates(rows: Vec<(String, String)>) -> Offers {
    let mut result = Offers::new();
    for (name, bytes) in rows {
        if name
            .trim_end_matches('/')
            .eq_ignore_ascii_case("app_details.json")
        {
            return Offers::new();
        }
        if stem(&name).is_some() {
            let Ok(n @ 1..=i64::MAX) = bytes.parse::<i64>() else {
                continue;
            };
            if result.insert(name, n as u64).is_some() {
                return Offers::new();
            }
        }
    }
    result
}
pub(crate) fn local(dir: &Path) -> io::Result<Offers> {
    if !dir.symlink_metadata()?.is_dir() {
        return Err(invalid());
    }
    match dir.join("app_details.json").symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Ok(_) => return Ok(Offers::new()),
        Err(e) => return Err(e),
    }
    let mut rows = vec![];
    for e in fs::read_dir(dir)? {
        let e = e?;
        if let Some(n) = e.file_name().to_str() {
            if n.eq_ignore_ascii_case("app_details.json") {
                return Ok(Offers::new());
            }
            if e.file_type()?.is_file() && stem(n).is_some() {
                rows.push((n.into(), e.metadata()?.len().to_string()))
            }
        }
    }
    Ok(candidates(rows))
}
pub(crate) fn record(report: &Path, items: &Offers) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dest = report.join("rescue-offers");
    match dest.symlink_metadata() {
        Ok(m) if !m.is_file() || m.nlink() != 1 => return Err(invalid()),
        Ok(_) => (),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if items.is_empty() { return Ok(()); }
        }
        Err(e) => return Err(e),
    }
    // Private, transient picker data. Publish a complete snapshot without
    // replacing any approved receipt or ever writing to the backup itself.
    let tmp = report.join(format!(".rescue-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    use io::Write;
    let mut writer = io::BufWriter::new(file);
    let result = serde_json::to_writer(&mut writer, items)
        .map_err(io::Error::from).and_then(|_| writer.flush());
    drop(writer);
    let result = result.and_then(|_| fs::rename(&tmp, dest));
    if result.is_err() { let _ = fs::remove_file(&tmp); }
    result
}
pub(super) fn offers(flow: &str) -> Offers {
    if !matches!(flow, "media" | "remote") {
        return Offers::new();
    }
    std::env::var_os("SPEEDBACKUP_SELECTION_REPORT")
        .and_then(|d| super::open(&PathBuf::from(d).join("rescue-offers")).ok())
        .and_then(|f| serde_json::from_reader(f).ok())
        .unwrap_or_default()
}
fn approve(items: &Offers, lines: &[&str]) -> io::Result<Value> {
    let mut doc = json!({});
    for line in lines {
        let (name, path) = line.split_once('\t').ok_or_else(invalid)?;
        let key = stem(name).ok_or_else(invalid)?;
        let size = items.get(name).ok_or_else(invalid)?;
        if !path.starts_with('/')
            || path.len() > 4096
            || path.chars().any(char::is_control)
            || path.contains('\\')
            || path[1..].split('/').any(|s| matches!(s, "" | "." | ".."))
            || path.rsplit('/').next() != Some(key)
            || doc.get(key).is_some()
        {
            return Err(invalid());
        }
        doc[key] = json!({"path":path,"Size":size.to_string()});
    }
    Ok(doc)
}
pub(super) fn split(body: &str, flow: &str) -> io::Result<(String, Vec<String>, Value)> {
    let mut normal = vec![];
    let mut raw = vec![];
    for l in body.lines() {
        if let Some(v) = l.strip_prefix("@rescue:") {
            raw.push(v)
        } else {
            normal.push(l)
        }
    }
    if raw.is_empty() {
        return Ok((body.into(), vec![], Value::Null));
    }
    let doc = approve(&offers(flow), &raw)?;
    // Only accept a real folder from the same directory picker. Reject aliases
    // and stale selections before a download can commit the generated index.
    for item in doc.as_object().ok_or_else(invalid)?.values() {
        let path = item["path"].as_str().ok_or_else(invalid)?;
        if super::picker_directory(Path::new("/sdcard"), path)? != Path::new(path) {
            return Err(invalid());
        }
    }
    let names = raw
        .iter()
        .map(|s| s.split_once('\t').unwrap().0.to_owned())
        .collect();
    Ok((normal.join("\n"), names, doc))
}
pub(crate) fn load(tmp: &Path, selection: &Path) -> io::Result<Option<Value>> {
    if selection.parent() != Some(tmp)
        || !selection
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|s| s.strip_prefix("selection-approved."))
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return Ok(None);
    }
    let path = selection.with_extension(format!(
        "{}.media",
        selection.extension().unwrap().to_str().unwrap()
    ));
    match super::open(&path) {
        Ok(f) => Ok(Some(serde_json::from_reader(f)?)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}
pub(crate) fn verify(doc: &Value, items: &Offers, selection: &str) -> io::Result<()> {
    let mut lines = vec![];
    for name in selection.lines().filter(|l| stem(l).is_some()) {
        let key = stem(name).unwrap();
        let path = doc[key]["path"].as_str().ok_or_else(invalid)?;
        lines.push(format!("{name}\t{path}"));
    }
    if lines.is_empty()
        || approve(items, &lines.iter().map(String::as_str).collect::<Vec<_>>())? != *doc
    {
        return Err(invalid());
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rescue_local_receipt_and_index_race() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("sb-rescue-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let a = dir.join("DCIM.tar");
        fs::write(&a, b"data")?;
        fs::write(dir.join("Other.tar.zst"), b"unused")?;
        let items = local(&dir)?;
        let doc = approve(&items, &["DCIM.tar\t/mnt/YAWAsau/DCIM"])?;
        let list = dir.join("selection-approved.abc");
        let selected = "DCIM.tar\n#Other.tar.zst\n";
        fs::write(&list, selected)?;
        assert!(load(&dir, &list)?.is_none());
        fs::write(dir.join("selection-approved.abc.media"), doc.to_string())?;
        assert_eq!(load(&dir, &list)?, Some(doc.clone()));
        verify(&doc, &items, selected)?;
        fs::write(dir.join("app_details.json"), b"broken")?;
        assert!(verify(&doc, &local(&dir)?, selected).is_err());
        assert_eq!(fs::read(&a)?, b"data");
        fs::remove_dir_all(dir)?;
        Ok(())
    }
    #[test]
    fn rescue_refresh_replaces_then_retires_offers() -> io::Result<()> {
        let dir = std::env::temp_dir().join(format!("sb-refresh-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let path = dir.join("rescue-offers");
        let mut items = Offers::from([("DCIM.tar".into(), 12)]);
        record(&dir, &items)?;
        items.insert("DCIM.tar".into(), 42);
        record(&dir, &items)?;
        assert_eq!(serde_json::from_slice::<Offers>(&fs::read(&path)?)?, items);
        record(&dir, &Offers::new())?;
        assert!(serde_json::from_slice::<Offers>(&fs::read(&path)?)?.is_empty());
        fs::remove_file(&path)?;
        fs::write(dir.join("target"), "safe")?;
        std::os::unix::fs::symlink(dir.join("target"), &path)?;
        assert!(record(&dir, &items).is_err());
        assert_eq!(fs::read(dir.join("target"))?, b"safe");
        fs::remove_dir_all(dir)
    }
    #[test]
    fn rescue_only_without_index() -> io::Result<()> {
        let items = candidates(vec![
            ("DCIM.tar".into(), "4321".into()),
            ("../bad.tar".into(), "5".into()),
        ]);
        assert_eq!(items.len(), 1);
        for index in ["app_details.json", "APP_DETAILS.JSON"] {
            assert!(candidates(vec![
                ("DCIM.tar".into(), "4321".into()),
                (index.into(), "0".into())
            ])
            .is_empty());
        }
        let doc = approve(&items, &["DCIM.tar\t/storage/emulated/0/DCIM"])?;
        assert_eq!(
            doc,
            json!({"DCIM":{"path":"/storage/emulated/0/DCIM","Size":"4321"}})
        );
        verify(&doc, &items, "app\nDCIM.tar\n")?;
        assert!(verify(&doc, &Offers::new(), "DCIM.tar").is_err());
        for l in [
            "DCIM.tar\tDCIM",
            "DCIM.tar\t/mnt/../DCIM",
            "DCIM.tar\t/mnt/Other",
            "other.tar\t/mnt/other",
        ] {
            assert!(approve(&items, &[l]).is_err())
        }
        Ok(())
    }
}
