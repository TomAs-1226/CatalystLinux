//! 用 cc crate 编译 `c/` 下的 C 源码, 通过 FFI 暴露给 Rust。
//!
//! - ARMv7 目标 (Rockchip RK3506G2 的 Cortex-A7): 显式开启
//!   `-mfpu=neon-vfpv4 -mfloat-abi=hard`, 让编译器定义 `__ARM_NEON` 从而
//!   启用 C 源码里的 NEON 路径。
//! - 其它目标 (例如 x86 模拟器): C 源码自动回退到等价的标量实现, 结果一致。
//! - 设 `NDSP_NEON=0` 可强制关闭 NEON (调试用)。

use std::env;

fn main() {
    let dir = std::path::Path::new("c");
    let files = vec![
        dir.join("neon_vector.c"),
        dir.join("neon_filter.c"),
        dir.join("neon_quat.c"),
        dir.join("neon_aes.c"),
    ];
    println!("cargo:rerun-if-changed=c");

    let mut build = cc::Build::new();
    build
        .files(&files)
        .include(dir)
        .warnings(false)
        .opt_level(3);

    if env::var("CARGO_CFG_TARGET_ARCH").as_deref() == Ok("arm")
        && env::var("NDSP_NEON").as_deref() != Ok("0")
    {
        build.flag_if_supported("-mfpu=neon-vfpv4");
        build.flag_if_supported("-mfloat-abi=hard");
    }

    build.compile("neon_dsp");
}
