// One consumer per console. The same condition variable wakes output clients
// and the live publisher; binder calls and pipe writes never hold Output.
use super::*;

#[derive(Default)]
pub(super) struct Live {
    pub socket: String,
    pub detached: bool,
    pub background: bool,
    pub guardian_ready: bool,
    pub mode: String,
    pub generation: u64,
    pub pill_job: String,
}
impl Live {
    pub fn begin(&mut self, kind: Option<&&str>) {
        self.background = false;
        // Stable across Publisher replacement, fresh even when the same daemon is reused.
        self.pill_job = random_hex().unwrap_or_else(|_| format!("{:016x}{:016x}",
            std::process::id(), std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos() as u64));
        self.generation = self.generation.wrapping_add(1);
        self.mode = kind.copied().unwrap_or("").to_owned();
    }
}

pub(super) fn endpoint_suffix() -> String {
    std::env::var("SB_ROOT_SOCKET").ok()
        .filter(|s| !s.is_empty() && !s.contains(['\t', '\r', '\n']))
        .map(|s| format!("\t{s}")).unwrap_or_default()
}

enum Publisher {
    Resident(UnixStream),
    Legacy(std::process::Child),
}
impl Publisher {
    fn connect(path: &str) -> io::Result<UnixStream> {
        let socket = Path::new(path);
        if socket.file_name() != Some(std::ffi::OsStr::new(".rd.sock")) {
            return Err(err("live endpoint"));
        }
        let _scope = crate::speedscan::run_scope::run_dir(socket.parent().ok_or_else(|| err("live scope"))?)?;
        let timeout = Some(Duration::from_millis(750));
        let mut stream = crate::unixsock::connect_unix_socket_timeout(path, timeout)?;
        if root_peer(&stream).is_none() {
            return Err(err("live peer"));
        }
        stream.set_write_timeout(timeout)?;
        stream.set_read_timeout(timeout)?;
        stream.write_all(b"live-stream-v1\n")?;
        let mut ack = [0; 3];
        stream.read_exact(&mut ack)?;
        if ack != *b"OK\n" {
            return Err(err("live handshake"));
        }
        Ok(stream)
    }

    fn start(path: &str) -> io::Result<Self> {
        match Self::connect(path) {
            Ok(stream) => {
                console_diagnostic(format_args!("LIVE_UPDATE resident"));
                return Ok(Self::Resident(stream));
            }
            Err(e) => console_diagnostic(format_args!("LIVE_UPDATE legacy {e}")),
        }
        let dex = std::env::current_exe()?.with_file_name("classes.dex");
        let child = Command::new("/system/bin/app_process")
            .current_dir("/")
            .env("CLASSPATH", dex)
            .args(["/system/bin", "com.xayah.dex.RootLiveUpdates"])
            .arg(speedbackup_native_rs::host_user().to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        Ok(Self::Legacy(child))
    }
    fn send(&mut self, frame: &str) -> io::Result<()> {
        match self {
            Self::Resident(stream) => {
                if frame.len() > 512 * 1024 { return Err(err("live size")); }
                stream.write_all(&(frame.len() as u32).to_be_bytes())?;
                stream.write_all(frame.as_bytes())
            }
            Self::Legacy(child) => {
                let pipe = child.stdin.as_mut().ok_or_else(|| err("live pipe"))?;
                pipe.write_all(frame.as_bytes())?;
                pipe.write_all(b"\n")
            }
        }
    }
}
impl Drop for Publisher {
    fn drop(&mut self) {
        // Closing stdin also cleans up the notification if the supervisor dies.
        if let Self::Legacy(child) = self {
            drop(child.stdin.take());
            let _ = child.wait();
        }
    }
}

fn key(o: &Output) -> (u64, u64, Option<i32>) {
    (o.end, o.revision, o.rc)
}

pub(super) fn run(state: Arc<Shared>) {
    let schedule_live = std::env::var_os("SPEEDBACKUP_SCHEDULE_ID").is_none()
        || std::env::var("SPEEDBACKUP_SCHEDULE_LIVE").as_deref() != Ok("0");
    let mut seen = None;
    let mut generation = 0;
    let mut publisher: Option<Publisher> = None;
    let mut previous = String::new();
    let mut last: Option<Instant> = None;
    let mut icon = None;
    loop {
        let mut o = state
            .output
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while seen == Some(key(&o)) && o.rc.is_none() {
            o = state
                .wake
                .wait(o)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
        }
        let end = o.rc.is_some();
        if generation != o.live.generation || end || !o.operation_outcome.is_empty() {
            generation = o.live.generation;
            let inactive = o.live.mode.is_empty() || !o.operation_outcome.is_empty();
            if inactive {
                seen = Some(key(&o));
            }
            drop(o);
            publisher = None;
            previous.clear();
            last = None;
            icon = None;
            if end {
                return;
            }
            if inactive {
                continue;
            }
            seen = None;
            continue;
        }
        if !o.live.guardian_ready || o.live.mode.is_empty() {
            seen = Some(key(&o));
            continue;
        }
        // Leading edge is immediate. Coalesce a burst into its latest value,
        // waking early for completion and for a change of job.
        if let Some(t) = last {
            let remaining = Duration::from_millis(350).saturating_sub(t.elapsed());
            if !remaining.is_zero() {
                drop(
                    state
                        .wake
                        .wait_timeout_while(o, remaining, |x| {
                            x.rc.is_none()
                                && x.operation_outcome.is_empty()
                                && x.live.generation == generation
                        })
                        .unwrap_or_else(std::sync::PoisonError::into_inner),
                );
                continue;
            }
        }
        seen = Some(key(&o));
        let current_icon = o.tracker.icon_revision;
        let telemetry = o.tracker.snapshot_json(
            console_progress::proc_uptime_secs(),
            icon != Some(current_icon),
        );
        let remote = matches!(std::env::var("remote_type").as_deref(), Ok("webdav" | "smb"))
            && std::env::var("backup_location").as_deref() != Ok("local");
        let frame = format!(
            r#"{{"pillJob":"{}","mode":{},"remote":{remote},"scheduleLive":{schedule_live},"detached":{},"pillBackground":{},"stopping":{},"data":{telemetry}}}"#,
            o.live.pill_job,
            json(&o.live.mode),
            o.live.detached,
            o.live.background,
            o.stop_status == "stopping"
        );
        let endpoint = publisher.is_none().then(|| o.live.socket.clone());
        drop(o);
        if previous == frame {
            continue;
        }
        last = Some(Instant::now());
        let result = (|| -> io::Result<()> {
            if publisher.is_none() {
                publisher = Some(Publisher::start(endpoint.as_deref().unwrap_or_default())?);
            }
            publisher
                .as_mut()
                .ok_or(std::io::ErrorKind::InvalidData)?
                .send(&frame)
        })();
        match result {
            Ok(()) => {
                previous = frame;
                icon = Some(current_icon);
            }
            Err(e) => {
                console_diagnostic(format_args!("LIVE_UPDATE_WRITE {e}"));
                publisher = None;
                icon = None;
                previous.clear();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pill_identity_is_per_operation_not_per_transport() {
        let mut live = Live::default();
        live.begin(Some(&"backup"));
        let first = live.pill_job.clone();
        assert!(!first.is_empty() && first.bytes().all(|b| b.is_ascii_hexdigit()));
        live.detached = true;
        live.socket.clear();
        assert_eq!(first, live.pill_job);
        live.begin(Some(&"backup"));
        assert_ne!(first, live.pill_job);
    }

    #[test]
    fn live_resident_frames_are_bounded_and_close_on_drop() {
        let (tx, mut rx) = UnixStream::pair().unwrap();
        let mut publisher = Publisher::Resident(tx);
        assert!(publisher.send(&"x".repeat(512 * 1024 + 1)).is_err());
        publisher.send("a\nb").unwrap();
        publisher.send("ok").unwrap();
        drop(publisher);
        let mut bytes = Vec::new();
        rx.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"\0\0\0\x03a\nb\0\0\0\x02ok");
    }

    #[test]
    fn live_resident_rejects_non_run_sockets() {
        for path in ["", "/tmp/.rd.sock", "/tmp/.run_fake/.rd.sock", "../.rd.sock"] {
            assert!(Publisher::connect(path).is_err());
        }
    }
}
