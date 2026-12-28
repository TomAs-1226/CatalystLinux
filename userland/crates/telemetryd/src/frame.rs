//! 把已有 crate 的领域类型转成契约里的 JSON 结构，是纯转换逻辑。
//!
//! * `FusedPose`（`sensor-merge`）→ `snapshot.pose`
//! * `DeviceStats` / `BusStats`（`arc-can::sniff`）→ `can` 消息与 `snapshot.can`
//! * `Alert`（`arc-can::sniff`）→ `alert` 消息
//!
//! 无文件/网络 I/O；`t`（unix 秒）与 `now_us`/`window_us` 由调用方传入。

use arc_can::sniff::{Alert, BusStats, BusTiming, DeviceStats};
use sensor_merge::FusedPose;

use crate::hardware::{FlowSample, ImuReading, SystemStats};
use crate::message::{
    AlertMessage, CanDevice, CanReport, CanSummary, FlowJson, ImuJson, PoseJson, SysJson,
    Vec3Json, VisionJson,
};

/// `ImuReading` → `snapshot.imu`；`None` 时 `present: false`。`rate_hz` 是
/// 实际读到的采样率。
pub fn imu_json(r: Option<&ImuReading>, rate_hz: f64) -> ImuJson {
    match r {
        Some(im) => ImuJson {
            accel: Vec3Json { x: im.accel[0], y: im.accel[1], z: im.accel[2] },
            gyro: Vec3Json { x: im.gyro[0], y: im.gyro[1], z: im.gyro[2] },
            temp_c: im.temp_c,
            whoami: im.whoami.clone(),
            present: true,
            rate_hz,
        },
        None => ImuJson { present: false, ..ImuJson::default() },
    }
}

/// `FlowSample` → `snapshot.flow`；`None` 时 `present: false`。
pub fn flow_json(f: Option<&FlowSample>) -> FlowJson {
    match f {
        Some(fl) => FlowJson {
            present: fl.present,
            dx: fl.dx,
            dy: fl.dy,
            squal: fl.squal,
            cpm: fl.cpm,
        },
        None => FlowJson::default(),
    }
}

/// `FusedPose` + 速度 → `snapshot.pose`。速度来自 `PoseFuser::velocity()`（m/s, rad/s）。
pub fn pose_json(f: &FusedPose, vel: (f64, f64, f64)) -> PoseJson {
    PoseJson {
        x: f.pose.x,
        y: f.pose.y,
        theta_deg: f.pose.theta_deg,
        vx: vel.0,
        vy: vel.1,
        omega: vel.2,
        pos_sigma: f.pos_sigma(),
        heading_sigma_deg: f.heading_sigma_deg(),
        ok: f.ok,
    }
}

/// `SystemStats` → `snapshot.sys`。
pub fn sys_json(s: &SystemStats) -> SysJson {
    SysJson { cpu_pct: s.cpu_pct, mem_pct: s.mem_pct, temp_c: s.temp_c, load1: s.load1 }
}

/// 当前无相机源，`snapshot.vision` 恒为 absent。
pub fn vision_json() -> VisionJson {
    VisionJson::default()
}

/// `snapshot.can` 的总线摘要。
pub fn can_summary(present: bool, load: f64, rate_hz: f64, devices: usize) -> CanSummary {
    CanSummary { present, load, rate_hz, devices }
}

/// `DeviceStats` → `can.devices[]`。`id` 取设备号，`type`/`manufacturer` 用
/// `arc-can` 的 FRC 名表，`api_class`/`api_index` 取该设备最近一帧的 API。
pub fn can_device(d: &DeviceStats, now_us: u64, window_us: u64) -> CanDevice {
    let api = arc_can::CanId::decode(d.last.id);
    CanDevice {
        id: d.key.device_number,
        manufacturer: arc_can::manufacturer::name(d.key.manufacturer).to_string(),
        device_type: arc_can::device_type::name(d.key.device_type).to_string(),
        rate_hz: d.rate_hz(now_us, window_us),
        last_payload: d.last_payload().to_vec(),
        silent: d.silent,
        duplicate: d.duplicate(),
        api_class: api.api_class,
        api_index: api.api_index,
    }
}

/// 顶层 `can` 消息（直接由 `BusStats` 计算负载/速率）。
pub fn can_report(
    t: f64,
    bus: &BusStats,
    timing: &BusTiming,
    now_us: u64,
    window_us: u64,
    devices: Vec<CanDevice>,
) -> String {
    can_report_from_numbers(
        t,
        bus.load(now_us, window_us),
        bus.rate_hz(now_us, window_us),
        bus.bits_per_s(now_us, window_us, timing),
        devices,
    )
}

/// 顶层 `can` 消息（负载/速率已由采样线程算好，直接组帧）。
pub fn can_report_from_numbers(
    t: f64,
    load: f64,
    rate_hz: f64,
    bits_per_s: f64,
    devices: Vec<CanDevice>,
) -> String {
    CanReport { msg_type: "can".into(), t, load, rate_hz, bits_per_s, devices }.to_json()
}

/// `Alert`（CAN）→ `alert` 消息。
pub fn alert_json(t: f64, a: &Alert) -> AlertMessage {
    let (severity, msg, detail) = match a {
        Alert::Silent { device, last_seen_us: _ } => (
            "warn",
            format!(
                "device {} ({}) went silent",
                device.device_number,
                arc_can::device_type::name(device.device_type)
            ),
            serde_json::json!({ "id": device.device_number }),
        ),
        Alert::Returned { device, gap_us } => (
            "info",
            format!(
                "device {} ({}) is back after {} ms",
                device.device_number,
                arc_can::device_type::name(device.device_type),
                gap_us / 1000
            ),
            serde_json::json!({ "id": device.device_number }),
        ),
        Alert::DuplicateId { device, api_class, api_index, id } => (
            "warn",
            format!(
                "device {} ({}) api {api_class}.{api_index} ({id:08X}) has a duplicate id",
                device.device_number,
                arc_can::device_type::name(device.device_type)
            ),
            serde_json::json!({ "id": device.device_number, "api_class": api_class, "api_index": api_index }),
        ),
        Alert::HeartbeatLost { last_seen_us } => (
            "error",
            match last_seen_us {
                Some(t) => format!("robot controller heartbeat lost (last at {}.{:06})", t / 1_000_000, t % 1_000_000),
                None => "no robot controller heartbeat on the bus".to_string(),
            },
            serde_json::json!({}),
        ),
        Alert::HeartbeatFound(_) => ("info", "robot controller heartbeat found".to_string(), serde_json::json!({})),
        Alert::RobotChanged { from, to } => (
            "info",
            format!("robot: {from} -> {to}"),
            serde_json::json!({}),
        ),
    };
    AlertMessage { msg_type: "alert".into(), t, severity: severity.into(), source: "can".into(), msg, detail }
}

/// 系统告警（如 SoC 过热），`source = "sys"`。
pub fn sys_alert_json(t: f64, severity: &str, msg: String) -> String {
    AlertMessage {
        msg_type: "alert".into(),
        t,
        severity: severity.into(),
        source: "sys".into(),
        msg,
        detail: serde_json::json!({}),
    }
    .to_json()
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_can::sniff::{BusTiming, DeviceKey, IterSource, Sniffer, SnifferConfig, TimedFrame};
    use arc_can::CanFrame;
    use sensor_merge::Pose2;

    const REV_MOTOR_3_STATUS: u32 = 0x0205_1803; // motor / REV / api 6.0 / #3

    #[test]
    fn fused_pose_maps_to_snapshot_pose() {
        let f = FusedPose {
            pose: Pose2 { x: 1.23, y: -0.45, theta_deg: 12.5 },
            cov: [0.0016, 0.0009, 1.44, 0.0, 0.0, 0.0],
            ok: true,
        };
        let p = pose_json(&f, (0.8, 0.0, 0.1));
        assert_eq!((p.x, p.y, p.theta_deg), (1.23, -0.45, 12.5));
        assert_eq!((p.vx, p.vy, p.omega), (0.8, 0.0, 0.1));
        assert!((p.pos_sigma - 0.05).abs() < 1e-9); // sqrt(0.0016+0.0009)
        assert!((p.heading_sigma_deg - 1.2).abs() < 1e-9); // sqrt(1.44)
        assert!(p.ok);
    }

    #[test]
    fn imu_and_flow_absent_flag_present_false() {
        let im = imu_json(None, 0.0);
        assert!(!im.present);
        assert_eq!(im.accel, Vec3Json::default());

        let fl = flow_json(None);
        assert!(!fl.present);
    }

    #[test]
    fn sniffer_devices_and_bus_map_to_can_fields() {
        let mut s = Sniffer::new(SnifferConfig::default());
        let mut frames = Vec::new();
        for i in 0..200u64 {
            frames.push(TimedFrame { ts_us: i * 10_000, frame: CanFrame::new(REV_MOTOR_3_STATUS, &[i as u8; 8]) });
        }
        s.run(&mut IterSource(frames.iter().copied()), |_| {}).unwrap();

        let now = s.now_us();
        let w = s.config().window_us;
        let dev = s.devices().next().unwrap();
        let d = can_device(dev, now, w);
        assert_eq!(d.id, 3);
        assert_eq!(d.manufacturer, "REV Robotics");
        assert_eq!(d.device_type, "Motor Controller");
        assert!((d.rate_hz - 100.0).abs() < 1.5, "rate {}", d.rate_hz);
        assert_eq!(d.last_payload, vec![199u8; 8]);
        assert!(!d.silent && !d.duplicate);
        assert_eq!((d.api_class, d.api_index), (6, 0));

        let bus = s.bus();
        let report = can_report(1.0, bus, &s.config().bus, now, w, vec![d.clone()]);
        let v: serde_json::Value = serde_json::from_str(&report).unwrap();
        assert_eq!(v["type"], "can");
        assert!(v["rate_hz"].as_f64().unwrap() > 90.0);
        assert!(v["bits_per_s"].as_f64().unwrap() > 0.0);
        assert_eq!(v["devices"][0]["id"], 3);
    }

    #[test]
    fn can_alert_maps_to_severity_source_and_detail() {
        let key = DeviceKey { device_type: 2, manufacturer: 5, device_number: 12 };
        let a = Alert::Silent { device: key, last_seen_us: 1_000_000 };
        let m = alert_json(1.0, &a);
        assert_eq!(m.severity, "warn");
        assert_eq!(m.source, "can");
        assert!(m.msg.contains("device 12"));
        assert_eq!(m.detail, serde_json::json!({ "id": 12 }));

        let lost = alert_json(1.0, &Alert::HeartbeatLost { last_seen_us: None });
        assert_eq!(lost.severity, "error");
        assert_eq!(lost.source, "can");
    }

    #[test]
    fn bus_load_comes_from_bus_stats() {
        let mut s = Sniffer::new(SnifferConfig::default());
        let frames: Vec<TimedFrame> = (0..100u64)
            .map(|i| TimedFrame { ts_us: i * 10_000, frame: CanFrame::new(REV_MOTOR_3_STATUS, &[1; 8]) })
            .collect();
        s.run(&mut IterSource(frames.iter().copied()), |_| {}).unwrap();
        let bus = s.bus();
        let timing = BusTiming::default();
        let load = bus.load(s.now_us(), s.config().window_us);
        assert!(load > 0.0);
        assert!(bus.bits_per_s(s.now_us(), s.config().window_us, &timing) > 0.0);
    }
}
