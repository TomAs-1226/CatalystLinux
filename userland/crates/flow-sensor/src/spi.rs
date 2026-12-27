//! SPI 传输层：`Transport` trait 与 Linux spidev 实现。
//!
//! PMW3901 通过 4 线 SPI（模式 3，CPOL=1/CPHA=1，最高 2 MHz）通信：
//! - 读寄存器：发 `addr & 0x7F`（最高位 0），再发一个哑元字节，从 MISO 收回数据；
//! - 写寄存器：发 `addr | 0x80`（最高位 1），紧跟数据字节。
//!
//! 一次读写都用**单次** `SPI_IOC_MESSAGE` 完成，保证片选在地址字节与数据字节
//! 之间不被拉高。读寄存器时数据手册要求地址字节后等 tSRAD（≥ 35 µs）再读数据，
//! 所以读是两段 transfer：地址段带 50 µs `delay_usecs`（CS 保持低），再收数据。
//! 读/写结束后在拉高 CS 前再等一段（读 20 µs = tSRR/tSRW，写 45 µs = tSWW/tSWR），
//! 保证连续访问之间的间隔。延时取值与 Bitcraze 驱动一致或更保守。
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

    /// 读：地址字节之后、数据字节之前的等待（tSRAD ≥ 35 µs）。
    const T_SRAD_US: u16 = 50;
    /// 读完之后到下一次访问（tSRR / tSRW ≥ 20 µs）。
    const T_AFTER_READ_US: u16 = 20;
    /// 写完之后到下一次访问（tSWW / tSWR ≥ 45 µs）。
    const T_AFTER_WRITE_US: u16 = 45;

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
            if unsafe { libc::ioctl(fd, spi_ioc_wr_mode() as _, &mode) } < 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
            // 8 bit / 字。
            let bpw: u8 = 8;
            if unsafe { libc::ioctl(fd, spi_ioc_wr_bits_per_word() as _, &bpw) } < 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
            // 时钟速率。
            if unsafe { libc::ioctl(fd, spi_ioc_wr_max_speed_hz() as _, &speed_hz) } < 0
            {
                return Err(Error::Io(io::Error::last_os_error()));
            }

            Ok(SpiDev { file, speed_hz })
        }

        /// 以 2 MHz（数据手册推荐值）打开。
        pub fn open_2mhz(path: &str) -> Result<Self, Error> {
            Self::open(path, 2_000_000)
        }

        /// 一段 transfer：`tx` 写到 MOSI，同时收进 `rx`；之后等 `delay_us`
        /// （CS 保持低，`cs_change = 0`）。
        fn segment(&self, tx: &[u8], rx: &mut [u8], delay_us: u16) -> SpiIocTransfer {
            debug_assert_eq!(tx.len(), rx.len());
            SpiIocTransfer {
                // 指针经 usize 零扩展成内核要的 __u64（32 位 ARM 上也对）。
                tx_buf: tx.as_ptr() as usize as u64,
                // 内核会写这块内存：指针必须来自可变借用。
                rx_buf: rx.as_mut_ptr() as usize as u64,
                len: tx.len().min(rx.len()) as u32,
                speed_hz: self.speed_hz,
                delay_usecs: delay_us,
                bits_per_word: 8,
                cs_change: 0,
                tx_nbits: 0,
                rx_nbits: 0,
                word_delay_usecs: 0,
                pad: 0,
            }
        }

        /// 一条 `SPI_IOC_MESSAGE(N)`：几段 transfer，片选全程保持低。
        fn message<const N: usize>(&mut self, mut trs: [SpiIocTransfer; N]) -> Result<(), Error> {
            let fd = self.file.as_raw_fd();
            // 请求码参数在 glibc 是 unsigned long、在 musl 是 int：`as _` 两边都能编译。
            if unsafe { libc::ioctl(fd, spi_ioc_message(N as u64) as _, trs.as_mut_ptr()) } < 0 {
                return Err(Error::Io(io::Error::last_os_error()));
            }
            Ok(())
        }
    }

    impl Transport for SpiDev {
        fn read(&mut self, reg: u8) -> Result<u8, Error> {
            // 地址最高位清 0 = 读；等 tSRAD，再发哑元字节从 MISO 收数据。
            let addr = [reg & 0x7F];
            let mut addr_rx = [0u8; 1];
            let dummy = [0u8; 1];
            let mut data = [0u8; 1];
            let a = self.segment(&addr, &mut addr_rx, T_SRAD_US);
            let d = self.segment(&dummy, &mut data, T_AFTER_READ_US);
            self.message([a, d])?;
            Ok(data[0])
        }

        fn write(&mut self, reg: u8, value: u8) -> Result<(), Error> {
            // 地址最高位置 1 = 写；紧跟数据字节，之后等 tSWW。
            let tx = [reg | 0x80, value];
            let mut rx = [0u8; 2];
            let t = self.segment(&tx, &mut rx, T_AFTER_WRITE_US);
            self.message([t])
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn transfer_struct_matches_the_kernel() {
            // linux/spi/spidev.h：32 字节，32 位与 64 位相同。
            assert_eq!(std::mem::size_of::<SpiIocTransfer>(), 32);
            assert_eq!(std::mem::align_of::<SpiIocTransfer>(), std::mem::align_of::<u64>());
        }

        #[test]
        fn ioctl_numbers_match_the_kernel() {
            // 与 C 里 _IOW('k', nr, type) 展开的值逐一对照。
            assert_eq!(spi_ioc_message(1), 0x4020_6B00);
            assert_eq!(spi_ioc_message(2), 0x4040_6B00);
            assert_eq!(spi_ioc_wr_mode(), 0x4001_6B01);
            assert_eq!(spi_ioc_wr_bits_per_word(), 0x4001_6B03);
            assert_eq!(spi_ioc_wr_max_speed_hz(), 0x4004_6B04);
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
