//! 陀螺仪旋转补偿。
//!
//! 光流测的是传感器下方地面的**表观**位移。机器人绕自身竖直轴（偏航，Z 轴）
//! 旋转时，只要光流传感器不恰好在旋转中心，旋转就会在传感器位置产生一个
//! 切向线速度，从而在光流里叠加一段**假的**平移分量。要得到机器人真正的平移，
//! 需要把这段旋转分量从读数里减掉。
//!
//! 几何关系（俯视、传感器朝下）：
//!
//! ```text
//! 旋转中心 O，传感器相对 O 的偏移 r = (offset_x, offset_y)（米）。
//! 偏航角速度 ω（rad/s，逆时针为正）在传感器处产生的线速度：
//!   v = ω × r
//!   vx = -ω · offset_y
//!   vy = +ω · offset_x
//! 该线速度折算成光流计数/秒 = v × counts_per_meter。
//! ```
//!
//! 符号约定依赖传感器安装朝向与 IMU 轴方向，务必按 README「校准」实测确认
//! 旋转方向的正负；若补偿方向反了，把 `omega_sign` 取反即可。

/// 旋转补偿参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationConfig {
    /// 传感器相对机器人旋转中心，在机器人前进方向（X）上的偏移（米）。
    pub offset_x_m: f32,
    /// 传感器相对机器人旋转中心，在侧向（Y）上的偏移（米）。
    pub offset_y_m: f32,
    /// 每米对应多少光流计数，见 [`crate::flow::counts_per_meter`]。
    pub counts_per_meter: f32,
    /// 偏航角速度符号：+1 或 -1，用于修正 IMU 轴方向 / 安装朝向。
    pub omega_sign: f32,
}

impl RotationConfig {
    /// 常用构造：无符号修正（`omega_sign = 1`）。
    pub fn new(offset_x_m: f32, offset_y_m: f32, counts_per_meter: f32) -> Self {
        RotationConfig { offset_x_m, offset_y_m, counts_per_meter, omega_sign: 1.0 }
    }
}

/// 用 Z 轴（偏航）角速度补偿旋转引起的光流分量。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationCompensator {
    cfg: RotationConfig,
}

impl RotationCompensator {
    pub fn new(cfg: RotationConfig) -> Self {
        RotationCompensator { cfg }
    }

    /// 补偿一帧：从原始 Delta 里减去旋转引起的假平移。
    ///
    /// - `delta_x` / `delta_y`：本帧原始位移（计数）；
    /// - `omega_z`：IMU 的 Z 轴角速度（rad/s，符号见 [`RotationConfig::omega_sign`]）；
    /// - `dt_s`：帧间隔（秒）。
    ///
    /// 返回补偿后的纯平移位移（计数，f32）。
    pub fn compensate(&self, delta_x: i16, delta_y: i16, omega_z: f32, dt_s: f32) -> (f32, f32) {
        let w = omega_z * self.cfg.omega_sign;
        // v = ω × r，折算成计数/帧。
        let rot_x = -w * self.cfg.offset_y_m * self.cfg.counts_per_meter * dt_s;
        let rot_y = w * self.cfg.offset_x_m * self.cfg.counts_per_meter * dt_s;
        (delta_x as f32 - rot_x, delta_y as f32 - rot_y)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_rotation_is_identity() {
        let c = RotationCompensator::new(RotationConfig::new(0.1, 0.0, 4000.0));
        assert_eq!(c.compensate(10, -5, 0.0, 0.01), (10.0, -5.0));
    }

    #[test]
    fn offset_zero_no_compensation() {
        // 传感器正好在旋转中心：偏航不产生平移分量。
        let c = RotationCompensator::new(RotationConfig::new(0.0, 0.0, 4000.0));
        assert_eq!(c.compensate(10, -5, 2.0, 0.01), (10.0, -5.0));
    }

    #[test]
    fn rotation_about_center_gives_tangential_flow() {
        // offset = (0, 0.1) m，ω = 1 rad/s，cpm = 1000，dt = 0.01 s：
        // vx = -ω·y = -0.1 m/s → -0.1·1000·0.01 = -1 计数。
        let c = RotationCompensator::new(RotationConfig::new(0.0, 0.1, 1000.0));
        let (x, y) = c.compensate(0, 0, 1.0, 0.01);
        assert!((x - 1.0).abs() < 1e-6); // 减去 -1
        assert!((y - 0.0).abs() < 1e-6);
    }
}
