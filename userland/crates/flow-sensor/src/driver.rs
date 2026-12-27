//! PMW3901 驱动核心：初始化与运动数据读取。
//!
//! 驱动通过 [`Transport`](crate::spi::Transport) 抽象访问寄存器，因此不绑定具体
//! SPI 后端——Linux 上用 [`SpiDev`](crate::spi::SpiDev)（`/dev/spidev1.1`），
//! 测试时可用 [`fake::FakeTransport`](crate::spi::fake::FakeTransport)。

use crate::reg::*;
use crate::spi::{Error, Transport};
use std::thread;
use std::time::Duration;

/// 一次读到的光流读数。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// Motion 寄存器原始值；bit7（0x80）为运动检测标志。
    pub motion: u8,
    /// 自上次读取以来 X 方向的像素位移（16 位有符号）。
    pub delta_x: i16,
    /// 自上次读取以来 Y 方向的像素位移（16 位有符号）。
    pub delta_y: i16,
    /// Squal 表面质量 0..255，越高表示纹理越清晰、数据越可信。
    pub squal: u8,
    /// 快门时间（0x0B 低字节 + 0x0C 高字节低 5 位）。
    pub shutter: u16,
}

impl Reading {
    /// 本帧是否检测到运动。
    pub fn motion_detected(&self) -> bool {
        self.motion & MOTION_FLAG != 0
    }
}

/// PMW3901 传感器句柄。
pub struct Pmw3901<S: Transport> {
    spi: S,
}

impl<S: Transport> Pmw3901<S> {
    /// 用给定的传输层创建并完成上电初始化。
    ///
    /// 失败（例如 Product_ID 不是 0x49）时返回 [`Error::WrongProductId`]。
    pub fn new(spi: S) -> Result<Self, Error> {
        let mut sensor = Pmw3901 { spi };
        sensor.init()?;
        Ok(sensor)
    }

    /// 上电复位 + 校验 ID + 写性能优化寄存器（完整初始化序列）。
    pub fn init(&mut self) -> Result<(), Error> {
        // 1) 软复位（数据手册 Power-Up Sequence）。
        self.spi.write(REG_POWER_UP_RESET, 0x5A)?;
        thread::sleep(Duration::from_millis(5));

        // 2) 校验 Product_ID（0x49），刚上电可能读不到，重试若干次。
        let mut id = 0u8;
        for _ in 0..100 {
            id = self.spi.read(REG_PRODUCT_ID)?;
            if id == PRODUCT_ID {
                break;
            }
            thread::sleep(Duration::from_micros(50));
        }
        if id != PRODUCT_ID {
            return Err(Error::WrongProductId { got: id });
        }

        // 3) 数据手册要求：复位后把反码 ID 与运动寄存器各读一次（无论 MOTION 引脚状态）。
        let _ = self.spi.read(REG_INVERSE_PRODUCT_ID)?;
        for r in [
            REG_MOTION,
            REG_DELTA_X_L,
            REG_DELTA_X_H,
            REG_DELTA_Y_L,
            REG_DELTA_Y_H,
        ] {
            let _ = self.spi.read(r)?;
        }
        thread::sleep(Duration::from_millis(1));

        // 4) 写前半段配置，等待 100 ms，再写后半段。
        for &(reg, val) in INIT_SEQUENCE {
            self.spi.write(reg, val)?;
        }
        thread::sleep(Duration::from_millis(100));
        for &(reg, val) in INIT_SEQUENCE_TAIL {
            self.spi.write(reg, val)?;
        }

        Ok(())
    }

    /// 读回 Product_ID（正常为 0x49）。
    pub fn product_id(&mut self) -> Result<u8, Error> {
        self.spi.read(REG_PRODUCT_ID)
    }

    /// 读回 Inverse_Product_ID（正常为 0xB6）。
    pub fn inverse_product_id(&mut self) -> Result<u8, Error> {
        self.spi.read(REG_INVERSE_PRODUCT_ID)
    }

    /// 读一次完整读数：Motion + Delta X/Y + Squal + Shutter。
    ///
    /// 先读 Motion 会锁存 Delta 寄存器，保证同一帧的位移一致。
    pub fn read_reading(&mut self) -> Result<Reading, Error> {
        let motion = self.spi.read(REG_MOTION)?;
        let xl = self.spi.read(REG_DELTA_X_L)?;
        let xh = self.spi.read(REG_DELTA_X_H)?;
        let yl = self.spi.read(REG_DELTA_Y_L)?;
        let yh = self.spi.read(REG_DELTA_Y_H)?;
        let squal = self.spi.read(REG_SQUAL)?;
        let sh_l = self.spi.read(REG_SHUTTER_L)?;
        let sh_h = self.spi.read(REG_SHUTTER_H)?;

        Ok(Reading {
            motion,
            delta_x: i16::from_le_bytes([xl, xh]),
            delta_y: i16::from_le_bytes([yl, yh]),
            squal,
            shutter: (sh_l as u16) | (((sh_h & 0x1F) as u16) << 8),
        })
    }

    /// 拆出底层传输层（如需直接读写寄存器）。
    pub fn into_transport(self) -> S {
        self.spi
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spi::fake::FakeTransport;

    /// 模拟一块正常的 PMW3901：Product_ID = 0x49、反码 = 0xB6，并预置一帧数据。
    fn fake_sensor() -> FakeTransport {
        let mut f = FakeTransport::new();
        f.set(REG_PRODUCT_ID, PRODUCT_ID);
        f.set(REG_INVERSE_PRODUCT_ID, INVERSE_PRODUCT_ID);
        f.set(REG_MOTION, 0x80);
        f.set(REG_DELTA_X_L, 0x34); // 低字节
        f.set(REG_DELTA_X_H, 0x12); // 高字节 => 0x1234
        f.set(REG_DELTA_Y_L, 0xCD); // 低字节
        f.set(REG_DELTA_Y_H, 0xAB); // 高字节 => 0xABCD（负数 -21555）
        f.set(REG_SQUAL, 200);
        f.set(REG_SHUTTER_L, 0x20);
        f.set(REG_SHUTTER_H, 0x03);
        f
    }

    #[test]
    fn init_accepts_correct_id() {
        let f = fake_sensor();
        assert!(Pmw3901::new(f).is_ok());
    }

    #[test]
    fn init_rejects_wrong_id() {
        let mut f = FakeTransport::new();
        f.set(REG_PRODUCT_ID, 0xFF);
        match Pmw3901::new(f) {
            Err(Error::WrongProductId { got }) => assert_eq!(got, 0xFF),
            Err(other) => panic!("expected WrongProductId, got {other:?}"),
            Ok(_) => panic!("expected WrongProductId, got a working sensor"),
        }
    }

    #[test]
    fn reads_delta_and_squal() {
        let mut s = Pmw3901::new(fake_sensor()).unwrap();
        let r = s.read_reading().unwrap();
        assert!(r.motion_detected());
        assert_eq!(r.delta_x, 0x1234);
        assert_eq!(r.delta_y, 0xABCDu16 as i16);
        assert_eq!(r.squal, 200);
        // shutter = 0x20 | (0x03 << 8) = 0x0320
        assert_eq!(r.shutter, 0x0320);
    }
}
