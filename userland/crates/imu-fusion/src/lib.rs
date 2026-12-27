//! # imu-fusion
//!
//! Rigid-body fusion for two (or more) IMUs mounted on one robot, for the
//! Catalyst Arc. The board carries an LSM6DS3TR-C; a CTRE Pigeon 2 (or any
//! gyro) is elsewhere on the machine. When the two mount poses are known, the
//! difference between what each IMU measures is not noise: it is the
//! **relative motion** between their mount points, and the degree to which the
//! pair violates the rigid-body assumption is a measure of **flex / play** in
//! the structure between them.
//!
//! Everything here is pure geometry and linear algebra over `f32` — no
//! hardware, no I/O — so it compiles and tests anywhere, and plugs into
//! whatever transport feeds it samples (NetworkTables from the Pigeon, IIO
//! sysfs for the LSM6DS3, socketcan, or rpmsg).
//!
//! ## The core idea
//!
//! For a perfectly rigid body spinning at angular velocity ω, a point at
//! position `r` (relative to the center of rotation) moves at
//!
//! ```text
//! v = ω × r
//! ```
//!
//! Two IMUs at positions `p_a` and `p_b` therefore see the same ω but
//! different linear accelerations, related by
//!
//! ```text
//! a_b = a_a + dω/dt × r + ω × (ω × r)
//! ```
//!
//! where `r = p_b - p_a` is the known lever arm. [`RigidPair`] takes the two
//! samples plus `r` and returns the residual after removing the rigid-body
//! prediction — the part that is *not* explained by rotation of a solid body.
//! A large residual means the structure between the two mounts is flexing.
//!
//! # Example
//!
//! ```no_run
//! use imu_fusion::{RigidPair, Vec3, Sample};
//!
//! // Pigeon (a) and LSM6DS3 (b), 0.4 m apart along the robot's X axis.
//! let mut pair = RigidPair::new(Vec3::new(0.4, 0.0, 0.0));
//!
//! let a = Sample {
//!     ang_vel: Vec3::new(0.0, 0.0, 3.0),      // rad/s about Z
//!     lin_acc: Vec3::new(0.0, 0.0, 0.0),
//! };
//! let b = Sample {
//!     ang_vel: Vec3::new(0.0, 0.0, 3.0),
//!     lin_acc: Vec3::new(-3.6, 0.0, 0.0),     // ω×(ω×r) ≈ -3.6 along X
//! };
//! let out = pair.update(a, b);
//! // out.relative_accel ≈ 0 → rigid, no flex.
//! assert!(out.flex_mag() < 0.5);
//! ```

#![forbid(unsafe_code)]
#![allow(clippy::needless_range_loop)]

use std::ops::{Add, Sub};

/// A 3-vector of `f32`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Vec3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl Vec3 {
    pub const fn new(x: f32, y: f32, z: f32) -> Self {
        Vec3 { x, y, z }
    }

    pub fn dot(self, o: Vec3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }

    pub fn cross(self, o: Vec3) -> Vec3 {
        Vec3 {
            x: self.y * o.z - self.z * o.y,
            y: self.z * o.x - self.x * o.z,
            z: self.x * o.y - self.y * o.x,
        }
    }

    pub fn mag(self) -> f32 {
        self.dot(self).sqrt()
    }

    pub fn scaled(self, k: f32) -> Vec3 {
        Vec3 { x: self.x * k, y: self.y * k, z: self.z * k }
    }
}

impl Add for Vec3 {
    type Output = Vec3;
    fn add(self, o: Vec3) -> Vec3 {
        Vec3 { x: self.x + o.x, y: self.y + o.y, z: self.z + o.z }
    }
}

impl Sub for Vec3 {
    type Output = Vec3;
    fn sub(self, o: Vec3) -> Vec3 {
        Vec3 { x: self.x - o.x, y: self.y - o.y, z: self.z - o.z }
    }
}

/// One IMU's sample, in a common body frame (both IMUs must be expressed in
/// the same frame — apply each mount's rotation first).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Sample {
    /// Angular velocity, rad/s.
    pub ang_vel: Vec3,
    /// Linear acceleration, m/s².
    pub lin_acc: Vec3,
}

/// The fused output for one update.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct PairOutput {
    /// Linear acceleration of `b` relative to `a`, after removing the
    /// rigid-body prediction (m/s²). Zero when the pair is perfectly rigid.
    pub relative_accel: Vec3,
    /// Angular velocity of `b` relative to `a` (rad/s). Zero when rigid.
    pub relative_ang_vel: Vec3,
    /// The predicted centripetal + tangential acceleration at `b` from `a`'s
    /// rotation (m/s²) — the "ω×r" terms.
    pub rotation_accel: Vec3,
}

impl PairOutput {
    /// Magnitude of the flex (the part not explained by rigid rotation).
    pub fn flex_mag(&self) -> f32 {
        self.relative_accel.mag()
    }
}

/// A pair of IMUs with a known lever arm `r = p_b - p_a` (in meters, in the
/// shared body frame). See the crate docs for the math.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RigidPair {
    /// Lever arm from IMU `a` to IMU `b`, meters.
    pub r: Vec3,
    /// Previous sample from `a`, for a finite-difference of its angular
    /// velocity (the `dω/dt × r` tangential term). `None` on the first call.
    prev_a: Option<Sample>,
    /// The update period used for the derivative, seconds.
    pub dt: f32,
}

impl RigidPair {
    pub fn new(r: Vec3) -> Self {
        RigidPair { r, prev_a: None, dt: 0.01 }
    }

    /// Feed one pair of samples and compute the fused output.
    pub fn update(&mut self, a: Sample, b: Sample) -> PairOutput {
        // Angular-velocity mismatch: direct measure of non-rigidity.
        let relative_ang_vel = b.ang_vel - a.ang_vel;

        // The rigid-body acceleration at b, predicted from a's rotation:
        //   a_b = a_a + dω/dt × r + ω × (ω × r)
        let omega = a.ang_vel;
        let domega = match self.prev_a {
            Some(prev) => (a.ang_vel - prev.ang_vel).scaled(1.0 / self.dt.max(1e-4)),
            None => Vec3::default(),
        };
        let tangential = domega.cross(self.r);
        let centripetal = omega.cross(omega.cross(self.r));
        let rotation_accel = tangential + centripetal;

        // Residual: what b measures that rigid rotation does not explain.
        let relative_accel = (b.lin_acc - a.lin_acc) - rotation_accel;

        self.prev_a = Some(a);

        PairOutput { relative_accel, relative_ang_vel, rotation_accel }
    }

    /// The relative *velocity* between the two mounts (m/s), integrated from
    /// the residual acceleration. This is the "速度差" the user asked for.
    /// Feed it the `PairOutput` from `update` and it keeps a running integral.
    pub fn integrate_velocity(vel: &mut Vec3, residual: Vec3, dt: f32) -> Vec3 {
        *vel = *vel + residual.scaled(dt);
        *vel
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rigid_rotation_gives_no_flex() {
        // A rigid body spinning at 3 rad/s about Z. Point b is 0.4 m out on X.
        // Centripetal acceleration at b = ω² r = 9 * 0.4 = 3.6 m/s², toward
        // the axis, i.e. along -X.
        let mut pair = RigidPair::new(Vec3::new(0.4, 0.0, 0.0));
        let a = Sample { ang_vel: Vec3::new(0.0, 0.0, 3.0), lin_acc: Vec3::default() };
        let b = Sample { ang_vel: Vec3::new(0.0, 0.0, 3.0), lin_acc: Vec3::new(-3.6, 0.0, 0.0) };
        let out = pair.update(a, b);
        // After the first call there is no dω/dt term (no previous sample).
        assert!(out.flex_mag() < 0.1, "rigid pair should have ~zero flex, got {:?}", out);
        assert!(out.relative_ang_vel.mag() < 0.1);
    }

    #[test]
    fn flex_shows_up_in_residual() {
        // Same spin, but b's accelerometer sees an extra 1 m/s² along Y that
        // rigid rotation cannot explain → the structure is flexing.
        let mut pair = RigidPair::new(Vec3::new(0.4, 0.0, 0.0));
        let a = Sample { ang_vel: Vec3::new(0.0, 0.0, 3.0), lin_acc: Vec3::default() };
        let b = Sample { ang_vel: Vec3::new(0.0, 0.0, 3.0), lin_acc: Vec3::new(-3.6, 1.0, 0.0) };
        let out = pair.update(a, b);
        assert!((out.flex_mag() - 1.0).abs() < 0.1);
    }

    #[test]
    fn velocity_integrates_residual() {
        let mut vel = Vec3::default();
        vel = RigidPair::integrate_velocity(&mut vel, Vec3::new(2.0, 0.0, 0.0), 0.01);
        vel = RigidPair::integrate_velocity(&mut vel, Vec3::new(2.0, 0.0, 0.0), 0.01);
        assert!((vel.x - 0.04).abs() < 1e-6);
    }

    #[test]
    fn cross_product() {
        let x = Vec3::new(1.0, 0.0, 0.0);
        let y = Vec3::new(0.0, 1.0, 0.0);
        assert_eq!(x.cross(y), Vec3::new(0.0, 0.0, 1.0));
    }
}
