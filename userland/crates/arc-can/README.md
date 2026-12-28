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
  socketcan.rs  socketcan 收发封装（canfd_frame，FD 帧、内核错误帧）；recv 阻塞（受 set_recv_timeout
                限时），try_recv 用 MSG_DONTWAIT 不阻塞地取一帧（arc-run 板级后端每步轮询用它）
  busmode.rs    总线模式（经典 / FD、速率）：ip 参数、解析 `ip -details -statistics`、状态文件
  probe.rs      auto 模式：只听不发地找出机器人总线速率的状态机（纯逻辑，单元测试）
  bin/catalyst-can-probe.rs  板上的 CAN 服务（catalyst-can）运行的程序
examples/
  sniff.rs      监听 can0：逐帧打印或每秒刷新的设备表，可写 candump 日志
```

## CAN FD 与总线模式（auto）

Systemcore 的 CAN 口都支持 CAN FD：队伍可以把总线设成 1 Mbit/s 仲裁 + 5 或 8 Mbit/s
数据段的 FD，或 1 Mbit/s 经典 CAN。Arc 默认 **auto**，开机自己找：

1. `catalyst-can-probe` 依次把 can0 设成 1M/8M FD、1M/5M FD、1M/2M FD、1M 经典，每种
   **listen-only**（不 ACK、不发错误帧、不发送）听 1 s，数合法帧（经典 / FD / 带 BRS 的 FD）
   和错误（驱动计数 + 内核错误帧 + 接收错误计数器）。
2. 某个 FD 候选收到 ≥ 3 帧带 BRS 的 FD 帧、错误 ≤ 2 %：数据段速率得到证明（速率错了 CRC
   过不去），设成这个模式（不再 listen-only）。
3. 只有经典帧时只能证明 1 Mbit/s 仲裁速率（FD 控制器在任何数据速率下都能读经典帧）：
   继续 listen-only 地听（停在第一个能读的 FD 候选上 5 s），再试一轮。连续 3 轮经典候选
   零错误、且一帧 FD 都没见过，才设成经典 CAN。
4. 找到后每秒看一次计数；连续 3 秒错误超限（或 error-passive / bus-off）就回到 1。
   总线安静（机器人关着）不算错，也不改变什么；探测阶段总线安静就一直循环等。

在模式没确认之前 Arc 从不发送：错误模式下的节点会对每一帧发错误标志、毁掉别人的帧。
固定设置跳过这一切：`catalyst-can-set 1000000 5000000`（FD）、`catalyst-can-set 1000000`
（经典）、`catalyst-can-set auto`、`catalyst-can-set off`；存在 `/data/catalyst/can`。
选了什么：`catalyst-status can-mode`（如 `1000000/5000000 FD (auto, found)`），程序里
`BusState::current()`（读 `/run/catalyst/can`）；`examples/sniff` 默认用它算负载。

**位时序**（RK3506 CAN 时钟 300 MHz，预分频只能是偶数，tq = n × 6.67 ns；`ip` 参数
`sample-point 0.800 sjw 128 dsample-point 0.750 dsjw 16`，内核把 SJW 夹到相位段）：

| 段 | 速率 | brp | tq/bit | 采样点 | SJW | 误差 |
|----|------|-----|--------|--------|-----|------|
| 仲裁 | 1 Mbit/s | 2 | 150 | 80.0 % | 30 | 0 |
| 数据 | 2 Mbit/s | 10 | 15 | 73.3 % | 4 | 0 |
| 数据 | 5 Mbit/s | 2 | 30 | 73.3 % | 8 | 0 |
| 数据 | 8 Mbit/s | 2 | 19 | 73.6 % | 5 | −1.3 %（7.89 Mbit/s） |

8 Mbit/s 用这个时钟做不出整数（150 MHz / 8 MHz = 18.75 tq），GPLL / V0PLL / V1PLL 的
其它分频也做不到同时保住 5 Mbit/s。理论上最宽的 SJW（5 tq）能吸收（两次同步边沿之间
最多 10 bit × 1.3 % ≈ 2.5 tq），但吃掉一半余量，所以 8 Mbit/s 只在探测真的读到无错的 BRS
帧之后才会被选中；要长期跑 8 Mbit/s 请上板验证。收发器 TCAN3413：EMC 认证到 5 Mbit/s，
"简单网络"可到 8 Mbit/s；环路延迟最大 180 ns（1.8 V I/O 时 210 ns），比 5 Mbit/s 的
一个 bit（200 ns）还长，所以 2.2 Mbit/s 以上必须有发送延迟补偿（TDC）——`rk3576_can`
驱动自己开，偏移取数据段采样点，不提供 `tdcv` / `tdco` 给 `ip` 设，所以不设。

总线错误计数靠内核补丁 `os/board/catalyst-arc/linux/patches/0002-can-rk3576-count-bus-errors.patch`
（原驱动对总线错误中断不计数，内核错误帧也不带类别位，socket 收不到）。

### FD 帧

`CanFrame::new_fd(id, data, brs)` 构造 FD 帧（≤ 64 字节，≤ 8 字节也是 FD）；`CanSocket`
默认打开 `CAN_RAW_FD_FRAMES`，经典帧走 16 字节报文、FD 帧走 72 字节 `struct canfd_frame`，
收到的 FD 帧带 `CANFD_FDF`（转发时仍按 FD 发）。`fd_frames()` 说内核是否接受 FD 帧；
`receive_errors(true)` + `recv_rx` 也收内核错误帧。FD 载荷长度上线时取到下一个合法 DLC
长度（`canfd_wire_len`：13 → 16），负载按这个长度算。接口在经典模式时发 FD 帧会被内核拒绝
（`InvalidInput`）：经典总线上用 `frame_compact()`。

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
  总线帧数、FD 帧数、BRS 帧数、负载（帧占线时间 / 窗口），并换算成 nominal 速率下的 bit/s。
  经典帧按 67 + 8·n bit；FD 帧仲裁段（36 bit）与 ACK/EOF/IFS（12 bit）按 nominal 速率，
  带 BRS 的数据段（ESI、DLC、数据、填充计数、CRC 17/21 及其固定填充位、CRC 界定符）按 `data_bps`，
  数据长度取上线时的 DLC 长度。默认 1 Mbit/s、不计填充位（同 `canbusload`），
  `worst_case_stuffing` 可加上最坏情况填充位。`data_bps` 默认等于 nominal，对更快的 FD 数据段
  会高估负载，请设成总线实际速率：`BusTiming::of_mode(&mode)`，或 `BusState::current()` 读板上选定的模式。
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
`ip link set can0 type can bitrate 1000000 dbitrate 5000000 fd on listen-only on`
（auto 探测阶段就是这样）。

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
cansend can0 0A080400##10000C441000000000000B442   # ## = FD，1 = BRS

# 监听示例（解析并打印每帧）
cargo run --example sniff -- can0
```

> 上例载荷 `0000C441` = 24.5f、`00000000` = 0.0f、`0000B442` = 90.0f（小端），
> 即 pitch=24.5°、roll=0°、yaw=90°。CAN FD 12 字节帧需 `can0` 在 FD 模式（auto 找到 FD 总线，
> 或 `catalyst-can-set 1000000 5000000`）；用 `cansend can0 0A080400##1<data>` 发带 BRS 的 FD 帧。

## 构建

```sh
# 板子 / aarch64 Linux 上
cargo build -p arc-can
cargo test  -p arc-can   # ID / 帧 / 心跳 / sniffer / candump / 总线模式 / 探测状态机单元测试（纯计算，不需要 CAN 硬件）
```

## 协议来源与说明

- FRC CAN 编址：<https://docs.wpilib.org/en/stable/docs/software/can-devices/can-addressing.html>
- WPILib HAL CAN API 常量：`HAL_CANDeviceType` / `HAL_CANManufacturer`

传感器帧（IMU/里程计/DI）并非 FIRST 标准帧，本 crate 在厂商码 8（Team Use）下自定义，
API Class 分配见上表；如需接入官方工具链请按 FIRST 规范重新分配厂商码/设备类型。
