//! The `/dev/rpmsg*` backend: an [`M0Channel`] over Linux's `rpmsg_char`.
//!
//! The board's kernel (Rockchip 6.1) splits user-space rpmsg in two:
//! `rpmsg_ctrl` makes `/dev/rpmsg_ctrlN` for each rpmsg device, and
//! `rpmsg_char` makes one `/dev/rpmsgN` per endpoint. An endpoint device
//! appears either when a program asks `rpmsg_ctrlN` for one
//! (`RPMSG_CREATE_EPT_IOCTL`), or when the remote announces a channel named
//! `rpmsg-raw` (since 5.18 `rpmsg_char` binds that name itself). Older
//! kernels had both in `rpmsg_char`, with the same ioctl and the same sysfs
//! files, so this works on either.
//!
//! The M0 announces `rpmsg-raw` only after Linux's first kick, and Linux
//! kicks only when it sends; so on a fresh boot the announced device cannot
//! exist yet, and [`RpmsgChannel::open`] makes one through the control
//! device: name `rpmsg-raw`, source "any" (the kernel picks a free address,
//! 1024 or above, which is what the M0 then learns as `a7_addr`),
//! destination 30, the M0's endpoint. A device that already matches (the
//! announced one, or one a previous run made) is opened instead.
//!
//! One `read()` is one message and one `write()` sends one; the device is
//! opened non-blocking, so a read with nothing queued is `Ok(None)` and a
//! write with every transmit buffer in use fails with `EAGAIN`/`ENOMEM`
//! rather than waiting 15 s inside the kernel ([`is_busy`]).

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::M0Channel;

/// The channel name the M0 announces and `rpmsg_char` binds to
/// (`CATM0_RPMSG_NAME`).
pub const EPT_NAME: &str = "rpmsg-raw";
/// The M0's endpoint address (`CATM0_RPMSG_EPT_ADDR`).
pub const M0_ADDR: u32 = 30;
/// `RPMSG_ADDR_ANY`: let the kernel choose our address.
pub const ADDR_ANY: u32 = u32::MAX;
pub const CTRL_DEV: &str = "/dev/rpmsg_ctrl0";
pub const SYS_CLASS: &str = "/sys/class/rpmsg";
pub const DEV_DIR: &str = "/dev";
/// The largest rpmsg payload Linux carries (512-byte buffers, 16 of header).
pub const MAX_MSG: usize = 496;

const O_NONBLOCK: i32 = 0o4000; // the same on arm and x86
const EAGAIN: i32 = 11;
const ENOMEM: i32 = 12;
const EBUSY: i32 = 16;

/// An endpoint device as sysfs describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    /// `rpmsgN`.
    pub dev: String,
    pub name: String,
    pub src: u32,
    pub dst: u32,
}

impl Endpoint {
    /// Ours to use: the M0's channel name and its address.
    pub fn is_m0(&self) -> bool {
        self.name == EPT_NAME && self.dst == M0_ADDR
    }
}

/// The endpoint devices under `class_dir` (`/sys/class/rpmsg`), in number
/// order. Control devices are skipped. `src`/`dst` are printed with `%d`, so
/// "any" reads as -1.
pub fn endpoints(class_dir: &Path) -> Vec<Endpoint> {
    let Ok(dir) = fs::read_dir(class_dir) else { return Vec::new() };
    let mut v: Vec<(u32, Endpoint)> = dir
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let dev = e.file_name().to_string_lossy().into_owned();
            let n: u32 = dev.strip_prefix("rpmsg")?.parse().ok()?;
            let read = |f: &str| fs::read_to_string(e.path().join(f)).ok().map(|s| s.trim().to_string());
            let addr = |f: &str| read(f).and_then(|s| s.parse::<i64>().ok()).map(|a| a as u32);
            Some((n, Endpoint { name: read("name")?, src: addr("src")?, dst: addr("dst")?, dev }))
        })
        .collect();
    v.sort_by_key(|(n, _)| *n);
    v.into_iter().map(|(_, e)| e).collect()
}

/// Whether a send failed only because no transmit buffer was free: the M0
/// has not taken the earlier ones yet. The device stays usable.
pub fn is_busy(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::WouldBlock || matches!(e.raw_os_error(), Some(EAGAIN) | Some(ENOMEM))
}

fn open_dev(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).custom_flags(O_NONBLOCK).open(path)
}

/// Where to look; the defaults are the board's.
#[derive(Debug, Clone)]
pub struct Paths {
    pub ctrl: PathBuf,
    pub sys_class: PathBuf,
    pub dev_dir: PathBuf,
}

impl Default for Paths {
    fn default() -> Self {
        Paths { ctrl: CTRL_DEV.into(), sys_class: SYS_CLASS.into(), dev_dir: DEV_DIR.into() }
    }
}

/// An open endpoint device talking to the M0.
#[derive(Debug)]
pub struct RpmsgChannel {
    file: File,
    path: PathBuf,
    /// Made through the control device by us: destroyed again on drop.
    created: bool,
}

impl RpmsgChannel {
    /// Open the M0's endpoint device, making one if none exists. A device
    /// another process holds (the kernel allows one opener) is passed over.
    pub fn open(p: &Paths) -> io::Result<Self> {
        let mut last = None;
        for ep in endpoints(&p.sys_class).into_iter().filter(Endpoint::is_m0) {
            let path = p.dev_dir.join(&ep.dev);
            match open_dev(&path) {
                Ok(file) => return Ok(RpmsgChannel { file, path, created: false }),
                Err(e) => last = Some(e),
            }
        }
        if let Some(e) = &last {
            if e.raw_os_error() == Some(EBUSY) {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "the M0's rpmsg device is held by another program (only one may own it: use `catalyst-m0 ping`)",
                ));
            }
        }
        Self::create(p)
    }

    fn create(p: &Paths) -> io::Result<Self> {
        let before: BTreeSet<String> = endpoints(&p.sys_class).into_iter().map(|e| e.dev).collect();
        let ctrl = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&p.ctrl)
            .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", p.ctrl.display())))?;
        sys::create_ept(ctrl.as_raw_fd(), EPT_NAME, ADDR_ANY, M0_ADDR)
            .map_err(|e| io::Error::new(e.kind(), format!("RPMSG_CREATE_EPT_IOCTL on {}: {e}", p.ctrl.display())))?;
        drop(ctrl);
        // The ioctl registers the device before it returns; devtmpfs may
        // take a moment to show the node.
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            let new = endpoints(&p.sys_class).into_iter().find(|e| e.is_m0() && !before.contains(&e.dev));
            if let Some(ep) = new {
                let path = p.dev_dir.join(&ep.dev);
                match open_dev(&path) {
                    Ok(file) => return Ok(RpmsgChannel { file, path, created: true }),
                    Err(e) if e.kind() == io::ErrorKind::NotFound && Instant::now() < deadline => {}
                    Err(e) => return Err(io::Error::new(e.kind(), format!("{}: {e}", path.display()))),
                }
            } else if Instant::now() >= deadline {
                return Err(io::Error::other("endpoint created, but no rpmsg-raw device for address 30 appeared in sysfs"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether this run made the device (and so removes it when dropped).
    pub fn created(&self) -> bool {
        self.created
    }
}

impl AsRawFd for RpmsgChannel {
    fn as_raw_fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

impl M0Channel for RpmsgChannel {
    type Error = io::Error;

    fn send_frame(&mut self, frame: &[u8]) -> io::Result<()> {
        if frame.len() > MAX_MSG {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "frame longer than one rpmsg buffer"));
        }
        let n = self.file.write(frame)?;
        if n != frame.len() {
            return Err(io::Error::new(io::ErrorKind::WriteZero, "rpmsg write was cut short"));
        }
        Ok(())
    }

    fn recv_frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut buf = [0u8; MAX_MSG + 16];
        match self.file.read(&mut buf) {
            Ok(0) => Ok(None),
            Ok(n) => Ok(Some(buf[..n].to_vec())),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted => Ok(None),
            Err(e) => Err(e),
        }
    }
}

impl Drop for RpmsgChannel {
    fn drop(&mut self) {
        if self.created {
            // Best effort: a device left behind is found and reused next time.
            let _ = sys::destroy_ept(self.file.as_raw_fd());
        }
    }
}

/// Wait up to `timeout_ms` (-1: forever) for any of `fds` to be readable;
/// returns which are (an error or hang-up counts: the read reports it).
pub fn poll_readable(fds: &[RawFd], timeout_ms: i32) -> io::Result<Vec<bool>> {
    sys::poll_in(fds, timeout_ms)
}

/// Make SIGTERM and SIGINT set a flag ([`stop_requested`]) instead of
/// ending the process, so a stopping daemon can remove its endpoint.
pub fn catch_stop_signals() {
    sys::catch_stop_signals();
}

pub fn stop_requested() -> bool {
    sys::STOP.load(std::sync::atomic::Ordering::Relaxed)
}

/// The system calls std does not wrap. This is the crate's only unsafe
/// code: each call passes plain integers or a pointer to a live, correctly
/// sized `#[repr(C)]` value that the kernel only reads or fills.
#[allow(unsafe_code)]
mod sys {
    use std::io;
    use std::os::raw::{c_int, c_short, c_ulong};
    use std::sync::atomic::{AtomicBool, Ordering};

    extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn poll(fds: *mut PollFd, nfds: c_ulong, timeout: c_int) -> c_int;
        fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> usize;
    }

    /// `struct rpmsg_endpoint_info` (include/uapi/linux/rpmsg.h).
    #[repr(C)]
    pub struct EndpointInfo {
        pub name: [u8; 32],
        pub src: u32,
        pub dst: u32,
    }

    /// `_IOC(dir, type, nr, size)` as asm-generic (arm and x86) lays it out.
    const fn ioc(dir: c_ulong, ty: c_ulong, nr: c_ulong, size: usize) -> c_ulong {
        (dir << 30) | ((size as c_ulong) << 16) | (ty << 8) | nr
    }
    /// `_IOW(0xb5, 0x1, struct rpmsg_endpoint_info)`.
    pub const RPMSG_CREATE_EPT_IOCTL: c_ulong = ioc(1, 0xb5, 1, std::mem::size_of::<EndpointInfo>());
    /// `_IO(0xb5, 0x2)`.
    pub const RPMSG_DESTROY_EPT_IOCTL: c_ulong = ioc(0, 0xb5, 2, 0);

    fn check(r: c_int) -> io::Result<c_int> {
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(r)
        }
    }

    pub fn endpoint_info(name: &str, src: u32, dst: u32) -> EndpointInfo {
        let mut info = EndpointInfo { name: [0; 32], src, dst };
        let n = name.len().min(31); // stays NUL-terminated
        info.name[..n].copy_from_slice(&name.as_bytes()[..n]);
        info
    }

    pub fn create_ept(ctrl_fd: c_int, name: &str, src: u32, dst: u32) -> io::Result<()> {
        let info = endpoint_info(name, src, dst);
        // SAFETY: `info` is a live EndpointInfo with the kernel's layout; the
        // kernel copies it in (_IOW) and keeps no pointer.
        check(unsafe { ioctl(ctrl_fd, RPMSG_CREATE_EPT_IOCTL, &info as *const EndpointInfo) }).map(|_| ())
    }

    pub fn destroy_ept(ept_fd: c_int) -> io::Result<()> {
        // SAFETY: an argument-less ioctl on a descriptor we own.
        check(unsafe { ioctl(ept_fd, RPMSG_DESTROY_EPT_IOCTL) }).map(|_| ())
    }

    #[repr(C)]
    struct PollFd {
        fd: c_int,
        events: c_short,
        revents: c_short,
    }
    const POLLIN: c_short = 0x1;
    const POLLERR: c_short = 0x8;
    const POLLHUP: c_short = 0x10;
    const POLLNVAL: c_short = 0x20;

    pub fn poll_in(fds: &[c_int], timeout_ms: c_int) -> io::Result<Vec<bool>> {
        let mut p: Vec<PollFd> = fds.iter().map(|&fd| PollFd { fd, events: POLLIN, revents: 0 }).collect();
        // SAFETY: `p` is a live array of `p.len()` pollfds the kernel fills.
        match check(unsafe { poll(p.as_mut_ptr(), p.len() as c_ulong, timeout_ms) }) {
            Ok(_) => Ok(p.iter().map(|x| x.revents & (POLLIN | POLLERR | POLLHUP | POLLNVAL) != 0).collect()),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(vec![false; fds.len()]),
            Err(e) => Err(e),
        }
    }

    pub static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_stop(_: c_int) {
        // Only an atomic store: async-signal-safe.
        STOP.store(true, Ordering::Relaxed);
    }

    pub fn catch_stop_signals() {
        const SIGINT: c_int = 2;
        const SIGTERM: c_int = 15;
        // SAFETY: installs a handler that only stores to an atomic.
        unsafe {
            signal(SIGINT, on_stop);
            signal(SIGTERM, on_stop);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn ioctl_numbers_match_the_kernel_header() {
            assert_eq!(std::mem::size_of::<EndpointInfo>(), 40);
            assert_eq!(RPMSG_CREATE_EPT_IOCTL, 0x4028_b501);
            assert_eq!(RPMSG_DESTROY_EPT_IOCTL, 0xb502);
        }

        #[test]
        fn endpoint_name_is_nul_terminated() {
            let i = endpoint_info("rpmsg-raw", u32::MAX, 30);
            assert_eq!(&i.name[..10], b"rpmsg-raw\0");
            assert_eq!((i.src, i.dst), (u32::MAX, 30));
            let long = endpoint_info(&"x".repeat(40), 1, 2);
            assert_eq!(long.name[31], 0);
        }

        #[test]
        fn poll_sees_a_readable_pipe_and_times_out_on_an_empty_one() {
            use std::io::Write;
            use std::os::unix::io::AsRawFd;
            use std::os::unix::net::UnixStream;
            let (mut a, b) = UnixStream::pair().unwrap();
            assert_eq!(poll_in(&[b.as_raw_fd()], 0).unwrap(), [false]);
            a.write_all(b"x").unwrap();
            assert_eq!(poll_in(&[b.as_raw_fd()], 1000).unwrap(), [true]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("m0-link-rpmsg-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tmp(p)
        }
        fn ept(&self, dev: &str, name: &str, src: &str, dst: &str) {
            let d = self.0.join("class").join(dev);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("name"), format!("{name}\n")).unwrap();
            fs::write(d.join("src"), format!("{src}\n")).unwrap();
            fs::write(d.join("dst"), format!("{dst}\n")).unwrap();
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn sysfs_endpoints_are_read_in_number_order_and_any_is_minus_one() {
        let t = Tmp::new("list");
        fs::create_dir_all(t.0.join("class/rpmsg_ctrl0")).unwrap();
        t.ept("rpmsg10", "rpmsg-raw", "-1", "30");
        t.ept("rpmsg2", "rpmsg-raw", "1024", "30");
        t.ept("rpmsg0", "rpmsg-openamp-demo-channel", "1025", "31");
        let v = endpoints(&t.0.join("class"));
        assert_eq!(v.iter().map(|e| e.dev.as_str()).collect::<Vec<_>>(), ["rpmsg0", "rpmsg2", "rpmsg10"]);
        assert_eq!(v[2].src, ADDR_ANY);
        assert_eq!(v.iter().filter(|e| e.is_m0()).count(), 2);
        assert!(endpoints(&t.0.join("missing")).is_empty());
    }

    #[test]
    fn an_existing_m0_device_is_opened_without_the_control_device() {
        let t = Tmp::new("open");
        t.ept("rpmsg0", "something-else", "1024", "40");
        t.ept("rpmsg3", "rpmsg-raw", "-1", "30");
        fs::create_dir_all(t.0.join("dev")).unwrap();
        fs::write(t.0.join("dev/rpmsg3"), b"").unwrap();
        let p = Paths { ctrl: t.0.join("dev/no-ctrl"), sys_class: t.0.join("class"), dev_dir: t.0.join("dev") };
        let c = RpmsgChannel::open(&p).unwrap();
        assert_eq!(c.path(), t.0.join("dev/rpmsg3"));
        assert!(!c.created(), "not ours: never destroyed");
    }

    #[test]
    fn without_a_device_or_control_device_open_fails_with_the_reason() {
        let t = Tmp::new("none");
        let p = Paths { ctrl: t.0.join("rpmsg_ctrl0"), sys_class: t.0.join("class"), dev_dir: t.0.join("dev") };
        let e = RpmsgChannel::open(&p).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(e.to_string().contains("rpmsg_ctrl0"), "{e}");
    }

    #[test]
    fn busy_means_no_buffer_not_a_dead_device() {
        assert!(is_busy(&io::Error::from_raw_os_error(EAGAIN)));
        assert!(is_busy(&io::Error::from_raw_os_error(ENOMEM)));
        assert!(!is_busy(&io::Error::from_raw_os_error(32))); // EPIPE: the endpoint is gone
    }
}
