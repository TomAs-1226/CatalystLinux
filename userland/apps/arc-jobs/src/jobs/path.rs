//! `path.plan` and `ghost.smooth`: Catalyst Ghost's planner, on request.
//!
//! Both drive a reference path in simulation with traj-replan's dynamic
//! window, as `ghostd rebuild` does, in a loop that checks the clock so a
//! request never runs past its budget:
//!
//! - `path.plan` makes the reference a straight line from `from` to `to`
//!   (heading turning the short way along it) and lets the planner steer
//!   round the obstacles;
//! - `ghost.smooth` makes it from a recorded drive with traj-smooth, as
//!   `ghostd rebuild` does.
//!
//! A drive that does not reach the end (blocked, or out of time) is an error,
//! never half a path: the robot is never handed a route that stops short.

use std::time::{Duration, Instant};

use ghost_replay::Sample;
use serde_json::{json, Value};
use traj_replan::{speed_profile, Command, Dwa, Obstacle, Pose2, RebuildParams, ReferencePath, TrajPoint};
use traj_smooth::SmoothParams;

use crate::pool::Ctx;
use crate::request::round;

/// `path.plan`'s compute budget: past this it answers an error.
pub const PLAN_BUDGET: Duration = Duration::from_millis(200);
/// The longest straight-line distance `path.plan` takes, m (the field's
/// diagonal is about 18 m).
pub const MAX_PLAN_DISTANCE: f64 = 25.0;
/// The most obstacles in one request.
pub const MAX_OBSTACLES: usize = 64;
/// The most samples `ghost.smooth` takes (10 minutes at 50 Hz).
pub const MAX_SAMPLES: usize = 30_000;

/// A pose in the contract's units: metres and radians.
fn pose_of(v: &Value, what: &str) -> Result<Pose2, String> {
    let num = |k: &str| -> Result<f64, String> {
        v.get(k).and_then(Value::as_f64).filter(|x| x.is_finite()).ok_or_else(|| format!("{what}.{k} must be a number"))
    };
    Ok(Pose2 { x: num("x")?, y: num("y")?, theta_deg: num("theta")?.to_degrees() })
}

fn pose_json(x: f64, y: f64, theta_deg: f64) -> Value {
    json!({ "x": round(x, 4), "y": round(y, 4), "theta": round(ghost_replay::wrap_deg(theta_deg).to_radians(), 5) })
}

/// `[{"x","y","r"}]`, metres; absent means none.
pub fn obstacles_of(args: &Value) -> Result<Vec<Obstacle>, String> {
    let Some(list) = args.get("obstacles") else { return Ok(Vec::new()) };
    let Some(list) = list.as_array() else { return Err("obstacles must be a list".into()) };
    if list.len() > MAX_OBSTACLES {
        return Err(format!("at most {MAX_OBSTACLES} obstacles"));
    }
    list.iter()
        .enumerate()
        .map(|(i, o)| {
            let num = |k: &str| o.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
            match (num("x"), num("y"), num("r")) {
                (Some(x), Some(y), Some(r)) if r > 0.0 && r < 20.0 => Ok(Obstacle::new(x, y, r)),
                _ => Err(format!("obstacles[{i}] must be {{\"x\", \"y\", \"r\"}} with 0 < r < 20")),
            }
        })
        .collect()
}

/// An optional number argument within `[lo, hi]`.
fn opt_num(args: &Value, k: &str, default: f64, lo: f64, hi: f64) -> Result<f64, String> {
    match args.get(k) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|x| x.is_finite() && *x >= lo && *x <= hi)
            .ok_or_else(|| format!("{k} must be a number from {lo} to {hi}")),
    }
}

/// The planner with the request's limits (`max_v`, `max_a`, `robot_radius`).
fn dwa_of(args: &Value) -> Result<Dwa, String> {
    let d = Dwa::default();
    Ok(Dwa {
        max_v: opt_num(args, "max_v", d.max_v, 0.1, 6.0)?,
        max_accel: opt_num(args, "max_a", d.max_accel, 0.1, 20.0)?,
        robot_radius: opt_num(args, "robot_radius", d.robot_radius, 0.0, 1.5)?,
        ..d
    })
}

/// How a simulated drive ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Driven {
    /// One point per control period from `t = 0`.
    pub points: Vec<TrajPoint>,
    pub reached_end: bool,
    /// How far along the reference it got, m, and its length.
    pub progress: f64,
    pub length: f64,
}

/// Why a drive was cut off.
#[derive(Debug, Clone, PartialEq)]
pub enum Cut {
    /// The clock ran out (`expired` said so).
    OverBudget,
}

/// Drive `path` round `obstacles` from its first pose at rest, as
/// `traj_replan::rebuild` does, checking `expired` every few steps.
pub fn drive(
    path: &ReferencePath,
    obstacles: &[Obstacle],
    p: &RebuildParams,
    expired: &dyn Fn() -> bool,
) -> Result<Driven, Cut> {
    if path.points.is_empty() {
        return Ok(Driven { points: Vec::new(), reached_end: false, progress: 0.0, length: 0.0 });
    }
    let profiled = ReferencePath { speed: speed_profile(path, p), ..path.clone() };
    let dwa = &p.dwa;
    let dt = if dwa.dt.is_finite() && dwa.dt > 0.0 { dwa.dt } else { 0.02 };
    let tol = if p.goal_tolerance.is_finite() { p.goal_tolerance.max(1e-3) } else { 0.05 };
    let max_time = if p.max_time.is_finite() && p.max_time > 0.0 { p.max_time } else { 60.0 };
    let stall_time = if p.stall_time.is_finite() && p.stall_time > 0.0 { p.stall_time } else { 2.0 };
    let max_steps = (max_time / dt).ceil().min(1_000_000.0) as usize;

    let start = profiled.points[0];
    let end = *profiled.points.last().unwrap();
    let len = profiled.arc_len;
    let mut pose = Pose2 { x: start.x, y: start.y, theta_deg: ghost_replay::wrap_deg(start.theta_deg) };
    let mut cmd = Command::default();
    let (mut t, mut s, mut best_s, mut last_progress) = (0.0, 0.0, 0.0, 0.0);
    let mut points = vec![TrajPoint { t, x: pose.x, y: pose.y, theta_deg: pose.theta_deg, v: 0.0 }];
    let arrived = |pose: &Pose2, s: f64| len - s <= tol && (end.x - pose.x).hypot(end.y - pose.y) <= tol;
    let mut reached_end = false;
    for step in 0..max_steps {
        if step % 4 == 0 && expired() {
            return Err(Cut::OverBudget);
        }
        if arrived(&pose, s) {
            reached_end = true;
            break;
        }
        let Some(c) = dwa.plan_near(pose, cmd, &profiled, obstacles, s) else { break };
        pose.x += c.vx * dt;
        pose.y += c.vy * dt;
        pose.theta_deg = ghost_replay::wrap_deg(pose.theta_deg + c.omega.to_degrees() * dt);
        t += dt;
        cmd = c;
        points.push(TrajPoint { t, x: pose.x, y: pose.y, theta_deg: pose.theta_deg, v: c.speed() });
        s = profiled.project_near(&pose, s, 1.5).map_or(s, |pr| pr.s);
        if s > best_s + 0.02 {
            best_s = s;
            last_progress = t;
        } else if t - last_progress > stall_time {
            break;
        }
    }
    if !reached_end {
        reached_end = arrived(&pose, s);
    }
    Ok(Driven { points, reached_end, progress: s, length: len })
}

/// A straight reference from `from` to `to`, a point every `spacing` m at
/// most, the heading turning the short way along it. At least two points.
pub fn straight_reference(from: Pose2, to: Pose2, max_v: f64, spacing: f64) -> ReferencePath {
    let dist = (to.x - from.x).hypot(to.y - from.y);
    let n = ((dist / spacing.max(0.01)).ceil() as usize).max(1) + 1;
    let points = (0..n)
        .map(|i| {
            let f = i as f64 / (n - 1) as f64;
            Pose2 {
                x: from.x + (to.x - from.x) * f,
                y: from.y + (to.y - from.y) * f,
                theta_deg: traj_smooth::lerp_angle(from.theta_deg, to.theta_deg, f),
            }
        })
        .collect();
    ReferencePath { points, curvature: vec![0.0; n], speed: vec![max_v; n], arc_len: dist }
}

fn inside(p: &Pose2, obstacles: &[Obstacle], radius: f64) -> Option<usize> {
    obstacles.iter().position(|o| (p.x - o.x).hypot(p.y - o.y) < o.radius + radius)
}

/// `path.plan`.
pub fn plan(args: &Value, ctx: &Ctx) -> Result<Value, String> {
    plan_within(args, ctx, PLAN_BUDGET)
}

/// `path.plan` with its compute budget given (tests).
pub fn plan_within(args: &Value, ctx: &Ctx, budget: Duration) -> Result<Value, String> {
    let started = Instant::now();
    let from = pose_of(args.get("from").unwrap_or(&Value::Null), "from")?;
    let to = pose_of(args.get("to").unwrap_or(&Value::Null), "to")?;
    let obstacles = obstacles_of(args)?;
    let dwa = dwa_of(args)?;
    let dist = (to.x - from.x).hypot(to.y - from.y);
    if dist > MAX_PLAN_DISTANCE {
        return Err(format!("from and to are {dist:.1} m apart; at most {MAX_PLAN_DISTANCE} m"));
    }
    if let Some(i) = inside(&from, &obstacles, dwa.robot_radius) {
        return Err(format!("from is inside obstacles[{i}] (with the robot's radius)"));
    }
    if let Some(i) = inside(&to, &obstacles, dwa.robot_radius) {
        return Err(format!("to is inside obstacles[{i}] (with the robot's radius)"));
    }
    if dist < 0.01 {
        // Already there: a turn on the spot is the robot's own job.
        let poses = vec![pose_json(from.x, from.y, from.theta_deg), pose_json(to.x, to.y, to.theta_deg)];
        return Ok(json!({ "poses": poses, "t": [0.0, 0.0], "duration": 0.0, "length": round(dist, 4), "compute_ms": 0.0 }));
    }
    let path = straight_reference(from, to, dwa.max_v, 0.2);
    // Long enough for a detour, but bounded.
    let max_time = (3.0 * dist / dwa.max_v + 2.0 * dwa.max_v / dwa.max_accel + 5.0).min(60.0);
    // Coarser than a Ghost rebuild (which drives at the robot's 20 ms loop):
    // a 0.1 s step and a third of the candidates keep a plan well inside its
    // budget on the Arc's Cortex-A7 (an emulated A7 on the pool's Xeon takes
    // about 10x the x86 time), and the route is handed out every 0.1 s
    // anyway. The last pose is replaced by the goal, so 10 cm is close enough.
    let dwa = Dwa { dt: 0.1, sim_dt: 0.1, horizon: 1.2, angle_samples: 16, speed_samples: 3, ..dwa };
    let p = RebuildParams { dwa, max_time, goal_tolerance: 0.1, ..RebuildParams::default() };
    let until = started + budget;
    let driven = drive(&path, &obstacles, &p, &|| Instant::now() >= until || ctx.expired()).map_err(|Cut::OverBudget| {
        format!("no route within {} ms of compute", budget.as_millis())
    })?;
    if !driven.reached_end {
        let left = (to.x - driven.points.last().map_or(from.x, |q| q.x))
            .hypot(to.y - driven.points.last().map_or(from.y, |q| q.y));
        return Err(format!("blocked: no way round the obstacles (stopped {left:.2} m from the goal)"));
    }
    let n = driven.points.len();
    let mut poses = Vec::new();
    let mut ts = Vec::new();
    // One per control period (0.1 s), all but the last.
    for q in &driven.points[..n - 1] {
        poses.push(pose_json(q.x, q.y, q.theta_deg));
        ts.push(round(q.t, 3));
    }
    // The planner stops within 5 cm of the goal and its heading may still be
    // turning: the route ends exactly at `to`, for the robot's own
    // controller to settle on.
    poses.push(pose_json(to.x, to.y, to.theta_deg));
    ts.push(round(driven.points.last().map_or(0.0, |q| q.t), 3));
    let duration = driven.points.last().map_or(0.0, |q| q.t);
    Ok(json!({
        "poses": poses,
        "t": ts,
        "duration": round(duration, 3),
        "length": round(path_length(&driven.points), 4),
        "compute_ms": round(started.elapsed().as_secs_f64() * 1000.0, 3),
    }))
}

fn path_length(points: &[TrajPoint]) -> f64 {
    points.windows(2).map(|w| (w[1].x - w[0].x).hypot(w[1].y - w[0].y)).sum()
}

/// The recorded samples `[{"t", "x", "y", "theta"}]` (s, m, rad).
fn samples_of(args: &Value) -> Result<Vec<Sample>, String> {
    let list = args.get("samples").and_then(Value::as_array).ok_or("samples must be a list")?;
    if list.len() > MAX_SAMPLES {
        return Err(format!("at most {MAX_SAMPLES} samples"));
    }
    list.iter()
        .enumerate()
        .map(|(i, s)| {
            let num = |k: &str| s.get(k).and_then(Value::as_f64).filter(|x| x.is_finite());
            match (num("t"), num("x"), num("y"), num("theta")) {
                (Some(t), Some(x), Some(y), Some(th)) => {
                    Ok(Sample { t, pose: Pose2 { x, y, theta_deg: th.to_degrees() } })
                }
                _ => Err(format!("samples[{i}] must be {{\"t\", \"x\", \"y\", \"theta\"}}")),
            }
        })
        .collect()
}

/// `ghost.smooth`: the `ghostd rebuild` pipeline on a drive sent with the
/// request. Optional: `speed_scale` (0.1–1.5), `max_v`, `max_a`, `robot_radius`.
pub fn smooth(args: &Value, ctx: &Ctx) -> Result<Value, String> {
    let started = Instant::now();
    let raw = samples_of(args)?;
    if raw.len() < 2 {
        return Err(format!("{} samples; at least 2", raw.len()));
    }
    let obstacles = obstacles_of(args)?;
    let dwa = dwa_of(args)?;
    let speed_scale = opt_num(args, "speed_scale", 1.0, 0.1, 1.5)?;
    let (path, stats) = traj_smooth::smooth_with_stats(&raw, &SmoothParams::default());
    if path.points.len() < 2 {
        return Err("the drive does not move: nothing to smooth".into());
    }
    if ctx.expired() {
        return Err("timeout".into());
    }
    let p = RebuildParams { dwa, speed_scale, ..RebuildParams::default() };
    let driven = drive(&path, &obstacles, &p, &|| ctx.expired()).map_err(|Cut::OverBudget| "timeout".to_string())?;
    if !driven.reached_end {
        return Err(format!(
            "blocked before the end of the path ({:.2} of {:.2} m)",
            driven.progress, driven.length
        ));
    }
    let poses: Vec<Value> = driven.points.iter().map(|q| pose_json(q.x, q.y, q.theta_deg)).collect();
    let ts: Vec<Value> = driven.points.iter().map(|q| json!(round(q.t, 3))).collect();
    Ok(json!({
        "poses": poses,
        "t": ts,
        "duration": round(driven.points.last().map_or(0.0, |q| q.t), 3),
        "length": round(path.arc_len, 4),
        "stats": {
            "input_samples": stats.input_samples,
            "kept_samples": stats.kept_samples,
            "slip_samples": stats.slip_samples,
            "path_points": path.points.len(),
        },
        "compute_ms": round(started.elapsed().as_secs_f64() * 1000.0, 3),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx() -> Ctx {
        Ctx::until(Instant::now() + Duration::from_secs(600))
    }

    fn poses(r: &Value) -> Vec<(f64, f64, f64)> {
        r["poses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["x"].as_f64().unwrap(), p["y"].as_f64().unwrap(), p["theta"].as_f64().unwrap()))
            .collect()
    }

    #[test]
    fn a_clear_line_is_planned_end_to_end() {
        let args = json!({"from": {"x": 1.0, "y": 1.0, "theta": 0.0}, "to": {"x": 4.0, "y": 1.0, "theta": 1.0}});
        let r = plan_within(&args, &ctx(), Duration::from_secs(120)).unwrap();
        let p = poses(&r);
        assert_eq!(p[0], (1.0, 1.0, 0.0));
        let last = *p.last().unwrap();
        assert_eq!(last, (4.0, 1.0, 1.0), "it ends at the goal");
        let before = p[p.len() - 2];
        assert!((before.0 - 4.0).abs() < 0.3, "the last planned pose is near it: {before:?}");
        let d = r["duration"].as_f64().unwrap();
        assert!(d > 1.0 && d < 5.0, "3 m at up to 4 m/s, from rest to rest: {d}");
        assert_eq!(r["t"].as_array().unwrap().len(), p.len());
    }

    #[test]
    fn the_route_goes_round_an_obstacle() {
        let args = json!({
            "from": {"x": 0.0, "y": 0.0, "theta": 0.0}, "to": {"x": 6.0, "y": 0.0, "theta": 0.0},
            "obstacles": [{"x": 3.0, "y": 0.0, "r": 0.3}], "robot_radius": 0.4, "max_v": 3.0, "max_a": 4.0
        });
        let r = plan_within(&args, &ctx(), Duration::from_secs(120)).unwrap();
        eprintln!("path.plan, 6 m round one obstacle: {} ms of compute", r["compute_ms"]);
        let p = poses(&r);
        let clearance = p.iter().map(|q| (q.0 - 3.0).hypot(q.1)).fold(f64::INFINITY, f64::min);
        assert!(clearance >= 0.7 - 0.05, "kept clear: {clearance}");
        assert!(p.iter().any(|q| q.1.abs() > 0.5), "it went round");
        let last = *p.last().unwrap();
        assert!((last.0 - 6.0).abs() < 0.06 && last.1.abs() < 0.06, "{last:?}");
    }

    #[test]
    fn a_wall_across_the_way_is_blocked_not_half_a_path() {
        let wall: Vec<Value> = (-20..=20).map(|i| json!({"x": 3.0, "y": i as f64 * 0.3, "r": 0.3})).collect();
        let args = json!({"from": {"x": 0.0, "y": 0.0, "theta": 0.0}, "to": {"x": 6.0, "y": 0.0, "theta": 0.0}, "obstacles": wall});
        // A generous budget: under an emulator this case is slow.
        let e = plan_within(&args, &Ctx::until(Instant::now() + Duration::from_secs(600)), Duration::from_secs(600)).unwrap_err();
        assert!(e.starts_with("blocked"), "{e}");
    }

    #[test]
    fn the_compute_budget_is_kept() {
        let args = json!({"from": {"x": 0.0, "y": 0.0, "theta": 0.0}, "to": {"x": 20.0, "y": 5.0, "theta": 0.0},
            "obstacles": (0..30).map(|i| json!({"x": 2.0 + i as f64 * 0.6, "y": if i % 2 == 0 { 1.5 } else { 3.5 }, "r": 0.4})).collect::<Vec<_>>()});
        let t0 = Instant::now();
        let e = plan_within(&args, &ctx(), Duration::from_millis(1)).unwrap_err();
        assert_eq!(e, "no route within 1 ms of compute");
        assert!(t0.elapsed() < Duration::from_millis(200), "{:?}", t0.elapsed());
        // An expired request stops too.
        let gone = Ctx::until(Instant::now());
        assert!(plan_within(&args, &gone, Duration::from_secs(10)).is_err());
    }

    #[test]
    fn bad_plan_arguments_are_refused() {
        let c = ctx();
        let base = json!({"from": {"x": 0.0, "y": 0.0, "theta": 0.0}, "to": {"x": 1.0, "y": 0.0, "theta": 0.0}});
        let with = |k: &str, v: Value| {
            let mut a = base.clone();
            a[k] = v;
            plan(&a, &c).unwrap_err()
        };
        assert_eq!(plan(&json!({}), &c).unwrap_err(), "from.x must be a number");
        assert_eq!(with("to", json!({"x": 1, "y": "a", "theta": 0})), "to.y must be a number");
        assert_eq!(with("to", json!({"x": 100, "y": 0, "theta": 0})), "from and to are 100.0 m apart; at most 25 m");
        assert_eq!(with("max_v", json!(0)), "max_v must be a number from 0.1 to 6");
        assert_eq!(with("obstacles", json!({})), "obstacles must be a list");
        assert!(with("obstacles", json!([{"x": 0, "y": 0}])).starts_with("obstacles[0] must be"));
        assert!(with("obstacles", json!([{"x": 0, "y": 0, "r": -1}])).starts_with("obstacles[0] must be"));
        assert_eq!(with("obstacles", json!([{"x": 1.0, "y": 0, "r": 0.2}])), "to is inside obstacles[0] (with the robot's radius)");
        assert_eq!(with("obstacles", json!([{"x": 0.1, "y": 0, "r": 0.2}])), "from is inside obstacles[0] (with the robot's radius)");
        let many: Vec<Value> = (0..65).map(|i| json!({"x": 10 + i, "y": 5, "r": 0.1})).collect();
        assert_eq!(with("obstacles", json!(many)), "at most 64 obstacles");
        // Already there: two poses, no time.
        let r = plan(&json!({"from": {"x": 2, "y": 2, "theta": 0}, "to": {"x": 2, "y": 2, "theta": 3}}), &c).unwrap();
        assert_eq!(r["duration"], 0.0);
        assert_eq!(r["poses"].as_array().unwrap().len(), 2);
    }

    /// A recorded drive: along x at 1 m/s with a little noise, 50 Hz.
    fn recording(seconds: f64) -> Vec<Value> {
        let n = (seconds * 50.0) as usize;
        (0..=n)
            .map(|i| {
                let t = i as f64 * 0.02;
                let wobble = if i % 7 == 0 { 0.004 } else { -0.002 };
                json!({"t": t, "x": t, "y": wobble, "theta": 0.3})
            })
            .collect()
    }

    #[test]
    fn a_recorded_drive_is_smoothed_and_resampled() {
        let r = smooth(&json!({"samples": recording(3.0)}), &ctx()).unwrap();
        let p = poses(&r);
        let t = r["t"].as_array().unwrap();
        assert_eq!(p.len(), t.len());
        assert_eq!(t[0], 0.0);
        assert!((t[1].as_f64().unwrap() - 0.02).abs() < 1e-9, "50 Hz like FrcCatalyst's ghosts");
        let last = *p.last().unwrap();
        assert!((last.0 - 3.0).abs() < 0.1 && last.1.abs() < 0.05, "{last:?}");
        assert!(p.iter().all(|q| q.1.abs() < 0.03), "the wobble is gone");
        assert!(p.iter().all(|q| (q.2 - 0.3).abs() < 0.02), "the heading is kept");
        assert_eq!(r["stats"]["input_samples"], 151);
        assert!((r["length"].as_f64().unwrap() - 3.0).abs() < 0.05);
    }

    #[test]
    fn smoothing_goes_round_obstacles_like_ghostd_rebuild() {
        let args = json!({"samples": recording(6.0), "obstacles": [{"x": 3.0, "y": 0.0, "r": 0.2}]});
        let r = smooth(&args, &ctx()).unwrap();
        let p = poses(&r);
        let clearance = p.iter().map(|q| (q.0 - 3.0).hypot(q.1)).fold(f64::INFINITY, f64::min);
        assert!(clearance >= 0.7 - 0.05, "{clearance}");
        // Same pipeline as `ghostd rebuild`: traj-replan's own rebuild agrees.
        let raw: Vec<Sample> = recording(6.0)
            .iter()
            .map(|s| Sample {
                t: s["t"].as_f64().unwrap(),
                pose: Pose2 { x: s["x"].as_f64().unwrap(), y: s["y"].as_f64().unwrap(), theta_deg: 0.3f64.to_degrees() },
            })
            .collect();
        let path = traj_smooth::smooth(&raw, &SmoothParams::default());
        let theirs = traj_replan::rebuild(&path, &[Obstacle::new(3.0, 0.0, 0.2)], &RebuildParams::default());
        assert!(theirs.reached_end);
        let ours = r["duration"].as_f64().unwrap();
        assert!((ours - theirs.duration()).abs() < 0.5, "ours {ours} s, rebuild {} s", theirs.duration());
    }

    #[test]
    fn bad_recordings_are_refused() {
        let c = ctx();
        assert_eq!(smooth(&json!({}), &c).unwrap_err(), "samples must be a list");
        assert_eq!(smooth(&json!({"samples": [{"t": 0, "x": 0, "y": 0, "theta": 0}]}), &c).unwrap_err(), "1 samples; at least 2");
        assert!(smooth(&json!({"samples": [{"t": 0, "x": 0}]}), &c).unwrap_err().starts_with("samples[0] must be"));
        let still: Vec<Value> = (0..50).map(|i| json!({"t": i as f64 * 0.02, "x": 1, "y": 1, "theta": 0})).collect();
        assert_eq!(smooth(&json!({"samples": still}), &c).unwrap_err(), "the drive does not move: nothing to smooth");
        assert_eq!(smooth(&json!({"samples": recording(2.0), "speed_scale": 3}), &c).unwrap_err(), "speed_scale must be a number from 0.1 to 1.5");
        assert_eq!(smooth(&json!({"samples": recording(2.0)}), &Ctx::until(Instant::now())).unwrap_err(), "timeout");
    }
}
