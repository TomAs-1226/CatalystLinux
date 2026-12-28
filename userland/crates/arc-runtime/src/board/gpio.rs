//! GPIO lines by name through the kernel's GPIO character device, **uAPI v1**
//! — the ABI libgpiod 1.x speaks, which is what the Arc ships.
//!
//! Why v1 and why not link libgpiod: the board's kernel (Rockchip's 6.1
//! from armbian/linux-rockchip, `CONFIG_GPIO_CDEV=y` with the default
//! `CONFIG_GPIO_CDEV_V1=y`) offers both v1 and v2, but the image is built
//! with libgpiod 1.x because the Bootlin musl toolchain's kernel headers
//! (5.4) predate v2 (5.10). Using the v1 ioctls directly is exactly what
//! libgpiod 1.x's `gpiofind`/`gpioget`/`gpioset` do on the board, so if those
//! tools work this does too — and there is no C library to cross-link.
//!
//! The calls used (include/uapi/linux/gpio.h, v1 section):
//! `GPIO_GET_CHIPINFO_IOCTL` and `GPIO_GET_LINEINFO_IOCTL` to find a line
//! by name, `GPIO_GET_LINEHANDLE_IOCTL` to request it as an input or an
//! output, `GPIOHANDLE_GET/SET_LINE_VALUES_IOCTL` to read or drive it.
//! A requested line is held until the handle is dropped (its fd closed).

/// `ioctl` numbers as asm-generic encodes them (ARM and x86 alike).
const fn ioc(dir: u32, nr: u32, size: usize) -> u32 {
    (dir << 30) | ((size as u32) << 16) | (0xB4 << 8) | nr
}
const IOC_READ: u32 = 2;
const IOC_RW: u32 = 3;

/// The longest name the kernel keeps (`GPIO_MAX_NAME_SIZE`).
pub const NAME_SIZE: usize = 32;
/// Lines one handle may hold (`GPIOHANDLES_MAX`).
pub const HANDLES_MAX: usize = 64;

pub const GPIOHANDLE_REQUEST_INPUT: u32 = 1 << 0;
pub const GPIOHANDLE_REQUEST_OUTPUT: u32 = 1 << 1;
/// `struct gpioline_info.flags`: the line is in use (by a driver or another program).
pub const GPIOLINE_FLAG_KERNEL: u32 = 1 << 0;

/// `struct gpiochip_info`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ChipInfo {
    pub name: [u8; NAME_SIZE],
    pub label: [u8; NAME_SIZE],
    pub lines: u32,
}

/// `struct gpioline_info`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LineInfo {
    pub line_offset: u32,
    pub flags: u32,
    pub name: [u8; NAME_SIZE],
    pub consumer: [u8; NAME_SIZE],
}

/// `struct gpiohandle_request`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HandleRequest {
    pub lineoffsets: [u32; HANDLES_MAX],
    pub flags: u32,
    pub default_values: [u8; HANDLES_MAX],
    pub consumer_label: [u8; NAME_SIZE],
    pub lines: u32,
    pub fd: i32,
}

/// `struct gpiohandle_data`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HandleData {
    pub values: [u8; HANDLES_MAX],
}

pub const GPIO_GET_CHIPINFO_IOCTL: u32 = ioc(IOC_READ, 0x01, std::mem::size_of::<ChipInfo>());
pub const GPIO_GET_LINEINFO_IOCTL: u32 = ioc(IOC_RW, 0x02, std::mem::size_of::<LineInfo>());
pub const GPIO_GET_LINEHANDLE_IOCTL: u32 = ioc(IOC_RW, 0x03, std::mem::size_of::<HandleRequest>());
pub const GPIOHANDLE_GET_LINE_VALUES_IOCTL: u32 = ioc(IOC_RW, 0x08, std::mem::size_of::<HandleData>());
pub const GPIOHANDLE_SET_LINE_VALUES_IOCTL: u32 = ioc(IOC_RW, 0x09, std::mem::size_of::<HandleData>());

/// A NUL-padded kernel string as text.
pub fn c_name(raw: &[u8]) -> String {
    let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..end]).into_owned()
}

/// `text` as a NUL-terminated, NUL-padded kernel string (cut to fit).
pub fn to_c_name(text: &str) -> [u8; NAME_SIZE] {
    let mut out = [0u8; NAME_SIZE];
    let bytes = text.as_bytes();
    let n = bytes.len().min(NAME_SIZE - 1);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

/// `gpiochip3` sorts after `gpiochip2` and before `gpiochip10`.
pub fn chip_number(file_name: &str) -> Option<u32> {
    file_name.strip_prefix("gpiochip")?.parse().ok()
}

#[cfg(target_os = "linux")]
pub use cdev::{find_line, LineHandle};

#[cfg(target_os = "linux")]
mod cdev {
    use std::fs::File;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_int, c_ulong};
    use std::path::{Path, PathBuf};

    use super::*;
    use crate::{Error, Result};

    extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    }

    fn last_err(what: String) -> Error {
        Error::new(format!("{what}: {}", std::io::Error::last_os_error()))
    }

    /// Find the line called `name` on the `/dev/gpiochip*` under `dev_root`:
    /// (its chip's path, its offset, whether something already holds it).
    pub fn find_line(dev_root: &Path, name: &str) -> Result<(PathBuf, u32, Option<String>)> {
        let mut chips: Vec<(u32, PathBuf)> = std::fs::read_dir(dev_root)
            .map_err(|e| Error::new(format!("{}: {e}", dev_root.display())))?
            .flatten()
            .filter_map(|e| Some((chip_number(&e.file_name().to_string_lossy())?, e.path())))
            .collect();
        chips.sort();
        if chips.is_empty() {
            return Err(Error::new(format!("no GPIO chips in {}", dev_root.display())));
        }
        for (_, path) in chips {
            let file = File::open(&path).map_err(|e| Error::new(format!("{}: {e}", path.display())))?;
            let mut info = ChipInfo { name: [0; NAME_SIZE], label: [0; NAME_SIZE], lines: 0 };
            // SAFETY: a live, correctly sized struct for the ioctl's number.
            if unsafe { ioctl(file.as_raw_fd(), GPIO_GET_CHIPINFO_IOCTL as c_ulong, &mut info as *mut ChipInfo) } < 0 {
                return Err(last_err(format!("{}: GPIO_GET_CHIPINFO", path.display())));
            }
            for offset in 0..info.lines {
                let mut li = LineInfo { line_offset: offset, flags: 0, name: [0; NAME_SIZE], consumer: [0; NAME_SIZE] };
                // SAFETY: as above.
                if unsafe { ioctl(file.as_raw_fd(), GPIO_GET_LINEINFO_IOCTL as c_ulong, &mut li as *mut LineInfo) } < 0 {
                    return Err(last_err(format!("{}: GPIO_GET_LINEINFO {offset}", path.display())));
                }
                if c_name(&li.name) == name {
                    let holder = (li.flags & GPIOLINE_FLAG_KERNEL != 0).then(|| c_name(&li.consumer));
                    return Ok((path, offset, holder));
                }
            }
        }
        Err(Error::new(format!("no GPIO line named `{name}` (see `gpioinfo`)")))
    }

    /// One requested line, held until dropped.
    pub struct LineHandle {
        fd: OwnedFd,
        pub name: String,
        pub output: bool,
    }

    impl LineHandle {
        /// Request the line `name` as an input, or as an output starting at
        /// `initial`. A line something else holds is a clear error naming it.
        pub fn request(dev_root: &Path, name: &str, output: bool, initial: bool) -> Result<LineHandle> {
            let (chip, offset, holder) = find_line(dev_root, name)?;
            if let Some(h) = holder {
                let by = if h.is_empty() { "the kernel".to_owned() } else { format!("`{h}`") };
                return Err(Error::new(format!("GPIO line `{name}` is already in use by {by}")));
            }
            let file = File::open(&chip).map_err(|e| Error::new(format!("{}: {e}", chip.display())))?;
            let mut req = HandleRequest {
                lineoffsets: [0; HANDLES_MAX],
                flags: if output { GPIOHANDLE_REQUEST_OUTPUT } else { GPIOHANDLE_REQUEST_INPUT },
                default_values: [0; HANDLES_MAX],
                consumer_label: to_c_name("arc-run"),
                lines: 1,
                fd: -1,
            };
            req.lineoffsets[0] = offset;
            req.default_values[0] = u8::from(initial);
            // SAFETY: a live, correctly sized struct for the ioctl's number.
            if unsafe { ioctl(file.as_raw_fd(), GPIO_GET_LINEHANDLE_IOCTL as c_ulong, &mut req as *mut HandleRequest) } < 0
                || req.fd < 0
            {
                return Err(last_err(format!("GPIO line `{name}`: request")));
            }
            // SAFETY: the kernel just gave us this fd; nothing else owns it.
            let fd = unsafe { OwnedFd::from_raw_fd(req.fd) };
            Ok(LineHandle { fd, name: name.to_owned(), output })
        }

        pub fn get(&self) -> Result<bool> {
            let mut data = HandleData { values: [0; HANDLES_MAX] };
            // SAFETY: as above.
            if unsafe { ioctl(self.fd.as_raw_fd(), GPIOHANDLE_GET_LINE_VALUES_IOCTL as c_ulong, &mut data as *mut HandleData) } < 0 {
                return Err(last_err(format!("GPIO line `{}`: read", self.name)));
            }
            Ok(data.values[0] != 0)
        }

        pub fn set(&self, on: bool) -> Result<()> {
            let mut data = HandleData { values: [0; HANDLES_MAX] };
            data.values[0] = u8::from(on);
            // SAFETY: as above.
            if unsafe { ioctl(self.fd.as_raw_fd(), GPIOHANDLE_SET_LINE_VALUES_IOCTL as c_ulong, &mut data as *mut HandleData) } < 0 {
                return Err(last_err(format!("GPIO line `{}`: write", self.name)));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn struct_sizes_and_ioctl_numbers_match_the_kernel() {
        assert_eq!(std::mem::size_of::<ChipInfo>(), 68);
        assert_eq!(std::mem::size_of::<LineInfo>(), 72);
        assert_eq!(std::mem::size_of::<HandleRequest>(), 364);
        assert_eq!(std::mem::size_of::<HandleData>(), 64);
        // The values <linux/gpio.h> gives on armhf and x86_64 alike.
        assert_eq!(GPIO_GET_CHIPINFO_IOCTL, 0x8044_B401);
        assert_eq!(GPIO_GET_LINEINFO_IOCTL, 0xC048_B402);
        assert_eq!(GPIO_GET_LINEHANDLE_IOCTL, 0xC16C_B403);
        assert_eq!(GPIOHANDLE_GET_LINE_VALUES_IOCTL, 0xC040_B408);
        assert_eq!(GPIOHANDLE_SET_LINE_VALUES_IOCTL, 0xC040_B409);
    }

    #[test]
    fn kernel_strings() {
        let mut raw = [0u8; NAME_SIZE];
        raw[..3].copy_from_slice(b"DI1");
        assert_eq!(c_name(&raw), "DI1");
        assert_eq!(c_name(&to_c_name("arc-run")), "arc-run");
        let long = "x".repeat(40);
        let c = to_c_name(&long);
        assert_eq!(c[NAME_SIZE - 1], 0, "always NUL-terminated");
        assert_eq!(c_name(&c).len(), NAME_SIZE - 1);
        assert_eq!(c_name(b"no-nul"), "no-nul");
    }

    #[test]
    fn chips_sort_by_number() {
        assert_eq!(chip_number("gpiochip10"), Some(10));
        assert_eq!(chip_number("gpiochip"), None);
        assert_eq!(chip_number("spidev1.0"), None);
    }
}
