# recovery

Catalyst Ghost, stage 4: notice when the robot has been hit or has left its
path, and answer in steps. Also where Ghost's results land: the rebuilt CSV and
the `/Catalyst/Ghost/*` topics.

Spec: `docs/轨迹重建与合并计算设计.md`, §2 stage 4, §6.5 and §6.6.

## The graded answer

| situation | `RecoveryAction` | `RebuildState` |
|---|---|---|
| on the path, within `lat_err_thresh` (0.35 m) and `heading_err_thresh` (25°) | `Follow` — the follower pulls the small error back | `FOLLOW` |
| further off | `Replan` — plan a way back (`traj-replan`) | `REPLAN` |
| just hit, and no tag seen since | `Stop` — hold until vision confirms the pose | `RECOVERY` |
| the pose is not trustworthy (`FusedPose::ok` false) | `Stop`, then after `lost_timeout_s` (0.5 s)... | `RECOVERY`, then `STOPPED` |

Once replanning, the robot goes back to following only when the error is under
half the thresholds (`rejoin_fraction`), so it does not flap between the two at
the edge.

The heading error is measured against the lead driver's recorded heading, not
the direction of travel: the robots are swerve, and a ghost may drive sideways.

## Alongside vision

A hit is exactly what odometry gets wrong: the wheels slip, the flow sensor
skids, and the filter keeps a pose the robot has been shoved away from. So
`RecoveryMonitor::step` works alongside vision:

- A **hit** is a planar acceleration over `accel_spike_thresh` (18 m/s²) or a
  rigid-body residual between the two IMUs over `flex_spike_thresh`
  (10 m/s²), both from `sensor-merge`'s diagnostics.
- For `recovery_window_s` (1.5 s) after a hit, a tag that the filter rejects
  as too far from its belief is taken as the truth, and the filter is reset to
  it (`PoseFuser::reset_absolute`).
- Without a hit, `diverged_after_rejects` (2) rejected tags in a row mean the
  same thing: the filter, not the camera, is the odd one out.

## Use

```rust
use recovery::{landing, RecoveryAction, RecoveryMonitor};

let mut monitor = RecoveryMonitor::default();
// each cycle, after the fuser has taken this cycle's observations:
let d = monitor.step(dt, &mut fuser, &reference_path);
match d.action {
    RecoveryAction::Follow => { /* pure pursuit / DWA along the path */ }
    RecoveryAction::Replan => { /* traj-replan from d.pose.pose back to the path */ }
    RecoveryAction::Stop => { /* zero the drive */ }
}
landing::publish_rebuilt(&mut nt, &landing::GhostTopics::default(), d.pose.pose, &reference_path.points, d.state)?;
nt.flush()?;
```

`assess(&params, fused_pose, &path, accel_spike)` is the same grading with no
memory, as the spec sketched it.

## Landing (`recovery::landing`)

- `write_rebuilt_csv(name, dir, &samples)` writes
  `<dir>/ghosts/<name>.rebuilt.csv` in FrcCatalyst's own format (through
  `ghost-replay`, so the format lives in one place). On the robot `dir` is the
  deploy directory, and FrcCatalyst replays it unchanged as the ghost named
  `<name>.rebuilt`.
- `publish_rebuilt(sink, topics, pose, reference, state)` publishes
  `Ghost/Pose` as `struct:Pose2d`, `Ghost/Ref` as `struct:Pose2d[]` and
  `Ghost/State` as a string, under `/Catalyst/`, converting degrees to the
  radians WPILib's `Rotation2d` holds. `catalyst_nt::Publisher` implements
  `GhostSink`; anything else can too.

**Topic clash.** FrcCatalyst's `GhostReplay` on the roboRIO already publishes
`/Catalyst/Ghost/Pose`. If both run at once they publish one topic from two
places. `GhostTopics { base: "Ghost/Rebuilt".into() }` moves the Arc's topics
aside; the default stays the spec's `Ghost`.

## Tests

`cargo test -p recovery`: projection signs and heading wrap, heading against a
sideways (swerve) path, the graded assessment, following on the path, stopping
when never placed, replanning with hysteresis, a hit resolved by vision, a
diverged filter reset without a hit, stopping after the lost timeout, the
rebuilt CSV round-tripping in FrcCatalyst's format, and publishing in WPILib
units.

## Limits

- The thresholds are starting points; tune them from logged matches.
- After a hit the robot holds still until a tag confirms its pose (or the
  window passes). On a field section with no tags in view that is up to
  `recovery_window_s`.
- It needs a camera publishing tag poses into `sensor-merge`; with no vision at
  all, a hit can only be detected, not corrected.
