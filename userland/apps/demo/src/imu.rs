//! The demo's IMU: a thread that reads the LSM6DS3TR-C through the `lsm6ds3`
//! crate and hands timed samples to the main loop over a channel.
//!
//! - It finds the accel/gyro pair by name and sets both to [`lsm6ds3::ODR_HZ`]
//!   (416 Hz), each device on its own; a rate that will not set is said once
//!   and is not fatal.
//! - It streams the chip's FIFO ([`lsm6ds3::Stream`]) when it can. Only one
//!   program can have the IIO buffer: while another has it (ghostd with
//!   `--imu`: EBUSY), it reads one-shot through sysfs instead and tries the
//!   stream again every [`STREAM_RETRY`].
//! - It gives the stream up when ghostd (re)starts, and leaves it alone for
//!   [`GHOST_GRACE`], so a ghostd configured with `--imu` gets the buffer.
//! - When the devices go away (the stream errors, one-shot reads say not
//!   found) it looks for them again every [`FIND_EVERY`].

use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, TrySendError};
use std::time::{Duration, Instant};

use imu_fusion::Sample;
use lsm6ds3::{Error, Lsm6ds3};

/// How long to leave the buffer alone after it was busy or stalled.
pub const STREAM_RETRY: Duration = Duration::from_secs(10);
/// How long to leave the buffer alone after ghostd (re)started.
pub const GHOST_GRACE: Duration = Duration::from_secs(15);
/// How often to look for a missing IMU.
pub const FIND_EVERY: Duration = Duration::from_secs(5);
/// A stream that yields nothing for this long at 416 Hz is stuck.
const STALL_AFTER: Duration = Duration::from_secs(2);
/// How often to read ghostd's pidfile.
const GHOST_CHECK_EVERY: Duration = Duration::from_millis(250);
/// One-shot reads: at most this often (each takes several ms by itself).
const ONESHOT_MIN_PERIOD: Duration = Duration::from_millis(5);

/// One sample and the time since the previous one, seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timed {
    pub dt: f64,
    pub sample: Sample,
    /// From this program's stream (it holds the IIO buffer), not a one-shot read.
    pub streamed: bool,
}

/// The step from the previous kernel timestamp to `t_ns`, seconds; the
/// nominal period when either is missing or the step makes no sense (the
/// first sample, a clock step, a gap after a stall).
pub fn step_s(prev_ns: Option<i64>, t_ns: Option<i64>, nominal: f64) -> f64 {
    match (prev_ns, t_ns) {
        (Some(p), Some(t)) if t > p && t - p < 500_000_000 => (t - p) as f64 / 1e9,
        _ => nominal,
    }
}

/// The mean of the samples since the last [`Mean::take`]: what the demo
/// publishes at 100 Hz from a 416 Hz stream (four or so samples each), so
/// every sample counts and the published value is less noisy than any one.
#[derive(Clone, Debug, Default)]
pub struct Mean {
    sum: [f64; 6],
    n: u32,
}

impl Mean {
    pub fn add(&mut self, s: &Sample) {
        let v = [s.lin_acc.x, s.lin_acc.y, s.lin_acc.z, s.ang_vel.x, s.ang_vel.y, s.ang_vel.z];
        for (acc, x) in self.sum.iter_mut().zip(v) {
            *acc += f64::from(x);
        }
        self.n += 1;
    }

    /// `[ax, ay, az, gx, gy, gz]` (m/s², rad/s) averaged, and the count; `None`
    /// when nothing came. Starts over.
    pub fn take(&mut self) -> Option<([f64; 6], u32)> {
        if self.n == 0 {
            return None;
        }
        let n = self.n;
        let out = self.sum.map(|s| s / f64::from(n));
        *self = Mean::default();
        Some((out, n))
    }
}

/// Shares the stream with programs that cannot read the IMU while this one
/// holds its buffer (telemetryd): the mean of the streamed samples, written
/// to [`lsm6ds3::latest::LATEST_PATH`] about ten times a second.
pub struct Share {
    path: PathBuf,
    proc_root: PathBuf,
    said: SayOnce,
}

impl Share {
    pub fn new(path: PathBuf, proc_root: PathBuf) -> Share {
        Share { path, proc_root, said: SayOnce::default() }
    }

    /// Write `v` (`[ax, ay, az, gx, gy, gz]`, as [`Mean::take`] gives it)
    /// stamped with the time since boot. A failure is said once.
    pub fn write(&mut self, v: [f64; 6]) {
        let Some(t_s) = lsm6ds3::latest::uptime_s(&self.proc_root) else {
            self.said.say(format!("cannot share the IMU: no {}/uptime", self.proc_root.display()));
            return;
        };
        let l = lsm6ds3::latest::Latest { t_s, accel: [v[0], v[1], v[2]], gyro: [v[3], v[4], v[5]], temp_c: None };
        match l.write(&self.path) {
            Ok(()) => self.said.say(format!("sharing the IMU stream at {}", self.path.display())),
            Err(e) => self.said.say(format!("cannot share the IMU at {} ({e})", self.path.display())),
        }
    }
}

/// When to try the stream: not before `not_before`, which a busy buffer, a
/// stall or ghostd starting pushes back. Pure, so it is tested.
#[derive(Clone, Debug)]
pub struct StreamGate {
    not_before: Instant,
    /// ghostd's process as last seen: `None` before the first look.
    ghost: Option<Option<u32>>,
}

impl StreamGate {
    pub fn new(now: Instant) -> StreamGate {
        StreamGate { not_before: now, ghost: None }
    }

    pub fn may_try(&self, now: Instant) -> bool {
        now >= self.not_before
    }

    /// The stream could not open or stopped: wait `for_` before the next try.
    pub fn back_off(&mut self, now: Instant, for_: Duration) {
        self.not_before = now + for_;
    }

    /// What ghostd's pidfile says now (`Some(pid)` of a live process). True
    /// when a ghostd started since the last look (not at the first look: a
    /// ghostd already running has had its chance at the buffer), and then
    /// the stream waits [`GHOST_GRACE`].
    pub fn ghost_seen(&mut self, now: Instant, pid: Option<u32>) -> bool {
        let started = matches!((self.ghost, pid), (Some(before), Some(p)) if before != Some(p));
        self.ghost = Some(pid);
        if started {
            self.back_off(now, GHOST_GRACE);
        }
        started
    }
}

/// The pid in `pidfile` when it names a live process under `proc_root`.
pub fn live_pid(pidfile: &Path, proc_root: &Path) -> Option<u32> {
    std::fs::read_to_string(pidfile)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|pid| *pid > 0 && proc_root.join(pid.to_string()).exists())
}

/// Says a line only when it differs from the last one said.
#[derive(Default)]
struct SayOnce(String);

impl SayOnce {
    fn say(&mut self, msg: String) {
        if msg != self.0 {
            eprintln!("catalyst-demo: {msg}");
            self.0 = msg;
        }
    }
}

/// Whether `every` has passed since `last` (or there was no `last`).
fn due(last: Option<Instant>, now: Instant, every: Duration) -> bool {
    match last {
        None => true,
        Some(t) => now.duration_since(t) >= every,
    }
}

/// Where the thread looks.
#[derive(Clone, Debug)]
pub struct Paths {
    pub sys: PathBuf,
    pub dev: PathBuf,
    pub proc_root: PathBuf,
    pub ghost_pidfile: PathBuf,
}

/// Finds the IMU and sets its rate; `None` (said once) when it is not there.
fn find(paths: &Paths, said: &mut SayOnce, said_odr: &mut SayOnce) -> Option<Lsm6ds3> {
    match Lsm6ds3::find(&paths.sys) {
        Ok(imu) => {
            said.say(format!("IMU {} / {}", imu.accel.node, imu.gyro.node));
            set_odr(&imu, said_odr);
            Some(imu)
        }
        Err(e) => {
            said.say(format!("{e}; looking again every {} s", FIND_EVERY.as_secs()));
            None
        }
    }
}

fn set_odr(imu: &Lsm6ds3, said_odr: &mut SayOnce) {
    let r = imu.set_odr(lsm6ds3::ODR_HZ);
    // Wider ranges than the driver's ±2 g / ±245 °/s, which a hand or a
    // robot's spin goes past (lsm6ds3::Lsm6ds3::set_ranges).
    let g = imu.set_ranges();
    let line = format!("IMU rate: {}; range: {}", r.describe(), g.describe_ranges());
    if r.ok() && g.ok() {
        said_odr.say(line);
    } else {
        said_odr.say(format!("{line} (not all set; not fatal)"));
    }
}

/// Runs forever (until the receiver goes away), sending samples on `tx`.
pub fn run(paths: Paths, tx: SyncSender<Timed>) {
    let nominal = 1.0 / lsm6ds3::ODR_HZ;
    let (mut said, mut said_odr, mut said_mode) = (SayOnce::default(), SayOnce::default(), SayOnce::default());
    let mut gate = StreamGate::new(Instant::now());
    let mut imu: Option<Lsm6ds3> = None;
    let mut stream: Option<stream::ImuStream> = None;
    let mut last_find: Option<Instant> = None;
    let mut last_ghost_check: Option<Instant> = None;
    let mut last_data = Instant::now();
    let mut prev_ns: Option<i64> = None;
    let mut last_oneshot: Option<Instant> = None;
    // false: the receiver is gone.
    let send = |t: Timed| !matches!(tx.try_send(t), Err(TrySendError::Disconnected(_)));

    loop {
        let now = Instant::now();
        if due(last_ghost_check, now, GHOST_CHECK_EVERY) {
            last_ghost_check = Some(now);
            if gate.ghost_seen(now, live_pid(&paths.ghost_pidfile, &paths.proc_root)) && stream.take().is_some() {
                said_mode.say(format!(
                    "ghostd started: leaving it the IMU buffer for {} s (one-shot reads meanwhile)",
                    GHOST_GRACE.as_secs()
                ));
            }
        }

        let Some(dev) = imu.as_ref() else {
            stream = None;
            if due(last_find, now, FIND_EVERY) {
                last_find = Some(now);
                imu = find(&paths, &mut said, &mut said_odr);
            }
            if imu.is_none() {
                std::thread::sleep(Duration::from_millis(250));
            }
            continue;
        };

        if stream.is_none() && gate.may_try(now) {
            // Set the rate again first: it may have failed while another
            // program had the buffer, and cannot be set once ours is enabled.
            set_odr(dev, &mut said_odr);
            match stream::ImuStream::open(dev, &paths.dev) {
                Ok(s) => {
                    said_mode.say(format!("IMU streaming from its FIFO at {} Hz", lsm6ds3::ODR_HZ));
                    stream = Some(s);
                    last_data = now;
                    prev_ns = None;
                }
                Err(e) => {
                    gate.back_off(now, STREAM_RETRY);
                    said_mode.say(format!(
                        "IMU stream unavailable ({e}); one-shot reads, trying the stream again every {} s",
                        STREAM_RETRY.as_secs()
                    ));
                }
            }
        }

        if let Some(s) = stream.as_mut() {
            match s.read(Duration::from_millis(50)) {
                Ok(batch) if batch.is_empty() => {
                    if last_data.elapsed() >= STALL_AFTER {
                        stream = None;
                        gate.back_off(Instant::now(), STREAM_RETRY);
                        said_mode.say(format!("IMU stream gave nothing for {} s; one-shot reads", STALL_AFTER.as_secs()));
                    }
                }
                Ok(batch) => {
                    last_data = Instant::now();
                    for t in batch {
                        let dt = step_s(prev_ns, t.t_ns, nominal);
                        prev_ns = t.t_ns.or(prev_ns);
                        if !send(Timed { dt, sample: t.sample, streamed: true }) {
                            return;
                        }
                    }
                }
                Err(e) => {
                    // The devices went away, or the driver failed: start over.
                    said_mode.say(format!("IMU stream stopped ({e}); looking for the IMU again"));
                    stream = None;
                    imu = None;
                    last_find = Some(Instant::now());
                }
            }
            continue;
        }

        // One-shot through sysfs.
        if let Some(t) = last_oneshot {
            if let Some(rest) = ONESHOT_MIN_PERIOD.checked_sub(t.elapsed()) {
                std::thread::sleep(rest);
            }
        }
        let t0 = Instant::now();
        let dt = last_oneshot.map_or(nominal, |t| t0.duration_since(t).as_secs_f64());
        match dev.sample() {
            Ok(sample) => {
                last_oneshot = Some(t0);
                if !send(Timed { dt, sample, streamed: false }) {
                    return;
                }
            }
            Err(Error::NotFound(m)) => {
                said_mode.say(format!("IMU gone ({m}); looking for it again"));
                imu = None;
                last_find = Some(Instant::now());
                last_oneshot = None;
            }
            Err(e) => {
                // Busy (another program streams it) or a driver error: wait a little.
                said_mode.say(format!("IMU one-shot read failed ({e}); retrying"));
                last_oneshot = None;
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod stream {
    pub use lsm6ds3::Stream as ImuStream;
}

#[cfg(not(target_os = "linux"))]
mod stream {
    //! No IIO buffer off Linux: the stream never opens, so reads are one-shot.
    use std::path::Path;
    use std::time::Duration;

    use lsm6ds3::{Error, Lsm6ds3, Result, TimedSample};

    pub struct ImuStream;

    impl ImuStream {
        pub fn open(_: &Lsm6ds3, _: &Path) -> Result<ImuStream> {
            Err(Error::NotFound("the IIO buffer needs Linux".into()))
        }

        pub fn read(&mut self, _: Duration) -> Result<Vec<TimedSample>> {
            Ok(Vec::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use imu_fusion::Vec3;

    #[test]
    fn steps_come_from_kernel_timestamps_or_the_nominal_period() {
        let nominal = 1.0 / 416.0;
        assert!((step_s(Some(1_000_000), Some(3_403_846), nominal) - 0.002403846).abs() < 1e-12);
        assert_eq!(step_s(None, Some(5), nominal), nominal, "the first sample");
        assert_eq!(step_s(Some(5), None, nominal), nominal, "no timestamp enabled");
        assert_eq!(step_s(Some(10), Some(10), nominal), nominal, "no time passed");
        assert_eq!(step_s(Some(10), Some(5), nominal), nominal, "the clock went back");
        assert_eq!(step_s(Some(0), Some(2_000_000_000), nominal), nominal, "a gap after a stall");
    }

    fn sample(a: f32, g: f32) -> Sample {
        Sample { lin_acc: Vec3::new(a, 0.0, 9.8), ang_vel: Vec3::new(0.0, 0.0, g) }
    }

    #[test]
    fn the_mean_is_of_the_samples_since_the_last_take() {
        let mut m = Mean::default();
        assert!(m.take().is_none());
        for (a, g) in [(1.0, 0.1), (2.0, 0.2), (3.0, 0.3), (6.0, 0.6)] {
            m.add(&sample(a, g));
        }
        let (v, n) = m.take().unwrap();
        assert_eq!(n, 4);
        assert!((v[0] - 3.0).abs() < 1e-6 && (v[2] - 9.8).abs() < 1e-6 && (v[5] - 0.3).abs() < 1e-6, "{v:?}");
        assert!(m.take().is_none(), "taking starts over");
        m.add(&sample(-1.0, 0.0));
        assert_eq!(m.take().unwrap().0[0], -1.0);
    }

    #[test]
    fn the_gate_backs_off_and_yields_to_a_ghostd_that_starts() {
        let t0 = Instant::now();
        let mut g = StreamGate::new(t0);
        assert!(g.may_try(t0));
        g.back_off(t0, STREAM_RETRY);
        assert!(!g.may_try(t0 + Duration::from_secs(9)));
        assert!(g.may_try(t0 + STREAM_RETRY));

        let t1 = t0 + Duration::from_secs(20);
        // A ghostd already running at the first look is not a start.
        assert!(!g.ghost_seen(t1, Some(100)));
        assert!(g.may_try(t1));
        assert!(!g.ghost_seen(t1, Some(100)), "the same process");
        // It stops: nothing to yield to. It comes back (a new pid): yield.
        assert!(!g.ghost_seen(t1, None));
        assert!(g.ghost_seen(t1, Some(101)));
        assert!(!g.may_try(t1 + Duration::from_secs(14)));
        assert!(g.may_try(t1 + GHOST_GRACE));
        // Restarted straight from one pid to another: also a start.
        assert!(g.ghost_seen(t1, Some(102)));

        // No ghostd at first, then one starts.
        let mut g = StreamGate::new(t0);
        assert!(!g.ghost_seen(t0, None));
        assert!(g.ghost_seen(t0, Some(7)));
        assert!(!g.may_try(t0));
    }

    #[test]
    fn the_shared_sample_is_stamped_with_the_time_since_boot() {
        let t = Tree::new("share");
        let path = t.0.join("run/catalyst/imu-latest");
        let mut share = Share::new(path.clone(), t.0.join("proc"));
        share.write([0.0; 6]);
        assert!(!path.exists(), "no uptime: nothing written");
        t.put("proc/uptime", "321.50 1.0\n");
        share.write([1.0, 2.0, 9.8, 0.1, 0.2, 0.3]);
        let l = lsm6ds3::latest::Latest::read(&path).unwrap();
        assert_eq!((l.t_s, l.accel, l.gyro, l.temp_c), (321.5, [1.0, 2.0, 9.8], [0.1, 0.2, 0.3], None));
        assert!(l.fresh(322.0));
    }

    /// A throwaway tree for the pidfile check.
    struct Tree(PathBuf);

    impl Tree {
        fn new(tag: &str) -> Tree {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = std::env::temp_dir().join(format!("catalyst-demo-{tag}-{}-{n}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Tree(p)
        }

        fn put(&self, rel: &str, text: &str) {
            let p = self.0.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_live_pid_is_one_whose_process_exists() {
        let t = Tree::new("pid");
        let pidfile = t.0.join("ghostd.pid");
        let proc_root = t.0.join("proc");
        std::fs::create_dir_all(proc_root.join("1234")).unwrap();
        assert_eq!(live_pid(&pidfile, &proc_root), None);
        std::fs::write(&pidfile, "1234\n").unwrap();
        assert_eq!(live_pid(&pidfile, &proc_root), Some(1234));
        std::fs::write(&pidfile, "999\n").unwrap();
        assert_eq!(live_pid(&pidfile, &proc_root), None, "stale");
        std::fs::write(&pidfile, "0").unwrap();
        assert_eq!(live_pid(&pidfile, &proc_root), None);
    }

    /// The board's pair as st_lsm6dsx makes it, at the driver's default rate,
    /// with no buffer (`/dev` empty): the thread sets the rate, cannot stream,
    /// and reads one-shot in SI units.
    #[test]
    fn without_a_buffer_it_sets_the_rate_and_reads_one_shot() {
        let t = Tree::new("oneshot");
        let avail = "12.500000 26.000000 52.000000 104.000000 208.000000 416.000000\n";
        for (node, name, kind, z) in
            [("iio:device1", "lsm6ds3tr-c_accel", "accel", "16393"), ("iio:device2", "lsm6ds3tr-c_gyro", "anglvel", "0")]
        {
            let d = format!("sys/bus/iio/devices/{node}");
            t.put(&format!("{d}/name"), &format!("{name}\n"));
            t.put(&format!("{d}/in_{kind}_x_raw"), "0\n");
            t.put(&format!("{d}/in_{kind}_y_raw"), "0\n");
            t.put(&format!("{d}/in_{kind}_z_raw"), z);
            t.put(&format!("{d}/in_{kind}_scale"), "0.000598\n");
            t.put(&format!("{d}/sampling_frequency"), "12.500000\n");
            t.put(&format!("{d}/sampling_frequency_available"), avail);
        }
        std::fs::create_dir_all(t.0.join("dev")).unwrap();
        let paths = Paths {
            sys: t.0.join("sys"),
            dev: t.0.join("dev"),
            proc_root: t.0.join("proc"),
            ghost_pidfile: t.0.join("ghostd.pid"),
        };
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        std::thread::spawn(move || run(paths, tx));
        let first = rx.recv_timeout(Duration::from_secs(10)).expect("a one-shot sample");
        assert!((first.sample.lin_acc.z - 9.803).abs() < 0.01, "{first:?}");
        assert!((first.dt - 1.0 / 416.0).abs() < 1e-9, "the first step is nominal");
        let second = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(second.dt >= ONESHOT_MIN_PERIOD.as_secs_f64() * 0.9, "{second:?}");
        let read = |rel: &str| std::fs::read_to_string(t.0.join(rel)).unwrap();
        assert_eq!(read("sys/bus/iio/devices/iio:device1/sampling_frequency"), "416.000000");
        assert_eq!(read("sys/bus/iio/devices/iio:device2/sampling_frequency"), "416.000000");
        drop(rx); // the thread ends on its next send
    }
}
