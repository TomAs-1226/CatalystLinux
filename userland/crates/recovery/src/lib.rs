//! # recovery
//!
//! Catalyst Ghost, stage 4: notice when the robot has been hit or has left
//! its path, and answer in steps (spec: `docs/轨迹重建与合并计算设计.md`, §2
//! stage 4 and §6.5–6.6).
//!
//! * **Small error** → [`RecoveryAction::Follow`]: the path follower pulls the
//!   robot back by itself.
//! * **Large error** → [`RecoveryAction::Replan`]: plan a new way back onto the
//!   path (`traj-replan`).
//! * **Lost** (no trustworthy pose) → [`RecoveryAction::Stop`].
//!
//! A hit is the case odometry gets wrong: wheels slip, the flow sensor skids,
//! and the filter keeps believing a pose that is no longer true. So the
//! [`RecoveryMonitor`] works *alongside vision*: after a hit (an accelerometer
//! spike, or the two IMUs disagreeing about a rigid body), a tag the filter
//! rejects is taken as the truth and the filter is reset to it
//! ([`PoseFuser::reset_absolute`]). Two tags rejected in a row mean the same
//! thing even without a detected hit.
//!
//! [`landing`] writes the result where FrcCatalyst reads it:
//! `ghosts/<name>.rebuilt.csv` and `/Catalyst/Ghost/{Pose,Ref,State}`.

#![forbid(unsafe_code)]

pub mod landing;

use sensor_merge::{FusedPose, PoseFuser};
use traj_smooth::ReferencePath;

pub use ghost_replay::Pose as Pose2;

/// Ghost's state, published on `/Catalyst/Ghost/State`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RebuildState {
    /// Recording the lead driver.
    Recording,
    /// Rebuilding the recording into a reference path.
    Smooth,
    /// Planning a way around obstacles or back onto the path.
    Replan,
    /// Hit or lost; correcting from vision.
    Recovery,
    /// Following the path.
    Follow,
    /// Stopped: no pose to drive by.
    Stopped,
}

impl RebuildState {
    /// The string published on NetworkTables.
    pub fn as_str(self) -> &'static str {
        match self {
            RebuildState::Recording => "RECORDING",
            RebuildState::Smooth => "SMOOTH",
            RebuildState::Replan => "REPLAN",
            RebuildState::Recovery => "RECOVERY",
            RebuildState::Follow => "FOLLOW",
            RebuildState::Stopped => "STOPPED",
        }
    }
}

/// What to do this cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryAction {
    /// Keep following; the follower pulls a small error back.
    Follow,
    /// Too far off: plan a new way back.
    Replan,
    /// No trustworthy pose: stop.
    Stop,
}

/// Thresholds. The defaults suit an FRC robot at practice speed.
#[derive(Debug, Clone)]
pub struct RecoveryParams {
    /// Lateral error from the path above which the robot replans, metres.
    pub lat_err_thresh: f64,
    /// Heading error above which the robot replans, degrees.
    pub heading_err_thresh: f64,
    /// Planar acceleration that counts as a hit, m/s².
    pub accel_spike_thresh: f32,
    /// Rigid-body residual between the two IMUs that counts as a hit, m/s².
    pub flex_spike_thresh: f32,
    /// How long after a hit vision overrides the filter, seconds.
    pub recovery_window_s: f64,
    /// Rejected tags in a row that mean the filter has diverged.
    pub diverged_after_rejects: u32,
    /// How long the pose may be not-ok before the robot stops, seconds.
    pub lost_timeout_s: f64,
    /// Once replanning, the error must fall below this fraction of the
    /// thresholds to go back to following (hysteresis).
    pub rejoin_fraction: f64,
    /// How far along the path, either way from where the robot was, to look
    /// for its nearest point, metres.
    pub search_window_m: f64,
}

impl Default for RecoveryParams {
    fn default() -> Self {
        RecoveryParams {
            lat_err_thresh: 0.35,
            heading_err_thresh: 25.0,
            accel_spike_thresh: 18.0,
            flex_spike_thresh: 10.0,
            recovery_window_s: 1.5,
            diverged_after_rejects: 2,
            lost_timeout_s: 0.5,
            rejoin_fraction: 0.5,
            search_window_m: 2.0,
        }
    }
}

/// Where a pose is relative to a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PathError {
    /// Arc length of the nearest point on the path, metres.
    pub s: f64,
    /// Signed distance from the path, metres (positive: left of the path's
    /// direction of travel).
    pub lateral: f64,
    /// The robot's heading minus the path's heading there, degrees in
    /// (-180, 180]. The path's heading is the lead driver's heading, not the
    /// direction of travel: the robots are swerve.
    pub heading: f64,
    /// Index of the path point the nearest segment starts at.
    pub index: usize,
}

/// Project `pose` onto `path`: the nearest point, and the errors there.
/// `None` for an empty path. Searches the whole path; a follower that knows
/// where it was should use [`path_error_near`].
pub fn path_error(path: &ReferencePath, pose: Pose2) -> Option<PathError> {
    path.project(&pose).map(to_error)
}

/// As [`path_error`], but only within `window` metres of arc length around
/// `s_hint`, so a path that crosses itself is not mistaken for its other
/// branch.
pub fn path_error_near(path: &ReferencePath, pose: Pose2, s_hint: f64, window: f64) -> Option<PathError> {
    path.project_near(&pose, s_hint, window).map(to_error)
}

fn to_error(p: traj_smooth::Projection) -> PathError {
    // The full distance, signed by the side: past either end of the path the
    // perpendicular part alone would read as on the path.
    let lateral = if p.lateral_error < 0.0 { -p.distance } else { p.distance };
    PathError { s: p.s, lateral, heading: p.heading_error_deg, index: p.index }
}

/// The graded check alone, with no memory: small error → follow, large →
/// replan, no trustworthy pose or a hit → stop for now.
pub fn assess(p: &RecoveryParams, pose: FusedPose, path: &ReferencePath, accel_spike: f32) -> RecoveryAction {
    if !pose.ok || accel_spike > p.accel_spike_thresh {
        return RecoveryAction::Stop;
    }
    match path_error(path, pose.pose) {
        None => RecoveryAction::Stop,
        Some(e) if e.lateral.abs() > p.lat_err_thresh || e.heading.abs() > p.heading_err_thresh => {
            RecoveryAction::Replan
        }
        Some(_) => RecoveryAction::Follow,
    }
}

/// One cycle's decision.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Decision {
    /// What to do.
    pub action: RecoveryAction,
    /// The state to publish.
    pub state: RebuildState,
    /// The pose after any reset from vision.
    pub pose: FusedPose,
    /// Errors against the path, when there is a pose and a path.
    pub error: Option<PathError>,
    /// The filter was reset from a vision tag this cycle.
    pub reset_from_vision: bool,
    /// A hit was detected this cycle.
    pub hit: bool,
}

/// Watches each cycle and decides; see the crate docs.
#[derive(Debug, Clone)]
pub struct RecoveryMonitor {
    p: RecoveryParams,
    since_hit: f64,
    not_ok_for: f64,
    replanning: bool,
    /// Where on the path the robot was last cycle, metres.
    last_s: Option<f64>,
    /// The impact readings last cycle, to see a hit arrive rather than
    /// re-count one the fuser still reports.
    last_impact: (f32, f32),
}

impl RecoveryMonitor {
    /// A monitor with these thresholds.
    pub fn new(p: RecoveryParams) -> Self {
        RecoveryMonitor { p, since_hit: f64::INFINITY, not_ok_for: 0.0, replanning: false, last_s: None, last_impact: (0.0, 0.0) }
    }

    /// The parameters in use.
    pub fn params(&self) -> &RecoveryParams {
        &self.p
    }

    /// The spec's stateless check, with this monitor's parameters.
    pub fn assess(&self, pose: FusedPose, path: &ReferencePath, accel_spike: f32) -> RecoveryAction {
        assess(&self.p, pose, path, accel_spike)
    }

    /// Run one cycle, `dt` seconds after the previous one, after the fuser has
    /// taken this cycle's observations. May reset the fuser from vision.
    pub fn step(&mut self, dt: f64, fuser: &mut PoseFuser, path: &ReferencePath) -> Decision {
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let d = fuser.diagnostics();

        // A hit is a reading that crosses its threshold, or a new reading over
        // it. The fuser keeps reporting its last IMU sample until the next
        // one, so a reading that has not changed is the same hit.
        let impact = (d.accel_mag, d.flex_mag);
        let over = |(a, f): (f32, f32)| a > self.p.accel_spike_thresh || f > self.p.flex_spike_thresh;
        let hit = over(impact) && (!over(self.last_impact) || impact != self.last_impact);
        self.last_impact = impact;
        if hit {
            self.since_hit = 0.0;
        } else {
            self.since_hit += dt;
        }
        let recovering = self.since_hit <= self.p.recovery_window_s;

        // Vision in parallel: after a hit, or once the filter has refused
        // several tags in a row, the tag is right and the filter is not.
        let mut reset_from_vision = false;
        if let Some(tag) = d.last_rejected_tag {
            if recovering || d.tags_rejected_in_row >= self.p.diverged_after_rejects {
                fuser.reset_absolute(tag);
                reset_from_vision = true;
            }
        }

        let pose = fuser.estimate();
        if pose.ok {
            self.not_ok_for = 0.0;
        } else {
            self.not_ok_for += dt;
        }
        let error = if !pose.ok {
            None
        } else if let (Some(s), false) = (self.last_s, reset_from_vision) {
            // Stay on the stretch of path the robot was on, unless vision just
            // moved it.
            path_error_near(path, pose.pose, s, self.p.search_window_m)
        } else {
            path_error(path, pose.pose)
        };
        if let Some(e) = error {
            self.last_s = Some(e.s);
        }
        // Hit, and no tag since it: the pose may have slid with the robot.
        let unconfirmed = recovering && !reset_from_vision && fuser.diagnostics().since_tag_s > self.since_hit;

        let (action, state) = if !pose.ok && (self.not_ok_for >= self.p.lost_timeout_s || !d.initialized) {
            (RecoveryAction::Stop, RebuildState::Stopped)
        } else if !pose.ok || unconfirmed {
            // Hold still until vision confirms the pose or the window passes,
            // rather than drive on a pose that may have slid.
            (RecoveryAction::Stop, RebuildState::Recovery)
        } else {
            match error {
                None => (RecoveryAction::Stop, RebuildState::Stopped),
                Some(e) => {
                    let k = if self.replanning { self.p.rejoin_fraction } else { 1.0 };
                    let off = e.lateral.abs() > self.p.lat_err_thresh * k
                        || e.heading.abs() > self.p.heading_err_thresh * k;
                    self.replanning = off;
                    if off {
                        (RecoveryAction::Replan, RebuildState::Replan)
                    } else if recovering {
                        (RecoveryAction::Follow, RebuildState::Recovery)
                    } else {
                        (RecoveryAction::Follow, RebuildState::Follow)
                    }
                }
            }
        };

        Decision { action, state, pose, error, reset_from_vision, hit }
    }
}

impl Default for RecoveryMonitor {
    fn default() -> Self {
        RecoveryMonitor::new(RecoveryParams::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imu_fusion::{Sample, Vec3};
    use sensor_merge::Obs;

    const DT: f64 = 0.02;

    fn pose(x: f64, y: f64, theta_deg: f64) -> Pose2 {
        Pose2 { x, y, theta_deg }
    }

    /// A straight path along +x, 0..5 m, heading 0°.
    fn line() -> ReferencePath {
        let points: Vec<Pose2> = (0..=100).map(|i| pose(i as f64 * 0.05, 0.0, 0.0)).collect();
        let n = points.len();
        ReferencePath { points, curvature: vec![0.0; n], speed: vec![1.0; n], arc_len: 5.0 }
    }

    fn fuser_at(x: f64, y: f64, th: f64) -> PoseFuser {
        let mut f = PoseFuser::default();
        f.update(0.0, Obs::AprilTag { pose: pose(x, y, th), tag_id: 1 });
        f.update(0.0, Obs::Flow { dx: 0.0, dy: 0.0 });
        f
    }

    fn still(f: &mut PoseFuser) {
        f.update(DT / 2.0, Obs::Imu(Sample::default()));
        f.update(DT / 2.0, Obs::Flow { dx: 0.0, dy: 0.0 });
    }

    #[test]
    fn projection_signs_and_heading() {
        let e = path_error(&line(), pose(2.0, 0.3, 10.0)).unwrap();
        assert!((e.s - 2.0).abs() < 1e-9 && (e.lateral - 0.3).abs() < 1e-9 && (e.heading - 10.0).abs() < 1e-9);
        let e = path_error(&line(), pose(2.0, -0.3, -170.0)).unwrap();
        assert!((e.lateral + 0.3).abs() < 1e-9 && (e.heading + 170.0).abs() < 1e-9);
        // Past the end: the distance to the last point.
        let e = path_error(&line(), pose(6.0, 0.0, 0.0)).unwrap();
        assert!((e.s - 5.0).abs() < 1e-9 && (e.lateral.abs() - 1.0).abs() < 1e-9);
        assert!(path_error(&ReferencePath::default(), pose(0.0, 0.0, 0.0)).is_none());
    }

    #[test]
    fn heading_error_is_against_the_drivers_heading_not_travel() {
        // A swerve path driven sideways: travel +x, heading 90°.
        let mut path = line();
        for p in &mut path.points {
            p.theta_deg = 90.0;
        }
        let e = path_error(&path, pose(1.0, 0.0, 90.0)).unwrap();
        assert!(e.heading.abs() < 1e-9);
    }

    #[test]
    fn graded_assessment() {
        let p = RecoveryParams::default();
        let mut f = fuser_at(1.0, 0.1, 0.0);
        assert_eq!(assess(&p, f.estimate(), &line(), 0.0), RecoveryAction::Follow);
        f.reset_absolute(pose(1.0, 1.0, 0.0));
        assert_eq!(assess(&p, f.estimate(), &line(), 0.0), RecoveryAction::Replan);
        f.reset_absolute(pose(1.0, 0.0, 60.0));
        assert_eq!(assess(&p, f.estimate(), &line(), 0.0), RecoveryAction::Replan);
        assert_eq!(assess(&p, f.estimate(), &line(), 30.0), RecoveryAction::Stop);
        let lost = PoseFuser::default().estimate();
        assert_eq!(assess(&p, lost, &line(), 0.0), RecoveryAction::Stop);
    }

    #[test]
    fn on_path_follows() {
        let mut f = fuser_at(1.0, 0.05, 2.0);
        let mut m = RecoveryMonitor::default();
        still(&mut f);
        let d = m.step(DT, &mut f, &line());
        assert_eq!((d.action, d.state), (RecoveryAction::Follow, RebuildState::Follow));
        assert!(!d.hit && !d.reset_from_vision);
    }

    #[test]
    fn a_stale_reading_is_one_hit_not_many() {
        let mut f = fuser_at(2.0, 0.0, 0.0);
        let mut m = RecoveryMonitor::default();
        f.update(DT, Obs::Imu(Sample { ang_vel: Vec3::default(), lin_acc: Vec3::new(0.0, 30.0, 0.0) }));
        assert!(m.step(DT, &mut f, &line()).hit);
        // No new IMU sample: the fuser still reports 30 m/s², but that is the
        // same hit, and once the window passes (with vision confirming the
        // pose) the robot follows again.
        let mut last = None;
        for i in 0..100 {
            f.update(DT, Obs::Flow { dx: 0.0, dy: 0.0 });
            // The gyro's heading (a yaw, not an IMU sample: the fuser's last
            // acceleration stays the stale 30 m/s²).
            f.update(0.0, Obs::Yaw { theta_deg: 0.0 });
            if i % 10 == 0 {
                // A camera confirms where the robot is.
                f.update(0.0, Obs::AprilTag { pose: pose(2.0, 0.0, 0.0), tag_id: 2 });
            }
            let d = m.step(DT, &mut f, &line());
            assert!(!d.hit);
            last = Some(d);
        }
        let last = last.unwrap();
        assert_eq!(last.state, RebuildState::Follow, "{last:?}");
    }

    #[test]
    fn unplaced_robot_stops() {
        let mut f = PoseFuser::default();
        let mut m = RecoveryMonitor::default();
        let d = m.step(DT, &mut f, &line());
        assert_eq!((d.action, d.state), (RecoveryAction::Stop, RebuildState::Stopped));
    }

    #[test]
    fn far_off_replans_with_hysteresis() {
        let mut f = fuser_at(1.0, 0.6, 0.0);
        let mut m = RecoveryMonitor::default();
        still(&mut f);
        assert_eq!(m.step(DT, &mut f, &line()).action, RecoveryAction::Replan);
        // Back to 0.3 m: under the threshold but over half of it, so still replanning.
        f.reset_absolute(pose(1.0, 0.3, 0.0));
        assert_eq!(m.step(DT, &mut f, &line()).action, RecoveryAction::Replan);
        // Within half the threshold: follow again.
        f.reset_absolute(pose(1.0, 0.1, 0.0));
        assert_eq!(m.step(DT, &mut f, &line()).action, RecoveryAction::Follow);
    }

    #[test]
    fn hit_then_vision_resets_the_filter() {
        let mut f = fuser_at(2.0, 0.0, 0.0);
        let mut m = RecoveryMonitor::default();
        still(&mut f);
        m.step(DT, &mut f, &line());

        // The hit: a 30 m/s² jolt. The robot is shoved to y = 0.8 but the
        // wheels and flow do not see it.
        f.update(DT, Obs::Imu(Sample { ang_vel: Vec3::default(), lin_acc: Vec3::new(0.0, 30.0, 0.0) }));
        let d = m.step(DT, &mut f, &line());
        assert!(d.hit);
        // No vision yet since the hit: hold.
        assert_eq!((d.action, d.state), (RecoveryAction::Stop, RebuildState::Recovery));

        // A tag sees the truth; the filter, still near y = 0, rejects it...
        f.update(DT, Obs::Imu(Sample::default()));
        f.update(0.0, Obs::AprilTag { pose: pose(2.0, 0.8, 0.0), tag_id: 3 });
        assert_eq!(f.diagnostics().tags_rejected_in_row, 1);
        // ...and recovery takes it over the filter.
        let d = m.step(DT, &mut f, &line());
        assert!(d.reset_from_vision);
        assert!((d.pose.pose.y - 0.8).abs() < 1e-9);
        // 0.8 m off the path: replan back.
        assert_eq!(d.action, RecoveryAction::Replan);
    }

    #[test]
    fn diverged_filter_is_reset_without_a_hit() {
        let mut f = fuser_at(2.0, 0.0, 0.0);
        let mut m = RecoveryMonitor::default();
        still(&mut f);
        // One rejected tag, no hit: not enough to overrule the filter.
        f.update(DT, Obs::AprilTag { pose: pose(3.0, 0.0, 0.0), tag_id: 3 });
        let d = m.step(DT, &mut f, &line());
        assert!(!d.reset_from_vision);
        assert!((d.pose.pose.x - 2.0).abs() < 0.05);
        // Two in a row: the filter is the odd one out.
        f.update(DT, Obs::AprilTag { pose: pose(3.0, 0.0, 0.0), tag_id: 4 });
        let d = m.step(DT, &mut f, &line());
        assert!(d.reset_from_vision);
        assert!((d.pose.pose.x - 3.0).abs() < 1e-9);
        assert_eq!(d.action, RecoveryAction::Follow);
    }

    #[test]
    fn losing_the_pose_stops_after_the_timeout() {
        let mut f = fuser_at(1.0, 0.0, 0.0);
        let mut m = RecoveryMonitor::default();
        // Nothing but the gyro: position uncertainty grows until not ok.
        let mut stopped = false;
        for _ in 0..300 {
            f.update(DT, Obs::Imu(Sample::default()));
            let d = m.step(DT, &mut f, &line());
            if d.state == RebuildState::Stopped {
                stopped = true;
                break;
            }
            if !d.pose.ok {
                // Not ok but not yet timed out: hold in recovery, never drive.
                assert_eq!((d.action, d.state), (RecoveryAction::Stop, RebuildState::Recovery));
            }
        }
        assert!(stopped);
    }

    #[test]
    fn state_strings() {
        assert_eq!(RebuildState::Follow.as_str(), "FOLLOW");
        assert_eq!(RebuildState::Recovery.as_str(), "RECOVERY");
        assert_eq!(RebuildState::Stopped.as_str(), "STOPPED");
    }
}
