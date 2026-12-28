# .arc 程序包格式

一个 `.arc` 包 = **manifest + 指令脚本 + 可选资源**，打成 gzipped tar，再用 Ed25519 签名。
归档与签名代码直接复用 `crates/appkg`（`appkg::pack` / `unpack` / `sign` / `verify` / `sha256_hex`），
没有重写，因此与系统更新、应用目录用的是同一套密钥与字节格式。

## 包内文件

```
arc                     # manifest（key = value，见下）
main.arc                # 入口脚本（文件名由 manifest 的 entry 指定，缺省 main.arc）
res/calib.json          # 可选资源，如标定/配置，原样携带
```

打包是可重复的：同一组文件、同一时间戳（`appkg` 固定的 `PACKED_AT`），产出相同字节。

## Manifest（`arc` 文件）

```
id = imu-broadcast
name = IMU 姿态广播
version = 1.0.0
entry = main.arc
needs = 0.1.0
hardware = imu, can
author = your team
licence = MIT
about = 读 IMU 姿态并在 CAN 上广播
```

| 键 | 含义 |
| --- | --- |
| `id` | 程序 id，字母数字与 `-`，≤40（复用 `appkg::valid_id`） |
| `name` | 显示名 |
| `version` | 点分版本号 `1.0.0`（复用 `appkg::valid_version`） |
| `entry` | 入口脚本文件名，缺省 `main.arc` |
| `needs` | 所需最低运行时版本（可选） |
| `hardware` | 用到的硬件，逗号/空格分隔：`imu flow can uart gpio adc led pwm record` |
| `author` / `licence` / `about` | 元信息（可选） |

未知**键**保留不报错（向前兼容，同 appkg 的 `unknown` 约定）。

但 `hardware =` 里的未知**权限名**是错误：`imu, cann` 这样拼错一个，程序就拿不到它要的硬件，
运行前显示的权限清单也不对。`ArcManifest::parse` 把它们记在 `unknown_hardware` 里，
`check()` 为每个报一条 ``hardware: unknown permission `cann` (known: imu, flow, …)``，
`ArcPackage::pack` 拒绝打包，`ArcPackage::load` 拒绝打开（`arc-run` 因此报错退出）。

## 签名

对包字节算 SHA-256，再对如下「声明」做 Ed25519 签名（与 appkg 的 `statement` 同构，
只是首行换成 `catalyst-arc 1`）：

```
catalyst-arc 1
id imu-broadcast
version 1.0.0
sha256 <64位十六进制>
```

- 签名用 32 字节 Ed25519 seed（十六进制）；公钥即 `appkg::public_of`。
- 验证时对信任的公钥逐个 `appkg::verify`；板上信任来源与 appkg 一致
  （镜像 `/etc/catalyst/arc.pub` + 用户添加 `/data/catalyst/arc-keys/*.pub`），
  通过 `arc_runtime::trusted_keys` 读取。

## 板上的签名与权限策略

签名以**分离文件**存放：包 `blink.arc` 的签名是同目录的 `blink.arc.sig`（一行十六进制，
`arc-run sign blink.arc --seed seed.hex` 生成；签的是这份包的原始字节）。`arc-run run` /
开机自动运行（`catalyst-arc-run`）按 `arc_runtime::trust::admit` 决定：

- 有 `.sig` 且受信公钥验证通过 → 运行；有 `.sig` 但验证失败 → 永不运行（允许未签名也不行）。
- 无 `.sig` 的包、裸脚本 → 仅当 `--allow-unsigned` 或存在 `/data/catalyst/arc-allow-unsigned`。
- 程序用到清单 `hardware =` 没声明的硬件 → 启动前拒绝，列出每一行；运行时 `Gated` 再拦一次。

## API（`arc_runtime::pkg`）

```rust
let pkg = ArcPackage { manifest, script, resources };
let bytes = pkg.pack()?;                 // gzipped tar
let loaded = ArcPackage::load(&bytes)?;  // 读回
let sig = pkg.sign(seed_hex)?;           // 签名（hex）
let who = ArcPackage::signed_by(&bytes, id, version, &sig, &keys);
```

## 扩展说明

- **不重写签名**：`ArcPackage::sign` / `signed_by` 内部调用 `appkg::sign` / `verify`，仅 `statement`
  首行不同。若想让 `.arc` 与 app 共用同一根签名密钥，直接复用同一 seed 即可；想隔离权限域，
  则用独立 seed（首行字符串已区分两者，不会串签）。
- **manifest 解析**：与 appkg 的 `Manifest::parse` 同一模式（`key = value` + 未知键保留），
  新字段只加 match 分支，旧运行时读新包不会报错。
- **资源**：`res/` 下文件随包携带，运行时按 `path -> bytes` 取出，可用于标定表、PID 参数等。
