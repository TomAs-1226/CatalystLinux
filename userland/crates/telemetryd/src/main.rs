//! `telemetryd`：板上 telemetry 采集后端。I/O 全部收敛在这里，纯逻辑在 lib。
//!
//! 线程模型（符合任务要求）：
//! * 一个 100 Hz 采样线程：读 IMU / 光流喂 `PoseFuser`，顺带读 CAN 喂
//!   `arc-can::sniff::Sniffer`，并 1 Hz 读系统状态；
//! * 一个发布线程：按 10 Hz 推 `snapshot`、2 Hz 推 `can`、事件推 `alert`、
//!   1 s 推 `ping`，连接时推 `hello`，同时接收前端 `cmd`。

use std::io::ErrorKind;
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use arc_can::sniff::{wall_clock_us, FrameSource, Sniffer, SnifferConfig};
use arc_can::CanSocket;
use sensor_merge::{FusedPose, MergeParams, Obs, PoseFuser};
use tungstenite::{Message, WebSocket};

use telemetryd::frame;
use telemetryd::hardware::{
    FlowReader, FlowSample, ImuReader, ImuReading, SystemReader, SystemStats,
};
use telemetryd::message::{BenchReport, CanDevice, Hello, Snapshot};

// ---------------------------------------------------------------------------
// 配置
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Config {
    bind: String,
    port: u16,
    can: Option<String>,
    imu_dir: Option<PathBuf>,
    flow_spi: Option<String>,
    flow_cpm: f64,
    flow_offset: (f32, f32),
    flow_sign: f32,
    hostname: String,
    ip: String,
    #[cfg(feature = "nt")]
    nt: Option<String>,
}

impl Config {
    fn from_env() -> Config {
        Config {
            bind: env_str("TELEMETRYD_BIND", "0.0.0.0"),
            port: env_u16("TELEMETRYD_PORT", 8081),
            can: env_str("TELEMETRYD_CAN", "").filter(|s| !s.is_empty()),
            imu_dir: env_str("TELEMETRYD_IMU_DIR", "").filter(|s| !s.is_empty()).map(PathBuf::from),
            flow_spi: env_str("TELEMETRYD_FLOW", "").filter(|s| !s.is_empty()),
            flow_cpm: env_f64("TELEMETRYD_FLOW_CPM", 4000.0),
            flow_offset: env_pair("TELEMETRYD_FLOW_OFFSET", (0.0, 0.0)),
            flow_sign: env_f64("TELEMETRYD_FLOW_SIGN", 1.0).signum() as f32,
            hostname: env_str("TELEMETRYD_HOSTNAME", "")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(read_hostname),
            ip: env_str("TELEMETRYD_IP", "0.0.0.0"),
            #[cfg(feature = "nt")]
            nt: env_str("TELEMETRYD_NT", "").filter(|s| !s.is_empty()),
        }
    }

    fn imu_reader(&self) -> Option<Box<dyn ImuReader>> {
        let base = match &self.imu_dir {
            Some(d) => d.clone(),
            None => detect_iio()?,
        };
        if !base.join("in_accel_x_raw").exists() {
            return None;
        }
        Some(Box::new(IioImu { base }))
    }

    fn system_reader(&self) -> Box<dyn SystemReader> {
        Box::new(ProcSystem::default())
    }

    fn flow_reader(&self) -> Option<Box<dyn FlowReader>> {
        let path = self.flow_spi.as_ref()?;
        #[cfg(target_os = "linux")]
        {
            let spi = match flow_sensor::spi::SpiDev::open_2mhz(path) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("telemetryd: flow {path}: {e:?}");
                    return None;
                }
            };
            let dev = match flow_sensor::Pmw3901::new(spi) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("telemetryd: flow PMW3901 on {path}: {e:?}");
                    return None;
                }
            };
            let comp = flow_sensor::RotationCompensator::new(flow_sensor::RotationConfig {
                offset_x_m: self.flow_offset.0,
                offset_y_m: self.flow_offset.1,
                counts_per_meter: self.flow_cpm as f32,
                omega_sign: self.flow_sign,
            });
            Some(Box::new(SpiFlow { dev, comp, cpm: self.flow_cpm }))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = path;
            None
        }
    }
}

fn env_str(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

fn env_f64(key: &str, default: f64) -> f64 {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn env_u16(key: &str, default: u16) -> u16 {
    std::env::var(key).ok().and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn env_pair(key: &str, default: (f32, f32)) -> (f32, f32) {
    match std::env::var(key) {
        Ok(s) => match s.split_once(',') {
            Some((a, b)) => match (a.trim().parse(), b.trim().parse()) {
                (Ok(x), Ok(y)) => (x, y),
                _ => default,
            },
            None => default,
        },
        Err(_) => default,
    }
}

fn now_s() -> f64 {
    wall_clock_us() as f64 / 1_000_000.0
}

fn read_hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| "catalyst-arc".to_string())
}

// ---------------------------------------------------------------------------
// 数据源后端（I/O，仅此处）
// ---------------------------------------------------------------------------

/// IIO sysfs 里的 IMU（LSM6DS3）。accel 单位 m/s²、gyro 单位 rad/s（raw × scale）。
struct IioImu {
    base: PathBuf,
}

fn read_f64(path: &std::path::Path) -> Option<f64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

fn detect_iio() -> Option<PathBuf> {
    for entry in std::fs::read_dir("/sys/bus/iio/devices").ok()? {
        let p = entry.ok()?.path();
        if p.join("in_accel_x_raw").exists() {
            return Some(p);
        }
    }
    None
}

impl ImuReader for IioImu {
    fn read(&mut self) -> Option<ImuReading> {
        let accel_scale = read_f64(&self.base.join("in_accel_scale"))?;
        let gyro_scale = read_f64(&self.base.join("in_anglvel_scale"))
            .or_else(|| read_f64(&self.base.join("in_gyro_scale")))?;

        let accel = [
            read_f64(&self.base.join("in_accel_x_raw"))? * accel_scale,
            read_f64(&self.base.join("in_accel_y_raw"))? * accel_scale,
            read_f64(&self.base.join("in_accel_z_raw"))? * accel_scale,
        ];
        let gyro = [
            read_f64(&self.base.join("in_anglvel_x_raw")).or_else(|| read_f64(&self.base.join("in_gyro_x_raw")))? * gyro_scale,
            read_f64(&self.base.join("in_anglvel_y_raw")).or_else(|| read_f64(&self.base.join("in_gyro_y_raw")))? * gyro_scale,
            read_f64(&self.base.join("in_anglvel_z_raw")).or_else(|| read_f64(&self.base.join("in_gyro_z_raw")))? * gyro_scale,
        ];
        let temp_c = read_temp(&self.base)?;
        let whoami = std::fs::read_to_string(self.base.join("name"))
            .ok()
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| "0x6a".to_string());

        Some(ImuReading { accel, gyro, temp_c, whoami })
    }
}

/// IIO 温度：优先 `in_temp_input`（milli°C），否则 raw × scale（milli°C），再 /1000。
fn read_temp(base: &PathBuf) -> Option<f64> {
    if let Some(v) = read_f64(&base.join("in_temp_input")) {
        return Some(v / 1000.0);
    }
    let scale = read_f64(&base.join("in_temp_scale"))?;
    let raw = read_f64(&base.join("in_temp_raw"))?;
    Some(raw * scale / 1000.0)
}

/// `/proc` + `/sys/class/thermal` 系统状态。
#[derive(Default)]
struct ProcSystem {
    prev_cpu: Option<(u64, u64)>,
}

impl SystemReader for ProcSystem {
    fn read(&mut self) -> SystemStats {
        let cpu_pct = self.cpu_pct();
        let mem_pct = mem_pct();
        let temp_c = thermal_c();
        let load1 = std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|s| s.split_whitespace().next().and_then(|x| x.parse::<f64>().ok()))
            .unwrap_or(0.0);
        SystemStats { cpu_pct, mem_pct, temp_c, load1 }
    }
}

impl ProcSystem {
    /// 两次 `/proc/stat` 之间的 CPU 占用百分比（第一次调用返回 0）。
    fn cpu_pct(&mut self) -> f64 {
        let (total, idle) = match read_cpu_times() {
            Some(x) => x,
            None => return 0.0,
        };
        let pct = match self.prev_cpu {
            Some((pt, pi)) if total > pt => 100.0 * (1.0 - (idle - pi) as f64 / (total - pt) as f64),
            _ => 0.0,
        };
        self.prev_cpu = Some((total, idle));
        pct.clamp(0.0, 100.0)
    }
}

/// `/proc/stat` 首行的 (total, idle+iowait)。
fn read_cpu_times() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().next()?;
    let nums: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .map(|n| n.parse().unwrap_or(0))
        .collect();
    if nums.len() < 5 {
        return None;
    }
    let total: u64 = nums.iter().sum();
    let idle = nums.get(3).copied().unwrap_or(0) + nums.get(4).copied().unwrap_or(0);
    Some((total, idle))
}

fn mem_pct() -> f64 {
    let s = match std::fs::read_to_string("/proc/meminfo") {
        Ok(s) => s,
        Err(_) => return 0.0,
    };
    let mut total = 0.0f64;
    let mut avail = 0.0f64;
    let (mut free, mut buffers, mut cached) = (0.0f64, 0.0f64, 0.0f64);
    for line in s.lines() {
        let mut it = line.split_whitespace();
        let key = it.next().unwrap_or("");
        let val: f64 = it.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
        match key {
            "MemTotal:" => total = val,
            "MemAvailable:" => avail = val,
            "MemFree:" => free = val,
            "Buffers:" => buffers = val,
            "Cached:" => cached = val,
            _ => {}
        }
    }
    if total <= 0.0 {
        return 0.0;
    }
    let used = if avail > 0.0 { total - avail } else { total - (free + buffers + cached) };
    100.0 * used.max(0.0) / total
}

/// `/sys/class/thermal/thermal_zone*/temp` 的最大值（milli°C → °C）。
fn thermal_c() -> f64 {
    let mut max = 0.0f64;
    let dir = match std::fs::read_dir("/sys/class/thermal") {
        Ok(d) => d,
        Err(_) => return 0.0,
    };
    for entry in dir.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if !name.starts_with("thermal_zone") {
            continue;
        }
        if let Some(mc) = read_f64(&entry.path().join("temp")) {
            max = max.max(mc / 1000.0);
        }
    }
    max
}

/// PMW3901 光流（Linux spidev）。
#[cfg(target_os = "linux")]
struct SpiFlow {
    dev: flow_sensor::Pmw3901<flow_sensor::spi::SpiDev>,
    comp: flow_sensor::RotationCompensator,
    cpm: f64,
}

#[cfg(target_os = "linux")]
impl FlowReader for SpiFlow {
    fn read(&mut self, omega_z: f32, dt_s: f32) -> Option<FlowSample> {
        let r = self.dev.read_reading().ok()?;
        if r.squal < 20 {
            return None;
        }
        let (cx, cy) = self.comp.compensate(r.delta_x, r.delta_y, omega_z, dt_s);
        Some(FlowSample {
            present: true,
            dx: cx as f64 / self.cpm,
            dy: cy as f64 / self.cpm,
            squal: r.squal,
            cpm: self.cpm,
        })
    }
}

// ---------------------------------------------------------------------------
// 共享状态
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Latest {
    imu: Option<ImuReading>,
    fused: FusedPose,
    vel: (f64, f64, f64),
    flow: Option<FlowSample>,
    sys: SystemStats,
}

impl Default for Latest {
    fn default() -> Self {
        Latest {
            imu: None,
            fused: FusedPose {
                pose: sensor_merge::Pose2::default(),
                cov: [0.0; 6],
                ok: false,
            },
            vel: (0.0, 0.0, 0.0),
            flow: None,
            sys: SystemStats::default(),
        }
    }
}

#[derive(Clone)]
struct CanView {
    present: bool,
    load: f64,
    rate_hz: f64,
    bits_per_s: f64,
    devices: usize,
    device_list: Vec<CanDevice>,
}

fn build_can_view(sniffer: &Sniffer, now_us: u64) -> CanView {
    let cfg = sniffer.config();
    let w = cfg.window_us;
    let bus = sniffer.bus();
    let device_list: Vec<CanDevice> =
        sniffer.devices().map(|d| frame::can_device(d, now_us, w)).collect();
    CanView {
        present: true,
        load: bus.load(now_us, w),
        rate_hz: bus.rate_hz(now_us, w),
        bits_per_s: bus.bits_per_s(now_us, w, &cfg.bus),
        devices: device_list.len(),
        device_list,
    }
}

fn build_snapshot(t: f64, l: &Latest, cv: Option<&CanView>) -> String {
    let can = match cv {
        Some(c) => frame::can_summary(c.present, c.load, c.rate_hz, c.devices),
        None => frame::can_summary(false, 0.0, 0.0, 0),
    };
    Snapshot {
        msg_type: "snapshot".into(),
        t,
        imu: frame::imu_json(l.imu.as_ref()),
        pose: frame::pose_json(&l.fused, l.vel),
        flow: frame::flow_json(l.flow.as_ref()),
        vision: frame::vision_json(),
        can,
        sys: frame::sys_json(&l.sys),
    }
    .to_json()
}

// ---------------------------------------------------------------------------
// WebSocket 广播
// ---------------------------------------------------------------------------

struct Hub {
    senders: Mutex<Vec<(u64, mpsc::Sender<String>)>>,
    next_id: AtomicU64,
}

impl Hub {
    fn new() -> Self {
        Hub { senders: Mutex::new(Vec::new()), next_id: AtomicU64::new(1) }
    }

    fn add(&self) -> (u64, mpsc::Receiver<String>) {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.senders.lock().unwrap().push((id, tx));
        (id, rx)
    }

    fn remove(&self, id: u64) {
        let mut s = self.senders.lock().unwrap();
        s.retain(|(i, _)| *i != id);
    }

    fn broadcast(&self, msg: &str) {
        let mut s = self.senders.lock().unwrap();
        let mut i = 0;
        while i < s.len() {
            if s[i].1.send(msg.to_string()).is_err() {
                s.swap_remove(i);
            } else {
                i += 1;
            }
        }
    }
}

fn handle_client(stream: TcpStream, hub: Arc<Hub>, hello: String) {
    let (mut ws, _resp) = match tungstenite::accept(stream) {
        Ok(x) => x,
        Err(_) => return,
    };
    let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(50)));

    if ws.send(Message::text(hello)).is_err() {
        return;
    }

    let (id, rx) = hub.add();
    loop {
        while let Ok(m) = rx.try_recv() {
            if ws.send(Message::text(m)).is_err() {
                hub.remove(id);
                return;
            }
        }
        match ws.read() {
            Ok(Message::Text(t)) => handle_cmd(&t.to_string(), &mut ws),
            Ok(_) => {}
            Err(tungstenite::Error::Io(e))
                if e.kind() == ErrorKind::WouldBlock || e.kind() == ErrorKind::TimedOut => {}
            Err(_) => {
                hub.remove(id);
                return;
            }
        }
    }
}

fn handle_cmd(text: &str, ws: &mut WebSocket<TcpStream>) {
    let cmd: telemetryd::message::Cmd = match serde_json::from_str(text) {
        Ok(c) => c,
        Err(_) => return,
    };
    match cmd.op.as_str() {
        "start_bench" => run_bench(ws, "all"),
        "bench" => run_bench(ws, cmd.which.as_deref().unwrap_or("all")),
        _ => {}
    }
}

fn run_bench(ws: &mut WebSocket<TcpStream>, which: &str) {
    // 复用 `benchmark` crate：它返回与数据契约 §6 字段一致的 BenchResult。
    let results: Vec<telemetryd::message::BenchResult> = benchmark::run(which)
        .into_iter()
        .map(|r| telemetryd::message::BenchResult {
            name: r.name,
            value: r.value,
            unit: r.unit,
            note: r.note,
        })
        .collect();
    let report = BenchReport { msg_type: "bench".into(), t: now_s(), results };
    let _ = ws.send(Message::text(report.to_json()));
}

// ---------------------------------------------------------------------------
// 主循环
// ---------------------------------------------------------------------------

fn main() {
    if let Err(e) = run() {
        eprintln!("telemetryd: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cfg = Config::from_env();

    let listener = TcpListener::bind((cfg.bind.as_str(), cfg.port))
        .map_err(|e| format!("bind {}:{}: {e}", cfg.bind, cfg.port))?;
    listener.set_nonblocking(true).ok();

    let latest = Arc::new(Mutex::new(Latest::default()));
    let can_view = Arc::new(Mutex::new(None::<CanView>));
    let (alert_tx, alert_rx) = mpsc::channel::<String>();

    // 100 Hz 采样线程。
    let sampling_cfg = cfg.clone();
    let sl = latest.clone();
    let scv = can_view.clone();
    std::thread::spawn(move || sample_loop(sampling_cfg, sl, scv, alert_tx));

    // 发布 + WebSocket 线程（本线程）。
    publish_loop(listener, latest, can_view, alert_rx, cfg);
    Ok(())
}

fn sample_loop(
    cfg: Config,
    latest: Arc<Mutex<Latest>>,
    can_view: Arc<Mutex<Option<CanView>>>,
    alert_tx: mpsc::Sender<String>,
) {
    let mut imu = cfg.imu_reader();
    let mut flow = cfg.flow_reader();
    let mut sys = cfg.system_reader();

    let mut fuser = PoseFuser::new(MergeParams::default());
    let mut sniffer = Sniffer::new(SnifferConfig::default());
    let mut can_sock = match &cfg.can {
        Some(iface) => match CanSocket::open(iface) {
            Ok(s) => {
                s.set_recv_timeout(Duration::ZERO).ok();
                Some(s)
            }
            Err(e) => {
                eprintln!("telemetryd: can {iface}: {e}");
                None
            }
        },
        None => None,
    };

    let period = Duration::from_millis(10);
    let mut last = Instant::now();
    let mut last_sys = Instant::now() - Duration::from_secs(60);
    let mut last_can = Instant::now();
    let mut cur_sys = SystemStats::default();

    loop {
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f64();
        last = now;
        let dt = if dt.is_finite() && dt > 0.0 && dt < 0.5 { dt } else { 0.01 };

        // IMU → PoseFuser。
        let imu_reading = imu.as_mut().and_then(|r| r.read());
        if let Some(im) = &imu_reading {
            let sample = imu_fusion::Sample {
                ang_vel: imu_fusion::Vec3::new(im.gyro[0] as f32, im.gyro[1] as f32, im.gyro[2] as f32),
                lin_acc: imu_fusion::Vec3::new(im.accel[0] as f32, im.accel[1] as f32, im.accel[2] as f32),
            };
            fuser.update(dt, Obs::Imu(sample));
        }

        // 光流 → PoseFuser（同一时间步内不再推进滤波器时钟）。
        let omega_z = fuser.velocity().2 as f32;
        let flow_sample = flow.as_mut().and_then(|r| r.read(omega_z, dt as f32));
        if let Some(fs) = &flow_sample {
            fuser.update(0.0, Obs::Flow { dx: fs.dx as f32, dy: fs.dy as f32 });
        }

        // 系统状态（1 Hz）+ 过热告警。
        if last_sys.elapsed() >= Duration::from_secs(1) {
            last_sys = Instant::now();
            cur_sys = sys.read();
            if cur_sys.temp_c > 85.0 {
                let _ = alert_tx.send(frame::sys_alert_json(
                    now_s(),
                    "warn",
                    format!("SoC temperature {:.1} °C", cur_sys.temp_c),
                ));
            }
        }

        // CAN 非阻塞排空 + 静默检测 + 2 Hz 组帧。
        if let Some(sock) = can_sock.as_mut() {
            let mut n = 0;
            while n < 256 {
                match sock.next_frame() {
                    Ok(Some(tf)) => {
                        if let Some(o) = sniffer.observe(&tf) {
                            for a in o.alerts {
                                let _ = alert_tx.send(frame::alert_json(now_s(), &a).to_json());
                            }
                        }
                        n += 1;
                    }
                    _ => break,
                }
            }
            let now_us = wall_clock_us();
            for a in sniffer.check(now_us) {
                let _ = alert_tx.send(frame::alert_json(now_s(), &a).to_json());
            }
            if last_can.elapsed() >= Duration::from_millis(500) {
                last_can = Instant::now();
                *can_view.lock().unwrap() = Some(build_can_view(&sniffer, now_us));
            }
        }

        let fused = fuser.estimate();
        let vel = fuser.velocity();
        *latest.lock().unwrap() = Latest { imu: imu_reading, fused, vel, flow: flow_sample, sys: cur_sys };

        if let Some(rest) = period.checked_sub(now.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

fn publish_loop(
    listener: TcpListener,
    latest: Arc<Mutex<Latest>>,
    can_view: Arc<Mutex<Option<CanView>>>,
    alert_rx: mpsc::Receiver<String>,
    cfg: Config,
) {
    let hub = Arc::new(Hub::new());
    let hello = Hello::new(cfg.hostname.clone(), cfg.ip.clone(), uptime_s()).to_json();

    #[cfg(feature = "nt")]
    let mut nt = cfg.nt.as_deref().and_then(|addr| catalyst_nt::Publisher::connect(addr, "telemetryd").ok());

    let mut last_snap = Instant::now();
    let mut last_can = Instant::now();
    let mut last_ping = Instant::now();

    loop {
        // 接受新连接。
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    let hub = hub.clone();
                    let hello = hello.clone();
                    std::thread::spawn(move || handle_client(stream, hub, hello));
                }
                Err(ref e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => break,
            }
        }

        // 事件告警。
        while let Ok(j) = alert_rx.try_recv() {
            hub.broadcast(&j);
        }

        // 10 Hz snapshot。
        if last_snap.elapsed() >= Duration::from_millis(100) {
            last_snap = Instant::now();
            let t = now_s();
            let l = latest.lock().unwrap();
            let cv = can_view.lock().unwrap();
            let snap = build_snapshot(t, &l, cv.as_ref());
            drop(cv);
            drop(l);
            hub.broadcast(&snap);

            #[cfg(feature = "nt")]
            if let Some(p) = nt.as_mut() {
                publish_nt(p, &snap);
            }
        }

        // 2 Hz can。
        if last_can.elapsed() >= Duration::from_millis(500) {
            last_can = Instant::now();
            let cv = can_view.lock().unwrap();
            if let Some(c) = cv.as_ref() {
                let report = frame::can_report_from_numbers(
                    now_s(),
                    c.load,
                    c.rate_hz,
                    c.bits_per_s,
                    c.device_list.clone(),
                );
                drop(cv);
                hub.broadcast(&report);
            } else {
                drop(cv);
            }
        }

        // 1 s ping。
        if last_ping.elapsed() >= Duration::from_secs(1) {
            last_ping = Instant::now();
            hub.broadcast(&telemetryd::message::ping_json(now_s()));
        }

        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(feature = "nt")]
fn publish_nt(p: &mut catalyst_nt::Publisher, snap: &str) {
    use catalyst_nt::Value;
    // snapshot 已序列化为 JSON 文本；只把位姿与健康以结构化话题再发一份。
    if let Ok(v) = serde_json::from_str::<serde_json::Value>(snap) {
        let pose = &v["pose"];
        let x = pose["x"].as_f64().unwrap_or(0.0);
        let y = pose["y"].as_f64().unwrap_or(0.0);
        let th = pose["theta_deg"].as_f64().unwrap_or(0.0).to_radians();
        let _ = p.set_pose2d("Telemetry/Pose", x, y, th);
        let ok = pose["ok"].as_bool().unwrap_or(false);
        let sigma = pose["pos_sigma"].as_f64().unwrap_or(0.0);
        let _ = p.set("Telemetry/Health", Value::DoubleArray(vec![if ok { 1.0 } else { 0.0 }, sigma]));
        let _ = p.flush();
        p.pump();
    }
}

fn uptime_s() -> f64 {
    std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|s| s.split_whitespace().next().and_then(|v| v.parse().ok()))
        .unwrap_or(0.0)
}
