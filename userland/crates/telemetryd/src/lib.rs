//! # telemetryd
//!
//! Catalyst Arc 板上的 telemetry 采集后端：采样 IMU / 光流 / CAN / 系统状态，
//! 复用已有 crate（`arc-can`、`sensor-merge`、`flow-sensor`、`benchmark`），
//! 通过 WebSocket 把 JSON 帧推给浏览器仪表盘。协议见 `docs/telemetry/数据契约.md`。
//!
//! 分层约定：
//!
//! * 纯逻辑（本 crate 的 `message` / `frame` / `hardware` 模块）不做文件/网络
//!   I/O，可在任意平台编译并跑单元测试；
//! * I/O（IIO sysfs、`/proc`、socketcan、spidev、WebSocket）收敛在
//!   `src/main.rs`（bin 层）。
//!
//! 数据源通过 trait 抽象（[`ImuReader`] / [`SystemReader`] / [`FlowReader`]），
//! 测试用 [`MockImuReader`] / [`MockSystemReader`] / [`MockFlowReader`]。

#![forbid(unsafe_code)]

pub mod frame;
pub mod hardware;
pub mod message;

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
    ImuJson, PoseJson, Snapshot, SysJson, Vec3Json, VisionJson, ARCH, BOARD, CPU, OS, SOC,
};
