# Catalyst Arc 指令集（.arc DSL）

`.arc` 程序是逐条执行的指令脚本：一行一条指令，运行时（`arc_runtime::Engine`）从第一条开始执行，
维护变量、调用栈、事件与定时器，直到 `halt` 或越过最后一条指令。

## 语法基础

- **注释**：`#` 之后到行尾都是注释。
- **标签**：`名字:` 单独成行，或放在同一行指令之前（`loop: read yaw imu.yaw`）。
- **变量**：`let` / `set` 赋值，无需声明，名字是字母、数字、`_`、`-`，不以数字开头。
- **值**有三种类型：
  - 数字 `Number`：十进制（`3`、`-1.5`）或十六进制 `0xA5` / `0x1FFFFFFF`（CAN 字节与 CAN id 常用，最大 32 位）。
    `inf`、`nan` 之类不是数字字面量，是变量名。
  - 布尔 `Bool`：字面量 `true` / `false`。
  - 文本 `Text`：双引号 `"hello world"`。裸词一律当作**变量名**，不是文本。
- **插值**：`log` 与 `record write` 的文本里，`{var}` 会被替换成变量当前值。

一个操作数（operand）要么是字面量，要么是变量名（运行时读它的值）。

## 传感器读取：`read`

```
read 变量 通道
```

把传感器通道读进变量。通道（channel）：

| 通道 | 含义 | 类型 |
| --- | --- | --- |
| `imu.yaw` `imu.pitch` `imu.roll` | IMU 姿态角（度） | Number |
| `accel.x` `accel.y` `accel.z` | 加速度（m/s²） | Number |
| `flow.dx` `flow.dy` | 光流位移（自上次读取） | Number |
| `din.0` … `din.7` | 8 路数字输入 | Bool |
| `adc.0` … `adc.7` | ADC 通道（伏） | Number |
| `can.id` `can.data` | 最近收到的一帧 CAN（id / 数据十六进制文本） | Number / Text |
| `uart.rx` | 串口收到的字节（文本） | Text |
| `millis` | 板上毫秒时钟 | Number |

## 控制输出：`write`

```
write 通道 值
```

| 通道 | 含义 | 值 |
| --- | --- | --- |
| `led.0` … `led.7` | LED 亮度 | 0..=1 |
| `pwm.0` … `pwm.7` | PWM 占空比 | 0..=1 |
| `gpio.0` … `gpio.7` | GPIO 引脚 | 0 / 1（或布尔） |

## 通信

```
can_send 帧ID 字节...      # 发一帧 CAN（ID 与字节可为变量；ID 为整数 0..=0x1FFFFFFF，
                            # 字节为整数 0..=255，最多 64 字节；越界是运行时错误）
uart_write 文本             # 往串口写文本
read rx uart.rx             # 读串口（见上）
```

## 逻辑与流程

```
let n 0                     # 赋值
add d a b   sub d a b   mul d a b   div d a b   mod d a b
neg d a     abs d a
clamp d v lo hi             # 把 v 夹在 [lo,hi]
map d v in_lo in_hi out_lo out_hi   # 线性映射（缩放）
```

```
goto 标签
if a OP b goto 标签         # OP ∈ == != < <= > >=（goto 可省略）
call 标签   …   ret          # 子程序
halt                        # 结束程序（别名 stop / end）
wait 毫秒                    # 睡眠（别名 sleep）
```

## 定时与事件

```
every 毫秒 goto 标签        # 每隔 N 毫秒运行一次该标签（注册定时器；同一标签再执行 every 只会重设周期，不会叠加）
on 事件 goto 标签           # 注册事件处理器（goto 可省略）
emit 事件                    # 从脚本内触发事件
```

事件与定时器处理器以子程序方式进入，须以 `ret` 返回；`wait` 期间不派发。调用嵌套超过 256 层视为错误并停止程序。

内置事件：`collision`（碰撞/敲击检测）、`can`（收到 CAN 帧）、`start`（程序启动后）。
板上硬件层通过 `Hardware::poll_events()` 主动上报事件；脚本用 `emit` 自己触发。
在真实板子上（`arc-run run`）：`collision` 是机器人平面加速度超过阈值（默认 18 m/s²，0.25 s 内只报一次），
`can` 表示上一步以来收到过帧（多帧合并成一个事件，`can.id`/`can.data` 是最新一帧）；
每步最多派发一个板级事件。脚本要用这些事件，清单须声明对应权限（`can` 要 `can`，`collision` 要 `imu`）。

## 日志与记录（写 SD）

```
log 级别 文本               # 级别 ∈ debug info warn error；文本支持 {var} 插值
record open 文件名          # 开始一段记录（板上写到 SD）
record write 文本           # 追加一行（支持插值）
record close                # 结束并落盘
```

## 完整示例

见 `examples/imu_broadcast.arc`：读 IMU 姿态、`log` 上报、`can_send` 广播，循环 5 次后 `halt`。

## 扩展点

- 新指令：在 `instr.rs` 的 `Instr` 枚举加一个变体 + 一个 mnemonic 匹配臂，再在 `engine.rs`
  的 `execute` 里加一段处理。解析与执行分离，扩展不影响既有指令。
- 新通道：在 `channel.rs` 加 `Channel` 变体 + `parse`/`name`，真机硬件在 `Hardware::read`/`write`
  里实现它。
- 表达式：当前用 `add`/`map` 等指令而非中缀表达式，保持解析器最小、可预测；将来可在
  `Arg::parse` 前加一层表达式求值而不改字节码。
