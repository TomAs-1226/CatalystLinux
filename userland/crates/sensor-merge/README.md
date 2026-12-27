# sensor-merge

Catalyst Ghost, stage 2: the robot's field pose from every sensor the Catalyst
Arc can see, with how sure it is. Ghost's other stages build on it: a recorded
path can only be followed, and a robot that was hit only pulled back onto it,
from a pose that is right.

Spec: `docs/轨迹重建与合并计算设计.md`, §2 stage 2 and §6.3.

## What it does

`PoseFuser` is an extended Kalman filter over the planar state

```
[x, y, θ, vx, vy, ω]     field frame: metres, radians, m/s, rad/s
```

It takes observations one at a time, in whatever order they arrive:

| `Obs` | from | corrects |
|---|---|---|
| `Imu(Sample)` | LSM6DS3 (SPI) or the Pigeon 2 forwarded over NetworkTables | ω from the gyro; the accelerometer drives the velocity between other corrections |
| `ImuPair { a, b }` | both IMUs read together | the same, with the two gyros averaged, plus `imu-fusion`'s rigid-body residual: when the structure between the IMUs flexes or the robot is hit, the accelerometers are not trusted for that step, and the residual is reported |
| `Flow { dx, dy }` | PMW3901, after `flow-sensor`'s rotation compensation, in metres | the robot's velocity, in its own frame |
| `Yaw { theta_deg }` | the Pigeon 2's own fused yaw, zeroed to the field | heading |
| `AprilTag { pose, tag_id }` | vision | x, y and heading: the absolute anchor that stops drift |

Each call is `update(dt, obs)`, where `dt` is the time since the previous call;
it predicts over `dt` and then applies `obs`. It returns a `FusedPose`:

```rust
pub struct FusedPose {
    pub pose: Pose2,     // metres, degrees in (-180, 180]
    pub cov: [f64; 6],   // diagonal: x, y (m²), θ (deg²), vx, vy ((m/s)²), ω ((rad/s)²)
    pub ok: bool,        // placed on the field, and position/heading σ under the limits
}
```

`Pose2` is `ghost_replay::Pose`, the type that reads and writes FrcCatalyst's
ghost CSV, so poses move between the stages without conversion.

### Outliers and hits

A tag whose normalised innovation (chi-square, 3 degrees of freedom) is over
`tag_gate` (16.3, the 99.9 % point) is rejected, so one bad detection cannot
move the robot across the field. `diagnostics()` counts rejected tags, in a row
too, and keeps the last one. Several rejected in a row usually mean the filter
is wrong, not the camera (the robot was hit or picked up): the `recovery` stage
then calls `reset_absolute(pose)`, which places the robot where vision says it
is and drops what the filter believed.

`diagnostics()` also gives the latest planar acceleration (`accel_mag`) and the
two IMUs' rigid-body residual (`flex_mag`), which is where a hit shows first.

## Example

```rust
use sensor_merge::{MergeParams, Obs, PoseFuser, Pose2};
use imu_fusion::{Sample, Vec3};

let mut f = PoseFuser::new(MergeParams::default());

// Vision places the robot.
f.update(0.0, Obs::AprilTag { pose: Pose2 { x: 2.0, y: 1.0, theta_deg: 90.0 }, tag_id: 7 });

// Then each loop, whatever has arrived:
let gyro = Sample { ang_vel: Vec3::new(0.0, 0.0, 0.3), lin_acc: Vec3::new(0.5, 0.0, 0.0) };
f.update(0.005, Obs::Imu(gyro));
let fused = f.update(0.005, Obs::Flow { dx: 0.004, dy: 0.0 });

if fused.ok {
    // drive by fused.pose
}
```

## Parameters

`MergeParams::default()` suits an FRC swerve robot. All are noise levels (one
standard deviation) or limits:

| field | default | meaning |
|---|---|---|
| `gyro_sigma` | 0.02 rad/s | gyro noise |
| `accel_sigma` | 0.6 m/s² | accelerometer noise when it drives the prediction |
| `accel_walk` | 4.0 m/s² | how fast velocity may change unseen when no fresh accelerometer sample (under 50 ms old) is there |
| `omega_walk` | 8.0 rad/s² | how fast ω may change unseen |
| `flow_sigma` | 0.05 m/s | flow velocity noise |
| `yaw_sigma_deg` | 0.5° | Pigeon yaw noise |
| `tag_sigma_xy`, `tag_sigma_deg` | 0.05 m, 2° | AprilTag pose noise |
| `tag_gate` | 16.3 | chi-square gate for tags |
| `lever_arm` | 0 | from IMU `a` to IMU `b`, metres, for `ImuPair` |
| `flex_limit` | 6 m/s² | rigid-body residual above which the accelerometers are skipped for a step |
| `ok_pos_sigma`, `ok_heading_sigma_deg` | 0.3 m, 5° | uncertainty under which `ok` is true |
| `max_dt` | 0.1 s | the longest step predicted at once, so a stall cannot blow up the state |

The tag noise should really grow with the tag's distance and angle; until the
vision side reports those, it is one fixed value.

## Limits, and what is still to measure on the robot

- The noise values are reasonable starting points, not measured ones. Log a
  match with the robot's real sensors and tune them.
- Accelerometer bias is not estimated. Between flow and tag corrections an
  offset accelerometer drifts the velocity; flow corrects it within a frame or
  two. On a tilted robot (a ramp, a bump) gravity leaks into x and y.
- `Flow` must already be in metres, in the robot's frame, and
  rotation-compensated. `flow-sensor`'s scale (`RAD_PER_COUNT`) and the sign
  of its gyro compensation are not yet calibrated on the board (see that
  crate's README); until they are, flow velocities can be off by a scale and
  a sign.
- Attitude (roll, pitch) is not part of this filter: the robot is assumed
  level. `neon-dsp`'s Mahony/Madgwick filters give attitude if it is needed;
  for a ground robot without a magnetometer they do not add a yaw reference,
  so this filter takes yaw rate straight from the gyro instead.
- The Pigeon 2 comes over NetworkTables from the roboRIO (route A in
  `docs/给Claude的协作需求.md`); Phoenix 6 CAN frames are not decoded.

## Tests

`cargo test -p sensor-merge` (19 tests and the doc example; they also pass on
`armv7-unknown-linux-gnueabihf` under qemu): standing still, driving on flow,
flow in the robot's frame, a swerve strafing while it turns, the gyro
integrating heading, heading wrapping through ±180°, tags pulling drift back,
a wild tag rejected, `reset_absolute`, uncertainty growing without
measurements, Pigeon yaw, `ImuPair` averaging and flagging a hit, the
accelerometer driving velocity, NaN/negative/infinite inputs not poisoning the
state, the covariance staying symmetric and positive.
