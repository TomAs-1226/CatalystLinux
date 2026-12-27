# Catalyst Arc 监控仪表盘

机器人实时监控仪表盘：连到板上 `telemetryd` 的 WebSocket，实时显示
IMU 姿态、融合位姿、光流、CAN 总线与设备、系统负载，并能在板上跑
性能 benchmark。

## 架构

```
板子 (RK3506G2)
  telemetryd (Rust) ── WebSocket ws://<ip>:8081/ws ──► 浏览器仪表盘 (index.html)
      │
      ├─ IMU (LSM6DS3)  ──┐
      ├─ 光流 (PMW3901)   ├─ sensor-merge → FusedPose
      ├─ 视觉 (AprilTag) ─┘
      ├─ CAN (arc-can::sniff) → 设备表 / 负载 / 告警
      └─ 系统 (/proc, thermal) → CPU/内存/温度
```

- 数据契约见 `docs/telemetry/数据契约.md`
- 后端源码见 `userland/crates/telemetryd/`
- benchmark 源码见 `userland/crates/benchmark/`

## 运行

### 1. 板上跑 telemetryd（编译后）

```sh
TELEMETRYD_PORT=8081 telemetryd \
  --imu /sys/bus/iio/devices \
  --flow /dev/spidev1.1 \
  --can can0
```

（具体参数以 `userland/crates/telemetryd/README.md` 为准。）

### 2. 打开仪表盘

浏览器访问 `http://<arc-ip>:8080/`（需要板内再跑一个静态文件服务器），
或直接本地打开 `index.html` 并让 WebSocket 连板子 IP。

无板子 / 未连后端时，点右上角「模拟数据」按钮可看演示效果。

## 面板说明

| 面板 | 内容 |
|---|---|
| 指标卡片 | 融合位姿 X / 航向 θ / 线速度 / 角速度 / CAN 负载 / CPU / 温度 / 光流质量 |
| 位姿轨迹 | 场地 X-Y 轨迹图（scatter） |
| IMU 姿态 | 三轴加速度 + 陀螺 z 实时波形 |
| CAN 总线 | 负载实时曲线 |
| 系统负载 | CPU / 内存 / 温度曲线 |
| CAN 设备 | 设备 ID、厂商、类型、速率、静默/重复告警 |
| 告警日志 | 设备静默、心跳丢失等事件 |
| Benchmark | NEON / AES / 融合延迟 / 多核加速比 |

## 说明

- 图表用 Chart.js（CDN cdnjs），离线环境需把 `chart.umd.js` 下载到本地。
- 深色科技风，适配桌面与车载平板。
