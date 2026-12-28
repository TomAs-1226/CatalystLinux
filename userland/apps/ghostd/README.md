# ghostd

Catalyst Ghost on the Arc, end to end. The four Ghost crates each do one
stage; `ghostd` joins them into something to run.

```
FrcCatalyst records    ghosts/<name>.csv
        │
        ▼  ghostd rebuild
  traj-smooth   denoise, down-weight slips, spline, equal-arc resample → ReferencePath
  traj-replan   drive it in simulation round obstacles               → RebuiltTrajectory
  landing       write ghosts/<name>.rebuilt.csv (FrcCatalyst's own format)
        │
        ▼  ghostd run  (every 20 ms)
  sensor-merge  IMU/Yaw + vision pose (NT) + PMW3901 flow             → FusedPose
  recovery      grade against the path: Follow / Replan / Stop; after a hit,
                vision resets the filter
  traj-replan   pure pursuit (follow) or DWA (replan)                 → Command
  landing       /Catalyst/<base>/Pose, Ref, State  (+ Cmd)
```

## Rebuild (offline)

```sh
ghostd rebuild /home/lvuser/deploy auto-left
ghostd rebuild /home/lvuser/deploy auto-left --obstacles "4.5,4.1,0.6;8.2,2.0,0.4" --speed-scale 0.8
```

Reads `ghosts/auto-left.csv` under the deploy directory and writes
`ghosts/auto-left.rebuilt.csv` in exactly the format FrcCatalyst writes
(`# Catalyst ghost replay — t,x,y,thetaDeg`). On the robot, replay it as the
ghost named `auto-left.rebuilt`; nothing in FrcCatalyst changes. Exits 1 when
the rebuilt drive is blocked before the end of the path. `--dry-run` writes
nothing.

## Run (live)

```sh
# Match use: serve the fused pose and health to the Systemcore, follow nothing.
ghostd run --rio 10.58.5.2 --flow /dev/spidev1.1 --flow-cpm 4000 --flow-offset 0.10,0.0

# Also follow a ghost on the Arc and publish Ref and Cmd.
ghostd run --rio 10.58.5.2 --deploy /data/ghost/deploy --name auto-left --flow /dev/spidev1.1
```

The Systemcore runs the ghost (FrcCatalyst's `CatalystGhost`); the Arc is an
extra sensor board. With `.arcAssist()` on the robot, `CatalystGhost` drives by
this pose while `Health` keeps beating and says the pose is good, and by the
robot's own pose (from the last good correction) when the Arc dies, so a
burnt-out Arc slows correction but never stops the autonomous. See
FrcCatalyst's `docs/advanced/ghost.md`, "With a Catalyst Arc".

| input | from | notes |
|---|---|---|
| heading | `/Catalyst/IMU/Yaw` (degrees) | FrcCatalyst's `DualIMU`/`CatalystIMU` log. Its zero need not be the field's: ghostd learns the offset from the first vision pose, and again after any vision reset. |
| vision pose | `/Catalyst/Vision/Standalone/Pose` (`[x, y, rad]`) | `StandaloneVisionPose`'s log. A new value is a new measurement. Any `double[3]` topic works (`--vision-topic`). |
| flow | PMW3901 on spidev (`--flow`) | rotation-compensated with the fused yaw rate; frames with surface quality under 20 are dropped. |

| output | type | |
|---|---|---|
| `/Catalyst/<base>/Pose` | `struct:Pose2d` | fused pose, every cycle |
| `/Catalyst/<base>/Health` | `double[4]` | `[beat, ok, position sigma m, heading sigma deg]`, every cycle; `beat` counts cycles, so it changes even when the robot stands still |
| `/Catalyst/<base>/State` | string | `TRACKING` with no ghost named; else `FOLLOW`, `REPLAN`, `RECOVERY`, `STOPPED` |
| `/Catalyst/<base>/Ref` | `struct:Pose2d[]` | with `--name`: the reference path, every 5 s |
| `/Catalyst/<base>/Cmd` | `double[3]` | with `--name`: field-relative `[vx m/s, vy m/s, omega rad/s]`; zero on Stop |

`Cmd` is new: nothing in FrcCatalyst reads it. It is there for a robot-side
command that wants to drive the Arc's plan; until one does, ghostd only
watches and reports. The robot always keeps the final say.

`--base` defaults to `Ghost/Rebuilt` (changed 2026-12-27 from the spec's
`Ghost`): FrcCatalyst's own `GhostReplay` publishes `Ghost/Pose`, and
`CatalystGhost`'s Arc assist reads `Ghost/Rebuilt`.

## Calibrate the flow sensor

On the robot, disabled, on carpet, with the robot program running (ghostd reads
its gyro on `/Catalyst/IMU/Yaw`):

```sh
ghostd calibrate --flow /dev/spidev1.1 --rio 10.58.5.2 --push-metres 1.5 --strafe-metres 1.0
```

It asks for three moves, each started and ended with Enter:

1. **Push forward** a measured distance: counts per metre (`FLOW_CPM`) and how
   the sensor is turned on the robot (`FLOW_ROTATE`, degrees).
2. **Strafe left** a measured distance, without turning: whether the sensor
   sees the carpet mirrored (`FLOW_MIRROR`), as a board fitted face-up would.
   It also warns when the strafe's counts per metre differ from the push's by
   more than 15%.
3. **Spin on the spot**, at least a full turn: the sensor's offset from the
   centre of rotation (`FLOW_OFFSET`), fitted against the gyro, and how much
   travel is left after compensation (should be well under 1 mm per frame).

It prints the `FLOW_*` lines for `/data/catalyst/ghostd.conf`. The offset is
fitted as the gyro sees it, so a gyro with a reversed sign is already allowed
for and `FLOW_SIGN` stays `+1`. Repeat each move twice; the numbers should
agree within a few percent. The arithmetic is `src/calibrate.rs`, tested
against a simulated sensor that is turned 90°, mirrored and off-centre.

## Tests

`cargo test -p catalyst-ghostd`: obstacle parsing; a full rebuild that writes
a CSV FrcCatalyst can replay; a rebuild round an obstacle that never enters it;
a missing ghost is an error; the live loop holds still until vision places the
robot and then follows; it replans when far off; and a closed loop where a
simulated swerve robot drives on ghostd's own commands with a noisy flow sensor
and a camera at 5 Hz, is shoved 0.6 m sideways halfway (the flow sensor never
sees it), and must still finish the path within 15 cm.

## Before it drives a robot

- Calibrate the flow sensor on the robot: `--flow-cpm`, `--flow-sign`, and
  which way the sensor's axes face (see `flow-sensor`).
- Tune the defaults (`traj-replan`'s `max_v`, `max_accel`, `robot_radius`;
  `recovery`'s thresholds) from logged matches.
- The Arc's own LSM6DS3 pair is not read yet (no driver crate); hit detection
  through the IMU needs it. Until then a hit shows up as rejected tags, which
  `recovery` also handles.

## The Arc's own IMU (`--imu`)

`ghostd run --imu <mount>` streams the Arc's LSM6DS3 (the `lsm6ds3` crate, hardware FIFO, 208 Hz by
default) and feeds it to the pose filter each cycle: the gyro averaged over the cycle, and the
accelerometer sample with the largest planar acceleration, so a hit between two cycles reaches
`recovery` instead of being averaged away. Without it, hit detection on the board has no
accelerometer. `<mount>` maps robot x, y, z to chip axes (`x,y,z`, `-y,x,z`, ...; mirror images are
refused). If the IMU is missing (no driver, who-am-i failing) or another program holds it (an autorun
`.arc` that uses `imu`), ghostd warns once and carries on without it. Set in the config as `IMU=` and
`IMU_HZ=`; the shipped example has `IMU=x,y,z`.
