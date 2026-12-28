# IMU 修复记录（Catalyst Arc 1.8.1）

> 板上 LSM6DS3TR-C 每次启动 WHO_AM_I 读 0x00、IIO 里不出现 IMU 设备的根因与治本修复。

## 根因（已锁定）

SPI1 的 **spiclk 时钟 gate 没有被使能/锁定**。具体链路：

1. `rk3506.dtsi` 里 `spi1` 节点只声明了 `clocks = <&cru CLK_SPI1>, <&cru PCLK_SPI1>`，
   **没有** `assigned-clocks` / `assigned-clock-rates`。
2. 于是 `CLK_SPI1` 的 mux 停在默认的 `xin24m_gate`（24 MHz，最慢父源），且其
   gate 处于关闭状态。
3. 结果：SPI1 控制器（0xff130000）所有寄存器读回异常值 0x1，无法传输；
   IMU 的 WHO_AM_I 读回 0x00，IIO 里只有 `iio:device0`（ADC），没有
   `lsm6ds3tr-c_accel/gyro`。

> 之前"缺 `rockchip,rk3506-spi` compatible"的说法**不成立**：dtsi 里本来就带
> `rockchip,rk3066-spi` 能 fallback 匹配，驱动靠 VERSION 寄存器区分代际，不靠
> compatible（见 `arc-1.7.0-report.md` 2.1 #2）。那个补丁里唯一有效的部分是
> `runtime_resume` 的 `return ret` 修复（spiclk 使能失败时不再吞错）。

## 板上实测证据（2026-12-27）

- 手动 `devmem 0xff9a0830 32 0x00003000` 使能 `CLK_SPI1`/`PCLK_SPI1` 的 gate
  （CRU CLKGATE_CON(12)，bit13=clk_spi1, bit12=pclk_spi1）后，IMU 立即通过内核
  IIO 驱动正常读出：
  - `iio:device1` = lsm6ds3tr-c_gyro，`iio:device2` = lsm6ds3tr-c_accel
  - 加速度 Z ≈ +9.8 m/s²（平放重力）、X/Y ≈ 0、陀螺仪 ≈ 0（静止）——物理意义完全正确
- 重启后无干预又回到 whoami=0x00 → 是系统性、每次启动都发生的 bug，不是偶发。

## 治本修复

`os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts` 的 `&spi1` 节点补：

```dts
assigned-clocks = <&cru CLK_SPI1>;
assigned-clock-rates = <100000000>;
```

- 100 MHz 是稳定 PLL 分频：满足 `>= 24 MHz`（Rockchip 文档安全下限），且
  `>= 2×50MHz`（控制器上限），驱动再内部分频到 IMU 要的 10 MHz。
- 只锁 spiclk；PCLK_SPI1 不需要动。
- 配合已有的 `runtime_resume return ret` 补丁，SPI1 时钟从 probe 起就被正确
  mux + 使能 + 锁存。

## 上板验证 SOP

刷入含此修复的镜像后，开机不手动干预，直接：

```sh
ls /sys/bus/iio/devices/          # 应出现 lsm6ds3tr-c_accel / lsm6ds3tr-c_gyro
cat /sys/bus/iio/devices/iio:device*/name
cat /sys/bus/iio/devices/iio:device*/in_accel_*_raw   # Z 应 ≈ +1g
```

若仍 0x00，用 `spidev_test` / 逻辑分析仪查 RMIO 复用、cs-gpios 时序、74LVC245
方向（见 report 已知问题 E）。
