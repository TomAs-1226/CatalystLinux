/*
 * neon_filter.c — FIR / IIR (biquad) / 滑动平均 / 中值滤波。
 *
 * FIR:   直接型 + 环形延迟线, 内层点积用 vld1q + vmlaq 4 抽头乘加流水线。
 * IIR:   转置直接 II 型 (数值稳定), 级联串行; 三轴并行用 3 通道 NEON。
 * 滑动平均: O(1) 运行和, 本身最优。
 * 中值:  3 点用 vminq/vmaxq 4 路并行, 5 点用标量排序网络。
 */
#include "neon_dsp_private.h"
#include <string.h>

/* ============================ FIR ============================ */

void ndsp_fir_init(ndsp_fir_t *f, const float *coeffs, size_t taps) {
    if (taps == 0)
        taps = 1;
    if (taps > NDSP_FIR_MAX_TAPS)
        taps = NDSP_FIR_MAX_TAPS;
    f->taps = (uint32_t)taps;
    for (size_t i = 0; i < taps; i++)
        f->coeffs[i] = coeffs[i];
    ndsp_fir_reset(f);
}

void ndsp_fir_reset(ndsp_fir_t *f) {
    for (size_t i = 0; i < NDSP_FIR_MAX_TAPS; i++)
        f->state[i] = 0.0f;
    f->head = 0;
}

/* 点积 y = sum(h[k] * w[k]), NEON 每次 4 抽头。 */
static inline float ndsp_dot_fir(const float *h, const float *w, uint32_t taps) {
#if NDSP_NEON
    float32x4_t acc = vdupq_n_f32(0.0f);
    uint32_t k = 0;
    for (; k + 4 <= taps; k += 4)
        acc = vmlaq_f32(acc, vld1q_f32(&h[k]), vld1q_f32(&w[k]));
    float sum = ndsp_hsum_f32x4(acc);
    for (; k < taps; k++)
        sum += h[k] * w[k];
    return sum;
#else
    float sum = 0.0f;
    for (uint32_t k = 0; k < taps; k++)
        sum += h[k] * w[k];
    return sum;
#endif
}

float ndsp_fir_process(ndsp_fir_t *f, float x) {
    uint32_t taps = f->taps;
    if (taps == 0)
        return x;

    uint32_t head = f->head;
    f->state[head] = x;
    f->head = (head + 1) % taps;

    /* 按时间由近到远收集滑动窗口 w[k] = x[n-k] */
    float w[NDSP_FIR_MAX_TAPS];
    for (uint32_t k = 0; k < taps; k++) {
        uint32_t idx = (head >= k) ? (head - k) : (head + taps - k);
        w[k] = f->state[idx];
    }
    return ndsp_dot_fir(f->coeffs, w, taps);
}

void ndsp_fir_process_block(ndsp_fir_t *f, const float *in, float *out, size_t n) {
    for (size_t i = 0; i < n; i++)
        out[i] = ndsp_fir_process(f, in[i]);
}

/* ============================ IIR biquad ============================ */

void ndsp_biquad_reset(ndsp_biquad_t *b) {
    b->d1 = 0.0f;
    b->d2 = 0.0f;
}

float ndsp_biquad_process(ndsp_biquad_t *b, float x) {
    /* 转置直接 II 型:
       y  = b0*x + d1
       d1 = b1*x - a1*y + d2
       d2 = b2*x - a2*y           */
    float y = b->b0 * x + b->d1;
    b->d1 = b->b1 * x - b->a1 * y + b->d2;
    b->d2 = b->b2 * x - b->a2 * y;
    return y;
}

void ndsp_biquad_cascade_reset(ndsp_biquad_cascade_t *c) {
    for (uint32_t i = 0; i < c->n; i++)
        ndsp_biquad_reset(&c->stage[i]);
}

float ndsp_biquad_cascade_process(ndsp_biquad_cascade_t *c, float x) {
    for (uint32_t i = 0; i < c->n; i++)
        x = ndsp_biquad_process(&c->stage[i], x);
    return x;
}

#if NDSP_NEON
/* 把三个标量打包进一个 float32x4 的 0..2 车道 (车道3 置零)。 */
static inline float32x4_t ndsp_mk3(float a, float b, float c) {
    float32x4_t v = vdupq_n_f32(0.0f);
    v = vsetq_lane_f32(a, v, 0);
    v = vsetq_lane_f32(b, v, 1);
    v = vsetq_lane_f32(c, v, 2);
    return v;
}
#endif

void ndsp_biquad_process3(ndsp_biquad_t *b0, ndsp_biquad_t *b1, ndsp_biquad_t *b2,
                          float x0, float x1, float x2,
                          float *y0, float *y1, float *y2) {
#if NDSP_NEON
    float32x4_t vb0 = ndsp_mk3(b0->b0, b1->b0, b2->b0);
    float32x4_t vb1 = ndsp_mk3(b0->b1, b1->b1, b2->b1);
    float32x4_t vb2 = ndsp_mk3(b0->b2, b1->b2, b2->b2);
    float32x4_t va1 = ndsp_mk3(b0->a1, b1->a1, b2->a1);
    float32x4_t va2 = ndsp_mk3(b0->a2, b1->a2, b2->a2);
    float32x4_t vd1 = ndsp_mk3(b0->d1, b1->d1, b2->d1);
    float32x4_t vd2 = ndsp_mk3(b0->d2, b1->d2, b2->d2);
    float32x4_t vx = ndsp_mk3(x0, x1, x2);

    float32x4_t vy = vmlaq_f32(vd1, vb0, vx);   /* y = d1 + b0*x */
    float32x4_t nd1 = vmlaq_f32(vd2, vb1, vx);  /* d1' = d2 + b1*x */
    nd1 = vmlsq_f32(nd1, va1, vy);              /*       - a1*y   */
    float32x4_t nd2 = vmlaq_f32(vdupq_n_f32(0.0f), vb2, vx); /* d2' = b2*x */
    nd2 = vmlsq_f32(nd2, va2, vy);              /*       - a2*y   */

    /* 写回状态 */
    b0->d1 = vgetq_lane_f32(nd1, 0); b0->d2 = vgetq_lane_f32(nd2, 0);
    b1->d1 = vgetq_lane_f32(nd1, 1); b1->d2 = vgetq_lane_f32(nd2, 1);
    b2->d1 = vgetq_lane_f32(nd1, 2); b2->d2 = vgetq_lane_f32(nd2, 2);

    *y0 = vgetq_lane_f32(vy, 0);
    *y1 = vgetq_lane_f32(vy, 1);
    *y2 = vgetq_lane_f32(vy, 2);
#else
    *y0 = ndsp_biquad_process(b0, x0);
    *y1 = ndsp_biquad_process(b1, x1);
    *y2 = ndsp_biquad_process(b2, x2);
#endif
}

/* ============================ 滑动平均 ============================ */

void ndsp_movavg_init(ndsp_movavg_t *m, uint32_t win) {
    if (win == 0)
        win = 1;
    if (win > NDSP_MOVAVG_MAX_WIN)
        win = NDSP_MOVAVG_MAX_WIN;
    m->win = win;
    ndsp_movavg_reset(m);
}

void ndsp_movavg_reset(ndsp_movavg_t *m) {
    for (uint32_t i = 0; i < NDSP_MOVAVG_MAX_WIN; i++)
        m->buf[i] = 0.0f;
    m->head = 0;
    m->count = 0;
    m->sum = 0.0f;
}

float ndsp_movavg_process(ndsp_movavg_t *m, float x) {
    uint32_t w = m->win;
    float old = m->buf[m->head];
    m->buf[m->head] = x;
    m->head = (m->head + 1) % w;
    m->sum += x - old;
    if (m->count < w)
        m->count++;
    return m->sum / (float)m->count;
}

/* ============================ 中值滤波 ============================ */

static inline float ndsp_med3f(float a, float b, float c) {
    float mn = a < b ? a : b;
    float mx = a > b ? a : b;
    float t = mx < c ? mx : c; /* min(max(a,b), c) */
    return mn > t ? mn : t;    /* max(min(a,b), min(max(a,b), c)) */
}

#if NDSP_NEON
static inline float32x4_t ndsp_med3_vec(float32x4_t a, float32x4_t b, float32x4_t c) {
    float32x4_t mn = vminq_f32(a, b);
    float32x4_t mx = vmaxq_f32(a, b);
    float32x4_t t = vminq_f32(mx, c);
    return vmaxq_f32(mn, t);
}
#endif

void ndsp_median3(const float *in, float *out, size_t n) {
    if (n == 0)
        return;
    if (n == 1) {
        out[0] = in[0];
        return;
    }
    out[0] = in[0];
    out[n - 1] = in[n - 1];
    if (n == 2)
        return;

    size_t i = 1;
#if NDSP_NEON
    /* 每次并行计算 4 个中值, 中心分别为 i, i+1, i+2, i+3 */
    for (; i + 4 <= n - 1; i += 4) {
        float32x4_t a = vld1q_f32(&in[i - 1]);
        float32x4_t b = vld1q_f32(&in[i]);
        float32x4_t c = vld1q_f32(&in[i + 1]);
        vst1q_f32(&out[i], ndsp_med3_vec(a, b, c));
    }
#endif
    for (; i < n - 1; i++)
        out[i] = ndsp_med3f(in[i - 1], in[i], in[i + 1]);
}

/* 5 点中值: 对 a,b,c,d,e 做 5 元素插入排序取第 3 小, 清晰且正确。 */
static float ndsp_med5f(float a, float b, float c, float d, float e) {
    float x[5] = {a, b, c, d, e};
    for (int i = 1; i < 5; i++) {
        float key = x[i];
        int j = i - 1;
        while (j >= 0 && x[j] > key) {
            x[j + 1] = x[j];
            j--;
        }
        x[j + 1] = key;
    }
    return x[2];
}

void ndsp_median5(const float *in, float *out, size_t n) {
    if (n == 0)
        return;
    out[0] = in[0];
    if (n == 1)
        return;
    out[1] = in[1];
    if (n == 2)
        return;
    out[n - 1] = in[n - 1];
    if (n == 3)
        return;
    out[n - 2] = in[n - 2];
    if (n == 4)
        return;

    /* 内部样本: 中心 i 的中值取 [i-2, i+2] 窗口 */
    for (size_t i = 2; i + 2 < n; i++) {
        out[i] = ndsp_med5f(in[i - 2], in[i - 1], in[i], in[i + 1], in[i + 2]);
    }
}
