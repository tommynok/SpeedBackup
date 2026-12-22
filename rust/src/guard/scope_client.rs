//! Exact freezer receipts. Only an explicit pre-mutation BUSY can repeat BEGIN.
use std::io::{self, ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::fd::AsRawFd;
use std::os::unix::{
    fs::{FileTypeExt, MetadataExt},
    net::UnixStream,
};
use std::path::Path;
use std::time::{Duration, Instant};

const BACKOFF: [u64; 6] = [2, 4, 8, 16, 32, 64];
const QUERY: &[u8] = b"SESSION_V1 LEASES\n.\n";
const TIMEOUT: Duration = Duration::from_secs(8);
type Peer = (u64, u64, i32);

#[cfg(test)]
pub(crate) fn socket() -> io::Result<String> {
    let run = std::env::var("SPEEDBACKUP_RUN_TMPDIR").map_err(|_| ErrorKind::InvalidInput)?;
    let path = std::env::var("SPEEDBACKUP_CGROUP_FREEZER_SOCKET").map_err(|_| ErrorKind::InvalidInput)?;
    if !Path::new(&run).is_absolute() || path != format!("{run}/cg.sock") {
        return Err(ErrorKind::InvalidInput.into());
    }
    let meta = std::fs::symlink_metadata(run)?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    Ok(path)
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|v| !v.is_zero())
        .ok_or_else(|| ErrorKind::TimedOut.into())
}

fn identity(path: &str) -> io::Result<Option<(u64, u64)>> {
    if !Path::new(path).is_absolute() || path.as_bytes().contains(&0) || path.len() >= 108 {
        return Err(ErrorKind::InvalidInput.into());
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.file_type().is_socket() && m.uid() == 0 && m.mode() & 0o077 == 0 => {
            Ok(Some((m.dev(), m.ino())))
        }
        Ok(_) => Err(ErrorKind::PermissionDenied.into()),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn exchange(mut stream: UnixStream, frame: &[u8], deadline: Instant) -> io::Result<Vec<u8>> {
    stream.set_write_timeout(Some(remaining(deadline)?))?;
    // cgfreezer reads one command from each connection. A short write
    // cannot safely be completed by another write or a second connection.
    if stream.write(frame)? != frame.len() {
        return Err(ErrorKind::WriteZero.into());
    }
    stream.shutdown(Shutdown::Write)?;
    let mut buf = [0u8; 96];
    let mut used = 0;
    loop {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let n = stream.read(&mut buf[used..])?;
        if n == 0 {
            if used == 0 {
                return Err(ErrorKind::UnexpectedEof.into());
            }
            return Ok(buf[..used].to_vec());
        }
        used += n;
        if used == buf.len() {
            return Err(ErrorKind::InvalidData.into());
        }
    }
}

fn request(
    path: &str,
    frame: &[u8],
    peer: &mut Option<Peer>,
    deadline: Instant,
) -> io::Result<Vec<u8>> {
    // Startup recovery checks the journal again after joining the core.
    // Only the read-only query may use the old pre-send fallback then.
    if crate::cgfreezer::local_core::installed()
        && (frame != QUERY || crate::cgfreezer::local_core::live()) {
        return crate::cgfreezer::local_core::call(path,frame,deadline)
    }
    let before = identity(path)?;
    let timeout = remaining(deadline)?.min(Duration::from_secs(2));
    let stream = match crate::unixsock::connect_unix_socket_timeout(path, Some(timeout)) {
        Ok(s) => s,
        Err(e)
            if frame == QUERY
                && matches!(e.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused) =>
        {
            // A stale socket or absent daemon is recoverable only for this
            // fixed, read-only operation. No byte has been sent.
            if identity(path)? != before {
                return Err(ErrorKind::PermissionDenied.into());
            }
            return Ok(crate::cgfreezer::standalone_leases(path).into_bytes());
        }
        Err(e) => return Err(e),
    };
    let (dev, ino) = before.ok_or(ErrorKind::PermissionDenied)?;
    let pid =
        crate::cgfreezer::root_peer_pid(stream.as_raw_fd()).ok_or(ErrorKind::PermissionDenied)?;
    let connected = (dev, ino, pid);
    if peer.is_some_and(|p| p != connected) || identity(path)? != before {
        return Err(ErrorKind::PermissionDenied.into());
    }
    *peer = Some(connected);
    exchange(stream, frame, deadline)
}

fn admit(
    parent: bool,
    mut call: impl FnMut() -> io::Result<Vec<u8>>,
    mut wait: impl FnMut(u64) -> io::Result<()>,
) -> io::Result<String> {
    let mut delays = BACKOFF.into_iter();
    loop {
        match call()?.as_slice() {
            b"CGFREEZER_SCOPE result=LEAF\n" => return Ok("LEAF".into()),
            b"CGFREEZER_SCOPE result=PARENT\n" if parent => return Ok("PARENT".into()),
            b"CGFREEZER_SCOPE result=BUSY\n" => wait(delays.next().ok_or(ErrorKind::WouldBlock)?)?,
            _ => return Err(ErrorKind::InvalidData.into()),
        }
    }
}

fn target(user: i32, pkg: &str, token: i32) -> io::Result<()> {
    if user < 0
        || token <= 0
        || !(3..=128).contains(&pkg.len())
        || !pkg.contains('.')
        || !pkg
            .split('.')
            .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_'))
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    Ok(())
}

pub(crate) fn begin(
    path: &str,
    user: i32,
    pkg: &str,
    uid: i32,
    token: i32,
    policy: &str,
) -> io::Result<String> {
    target(user, pkg, token)?;
    let parent = matches!(
        policy,
        "exclusive" | "exclusive-backup" | "exclusive-respawn"
    );
    if (!parent && !matches!(policy, "opaque" | "leaf"))
        || (uid != -1 && (uid < 0 || uid / 100000 != user))
        || (parent && !(10000..=19999).contains(&(uid % 100000)))
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let frame = format!("SCOPE_BEGIN {user} {pkg} {uid} {token} {policy}\n");
    let mut peer = None;
    let deadline = Instant::now() + TIMEOUT;
    admit(
        parent,
        || request(path, frame.as_bytes(), &mut peer, deadline),
        |ms| {
            let delay = Duration::from_millis(ms);
            if remaining(deadline)? <= delay {
                return Err(ErrorKind::TimedOut.into());
            }
            std::thread::sleep(delay);
            Ok(())
        },
    )
}

pub(crate) fn end(path: &str, user: i32, pkg: &str, token: i32) -> io::Result<()> {
    target(user, pkg, token)?;
    let frame = format!("SCOPE_END {user} {pkg} -1 {token}\n");
    match request(path, frame.as_bytes(), &mut None, Instant::now() + TIMEOUT)?.as_slice() {
        b"CGFREEZER_SCOPE result=RELEASED\n" => Ok(()),
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

pub(crate) fn leases(path: &str) -> io::Result<bool> {
    match request(
        path,
        QUERY,
        &mut None,
        Instant::now() + Duration::from_secs(5),
    )?
    .as_slice()
    {
        b"SESSION_OK\ntrue\nSESSION_END\n" => Ok(true),
        b"SESSION_OK\nfalse\nSESSION_END\n" => Ok(false),
        _ => Err(ErrorKind::InvalidData.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_busy_retries() {
        let mut waits = Vec::new();
        let mut calls = 0;
        let r = admit(
            true,
            || {
                calls += 1;
                Ok(if calls < 7 {
                    b"CGFREEZER_SCOPE result=BUSY\n".to_vec()
                } else {
                    b"CGFREEZER_SCOPE result=PARENT\n".to_vec()
                })
            },
            |d| {
                waits.push(d);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(r, "PARENT");
        assert_eq!(waits, BACKOFF);
        let mut count = 0;
        assert_eq!(
            admit(
                true,
                || {
                    count += 1;
                    Ok(b"CGFREEZER_SCOPE result=BUSY\n".to_vec())
                },
                |_| Ok(())
            )
            .unwrap_err()
            .kind(),
            ErrorKind::WouldBlock
        );
        assert_eq!(count, 7);
        for raw in [
            "",
            "CGFREEZER_SCOPE result=BUSY",
            "CGFREEZER_SCOPE result=BUSY\n\n",
            "CGFREEZER_SCOPE result=HARD\n",
            "CGFREEZER_SCOPE result=PARENT\n",
            "CGFREEZER_SCOPE result=LEAF\nignored\n",
        ] {
            assert!(admit(
                false,
                || Ok(raw.as_bytes().to_vec()),
                |_| panic!("replayed")
            )
            .is_err());
        }
        assert_eq!(
            admit(
                false,
                || Ok(b"CGFREEZER_SCOPE result=LEAF\n".to_vec()),
                |_| panic!()
            )
            .unwrap(),
            "LEAF"
        );
    }

    #[test]
    fn eof_or_timeout_never_resends() {
        for hold in [false, true] {
            let (client, mut server) = UnixStream::pair().unwrap();
            let peer = std::thread::spawn(move || {
                let mut request = Vec::new();
                server.read_to_end(&mut request).unwrap();
                assert_eq!(request, b"test\n");
                if hold {
                    server.write_all(b"CGFREEZER_SCOPE result=BUSY\n").unwrap();
                    std::thread::sleep(Duration::from_millis(300));
                }
            });
            let mut one = Some(client);
            let result = admit(
                true,
                || {
                    exchange(
                        one.take().unwrap(),
                        b"test\n",
                        Instant::now() + Duration::from_millis(120),
                    )
                },
                |_| panic!("unexpected replay"),
            );
            let error = result.unwrap_err().kind();
            if hold {
                assert!(matches!(error, ErrorKind::WouldBlock | ErrorKind::TimedOut));
            } else {
                assert_eq!(error, ErrorKind::UnexpectedEof);
            }
            peer.join().unwrap();
        }
    }

    #[test]
    fn exact_end_and_lease_receipts() {
        for data in [
            b"SESSION_OK\nfalse\nSESSION_END\n".as_slice(),
            b"SESSION_OK\ntrue\nSESSION_END\n",
            b"CGFREEZER_SCOPE result=RELEASED\n",
        ] {
            let (client, mut server) = UnixStream::pair().unwrap();
            let is_query = data.starts_with(b"SESSION");
            let request = if is_query {
                QUERY
            } else {
                b"SCOPE_END 0 app.a -1 1\n".as_slice()
            };
            let peer = std::thread::spawn(move || {
                let mut buf = Vec::new();
                server.read_to_end(&mut buf).unwrap();
                assert_eq!(buf, request);
                for part in data.chunks(4) {
                    server.write_all(part).unwrap();
                }
            });
            let reply = exchange(client, request, Instant::now() + TIMEOUT).unwrap();
            assert_eq!(reply, data);
            peer.join().unwrap();
        }
    }

    #[test]
    fn target_validation_precedes_connect() {
        for (pkg, uid, policy) in [
            ("app.a\n", 10001, "leaf"),
            ("app.a", 110001, "exclusive"),
            ("app.a", -1, "exclusive-backup"),
            ("app.a", 10001, "leaf\n"),
        ] {
            assert_eq!(
                begin("/invalid", 0, pkg, uid, 1, policy)
                    .unwrap_err()
                    .kind(),
                ErrorKind::InvalidInput
            );
        }
        assert_eq!(
            end("/invalid", 0, "a", -1).unwrap_err().kind(),
            ErrorKind::InvalidInput
        );
    }
}

// Opt-in, isolated integration runner. No target is selected by default.
#[test]
#[ignore = "requires an isolated root daemon and disposable package"]
fn live_scope_roundtrip() {
    let root = std::env::var("SB_SCOPE_TEST_DIR").unwrap();
    let suffix = root.strip_prefix("/data/local/tmp/.run_sbg").unwrap();
    assert!(suffix.len()==6 && suffix.bytes().all(|b|b.is_ascii_alphanumeric()));
    assert_eq!(socket().unwrap(), format!("{root}/cg.sock"));
    let pkg = std::env::var("SB_SCOPE_TEST_PACKAGE").unwrap();
    let service = format!("{root}/root.sock");
    let client = super::root_daemon_client::Client { socket: &service };
    let action = std::env::var("SB_SCOPE_TEST_ACTION").unwrap();
    let reply = match action.as_str() {
        "leases" => {
            println!("LIVE_LEASES={}", leases(&socket().unwrap()).unwrap());
            return;
        }
        "begin" => client.scope_args("cgroupFreezeStart", &[
            "0".into(), pkg, "-1".into(), "1500".into(), "restore_app_scope".into(),
            "respawn-guard".into(),
        ]),
        "end" => client.scope_args("cgroupFreezeStop", &[
            std::env::var("SB_SCOPE_TEST_TOKEN").unwrap(), "0".into(), pkg,
        ]),
        _ => panic!("unknown operation"),
    }.unwrap();
    let output = String::from_utf8(reply.body).unwrap();
    println!("LIVE_SCOPE rc={}\n{output}", reply.code);
    assert_eq!(reply.code, 0);
}
