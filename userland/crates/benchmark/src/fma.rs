//! Single-core FMA throughput (GFLOPS).
//!
//! On the Arc (armv7 with `-mfpu=neon-vfpv4`) the C kernel issues 128-bit
//! NEON `vfmaq_f32`; elsewhere it falls back to scalar code, and the result
//! is then named `fma_gflops_scalar` so a development machine's number is
//! never shown as a NEON figure.

use std::hint::black_box;
use std::time::{Duration, Instant};

use crate::BenchResult;

mod ffi {
    extern "C" {
        /// Runs `iters` iterations; returns a checksum of the accumulators.
        pub fn bench_fma_kernel(iters: u32) -> f32;
        /// 1 when the NEON kernel was compiled, 0 for the scalar fallback.
        pub fn bench_fma_is_neon() -> i32;
    }
}

/// Whether the NEON kernel was compiled into this build.
pub fn neon_compiled() -> bool {
    // SAFETY: a C function with no arguments and no side effects.
    unsafe { ffi::bench_fma_is_neon() != 0 }
}

fn kernel(iters: u32) -> f32 {
    // SAFETY: pure arithmetic on locals; any `iters` is valid.
    unsafe { ffi::bench_fma_kernel(black_box(iters)) }
}

/// FLOP per kernel iteration: 8 accumulators × (4 lanes on NEON, 1 scalar)
/// × 2 (a fused multiply-add counts as a multiply and an add).
fn flop_per_iter() -> f64 {
    let lanes = if neon_compiled() { 4.0 } else { 1.0 };
    8.0 * lanes * 2.0
}

/// Measures single-core FMA throughput in GFLOPS.
pub fn bench_fma() -> BenchResult {
    const TARGET: Duration = Duration::from_millis(250);

    kernel(200_000); // warm-up

    // Grow `iters` until one call lasts at least TARGET, so the timer and the
    // call itself are negligible.
    let mut iters: u32 = 200_000;
    loop {
        let t = Instant::now();
        black_box(kernel(iters));
        if t.elapsed() >= TARGET || iters >= 1 << 28 {
            break;
        }
        iters = iters.saturating_mul(2);
    }

    let t = Instant::now();
    let checksum = kernel(iters);
    let secs = t.elapsed().as_secs_f64();
    black_box(checksum);

    let gflops = (iters as f64 * flop_per_iter()) / secs / 1e9;
    if neon_compiled() {
        BenchResult::new(
            "neon_fma_gflops",
            gflops,
            "GFLOPS",
            "1 核, NEON 128-bit vfmaq, 8 条独立累加链",
        )
    } else {
        BenchResult::new(
            "fma_gflops_scalar",
            gflops,
            "GFLOPS",
            "1 核, 标量回退 (此构建没有编译 NEON 内核)",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_checksum_is_deterministic() {
        // Accumulators start at 0..7 and each gains a*b = 1 - 2^-24 (in f32)
        // per iteration: after 10 iterations the sum is 28 + 80(1 - 2^-24).
        // On NEON the kernel returns one lane, which holds that same sum.
        let c = kernel(10);
        assert!((c - 108.0).abs() < 1e-3, "checksum = {c}");
    }

    #[test]
    fn neon_is_compiled_exactly_on_armv7() {
        // build.rs passes -mfpu=neon-vfpv4 for 32-bit ARM; this catches a
        // toolchain that silently drops the flag (the result would otherwise
        // still be labelled NEON on the board).
        assert_eq!(neon_compiled(), cfg!(target_arch = "arm"));
    }

    #[test]
    fn bench_fma_reports_positive_gflops() {
        let r = bench_fma();
        assert!(r.name == "neon_fma_gflops" || r.name == "fma_gflops_scalar");
        assert_eq!(r.unit, "GFLOPS");
        assert!(r.value.is_finite() && r.value > 0.0, "gflops = {}", r.value);
    }
}
