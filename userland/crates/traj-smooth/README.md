# traj-smooth — Catalyst Ghost, stage 1: from a recording to a reference path

A lead driver's drive, recorded by `ghost-replay` as `ghosts/<name>.csv`
(`t,x,y,thetaDeg`), is noisy: odometry jitter, wheel-slip jumps, uneven loop
timing. This crate turns it into a `ReferencePath` that the later stages
(`traj-replan`, `recovery`) can follow: points equally spaced along the path,
a continuous signed curvature, the robot's heading, and the driver's speed at
each point.

Pure geometry: no I/O, no dependencies beyond `ghost-replay`, `f64`
throughout, `#![forbid(unsafe_code)]`. Design: `docs/轨迹重建与合并计算设计.md`
§2 (stage 1) and §6.2.

## Swerve: heading is not the direction of travel

Catalyst robots are swerve (holonomic). `theta_deg` is where the robot faces,
not where it is going: it can strafe, or spin while driving straight. The
heading is therefore smoothed as its own channel (unwrapped, so 359° → 1° is a
2° step, then wrapped back into (-180, 180]) and is never derived from the
path tangent. The tangent is available separately as
`ReferencePath::travel_direction_deg`.

## Pipeline

1. **Clean.** Drop samples whose time does not strictly increase (duplicates,
   a clock that stepped back) and samples with a non-finite value.
2. **Median (Hampel) filter** on `x`, `y` and the unwrapped heading, over
   `median_window` points. A value is replaced by the window median only when
   it is an outlier (further than 3 robust standard deviations and than a
   floor of `resample_arc / 10`, or 2° for the heading). A plain coordinate-wise
   median would bend clean curves, since it takes `x` and `y` from different
   samples.
3. **Re-time** onto an even grid at the recording's median step (linear
   interpolation), so uneven loop timing cannot look like roughness.
4. **Slip detection.** Lateral acceleration (the part perpendicular to the
   velocity, over a ~60 ms difference stencil so sensor noise doesn't read as
   acceleration; the whole acceleration below 0.05 m/s) above
   `slip_accel_thresh` marks a slip, and the point's weight drops to
   `(thresh / a_lat)²`, floored at 0.001.
5. **Weighted smoothing**, twice:
   - in time: a Whittaker–Eilers smoother (minimise
     `Σ wᵢ(zᵢ − yᵢ)² + λ Σ(Δ²z)²`, a banded Cholesky solve, O(n)), with the slip
     weights on `x`/`y` and none on the heading. λ = `median_window⁴ / 16`
     (39 for the default 5: a half-power cut-off near a 16-sample period,
     0.3 s at 50 Hz). Low-weight points get pulled onto the line their
     neighbours draw. Both ends are padded with a local quadratic so the
     smoother does not straighten the start and end of the drive;
   - along the path: the shape is resampled every `resample_arc / 4` metres
     of distance and smoothed again with a cut-off wavelength of
     `10 × resample_arc` (0.5 m by default). This keeps the curvature as clean
     at 0.5 m/s as at 4 m/s, because smoothing in time alone covers fewer
     metres when the robot is slow.
6. **Cubic spline** through knots about `3 × resample_arc` apart,
   parameterised by chord length, with parabolic run-out ends (so a drive
   that starts or ends in a turn keeps its curvature there, instead of a
   natural spline forcing it to 0). Curvature is continuous (C²).
7. **Resample** at equal arc length along the spline (arc length measured on
   a dense polyline, `resample_arc / 32`). The spacing is
   `arc_len / ceil(arc_len / resample_arc)`: equal everywhere, never more than
   `resample_arc`. For each point it records the signed curvature
   `(x′y″ − y′x″) / |r′|³` (positive turning left), the heading, and the
   driver's speed, taken from the smoothed positions and the recording's
   timestamps.

Stops and spins: samples within `resample_arc / 10` of the previous one fold
together. The folded point keeps the *lowest* speed, so a stop reads as a
stop, and the *last* heading, so a spin in place appears where the robot
stopped, as the heading it set off with.

## API

```rust
pub use ghost_replay::Pose as Pose2;          // x, y metres; theta_deg degrees

pub struct SmoothParams { pub resample_arc: f64, pub median_window: usize, pub slip_accel_thresh: f64 }
impl Default for SmoothParams                 // 0.05 m, 5, 12 m/s²

pub struct ReferencePath {
    pub points: Vec<Pose2>,
    pub curvature: Vec<f64>,                  // 1/m, + = turning left
    pub speed: Vec<f64>,                      // m/s, the driver's pace
    pub arc_len: f64,                         // m
}

pub fn smooth(raw: &[ghost_replay::Sample], p: &SmoothParams) -> ReferencePath;
pub fn smooth_with_stats(raw: &[Sample], p: &SmoothParams) -> (ReferencePath, SmoothStats);
pub fn lerp_angle(a_deg: f64, b_deg: f64, t: f64) -> f64;   // short way, wrapped

pub struct SmoothStats { pub input_samples: usize, pub kept_samples: usize, pub slip_samples: usize }

impl ReferencePath {
    pub fn len(&self) -> usize;
    pub fn is_empty(&self) -> bool;
    pub fn spacing(&self) -> f64;                               // m between points
    pub fn station(&self, i: usize) -> f64;                     // arc length of point i
    pub fn sample(&self, s: f64) -> Option<Pose2>;              // pose at arc length s
    pub fn curvature_at(&self, s: f64) -> Option<f64>;
    pub fn speed_at(&self, s: f64) -> Option<f64>;
    pub fn travel_direction_deg(&self, s: f64) -> Option<f64>;  // path tangent
    pub fn project(&self, pose: &Pose2) -> Option<Projection>;  // nearest on whole path
    pub fn project_near(&self, pose: &Pose2, s_hint: f64, window: f64) -> Option<Projection>;
}

pub struct Projection {
    pub s: f64,                  // arc length of the nearest point
    pub index: usize,            // segment start
    pub point: Pose2,            // reference pose there
    pub distance: f64,           // m to the path
    pub lateral_error: f64,      // m, + = pose left of the direction of travel
    pub heading_error_deg: f64,  // pose heading − reference heading, (-180, 180]
}
```

Queries take an arc length `s`, clamp it to the path, and interpolate linearly
between points (the heading the short way round). They return `None` on an
empty path. `project` searches the whole path. A follower should keep its last
`s` and use `project_near`, so that it cannot jump to another branch where the
path crosses or doubles back on itself.

### Example

```rust
use ghost_replay::load_file;
use traj_smooth::{smooth, SmoothParams};

let raw = load_file(std::path::Path::new("/home/lvuser/deploy/ghosts/lead.csv"))?;
let path = smooth(&raw, &SmoothParams::default());

// In the follower's loop:
let mut s = 0.0;
let robot = ghost_replay::Pose { x: 1.02, y: 0.31, theta_deg: 92.0 };
if let Some(p) = path.project_near(&robot, s, 0.5) {
    s = p.s;
    let target_speed = path.speed_at(s).unwrap_or(0.0);
    let kappa = path.curvature_at(s).unwrap_or(0.0);
    // p.lateral_error, p.heading_error_deg → the controller
    let _ = (target_speed, kappa);
}
```

## Parameters

| Field | Default | Meaning |
| --- | --- | --- |
| `resample_arc` | 0.05 m | Output spacing (an upper bound; actual spacing is equal and ≤ this). It also scales the along-path smoothing (cut-off 10×), the spline knots (3×) and the jitter that counts as standing still (÷10). Non-positive or NaN → default. |
| `median_window` | 5 | Hampel window in samples, and the smoother's strength in time (λ = w⁴/16, capped at 10⁶). Raise it for noisier recordings: with ±3 mm noise per 50 Hz sample on a 2 m circle, the worst curvature error is about 0.08 1/m at 5 and about 0.04 1/m at 9. Even values round up; 0 or 1 turns the filter off. |
| `slip_accel_thresh` | 12 m/s² | About 1.2 g, more lateral grip than carpet gives an FRC chassis, so anything above is a slip or an odometry jump. Non-positive or NaN turns slip detection off. |

## Edge cases

- Empty input, or nothing valid in it → an empty `ReferencePath`.
- One sample → a one-point path (that pose, curvature 0, speed 0, length 0).
- A robot that stood still (jitter included) or only spun in place, i.e. one
  that never got more than `resample_arc / 2` from its start → a one-point
  path at the smoothed *start* pose.
- Very short paths → as few as two points (`arc_len` < `resample_arc`).
- Headings: wraps are handled anywhere, through ±180°, and over many turns.
- Never panics; every output value is finite.

## Deviations from the design sketch (§6.2)

- `smooth` takes `&[ghost_replay::Sample]` (timed), not `&[Pose2]`. Slip
  detection needs accelerations and the per-point speed needs time, and both
  are lost with bare poses.
- `ReferencePath` gains `speed` (the driver's pace per point), so a replay can
  keep the lead driver's timing.
- `Pose2` is `ghost_replay::Pose` itself (re-exported), not a copy of it.
- `lerp_angle` returns its result wrapped into (-180, 180];
  `ghost_replay::lerp_angle` can return values outside that range.

## Limits

- Smoothing rounds anything sharper than the cut-offs. A corner where a
  swerve robot changes direction on the spot becomes a curve of a few
  centimetres' radius. A U-turn tighter than about 0.2 m radius gets wider.
- The curvature still carries some noise. At ±2 mm per sample it is about
  ±0.05 1/m, so a speed profile built from it should cap `v = √(a/κ)` instead
  of trusting a tiny κ on a straight.
- A slip that *offsets* the odometry for good (the wheels spun and the pose
  never comes back) cannot be fixed here: only the transient is down-weighted.
  Absolute correction is `sensor-merge`'s job (AprilTags).
- The along-path spacing is exact in arc length; straight-line gaps across a
  tight bend are slightly shorter (chord < arc).
- Points equally spaced is an invariant the query methods rely on
  (`spacing = arc_len / (len − 1)`). A `ReferencePath` built by hand must keep
  it.

## Tests

`cargo test -p traj-smooth` (33 unit tests and the doc example). They cover: a
noisy straight line coming out straight and evenly spaced; circles giving
curvature ≈ ±1/R with the right sign; continuity through a straight-to-turn
transition; a slip spike removed by the median, and again by the slip weights
alone; the heading wrapping the short way and staying independent of travel
(strafe, spin while driving); speed from timing (constant and accelerating);
a stop mid-path; duplicates, backwards time and NaNs; standing still,
spinning in place, very short paths and odd parameters; uneven sampling; a
150 s recording; projection (signs, clamping, heading wrap, branch choice with
`project_near`); and the smoother, filter, unwrap and spline pieces on their
own. Also run under `--target armv7-unknown-linux-gnueabihf`.
