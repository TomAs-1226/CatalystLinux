//! Is the chip answering? The WHO_AM_I check, two ways.
//!
//! 1. **Through the kernel** ([`check`]): st_lsm6dsx reads WHO_AM_I (0x0F)
//!    at probe and binds only when it is the part's id — 0x6A for the
//!    LSM6DS3TR-C. So `lsm6ds3tr-c_accel`/`_gyro` existing in IIO *is* a
//!    passed who-am-i. When they are missing, [`Diagnosis`] reads sysfs to
//!    say how far the chain got (device tree → SPI device → module →
//!    driver bound → IIO devices).
//! 2. **Raw over spidev** ([`crate::spidev`]), for when the driver refused
//!    the chip and the question is what the bus returns. That needs the
//!    SPI device given to spidev instead of st_lsm6dsx; see that module.

use std::path::Path;

use crate::iio::list_devices;
use crate::{Error, Result};

/// The register and the value the LSM6DS3TR-C answers with.
pub const WHO_AM_I_REG: u8 = 0x0F;
pub const WHO_AM_I_LSM6DS3TR_C: u8 = 0x6A;

/// What sysfs says about the IMU's chain from device tree to IIO.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Diagnosis {
    /// The SPI device the device tree made for an LSM6DS3 (`spi1.0`).
    pub spi_device: Option<String>,
    /// The driver bound to it (`st_lsm6dsx_spi`, or `spidev` after a rebind).
    pub driver: Option<String>,
    /// Whether the st_lsm6dsx module is loaded (it is `=m` on the Arc).
    pub module_loaded: bool,
    /// The IIO devices named `lsm6ds*`.
    pub iio_names: Vec<String>,
}

/// The outcome of the who-am-i check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WhoAmI {
    /// The driver bound: WHO_AM_I read the part's id at probe.
    Verified { part: String },
    /// It did not; why, as far as sysfs can tell.
    NotVerified(Diagnosis),
}

/// Run the kernel-side check under `sys_root` (`/sys`).
pub fn check(sys_root: &Path) -> WhoAmI {
    let d = Diagnosis::read(sys_root);
    let part = d.iio_names.iter().find_map(|n| n.strip_suffix("_accel")).map(str::to_owned);
    let has_gyro = |p: &str| d.iio_names.iter().any(|n| n.strip_suffix("_gyro") == Some(p));
    match part {
        Some(part) if has_gyro(&part) => WhoAmI::Verified { part },
        _ => WhoAmI::NotVerified(d),
    }
}

impl Diagnosis {
    /// Read the chain's state from sysfs. Missing directories are facts
    /// here (no SPI bus, no module), never errors.
    pub fn read(sys_root: &Path) -> Diagnosis {
        let mut d = Diagnosis::default();
        if let Ok(entries) = std::fs::read_dir(sys_root.join("bus/spi/devices")) {
            let mut names: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            names.sort();
            for dev in names {
                let modalias = std::fs::read_to_string(dev.join("modalias")).unwrap_or_default();
                if modalias.contains("lsm6ds") {
                    d.spi_device = dev.file_name().map(|n| n.to_string_lossy().into_owned());
                    d.driver = driver_of(&dev);
                    break;
                }
            }
        }
        d.module_loaded = ["st_lsm6dsx", "st_lsm6dsx_spi"].iter().any(|m| sys_root.join("module").join(m).exists());
        d.iio_names = list_devices(sys_root)
            .unwrap_or_default()
            .into_iter()
            .map(|dev| dev.name)
            .filter(|n| n.starts_with("lsm6ds"))
            .collect();
        d
    }

    /// One sentence a person at the board can act on.
    pub fn explain(&self) -> String {
        if !self.iio_names.is_empty() && self.iio_names.iter().any(|n| n.ends_with("_gyro")) {
            return format!("the driver bound (WHO_AM_I passed): {}", self.iio_names.join(", "));
        }
        let Some(spi) = &self.spi_device else {
            return "no LSM6DS3 SPI device: the device tree does not declare it, or SPI1 is disabled".to_owned();
        };
        match (&self.driver, self.module_loaded) {
            (Some(drv), _) if drv.starts_with("st_lsm6dsx") => format!(
                "{spi} is bound to {drv} but it made no IIO devices: check `dmesg | grep st_lsm6dsx`"
            ),
            (Some(drv), _) => format!(
                "{spi} is bound to {drv}, not st_lsm6dsx_spi (rebound for a raw read?): \
                 unbind it and bind st_lsm6dsx_spi, or reboot"
            ),
            (None, false) => format!("{spi} has no driver: the st_lsm6dsx_spi module is not loaded (`modprobe st_lsm6dsx_spi`)"),
            (None, true) => format!(
                "{spi} has no driver although st_lsm6dsx is loaded: the probe refused the chip, \
                 most often WHO_AM_I (0x0F) not reading 0x6A (`dmesg | grep st_lsm6dsx`, \
                 e.g. `unsupported whoami [0x00]`); read the register raw with spidev to see \
                 what the bus returns (docs/telemetry/IMU上板测量.md)"
            ),
        }
    }
}

/// The driver a sysfs device is bound to: the last part of its `driver` link.
pub(crate) fn driver_of(dev: &Path) -> Option<String> {
    let link = std::fs::read_link(dev.join("driver")).ok()?;
    link.file_name().map(|n| n.to_string_lossy().into_owned())
}

/// `Ok(())` when the WHO_AM_I value is the LSM6DS3TR-C's, otherwise an error
/// that names what came back and what that usually means.
pub fn expect_lsm6ds3tr_c(value: u8) -> Result<()> {
    match value {
        WHO_AM_I_LSM6DS3TR_C => Ok(()),
        0x00 => Err(Error::Invalid(
            "WHO_AM_I read 0x00: MISO stuck low or the chip not selected (CS, power, MISO routing)".to_owned(),
        )),
        0xFF => Err(Error::Invalid(
            "WHO_AM_I read 0xFF: MISO floating high or pulled up — nothing is driving it".to_owned(),
        )),
        0x69 => Err(Error::Invalid("WHO_AM_I read 0x69: an LSM6DS3 (not the TR-C)".to_owned())),
        v => Err(Error::Invalid(format!(
            "WHO_AM_I read 0x{v:02X}, not 0x6A: wrong SPI mode or clock, or another part"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iio::fake::FakeRoot;

    #[test]
    fn bound_driver_is_a_passed_who_am_i() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device0", "iio:device1");
        assert_eq!(check(&f.path("sys")), WhoAmI::Verified { part: "lsm6ds3tr-c".to_owned() });
    }

    #[test]
    fn each_broken_link_is_named() {
        let f = FakeRoot::new();
        let sys = f.path("sys");
        let explain = |sys: &Path| match check(sys) {
            WhoAmI::NotVerified(d) => d.explain(),
            v => panic!("{v:?}"),
        };
        assert!(explain(&sys).contains("device tree"));

        f.files(&[("sys/bus/spi/devices/spi1.0/modalias", "spi:lsm6ds3tr-c\n")]);
        let e = explain(&sys);
        assert!(e.contains("spi1.0") && e.contains("not loaded"), "{e}");

        f.files(&[("sys/module/st_lsm6dsx/refcnt", "0\n")]);
        let e = explain(&sys);
        assert!(e.contains("WHO_AM_I") && e.contains("0x6A"), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_rebind_to_spidev_is_reported() {
        let f = FakeRoot::new();
        f.files(&[
            ("sys/bus/spi/devices/spi1.0/modalias", "spi:lsm6ds3tr-c\n"),
            ("sys/bus/spi/drivers/spidev/bind", ""),
        ]);
        std::os::unix::fs::symlink(f.path("sys/bus/spi/drivers/spidev"), f.path("sys/bus/spi/devices/spi1.0/driver"))
            .unwrap();
        let d = Diagnosis::read(&f.path("sys"));
        assert_eq!(d.driver.as_deref(), Some("spidev"));
        assert!(d.explain().contains("not st_lsm6dsx_spi"), "{}", d.explain());
    }

    #[test]
    fn raw_values_are_explained() {
        assert!(expect_lsm6ds3tr_c(0x6A).is_ok());
        assert!(expect_lsm6ds3tr_c(0x00).unwrap_err().to_string().contains("stuck low"));
        assert!(expect_lsm6ds3tr_c(0xFF).unwrap_err().to_string().contains("floating"));
        assert!(expect_lsm6ds3tr_c(0x69).unwrap_err().to_string().contains("not the TR-C"));
        assert!(expect_lsm6ds3tr_c(0x12).unwrap_err().to_string().contains("0x12"));
    }
}
