//! # benchmark
//!
//! Catalyst Arc 板上的性能 benchmark (RK3506G2: 3× Cortex-A7, NEON +
//! VFPv4, 128 MB DDR3L, Rockchip crypto 引擎), 结果供仪表盘展示。每个
//! benchmark 都是一个独立函数, 返回 [`BenchResult`], 字段名与
//! `docs/telemetry/数据契约.md` 第 6 节的 `bench` 消息一致。
//!
//! 结果名只说实际测到的东西: 没编译 NEON 的构建不叫 "neon", 内核软件 AES
//! 不叫 "hw"。
//!
//! - [`fma::bench_fma`] — 单核 FMA 吞吐 (GFLOPS; 板上是 NEON 128-bit)
//! - [`dsp::bench_dsp`] — 8 级 biquad 级联滤波 4096 样本耗时 (ms, 标量)
//! - [`aes::bench_aes`] — AES-256: 内核 `ecb(aes)` (AF_ALG, 引擎或内核软件) vs 软件 (MB/s)
//! - [`mem::bench_memcpy_bw`] — DDR3L memcpy 带宽 (GB/s)
//! - [`fusion::bench_fusion`] — `sensor-merge::PoseFuser::update` 单步耗时 (ms)
//! - [`dsp::bench_multicore`] — 3 线程并行 DSP vs 单线程加速比 (x)
//!
//! 聚合入口为 [`run_all`] / [`run`]。
//!
//! ```no_run
//! let results = benchmark::run_all();
//! // 交给 telemetryd 序列化成 `{"type":"bench","results":[...]}` 发往前端。
//! ```

pub mod aes;
pub mod dsp;
pub mod fma;
pub mod fusion;
pub mod mem;

pub use aes::{CryptoBackend, SoftwareAes};

use serde::Serialize;

/// 一个 benchmark 结果。字段名 (`name`/`value`/`unit`/`note`) 与数据契约第 6 节
/// 严格一致, 序列化后直接放进 `bench` 消息的 `results` 数组。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchResult {
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub note: String,
}

impl BenchResult {
    pub fn new(
        name: impl Into<String>,
        value: f64,
        unit: impl Into<String>,
        note: impl Into<String>,
    ) -> Self {
        BenchResult { name: name.into(), value, unit: unit.into(), note: note.into() }
    }
}

/// 跑完整一轮, 按契约顺序返回所有可用的 benchmark 结果。
///
/// 内核 AES 只在 AF_ALG `ecb(aes)` 可用时出现 (`aes_hw` 或 `aes_kernel_sw`,
/// 视驱动而定); 软件 AES (`aes_sw`) 与其余项始终返回。
pub fn run_all() -> Vec<BenchResult> {
    let mut out = Vec::with_capacity(8);
    out.push(fma::bench_fma());
    out.push(dsp::bench_dsp());
    out.extend(aes::bench_aes());
    out.push(mem::bench_memcpy_bw());
    out.push(fusion::bench_fusion());
    out.push(dsp::bench_multicore());
    out
}

/// [`run`] 认识的选择键。
pub const SELECTIONS: &[&str] = &["all", "", "fma", "neon", "dsp", "aes", "mem", "memory", "fusion", "multicore", "parallel"];

/// 选择子集运行。`"all"` / `""` 等价于 [`run_all`]。
///
/// 支持的选择键: `"fma"`/`"neon"`, `"dsp"`, `"aes"`, `"mem"`/`"memory"`,
/// `"fusion"`, `"multicore"`/`"parallel"`。未知键返回空列表。
pub fn run(which: &str) -> Vec<BenchResult> {
    match which {
        "all" | "" => run_all(),
        "fma" | "neon" => vec![fma::bench_fma()],
        "dsp" => vec![dsp::bench_dsp()],
        "aes" => aes::bench_aes(),
        "mem" | "memory" => vec![mem::bench_memcpy_bw()],
        "fusion" => vec![fusion::bench_fusion()],
        "multicore" | "parallel" => vec![dsp::bench_multicore()],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_result_serializes_with_contract_keys() {
        let r = BenchResult::new("mem_bw", 3.2, "GB/s", "DDR3L 拷贝带宽");
        let v: serde_json::Value = serde_json::to_value(&r).unwrap();
        let o = v.as_object().unwrap();
        assert_eq!(o.len(), 4, "契约字段只有 name/value/unit/note 四项");
        assert_eq!(o["name"].as_str(), Some("mem_bw"));
        assert_eq!(o["value"].as_f64(), Some(3.2));
        assert_eq!(o["unit"].as_str(), Some("GB/s"));
        assert_eq!(o["note"].as_str(), Some("DDR3L 拷贝带宽"));
    }

    #[test]
    fn run_all_returns_positive_results() {
        let results = run_all();
        assert!(!results.is_empty(), "run_all 至少应有软件 AES 等结果");
        for r in &results {
            assert!(!r.name.is_empty(), "结果名不能为空");
            assert!(!r.unit.is_empty(), "单位不能为空");
            assert!(r.value.is_finite() && r.value > 0.0, "{} = {} 应为正", r.name, r.value);
        }
    }

    #[test]
    fn run_selects_subsets() {
        assert_eq!(run("fma").len(), 1);
        assert_eq!(run("neon").len(), 1);
        assert_eq!(run("dsp")[0].name, "dsp_biquad");
        assert!(run("aes").iter().any(|r| r.name == "aes_sw"));
        assert_eq!(run("bogus").len(), 0);
        assert!(!SELECTIONS.contains(&"bogus"));
        assert_eq!(run("").len(), run("all").len());
    }
}
