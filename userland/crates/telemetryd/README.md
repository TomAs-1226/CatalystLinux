# telemetryd

Catalyst Arc (RK3506G2) 上的只读监控服务: 读 IMU (IIO sysfs)、CAN (只收)、
系统状态, 一个端口上同时提供仪表盘网页和 WebSocket JSON 推送。消息格式见
`docs/telemetry/数据契约.md`。

- `http://<arc>:5805/`: 仪表盘 (`dashboard/index.html`, 编译进二进制, 不依赖外网)
- `ws://<arc>:5805/ws`: 实时数据

端口 5805 在 FRC 场地留给队伍用的 5800–5810 范围内。

## 消息与频率

| type | 频率 | 内容 |
|---|---|---|
| `hello` | 连上时 1 次 | 版本 (`/etc/catalyst/version`)、主机名、本连接的本机 IP、开机时长、是否有 NEON、`/dev/rpmsg*` 是否存在、是否允许 benchmark |
| `snapshot` | 10 Hz | IMU、telemetryd 自己的融合位姿、光流、CAN 摘要、系统 |
| `can` | 2 Hz | 设备表 (`arc-can` 嗅探) |
| `alert` | 事件 | CAN 设备静默/重复 ID、SoC 过热 (>85 °C 报一次, <80 °C 解除)、benchmark 状态 |
| `ping` | 1 Hz | 心跳; 前端 5 s 收不到任何帧就当断线并重连 |
| `bench` | 事件 | `start_bench` 之后的结果 |

位姿是 telemetryd 自己用 IMU (和可选的光流) 积分的, 没有 AprilTag, `ok` 永远为
false, 会漂移: 它**不是** Ghost 的位姿。Ghost 的位姿在 NetworkTables 上。

## 配置 (环境变量)

`telemetryd --help` 列出全部。镜像里由 `/etc/init.d/catalyst-telemetryd` 从
`/data/catalyst/telemetryd.conf` 读 (例子在 `/etc/catalyst/telemetryd.conf.example`)。

| 变量 | 默认 | 说明 |
|---|---|---|
| `TELEMETRYD_BIND` | `0.0.0.0` | 监听地址 |
| `TELEMETRYD_PORT` | `5805` | 端口 |
| `TELEMETRYD_CAN` | 无 | 只收的 CAN 接口, 如 `can0` (服务默认 `can0`) |
| `TELEMETRYD_IMU` | `auto` | `auto` / `off` / 某个 IIO 设备目录 |
| `TELEMETRYD_IMU_HZ` | `50` | IMU 读取上限 (sysfs 单次读取要几毫秒, 别指望上百 Hz) |
| `TELEMETRYD_FLOW` | 无 | PMW3901 的 spidev。它的计数读了就清零: ghostd 在读同一个传感器时**不要**设 |
| `TELEMETRYD_FLOW_CPM` / `_OFFSET` / `_SIGN` | `4000` / `0,0` / `1` | 光流标定 |
| `TELEMETRYD_BENCH` | `0` | `1` 才允许网页启动 benchmark (占满 3 核几秒) |
| `TELEMETRYD_MAX_CLIENTS` | `4` | 同时连接数上限 (1–32) |

## 安全与资源

- 只读: 不发 CAN 帧, 不写 sysfs, 不碰 rpmsg / `rockchip_amp`。
- 没有认证: 谁在机器人网络上都能看。不含任何密钥。
- 每个连接一个线程、有上限; 慢客户端的队列有界 (满了丢帧, 不会吃光内存);
  WebSocket 单条消息上限 4 KiB; 请求头上限 8 KiB, 有读写超时。
- 网页的 CSP 只允许连回本机, 页面里所有数据都以文本插入 (没有 innerHTML)。

## 测试

```sh
cargo test -p telemetryd
```

包括: 消息键与契约逐个对照、`Cmd` 解析、IIO 目录解析 (accel/gyro 分开的两个设备、
每轴/共享 scale 与 offset、温度为毫摄氏度)、/proc 解析、Hub 有界与断开、HTTP 路由、
网页没有外链与 HTML 注入 API 且用到契约里的每个字段、以及一个真实 socket 上的
网页 + WebSocket + 命令往返。
