//! catalyst-demo: the Arc showing itself off.
//!
//! Runs the benchmark suite (NEON FMA/DSP, AES hardware-vs-software, memory
//! bandwidth, fusion latency, 3-core speedup) and live sensor fusion, and
//! publishes everything to NetworkTables under `/Catalyst/Demo/...` so you can
//! watch it live on the board's own page (catalyst-nt-web, port 5806), in
//! AdvantageScope, Shuffleboard, or FrcCatalyst.
//!
//! There is no GPU and no display on this board — the "rendering" is the
//! NetworkTables stream itself plus the page/AdvantageScope it feeds.
//! The heavy number-crunching is NEON SIMD on the three A7s.
//!
//! Usage:
//!   catalyst-demo [server[:port]] [--bench-after S] [--bench-every S] [--ghost-pidfile PATH]
//!
//! The server defaults to 127.0.0.1:5810 (the board's own catalyst-nt-web).
//! The benchmark suite loads a core for a few seconds, so on a robot it runs
//! once `--bench-after` seconds (30) after start and then every
//! `--bench-every` seconds (600; 0 runs it once), in a thread of its own so
//! the IMU stream keeps going. The 3-core speedup benchmark is skipped while
//! ghostd runs (its pidfile names a live process): it would load ghostd's
//! real-time core. A lost server is retried every 5 s.
//!
//! Topics published:
//!   /Catalyst/Demo/Bench/<name>        one double per benchmark result (units:
//!                                      the benchmark crate's; fusion_latency in ms)
//!   /Catalyst/Demo/Pose                struct:Pose2d (fused pose; m, rad)
//!   /Catalyst/Demo/Velocity            double[3] vx, vy (field, m/s), omega (rad/s)
//!   /Catalyst/Demo/Health              double[6] pos_sigma (m), heading_sigma (°),
//!                                      ok, still, mode (0 IMU only, 1 flow,
//!                                      2 corrected by tags), unaided
//!   /Catalyst/Demo/Corrections/Flow    string: what the flow sensor is doing
//!   /Catalyst/Demo/Corrections/Tags    string: what the AprilTag source is doing
//!   /Catalyst/Demo/Flow                double[3] vx, vy (robot frame, m/s), squal
//!   /Catalyst/Demo/IMU/<axis>          accel (m/s²) / gyro (rad/s), 100 Hz: the
//!                                      mean of the samples since the last one
//!                                      (gravity and the gyro's bias included)
//!   /Catalyst/Demo/IMU/Rate            double: IMU samples fused per second
//!   /Catalyst/Demo/IMU/Source          string: fifo, one-shot or none
//!   /Catalyst/Demo/Summary             string (one-line board summary)
//!
//! The IMU (an LSM6DS3TR-C) is set to 416 Hz and read from its hardware FIFO
//! when this program can have the IIO buffer, one-shot through sysfs when
//! another program (ghostd with `--imu`) has it; see `imu.rs`. Every sample
//! is fused; the pose, velocity and health go out at 10 Hz. While it streams,
//! the mean of its samples is also written to `/run/catalyst/imu-latest` at
//! 10 Hz (`lsm6ds3::latest`), because nobody else can read the IMU then.
//!
//! The pose: `sensor-merge` takes gravity out of the accelerometer, pins the
//! velocity to zero while the board stands still (learning the gyro's bias
//! then), and damps a velocity nothing has confirmed for 2.5 s. With the IMU
//! alone that is dead reckoning: it drifts once the board moves, cannot come
//! back to where it started, and `ok` (Health[2]) stays 0. The flow sensor
//! (`--flow`) measures the velocity, so the drift slows to the flow's own
//! error, but it is still relative and `ok` stays 0. Only AprilTags
//! (`--tags`) place the robot on the field and make it `ok`. See `aiding.rs`.

mod aiding;
mod imu;

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, sync_channel, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use benchmark::BenchResult;
use catalyst_nt::{Publisher, Value};
use sensor_merge::{MergeParams, Obs, PoseFuser};

/// How often the main loop runs, and so how often the IMU is published.
const IMU_EVERY: Duration = Duration::from_millis(10);
/// How often to share the streamed IMU at /run/catalyst/imu-latest.
const SHARE_EVERY: Duration = Duration::from_millis(100);
/// How often to publish the fused pose, velocity and health.
const POSE_EVERY: Duration = Duration::from_millis(100);
/// How often to try the server again after it went away.
const RECONNECT_EVERY: Duration = Duration::from_secs(5);

const USAGE: &str = "\
usage: catalyst-demo [server[:port]] [--bench-after S] [--bench-every S] [--ghost-pidfile PATH]
                     [--flow DEV [--flow-cpm N] [--flow-axes x,y] [--flow-offset X,Y] [--flow-sign 1|-1]]
                     [--tags HOST[:PORT] [--tag-topic T]]
  server           NT4 server (127.0.0.1:5810, the board's catalyst-nt-web)
  --bench-after S  first benchmark run S seconds after start (30)
  --bench-every S  then again every S seconds; 0 runs it once (600)
  --ghost-pidfile  while this names a live process, skip the 3-core
                   benchmark and leave the flow sensor alone (/run/catalyst-ghostd.pid)
  --flow DEV       read the floor flow sensor (PMW3901) on DEV (/dev/spidev1.1);
                   off by default. Its settings need calibrating on the robot:
  --flow-cpm N     counts per metre of travel (4000)
  --flow-axes A    robot x,y as signed sensor axes (x,y)
  --flow-offset    the sensor's offset from the turning centre, metres (0,0)
  --flow-sign S    the gyro's sign for rotation compensation (1)
  --tags HOST      the robot's NT server, for a Limelight's AprilTag pose; off by default
  --tag-topic T    the botpose topic (/limelight/botpose_wpiblue)
";

#[derive(Debug, Clone, PartialEq)]
struct Args {
    host: String,
    port: u16,
    bench_after: Duration,
    /// `None`: run the suite once.
    bench_every: Option<Duration>,
    ghost_pidfile: PathBuf,
    /// The flow sensor, when it is to be read (`--flow`).
    flow: Option<aiding::FlowConfig>,
    /// The robot's NT server to read AprilTag poses from (`--tags`).
    tags: Option<(String, u16)>,
    tag_topic: String,
    help: bool,
}

/// `host`, `host:port` or `[v6]:port`.
fn parse_server(s: &str) -> Result<(String, u16), String> {
    let bad = || format!("{s:?} is not a server address (host or host:port)");
    if let Some(rest) = s.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or_else(bad)?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().map_err(|_| bad())?,
            None if tail.is_empty() => catalyst_nt::PORT,
            None => return Err(bad()),
        };
        return Ok((host.to_string(), port));
    }
    match s.split_once(':') {
        Some((h, p)) if !h.is_empty() && !p.contains(':') => Ok((h.to_string(), p.parse().map_err(|_| bad())?)),
        Some(_) => Err(bad()),
        None if !s.is_empty() => Ok((s.to_string(), catalyst_nt::PORT)),
        None => Err(bad()),
    }
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut a = Args {
        host: "127.0.0.1".into(),
        port: catalyst_nt::PORT,
        bench_after: Duration::from_secs(30),
        bench_every: Some(Duration::from_secs(600)),
        ghost_pidfile: PathBuf::from("/run/catalyst-ghostd.pid"),
        flow: None,
        tags: None,
        tag_topic: aiding::DEFAULT_TAG_TOPIC.to_string(),
        help: false,
    };
    // Flow settings may come before --flow names the device.
    let mut flow = aiding::FlowConfig::new("");
    let num = |flag: &str, v: Option<&String>| -> Result<f32, String> {
        let v = v.ok_or_else(|| format!("{flag} needs a number"))?;
        v.parse::<f32>().ok().filter(|x| x.is_finite()).ok_or_else(|| format!("{flag} {v:?}: not a number"))
    };
    let mut it = args.iter();
    let secs = |flag: &str, v: Option<&String>| -> Result<u64, String> {
        let v = v.ok_or_else(|| format!("{flag} needs a number of seconds"))?;
        v.parse().map_err(|_| format!("{flag} {v:?}: not a number of seconds"))
    };
    let mut server_seen = false;
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => a.help = true,
            "--bench-after" => a.bench_after = Duration::from_secs(secs(arg, it.next())?),
            "--bench-every" => {
                a.bench_every = match secs(arg, it.next())? {
                    0 => None,
                    s => Some(Duration::from_secs(s)),
                }
            }
            "--ghost-pidfile" => a.ghost_pidfile = it.next().ok_or("--ghost-pidfile needs a path")?.into(),
            "--flow" => {
                let p = it.next().ok_or("--flow needs a spidev path (/dev/spidev1.1)")?;
                if p != "off" {
                    flow.path = p.clone();
                }
            }
            "--flow-cpm" => {
                flow.cpm = num(arg, it.next())?;
                if flow.cpm <= 0.0 {
                    return Err("--flow-cpm must be positive".into());
                }
            }
            "--flow-axes" => flow.axes = aiding::parse_axes(it.next().ok_or("--flow-axes needs `x,y`-style axes")?)?,
            "--flow-offset" => {
                let v = it.next().ok_or("--flow-offset needs x,y in metres")?;
                let (x, y) = v.split_once(',').ok_or_else(|| format!("--flow-offset {v:?}: want x,y"))?;
                flow.offset = (num(arg, Some(&x.to_string()))?, num(arg, Some(&y.to_string()))?);
            }
            "--flow-sign" => flow.omega_sign = if num(arg, it.next())? < 0.0 { -1.0 } else { 1.0 },
            "--tags" => {
                let v = it.next().ok_or("--tags needs the robot's NT server (host or host:port)")?;
                if v != "off" {
                    a.tags = Some(parse_server(v)?);
                }
            }
            "--tag-topic" => a.tag_topic = it.next().ok_or("--tag-topic needs a topic")?.clone(),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if !server_seen => {
                (a.host, a.port) = parse_server(s)?;
                server_seen = true;
            }
            s => return Err(format!("unexpected argument {s:?}")),
        }
    }
    if !flow.path.is_empty() {
        a.flow = Some(flow);
    }
    Ok(a)
}

/// Whether the service whose pidfile this is runs: the file names a process
/// that exists under `proc_root` (`/proc`).
fn service_running(pidfile: &Path, proc_root: &Path) -> bool {
    imu::live_pid(pidfile, proc_root).is_some()
}

/// When the benchmark suite runs next.
struct BenchSchedule {
    next: Option<Instant>,
    every: Option<Duration>,
}

impl BenchSchedule {
    fn new(start: Instant, after: Duration, every: Option<Duration>) -> BenchSchedule {
        BenchSchedule { next: Some(start + after), every }
    }

    /// True once per run, when it is due; the next run is then `every` later.
    fn due(&mut self, now: Instant) -> bool {
        match self.next {
            Some(n) if now >= n => {
                self.next = self.every.map(|e| now + e);
                true
            }
            _ => false,
        }
    }
}

/// Health[4]: 2 corrected by AprilTags (`ok`), 1 flow measures the velocity
/// (relative: the position still drifts, slowly), 0 the IMU alone.
fn correction_mode(ok: bool, flow_fresh: bool) -> u8 {
    if ok {
        2
    } else if flow_fresh {
        1
    } else {
        0
    }
}

/// The suite in the contract's order, without the 3-core speedup when asked.
fn bench_suite(skip_multicore: bool) -> Vec<BenchResult> {
    let mut out = Vec::new();
    for which in ["fma", "dsp", "aes", "mem", "fusion"] {
        out.extend(benchmark::run(which));
    }
    if !skip_multicore {
        out.extend(benchmark::run("multicore"));
    }
    out
}

fn publish_bench(p: &mut Publisher, results: &[BenchResult], summary: &str) {
    for r in results {
        let _ = p.set(&format!("Demo/Bench/{}", r.name), Value::Double(r.value));
    }
    let _ = p.set("Demo/Summary", Value::String(summary.to_string()));
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&argv) {
        Ok(a) if a.help => {
            print!("{USAGE}");
            return;
        }
        Ok(a) => a,
        Err(e) => {
            eprintln!("catalyst-demo: {e}\n{USAGE}");
            std::process::exit(2);
        }
    };
    let server = format!("{}:{}", args.host, args.port);
    println!("catalyst-demo: publishing to {server} under /Catalyst/Demo");

    let mut schedule = BenchSchedule::new(Instant::now(), args.bench_after, args.bench_every);
    let mut running: Option<Receiver<(Vec<BenchResult>, bool)>> = None;
    // The last results, sent again to a server we reconnect to.
    let mut last_bench: Option<(Vec<BenchResult>, String)> = None;

    let mut fuser = PoseFuser::new(MergeParams::default());
    let mut fused_any = false;
    let mut last_pose = Instant::now();
    let mut mean = imu::Mean::default();
    // While this program holds the IMU's buffer nobody else can read the IMU,
    // so it shares the mean of its streamed samples at 10 Hz (telemetryd reads it).
    let mut shared = imu::Mean::default();
    let mut share = imu::Share::new(
        Path::new("/").join(lsm6ds3::latest::LATEST_PATH),
        PathBuf::from("/proc"),
    );
    let mut last_share = Instant::now();
    // The IMU thread: finds the IMU, sets 416 Hz, streams or reads one-shot,
    // and says on stderr what it is doing. Room for ~5 s of samples; a stalled
    // main loop drops the newest rather than block the reader.
    let (imu_tx, imu_rx) = sync_channel(2048);
    let paths = imu::Paths {
        sys: PathBuf::from(lsm6ds3::SYS_ROOT),
        dev: PathBuf::from(lsm6ds3::DEV_ROOT),
        proc_root: PathBuf::from("/proc"),
        ghost_pidfile: args.ghost_pidfile.clone(),
    };
    if let Err(e) = thread::Builder::new().name("demo-imu".into()).spawn(move || imu::run(paths, imu_tx)) {
        eprintln!("catalyst-demo: cannot start the IMU reader ({e}): publishing benchmarks only");
    }
    // The flow sensor, when configured: its own thread; frames are summed
    // per tick and fused once, after the tick's IMU samples.
    let (flow_tx, flow_rx) = sync_channel(512);
    let mut flow_status = match &args.flow {
        Some(_) => "starting".to_string(),
        None => "off (FLOW= in /data/catalyst/demo.conf)".to_string(),
    };
    if let Some(cfg) = args.flow.clone() {
        let pidfile = args.ghost_pidfile.clone();
        let spawned = thread::Builder::new()
            .name("demo-flow".into())
            .spawn(move || aiding::run_flow(cfg, flow_tx, move || service_running(&pidfile, Path::new("/proc"))));
        if let Err(e) = spawned {
            flow_status = format!("cannot start ({e})");
        }
    }
    let mut flow_seen: Option<Instant> = None;
    let mut flow_vel = [0.0f64; 3];
    // AprilTag poses from a Limelight on the robot's NetworkTables.
    let tags = args.tags.as_ref().map(|(h, p)| {
        let addr = if h.contains(':') { format!("[{h}]:{p}") } else { format!("{h}:{p}") };
        println!("catalyst-demo: AprilTags from {} on {addr}", args.tag_topic);
        nt4::Client::connect_with(&addr, "catalyst-demo-tags", &[&args.tag_topic], &[&args.tag_topic])
    });
    let mut last_botpose: Option<Vec<f64>> = None;
    // The IMU's sample rate as it arrives, and how it is read.
    let mut imu_count = 0u32;
    let mut imu_rate = 0.0f64;
    let mut imu_streamed = false;
    let mut last_rate = Instant::now();
    let mut last_loop = Instant::now();
    let mut next_tick = Instant::now();

    let mut nt: Option<Publisher> = None;
    let mut last_try: Option<Instant> = None;
    let mut said_down = false;

    loop {
        let now = Instant::now();

        // --- the server: connect, and reconnect every 5 s once it is gone ---
        let try_now = match last_try {
            None => true,
            Some(t) => now.duration_since(t) >= RECONNECT_EVERY,
        };
        if nt.is_none() && try_now {
            last_try = Some(now);
            match Publisher::connect_to(&args.host, args.port, "catalyst-demo") {
                Ok(mut p) => {
                    println!("catalyst-demo: connected to {server}");
                    said_down = false;
                    if let Some((r, s)) = &last_bench {
                        publish_bench(&mut p, r, s);
                    }
                    nt = Some(p);
                }
                Err(e) if !said_down => {
                    eprintln!("catalyst-demo: cannot reach the NT server at {server} ({e}); retrying every 5 s");
                    said_down = true;
                }
                Err(_) => {}
            }
        }

        // --- benchmark: in its own thread, on the schedule ---
        if running.is_none() && schedule.due(now) {
            let skip = service_running(&args.ghost_pidfile, Path::new("/proc"));
            println!(
                "catalyst-demo: running the benchmark suite{}",
                if skip { " (ghostd runs: no 3-core test)" } else { "" }
            );
            let (tx, rx) = channel();
            let spawned = thread::Builder::new().name("demo-bench".into()).spawn(move || {
                let _ = tx.send((bench_suite(skip), skip));
            });
            match spawned {
                Ok(_) => running = Some(rx),
                Err(e) => eprintln!("catalyst-demo: cannot start the benchmark: {e}"),
            }
        }
        if let Some(rx) = &running {
            match rx.try_recv() {
                Ok((results, skipped)) => {
                    for r in &results {
                        println!("  {:18} {:12.3} {}", r.name, r.value, r.unit);
                    }
                    let summary = summarize(&results, skipped);
                    println!("  {summary}");
                    if let Some(p) = nt.as_mut() {
                        publish_bench(p, &results, &summary);
                    }
                    last_bench = Some((results, summary));
                    running = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => running = None,
            }
        }

        // --- IMU: fuse every sample; publish the mean at 100 Hz ---
        let tick_s = now.duration_since(last_loop).as_secs_f64();
        last_loop = now;
        let mut imu_this_tick = 0u32;
        for t in imu_rx.try_iter() {
            fuser.update(t.dt, Obs::Imu(t.sample));
            fused_any = true;
            imu_this_tick += 1;
            imu_streamed = t.streamed;
            mean.add(&t.sample);
            if t.streamed {
                shared.add(&t.sample);
            }
        }
        imu_count += imu_this_tick;
        if now.duration_since(last_rate) >= Duration::from_secs(1) {
            imu_rate = f64::from(imu_count) / now.duration_since(last_rate).as_secs_f64();
            imu_count = 0;
            last_rate = now;
        }
        // Without IMU samples the filter's clock did not move: move it here.
        let clock = if imu_this_tick == 0 { tick_s } else { 0.0 };

        // --- flow: this tick's frames, summed, as one observation ---
        let (mut sum, mut sum_dt, mut squal, mut frames) = ((0.0f32, 0.0f32), 0.0f64, 0u8, 0u32);
        let (_, _, omega) = fuser.velocity();
        for e in flow_rx.try_iter() {
            match e {
                aiding::FlowEvent::Status(st) => flow_status = st,
                aiding::FlowEvent::Frame(fr) => {
                    squal = fr.squal;
                    if let Some((dx, dy)) = args.flow.as_ref().and_then(|c| aiding::flow_to_robot(c, &fr, omega)) {
                        sum = (sum.0 + dx, sum.1 + dy);
                        sum_dt += fr.dt;
                        frames += 1;
                    }
                }
            }
        }
        if frames > 0 {
            // The first observation after a gap only restarts the flow clock.
            if flow_seen.is_none_or(|t| now.duration_since(t) > Duration::from_millis(250)) {
                fuser.update(clock, Obs::Flow { dx: 0.0, dy: 0.0 });
            } else {
                fuser.update(clock, Obs::Flow { dx: sum.0, dy: sum.1 });
            }
            fused_any = true;
            flow_seen = Some(now);
            flow_vel = [f64::from(sum.0) / sum_dt.max(1e-3), f64::from(sum.1) / sum_dt.max(1e-3), f64::from(squal)];
        } else if clock > 0.0 && fused_any {
            // No IMU and no flow this tick: only let time pass (a yaw that
            // is not a number is ignored after the prediction), so the
            // velocity keeps propagating and the unaided policy applies.
            fuser.update(clock, Obs::Yaw { theta_deg: f32::NAN });
        }

        // --- AprilTags: each new botpose with a tag in it ---
        if let Some(c) = &tags {
            if let Some(v) = c.get(&args.tag_topic).and_then(|v| v.as_f64s().map(<[f64]>::to_vec)) {
                if last_botpose.as_ref() != Some(&v) {
                    if let Some(pose) = aiding::botpose(&v) {
                        fuser.update(0.0, Obs::AprilTag { pose, tag_id: 0 });
                        fused_any = true;
                    }
                    last_botpose = Some(v);
                }
            }
        }
        if now.duration_since(last_share) >= SHARE_EVERY {
            last_share = now;
            if let Some((v, _)) = shared.take() {
                share.write(v);
            }
        }
        if let (Some((v, _)), Some(p)) = (mean.take(), nt.as_mut()) {
            let names = ["AccelX", "AccelY", "AccelZ", "GyroX", "GyroY", "GyroZ"];
            for (k, v) in names.iter().zip(v) {
                let _ = p.set(&format!("Demo/IMU/{k}"), Value::Double(v));
            }
        }

        // --- the fused pose, velocity and health (every POSE_EVERY) ---
        if fused_any && now.duration_since(last_pose) >= POSE_EVERY {
            last_pose = now;
            let fused = fuser.estimate();
            if let Some(p) = nt.as_mut() {
                let _ = p.set_pose2d("Demo/Pose", fused.pose.x, fused.pose.y, fused.pose.theta_deg.to_radians());
                let (vx, vy, w) = fuser.velocity();
                let _ = p.set("Demo/Velocity", Value::DoubleArray(vec![vx, vy, w]));
                let _ = p.set(
                    "Demo/Health",
                    Value::DoubleArray(vec![
                        fused.pos_sigma(),
                        fused.heading_sigma_deg(),
                        if fused.ok { 1.0 } else { 0.0 },
                        if fuser.diagnostics().zupt { 1.0 } else { 0.0 },
                        f64::from(correction_mode(fused.ok, flow_seen.is_some_and(|t| now.duration_since(t) < Duration::from_millis(500)))),
                        if fuser.diagnostics().unaided { 1.0 } else { 0.0 },
                    ]),
                );
                let d = fuser.diagnostics();
                let tag_text = match &tags {
                    None => "off (TAGS= in /data/catalyst/demo.conf)".to_string(),
                    Some(c) if !c.connected() => format!("{} {}", c.address(), c.status()),
                    Some(_) if d.tags_accepted == 0 => format!("connected · no tag seen on {}", args.tag_topic),
                    Some(_) => format!(
                        "{} accepted, {} rejected · last {:.1} s ago",
                        d.tags_accepted, d.tags_rejected, d.since_tag_s
                    ),
                };
                let _ = p.set("Demo/Corrections/Flow", Value::String(flow_status.clone()));
                let _ = p.set("Demo/Corrections/Tags", Value::String(tag_text));
                if flow_seen.is_some() {
                    let _ = p.set("Demo/Flow", Value::DoubleArray(flow_vel.to_vec()));
                }
                let _ = p.set("Demo/IMU/Rate", Value::Double(imu_rate));
                let _ = p.set(
                    "Demo/IMU/Source",
                    Value::String(if imu_rate < 1.0 { "none".into() } else if imu_streamed { "fifo".into() } else { "one-shot".into() }),
                );
            }
        }

        // Send what was staged; a server that went away is retried later.
        if let Some(p) = nt.as_mut() {
            if let Err(e) = p.flush() {
                eprintln!("catalyst-demo: lost the NT server ({e}); retrying every 5 s");
                nt = None;
                said_down = true;
                last_try = Some(Instant::now());
            }
        }
        // A fixed 10 ms tick; when it falls behind (a slow flush), start again from now.
        next_tick += IMU_EVERY;
        match next_tick.checked_duration_since(Instant::now()) {
            Some(rest) => thread::sleep(rest),
            None => next_tick = Instant::now(),
        }
    }
}

/// A one-line board summary from benchmark results, for `/Catalyst/Demo/Summary`.
fn summarize(results: &[BenchResult], multicore_skipped: bool) -> String {
    let get = |name: &str| -> f64 { results.iter().find(|r| r.name == name).map(|r| r.value).unwrap_or(0.0) };
    let gflops = get("neon_fma_gflops").max(get("fma_gflops_scalar"));
    let dsp = get("dsp_biquad");
    let aes_hw = get("aes_hw").max(get("aes_kernel_sw"));
    let aes_sw = get("aes_sw");
    let mem = get("mem_bw");
    let fusion = get("fusion_latency");
    let multicore = if multicore_skipped {
        "multicore skipped (ghostd running)".to_string()
    } else {
        format!("{:.2}x multicore", get("multicore_speedup"))
    };
    format!(
        "RK3506: {:.2} GFLOPS NEON, DSP {:.2} ms, AES hw {:.0}/sw {:.0} MB/s, mem {:.2} GB/s, fusion {:.2} ms, {}",
        gflops, dsp, aes_hw, aes_sw, mem, fusion, multicore
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(a: &[&str]) -> Result<Args, String> {
        parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn defaults_are_the_boards_own_server_and_a_gentle_schedule() {
        let a = args(&[]).unwrap();
        assert_eq!((a.host.as_str(), a.port), ("127.0.0.1", 5810));
        assert_eq!(a.bench_after, Duration::from_secs(30));
        assert_eq!(a.bench_every, Some(Duration::from_secs(600)));
        assert_eq!(a.ghost_pidfile, PathBuf::from("/run/catalyst-ghostd.pid"));
    }

    #[test]
    fn servers_and_flags() {
        let a = args(&["10.58.5.2", "--bench-every", "0", "--bench-after", "5"]).unwrap();
        assert_eq!(
            (a.host.as_str(), a.port, a.bench_every, a.bench_after),
            ("10.58.5.2", 5810, None, Duration::from_secs(5))
        );
        // The old default spelling, host:port, still works.
        assert_eq!(args(&["127.0.0.1:5810"]).unwrap().port, 5810);
        assert_eq!(args(&["robot.local:1735"]).unwrap().host, "robot.local");
        assert_eq!(parse_server("[::1]:5811").unwrap(), ("::1".to_string(), 5811));
        assert_eq!(parse_server("[::1]").unwrap(), ("::1".to_string(), 5810));
        assert!(parse_server("::1").is_err());
        assert!(parse_server("host:notaport").is_err());
        assert!(args(&["--bench-every"]).is_err());
        assert!(args(&["--bench-every", "ten"]).is_err());
        assert!(args(&["--frobnicate"]).is_err());
        assert!(args(&["a", "b"]).is_err());
        assert!(args(&["--help"]).unwrap().help);
    }

    #[test]
    fn flow_and_tags_are_off_unless_asked_for() {
        let a = args(&[]).unwrap();
        assert!(a.flow.is_none() && a.tags.is_none());
        assert_eq!(a.tag_topic, "/limelight/botpose_wpiblue");
        let a = args(&[
            "--flow-cpm", "5200", "--flow", "/dev/spidev1.1", "--flow-axes", "-y,x", "--flow-offset", "0.1,-0.05",
            "--flow-sign", "-1", "--tags", "10.58.5.2", "--tag-topic", "/limelight-front/botpose_wpiblue",
        ])
        .unwrap();
        let f = a.flow.unwrap();
        assert_eq!(
            (f.path.as_str(), f.cpm, f.axes, f.offset, f.omega_sign),
            ("/dev/spidev1.1", 5200.0, [(1, -1.0), (0, 1.0)], (0.1, -0.05), -1.0)
        );
        assert_eq!(a.tags, Some(("10.58.5.2".to_string(), 5810)));
        assert_eq!(a.tag_topic, "/limelight-front/botpose_wpiblue");
        // "off" is the init script's way of saying not configured.
        let a = args(&["--flow", "off", "--tags", "off"]).unwrap();
        assert!(a.flow.is_none() && a.tags.is_none());
        assert!(args(&["--flow-cpm", "0", "--flow", "/dev/x"]).is_err());
        assert!(args(&["--flow-offset", "1"]).is_err());
        assert!(args(&["--flow-axes", "x,x"]).is_err());
        assert!(args(&["--tags"]).is_err());
    }

    #[test]
    fn the_mode_says_what_corrects_the_pose() {
        assert_eq!(correction_mode(false, false), 0);
        assert_eq!(correction_mode(false, true), 1);
        assert_eq!(correction_mode(true, false), 2);
        assert_eq!(correction_mode(true, true), 2);
    }

    /// The page (catalyst-nt-web's index.html) reads these topics by name
    /// and these Health indices: if either side changes, this fails.
    #[test]
    fn the_page_reads_what_the_demo_publishes() {
        let page = include_str!("../../nt-web/page/index.html");
        let main = include_str!("main.rs");
        for key in [
            "Pose", "Velocity", "Health", "Summary", "Flow", "Corrections/Flow", "Corrections/Tags", "IMU/Rate",
            "IMU/Source",
        ] {
            assert!(page.contains(&format!("case '{key}'")), "the page has no case for {key}");
            assert!(main.contains(&format!("\"Demo/{key}\"")), "the demo does not publish {key}");
        }
        for axis in ["AccelX", "AccelY", "AccelZ", "GyroX", "GyroY", "GyroZ"] {
            assert!(page.contains(&format!("'{axis}'")) && main.contains(&format!("\"{axis}\"")), "{axis}");
        }
        assert!(page.contains("'Bench/'") && main.contains("\"Demo/Bench/{}\""));
        // Health: [pos σ m, heading σ °, ok, still, mode, unaided].
        for i in 0..6 {
            assert!(page.contains(&format!("h[{i}]")), "the page does not read Health[{i}]");
        }
        // Units the page labels: rad/s from the demo, shown as °/s.
        assert!(page.contains("180 / Math.PI"));
    }

    #[test]
    fn the_schedule_waits_then_repeats_or_runs_once() {
        let t0 = Instant::now();
        let mut s = BenchSchedule::new(t0, Duration::from_secs(30), Some(Duration::from_secs(600)));
        assert!(!s.due(t0));
        assert!(!s.due(t0 + Duration::from_secs(29)));
        assert!(s.due(t0 + Duration::from_secs(30)));
        assert!(!s.due(t0 + Duration::from_secs(31)), "once per period");
        assert!(!s.due(t0 + Duration::from_secs(629)));
        assert!(s.due(t0 + Duration::from_secs(630)));
        let mut once = BenchSchedule::new(t0, Duration::from_secs(30), None);
        assert!(once.due(t0 + Duration::from_secs(30)));
        assert!(!once.due(t0 + Duration::from_secs(100_000)));
    }

    #[test]
    fn ghostd_running_means_its_pidfile_names_a_live_process() {
        let dir = std::env::temp_dir().join(format!("catalyst-demo-test-{}", std::process::id()));
        let proc_root = dir.join("proc");
        std::fs::create_dir_all(proc_root.join("1234")).unwrap();
        let pidfile = dir.join("catalyst-ghostd.pid");
        assert!(!service_running(&pidfile, &proc_root), "no pidfile: ghostd is off");
        std::fs::write(&pidfile, "1234\n").unwrap();
        assert!(service_running(&pidfile, &proc_root));
        std::fs::write(&pidfile, "999\n").unwrap();
        assert!(!service_running(&pidfile, &proc_root), "a stale pidfile");
        std::fs::write(&pidfile, "garbage").unwrap();
        assert!(!service_running(&pidfile, &proc_root));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_summary_says_when_multicore_was_skipped() {
        let r = vec![BenchResult::new("mem_bw", 1.5, "GB/s", ""), BenchResult::new("multicore_speedup", 2.5, "x", "")];
        assert!(summarize(&r, false).ends_with("2.50x multicore"));
        assert!(summarize(&r[..1], true).ends_with("multicore skipped (ghostd running)"));
        assert!(summarize(&r, false).contains("mem 1.50 GB/s"));
    }
}
