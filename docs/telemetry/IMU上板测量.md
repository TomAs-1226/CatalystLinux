# IMU 读 who-am-i = 0x00：上板测量步骤

> **更正（2026-12-28）：** 这份流程假设 IMU 的 SPI 经过 74LVC245，**这是错的**。原理图上 U10（74LVC245）只缓冲 8 路数字输入，
> DIR 接 3.3 V、/OE 接地，固定 A→B；IMU（U12）的 CLK/MOSI/MISO 直接接 SoC 的 SPI1（引脚 98/106/107 = GPIO1_B3/C2/C3，
> 设备树 `rm_io26/27/28` 选的正是这三个脚），MISO 和 FLOW 接口共用。文中所有关于 '245 的步骤（判定表 E、记录表 "'245 DIR / OE"）不适用。
> who-am-i 读 0x00 的问题 Thomas 说已在硬件上解决（驱动/上电流程侧），修复见 `docs/交接-2026-12-28-1.8.0.md` §5。


> 2026-12-28。给上板的人照着做。目标：查出 Arc 上 LSM6DS3TR-C 读 WHO_AM_I（寄存器 0x0F，正确值 **0x6A**）
> 得到 0x00 的原因。先做第 1 部分（只用串口，十分钟），大多数原因在这里就能分出来；分不出来再上第 2 部分的仪器。
> 结果填进最后的记录表，推回 `arc` 分支。

## 背景：硬件怎么接的（来自设备树 `os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts`）

| 信号 | 引脚 | GPIO | gpiochip / line |
|---|---|---|---|
| SPI1 CLK | pin 98，RM_IO26 | GPIO1_B3 | gpiochip1 / 11 |
| SPI1 MOSI | pin 106，RM_IO27 | GPIO1_C2 | gpiochip1 / 18 |
| SPI1 MISO | pin 107，RM_IO28 | GPIO1_C3 | gpiochip1 / 19 |
| IMU 片选（CS0，GPIO 片选，低有效） | pin 104 | GPIO1_C0 | gpiochip1 / 16 |
| FLOW 接口片选（CS1，GPIO 片选，低有效） | pin 21 | GPIO0_A0 | gpiochip0 / 0 |
| IMU INT1 | pin 105 | GPIO1_C1 | gpiochip1 / 17 |

- IMU 驱动是内核的 `st_lsm6dsx`，SPI 模式 3（`spi-cpol; spi-cpha`），10 MHz。LSM6DS3TR-C 支持模式 0 和 3。
- **IMU 和 FLOW 接口（PMW3901 光流）共用 SPI1 的 MISO。** 片选都是普通 GPIO。
- 读到的是 **0x00 而不是 0xFF**：说明读的时候 MISO 一直是低电平。所以重点查"谁把 MISO 拉低了，或者 IMU 根本没在输出"。
- 已经排除的（见 `docs/arc-1.7.0-report.md` 2.1 #2）：SPI 控制器 compatible 缺 `rk3506-spi` 不是原因，驱动在 probe 时读 VERSION 寄存器区分代际，和 compatible 无关。

镜像里有：`spidev_test`（spi-tools）、BusyBox `devmem`、`gpioinfo/gpioget`（libgpiod 1.x）、`dmesg`、`logread`。
**没有** `iio_info`，IIO 直接看 `/sys/bus/iio/devices/`。

---

## 第 1 部分：只用串口（不拆板、不接仪器）

串口登录（或 SSH），全部以 root 执行。每一步把输出抄进记录表。

### 1.1 驱动怎么说

```sh
dmesg | grep -i -E 'spi|lsm6|st_lsm6dsx'
ls /sys/bus/iio/devices/; cat /sys/bus/iio/devices/*/name 2>/dev/null
```

- 看到 `unsupported whoami [0x00]` 或类似：驱动读到 0x00，接着做 1.3。
- 看到 `lsm6ds3tr-c_accel` / `lsm6ds3tr-c_gyro` 两个 IIO 设备：**驱动已经正常**，问题已不存在，跳到 1.6 做读数检查。
- SPI1 控制器本身报错（`probe failed`、`-EPROBE_DEFER` 一直不消失）：先解决控制器问题（时钟、pinctrl），记下完整报错。

### 1.2 引脚复用真的生效了吗

```sh
mount -t debugfs none /sys/kernel/debug 2>/dev/null
ls /sys/bus/platform/devices | grep -i spi          # 记下 SPI1 的地址，形如 ff6xxxxx.spi
grep -i -E 'rm_io2[678]|spi1|gpio1-1[189]|gpio1-16' /sys/kernel/debug/pinctrl/*/pinmux-pins
cat /sys/kernel/debug/gpio | grep -i -E 'gpio-(48|49|0) |spi|cs'
```

- `rm_io26/27/28` 应该被 SPI1 占用（pinmux 显示 owner 是 SPI1 设备）。**如果这三个脚显示 `(MUX UNCLAIMED)` 或被别的功能占用：RMIO 复用没生效**，MISO 没连到控制器，控制器读到的就是 0 → 这就是根因（见判定表 A）。
- 没有 debugfs（目录为空）：跳过这一步，在记录表里写"无 debugfs"，靠 1.4 的寄存器和第 2 部分判断。

### 1.3 不经过驱动，手工读 WHO_AM_I

先把内核驱动从 IMU 上解绑，换成 spidev（**这时内核驱动不能同时占着它**）：

```sh
D=spi1.0                                   # 若 1.2 里看到的设备名不同，用实际名字
ls /sys/bus/spi/devices/                   # 确认 $D 存在
echo $D > /sys/bus/spi/devices/$D/driver/unbind 2>/dev/null
echo spidev > /sys/bus/spi/devices/$D/driver_override
echo $D > /sys/bus/spi/drivers/spidev/bind
ls /dev/spidev1.0
```

读寄存器 0x0F：第一个字节是 `0x80 | 0x0F = 0x8F`（最高位 1 表示读），第二个字节随便发 0，IMU 在第二个字节回 WHO_AM_I。

```sh
# 模式 3（CPOL=1 CPHA=1），1 MHz
spidev_test -D /dev/spidev1.0 -s 1000000 -H -O -p '\x8f\x00' -v
# 模式 0，1 MHz
spidev_test -D /dev/spidev1.0 -s 1000000 -p '\x8f\x00' -v
# 模式 3，慢到 100 kHz（排除走线/电平转换速度问题）
spidev_test -D /dev/spidev1.0 -s 100000 -H -O -p '\x8f\x00' -v
```

看 `RX` 的第二个字节：

| 结果 | 含义 |
|---|---|
| `6A` | SPI 本身是通的。问题在驱动层或时序（速度/模式），见判定表 F、G |
| 只在 100 kHz 时 `6A` | 速度问题：走线、74LVC245、电平。判定表 G |
| 只在模式 0 时 `6A` | 模式问题（不应该，LSM6DS3TR-C 两个都支持）：查 SCLK 空闲电平，判定表 G |
| 一直 `00` | MISO 一直低，继续 1.4、1.5 |
| 一直 `FF` | MISO 一直高（上拉、浮空）——和 0x00 是不同的问题，判定表 H |

做完恢复内核驱动（或者直接重启）：

```sh
echo $D > /sys/bus/spi/drivers/spidev/unbind
echo > /sys/bus/spi/devices/$D/driver_override
echo $D > /sys/bus/spi/drivers_probe
```

### 1.4 FLOW 接口是不是在抢 MISO

两个器件共用 MISO。FLOW 的片选（GPIO0_A0）如果在读 IMU 时是低的，或者 FLOW 上的器件不管片选一直推 MISO，IMU 的数据就会被盖掉。

1. **拔掉 FLOW 接口上的光流板**，重启，重复 1.1 和 1.3。变好了 → 判定表 B。
2. 插着光流板时看 FLOW 片选电平：`gpioget gpiochip0 0`（spidev 没在用它时应该是 `1`，即不选中）。是 `0` → 判定表 B。

### 1.5 SPI1 控制器寄存器

用 1.2 记下的 SPI1 基地址（设备名 `ff6xxxxx.spi` 里的数字）。Rockchip SPI 的寄存器偏移（驱动 `spi-rockchip.c` 里的定义）：

```sh
B=0xff6xxxxx                       # 换成实际地址
devmem $B 32                       # CTRLR0：bit6 SCPH、bit7 SCPOL（模式 3 时都为 1，传输时才设置）
devmem $((B + 0x24)) 32            # SR 状态寄存器
devmem $((B + 0x48)) 32            # VERSION（驱动用它分代际；读 0 说明控制器没时钟或地址错）
```

只在 1.3 正在跑、或刚跑完时读才有意义。VERSION 读 0：控制器没时钟或没上电 → 判定表 C。

### 1.6 （驱动已经好了的话）读数对不对

```sh
for d in /sys/bus/iio/devices/iio:device*; do echo "$d $(cat $d/name)"; done
cd /sys/bus/iio/devices/iio:deviceN       # accel 那个
awk -v r="$(cat in_accel_z_raw)" -v s="$(cat in_accel_scale)" 'BEGIN{print r*s}'   # 平放应约 9.8（m/s²）
```

平放时 z ≈ +9.8 m/s²，x、y ≈ 0；静止时陀螺仪三轴都接近 0 rad/s。翻过来 z ≈ −9.8。

---

## 第 2 部分：用示波器或逻辑分析仪

第 1 部分分不出来时做。需要 4 通道逻辑分析仪（或 4 通道示波器），≥ 25 MHz 采样，3.3 V 逻辑。

**测量点**：CS0（IMU 片选）、SCLK、MOSI、MISO。**两边都测**：

- SoC 侧（RK3506 引脚，或 74LVC245 靠 SoC 的一侧）
- IMU 侧（LSM6DS3TR-C 引脚 CS、SPC、SDI、SDO，或 74LVC245 靠 IMU 的一侧）

**触发**：CS0 下降沿。在板上循环跑 1.3 的模式 3、100 kHz 读法：

```sh
while true; do spidev_test -D /dev/spidev1.0 -s 100000 -H -O -p '\x8f\x00' >/dev/null; sleep 0.05; done
```

协议解码设成 SPI 模式 3、MSB 先、8 位。

**要看的**：

1. CS0 是否真的拉低、在两个字节期间一直低、结束后回高。
2. SCLK 空闲是否为高（模式 3），16 个时钟沿。
3. MOSI 第一个字节是否为 `0x8F`。
4. **MISO 在第二个字节**：IMU 侧有没有 `0x6A` 的波形？SoC 侧有没有？
5. IMU 的 VDD、VDDIO 是否是 3.3 V（万用表即可）。
6. 74LVC245 的 DIR 和 /OE 引脚电平。

---

## 判定表

| # | 看到的现象 | 根因 | 修法 |
|---|---|---|---|
| A | 1.2：RM_IO26/27/28 没被 SPI1 占用；或 2：IMU 侧 MISO 有 `0x6A`、SoC 侧引脚上也有，但读回 0x00 | RMIO 复用没生效，MISO 没接到控制器 | 查 dts 的 `pinctrl-0`、rk3506 的 rmio 节点和内核 pinctrl 驱动是否支持 RMIO；补 pinctrl |
| B | 1.4：拔掉光流板就好；或 FLOW 片选是低；或 2：IMU 侧有 `0x6A`，但 MISO 上同时有另一个器件在推 | FLOW 器件抢 MISO（片选浮空/默认选中，或器件 MISO 不受片选控制） | FLOW 片选加上拉、开机前设为高；光流板 MISO 串电阻或加三态缓冲；确认 PMW3901 的 MISO 在 NCS 高时是高阻 |
| C | 1.5：VERSION 读 0；或 2：SCLK 完全没有波形 | SPI1 控制器没时钟/没上电，或地址错 | 查 dts 的 `clocks`、`power-domains`；对照 `spi-rockchip.c` 的 `runtime_resume` |
| D | 2：CS0 一直不动，或拉低的是另一根脚 | 片选 GPIO 写错，或这根 GPIO 被别的功能占用 | 对照原理图改 `cs-gpios`；1.2 里查 gpio1-16 的占用 |
| E | 2：IMU 侧 SDO 有 `0x6A`，SoC 侧没有（一直低） | 74LVC245 方向反了或 /OE 没使能，MISO 方向的缓冲把信号堵住 | 改 DIR/OE 接法（硬件）；MISO 不能和 MOSI/SCLK 走同一个方向的 '245 |
| F | 1.3：手工读到 `6A`，但驱动 probe 仍报 0x00 | 驱动用的速度/模式和手工不一样，或驱动 probe 太早（IMU 上电还没稳定） | 先把 `spi-max-frequency` 降到 1 MHz 试；必要时加上电延时（regulator `startup-delay-us`） |
| G | 1.3：只在低速或只在某个模式下读到 `6A`；或 2：边沿严重振铃、MISO 在采样沿附近才变化 | 信号完整性 / 时序余量不够（走线长、'245 延时） | 降 `spi-max-frequency`（先 1 MHz，再 4 MHz 试），必要时串 22–33 Ω 电阻 |
| H | 读到一直 `0xFF` | MISO 浮空被拉高，IMU 没在驱动它：多半 CS 没到 IMU，或 IMU 没上电 | 同 D、查 VDD |
| I | 2：VDD 或 VDDIO 不是 3.3 V | 电源 | 查 LDO、`vcc_3v3` 和焊接 |
| J | 2：一切波形都对，IMU 侧 SDO 也一直低 | IMU 本身坏了，或处在 I²C 模式（CS 在上电后从未拉低过）、焊接问题 | 换片或补焊；确认 CS 在上电后有下降沿 |

## 记录表（填好推回 `arc` 分支）

| 步骤 | 结果（贴输出） |
|---|---|
| 1.1 dmesg | |
| 1.1 IIO 设备 | |
| 1.2 pinmux（RM_IO26/27/28、gpio1-16） | |
| 1.3 模式 3 1 MHz | |
| 1.3 模式 0 1 MHz | |
| 1.3 模式 3 100 kHz | |
| 1.4 拔光流板后 | |
| 1.4 FLOW 片选电平 | |
| 1.5 VERSION / CTRLR0 / SR | |
| 2 IMU 侧 MISO 第二字节 | |
| 2 SoC 侧 MISO 第二字节 | |
| 2 VDD / VDDIO | |
| 2 '245 DIR / OE | |
| 结论（判定表第几行） | |
