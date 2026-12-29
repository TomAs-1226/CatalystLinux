//! `ghostd`: Catalyst Ghost on the Arc. See the crate docs and README.
//!
//! ```text
//! ghostd rebuild <deploy-dir> <name> [--obstacles "x,y,r;..."] [--speed-scale k] [--dry-run]
//! ghostd run --rio <address> [--deploy <dir> --name <name>] [--base Ghost/Rebuilt] [--flow /dev/spidevX.Y]
//! ```

use std::time::{Duration, Instant};

use catalyst_ghostd::calibrate::{fit_mount, fit_spin, FlowCalibration, FlowMount, SpinFrame};
use catalyst_ghostd::{health, imu_cycle, parse_obstacles, rebuild_ghost, Inputs, LiveGhost, Pose2, RebuildOptions, Tracker};
use recovery::landing::GhostTopics;
use recovery::RecoveryParams;
use sensor_merge::MergeParams;

const USAGE: &str = "\
ghostd — Catalyst Ghost on the Arc

  ghostd rebuild <deploy-dir> <name> [--obstacles \"x,y,r;...\"] [--speed-scale k] [--dry-run]
      Smooth <deploy-dir>/ghosts/<name>.csv, drive it round the obstacles in
      simulation, and write <deploy-dir>/ghosts/<name>.rebuilt.csv
      (FrcCatalyst's own format: replay it as the ghost <name>.rebuilt).

  ghostd run --rio <address> [--deploy <dir> --name <name>] [options]
      Read the robot's heading and vision pose from NetworkTables, fuse them
      with the Arc's flow sensor, and publish /Catalyst/<base>/{Pose,State,Health}
      every cycle. FrcCatalyst's CatalystGhost uses that pose while Health is
      fresh and falls back to the robot's own when the Arc goes quiet.
      With --name, also follow that ghost: grade the pose against its path
      and publish <base>/Ref and <base>/Cmd.
        --base <key>          topic base under /Catalyst (default Ghost/Rebuilt)
        --yaw-topic <t>       default /Catalyst/IMU/Yaw (degrees)
        --vision-topic <t>    default /Catalyst/Vision/Standalone/Pose ([x, y, rad])
        --flow <spidev>       read a PMW3901 flow sensor, e.g. /dev/spidev0.0
        --flow-cpm <n>        flow counts per metre (default 4000)
        --flow-rotate <deg>   how the sensor is turned on the robot (default 0)
        --flow-mirror <yes|no> the sensor sees the carpet mirrored (default no)
        --flow-offset <x,y>   sensor offset from the centre of rotation, metres
        --flow-sign <+1|-1>   reverse the gyro rate for compensation (default +1)
                              All five come from `ghostd calibrate`.
        --imu <mount>         read the Arc's own LSM6DS3 and fuse it (its gyro, and
                              its accelerometer for hits). <mount> maps robot
                              x,y,z to chip axes, e.g. x,y,z or -y,x,z
        --imu-hz <n>          IMU sample rate, the nearest the chip offers (default 208)
        --hz <n>              loop rate (default 50)

  ghostd calibrate --flow <spidev> --rio <address> [--push-metres 1.5] [--strafe-metres 1.0]
      Calibrate the flow sensor on the robot, guided: push it forward a
      measured distance, strafe it left, spin it on the spot. Prints the
      FLOW_* lines for /data/catalyst/ghostd.conf. Needs the robot program
      running (for its gyro on --yaw-topic, default /Catalyst/IMU/Yaw).
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("rebuild") => rebuild(&args[1..]),
        Some("run") => run(&args[1..]),
        Some("calibrate") => calibrate(&args[1..]),
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("ghostd: {e}");
        std::process::exit(1);
    }
}

/// `--key value` options after the positional arguments.
struct Opts<'a> {
    pos: Vec<&'a str>,
    kv: Vec<(&'a str, &'a str)>,
    flags: Vec<&'a str>,
}

fn opts<'a>(args: &'a [String], flags: &[&str]) -> Result<Opts<'a>, String> {
    let mut o = Opts { pos: vec![], kv: vec![], flags: vec![] };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if let Some(k) = a.strip_prefix("--") {
            if flags.contains(&k) {
                o.flags.push(k);
            } else {
                let v = it.next().ok_or_else(|| format!("--{k} needs a value"))?;
                o.kv.push((k, v));
            }
        } else {
            o.pos.push(a);
        }
    }
    Ok(o)
}

impl Opts<'_> {
    fn get(&self, k: &str) -> Option<&str> {
        self.kv.iter().rev().find(|(key, _)| *key == k).map(|(_, v)| *v)
    }
    fn num(&self, k: &str, default: f64) -> Result<f64, String> {
        match self.get(k) {
            None => Ok(default),
            Some(v) => v.parse().ok().filter(|x: &f64| x.is_finite()).ok_or(format!("--{k}: {v:?} is not a number")),
        }
    }
    fn need(&self, k: &str) -> Result<&str, String> {
        self.get(k).ok_or(format!("--{k} is required\n\n{USAGE}"))
    }
}

fn rebuild(args: &[String]) -> Result<(), String> {
    let o = opts(args, &["dry-run"])?;
    let [dir, name] = o.pos[..] else { return Err(format!("rebuild wants <deploy-dir> <name>\n\n{USAGE}")) };
    let mut ro = RebuildOptions::default();
    if let Some(s) = o.get("obstacles") {
        ro.obstacles = parse_obstacles(s)?;
    }
    ro.rebuild.speed_scale = o.num("speed-scale", 1.0)?;
    let r = rebuild_ghost(dir, name, &ro, o.flags.contains(&"dry-run"))?;
    println!(
        "{name}: {} samples in ({} kept, {} slips), path {:.2} m in {} points, rebuilt drive {:.2} s{}",
        r.stats.input_samples,
        r.stats.kept_samples,
        r.stats.slip_samples,
        r.arc_len,
        r.path_points,
        r.duration,
        if r.reached_end { "" } else { " — DID NOT REACH THE END (blocked?)" }
    );
    if let Some(p) = r.out {
        println!("wrote {}", p.display());
    }
    if !r.reached_end {
        return Err("the rebuilt drive is blocked before the end of the path".into());
    }
    Ok(())
}

/// Where `ghostd run` publishes unless `--base` says otherwise. FrcCatalyst's
/// `GhostReplay` owns `Ghost/Pose`; `CatalystGhost`'s Arc assist reads here.
const DEFAULT_BASE: &str = "Ghost/Rebuilt";

fn run(args: &[String]) -> Result<(), String> {
    let o = opts(args, &[])?;
    let rio = o.need("rio")?;
    let topics = GhostTopics { base: o.get("base").unwrap_or(DEFAULT_BASE).to_string() };
    let yaw_topic = o.get("yaw-topic").unwrap_or("/Catalyst/IMU/Yaw").to_string();
    let vision_topic = o.get("vision-topic").unwrap_or("/Catalyst/Vision/Standalone/Pose").to_string();
    let hz = o.num("hz", 50.0)?.clamp(5.0, 200.0);

    // With a ghost named: follow it. Without: only track the pose and serve it.
    let mut live = match o.get("name") {
        Some(name) => {
            let dir = o.need("deploy")?;
            // The path to follow: the rebuilt ghost if there is one, else the raw one.
            let raw = ghost_replay::load(dir, &format!("{name}.rebuilt"))
                .or_else(|_| ghost_replay::load(dir, name))
                .map_err(|e| format!("reading ghost {name:?} under {dir}: {e}"))?;
            let path = traj_smooth::smooth(&raw, &traj_smooth::SmoothParams::default());
            if path.points.len() < 2 {
                return Err(format!("ghost {name:?} gives a path of {} points", path.points.len()));
            }
            let reference: Vec<Pose2> = path.points.clone();
            eprintln!("ghostd: following {name:?} ({} points), publishing /Catalyst/{}/*", reference.len(), topics.base);
            Some((LiveGhost::new(path, MergeParams::default(), RecoveryParams::default()), reference))
        }
        None => {
            eprintln!("ghostd: no ghost named: tracking the pose only, publishing /Catalyst/{}/{{Pose,State,Health}}", topics.base);
            None
        }
    };
    let mut tracker = Tracker::new(MergeParams::default());

    let mut flow = flow_sensor_from(&o)?;
    let imu = imu_from(&o)?;

    let nt_in = nt4::Client::connect_with(rio, "ghostd", &[&yaw_topic, &vision_topic], &[&vision_topic]);
    let mut nt_out = None;
    let mut last_vision: Option<Vec<f64>> = None;
    let period = Duration::from_secs_f64(1.0 / hz);
    let mut last = Instant::now();
    let mut ref_sent = Instant::now() - Duration::from_secs(60);
    let mut beat: u64 = 0;

    loop {
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f64();
        last = now;

        let mut inp = Inputs { yaw_deg: nt_in.f64(&yaw_topic), ..Default::default() };
        if let Some(v) = nt_in.get(&vision_topic).and_then(|v| v.as_f64s().map(<[f64]>::to_vec)) {
            if v.len() >= 3 && last_vision.as_ref() != Some(&v) {
                inp.vision = Some(Pose2 { x: v[0], y: v[1], theta_deg: v[2].to_degrees() });
                last_vision = Some(v);
            }
        }
        if let Some(rx) = imu.as_ref() {
            let batch: Vec<_> = rx.try_iter().collect();
            inp.imu = imu_cycle(&batch);
        }
        if let Some(f) = flow.as_mut() {
            let fuser = live.as_ref().map_or(tracker.fuser(), |(g, _)| g.fuser());
            let omega = fuser.velocity().2 as f32;
            inp.flow = f.read(omega, dt as f32);
        }

        let (fused, state, command) = match live.as_mut() {
            Some((g, _)) => {
                let out = g.cycle(dt, &inp);
                (out.decision.pose, out.decision.state.as_str(), Some(out.command))
            }
            None => (tracker.fuse(dt, &inp), "TRACKING", None),
        };
        beat += 1;

        if nt_out.is_none() {
            nt_out = catalyst_nt::Publisher::connect(rio, "ghostd-pub").ok();
        }
        if let Some(p) = nt_out.as_mut() {
            // The reference is large and does not change: send it every 5 s.
            let reference = live.as_ref().map(|(_, r)| r.as_slice());
            let send_ref = reference.is_some() && ref_sent.elapsed() > Duration::from_secs(5);
            let ok = publish_cycle(p, &topics, &fused, state, beat, command, reference.filter(|_| send_ref))
                .and_then(|()| p.flush());
            p.pump();
            match ok {
                Ok(()) if send_ref => ref_sent = Instant::now(),
                Ok(()) => {}
                Err(e) => {
                    eprintln!("ghostd: NetworkTables: {e}; reconnecting");
                    nt_out = None;
                    ref_sent = Instant::now() - Duration::from_secs(60);
                }
            }
        }

        if let Some(rest) = period.checked_sub(now.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

/// One cycle's topics: Pose, State and Health always; Cmd when following;
/// Ref when it is due.
fn publish_cycle(
    p: &mut catalyst_nt::Publisher,
    topics: &GhostTopics,
    fused: &sensor_merge::FusedPose,
    state: &str,
    beat: u64,
    command: Option<traj_replan::Command>,
    reference: Option<&[Pose2]>,
) -> Result<(), String> {
    use recovery::landing::GhostSink;
    let pose = fused.pose;
    p.pose2d(&topics.pose(), pose.x, pose.y, pose.theta_deg.to_radians())?;
    p.string(&topics.state(), state)?;
    p.set(&format!("{}/Health", topics.base), catalyst_nt::Value::DoubleArray(health(beat, fused).to_vec()))?;
    if let Some(c) = command {
        p.set(&format!("{}/Cmd", topics.base), catalyst_nt::Value::DoubleArray(vec![c.vx, c.vy, c.omega]))?;
    }
    if let Some(r) = reference {
        let poses: Vec<(f64, f64, f64)> = r.iter().map(|q| (q.x, q.y, q.theta_deg.to_radians())).collect();
        p.pose2d_array(&topics.reference(), &poses)?;
    }
    Ok(())
}

/// The Arc's PMW3901, when `--flow` names its spidev.
struct Flow {
    #[cfg(target_os = "linux")]
    dev: flow_sensor::Pmw3901<flow_sensor::spi::SpiDev>,
    cal: FlowCalibration,
}

/// One raw read: counts since the last read, or `None` when the read failed
/// or the surface is too poor to trust.
fn read_raw(flow: &mut Flow) -> Option<(i16, i16)> {
    #[cfg(target_os = "linux")]
    {
        let r = flow.dev.read_reading().ok()?;
        (r.squal >= 20).then_some((r.delta_x, r.delta_y))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = flow;
        None
    }
}

impl Flow {
    /// Travel since the last read, metres in the robot's frame, with the
    /// false travel from turning taken out.
    fn read(&mut self, omega: f32, dt: f32) -> Option<(f32, f32)> {
        let (dx, dy) = read_raw(self)?;
        Some(self.cal.travel(dx, dy, omega, dt))
    }
}

/// The calibration from `--flow-cpm`, `--flow-rotate`, `--flow-mirror`,
/// `--flow-offset` and `--flow-sign` (see `ghostd calibrate`).
fn flow_calibration(o: &Opts) -> Result<FlowCalibration, String> {
    let counts_per_metre = o.num("flow-cpm", 4000.0)? as f32;
    if counts_per_metre.is_nan() || counts_per_metre <= 0.0 {
        return Err("--flow-cpm must be above 0".into());
    }
    let offset = match o.get("flow-offset") {
        None => (0.0, 0.0),
        Some(s) => match s.split_once(',').map(|(a, b)| (a.trim().parse::<f32>(), b.trim().parse::<f32>())) {
            Some((Ok(a), Ok(b))) if a.is_finite() && b.is_finite() => (a, b),
            _ => return Err(format!("--flow-offset {s:?}: want x,y in metres")),
        },
    };
    let mirror = match o.get("flow-mirror").unwrap_or("no") {
        "yes" | "1" | "true" => true,
        "no" | "0" | "false" => false,
        v => return Err(format!("--flow-mirror {v:?}: want yes or no")),
    };
    Ok(FlowCalibration {
        counts_per_metre,
        mount: FlowMount { rotate_deg: o.num("flow-rotate", 0.0)? as f32, mirror },
        offset,
        omega_sign: if o.num("flow-sign", 1.0)? < 0.0 { -1.0 } else { 1.0 },
    })
}

fn open_flow(path: &str, cal: FlowCalibration) -> Result<Flow, String> {
    #[cfg(target_os = "linux")]
    {
        let spi = flow_sensor::spi::SpiDev::open_2mhz(path).map_err(|e| format!("{path}: {e:?}"))?;
        let dev = flow_sensor::Pmw3901::new(spi).map_err(|e| format!("PMW3901 on {path}: {e:?}"))?;
        Ok(Flow { dev, cal })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, cal);
        Err("--flow needs Linux spidev".into())
    }
}

/// The Arc's own IMU, when `--imu <mount>` is given: a thread streams the
/// hardware FIFO and hands robot-frame samples over a channel. If the stream
/// will not open (another program holds the IMU's buffer, the driver is not
/// there yet), ghostd runs without it meanwhile and the thread tries again
/// every second for 20 s, then every 10 s, saying so once. If a running
/// stream fails, ghostd says so and carries on without it.
fn imu_from(o: &Opts) -> Result<Option<std::sync::mpsc::Receiver<imu_fusion::Sample>>, String> {
    let Some(mount) = o.get("imu") else { return Ok(None) };
    let mount = lsm6ds3::Mount::parse(mount).map_err(|e| format!("--imu {mount:?}: {e}"))?;
    let hz = o.num("imu-hz", 208.0)?;
    // A bad option is an error; an IMU that will not open is only a warning,
    // so a board whose IMU is missing or busy still serves its pose.
    match open_imu(mount, hz) {
        Ok(rx) => Ok(Some(rx)),
        Err(e) => {
            eprintln!("ghostd: {e}; carrying on without the Arc's IMU");
            Ok(None)
        }
    }
}

#[cfg(target_os = "linux")]
fn open_imu(mount: lsm6ds3::Mount, hz: f64) -> Result<std::sync::mpsc::Receiver<imu_fusion::Sample>, String> {
    use std::path::Path;

    /// Find the IMU, set its rate, and start the stream.
    fn start(mount: lsm6ds3::Mount, hz: f64) -> Result<lsm6ds3::Stream, String> {
        let mut imu = lsm6ds3::Lsm6ds3::find(Path::new("/sys")).map_err(|e| format!("--imu: {e}"))?;
        imu.mount = mount;
        // Each device separately; a rate that will not set (the buffer busy,
        // say) leaves that device at its old rate and is only reported.
        let rate = imu.set_odr(hz);
        let range = imu.set_ranges();
        if !range.ok() {
            eprintln!("ghostd: Arc IMU range: {} (not fatal)", range.describe_ranges());
        }
        let stream = lsm6ds3::Stream::open(&imu, Path::new("/dev")).map_err(|e| format!("--imu: {e}"))?;
        if rate.ok() {
            eprintln!("ghostd: Arc IMU streaming, {}", rate.describe());
        } else {
            eprintln!("ghostd: Arc IMU streaming, --imu-hz {hz}: {}", rate.describe());
        }
        Ok(stream)
    }

    let (tx, rx) = std::sync::mpsc::sync_channel(1024);
    std::thread::spawn(move || {
        let mut first_failure: Option<Instant> = None;
        let mut stream = loop {
            match start(mount, hz) {
                Ok(s) => break s,
                Err(e) => {
                    let since = *first_failure.get_or_insert_with(|| {
                        eprintln!(
                            "ghostd: {e}; running without the Arc's IMU until it opens \
                             (trying every 1 s for 20 s, then every 10 s)"
                        );
                        Instant::now()
                    });
                    std::thread::sleep(catalyst_ghostd::imu_retry_delay(since.elapsed()));
                }
            }
        };
        loop {
            match stream.read(Duration::from_millis(100)) {
                Ok(batch) => {
                    for t in batch {
                        // A full channel (ghostd stalled) drops samples; a closed one ends the thread.
                        if let Err(std::sync::mpsc::TrySendError::Disconnected(_)) = tx.try_send(t.sample) {
                            return;
                        }
                    }
                }
                Err(e) => {
                    eprintln!("ghostd: Arc IMU stopped: {e}; carrying on without it");
                    return;
                }
            }
        }
    });
    Ok(rx)
}

#[cfg(not(target_os = "linux"))]
fn open_imu(_: lsm6ds3::Mount, _: f64) -> Result<std::sync::mpsc::Receiver<imu_fusion::Sample>, String> {
    Err("--imu needs Linux IIO".into())
}

fn flow_sensor_from(o: &Opts) -> Result<Option<Flow>, String> {
    let Some(path) = o.get("flow") else { return Ok(None) };
    open_flow(path, flow_calibration(o)?).map(Some)
}

/// `ghostd calibrate`: three moves on the robot, guided at the terminal.
fn calibrate(args: &[String]) -> Result<(), String> {
    use std::io::BufRead;
    let o = opts(args, &[])?;
    let path = o.need("flow")?;
    let rio = o.need("rio")?;
    let yaw_topic = o.get("yaw-topic").unwrap_or("/Catalyst/IMU/Yaw").to_string();
    let push_m = o.num("push-metres", 1.5)?;
    let strafe_m = o.num("strafe-metres", 1.0)?;
    let mut flow = open_flow(path, FlowCalibration {
        counts_per_metre: 1.0,
        mount: FlowMount::default(),
        offset: (0.0, 0.0),
        omega_sign: 1.0,
    })?;
    let nt = nt4::Client::connect_with(rio, "ghostd-calibrate", &[&yaw_topic], &[]);

    // Enter on stdin ends each move; a thread turns lines into a channel.
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for _ in std::io::stdin().lock().lines() {
            if tx.send(()).is_err() {
                break;
            }
        }
    });
    let wait_enter = || rx.recv().map_err(|_| "stdin closed".to_string());

    // Collect raw frames (and the gyro's rate) until Enter.
    let record = |flow: &mut Flow| -> Vec<(i16, i16, f32, f32)> {
        let mut frames = Vec::new();
        let mut last = Instant::now();
        let mut last_yaw: Option<f64> = None;
        while rx.try_recv().is_err() {
            std::thread::sleep(Duration::from_millis(10));
            let now = Instant::now();
            let dt = now.duration_since(last).as_secs_f32();
            last = now;
            let yaw = nt.f64(&yaw_topic);
            let omega = match (yaw, last_yaw) {
                (Some(y), Some(p)) if dt > 0.0 => (ghost_replay::wrap_deg(y - p).to_radians() / f64::from(dt)) as f32,
                _ => 0.0,
            };
            if yaw.is_some() {
                last_yaw = yaw;
            }
            if let Some((dx, dy)) = read_raw(flow) {
                frames.push((dx, dy, omega, dt));
            }
        }
        frames
    };
    let sum = |f: &[(i16, i16, f32, f32)]| {
        f.iter().fold((0.0f64, 0.0f64), |(x, y), &(dx, dy, _, _)| (x + f64::from(dx), y + f64::from(dy)))
    };

    println!("ghostd calibrate: flow sensor {path}, gyro {yaw_topic} from {rio}.");
    println!("Put the robot on carpet, disabled, so it can be pushed by hand.\n");
    println!("1/3  Press Enter, push the robot straight FORWARD {push_m} m (measure it), then press Enter.");
    wait_enter()?;
    let push = sum(&record(&mut flow));
    println!("     read {:.0}, {:.0} counts", push.0, push.1);
    println!("2/3  Press Enter, push it sideways to its LEFT {strafe_m} m without turning, then press Enter.");
    wait_enter()?;
    let strafe = sum(&record(&mut flow));
    println!("     read {:.0}, {:.0} counts", strafe.0, strafe.1);
    let (cpm, mount) = fit_mount(push, push_m, strafe)?;
    if ((strafe.0.hypot(strafe.1) / strafe_m) / f64::from(cpm) - 1.0).abs() > 0.15 {
        println!("     note: the strafe gives {:.0} counts/m, the push {cpm:.0}: re-measure if they should match",
            strafe.0.hypot(strafe.1) / strafe_m);
    }
    println!("3/3  Press Enter, turn the robot on the spot at least one full turn, then press Enter.");
    println!("     (The robot program must be running so {yaw_topic} updates.)");
    wait_enter()?;
    let spin: Vec<SpinFrame> = record(&mut flow)
        .into_iter()
        .map(|(dx, dy, omega, dt)| SpinFrame { robot_counts: mount.to_robot(f32::from(dx), f32::from(dy)), omega, dt })
        .collect();
    let fit = fit_spin(&spin, cpm)?;
    println!("     turned {:.0} degrees; {:.1} mm per frame left after compensation\n",
        fit.turned_rad.to_degrees(), fit.residual_m * 1000.0);

    println!("Put these in /data/catalyst/ghostd.conf, then `rc-service catalyst-ghostd restart`:\n");
    println!("FLOW_CPM={cpm:.0}");
    println!("FLOW_ROTATE={:.1}", mount.rotate_deg);
    println!("FLOW_MIRROR={}", if mount.mirror { "yes" } else { "no" });
    println!("FLOW_OFFSET={:.3},{:.3}", fit.offset.0, fit.offset.1);
    println!("FLOW_SIGN=+1");
    Ok(())
}
