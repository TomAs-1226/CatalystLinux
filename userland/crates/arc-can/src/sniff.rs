//! A passive CAN bus monitor: decode every frame into its FRC fields, keep
//! per-device statistics and the bus load, and flag what is worth a look
//! (a device gone silent, two devices sharing an id, the robot controller's
//! heartbeat missing).
//!
//! The sniffer **never transmits**: it only reads frames from a
//! [`FrameSource`]. FRC rules want motor controllers commanded by the robot
//! controller; the Arc only listens, or talks to its own Team Use devices.
//! (A CAN controller in normal mode still ACKs frames; set the interface
//! `listen-only on` with `ip link` if even that is unwanted.)
//!
//! Time is microseconds, from the frame source (a log's own timestamps, or
//! the wall clock for a live socket), so the same log always gives the same
//! numbers.
//!
//! ```no_run
//! # fn main() -> std::io::Result<()> {
//! use arc_can::sniff::{Sniffer, SnifferConfig, Filter};
//! use arc_can::candump::CandumpReader;
//! use arc_can::manufacturer;
//!
//! let log = std::io::BufReader::new(std::fs::File::open("match.log")?);
//! let mut sniffer = Sniffer::new(SnifferConfig::default())
//!     .with_filter(Filter::any().manufacturer(manufacturer::REV));
//! sniffer.run(&mut CandumpReader::new(log), |seen| println!("{}", seen.frame))?;
//! print!("{}", sniffer.table(sniffer.now_us()));
//! # Ok(()) }
//! ```

use std::collections::{BTreeMap, VecDeque};
use std::fmt::{self, Write as _};
use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::heartbeat::{RobotHeartbeat, HEARTBEAT_ID, HEARTBEAT_PERIOD_US};
use crate::id::{device_type, manufacturer, CanId};
use crate::socketcan::{canfd_wire_len, CanFrame, CanSocket, CANFD_BRS, CANFD_ESI};

// ---------------------------------------------------------------------------
// Frame sources
// ---------------------------------------------------------------------------

/// A frame and when it was received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimedFrame {
    /// Microseconds (since the Unix epoch for live and candump sources).
    pub ts_us: u64,
    pub frame: CanFrame,
}

/// Where frames come from: a socket, a candump log, a test's list.
pub trait FrameSource {
    /// The next frame. `Ok(None)` when the source has ended (a log's end);
    /// a live source that timed out returns `WouldBlock`/`TimedOut`.
    fn next_frame(&mut self) -> io::Result<Option<TimedFrame>>;
}

/// The socket only receives here; the timestamp is the wall clock when
/// `recv` returned (not the kernel's receive time), so it carries the
/// scheduling delay of the reading thread.
impl FrameSource for CanSocket {
    fn next_frame(&mut self) -> io::Result<Option<TimedFrame>> {
        let mut frame = CanFrame::new(0, &[]);
        self.recv(&mut frame)?;
        Ok(Some(TimedFrame { ts_us: wall_clock_us(), frame }))
    }
}

/// Any iterator of timed frames is a source (tests, generated traffic).
pub struct IterSource<I>(pub I);

impl<I: Iterator<Item = TimedFrame>> FrameSource for IterSource<I> {
    fn next_frame(&mut self) -> io::Result<Option<TimedFrame>> {
        Ok(self.0.next())
    }
}

/// Microseconds since the Unix epoch, now.
pub fn wall_clock_us() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_micros() as u64).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// One frame, decoded into the FRC fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decoded {
    pub ts_us: u64,
    pub frame: CanFrame,
    pub id: CanId,
    /// CAN FD (payload over 8 bytes, or any FD flag).
    pub fd: bool,
    /// FD bit-rate switch.
    pub brs: bool,
    /// FD error-state indicator: the sender is error-passive.
    pub esi: bool,
    /// Set when the frame is the robot controller's heartbeat.
    pub heartbeat: Option<RobotHeartbeat>,
}

impl Decoded {
    pub fn new(t: &TimedFrame) -> Self {
        let f = t.frame;
        Self {
            ts_us: t.ts_us,
            frame: f,
            id: CanId::decode(f.id),
            fd: f.is_fd(),
            brs: f.flags & CANFD_BRS != 0,
            esi: f.flags & CANFD_ESI != 0,
            heartbeat: RobotHeartbeat::from_frame(&f),
        }
    }

    /// Which device sent it.
    pub fn device(&self) -> DeviceKey {
        DeviceKey::of(self.id)
    }

    pub fn device_type_name(&self) -> &'static str {
        device_type::name(self.id.device_type)
    }

    pub fn manufacturer_name(&self) -> &'static str {
        manufacturer::name(self.id.manufacturer)
    }

    pub fn payload(&self) -> &[u8] {
        &self.frame.data[..(self.frame.len as usize).min(64)]
    }

    /// The frame as a candump log line.
    pub fn candump(&self, iface: &str) -> String {
        crate::candump::format(self.ts_us, iface, &self.frame)
    }
}

impl fmt::Display for Decoded {
    /// One line: time, raw id, type/manufacturer/number, API class.index,
    /// flags, length and payload, and the heartbeat's meaning when it is one.
    ///
    /// `1700000000.123456 0A080400 Miscellaneous/Team Use #0 api 1.0 FD BRS [12] 00 00 C4 41 …`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}.{:06} {:08X} {}/{} #{} api {}.{}",
            self.ts_us / 1_000_000,
            self.ts_us % 1_000_000,
            self.frame.id,
            self.device_type_name(),
            self.manufacturer_name(),
            self.id.device_id,
            self.id.api_class,
            self.id.api_index,
        )?;
        if self.fd {
            f.write_str(" FD")?;
        }
        if self.brs {
            f.write_str(" BRS")?;
        }
        if self.esi {
            f.write_str(" ESI")?;
        }
        write!(f, " [{}]", self.frame.len)?;
        for b in self.payload() {
            write!(f, " {b:02X}")?;
        }
        if let Some(hb) = &self.heartbeat {
            write!(f, "  heartbeat: {hb}")?;
        }
        Ok(())
    }
}

/// A device on the bus: type, manufacturer and device number. Every API a
/// device sends shares these three.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DeviceKey {
    pub device_type: u8,
    pub manufacturer: u8,
    pub device_number: u8,
}

impl DeviceKey {
    pub fn of(id: CanId) -> Self {
        Self { device_type: id.device_type, manufacturer: id.manufacturer, device_number: id.device_id }
    }

    /// The full arbitration id of one of this device's APIs.
    pub fn with_api(self, api_class: u8, api_index: u8) -> u32 {
        CanId {
            device_type: self.device_type,
            manufacturer: self.manufacturer,
            api_class,
            api_index,
            device_id: self.device_number,
        }
        .encode()
    }
}

impl fmt::Display for DeviceKey {
    /// `Motor Controller/REV Robotics #3`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}/{} #{}",
            device_type::name(self.device_type),
            manufacturer::name(self.manufacturer),
            self.device_number
        )
    }
}

// ---------------------------------------------------------------------------
// Filters
// ---------------------------------------------------------------------------

/// Which frames the sniffer reports and keeps device statistics for. Every
/// set field must match. Bus totals, bus load and the heartbeat are counted
/// from every frame, filtered or not: they describe the wire.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Filter {
    pub device_type: Option<u8>,
    pub manufacturer: Option<u8>,
    pub device_number: Option<u8>,
    pub api_class: Option<u8>,
    pub api_index: Option<u8>,
    /// `(id, mask)`: matches when `frame_id & mask == id & mask`.
    pub id_mask: Option<(u32, u32)>,
}

impl Filter {
    /// Everything passes.
    pub fn any() -> Self {
        Self::default()
    }
    pub fn device_type(mut self, v: u8) -> Self {
        self.device_type = Some(v);
        self
    }
    pub fn manufacturer(mut self, v: u8) -> Self {
        self.manufacturer = Some(v);
        self
    }
    pub fn device_number(mut self, v: u8) -> Self {
        self.device_number = Some(v);
        self
    }
    pub fn api_class(mut self, v: u8) -> Self {
        self.api_class = Some(v);
        self
    }
    pub fn api_index(mut self, v: u8) -> Self {
        self.api_index = Some(v);
        self
    }
    pub fn id_mask(mut self, id: u32, mask: u32) -> Self {
        self.id_mask = Some((id, mask));
        self
    }

    /// Read an `ID/MASK` pair in hex (`0A080000/1FFF0000`); a bare `ID`
    /// means every bit must match.
    pub fn parse_id_mask(text: &str) -> Option<(u32, u32)> {
        let hex = |t: &str| {
            let t = t.trim();
            let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
            u32::from_str_radix(t, 16).ok().filter(|v| *v <= 0x1FFF_FFFF)
        };
        match text.split_once('/') {
            Some((id, mask)) => Some((hex(id)?, hex(mask)?)),
            None => Some((hex(text)?, 0x1FFF_FFFF)),
        }
    }

    /// Whether a 29-bit id passes.
    pub fn matches(&self, raw_id: u32) -> bool {
        let id = CanId::decode(raw_id);
        let field = |want: Option<u8>, got: u8| want.is_none() || want == Some(got);
        field(self.device_type, id.device_type)
            && field(self.manufacturer, id.manufacturer)
            && field(self.device_number, id.device_id)
            && field(self.api_class, id.api_class)
            && field(self.api_index, id.api_index)
            && match self.id_mask {
                Some((want, mask)) => raw_id & mask == want & mask,
                None => true,
            }
    }
}

// ---------------------------------------------------------------------------
// Bus timing and load
// ---------------------------------------------------------------------------

/// The bus's bit rates, for turning frames into time on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusTiming {
    /// Arbitration (and classic) bit rate. FRC buses run at 1 Mbit/s.
    pub nominal_bps: u32,
    /// CAN FD data-phase bit rate, used only for frames with BRS set. The
    /// default equals the nominal rate, which over-counts a faster FD bus's
    /// load: set it to the bus's real data rate.
    pub data_bps: u32,
    /// Add the worst-case stuff bits (one per four bits of the stuffed
    /// fields). Off by default, as can-utils' `canbusload` counts.
    pub worst_case_stuffing: bool,
}

impl Default for BusTiming {
    fn default() -> Self {
        Self { nominal_bps: 1_000_000, data_bps: 1_000_000, worst_case_stuffing: false }
    }
}

impl BusTiming {
    /// The frame's bits at the nominal rate and at the data rate (the second
    /// is 0 unless the frame is FD with BRS). Always a 29-bit id frame.
    ///
    /// * Classic: SOF, 11-bit id, SRR, IDE, 18-bit id, RTR, r1, r0, DLC(4),
    ///   data, CRC(15), CRC delimiter, ACK(2), EOF(7), IFS(3) = 67 + 8·n bits.
    /// * FD: arbitration SOF…BRS = 36 bits, then ESI, DLC(4), data, stuff
    ///   count(4), CRC(17 up to 16 bytes, else 21) with its fixed stuff bits,
    ///   CRC delimiter; ACK, EOF and IFS (12 bits) back at the nominal rate.
    ///   Without BRS the whole frame runs at the nominal rate. The payload is
    ///   counted at the length the DLC puts on the wire (13 bytes go out as
    ///   16: see [`canfd_wire_len`]).
    pub fn frame_bits(&self, frame: &CanFrame) -> (u32, u32) {
        if !frame.is_fd() {
            let n = (frame.len as u32).min(8);
            let mut bits = 67 + 8 * n;
            if self.worst_case_stuffing {
                bits += (54 + 8 * n - 1) / 4; // SOF through CRC is stuffed
            }
            return (bits, 0);
        }
        let n = canfd_wire_len(frame.len as usize) as u32;
        let crc: u32 = if n > 16 { 21 } else { 17 };
        let fixed_stuff = (crc + 4).div_ceil(4); // stuff count and CRC carry fixed stuff bits
        let mut arbitration = 36;
        let mut data = 1 + 4 + 8 * n + 4 + crc + fixed_stuff + 1;
        if self.worst_case_stuffing {
            arbitration += (36 - 1) / 4;
            data += (1 + 4 + 8 * n - 1) / 4; // ESI, DLC and data are dynamically stuffed
        }
        let tail = 12;
        if frame.flags & CANFD_BRS != 0 {
            (arbitration + tail, data)
        } else {
            (arbitration + data + tail, 0)
        }
    }

    /// The rates of a bus mode (see [`crate::busmode::CanMode`]): a classic
    /// bus's data rate is its nominal rate.
    pub fn of_mode(mode: &crate::busmode::CanMode) -> Self {
        let nominal = mode.bitrate();
        Self { nominal_bps: nominal, data_bps: mode.dbitrate().unwrap_or(nominal), worst_case_stuffing: false }
    }

    /// Time the frame holds the bus, in nanoseconds.
    pub fn airtime_ns(&self, frame: &CanFrame) -> u64 {
        let (nominal, data) = self.frame_bits(frame);
        let ns = |bits: u32, bps: u32| bits as u64 * 1_000_000_000 / bps.max(1) as u64;
        ns(nominal, self.nominal_bps) + if data > 0 { ns(data, self.data_bps) } else { 0 }
    }
}

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// How the duplicate-id check decides two devices share an id.
///
/// A device sends each of its periodic frames at most once per period, so
/// the same 29-bit id arriving again much sooner suggests a second sender.
/// Two devices at the same period interleave at whatever phase their clocks
/// put them, so a single close pair proves nothing: the id is flagged after
/// `hits` close pairs within one rate window.
///
/// * For an id with a known period (the heartbeat's 20 ms by default; add
///   your own devices' status periods), "close" is under half the period:
///   two robot controllers, or two devices with the same number, show up
///   within a few windows.
/// * For any other id, "close" is under `min_interval_us`, which catches
///   two senders only when they happen to transmit nearly together. This is
///   a hint, not proof: a device that bursts one id (configuration replies,
///   firmware update) also trips it, so Firmware Update and Broadcast ids are
///   never checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DuplicateRule {
    /// `(29-bit id, period µs)` for ids whose sender period is known.
    pub known_periods: Vec<(u32, u64)>,
    /// For other ids: a repeat sooner than this is "close". 0 turns the
    /// generic check off.
    pub min_interval_us: u64,
    /// Close pairs within a window that flag the id.
    pub hits: usize,
}

impl Default for DuplicateRule {
    fn default() -> Self {
        Self { known_periods: vec![(HEARTBEAT_ID, HEARTBEAT_PERIOD_US)], min_interval_us: 400, hits: 3 }
    }
}

impl DuplicateRule {
    fn close_under(&self, raw_id: u32) -> u64 {
        match self.known_periods.iter().find(|(id, _)| *id == raw_id) {
            Some((_, period)) => period / 2,
            None => self.min_interval_us,
        }
    }
}

/// The sniffer's settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnifferConfig {
    pub bus: BusTiming,
    /// The window rates and bus load are averaged over.
    pub window_us: u64,
    /// A device that sent nothing for this long after being seen is silent.
    pub silent_after_us: u64,
    /// The heartbeat is missing after this long without one (5 periods).
    pub heartbeat_timeout_us: u64,
    pub duplicate: DuplicateRule,
}

impl Default for SnifferConfig {
    fn default() -> Self {
        Self {
            bus: BusTiming::default(),
            window_us: 1_000_000,
            silent_after_us: 1_000_000,
            heartbeat_timeout_us: 5 * HEARTBEAT_PERIOD_US,
            duplicate: DuplicateRule::default(),
        }
    }
}

// ---------------------------------------------------------------------------
// Statistics
// ---------------------------------------------------------------------------

/// Counts for one API (one full arbitration id) of a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApiStats {
    pub frames: u64,
    pub last_seen_us: u64,
    /// Whether this id is currently flagged as sent by two devices.
    pub duplicate: bool,
    close: VecDeque<u64>,
}

/// Everything known about one device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceStats {
    pub key: DeviceKey,
    pub frames: u64,
    pub bytes: u64,
    pub first_seen_us: u64,
    pub last_seen_us: u64,
    /// The latest frame, payload included.
    pub last: CanFrame,
    /// Per API, keyed by the 10-bit API id (`class << 4 | index`).
    pub apis: BTreeMap<u16, ApiStats>,
    /// Flagged silent and not heard from since.
    pub silent: bool,
    recent: VecDeque<u64>,
}

impl DeviceStats {
    /// Frames per second over the `window_us` ending at `now_us`.
    pub fn rate_hz(&self, now_us: u64, window_us: u64) -> f64 {
        rate(&self.recent, now_us, window_us)
    }

    pub fn last_payload(&self) -> &[u8] {
        &self.last.data[..(self.last.len as usize).min(64)]
    }

    /// Any of its APIs flagged as duplicated.
    pub fn duplicate(&self) -> bool {
        self.apis.values().any(|a| a.duplicate)
    }
}

fn rate(times: &VecDeque<u64>, now_us: u64, window_us: u64) -> f64 {
    if window_us == 0 {
        return 0.0;
    }
    let from = now_us.saturating_sub(window_us);
    let n = times.iter().rev().take_while(|t| **t > from).filter(|t| **t <= now_us).count();
    n as f64 * 1e6 / window_us as f64
}

fn prune(times: &mut VecDeque<u64>, now_us: u64, window_us: u64) {
    let from = now_us.saturating_sub(window_us);
    while times.front().is_some_and(|t| *t <= from) {
        times.pop_front();
    }
}

/// Totals for the whole bus, every frame counted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BusStats {
    pub frames: u64,
    pub fd_frames: u64,
    /// FD frames whose data phase ran at the data rate (BRS set).
    pub brs_frames: u64,
    pub bytes: u64,
    /// Total time frames held the bus.
    pub airtime_ns: u64,
    /// Frames the filter kept out of the device statistics.
    pub filtered_out: u64,
    pub first_seen_us: Option<u64>,
    pub last_seen_us: Option<u64>,
    recent: VecDeque<(u64, u64)>,
}

impl BusStats {
    /// Frames per second over the window ending at `now_us`.
    pub fn rate_hz(&self, now_us: u64, window_us: u64) -> f64 {
        if window_us == 0 {
            return 0.0;
        }
        let from = now_us.saturating_sub(window_us);
        let n = self.recent.iter().filter(|(t, _)| *t > from && *t <= now_us).count();
        n as f64 * 1e6 / window_us as f64
    }

    /// The fraction of the window the bus was busy (0.0–1.0, can exceed 1
    /// when the bit rates are set lower than the bus's).
    pub fn load(&self, now_us: u64, window_us: u64) -> f64 {
        if window_us == 0 {
            return 0.0;
        }
        let from = now_us.saturating_sub(window_us);
        let busy: u64 = self.recent.iter().filter(|(t, _)| *t > from && *t <= now_us).map(|(_, ns)| ns).sum();
        busy as f64 / (window_us as f64 * 1000.0)
    }

    /// The load as bits per second at the nominal rate (`load × nominal`).
    pub fn bits_per_s(&self, now_us: u64, window_us: u64, timing: &BusTiming) -> f64 {
        self.load(now_us, window_us) * timing.nominal_bps as f64
    }
}

// ---------------------------------------------------------------------------
// Alerts
// ---------------------------------------------------------------------------

/// Something worth flagging. Each is raised once when it starts (and, for
/// silence and the heartbeat, once when it ends).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Alert {
    /// A device sent nothing for longer than `silent_after_us`.
    Silent { device: DeviceKey, last_seen_us: u64 },
    /// A silent device is back.
    Returned { device: DeviceKey, gap_us: u64 },
    /// One id arriving faster than one device sends it: see [`DuplicateRule`].
    DuplicateId { device: DeviceKey, api_class: u8, api_index: u8, id: u32 },
    /// No heartbeat within `heartbeat_timeout_us`; `last_seen_us` is `None`
    /// when there has never been one.
    HeartbeatLost { last_seen_us: Option<u64> },
    /// The heartbeat appeared (first time, or after being lost).
    HeartbeatFound(RobotHeartbeat),
    /// Enabled, mode or alliance changed.
    RobotChanged { from: RobotHeartbeat, to: RobotHeartbeat },
}

impl fmt::Display for Alert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Alert::Silent { device, last_seen_us } => {
                write!(f, "{device} went silent (last frame at {})", seconds(*last_seen_us))
            }
            Alert::Returned { device, gap_us } => {
                write!(f, "{device} is back after {} ms", gap_us / 1000)
            }
            Alert::DuplicateId { device, api_class, api_index, id } => write!(
                f,
                "{device} api {api_class}.{api_index} ({id:08X}) arrives faster than one device sends it: two devices with one id?"
            ),
            Alert::HeartbeatLost { last_seen_us: Some(t) } => {
                write!(f, "robot controller heartbeat lost (last at {})", seconds(*t))
            }
            Alert::HeartbeatLost { last_seen_us: None } => f.write_str("no robot controller heartbeat on the bus"),
            Alert::HeartbeatFound(hb) => write!(f, "robot controller heartbeat: {hb}"),
            Alert::RobotChanged { from, to } => write!(f, "robot: {from} -> {to}"),
        }
    }
}

fn seconds(us: u64) -> String {
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// What [`Sniffer::observe`] returns for a frame that passed the filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Observed {
    pub frame: Decoded,
    /// Alerts this frame raised.
    pub alerts: Vec<Alert>,
}

// ---------------------------------------------------------------------------
// The sniffer
// ---------------------------------------------------------------------------

/// The robot controller's heartbeat as last seen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeartbeatSeen {
    pub at_us: u64,
    pub heartbeat: RobotHeartbeat,
}

/// The passive bus monitor. Feed it frames with [`observe`](Self::observe)
/// (or [`run`](Self::run) a whole source), and call [`check`](Self::check)
/// with the time now and then to find silences that no frame announces.
#[derive(Debug, Clone)]
pub struct Sniffer {
    config: SnifferConfig,
    filter: Filter,
    devices: BTreeMap<DeviceKey, DeviceStats>,
    bus: BusStats,
    heartbeat: Option<HeartbeatSeen>,
    heartbeat_present: bool,
    no_heartbeat_reported: bool,
    now_us: u64,
}

impl Sniffer {
    pub fn new(config: SnifferConfig) -> Self {
        Self {
            config,
            filter: Filter::any(),
            devices: BTreeMap::new(),
            bus: BusStats::default(),
            heartbeat: None,
            heartbeat_present: false,
            no_heartbeat_reported: false,
            now_us: 0,
        }
    }

    pub fn with_filter(mut self, filter: Filter) -> Self {
        self.filter = filter;
        self
    }

    pub fn config(&self) -> &SnifferConfig {
        &self.config
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// The latest time seen, from a frame or [`check`](Self::check).
    pub fn now_us(&self) -> u64 {
        self.now_us
    }

    /// Take in one frame. Returns the decoded frame and the alerts it raised
    /// when it passes the filter; `None` when the filter keeps it out (it
    /// still counts toward the bus totals and the heartbeat).
    pub fn observe(&mut self, t: &TimedFrame) -> Option<Observed> {
        let ts = t.ts_us;
        self.now_us = self.now_us.max(ts);
        let window = self.config.window_us;
        let decoded = Decoded::new(t);
        let mut alerts = Vec::new();

        // The wire: every frame.
        let air = self.config.bus.airtime_ns(&t.frame);
        let bus = &mut self.bus;
        bus.frames += 1;
        bus.fd_frames += decoded.fd as u64;
        bus.brs_frames += (decoded.fd && decoded.brs) as u64;
        bus.bytes += t.frame.len as u64;
        bus.airtime_ns += air;
        bus.first_seen_us.get_or_insert(ts);
        bus.last_seen_us = Some(bus.last_seen_us.map_or(ts, |l| l.max(ts)));
        bus.recent.push_back((ts, air));
        let from = self.now_us.saturating_sub(window);
        while bus.recent.front().is_some_and(|(t, _)| *t <= from) {
            bus.recent.pop_front();
        }

        // The heartbeat: every frame too.
        if let Some(hb) = decoded.heartbeat {
            match self.heartbeat {
                Some(prev) if self.heartbeat_present => {
                    let p = prev.heartbeat;
                    if (p.enabled, p.mode(), p.red_alliance) != (hb.enabled, hb.mode(), hb.red_alliance) {
                        alerts.push(Alert::RobotChanged { from: p, to: hb });
                    }
                }
                _ => alerts.push(Alert::HeartbeatFound(hb)),
            }
            self.heartbeat = Some(HeartbeatSeen { at_us: ts, heartbeat: hb });
            self.heartbeat_present = true;
        }

        if !self.filter.matches(t.frame.id) {
            self.bus.filtered_out += 1;
            return None;
        }

        let key = decoded.device();
        let dev = self.devices.entry(key).or_insert_with(|| DeviceStats {
            key,
            frames: 0,
            bytes: 0,
            first_seen_us: ts,
            last_seen_us: ts,
            last: t.frame,
            apis: BTreeMap::new(),
            silent: false,
            recent: VecDeque::new(),
        });
        if dev.silent {
            dev.silent = false;
            alerts.push(Alert::Returned { device: key, gap_us: ts.saturating_sub(dev.last_seen_us) });
        }
        dev.frames += 1;
        dev.bytes += t.frame.len as u64;
        dev.last_seen_us = dev.last_seen_us.max(ts);
        dev.last = t.frame;
        dev.recent.push_back(ts);
        prune(&mut dev.recent, self.now_us, window);

        // Duplicate check on this exact id.
        let check_dup = !matches!(key.device_type, device_type::BROADCAST | device_type::FIRMWARE_UPDATE)
            && key.manufacturer != manufacturer::BROADCAST;
        let close_under = self.config.duplicate.close_under(t.frame.id);
        let hits = self.config.duplicate.hits.max(1);
        let api = dev.apis.entry(decoded.id.api_id()).or_insert(ApiStats {
            frames: 0,
            last_seen_us: ts,
            duplicate: false,
            close: VecDeque::new(),
        });
        if check_dup && api.frames > 0 && close_under > 0 && ts.saturating_sub(api.last_seen_us) < close_under {
            api.close.push_back(ts);
        }
        prune(&mut api.close, self.now_us, window);
        if api.close.is_empty() {
            api.duplicate = false;
        } else if api.close.len() >= hits && !api.duplicate {
            api.duplicate = true;
            alerts.push(Alert::DuplicateId {
                device: key,
                api_class: decoded.id.api_class,
                api_index: decoded.id.api_index,
                id: t.frame.id,
            });
        }
        api.frames += 1;
        api.last_seen_us = api.last_seen_us.max(ts);

        Some(Observed { frame: decoded, alerts })
    }

    /// Look for what no frame announces: devices gone silent and the
    /// heartbeat missing, as of `now_us` (which only moves time forward).
    pub fn check(&mut self, now_us: u64) -> Vec<Alert> {
        self.now_us = self.now_us.max(now_us);
        let now = self.now_us;
        let mut alerts = Vec::new();
        for dev in self.devices.values_mut() {
            prune(&mut dev.recent, now, self.config.window_us);
            for api in dev.apis.values_mut() {
                prune(&mut api.close, now, self.config.window_us);
                if api.close.is_empty() {
                    api.duplicate = false;
                }
            }
            if !dev.silent && now.saturating_sub(dev.last_seen_us) > self.config.silent_after_us {
                dev.silent = true;
                alerts.push(Alert::Silent { device: dev.key, last_seen_us: dev.last_seen_us });
            }
        }
        let from = now.saturating_sub(self.config.window_us);
        while self.bus.recent.front().is_some_and(|(t, _)| *t <= from) {
            self.bus.recent.pop_front();
        }
        match self.heartbeat {
            Some(seen) if self.heartbeat_present => {
                if now.saturating_sub(seen.at_us) > self.config.heartbeat_timeout_us {
                    self.heartbeat_present = false;
                    alerts.push(Alert::HeartbeatLost { last_seen_us: Some(seen.at_us) });
                }
            }
            None if !self.no_heartbeat_reported => {
                // Only once the bus has been watched for a timeout's worth.
                if let Some(first) = self.bus.first_seen_us {
                    if now.saturating_sub(first) > self.config.heartbeat_timeout_us {
                        self.no_heartbeat_reported = true;
                        alerts.push(Alert::HeartbeatLost { last_seen_us: None });
                    }
                }
            }
            _ => {}
        }
        alerts
    }

    /// Read `source` to its end, calling `each` for every frame that passes
    /// the filter (and for a filtered-out frame whose time revealed a silence,
    /// so no alert is lost), checking for silences as time moves on. Errors
    /// from the source end the run.
    pub fn run<S: FrameSource + ?Sized>(
        &mut self,
        source: &mut S,
        mut each: impl FnMut(&Observed),
    ) -> io::Result<()> {
        while let Some(t) = source.next_frame()? {
            let silence = self.check(t.ts_us);
            if let Some(mut seen) = self.observe(&t) {
                seen.alerts.splice(0..0, silence);
                each(&seen);
            } else if !silence.is_empty() {
                each(&Observed { frame: Decoded::new(&t), alerts: silence });
            }
        }
        Ok(())
    }

    /// Every device seen (that passed the filter), in id order.
    pub fn devices(&self) -> impl Iterator<Item = &DeviceStats> {
        self.devices.values()
    }

    pub fn device(&self, key: DeviceKey) -> Option<&DeviceStats> {
        self.devices.get(&key)
    }

    pub fn bus(&self) -> &BusStats {
        &self.bus
    }

    /// The latest heartbeat, whether or not it is still current.
    pub fn last_heartbeat(&self) -> Option<HeartbeatSeen> {
        self.heartbeat
    }

    /// Whether a heartbeat arrived within the timeout before `now_us`.
    pub fn heartbeat_present(&self, now_us: u64) -> bool {
        self.heartbeat.is_some_and(|s| now_us.saturating_sub(s.at_us) <= self.config.heartbeat_timeout_us)
    }

    /// A refreshing per-device table, plus a bus line, as of `now_us`.
    pub fn table(&self, now_us: u64) -> String {
        let w = self.config.window_us;
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{:<44} {:>8} {:>8} {:>8} {:>5}  {:<24} flags",
            "device", "frames", "rate/s", "ago ms", "apis", "last payload"
        );
        for d in self.devices.values() {
            let mut payload: String = d.last_payload().iter().take(8).map(|b| format!("{b:02X}")).collect();
            if d.last.len > 8 {
                payload.push('…');
            }
            let mut flags = String::new();
            if d.silent {
                flags.push_str("SILENT ");
            }
            if d.duplicate() {
                flags.push_str("DUP-ID ");
            }
            let _ = writeln!(
                out,
                "{:<44} {:>8} {:>8.1} {:>8} {:>5}  {:<24} {}",
                d.key.to_string(),
                d.frames,
                d.rate_hz(now_us, w),
                now_us.saturating_sub(d.last_seen_us) / 1000,
                d.apis.len(),
                payload,
                flags.trim_end()
            );
        }
        let timing = &self.config.bus;
        let rates = if timing.data_bps != timing.nominal_bps {
            format!("{}/{} kbit/s", timing.nominal_bps / 1000, timing.data_bps / 1000)
        } else {
            format!("{} kbit/s", timing.nominal_bps / 1000)
        };
        let _ = writeln!(
            out,
            "bus: {} frames ({} FD, {} BRS, {} filtered), {:.0} frames/s, load {:.1}% ({:.0} kbit/s at {rates})",
            self.bus.frames,
            self.bus.fd_frames,
            self.bus.brs_frames,
            self.bus.filtered_out,
            self.bus.rate_hz(now_us, w),
            100.0 * self.bus.load(now_us, w),
            self.bus.bits_per_s(now_us, w, timing) / 1000.0,
        );
        match self.heartbeat {
            Some(s) if self.heartbeat_present(now_us) => {
                let _ = writeln!(out, "robot controller: {}", s.heartbeat);
            }
            Some(s) => {
                let _ = writeln!(out, "robot controller: heartbeat LOST (last at {})", seconds(s.at_us));
            }
            None => {
                let _ = writeln!(out, "robot controller: no heartbeat seen");
            }
        }
        out
    }
}

/// The FRC field names of an id, for a heading or a log: `Motor Controller/REV Robotics #3 api 6.1`.
pub fn describe(raw_id: u32) -> String {
    let id = CanId::decode(raw_id);
    format!("{} api {}.{}", DeviceKey::of(id), id.api_class, id.api_index)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::candump::{self, CandumpReader};
    use crate::heartbeat::RobotHeartbeat;
    use crate::socketcan::CANFD_FDF;

    const REV_MOTOR_3_STATUS: u32 = 0x0205_1803; // motor / REV / api 6.0 / #3

    fn at(ts_us: u64, id: u32, data: &[u8]) -> TimedFrame {
        TimedFrame { ts_us, frame: CanFrame::new(id, data) }
    }

    fn feed(s: &mut Sniffer, frames: &[TimedFrame]) -> Vec<Alert> {
        let mut alerts = Vec::new();
        s.run(&mut IterSource(frames.iter().copied()), |o| alerts.extend(o.alerts.iter().cloned())).unwrap();
        alerts
    }

    #[test]
    fn decodes_the_frc_fields_and_names() {
        let d = Decoded::new(&at(1_500_000, REV_MOTOR_3_STATUS, &[0xDE, 0xAD]));
        assert_eq!(d.device(), DeviceKey { device_type: 2, manufacturer: 5, device_number: 3 });
        assert_eq!((d.id.api_class, d.id.api_index), (6, 0));
        assert_eq!(d.device_type_name(), "Motor Controller");
        assert_eq!(d.manufacturer_name(), "REV Robotics");
        assert!(!d.fd && !d.brs && d.heartbeat.is_none());
        assert_eq!(d.to_string(), "1.500000 02051803 Motor Controller/REV Robotics #3 api 6.0 [2] DE AD");
        assert_eq!(d.candump("can0"), "(1.500000) can0 02051803#DEAD");
        assert_eq!(describe(REV_MOTOR_3_STATUS), "Motor Controller/REV Robotics #3 api 6.0");

        let mut fd = CanFrame::new(0x0A08_0400, &[0; 12]);
        fd.flags = CANFD_BRS | CANFD_ESI;
        let d = Decoded::new(&TimedFrame { ts_us: 0, frame: fd });
        assert!(d.fd && d.brs && d.esi);
        assert!(d.to_string().contains("Miscellaneous/Team Use #0 api 1.0 FD BRS ESI [12]"));

        let hb = RobotHeartbeat { enabled: true, red_alliance: true, ..Default::default() };
        let d = Decoded::new(&TimedFrame { ts_us: 0, frame: hb.frame() });
        assert_eq!(d.heartbeat, Some(hb));
        assert!(d.to_string().ends_with("heartbeat: enabled teleop red t=0s watchdog-off"), "{d}");
    }

    #[test]
    fn filters_match_fields_and_masks() {
        let id = REV_MOTOR_3_STATUS;
        assert!(Filter::any().matches(id));
        assert!(Filter::any().manufacturer(manufacturer::REV).device_number(3).matches(id));
        assert!(!Filter::any().manufacturer(manufacturer::CTRE).matches(id));
        assert!(Filter::any().device_type(device_type::MOTOR_CONTROLLER).api_class(6).api_index(0).matches(id));
        assert!(!Filter::any().api_index(1).matches(id));
        // Mask on the manufacturer byte only.
        let (want, mask) = Filter::parse_id_mask("00050000/00FF0000").unwrap();
        assert!(Filter::any().id_mask(want, mask).matches(id));
        assert!(!Filter::any().id_mask(0x0004_0000, mask).matches(id));
        assert_eq!(Filter::parse_id_mask("0x123"), Some((0x123, 0x1FFF_FFFF)));
        assert_eq!(Filter::parse_id_mask("20000000"), None);
        assert_eq!(Filter::parse_id_mask("12/zz"), None);
    }

    #[test]
    fn filtered_frames_count_on_the_bus_but_make_no_device() {
        let mut s = Sniffer::new(SnifferConfig::default()).with_filter(Filter::any().manufacturer(manufacturer::CTRE));
        assert!(s.observe(&at(0, REV_MOTOR_3_STATUS, &[1])).is_none());
        assert!(s.observe(&at(10, 0x0204_1801, &[1])).is_some());
        assert_eq!(s.bus().frames, 2);
        assert_eq!(s.bus().filtered_out, 1);
        assert_eq!(s.devices().count(), 1);
    }

    #[test]
    fn stats_and_rates_from_synthetic_time() {
        let mut s = Sniffer::new(SnifferConfig::default());
        // 100 Hz status for 2 s, and a second API at 10 Hz.
        let mut frames = Vec::new();
        for i in 0..200u64 {
            frames.push(at(i * 10_000, REV_MOTOR_3_STATUS, &[i as u8; 8]));
            if i % 10 == 0 {
                frames.push(at(i * 10_000 + 1, REV_MOTOR_3_STATUS + (1 << 6), &[0; 4])); // api 6.1
            }
        }
        feed(&mut s, &frames);
        let key = DeviceKey { device_type: 2, manufacturer: 5, device_number: 3 };
        let d = s.device(key).unwrap();
        assert_eq!(d.frames, 220);
        assert_eq!(d.apis.len(), 2);
        assert_eq!(d.apis[&0x60].frames, 200);
        assert_eq!(d.apis[&0x61].frames, 20);
        assert_eq!(d.first_seen_us, 0);
        assert_eq!(d.last_seen_us, 1_990_000);
        assert_eq!(d.last_payload(), &[199u8; 8]);
        let now = s.now_us();
        let r = d.rate_hz(now, 1_000_000);
        assert!((r - 110.0).abs() < 1.5, "{r}");
        // Two seconds later the window is empty.
        assert_eq!(d.rate_hz(now + 2_000_000, 1_000_000), 0.0);
        assert!(!d.duplicate());

        // Bus: 200 frames of 8 bytes (131 bits) + 20 of 4 bytes (99 bits) in
        // 2 s at 1 Mbit/s; the last second holds half of each.
        assert_eq!(s.bus().frames, 220);
        let load = s.bus().load(now, 1_000_000);
        let expect = (100.0 * 131.0 + 10.0 * 99.0) / 1e6;
        assert!((load - expect).abs() < 0.002, "{load} vs {expect}");
        let bps = s.bus().bits_per_s(now, 1_000_000, &s.config().bus);
        assert!((bps - expect * 1e6).abs() < 2000.0, "{bps}");
    }

    #[test]
    fn frame_bits_classic_and_fd() {
        let t = BusTiming::default();
        assert_eq!(t.frame_bits(&CanFrame::new(1, &[0; 8])), (131, 0));
        assert_eq!(t.frame_bits(&CanFrame::new(1, &[])), (67, 0));
        assert_eq!(t.airtime_ns(&CanFrame::new(1, &[0; 8])), 131_000);
        let stuffed = BusTiming { worst_case_stuffing: true, ..t };
        assert_eq!(stuffed.frame_bits(&CanFrame::new(1, &[0; 8])).0, 131 + 29);

        // FD, 12 bytes, no BRS: all at the nominal rate.
        let fd = CanFrame { flags: CANFD_FDF, ..CanFrame::new(1, &[0; 12]) };
        let (n, d) = t.frame_bits(&fd);
        assert_eq!((n, d), (36 + (1 + 4 + 96 + 4 + 17 + 6 + 1) + 12, 0));
        // With BRS at 5 Mbit/s the data phase is a fifth as long.
        let brs = CanFrame { flags: CANFD_FDF | CANFD_BRS, ..fd };
        let fast = BusTiming { data_bps: 5_000_000, ..t };
        assert_eq!(fast.frame_bits(&brs), (48, 129));
        assert_eq!(fast.airtime_ns(&brs), 48_000 + 129 * 200);
        // 64 bytes uses the 21-bit CRC.
        let big = CanFrame { flags: CANFD_FDF | CANFD_BRS, ..CanFrame::new(1, &[0; 64]) };
        assert_eq!(t.frame_bits(&big).1, 1 + 4 + 512 + 4 + 21 + 7 + 1);
        // 13 bytes go out as 16 (DLC 10), still under the 17-bit CRC; 17 as 20.
        let odd = CanFrame::new_fd(1, &[0; 13], true);
        assert_eq!(t.frame_bits(&odd).1, 1 + 4 + 128 + 4 + 17 + 6 + 1);
        let twenty = CanFrame::new_fd(1, &[0; 17], true);
        assert_eq!(t.frame_bits(&twenty).1, 1 + 4 + 160 + 4 + 21 + 7 + 1);
        // A short FD frame is not a classic one: it carries the FD fields.
        let short = CanFrame::new_fd(1, &[0; 8], true);
        assert_eq!(t.frame_bits(&short), (48, 1 + 4 + 64 + 4 + 17 + 6 + 1));
    }

    #[test]
    fn fd_bus_load_at_the_systemcore_rates() {
        // 1 Mbit/s arbitration; 64-byte BRS frames at 5 and 8 Mbit/s.
        let big = CanFrame::new_fd(1, &[0; 64], true);
        let data_bits = (1 + 4 + 512 + 4 + 21 + 7 + 1) as u64;
        for data_bps in [2_000_000u32, 5_000_000, 8_000_000] {
            let t = BusTiming { nominal_bps: 1_000_000, data_bps, worst_case_stuffing: false };
            let want = 48 * 1000 + data_bits * 1_000_000_000 / data_bps as u64;
            assert_eq!(t.airtime_ns(&big), want, "at {data_bps}");
        }
        // 1000 such frames a second at 1/5 Mbit/s: 48 µs + 109.8 µs each = 15.8 %.
        let mut s = Sniffer::new(SnifferConfig {
            bus: BusTiming { nominal_bps: 1_000_000, data_bps: 5_000_000, worst_case_stuffing: false },
            ..Default::default()
        });
        for i in 0..1000u64 {
            s.observe(&TimedFrame { ts_us: 1 + i * 1000, frame: big });
        }
        let load = s.bus().load(1_000_000, 1_000_000);
        let each_ns = 48_000.0 + data_bits as f64 * 200.0;
        assert!((load - 1000.0 * each_ns / 1e9).abs() < 1e-9, "{load}");
        assert_eq!((s.bus().fd_frames, s.bus().brs_frames), (1000, 1000));
        assert!(s.table(1_000_000).contains("1000 FD, 1000 BRS"), "{}", s.table(1_000_000));
        assert!(s.table(1_000_000).contains("at 1000/5000 kbit/s"));
    }

    #[test]
    fn timing_of_a_mode() {
        use crate::busmode::CanMode;
        let fd = BusTiming::of_mode(&CanMode::Fd { bitrate: 1_000_000, dbitrate: 8_000_000 });
        assert_eq!((fd.nominal_bps, fd.data_bps), (1_000_000, 8_000_000));
        let classic = BusTiming::of_mode(&CanMode::Classic { bitrate: 500_000 });
        assert_eq!((classic.nominal_bps, classic.data_bps), (500_000, 500_000));
    }

    #[test]
    fn silent_devices_are_flagged_once_and_return() {
        let mut s = Sniffer::new(SnifferConfig { silent_after_us: 100_000, ..Default::default() });
        s.observe(&at(0, REV_MOTOR_3_STATUS, &[]));
        assert!(s.check(50_000).iter().all(|a| !matches!(a, Alert::Silent { .. })));
        let a = s.check(150_000);
        let key = DeviceKey { device_type: 2, manufacturer: 5, device_number: 3 };
        assert!(a.contains(&Alert::Silent { device: key, last_seen_us: 0 }), "{a:?}");
        assert!(s.device(key).unwrap().silent);
        assert!(s.check(300_000).iter().all(|a| !matches!(a, Alert::Silent { .. })), "raised once");
        let back = s.observe(&at(400_000, REV_MOTOR_3_STATUS, &[])).unwrap();
        assert_eq!(back.alerts, vec![Alert::Returned { device: key, gap_us: 400_000 }]);
        assert!(!s.device(key).unwrap().silent);
        assert!(s.table(400_000).contains("REV Robotics #3"));
    }

    #[test]
    fn run_reports_silence_as_time_moves_in_a_log() {
        let mut s = Sniffer::new(SnifferConfig { silent_after_us: 100_000, ..Default::default() });
        let alerts = feed(&mut s, &[at(0, REV_MOTOR_3_STATUS, &[]), at(500_000, 0x0204_1801, &[])]);
        assert!(alerts.iter().any(|a| matches!(a, Alert::Silent { device, .. } if device.manufacturer == 5)), "{alerts:?}");
    }

    #[test]
    fn two_heartbeat_senders_are_a_duplicate_id() {
        let hb = RobotHeartbeat { system_watchdog: true, ..Default::default() };
        let mut frames = Vec::new();
        // Two controllers, both every 20 ms, 7 ms apart.
        for i in 0..20u64 {
            frames.push(TimedFrame { ts_us: i * 20_000, frame: hb.frame() });
            frames.push(TimedFrame { ts_us: i * 20_000 + 7_000, frame: hb.frame() });
        }
        frames.sort_by_key(|f| f.ts_us);
        let mut s = Sniffer::new(SnifferConfig::default());
        let alerts = feed(&mut s, &frames);
        let dups: Vec<_> = alerts.iter().filter(|a| matches!(a, Alert::DuplicateId { .. })).collect();
        assert_eq!(dups.len(), 1, "raised once: {alerts:?}");
        assert!(matches!(dups[0], Alert::DuplicateId { id: HEARTBEAT_ID, .. }));
        assert!(s.table(s.now_us()).contains("DUP-ID"));

        // One controller on time is not.
        let mut one = Sniffer::new(SnifferConfig::default());
        let single: Vec<_> = (0..50u64).map(|i| TimedFrame { ts_us: i * 20_000, frame: hb.frame() }).collect();
        assert!(feed(&mut one, &single).iter().all(|a| !matches!(a, Alert::DuplicateId { .. })));
    }

    #[test]
    fn near_simultaneous_repeats_of_an_unknown_id_are_flagged() {
        let mut s = Sniffer::new(SnifferConfig::default());
        let mut frames = Vec::new();
        for i in 0..5u64 {
            frames.push(at(i * 10_000, REV_MOTOR_3_STATUS, &[1]));
            frames.push(at(i * 10_000 + 150, REV_MOTOR_3_STATUS, &[2]));
        }
        let alerts = feed(&mut s, &frames);
        assert_eq!(alerts.iter().filter(|a| matches!(a, Alert::DuplicateId { .. })).count(), 1);
        // Clears once a window passes without a close pair.
        s.check(s.now_us() + 2_000_000);
        assert!(!s.devices().next().unwrap().duplicate());
        // A firmware-update burst never counts.
        let mut fw = Sniffer::new(SnifferConfig::default());
        let burst: Vec<_> = (0..10u64).map(|i| at(i * 100, 0x1F05_0003, &[0])).collect();
        assert!(feed(&mut fw, &burst).iter().all(|a| !matches!(a, Alert::DuplicateId { .. })));
    }

    #[test]
    fn heartbeat_found_changed_lost_and_never_seen() {
        let mut s = Sniffer::new(SnifferConfig::default());
        let disabled = RobotHeartbeat { system_watchdog: true, ..Default::default() };
        let auto = RobotHeartbeat { enabled: true, autonomous: true, ..disabled };
        let a = s.observe(&TimedFrame { ts_us: 0, frame: disabled.frame() }).unwrap().alerts;
        assert_eq!(a, vec![Alert::HeartbeatFound(disabled)]);
        assert!(s.observe(&TimedFrame { ts_us: 20_000, frame: disabled.frame() }).unwrap().alerts.is_empty());
        let a = s.observe(&TimedFrame { ts_us: 40_000, frame: auto.frame() }).unwrap().alerts;
        assert_eq!(a, vec![Alert::RobotChanged { from: disabled, to: auto }]);
        assert!(s.heartbeat_present(100_000));
        assert!(s.check(100_000).is_empty());
        assert_eq!(s.check(200_000), vec![Alert::HeartbeatLost { last_seen_us: Some(40_000) }]);
        assert!(!s.heartbeat_present(200_000));
        assert!(s.table(200_000).contains("heartbeat LOST"));
        // Back: found again, not "changed".
        let a = s.observe(&TimedFrame { ts_us: 300_000, frame: auto.frame() }).unwrap().alerts;
        assert_eq!(a, vec![Alert::HeartbeatFound(auto)]);
        assert_eq!(s.last_heartbeat().unwrap().at_us, 300_000);

        // A bus with no heartbeat at all says so once, after the timeout.
        let mut quiet = Sniffer::new(SnifferConfig::default());
        quiet.observe(&at(0, REV_MOTOR_3_STATUS, &[]));
        assert!(quiet.check(50_000).is_empty());
        assert_eq!(quiet.check(150_000), vec![Alert::HeartbeatLost { last_seen_us: None }]);
        assert!(quiet.check(300_000).iter().all(|a| !matches!(a, Alert::HeartbeatLost { .. })));
    }

    #[test]
    fn a_candump_log_replays_into_the_same_numbers() {
        let hb = RobotHeartbeat { enabled: true, ..Default::default() };
        let mut fd = CanFrame::new(0x0A08_0400, &[7; 12]);
        fd.flags = CANFD_BRS | CANFD_FDF;
        let frames = vec![
            TimedFrame { ts_us: 1_700_000_000_000_000, frame: hb.frame() },
            at(1_700_000_000_004_000, REV_MOTOR_3_STATUS, &[1, 2, 3]),
            TimedFrame { ts_us: 1_700_000_000_008_000, frame: fd },
        ];
        let mut live = Sniffer::new(SnifferConfig::default());
        feed(&mut live, &frames);

        let log: String = frames.iter().map(|f| candump::format(f.ts_us, "can0", &f.frame) + "\n").collect();
        let mut replay = Sniffer::new(SnifferConfig::default());
        let mut lines = Vec::new();
        replay.run(&mut CandumpReader::new(log.as_bytes()), |o| lines.push(o.frame.to_string())).unwrap();

        assert_eq!(lines.len(), 3);
        assert_eq!(replay.bus(), live.bus());
        assert_eq!(replay.devices().collect::<Vec<_>>(), live.devices().collect::<Vec<_>>());
        assert_eq!(replay.last_heartbeat(), live.last_heartbeat());
        assert!(lines[2].contains("FD BRS [12]"), "{}", lines[2]);
    }
}
