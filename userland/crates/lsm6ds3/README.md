# lsm6ds3

Catalyst Arc 板载 IMU（ST **LSM6DS3TR-C**，SPI1 片选 0）的 Rust 读取层，走内核
**st_lsm6dsx** IIO 驱动。零第三方依赖；解析与换算是纯函数，在临时目录里伪造的 sysfs 树上单测，
真正碰硬件的只有薄薄一层（Linux）。

## 设备怎么找

驱动生成两个 IIO 设备：`lsm6ds3tr-c_accel`、`lsm6ds3tr-c_gyro`。**按 `name` 文件找**，
不按 `iio:deviceN` 编号（编号随 probe 顺序和 ADC 驱动变化）。`Lsm6ds3::find(Path::new("/sys"))`
找第一对同前缀（`lsm6ds*`）的 accel/gyro；`find_part(sys, Some("lsm6ds3tr-c"))` 只认这个前缀。

## 读数与单位

| 量 | 来源 | 单位 |
|---|---|---|
| 加速度 | `(in_accel_{x,y,z}_raw + offset) × in_accel_scale` | m/s²（比力：静止水平时 z ≈ +9.81） |
| 角速度 | `(in_anglvel_{x,y,z}_raw + offset) × in_anglvel_scale` | rad/s |
| 温度 | `in_temp_input`（m°C）或 `(raw + offset) × scale / 1000` | °C（多数内核的 st_lsm6dsx 不导出，返回 `None`） |

先找逐轴的 `_scale`/`_offset`，再找共用的（IIO ABI 两种都允许）。传感器值 f32。

**sysfs 单次读很慢**：st_lsm6dsx 每读一个 `_raw` 都要开传感器、睡 3 个采样周期、读寄存器、再关，
104 Hz 下约 30 ms/轴，6 轴约 0.2 s。只适合检查和偶尔一条日志。连续读用 `Stream`。

## 连续读：`Stream`（硬件 FIFO）

`Stream::open(&imu, Path::new("/dev"))`：先打开 `/dev/iio:deviceN`（内核只允许一个读者，
打开即占用——所以被杀掉的上一个读者留下的 buffer 可以安全地先关再配），配置
`scan_elements`（x/y/z + timestamp，其余关）、`buffer/length`，再 `buffer/enable=1`。
st_lsm6dsx 由 INT1 中断（板上已接）从芯片 FIFO 填内核 buffer，不需要 trigger。

- 记录布局 `ScanLayout`：按 index 排序、每个元素按自身大小对齐、整条按最大元素补齐
  （与内核 `iio_compute_scan_bytes` 一致）；`ScanType::parse("le:s16/16>>0")` 解析类型。
- `Pairer`：每条陀螺仪记录配上时间戳不晚于它的最新加速度记录，输出 `TimedSample`。
- 另一个程序正在读（telemetryd、ghostd、另一个 arc-run）时返回 `Error::Busy`，并说明原因；
  流运行期间 sysfs 单次读也会被驱动拒绝（Busy）。
- `Stream` 被 drop 时关闭 buffer。

## 安装方向：`Mount`

`Mount::parse("-y,x,z")`：依次给出机器人 x（前）、y（左）、z（上）对应芯片的哪根轴及符号。
只接受真正的旋转（行列式 +1）；`-x,y,z` 这种镜像会让陀螺仪转向反号，直接报错。
`Reading::to_sample(&mount)` / `Stream` 输出 `imu_fusion::Sample`（机器人坐标系），
可直接作为 `sensor_merge::Obs::Imu`。

## 采样率

`sampling_frequency()` 返回 (accel, gyro)；`set_sampling_frequency(hz)` 取
`sampling_frequency_available` 里 ≥ hz 的最小值（超出则取最大），两个设备设成同一速率（共享 FIFO），
写回的是驱动列出的原文。

## WHO_AM_I

- **内核路径** `whoami::check(sys)`：st_lsm6dsx 在 probe 时读 WHO_AM_I（0x0F），只有读到
  0x6A（LSM6DS3TR-C）才绑定。所以 IIO 里有 `lsm6ds3tr-c_accel/_gyro` 就等于 who-am-i 通过。
  没有时 `Diagnosis::explain()` 按链路说明卡在哪：设备树没声明 / SPI 设备无驱动且模块未加载 /
  模块已加载但 probe 拒绝（多半 WHO_AM_I ≠ 0x6A，看 `dmesg | grep st_lsm6dsx`）/ 被改绑到 spidev。
- **原始 spidev 读**（仅诊断）`spidev::who_am_i(sys, "/dev/spidev1.0")`：首字节 `0x80 | reg`
  （读位），第二字节芯片移出寄存器值；SPI mode 3（板上设备树用的，芯片也支持 mode 0），1 MHz。
  **不能在内核驱动占用时用**：先确认 sysfs 里 `spi1.0` 绑定的是 `spidev`，否则报 `Busy` 拒绝。改绑：

  ```text
  echo spi1.0 > /sys/bus/spi/drivers/st_lsm6dsx_spi/unbind
  echo spidev > /sys/bus/spi/devices/spi1.0/driver_override
  echo spi1.0 > /sys/bus/spi/drivers/spidev/bind
  ```

  测完重启恢复。`whoami::expect_lsm6ds3tr_c(v)` 把读到的值翻译成人话（0x00 = MISO 被拉低/没选中，
  0xFF = MISO 悬空，0x69 = 非 TR-C 的 LSM6DS3……）。

## 示例

```text
cargo run -p lsm6ds3 --example lsm6ds3 -- whoami
cargo run -p lsm6ds3 --example lsm6ds3 -- read -y,x,z
cargo run -p lsm6ds3 --example lsm6ds3 -- stream 208 2
cargo run -p lsm6ds3 --example lsm6ds3 -- spidev /dev/spidev1.0
```

板上不单独装这个示例；`arc-run probe` 用同一个 crate 打印 IMU 状态和一次读数。

## 只能上板验证的

FIFO 流（INT1 中断是否真的触发、时间戳）、真实 scale 值、`spidev` 原始读、
WHO_AM_I=0x00 的根因（见 `docs/telemetry/IMU上板测量.md`）。
