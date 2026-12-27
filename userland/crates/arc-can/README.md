# arc-can

Catalyst Arc (RK3506G2) 上的 FRC CAN 传感器节点 + 电机指令网关。

板子作为机器人总线上的低延迟 CAN 节点：广播 IMU 姿态 / 里程计 / 开关量输入，
同时把主控的电机指令帧原样透传到另一条总线（`MotorGateway::relay`）。

底层用 Linux **socketcan**（`PF_CAN` + `CAN_RAW`）以 libc 原始 FFI 实现，**零外部依赖**。
支持 **CAN 2.0B**（29-bit 扩展帧）与 **CAN FD**。

## 目录结构

```
src/
  id.rs        FRC 29-bit 仲裁 ID 位域编解码
  frame.rs     传感器帧（IMU / 里程计 / DI1-8）编解码与构造
  motor.rs     电机控制帧 + 网关透传
  socketcan.rs socketcan 收发封装（canfd_frame）
examples/
  monitor.rs   监听 can0 并打印每帧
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

## 电机指令帧

按 FRC CAN 规范里通用的（Jaguar 时代）电机控制器 API 表编码。**REV SPARK MAX/Flex 与
CTRE Talon FX 不实现这张表**（各用私有协议，并要 roboRIO 心跳），所以这些构造函数驱动不了它们；
只适合照这张表实现的设备（如 Team Use 自制控制器）。f32 载荷是本 crate 的约定。未上真机验证。

| API Class | 模式 |
|-----------|------|
| 1 | Speed Control（归一化 -1..1）|
| 2 | Voltage Compensation |
| 3 | Position Control |
| 4 | Current Control |

| API Index | 指令 |
|-----------|------|
| 0 / 1 | Enable / Disable（空载荷）|
| 2 | Set Setpoint（4 字节 f32）|
| 6 | Set Reference |
| 11 | Set Setpoint No Ack |

目标帧：设备类型 2（Motor Controller）+ 厂商码（REV=5 / CTRE=4 / Team Use=8）+ 设备号。
「Set Setpoint」载荷为 4 字节 IEEE-754 f32 小端。

## 用法

```rust
use arc_can::{CanSocket, ImuAttitude, Odometry, DioInputs, MotorGateway, MotorCommand, manufacturer};

// 广播传感器帧
let can = CanSocket::open("can0")?;
let imu = ImuAttitude { pitch_deg: 12.5, roll_deg: -3.2, yaw_deg: 90.0 };
can.send(&imu.frame(0))?;              // CAN FD
can.send(&imu.frame_compact(0))?;      // 经典 CAN
can.send(&Odometry { x_m: 1.0, y_m: 2.0, theta_deg: 45.0 }.frame(0))?;
can.send(&DioInputs { bits: 0b0000_0101 }.frame(0))?;

// 电机指令网关：can0 收主控指令，can1 透传给电机控制器
let gw = MotorGateway::open("can0", "can1")?;
gw.relay()?;                                  // 读一帧并透传
// 下面三行发的是通用表的帧，只对按该表实现的控制器有效（SPARK MAX / Talon FX 不认）。
gw.set_speed(manufacturer::TEAM_USE, 3, 0.5)?;
gw.command(manufacturer::TEAM_USE, 3, &MotorCommand::position(12.0))?;
gw.enable(manufacturer::TEAM_USE, 3)?;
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
cargo run --example monitor -- can0
```

> 上例载荷 `0000C441` = 24.5f、`00000000` = 0.0f、`0000B442` = 90.0f（小端），
> 即 pitch=24.5°、roll=0°、yaw=90°。CAN FD 12 字节帧需 `can0` 已配置 FD 位时序。

## 构建

```sh
# 板子 / aarch64 Linux 上
cargo build -p arc-can
cargo test  -p arc-can   # ID 编解码与帧编解码单元测试（纯位运算，跨平台）
```

## 协议来源与说明

- FRC CAN 编址：<https://docs.wpilib.org/en/stable/docs/software/can-devices/can-addressing.html>
- WPILib HAL CAN API 常量：`HAL_CANDeviceType` / `HAL_CANManufacturer`
- REV SPARK MAX CAN 接口（API Class/Index 表）：<https://docs.revrobotics.com/brushless>

传感器帧（IMU/里程计/DI）并非 FIRST 标准帧，本 crate 在厂商码 8（Team Use）下自定义，
API Class 分配见上表；如需接入官方工具链请按 FIRST 规范重新分配厂商码/设备类型。
