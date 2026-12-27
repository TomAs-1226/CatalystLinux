# telemetryd

Catalyst Arc（RK3506G2）板上的 **telemetry 采集后端**：采样 IMU / 光流 / CAN /
系统状态，复用已有 crate（`arc-can` / `sensor-merge` / `flow-sensor` /
`benchmark`），通过 WebSocket 把 JSON 帧推给浏览器仪表盘。协议严格遵循
`docs/telemetry/数据契约.md`。

## 消息与频率

| type | 频率 | 来源 |
|---|---|---|
| `hello` | 连接后 1 次 | 板子身份常量 + 主机名/IP/开机时长 |
| `snapshot` | 10 Hz | IMU + `PoseFuser` 位姿 + 光流 + CAN 摘要 + 系统 |
| `can` | 2 Hz | `arc-can::sniff` 的 `BusStats`/`DeviceStats` |
| `alert` | 事件 | CAN 静默/重复 ID/心跳 + 系统过热 |
| `ping` | 1 Hz | 心跳 |
| `bench` | 事件 | `benchmark` crate（`start_bench` 后返回） |

## 编译

```sh
cd userland
cargo build --release -p telemetryd
# 或带 NetworkTables 转发（可选）：
cargo build --release -p telemetryd --features nt
```

产物：`target/release/telemetryd`。

## 在板上跑

```sh
# 后台运行，监听 ws://<arc-ip>:8081/ws
telemetryd &

# 需要 root 权限读 /sys/class/thermal 与 CAN/SPI 时：
sudo telemetryd
```

浏览器端：`new WebSocket("ws://<arc-ip>:8081/ws")`，按 `"type"` 分发。

## 配置（环境变量，均有默认值）

| 变量 | 默认 | 说明 |
|---|---|---|
| `TELEMETRYD_BIND` | `0.0.0.0` | 监听地址 |
| `TELEMETRYD_PORT` | `8081` | 监听端口 |
| `TELEMETRYD_CAN` | （空 = 无 CAN） | CAN 接口名，如 `can0` |
| `TELEMETRYD_IMU_DIR` | （自动探测） | IIO 设备目录，覆盖自动探测 |
| `TELEMETRYD_FLOW` | （空 = 无光流） | 光流 spidev，如 `/dev/spidev1.1` |
| `TELEMETRYD_FLOW_CPM` | `4000.0` | 光流 计数/米（标定） |
| `TELEMETRYD_FLOW_OFFSET` | `0,0` | 传感器相对旋转中心的偏移（米） |
| `TELEMETRYD_FLOW_SIGN` | `1` | 旋转补偿符号（+1/-1，标定） |
| `TELEMETRYD_HOSTNAME` | （读 `/etc/hostname`） | `hello.hostname` |
| `TELEMETRYD_IP` | `0.0.0.0` | `hello.ip` |
| `TELEMETRYD_NT` | （空 = 不发 NT） | NetworkTables 服务器地址（需 `--features nt`） |

## 数据源

- **IMU**（LSM6DS3）：IIO sysfs，`/sys/bus/iio/devices/*/in_accel_*` 与
  `in_anglvel_*`（raw × scale），单位 m/s² 与 rad/s；`in_temp_*` 读温度。
- **系统**：`/proc/loadavg`、`/proc/meminfo`、`/proc/stat`、`/proc/uptime`、
  `/sys/class/thermal/thermal_zone*/temp`。
- **CAN**：`arc-can::sniff::Sniffer` 读 socketcan；无 CAN 时
  `snapshot.can.present = false`，不发 `can` 帧。
- **光流**（PMW3901）：`flow-sensor` 驱动 + `RotationCompensator` 旋转补偿。
- **benchmark**：`benchmark` crate 的 `run("all" | "neon" | ...)`。

## 架构

纯逻辑（`message` / `frame` / `hardware` 模块）不做文件/网络 I/O，单测即可在
PC 上跑；I/O（IIO / `/proc` / socketcan / spidev / WebSocket）收敛在
`src/main.rs`。硬件读取通过 trait 抽象（`ImuReader` / `SystemReader` /
`FlowReader`），测试用 `Mock*`。

线程模型：一个 100 Hz 采样线程（IMU/光流喂 `PoseFuser`，顺带排空 CAN 喂
`Sniffer`），一个发布线程（按频率组帧、广播 WebSocket、接收 `cmd`）。

## 待实板验证的字段

- `snapshot.imu` 的 accel/gyro 量纲与符号（IIO scale/轴方向，需核对 LSM6DS3
  的安装朝向与 `in_anglvel` vs `in_gyro` 命名）。
- `snapshot.flow.dx/dy` 的符号与 `cpm`（光流标定 + `FLOW_SIGN`）。
- `can.devices[].manufacturer`/`type` 目前用 `arc-can` 的 FRC 名表（如
  `"CTR Electronics"` / `"Motor Controller"`，非 `"CTRE"`/`"TalonFX"` 等型号名）；
  若要型号名需另加映射。
- `snapshot.pose.ok` 在无视觉绝对定位（AprilTag）前恒为 `false`（`FusedPose::ok`
  需要绝对 fix）；`snapshot.vision` 恒 `present:false`（无相机源）。
- `hello.ip` / `hostname` 的自动探测（当前 `ip` 需环境变量）。
- `bench` 里的硬件项（NEON FMA/DSP、AES 引擎、CAN 满载）由 `benchmark` crate
  在实板给出，`telemetryd` 只负责转发其结果。

## 单元测试

```sh
cargo test -p telemetryd
```

覆盖：`message`（各消息字段名/类型与契约一致）、`frame`（`FusedPose` /
`Sniffer` 的 `DeviceStats`/`BusStats` / `Alert` → JSON）、`hardware`（Mock 数据源）。
