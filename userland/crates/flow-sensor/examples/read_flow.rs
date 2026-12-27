//! 命令行示例：打开 /dev/spidev1.1，初始化 PMW3901，循环打印读数与累计位移。
//!
//! 仅 Linux 有效（依赖 spidev）；在非 Linux 上编译通过但运行时提示退出。运行：
//! ```sh
//! cargo run -p flow-sensor --example read_flow -- /dev/spidev1.1
//! ```

use flow_sensor::{Integrator, Pmw3901, RotationCompensator, RotationConfig};

#[cfg(target_os = "linux")]
use flow_sensor::SpiDev;
#[cfg(target_os = "linux")]
use std::time::{Duration, Instant};

fn main() {
    #[cfg(target_os = "linux")]
    run();
    #[cfg(not(target_os = "linux"))]
    eprintln!("This example requires Linux (spidev).");
}

#[cfg(target_os = "linux")]
fn run() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "/dev/spidev1.1".into());
    println!("opening {path} at 2 MHz (SPI mode 3)...");

    let spi = match SpiDev::open_2mhz(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("failed to open spidev: {e}");
            std::process::exit(1);
        }
    };

    let mut sensor = match Pmw3901::new(spi) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("init failed: {e}");
            std::process::exit(1);
        }
    };
    println!("sensor ready (product id 0x{:02X})", sensor.product_id().unwrap_or(0));

    // 陀螺补偿示例：请按实际安装填偏移与标定系数，这里仅演示占位。
    // TODO(校准)：offset_x_m / offset_y_m / counts_per_meter 需实测。
    let gyro = RotationCompensator::new(RotationConfig::new(0.0, 0.0, 4000.0));

    let mut odom = Integrator::new();
    let mut last = Instant::now();

    loop {
        match sensor.read_reading() {
            Ok(r) => {
                let dt = last.elapsed();
                last = Instant::now();
                let p = odom.integrate(r.delta_x, r.delta_y);
                // 注：这里的角速度应来自 IMU（LSM6DS3TR-C），示例用 0 占位。
                let omega_z = 0.0;
                let (dx, dy) = gyro.compensate(r.delta_x, r.delta_y, omega_z, dt.as_secs_f32());
                println!(
                    "motion={} dx={:>6.1} dy={:>6.1} | pos=({:>10.1}, {:>10.1}) | squal={:>3} shutter={:>5}",
                    r.motion_detected(),
                    dx,
                    dy,
                    p.x_counts,
                    p.y_counts,
                    r.squal,
                    r.shutter
                );
            }
            Err(e) => eprintln!("read error: {e}"),
        }
        // 约 50 Hz（PMW3901 帧率上限附近）。
        std::thread::sleep(Duration::from_millis(20));
    }
}
