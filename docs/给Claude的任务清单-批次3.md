# 给 Claude 的任务清单 — 批次 3：demo 网页可视化 + 系统状态页 UI 重写

> 本文档是给 Claude 的协作需求说明。目标：新增一个「demo 网页」服务（在浏览器里实时看到 NetworkTables 里 `/Catalyst/Demo/...` 的数据），并重写系统状态页（telemetryd）的前端 UI。
>
> 两个任务彼此独立，可并行实现。**除非明确说明，不要改动后端协议、数据契约、以及任何与任务无关的文件。**

---

## 前置：本仓库的约定（务必遵守）

- **init 系统是 OpenRC**（`BR2_INIT_OPENRC=y`），不是 systemd。
- **服务启动脚本不走 Buildroot package 的 init**，而是放在
  `os/board/catalyst-arc/rootfs-overlay/etc/init.d/`，由
  `os/board/catalyst-arc/post-build.sh` 手工 `link default <服务名>` 挂进 default runlevel。
  新增服务要：写 `rootfs-overlay/etc/init.d/<服务名>` + 在 `post-build.sh` 里 `chmod 0755` 和 `link default`。
- 现有 OpenRC 脚本用 `supervise-daemon` + `respawn_delay` 做崩溃自动重启（参考 `catalyst-telemetryd`、`catalyst-ghostd`）。
- Rust workspace 在 `userland/`，包通过 `userland/Cargo.toml` 的 `members` / `workspace.dependencies` 注册；
  Buildroot 包在 `os/package/`，用 `cargo build --locked --release` 交叉编译。
- 板子是 **RK3506，无 GPU、无显示**，3×A7 核，NEON+vfpv4。前端必须无重依赖、无外链。

---

## 任务 A：demo 网页可视化（新服务）

### 背景与现状

`catalyst-demo`（`userland/apps/demo/`）已经在跑 benchmark 套件 + IMU 传感器融合，
并通过 `catalyst-nt`（`userland/crates/catalyst-nt/`，一个 **NT4.1 publisher，只发不收**）
把数据发布到 NetworkTables 的 `/Catalyst/Demo/...` 下。

它发布的具体主题（`userland/apps/demo/src/main.rs`）：

| 主题 | 类型 | 含义 |
|---|---|---|
| `/Catalyst/Demo/Bench/<name>` | double | 每个 benchmark 一个结果（`neon_fma_gflops`、`dsp_biquad`、`aes_sw`/`aes_hw`、`mem_bw`、`multicore_speedup`、`fusion_latency`） |
| `/Catalyst/Demo/Pose` | struct:Pose2d | 融合位姿（x, y, theta_rad） |
| `/Catalyst/Demo/Velocity` | double[3] | vx, vy, omega |
| `/Catalyst/Demo/Health` | double[3] | pos_sigma, heading_sigma, ok(0/1) |
| `/Catalyst/Demo/IMU/<axis>` | double | 原始 accel/gyro（AccelX/Y/Z、GyroX/Y/Z） |
| `/Catalyst/Demo/Summary` | string | 一行板卡摘要 |

**问题**：`catalyst-demo` 默认连 `127.0.0.1:5810`，期望那里已经有一个 **NT4 server**；
但仓库里目前**没有 NT server**（没有 ntcore），所以 demo 连不上、发不出数据。
而且 demo 是"数据流"，不是网页——用户在浏览器里看不到任何东西。

### 目标

新建一个服务（建议命名 `catalyst-nt-web`，二进制名可叫 `nt-web` 或 `nt-dashboard`），
它同时是：

1. **NT4 server**：让 `catalyst-demo`（以及未来任何 `catalyst-nt` publisher）能连进来、发数据。
2. **网页 + WebSocket**：一个浏览器可打开的仪表盘网页，实时显示 `/Catalyst/Demo/...` 的所有数据。

用户最终体验：刷机开机后，`catalyst-demo` 和 `catalyst-nt-web` 都自动起来，
打开 `http://<arc>:<端口>/` 就能看到 benchmark 数值、位姿、速度、健康、IMU 曲线。

### 技术要求

- **NT4 server 实现**：用 Rust 在仓库里实现一个最小 NT4 服务端（NT4 的 wire protocol：
  接收 NT4 client 的连接、`publish` 消息、`set value` 的 MessagePack 帧；无需实现全套 WPILib 功能，
  只要能接收 `catalyst-nt` 这个 publisher 发的数据、并维护一张 topic→value 表即可）。
  也可以评估是否直接引入一个现成的轻量 Rust NT4 server crate（若有），但要说明来源和许可。
  **重点**：`catalyst-nt` 目前只有 publisher，NT server 是这块缺的一环。
- **与 publisher 的连接约定**：`catalyst-demo` 默认连 `127.0.0.1:5810`。新服务的 NT server 端口
  需要和 demo 的默认地址对齐（要么用 5810，要么统一改 demo 默认地址，两者选一个并在文档里说清楚）。
- **网页/WebSocket**：参考 `telemetryd` 的做法——`tungstenite`（workspace 已锁 0.30）做 WebSocket，
  网页编译进二进制（`include_str!`），**无外链、无框架、纯 HTML+内联 CSS/JS**，数据用文本插入（不用 innerHTML），
  CSP 只允许连回本机。
- **端口**：不要和 telemetryd 的 5805 冲突。建议放在 FRC 场地预留的 5800–5810 区间内挑一个未占用的
  （先确认 5805 是 telemetryd、5810 是 demo 的 NT 默认端口，选一个空端口，比如 5806 或 5808，并写清）。
- **网页内容**（要能看到 NT 数据）：
  - benchmark 卡片：每个 `<name>` 一个数值 + 单位，跑完一轮刷新一次；
  - 位姿：x/y/theta 大数字展示；
  - 速度 vx/vy/omega、健康 pos_sigma/heading_sigma/ok；
  - IMU 六轴（AccelX/Y/Z、GyroX/Y/Z）实时数值（可做成小曲线）；
  - Summary 字符串；
  - 连接状态 + 断线重连（5s 无帧即重连）。
- **打包**：新增 `os/package/catalyst-nt-web/`（Buildroot 包）+ 对应 `Config.in` +
  defconfig 里 `BR2_PACKAGE_CATALYST_NT_WEB=y`；启动脚本放
  `os/board/catalyst-arc/rootfs-overlay/etc/init.d/catalyst-nt-web`，并在 `post-build.sh` 里
  `chmod 0755` + `link default catalyst-nt-web`。
- **catalyst-demo 也要开机自启**：目前 demo 是手动跑。给 demo 也加一个 OpenRC 启动脚本
  `catalyst-demo`（连本机 NT server），同样挂进 default runlevel。这样开机后 demo + nt-web 自动配合。

### 验收标准

1. 开机后 `catalyst-demo` 和 `catalyst-nt-web` 都在跑。
2. 浏览器打开 `http://<arc>:<端口>/` 能看到 benchmark / pose / velocity / health / IMU / summary 的实时数据。
3. 数据是 demo 真实发布出来的（不是网页里的假数据）。
4. 网页无外链、CSP 安全、数据用 textContent 插入。

---

## 任务 B：系统状态页（telemetryd）UI 重写

### 现状

`telemetryd`（`userland/crates/telemetryd/`）是只读监控服务，已经完整：
- 监听 `0.0.0.0:5805`，`/` 是仪表盘网页（`dashboard/index.html`，24KB，`include_str!` 编译进二进制），`/ws` 是 WebSocket JSON 推送。
- 已开机自启（`rootfs-overlay/etc/init.d/catalyst-telemetryd`，supervise-daemon + respawn）。
- 消息类型（见 `docs/telemetry/数据契约.md`）：
  `hello`（版本/主机名/IP/开机时长/NEON/benchmark 许可）、`snapshot`（10Hz：IMU、融合位姿、光流、CAN 摘要、系统）、
  `can`（2Hz 设备表）、`alert`（事件）、`ping`（1Hz 心跳）、`bench`（benchmark 结果）。

**后端和协议已经验证过，不要动。**

### 目标

只重写 **一个文件**：`userland/crates/telemetryd/dashboard/index.html`。

### 要求

1. 单文件 HTML + 内联 CSS/JS，**无外链、无框架**，编译进二进制不依赖外网。
2. 现代化暗色仪表盘风格，卡片化布局，分区清晰（系统 / 资源 / 传感器 / CAN）。
3. 状态一眼可见：
   - 整体健康状态用颜色区分（红=异常/过热、绿=正常、黄=告警）；
   - 各服务/子系统的状态徽章（CAN 是否 UP、IMU 是否读到数据等）。
4. 关键指标大数字展示：CPU 频率、温度、内存、IMU 三轴、融合位姿、CAN 速率。
5. benchmark 入口保留，跑完结果可视化（各 benchmark 名称 + 数值/单位）。
6. 断线重连（5s 无帧即重连）+ 页面显示连接状态。
7. 响应式，适配手机/窄屏。
8. **CSP 只允许连回本机，数据用 `textContent`/DOM 节点插入，不用 `innerHTML`。**
9. 必须用满 `数据契约.md` 里的每个字段（telemetryd 有测试会校验这个：`cargo test -p telemetryd`）。

### 验收标准

1. `cargo test -p telemetryd` 通过（尤其"网页无外链 + 无 HTML 注入 API + 用到契约每个字段"这条测试）。
2. 浏览器打开 `http://<arc>:5805/` 显示新 UI，数据实时刷新。
3. 视觉明显优于现状（现代暗色、卡片、徽章、大数字、响应式）。

---

## 交付要求

- 两个任务各自提交，提交信息清晰（如 `feat: catalyst-nt-web — NT server + dashboard web view`、`ui: telemetryd dashboard redesign`）。
- 改动只涉及上述文件，不要顺手改无关内容。
- 有疑问优先在 `docs/` 里找现有文档（数据契约、README），再决定。
