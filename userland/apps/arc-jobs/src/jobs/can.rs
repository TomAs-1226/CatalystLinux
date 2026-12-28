//! The service's CAN listener and `can.health`.
//!
//! One thread reads the bus (receive only: this service never sends a CAN
//! frame) into arc-can's sniffer for the per-device table, and hands every
//! frame to the black-box recorder while it records.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use arc_can::busmode::BusState;
use arc_can::sniff::{wall_clock_us, BusTiming, SnifferConfig};
use arc_can::{device_type, manufacturer, CanFrame, Sniffer, TimedFrame};
use serde_json::{json, Value};

use super::log::Recorder;
use crate::request::round;

struct State {
    sniffer: Sniffer,
    timing: BusTiming,
    /// Why the listener has no socket, when it has none.
    error: Option<String>,
    listening: bool,
}

/// The listener's shared state.
pub struct CanMonitor {
    iface: String,
    /// Root of /sys and /run (`/` on the board).
    root: PathBuf,
    state: Mutex<State>,
}

fn sniffer(timing: BusTiming) -> Sniffer {
    Sniffer::new(SnifferConfig { bus: timing, ..SnifferConfig::default() })
}

impl CanMonitor {
    /// A monitor for `iface` (`can0`), or for none when `iface` is empty.
    pub fn new(iface: &str, root: impl Into<PathBuf>) -> Arc<CanMonitor> {
        let root = root.into();
        let timing = bus_state(&root).and_then(|s| s.mode).map_or_else(BusTiming::default, |m| BusTiming::of_mode(&m));
        Arc::new(CanMonitor {
            iface: iface.to_string(),
            root,
            state: Mutex::new(State {
                sniffer: sniffer(timing),
                timing,
                error: if iface.is_empty() { Some("no CAN interface is set (--can none)".into()) } else { None },
                listening: false,
            }),
        })
    }

    pub fn iface(&self) -> &str {
        &self.iface
    }

    /// Take one frame (the listener; tests feed frames here).
    pub fn observe(&self, t: &TimedFrame) {
        self.state.lock().unwrap().sniffer.observe(t);
    }

    /// Start the listener thread. It reopens the socket when the interface
    /// goes away and comes back, and follows a change of bus mode.
    pub fn start(self: &Arc<Self>, recorder: Arc<Recorder>) {
        if self.iface.is_empty() {
            return;
        }
        let me = self.clone();
        thread::Builder::new()
            .name("can-listen".into())
            .spawn(move || loop {
                let why = me.listen(&recorder);
                {
                    let mut st = me.state.lock().unwrap();
                    st.listening = false;
                    st.error = Some(why);
                }
                thread::sleep(Duration::from_secs(2));
            })
            .expect("spawn the CAN listener");
    }

    /// Listen until the socket fails; returns why.
    fn listen(&self, recorder: &Recorder) -> String {
        let sock = match arc_can::CanSocket::open(&self.iface) {
            Ok(s) => s,
            Err(e) => return format!("cannot open {}: {e}", self.iface),
        };
        if let Err(e) = sock.set_recv_timeout(Duration::from_millis(200)) {
            return format!("{}: {e}", self.iface);
        }
        {
            let mut st = self.state.lock().unwrap();
            st.listening = true;
            st.error = None;
        }
        let mut frame = CanFrame::new(0, &[]);
        let mut last_mode_check = Instant::now();
        loop {
            match sock.recv(&mut frame) {
                Ok(()) => {
                    let t = TimedFrame { ts_us: wall_clock_us(), frame };
                    self.observe(&t);
                    recorder.can_frame(t.ts_us, &self.iface, &frame);
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
                Err(e) => return format!("{}: {e}", self.iface),
            }
            if last_mode_check.elapsed() > Duration::from_secs(5) {
                last_mode_check = Instant::now();
                self.follow_mode();
            }
        }
    }

    /// A new bus mode (the prober settled on another rate) starts the
    /// statistics afresh at the new timing.
    fn follow_mode(&self) {
        let Some(timing) = bus_state(&self.root).and_then(|s| s.mode).map(|m| BusTiming::of_mode(&m)) else {
            return;
        };
        let mut st = self.state.lock().unwrap();
        if st.timing != timing {
            st.timing = timing;
            st.sniffer = sniffer(timing);
        }
    }

    /// Whether the interface is up, from /sys/class/net/<iface>/operstate
    /// (`None` when there is no such interface).
    fn link_up(&self) -> Option<bool> {
        let s = fs::read_to_string(self.root.join(format!("sys/class/net/{}/operstate", self.iface))).ok()?;
        // CAN links report "up", or "unknown" on some drivers while running.
        Some(matches!(s.trim(), "up" | "unknown"))
    }

    /// `can.health` as of `now_us` (µs since the Unix epoch).
    pub fn health(&self, now_us: u64) -> Result<Value, String> {
        if self.iface.is_empty() {
            return Err("CAN is off in this service (--can none)".into());
        }
        match self.link_up() {
            None => return Err(format!("there is no {}", self.iface)),
            Some(false) => return Err(format!("{} is down", self.iface)),
            Some(true) => {}
        }
        let mut st = self.state.lock().unwrap();
        if !st.listening {
            if let Some(e) = &st.error {
                return Err(format!("not listening: {e}"));
            }
        }
        st.sniffer.check(now_us);
        let window = st.sniffer.config().window_us;
        let devices: Vec<Value> = st
            .sniffer
            .devices()
            .map(|d| {
                json!({
                    "id": d.key.to_string(),
                    "type": device_type::name(d.key.device_type),
                    "type_id": d.key.device_type,
                    "manufacturer": manufacturer::name(d.key.manufacturer),
                    "manufacturer_id": d.key.manufacturer,
                    "number": d.key.device_number,
                    "fps": round(d.rate_hz(now_us, window), 1),
                    "frames": d.frames,
                    "last_seen_s": round(now_us.saturating_sub(d.last_seen_us) as f64 / 1e6, 3),
                    "silent": d.silent,
                    "duplicate": d.duplicate(),
                })
            })
            .collect();
        let bus = st.sniffer.bus();
        let mode = bus_state(&self.root);
        let hb = st.sniffer.last_heartbeat();
        Ok(json!({
            "iface": self.iface,
            "mode": match mode.and_then(|m| m.mode) {
                Some(m) if m.is_fd() => "fd",
                Some(_) => "classic",
                None => "unknown",
            },
            "bitrate": mode.and_then(|m| m.mode).map(|m| m.bitrate()),
            "dbitrate": mode.and_then(|m| m.mode).and_then(|m| m.dbitrate()),
            "listen_only": mode.map(|m| m.listen_only),
            "phase": mode.map(|m| m.phase.name()),
            "bus_load": round(bus.load(now_us, window), 4),
            "frames_per_s": round(bus.rate_hz(now_us, window), 1),
            "frames": bus.frames,
            "fd_frames": bus.fd_frames,
            "heartbeat": st.sniffer.heartbeat_present(now_us),
            "robot": hb.map(|h| json!({
                "enabled": h.heartbeat.enabled,
                "mode": h.heartbeat.mode().name(),
                "red_alliance": h.heartbeat.red_alliance,
            })),
            "devices": devices,
        }))
    }
}

/// What the CAN service wrote to /run/catalyst/can.
fn bus_state(root: &std::path::Path) -> Option<BusState> {
    BusState::parse(&fs::read_to_string(root.join(arc_can::busmode::STATE_PATH.trim_start_matches('/'))).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use arc_can::CanId;

    fn board(operstate: Option<&str>) -> PathBuf {
        let root = std::env::temp_dir().join(format!("arc-jobs-can-{}-{:?}", std::process::id(), thread::current().id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("run/catalyst")).unwrap();
        fs::write(root.join("run/catalyst/can"), "phase=found\nmode=fd\nbitrate=1000000\ndbitrate=5000000\nlisten_only=yes\nsince=10\n").unwrap();
        if let Some(s) = operstate {
            fs::create_dir_all(root.join("sys/class/net/can0")).unwrap();
            fs::write(root.join("sys/class/net/can0/operstate"), s).unwrap();
        }
        root
    }

    fn rev_motor(n: u8) -> u32 {
        CanId::new(device_type::MOTOR_CONTROLLER, manufacturer::REV, 6, 1, n).unwrap().encode()
    }

    #[test]
    fn health_lists_each_device_with_its_rate() {
        let root = board(Some("up\n"));
        let m = CanMonitor::new("can0", &root);
        let t0 = 1_000_000_000u64;
        // Motor 3 at 100 Hz for a second, then motor 5 once, a second ago.
        for i in 0..100 {
            m.observe(&TimedFrame { ts_us: t0 + i * 10_000, frame: CanFrame::new(rev_motor(3), &[1, 2, 3, 4, 5, 6, 7, 8]) });
        }
        m.observe(&TimedFrame { ts_us: t0, frame: CanFrame::new(rev_motor(5), &[0]) });
        // The listener is not running here: health reads what was observed.
        m.state.lock().unwrap().listening = true;
        let h = m.health(t0 + 995_000).unwrap();
        assert_eq!(h["iface"], "can0");
        assert_eq!((h["mode"].as_str(), h["bitrate"].as_u64(), h["dbitrate"].as_u64()), (Some("fd"), Some(1_000_000), Some(5_000_000)));
        assert_eq!(h["listen_only"], true);
        assert_eq!(h["frames"], 101);
        let devs = h["devices"].as_array().unwrap();
        assert_eq!(devs.len(), 2);
        let d3 = devs.iter().find(|d| d["number"] == 3).unwrap();
        assert_eq!(d3["type"], "Motor Controller");
        assert_eq!(d3["type_id"], 2);
        assert_eq!(d3["manufacturer_id"], 5);
        assert!((d3["fps"].as_f64().unwrap() - 100.0).abs() <= 1.0, "{}", d3["fps"]);
        assert_eq!(d3["silent"], false);
        assert!(h["bus_load"].as_f64().unwrap() > 0.0);
        // Two seconds on, motor 5 has gone silent.
        let h = m.health(t0 + 2_500_000).unwrap();
        let d5 = h["devices"].as_array().unwrap().iter().find(|d| d["number"] == 5).unwrap().clone();
        assert_eq!(d5["silent"], true);
        assert_eq!(d5["last_seen_s"], 2.5);
        assert_eq!(h["heartbeat"], false);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_down_or_missing_bus_is_a_clear_error() {
        let root = board(Some("down\n"));
        assert_eq!(CanMonitor::new("can0", &root).health(0).unwrap_err(), "can0 is down");
        let _ = fs::remove_dir_all(&root);
        let root = board(None);
        assert_eq!(CanMonitor::new("can0", &root).health(0).unwrap_err(), "there is no can0");
        let _ = fs::remove_dir_all(&root);
        assert_eq!(CanMonitor::new("", "/").health(0).unwrap_err(), "CAN is off in this service (--can none)");
        let root = board(Some("up"));
        let m = CanMonitor::new("can0", &root);
        m.state.lock().unwrap().error = Some("cannot open can0: busy".into());
        assert_eq!(m.health(0).unwrap_err(), "not listening: cannot open can0: busy");
        let _ = fs::remove_dir_all(root);
    }
}
