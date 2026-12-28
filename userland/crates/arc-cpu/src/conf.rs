//! /data/catalyst/cpu.conf: what `catalyst-cpu qualify` found for this
//! board, and what the user chose. KEY=VALUE lines the boot service
//! (catalyst-perf, POSIX sh) reads with sed, never sources; every value is
//! held to digits, letters and `,:.-_` so nothing in it can run.

use std::fmt::Write as _;

/// Where the file lives on the Arc.
pub const PATH: &str = "/data/catalyst/cpu.conf";
/// Exists only while a qualification step runs: if the board finds it at
/// boot, the board died during that step.
pub const RUN_MARKER: &str = "/data/catalyst/cpu.qualify.run";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Max {
    /// The qualified maximum.
    Auto,
    /// A fixed maximum in kHz.
    Khz(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuConf {
    /// The chip the qualification ran on (/proc/cpuinfo Serial).
    pub serial: String,
    /// The qualified maximum in kHz; 0: none.
    pub qualified_khz: u32,
    /// When it was qualified ("2026-12-27 10:00:00 UTC").
    pub qualified_at: String,
    pub step_seconds: u32,
    /// Frequencies that passed, kHz.
    pub passed: Vec<u32>,
    /// The step that failed and why ("1512000:checksum"), or empty.
    pub failed: String,
    /// The hottest the die got during the run, milli-degrees C.
    pub temp_max_millic: i32,
    /// The clock measured at each step: (kHz label, MHz measured).
    pub measured: Vec<(u32, u32)>,
    pub max: Max,
    /// Allow MAX above the qualified maximum.
    pub unqualified: bool,
    pub governor: String,
}

impl Default for CpuConf {
    fn default() -> Self {
        CpuConf {
            serial: String::new(),
            qualified_khz: 0,
            qualified_at: String::new(),
            step_seconds: 0,
            passed: Vec::new(),
            failed: String::new(),
            temp_max_millic: 0,
            measured: Vec::new(),
            max: Max::Auto,
            unqualified: false,
            governor: "performance".into(),
        }
    }
}

/// A value the file may hold: what sh can carry around unquoted.
pub fn plain(v: &str) -> bool {
    v.len() <= 200 && v.chars().all(|c| c.is_ascii_alphanumeric() || ",:.-_ ".contains(c))
}

fn khz_csv(v: &str) -> Vec<u32> {
    v.split(',').filter_map(|w| w.trim().parse().ok()).collect()
}

impl CpuConf {
    /// Reads the file's text. Unknown keys and unsafe or unreadable values
    /// are skipped (the default stands), each with a warning.
    pub fn parse(text: &str) -> (CpuConf, Vec<String>) {
        let mut c = CpuConf::default();
        let mut warn = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                warn.push(format!("line {}: not KEY=VALUE", n + 1));
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            if !plain(v) {
                warn.push(format!("{k}: value has characters it may not"));
                continue;
            }
            let num = |w: &mut Vec<String>| -> Option<u32> {
                let r = v.parse().ok();
                if r.is_none() {
                    w.push(format!("{k}={v}: not a number"));
                }
                r
            };
            match k {
                "SERIAL" => c.serial = v.into(),
                "QUALIFIED_KHZ" => c.qualified_khz = num(&mut warn).unwrap_or(0),
                "QUALIFIED_AT" => c.qualified_at = v.into(),
                "STEP_SECONDS" => c.step_seconds = num(&mut warn).unwrap_or(0),
                "PASSED" => c.passed = khz_csv(v),
                "FAILED" => c.failed = v.into(),
                "TEMP_MAX_MC" => c.temp_max_millic = v.parse().unwrap_or(0),
                "MEASURED_MHZ" => {
                    c.measured = v
                        .split(',')
                        .filter_map(|p| {
                            let (a, b) = p.split_once(':')?;
                            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
                        })
                        .collect()
                }
                "MAX" => {
                    c.max = if v == "auto" || v.is_empty() {
                        Max::Auto
                    } else {
                        match v.parse() {
                            Ok(k) => Max::Khz(k),
                            Err(_) => {
                                warn.push(format!("MAX={v}: not auto or kHz, using auto"));
                                Max::Auto
                            }
                        }
                    }
                }
                "UNQUALIFIED" => c.unqualified = v == "yes",
                "GOVERNOR" => c.governor = v.into(),
                _ => warn.push(format!("unknown key {k}")),
            }
        }
        (c, warn)
    }

    pub fn render(&self) -> String {
        let mut s = String::new();
        s.push_str(
            "# The Catalyst Arc's CPU: written by catalyst-cpu, read at boot by\n\
             # catalyst-perf (docs/arc-performance.md). Edit MAX, UNQUALIFIED and\n\
             # GOVERNOR by hand or with `catalyst-cpu set` / `auto`; the rest is\n\
             # what `catalyst-cpu qualify` measured on the chip named by SERIAL.\n",
        );
        let csv = |v: &[u32]| v.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
        let _ = writeln!(s, "SERIAL={}", self.serial);
        let _ = writeln!(s, "QUALIFIED_KHZ={}", self.qualified_khz);
        let _ = writeln!(s, "QUALIFIED_AT={}", self.qualified_at);
        let _ = writeln!(s, "STEP_SECONDS={}", self.step_seconds);
        let _ = writeln!(s, "PASSED={}", csv(&self.passed));
        let _ = writeln!(s, "FAILED={}", self.failed);
        let _ = writeln!(s, "TEMP_MAX_MC={}", self.temp_max_millic);
        let m: Vec<String> = self.measured.iter().map(|(k, m)| format!("{k}:{m}")).collect();
        let _ = writeln!(s, "MEASURED_MHZ={}", m.join(","));
        let _ = writeln!(
            s,
            "MAX={}",
            match self.max {
                Max::Auto => "auto".to_string(),
                Max::Khz(k) => k.to_string(),
            }
        );
        let _ = writeln!(s, "UNQUALIFIED={}", if self.unqualified { "yes" } else { "no" });
        let _ = writeln!(s, "GOVERNOR={}", self.governor);
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let c = CpuConf {
            serial: "4e5a1c2b".into(),
            qualified_khz: 1_416_000,
            qualified_at: "2026-12-27 10:00:00 UTC".into(),
            step_seconds: 180,
            passed: vec![1_200_000, 1_296_000, 1_416_000, 1_512_000],
            failed: String::new(),
            temp_max_millic: 63_500,
            measured: vec![(1_200_000, 1253), (1_512_000, 1381)],
            max: Max::Khz(1_296_000),
            unqualified: true,
            governor: "ondemand".into(),
        };
        let (back, warn) = CpuConf::parse(&c.render());
        assert!(warn.is_empty(), "{warn:?}");
        assert_eq!(back, c);
    }

    #[test]
    fn nothing_from_the_file_can_run_and_nonsense_is_skipped() {
        let (c, warn) = CpuConf::parse("MAX=$(reboot)\nGOVERNOR=`id`\nQUALIFIED_KHZ=fast\nwhat\nCOLOUR=red\n# fine\n\nUNQUALIFIED=yes\n");
        assert_eq!(c.max, Max::Auto);
        assert_eq!(c.governor, "performance");
        assert_eq!(c.qualified_khz, 0);
        assert!(c.unqualified);
        assert_eq!(warn.len(), 5, "{warn:?}");
        assert!(!plain("a;b") && !plain("a\"b") && plain("1200000,1296000") && plain("1512000:checksum"));
    }

    #[test]
    fn an_empty_file_is_the_defaults() {
        let (c, warn) = CpuConf::parse("");
        assert_eq!(c, CpuConf::default());
        assert!(warn.is_empty());
        assert_eq!(CpuConf::parse("MAX=\n").0.max, Max::Auto);
        assert_eq!(CpuConf::parse("MAX=x\n").0.max, Max::Auto);
    }
}
