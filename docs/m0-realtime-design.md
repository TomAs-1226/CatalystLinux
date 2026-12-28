# Catalyst Arc — Cortex-M0 实时核设计（异构并行实时采集）

> 目标读者：云电脑上写 M0 固件的 Claude，以及写 A7 侧融合/遥测代码的人。
> 本文件 + `userland/crates/m0-link` 是**接口契约**：两边的字节序、定点格式、消息类型都已定死，照着实现即可互通。
> 固件实现在 `firmware/m0/`（RT-Thread 5.2.2 + rpmsg-lite 5.6.0，见其 `README.md`）；加载与内存布局见
> `os/board/catalyst-arc/m0-firmware.md`；历史背景见 `docs/arc-1.7.0-report.md` 第 4/5 节（已知问题 A/B/C/D）。

---

## 1. 架构定位：谁干什么、为什么

RK3506G2 是 **3×Cortex-A7（NEON + VFPv4）+ 1×Cortex-M0（无 FPU，200 MHz）** 的异构 SoC。
当前所有实时采集都在 A7 上做，问题在于：

- 1 kHz IMU/编码器原始采样、低延迟 CAN 处理，本质是**固定节拍、整数/定点**的小循环；
- A7 的 Linux 有调度抖动（内核线程、软中断、功耗管理），1 kHz 采样会漏节拍；
- 这些活如果占着 A7，EKF 融合、NEON DSP、NetworkTables 发布这些**重计算**会被打断。

所以把两类工作分到两个核上：

| 职责 | Cortex-M0（实时核） | Cortex-A7（Linux） |
| --- | --- | --- |
| 高频采集 | **编码器正交计数**（20 kHz 采样）、µs 时间基、1 kHz 节拍、心跳/状态；IMU 与 CAN 见 §1.1（第一阶段不在 M0） | IMU（`st_lsm6dsx`，SPI1）、CAN |
| 定点/整数 | 全部在 M0 上：定点换算、计数器、时间戳、CRC | — |
| 重计算 | 不做 | **EKF 融合**（`sensor-merge`）、**NEON DSP**、**NT 发布**、AprilTag 视觉 |
| 浮点 | 无 FPU，**禁止浮点**，只用整数/定点 | 有 NEON/VFP，随便用 `f32`/`f64` |
| 通信 | 只发原始/定点数据，经 rpmsg | 收数据、做时钟同步、下发配置 |

**为什么要异构并行**：M0 是硬实时（中断到中断抖动为单个时钟周期量级），1 kHz 采样节拍由 M0 的硬件 timer 保证，
不受 Linux 调度影响；A7 拿到的是已经对齐、带时间戳的定点样本，直接喂 EKF。两边通过 rpmsg 解耦，
A7 卡顿只会导致 M0 侧的发送缓冲增长/丢弃（有丢包计数），不会让采样节拍本身乱掉。

**通信选型**：RK3506 没有 remoteproc。M0 由我们自己的加载模块 `catalyst-arc-m0.ko`（DT 节点
`mcu@fff84000`，compatible `catalyst,arc-m0`）校验镜像、拷进 SRAM、开时钟、释放复位——**没有合格镜像就不放开复位**，
所以 M0 永远不会跑垃圾（取代原来只开时钟的 `rockchip,amp` 节点）。数据走 `rockchip,rpmsg`（compatible 是
`rockchip,rpmsg`，**不是** `rk3506-rpmsg`）+ mailbox：Linux→M0 用 mailbox3 的 A2B，M0→Linux 用 mailbox0 的 B2A
（新数据）和 mailbox3 的 B2A（已消费缓冲），link-id `0x03`。M0 端点名 `rpmsg-raw`，地址 30，Linux 上是 `/dev/rpmsgN`。

### 1.1 外设归属（第一阶段）

| 外设 | 归属 | 说明 |
| --- | --- | --- |
| SPI1 + LSM6DS3TR-C | **Linux**（`st_lsm6dsx`） | M0 **不碰 SPI1**：两个主机同时驱动同一个 SPI 控制器会互相打断传输、破坏寄存器状态。第一阶段 IMU 留在 Linux；`IMU_SAMPLE` 协议保留，M0 对 IMU 请求回 `ACK status=2`（不支持）。以后要把 IMU 移到 M0，必须先在 DT 里把 `&spi1` 设 `disabled`（Linux 不再绑定），两边同一个版本一起切换。 |
| CAN | **Linux**（`catalyst-can`） | 不变。 |
| GPIO0 DI1..DI8（编码器） | **M0 只读** | M0 只读 GPIO0 的 `EXT_PORT` 输入寄存器，从不写 GPIO0 任何寄存器，Linux 的 GPIO/pinctrl 仍然拥有这些引脚（输入、上拉配置）。4 路正交：enc0=A21/B20，enc1=19/18，enc2=17/16，enc3=15/14（GPIO0 位号）。 |
| TIMER0 通道 5 | **M0** | 24 MHz 自由运行，µs 时间基。Linux 用 arch timer，不用它；时钟由加载模块的 `assigned-clock-rates` 设好。 |
| mailbox0 / mailbox3 的 B2A | **M0 写** | A2B 方向由 Linux 写、M0 读并清。 |
| WDT0/WDT1 | **都不碰** | 看门狗策略见 §4。 |
| DDR 0x07c00000（rpmsg 共享区） | 共享 | vring 用前 64 KiB；0x07c10000 起 4 KiB 是 M0 状态页（`firmware/m0/include/catalyst_m0_abi.h`）。 |

---

## 2. rpmsg 消息协议（核心契约）

### 2.1 帧格式

所有多字节字段**一律小端（little-endian）**（Cortex-M0 与 ARM A7 都是小端）。

```
offset  size  字段          说明
0       2     magic         0x4D 0x30（ASCII "M0"）
2       1     version       1
3       1     type          消息类型（见 2.2）
4       2     seq           u16，LE —— 每方向独立递增的序号（回绕）
6       2     payload_len   u16，LE —— payload 字节数，≤ 480
8       2     checksum      CRC-16/CCITT-FALSE，覆盖 bytes[0..8] 全部 + payload
10      n     payload       按 type 解释（见 2.3）
```

- 帧头固定 **10 字节**；`payload_len ≤ 480`（保证单条消息能塞进 512 字节的 rpmsg vring buffer，
  给 rpmsg/virtio 头留 22 字节余量）。
- **CRC-16/CCITT-FALSE**：poly `0x1021`，init `0xFFFF`，MSB 先，不反射、不异或。
  校验值 `CRC("123456789") == 0x29B1`（自检用）。
  M0 无 FPU 也能做：纯移位 + 异或，见 4.3 的 C 参考实现。

### 2.2 消息类型枚举（`type` 字节）

bit7 区分方向：`0` = A7→M0（下行），`1` = M0→A7（上行）。

| type | 名称 | 方向 | 含义 |
| --- | --- | --- | --- |
| `0x01` | `START_ACQ` | A7→M0 | 开始/重启采集 |
| `0x02` | `STOP` | A7→M0 | 停止采集（payload 空） |
| `0x03` | `CONFIG` | A7→M0 | 传感器配置 |
| `0x04` | `ACK` | A7→M0 | A7 回执 |
| `0x05` | `TIME_SYNC` | A7→M0 | 下发 A7 时间基准 |
| `0x06` | `PING` | A7→M0 | 心跳（payload 空） |
| `0x81` | `IMU_SAMPLE` | M0→A7 | 一帧 IMU 原始采样（定点） |
| `0x82` | `ENCODER_TICK` | M0→A7 | 编码器计数增量 |
| `0x83` | `TELEMETRY` | M0→A7 | 周期健康上报 |
| `0x84` | `ERROR` | M0→A7 | 错误报告 |
| `0x85` | `ACK_M0` | M0→A7 | M0 回执 |
| `0x86` | `TIME_SYNC_RESP` | M0→A7 | 时钟同步应答 |

### 2.3 定点表示法（M0 无 FPU 的关键约定）

所有物理量在线上是**整数定点**，A7 侧按固定缩放还原为 `f32`：

| 物理量 | 编码 | 缩放 | 1 LSB | 示例 |
| --- | --- | --- | --- | --- |
| 加速度 | `i32` LE | ×1000 | 0.001 m/s² | 9.807 m/s² → `9807` |
| 角速度 | `i32` LE | ×100000 | 0.00001 rad/s | 1 rad/s → `100000` |
| 温度 | `i16` LE | ×100 | 0.01 ℃ | 31.5 ℃ → `3150` |
| 时间戳 | `u32` LE | ×1 | 1 µs | M0 本地 µs，回绕周期 ≈ 71.6 分钟 |
| A7 时间 | `u64` LE | ×1 | 1 ns | `CLOCK_MONOTONIC` |

选择整数而非 `f32` 字节的原因：M0 无 FPU，`f32` 软浮点又慢又占栈；定点用一两条整数指令即可，
且两边缩放固定，不依赖编译器浮点布局。

### 2.4 各消息 payload 字节布局

#### 2.4.1 `IMU_SAMPLE`（0x81，M0→A7）—— 34 字节

```
offset  size  字段        说明
0       4     t_m0_us     M0 本地时间戳，µs（u32 LE）
4       2     seq         采样序号（u16 LE），0 起递增；A7 据缺口判丢包
6       4     accel_x     m/s² × 1000（i32 LE）
10      4     accel_y
14      4     accel_z
18      4     gyro_x      rad/s × 100000（i32 LE）
22      4     gyro_y
26      4     gyro_z
30      2     temp_c      ℃ × 100（i16 LE）
32      2     flags       bit0=accel 有效, bit1=gyro 有效, bit2=FIFO 溢出, bit3=时间戳回绕
```

坐标系与 `sensor-merge`/`imu-fusion` 一致：**x 前、y 左、z 上**（机器人坐标系）。

#### 2.4.2 `ENCODER_TICK`（0x82，M0→A7）—— 16 字节

```
offset  size  字段
0       4     t_m0_us     µs（u32 LE）
4       1     encoder_id  0..3
5       1     flags       bit0=方向（A 相超前）
6       4     delta       i32 LE，自上次上报以来的计数增量（有符号）
10      4     position    i32 LE，绝对累计计数（有符号）
14      2     period_us   u16 LE，最近一个完整周期时长 µs（测速），0=未知
```

M0 实现（`firmware/m0/app/enc.c`）：`period_us` = 最近连续 4 个同向边沿（一个完整正交周期）所跨的时间；
换向、非法跳变或超过 65.535 ms 没有边沿时为 0；超过 65535 µs 饱和为 0xFFFF。`delta`/`position` 按 `enc_mode`
缩放（x1/x2/x4，向下取整）。有变化时上报，静止时每 100 ms 发一次保活。

#### 2.4.3 `TELEMETRY`（0x83，M0→A7）—— 16 字节

```
offset  size  字段
0       4     t_m0_us     µs（u32 LE）
4       1     state       0=idle, 1=acquiring, 2=error
5       1     cpu_load_pct M0 负载百分比
6       2     imu_hz      u16 LE，实际 IMU 采样率 Hz（LSM6DS3 可到 6667 Hz，u8 放不下）
8       2     enc_hz      u16 LE，实际编码器速率 Hz
10      2     dropped     u16 LE，M0 因发送缓冲满丢弃的采样数
12      2     overrun     u16 LE，传感器 FIFO 溢出次数
14      2     temp_m0_c   ℃ × 100（i16 LE），M0 内部温度（若可读）
```

第一阶段字段含义：`imu_hz`=0（M0 不采 IMU）；`enc_hz`=上一秒编码器帧数（饱和 255）；`dropped`=因 rpmsg 缓冲满
丢弃的帧数；`overrun`=编码器非法跳变（两相同时变）次数；`temp_m0_c`=-32768（不可读）；`state` 2 = 软件看门狗
判定采集任务停摆。A7 发 `PING` 时 M0 立即回一条 `TELEMETRY`。

#### 2.4.4 `ERROR`（0x84，M0→A7）—— 8 字节

```
offset  size  字段
0       4     t_m0_us     µs（u32 LE）
4       1     code        0x01 IMU 通信失败, 0x02 IMU FIFO 溢出, 0x03 编码器故障,
                          0x04 rpmsg 链路断开/重连, 0x05 配置非法, 0x06 看门狗/复位原因, 0xFF 其他
5       1     sub         0=IMU, 1=编码器, 2=rpmsg, 3=通用
6       2     detail      u16 LE（依赖 code，如 whoami 读到的值）
```

#### 2.4.5 `START_ACQ`（0x01，A7→M0）—— 4 字节

```
offset  size  字段
0       1     sources     bit0=IMU, bit1=编码器, bit2=CAN（预留）
1       1     enc_mode    正交倍频：0=x1, 1=x2, 2=x4
2       2     imu_hz      u16 LE，请求采样率 Hz；0=芯片最高，0xFFFF=不采 IMU
```

> 2026-12-28 复审改动：原稿 `imu_hz` 是 u8，放不下 833/1666 Hz（原单测里的 1000 根本编译不过），
> 改为 u16；`ACK`（0x04）与 `ACK_M0`（0x85）解码成两个不同的 `Msg` 变体，保证解码后再编码字节不变。

#### 2.4.6 `CONFIG`（0x03，A7→M0）—— 8 字节

```
offset  size  字段
0       1     imu_odr        ODR：0=12.5Hz 1=26 2=52 3=104 4=208 5=416 6=833 7=1666 8=3333 9=6667
1       1     fs_accel       量程：0=±2g 1=±4g 2=±8g 3=±16g
2       1     fs_gyro        量程：0=±125dps 1=±250 2=±500 3=±1000 4=±2000
3       1     imu_lpf        LPF 带宽选择（LSM6DS3TR-C 寄存器相关）
4       1     enc_mask       使能的编码器位掩码（bit0..3）
5       1     telemetry_hz   遥测上报频率 Hz；0=关，默认 10
6       1     reserved0
7       1     reserved1
```

> 注：定点缩放（2.3）**不随量程变化**——M0 负责把芯片原始计数按当前量程换算成固定单位的定点值，
> A7 永远按固定缩放解码，不需要知道当前量程。（若以后想省 M0 的换算开销，可加“发原始计数 + scale”的变体，
> 但那要改 A7 解码，属于破坏性变更，需双方同步。）

#### 2.4.7 `ACK` / `ACK_M0`（0x04 / 0x85）—— 4 字节

```
offset  size  字段
0       1     acked_type  被确认消息的 type
1       1     status      0=OK，非 0=错误码
2       2     seq_echo    被确认消息的 seq（u16 LE）
```

`status`：0 = OK；1 = 参数非法（随后还有一条 `ERROR code=0x05`）；2 = 不支持（第一阶段：请求 IMU 或 CAN）。
`START_ACQ` 同时请求了编码器和不支持的源时，编码器照常开始，ACK 仍是 2。

#### 2.4.8 `TIME_SYNC`（0x05，A7→M0）—— 12 字节

```
offset  size  字段
0       8     t_a7_ns     A7 发送时刻的 CLOCK_MONOTONIC，ns（u64 LE）
8       4     t_m0_echo   上次收到的 M0 时间戳 µs（u32 LE），首次为 0，用于往返估计
```

#### 2.4.9 `TIME_SYNC_RESP`（0x86，M0→A7）—— 12 字节

```
offset  size  字段
0       4     t_m0_us     M0 离开时的本地时间 µs（u32 LE）
4       8     t_a7_echo   A7 下发的时间戳回显（u64 LE）
```

**时钟同步约定**（采样时间戳）：
- M0 用本地硬件 timer 打时间戳（µs），从 boot 起递增，回绕周期约 71.6 分钟。
- A7 周期（约每 1 s）发 `TIME_SYNC{t_a7_ns}`，记发送时刻本地 `t1`；M0 回 `TIME_SYNC_RESP{t_m0_us}`，
  A7 记接收时刻本地 `t4`。实现上 M0 不在中断里回：链路线程每 1 ms 轮询一次，`t_m0_us` 在帧真正交给 rpmsg 的那一刻
  才打，所以回复延迟最多 ~1 ms 但时间戳是准的；排不上队的迟到回复直接丢弃（A7 重发）。A7 取多轮里往返最短的一次。
- 若 M0 回得够快，`t2 ≈ t3 ≈ t_m0_us`，则 **offset = t_m0_us − (t1+t4)/2**（µs 与 ns 换算后）。
- A7 把 `IMU_SAMPLE.t_m0_us` 换算成 A7 单调时间：`t_a7 = t_m0_us + offset`。
- 误差来源是 mailbox 中断延迟（几 µs 量级），对 EKF 足够；若要求更高，用 `t_m0_echo` 做往返滤波。

### 2.5 会话时序（典型流程）

```
A7                                   M0
 |── CONFIG（ODR/量程/遥测） ────────▶|
 |◀────────────── ACK_M0 ─────────────|
 |── START_ACQ ──────────────────────▶|
 |◀── IMU_SAMPLE ×N / ENCODER_TICK / TELEMETRY ──  （按节拍）
 |── TIME_SYNC ─────────────────────▶|
 |◀────────────── TIME_SYNC_RESP ────|
 |── STOP ──────────────────────────▶|
 |◀────────────── ACK_M0 ─────────────|
```

- 上电后 A7 先 `CONFIG` → 等 `ACK_M0` → `START_ACQ`。
- 采集期间 M0 主发 `IMU_SAMPLE`（1 kHz）与 `ENCODER_TICK`（事件式），周期 `TELEMETRY`（默认 10 Hz），
  出错发 `ERROR`。
- A7 收到非 ACK 消息不强制回 ACK（1 kHz 逐帧回 ACK 会占满下行带宽）；只有 `CONFIG`/`START_ACQ`/`STOP`
  这类命令需要 M0 回 `ACK_M0`，A7 超时未收到即重发（`seq` 不变，幂等）。
- **A7 必须先说话**：rpmsg 只有在 A7 发过第一帧后 M0 才知道它的端点地址，所以 A7 打开 `/dev/rpmsgN` 后先发
  `PING`（或 `CONFIG`）。A7 超过 3 s 不发任何帧，M0 停止上报并清空发送队列（下次收到帧即恢复）——A7 采集期间至少
  每秒发一次 `PING`。`seq` 在帧真正发出时分配，所以 M0 的帧 `seq` 连续，有空洞就说明 A7 侧丢了。

---

## 3. A7 侧接口骨架（Rust）

放在 `userland/crates/m0-link`（**新建**，未改动任何已有 crate）。三部分：

- **消息类型 + 序列化**：`Msg` 枚举、`encode`/`decode`、CRC、定点常量（`src/lib.rs`，带单测）。
- **传输 trait**：`M0Channel`（只需实现 `send_frame`/`recv_frame` 两个裸字节方法）。
- **高层封装**：`M0Link<C>`（自持 `seq`，提供 `send`/`recv`/`start_acq`/`configure`/`next_imu`）。

### 3.1 关键签名

```rust
// 传输层：真正的后端针对 /dev/rpmsg*（或裸 mailbox）实现它。
pub trait M0Channel {
    type Error: core::fmt::Debug;
    fn send_frame(&mut self, frame: &[u8]) -> Result<(), Self::Error>;
    fn recv_frame(&mut self) -> Result<Option<Vec<u8>>, Self::Error>;
}

// 高层接口：拥有发送 seq，把类型化消息编成帧。
pub struct M0Link<C: M0Channel> { /* ... */ }
impl<C: M0Channel> M0Link<C> {
    pub fn new(chan: C) -> Self;
    pub fn send(&mut self, msg: &Msg) -> Result<u16, LinkError<C::Error>>;
    pub fn try_recv(&mut self) -> Result<Option<Frame>, LinkError<C::Error>>;
    pub fn recv_timeout(&mut self, timeout: Duration, poll: Duration)
        -> Result<Option<Frame>, LinkError<C::Error>>;   // 有界等待；没有固件时总是 Ok(None)
    pub fn start_acq(&mut self, req: StartAcq) -> Result<u16, LinkError<C::Error>>;
    pub fn stop(&mut self) -> Result<u16, LinkError<C::Error>>;
    pub fn configure(&mut self, cfg: ImuConfig) -> Result<u16, LinkError<C::Error>>;
    pub fn time_sync(&mut self, t_a7_ns: u64, t_m0_echo: u32) -> Result<u16, LinkError<C::Error>>;
    pub fn next_imu(&mut self) -> Result<Option<ImuSample>, LinkError<C::Error>>;
}

// 定点 → fusion 类型
impl ImuSample {
    pub fn to_sample(&self) -> imu_fusion::Sample;   // rad/s + m/s²
    pub fn to_obs(&self) -> sensor_merge::Obs;        // Obs::Imu(...)
    pub fn t_m0_s(&self) -> f64;                      // µs → s（f64：f32 过一小时只剩 0.25 ms 精度）
    pub fn dt_since(&self, prev: &ImuSample) -> f64;  // 两帧间隔 s，跨 u32 回绕
}
```

### 3.2 收 `IMU_SAMPLE` 并喂给 EKF 的用法

```rust
use m0_link::{M0Link, M0Channel, ImuConfig, StartAcq, Msg};

fn run<C: M0Channel>(link: &mut M0Link<C>) {
    link.configure(ImuConfig { imu_odr: 7, fs_accel: 2, fs_gyro: 3, imu_lpf: 1,
                               enc_mask: 0, telemetry_hz: 10, reserved0: 0, reserved1: 0 }).ok();
    link.start_acq(StartAcq { sources: 0b01, enc_mode: 0, imu_hz: 1666 }).ok();

    let mut fuser = sensor_merge::PoseFuser::new(sensor_merge::MergeParams::default());
    let mut prev: Option<m0_link::ImuSample> = None;
    loop {
        match link.next_imu() {
            Ok(Some(sample)) => {
                // update() 要的是距上次调用的 dt，不是绝对时间（原稿传了 t_m0_s，是错的）。
                let dt = prev.map_or(0.0, |p| sample.dt_since(&p));
                fuser.update(dt, sample.to_obs()); // Obs::Imu(...)，已还原为 rad/s + m/s²
                prev = Some(sample);
            }
            // 没有数据时让出 CPU，不要空转。
            Ok(None) => std::thread::sleep(std::time::Duration::from_micros(500)),
            Err(_) => break,
        }
    }
}
```

> `next_imu` 读掉并**丢弃**排在 IMU 帧前面的其他消息；真实后端应按需分发 `Frame` 到不同处理分支
> （`ENCODER_TICK` → 编码器、`TELEMETRY` → 监控、`ERROR` → 告警）。单测覆盖了全部消息的往返、CRC 校验值、
> 坏帧拒绝与定点缩放。

---

## 4. M0 侧固件（已实现：`firmware/m0/`）

完整说明、构建、测试与上板步骤见 `firmware/m0/README.md`；这里只列要点。

- **RTOS**：RT-Thread 5.2.2 内核（静态对象、无堆）+ rpmsg-lite 5.6.0（remote、静态 API、裸机环境、轮询）。
  RK3506 的 M0 没有公开 BSP，`firmware/m0/bsp/` 是自己写的最小 BSP（向量表、启动、SysTick、TIMER5、mailbox、GPIO 读）。
- **内存**：镜像固定 32 KiB，链接在 M0 地址 0；加载模块把它拷到 SRAM 0xfff84000（SRAM 上半 32 KiB），再用 SMC
  `SIP_MCU_CFG` 把 M0 的 0 地址映射过去。0xC0 处是 `image_info`（魔数 `CTM0`、ABI、版本、大小、CRC32），模块逐项校验。
- **任务**：SysTick 20 kHz 采编码器（每 20 次给 RT-Thread 一个 1 kHz tick）；采集线程 1 kHz（`rt_thread_delay_until`，
  µs 时间戳，迟到 >500 µs 计 `late_cycles`）；链路线程管 rpmsg、命令、发送队列；idle 钩子统计 CPU 负载并在
  mailbox 有消息时唤醒链路线程。
- **看门狗策略**：不碰硬件 WDT（一复位就是整颗 SoC，比 M0 停摆更糟）。SysTick 里有软件看门狗：采集线程 100 ms 没有
  心跳 → 状态页 `STALLED` + 一条 `ERROR 0x06`，恢复后自动清除。HardFault → 把 pc/lr/psr 写进状态页后停住（不自复位）。
  A7 侧判活：1 s 内没有 `TELEMETRY`（或 `PING` 无应答）就当 M0 不在，回退到 Linux 自己的传感器路径；
  `/sys/bus/platform/devices/fff84000.mcu/restart` 可尝试重启 M0（实验性）。
- **状态页**：DDR 0x07c10000，Linux 不经 rpmsg 也能看 M0 的状态、心跳、计数、故障地址和日志（sysfs `state`/`status`/`log`）。
- **CRC/帧格式**：`firmware/m0/app/proto.c`，主机单测 + 与 `m0-link` 的逐字节交叉测试（`build.sh --test`）。
- **禁止浮点、seq 独立、时间戳回绕**：同前；`t_m0_us` 约 71.6 分钟回绕，A7 用 wrapping 减法。

---

## 5. 启动流程

```
1. Linux 启动；catalyst-late 按 modalias 加载 catalyst-arc-m0.ko（DT mcu@fff84000）。
2. 模块：若 M0 已在跑（PMU 复位位已放开）只接管不重载；否则保持复位 → request_firmware("catalyst/arc-m0.bin")
   → 校验大小/魔数/ABI/地址/CRC32 → 清状态页并写入 timer_hz/hclk_hz → 拷贝到 SRAM 0xfff84000 并回读比对
   → 开时钟（HCLK_M0/STCLK_M0/PCLK_TIMER/TIMER0_CH5=24 MHz）→ SMC SIP_MCU_CFG 映射 0 地址 → 放开复位
   → 等状态页出现 "M0ST" 魔数（500 ms）。任何一步失败 M0 都留在复位里。
3. M0：状态 BOOT → WAIT_LINK，轮询 mailbox3 A2B 等 Linux 的 rpmsg 握手（cmd=3，data=0x524D5347）。
4. rockchip,rpmsg 驱动（早于或晚于 M0 都行：握手留在 mailbox 里）发握手；M0 初始化 rpmsg-lite、宣告 "rpmsg-raw"
   → 状态 LINKED，Linux 出现 /dev/rpmsgN。
5. A7 用户态：打开 /dev/rpmsgN → PING → CONFIG → START_ACQ → 收 ENCODER_TICK / TELEMETRY。
```

---

## 6. 风险与待办（上板前必须验证）

| # | 风险 | 现状 / 上板要验证什么 |
| --- | --- | --- |
| **A** | M0 跑垃圾 | **已解决**：`rockchip,amp` 节点已去掉，M0 只由 `catalyst-arc-m0.ko` 在镜像校验通过后放开复位；没有固件包就一直在复位里。 |
| **B** | M0 不应答时 rpmsg 驱动行为 | M0 只要在跑就会应答；固件缺失时验证 `dmesg | grep -E 'rpmsg|mailbox'` 只是报错不卡住。 |
| **C** | reserved-memory 指向 SRAM 的提示 | `mcu@fff80000` 保留区不变；确认提示无害。 |
| **D** | 加载路径 | **已改为 SMC**：`SIP_MCU_CFG`（0x82000028）由 OP-TEE/TF 提供，需上板确认 rk3506 的 TEE 支持；不支持时模块报错并让 M0 留在复位。不再需要 `/dev/mem`。 |
| **E** | IMU whoami 读 0x00 | 与 M0 无关（IMU 在 Linux 上）。 |
| **F** | 只能上板验证的事 | M0 能否访问 DDR 0x07c00000/0x07c10000（物理地址直通）；TIMER5 的方向与频率；核心时钟（运行时测量）；M0 侧写 mailbox B2A 能否触发 Linux 中断（触发模式）；rpmsg 握手与 `/dev/rpmsgN`；M0 读 GPIO0 `EXT_PORT`；编码器最高速率；`restart`。步骤见 `firmware/m0/README.md`。 |

**`m0-link` 的已知问题（A7 侧，未改）**：其单测里 `imu_hz: 1000` 对 u8 字段编译不过（库本身能编）；`Msg::Ack`
把 0x04 和 0x85 都解成同一个变体、编码时总是 0x04（`ACK_M0` 无法往返）；还没有 `/dev/rpmsg` 后端；`next_imu` 丢弃非 IMU 帧。

**待办（A7 侧）**：`/dev/rpmsgN` 后端（一帧一 read/write，参考 `firmware/m0/tools/m0ctl.c`）；每秒 `PING` 保活；时钟同步滤波；
完整分发循环；编码器数据接入融合。

---

## 7. 文件清单

- `docs/m0-realtime-design.md`（本文件）
- `firmware/m0/`：M0 固件、加载模块 `linux/catalyst-arc-m0.c`、测试工具 `tools/m0ctl.c`、主机测试 `tests/`
- `os/package/catalyst-arc-m0/`：Buildroot 包（固件 → `/lib/firmware/catalyst/arc-m0.bin`，模块，`m0ctl`）
- `userland/crates/m0-link/Cargo.toml`、`src/lib.rs`（新建 crate：消息类型 + 序列化 + `M0Channel` + 单测）
- `userland/Cargo.toml`（仅加 `m0-link` 进 members 与 `[workspace.dependencies]`，未改任何已有 crate）
- 未改动：`os/`（DTS/fragment）、已有 crate、`Cargo.lock`。

> 注：本地无 Rust 工具链，`m0-link` 未 `cargo build`；代码按 2021 edition 手写核对，逻辑与单测预期自洽。
> 下次有人跑 `cargo` 会更新 `Cargo.lock`（report 2.1 #20 已说明锁文件待刷新），随后可恢复 `--locked` 构建。
