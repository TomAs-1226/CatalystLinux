//! What the core is really clocked at.
//!
//! On the RK3506 the frequency cpufreq reports is a label: the A7s run from
//! a PVTPLL, a ring oscillator whose speed is set by the voltage, the
//! temperature and the chip itself, not by the number. So the clock is
//! measured: a chain of dependent adds runs one per cycle on a Cortex-A7,
//! and timing two chains of different length cancels the loop's own cost.

use std::time::Duration;
#[cfg(target_arch = "arm")]
use std::time::Instant;

/// The extra dependent adds the long chain has over the short one, per loop.
#[cfg(target_arch = "arm")]
// Short enough that the loop's branch reaches back in Thumb-2 too (+-256 bytes).
const EXTRA_ADDS: u64 = 32;

#[cfg(target_arch = "arm")]
fn chain(iters: u32, long: bool) -> Duration {
    let start = Instant::now();
    let mut acc: u32 = 0;
    unsafe {
        if long {
            core::arch::asm!(
                "2:",
                ".rept 48",
                "add {a}, {a}, {one}",
                ".endr",
                "subs {n}, {n}, #1",
                "bne 2b",
                a = inout(reg) acc,
                one = in(reg) 1u32,
                n = inout(reg) iters => _,
                options(nomem, nostack),
            );
        } else {
            core::arch::asm!(
                "2:",
                ".rept 16",
                "add {a}, {a}, {one}",
                ".endr",
                "subs {n}, {n}, #1",
                "bne 2b",
                a = inout(reg) acc,
                one = in(reg) 1u32,
                n = inout(reg) iters => _,
                options(nomem, nostack),
            );
        }
    }
    std::hint::black_box(acc);
    start.elapsed()
}

/// MHz from the two timings: `extra` more cycles per loop in the long one.
pub fn mhz_from(iters: u64, extra: u64, short: Duration, long: Duration) -> Option<f64> {
    let d = long.checked_sub(short)?.as_secs_f64();
    if d <= 0.0 || iters == 0 {
        return None;
    }
    Some((iters * extra) as f64 / d / 1e6)
}

/// The clock of the core this thread runs on, in MHz: the best of five
/// measurements (an interrupt can only make one slower). None where there
/// is no measurement (not 32-bit ARM).
pub fn measure_mhz() -> Option<f64> {
    #[cfg(target_arch = "arm")]
    {
        const ITERS: u32 = 200_000;
        let mut best: Option<f64> = None;
        for _ in 0..5 {
            let short = chain(ITERS, false);
            let long = chain(ITERS, true);
            if let Some(m) = mhz_from(u64::from(ITERS), EXTRA_ADDS, short, long) {
                best = Some(best.map_or(m, |b: f64| b.max(m)));
            }
        }
        best
    }
    #[cfg(not(target_arch = "arm"))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mhz_is_the_extra_cycles_over_the_extra_time() {
        // 100 000 loops x 64 extra adds = 6.4 M cycles in 5 ms: 1280 MHz.
        let m = mhz_from(100_000, 64, Duration::from_millis(10), Duration::from_millis(15)).unwrap();
        assert!((m - 1280.0).abs() < 1e-6, "{m}");
        assert_eq!(mhz_from(100_000, 64, Duration::from_millis(15), Duration::from_millis(10)), None);
        assert_eq!(mhz_from(0, 64, Duration::from_millis(1), Duration::from_millis(2)), None);
    }

    #[test]
    fn measured_on_arm_only() {
        let m = measure_mhz();
        if cfg!(target_arch = "arm") {
            // Under qemu the chains are translated, so the timings mean
            // nothing and may not differ: only a real A7 gives a number.
            assert!(m.is_none_or(|m| m > 0.0), "{m:?}");
        } else {
            assert_eq!(m, None);
        }
    }
}
