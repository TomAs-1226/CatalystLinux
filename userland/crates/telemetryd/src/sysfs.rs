//! The board's file-backed sources: the IMU through IIO sysfs, system load
//! from `/proc`, temperatures from `/sys/class/thermal`, and a few identity
//! files. This module is the I/O layer for those; every path is taken
//! relative to a `root` directory, so the tests build a fake tree in a
//! temporary directory, and the parsers are plain functions over file text.
//!
//! Units follow the IIO ABI (Documentation/ABI/testing/sysfs-bus-iio):
//! acceleration in m/s² and angular velocity in rad/s after
//! `(raw + offset) × scale`; temperature in milli-°C after the same.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::hardware::{ImuReader, ImuReading, SystemReader, SystemStats};

fn read_trim(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// A finite number from a sysfs file.
fn read_num(p: &Path) -> Option<f64> {
    read_trim(p)?.parse::<f64>().ok().filter(|v| v.is_finite())
}

const AXES: [&str; 3] = ["x", "y", "z"];

/// One three-axis IIO channel group (`accel` or `anglvel`) on one device.
#[derive(Debug, Clone)]
struct Channels {
    dev: PathBuf,
    kind: &'static str,
    scale: [f64; 3],
    offset: [f64; 3],
}

impl Channels {
    fn open(dev: &Path, kind: &'static str) -> Option<Channels> {
        let mut c = Channels { dev: dev.to_path_buf(), kind, scale: [0.0; 3], offset: [0.0; 3] };
        for a in AXES {
            if !c.dev.join(format!("in_{kind}_{a}_raw")).exists() {
                return None;
            }
        }
        c.load_scale()?;
        Some(c)
    }

    /// Per-axis `in_<kind>_<axis>_scale` or the shared `in_<kind>_scale`
    /// (a scale is required); offsets likewise, defaulting to 0.
    fn load_scale(&mut self) -> Option<()> {
        let k = self.kind;
        for (i, a) in AXES.iter().enumerate() {
            self.scale[i] = read_num(&self.dev.join(format!("in_{k}_{a}_scale")))
                .or_else(|| read_num(&self.dev.join(format!("in_{k}_scale"))))?;
            self.offset[i] = read_num(&self.dev.join(format!("in_{k}_{a}_offset")))
                .or_else(|| read_num(&self.dev.join(format!("in_{k}_offset"))))
                .unwrap_or(0.0);
        }
        Some(())
    }

    fn read(&self) -> Option<[f64; 3]> {
        let mut v = [0.0; 3];
        for (i, a) in AXES.iter().enumerate() {
            let raw = read_num(&self.dev.join(format!("in_{}_{a}_raw", self.kind)))?;
            v[i] = (raw + self.offset[i]) * self.scale[i];
        }
        Some(v)
    }
}

/// An IIO temperature channel on `dev`, °C: `in_temp_input` (milli-°C) or
/// `(in_temp_raw + in_temp_offset) × in_temp_scale` (milli-°C).
pub fn iio_temp_c(dev: &Path) -> Option<f64> {
    if let Some(v) = read_num(&dev.join("in_temp_input")) {
        return Some(v / 1000.0);
    }
    let raw = read_num(&dev.join("in_temp_raw"))?;
    let scale = read_num(&dev.join("in_temp_scale"))?;
    let offset = read_num(&dev.join("in_temp_offset")).unwrap_or(0.0);
    Some((raw + offset) * scale / 1000.0)
}

/// The device's `name` without the `_accel`/`_gyro` suffix st_lsm6dsx adds.
fn base_name(dev: &Path) -> String {
    let n = read_trim(&dev.join("name")).unwrap_or_default();
    n.strip_suffix("_accel").or_else(|| n.strip_suffix("_gyro")).unwrap_or(&n).to_string()
}

/// The IMU through IIO sysfs. st_lsm6dsx (the LSM6DS3TR-C's driver) makes
/// **two** IIO devices, `<part>_accel` and `<part>_gyro`; other drivers make
/// one with both. Scales are re-read every second, in case someone changes
/// the full-scale range.
///
/// Each sysfs `_raw` read is a one-shot conversion: st_lsm6dsx powers the
/// sensor up, waits one to a few output-data periods and reads one register,
/// so a full sample (six channels) costs six of those waits. At the driver's
/// default 12.5 Hz that is ~0.1 s per axis; [`IioImu::set_odr`] to 416 Hz
/// brings it to a few milliseconds. That is fine for a dashboard and is
/// reported as `imu.rate_hz`; telemetryd never takes the driver's buffer
/// (only one program can, and ghostd or catalyst-demo stream from it).
///
/// While another program has the buffer the driver refuses one-shot reads
/// (EBUSY). Then, and on any other failed read, the reading comes from the
/// sample catalyst-demo shares at `/run/catalyst/imu-latest`
/// (`lsm6ds3::latest`) when it is under a second old, counting each shared
/// sample once (so `imu.rate_hz` says how often it is updated, ~10 Hz).
#[derive(Debug)]
pub struct IioImu {
    accel: Channels,
    gyro: Channels,
    name: String,
    scales_read: Instant,
    /// The shared sample's file and the `/proc` its time is read against.
    latest: PathBuf,
    proc_root: PathBuf,
    /// The time of the last shared sample handed out.
    last_shared: Option<f64>,
    /// Whether the last reading came from the shared file (to say so once).
    shared: bool,
}

impl IioImu {
    /// Finds an accelerometer and a gyroscope under
    /// `<root>/sys/bus/iio/devices`, preferring two devices of the same part.
    pub fn discover(root: &Path) -> Option<IioImu> {
        IioImu::discover_devices(root).map(|imu| imu.sharing_under(root))
    }

    /// Where to look for the shared sample: `<root>/run/catalyst/imu-latest`,
    /// timed against `<root>/proc/uptime` (`/` on the board).
    pub fn sharing_under(mut self, root: &Path) -> IioImu {
        self.latest = root.join(lsm6ds3::latest::LATEST_PATH);
        self.proc_root = root.join("proc");
        self
    }

    fn discover_devices(root: &Path) -> Option<IioImu> {
        let mut devs: Vec<PathBuf> = fs::read_dir(root.join("sys/bus/iio/devices"))
            .ok()?
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        devs.sort();
        let accels: Vec<&PathBuf> = devs.iter().filter(|d| d.join("in_accel_x_raw").exists()).collect();
        let gyros: Vec<&PathBuf> = devs.iter().filter(|d| d.join("in_anglvel_x_raw").exists()).collect();
        for a in &accels {
            for g in &gyros {
                if base_name(a) == base_name(g) {
                    if let Some(imu) = IioImu::open(a, g) {
                        return Some(imu);
                    }
                }
            }
        }
        IioImu::open(accels.first()?, gyros.first()?)
    }

    /// One device directory holding both groups, or `accel_dev` and
    /// `gyro_dev` apart.
    pub fn open(accel_dev: &Path, gyro_dev: &Path) -> Option<IioImu> {
        Some(IioImu {
            accel: Channels::open(accel_dev, "accel")?,
            gyro: Channels::open(gyro_dev, "anglvel")?,
            name: base_name(accel_dev),
            scales_read: Instant::now(),
            latest: Path::new("/").join(lsm6ds3::latest::LATEST_PATH),
            proc_root: PathBuf::from("/proc"),
            last_shared: None,
            shared: false,
        })
    }

    /// Set each device's output data rate to the one it offers nearest `hz`
    /// (one device when it holds both groups). Returns `(device, rate or
    /// why not)` per device; a failure is not fatal: reads go on at the old rate.
    pub fn set_odr(&self, hz: f64) -> Vec<(String, Result<f64, String>)> {
        let mut dirs = vec![&self.accel.dev];
        if self.gyro.dev != self.accel.dev {
            dirs.push(&self.gyro.dev);
        }
        dirs.into_iter()
            .map(|d| {
                let dev = lsm6ds3::iio::IioDevice::at(d);
                let label = if dev.name.is_empty() { dev.node.clone() } else { dev.name.clone() };
                (label, dev.set_sampling_frequency_nearest(hz).map_err(|e| e.to_string()))
            })
            .collect()
    }

    /// Like [`discover`](Self::discover) when `dir` holds no accelerometer
    /// itself: `dir` may be a device (both groups) or a fake root.
    pub fn open_dir(dir: &Path) -> Option<IioImu> {
        IioImu::open(dir, dir).or_else(|| IioImu::discover(dir))
    }
}

impl IioImu {
    /// A one-shot read through sysfs.
    fn read_direct(&mut self) -> Option<ImuReading> {
        if self.scales_read.elapsed() >= Duration::from_secs(1) {
            self.scales_read = Instant::now();
            self.accel.load_scale()?;
            self.gyro.load_scale()?;
        }
        let accel = self.accel.read()?;
        let gyro = self.gyro.read()?;
        let temp_c = iio_temp_c(&self.accel.dev).or_else(|| iio_temp_c(&self.gyro.dev));
        Some(ImuReading { accel, gyro, temp_c, whoami: self.name.clone() })
    }

    /// The shared sample, if it is fresh and not handed out before.
    fn read_shared(&mut self) -> Option<ImuReading> {
        let l = lsm6ds3::latest::Latest::read(&self.latest)?;
        let now = lsm6ds3::latest::uptime_s(&self.proc_root)?;
        if !l.fresh(now) || self.last_shared == Some(l.t_s) {
            return None;
        }
        self.last_shared = Some(l.t_s);
        Some(ImuReading { accel: l.accel, gyro: l.gyro, temp_c: l.temp_c, whoami: self.name.clone() })
    }
}

impl ImuReader for IioImu {
    fn read(&mut self) -> Option<ImuReading> {
        if let Some(r) = self.read_direct() {
            if self.shared {
                eprintln!("telemetryd: reading the IMU directly again");
                self.shared = false;
            }
            return Some(r);
        }
        let r = self.read_shared()?;
        if !self.shared {
            eprintln!(
                "telemetryd: the IMU is busy (another program streams it): using the samples shared at {}",
                self.latest.display()
            );
            self.shared = true;
        }
        Some(r)
    }
}

// ---------------------------------------------------------------------------
// /proc and /sys/class/thermal
// ---------------------------------------------------------------------------

/// `(total, idle)` jiffies from the aggregate `cpu` line of `/proc/stat`.
/// Only the first eight fields count (user nice system idle iowait irq
/// softirq steal): guest time is already inside user/nice. Idle includes
/// iowait.
pub fn parse_cpu_times(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let nums: Vec<u64> = line.split_whitespace().skip(1).take(8).map(|n| n.parse().unwrap_or(0)).collect();
    if nums.len() < 5 {
        return None;
    }
    Some((nums.iter().sum(), nums[3] + nums[4]))
}

/// Busy share between two `/proc/stat` readings, percent.
pub fn cpu_pct(prev: (u64, u64), now: (u64, u64)) -> f64 {
    let total = now.0.saturating_sub(prev.0);
    let idle = now.1.saturating_sub(prev.1).min(total);
    if total == 0 {
        return 0.0;
    }
    100.0 * (total - idle) as f64 / total as f64
}

/// Memory in use, percent, from `/proc/meminfo` (`MemAvailable`, or free +
/// buffers + cached on kernels without it).
pub fn parse_mem_pct(meminfo: &str) -> Option<f64> {
    let (mut total, mut avail, mut free, mut buffers, mut cached) = (None, None, 0.0, 0.0, 0.0);
    for line in meminfo.lines() {
        let mut it = line.split_whitespace();
        let (Some(k), Some(v)) = (it.next(), it.next().and_then(|v| v.parse::<f64>().ok())) else { continue };
        match k {
            "MemTotal:" => total = Some(v),
            "MemAvailable:" => avail = Some(v),
            "MemFree:" => free = v,
            "Buffers:" => buffers = v,
            "Cached:" => cached = v,
            _ => {}
        }
    }
    let total = total.filter(|t| *t > 0.0)?;
    let available = avail.unwrap_or(free + buffers + cached);
    Some((100.0 * (total - available) / total).clamp(0.0, 100.0))
}

/// The 1-minute load average from `/proc/loadavg`.
pub fn parse_load1(loadavg: &str) -> Option<f64> {
    loadavg.split_whitespace().next()?.parse().ok()
}

/// The hottest `thermal_zone*/temp`, °C.
pub fn max_thermal_c(root: &Path) -> Option<f64> {
    fs::read_dir(root.join("sys/class/thermal"))
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
        .filter_map(|e| read_num(&e.path().join("temp")))
        .map(|mc| mc / 1000.0)
        .reduce(f64::max)
}

/// [`SystemReader`] over `/proc` and `/sys/class/thermal` under `root`.
/// Values it cannot read are NaN, which the JSON carries as `null`.
#[derive(Debug)]
pub struct ProcSystem {
    root: PathBuf,
    prev_cpu: Option<(u64, u64)>,
}

impl ProcSystem {
    pub fn new(root: &Path) -> ProcSystem {
        ProcSystem { root: root.to_path_buf(), prev_cpu: None }
    }

    fn text(&self, rel: &str) -> Option<String> {
        fs::read_to_string(self.root.join(rel)).ok()
    }
}

impl SystemReader for ProcSystem {
    fn read(&mut self) -> SystemStats {
        let now = self.text("proc/stat").as_deref().and_then(parse_cpu_times);
        let cpu = match (self.prev_cpu, now) {
            (Some(p), Some(n)) => cpu_pct(p, n),
            _ => f64::NAN, // the first reading has nothing to compare with
        };
        if now.is_some() {
            self.prev_cpu = now;
        }
        SystemStats {
            cpu_pct: cpu,
            mem_pct: self.text("proc/meminfo").as_deref().and_then(parse_mem_pct).unwrap_or(f64::NAN),
            temp_c: max_thermal_c(&self.root).unwrap_or(f64::NAN),
            load1: self.text("proc/loadavg").as_deref().and_then(parse_load1).unwrap_or(f64::NAN),
        }
    }
}

// ---------------------------------------------------------------------------
// Identity
// ---------------------------------------------------------------------------

/// Whether the M0's firmware has answered: an rpmsg endpoint `/dev/rpmsgN`
/// exists. (`/dev/rpmsg_ctrlN` alone does not count: it can exist with no
/// firmware at all.) Never loads, starts or probes anything.
pub fn m0_present(root: &Path) -> bool {
    let Ok(dir) = fs::read_dir(root.join("dev")) else { return false };
    dir.filter_map(|e| e.ok()).any(|e| {
        let n = e.file_name();
        let n = n.to_string_lossy();
        n.strip_prefix("rpmsg").is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// Whether `/proc/cpuinfo` lists the `neon` feature.
pub fn cpu_has_neon(root: &Path) -> bool {
    fs::read_to_string(root.join("proc/cpuinfo")).is_ok_and(|s| {
        s.lines()
            .filter(|l| l.starts_with("Features"))
            .any(|l| l.split_whitespace().any(|w| w == "neon"))
    })
}

/// The OS version from `/etc/catalyst/version` (`version=…`), or `"unknown"`.
pub fn os_version(root: &Path) -> String {
    fs::read_to_string(root.join("etc/catalyst/version"))
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("version=").map(|v| v.trim().to_string())))
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

/// The host name (`/proc/sys/kernel/hostname`, then `/etc/hostname`).
pub fn hostname(root: &Path) -> String {
    read_trim(&root.join("proc/sys/kernel/hostname"))
        .or_else(|| read_trim(&root.join("etc/hostname")))
        .filter(|h| !h.is_empty())
        .unwrap_or_else(|| "catalyst-arc".into())
}

/// Seconds since boot, from `/proc/uptime`.
pub fn uptime_s(root: &Path) -> f64 {
    fs::read_to_string(root.join("proc/uptime"))
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse().ok())
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A throwaway directory tree under the system temp dir.
    struct Tree(PathBuf);

    impl Tree {
        fn new(tag: &str) -> Tree {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("telemetryd-{tag}-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tree(p)
        }
        fn put(&self, rel: &str, text: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// st_lsm6dsx's layout: accel and gyro are separate IIO devices.
    fn lsm6dsx(t: &Tree) {
        let a = "sys/bus/iio/devices/iio:device0";
        let g = "sys/bus/iio/devices/iio:device1";
        t.put(&format!("{a}/name"), "lsm6ds3tr-c_accel\n");
        t.put(&format!("{g}/name"), "lsm6ds3tr-c_gyro\n");
        // ±2 g: 0.061 mg/LSB = 0.000598 m/s²/LSB; ±250 dps: 8.75 mdps/LSB.
        t.put(&format!("{a}/in_accel_scale"), "0.000598\n");
        t.put(&format!("{g}/in_anglvel_scale"), "0.000152716\n");
        for (ax, v) in [("x", "0"), ("y", "-100"), ("z", "16384")] {
            t.put(&format!("{a}/in_accel_{ax}_raw"), v);
            t.put(&format!("{g}/in_anglvel_{ax}_raw"), "1000");
        }
    }

    #[test]
    fn st_lsm6dsx_split_devices_are_paired_and_scaled() {
        let t = Tree::new("lsm6");
        lsm6dsx(&t);
        // An unrelated IIO device (an ADC) must not be picked.
        t.put("sys/bus/iio/devices/iio:device2/name", "saradc");
        t.put("sys/bus/iio/devices/iio:device2/in_voltage0_raw", "12");
        let mut imu = IioImu::discover(&t.0).expect("found");
        let r = imu.read().expect("read");
        assert_eq!(r.whoami, "lsm6ds3tr-c");
        assert!((r.accel[2] - 16384.0 * 0.000598).abs() < 1e-9, "{:?}", r.accel); // ≈ 9.80 m/s²
        assert!((r.accel[1] + 0.0598).abs() < 1e-9);
        assert!((r.gyro[0] - 0.152716).abs() < 1e-9); // rad/s
        assert_eq!(r.temp_c, None, "st_lsm6dsx has no temperature channel here");
    }

    #[test]
    fn the_odr_is_set_on_each_device_and_a_failure_is_reported() {
        let t = Tree::new("odr");
        lsm6dsx(&t);
        let avail = "12.500000 26.000000 52.000000 104.000000 208.000000 416.000000\n";
        t.put("sys/bus/iio/devices/iio:device0/sampling_frequency_available", avail);
        t.put("sys/bus/iio/devices/iio:device0/sampling_frequency", "12.500000\n");
        t.put("sys/bus/iio/devices/iio:device1/sampling_frequency", "12.500000\n");
        let imu = IioImu::discover(&t.0).unwrap();
        let r = imu.set_odr(lsm6ds3::ODR_HZ);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0], ("lsm6ds3tr-c_accel".to_string(), Ok(416.0)));
        // The gyro lists no rates: it says so, and the accel is set anyway.
        assert_eq!(r[1].0, "lsm6ds3tr-c_gyro");
        assert!(r[1].1.as_ref().is_err_and(|e| e.contains("sampling_frequency_available")), "{r:?}");
        let read = |rel: &str| fs::read_to_string(t.0.join(rel)).unwrap();
        assert_eq!(read("sys/bus/iio/devices/iio:device0/sampling_frequency"), "416.000000");
        assert_eq!(read("sys/bus/iio/devices/iio:device1/sampling_frequency"), "12.500000\n");
    }

    #[test]
    fn one_device_with_both_groups_is_set_once() {
        let t = Tree::new("odr1");
        let d = "sys/bus/iio/devices/iio:device0";
        t.put(&format!("{d}/name"), "mpu6050");
        for ax in ["x", "y", "z"] {
            t.put(&format!("{d}/in_accel_{ax}_raw"), "1");
            t.put(&format!("{d}/in_anglvel_{ax}_raw"), "1");
        }
        t.put(&format!("{d}/in_accel_scale"), "1");
        t.put(&format!("{d}/in_anglvel_scale"), "1");
        t.put(&format!("{d}/sampling_frequency_available"), "50 100 500");
        let imu = IioImu::discover(&t.0).unwrap();
        assert_eq!(imu.set_odr(416.0), vec![("mpu6050".to_string(), Ok(500.0))]);
    }

    #[test]
    fn a_busy_imu_reads_the_shared_sample_while_it_is_fresh() {
        let t = Tree::new("shared");
        lsm6dsx(&t);
        let mut imu = IioImu::discover(&t.0).unwrap();
        assert!(imu.read().is_some_and(|r| r.accel[1] < 0.0), "direct while it answers");
        // The buffer is taken: one-shot reads fail.
        t.put("sys/bus/iio/devices/iio:device0/in_accel_x_raw", "EBUSY");
        assert_eq!(imu.read(), None, "nothing shared yet");
        t.put("proc/uptime", "100.40 1\n");
        t.put(lsm6ds3::latest::LATEST_PATH, "t=100.000\naccel=0.5 0 9.8\ngyro=0 0 0.25\ntemp=33\n");
        let r = imu.read().expect("the shared sample");
        assert_eq!((r.accel, r.gyro, r.temp_c), ([0.5, 0.0, 9.8], [0.0, 0.0, 0.25], Some(33.0)));
        assert_eq!(r.whoami, "lsm6ds3tr-c");
        assert_eq!(imu.read(), None, "the same sample is counted once");
        t.put(lsm6ds3::latest::LATEST_PATH, "t=100.300\naccel=0.6 0 9.8\ngyro=0 0 0\n");
        assert_eq!(imu.read().unwrap().accel[0], 0.6);
        // A second later the sharer has stopped: stale, nothing.
        t.put(lsm6ds3::latest::LATEST_PATH, "t=100.350\naccel=0.7 0 9.8\ngyro=0 0 0\n");
        t.put("proc/uptime", "101.50 1\n");
        assert_eq!(imu.read(), None);
        // The buffer is free again: direct reads win over a fresh shared sample.
        t.put("proc/uptime", "100.40 1\n");
        t.put("sys/bus/iio/devices/iio:device0/in_accel_x_raw", "0");
        assert_eq!(imu.read().unwrap().accel[0], 0.0);
    }

    #[test]
    fn per_axis_scale_offset_and_temperature() {
        let t = Tree::new("axis");
        let d = "sys/bus/iio/devices/iio:device0";
        t.put(&format!("{d}/name"), "mpu6050");
        for ax in ["x", "y", "z"] {
            t.put(&format!("{d}/in_accel_{ax}_raw"), "10");
            t.put(&format!("{d}/in_anglvel_{ax}_raw"), "-4");
        }
        t.put(&format!("{d}/in_accel_scale"), "0.5");
        t.put(&format!("{d}/in_accel_z_scale"), "2.0");
        t.put(&format!("{d}/in_accel_offset"), "1");
        t.put(&format!("{d}/in_anglvel_scale"), "0.25");
        t.put(&format!("{d}/in_temp_raw"), "100");
        t.put(&format!("{d}/in_temp_offset"), "12420");
        t.put(&format!("{d}/in_temp_scale"), "2.941");
        let mut imu = IioImu::open_dir(&t.0.join(d)).expect("one device with both");
        let r = imu.read().unwrap();
        assert_eq!(r.accel, [5.5, 5.5, 22.0]);
        assert_eq!(r.gyro, [-1.0, -1.0, -1.0]);
        let want = (100.0 + 12420.0) * 2.941 / 1000.0;
        assert!((r.temp_c.unwrap() - want).abs() < 1e-9);
    }

    #[test]
    fn missing_scale_or_unreadable_raw_is_absent_not_garbage() {
        let t = Tree::new("noscale");
        let d = "sys/bus/iio/devices/iio:device0";
        for ax in ["x", "y", "z"] {
            t.put(&format!("{d}/in_accel_{ax}_raw"), "1");
            t.put(&format!("{d}/in_anglvel_{ax}_raw"), "1");
        }
        assert!(IioImu::discover(&t.0).is_none(), "no scale: refuse rather than report raw counts");
        t.put(&format!("{d}/in_accel_scale"), "1");
        t.put(&format!("{d}/in_anglvel_scale"), "1");
        let mut imu = IioImu::discover(&t.0).unwrap();
        t.put(&format!("{d}/in_anglvel_y_raw"), "EBUSY");
        assert_eq!(imu.read(), None);
        assert!(IioImu::discover(&t.0.join("nowhere")).is_none());
    }

    #[test]
    fn proc_parsers() {
        let stat = "cpu  100 0 50 800 50 0 0 0 30 0\ncpu0 1 2 3 4 5\n";
        assert_eq!(parse_cpu_times(stat), Some((1000, 850)));
        assert_eq!(cpu_pct((1000, 850), (1100, 900)), 50.0);
        assert_eq!(cpu_pct((1000, 850), (1000, 850)), 0.0);
        assert_eq!(cpu_pct((1100, 900), (1000, 850)), 0.0, "counter went back: no panic, no nonsense");
        assert_eq!(parse_cpu_times("intr 1 2"), None);

        let mem = "MemTotal:  100000 kB\nMemFree: 10000 kB\nMemAvailable:  60000 kB\nBuffers: 1 kB\n";
        assert_eq!(parse_mem_pct(mem), Some(40.0));
        let old = "MemTotal: 1000 kB\nMemFree: 100 kB\nBuffers: 100 kB\nCached: 300 kB\n";
        assert_eq!(parse_mem_pct(old), Some(50.0));
        assert_eq!(parse_mem_pct(""), None);
        assert_eq!(parse_load1("0.42 0.30 0.20 1/80 123\n"), Some(0.42));
    }

    #[test]
    fn system_reader_reports_nan_for_what_it_cannot_read() {
        let t = Tree::new("sys");
        t.put("proc/stat", "cpu  100 0 50 800 50 0 0 0\n");
        t.put("proc/loadavg", "1.5 1 1 1/1 1\n");
        t.put("sys/class/thermal/thermal_zone0/temp", "45200\n");
        t.put("sys/class/thermal/thermal_zone1/temp", "51000\n");
        t.put("sys/class/thermal/cooling_device0/temp", "99000\n");
        let mut s = ProcSystem::new(&t.0);
        let first = s.read();
        assert!(first.cpu_pct.is_nan(), "first reading has no interval");
        assert!(first.mem_pct.is_nan());
        assert_eq!(first.temp_c, 51.0);
        assert_eq!(first.load1, 1.5);
        t.put("proc/stat", "cpu  200 0 50 850 50 0 0 0\n");
        assert!((s.read().cpu_pct - 100.0 * 100.0 / 150.0).abs() < 1e-9);
    }

    #[test]
    fn identity_files() {
        let t = Tree::new("id");
        assert!(!m0_present(&t.0));
        t.put("dev/rpmsg_ctrl0", "");
        assert!(!m0_present(&t.0), "the control device alone is not an answering M0");
        t.put("dev/rpmsg0", "");
        assert!(m0_present(&t.0));

        t.put("proc/cpuinfo", "processor : 0\nFeatures : half thumb fastmult vfp edsp neon vfpv3 tls vfpv4 idiva idivt\n");
        assert!(cpu_has_neon(&t.0));
        t.put("proc/cpuinfo", "Features : half thumb neonx\n");
        assert!(!cpu_has_neon(&t.0));

        assert_eq!(os_version(&t.0), "unknown");
        t.put("etc/catalyst/version", "board=catalyst-arc\nversion=1.7.0\n");
        assert_eq!(os_version(&t.0), "1.7.0");
        t.put("etc/hostname", "arc-5805\n");
        assert_eq!(hostname(&t.0), "arc-5805");
        t.put("proc/uptime", "1234.56 99.0\n");
        assert_eq!(uptime_s(&t.0), 1234.56);
    }
}
