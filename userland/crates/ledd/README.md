# catalyst-ledd — 状态灯 + BOOT 按钮守护服务

把 Arc 板上那一颗红色状态灯用起来,并把 BOOT 按钮变成**可编程**输入。

## 它做什么

1. **状态灯**:每 20ms 读一次板子健康(温度 / 降频 / CAN / IMU),把单颗红色
   LED 切到对应的闪灯模式。单色灯用"模式"而不是"颜色"表达状态:

   | 状态 | 视觉 | 触发条件 |
   |------|------|----------|
   | 开机 Boot | 慢闪(250ms 亮/250ms 灭) | 服务启动初期 |
   | 正常 Ok | 心跳(`heartbeat` trigger) | 一切正常、空闲 |
   | 忙 Busy | 快闪(120/80ms) | 机器人正在跑(driving) |
   | 警告 Warn | 慢双闪(80-80-80-260ms) | CAN 或 IMU 缺一个 |
   | 故障 Fault | 常亮 | 过温/降频,或 CAN+IMU 都缺失 |

2. **BOOT 按钮**:把 SARADC IN1 的 BOOT 按钮(已由设备树 `adc-keys` 绑定成
   `KEY_PROG1` 输入事件)识别成三种**可编程手势**,并通过两种方式发布:

   - 文件:`/run/catalyst/button-events`(JSON lines,追加)
   - Unix socket:`/run/catalyst/button.sock`(每行一条 JSON,实时推给客户端)

   手势:`press`(单击)、`double`(双击)、`long`(长按 ≥800ms)。

   **服务不决定这些手势干什么**——它只上报。消费方(机器人代码、`.arc`
   程序、任何脚本)自己映射,例如:
   - 单击 → 切换 LED 显示模式 / 发一条 NT 数据
   - 双击 → 触发 IMU/光流校准
   - 长按 → 进恢复模式 / 重置配置

## 事件格式

`button-events` 每行一条:

```json
{"event":"press","ts_ms":1735360000000}
{"event":"double","ts_ms":1735360001500}
{"event":"long","ts_ms":1735360003000}
```

## 消费按键事件(示例)

```sh
# 方式 1: tail 文件
tail -f /run/catalyst/button-events

# 方式 2: 连 Unix socket
socat - UNIX-CONNECT:/run/catalyst/button.sock
```

## "driving" 状态怎么来

`ledd` 本身不判断机器人是否在跑,`Health.driving` 默认 false。要接上,
在机器人代码里写一个 flag 文件(或其他机制),例如在开跑时:

```sh
echo 1 > /run/catalyst/driving   # 开跑 → LED 切 Busy 快闪
echo 0 > /run/catalyst/driving   # 结束 → 回 Ok 心跳
```

`ledd` 会在后续版本读取这个文件;当前版本 `driving` 恒 false(见
`read_health`)。如需此能力,在 `read_health` 里补一行读该文件即可。

## 编译与部署

本地无 Rust 工具链时,交云电脑:`cargo build -p catalyst-ledd --release`。
镜像层面:对应 Buildroot 包 `os/package/catalyst-ledd/` + init.d 脚本
`S95catalyst-ledd` 开机自启。

## 设备树依赖

BOOT 按钮需设备树把 SARADC IN1 绑成 `adc-keys`(见
`os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts` 的 `boot_key` 节点)。
未刷含该节点的镜像时,`ledd` 仍能跑(灯正常工作,按键上报空),只是收不到
按键事件。

## 单元测试

纯逻辑(`led` 状态映射、`button` 手势解码、`classify` 健康分级)全部零 I/O、
可单测:`cargo test -p catalyst-ledd`。
