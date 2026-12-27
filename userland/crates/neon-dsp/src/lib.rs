//! NEON SIMD 加速的传感器信号处理库 (FFI 封装)。
//!
//! C 实现位于 `c/` (NEON intrinsics + 标量回退), 由 `build.rs` 用 `cc` crate
//! 编译, 再通过本模块的 FFI 暴露给 Rust。四元数、滤波器、AES 均提供了安全的
//! Rust 封装; 所有底层 C 函数在 `ffi` 模块中以 `unsafe extern` 形式声明。
//!
//! 目标平台为 Rockchip RK3506G2 (Cortex-A7, ARMv7-A + NEON + VFPv4);
//! 在 x86 上编译时自动走等价的标量路径, 单元测试因此可在开发机上运行。

use std::os::raw::c_int;

// ============================ 常量 (与 c/neon_dsp.h 保持一致) ============================

const NDSP_FIR_MAX_TAPS: usize = 64;
const NDSP_BIQUAD_MAX_STAGES: usize = 8;
const NDSP_MOVAVG_MAX_WIN: usize = 128;
const NDSP_AES_MAX_RK_BYTES: usize = 240;

// ============================ repr(C) 结构体 ============================

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Fir {
    coeffs: [f32; NDSP_FIR_MAX_TAPS],
    state: [f32; NDSP_FIR_MAX_TAPS],
    taps: u32,
    head: u32,
}

impl Default for Fir {
    fn default() -> Self {
        Fir {
            coeffs: [0.0; NDSP_FIR_MAX_TAPS],
            state: [0.0; NDSP_FIR_MAX_TAPS],
            taps: 0,
            head: 0,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    d1: f32,
    d2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Biquad { b0: 0.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, d1: 0.0, d2: 0.0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BiquadCascade {
    stage: [Biquad; NDSP_BIQUAD_MAX_STAGES],
    n: u32,
}

impl Default for BiquadCascade {
    fn default() -> Self {
        BiquadCascade { stage: [Biquad::default(); NDSP_BIQUAD_MAX_STAGES], n: 0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct MovingAverage {
    buf: [f32; NDSP_MOVAVG_MAX_WIN],
    win: u32,
    head: u32,
    count: u32,
    sum: f32,
}

impl Default for MovingAverage {
    fn default() -> Self {
        MovingAverage { buf: [0.0; NDSP_MOVAVG_MAX_WIN], win: 0, head: 0, count: 0, sum: 0.0 }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct AesCtx {
    enc_rk: [u8; NDSP_AES_MAX_RK_BYTES],
    dec_rk: [u8; NDSP_AES_MAX_RK_BYTES],
    rounds: c_int,
}

impl Default for AesCtx {
    fn default() -> Self {
        AesCtx { enc_rk: [0; NDSP_AES_MAX_RK_BYTES], dec_rk: [0; NDSP_AES_MAX_RK_BYTES], rounds: 0 }
    }
}

// ============================ FFI 声明 ============================

#[allow(non_snake_case)]
mod ffi {
    use std::os::raw::c_int;

    use super::*;

    extern "C" {
        // 向量
        pub fn ndsp_vec_add(a: *const f32, b: *const f32, out: *mut f32, n: usize);
        pub fn ndsp_vec_sub(a: *const f32, b: *const f32, out: *mut f32, n: usize);
        pub fn ndsp_vec_mul(a: *const f32, b: *const f32, out: *mut f32, n: usize);
        pub fn ndsp_vec_scale(a: *const f32, s: f32, out: *mut f32, n: usize);
        pub fn ndsp_vec_dot(a: *const f32, b: *const f32, n: usize) -> f32;
        pub fn ndsp_vec_norm(v: *mut f32, n: usize) -> f32;
        pub fn ndsp_vec_cross3(a: *const f32, b: *const f32, out: *mut f32);
        pub fn ndsp_vec_mean(a: *const f32, n: usize) -> f32;

        // FIR
        pub fn ndsp_fir_init(f: *mut Fir, coeffs: *const f32, taps: usize);
        pub fn ndsp_fir_reset(f: *mut Fir);
        pub fn ndsp_fir_process(f: *mut Fir, x: f32) -> f32;
        pub fn ndsp_fir_process_block(f: *mut Fir, input: *const f32, out: *mut f32, n: usize);

        // IIR
        pub fn ndsp_biquad_reset(b: *mut Biquad);
        pub fn ndsp_biquad_process(b: *mut Biquad, x: f32) -> f32;
        pub fn ndsp_biquad_cascade_reset(c: *mut BiquadCascade);
        pub fn ndsp_biquad_cascade_process(c: *mut BiquadCascade, x: f32) -> f32;
        pub fn ndsp_biquad_process3(
            b0: *mut Biquad, b1: *mut Biquad, b2: *mut Biquad,
            x0: f32, x1: f32, x2: f32,
            y0: *mut f32, y1: *mut f32, y2: *mut f32,
        );

        // 滑动平均 / 中值
        pub fn ndsp_movavg_init(m: *mut MovingAverage, win: u32);
        pub fn ndsp_movavg_reset(m: *mut MovingAverage);
        pub fn ndsp_movavg_process(m: *mut MovingAverage, x: f32) -> f32;
        pub fn ndsp_median3(input: *const f32, out: *mut f32, n: usize);
        pub fn ndsp_median5(input: *const f32, out: *mut f32, n: usize);

        // 四元数
        pub fn ndsp_quat_mul(q: *const f32, r: *const f32, out: *mut f32);
        pub fn ndsp_quat_conj(q: *const f32, out: *mut f32);
        pub fn ndsp_quat_normalize(q: *mut f32);
        pub fn ndsp_quat_to_rotmat(q: *const f32, r: *mut f32);
        pub fn ndsp_quat_to_euler(q: *const f32, roll: *mut f32, pitch: *mut f32, yaw: *mut f32);
        pub fn ndsp_quat_from_euler(roll: f32, pitch: f32, yaw: f32, q: *mut f32);
        pub fn ndsp_quat_from_axis_angle(axis: *const f32, angle: f32, q: *mut f32);
        pub fn ndsp_quat_rotate_vec(q: *const f32, v: *const f32, out: *mut f32);
        pub fn ndsp_mahony_update(
            q: *mut f32, gyro: *const f32, accel: *const f32,
            dt: f32, kp: f32, ki: f32, integral: *mut f32,
        );
        pub fn ndsp_madgwick_update(
            q: *mut f32, gyro: *const f32, accel: *const f32, dt: f32, beta: f32,
        );

        // AES
        pub fn ndsp_aes128_init(ctx: *mut AesCtx, key: *const u8);
        pub fn ndsp_aes256_init(ctx: *mut AesCtx, key: *const u8);
        pub fn ndsp_aes_encrypt_block(ctx: *const AesCtx, input: *const u8, out: *mut u8);
        pub fn ndsp_aes_decrypt_block(ctx: *const AesCtx, input: *const u8, out: *mut u8);
        pub fn ndsp_aes_encrypt_ecb(ctx: *const AesCtx, input: *const u8, out: *mut u8, nblocks: usize);
        pub fn ndsp_aes_decrypt_ecb(ctx: *const AesCtx, input: *const u8, out: *mut u8, nblocks: usize);
        pub fn ndsp_aes_selftest() -> c_int;
    }
}

// ============================ 安全封装: 向量 ============================

pub fn vec_add(a: &[f32], b: &[f32]) -> Vec<f32> {
    let n = a.len().min(b.len());
    let mut out = vec![0.0f32; n];
    unsafe { ffi::ndsp_vec_add(a.as_ptr(), b.as_ptr(), out.as_mut_ptr(), n) };
    out
}

pub fn vec_sub(a: &[f32], b: &[f32]) -> Vec<f32> {
    let n = a.len().min(b.len());
    let mut out = vec![0.0f32; n];
    unsafe { ffi::ndsp_vec_sub(a.as_ptr(), b.as_ptr(), out.as_mut_ptr(), n) };
    out
}

pub fn vec_mul(a: &[f32], b: &[f32]) -> Vec<f32> {
    let n = a.len().min(b.len());
    let mut out = vec![0.0f32; n];
    unsafe { ffi::ndsp_vec_mul(a.as_ptr(), b.as_ptr(), out.as_mut_ptr(), n) };
    out
}

pub fn vec_scale(a: &[f32], s: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; a.len()];
    unsafe { ffi::ndsp_vec_scale(a.as_ptr(), s, out.as_mut_ptr(), a.len()) };
    out
}

pub fn vec_dot(a: &[f32], b: &[f32]) -> f32 {
    let n = a.len().min(b.len());
    unsafe { ffi::ndsp_vec_dot(a.as_ptr(), b.as_ptr(), n) }
}

pub fn vec_normalize(v: &mut [f32]) -> f32 {
    unsafe { ffi::ndsp_vec_norm(v.as_mut_ptr(), v.len()) }
}

pub fn vec_cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let mut out = [0.0f32; 3];
    unsafe { ffi::ndsp_vec_cross3(a.as_ptr(), b.as_ptr(), out.as_mut_ptr()) };
    out
}

pub fn vec_mean(a: &[f32]) -> f32 {
    unsafe { ffi::ndsp_vec_mean(a.as_ptr(), a.len()) }
}

// ============================ 安全封装: 滤波器 ============================

pub struct FirFilter(Fir);

impl FirFilter {
    /// 最多 64 个抽头, 多出的被截掉。空系数表按单抽头 `[1.0]` (直通) 处理:
    /// C 侧会把 0 个抽头钳到 1 并读 `coeffs[0]`, 直接把空切片传过去是越界读。
    pub fn new(coeffs: &[f32]) -> Self {
        const PASSTHROUGH: [f32; 1] = [1.0];
        let coeffs = if coeffs.is_empty() { &PASSTHROUGH[..] } else { coeffs };
        let taps = coeffs.len().min(NDSP_FIR_MAX_TAPS);
        let mut f = Fir::default();
        unsafe { ffi::ndsp_fir_init(&mut f, coeffs.as_ptr(), taps) };
        FirFilter(f)
    }

    pub fn reset(&mut self) {
        unsafe { ffi::ndsp_fir_reset(&mut self.0) };
    }

    pub fn process(&mut self, x: f32) -> f32 {
        unsafe { ffi::ndsp_fir_process(&mut self.0, x) }
    }

    pub fn process_block(&mut self, input: &[f32]) -> Vec<f32> {
        let mut out = vec![0.0f32; input.len()];
        unsafe {
            ffi::ndsp_fir_process_block(&mut self.0, input.as_ptr(), out.as_mut_ptr(), input.len())
        };
        out
    }
}

/// 单个 biquad, 系数为归一化形式 (a0 = 1): y = b0 x + b1 x1 + b2 x2 - a1 y1 - a2 y2。
pub struct BiquadFilter(Biquad);

impl BiquadFilter {
    pub fn new(b0: f32, b1: f32, b2: f32, a1: f32, a2: f32) -> Self {
        let mut b = Biquad { b0, b1, b2, a1, a2, d1: 0.0, d2: 0.0 };
        unsafe { ffi::ndsp_biquad_reset(&mut b) };
        BiquadFilter(b)
    }

    pub fn reset(&mut self) {
        unsafe { ffi::ndsp_biquad_reset(&mut self.0) };
    }

    pub fn process(&mut self, x: f32) -> f32 {
        unsafe { ffi::ndsp_biquad_process(&mut self.0, x) }
    }
}

/// 级联 biquad (最多 8 级), 每级系数 `[b0, b1, b2, a1, a2]` (a0 = 1)。
pub struct BiquadCascadeFilter(BiquadCascade);

impl BiquadCascadeFilter {
    /// 超过 [`BiquadCascadeFilter::MAX_STAGES`] 级返回 `None`。
    pub fn new(stages: &[[f32; 5]]) -> Option<Self> {
        if stages.len() > NDSP_BIQUAD_MAX_STAGES {
            return None;
        }
        let mut c = BiquadCascade::default();
        for (slot, &[b0, b1, b2, a1, a2]) in c.stage.iter_mut().zip(stages) {
            *slot = Biquad { b0, b1, b2, a1, a2, d1: 0.0, d2: 0.0 };
        }
        c.n = stages.len() as u32;
        unsafe { ffi::ndsp_biquad_cascade_reset(&mut c) };
        Some(BiquadCascadeFilter(c))
    }

    pub const MAX_STAGES: usize = NDSP_BIQUAD_MAX_STAGES;

    pub fn reset(&mut self) {
        unsafe { ffi::ndsp_biquad_cascade_reset(&mut self.0) };
    }

    pub fn process(&mut self, x: f32) -> f32 {
        unsafe { ffi::ndsp_biquad_cascade_process(&mut self.0, x) }
    }
}

/// 三轴 (例如陀螺 x/y/z) 各一个 biquad, 一次调用用 NEON 3 通道并行算完。
pub struct Biquad3Filter([Biquad; 3]);

impl Biquad3Filter {
    /// 三轴可用不同系数, 每轴 `[b0, b1, b2, a1, a2]`。
    pub fn new(coeffs: [[f32; 5]; 3]) -> Self {
        Biquad3Filter(coeffs.map(|[b0, b1, b2, a1, a2]| Biquad { b0, b1, b2, a1, a2, d1: 0.0, d2: 0.0 }))
    }

    pub fn reset(&mut self) {
        for b in &mut self.0 {
            unsafe { ffi::ndsp_biquad_reset(b) };
        }
    }

    pub fn process(&mut self, x: [f32; 3]) -> [f32; 3] {
        let mut y = [0.0f32; 3];
        let [b0, b1, b2] = &mut self.0;
        let [y0, y1, y2] = &mut y;
        unsafe { ffi::ndsp_biquad_process3(b0, b1, b2, x[0], x[1], x[2], y0, y1, y2) };
        y
    }
}

pub struct MovingAverageFilter(MovingAverage);

impl MovingAverageFilter {
    pub fn new(window: u32) -> Self {
        let mut m = MovingAverage::default();
        unsafe { ffi::ndsp_movavg_init(&mut m, window) };
        MovingAverageFilter(m)
    }

    pub fn reset(&mut self) {
        unsafe { ffi::ndsp_movavg_reset(&mut self.0) };
    }

    pub fn process(&mut self, x: f32) -> f32 {
        unsafe { ffi::ndsp_movavg_process(&mut self.0, x) }
    }
}

pub fn median3(input: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0f32; input.len()];
    unsafe { ffi::ndsp_median3(input.as_ptr(), out.as_mut_ptr(), input.len()) };
    out
}

pub fn median5(input: &[f32]) -> Vec<f32> {
    let mut out = vec![0.0f32; input.len()];
    unsafe { ffi::ndsp_median5(input.as_ptr(), out.as_mut_ptr(), input.len()) };
    out
}

// ============================ 安全封装: 四元数 / 姿态 ============================

/// 四元数, 布局 {w, x, y, z}。
#[derive(Clone, Copy, Debug)]
pub struct Quaternion(pub [f32; 4]);

impl Quaternion {
    pub fn new(w: f32, x: f32, y: f32, z: f32) -> Self {
        Quaternion([w, x, y, z])
    }

    pub fn identity() -> Self {
        Quaternion([1.0, 0.0, 0.0, 0.0])
    }

    pub fn mul(&self, r: &Quaternion) -> Quaternion {
        let mut out = [0.0f32; 4];
        unsafe { ffi::ndsp_quat_mul(self.0.as_ptr(), r.0.as_ptr(), out.as_mut_ptr()) };
        Quaternion(out)
    }

    pub fn conjugate(&self) -> Quaternion {
        let mut out = [0.0f32; 4];
        unsafe { ffi::ndsp_quat_conj(self.0.as_ptr(), out.as_mut_ptr()) };
        Quaternion(out)
    }

    pub fn normalize(&mut self) {
        unsafe { ffi::ndsp_quat_normalize(self.0.as_mut_ptr()) };
    }

    pub fn to_rotmat(&self) -> [f32; 9] {
        let mut r = [0.0f32; 9];
        unsafe { ffi::ndsp_quat_to_rotmat(self.0.as_ptr(), r.as_mut_ptr()) };
        r
    }

    pub fn to_euler(&self) -> (f32, f32, f32) {
        let (mut roll, mut pitch, mut yaw) = (0.0f32, 0.0f32, 0.0f32);
        unsafe {
            ffi::ndsp_quat_to_euler(
                self.0.as_ptr(), &mut roll, &mut pitch, &mut yaw,
            )
        };
        (roll, pitch, yaw)
    }

    pub fn from_euler(roll: f32, pitch: f32, yaw: f32) -> Self {
        let mut q = [0.0f32; 4];
        unsafe { ffi::ndsp_quat_from_euler(roll, pitch, yaw, q.as_mut_ptr()) };
        Quaternion(q)
    }

    pub fn from_axis_angle(axis: [f32; 3], angle: f32) -> Self {
        let mut q = [0.0f32; 4];
        unsafe { ffi::ndsp_quat_from_axis_angle(axis.as_ptr(), angle, q.as_mut_ptr()) };
        Quaternion(q)
    }

    pub fn rotate_vec(&self, v: [f32; 3]) -> [f32; 3] {
        let mut out = [0.0f32; 3];
        unsafe { ffi::ndsp_quat_rotate_vec(self.0.as_ptr(), v.as_ptr(), out.as_mut_ptr()) };
        out
    }
}

pub fn mahony_update(
    q: &mut [f32; 4], gyro: [f32; 3], accel: [f32; 3],
    dt: f32, kp: f32, ki: f32, integral: &mut [f32; 3],
) {
    unsafe {
        ffi::ndsp_mahony_update(
            q.as_mut_ptr(), gyro.as_ptr(), accel.as_ptr(), dt, kp, ki, integral.as_mut_ptr(),
        )
    };
}

pub fn madgwick_update(q: &mut [f32; 4], gyro: [f32; 3], accel: [f32; 3], dt: f32, beta: f32) {
    unsafe {
        ffi::ndsp_madgwick_update(q.as_mut_ptr(), gyro.as_ptr(), accel.as_ptr(), dt, beta)
    };
}

// ============================ 安全封装: AES ============================

pub enum Aes {
    Aes128(AesCtx),
    Aes256(AesCtx),
}

impl Aes {
    pub fn aes128(key: [u8; 16]) -> Self {
        let mut ctx = AesCtx::default();
        unsafe { ffi::ndsp_aes128_init(&mut ctx, key.as_ptr()) };
        Aes::Aes128(ctx)
    }

    pub fn aes256(key: [u8; 32]) -> Self {
        let mut ctx = AesCtx::default();
        unsafe { ffi::ndsp_aes256_init(&mut ctx, key.as_ptr()) };
        Aes::Aes256(ctx)
    }

    fn ctx(&self) -> &AesCtx {
        match self {
            Aes::Aes128(c) | Aes::Aes256(c) => c,
        }
    }

    pub fn encrypt_block(&self, block: [u8; 16]) -> [u8; 16] {
        let mut out = [0u8; 16];
        unsafe { ffi::ndsp_aes_encrypt_block(self.ctx(), block.as_ptr(), out.as_mut_ptr()) };
        out
    }

    pub fn decrypt_block(&self, block: [u8; 16]) -> [u8; 16] {
        let mut out = [0u8; 16];
        unsafe { ffi::ndsp_aes_decrypt_block(self.ctx(), block.as_ptr(), out.as_mut_ptr()) };
        out
    }

    /// 多块 ECB 加密。长度不是 16 的倍数时返回 `None`。
    ///
    /// ECB 对相同明文块给出相同密文块, 会泄露数据的结构; 只用来在它之上搭
    /// CBC/CTR 等模式, 不要直接用它保护数据。表驱动实现也不是常数时间。
    pub fn encrypt_ecb(&self, data: &[u8]) -> Option<Vec<u8>> {
        if !data.len().is_multiple_of(16) {
            return None;
        }
        let mut out = vec![0u8; data.len()];
        unsafe { ffi::ndsp_aes_encrypt_ecb(self.ctx(), data.as_ptr(), out.as_mut_ptr(), data.len() / 16) };
        Some(out)
    }

    /// 多块 ECB 解密。长度不是 16 的倍数时返回 `None`。
    pub fn decrypt_ecb(&self, data: &[u8]) -> Option<Vec<u8>> {
        if !data.len().is_multiple_of(16) {
            return None;
        }
        let mut out = vec![0u8; data.len()];
        unsafe { ffi::ndsp_aes_decrypt_ecb(self.ctx(), data.as_ptr(), out.as_mut_ptr(), data.len() / 16) };
        Some(out)
    }
}

/// C 侧 FIPS-197 自检, 通过返回 true。
pub fn aes_selftest() -> bool {
    unsafe { ffi::ndsp_aes_selftest() == 0 }
}

// ============================ 单元测试 ============================

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    #[test]
    fn vector_ops() {
        let a = [1.0f32, 2.0, 3.0, 4.0, 5.0];
        let b = [5.0f32, 4.0, 3.0, 2.0, 1.0];
        assert_eq!(vec_add(&a, &b), vec![6.0; 5]);
        assert_eq!(vec_sub(&a, &b), vec![-4.0, -2.0, 0.0, 2.0, 4.0]);
        assert_eq!(vec_mul(&a, &b), vec![5.0, 8.0, 9.0, 8.0, 5.0]);
        assert_eq!(vec_scale(&a, 2.0), vec![2.0, 4.0, 6.0, 8.0, 10.0]);
        assert!(approx(vec_dot(&a, &b), 35.0, 1e-4));
        assert!(approx(vec_mean(&a), 3.0, 1e-4));
    }

    #[test]
    fn vector_norm_and_cross() {
        let mut v = [0.0f32, 3.0, 4.0, 0.0];
        let norm = vec_normalize(&mut v);
        assert!(approx(norm, 5.0, 1e-4));
        assert!(approx(v[1], 0.6, 1e-4));
        assert!(approx(v[2], 0.8, 1e-4));

        let c = vec_cross3([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        assert!(approx(c[0], 0.0, 1e-6));
        assert!(approx(c[1], 0.0, 1e-6));
        assert!(approx(c[2], 1.0, 1e-6));
    }

    #[test]
    fn fir_impulse_response() {
        let h = [0.5f32, 0.25, 0.125, 0.0625];
        let mut f = FirFilter::new(&h);
        // 单位冲激输入, 输出应等于脉冲响应
        let out = f.process_block(&[1.0, 0.0, 0.0, 0.0]);
        for (i, &o) in out.iter().enumerate() {
            assert!(approx(o, h[i], 1e-6), "tap {i}: {o} != {}", h[i]);
        }
    }

    #[test]
    fn biquad_dc_gain() {
        // 稳定低通, 直流增益 = (b0+b1+b2)/(1+a1+a2) = 0.2 / 0.1 = 2.0
        let mut f = BiquadFilter::new(0.05, 0.1, 0.05, -1.4, 0.5);
        let mut last = 0.0f32;
        for _ in 0..300 {
            last = f.process(1.0);
        }
        assert!(approx(last, 2.0, 0.01), "dc gain = {last}");
    }

    #[test]
    fn fir_with_no_coefficients_passes_through() {
        // Used to hand C an empty slice that it then read coeffs[0] from.
        let mut f = FirFilter::new(&[]);
        assert_eq!(f.process_block(&[1.0, -2.0, 3.5]), vec![1.0, -2.0, 3.5]);
    }

    #[test]
    fn fir_longer_than_64_taps_is_truncated() {
        let h = [1.0f32 / 100.0; 100];
        let mut f = FirFilter::new(&h);
        let mut last = 0.0;
        for _ in 0..200 {
            last = f.process(1.0);
        }
        assert!(approx(last, 0.64, 1e-4), "dc = {last}");
    }

    #[test]
    fn cascade_equals_stages_in_series() {
        let s1 = [0.05f32, 0.1, 0.05, -1.4, 0.5];
        let s2 = [0.2f32, 0.0, 0.0, -0.8, 0.0];
        let mut c = BiquadCascadeFilter::new(&[s1, s2]).unwrap();
        let mut a = BiquadFilter::new(s1[0], s1[1], s1[2], s1[3], s1[4]);
        let mut b = BiquadFilter::new(s2[0], s2[1], s2[2], s2[3], s2[4]);
        for i in 0..50 {
            let x = (i as f32 * 0.3).sin();
            let want = b.process(a.process(x));
            assert!(approx(c.process(x), want, 1e-5));
        }
        c.reset();
        a.reset();
        b.reset();
        assert!(approx(c.process(1.0), b.process(a.process(1.0)), 1e-6));
        assert!(BiquadCascadeFilter::new(&[s1; 9]).is_none());
        let mut empty = BiquadCascadeFilter::new(&[]).unwrap();
        assert_eq!(empty.process(4.0), 4.0);
    }

    #[test]
    fn three_axis_biquad_equals_three_singles() {
        let c = [
            [0.05f32, 0.1, 0.05, -1.4, 0.5],
            [0.2, 0.0, 0.0, -0.8, 0.0],
            [1.0, -1.0, 0.0, -0.5, 0.0],
        ];
        let mut tri = Biquad3Filter::new(c);
        let mut singles = c.map(|k| BiquadFilter::new(k[0], k[1], k[2], k[3], k[4]));
        for i in 0..50 {
            let x = [(i as f32).sin(), (i as f32 * 0.5).cos(), i as f32 * 0.01];
            let y = tri.process(x);
            for axis in 0..3 {
                let want = singles[axis].process(x[axis]);
                assert!(approx(y[axis], want, 1e-5), "axis {axis} step {i}: {} != {want}", y[axis]);
            }
        }
        tri.reset();
        assert_eq!(tri.process([0.0; 3]), [0.0; 3]);
    }

    #[test]
    fn moving_average() {
        let mut m = MovingAverageFilter::new(4);
        let input = [1.0f32, 2.0, 3.0, 4.0, 5.0];
        let out: Vec<f32> = input.iter().map(|&x| m.process(x)).collect();
        assert!(approx(out[0], 1.0, 1e-6));
        assert!(approx(out[1], 1.5, 1e-6));
        assert!(approx(out[2], 2.0, 1e-6));
        assert!(approx(out[3], 2.5, 1e-6));
        assert!(approx(out[4], 3.5, 1e-6));
    }

    #[test]
    fn median3_filter() {
        let input = [1.0f32, 5.0, 3.0, 2.0, 4.0];
        let out = median3(&input);
        let expect = [1.0f32, 3.0, 3.0, 3.0, 4.0];
        for (i, (&o, &e)) in out.iter().zip(expect.iter()).enumerate() {
            assert!(approx(o, e, 1e-6), "median3[{i}] = {o} != {e}");
        }
    }

    #[test]
    fn quaternion_normalize_mul_rotate() {
        let mut q = Quaternion::new(0.0, 3.0, 4.0, 0.0);
        q.normalize();
        assert!(approx(q.0[0], 0.0, 1e-6));
        assert!(approx(q.0[1], 0.6, 1e-4));
        assert!(approx(q.0[2], 0.8, 1e-4));

        // 绕 z 轴旋转 90° 的四元数
        let qz = Quaternion::from_axis_angle([0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2);
        let rotated = qz.rotate_vec([1.0, 0.0, 0.0]);
        assert!(approx(rotated[0], 0.0, 1e-5));
        assert!(approx(rotated[1], 1.0, 1e-5));
        assert!(approx(rotated[2], 0.0, 1e-5));

        // 旋转矩阵第一列 (世界系 x 轴) 应等于 rotate_vec([1,0,0])
        let r = qz.to_rotmat();
        assert!(approx(r[0], rotated[0], 1e-5));
        assert!(approx(r[3], rotated[1], 1e-5));
        assert!(approx(r[6], rotated[2], 1e-5));
    }

    #[test]
    fn mahony_stays_at_identity() {
        // 静止平放: 陀螺仪 0, 加速度 = 重力 [0,0,1]; 单位四元数应保持不变
        let mut q = [1.0f32, 0.0, 0.0, 0.0];
        let mut integral = [0.0f32; 3];
        for _ in 0..10 {
            mahony_update(&mut q, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.01, 1.0, 0.0, &mut integral);
        }
        assert!(approx(q[0], 1.0, 1e-4), "w={}", q[0]);
        assert!(approx(q[1], 0.0, 1e-4), "x={}", q[1]);
        assert!(approx(q[2], 0.0, 1e-4), "y={}", q[2]);
        assert!(approx(q[3], 0.0, 1e-4), "z={}", q[3]);
    }

    #[test]
    fn madgwick_stays_at_identity() {
        let mut q = [1.0f32, 0.0, 0.0, 0.0];
        for _ in 0..10 {
            madgwick_update(&mut q, [0.0, 0.0, 0.0], [0.0, 0.0, 1.0], 0.01, 0.1);
        }
        assert!(approx(q[0], 1.0, 1e-4));
        assert!(approx(q[1], 0.0, 1e-4));
        assert!(approx(q[2], 0.0, 1e-4));
        assert!(approx(q[3], 0.0, 1e-4));
    }

    // 积分:绕 Z 轴 1 rad/s、加速度计与重力对齐(无倾角修正),1 s 后偏航应为 1 rad。
    #[test]
    fn mahony_integrates_yaw_rate() {
        let mut q = [1.0f32, 0.0, 0.0, 0.0];
        let mut integral = [0.0f32; 3];
        for _ in 0..100 {
            mahony_update(&mut q, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], 0.01, 0.5, 0.0, &mut integral);
        }
        let (roll, pitch, yaw) = Quaternion(q).to_euler();
        assert!(approx(yaw, 1.0, 0.01), "yaw={yaw}");
        assert!(approx(roll, 0.0, 1e-3) && approx(pitch, 0.0, 1e-3), "roll={roll} pitch={pitch}");
    }

    #[test]
    fn madgwick_integrates_yaw_rate() {
        let mut q = [1.0f32, 0.0, 0.0, 0.0];
        for _ in 0..100 {
            madgwick_update(&mut q, [0.0, 0.0, 1.0], [0.0, 0.0, 1.0], 0.01, 0.1);
        }
        let (_, _, yaw) = Quaternion(q).to_euler();
        assert!(approx(yaw, 1.0, 0.01), "yaw={yaw}");
    }

    // 倾角收敛:真实横滚 0.3 rad 时加速度计读数为 R^T·[0,0,1] = (0, sin, cos),
    // 从单位四元数出发,静止状态下两个滤波器都应把横滚拉到 0.3 rad。
    #[test]
    fn mahony_converges_to_gravity_tilt() {
        let roll_true = 0.3f32;
        let acc = [0.0, roll_true.sin(), roll_true.cos()];
        let mut q = [1.0f32, 0.0, 0.0, 0.0];
        let mut integral = [0.0f32; 3];
        for _ in 0..2000 {
            mahony_update(&mut q, [0.0; 3], acc, 0.01, 2.0, 0.0, &mut integral);
        }
        let (roll, pitch, _) = Quaternion(q).to_euler();
        assert!(approx(roll, roll_true, 0.01), "roll={roll}");
        assert!(approx(pitch, 0.0, 0.01), "pitch={pitch}");
    }

    #[test]
    fn madgwick_converges_to_gravity_tilt() {
        let roll_true = 0.3f32;
        let acc = [0.0, roll_true.sin(), roll_true.cos()];
        let mut q = [1.0f32, 0.0, 0.0, 0.0];
        for _ in 0..2000 {
            madgwick_update(&mut q, [0.0; 3], acc, 0.01, 0.1);
        }
        let (roll, pitch, _) = Quaternion(q).to_euler();
        assert!(approx(roll, roll_true, 0.01), "roll={roll}");
        assert!(approx(pitch, 0.0, 0.01), "pitch={pitch}");
    }

    #[test]
    fn euler_round_trip() {
        let q = Quaternion::from_euler(0.2, -0.4, 1.1);
        let (r, p, y) = q.to_euler();
        assert!(approx(r, 0.2, 1e-4) && approx(p, -0.4, 1e-4) && approx(y, 1.1, 1e-4), "{r} {p} {y}");
    }

    #[test]
    fn aes_known_answer_through_rust() {
        // FIPS-197 C.1,经 Rust 封装再测一次(检查 AesCtx 的内存布局与 C 一致)。
        let key: [u8; 16] = core::array::from_fn(|i| i as u8);
        let pt: [u8; 16] = core::array::from_fn(|i| (i as u8) * 0x11);
        let ct = [0x69, 0xc4, 0xe0, 0xd8, 0x6a, 0x7b, 0x04, 0x30, 0xd8, 0xcd, 0xb7, 0x80, 0x70, 0xb4, 0xc5, 0x5a];
        let aes = Aes::aes128(key);
        assert_eq!(aes.encrypt_block(pt), ct);
        assert_eq!(aes.decrypt_block(ct), pt);
    }

    #[test]
    fn aes_ecb_matches_block_by_block_and_round_trips() {
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        let aes = Aes::aes256(key);
        let data: Vec<u8> = (0..64u8).collect();
        let enc = aes.encrypt_ecb(&data).unwrap();
        for (i, chunk) in data.chunks(16).enumerate() {
            let block: [u8; 16] = chunk.try_into().unwrap();
            assert_eq!(&enc[i * 16..i * 16 + 16], &aes.encrypt_block(block));
        }
        assert_eq!(aes.decrypt_ecb(&enc).unwrap(), data);
        assert!(aes.encrypt_ecb(&data[..15]).is_none());
        assert!(aes.decrypt_ecb(&data[..17]).is_none());
        assert_eq!(aes.encrypt_ecb(&[]).unwrap(), Vec::<u8>::new());
    }

    #[test]
    fn aes256_fips197_c3() {
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        let pt: [u8; 16] = core::array::from_fn(|i| (i as u8) * 0x11);
        let ct = [0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b, 0x49, 0x60, 0x89];
        let aes = Aes::aes256(key);
        assert_eq!(aes.encrypt_block(pt), ct);
        assert_eq!(aes.decrypt_block(ct), pt);
    }

    #[test]
    fn aes_fips197_selftest_and_roundtrip() {
        assert!(aes_selftest(), "C 侧 FIPS-197 自检失败");

        let key = [0u8; 16];
        let aes = Aes::aes128(key);
        let block = [0u8; 16];
        let enc = aes.encrypt_block(block);
        let dec = aes.decrypt_block(enc);
        assert_eq!(dec, block);
    }
}
