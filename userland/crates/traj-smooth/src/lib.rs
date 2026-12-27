//! # traj-smooth
//!
//! Catalyst Ghost, stage 1 (see `docs/轨迹重建与合并计算设计.md` §2 and §6.2):
//! turn a recorded drive — a `ghosts/<name>.csv` read by `ghost-replay`, with
//! odometry noise, wheel-slip jumps and uneven sampling — into a
//! [`ReferencePath`]: points equally spaced along the path, with a continuous
//! curvature, the robot's heading and the lead driver's speed at each point.
//!
//! The pipeline, in [`smooth`]:
//!
//! 1. drop samples whose time does not increase (duplicates, clock steps back)
//!    and samples with a non-finite value;
//! 2. median (Hampel) filter on `x`, `y` and the unwrapped heading over
//!    `median_window` points: outliers are replaced by the window median, the
//!    rest pass through untouched;
//! 3. re-time onto an even grid at the recording's usual step;
//! 4. slip detection: a point whose lateral acceleration (from the
//!    time-parameterised path) exceeds `slip_accel_thresh` gets a low weight;
//! 5. weighted smoothing in time (a Whittaker–Eilers penalised least-squares
//!    smoother: the low-weight points are pulled onto the path their
//!    neighbours draw), then once more along the path in metres, so the
//!    shape is equally clean at any driving speed;
//! 6. a cubic spline through the smoothed shape, parameterised by distance,
//!    so curvature is continuous;
//! 7. resampling at equal arc length along that spline, with the signed
//!    curvature, the heading and the recorded speed at each point.
//!
//! The robots are swerve (holonomic): the heading is **not** the direction of
//! travel. It is smoothed as its own channel and interpolated the short way
//! round; it is never derived from the path tangent.
//!
//! Pure geometry: no I/O, std only, `f64` throughout.
//!
//! ```
//! use ghost_replay::{Pose, Sample};
//! use traj_smooth::{smooth, SmoothParams};
//!
//! // A 2 m drive along x at 1 m/s, sampled at 50 Hz, heading held at 90°.
//! let raw: Vec<Sample> = (0..=100)
//!     .map(|i| {
//!         let t = i as f64 * 0.02;
//!         Sample { t, pose: Pose { x: t, y: 0.0, theta_deg: 90.0 } }
//!     })
//!     .collect();
//! let path = smooth(&raw, &SmoothParams::default());
//! assert!((path.arc_len - 2.0).abs() < 0.01);
//! let p = path.project(&Pose { x: 1.0, y: 0.1, theta_deg: 95.0 }).unwrap();
//! assert!((p.s - 1.0).abs() < 0.01);
//! assert!((p.lateral_error - 0.1).abs() < 1e-6);
//! assert!((p.heading_error_deg - 5.0).abs() < 0.5);
//! ```

#![forbid(unsafe_code)]

use ghost_replay::{wrap_deg, Sample};

/// A pose: metres and degrees, the same type `ghost-replay` reads and writes.
pub use ghost_replay::Pose as Pose2;

/// Smoothing parameters.
#[derive(Debug, Clone)]
pub struct SmoothParams {
    /// Spacing of the resampled points along the path, metres (e.g. 0.05).
    /// The actual spacing is `arc_len / ceil(arc_len / resample_arc)`, so it is
    /// equal everywhere and never more than this. Non-positive or non-finite
    /// values fall back to the default.
    pub resample_arc: f64,
    /// Median (Hampel outlier) filter window, in points (odd; an even value
    /// is rounded up, 0 or 1 turns the filter off). It also sets the strength
    /// of the smoother in time: λ = window⁴ / 16 (see the README).
    pub median_window: usize,
    /// Lateral acceleration above which a point is treated as a slip, m/s².
    /// Non-positive or non-finite values turn slip detection off.
    pub slip_accel_thresh: f64,
}

impl Default for SmoothParams {
    /// 5 cm spacing, a 5-point median, and a 12 m/s² slip threshold (about
    /// 1.2 g: more lateral acceleration than carpet traction can give an FRC
    /// chassis, so a recording that shows more is a slip or an odometry jump).
    fn default() -> Self {
        SmoothParams { resample_arc: 0.05, median_window: 5, slip_accel_thresh: 12.0 }
    }
}

/// A rebuilt reference path: points evenly spaced along it, with curvature.
///
/// Invariant (what [`smooth`] produces and the methods rely on): `points`,
/// `curvature` and `speed` have the same length, and the points are equally
/// spaced, `arc_len / (points.len() - 1)` apart along the path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReferencePath {
    /// Points, `resample_arc` apart.
    pub points: Vec<Pose2>,
    /// Curvature at each point, 1/m (positive turning left).
    pub curvature: Vec<f64>,
    /// The lead driver's speed at each point, m/s, from the recording's
    /// timing (so a replay can keep the driver's pace).
    pub speed: Vec<f64>,
    /// Total length, metres.
    pub arc_len: f64,
}

/// What [`smooth_with_stats`] did with the input.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SmoothStats {
    /// Samples passed in.
    pub input_samples: usize,
    /// Samples kept after dropping non-increasing times and non-finite values.
    pub kept_samples: usize,
    /// Points flagged as slips (lateral acceleration over the threshold),
    /// counted on the evenly re-timed series, which has about as many points
    /// as were kept.
    pub slip_samples: usize,
}

/// A pose projected onto a [`ReferencePath`]: where along the path it is and
/// how far off it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    /// Arc length of the nearest point on the path, metres from the start.
    pub s: f64,
    /// Index of the path point at or before `s` (the start of the segment).
    pub index: usize,
    /// The reference pose at `s` (position on the path, interpolated heading).
    pub point: Pose2,
    /// Straight-line distance from the pose to the nearest path point, metres.
    pub distance: f64,
    /// Signed cross-track error, metres: positive when the pose is to the left
    /// of the direction of travel. 0 on a single-point path (use `distance`).
    pub lateral_error: f64,
    /// `pose.theta_deg − reference heading`, wrapped into (-180, 180].
    pub heading_error_deg: f64,
}

/// Interpolate between two headings (degrees) the short way round, with
/// `ghost_replay::lerp_angle`'s semantics, the result wrapped into (-180, 180].
/// `lerp_angle(350.0, 10.0, 0.5)` is `0.0`, not `180.0`.
pub fn lerp_angle(a_deg: f64, b_deg: f64, t: f64) -> f64 {
    wrap_deg(ghost_replay::lerp_angle(a_deg, b_deg, t))
}

/// Turn a recording into a reference path. See the crate docs for the pipeline.
///
/// Takes timed samples (not bare poses, as the design sketch had it): slip
/// detection and the driver's speed both need the time.
///
/// Never panics. Empty input (or nothing valid in it) gives an empty path; a
/// single sample, or a robot that stood still or only spun in place, gives a
/// one-point path (the smoothed start pose, curvature 0, speed 0, length 0).
pub fn smooth(raw: &[Sample], p: &SmoothParams) -> ReferencePath {
    smooth_with_stats(raw, p).0
}

/// [`smooth`], also returning what it dropped and flagged.
pub fn smooth_with_stats(raw: &[Sample], p: &SmoothParams) -> (ReferencePath, SmoothStats) {
    let arc = if p.resample_arc.is_finite() && p.resample_arc > 0.0 {
        p.resample_arc
    } else {
        SmoothParams::default().resample_arc
    };
    let window = p.median_window.max(1) | 1;
    let thresh = if p.slip_accel_thresh.is_finite() && p.slip_accel_thresh > 0.0 {
        p.slip_accel_thresh
    } else {
        f64::INFINITY
    };

    let samples = clean(raw);
    let mut stats = SmoothStats {
        input_samples: raw.len(),
        kept_samples: samples.len(),
        slip_samples: 0,
    };
    match samples.len() {
        0 => return (ReferencePath::default(), stats),
        1 => return (single(samples[0].pose), stats),
        _ => {}
    }

    // 1. Channels; the heading unwrapped so 359° → 1° is a 2° step.
    let t: Vec<f64> = samples.iter().map(|s| s.t).collect();
    let x: Vec<f64> = samples.iter().map(|s| s.pose.x).collect();
    let y: Vec<f64> = samples.iter().map(|s| s.pose.y).collect();
    let h = unwrap_deg(samples.iter().map(|s| s.pose.theta_deg));

    // 2. Median (Hampel): replace only the outliers, so a clean curve is not
    //    bent by taking x and y medians from different samples.
    let xm = hampel_filter(&x, window, arc / 10.0);
    let ym = hampel_filter(&y, window, arc / 10.0);
    let hm = hampel_filter(&h, window, HEADING_OUTLIER_DEG);

    // Re-time onto an even grid at the recording's usual step, so uneven
    // sampling cannot read as roughness in the smoother.
    let mut dts: Vec<f64> = t.windows(2).map(|p| p[1] - p[0]).collect();
    dts.sort_by(f64::total_cmp);
    let (tg, ch) = regrid(&t, dts[dts.len() / 2], &[&xm, &ym, &hm], 20 * t.len() + 16);
    let (xg, yg, hg) = (&ch[0], &ch[1], &ch[2]);

    // 3. Slip weights.
    let w = slip_weights(&tg, xg, yg, thresh);
    stats.slip_samples = w.iter().filter(|&&wi| wi < 1.0).count();

    // 4. Weighted smoothing; the heading is its own channel, unweighted.
    let lambda = smoothing_lambda(window);
    let xs = whittaker_padded(&tg, xg, &w, lambda);
    let ys = whittaker_padded(&tg, yg, &w, lambda);
    let hs = whittaker_padded(&tg, hg, &vec![1.0; hg.len()], lambda);
    let v = sample_speeds(&tg, &xs, &ys);

    let start = Pose2 { x: xs[0], y: ys[0], theta_deg: wrap_deg(hs[0]) };

    // A table along the path (distance s → position, heading, speed), with
    // jitter under `arc / 10` folded into the previous entry.
    let fine = fine_table(&xs, &ys, &hs, &v, arc / 10.0);
    let total = fine.last().map_or(0.0, |e| e.s);
    if total < arc / 2.0 {
        return (single(start), stats);
    }

    // 4b. Smooth the shape once more along the path, in metres rather than
    //     samples, so the curvature is as clean at 0.5 m/s as at 4 m/s.
    let geom = smooth_along_path(&fine, arc / 4.0, SPATIAL_CUTOFF_SPACINGS * arc);

    // 5. Spline knots about three output spacings apart.
    let knots = pick_knots(&geom, 3.0 * arc);
    if knots.len() < 2 {
        return (single(start), stats);
    }
    let kx: Vec<f64> = knots.iter().map(|&k| geom[k].x).collect();
    let ky: Vec<f64> = knots.iter().map(|&k| geom[k].y).collect();
    let mut ku = vec![0.0; knots.len()];
    for j in 1..knots.len() {
        ku[j] = ku[j - 1] + (kx[j] - kx[j - 1]).hypot(ky[j] - ky[j - 1]);
    }
    // Where each knot sits in the fine table, for heading and speed.
    let ks: Vec<f64> = knots.iter().map(|&k| geom[k].s_fine).collect();
    let sx = Spline::new(&ku, &kx);
    let sy = Spline::new(&ku, &ky);

    // Arc length of the spline, by dense polyline.
    let (dense_u, dense_len) = arc_table(&ku, &sx, &sy, arc / 32.0);
    let length = dense_len.last().copied().unwrap_or(0.0);
    if !length.is_finite() || length < arc / 2.0 {
        return (single(start), stats);
    }

    // 6. Resample.
    // (The small allowance stops 0.1 / 0.05 rounding up to three segments.)
    let n_seg = (length / arc - 1e-9).ceil().max(1.0) as usize;
    let mut path = ReferencePath {
        points: Vec::with_capacity(n_seg + 1),
        curvature: Vec::with_capacity(n_seg + 1),
        speed: Vec::with_capacity(n_seg + 1),
        arc_len: length,
    };
    for k in 0..=n_seg {
        let sigma = if k == n_seg { length } else { length * k as f64 / n_seg as f64 };
        let u = invert_table(&dense_len, &dense_u, sigma);
        let (px, dx, ddx) = sx.eval(u);
        let (py, dy, ddy) = sy.eval(u);
        let denom = (dx * dx + dy * dy).powf(1.5);
        let kappa = if denom > 1e-12 { (dx * ddy - dy * ddx) / denom } else { 0.0 };
        // Spline parameter → distance in the fine table, piecewise linear
        // between the knots.
        let j = segment_index(&ku, u);
        let du = ku[j + 1] - ku[j];
        let frac = if du > 0.0 { ((u - ku[j]) / du).clamp(0.0, 1.0) } else { 0.0 };
        let s_fine = ks[j] + frac * (ks[j + 1] - ks[j]);
        let (heading, speed) = fine_lookup(&fine, s_fine);
        path.points.push(Pose2 { x: px, y: py, theta_deg: wrap_deg(heading) });
        path.curvature.push(kappa);
        path.speed.push(speed);
    }
    (path, stats)
}

impl ReferencePath {
    /// Number of points.
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// True when the path has no points.
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Distance between consecutive points, metres (0 with fewer than two).
    pub fn spacing(&self) -> f64 {
        if self.points.len() < 2 {
            0.0
        } else {
            self.arc_len / (self.points.len() - 1) as f64
        }
    }

    /// Arc length of point `i`, metres from the start.
    pub fn station(&self, i: usize) -> f64 {
        (i as f64 * self.spacing()).min(self.arc_len)
    }

    /// Segment index and fraction for an arc length (clamped to the path).
    fn locate(&self, s: f64) -> Option<(usize, f64)> {
        let n = self.points.len();
        if n == 0 {
            return None;
        }
        let sp = self.spacing();
        if n == 1 || sp <= 0.0 {
            return Some((0, 0.0));
        }
        let s = if s.is_finite() { s.clamp(0.0, self.arc_len) } else { 0.0 };
        let f = s / sp;
        let i = (f.floor() as usize).min(n - 2);
        Some((i, (f - i as f64).clamp(0.0, 1.0)))
    }

    /// The reference pose at arc length `s` (clamped to the path): position
    /// interpolated linearly, heading the short way round. `None` if empty.
    pub fn sample(&self, s: f64) -> Option<Pose2> {
        let (i, f) = self.locate(s)?;
        let a = self.points[i];
        if f == 0.0 || i + 1 >= self.points.len() {
            return Some(a);
        }
        let b = self.points[i + 1];
        Some(Pose2 {
            x: a.x + (b.x - a.x) * f,
            y: a.y + (b.y - a.y) * f,
            theta_deg: lerp_angle(a.theta_deg, b.theta_deg, f),
        })
    }

    fn interp(&self, v: &[f64], s: f64) -> Option<f64> {
        let (i, f) = self.locate(s)?;
        let a = *v.get(i)?;
        let b = v.get(i + 1).copied().unwrap_or(a);
        Some(a + (b - a) * f)
    }

    /// Curvature at arc length `s`, 1/m (positive turning left).
    pub fn curvature_at(&self, s: f64) -> Option<f64> {
        self.interp(&self.curvature, s)
    }

    /// The lead driver's speed at arc length `s`, m/s.
    pub fn speed_at(&self, s: f64) -> Option<f64> {
        self.interp(&self.speed, s)
    }

    /// Direction of travel at arc length `s`, degrees in (-180, 180] — the
    /// path tangent, which on a swerve robot is not the heading. `None` with
    /// fewer than two points.
    pub fn travel_direction_deg(&self, s: f64) -> Option<f64> {
        if self.points.len() < 2 {
            return None;
        }
        let (i, _) = self.locate(s)?;
        let (a, b) = (self.points[i], self.points[i + 1]);
        Some(wrap_deg((b.y - a.y).atan2(b.x - a.x).to_degrees()))
    }

    /// Project a pose onto the nearest point of the whole path. `None` if the
    /// path is empty. On a path that crosses itself this can jump between
    /// branches; a follower that knows where it was should use
    /// [`ReferencePath::project_near`].
    pub fn project(&self, pose: &Pose2) -> Option<Projection> {
        let n = self.points.len();
        if n == 0 {
            return None;
        }
        self.project_range(pose, 0, n - 1)
    }

    /// Project a pose onto the path, searching only the stretch within
    /// `window` metres of arc length either side of `s_hint` (e.g. the last
    /// projection's `s`). `None` if the path is empty.
    pub fn project_near(&self, pose: &Pose2, s_hint: f64, window: f64) -> Option<Projection> {
        let n = self.points.len();
        if n == 0 {
            return None;
        }
        let sp = self.spacing();
        if n == 1 || sp <= 0.0 || !s_hint.is_finite() || !window.is_finite() {
            return self.project(pose);
        }
        let window = window.abs();
        let lo = (((s_hint - window) / sp).floor().max(0.0) as usize).min(n - 2);
        let hi = (((s_hint + window) / sp).ceil().max(0.0) as usize).min(n - 1);
        self.project_range(pose, lo, hi.max(lo + 1))
    }

    /// Nearest point on the segments between points `lo` and `hi` (inclusive).
    fn project_range(&self, pose: &Pose2, lo: usize, hi: usize) -> Option<Projection> {
        let n = self.points.len();
        if n == 1 {
            let a = self.points[0];
            return Some(Projection {
                s: 0.0,
                index: 0,
                point: a,
                distance: (pose.x - a.x).hypot(pose.y - a.y),
                lateral_error: 0.0,
                heading_error_deg: wrap_deg(pose.theta_deg - a.theta_deg),
            });
        }
        let mut best: Option<(f64, usize, f64)> = None; // (dist², segment, fraction)
        for i in lo..hi.min(n - 1) {
            let (a, b) = (self.points[i], self.points[i + 1]);
            let (ex, ey) = (b.x - a.x, b.y - a.y);
            let len2 = ex * ex + ey * ey;
            let f = if len2 > 0.0 {
                (((pose.x - a.x) * ex + (pose.y - a.y) * ey) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let (cx, cy) = (a.x + ex * f, a.y + ey * f);
            let d2 = (pose.x - cx).powi(2) + (pose.y - cy).powi(2);
            let better = match best {
                None => true,
                Some((bd, _, _)) => d2 < bd,
            };
            if better {
                best = Some((d2, i, f));
            }
        }
        let (d2, i, f) = best?;
        let (a, b) = (self.points[i], self.points[i + 1]);
        let (ex, ey) = (b.x - a.x, b.y - a.y);
        let len = ex.hypot(ey);
        let lateral = if len > 0.0 { (ex * (pose.y - a.y) - ey * (pose.x - a.x)) / len } else { 0.0 };
        let s = ((i as f64 + f) * self.spacing()).min(self.arc_len);
        let point = Pose2 {
            x: a.x + ex * f,
            y: a.y + ey * f,
            theta_deg: lerp_angle(a.theta_deg, b.theta_deg, f),
        };
        Some(Projection {
            s,
            index: i,
            point,
            distance: d2.sqrt(),
            lateral_error: lateral,
            heading_error_deg: wrap_deg(pose.theta_deg - point.theta_deg),
        })
    }
}

// ---------------------------------------------------------------------------
// Pipeline pieces.

fn single(pose: Pose2) -> ReferencePath {
    ReferencePath {
        points: vec![Pose2 { theta_deg: wrap_deg(pose.theta_deg), ..pose }],
        curvature: vec![0.0],
        speed: vec![0.0],
        arc_len: 0.0,
    }
}

/// Keep finite samples whose time strictly increases.
fn clean(raw: &[Sample]) -> Vec<Sample> {
    let mut out: Vec<Sample> = Vec::with_capacity(raw.len());
    for s in raw {
        let finite = s.t.is_finite()
            && s.pose.x.is_finite()
            && s.pose.y.is_finite()
            && s.pose.theta_deg.is_finite();
        if !finite {
            continue;
        }
        if let Some(last) = out.last() {
            if s.t <= last.t {
                continue;
            }
        }
        out.push(*s);
    }
    out
}

/// Unwrap headings into a continuous sequence (each step the short way).
fn unwrap_deg(it: impl Iterator<Item = f64>) -> Vec<f64> {
    let mut out: Vec<f64> = Vec::new();
    let mut prev_raw = 0.0;
    for d in it {
        match out.last() {
            None => out.push(d),
            Some(&last) => out.push(last + wrap_deg(d - prev_raw)),
        }
        prev_raw = d;
    }
    out
}

/// Smallest heading deviation the outlier filter acts on, degrees.
const HEADING_OUTLIER_DEG: f64 = 2.0;

/// Median filter with an odd window, shrinking symmetrically at the ends (so
/// the first and last values pass through).
fn median_filter(v: &[f64], window: usize) -> Vec<f64> {
    let k = window / 2;
    if k == 0 || v.len() < 3 {
        return v.to_vec();
    }
    let n = v.len();
    let mut buf = Vec::with_capacity(window);
    (0..n)
        .map(|i| {
            let half = k.min(i).min(n - 1 - i);
            buf.clear();
            buf.extend_from_slice(&v[i - half..=i + half]);
            buf.sort_by(f64::total_cmp);
            buf[half]
        })
        .collect()
}

/// Hampel filter: a value is replaced by its window median only when it is
/// further from it than both `floor` and three robust standard deviations
/// (1.4826 × the median absolute deviation) of the window.
fn hampel_filter(v: &[f64], window: usize, floor: f64) -> Vec<f64> {
    let k = window / 2;
    if k == 0 || v.len() < 3 {
        return v.to_vec();
    }
    let med = median_filter(v, window);
    let n = v.len();
    let mut buf = Vec::with_capacity(window);
    (0..n)
        .map(|i| {
            let half = k.min(i).min(n - 1 - i);
            if half == 0 {
                return v[i];
            }
            buf.clear();
            buf.extend(v[i - half..=i + half].iter().map(|a| (a - med[i]).abs()));
            buf.sort_by(f64::total_cmp);
            let sigma = 1.4826 * buf[half];
            let dev = (v[i] - med[i]).abs();
            if dev > floor && dev > 3.0 * sigma {
                med[i]
            } else {
                v[i]
            }
        })
        .collect()
}

/// Lowest weight a slip gets (keeps the smoother's system well conditioned).
const MIN_WEIGHT: f64 = 1e-3;
/// Below this speed the direction of travel is undefined, and the whole
/// acceleration counts as lateral.
const STILL_SPEED: f64 = 0.05;
/// Time span of the difference stencil for slip detection, seconds: wide
/// enough that odometry noise does not read as acceleration.
const SLIP_STENCIL_S: f64 = 0.06;

/// Per-sample weights: 1, or `(thresh / a_lat)²` (floored) for a slip.
fn slip_weights(t: &[f64], x: &[f64], y: &[f64], thresh: f64) -> Vec<f64> {
    let n = t.len();
    let mut w = vec![1.0; n];
    if !thresh.is_finite() || n < 3 {
        return w;
    }
    let mut dts: Vec<f64> = t.windows(2).map(|p| p[1] - p[0]).collect();
    dts.sort_by(f64::total_cmp);
    let dt = dts[dts.len() / 2];
    let lag = ((SLIP_STENCIL_S / dt).round() as usize).clamp(1, (n - 1) / 2);
    for i in 0..n {
        let (lo, hi) = (i.saturating_sub(lag), (i + lag).min(n - 1));
        if lo == i || hi == i {
            continue;
        }
        let (dt_a, dt_b) = (t[i] - t[lo], t[hi] - t[i]);
        let (vax, vay) = ((x[i] - x[lo]) / dt_a, (y[i] - y[lo]) / dt_a);
        let (vbx, vby) = ((x[hi] - x[i]) / dt_b, (y[hi] - y[i]) / dt_b);
        let span = t[hi] - t[lo];
        let (ax, ay) = ((vbx - vax) * 2.0 / span, (vby - vay) * 2.0 / span);
        let (vx, vy) = ((x[hi] - x[lo]) / span, (y[hi] - y[lo]) / span);
        let speed = vx.hypot(vy);
        let a_lat = if speed > STILL_SPEED {
            (vx * ay - vy * ax).abs() / speed
        } else {
            ax.hypot(ay)
        };
        if a_lat > thresh {
            w[i] = (thresh / a_lat).powi(2).max(MIN_WEIGHT);
        }
    }
    w
}

/// Smoother strength from the median window: a window of 5 gives λ ≈ 39, a
/// half-power cut-off near a 16-sample period (0.3 s at 50 Hz). Capped so the
/// system stays well conditioned.
fn smoothing_lambda(window: usize) -> f64 {
    ((window as f64).powi(4) / 16.0).min(1e6)
}

/// Whittaker–Eilers smoother: minimise Σ wᵢ(zᵢ−yᵢ)² + λ Σ(D²z)², where D² is
/// the second divided difference in time, scaled by the median step so it is
/// `[1, −2, 1]` on even sampling (and a constant-speed stretch costs nothing
/// however unevenly it was sampled). Solved as a symmetric pentadiagonal
/// system by banded Cholesky, O(n).
fn whittaker(t: &[f64], y: &[f64], w: &[f64], lambda: f64) -> Vec<f64> {
    let n = y.len();
    if n < 3 || lambda <= 0.0 {
        return y.to_vec();
    }
    // Steps, normalised by the median and kept off zero.
    let mut steps: Vec<f64> = t.windows(2).map(|p| p[1] - p[0]).collect();
    let mut sorted = steps.clone();
    sorted.sort_by(f64::total_cmp);
    let med = sorted[sorted.len() / 2];
    for h in &mut steps {
        *h = if med > 0.0 { (*h / med).max(0.25) } else { 1.0 };
    }
    // Bands of A = W + λDᵀD: a0 diagonal, a1[i] = A(i, i+1), a2[i] = A(i, i+2).
    let mut a0: Vec<f64> = w.to_vec();
    let mut a1 = vec![0.0; n];
    let mut a2 = vec![0.0; n];
    for r in 0..n - 2 {
        let (h0, h1) = (steps[r], steps[r + 1]);
        let ca = 2.0 / (h0 * (h0 + h1));
        let cc = 2.0 / (h1 * (h0 + h1));
        let c = [ca, -(ca + cc), cc];
        for a in 0..3 {
            for b in a..3 {
                let v = lambda * c[a] * c[b];
                match b - a {
                    0 => a0[r + a] += v,
                    1 => a1[r + a] += v,
                    _ => a2[r + a] += v,
                }
            }
        }
    }
    // A = L Lᵀ; l0 diagonal, l1[i] = L(i, i-1), l2[i] = L(i, i-2).
    let mut l0 = vec![0.0; n];
    let mut l1 = vec![0.0; n];
    let mut l2 = vec![0.0; n];
    for i in 0..n {
        if i >= 2 {
            l2[i] = a2[i - 2] / l0[i - 2];
        }
        if i >= 1 {
            let mut v = a1[i - 1];
            if i >= 2 {
                v -= l2[i] * l1[i - 1];
            }
            l1[i] = v / l0[i - 1];
        }
        let d = a0[i] - l1[i] * l1[i] - l2[i] * l2[i];
        l0[i] = d.max(1e-300).sqrt();
    }
    let mut z = vec![0.0; n];
    for i in 0..n {
        let mut v = w[i] * y[i];
        if i >= 1 {
            v -= l1[i] * z[i - 1];
        }
        if i >= 2 {
            v -= l2[i] * z[i - 2];
        }
        z[i] = v / l0[i];
    }
    let mut out = vec![0.0; n];
    for i in (0..n).rev() {
        let mut v = z[i];
        if i + 1 < n {
            v -= l1[i + 1] * out[i + 1];
        }
        if i + 2 < n {
            v -= l2[i + 2] * out[i + 2];
        }
        out[i] = v / l0[i];
    }
    out
}

/// [`whittaker`] with both ends padded by a local quadratic (fitted, weighted,
/// to the first and last stretch of samples and extrapolated in time), so the
/// smoother does not straighten the start and end of the drive: on its own,
/// the second-difference penalty pulls the ends towards a straight line.
fn whittaker_padded(t: &[f64], y: &[f64], w: &[f64], lambda: f64) -> Vec<f64> {
    let n = y.len();
    if n < 3 || lambda <= 0.0 {
        return y.to_vec();
    }
    let mut steps: Vec<f64> = t.windows(2).map(|p| p[1] - p[0]).collect();
    steps.sort_by(f64::total_cmp);
    let dt = steps[steps.len() / 2];
    // Pad by about one cut-off period of the smoother, fitted over the same
    // span (longer, and a quadratic no longer follows a tight turn).
    let pad = ((2.0 * std::f64::consts::PI * lambda.powf(0.25)).ceil() as usize).max(3);
    let fit = pad.clamp(3, n);

    let head = quad_fit(&t[..fit], &y[..fit], &w[..fit], t[0], dt);
    let tail = quad_fit(&t[n - fit..], &y[n - fit..], &w[n - fit..], t[n - 1], dt);
    let mut te = Vec::with_capacity(n + 2 * pad);
    let mut ye = Vec::with_capacity(n + 2 * pad);
    let mut we = Vec::with_capacity(n + 2 * pad);
    for k in (1..=pad).rev() {
        let tau = -(k as f64);
        te.push(t[0] + tau * dt);
        ye.push(head[0] + tau * (head[1] + tau * head[2]));
        we.push(1.0);
    }
    te.extend_from_slice(t);
    ye.extend_from_slice(y);
    we.extend_from_slice(w);
    for k in 1..=pad {
        let tau = k as f64;
        te.push(t[n - 1] + tau * dt);
        ye.push(tail[0] + tau * (tail[1] + tau * tail[2]));
        we.push(1.0);
    }
    let z = whittaker(&te, &ye, &we, lambda);
    z[pad..pad + n].to_vec()
}

/// Weighted least-squares `a + b τ + c τ²` with `τ = (t − t0) / dt`; falls
/// back to a straight line, then a constant, when the fit is degenerate.
fn quad_fit(t: &[f64], y: &[f64], w: &[f64], t0: f64, dt: f64) -> [f64; 3] {
    // Normal equations: moments S_k = Σ w τ^k, T_k = Σ w τ^k y.
    let mut sm = [0.0f64; 5];
    let mut ty = [0.0f64; 3];
    for ((&ti, &yi), &wi) in t.iter().zip(y).zip(w) {
        let tau = (ti - t0) / dt;
        let mut p = wi;
        for (k, m) in sm.iter_mut().enumerate() {
            *m += p;
            if k < 3 {
                ty[k] += p * yi;
            }
            p *= tau;
        }
    }
    let det3 = |m: [[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let a = [[sm[0], sm[1], sm[2]], [sm[1], sm[2], sm[3]], [sm[2], sm[3], sm[4]]];
    let d = det3(a);
    if t.len() >= 3 && d.abs() > 1e-9 * sm[0].powi(3).max(1e-300) {
        let mut out = [0.0; 3];
        for (c, o) in out.iter_mut().enumerate() {
            let mut m = a;
            for r in 0..3 {
                m[r][c] = ty[r];
            }
            *o = det3(m) / d;
        }
        return out;
    }
    let d2 = sm[0] * sm[2] - sm[1] * sm[1];
    if d2.abs() > 1e-12 {
        return [(ty[0] * sm[2] - ty[1] * sm[1]) / d2, (sm[0] * ty[1] - sm[1] * ty[0]) / d2, 0.0];
    }
    let mean = if sm[0] > 0.0 { ty[0] / sm[0] } else { y.first().copied().unwrap_or(0.0) };
    [mean, 0.0, 0.0]
}

/// Speed at each sample: central differences of the smoothed positions.
fn sample_speeds(t: &[f64], x: &[f64], y: &[f64]) -> Vec<f64> {
    let n = t.len();
    (0..n)
        .map(|i| {
            let (lo, hi) = (i.saturating_sub(1), (i + 1).min(n - 1));
            let dt = t[hi] - t[lo];
            if dt > 0.0 {
                (x[hi] - x[lo]).hypot(y[hi] - y[lo]) / dt
            } else {
                0.0
            }
        })
        .collect()
}

#[derive(Debug, Clone, Copy)]
struct FineEntry {
    x: f64,
    y: f64,
    /// Distance along the smoothed path.
    s: f64,
    /// Unwrapped heading, degrees.
    h: f64,
    /// Speed, m/s.
    v: f64,
}

/// Distance table along the smoothed samples. A sample closer than `min_step`
/// to the last entry is folded into it: the entry takes its heading (so a
/// spin in place ends at the heading the driver left with) and the lowest
/// speed (so a stop reads as a stop).
fn fine_table(x: &[f64], y: &[f64], h: &[f64], v: &[f64], min_step: f64) -> Vec<FineEntry> {
    let mut out = vec![FineEntry { x: x[0], y: y[0], s: 0.0, h: h[0], v: v[0] }];
    for i in 1..x.len() {
        let last = out[out.len() - 1];
        let d = (x[i] - last.x).hypot(y[i] - last.y);
        if d >= min_step {
            out.push(FineEntry { x: x[i], y: y[i], s: last.s + d, h: h[i], v: v[i] });
        } else if let Some(e) = out.last_mut() {
            e.h = h[i];
            e.v = e.v.min(v[i]);
        }
    }
    // Keep the exact end of the drive, even when it was folded in above.
    let n = x.len();
    let last = out[out.len() - 1];
    let d = (x[n - 1] - last.x).hypot(y[n - 1] - last.y);
    if n > 1 && d > 1e-9 {
        out.push(FineEntry { x: x[n - 1], y: y[n - 1], s: last.s + d, h: h[n - 1], v: last.v.min(v[n - 1]) });
    }
    out
}

/// Half-power wavelength of the along-path smoother, in output spacings
/// (0.5 m at the default 5 cm): wiggles shorter than this are noise.
const SPATIAL_CUTOFF_SPACINGS: f64 = 10.0;

/// A point of the path's shape after the along-path smoothing.
#[derive(Debug, Clone, Copy)]
struct GeomEntry {
    x: f64,
    y: f64,
    /// Distance along the smoothed shape.
    s: f64,
    /// The same point's distance in the fine table (for heading and speed).
    s_fine: f64,
}

/// Resample the fine table's positions every `step` metres of its distance,
/// Whittaker-smooth them (cut-off wavelength `cutoff` metres), and measure
/// the result. Heading and speed are left in the fine table.
fn smooth_along_path(fine: &[FineEntry], step: f64, cutoff: f64) -> Vec<GeomEntry> {
    let s: Vec<f64> = fine.iter().map(|e| e.s).collect();
    let x: Vec<f64> = fine.iter().map(|e| e.x).collect();
    let y: Vec<f64> = fine.iter().map(|e| e.y).collect();
    let (sg, ch) = regrid(&s, step, &[&x, &y], 4_000_000);
    let n = sg.len();
    let (mut xs, mut ys) = (ch[0].clone(), ch[1].clone());
    let actual = if n > 1 { sg[1] - sg[0] } else { step };
    if n >= 3 && cutoff > 0.0 && actual > 0.0 {
        // Period of the half-power point ≈ 2π λ^¼ steps.
        let lambda = (cutoff / actual / (2.0 * std::f64::consts::PI)).powi(4).min(1e6);
        let ones = vec![1.0; n];
        xs = whittaker_padded(&sg, &xs, &ones, lambda);
        ys = whittaker_padded(&sg, &ys, &ones, lambda);
    }
    let mut out = Vec::with_capacity(n);
    let mut acc = 0.0;
    for i in 0..n {
        if i > 0 {
            acc += (xs[i] - xs[i - 1]).hypot(ys[i] - ys[i - 1]);
        }
        out.push(GeomEntry { x: xs[i], y: ys[i], s: acc, s_fine: sg[i] });
    }
    out
}

/// Linear resampling of channels sampled at increasing `t` onto an even grid
/// from `t[0]` to the last `t`, about `step` apart (exactly equal steps; at
/// most `max_points` points).
fn regrid(t: &[f64], step: f64, chans: &[&[f64]], max_points: usize) -> (Vec<f64>, Vec<Vec<f64>>) {
    let n = t.len();
    let span = if n < 2 { 0.0 } else { t[n - 1] - t[0] };
    let usable = span.is_finite() && step.is_finite() && span > 0.0 && step > 0.0;
    if !usable {
        return (t.to_vec(), chans.iter().map(|c| c.to_vec()).collect());
    }
    let segs = ((span / step).round() as usize).clamp(1, max_points.max(2) - 1);
    let dt = span / segs as f64;
    let mut tg = Vec::with_capacity(segs + 1);
    let mut out: Vec<Vec<f64>> = chans.iter().map(|_| Vec::with_capacity(segs + 1)).collect();
    let mut j = 0;
    for k in 0..=segs {
        let tk = if k == segs { t[n - 1] } else { t[0] + dt * k as f64 };
        while j + 2 < n && t[j + 1] <= tk {
            j += 1;
        }
        let f = ((tk - t[j]) / (t[j + 1] - t[j])).clamp(0.0, 1.0);
        tg.push(tk);
        for (o, c) in out.iter_mut().zip(chans) {
            o.push(c[j] + (c[j + 1] - c[j]) * f);
        }
    }
    (tg, out)
}

/// Heading and speed at distance `s` in the fine table, linear between entries.
fn fine_lookup(fine: &[FineEntry], s: f64) -> (f64, f64) {
    let j = fine.partition_point(|e| e.s <= s);
    if j == 0 {
        return (fine[0].h, fine[0].v);
    }
    if j >= fine.len() {
        let e = fine[fine.len() - 1];
        return (e.h, e.v);
    }
    let (a, b) = (fine[j - 1], fine[j]);
    let ds = b.s - a.s;
    let f = if ds > 0.0 { ((s - a.s) / ds).clamp(0.0, 1.0) } else { 0.0 };
    (a.h + (b.h - a.h) * f, a.v + (b.v - a.v) * f)
}

/// Indices of shape entries to use as spline knots, about `spacing` apart,
/// always including both ends.
fn pick_knots(geom: &[GeomEntry], spacing: f64) -> Vec<usize> {
    let mut knots = vec![0usize];
    for (j, e) in geom.iter().enumerate().skip(1) {
        let last = geom[knots[knots.len() - 1]];
        let chord = (e.x - last.x).hypot(e.y - last.y);
        if e.s - last.s >= spacing && chord > 1e-6 {
            knots.push(j);
        }
    }
    let end = geom.len() - 1;
    if knots[knots.len() - 1] != end {
        let last = geom[knots[knots.len() - 1]];
        if knots.len() > 1 && geom[end].s - last.s < spacing / 2.0 {
            knots.pop();
        }
        let prev = geom[knots[knots.len() - 1]];
        if (geom[end].x - prev.x).hypot(geom[end].y - prev.y) > 1e-6 {
            knots.push(end);
        }
    }
    knots
}

/// Index `j` of the knot interval `[u[j], u[j+1]]` holding `x` (clamped).
fn segment_index(u: &[f64], x: f64) -> usize {
    let m = u.len().saturating_sub(1);
    u.partition_point(|&k| k <= x).saturating_sub(1).min(m.saturating_sub(1))
}

/// A cubic spline with "parabolic run-out" ends (the second derivative of the
/// first and last intervals is constant), so a path that starts or ends in a
/// turn keeps its curvature there instead of being forced straight.
struct Spline {
    u: Vec<f64>,
    v: Vec<f64>,
    m: Vec<f64>,
}

impl Spline {
    fn new(u: &[f64], v: &[f64]) -> Spline {
        let n = u.len();
        let mut m = vec![0.0; n];
        if n >= 3 {
            let h: Vec<f64> = u.windows(2).map(|p| p[1] - p[0]).collect();
            let k = n - 2; // unknowns M[1..=n-2]
            let mut diag = vec![0.0; k];
            let mut upper = vec![0.0; k];
            let mut lower = vec![0.0; k];
            let mut rhs = vec![0.0; k];
            for r in 0..k {
                let i = r + 1;
                diag[r] = 2.0 * (h[i - 1] + h[i]);
                lower[r] = h[i - 1];
                upper[r] = h[i];
                rhs[r] = 6.0 * ((v[i + 1] - v[i]) / h[i] - (v[i] - v[i - 1]) / h[i - 1]);
            }
            // M[0] = M[1], M[n-1] = M[n-2].
            diag[0] += lower[0];
            diag[k - 1] += upper[k - 1];
            // Thomas algorithm.
            for r in 1..k {
                let f = lower[r] / diag[r - 1];
                diag[r] -= f * upper[r - 1];
                rhs[r] -= f * rhs[r - 1];
            }
            let mut sol = vec![0.0; k];
            sol[k - 1] = rhs[k - 1] / diag[k - 1];
            for r in (0..k - 1).rev() {
                sol[r] = (rhs[r] - upper[r] * sol[r + 1]) / diag[r];
            }
            m[1..=k].copy_from_slice(&sol);
            m[0] = m[1];
            m[n - 1] = m[n - 2];
        }
        Spline { u: u.to_vec(), v: v.to_vec(), m }
    }

    /// Value, first and second derivative at `x`.
    fn eval(&self, x: f64) -> (f64, f64, f64) {
        let j = segment_index(&self.u, x);
        let h = self.u[j + 1] - self.u[j];
        if h <= 0.0 {
            return (self.v[j], 0.0, 0.0);
        }
        let t = x - self.u[j];
        let (m0, m1) = (self.m[j], self.m[j + 1]);
        let a = self.v[j];
        let b = (self.v[j + 1] - self.v[j]) / h - h * (2.0 * m0 + m1) / 6.0;
        let c = m0 / 2.0;
        let d = (m1 - m0) / (6.0 * h);
        (a + t * (b + t * (c + t * d)), b + t * (2.0 * c + 3.0 * d * t), 2.0 * c + 6.0 * d * t)
    }
}

/// Dense (parameter, cumulative arc length) table of the planar spline.
fn arc_table(ku: &[f64], sx: &Spline, sy: &Spline, step: f64) -> (Vec<f64>, Vec<f64>) {
    let mut us = vec![ku[0]];
    let mut lens = vec![0.0];
    let (mut px, mut py) = (sx.eval(ku[0]).0, sy.eval(ku[0]).0);
    let mut total = 0.0;
    for j in 0..ku.len() - 1 {
        let du = ku[j + 1] - ku[j];
        let m = ((du / step).ceil() as usize).max(4);
        for q in 1..=m {
            let u = if q == m { ku[j + 1] } else { ku[j] + du * q as f64 / m as f64 };
            let (x, y) = (sx.eval(u).0, sy.eval(u).0);
            total += (x - px).hypot(y - py);
            us.push(u);
            lens.push(total);
            px = x;
            py = y;
        }
    }
    (us, lens)
}

/// Spline parameter at arc length `sigma`, linear in the dense table.
fn invert_table(lens: &[f64], us: &[f64], sigma: f64) -> f64 {
    let j = lens.partition_point(|&l| l < sigma);
    if j == 0 {
        return us[0];
    }
    if j >= lens.len() {
        return us[us.len() - 1];
    }
    let (l0, l1) = (lens[j - 1], lens[j]);
    let f = if l1 > l0 { (sigma - l0) / (l1 - l0) } else { 0.0 };
    us[j - 1] + (us[j] - us[j - 1]) * f
}

#[cfg(test)]
mod tests;
