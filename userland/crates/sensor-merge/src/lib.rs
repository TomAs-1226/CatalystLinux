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
            diag: Diagnostics { since_tag_s: f64::INFINITY, ..Diagnostics::default() },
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
        }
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
