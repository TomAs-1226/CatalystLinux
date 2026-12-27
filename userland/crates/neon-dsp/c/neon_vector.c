/*
 * neon_vector.c — float32 向量运算 (NEON 加速)。
 *
 * 每个函数先用 NEON 一次处理 4 个元素 (float32x4), 剩余 <4 的尾巴用标量。
 */
#include "neon_dsp_private.h"
#include <math.h>

void ndsp_vec_add(const float *a, const float *b, float *out, size_t n) {
    size_t i = 0;
#if NDSP_NEON
    for (; i + 4 <= n; i += 4) {
        float32x4_t va = vld1q_f32(&a[i]);
        float32x4_t vb = vld1q_f32(&b[i]);
        vst1q_f32(&out[i], vaddq_f32(va, vb));
    }
#endif
    for (; i < n; i++)
        out[i] = a[i] + b[i];
}

void ndsp_vec_sub(const float *a, const float *b, float *out, size_t n) {
    size_t i = 0;
#if NDSP_NEON
    for (; i + 4 <= n; i += 4) {
        float32x4_t va = vld1q_f32(&a[i]);
        float32x4_t vb = vld1q_f32(&b[i]);
        vst1q_f32(&out[i], vsubq_f32(va, vb));
    }
#endif
    for (; i < n; i++)
        out[i] = a[i] - b[i];
}

void ndsp_vec_mul(const float *a, const float *b, float *out, size_t n) {
    size_t i = 0;
#if NDSP_NEON
    for (; i + 4 <= n; i += 4) {
        float32x4_t va = vld1q_f32(&a[i]);
        float32x4_t vb = vld1q_f32(&b[i]);
        vst1q_f32(&out[i], vmulq_f32(va, vb));
    }
#endif
    for (; i < n; i++)
        out[i] = a[i] * b[i];
}

void ndsp_vec_scale(const float *a, float s, float *out, size_t n) {
    size_t i = 0;
#if NDSP_NEON
    float32x4_t vs = vdupq_n_f32(s);
    for (; i + 4 <= n; i += 4)
        vst1q_f32(&out[i], vmulq_f32(vld1q_f32(&a[i]), vs));
#endif
    for (; i < n; i++)
        out[i] = a[i] * s;
}

float ndsp_vec_dot(const float *a, const float *b, size_t n) {
    size_t i = 0;
    float sum = 0.0f;
#if NDSP_NEON
    float32x4_t acc = vdupq_n_f32(0.0f);
    for (; i + 4 <= n; i += 4)
        acc = vmlaq_f32(acc, vld1q_f32(&a[i]), vld1q_f32(&b[i]));
    sum = ndsp_hsum_f32x4(acc);
#endif
    for (; i < n; i++)
        sum += a[i] * b[i];
    return sum;
}

float ndsp_vec_mean(const float *a, size_t n) {
    if (n == 0)
        return 0.0f;
    size_t i = 0;
    float sum = 0.0f;
#if NDSP_NEON
    float32x4_t acc = vdupq_n_f32(0.0f);
    for (; i + 4 <= n; i += 4)
        acc = vaddq_f32(acc, vld1q_f32(&a[i]));
    sum = ndsp_hsum_f32x4(acc);
#endif
    for (; i < n; i++)
        sum += a[i];
    return sum / (float)n;
}

float ndsp_vec_norm(float *v, size_t n) {
    size_t i = 0;
    float sumsq = 0.0f;
#if NDSP_NEON
    float32x4_t acc = vdupq_n_f32(0.0f);
    for (; i + 4 <= n; i += 4) {
        float32x4_t x = vld1q_f32(&v[i]);
        acc = vmlaq_f32(acc, x, x);
    }
    sumsq = ndsp_hsum_f32x4(acc);
#endif
    for (; i < n; i++)
        sumsq += v[i] * v[i];

    float norm = sqrtf(sumsq);
    if (norm > 0.0f) {
        float inv = 1.0f / norm;
        size_t j = 0;
#if NDSP_NEON
        float32x4_t vi = vdupq_n_f32(inv);
        for (; j + 4 <= n; j += 4)
            vst1q_f32(&v[j], vmulq_f32(vld1q_f32(&v[j]), vi));
#endif
        for (; j < n; j++)
            v[j] *= inv;
    }
    return norm;
}

void ndsp_vec_cross3(const float *a, const float *b, float *out) {
#if NDSP_NEON
    /* 把 3 分量补零到 4 车道, 利用 vextq 旋转构造 yzx / zxy 换位,
       一次 vmul + vmls 并行算出 x、z 两个分量, 再用第二组算 y 分量。 */
    float aa[4] = {a[0], a[1], a[2], 0.0f};
    float bb[4] = {b[0], b[1], b[2], 0.0f};
    float32x4_t va = vld1q_f32(aa);
    float32x4_t vb = vld1q_f32(bb);

    float32x4_t va_yzx = vextq_f32(va, va, 1); /* [a1,a2,0,a0] */
    float32x4_t va_zxy = vextq_f32(va, va, 2); /* [a2,0,a0,a1] */
    float32x4_t vb_yzx = vextq_f32(vb, vb, 1); /* [b1,b2,0,b0] */
    float32x4_t vb_zxy = vextq_f32(vb, vb, 2); /* [b2,0,b0,b1] */

    float32x4_t r = vmulq_f32(va_yzx, vb_zxy);
    r = vmlsq_f32(r, va_zxy, vb_yzx); /* 车道0 = out.x, 车道3 = out.z */

    /* out.y = a2*b0 - a0*b2 = (va_zxy * vb - va * vb_zxy) 的车道0 */
    float32x4_t r1 = vmulq_f32(va_zxy, vb);
    r1 = vmlsq_f32(r1, va, vb_zxy);

    out[0] = vgetq_lane_f32(r, 0);
    out[1] = vgetq_lane_f32(r1, 0);
    out[2] = vgetq_lane_f32(r, 3);
#else
    out[0] = a[1] * b[2] - a[2] * b[1];
    out[1] = a[2] * b[0] - a[0] * b[2];
    out[2] = a[0] * b[1] - a[1] * b[0];
#endif
}
