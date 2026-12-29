//! IIO devices in sysfs: finding them by `name`, and reading or writing their
//! attributes. Every path hangs off a root (`/sys` on the board, a temporary
//! directory in the tests), so the same code runs against a made-up tree.

use std::path::{Path, PathBuf};

use crate::scale::{nearest_frequency, parse_available, parse_number};
use crate::{Error, Result};

/// One `/sys/bus/iio/devices/iio:deviceN`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IioDevice {
    /// Its sysfs directory.
    pub dir: PathBuf,
    /// What its `name` file says (`lsm6ds3tr-c_accel`).
    pub name: String,
    /// The directory's own name, which is also its `/dev` node (`iio:device0`).
    pub node: String,
}

/// The `N` in `iio:deviceN`, for sorting (`iio:device10` after `iio:device9`).
fn device_number(node: &str) -> Option<u32> {
    node.strip_prefix("iio:device")?.parse().ok()
}

/// Every IIO device under `sys_root` (normally `/sys`), in device-number
/// order. Triggers (`triggerN`) and anything without a `name` are skipped.
/// No IIO bus at all is an empty list, not an error: the bus directory only
/// exists once some IIO driver has loaded.
pub fn list_devices(sys_root: &Path) -> Result<Vec<IioDevice>> {
    let bus = sys_root.join("bus/iio/devices");
    let entries = match std::fs::read_dir(&bus) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::path(&bus, e)),
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| Error::path(&bus, e))?;
        let node = entry.file_name().to_string_lossy().into_owned();
        if device_number(&node).is_none() {
            continue;
        }
        let dir = entry.path();
        let Ok(name) = std::fs::read_to_string(dir.join("name")) else { continue };
        found.push(IioDevice { dir, name: name.trim().to_owned(), node });
    }
    found.sort_by_key(|d| device_number(&d.node));
    Ok(found)
}

impl IioDevice {
    /// The device whose sysfs directory is `dir`, for callers that found it
    /// some other way. A missing `name` file is an empty name.
    pub fn at(dir: &Path) -> IioDevice {
        let node = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let name = std::fs::read_to_string(dir.join("name")).map(|n| n.trim().to_owned()).unwrap_or_default();
        IioDevice { dir: dir.to_path_buf(), name, node }
    }

    /// Set `sampling_frequency` to the value in `sampling_frequency_available`
    /// nearest `hz`, written as the driver listed it, and return the rate the
    /// device then reports. st_lsm6dsx refuses ([`Error::Busy`]) while the
    /// device's buffer is enabled, by this program or another.
    pub fn set_sampling_frequency_nearest(&self, hz: f64) -> Result<f64> {
        let avail = parse_available(&self.read_text("sampling_frequency_available")?);
        let (_, text) = nearest_frequency(&avail, hz).ok_or_else(|| {
            Error::Invalid(format!("{}: no sampling rate for {hz} Hz in {avail:?}", self.dir.display()))
        })?;
        self.write("sampling_frequency", text)?;
        self.read_number("sampling_frequency")
    }

    /// Set `{prefix}_scale` so the full range (scale × 32768, the 16-bit
    /// output) is at least `range`, from `{prefix}_scale_available`: the
    /// finest scale that reaches it, or the coarsest there is. Returns the
    /// full range the device then reports.
    pub fn set_range_at_least(&self, prefix: &str, range: f64) -> Result<f64> {
        let avail = parse_available(&self.read_text(&format!("{prefix}_scale_available"))?);
        let full = |scale: f64| scale * 32768.0;
        let pick = avail
            .iter()
            .filter(|(v, _)| full(*v) >= range * 0.98)
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .or_else(|| avail.iter().max_by(|a, b| a.0.total_cmp(&b.0)))
            .ok_or_else(|| Error::Invalid(format!("{}: no {prefix}_scale_available", self.dir.display())))?;
        let attr = format!("{prefix}_scale");
        if self.read_number(&attr).ok() != Some(pick.0) {
            self.write(&attr, &pick.1)?;
        }
        Ok(full(self.read_number(&attr)?))
    }

    /// An attribute's text, trimmed.
    pub fn read_text(&self, attr: &str) -> Result<String> {
        let p = self.dir.join(attr);
        std::fs::read_to_string(&p).map(|s| s.trim().to_owned()).map_err(|e| Error::path(&p, e))
    }

    /// An attribute as a number.
    pub fn read_number(&self, attr: &str) -> Result<f64> {
        let text = self.read_text(attr)?;
        parse_number(&text).ok_or_else(|| {
            Error::Invalid(format!("{}: `{text}` is not a number", self.dir.join(attr).display()))
        })
    }

    /// The first of `attrs` that exists, as a number; `Ok(None)` when none does.
    pub fn read_first_number(&self, attrs: &[String]) -> Result<Option<f64>> {
        for a in attrs {
            if self.dir.join(a).exists() {
                return self.read_number(a).map(Some);
            }
        }
        Ok(None)
    }

    /// Whether an attribute exists.
    pub fn has(&self, attr: &str) -> bool {
        self.dir.join(attr).exists()
    }

    /// Write an attribute.
    pub fn write(&self, attr: &str, value: &str) -> Result<()> {
        let p = self.dir.join(attr);
        std::fs::write(&p, value).map_err(|e| Error::path(&p, e))
    }
}

/// The scale and offset of one axis of a channel type (`in_accel`, `in_anglvel`),
/// looking for the per-axis attribute first and the shared one second, as the
/// IIO ABI allows either.
pub fn axis_scaling(dev: &IioDevice, prefix: &str, axis: &str) -> Result<(f64, f64)> {
    let scale = dev
        .read_first_number(&[format!("{prefix}_{axis}_scale"), format!("{prefix}_scale")])?
        .ok_or_else(|| Error::NotFound(format!("{}: no {prefix}_scale", dev.dir.display())))?;
    let offset = dev
        .read_first_number(&[format!("{prefix}_{axis}_offset"), format!("{prefix}_offset")])?
        .unwrap_or(0.0);
    Ok((scale, offset))
}

#[cfg(test)]
pub(crate) mod fake {
    //! A made-up `/sys` (and `/dev`) in a temporary directory.

    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    pub struct FakeRoot {
        pub root: PathBuf,
    }

    impl FakeRoot {
        pub fn new() -> FakeRoot {
            static N: AtomicUsize = AtomicUsize::new(0);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.subsec_nanos())
                .unwrap_or(0);
            let root = std::env::temp_dir().join(format!(
                "lsm6ds3-test-{}-{}-{nanos}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&root).unwrap();
            FakeRoot { root }
        }

        /// Write `files` (path relative to the root, contents).
        pub fn files(&self, files: &[(&str, &str)]) -> &FakeRoot {
            for (path, text) in files {
                let p = self.root.join(path);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
            self
        }

        pub fn path(&self, rel: &str) -> PathBuf {
            self.root.join(rel)
        }

        pub fn read(&self, rel: &str) -> String {
            std::fs::read_to_string(self.root.join(rel)).unwrap()
        }

        /// The board's IMU pair as st_lsm6dsx makes it, at rest, level:
        /// accel z reads +1 g, the gyro reads a small rotation about z.
        pub fn lsm6ds3_at_rest(&self, accel: &str, gyro: &str) -> &FakeRoot {
            let a = format!("sys/bus/iio/devices/{accel}");
            let g = format!("sys/bus/iio/devices/{gyro}");
            self.files(&[
                (&format!("{a}/name"), "lsm6ds3tr-c_accel\n"),
                (&format!("{a}/in_accel_x_raw"), "0\n"),
                (&format!("{a}/in_accel_y_raw"), "-100\n"),
                (&format!("{a}/in_accel_z_raw"), "16393\n"),
                (&format!("{a}/in_accel_scale"), "0.000598\n"),
                (&format!("{a}/sampling_frequency"), "104.000000\n"),
                (&format!("{a}/sampling_frequency_available"), "12.500000 26.000000 52.000000 104.000000 208.000000 416.000000\n"),
                (&format!("{g}/name"), "lsm6ds3tr-c_gyro\n"),
                (&format!("{g}/in_anglvel_x_raw"), "0\n"),
                (&format!("{g}/in_anglvel_y_raw"), "0\n"),
                (&format!("{g}/in_anglvel_z_raw"), "10286\n"),
                (&format!("{g}/in_anglvel_scale"), "0.000152716\n"),
                (&format!("{g}/sampling_frequency"), "104.000000\n"),
                (&format!("{g}/sampling_frequency_available"), "12.500000 26.000000 52.000000 104.000000 208.000000 416.000000\n"),
            ])
        }
    }

    impl Drop for FakeRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::FakeRoot;
    use super::*;

    #[test]
    fn ranges_take_the_finest_scale_that_reaches_them() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device1", "iio:device2");
        f.files(&[
            ("sys/bus/iio/devices/iio:device1/in_accel_scale_available", "0.000598 0.001196 0.002392 0.004785\n"),
            ("sys/bus/iio/devices/iio:device2/in_anglvel_scale_available", "0.000152716 0.000305432 0.000610865 0.001221730\n"),
        ]);
        let imu = crate::Lsm6ds3::find(&f.path("sys")).unwrap();
        let r = imu.set_ranges();
        assert!(r.ok(), "{r:?}");
        assert_eq!(f.read("sys/bus/iio/devices/iio:device1/in_accel_scale"), "0.002392");
        assert_eq!(f.read("sys/bus/iio/devices/iio:device2/in_anglvel_scale"), "0.000610865");
        assert!((r.gyro.unwrap() - 20.017).abs() < 0.01);
        // Nothing reaches a wider range than the chip has: the coarsest.
        let dev = &imu.gyro;
        assert!((dev.set_range_at_least("in_anglvel", 100.0).unwrap() - 40.03).abs() < 0.01);
        // No list: an error, the scale left alone.
        assert!(imu.accel.set_range_at_least("in_temp", 1.0).is_err());
    }

    #[test]
    fn devices_are_listed_by_number_and_named() {
        let f = FakeRoot::new();
        f.files(&[
            ("sys/bus/iio/devices/iio:device10/name", "ten\n"),
            ("sys/bus/iio/devices/iio:device2/name", "ff4e8000.adc\n"),
            ("sys/bus/iio/devices/trigger0/name", "a-trigger\n"),
            ("sys/bus/iio/devices/iio:device3/in_voltage0_raw", "1\n"), // no name: skipped
        ]);
        let d = list_devices(&f.path("sys")).unwrap();
        let names: Vec<_> = d.iter().map(|d| (d.node.as_str(), d.name.as_str())).collect();
        assert_eq!(names, vec![("iio:device2", "ff4e8000.adc"), ("iio:device10", "ten")]);
    }

    #[test]
    fn no_iio_bus_is_an_empty_list() {
        let f = FakeRoot::new();
        assert!(list_devices(&f.path("sys")).unwrap().is_empty());
    }

    #[test]
    fn per_axis_scale_wins_over_shared() {
        let f = FakeRoot::new();
        f.files(&[
            ("sys/bus/iio/devices/iio:device0/name", "x\n"),
            ("sys/bus/iio/devices/iio:device0/in_accel_scale", "0.5\n"),
            ("sys/bus/iio/devices/iio:device0/in_accel_y_scale", "0.25\n"),
            ("sys/bus/iio/devices/iio:device0/in_accel_offset", "3\n"),
        ]);
        let d = &list_devices(&f.path("sys")).unwrap()[0];
        assert_eq!(axis_scaling(d, "in_accel", "x").unwrap(), (0.5, 3.0));
        assert_eq!(axis_scaling(d, "in_accel", "y").unwrap(), (0.25, 3.0));
        assert!(matches!(axis_scaling(d, "in_anglvel", "x"), Err(Error::NotFound(_))));
    }

    #[test]
    fn a_device_by_its_directory() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device4", "iio:device5");
        let d = IioDevice::at(&f.path("sys/bus/iio/devices/iio:device4"));
        assert_eq!((d.node.as_str(), d.name.as_str()), ("iio:device4", "lsm6ds3tr-c_accel"));
        assert_eq!(d, list_devices(&f.path("sys")).unwrap()[0]);
        assert_eq!(IioDevice::at(&f.path("sys/nowhere")).name, "");
    }

    #[test]
    fn the_nearest_rate_is_written_as_listed() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device0", "iio:device1");
        let d = IioDevice::at(&f.path("sys/bus/iio/devices/iio:device1"));
        assert_eq!(d.set_sampling_frequency_nearest(400.0).unwrap(), 416.0);
        assert_eq!(f.read("sys/bus/iio/devices/iio:device1/sampling_frequency"), "416.000000");
        // The other device is untouched.
        assert_eq!(f.read("sys/bus/iio/devices/iio:device0/sampling_frequency"), "104.000000\n");
        assert!(matches!(d.set_sampling_frequency_nearest(0.0), Err(Error::Invalid(_))));
        // No list of rates: not found, and nothing written.
        f.files(&[("sys/bus/iio/devices/iio:device9/name", "adc\n")]);
        let adc = IioDevice::at(&f.path("sys/bus/iio/devices/iio:device9"));
        assert!(matches!(adc.set_sampling_frequency_nearest(416.0), Err(Error::NotFound(_))));
        assert!(!adc.has("sampling_frequency"));
    }

    #[test]
    fn a_garbage_attribute_is_a_clear_error() {
        let f = FakeRoot::new();
        f.files(&[
            ("sys/bus/iio/devices/iio:device0/name", "x\n"),
            ("sys/bus/iio/devices/iio:device0/in_accel_scale", "lots\n"),
        ]);
        let d = &list_devices(&f.path("sys")).unwrap()[0];
        let e = d.read_number("in_accel_scale").unwrap_err().to_string();
        assert!(e.contains("`lots` is not a number"), "{e}");
    }
}
