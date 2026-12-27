# Catalyst Arc — Cortex-M0 实时核使用说明

## 结论先行

RK3506 的 Cortex-M0 **没有 remoteproc 驱动**（`drivers/remoteproc/` 里没有任何 Rockchip
驱动）。Rockchip 用的是自家 **AMP 框架**（`rockchip,amp`），核间通信走 **rpmsg + mailbox**。
本板已按此接入：

- 设备树：`os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts`（`rockchip_amp`、`rpmsg`、
  `&mailbox0`、`&mailbox3`、`&reserved_memory` 节点）
- 内核配置：`os/board/catalyst-arc/linux.fragment`（`CONFIG_ROCKCHIP_AMP` 等）

## 数据流与地址约定

```
 Linux (A7)                          M0 (Cortex-M0)
     │ 写消息到 mailbox3  ───────────────▶  收 (NVIC 经 INTMUX)
     │ 收消息读 mailbox0  ◀───────────────  写 mailbox0
     │
     └─ rpmsg vring  @ 0x07c00000 (128 KiB, no-map)
        rpmsg dma pool @ 0x07c20000 (256 KiB, shared-dma-pool)
        M0 代码 SRAM  @ 0xfff80000 (48 KiB, SoC 固定地址)
```

- 固件入口地址 **0xfff80000**（M0 视角即其代码 SRAM，48 KiB）。
- rpmsg `rockchip,link-id = <0x03>`：M0 侧必须用同一 link-id（0x03）。
- `rockchip,rpmsg` 驱动（`drivers/rpmsg/rockchip_rpmsg_mbox.c`）通过
  `drivers/mailbox/rockchip-mailbox.c` 的 rk3576 兼容（rk3506 mailbox 回退到它）工作。

## 1. 交叉编译 M0 固件

工具链：ARM 裸机 `arm-none-eabi-gcc`（`-mcpu=cortex-m0 -mthumb`）。

最小链接脚本（固件链接到 0xfff80000）：

```ld
MEMORY {
    SRAM (rwx) : ORIGIN = 0xfff80000, LENGTH = 48K
}
SECTIONS {
    .text : { *(.vectors) *(.text*) } > SRAM
    .data : { *(.data*) } > SRAM
    .bss  : { *(.bss*) } > SRAM
}
```

Cortex-M0 向量表必须放在最前（`SP` 初值 + reset handler）：

```c
__attribute__((section(".vectors"), used))
const void *vector_table[] = {
    (void *)0xfff8c000,   /* SP 初值：SRAM 顶 */
    reset_handler,        /* reset */
};
```

产物用 `arm-none-eabi-objcopy -O binary fw.elf fw.bin` 得到裸二进制。

## 2. 加载并启动 M0

`rockchip,amp` 驱动**不加载固件**，它只做两件事：使能 M0 时钟域
（`HCLK_M0`/`STCLK_M0`）与 INTMUX 时钟，并暴露 `/sys/rk_amp/boot_cpu`。固件要先被放进
0xfff80000，M0 才会在时钟使能/复位释放后开跑。两条路：

- **A（推荐，纯 Linux）**：一个小的加载器在启动时用 `/dev/mem` 把 `fw.bin` 写进
  0xfff80000，再触发复位释放（写 CRU 的 M0 复位寄存器，或用 `/sys/rk_amp/boot_cpu`）。
- **B（U-Boot）**：在 boot.scr 里 `load` 固件到 0xfff80000 后由 U-Boot 释放 M0，再
  `bootz` 进 Linux。需要确认 Catalyst Arc 的 mainline U-Boot 是否带 M0 释放逻辑。

> 注意：启动路径依赖 Rockchip 的 ATF/OP-TEE 是否实现了 AMP 相关的 SMC 接口
> （`rockchip_amp.c` 里的 `sip_smc_amp_config`）。本板 OP-TEE 为 rkbin 的
> `rk3506_tee_v2.50.bin`，是否带该接口需在板上验证；若不带，走 A 的“直写 SRAM + 复位
> 释放”即可绕过 SMC。

## 3. 核间通信（rpmsg）

- **M0 侧**：链接 Rockchip 的 rpmsg-lite，link-id=0x03，vring 地址 0x07c00000，
  TX 用 mailbox3、RX 用 mailbox0，与设备树一致。
- **Linux 侧**：`rockchip,rpmsg` 注册 virtio rpmsg 总线；`CONFIG_RPMSG_CHAR` 让用户态
  通过 `/dev/rpmsg_ctrl0` + `/dev/rpmsg*` 收发（类似 `rpmsg_char` 标准 API）。
- 首条握手由 Linux 侧发起（link-id 写进 mailbox 的 cmd 字段）；M0 需回以同一 magic。

## 4. 备选方案（不走 rpmsg）

若 rpmsg 链路跑不通，退一步做**裸 mailbox 通信**：保留 `&mailbox0`/`&mailbox3` 与
`rockchip_amp`，去掉 `rpmsg` 节点，Linux 用 `drivers/mailbox/mailbox-test.c`
（`CONFIG_MAILBOX_TEST`）或自写 client 收发；数据放在一个 `no-map` 共享区
（如 0x07c00000），M0 与 Linux 各自读写 + mailbox 打铃。这是最原始、但一定可控的路径。

## 5. 验证步骤

1. 构建后 `dmesg | grep -E 'rockchip-amp|rpmsg|mailbox'` 应看到 amp/rpmsg probe。
2. `ls /sys/rk_amp/` 出现 `boot_cpu`；`ls /dev/rpmsg*` 出现控制与端点节点。
3. M0 固件里点灯/回环一条 rpmsg，Linux 侧用 rpmsg 测试程序收到即通。

## 已改文件

- `dts/rk3506g-catalyst-arc.dts`：`rockchip_amp`、`rpmsg@7c00000`、`&reserved_memory`
  （rpmsg vring/dma、mcu@fff80000）、`&mailbox0`、`&mailbox3`。
- `linux.fragment`：MAILBOX / ROCKCHIP_MBOX / ROCKCHIP_AMP / RPMSG 系列。
