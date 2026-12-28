//! `sys.status`, and the CPU temperature for the Status topic.
//!
//! Everything is read from /proc and /sys under a root directory (`/` on the
//! board, a made-up tree in the tests).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::request::round;

/// The board's files, under `root`.
pub struct Sys {
    root: PathBuf,
    /// The directory whose free space is reported (`/data`).
    data: PathBuf,
    cpu: Mutex<CpuLoad>,
}

#[derive(Default)]
struct CpuLoad {
    /// Per core: (busy, total) jiffies at the last sample.
    last: Vec<(u64, u64)>,
    /// Per core, 0–1, between the last two samples.
    load: Vec<f64>,
}

/// Per-core (busy, total) jiffies from /proc/stat's `cpuN` lines.
pub fn parse_stat(text: &str) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let mut f = line.split_whitespace();
        let Some(name) = f.next() else { continue };
        let Some(n) = name.strip_prefix("cpu").filter(|n| !n.is_empty()).and_then(|n| n.parse::<usize>().ok()) else {
            continue;
        };
        let v: Vec<u64> = f.filter_map(|x| x.parse().ok()).collect();
        if v.len() < 4 {
            continue;
        }
        // user nice system idle iowait irq softirq steal
        let idle = v[3] + v.get(4).copied().unwrap_or(0);
        let total: u64 = v.iter().take(8).sum();
        if out.len() <= n {
            out.resize(n + 1, (0, 0));
        }
        out[n] = (total - idle.min(total), total);
    }
    out
}

/// Load per core between two samples, 0–1.
pub fn loads(prev: &[(u64, u64)], now: &[(u64, u64)]) -> Vec<f64> {
    now.iter()
        .enumerate()
        .map(|(i, &(busy, total))| {
            let (pb, pt) = prev.get(i).copied().unwrap_or((0, 0));
            let dt = total.saturating_sub(pt);
            if dt == 0 {
                0.0
            } else {
                (busy.saturating_sub(pb) as f64 / dt as f64).clamp(0.0, 1.0)
            }
        })
        .collect()
}

impl Sys {
    pub fn new(root: impl Into<PathBuf>, data: impl Into<PathBuf>) -> Sys {
        Sys { root: root.into(), data: data.into(), cpu: Mutex::new(CpuLoad::default()) }
    }

    fn path(&self, p: &str) -> PathBuf {
        self.root.join(p.trim_start_matches('/'))
    }

    fn read(&self, p: &str) -> Option<String> {
        fs::read_to_string(self.path(p)).ok()
    }

    /// Take a /proc/stat sample; call about once a second.
    pub fn sample_cpu(&self) {
        let Some(text) = self.read("/proc/stat") else { return };
        let now = parse_stat(&text);
        let mut c = self.cpu.lock().unwrap();
        if !c.last.is_empty() {
            c.load = loads(&c.last, &now);
        }
        c.last = now;
    }

    /// Seconds since boot.
    pub fn uptime_s(&self) -> Option<f64> {
        self.read("/proc/uptime")?.split_whitespace().next()?.parse().ok()
    }

    /// The SoC's temperature (thermal zone 0), °C; NaN when unknown.
    pub fn cpu_temp_c(&self) -> f64 {
        self.read("/sys/class/thermal/thermal_zone0/temp")
            .and_then(|t| t.trim().parse::<f64>().ok())
            .map_or(f64::NAN, |m| m / 1000.0)
    }

    /// Every thermal zone: its type and °C.
    fn temps(&self) -> Vec<Value> {
        let mut out = Vec::new();
        for n in 0..16 {
            let dir = format!("/sys/class/thermal/thermal_zone{n}");
            let Some(t) = self.read(&format!("{dir}/temp")).and_then(|t| t.trim().parse::<f64>().ok()) else {
                continue;
            };
            let kind = self.read(&format!("{dir}/type")).map(|s| s.trim().to_string()).unwrap_or_default();
            out.push(json!({ "zone": n, "type": kind, "c": round(t / 1000.0, 1) }));
        }
        out
    }

    /// Per core: online cores' current frequency in MHz (null when cpufreq
    /// does not say), and the load from the last two samples.
    fn cores(&self) -> Vec<Value> {
        let load = self.cpu.lock().unwrap().load.clone();
        let present = self
            .read("/sys/devices/system/cpu/present")
            .and_then(|s| crate::affinity::parse_cpus(s.trim()).ok())
            .unwrap_or_else(|| (0..load.len().max(1)).collect());
        present
            .iter()
            .map(|&n| {
                let base = format!("/sys/devices/system/cpu/cpu{n}/cpufreq");
                let khz = |f: &str| self.read(&format!("{base}/{f}")).and_then(|s| s.trim().parse::<f64>().ok());
                json!({
                    "cpu": n,
                    "load": load.get(n).map(|l| round(*l, 3)),
                    "mhz": khz("scaling_cur_freq").map(|k| round(k / 1000.0, 0)),
                    "max_mhz": khz("scaling_max_freq").map(|k| round(k / 1000.0, 0)),
                    "governor": self.read(&format!("{base}/scaling_governor")).map(|s| s.trim().to_string()),
                })
            })
            .collect()
    }

    fn meminfo(&self) -> Value {
        let text = self.read("/proc/meminfo").unwrap_or_default();
        let kb = |key: &str| {
            text.lines()
                .find_map(|l| l.strip_prefix(key).and_then(|r| r.strip_prefix(':')))
                .and_then(|r| r.split_whitespace().next()?.parse::<u64>().ok())
        };
        json!({ "total_kb": kb("MemTotal"), "available_kb": kb("MemAvailable"), "free_kb": kb("MemFree") })
    }

    fn versions(&self) -> Value {
        let text = self.read("/etc/catalyst/version").unwrap_or_default();
        let get = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('='))).map(str::to_string);
        json!({
            "os": get("version"),
            "build": get("build"),
            "kernel": self.read("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()),
            "arc_jobs": env!("CARGO_PKG_VERSION"),
        })
    }

    /// `sys.status`.
    pub fn status(&self) -> Value {
        let loadavg: Vec<f64> = self
            .read("/proc/loadavg")
            .map(|s| s.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect())
            .unwrap_or_default();
        let t = self.cpu_temp_c();
        json!({
            "uptime_s": self.uptime_s().map(|u| round(u, 1)),
            "loadavg": loadavg,
            "cores": self.cores(),
            "cpu_temp_c": if t.is_finite() { json!(round(t, 1)) } else { Value::Null },
            "temps": self.temps(),
            "memory": self.meminfo(),
            "disk": disk(&self.data),
            "versions": self.versions(),
        })
    }
}

/// Free and total space of the filesystem holding `dir`.
fn disk(dir: &Path) -> Value {
    match statvfs(dir) {
        Some((total, free)) => json!({ "path": dir.display().to_string(), "total_bytes": total, "free_bytes": free }),
        None => json!({ "path": dir.display().to_string(), "total_bytes": null, "free_bytes": null }),
    }
}

#[cfg(unix)]
fn statvfs(dir: &Path) -> Option<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a zeroed statvfs for the kernel to fill.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = st.f_frsize as u64;
    Some((st.f_blocks as u64 * frsize, st.f_bavail as u64 * frsize))
}

#[cfg(not(unix))]
fn statvfs(_: &Path) -> Option<(u64, u64)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT1: &str = "cpu  10 0 10 80 0 0 0 0 0 0\ncpu0 5 0 5 40 0 0 0 0 0 0\ncpu1 5 0 5 40 0 0 0 0 0 0\nintr 1 2 3\n";
    const STAT2: &str = "cpu  60 0 10 130 0 0 0 0 0 0\ncpu0 55 0 5 40 0 0 0 0 0 0\ncpu1 5 0 5 90 0 0 0 0 0 0\n";

    #[test]
    fn per_core_load_comes_from_two_samples() {
        assert_eq!(parse_stat(STAT1), vec![(10, 50), (10, 50)]);
        assert_eq!(loads(&parse_stat(STAT1), &parse_stat(STAT2)), vec![1.0, 0.0]);
        assert_eq!(loads(&[], &[(0, 0)]), vec![0.0]);
    }

    fn board() -> (PathBuf, Sys) {
        let root = std::env::temp_dir().join(format!("arc-jobs-sys-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = fs::remove_dir_all(&root);
        let w = |p: &str, s: &str| {
            let p = root.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, s).unwrap();
        };
        w("proc/uptime", "1234.56 2000.00\n");
        w("proc/loadavg", "0.15 0.10 0.05 1/80 321\n");
        w("proc/meminfo", "MemTotal:         124000 kB\nMemFree:  10000 kB\nMemAvailable:      81920 kB\n");
        w("proc/stat", STAT1);
        w("proc/sys/kernel/osrelease", "6.1.99\n");
        w("etc/catalyst/version", "version=1.8.0-arc\nbuild=7\n");
        w("sys/class/thermal/thermal_zone0/temp", "48250\n");
        w("sys/class/thermal/thermal_zone0/type", "soc-thermal\n");
        w("sys/devices/system/cpu/present", "0-1\n");
        w("sys/devices/system/cpu/cpu0/cpufreq/scaling_cur_freq", "1200000\n");
        w("sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq", "1608000\n");
        w("sys/devices/system/cpu/cpu0/cpufreq/scaling_governor", "performance\n");
        let sys = Sys::new(&root, &root);
        (root, sys)
    }

    #[test]
    fn status_reads_the_board() {
        let (root, sys) = board();
        sys.sample_cpu();
        fs::write(root.join("proc/stat"), STAT2).unwrap();
        sys.sample_cpu();
        let s = sys.status();
        assert_eq!(s["uptime_s"], 1234.6);
        assert_eq!(s["loadavg"], json!([0.15, 0.10, 0.05]));
        assert_eq!(s["cpu_temp_c"], 48.3);
        assert_eq!(s["temps"][0], json!({"zone": 0, "type": "soc-thermal", "c": 48.3}));
        assert_eq!(s["cores"][0], json!({"cpu": 0, "load": 1.0, "mhz": 1200.0, "max_mhz": 1608.0, "governor": "performance"}));
        assert_eq!(s["cores"][1], json!({"cpu": 1, "load": 0.0, "mhz": null, "max_mhz": null, "governor": null}));
        assert_eq!(s["memory"], json!({"total_kb": 124000, "available_kb": 81920, "free_kb": 10000}));
        assert_eq!(s["versions"]["os"], "1.8.0-arc");
        assert_eq!(s["versions"]["kernel"], "6.1.99");
        assert!(s["disk"]["free_bytes"].as_u64().is_some(), "{}", s["disk"]);
        assert!((sys.cpu_temp_c() - 48.25).abs() < 1e-9);
        let _ = fs::remove_dir_all(root);
        let gone = Sys::new("/nonexistent-root", "/nonexistent-root");
        assert!(gone.cpu_temp_c().is_nan());
        assert_eq!(gone.status()["cpu_temp_c"], Value::Null);
    }
}
