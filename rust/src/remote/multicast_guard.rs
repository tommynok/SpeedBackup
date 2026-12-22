//! Binder lease via the existing RootDaemon. An orphan expires in Dex.
use std::{io, sync::mpsc};
pub struct MulticastGuard(mpsc::Sender<()>);
impl MulticastGuard {
    pub fn acquire() -> io::Result<Self> {
        let socket = ["SPEEDBACKUP_DEX_HEALTH_SOCKET", "SB_ROOT_SOCKET"]
            .into_iter()
            .filter_map(|s| std::env::var(s).ok())
            .find(|s| !s.is_empty())
            .ok_or_else(|| io::Error::other("missing RootDaemon"))?;
        let (tx, rx) = mpsc::channel();
        let (ready, result) = mpsc::channel();
        std::thread::Builder::new().spawn(move || {
            let client = crate::unixsock::root_daemon_client::Client { socket: &socket };
            let Ok(reply) = client.multicast(None) else {
                return;
            };
            if reply.code != 0 || String::from_utf8_lossy(&reply.body).trim().is_empty() {
                return;
            }
            if ready.send(()).is_ok() {
                let _ = rx.recv();
            }
            let _ = client.multicast(Some(String::from_utf8_lossy(&reply.body).trim().into()));
        })?;
        result
            .recv_timeout(std::time::Duration::from_millis(500))
            .map_err(io::Error::other)?;
        Ok(Self(tx))
    }
}
impl Drop for MulticastGuard {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}
