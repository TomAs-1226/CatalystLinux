//! catalyst-demo: the Arc showing itself off.
//!
//! Runs the benchmark suite (NEON FMA/DSP, AES hardware-vs-software, memory
//! bandwidth, fusion latency, 3-core speedup) and live sensor fusion, and
//! publishes everything to NetworkTables under `/Catalyst/Demo/...` so you can
//! watch it live in AdvantageScope, Shuffleboard, or FrcCatalyst.
//!
//! There is no GPU and no display on this board — the "rendering" is the
//! NetworkTables stream itself plus the dashboard/AdvantageScope it feeds.
//! The heavy number-crunching is NEON SIMD on the three A7s.
//!
//! Usage:
//!   catalyst-demo [server]        default server 127.0.0.1:5810 (or a robot's)
//!
//! Topics published:
//!   /Catalyst/Demo/Bench/<name>        one double per benchmark result
//!   /Catalyst/Demo/Pose                struct:Pose2d (fused pose)
//!   /Catalyst/Demo/Velocity            double[3] vx, vy, omega
//!   /Catalyst/Demo/Health              double[3] pos_sigma, heading_sigma, ok
//!   /Catalyst/Demo/IMU/<axis>          raw accel/gyro (from IIO, if present)
//!   /Catalyst/Demo/Summary             string (one-line board summary)

use std::path::Path;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use benchmark::{run_all, BenchResult};
use catalyst_nt::{Publisher, Value};
use imu_fusion::{Sample, Vec3};
use sensor_merge::{MergeParams, Obs, PoseFuser};

const DEFAULT_SERVER: &str = "127.0.0.1:5810";
/// How often to re-run the (few-second) benchmark suite.
const BENCH_EVERY: Duration = Duration::from_secs(10);
/// How often to publish a fused-pose / IMU sample.
const SENSOR_EVERY: Duration = Duration::from_millis(100);

fn now_us() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_micros() as i64)
        .unwrap_or(0)
}

/// Read the first line of a sysfs file, trimmed.
fn read_line(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// Read a signed IIO raw value scaled to its unit, given the *raw* file name.
fn read_iio(dev: &Path, axis_raw: &str) -> Option<f64> {
    let raw = read_line(&dev.join(axis_raw))?.parse::<f64>().ok()?;
    // scale file: in_accel_x_raw -> in_accel_scale ; in_anglvel_x_raw ->
    // in_anglvel_scale.
    let scale_name = axis_raw.trim_end_matches("_raw").to_string() + "_scale";
    let scale = read_line(&dev.join(&scale_name))
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(1.0);
    Some(raw * scale)
}

/// Locate the accel / gyro IIO device directory by its `name`.
fn find_iio(kind: &str) -> Option<std::path::PathBuf> {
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

fn main() {
    let server = std::env::args().nth(1).unwrap_or_else(|| DEFAULT_SERVER.to_string());
    let mut pub_ = match Publisher::connect(&server, "catalyst-demo") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot connect to NT server {}: {}", server, e);
            eprintln!("start a server (WPILib / ntcore) or pass the robot's IP:PORT");
            return;
        }
    };
    println!("catalyst-demo publishing to {} under /Catalyst/Demo", server);
    let _ = now_us();

    let mut fuser = PoseFuser::new(MergeParams::default());
    let mut last_bench = Instant::now() - BENCH_EVERY;
    let mut last_sensor = Instant::now();

    // IMU devices, resolved once (absent -> None).
    let accel = find_iio("accel");
    let gyro = find_iio("gyro");

    loop {
        let now = Instant::now();

        // --- Benchmark (every BENCH_EVERY) ---
        if now.duration_since(last_bench) >= BENCH_EVERY {
            last_bench = now;
            println!("running benchmark suite...");
            let results: Vec<BenchResult> = run_all();
            for r in &results {
                let key = format!("Demo/Bench/{}", r.name);
                let _ = pub_.set(&key, Value::Double(r.value));
                println!("  {:18} {:12.3} {}", r.name, r.value, r.unit);
            }
            let summary = summarize(&results);
            let _ = pub_.set("Demo/Summary", Value::String(summary.clone()));
            println!("  {}", summary);
        }

        // --- Sensor / fusion (every SENSOR_EVERY) ---
        if now.duration_since(last_sensor) >= SENSOR_EVERY {
            last_sensor = now;
            let dt = SENSOR_EVERY.as_secs_f64();

            // Read the LSM6DS3 accel + gyro (m/s² and rad/s) if present.
            let mut obs = None;
            if let (Some(a), Some(g)) = (&accel, &gyro) {
                let ax = read_iio(a, "in_accel_x_raw");
                let ay = read_iio(a, "in_accel_y_raw");
                let az = read_iio(a, "in_accel_z_raw");
                let gx = read_iio(g, "in_anglvel_x_raw");
                let gy = read_iio(g, "in_anglvel_y_raw");
                let gz = read_iio(g, "in_anglvel_z_raw");

                if let (Some(ax), Some(ay), Some(az)) = (ax, ay, az) {
                    for (k, v) in [("AccelX", ax), ("AccelY", ay), ("AccelZ", az)] {
                        let _ = pub_.set(&format!("Demo/IMU/{}", k), Value::Double(v));
                    }
                }
                if let (Some(gx), Some(gy), Some(gz)) = (gx, gy, gz) {
                    for (k, v) in [("GyroX", gx), ("GyroY", gy), ("GyroZ", gz)] {
                        let _ = pub_.set(&format!("Demo/IMU/{}", k), Value::Double(v));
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
                let _ = pub_.set_pose2d("Demo/Pose", fused.pose.x, fused.pose.y, fused.pose.theta_deg.to_radians());
                let (vx, vy, w) = fuser.velocity();
                let _ = pub_.set(
                    "Demo/Velocity",
                    Value::Array(vec![Value::Double(vx), Value::Double(vy), Value::Double(w)]),
                );
                let _ = pub_.set(
                    "Demo/Health",
                    Value::Array(vec![
                        Value::Double(fused.pos_sigma()),
                        Value::Double(fused.heading_sigma_deg()),
                        Value::Double(if fused.ok { 1.0 } else { 0.0 }),
                    ]),
                );
            }

            let _ = pub_.flush();
        }

        // Let the NT client breathe (server keep-alives / inbound frames).
        pub_.pump();
        thread::sleep(Duration::from_millis(50));
    }
}

/// A one-line board summary from benchmark results, for `/Catalyst/Demo/Summary`.
fn summarize(results: &[BenchResult]) -> String {
    let get = |name: &str| -> f64 {
        results.iter().find(|r| r.name == name).map(|r| r.value).unwrap_or(0.0)
    };
    let gflops = get("neon_fma_gflops").max(get("fma_gflops_scalar"));
    let dsp = get("dsp_biquad");
    let aes_hw = get("aes_hw").max(get("aes_kernel_sw"));
    let aes_sw = get("aes_sw");
    let mem = get("mem_bw");
    let fusion = get("fusion_latency");
    let speedup = get("multicore_speedup");
    format!(
        "RK3506: {:.2} GFLOPS NEON, DSP {:.2} ms, AES hw {:.0}/sw {:.0} MB/s, mem {:.2} GB/s, fusion {:.2} ms, {:.2}x multicore",
        gflops, dsp, aes_hw, aes_sw, mem, fusion, speedup
    )
}
