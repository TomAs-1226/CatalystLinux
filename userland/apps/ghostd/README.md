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
ghostd run --rio 10.58.5.2 --deploy /home/lvuser/deploy --name auto-left --base Ghost/Rebuilt \
           --flow /dev/spidev0.0 --flow-cpm 4000 --flow-offset 0.10,0.0
```

| input | from | notes |
|---|---|---|
| heading | `/Catalyst/IMU/Yaw` (degrees) | FrcCatalyst's `DualIMU`/`CatalystIMU` log. Its zero need not be the field's: ghostd learns the offset from the first vision pose, and again after any vision reset. |
| vision pose | `/Catalyst/Vision/Standalone/Pose` (`[x, y, rad]`) | `StandaloneVisionPose`'s log. A new value is a new measurement. Any `double[3]` topic works (`--vision-topic`). |
| flow | PMW3901 on spidev (`--flow`) | rotation-compensated with the fused yaw rate; frames with surface quality under 20 are dropped. |

| output | type | |
|---|---|---|
| `/Catalyst/<base>/Pose` | `struct:Pose2d` | fused pose |
| `/Catalyst/<base>/Ref` | `struct:Pose2d[]` | the reference path, every 5 s |
| `/Catalyst/<base>/State` | string | `FOLLOW`, `REPLAN`, `RECOVERY`, `STOPPED` |
| `/Catalyst/<base>/Cmd` | `double[3]` | field-relative `[vx m/s, vy m/s, omega rad/s]`; zero on Stop |

`Cmd` is new: nothing in FrcCatalyst reads it. It is there for a robot-side
command that wants to drive the Arc's plan; until one does, ghostd only
watches and reports. The robot always keeps the final say.

`--base` defaults to the spec's `Ghost`. FrcCatalyst's own `GhostReplay` also
publishes `Ghost/Pose`, so when both run use `--base Ghost/Rebuilt`.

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
