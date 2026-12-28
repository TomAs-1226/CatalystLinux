# Catalyst Arc 后台任务服务（arc-jobs）— 契约

> 机器人程序（FrcCatalyst，Java，在 Systemcore 上）通过 NetworkTables 4.1 把工作交给
> Arc；Arc 上的 `arc-jobs` 在自己的核上算完再答回去。Arc 端（`userland/apps/arc-jobs`）
> 和 Java 客户端都**严格按这份契约**实现，谁都不能单方面改主题名、字段名或类型。
> 单位：米、弧度、秒（`ms` 字段为毫秒）。位姿一律 `{"x": m, "y": m, "theta": rad}`。

## 0. 传输层

基路径 `/Catalyst/Arc/Jobs`。四个主题：

| 主题 | NT 类型 | 方向 | 说明 |
|---|---|---|---|
| `Request` | `string` | 机器人 → Arc | 一条请求一个值（JSON） |
| `Response` | `string` | Arc → 机器人 | 每条请求恰好一个回答（JSON） |
| `Status` | `double[]` | Arc → 机器人 | `[beat, queued, running, workers, cpu_temp_c]`，每 100 ms |
| `Jobs` | `string[]` | Arc → 机器人 | 本 Arc 支持的任务名，连接时发布（retained） |

- 机器人发布 `Request`；Arc 以 `{"all": true}` 订阅它，所以同一个机器人循环里连发的几条请求
  一条都不会丢。Java 端订阅 `Response` 时也应使用 `PubSubOption.sendAll(true)`
  （或轮询 `readQueue()`），否则同一周期里的多条回答只能看到最后一条。
- `Status`：`beat` 每次发布加 1（判断 Arc 是否活着：1 s 不变即视为离线）；`queued` 等待中的请求数；
  `running` 正在算的；`workers` 工作线程数；`cpu_temp_c` SoC 温度（读不到时为 NaN）。
- Arc 是 NT4 客户端，连机器人的 NT 服务器（端口 5810），掉线后每 2 s 重连。机器人地址来自
  `/data/catalyst/arc-jobs.conf` 的 `RIO`，没有则由 `/data/catalyst/robot` 的队号推出
  （5805 → 10.58.5.2）；都没有时服务不启动。
- 重连时 NT 服务器会把 `Request` 的当前值再发一遍。Arc 只跳过这样一种值：时间戳早于本次订阅、
  且其 `id` 已经处理过（记最近 1024 个 id）。其余一律处理，所以请求不会因此丢失。
  极少数情况（机器人程序重启后、Arc 连上之前发出的第一条请求恰好与上次运行的某个已答 id 相同）
  会被跳过：客户端超时后用新 id 重发即可。

## 1. 请求

```json
{"id": 17, "job": "path.plan", "args": {"from": {"x": 1, "y": 1, "theta": 0}, "to": {"x": 4, "y": 2, "theta": 1.57}}}
```

- `id`：非负整数（u64），同一次机器人程序运行内唯一。回答带同一个 `id`。
- `job`：任务名（1–64 字符），见 §3。
- `args`：对象；可省略或为 `null`（视为 `{}`）。
- 整条请求最多 256 KiB。

## 2. 回答

成功：

```json
{"id": 17, "ok": true, "result": {...}, "ms": 12.345}
```

失败：

```json
{"id": 17, "ok": false, "error": "blocked: no way round the obstacles (stopped 1.20 m from the goal)", "ms": 3.1}
```

- `ms`：从 Arc 收到请求到回答就绪的时间（含排队），毫秒，精确到微秒。
- 每条请求都有回答，包括格式错误的：

| 情况 | `id` | `error` |
|---|---|---|
| 不是 JSON / 截断 | 能从文本开头读出的 `"id": <数字>`，否则 0 | `bad JSON: …` |
| 超过 256 KiB | 同上 | `request too large: N bytes (at most 262144)` |
| 不是对象 | 0 | `a request must be a JSON object` |
| 没有 id / id 不是非负整数 | 0 | `the request has no id` / `id must be a whole number from 0` |
| 没有 job / 不是字符串 / 太长 | 请求的 id | `the request has no job` / `job must be a string` / `job must be a name of 1 to 64 characters` |
| `args` 不是对象 | 请求的 id | `args must be an object` |
| 未知任务 | 请求的 id | `unknown job "<name>"` |
| 队列已满 | 请求的 id | `busy` |
| 超过该任务的期限（从收到算起，含排队） | 请求的 id | `timeout` |
| 任务内部 panic | 请求的 id | `job panicked: <消息>` |
| 任务自己的参数错误等 | 请求的 id | 各任务的说明文字 |

## 3. 任务

| 任务 | 期限 | 说明 |
|---|---|---|
| `echo` | 2 s | 原样返回，可选烧 CPU（测试、测延迟） |
| `path.plan` | 1 s（计算预算 200 ms） | 起点到终点绕开障碍物的路线 |
| `ghost.smooth` | 5 s | 平滑、重采样一段录下的驾驶（与 `ghostd rebuild` 同一流程） |
| `can.health` | 1 s | CAN 总线每个设备的状况 |
| `log.start` / `log.stop` / `log.list` | 3 s | 黑匣子记录器 |
| `sys.status` | 1 s | 运行时间、每核负载与频率、温度、内存、磁盘、版本 |

`result` 中可能有本文没列出的额外字段；客户端应忽略不认识的字段。

### 3.1 `echo`

args：`{"payload": <任意 JSON>, "work_ms": 0–1000}`（都可省略）。

```json
{"payload": {"hello": "arc"}, "worked_ms": 0.002, "rounds": 0}
```

`work_ms` 超出 0–1000 的整数 → `work_ms must be a whole number from 0 to 1000`。

### 3.2 `path.plan`

args：

| 字段 | 必需 | 范围 / 默认 |
|---|---|---|
| `from`, `to` | 是 | 位姿 |
| `obstacles` | 否 | `[{"x", "y", "r"}]`，0 < r < 20，最多 64 个 |
| `max_v` | 否 | 0.1–6 m/s，默认 4 |
| `max_a` | 否 | 0.1–20 m/s²，默认 3 |
| `robot_radius` | 否 | 0–1.5 m，默认 0.5（障碍物按此膨胀） |

result：

```json
{"poses": [{"x": 1.0, "y": 1.0, "theta": 0.0}, ...], "t": [0.0, 0.1, ...], "duration": 1.9, "length": 3.16, "compute_ms": 5.3}
```

- 用 traj-replan 的动态窗口（DWA）从静止开到静止，沿 `from`→`to` 的直线参考、绕开障碍物；
  swerve（全向）：朝向沿途从 `from.theta` 短弧转到 `to.theta`，与行进方向无关。
- `poses` 每 0.1 s 一个，`t[i]` 为对应时刻（s）；最后一个位姿就是 `to`（规划停在 10 cm 内）。
- 只返回完整路线，不返回半条：
  - 堵死 → `blocked: no way round the obstacles (stopped X m from the goal)`
  - 200 ms 计算预算用完 → `no route within 200 ms of compute`
  - 两点相距 > 25 m → `from and to are X m apart; at most 25 m`
  - 起点/终点在（膨胀后的）障碍物里 → `from is inside obstacles[i] (with the robot's radius)` / `to is …`
  - 参数错误 → `from.x must be a number`、`max_v must be a number from 0.1 to 6`、`obstacles[i] must be {"x", "y", "r"} with 0 < r < 20` 等
- 起终点相距 < 1 cm：`poses` 为 `[from, to]`，`duration` 0。

### 3.3 `ghost.smooth`

args：

| 字段 | 必需 | 说明 |
|---|---|---|
| `samples` | 是 | `[{"t": s, "x": m, "y": m, "theta": rad}]`，2–30000 个 |
| `obstacles` | 否 | 同 `path.plan` |
| `speed_scale` | 否 | 0.1–1.5，默认 1（乘录制时的速度） |
| `max_v`, `max_a`, `robot_radius` | 否 | 同 `path.plan` |

result：

```json
{"poses": [...], "t": [0.0, 0.02, ...], "duration": 3.4, "length": 3.0,
 "stats": {"input_samples": 151, "kept_samples": 151, "slip_samples": 0, "path_points": 61}, "compute_ms": 40.2}
```

- 流程与 `ghostd rebuild` 相同：traj-smooth（去异常值、降权打滑、样条、等弧长重采样）再用
  traj-replan 在仿真里开一遍（绕开 `obstacles`）。`poses`/`t` 每 0.02 s 一个，与 FrcCatalyst
  的 ghost 格式同频。
- 错误：`samples must be a list`、`N samples; at least 2`、`samples[i] must be {"t", "x", "y", "theta"}`、
  `the drive does not move: nothing to smooth`、`blocked before the end of the path (S of L m)`、`timeout`。

### 3.4 `can.health`

args：`{}`。Arc 内有一个只收不发的 CAN 监听线程（arc-can 的 sniffer），这里读它的统计（1 s 窗口）。

```json
{"iface": "can0", "mode": "fd", "bitrate": 1000000, "dbitrate": 5000000, "listen_only": false, "phase": "found",
 "bus_load": 0.1234, "frames_per_s": 850.0, "frames": 123456, "fd_frames": 120000,
 "heartbeat": true, "robot": {"enabled": true, "mode": "teleop", "red_alliance": false},
 "devices": [{"id": "Motor Controller/REV Robotics #3", "type": "Motor Controller", "type_id": 2,
              "manufacturer": "REV Robotics", "manufacturer_id": 5, "number": 3,
              "fps": 100.0, "frames": 5000, "last_seen_s": 0.004, "silent": false, "duplicate": false}]}
```

- `mode`：`fd` / `classic` / `unknown`，来自 CAN 服务写的 `/run/catalyst/can`；`bus_load` 为 0–1。
- `silent`：见过、但 1 s 没再出现；`duplicate`：疑似两个设备用同一个 id。
- `robot`：最近一次 roboRIO/Systemcore 心跳（`mode` 为 disabled / autonomous / teleop / test）；没见过为 `null`。
- 错误：`can0 is down`、`there is no can0`、`not listening: <原因>`、`CAN is off in this service (--can none)`。

### 3.5 `log.start` / `log.stop` / `log.list`

黑匣子：记录 CAN 总线（candump 格式）和 ghostd 发布的融合位姿到
`/data/catalyst/logs/<name>-<YYYYMMDD-HHMMSS>/`（UTC，Arc 的时钟）：`can.log`、`pose.csv`
（`t,x,y,theta`，Unix 秒）、`meta.json`。同一时间只有一个记录。

`log.start` args `{"name": "qual-12"}`（可省略，默认 `log`；1–32 个字母、数字、`_`、`-`）：

```json
{"name": "qual-12", "dir": "/data/catalyst/logs/qual-12-20270315-181502", "cap_bytes": 268435456, "deleted": ["old-20270301-120000"]}
```

- 单个记录上限 `LOG_CAP_MB`（默认 256 MiB），到了就停止写入（`full: true`）。
- 开始前从最旧的删起，直到其余记录加上新记录的上限不超过 `LOG_TOTAL_MB`（默认 1 GiB）；
  `deleted` 列出删掉的。只删本服务的记录目录。
- 已在记录 → `already recording "<name>": log.stop first`；名字不合法 → `name must be 1 to 32 letters, digits, _ or -`。

`log.stop` args `{}`：

```json
{"name": "qual-12", "dir": "...", "bytes": 1234567, "duration_s": 152.3, "frames": 140000, "poses": 7600, "full": false}
```

没在记录 → `not recording`。

`log.list` args `{}`，从旧到新：

```json
{"logs": [{"name": "qual-12", "dir": "qual-12-20270315-181502", "bytes": 1234567, "started": 1773598502.0,
           "duration_s": 152.3, "frames": 140000, "full": false, "recording": false}],
 "total_bytes": 1234567, "cap_bytes": 1073741824, "path": "/data/catalyst/logs"}
```

### 3.6 `sys.status`

args：`{}`。

```json
{"uptime_s": 1234.6, "loadavg": [0.15, 0.10, 0.05], "cpu_temp_c": 48.3,
 "cores": [{"cpu": 0, "load": 0.12, "mhz": 1200.0, "max_mhz": 1512.0, "governor": "performance"}],
 "temps": [{"zone": 0, "type": "soc-thermal", "c": 48.3}],
 "memory": {"total_kb": 124000, "available_kb": 81920, "free_kb": 10000},
 "disk": {"path": "/data", "total_bytes": 3670016000, "free_bytes": 125829120},
 "versions": {"os": "1.8.0-arc", "build": "1700000000", "kernel": "6.1.99", "arc_jobs": "0.1.0"}}
```

`load` 为两次采样（间隔 1 s）之间的占用 0–1；读不到的值为 `null`。

## 4. 执行与限制

- 固定的工作线程池，钉在 Arc 核心规划的 jobs 核上（`/etc/catalyst/cpus.conf` 的
  `CATALYST_JOBS_CPUS`，默认核 2，与 ghostd 的核 1 分开），nice 5，比 ghostd 优先级低。
  线程数默认每个核一个（`WORKERS`）。
- 等待队列默认 16（`QUEUE`），满了回答 `busy`。
- 期限见 §3 表格，从收到请求算起；到期回答 `timeout`，任务在下一次检查时停下，晚到的结果丢弃。
- 任务 panic 被捕获并回答，服务继续运行（板上用 `panic = "unwind"` 的 `arc-jobs` profile 构建）。
- CAN 只收不发。

## 5. 板上自测

不需要机器人：

```sh
arc-jobs call '{"id":1,"job":"sys.status"}'
arc-jobs call '{"id":2,"job":"can.health"}'
arc-jobs call '{"id":3,"job":"path.plan","args":{"from":{"x":0,"y":0,"theta":0},"to":{"x":5,"y":0,"theta":0},"obstacles":[{"x":2.5,"y":0,"r":0.3}]}}'
```
