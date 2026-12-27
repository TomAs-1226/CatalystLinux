//! FRC CAN 29-bit 仲裁 ID 的位域编解码。
//!
//! FIRST 规范把 29 位扩展帧 ID 划分为 5 个字段：
//!
//! ```text
//! bits    28..24    23..16      15..10   9..6     5..0
//! field   Device    Manuf-      API      API      Device
//!         Type      acturer     Class    Index    Number
//! width   5         8           6        4        6
//! ```
//!
//! 参考：<https://docs.wpilib.org/en/stable/docs/software/can-devices/can-addressing.html>
//!
//! 验证示例（Universal Heartbeat，`0x01011840`）：
//! 设备类型 = 1（Robot Controller），厂商码 = 1（NI），API Class = 6，
//! API Index = 1，设备号 = 0。

/// CAN 设备类型（5 位，位 [28:24]）。
pub mod device_type {
    pub const BROADCAST: u8 = 0;
    pub const ROBOT_CONTROLLER: u8 = 1;
    pub const MOTOR_CONTROLLER: u8 = 2;
    pub const RELAY_CONTROLLER: u8 = 3;
    pub const GYRO_SENSOR: u8 = 4;
    pub const ACCELEROMETER: u8 = 5;
    pub const DISTANCE_SENSOR: u8 = 6;
    pub const ENCODER: u8 = 7;
    pub const POWER_DISTRIBUTION: u8 = 8;
    pub const PNEUMATICS: u8 = 9;
    /// 自制设备（传感器协处理器等）通常用这一类。
    pub const MISCELLANEOUS: u8 = 10;
    pub const IO_BREAKOUT: u8 = 11;
    pub const SERVO_CONTROLLER: u8 = 12;
    pub const COLOR_SENSOR: u8 = 13;
    pub const FIRMWARE_UPDATE: u8 = 31;

    /// The FRC table's name for a device type; 14–30 are "Reserved".
    pub fn name(code: u8) -> &'static str {
        match code {
            BROADCAST => "Broadcast",
            ROBOT_CONTROLLER => "Robot Controller",
            MOTOR_CONTROLLER => "Motor Controller",
            RELAY_CONTROLLER => "Relay Controller",
            GYRO_SENSOR => "Gyro Sensor",
            ACCELEROMETER => "Accelerometer",
            DISTANCE_SENSOR => "Distance Sensor",
            ENCODER => "Encoder",
            POWER_DISTRIBUTION => "Power Distribution",
            PNEUMATICS => "Pneumatics",
            MISCELLANEOUS => "Miscellaneous",
            IO_BREAKOUT => "IO Breakout",
            SERVO_CONTROLLER => "Servo Controller",
            COLOR_SENSOR => "Color Sensor",
            FIRMWARE_UPDATE => "Firmware Update",
            _ => "Reserved",
        }
    }

    /// Short words a command line may use for a device type.
    const WORDS: [(&str, u8); 16] = [
        ("broadcast", BROADCAST),
        ("robot", ROBOT_CONTROLLER),
        ("motor", MOTOR_CONTROLLER),
        ("relay", RELAY_CONTROLLER),
        ("gyro", GYRO_SENSOR),
        ("accel", ACCELEROMETER),
        ("distance", DISTANCE_SENSOR),
        ("encoder", ENCODER),
        ("power", POWER_DISTRIBUTION),
        ("pneumatics", PNEUMATICS),
        ("misc", MISCELLANEOUS),
        ("io", IO_BREAKOUT),
        ("servo", SERVO_CONTROLLER),
        ("color", COLOR_SENSOR),
        ("firmware", FIRMWARE_UPDATE),
        ("pdh", POWER_DISTRIBUTION),
    ];

    /// A device type from a number (`2`, `0x02`) or a short word (`motor`,
    /// `gyro`, `misc`, …), case ignored.
    pub fn parse(text: &str) -> Option<u8> {
        let t = text.trim().to_ascii_lowercase();
        if let Some(n) = super::parse_number(&t) {
            return u8::try_from(n).ok().filter(|n| *n <= 31);
        }
        WORDS.iter().find(|(w, _)| *w == t).map(|(_, c)| *c)
    }
}

/// CAN 厂商码（8 位，位 [23:16]）。
pub mod manufacturer {
    pub const BROADCAST: u8 = 0;
    pub const NI: u8 = 1;
    /// Luminary Micro (the original Jaguar) in the 2026-and-earlier table.
    /// WPILib's current (2027, Systemcore) table gives code 2 to Limelight.
    pub const LUMINARY_MICRO: u8 = 2;
    /// Code 2 in the current WPILib table.
    pub const LIMELIGHT: u8 = 2;
    /// DEKA in the 2026-and-earlier table; "FIRST" in the current one.
    pub const DEKA: u8 = 3;
    /// Code 3 in the current WPILib table.
    pub const FIRST: u8 = 3;
    /// Cross the Road Electronics（Talon FX 等）。
    pub const CTRE: u8 = 4;
    /// REV Robotics（SPARK MAX 等）。
    pub const REV: u8 = 5;
    pub const GRAPPLE: u8 = 6;
    /// MindSensors.
    pub const MINDSENSORS: u8 = 7;
    /// 团队自制设备（Team Use）。
    pub const TEAM_USE: u8 = 8;
    pub const KAUAI_LABS: u8 = 9;
    pub const COPPERFORGE: u8 = 10;
    /// Playing With Fusion.
    pub const PWF: u8 = 11;
    pub const STUDICA: u8 = 12;
    pub const THE_THRIFTY_BOT: u8 = 13;
    pub const REDUX_ROBOTICS: u8 = 14;
    pub const ANDYMARK: u8 = 15;
    pub const VIVID_HOSTING: u8 = 16;
    pub const VERTOS_ROBOTICS: u8 = 17;
    pub const SWYFT_ROBOTICS: u8 = 18;
    pub const LUMYN_LABS: u8 = 19;
    pub const BRUSHLAND_LABS: u8 = 20;
    pub const LARKSPUR_INDUSTRIES: u8 = 21;
    pub const MELONBOTICS: u8 = 22;

    /// The FRC table's name for a manufacturer; 23–255 are "Reserved". Codes 2
    /// and 3 carry both names they have had (see [`LUMINARY_MICRO`], [`DEKA`]).
    pub fn name(code: u8) -> &'static str {
        match code {
            BROADCAST => "Broadcast",
            NI => "NI",
            LUMINARY_MICRO => "Luminary Micro/Limelight",
            DEKA => "DEKA/FIRST",
            CTRE => "CTR Electronics",
            REV => "REV Robotics",
            GRAPPLE => "Grapple",
            MINDSENSORS => "MindSensors",
            TEAM_USE => "Team Use",
            KAUAI_LABS => "Kauai Labs",
            COPPERFORGE => "Copperforge",
            PWF => "Playing With Fusion",
            STUDICA => "Studica",
            THE_THRIFTY_BOT => "The Thrifty Bot",
            REDUX_ROBOTICS => "Redux Robotics",
            ANDYMARK => "AndyMark",
            VIVID_HOSTING => "Vivid Hosting",
            VERTOS_ROBOTICS => "Vertos Robotics",
            SWYFT_ROBOTICS => "SWYFT Robotics",
            LUMYN_LABS => "Lumyn Labs",
            BRUSHLAND_LABS => "Brushland Labs",
            LARKSPUR_INDUSTRIES => "Larkspur Industries",
            MELONBOTICS => "Melonbotics",
            _ => "Reserved",
        }
    }

    /// Short words a command line may use for a manufacturer.
    const WORDS: [(&str, u8); 26] = [
        ("broadcast", BROADCAST),
        ("ni", NI),
        ("luminary", LUMINARY_MICRO),
        ("limelight", LIMELIGHT),
        ("deka", DEKA),
        ("first", FIRST),
        ("ctre", CTRE),
        ("rev", REV),
        ("grapple", GRAPPLE),
        ("mindsensors", MINDSENSORS),
        ("team", TEAM_USE),
        ("kauai", KAUAI_LABS),
        ("copperforge", COPPERFORGE),
        ("pwf", PWF),
        ("studica", STUDICA),
        ("ttb", THE_THRIFTY_BOT),
        ("redux", REDUX_ROBOTICS),
        ("andymark", ANDYMARK),
        ("vivid", VIVID_HOSTING),
        ("vertos", VERTOS_ROBOTICS),
        ("swyft", SWYFT_ROBOTICS),
        ("lumyn", LUMYN_LABS),
        ("brushland", BRUSHLAND_LABS),
        ("larkspur", LARKSPUR_INDUSTRIES),
        ("melonbotics", MELONBOTICS),
        ("thriftybot", THE_THRIFTY_BOT),
    ];

    /// A manufacturer from a number (`5`, `0x05`) or a short word (`rev`,
    /// `ctre`, `team`, …), case ignored.
    pub fn parse(text: &str) -> Option<u8> {
        let t = text.trim().to_ascii_lowercase();
        if let Some(n) = super::parse_number(&t) {
            return u8::try_from(n).ok();
        }
        WORDS.iter().find(|(w, _)| *w == t).map(|(_, c)| *c)
    }
}

/// A decimal or `0x` hexadecimal number.
pub(crate) fn parse_number(text: &str) -> Option<u32> {
    let t = text.trim();
    match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(hex) => u32::from_str_radix(hex, 16).ok(),
        None => t.parse().ok(),
    }
}

// 各字段在 29-bit ID 内的位偏移。
const SHIFT_DEVICE_TYPE: u32 = 24;
const SHIFT_MANUFACTURER: u32 = 16;
const SHIFT_API_CLASS: u32 = 10;
const SHIFT_API_INDEX: u32 = 6;
const SHIFT_DEVICE_ID: u32 = 0;

// 各字段的位宽掩码。
const MASK_DEVICE_TYPE: u32 = 0x1F;
const MASK_MANUFACTURER: u32 = 0xFF;
const MASK_API_CLASS: u32 = 0x3F;
const MASK_API_INDEX: u32 = 0x0F;
const MASK_DEVICE_ID: u32 = 0x3F;

/// 一个解析后的 FRC CAN 仲裁 ID。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CanId {
    pub device_type: u8,
    pub manufacturer: u8,
    pub api_class: u8,
    pub api_index: u8,
    pub device_id: u8,
}

impl CanId {
    /// 从 5 个字段构造。任一字段超出位宽返回 `None`。
    pub fn new(
        device_type: u8,
        manufacturer: u8,
        api_class: u8,
        api_index: u8,
        device_id: u8,
    ) -> Option<Self> {
        if device_type > MASK_DEVICE_TYPE as u8
            || manufacturer > MASK_MANUFACTURER as u8
            || api_class > MASK_API_CLASS as u8
            || api_index > MASK_API_INDEX as u8
            || device_id > MASK_DEVICE_ID as u8
        {
            return None;
        }
        Some(Self { device_type, manufacturer, api_class, api_index, device_id })
    }

    /// 编码为 29-bit 仲裁 ID。
    pub fn encode(self) -> u32 {
        ((self.device_type as u32) << SHIFT_DEVICE_TYPE)
            | ((self.manufacturer as u32) << SHIFT_MANUFACTURER)
            | ((self.api_class as u32) << SHIFT_API_CLASS)
            | ((self.api_index as u32) << SHIFT_API_INDEX)
            | ((self.device_id as u32) << SHIFT_DEVICE_ID)
    }

    /// 从 29-bit 仲裁 ID 解析（不可失败）。
    pub fn decode(id: u32) -> Self {
        Self {
            device_type: ((id >> SHIFT_DEVICE_TYPE) & MASK_DEVICE_TYPE) as u8,
            manufacturer: ((id >> SHIFT_MANUFACTURER) & MASK_MANUFACTURER) as u8,
            api_class: ((id >> SHIFT_API_CLASS) & MASK_API_CLASS) as u8,
            api_index: ((id >> SHIFT_API_INDEX) & MASK_API_INDEX) as u8,
            device_id: ((id >> SHIFT_DEVICE_ID) & MASK_DEVICE_ID) as u8,
        }
    }

    /// 10-bit API 标识（API Class << 4 | API Index），即 WPILib 里的 `apiId`。
    pub fn api_id(self) -> u16 {
        ((self.api_class as u16) << 4) | (self.api_index as u16)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heartbeat_decodes() {
        // roboRIO Universal Heartbeat，ID 0x01011840。
        let id = CanId::decode(0x0101_1840);
        assert_eq!(id.device_type, device_type::ROBOT_CONTROLLER);
        assert_eq!(id.manufacturer, manufacturer::NI);
        assert_eq!(id.api_class, 6);
        assert_eq!(id.api_index, 1);
        assert_eq!(id.device_id, 0);
        assert_eq!(id.api_id(), 0x61);
    }

    #[test]
    fn manufacturer_codes_match_the_frc_table() {
        // docs.wpilib.org, "FRC CAN Device Specifications", Manufacturer table.
        assert_eq!(manufacturer::NI, 1);
        assert_eq!(manufacturer::LUMINARY_MICRO, 2);
        assert_eq!(manufacturer::DEKA, 3);
        assert_eq!(manufacturer::CTRE, 4);
        assert_eq!(manufacturer::REV, 5);
        assert_eq!(manufacturer::MINDSENSORS, 7);
        assert_eq!(manufacturer::TEAM_USE, 8);
        assert_eq!(device_type::MISCELLANEOUS, 10);
        assert_eq!(device_type::FIRMWARE_UPDATE, 31);
    }

    #[test]
    fn every_field_lands_on_its_own_bits() {
        let all = CanId::new(0x1F, 0xFF, 0x3F, 0x0F, 0x3F).unwrap().encode();
        assert_eq!(all, 0x1FFF_FFFF);
        assert_eq!(CanId::new(1, 0, 0, 0, 0).unwrap().encode(), 1 << 24);
        assert_eq!(CanId::new(0, 1, 0, 0, 0).unwrap().encode(), 1 << 16);
        assert_eq!(CanId::new(0, 0, 1, 0, 0).unwrap().encode(), 1 << 10);
        assert_eq!(CanId::new(0, 0, 0, 1, 0).unwrap().encode(), 1 << 6);
        assert_eq!(CanId::new(0, 0, 0, 0, 1).unwrap().encode(), 1);
        // Bits above 28 (the kernel's EFF/RTR/ERR flags) do not leak into a field.
        assert_eq!(CanId::decode(0xE000_0000), CanId::decode(0));
    }

    #[test]
    fn names_and_words() {
        assert_eq!(device_type::name(2), "Motor Controller");
        assert_eq!(device_type::name(20), "Reserved");
        assert_eq!(manufacturer::name(5), "REV Robotics");
        assert_eq!(manufacturer::name(8), "Team Use");
        assert_eq!(manufacturer::name(200), "Reserved");
        assert_eq!(manufacturer::parse("REV"), Some(manufacturer::REV));
        assert_eq!(manufacturer::parse("0x04"), Some(manufacturer::CTRE));
        assert_eq!(manufacturer::parse("256"), None);
        assert_eq!(device_type::parse("misc"), Some(device_type::MISCELLANEOUS));
        assert_eq!(device_type::parse("31"), Some(31));
        assert_eq!(device_type::parse("32"), None);
        assert_eq!(device_type::parse("toaster"), None);
    }

    #[test]
    fn round_trip() {
        let id = CanId::new(
            device_type::MOTOR_CONTROLLER,
            manufacturer::REV,
            1, // Speed Control
            2, // Set Setpoint
            7,
        )
        .unwrap();
        assert_eq!(CanId::decode(id.encode()), id);
    }

    #[test]
    fn rejects_out_of_range() {
        assert!(CanId::new(32, 0, 0, 0, 0).is_none()); // device_type > 5 bits
        assert!(CanId::new(0, 0, 64, 0, 0).is_none()); // api_class > 6 bits
        assert!(CanId::new(0, 0, 0, 16, 0).is_none()); // api_index > 4 bits
        assert!(CanId::new(0, 0, 0, 0, 64).is_none()); // device_id > 6 bits
    }
}
