//! # sensor-merge
//!
//! Catalyst Ghost, stage 2: the robot's field pose from every sensor the
//! Catalyst Arc can see, with how sure it is. The other stages build on it —
//! a path can only be followed, and a robot only pulled back onto it, from a
//! pose that is right.
//!
//! [`PoseFuser`] is an extended Kalman filter over the planar state
//!
//! ```text
//! [x, y, θ, vx, vy, ω]     field frame: metres, radians, m/s, rad/s
//! ```
//!
//! fed by whichever observations arrive, in any order ([`Obs`]):
//!
//! | observation | what it corrects |
//! |---|---|
//! | [`Obs::Imu`] (LSM6DS3, or the Pigeon 2 over NetworkTables) | ω from the gyro; the accelerometer, gravity taken out, drives the velocity between corrections; standing still pins the velocity to zero |
//! | [`Obs::ImuPair`] (both IMUs at once) | the same, plus `imu-fusion`'s rigid-body check: a structure that flexes, or a hit, shows up there |
//! | [`Obs::Flow`] (PMW3901, already rotation-compensated) | the robot's velocity, in its own frame |
//! | [`Obs::Yaw`] (the Pigeon's fused yaw) | heading |
//! | [`Obs::AprilTag`] (a vision pose) | x, y and heading: the absolute anchor that stops drift |
//!
//! Tags that disagree with the filter by more than a chi-square gate are
//! rejected, so one bad detection cannot throw the pose across the field.
//! After a hit, when the filter itself is what went wrong, the caller (the
//! `recovery` stage) resets it with [`PoseFuser::reset_absolute`].
//!
//! ## Gravity, and what the IMU alone can do
//!
//! An IMU sample's `lin_acc` is specific force: gravity included, +9.81 m/s²
//! up at rest. [`gravity::Leveler`] keeps the robot's tilt (gyro, slowly
//! corrected by the accelerometer's direction), takes `g` out and turns what
//! is left into the level frame before the filter integrates it, and notices
//! when the robot stands still: then the velocity is pinned to zero (a
//! zero-velocity update, while no flow sensor reports) and the gyro's bias is
//! learnt. Before 1.8.4 the raw x/y went in, and a board tilted by 4° ran off
//! at a constant 0.7 m/s².
//!
//! That stops the runaway; it does not make the IMU a position sensor. With
//! only [`Obs::Imu`], position is dead reckoning: whatever noise and attitude
//! error remain while the robot moves are integrated twice and the pose
//! drifts, and the heading drifts by whatever gyro bias is left. The pose is
//! [`FusedPose::ok`] only after an AprilTag (or [`PoseFuser::reset_absolute`]),
//! and stays `ok` only while flow, tags or a yaw keep its uncertainty small.
//!
//! Units follow FrcCatalyst's ghost CSV: metres, degrees at the interface,
//! seconds; inputs from sensors are `f32` as `imu-fusion` has them, and the
//! filter runs in `f64`. No I/O.
//!
//! ```
//! use sensor_merge::{Obs, PoseFuser, Pose2, MergeParams};
//!
//! let mut f = PoseFuser::new(MergeParams::default());
//! f.update(0.0, Obs::AprilTag { pose: Pose2 { x: 2.0, y: 1.0, theta_deg: 90.0 }, tag_id: 7 });
//! // The flow sensor's first frame starts its clock; 10 ms later it saw
//! // 1 cm of forward travel (+x in the robot's frame), which is +y on the
//! // field at a heading of 90°.
//! f.update(0.01, Obs::Flow { dx: 0.0, dy: 0.0 });
//! let p = f.update(0.01, Obs::Flow { dx: 0.01, dy: 0.0 });
//! assert!(p.ok);
//! assert!((p.pose.x - 2.0).abs() < 0.01);
//! let (vx, vy, _) = f.velocity();
//! assert!(vy > vx.abs());
//! ```

#![forbid(unsafe_code)]
#![allow(clippy::needless_range_loop)]

use imu_fusion::{RigidPair, Sample, Vec3};

pub mod gravity;
pub use gravity::{GravityParams, Leveler};

/// A pose: metres and degrees, the same type `ghost-replay` reads and writes.
pub use ghost_replay::Pose as Pose2;

const N: usize = 6;
const X: usize = 0;
const Y: usize = 1;
const TH: usize = 2;
const VX: usize = 3;
const VY: usize = 4;
const W: usize = 5;

type Mat = [[f64; N]; N];

/// One fused estimate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FusedPose {
    /// The pose: metres, degrees in (-180, 180].
    pub pose: Pose2,
    /// The covariance's diagonal: x, y (m²), θ (deg²), vx, vy ((m/s)²),
    /// ω ((rad/s)²).
    pub cov: [f64; 6],
    /// Whether the pose is good enough to drive by: the filter has had an
    /// absolute fix, and its position and heading uncertainty are under
    /// [`MergeParams::ok_pos_sigma`] and [`MergeParams::ok_heading_sigma_deg`].
    pub ok: bool,
}

impl FusedPose {
    /// One standard deviation of position, metres.
    pub fn pos_sigma(&self) -> f64 {
        (self.cov[0] + self.cov[1]).sqrt()
    }

    /// One standard deviation of heading, degrees.
    pub fn heading_sigma_deg(&self) -> f64 {
        self.cov[2].sqrt()
    }
}

/// An observation, as it arrives.
#[derive(Debug, Clone)]
pub enum Obs {
    /// One IMU in the robot's frame (x forward, y left, z up): angular
    /// velocity in rad/s, and in `lin_acc` the accelerometer's specific force
    /// in m/s², gravity included (+9.81 on z at rest and level), as
    /// `lsm6ds3` gives it. The filter takes gravity out ([`gravity`]).
    Imu(Sample),
    /// Two IMUs read together (e.g. `a` the Pigeon 2, `b` the board's
    /// LSM6DS3), both in the robot's frame. Needs [`MergeParams::lever_arm`].
    ImuPair { a: Sample, b: Sample },
    /// The flow sensor's motion since its previous frame, metres, in the
    /// robot's frame, after rotation compensation (`flow-sensor`'s
    /// `RotationCompensator`) and conversion from counts. The first frame
    /// only starts the flow clock.
    Flow { dx: f32, dy: f32 },
    /// A heading from a gyro that keeps its own (e.g. the Pigeon 2's yaw,
    /// zeroed to the field), degrees.
    Yaw { theta_deg: f32 },
    /// The robot's pose from an AprilTag, on the field.
    AprilTag { pose: Pose2, tag_id: u16 },
}

/// Noise and thresholds. The defaults suit an FRC swerve robot.
#[derive(Debug, Clone)]
pub struct MergeParams {
    /// Gyro noise, rad/s.
    pub gyro_sigma: f64,
    /// Accelerometer noise when it drives the prediction, m/s².
    pub accel_sigma: f64,
    /// How fast velocity may change unseen when there is no fresh
    /// accelerometer sample, m/s².
    pub accel_walk: f64,
    /// How fast ω may change unseen, rad/s².
    pub omega_walk: f64,
    /// Flow velocity noise, m/s.
    pub flow_sigma: f64,
    /// Yaw noise, degrees.
    pub yaw_sigma_deg: f64,
    /// AprilTag position noise, metres.
    pub tag_sigma_xy: f64,
    /// AprilTag heading noise, degrees.
    pub tag_sigma_deg: f64,
    /// Chi-square gate on a tag's normalised innovation (3 degrees of
    /// freedom); a tag above it is rejected. 16.3 is the 99.9 % point.
    pub tag_gate: f64,
    /// Lever arm from IMU `a` to IMU `b`, metres, for [`Obs::ImuPair`].
    pub lever_arm: Vec3,
    /// Flex (rigid-body residual) above which the accelerometers are not
    /// trusted for that step, m/s².
    pub flex_limit: f32,
    /// Position uncertainty (1σ, metres) under which the pose is `ok`.
    pub ok_pos_sigma: f64,
    /// Heading uncertainty (1σ, degrees) under which the pose is `ok`.
    pub ok_heading_sigma_deg: f64,
    /// The longest step the filter predicts over in one go, seconds; a longer
    /// gap is treated as this long, so a stall cannot blow the state up.
    pub max_dt: f64,
    /// Taking gravity out, the attitude, and when the robot is still.
    pub gravity: GravityParams,
    /// Tell the filter the velocity is zero while the IMU says the robot is
    /// still (a zero-velocity update). Skipped while the flow sensor reports.
    pub zupt: bool,
    /// The zero-velocity update's noise, m/s.
    pub zupt_sigma: f64,
    /// Flow seen within this many seconds counts as reporting, and the
    /// zero-velocity update stands down.
    pub flow_fresh_s: f64,
    /// Nothing has told the filter its velocity (a flow frame, an accepted
    /// tag, a reset or a zero-velocity update) for this long, seconds (2.5):
    /// the velocity is the accelerometer's double-integrated guess alone,
    /// and [`unaided_vel_tau_s`](Self::unaided_vel_tau_s) starts to apply.
    pub unaided_after_s: f64,
    /// While unaided, the velocity decays towards zero with this time
    /// constant, seconds (2.0; 0 or less: no decay), and its magnitude is
    /// held to [`max_speed`](Self::max_speed). The policy: an IMU alone
    /// knows the velocity for a second or two after the last time it was
    /// told it; past that its estimate is mostly integrated error, and an
    /// error left to run moves the pose by metres every second. Decaying
    /// it bounds how far a wrong velocity can carry the pose (to about
    /// `v·τ`), at the price of under-reading a long, steady, unaided drive.
    /// It changes only the estimate, not its uncertainty, which keeps
    /// growing as before.
    pub unaided_vel_tau_s: f64,
    /// The fastest the robot can go, m/s (6.0), enforced while unaided.
    pub max_speed: f64,
}

impl Default for MergeParams {
    fn default() -> Self {
        MergeParams {
            gyro_sigma: 0.02,
            accel_sigma: 0.6,
            accel_walk: 4.0,
            omega_walk: 8.0,
            flow_sigma: 0.05,
            yaw_sigma_deg: 0.5,
            tag_sigma_xy: 0.05,
            tag_sigma_deg: 2.0,
            tag_gate: 16.3,
            lever_arm: Vec3::default(),
            flex_limit: 6.0,
            ok_pos_sigma: 0.3,
            ok_heading_sigma_deg: 5.0,
            max_dt: 0.1,
            gravity: GravityParams::default(),
            zupt: true,
            zupt_sigma: 0.01,
            flow_fresh_s: 0.5,
            unaided_after_s: 2.5,
            unaided_vel_tau_s: 2.0,
            max_speed: 6.0,
        }
    }
}

/// What the filter has seen lately, for the recovery stage and for logs.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Diagnostics {
    /// The filter has had an absolute fix (a tag or a reset).
    pub initialized: bool,
    /// Seconds since the last accepted tag (infinite before the first).
    pub since_tag_s: f64,
    /// Tags accepted so far.
    pub tags_accepted: u32,
    /// Tags rejected by the gate so far.
    pub tags_rejected: u32,
    /// Rejected tags in a row; several in a row usually mean the filter, not
    /// the camera, is wrong.
    pub tags_rejected_in_row: u32,
    /// The last tag's normalised innovation (chi-square, 3 dof).
    pub last_tag_nis: f64,
    /// The last tag that was rejected, if the latest tag was.
    pub last_rejected_tag: Option<Pose2>,
    /// The latest planar acceleration magnitude, gravity taken out, m/s² —
    /// a hit shows here.
    pub accel_mag: f32,
    /// The latest rigid-body residual between the two IMUs, m/s².
    pub flex_mag: f32,
    /// The IMU says the robot is standing still (see [`gravity`]).
    pub still: bool,
    /// The last IMU sample pinned the velocity to zero.
    pub zupt: bool,
    /// The gyro bias being taken out, rad/s (x, y, z).
    pub gyro_bias: [f64; 3],
    /// The tilt the filter keeps, degrees: roll, pitch.
    pub tilt_deg: [f64; 2],
    /// Seconds since anything told the filter its velocity: a flow frame,
    /// an accepted tag, a reset or a zero-velocity update.
    pub since_velocity_fix_s: f64,
    /// Longer than [`MergeParams::unaided_after_s`]: the velocity is being
    /// damped (see [`MergeParams::unaided_vel_tau_s`]).
    pub unaided: bool,
    /// How often the attitude was set again from the accelerometer after
    /// being lost ([`GravityParams::relevel_hold_s`]).
    pub relevels: u32,
}

/// The filter. See the crate docs.
#[derive(Debug, Clone)]
pub struct PoseFuser {
    p: MergeParams,
    x: [f64; N],
    cov: Mat,
    t: f64,
    accel: Option<(f64, [f64; 2])>,
    last_flow_t: Option<f64>,
    last_imu_t: Option<f64>,
    level: Leveler,
    pair: RigidPair,
    diag: Diagnostics,
}

impl Default for PoseFuser {
    fn default() -> Self {
        PoseFuser::new(MergeParams::default())
    }
}

impl PoseFuser {
    /// A filter that knows nothing yet: it reports `ok = false` until a tag
    /// or [`PoseFuser::reset_absolute`] places it on the field.
    pub fn new(p: MergeParams) -> Self {
        let mut cov = [[0.0; N]; N];
        for (i, v) in [100.0, 100.0, std::f64::consts::PI.powi(2), 1.0, 1.0, 1.0].into_iter().enumerate() {
            cov[i][i] = v;
        }
        let pair = RigidPair::new(p.lever_arm);
        PoseFuser {
            p,
            x: [0.0; N],
            cov,
            t: 0.0,
            accel: None,
            last_flow_t: None,
            last_imu_t: None,
            level: Leveler::default(),
            pair,
            diag: Diagnostics {
                since_tag_s: f64::INFINITY,
                since_velocity_fix_s: f64::INFINITY,
                ..Diagnostics::default()
            },
        }
    }

    /// The parameters in use.
    pub fn params(&self) -> &MergeParams {
        &self.p
    }

    /// Advance the filter by `dt` seconds (the time since the previous call),
    /// then apply `obs`, and return the estimate.
    pub fn update(&mut self, dt: f64, obs: Obs) -> FusedPose {
        if dt > 0.0 && dt.is_finite() {
            self.predict(dt.min(self.p.max_dt));
            self.t += dt;
            self.diag.since_tag_s += dt;
            self.diag.since_velocity_fix_s += dt;
            self.damp_unaided(dt.min(self.p.max_dt));
        }
        match obs {
            Obs::Imu(s) => self.imu(s, None),
            Obs::ImuPair { a, b } => {
                let out = self.pair.update(a, b);
                self.diag.flex_mag = out.flex_mag();
                let flexing = out.flex_mag() > self.p.flex_limit;
                self.imu(a, Some((b.ang_vel.z, flexing)));
            }
            Obs::Flow { dx, dy } => self.flow(dx as f64, dy as f64),
            Obs::Yaw { theta_deg } => {
                let yaw = (theta_deg as f64).to_radians();
                if yaw.is_finite() {
                    let r = self.p.yaw_sigma_deg.to_radians().powi(2);
                    let mut h = [[0.0; N]; 1];
                    h[0][TH] = 1.0;
                    self.correct([wrap_rad(yaw - self.x[TH])], h, [[r]]);
                }
            }
            Obs::AprilTag { pose, .. } => self.tag(pose),
        }
        self.estimate()
    }

    /// Place the robot at `pose` and trust it: after a hit, when vision says
    /// where the robot really is and the filter has drifted, this drops what
    /// the filter believed. Velocities are kept; their uncertainty grows.
    pub fn reset_absolute(&mut self, pose: Pose2) {
        if !(pose.x.is_finite() && pose.y.is_finite() && pose.theta_deg.is_finite()) {
            return;
        }
        self.x[X] = pose.x;
        self.x[Y] = pose.y;
        self.x[TH] = wrap_rad(pose.theta_deg.to_radians());
        let keep_v = [self.cov[VX][VX], self.cov[VY][VY], self.cov[W][W]];
        self.cov = [[0.0; N]; N];
        self.cov[X][X] = self.p.tag_sigma_xy.powi(2);
        self.cov[Y][Y] = self.p.tag_sigma_xy.powi(2);
        self.cov[TH][TH] = self.p.tag_sigma_deg.to_radians().powi(2);
        self.cov[VX][VX] = keep_v[0].min(1.0) + 0.05;
        self.cov[VY][VY] = keep_v[1].min(1.0) + 0.05;
        self.cov[W][W] = keep_v[2].min(1.0) + 0.05;
        self.diag.initialized = true;
        self.diag.since_tag_s = 0.0;
        self.diag.since_velocity_fix_s = 0.0;
        self.diag.tags_rejected_in_row = 0;
        self.diag.last_rejected_tag = None;
    }

    /// The current estimate.
    pub fn estimate(&self) -> FusedPose {
        let c = &self.cov;
        let cov = [c[X][X], c[Y][Y], c[TH][TH].to_degrees().to_degrees(), c[VX][VX], c[VY][VY], c[W][W]];
        let ok = self.diag.initialized
            && (cov[0] + cov[1]).sqrt() < self.p.ok_pos_sigma
            && cov[2].sqrt() < self.p.ok_heading_sigma_deg
            && self.x.iter().all(|v| v.is_finite());
        FusedPose {
            pose: Pose2 { x: self.x[X], y: self.x[Y], theta_deg: wrap_rad(self.x[TH]).to_degrees() },
            cov,
            ok,
        }
    }

    /// Field-relative velocity `(vx, vy)` in m/s and ω in rad/s.
    pub fn velocity(&self) -> (f64, f64, f64) {
        (self.x[VX], self.x[VY], self.x[W])
    }

    /// What the filter has seen lately.
    pub fn diagnostics(&self) -> Diagnostics {
        self.diag
    }

    // ---- the filter ------------------------------------------------------

    fn predict(&mut self, dt: f64) {
        let th = self.x[TH];
        let (s, c) = th.sin_cos();
        let now = self.t;
        let fresh = self.accel.filter(|(t, _)| now - t < 0.05).map(|(_, a)| a);
        let (ax, ay) = match fresh {
            Some([bx, by]) => (c * bx - s * by, s * bx + c * by),
            None => (0.0, 0.0),
        };
        let dt2 = 0.5 * dt * dt;

        self.x[X] += self.x[VX] * dt + ax * dt2;
        self.x[Y] += self.x[VY] * dt + ay * dt2;
        self.x[TH] = wrap_rad(th + self.x[W] * dt);
        self.x[VX] += ax * dt;
        self.x[VY] += ay * dt;

        let mut f = identity();
        f[X][VX] = dt;
        f[Y][VY] = dt;
        f[TH][W] = dt;
        // The field-frame acceleration turns with the heading.
        f[X][TH] = -ay * dt2;
        f[Y][TH] = ax * dt2;
        f[VX][TH] = -ay * dt;
        f[VY][TH] = ax * dt;

        let sa = if fresh.is_some() { self.p.accel_sigma } else { self.p.accel_walk };
        let mut q = [[0.0; N]; N];
        let (q11, q12, q22) = (dt.powi(4) / 4.0, dt.powi(3) / 2.0, dt * dt);
        for (pos, vel, sig) in [(X, VX, sa), (Y, VY, sa), (TH, W, self.p.omega_walk)] {
            let k = sig * sig;
            q[pos][pos] = q11 * k;
            q[pos][vel] = q12 * k;
            q[vel][pos] = q12 * k;
            q[vel][vel] = q22 * k;
        }

        self.cov = add(&mul(&mul(&f, &self.cov), &transpose(&f)), &q);
    }

    fn imu(&mut self, s: Sample, other_gyro_z: Option<(f32, bool)>) {
        let since = self.last_imu_t.map_or(0.0, |t0| (self.t - t0).clamp(0.0, self.p.max_dt));
        self.last_imu_t = Some(self.t);
        let v = |v: Vec3| [v.x as f64, v.y as f64, v.z as f64];
        let wz_own = match self.level.update(&self.p.gravity, v(s.ang_vel), v(s.lin_acc), since) {
            Some(lv) => self.imu_levelled(&lv, other_gyro_z.is_some_and(|(_, f)| f)),
            None => {
                // A sample with a bad value: no acceleration, and the gyro's
                // z, if it is good, as it is.
                self.accel = None;
                self.diag.zupt = false;
                s.ang_vel.z as f64 - self.level.bias()[2]
            }
        };
        let (wz, r) = match other_gyro_z {
            // Two gyros on one rigid body read the same ω: average them.
            Some((wb, false)) => ((wz_own + wb as f64) / 2.0, self.p.gyro_sigma.powi(2) / 2.0),
            _ => (wz_own, self.p.gyro_sigma.powi(2)),
        };
        if wz.is_finite() {
            let mut h = [[0.0; N]; 1];
            h[0][W] = 1.0;
            self.correct([wz - self.x[W]], h, [[r]]);
        }
    }

    /// The accelerometer half of an IMU sample: the levelled acceleration
    /// for the next prediction, and the zero-velocity update. Returns the
    /// gyro's z with its bias taken out.
    fn imu_levelled(&mut self, lv: &gravity::Levelled, flexing: bool) -> f64 {
        let [ax, ay] = lv.horiz;
        self.diag.accel_mag = lv.horiz_raw[0].hypot(lv.horiz_raw[1]) as f32;
        self.diag.still = lv.still;
        self.diag.gyro_bias = self.level.bias();
        let (roll, pitch) = self.level.roll_pitch();
        self.diag.tilt_deg = [roll.to_degrees(), pitch.to_degrees()];
        if !flexing {
            self.accel = Some((self.t, [ax, ay]));
        } else {
            self.accel = None;
        }
        // Standing still: the velocity is zero, unless the flow sensor (which
        // measures velocity, and can tell gliding from standing) reports.
        let flow_fresh = self.last_flow_t.is_some_and(|t0| self.t - t0 <= self.p.flow_fresh_s);
        self.diag.zupt = self.p.zupt && lv.still && !flow_fresh;
        if self.diag.zupt {
            let r = self.p.zupt_sigma.powi(2);
            let mut h = [[0.0; N]; 2];
            h[0][VX] = 1.0;
            h[1][VY] = 1.0;
            self.correct([-self.x[VX], -self.x[VY]], h, [[r, 0.0], [0.0, r]]);
            self.diag.since_velocity_fix_s = 0.0;
        }
        self.diag.relevels = self.level.relevels();
        lv.ang_vel[2]
    }

    fn flow(&mut self, dx: f64, dy: f64) {
        let since = self.last_flow_t.map(|t0| self.t - t0);
        self.last_flow_t = Some(self.t);
        let Some(fdt) = since else { return };
        if !(1e-4..=0.25).contains(&fdt) || !dx.is_finite() || !dy.is_finite() {
            return;
        }
        let (bx, by) = (dx / fdt, dy / fdt);
        let (s, c) = self.x[TH].sin_cos();
        let (vx, vy) = (self.x[VX], self.x[VY]);
        // Field velocity seen from the robot: R(θ)ᵀ·v.
        let hx = c * vx + s * vy;
        let hy = -s * vx + c * vy;
        let mut h = [[0.0; N]; 2];
        h[0][TH] = hy;
        h[0][VX] = c;
        h[0][VY] = s;
        h[1][TH] = -hx;
        h[1][VX] = -s;
        h[1][VY] = c;
        let r = self.p.flow_sigma.powi(2);
        self.correct([bx - hx, by - hy], h, [[r, 0.0], [0.0, r]]);
        self.diag.since_velocity_fix_s = 0.0;
    }

    /// The unaided-velocity policy ([`MergeParams::unaided_vel_tau_s`]).
    fn damp_unaided(&mut self, dt: f64) {
        self.diag.unaided = self.diag.since_velocity_fix_s > self.p.unaided_after_s;
        if !self.diag.unaided {
            return;
        }
        if self.p.unaided_vel_tau_s > 0.0 {
            let k = (-dt / self.p.unaided_vel_tau_s).exp();
            self.x[VX] *= k;
            self.x[VY] *= k;
        }
        let v = self.x[VX].hypot(self.x[VY]);
        if self.p.max_speed > 0.0 && v > self.p.max_speed {
            let k = self.p.max_speed / v;
            self.x[VX] *= k;
            self.x[VY] *= k;
        }
    }

    fn tag(&mut self, pose: Pose2) {
        if !(pose.x.is_finite() && pose.y.is_finite() && pose.theta_deg.is_finite()) {
            return;
        }
        if !self.diag.initialized {
            // The first fix places the robot; there is nothing to gate against.
            self.reset_absolute(pose);
            self.diag.tags_accepted += 1;
            return;
        }
        let y = [
            pose.x - self.x[X],
            pose.y - self.x[Y],
            wrap_rad(pose.theta_deg.to_radians() - self.x[TH]),
        ];
        let mut h = [[0.0; N]; 3];
        h[0][X] = 1.0;
        h[1][Y] = 1.0;
        h[2][TH] = 1.0;
        let rxy = self.p.tag_sigma_xy.powi(2);
        let rth = self.p.tag_sigma_deg.to_radians().powi(2);
        let r = [[rxy, 0.0, 0.0], [0.0, rxy, 0.0], [0.0, 0.0, rth]];

        let nis = self.nis(y, &h, r);
        self.diag.last_tag_nis = nis;
        if nis.is_nan() || nis > self.p.tag_gate {
            self.diag.tags_rejected += 1;
            self.diag.tags_rejected_in_row += 1;
            self.diag.last_rejected_tag = Some(pose);
            return;
        }
        self.correct(y, h, r);
        self.diag.tags_accepted += 1;
        self.diag.tags_rejected_in_row = 0;
        self.diag.last_rejected_tag = None;
        self.diag.since_tag_s = 0.0;
        self.diag.since_velocity_fix_s = 0.0;
    }

    /// The innovation's Mahalanobis distance squared, yᵀ S⁻¹ y.
    fn nis<const M: usize>(&self, y: [f64; M], h: &[[f64; N]; M], r: [[f64; M]; M]) -> f64 {
        let s = innovation_cov(&self.cov, h, r);
        match invert(s) {
            Some(si) => {
                let mut d = 0.0;
                for i in 0..M {
                    for j in 0..M {
                        d += y[i] * si[i][j] * y[j];
                    }
                }
                d
            }
            None => f64::INFINITY,
        }
    }

    /// The Kalman correction for innovation `y` (measured − predicted), with
    /// Jacobian `h` and noise `r`, in Joseph form so the covariance stays
    /// symmetric and positive.
    fn correct<const M: usize>(&mut self, y: [f64; M], h: [[f64; N]; M], r: [[f64; M]; M]) {
        let s = innovation_cov(&self.cov, &h, r);
        let Some(si) = invert(s) else { return };
        // K = P Hᵀ S⁻¹  (N×M)
        let mut pht = [[0.0; M]; N];
        for i in 0..N {
            for j in 0..M {
                pht[i][j] = (0..N).map(|k| self.cov[i][k] * h[j][k]).sum();
            }
        }
        let mut k = [[0.0; M]; N];
        for i in 0..N {
            for j in 0..M {
                k[i][j] = (0..M).map(|l| pht[i][l] * si[l][j]).sum();
            }
        }
        for i in 0..N {
            self.x[i] += (0..M).map(|j| k[i][j] * y[j]).sum::<f64>();
        }
        self.x[TH] = wrap_rad(self.x[TH]);

        // P = (I − KH) P (I − KH)ᵀ + K R Kᵀ
        let mut ikh = identity();
        for i in 0..N {
            for j in 0..N {
                ikh[i][j] -= (0..M).map(|l| k[i][l] * h[l][j]).sum::<f64>();
            }
        }
        let mut krk = [[0.0; N]; N];
        for i in 0..N {
            for j in 0..N {
                let mut v = 0.0;
                for a in 0..M {
                    for b in 0..M {
                        v += k[i][a] * r[a][b] * k[j][b];
                    }
                }
                krk[i][j] = v;
            }
        }
        let p = add(&mul(&mul(&ikh, &self.cov), &transpose(&ikh)), &krk);
        // Symmetrise against rounding.
        for i in 0..N {
            for j in 0..N {
                self.cov[i][j] = 0.5 * (p[i][j] + p[j][i]);
            }
        }
    }
}

/// An angle wrapped into (-π, π].
pub fn wrap_rad(a: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    let w = (a + PI).rem_euclid(TAU) - PI;
    if w <= -PI {
        PI
    } else {
        w
    }
}

fn innovation_cov<const M: usize>(p: &Mat, h: &[[f64; N]; M], r: [[f64; M]; M]) -> [[f64; M]; M] {
    let mut s = r;
    for i in 0..M {
        for j in 0..M {
            let mut v = 0.0;
            for a in 0..N {
                for b in 0..N {
                    v += h[i][a] * p[a][b] * h[j][b];
                }
            }
            s[i][j] += v;
        }
    }
    s
}

/// Gauss–Jordan inverse of a small matrix, `None` if singular.
fn invert<const M: usize>(m: [[f64; M]; M]) -> Option<[[f64; M]; M]> {
    let mut a = m;
    let mut inv = [[0.0; M]; M];
    for i in 0..M {
        inv[i][i] = 1.0;
    }
    for col in 0..M {
        let piv = (col..M).max_by(|&i, &j| a[i][col].abs().total_cmp(&a[j][col].abs()))?;
        if a[piv][col].abs() < 1e-15 || !a[piv][col].is_finite() {
            return None;
        }
        a.swap(col, piv);
        inv.swap(col, piv);
        let d = a[col][col];
        for j in 0..M {
            a[col][j] /= d;
            inv[col][j] /= d;
        }
        for i in 0..M {
            if i != col {
                let f = a[i][col];
                for j in 0..M {
                    a[i][j] -= f * a[col][j];
                    inv[i][j] -= f * inv[col][j];
                }
            }
        }
    }
    Some(inv)
}

fn identity() -> Mat {
    let mut m = [[0.0; N]; N];
    for i in 0..N {
        m[i][i] = 1.0;
    }
    m
}

fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut m = [[0.0; N]; N];
    for i in 0..N {
        for j in 0..N {
            m[i][j] = (0..N).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    m
}

fn add(a: &Mat, b: &Mat) -> Mat {
    let mut m = *a;
    for i in 0..N {
        for j in 0..N {
            m[i][j] += b[i][j];
        }
    }
    m
}

fn transpose(a: &Mat) -> Mat {
    let mut m = [[0.0; N]; N];
    for i in 0..N {
        for j in 0..N {
            m[i][j] = a[j][i];
        }
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f64 = 0.01;

    fn pose(x: f64, y: f64, theta_deg: f64) -> Pose2 {
        Pose2 { x, y, theta_deg }
    }

    fn tag(x: f64, y: f64, th: f64) -> Obs {
        Obs::AprilTag { pose: pose(x, y, th), tag_id: 1 }
    }

    fn gyro(wz: f32) -> Obs {
        Obs::Imu(Sample { ang_vel: Vec3::new(0.0, 0.0, wz), lin_acc: Vec3::default() })
    }

    fn placed(x: f64, y: f64, th: f64) -> PoseFuser {
        let mut f = PoseFuser::default();
        f.update(0.0, tag(x, y, th));
        f
    }

    /// Drive with a constant body velocity (m/s) and yaw rate, feeding gyro
    /// and flow at 100 Hz for `secs`.
    fn drive(f: &mut PoseFuser, body_v: (f64, f64), wz: f64, secs: f64) -> FusedPose {
        let mut out = f.estimate();
        f.update(0.0, Obs::Flow { dx: 0.0, dy: 0.0 });
        for _ in 0..(secs / DT).round() as usize {
            f.update(DT / 2.0, gyro(wz as f32));
            out = f.update(DT / 2.0, Obs::Flow { dx: (body_v.0 * DT) as f32, dy: (body_v.1 * DT) as f32 });
        }
        out
    }

    #[test]
    fn unplaced_filter_is_not_ok() {
        let mut f = PoseFuser::default();
        let p = f.update(DT, gyro(0.0));
        assert!(!p.ok);
        assert!(!f.diagnostics().initialized);
    }

    #[test]
    fn first_tag_places_the_robot() {
        let mut f = PoseFuser::default();
        let p = f.update(0.0, tag(3.0, -1.0, 45.0));
        assert!(p.ok);
        assert_eq!((p.pose.x, p.pose.y), (3.0, -1.0));
        assert!((p.pose.theta_deg - 45.0).abs() < 1e-9);
    }

    #[test]
    fn standing_still_stays_put() {
        let mut f = placed(1.0, 1.0, 0.0);
        let p = drive(&mut f, (0.0, 0.0), 0.0, 2.0);
        assert!((p.pose.x - 1.0).abs() < 1e-6 && (p.pose.y - 1.0).abs() < 1e-6, "{p:?}");
        assert!(p.ok);
    }

    #[test]
    fn flow_drives_forward() {
        let mut f = placed(0.0, 0.0, 0.0);
        let p = drive(&mut f, (1.0, 0.0), 0.0, 2.0);
        assert!((p.pose.x - 2.0).abs() < 0.05, "x={}", p.pose.x);
        assert!(p.pose.y.abs() < 0.01, "y={}", p.pose.y);
        let (vx, vy, _) = f.velocity();
        assert!((vx - 1.0).abs() < 0.05 && vy.abs() < 0.05);
    }

    #[test]
    fn flow_is_in_the_robots_frame() {
        // Facing +y (90°): forward in the robot is +y on the field, and the
        // robot's left (+y body) is -x on the field.
        let mut f = placed(0.0, 0.0, 90.0);
        let p = drive(&mut f, (1.0, 0.0), 0.0, 1.0);
        assert!((p.pose.y - 1.0).abs() < 0.05 && p.pose.x.abs() < 0.02, "{p:?}");
        let mut f = placed(0.0, 0.0, 90.0);
        let p = drive(&mut f, (0.0, 1.0), 0.0, 1.0);
        assert!((p.pose.x + 1.0).abs() < 0.05 && p.pose.y.abs() < 0.02, "{p:?}");
    }

    #[test]
    fn swerve_strafes_while_turning() {
        // Spin at 1 rad/s while the field velocity stays +x 1 m/s: the body
        // velocity the flow sees turns the other way.
        let mut f = placed(0.0, 0.0, 0.0);
        f.update(0.0, Obs::Flow { dx: 0.0, dy: 0.0 });
        let mut th: f64 = 0.0;
        let mut p = f.estimate();
        for _ in 0..200 {
            th += DT;
            f.update(DT / 2.0, gyro(1.0));
            let (s, c) = th.sin_cos();
            p = f.update(DT / 2.0, Obs::Flow { dx: (c * DT) as f32, dy: (-s * DT) as f32 });
        }
        assert!((p.pose.x - 2.0).abs() < 0.1, "x={}", p.pose.x);
        assert!(p.pose.y.abs() < 0.1, "y={}", p.pose.y);
        assert!((p.pose.theta_deg - 2.0f64.to_degrees()).abs() < 2.0, "θ={}", p.pose.theta_deg);
    }

    #[test]
    fn gyro_integrates_heading() {
        let mut f = placed(0.0, 0.0, 0.0);
        let p = drive(&mut f, (0.0, 0.0), 1.0, 1.0);
        assert!((p.pose.theta_deg - 57.2958).abs() < 1.5, "θ={}", p.pose.theta_deg);
    }

    #[test]
    fn heading_wraps_through_180() {
        let mut f = placed(0.0, 0.0, 170.0);
        let p = drive(&mut f, (0.0, 0.0), 0.5, 1.0); // +28.6° → -161.4°
        assert!((p.pose.theta_deg + 161.35).abs() < 1.5, "θ={}", p.pose.theta_deg);
        // A tag at 179° against the filter at -179° is a 2° difference, not 358°.
        let mut f = placed(0.0, 0.0, -179.0);
        f.update(DT, tag(0.0, 0.0, 179.0));
        assert_eq!(f.diagnostics().tags_rejected, 0);
        assert!(f.estimate().pose.theta_deg.abs() > 178.0);
    }

    #[test]
    fn tags_pull_drift_back() {
        let mut f = placed(0.0, 0.0, 0.0);
        // Flow over-reads by 10 %: after 2 s the filter thinks 2.2 m.
        let p = drive(&mut f, (1.1, 0.0), 0.0, 2.0);
        assert!(p.pose.x > 2.1);
        // The robot stops (flow reads zero) and tags say 2.0 m; within the
        // gate, so they pull the estimate back.
        // Its own estimate is about as tight as one tag (5 cm), so one tag
        // goes halfway; twenty agreeing tags leave about 1 cm.
        let mut p = p;
        let first = f.update(DT, tag(2.0, 0.0, 0.0));
        assert!(first.pose.x < 2.15 && first.pose.x > 2.0, "x={}", first.pose.x);
        for _ in 0..20 {
            f.update(DT / 2.0, Obs::Flow { dx: 0.0, dy: 0.0 });
            p = f.update(DT / 2.0, tag(2.0, 0.0, 0.0));
        }
        assert_eq!(f.diagnostics().tags_rejected, 0, "nis={}", f.diagnostics().last_tag_nis);
        assert!((p.pose.x - 2.0).abs() < 0.02, "x={}", p.pose.x);
    }

    #[test]
    fn wild_tag_is_rejected() {
        let mut f = placed(1.0, 1.0, 0.0);
        drive(&mut f, (0.0, 0.0), 0.0, 0.5);
        let p = f.update(DT, tag(8.0, 4.0, 0.0));
        let d = f.diagnostics();
        assert_eq!((d.tags_rejected, d.tags_rejected_in_row), (1, 1));
        assert_eq!(d.last_rejected_tag, Some(pose(8.0, 4.0, 0.0)));
        assert!((p.pose.x - 1.0).abs() < 0.01, "a rejected tag moved the pose: {p:?}");
    }

    #[test]
    fn reset_absolute_snaps_and_tightens() {
        let mut f = placed(0.0, 0.0, 0.0);
        drive(&mut f, (1.0, 0.0), 0.0, 1.0);
        f.update(DT, tag(5.0, 5.0, 90.0)); // rejected: the filter thinks (1, 0)
        assert_eq!(f.diagnostics().tags_rejected, 1);
        f.reset_absolute(pose(5.0, 5.0, 90.0));
        let p = f.estimate();
        assert_eq!((p.pose.x, p.pose.y), (5.0, 5.0));
        assert!(p.ok && p.pos_sigma() < 0.1);
        assert_eq!(f.diagnostics().tags_rejected_in_row, 0);
    }

    #[test]
    fn uncertainty_grows_without_measurements() {
        let mut f = placed(0.0, 0.0, 0.0);
        let s0 = f.estimate().pos_sigma();
        // Only the gyro, no flow, no tags: position is dead-reckoned from a
        // velocity nobody measures, so it must stop being ok.
        let mut p = f.estimate();
        for _ in 0..300 {
            p = f.update(DT, gyro(0.0));
        }
        assert!(p.pos_sigma() > s0 * 5.0, "{} vs {}", p.pos_sigma(), s0);
        assert!(!p.ok);
    }

    #[test]
    fn yaw_corrects_heading() {
        let mut f = placed(0.0, 0.0, 0.0);
        for _ in 0..50 {
            f.update(DT, Obs::Yaw { theta_deg: 30.0 });
        }
        assert!((f.estimate().pose.theta_deg - 30.0).abs() < 1.0);
    }

    #[test]
    fn imu_pair_averages_gyros_and_flags_flex() {
        let p = MergeParams { lever_arm: Vec3::new(0.4, 0.0, 0.0), ..MergeParams::default() };
        let mut f = PoseFuser::new(p);
        f.update(0.0, tag(0.0, 0.0, 0.0));
        // Rigid: b sees the centripetal -ω²r = -3.6 m/s² at 3 rad/s.
        let a = Sample { ang_vel: Vec3::new(0.0, 0.0, 3.0), lin_acc: Vec3::default() };
        let b = Sample { ang_vel: Vec3::new(0.0, 0.0, 3.0), lin_acc: Vec3::new(-3.6, 0.0, 0.0) };
        f.update(DT, Obs::ImuPair { a, b });
        assert!(f.diagnostics().flex_mag < 0.1);
        // A hit: b jolts 20 m/s² that rotation cannot explain.
        let hit = Sample { lin_acc: Vec3::new(-3.6, 20.0, 0.0), ..b };
        f.update(DT, Obs::ImuPair { a, b: hit });
        assert!(f.diagnostics().flex_mag > 19.0);
        let (_, _, w) = f.velocity();
        assert!((w - 3.0).abs() < 0.3, "ω={w}");
    }

    #[test]
    fn accelerometer_drives_velocity_between_corrections() {
        let mut f = placed(0.0, 0.0, 0.0);
        // 2 m/s² forward for 0.5 s, gyro only: v ≈ 1 m/s, x ≈ 0.25 m.
        for _ in 0..50 {
            f.update(DT, Obs::Imu(Sample { ang_vel: Vec3::default(), lin_acc: Vec3::new(2.0, 0.0, 0.0) }));
        }
        let (vx, _, _) = f.velocity();
        assert!((vx - 1.0).abs() < 0.05, "vx={vx}");
        assert!((f.estimate().pose.x - 0.25).abs() < 0.03, "x={}", f.estimate().pose.x);
        assert!((f.diagnostics().accel_mag - 2.0).abs() < 1e-6);
    }

    #[test]
    fn bad_inputs_do_not_poison_the_state() {
        let mut f = placed(1.0, 2.0, 3.0);
        f.update(DT, Obs::Flow { dx: f32::NAN, dy: 0.0 });
        f.update(DT, gyro(f32::NAN));
        f.update(DT, Obs::Yaw { theta_deg: f32::INFINITY });
        f.update(DT, Obs::AprilTag { pose: pose(f64::NAN, 0.0, 0.0), tag_id: 2 });
        f.reset_absolute(pose(0.0, f64::NAN, 0.0));
        f.update(-1.0, gyro(0.0));
        f.update(f64::INFINITY, gyro(0.0));
        let p = f.estimate();
        assert!(p.pose.x.is_finite() && p.pose.y.is_finite() && p.pose.theta_deg.is_finite());
        assert!((p.pose.x - 1.0).abs() < 0.01 && (p.pose.y - 2.0).abs() < 0.01);
    }

    #[test]
    fn covariance_stays_symmetric_and_positive() {
        let mut f = placed(0.0, 0.0, 0.0);
        drive(&mut f, (1.0, 0.5), 0.7, 3.0);
        f.update(DT, tag(1.0, 1.0, 10.0));
        for i in 0..N {
            assert!(f.cov[i][i] > 0.0);
            for j in 0..N {
                assert!((f.cov[i][j] - f.cov[j][i]).abs() < 1e-12);
            }
        }
    }

    // ---- gravity and standing still (1.8.4) --------------------------------

    use crate::gravity::tests::{specific_force, Noise, HZ};

    /// The 1.8.3 board's gyro bias at rest, rad/s.
    const BIAS: [f64; 3] = [0.021, -0.065, 0.004];

    /// One IMU sample of a board tilted by `roll`, `pitch` (degrees),
    /// accelerating by `acc` (level frame, m/s²) and turning at `wz` rad/s,
    /// with the gyro's bias and a little noise.
    fn imu_sample(n: &mut Noise, roll: f64, pitch: f64, acc: [f64; 2], wz: f64) -> Obs {
        let f = specific_force(roll.to_radians(), pitch.to_radians(), acc, 9.81);
        let g = [BIAS[0], BIAS[1], BIAS[2] + wz];
        let v = |a: [f64; 3], amp: f64, n: &mut Noise| {
            Vec3::new((a[0] + n.next(amp)) as f32, (a[1] + n.next(amp)) as f32, (a[2] + n.next(amp)) as f32)
        };
        Obs::Imu(Sample { ang_vel: v(g, 0.002, n), lin_acc: v(f, 0.02, n) })
    }

    /// Feed `secs` of samples at 416 Hz; returns the last estimate.
    fn feed(f: &mut PoseFuser, n: &mut Noise, secs: f64, acc: [f64; 2]) -> FusedPose {
        let mut out = f.estimate();
        for _ in 0..(secs * HZ).round() as usize {
            out = f.update(1.0 / HZ, imu_sample(n, 4.0, 2.0, acc, 0.0));
        }
        out
    }

    #[test]
    fn a_tilted_board_at_rest_stays_put_for_a_minute() {
        // What catalyst-demo does: only the IMU, never placed. Before 1.8.4
        // this ran off at 0.39·t² metres (1400 m after a minute).
        let mut f = PoseFuser::default();
        let mut n = Noise::new(7);
        let p = feed(&mut f, &mut n, 60.0, [0.0, 0.0]);
        assert!(p.pose.x.hypot(p.pose.y) < 0.02, "drifted to {p:?}");
        let (vx, vy, w) = f.velocity();
        assert!(vx.hypot(vy) < 0.005 && w.abs() < 0.005, "v=({vx}, {vy}) ω={w}");
        // The heading drifts only while the bias is being learnt (the
        // unlearnt 0.004 rad/s would have been 13.8° in a minute).
        assert!(p.pose.theta_deg.abs() < 1.0, "θ={}", p.pose.theta_deg);
        let d = f.diagnostics();
        assert!(d.still && d.zupt, "{d:?}");
        assert!((d.tilt_deg[0] - 4.0).abs() < 0.2 && (d.tilt_deg[1] - 2.0).abs() < 0.2, "{d:?}");
        for i in 0..3 {
            assert!((d.gyro_bias[i] - BIAS[i]).abs() < 0.001, "{:?}", d.gyro_bias);
        }
        // Dead reckoning is never a fix.
        assert!(!p.ok && !d.initialized);
    }

    #[test]
    fn acceleration_on_a_tilted_board_still_integrates() {
        let mut f = PoseFuser::default();
        let mut n = Noise::new(11);
        feed(&mut f, &mut n, 5.0, [0.0, 0.0]);
        let (x0, y0) = (f.estimate().pose.x, f.estimate().pose.y);
        // 1 m/s² forward for 1 s: 1 m/s, 0.5 m.
        let p = feed(&mut f, &mut n, 1.0, [1.0, 0.0]);
        let (vx, vy, _) = f.velocity();
        assert!((vx - 1.0).abs() < 0.05 && vy.abs() < 0.05, "v=({vx}, {vy})");
        assert!((p.pose.x - x0 - 0.5).abs() < 0.05 && (p.pose.y - y0).abs() < 0.03, "{p:?}");
        // And the same back to a stop: 1 m in all, standing again.
        feed(&mut f, &mut n, 1.0, [-1.0, 0.0]);
        let p = feed(&mut f, &mut n, 2.0, [0.0, 0.0]);
        assert!((p.pose.x - x0 - 1.0).abs() < 0.1 && (p.pose.y - y0).abs() < 0.05, "{p:?}");
        assert!(f.velocity().0.abs() < 0.01);
        // Sideways, too (left is +y).
        let p0 = f.estimate().pose;
        feed(&mut f, &mut n, 1.0, [0.0, 2.0]);
        let (vx, vy, _) = f.velocity();
        assert!(vx.abs() < 0.1 && (vy - 2.0).abs() < 0.1, "v=({vx}, {vy})");
        assert!((f.estimate().pose.y - p0.y - 1.0).abs() < 0.1);
    }

    #[test]
    fn zero_velocity_update_engages_at_rest_and_releases_on_motion() {
        let mut f = PoseFuser::default();
        let mut n = Noise::new(3);
        // Not before the quiet has held for 0.25 s.
        feed(&mut f, &mut n, 0.2, [0.0, 0.0]);
        assert!(!f.diagnostics().still);
        feed(&mut f, &mut n, 0.1, [0.0, 0.0]);
        assert!(f.diagnostics().still && f.diagnostics().zupt);
        // The first sample of a push releases it.
        f.update(1.0 / HZ, imu_sample(&mut n, 4.0, 2.0, [1.5, 0.0], 0.0));
        assert!(!f.diagnostics().still && !f.diagnostics().zupt);
        // So does turning, even without acceleration.
        feed(&mut f, &mut n, 1.0, [0.0, 0.0]);
        assert!(f.diagnostics().still);
        f.update(1.0 / HZ, imu_sample(&mut n, 4.0, 2.0, [0.0, 0.0], 0.3));
        assert!(!f.diagnostics().still);
        // Back at rest it engages again.
        feed(&mut f, &mut n, 0.5, [0.0, 0.0]);
        assert!(f.diagnostics().zupt);
        // While the flow sensor reports, flow owns the velocity: still, but
        // no zero-velocity update.
        f.update(1.0 / HZ, Obs::Flow { dx: 0.0, dy: 0.0 });
        f.update(1.0 / HZ, imu_sample(&mut n, 4.0, 2.0, [0.0, 0.0], 0.0));
        let d = f.diagnostics();
        assert!(d.still && !d.zupt, "{d:?}");
        // And it can be switched off.
        let mut f = PoseFuser::new(MergeParams { zupt: false, ..MergeParams::default() });
        feed(&mut f, &mut n, 1.0, [0.0, 0.0]);
        assert!(f.diagnostics().still && !f.diagnostics().zupt);
    }

    // ---- a real pick-up, carry and put-down (1.8.5) ------------------------

    /// A board picked up, carried, turned and set down again, as the
    /// LSM6DS3TR-C on the Arc would see it: 416 Hz, the driver's default
    /// ranges (±2 g, ±245 °/s, so a quick turn and the bump of being put
    /// down clip), the 1.8.3 board's gyro bias, noise at the datasheet's
    /// densities (accel 90 µg/√Hz, gyro 4 mdps/√Hz, ~200 Hz bandwidth) and a
    /// small accelerometer offset. The attitude is written as yaw, pitch and
    /// roll over time; the gyro reads the body rate that attitude implies and
    /// the accelerometer `Rᵀ(a + g ẑ)`, so the two always agree.
    mod pickup {
        use super::*;

        pub const G: f64 = 9.81;
        pub const ACC_RANGE: f64 = 2.0 * 9.80665;
        pub const GYRO_RANGE: f64 = 245.0 * std::f64::consts::PI / 180.0;

        type M3 = [[f64; 3]; 3];

        fn rot(yaw: f64, pitch: f64, roll: f64) -> M3 {
            let (sy, cy) = yaw.sin_cos();
            let (sp, cp) = pitch.sin_cos();
            let (sr, cr) = roll.sin_cos();
            // Rz(yaw)·Ry(pitch)·Rx(roll): body to world.
            [
                [cy * cp, cy * sp * sr - sy * cr, cy * sp * cr + sy * sr],
                [sy * cp, sy * sp * sr + cy * cr, sy * sp * cr - cy * sr],
                [-sp, cp * sr, cp * cr],
            ]
        }

        fn mul_t(a: &M3, b: &M3) -> M3 {
            // aᵀ·b
            let mut m = [[0.0; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    m[i][j] = (0..3).map(|k| a[k][i] * b[k][j]).sum();
                }
            }
            m
        }

        /// 0 → 1 between `t0` and `t1`, minimum-jerk.
        pub fn step(t: f64, t0: f64, t1: f64) -> f64 {
            let u = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
            u * u * u * (10.0 - 15.0 * u + 6.0 * u * u)
        }

        /// A bump 0 → 1 → 0 between `t0` and `t1`.
        pub fn bump(t: f64, t0: f64, t1: f64) -> f64 {
            let u = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
            (std::f64::consts::PI * u).sin().powi(2)
        }

        /// A motion: attitude (yaw, pitch, roll) and position (world, m)
        /// as functions of time.
        pub trait Motion {
            fn attitude(&self, t: f64) -> [f64; 3];
            fn position(&self, t: f64) -> [f64; 3];
            /// A knock at time t (world, m/s², added to the acceleration).
            fn knock(&self, _t: f64) -> [f64; 3] {
                [0.0; 3]
            }
        }

        /// The true body rate and specific force at `t`.
        pub fn truth(m: &dyn Motion, t: f64) -> ([f64; 3], [f64; 3]) {
            let h = 1e-4;
            let r = |t: f64| {
                let [y, p, ro] = m.attitude(t);
                rot(y, p, ro)
            };
            let (r0, rm, rp) = (r(t), r(t - h), r(t + h));
            let mut d = [[0.0; 3]; 3];
            for i in 0..3 {
                for j in 0..3 {
                    d[i][j] = (rp[i][j] - rm[i][j]) / (2.0 * h);
                }
            }
            let w = mul_t(&r0, &d); // [ω]×
            let omega = [(w[2][1] - w[1][2]) / 2.0, (w[0][2] - w[2][0]) / 2.0, (w[1][0] - w[0][1]) / 2.0];
            let p = |t: f64| m.position(t);
            let (p0, pm, pp) = (p(t), p(t - 1e-3), p(t + 1e-3));
            let k = m.knock(t);
            let a: Vec<f64> = (0..3).map(|i| (pp[i] - 2.0 * p0[i] + pm[i]) / 1e-6 + k[i]).collect();
            let aw = [a[0], a[1], a[2] + G];
            let f = [
                r0[0][0] * aw[0] + r0[1][0] * aw[1] + r0[2][0] * aw[2],
                r0[0][1] * aw[0] + r0[1][1] * aw[1] + r0[2][1] * aw[2],
                r0[0][2] * aw[0] + r0[1][2] * aw[1] + r0[2][2] * aw[2],
            ];
            (omega, f)
        }

        /// A Gaussian-ish sample (sum of uniforms) with standard deviation `sd`.
        pub fn gauss(n: &mut Noise, sd: f64) -> f64 {
            // Twelve uniforms in ±1 have variance 12/3 = 4.
            (0..12).map(|_| n.next(1.0)).sum::<f64>() / 2.0 * sd
        }

        /// What the chip reports for the truth at `t`.
        pub fn sensed(m: &dyn Motion, t: f64, n: &mut Noise) -> Sample {
            let (w, f) = truth(m, t);
            let bw = 200f64.sqrt();
            let (sa, sg) = (90e-6 * 9.80665 * bw, (4e-3f64).to_radians() * bw);
            let offset = [0.04, -0.03, 0.12];
            let g: Vec<f32> =
                (0..3).map(|i| (w[i] + BIAS[i] + gauss(n, sg)).clamp(-GYRO_RANGE, GYRO_RANGE) as f32).collect();
            let a: Vec<f32> =
                (0..3).map(|i| (f[i] + offset[i] + gauss(n, sa)).clamp(-ACC_RANGE, ACC_RANGE) as f32).collect();
            Sample { ang_vel: Vec3::new(g[0], g[1], g[2]), lin_acc: Vec3::new(a[0], a[1], a[2]) }
        }

        /// Picked up at 6 s, carried 0.6 m while being turned 90° and
        /// tipped 35°, with two quick wrist turns past 245 °/s (a yaw flick,
        /// and a 45° roll snapped over in 0.12 s and eased back in 0.8 s, so
        /// what the clipped gyro loses on the way out is not given back on
        /// the way in), and set down at 9 s with a knock, on a desk tilted a
        /// little differently.
        pub struct PickUp;

        pub const UP: f64 = 6.0;
        pub const DOWN: f64 = 9.0;

        impl Motion for PickUp {
            fn attitude(&self, t: f64) -> [f64; 3] {
                let yaw = 90f64.to_radians() * step(t, 6.3, 8.6)
                    // a flick: ±25° in 0.2 s, ~400 °/s at its peak
                    + 25f64.to_radians() * bump(t, 7.2, 7.4);
                let desk = (1.0 - step(t, 6.0, 9.0), step(t, 6.0, 9.0));
                let pitch = 1.5f64.to_radians() * desk.0 - 0.8f64.to_radians() * desk.1
                    + 35f64.to_radians() * bump(t, 6.4, 8.6);
                let roll = 1.0f64.to_radians() * desk.0 + 2.0f64.to_radians() * desk.1
                    - 20f64.to_radians() * bump(t, 6.8, 8.2)
                    + 45f64.to_radians() * (step(t, 7.6, 7.72) - step(t, 7.75, 8.55));
                [yaw, pitch, roll]
            }
            fn position(&self, t: f64) -> [f64; 3] {
                // Hand tremor while carried: 8 Hz, a few millimetres.
                let held = bump(t, UP, DOWN).sqrt();
                let tremor = 0.003 * held * (2.0 * std::f64::consts::PI * 8.0 * t).sin();
                [0.6 * step(t, UP, DOWN) + tremor, 0.2 * bump(t, UP, DOWN), 0.25 * bump(t, UP, DOWN) + tremor]
            }
            fn knock(&self, t: f64) -> [f64; 3] {
                // Set down: 30 m/s² up for 8 ms, past the ±2 g range.
                if (DOWN..DOWN + 0.008).contains(&t) {
                    [3.0, -2.0, 30.0]
                } else {
                    [0.0; 3]
                }
            }
        }

        /// Feed the motion from `t0` to `t1` at 416 Hz; calls `each` with
        /// the time and the fuser after every sample.
        pub fn run(
            f: &mut PoseFuser,
            m: &dyn Motion,
            n: &mut Noise,
            t0: f64,
            t1: f64,
            mut each: impl FnMut(f64, &PoseFuser),
        ) {
            let steps = ((t1 - t0) * HZ).round() as usize;
            for k in 0..steps {
                let t = t0 + k as f64 / HZ;
                f.update(1.0 / HZ, Obs::Imu(sensed(m, t, n)));
                each(t, f);
            }
        }
    }

    #[test]
    fn the_simulated_board_matches_the_chip() {
        use pickup::*;
        // At rest the gyro reads the bias, the accelerometer about +g.
        let (w, f) = truth(&PickUp, 1.0);
        assert!(w.iter().all(|v| v.abs() < 1e-6), "{w:?}");
        assert!((f[2] - G).abs() < 0.01);
        // The flick goes past the gyro's range, the knock past the
        // accelerometer's: the real chip clips both.
        let peak = (0..2000).map(|k| truth(&PickUp, 6.0 + k as f64 * 0.0015).0[2].abs()).fold(0.0, f64::max);
        assert!(peak > GYRO_RANGE, "{peak}");
        let knock = truth(&PickUp, DOWN + 0.004).1;
        assert!(knock[2] > ACC_RANGE, "{knock:?}");
    }

    /// Batch 7: on the board, after being moved and set back down, the demo
    /// read vx = −7.76, vy = 5.43 m/s with ω = 0.01 rad/s, and stayed there:
    /// the zero-velocity update never came back. Set down, the velocity
    /// must be zero again within about half a second and the pose must stay
    /// put after that.
    #[test]
    fn set_down_after_being_carried_the_velocity_returns_to_zero() {
        use pickup::*;
        let mut f = PoseFuser::default();
        let mut n = Noise::new(2024);
        let mut worst_carry = 0.0f64;
        run(&mut f, &PickUp, &mut n, 0.0, DOWN, |_, f| {
            let (vx, vy, _) = f.velocity();
            worst_carry = worst_carry.max(vx.hypot(vy));
        });
        assert!(f.diagnostics().since_velocity_fix_s < 3.5);
        let mut zero_at = None;
        run(&mut f, &PickUp, &mut n, DOWN, DOWN + 0.6, |t, f| {
            let (vx, vy, _) = f.velocity();
            if zero_at.is_none() && vx.hypot(vy) < 0.05 && f.diagnostics().zupt {
                zero_at = Some(t - DOWN);
            }
        });
        let d = f.diagnostics();
        assert!(zero_at.is_some(), "still moving 0.6 s after being set down: v={:?} {d:?}", f.velocity());
        assert!(d.still && d.zupt, "{d:?}");
        eprintln!("set down: zero velocity after {zero_at:?} s, {} re-levels", d.relevels);
        // And it stays put.
        let p0 = f.estimate().pose;
        run(&mut f, &PickUp, &mut n, DOWN + 0.6, DOWN + 20.6, |_, _| {});
        let p1 = f.estimate().pose;
        let (vx, vy, _) = f.velocity();
        assert!(vx.hypot(vy) < 0.01, "v=({vx}, {vy})");
        assert!((p1.x - p0.x).hypot(p1.y - p0.y) < 0.02, "{p0:?} → {p1:?}");
        // The attitude is right again: the desk's 2° roll, −0.8° pitch
        // (to within the accelerometer's offset, ~0.7°).
        let tilt = f.diagnostics().tilt_deg;
        assert!((tilt[0] - 2.0).abs() < 1.0 && (tilt[1] + 0.8).abs() < 1.0, "{tilt:?}");
        // Dead reckoning: never ok, whatever the σ.
        assert!(!f.estimate().ok);
        assert!(worst_carry.is_finite());
    }

    /// The same carry with 1.8.4's rest test (a 1 s mean, no re-levelling,
    /// no unaided policy): what the board showed in batch 7.
    #[test]
    fn with_the_1_8_4_rest_test_the_velocity_stays_large() {
        use pickup::*;
        let old = MergeParams {
            gravity: GravityParams { still_mean_tau_s: 1.0, relevel_hold_s: f64::INFINITY, ..GravityParams::default() },
            unaided_after_s: f64::INFINITY,
            ..MergeParams::default()
        };
        let mut f = PoseFuser::new(old);
        let mut n = Noise::new(2024);
        let mut first_still = None;
        run(&mut f, &PickUp, &mut n, 0.0, DOWN + 5.0, |t, f| {
            if t > DOWN && first_still.is_none() && f.diagnostics().zupt {
                first_still = Some(t - DOWN);
            }
        });
        let (vx, vy, _) = f.velocity();
        eprintln!("1.8.4 rules: first ZUPT after set-down {first_still:?}, v=({vx:.2}, {vy:.2}) {:?}", f.diagnostics());
        assert!(first_still.is_none_or(|s| s > 0.6), "{first_still:?}");
    }

    /// The same carry with nothing ever saying the board stopped (ZUPT off):
    /// the unaided-velocity policy still keeps a wrong velocity from
    /// carrying the pose off at metres per second.
    #[test]
    fn an_unaided_velocity_decays_instead_of_running_on() {
        let mut f = PoseFuser::new(MergeParams { zupt: false, ..MergeParams::default() });
        f.update(0.0, tag(0.0, 0.0, 0.0));
        // Something put 9.5 m/s into the velocity (the batch-7 reading;
        // here a flow sensor that then goes quiet).
        drive(&mut f, (-9.5, 0.0), 0.0, 0.5);
        let (vx, _, _) = f.velocity();
        assert!(vx < -9.0, "{vx}");
        let x0 = f.estimate().pose.x;
        for _ in 0..3000 {
            f.update(DT, gyro(0.0));
        }
        let d = f.diagnostics();
        assert!(d.unaided, "{d:?}");
        let (vx, vy, _) = f.velocity();
        assert!(vx.hypot(vy) < 0.01, "v=({vx}, {vy})");
        // 9.5 m/s for the 2.5 s before the policy starts, then at most
        // 6 m/s decaying with τ = 2 s: about 36 m, where 1.8.4 went on at
        // 9.5 m/s (285 m in these 30 s).
        let moved = (f.estimate().pose.x - x0).abs();
        assert!(moved < 40.0, "{moved}");
        // A flow frame is a velocity fix: no damping right after it (the
        // first frame after a long gap only restarts the flow clock).
        f.update(DT, Obs::Flow { dx: 0.0, dy: 0.0 });
        f.update(DT, Obs::Flow { dx: 0.01, dy: 0.0 });
        f.update(DT, gyro(0.0));
        assert!(!f.diagnostics().unaided);
    }

    #[test]
    fn wrap_rad_range() {
        use std::f64::consts::PI;
        assert!((wrap_rad(3.0 * PI) - PI).abs() < 1e-12);
        assert!((wrap_rad(-PI) - PI).abs() < 1e-12);
        assert!((wrap_rad(0.5) - 0.5).abs() < 1e-12);
        assert!((wrap_rad(-7.0) - (-7.0 + 2.0 * PI)).abs() < 1e-12);
    }

    #[test]
    fn invert_small_matrices() {
        let m = [[4.0, 7.0], [2.0, 6.0]];
        let i = invert(m).unwrap();
        assert!((i[0][0] - 0.6).abs() < 1e-12 && (i[0][1] + 0.7).abs() < 1e-12);
        assert!(invert([[1.0, 2.0], [2.0, 4.0]]).is_none());
    }
}
