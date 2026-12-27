//! # arc-can
//!
//! Catalyst Arc (RK3506G2) 上的 FRC CAN 传感器节点 + 电机指令网关。
//!
//! 该 crate 面向 FIRST Robotics Competition 的 CAN 总线（CAN 2.0B 29-bit 扩展帧，
//! 以及 CAN FD）。板子作为机器人总线上的低延迟 CAN 节点：
//!
//! * **广播传感器帧** —— IMU 姿态（pitch/roll/yaw）、里程计位置、开关量输入
//!   DI1–DI8。这些走「Team Use」自制协议（厂商码 8，设备类型 Miscellaneous 10）。
//! * **电机指令网关** —— 把主控（roboRIO 等）下发的电机指令帧透传给外部电机
//!   控制器（REV SPARK MAX / CTRE Talon FX 等），也能直接构造标准控制帧下发。
//!
//! 底层用 Linux socketcan（`PF_CAN` + `CAN_RAW`）直接以 libc 原始 FFI 实现，
//! 不依赖任何第三方 crate。经典 CAN 与 CAN FD 统一走 `struct canfd_frame`。
//!
//! # 模块
//! * [`id`] —— FRC 29-bit 仲裁 ID 的位域编解码。
//! * [`frame`] —— 传感器帧（IMU / 里程计 / 数字输入）的编解码与构造。
//! * [`motor`] —— 电机控制帧 + 网关透传。
//! * [`socketcan`] —— socketcan 收发的最小封装。

pub mod id;
pub mod frame;
pub mod motor;
pub mod socketcan;

pub use id::{device_type, manufacturer, CanId};
pub use frame::{DioInputs, ImuAttitude, Odometry};
pub use motor::{MotorCommand, MotorGateway, MotorMode};
pub use socketcan::{CanFrame, CanSocket};
