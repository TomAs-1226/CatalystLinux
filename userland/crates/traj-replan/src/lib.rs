//! # traj-replan
//!
//! Catalyst Ghost, stage 3 (see `docs/轨迹重建与合并计算设计.md` §2 and §6.4):
//! a reference path from `traj-smooth` plus obstacles → a trajectory the
//! robot can drive, with speeds.
//!
//! The robots are swerve drives, so everything here is **holonomic**: a
//! command is a field-relative velocity `(vx, vy)` in m/s plus a turn rate
//! `omega` in rad/s, and the heading follows the reference path's heading on
//! its own, whatever direction the robot is travelling in.
//!
//! - [`PurePursuit`]: geometric tracking. Drive toward a look-ahead point on
//!   the path; turn toward the path's heading at the closest point.
//! - [`Dwa`]: a dynamic window. Try velocities reachable within one control
//!   period, simulate each with the acceleration limit, throw away any that
//!   would hit an obstacle (or could not stop before one), and score the rest
//!   on staying on the path, making progress, clearance and direction.
//! - [`rebuild`]: offline, drive the whole path with [`Dwa`] from its start
//!   and record the result as [`TrajPoint`]s with timestamps, ready to write
//!   as an FrcCatalyst ghost CSV ([`RebuiltTrajectory::to_csv`]).
//!
//! Pure geometry: no I/O, `f64` throughout, and an empty path never panics.
//!
//! ```
//! use traj_replan::{rebuild, Obstacle, Pose2, RebuildParams, ReferencePath};
//!
//! // A 6 m straight path along +x, points 5 cm apart, driven at 2 m/s.
//! let points: Vec<Pose2> = (0..=120).map(|i| Pose2 { x: i as f64 * 0.05, y: 0.0, theta_deg: 0.0 }).collect();
//! let n = points.len();
//! let path = ReferencePath { points, curvature: vec![0.0; n], speed: vec![2.0; n], arc_len: 6.0 };
//!
//! // Something sits on it at x = 3 m.
//! let obstacles = [Obstacle::new(3.0, 0.0, 0.2)];
//! let traj = rebuild(&path, &obstacles, &RebuildParams::default());
//! assert!(traj.reached_end);
//! assert!(traj.points.iter().all(|p| (p.x - 3.0).hypot(p.y) >= 0.2 + 0.5));
//! let csv = traj.to_csv(); // FrcCatalyst ghost format: t,x,y,thetaDeg
//! assert!(csv.lines().count() > 1);
//! ```

#![forbid(unsafe_code)]

use ghost_replay::{lerp_angle, wrap_deg, Sample};
pub use traj_smooth::{Pose2, ReferencePath};

const EPS: f64 = 1e-9;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

/// A circular obstacle on the field, metres. The planner inflates it by the
/// robot's radius, so `radius` is the obstacle's own size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Obstacle {
    pub x: f64,
    pub y: f64,
    pub radius: f64,
}

impl Obstacle {
    pub fn new(x: f64, y: f64, radius: f64) -> Self {
        Obstacle { x, y, radius }
    }
}

/// One point of a rebuilt trajectory: time from the start (s), position (m),
/// heading (degrees) and the robot's speed there (m/s).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct TrajPoint {
    pub t: f64,
    pub x: f64,
    pub y: f64,
    pub theta_deg: f64,
    pub v: f64,
}

/// A drive command: field-relative velocity (m/s) and turn rate (rad/s,
/// counter-clockwise positive).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Command {
    pub vx: f64,
    pub vy: f64,
    pub omega: f64,
}

impl Command {
    /// Translational speed, m/s.
    pub fn speed(&self) -> f64 {
        self.vx.hypot(self.vy)
    }
}

/// Where a point sits relative to a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    /// Arc length of the closest point, metres from the path's start.
    pub s: f64,
    /// The closest point on the path.
    pub x: f64,
    pub y: f64,
    /// Distance from the point to the path, metres (≥ 0).
    pub distance: f64,
    /// Signed distance: positive when the point is left of the path's
    /// direction of travel.
    pub lateral: f64,
    /// The reference heading (the recorded robot heading) at the closest
    /// point, degrees.
    pub heading_deg: f64,
    /// The direction the path runs at the closest point, degrees.
    pub tangent_deg: f64,
}

// ---------------------------------------------------------------------------
// Path geometry
// ---------------------------------------------------------------------------

/// A path with its cumulative arc length worked out once.
struct Track<'a> {
    path: &'a ReferencePath,
    cum: Vec<f64>,
}

impl<'a> Track<'a> {
    fn new(path: &'a ReferencePath) -> Option<Self> {
        if path.points.is_empty() {
            return None;
        }
        let mut cum = Vec::with_capacity(path.points.len());
        let mut s = 0.0;
        cum.push(0.0);
        for w in path.points.windows(2) {
            let d = (w[1].x - w[0].x).hypot(w[1].y - w[0].y);
            s += if d.is_finite() { d } else { 0.0 };
            cum.push(s);
        }
        Some(Track { path, cum })
    }

    fn n(&self) -> usize {
        self.cum.len()
    }

    fn len(&self) -> f64 {
        self.cum.last().copied().unwrap_or(0.0)
    }

    /// Segment index and fraction along it for arc length `s` (clamped).
    fn locate(&self, s: f64) -> (usize, f64) {
        let n = self.n();
        if n < 2 {
            return (0, 0.0);
        }
        let s = if s.is_finite() { s.clamp(0.0, self.len()) } else { 0.0 };
        let k = self.cum.partition_point(|&c| c <= s);
        let i = k.saturating_sub(1).min(n - 2);
        let seg = self.cum[i + 1] - self.cum[i];
        let f = if seg > EPS { ((s - self.cum[i]) / seg).clamp(0.0, 1.0) } else { 0.0 };
        (i, f)
    }

    fn point(&self, i: usize, f: f64) -> (f64, f64) {
        let p = &self.path.points;
        let a = p[i];
        match p.get(i + 1) {
            Some(b) => (a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f),
            None => (a.x, a.y),
        }
    }

    fn at(&self, s: f64) -> (f64, f64) {
        let (i, f) = self.locate(s);
        self.point(i, f)
    }

    fn end(&self) -> (f64, f64) {
        let p = self.path.points[self.n() - 1];
        (p.x, p.y)
    }

    fn heading_deg(&self, i: usize, f: f64) -> f64 {
        let p = &self.path.points;
        match p.get(i + 1) {
            Some(b) => wrap_deg(lerp_angle(p[i].theta_deg, b.theta_deg, f)),
            None => wrap_deg(p[i].theta_deg),
        }
    }

    /// Direction of travel along segment `i`, radians. A zero-length segment
    /// borrows the nearest real one; a single point uses its heading.
    fn tangent(&self, i: usize) -> f64 {
        let p = &self.path.points;
        let n = self.n();
        let seg = |j: usize| -> Option<f64> {
            let (a, b) = (p[j], p[j + 1]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            (dx.hypot(dy) > EPS).then(|| dy.atan2(dx))
        };
        if n >= 2 {
            let i = i.min(n - 2);
            for j in (i..n - 1).chain((0..i).rev()) {
                if let Some(a) = seg(j) {
                    return a;
                }
            }
        }
        p[i.min(n - 1)].theta_deg.to_radians()
    }

    /// The path's speed at `s` (m/s), or infinity when the path carries no
    /// usable speed.
    fn speed_at(&self, s: f64) -> f64 {
        let v = &self.path.speed;
        if v.len() != self.n() {
            return f64::INFINITY;
        }
        let (i, f) = self.locate(s);
        let a = v[i];
        let b = v.get(i + 1).copied().unwrap_or(a);
        let x = a + (b - a) * f;
        if x.is_finite() {
            x.max(0.0)
        } else {
            f64::INFINITY
        }
    }

    /// Closest point to `(x, y)` among the segments covering `[lo, hi]`.
    fn project_range(&self, x: f64, y: f64, lo: f64, hi: f64) -> Projection {
        let p = &self.path.points;
        let n = self.n();
        if n < 2 {
            let a = p[0];
            let d = (x - a.x).hypot(y - a.y);
            let tan = a.theta_deg.to_radians();
            let cross = tan.cos() * (y - a.y) - tan.sin() * (x - a.x);
            return Projection {
                s: 0.0,
                x: a.x,
                y: a.y,
                distance: d,
                lateral: if cross < 0.0 { -d } else { d },
                heading_deg: wrap_deg(a.theta_deg),
                tangent_deg: wrap_deg(a.theta_deg),
            };
        }
        let (lo, hi) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        let (i0, _) = self.locate(lo);
        let (i1, _) = self.locate(hi);
        let mut best = (f64::INFINITY, i0, 0.0);
        for i in i0..=i1 {
            let (a, b) = (p[i], p[i + 1]);
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let len2 = dx * dx + dy * dy;
            let t = if len2 > EPS * EPS {
                (((x - a.x) * dx + (y - a.y) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (fx, fy) = (a.x + dx * t, a.y + dy * t);
            let d2 = (x - fx).powi(2) + (y - fy).powi(2);
            if d2 < best.0 {
                best = (d2, i, t);
            }
        }
        let (_, i, t) = best;
        let (fx, fy) = self.point(i, t);
        let d = (x - fx).hypot(y - fy);
        let tan = self.tangent(i);
        let cross = tan.cos() * (y - fy) - tan.sin() * (x - fx);
        Projection {
            s: self.cum[i] + (self.cum[i + 1] - self.cum[i]) * t,
            x: fx,
            y: fy,
            distance: d,
            lateral: if cross < 0.0 { -d } else { d },
            heading_deg: self.heading_deg(i, t),
            tangent_deg: wrap_deg(tan.to_degrees()),
        }
    }

    fn project(&self, x: f64, y: f64) -> Projection {
        self.project_range(x, y, 0.0, self.len())
    }
}

/// Length of the path, metres, measured along its points (not trusted from
/// `arc_len`).
pub fn path_length(path: &ReferencePath) -> f64 {
    Track::new(path).map_or(0.0, |t| t.len())
}

/// The closest point on the whole path to `(x, y)`. `None` for an empty path.
///
/// On a path that crosses itself the closest point can jump between passes;
/// a controller that knows roughly where it is should use [`project_near`].
pub fn project(path: &ReferencePath, x: f64, y: f64) -> Option<Projection> {
    Track::new(path).map(|t| t.project(x, y))
}

/// The closest point to `(x, y)` within `[s_hint - back, s_hint + ahead]`
/// of arc length. `None` for an empty path.
pub fn project_near(
    path: &ReferencePath,
    x: f64,
    y: f64,
    s_hint: f64,
    back: f64,
    ahead: f64,
) -> Option<Projection> {
    Track::new(path).map(|t| t.project_range(x, y, s_hint - back.abs(), s_hint + ahead.abs()))
}

/// The point at arc length `s` (clamped to the path), with the reference
/// heading there. `None` for an empty path.
pub fn sample_at(path: &ReferencePath, s: f64) -> Option<Pose2> {
    Track::new(path).map(|t| {
        let (i, f) = t.locate(s);
        let (x, y) = t.point(i, f);
        Pose2 { x, y, theta_deg: t.heading_deg(i, f) }
    })
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

/// `x` if it is a positive finite number, else `fallback`.
fn positive(x: f64, fallback: f64) -> f64 {
    if x.is_finite() && x > 0.0 {
        x
    } else {
        fallback
    }
}

fn finite_or_zero(x: f64) -> f64 {
    if x.is_finite() {
        x
    } else {
        0.0
    }
}

/// Move the vector `v` toward `target` by at most `max_step`.
fn approach(v: (f64, f64), target: (f64, f64), max_step: f64) -> (f64, f64) {
    let (dx, dy) = (target.0 - v.0, target.1 - v.1);
    let d = dx.hypot(dy);
    if d <= max_step || d < EPS {
        target
    } else {
        (v.0 + dx / d * max_step, v.1 + dy / d * max_step)
    }
}

fn approach1(v: f64, target: f64, max_step: f64) -> f64 {
    v + (target - v).clamp(-max_step, max_step)
}

/// Step along the path used to read its direction, metres.
const GUIDE_STEP: f64 = 0.1;

/// The direction to drive from `p` (closest point at arc length `s`) for a
/// holonomic robot: along the path plus a pull back onto it that would close
/// the gap over `l` metres. On a straight path this is exactly the direction
/// to the look-ahead point `l` ahead; on a curve it does not cut the inside
/// (aiming at a point on the curve settles about `l²κ/2` inside it). Within
/// `l` of the end it points straight at the last point, and its length is
/// then the distance left. `at(s)` gives the path point at arc length `s`.
fn guide(p: (f64, f64), s: f64, l: f64, len: f64, at: &dyn Fn(f64) -> (f64, f64)) -> (f64, f64) {
    if s + l >= len {
        let e = at(len);
        return (e.0 - p.0, e.1 - p.1);
    }
    let foot = at(s);
    // A chord centred on `s` runs parallel to the path at `s`.
    let behind = at((s - 0.5 * GUIDE_STEP).max(0.0));
    let ahead = at((s + 0.5 * GUIDE_STEP).min(len));
    let (tx, ty) = (ahead.0 - behind.0, ahead.1 - behind.1);
    let tn = tx.hypot(ty);
    if tn < EPS {
        let q = at(s + l);
        return (q.0 - p.0, q.1 - p.1);
    }
    (tx / tn + (foot.0 - p.0) / l, ty / tn + (foot.1 - p.1) / l)
}

/// P-control on heading, the short way round, limited to `max_omega`.
fn heading_omega(ref_deg: f64, cur_deg: f64, kp: f64, max_omega: f64) -> f64 {
    let e = wrap_deg(ref_deg - cur_deg).to_radians();
    if !e.is_finite() || !kp.is_finite() {
        return 0.0;
    }
    let m = if max_omega.is_finite() { max_omega.abs() } else { 0.0 };
    (kp * e).clamp(-m, m)
}

fn seg_point_dist(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len2 = dx * dx + dy * dy;
    let t = if len2 > EPS * EPS {
        (((c.0 - a.0) * dx + (c.1 - a.1) * dy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (c.0 - a.0 - dx * t).hypot(c.1 - a.1 - dy * t)
}

/// Clearance of the move `a → b` from every obstacle inflated by
/// `robot_radius`, or `None` if it would come inside one. A robot already
/// inside an inflated obstacle may only move straight out of it.
fn segment_clearance(a: (f64, f64), b: (f64, f64), obstacles: &[Obstacle], robot_radius: f64) -> Option<f64> {
    let mut clear = f64::INFINITY;
    for o in obstacles {
        if !(o.x.is_finite() && o.y.is_finite() && o.radius.is_finite()) {
            continue;
        }
        let r = o.radius.max(0.0) + robot_radius;
        let c = (o.x, o.y);
        let d_start = (a.0 - c.0).hypot(a.1 - c.1);
        let d = seg_point_dist(a, b, c);
        if d_start < r {
            let mv = (b.0 - a.0, b.1 - a.1);
            let outward = (a.0 - c.0) * mv.0 + (a.1 - c.1) * mv.1;
            if mv.0.hypot(mv.1) > EPS && outward > 0.0 {
                clear = clear.min(d - r);
            } else {
                return None;
            }
        } else if d < r {
            return None;
        } else {
            clear = clear.min(d - r);
        }
    }
    Some(clear)
}

// ---------------------------------------------------------------------------
// Pure pursuit
// ---------------------------------------------------------------------------

/// Pure pursuit for a holonomic (swerve) robot.
///
/// Velocity follows the path's direction at the closest point plus a pull
/// back onto the path that would close the gap over the look-ahead distance
/// `lookahead + lookahead_gain·speed` (at most `max_lookahead`). On a
/// straight path that is exactly "drive at the point one look-ahead down the
/// path"; on a curve it keeps to the curve where aiming at a point on it
/// would cut the inside by about `look-ahead²·κ/2`. Within one look-ahead of
/// the end it aims at the last point. Heading is P-controlled toward the path's recorded heading at the closest
/// point, limited to `max_omega`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PurePursuit {
    /// Look-ahead distance at rest, metres.
    pub lookahead: f64,
    /// Extra look-ahead per m/s of speed, seconds.
    pub lookahead_gain: f64,
    /// Longest look-ahead, metres.
    pub max_lookahead: f64,
    /// Heading gain, (rad/s) per rad of heading error.
    pub heading_kp: f64,
    /// Turn-rate limit, rad/s.
    pub max_omega: f64,
}

impl Default for PurePursuit {
    fn default() -> Self {
        PurePursuit {
            lookahead: 0.5,
            lookahead_gain: 0.3,
            max_lookahead: 2.0,
            heading_kp: 4.0,
            max_omega: std::f64::consts::TAU,
        }
    }
}

impl PurePursuit {
    /// Look-ahead distance at `speed`, metres.
    pub fn lookahead_for(&self, speed: f64) -> f64 {
        let base = finite_or_zero(self.lookahead).max(0.0);
        let l = base + finite_or_zero(self.lookahead_gain).max(0.0) * finite_or_zero(speed).abs();
        l.min(finite_or_zero(self.max_lookahead).max(base))
    }

    /// The command for `pose` driving at `speed` (m/s) along `path`. Near the
    /// end the speed falls off in proportion to the distance left, so the
    /// robot settles on the last point. An empty path gives a zero command.
    pub fn command(&self, path: &ReferencePath, pose: Pose2, speed: f64) -> Command {
        match Track::new(path) {
            Some(t) => {
                let proj = t.project(pose.x, pose.y);
                self.command_on(&t, pose, speed, &proj)
            }
            None => Command::default(),
        }
    }

    /// As [`command`](Self::command), but only looks for the closest point
    /// from 1 m behind arc length `s_hint` to the look-ahead plus 1 m ahead
    /// of it (for paths that cross themselves).
    pub fn command_near(&self, path: &ReferencePath, pose: Pose2, speed: f64, s_hint: f64) -> Command {
        match Track::new(path) {
            Some(t) => {
                let l = self.lookahead_for(speed);
                let proj = t.project_range(pose.x, pose.y, s_hint - 1.0, s_hint + 1.0 + l);
                self.command_on(&t, pose, speed, &proj)
            }
            None => Command::default(),
        }
    }

    fn command_on(&self, t: &Track, pose: Pose2, speed: f64, proj: &Projection) -> Command {
        let speed = finite_or_zero(speed).abs();
        let l = self.lookahead_for(speed).max(1e-3);
        let at_end = proj.s + l >= t.len();
        let (dx, dy) = guide((pose.x, pose.y), proj.s, l, t.len(), &|s| t.at(s));
        let d = dx.hypot(dy);
        let (vx, vy) = if d < 1e-6 || !d.is_finite() {
            (0.0, 0.0)
        } else {
            // Near the end, `guide` points straight at the last point and
            // its length is the distance left: slow down in proportion.
            let mag = if at_end { speed * (d / l).min(1.0) } else { speed };
            (dx / d * mag, dy / d * mag)
        };
        Command {
            vx,
            vy,
            omega: heading_omega(proj.heading_deg, pose.theta_deg, self.heading_kp, self.max_omega),
        }
    }
}

// ---------------------------------------------------------------------------
// Dynamic window
// ---------------------------------------------------------------------------

/// How [`Dwa`] weighs the candidates. Higher scores win.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DwaWeights {
    /// Penalty per metre of distance from the path at the scoring point
    /// (the path as bent round obstacles, see [`Dwa`]).
    pub path: f64,
    /// Reward for progress along the path, normalised so that driving the
    /// path at the desired speed scores about 1.
    pub progress: f64,
    /// Reward for pointing the velocity at the look-ahead point (cosine).
    pub heading: f64,
    /// Reward for clearance from obstacles, normalised by `clearance_cap`.
    pub clearance: f64,
    /// Penalty for differing from the desired speed, normalised by `max_v`.
    pub speed: f64,
}

impl Default for DwaWeights {
    fn default() -> Self {
        DwaWeights { path: 0.5, progress: 0.5, heading: 2.0, clearance: 0.3, speed: 1.0 }
    }
}

/// A dynamic-window planner for a holonomic robot.
///
/// Each call samples target velocities over the disc `|v| ≤ v_des`, turns
/// each into the command actually reachable within `dt` (`max_accel`), and
/// simulates that target for `horizon` seconds, accelerating toward it, plus
/// the distance needed to stop afterwards. Any candidate whose simulated
/// motion comes inside an obstacle inflated by `robot_radius` is rejected;
/// the rest are scored with [`DwaWeights`] against the reference bent
/// sideways round any obstacle on it (so the robot steers round early rather
/// than stopping in front of it). Heading is not sampled: the
/// robot is treated as a circle, so heading cannot cause a collision and is
/// P-controlled toward the path's heading (limited by `max_omega` and
/// `max_alpha`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dwa {
    /// Top speed, m/s.
    pub max_v: f64,
    /// Translational acceleration limit (magnitude of the vector), m/s².
    pub max_accel: f64,
    /// Turn-rate limit, rad/s.
    pub max_omega: f64,
    /// Turn-rate change limit, rad/s².
    pub max_alpha: f64,
    /// Heading gain, (rad/s) per rad of heading error.
    pub heading_kp: f64,
    /// Control period: one command lasts this long, s.
    pub dt: f64,
    /// How far ahead each candidate is simulated, s.
    pub horizon: f64,
    /// Step of that simulation after the first `dt`, s.
    pub sim_dt: f64,
    /// Robot radius every obstacle is inflated by, m (half the bumper
    /// diagonal for a square robot).
    pub robot_radius: f64,
    /// Look-ahead distance at rest, m.
    pub lookahead: f64,
    /// Extra look-ahead per m/s of speed, s.
    pub lookahead_gain: f64,
    /// Lowest desired speed away from the end of the path, m/s (so a path
    /// recorded from a standstill still gets going).
    pub min_speed: f64,
    /// Clearance beyond which more room earns nothing, m.
    pub clearance_cap: f64,
    /// Extra room the detoured reference keeps from an inflated obstacle, m.
    pub detour_margin: f64,
    /// Speeds sampled between 0 and the desired speed.
    pub speed_samples: usize,
    /// Directions sampled around the circle.
    pub angle_samples: usize,
    pub weights: DwaWeights,
}

impl Default for Dwa {
    fn default() -> Self {
        Dwa {
            max_v: 4.0,
            max_accel: 3.0,
            max_omega: std::f64::consts::TAU,
            max_alpha: 4.0 * std::f64::consts::PI,
            heading_kp: 4.0,
            dt: 0.02,
            horizon: 1.5,
            sim_dt: 0.05,
            robot_radius: 0.5,
            lookahead: 0.6,
            lookahead_gain: 0.3,
            min_speed: 0.3,
            clearance_cap: 1.0,
            detour_margin: 0.15,
            speed_samples: 5,
            angle_samples: 32,
            weights: DwaWeights::default(),
        }
    }
}

/// One simulated candidate that did not collide.
struct Rollout {
    /// The command for the first `dt`.
    first: (f64, f64),
    clearance: f64,
    /// Where it is at half the scoring time and at the scoring time, with
    /// its projection on the path when it has one.
    mid: ((f64, f64), Option<Projection>),
    eval: ((f64, f64), Option<Projection>),
}

/// A velocity given in the path's frame at `pr` (along, left) in the field frame.
fn path_to_field(v: (f64, f64), pr: &Projection) -> (f64, f64) {
    let a = pr.tangent_deg.to_radians();
    let (c, s) = (a.cos(), a.sin());
    (v.0 * c - v.1 * s, v.0 * s + v.1 * c)
}

/// The field-frame velocity `v` in the path's frame at `pr` (along, left).
fn field_to_path(v: (f64, f64), pr: &Projection) -> (f64, f64) {
    let a = pr.tangent_deg.to_radians();
    let (c, s) = (a.cos(), a.sin());
    (v.0 * c + v.1 * s, -v.0 * s + v.1 * c)
}

impl Dwa {
    fn dt(&self) -> f64 {
        positive(self.dt, 0.02)
    }

    fn accel(&self) -> f64 {
        positive(self.max_accel, 3.0)
    }

    fn vmax(&self) -> f64 {
        positive(self.max_v, 4.0)
    }

    fn radius(&self) -> f64 {
        finite_or_zero(self.robot_radius).max(0.0)
    }

    fn lookahead_for(&self, speed: f64) -> f64 {
        finite_or_zero(self.lookahead).max(0.0) + finite_or_zero(self.lookahead_gain).max(0.0) * speed
    }

    /// The point at arc length `s`, pushed sideways out of any obstacle
    /// (inflated by the robot radius plus `detour_margin`) it falls inside:
    /// away from the obstacle's centre, or to the left when the centre is on
    /// the path. This bends the reference into a detour, so the scoring
    /// steers round an obstacle instead of stopping in front of it.
    fn detoured(&self, t: &Track, s: f64, obstacles: &[Obstacle]) -> (f64, f64) {
        let (i, f) = t.locate(s);
        let q = t.point(i, f);
        if obstacles.is_empty() {
            return q;
        }
        let tan = t.tangent(i);
        let n = (-tan.sin(), tan.cos());
        let extra = self.radius() + finite_or_zero(self.detour_margin).max(0.0);
        let mut off = 0.0;
        for _ in 0..4 {
            let mut moved = false;
            for o in obstacles {
                if !(o.x.is_finite() && o.y.is_finite() && o.radius.is_finite()) {
                    continue;
                }
                let r = o.radius.max(0.0) + extra;
                let w = (q.0 + n.0 * off - o.x, q.1 + n.1 * off - o.y);
                let w2 = w.0 * w.0 + w.1 * w.1;
                if w2 >= r * r {
                    continue;
                }
                let wn = w.0 * n.0 + w.1 * n.1;
                let root = (wn * wn - w2 + r * r).max(0.0).sqrt();
                let centre_left = (o.x - q.0) * n.0 + (o.y - q.1) * n.1 > 1e-9;
                off += if centre_left { -wn - root } else { -wn + root };
                moved = true;
            }
            if !moved {
                break;
            }
        }
        (q.0 + n.0 * off, q.1 + n.1 * off)
    }

    /// The best command for the next `dt`, or `None` when every candidate
    /// would hit an obstacle (the caller should stop or replan). `current` is
    /// the command now being driven. On an empty path the robot brakes.
    ///
    /// The closest point is searched over the whole path; use
    /// [`plan_near`](Self::plan_near) on a path that crosses itself.
    pub fn plan(&self, pose: Pose2, current: Command, path: &ReferencePath, obstacles: &[Obstacle]) -> Option<Command> {
        match Track::new(path) {
            Some(t) => self.plan_on(&t, pose, current, obstacles, None).map(|(c, _)| c),
            None => self.brake(pose, current, obstacles),
        }
    }

    /// As [`plan`](Self::plan), but looks for the closest point only near arc
    /// length `s_hint` (from 1 m behind to the look-ahead plus 1 m ahead).
    pub fn plan_near(
        &self,
        pose: Pose2,
        current: Command,
        path: &ReferencePath,
        obstacles: &[Obstacle],
        s_hint: f64,
    ) -> Option<Command> {
        match Track::new(path) {
            Some(t) => self.plan_on(&t, pose, current, obstacles, Some(s_hint)).map(|(c, _)| c),
            None => self.brake(pose, current, obstacles),
        }
    }

    fn omega_toward(&self, current: f64, desired: f64) -> f64 {
        let alpha = positive(self.max_alpha, f64::INFINITY);
        approach1(finite_or_zero(current), desired, alpha * self.dt())
    }

    fn brake(&self, pose: Pose2, current: Command, obstacles: &[Obstacle]) -> Option<Command> {
        let v0 = (finite_or_zero(current.vx), finite_or_zero(current.vy));
        let p = (pose.x, pose.y);
        self.rollout(p, v0, (0.0, 0.0), None, self.horizon, obstacles)?;
        let (vx, vy) = approach(v0, (0.0, 0.0), self.accel() * self.dt());
        Some(Command { vx, vy, omega: self.omega_toward(current.omega, 0.0) })
    }

    /// Simulate driving toward `target` from `p` at `v0`, accelerating at
    /// most `max_accel`. With a `frame` (the track and the projection of
    /// `p`), `target` is in the path's frame (along, left) and turns with the
    /// path as the simulated robot moves along it, so "follow the path at
    /// this speed and this sideways drift" stays on a curve. Without one it
    /// is a field-frame velocity. `None` on a collision.
    fn rollout(
        &self,
        p: (f64, f64),
        v0: (f64, f64),
        target: (f64, f64),
        frame: Option<(&Track, &Projection)>,
        t_eval: f64,
        obstacles: &[Obstacle],
    ) -> Option<Rollout> {
        let a = self.accel();
        let dt = self.dt();
        let horizon = positive(self.horizon, dt);
        let sim_dt = positive(self.sim_dt, dt);
        let rr = self.radius();
        let vmax = self.vmax();
        let mut pr = frame.map(|(_, p0)| *p0);
        let field = |pr: &Option<Projection>| match pr {
            Some(q) => path_to_field(target, q),
            None => target,
        };
        let mut v = approach(v0, field(&pr), a * dt);
        let first = v;
        let mut pos = p;
        let mut t = 0.0;
        let mut step = dt;
        let mut clearance = f64::INFINITY;
        let mut eval = None;
        let mut mid = None;
        loop {
            let next = (pos.0 + v.0 * step, pos.1 + v.1 * step);
            clearance = clearance.min(segment_clearance(pos, next, obstacles, rr)?);
            t += step;
            pos = next;
            if let (Some((trk, _)), Some(q)) = (frame, pr) {
                let reach = v.0.hypot(v.1).min(vmax) * step + 0.25;
                pr = Some(trk.project_range(pos.0, pos.1, q.s - reach, q.s + reach));
            }
            if mid.is_none() && t >= 0.5 * t_eval - 1e-12 {
                mid = Some((pos, pr));
            }
            if eval.is_none() && t >= t_eval - 1e-12 {
                eval = Some((pos, pr));
            }
            if t >= horizon - 1e-12 {
                break;
            }
            step = sim_dt.min(horizon - t);
            v = approach(v, field(&pr), a * step);
        }
        // It must also be able to stop afterwards.
        let sp = v.0.hypot(v.1);
        if sp > EPS {
            let d = sp * sp / (2.0 * a);
            let tail = (pos.0 + v.0 / sp * d, pos.1 + v.1 / sp * d);
            clearance = clearance.min(segment_clearance(pos, tail, obstacles, rr)?);
        }
        Some(Rollout {
            first,
            clearance,
            mid: mid.unwrap_or((pos, pr)),
            eval: eval.unwrap_or((pos, pr)),
        })
    }

    /// Plan on a prepared track; also returns where the robot projected.
    fn plan_on(
        &self,
        t: &Track,
        pose: Pose2,
        current: Command,
        obstacles: &[Obstacle],
        s_hint: Option<f64>,
    ) -> Option<(Command, Projection)> {
        let dt = self.dt();
        let a = self.accel();
        let vmax = self.vmax();
        let horizon = positive(self.horizon, dt);
        let p = (pose.x, pose.y);
        let v0 = (finite_or_zero(current.vx), finite_or_zero(current.vy));
        let cur_speed = v0.0.hypot(v0.1);
        let l = self.lookahead_for(cur_speed).max(1e-3);

        let proj = match s_hint {
            Some(s) if s.is_finite() => t.project_range(p.0, p.1, s - 1.0, s + 1.0 + l),
            _ => t.project(p.0, p.1),
        };
        let len = t.len();
        let (ex, ey) = t.end();
        let rem = (len - proj.s).max((ex - p.0).hypot(ey - p.1)).max(0.0);

        let mut v_des = t.speed_at(proj.s);
        if !v_des.is_finite() {
            v_des = vmax;
        }
        let v_des = v_des
            .max(finite_or_zero(self.min_speed).max(0.0))
            .min(vmax)
            .min((2.0 * a * rem).sqrt());

        let (dx, dy) = guide(p, proj.s, l, len, &|s| self.detoured(t, s, obstacles));
        let dl = dx.hypot(dy);
        let dir = if dl > EPS { Some((dx / dl, dy / dl)) } else { None };
        let t_eval = if v_des > EPS { (l.max(0.1) / v_des).clamp(dt, horizon) } else { horizon };
        let norm = (v_des * t_eval).max(0.05);

        // Targets in the path's frame (along, left).
        let ns = self.speed_samples.max(1);
        let na = self.angle_samples.max(1);
        let mut targets = Vec::with_capacity(2 + ns * na);
        targets.push((0.0, 0.0));
        let track_dir = dir.map(|d| field_to_path(d, &proj));
        if let Some(d) = track_dir {
            targets.push((d.0 * v_des, d.1 * v_des));
        }
        for k in 1..=ns {
            let mag = v_des * k as f64 / ns as f64;
            if mag <= EPS {
                continue;
            }
            for j in 0..na {
                let ang = std::f64::consts::TAU * j as f64 / na as f64;
                targets.push((mag * ang.cos(), mag * ang.sin()));
            }
        }

        let w = self.weights;
        let cap = positive(self.clearance_cap, 1.0);
        let mut best: Option<(f64, (f64, f64))> = None;
        for &target in &targets {
            let Some(r) = self.rollout(p, v0, target, Some((t, &proj)), t_eval, obstacles) else {
                continue;
            };
            // Off the (detoured) path halfway and at the scoring point.
            let off = |(pt, pr): ((f64, f64), Option<Projection>)| -> (f64, f64) {
                let pr = pr.unwrap_or(proj);
                let d = if obstacles.is_empty() {
                    pr.distance
                } else {
                    let q = self.detoured(t, pr.s, obstacles);
                    (pt.0 - q.0).hypot(pt.1 - q.1)
                };
                (d, pr.s)
            };
            let (off_mid, _) = off(r.mid);
            let (off_end, s_end) = off(r.eval);
            let off_path = 0.5 * (off_mid + off_end);
            let progress = (s_end - proj.s) / norm;
            let tmag = target.0.hypot(target.1);
            let heading = match track_dir {
                Some(d) if tmag > EPS => (target.0 * d.0 + target.1 * d.1) / tmag,
                _ => 0.0,
            };
            let clear = r.clearance.clamp(-cap, cap) / cap;
            let speed_err = (tmag - v_des).abs() / vmax;
            let score = w.progress * progress - w.path * off_path + w.heading * heading + w.clearance * clear
                - w.speed * speed_err;
            let better = match best {
                None => true,
                Some((b, _)) => score > b + 1e-12,
            };
            if better {
                best = Some((score, r.first));
            }
        }

        let (_, (vx, vy)) = best?;
        let desired = heading_omega(proj.heading_deg, pose.theta_deg, self.heading_kp, self.max_omega);
        let omega = self.omega_toward(current.omega, desired);
        Some((Command { vx, vy, omega }, proj))
    }
}

// ---------------------------------------------------------------------------
// Offline rebuild
// ---------------------------------------------------------------------------

/// Settings for [`rebuild`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RebuildParams {
    /// The planner, which also gives the speed and acceleration limits.
    pub dwa: Dwa,
    /// Multiplies the recorded speed: below 1 for practice, 1 to keep the
    /// lead driver's pace.
    pub speed_scale: f64,
    /// Lateral acceleration limit for the speed profile: `v ≤ √(a/|κ|)`, m/s².
    pub max_lat_accel: f64,
    /// Done when this close to the last point (and that far along), m.
    pub goal_tolerance: f64,
    /// Give up after this much simulated time, s.
    pub max_time: f64,
    /// Give up after this long without progress along the path, s.
    pub stall_time: f64,
}

impl Default for RebuildParams {
    fn default() -> Self {
        RebuildParams {
            dwa: Dwa::default(),
            speed_scale: 1.0,
            max_lat_accel: 3.0,
            goal_tolerance: 0.05,
            max_time: 60.0,
            stall_time: 2.0,
        }
    }
}

/// A driven trajectory: the result of [`rebuild`].
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RebuiltTrajectory {
    /// One point per control period, from `t = 0` at the path's start.
    pub points: Vec<TrajPoint>,
    /// Whether the robot reached the end of the path. `false` means it was
    /// blocked, stalled or ran out of time; `points` then ends where it gave up.
    pub reached_end: bool,
}

impl RebuiltTrajectory {
    /// Time of the last point, s.
    pub fn duration(&self) -> f64 {
        self.points.last().map_or(0.0, |p| p.t)
    }

    /// The points as ghost samples (`t, x, y, thetaDeg`).
    pub fn samples(&self) -> Vec<Sample> {
        self.points
            .iter()
            .map(|p| Sample { t: p.t, pose: Pose2 { x: p.x, y: p.y, theta_deg: p.theta_deg } })
            .collect()
    }

    /// The FrcCatalyst ghost CSV text (`t,x,y,thetaDeg`), the same format
    /// `ghost_replay::to_csv` writes. Writing it to a file is the caller's job.
    pub fn to_csv(&self) -> String {
        ghost_replay::to_csv(&self.samples())
    }
}

/// The target speed at each point of `path`, m/s: the recorded speed times
/// `speed_scale`, capped by `dwa.max_v` and by `√(max_lat_accel/|κ|)`, then
/// limited so that speeding up and slowing down fit in what `dwa.max_accel`
/// leaves after the turn's own `v²|κ|` (the friction circle). It starts and
/// ends at rest.
/// A path without a speed per point is treated as "as fast as allowed".
pub fn speed_profile(path: &ReferencePath, p: &RebuildParams) -> Vec<f64> {
    let Some(t) = Track::new(path) else {
        return Vec::new();
    };
    let n = t.n();
    let vmax = p.dwa.vmax();
    let a = p.dwa.accel();
    let scale = finite_or_zero(p.speed_scale).max(0.0);
    let a_lat = positive(p.max_lat_accel, f64::INFINITY);
    let has_speed = path.speed.len() == n;
    let kappa = |i: usize| -> f64 {
        path.curvature.get(i).copied().filter(|k| k.is_finite()).map_or(0.0, f64::abs)
    };
    // What is left of the acceleration limit for speeding up or slowing down
    // once the turn at speed `v` has taken its share (the friction circle).
    let a_tan = |v: f64, k: f64| -> f64 {
        let lat = v * v * k;
        (a * a - lat * lat).max(0.0).sqrt()
    };
    let mut v: Vec<f64> = (0..n)
        .map(|i| {
            let mut x = vmax;
            if has_speed && path.speed[i].is_finite() {
                x = x.min(scale * path.speed[i].max(0.0));
            }
            let k = kappa(i);
            if k > EPS {
                x = x.min((a_lat / k).sqrt());
            }
            x
        })
        .collect();
    // Start and end at rest.
    v[0] = 0.0;
    v[n - 1] = 0.0;
    for i in 1..n {
        let ds = t.cum[i] - t.cum[i - 1];
        let at = a_tan(v[i - 1], kappa(i - 1).max(kappa(i)));
        v[i] = v[i].min((v[i - 1] * v[i - 1] + 2.0 * at * ds).sqrt());
    }
    for i in (0..n - 1).rev() {
        let ds = t.cum[i + 1] - t.cum[i];
        let at = a_tan(v[i + 1], kappa(i).max(kappa(i + 1)));
        v[i] = v[i].min((v[i + 1] * v[i + 1] + 2.0 * at * ds).sqrt());
    }
    v
}

/// Drive `path` around `obstacles` with the DWA, offline, from the path's
/// first pose at rest, following the [`speed_profile`]. One [`TrajPoint`] per
/// `dwa.dt`. An empty path gives an empty trajectory.
pub fn rebuild(path: &ReferencePath, obstacles: &[Obstacle], p: &RebuildParams) -> RebuiltTrajectory {
    if path.points.is_empty() {
        return RebuiltTrajectory::default();
    }
    let profiled = ReferencePath { speed: speed_profile(path, p), ..path.clone() };
    let Some(track) = Track::new(&profiled) else {
        return RebuiltTrajectory::default();
    };
    let dwa = &p.dwa;
    let dt = dwa.dt();
    let tol = finite_or_zero(p.goal_tolerance).max(1e-3);
    let max_time = positive(p.max_time, 60.0);
    let stall_time = positive(p.stall_time, 2.0);
    let max_steps = (max_time / dt).ceil().min(10_000_000.0) as usize;

    let start = profiled.points[0];
    let mut pose = Pose2 { x: start.x, y: start.y, theta_deg: wrap_deg(finite_or_zero(start.theta_deg)) };
    let mut cmd = Command::default();
    let mut t = 0.0;
    let mut s = 0.0;
    let mut best_s = 0.0;
    let mut last_progress = 0.0;
    let mut points = vec![TrajPoint { t, x: pose.x, y: pose.y, theta_deg: pose.theta_deg, v: 0.0 }];
    let len = track.len();
    let (ex, ey) = track.end();
    let mut reached_end = false;

    for _ in 0..max_steps {
        if len - s <= tol && (ex - pose.x).hypot(ey - pose.y) <= tol {
            reached_end = true;
            break;
        }
        let Some((c, proj)) = dwa.plan_on(&track, pose, cmd, obstacles, Some(s)) else {
            break;
        };
        s = proj.s;
        if s > best_s + 0.02 {
            best_s = s;
            last_progress = t;
        } else if t - last_progress > stall_time {
            break;
        }
        pose.x += c.vx * dt;
        pose.y += c.vy * dt;
        pose.theta_deg = wrap_deg(pose.theta_deg + c.omega.to_degrees() * dt);
        t += dt;
        cmd = c;
        points.push(TrajPoint { t, x: pose.x, y: pose.y, theta_deg: pose.theta_deg, v: c.speed() });
    }
    if !reached_end {
        // The loop may have stopped just as the robot arrived.
        let proj = track.project_range(pose.x, pose.y, s - 1.0, s + 1.0);
        reached_end = len - proj.s <= tol && (ex - pose.x).hypot(ey - pose.y) <= tol;
    }
    RebuiltTrajectory { points, reached_end }
}

#[cfg(test)]
mod tests;
