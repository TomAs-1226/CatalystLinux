//! # lsm6ds3
//!
//! The Catalyst Arc's IMU, an ST LSM6DS3TR-C on SPI1, through the kernel's
//! st_lsm6dsx IIO driver. The driver makes two IIO devices,
//! `lsm6ds3tr-c_accel` and `lsm6ds3tr-c_gyro`; they are found by their
//! `name` file, never by `iio:deviceN` number (the order changes with probe
//! order and with the ADC's driver).
//!
//! - [`Lsm6ds3::find`] finds the pair; [`Lsm6ds3::read_oneshot`] reads one
//!   [`Reading`] through sysfs (`(raw + offset) * scale` into m/s² and
//!   rad/s — slow on this driver, see there); [`Lsm6ds3::set_odr`] sets the
//!   output data rate of each device to the nearest it offers ([`ODR_HZ`]).
//! - [`Stream`] (Linux) reads the chip's FIFO through `/dev/iio:deviceN`:
//!   the way to read it continuously.
//! - [`Mount`] rotates the chip's axes into the robot frame (x forward,
//!   y left, z up), and [`Reading::to_sample`] / the stream produce
//!   [`imu_fusion::Sample`], which `sensor_merge::Obs::Imu` takes as is.
//! - [`latest`]: the streaming program's latest sample in a small file
//!   (`/run/catalyst/imu-latest`), for programs that cannot read the IMU
//!   while the buffer is taken.
//! - [`whoami::check`] says whether the chip passed WHO_AM_I (the driver
//!   binds only on 0x6A) and, if not, how far the chain got;
//!   [`spidev`] reads the register raw for diagnosis — never while the
//!   kernel driver owns the device.
//!
//! Parsing and scaling are pure functions, tested against made-up sysfs
//! trees in a temporary directory; the hardware access is the thin rest.

mod error;
pub mod buffer;
pub mod iio;
pub mod imu;
pub mod latest;
pub mod mount;
pub mod scale;
pub mod spidev;
pub mod whoami;

pub use buffer::{Pairer, ScanLayout, ScanType, TimedSample};
#[cfg(target_os = "linux")]
pub use buffer::Stream;
pub use error::{Error, Result};
pub use imu::{Lsm6ds3, OdrReport, Reading, PART};
pub use mount::Mount;
pub use whoami::{Diagnosis, WhoAmI, WHO_AM_I_LSM6DS3TR_C, WHO_AM_I_REG};

/// The board's sysfs and device roots, for callers that do not override them.
pub const SYS_ROOT: &str = "/sys";
pub const DEV_ROOT: &str = "/dev";

/// The output data rate the Arc's services run the IMU at, Hz: the fastest
/// st_lsm6dsx offers for this part. The driver's default after probe is its
/// slowest (12.5 Hz), and a sysfs one-shot read waits on the order of a sample
/// period, so the default makes both the stream and one-shot reads slow.
pub const ODR_HZ: f64 = 416.0;

/// The accelerometer range the Arc's services ask for, m/s²: ±8 g. The
/// driver's default ±2 g clips when a robot is hit or a board set down.
pub const ACCEL_RANGE_MPS2: f64 = 8.0 * 9.80665;

/// The gyro range the Arc's services ask for, rad/s: ±1000 °/s. The
/// driver's default ±245 °/s clips on an FRC robot's spin (up to ~720 °/s)
/// and a hand's flick; 1000 °/s keeps 35 mdps per count, still finer than
/// the gyro's noise at 416 Hz (~60 mdps rms).
pub const GYRO_RANGE_RAD_S: f64 = 1000.0 * std::f64::consts::PI / 180.0;
