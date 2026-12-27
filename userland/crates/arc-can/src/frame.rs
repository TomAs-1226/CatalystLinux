//! 传感器帧：IMU 姿态、里程计、数字输入。
//!
//! 这些帧走「Team Use」自制协议：厂商码 8（`manufacturer::TEAM_USE`），
//! 设备类型 10（`device_type::MISCELLANEOUS`，FIRST 归为 Miscellaneous）。
//! API Class 为本板自行分配（见 [`api_class`]），API Index 区分编码方式。
//!
//! 载荷一律小端（little-endian）。每个传感器都提供两种编码：
//! * **f32 版本**（12 字节，需 CAN FD）—— 全精度；
//! * **定点紧凑版**（6 字节，经典 CAN 2.0B 可用）—— 牺牲量程/精度。

use crate::id::{self, CanId};
use crate::socketcan::{CanFrame, CANFD_BRS};

/// Team Use 传感器节点的 API Class 分配（厂商码 8 下自行定义）。
pub mod api_class {
    /// 心跳 / 状态。
    pub const STATUS: u8 = 0;
    /// IMU 姿态（pitch/roll/yaw）。
    pub const IMU: u8 = 1;
    /// 里程计（x/y/朝向）。
    pub const ODOMETRY: u8 = 2;
    /// 数字输入 DI1–DI8。
    pub const DIO: u8 = 3;
}

/// 本板广播用的设备号（可被用户覆盖）。
pub const DEFAULT_DEVICE_ID: u8 = 0;

// ---------------------------------------------------------------------------
// IMU 姿态
// ---------------------------------------------------------------------------

/// IMU 姿态角，单位度（°）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ImuAttitude {
    pub pitch_deg: f32,
    pub roll_deg: f32,
    pub yaw_deg: f32,
}

impl ImuAttitude {
    /// 全精度 f32 小端编码（12 字节，CAN FD）。
    pub fn encode_f32(&self) -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0..4].copy_from_slice(&self.pitch_deg.to_le_bytes());
        b[4..8].copy_from_slice(&self.roll_deg.to_le_bytes());
        b[8..12].copy_from_slice(&self.yaw_deg.to_le_bytes());
        b
    }

    /// 全精度 f32 解码。
    pub fn decode_f32(b: &[u8]) -> Option<Self> {
        if b.len() < 12 {
            return None;
        }
        Some(Self {
            pitch_deg: f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            roll_deg: f32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            yaw_deg: f32::from_le_bytes([b[8], b[9], b[10], b[11]]),
        })
    }

    /// 定点紧凑编码：3 × i16，0.01°/LSB，量程 ±327.67°（6 字节，经典 CAN）。
    pub fn encode_fixed(&self) -> [u8; 6] {
        let mut b = [0u8; 6];
        b[0..2].copy_from_slice(&fix100(self.pitch_deg).to_le_bytes());
        b[2..4].copy_from_slice(&fix100(self.roll_deg).to_le_bytes());
        b[4..6].copy_from_slice(&fix100(self.yaw_deg).to_le_bytes());
        b
    }

    /// 定点紧凑解码。
    pub fn decode_fixed(b: &[u8]) -> Option<Self> {
        if b.len() < 6 {
            return None;
        }
        Some(Self {
            pitch_deg: unfix100(i16::from_le_bytes([b[0], b[1]])),
            roll_deg: unfix100(i16::from_le_bytes([b[2], b[3]])),
            yaw_deg: unfix100(i16::from_le_bytes([b[4], b[5]])),
        })
    }

    /// 构造完整 CAN FD 帧（f32，12 字节）。
    pub fn frame(&self, device_id: u8) -> CanFrame {
        let id = sensor_id(api_class::IMU, 0, device_id);
        let mut f = CanFrame::new(id, &self.encode_f32());
        f.flags = CANFD_BRS;
        f
    }

    /// 构造经典 CAN 帧（定点，6 字节）。
    pub fn frame_compact(&self, device_id: u8) -> CanFrame {
        CanFrame::new(sensor_id(api_class::IMU, 1, device_id), &self.encode_fixed())
    }
}

// ---------------------------------------------------------------------------
// 里程计
// ---------------------------------------------------------------------------

/// 里程计位置：x/y 米，朝向角度（°）。
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Odometry {
    pub x_m: f32,
    pub y_m: f32,
    pub theta_deg: f32,
}

impl Odometry {
    /// 全精度 f32 小端编码（12 字节，CAN FD）。
    pub fn encode_f32(&self) -> [u8; 12] {
        let mut b = [0u8; 12];
        b[0..4].copy_from_slice(&self.x_m.to_le_bytes());
        b[4..8].copy_from_slice(&self.y_m.to_le_bytes());
        b[8..12].copy_from_slice(&self.theta_deg.to_le_bytes());
        b
    }

    /// 全精度 f32 解码。
    pub fn decode_f32(b: &[u8]) -> Option<Self> {
        if b.len() < 12 {
            return None;
        }
        Some(Self {
            x_m: f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            y_m: f32::from_le_bytes([b[4], b[5], b[6], b[7]]),
            theta_deg: f32::from_le_bytes([b[8], b[9], b[10], b[11]]),
        })
    }

    /// 定点紧凑编码：x/y 为 i16 厘米（±327.67 m），theta 为 i16 0.01°（6 字节）。
    pub fn encode_fixed(&self) -> [u8; 6] {
        let mut b = [0u8; 6];
        b[0..2].copy_from_slice(&fix_cm(self.x_m).to_le_bytes());
        b[2..4].copy_from_slice(&fix_cm(self.y_m).to_le_bytes());
        b[4..6].copy_from_slice(&fix100(self.theta_deg).to_le_bytes());
        b
    }

    /// 定点紧凑解码。
    pub fn decode_fixed(b: &[u8]) -> Option<Self> {
        if b.len() < 6 {
            return None;
        }
        Some(Self {
            x_m: unfix_cm(i16::from_le_bytes([b[0], b[1]])),
            y_m: unfix_cm(i16::from_le_bytes([b[2], b[3]])),
            theta_deg: unfix100(i16::from_le_bytes([b[4], b[5]])),
        })
    }

    /// 构造完整 CAN FD 帧（f32，12 字节）。
    pub fn frame(&self, device_id: u8) -> CanFrame {
        let id = sensor_id(api_class::ODOMETRY, 0, device_id);
        let mut f = CanFrame::new(id, &self.encode_f32());
        f.flags = CANFD_BRS;
        f
    }

    /// 构造经典 CAN 帧（定点，6 字节）。
    pub fn frame_compact(&self, device_id: u8) -> CanFrame {
        CanFrame::new(sensor_id(api_class::ODOMETRY, 1, device_id), &self.encode_fixed())
    }
}

// ---------------------------------------------------------------------------
// 数字输入
// ---------------------------------------------------------------------------

/// 数字输入 DI1–DI8 的开关量（1 字节位掩码，bit0 = DI1，bit7 = DI8）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DioInputs {
    pub bits: u8,
}

impl DioInputs {
    /// 编码为 1 字节。
    pub fn encode(&self) -> [u8; 1] {
        [self.bits]
    }

    /// 从 1 字节解码。
    pub fn decode(b: &[u8]) -> Option<Self> {
        if b.is_empty() {
            return None;
        }
        Some(Self { bits: b[0] })
    }

    /// 读取第 n 路输入（n 从 1 开始，即 DI1..DI8）。
    pub fn get(&self, n: u8) -> Option<bool> {
        if !(1..=8).contains(&n) {
            return None;
        }
        Some(self.bits & (1 << (n - 1)) != 0)
    }

    /// 构造完整 CAN 帧（1 字节，经典 CAN）。
    pub fn frame(&self, device_id: u8) -> CanFrame {
        CanFrame::new(sensor_id(api_class::DIO, 0, device_id), &self.encode())
    }
}

// ---------------------------------------------------------------------------
// 辅助
// ---------------------------------------------------------------------------

/// 构造 Team Use 传感器帧的 29-bit ID。
fn sensor_id(class: u8, index: u8, device_id: u8) -> u32 {
    CanId::new(
        id::device_type::MISCELLANEOUS,
        id::manufacturer::TEAM_USE,
        class,
        index,
        device_id,
    )
    .expect("sensor frame id fields are in range")
    .encode()
}

/// 浮点 → i16 定点（0.01°/LSB）。
fn fix100(v: f32) -> i16 {
    (v * 100.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

/// i16 定点（0.01°/LSB）→ 浮点。
fn unfix100(v: i16) -> f32 {
    v as f32 / 100.0
}

/// 米 → i16 定点（厘米/LSB）。
fn fix_cm(v: f32) -> i16 {
    (v * 100.0).round().clamp(i16::MIN as f32, i16::MAX as f32) as i16
}

/// i16 定点（厘米/LSB）→ 米。
fn unfix_cm(v: i16) -> f32 {
    v as f32 / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{device_type, manufacturer};

    #[test]
    fn imu_f32_round_trip() {
        let imu = ImuAttitude { pitch_deg: 12.5, roll_deg: -3.25, yaw_deg: 90.0 };
        assert_eq!(ImuAttitude::decode_f32(&imu.encode_f32()), Some(imu));
    }

    #[test]
    fn imu_fixed_round_trip() {
        let imu = ImuAttitude { pitch_deg: 12.34, roll_deg: -3.21, yaw_deg: 90.0 };
        let back = ImuAttitude::decode_fixed(&imu.encode_fixed()).unwrap();
        assert!((back.pitch_deg - imu.pitch_deg).abs() < 0.011);
        assert!((back.roll_deg - imu.roll_deg).abs() < 0.011);
    }

    #[test]
    fn frame_ids_are_team_use() {
        let f = ImuAttitude::default().frame(3);
        let id = CanId::decode(f.id);
        assert_eq!(id.device_type, device_type::MISCELLANEOUS);
        assert_eq!(id.manufacturer, manufacturer::TEAM_USE);
        assert_eq!(id.api_class, api_class::IMU);
        assert_eq!(id.device_id, 3);
        assert!(f.is_fd());
    }

    #[test]
    fn dio_bits() {
        let d = DioInputs { bits: 0b0000_0101 };
        assert_eq!(d.get(1), Some(true));
        assert_eq!(d.get(2), Some(false));
        assert_eq!(d.get(3), Some(true));
        assert_eq!(d.get(9), None);
        assert_eq!(DioInputs::decode(&d.encode()), Some(d));
    }
}
