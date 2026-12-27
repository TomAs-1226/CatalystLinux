# benchmark

Catalyst Arc 板上的性能 benchmark, 量化 **RK3506G2** 被榨干到什么程度, 结果供
仪表盘展示。

板子规格: 3× Cortex-A7 (ARMv7-A, NEON + VFPv4, **无硬件 AES/SHA 指令**) @ 约
1.2 GHz + 1× Cortex-M0, 128 MB DDR3L, 有硬件 crypto 引擎 `crypto-v4` (AES/SHA)
与 `rkrng` (真随机数)。

结果字段名与 `docs/telemetry/数据契约.md` 第 6 节的 `bench` 消息一致:
`BenchResult { name, value, unit, note }` (带 `serde::Serialize`), 交给
`telemetryd` 序列化成 `{"type":"bench","results":[...]}` 发往前端。

## 各 benchmark 测什么

| name | unit | 测什么 / 怎么测 | 复用 |
|---|---|---|---|
| `neon_fma_gflops` | GFLOPS | C 内核跑 128-bit `vfmaq` 循环 (每轮 4 条 × 4 车道 = 16 FMA = 32 FLOP), 校准后计时 | `neon-dsp` 的 NEON 写法 |
| `neon_dsp` | ms | 8 级 `BiquadCascadeFilter` (16 阶 IIR 低通) 对 4096 样本滤波, 取单轮平均 | `neon-dsp::BiquadCascadeFilter` |
| `aes_hw` | MB/s | AES-256 ECB 走内核 `crypto-v4` 引擎 (AF_ALG `ecb(aes)`) | `CryptoBackend` 硬件实现 |
| `aes_sw` | MB/s | AES-256 ECB 纯软件 (NEON 加速 AddRoundKey) | `neon-dsp::Aes` |
| `mem_bw` | GB/s | 16 MiB 大块 `memcpy` (DRAM 带宽, 实际总线流量约 2×) | 标准库 `ptr::copy_nonoverlapping` |
| `fusion_latency` | ms | `sensor-merge::PoseFuser::update()` 单步 (predict 6×6 + correct), 批内 2000 步平均 | `sensor-merge` + `imu-fusion` |
| `multicore_speedup` | x | 3 线程并行跑同一 DSP 任务 vs 单线程, 取加速比 | `neon-dsp` |

`aes_hw` 仅在检测到 AF_ALG `ecb(aes)` 引擎时出现; 无硬件引擎的环境下只有
`aes_sw`, 单测仍可跑通。

## 用法

```rust
use benchmark::BenchResult;

let all: Vec<BenchResult> = benchmark::run_all();
let neon: Vec<BenchResult> = benchmark::run("neon"); // fma + dsp
let aes: Vec<BenchResult> = benchmark::run("aes");
```

`run` 支持: `"all"`, `"neon"`, `"fma"`, `"dsp"`, `"aes"`, `"mem"`/`"memory"`,
`"fusion"`, `"multicore"`/`"parallel"`。

## 测试

```sh
cargo test -p benchmark
```

覆盖: 结果字段名与契约一致 (serde 序列化断言)、各 benchmark 返回值非空且为正、
FMA 内核确定性校验和、8 级级联直流增益 = 1 与低通特性、AES-256 FIPS-197 C.3
已知答案、硬件/软件密文一致性 (有引擎时)、`run`/`run_all` 聚合与子集选择。

## 预期数值范围 (结合 RK3506 规格)

| name | 预期 | 依据 |
|---|---|---|
| `neon_fma_gflops` | ≈ 3.5–4.8 | Cortex-A7 NEON 128-bit FMA 吞吐约 1 条/2 周期 → 峰值 4×2×1.2G/2 ≈ 4.8 GFLOPS |
| `neon_dsp` | ≈ 0.3–1.5 ms | 4096 样本 × 8 级 × ~9 FLOP ≈ 0.3 MFLOP, IIR 串行且 A7 标量速度有限 |
| `aes_sw` | ≈ 5–20 MB/s | 表驱动软件 AES-256, 仅 AddRoundKey 用 NEON |
| `aes_hw` | ≈ 50–150 MB/s | `crypto-v4` 硬件 AES, 受 DMA/系统调用开销限制, 体现 5–20× 加速 |
| `mem_bw` | ≈ 1.5–3.2 GB/s | DDR3L 128 MB (16/32-bit, 约 800–1066 MT/s) memcpy |
| `fusion_latency` | ≈ 0.05–0.3 ms | 6 维 EKF 单步, 若干 6×6 矩阵乘 + 求逆 |
| `multicore_speedup` | ≈ 2.0–3.0 × | 3×A7 并行, 受内存/缓存带宽拖累, 达不到理想 3 |

> 数值为量级参考; 板上实测以 `run_all()` 输出为准。

## 交叉编译

与 `neon-dsp` 同款工具链 `arm-linux-gnueabihf` (Buildroot, `float-abi=hard`),
`build.rs` 在检测到 32 位 ARM 时追加 `-mfpu=neon-vfpv4 -mfloat-abi=hard` 以启用
C 内核的 NEON 路径; x86 开发机回退标量实现, 结果一致, 单测可直接 `cargo test`。
