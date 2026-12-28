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

## 板上实测证据

### 2026-12-27（早期）
- 手动使能 `CLK_SPI1`/`PCLK_SPI1` gate 后 IMU 立即读出，加速度 Z ≈ +9.8 m/s²。
- 重启后无干预又回到 whoami=0x00 → 系统性、每次启动都发生。

### 2026-12-28（1.8.0 镜像，决定性复现）

在 `arc-v1.8.0` pre-release 镜像上完整复现并坐实根因：

1. **dmesg 铁证**：`st_lsm6dsx_spi spi1.0: unsupported whoami [00]`
   —— 驱动已 probe 到 IMU，但 SPI 读 WHO_AM_I 返回 0x00。
2. **时钟 gate 状态**：`devmem 0xff9a0830 32` → `0x0000BFFF`，
   即 `CLKGATE_CON(12)` 的 bit13(clk_spi1) 和 bit12(pclk_spi1) 都是 1 = **gate 关闭**。
3. **开 gate（正确写法）**：`devmem 0xff9a0830 32 0x30000000`（高 16 位 = 写掩码，
   低 16 位 = 值 0，即清 bit12/13）→ 读回 `0x00008FFF`，bit12/13 变 0 = 使能。
   > 注意：早期记录里的 `0x00003000` 是错误写法（没动 bit12/13）；正确是
   > `0x30000000`（HIWORD_MASK 语义）。
4. **重新绑定 SPI 驱动触发 IMU 重新 probe**：
   ```sh
   echo ff130000.spi > /sys/bus/platform/drivers/rockchip-spi/unbind
   echo ff130000.spi > /sys/bus/platform/drivers/rockchip-spi/bind
   ```
5. **IMU 立即出现**：`iio:device1 = lsm6ds3tr-c_gyro`、`iio:device2 = lsm6ds3tr-c_accel`。
6. **数据物理意义验证**（scale：accel 0.000598205，gyro 0.000152716）：
   - 加速度 raw：X=-4481, Y=503, Z=17238 → 换算 X=-2.68, Y=+0.30, **Z=+10.31 m/s²**（重力，板略倾）
   - 陀螺 raw：X=245, Y=-584, Z=-536 → ≈ 0.037/-0.089/-0.082 rad/s（静止，正确）

结论：1.8.0 镜像**未包含**此设备树修复，故 IMU 每次开机 whoami=0x00；本 1.8.1
修复（`assigned-clocks` 锁 spiclk）正是让时钟从 probe 起就被 mux+使能+锁存的治本方案。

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
