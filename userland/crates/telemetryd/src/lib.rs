//! # telemetryd
//!
//! Catalyst Arc 板上的 telemetry 采集后端：采样 IMU / 光流 / CAN / 系统状态，
//! 复用已有 crate（`arc-can`、`sensor-merge`、`flow-sensor`、`benchmark`），
//! 在一个端口上同时提供仪表盘网页（`GET /`，编进二进制，离线可用）和
//! WebSocket 实时 JSON（`/ws`）。协议见 `docs/telemetry/数据契约.md`。
//!
//! 分层：
//!
//! * `message` / `frame` / `hardware` / `http` / `hub`：纯逻辑，不做文件或
//!   网络 I/O；
//! * `sysfs`：读 IIO sysfs、`/proc`、`/sys/class/thermal` 等文件的 I/O 层，
//!   所有路径都相对一个根目录，测试用临时目录伪造；
//! * `src/main.rs`：线程、socketcan、spidev、TCP/WebSocket。
//!
//! 数据源通过 trait 抽象（[`ImuReader`] / [`SystemReader`] / [`FlowReader`]），
//! 测试用 [`MockImuReader`] / [`MockSystemReader`] / [`MockFlowReader`]。

#![forbid(unsafe_code)]

pub mod frame;
pub mod hardware;
pub mod http;
pub mod hub;
pub mod m0;
pub mod message;
pub mod sysfs;

pub use frame::{
    alert_json, can_device, can_report, can_report_from_numbers, can_summary, flow_json, imu_json,
    pose_json, sys_alert_json, sys_json, vision_json,
};
pub use hardware::{
    FlowReader, FlowSample, ImuReader, ImuReading, MockFlowReader, MockImuReader, MockSystemReader,
    SystemReader, SystemStats,
};
pub use message::{
    AlertMessage, BenchReport, BenchResult, CanDevice, CanReport, CanSummary, Cmd, FlowJson, Hello,
    HelloInfo, ImuJson, PoseJson, Snapshot, SysJson, Vec3Json, VisionJson, ARCH, BOARD, CPU, SOC,
};
