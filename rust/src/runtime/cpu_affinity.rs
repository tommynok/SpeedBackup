//! Called only at dedicated worker entry points, before spawning threads.
use std::{fs, mem, sync::Once};

type Decision<T> = Result<T, &'static str>;
const CAPACITY_THRESHOLD: u64 = 65;
const FREQUENCY_THRESHOLD: u64 = 85;

#[derive(Clone, Copy)]
pub(crate) enum Job {
    Guard,
    Transfer,
}

fn choose(
    job: Job,
    allowed: &[usize],
    mut read: impl FnMut(usize, &str) -> Option<u32>,
) -> Decision<Vec<usize>> {
    if allowed.len() < 2 {
        return Err("allowed");
    }
    // Never mix frequencies and capacities. A partial topology is not a mask.
    let (scores, threshold) = [
        ("cpu_capacity", CAPACITY_THRESHOLD),
        ("cpufreq/cpuinfo_max_freq", FREQUENCY_THRESHOLD),
    ]
    .into_iter()
    .find_map(|(file, threshold)| {
        allowed
            .iter()
            .map(|&i| read(i, file).filter(|v| *v != 0))
            .collect::<Option<Vec<_>>>()
            .map(|scores| (scores, threshold))
    })
    .ok_or("sysfs")?;
    let min = *scores.iter().min().ok_or("empty")?;
    let max = *scores.iter().max().ok_or("empty")?;
    if u64::from(min) * 100 >= u64::from(max) * threshold {
        return Err("homogeneous");
    }
    let selected: Vec<_> = allowed
        .iter()
        .copied()
        .zip(scores)
        .filter_map(|(cpu, value)| (u64::from(value) * 100 > u64::from(min) * 110).then_some(cpu))
        .collect();
    if selected.len()
        < match job {
            Job::Guard => 2,
            Job::Transfer => 4,
        }
    {
        return Err("too_few");
    }
    Ok(selected)
}

fn current() -> Decision<Vec<usize>> {
    let mut set: libc::cpu_set_t = unsafe { mem::zeroed() };
    if unsafe { libc::sched_getaffinity(0, mem::size_of_val(&set), &mut set) } != 0 {
        return Err("getaffinity");
    }
    Ok((0..libc::CPU_SETSIZE as usize)
        .filter(|&i| unsafe { libc::CPU_ISSET(i, &set) })
        .collect())
}

fn apply(job: Job) -> Decision<Vec<usize>> {
    // Intentional opt-out: unknown nonempty policy values also leave scheduling
    // alone. This is an optimisation only, never an admission/security decision.
    if let Some(raw) = std::env::var_os("low_battery_mode") {
        if !matches!(
            raw.to_string_lossy().trim().to_ascii_lowercase().as_str(),
            "" | "0" | "false" | "off" | "no"
        ) {
            return Err("low_battery");
        }
    }
    let allowed = current()?;
    let cpus = choose(job, &allowed, |i, file| {
        fs::read_to_string(format!("/sys/devices/system/cpu/cpu{i}/{file}"))
            .ok()?
            .trim()
            .parse()
            .ok()
    })?;
    if current()? != allowed {
        return Err("cpuset_changed");
    }
    let mut set: libc::cpu_set_t = unsafe { mem::zeroed() };
    for &i in &cpus {
        unsafe { libc::CPU_SET(i, &mut set) }
    }
    if unsafe { libc::sched_setaffinity(0, mem::size_of_val(&set), &set) } != 0 {
        return Err("setaffinity");
    }
    if current().as_ref() != Ok(&cpus) {
        // Hotplug or cpuset race. Revert to the original mask; the kernel
        // still intersects it with the current online cpuset.
        unsafe { libc::CPU_ZERO(&mut set) };
        for i in allowed {
            unsafe { libc::CPU_SET(i, &mut set) }
        }
        unsafe { libc::sched_setaffinity(0, mem::size_of_val(&set), &set) };
        return Err("readback");
    }
    Ok(cpus)
}

pub(crate) fn worker(job: Job) {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let line = match apply(job) {
            Ok(cpus) => format!(
                "CPU_AFFINITY_APPLIED cpus={}",
                cpus.iter()
                    .map(usize::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            Err(reason) => format!("CPU_AFFINITY_SKIPPED reason={reason}"),
        };
        #[cfg(target_os = "android")]
        if let Ok(msg) = std::ffi::CString::new(line) {
            #[link(name = "log")]
            unsafe extern "C" {
                fn __android_log_write(
                    priority: i32,
                    tag: *const libc::c_char,
                    text: *const libc::c_char,
                ) -> i32;
            }
            unsafe {
                __android_log_write(4, c"SpeedBackupCPU".as_ptr(), msg.as_ptr());
            }
        }
        #[cfg(not(target_os = "android"))]
        let _ = line;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    // Simulated scores exercise each layout, not a model lookup table.
    // 'first' is the first fast CPU, or None for a homogeneous topology.
    #[test]
    fn soc_layout_matrix() {
        let layouts: &[(&str, &[u32], Option<usize>)] = &[
            ("9T", &[492, 492, 492, 492, 492, 492, 1024, 1024], Some(6)),
            (
                "SD695",
                &[440, 440, 440, 440, 440, 440, 1024, 1024],
                Some(6),
            ),
            (
                "SD680",
                &[498, 498, 498, 498, 1024, 1024, 1024, 1024],
                Some(4),
            ),
            ("SD865", &[350, 350, 350, 350, 780, 780, 780, 1024], Some(4)),
            ("SD888", &[360, 360, 360, 360, 800, 800, 800, 1024], Some(4)),
            ("13", &[280, 280, 280, 855, 855, 855, 855, 1024], Some(3)),
            ("8Gen3", &[330, 330, 790, 790, 790, 855, 855, 1024], Some(2)),
            (
                "8sGen4",
                &[550, 550, 780, 780, 850, 850, 850, 1024],
                Some(2),
            ),
            ("Oryon", &[762, 762, 762, 762, 762, 762, 1024, 1024], None),
            ("G99", &[490, 490, 490, 490, 490, 490, 1024, 1024], Some(6)),
            (
                "D7200",
                &[380, 380, 380, 380, 380, 380, 1024, 1024],
                Some(6),
            ),
            (
                "D8100",
                &[430, 430, 430, 430, 1024, 1024, 1024, 1024],
                Some(4),
            ),
            ("D8300", &[410, 410, 410, 410, 930, 930, 930, 1024], Some(4)),
            ("D8400", &[502, 502, 502, 502, 880, 880, 880, 1024], Some(4)),
            (
                "D9300/9400",
                &[580, 580, 580, 580, 880, 880, 880, 1024],
                Some(4),
            ),
            (
                "Tensor G3",
                &[360, 360, 360, 360, 760, 760, 760, 760, 1024],
                Some(4),
            ),
            (
                "Exynos 2400",
                &[350, 350, 350, 350, 740, 740, 740, 850, 850, 1024],
                Some(4),
            ),
            (
                "Kirin 9000S",
                &[380, 380, 380, 380, 700, 700, 700, 700, 700, 700, 1024, 1024],
                Some(4),
            ),
            ("equal", &[777; 12], None),
            (
                "tolerance",
                &[500, 501, 549, 550, 551, 750, 950, 1024],
                Some(4),
            ),
            (
                "capacity boundary",
                &[650, 650, 1000, 1000, 1000, 1000],
                None,
            ),
            ("one fast", &[380, 380, 380, 1024], Some(3)),
            ("three fast", &[380, 380, 800, 900, 1024], Some(2)),
        ];
        for &(name, scores, first) in layouts {
            let allowed: Vec<_> = (0..scores.len()).collect();
            for (job, required) in [(Job::Guard, 2), (Job::Transfer, 4)] {
                let expect = first
                    .filter(|&i| scores.len() - i >= required)
                    .map(|i| allowed[i..].to_vec());
                let result = choose(job, &allowed, |i, file| {
                    assert_eq!(file, "cpu_capacity");
                    Some(scores[i])
                });
                assert_eq!(result.ok(), expect, "{name}, minimum={required}");
            }
        }
    }

    #[test]
    fn hotplug_and_frequency_fallback() {
        for job in [Job::Guard, Job::Transfer] {
            let scores = [280, 280, 280, 855, 855, 855, 855, 1024];
            let allowed: Vec<_> = (0..=6).collect();
            assert_eq!(
                choose(job, &allowed, |i, _| Some(scores[i])).unwrap(),
                [3, 4, 5, 6]
            );
            assert_eq!(
                choose(job, &[0, 1, 2, 7], |i, _| Some(scores[i])),
                Err("too_few")
            );
            let allowed = [0, 1, 2, 3, 4, 5, 6, 7];
            for missing in [true, false] {
                let fallback = choose(job, &allowed, |i, file| {
                    if file == "cpu_capacity" {
                        return if missing { None } else { Some(0) };
                    }
                    assert_eq!(file, "cpufreq/cpuinfo_max_freq");
                    Some(if i < 6 { 1804800 } else { 2208000 })
                });
                match job {
                    Job::Guard => assert_eq!(fallback.unwrap(), [6, 7]),
                    Job::Transfer => assert_eq!(fallback, Err("too_few")),
                }
            }
            assert_eq!(
                choose(job, &allowed, |i, file| (file != "cpu_capacity")
                    .then_some(if i < 4 { 850 } else { 1000 })),
                Err("homogeneous")
            );
            assert_eq!(
                choose(job, &allowed, |i, file| (file != "cpu_capacity")
                    .then_some(if i < 4 { 849 } else { 1000 }))
                .unwrap(),
                [4, 5, 6, 7]
            );
            assert_eq!(
                choose(job, &allowed, |i, file| {
                    if file == "cpu_capacity" && i == 0 || file != "cpu_capacity" && i == 1 {
                        None
                    } else {
                        Some(500)
                    }
                }),
                Err("sysfs")
            );
            assert_eq!(
                choose(job, &[0, 2, 5, 9, 11, 15], |i, _| Some(if i < 5 {
                    300
                } else {
                    1000
                }))
                .unwrap(),
                [5, 9, 11, 15]
            );
        }
    }
    #[test]
    #[ignore = "run in a dedicated Android test process"]
    fn live_affinity_inheritance() {
        let job = match std::env::var("SB_TEST_ROLE").as_deref() {
            Ok("guard") => Job::Guard,
            Ok("transfer") => Job::Transfer,
            _ => return,
        };
        let before = current().unwrap();
        worker(job);
        let actual = current().unwrap();
        assert!(actual.iter().all(|i| before.contains(i)));
        assert_eq!(std::thread::spawn(current).join().unwrap().unwrap(), actual);
        let child = std::process::Command::new("/system/bin/cat")
            .arg("/proc/self/status")
            .output()
            .unwrap();
        let read = |buf: &str| {
            buf.lines()
                .find(|s| s.starts_with("Cpus_allowed_list:"))
                .unwrap()
                .to_owned()
        };
        let self_mask = read(&fs::read_to_string("/proc/thread-self/status").unwrap());
        assert_eq!(read(&String::from_utf8(child.stdout).unwrap()), self_mask);
        println!("AFFINITY before={before:?} after={actual:?} child={self_mask}");
    }

    #[test]
    fn topology() {
        let all = [0, 1, 2, 3, 4, 5, 6, 7];
        let mixed = [350, 350, 350, 750, 750, 750, 750, 1024];
        assert_eq!(
            choose(Job::Guard, &all, |i, _| Some(mixed[i])).unwrap(),
            [3, 4, 5, 6, 7]
        );
        assert_eq!(
            choose(Job::Guard, &all, |i, _| Some(
                [820, 820, 820, 900, 900, 900, 950, 1024][i]
            )),
            Err("homogeneous")
        );
        assert_eq!(
            choose(Job::Guard, &[0, 1, 7], |i, _| Some(mixed[i])),
            Err("too_few")
        );
        assert_eq!(
            choose(Job::Guard, &[0, 3, 6], |i, _| Some(mixed[i])).unwrap(),
            [3, 6]
        );
        assert!(choose(Job::Guard, &[], |_, _| None).is_err());
        assert!(choose(Job::Guard, &all, |_, _| None).is_err());
        assert!(choose(Job::Guard, &all, |_, _| Some(0)).is_err());
        assert_eq!(
            choose(Job::Guard, &all, |i, file| if file == "cpu_capacity" {
                (i != 1).then_some(2)
            } else {
                Some(mixed[i])
            })
            .unwrap(),
            [3, 4, 5, 6, 7]
        );
    }
}
