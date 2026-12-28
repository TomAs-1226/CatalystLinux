# benchmark

Catalyst Arc 板上的性能 benchmark。库给 `telemetryd` 用 (仪表盘上的「跑 Benchmark」),
镜像里另有命令行 `catalyst-bench`。

板子: RK3506G2, 3× Cortex-A7 (ARMv7-A, NEON + VFPv4; **没有** ARMv8 的 AES/SHA
指令) + 1× Cortex-M0, 128 MB DDR3L。AES 硬件只能经内核的 Rockchip crypto 驱动
(AF_ALG) 使用, 用户态没有 AES 指令可用。

**还没在板子上跑过。** 下面只说每项测什么, 不给"预期数值": 原稿那张预期表是估算,
没有实测依据, 已删除。

## 各项测什么

| name | unit | 测什么 |
|---|---|---|
| `neon_fma_gflops` | GFLOPS | C 内核, 8 条独立的 128-bit `vfmaq_f32` 链 (每轮 8×4 车道×2 = 64 FLOP), 1 核。只有 C 内核真的按 NEON+FMA 编译 (`__ARM_NEON && __ARM_FEATURE_FMA`) 才叫这个名字 |
| `fma_gflops_scalar` | GFLOPS | 同一内核的标量回退 (x86 开发机, 或没开 NEON 的 ARM 构建)。名字不同, 不会冒充 NEON |
| `dsp_biquad` | ms | 8 级 biquad 级联 (16 阶 IIR) 滤 4096 个样本, 1 核。IIR 每个样本依赖上一个, 这是**标量** C, 不是 NEON |
| `aes_sw` | MB/s | AES-256 ECB, 纯软件 (`neon-dsp`), 1 MiB, 计时前先过 FIPS-197 C.3 已知答案 |
| `aes_hw` | MB/s | AES-256 ECB 经 AF_ALG, 内核 `/proc/crypto` 里优先级最高、且不是已知软件实现的 `ecb(aes)` 驱动 (RK3506 上应为 Rockchip crypto 引擎)。note 里写驱动名。同样先过已知答案 |
| `aes_kernel_sw` | MB/s | 同上, 但内核选中的驱动是软件实现 (`aes-generic`、`aes-arm` 等): 那就不叫 hw |
| `mem_bw` | GB/s | 4 MiB `copy_from_slice` (远大于 L2), 两侧 `black_box` 防止被当死代码删掉。值只算拷贝的字节, 总线流量约 2 倍 |
| `fusion_latency` | ms | `sensor-merge::PoseFuser::update()` 单步, 每批 2000 步取平均 |
| `multicore_speedup` | x | 同样总量的 biquad 级联, 3 线程 vs 1 线程。理想值 3, 板上其他负载会拉低 |

没有可用的 AF_ALG `ecb(aes)` (内核没开 `CRYPTO_USER_API_SKCIPHER`, 或驱动不过已知答案) 时,
只有 `aes_sw`。AF_ALG 的读写有 2 s 超时, 不会卡住。

## 用法

```sh
catalyst-bench                # 全部, 表格
catalyst-bench --json aes     # 只跑 AES, JSON 数组 [{name,value,unit,note}]
```

```rust
let all = benchmark::run_all();
let aes = benchmark::run("aes");
```

`run` 的选择键见 `benchmark::SELECTIONS`: `all`, `fma`/`neon`, `dsp`, `aes`,
`mem`/`memory`, `fusion`, `multicore`/`parallel`; 未知键返回空列表。每项计时约
0.25 s, 全部跑完几秒钟, 期间占满 CPU: 比赛中别跑。

## 测试

```sh
cargo test -p benchmark
```

字段名与契约一致、各项为正、FMA 内核校验和、`neon_compiled()` 在 ARM 上为真、
级联直流增益与低通特性、AES-256 FIPS-197 C.3 已知答案、`/proc/crypto` 解析、
有 AF_ALG 时内核 AES 与软件逐字节一致 (含跨 16 KiB 分块)。

## 交叉编译

`build.rs` 在 32 位 ARM 上给 C 内核加 `-mfpu=neon-vfpv4 -mfloat-abi=hard`,
`neon_compiled()` 由 C 侧的宏决定, 测试在 armv7 (qemu) 上断言它为真。
