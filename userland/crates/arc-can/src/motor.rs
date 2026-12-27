//! 电机指令网关：接收主控的电机指令帧并透传，或直接构造标准控制帧下发。
//!
//! 遵循 FRC CAN 规范里通用的电机控制器 API 表（源自 Jaguar 时代的
//! 「FRC CAN Device Specifications」）：
//!
//! * API Class 分组（6 位）：`1` Speed Control、`2` Voltage Comp、
//!   `3` Position Control、`4` Current Control。
//! * API Index（4 位）：`0` Enable、`1` Disable、`2` Set Setpoint、
//!   `6` Set Reference、`11` Set Setpoint No Ack。
//!
//! 「Set Setpoint」载荷在这里是 4 字节 IEEE-754 f32（小端）——这是本 crate
//! 自己的约定，规范没有规定载荷格式。
//!
//! **注意：** REV SPARK MAX / SPARK Flex 与 CTRE Talon FX 都不实现这张通用
//! 表：它们用各自的私有帧（Phoenix 协议、REV 的 API 分配与载荷），且没有
//! roboRIO 心跳时会自行禁用。所以 [`MotorCommand::frame`] 配上
//! `manufacturer::REV` / `CTRE` 不能驱动这些控制器，只适合按这张表实现的
//! 设备（例如 Team Use 自制控制器）。未在任何真实控制器上验证。
//! 目标电机控制器使用设备类型 2（Motor Controller），厂商码由调用方指定。
//!
//! 网关语义：板子同时挂载机器人总线（inbound，主控指令来源）与电机总线
//! （outbound，外部电机控制器），`relay`/`forward` 把收到的指令帧原样透传。

use std::io;

use crate::id::{self, CanId};
use crate::socketcan::{CanFrame, CanSocket};

/// 电机控制器 API Class 分组（FIRST 电机控制器约定）。
pub mod api_class {
    pub const SPEED_CONTROL: u8 = 1;
    pub const VOLTAGE_COMP: u8 = 2;
    pub const POSITION_CONTROL: u8 = 3;
    pub const CURRENT_CONTROL: u8 = 4;
}

/// 电机控制器 API Index（FIRST 电机控制器约定）。
pub mod api_index {
    pub const ENABLE: u8 = 0;
    pub const DISABLE: u8 = 1;
    pub const SET_SETPOINT: u8 = 2;
    pub const P: u8 = 3;
    pub const I: u8 = 4;
    pub const D: u8 = 5;
    pub const SET_REFERENCE: u8 = 6;
    pub const SET_SETPOINT_NO_ACK: u8 = 11;
}

/// 控制模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MotorMode {
    /// 速度控制（归一化 -1.0..=1.0）。
    Speed,
    /// 位置控制（工程单位，与控制器配置一致）。
    Position,
    /// 电压补偿（-1.0..=1.0，映射到满电压）。
    Voltage,
    /// 电流控制（工程单位）。
    Current,
}

impl MotorMode {
    /// 对应到 FIRST 电机控制器 API Class。
    pub fn api_class(self) -> u8 {
        match self {
            MotorMode::Speed => api_class::SPEED_CONTROL,
            MotorMode::Position => api_class::POSITION_CONTROL,
            MotorMode::Voltage => api_class::VOLTAGE_COMP,
            MotorMode::Current => api_class::CURRENT_CONTROL,
        }
    }
}

/// 一条电机指令。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MotorCommand {
    pub mode: MotorMode,
    /// 设定值（Speed/Voltage 为 -1.0..=1.0，其余为工程单位）。
    pub setpoint: f32,
    /// 是否使用「Set Setpoint No Ack」（不发 ACK，带宽更低）。
    pub no_ack: bool,
}

impl MotorCommand {
    /// 速度指令（归一化）。
    pub fn speed(setpoint: f32) -> Self {
        Self { mode: MotorMode::Speed, setpoint, no_ack: false }
    }

    /// 位置指令。
    pub fn position(setpoint: f32) -> Self {
        Self { mode: MotorMode::Position, setpoint, no_ack: false }
    }

    /// 电压补偿指令（归一化）。
    pub fn voltage(setpoint: f32) -> Self {
        Self { mode: MotorMode::Voltage, setpoint, no_ack: false }
    }

    /// 电流指令。
    pub fn current(setpoint: f32) -> Self {
        Self { mode: MotorMode::Current, setpoint, no_ack: false }
    }

    /// 构造发往某电机的控制帧。
    pub fn frame(&self, vendor: u8, device_id: u8) -> CanFrame {
        let index = if self.no_ack {
            api_index::SET_SETPOINT_NO_ACK
        } else {
            api_index::SET_SETPOINT
        };
        command_frame(vendor, device_id, self.mode, index, self.setpoint)
    }
}

/// 构造一条电机控制器 Set Setpoint 帧（4 字节 f32 小端载荷）。
pub fn command_frame(
    vendor: u8,
    device_id: u8,
    mode: MotorMode,
    index: u8,
    setpoint: f32,
) -> CanFrame {
    CanFrame::new(motor_id(vendor, mode.api_class(), index, device_id), &setpoint.to_le_bytes())
}

/// 构造一条无载荷的控制帧（Enable / Disable）。
pub fn control_frame(vendor: u8, device_id: u8, index: u8) -> CanFrame {
    CanFrame::new(motor_id(vendor, api_class::SPEED_CONTROL, index, device_id), &[])
}

/// 构造电机控制器 29-bit ID。
fn motor_id(vendor: u8, class: u8, index: u8, device_id: u8) -> u32 {
    CanId::new(id::device_type::MOTOR_CONTROLLER, vendor, class, index, device_id)
        .expect("motor frame id fields are in range")
        .encode()
}

// ---------------------------------------------------------------------------
// 网关
// ---------------------------------------------------------------------------

/// 电机指令网关：inbound 收主控指令，outbound 透传给外部电机控制器。
pub struct MotorGateway {
    inbound: CanSocket,
    outbound: CanSocket,
}

impl MotorGateway {
    /// 打开网关。`inbound` 挂机器人总线（主控），`outbound` 挂电机总线。
    pub fn open(inbound: &str, outbound: &str) -> io::Result<Self> {
        Ok(Self {
            inbound: CanSocket::open(inbound)?,
            outbound: CanSocket::open(outbound)?,
        })
    }

    /// 入站 socket（主控指令来源）。
    pub fn inbound(&self) -> &CanSocket {
        &self.inbound
    }

    /// 出站 socket（电机总线）。
    pub fn outbound(&self) -> &CanSocket {
        &self.outbound
    }

    /// 从入站读一帧并原样透传到出站。
    pub fn relay(&self) -> io::Result<()> {
        let mut frame = CanFrame::new(0, &[]);
        self.inbound.recv(&mut frame)?;
        self.forward(&frame)
    }

    /// 把一帧原样透传到出站（透传，不解析载荷）。
    pub fn forward(&self, frame: &CanFrame) -> io::Result<()> {
        self.outbound.send(frame)
    }

    /// 直接下发一条电机指令。
    pub fn command(&self, vendor: u8, device_id: u8, cmd: &MotorCommand) -> io::Result<()> {
        self.outbound.send(&cmd.frame(vendor, device_id))
    }

    /// 速度指令便捷方法。
    pub fn set_speed(&self, vendor: u8, device_id: u8, setpoint: f32) -> io::Result<()> {
        self.command(vendor, device_id, &MotorCommand::speed(setpoint))
    }

    /// 使能电机（Enable Control）。
    pub fn enable(&self, vendor: u8, device_id: u8) -> io::Result<()> {
        self.outbound.send(&control_frame(vendor, device_id, api_index::ENABLE))
    }

    /// 禁用电机（Disable Control）。
    pub fn disable(&self, vendor: u8, device_id: u8) -> io::Result<()> {
        self.outbound.send(&control_frame(vendor, device_id, api_index::DISABLE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{device_type, manufacturer};

    #[test]
    fn speed_frame_layout() {
        let cmd = MotorCommand::speed(0.5);
        let f = cmd.frame(manufacturer::REV, 3);
        let id = CanId::decode(f.id);
        assert_eq!(id.device_type, device_type::MOTOR_CONTROLLER);
        assert_eq!(id.manufacturer, manufacturer::REV);
        assert_eq!(id.api_class, api_class::SPEED_CONTROL);
        assert_eq!(id.api_index, api_index::SET_SETPOINT);
        assert_eq!(id.device_id, 3);
        assert_eq!(f.len, 4);
        assert_eq!(f32::from_le_bytes([f.data[0], f.data[1], f.data[2], f.data[3]]), 0.5);
    }

    #[test]
    fn no_ack_uses_index_11() {
        let mut cmd = MotorCommand::speed(0.25);
        cmd.no_ack = true;
        let id = CanId::decode(cmd.frame(manufacturer::CTRE, 1).id);
        assert_eq!(id.api_index, api_index::SET_SETPOINT_NO_ACK);
    }

    #[test]
    fn enable_is_empty_frame() {
        let f = control_frame(manufacturer::TEAM_USE, 2, api_index::ENABLE);
        assert_eq!(f.len, 0);
        assert_eq!(CanId::decode(f.id).api_index, api_index::ENABLE);
    }
}
