//! catalyst-ledd: the Arc's status-LED state machine and programmable
//! BOOT-button event daemon.
//!
//! Two independent, testable pieces live here:
//!
//! 1. [`led`]: maps a board's health snapshot onto a *blink pattern* for the
//!    single red status LED. The kernel's `gpio-leds` driver already gives us
//!    a `led-status` device with a `heartbeat` trigger; we pick the trigger /
//!    pattern that best expresses the current state instead of leaving it on
//!    plain heartbeat forever.
//!
//! 2. [`button`]: turns raw ADC input events from the BOOT button (exposed as
//!    `adc-keys` → `/dev/input/event*`, key `KEY_PROG1`) into high-level,
//!    *programmable* events: `Press`, `DoublePress`, `LongPress`. The daemon
//!    does **not** decide what these do — it publishes them on a Unix socket
//!    and to a JSON line file, so the robot code, a `.arc` program, or any
//!    other consumer can map them freely.
//!
//! Everything here is pure logic over a small set of traits so it can be unit
//! tested without a board; the real sysfs / evdev access lives in `src/bin/`.

pub mod button;
pub mod led;

/// How healthy the board is right now. A single snapshot the daemon derives
/// from cheap reads (thermal, cpufreq throttling, CAN link, IMU presence,
/// whether the robot is actually driving) and feeds into the LED state
/// machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Health {
    /// die temperature in millidegrees C (0 = unknown / not readable)
    pub temp_mc: i32,
    /// true when cpufreq cooling is actively throttling the A7s
    pub throttled: bool,
    /// true when the CAN interface is UP (LOWER_UP)
    pub can_up: bool,
    /// true when the LSM6DS3 IMU is present (probed as iio device)
    pub imu_present: bool,
    /// true when the robot reports it is driving / a mission is running
    pub driving: bool,
}

impl Default for Health {
    fn default() -> Self {
        Health {
            temp_mc: 0,
            throttled: false,
            can_up: false,
            imu_present: false,
            driving: false,
        }
    }
}

/// The overall state the LED should express, derived from [`Health`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// booting / services not yet up
    Boot,
    /// healthy and idle: the normal heartbeat
    Ok,
    /// a mission is running: short steady "busy" signal
    Busy,
    /// something is wrong but not fatal: slow double-blink
    Warn,
    /// something is fatal (over-temp, no CAN, no IMU, throttled): solid
    Fault,
}

/// Decide the board state from a health snapshot, by priority (fault first).
pub fn classify(h: &Health) -> State {
    // Over-temperature or thermal throttling is the loudest alarm.
    if h.temp_mc >= 80_000 || h.throttled {
        return State::Fault;
    }
    // A sensor board with no IMU and no CAN has nothing to do — that's a fault.
    if !h.imu_present && !h.can_up {
        return State::Fault;
    }
    if h.driving {
        return State::Busy;
    }
    // CAN or IMU missing alone is a warning, not fatal.
    if !h.can_up || !h.imu_present {
        return State::Warn;
    }
    State::Ok
}

#[cfg(test)]
mod tests {
    use super::*;

    fn healthy() -> Health {
        Health {
            temp_mc: 35_000,
            throttled: false,
            can_up: true,
            imu_present: true,
            driving: false,
        }
    }

    #[test]
    fn healthy_board_is_ok() {
        assert_eq!(classify(&healthy()), State::Ok);
    }

    #[test]
    fn driving_is_busy() {
        let mut h = healthy();
        h.driving = true;
        assert_eq!(classify(&h), State::Busy);
    }

    #[test]
    fn overtemp_is_fault() {
        let mut h = healthy();
        h.temp_mc = 90_000;
        assert_eq!(classify(&h), State::Fault);
    }

    #[test]
    fn throttled_is_fault() {
        let mut h = healthy();
        h.throttled = true;
        assert_eq!(classify(&h), State::Fault);
    }

    #[test]
    fn no_imu_and_no_can_is_fault() {
        let mut h = healthy();
        h.imu_present = false;
        h.can_up = false;
        assert_eq!(classify(&h), State::Fault);
    }

    #[test]
    fn only_can_missing_is_warn() {
        let mut h = healthy();
        h.can_up = false;
        assert_eq!(classify(&h), State::Warn);
    }
}
