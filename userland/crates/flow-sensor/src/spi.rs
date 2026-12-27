//! SPI 传输层：`Transport` trait 与 Linux spidev 实现。
//!
//! PMW3901 通过 4 线 SPI（模式 3，CPOL=1/CPHA=1，最高 2 MHz）通信：
//! - 读寄存器：发 `addr & 0x7F`（最高位 0），再发一个哑元字节，从 MISO 收回数据；
//! - 写寄存器：发 `addr | 0x80`（最高位 1），紧跟数据字节。
//!
//! 一次读写都用**单次** `SPI_IOC_MESSAGE`（2 字节、全双工）完成，保证片选在
//! 两个字节之间不被拉高——PMW3901 的时序要求地址字节与数据字节之间 CS 保持低。
//!
//! spidev 传输层只在 Linux 编译；`Transport` trait 让驱动核心与具体硬件解耦，
//! 因此在开发机（非 Linux）上也能编译并跑纯逻辑的单测。

use std::io;

/// 传输层错误。
#[derive(Debug)]
pub enum Error {
    /// 底层 IO 错误（打开设备、ioctl 失败等）。
    Io(io::Error),
    /// 读回的 Product_ID 不是 0x49，说明 SPI 没通或接的不是 PMW3901。
    WrongProductId { got: u8 },
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Io(e) => write!(f, "spi io error: {e}"),
            Error::WrongProductId { got } => {
                write!(f, "unexpected product id 0x{got:02X} (expected 0x49)")
            }
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

/// 最小 SPI 传输能力：驱动核心只依赖这两个方法。
pub trait Transport {
    /// 读一个寄存器（内部处理读/写位与哑元字节）。
    fn read(&mut self, reg: u8) -> Result<u8, Error>;
    /// 写一个寄存器（内部处理读/写位）。
    fn write(&mut self, reg: u8, value: u8) -> Result<(), Error>;
}

// ----------------------------------------------------------------- Linux ---

#[cfg(target_os = "linux")]
mod imp {
    use super::{Error, Transport};
    use std::fs::{File, OpenOptions};
    use std::io;
    use std::os::unix::io::AsRawFd;

    /// `struct spi_ioc_transfer`（`linux/spi/spidev.h`），大小 32 字节。
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SpiIocTransfer {
        tx_buf: u64,
        rx_buf: u64,
        len: u32,
        speed_hz: u32,
        delay_usecs: u16,
        bits_per_word: u8,
        cs_change: u8,
        tx_nbits: u8,
        rx_nbits: u8,
        word_delay_usecs: u8,
        pad: u8,
    }

    const SPI_IOC_MAGIC: u64 = b'k' as u64;

    // ioctl 方向位：写 = 1 << 30，读 = 2 << 30。
    const IOC_WRITE: u64 = 1 << 30;

    /// 组装 `_IOW` 型 ioctl 请求码：`_IOW(magic, nr, size)`。
    const fn ioc_write(magic: u64, nr: u64, size: u64) -> u64 {
        IOC_WRITE | (size << 16) | (magic << 8) | nr
    }

    /// `SPI_IOC_MESSAGE(1)`：一次一条 transfer。
    const fn spi_ioc_message(n: u64) -> u64 {
        ioc_write(SPI_IOC_MAGIC, 0, n * std::mem::size_of::<SpiIocTransfer>() as u64)
    }

    /// `SPI_IOC_WR_MODE`（u8）。
    const fn spi_ioc_wr_mode() -> u64 {
        ioc_write(SPI_IOC_MAGIC, 1, std::mem::size_of::<u8>() as u64)
    }

    /// `SPI_IOC_WR_BITS_PER_WORD`（u8）。
    const fn spi_ioc_wr_bits_per_word() -> u64 {
        ioc_write(SPI_IOC_MAGIC, 3, std::mem::size_of::<u8>() as u64)
    }

    /// `SPI_IOC_WR_MAX_SPEED_HZ`（u32）。
    const fn spi_ioc_wr_max_speed_hz() -> u64 {
        ioc_write(SPI_IOC_MAGIC, 4, std::mem::size_of::<u32>() as u64)
    }

    /// SPI 模式 3：CPOL=1（空闲时钟为高）+ CPHA=1（第二个边沿采样）。
    const SPI_MODE_3: u8 = 0x03;

    /// 通过 `/dev/spidevX.Y` 访问的 spidev 传输层。
    pub struct SpiDev {
        file: File,
        speed_hz: u32,
    }

    impl SpiDev {
        /// 打开 spidev 设备并配置模式 3、8 bit、指定速率。
        ///
        /// `path` 形如 `/dev/spidev1.1`，`speed_hz` 通常为 2_000_000。
        pub fn open(path: &str, speed_hz: u32) -> Result<Self, Error> {
            let file = OpenOptions::new().read(true).write(true).open(path)?;
            let fd = file.as_raw_fd();

            // 模式 3（CPOL=1, CPHA=1）。
            let mode: u8 = SPI_MODE_3;
            if unsafe { libc::ioctl(fd, spi_ioc_wr_mode() as libc::c_ulong, &mode) } < 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
            // 8 bit / 字。
            let bpw: u8 = 8;
            if unsafe { libc::ioctl(fd, spi_ioc_wr_bits_per_word() as libc::c_ulong, &bpw) } < 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
            // 时钟速率。
            if unsafe { libc::ioctl(fd, spi_ioc_wr_max_speed_hz() as libc::c_ulong, &speed_hz) } < 0
            {
                return Err(Error::Io(io::Error::last_os_error()));
            }

            Ok(SpiDev { file, speed_hz })
        }

        /// 以 2 MHz（数据手册推荐值）打开。
        pub fn open_2mhz(path: &str) -> Result<Self, Error> {
            Self::open(path, 2_000_000)
        }

        /// 一次全双工 transfer：`tx` 写到 MOSI，同时 `rx` 从 MISO 收。
        fn transfer(&mut self, tx: &[u8], rx: &mut [u8]) -> Result<(), Error> {
            let mut tr = SpiIocTransfer {
                tx_buf: tx.as_ptr() as u64,
                rx_buf: rx.as_ptr() as u64,
                len: tx.len().min(rx.len()) as u32,
                speed_hz: self.speed_hz,
                delay_usecs: 0,
                bits_per_word: 8,
                cs_change: 0,
                tx_nbits: 0,
                rx_nbits: 0,
                word_delay_usecs: 0,
                pad: 0,
            };
            let fd = self.file.as_raw_fd();
            if unsafe { libc::ioctl(fd, spi_ioc_message(1) as libc::c_ulong, &mut tr) } < 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
            Ok(())
        }
    }

    impl Transport for SpiDev {
        fn read(&mut self, reg: u8) -> Result<u8, Error> {
            // 地址最高位清 0 = 读；第二字节为哑元，数据从 MISO[1] 收回。
            let tx = [reg & 0x7F, 0x00];
            let mut rx = [0u8; 2];
            self.transfer(&tx, &mut rx)?;
            Ok(rx[1])
        }

        fn write(&mut self, reg: u8, value: u8) -> Result<(), Error> {
            // 地址最高位置 1 = 写；紧跟数据字节。
            let tx = [reg | 0x80, value];
            let mut rx = [0u8; 2];
            self.transfer(&tx, &mut rx)?;
            Ok(())
        }
    }
}

#[cfg(target_os = "linux")]
pub use imp::SpiDev;

// 纯内存的假传输：不碰硬件，任何平台都可用，便于跑测试与示例逻辑。
pub mod fake {
    use super::{Error, Transport};
    use std::collections::BTreeMap;

    /// 一个把寄存器存进内存的假传输层，仅用于测试/演示（不碰硬件）。
    #[derive(Default)]
    pub struct FakeTransport {
        regs: BTreeMap<u8, u8>,
    }

    impl FakeTransport {
        pub fn new() -> Self {
            Self::default()
        }

        /// 预置某个寄存器的回读值（例如模拟 Product_ID = 0x49）。
        pub fn set(&mut self, reg: u8, value: u8) {
            self.regs.insert(reg, value);
        }

        pub fn get(&self, reg: u8) -> u8 {
            self.regs.get(&reg).copied().unwrap_or(0)
        }
    }

    impl Transport for FakeTransport {
        fn read(&mut self, reg: u8) -> Result<u8, Error> {
            Ok(self.get(reg))
        }

        fn write(&mut self, reg: u8, value: u8) -> Result<(), Error> {
            self.regs.insert(reg, value);
            Ok(())
        }
    }
}
