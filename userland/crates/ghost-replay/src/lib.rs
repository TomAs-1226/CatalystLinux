//! # ghost-replay
//!
//! Record a robot's pose during teleop and replay it later as a "ghost"
//! trajectory, wire-compatible with FrcCatalyst's `GhostReplay`
//! (`frc.lib.catalyst.util.GhostReplay`). This crate is the Catalyst Arc side
//! of the same feature: it writes and reads the same CSV, and can publish the
//! same `/Catalyst/Ghost/Pose` NetworkTables topic (through `catalyst-nt`) so a
//! new driver can chase a lead driver's path in AdvantageScope.
//!
//! ## Wire format (must match FrcCatalyst)
//!
//! - **File**: `ghosts/<name>.csv`, a tiny CSV of `t,x,y,thetaDeg` per line,
//!   with an optional leading `#` comment line.
//! - **Units**: `t` seconds, `x`/`y` metres, `theta` degrees.
//! - **Topic**: `/Catalyst/Ghost/Pose`, a WPILib `Pose2d` struct. This crate
//!   exposes the pose; [`catalyst_nt`] does the publishing.
//!
//! ## The two modes
//!
//! * **Recording**: feed [`GhostReplay::record`] the live pose each loop; it
//!   timestamps and buffers it. [`GhostReplay::save`] writes the buffer out.
//! * **Replay**: [`GhostReplay::start_replay`] reads a saved trajectory, then
//!   [`GhostReplay::sample`] returns the pose at a given time, linearly
//!   interpolating translation and rotation between the two nearest samples —
//!   exactly as `GhostReplay.sampleAt` does.
//!
//! Times are the caller's clock in seconds (FPGA time on a robot).
//!
//! ```no_run
//! use ghost_replay::{GhostReplay, Pose};
//!
//! let mut ghost = GhostReplay::default();
//!
//! // Recording: called once per robot loop with the current time.
//! ghost.start_recording(0.0);
//! for i in 0..100 {
//!     ghost.record(i as f64 * 0.02, Pose { x: 1.0, y: 2.0, theta_deg: 30.0 });
//! }
//! ghost.stop_and_save("lead-driver", "/home/lvuser/deploy")?;
//!
//! // Replay: start at time 10.0, then sample 1.25 s in.
//! let mut replay = GhostReplay::default();
//! replay.start_replay("lead-driver", "/home/lvuser/deploy", 10.0)?;
//! let pose = replay.sample(11.25);
//! # let _ = pose;
//! # Ok::<(), ghost_replay::Error>(())
//! ```

#![forbid(unsafe_code)]

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

/// A 2D pose, matching WPILib's `Pose2d` (x, y in metres, theta in degrees).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Pose {
    pub x: f64,
    pub y: f64,
    pub theta_deg: f64,
}

/// A timestamped pose sample, matching `GhostReplay.Sample(t, pose)`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub t: f64,
    pub pose: Pose,
}

/// A record / replay buffer for one ghost trajectory.
#[derive(Debug, Default, Clone)]
pub struct GhostReplay {
    recording: bool,
    record_start: Option<f64>,
    buffer: Vec<Sample>,
    replaying: bool,
    replay_start: Option<f64>,
    last_ghost: Pose,
}

/// The error type: a missing file, a bad line, or malformed CSV.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    /// A CSV line did not have the four expected columns.
    MalformedLine(String),
    /// The requested ghost file does not exist.
    NotFound(PathBuf),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::MalformedLine(l) => write!(f, "malformed ghost CSV line: {l}"),
            Error::NotFound(p) => write!(f, "ghost not found: {}", p.display()),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// Wrap an angle in degrees to (-180, 180], so interpolation across the ±180
/// seam is always the short way around.
/// Wrap an angle in degrees into (-180, 180].
pub fn wrap_deg(d: f64) -> f64 {
    let mut d = d.rem_euclid(360.0);
    if d > 180.0 {
        d -= 360.0;
    }
    d
}

/// Linear interpolation of two angles across the short arc.
/// Interpolate between two headings (degrees) the short way round.
pub fn lerp_angle(a: f64, b: f64, alpha: f64) -> f64 {
    a + wrap_deg(b - a) * alpha
}

impl GhostReplay {
    /// Begin recording, clearing any previous buffer. `now` is the current
    /// monotonic time in seconds (any consistent clock works).
    pub fn start_recording(&mut self, now: f64) {
        self.buffer.clear();
        self.record_start = Some(now);
        self.recording = true;
    }

    /// Append the live pose with a timestamp relative to the recording start.
    /// No-op unless recording.
    pub fn record(&mut self, now: f64, pose: Pose) {
        if !self.recording {
            return;
        }
        let t = now - self.record_start.unwrap_or(now);
        self.buffer.push(Sample { t, pose });
    }

    /// Stop recording and write the buffer to `ghosts/<name>.csv` under `dir`.
    pub fn stop_and_save(&mut self, name: &str, dir: &str) -> Result<(), Error> {
        self.recording = false;
        self.save(name, dir)
    }

    /// Write the current buffer to disk in FrcCatalyst's CSV format.
    pub fn save(&self, name: &str, dir: &str) -> Result<(), Error> {
        write_file(&file_for(dir, name), &self.buffer)
    }

    /// Load a saved ghost and begin replay. Errors if the file is missing.
    pub fn start_replay(&mut self, name: &str, dir: &str, now: f64) -> Result<(), Error> {
        let samples = load(dir, name)?;
        if samples.is_empty() {
            return Err(Error::NotFound(file_for(dir, name)));
        }
        self.buffer = samples;
        self.last_ghost = self.buffer[0].pose;
        self.replay_start = Some(now);
        self.replaying = true;
        Ok(())
    }

    /// Stop replay; the ghost pose freezes at its last value.
    pub fn stop_replay(&mut self) {
        self.replaying = false;
    }

    pub fn is_recording(&self) -> bool {
        self.recording
    }

    pub fn is_replaying(&self) -> bool {
        self.replaying
    }

    /// The pose at `now` elapsed seconds of replay, interpolated between the
    /// two nearest samples. Clamps to the endpoints past the trajectory.
    pub fn sample(&mut self, now: f64) -> Pose {
        if !self.replaying || self.buffer.is_empty() {
            return self.last_ghost;
        }
        let t = now - self.replay_start.unwrap_or(now);
        self.last_ghost = sample_at(&self.buffer, t);
        if t > self.buffer.last().unwrap().t {
            self.replaying = false;
        }
        self.last_ghost
    }

    /// The most recent ghost pose.
    pub fn current_ghost(&self) -> Pose {
        self.last_ghost
    }

    pub fn sample_count(&self) -> usize {
        self.buffer.len()
    }
}

fn file_for(dir: &str, name: &str) -> PathBuf {
    Path::new(dir).join("ghosts").join(format!("{name}.csv"))
}

/// The CSV text FrcCatalyst's `GhostReplay` writes: a header comment, then
/// `t,x,y,thetaDeg` with 6, 4, 4 and 3 decimals.
pub fn to_csv(samples: &[Sample]) -> String {
    let mut out = String::from("# Catalyst ghost replay — t,x,y,thetaDeg\n");
    for s in samples {
        out.push_str(&format!("{:.6},{:.4},{:.4},{:.3}\n", s.t, s.pose.x, s.pose.y, s.pose.theta_deg));
    }
    out
}

/// Write samples to `path` in the ghost CSV format, creating its folder.
pub fn write_file(path: &Path, samples: &[Sample]) -> Result<(), Error> {
    fs::create_dir_all(path.parent().unwrap_or_else(|| Path::new(".")))?;
    fs::write(path, to_csv(samples))?;
    Ok(())
}

/// Read `ghosts/<name>.csv` under `dir`.
pub fn load(dir: &str, name: &str) -> Result<Vec<Sample>, Error> {
    load_file(&file_for(dir, name))
}

/// Read a ghost CSV from `path`.
pub fn load_file(path: &Path) -> Result<Vec<Sample>, Error> {
    if !path.exists() {
        return Err(Error::NotFound(path.to_path_buf()));
    }
    let text = fs::read_to_string(path)?;
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() < 4 {
            return Err(Error::MalformedLine(line.to_string()));
        }
        let t: f64 = parts[0].trim().parse().map_err(|_| Error::MalformedLine(line.to_string()))?;
        let x: f64 = parts[1].trim().parse().map_err(|_| Error::MalformedLine(line.to_string()))?;
        let y: f64 = parts[2].trim().parse().map_err(|_| Error::MalformedLine(line.to_string()))?;
        let th: f64 = parts[3].trim().parse().map_err(|_| Error::MalformedLine(line.to_string()))?;
        out.push(Sample { t, pose: Pose { x, y, theta_deg: th } });
    }
    Ok(out)
}

fn sample_at(samples: &[Sample], t: f64) -> Pose {
    let first = &samples[0];
    let last = &samples[samples.len() - 1];
    if t <= first.t {
        return first.pose;
    }
    if t >= last.t {
        return last.pose;
    }
    for i in 1..samples.len() {
        let a = &samples[i - 1];
        let b = &samples[i];
        if t <= b.t {
            let alpha = (t - a.t) / (b.t - a.t);
            return Pose {
                x: a.pose.x + (b.pose.x - a.pose.x) * alpha,
                y: a.pose.y + (b.pose.y - a.pose.y) * alpha,
                theta_deg: lerp_angle(a.pose.theta_deg, b.pose.theta_deg, alpha),
            };
        }
    }
    last.pose
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_csv() {
        let mut g = GhostReplay::default();
        g.start_recording(100.0);
        g.record(100.0, Pose { x: 1.0, y: 2.0, theta_deg: 30.0 });
        g.record(101.0, Pose { x: 2.0, y: 3.0, theta_deg: 60.0 });
        g.save("test", std::env::temp_dir().to_str().unwrap()).unwrap();

        let mut r = GhostReplay::default();
        r.start_replay("test", std::env::temp_dir().to_str().unwrap(), 0.0).unwrap();
        // At t=0.5s, halfway between the two samples.
        let p = r.sample(0.5);
        assert!((p.x - 1.5).abs() < 1e-3, "x={}", p.x);
        assert!((p.y - 2.5).abs() < 1e-3, "y={}", p.y);
        assert!((p.theta_deg - 45.0).abs() < 0.01, "theta={}", p.theta_deg);
    }

    #[test]
    fn csv_matches_frccatalyst_printf() {
        // GhostReplay.java: printf(Locale.ROOT, "%.6f,%.4f,%.4f,%.3f%n", ...)
        let s = [Sample { t: 0.02, pose: Pose { x: 1.0, y: -2.5, theta_deg: 30.0 } }];
        assert_eq!(to_csv(&s), "# Catalyst ghost replay — t,x,y,thetaDeg\n0.020000,1.0000,-2.5000,30.000\n");
    }

    #[test]
    fn angle_wraps_short_way() {
        // 170° to -170° should interpolate through 180°, not through 0°.
        assert!((wrap_deg(175.0) - 175.0).abs() < 1e-9);
        let mid = lerp_angle(170.0, -170.0, 0.5);
        assert!((mid.abs() - 180.0).abs() < 0.01, "mid={mid}");
    }

    #[test]
    fn clamps_past_end() {
        let mut g = GhostReplay::default();
        g.start_recording(0.0);
        g.record(0.0, Pose { x: 0.0, y: 0.0, theta_deg: 0.0 });
        g.record(1.0, Pose { x: 10.0, y: 0.0, theta_deg: 0.0 });
        let dir = std::env::temp_dir();
        g.save("clamp", dir.to_str().unwrap()).unwrap();
        let mut r = GhostReplay::default();
        r.start_replay("clamp", dir.to_str().unwrap(), 0.0).unwrap();
        let p = r.sample(99.0);
        assert!((p.x - 10.0).abs() < 1e-9);
    }
}
