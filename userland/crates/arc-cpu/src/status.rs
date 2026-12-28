//! `catalyst-cpu status`: "name: value" lines, like catalyst-status.

use crate::conf::{CpuConf, Max};
use crate::plan::{self, BOOT_CAP_KHZ};
use crate::sysfs::Sys;

fn mhz(k: u32) -> String {
    format!("{}", k / 1000)
}

fn mhz_list(v: &[u32]) -> String {
    v.iter().map(|&k| mhz(k)).collect::<Vec<_>>().join(" ")
}

fn celsius(m: i32) -> String {
    format!("{:.1} C", m as f64 / 1000.0)
}

/// The status lines. `conf` is cpu.conf as read (None: there is none),
/// `crashed_at` the step an unfinished qualification was on.
pub fn lines(sys: &Sys, conf: Option<&CpuConf>, crashed_at: Option<u32>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: String| out.push((k.to_string(), v));
    let online = sys.online();

    let Some(p) = sys.policy() else {
        put("cpufreq", "none (no frequency driver: the CPU runs at the bootloader's clock)".into());
        for c in &online {
            put(&format!("cpu{c}"), "online".into());
        }
        if let Some(t) = sys.soc_millic() {
            put("temp", celsius(t));
        }
        return out;
    };

    put("cpufreq", "yes".into());
    for c in &online {
        let cur = sys.cur_khz(*c).map(|k| format!("{} MHz", mhz(k))).unwrap_or_else(|| "?".into());
        put(&format!("cpu{c}"), cur);
    }
    put("governor", p.governor.clone());
    let bootcap = if p.max <= BOOT_CAP_KHZ && !p.boost.unwrap_or(false) { " (boot cap)" } else { "" };
    put("max", format!("{} MHz{bootcap}", mhz(p.max)));
    put("frequencies", format!("{} MHz", mhz_list(&p.available)));
    if !p.boost_freqs.is_empty() {
        put(
            "boost",
            format!(
                "{} ({} MHz, offered by the kernel for this chip at 0.937 V)",
                match p.boost {
                    Some(true) => "on",
                    _ => "off",
                },
                mhz_list(&p.boost_freqs)
            ),
        );
    } else {
        put("boost", "none (this chip's speed bin gets no faster OPP at 0.937 V)".into());
    }

    match conf {
        Some(c) if c.qualified_khz > 0 => {
            let mut v = format!("{} MHz on {}", mhz(c.qualified_khz), if c.qualified_at.is_empty() { "?" } else { &c.qualified_at });
            if !c.passed.is_empty() {
                v.push_str(&format!(", passed {} MHz", mhz_list(&c.passed)));
            }
            if !c.failed.is_empty() {
                v.push_str(&format!(", failed {}", c.failed));
            }
            if c.temp_max_millic > 0 {
                v.push_str(&format!(", hottest {}", celsius(c.temp_max_millic)));
            }
            if !c.serial.is_empty() && sys.serial().is_some_and(|s| s != c.serial) {
                v.push_str(" (ANOTHER CHIP: not used)");
            }
            put("qualified", v);
        }
        Some(c) if !c.failed.is_empty() => put("qualified", format!("none (failed {})", c.failed)),
        _ => put("qualified", "not yet (catalyst-cpu qualify)".into()),
    }
    if let Some(c) = conf {
        if !c.measured.is_empty() {
            let m: Vec<String> = c.measured.iter().map(|(k, m)| format!("{}->{}", mhz(*k), m)).collect();
            put("measured", format!("{} MHz (cpufreq's label -> the clock measured)", m.join(" ")));
        }
        let setting = match c.max {
            Max::Auto => "auto".to_string(),
            Max::Khz(k) => format!("{} MHz{}", mhz(k), if c.unqualified { " (unqualified allowed)" } else { "" }),
        };
        put("setting", format!("max {setting}, governor {}", c.governor));
    }
    if let Some(at) = crashed_at {
        put("unfinished", format!("a qualification stopped at {} MHz (the board died or lost power): capped until it runs again", mhz(at)));
    }

    // The maximum the configuration asks for, against what cpufreq runs.
    let d = plan::decide(conf.unwrap_or(&CpuConf::default()), &p, sys.serial().as_deref(), crashed_at);
    let mut throttle = Vec::new();
    if let Some((cur, max)) = sys.cpu_cooling() {
        if cur > 0 {
            throttle.push(format!("thermal (cooling state {cur} of {max})"));
        }
    }
    if p.max < d.max_khz {
        throttle.push(format!("capped at {} MHz, configured {} MHz", mhz(p.max), mhz(d.max_khz)));
    }
    put("throttling", if throttle.is_empty() { "none".into() } else { throttle.join(", ") });

    for z in sys.zones() {
        let mut v = z.millic.map(celsius).unwrap_or_else(|| "?".into());
        if !z.trips.is_empty() {
            let t: Vec<String> = z.trips.iter().map(|t| format!("{} {}", t.kind, celsius(t.millic))).collect();
            v.push_str(&format!(" (trips: {})", t.join(", ")));
        }
        put(&format!("temp {}", if z.kind.is_empty() { "?" } else { &z.kind }), v);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sysfs::tests::{arc, tmp};
    use crate::sysfs::fake_tree;

    fn get<'a>(l: &'a [(String, String)], k: &str) -> &'a str {
        &l.iter().find(|(a, _)| a == k).unwrap_or_else(|| panic!("no {k} in {l:?}")).1
    }

    #[test]
    fn a_fresh_arc() {
        let d = tmp("status");
        arc(&d);
        let l = lines(&Sys::new(&d), None, None);
        assert_eq!(get(&l, "cpu1"), "1200 MHz");
        assert_eq!(get(&l, "max"), "1200 MHz (boot cap)");
        assert!(get(&l, "boost").starts_with("off (1296 1416 1512 MHz"));
        assert!(get(&l, "qualified").starts_with("not yet"));
        assert_eq!(get(&l, "throttling"), "none");
        assert_eq!(get(&l, "temp soc-thermal"), "48.2 C (trips: critical 115.0 C, passive 80.0 C)");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn qualified_and_throttled() {
        let d = tmp("status-q");
        arc(&d);
        fake_tree(
            &d,
            &[
                ("sys/class/thermal/cooling_device0/cur_state", "2\n"),
                ("sys/devices/system/cpu/cpu0/cpufreq/scaling_max_freq", "1008000\n"),
            ],
        );
        let c = CpuConf {
            serial: "4e5a1c2b3d4f5a6b".into(),
            qualified_khz: 1_416_000,
            qualified_at: "2026-12-27 10:00:00 UTC".into(),
            passed: vec![1_200_000, 1_296_000, 1_416_000, 1_512_000],
            temp_max_millic: 61_000,
            measured: vec![(1_200_000, 1250)],
            ..CpuConf::default()
        };
        let l = lines(&Sys::new(&d), Some(&c), None);
        assert_eq!(get(&l, "qualified"), "1416 MHz on 2026-12-27 10:00:00 UTC, passed 1200 1296 1416 1512 MHz, hottest 61.0 C");
        assert_eq!(get(&l, "throttling"), "thermal (cooling state 2 of 6), capped at 1008 MHz, configured 1416 MHz");
        assert_eq!(get(&l, "setting"), "max auto, governor performance");
        assert!(get(&l, "measured").starts_with("1200->1250 MHz"));
        let l = lines(&Sys::new(&d), Some(&CpuConf { serial: "other".into(), ..c }), Some(1_512_000));
        assert!(get(&l, "qualified").ends_with("(ANOTHER CHIP: not used)"));
        assert!(get(&l, "unfinished").contains("1512 MHz"));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn no_cpufreq() {
        let d = tmp("status-none");
        fake_tree(&d, &[("sys/devices/system/cpu/online", "0-2\n")]);
        let l = lines(&Sys::new(&d), None, None);
        assert!(get(&l, "cpufreq").starts_with("none"));
        assert_eq!(get(&l, "cpu2"), "online");
        std::fs::remove_dir_all(d).unwrap();
    }
}
