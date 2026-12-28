//! `imu.yaw/pitch/roll` and the `collision` event from the IMU's samples.
//! Pure: samples and time steps in, angles and events out.
//!
//! The LSM6DS3 measures rates, not angles, so the backend keeps an attitude:
//!
//! - **yaw** integrates the gyro's z (robot frame), degrees, counter-clockwise
//!   positive, zero when the program started. It drifts (no magnetometer);
//!   the gyro's bias is taken out by averaging the first `bias_ms` of
//!   samples — but only if the robot was still then (every sample under
//!   0.1 rad/s); otherwise no bias is subtracted.
//! - **pitch / roll**: a complementary filter, the gyro's x/y rates short
//!   term and the tilt of the gravity vector long term (time constant
//!   0.5 s). Right-hand rule about the robot's y (pitch, positive nose
//!   *down*) and x (roll, positive left side *up*), the small-angle form,
//!   which is what a ground robot sees.
//! - **collision**: planar acceleration (robot x/y) above a threshold —
//!   `recovery`'s hit test, 18 m/s² by default — raised at most once per
//!   0.25 s.

use imu_fusion::Sample;

/// The time constant of the tilt filter, seconds.
const TILT_TAU_S: f32 = 0.5;
/// Gyro rate above which the robot is moving, not still (rad/s).
const STILL_RAD_S: f32 = 0.1;
/// Quiet time after a collision before another is raised, seconds.
const COLLISION_REFRACTORY_S: f64 = 0.25;
/// Longest step trusted: a gap longer than this (a stalled stream) is not
/// integrated as if the robot had turned at the last rate all along.
const MAX_DT_S: f64 = 0.1;

/// The running attitude.
#[derive(Clone, Debug)]
pub struct Attitude {
    yaw: f64,
    pitch: f32,
    roll: f32,
    tilt_started: bool,
    bias: [f32; 3],
    bias_window_s: f64,
    bias_elapsed_s: f64,
    bias_sum: [f64; 3],
    bias_n: u32,
    /// `None` once the bias window has closed.
    bias_ok: Option<bool>,
    collision_mps2: f32,
    since_collision_s: f64,
}

/// What one update produced.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Update {
    /// A hit, this sample.
    pub collision: bool,
    /// The bias window closed this sample: `Some(true)` if the bias was
    /// taken, `Some(false)` if the robot moved and it was not.
    pub bias_done: Option<bool>,
}

impl Attitude {
    pub fn new(bias_ms: u64, collision_mps2: f32) -> Attitude {
        Attitude {
            yaw: 0.0,
            pitch: 0.0,
            roll: 0.0,
            tilt_started: false,
            bias: [0.0; 3],
            bias_window_s: bias_ms as f64 / 1000.0,
            bias_elapsed_s: 0.0,
            bias_sum: [0.0; 3],
            bias_n: 0,
            bias_ok: if bias_ms == 0 { None } else { Some(true) },
            collision_mps2,
            since_collision_s: f64::INFINITY,
        }
    }

    /// Degrees.
    pub fn yaw_deg(&self) -> f64 {
        self.yaw.to_degrees()
    }
    pub fn pitch_deg(&self) -> f64 {
        f64::from(self.pitch).to_degrees()
    }
    pub fn roll_deg(&self) -> f64 {
        f64::from(self.roll).to_degrees()
    }
    /// The gyro bias being subtracted, rad/s.
    pub fn bias(&self) -> [f32; 3] {
        self.bias
    }

    /// Take one robot-frame sample, `dt_s` after the previous one.
    pub fn update(&mut self, s: &Sample, dt_s: f64) -> Update {
        let mut out = Update::default();
        let w = [s.ang_vel.x, s.ang_vel.y, s.ang_vel.z];
        let a = [s.lin_acc.x, s.lin_acc.y, s.lin_acc.z];
        if !(w.iter().chain(&a).all(|v| v.is_finite())) {
            return out;
        }
        let dt = if dt_s.is_finite() { dt_s.clamp(0.0, MAX_DT_S) } else { 0.0 };

        // The bias window: average while still; any motion abandons it.
        if let Some(ok) = self.bias_ok {
            self.bias_elapsed_s += dt;
            let still = w.iter().all(|v| v.abs() < STILL_RAD_S);
            let ok = ok && still;
            if ok {
                for (sum, v) in self.bias_sum.iter_mut().zip(w) {
                    *sum += f64::from(v);
                }
                self.bias_n += 1;
            }
            if self.bias_elapsed_s >= self.bias_window_s || !ok {
                if ok && self.bias_n > 0 {
                    self.bias = self.bias_sum.map(|s| (s / f64::from(self.bias_n)) as f32);
                    // Whatever the yaw integrated before the bias was known
                    // was the bias: the robot did not turn.
                    self.yaw = 0.0;
                }
                out.bias_done = Some(ok);
                self.bias_ok = None;
            } else {
                self.bias_ok = Some(ok);
            }
        }

        let w = [w[0] - self.bias[0], w[1] - self.bias[1], w[2] - self.bias[2]];
        self.yaw += f64::from(w[2]) * dt;

        // Gravity's tilt: at rest the accelerometer reads +g up in the world.
        let g_roll = a[1].atan2(a[2]);
        let g_pitch = (-a[0]).atan2(a[1].hypot(a[2]));
        if !self.tilt_started {
            (self.roll, self.pitch) = (g_roll, g_pitch);
            self.tilt_started = true;
        } else {
            let k = TILT_TAU_S / (TILT_TAU_S + dt as f32);
            self.roll = k * (self.roll + w[0] * dt as f32) + (1.0 - k) * g_roll;
            self.pitch = k * (self.pitch + w[1] * dt as f32) + (1.0 - k) * g_pitch;
        }

        self.since_collision_s += dt;
        if a[0].hypot(a[1]) > self.collision_mps2 && self.since_collision_s >= COLLISION_REFRACTORY_S {
            self.since_collision_s = 0.0;
            out.collision = true;
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imu_fusion::Vec3;

    fn s(w: [f32; 3], a: [f32; 3]) -> Sample {
        Sample { ang_vel: Vec3::new(w[0], w[1], w[2]), lin_acc: Vec3::new(a[0], a[1], a[2]) }
    }
    const G: [f32; 3] = [0.0, 0.0, 9.81];
    const DT: f64 = 1.0 / 208.0;

    #[test]
    fn yaw_integrates_the_gyro_counter_clockwise_positive() {
        let mut att = Attitude::new(0, 18.0);
        for _ in 0..208 {
            att.update(&s([0.0, 0.0, std::f32::consts::FRAC_PI_2], G), DT);
        }
        assert!((att.yaw_deg() - 90.0).abs() < 0.1, "{}", att.yaw_deg());
        assert!(att.pitch_deg().abs() < 1e-6 && att.roll_deg().abs() < 1e-6);
    }

    #[test]
    fn a_still_start_removes_the_bias() {
        let mut att = Attitude::new(1000, 18.0);
        let bias = [0.01, -0.02, 0.03];
        let mut done = None;
        for _ in 0..(208 * 3) {
            if let Some(d) = att.update(&s(bias, G), DT).bias_done {
                done = Some(d);
            }
        }
        assert_eq!(done, Some(true));
        assert!((att.bias()[2] - 0.03).abs() < 1e-6);
        // Two more seconds still: no drift.
        assert!(att.yaw_deg().abs() < 0.01, "{}", att.yaw_deg());
    }

    #[test]
    fn a_moving_start_takes_no_bias() {
        let mut att = Attitude::new(1000, 18.0);
        att.update(&s([0.0, 0.0, 0.0], G), DT);
        let u = att.update(&s([0.0, 0.0, 1.0], G), DT);
        assert_eq!(u.bias_done, Some(false));
        assert_eq!(att.bias(), [0.0; 3]);
        assert!(att.yaw_deg() > 0.0);
    }

    #[test]
    fn tilt_follows_gravity() {
        // Nose down 10° (positive pitch about +y): gravity leans to -x.
        let th = 10f32.to_radians();
        let mut att = Attitude::new(0, 18.0);
        for _ in 0..2000 {
            att.update(&s([0.0; 3], [-9.81 * th.sin(), 0.0, 9.81 * th.cos()]), DT);
        }
        assert!((att.pitch_deg() - 10.0).abs() < 0.01, "{}", att.pitch_deg());
        // Left side up 5° (positive roll about +x): gravity leans to +y.
        let ph = 5f32.to_radians();
        let mut att = Attitude::new(0, 18.0);
        att.update(&s([0.0; 3], [0.0, 9.81 * ph.sin(), 9.81 * ph.cos()]), DT);
        assert!((att.roll_deg() - 5.0).abs() < 0.01, "{}", att.roll_deg());
    }

    #[test]
    fn collisions_fire_once_per_hit() {
        let mut att = Attitude::new(0, 18.0);
        assert!(!att.update(&s([0.0; 3], [10.0, 10.0, 9.81]), DT).collision); // 14 m/s²
        assert!(att.update(&s([0.0; 3], [20.0, 0.0, 9.81]), DT).collision);
        // The same hit ringing on for a few samples is one collision.
        assert!(!att.update(&s([0.0; 3], [-19.0, 0.0, 9.81]), DT).collision);
        for _ in 0..60 {
            att.update(&s([0.0; 3], G), DT);
        }
        assert!(att.update(&s([0.0; 3], [0.0, -25.0, 9.81]), DT).collision);
        // Vertical bumps (z) are not planar hits.
        let mut att = Attitude::new(0, 18.0);
        assert!(!att.update(&s([0.0; 3], [0.0, 0.0, 40.0]), DT).collision);
    }

    #[test]
    fn garbage_and_gaps_do_not_poison_it() {
        let mut att = Attitude::new(0, 18.0);
        att.update(&s([f32::NAN, 0.0, 0.0], G), DT);
        att.update(&s([0.0, 0.0, 1.0], G), 5.0); // a stalled stream: clamped
        assert!((att.yaw - MAX_DT_S).abs() < 1e-9, "{}", att.yaw);
        att.update(&s([0.0, 0.0, 1.0], G), f64::NAN);
        assert!(att.yaw.is_finite());
    }
}
