//! A raw register read over `/dev/spidevB.C`, for diagnosing a chip the
//! kernel driver refused (who-am-i reading 0x00 and the like).
//!
//! **Not while st_lsm6dsx owns the device.** The IMU's SPI device (`spi1.0`)
//! is normally bound to st_lsm6dsx_spi, and then there is no
//! `/dev/spidev1.0` at all; giving it to spidev means unbinding the driver
//! first, and a raw transfer issued beside a bound driver would interleave
//! with its own and corrupt both. [`read_register`] therefore checks the
//! device's driver in sysfs and refuses unless it is `spidev`. To hand the
//! device over (as root; reboot to undo):
//!
//! ```text
//! echo spi1.0  > /sys/bus/spi/drivers/st_lsm6dsx_spi/unbind
//! echo spidev  > /sys/bus/spi/devices/spi1.0/driver_override
//! echo spi1.0  > /sys/bus/spi/drivers/spidev/bind
//! ```
//!
//! The LSM6DS3TR-C's SPI read: the first byte is the register address with
//! bit 7 set (`0x80 | reg`, so WHO_AM_I is `0x8F`), the chip shifts the
//! register out during the second byte. The board's device tree uses mode 3
//! (CPOL = 1, CPHA = 1); the chip also accepts mode 0. Clock ≤ 10 MHz.

use std::path::Path;

use crate::whoami::{driver_of, WHO_AM_I_REG};
use crate::{Error, Result};

/// Bit 7 of the first byte: read (set) or write (clear).
pub const SPI_READ: u8 = 0x80;
/// SPI mode 3: clock idles high, data sampled on the rising edge.
pub const SPI_MODE_3: u8 = 0x03;
/// SPI mode 0.
pub const SPI_MODE_0: u8 = 0x00;
/// A slow, safe clock for diagnosis.
pub const DIAG_SPEED_HZ: u32 = 1_000_000;

/// The two bytes clocked out to read `reg`: the address with the read bit,
/// then a dummy byte during which the chip answers.
pub fn read_command(reg: u8) -> [u8; 2] {
    [SPI_READ | (reg & 0x7F), 0x00]
}

/// `/dev/spidev1.0` -> `spi1.0`, the name its SPI device has in sysfs.
pub fn spi_device_name(dev_path: &Path) -> Option<String> {
    let name = dev_path.file_name()?.to_str()?;
    let rest = name.strip_prefix("spidev")?;
    let (bus, cs) = rest.split_once('.')?;
    if bus.parse::<u32>().is_err() || cs.parse::<u32>().is_err() {
        return None;
    }
    Some(format!("spi{bus}.{cs}"))
}

/// Refuse unless `dev_path`'s SPI device is bound to spidev (and so to no
/// other driver), as sysfs under `sys_root` says.
pub fn ensure_spidev_owns(sys_root: &Path, dev_path: &Path) -> Result<()> {
    let name = spi_device_name(dev_path)
        .ok_or_else(|| Error::Invalid(format!("{}: not a /dev/spidevB.C path", dev_path.display())))?;
    let dev = sys_root.join("bus/spi/devices").join(&name);
    if !dev.exists() {
        return Err(Error::NotFound(format!("{name}: no such SPI device")));
    }
    match driver_of(&dev) {
        Some(d) if d == "spidev" => Ok(()),
        Some(d) => Err(Error::Busy(format!(
            "{name} is bound to {d}: a raw read beside the driver would corrupt its transfers; \
             unbind it and bind spidev first (see the lsm6ds3 crate's spidev docs)"
        ))),
        None => Err(Error::NotFound(format!("{name} has no driver: bind spidev to it first"))),
    }
}

// ---------------------------------------------------------------------------
// The ioctls (include/uapi/linux/spi/spidev.h), numbered as asm-generic
// does — ARM and x86 alike.
// ---------------------------------------------------------------------------

const IOC_WRITE: u32 = 1;
const SPI_IOC_MAGIC: u32 = b'k' as u32;

const fn iow(nr: u32, size: u32) -> u32 {
    (IOC_WRITE << 30) | (size << 16) | (SPI_IOC_MAGIC << 8) | nr
}

pub const SPI_IOC_WR_MODE: u32 = iow(1, 1);
pub const SPI_IOC_WR_BITS_PER_WORD: u32 = iow(3, 1);
pub const SPI_IOC_WR_MAX_SPEED_HZ: u32 = iow(4, 4);
/// `SPI_IOC_MESSAGE(1)`: one `struct spi_ioc_transfer`.
pub const SPI_IOC_MESSAGE_1: u32 = iow(0, std::mem::size_of::<SpiIocTransfer>() as u32);

/// `struct spi_ioc_transfer` (32 bytes on every architecture: the buffers
/// are `__u64` whatever the pointer width).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct SpiIocTransfer {
    pub tx_buf: u64,
    pub rx_buf: u64,
    pub len: u32,
    pub speed_hz: u32,
    pub delay_usecs: u16,
    pub bits_per_word: u8,
    pub cs_change: u8,
    pub tx_nbits: u8,
    pub rx_nbits: u8,
    pub word_delay_usecs: u8,
    pub pad: u8,
}

#[cfg(target_os = "linux")]
mod sys {
    use std::os::raw::{c_int, c_ulong};
    extern "C" {
        pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }
}

/// Read one register over spidev, after [`ensure_spidev_owns`].
#[cfg(target_os = "linux")]
pub fn read_register(sys_root: &Path, dev_path: &Path, reg: u8, mode: u8, speed_hz: u32) -> Result<u8> {
    use std::os::fd::AsRawFd;
    use std::os::raw::c_ulong;

    ensure_spidev_owns(sys_root, dev_path)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(dev_path)
        .map_err(|e| Error::path(dev_path, e))?;
    let fd = file.as_raw_fd();
    let fail = |what: &str| Error::io(format!("{}: {what}", dev_path.display()), std::io::Error::last_os_error());

    let bits: u8 = 8;
    // SAFETY: each ioctl gets a pointer to a live value of the size its
    // number encodes; the fd is open for the duration.
    unsafe {
        if sys::ioctl(fd, SPI_IOC_WR_MODE as c_ulong, &mode as *const u8) < 0 {
            return Err(fail("SPI_IOC_WR_MODE"));
        }
        if sys::ioctl(fd, SPI_IOC_WR_BITS_PER_WORD as c_ulong, &bits as *const u8) < 0 {
            return Err(fail("SPI_IOC_WR_BITS_PER_WORD"));
        }
        if sys::ioctl(fd, SPI_IOC_WR_MAX_SPEED_HZ as c_ulong, &speed_hz as *const u32) < 0 {
            return Err(fail("SPI_IOC_WR_MAX_SPEED_HZ"));
        }
    }
    let tx = read_command(reg);
    let mut rx = [0u8; 2];
    let xfer = SpiIocTransfer {
        tx_buf: tx.as_ptr() as usize as u64,
        rx_buf: rx.as_mut_ptr() as usize as u64,
        len: tx.len() as u32,
        speed_hz,
        bits_per_word: bits,
        ..SpiIocTransfer::default()
    };
    // SAFETY: tx and rx outlive the call and are `len` bytes each.
    let n = unsafe { sys::ioctl(fd, SPI_IOC_MESSAGE_1 as c_ulong, &xfer as *const SpiIocTransfer) };
    if n < 0 {
        return Err(fail("SPI_IOC_MESSAGE"));
    }
    Ok(rx[1])
}

/// WHO_AM_I over spidev in mode 3 at 1 MHz.
#[cfg(target_os = "linux")]
pub fn who_am_i(sys_root: &Path, dev_path: &Path) -> Result<u8> {
    read_register(sys_root, dev_path, WHO_AM_I_REG, SPI_MODE_3, DIAG_SPEED_HZ)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iio::fake::FakeRoot;

    #[test]
    fn the_read_bit_is_set() {
        assert_eq!(read_command(WHO_AM_I_REG), [0x8F, 0x00]);
        assert_eq!(read_command(0x22), [0xA2, 0x00]);
        // A register number with bit 7 already set cannot turn into a write.
        assert_eq!(read_command(0xFF)[0], 0xFF);
    }

    #[test]
    fn ioctl_numbers_match_the_kernel_headers() {
        assert_eq!(std::mem::size_of::<SpiIocTransfer>(), 32);
        assert_eq!(SPI_IOC_WR_MODE, 0x4001_6B01);
        assert_eq!(SPI_IOC_WR_BITS_PER_WORD, 0x4001_6B03);
        assert_eq!(SPI_IOC_WR_MAX_SPEED_HZ, 0x4004_6B04);
        assert_eq!(SPI_IOC_MESSAGE_1, 0x4020_6B00);
    }

    #[test]
    fn device_names() {
        assert_eq!(spi_device_name(Path::new("/dev/spidev1.0")).as_deref(), Some("spi1.0"));
        assert_eq!(spi_device_name(Path::new("/dev/spidev10.3")).as_deref(), Some("spi10.3"));
        assert_eq!(spi_device_name(Path::new("/dev/iio:device0")), None);
        assert_eq!(spi_device_name(Path::new("/dev/spidevX.0")), None);
    }

    #[cfg(unix)]
    #[test]
    fn refuses_while_the_kernel_driver_owns_it() {
        let f = FakeRoot::new();
        f.files(&[
            ("sys/bus/spi/devices/spi1.0/modalias", "spi:lsm6ds3tr-c\n"),
            ("sys/bus/spi/drivers/st_lsm6dsx_spi/unbind", ""),
            ("sys/bus/spi/devices/spi1.1/modalias", "spi:spidev\n"),
            ("sys/bus/spi/drivers/spidev/bind", ""),
        ]);
        let link = |dev: &str, drv: &str| {
            std::os::unix::fs::symlink(
                f.path(&format!("sys/bus/spi/drivers/{drv}")),
                f.path(&format!("sys/bus/spi/devices/{dev}/driver")),
            )
            .unwrap()
        };
        link("spi1.0", "st_lsm6dsx_spi");
        link("spi1.1", "spidev");
        let sys = f.path("sys");
        let e = ensure_spidev_owns(&sys, Path::new("/dev/spidev1.0")).unwrap_err();
        assert!(matches!(e, Error::Busy(_)) && e.to_string().contains("st_lsm6dsx_spi"), "{e}");
        assert!(ensure_spidev_owns(&sys, Path::new("/dev/spidev1.1")).is_ok());
        assert!(matches!(ensure_spidev_owns(&sys, Path::new("/dev/spidev2.0")), Err(Error::NotFound(_))));
    }
}
