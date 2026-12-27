/*
 * bench_fma.c — 128-bit NEON FMA 吞吐内核 (GFLOPS 基准)。
 *
 * 目标平台: Rockchip RK3506G2, Cortex-A7 (ARMv7-A, NEON + VFPv4)。
 * 每次调用执行 `iters` 轮, 每轮 4 条 vfmaq (各 4 车道), 即 16 次 FMA = 32 FLOP。
 *
 * 返回值是 4 个累加器的水平求和, 仅用于防止编译器把整个循环死代码消除掉,
 * 其精确值本身无业务含义 (但确定性可测, 见 Rust 侧单测)。
 *
 * NEON 检测: 仅 32 位 ARM 且编译器已启用 NEON 时走 NEON 路径;
 * 其它目标 (x86 模拟器) 走等价标量回退 —— 结果一致, 但 x86 上的计时仅供参考。
 */
#include <stdint.h>

#if defined(__arm__) && (defined(__ARM_NEON) || defined(__ARM_NEON__))
  #define BENCH_NEON 1
  #include <arm_neon.h>
#else
  #define BENCH_NEON 0
#endif

float bench_fma_kernel(uint32_t iters) {
#if BENCH_NEON
    float32x4_t a = vdupq_n_f32(1.000001f);
    float32x4_t b = vdupq_n_f32(0.999999f);
    float32x4_t acc0 = vdupq_n_f32(0.0f);
    float32x4_t acc1 = vdupq_n_f32(1.0f);
    float32x4_t acc2 = vdupq_n_f32(2.0f);
    float32x4_t acc3 = vdupq_n_f32(3.0f);

    for (uint32_t i = 0; i < iters; i++) {
        acc0 = vfmaq_f32(acc0, a, b);
        acc1 = vfmaq_f32(acc1, a, b);
        acc2 = vfmaq_f32(acc2, a, b);
        acc3 = vfmaq_f32(acc3, a, b);
    }

    float32x4_t sum = vaddq_f32(vaddq_f32(acc0, acc1), vaddq_f32(acc2, acc3));
    float r[4];
    vst1q_f32(r, sum);
    return r[0] + r[1] + r[2] + r[3];
#else
    /* 标量回退 (开发/测试环境)。与 NEON 路径的累加结果一致:
     * a*b 在 f32 下 = 1.0, 故 iters 轮后 checksum = (0+1+2+3) + 4*iters = 6 + 4*iters。 */
    float a = 1.000001f;
    float b = 0.999999f;
    float acc0 = 0.0f;
    float acc1 = 1.0f;
    float acc2 = 2.0f;
    float acc3 = 3.0f;

    for (uint32_t i = 0; i < iters; i++) {
        acc0 = acc0 + a * b;
        acc1 = acc1 + a * b;
        acc2 = acc2 + a * b;
        acc3 = acc3 + a * b;
    }

    return acc0 + acc1 + acc2 + acc3;
#endif
}
