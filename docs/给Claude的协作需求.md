# 给 Claude 的协作需求（Catalyst Arc）

> 本文把「我这边不太确定、需要你在云端补」的东西列清楚。代码骨架和能确定的部分
> 都已经写好并 commit 了，下面每一项都标了状态和卡点。

## 背景速览

- 板子：Catalyst Arc，RK3506G2（3×Cortex-A7 + 1×Cortex-M0，128MB），FRC 机器人传感器协处理器。
- 系统：Catalyst Linux（headless Buildroot），构建命令 `bash scripts/build-arc-image.sh`。
- 工具链：Bootlin armv7-eabihf（musl），**NEON 已启用**（`BR2_ARM_FPU_NEON_VFPV4=y`）。
- 关键硬件：LSM6DS3TR-C IMU（SPI1）、CAN FD（CAN0）、Qwiic I2C0、DI1-DI8 数字输入、PMW3901 光流头（SPI1）、硬件 crypto-v4 引擎、Cortex-M0 实时核。

---

## 1. M0 实时核（Cortex-M0）固件 —— 最大缺口

**状态**：Linux 侧（内核配置 + 设备树）已写好，**M0 固件完全没有**。

**卡点**：M0 固件需要 Rockchip SDK（`rtos/bsp/rockchip/rk3506-32/`），不在这个仓库里。
且 SDK 的 rpmsg-lite `porting/platform/` 下**没有 RK3506**，要参照 RK3562 自己写。

**需要你做的**（详见 `os/board/catalyst-arc/m0-firmware.md`）：
1. 写 rpmsg-lite 的 RK3506 porting 层（mailbox revision 0x200，寄存器偏移和 RK3562 的 0x100 不同）。
2. 写一个最小 M0 固件（裸机或 RT-Thread），点灯 + 一条 rpmsg 回环。
3. 固件加载路径：`rockchip,amp` 驱动只开时钟，不加载固件；固件要放 0xfff80000（SRAM），
   由 U-Boot 或 `/dev/mem` 加载器写入 + 复位释放。

**我的不确定性**：rpmsg 的 `rockchip,link-id` 和 vring 地址、M0 向量表、AMP SMC 路径
是否被 `rk3506_tee_v2.50.bin` 支持——这些要你在有 SDK 的环境里验证。

---

## 2. GhostReplay 的 NT 发布格式

**状态**：`crates/ghost-replay` 已经写好 CSV 记录/回放 + 插值，与 FrcCatalyst 的
`GhostReplay.java` 位兼容（`ghosts/<name>.csv`，格式 `t,x,y,thetaDeg`）。

**缺口**：FrcCatalyst 发布的是 **WPILib `Pose2d.struct`**（一个结构体 struct topic），
不是简单的 double。我写的 `crates/catalyst-nt` 目前只支持基础类型（double/int/bool/数组），
**还没实现 NT4 的 struct schema 发布**（`getStructTopic(...).publish()`）。

**需要你做的**：给 `catalyst-nt` 补 NT4 struct 发布能力，让 `/Catalyst/Ghost/Pose` 能发
`Pose2d { x, y, rotation }` 的 schema。参考 WPILib 的 `StructPublisher` 和 NT4 的
`setproperties`/schema 消息格式。或者，退一步，用三个 double topic
（`Ghost/Pose/x`、`Ghost/Pose/y`、`Ghost/Pose/thetaDeg`）也能被 AdvantageScope 读，
但不如原生 struct 干净。

---

## 3. Pigeon 2.0 的 CAN 数据解析

**状态**：`crates/imu-fusion` 已经写好**多 IMU 刚体融合算法**（通过已知两块板的位置
算相对速度/形变，含单测），这是纯数学，不依赖 Pigeon 的具体协议。

**缺口**：Pigeon 2.0 的数据是 Phoenix 6 的**专有 CAN 信号帧**（signal ID 编码），不是
FRC 通用 CAN API 帧。我**没有实现 Pigeon 的 CAN 解析**。

**两个可行路径**（你选一个）：
- **A（推荐，简单）**：Pigeon 数据由 roboRIO 读出来，通过 NetworkTables 发给 Arc
  （`/Catalyst/Ghost/Pose` 同款机制），Arc 拿到的已经是 yaw/pitch/roll/角速度，直接喂
  `imu-fusion`。**这条我已经打通了一半**（catalyst-nt 能发布，imu-fusion 能融合）。
- **B（复杂）**：Arc 直接挂在 CAN 总线上解析 Phoenix 6 信号帧，需要逆向 CTRE 的
  `Pigeon2` 信号定义（signal ID 表）。工作量大，且可能受 CTRE 协议变动影响。

---

## 4. NEON SIMD 库的实机验证

**状态**：`crates/neon-dsp`（C + NEON intrinsics + Rust FFI）已写好，含标量回退和
AES FIPS-197 自检。

**缺口**：本机没有 ARM 交叉工具链，**没编译验证过**。

**需要你做的**：在 armv7 目标上 `cargo test -p neon-dsp`（或 `qemu-arm`）跑一遍，
确认 intrinsics 没写错。重点看 `neon_quat.c` 的 Mahony/Madgwick 互补滤波（这是给
`imu-fusion` 和里程计用的姿态解算）。

---

## 5. 光流 + IMU 的里程计（视觉惯性）

**状态**：`crates/flow-sensor`（PMW3901 驱动 + 位移积分 + 陀螺补偿）已写好，但
**陀螺补偿的符号约定和标定系数是猜的**（代码里标了 TODO）。

**需要你做的**：上板后实测标定（把机器人放在已知转速/位移下，反推标定系数）。
README 里写了标定流程。

---

## 6. Catalyst Ghost 二次开发：轨迹重建与合并计算（note，不实现）

**状态**：**只有设计文档，没有代码**。完整 spec 见 `docs/轨迹重建与合并计算设计.md`。

**定位修正**：FrcCatalyst 的 `GhostReplay` 目前只是"录制位姿 → 线性插值回放 → 发布
`/Catalyst/Ghost/Pose` 给 AdvantageScope 显示"，**没有**障碍物避让、误差修正、融合重建、
recovery。真实场上不能拿录制的轨迹直接跑（有障碍物、有打滑/漂移误差、可能被撞偏）。

**要你开发的重建 pipeline（四阶段，各一个 crate + 单测）**：
1. **`traj-smooth` 误差修正/平滑**：去噪 → 等弧长重采样 → 三次样条/贝塞尔，输出曲率连续的参考线。
2. **多传感器合并计算**（扩展 `imu-fusion` / `flow-sensor`）：IMU + 光流 + AprilTag 做
   EKF/VIO，输出高置信位姿——这是"合并计算"的核心。
3. **`traj-replan` 障碍物避让**：纯追踪（Pure Pursuit）+ 动态窗口法（DWA），避障 + 贴参考线。
4. **Recovery**：被碰撞 / off-course 时与视觉**并行修正**（AprilTag 绝对定位 + 光流把真实
   位置拉回来，不再信漂掉的里程计），分级响应（小偏差拉回 / 大偏差重规划 / 丢定位停车）。

**接口约定**：输出回写 `ghosts/<name>.rebuilt.csv`（与 FrcCatalyst 同格式）+ 发布
`/Catalyst/Ghost/{Pose,Ref,State}` 到 NT。单位 `t` 秒、`x/y` 米、`theta` 度；`f32`、
纯几何、零 I/O，可 `cargo test`。

**边界**：不逆 Phoenix 6 协议（Pigeon 走 NT 转发）、不改 FrcCatalyst CSV/NT 契约、不本地编译。

---

## 一句话总结

你优先做 **1（M0 固件）** 和 **2（NT struct 发布）**，这两块是当前最大的硬缺口；
**3 建议走路径 A**（NT 转发，不用逆 Phoenix 协议）；**4、5** 是有环境后验证+标定。
**6（Ghost 轨迹重建）只有 note**，算法四阶段按"合并计算 → 平滑 → 避障 → recovery"
顺序开发，各一个 crate。
所有代码骨架和能确定的部分都已经在仓库里了。
