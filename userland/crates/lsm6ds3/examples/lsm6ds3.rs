//! Print the board IMU's readings, or check its who-am-i.
//!
//! ```text
//! lsm6ds3 whoami                      # did the driver bind (WHO_AM_I = 0x6A)?
//! lsm6ds3 read [MOUNT]                # one sysfs reading, e.g. MOUNT = -y,x,z
//! lsm6ds3 stream [HZ] [SECONDS]       # the FIFO, robot frame, identity mount
//! lsm6ds3 spidev /dev/spidev1.0       # raw WHO_AM_I; only after rebinding
//!                                     # spi1.0 to spidev (see the crate docs)
//! ```

use std::path::Path;
use std::process::ExitCode;

use lsm6ds3::{whoami, Lsm6ds3, Mount, WhoAmI, DEV_ROOT, SYS_ROOT};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sys = Path::new(SYS_ROOT);
    let result = match args.first().map(String::as_str) {
        Some("whoami") => {
            match whoami::check(sys) {
                WhoAmI::Verified { part } => println!("{part}: WHO_AM_I passed (the driver bound)"),
                WhoAmI::NotVerified(d) => println!("not verified: {}", d.explain()),
            }
            Ok(())
        }
        Some("read") => read(sys, args.get(1).map(String::as_str)),
        Some("stream") => stream(sys, &args[1..]),
        Some("spidev") => spidev(sys, args.get(1).map(String::as_str)),
        _ => {
            eprintln!("usage: lsm6ds3 whoami | read [MOUNT] | stream [HZ] [SECONDS] | spidev /dev/spidevB.C");
            return ExitCode::FAILURE;
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("lsm6ds3: {e}");
            ExitCode::FAILURE
        }
    }
}

fn read(sys: &Path, mount: Option<&str>) -> lsm6ds3::Result<()> {
    let mount = mount.map(Mount::parse).transpose()?.unwrap_or_default();
    let imu = Lsm6ds3::find(sys)?.with_mount(mount);
    let r = imu.read_oneshot()?;
    let s = r.to_sample(&imu.mount);
    println!("chip  accel m/s² {:?}  gyro rad/s {:?}  temp °C {:?}", r.accel, r.gyro, r.temp_c);
    println!("robot ({mount}) accel {:?}  gyro {:?}", s.lin_acc, s.ang_vel);
    Ok(())
}

#[cfg(target_os = "linux")]
fn stream(sys: &Path, args: &[String]) -> lsm6ds3::Result<()> {
    let hz: f64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(104.0);
    let secs: f64 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(2.0);
    let imu = Lsm6ds3::find(sys)?;
    println!("rate {:?} Hz", imu.set_sampling_frequency(hz)?);
    let mut s = lsm6ds3::Stream::open(&imu, Path::new(DEV_ROOT))?;
    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(secs);
    let mut n = 0;
    while std::time::Instant::now() < end {
        for t in s.read(std::time::Duration::from_millis(100))? {
            n += 1;
            if n % 25 == 1 {
                println!("t={:?} accel {:?} gyro {:?}", t.t_ns, t.sample.lin_acc, t.sample.ang_vel);
            }
        }
    }
    println!("{n} samples in {secs} s");
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn stream(_: &Path, _: &[String]) -> lsm6ds3::Result<()> {
    Err(lsm6ds3::Error::NotFound("streaming needs Linux".into()))
}

#[cfg(target_os = "linux")]
fn spidev(sys: &Path, dev: Option<&str>) -> lsm6ds3::Result<()> {
    let dev = Path::new(dev.unwrap_or("/dev/spidev1.0"));
    let v = lsm6ds3::spidev::who_am_i(sys, dev)?;
    println!("WHO_AM_I = 0x{v:02X}");
    whoami::expect_lsm6ds3tr_c(v)
}

#[cfg(not(target_os = "linux"))]
fn spidev(_: &Path, _: Option<&str>) -> lsm6ds3::Result<()> {
    Err(lsm6ds3::Error::NotFound("spidev needs Linux".into()))
}
