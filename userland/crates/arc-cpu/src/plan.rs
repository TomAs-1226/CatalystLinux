//! The decisions, kept apart from the files so the tests can hold them:
//! which maximum to run at, which frequencies to qualify, what a step's
//! samples mean, what the qualified maximum is, and the order to write
//! cpufreq's files in.
//!
//! The boot service (catalyst-perf) makes the same choice as [`decide`] in
//! sh; scripts/test-arc.sh holds it to the same cases as the tests here.

use crate::conf::{CpuConf, Max};
use crate::sysfs::{Policy, BOOST, POLICY};

/// Where every Arc boots and stays without a qualification: Rockchip's
/// highest frequency at 0.90 V for every speed bin, below the 0.937 V rail.
pub const BOOT_CAP_KHZ: u32 = 1_200_000;

/// The governors catalyst-cpu and catalyst-perf will set.
pub const GOVERNORS: [&str; 4] = ["performance", "schedutil", "ondemand", "conservative"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The maximum to set, kHz.
    pub max_khz: u32,
    /// Whether boost must be on for it.
    pub boost: bool,
    pub governor: String,
    /// Why this maximum, in a few words.
    pub why: String,
    pub warnings: Vec<String>,
}

/// The maximum to run at, from the config and the board as it is.
///
/// - No qualification, a config from another chip (SERIAL), or a
///   qualification step that never finished (`crashed_at`): the boot cap.
/// - MAX=auto: the qualified maximum.
/// - MAX=<kHz>: that, but no higher than the qualified maximum unless
///   UNQUALIFIED=yes, and never above the boot cap without a qualification.
/// - A frequency the kernel does not offer: the boot cap.
pub fn decide(conf: &CpuConf, policy: &Policy, serial: Option<&str>, crashed_at: Option<u32>) -> Decision {
    let mut warnings = Vec::new();
    let all = policy.all();
    let boot_cap = all.iter().copied().filter(|&f| f <= BOOT_CAP_KHZ).max().unwrap_or(BOOT_CAP_KHZ);

    let governor = if policy.governors.contains(&conf.governor) && GOVERNORS.contains(&conf.governor.as_str()) {
        conf.governor.clone()
    } else {
        if conf.governor != "performance" {
            warnings.push(format!("governor {} is not available: performance", conf.governor));
        }
        "performance".to_string()
    };

    let mut qualified = conf.qualified_khz;
    let mut why_q = "qualified";
    if qualified > 0 && !conf.serial.is_empty() && serial.is_some_and(|s| s != conf.serial) {
        warnings.push(format!(
            "cpu.conf was qualified on another chip ({}, this is {}): not used",
            conf.serial,
            serial.unwrap_or("?")
        ));
        qualified = 0;
    }
    if let Some(at) = crashed_at {
        warnings.push(format!(
            "a qualification stopped at {} MHz without finishing (the board died?): staying at {} MHz until `catalyst-cpu qualify` runs again",
            at / 1000,
            boot_cap / 1000
        ));
        qualified = 0;
    }
    if qualified == 0 {
        why_q = "boot cap";
    }

    let (mut want, mut why) = match conf.max {
        Max::Auto => {
            if qualified > 0 {
                (qualified, why_q.to_string())
            } else {
                (boot_cap, "boot cap: not qualified".to_string())
            }
        }
        Max::Khz(k) => {
            let ceiling = if conf.unqualified { u32::MAX } else if qualified > 0 { qualified } else { boot_cap };
            if k > ceiling {
                warnings.push(format!(
                    "MAX {} MHz is above the qualified {} MHz: using {} MHz (UNQUALIFIED=yes allows it)",
                    k / 1000,
                    ceiling / 1000,
                    ceiling / 1000
                ));
                (ceiling, format!("{why_q}, capped"))
            } else if conf.unqualified && k > qualified.max(boot_cap) {
                (k, "set, unqualified".to_string())
            } else {
                (k, "set".to_string())
            }
        }
    };
    if !all.contains(&want) {
        warnings.push(format!("{} MHz is not a frequency this kernel offers: {} MHz", want / 1000, boot_cap / 1000));
        want = boot_cap;
        why = "boot cap".to_string();
    }
    Decision { max_khz: want, boost: want > policy.base_max(), governor, why, warnings }
}

/// The files to write, in order, to go from `policy` to `d`. Lowering the
/// maximum comes before boost goes off, and boost goes on before the
/// maximum rises (cpufreq clamps the maximum to the frequencies it offers).
pub fn writes(policy: &Policy, d: &Decision) -> Vec<(String, String)> {
    let mut w = Vec::new();
    let max = (format!("{POLICY}/scaling_max_freq"), d.max_khz.to_string());
    let boost = policy.boost.map(|_| (BOOST.to_string(), if d.boost { "1" } else { "0" }.to_string()));
    if d.max_khz <= policy.max {
        w.push(max);
        w.extend(boost);
    } else {
        w.extend(boost);
        w.push(max);
    }
    w.push((format!("{POLICY}/scaling_governor"), d.governor.clone()));
    w
}

/// The frequencies a qualification steps through: everything from the boot
/// cap up, no higher than `up_to`, and below a step that crashed the board.
pub fn candidates(policy: &Policy, up_to: Option<u32>, crashed_at: Option<u32>) -> Vec<u32> {
    policy
        .all()
        .into_iter()
        .filter(|&f| f >= BOOT_CAP_KHZ)
        .filter(|&f| up_to.is_none_or(|u| f <= u))
        .filter(|&f| crashed_at.is_none_or(|c| f < c))
        .collect()
}

/// Why a step did not pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// A worker computed a wrong result.
    Checksum(String),
    /// A worker died (a signal or an error).
    WorkerDied(String),
    /// The die passed the temperature limit, in milli-degrees.
    TooHot(i32),
    /// cpufreq ran below the step's frequency (thermal throttling, a cap).
    Throttled(u32),
    /// The frequency could not be set.
    NotSet(String),
    /// Stopped by the user.
    Interrupted,
    /// A previous run died at this step (the board crashed or lost power).
    Crashed,
}

impl Failure {
    /// The word cpu.conf's FAILED keeps.
    pub fn word(&self) -> &'static str {
        match self {
            Failure::Checksum(_) => "checksum",
            Failure::WorkerDied(_) => "worker-died",
            Failure::TooHot(_) => "too-hot",
            Failure::Throttled(_) => "throttled",
            Failure::NotSet(_) => "not-set",
            Failure::Interrupted => "interrupted",
            Failure::Crashed => "crashed",
        }
    }

    /// Whether it says anything about the chip at that frequency. A step
    /// that was too hot, throttled or stopped proves nothing either way.
    pub fn is_instability(&self) -> bool {
        matches!(self, Failure::Checksum(_) | Failure::WorkerDied(_) | Failure::Crashed)
    }

    pub fn describe(&self) -> String {
        match self {
            Failure::Checksum(s) => format!("wrong result: {s}"),
            Failure::WorkerDied(s) => format!("a worker died: {s}"),
            Failure::TooHot(t) => format!("too hot: {:.1} C", *t as f64 / 1000.0),
            Failure::Throttled(k) => format!("throttled to {} MHz", k / 1000),
            Failure::NotSet(s) => format!("could not set the frequency: {s}"),
            Failure::Interrupted => "stopped".into(),
            Failure::Crashed => "the board died during this step last time".into(),
        }
    }
}

/// One look at the board during a step.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sample {
    pub millic: Option<i32>,
    /// cpufreq's current frequency for the policy, kHz.
    pub cur_khz: Option<u32>,
}

/// What a sample means for a step at `target` with a temperature limit.
pub fn judge(s: &Sample, target: u32, limit_millic: i32) -> Option<Failure> {
    if let Some(t) = s.millic {
        if t > limit_millic {
            return Some(Failure::TooHot(t));
        }
    }
    match s.cur_khz {
        Some(c) if c < target => Some(Failure::Throttled(c)),
        _ => None,
    }
}

/// The qualified maximum from the steps run (ascending, stopping at the
/// first that did not pass): one step below the fastest that passed, but
/// never below the boot cap when the boot cap itself passed. 0 when not
/// even the boot cap passed.
pub fn qualified(steps: &[(u32, Option<Failure>)]) -> u32 {
    let passed: Vec<u32> = steps.iter().take_while(|(_, f)| f.is_none()).map(|(k, _)| *k).collect();
    match passed.len() {
        0 => 0,
        1 => passed[0],
        n => passed[n - 2].max(passed[0]),
    }
}

/// "1416", "1416MHz", "1.416GHz", "1416000" (kHz) -> kHz.
pub fn parse_freq(s: &str) -> Option<u32> {
    let t = s.trim().to_ascii_lowercase();
    let (num, mul) = if let Some(n) = t.strip_suffix("ghz") {
        (n, 1_000_000.0)
    } else if let Some(n) = t.strip_suffix("mhz") {
        (n, 1000.0)
    } else if let Some(n) = t.strip_suffix("khz") {
        (n, 1.0)
    } else {
        let v: f64 = t.parse().ok()?;
        // Bare numbers: below 100 000 is MHz, above is kHz.
        return if v <= 0.0 {
            None
        } else if v < 100_000.0 {
            Some((v * 1000.0).round() as u32)
        } else {
            Some(v.round() as u32)
        };
    };
    let v: f64 = num.trim().parse().ok()?;
    (v > 0.0 && v * mul < u32::MAX as f64).then(|| (v * mul).round() as u32)
}

/// Seconds since 1970 as "2026-12-27 10:00:00 UTC".
pub fn utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} UTC", rem / 3600, rem % 3600 / 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arc() -> Policy {
        Policy {
            governor: "ondemand".into(),
            governors: vec!["ondemand".into(), "userspace".into(), "performance".into()],
            available: vec![600_000, 800_000, 1_008_000, 1_200_000],
            boost_freqs: vec![1_296_000, 1_416_000, 1_512_000],
            max: 1_200_000,
            min: 600_000,
            cpuinfo_max: 1_200_000,
            boost: Some(false),
        }
    }

    fn qualified_conf(k: u32) -> CpuConf {
        CpuConf { serial: "abc".into(), qualified_khz: k, ..CpuConf::default() }
    }

    #[test]
    fn unqualified_boards_stay_at_the_boot_cap() {
        let d = decide(&CpuConf::default(), &arc(), Some("abc"), None);
        assert_eq!((d.max_khz, d.boost, d.governor.as_str()), (1_200_000, false, "performance"));
        assert!(d.warnings.is_empty());
        // Asking for more without a qualification is capped.
        let c = CpuConf { max: Max::Khz(1_512_000), ..CpuConf::default() };
        let d = decide(&c, &arc(), None, None);
        assert_eq!(d.max_khz, 1_200_000);
        assert_eq!(d.warnings.len(), 1);
    }

    #[test]
    fn auto_runs_at_the_qualified_maximum_with_boost() {
        let d = decide(&qualified_conf(1_416_000), &arc(), Some("abc"), None);
        assert_eq!((d.max_khz, d.boost), (1_416_000, true));
        // A qualification at the boot cap needs no boost.
        let d = decide(&qualified_conf(1_200_000), &arc(), Some("abc"), None);
        assert_eq!((d.max_khz, d.boost), (1_200_000, false));
    }

    #[test]
    fn another_chips_qualification_is_not_used() {
        let d = decide(&qualified_conf(1_416_000), &arc(), Some("def"), None);
        assert_eq!((d.max_khz, d.boost), (1_200_000, false));
        assert!(d.warnings[0].contains("another chip"));
        // No serial recorded or none readable: the qualification stands.
        let mut c = qualified_conf(1_416_000);
        c.serial.clear();
        assert_eq!(decide(&c, &arc(), Some("def"), None).max_khz, 1_416_000);
        assert_eq!(decide(&qualified_conf(1_416_000), &arc(), None, None).max_khz, 1_416_000);
    }

    #[test]
    fn an_unfinished_qualification_falls_back_to_the_boot_cap() {
        let d = decide(&qualified_conf(1_416_000), &arc(), Some("abc"), Some(1_512_000));
        assert_eq!(d.max_khz, 1_200_000);
        assert!(d.warnings[0].contains("1512 MHz"));
    }

    #[test]
    fn a_fixed_max_is_held_to_the_qualification() {
        let mut c = qualified_conf(1_416_000);
        c.max = Max::Khz(1_296_000);
        assert_eq!(decide(&c, &arc(), Some("abc"), None).max_khz, 1_296_000);
        c.max = Max::Khz(1_008_000);
        let d = decide(&c, &arc(), Some("abc"), None);
        assert_eq!((d.max_khz, d.boost), (1_008_000, false));
        c.max = Max::Khz(1_512_000);
        let d = decide(&c, &arc(), Some("abc"), None);
        assert_eq!(d.max_khz, 1_416_000);
        assert!(d.warnings[0].contains("UNQUALIFIED"));
        c.unqualified = true;
        let d = decide(&c, &arc(), Some("abc"), None);
        assert_eq!((d.max_khz, d.boost, d.why.as_str()), (1_512_000, true, "set, unqualified"));
    }

    #[test]
    fn frequencies_the_kernel_lacks_fall_back() {
        let mut c = qualified_conf(1_416_000);
        c.max = Max::Khz(1_350_000);
        let d = decide(&c, &arc(), Some("abc"), None);
        assert_eq!(d.max_khz, 1_200_000);
        // A chip whose bin needs more than the rail for the boost OPPs: the
        // kernel offers none of them, and a stale qualification is not used.
        let mut p = arc();
        p.boost_freqs.clear();
        p.boost = None;
        let d = decide(&qualified_conf(1_416_000), &p, Some("abc"), None);
        assert_eq!((d.max_khz, d.boost), (1_200_000, false));
    }

    #[test]
    fn governors() {
        let mut c = CpuConf { governor: "ondemand".into(), ..CpuConf::default() };
        assert_eq!(decide(&c, &arc(), None, None).governor, "ondemand");
        c.governor = "schedutil".into();
        let d = decide(&c, &arc(), None, None);
        assert_eq!(d.governor, "performance");
        assert_eq!(d.warnings.len(), 1);
        c.governor = "userspace".into();
        assert_eq!(decide(&c, &arc(), None, None).governor, "performance");
    }

    #[test]
    fn writes_raise_after_boost_and_lower_before_it() {
        let p = arc();
        let up = decide(&qualified_conf(1_416_000), &p, None, None);
        let w = writes(&p, &up);
        assert_eq!(w[0], (BOOST.to_string(), "1".to_string()));
        assert_eq!(w[1].1, "1416000");
        assert!(w[2].0.ends_with("scaling_governor"));
        let mut hi = p.clone();
        hi.max = 1_512_000;
        hi.boost = Some(true);
        let down = decide(&CpuConf::default(), &hi, None, None);
        let w = writes(&hi, &down);
        assert_eq!(w[0].1, "1200000");
        assert_eq!(w[1], (BOOST.to_string(), "0".to_string()));
        // No boost file: nothing written to it.
        let mut nb = p;
        nb.boost = None;
        assert_eq!(writes(&nb, &down).len(), 2);
    }

    #[test]
    fn candidates_start_at_the_boot_cap() {
        let p = arc();
        assert_eq!(candidates(&p, None, None), vec![1_200_000, 1_296_000, 1_416_000, 1_512_000]);
        assert_eq!(candidates(&p, Some(1_416_000), None), vec![1_200_000, 1_296_000, 1_416_000]);
        assert_eq!(candidates(&p, None, Some(1_416_000)), vec![1_200_000, 1_296_000]);
    }

    #[test]
    fn the_qualified_maximum_keeps_one_step_of_margin() {
        let pass = |k: u32| (k, None);
        let fail = |k: u32| (k, Some(Failure::Checksum("int".into())));
        assert_eq!(qualified(&[pass(1_200_000), pass(1_296_000), pass(1_416_000), pass(1_512_000)]), 1_416_000);
        assert_eq!(qualified(&[pass(1_200_000), pass(1_296_000), pass(1_416_000), fail(1_512_000)]), 1_296_000);
        assert_eq!(qualified(&[pass(1_200_000), pass(1_296_000), fail(1_416_000)]), 1_200_000);
        // The boot cap is Rockchip's own operating point: no margin below it.
        assert_eq!(qualified(&[pass(1_200_000), fail(1_296_000)]), 1_200_000);
        assert_eq!(qualified(&[pass(1_200_000)]), 1_200_000);
        assert_eq!(qualified(&[fail(1_200_000)]), 0);
        assert_eq!(qualified(&[]), 0);
        // Only the run of passes from the bottom counts.
        assert_eq!(qualified(&[pass(1_200_000), fail(1_296_000), pass(1_416_000)]), 1_200_000);
    }

    #[test]
    fn samples_are_judged() {
        let ok = Sample { millic: Some(60_000), cur_khz: Some(1_416_000) };
        assert_eq!(judge(&ok, 1_416_000, 75_000), None);
        let hot = Sample { millic: Some(75_001), ..ok };
        assert_eq!(judge(&hot, 1_416_000, 75_000), Some(Failure::TooHot(75_001)));
        let slow = Sample { cur_khz: Some(1_008_000), ..ok };
        assert_eq!(judge(&slow, 1_416_000, 75_000), Some(Failure::Throttled(1_008_000)));
        let blind = Sample { millic: None, cur_khz: None };
        assert_eq!(judge(&blind, 1_416_000, 75_000), None);
        assert!(Failure::Checksum(String::new()).is_instability());
        assert!(!Failure::TooHot(0).is_instability());
        assert_eq!(Failure::Throttled(1).word(), "throttled");
    }

    #[test]
    fn frequencies_parse() {
        assert_eq!(parse_freq("1416"), Some(1_416_000));
        assert_eq!(parse_freq("1416MHz"), Some(1_416_000));
        assert_eq!(parse_freq("1.416GHz"), Some(1_416_000));
        assert_eq!(parse_freq("1416000"), Some(1_416_000));
        assert_eq!(parse_freq("1416000kHz"), Some(1_416_000));
        assert_eq!(parse_freq("fast"), None);
        assert_eq!(parse_freq("0"), None);
        assert_eq!(parse_freq("-5"), None);
    }

    #[test]
    fn dates() {
        assert_eq!(utc(0), "1970-01-01 00:00:00 UTC");
        assert_eq!(utc(1_798_329_600), "2026-12-27 00:00:00 UTC");
        assert_eq!(utc(951_782_400 + 3661), "2000-02-29 01:01:01 UTC");
    }
}
