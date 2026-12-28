# arc-can

Catalyst Arc (RK3506G2) 上的 FRC CAN 传感器节点 + 被动总线监听（sniffer）。

板子在机器人总线上只做两件事：广播自己的 IMU 姿态 / 里程计 / 开关量输入（Team Use 帧），
以及**只听不发**地监听总线（`sniff`）：解码每一帧、按设备统计、估算负载，标出掉线设备、
疑似重复 ID 和 roboRIO 心跳缺失。

**不做电机指令网关。** FRC 规则要求电机控制器由 roboRIO 指挥；Arc 只监听，或只和自己的
Team Use 设备通信。早先的 `MotorGateway`（电机指令透传）已删除。

底层用 Linux **socketcan**（`PF_CAN` + `CAN_RAW`）以 libc 原始 FFI 实现，**零外部依赖**。
支持 **CAN 2.0B**（29-bit 扩展帧）与 **CAN FD**。

## 目录结构

```
src/
  id.rs         FRC 29-bit 仲裁 ID 位域编解码，设备类型 / 厂商名表
  frame.rs      传感器帧（IMU / 里程计 / DI1-8）编解码与构造
  heartbeat.rs  roboRIO / Systemcore Universal Heartbeat 解码
  sniff.rs      被动总线监听：解码、过滤、统计、负载、告警
  candump.rs    candump 日志格式读写（可回放进 sniffer）
  socketcan.rs  socketcan 收发封装（canfd_frame）；recv 阻塞（受 set_recv_timeout 限时），
                try_recv 用 MSG_DONTWAIT 不阻塞地取一帧（arc-run 板级后端每步轮询用它）
examples/
  sniff.rs      监听 can0：逐帧打印或每秒刷新的设备表，可写 candump 日志
```

## FRC CAN 帧 ID 编码（29-bit）

FIRST 规范把 29 位扩展帧 ID 划分为 5 个字段：

| 位段    | 28..24       | 23..16       | 15..10   | 9..6      | 5..0       |
|---------|--------------|--------------|----------|-----------|------------|
| 字段    | Device Type  | Manufacturer | API Class| API Index | Device ID  |
| 位宽    | 5            | 8            | 6        | 4         | 6          |

编码：`(device_type << 24) | (manufacturer << 16) | (api_class << 10) | (api_index << 6) | device_id`

验证（roboRIO Universal Heartbeat `0x01011840`）：设备类型 1（Robot Controller）、
厂商码 1（NI）、API Class 6、API Index 1、设备号 0。见 `id.rs` 单元测试。

常用常量（`arc_can::device_type` / `arc_can::manufacturer`）：

| 设备类型 | 值 | 厂商码 | 值 |
|----------|----|--------|----|
| Robot Controller | 1 | NI | 1 |
| Motor Controller | 2 | CTRE | 4 |
| Gyro Sensor | 4 | REV | 5 |
| Miscellaneous | 10 | **Team Use** | **8** |

## 传感器帧（Team Use 自制协议）

本板广播用 **厂商码 8（Team Use）+ 设备类型 10（Miscellaneous）**，API Class 自行分配：

| API Class | 含义 | 载荷 |
|-----------|------|------|
| 0 | 状态/心跳 | 保留 |
| 1 | IMU 姿态 | pitch/roll/yaw |
| 2 | 里程计 | x/y/朝向 |
| 3 | 数字输入 | DI1–DI8 位掩码 |

每个传感器提供两种编码（API Index 区分）：

| 帧 | Index | 编码 | 字节 | 说明 |
|----|-------|------|------|------|
| IMU `frame()` | 0 | f32 × 3（小端）| 12 | 全精度，需 **CAN FD** |
| IMU `frame_compact()` | 1 | i16 × 3，0.01°/LSB | 6 | 经典 CAN，±327.67° |
| 里程计 `frame()` | 0 | f32 × 3 | 12 | 全精度，需 **CAN FD** |
| 里程计 `frame_compact()` | 1 | i16×2 厘米 + i16 0.01° | 6 | 经典 CAN |
| DI `frame()` | 0 | u8 位掩码 | 1 | bit0=DI1 … bit7=DI8 |

## 总线监听（sniffer）

`Sniffer` 从任意 `FrameSource` 读帧（socketcan、candump 日志、测试里的帧列表），**从不发送**。

* **解码**：每帧拆成设备类型 / 厂商（附 FRC 表里的名字）、API Class.Index、设备号，
  以及 FD / BRS / ESI 标志、时间戳；心跳帧另解出 enabled / auto / test / 联盟 / 比赛号 / 剩余时间。
* **过滤**：`Filter::any().manufacturer(..).device_type(..).device_number(..).api_class(..).api_index(..).id_mask(id, mask)`，
  各项都要匹配。过滤只影响设备统计与输出；总线合计、负载、心跳按全部帧计算。
* **统计**：每设备帧数、窗口内帧率（默认 1 s）、首次 / 最后出现、最后载荷、每个 API 的计数；
  总线帧数、FD 帧数、负载（帧占线时间 / 窗口），并换算成 nominal 速率下的 bit/s。
  经典帧按 67 + 8·n bit；FD 帧仲裁段按 nominal 速率、带 BRS 的数据段按 `data_bps`。
  默认 1 Mbit/s、不计填充位（同 `canbusload`），`worst_case_stuffing` 可加上最坏情况填充位。
  `data_bps` 默认等于 nominal，对更快的 FD 数据段会高估负载，请设成总线实际速率。
* **告警**（`Alert`，开始时报一次，恢复时再报一次）：
  * `Silent` / `Returned`：设备出现过后超过 `silent_after_us`（默认 1 s）没有帧 / 又回来了。
    没有新帧时要定期调用 `check(now)` 才能发现。
  * `DuplicateId`：同一个 29-bit ID 来得比一个设备可能发的还快。已知周期的 ID（默认只有心跳，20 ms，
    可往 `DuplicateRule::known_periods` 加自己设备的状态帧周期）间隔小于半个周期算一次「过近」；
    其他 ID 间隔小于 `min_interval_us`（默认 400 µs）才算。一个窗口内 `hits`（默认 3）次过近即告警。
    这是启发式：对已知周期的 ID 很可靠；对其他 ID 只在两台设备恰好几乎同时发送时才能抓到，
    且一台设备连发同一 ID（配置应答等）也可能误报，所以 Firmware Update 与 Broadcast 不参与。
  * `HeartbeatFound` / `HeartbeatLost` / `RobotChanged`：roboRIO 心跳出现、超过 100 ms
    （5 个周期）没有、或使能 / 模式 / 联盟变化。从没见过心跳时，在总线有帧满 100 ms 后报一次
    `HeartbeatLost { last_seen_us: None }`。
* **输出**：`Decoded` 的 `Display` 是一行人读文本；`decoded.candump("can0")` /
  `candump::format` 写 candump 日志行（`(1700000000.123456) can0 0A040001#DEADBEEF`，FD 帧为
  `##<flags>`）；`candump::parse` / `CandumpReader` 把日志读回来、原样回放进 sniffer。
  `sniffer.table(now)` 是每设备一行的表加总线与心跳状态。

```rust
use arc_can::{CanSocket, Filter, Sniffer, SnifferConfig, manufacturer};
use arc_can::candump::CandumpReader;

// 现场：can0 上只看 REV 设备
let mut can = CanSocket::open("can0")?;
let mut sniffer = Sniffer::new(SnifferConfig::default())
    .with_filter(Filter::any().manufacturer(manufacturer::REV));
sniffer.run(&mut can, |seen| {
    println!("{}", seen.frame);
    for alert in &seen.alerts { eprintln!("! {alert}"); }
})?;

// 离线：回放 candump 日志
let log = std::io::BufReader::new(std::fs::File::open("match.log")?);
let mut replay = Sniffer::new(SnifferConfig::default());
replay.run(&mut CandumpReader::new(log), |_| {})?;
print!("{}", replay.table(replay.now_us()));
```

示例程序：

```sh
cargo run --example sniff -- can0                        # 逐帧
cargo run --example sniff -- can0 --table                # 每秒刷新的设备表
cargo run --example sniff -- can0 --mfr rev --log m.log  # 只看 REV，所有帧写成 candump 日志
cargo run --example sniff -- --replay m.log --table      # 离线回放
cargo run --example sniff -- --help                      # 全部选项
```

只读也会 ACK：CAN 控制器在正常模式下会应答总线上的帧。连这也不想要时，把接口设成只听：
`ip link set can0 type can bitrate 1000000 listen-only on`。

## 用法（传感器帧）

```rust
use arc_can::{CanSocket, ImuAttitude, Odometry, DioInputs};

let can = CanSocket::open("can0")?;
let imu = ImuAttitude { pitch_deg: 12.5, roll_deg: -3.2, yaw_deg: 90.0 };
can.send(&imu.frame(0))?;              // CAN FD
can.send(&imu.frame_compact(0))?;      // 经典 CAN
can.send(&Odometry { x_m: 1.0, y_m: 2.0, theta_deg: 45.0 }.frame(0))?;
can.send(&DioInputs { bits: 0b0000_0101 }.frame(0))?;
```

## cansend 测试示例

板子上先用 `candump` 抓帧，再用 `cansend` 喂帧验证 ID 解析（29-bit 扩展帧用 `#` 分隔）。

```sh
# 抓帧
candump can0

# 发送 Team Use 传感器姿态帧（设备类型 10 / 厂商码 8 / class 1 / index 0 / dev 0，f32 载荷 12 字节）
# ID = (10<<24)|(8<<16)|(1<<10)|(0<<6)|0 = 0x0A08_0400
cansend can0 0A080400#0000C441000000000000B442

# 监听示例（解析并打印每帧）
cargo run --example sniff -- can0
```

> 上例载荷 `0000C441` = 24.5f、`00000000` = 0.0f、`0000B442` = 90.0f（小端），
> 即 pitch=24.5°、roll=0°、yaw=90°。CAN FD 12 字节帧需 `can0` 已配置 FD 位时序。

## 构建

```sh
# 板子 / aarch64 Linux 上
cargo build -p arc-can
cargo test  -p arc-can   # ID / 帧 / 心跳 / sniffer / candump 单元测试（纯计算，不需要 CAN 硬件）
```

## 协议来源与说明

- FRC CAN 编址：<https://docs.wpilib.org/en/stable/docs/software/can-devices/can-addressing.html>
- WPILib HAL CAN API 常量：`HAL_CANDeviceType` / `HAL_CANManufacturer`

传感器帧（IMU/里程计/DI）并非 FIRST 标准帧，本 crate 在厂商码 8（Team Use）下自定义，
API Class 分配见上表；如需接入官方工具链请按 FIRST 规范重新分配厂商码/设备类型。
