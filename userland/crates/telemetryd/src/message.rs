//! 与浏览器仪表盘之间的 WebSocket JSON 消息类型。
//!
//! 字段名、类型与 `docs/telemetry/数据契约.md` 严格一致：顶层必有 `"type"`，
//! 单位遵循 Catalyst 标准（米 / 度 / 秒 / rad/s / m/s²）。
//!
//! 本模块是纯数据 + 序列化，无文件/网络 I/O。字段名（尤其 `type` 与
//! `can.devices[].type`）通过 `#[serde(rename)]` 对齐契约里的保留字。

use serde::{Deserialize, Serialize};

/// 三维向量（JSON 形式）。加速度 m/s²、角速度 rad/s。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct Vec3Json {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

/// `snapshot.imu`。
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct ImuJson {
    pub accel: Vec3Json,
    pub gyro: Vec3Json,
    /// °C；IMU 的 IIO 驱动不提供温度通道时为 `null`（st_lsm6dsx 通常不提供）。
    pub temp_c: Option<f64>,
    /// IIO 设备名（如 `lsm6ds3tr-c`）。字段名沿用契约的 `whoami`。
    pub whoami: String,
    pub present: bool,
    /// 实际读到的 IMU 采样率，Hz（sysfs 单次读取很慢，远低于芯片 ODR）。
    pub rate_hz: f64,
}

/// `snapshot.pose`：融合位姿（米 / 度 / m/s / rad/s）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct PoseJson {
    pub x: f64,
    pub y: f64,
    pub theta_deg: f64,
    pub vx: f64,
    pub vy: f64,
    pub omega: f64,
    pub pos_sigma: f64,
    pub heading_sigma_deg: f64,
    pub ok: bool,
}

/// `snapshot.flow`：光流（dx/dy 米，squal 0..255，cpm 计数/米）。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct FlowJson {
    pub present: bool,
    pub dx: f64,
    pub dy: f64,
    pub squal: u8,
    pub cpm: f64,
}

/// `snapshot.vision`。当前无相机源，`present` 恒为 false。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct VisionJson {
    pub present: bool,
    pub tag_id: u16,
    pub last_seen_s: f64,
}

/// `snapshot.can` 的总线摘要。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct CanSummary {
    pub present: bool,
    pub load: f64,
    pub rate_hz: f64,
    pub devices: usize,
}

/// `snapshot.sys`：系统状态。
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Default)]
pub struct SysJson {
    pub cpu_pct: f64,
    pub mem_pct: f64,
    pub temp_c: f64,
    pub load1: f64,
}

/// 顶层 `snapshot` 消息（10 Hz）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Snapshot {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub t: f64,
    pub imu: ImuJson,
    pub pose: PoseJson,
    pub flow: FlowJson,
    pub vision: VisionJson,
    pub can: CanSummary,
    pub sys: SysJson,
}

impl Snapshot {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize snapshot")
    }
}

/// `can.devices[]` 里的一条设备。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CanDevice {
    pub id: u8,
    pub manufacturer: String,
    #[serde(rename = "type")]
    pub device_type: String,
    pub rate_hz: f64,
    pub last_payload: Vec<u8>,
    pub silent: bool,
    pub duplicate: bool,
    pub api_class: u8,
    pub api_index: u8,
}

/// 顶层 `can` 消息（2 Hz）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CanReport {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub t: f64,
    pub load: f64,
    pub rate_hz: f64,
    pub bits_per_s: f64,
    pub devices: Vec<CanDevice>,
}

impl CanReport {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize can report")
    }
}

/// 顶层 `alert` 消息（事件）。
#[derive(Debug, Clone, Serialize)]
pub struct AlertMessage {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub t: f64,
    pub severity: String,
    pub source: String,
    pub msg: String,
    pub detail: serde_json::Value,
}

impl AlertMessage {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize alert")
    }
}

/// `bench.results[]` 里的一条结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchResult {
    pub name: String,
    pub value: f64,
    pub unit: String,
    pub note: String,
}

/// 顶层 `bench` 消息（事件，前端 `start_bench` 后返回）。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BenchReport {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub t: f64,
    pub results: Vec<BenchResult>,
}

impl BenchReport {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize bench")
    }
}

/// 前端下发的 `cmd` 消息（反序列化）。
#[derive(Debug, Clone, Deserialize)]
pub struct Cmd {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub op: String,
    #[serde(default)]
    pub which: Option<String>,
}

impl Cmd {
    /// 最长接受的命令文本，字节。
    pub const MAX_LEN: usize = 512;

    /// 解析一条前端文本帧；不是 `{"type":"cmd",...}` 或过长时返回 `None`。
    pub fn parse(text: &str) -> Option<Cmd> {
        if text.len() > Self::MAX_LEN {
            return None;
        }
        let c: Cmd = serde_json::from_str(text).ok()?;
        (c.msg_type == "cmd").then_some(c)
    }

    /// 这条命令要跑的 benchmark 子集（`start_bench` = 全部）；不是
    /// benchmark 命令时 `None`。
    pub fn bench_selection(&self) -> Option<&str> {
        match self.op.as_str() {
            "start_bench" => Some("all"),
            "bench" => Some(self.which.as_deref().unwrap_or("all")),
            _ => None,
        }
    }
}

/// 顶层 `hello` 消息（连接后 1 次）。板子身份为常量，主机名/IP/开机时长由 bin 填。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Hello {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub board: String,
    pub os: String,
    pub soc: String,
    pub cpu: String,
    pub arch: String,
    pub hostname: String,
    pub ip: String,
    pub uptime_s: f64,
    /// `/proc/cpuinfo` 的 Features 里有 `neon`。
    pub neon: bool,
    /// 连接时 M0 链路已通：固件 linked 且 catalyst-m0 收到应答（同 `m0` 消息的
    /// `linked`，见 [`crate::m0`]）。实时状态看每秒一条的 `m0` 消息。
    pub m0_present: bool,
    /// 后端是否接受 `start_bench`（默认关：benchmark 会占满 3 个核）。
    pub bench_enabled: bool,
}

/// [`Hello`] 里随机器变化的部分，由 bin 层读出。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct HelloInfo {
    pub os: String,
    pub hostname: String,
    pub ip: String,
    pub uptime_s: f64,
    pub neon: bool,
    pub m0_present: bool,
    pub bench_enabled: bool,
}

impl Hello {
    pub fn new(i: HelloInfo) -> Self {
        Hello {
            msg_type: "hello".into(),
            board: BOARD.into(),
            os: i.os,
            soc: SOC.into(),
            cpu: CPU.into(),
            arch: ARCH.into(),
            hostname: i.hostname,
            ip: i.ip,
            uptime_s: i.uptime_s,
            neon: i.neon,
            m0_present: i.m0_present,
            bench_enabled: i.bench_enabled,
        }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize hello")
    }
}

/// 板子身份常量（见契约 §2）。OS 版本由 bin 从 `/etc/catalyst/version` 读。
pub const BOARD: &str = "Catalyst Arc";
pub const SOC: &str = "RK3506G2";
pub const CPU: &str = "3x Cortex-A7 @ 1.2GHz (NEON+VFPv4) + 1x Cortex-M0";
pub const ARCH: &str = "armv7";

/// 心跳帧 `{"type":"ping","t":<unix_s>}`（每 1 s）。
pub fn ping_json(t: f64) -> String {
    serde_json::json!({ "type": "ping", "t": t }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn val(json: &str) -> Value {
        serde_json::from_str(json).unwrap()
    }

    fn sample_snapshot() -> Snapshot {
        Snapshot {
            msg_type: "snapshot".into(),
            t: 1_700_000_000.123,
            imu: ImuJson {
                accel: Vec3Json { x: 0.0, y: 0.0, z: 9.81 },
                gyro: Vec3Json { x: 0.0, y: 0.0, z: 0.0 },
                temp_c: Some(31.5),
                whoami: "lsm6ds3tr-c".into(),
                present: true,
                rate_hz: 48.0,
            },
            pose: PoseJson {
                x: 1.23,
                y: -0.45,
                theta_deg: 12.5,
                vx: 0.8,
                vy: 0.0,
                omega: 0.1,
                pos_sigma: 0.05,
                heading_sigma_deg: 1.2,
                ok: true,
            },
            flow: FlowJson { present: true, dx: 0.0, dy: 0.0, squal: 240, cpm: 4000.0 },
            vision: VisionJson { present: true, tag_id: 4, last_seen_s: 0.3 },
            can: CanSummary { present: true, load: 0.42, rate_hz: 980.0, devices: 12 },
            sys: SysJson { cpu_pct: 23.0, mem_pct: 41.0, temp_c: 45.2, load1: 0.8 },
        }
    }

    #[test]
    fn snapshot_field_names_and_types_match_the_contract() {
        let v = val(&sample_snapshot().to_json());
        assert_eq!(v["type"], "snapshot");
        assert!(v["t"].is_f64());

        // imu
        assert_eq!(v["imu"]["accel"]["x"], 0.0);
        assert!(v["imu"]["accel"]["z"].is_f64());
        assert!(v["imu"]["gyro"]["z"].is_f64());
        assert!(v["imu"]["temp_c"].is_f64());
        assert_eq!(v["imu"]["whoami"], "lsm6ds3tr-c");
        assert!(v["imu"]["rate_hz"].is_f64());
        assert_eq!(v["imu"]["present"], true);

        // pose
        assert_eq!(v["pose"]["x"], 1.23);
        assert!(v["pose"]["theta_deg"].is_f64());
        assert!(v["pose"]["vx"].is_f64());
        assert!(v["pose"]["omega"].is_f64());
        assert!(v["pose"]["pos_sigma"].is_f64());
        assert!(v["pose"]["heading_sigma_deg"].is_f64());
        assert_eq!(v["pose"]["ok"], true);

        // flow / vision / can / sys
        assert_eq!(v["flow"]["present"], true);
        assert!(v["flow"]["squal"].is_u64());
        assert!(v["flow"]["cpm"].is_f64());
        assert_eq!(v["vision"]["present"], true);
        assert!(v["vision"]["tag_id"].is_u64());
        assert_eq!(v["can"]["present"], true);
        assert!(v["can"]["load"].is_f64());
        assert!(v["can"]["devices"].is_u64());
        assert!(v["sys"]["cpu_pct"].is_f64());
        assert!(v["sys"]["load1"].is_f64());
    }

    #[test]
    fn can_report_and_device_field_names_match() {
        let report = CanReport {
            msg_type: "can".into(),
            t: 1_700_000_000.5,
            load: 0.42,
            rate_hz: 980.0,
            bits_per_s: 420_000.0,
            devices: vec![CanDevice {
                id: 12,
                manufacturer: "CTR Electronics".into(),
                device_type: "Motor Controller".into(),
                rate_hz: 100.0,
                last_payload: vec![1, 2, 3],
                silent: false,
                duplicate: false,
                api_class: 0,
                api_index: 0,
            }],
        };
        let v = val(&report.to_json());
        assert_eq!(v["type"], "can");
        assert!(v["bits_per_s"].is_f64());
        assert!(v["devices"].is_array());
        let d = &v["devices"][0];
        assert_eq!(d["id"], 12);
        assert!(d["manufacturer"].is_string());
        assert!(d["type"].is_string());
        assert!(d["rate_hz"].is_f64());
        assert_eq!(d["last_payload"], serde_json::json!([1, 2, 3]));
        assert_eq!(d["silent"], false);
        assert_eq!(d["duplicate"], false);
    }

    #[test]
    fn alert_and_bench_and_hello_serialize_with_type() {
        let a = AlertMessage {
            msg_type: "alert".into(),
            t: 1_700_000_000.7,
            severity: "warn".into(),
            source: "can".into(),
            msg: "device 12 (Motor Controller) went silent".into(),
            detail: serde_json::json!({ "id": 12 }),
        };
        assert_eq!(val(&a.to_json())["type"], "alert");

        let b = BenchReport {
            msg_type: "bench".into(),
            t: 1_700_000_001.0,
            results: vec![BenchResult {
                name: "fusion_latency".into(),
                value: 0.18,
                unit: "ms".into(),
                note: "sensor-merge 单步 EKF".into(),
            }],
        };
        assert_eq!(val(&b.to_json())["type"], "bench");

        let h = Hello::new(HelloInfo {
            os: "1.7.0".into(),
            hostname: "catalyst-arc".into(),
            ip: "10.58.5.11".into(),
            uptime_s: 1234.0,
            neon: true,
            m0_present: false,
            bench_enabled: false,
        });
        let v = val(&h.to_json());
        assert_eq!(v["type"], "hello");
        assert_eq!(v["board"], "Catalyst Arc");
        assert_eq!(v["os"], "1.7.0");
        assert_eq!(v["neon"], true);
        assert_eq!(v["m0_present"], false);
        assert_eq!(v["bench_enabled"], false);
    }

    fn keys(v: &Value) -> Vec<String> {
        let mut k: Vec<String> = v.as_object().unwrap().keys().cloned().collect();
        k.sort();
        k
    }

    fn sorted(k: &[&str]) -> Vec<String> {
        let mut k: Vec<String> = k.iter().map(|s| s.to_string()).collect();
        k.sort();
        k
    }

    /// The exact key sets of docs/telemetry/数据契约.md (§2–§6). The
    /// dashboard reads these names; change the doc, this list and
    /// `dashboard/index.html` together.
    #[test]
    fn key_sets_match_the_contract_exactly() {
        let v = val(&sample_snapshot().to_json());
        assert_eq!(keys(&v), sorted(&["type", "t", "imu", "pose", "flow", "vision", "can", "sys"]));
        assert_eq!(keys(&v["imu"]), sorted(&["accel", "gyro", "temp_c", "whoami", "present", "rate_hz"]));
        assert_eq!(keys(&v["imu"]["accel"]), sorted(&["x", "y", "z"]));
        assert_eq!(
            keys(&v["pose"]),
            sorted(&["x", "y", "theta_deg", "vx", "vy", "omega", "pos_sigma", "heading_sigma_deg", "ok"])
        );
        assert_eq!(keys(&v["flow"]), sorted(&["present", "dx", "dy", "squal", "cpm"]));
        assert_eq!(keys(&v["vision"]), sorted(&["present", "tag_id", "last_seen_s"]));
        assert_eq!(keys(&v["can"]), sorted(&["present", "load", "rate_hz", "devices"]));
        assert_eq!(keys(&v["sys"]), sorted(&["cpu_pct", "mem_pct", "temp_c", "load1"]));

        let h = val(&Hello::new(HelloInfo::default()).to_json());
        assert_eq!(
            keys(&h),
            sorted(&[
                "type", "board", "os", "soc", "cpu", "arch", "hostname", "ip", "uptime_s", "neon", "m0_present",
                "bench_enabled",
            ])
        );
    }

    #[test]
    fn missing_imu_temperature_is_null_not_zero() {
        let mut s = sample_snapshot();
        s.imu.temp_c = None;
        assert!(val(&s.to_json())["imu"]["temp_c"].is_null());
    }

    #[test]
    fn non_finite_numbers_serialize_as_null_not_invalid_json() {
        let mut s = sample_snapshot();
        s.pose.x = f64::NAN;
        s.sys.temp_c = f64::INFINITY;
        let v = val(&s.to_json()); // parses: valid JSON
        assert!(v["pose"]["x"].is_null());
        assert!(v["sys"]["temp_c"].is_null());
    }

    #[test]
    fn cmd_parse_checks_type_and_size() {
        assert_eq!(Cmd::parse(r#"{"type":"cmd","op":"start_bench"}"#).unwrap().bench_selection(), Some("all"));
        assert_eq!(
            Cmd::parse(r#"{"type":"cmd","op":"bench","which":"aes"}"#).unwrap().bench_selection(),
            Some("aes")
        );
        assert!(Cmd::parse(r#"{"type":"hello","op":"start_bench"}"#).is_none());
        assert!(Cmd::parse("not json").is_none());
        assert!(Cmd::parse(r#"{"type":"cmd"}"#).is_none());
        let long = format!(r#"{{"type":"cmd","op":"bench","which":"{}"}}"#, "a".repeat(600));
        assert!(Cmd::parse(&long).is_none());
        assert_eq!(Cmd::parse(r#"{"type":"cmd","op":"view"}"#).unwrap().bench_selection(), None);
    }

    #[test]
    fn ping_and_cmd_round_trip() {
        let p = val(&ping_json(1700000000.0));
        assert_eq!(p["type"], "ping");
        assert!(p["t"].is_f64());

        let cmd: Cmd = serde_json::from_str(r#"{"type":"cmd","op":"start_bench"}"#).unwrap();
        assert_eq!(cmd.op, "start_bench");
        assert_eq!(cmd.which, None);
        let cmd: Cmd = serde_json::from_str(r#"{"type":"cmd","op":"bench","which":"all"}"#).unwrap();
        assert_eq!(cmd.which.as_deref(), Some("all"));
    }
}
