# Catalyst Arc — Cortex-M0 实时核使用说明

## 结论先行

RK3506 的 Cortex-M0 **没有 remoteproc 驱动**。本板用自己的加载模块 `catalyst-arc-m0.ko`
（源码 `firmware/m0/linux/catalyst-arc-m0.c`）把固件放进 SRAM 并启动 M0，核间通信走 Rockchip 的
**rpmsg + mailbox**（`rockchip,rpmsg`）。M0 固件在 `firmware/m0/`（RT-Thread + rpmsg-lite），
构建、测试与上板步骤见 `firmware/m0/README.md`，协议见 `docs/m0-realtime-design.md`。

- 设备树：`os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts`（`mcu@fff84000` 加载节点、`rpmsg`、
  `&mailbox0`、`&mailbox3`、`&reserved_memory`）。原来只开时钟的 `rockchip_amp` 节点已去掉。
- 内核配置：`os/board/catalyst-arc/linux.fragment`（mailbox、rpmsg、`RPMSG_CHAR`）。
- Buildroot 包：`os/package/catalyst-arc-m0/`（`BR2_PACKAGE_CATALYST_ARC_M0`）：编固件、编模块、装 `m0ctl`。

## 地址约定

```
 Linux (A7)                               M0 (Cortex-M0)
     │ 写 mailbox3 A2B（cmd=3, data="RMSG"） ─▶  轮询读取
     │ 收 mailbox0 B2A / mailbox3 B2A        ◀─  写 B2A
     │
     ├─ rpmsg vring    @ 0x07c00000（两个 vring 各 32 KiB；no-map 区共 128 KiB）
     ├─ M0 状态页      @ 0x07c10000（4 KiB，同一 no-map 区内；vring 只用前 64 KiB）
     ├─ rpmsg 消息缓冲 @ 0x07c20000（256 KiB，shared-dma-pool）
     └─ M0 镜像        @ SRAM 0xfff84000（32 KiB，保留区 mcu@fff80000 的上半部分）
```

- 镜像**链接在 M0 地址 0**，固定 32 KiB。加载模块经 SMC `SIP_MCU_CFG`（0x82000028，
  `sip_smc_mcu_config(0, 1, 0xfff84000)`）把 M0 的 0 地址映射到 SRAM 0xfff84000。
- 镜像 0xC0 处是 `image_info`：魔数 `CTM0`、ABI 版本、固件版本、镜像大小、CRC32、状态页/共享区地址、link-id。
  模块逐项校验，不符就不启动。
- rpmsg `rockchip,link-id = <0x03>`；M0 端点名 `rpmsg-raw`、地址 30，Linux 上是 `/dev/rpmsgN`。

## 加载流程（模块做的事）

1. 若 PMU 里 M0 的复位已放开（M0 已在跑，比如模块重装），只接管不重载。
2. 否则保持复位，`request_firmware("catalyst/arc-m0.bin")`（DT 的 `firmware-name`）。
3. 校验镜像 → 清状态页、写入 `timer_hz`/`hclk_hz` → 拷贝到 SRAM 并回读比对。
4. 开时钟（HCLK_M0、STCLK_M0、PCLK_TIMER、TIMER0_CH5 = 24 MHz）、CRU 门控、GRF 校准寄存器。
5. SMC 映射；返回非 0 则报错、M0 留在复位。
6. 放开复位，500 ms 内等状态页出现 `M0ST` 魔数。

任何一步失败，M0 都留在复位里：**没有合格的固件，M0 永远不会运行**。

## A/B 系统槽

固件装在根文件系统的 `/lib/firmware/catalyst/arc-m0.bin`，模块装在 `/lib/modules/…`，两者都跟着系统槽走：
A 槽启动用 A 槽的固件，B 槽用 B 槽的，升级/回退时固件、模块与协议版本始终配套。不需要 U-Boot 参与，
也不需要 `/dev/mem`（与 `STRICT_DEVMEM` 无关）。

## 检查

```sh
dmesg | grep arc-m0                                   # 加载结果、版本、CRC
cat /sys/bus/platform/devices/fff84000.mcu/state      # boot / waiting-for-rpmsg / linked / acquiring / stalled / fault
cat /sys/bus/platform/devices/fff84000.mcu/status     # 心跳、计数、时钟、故障地址
cat /sys/bus/platform/devices/fff84000.mcu/log        # M0 的日志环
ls /dev/rpmsg*                                        # rpmsg_ctrl0 + rpmsgN
m0ctl ping                                            # 一个 PING，打印 M0 回的 TELEMETRY
catalyst-status m0                                    # 一行汇总
```

完整的上板验证步骤（含编码器、时钟同步、重启）见 `firmware/m0/README.md`。
