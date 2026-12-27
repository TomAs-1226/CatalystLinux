# Catalyst Arc — Catalyst Linux 1.7.0 报告

> 写给 Thomas 本机上的 agent 读：本文件自成一体，不需要别的上下文。
> 分支 `arc-1.7.0`（从 `arc` 的 `ece2b99` 切出），只动了 `os/`、`scripts/`、`docs/`，
> 没碰 `userland/crates/` 和 `userland/apps/`（只从中构建 `arc-run` 与 `ghostd`）。**没有 push、没有打 tag、没有发布。**

## 0. 一句话结论

DeepSeek 在 `1accead` 推上来的 OS 改动**原样编不出镜像**（内核补丁打不上、C 版 `arc` 命令编译不过），
C 版 `arc` 解释器的 LOOP / IF-ELSE 有会在示例程序里直接触发的逻辑错误，板级钩子（GPIO、IMU、LED、CAN id）
都指向不存在的路径，包路径还有 shell 注入。这些先全部修好并测过（`a8a1246`）；之后按 **Thomas 的决定（保留更好的
Rust 版 .arc 格式）**，C 运行时整体移除（`2ea7603`），镜像改为内置用 cargo 交叉编译的 Rust `arc-run`。
1.7.0 另外加了：Catalyst Ghost 的 `ghostd`（服务默认关闭）、CAN 开机即用、`catalyst-status`、构建时检查内核配置是否生效
（它当场查出 USB 网卡驱动从 `d93fa79` 起就没进内核）、`scripts/test-arc.sh`。

**镜像（最终版，2026-12-27 加 Ghost Health 后重编）**：`catalyst-linux-1.7.0-arc.img`，687,865,856 字节（656 MiB，稀疏），
sha256 `44fb43286746f3a1489c90b213900ac0abe77813cad19936881f5367ff65bfef`；
xz 压缩版 `catalyst-linux-1.7.0-arc.img.xz` 8,280,192 字节，sha256 `1a6f2e1c4de0e537243f8da44a011e3d0c3aef7a09089b742dc3e9c194871a54`。
源码是 `arc` 分支的 `c825bce`（含 `ghostd` 的 `Health` 心跳和只发位姿模式、CAN 嗅探、未知 hardware 报错、`--locked` 构建；
`ghostd`、`arc-run` 两个包 dirclean 后重新编译，已用 `strings` 确认新 `ghostd` 在镜像里）。
在 t5810：`/data/catalyst-arc-1.7.0/`（`.img`、`.img.xz` 及各自 `.sha256`、`dts-check.txt`、`kconfig-check.txt`）。
本机副本：`~/dev/_worktrees/CatalystLinux-arc/out/`（被 .gitignore 忽略，不在 git 里）。**没有上板启动过。**
（之前的 `063aa972…` 和 `fe395159…` 两版已被取代。）

## 1. 审查了什么

| 对象 | 怎么查的 |
| --- | --- |
| `os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts`（`1accead` 新增的 AMP / rpmsg / reserved-memory / mailbox / crypto / rng 节点，以及 `d93fa79` 的整棵树） | 逐个对照内核源码 `armbian/linux-rockchip@05cf3e64` 里的 `rk3502.dtsi`（标签实际定义处）、`rk3506-amp.dtsi`（Rockchip 官方 AMP 参考）、`include/dt-bindings/clock/*rk3506*`、`drivers/soc/rockchip/rockchip_amp.c`；`scripts/check-arc-dts.sh` 用内核自带 dtc 加 W=1 警告跑过 |
| `os/board/catalyst-arc/linux/patches/0001-*.patch` | 在 Buildroot 里实际 `linux-patch`；对照 `drivers/spi/spi-rockchip.c` 源码 |
| `os/board/catalyst-arc/linux.fragment` | 对照 `drivers/crypto/rockchip/Kconfig`、`drivers/rpmsg/Kconfig`、`drivers/soc/rockchip/Kconfig`、`drivers/mailbox/Kconfig`；构建后用新脚本比对最终 `.config` |
| `os/configs/catalyst_arc_defconfig`、`os/Config.in` | `make catalyst_arc_defconfig` 后看 `.config` 里 `BR2_PACKAGE_CATALYST_ARC_RUNTIME=y` 是否保留（保留了：它依赖的 `LIBGPIOD_TOOLS` 已开） |
| `os/package/catalyst-arc-runtime/`（`arc.c`、`main.c`、`platform.c`、`.mk`、`Config.in`） | 通读；把**原版**代码在 t5810 上用 `gcc -std=c99`（和 `.mk` 同样的参数）编译并配桩函数实跑示例程序，复现问题；修好后写了 27 个用例的测试（`a8a1246`）。**之后整个包按 Thomas 的决定删除**，见 2.3 |
| `os/board/catalyst-arc/examples-arc/` | 打包成 `.arc` 用新旧解释器各跑一遍 |
| `os/board/catalyst-arc/m0-firmware.md` | 对照 `rk3506-amp.dtsi` 与 `rockchip_amp.c`；**M0 固件本身没做**：要 Rockchip RTOS SDK（RT-Thread / HAL），这台机器和 pool 上都没有 |

## 2. 发现的问题

### 2.1 已修复

| # | 位置（`1accead` 原文件:行） | 问题 | 后果 | 修复 |
| --- | --- | --- | --- | --- |
| 1 | `os/board/catalyst-arc/linux/patches/0001-spi-rockchip-add-rk3506-spi-compatible.patch` | `index 000000000000..000000000000` 这一行让 `patch` 以为是“新建文件”，跳过整个补丁并报错 | **Buildroot 停在 `linux-patch`，镜像根本编不出来**（t5810 上实测） | 对着实际内核源码重新生成补丁（`f123bc7`） |
| 2 | 同上补丁的说明 | 声称“缺 `rockchip,rk3506-spi` 导致驱动回退到 rk3066 VER1 绑定、VERSION 寄存器读错、IMU who-am-i 读 0x00” | 说法不成立：`rk3502.dtsi` 的 SPI 节点同时带 `rockchip,rk3066-spi`，本来就能匹配；`spi-rockchip.c:1108` 在 probe 时直接读 `ROCKCHIP_SPI_VERSION` 寄存器区分代际，和 compatible 无关（表里只有 px30 带 quirk 数据）。所以**这个补丁不能解释 IMU 读 0x00**，如果板上真出现过，根因另有所在（见第 5 节） | 补丁保留（加 compatible 无害；`runtime_resume` 吞错误那个修复是真的），说明文字改正 |
| 3 | `os/board/catalyst-arc/linux.fragment:119` | `CONFIG_CRYPTO_DEV_ROCKCHIP_V2=y`：V2 依赖 RV1126/RK356x 等，RK3506 上选不了，Kconfig 静默丢弃 | crypto-v4 引擎没有驱动；提交里说的 AF_ALG 也没开 | 改成 `CRYPTO_DEV_ROCKCHIP_V3`（Kconfig 原文：“crypto v3/v4 for RV1106/RK3506/…”），加 `CRYPTO_USER_API_HASH/SKCIPHER`（`8d3bea1`） |
| 4 | `os/package/catalyst-arc-runtime/src/main.c:88,91` + `.mk:19` | `-std=c99` 下用 `mkdtemp`、`PATH_MAX` 却没定义特性宏 | GCC 14 下是**编译错误**（t5810 上用原版代码实测：implicit declaration of `mkdtemp`、`PATH_MAX` undeclared），`arc` 包编不过 | 加 `_GNU_SOURCE`（`a8a1246`） |
| 5 | `arc.c:293` | `END` 先 `sp--` 再决定是否回到循环头 | `LOOP n` 跑两遍就报 “END without LOOP/IF” 退出——**示例程序 `main.arc` 正好触发**（实测：闪两次灯后 exit 1） | 控制流重写：运行前一次性匹配块（`arc_link`），`END` 只在循环结束时出栈 |
| 6 | `arc.c:287` | 执行到 `ELSE` 时只是翻转标志、继续往下跑 | `IF` 为真时 `ELSE` 分支**也会执行**（实测复现） | 真分支走到 `ELSE` 直接跳到 `END` |
| 7 | `arc.c:269-283` | 条件为假且没有 `ELSE` 时，跳过了 `END` 但栈帧已压入 | 栈帧泄漏，外层 `LOOP` 的 `END` 被当成 IF 的 `END`，循环提前结束 | 同上重写 |
| 8 | `arc.c:248,269` | `ret == 0` 同时表示“IF 帧”和“第 0 行的 LOOP” | 脚本第一行是 `LOOP` 时被当成 IF | 帧加 `kind` 字段 |
| 9 | `arc.c:205` | `CANSEND` 的 id 用十进制/寄存器解析 | 示例里的 `0A080400` 被拒（“unknown value”） | id 按十六进制解析（与 `cansend` 一致），也可用寄存器 |
| 10 | `platform.c:141` | 只有 FD 帧才置 `CAN_EFF_FLAG` | 29 位 id（FRC 设备全是 29 位）在经典 CAN 上被截成 11 位发出 | id > 0x7FF 或写了 3 位以上即 29 位；检查 FD 长度合法 |
| 11 | `arc.c:209` | 数据字节 `strtoul` 不校验 | `1G` 之类静默变成 0x01 | 严格十六进制，支持 `11 22` 与 `1122` 两种写法，最多 64 字节 |
| 12 | `platform.c:57` | `gpioset DI1=1`：这是 libgpiod **2.x** 语法，板上是 1.x（defconfig 注明 Bootlin 工具链内核头太旧，只能用 1.x） | 所有 GPIO 写失败 | 先 `gpiofind` 得到 chip/offset，再 `gpioset gpiochipN off=v` |
| 13 | `platform.c:69` | `strchr(buf,'1')` 判断读值 | 输出里任意位置有 1 就当高电平 | 严格解析 `0`/`1` 并检查退出码 |
| 14 | `platform.c`（`STATUS_LED`） | 状态灯 GPIO 被 `gpio-leds` 驱动占用 | 示例的 `GPIO STATUS_LED 1` 必失败（Device busy） | `STATUS_LED` 走 `/sys/class/leds/red:status`（先关 heartbeat 触发器） |
| 15 | `platform.c:93-108` | IIO 路径写成 `/sys/bus/iio/devices/lsm6ds3tr-c_accel/...`；真实目录是 `iio:deviceN`，名字在 `name` 文件里；还有一段什么也不做的死循环 | `SENSOR IMU_*` 永远失败，陀螺仪读不到 | 按 `name` 查设备；加 `IMU_GYRO_*`、`VBAT`、`AIN`（用 sysfs 的 `in_voltage_scale` 换算 mV，乘板上分压 ×11 / ×5.7） |
| 16 | `main.c:93` | 包路径未加引号直接拼进 `system()` | 路径有空格就失败；可被 shell 注入 | 单引号转义；临时目录退出时删除（原来从不删，/tmp 是 24 MB 的 tmpfs） |
| 17 | `arc.c:79` | 255 字符的行会写 `buf[256]` | 栈上越界写 1 字节 | `arc_decode` 重写，超长报错 |
| 19 | `os/board/catalyst-arc/linux.fragment:61-66`（`d93fa79` 就有） | `rk3506_defconfig` 里 `USB_NET_DRIVERS` 未开，它下面的 `USB_USBNET`、CDC Ethernet、NCM、ASIX、RTL8152 全被 Kconfig 静默丢掉 | USB-A 口插 USB 网卡不工作（README 说可以） | 加 `CONFIG_USB_NET_DRIVERS=m`（`69aadca`）；由新的 `check-arc-kconfig.sh` 在第一次 1.7.0 构建时发现 |
| 20 | `userland/Cargo.lock`（不是 OS 的文件，没改） | 锁文件落后于工作区（之后加的 crate 不在里面），`cargo build --locked` 拒绝构建 | Buildroot 里 `catalyst-arc-run` 构建失败 | OS 包去掉 `--locked`（`bbf91a5`），cargo 在构建目录的副本里补全，已锁定的版本不变。**建议 userland 那边提交一次更新后的 `Cargo.lock`**，之后可以恢复 `--locked` |
| 18 | `scripts/check-arc-dts.sh` | 新加的节点不在 “Arc 自己的节点” 名单里 | 它们的警告会被当成 Rockchip 的、不会让检查失败 | 名单加上 AMP / rpmsg / reserved / mailbox / crypto / rng |

#4–#17 是 C 运行时的问题：在 `a8a1246` 里都修好并有测试，随后 C 运行时整体被删除（2.3），所以它们**在 1.7.0 镜像里已不存在**，
记录在这里是为了说明 DeepSeek 那版代码的状态，也说明 shell 注入（#16）确实修过（单引号转义），不是直接丢掉。

（当时 C 版另外的改动：默认步数上限从 100 万改为不限（机器人程序要跑满一整场比赛，`LABEL/GOTO` 循环加 `SLEEP 20` 几小时就会被原版掐掉）；
新增 `ADD` 指令（计数器）；`arc check` 真的检查（未知指令、参数个数、块不配对、GOTO 无目标或跨块），原版只打印行数。）

### 2.3 Thomas 的决定：保留 Rust 版 .arc 格式，去掉 C 运行时

- 保留的格式：`userland/crates/arc-runtime`（清单文件名 `arc`、脚本 `main.arc`、小写指令 let/read/write/if…goto/call/on/every/can_send/log/record，
  f64/text/bool 值，Ed25519 签名包，见 `crates/arc-runtime/docs/instruction-set.md`）。C 版是另一套语言（大写指令、`manifest` 文件），两者不兼容。
- 做法（`2ea7603`）：删除 `os/package/catalyst-arc-runtime/` 与它的大写示例 `os/board/catalyst-arc/examples-arc/`；新增 Buildroot 包
  `os/package/catalyst-arc-run/`，在 userland 工作区里用 `cargo build --release --locked -p catalyst-arc-runtime --bin arc-run`
  交叉编译到 `armv7-unknown-linux-musleabihf`（Buildroot 的 `PKG_CARGO_ENV`，工具链是 Buildroot 的 host-rust-bin），装到 `/usr/bin/arc-run`，
  示例装到 `/usr/share/catalyst-arc/examples/imu_broadcast.arc`。`build-arc-image.sh` 现在把 `userland/`（不含 `target/`）复制到构建目录。
  依赖由 cargo 按 `userland/Cargo.lock` 的版本在构建时下载，缓存到 Buildroot 下载目录的 `br-cargo-home`。
- **限制**：`arc-run` 目前只有 crate 自带的模拟器（`MockHardware`），在板上只会检查并“空跑”程序，不会驱动 CAN/GPIO。
  所以原计划的“开机自动运行 `/data/catalyst/autorun.arc`”服务一并去掉了——等 crate 有了板级后端（实现 `Hardware` trait：socketcan、
  libgpiod、IIO）再加回来。这部分在 `userland/crates/`，我按要求没有碰。
- manifest 里未知 `hardware =` 名称改为报错：那是 Rust 侧的改动（正在 userland 里进行），OS 侧不需要配合；镜像里打包的是构建时
  `userland/` 里的那一版 crate（本分支合并了 `arc` 的 `bbcae2a`）。

### 2.2 有疑问但没有改（需要上板或 Thomas 决定）

| # | 位置 | 疑点 |
| --- | --- | --- |
| A | `rk3506g-catalyst-arc.dts:103-107`（`rockchip_amp`） | AMP 驱动 probe 时会**打开 M0 的时钟**（`HCLK_M0`/`STCLK_M0`）。现在卡上没有 M0 固件，M0 的 SRAM 是随机内容；若 Boot ROM 没把 M0 保持在复位，打开时钟可能让它跑垃圾代码、乱写总线。没法在没有板子的情况下确认。稳妥做法是没有固件前把 `rockchip_amp` 设为 `disabled`——这是 Thomas 的决定（见第 6 节）。 |
| B | `rk3506g-catalyst-arc.dts:115-124`（`rpmsg@7c00000`） | 与官方 `rk3506-amp.dtsi` 一致的写法（只是把 CPU2 换成了 MCU：mailbox3、link-id 0x03，这两个值来自官方 dtsi 的注释）。M0 不应答时 rpmsg 驱动的行为（超时/报错/卡住）没验证。 |
| C | `rk3506g-catalyst-arc.dts:409`（`mcu@fff80000` 放在 reserved-memory 里） | 0xfff80000 是片上 SRAM，不在 DDR 里；官方 dtsi 也这么写，内核可能打一条 “reserved memory outside of memory” 之类的提示，无害。保持与官方一致。 |
| D | `m0-firmware.md` 的“方案 A：/dev/mem 写 SRAM 再释放复位” | 内核开了 `STRICT_DEVMEM` 时 `/dev/mem` 可能写不了；复位寄存器地址文档里没给。没有 SDK 无法验证。 |
| E | 若板上 IMU who-am-i 真读到 0x00 | 第 2.1 #2 说明了不是 compatible 的问题。可能方向：SPI1 的 RMIO 复用（`rm_io26/27/28`）是否真生效、CS 用 GPIO（`cs-gpios`）时序、`spi-cpol/cpha`（LSM6DS3TR-C 支持 mode 0 和 3，当前 mode 3）、74LVC245 方向、3.3 V 供电。需要示波器/逻辑分析仪或板上 `spidev_test`。 |
| F | `examples-arc/main.arc` | 跑完会把状态灯的 heartbeat 触发器关掉（为了能手动控制），直到重启。可接受，记一笔。 |
| G | 根目录 `README.md` 的 CAN 一行 | 仍写着要手动 `ip link set can0 ... fd on`；1.7.0 起开机自动以 1 Mbit/s 经典 CAN 起来。README 不在我被允许改的目录里，留给合并的人改。 |

## 3. 1.7.0 新功能（都在 Arc 上，都可测）

| 功能 | 文件 | 为什么 |
| --- | --- | --- |
| **CAN 开机即用**：`catalyst-can` 服务在启动时把 `can0` 设为 1 Mbit/s 经典 CAN，`restart-ms 100`（bus-off 自动恢复），`txqueuelen 256`；`catalyst-can-set <bitrate> [dbitrate] \| default \| off \| status` 修改并立即生效，设置存在 `/data/catalyst/can` | `rootfs-overlay/etc/init.d/catalyst-can`、`usr/sbin/catalyst-can-set` | Arc 是 FRC 协处理器，CAN 是它和 roboRIO/电机控制器之间的总线。原来开机 `can0` 是 down 的，`arc` 的 `CANSEND` 和 `arc-can` crate 都用不了；比赛中一次接触不良造成 bus-off，原来要重启才恢复。默认关 FD：FD 帧对经典 CAN 设备就是错误帧。 |
| **`catalyst-status`**：一屏显示 version / uptime / load / temp / memory / data / eth0 / usb0 / can（状态、速率、重启次数、总线错误数）/ imu / m0 / ssh；`catalyst-status can` 只输出一项，方便机器人代码通过 SSH 读 | `rootfs-overlay/usr/bin/catalyst-status` | 赛场上排查“CAN 有没有起来、IMU 在不在、温度多少”只需一条命令。 |
| **`arc-run`（Rust）进镜像**，带示例 `imu_broadcast.arc` | `os/package/catalyst-arc-run/` | Thomas 的决定（2.3）。目前是检查/模拟器。 |
| **Catalyst Ghost：`ghostd` 进镜像**（`/usr/bin/ghostd`，来自 `userland/apps/ghostd`，本分支合并了 `arc` 的 `9744ec5`）；服务 `catalyst-ghostd` 运行 `ghostd run`，**默认关闭**：只有 `/data/catalyst/ghostd.conf` 存在且 `ENABLED=yes` 才启动（根分区只读，所以配置放 `/data`）；带注释的示例 `/etc/catalyst/ghostd.conf.example`（RIO、DEPLOY、NAME、BASE、FLOW=/dev/spidev1.1、FLOW_CPM/OFFSET/SIGN、EXTRA）。关闭时服务算“已启动”（与 catalyst-ssh 关 SSH 时一样），开机不报错；开启后由 supervise-daemon 守护重启，输出进 syslog（`logread \| grep ghostd`）。配置缺 RIO/DEPLOY/NAME 时报错不启动 | `os/package/catalyst-ghostd/`、`rootfs-overlay/etc/init.d/catalyst-ghostd`、`rootfs-overlay/etc/catalyst/ghostd.conf.example` | 协调方要求；`--rio/--deploy/--name` 每台机器人不同，所以不能默认开。 |
| **构建时检查内核配置**：`scripts/check-arc-kconfig.sh` 比对 `linux.fragment` 与最终 `.config`，结果存 `out/kconfig-check.txt` | `scripts/check-arc-kconfig.sh`、`scripts/build-arc-image.sh` | `CRYPTO_DEV_ROCKCHIP_V2` 那种被 Kconfig 静默丢掉的选项以后会被看见。 |
| **测试**：`sh scripts/test-arc.sh`（任何 Linux，几秒）：所有 rootfs 脚本 `sh -n`、`catalyst-status` 用伪造的 /sys 和 `ip` 输出对比、`catalyst-can-set` 参数检查（`arc-run` 的测试是 userland 的 `cargo test`） | `scripts/test-arc.sh` | 原来这些都没有测试。 |

测试结果（t5810，`sh scripts/test-arc.sh`）：全部通过——所有脚本 `sh -n`；`catalyst-status` 伪造板子对比、单项输出、未知项报错、空板子不出错；
`catalyst-can-set` 拒绝 `fast`、`1000000 5M`、`1 2 3`；`catalyst-ghostd` 无配置时关闭、示例原样时关闭、`ENABLED=yes` 时生成的
`ghostd run --rio 10.58.5.2 --deploy /data/ghost/deploy --name auto-left --base Ghost/Rebuilt --flow /dev/spidev1.1 --flow-cpm 4000 --flow-offset 0.0,0.0 --flow-sign +1`
与预期一致、缺 RIO/DEPLOY/NAME 时报错。（C 运行时被删除前，它的 27 个用例 + 打包示例也全部通过，见 `a8a1246`。）
t5810 上没有 shellcheck，也没有 qemu-arm，所以 `arc-run`/`ghostd` 的 ARM 二进制没有实际执行过，只确认了是 32 位 ARM EABI5 静态链接可执行文件。

## 4. 构建

在 t5810 上（`/data` 是大盘），复用了 `/data/pool-work/CatalystLinux-arc/build-arc/` 的下载缓存（硬链接）：

```sh
# 源码同步到 t5810:/data/catalyst-arc-1.7.0/src（os/ scripts/ docs/ userland/，不含 target/）
CATALYST_ARC_BUILD=/data/catalyst-arc-1.7.0/build bash /data/catalyst-arc-1.7.0/src/scripts/build-arc-image.sh
```

过程（都记在 t5810 的 `/data/catalyst-arc-1.7.0/build*.log`）：

1. 原样（DeepSeek 版）只跑 `linux-patch`：**在内核补丁处失败**（2.1 #1）。
2. 修好后的第一次完整构建（当时还带 C 运行时）在开始换成 Rust 运行时时被我中止。
3. 换成 Rust `arc-run` 后**从空的 output 目录完整构建**：2061 s，停在 `catalyst-arc-run` 的 `cargo --locked`（2.1 #20）。
4. 去掉 `--locked`、加入 ghostd 后增量构建：300 s，镜像生成，但 `check-arc-kconfig.sh` 报 6 行没生效（2.1 #19），脚本退出 1。
5. 修好 fragment，`build-arc-image.sh linux-reconfigure all`：390 s，`check-arc-dts`：Arc 自己的节点 0 条警告（21 条都在 Rockchip 的 dtsi 里）；
   `check-arc-kconfig`：**123/123 行生效**；rc=0。

合计约 46 分钟（不含被中止的那次）。最终 rootfs 核对：`/usr/bin/arc-run`（555 KB）与 `/usr/bin/ghostd`（969 KB）都是 ARM 静态可执行文件；
C 版 `/usr/bin/arc` 不存在；`/etc/runlevels/default` 有 `catalyst-can`、`catalyst-ghostd`；`/etc/catalyst/ghostd.conf.example`、
`/usr/share/catalyst-arc/examples/imu_broadcast.arc` 在；内核 `.config` 里 `CRYPTO_DEV_ROCKCHIP_V3=y`、`CRYPTO_USER_API_HASH/SKCIPHER=y`、
`ROCKCHIP_AMP=y`、`RPMSG_ROCKCHIP_MBOX=y`。

| 项 | 值 |
| --- | --- |
| 文件 | `catalyst-linux-1.7.0-arc.img` |
| 大小 | 687,865,856 字节（656 MiB，稀疏） |
| sha256 | `063aa9729fb3fd31a9ed1588510c1006715d53ea28eadc5060ede6d369a6daa2` |
| t5810 | `/data/catalyst-arc-1.7.0/catalyst-linux-1.7.0-arc.img`（构建目录 `/data/catalyst-arc-1.7.0/build/`） |
| 本机 | `~/dev/_worktrees/CatalystLinux-arc-170/out/catalyst-linux-1.7.0-arc.img`（已校验 sha256） |

## 5. 没做 / 做不了的

- **M0 固件**：需要 Rockchip 的 RTOS SDK（RK3506 的 RT-Thread/HAL、rpmsg-lite、链接脚本和启动代码），本机和 pool 都没有。设备树与内核侧已就绪（见 2.2 A–D 的疑点）。
- **上板验证**：没有板子。镜像里的东西只在构建产物层面检查过（文件在、权限对、服务已链接、内核配置生效），没有启动过。
- **README.md**：不在允许修改的目录，CAN 那一行需要更新（2.2 G）。
- `userland/crates/` 的 Rust 代码按要求没碰。`arc-run` 的板级后端（2.3）不在本分支范围内。

## 6. 需要 Thomas 决定的事

1. **没有 M0 固件之前，要不要把 `rockchip_amp`（以及 `rpmsg`）设为 `disabled`？**（2.2 A）我倾向于先关掉，等固件能放进 SRAM 后再开；但没改，因为这是硬件风险判断。
2. **CAN 默认 1 Mbit/s 经典 CAN、FD 关**，对吗？若 Arc 计划挂在 CANivore 那种 CAN FD 总线上，默认值应改成 `1000000 5000000`（或在 `/data/catalyst/can` 里设）。
3. **ghostd 上机前**：在机器人上标定光流（`FLOW_CPM`、`FLOW_SIGN`、`FLOW_OFFSET`）、决定 Arc 上 deploy 目录放哪（示例用 `/data/ghost/deploy`，ghosts 的 CSV 怎么从 roboRIO 拷过来还没有自动化）、`BASE` 用 `Ghost/Rebuilt` 还是 `Ghost`。
4. **`arc-run` 的板级后端**：谁来写、何时写（userland 的 `Hardware` trait 实现：socketcan、libgpiod 1.x、IIO）。写好之后，
   开机自动运行 `/data/catalyst/autorun.arc` 的服务（我在 `77da9aa` 写过、`2ea7603` 删掉了，可直接从历史里拿回来改成调用 `arc-run`）再加回来。
5. **镜像发布**：版本号 1.7.0 只在 `arc-1.7.0` 分支上；`main` 线（CardputerZero）也在 1.6.1。两条线共用 `os/VERSION` 与 `os/CHANGELOG.md`，合并到 `arc` 后 `arc` 与 `main` 的 1.7.0 含义不同——要不要给 Arc 的版本加前缀或单独的 CHANGELOG 段落，由 Thomas 定。
6. IMU 读 0x00 的问题（2.2 E）需要上板测量，代码层面没有可信的修复。

## 7. 提交

分支 `arc-1.7.0`（基于 `arc` 的 `ece2b99`，中途两次合并 `arc`：`853040b` 拿到 `bbcae2a`，`f47ad30` 拿到 ghostd 的 `9744ec5`）。本分支自己的提交：

| 提交 | 内容 |
| --- | --- |
| `f123bc7` | 内核 SPI 补丁能打上了，说明改正 |
| `8d3bea1` | crypto-v4 用 V3 驱动 + AF_ALG；DTS 检查覆盖新节点 |
| `a8a1246` | C `arc` 运行时修复 + 测试（后来整体删除） |
| `77da9aa` | `catalyst-can`、`catalyst-can-set`、`catalyst-status`（以及后来删掉的 autorun 服务） |
| `4f73a76` | `scripts/test-arc.sh`、`scripts/check-arc-kconfig.sh` |
| `d3585fd` | 1.7.0：`os/VERSION` + CHANGELOG |
| `8072cb1` | 测试夹具保留 CRLF |
| `2ea7603` | 换成 Rust `arc-run`，删除 C 运行时与 autorun |
| `9619453` | ghostd 进镜像，服务默认关闭 |
| `bbf91a5` | cargo 不用 `--locked` |
| `69aadca` | USB 网卡驱动真正进内核 |
| （本文件） | `docs/arc-1.7.0-report.md` |
