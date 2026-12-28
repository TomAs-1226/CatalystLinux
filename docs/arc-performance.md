# Catalyst Arc 的 CPU：频率、鉴定和核心分配

1.8.0 起，Arc 的三颗 Cortex-A7 跑在“这块板子实测跑对了的最快频率”上，不会更快。本文写的是怎么做到的、哪些已经从代码里确认、哪些只有上板才能证明。

## 一句话

- **没法加电压。** 核心电压由一颗电阻设定的降压芯片固定，软件改不了。
- **1.7.0 根本没有调频。** 设备树里少了 `cpu-supply`，Rockchip 的 cpufreq 驱动直接放弃。1.8.0 补上后才有调频。
- **开机一律 1.2 GHz。** 1.296、1.416、1.512 GHz 标成 boost 频点，开机时 boost 关着，内核自己挡住。
- **`catalyst-cpu qualify` 一块一块地鉴定。** 逐级升频，三个核同时跑带校验和的负载；取跑过的最高一档再退一档，写进 `/data/catalyst/cpu.conf`。之后每次开机由 `catalyst-perf` 套用。
- **核心分工：** 0 号核管中断和杂事，1 号核给 ghostd（SCHED_FIFO 50），2 号核给后台任务。

## 硬件：电压是死的

核心电源 VDD_0V9 由一颗 SY8089A1AAC 降压芯片从 +5V 降下来，反馈分压是 5.1k 对 10k∥100k（CatalystArc `tools/design4.py`）：

    0.6 V × (1 + 5.1k / 9.09k) = 0.937 V

这个电压是电阻定的，没有 PMIC，没有 I²C，也没有可调的反馈脚，内核和 U-Boot 都改不了它。同一条轨还供 SoC 逻辑（PMU_LOGIC_DVDD0V9）和 AVDD_0V9，所以就算硬件上改，也不只是 CPU 一家的事。SY8089 的 0.6 V 基准有 ±2 % 误差，所以每块板实际落在 0.92–0.96 V 之间。

所以“加电压超频”在这块板上不存在。设备树把这条轨写成 937 mV 的固定稳压器（`vdd_0v9`），并接到三个核的 `cpu-supply` 上。

频率在固定电压下开太高不会烧板：功耗随频率线性涨，温度有下面的保护兜着。真正的风险是**算错**，或者死机。所以“超频”在这里等于：每块芯片都测一遍，留一档余量，温度保护一个不少。

## 1.7.0 为什么没有调频

`drivers/cpufreq/rockchip-cpufreq.c` 的 `rockchip_cpufreq_cluster_init()` 先找 CPU 节点上的 `cpu-supply` 或 `cpu0-supply`，找不到就返回 `-ENOENT`。这样 `cpufreq-dt` 设备根本不会注册。RK3506 不在 `cpufreq-dt-platdev` 的名单里，`CONFIG_CPUFREQ_DT_PLATDEV` 也没开，没有第二条路。结果是 1.7.0 里没有 `/sys/devices/system/cpu/cpu0/cpufreq`，CPU 停在开机时时钟驱动给它的设置上：PVTPLL 的 1.2 GHz 档。设备树里那几行 `status = "disabled"` 其实从来没起过作用。

1.8.0 加上 `cpu-supply = <&vdd_0v9>` 以后，Rockchip 的初始化完整跑一遍：从 OTP 读出芯片的速度档（PVTM），按档挑每个频点的电压，并按档调整 PVTPLL 环长。

## PVTPLL：频率数字只是个标签

RK3506 的 A7 时钟来自 PVTPLL（`clk-pvtpll.c`；`clk-rk3506.c` 在初始化时把 armclk 切到它）。它是一个环形振荡器，速度随电压、温度和芯片本身变化，设计上就是在复刻关键路径的延时。每个频点选的只是环长：

| 频点 (MHz) | 环长 | 慢芯片 | 快芯片 |
|---|---|---|---|
| 1008 | 10 | | 按速度档加长 |
| 1200 | 6 | | 档 ≥ 2 时加长 |
| 1296 | 6 | | 档 ≥ 3 时加长 |
| 1416 | 6 | | 档 ≥ 5 时加长 |
| 1512 / 1608 | 6 | | 档 ≥ 7 时加长 |

（`rk3506_core_pvtpll_table` 加上 `pvtpll_volt_sel_adjust_linear`，环长越长越慢）

电压固定以后，1.2 GHz 及以上各档的区别只剩一件事：Rockchip 给**快**芯片在低频点加长了环，也就是故意放慢。高频点就是把这个放慢收回来。对慢芯片来说，这几档的硬件设置完全一样，开不开 boost 都没区别；对快芯片才真有提升。环永远不会短于 6，这是 Rockchip 在 1.6 GHz 上用的长度。

所以 cpufreq 报的 MHz 只是标签。`catalyst-cpu` 会**实测**时钟：一串互相依赖的加法在 A7 上每拍一条，量两串不同长度的耗时，相减就抵掉了循环开销。实测结果写进 cpu.conf 的 `MEASURED_MHZ`，`catalyst-cpu status` 也会显示。

## 打开了哪些频点，为什么

`os/board/catalyst-arc/dts/rk3506g-catalyst-arc.dts`：

- **≤ 1.2 GHz**：Rockchip 原表，所有速度档都是 0.90 V，低于 0.937 V，可以直接用。
- **1.296 / 1.416 / 1.512 GHz：打开，标 `turbo-mode`。** 在 0.937 V 下，Rockchip 自己的表对这三档分档给电压：1.296 GHz 档 L1 起 0.925 V，1.416 GHz 档 L3 起，1.512 GHz 档 L5 起；没有按档单列的默认值是 0.90 V。OPP 核心会把电压窗口不含 0.937 V 的频点标成不可用（`_opp_supported_by_regulators`，内核日志里是 “OPP not supported by regulators”）。所以慢芯片拿到的 boost 频点会少一些，甚至一个都没有。
- **1.608 GHz：关。** 它写的 PVTPLL 环长和总线分频跟 1.512 GHz 完全一样，打开也只是同一个设置换个名字。而且它的电压从 0.95 V 起，高于这条轨。
- **删掉了 `rockchip,low-temp-min-volt`。** 低于 10 °C 时，Rockchip 会把所有频点的最低电压抬到 0.95 V；固定轨跟不上，每次换频的电压请求都会失败。冷的时候 PVTPLL 会随芯片自己变慢。

注意：速度档要从 OTP 读到（日志里是 `pvtm = …, get from otp`）。如果 OTP 里没有，内核会尝试把电压设到 1.0 V 去测，在固定轨上这一步必然失败，接着就退回“默认”电压列：三个 boost 频点全写 0.90 V，全部可用。这种情况下，内核这道闸就形同虚设，只能靠下面的鉴定。

还有一种情况：`mbist-vmin` 的 OTP 档要求 0.975 V 的芯片，会把所有频点抬到 0.975 V。这样每次换频都会失败，CPU 停在开机频率不动。这样的芯片在 0.937 V 这条轨上本来就不合规格，软件没法补救。

## 开机上限：为什么一定是 1.2 GHz

上限靠内核机制，不靠开机脚本抢时间。这条链路在本内核（armbian rk-6.1-rkr7.2）里逐段读过：

1. `drivers/opp/of.c`：OPP 节点里的 `turbo-mode` 设置 `opp->turbo`。
2. `drivers/opp/cpu.c` 的 `dev_pm_opp_init_cpufreq_table()`：turbo OPP 在频率表里标成 `CPUFREQ_BOOST_FREQ`。
3. `drivers/cpufreq/cpufreq-dt.c`：表里有 boost 频点时调用 `cpufreq_enable_boost_support()`，并出现 `scaling_boost_frequencies`。`boost_enabled` 初值是 false。
4. `drivers/cpufreq/freq_table.c` 的 `cpufreq_frequency_table_cpuinfo()`：boost 关着时跳过 BOOST 频点，所以 `cpuinfo_max_freq` 是 1.2 GHz。策略的最大值不能高于它，任何调速器都选不到更高的频点。
5. `drivers/cpufreq/cpufreq.c` 的 `cpufreq_boost_set_sw()`：打开 boost 只重算 cpuinfo 上限，然后用**当前**的 `policy->max` 更新上限请求，所以打开 boost 本身不会提频。必须再写 `scaling_max_freq`。这就是 `catalyst-perf` 和 `catalyst-cpu` 先开 boost、再提上限的原因；降频时顺序相反。

于是从内核起来到 `catalyst-perf` 运行之间，就算 ondemand 在开机负载下拉到顶，也只有 1.2 GHz。cpu.conf 写坏了、来自别的板、鉴定中途死机，结果都是留在 1.2 GHz。

**只有上板才能确认的：** `cat /sys/devices/system/cpu/cpufreq/boost` 是 `0`，`cpuinfo_max_freq` 是 `1200000`，`scaling_boost_frequencies` 列出了这块芯片实际拿到的 boost 频点。

## 温度

由低到高（管芯温度，TSADC）：

| 温度 | 什么发生 | 来源 |
|---|---|---|
| 75 °C | `catalyst-cpu qualify` 停下当前一档，判“太热”（不算芯片不稳） | catalyst-cpu 默认值 |
| 80 °C | `soc-alert`（被动）：step_wise 一档一档降 CPU 频率，回差 5 °C | 1.8.0 新加（SoC dtsi 里原来只有临界点） |
| 85 °C | Rockchip 系统监控把 CPU 限到 1.008 GHz | `rockchip,temp-freq-table`，保留 |
| 100 °C | 同上，限到 600 MHz | 保留 |
| 115 °C | `soc-crit`（临界）：内核关机 | 保留 |
| 120 °C | TSADC 硬件复位芯片 | `rockchip,hw-tshut-temp`，保留 |

鉴定的上限 75 °C 低于所有这些点，所以鉴定过程中 CPU 不会被降频，测到的就是目标频率。万一被降频了（`scaling_cur_freq` 低于目标），这一档判“被降频”，也不算芯片不稳。

## catalyst-cpu

    catalyst-cpu status                 频率、调速器、温度、降频、鉴定结果
    catalyst-cpu qualify [选项]          鉴定这块板
        --step-seconds N   每档负载时长，默认 180
        --temp-limit C     超过就停，默认 75（40–85）
        --up-to MHZ        不试高于这个的
        --cool-seconds N   两档之间等降温，最多 N 秒，默认 180
    catalyst-cpu set MHZ [--unqualified]  上限设为 MHZ（不得高于鉴定值，除非 --unqualified）
    catalyst-cpu auto                   上限 = 鉴定值（默认）
    catalyst-cpu governor NAME          performance（默认）/ ondemand / schedutil / conservative
    catalyst-cpu apply                  现在套用 cpu.conf（开机服务做的同一件事）
    catalyst-cpu selftest               在本核上跑一轮负载并校验

### 鉴定做了什么

1. 候选频点：内核提供的、从 1.2 GHz 起往上的所有频点（含 boost）。
2. 每一档开始前：等温度降到上限以下 10 °C；把 `STEP_KHZ=<频率>` 写进 `/data/catalyst/cpu.qualify.run` 并 fsync；打开 boost，governor 设为 performance，`scaling_max_freq` 设为这一档，然后确认 `scaling_cur_freq` 真的到了。
3. 每个在线核启动一个 worker 进程（`catalyst-cpu worker`，用 `sched_setaffinity` 绑到这个核）。每个 worker 先实测本核时钟，然后反复跑：
   - **int**：64 位 xorshift*、32 位乘加、循环移位、除法；
   - **fp**：双精度多项式映射加开方和除法，值域一直在 [1, 2)，不会出现非规格化数；
   - **neon**：4×4 个 u32 通道的乘加、移位插入和异或，在 Arc 上用内联汇编直接跑 NEON 单元；
   - **mem**：每核 2 MiB，以 4099 字的步长打乱读改写，越过 L2 访问 DDR。

   每轮四个校验和与源码里的常量（`GOLDEN`）比对。这些常量在 x86 和 armv7（qemu）上由同一组测试核对过：位级确定，不调用 libm 的超越函数，不融合乘加。
4. 一档判失败的情况：任何校验和不对、worker 崩溃（信号或非零退出）、温度超限、频率被降、worker 超时。遇到失败即停。
5. 鉴定值 = 跑过的最高一档**再退一档**。只跑过 1.2 GHz 时就是 1.2 GHz：这是 Rockchip 自己的工作点，不再往下留余量。1.2 GHz 也没跑过时，鉴定值为 0，留在开机上限，并提示检查电源轨和散热。
6. 删掉标记文件，写 cpu.conf（fsync 后改名），然后立刻套用。

按 Ctrl-C 会停掉 worker、恢复设置，cpu.conf 不变。如果板子在某一档**死机或断电**，标记文件会留下来：下次开机 `catalyst-perf` 看到它就停在 1.2 GHz；下次鉴定把那一档记为 `crashed`，只试它下面的档位。如果只是意外断电，删掉 `/data/catalyst/cpu.qualify.run` 重跑即可。

请在台架上鉴定，不要在比赛里跑：它会把三个核都占满。整轮大约是 4 档 × 3 分钟。

### /data/catalyst/cpu.conf

`KEY=VALUE` 格式。开机脚本用 sed 读，从不 source；值只允许字母、数字和 `, : . - _`。

    SERIAL=4e5a1c2b3d4f5a6b      鉴定时的芯片（/proc/cpuinfo 的 Serial）
    QUALIFIED_KHZ=1416000        鉴定值；0 = 没有
    QUALIFIED_AT=2026-12-27 10:00:00 UTC
    STEP_SECONDS=180
    PASSED=1200000,1296000,1416000,1512000
    FAILED=                      例如 1608000:checksum、1512000:crashed、1200000:too-hot
    TEMP_MAX_MC=61500            鉴定过程中最高温度（毫摄氏度）
    MEASURED_MHZ=1200000:1253,…  标签 → 实测时钟
    MAX=auto                     auto 或 kHz
    UNQUALIFIED=no               yes 才允许 MAX 高于鉴定值
    GOVERNOR=performance

SD 卡换到另一块 Arc 上时，SERIAL 对不上，鉴定结果不被使用，板子停在 1.2 GHz，直到在新板上重新鉴定。

## 开机服务 catalyst-perf

`/etc/init.d/catalyst-perf`（default 运行级，在 catalyst-late 之后，在 CAN、ghostd、telemetryd、arc-run 之前），依次做三件事：

1. **频率**：按上面的规则决定上限（与 `catalyst-cpu apply` 一样，`scripts/test-arc.sh` 第 8 节逐条核对），按顺序写 boost 和 `scaling_max_freq`，再设调速器。没有 cpufreq 时只打警告，不让开机失败。
2. **中断**：`/proc/irq/default_smp_affinity` 和每个中断的 `smp_affinity_list` 都设为管家核（默认 0）。CAN、SPI、以太网、USB、SD 卡的中断都在 0 号核上处理；按核分配的中断（定时器）拒绝修改，保持不动。
3. **实时时间片**：`sched_rt_runtime_us` 如果是 0（这样 SCHED_FIFO 任务永远跑不了），恢复成 950000。默认值保留：每秒留 5 % 给失控实时任务所在的核自救。内核没开 `CONFIG_CGROUPS`，所以不存在 `RT_GROUP_SCHED` 的配额问题。

调速器默认用 performance。核心电压固定时降频省不了多少电，而机器人要的是马上就有算力。schedutil 在这版内核里没编译进去；配成它会退回 performance 并打警告。

## 核心分配

| 核 | 用途 | 怎么做到的 |
|---|---|---|
| 0 | 内核杂事、所有设备中断、SSH 等 | catalyst-perf 设中断亲和 |
| 1 | 实时位姿循环：ghostd，SCHED_FIFO 50 | `taskset -c 1 chrt -f 50 ghostd …` |
| 2 | 后台任务（任务服务） | 任务服务自己读 `CATALYST_JOBS_CPUS` |
| 0,2 | telemetryd（nice 10）等不实时也不算重活的服务 | `taskset -c 0,2` |

设置在 `/etc/catalyst/cpus.conf`；要改就复制到 `/data/catalyst/cpus.conf`（按键覆盖），然后重启。服务通过 `/usr/lib/catalyst/cpus.sh` 读取：

    . /usr/lib/catalyst/cpus.sh
    cpus_get JOBS_CPUS 2     # 输出 2，或配置里的值
    cpus_wrap jobs           # 在 OpenRC 脚本里：把 $command 包成 taskset -c 2 …

`cpus.sh` 同样只用 sed 读，非法值（不是 CPU 列表、优先级不在 1–99）被忽略，回到默认值。镜像里没有 taskset 或 chrt 时，服务照常启动，只是不绑核。BusyBox 的 taskset 由 `busybox.fragment` 打开，chrt 原来就有。

这是**软**预留，没有用 `isolcpus`：ghostd 没跑的时候，1 号核照样给别的任务用，不会空着。ghostd 在跑时用 SCHED_FIFO 抢占 1 号核上的普通任务。ghostd 关着的话，可以把 `CATALYST_JOBS_CPUS` 设成 `1-2`，给后台任务两个核。

顺带修了一个问题：telemetryd 的 `nicelevel=10` 以前没有生效。OpenRC 0.56 的 supervise-daemon 只认环境变量 `SSD_NICELEVEL`，所以 telemetryd 其实一直以 nice 0 在跑。现在由脚本导出 `SSD_NICELEVEL`。

Cortex-M0 不在这套里：它有自己的时钟（HCLK_M0），跑 RT-Thread 固件，不受 cpufreq 影响。

## 只有上板才能证明的

拿到第一块 1.8.0 板子时按顺序检查：

1. `dmesg | grep -i -e cpufreq -e opp -e pvtm`：没有 “Failed to initialize dvfs info”；有 `pvtm = …, get from otp` 和 `pvtm-volt-sel=…`（说明速度档是从 OTP 读到的）；记下哪些频点 “not supported by regulators”。
2. `catalyst-cpu status`：`cpufreq: yes`，`max: 1200 MHz (boot cap)`，`boost: off (…)` 列出的频点，温度和两个触发点（80 °C 被动、115 °C 临界）。
3. `cat /sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq` 是 `1200000`，`…/cpufreq/boost` 是 `0`。
4. `catalyst-cpu selftest`：全部通过，并给出一个实测 MHz（在真 A7 上才有意义；qemu 里没有）。
5. `catalyst-cpu qualify`：看每档的实测时钟是否真的随档位上升（慢芯片可能不升，原因见 PVTPLL 一节），以及最高温度。
6. 重启后 `catalyst-status cpu` 显示鉴定值；`ps -o pid,psr,rtprio,ni,comm` 或 `chrt -p $(pidof ghostd)`、`taskset -p $(pidof ghostd)` 确认 ghostd 在 1 号核、FIFO 50；`cat /proc/interrupts` 确认设备中断计数只在 CPU0 上增长。
7. 在机器人上带满载跑一场：`catalyst-status cpu` 一直是 `not throttled`；如果出现降频，说明散热不够，鉴定值高于实际能维持的水平。
8. 拔电重启时故意停在一档上（比如鉴定 1.512 GHz 时断电），确认下次开机停在 1.2 GHz，日志里有 “without finishing”。

## 测试

- `userland/crates/arc-cpu`：`cargo test -p arc-cpu`。单元测试覆盖决策（`plan.rs`）、配置文件（`conf.rs`）、假 sysfs 树（`sysfs.rs`、`status.rs`）、负载的金值（x86 和 armv7 一致，NEON 汇编与纯 Rust 模型逐位相同）。`tests/cli.rs` 在假板子上端到端跑 qualify、set、auto 和中途死机的情形（qemu-user 不能在模拟进程里再启动 ARM 程序，所以只在 x86 上跑）。
- `scripts/test-arc.sh` 第 8、9 节：catalyst-perf 和核心分配，在 dash 和 BusyBox ash 下都通过。
