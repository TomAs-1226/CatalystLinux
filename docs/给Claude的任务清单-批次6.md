# 给 Claude：1.8.3 两个新问题根因 + 修复（CAN 显示 down + M0 核心未打印）

> 2026-12-28，1.8.3 上板实测。两个问题都已定位到根因，见下。

## 问题 1：CAN 状态页一直显示 "down"（实际接口是 UP）

### 现象

- 内核层 `can0` 是 **UP + ERROR-ACTIVE**（正常态），`operstate=up`、`carrier=1`。
- 但 telemetryd 日志每 5 秒刷一条 `can0: Network is down (os error 100); reopening in 5 s`，
  状态页 CAN 显示 down，且 telemetryd 从不发 `can` 类型消息。

### 根因（决定性）

`catalyst-can-probe` 的 `Link::apply()`（`userland/crates/arc-can/src/bin/catalyst-can-probe.rs:114-121`）
在**每次切换候选模式时都先 `down` 再 `up`**：

```rust
fn apply(&self, mode: CanMode, listen_only: bool) -> io::Result<()> {
    self.down();          // ip link set can0 down
    let args = mode.ip_args(listen_only);
    ...
    self.set(&["up"])     // ip link set can0 up
}
```

`run_auto` 在 `Action::Listen`（含 `Idle` 阶段的 5s 监听，`probe.rs` 第 297-302 行
`Action::Listen { mode, ms: idle_ms }`）每次都调用 `link.apply(mode, true)`。所以：

- 没连 CAN 设备 → 总线静默 → prober 停在 `Idle`（`phase=probing`），**这是预期行为**；
- 但 **Idle 阶段每次 5s 监听仍重新 `apply` → down/up**，在 down 的瞬间，
  telemetryd 的 CAN socket `bind`/`recv` 返回 `ENETDOWN`（error 100）。

> 1.8.3 的修复只解决了"不再每 4s 重设 8M 造成 `bitrate error 1.3%`"，但**没解决
> Idle 阶段反复 down/up 导致 telemetryd 的 ENETDOWN**。

### 修复建议

- **方案 A（推荐）**：`Idle` 阶段如果模式没变（一直停在 1M/5M），**不要重复 `apply`**，
  复用上一次已设置好的 link（只在首次进入 Idle、或模式改变时才 `apply`）。
  `Action::Listen` 增加"当前 link 已是该 mode + listen_only 则跳过 down/up"的判断。
- **方案 B**：telemetryd 侧把 `ENETDOWN` 当作"暂时性、等待即可"（不报 down，保持上次
  状态），而不是把 view 置 None。但这是治标，治本还是方案 A。
- 另一个**更根本**的点：没连 CAN 设备时，状态页应该显示"监听中/无总线活动"而不是
  "down"。`/run/catalyst/can` 里 `phase=probing` 已经能反映这个状态，前端应该据此
  区分「接口 down（真故障）」和「probing/静默（正常等待）」。

## 问题 2：Cortex-M0 核心"未打印"（卡在 waiting-for-rpmsg）

### 现象

`dmesg` 里 M0 只有两条日志：

```
catalyst-arc-m0 fff84000.mcu: catalyst/arc-m0.bin: "catalyst-arc-m0 1.0.0", version 1.0.0, crc 84b8a5a4
catalyst-arc-m0 fff84000.mcu: M0 running: state waiting-for-rpmsg, core 187502700 Hz, timer 24000000 Hz
```

之后 M0 再没有任何输出。

### 根因（决定性，已读状态页）

`cat /sys/devices/platform/fff84000.mcu/status`：

```
magic 5453304d        ← M0 固件确实跑起来了
state waiting-for-rpmsg  ← 卡在等 rpmsg 握手
heartbeat 2295683     ← 心跳在涨（1kHz，内核活着，已跑 ~38 分钟）
link_ups 0            ← ★ rpmsg 握手 0 次
rx_frames 0           ← 从没收到 A7 的帧
a7_addr 0             ← ★ A7 的 rpmsg 地址 = 0，A7 从未"说话"
fault_count 0         ← 无故障
```

**结论**：M0 固件加载、启动、运行全部正常（心跳/核心频率/计时器都对），**卡住的原因是
Linux（A7）侧没有任何程序去完成 rpmsg 握手**。

- `catalyst-arc-m0` 内核模块只是 **loader**（加载固件 + 启动 + 暴露 sysfs 状态页），
  **不负责 rpmsg 握手**（`firmware/m0/linux/catalyst-arc-m0.c` 注释明说）。
- rpmsg 握手应由 A7 侧客户端通过 `/dev/rpmsg_ctrl0` 创建 endpoint `"rpmsg-raw"`
  （`CATM0_RPMSG_NAME`，ABI 头 `catalyst_m0_abi.h:43`）来触发；M0 侧 rpmsg-lite 的
  `app/link.c` 在等这个握手。
- 但 `userland/crates/m0-link/src/lib.rs` 明确还是**协议骨架**："There is no M0 firmware
  yet and no `/dev/rpmsg*` backend in this crate: it does no I/O." —— **A7 侧的
  `/dev/rpmsg*` backend 尚未实现**。
- 板上只有 `/dev/rpmsg_ctrl0`（控制节点），没有 `/dev/rpmsg0`（真正的 endpoint 节点），
  印证了没有程序去 open 创建 endpoint。

所以"M0 未打印" = **M0 就绪等待，但 A7 侧 rpmsg 客户端还没写**，M0 永远停在
`CATM0_ST_WAIT_LINK`。

### 修复建议（这是新功能，不是 bug 修复）

实现 A7 侧的 rpmsg 连接，让 M0 从 `waiting-for-rpmsg` 进入 `linked`：

1. **实现 `m0-link` 的 `/dev/rpmsg*` backend**：open `/dev/rpmsg_ctrl0`，创建名为
   `"rpmsg-raw"` 的 endpoint（用 `rpmsg_char` 的 ioctl，或直接 open 后 write 名字），
   拿到 `/dev/rpmsgN`，实现 `M0Channel` trait 的收发。
2. **一个 M0 客户端服务**（或并入某个现有服务，如 telemetryd/arc-jobs）在启动时
   connect，完成握手；握手成功后 M0 状态页 `link_ups` 会从 0 变 1，`state` 变
   `linked`，`a7_addr` 非 0。
3. 握手后可以跑 `m0ctl ping`（`firmware/m0/tools/m0ctl.c`）验证收发。

参考：
- 协议见 `docs/m0-realtime-design.md` §2，A7 侧 `userland/crates/m0-link`。
- rpmsg 名字/端点/地址：`firmware/m0/include/catalyst_m0_abi.h`（`CATM0_RPMSG_NAME`、
  `CATM0_RPMSG_EPT_ADDR=30`、`CATM0_RPMSG_LINK_ID=0x03`）。
- 内核 rpmsg_char 用法可参考主线 `samples/rpmsg/rpmsg_client_sample.c`。

## 优先级建议

- 问题 1（CAN down）是**显示层/链路层的小修**，建议先做，1.8.4 就能解决。
- 问题 2（M0 rpmsg 握手）是**新功能**，工作量较大（要写 rpmsg backend + 客户端），
  可以排到后续版本，不影响 IMU/CAN/网页这些已交付功能。
