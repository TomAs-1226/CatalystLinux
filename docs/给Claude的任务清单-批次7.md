# 给 Claude：批次7 — 融合位姿 XY 仍严重漂移（σ95m）+ Fusion 缺外部闭环 + M0 仍无固件（1.8.4 实测）

> 2026-12-29，1.8.4 上板实测（USB 网络刷入，镜像 sha256 `facf1778…` 校验一致）。
> 先说明：1.8.4 的 `arc-gravity` 分支（`59e7db0` 重力补偿 + ZUPT）我已经核实
> **已正确落地**（`gravity.rs` 的 `Leveler` 去重力 + `imu_levelled` 的 ZUPT 都在）。
> 本 ticket 说的是**剩余的问题**，不是重复要求已做的修复。

---

## 问题 1（核心）：重力补偿 + ZUPT 后，XY 依然严重漂移，回不到原点

### 现象（demo 网页 `/Catalyst/Demo/Pose` 截图实测）

用户「把机器人动一下，再放回原位」，XY 一直在飘，回不到原来的点。截图数据：

```
x = -32.76 m     y = 21.69 m     θ = -4.23°
vx = -7.76 m/s   vy = 5.43 m/s   ω = 0.01 rad/s
σ = 95.30 m / 137.2°
```

界面右上角标「● 推算 · 会漂移」，光流面板「—」（无数据）。

### 根因分析（纯 IMU 死算的物理极限，不是新 bug）

1.8.4 的重力补偿 + ZUPT 已经让「静止时不再狂飙」（批次5 的止血目标已达成）。
但用户现在测的是**真实运动**：

- **运动期间**：加速度积分累积误差，无外部观测消除 → 位置误差按时间平方级增长。
- **停下后**：ZUPT 能把**速度**归零，但**已经累积的位置误差无法修正**（ZUPT 只
  修正速度，不修正位置）。
- 所以「动一圈回到原点」时，位置已经偏了 -32.76 / 21.69 米，σ 涨到 95m。

**结论**：要「回到原点」这个诉求，光靠 IMU（即便有重力补偿+ZUPT）在物理上做不到，
必须接入外部观测做闭环。这正是批次5 阶段2 说的，本轮必须真做。

### 现状核对（1.8.4 已做 / 未做）

已做（`sensor-merge/src/lib.rs`，1.8.4）：
- ✅ `Leveler` 去重力（`gravity.rs`，386 行），`lv.horiz` 是水平加速度
- ✅ ZUPT（`imu_levelled` 里 `diag.zupt = p.zupt && lv.still && !flow_fresh`，静止
  时把 VX/VY 归零）
- ✅ `diag.still` / `diag.tilt_deg` / `diag.gyro_bias` 诊断字段

未做（根因所在）：
- ❌ `userland/apps/demo/src/main.rs` 仍只有 `Obs::Imu(t.sample)` 一个观测源，
  **光流 / AprilTag / Yaw 一个都没接入**
- ❌ `fused.ok` 恒 false（要求 `initialized`，而 `initialized` 只在收到 AprilTag
  或 `reset_absolute` 时为 true），所以网页始终显示「推算 · 会漂移」

### 本轮要求：真正接入外部观测，让位置闭环

请至少接入一种（按可行性排序）：

1. **光流（`Obs::Flow`，最优先）**：`sensor-merge` 的 `flow()` 已实现，demo 缺的是
   实际数据源。光流能测机器人自身速度，直接抑制运动期间的位置漂移，是最现实
   的闭环手段。需先解决问题 2（光流默认不读）。
2. **AprilTag（`Obs::AprilTag`）**：`update` 已实现，接相机可**绝对**修正位置+航向，
   这是唯一能让「回到原点」精确成立的观测（绝对定位）。若机器人有相机，强烈建议。
3. **Yaw（`Obs::Yaw`）**：已实现，单独压 θ 漂移（0.13 deg/s 的航向漂移）。

### 验收标准

1. 接入光流后：用户「动一下放回」，XY 漂移应大幅收敛（不再 95m 量级）。
2. 接入 AprilTag 后：`fused.ok` 变 true，位置能绝对闭环，回到原点误差收敛到
   厘米/分米级（取决于 AprilTag 精度）。
3. 无外部观测时：`fused.ok` 保持 false，网页「推算·会漂移」提示保持（这是对的）。
4. `scripts/test-arc-crates.sh` 全绿。

---

## 问题 2：光流「默认不读」，是闭环的最大阻碍

### 现象

demo 网页光流面板「—」，右侧文字「默认不读（会抢…」（完整应为「会抢 SPI1 总线」）。

### 根因

光流传感器（floor tracking）和 IMU 共享 SPI1（README：IMU 在 SPI1 cs=104，光流在
SPI1 cs=21，中断脚 20）。当前光流默认不读，避免抢 IMU 的 SPI1 总线。

### 建议

光流是让位姿闭环最现实的增量观测（AprilTag 要相机、Yaw 要磁力计，可能都没接）。
请评估：
- SPI1 上 IMU（416Hz FIFO 流式）和光流能否分时复用（比如 IMU 用 FIFO 批量读，
  光流在空闲周期读），或把光流切到别的总线。
- 确认光流传感器是否实际已焊接/接入（若硬件上没接，请说明，转而用 AprilTag）。

---

## 问题 3：Cortex-M0 仍无固件（waiting-for-rpmsg，link_ups=0）

### 现象（1.8.4 实测，与批次6 完全一致）

```
cat /sys/devices/platform/fff84000.mcu/status
magic 5453304d
state waiting-for-rpmsg
fw_version 1.0.0
heartbeat 23844
link_ups 0        ← 仍是 0，rpmsg 握手从未发生
a7_addr 0         ← A7 从未说话
rx_frames 0
```

### 结论

批次6 已定位：M0 固件加载运行正常，卡在**等待 A7 侧 rpmsg 握手**。`m0-link` crate
仍无 `/dev/rpmsg*` backend。A7 侧没有任何程序去 open `/dev/rpmsg_ctrl0` 创建
`"rpmsg-raw"` endpoint。

### 本轮要求

请把批次6 问题2 的 rpmsg 握手真正实现（不再是「后续版本」）：
1. 实现 `m0-link` 的 `/dev/rpmsg*` backend（open `/dev/rpmsg_ctrl0`，创建 endpoint
   `"rpmsg-raw"`）。
2. 一个客户端在启动时完成握手，让 `link_ups` 0→1、`state`→`linked`、`a7_addr` 非 0。
3. 用 `m0ctl ping` 验证收发。

参考：`firmware/m0/include/catalyst_m0_abi.h`（`CATM0_RPMSG_NAME`、
`CATM0_RPMSG_EPT_ADDR=30`）、内核 `samples/rpmsg/rpmsg_client_sample.c`、
`docs/m0-realtime-design.md`。

---

## 优先级建议

1. **问题2 + 问题1（光流接入闭环）**：一起做，这是用户核心诉求「回得到原点」的关键。
   若光流硬件未接，则做 AprilTag。
2. **问题3（M0 rpmsg）**：批次6 已列方案，工作量明确，可并行。

---

## 附：本次上板实测环境

- 板子：Catalyst Arc，1.8.4-arc
- IMU：LSM6DS3TR-C，`lsm6ds3tr-c_gyro` + `lsm6ds3tr-c_accel` 两个 IIO 设备
  （内核日志仍 `unsupported whoami [00]`，靠 catalyst-imu 兜底脚本救起，SPI1
  时钟 gate 治本问题仍未解决，见批次4）
- CAN：`can0 state UP`（批次6 的 down 问题在 1.8.4 已修复 ✅）
- 运行服务：catalyst-demo、nt-web、telemetryd、catalyst-can-probe、catalyst-ledd
