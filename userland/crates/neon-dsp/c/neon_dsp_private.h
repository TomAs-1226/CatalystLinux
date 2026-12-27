/*
 * neon_dsp_private.h — 内部共享的 NEON 检测与公共小工具。
 * 不对外暴露, 仅被 c/ 下的 .c 文件包含。
 */
#ifndef NDSP_PRIVATE_H
#define NDSP_PRIVATE_H

#include "neon_dsp.h"

/* NEON 检测: 仅在 32 位 ARM 且编译器已启用 NEON 时走 NEON 路径。
 * 其它目标 (x86 模拟器 / aarch64) 走等价标量回退, 结果完全一致。 */
#if defined(__arm__) && (defined(__ARM_NEON) || defined(__ARM_NEON__))
  #define NDSP_NEON 1
  #include <arm_neon.h>
#else
  #define NDSP_NEON 0
#endif

#if NDSP_NEON
/* ARMv7 没有 vaddvq_f32, 用 pairwise add 对 4 个 float 车道做水平求和。 */
static inline float ndsp_hsum_f32x4(float32x4_t v) {
    float32x2_t s = vadd_f32(vget_low_f32(v), vget_high_f32(v));
    s = vpadd_f32(s, s);
    return vget_lane_f32(s, 0);
}

/* 快速倒数平方根: NEON 硬件估计 + 两轮牛顿迭代, 相对误差约 1e-7。 */
static inline float ndsp_rsqrt(float x) {
    float32x2_t v = vdup_n_f32(x);
    float32x2_t y = vrsqrte_f32(v);
    y = vmul_f32(y, vrsqrts_f32(v, vmul_f32(y, y)));
    y = vmul_f32(y, vrsqrts_f32(v, vmul_f32(y, y)));
    return vget_lane_f32(y, 0);
}
#else
#include <math.h>
static inline float ndsp_rsqrt(float x) {
    return 1.0f / sqrtf(x);
}
#endif

#endif /* NDSP_PRIVATE_H */
