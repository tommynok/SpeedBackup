//! Only dedicated keypads with reproducible capabilities can be grabbed.
use super::*;
use std::time::{Duration, Instant};
const POWER: u16 = 116;
const LONG: Duration = Duration::from_millis(800);
const NAME: &[u8] = b"SpeedBackup key relay";
extern "C" {
    fn ioctl(fd: i32, request: std::ffi::c_ulong, argp: *mut std::ffi::c_void) -> i32;
}
fn ctl(f: &File, request: u64, arg: usize) -> io::Result<usize> {
    let rc = unsafe { ioctl(f.as_raw_fd(), request as _, arg as *mut std::ffi::c_void) };
    if rc < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(rc as usize)
    }
}
fn bits(f: &File, cmd: u8, b: &mut [u8]) -> io::Result<usize> {
    ctl(
        f,
        0x80004500 | ((b.len() as u64) << 16) | cmd as u64,
        b.as_mut_ptr() as usize,
    )
}
fn eligible(name: &[u8], ev: u64) -> bool {
    let name = String::from_utf8_lossy(name).to_ascii_lowercase();
    // Watchdog/bark inputs report emergency holds on a separate device.
    !name.contains("bark")
        && !name.contains("watchdog")
        && !name.contains("uinput")
        && ev & 2 != 0
        && ev & !(1 | 2 | 16 | (1 << 20)) == 0
}
pub(super) fn virtual_keypad(f: &File) -> bool {
    let mut b = [0u8; 80];
    bits(f, 6, &mut b).is_ok() && b.starts_with(NAME)
}
fn set_bits(output: &File, cmd: u64, b: &[u8]) -> io::Result<()> {
    for (i, byte) in b.iter().enumerate() {
        for bit in 0..8 {
            if byte & (1 << bit) != 0 {
                ctl(output, cmd, i * 8 + bit)?;
            }
        }
    }
    Ok(())
}
#[derive(Default)]
struct Keys {
    pending: Option<Instant>,
    forwarded: bool,
    vol: u8,
}
#[derive(Debug, PartialEq)]
enum Action {
    Pass,
    Suppress,
    ReleasePower,
    Short,
}
impl Keys {
    fn input(&mut self, code: u16, value: i32, now: Instant) -> Action {
        if code == 114 || code == 115 {
            let bit = if code == 114 { DOWN } else { UP };
            if value == 0 {
                self.vol &= !bit
            } else {
                self.vol |= bit
            }
            if value != 0 && self.pending.take().is_some() {
                self.forwarded = true;
                return Action::ReleasePower;
            }
        }
        if code != POWER {
            return Action::Pass;
        }
        if self.forwarded {
            if value == 0 {
                self.forwarded = false
            }
            return Action::Pass;
        }
        if value == 1 && self.pending.is_none() {
            if self.vol != 0 {
                self.forwarded = true;
                return Action::Pass;
            }
            self.pending = Some(now);
        }
        if value == 0 {
            if let Some(start) = self.pending.take() {
                return if now.duration_since(start) >= LONG {
                    Action::ReleasePower
                } else {
                    Action::Short
                };
            }
        }
        Action::Suppress
    }
    fn due(&mut self, now: Instant) -> bool {
        if self.pending.is_some_and(|t| now.duration_since(t) >= LONG) {
            self.forwarded = true;
            self.pending = None;
            true
        } else {
            false
        }
    }
}
pub(super) struct Proxy {
    pub input: File,
    pub mask: u8,
    output: File,
    keys: Keys,
}
impl Drop for Proxy {
    fn drop(&mut self) {
        let _ = ctl(&self.input, 0x40044590, 0);
        let _ = ctl(&self.output, 0x5502, 0);
    }
}
impl Proxy {
    fn candidate() -> io::Result<(File, [u8; 96], u64)> {
        let mut entries = fs::read_dir("/dev/input")?.collect::<io::Result<Vec<_>>>()?;
        entries.sort_by_key(|e| {
            e.file_name()
                .to_string_lossy()
                .strip_prefix("event")
                .and_then(|i| i.parse::<u32>().ok())
                .unwrap_or(u32::MAX)
        });
        for entry in entries {
            if !entry.file_name().as_encoded_bytes().starts_with(b"event") {
                continue;
            }
            // A virtual helper may advertise a full keyboard including POWER
            // before the real PMIC. Ignore virtual inputs and detachable keyboards.
            let sys = Path::new("/sys/class/input").join(entry.file_name());
            if !sys
                .canonicalize()
                .is_ok_and(|p| p.starts_with("/sys/devices/platform"))
            {
                continue;
            }
            let Ok(input) = OpenOptions::new()
                .read(true)
                .custom_flags(IN_NONBLOCK | IN_CLOEXEC | O_NOFOLLOW_NATIVE)
                .open(entry.path())
            else {
                continue;
            };
            if !input.metadata()?.file_type().is_char_device() || virtual_keypad(&input) {
                continue;
            }
            let mut keys = [0u8; 96];
            let mut types = [0u8; 8];
            if bits(&input, 0x21, &mut keys).unwrap_or(0) < 15
                || keys[14] & 16 == 0
                || bits(&input, 0x20, &mut types).unwrap_or(0) < 4
            {
                continue;
            }
            let ev = u64::from_ne_bytes(types);
            // EV_SYN, EV_KEY, EV_MSC and EV_REP only. Never take touch, switches or relative axes.
            let mut name = [0u8; 128];
            if bits(&input, 6, &mut name).is_err() || !eligible(&name, ev) {
                continue;
            }
            return Ok((input, keys, ev));
        }
        Err(io::Error::other("no eligible power keypad"))
    }
    pub fn open() -> io::Result<Self> {
        let (input, keys, ev) = Self::candidate()?;
        let mut output = OpenOptions::new()
            .write(true)
            .custom_flags(IN_NONBLOCK | IN_CLOEXEC | O_NOFOLLOW_NATIVE)
            .open("/dev/uinput")?;
        if !output.metadata()?.file_type().is_char_device() {
            return Err(io::Error::other("not uinput"));
        }
        ctl(&output, 0x40045564, 1)?;
        set_bits(&output, 0x40045565, &keys)?;
        if ev & 16 != 0 {
            let mut msc = [0u8; 8];
            bits(&input, 0x24, &mut msc)?;
            ctl(&output, 0x40045564, 4)?;
            set_bits(&output, 0x40045568, &msc)?;
        }
        // Legacy uinput_user_dev: name, input_id, ff_effects_max, four ABS_CNT arrays.
        let mut desc = [0u8; 1116];
        desc[..NAME.len()].copy_from_slice(NAME);
        desc[80..82].copy_from_slice(&6u16.to_ne_bytes());
        output.write_all(&desc)?;
        ctl(&output, 0x5501, 0)?;
        let mut held = [0u8; 96];
        if bits(&input, 0x18, &mut held)? < 15 || held.iter().any(|&v| v != 0) {
            return Err(io::Error::other("keys held"));
        }
        ctl(&input, 0x40044590, 1)?;
        let proxy = Self {
            input,
            output,
            keys: Keys::default(),
            mask: keys[14] & (UP | DOWN),
        };
        // Do not adopt an in-flight press from before the grab.
        let mut discard = [0u8; 768];
        match (&proxy.input).read(&mut discard) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(proxy),
            _ => Err(io::Error::other("keypad busy")),
        }
    }
    pub fn timeout(&self) -> i32 {
        self.keys.pending.map_or(-1, |t| {
            LONG.saturating_sub(t.elapsed())
                .as_nanos()
                .div_ceil(1_000_000) as i32
        })
    }
    fn power_down(&mut self) -> io::Result<()> {
        let mut pair = [0u8; 48];
        pair[16] = 1;
        pair[18] = 116;
        pair[20] = 1;
        self.output.write_all(&pair)
    }
    pub fn timer(&mut self) -> io::Result<()> {
        if self.keys.due(Instant::now()) {
            self.power_down()?
        }
        Ok(())
    }
    pub fn frame(&mut self, frame: &[u8], own: bool) -> io::Result<bool> {
        let kind = u16::from_ne_bytes([frame[16], frame[17]]);
        let code = u16::from_ne_bytes([frame[18], frame[19]]);
        let value = i32::from_ne_bytes(frame[20..24].try_into().unwrap());
        if kind == 0 && code == 3 {
            return Err(io::Error::other("input queue overrun"));
        }
        if kind == 1 && (own || matches!(code, 114 | 115)) {
            match self.keys.input(code, value, Instant::now()) {
                Action::Pass => (),
                Action::ReleasePower => self.power_down()?,
                Action::Short => return Ok(true),
                Action::Suppress => return Ok(false),
            }
        }
        if own {
            self.output.write_all(frame)?
        }
        Ok(false)
    }
}
#[derive(Default)]
pub(super) struct Wake {
    pub dark: bool,
    pub power_toggle: bool,
    cooldown: Option<Instant>,
}
impl Wake {
    pub fn key(&mut self, key: Key, now: Instant) -> Option<bool> {
        if self.power_toggle {
            return match key {
                Key::Short => {
                    if self.cooldown.is_some_and(|until| now < until) {
                        return None;
                    }
                    self.cooldown = Some(now + Duration::from_millis(250));
                    Some(self.dark)
                }
                Key::Unavailable => Some(true),
                Key::Up | Key::Down => None,
            };
        }
        match key {
            Key::Short => {
                if self.cooldown.is_some_and(|until| now < until) {
                    return None;
                }
                self.cooldown = Some(now + Duration::from_secs(10));
                Some(true)
            }
            Key::Down => Some(false),
            Key::Up | Key::Unavailable => Some(true),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "briefly open and release physical keypad on a dedicated test device"]
    fn keypad_acquire_release() -> io::Result<()> {
        for _ in 0..2 {
            drop(Proxy::open()?);
        }
        Ok(())
    }
    #[test]
    #[ignore = "requires Android physical keypad, read only"]
    fn physical_input_probe() -> io::Result<()> {
        let (file, keys, ev) = Proxy::candidate()?;
        let mut name = [0; 128];
        let n = bits(&file, 6, &mut name)?;
        assert_ne!(keys[14] & 16, 0);
        assert_eq!(ev & 8, 0);
        println!(
            "physical keypad={}",
            String::from_utf8_lossy(&name[..n]).trim_end_matches(char::from(0))
        );
        Ok(())
    }
    #[test]
    fn only_keypads() {
        assert!(eligible(b"pmic_pwrkey", 3));
        assert!(!eligible(b"uinput-keyboard", 3));
        assert!(!eligible(b"touch", 3 | 8));
        assert!(!eligible(b"pmic_pwrkey_bark", 3));
    }
    #[test]
    fn short_long_combo() {
        let t = Instant::now();
        let mut k = Keys::default();
        assert_eq!(k.input(POWER, 1, t), Action::Suppress);
        assert_eq!(
            k.input(POWER, 0, t + Duration::from_millis(799)),
            Action::Short
        );
        k.input(POWER, 1, t);
        assert!(k.due(t + LONG));
        assert_eq!(k.input(POWER, 0, t + LONG), Action::Pass);
        k.input(POWER, 1, t);
        assert_eq!(k.input(POWER, 0, t + LONG), Action::ReleasePower);
        k.input(POWER, 1, t);
        assert_eq!(k.input(114, 1, t), Action::ReleasePower);
        assert_eq!(k.input(POWER, 0, t), Action::Pass);
        assert_eq!(k.input(POWER, 1, t), Action::Pass);
    }
    #[test]
    fn volume_mode_power_wake_stays_lit_with_cooldown() {
        let t = Instant::now();
        let at = |s| t + Duration::from_secs(s);
        let mut w = Wake {
            dark: true,
            ..Default::default()
        };
        assert_eq!(w.key(Key::Short, t), Some(true));
        w.dark = false;
        assert_eq!(w.key(Key::Short, at(2)), None);
        assert_eq!(w.key(Key::Down, at(3)), Some(false));
        w.dark = true;
        assert_eq!(w.key(Key::Short, at(9)), None);
        assert_eq!(w.key(Key::Short, at(10)), Some(true));
        assert_eq!(w.key(Key::Up, at(11)), Some(true));
    }
    #[test]
    fn power_toggle_switches_dark_and_lit() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut w = Wake {
            dark: true,
            power_toggle: true,
            ..Default::default()
        };
        assert_eq!(w.key(Key::Up, t), None);
        assert_eq!(w.key(Key::Down, t), None);
        assert_eq!(w.key(Key::Short, t), Some(true));
        w.dark = false;
        assert_eq!(w.key(Key::Short, ms(100)), None);
        assert_eq!(w.key(Key::Short, ms(300)), Some(false));
        w.dark = true;
        assert_eq!(w.key(Key::Short, ms(600)), Some(true));
        assert_eq!(w.key(Key::Unavailable, ms(650)), Some(true));
    }
}
