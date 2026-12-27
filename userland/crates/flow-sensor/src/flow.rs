//! 光流 → 位移积分，以及计数 → 物理单位的换算。
//!
//! PMW3901 每帧给出的是**像素计数**（counts）。把它换算成地面位移需要知道
//! 安装高度与镜头的角分辨率：
//!
//! `位移(mm) = 计数 × 高度(mm) × 标定系数`，其中标定系数近似等于每个像素
//! 对应的立体角（弧度）。Bitcraze 固件给 PMW3901 的参考值是
//! [`RAD_PER_COUNT`] = 0.002443389 rad/count，但不同镜头/模块略有差异，需实测标定。

/// 每个计数对应的立体角（弧度/计数），Bitcraze flow deck 的参考标定值。
///
/// 注意：这是近似值，正式使用前应按模块实测标定（见 README「校准」）。
pub const RAD_PER_COUNT: f32 = 0.002_443_389;

/// 累计位移（单位：计数）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Displacement {
    /// X 方向累计计数。
    pub x_counts: f64,
    /// Y 方向累计计数。
    pub y_counts: f64,
    /// 已积分的样本帧数。
    pub samples: u64,
}

impl Displacement {
    /// 总行程（欧氏距离，计数）。
    pub fn distance(&self) -> f64 {
        (self.x_counts * self.x_counts + self.y_counts * self.y_counts).sqrt()
    }
}

/// 把每帧 Delta 累加成位移。
#[derive(Clone, Debug, Default)]
pub struct Integrator {
    pos: Displacement,
}

impl Integrator {
    pub fn new() -> Self {
        Self::default()
    }

    /// 累加一帧位移。
    pub fn integrate(&mut self, delta_x: i16, delta_y: i16) -> Displacement {
        self.pos.x_counts += delta_x as f64;
        self.pos.y_counts += delta_y as f64;
        self.pos.samples += 1;
        self.pos
    }

    /// 当前累计位移。
    pub fn position(&self) -> Displacement {
        self.pos
    }

    /// 清零（重新标定原点）。
    pub fn reset(&mut self) {
        self.pos = Displacement::default();
    }
}

/// 计数 → 毫米。`height_mm` 为镜头到地面的高度，`scalar` 为标定系数（rad/count）。
pub fn counts_to_mm(counts: f32, height_mm: f32, scalar: f32) -> f32 {
    counts * height_mm * scalar
}

/// 每米对应多少计数（用于把线速度换算成光流速率）。
///
/// `counts_per_meter = 1 / (height_m × scalar)`。
pub fn counts_per_meter(height_m: f32, scalar: f32) -> f32 {
    1.0 / (height_m * scalar)
}

/// 由一帧位移与帧间隔估算线速度（mm/s）。
pub fn velocity_mm_s(delta_counts: f32, dt_s: f32, height_mm: f32, scalar: f32) -> f32 {
    if dt_s <= 0.0 {
        return 0.0;
    }
    counts_to_mm(delta_counts, height_mm, scalar) / dt_s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn integrate_accumulates() {
        let mut it = Integrator::new();
        it.integrate(3, -2);
        let p = it.integrate(4, 1);
        assert_eq!(p.x_counts, 7.0);
        assert_eq!(p.y_counts, -1.0);
        assert_eq!(p.samples, 2);
        assert_eq!(p.distance(), (49.0f64 + 1.0).sqrt());
    }

    #[test]
    fn reset_clears() {
        let mut it = Integrator::new();
        it.integrate(5, 5);
        it.reset();
        assert_eq!(it.position(), Displacement::default());
    }

    #[test]
    fn conversion_round_trip() {
        // 高度 100 mm、标定 0.002443389：1 计数约 0.244 mm。
        let mm = counts_to_mm(1.0, 100.0, RAD_PER_COUNT);
        assert!((mm - 0.2443).abs() < 1e-3);
        // 每米计数 ≈ 1 / (0.1 m × 0.002443389) ≈ 4092.7
        let cpm = counts_per_meter(0.1, RAD_PER_COUNT);
        assert!((cpm - 4092.7).abs() < 1.0);
    }
}
