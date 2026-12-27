//! Linux socketcan（`PF_CAN` + `CAN_RAW`）的最小封装。
//!
//! 直接通过 libc 原始 FFI 实现，不依赖任何第三方 crate。经典 CAN（2.0B，≤8 字节）
//! 与 CAN FD（≤64 字节）统一用 `struct canfd_frame`（72 字节）收发：
//! 经典帧 `len ≤ 8` 且 `flags == 0`，FD 帧 `len ≤ 64`。
//!
//! 注意：本模块仅 Linux 可用。ID 编解码与帧编解码（`crate::id` / `crate::frame` /
//! `crate::motor`）为纯位运算，可在任意平台编译运行；本模块在非 Linux 平台上
//! 仍可通过编译（类型检查），但无法运行。

use std::ffi::CString;
use std::io;
use std::mem::size_of;
use std::os::raw::{c_char, c_int, c_uint, c_void};
use std::ptr;
use std::time::Duration;

// ---------------------------------------------------------------------------
// libc 符号
// ---------------------------------------------------------------------------
extern "C" {
    fn socket(domain: c_int, ty: c_int, protocol: c_int) -> c_int;
    fn close(fd: c_int) -> c_int;
    fn setsockopt(
        fd: c_int,
        level: c_int,
        optname: c_int,
        optval: *const c_void,
        optlen: u32,
    ) -> c_int;
    fn bind(fd: c_int, addr: *const SockAddrCan, len: u32) -> c_int;
    fn sendto(
        fd: c_int,
        buf: *const c_void,
        len: usize,
        flags: c_int,
        dest: *const SockAddrCan,
        destlen: u32,
    ) -> isize;
    fn recvfrom(
        fd: c_int,
        buf: *mut c_void,
        len: usize,
        flags: c_int,
        src: *mut SockAddrCan,
        srclen: *mut u32,
    ) -> isize;
    fn if_nametoindex(name: *const c_char) -> c_uint;
}

// ---------------------------------------------------------------------------
// 常量
// ---------------------------------------------------------------------------
const AF_CAN: c_int = 29;
const SOCK_RAW: c_int = 3;
const CAN_RAW: c_int = 1;
/// SOL_CAN_BASE(100) + CAN_RAW(1)。
const SOL_CAN_RAW: c_int = 101;
/// 打开 CAN FD 帧支持（socket 选项）。
const CAN_RAW_FD_FRAMES: c_int = 5;

const SOL_SOCKET: c_int = 1;
const SO_RCVTIMEO: c_int = 20;

/// 经典 CAN 帧的内核报文长度（`struct can_frame`）。
const CAN_MTU: usize = 16;
/// CAN FD 帧的内核报文长度（`struct canfd_frame`）。
const CANFD_MTU: usize = 72;

/// 扩展帧标志（置位表示 29-bit ID）。
pub const CAN_EFF_FLAG: u32 = 0x8000_0000;
/// 29-bit ID 的掩码（去掉 EFF/RTR/ERR 标志位）。
const CAN_EFF_MASK: u32 = 0x1FFF_FFFF;

/// CAN FD 标志：Bit Rate Switch（数据段切换波特率）。
pub const CANFD_BRS: u8 = 0x01;
/// CAN FD 标志：Error State Indicator。
pub const CANFD_ESI: u8 = 0x02;

// ---------------------------------------------------------------------------
// 与内核结构一一对应的 `#[repr(C)]` 布局
// ---------------------------------------------------------------------------

/// `struct sockaddr_can`（16 字节）。
#[repr(C)]
#[derive(Clone, Copy)]
struct SockAddrCan {
    can_family: u16,
    _pad: u16,
    can_ifindex: c_int,
    /// union can_addr：bind 时不用，保持零。
    _addr: [u32; 2],
}

/// `struct timeval`（64-bit Linux 上为两个 `long`）。
#[repr(C)]
#[derive(Clone, Copy)]
struct TimeVal {
    tv_sec: i64,
    tv_usec: i64,
}

/// `struct canfd_frame`（72 字节），经典帧与 FD 帧共用。
///
/// 布局：`can_id`(0) `len`(4) `flags`(5) `res0`(6) `res1`(7) `data`(8..72)。
#[repr(C)]
#[derive(Clone, Copy)]
struct CanFdFrame {
    can_id: u32,
    len: u8,
    flags: u8,
    _res0: u8,
    _res1: u8,
    data: [u8; 64],
}

// ---------------------------------------------------------------------------
// 帧
// ---------------------------------------------------------------------------

/// 一帧 CAN（2.0B 或 FD）消息，`id` 为纯 29-bit FRC 仲裁 ID（不含 EFF 标志）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanFrame {
    pub id: u32,
    pub data: [u8; 64],
    /// 有效数据长度（经典帧 ≤ 8，FD 帧 ≤ 64）。
    pub len: u8,
    /// CAN FD 标志（`CANFD_BRS` / `CANFD_ESI`），经典帧为 0。
    pub flags: u8,
}

impl CanFrame {
    /// 用 ID 与载荷构造一帧。`len > 8` 即视为 CAN FD 帧。
    pub fn new(id: u32, data: &[u8]) -> Self {
        assert!(data.len() <= 64, "CAN FD payload is at most 64 bytes");
        let mut buf = [0u8; 64];
        buf[..data.len()].copy_from_slice(data);
        Self { id: id & CAN_EFF_MASK, data: buf, len: data.len() as u8, flags: 0 }
    }

    /// 是否 CAN FD 帧（载荷超过 8 字节）。
    pub fn is_fd(&self) -> bool {
        self.len > 8
    }

    /// 带 EFF 标志的完整 32-bit 内核 ID。
    pub fn raw_id(&self) -> u32 {
        self.id | CAN_EFF_FLAG
    }
}

// ---------------------------------------------------------------------------
// socket
// ---------------------------------------------------------------------------

/// 一个绑定到指定 CAN 接口的 `CAN_RAW` socket。
pub struct CanSocket {
    fd: c_int,
}

impl CanSocket {
    /// 打开 `interface`（如 `"can0"`）并绑定。默认启用 CAN FD 帧。
    pub fn open(interface: &str) -> io::Result<Self> {
        let fd = unsafe { socket(AF_CAN, SOCK_RAW, CAN_RAW) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }

        // 打开 CAN FD 支持（忽略失败：旧内核可能不支持，仍可用于经典帧）。
        let enable: c_int = 1;
        unsafe {
            setsockopt(
                fd,
                SOL_CAN_RAW,
                CAN_RAW_FD_FRAMES,
                &enable as *const c_int as *const c_void,
                size_of::<c_int>() as u32,
            );
        }

        let sock = Self { fd };

        let name = CString::new(interface)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "interface name has NUL"))?;
        let index = unsafe { if_nametoindex(name.as_ptr()) };
        if index == 0 {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("no such network interface: {interface}"),
            ));
        }

        let addr = SockAddrCan {
            can_family: AF_CAN as u16,
            _pad: 0,
            can_ifindex: index as c_int,
            _addr: [0; 2],
        };
        let rc = unsafe { bind(fd, &addr as *const SockAddrCan, size_of::<SockAddrCan>() as u32) };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }

        Ok(sock)
    }

    /// 设置接收超时（`recv` 超时返回 `WouldBlock`）。
    pub fn set_recv_timeout(&self, d: Duration) -> io::Result<()> {
        let tv = TimeVal {
            tv_sec: d.as_secs() as i64,
            tv_usec: d.subsec_micros() as i64,
        };
        let rc = unsafe {
            setsockopt(
                self.fd,
                SOL_SOCKET,
                SO_RCVTIMEO,
                &tv as *const TimeVal as *const c_void,
                size_of::<TimeVal>() as u32,
            )
        };
        if rc < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// 发送一帧。
    pub fn send(&self, frame: &CanFrame) -> io::Result<()> {
        if frame.len > 64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame payload too long",
            ));
        }

        let mut raw = CanFdFrame {
            can_id: frame.raw_id(),
            len: frame.len,
            flags: frame.flags,
            _res0: 0,
            _res1: 0,
            data: [0u8; 64],
        };
        raw.data[..frame.len as usize].copy_from_slice(&frame.data[..frame.len as usize]);

        // 内核按报文长度区分帧类型：16 = 经典，72 = FD。
        let total = if frame.is_fd() { CANFD_MTU } else { CAN_MTU };
        let n = unsafe {
            sendto(
                self.fd,
                &raw as *const CanFdFrame as *const c_void,
                total,
                0,
                ptr::null(),
                0,
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// 阻塞接收一帧（受 `set_recv_timeout` 影响）。
    pub fn recv(&self, frame: &mut CanFrame) -> io::Result<()> {
        let mut raw = CanFdFrame {
            can_id: 0,
            len: 0,
            flags: 0,
            _res0: 0,
            _res1: 0,
            data: [0u8; 64],
        };
        let n = unsafe {
            recvfrom(
                self.fd,
                &mut raw as *mut CanFdFrame as *mut c_void,
                CANFD_MTU,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        if n < 0 {
            return Err(io::Error::last_os_error());
        }

        frame.id = raw.can_id & CAN_EFF_MASK;
        frame.len = raw.len;
        frame.flags = raw.flags;
        frame.data = [0u8; 64];
        frame.data[..frame.len as usize].copy_from_slice(&raw.data[..frame.len as usize]);
        Ok(())
    }
}

impl Drop for CanSocket {
    fn drop(&mut self) {
        unsafe {
            close(self.fd);
        }
    }
}

/// 解析 `can_id` 的调试辅助：返回 `<device_type>/<manufacturer>/<class>.<index>@<dev>`。
#[allow(dead_code)]
pub fn describe_id(id: u32) -> String {
    let c = crate::id::CanId::decode(id);
    format!(
        "dt{} mfr{} class{}.{} dev{}",
        c.device_type, c.manufacturer, c.api_class, c.api_index, c.device_id
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kernel_layouts_match() {
        // 与 Linux 内核 ABI 保持一致，防止 FFI 布局错误。
        assert_eq!(size_of::<SockAddrCan>(), 16);
        assert_eq!(size_of::<CanFdFrame>(), 72);
    }
}
