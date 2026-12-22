//! Anonymous, bounded, local IPv4 discovery. No proxy, credentials, or redirects.
use super::{lan_interfaces, same_link, scoped_daemon, CancelEvent, ServiceEvent};
use serde_json::{json, Value};
use speedbackup_native_rs::{poll, PollFd};
use std::{
    collections::BTreeSet,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, TcpStream},
    os::fd::{AsRawFd, FromRawFd},
    sync::{atomic::Ordering, mpsc, Mutex},
    time::{Duration, Instant},
};
#[path = "discovery_platform.rs"]
mod platform;
pub(super) fn tls_available() -> bool {
    platform::tls_available()
}
const MAX_TARGETS: usize = 8192;
const MAX_OPEN: usize = 512;
const BODY: usize = 32768;
fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "WebDAV 探測參數或回應無效")
}
fn local(ip: Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}
fn range(out: &mut BTreeSet<Ipv4Addr>, ip: Ipv4Addr, bits: u32) -> io::Result<()> {
    if !(22..=32).contains(&bits) {
        return Err(bad());
    }
    let mask = u32::MAX << (32 - bits);
    let lo = u32::from(ip) & mask;
    let hi = lo | !mask;
    if !local(lo.into()) || !local(hi.into()) {
        return Err(bad());
    }
    let skip = u32::from(bits <= 30);
    out.extend((lo + skip..=hi - skip).map(Ipv4Addr::from));
    Ok(())
}
fn path_ok(p: &str) -> bool {
    p.starts_with('/')
        && !p.starts_with("//")
        && p.len() <= 1024
        && p.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_graphic()
                && !b"?#\\<>\"{}|^[]".contains(&b)
                && (b != b'%'
                    || p.as_bytes()
                        .get(i + 1..i + 3)
                        .is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)))
        })
}
#[derive(Clone, Copy)]
struct Limit<'a> {
    cancel: &'a CancelEvent,
    end: Instant,
}
impl Limit<'_> {
    fn cap(self, ms: u64) -> Self {
        Self {
            end: self.end.min(Instant::now() + Duration::from_millis(ms)),
            ..self
        }
    }
    fn check(self) -> io::Result<()> {
        if self.cancel.load(Ordering::Acquire) {
            Err(io::ErrorKind::Interrupted.into())
        } else if Instant::now() >= self.end {
            Err(io::ErrorKind::TimedOut.into())
        } else {
            Ok(())
        }
    }
    fn wait(self, s: &impl AsRawFd, events: i16) -> io::Result<()> {
        let mut fds = [
            PollFd {
                fd: self.cancel.fd(),
                events: 1,
                revents: 0,
            },
            PollFd {
                fd: s.as_raw_fd(),
                events,
                revents: 0,
            },
        ];
        loop {
            self.check()?;
            let ms = self
                .end
                .saturating_duration_since(Instant::now())
                .as_millis()
                + 1;
            let n = unsafe { poll(fds.as_mut_ptr(), 2, ms.min(i32::MAX as u128) as i32) };
            if n > 0 {
                return self.check();
            }
            if n < 0 {
                let e = io::Error::last_os_error();
                if e.kind() != io::ErrorKind::Interrupted {
                    return Err(e);
                }
            }
        }
    }
    fn plain(
        self,
        s: &TcpStream,
        event: i16,
        mut f: impl FnMut(&TcpStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        loop {
            self.check()?;
            match f(s) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => self.wait(s, event)?,
                other => return other,
            }
        }
    }
}
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Endpoint {
    ip: Ipv4Addr,
    port: u16,
    tls: bool,
    hint: Option<String>,
    interface: Option<String>,
}
impl Endpoint {
    fn connect(&self, limit: Limit) -> io::Result<TcpStream> {
        #[repr(C)]
        struct Addr {
            family: u16,
            port: u16,
            ip: [u8; 4],
            pad: [u8; 8],
        }
        extern "C" {
            fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
            fn connect(s: i32, addr: *const std::ffi::c_void, len: u32) -> i32;
            fn setsockopt(
                s: i32,
                level: i32,
                opt: i32,
                data: *const std::ffi::c_void,
                len: u32,
            ) -> i32;
        }
        limit.check()?;
        let fd = unsafe { socket(2, 1 | 0x800 | 0x80000, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let stream = unsafe { TcpStream::from_raw_fd(fd) };
        if let Some(name) = &self.interface {
            let device = std::ffi::CString::new(name.as_str())?;
            if unsafe {
                setsockopt(
                    fd,
                    1,
                    25,
                    device.as_ptr().cast(),
                    device.as_bytes_with_nul().len() as u32,
                )
            } < 0
            {
                return Err(io::Error::last_os_error());
            }
        }
        let addr = Addr {
            family: 2,
            port: self.port.to_be(),
            ip: self.ip.octets(),
            pad: [0; 8],
        };
        if unsafe { connect(fd, (&addr as *const Addr).cast(), 16) } < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() != Some(115) {
                return Err(err);
            }
            limit.wait(&stream, 4)?;
            if let Some(error) = stream.take_error()? {
                return Err(error);
            }
        }
        Ok(stream)
    }
}
struct Response {
    code: u16,
    dav: bool,
    xml: bool,
}
fn chunks(mut buf: &[u8]) -> io::Result<Option<Vec<u8>>> {
    let mut out = vec![];
    loop {
        let Some(n) = buf.windows(2).position(|w| w == b"\r\n") else {
            return Ok(None);
        };
        let len = usize::from_str_radix(
            std::str::from_utf8(&buf[..n])
                .map_err(|_| bad())?
                .split(';')
                .next()
                .ok_or_else(bad)?.trim(),
            16,
        )
        .map_err(|_| bad())?;
        if len > BODY - out.len() {
            return Err(bad());
        }
        buf = &buf[n + 2..];
        if len == 0 {
            return Ok(Some(out));
        }
        if buf.len() < len + 2 {
            return Ok(None);
        }
        if &buf[len..len + 2] != b"\r\n" {
            return Err(bad());
        }
        out.extend_from_slice(&buf[..len]);
        buf = &buf[len + 2..];
    }
}
fn parse(data: &[u8], prop: bool, eof: bool) -> io::Result<Option<Response>> {
    let Some(at) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
        return if data.len() > 16384 {
            Err(bad())
        } else {
            Ok(None)
        };
    };
    if at > 16384 {
        return Err(bad());
    }
    let head = String::from_utf8_lossy(&data[..at]);
    let mut lines = head.split("\r\n");
    let mut status = lines.next().ok_or_else(bad)?.split_ascii_whitespace();
    if !matches!(status.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Err(bad());
    }
    let code = status
        .next()
        .ok_or_else(bad)?
        .parse::<u16>()
        .map_err(|_| bad())?;
    let mut dav = false;
    let mut len = None;
    let mut chunked = false;
    for line in lines {
        let (key, val) = line.split_once(':').ok_or_else(bad)?;
        let val = val.trim();
        match key.to_ascii_lowercase().as_str() {
            "dav" => dav |= val.split(',').any(|v| matches!(v.trim(), "1" | "2" | "3")),
            "content-length" => len = Some(val.parse::<usize>().map_err(|_| bad())?),
            "transfer-encoding" => chunked |= val.split(',').any(|v| v.trim().eq_ignore_ascii_case("chunked")),
            _ => (),
        }
    }
    let mut xml = false;
    if prop && code == 207 {
        let body = &data[at + 4..];
        let decoded;
        let bytes = if chunked {
            let Some(b) = chunks(body)? else {
                return Ok(None);
            };
            decoded = b;
            &decoded[..]
        } else if let Some(n) = len {
            if n > BODY {
                return Err(bad());
            }
            let Some(b) = body.get(..n) else {
                return Ok(None);
            };
            b
        } else if !eof {
            return Ok(None);
        } else {
            body
        };
        xml = bytes.len() <= BODY && platform::multistatus(bytes);
    }
    Ok(Some(Response { code, dav, xml }))
}
fn request(
    e: &Endpoint,
    path: &str,
    prop: bool,
    limit: Limit,
    trust: &platform::Trust,
) -> io::Result<Response> {
    let limit = limit.cap(2000);
    let s = e.connect(limit.cap(1200))?;
    let tls = if e.tls {
        Some(platform::Session::new(&s, e.ip, trust, &limit)?)
    } else {
        None
    };
    let (method, extra, body) = if prop {
        (
            "PROPFIND",
            "Depth: 0\r\nContent-Type: application/xml; charset=utf-8\r\n",
            "<d:propfind xmlns:d=\"DAV:\"><d:prop><d:resourcetype/></d:prop></d:propfind>",
        )
    } else {
        ("OPTIONS", "", "")
    };
    let req=format!("{method} {path} HTTP/1.1\r\nHost: {}:{}\r\nUser-Agent: SpeedBackup-Discovery/1\r\nConnection: close\r\nAccept-Encoding: identity\r\n{extra}Content-Length: {}\r\n\r\n{body}",e.ip,e.port,body.len());
    let mut b = req.as_bytes();
    while !b.is_empty() {
        let n = match &tls {
            Some(t) => t.write(&limit, b)?,
            None => limit.plain(&s, 4, |mut s| s.write(b))?,
        };
        if n == 0 {
            return Err(bad());
        }
        b = &b[n..];
    }
    let mut data = Vec::new();
    let mut buf = [0; 4096];
    while data.len() < 65536 {
        let n = match &tls {
            Some(t) => t.read(&limit, &mut buf)?,
            None => limit.plain(&s, 1, |mut s| s.read(&mut buf))?,
        };
        data.extend_from_slice(&buf[..n]);
        if let Some(response) = parse(&data, prop, n == 0)? {
            return Ok(response);
        }
        if n == 0 {
            break;
        }
    }
    Err(bad())
}
type Finding = (&'static str, &'static str, u16);
fn classify(opt: &Response, prop: Option<&Response>) -> Option<Finding> {
    let auth = |r: &Response| matches!(r.code, 401 | 403);
    for r in [Some(opt), prop].into_iter().flatten() {
        if r.xml {
            return Some(("confirmed", "DAV_multistatus", 207));
        }
        if r.dav {
            return Some((
                if auth(r) {
                    "confirmed_auth_required"
                } else {
                    "confirmed"
                },
                "DAV_header",
                r.code,
            ));
        }
    }
    prop.and_then(|p| [opt, p].into_iter().find(|r| auth(r)))
        .map(|r| ("auth_unconfirmed", "HTTP_auth_only", r.code))
}
fn verify(
    mut e: Endpoint,
    paths: &[&str],
    limit: Limit,
    trust: &platform::Trust,
    tx: &mpsc::Sender<Value>,
) {
    let start = Instant::now();
    let limit = limit.cap(6000);
    let hint = e.hint.take();
    let source = if hint.is_some() { "mdns" } else { "tcp" };
    for path in hint.as_deref().into_iter().chain(
        paths
            .iter()
            .copied()
            .filter(|s| Some(*s) != hint.as_deref()),
    ) {
        if limit.check().is_err() {
            break;
        }
        let result = (|| -> io::Result<Option<Finding>> {
            let opt = request(&e, path, false, limit, trust).or_else(|err| {
                if e.tls {
                    return Err(err);
                }
                e.tls = true;
                request(&e, path, false, limit, trust)
            })?;
            if opt.dav {
                return Ok(classify(&opt, None));
            }
            let prop = request(&e, path, true, limit, trust)?;
            Ok(classify(&opt, Some(&prop)))
        })();
        let (status, why, code) = match result {
            Ok(Some(f)) => f,
            Ok(None) => continue,
            Err(err) if e.tls && err.kind() == io::ErrorKind::PermissionDenied => {
                ("tls_unconfirmed", "certificate_untrusted", 0)
            }
            Err(_) => break,
        };
        let label = match status {
            "confirmed" => "WebDAV 服務",
            "confirmed_auth_required" => "WebDAV 服務（需要認證）",
            "auth_unconfirmed" => "WebDAV 候選（需要認證）",
            _ => "WebDAV 候選（憑證待確認）",
        };
        let scheme = if e.tls { "https" } else { "http" };
        let ip = e.ip;
        let url = format!("{scheme}://{ip}:{}{path}", e.port);
        let row = json!({"name":format!("{label} · {ip}"),"type":"WebDAV","address":ip.to_string(),"url":url,"identity":"","candidate":!status.starts_with("confirmed"),"diagnostic":[url,status,why,code.to_string(),source,start.elapsed().as_millis().to_string()]});
        if tx.send(row).is_err() || code == 0 {
            break;
        }
    }
}

struct Queue {
    known: Mutex<BTreeSet<Endpoint>>,
    send: mpsc::Sender<Endpoint>,
}
impl Queue {
    fn add(&self, e: Endpoint) {
        if let Ok(mut known) = self.known.lock() {
            if known.len() < MAX_OPEN && known.insert(e.clone()) {
                let _ = self.send.send(e);
            }
        }
    }
}
fn advertised(
    limit: Limit,
    interfaces: &[if_addrs::Interface],
    filter: Option<&BTreeSet<Ipv4Addr>>,
    queue: &Queue,
) -> io::Result<()> {
    if interfaces.is_empty() {
        return Ok(());
    }
    let d = scoped_daemon(interfaces).map_err(io::Error::other)?;
    let limit = limit.cap(1500);
    std::thread::scope(|scope| {
        for (kind, tls) in [
            ("_webdav", false),
            ("_webdavs", true),
            ("_http", false),
            ("_https", true),
        ] {
            let Ok(rx) = d.0.browse(&format!("{kind}._tcp.local.")) else {
                continue;
            };
            std::thread::Builder::new().spawn_scoped(scope, move || {
                while let Ok(event) = rx.recv_deadline(limit.end) {
                    if limit.check().is_err() {
                        break;
                    }
                    let ServiceEvent::ServiceResolved(info) = event else {
                        continue;
                    };
                    let path = info
                        .get_property_val_str("path")
                        .filter(|s| path_ok(s))
                        .unwrap_or("/");
                    for addr in info.addresses.iter().take(16) {
                        let IpAddr::V4(ip) = addr.to_ip_addr() else {
                            continue;
                        };
                        if !local(ip)
                            || info.port == 0
                            || filter.is_some_and(|set| !set.contains(&ip))
                        {
                            continue;
                        }
                        let Some(i) = interfaces.iter().find(|i| same_link(i, addr)) else {
                            continue;
                        };
                        queue.add(Endpoint {
                            ip,
                            port: info.port,
                            tls,
                            hint: Some(path.into()),
                            interface: Some(i.name.clone()),
                        });
                    }
                }
            })?;
        }
        // Stop the daemon on cancellation, disconnecting every blocked browse receiver.
        let mut cancel = PollFd {
            fd: limit.cancel.fd(),
            events: 1,
            revents: 0,
        };
        while limit.check().is_ok() {
            let ms = limit
                .end
                .saturating_duration_since(Instant::now())
                .as_millis()
                + 1;
            if unsafe { poll(&mut cancel, 1, ms as i32) } >= 0 {
                break;
            }
        }
        drop(d);
        Ok(())
    })
}
pub(super) fn scan(
    cancel: &CancelEvent,
    params: &[String],
    timeout: Duration,
    mut emit: impl FnMut(Value) -> io::Result<()>,
) -> io::Result<()> {
    let limit = Limit {
        cancel,
        end: Instant::now() + timeout,
    };
    limit.check()?;
    let [net, ports, paths] = params else {
        return Err(bad());
    };
    let interfaces = lan_interfaces()?;
    let mut ips = BTreeSet::new();
    if net == "auto" {
        for i in &interfaces {
            if let if_addrs::IfAddr::V4(a) = &i.addr {
                if local(a.ip) {
                    range(&mut ips, a.ip, u32::from(a.netmask).count_ones().max(24))?
                }
            }
        }
    } else {
        let (ip, bits) = net.split_once('/').unwrap_or((net, "32"));
        range(
            &mut ips,
            ip.parse().map_err(|_| bad())?,
            bits.parse().map_err(|_| bad())?,
        )?;
    }
    let ports = ports
        .split(',')
        .map(|p| p.parse::<u16>().map_err(|_| bad()))
        .collect::<io::Result<Vec<_>>>()?;
    let paths = paths.split(',').collect::<Vec<_>>();
    if ips.is_empty()
        || ports.contains(&0)
        || ports.len() > 32
        || ips.len() * ports.len() > MAX_TARGETS
        || paths.len() > 8
        || !paths.iter().all(|p| path_ok(p))
    {
        return Err(bad());
    }
    let arp = std::fs::read_to_string("/proc/net/arp").unwrap_or_default();
    let neighbors = arp
        .lines()
        .take(4096)
        .filter_map(|l| l.split_ascii_whitespace().next()?.parse::<Ipv4Addr>().ok())
        .collect::<BTreeSet<_>>();
    let mut hosts = ips.iter().copied().collect::<Vec<_>>();
    hosts.sort_by_key(|ip| !neighbors.contains(ip));
    let count = hosts.len() * ports.len();
    let work = Mutex::new(hosts.into_iter().flat_map(|ip| {
        ports.iter().map(move |&port| Endpoint {
            ip,
            port,
            tls: matches!(port, 443 | 8443 | 5006),
            interface: None,
            hint: None,
        })
    }));
    let (send, rx) = mpsc::channel();
    let queue = std::sync::Arc::new(Queue {
        send,
        known: Mutex::new(BTreeSet::new()),
    });
    let rx = Mutex::new(rx);
    let (tx, rows) = mpsc::channel();
    let trust = platform::Trust::new();
    std::thread::scope(|scope| -> io::Result<()> {
        let start = || -> io::Result<()> {
            let (rx, trust, paths, work) = (&rx, &trust, &paths, &work);
            for _ in 0..12 {
                let tx = tx.clone();
                std::thread::Builder::new().spawn_scoped(scope, move || {
                    while limit.check().is_ok() {
                        let Ok(lock) = rx.lock() else { break };
                        let job = lock.recv();
                        drop(lock);
                        let Ok(e) = job else { break };
                        verify(e, paths, limit, trust, &tx);
                    }
                })?;
            }
            let filter = (net != "auto").then_some(&ips);
            let interfaces = &interfaces;
            let hints = queue.clone();
            std::thread::Builder::new().spawn_scoped(scope, move || {
                let _ = advertised(limit, interfaces, filter, &hints);
            })?;
            for _ in 0..count.min(96) {
                let queue = queue.clone();
                std::thread::Builder::new().spawn_scoped(scope, move || {
                    while limit.check().is_ok() {
                        let Some(e) = work.lock().ok().and_then(|mut w| w.next()) else {
                            break;
                        };
                        if e.connect(limit.cap(650)).is_ok() {
                            queue.add(e)
                        }
                    }
                })?;
            }
            Ok(())
        };
        let result = start();
        drop(queue);
        drop(tx);
        if result.is_err() {
            cancel.store(true, Ordering::Release);
            return result;
        }
        let mut seen = std::collections::BTreeMap::new();
        for row in rows {
            limit.check()?;
            let url = row["url"].as_str().ok_or_else(bad)?.to_string();
            let confirmed = row["candidate"] == false;
            if let Some(old) = seen.get(&url) {
                if *old || !confirmed {
                    continue;
                }
            }
            seen.insert(url, confirmed);
            if let Err(err) = emit(row) {
                cancel.store(true, Ordering::Release);
                return Err(err);
            }
        }
        // A spent budget returns the collected partial results, as the
        // legacy discovery DONE 1 did. Explicit cancellation remains distinct.
        if cancel.load(Ordering::Acquire) {
            Err(io::ErrorKind::Interrupted.into())
        } else {
            Ok(())
        }
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mdns_loopback_roundtrip() {
        let interfaces = if_addrs::get_if_addrs()
            .unwrap()
            .into_iter()
            .filter(|i| i.is_loopback() && i.ip().is_ipv4())
            .collect::<Vec<_>>();
        assert!(!interfaces.is_empty());
        let sender = scoped_daemon(&interfaces).unwrap();
        let receiver = scoped_daemon(&interfaces).unwrap();
        let ty = "_webdav._tcp.local.";
        let rx = receiver.0.browse(ty).unwrap();
        let host = format!("sb-{}.local.", std::process::id());
        let info = mdns_sd::ServiceInfo::new(
            ty,
            "SB-local-test",
            &host,
            "127.0.0.1",
            18765,
            &[("path", "/dav/")][..],
        )
        .unwrap();
        sender.0.register(info).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        loop {
            if let ServiceEvent::ServiceResolved(info) = rx.recv_deadline(end).unwrap() {
                if info.host != host {
                    continue;
                }
                assert_eq!(info.port, 18765);
                assert_eq!(info.get_property_val_str("path"), Some("/dav/"));
                assert!(info
                    .addresses
                    .iter()
                    .any(|a| a.to_ip_addr() == IpAddr::V4(Ipv4Addr::LOCALHOST)));
                break;
            }
        }
    }
    #[cfg(target_os = "android")]
    #[test]
    fn platform_tls_trust_store() {
        let cancel = CancelEvent::new().unwrap();
        assert!(platform::Context::load(&Limit {
            cancel: &cancel,
            end: Instant::now() + Duration::from_secs(2)
        })
        .is_ok());
    }
    #[test]
    fn subnet() {
        let mut set = BTreeSet::new();
        for addr in ["127.0.0.1", "8.8.8.8", "172.32.1.1", "224.0.0.251"] {
            assert!(range(&mut set, addr.parse().unwrap(), 32).is_err())
        }
        range(&mut set, "169.254.1.3".parse().unwrap(), 30).unwrap();
        assert_eq!(set.len(), 2);
        assert!(!path_ok("/dav\r\nAuthorization: x"));
        assert!(!path_ok("//another"));
        assert!(path_ok("/dav/%20"));
    }
    #[test]
    fn classification() {
        let response = |s: &str| parse(s.as_bytes(), true, true).unwrap().unwrap();
        let auth = response("HTTP/1.1 401 Unauthorized\r\n\r\n");
        let plain = response("HTTP/1.1 302 Redirect\r\nLocation: http://other\r\n\r\n");
        assert_eq!(classify(&plain, Some(&plain)), None);
        assert_eq!(classify(&auth, Some(&plain)).unwrap().0, "auth_unconfirmed");
        assert_eq!(
            classify(
                &response("HTTP/1.1 403 Forbidden\r\nDAV: 1, 2\r\n\r\n"),
                None
            )
            .unwrap()
            .0,
            "confirmed_auth_required"
        );
        let xml =
            "<multistatus xmlns=\"DAV:\"><response><href/><propstat/></response></multistatus>";
        let prop=response(&format!("HTTP/1.1 207 Multi-Status\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{xml}\r\n0\r\n\r\n",xml.len()));
        assert_eq!(classify(&plain, Some(&prop)).unwrap().1, "DAV_multistatus");
        assert!(!platform::multistatus(xml.replace("DAV:", "x").as_bytes()));
        assert!(!platform::multistatus(
            format!("<!DOCTYPE foo>{xml}").as_bytes()
        ));
    }
    #[test]
    fn padded_chunks_and_multiple_transfer_codings() {
        assert_eq!(
            chunks(b" 1a \r\nabcdefghijklmnopqrstuvwxyz\r\n0 \r\n\r\n")
                .unwrap()
                .unwrap(),
            b"abcdefghijklmnopqrstuvwxyz"
        );
        assert!(chunks(b"1z \r\n").is_err());
        assert!(chunks(b"2 \r\na").unwrap().is_none());
        let xml = "<multistatus xmlns=\"DAV:\"><response><href/><propstat/></response></multistatus>";
        let data=format!("HTTP/1.1 207 Multi-Status\r\nTransfer-Encoding: gzip, ChUnKeD \r\n\r\n{:x} ;a=1\r\n{xml}\r\n0\r\n\r\n",xml.len());
        assert!(parse(data.as_bytes(), true, false).unwrap().unwrap().xml);
        assert!(
            parse(data.replace("ChUnKeD", "xchunked").as_bytes(), true, false)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn cancel_read() {
        let cancel = CancelEvent::new().unwrap();
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let e = Endpoint {
            ip: Ipv4Addr::LOCALHOST,
            port: server.local_addr().unwrap().port(),
            tls: false,
            hint: None,
            interface: None,
        };
        std::thread::scope(|s| {
            let task = s.spawn(|| {
                request(
                    &e,
                    "/",
                    false,
                    Limit {
                        cancel: &cancel,
                        end: Instant::now() + Duration::from_secs(6),
                    },
                    &platform::Trust::new(),
                )
            });
            let (mut conn, _) = server.accept().unwrap();
            let mut b = [0; 1024];
            assert!(conn.read(&mut b).unwrap() > 0);
            let t = Instant::now();
            cancel.store(true, Ordering::Release);
            assert_eq!(
                task.join().unwrap().err().unwrap().kind(),
                io::ErrorKind::Interrupted
            );
            assert!(t.elapsed() < Duration::from_millis(250));
        });
    }
}
