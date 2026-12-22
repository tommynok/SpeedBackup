//! Decision rules shared by the Android guard and host receipt tests.
use std::io::{Error, ErrorKind, Result};
fn invalid() -> Error {
    ErrorKind::InvalidData.into()
}
fn check(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(invalid())
    }
}

pub(crate) fn operation_result(data: &str, op: &str, state: &str) -> Result<Vec<String>> {
    let needle = format!("\t{op}\t");
    let mut rows = data
        .split('\n')
        .filter(|s| s.starts_with("SBRESULT\t") && s.contains(&needle));
    let fields: Vec<_> = rows.next().ok_or_else(invalid)?.split('\t').collect();
    check(rows.next().is_none() && fields.len() == 15 && fields.iter().all(|s| !s.is_empty()))?;
    check(
        fields[1] == "1"
            && fields[2] == op
            && fields[3] == state
            && matches!(
                (state, fields[4]),
                ("ok" | "skipped", "0") | ("failed", "1")
            ),
    )?;
    if state == "skipped" {
        check(matches!(op, "cgroup-start" | "cgroup-refresh") && fields[9] == "0")?;
    }
    for i in [5, 6, 7, 8, 9, 10, 13] {
        let v = fields[i];
        check(v == "-" || v.parse::<i32>().is_ok_and(|n| n >= 0 && n.to_string() == v))?;
    }
    check(
        fields[11..13]
            .iter()
            .all(|v| matches!(*v, "true" | "false" | "-")),
    )?;
    check(
        fields[14]
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-')),
    )?;
    Ok(fields[5..].iter().map(|s| s.to_string()).collect())
}

#[derive(Debug, PartialEq)]
pub(crate) enum Start {
    Active(String),
    Idle(String),
    Skipped,
    Recovery(String),
}

pub(crate) fn start(code: u8, data: &str, backup: bool) -> Result<Start> {
    for state in ["ok", "skipped", "failed"] {
        let Ok(fields) = operation_result(data, "cgroup-start", state) else {
            continue;
        };
        let token = &fields[0];
        if state == "skipped" && token == "-" && code == 0 {
            return Ok(Start::Skipped);
        }
        check(token.parse::<u32>().is_ok_and(|v| v > 0))?;
        return Ok(if code != 0 || state == "failed" {
            Start::Recovery(token.clone())
        } else if state == "skipped" && backup {
            Start::Idle(token.clone())
        } else {
            Start::Active(token.clone())
        });
    }
    Err(invalid())
}

pub(crate) fn release(
    token: &str,
    user: &str,
    pkg: &str,
    backup: bool,
    mut exchange: impl FnMut(&str, &[&str]) -> Result<(u8, String)>,
    observe: impl FnOnce(&str),
) -> Result<()> {
    check(
        token
            .parse::<i32>()
            .is_ok_and(|n| n > 0 && n.to_string() == token),
    )?;
    check(
        user.parse::<u32>().is_ok()
            && !pkg.is_empty()
            && pkg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"._".contains(&b)),
    )?;
    // A failed frame may already have thawed the target. Leave the token
    // for recovery, never issue a second mutation on an uncertain receipt.
    let result = exchange("cgroupFreezeStop", &[token, user, pkg]);
    observe(if backup { "any" } else { "thawed" });
    let (code, body) = result?;
    check(code == 0)?;
    let row = operation_result(&body, "cgroup-stop", "ok")?;
    check(row[0] == token && row[6] == "true" && row[7] == "true")
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stop(token: &str) -> String {
        format!("SBRESULT\t1\tcgroup-stop\tok\t0\t{token}\t-\t-\t-\t-\t-\ttrue\ttrue\t-\t-\n")
    }
    #[test]
    fn backup_release() {
        for (policy, want, n) in [
            ("ok", true, 1),
            ("fail", false, 1),
            ("wrong", false, 1),
            ("partial", false, 1),
            ("duplicate", false, 1),
        ] {
            let mut count = 0;
            let mut seen = Vec::new();
            let result = release(
                "41",
                "0",
                "com.fixture",
                true,
                |cmd, args| {
                    count += 1;
                    assert_eq!(cmd, "cgroupFreezeStop");
                    assert_eq!(args, ["41", "0", "com.fixture"]);
                    if policy == "fail" {
                        return Err(invalid());
                    }
                    Ok((
                        0,
                        match policy {
                            "wrong" => stop("99"),
                            "partial" => stop("41").replace("true\ttrue", "true\tfalse"),
                            "duplicate" => stop("41") + &stop("41"),
                            _ => stop("41"),
                        },
                    ))
                },
                |e| seen.push(e.to_owned()),
            );
            assert_eq!(result.is_ok(), want, "{policy}");
            assert_eq!(count, n);
            assert_eq!(seen, ["any"]);
        }
    }
    #[test]
    fn uncertain_stop_retains_token_without_broad_thaw() {
        for backup in [true, false] {
            let mut count = 0;
            let result = release(
                "41", "0", "com.fixture", backup,
                |cmd, _| {
                    count += 1;
                    assert_eq!(cmd, "cgroupFreezeStop");
                    Ok((1, String::new()))
                },
                |s| assert_eq!(s, if backup { "any" } else { "thawed" }),
            );
            assert!(result.is_err());
            assert_eq!(count, 1);
        }
    }
    #[test]
    fn start_ownership() {
        let raw = "SBRESULT\t1\tcgroup-start\tskipped\t0\t41\t0\t0\t0\t0\t-\t-\t-\t-\t-\n";
        assert_eq!(start(0, raw, true).ok(), Some(Start::Idle("41".into())));
        assert_eq!(start(0, raw, false).ok(), Some(Start::Active("41".into())));
        assert_eq!(
            start(0, &raw.replace("41", "-"), true).ok(),
            Some(Start::Skipped)
        );
        assert_eq!(
            start(1, &raw.replace("skipped\t0", "failed\t1"), true).ok(),
            Some(Start::Recovery("41".into()))
        );
        assert!(start(0, &raw.replace("41", "0"), true).is_err());
        assert!(start(0, &raw.repeat(2), true).is_err());
    }
}
