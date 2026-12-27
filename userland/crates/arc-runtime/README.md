# catalyst-arc-runtime

Catalyst Arc 机器人板上的 `.arc` 运行时：指令集（DSL）、逐条执行引擎、传感器/执行器抽象，
以及 `.arc` 程序包格式。

- 指令集设计：[`docs/instruction-set.md`](docs/instruction-set.md)
- 包格式设计：[`docs/package-format.md`](docs/package-format.md)
- 示例程序：[`examples/imu_broadcast.arc`](examples/imu_broadcast.arc)

## 快速上手（PC 模拟）

```text
cargo run -p catalyst-arc-runtime --bin arc-run -- examples/imu_broadcast.arc
```

核心 API：

```rust
use arc_runtime::{Program, Engine, MockHardware};

let program = Program::parse(script_text)?;   // 解析 DSL
let mut engine = Engine::new(program, MockHardware::default());
engine.run()?;                                // 逐条执行
```

真机只需实现 `arc_runtime::Hardware` trait（读写 IMU、CAN FD、GPIO、ADC、LED 等），
替换 `MockHardware` 即可。包格式（`ArcPackage`）复用 `appkg` 的 gzipped tar 与 Ed25519 签名。
清单里 `hardware =` 写了不认识的权限名（如拼错的 `cann`）是错误，打包与加载都会失败并点名该权限，
见 `docs/package-format.md`。
