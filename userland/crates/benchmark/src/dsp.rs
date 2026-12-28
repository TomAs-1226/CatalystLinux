//! DSP: biquad 级联滤波耗时 + 3 线程并行加速比。
//!
//! 注意：`neon-dsp` 的 `BiquadCascadeFilter` 是**标量 C**（转置直接 II 型，
//! 逐样本串行，没有 NEON 路径——IIR 的递推本身也没法按样本向量化）。所以
//! 这里测的是 A7 的标量 VFP 浮点 + 访存，不是 NEON；结果名是 `dsp_biquad`，
//! 不叫 "neon"。

use std::hint::black_box;
use std::time::{Duration, Instant};

use neon_dsp::BiquadCascadeFilter;

use crate::BenchResult;

/// 每轮处理的样本数。
const SAMPLES: usize = 4096;

/// 8 级 biquad 级联 (neon-dsp 的 `BiquadCascadeFilter` 上限)。
///
/// 每一级都是同一个二阶 Butterworth 低通 (归一化截止频率约 0.25, 直流增益 1,
/// 奈奎斯特处零点), 串起来是 16 阶 IIR 低通。原稿把它叫「1024-tap biquad」,
/// 不对: 它是 8 个二阶节, 每样本 8 × 5 次乘加。
const STAGES: [[f32; 5]; 8] = [[0.2929, 0.5858, 0.2929, 0.0, 0.1716]; 8];

pub(crate) fn cascade() -> BiquadCascadeFilter {
    BiquadCascadeFilter::new(&STAGES).expect("8 级级联未超上限")
}

pub(crate) fn input() -> Vec<f32> {
    (0..SAMPLES).map(|i| (i as f32 * 0.05).sin()).collect()
}

/// 一轮 = 对 4096 样本做一次完整 8 级级联滤波。
fn one_pass(c: &mut BiquadCascadeFilter, input: &[f32]) {
    c.reset();
    for &x in input {
        black_box(c.process(x));
    }
}

/// biquad 级联滤波 4096 样本的耗时 (ms)。
pub fn bench_dsp() -> BenchResult {
    const TARGET: Duration = Duration::from_millis(250);

    let input = input();
    let mut c = cascade();
    one_pass(&mut c, &input); // 预热

    let mut rounds = 0u64;
    let t0 = Instant::now();
    loop {
        one_pass(&mut c, &input);
        rounds += 1;
        if t0.elapsed() >= TARGET || rounds >= 1_000_000 {
            break;
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let ms = secs * 1000.0 / rounds as f64;
    BenchResult::new("dsp_biquad", ms, "ms", "8 级 biquad 级联 (16 阶 IIR) × 4096 样本, 1 核, 标量 C")
}

/// 单线程跑 `rounds` 轮, 返回耗时 (秒)。
fn run_rounds(rounds: usize) -> f64 {
    let input = input();
    let mut c = cascade();
    let t0 = Instant::now();
    for _ in 0..rounds {
        one_pass(&mut c, &input);
    }
    t0.elapsed().as_secs_f64()
}

/// 3 线程并行跑同一 DSP 任务 vs 单线程, 返回加速比 (体现 3×A7 的价值)。
pub fn bench_multicore() -> BenchResult {
    // 总量取 3 的倍数附近, 拆给 3 个线程; 尾差 (<1 轮) 可忽略。
    const TOTAL: usize = 1024;

    let single = run_rounds(TOTAL);

    let per = TOTAL / 3;
    let t0 = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| run_rounds(per));
        }
    });
    let par = t0.elapsed().as_secs_f64();

    let speedup = if par > 0.0 && single.is_finite() { single / par } else { 1.0 };
    let speedup = if speedup.is_finite() && speedup > 0.0 { speedup } else { 1.0 };
    BenchResult::new(
        "multicore_speedup",
        speedup,
        "x",
        "3 线程 vs 1 线程跑同样总量的 biquad 级联 (理想值 3; 板上其他负载会拉低)",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cascade_has_unity_dc_gain() {
        // 每一级直流增益 = (0.2929+0.5858+0.2929)/(1+0+0.1716) = 1.0,
        // 8 级串联后仍为 1.0。
        let mut c = cascade();
        let mut last = 0.0f32;
        for _ in 0..500 {
            last = c.process(1.0);
        }
        assert!((last - 1.0).abs() < 0.01, "dc gain = {last}");
    }

    #[test]
    fn cascade_is_a_lowpass() {
        // 低频 (≈DC) 通过、高频 (≈奈奎斯特附近) 被强烈衰减。
        let mut lo = cascade();
        let mut hi = cascade();
        let mut lo_peak = 0.0f32;
        let mut hi_peak = 0.0f32;
        for i in 0..2000 {
            let l = lo.process((i as f32 * 0.01).sin());
            let h = hi.process((i as f32 * 2.5).sin());
            if i > 1000 {
                lo_peak = lo_peak.max(l.abs());
                hi_peak = hi_peak.max(h.abs());
            }
        }
        assert!(lo_peak > 0.5, "低频被衰减: {lo_peak}");
        assert!(hi_peak < 0.2, "高频未被衰减: {hi_peak}");
    }

    #[test]
    fn bench_dsp_reports_positive_ms() {
        let r = bench_dsp();
        assert_eq!(r.name, "dsp_biquad");
        assert_eq!(r.unit, "ms");
        assert!(r.value.is_finite() && r.value > 0.0);
    }

    #[test]
    fn bench_multicore_reports_positive_speedup() {
        let r = bench_multicore();
        assert_eq!(r.name, "multicore_speedup");
        assert_eq!(r.unit, "x");
        assert!(r.value.is_finite() && r.value > 0.0);
    }
}
