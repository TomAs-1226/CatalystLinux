/*
 * bench_fma.c — single-core FMA throughput kernel (GFLOPS benchmark).
 *
 * Target: Rockchip RK3506G2, Cortex-A7 (ARMv7-A, NEON + VFPv4).
 * Each iteration issues 8 independent `vfmaq_f32` (4 lanes each) = 32 FMA
 * = 64 FLOP. Eight accumulators rather than four so the kernel is limited by
 * the A7's NEON issue rate, not by one FMA chain's latency.
 *
 * The return value (sum of the accumulators) keeps the compiler from
 * deleting the loop; it is deterministic and checked by the Rust tests.
 *
 * The NEON path is compiled only for 32-bit ARM with NEON and the VFPv4 fused
 * multiply-add (__ARM_FEATURE_FMA): build.rs passes -mfpu=neon-vfpv4 there.
 * Anywhere else (x86 development machines, or an ARM build without those
 * flags) the scalar fallback runs; bench_fma_is_neon() says which one was
 * built, and the Rust side labels the result accordingly instead of calling
 * a scalar number "NEON".
 */
#include <stdint.h>

#if defined(__arm__) && (defined(__ARM_NEON) || defined(__ARM_NEON__)) && defined(__ARM_FEATURE_FMA)
  #define BENCH_NEON 1
  #include <arm_neon.h>
#else
  #define BENCH_NEON 0
#endif

int bench_fma_is_neon(void) { return BENCH_NEON; }

float bench_fma_kernel(uint32_t iters) {
#if BENCH_NEON
    float32x4_t a = vdupq_n_f32(1.000001f);
    float32x4_t b = vdupq_n_f32(0.999999f);
    float32x4_t acc0 = vdupq_n_f32(0.0f), acc1 = vdupq_n_f32(1.0f);
    float32x4_t acc2 = vdupq_n_f32(2.0f), acc3 = vdupq_n_f32(3.0f);
    float32x4_t acc4 = vdupq_n_f32(4.0f), acc5 = vdupq_n_f32(5.0f);
    float32x4_t acc6 = vdupq_n_f32(6.0f), acc7 = vdupq_n_f32(7.0f);

    for (uint32_t i = 0; i < iters; i++) {
        acc0 = vfmaq_f32(acc0, a, b);
        acc1 = vfmaq_f32(acc1, a, b);
        acc2 = vfmaq_f32(acc2, a, b);
        acc3 = vfmaq_f32(acc3, a, b);
        acc4 = vfmaq_f32(acc4, a, b);
        acc5 = vfmaq_f32(acc5, a, b);
        acc6 = vfmaq_f32(acc6, a, b);
        acc7 = vfmaq_f32(acc7, a, b);
    }

    float32x4_t s = vaddq_f32(vaddq_f32(vaddq_f32(acc0, acc1), vaddq_f32(acc2, acc3)),
                              vaddq_f32(vaddq_f32(acc4, acc5), vaddq_f32(acc6, acc7)));
    float r[4];
    vst1q_f32(r, s);
    /* One lane's worth: every lane holds the same value. */
    return r[0];
#else
    /* Scalar fallback: the same arithmetic on one lane. 2 FLOP per
     * accumulator per iteration, 16 per iteration — the Rust side uses
     * that count for this path. */
    float a = 1.000001f, b = 0.999999f;
    float acc0 = 0.0f, acc1 = 1.0f, acc2 = 2.0f, acc3 = 3.0f;
    float acc4 = 4.0f, acc5 = 5.0f, acc6 = 6.0f, acc7 = 7.0f;

    for (uint32_t i = 0; i < iters; i++) {
        acc0 = acc0 + a * b;
        acc1 = acc1 + a * b;
        acc2 = acc2 + a * b;
        acc3 = acc3 + a * b;
        acc4 = acc4 + a * b;
        acc5 = acc5 + a * b;
        acc6 = acc6 + a * b;
        acc7 = acc7 + a * b;
    }

    return ((acc0 + acc1) + (acc2 + acc3)) + ((acc4 + acc5) + (acc6 + acc7));
#endif
}
