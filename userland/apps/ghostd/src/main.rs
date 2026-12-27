//! `ghostd`: Catalyst Ghost on the Arc. See the crate docs and README.
//!
//! ```text
//! ghostd rebuild <deploy-dir> <name> [--obstacles "x,y,r;..."] [--speed-scale k] [--dry-run]
//! ghostd run --rio <address> [--deploy <dir> --name <name>] [--base Ghost/Rebuilt] [--flow /dev/spidevX.Y]
//! ```

use std::time::{Duration, Instant};

use catalyst_ghostd::{health, parse_obstacles, rebuild_ghost, Inputs, LiveGhost, Pose2, RebuildOptions, Tracker};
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
        --flow-cpm <n>        flow counts per metre (calibrate; default 4000)
        --flow-offset <x,y>   sensor offset from the robot centre, metres
        --flow-sign <+1|-1>   gyro-compensation sign (calibrate; default +1)
        --hz <n>              loop rate (default 50)
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("rebuild") => rebuild(&args[1..]),
        Some("run") => run(&args[1..]),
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
    comp: flow_sensor::RotationCompensator,
    cpm: f32,
}

impl Flow {
    /// Travel since the last read, metres in the robot's frame; `None` when
    /// the read failed or the surface is too poor to trust.
    fn read(&mut self, omega: f32, dt: f32) -> Option<(f32, f32)> {
        #[cfg(target_os = "linux")]
        {
            let r = self.dev.read_reading().ok()?;
            if r.squal < 20 {
                return None;
            }
            let (cx, cy) = self.comp.compensate(r.delta_x, r.delta_y, omega, dt);
            Some((cx / self.cpm, cy / self.cpm))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (&self.comp, self.cpm, omega, dt);
            None
        }
    }
}

fn flow_sensor_from(o: &Opts) -> Result<Option<Flow>, String> {
    let Some(path) = o.get("flow") else { return Ok(None) };
    let cpm = o.num("flow-cpm", 4000.0)? as f32;
    let sign = o.num("flow-sign", 1.0)?.signum() as f32;
    let (ox, oy) = match o.get("flow-offset") {
        None => (0.0, 0.0),
        Some(s) => match s.split_once(',').map(|(a, b)| (a.trim().parse::<f32>(), b.trim().parse::<f32>())) {
            Some((Ok(a), Ok(b))) => (a, b),
            _ => return Err(format!("--flow-offset {s:?}: want x,y in metres")),
        },
    };
    let mut cfg = flow_sensor::RotationConfig::new(ox, oy, cpm);
    cfg.omega_sign = sign;
    let comp = flow_sensor::RotationCompensator::new(cfg);
    #[cfg(target_os = "linux")]
    {
        let spi = flow_sensor::spi::SpiDev::open_2mhz(path).map_err(|e| format!("{path}: {e:?}"))?;
        let dev = flow_sensor::Pmw3901::new(spi).map_err(|e| format!("PMW3901 on {path}: {e:?}"))?;
        Ok(Some(Flow { dev, comp, cpm }))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (path, comp, cpm);
        Err("--flow needs Linux spidev".into())
    }
}
