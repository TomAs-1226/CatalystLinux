//! DDR3L 内存带宽 (大块 memcpy)。

use std::time::{Duration, Instant};

use crate::BenchResult;

/// 单次拷贝的字节数: 16 MiB, 远大于 L2/L1, 测的是 DRAM 带宽。
const BYTES: usize = 16 * 1024 * 1024;

/// 大块 `memcpy` 的拷贝带宽 (GB/s)。值 = 每秒搬运的字节数 (仅计拷贝的数据量,
/// 实际总线流量约为其 2 倍: 一读一写)。
pub fn bench_memcpy_bw() -> BenchResult {
    const TARGET: Duration = Duration::from_millis(250);

    let src = vec![0xA5u8; BYTES];
    let mut dst = vec![0u8; BYTES];

    // 预热 (顺便把页表/缓存行建立起来)
    unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), BYTES) };

    let mut iters = 0u64;
    let t0 = Instant::now();
    loop {
        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), BYTES) };
        iters += 1;
        if t0.elapsed() >= TARGET {
            break;
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let gbps = (BYTES as f64 * iters as f64) / secs / 1e9;
    BenchResult::new("mem_bw", gbps, "GB/s", "DDR3L 拷贝带宽")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_nonoverlapping_is_correct() {
        let src = [1u8, 2, 3, 4];
        let mut dst = [0u8; 4];
        unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), 4) };
        assert_eq!(dst, src);
    }

    #[test]
    fn bench_memcpy_bw_reports_positive() {
        let r = bench_memcpy_bw();
        assert_eq!(r.name, "mem_bw");
        assert_eq!(r.unit, "GB/s");
        assert!(r.value.is_finite() && r.value > 0.0, "gbps = {}", r.value);
    }
}
