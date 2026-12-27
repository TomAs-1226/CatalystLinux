//! `sensor-merge::PoseFuser::update()` 单步融合延迟 (ms)。

use std::hint::black_box;
use std::time::{Duration, Instant};

use imu_fusion::{Sample, Vec3};
use sensor_merge::{MergeParams, Obs, Pose2, PoseFuser};

use crate::BenchResult;

/// `PoseFuser::update` 单步平均耗时 (ms)。跑满目标时长, 批内循环摊薄计时开销。
pub fn bench_fusion() -> BenchResult {
    const TARGET: Duration = Duration::from_millis(250);
    const BATCH: usize = 2000; // 每批步数, 摊薄 Instant 计时开销

    let mut f = PoseFuser::new(MergeParams::default());
    // 先用 AprilTag 把机器人放到场上, 让后续 update 走完整的预测 + 校正路径。
    f.update(
        0.0,
        Obs::AprilTag { pose: Pose2 { x: 0.0, y: 0.0, theta_deg: 0.0 }, tag_id: 1 },
    );

    // 一个持续的陀螺观测: 每次 update 都会 predict(6×6) + correct(1×1)。
    let gyro = Obs::Imu(Sample {
        ang_vel: Vec3::new(0.0, 0.0, 0.1),
        lin_acc: Vec3::new(0.0, 0.0, 0.0),
    });

    // 预热
    for _ in 0..BATCH {
        black_box(f.update(0.01, gyro.clone()));
    }

    let mut batches = 0u64;
    let t0 = Instant::now();
    loop {
        for _ in 0..BATCH {
            black_box(f.update(0.01, gyro.clone()));
        }
        batches += 1;
        if t0.elapsed() >= TARGET {
            break;
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let steps = batches as f64 * BATCH as f64;
    let ms_per_step = secs * 1000.0 / steps;
    BenchResult::new("fusion_latency", ms_per_step, "ms", "sensor-merge 单步 EKF")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bench_fusion_reports_positive() {
        let r = bench_fusion();
        assert_eq!(r.name, "fusion_latency");
        assert_eq!(r.unit, "ms");
        assert!(r.value.is_finite() && r.value > 0.0, "ms/step = {}", r.value);
    }

    #[test]
    fn placed_filter_is_ok() {
        let mut f = PoseFuser::new(MergeParams::default());
        f.update(
            0.0,
            Obs::AprilTag { pose: Pose2 { x: 1.0, y: 2.0, theta_deg: 30.0 }, tag_id: 5 },
        );
        let p = f.estimate();
        assert!(p.ok);
        assert!((p.pose.x - 1.0).abs() < 1e-9 && (p.pose.y - 2.0).abs() < 1e-9);
    }
}
