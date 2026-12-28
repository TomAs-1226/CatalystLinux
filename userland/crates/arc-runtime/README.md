# catalyst-arc-runtime

Catalyst Arc 机器人板上的 `.arc` 运行时：指令集（DSL）、逐条执行引擎、传感器/执行器抽象，
以及 `.arc` 程序包格式。

- 指令集设计：[`docs/instruction-set.md`](docs/instruction-set.md)
- 包格式设计：[`docs/package-format.md`](docs/package-format.md)
- 示例程序：[`examples/imu_broadcast.arc`](examples/imu_broadcast.arc)

## 快速上手（PC 模拟）

```text
cargo run -p catalyst-arc-runtime --bin arc-run -- examples/imu_broadcast.arc
```

核心 API：

```rust
use arc_runtime::{Program, Engine, MockHardware};

let program = Program::parse(script_text)?;   // 解析 DSL
let mut engine = Engine::new(program, MockHardware::default());
engine.run()?;                                // 逐条执行
```

包格式（`ArcPackage`）复用 `appkg` 的 gzipped tar 与 Ed25519 签名。
清单里 `hardware =` 写了不认识的权限名（如拼错的 `cann`）是错误，打包与加载都会失败并点名该权限，
见 `docs/package-format.md`。

## `arc-run` 命令

```text
arc-run FILE                  模拟器运行（同 sim，旧用法不变）
arc-run sim FILE              模拟器（MockHardware）：打印日志、CAN 帧、UART
arc-run check FILE [--board]  解析 + 权限检查；--board 再套板上签名策略（run 会拒的它也拒）
arc-run run FILE              在板子真实硬件上运行，直到程序 halt 或 SIGTERM/SIGINT
arc-run sign FILE --seed F    用 F 里的 Ed25519 seed（hex）给包签名，写 FILE.sig
arc-run probe                 板级后端能找到什么：IMU（WHO_AM_I + 一次读数）、CAN、GPIO 线、LED、ADC
```

选项：`--allow-unsigned`、`--sig FILE`（缺省 FILE.sig）、`--keys PATH`（可重复）、`--config FILE`（可重复）。

## 真实硬件：`board::BoardHardware`（Linux）

| 通道 / 调用 | 设备 |
|---|---|
| `imu.yaw/pitch/roll`（度）、`accel.x/y/z`（m/s²，机器人坐标系）、事件 `collision` | LSM6DS3TR-C，`lsm6ds3` crate 在独立线程上读硬件 FIFO；yaw 积分陀螺 z（逆时针正，程序启动时为 0，开头 `imu.bias_ms` 内静止则扣除零偏），pitch/roll 互补滤波；平面加速度 > `collision`（默认 18 m/s²，与 `recovery` 一致）触发 `collision`，0.25 s 内只触发一次 |
| `can_send`、`can.id`、`can.data`、事件 `can` | `arc-can` 的 `CanSocket`（`can0`），用 `try_recv`（MSG_DONTWAIT）不阻塞取帧，`can.*` 是最新一帧 |
| `din.N` | GPIO 线 `DI{N+1}`，输入 |
| `gpio.N` | 板配置里指定的输出线（缺省没有：DI 口在 74LVC245 后面只能输入，配成输出会被拒绝） |
| `led.N` | `/sys/class/leds/<name>`（`led.0` = 状态灯 `red:status`，打开时关掉 heartbeat 触发器） |
| `adc.N` | SARADC，引脚电压（伏）。IN2 = VBAT/11，IN3 = AIN/5.7，程序自己乘分压比 |
| `flow.*`、`pwm.*`、`uart.*` | 本后端没有：程序启动前报错（光流由 ghostd 读） |

- **GPIO 走内核字符设备 uAPI v1**（`GPIO_GET_LINEHANDLE_IOCTL` 等），即板上 libgpiod **1.x**
  的 `gpiofind/gpioget/gpioset` 所用的 ABI。板子内核（armbian linux-rockchip 6.1，`CONFIG_GPIO_CDEV=y`，
  `CONFIG_GPIO_CDEV_V1` 缺省开）v1/v2 都有；镜像用 libgpiod 1.x 是因为 Bootlin musl 工具链的内核头是 5.4。
  直接用 v1 ioctl，不链接 C 库。
- **只打开程序用到的**，并且在第一条指令之前全部打开：缺设备时一次列出所有缺的（如
  `imu: no LSM6DS3 IMU in IIO: … ; can: can0: …; gpio.2: not mapped …`），不会跑到一半才失败，也不会 panic。
- 引擎每步最多收到一个板级事件（collision 优先，其次 can），期间到达的帧/撞击合并成一个待发事件，
  所以总线再忙引擎的事件队列也不会涨。
- 板配置：`/etc/catalyst/arc-board.conf`，再 `/data/catalyst/arc-board.conf`（后者覆盖）。
  全部键与缺省值见 [`examples/arc-board.conf.example`](examples/arc-board.conf.example)
  （镜像里装到 `/etc/catalyst/arc-board.conf.example`）。未知键是错误。

## 权限与签名（板上）

- **权限**：程序用到清单 `hardware =` 没声明的硬件，启动前就拒绝并列出每一行（`perm::check_program`）；
  运行时 `Gated` 再拦一次，没权限的板级事件（`can` 要 `can`，`collision` 要 `imu`）直接丢弃。
  模拟器里同样执行，所以 `sim` 能提前暴露权限错误。
- **签名**（`trust::admit`）：签名是包旁边的 `FILE.sig`。

  | 情况 | 能否运行 | 硬件 |
  |---|---|---|
  | 包 + `.sig` 用受信公钥验证通过 | 能 | 清单声明的 |
  | 包 + `.sig` 验证失败 | **永不**（被改过或签名者不受信） | — |
  | 包、无 `.sig` | 仅当允许未签名 | 清单声明的 |
  | 裸脚本（无清单） | 仅当允许未签名 | 它用到的（运行前打印） |

  允许未签名：`--allow-unsigned`，或存在 `/data/catalyst/arc-allow-unsigned`（开发开关，新卡上没有）。
  受信公钥：`/etc/catalyst/arc.pub`、`/data/catalyst/arc-keys/*.pub`。

## 开机自动运行（`catalyst-arc-run` 服务）

有 `/data/catalyst/autorun.arc` 时，CAN 起来后 `arc-run run` 它；先 `arc-run check --board`，
被拒的程序记日志、不启动。输出进 syslog（`logread | grep arc-run`），程序结束不重启。
关掉：`touch /data/catalyst/autorun.off`（删掉该文件恢复）；没有程序或关掉时开机照常、服务算已启动。

## 只能上板验证的

IMU FIFO 流（INT1 中断、时间戳）、GPIO ioctl 对真实 gpiochip、CAN 收发、LED/ADC 的真实 sysfs、
SIGTERM 后 IIO buffer 是否关闭。单测覆盖其余全部（伪 sysfs 树、ioctl 编号与结构体大小、权限、签名策略、
姿态/撞击算法）。
