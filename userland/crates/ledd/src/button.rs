//! Turn raw BOOT-button edges into high-level, programmable events.
//!
//! The BOOT button is an `adc-keys` input device emitting `KEY_PROG1`
//! press/release. From that raw stream we recognize three gestures, using
//! timing only (so a consumer can map each freely):
//!
//! - [`Gesture::Press`]: a single short press-and-release
//! - [`Gesture::DoublePress`]: a second press that starts within
//!   `double_window_ms` of the first release
//! - [`Gesture::LongPress`]: held beyond `long_ms`
//!
//! The [`Decoder`] is fed `down`/`up` transitions with a monotonically
//! increasing `now_ms` timestamp and yields `Gesture` events. It is pure and
//! deterministic, so it is unit-tested with no board.
//!
//! Note: a single press is only reported after the double-press window has
//! passed without a second press (otherwise we could not distinguish the two).
//! A long press is reported immediately once the threshold is crossed, and it
//! cancels any pending single/double.

/// A recognized gesture on the BOOT button.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gesture {
    Press,
    DoublePress,
    LongPress,
}

/// Timing parameters (all in milliseconds).
#[derive(Debug, Clone, Copy)]
pub struct Timing {
    /// hold longer than this to be a long press
    pub long_ms: u64,
    /// two presses within this window count as a double press
    pub double_window_ms: u64,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            long_ms: 800,
            double_window_ms: 400,
        }
    }
}

/// Deterministic decoder for BOOT-button gestures.
#[derive(Debug, Default)]
pub struct Decoder {
    timing: Timing,
    /// timestamp the current press started (None = button up)
    down_at: Option<u64>,
    /// the current press already fired its long-press event
    long_reported: bool,
    /// a completed press is waiting to see if a second press follows
    pending_release: Option<u64>,
}

impl Decoder {
    pub fn new(timing: Timing) -> Self {
        Decoder {
            timing,
            ..Default::default()
        }
    }

    /// Poll at time `now_ms` with the button's current `down` state. Returns
    /// any gestures recognized up to this moment. Call at a steady cadence
    /// (e.g. every 10 ms).
    pub fn poll(&mut self, down: bool, now_ms: u64) -> Vec<Gesture> {
        let mut out = Vec::new();

        // First: flush a pending single-press if its double window has lapsed.
        // Not while the button is down: a second press that started inside
        // the window decides it on release (double) or by being held (long).
        if let (Some(released), None, false) = (self.pending_release, self.down_at, down) {
            if now_ms.saturating_sub(released) > self.timing.double_window_ms {
                self.pending_release = None;
                out.push(Gesture::Press);
            }
        }

        match (self.down_at, down) {
            // Rising edge: press just started.
            (None, true) => {
                // A press that starts after the window ends the earlier one
                // as a single; one that starts inside it is a double candidate
                // (decided on release, or cancelled by holding it long).
                if let Some(released) = self.pending_release {
                    if now_ms.saturating_sub(released) > self.timing.double_window_ms {
                        self.pending_release = None;
                        out.push(Gesture::Press);
                    }
                }
                self.down_at = Some(now_ms);
                self.long_reported = false;
            }

            // Falling edge: press just ended.
            (Some(start), false) => {
                self.down_at = None;
                let _ = start;
                if !self.long_reported {
                    if self.pending_release.take().is_some() {
                        // this press started inside the window: a double
                        out.push(Gesture::DoublePress);
                    } else {
                        // first release: arm for a possible double
                        self.pending_release = Some(now_ms);
                    }
                }
            }

            // Held: check for long press.
            (Some(start), true) => {
                if !self.long_reported && now_ms.saturating_sub(start) >= self.timing.long_ms {
                    self.long_reported = true;
                    // a long press cancels any pending single/double
                    self.pending_release = None;
                    out.push(Gesture::LongPress);
                }
            }

            (None, false) => {}
        }

        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec() -> Decoder {
        Decoder::new(Timing::default())
    }

    #[test]
    fn single_press_reports_after_window() {
        let mut d = dec();
        d.poll(true, 0);
        d.poll(false, 100);
        // nothing yet — waiting to see if a double follows
        assert!(d.poll(false, 200).is_empty());
        assert!(d.poll(false, 500).is_empty());
        // window (400ms) lapses after the release at 100ms
        assert_eq!(d.poll(false, 510), vec![Gesture::Press]);
        assert!(d.poll(false, 900).is_empty());
    }

    #[test]
    fn double_press_fires_immediately() {
        let mut d = dec();
        d.poll(true, 0);
        d.poll(false, 80); // first release, armed
        d.poll(true, 150);
        assert_eq!(d.poll(false, 230), vec![Gesture::DoublePress]);
    }

    #[test]
    fn long_press_fires_while_held() {
        let mut d = dec();
        d.poll(true, 0);
        assert!(d.poll(true, 400).is_empty());
        assert_eq!(d.poll(true, 900), vec![Gesture::LongPress]);
        assert!(d.poll(false, 1000).is_empty());
    }

    #[test]
    fn long_press_cancels_pending_double() {
        let mut d = dec();
        d.poll(true, 0);
        d.poll(false, 100); // armed single
        d.poll(true, 200);
        // hold past long threshold
        assert_eq!(d.poll(true, 1100), vec![Gesture::LongPress]);
        // release and wait: no spurious single
        d.poll(false, 1200);
        assert!(d.poll(false, 2000).is_empty());
    }

    #[test]
    fn second_press_held_past_the_window_is_not_a_single() {
        let mut d = dec();
        d.poll(true, 0);
        d.poll(false, 100); // armed single
        d.poll(true, 300); // second press inside the window
        // still held after the window would have lapsed: no early single
        assert!(d.poll(true, 600).is_empty());
        // released before the long threshold: the second press started
        // inside the window, so the pair is a double
        assert_eq!(d.poll(false, 700), vec![Gesture::DoublePress]);
        assert!(d.poll(false, 1500).is_empty());
    }

    #[test]
    fn slow_two_presses_are_two_singles() {
        let mut d = dec();
        d.poll(true, 0);
        d.poll(false, 100);
        assert_eq!(d.poll(false, 600), vec![Gesture::Press]); // flushed
        d.poll(true, 700);
        d.poll(false, 800);
        assert_eq!(d.poll(false, 1300), vec![Gesture::Press]);
    }
}
