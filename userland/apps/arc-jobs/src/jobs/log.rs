//! The black-box recorder: `log.start`, `log.stop`, `log.list`.
//!
//! A log is a directory `<logs>/<name>-<YYYYMMDD-HHMMSS>/` (UTC, the Arc's
//! clock) holding:
//!
//! - `can.log`: every CAN frame the listener receives, in candump's format
//!   (`candump -r`/`canplayer` and arc-can's sniffer read it back);
//! - `pose.csv`: the Arc's fused pose (ghostd's `Ghost/Rebuilt/Pose`) as
//!   `t,x,y,theta` (Unix seconds, m, rad), when ghostd publishes one;
//! - `meta.json`: name, start, end, counts, and whether it hit its size cap.
//!
//! One log at a time. A log stops growing at its own cap (`per_log_cap`,
//! default 256 MiB) and says so; before a log starts, the oldest logs are
//! deleted until the rest plus the new one's cap fit in `total_cap`
//! (default 1 GiB), so the directory never grows past it.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use arc_can::CanFrame;
use serde_json::{json, Value};

use crate::request::round;

pub const DEFAULT_TOTAL_CAP: u64 = 1 << 30;
pub const DEFAULT_PER_LOG_CAP: u64 = 256 << 20;

struct Active {
    name: String,
    dir: PathBuf,
    can: BufWriter<File>,
    pose: BufWriter<File>,
    started_unix: f64,
    started: Instant,
    last_flush: Instant,
    bytes: u64,
    frames: u64,
    poses: u64,
    full: bool,
}

pub struct Recorder {
    dir: PathBuf,
    total_cap: u64,
    per_log_cap: u64,
    active: Mutex<Option<Active>>,
}

fn unix_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

/// `YYYYMMDD-HHMMSS`, UTC.
pub fn stamp(unix_s: u64) -> String {
    let days = (unix_s / 86_400) as i64;
    let secs = unix_s % 86_400;
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", secs / 3600, secs / 60 % 60, secs % 60)
}

/// A log name: 1–32 of letters, digits, `_` and `-`.
pub fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.len() > 32 || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err("name must be 1 to 32 letters, digits, _ or -".into());
    }
    Ok(())
}

/// Whether a directory name is one of ours: `<name>-YYYYMMDD-HHMMSS`.
fn is_log_dir(name: &str) -> bool {
    let b = name.as_bytes();
    if b.len() < 17 {
        return false;
    }
    let tail = &b[b.len() - 16..];
    let digits = |r: std::ops::Range<usize>| tail[r].iter().all(u8::is_ascii_digit);
    tail[0] == b'-' && digits(1..9) && tail[9] == b'-' && digits(10..16) && check_name(&name[..name.len() - 16]).is_ok()
}

fn dir_size(dir: &Path) -> u64 {
    fs::read_dir(dir)
        .map(|it| it.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).map(|m| m.len()).sum())
        .unwrap_or(0)
}

struct Entry {
    dir: PathBuf,
    meta: Value,
    started: f64,
    size: u64,
}

impl Recorder {
    pub fn new(dir: impl Into<PathBuf>, total_cap: u64, per_log_cap: u64) -> Recorder {
        let total_cap = total_cap.max(1 << 20);
        Recorder { dir: dir.into(), total_cap, per_log_cap: per_log_cap.clamp(1 << 16, total_cap), active: Mutex::new(None) }
    }

    /// Our logs, oldest first.
    fn entries(&self) -> Vec<Entry> {
        let Ok(it) = fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out: Vec<Entry> = it
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| e.file_name().to_str().is_some_and(is_log_dir))
            .map(|e| {
                let dir = e.path();
                let meta: Value =
                    fs::read_to_string(dir.join("meta.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
                let started = meta["started"].as_f64().unwrap_or_else(|| {
                    e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64())
                });
                let size = dir_size(&dir);
                Entry { dir, meta, started, size }
            })
            .collect();
        out.sort_by(|a, b| a.started.total_cmp(&b.started).then_with(|| a.dir.cmp(&b.dir)));
        out
    }

    /// Delete the oldest logs (never `keep`) until the rest total at most `limit`.
    fn prune(&self, limit: u64, keep: Option<&Path>) -> Vec<String> {
        let entries = self.entries();
        let mut total: u64 = entries.iter().map(|e| e.size).sum();
        let mut deleted = Vec::new();
        for e in entries {
            if total <= limit {
                break;
            }
            if Some(e.dir.as_path()) == keep {
                continue;
            }
            if fs::remove_dir_all(&e.dir).is_ok() {
                total -= e.size;
                deleted.push(e.dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
            }
        }
        deleted
    }

    fn write_meta(a: &Active, ended: Option<f64>) {
        let meta = json!({
            "name": a.name,
            "started": a.started_unix,
            "ended": ended,
            "frames": a.frames,
            "poses": a.poses,
            "bytes": a.bytes,
            "full": a.full,
        });
        let _ = fs::write(a.dir.join("meta.json"), meta.to_string());
    }

    /// `log.start`.
    pub fn start(&self, name: &str) -> Result<Value, String> {
        check_name(name)?;
        let mut active = self.active.lock().unwrap();
        if let Some(a) = active.as_ref() {
            return Err(format!("already recording {:?}: log.stop first", a.name));
        }
        fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let deleted = self.prune(self.total_cap.saturating_sub(self.per_log_cap), None);
        let now = unix_now();
        let mut dir = self.dir.join(format!("{name}-{}", stamp(now as u64)));
        let mut n = 1;
        while dir.exists() {
            // Two starts in one second: the second waits its turn by a name.
            n += 1;
            if n > 9 {
                return Err("a log of that name was just started".into());
            }
            dir = self.dir.join(format!("{name}-{}", stamp(now as u64 + n - 1)));
        }
        fs::create_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let open = |f: &str| File::create(dir.join(f)).map(|f| BufWriter::with_capacity(64 * 1024, f)).map_err(|e| format!("{f}: {e}"));
        let mut pose = open("pose.csv")?;
        let header = b"t,x,y,theta\n";
        pose.write_all(header).map_err(|e| e.to_string())?;
        let a = Active {
            name: name.to_string(),
            can: open("can.log")?,
            pose,
            dir: dir.clone(),
            started_unix: now,
            started: Instant::now(),
            last_flush: Instant::now(),
            bytes: header.len() as u64,
            frames: 0,
            poses: 0,
            full: false,
        };
        Self::write_meta(&a, None);
        *active = Some(a);
        Ok(json!({
            "name": name,
            "dir": dir.display().to_string(),
            "cap_bytes": self.per_log_cap,
            "deleted": deleted,
        }))
    }

    /// `log.stop`.
    pub fn stop(&self) -> Result<Value, String> {
        let mut active = self.active.lock().unwrap();
        let Some(mut a) = active.take() else { return Err("not recording".into()) };
        let flushed = a.can.flush().and(a.pose.flush());
        Self::write_meta(&a, Some(unix_now()));
        flushed.map_err(|e| format!("writing the log: {e}"))?;
        Ok(json!({
            "name": a.name,
            "dir": a.dir.display().to_string(),
            "bytes": dir_size(&a.dir),
            "duration_s": round(a.started.elapsed().as_secs_f64(), 3),
            "frames": a.frames,
            "poses": a.poses,
            "full": a.full,
        }))
    }

    /// `log.list`, oldest first.
    pub fn list(&self) -> Result<Value, String> {
        let (active_dir, active_s) = match self.active.lock().unwrap().as_ref() {
            Some(a) => (Some(a.dir.clone()), a.started.elapsed().as_secs_f64()),
            None => (None, 0.0),
        };
        let entries = self.entries();
        let total: u64 = entries.iter().map(|e| e.size).sum();
        let logs: Vec<Value> = entries
            .iter()
            .map(|e| {
                let recording = active_dir.as_deref() == Some(e.dir.as_path());
                let duration = if recording {
                    Some(active_s)
                } else {
                    e.meta["ended"].as_f64().map(|end| (end - e.started).max(0.0))
                };
                json!({
                    "name": e.meta["name"].as_str().map(str::to_string).unwrap_or_default(),
                    "dir": e.dir.file_name().unwrap_or_default().to_string_lossy(),
                    "bytes": e.size,
                    "started": round(e.started, 3),
                    "duration_s": duration.map(|d| round(d, 3)),
                    "frames": e.meta["frames"].as_u64(),
                    "full": e.meta["full"].as_bool().unwrap_or(false),
                    "recording": recording,
                })
            })
            .collect();
        Ok(json!({ "logs": logs, "total_bytes": total, "cap_bytes": self.total_cap, "path": self.dir.display().to_string() }))
    }

    fn write(&self, line: &str, can: bool) {
        let mut guard = self.active.lock().unwrap();
        let Some(a) = guard.as_mut() else { return };
        if a.full {
            return;
        }
        if a.bytes + line.len() as u64 + 1 > self.per_log_cap {
            a.full = true;
            let _ = a.can.flush().and(a.pose.flush());
            Self::write_meta(a, None);
            return;
        }
        let w = if can { &mut a.can } else { &mut a.pose };
        if writeln!(w, "{line}").is_err() {
            a.full = true; // a full card: stop rather than fail every frame
            return;
        }
        a.bytes += line.len() as u64 + 1;
        if can {
            a.frames += 1;
        } else {
            a.poses += 1;
        }
        if a.last_flush.elapsed().as_secs() >= 1 {
            a.last_flush = Instant::now();
            let _ = a.can.flush().and(a.pose.flush());
        }
    }

    /// One CAN frame, from the listener (nothing when not recording).
    pub fn can_frame(&self, ts_us: u64, iface: &str, frame: &CanFrame) {
        if self.active.lock().unwrap().is_none() {
            return;
        }
        self.write(&arc_can::candump::format(ts_us, iface, frame), true);
    }

    /// One fused pose (m, m, rad) at `unix_s`.
    pub fn pose(&self, unix_s: f64, x: f64, y: f64, theta: f64) {
        if self.active.lock().unwrap().is_none() {
            return;
        }
        self.write(&format!("{unix_s:.6},{x:.4},{y:.4},{theta:.5}"), false);
    }

    pub fn recording(&self) -> bool {
        self.active.lock().unwrap().is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("arc-jobs-log-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn stamps_are_utc_calendar_times() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_700_000_000), "20231114-221320");
        assert_eq!(stamp(951_782_400), "20000229-000000", "a leap day");
        assert!(is_log_dir("auto-1-20231114-221320"));
        assert!(!is_log_dir("20231114-221320"));
        assert!(!is_log_dir("bad name-20231114-221320"));
        assert!(!is_log_dir("x-2023111-221320x"));
    }

    #[test]
    fn names_are_checked() {
        assert!(check_name("match_12-b").is_ok());
        for bad in ["", "../x", "a b", "x/y", &"a".repeat(33)] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_log_records_frames_and_poses_and_is_listed() {
        let dir = temp("rec");
        let r = Recorder::new(&dir, DEFAULT_TOTAL_CAP, DEFAULT_PER_LOG_CAP);
        r.can_frame(1, "can0", &CanFrame::new(0x123, &[1])); // not recording: dropped
        let s = r.start("qual-7").unwrap();
        assert_eq!(s["name"], "qual-7");
        assert!(r.start("again").unwrap_err().starts_with("already recording \"qual-7\""));
        for i in 0..10 {
            r.can_frame(1_700_000_000_000_000 + i, "can0", &CanFrame::new(0x0205_0183, &[1, 2, 3]));
        }
        r.pose(1_700_000_000.5, 1.0, 2.0, 0.5);
        let l = r.list().unwrap();
        assert_eq!(l["logs"][0]["recording"], true);
        let stopped = r.stop().unwrap();
        assert_eq!((stopped["frames"].as_u64(), stopped["poses"].as_u64(), stopped["full"].as_bool()), (Some(10), Some(1), Some(false)));
        assert_eq!(r.stop().unwrap_err(), "not recording");
        let logdir = PathBuf::from(stopped["dir"].as_str().unwrap());
        let can = fs::read_to_string(logdir.join("can.log")).unwrap();
        assert_eq!(can.lines().count(), 10);
        let first = arc_can::candump::parse(can.lines().next().unwrap()).unwrap();
        assert_eq!((first.frame.id, first.iface.as_str()), (0x0205_0183, "can0"));
        assert_eq!(fs::read_to_string(logdir.join("pose.csv")).unwrap(), "t,x,y,theta\n1700000000.500000,1.0000,2.0000,0.50000\n");
        let l = r.list().unwrap();
        let e = &l["logs"][0];
        assert_eq!((e["name"].as_str(), e["frames"].as_u64(), e["recording"].as_bool()), (Some("qual-7"), Some(10), Some(false)));
        assert!(e["bytes"].as_u64().unwrap() > 200);
        assert!(e["duration_s"].as_f64().unwrap() >= 0.0);
        assert!(r.start("../etc").is_err());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn a_log_stops_at_its_cap_and_old_logs_make_room() {
        let dir = temp("cap");
        fs::create_dir_all(&dir).unwrap();
        // Three old logs of 400 KiB each, and something that is not ours.
        for (i, stamp) in ["20200101-000000", "20210101-000000", "20220101-000000"].iter().enumerate() {
            let d = dir.join(format!("old{i}-{stamp}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("can.log"), vec![b'x'; 400 * 1024]).unwrap();
            fs::write(d.join("meta.json"), json!({"name": format!("old{i}"), "started": 1.0e9 + i as f64, "ended": 1.0e9 + i as f64 + 60.0}).to_string()).unwrap();
        }
        fs::create_dir_all(dir.join("keep-me")).unwrap();
        fs::write(dir.join("keep-me/x"), vec![0u8; 1024]).unwrap();
        // 1 MiB in all, 256 KiB a log: the new one needs the two oldest gone.
        let r = Recorder::new(&dir, 1 << 20, 256 << 10);
        let s = r.start("new").unwrap();
        assert_eq!(s["deleted"], json!(["old0-20200101-000000", "old1-20210101-000000"]));
        assert!(dir.join("keep-me/x").exists(), "only our own logs are deleted");
        let frame = CanFrame::new_fd(0x0205_0183, &[0xAB; 64], true);
        for i in 0..10_000 {
            r.can_frame(i, "can0", &frame);
        }
        let stopped = r.stop().unwrap();
        assert_eq!(stopped["full"], true);
        assert!(stopped["bytes"].as_u64().unwrap() <= (256 << 10) + 1024, "the cap plus meta.json");
        let l = r.list().unwrap();
        assert!(l["total_bytes"].as_u64().unwrap() <= 1 << 20);
        assert_eq!(l["logs"].as_array().unwrap().len(), 2);
        assert_eq!(l["logs"][0]["duration_s"], 60.0);
        let _ = fs::remove_dir_all(dir);
    }
}
