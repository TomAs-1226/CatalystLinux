# Catalyst Arc — Cortex-M0 实时核设计（异构并行实时采集）

> 目标读者：云电脑上写 M0 固件的 Claude，以及写 A7 侧融合/遥测代码的人。
> 本文件 + `userland/crates/m0-link` 是**接口契约**：两边的字节序、定点格式、消息类型都已定死，照着实现即可互通。
> 权威背景：`os/board/catalyst-arc/m0-firmware.md`（入口地址、链接脚本、rpmsg-lite porting、加载路径）、
> `docs/arc-1.7.0-report.md` 第 4/5 节（已知问题 A/B/C/D）。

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
| 高频采集 | **1 kHz IMU 原始采样**（LSM6DS3TR-C SPI）、**编码器正交计数**、低延迟 CAN 帧收发 | 不直接采样 |
| 定点/整数 | 全部在 M0 上：定点换算、计数器、时间戳、CRC | — |
| 重计算 | 不做 | **EKF 融合**（`sensor-merge`）、**NEON DSP**、**NT 发布**、AprilTag 视觉 |
| 浮点 | 无 FPU，**禁止浮点**，只用整数/定点 | 有 NEON/VFP，随便用 `f32`/`f64` |
| 通信 | 只发原始/定点数据，经 rpmsg | 收数据、做时钟同步、下发配置 |

**为什么要异构并行**：M0 是硬实时（中断到中断抖动为单个时钟周期量级），1 kHz 采样节拍由 M0 的硬件 timer 保证，
不受 Linux 调度影响；A7 拿到的是已经对齐、带时间戳的定点样本，直接喂 EKF。两边通过 rpmsg 解耦，
A7 卡顿只会导致 M0 侧的发送缓冲增长/丢弃（有丢包计数），不会让采样节拍本身乱掉。

**通信选型**：RK3506 没有 remoteproc，走 Rockchip 自家 AMP 框架——`rockchip,amp` 开 M0 时钟 + INTMUX，
`rockchip,rpmsg`（compatible 是 `rockchip,rpmsg`，**不是** `rk3506-rpmsg`）+ mailbox 通信。
M0→Linux 用 mailbox0 的 B2A 通道，Linux→M0 用 mailbox3 的 A2B 通道，link-id `0x03`。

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
- A7 周期（约每 1 s）发 `TIME_SYNC{t_a7_ns}`，记发送时刻本地 `t1`；M0 在 mailbox 中断里**立即**回
  `TIME_SYNC_RESP{t_m0_us}`，A7 记接收时刻本地 `t4`。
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

## 4. M0 侧固件骨架（伪代码 / C 结构）

> ⚠️ **这一节不实现**：M0 固件需要 Rockchip RTOS SDK（RK3506 的 RT-Thread/HAL、rpmsg-lite、启动代码和链接脚本），
> 本机和 pool 都没有，**交给云电脑的 Claude 用 Rockchip RTOS SDK 编**。这里只给结构与协议要点，保证两边对齐。

### 4.1 入口与链接（沿用 `m0-firmware.md`）

```ld
MEMORY { SRAM (rwx) : ORIGIN = 0xfff80000, LENGTH = 48K }
SECTIONS {
    .text : { *(.vectors) *(.text*) } > SRAM
    .data : { *(.data*) } > SRAM
    .bss  : { *(.bss*) } > SRAM
}
```

- 向量表最前：`SP = 0xfff8c000`（SRAM 顶），`reset_handler`。
- `arm-none-eabi-gcc -mcpu=cortex-m0 -mthumb`，`objcopy -O binary` 得到 `fw.bin`。

### 4.2 初始化与主循环（伪代码）

```c
/* 1. 时钟：PCLK/HCLK/STCLK_M0、INTMUX、SPI1 的 PCLK（由 SDK 的 HAL 初始化）。
   2. 定时器：M0 本地 32 位 µs 计数器（供时间戳），1 kHz 采样节拍由它触发。
   3. rpmsg-lite：link-id=0x03，vring @0x07c00000，TX=mailbox3，RX=mailbox0。 */
void m0_main(void) {
    clock_init();
    timer_init();                 /* t_m0_us 递增，32 位 */
    imu_init();                   /* SPI1，LSM6DS3TR-C */
    encoder_init();
    rpmsg_init(LINK_ID=0x03);

    for (;;) {
        /* 处理下行命令（rpmsg RX，阻塞/回调） */
        frame_t *f = rpmsg_recv_timeout(1);
        if (f) handle_cmd(f);     /* CONFIG/START_ACQ/STOP/TIME_SYNC/PING */

        /* 1 kHz 采集节拍：由硬件 timer 中断置位，不等 Linux */
        if (sample_due()) {
            imu_sample_t s;
            imu_read_raw(&s);                 /* 整数，无浮点 */
            s.t_m0_us = timer_us();
            s.seq = ++imu_seq;
            /* 定点换算：raw * scale_num / scale_den，全部整数 */
            s.accel_x = (s.raw_ax * accel_num) / accel_den;   /* → m/s² ×1000 */
            s.gyro_z  = (s.raw_gz * gyro_num)  / gyro_den;    /* → rad/s ×1e5 */
            if (rpmsg_tx_ready())
                rpmsg_send_imu(&s);            /* 按 2.4.1 布局 + CRC 封装 */
            else
                dropped++;
        }

        /* 编码器：GPIO/定时器正交计数，边沿中断累积 delta，事件式上报 */
        if (encoder_ready()) rpmsg_send_encoder(&enc);

        /* 周期遥测 + 心跳（默认 10 Hz） */
        if (telemetry_due()) rpmsg_send_telemetry(&tel);
    }
}
```

### 4.3 CRC-16/CCITT-FALSE 参考实现（C，供 M0 侧照抄）

```c
uint16_t crc16_ccitt(const uint8_t *p, uint32_t n) {
    uint16_t crc = 0xFFFF;
    while (n--) {
        crc ^= (uint16_t)(*p++) << 8;
        for (int i = 0; i < 8; i++)
            crc = (crc & 0x8000) ? (uint16_t)((crc << 1) ^ 0x1021) : (uint16_t)(crc << 1);
    }
    return crc;
}
```

### 4.4 上报告诫

- **禁止浮点**：所有换算用整数乘除（提前算好 `scale_num/scale_den`），编译器若生成软浮点会明显拖慢并占栈。
- **seq 独立**：IMU 采样序号与 rpmsg 帧的 `seq` 是两回事——前者是采样流序号（判丢包），后者是链路帧序号。
- **ACK_M0**：对 `CONFIG`/`START_ACQ`/`STOP` 必须回 `ACK_M0`（带 `seq_echo`），供 A7 超时重发。
- **时间戳回绕**：`t_m0_us` 约 71.6 分钟回绕一次，`flags.bit3` 置位提醒 A7；A7 侧做 `wrapping` 减法处理。

---

## 5. 启动流程（AMP 启动顺序）

```
1. U-Boot（或 Linux 早期加载器）把 fw.bin 写进 0xfff80000（M0 代码 SRAM，48 KiB），
   并释放 M0 复位（或交给 rockchip-amp 在 probe 时使能时钟后再跑）。
2. A7 起 Linux：rockchip,amp 驱动 probe，打开 HCLK_M0 / STCLK_M0 / PCLK_INTMUX。
3. mailbox0/mailbox3 使能；rockchip,rpmsg 驱动注册 virtio rpmsg 总线。
4. rpmsg 首条握手由 Linux 侧发起（link-id=0x03 写进 mailbox cmd 字段），M0 回同一 magic，
   链路建立，/dev/rpmsg_ctrl0 + /dev/rpmsg* 出现。
5. A7 用户态 M0Link：CONFIG → START_ACQ → 收 IMU_SAMPLE。
```

- M0 固件**加载**两选一（详见 `m0-firmware.md` 第 2 节）：A 用 `/dev/mem` 写 SRAM + 复位释放（受
  `STRICT_DEVMEM` 限制，见风险 D）；B 由 U-Boot `load` 到 0xfff80000 后释放。
- `rockchip,amp` **不加载固件**，只开时钟 + INTMUX。

---

## 6. 风险与待办（上板前必须验证）

沿用 `docs/arc-1.7.0-report.md` 2.2 节已知问题：

| # | 风险 | 上板前要验证什么 | 责任人 |
| --- | --- | --- | --- |
| **A** | `rockchip_amp` probe 就开 M0 时钟；卡上无固件时 SRAM 是垃圾，可能跑乱码、乱写总线 | **没有固件前**把 `rockchip_amp`（连同 `rpmsg`）设 `disabled`；固件就位后再开。这是硬件风险判断，属 Thomas 决定 | 上板人 / Thomas |
| **B** | `rpmsg@7c00000` 与官方 `rk3506-amp.dtsi` 一致（mailbox3、link-id 0x03），但 M0 不应答时 rpmsg 驱动行为未验证 | 上板 `dmesg | grep -E 'rockchip-amp|rpmsg|mailbox'`，看超时是报错还是卡住 | 上板人 |
| **C** | `mcu@fff80000` 在 reserved-memory 里指向片上 SRAM（非 DDR），内核可能打 “reserved memory outside of memory” 提示 | 确认只是无害提示，与官方一致即可 | 上板人 |
| **D** | `/dev/mem` 写 SRAM 方案受 `STRICT_DEVMEM` 限制；复位寄存器地址文档未给 | 验证 OP-TEE 是否带 `sip_smc_amp_config` SMC；不行就走 U-Boot 方案 B | 云电脑 Claude / 上板人 |
| **E** | 板上 IMU whoami 若读 0x00，根因不在 SPI compatible（见 report 2.1 #2） | SPI1 RMIO 复用、`cs-gpios`、`spi-cpol/cpha`、74LVC245 方向、3.3 V；用示波器/`spidev_test` | 上板人 |
| — | 本协议的**未验证项**：CRC 两端一致性、rpmsg 单帧 512 字节上限、1 kHz 采样是否被 rpmsg 吞吐卡住 | M0 固件回环一条 `IMU_SAMPLE`，A7 用 `m0-link` 单测 + 板载回环验证 | 云电脑 Claude + 上板人 |

**待办清单（交云电脑 Claude 的固件侧）**：
1. 用 Rockchip RTOS SDK 建 M0 工程，链接脚本 `0xfff80000`/48K，`-mcpu=cortex-m0 -mthumb`。
2. porting rpmsg-lite：link-id 0x03、vring 0x07c00000、TX mailbox3 / RX mailbox0。
3. 实现 §2 协议（帧封装、CRC、定点换算、ACK_M0、TIME_SYNC_RESP）。
4. LSM6DS3TR-C SPI 驱动（1 kHz ODR）、编码器正交计数、µs 时间戳定时器。
5. 回环自测：点灯 + 回发一条 IMU_SAMPLE，Linux 侧 `m0-link` 收到即通。

**待办清单（A7 侧，本仓库后续）**：
1. 实现 `M0Channel` 的真实后端（`/dev/rpmsg*`，或退步的裸 mailbox 路径 `mailbox-test`）。
2. 时钟同步滤波（offset 估计）。
3. `next_imu` 换成完整的分发循环（IMU/编码器/遥测/错误分流）。

---

## 7. 文件清单

- `docs/m0-realtime-design.md`（本文件）
- `userland/crates/m0-link/Cargo.toml`、`src/lib.rs`（新建 crate：消息类型 + 序列化 + `M0Channel` + 单测）
- `userland/Cargo.toml`（仅加 `m0-link` 进 members 与 `[workspace.dependencies]`，未改任何已有 crate）
- 未改动：`os/`（DTS/fragment）、已有 crate、`Cargo.lock`。

> 注：本地无 Rust 工具链，`m0-link` 未 `cargo build`；代码按 2021 edition 手写核对，逻辑与单测预期自洽。
> 下次有人跑 `cargo` 会更新 `Cargo.lock`（report 2.1 #20 已说明锁文件待刷新），随后可恢复 `--locked` 构建。
