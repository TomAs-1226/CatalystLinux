# IMU 根因最终定位：不是时钟速率，是 PCLK_SPI1 的 gate（1.8.2 上板实测）

> 2026-12-28，1.8.2 镜像上板串口实测。推翻之前"assigned-clocks 锁 spiclk 速率"的结论，
> 用决定性证据定位到真正根因：**PCLK_SPI1（apb_pclk）的时钟 gate 没开**。

## 结论一句话

`assigned-clocks` 只 pin 了 `CLK_SPI1`（spiclk），漏了 `PCLK_SPI1`（apb_pclk）。
SPI 控制器 `rockchip-spi` 虽然 probe 成功，但 APB 时钟的 gate 仍被留在关闭状态，
导致控制器寄存器读回 0、IMU 的 WHO_AM_I 读回 0x00。

## 决定性证据（全部在 1.8.2 板上实测）

### 1. 开机后 IMU 死，gate 关

```
# cat /etc/catalyst/version
version=1.8.2-arc

# devmem 0xff9a0830 32          # CLKGATE_CON(12)
0x0000BFFF                       # bit13(clk_spi1)=1, bit12(pclk_spi1)=1 → 都关

# dmesg | grep -iE "lsm6|rockchip-spi ff13"
[   8.754] rockchip-spi ff130000.spi: probed, poll=0, ...   # 控制器 probe 成功了
[  11.841] st_lsm6dsx_spi spi1.0: unsupported whoami [00]   # 但 IMU 读不到
```

关键矛盾：控制器 **probe 成功**了，但 IMU 还是死。说明问题不在"控制器没 probe/没 enable 时钟"，
而在**某个时钟的 gate 实际没被打开**。

### 2. 时钟速率其实设对了，gate 却关着

```
# cat /sys/kernel/debug/clk/clk_spi1/clk_rate
93750000      # assigned-clock-rates=<100000000> 生效了（PLL 分频到 93.75M）
# cat /sys/kernel/debug/clk/clk_spi1/clk_enable_count
0             # 但 gate 没开
```

`assigned-clocks` 只负责设速率，**不负责开 gate**。之前"锁 100MHz 就能开 gate"的假设是错的。

### 3. 手动开 gate → 立刻好（对照组）

```
# devmem 0xff9a0830 32 0x30000000   # 同时开 bit13+bit12
# echo spi1.0 > /sys/bus/spi/drivers/st_lsm6dsx_spi/bind
# dmesg | grep lsm6
st_lsm6dsx_spi spi1.0: mounting matrix not found: using identity...  # whoami 读成功了
# ls /sys/bus/iio/devices/
iio:device1 = lsm6ds3tr-c_gyro
iio:device2 = lsm6ds3tr-c_accel
```

### 4. 决定性区分：只开 PCLK gate 就能好，只开 CLK gate 不行

```
# 只开 bit12（PCLK_SPI1），bit13（CLK_SPI1）保持关
# devmem 0xff9a0830 32 0x10000000
# devmem 0xff9a0830 32
0x0000AFFF                        # bit13 还是 1（关），bit12 变 0（开）
# echo spi1.0 > .../bind
st_lsm6dsx_spi spi1.0: mounting matrix not found: using identity...  # IMU 起来了！
```

**只开 `PCLK_SPI1`（apb_pclk）的 gate，IMU 就正常 probe 了。** 这才是真正的根因。

### 5. 板子 DTB 里的时钟属性（印证）

```
# cat /proc/device-tree/spi@ff130000/clock-names
spiclk  apb_pclk
# xxd /proc/device-tree/spi@ff130000/clocks
00000002 0000008a  00000002 00000089
#                          ^^^^^^^^ CLK_SPI1=0x8a(138), PCLK_SPI1=0x89(137)
# xxd /proc/device-tree/spi@ff130000/assigned-clocks
00000002 0000008a          # 只 pin 了 CLK_SPI1，漏了 PCLK_SPI1
```

## 修复

设备树 SPI1 节点，`assigned-clocks` 同时 pin 两个时钟：

```dts
&spi1 {
	assigned-clocks = <&cru CLK_SPI1>, <&cru PCLK_SPI1>;
	assigned-clock-rates = <100000000>, <100000000>;
	...
};
```

已改在 `os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts`。

> 注：本板用 Rockchip 私有内核（rk-6.1-rkr7.2），时钟 ID 与主线不同：
> `PCLK_SPI1=137`、`CLK_SPI1=138`（主线 torvalds 是 123/124）。宏名 `PCLK_SPI1` 一致，
> 直接用它即可，数值由本私有分支的 `rk3506-cru.h` 决定。

## 复现/验证步骤（刷新镜像后）

1. `dmesg | grep -i lsm6` → 应直接出现 `mounting matrix not found` 或 accel/gyro 注册，
   不再有 `unsupported whoami [00]`。
2. `ls /sys/bus/iio/devices/` → 应有 `lsm6ds3tr-c_accel` 和 `lsm6ds3tr-c_gyro`。
3. `cat /sys/bus/iio/devices/iio:device*/name` 确认两个设备。
4. 读 `in_accel_*_raw` 应能拿到非零值（Z 轴接近重力 ~14800 raw @ scale 0.000598）。
