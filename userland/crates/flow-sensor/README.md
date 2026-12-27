# flow-sensor — PMW3901 光流传感器驱动 + 视觉惯性里程计

Catalyst Arc（RK3506G2）机器人传感器协处理器的光流传感器用户态驱动。
PMW3901 通过 `spidev1.1` 暴露给用户态（无内核驱动），本 crate 负责：

- 通过 `/dev/spidev1.1` 读写寄存器（`SPI_IOC_MESSAGE` ioctl，仅依赖 libc）；
- 上电初始化（完整性能优化寄存器序列）；
- 读取 Delta X/Y、Squal（表面质量）、Motion 标志、Shutter；
- 把每帧 Delta 累加成位移（积分），并换算成物理单位；
- 用 IMU 的 Z 轴角速度补偿因机器人旋转产生的假平移分量。

## 接线

| 信号 | 板端引脚 | 说明 |
| --- | --- | --- |
| FLOW_CS | GPIO0_A0 | 片选（spidev 自动管理，无需软件控制） |
| FLOW_INT | GPIO0_A1 | 运动中断（本驱动轮询 Motion 寄存器，可不用） |
| SPI1_CLK / MOSI / MISO | — | 与 IMU 共用 SPI1，FLOW 为片选 1 |

设备树（`os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts`）：

```dts
flow@1 {
    compatible = "rockchip,spidev";
    reg = <1>;                    /* 片选 1 → /dev/spidev1.1 */
    spi-max-frequency = <2000000>;
    spi-cpol;                     /* 模式 3：CPOL=1 */
    spi-cpha;                     /* 模式 3：CPHA=1 */
};
```

SPI 参数：**模式 3**（CPOL=1, CPHA=1）、8 bit、MSB first、最高 **2 MHz**。
电平 3.3V；镜头朝下，距地面 8 cm 以上，地面需有纹理（木纹/打印格子纸），
纯白/镜面/玻璃表面读不到数据。

## 用法

```rust
use flow_sensor::{Pmw3901, Integrator, SpiDev};

// 打开 spidev（默认 2 MHz、模式 3、8 bit）
let spi = SpiDev::open_2mhz("/dev/spidev1.1")?;
// 创建驱动：完成上电复位 + ID 校验 + 写配置寄存器
let mut sensor = Pmw3901::new(spi)?;

let mut odom = Integrator::new();
let r = sensor.read_reading()?;          // Reading { motion, delta_x, delta_y, squal, shutter }
if r.motion_detected() {
    let pos = odom.integrate(r.delta_x, r.delta_y); // 累计位移（计数）
    println!("dx={} dy={} squal={}", r.delta_x, r.delta_y, r.squal);
}
```

命令行示例（仅 Linux）：

```sh
cargo run -p flow-sensor --example read_flow -- /dev/spidev1.1
```

## 陀螺仪补偿

机器人绕竖直轴（偏航）旋转时，只要传感器不恰好在旋转中心，旋转就会在
传感器处产生切向线速度，叠加到光流里。用 IMU（LSM6DS3TR-C）的 Z 轴角速度补偿：

```rust
use flow_sensor::{RotationCompensator, RotationConfig, counts_per_meter};

// 传感器相对旋转中心的偏移（米）与计数→米的换算系数
let cpm = counts_per_meter(/* height_m */ 0.2, /* scalar */ flow_sensor::RAD_PER_COUNT);
let gyro = RotationCompensator::new(RotationConfig::new(
    /* offset_x_m */ 0.10, /* offset_y_m */ 0.0, cpm));

// 每帧：omega_z 来自 IMU（rad/s），dt 为帧间隔（秒）
let (dx, dy) = gyro.compensate(r.delta_x, r.delta_y, omega_z, dt_s);
```

> 若补偿方向反了（旋转时位移反而变大），把 `RotationConfig::omega_sign` 设为 `-1`。
> 若传感器恰好在旋转中心，偏航不产生平移分量，无需补偿。

## 校准

1. **标定系数**：`位移(mm) = 计数 × 高度(mm) × scalar`。Bitcraze 参考值
   `RAD_PER_COUNT ≈ 0.002443389` rad/count，但镜头/模块不同需实测：
   固定高度，让机器人走一段已知距离 `D`，记录累计计数 `N`，则
   `scalar = D_mm / (N × height_mm)`。
2. **陀螺偏移**：量出光流传感器到机器人旋转中心的 `(offset_x, offset_y)`；
   原地旋转一圈，检查补偿后累计位移是否趋近 0，据此调 `omega_sign` 与偏移。
3. **Squal 门限**：`squal` 长期 < 40 说明纹理太差或太暗，数据不可信，应丢弃。

## 初始化序列来源

寄存器配置表（`src/reg.rs` 的 `INIT_SEQUENCE` / `INIT_SEQUENCE_TAIL`）来自
Bitcraze crazyflie-firmware / paparazzi 的 `pmw3901.c`，即 PixArt 数据手册
"Performance Optimization Registers" 一节。关键点：

- 软复位：写 `0x3A = 0x5A`；
- 校验 `Product_ID (0x00) == 0x49`、`Inverse_Product_ID (0x5F) == 0xB6`；
- 复位后把 `0x02..0x06` 各读一次；
- 写配置表，中间等 100 ms。

## 常见问题

| 现象 | 原因 / 处理 |
| --- | --- |
| Product_ID 读回 `0x00` 或 `0xFF` | SPI 没通：检查接线/供电/时钟是否 ≤2 MHz/模式是否 3 |
| 一直无 motion、squal 很低 | 镜头没朝下、地面无纹理、贴太近或太远 |
| 位移方向反了 | 交换 X/Y 符号，或按安装朝向加符号修正 |
| 连续 1 s 数据全为 0 | 视为传感器故障，挂起光流任务 |

## 平台

- Linux（板端）：完整功能，使用 `/dev/spidev1.1`。
- 其他平台（开发机）：spidev 传输层被裁剪，仍可编译并运行纯逻辑单测
  （位移积分、旋转补偿、寄存器解析）。

```sh
cargo test -p flow-sensor
```
