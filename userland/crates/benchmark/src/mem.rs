//! DDR3L 内存带宽 (大块 memcpy)。

use std::hint::black_box;
use std::time::{Duration, Instant};

use crate::BenchResult;

/// 单次拷贝的字节数: 4 MiB, 远大于 A7 的 L2 (几百 KiB), 测的是 DRAM 带宽。
/// 原稿用 16 MiB × 2 = 32 MiB, 在只有 128 MB 内存、还跑着 ghostd 的板上太多。
const BYTES: usize = 4 * 1024 * 1024;

/// 大块 `memcpy` 的拷贝带宽 (GB/s)。值 = 每秒搬运的字节数 (仅计拷贝的数据量,
/// 实际总线流量约为其 2 倍: 一读一写)。
pub fn bench_memcpy_bw() -> BenchResult {
    const TARGET: Duration = Duration::from_millis(250);

    let src = vec![0xA5u8; BYTES];
    let mut dst = vec![0u8; BYTES];

    // 预热 (顺便把页表/缓存行建立起来)
    dst.copy_from_slice(&src);
    black_box(&mut dst);

    let mut iters = 0u64;
    let t0 = Instant::now();
    loop {
        // black_box on both sides: dst is never read afterwards, and without
        // it the compiler may drop the copy as a dead store.
        black_box(&mut dst).copy_from_slice(black_box(&src));
        black_box(&dst);
        iters += 1;
        if t0.elapsed() >= TARGET {
            break;
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let gbps = (BYTES as f64 * iters as f64) / secs / 1e9;
    BenchResult::new("mem_bw", gbps, "GB/s", "4 MiB memcpy, 只计拷贝字节 (总线流量约 2 倍)")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_memcpy_bw_reports_positive() {
        let r = bench_memcpy_bw();
        assert_eq!(r.name, "mem_bw");
        assert_eq!(r.unit, "GB/s");
        assert!(r.value.is_finite() && r.value > 0.0, "gbps = {}", r.value);
    }
}
