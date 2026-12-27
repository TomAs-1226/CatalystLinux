//! 硬件数据源抽象。
//!
//! 板级后端通过 IIO sysfs / `/proc` / socketcan / spidev 读取，测试与 PC 上
//! 用 [`MockImuReader`] / [`MockSystemReader`] / [`MockFlowReader`]。trait 只
//! 描述「读什么」，不碰文件或网络——真正的 I/O 收敛在 `src/main.rs`。

/// 一次 IMU 读数：加速度 m/s²、角速度 rad/s、温度 °C。
#[derive(Debug, Clone, PartialEq)]
pub struct ImuReading {
    /// 线加速度，m/s²。
    pub accel: [f64; 3],
    /// 角速度，rad/s。
    pub gyro: [f64; 3],
    /// 温度，°C。
    pub temp_c: f64,
    /// WHO_AM_I 寄存器（或 IIO 设备名），如 `"0x6a"`。
    pub whoami: String,
}

impl Default for ImuReading {
    fn default() -> Self {
        ImuReading {
            accel: [0.0; 3],
            gyro: [0.0; 3],
            temp_c: 0.0,
            whoami: "0x6a".into(),
        }
    }
}

/// 系统状态：CPU/内存占用百分比、SoC 温度、1 分钟负载。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SystemStats {
    pub cpu_pct: f64,
    pub mem_pct: f64,
    pub temp_c: f64,
    pub load1: f64,
}

/// 一次光流读数：补偿旋转后的位移（米，机器人系）+ 表面质量 + 计数/米。
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct FlowSample {
    pub present: bool,
    /// X 向位移，米。
    pub dx: f64,
    /// Y 向位移，米。
    pub dy: f64,
    /// Squal 表面质量 0..255。
    pub squal: u8,
    /// 计数/米（标定值）。
    pub cpm: f64,
}

/// 读 LSM6DS3（或等价 IMU）。`None` 表示 IMU 不存在 / 读不到。
pub trait ImuReader {
    fn read(&mut self) -> Option<ImuReading>;
}

/// 读系统状态（/proc + /sys/class/thermal）。
pub trait SystemReader {
    fn read(&mut self) -> SystemStats;
}

/// 读光流（PMW3901）。`omega_z` 为当前偏航角速度（rad/s），`dt_s` 为帧间隔；
/// `None` 表示传感器不存在 / 表面质量太差。
pub trait FlowReader {
    fn read(&mut self, omega_z: f32, dt_s: f32) -> Option<FlowSample>;
}

/// 测试用固定 IMU。
#[derive(Debug, Clone)]
pub struct MockImuReader {
    present: bool,
    reading: ImuReading,
}

impl MockImuReader {
    pub fn new(reading: ImuReading) -> Self {
        MockImuReader { present: true, reading }
    }

    /// 板上没有 IMU 时。
    pub fn absent() -> Self {
        MockImuReader { present: false, reading: ImuReading::default() }
    }
}

impl ImuReader for MockImuReader {
    fn read(&mut self) -> Option<ImuReading> {
        self.present.then_some(self.reading.clone())
    }
}

/// 测试用固定系统状态。
#[derive(Debug, Clone, Copy)]
pub struct MockSystemReader {
    stats: SystemStats,
}

impl MockSystemReader {
    pub fn new(stats: SystemStats) -> Self {
        MockSystemReader { stats }
    }
}

impl SystemReader for MockSystemReader {
    fn read(&mut self) -> SystemStats {
        self.stats
    }
}

/// 测试用固定光流。
#[derive(Debug, Clone, Copy)]
pub struct MockFlowReader {
    sample: Option<FlowSample>,
}

impl MockFlowReader {
    pub fn new(sample: FlowSample) -> Self {
        MockFlowReader { sample: Some(sample) }
    }

    pub fn absent() -> Self {
        MockFlowReader { sample: None }
    }
}

impl FlowReader for MockFlowReader {
    fn read(&mut self, _omega_z: f32, _dt_s: f32) -> Option<FlowSample> {
        self.sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_imu_returns_the_reading_or_none() {
        let reading = ImuReading {
            accel: [0.0, 0.0, 9.81],
            gyro: [0.1, -0.2, 0.0],
            temp_c: 31.5,
            whoami: "0x6a".into(),
        };
        let mut imu = MockImuReader::new(reading.clone());
        assert_eq!(imu.read(), Some(reading));
        let mut none = MockImuReader::absent();
        assert_eq!(none.read(), None);
    }

    #[test]
    fn mock_system_and_flow() {
        let stats = SystemStats { cpu_pct: 23.0, mem_pct: 41.0, temp_c: 45.2, load1: 0.8 };
        let mut sys = MockSystemReader::new(stats);
        assert_eq!(sys.read(), stats);

        let fs = FlowSample { present: true, dx: 0.01, dy: 0.0, squal: 240, cpm: 4000.0 };
        let mut flow = MockFlowReader::new(fs);
        assert_eq!(flow.read(0.0, 0.01), Some(fs));
        let mut none = MockFlowReader::absent();
        assert_eq!(none.read(0.0, 0.01), None);
    }

    #[test]
    fn default_imu_reading_uses_the_lsm6ds3_whoami() {
        assert_eq!(ImuReading::default().whoami, "0x6a");
    }
}
