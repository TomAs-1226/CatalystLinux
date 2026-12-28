# nt-web (catalyst-nt-web)

Catalyst Arc 自己的 NetworkTables 4.1 服务器, 加一个网页: 在浏览器里实时看
`catalyst-demo` 发布到 `/Catalyst/Demo/...` 的所有数据。

| 地址 | 是什么 |
|---|---|
| `ws://<arc>:5810/nt/<客户端名>` | NT4.1 服务器 (子协议 `v4.1.networktables.first.wpi.edu`, 也接受 4.0 的 `networktables.first.wpi.edu`)。catalyst-demo 默认连这里 (`127.0.0.1:5810`), AdvantageScope / OutlineViewer 也能连 |
| `http://<arc>:5806/` | 网页 (`page/index.html`, `include_str!` 编译进二进制, 无外链、无框架) |
| `ws://<arc>:5806/ws` | 网页自己的 JSON 推送 |

5805 是 telemetryd, 5810 是 NT4 的标准端口, 都在 FRC 场地留给队伍的 5800–5810
范围内。镜像里由 `/etc/init.d/catalyst-nt-web` 开机启动 (默认开, 在核心计划的
后台核 0,2 上, nice 10), 设置在 `/data/catalyst/nt-web.conf`
(例子 `/etc/catalyst/nt-web.conf.example`)。

## NT4 实现了什么

- 文本帧 (JSON 数组): 客户端的 `publish` / `unpublish` / `setproperties` /
  `subscribe` (精确名或 `prefix`, 支持 `topicsonly`) / `unsubscribe`;
  服务器回 `announce` (发布者自己的 topic 带 `pubuid`) / `unannounce` / `properties`。
- 二进制帧 (MessagePack, 用 workspace 已锁的 `rmpv`): `[id, µs, type, value]`,
  一条消息里可以有多个。值转发给所有匹配的订阅者, 并保存最后一个值, 新订阅者
  先收到它。时间戳为 0 的值由服务器盖上自己的时间。
- 时间同步: 客户端的 `[-1, 0, type, 客户端µs]` 回 `[-1, 服务器µs, type, 客户端µs]`
  (catalyst-nt 的 `offset_from_reply` 就是按这个算偏移)。
- 一个 topic 在最后一个发布者离开时删除, 除非它是 `retained` / `persistent`
  (所以 `/.schema/struct:Pose2d` 会留下)。

没实现: `periodic` 限速 (值来了就发)、`all`、跨重启的持久化、RPC。

和任何 NT 服务器一样, 机器人网络上谁都能连上来发布; 它只是内存里的一张表,
没有别的入口。限制: 16 个 NT 客户端、4 个网页、4096 个 topic、1 MiB 一条消息;
跟不上的客户端 (队列满 2048 条) 会被断开, 不会拖住别人。

## 网页的 JSON (`/ws`)

| type | 何时 | 字段 |
|---|---|---|
| `hello` | 连上时 | `prefix`, `nt_clients`, `publishers`, `topics` |
| `value` | 新值 (连上时先把前缀下每个已有的值发一遍) | `topic`, `ntype`, `ts`, `value` |
| `gone` | topic 被删除 | `topic` |
| `ping` | 每秒 | `nt_clients`, `publishers`, `topics` |

`value`: 数字/字符串/布尔/数组原样 (NaN、无穷为 `null`); `struct:Pose2d`
(3 个小端 f64) 解成 `{"x","y","theta"}` (米、弧度); 其它 raw 是 `{"bytes": 长度}`。
网页 5 秒收不到任何帧就重连。

## 网页

Bezel 风格 (Thomas 自己的设计规范, 暗色), Detent 的弹簧做动效 (CSS `linear()`),
尊重 `prefers-reduced-motion`。顶部的状态岛显示连接状态 (实心版: 底下只有纯色背景,
不值得为它跑 WebGL 玻璃)。内容: Summary、融合位姿 x/y/θ、速度、健康 (σ 和 ok)、
IMU 六轴 (各带 12 秒的小曲线, canvas 画, 无库)、benchmark 卡片 (名字、数值、单位)。
数据只用 `textContent` / DOM 节点插入; CSP: `default-src 'none'`, 脚本和样式只许内联,
`connect-src` 只许连回浏览器请求的这台板子。

## 环境变量

`nt-web --help` 列出全部: `NTWEB_BIND` (0.0.0.0)、`NTWEB_NT_PORT` (5810)、
`NTWEB_WEB_PORT` (5806)、`NTWEB_PREFIX` (`/Catalyst/Demo/`)、`NTWEB_MAX_NT` (16)、
`NTWEB_MAX_WEB` (4)。

## 测试

`sh scripts/test-arc-crates.sh` (x86 + armv7/qemu, 含 clippy -D warnings)。
测试里把 catalyst-demo 用的真 `catalyst_nt::Publisher` 连到本服务器 (127.0.0.1 临时端口),
发 double / struct:Pose2d / double[] / string, 检查表、一个 NT 订阅者、网页推送都收到;
另有 MessagePack 编解码、握手子协议、时间同步、网页 CSP / 无外链 / 无 innerHTML 的测试。
