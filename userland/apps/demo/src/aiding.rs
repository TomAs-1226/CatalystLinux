//! What can correct the demo's pose besides the IMU: the floor flow sensor
//! (a velocity, relative) and AprilTag poses from a Limelight on the robot's
//! NetworkTables (absolute). Both are off unless configured, and both say on
//! the page what they are doing.
//!
//! ## Flow
//!
//! The Arc's FLOW header is a connector (SPI1 chip select 1, `/dev/spidev1.1`,
//! interrupt `FLOW_INT`): nothing in the repository says a sensor is fitted,
//! so it is read only with `--flow /dev/spidev1.1`. Sharing SPI1 with the IMU
//! is safe: the kernel's SPI core queues every message on a controller, so a
//! flow read (a few bytes, well under a millisecond at 2 MHz) waits for or
//! delays an IMU FIFO transfer, never corrupts it, and the IMU's FIFO holds
//! far more than a millisecond. The flow sensor is not an IIO device, so the
//! "one IMU streamer" rule is untouched. What does conflict is two programs
//! reading the flow sensor: its motion counters clear on every read, so each
//! would see only part of the motion. The demo therefore leaves the flow
//! sensor alone while ghostd runs (ghostd reads it on a robot) and nothing
//! else reads it by default (telemetryd only with `TELEMETRYD_FLOW`).
//!
//! The counts are turned into metres in the robot frame by
//! [`FlowConfig`]: counts per metre (depends on the height above the floor),
//! the sensor's axes in the robot frame, its offset from the turning centre
//! and the gyro's sign for rotation compensation. **All of these are guesses
//! until calibrated on the robot** (`ghostd calibrate` prints them).
//!
//! ## AprilTags
//!
//! With `--tags <robot NT server>`, the demo subscribes to a Limelight's
//! `botpose_wpiblue` (`/limelight/botpose_wpiblue`, `--tag-topic` to change):
//! `[x, y, z, roll, pitch, yaw°, latency ms, tag count, …]`, field metres,
//! blue-alliance origin. A frame with no tag (count 0, or all zeros) is not
//! a pose and is skipped. The first accepted tag places the robot; from then
//! on the pose can be `ok`.

use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

/// The Limelight topic read by default.
pub const DEFAULT_TAG_TOPIC: &str = "/limelight/botpose_wpiblue";

/// How the flow sensor sits on the robot, and how to scale it.
#[derive(Clone, Debug, PartialEq)]
pub struct FlowConfig {
    pub path: String,
    /// Counts per metre of floor travel.
    pub cpm: f32,
    /// For robot x and y: which sensor axis (0 = x, 1 = y) and its sign.
    pub axes: [(usize, f32); 2],
    /// The sensor's offset from the turning centre, metres (robot frame).
    pub offset: (f32, f32),
    /// The sign of the gyro's z for rotation compensation (+1 or -1).
    pub omega_sign: f32,
    /// Frames with a surface quality below this are not used.
    pub min_squal: u8,
}

impl FlowConfig {
    pub fn new(path: &str) -> FlowConfig {
        FlowConfig {
            path: path.to_owned(),
            cpm: 4000.0,
            axes: [(0, 1.0), (1, 1.0)],
            offset: (0.0, 0.0),
            omega_sign: 1.0,
            min_squal: 20,
        }
    }
}

/// `"x,y"`, `"-y,x"`, …: robot x and y as signed sensor axes.
pub fn parse_axes(text: &str) -> Result<[(usize, f32); 2], String> {
    let bad = || format!("{text:?} is not two signed axes like `x,y` or `-y,x`");
    let words: Vec<&str> = text.split(',').map(str::trim).collect();
    if words.len() != 2 {
        return Err(bad());
    }
    let mut out = [(0usize, 1f32); 2];
    for (slot, w) in out.iter_mut().zip(&words) {
        let (sign, name) = match w.strip_prefix('-') {
            Some(n) => (-1.0, n),
            None => (1.0, w.strip_prefix('+').unwrap_or(w)),
        };
        *slot = match name {
            "x" => (0, sign),
            "y" => (1, sign),
            _ => return Err(bad()),
        };
    }
    if out[0].0 == out[1].0 {
        return Err(bad());
    }
    Ok(out)
}

/// One flow frame, raw counts since the previous one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FlowFrame {
    pub dx: i16,
    pub dy: i16,
    pub squal: u8,
    /// Seconds since the previous frame.
    pub dt: f64,
}

/// A flow frame in metres, robot frame, rotation taken out; `None` when its
/// surface quality is too low to use.
pub fn flow_to_robot(cfg: &FlowConfig, f: &FlowFrame, omega_z: f64) -> Option<(f32, f32)> {
    if f.squal < cfg.min_squal || f.dt.is_nan() || f.dt <= 0.0 {
        return None;
    }
    let s = [f.dx as f32, f.dy as f32];
    let (bx, by) = (s[cfg.axes[0].0] * cfg.axes[0].1, s[cfg.axes[1].0] * cfg.axes[1].1);
    // Turning about the centre moves an off-centre sensor by ω × r.
    let w = omega_z as f32 * cfg.omega_sign;
    let dt = f.dt as f32;
    let (rx, ry) = (-w * cfg.offset.1 * dt, w * cfg.offset.0 * dt);
    Some((bx / cfg.cpm - rx, by / cfg.cpm - ry))
}

/// What the flow thread says about itself, for the page.
#[derive(Clone, Debug, PartialEq)]
pub enum FlowEvent {
    Frame(FlowFrame),
    Status(String),
}

/// Reads the flow sensor at about 100 Hz until the receiver goes away.
/// While `ghost_running()` it leaves the sensor alone.
pub fn run_flow(cfg: FlowConfig, tx: SyncSender<FlowEvent>, ghost_running: impl Fn() -> bool) {
    let send = |e: FlowEvent| !matches!(tx.try_send(e), Err(TrySendError::Disconnected(_)));
    let mut said = String::new();
    let mut status = |s: String| {
        if s != said {
            eprintln!("catalyst-demo: flow: {s}");
            said = s.clone();
            send(FlowEvent::Status(s))
        } else {
            true
        }
    };
    loop {
        if ghost_running() {
            if !status("ghostd runs: it reads the flow sensor, the demo does not".into()) {
                return;
            }
            std::thread::sleep(Duration::from_secs(2));
            continue;
        }
        match sensor::open(&cfg.path) {
            Err(e) => {
                if !status(format!("no sensor on {} ({e}); trying again every 10 s", cfg.path)) {
                    return;
                }
                std::thread::sleep(Duration::from_secs(10));
            }
            Ok(mut dev) => {
                if !status(format!("reading {}", cfg.path)) {
                    return;
                }
                let mut last = Instant::now();
                loop {
                    std::thread::sleep(Duration::from_millis(10));
                    if ghost_running() {
                        break;
                    }
                    match sensor::read(&mut dev) {
                        Ok((dx, dy, squal)) => {
                            let now = Instant::now();
                            let dt = now.duration_since(last).as_secs_f64();
                            last = now;
                            if !send(FlowEvent::Frame(FlowFrame { dx, dy, squal, dt })) {
                                return;
                            }
                        }
                        Err(e) => {
                            if !status(format!("read failed ({e}); opening it again")) {
                                return;
                            }
                            std::thread::sleep(Duration::from_secs(1));
                            break;
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod sensor {
    pub type Dev = flow_sensor::Pmw3901<flow_sensor::spi::SpiDev>;

    pub fn open(path: &str) -> Result<Dev, String> {
        let spi = flow_sensor::spi::SpiDev::open_2mhz(path).map_err(|e| format!("{e:?}"))?;
        flow_sensor::Pmw3901::new(spi).map_err(|e| format!("{e:?}"))
    }

    pub fn read(d: &mut Dev) -> Result<(i16, i16, u8), String> {
        let r = d.read_reading().map_err(|e| format!("{e:?}"))?;
        Ok((r.delta_x, r.delta_y, r.squal))
    }
}

#[cfg(not(target_os = "linux"))]
mod sensor {
    pub struct Dev;

    pub fn open(_: &str) -> Result<Dev, String> {
        Err("spidev needs Linux".into())
    }

    pub fn read(_: &mut Dev) -> Result<(i16, i16, u8), String> {
        Err("spidev needs Linux".into())
    }
}

/// A Limelight `botpose` array as a field pose, if it holds one: at least
/// `[x, y, z, roll, pitch, yaw°, latency, tag count]`, a tag counted, and
/// not the all-zero "no target" frame.
pub fn botpose(v: &[f64]) -> Option<sensor_merge::Pose2> {
    if v.len() < 8 || v[..8].iter().any(|x| !x.is_finite()) {
        return None;
    }
    let (x, y, yaw, tags) = (v[0], v[1], v[5], v[7]);
    if tags < 1.0 || (x == 0.0 && y == 0.0 && yaw == 0.0) {
        return None;
    }
    Some(sensor_merge::Pose2 { x, y, theta_deg: yaw })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_parse_and_refuse_nonsense() {
        assert_eq!(parse_axes("x,y").unwrap(), [(0, 1.0), (1, 1.0)]);
        assert_eq!(parse_axes(" -y , x ").unwrap(), [(1, -1.0), (0, 1.0)]);
        for bad in ["x", "x,x", "x,z", "x,y,z", ""] {
            assert!(parse_axes(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn flow_becomes_metres_in_the_robot_frame() {
        let mut cfg = FlowConfig::new("/dev/spidev1.1");
        cfg.cpm = 1000.0;
        let f = FlowFrame { dx: 10, dy: -20, squal: 80, dt: 0.01 };
        assert_eq!(flow_to_robot(&cfg, &f, 0.0), Some((0.01, -0.02)));
        // Turned 90° on the robot: robot x is the sensor's -y.
        cfg.axes = parse_axes("-y,x").unwrap();
        assert_eq!(flow_to_robot(&cfg, &f, 0.0), Some((0.02, 0.01)));
        // A dull floor is not used.
        assert_eq!(flow_to_robot(&cfg, &FlowFrame { squal: 5, ..f }, 0.0), None);
        assert_eq!(flow_to_robot(&cfg, &FlowFrame { dt: 0.0, ..f }, 0.0), None);
    }

    #[test]
    fn turning_in_place_reads_no_travel() {
        // 0.2 m ahead of the centre, turning at 1 rad/s: the sensor sweeps
        // sideways 0.2 m/s, 2 mm in 10 ms, which is rotation, not travel.
        let mut cfg = FlowConfig::new("x");
        cfg.cpm = 1000.0;
        cfg.offset = (0.2, 0.0);
        let f = FlowFrame { dx: 0, dy: 2, squal: 80, dt: 0.01 };
        let (x, y) = flow_to_robot(&cfg, &f, 1.0).unwrap();
        assert!(x.abs() < 1e-6 && y.abs() < 1e-6, "{x} {y}");
        // With the sign the wrong way round it doubles instead.
        cfg.omega_sign = -1.0;
        let (_, y) = flow_to_robot(&cfg, &f, 1.0).unwrap();
        assert!((y - 0.004).abs() < 1e-6);
    }

    #[test]
    fn a_botpose_needs_a_tag() {
        let p = botpose(&[1.5, 2.5, 0.0, 0.0, 0.0, 90.0, 25.0, 2.0, 0.3, 2.1, 0.5]).unwrap();
        assert_eq!((p.x, p.y, p.theta_deg), (1.5, 2.5, 90.0));
        assert!(botpose(&[1.5, 2.5, 0.0, 0.0, 0.0, 90.0, 25.0, 0.0]).is_none(), "no tag counted");
        assert!(botpose(&[0.0; 11]).is_none(), "the no-target frame");
        assert!(botpose(&[1.0, 2.0, 0.0]).is_none(), "too short");
        assert!(botpose(&[f64::NAN, 2.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0]).is_none());
    }
}
