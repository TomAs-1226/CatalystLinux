# 给 Claude：1.8.2 上板实测发现的问题与修复（IMU 采样率 + CAN bitrate + 读取优化）

> 2026-12-28，在 1.8.2 镜像上串口实测。除 IMU gate（已单独修，见
> `docs/IMU-root-cause-PCLK_SPI1-gate.md`）外，还发现以下问题。请按此修复。

## 问题 1：IMU 采样率默认只有 12.5 Hz（读取慢的根因）

### 现象
板上 IMU 的 IIO `sampling_frequency` 默认是 **12.5 Hz**（st_lsm6dsx 驱动上电默认最低档），
即使软件读得快，硬件也只以 12.5 Hz 出数据，所以"读起来慢"。

### 实测证据
```
# cat /sys/bus/iio/devices/iio:device1/sampling_frequency   # gyro
12.500000
# cat /sys/bus/iio/devices/iio:device2/sampling_frequency   # accel
12.500000
# cat /sys/bus/iio/devices/iio:device1/sampling_frequency_available
12.500 26.000 52.000 104.000 208.000 416.000
```
手动 `echo 104 > .../sampling_frequency` 后，连续读 5 次 accel_x_raw 得到
`664 769 585 509 754`（20ms 间隔值都不同），证明 ODR 提上来后数据真正快速更新了。

### 修复
**在 demo 和 telemetryd 启动时，把 IIO 的 `sampling_frequency` 显式设到 416 Hz（最高档）。**

- 选 416 Hz 的理由：对标 Pigeon 3 的 100 Hz 对外更新率，且余量更足。416 Hz 是 LSM6DS3
  的规格内标准档（芯片最高能到 6664 Hz），**完全安全，不会"烧掉"**，只是比低档多耗一点电，
  对于这块机器人板可接受。
- 位置：`catalyst-demo` 的 `find_iio` 之后、读数据之前，对 accel 和 gyro 两个设备各写一次
  `sampling_frequency`（写 416，失败不致命，忽略即可）。`telemetryd` 同理，在 IMU 初始化时写。
- 注意：`sampling_frequency` 是 IIO 设备级属性，accel 和 gyro 是**两个独立 IIO 设备**
  （`lsm6ds3tr-c_accel` 和 `lsm6ds3tr-c_gyro`），要分别设。

> 提醒：ODR 提到 416 Hz 只解决"硬件出数据快"。软件侧 sysfs 单轴读约 100 ms、
> 6 轴一轮约 600 ms 仍是瓶颈（见问题 3），所以 demo/telemetryd 实际拿到的仍是
> ~10 Hz 的轮询节拍。**要真正吃到 416 Hz 的样本，必须配合问题 3 的 IIO buffer/FIFO
> 改造**（一次 read 拿整组 6 轴样本）。两者建议一起做，否则只提 ODR 提升有限。

## 问题 2：CAN0 反复报 `bitrate error 1.3%`

### 现象
```
# dmesg | grep can
[294.35] rk3576_can ff320000.can can0: bitrate error 1.3%
[298.71] rk3576_can ff320000.can can0: bitrate error 1.3%   # 每 ~4.35 s 一条
```

### 根因
`&can0` 的 `assigned-clock-rates = <300000000>`，CAN bitrate 配 1 Mbps 时，
300 MHz 时钟无法整除出精确 1 Mbps，产生 1.3% 波特率误差，驱动反复告警刷屏。
（1.3% 本身在 CAN 收发器容差内，CAN 仍能工作，`can0` 是 UP + ERROR-ACTIVE 正常态；
但日志刷屏要修。）

### 修复
把 CAN0 时钟换成一个能被 1 Mbps 整除的值，或调整 bitrate。二选一，请评估后选更稳的：
- **方案 A（推荐）**：`assigned-clock-rates = <400000000>`（400 MHz 能整除 1 Mbps，误差 0）。
  需确认 `CLK_CAN0` 的 PLL 能稳定分出 400 MHz。
- **方案 B**：改 CAN bitrate 为一个能被 300 MHz 整除的值（如 1.5 Mbps、3 Mbps），
  但这会改 `catalyst-can-set` / 默认 bitrate，牵涉面大。

## 问题 3：sysfs 读 IMU 每轴约 100 ms（软件读取开销）

### 现象
单轴 `cat .../in_accel_x_raw` 约 100 ms。demo 每 100 ms 读 6 轴（accel×3 + gyro×3），
一轮实际要 ~600 ms，跟不上 10 Hz 的 `SENSOR_EVERY`。

### 修复（必做，和问题 1 配套）
因为 ODR 提到 416 Hz 后，如果还走 6 次 sysfs 读，一轮约 600 ms 反而拖慢，所以必须配合改造：

- **核心**：改用 IIO **buffer/FIFO** 模式，一次 `read()` 拿整组 6 轴样本（accel×3 + gyro×3），
  把 6 次 sysfs 读合并成 1 次，才能让软件真正跟上 416 Hz 的样本流。
- 短期过渡（buffer 改造完成前）：把 demo 的 `SENSOR_EVERY`（100 ms）与 6 轴 sysfs 读的
  实际耗时对齐，避免读线程被阻塞（至少别比 12.5 Hz 更糟）。
- 目标：demo 对外发布 `/Catalyst/Demo/IMU/*` 的节拍尽量接近 100 Hz（对标 Pigeon 3 的
  100 Hz 融合更新率），最差也要显著高于现在的 ~10 Hz。

## 问题 4（已修，仅确认）：IMU gate

`docs/IMU-root-cause-PCLK_SPI1-gate.md`，dts 已改 `assigned-clocks = <&cru CLK_SPI1>, <&cru PCLK_SPI1>`。
重新编译后 IMU 应直接 probe，无需手动 devmem。

## 非问题（无需修）

- **CAN "掉线"**：没连 CAN 设备时 RX=0 帧，`can0` 实际是 UP + ERROR-ACTIVE（正常态），
  状态页/ledd 显示"告警"是**预期行为**（没收到帧就报），不是 bug。
  若要让状态页更友好，可加一行说明"无 CAN 设备连接"，但非必需。

## 验收标准（重新编译刷机后）

1. `cat /sys/bus/iio/devices/iio:device*/sampling_frequency` → 两个设备都应是 416（demo/telemetryd 启动后）。
2. `dmesg | grep -i can` → 不再有 `bitrate error 1.3%` 刷屏。
3. `dmesg | grep -i lsm6` → 无 `unsupported whoami [00]`，直接 accel/gyro 注册。
4. demo 网页 `http://<arc>:5806/` 的 IMU 六轴数值应明显比之前"跳得快"，且（buffer 改造后）
   更新节拍应接近 100 Hz，而不是现在的 ~10 Hz。
