/*
 * neon_dsp.h — NEON SIMD 加速的传感器信号处理库
 *
 * 目标平台: Rockchip RK3506G2, Cortex-A7 (ARMv7-A, NEON + VFPv4, hard-float)
 * 交叉编译: arm-linux-gnueabihf (Buildroot), -mfpu=neon-vfpv4 -mfloat-abi=hard
 *
 * 本库全部为 float32 运算, API 命名统一用 ndsp_ 前缀。
 * 每个函数都提供:
 *   - NEON 路径 (32 位 ARM + NEON 时启用, #include <arm_neon.h>)
 *   - 标量回退路径 (x86 模拟器 / 其它目标, 结果与 NEON 完全一致)
 *
 * 通过 Rust 的 cc crate (build.rs) 编译, 再由 FFI 暴露给 userland/crates/neon-dsp。
 */
#ifndef NEON_DSP_H
#define NEON_DSP_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ============================================================================
 * 1. 向量运算 (float32 数组)
 * ==========================================================================*/

/* 逐元素相加: out[i] = a[i] + b[i] */
void ndsp_vec_add(const float *a, const float *b, float *out, size_t n);

/* 逐元素相减: out[i] = a[i] - b[i] */
void ndsp_vec_sub(const float *a, const float *b, float *out, size_t n);

/* 逐元素相乘 (Hadamard): out[i] = a[i] * b[i] */
void ndsp_vec_mul(const float *a, const float *b, float *out, size_t n);

/* 标量乘: out[i] = a[i] * s */
void ndsp_vec_scale(const float *a, float s, float *out, size_t n);

/* 点积: sum(a[i] * b[i]) */
float ndsp_vec_dot(const float *a, const float *b, size_t n);

/* 就地归一化 v /= ||v||, 返回原始范数; 范数为 0 时保持不变并返回 0。 */
float ndsp_vec_norm(float *v, size_t n);

/* 三维叉积: out = a x b (NEON 4 车道并行计算三个分量) */
void ndsp_vec_cross3(const float *a, const float *b, float *out);

/* 均值: sum(a[i]) / n */
float ndsp_vec_mean(const float *a, size_t n);

/* ============================================================================
 * 2. 信号处理: FIR / IIR / 滑动平均 / 中值
 * ==========================================================================*/

/* FIR 滤波器: 直接型, 环形延迟线。系数长度上限 NDSP_FIR_MAX_TAPS。 */
#define NDSP_FIR_MAX_TAPS 64

typedef struct {
    float coeffs[NDSP_FIR_MAX_TAPS]; /* 脉冲响应 h[0..taps-1] */
    float state[NDSP_FIR_MAX_TAPS];  /* 最近 taps-1 个输入的环形缓冲 */
    uint32_t taps;                   /* 系数个数 (1..NDSP_FIR_MAX_TAPS) */
    uint32_t head;                   /* 环形缓冲写指针 */
} ndsp_fir_t;

/* 初始化 FIR: 拷贝系数并清零状态。taps 会被钳制到 [1, NDSP_FIR_MAX_TAPS]。 */
void ndsp_fir_init(ndsp_fir_t *f, const float *coeffs, size_t taps);
void ndsp_fir_reset(ndsp_fir_t *f);
/* 处理单个样本 (NEON 用 vld1q/vmlaq 做 4 抽头乘加流水线) */
float ndsp_fir_process(ndsp_fir_t *f, float x);
/* 处理一整块样本 */
void ndsp_fir_process_block(ndsp_fir_t *f, const float *in, float *out, size_t n);

/* 单个 biquad (直接 II 型转置结构, 数值稳定性好, 状态仅 d1/d2)。
 * 归一化形式 (a0 = 1):
 *   y[n] = b0*x[n] + b1*x[n-1] + b2*x[n-2] - a1*y[n-1] - a2*y[n-2]  */
typedef struct {
    float b0, b1, b2; /* 分子系数 */
    float a1, a2;     /* 分母系数 (a0 已归一化为 1) */
    float d1, d2;     /* 状态 (转置直接 II 型) */
} ndsp_biquad_t;

void ndsp_biquad_reset(ndsp_biquad_t *b);
float ndsp_biquad_process(ndsp_biquad_t *b, float x);

/* biquad 级联 (如 4 阶 = 2 个 biquad 串联)。IIR 本质是串行的, 无法在级间
 * 向量化; 并行化通过下面的 3 通道版本获得。 */
#define NDSP_BIQUAD_MAX_STAGES 8

typedef struct {
    ndsp_biquad_t stage[NDSP_BIQUAD_MAX_STAGES];
    uint32_t n; /* 已使用的级数 */
} ndsp_biquad_cascade_t;

void ndsp_biquad_cascade_reset(ndsp_biquad_cascade_t *c);
float ndsp_biquad_cascade_process(ndsp_biquad_cascade_t *c, float x);

/* 3 个独立 biquad 并行处理 (NEON 4 车道, 空出 1 道): 用于陀螺仪/加速度计
 * 的 x/y/z 三轴各自独立滤波, 一次调用处理三路。 */
void ndsp_biquad_process3(ndsp_biquad_t *b0, ndsp_biquad_t *b1, ndsp_biquad_t *b2,
                          float x0, float x1, float x2,
                          float *y0, float *y1, float *y2);

/* 滑动平均: O(1) 运行和实现, 本身已是最优, 无需 NEON。 */
#define NDSP_MOVAVG_MAX_WIN 128

typedef struct {
    float buf[NDSP_MOVAVG_MAX_WIN];
    uint32_t win;   /* 窗口长度 (1..NDSP_MOVAVG_MAX_WIN) */
    uint32_t head;  /* 环形写指针 */
    uint32_t count; /* 已填充样本数 (< win 时用于部分平均) */
    float sum;      /* 当前窗口和 */
} ndsp_movavg_t;

void ndsp_movavg_init(ndsp_movavg_t *m, uint32_t win);
void ndsp_movavg_reset(ndsp_movavg_t *m);
float ndsp_movavg_process(ndsp_movavg_t *m, float x);

/* 中值滤波: 3 点 (NEON vminq/vmaxq 并行) 与 5 点 (标量排序网络)。
 * 边界处复制边缘样本 (不改变序列长度)。 */
void ndsp_median3(const float *in, float *out, size_t n);
void ndsp_median5(const float *in, float *out, size_t n);

/* ============================================================================
 * 3. 姿态解算核心 (四元数 + Mahony / Madgwick 互补滤波)
 *
 * 约定:
 *   - 四元数布局 q = {w, x, y, z}, w 为标量部分, (x,y,z) 为向量部分。
 *   - 旋转矩阵 R (3x3, 行主序) 把向量从机体系旋转到世界系。
 *   - 欧拉角 roll/pitch/yaw 为 ZYX 内旋 (弧度), 对应 R = Rz(yaw)Ry(pitch)Rx(roll)。
 *   - 陀螺仪单位为 rad/s, 加速度计需为 g (库内会归一化), dt 为秒。
 * ==========================================================================*/

/* 四元数乘法 (Hamilton 积): out = q ⊗ r */
void ndsp_quat_mul(const float *q, const float *r, float *out);

/* 共轭: out = {w, -x, -y, -z} */
void ndsp_quat_conj(const float *q, float *out);

/* 就地归一化 (NEON vrsqrte 快速倒数平方根) */
void ndsp_quat_normalize(float *q);

/* 四元数 → 旋转矩阵 (R 为 9 元素行主序; NEON 并行计算全部二次项) */
void ndsp_quat_to_rotmat(const float *q, float *R);

/* 四元数 → 欧拉角 (rad) */
void ndsp_quat_to_euler(const float *q, float *roll, float *pitch, float *yaw);

/* 欧拉角 (rad, ZYX) → 四元数 */
void ndsp_quat_from_euler(float roll, float pitch, float yaw, float *q);

/* 轴角 → 四元数: axis 不必归一化, angle 单位 rad */
void ndsp_quat_from_axis_angle(const float *axis, float angle, float *q);

/* 用四元数旋转三维向量: out = q ⊗ v ⊗ q* (Rodrigues 形式) */
void ndsp_quat_rotate_vec(const float *q, const float *v, float *out);

/* Mahony 互补滤波 (6 轴 IMU, 陀螺仪 + 加速度计), 就地更新 q。
 *   gyro     [3] 角速度 rad/s
 *   accel    [3] 加速度 (g, 会被归一化)
 *   dt       采样周期 (s)
 *   kp, ki   比例/积分增益 (ki <= 0 时禁用积分项)
 *   integral [3] 积分误差状态 (调用方持有, 需初始化为 0)  */
void ndsp_mahony_update(float *q, const float *gyro, const float *accel,
                        float dt, float kp, float ki, float *integral);

/* Madgwick 梯度下降互补滤波 (6 轴 IMU), 就地更新 q。
 * 梯度通过雅可比 J^T·f 计算 (见 README), NEON 并行完成。
 *   beta 梯度步长 (典型值 0.03 ~ 0.1)  */
void ndsp_madgwick_update(float *q, const float *gyro, const float *accel,
                          float dt, float beta);

/* ============================================================================
 * 4. AES 软件实现 (板子无硬件 AES 指令; NEON 加速 AddRoundKey 等步骤)
 *
 * 仅提供 ECB 分组加密/解密 (16 字节块), CBC/CTR 可在此基础上叠加。
 * 通过 ndsp_aes_selftest() 校验 FIPS-197 已知答案。
 * ==========================================================================*/

#define NDSP_AES_MAX_RK_BYTES 240 /* AES-256: 15 轮密钥 x 16 字节 */

typedef struct {
    uint8_t enc_rk[NDSP_AES_MAX_RK_BYTES]; /* 加密轮密钥 */
    uint8_t dec_rk[NDSP_AES_MAX_RK_BYTES]; /* 等效解密轮密钥 */
    int rounds;                            /* 10 (AES-128) 或 14 (AES-256) */
} ndsp_aes_ctx_t;

void ndsp_aes128_init(ndsp_aes_ctx_t *ctx, const uint8_t key[16]);
void ndsp_aes256_init(ndsp_aes_ctx_t *ctx, const uint8_t key[32]);

void ndsp_aes_encrypt_block(const ndsp_aes_ctx_t *ctx, const uint8_t in[16], uint8_t out[16]);
void ndsp_aes_decrypt_block(const ndsp_aes_ctx_t *ctx, const uint8_t in[16], uint8_t out[16]);

/* 多块 ECB: in/out 各为 nblocks*16 字节, 允许 in == out (就地)。 */
void ndsp_aes_encrypt_ecb(const ndsp_aes_ctx_t *ctx, const uint8_t *in, uint8_t *out, size_t nblocks);
void ndsp_aes_decrypt_ecb(const ndsp_aes_ctx_t *ctx, const uint8_t *in, uint8_t *out, size_t nblocks);

/* 自检 (FIPS-197 AES-128 / AES-256 已知答案): 返回 0 表示通过。 */
int ndsp_aes_selftest(void);

#ifdef __cplusplus
}
#endif

#endif /* NEON_DSP_H */
