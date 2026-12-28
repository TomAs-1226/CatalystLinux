# 给 Claude：demo 融合位姿（Pose）漂移根因 + 修复（重力投影未补偿）

> 2026-12-28，1.8.3 上板实测发现。demo 网页 `/Catalyst/Demo/Pose` 的 x/y 疯狂漂移
> （10 秒跑了 ~4650 单位），theta 漂移 ~0.13 deg/s。根因已定位，见下。

## 现象（实测数据）

静止状态下，Pose 每 10Hz 采样 10 秒：

```
theta 从 1.7569 → 1.7792 rad（漂移 0.13 deg/s）
x 从 97643 → 102299（+4656，约 465 单位/s）
y 从 -10453 → -12668（-2215）
```

x/y 以近乎恒定的速率狂奔，方向随 theta 缓慢转动——典型的"恒定加速度被持续积分"特征。

## 根因（决定性，已走完整证据链）

### 问题 1（主因）：重力投影被当成水平加速度积分

`lsm6ds3` 的 `Sample.lin_acc` 名字有误导性，它实际是 **specific force（比力，
含重力）**，不是减掉重力后的线性加速度：

- `userland/crates/lsm6ds3/src/imu.rs:22` 注释明写：`Specific force, m/s²
  (at rest and level, z reads about +9.81)`。
- `imu.rs:39-42` 的 `to_sample()` 只做了 `mount.apply()`（坐标旋转），**没有减重力**：

```rust
pub fn to_sample(mount: &Mount, accel: [f32; 3], gyro: [f32; 3]) -> Sample {
    let v = |a: [f32; 3]| Vec3::new(a[0], a[1], a[2]);
    Sample { ang_vel: v(mount.apply(gyro)), lin_acc: v(mount.apply(accel)) }
}
```

- `sensor-merge` 的 `imu()`（`userland/crates/sensor-merge/src/lib.rs:364-365`）
  直接拿 `lin_acc.x/y` 当**水平线性加速度**去积分速度/位置：

```rust
let (ax, ay) = (s.lin_acc.x as f64, s.lin_acc.y as f64);
```

板子不是绝对水平（实测 AccelZ≈9.89、AccelX≈0.73、AccelY≈-0.27），**重力在 X/Y 的
投影分量（~0.73 / -0.27 m/s²）被当成真实水平加速度**，持续积分 → 速度线性涨 →
位置平方级狂奔。这正好解释了 x/y 的狂奔速率和方向。

> 语义约定（ghostd 的测试可佐证）：`lin_acc` 的 z 轴含重力（`Vec3::new(0.5, 0.0, 9.8)`
> 表示水平加速度 0.5 + 重力 9.8），x/y 应是"已减重力后的水平加速度"。但这个约定
> **只在板子水平时成立**；倾斜时重力漏进 x/y，而 `to_sample` 没做投影补偿。

### 问题 2（次因）：theta 漂移 0.13 deg/s

纯 gyro 零偏（无磁力计、无绝对航向观测）。0.13 deg/s 在这个价位 IMU 上属正常量级。
卡尔曼已用 `gyro_sigma` 建模，但静止时没有绝对航向测量，航向必然漂。

### 根本矛盾

demo 现在只喂 `Obs::Imu`（`userland/apps/demo/src/main.rs:301`），**没有任何
AprilTag / 光流 / 绝对航向的校正观测**。因此：
- `fused.ok` 恒为 false（`ok` 要求 `initialized`，而 `initialized` 只在收到
  AprilTag 或 `reset_absolute` 时才为 true），Health 里那个 ok 位一直是 0。
- 纯 IMU 做平移死算（dead reckoning）物理上必然发散，这是"无外部观测"的必然结果，
  不完全算 bug，但 demo 把它当成有效位姿输出是误导的。

## 修复方案（分两阶段，先 1 后 2）

### 阶段 1（短期止血，本次做）：补偿重力投影

让 `lin_acc.x/y` 真正变成"减掉重力后的水平加速度"。二选一，请评估后选更稳的：

- **方案 A（推荐）**：在 `sensor-merge` 的 `imu()` 里，用当前姿态（roll/pitch，
  由 `lin_acc` 的重力方向或累积的陀螺姿态推得）把重力投影从 `lin_acc.x/y` 减掉。
  静止/低速时 roll/pitch 可由 `lin_acc` 的 z 分量与重力之比近似，或用姿态估计。
- **方案 B**：在 `lsm6ds3::to_sample` 里做（更靠近数据源），但需要传入姿态，
  而姿态估计在 `sensor-merge` 那侧，耦合大，不如 A 干净。

要点：
- 静止/低速时，重力投影补偿后 x/y 应接近 0，位置不再狂奔。
- **明确标注**：即便补偿了重力，纯 IMU 位置死算**长期仍会漂**（噪声积分发散），
  这只是"不秒级狂飙"的止血，不是根治。
- 建议同时在 demo 里**把 `fused.ok` 的语义说清楚**：无外部校正时位姿不可信，
  Health 的 ok 位应保持 0（现在已经如此，但网页上要让人一眼看懂"位置不可信"）。

### 阶段 2（长期闭环，本次只规划不实现）：接入外部校正

让位置/航向真正稳定，需要至少一种绝对/增量观测：
- **光流（Flow）**：`Obs::Flow` 已实现，接上光流传感器即可修正速度、抑制位置漂移。
- **AprilTag（`Obs::AprilTag`）**：已实现，接上相机即可绝对修正位置+航向。
- **磁力计/绝对航向（`Obs::Yaw`）**：已实现，可单独压住 theta 漂移。

`sensor-merge` 已经为这三者都写好了 `update` 分支，缺的是 demo 侧的实际数据源接入。

## 验收标准（阶段 1 修复后）

1. 静止时 `/Catalyst/Demo/Pose` 的 x/y 不再狂奔（补偿后应缓慢漂移，而非 ~465 单位/s）。
2. theta 漂移仍在（0.13 deg/s 量级，阶段 2 才处理），但文档里要说明这是已知限制。
3. `fused.ok` 在无外部校正时保持 false，Health 的 ok 位保持 0，网页能看懂"位姿不可信"。
4. 跑 `scripts/test-arc-crates.sh` 全绿（x86 + armv7 + clippy）。
