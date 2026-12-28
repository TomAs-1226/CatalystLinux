//! Compiles the FMA kernel in `c/` with the cc crate.
//!
//! - 32-bit ARM (the RK3506G2's Cortex-A7): `-mfpu=neon-vfpv4
//!   -mfloat-abi=hard`, so the compiler defines `__ARM_NEON` and
//!   `__ARM_FEATURE_FMA` and the NEON kernel is built. The
//!   `neon_is_compiled_exactly_on_armv7` test fails if a toolchain drops the
//!   flag, rather than letting a scalar number be labelled NEON.
//! - Anything else (x86 development machines): the scalar fallback, labelled
//!   as such in the result.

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
