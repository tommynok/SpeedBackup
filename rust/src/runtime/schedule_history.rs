//! Scheduled console recordings. A matching metadata file is the commit marker.
use serde_json::{json, Value};
use speedbackup_native_rs::{O_DIRECTORY_NATIVE, O_NOFOLLOW_NATIVE, O_NONBLOCK};
use std::{
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
    time::{Instant, SystemTime, UNIX_EPOCH},
};
const MIB: usize = 1024 * 1024;
const CAP: usize = 10 * MIB;
const AGE: u64 = 14 * 86400000;
fn invalid() -> io::Error {
    io::Error::other("invalid history request")
}
fn epoch() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}
fn root() -> PathBuf {
    PathBuf::from(speedbackup_native_rs::host_path!("/.speedbackup/schedule"))
}
fn timestamp(id: &str) -> Option<u64> {
    let (ms, key) = id.split_once('-')?;
    (ms.len() == 13 && ms.bytes().all(|b| b.is_ascii_digit()) && super::valid_id(key))
        .then(|| ms.parse().ok())
        .flatten()
}
struct Store(File);
impl Store {
    fn open(root: &Path, create: bool) -> io::Result<Self> {
        let base = OpenOptions::new()
            .read(true)
            .custom_flags(O_DIRECTORY_NATIVE | O_NOFOLLOW_NATIVE)
            .open(root)?;
        let path = PathBuf::from(format!("/proc/self/fd/{}/history", base.as_raw_fd()));
        if create {
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => (),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => return Err(e),
            }
        }
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(O_DIRECTORY_NATIVE | O_NOFOLLOW_NATIVE)
            .open(path)?;
        if f.metadata()?.mode() & 0o777 != 0o700 {
            if !create {
                return Err(invalid());
            }
            f.set_permissions(fs::Permissions::from_mode(0o700))?;
        }
        Ok(Self(f))
    }
    fn dir(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }
    fn file(&self, id: &str, ext: &str) -> io::Result<File> {
        timestamp(id).ok_or_else(invalid)?;
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW_NATIVE | O_NONBLOCK)
            .open(self.dir().join(format!("{id}.{ext}")))?;
        let m = f.metadata()?;
        if !m.is_file()
            || m.nlink() != 1
            || m.len() > if ext == "json" { 16384 } else { CAP as u64 }
        {
            return Err(invalid());
        }
        Ok(f)
    }
    fn publish(&self, id: &str, ext: &str, bytes: &[u8]) -> io::Result<()> {
        let tmp = self.dir().join(format!("{id}.{ext}.tmp"));
        let mut f = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .custom_flags(O_NOFOLLOW_NATIVE)
            .open(&tmp)?;
        let result = (|| {
            f.write_all(bytes)?;
            f.sync_all()?;
            fs::rename(&tmp, self.dir().join(format!("{id}.{ext}")))?;
            self.0.sync_all()
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result
    }
    fn records(&self, clean: Option<u64>) -> io::Result<Vec<Value>> {
        let mut ids = std::collections::BTreeSet::new();
        for e in fs::read_dir(self.dir())? {
            let name = e?.file_name();
            let Some((id, ext)) = name.to_str().and_then(|s| s.split_once('.')) else {
                continue;
            };
            if timestamp(id).is_some()
                && matches!(ext, "json" | "replay" | "json.tmp" | "replay.tmp")
            {
                ids.insert(id.to_owned());
            }
        }
        let mut total = 0;
        let mut rows = vec![];
        for id in ids.into_iter().rev() {
            let pair = (|| -> io::Result<_> {
                let f = self.file(&id, "json")?;
                let recording = self.file(&id, "replay")?;
                let size = f.metadata()?.len() + recording.metadata()?.len();
                let mut row: Value = serde_json::from_reader(f)?;
                if row["id"] != id {
                    return Err(invalid());
                }
                // Old recordings counted display colours. Recompute on read only, never
                // during retention cleanup and never rewrite a committed recording.
                if clean.is_none() && row["levelVersion"] != 4 {
                    let counts = legacy_counts(recording)?;
                    row["warnCount"] = counts[0].into();
                    row["errorCount"] = counts[1].into();
                }
                Ok((row, size))
            })();
            let mut keep = false;
            if let Ok((row, size)) = pair {
                total += size;
                if clean.is_none_or(|now| {
                    now.saturating_sub(timestamp(&id).unwrap()) <= AGE
                        && rows.len() < 7
                        && total <= 70 * MIB as u64
                }) {
                    rows.push(row);
                    keep = true;
                }
            }
            if clean.is_some() {
                for ext in ["json", "replay", "json.tmp", "replay.tmp"] {
                    if keep && !ext.ends_with(".tmp") {
                        continue;
                    }
                    match fs::remove_file(self.dir().join(format!("{id}.{ext}"))) {
                        Ok(()) => (),
                        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        Ok(rows)
    }
    fn page(&self, query: &str) -> io::Result<Value> {
        let mut params = std::collections::BTreeMap::new();
        for pair in query.split('&') {
            let (k, v) = pair.split_once('=').ok_or_else(invalid)?;
            if !matches!(k, "id" | "offset" | "limit" | "filter") || params.insert(k, v).is_some() {
                return Err(invalid());
            }
        }
        let id = *params.get("id").ok_or_else(invalid)?;
        let filter = *params.get("filter").unwrap_or(&"all");
        let errors = match filter {
            "errors" => true,
            "all" | "logs" => false,
            _ => return Err(invalid()),
        };
        let offset: u64 = params
            .get("offset")
            .unwrap_or(&"0")
            .parse()
            .map_err(|_| invalid())?;
        let limit: usize = params
            .get("limit")
            .unwrap_or(&"256")
            .parse()
            .map_err(|_| invalid())?;
        if !(1..=1024).contains(&limit) {
            return Err(invalid());
        }
        let meta: Value = serde_json::from_reader(self.file(id, "json")?)?;
        if meta["id"] != id {
            return Err(invalid());
        }
        let legacy = meta["levelVersion"] != 4;
        let file = self.file(id, "replay")?;
        let len = file.metadata()?.len();
        if offset > len {
            return Err(invalid());
        }
        let mut r = BufReader::new(file);
        if offset > 0 {
            r.seek(SeekFrom::Start(offset - 1))?;
            let mut b = [0];
            r.read_exact(&mut b)?;
            if b != [b'\n'] {
                return Err(invalid());
            }
        }
        let mut next = offset;
        let mut bytes = 0;
        let mut events = vec![];
        let mut buf = Vec::new();
        while next < len
            && events.len() < limit
            && bytes < 256 * 1024
            && next - offset < 1024 * 1024
        {
            buf.clear();
            let n = r.read_until(b'\n', &mut buf)?;
            if n == 0 {
                return Err(invalid());
            }
            next += n as u64;
            let buf = match std::str::from_utf8(&buf) {
                Ok(text) => text,
                Err(_) if legacy => continue,
                Err(_) => return Err(invalid()),
            };
            // Current APK uses the live console classifier. Skip telemetry before
            // deserializing it and keep original byte offsets for continuation.
            if filter == "logs" && buf.contains("\"type\":\"progress\"") {
                continue;
            }
            if errors
                && !legacy
                && !buf.contains("\"level\":\"warn\"")
                && !buf.contains("\"level\":\"error\"")
            {
                continue;
            }
            let mut e: Value = match serde_json::from_str(buf) {
                Ok(value) => value,
                Err(_) if legacy => continue,
                Err(error) => return Err(error.into()),
            };
            if filter == "logs" {
                if e["type"] != "log" {
                    continue;
                }
                e.as_object_mut().unwrap().remove("level");
            } else if legacy {
                classify_legacy(&mut e);
            }
            if errors && e["level"] != "warn" && e["level"] != "error" {
                continue;
            }
            bytes += n;
            events.push(e)
        }
        Ok(json!({"status":meta["status"],"events":events,"next":next,"done":next==len}))
    }
}
pub(crate) fn query(q: Option<&str>) -> io::Result<Value> {
    let store = match Store::open(&root(), false) {
        Err(e) if q.is_none() && e.kind() == io::ErrorKind::NotFound => {
            return Ok(json!({"records":[]}))
        }
        other => other?,
    };
    match q {
        Some(raw) => store.page(raw),
        None => Ok(json!({"records":store.records(None)?})),
    }
}
pub(crate) struct Replay {
    start: Instant,
    ms: u64,
    head: Vec<u8>,
    tail: VecDeque<Vec<u8>>,
    size: usize,
    cut: bool,
    partial: Vec<u8>,

    last: String,
    warn: u64,
    errors: u64,
}
// ANSI is a user palette. In particular 220 is also the default information colour.
fn level(line: &str) -> &'static str {
    let plain = crate::speedscan::diagnostic_session::strip_ansi(line);
    let raw = plain.trim();
    let s = raw
        .strip_prefix('[')
        .and_then(|x| x.split_once("] "))
        .filter(|(tag, _)| {
            !matches!(
                tag.to_ascii_uppercase().as_str(),
                "ERROR" | "WARN" | "WARNING" | "FATAL"
            )
        })
        .map_or(raw, |(_, msg)| msg.trim_start());
    if s.starts_with("WEBUI_EVENT ") || s.is_empty() {
        return "info";
    }
    if s.starts_with("QQ backup/restore may fail or lose chat history")
        || s.starts_with("QQ可能恢復備份失敗或是丟失聊天記錄")
        || s.starts_with("QQ可能恢复备份失败或是丢失聊天记录")
    {
        return "warn";
    }
    // Scan ASCII words without allocating a lowercase copy of each log line.
    let mut previous = "";
    let mut warning = false;
    for word in s.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '_' | '.' | '/')) {
        let word = word.trim_matches('.');
        if word.is_empty() {
            continue;
        }
        let is = |key: &str| word.eq_ignore_ascii_case(key);
        let prev = |key: &str| previous.eq_ignore_ascii_case(key);
        let issue = is("failed") || is("error") || is("errors") || is("failure") || is("failures");
        let warn = is("warning") || is("warnings") || is("warn");
        if issue || warn {
            let end = word.as_ptr() as usize - s.as_ptr() as usize + word.len();
            let rest = s[end..].trim_start_matches([' ', '=', ':', '\t']);
            let zero = rest
                .split(|c: char| !c.is_ascii_alphanumeric())
                .next()
                .unwrap_or("");
            if !(prev("no")
                || prev("0")
                || zero == "0"
                || zero.eq_ignore_ascii_case("none")
                || zero.eq_ignore_ascii_case("false"))
            {
                if issue {
                    return "error";
                }
                warning = true;
            }
        }
        if (prev("permission") && is("denied"))
            || (prev("timed") && is("out"))
            || (prev("cannot")
                && (is("backup") || is("back") || is("restore") || is("read") || is("write")))
        {
            return "error";
        }
        warning |= is("retrying");
        previous = word;
    }
    if warning {
        return "warn";
    }
    let tagged = |tags: &[&str]| {
        tags.iter().any(|tag| {
            s.get(..tag.len())
                .is_some_and(|pre| pre.eq_ignore_ascii_case(tag))
                && s[tag.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric() && c != '_' && c != '.')
        })
    };
    if let Some(code) = s
        .strip_prefix("工作退出碼")
        .or_else(|| s.strip_prefix("工作退出码"))
        .or_else(|| s.strip_prefix("Exit code:"))
        .and_then(|x| {
            x.trim_start_matches(['：', ':', ' ', '\t'])
                .split_whitespace()
                .next()
        })
        .and_then(|x| x.parse::<i32>().ok())
    {
        return if matches!(code, 0 | 75 | 130 | 143) {
            "info"
        } else {
            "error"
        };
    }
    let marked = |word: &str| {
        s.match_indices(word).any(|(i, w)| {
            let suffix = &s[i + w.len()..];
            if let Some(count) = suffix.strip_prefix('=') {
                return count
                    .as_bytes()
                    .first()
                    .is_some_and(|v| matches!(v, b'1'..=b'9'));
            }
            suffix
                .chars()
                .next()
                .is_none_or(|c| c.is_whitespace() || "：:，,。！!（(".contains(c))
        })
    };
    if s.starts_with('⚠')
        || ["警告", "注意", "異常", "异常"].into_iter().any(marked)
        || s.contains("可能閃退")
        || s.contains("可能闪退")
        || s.contains("備份期間應用資料有變動")
        || s.contains("备份期间应用数据有变动")
        || s.contains("未驗證")
        || s.contains("未验证")
    {
        return "warn";
    }
    if tagged(&["FATAL", "[FATAL]"])
        || ["失敗", "失败", "錯誤", "错误"].into_iter().any(marked)
        || [
            "無法備份",
            "无法备份",
            "已停止備份",
            "已停止备份",
            "遠端串流已中斷",
            "远端串流已中断",
        ]
        .iter()
        .any(|word| s.contains(word))
    {
        return "error";
    }
    "info"
}

// Cache only counts, never log contents. Bind entries to the opened file, not
// its name, so a replaced recording cannot inherit another recording's result.
fn legacy_counts(file: File) -> io::Result<[u64; 2]> {
    use std::sync::Mutex;
    type Entry = ((u64, u64, u64, i64, i64), [u64; 2]);
    static CACHE: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());
    let m = file.metadata()?;
    let key = (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec());
    let cache = || CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((_, counts)) = cache().iter().find(|(k, _)| *k == key) {
        return Ok(*counts);
    }
    let mut counts = [0u64; 2];
    let mut reader = BufReader::new(file.take(CAP as u64));
    let mut raw = Vec::new();
    loop {
        raw.clear();
        if reader.read_until(b'\n', &mut raw)? == 0 {
            break;
        }
        let Ok(line) = std::str::from_utf8(&raw) else {
            continue;
        };
        if !line.contains("\"type\":\"progress\"") {
            let Ok(e) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            match level(e["text"].as_str().unwrap_or_default()) {
                "warn" => counts[0] += 1,
                "error" => counts[1] += 1,
                _ => {}
            }
        }
    }
    let mut cached = cache();
    cached.retain(|(k, _)| *k != key);
    if cached.len() >= 7 {
        cached.pop_front();
    }
    cached.push_back((key, counts));
    Ok(counts)
}

fn classify_legacy(event: &mut Value) {
    if event["type"] == "log" {
        event["level"] = level(event["text"].as_str().unwrap_or_default()).into();
    }
}
impl Replay {
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            ms: epoch(),
            head: vec![],
            tail: VecDeque::new(),
            size: 0,
            cut: false,
            partial: Vec::new(),

            last: String::new(),
            warn: 0,
            errors: 0,
        }
    }
    #[cfg(test)]
    pub(crate) fn recorded_logs(&self) -> String {
        self.head
            .split(|b| *b == b'\n')
            .filter(|line| !line.is_empty())
            .map(|line| {
                serde_json::from_slice::<Value>(line).unwrap()["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }
    fn dt(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn push(&mut self, e: Value) {
        let mut bytes = e.to_string().into_bytes();
        bytes.push(b'\n');
        if bytes.len() > 192 * 1024 {
            self.cut = true;
            return;
        }
        if self.head.len() + bytes.len() <= 7 * MIB && self.tail.is_empty() && !self.cut {
            self.head.extend(bytes);
            return;
        }
        self.size += bytes.len();
        self.tail.push_back(bytes);
        if self.size + self.head.len() > CAP {
            self.cut = true
        }
        while self.cut && self.size + self.head.len() + 512 > CAP {
            self.size -= self.tail.pop_front().unwrap().len()
        }
    }
    fn flush(&mut self) {
        if self.partial.is_empty() {
            return;
        }
        let text = String::from_utf8_lossy(&self.partial).into_owned();
        self.partial.clear();
        let lv = level(&text);
        self.warn += (lv == "warn") as u64;
        self.errors += (lv == "error") as u64;
        self.push(json!({"type":"log","dtMs":self.dt(),"text":text,"level":lv}))
    }
    pub(crate) fn log_bytes(&mut self, text: &[u8]) {
        for line in text.split_inclusive(|&b| b == b'\n') {
            self.partial.extend_from_slice(line);

            if line.ends_with(b"\n")
                || (self.partial.len() >= 96 * 1024
                    && std::str::from_utf8(&self.partial)
                        .err()
                        .is_none_or(|err| err.error_len().is_some()))
            {
                self.flush()
            }
        }
    }
    pub(crate) fn progress(&mut self, step: &str, snapshot: String) {
        let key = format!("{snapshot}\n{step}");
        if key == self.last {
            return;
        }
        self.last = key;
        let Ok(t) = serde_json::from_str::<Value>(&snapshot) else {
            return;
        };
        self.push(json!({"type":"progress","dtMs":self.dt(),"consoleFixed":true,"overallPct":t["pct"],"progress":step,"telemetry":t}))
    }
    fn commit(mut self, dir: &Path, status: &str, summary: &str) -> io::Result<()> {
        self.flush();
        let id = format!("{}-{}", self.ms, super::next_id()?);
        let duration = self.dt();
        let _lock = super::schedule_lock(dir)?;
        let store = Store::open(dir, true)?;
        if self.cut {
            let dt = self
                .tail
                .front()
                .and_then(|b| serde_json::from_slice::<Value>(b).ok())
                .and_then(|v| v["dtMs"].as_u64())
                .unwrap_or(duration);
            writeln!(
                self.head,
                "{}",
                json!({"type":"log","dtMs":dt,"level":"warn","text":"\n⚠ 紀錄超過容量上限，已省略中間內容。\n"})
            )?;
            self.warn += 1;
        }
        for line in self.tail {
            self.head.extend(line)
        }
        let row = json!({"levelVersion":4,"id":id,"startedAt":self.ms,"finishedAt":epoch(),"durationMs":duration,"status":status,"summary":summary,"bytes":self.head.len(),"truncated":self.cut,"warnCount":self.warn,"errorCount":self.errors});
        let saved = store
            .publish(&id, "replay", &self.head)
            .and_then(|_| store.publish(&id, "json", row.to_string().as_bytes()));
        if let Err(e) = store.records(Some(epoch())) {
            eprintln!("SCHEDULE_HISTORY_PRUNE_FAILED error={e}");
        }
        saved
    }
    pub(crate) fn finish(mut self, rc: i32, outcome: &str, summary: &str) -> io::Result<()> {
        let status = match (rc, outcome) {
            (75, _) => "skipped",
            (130 | 143, _) | (_, "cancelled") => "cancelled",
            (_, "partial") => "partial",
            (_, "failed") => "failed",
            (0, _) => "success",
            _ => "failed",
        };
        let text = if status == "partial" {
            "部分完成"
        } else if status == "cancelled" {
            "已取消"
        } else {
            summary
        };
        self.flush();
        if status == "success" {
            self.push(json!({"type":"progress","dtMs":self.dt(),"consoleFixed":true,"overallPct":100,"progress":"完成 100%","telemetry":{"pct":100,"kind":"done","app":"排程備份"}}));
        }
        self.commit(&root(), status, text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_levels_and_exit_codes() {
        for text in [
            "[pkg] 備份警告：重試",
            "請注意：USB 未掛載",
            "偵測到異常：IO",
            "[pkg] WARN retry",
            "Transfer warning: retrying",
            "QQ backup/restore may fail or lose chat history",
        ] {
            assert_eq!(level(text), "warn", "{text}");
        }
        for text in [
            "工作退出碼 1",
            "Exit code: 1",
            "工作退出码\t2",
            "[pkg] ERROR I/O",
            "失敗=1",
            "此應用無法備份",
            "Download failed (timeout)",
            "Cannot back up",
            "Google Maps Timeline backup failed; retry",
        ] {
            assert_eq!(level(text), "error", "{text}");
        }
        for text in [
            "工作退出碼：0",
            "工作退出碼：130",
            "Exit code: 130",
            "失敗=0 警告=0",
            "error.apk",
            "No errors. 0 warnings",
            "Failed=0 warnings: 0",
            "警告設定",
        ] {
            assert_eq!(level(text), "info", "{text}");
        }
    }
    #[test]
    fn legacy_palette_is_not_severity() -> io::Result<()> {
        let dir = std::env::temp_dir().join(super::super::next_id()?);
        fs::create_dir(&dir)?;
        let mut r = Replay::new();
        let text = "\x1b[38;5;220m base.apk 5 MB\x1b[0m\n\x1b[38;5;197m 跳過備份所有數據\n事件驅動守護已啟用（失敗才瞬殺）\n本輪項目：失敗=0 未完成=0\n包含keystore 恢復可能閃退\n備份失敗：IO\n";
        for byte in text.as_bytes() {
            r.log_bytes(&[*byte]);
        }
        assert_eq!(r.recorded_logs(), text);
        assert_eq!((r.warn, r.errors), (1, 1));
        r.commit(&dir, "partial", "部分完成")?;
        let store = Store::open(&dir, false)?;
        let mut row = store.records(None)?.remove(0);
        let id = row["id"].as_str().unwrap().to_owned();
        row.as_object_mut().unwrap().remove("levelVersion");
        row["warnCount"] = 142.into();
        row["errorCount"] = 6.into();
        fs::write(store.dir().join(format!("{id}.json")), row.to_string())?;
        let path = store.dir().join(format!("{id}.replay"));
        let legacy = fs::read_to_string(&path)?
            .replace("\"info\"", "\"warn\"")
            .replace("\"error\"", "\"info\"");
        let legacy = format!("{{malformed\n{legacy}");
        fs::write(&path, &legacy)?;
        let corrected = store.records(None)?.remove(0);
        assert_eq!(corrected["warnCount"], 1);
        assert_eq!(corrected["errorCount"], 1);
        let page = store.page(&format!("id={id}&filter=errors"))?;
        assert_eq!(page["status"], "partial");
        assert_eq!(page["events"].as_array().unwrap().len(), 2);
        assert_eq!(fs::read_to_string(&path)?, legacy);
        let damaged = [b"{broken\n\xff\n".as_slice(), legacy.as_bytes()].concat();
        fs::write(&path, &damaged)?;
        assert_eq!(store.records(None)?[0]["errorCount"], 1);
        let page = store.page(&format!("id={id}&filter=errors"))?;
        assert_eq!(page["events"].as_array().unwrap().len(), 2);
        assert_eq!(page["next"], damaged.len());
        assert_eq!(fs::read(&path)?, damaged);
        fs::write(&path, legacy.replace("備份失敗：IO", "備份完成"))?;
        assert_eq!(store.records(None)?[0]["errorCount"], 0);
        fs::remove_dir_all(dir)
    }
    #[test]
    fn replay_limits_and_filters() -> io::Result<()> {
        let dir = std::env::temp_dir().join(super::super::next_id()?);
        fs::create_dir(&dir)?;
        let mut r = Replay::new();
        r.log_bytes("\x1b[32m開始\x1b[0m\n".as_bytes());
        r.progress("打包", r#"{"pct":15,"speed":"50 MB/s"}"#.into());
        let line = "a".repeat(4096) + "\n";
        for _ in 0..2700 {
            r.log_bytes(line.as_bytes())
        }
        r.log_bytes("ERROR failed\n警告！\n".as_bytes());
        r.commit(&dir, "partial", "部分完成")?;
        let store = Store::open(&dir, false)?;
        let list = store.records(None)?;
        let id = list[0]["id"].as_str().unwrap();
        assert_eq!(list[0]["truncated"], true);
        assert!(list[0]["bytes"].as_u64().unwrap() <= CAP as u64);
        let p = store.page(&format!("id={id}&limit=1"))?;
        assert_eq!(p["events"][0]["text"], "\x1b[32m開始\x1b[0m\n");
        let p = store.page(&format!("id={id}&offset={}&limit=1", p["next"]))?;
        assert_eq!(p["events"][0]["overallPct"], 15);
        let logs = store.page(&format!("id={id}&filter=logs&limit=2"))?;
        assert_eq!(logs["events"][1]["text"], line);
        assert!(logs["events"][0].get("level").is_none());
        assert!(store.page(&format!("id={id}&filter=unknown")).is_err());
        let mut n = 0;
        let mut offset = 0;
        loop {
            let page = store.page(&format!("id={id}&offset={offset}&filter=errors"))?;
            n += page["events"].as_array().unwrap().len();
            if page["done"] == true {
                break;
            }
            offset = page["next"].as_u64().unwrap()
        }
        assert_eq!(n, 3);
        let last = store.page(&format!("id={id}&filter=errors&offset=0"))?;
        assert!(last["next"].as_u64().unwrap() > 0);
        let link = store.dir().join(format!("{id}.replay"));
        fs::remove_file(&link)?;
        std::os::unix::fs::symlink("/dev/null", &link)?;
        assert!(store.page(&format!("id={id}")).is_err());
        for bad in ["../x", "%2e%2e%2f", "1-../a", "/etc/passwd", "x&limit=1"] {
            assert!(store.page(&format!("id={bad}")).is_err())
        }
        assert!(store.page(&format!("id={id}&offset=1")).is_err());
        fs::remove_dir_all(dir)
    }
    #[test]
    fn age_count_and_bytes() -> io::Result<()> {
        let dir = std::env::temp_dir().join(super::super::next_id()?);
        fs::create_dir(&dir)?;
        let now = epoch();
        for i in 1..=9 {
            let mut r = Replay::new();
            r.ms = now - i;
            r.commit(&dir, "success", "ok")?
        }
        let store = Store::open(&dir, false)?;
        let list = store.records(None)?;
        assert_eq!(list.len(), 7);
        assert_eq!(list[6]["startedAt"], now - 7);
        for row in &list {
            let id = row["id"].as_str().unwrap();
            OpenOptions::new()
                .write(true)
                .open(store.dir().join(format!("{id}.replay")))?
                .set_len(CAP as u64)?;
        }
        assert_eq!(store.records(Some(now))?.len(), 6);
        assert_eq!(fs::read_dir(store.dir())?.count(), 12);
        assert!(store.records(Some(now + AGE + 1))?.is_empty());
        assert_eq!(fs::read_dir(store.dir())?.count(), 0);
        fs::remove_dir_all(dir)
    }
}
