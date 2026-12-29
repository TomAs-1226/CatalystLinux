//! Taking gravity out of the accelerometer, and knowing when the robot is
//! standing still.
//!
//! An accelerometer measures *specific force*: the robot's acceleration
//! minus gravity's, so a board at rest reads +g straight up — the LSM6DS3's
//! `Sample::lin_acc` is exactly that, z about +9.81 when level. On a board
//! that is not perfectly level, part of that +g lands on x and y. Treating
//! those as the robot's own horizontal acceleration, as `sensor-merge` did up
//! to 1.8.3, integrates a constant 0.78 m/s² on the Arc as it sits on a desk
//! (AccelX 0.73, AccelY −0.27 m/s²): the pose ran off by hundreds of metres.
//!
//! [`Leveler`] keeps an attitude and removes gravity with it:
//!
//! 1. **Where is up.** A unit vector `up`, in the IMU's (robot's) frame, is
//!    turned by the gyro every sample (`d up/dt = up × ω`) and pulled slowly
//!    towards the accelerometer's direction — a complementary filter on the
//!    gravity vector (Mahony's proportional term). The pull is strong while
//!    the robot stands still, and until the gyro's bias is known
//!    ([`GravityParams::tilt_gain_still`], time constant 0.5 s), weak while
//!    it moves ([`GravityParams::tilt_gain_moving`], 20 s) and off when the
//!    accelerometer's magnitude is far from g. The
//!    attitude does **not** come from the same sample's accelerometer alone:
//!    that would read every acceleration as tilt and remove it.
//! 2. **Take g out.** `a = f − g·up` is the robot's own acceleration in its
//!    frame; it is turned into the *level* frame that shares the robot's
//!    heading, whose x and y are what the pose filter integrates.
//! 3. **Standing still** (zero-velocity detection): for
//!    [`GravityParams::still_hold_s`] every sample has turned slower than
//!    [`GravityParams::still_gyro_rad_s`], its specific force has stayed
//!    within [`GravityParams::still_accel_mps2`] of its own recent mean (so
//!    any change in acceleration is motion) and within
//!    [`GravityParams::still_tilt_mps2`] of `g·up` (so a steady acceleration
//!    the mean has caught up with is still motion). While still, the
//!    filter is told the velocity is zero (ZUPT), the horizontal acceleration
//!    is zero, the gyro's bias on all three axes is learnt (time constant
//!    [`GravityParams::bias_tau_s`]), which is also what slows the heading's
//!    drift, and the local `|g|` the accelerometer reads is learnt too.
//! 4. **Re-levelling** (1.8.5). The attitude test above needs the attitude
//!    to be right, and while the robot is not still the attitude is only
//!    pulled towards the accelerometer slowly. After a motion that loses
//!    the attitude (a carried board snapped over faster than the gyro's
//!    range, a knock), 1.8.4 therefore never saw rest again: gravity leaked
//!    into the horizontal acceleration and the velocity ran on at metres
//!    per second (batch 7). Now, once the robot has turned more than
//!    [`GravityParams::relevel_after_turn_rad`] (or a sensor reached its
//!    range) since it was last still, a gyro that is quiet and an
//!    accelerometer that is steady at `|g|` for
//!    [`GravityParams::relevel_hold_s`] are believed over the attitude: `up`
//!    is set from the accelerometer and the robot counts as still. The
//!    steadiness mean is also short now (0.1 s, was 1 s), so rest is seen
//!    within about half a second of being set down.
//!
//! What this does not do: a pure-IMU position still drifts. Accelerometer
//! noise and the small attitude error left while the robot moves are
//! integrated twice, and nothing outside the IMU says where the robot is.
//! Only flow (velocity) or an AprilTag (position) correct that; the pose is
//! `ok` only after a tag (see [`crate::FusedPose::ok`]). An IMU also cannot
//! tell standing still from gliding at a constant velocity on a smooth floor,
//! so the zero-velocity update stands down while the flow sensor reports
//! (it measures velocity directly), and its thresholds are tuned for a robot
//! that is either still or accelerating and vibrating.

/// Standard gravity, m/s².
pub const STANDARD_GRAVITY: f64 = 9.80665;

/// Tuning for [`Leveler`]. The defaults suit the Arc's LSM6DS3TR-C at
/// 104–416 Hz on an FRC robot; each is explained where it is used.
#[derive(Debug, Clone, PartialEq)]
pub struct GravityParams {
    /// How fast the attitude follows the accelerometer while the robot is
    /// still, and while the gyro's bias is not known yet, 1/s (2.0: a 0.5 s
    /// time constant). An unknown bias `b` leaves the attitude `b / gain`
    /// radians off, so this has to be well above the Arc's 0.07 rad/s.
    pub tilt_gain_still: f64,
    /// The same while it moves, 1/s (0.05: 20 s). Small, because a
    /// robot's own acceleration looks like tilt to the accelerometer (a 1 s
    /// push loses about 2.5 % to it); the gyro carries the attitude through
    /// a manoeuvre. Large enough that a leftover bias of 0.001 rad/s leaves
    /// the attitude only 0.02 rad (0.2 m/s²) off.
    pub tilt_gain_moving: f64,
    /// While moving, the accelerometer corrects the attitude only when its
    /// magnitude is within this of `|g|`, m/s² (0.5: a hit or a hard
    /// acceleration does not tilt the estimate).
    pub tilt_accel_gate_mps2: f64,
    /// The first sample sets the attitude when its magnitude is within this
    /// of standard gravity, m/s² (1.5); until one does, up is taken as the
    /// robot's +z.
    pub init_accel_gate_mps2: f64,
    /// Turning faster than this (after the learnt bias is taken out) is
    /// motion, rad/s (0.035 ≈ 2°/s). The LSM6DS3's noise is ~0.001 rad/s.
    pub still_gyro_rad_s: f64,
    /// The same before the bias has been learnt, rad/s (0.12 ≈ 7°/s): the
    /// Arc's gyro reads up to 0.07 rad/s at rest before its bias is known.
    pub still_gyro_boot_rad_s: f64,
    /// Seconds of stillness after which the bias counts as learnt and
    /// [`still_gyro_rad_s`](Self::still_gyro_rad_s) applies (1.0).
    pub bias_learnt_after_s: f64,
    /// Specific force further than this from its own recent mean is motion,
    /// m/s² (0.35). The LSM6DS3's noise is ~0.02 m/s².
    pub still_accel_mps2: f64,
    /// The time constant of that mean, seconds (0.1). Short, so that the
    /// mean has forgotten the motion (and the bump of being set down)
    /// a few tenths of a second after the board comes to rest; 1.8.4 used
    /// 1 s, and a board put down after being carried tilted read as moving
    /// for about three seconds more.
    pub still_mean_tau_s: f64,
    /// For re-levelling (see [`relevel_hold_s`](Self::relevel_hold_s)):
    /// the specific force's magnitude within this of `|g|`, m/s² (0.3).
    /// Independent of the attitude: a horizontal acceleration `a` changes
    /// the magnitude by only about `a²/2g`, so this alone cannot tell a
    /// steady push under ~2.4 m/s² from rest.
    pub still_mag_mps2: f64,
    /// When the gyro is quiet and the accelerometer steady and at `|g|` for
    /// this long, but the attitude disagrees with the accelerometer by more
    /// than [`still_tilt_mps2`](Self::still_tilt_mps2), the attitude is
    /// what is wrong (lost while the board was carried, turned or knocked
    /// past the gyro's range): it is set again from the accelerometer and
    /// the robot counts as still. Seconds (0.3). Without this, 1.8.4 never
    /// saw rest again after such a motion: its rest test needed the
    /// attitude to be right, and the attitude was only put right slowly
    /// (20 s) while the robot was not at rest, so the leaked gravity kept
    /// the velocity at metres per second.
    pub relevel_hold_s: f64,
    /// Re-levelling is allowed only after the robot has turned at least
    /// this much since it was last still, radians (0.35 ≈ 20°), or the
    /// gyro or the accelerometer has reached
    /// [`range_gyro_rad_s`](Self::range_gyro_rad_s) /
    /// [`range_accel_mps2`](Self::range_accel_mps2): that is how an
    /// attitude gets lost. A robot driving straight with a steady push is
    /// left to the attitude test, as before (re-levelling there would read
    /// the push as tilt and stop it).
    pub relevel_after_turn_rad: f64,
    /// A gyro reading at or past this is clipped or near it, rad/s (4.0:
    /// the LSM6DS3's default range is ±245 °/s = 4.28 rad/s).
    pub range_gyro_rad_s: f64,
    /// The same for the accelerometer, m/s² (18.0: its default range is
    /// ±2 g = 19.6 m/s²).
    pub range_accel_mps2: f64,
    /// Specific force further than this from `g·up` is motion, m/s² (0.7):
    /// a steady acceleration. Loose enough for the attitude error left
    /// while the bias is being learnt (up to 0.035 rad, 0.35 m/s²). A
    /// gentler acceleration held longer than about a second looks like rest.
    pub still_tilt_mps2: f64,
    /// How long the quiet must hold before the robot counts as still,
    /// seconds (0.25).
    pub still_hold_s: f64,
    /// Time constant of the gyro-bias and `|g|` learning while still,
    /// seconds (2.0); until that much stillness has been seen, they are the
    /// plain mean of it.
    pub bias_tau_s: f64,
    /// The largest gyro bias believed, rad/s per axis (0.2 ≈ 11°/s, past
    /// the LSM6DS3's ±10 dps zero-rate spec): a slow turn mistaken for
    /// stillness cannot teach it more.
    pub bias_max_rad_s: f64,
}

impl Default for GravityParams {
    fn default() -> Self {
        GravityParams {
            tilt_gain_still: 2.0,
            tilt_gain_moving: 0.05,
            tilt_accel_gate_mps2: 0.5,
            init_accel_gate_mps2: 1.5,
            still_gyro_rad_s: 0.035,
            still_gyro_boot_rad_s: 0.12,
            bias_learnt_after_s: 1.0,
            still_accel_mps2: 0.35,
            still_mean_tau_s: 0.1,
            still_mag_mps2: 0.3,
            relevel_hold_s: 0.3,
            relevel_after_turn_rad: 0.35,
            range_gyro_rad_s: 4.0,
            range_accel_mps2: 18.0,
            still_tilt_mps2: 0.7,
            still_hold_s: 0.25,
            bias_tau_s: 2.0,
            bias_max_rad_s: 0.2,
        }
    }
}

/// One sample, levelled.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Levelled {
    /// The robot's own acceleration without gravity, m/s², in the level
    /// frame that shares the robot's heading (x forward, y left). Zero while
    /// [`still`](Self::still).
    pub horiz: [f64; 2],
    /// The same before stillness zeroes it, for hit detection.
    pub horiz_raw: [f64; 2],
    /// The angular velocity with the learnt bias taken out, rad/s.
    pub ang_vel: [f64; 3],
    /// The robot is standing still (see the module docs).
    pub still: bool,
}

/// The running attitude, bias and stillness. See the module docs.
#[derive(Debug, Clone, PartialEq)]
pub struct Leveler {
    up: [f64; 3],
    started: bool,
    g_ref: f64,
    f_mean: [f64; 3],
    bias: [f64; 3],
    still_learnt_s: f64,
    quiet_s: f64,
    level_quiet_s: f64,
    relevels: u32,
    /// Rotation since the robot was last still, radians; infinite once a
    /// sensor reached its range.
    turned: f64,
    still: bool,
}

impl Default for Leveler {
    fn default() -> Self {
        Leveler {
            up: [0.0, 0.0, 1.0],
            started: false,
            g_ref: STANDARD_GRAVITY,
            f_mean: [0.0; 3],
            bias: [0.0; 3],
            still_learnt_s: 0.0,
            quiet_s: 0.0,
            level_quiet_s: 0.0,
            relevels: 0,
            turned: 0.0,
            still: false,
        }
    }
}

impl Leveler {
    /// Take one sample: `gyro` in rad/s and specific force `f` in m/s², both
    /// in the robot's frame, `dt` seconds after the previous sample. `None`
    /// (and nothing changes) when a value is not finite.
    pub fn update(&mut self, p: &GravityParams, gyro: [f64; 3], f: [f64; 3], dt: f64) -> Option<Levelled> {
        if !gyro.iter().chain(&f).all(|v| v.is_finite()) {
            return None;
        }
        let dt = if dt.is_finite() { dt.max(0.0) } else { 0.0 };
        let fmag = norm(f);
        if !self.started && (fmag - STANDARD_GRAVITY).abs() < p.init_accel_gate_mps2 {
            self.up = scale(f, 1.0 / fmag);
            self.g_ref = fmag;
            self.f_mean = f;
            self.started = true;
        }
        // Compared with the mean *before* this sample, so that a slow
        // stream (telemetryd's 10 Hz) still sees a change as motion.
        let deviation = norm(sub(f, self.f_mean));
        let km = (dt / p.still_mean_tau_s.max(1e-3)).min(1.0);
        self.f_mean = add(self.f_mean, scale(sub(f, self.f_mean), km));

        let w = sub(gyro, self.bias);
        let clipped =
            gyro.iter().any(|v| v.abs() >= p.range_gyro_rad_s) || f.iter().any(|v| v.abs() >= p.range_accel_mps2);
        self.turned = if clipped { f64::INFINITY } else { self.turned + norm(w) * dt };
        // Gravity is fixed in the world; the robot turns under it.
        self.up = normalize(add(self.up, scale(cross(self.up, w), dt))).unwrap_or(self.up);

        // Stillness: every sample quiet for `still_hold_s`.
        let bias_known = self.still_learnt_s >= p.bias_learnt_after_s;
        let gyro_limit = if bias_known { p.still_gyro_rad_s } else { p.still_gyro_boot_rad_s };
        let steady = self.started && norm(w) < gyro_limit && deviation < p.still_accel_mps2;
        let level_ok = norm(sub(f, scale(self.up, self.g_ref))) < p.still_tilt_mps2;
        let quiet = steady && level_ok;
        self.quiet_s = if quiet { self.quiet_s + dt } else { 0.0 };
        // Steady at |g| but the attitude disagrees: after `relevel_hold_s`,
        // believe the accelerometer (see `GravityParams::relevel_hold_s`).
        let at_g = (fmag - self.g_ref).abs() < p.still_mag_mps2;
        let suspect = self.turned >= p.relevel_after_turn_rad;
        self.level_quiet_s = if steady && at_g && !level_ok && suspect { self.level_quiet_s + dt } else { 0.0 };
        if self.level_quiet_s >= p.relevel_hold_s {
            if let Some(up) = normalize(self.f_mean) {
                self.up = up;
                self.relevels += 1;
                self.level_quiet_s = 0.0;
                self.quiet_s = p.still_hold_s;
            }
        }
        let quiet = quiet || self.quiet_s >= p.still_hold_s;
        self.still = quiet && self.quiet_s >= p.still_hold_s;
        if self.still {
            self.turned = 0.0;
        }

        if self.still {
            // The plain mean of everything seen still so far, until there is
            // `bias_tau_s` of it; a running average after that.
            self.still_learnt_s += dt;
            let k = (dt / p.bias_tau_s.min(self.still_learnt_s).max(1e-3)).min(1.0);
            for i in 0..3 {
                let b = self.bias[i] + k * (gyro[i] - self.bias[i]);
                self.bias[i] = b.clamp(-p.bias_max_rad_s, p.bias_max_rad_s);
            }
            self.g_ref += k * (fmag - self.g_ref);
        }

        // Pull `up` towards the accelerometer's direction.
        let gain = if !self.started || fmag < 1e-6 {
            0.0
        } else if self.still {
            p.tilt_gain_still
        } else if (fmag - self.g_ref).abs() < p.tilt_accel_gate_mps2 {
            if bias_known {
                p.tilt_gain_moving
            } else {
                // The gyro's bias is unknown: lean on the accelerometer.
                p.tilt_gain_still
            }
        } else {
            0.0
        };
        if gain > 0.0 {
            let k = (gain * dt).min(1.0);
            let toward = scale(f, 1.0 / fmag);
            self.up = normalize(add(self.up, scale(sub(toward, self.up), k))).unwrap_or(self.up);
        }

        // The robot's own acceleration, turned into the level frame.
        let a = sub(f, scale(self.up, self.g_ref));
        let horiz_raw = if self.started { self.to_level(a) } else { [f[0], f[1]] };
        let horiz = if self.still { [0.0, 0.0] } else { horiz_raw };
        Some(Levelled { horiz, horiz_raw, ang_vel: w, still: self.still })
    }

    /// `v` (robot frame) in the level frame with the robot's heading: x, y.
    fn to_level(&self, v: [f64; 3]) -> [f64; 2] {
        let (roll, pitch) = self.roll_pitch();
        let (sr, cr) = roll.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        // R = Ry(pitch)·Rx(roll), which carries `up` to +z.
        let ry = cr * v[1] - sr * v[2];
        let rz = sr * v[1] + cr * v[2];
        [cp * v[0] + sp * rz, ry]
    }

    /// Roll (about x, left side up positive) and pitch (about y, nose down
    /// positive), radians — `arc-runtime`'s attitude convention.
    pub fn roll_pitch(&self) -> (f64, f64) {
        let u = self.up;
        (u[1].atan2(u[2]), (-u[0]).atan2(u[1].hypot(u[2])))
    }

    /// The robot is standing still.
    pub fn still(&self) -> bool {
        self.still
    }

    /// The gyro bias being taken out, rad/s.
    pub fn bias(&self) -> [f64; 3] {
        self.bias
    }

    /// How many times the attitude was set again from the accelerometer
    /// because it had been lost ([`GravityParams::relevel_hold_s`]).
    pub fn relevels(&self) -> u32 {
        self.relevels
    }

    /// The `|g|` the accelerometer reads at rest, m/s².
    pub fn g_ref(&self) -> f64 {
        self.g_ref
    }
}

fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn scale(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: [f64; 3]) -> f64 {
    (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt()
}
fn normalize(a: [f64; 3]) -> Option<[f64; 3]> {
    let n = norm(a);
    (n > 1e-9 && n.is_finite()).then(|| scale(a, 1.0 / n))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) const HZ: f64 = 416.0;

    /// Specific force in the robot's frame for a board at `roll`, `pitch`
    /// (radians) accelerating by `acc` (level frame, m/s²): `Rᵀ(acc + g ẑ)`.
    pub(crate) fn specific_force(roll: f64, pitch: f64, acc: [f64; 2], g: f64) -> [f64; 3] {
        let v = [acc[0], acc[1], g];
        let (sr, cr) = roll.sin_cos();
        let (sp, cp) = pitch.sin_cos();
        // Ry(pitch)ᵀ v
        let w = [cp * v[0] - sp * v[2], v[1], sp * v[0] + cp * v[2]];
        // Rx(roll)ᵀ w
        [w[0], cr * w[1] + sr * w[2], -sr * w[1] + cr * w[2]]
    }

    /// A deterministic noise source: uniform in ±`amp`.
    pub(crate) struct Noise(u64);
    impl Noise {
        pub(crate) fn new(seed: u64) -> Self {
            Noise(seed)
        }
        pub(crate) fn next(&mut self, amp: f64) -> f64 {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((self.0 >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0) * amp
        }
    }

    #[test]
    fn the_helper_puts_up_where_the_leveler_reads_it() {
        let (r, p) = (4f64.to_radians(), 2f64.to_radians());
        let mut l = Leveler::default();
        l.update(&GravityParams::default(), [0.0; 3], specific_force(r, p, [0.0, 0.0], 9.81), 0.0);
        let (rr, pp) = l.roll_pitch();
        assert!((rr - r).abs() < 1e-9 && (pp - p).abs() < 1e-9, "{rr} {pp}");
    }

    #[test]
    fn a_tilted_board_at_rest_has_no_horizontal_acceleration() {
        // The 1.8.3 board: AccelX 0.734, AccelY -0.268, AccelZ 9.895.
        let mut l = Leveler::default();
        let p = GravityParams::default();
        let out = l.update(&p, [0.021, -0.065, 0.004], [0.734, -0.268, 9.895], 1.0 / HZ).unwrap();
        assert!(out.horiz[0].abs() < 0.01 && out.horiz[1].abs() < 0.01, "{out:?}");
    }

    #[test]
    fn horizontal_acceleration_survives_the_tilt() {
        let (r, p) = (4f64.to_radians(), 2f64.to_radians());
        let mut l = Leveler::default();
        let gp = GravityParams::default();
        for _ in 0..(2.0 * HZ) as usize {
            l.update(&gp, [0.0; 3], specific_force(r, p, [0.0, 0.0], 9.81), 1.0 / HZ);
        }
        assert!(l.still());
        let out = l.update(&gp, [0.0; 3], specific_force(r, p, [1.5, -0.5], 9.81), 1.0 / HZ).unwrap();
        assert!(!out.still);
        assert!((out.horiz[0] - 1.5).abs() < 0.01 && (out.horiz[1] + 0.5).abs() < 0.01, "{out:?}");
    }

    #[test]
    fn bias_and_g_are_learnt_while_still() {
        let mut l = Leveler::default();
        let p = GravityParams::default();
        let bias = [0.021, -0.065, 0.004];
        for _ in 0..(20.0 * HZ) as usize {
            l.update(&p, bias, [0.0, 0.0, 9.81], 1.0 / HZ);
        }
        for i in 0..3 {
            assert!((l.bias()[i] - bias[i]).abs() < 1e-4, "{:?}", l.bias());
        }
        assert!((l.g_ref() - 9.81).abs() < 1e-6);
        // A bias past the clamp is believed only up to it.
        let tight = GravityParams { bias_max_rad_s: 0.01, ..GravityParams::default() };
        let mut l = Leveler::default();
        for _ in 0..(20.0 * HZ) as usize {
            l.update(&tight, bias, [0.0, 0.0, 9.81], 1.0 / HZ);
        }
        assert_eq!((l.bias()[0], l.bias()[1]), (0.01, -0.01));
        // A board that never gets a usable gravity reading: no stillness, no
        // learning, and the raw x/y pass through (free fall or a test rig).
        let mut l = Leveler::default();
        let out = l.update(&p, [0.0; 3], [2.0, 0.0, 0.0], 0.01).unwrap();
        assert_eq!(out.horiz, [2.0, 0.0]);
        assert!(!out.still);
        assert!(l.update(&p, [f64::NAN, 0.0, 0.0], [0.0, 0.0, 9.8], 0.01).is_none());
    }
}
