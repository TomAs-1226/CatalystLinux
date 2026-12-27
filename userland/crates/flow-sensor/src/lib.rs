//! Catalyst Arc 的光流传感器（PMW3901）用户态驱动 + 视觉惯性里程计。
//!
//! PMW3901 是 PixArt 的光流模块，直接输出 X/Y 方向的像素位移。Catalyst Arc 板
//! 把 FLOW 接到 `spidev1.1`（无内核驱动，暴露给用户态），本 crate 在用户态通过
//! `/dev/spidev1.1` 读写寄存器、完成上电初始化，并把每帧 Delta 累加成位移，
//! 再用 IMU（LSM6DS3TR-C）的 Z 轴角速度补偿因旋转产生的假平移。
//!
//! 模块划分：
//! - [`spi`]：SPI 传输层（Linux spidev + 测试用假传输）；
//! - [`reg`]：寄存器地址与完整初始化序列；
//! - [`driver`]：PMW3901 驱动（初始化、读运动数据）；
//! - [`flow`]：位移积分与计数 → 物理单位换算；
//! - [`rotation`]：陀螺仪旋转补偿。
//!
//! 驱动核心与硬件解耦（依赖 [`spi::Transport`] trait），因此在非 Linux 开发机
//! 上也能编译并运行纯逻辑单测。

pub mod driver;
pub mod flow;
pub mod reg;
pub mod rotation;
pub mod spi;

pub use driver::{Pmw3901, Reading};
pub use flow::{counts_per_meter, counts_to_mm, velocity_mm_s, Displacement, Integrator, RAD_PER_COUNT};
pub use rotation::{RotationCompensator, RotationConfig};
pub use spi::{Error, Transport};

#[cfg(target_os = "linux")]
pub use spi::SpiDev;
