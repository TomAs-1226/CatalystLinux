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
//!   /Catalyst/Demo/Pose                struct:Pose2d (fused pose: IMU dead reckoning)
//!   /Catalyst/Demo/Velocity            double[3] vx, vy, omega
//!   /Catalyst/Demo/Health              double[4] pos_sigma, heading_sigma, ok, still
//!   /Catalyst/Demo/IMU/<axis>          accel (m/s²) / gyro (rad/s), 100 Hz: the
//!                                      mean of the samples since the last one
//!   /Catalyst/Demo/Summary             string (one-line board summary)
//!
//! The IMU (an LSM6DS3TR-C) is set to 416 Hz and read from its hardware FIFO
//! when this program can have the IIO buffer, one-shot through sysfs when
//! another program (ghostd with `--imu`) has it; see `imu.rs`. Every sample
//! is fused; the pose, velocity and health go out at 10 Hz. While it streams,
//! the mean of its samples is also written to `/run/catalyst/imu-latest` at
//! 10 Hz (`lsm6ds3::latest`), because nobody else can read the IMU then.
//!
//! The pose is the IMU alone: `sensor-merge` takes gravity out of the
//! accelerometer, pins the velocity to zero while the board stands still and
//! learns the gyro's bias then, so a board on a desk stays put. It is still
//! dead reckoning: with no flow sensor and no AprilTag, nothing corrects it,
//! it drifts as soon as the board moves, and `ok` (Health[2]) stays 0. `still`
//! (Health[3]) is 1 while the zero-velocity update holds the pose.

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
        for t in imu_rx.try_iter() {
            fuser.update(t.dt, Obs::Imu(t.sample));
            fused_any = true;
            mean.add(&t.sample);
            if t.streamed {
                shared.add(&t.sample);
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
                    ]),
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
