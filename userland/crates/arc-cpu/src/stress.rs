//! The qualification load: four kernels that keep a core's integer pipe and
//! divider, its double-precision FPU, its NEON unit and its memory path busy,
//! each folding everything it computes into one 64-bit checksum.
//!
//! Every kernel is deterministic down to the bit on every machine: integers
//! wrap, the floating point uses only `+ - * /`, `sqrt` and `floor` (all
//! exactly rounded by IEEE 754, never fused, and the values stay well away
//! from denormals), and nothing calls libm's transcendentals, which differ
//! between C libraries. So the checksums are constants, written down below
//! ([`GOLDEN`]) and checked by the tests on x86 and on armv7. A core running
//! too fast for its voltage gets one wrong and the step fails.

/// How much work one round of each kernel does. Part of the golden values:
/// changing any of these changes [`GOLDEN`].
pub const INT_ITERS: u32 = 400_000;
pub const FP_ITERS: u32 = 200_000;
pub const NEON_ITERS: u32 = 100_000;
/// 2 MiB of u32 words per worker: past the A7s' shared L2, so the walk goes to DDR.
pub const MEM_WORDS: usize = 1 << 19;
pub const MEM_PASSES: u32 = 2;

/// The kernels, in the order of a [`Round`]'s checksums.
pub const KERNELS: [&str; 4] = ["int", "fp", "neon", "mem"];

/// Rounds cycle through this many seeds; [`GOLDEN`] has a row for each.
pub const SEEDS: usize = 8;

/// The four checksums of one round.
pub type Round = [u64; 4];

/// What every round must come to, per seed: int, fp, neon, mem.
/// `catalyst-cpu golden` prints this table from the code as it stands.
pub const GOLDEN: [Round; SEEDS] = [
    [0xc995744cfc16e7c8, 0x95e2046425a480c0, 0xcdeeb51b87de87ad, 0x2ece1d38676d0e47],
    [0x30d77c5d161b8396, 0x948c799884cb0b00, 0xf15903ffbe96acba, 0xc8abd76e30b51eb5],
    [0xebb7ea6af7ae4c21, 0xea11db5a725209b4, 0x4ea3135a4f01f91f, 0xe8b2248b18bd6bbc],
    [0x3fca733c8ff108df, 0xeb76953369f4c569, 0x513328f1b7b59761, 0x076fe2674cd7afab],
    [0x4596d9c494ce35c6, 0xf64f3bdd735d80d7, 0x5150d0105ecab5d1, 0xf3dd8023bf9504ba],
    [0x10c31af8290be55e, 0xfb693ec845df84d5, 0x4f7b8d659f268074, 0x9b8a8a4c66782cf9],
    [0xe19e6ab368c3f8c2, 0x684a6d1919179dc2, 0x61b11c3e7973f3b1, 0x7f8f5e6d77558791],
    [0xc25aced7fa48dc40, 0x5cb1b8ee6cc676bb, 0xf471f3fb4c1a7e03, 0xfd4fd77f738cf0e3],
];

fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Integer: 64-bit xorshift*, 32-bit multiply-adds, rotates and hardware
/// (or library) division.
pub fn int_kernel(seed: u64, iters: u32) -> u64 {
    let mut s = seed;
    let mut x = splitmix64(&mut s) | 1;
    let mut a = splitmix64(&mut s) as u32;
    let mut acc = splitmix64(&mut s);
    for i in 0..iters {
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        let r = x.wrapping_mul(0x2545_F491_4F6C_DD1D);
        a = a.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let d = ((r >> 40) as u32 & 0xFFFF) | 3;
        let q = a / d;
        let m = a % d;
        acc = acc.rotate_left(7) ^ r;
        acc = acc.wrapping_add((u64::from(q) << 17) | u64::from(m));
        acc ^= u64::from(a.rotate_right(i & 31)).wrapping_mul(u64::from(d));
    }
    acc
}

/// Double precision: a bounded polynomial map with square roots and
/// divisions. x stays in [1, 2) and y in [1.3, 1.8], so nothing is ever
/// denormal, infinite or NaN.
pub fn fp_kernel(seed: u64, iters: u32) -> u64 {
    let mut s = seed;
    let mut x = 1.0 + (splitmix64(&mut s) % 1_000_000) as f64 / 1_000_000.0;
    let mut y = 1.5_f64;
    let mut acc = splitmix64(&mut s);
    for _ in 0..iters {
        let t = x * x - y * 0.75 + 0.125;
        y = (x * 1.5 + 0.25).sqrt();
        let z = t / (1.0 + y) + 1.0;
        x = 1.0 + (z - z.floor());
        acc = acc.rotate_left(5) ^ x.to_bits() ^ y.to_bits().rotate_left(32);
    }
    acc
}

/// The NEON kernel's state: four vectors of four u32 lanes.
type Lanes = [[u32; 4]; 4];

const NEON_K: [u32; 4] = [0x9E37_79B1, 0x85EB_CA77, 0xC2B2_AE3D, 0x27D4_EB2F];

fn neon_init(seed: u64) -> Lanes {
    let mut s = seed;
    let mut v = [[0u32; 4]; 4];
    for row in v.iter_mut() {
        for lane in row.iter_mut() {
            *lane = splitmix64(&mut s) as u32;
        }
    }
    v
}

fn neon_fold(v: &Lanes) -> u64 {
    let mut acc = 0x5EED_u64;
    for row in v {
        for &lane in row {
            acc = acc.rotate_left(13) ^ u64::from(lane);
            acc = acc.wrapping_mul(0x100_0000_01B3);
        }
    }
    acc
}

/// What the NEON kernel computes, lane by lane in plain Rust: for each
/// vector r in turn, m = v[r] * K + v[r+1], v[r] = rotl(m, 7) ^ v[r+1]
/// (v[3] takes the already updated v[0]). The model is the definition; on
/// the Arc [`neon_kernel`] runs it on the NEON unit and the tests hold the
/// two equal.
pub fn neon_model(seed: u64, iters: u32) -> u64 {
    let mut v = neon_init(seed);
    for _ in 0..iters {
        for r in 0..4 {
            let next = v[(r + 1) & 3];
            for l in 0..4 {
                let m = v[r][l].wrapping_mul(NEON_K[l]).wrapping_add(next[l]);
                v[r][l] = m.rotate_left(7) ^ next[l];
            }
        }
    }
    neon_fold(&v)
}

/// The NEON kernel: on 32-bit ARM the loop runs in NEON registers (q0-q3
/// the state, q4 the constants), elsewhere it is [`neon_model`].
pub fn neon_kernel(seed: u64, iters: u32) -> u64 {
    #[cfg(target_arch = "arm")]
    {
        let mut v = neon_init(seed);
        if iters > 0 {
            neon_arm(&mut v, iters);
        }
        neon_fold(&v)
    }
    #[cfg(not(target_arch = "arm"))]
    {
        neon_model(seed, iters)
    }
}

/// Whether [`neon_kernel`] really runs on a NEON unit in this build.
pub const NEON_IS_SIMD: bool = cfg!(target_arch = "arm");

#[cfg(target_arch = "arm")]
fn neon_arm(v: &mut Lanes, iters: u32) {
    // The Rust armv7 target leaves NEON off for the compiler, so the
    // assembler is told about it here; only d0-d13 (q0-q6) are used, all
    // declared, and the compiler saves d8-d15 itself.
    unsafe {
        core::arch::asm!(
            ".fpu neon",
            "vld1.32 {{d0-d3}}, [{v}]!",
            "vld1.32 {{d4-d7}}, [{v}]",
            "sub {v}, {v}, #32",
            "vld1.32 {{d8-d9}}, [{k}]",
            "2:",
            // v0 = rotl(v0 * K + v1, 7) ^ v1
            "vmov q5, q1",
            "vmla.i32 q5, q0, q4",
            "vshl.i32 q6, q5, #7",
            "vsri.32 q6, q5, #25",
            "veor q0, q6, q1",
            // v1 from v2
            "vmov q5, q2",
            "vmla.i32 q5, q1, q4",
            "vshl.i32 q6, q5, #7",
            "vsri.32 q6, q5, #25",
            "veor q1, q6, q2",
            // v2 from v3
            "vmov q5, q3",
            "vmla.i32 q5, q2, q4",
            "vshl.i32 q6, q5, #7",
            "vsri.32 q6, q5, #25",
            "veor q2, q6, q3",
            // v3 from the new v0
            "vmov q5, q0",
            "vmla.i32 q5, q3, q4",
            "vshl.i32 q6, q5, #7",
            "vsri.32 q6, q5, #25",
            "veor q3, q6, q0",
            "subs {n}, {n}, #1",
            "bne 2b",
            "vst1.32 {{d0-d3}}, [{v}]!",
            "vst1.32 {{d4-d7}}, [{v}]",
            v = inout(reg) v.as_mut_ptr() => _,
            k = in(reg) NEON_K.as_ptr(),
            n = inout(reg) iters => _,
            out("d0") _, out("d1") _, out("d2") _, out("d3") _,
            out("d4") _, out("d5") _, out("d6") _, out("d7") _,
            out("d8") _, out("d9") _, out("d10") _, out("d11") _,
            out("d12") _, out("d13") _,
            options(nostack),
        );
    }
}

/// Memory: fill `buf` from the seed, then walk it with a stride that
/// misses the caches, reading, mixing and writing back, then sum it.
pub fn mem_kernel(seed: u64, buf: &mut [u32], passes: u32) -> u64 {
    if buf.is_empty() {
        return 0;
    }
    let mut s = seed;
    let mut lcg = splitmix64(&mut s) as u32;
    for w in buf.iter_mut() {
        lcg = lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        *w = lcg;
    }
    let n = buf.len();
    // 4099 words (16 KiB + 4 bytes): a new cache line, and soon a new page,
    // every step; prime, so the walk visits every word.
    let stride = 4099 % n.max(1);
    let stride = if stride == 0 { 1 } else { stride };
    let mut acc = splitmix64(&mut s);
    let mut i = 0usize;
    for p in 0..passes {
        for _ in 0..n {
            let w = buf[i];
            let m = w.rotate_left(p + 3) ^ (acc as u32);
            buf[i] = m.wrapping_mul(0x0100_0193);
            acc = acc.rotate_left(1) ^ u64::from(m);
            i += stride;
            if i >= n {
                i -= n;
            }
        }
    }
    for (j, &w) in buf.iter().enumerate() {
        acc = acc.wrapping_add(u64::from(w) ^ j as u64);
    }
    acc
}

/// One round of all four kernels with seed `seed % SEEDS`, at the sizes
/// [`GOLDEN`] was made at. `buf` must hold [`MEM_WORDS`] words.
pub fn round(seed: usize, buf: &mut [u32]) -> Round {
    let s = (seed % SEEDS) as u64;
    [
        int_kernel(s, INT_ITERS),
        fp_kernel(s, FP_ITERS),
        neon_kernel(s, NEON_ITERS),
        mem_kernel(s, &mut buf[..MEM_WORDS], MEM_PASSES),
    ]
}

/// A kernel that came out wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    pub kernel: &'static str,
    pub seed: usize,
    pub got: u64,
    pub want: u64,
}

/// Holds a round's checksums against [`GOLDEN`].
pub fn check(seed: usize, got: &Round) -> Result<(), Mismatch> {
    let want = &GOLDEN[seed % SEEDS];
    for k in 0..4 {
        if got[k] != want[k] {
            return Err(Mismatch { kernel: KERNELS[k], seed: seed % SEEDS, got: got[k], want: want[k] });
        }
    }
    Ok(())
}

/// The golden table as Rust source, from the code as it stands.
pub fn golden_source() -> String {
    let mut buf = vec![0u32; MEM_WORDS];
    let mut out = String::from("pub const GOLDEN: [Round; SEEDS] = [\n");
    for s in 0..SEEDS {
        let r = round(s, &mut buf);
        out.push_str(&format!(
            "    [0x{:016x}, 0x{:016x}, 0x{:016x}, 0x{:016x}],\n",
            r[0], r[1], r[2], r[3]
        ));
    }
    out.push_str("];\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_round_matches_the_golden_table() {
        let mut buf = vec![0u32; MEM_WORDS];
        for s in 0..SEEDS {
            let r = round(s, &mut buf);
            assert_eq!(check(s, &r), Ok(()), "seed {s}: {r:#x?}");
        }
    }

    #[test]
    fn the_neon_kernel_is_its_model() {
        for seed in [0u64, 1, 7, 0xDEAD_BEEF, u64::MAX] {
            for iters in [0u32, 1, 2, 3, 17, 1000] {
                assert_eq!(neon_kernel(seed, iters), neon_model(seed, iters), "seed {seed} iters {iters}");
            }
        }
    }

    #[test]
    fn neon_runs_on_neon_on_the_arc() {
        assert_eq!(NEON_IS_SIMD, cfg!(target_arch = "arm"));
    }

    #[test]
    fn a_wrong_result_is_caught_and_named() {
        let mut r = GOLDEN[3];
        r[2] ^= 1 << 17;
        let m = check(3, &r).unwrap_err();
        assert_eq!((m.kernel, m.seed), ("neon", 3));
        assert_eq!(m.want ^ m.got, 1 << 17);
        // Seeds wrap.
        assert_eq!(check(3 + SEEDS, &GOLDEN[3]), Ok(()));
    }

    #[test]
    fn kernels_depend_on_their_seed_and_size() {
        assert_ne!(int_kernel(1, 1000), int_kernel(2, 1000));
        assert_ne!(int_kernel(1, 1000), int_kernel(1, 1001));
        assert_ne!(fp_kernel(1, 1000), fp_kernel(2, 1000));
        assert_ne!(neon_model(1, 10), neon_model(2, 10));
        let mut a = vec![0u32; 5000];
        let mut b = vec![0u32; 5000];
        assert_ne!(mem_kernel(1, &mut a, 1), mem_kernel(2, &mut b, 1));
        assert_eq!(mem_kernel(9, &mut [], 3), 0);
    }

    #[test]
    fn the_fp_kernel_stays_in_range() {
        let mut s = 42u64;
        let mut x = 1.0 + (splitmix64(&mut s) % 1_000_000) as f64 / 1_000_000.0;
        let mut y = 1.5_f64;
        for _ in 0..100_000 {
            let t = x * x - y * 0.75 + 0.125;
            y = (x * 1.5 + 0.25).sqrt();
            let z = t / (1.0 + y) + 1.0;
            x = 1.0 + (z - z.floor());
            assert!((1.0..2.0).contains(&x) && (1.3..1.81).contains(&y) && z > 0.5, "{x} {y} {z}");
        }
    }
}
