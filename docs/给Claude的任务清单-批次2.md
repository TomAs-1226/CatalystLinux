# 给 Claude 的任务清单 — Catalyst Arc 上板前收尾（批次 2）

> 分支 `arc`。上一批（Ghost 4 crate + ghostd + 1.7.0 镜像）已完成并 review 通过。
> 这一批的目标：**把剩余缺口补完，让 Thomas 能刷 1.7.0 上板实测新功能**。
> 按优先级排序，**先做 P0，做完 P0 就能刷机上板跑通主干**。

---

## P0 — 阻塞刷机实测（必须先做完）

### 1. `arc-run` 板级后端（真实 Hardware trait）
**现状**：`userland/crates/arc-runtime` 只有 `MockHardware` 模拟器，只能 `check`/`dry-run`，不能驱动真实硬件。
**要做的**：实现 `Hardware` trait 的板级后端：
- `socketcan`（`arc-can` 已有 `CanSocket`，复用）
- `libgpiod` 1.x（注意：板子是 libgpiod **1.x**，不是 2.x）
- IIO sysfs 读 IMU（LSM6DS3TR-C，路径按 `name` 查设备，参考 `telemetryd/src/main.rs` 的 `detect_iio`/`IioImu`）
- 恢复开机自动运行服务（历史提交 `77da9aa` 可直接恢复 `catalyst-arc-run` autorun，跑 `/data/catalyst/autorun.arc`）

**验收**：`.arc` 程序能真的读 IMU、发 CAN、操作 GPIO；`cargo test` + armv7 qemu 都过。

### 2. Arc 自己的 LSM6DS3 驱动 crate
**现状**：板上 LSM6DS3 这对 IMU 还没有 Rust 驱动 crate，撞击检测只能靠"视觉连续拒绝"这一条路。
**要做的**：新建 `userland/crates/lsm6ds3`（或类似名），实现：
- 通过 IIO sysfs（或直接 spidev）读 accel/gyro/temp，whoami 校验
- 输出 `imu_fusion::Sample`（对接 `sensor-merge::Obs::Imu`）
- 供 `recovery` 做撞击检测（加速度尖峰）、供 `telemetryd` 读 IMU 数据

**验收**：whoami=0x6A 校验 + 读值物理意义正确；单测 + armv7 过。

### 3. 光流标定参数接入（上板前把能定的定了）
**现状**：`ghostd` 的 `--flow-cpm` / `--flow-sign` / `--flow-offset` 是占位默认值，标定系数未知。
**要做的**：写一个标定说明 + 一个 `ghostd calibrate` 子命令（或独立脚本），让 Thomas 上板后：把机器人推直线已知距离 → 反推 cpm；转已知角度 → 定 sign 和轴向。把标定结果写进 `ghostd.conf`。

**验收**：有清晰的标定步骤文档 + 命令；不需要真板（文档+代码骨架即可）。

### 4. IMU whoami=0x00 上板测量方案
**现状**：根因未定（已排除 compatible/CPHA/RMIO 路由/时钟 gate 误判），代码层面无可信修复，必须上板测。
**要做的**：写一份**上板测量步骤**（`docs/telemetry/IMU上板测量.md`）：
- 串口登板 → 用 `spidev_test` 或 `devmem` 读 SPI1 寄存器
- 用示波器/逻辑分析仪抓 CS/SCLK/MOSI/MISO 四线，看 MISO 是否被拉低、CS 时序对不对
- 给出"每个可能根因对应哪个测量/现象"的判定表

**验收**：一份 Thomas 能照着执行的测量 SOP + 判定表。

---

## P1 — 上板后要验证/校准（可与 P0 并行，但需真板）

### 5. 上板实测清单（Thomas 刷机后跑）
写一份 `docs/telemetry/上板实测清单.md`，覆盖：
- IMU：`iio_info` 出现 `lsm6ds3tr-c_accel/gyro`，whoami=0x6A
- CAN：`catalyst-status can` 有值，接 roboRIO 能嗅探到设备
- `ghostd`：`ghostd run --rio ... --flow ...` 能连上 Systemcore 的 NT，`Health` 心跳、`Pose` 发布
- `telemetryd`：浏览器打开仪表盘能看到真实 IMU/CAN/位姿数据
- `benchmark`：跑一轮，记录 NEON GFLOPS / AES 硬件 vs 软件 / 融合延迟 / 多核加速比 的实测值
- M0：无固件前 `rockchip_amp` 是否要 disable（风险 A）

### 6. 默认参数调优（需比赛日志）
`traj-replan` 的 `max_v`/`max_accel`/`robot_radius`、`recovery` 的阈值、`sensor-merge` 的噪声都是占位。**这步等有真实日志再做，先不动。**

---

## P2 — 需要 Thomas 决策的（不用写代码，列出来等他拍板）

### 7. 决策清单（回复即可，不用做）
1. 无 M0 固件前，`rockchip_amp`/`rpmsg` 是否 `disabled`？（Claude 倾向先关，避免 M0 SRAM 跑垃圾代码）
2. CAN 默认参数：1 Mbit/s 经典 CAN 对不对？要不要 CAN FD（如接 CANivore）？
3. 1.7.0 镜像要不要作为 GitHub Release 发布（需打 tag）？
4. `ghostd` 的 `--base` 用 `Ghost/Rebuilt`（默认）还是 `Ghost`？
5. M0 固件用哪个 RTOS（RT-Thread / 裸机 HAL / 其他）？（决定 SDK 选型，见 P3）

---

## P3 — M0 固件（单独一块，需 SDK，最重）

### 8. M0 实时核固件
**现状**：`docs/m0-realtime-design.md` + `userland/crates/m0-link`（rpmsg 协议 + A7 trait + M0 骨架）已写好。固件本体没写。
**要做的**（需 Rockchip RTOS SDK / rpmsg-lite，云电脑能下）：
- 按 `docs/m0-realtime-design.md` §4 的 M0 骨架实现固件：入口 0xfff80000、链接脚本、rpmsg-lite 初始化、1kHz 采集循环、上报 IMU/编码器
- 消息协议照 `m0-link` 的帧格式（magic 4D30 / type / seq / CRC-16）
- 编出固件 bin，给出加载到 0xfff80000 的路径（A/B 分区，见 `os/board/catalyst-arc/m0-firmware.md`）

**验收**：固件 bin 编出；A7 侧 `m0-link` 能通过 `/dev/rpmsg*` 收到 M0 的 `IMU_SAMPLE`。**需要真板联调，可先做到"能编+能加载"为止。**

---

## 通用规矩（Catalyst 标准，务必遵守）

1. 单位：米/度/秒/rad/s/m/s²；位姿轨迹 f64，传感器 f32；算法 crate 不做 I/O。
2. **不要改 FrcCatalyst 的 CSV/NT 契约**；`.rebuilt.csv` 必须与 `GhostReplay` 逐字节同格式。
3. 每个改动带测试，x86 + armv7 qemu 都过，clippy `-D warnings` 干净。
4. 新增 crate 同时加进 `userland/Cargo.toml`（members + workspace.dependencies）+ 更新 `Cargo.lock`。
5. 本地无 Rust 工具链，**编译/测试在云电脑（t5810 pool）跑**，别在 Thomas 本机跑。
6. 文件 UTF-8 无 BOM；不要用 PowerShell `Set-Content` 写文件。
7. 不要 push/tag/发布，除非 Thomas 当次会话明确要求。

---

## 一句话总结（给 Claude）

**先做 P0（1-4）**：arc-run 板级后端 + LSM6DS3 驱动 + 光流标定 + IMU 上板测量方案 —— 这四件做完，Thomas 就能刷 1.7.0 上板，跑通「IMU 读出 + CAN 嗅探 + ghostd 心跳 + telemetryd 仪表盘 + benchmark」一整条主干。**P1/P2/P3 视 Thomas 决策和真板进度再推进。**
