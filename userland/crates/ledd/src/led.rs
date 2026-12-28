//! Map a board [`State`] onto the single red status LED.
//!
//! The kernel's `gpio-leds` driver exposes `/sys/class/leds/led-status/` with
//! a `trigger` and a `brightness`. The available triggers on this kernel
//! include `heartbeat`, `timer`, `default-on`, and `none`. We express each
//! state with the trigger (or a manual pattern we drive from `brightness`)
//! that a person can read at a glance:
//!
//! | State | Look             | Mechanism                          |
//! |-------|------------------|------------------------------------|
//! | Boot  | slow blink       | `timer` (250ms on / 250ms off)     |
//! | Ok    | heartbeat        | `heartbeat` trigger                |
//! | Busy  | quick double     | `timer` (120ms on / 80ms off)      |
//! | Warn  | slow double      | manual (driven below)              |
//! | Fault | solid on         | `default-on` trigger               |
//!
//! `Warn` is the one pattern the stock triggers can't express, so it is
//! driven by hand: the daemon toggles `brightness` on a schedule. To keep
//! this module pure and testable, the manual pattern is exposed as a pure
//! function [`warn_on`] returning whether the LED should be on at a given
//! tick; the daemon applies it to `brightness` itself.

use super::State;

/// The trigger name (written to `/sys/class/leds/led-status/trigger`) that
/// best expresses a state, or `None` when the daemon must drive `brightness`
/// by hand (only `Warn`).
pub fn trigger_for(state: State) -> Option<&'static str> {
    match state {
        State::Boot => Some("timer"),
        State::Ok => Some("heartbeat"),
        State::Busy => Some("timer"),
        State::Warn => None, // manual: slow double-blink
        State::Fault => Some("default-on"),
    }
}

/// `timer` trigger delay values (milliseconds) written to
/// `delay_on` / `delay_off` for states that use the timer trigger.
pub fn timer_delays_ms(state: State) -> (u32, u32) {
    match state {
        State::Boot => (250, 250), // slow even blink while booting
        State::Busy => (120, 80),  // quick, busy-looking
        _ => (250, 250),
    }
}

/// Whether the LED should be on at tick `t` (0-indexed) for the manual `Warn`
/// pattern: two quick blinks, then a long gap. `tick_ms` is the tick period
/// so the pattern is time-accurate regardless of loop cadence.
pub fn warn_on(tick: u64, tick_ms: u64) -> bool {
    // 500ms cycle: 80ms on, 80ms off, 80ms on, 260ms off.
    let cycle = 500;
    let pos = ((tick * tick_ms) % cycle) as u64;
    (pos < 80) || (160..240).contains(&pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_uses_heartbeat() {
        assert_eq!(trigger_for(State::Ok), Some("heartbeat"));
    }

    #[test]
    fn fault_is_solid() {
        assert_eq!(trigger_for(State::Fault), Some("default-on"));
    }

    #[test]
    fn warn_has_no_trigger() {
        assert_eq!(trigger_for(State::Warn), None);
    }

    #[test]
    fn boot_and_busy_use_timer() {
        assert_eq!(trigger_for(State::Boot), Some("timer"));
        assert_eq!(trigger_for(State::Busy), Some("timer"));
    }

    #[test]
    fn warn_pattern_double_blinks() {
        // on at 0ms, off at 100ms, on at 200ms, off at 300ms, then gap
        assert!(warn_on(0, 100));
        assert!(!warn_on(1, 100));
        assert!(warn_on(2, 100));
        assert!(!warn_on(3, 100));
        assert!(!warn_on(4, 100));
        // repeats every 500ms
        assert!(warn_on(5, 100));
    }
}
