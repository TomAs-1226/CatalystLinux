/*
 * neon_quat.c — 四元数运算 + Mahony / Madgwick 互补滤波 (NEON 加速)。
 *
 * 四元数布局 q = {w, x, y, z}。
 * NEON 主要加速点:
 *   - 归一化 (vrsqrte 快速倒数平方根)
 *   - 旋转矩阵的二次项并行计算
 *   - Mahony 误差叉积 (ndsp_vec_cross3)
 *   - Madgwick 梯度下降的雅可比 J^T·f 并行点积
 */
#include "neon_dsp_private.h"
#include <math.h>

/* ============================ 基本四元数 ============================ */

void ndsp_quat_conj(const float *q, float *out) {
    out[0] = q[0];
    out[1] = -q[1];
    out[2] = -q[2];
    out[3] = -q[3];
}

void ndsp_quat_normalize(float *q) {
#if NDSP_NEON
    float32x4_t v = vld1q_f32(q);
    float32x4_t v2 = vmulq_f32(v, v);
    float sumsq = ndsp_hsum_f32x4(v2);
    if (sumsq > 0.0f) {
        v = vmulq_n_f32(v, ndsp_rsqrt(sumsq));
        vst1q_f32(q, v);
    }
#else
    float n = sqrtf(q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]);
    if (n > 0.0f) {
        float inv = 1.0f / n;
        q[0] *= inv;
        q[1] *= inv;
        q[2] *= inv;
        q[3] *= inv;
    }
#endif
}

void ndsp_quat_mul(const float *q, const float *r, float *out) {
    /* Hamilton 积: out = q ⊗ r
       w = qw*rw - (qx*rx + qy*ry + qz*rz)
       v = qw*rv + rw*qv + (qv × rv)                          */
    float qw = q[0], rw = r[0];
    float qv[3] = {q[1], q[2], q[3]};
    float rv[3] = {r[1], r[2], r[3]};
    float dot = q[1] * r[1] + q[2] * r[2] + q[3] * r[3];
    float cross[3];
    ndsp_vec_cross3(qv, rv, cross);

    out[0] = qw * rw - dot;
    out[1] = qw * rv[0] + rw * qv[0] + cross[0];
    out[2] = qw * rv[1] + rw * qv[1] + cross[1];
    out[3] = qw * rv[2] + rw * qv[2] + cross[2];
}

void ndsp_quat_to_rotmat(const float *q, float *R) {
    float w = q[0], x = q[1], y = q[2], z = q[3];

#if NDSP_NEON
    /* 用 vextq 旋转 + vmul 一次算出全部交叉项 {wx, xy, yz, wy, xz, wz} */
    float32x4_t v = vld1q_f32(q);        /* {w,x,y,z} */
    float32x4_t v1 = vextq_f32(v, v, 1); /* {x,y,z,w} */
    float32x4_t v2 = vextq_f32(v, v, 2); /* {y,z,w,x} */
    float32x4_t v3 = vextq_f32(v, v, 3); /* {z,w,x,y} */
    float32x4_t p0 = vmulq_f32(v, v1);   /* {wx, xy, yz, zw} */
    float32x4_t p1 = vmulq_f32(v, v2);   /* {wy, xz, wy, xz} */
    float32x4_t p2 = vmulq_f32(v, v3);   /* {wz, wx, xy, yz} */
    float wx = vgetq_lane_f32(p0, 0);
    float xy = vgetq_lane_f32(p0, 1);
    float yz = vgetq_lane_f32(p0, 2);
    float wy = vgetq_lane_f32(p1, 0);
    float xz = vgetq_lane_f32(p1, 1);
    float wz = vgetq_lane_f32(p2, 0);
#else
    float wx = w * x, xy = x * y, yz = y * z;
    float wy = w * y, xz = x * z, wz = w * z;
#endif

    float x2 = x * x, y2 = y * y, z2 = z * z;
    R[0] = 1.0f - 2.0f * (y2 + z2); R[1] = 2.0f * (xy - wz);   R[2] = 2.0f * (xz + wy);
    R[3] = 2.0f * (xy + wz);        R[4] = 1.0f - 2.0f * (x2 + z2); R[5] = 2.0f * (yz - wx);
    R[6] = 2.0f * (xz - wy);        R[7] = 2.0f * (yz + wx);   R[8] = 1.0f - 2.0f * (x2 + y2);
}

void ndsp_quat_to_euler(const float *q, float *roll, float *pitch, float *yaw) {
    float w = q[0], x = q[1], y = q[2], z = q[3];
    *roll = atan2f(2.0f * (w * x + y * z), 1.0f - 2.0f * (x * x + y * y));
    *pitch = asinf(2.0f * (w * y - z * x));
    *yaw = atan2f(2.0f * (w * z + x * y), 1.0f - 2.0f * (y * y + z * z));
}

void ndsp_quat_from_euler(float roll, float pitch, float yaw, float *q) {
    float cr = cosf(roll * 0.5f), sr = sinf(roll * 0.5f);
    float cp = cosf(pitch * 0.5f), sp = sinf(pitch * 0.5f);
    float cy = cosf(yaw * 0.5f), sy = sinf(yaw * 0.5f);
    q[0] = cr * cp * cy + sr * sp * sy;
    q[1] = sr * cp * cy - cr * sp * sy;
    q[2] = cr * sp * cy + sr * cp * sy;
    q[3] = cr * cp * sy - sr * sp * cy;
}

void ndsp_quat_from_axis_angle(const float *axis, float angle, float *q) {
    float n = sqrtf(axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2]);
    if (n < 1e-6f) {
        q[0] = 1.0f;
        q[1] = q[2] = q[3] = 0.0f;
        return;
    }
    float s = sinf(angle * 0.5f);
    q[0] = cosf(angle * 0.5f);
    q[1] = axis[0] / n * s;
    q[2] = axis[1] / n * s;
    q[3] = axis[2] / n * s;
}

void ndsp_quat_rotate_vec(const float *q, const float *v, float *out) {
    /* Rodrigues: v' = v + 2w*(qv×v) + 2*(qv×(qv×v)) */
    float w = q[0];
    float qv[3] = {q[1], q[2], q[3]};
    float t[3], u[3];
    ndsp_vec_cross3(qv, v, t);     /* qv × v */
    ndsp_vec_cross3(qv, t, u);     /* qv × (qv × v) */
    out[0] = v[0] + 2.0f * w * t[0] + 2.0f * u[0];
    out[1] = v[1] + 2.0f * w * t[1] + 2.0f * u[1];
    out[2] = v[2] + 2.0f * w * t[2] + 2.0f * u[2];
}

/* ============================ Mahony (6 轴 IMU) ============================ */

void ndsp_mahony_update(float *q, const float *gyro, const float *accel,
                        float dt, float kp, float ki, float *integral) {
    float gx = gyro[0], gy = gyro[1], gz = gyro[2];
    float ax = accel[0], ay = accel[1], az = accel[2];
    float w = q[0], x = q[1], y = q[2], z = q[3];

    /* 归一化加速度 */
    float anorm = sqrtf(ax * ax + ay * ay + az * az);
    if (anorm > 1e-6f) {
        ax /= anorm;
        ay /= anorm;
        az /= anorm;

        /* 重力参考方向在机体系的估计 (半值) */
        float halfvx = x * z - w * y;
        float halfvy = w * x + y * z;
        float halfvz = w * w - 0.5f + z * z;

        /* 误差 = accel × halfv (NEON 叉积) */
        float acc[3] = {ax, ay, az};
        float halfv[3] = {halfvx, halfvy, halfvz};
        float halfe[3];
        ndsp_vec_cross3(acc, halfv, halfe);

        /* 积分反馈 */
        if (ki > 0.0f) {
            integral[0] += 2.0f * ki * halfe[0] * dt;
            integral[1] += 2.0f * ki * halfe[1] * dt;
            integral[2] += 2.0f * ki * halfe[2] * dt;
            gx += integral[0];
            gy += integral[1];
            gz += integral[2];
        }

        /* 比例反馈 */
        gx += 2.0f * kp * halfe[0];
        gy += 2.0f * kp * halfe[1];
        gz += 2.0f * kp * halfe[2];
    }

    /* 一阶四元数积分: q += 0.5*dt*(q ⊗ ω), ω = (0, gx, gy, gz) */
    float halfT = 0.5f * dt;
    w += halfT * (-x * gx - y * gy - z * gz);
    x += halfT * (w * gx + y * gz - z * gy);
    y += halfT * (w * gy - x * gz + z * gx);
    z += halfT * (w * gz + x * gy - y * gx);

    q[0] = w;
    q[1] = x;
    q[2] = y;
    q[3] = z;
    ndsp_quat_normalize(q);
}

/* ============================ Madgwick (6 轴 IMU) ============================ */

void ndsp_madgwick_update(float *q, const float *gyro, const float *accel,
                          float dt, float beta) {
    float gx = gyro[0], gy = gyro[1], gz = gyro[2];
    float ax = accel[0], ay = accel[1], az = accel[2];
    float w = q[0], x = q[1], y = q[2], z = q[3];

    /* 陀螺仪积分项: qdot = 0.5 * (q ⊗ ω) */
    float qdot_w = 0.5f * (-x * gx - y * gy - z * gz);
    float qdot_x = 0.5f * (w * gx + y * gz - z * gy);
    float qdot_y = 0.5f * (w * gy - x * gz + z * gx);
    float qdot_z = 0.5f * (w * gz + x * gy - y * gx);

    /* 归一化加速度 */
    float anorm = sqrtf(ax * ax + ay * ay + az * az);
    if (anorm > 1e-6f) {
        ax /= anorm;
        ay /= anorm;
        az /= anorm;

        /* 目标函数 f (重力方向误差) */
        float f0 = 2.0f * (x * z - w * y) - ax;
        float f1 = 2.0f * (w * x + y * z) - ay;
        float f2 = (1.0f - 2.0f * (x * x + y * y)) - az;

#if NDSP_NEON
        /* 梯度 grad = J^T·f, 其中雅可比 J 的列向量为:
           col_f0 = [-2y,  2z, -2w,  2x]
           col_f1 = [ 2x,  2w,  2z,  2y]
           col_f2 = [  0, -4x, -4y,   0]
           一次 vmul + 两次 vmla 并行完成 4 个分量。 */
        float a0[4] = {-2.0f * y, 2.0f * z, -2.0f * w, 2.0f * x};
        float a1[4] = {2.0f * x, 2.0f * w, 2.0f * z, 2.0f * y};
        float a2[4] = {0.0f, -4.0f * x, -4.0f * y, 0.0f};
        float32x4_t c0 = vld1q_f32(a0);
        float32x4_t c1 = vld1q_f32(a1);
        float32x4_t c2 = vld1q_f32(a2);
        float32x4_t grad = vmulq_n_f32(c0, f0);
        grad = vmlaq_n_f32(grad, c1, f1);
        grad = vmlaq_n_f32(grad, c2, f2);

        /* 归一化梯度, 再乘 beta 反馈回 qdot */
        float32x4_t g2 = vmulq_f32(grad, grad);
        float gn = ndsp_hsum_f32x4(g2);
        if (gn > 1e-6f) {
            float32x4_t gnorm = vmulq_n_f32(grad, ndsp_rsqrt(gn));
            float gw = vgetq_lane_f32(gnorm, 0);
            float gx_ = vgetq_lane_f32(gnorm, 1);
            float gy_ = vgetq_lane_f32(gnorm, 2);
            float gz_ = vgetq_lane_f32(gnorm, 3);
            qdot_w -= beta * gw;
            qdot_x -= beta * gx_;
            qdot_y -= beta * gy_;
            qdot_z -= beta * gz_;
        }
#else
        float gw = (-2.0f * y) * f0 + (2.0f * x) * f1;
        float gx_ = (2.0f * z) * f0 + (2.0f * w) * f1 + (-4.0f * x) * f2;
        float gy_ = (-2.0f * w) * f0 + (2.0f * z) * f1 + (-4.0f * y) * f2;
        float gz_ = (2.0f * x) * f0 + (2.0f * y) * f1;
        float gn = sqrtf(gw * gw + gx_ * gx_ + gy_ * gy_ + gz_ * gz_);
        if (gn > 1e-6f) {
            float inv = 1.0f / gn;
            qdot_w -= beta * gw * inv;
            qdot_x -= beta * gx_ * inv;
            qdot_y -= beta * gy_ * inv;
            qdot_z -= beta * gz_ * inv;
        }
#endif
    }

    /* 积分并归一化 */
    w += qdot_w * dt;
    x += qdot_x * dt;
    y += qdot_y * dt;
    z += qdot_z * dt;
    q[0] = w;
    q[1] = x;
    q[2] = y;
    q[3] = z;
    ndsp_quat_normalize(q);
}
