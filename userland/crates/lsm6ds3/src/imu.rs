//! The LSM6DS3TR-C as st_lsm6dsx presents it: two IIO devices,
//! `<part>_accel` and `<part>_gyro`, found by name.

use std::path::Path;

use imu_fusion::{Sample, Vec3};

use crate::iio::{axis_scaling, list_devices, IioDevice};
use crate::mount::Mount;
use crate::scale::{parse_available, pick_frequency, temp_c, to_si};
use crate::whoami::Diagnosis;
use crate::{Error, Result};

/// The part on the Arc, as st_lsm6dsx names it (its SPI device id).
pub const PART: &str = "lsm6ds3tr-c";

const AXES: [&str; 3] = ["x", "y", "z"];

/// One reading in the chip's own frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Reading {
    /// Specific force, m/s² (at rest and level, z reads about +9.81).
    pub accel: [f32; 3],
    /// Angular velocity, rad/s.
    pub gyro: [f32; 3],
    /// Die temperature, °C, when the driver publishes a temperature channel
    /// (st_lsm6dsx does not on most kernels).
    pub temp_c: Option<f32>,
}

impl Reading {
    /// In the robot frame, as `imu_fusion::Sample` (what `sensor_merge::Obs::Imu` takes).
    pub fn to_sample(&self, mount: &Mount) -> Sample {
        to_sample(mount, self.accel, self.gyro)
    }
}

/// Sensor-frame accel and gyro, rotated into the robot frame.
pub fn to_sample(mount: &Mount, accel: [f32; 3], gyro: [f32; 3]) -> Sample {
    let v = |a: [f32; 3]| Vec3::new(a[0], a[1], a[2]);
    Sample { ang_vel: v(mount.apply(gyro)), lin_acc: v(mount.apply(accel)) }
}

/// The IMU: its accelerometer and gyroscope devices and how it is mounted.
#[derive(Clone, Debug)]
pub struct Lsm6ds3 {
    pub accel: IioDevice,
    pub gyro: IioDevice,
    pub mount: Mount,
}

/// `lsm6ds3tr-c_accel` -> (`lsm6ds3tr-c`, accel); anything else -> None.
fn split_name(name: &str) -> Option<(&str, bool)> {
    if let Some(p) = name.strip_suffix("_accel") {
        Some((p, true))
    } else {
        name.strip_suffix("_gyro").map(|p| (p, false))
    }
}

impl Lsm6ds3 {
    /// Find the board's IMU under `sys_root` (`/sys`): the first `lsm6ds*`
    /// part with both an `_accel` and a `_gyro` device. When there is none,
    /// the error says why, from [`Diagnosis`].
    pub fn find(sys_root: &Path) -> Result<Lsm6ds3> {
        Self::find_part(sys_root, None)
    }

    /// As [`Lsm6ds3::find`], but only the part named exactly `part`.
    pub fn find_part(sys_root: &Path, part: Option<&str>) -> Result<Lsm6ds3> {
        let devices = list_devices(sys_root)?;
        let wanted = |prefix: &str| match part {
            Some(p) => prefix == p,
            None => prefix.starts_with("lsm6ds"),
        };
        for d in &devices {
            let Some((prefix, true)) = split_name(&d.name) else { continue };
            if !wanted(prefix) {
                continue;
            }
            let gyro = devices.iter().find(|g| split_name(&g.name) == Some((prefix, false)));
            if let Some(gyro) = gyro {
                return Ok(Lsm6ds3 { accel: d.clone(), gyro: gyro.clone(), mount: Mount::IDENTITY });
            }
        }
        Err(Error::NotFound(format!(
            "no {} IMU in IIO: {}",
            part.unwrap_or("LSM6DS3"),
            Diagnosis::read(sys_root).explain()
        )))
    }

    /// The same IMU, mounted as `mount` says.
    pub fn with_mount(mut self, mount: Mount) -> Lsm6ds3 {
        self.mount = mount;
        self
    }

    /// One reading through sysfs (`in_*_raw` × scale).
    ///
    /// Slow on this driver: st_lsm6dsx answers each `_raw` read by turning
    /// the sensor on, sleeping three sample periods for it to settle, reading
    /// one register and turning it off again — about 30 ms per axis at
    /// 104 Hz, so 6 axes take ~0.2 s. Fine for a check or a log line; for
    /// anything continuous use [`crate::Stream`]. Fails with
    /// [`Error::Busy`] while a stream is running (the driver refuses
    /// direct reads then).
    pub fn read_oneshot(&self) -> Result<Reading> {
        let mut r = Reading::default();
        for (i, axis) in AXES.iter().enumerate() {
            r.accel[i] = read_axis(&self.accel, "in_accel", axis)? as f32;
            r.gyro[i] = read_axis(&self.gyro, "in_anglvel", axis)? as f32;
        }
        r.temp_c = self.temperature_c()?;
        Ok(r)
    }

    /// One reading in the robot frame (see [`Lsm6ds3::read_oneshot`] for the cost).
    pub fn sample(&self) -> Result<Sample> {
        Ok(self.read_oneshot()?.to_sample(&self.mount))
    }

    /// The die temperature, °C, if either device publishes one.
    pub fn temperature_c(&self) -> Result<Option<f32>> {
        for dev in [&self.accel, &self.gyro] {
            if let Some(milli) = dev.read_first_number(&["in_temp_input".to_owned()])? {
                return Ok(Some((milli / 1000.0) as f32));
            }
            if dev.has("in_temp_raw") {
                let raw = dev.read_number("in_temp_raw")?;
                let scale = dev.read_first_number(&["in_temp_scale".to_owned()])?.unwrap_or(1.0);
                let offset = dev.read_first_number(&["in_temp_offset".to_owned()])?.unwrap_or(0.0);
                return Ok(Some(temp_c(raw, offset, scale) as f32));
            }
        }
        Ok(None)
    }

    /// The output data rates, Hz: (accelerometer, gyroscope).
    pub fn sampling_frequency(&self) -> Result<(f64, f64)> {
        Ok((self.accel.read_number("sampling_frequency")?, self.gyro.read_number("sampling_frequency")?))
    }

    /// Set both devices to the slowest rate they offer at or above `hz`
    /// (the fastest, when `hz` is beyond them), and return what they now
    /// report. The two share one FIFO, so they are kept at the same rate.
    pub fn set_sampling_frequency(&self, hz: f64) -> Result<(f64, f64)> {
        for dev in [&self.accel, &self.gyro] {
            let avail = parse_available(&dev.read_text("sampling_frequency_available")?);
            let (_, text) = pick_frequency(&avail, hz).ok_or_else(|| {
                Error::Invalid(format!("{}: no sampling rate for {hz} Hz in {avail:?}", dev.name))
            })?;
            dev.write("sampling_frequency", text)?;
        }
        self.sampling_frequency()
    }
}

/// One axis through sysfs, in SI units.
fn read_axis(dev: &IioDevice, prefix: &str, axis: &str) -> Result<f64> {
    let (scale, offset) = axis_scaling(dev, prefix, axis)?;
    let raw = dev.read_number(&format!("{prefix}_{axis}_raw"))?;
    Ok(to_si(raw, offset, scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iio::fake::FakeRoot;

    #[test]
    fn finds_the_pair_by_name_and_reads_si_units() {
        let f = FakeRoot::new();
        f.files(&[("sys/bus/iio/devices/iio:device0/name", "ff4e8000.adc\n")]);
        f.lsm6ds3_at_rest("iio:device1", "iio:device2");
        let imu = Lsm6ds3::find(&f.path("sys")).unwrap();
        assert_eq!(imu.accel.name, "lsm6ds3tr-c_accel");
        assert_eq!(imu.gyro.node, "iio:device2");
        let r = imu.read_oneshot().unwrap();
        assert!((r.accel[2] - 9.803).abs() < 0.01, "{r:?}");
        assert!((r.accel[1] + 0.0598).abs() < 1e-4, "{r:?}");
        assert!((r.gyro[2] - std::f32::consts::FRAC_PI_2).abs() < 0.002, "{r:?}");
        assert_eq!(r.temp_c, None);
    }

    #[test]
    fn the_sample_is_in_the_robot_frame() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device0", "iio:device1");
        // Mounted upside down (flipped about x): gravity and the yaw rate
        // both change sign in the chip's frame, and come back right.
        f.files(&[
            ("sys/bus/iio/devices/iio:device0/in_accel_z_raw", "-16393\n"),
            ("sys/bus/iio/devices/iio:device1/in_anglvel_z_raw", "-10286\n"),
        ]);
        let imu = Lsm6ds3::find(&f.path("sys")).unwrap().with_mount(Mount::parse("x,-y,-z").unwrap());
        let s = imu.sample().unwrap();
        assert!((s.lin_acc.z - 9.803).abs() < 0.01, "{s:?}");
        assert!((s.ang_vel.z - std::f32::consts::FRAC_PI_2).abs() < 0.002, "{s:?}");
        assert!((s.lin_acc.y - 0.0598).abs() < 1e-4, "{s:?}");
    }

    #[test]
    fn temperature_when_published() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device0", "iio:device1");
        f.files(&[
            ("sys/bus/iio/devices/iio:device0/in_temp_raw", "400\n"),
            ("sys/bus/iio/devices/iio:device0/in_temp_offset", "6400\n"),
            ("sys/bus/iio/devices/iio:device0/in_temp_scale", "3.90625\n"),
        ]);
        let imu = Lsm6ds3::find(&f.path("sys")).unwrap();
        assert!((imu.temperature_c().unwrap().unwrap() - 26.5625).abs() < 1e-4);
    }

    #[test]
    fn sampling_frequency_set_and_get() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device0", "iio:device1");
        let imu = Lsm6ds3::find(&f.path("sys")).unwrap();
        assert_eq!(imu.sampling_frequency().unwrap(), (104.0, 104.0));
        // 200 Hz is not offered: the next one up is.
        assert_eq!(imu.set_sampling_frequency(200.0).unwrap(), (208.0, 208.0));
        assert_eq!(f.read("sys/bus/iio/devices/iio:device1/sampling_frequency"), "208.000000");
        assert!(imu.set_sampling_frequency(-1.0).is_err());
    }

    #[test]
    fn a_lone_half_or_another_part_is_not_the_imu() {
        let f = FakeRoot::new();
        f.files(&[
            ("sys/bus/iio/devices/iio:device0/name", "lsm6ds3tr-c_accel\n"),
            ("sys/bus/iio/devices/iio:device1/name", "lsm6dso_gyro\n"),
        ]);
        let e = Lsm6ds3::find(&f.path("sys")).unwrap_err();
        assert!(matches!(e, Error::NotFound(_)), "{e}");
        f.lsm6ds3_at_rest("iio:device2", "iio:device3");
        assert!(Lsm6ds3::find_part(&f.path("sys"), Some("lsm6dso")).is_err());
        assert_eq!(Lsm6ds3::find_part(&f.path("sys"), Some(PART)).unwrap().gyro.node, "iio:device3");
    }
}
