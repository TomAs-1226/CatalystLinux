//! # arc-can
//!
//! Catalyst Arc (RK3506G2) 上的 FRC CAN 传感器节点 + 被动总线监听（sniffer）。
//!
//! 该 crate 面向 FIRST Robotics Competition 的 CAN 总线（CAN 2.0B 29-bit 扩展帧，
//! 以及 CAN FD）。板子在机器人总线上只做两件事：
//!
//! * **广播自己的传感器帧** —— IMU 姿态（pitch/roll/yaw）、里程计位置、开关量输入
//!   DI1–DI8。这些走「Team Use」自制协议（厂商码 8，设备类型 Miscellaneous 10）。
//! * **监听总线**（[`sniff`]）—— 解码每一帧的 FRC 字段、按设备统计、估算总线负载，
//!   标出掉线设备、疑似重复 ID、roboRIO 心跳缺失。监听从不发送。
//!
//! 不做电机指令网关：FRC 规则要求电机控制器由 roboRIO 指挥，Arc 只听，或只和
//! 自己的 Team Use 设备通信。
//!
//! 底层用 Linux socketcan（`PF_CAN` + `CAN_RAW`）直接以 libc 原始 FFI 实现，
//! 不依赖任何第三方 crate。经典 CAN 与 CAN FD 统一走 `struct canfd_frame`。
//!
//! # 模块
//! * [`id`] —— FRC 29-bit 仲裁 ID 的位域编解码，设备类型 / 厂商名表。
//! * [`frame`] —— 传感器帧（IMU / 里程计 / 数字输入）的编解码与构造。
//! * [`heartbeat`] —— roboRIO / Systemcore Universal Heartbeat 解码。
//! * [`sniff`] —— 被动总线监听：解码、过滤、统计、告警。
//! * [`candump`] —— candump 日志格式的读写（可回放进 sniffer）。
//! * [`socketcan`] —— socketcan 收发的最小封装（经典帧与 FD 帧、内核错误帧）。
//! * [`busmode`] —— 总线模式（经典 / FD、速率）：`ip` 参数、读回链路状态、状态文件。
//! * [`probe`] —— 自动识别机器人总线模式的状态机（只听不发地试各个候选模式）。
//!
//! 板上的 `catalyst-can-probe`（`src/bin`）用 `busmode` + `probe` 在开机时找出
//! Systemcore 总线的速率（默认 auto：1M/8M、1M/5M、1M/2M FD，再到 1M 经典），
//! 把结果写进 `/run/catalyst/can`；见 `probe` 模块文档。

pub mod id;
pub mod frame;
pub mod heartbeat;
pub mod sniff;
pub mod candump;
pub mod socketcan;
pub mod busmode;
pub mod probe;

pub use id::{device_type, manufacturer, CanId};
pub use frame::{DioInputs, ImuAttitude, Odometry};
pub use heartbeat::{RobotHeartbeat, RobotMode, HEARTBEAT_ID};
pub use sniff::{Alert, Decoded, DeviceKey, Filter, FrameSource, Sniffer, SnifferConfig, TimedFrame};
pub use socketcan::{CanFrame, CanSocket, Rx};
pub use busmode::{BusState, CanMode, CanSetting, LinkStats};
