//! Reduce typed AppState attempts in queue order. A malformed or lost reply
//! supersedes prior success for that attempt, without losing an SSAID write.
use super::{read, save, suffix, Path};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{self, ErrorKind};

#[derive(Default)]
struct Totals {
    ok: usize,
    vendor: usize,
    warn: usize,
    failed: usize,
    power: usize,
    ids: [usize; 4],
}
impl Totals {
    fn state(&self) -> &'static str {
        if self.failed > 0 {
            "failed"
        } else if self.warn + self.vendor > 0 {
            "partial"
        } else {
            "ok"
        }
    }
    fn code(&self, kind: &str) -> i32 {
        if self.failed > 0 || (kind == "restore" && self.warn > 0) {
            1
        } else if self.warn > 0 {
            60
        } else if self.vendor > 0 {
            61
        } else {
            0
        }
    }
    fn summary(&self, kind: &str, code: i32) -> String {
        let [changed, same, bad, checked] = self.ids;
        let n = self.ok + self.vendor + self.warn + self.failed;
        format!("SBRESULT\t1\tappstate-{kind}\t{}\t{code}\t{n}\t{}\t{}\t{}\t{}\t{changed}\t{same}\t{bad}\t{checked}\n",
            self.state(),self.ok,self.vendor,self.warn,self.failed)
    }
}

fn field(v: &Value) -> String {
    let s = match v {
        Value::Null => return String::new(),
        Value::String(s) => s,
        _ => return v.to_string(),
    };
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
}

fn shared_only(row: &Value) -> bool {
    if row["result"]["name"] != "PARTIAL"
        || row
            .get("errors")
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
    {
        return false;
    }
    let mut seen = false;
    for item in row["items"].as_array().into_iter().flatten() {
        if item["result"]["name"] == "PARTIAL"
            && item["category"] == "uidScope"
            && item["action"] == "skipped_shared_uid"
        {
            seen = true;
        } else if item["result"]["name"] != "OK" {
            return false;
        }
    }
    seen
}

fn action(item: &Value) -> (&'static str, usize) {
    if item["result"]["name"] == "OK" {
        match item["action"].as_str() {
            Some("restored") => return ("restored", 0),
            Some("same") => return ("same", 1),
            Some("checked") => return ("checked", 3),
            _ => {}
        }
    }
    ("failed", 2)
}

#[derive(Default)]
struct Output {
    counts: Totals,
    rows: String,
    issues: String,
    ssaid: String,
}

impl Output {
    // Recompute markers from typed rows before committing any retry history.
    fn accept(&mut self, kind: &str, pkg: &str, row: &Value) -> Option<()> {
        let verify = kind == "verify";
        let name = row["result"]["name"].as_str()?;
        let vendor = verify && name == "VERIFY_VENDOR_CONSTRAINED";
        let t = &mut self.counts;
        if name == "OK" {
            t.ok += 1;
        } else {
            if !verify && !shared_only(row) {
                t.power += 1;
            }
            if vendor {
                t.vendor += 1;
            } else if name == "VERIFY_MISMATCH" || (!verify && name == "PARTIAL") {
                t.warn += 1;
            } else {
                t.failed += 1;
            }
            let label = if vendor {
                "VERIFY_VENDOR"
            } else if verify {
                "VERIFY"
            } else {
                "RESTORE"
            };
            self.issues.push_str(&format!(
                "{label}\t{pkg}\t{}\t{}\n",
                field(&row["result"]["name"]),
                field(&row["result"]["message"])
            ));
        }
        if verify {
            if let Some(v) = row.get("ssaidVerification") {
                t.ids[if v["status"] == "ok" { 1 } else { 2 }] += 1;
            }
        } else if let Some(items) = row.get("items") {
            for item in items.as_array()? {
                if !item.is_object() {
                    return None;
                }
                if item["category"] != "ssaid" {
                    continue;
                }
                let (status, i) = action(item);
                t.ids[i] += 1;
                let dash = |v: &Value| {
                    if v.is_null() || v == "" {
                        "-".to_owned()
                    } else {
                        field(v)
                    }
                };
                self.ssaid.push_str(&format!(
                    "{status}\t{pkg}\t{}\t{}\t{}\n",
                    dash(&item["expected"]),
                    dash(&item["actual"]),
                    field(&item["result"]["message"])
                ));
            }
        }
        Some(())
    }

    fn publish(self, dir: &Path, kind: &str) -> io::Result<()> {
        let p = dir.join(format!("final.{kind}"));
        save(&p, self.rows)?;
        save(&suffix(&p, ".issues"), self.issues)?;
        save(&suffix(&p, ".ssaid"), self.ssaid)?;
        save(&suffix(&p, ".power"), format!("{}\n", self.counts.power))?;
        save(
            &suffix(&p, ".summary"),
            self.counts.summary(kind, self.counts.code(kind)),
        )
    }
}

fn attempt(
    path: &Path,
    kind: &str,
    requested: &HashMap<&str, usize>,
    user: u64,
) -> Option<HashMap<usize, Value>> {
    let marker = read(&suffix(path, ".summary")).ok()?;
    let code = marker.split('\t').nth(4)?.parse::<i32>().ok()?;
    let data = read(path).ok()?;
    let mut result = HashMap::with_capacity(requested.len());
    let mut check = Output::default();
    let mut complete = false;
    for line in data.lines().filter(|l| !l.trim().is_empty()) {
        if complete {
            return None;
        }
        let row: Value = serde_json::from_str(line).ok()?;
        if row["recordType"] == "summary" {
            if row["command"] != format!("{kind}AppStateBatch")
                || row["schemaVersion"] != 2
                || row["total"] != requested.len()
            {
                return None;
            }
            complete = true;
            continue;
        }
        let pkg = row["packageName"].as_str()?;
        let id = *requested.get(pkg)?;
        if row["recordType"] != kind || row.get("userId").is_some_and(|v| v.as_u64() != Some(user))
        {
            return None;
        }
        check.accept(kind, pkg, &row)?;
        if result.insert(id, row).is_some() {
            return None;
        }
    }
    if !complete
        || result.len() != requested.len()
        || marker.trim() != check.counts.summary(kind, code).trim()
    {
        return None;
    }
    Some(result)
}

fn failure(kind: &str, pkg: &str, reason: &str) -> Value {
    json!({"recordType":kind,"packageName":pkg,"result":{"name":"INTERNAL_ERROR","message":reason}})
}

#[derive(Default)]
struct Entry {
    pkg: String,
    result: [Option<Value>; 2],
    history: Option<Value>,
}
impl Entry {
    fn replace(&mut self, slot: usize, mut row: Value) {
        if slot == 0 {
            if let Some(items) = row.get_mut("items").and_then(Value::as_array_mut) {
                for item in items {
                    if item["category"] != "ssaid" {
                        continue;
                    }
                    if item["action"] == "same"
                        && self.history.as_ref().is_some_and(|old| {
                            old["action"] == "restored" && old["actual"] == item["actual"]
                        })
                    {
                        item["action"] = json!("restored");
                    }
                    self.history = Some(item.clone());
                }
            }
        }
        self.result[slot] = Some(row);
    }
    fn append(self, outputs: &mut [Output; 2]) -> Option<()> {
        for (slot, (kind, row)) in ["restore", "verify"]
            .into_iter()
            .zip(self.result)
            .enumerate()
        {
            let mut row = row.unwrap_or_else(|| failure(kind, &self.pkg, "not_attempted"));
            if slot == 0 && row.get("items").is_none() {
                if let Some(h) = &self.history {
                    row["items"] = json!([h]);
                }
            }
            let out = &mut outputs[slot];
            out.accept(kind, &self.pkg, &row)?;
            out.rows.push_str(&row.to_string());
            out.rows.push('\n');
        }
        Some(())
    }
}

fn collect(dir: &Path, manifest: &str, rows: &[&str], user: u64) -> Option<[Output; 2]> {
    let mut lines = manifest.lines();
    if rows.is_empty() || lines.next()? != dir.join("queue").to_str()? {
        return None;
    }
    // The producer copies exact queue lines to each input. Match by raw bytes,
    // not only the package name; no second parse of large permission snapshots.
    let mut lookup = HashMap::with_capacity(rows.len());
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(rows.len());
    for (id, &raw) in rows.iter().enumerate() {
        let info: Value = serde_json::from_str(raw).ok()?;
        let pkg = info["packageName"].as_str()?;
        if !pkg
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_'))
            || !seen.insert(pkg.to_owned())
        {
            return None;
        }
        entries.push(Entry {
            pkg: pkg.to_owned(),
            ..Entry::default()
        });
        lookup.insert(raw, id);
    }
    let mut previous = String::new();
    let mut ids = Vec::new();
    for line in lines {
        let fields: Vec<_> = line.split('\t').collect();
        let [kind, input, output, rc] = fields.as_slice() else {
            return None;
        };
        let slot = match *kind {
            "restore" => 0,
            "verify" => 1,
            _ => return None,
        };
        rc.parse::<u8>().ok()?;
        let key = input.strip_prefix(dir.join("chunk_").to_str()?)?;
        if !key
            .split('.')
            .all(|k| !k.is_empty() && k.bytes().all(|b| b.is_ascii_digit()))
        {
            return None;
        }
        let path = dir.join(format!("{kind}_{key}"));
        if *output != path.to_str()? {
            return None;
        }
        if previous != *input {
            ids.clear();
            for raw in read(Path::new(input)).ok()?.lines() {
                ids.push(*lookup.get(raw)?);
            }
            previous = (*input).to_owned();
        }
        let requested: HashMap<_, _> = ids.iter().map(|&i| (entries[i].pkg.as_str(), i)).collect();
        if ids.is_empty() || requested.len() != ids.len() {
            return None;
        }
        let mut valid = attempt(&path, kind, &requested, user).unwrap_or_default();
        for &i in &ids {
            let entry = &mut entries[i];
            let row = valid
                .remove(&i)
                .unwrap_or_else(|| failure(kind, &entry.pkg, "transport_or_protocol_failure"));
            entry.replace(slot, row);
        }
    }
    let mut outputs = [Output::default(), Output::default()];
    for entry in entries {
        entry.append(&mut outputs)?;
    }
    Some(outputs)
}

pub(super) fn reduce(dir: &Path, manifest: &str, rows: &[&str], user: u64) -> io::Result<()> {
    let [restore, verify] = collect(dir, manifest, rows, user).ok_or(ErrorKind::InvalidData)?;
    let state = match (restore.counts.state(), verify.counts.state()) {
        ("failed", _) | (_, "failed") => "failed",
        ("ok", "ok") => "ok",
        _ => "partial",
    };
    for ext in ["restore.summary", "verify.summary", "receipt"] {
        if dir.join(format!("final.{ext}")).try_exists()? {
            return Err(ErrorKind::AlreadyExists.into());
        }
    }
    restore.publish(dir, "restore")?;
    verify.publish(dir, "verify")?;
    save(
        &dir.join("final.receipt"),
        format!("SBRESULT\t1\tappstate-run\t{state}\t{}\n", rows.len()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dex_wire_fixture() {
        let totals = Totals { ok: 1, vendor: 2, warn: 3, failed: 4,
            ids: [5, 6, 7, 8], ..Default::default() };
        assert_eq!(totals.summary("verify", 1),
            "SBRESULT\t1\tappstate-verify\tfailed\t1\t10\t1\t2\t3\t4\t5\t6\t7\t8\n");
    }

    #[test]
    fn shared_partial_and_vendor_preserve_power_and_diagnostics() {
        let mut out = Output::default();
        let mut row = json!({"result":{"name":"PARTIAL","message":"a\tb\n\\"},"items":[
        {"result":{"name":"PARTIAL"},"category":"uidScope","action":"skipped_shared_uid"}]});
        out.accept("restore", "a", &row).unwrap();
        assert_eq!(out.counts.power, 0);
        assert_eq!(out.issues, "RESTORE\ta\tPARTIAL\ta\\tb\\n\\\\\n");
        assert_eq!(out.counts.code("restore"), 1);
        row["errors"] = json!([{}]);
        out.accept("restore", "a", &row).unwrap();
        assert_eq!(out.counts.power, 1);
        let mut out = Output::default();
        out.accept(
            "verify",
            "a",
            &json!({"result":{"name":"VERIFY_VENDOR_CONSTRAINED"}}),
        )
        .unwrap();
        assert_eq!(out.counts.code("verify"), 61);
        assert_eq!(
            out.issues,
            "VERIFY_VENDOR\ta\tVERIFY_VENDOR_CONSTRAINED\t\n"
        );
        out.accept(
            "verify",
            "b",
            &json!({"result":{"name":"VERIFY_MISMATCH"},"ssaidVerification":{"status":"failed"}}),
        )
        .unwrap();
        assert_eq!(out.counts.code("verify"), 60);
        assert_eq!(
            out.counts.summary("verify", 60),
            "SBRESULT\t1\tappstate-verify\tpartial\t60\t2\t0\t1\t1\t0\t0\t0\t1\t0\n"
        );
    }

    #[test]
    fn retry_history_and_transport_failure() {
        let mut entry = Entry {
            pkg: "a".to_owned(),
            ..Entry::default()
        };
        let mut row = json!({"result":{"name":"OK"},"items":[{"category":"ssaid","actual":"abcdef","action":"restored","result":{"name":"OK"}}]});
        entry.replace(0, row.clone());
        row["items"][0]["action"] = json!("same");
        entry.replace(0, row);
        assert_eq!(
            entry.result[0].as_ref().unwrap()["items"][0]["action"],
            "restored"
        );
        entry.replace(0, failure("restore", "a", "transport_or_protocol_failure"));
        let mut out = [Output::default(), Output::default()];
        entry.append(&mut out).unwrap();
        assert_eq!(out[0].ssaid, "restored\ta\t-\tabcdef\t\n");
        assert_eq!(out[0].counts.power, 1);
        assert_eq!(out[0].counts.failed, 1);
        assert!(out[1].issues.contains("not_attempted"));
    }

    #[test]
    fn success_only_preserves_order_and_rejects_wrong_summary() {
        let dir = std::env::temp_dir().join(format!("reduce-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let rows = [
            r#"{"packageName":"test.a","userId":10}"#,
            r#"{"packageName":"test.b","userId":10}"#,
        ];
        let mut req = format!("{}\n", dir.join("queue").display());
        for (key, pkgs) in [("1", vec!["test.b", "test.a"]), ("1.1", vec!["test.a"])] {
            let input = dir.join(format!("chunk_{key}"));
            save(&input, rows[..pkgs.len()].join("\n")).unwrap();
            for kind in ["restore", "verify"] {
                let p = dir.join(format!("{kind}_{key}"));
                req.push_str(&format!(
                    "{kind}\t{}\t{}\t0\n",
                    input.display(),
                    p.display()
                ));
                let mut data = String::new();
                for pkg in &pkgs {
                    let row = json!({"recordType":kind,"packageName":pkg,"userId":0,"items":[],
                    "result":{"name":"OK","code":0},"schemaVersion":2});
                    data.push_str(&format!("{row}\n"));
                }
                let end = json!({"recordType":"summary","schemaVersion":2,"total":pkgs.len(),
                "command":format!("{kind}AppStateBatch")});
                save(&p, format!("{data}{end}\n")).unwrap();
                save(
                    &suffix(&p, ".summary"),
                    Totals {
                        ok: pkgs.len(),
                        ..Totals::default()
                    }
                    .summary(kind, 0),
                )
                .unwrap();
            }
        }
        assert!(collect(&dir, &(req.clone() + "retry\n"), &rows, 0).is_none());
        assert_eq!(collect(&dir, &req, &rows, 10).unwrap()[0].counts.failed, 2);
        let marker = dir.join("verify_1.1.summary");
        let good = read(&marker).unwrap();
        save(&marker, "bad").unwrap();
        let bad = collect(&dir, &req, &rows, 0).unwrap();
        assert_eq!(bad[1].counts.failed, 1);
        assert_eq!(bad[1].counts.ok, 1);
        assert!(bad[1]
            .issues
            .contains("test.a\tINTERNAL_ERROR\ttransport_or_protocol_failure"));
        assert!(!dir.join("final.receipt").exists());
        save(&marker, good).unwrap();
        reduce(&dir, &req, &rows, 0).unwrap();
        assert_eq!(
            read(&dir.join("final.receipt")).unwrap(),
            "SBRESULT\t1\tappstate-run\tok\t2\n"
        );
        assert!(read(&dir.join("final.verify"))
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .contains("test.a"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
#[ignore = "requires isolated on-device batch evidence"]
fn compare_prior_batch() {
    let dir = Path::new("evidence");
    let queue = read(&dir.join("chunk_1")).unwrap();
    let rows: Vec<_> = queue.lines().collect();
    let request="evidence/queue\nrestore\tevidence/chunk_1\tevidence/restore_1\t0\nverify\tevidence/chunk_1\tevidence/verify_1\t0\n";
    reduce(dir, request, &rows, 0).unwrap();
    assert_eq!(
        read(&dir.join("final.receipt")).unwrap(),
        format!("SBRESULT\t1\tappstate-run\tok\t{}\n", rows.len())
    );
    println!("REDUCED {}", rows.len());
}
