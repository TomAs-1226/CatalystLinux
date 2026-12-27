//! The robot controller's Universal Heartbeat (`0x01011840`), decoded.
//!
//! The roboRIO and Systemcore send it every 20 ms. Motor controllers disable
//! themselves without it, so whether it is on the bus, and what it says
//! (enabled, autonomous, alliance, match), is the first thing a bus monitor
//! should show. Layout, from WPILib's "CAN Addressing" page (bit 0 is each
//! byte's least significant bit):
//!
//! | Byte | Bits | Field |
//! |------|------|-------|
//! | 0–3  |      | reserved (the roboRIO put the time of day here; Systemcore sends 0) |
//! | 4    | 0    | red alliance |
//! | 4    | 1    | enabled |
//! | 4    | 2    | autonomous |
//! | 4    | 3    | test (Systemcore calls it utility mode) |
//! | 4    | 4    | system watchdog |
//! | 4    | 5–7  | tournament type |
//! | 5    | 0–1  | match number, high 2 bits |
//! | 5    | 2–6  | replay number |
//! | 5    | 7    | FTC motor override |
//! | 6    | 0–7  | match number, low 8 bits |
//! | 7    | 0–7  | match time, seconds (capped at 255) |
//!
//! The roboRIO's replay number was 6 bits wide (byte 5 bits 2–7); the top bit
//! is read here as the FTC override flag, which a roboRIO leaves at 0 for any
//! replay below 32.

use std::fmt;

use crate::socketcan::CanFrame;

/// The heartbeat's 29-bit arbitration id: Robot Controller, NI, API 6.1, device 0.
pub const HEARTBEAT_ID: u32 = 0x0101_1840;
/// How often the robot controller sends it.
pub const HEARTBEAT_PERIOD_US: u64 = 20_000;

/// One heartbeat's contents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RobotHeartbeat {
    pub red_alliance: bool,
    pub enabled: bool,
    pub autonomous: bool,
    /// Test mode (Systemcore: utility mode).
    pub test: bool,
    /// The system watchdog bit, as sent.
    pub system_watchdog: bool,
    /// 0–7, as the field management system numbers them.
    pub tournament_type: u8,
    /// 0–1023.
    pub match_number: u16,
    /// 0–31.
    pub replay_number: u8,
    pub ftc_motor_override: bool,
    /// Seconds left in the period, capped at 255.
    pub match_time_s: u8,
}

/// What the robot is doing, from the heartbeat's flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RobotMode {
    Disabled,
    Autonomous,
    Teleop,
    Test,
}

impl RobotMode {
    pub fn name(self) -> &'static str {
        match self {
            RobotMode::Disabled => "disabled",
            RobotMode::Autonomous => "auto",
            RobotMode::Teleop => "teleop",
            RobotMode::Test => "test",
        }
    }
}

impl RobotHeartbeat {
    /// Decode an 8-byte payload; `None` when it is shorter.
    pub fn decode(data: &[u8]) -> Option<Self> {
        if data.len() < 8 {
            return None;
        }
        let flags = data[4];
        Some(Self {
            red_alliance: flags & 0x01 != 0,
            enabled: flags & 0x02 != 0,
            autonomous: flags & 0x04 != 0,
            test: flags & 0x08 != 0,
            system_watchdog: flags & 0x10 != 0,
            tournament_type: flags >> 5,
            match_number: (((data[5] & 0x03) as u16) << 8) | data[6] as u16,
            replay_number: (data[5] >> 2) & 0x1F,
            ftc_motor_override: data[5] & 0x80 != 0,
            match_time_s: data[7],
        })
    }

    /// Decode a frame when it is the heartbeat (`id == HEARTBEAT_ID`).
    pub fn from_frame(frame: &CanFrame) -> Option<Self> {
        if frame.id != HEARTBEAT_ID {
            return None;
        }
        Self::decode(&frame.data[..frame.len as usize])
    }

    /// The 8-byte payload (bytes 0–3 zero, as Systemcore sends them).
    pub fn encode(&self) -> [u8; 8] {
        let flags = self.red_alliance as u8
            | (self.enabled as u8) << 1
            | (self.autonomous as u8) << 2
            | (self.test as u8) << 3
            | (self.system_watchdog as u8) << 4
            | (self.tournament_type & 0x07) << 5;
        let b5 = ((self.match_number >> 8) as u8 & 0x03)
            | (self.replay_number & 0x1F) << 2
            | (self.ftc_motor_override as u8) << 7;
        [0, 0, 0, 0, flags, b5, self.match_number as u8, self.match_time_s]
    }

    /// The heartbeat as a frame, for tests and replays.
    pub fn frame(&self) -> CanFrame {
        CanFrame::new(HEARTBEAT_ID, &self.encode())
    }

    /// Disabled, or which enabled mode.
    pub fn mode(&self) -> RobotMode {
        match (self.enabled, self.autonomous, self.test) {
            (false, ..) => RobotMode::Disabled,
            (true, true, _) => RobotMode::Autonomous,
            (true, false, true) => RobotMode::Test,
            (true, false, false) => RobotMode::Teleop,
        }
    }
}

impl fmt::Display for RobotHeartbeat {
    /// `enabled teleop red match 12 t=135s`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let alliance = if self.red_alliance { "red" } else { "blue" };
        match self.mode() {
            RobotMode::Disabled => write!(f, "disabled {alliance}")?,
            mode => write!(f, "enabled {} {alliance}", mode.name())?,
        }
        if self.match_number != 0 {
            write!(f, " match {}", self.match_number)?;
            if self.replay_number != 0 {
                write!(f, " replay {}", self.replay_number)?;
            }
        }
        write!(f, " t={}s", self.match_time_s)?;
        if !self.system_watchdog {
            f.write_str(" watchdog-off")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{device_type, manufacturer, CanId};

    #[test]
    fn the_id_is_the_robot_controller_heartbeat() {
        let id = CanId::decode(HEARTBEAT_ID);
        assert_eq!(id.device_type, device_type::ROBOT_CONTROLLER);
        assert_eq!(id.manufacturer, manufacturer::NI);
        assert_eq!((id.api_class, id.api_index, id.device_id), (6, 1, 0));
    }

    #[test]
    fn decodes_the_documented_bits() {
        // Enabled, autonomous, red, watchdog; match 0x2C5 = 709, replay 3, 15 s.
        let data = [0, 0, 0, 0, 0b0001_0111, (3 << 2) | 0x02, 0xC5, 15];
        let hb = RobotHeartbeat::decode(&data).unwrap();
        assert!(hb.red_alliance && hb.enabled && hb.autonomous && hb.system_watchdog);
        assert!(!hb.test && !hb.ftc_motor_override);
        assert_eq!(hb.match_number, 709);
        assert_eq!(hb.replay_number, 3);
        assert_eq!(hb.match_time_s, 15);
        assert_eq!(hb.mode(), RobotMode::Autonomous);
        assert_eq!(hb.encode(), data);
        assert_eq!(hb.to_string(), "enabled auto red match 709 replay 3 t=15s");
    }

    #[test]
    fn short_or_foreign_frames_are_not_heartbeats() {
        assert!(RobotHeartbeat::decode(&[0; 7]).is_none());
        let hb = RobotHeartbeat { enabled: true, ..Default::default() };
        assert_eq!(RobotHeartbeat::from_frame(&hb.frame()), Some(hb));
        assert!(RobotHeartbeat::from_frame(&CanFrame::new(HEARTBEAT_ID + 1, &[0; 8])).is_none());
        assert_eq!(hb.mode(), RobotMode::Teleop);
    }
}
