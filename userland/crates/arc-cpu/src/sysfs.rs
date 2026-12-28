//! The kernel's view of the CPU, read from (and written to) /sys and /proc
//! under a root that tests move to a made-up tree.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// cpufreq's one policy (the three A7s share a clock: opp-shared).
pub const POLICY: &str = "sys/devices/system/cpu/cpu0/cpufreq";
/// On when cpufreq may use the boost (turbo-mode) frequencies.
pub const BOOST: &str = "sys/devices/system/cpu/cpufreq/boost";
pub const ONLINE: &str = "sys/devices/system/cpu/online";
pub const THERMAL: &str = "sys/class/thermal";
pub const CPUINFO: &str = "proc/cpuinfo";

/// A root directory everything is read under: `/` on the board.
#[derive(Debug, Clone)]
pub struct Sys {
    root: PathBuf,
}

impl Sys {
    pub fn new(root: impl Into<PathBuf>) -> Sys {
        Sys { root: root.into() }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.root.join(rel.trim_start_matches('/'))
    }

    /// A file's contents, trimmed; None if it is missing or unreadable.
    pub fn read(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.path(rel)).ok().map(|s| s.trim().to_string())
    }

    pub fn write(&self, rel: &str, value: &str) -> io::Result<()> {
        fs::write(self.path(rel), value).map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", self.path(rel).display())))
    }

    pub fn exists(&self, rel: &str) -> bool {
        self.path(rel).exists()
    }

    fn read_u32(&self, rel: &str) -> Option<u32> {
        self.read(rel)?.parse().ok()
    }

    /// cpufreq's policy, or None when no cpufreq driver runs.
    pub fn policy(&self) -> Option<Policy> {
        if !self.exists(POLICY) {
            return None;
        }
        let f = |name: &str| self.read(&format!("{POLICY}/{name}"));
        Some(Policy {
            governor: f("scaling_governor").unwrap_or_default(),
            governors: f("scaling_available_governors").map(|s| words(&s)).unwrap_or_default(),
            available: f("scaling_available_frequencies").map(|s| khz_list(&s)).unwrap_or_default(),
            boost_freqs: f("scaling_boost_frequencies").map(|s| khz_list(&s)).unwrap_or_default(),
            max: f("scaling_max_freq").and_then(|s| s.parse().ok()).unwrap_or(0),
            min: f("scaling_min_freq").and_then(|s| s.parse().ok()).unwrap_or(0),
            cpuinfo_max: f("cpuinfo_max_freq").and_then(|s| s.parse().ok()).unwrap_or(0),
            boost: self.read(BOOST).map(|s| s == "1"),
        })
    }

    /// The CPUs that are online (from "0-2").
    pub fn online(&self) -> Vec<usize> {
        self.read(ONLINE).map(|s| cpu_list(&s)).unwrap_or_else(|| vec![0])
    }

    /// One CPU's current frequency in kHz, as cpufreq has set it.
    pub fn cur_khz(&self, cpu: usize) -> Option<u32> {
        self.read_u32(&format!("sys/devices/system/cpu/cpu{cpu}/cpufreq/scaling_cur_freq"))
    }

    /// The thermal zones, with their trip points.
    pub fn zones(&self) -> Vec<Zone> {
        let mut out = Vec::new();
        for i in 0..32 {
            let d = format!("{THERMAL}/thermal_zone{i}");
            if !self.exists(&d) {
                continue;
            }
            let mut trips = Vec::new();
            for t in 0..16 {
                let (Some(kind), Some(temp)) = (
                    self.read(&format!("{d}/trip_point_{t}_type")),
                    self.read(&format!("{d}/trip_point_{t}_temp")).and_then(|s| s.parse().ok()),
                ) else {
                    break;
                };
                trips.push(Trip { kind, millic: temp });
            }
            out.push(Zone {
                kind: self.read(&format!("{d}/type")).unwrap_or_default(),
                millic: self.read(&format!("{d}/temp")).and_then(|s| s.parse().ok()),
                trips,
            });
        }
        out
    }

    /// The SoC's temperature in milli-degrees: soc-thermal, or the first zone.
    pub fn soc_millic(&self) -> Option<i32> {
        let zones = self.zones();
        zones.iter().find(|z| z.kind == "soc-thermal").or(zones.first()).and_then(|z| z.millic)
    }

    /// The CPU cooling device (cpufreq-cpu0): its state and how many it has.
    pub fn cpu_cooling(&self) -> Option<(u32, u32)> {
        for i in 0..32 {
            let d = format!("{THERMAL}/cooling_device{i}");
            if !self.exists(&d) {
                continue;
            }
            if self.read(&format!("{d}/type")).is_some_and(|t| t.starts_with("cpufreq")) {
                return Some((self.read_u32(&format!("{d}/cur_state"))?, self.read_u32(&format!("{d}/max_state"))?));
            }
        }
        None
    }

    /// The chip's serial number (/proc/cpuinfo's Serial, from its OTP).
    pub fn serial(&self) -> Option<String> {
        let info = self.read(CPUINFO)?;
        info.lines().find_map(|l| {
            let (k, v) = l.split_once(':')?;
            (k.trim() == "Serial").then(|| v.trim().to_string()).filter(|v| !v.is_empty() && v.chars().all(|c| c.is_ascii_alphanumeric()))
        })
    }
}

/// cpufreq's policy as sysfs shows it. Frequencies are in kHz.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Policy {
    pub governor: String,
    pub governors: Vec<String>,
    /// The frequencies usable without boost (sorted).
    pub available: Vec<u32>,
    /// The turbo-mode frequencies, usable only with boost on (sorted).
    pub boost_freqs: Vec<u32>,
    /// The effective maximum (after thermal and other caps).
    pub max: u32,
    pub min: u32,
    pub cpuinfo_max: u32,
    /// None when the driver has no boost frequencies at all.
    pub boost: Option<bool>,
}

impl Policy {
    /// The highest frequency that needs no boost.
    pub fn base_max(&self) -> u32 {
        self.available.iter().copied().max().unwrap_or(0)
    }

    /// Every frequency the kernel offers, boost included, sorted.
    pub fn all(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.available.iter().chain(&self.boost_freqs).copied().collect();
        v.sort_unstable();
        v.dedup();
        v
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Zone {
    pub kind: String,
    pub millic: Option<i32>,
    pub trips: Vec<Trip>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trip {
    pub kind: String,
    pub millic: i32,
}

fn words(s: &str) -> Vec<String> {
    s.split_whitespace().map(str::to_string).collect()
}

/// "600000 800000 1008000" -> sorted kHz.
pub fn khz_list(s: &str) -> Vec<u32> {
    let mut v: Vec<u32> = s.split_whitespace().filter_map(|w| w.parse().ok()).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// "0-2,4" -> [0, 1, 2, 4]. Nonsense parts are skipped.
pub fn cpu_list(s: &str) -> Vec<usize> {
    let mut v = Vec::new();
    for part in s.trim().split(',') {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                    if a <= b && b < 1024 {
                        v.extend(a..=b);
                    }
                }
            }
            None => {
                if let Ok(c) = part.trim().parse::<usize>() {
                    if c < 1024 {
                        v.push(c);
                    }
                }
            }
        }
    }
    v.sort_unstable();
    v.dedup();
    v
}

/// A made-up board for tests: a root with the files given, relative paths.
pub fn fake_tree(dir: &Path, files: &[(&str, &str)]) {
    for (rel, content) in files {
        let p = dir.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, content).unwrap();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh empty directory under the system's temp dir.
    pub fn tmp(name: &str) -> PathBuf {
        static N: AtomicUsize = AtomicUsize::new(0);
        let d = std::env::temp_dir().join(format!(
            "arc-cpu-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// The Arc as 1.8.0 should show it: cpufreq with three boost OPPs.
    pub fn arc(dir: &Path) {
        fake_tree(
            dir,
            &[
                (&format!("{POLICY}/scaling_governor"), "ondemand\n"),
                (&format!("{POLICY}/scaling_available_governors"), "ondemand userspace performance\n"),
                (&format!("{POLICY}/scaling_available_frequencies"), "600000 800000 1008000 1200000 \n"),
                (&format!("{POLICY}/scaling_boost_frequencies"), "1296000 1416000 1512000 \n"),
                (&format!("{POLICY}/scaling_max_freq"), "1200000\n"),
                (&format!("{POLICY}/scaling_min_freq"), "600000\n"),
                (&format!("{POLICY}/cpuinfo_max_freq"), "1200000\n"),
                ("sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq", "1200000\n"),
                ("sys/devices/system/cpu/cpu1/cpufreq/scaling_cur_freq", "1200000\n"),
                ("sys/devices/system/cpu/cpu2/cpufreq/scaling_cur_freq", "1200000\n"),
                (BOOST, "0\n"),
                (ONLINE, "0-2\n"),
                ("sys/class/thermal/thermal_zone0/type", "soc-thermal\n"),
                ("sys/class/thermal/thermal_zone0/temp", "48250\n"),
                ("sys/class/thermal/thermal_zone0/trip_point_0_type", "critical\n"),
                ("sys/class/thermal/thermal_zone0/trip_point_0_temp", "115000\n"),
                ("sys/class/thermal/thermal_zone0/trip_point_1_type", "passive\n"),
                ("sys/class/thermal/thermal_zone0/trip_point_1_temp", "80000\n"),
                ("sys/class/thermal/cooling_device0/type", "cpufreq-cpu0\n"),
                ("sys/class/thermal/cooling_device0/cur_state", "0\n"),
                ("sys/class/thermal/cooling_device0/max_state", "6\n"),
                (CPUINFO, "processor\t: 0\nmodel name\t: ARMv7 Processor rev 5 (v7l)\n\nHardware\t: Generic DT based system\nSerial\t\t: 4e5a1c2b3d4f5a6b\n"),
            ],
        );
    }

    #[test]
    fn reads_the_policy() {
        let d = tmp("policy");
        arc(&d);
        let s = Sys::new(&d);
        let p = s.policy().unwrap();
        assert_eq!(p.governor, "ondemand");
        assert_eq!(p.available, vec![600_000, 800_000, 1_008_000, 1_200_000]);
        assert_eq!(p.boost_freqs, vec![1_296_000, 1_416_000, 1_512_000]);
        assert_eq!(p.base_max(), 1_200_000);
        assert_eq!(p.all().len(), 7);
        assert_eq!(p.boost, Some(false));
        assert_eq!(s.online(), vec![0, 1, 2]);
        assert_eq!(s.cur_khz(2), Some(1_200_000));
        assert_eq!(s.soc_millic(), Some(48_250));
        assert_eq!(s.cpu_cooling(), Some((0, 6)));
        assert_eq!(s.serial().as_deref(), Some("4e5a1c2b3d4f5a6b"));
        let z = &s.zones()[0];
        assert_eq!(z.trips, vec![Trip { kind: "critical".into(), millic: 115_000 }, Trip { kind: "passive".into(), millic: 80_000 }]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_board_without_cpufreq() {
        let d = tmp("bare");
        let s = Sys::new(&d);
        assert_eq!(s.policy(), None);
        assert_eq!(s.online(), vec![0]);
        assert_eq!(s.soc_millic(), None);
        assert_eq!(s.serial(), None);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn lists() {
        assert_eq!(cpu_list("0-2"), vec![0, 1, 2]);
        assert_eq!(cpu_list("2,0, 1-1,x,5-3"), vec![0, 1, 2]);
        assert_eq!(khz_list("1200000 600000 x 600000"), vec![600_000, 1_200_000]);
    }
}
