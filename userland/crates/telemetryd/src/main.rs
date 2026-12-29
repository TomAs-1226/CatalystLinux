//! `telemetryd`: the Arc's read-only telemetry service. Serves the dashboard
//! at `http://<arc>:<port>/` and the live feed at `ws://<arc>:<port>/ws`.
//!
//! Threads:
//! * sensors — the IMU through IIO sysfs (and, only when configured, the
//!   PMW3901 flow sensor), fed into telemetryd's own `PoseFuser`;
//! * CAN — a raw socketcan reader (receive only) into `arc-can`'s sniffer,
//!   reopening the interface when it goes away;
//! * accept — one short-lived thread per HTTP request or WebSocket client,
//!   at most `TELEMETRYD_MAX_CLIENTS` at once;
//! * main — publishes `snapshot` at 10 Hz, `can` at 2 Hz, `ping` at 1 Hz and
//!   alerts as they come, and reads `/proc` once a second.
//!
//! Configuration is by environment (see `--help`); the OpenRC service reads
//! it from `/etc/conf.d/catalyst-telemetryd` and `/data/catalyst/telemetryd.conf`.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use arc_can::sniff::{Sniffer, SnifferConfig, TimedFrame};
use arc_can::{CanFrame, CanSocket};
use sensor_merge::{FusedPose, MergeParams, Obs, PoseFuser};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::Message;

use telemetryd::frame;
use telemetryd::hardware::{FlowReader, FlowSample, ImuReader, ImuReading, SystemReader, SystemStats};
use telemetryd::http::{self, Route};
use telemetryd::hub::Hub;
use telemetryd::message::{AlertMessage, BenchReport, CanDevice, Cmd, Hello, HelloInfo, Snapshot};
use telemetryd::sysfs;

const ROOT: &str = "/";

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum ImuSource {
    Off,
    Auto,
    Dir(PathBuf),
}

#[derive(Debug, Clone, PartialEq)]
struct Config {
    bind: String,
    port: u16,
    can: Option<String>,
    imu: ImuSource,
    imu_hz: f64,
    flow_spi: Option<String>,
    flow_cpm: f64,
    flow_offset: (f32, f32),
    flow_sign: f32,
    bench: bool,
    max_clients: usize,
}

const HELP: &str = "\
telemetryd: the Catalyst Arc's read-only telemetry service.
  GET http://<arc>:<port>/    the dashboard page
  ws://<arc>:<port>/ws        live JSON (docs/telemetry/数据契约.md)

Environment (all optional):
  TELEMETRYD_BIND         address to listen on            (0.0.0.0)
  TELEMETRYD_PORT         TCP port                        (5805, in FRC's team range 5800-5810)
  TELEMETRYD_CAN          CAN interface to watch, receive only (none)
  TELEMETRYD_IMU          auto | off | an IIO device dir   (auto)
  TELEMETRYD_IMU_HZ       most IMU reads per second        (50)
  TELEMETRYD_FLOW         PMW3901 spidev, e.g. /dev/spidev1.1 (none). The sensor's
                          counters clear on read: never set this while ghostd or
                          another program reads the same sensor.
  TELEMETRYD_FLOW_CPM     flow counts per metre           (4000)
  TELEMETRYD_FLOW_OFFSET  sensor offset x,y in metres     (0,0)
  TELEMETRYD_FLOW_SIGN    +1 or -1                         (1)
  TELEMETRYD_BENCH        1 lets the dashboard start benchmarks (0: they load
                          all three cores for a few seconds)
  TELEMETRYD_MAX_CLIENTS  simultaneous connections         (4)
";

impl Config {
    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config, String> {
        let get = |k: &str| get(k).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        fn num<T: std::str::FromStr>(k: &str, v: Option<String>, default: T) -> Result<T, String> {
            match v {
                None => Ok(default),
                Some(s) => s.parse().map_err(|_| format!("{k}={s:?} is not a valid number")),
            }
        }
        let imu = match get("TELEMETRYD_IMU").as_deref() {
            None | Some("auto") => ImuSource::Auto,
            Some("off") => ImuSource::Off,
            Some(dir) => ImuSource::Dir(PathBuf::from(dir)),
        };
        let imu_hz: f64 = num("TELEMETRYD_IMU_HZ", get("TELEMETRYD_IMU_HZ"), 50.0)?;
        if !(imu_hz > 0.0 && imu_hz <= 200.0) {
            return Err(format!("TELEMETRYD_IMU_HZ={imu_hz}: want 0 < hz <= 200"));
        }
        let flow_offset = match get("TELEMETRYD_FLOW_OFFSET") {
            None => (0.0, 0.0),
            Some(s) => match s.split_once(',').map(|(a, b)| (a.trim().parse::<f32>(), b.trim().parse::<f32>())) {
                Some((Ok(x), Ok(y))) if x.is_finite() && y.is_finite() => (x, y),
                _ => return Err(format!("TELEMETRYD_FLOW_OFFSET={s:?}: want x,y in metres")),
            },
        };
        let flow_cpm: f64 = num("TELEMETRYD_FLOW_CPM", get("TELEMETRYD_FLOW_CPM"), 4000.0)?;
        if !(flow_cpm.is_finite() && flow_cpm > 0.0) {
            return Err(format!("TELEMETRYD_FLOW_CPM={flow_cpm}: want a positive number"));
        }
        let flow_sign: f64 = num("TELEMETRYD_FLOW_SIGN", get("TELEMETRYD_FLOW_SIGN"), 1.0)?;
        let bench = match get("TELEMETRYD_BENCH").as_deref() {
            None | Some("0" | "no" | "false") => false,
            Some("1" | "yes" | "true") => true,
            Some(v) => return Err(format!("TELEMETRYD_BENCH={v:?}: want 0 or 1")),
        };
        let max_clients: usize = num("TELEMETRYD_MAX_CLIENTS", get("TELEMETRYD_MAX_CLIENTS"), 4)?;
        Ok(Config {
            bind: get("TELEMETRYD_BIND").unwrap_or_else(|| "0.0.0.0".into()),
            port: num("TELEMETRYD_PORT", get("TELEMETRYD_PORT"), 5805)?,
            can: get("TELEMETRYD_CAN"),
            imu,
            imu_hz,
            flow_spi: get("TELEMETRYD_FLOW"),
            flow_cpm,
            flow_offset,
            flow_sign: if flow_sign < 0.0 { -1.0 } else { 1.0 },
            bench,
            max_clients: max_clients.clamp(1, 32),
        })
    }
}

fn now_s() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// A lock that survives a panicked holder: the guarded values are plain
/// snapshots, always whole.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Shared state
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Latest {
    imu: Option<ImuReading>,
    imu_rate_hz: f64,
    fused: FusedPose,
    vel: (f64, f64, f64),
    flow: Option<FlowSample>,
}

impl Default for Latest {
    fn default() -> Self {
        Latest {
            imu: None,
            imu_rate_hz: 0.0,
            fused: FusedPose { pose: sensor_merge::Pose2::default(), cov: [0.0; 6], ok: false },
            vel: (0.0, 0.0, 0.0),
            flow: None,
        }
    }
}

#[derive(Clone)]
struct CanView {
    load: f64,
    rate_hz: f64,
    bits_per_s: f64,
    devices: Vec<CanDevice>,
}

fn build_snapshot(t: f64, l: &Latest, can: Option<&CanView>, sys: &SystemStats) -> String {
    let can = match can {
        Some(c) => frame::can_summary(true, c.load, c.rate_hz, c.devices.len()),
        None => frame::can_summary(false, 0.0, 0.0, 0),
    };
    Snapshot {
        msg_type: "snapshot".into(),
        t,
        imu: frame::imu_json(l.imu.as_ref(), l.imu_rate_hz),
        pose: frame::pose_json(&l.fused, l.vel),
        flow: frame::flow_json(l.flow.as_ref()),
        vision: frame::vision_json(),
        can,
        sys: frame::sys_json(sys),
    }
    .to_json()
}

// ---------------------------------------------------------------------------
// Sensors
// ---------------------------------------------------------------------------

/// Finds the IMU and sets its output data rate to 416 Hz, so each one-shot
/// read waits on a 2.4 ms sample period instead of the driver's default
/// 80 ms. A rate that will not set (another program streaming the IMU, a
/// driver without the attribute) is said once in `said_odr`'s words and is
/// not fatal: reads go on at whatever rate the device has.
fn open_imu(cfg: &Config, said_odr: &mut String) -> Option<Box<dyn ImuReader + Send>> {
    let imu = match &cfg.imu {
        ImuSource::Off => return None,
        ImuSource::Auto => sysfs::IioImu::discover(Path::new(ROOT)),
        ImuSource::Dir(d) => sysfs::IioImu::open_dir(d),
    }?;
    let failed: Vec<String> = imu
        .set_odr(lsm6ds3::ODR_HZ)
        .into_iter()
        .filter_map(|(dev, r)| r.err().map(|e| format!("{dev}: {e}")))
        .collect();
    let msg = failed.join("; ");
    if !msg.is_empty() && msg != *said_odr {
        eprintln!("telemetryd: cannot set the IMU to {} Hz ({msg}); reading it at its current rate", lsm6ds3::ODR_HZ);
    }
    *said_odr = msg;
    Some(Box::new(imu))
}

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
        Some(FlowSample { present: true, dx: cx as f64 / self.cpm, dy: cy as f64 / self.cpm, squal: r.squal, cpm: self.cpm })
    }
}

fn open_flow(cfg: &Config) -> Option<Box<dyn FlowReader + Send>> {
    let path = cfg.flow_spi.as_ref()?;
    #[cfg(target_os = "linux")]
    {
        let spi = flow_sensor::spi::SpiDev::open_2mhz(path)
            .map_err(|e| eprintln!("telemetryd: flow {path}: {e:?}"))
            .ok()?;
        let dev = flow_sensor::Pmw3901::new(spi)
            .map_err(|e| eprintln!("telemetryd: flow PMW3901 on {path}: {e:?}"))
            .ok()?;
        let mut rc = flow_sensor::RotationConfig::new(cfg.flow_offset.0, cfg.flow_offset.1, cfg.flow_cpm as f32);
        rc.omega_sign = cfg.flow_sign;
        eprintln!("telemetryd: reading the flow sensor on {path} (its counters clear on read: nothing else may read it)");
        Some(Box::new(SpiFlow { dev, comp: flow_sensor::RotationCompensator::new(rc), cpm: cfg.flow_cpm }))
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("telemetryd: flow {path}: needs Linux spidev");
        None
    }
}

/// Reads the IMU (and flow, if configured) and runs telemetryd's own fuser.
/// Without an absolute fix (no AprilTag here) its pose never reports `ok`;
/// it shows what the IMU integrates to, not Ghost's pose.
fn sensor_loop(cfg: Config, latest: Arc<Mutex<Latest>>) {
    const LOST_AFTER: Duration = Duration::from_secs(5);
    const SEARCH_EVERY: Duration = Duration::from_secs(10);

    let mut said_odr = String::new();
    let mut imu = open_imu(&cfg, &mut said_odr);
    let mut imu_since = Instant::now(); // when `imu` was opened
    let mut flow = open_flow(&cfg);
    match &imu {
        Some(_) => eprintln!("telemetryd: IMU found"),
        None if cfg.imu != ImuSource::Off => eprintln!("telemetryd: no IMU in IIO sysfs; looking again every 10 s"),
        None => {}
    }

    let period = Duration::from_secs_f64(1.0 / cfg.imu_hz);
    let mut fuser = PoseFuser::new(MergeParams::default());
    let mut last = Instant::now();
    let mut last_flow = Instant::now();
    let mut pending_dt = 0.0f64; // time the filter has not been advanced by yet
    let mut last_good: Option<Instant> = None;
    let mut last_search = Instant::now();
    let (mut window_start, mut window_n, mut rate_hz) = (Instant::now(), 0u32, 0.0f64);

    loop {
        let t0 = Instant::now();
        pending_dt += t0.duration_since(last).as_secs_f64();
        last = t0;

        if imu.is_none() && cfg.imu != ImuSource::Off && last_search.elapsed() >= SEARCH_EVERY {
            last_search = Instant::now();
            imu = open_imu(&cfg, &mut said_odr);
            imu_since = Instant::now();
            if imu.is_some() {
                eprintln!("telemetryd: IMU found");
            }
        }
        if imu.is_none() && flow.is_none() {
            *lock(&latest) = Latest::default();
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }

        let reading = imu.as_mut().and_then(|r| r.read());
        if let Some(im) = &reading {
            let s = imu_fusion::Sample {
                ang_vel: imu_fusion::Vec3::new(im.gyro[0] as f32, im.gyro[1] as f32, im.gyro[2] as f32),
                lin_acc: imu_fusion::Vec3::new(im.accel[0] as f32, im.accel[1] as f32, im.accel[2] as f32),
            };
            fuser.update(pending_dt, Obs::Imu(s));
            pending_dt = 0.0;
            last_good = Some(Instant::now());
            window_n += 1;
        }
        if window_start.elapsed() >= Duration::from_secs(1) {
            rate_hz = window_n as f64 / window_start.elapsed().as_secs_f64();
            (window_start, window_n) = (Instant::now(), 0);
        }
        // No good read for a while: unplugged, driver unloaded, or another
        // program put the IMU in buffered mode (sysfs reads then fail with
        // EBUSY). Drop it and look again later.
        if imu.is_some() && last_good.map_or(imu_since.elapsed(), |t| t.elapsed()) > LOST_AFTER {
            eprintln!("telemetryd: IMU stopped answering");
            imu = None;
            last_good = None;
            last_search = Instant::now();
        }

        let mut flow_sample = None;
        if let Some(f) = flow.as_mut() {
            let dt = last_flow.elapsed().as_secs_f32();
            last_flow = Instant::now();
            flow_sample = f.read(fuser.velocity().2 as f32, dt);
            if let Some(fs) = &flow_sample {
                fuser.update(pending_dt, Obs::Flow { dx: fs.dx as f32, dy: fs.dy as f32 });
                pending_dt = 0.0;
            }
        }

        let fresh = last_good.is_some_and(|t| t.elapsed() <= Duration::from_secs(1));
        {
            let mut l = lock(&latest);
            let prev = l.imu.take();
            l.imu = if fresh { reading.or(prev) } else { None };
            l.imu_rate_hz = if fresh { rate_hz } else { 0.0 };
            l.fused = fuser.estimate();
            l.vel = fuser.velocity();
            l.flow = flow_sample;
        }

        if let Some(rest) = period.checked_sub(t0.elapsed()) {
            std::thread::sleep(rest);
        }
    }
}

// ---------------------------------------------------------------------------
// CAN (receive only)
// ---------------------------------------------------------------------------

fn can_loop(iface: String, view: Arc<Mutex<Option<CanView>>>, alerts: SyncSender<String>) {
    let mut reported = false;
    loop {
        match CanSocket::open(&iface) {
            Ok(sock) => {
                reported = false;
                eprintln!("telemetryd: watching {iface}");
                if let Err(e) = watch_can(&sock, &view, &alerts) {
                    eprintln!("telemetryd: {iface}: {e}; reopening in 1 s");
                }
            }
            Err(e) if !reported => {
                eprintln!("telemetryd: {iface}: {e}; retrying every second");
                reported = true;
            }
            Err(_) => {}
        }
        *lock(&view) = None;
        // Short: catalyst-can-probe takes the link down and up when it
        // changes mode, which ends the watch; the page should show CAN again
        // within a second, not five.
        std::thread::sleep(Duration::from_secs(1));
    }
}

/// Reads frames with a bounded wait (100 ms: on armv7 this relies on
/// arc-can's fixed `SO_RCVTIMEO`), timestamping them on the monotonic clock
/// so the sniffer's rates and silences are immune to ntpd stepping the
/// wall clock.
fn watch_can(sock: &CanSocket, view: &Mutex<Option<CanView>>, alerts: &SyncSender<String>) -> std::io::Result<()> {
    sock.set_recv_timeout(Duration::from_millis(100))?;
    let start = Instant::now();
    let mono_us = || start.elapsed().as_micros() as u64;
    let mut sniffer = Sniffer::new(SnifferConfig::default());
    let mut last_check = Instant::now();
    let mut last_view = Instant::now() - Duration::from_millis(500).min(start.elapsed());
    let send = |a: &arc_can::Alert| {
        // A full queue drops the alert rather than stall the reader.
        let _ = alerts.try_send(frame::alert_json(now_s(), a).to_json());
    };
    *lock(view) = Some(CanView { load: 0.0, rate_hz: 0.0, bits_per_s: 0.0, devices: Vec::new() });
    loop {
        let mut f = CanFrame::new(0, &[]);
        match sock.recv(&mut f) {
            Ok(()) => {
                if let Some(o) = sniffer.observe(&TimedFrame { ts_us: mono_us(), frame: f }) {
                    o.alerts.iter().for_each(send);
                }
            }
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
            Err(e) => return Err(e),
        }
        if last_check.elapsed() >= Duration::from_millis(100) {
            last_check = Instant::now();
            sniffer.check(mono_us()).iter().for_each(send);
        }
        if last_view.elapsed() >= Duration::from_millis(500) {
            last_view = Instant::now();
            let now = mono_us();
            let cfg = sniffer.config();
            let w = cfg.window_us;
            let bus = sniffer.bus();
            *lock(view) = Some(CanView {
                load: bus.load(now, w),
                rate_hz: bus.rate_hz(now, w),
                bits_per_s: bus.bits_per_s(now, w, &cfg.bus),
                devices: sniffer.devices().map(|d| frame::can_device(d, now, w)).collect(),
            });
        }
    }
}

// ---------------------------------------------------------------------------
// HTTP + WebSocket
// ---------------------------------------------------------------------------

struct Ctx {
    hub: Arc<Hub>,
    bench_enabled: bool,
    bench_running: Arc<AtomicBool>,
    neon: bool,
    connections: AtomicUsize,
    max_clients: usize,
}

/// Holds one connection slot until dropped.
struct Slot<'a>(&'a AtomicUsize);
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

fn accept_loop(listener: TcpListener, ctx: Arc<Ctx>) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                // EMFILE and friends: back off instead of spinning.
                eprintln!("telemetryd: accept: {e}");
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let ctx = ctx.clone();
        // Small stacks: the board has 128 MB.
        let spawned = std::thread::Builder::new()
            .name("telemetryd-client".into())
            .stack_size(256 * 1024)
            .spawn(move || serve(stream, &ctx));
        if let Err(e) = spawned {
            eprintln!("telemetryd: spawn: {e}");
        }
    }
}

/// Waits (bounded) for a whole request head without consuming it, so a
/// WebSocket handshake can still read it.
fn peek_head(s: &TcpStream) -> Result<Vec<u8>, Route> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = vec![0u8; http::MAX_HEAD];
    loop {
        let n = s.peek(&mut buf).map_err(|_| Route::BadRequest)?;
        if n == 0 {
            return Err(Route::BadRequest);
        }
        if let Some(end) = http::head_end(&buf[..n]) {
            buf.truncate(end);
            return Ok(buf);
        }
        if n == buf.len() || Instant::now() >= deadline {
            return Err(Route::BadRequest);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn serve(mut stream: TcpStream, ctx: &Ctx) {
    let _ = stream.set_nonblocking(false); // accepted sockets inherit it on some systems
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_nodelay(true);

    if ctx.connections.fetch_add(1, Ordering::Relaxed) >= ctx.max_clients * 2 {
        ctx.connections.fetch_sub(1, Ordering::Relaxed);
        let _ = stream.write_all(&http::busy_response());
        return;
    }
    let _slot = Slot(&ctx.connections);

    let head = match peek_head(&stream) {
        Ok(h) => h,
        Err(r) => {
            let _ = stream.write_all(&http::error_response(r));
            return;
        }
    };
    let route = http::route(&head);
    if route == Route::WebSocket {
        websocket(stream, ctx);
        return;
    }
    // Consume the request before answering: closing a socket with unread
    // input makes Linux send a reset, which can destroy the response.
    let mut sink = vec![0u8; head.len()];
    let _ = stream.read_exact(&mut sink);
    let body = match route {
        Route::Dashboard => http::dashboard_response(),
        r => http::error_response(r),
    };
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn hello(ctx: &Ctx, stream: &TcpStream) -> String {
    let root = Path::new(ROOT);
    Hello::new(HelloInfo {
        os: sysfs::os_version(root),
        hostname: sysfs::hostname(root),
        ip: stream.local_addr().map(|a| a.ip().to_string()).unwrap_or_default(),
        uptime_s: sysfs::uptime_s(root),
        neon: ctx.neon,
        m0_present: telemetryd::m0::read(root, 0.0, now_s() as u64).linked,
        bench_enabled: ctx.bench_enabled,
    })
    .to_json()
}

fn alert_text(source: &str, severity: &str, msg: &str) -> String {
    AlertMessage {
        msg_type: "alert".into(),
        t: now_s(),
        severity: severity.into(),
        source: source.into(),
        msg: msg.into(),
        detail: serde_json::json!({}),
    }
    .to_json()
}

fn websocket(stream: TcpStream, ctx: &Ctx) {
    // Clients only send small commands: refuse anything bigger than 4 KiB
    // (tungstenite's default would buffer up to 64 MiB).
    let wcfg = WebSocketConfig::default().max_message_size(Some(4096)).max_frame_size(Some(4096));
    let Ok(mut ws) = tungstenite::accept_with_config(stream, Some(wcfg)) else { return };
    let hello = hello(ctx, ws.get_ref());
    if ws.send(Message::text(hello)).is_err() {
        return;
    }
    let Some(sub) = ctx.hub.join() else {
        let _ = ws.send(Message::text(alert_text("telemetryd", "error", "too many dashboard clients")));
        let _ = ws.close(None);
        let _ = ws.flush();
        return;
    };
    // Short read timeout: the loop alternates between sending what the hub
    // queued and reading commands. tungstenite keeps partial frames across
    // timeouts.
    let _ = ws.get_ref().set_read_timeout(Some(Duration::from_millis(20)));
    loop {
        loop {
            match sub.rx.try_recv() {
                Ok(m) => {
                    if ws.send(Message::text(m.to_string())).is_err() {
                        return;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return,
            }
        }
        match ws.read() {
            Ok(m @ Message::Text(_)) => {
                if let Some(reply) = m.to_text().ok().and_then(|t| command(t, ctx)) {
                    if ws.send(Message::text(reply)).is_err() {
                        return;
                    }
                }
            }
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

/// Handles a dashboard command; returns a reply for that client only.
fn command(text: &str, ctx: &Ctx) -> Option<String> {
    let cmd = Cmd::parse(text)?;
    let which = cmd.bench_selection()?.to_string();
    if !ctx.bench_enabled {
        return Some(alert_text("bench", "warn", "benchmarks are off on this Arc (TELEMETRYD_BENCH=1 turns them on)"));
    }
    if !benchmark::SELECTIONS.contains(&which.as_str()) {
        return Some(alert_text("bench", "warn", "unknown benchmark selection"));
    }
    if ctx.bench_running.swap(true, Ordering::AcqRel) {
        return Some(alert_text("bench", "info", "a benchmark is already running"));
    }
    let hub = ctx.hub.clone();
    let running = ctx.bench_running.clone();
    let spawned = std::thread::Builder::new().name("telemetryd-bench".into()).spawn(move || {
        /// Clears the flag however the run ends.
        struct Done(Arc<AtomicBool>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        let _done = Done(running);
        hub.broadcast(&alert_text("bench", "info", &format!("benchmark '{which}' started")));
        let results = benchmark::run(&which)
            .into_iter()
            .map(|r| telemetryd::message::BenchResult { name: r.name, value: r.value, unit: r.unit, note: r.note })
            .collect();
        hub.broadcast(&BenchReport { msg_type: "bench".into(), t: now_s(), results }.to_json());
    });
    if spawned.is_err() {
        ctx.bench_running.store(false, Ordering::Release);
        return Some(alert_text("bench", "error", "could not start the benchmark"));
    }
    None
}

// ---------------------------------------------------------------------------
// Main
// ---------------------------------------------------------------------------

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => {}
        Some("-h" | "--help") => {
            print!("{HELP}");
            return;
        }
        Some("--version") => {
            println!("telemetryd {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some(a) => {
            eprintln!("telemetryd: unknown argument {a:?} (configuration is by environment; see --help)");
            std::process::exit(2);
        }
    }
    if let Err(e) = run() {
        eprintln!("telemetryd: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let cfg = Config::from_lookup(|k| std::env::var(k).ok())?;
    let listener = TcpListener::bind((cfg.bind.as_str(), cfg.port)).map_err(|e| format!("bind {}:{}: {e}", cfg.bind, cfg.port))?;
    eprintln!("telemetryd: dashboard on http://{}:{}/", cfg.bind, cfg.port);

    let latest = Arc::new(Mutex::new(Latest::default()));
    let can_view = Arc::new(Mutex::new(None::<CanView>));
    let (alert_tx, alert_rx) = sync_channel::<String>(256);

    {
        let (cfg, latest) = (cfg.clone(), latest.clone());
        std::thread::Builder::new().name("telemetryd-sensors".into()).spawn(move || sensor_loop(cfg, latest)).map_err(|e| e.to_string())?;
    }
    if let Some(iface) = cfg.can.clone() {
        let (view, tx) = (can_view.clone(), alert_tx.clone());
        std::thread::Builder::new().name("telemetryd-can".into()).spawn(move || can_loop(iface, view, tx)).map_err(|e| e.to_string())?;
    }

    let ctx = Arc::new(Ctx {
        // Up to 32 messages (about three seconds of snapshots) per client.
        hub: Hub::new(cfg.max_clients, 32),
        bench_enabled: cfg.bench,
        bench_running: Arc::new(AtomicBool::new(false)),
        neon: sysfs::cpu_has_neon(Path::new(ROOT)),
        connections: AtomicUsize::new(0),
        max_clients: cfg.max_clients,
    });
    {
        let ctx = ctx.clone();
        std::thread::Builder::new().name("telemetryd-accept".into()).spawn(move || accept_loop(listener, ctx)).map_err(|e| e.to_string())?;
    }
    publish_loop(&ctx.hub, &latest, &can_view, &alert_rx, alert_tx);
    Ok(())
}

/// Over-temperature alert with hysteresis: raised once above `HOT_C`,
/// cleared once below `COOL_C`, instead of once a second while hot.
struct Thermal {
    hot: bool,
}

const HOT_C: f64 = 85.0;
const COOL_C: f64 = 80.0;

impl Thermal {
    fn update(&mut self, temp_c: f64) -> Option<(&'static str, String)> {
        if !temp_c.is_finite() {
            return None;
        }
        if !self.hot && temp_c > HOT_C {
            self.hot = true;
            return Some(("warn", format!("SoC temperature {temp_c:.1} °C (above {HOT_C} °C)")));
        }
        if self.hot && temp_c < COOL_C {
            self.hot = false;
            return Some(("info", format!("SoC temperature back to {temp_c:.1} °C")));
        }
        None
    }
}

fn publish_loop(
    hub: &Hub,
    latest: &Mutex<Latest>,
    can_view: &Mutex<Option<CanView>>,
    alerts: &Receiver<String>,
    _keep_alerts_open: SyncSender<String>,
) {
    let mut sys = sysfs::ProcSystem::new(Path::new(ROOT));
    let mut thermal = Thermal { hot: false };
    let mut cur_sys = sys.read();
    let start = Instant::now();
    let (mut next_snap, mut next_can, mut next_ping, mut next_sys) = (start, start, start, start + Duration::from_secs(1));

    loop {
        let now = Instant::now();
        while let Ok(a) = alerts.try_recv() {
            hub.broadcast(&a);
        }
        if now >= next_sys {
            next_sys += Duration::from_secs(1);
            cur_sys = sys.read();
            if let Some((sev, msg)) = thermal.update(cur_sys.temp_c) {
                hub.broadcast(&frame::sys_alert_json(now_s(), sev, msg));
            }
            let t = now_s();
            hub.broadcast(&telemetryd::m0::read(Path::new(ROOT), t, t as u64).to_json());
        }
        if now >= next_snap {
            next_snap += Duration::from_millis(100);
            let l = lock(latest).clone();
            let c = lock(can_view).clone();
            hub.broadcast(&build_snapshot(now_s(), &l, c.as_ref(), &cur_sys));
        }
        if now >= next_can {
            next_can += Duration::from_millis(500);
            if let Some(c) = lock(can_view).clone() {
                hub.broadcast(&frame::can_report_from_numbers(now_s(), c.load, c.rate_hz, c.bits_per_s, c.devices));
            }
        }
        if now >= next_ping {
            next_ping += Duration::from_secs(1);
            hub.broadcast(&telemetryd::message::ping_json(now_s()));
        }
        // After a stall (suspend, a long lock), do not burst to catch up.
        for next in [&mut next_snap, &mut next_can, &mut next_ping, &mut next_sys] {
            if *next + Duration::from_secs(2) < now {
                *next = now;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn cfg(pairs: &[(&str, &str)]) -> Result<Config, String> {
        let m: HashMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Config::from_lookup(|k| m.get(k).cloned())
    }

    #[test]
    fn defaults_are_safe() {
        let c = cfg(&[]).unwrap();
        assert_eq!(c.port, 5805);
        assert_eq!(c.bind, "0.0.0.0");
        assert_eq!(c.can, None);
        assert_eq!(c.flow_spi, None, "flow is never read unless asked: its counters clear on read");
        assert!(!c.bench, "benchmarks are off unless asked");
        assert_eq!(c.imu, ImuSource::Auto);
        assert_eq!(c.max_clients, 4);
    }

    #[test]
    fn config_values_and_errors() {
        let c = cfg(&[
            ("TELEMETRYD_PORT", "8081"),
            ("TELEMETRYD_CAN", "can0"),
            ("TELEMETRYD_IMU", "off"),
            ("TELEMETRYD_FLOW_OFFSET", " 0.1, -0.2 "),
            ("TELEMETRYD_FLOW_SIGN", "-1"),
            ("TELEMETRYD_BENCH", "1"),
            ("TELEMETRYD_MAX_CLIENTS", "1000"),
        ])
        .unwrap();
        assert_eq!((c.port, c.can.as_deref(), c.imu.clone()), (8081, Some("can0"), ImuSource::Off));
        assert_eq!((c.flow_offset, c.flow_sign, c.bench, c.max_clients), ((0.1, -0.2), -1.0, true, 32));
        assert!(cfg(&[("TELEMETRYD_PORT", "99999")]).is_err());
        assert!(cfg(&[("TELEMETRYD_IMU_HZ", "0")]).is_err());
        assert!(cfg(&[("TELEMETRYD_FLOW_OFFSET", "1")]).is_err());
        assert!(cfg(&[("TELEMETRYD_FLOW_CPM", "-5")]).is_err());
        assert!(cfg(&[("TELEMETRYD_BENCH", "maybe")]).is_err());
        assert_eq!(cfg(&[("TELEMETRYD_CAN", "  ")]).unwrap().can, None, "blank means unset");
        assert_eq!(cfg(&[("TELEMETRYD_IMU", "/sys/bus/iio/devices/iio:device0")]).unwrap().imu,
            ImuSource::Dir("/sys/bus/iio/devices/iio:device0".into()));
    }

    #[test]
    fn thermal_alert_has_hysteresis() {
        let mut t = Thermal { hot: false };
        assert!(t.update(84.0).is_none());
        assert_eq!(t.update(86.0).unwrap().0, "warn");
        assert!(t.update(90.0).is_none(), "not again while still hot");
        assert!(t.update(82.0).is_none(), "between the thresholds: no change");
        assert_eq!(t.update(79.0).unwrap().0, "info");
        assert!(t.update(f64::NAN).is_none());
    }

    #[test]
    fn snapshot_without_sources_says_absent() {
        let sys = SystemStats { cpu_pct: f64::NAN, mem_pct: 10.0, temp_c: 40.0, load1: 0.1 };
        let v: serde_json::Value = serde_json::from_str(&build_snapshot(1.0, &Latest::default(), None, &sys)).unwrap();
        assert_eq!(v["imu"]["present"], false);
        assert_eq!(v["can"]["present"], false);
        assert_eq!(v["pose"]["ok"], false);
        assert!(v["sys"]["cpu_pct"].is_null());
    }

    fn ctx(bench: bool) -> Ctx {
        Ctx {
            hub: Hub::new(2, 4),
            bench_enabled: bench,
            bench_running: Arc::new(AtomicBool::new(false)),
            neon: false,
            connections: AtomicUsize::new(0),
            max_clients: 2,
        }
    }

    #[test]
    fn bench_commands_are_gated() {
        let off = ctx(false);
        let r = command(r#"{"type":"cmd","op":"start_bench"}"#, &off).unwrap();
        assert!(r.contains("benchmarks are off"), "{r}");
        assert!(!off.bench_running.load(Ordering::Acquire));

        let on = ctx(true);
        let r = command(r#"{"type":"cmd","op":"bench","which":"rm -rf"}"#, &on).unwrap();
        assert!(r.contains("unknown benchmark"), "{r}");
        on.bench_running.store(true, Ordering::Release);
        let r = command(r#"{"type":"cmd","op":"bench","which":"fusion"}"#, &on).unwrap();
        assert!(r.contains("already running"), "{r}");
        assert!(command(r#"{"type":"cmd","op":"view"}"#, &on).is_none());
        assert!(command("garbage", &on).is_none());
    }

    #[test]
    fn a_bench_run_reports_to_the_hub_and_clears_the_flag() {
        let on = ctx(true);
        let sub = on.hub.join().unwrap();
        assert!(command(r#"{"type":"cmd","op":"bench","which":"fusion"}"#, &on).is_none());
        let deadline = Instant::now() + Duration::from_secs(60);
        let mut got_bench = false;
        while Instant::now() < deadline && !got_bench {
            if let Ok(m) = sub.rx.recv_timeout(Duration::from_millis(100)) {
                let v: serde_json::Value = serde_json::from_str(&m).unwrap();
                if v["type"] == "bench" {
                    assert_eq!(v["results"][0]["name"], "fusion_latency");
                    got_bench = true;
                }
            }
        }
        assert!(got_bench);
        let deadline = Instant::now() + Duration::from_secs(5);
        while on.bench_running.load(Ordering::Acquire) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!on.bench_running.load(Ordering::Acquire));
    }

    /// A real socket round trip: the page over HTTP, then the WebSocket's
    /// hello and a broadcast snapshot.
    #[test]
    fn serves_the_page_and_the_feed_on_one_port() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let c = Arc::new(ctx(false));
        {
            let c = c.clone();
            std::thread::spawn(move || accept_loop(listener, c));
        }

        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut page = Vec::new();
        s.read_to_end(&mut page).unwrap();
        let page = String::from_utf8(page).unwrap();
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{}", &page[..page.len().min(200)]);
        assert!(page.contains("<!DOCTYPE html>"));

        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(b"POST / HTTP/1.1\r\nContent-Length: 0\r\n\r\n").unwrap();
        let mut resp = String::new();
        s.read_to_string(&mut resp).unwrap();
        assert!(resp.starts_with("HTTP/1.1 405"), "{resp}");

        let s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (mut ws, _) = tungstenite::client(format!("ws://{addr}/ws"), s).unwrap();
        let hello: serde_json::Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["ip"], "127.0.0.1");
        assert_eq!(hello["bench_enabled"], false);
        // Wait until the session has joined the hub, then broadcast.
        let deadline = Instant::now() + Duration::from_secs(5);
        while c.hub.clients() == 0 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        c.hub.broadcast(r#"{"type":"ping","t":1}"#);
        let m: serde_json::Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(m["type"], "ping");
        // A command gets its reply on this connection only.
        ws.send(Message::text(r#"{"type":"cmd","op":"start_bench"}"#)).unwrap();
        let m: serde_json::Value = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!((m["type"].as_str(), m["source"].as_str()), (Some("alert"), Some("bench")));
        // An oversized frame closes the session instead of being buffered.
        let _ = ws.send(Message::text("x".repeat(10_000)));
        let mut closed = false;
        for _ in 0..10 {
            match ws.read() {
                Err(_) | Ok(Message::Close(_)) => {
                    closed = true;
                    break;
                }
                Ok(_) => {}
            }
        }
        assert!(closed);
    }
}
