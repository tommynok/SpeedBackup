//! Display lease, countdown and volume-key lifetime for a foreground job.
use super::*;
use crate::native_ui::env;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
fn setting(key: &str, default: &str) -> String {
    let value = env(key);
    if value.is_empty() {
        default.into()
    } else {
        value
    }
}
fn display_control_mode() -> &'static str {
    if env("display_control_mode") == "volume" {
        "volume"
    } else {
        "power"
    }
}
pub(super) fn config(j: &Session, flags: Option<(&str, &str)>, paths: &str) -> Result {
    let line = |k: &str, v: &str| ui_raw("1", &format!(" {}: {v}", tr(k)));
    ui("1", "設定詳細:")?;
    line("壓縮方式", &env("Compression_method"))?;
    if let Some((flags, black)) = flags {
        let count = |s: &str| {
            format!(
                "{} {}",
                s.lines()
                    .filter(|s| crate::speedscan::backup_helpers::is_noncomment_nonempty(s))
                    .count(),
                tr("個")
            )
        };
        let on = |index| {
            if flags.as_bytes().get(index) == Some(&b'1') {
                "true"
            } else {
                "false"
            }
        };
        line("備份模式", on(0))?;
        line("黑名單模式", on(1))?;
        line("黑名單", &count(black))?;
        line("白名單", &count(&env("whitelist")))?;
        line("自定義目錄備份", on(2))?;
        line("存在進程忽略備份", on(3))?;
        line("關閉螢幕", "true")?;
    } else {
        for path in paths.lines().filter(|p| clean(p)) {
            line("自定義路徑", path)?;
        }
        line("關閉螢幕", "true")?;
    }
    line("通知欄", &env("notification_enable"))?;
    if !j.protocol.is_empty() {
        line("遠端類型", &j.protocol)?;
        let url = Endpoint::current()?.raw;
        let addr = url.split(['?', '#']).next().unwrap_or_default();
        line("遠端位址", addr.rsplit('@').next().unwrap_or_default())?;
        line("保留本地檔", &env("remote_keep_local"))?;
    }
    Ok(())
}
use speedbackup_native_rs::event_condition::PathWake;
use std::os::{fd::AsRawFd, unix::net::UnixStream};

pub(in super::super) fn wait_index_retry() -> Result {
    let (launcher, mut wake) = startup::cancel_events()?;
    wait_countdown_tick(launcher, &mut wake, None, startup::running)
}

fn wait_countdown_tick(
    launcher: i32,
    wake: &mut PathWake,
    cancelled: Option<&UnixStream>,
    mut running: impl FnMut() -> Result<bool>,
) -> Result {
    use speedbackup_native_rs::{poll, PollFd, POLLIN};
    let deadline = Instant::now() + Duration::from_secs(1);
    loop {
        if !running()? {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let mut left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        if !wake.armed() {
            left = left.min(Duration::from_millis(100));
        }
        // Protocol bytes belong to the transport. Only observe launcher hangup.
        let mut fds = [
            PollFd {
                fd: launcher,
                events: 0,
                revents: 0,
            },
            PollFd {
                fd: wake.fd().unwrap_or(-1),
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: cancelled.map_or(-1, AsRawFd::as_raw_fd),
                events: 0,
                revents: 0,
            },
        ];
        let ms = left.as_nanos().div_ceil(1_000_000) as i32;
        let n = unsafe { poll(fds.as_mut_ptr(), fds.len() as _, ms) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if fds[0].revents != 0 || fds[2].revents != 0 || fds[1].revents & !POLLIN != 0 {
            return Err(io::ErrorKind::Interrupted.into());
        }
        if fds[1].revents != 0 {
            wake.drain();
        }
    }
}

#[test]
fn countdown_wakes_on_marker_launcher_and_drop() -> Result {
    let dir = Scope::child(&std::env::temp_dir(), "display-cancel")?;
    let marker = dir.0.join(".restore-stream-cancel");
    for mode in ["marker", "launcher", "drop"] {
        let (launcher, peer) = UnixStream::pair()?;
        let (cancel, owner) = UnixStream::pair()?;
        let mut events = PathWake::new(&[&marker]);
        let (tx, rx) = std::sync::mpsc::channel();
        let path = marker.clone();
        let handle = thread::spawn(move || {
            wait_countdown_tick(launcher.as_raw_fd(), &mut events, Some(&cancel), || {
                let _ = tx.send(());
                Ok(!path.exists())
            })
        });
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(io::Error::other)?;
        let start = Instant::now();
        match mode {
            "marker" => fs::write(&marker, b"")?,
            "launcher" => drop(peer),
            _ => drop(owner),
        }
        assert_eq!(
            handle.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::Interrupted
        );
        println!("countdown {mode} {:?}", start.elapsed());
        assert!(start.elapsed() < Duration::from_millis(500));
        if mode == "marker" {
            fs::remove_file(&marker)?;
        }
    }
    Ok(())
}

fn countdown(web: bool, cancelled: Option<UnixStream>) -> Result {
    let (launcher, mut wake) = startup::cancel_events()?;
    let control = display_control_mode();
    let end = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs()
        + 4;
    if !web {
        if control == "volume" {
            ui("2", "即將進入備份/恢復期間螢幕關閉邏輯。")?;
            ui("1", "喚醒螢幕：短按音量上；再次關閉螢幕：短按音量下。")?;
            ui("0", "不要按電源鍵：真正鎖屏可能干擾備份/恢復。")?;
        } else {
            ui("2", "即將進入備份/恢復期間偽裝息屏模式。")?;
            ui(
                "1",
                "息屏後短按電源鍵可切換亮屏／息屏。若不支援，請用音量上鍵亮屏、音量下鍵息屏。",
            )?;
        }
    }
    for n in (0..=3).rev() {
        if web {
            crate::native_ui::archive_event(&format!(
                "WEBUI_EVENT DISPLAY_SLEEP {end} {n} {control}\n"
            ));
        } else if n > 0 {
            ui("2", &format!("螢幕將在 {n} 秒後關閉"))?;
        }
        if n > 0 {
            if let Err(e) =
                wait_countdown_tick(launcher, &mut wake, cancelled.as_ref(), startup::running)
            {
                if web {
                    crate::native_ui::archive_event(&format!(
                        "WEBUI_EVENT DISPLAY_SLEEP {end} 0 {control}\n"
                    ));
                }
                return Err(e);
            }
        }
    }
    Ok(())
}
fn timeout(tmp: &Path, start: bool) -> bool {
    let mut args = vec![
        env("SB_ROOT_SOCKET"),
        if start { "start" } else { "finish" }.into(),
        tmp.to_string_lossy().into_owned(),
        env("SPEEDBACKUP_DISPLAY_SETTINGS_GET_TIMEOUT_MS"),
        env("SPEEDBACKUP_DISPLAY_SETTINGS_PUT_TIMEOUT_MS"),
        setting("_DISPLAY_TIMEOUT_REQUESTED_MS", "2147483647"),
    ];
    if start {
        args.extend([
            setting("_DISPLAY_TIMEOUT_FALLBACK_MS", "15000"),
            setting("_DISPLAY_TIMEOUT_SAME_AS_REQUESTED_POLICY", "fallback"),
        ]);
    }
    crate::android_settings::dispatch(&args).is_ok()
}
fn wait_display(command: &mut Command, timeout: Duration) -> Result {
    use crate::speedscan::command_lifecycle::{wait_checked, OwnedChild};
    let mut child = OwnedChild::spawn(command)?;
    match wait_checked(&mut child, timeout, || Ok(())) {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => Err(invalid()),
        Err(_) => {
            let _ = child.kill();
            let _ = child.wait();
            Err(io::ErrorKind::TimedOut.into())
        }
    }
}

#[test]
fn display_fallback_exit_and_timeout() -> Result {
    let now = std::time::Instant::now();
    wait_display(
        Command::new("/system/bin/sh").args(["-c", "exit 0"]),
        Duration::from_secs(5),
    )?;
    assert!(now.elapsed() < Duration::from_secs(2));
    assert!(wait_display(
        Command::new("/system/bin/sh").args(["-c", "exit 1"]),
        Duration::from_secs(5)
    )
    .is_err());
    let now = std::time::Instant::now();
    let error = wait_display(
        Command::new("/system/bin/sleep").arg("5"),
        Duration::from_millis(80),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::TimedOut);
    assert!(now.elapsed() < Duration::from_secs(2));
    Ok(())
}

fn power(mode: &str) -> Result {
    let result = crate::unixsock::root_daemon_client::display_power(mode);
    if let Err(e) = &result {
        let _ = log(&format!("DISPLAY_DAEMON_ERROR kind={:?}", e.kind()));
    }
    match result {
        Ok(0) => Ok(()),
        // Only the idempotent wake may be retried after an ambiguous result.
        result if mode == "2" || matches!(result, Ok(125)) => {
            let mut command =
                Command::new(setting("DEX_APP_PROCESS_BIN", "/system/bin/app_process"));
            crate::speedscan::command_lifecycle::parent_guard(&mut command);
            command
                .env("CLASSPATH", connection::tool("classes.dex")?)
                .args([
                    &setting("DEX_APP_PROCESS_BASE", "/system/bin"),
                    "com.xayah.dex.HiddenApiUtil",
                    "setDisplayPowerMode",
                    mode,
                ])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            wait_display(&mut command, Duration::from_secs(5))
        }
        _ => Err(invalid()),
    }
}
pub(in super::super) struct Screen {
    tmp: PathBuf,
    task: &'static str,
    active: bool,
    dark: bool,
    pending: Option<(UnixStream, JoinHandle<Result>)>,
    watcher: Option<Child>,
    display_events: Option<JoinHandle<bool>>,
}
impl Screen {
    pub(in super::super) fn start(tmp: &Path, overlap: bool, task: &'static str) -> Self {
        let mut s = Self {
            tmp: tmp.into(),
            task,
            active: timeout(tmp, true),
            dark: false,
            pending: None,
            watcher: None,
            display_events: None,
        };
        if !s.active {
            let _ = ui("0", "設置無操作息屏時間失敗。");
        } else {
            let web = !env("SPEEDBACKUP_CONSOLE_DIR").is_empty();
            if overlap && web {
                if let Ok((owner, cancel)) = UnixStream::pair() {
                    s.pending = thread::Builder::new()
                        .spawn(move || countdown(true, Some(cancel)))
                        .ok()
                        .map(|h| (owner, h));
                }
            }
            if s.pending.is_none() && countdown(web, None).is_ok() {
                s.dim();
            }
        }
        s
    }
    pub(super) fn ready(&mut self) {
        if self
            .pending
            .take()
            .is_some_and(|(_owner, h)| matches!(h.join(), Ok(Ok(()))))
        {
            self.dim();
        }
    }
    fn state(&self) -> PathBuf {
        self.tmp.join(".speedbackup_display_volume_watcher")
    }
    fn watch(&self, mode: &str) -> Result<Child> {
        let mut command = Command::new("/proc/self/exe");
        crate::speedscan::command_lifecycle::parent_guard(&mut command);
        command
            .arg0("eventwait")
            .arg("volume-watch")
            .arg(self.state())
            .arg(mode)
            .arg(connection::tool("classes.dex")?)
            .arg(setting("DEX_APP_PROCESS_BIN", "/system/bin/app_process"))
            .arg(setting("DEX_APP_PROCESS_BASE", "/system/bin"))
            .arg(setting("SPEED_DEBUG_MAIN_LOG", "/dev/null"))
            .arg(env("SPEEDBACKUP_TZ_OFFSET_SEC"))
            .arg(self.task)
            .arg(display_control_mode())
            .arg("sync")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        fs::File::create_new(self.state())?;
        let mut child = command.spawn().inspect_err(|_| {
            let _ = unlink(&self.state());
        })?;
        // Never darken the display before the volume-up listener is armed.
        let ready = child.stdout.as_mut().is_some_and(|output| {
            use speedbackup_native_rs::{poll, PollFd, POLLIN};
            use std::io::Read;
            use std::os::fd::AsRawFd;
            let mut fd = PollFd {
                fd: output.as_raw_fd(),
                events: POLLIN,
                revents: 0,
            };
            let mut byte = [0u8; 1];
            (unsafe { poll(&mut fd, 1, 1000) }) == 1
                && fd.revents == POLLIN
                && output.read_exact(&mut byte).is_ok()
                && match byte[0] {
                    b'1' => true,
                    b'V' => {
                        if display_control_mode() == "power" {
                            let _ = ui("1", "電源鍵控制不可用，已改用音量上鍵亮屏、音量下鍵息屏。");
                        }
                        true
                    }
                    _ => false,
                }
        });
        if !ready {
            let _ = unlink(&self.state());
            let _ = child.kill();
            let _ = child.wait();
            return Err(invalid());
        }
        Ok(child)
    }
    fn stop_watcher(&mut self) {
        if let Some(mut child) = self.watcher.take() {
            let _ = unlink(&self.state());
            let _ = child.kill();
            let _ = child.wait();
        }
    }
    fn dim(&mut self) {
        if !startup::running().unwrap_or(false) {
            return;
        }
        let mode = setting("SPEEDBACKUP_FAKE_DARK_DISPLAY_MODE", "0");
        match self.watch(&mode) {
            Ok(child) => self.watcher = Some(child),
            Err(_) => {
                let _ = log("DISPLAY_VOLUME_WATCH_SKIP reason=watcher_unavailable");
                let _ = ui("1", "無法監聽喚醒按鍵，已取消偽裝息屏。");
                return;
            }
        }
        let marker = self.tmp.join(".display_power_restore_pending");
        if fs::File::create_new(&marker)
            .and_then(|f| f.sync_all())
            .is_err()
        {
            self.stop_watcher();
            let _ = log("DISPLAY_POWER_SKIP reason=recovery_marker");
            return;
        }
        if !startup::running().unwrap_or(false) {
            self.stop_watcher();
            let _ = unlink(&marker);
            return;
        }
        self.dark = true;
        use std::io::Write;
        if power(&mode).is_err()
            || !self
                .watcher
                .as_mut()
                .and_then(|child| child.stdin.take())
                .is_some_and(|mut pipe| pipe.write_all(b"D").is_ok())
        {
            let _ = log("DISPLAY_POWER_MODE_SET failed");
            self.stop_watcher();
            self.dark = !restore_display(&marker);
            return;
        }
        emit_dark(mode != "2");
        let state = self.state();
        if let Some(stream) = self.watcher.as_mut().and_then(|child| child.stdout.take()) {
            self.display_events = thread::Builder::new()
                .spawn(move || {
                    use std::io::BufRead;
                    for line in std::io::BufReader::new(stream)
                        .lines()
                        .map_while(|line| line.ok())
                    {
                        match line.as_str() {
                            "D" => emit_dark(true),
                            "L" => emit_dark(false),
                            "Pbackup" | "Prestore" | "Pgeneric" => {
                                let task = &line[1..];
                                if !crate::native_ui::power_hint_claimed(task, power_hint(task))
                                    && !crate::unixsock::root_daemon_client::power_key_hint(task)
                                {
                                    let _ = log("POWER_KEY_HINT unavailable");
                                }
                            }
                            _ => (),
                        }
                    }
                    if state.exists() {
                        let _ = log("DISPLAY_VOLUME_WATCH_LOST restoring");
                        return restore_display(&marker);
                    }
                    false
                })
                .ok();
        }
        if self.display_events.is_none() {
            self.stop_watcher();
            self.dark = !restore_display(&self.tmp.join(".display_power_restore_pending"));
        }
    }
}
fn power_hint(task: &str) -> &'static str {
    match task {
        "backup" => "自動息屏備份中，請使用音量上／下鍵開關螢幕",
        "restore" => "自動息屏恢復中，請使用音量上／下鍵開關螢幕",
        _ => "自動息屏執行中，請使用音量上／下鍵開關螢幕",
    }
}
#[test]
fn power_key_mode_hints() {
    for (mode, job) in [("backup", "備份"), ("restore", "恢復"), ("generic", "執行")] {
        assert_eq!(
            power_hint(mode),
            format!("自動息屏{job}中，請使用音量上／下鍵開關螢幕")
        );
    }
}
fn emit_dark(dark: bool) {
    crate::native_ui::archive_event(if dark {
        "WEBUI_EVENT DISPLAY_DARK 1\n"
    } else {
        "WEBUI_EVENT DISPLAY_DARK 0\n"
    });
}
fn restore_display(marker: &Path) -> bool {
    if power("2").is_err() {
        let _ = log("DISPLAY_POWER_RESTORE_FAILED");
        return false;
    }
    emit_dark(false);
    if unlink(marker).is_err() {
        let _ = log("DISPLAY_POWER_MARKER_CLEANUP_FAILED");
        return false;
    }
    true
}

impl Drop for Screen {
    fn drop(&mut self) {
        if let Some((owner, h)) = self.pending.take() {
            drop(owner);
            let _ = h.join();
        }
        self.stop_watcher();
        if let Some(h) = self.display_events.take() {
            if h.join().unwrap_or(false) {
                self.dark = false;
            }
        }
        if self.dark {
            restore_display(&self.tmp.join(".display_power_restore_pending"));
        }
        let defer = setting("SPEEDBACKUP_DISPLAY_RESTORE_AFTER_DEBUG_PACK", "1") == "1"
            && env("SPEED_DEBUG_PACKED") != "1"
            && Path::new(&env("SPEED_DEBUG_RUN_DIR")).is_dir();
        if self.active && !defer && !timeout(&self.tmp, false) {
            let _ = log("DISPLAY_TIMEOUT_RESTORE_FAILED");
        }
    }
}
