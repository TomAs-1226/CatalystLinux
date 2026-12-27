//! NEON 128-bit FMA 吞吐 (GFLOPS)。

use std::time::{Duration, Instant};

use crate::BenchResult;

mod ffi {
    extern "C" {
        /// 执行 `iters` 轮 128-bit FMA 循环, 返回累加器校验和 (防死代码消除)。
        pub fn bench_fma_kernel(iters: u32) -> f32;
    }
}

/// 每次调用 `bench_fma_kernel` 的浮点运算数:
/// 每轮 4 条 vfmaq (每条 4 车道) = 16 次 FMA, 每次 FMA 计 2 FLOP → 32 FLOP/轮。
const FLOP_PER_ITER: f64 = 4.0 * 4.0 * 2.0;

/// 测 NEON 128-bit FMA 的每秒浮点运算次数 (GFLOPS)。
pub fn bench_fma() -> BenchResult {
    const TARGET: Duration = Duration::from_millis(250);

    // 预热
    unsafe { ffi::bench_fma_kernel(200_000) };

    // 校准: 增大 iters 直到单次调用至少跑满 TARGET, 保证计时不被调用开销主导。
    let mut iters: u32 = 200_000;
    loop {
        let t = Instant::now();
        unsafe { ffi::bench_fma_kernel(iters) };
        if t.elapsed() >= TARGET || iters >= 64_000_000 {
            break;
        }
        iters = iters.saturating_mul(2);
    }

    let t = Instant::now();
    let checksum = unsafe { ffi::bench_fma_kernel(iters) };
    let secs = t.elapsed().as_secs_f64();
    debug_assert!(checksum.is_finite(), "内核应返回有限校验和");

    let gflops = (iters as f64 * FLOP_PER_ITER) / secs / 1e9;
    BenchResult::new("neon_fma_gflops", gflops, "GFLOPS", "A7 NEON 128-bit FMA")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_checksum_is_deterministic() {
        // acc0..acc3 初值 {0,1,2,3}, 每轮累加 a*b = 1.000001*0.999999 ≈ 1.0 (f32),
        // 10 轮后 checksum = (0+10)+(1+10)+(2+10)+(3+10) = 46.0。
        let c = unsafe { ffi::bench_fma_kernel(10) };
        assert!((c - 46.0).abs() < 1e-3, "checksum = {c}");
    }

    #[test]
    fn bench_fma_reports_positive_gflops() {
        let r = bench_fma();
        assert_eq!(r.name, "neon_fma_gflops");
        assert_eq!(r.unit, "GFLOPS");
        assert!(r.value.is_finite() && r.value > 0.0, "gflops = {}", r.value);
    }
}
