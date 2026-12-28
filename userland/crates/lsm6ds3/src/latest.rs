//! The latest IMU sample, shared through a small file.
//!
//! Only one program can have the IIO buffer, and while it does the driver
//! refuses everyone's sysfs one-shot reads. So the program streaming the IMU
//! (catalyst-demo) writes its latest sample about ten times a second to
//! [`LATEST_PATH`], and a program that only needs a dashboard value
//! (telemetryd) reads it when its own one-shot read fails.
//!
//! The file is a few `key=value` lines:
//!
//! ```text
//! t=1234.56            seconds since boot (/proc/uptime: CLOCK_BOOTTIME)
//! accel=0 -0.06 9.8    m/s²
//! gyro=0 0 0.01        rad/s
//! temp=31.5            °C, only when known
//! ```
//!
//! The time is since boot, not wall-clock time, so ntpd stepping the clock
//! cannot make a stale sample look fresh or a fresh one stale; and it comes
//! from `/proc/uptime`, which writer and reader both read the same way.
//! The file is written to a temporary name in the same directory and
//! renamed over the old one, so a reader never sees half of it.

use std::io;
use std::path::{Path, PathBuf};

use crate::scale::parse_number;

/// Where the streaming program writes its latest sample, below `/`.
pub const LATEST_PATH: &str = "run/catalyst/imu-latest";

/// How old a shared sample may be and still count, seconds.
pub const FRESH_S: f64 = 1.0;

/// One shared sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Latest {
    /// Seconds since boot ([`uptime_s`]) when it was written.
    pub t_s: f64,
    /// m/s².
    pub accel: [f64; 3],
    /// rad/s.
    pub gyro: [f64; 3],
    /// °C, when known.
    pub temp_c: Option<f64>,
}

fn three(text: &str) -> Option<[f64; 3]> {
    let mut it = text.split_whitespace().map(parse_number);
    let v = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(v)
}

impl Latest {
    /// The file's text.
    pub fn to_text(&self) -> String {
        let [ax, ay, az] = self.accel;
        let [gx, gy, gz] = self.gyro;
        let mut s = format!("t={:.3}\naccel={ax} {ay} {az}\ngyro={gx} {gy} {gz}\n", self.t_s);
        if let Some(t) = self.temp_c {
            s.push_str(&format!("temp={t}\n"));
        }
        s
    }

    /// Parse the file's text; `None` when a required line is missing or bad.
    pub fn parse(text: &str) -> Option<Latest> {
        let (mut t_s, mut accel, mut gyro, mut temp_c) = (None, None, None, None);
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k.trim() {
                "t" => t_s = parse_number(v),
                "accel" => accel = three(v),
                "gyro" => gyro = three(v),
                "temp" => temp_c = parse_number(v),
                _ => {}
            }
        }
        Some(Latest { t_s: t_s?, accel: accel?, gyro: gyro?, temp_c })
    }

    /// Whether it was written less than [`FRESH_S`] before `now_s` (seconds
    /// since boot). A time slightly ahead of `now_s` counts (both sides read
    /// a clock with 10 ms steps); one far ahead (from before a reboot) does not.
    pub fn fresh(&self, now_s: f64) -> bool {
        let age = now_s - self.t_s;
        (-0.05..FRESH_S).contains(&age)
    }

    /// Write it to `path`: to a temporary file in the same directory (made
    /// if missing), then renamed over `path`.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        let dir = path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir)?;
        let mut tmp: PathBuf = path.to_path_buf();
        tmp.set_file_name(format!(
            ".{}.tmp",
            path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
        ));
        std::fs::write(&tmp, self.to_text())?;
        std::fs::rename(&tmp, path)
    }

    /// Read `path`; `None` when it is missing or unreadable.
    pub fn read(path: &Path) -> Option<Latest> {
        Latest::parse(&std::fs::read_to_string(path).ok()?)
    }
}

/// Seconds since boot, from `<proc_root>/uptime` (`/proc`).
pub fn uptime_s(proc_root: &Path) -> Option<f64> {
    let text = std::fs::read_to_string(proc_root.join("uptime")).ok()?;
    parse_number(text.split_whitespace().next()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iio::fake::FakeRoot;

    fn sample(t_s: f64, temp_c: Option<f64>) -> Latest {
        Latest { t_s, accel: [0.0, -0.0598, 9.803], gyro: [0.0, 0.0, 1.25], temp_c }
    }

    #[test]
    fn the_text_round_trips() {
        for l in [sample(1234.56, None), sample(5.0, Some(31.5))] {
            assert_eq!(Latest::parse(&l.to_text()), Some(l), "{}", l.to_text());
        }
        assert!(!sample(1.0, None).to_text().contains("temp"));
    }

    #[test]
    fn a_missing_or_bad_line_is_no_sample() {
        assert!(Latest::parse("").is_none());
        assert!(Latest::parse("t=1\naccel=1 2 3\n").is_none(), "no gyro");
        assert!(Latest::parse("t=1\naccel=1 2\ngyro=1 2 3\n").is_none(), "two axes");
        assert!(Latest::parse("t=1\naccel=1 2 3 4\ngyro=1 2 3\n").is_none(), "four axes");
        assert!(Latest::parse("t=x\naccel=1 2 3\ngyro=1 2 3\n").is_none());
        let l = Latest::parse("junk\nt=2\naccel=1 2 3\ngyro=4 5 6\nother=1\n").unwrap();
        assert_eq!((l.t_s, l.gyro[2], l.temp_c), (2.0, 6.0, None));
    }

    #[test]
    fn freshness_is_by_time_since_boot() {
        let l = sample(100.0, None);
        assert!(l.fresh(100.0));
        assert!(l.fresh(100.99));
        assert!(!l.fresh(101.0), "one second old");
        assert!(l.fresh(99.98), "a clock step's worth ahead");
        assert!(!l.fresh(50.0), "from before a reboot");
    }

    #[test]
    fn written_by_rename_and_read_back() {
        let f = FakeRoot::new();
        let path = f.path(LATEST_PATH);
        let l = sample(7.25, Some(30.0));
        l.write(&path).unwrap();
        assert_eq!(Latest::read(&path), Some(l));
        // Overwritten in place; no temporary file left behind.
        sample(8.0, None).write(&path).unwrap();
        assert_eq!(Latest::read(&path).unwrap().t_s, 8.0);
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["imu-latest".to_string()]);
        assert!(Latest::read(&f.path("run/nothing")).is_none());
    }

    #[test]
    fn uptime_is_the_first_number() {
        let f = FakeRoot::new();
        assert_eq!(uptime_s(&f.path("proc")), None);
        f.files(&[("proc/uptime", "1234.56 4321.00\n")]);
        assert_eq!(uptime_s(&f.path("proc")), Some(1234.56));
    }
}
