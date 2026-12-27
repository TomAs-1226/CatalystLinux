# traj-replan

Catalyst Ghost, stage 3: a reference path plus the obstacles on the field →
a trajectory the robot can drive, with speeds. It takes the `ReferencePath`
that `traj-smooth` makes from a recorded drive, follows it, goes round what is
in the way, and can write the result as an FrcCatalyst ghost CSV.

Spec: `docs/轨迹重建与合并计算设计.md`, §2 stage 3 and §6.4.

Pure geometry: no I/O, `f64` throughout, `#![forbid(unsafe_code)]`, and an
empty path never panics. Depends only on `ghost-replay` and `traj-smooth`
(for `Pose2` and `ReferencePath`; none of `traj-smooth`'s functions).

## Swerve, not a car

The robots are swerve drives: they can move in any direction while facing any
other. So every command here is **holonomic**:

```rust
pub struct Command { pub vx: f64, pub vy: f64, pub omega: f64 }
//                   field-relative m/s           rad/s, CCW +
```

and the heading is a separate loop: `omega` P-controls the robot's heading
toward the path's *recorded* heading (`theta_deg` of the reference points) at
the closest point, the short way round, limited in rate. Travel direction and
heading never constrain each other.

## What is in it

| Item | What it does |
|---|---|
| `PurePursuit` | Geometric tracking, no obstacles. Velocity along the path plus a pull back onto it; heading toward the reference. |
| `Dwa` | A dynamic window: tries the velocities reachable within one control period, simulates each, drops any that would hit an obstacle, scores the rest. `None` when nothing is safe. |
| `rebuild` | Offline: drives the whole path with `Dwa` from its start, at a speed profile, and returns a timestamped `RebuiltTrajectory`. |
| `speed_profile` | The target speed per path point: recorded speed × `speed_scale`, curvature cap, acceleration limits. |
| `project`, `project_near`, `sample_at`, `path_length` | Path geometry: closest point (arc length, signed lateral error, reference heading), point at an arc length. The `recovery` stage can use these for its off-course test. |

### Pure pursuit

```rust
let pp = PurePursuit::default();
let cmd = pp.command(&path, pose, 2.0);            // closest point over the whole path
let cmd = pp.command_near(&path, pose, 2.0, s);    // closest point near arc length s
```

The look-ahead is `lookahead + lookahead_gain·speed`, at most `max_lookahead`.
The velocity is the path's direction at the closest point plus the vector back
to the path divided by the look-ahead. On a straight path that is exactly
"drive at the point one look-ahead down the path". On a curve it is not: a
holonomic robot that aims at a point on a circle settles inside it by about
`L²κ/2` (0.3 m for a 1.1 m look-ahead on a 2 m radius), and this does not (the
test drives a 2 m radius at 2 m/s within 3 cm). Within one look-ahead of the
end it aims at the last point and slows in proportion to the distance left.

### DWA

```rust
let dwa = Dwa::default();
match dwa.plan_near(pose, current_cmd, &path, &obstacles, s) {
    Some(cmd) => drive(cmd),
    None => stop_and_replan(),          // nothing reachable is safe
}
```

Each call:

1. Finds the closest point on the path and the desired speed there: the
   path's `speed` (on a rebuilt path, the speed profile), at least `min_speed`
   so a recording that starts from rest gets going, at most `max_v`, and at
   most `√(2·max_accel·distance left)` so it stops at the end.
2. Bends the reference round obstacles: any path point inside an obstacle
   (inflated by `robot_radius + detour_margin`) is pushed sideways out of it,
   away from the obstacle's centre (to the left if the centre is on the path).
   The robot then steers round early instead of driving up to the obstacle and
   stopping in front of it (the classic DWA local minimum).
3. Samples target velocities: standing still, the pure-pursuit velocity on the
   bent reference, and `speed_samples × angle_samples` (5 × 32) velocities on
   the disc up to the desired speed. The targets are in the path's frame (along,
   left), so "follow the path at 2 m/s" stays on a curve.
4. Simulates each target for `horizon` seconds, accelerating toward it at most
   `max_accel`: first one `dt` (that step is the command that will be sent, so
   it is reachable from `current` by construction), then `sim_dt` steps, then
   the distance needed to stop from where it ends up. Every segment is checked
   against every obstacle inflated by `robot_radius`; touching one rejects the
   target.
5. Scores the survivors (higher wins):
   `progress·Δs − path·offPath + heading·cos(angle to the tracking velocity)
   + clearance·min(clearance, cap)/cap − speed·|speed − desired|/max_v`,
   with `offPath` the distance from the bent reference halfway to and at the
   scoring time (`look-ahead / desired speed`, within `[dt, horizon]`).
6. Sets `omega` from the heading loop, limited by `max_omega` and `max_alpha`.

A robot already inside an inflated obstacle (it was pushed, or an obstacle
appeared) may only move straight out of it, so it is never stuck there.

### Rebuild

```rust
let params = RebuildParams { speed_scale: 0.6, ..RebuildParams::default() }; // practice pace
let traj = rebuild(&path, &obstacles, &params);
if traj.reached_end {
    std::fs::write("ghosts/auto1.rebuilt.csv", traj.to_csv())?;   // the caller does the I/O
}
```

The simulated robot starts at rest on the path's first pose and is driven by
`Dwa` every `dwa.dt` (one `TrajPoint` per step, so 50 Hz by default) along the
path with its `speed` replaced by `speed_profile`:

- recorded speed × `speed_scale`, capped at `max_v`;
- `v ≤ √(max_lat_accel / |κ|)` from the path's curvature;
- speeding up and slowing down limited to what `max_accel` leaves after the
  turn's own `v²|κ|` (the friction circle), starting and ending at rest.

It stops when it is within `goal_tolerance` of the last point and that far
along the path (so a closed loop is driven all the way round), when `Dwa`
returns `None`, after `stall_time` without progress, or at `max_time`.
`reached_end` says which: `false` means the path is blocked or the planner gave
up, and `points` ends where it did.

`RebuiltTrajectory::samples()` gives `ghost_replay::Sample`s and `to_csv()`
the text `ghost_replay::to_csv` writes (`t,x,y,thetaDeg`, FrcCatalyst's
format), so the result can go straight to `ghosts/<name>.rebuilt.csv`.

## Parameters

`Dwa::default()`:

| Field | Default | Meaning |
|---|---|---|
| `max_v` | 4.0 m/s | top speed |
| `max_accel` | 3.0 m/s² | translational acceleration (vector magnitude) |
| `max_omega` | 2π rad/s | turn rate |
| `max_alpha` | 4π rad/s² | turn-rate change |
| `heading_kp` | 4.0 /s | heading gain |
| `dt` | 0.02 s | control period |
| `horizon` | 1.5 s | simulation length per candidate |
| `sim_dt` | 0.05 s | simulation step after the first `dt` |
| `robot_radius` | 0.5 m | obstacle inflation (half the bumper diagonal) |
| `lookahead`, `lookahead_gain` | 0.6 m, 0.3 s | look-ahead `= 0.6 + 0.3·speed` |
| `min_speed` | 0.3 m/s | floor on the desired speed away from the end |
| `clearance_cap` | 1.0 m | clearance beyond this earns nothing |
| `detour_margin` | 0.15 m | extra room the bent reference keeps |
| `speed_samples`, `angle_samples` | 5, 32 | sampling of the velocity disc |
| `weights` | path 0.5, progress 0.5, heading 2.0, clearance 0.3, speed 1.0 | score weights |

`PurePursuit::default()`: `lookahead` 0.5 m, `lookahead_gain` 0.3 s,
`max_lookahead` 2.0 m, `heading_kp` 4.0, `max_omega` 2π rad/s.

`RebuildParams::default()`: `Dwa::default()`, `speed_scale` 1.0,
`max_lat_accel` 3.0 m/s², `goal_tolerance` 0.05 m, `max_time` 60 s,
`stall_time` 2 s.

These are starting points, not measured values: `max_v`, `max_accel`,
`max_lat_accel` and `robot_radius` should come from the real robot.

## Limits

- Obstacles are circles. A wall or the field edge is a row of circles.
- The robot is a circle for collision purposes; heading never causes a
  collision. A long rectangular robot needs `robot_radius` = half its diagonal,
  which is conservative along its sides.
- DWA is local. It goes round an obstacle on the path, but a dead end (a wall
  across the path, a U-shaped pocket) stops it: `plan` keeps returning a
  standstill or creeping command and `rebuild` gives up after `stall_time`
  with `reached_end = false`. A global replan is the `recovery` stage's job.
- When the closest point on the path is ambiguous (the path crosses itself),
  `plan`/`command`/`project` may jump between passes; use the `_near` forms
  with the last arc length. `rebuild` does.
- Obstacles are static within one call. Moving obstacles work only as far as
  re-planning every `dt` keeps up with them.
- Non-finite inputs are tolerated (ignored obstacles, zero commands, defaults
  for bad parameters) rather than reported.

## Deviations from the spec sketch (§6.4)

| Sketch | Here | Why |
|---|---|---|
| `PurePursuit { lookahead }`, `steer(..) -> (steering angle, v)` | `PurePursuit { lookahead, lookahead_gain, max_lookahead, heading_kp, max_omega }`, `command(..) -> Command` | swerve: there is no steering angle; velocity and heading are separate. Adaptive look-ahead. |
| PP aims at the look-ahead point | path direction + pull back over the look-ahead | identical on straight paths; does not cut the inside of curves (see above) |
| `Dwa { max_v, max_w, dt, horizon }`, `plan(pose, path, obs) -> (v, ω)` | more fields (see the table), `plan(pose, current, path, obs) -> Option<Command>` | needs the current command for the acceleration window; `None` when nothing is safe; holonomic velocities instead of `(v, ω)`; heading is not sampled (it cannot collide) |
| sample `(v, ω)` around the current velocity | sample target velocities over the disc, reach them through the acceleration limit, simulate | a holonomic window; candidates that need several periods to get round an obstacle are found, and the first step is reachable by construction |
| — | the reference is bent round obstacles before scoring | without it the robot stops in front of an obstacle on the path |
| `TrajPoint { x, y, theta_deg, v }` | adds `t` | the rebuilt trajectory is written as `t,x,y,thetaDeg` |
| `RebuiltTrajectory { points }` | adds `reached_end`; `samples()`, `to_csv()`, `duration()` | the caller must know when the path was blocked |
| — | `rebuild`, `RebuildParams`, `speed_profile` | the offline step the task asks for |
| — | `project`, `project_near`, `sample_at`, `path_length`, `Projection` | path geometry for callers (and `recovery`) without depending on `traj-smooth`'s functions |

## Tests

`cargo test -p traj-replan`: projection on a line and near a self-crossing
path; pure pursuit converges onto a straight path from 1 m off, does not cut a
2 m curve, tracks the reference heading while travelling elsewhere, turns the
short way across ±180°, stops at the end; DWA follows a path on an empty field,
keeps every step within the acceleration and rate limits, goes round an
obstacle on the path with clearance and rejoins, returns `None` driving fast
into a wall it cannot avoid, moves outward from inside an obstacle, brakes on
an empty path, survives NaN and degenerate input; rebuild has monotonic time,
respects the curvature cap on an arc, follows `speed_scale`, drives a closed
loop all the way round, reports a blocked path, handles empty and one-point
paths, and writes the ghost CSV.
