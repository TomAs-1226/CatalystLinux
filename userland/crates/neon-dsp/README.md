# neon-dsp

NEON SIMD 加速的传感器信号处理库, 面向 **Catalyst Arc 机器人板子** (Rockchip
RK3506G2, 3× Cortex-A7, ARMv7-A + NEON + VFPv4)。

板子的 Cortex-A7 **没有硬件 AES/SHA 指令**, 因此本库同时提供软件 AES, 并尽可能
用 NEON 加速各运算。C 实现位于 `c/`, 通过 `build.rs` (cc crate) 编译, 再由
`src/lib.rs` 的 FFI 暴露给 Rust。

## 能力总览

| 模块 | 函数 | NEON 加速点 |
|------|------|-------------|
| 向量运算 | `vec_add/sub/mul/scale/dot/norm/cross3/mean` | `vaddq/vsubq/vmulq/vmlaq/vmlsq` 4 路并行, `vextq` 叉积 |
| FIR | `FirFilter` | 内层点积 `vld1q + vmlaq` 4 抽头乘加流水线 |
| IIR | `BiquadFilter` / `BiquadCascadeFilter`（≤8 级）/ `Biquad3Filter`（三轴并行）| 三轴并行 `ndsp_biquad_process3` 用 4 车道 NEON |
| 滑动平均 | `MovingAverageFilter` | O(1) 运行和, 本身最优 |
| 中值 | `median3` / `median5` | `vminq/vmaxq` 4 路并行 |
| 姿态 | 四元数 + Mahony + Madgwick | 归一化 `vrsqrte`, 叉积, 雅可比梯度并行点积 |
| AES | AES-128 / AES-256，`encrypt_block` / `encrypt_ecb`（长度须为 16 的倍数）| `AddRoundKey` 用 `veorq` 一条指令完成 16 字节 |

## 交叉编译

工具链 `arm-linux-gnueabihf` (Buildroot), `float-abi=hard`。`build.rs` 在检测到
32 位 ARM 目标时自动追加:

```
-mfpu=neon-vfpv4 -mfloat-abi=hard
```

使编译器定义 `__ARM_NEON`, 从而启用 C 里的 NEON 路径。设 `NDSP_NEON=0` 可强制
关闭 (调试用)。在 x86 开发机 (模拟器) 上编译时, C 自动回退到等价的标量实现,
**结果与 NEON 完全一致**, 因此单元测试可以直接 `cargo test` 运行。

## 快速上手

```rust
use neon_dsp::{FirFilter, Quaternion, vec_dot};

// 1. FIR 低通 (脉冲响应即系数)
let mut fir = FirFilter::new(&[0.25, 0.25, 0.25, 0.25]);

// 2. 四元数姿态 (布局 {w, x, y, z})
let mut q = Quaternion::identity();

// 3. Mahony 6 轴互补滤波, 每次 IMU 采样调用一次
let mut integral = [0.0f32; 3];
neon_dsp::mahony_update(
    &mut q.0,          // 四元数 (就地更新)
    [0.0, 0.0, 0.0],   // 陀螺仪 rad/s
    [0.0, 0.0, 1.0],   // 加速度 g
    0.01,              // dt (100 Hz)
    2.0,               // kp
    0.1,               // ki
    &mut integral,     // 积分状态
);
```

## 数学约定

- **四元数** `q = {w, x, y, z}`, 单位四元数表示旋转。
- **旋转矩阵** `R` (3×3 行主序) 把向量从机体系旋转到世界系。
- **欧拉角** `roll/pitch/yaw` 为 ZYX 内旋 (rad): `R = Rz(yaw) Ry(pitch) Rx(roll)`。
- **Mahony** (`mahony_update`): 6 轴 IMU 互补滤波, 比例 + 积分反馈。
- **Madgwick** (`madgwick_update`): 6 轴 IMU 梯度下降, 梯度通过雅可比 `J^T·f` 计算。

### Madgwick 雅可比 (6 轴)

目标函数 (归一化重力方向误差):

```
f0 = 2(x z − w y) − ax
f1 = 2(w x + y z) − ay
f2 = (1 − 2 x² − 2 y²) − az
```

雅可比 `J = ∂f/∂q` (3×4):

```
J[0] = [ −2y,  2z, −2w,  2x ]
J[1] = [  2x,  2w,  2z,  2y ]
J[2] = [   0, −4x, −4y,   0 ]
```

梯度 `grad = J^T·f`, NEON 用一次 `vmul` + 两次 `vmla` 并行算出 4 个分量。
9 轴 MARG (含磁力计) 的雅可比为 4×6, 结构相同, 可在此框架上扩展。

## AES

无硬件 AES 指令, 提供纯软件 AES-128/256 ECB (FIPS-197 已知答案自检)。
ECB 会暴露明文结构, 只作为搭 CBC/CTR 的积木; 表驱动实现不是常数时间, 不要用在对侧信道敏感的场合。

```rust
use neon_dsp::Aes;

let aes = Aes::aes128([0x2b; 16]);
let cipher = aes.encrypt_block([0; 16]);
let plain = aes.decrypt_block(cipher);   // 还原
assert!(neon_dsp::aes_selftest());        // FIPS-197 自检
```

> NEON 加速说明: `AddRoundKey` 用 `veorq` 一次异或 16 字节。`SubBytes`/`MixColumns`
> 保持标量 —— ARMv7 NEON 的 `vtbl` 表查找最多只能索引 32 字节, 无法一次覆盖 256
> 入口的 S 盒; 更高吞吐的 bitsliced 8 块并行实现是后续优化方向。

## 性能说明

- 向量运算 4 路并行, 数组长度越大收益越明显; 短数组 (<4) 收益有限。
- FIR 的 `vmlaq` 乘加流水线在 Cortex-A7 上每个周期可发射一条 4 抽头乘加。
- IIR 本质串行, 无法在级间向量化; 三轴并行 (`ndsp_biquad_process3`) 是主要收益。
- 滑动平均 O(1) 运行和实现, 已是理论最优。

## 测试

```sh
cargo test -p neon-dsp
```

覆盖: 向量运算、FIR 冲激响应、IIR 直流增益、滑动平均、中值、四元数
归一化/乘法/旋转、Mahony/Madgwick 静止收敛、AES FIPS-197 已知答案与加解密往返。
