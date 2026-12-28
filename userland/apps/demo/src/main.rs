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
//!   /Catalyst/Demo/Bench/<name>        one double per benchmark result
//!   /Catalyst/Demo/Pose                struct:Pose2d (fused pose)
//!   /Catalyst/Demo/Velocity            double[3] vx, vy, omega
//!   /Catalyst/Demo/Health              double[3] pos_sigma, heading_sigma, ok
//!   /Catalyst/Demo/IMU/<axis>          raw accel/gyro (from IIO, if present)
//!   /Catalyst/Demo/Summary             string (one-line board summary)

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use benchmark::BenchResult;
use catalyst_nt::{Publisher, Value};
use imu_fusion::{Sample, Vec3};
use sensor_merge::{MergeParams, Obs, PoseFuser};

/// How often to publish a fused-pose / IMU sample.
const SENSOR_EVERY: Duration = Duration::from_millis(100);
/// How often to try the server again after it went away.
const RECONNECT_EVERY: Duration = Duration::from_secs(5);

const USAGE: &str = "\
usage: catalyst-demo [server[:port]] [--bench-after S] [--bench-every S] [--ghost-pidfile PATH]
  server           NT4 server (127.0.0.1:5810, the board's catalyst-nt-web)
  --bench-after S  first benchmark run S seconds after start (30)
  --bench-every S  then again every S seconds; 0 runs it once (600)
  --ghost-pidfile  while this names a live process, skip the 3-core
                   benchmark (/run/catalyst-ghostd.pid)
";

#[derive(Debug, Clone, PartialEq)]
struct Args {
    host: String,
    port: u16,
    bench_after: Duration,
    /// `None`: run the suite once.
    bench_every: Option<Duration>,
    ghost_pidfile: PathBuf,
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
        help: false,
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
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if !server_seen => {
                (a.host, a.port) = parse_server(s)?;
                server_seen = true;
            }
            s => return Err(format!("unexpected argument {s:?}")),
        }
    }
    Ok(a)
}

/// Whether the service whose pidfile this is runs: the file names a process
/// that exists under `proc_root` (`/proc`).
fn service_running(pidfile: &Path, proc_root: &Path) -> bool {
    std::fs::read_to_string(pidfile)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|pid| *pid > 0)
        .is_some_and(|pid| proc_root.join(pid.to_string()).exists())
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

/// Read the first line of a sysfs file, trimmed.
fn read_line(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// The scale files an IIO raw value may have: its own (`in_accel_x_scale`),
/// else its type's (`in_accel_scale`, as st_lsm6dsx has).
fn scale_names(axis_raw: &str) -> [String; 2] {
    let base = axis_raw.trim_end_matches("_raw");
    let shared = base.rsplit_once('_').map(|(t, _)| t).unwrap_or(base);
    [format!("{base}_scale"), format!("{shared}_scale")]
}

/// Read a signed IIO raw value scaled to its unit, given the *raw* file name.
fn read_iio(dev: &Path, axis_raw: &str) -> Option<f64> {
    let raw = read_line(&dev.join(axis_raw))?.parse::<f64>().ok()?;
    let scale = scale_names(axis_raw)
        .iter()
        .find_map(|n| read_line(&dev.join(n)).and_then(|s| s.parse::<f64>().ok()))
        .unwrap_or(1.0);
    Some(raw * scale)
}

/// Locate the accel / gyro IIO device directory by its `name`.
fn find_iio(kind: &str) -> Option<PathBuf> {
    let rd = std::fs::read_dir("/sys/bus/iio/devices").ok()?;
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        if let Some(name) = read_line(&p.join("name")) {
            if name.to_ascii_lowercase().contains(kind) {
                return Some(p);
            }
        }
    }
    None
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
    let mut last_sensor = Instant::now();
    // IMU devices, resolved once (absent -> None).
    let accel = find_iio("accel");
    let gyro = find_iio("gyro");
    if accel.is_none() || gyro.is_none() {
        eprintln!("catalyst-demo: no IIO accelerometer and gyro: publishing benchmarks only");
    }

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

        // --- sensor / fusion (every SENSOR_EVERY) ---
        if now.duration_since(last_sensor) >= SENSOR_EVERY {
            let dt = now.duration_since(last_sensor).as_secs_f64();
            last_sensor = now;

            // Read the LSM6DS3 accel + gyro (m/s² and rad/s) if present.
            let mut obs = None;
            if let (Some(a), Some(g)) = (&accel, &gyro) {
                let ax = read_iio(a, "in_accel_x_raw");
                let ay = read_iio(a, "in_accel_y_raw");
                let az = read_iio(a, "in_accel_z_raw");
                let gx = read_iio(g, "in_anglvel_x_raw");
                let gy = read_iio(g, "in_anglvel_y_raw");
                let gz = read_iio(g, "in_anglvel_z_raw");

                if let (Some(ax), Some(ay), Some(az), Some(p)) = (ax, ay, az, nt.as_mut()) {
                    for (k, v) in [("AccelX", ax), ("AccelY", ay), ("AccelZ", az)] {
                        let _ = p.set(&format!("Demo/IMU/{k}"), Value::Double(v));
                    }
                }
                if let (Some(gx), Some(gy), Some(gz)) = (gx, gy, gz) {
                    if let Some(p) = nt.as_mut() {
                        for (k, v) in [("GyroX", gx), ("GyroY", gy), ("GyroZ", gz)] {
                            let _ = p.set(&format!("Demo/IMU/{k}"), Value::Double(v));
                        }
                    }
                    obs = Some(Obs::Imu(Sample {
                        ang_vel: Vec3::new(gx as f32, gy as f32, gz as f32),
                        lin_acc: Vec3::new(ax.unwrap_or(0.0) as f32, ay.unwrap_or(0.0) as f32, az.unwrap_or(0.0) as f32),
                    }));
                }
            }

            // Fuse and publish the pose.
            if let Some(o) = obs {
                let fused = fuser.update(dt, o);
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
                        ]),
                    );
                }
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
        thread::sleep(Duration::from_millis(20));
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
    fn iio_scale_falls_back_to_the_types_own() {
        assert_eq!(scale_names("in_accel_x_raw"), ["in_accel_x_scale".to_string(), "in_accel_scale".to_string()]);
        assert_eq!(scale_names("in_anglvel_z_raw")[1], "in_anglvel_scale");
    }

    #[test]
    fn the_summary_says_when_multicore_was_skipped() {
        let r = vec![BenchResult::new("mem_bw", 1.5, "GB/s", ""), BenchResult::new("multicore_speedup", 2.5, "x", "")];
        assert!(summarize(&r, false).ends_with("2.50x multicore"));
        assert!(summarize(&r[..1], true).ends_with("multicore skipped (ghostd running)"));
        assert!(summarize(&r, false).contains("mem 1.50 GB/s"));
    }
}
