//! # ghostd
//!
//! Catalyst Ghost on the Arc, end to end. The four Ghost crates each do one
//! stage; this joins them:
//!
//! * **Rebuild** (offline, [`rebuild_ghost`]): `ghosts/<name>.csv`, recorded
//!   by FrcCatalyst's `GhostReplay`, is smoothed into a reference path
//!   (`traj-smooth`), driven in simulation round any obstacles
//!   (`traj-replan`), and written back as `ghosts/<name>.rebuilt.csv` in the
//!   same format (`recovery::landing`). FrcCatalyst replays that file
//!   unchanged as the ghost `<name>.rebuilt`.
//! * **Live** ([`LiveGhost`]): each cycle, the robot's heading and vision
//!   pose from NetworkTables, and the Arc's own flow sensor, go into the
//!   pose filter (`sensor-merge`); the recovery monitor grades the result
//!   against the reference path (`recovery`); and a follow, replan or stop
//!   command comes out (`traj-replan`).
//!
//! Everything here is pure: `main.rs` does the files, sockets and SPI.

#![forbid(unsafe_code)]

pub mod calibrate;

use std::path::PathBuf;

use ghost_replay::Sample;
use recovery::{Decision, RecoveryAction, RecoveryMonitor, RecoveryParams};
use sensor_merge::{FusedPose, MergeParams, Obs, PoseFuser};
use traj_replan::{Command, Dwa, Obstacle, PurePursuit, RebuildParams, RebuiltTrajectory};
use traj_smooth::{ReferencePath, SmoothParams, SmoothStats};

pub use ghost_replay::Pose as Pose2;

/// Everything the offline rebuild can be told.
#[derive(Debug, Clone, Default)]
pub struct RebuildOptions {
    pub smooth: SmoothParams,
    pub rebuild: RebuildParams,
    pub obstacles: Vec<Obstacle>,
}

/// What a rebuild did.
#[derive(Debug, Clone)]
pub struct RebuildReport {
    pub stats: SmoothStats,
    /// Points in the reference path.
    pub path_points: usize,
    /// Length of the reference path, metres.
    pub arc_len: f64,
    /// Length of the rebuilt drive, seconds.
    pub duration: f64,
    /// The simulated robot reached the end of the path.
    pub reached_end: bool,
    /// Where the rebuilt CSV went, when it was written.
    pub out: Option<PathBuf>,
}

/// The pure part of a rebuild: recorded samples in, reference path and
/// rebuilt trajectory out.
pub fn rebuild_samples(raw: &[Sample], o: &RebuildOptions) -> (ReferencePath, RebuiltTrajectory, SmoothStats) {
    let (path, stats) = traj_smooth::smooth_with_stats(raw, &o.smooth);
    let traj = traj_replan::rebuild(&path, &o.obstacles, &o.rebuild);
    (path, traj, stats)
}

/// Rebuild the ghost `name` under the deploy directory `dir`, and write
/// `dir/ghosts/<name>.rebuilt.csv`. With `dry_run`, write nothing.
pub fn rebuild_ghost(dir: &str, name: &str, o: &RebuildOptions, dry_run: bool) -> Result<RebuildReport, String> {
    let raw = ghost_replay::load(dir, name).map_err(|e| format!("reading ghost {name:?} under {dir}: {e}"))?;
    if raw.len() < 2 {
        return Err(format!("ghost {name:?} has {} samples; nothing to rebuild", raw.len()));
    }
    let (path, traj, stats) = rebuild_samples(&raw, o);
    let out = if dry_run {
        None
    } else {
        let samples = traj.samples();
        Some(recovery::landing::write_rebuilt_csv(name, dir, &samples).map_err(|e| format!("writing: {e}"))?)
    };
    Ok(RebuildReport {
        stats,
        path_points: path.points.len(),
        arc_len: path.arc_len,
        duration: traj.duration(),
        reached_end: traj.reached_end,
        out,
    })
}

/// Obstacles from the command line: `x,y,r;x,y,r`, metres.
pub fn parse_obstacles(s: &str) -> Result<Vec<Obstacle>, String> {
    s.split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let v: Vec<f64> = p
                .split(',')
                .map(|n| n.trim().parse::<f64>().map_err(|_| format!("obstacle {p:?}: {n:?} is not a number")))
                .collect::<Result<_, _>>()?;
            match v[..] {
                [x, y, r] if x.is_finite() && y.is_finite() && r.is_finite() && r > 0.0 => Ok(Obstacle::new(x, y, r)),
                _ => Err(format!("obstacle {p:?}: want x,y,radius with radius > 0")),
            }
        })
        .collect()
}

/// One cycle's inputs. Anything not new this cycle is `None`.
#[derive(Debug, Clone, Copy, Default)]
pub struct Inputs {
    /// The robot's gyro heading (FrcCatalyst's `IMU/Yaw`), degrees. Its zero
    /// need not be the field's: [`LiveGhost`] learns the offset from vision.
    pub yaw_deg: Option<f64>,
    /// A new vision pose on the field.
    pub vision: Option<Pose2>,
    /// Flow-sensor travel this cycle, metres in the robot's frame, already
    /// rotation-compensated.
    pub flow: Option<(f32, f32)>,
    /// The Arc's own IMU this cycle, robot frame (see [`imu_cycle`]).
    pub imu: Option<imu_fusion::Sample>,
}

/// How long ghostd waits before trying to open the Arc's IMU stream again,
/// given how long ago the first try failed: every second for the first 20 s
/// (catalyst-demo gives the buffer up when ghostd starts; a driver may still
/// be probing), then every 10 s.
pub fn imu_retry_delay(since_first_failure: std::time::Duration) -> std::time::Duration {
    if since_first_failure < std::time::Duration::from_secs(20) {
        std::time::Duration::from_secs(1)
    } else {
        std::time::Duration::from_secs(10)
    }
}

/// Fold one cycle's IMU samples into one: the gyro averaged, and the
/// accelerometer sample with the largest planar acceleration, so a jolt
/// between two cycles is not averaged away before `recovery` sees it.
pub fn imu_cycle(samples: &[imu_fusion::Sample]) -> Option<imu_fusion::Sample> {
    let first = samples.first()?;
    let n = samples.len() as f32;
    let mut w = imu_fusion::Vec3::new(0.0, 0.0, 0.0);
    let mut peak = first.lin_acc;
    for s in samples {
        w = imu_fusion::Vec3::new(w.x + s.ang_vel.x / n, w.y + s.ang_vel.y / n, w.z + s.ang_vel.z / n);
        if s.lin_acc.x.hypot(s.lin_acc.y) > peak.x.hypot(peak.y) {
            peak = s.lin_acc;
        }
    }
    Some(imu_fusion::Sample { ang_vel: w, lin_acc: peak })
}

/// One cycle's outputs.
#[derive(Debug, Clone, Copy)]
pub struct Output {
    pub decision: Decision,
    /// Field-relative velocity command (m/s, m/s, rad/s); zero on Stop.
    pub command: Command,
}

/// The live loop: fuse, grade, command.
#[derive(Debug, Clone)]
pub struct LiveGhost {
    path: ReferencePath,
    tracker: Tracker,
    monitor: RecoveryMonitor,
    follower: PurePursuit,
    dwa: Dwa,
    command: Command,
}

/// The pose half of the live loop: the filter, fed the robot's gyro, its
/// vision pose and the Arc's flow sensor. [`LiveGhost`] runs one; `ghostd run`
/// with no ghost named runs one on its own, so the Arc serves FrcCatalyst a
/// better pose (`CatalystGhost`'s Arc assist) without following anything.
#[derive(Debug, Clone)]
pub struct Tracker {
    fuser: PoseFuser,
    /// Field heading minus gyro yaw, learnt once vision has placed the robot.
    yaw_offset: Option<f64>,
}

impl Tracker {
    pub fn new(merge: MergeParams) -> Self {
        Tracker { fuser: PoseFuser::new(merge), yaw_offset: None }
    }

    pub fn fuser(&self) -> &PoseFuser {
        &self.fuser
    }

    /// The pose filter, to reset it from a trusted pose.
    pub fn fuser_mut(&mut self) -> &mut PoseFuser {
        &mut self.fuser
    }

    /// Forget the gyro's offset: the pose it was learnt from has turned out wrong.
    pub fn forget_yaw_offset(&mut self) {
        self.yaw_offset = None;
    }

    /// Feed one cycle's inputs, `dt` seconds after the last, and return the estimate.
    pub fn fuse(&mut self, dt: f64, inp: &Inputs) -> FusedPose {
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        let mut first = true;
        let mut step = |f: &mut PoseFuser, o: Obs| {
            // The cycle's time passes once, on its first observation.
            f.update(if std::mem::take(&mut first) { dt } else { 0.0 }, o);
        };
        if let Some(s) = inp.imu {
            step(&mut self.fuser, Obs::Imu(s));
        }
        if let Some((dx, dy)) = inp.flow {
            step(&mut self.fuser, Obs::Flow { dx, dy });
        }
        if let Some(pose) = inp.vision {
            step(&mut self.fuser, Obs::AprilTag { pose, tag_id: 0 });
        }
        if let Some(yaw) = inp.yaw_deg {
            if self.yaw_offset.is_none() && self.fuser.diagnostics().initialized {
                self.yaw_offset = Some(self.fuser.estimate().pose.theta_deg - yaw);
            }
            if let Some(off) = self.yaw_offset {
                let th = ghost_replay::wrap_deg(yaw + off);
                step(&mut self.fuser, Obs::Yaw { theta_deg: th as f32 });
            }
        }
        if first {
            // Nothing new: still let the filter's clock run.
            self.fuser.update(dt, Obs::Yaw { theta_deg: f32::NAN });
        }
        self.fuser.estimate()
    }
}

/// What `ghostd run` publishes on `<base>/Health` every cycle, so FrcCatalyst
/// can tell a live Arc from a dead one and a good pose from a guess:
/// `[beat, ok, position sigma m, heading sigma deg]`. `beat` counts cycles
/// and changes every cycle even when the robot stands still; `ok` is 1 when
/// the filter has an absolute fix and is inside its own limits, else 0.
pub fn health(beat: u64, fused: &FusedPose) -> [f64; 4] {
    [
        beat as f64,
        if fused.ok { 1.0 } else { 0.0 },
        fused.pos_sigma(),
        fused.heading_sigma_deg(),
    ]
}

fn zero() -> Command {
    Command { vx: 0.0, vy: 0.0, omega: 0.0 }
}

impl LiveGhost {
    pub fn new(path: ReferencePath, merge: MergeParams, rec: RecoveryParams) -> Self {
        LiveGhost {
            path,
            tracker: Tracker::new(merge),
            monitor: RecoveryMonitor::new(rec),
            follower: PurePursuit::default(),
            dwa: Dwa::default(),
            command: zero(),
        }
    }

    pub fn path(&self) -> &ReferencePath {
        &self.path
    }

    pub fn fuser(&self) -> &PoseFuser {
        self.tracker.fuser()
    }

    /// Run one cycle `dt` seconds after the last.
    pub fn cycle(&mut self, dt: f64, inp: &Inputs) -> Output {
        let dt = if dt.is_finite() && dt > 0.0 { dt } else { 0.0 };
        self.tracker.fuse(dt, inp);
        let decision = self.monitor.step(dt, &mut self.tracker.fuser, &self.path);
        if decision.reset_from_vision {
            // The gyro's offset was learnt from a pose that has turned out wrong.
            self.tracker.forget_yaw_offset();
        }
        let pose = decision.pose.pose;
        let s = decision.error.map(|e| e.s).unwrap_or(0.0);
        let command = match decision.action {
            RecoveryAction::Stop => zero(),
            RecoveryAction::Follow => {
                let speed = self.path.speed_at(s).unwrap_or(0.0);
                self.follower.command_near(&self.path, pose, speed, s)
            }
            RecoveryAction::Replan => self.dwa.plan_near(pose, self.command, &self.path, &[], s).unwrap_or_else(zero),
        };
        self.command = command;
        Output { decision, command }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use recovery::RebuildState;

    #[test]
    fn the_imu_is_retried_every_second_then_every_ten() {
        use std::time::Duration;
        assert_eq!(imu_retry_delay(Duration::ZERO), Duration::from_secs(1));
        assert_eq!(imu_retry_delay(Duration::from_millis(19_999)), Duration::from_secs(1));
        assert_eq!(imu_retry_delay(Duration::from_secs(20)), Duration::from_secs(10));
        assert_eq!(imu_retry_delay(Duration::from_secs(3600)), Duration::from_secs(10));
    }

    fn sample(t: f64, x: f64, y: f64, th: f64) -> Sample {
        Sample { t, pose: Pose2 { x, y, theta_deg: th } }
    }

    /// A lead driver's 4 s drive: 1 m/s along +x with a gentle S, 50 Hz.
    fn recording() -> Vec<Sample> {
        (0..=200)
            .map(|i| {
                let t = i as f64 * 0.02;
                sample(t, t, 0.3 * (t * 0.8).sin(), 10.0 * t)
            })
            .collect()
    }

    #[test]
    fn obstacles_parse() {
        let o = parse_obstacles("1,2,0.5; 3,-1,0.25;").unwrap();
        assert_eq!(o.len(), 2);
        assert_eq!((o[1].x, o[1].y, o[1].radius), (3.0, -1.0, 0.25));
        assert!(parse_obstacles("1,2").is_err());
        assert!(parse_obstacles("1,2,-1").is_err());
        assert!(parse_obstacles("a,2,1").is_err());
        assert!(parse_obstacles("").unwrap().is_empty());
    }

    #[test]
    fn rebuild_end_to_end_writes_a_replayable_ghost() {
        let dir = std::env::temp_dir().join(format!("ghostd-{}", std::process::id()));
        let d = dir.to_str().unwrap();
        ghost_replay::write_file(&dir.join("ghosts").join("drive.csv"), &recording()).unwrap();

        let r = rebuild_ghost(d, "drive", &RebuildOptions::default(), false).unwrap();
        assert!(r.reached_end, "{r:?}");
        assert!((r.arc_len - 4.0).abs() < 0.3, "{r:?}");
        assert!(r.duration > 3.0 && r.duration < 12.0, "{r:?}");

        // FrcCatalyst's own format, readable back as "drive.rebuilt".
        let back = ghost_replay::load(d, "drive.rebuilt").unwrap();
        let last = back.last().unwrap().pose;
        assert!((last.x - 4.0).abs() < 0.15 && (last.y - 0.3 * 3.2f64.sin()).abs() < 0.15, "{last:?}");
        assert!(back.windows(2).all(|w| w[1].t > w[0].t));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn rebuild_round_an_obstacle_stays_clear() {
        let o = RebuildOptions { obstacles: parse_obstacles("2,0.2,0.3").unwrap(), ..Default::default() };
        let (_, traj, _) = rebuild_samples(&recording(), &o);
        let r = o.rebuild.dwa.robot_radius + 0.3;
        for p in &traj.points {
            assert!((p.x - 2.0).hypot(p.y - 0.2) >= r - 1e-6, "{p:?} inside the obstacle");
        }
        assert!(traj.reached_end);
    }

    #[test]
    fn missing_ghost_is_an_error_not_a_panic() {
        assert!(rebuild_ghost("/nonexistent-dir", "nope", &RebuildOptions::default(), true).is_err());
    }

    #[test]
    fn live_waits_for_vision_then_follows() {
        let (path, _, _) = rebuild_samples(&recording(), &RebuildOptions::default());
        let mut g = LiveGhost::new(path, MergeParams::default(), RecoveryParams::default());

        // No vision yet: never drive.
        let out = g.cycle(0.02, &Inputs { yaw_deg: Some(90.0), ..Default::default() });
        assert_eq!(out.decision.action, RecoveryAction::Stop);
        assert_eq!((out.command.vx, out.command.vy, out.command.omega), (0.0, 0.0, 0.0));

        // Vision places it at the start of the path; the gyro's zero is 90°
        // off the field's, and ghostd learns that.
        let start = Pose2 { x: 0.0, y: 0.0, theta_deg: 0.0 };
        g.cycle(0.02, &Inputs { vision: Some(start), flow: Some((0.0, 0.0)), yaw_deg: Some(90.0), imu: None });
        let mut out = g.cycle(0.02, &Inputs { yaw_deg: Some(90.0), flow: Some((0.0, 0.0)), ..Default::default() });
        assert!(out.decision.pose.ok);
        assert!(out.decision.pose.pose.theta_deg.abs() < 1.0, "{:?}", out.decision.pose);
        for _ in 0..5 {
            out = g.cycle(0.02, &Inputs { yaw_deg: Some(90.0), flow: Some((0.0, 0.0)), ..Default::default() });
        }
        assert_eq!(out.decision.state, RebuildState::Follow);
        assert!(out.command.vx > 0.0, "{:?}", out.command);
    }

    #[test]
    fn live_replans_when_far_off_the_path() {
        let (path, _, _) = rebuild_samples(&recording(), &RebuildOptions::default());
        let mut g = LiveGhost::new(path, MergeParams::default(), RecoveryParams::default());
        let off = Pose2 { x: 1.0, y: 1.5, theta_deg: 0.0 };
        g.cycle(0.02, &Inputs { vision: Some(off), flow: Some((0.0, 0.0)), ..Default::default() });
        let out = g.cycle(0.02, &Inputs { flow: Some((0.0, 0.0)), ..Default::default() });
        assert_eq!(out.decision.action, RecoveryAction::Replan);
        // Heading back towards the path (it lies at -y from here).
        assert!(out.command.vy <= 0.0, "{:?}", out.command);
    }
    /// The whole loop closed: a simulated swerve robot drives on ghostd's
    /// commands, its flow sensor reports the travel (with noise), a camera
    /// sees a tag 5 times a second, and halfway it is shoved 0.6 m sideways
    /// without the flow sensor noticing. It must recover and finish the path.
    #[test]
    fn closed_loop_follows_recovers_and_finishes() {
        let (path, _, _) = rebuild_samples(&recording(), &RebuildOptions::default());
        let end = *path.points.last().unwrap();
        let mut g = LiveGhost::new(path, MergeParams::default(), RecoveryParams::default());
        let (mut x, mut y, mut th) = (0.0f64, 0.0f64, 0.0f64);
        let dt = 0.02;
        let mut seed = 7u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as f64 / (1u32 << 24) as f64 - 0.5
        };
        let mut shoved = false;
        let mut saw = std::collections::HashSet::new();
        let mut cmd = zero();
        for i in 0..2000 {
            // Drive on last cycle's command (field-relative).
            let (dx, dy) = (cmd.vx * dt, cmd.vy * dt);
            x += dx;
            y += dy;
            th += cmd.omega.to_degrees() * dt;
            // The flow sensor sees the commanded travel in the robot frame.
            let (s, c) = th.to_radians().sin_cos();
            let mut flow = ((c * dx + s * dy) as f32, (-s * dx + c * dy) as f32);
            flow.0 += (noise() * 0.0004) as f32;
            flow.1 += (noise() * 0.0004) as f32;
            let mut inp = Inputs { flow: Some(flow), yaw_deg: Some(th + 30.0), ..Default::default() };
            if !shoved && x > 2.0 {
                y += 0.6; // the hit: real, but the flow sensor never saw it
                shoved = true;
                // A hard jolt on the IMU.
                g.tracker.fuser.update(0.0, Obs::Imu(imu_fusion::Sample {
                    ang_vel: Default::default(),
                    lin_acc: imu_fusion::Vec3::new(0.0, 40.0, 0.0),
                }));
            }
            if i % 10 == 0 {
                inp.vision = Some(Pose2 { x: x + noise() * 0.02, y: y + noise() * 0.02, theta_deg: th + noise() });
            }
            let out = g.cycle(dt, &inp);
            saw.insert(out.decision.state.as_str());
            cmd = out.command;
            if (x - end.x).hypot(y - end.y) < 0.1 && cmd.vx.hypot(cmd.vy) < 0.05 {
                break;
            }
        }
        assert!(shoved);
        assert!((x - end.x).hypot(y - end.y) < 0.15, "ended at ({x:.2}, {y:.2}), path ends at {end:?}; states {saw:?}");
        assert!(saw.contains("FOLLOW") && saw.contains("RECOVERY"), "{saw:?}");
    }

    /// With no ghost to follow, the tracker alone still places the robot, and
    /// its health says when the pose can be trusted.
    #[test]
    fn tracker_alone_serves_a_pose_and_its_health() {
        let mut t = Tracker::new(MergeParams::default());
        let f = t.fuse(0.02, &Inputs { yaw_deg: Some(45.0), ..Default::default() });
        let h = health(1, &f);
        assert_eq!((h[0], h[1]), (1.0, 0.0), "no fix yet: {h:?}");

        let at = Pose2 { x: 3.0, y: 2.0, theta_deg: 30.0 };
        t.fuse(0.02, &Inputs { vision: Some(at), flow: Some((0.0, 0.0)), yaw_deg: Some(45.0), imu: None });
        let mut f = t.fuse(0.02, &Inputs { flow: Some((0.0, 0.0)), yaw_deg: Some(45.0), ..Default::default() });
        // Then 1 m forward on the flow sensor, heading held by the gyro.
        for _ in 0..50 {
            f = t.fuse(0.02, &Inputs { flow: Some((0.02, 0.0)), yaw_deg: Some(45.0), ..Default::default() });
        }
        let (s, c) = 30f64.to_radians().sin_cos();
        assert!((f.pose.x - (3.0 + c)).abs() < 0.1 && (f.pose.y - (2.0 + s)).abs() < 0.1, "{f:?}");
        assert!((f.pose.theta_deg - 30.0).abs() < 1.0, "{f:?}");
        let h = health(52, &f);
        assert_eq!((h[0], h[1]), (52.0, 1.0), "{h:?}");
        assert!(h[2] > 0.0 && h[2] < 0.5 && h[3] < 5.0, "{h:?}");
    }

    #[test]
    fn a_cycles_imu_samples_keep_the_jolt_and_average_the_gyro() {
        use imu_fusion::{Sample, Vec3};
        assert!(imu_cycle(&[]).is_none());
        let quiet = Sample { ang_vel: Vec3::new(0.0, 0.0, 1.0), lin_acc: Vec3::new(0.5, 0.0, 9.8) };
        let jolt = Sample { ang_vel: Vec3::new(0.0, 0.0, 3.0), lin_acc: Vec3::new(0.0, -30.0, 9.8) };
        let s = imu_cycle(&[quiet, jolt, quiet, quiet]).unwrap();
        assert!((s.ang_vel.z - 1.5).abs() < 1e-6);
        assert_eq!(s.lin_acc.y, -30.0);
    }

    #[test]
    fn the_arcs_own_imu_alone_sees_a_hit() {
        use imu_fusion::{Sample, Vec3};
        // Following, with no shove on NetworkTables at all: only the Arc's
        // accelerometer can tell recovery the robot was hit.
        let (path, _, _) = rebuild_samples(&recording(), &RebuildOptions::default());
        let mut g = LiveGhost::new(path, MergeParams::default(), RecoveryParams::default());
        let still = Sample { ang_vel: Vec3::new(0.0, 0.0, 0.0), lin_acc: Vec3::new(0.0, 0.0, 9.8) };
        let start = Pose2 { x: 0.0, y: 0.0, theta_deg: 0.0 };
        let mut saw_hit = false;
        for i in 0..40 {
            let hit = i == 20;
            let imu = if hit { Sample { lin_acc: Vec3::new(0.0, 35.0, 9.8), ..still } } else { still };
            let inp = Inputs { imu: Some(imu), vision: (i % 5 == 0).then_some(start), yaw_deg: Some(0.0), ..Default::default() };
            let out = g.cycle(0.02, &inp);
            if i > 20 {
                saw_hit |= out.decision.state != RebuildState::Follow;
            }
        }
        assert!(saw_hit, "a 35 m/s² jolt from the Arc's IMU should leave FOLLOW");
    }
}
