//! 用 cc crate 编译 `c/` 下的 NEON FMA 内核。
//!
//! - ARMv7 目标 (RK3506G2 的 Cortex-A7): 显式开启 `-mfpu=neon-vfpv4
//!   -mfloat-abi=hard`, 让编译器定义 `__ARM_NEON` 从而启用 NEON 路径。
//! - 其它目标 (x86 开发机): C 自动回退到等价标量实现, 结果与 NEON 一致,
//!   因此单元测试可直接 `cargo test` 运行。

use std::env;

fn main() {
    let dir = std::path::Path::new("c");
    println!("cargo:rerun-if-changed=c");

    let mut build = cc::Build::new();
    build.file(dir.join("bench_fma.c")).warnings(false).opt_level(3);

    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm") {
        build.flag_if_supported("-mfpu=neon-vfpv4");
        build.flag_if_supported("-mfloat-abi=hard");
    }

    build.compile("benchmark_neon");
}
