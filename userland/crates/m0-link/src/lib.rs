//! # m0-link
//!
//! The wire protocol and the Linux-side (A7) interface between the Catalyst
//! Arc's Cortex-A7 and its Cortex-M0 real-time core, over Rockchip's rpmsg
//! link (`rockchip,rpmsg`, mailbox0/mailbox3, link-id 0x03).
//!
//! The M0 has no FPU, so **every physical quantity crosses the link as a
//! little-endian fixed-point integer** (see the scales below). The A7
//! converts back to `f32`/`f64` — it has NEON for that.
//!
//! This crate is a protocol skeleton: message types + serialisation + the
//! [`M0Channel`] transport trait and the [`M0Link`] high-level wrapper. It is
//! deliberately transport-agnostic: a real backend implements [`M0Channel`]
//! against `/dev/rpmsg*` (or a raw mailbox), and the M0 firmware (needs
//! Rockchip RTOS SDK + rpmsg-lite) speaks the same bytes — see
//! `docs/m0-realtime-design.md`.
//!
//! # Frame layout (all multi-byte fields little-endian)
//!
//! ```text
//! offset  size  field
//! 0       2     magic        0x4D 0x30  ("M0")
//! 2       1     version      1
//! 3       1     type         MsgType (u8)
//! 4       2     seq          u16, LE — per-direction incrementing counter
//! 6       2     payload_len  u16, LE — <= MAX_PAYLOAD (480)
//! 8       2     checksum     CRC-16/CCITT-FALSE over bytes 0..8 ++ payload
//! 10      n     payload      type-specific, see each struct
//! ```
//!
//! Fixed-point scales (M0 → physical units on the A7):
//!
//! - accel: `m/s² × 1000`   (`i32`), 1 LSB = 0.001 m/s²
//! - gyro:  `rad/s × 100000` (`i32`), 1 LSB = 0.00001 rad/s
//! - temp:  `°C × 100`       (`i16`), 1 LSB = 0.01 °C
//! - time:  `µs` since M0 boot (`u32`); the A7 does clock sync, see below
//!
//! The firmware is `firmware/m0`. The pieces here:
//!
//! - the codec ([`encode`] / [`decode`]) and [`M0Link`], transport-agnostic;
//! - [`session`]: the handshake, keepalive and reconnect state machine,
//!   pure (no I/O, no clock), with the handshake spelled out in its docs;
//! - `rpmsg` (Linux only): the `/dev/rpmsg*` backend, an [`M0Channel`] over
//!   `rpmsg_char`, which creates the endpoint through `/dev/rpmsg_ctrl0`;
//! - the `catalyst-m0` daemon (`src/bin`): the one owner of that endpoint
//!   at boot. It keeps the link up, writes `/run/catalyst/m0` for the status
//!   page and answers `catalyst-m0 ping` over `/run/catalyst/m0.sock`.
//!
//! Until the M0 answers, the A7 side treats it as absent. Nothing here loads
//! firmware (that is the `catalyst-arc-m0` kernel module).

// Unsafe only in `rpmsg::sys`: the ioctl, poll and signal calls std lacks.
#![deny(unsafe_code)]
#![allow(clippy::needless_range_loop)]

use core::fmt;

#[cfg(target_os = "linux")]
pub mod rpmsg;
pub mod session;

pub const MAGIC: [u8; 2] = [0x4D, 0x30]; // "M0"
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 10;
/// One rpmsg message must fit a 512-byte vring buffer; leave headroom for the
/// rpmsg/virtio header and our 10-byte frame header.
pub const MAX_PAYLOAD: usize = 480;
// A whole frame fits a 512-byte rpmsg buffer after its 16-byte rpmsg header.
const _: () = assert!(HEADER_LEN + MAX_PAYLOAD <= 512 - 16);

pub const ACCEL_SCALE: f32 = 1e-3; // m/s² per LSB
pub const GYRO_SCALE: f32 = 1e-5; // rad/s per LSB
pub const TEMP_SCALE: f32 = 1e-2; // °C per LSB

// ---------------------------------------------------------------------------
// Message type
// ---------------------------------------------------------------------------

/// The `type` byte. Bit 7 distinguishes direction: clear = A7 → M0, set =
/// M0 → A7.
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsgType {
    // A7 -> M0
    StartAcq = 0x01,
    Stop = 0x02,
    Config = 0x03,
    Ack = 0x04,
    TimeSync = 0x05,
    Ping = 0x06,
    // M0 -> A7
    ImuSample = 0x81,
    EncoderTick = 0x82,
    Telemetry = 0x83,
    Error = 0x84,
    AckM0 = 0x85,
    TimeSyncResp = 0x86,
}

impl MsgType {
    /// Whether the M0 sends this type (bit 7 set).
    pub fn from_m0(self) -> bool {
        (self as u8) & 0x80 != 0
    }

    pub fn from_u8(v: u8) -> Option<Self> {
        Some(match v {
            0x01 => MsgType::StartAcq,
            0x02 => MsgType::Stop,
            0x03 => MsgType::Config,
            0x04 => MsgType::Ack,
            0x05 => MsgType::TimeSync,
            0x06 => MsgType::Ping,
            0x81 => MsgType::ImuSample,
            0x82 => MsgType::EncoderTick,
            0x83 => MsgType::Telemetry,
            0x84 => MsgType::Error,
            0x85 => MsgType::AckM0,
            0x86 => MsgType::TimeSyncResp,
            _ => return None,
        })
    }
}

// ---------------------------------------------------------------------------
// Payload structs
// ---------------------------------------------------------------------------

/// A7 → M0: start (or restart) acquisition.
///
/// Wire layout (4 bytes): `sources` u8, `enc_mode` u8, `imu_hz` u16 LE.
/// `imu_hz` is a `u16` because the LSM6DS3's rates (104…6667 Hz) do not fit
/// in a byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StartAcq {
    /// Bitmask of sources to run: bit0 = IMU, bit1 = encoders, bit2 = CAN (reserved).
    pub sources: u8,
    /// Quadrature decode factor: 0 = x1, 1 = x2, 2 = x4.
    pub enc_mode: u8,
    /// Requested IMU sample rate, Hz. 0 = fastest the part allows,
    /// [`IMU_OFF`] = leave the IMU off.
    pub imu_hz: u16,
}

/// [`StartAcq::imu_hz`] value that leaves the IMU off.
pub const IMU_OFF: u16 = 0xFFFF;

/// A7 → M0: sensor configuration. Sent once before [`MsgType::StartAcq`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImuConfig {
    /// LSM6DS3 ODR index: 0=12.5 Hz, 1=26, 2=52, 3=104, 4=208, 5=416, 6=833,
    /// 7=1666, 8=3333, 9=6667.
    pub imu_odr: u8,
    /// Accel full-scale: 0=±2g, 1=±4g, 2=±8g, 3=±16g.
    pub fs_accel: u8,
    /// Gyro full-scale: 0=±125 dps, 1=±250, 2=±500, 3=±1000, 4=±2000.
    pub fs_gyro: u8,
    /// Low-pass filter bandwidth selection (chip-dependent).
    pub imu_lpf: u8,
    /// Bitmask of enabled encoders (bits 0..3).
    pub enc_mask: u8,
    /// Telemetry report rate, Hz; 0 = off, default 10.
    pub telemetry_hz: u8,
    pub reserved0: u8,
    pub reserved1: u8,
}

/// A shared acknowledgement, both directions ([`MsgType::Ack`], [`MsgType::AckM0`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ack {
    /// The `type` byte of the message being acknowledged.
    pub acked_type: u8,
    /// 0 = OK; otherwise the error code from the acking side.
    pub status: u8,
    /// The `seq` of the message being acknowledged.
    pub seq_echo: u16,
}

/// A7 → M0: clock-sync request. The A7 writes its monotonic time; the M0
/// replies with [`TimeSyncResp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeSync {
    /// A7 `CLOCK_MONOTONIC` at the moment of sending, nanoseconds.
    pub t_a7_ns: u64,
    /// The last `t_m0_us` the A7 received (for round-trip estimation); 0 if none.
    pub t_m0_echo: u32,
}

/// M0 → A7: one raw IMU sample, in fixed point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImuSample {
    /// M0 local timestamp, µs since M0 boot (wraps every ~71.6 min).
    pub t_m0_us: u32,
    /// Per-stream sample sequence, for drop detection (gaps = lost samples).
    pub seq: u16,
    pub accel_x: i32, // m/s² × 1000
    pub accel_y: i32,
    pub accel_z: i32,
    pub gyro_x: i32, // rad/s × 100000
    pub gyro_y: i32,
    pub gyro_z: i32,
    pub temp_c: i16, // °C × 100
    /// bit0 = accel valid, bit1 = gyro valid, bit2 = FIFO overrun, bit3 = timestamp wrapped.
    pub flags: u16,
}

/// M0 → A7: encoder count update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderTick {
    pub t_m0_us: u32,
    pub encoder_id: u8, // 0..3
    /// bit0 = direction (A leads B).
    pub flags: u8,
    /// Count delta since the previous report, signed.
    pub delta: i32,
    /// Absolute accumulated count, signed.
    pub position: i32,
    /// Period of the most recent full cycle, µs (0 = unknown).
    pub period_us: u16,
}

/// M0 → A7: periodic health.
///
/// Wire layout (16 bytes): `t_m0_us` u32, `state` u8, `cpu_load_pct` u8,
/// `imu_hz` u16, `enc_hz` u16, `dropped` u16, `overrun` u16, `temp_m0_c` i16.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Telemetry {
    pub t_m0_us: u32,
    /// 0 = idle, 1 = acquiring, 2 = error.
    pub state: u8,
    pub cpu_load_pct: u8,
    pub imu_hz: u16, // actual IMU rate, Hz
    pub enc_hz: u16, // actual encoder rate, Hz
    pub dropped: u16, // samples dropped by the M0 (buffer full)
    pub overrun: u16, // sensor FIFO overruns
    pub temp_m0_c: i16, // °C × 100, if the M0 can read its own temperature
}

/// M0 → A7: error report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorReport {
    pub t_m0_us: u32,
    /// 0x01 IMU comms, 0x02 IMU FIFO overrun, 0x03 encoder fault,
    /// 0x04 rpmsg link down/re-up, 0x05 bad config, 0x06 watchdog/reset cause, 0xFF other.
    pub code: u8,
    /// Subsystem: 0 = IMU, 1 = encoder, 2 = rpmsg, 3 = generic.
    pub sub: u8,
    pub detail: u16,
}

/// M0 → A7: clock-sync reply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimeSyncResp {
    /// M0 local time when the reply left the M0, µs.
    pub t_m0_us: u32,
    /// Echo of the A7 timestamp that triggered this reply.
    pub t_a7_echo: u64,
}

// ---------------------------------------------------------------------------
// Message union
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub enum Msg {
    StartAcq(StartAcq),
    Stop,
    Config(ImuConfig),
    /// `0x04`, A7 → M0.
    Ack(Ack),
    /// `0x85`, M0 → A7. Same payload as [`Msg::Ack`]; kept apart so a frame
    /// re-encodes to the bytes it was decoded from.
    AckM0(Ack),
    TimeSync(TimeSync),
    Ping,
    ImuSample(ImuSample),
    EncoderTick(EncoderTick),
    Telemetry(Telemetry),
    Error(ErrorReport),
    TimeSyncResp(TimeSyncResp),
}

impl Msg {
    fn msg_type(&self) -> MsgType {
        match self {
            Msg::StartAcq(_) => MsgType::StartAcq,
            Msg::Stop => MsgType::Stop,
            Msg::Config(_) => MsgType::Config,
            Msg::Ack(_) => MsgType::Ack,
            Msg::AckM0(_) => MsgType::AckM0,
            Msg::TimeSync(_) => MsgType::TimeSync,
            Msg::Ping => MsgType::Ping,
            Msg::ImuSample(_) => MsgType::ImuSample,
            Msg::EncoderTick(_) => MsgType::EncoderTick,
            Msg::Telemetry(_) => MsgType::Telemetry,
            Msg::Error(_) => MsgType::Error,
            Msg::TimeSyncResp(_) => MsgType::TimeSyncResp,
        }
    }

    fn push_payload(&self, out: &mut Vec<u8>) {
        match self {
            Msg::StartAcq(s) => s.push(out),
            Msg::Stop => {}
            Msg::Config(c) => c.push(out),
            Msg::Ack(a) | Msg::AckM0(a) => a.push(out),
            Msg::TimeSync(t) => t.push(out),
            Msg::Ping => {}
            Msg::ImuSample(s) => s.push(out),
            Msg::EncoderTick(e) => e.push(out),
            Msg::Telemetry(t) => t.push(out),
            Msg::Error(e) => e.push(out),
            Msg::TimeSyncResp(t) => t.push(out),
        }
    }

    fn from_parts(typ: MsgType, cur: &mut Cur) -> Result<Msg, DecodeError> {
        Ok(match typ {
            MsgType::StartAcq => Msg::StartAcq(StartAcq::pull(cur)?),
            MsgType::Stop => Msg::Stop,
            MsgType::Config => Msg::Config(ImuConfig::pull(cur)?),
            MsgType::Ack => Msg::Ack(Ack::pull(cur)?),
            MsgType::AckM0 => Msg::AckM0(Ack::pull(cur)?),
            MsgType::TimeSync => Msg::TimeSync(TimeSync::pull(cur)?),
            MsgType::Ping => Msg::Ping,
            MsgType::ImuSample => Msg::ImuSample(ImuSample::pull(cur)?),
            MsgType::EncoderTick => Msg::EncoderTick(EncoderTick::pull(cur)?),
            MsgType::Telemetry => Msg::Telemetry(Telemetry::pull(cur)?),
            MsgType::Error => Msg::Error(ErrorReport::pull(cur)?),
            MsgType::TimeSyncResp => Msg::TimeSyncResp(TimeSyncResp::pull(cur)?),
        })
    }
}

// ---------------------------------------------------------------------------
// Little-endian push / pull helpers
// ---------------------------------------------------------------------------

fn push_u8(out: &mut Vec<u8>, v: u8) {
    out.push(v);
}
fn push_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn push_u64(out: &mut Vec<u8>, v: u64) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn push_i16(out: &mut Vec<u8>, v: i16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn push_i32(out: &mut Vec<u8>, v: i32) {
    out.extend_from_slice(&v.to_le_bytes());
}

struct Cur<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Cur<'a> {
    fn new(b: &'a [u8]) -> Self {
        Cur { b, i: 0 }
    }

    fn u8(&mut self) -> Result<u8, DecodeError> {
        let v = *self.b.get(self.i).ok_or(DecodeError::Truncated)?;
        self.i += 1;
        Ok(v)
    }

    fn u16(&mut self) -> Result<u16, DecodeError> {
        Ok(u16::from_le_bytes([self.u8()?, self.u8()?]))
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_le_bytes([self.u8()?, self.u8()?, self.u8()?, self.u8()?]))
    }

    fn u64(&mut self) -> Result<u64, DecodeError> {
        let mut a = [0u8; 8];
        for x in &mut a {
            *x = self.u8()?;
        }
        Ok(u64::from_le_bytes(a))
    }

    fn i16(&mut self) -> Result<i16, DecodeError> {
        Ok(self.u16()? as i16)
    }

    fn i32(&mut self) -> Result<i32, DecodeError> {
        Ok(self.u32()? as i32)
    }

    fn finished(&self) -> bool {
        self.i == self.b.len()
    }
}

// Per-struct (de)serialisation.
impl StartAcq {
    fn push(&self, out: &mut Vec<u8>) {
        push_u8(out, self.sources);
        push_u8(out, self.enc_mode);
        push_u16(out, self.imu_hz);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(StartAcq {
            sources: c.u8()?,
            enc_mode: c.u8()?,
            imu_hz: c.u16()?,
        })
    }
}

impl ImuConfig {
    fn push(&self, out: &mut Vec<u8>) {
        push_u8(out, self.imu_odr);
        push_u8(out, self.fs_accel);
        push_u8(out, self.fs_gyro);
        push_u8(out, self.imu_lpf);
        push_u8(out, self.enc_mask);
        push_u8(out, self.telemetry_hz);
        push_u8(out, self.reserved0);
        push_u8(out, self.reserved1);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(ImuConfig {
            imu_odr: c.u8()?,
            fs_accel: c.u8()?,
            fs_gyro: c.u8()?,
            imu_lpf: c.u8()?,
            enc_mask: c.u8()?,
            telemetry_hz: c.u8()?,
            reserved0: c.u8()?,
            reserved1: c.u8()?,
        })
    }
}

impl Ack {
    fn push(&self, out: &mut Vec<u8>) {
        push_u8(out, self.acked_type);
        push_u8(out, self.status);
        push_u16(out, self.seq_echo);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(Ack {
            acked_type: c.u8()?,
            status: c.u8()?,
            seq_echo: c.u16()?,
        })
    }
}

impl TimeSync {
    fn push(&self, out: &mut Vec<u8>) {
        push_u64(out, self.t_a7_ns);
        push_u32(out, self.t_m0_echo);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(TimeSync {
            t_a7_ns: c.u64()?,
            t_m0_echo: c.u32()?,
        })
    }
}

impl ImuSample {
    fn push(&self, out: &mut Vec<u8>) {
        push_u32(out, self.t_m0_us);
        push_u16(out, self.seq);
        push_i32(out, self.accel_x);
        push_i32(out, self.accel_y);
        push_i32(out, self.accel_z);
        push_i32(out, self.gyro_x);
        push_i32(out, self.gyro_y);
        push_i32(out, self.gyro_z);
        push_i16(out, self.temp_c);
        push_u16(out, self.flags);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(ImuSample {
            t_m0_us: c.u32()?,
            seq: c.u16()?,
            accel_x: c.i32()?,
            accel_y: c.i32()?,
            accel_z: c.i32()?,
            gyro_x: c.i32()?,
            gyro_y: c.i32()?,
            gyro_z: c.i32()?,
            temp_c: c.i16()?,
            flags: c.u16()?,
        })
    }
}

impl EncoderTick {
    fn push(&self, out: &mut Vec<u8>) {
        push_u32(out, self.t_m0_us);
        push_u8(out, self.encoder_id);
        push_u8(out, self.flags);
        push_i32(out, self.delta);
        push_i32(out, self.position);
        push_u16(out, self.period_us);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(EncoderTick {
            t_m0_us: c.u32()?,
            encoder_id: c.u8()?,
            flags: c.u8()?,
            delta: c.i32()?,
            position: c.i32()?,
            period_us: c.u16()?,
        })
    }
}

impl Telemetry {
    fn push(&self, out: &mut Vec<u8>) {
        push_u32(out, self.t_m0_us);
        push_u8(out, self.state);
        push_u8(out, self.cpu_load_pct);
        push_u16(out, self.imu_hz);
        push_u16(out, self.enc_hz);
        push_u16(out, self.dropped);
        push_u16(out, self.overrun);
        push_i16(out, self.temp_m0_c);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(Telemetry {
            t_m0_us: c.u32()?,
            state: c.u8()?,
            cpu_load_pct: c.u8()?,
            imu_hz: c.u16()?,
            enc_hz: c.u16()?,
            dropped: c.u16()?,
            overrun: c.u16()?,
            temp_m0_c: c.i16()?,
        })
    }
}

impl ErrorReport {
    fn push(&self, out: &mut Vec<u8>) {
        push_u32(out, self.t_m0_us);
        push_u8(out, self.code);
        push_u8(out, self.sub);
        push_u16(out, self.detail);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(ErrorReport {
            t_m0_us: c.u32()?,
            code: c.u8()?,
            sub: c.u8()?,
            detail: c.u16()?,
        })
    }
}

impl TimeSyncResp {
    fn push(&self, out: &mut Vec<u8>) {
        push_u32(out, self.t_m0_us);
        push_u64(out, self.t_a7_echo);
    }
    fn pull(c: &mut Cur) -> Result<Self, DecodeError> {
        Ok(TimeSyncResp {
            t_m0_us: c.u32()?,
            t_a7_echo: c.u64()?,
        })
    }
}

// ---------------------------------------------------------------------------
// Serialisation
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodeError {
    PayloadTooLong(usize),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    Truncated,
    BadMagic,
    BadVersion(u8),
    BadType(u8),
    BadLength { expected: usize, got: usize },
    Checksum { expected: u16, got: u16 },
    TrailingBytes(usize),
}

/// A received frame: the link-level `seq` plus the decoded message.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub seq: u16,
    pub msg: Msg,
}

/// CRC-16/CCITT-FALSE: poly 0x1021, init 0xFFFF, MSB-first, no reflection,
/// no final XOR. Check value over `b"123456789"` is `0x29B1`.
pub fn crc16_update(mut crc: u16, data: &[u8]) -> u16 {
    for &b in data {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub fn crc16_ccitt(data: &[u8]) -> u16 {
    crc16_update(0xFFFF, data)
}

/// Serialise `msg` with link sequence number `seq`.
pub fn encode(msg: &Msg, seq: u16) -> Result<Vec<u8>, EncodeError> {
    let mut payload = Vec::new();
    msg.push_payload(&mut payload);
    if payload.len() > MAX_PAYLOAD {
        return Err(EncodeError::PayloadTooLong(payload.len()));
    }

    let mut out = Vec::with_capacity(HEADER_LEN + payload.len());
    out.extend_from_slice(&MAGIC);
    out.push(VERSION);
    out.push(msg.msg_type() as u8);
    out.extend_from_slice(&seq.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u16).to_le_bytes());
    let mut c = crc16_ccitt(&out[0..8]);
    c = crc16_update(c, &payload);
    out.extend_from_slice(&c.to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Parse a frame; validates magic, version, length and checksum.
pub fn decode(bytes: &[u8]) -> Result<Frame, DecodeError> {
    if bytes.len() < HEADER_LEN {
        return Err(DecodeError::Truncated);
    }
    if bytes[0..2] != MAGIC {
        return Err(DecodeError::BadMagic);
    }
    if bytes[2] != VERSION {
        return Err(DecodeError::BadVersion(bytes[2]));
    }
    let typ = MsgType::from_u8(bytes[3]).ok_or(DecodeError::BadType(bytes[3]))?;
    let seq = u16::from_le_bytes([bytes[4], bytes[5]]);
    let plen = u16::from_le_bytes([bytes[6], bytes[7]]) as usize;
    let sum = u16::from_le_bytes([bytes[8], bytes[9]]);

    if bytes.len() != HEADER_LEN + plen {
        return Err(DecodeError::BadLength { expected: HEADER_LEN + plen, got: bytes.len() });
    }
    let mut c = crc16_ccitt(&bytes[0..8]);
    c = crc16_update(c, &bytes[HEADER_LEN..]);
    if c != sum {
        return Err(DecodeError::Checksum { expected: sum, got: c });
    }

    let mut cur = Cur::new(&bytes[HEADER_LEN..]);
    let msg = Msg::from_parts(typ, &mut cur)?;
    if !cur.finished() {
        return Err(DecodeError::TrailingBytes(cur.b.len() - cur.i));
    }
    Ok(Frame { seq, msg })
}

// ---------------------------------------------------------------------------
// The transport trait and the high-level link
// ---------------------------------------------------------------------------

/// The minimal transport a backend must provide: send/receive one raw framed
/// buffer (already magic'd, checksummed, length-prefixed). A real backend
/// implements this over `/dev/rpmsg*` (or a raw mailbox in the fallback path).
pub trait M0Channel {
    type Error: fmt::Debug;

    /// Send one raw frame over the rpmsg link.
    fn send_frame(&mut self, frame: &[u8]) -> Result<(), Self::Error>;
    /// Poll one raw frame; `Ok(None)` means nothing buffered right now.
    fn recv_frame(&mut self) -> Result<Option<Vec<u8>>, Self::Error>;
}

/// The union of a transport error and a (de)serialisation error.
#[derive(Debug)]
pub enum LinkError<E> {
    Transport(E),
    Encode(EncodeError),
    Decode(DecodeError),
}

/// The high-level A7 interface: owns the outbound `seq` counter and turns
/// typed messages into frames. This is what the telemetry / fusion code calls.
pub struct M0Link<C: M0Channel> {
    chan: C,
    tx_seq: u16,
}

impl<C: M0Channel> M0Link<C> {
    pub fn new(chan: C) -> Self {
        M0Link { chan, tx_seq: 0 }
    }

    pub fn inner(&self) -> &C {
        &self.chan
    }

    /// Encode and send one message, advancing the seq counter.
    pub fn send(&mut self, msg: &Msg) -> Result<u16, LinkError<C::Error>> {
        let seq = self.tx_seq;
        let frame = encode(msg, seq).map_err(LinkError::Encode)?;
        self.chan.send_frame(&frame).map_err(LinkError::Transport)?;
        self.tx_seq = self.tx_seq.wrapping_add(1);
        Ok(seq)
    }

    pub fn try_recv(&mut self) -> Result<Option<Frame>, LinkError<C::Error>> {
        match self.chan.recv_frame().map_err(LinkError::Transport)? {
            None => Ok(None),
            Some(bytes) => decode(&bytes).map(Some).map_err(LinkError::Decode),
        }
    }

    /// Wait up to `timeout` for a frame, polling the channel every `poll`
    /// (sleeping in between, never spinning). `Ok(None)` when nothing came:
    /// with no M0 firmware that is what every call returns, so no caller may
    /// wait without a bound.
    pub fn recv_timeout(
        &mut self,
        timeout: std::time::Duration,
        poll: std::time::Duration,
    ) -> Result<Option<Frame>, LinkError<C::Error>> {
        let deadline = std::time::Instant::now() + timeout;
        loop {
            if let Some(f) = self.try_recv()? {
                return Ok(Some(f));
            }
            let now = std::time::Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            std::thread::sleep(poll.min(deadline - now).max(std::time::Duration::from_micros(100)));
        }
    }

    // ---- A7 -> M0 commands ------------------------------------------------

    pub fn start_acq(&mut self, req: StartAcq) -> Result<u16, LinkError<C::Error>> {
        self.send(&Msg::StartAcq(req))
    }

    pub fn stop(&mut self) -> Result<u16, LinkError<C::Error>> {
        self.send(&Msg::Stop)
    }

    pub fn configure(&mut self, cfg: ImuConfig) -> Result<u16, LinkError<C::Error>> {
        self.send(&Msg::Config(cfg))
    }

    pub fn time_sync(&mut self, t_a7_ns: u64, t_m0_echo: u32) -> Result<u16, LinkError<C::Error>> {
        self.send(&Msg::TimeSync(TimeSync { t_a7_ns, t_m0_echo }))
    }

    // ---- M0 -> A7 helpers --------------------------------------------------

    /// The next buffered IMU sample. Frames of other types ahead of it are
    /// read and **discarded** (errors and telemetry included): a caller that
    /// cares about them uses [`try_recv`](Self::try_recv). `Ok(None)` only
    /// when the channel has nothing more buffered.
    pub fn next_imu(&mut self) -> Result<Option<ImuSample>, LinkError<C::Error>> {
        while let Some(f) = self.try_recv()? {
            if let Msg::ImuSample(s) = f.msg {
                return Ok(Some(s));
            }
        }
        Ok(None)
    }
}

// ---------------------------------------------------------------------------
// A7-side conversion to the fusion types
// ---------------------------------------------------------------------------

impl ImuSample {
    /// Convert the fixed-point wire sample to [`imu_fusion::Sample`] (rad/s,
    /// m/s², `f32` — the A7 has NEON for this).
    pub fn to_sample(&self) -> imu_fusion::Sample {
        imu_fusion::Sample {
            ang_vel: imu_fusion::Vec3::new(
                self.gyro_x as f32 * GYRO_SCALE,
                self.gyro_y as f32 * GYRO_SCALE,
                self.gyro_z as f32 * GYRO_SCALE,
            ),
            lin_acc: imu_fusion::Vec3::new(
                self.accel_x as f32 * ACCEL_SCALE,
                self.accel_y as f32 * ACCEL_SCALE,
                self.accel_z as f32 * ACCEL_SCALE,
            ),
        }
    }

    /// Feed it straight into `sensor-merge`'s EKF.
    pub fn to_obs(&self) -> sensor_merge::Obs {
        sensor_merge::Obs::Imu(self.to_sample())
    }

    /// The M0 timestamp as seconds since M0 boot (A7 then applies its clock
    /// offset from [`TimeSync`]/[`TimeSyncResp`]). `f64`: an `f32` keeps only
    /// 24 bits, which past ~17 s is coarser than a microsecond and past an
    /// hour coarser than a quarter millisecond.
    pub fn t_m0_s(&self) -> f64 {
        self.t_m0_us as f64 * 1e-6
    }

    /// Seconds from `prev` to `self` on the M0 clock, across the `u32`
    /// microsecond wrap (~71.6 min). This, not [`t_m0_s`](Self::t_m0_s), is
    /// the `dt` to hand `PoseFuser::update`.
    pub fn dt_since(&self, prev: &ImuSample) -> f64 {
        self.t_m0_us.wrapping_sub(prev.t_m0_us) as f64 * 1e-6
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_check_value() {
        assert_eq!(crc16_ccitt(b"123456789"), 0x29B1);
    }

    #[test]
    fn imu_roundtrip() {
        let s = ImuSample {
            t_m0_us: 0xDEAD_BEEF,
            seq: 0x1234,
            accel_x: 9807,
            accel_y: -100,
            accel_z: 100000,
            gyro_x: 100000,
            gyro_y: -250000,
            gyro_z: 50000,
            temp_c: 3150,
            flags: 0b0011,
        };
        let msg = Msg::ImuSample(s);
        let bytes = encode(&msg, 42).unwrap();
        assert_eq!(bytes.len(), HEADER_LEN + 34);
        let f = decode(&bytes).unwrap();
        assert_eq!(f.seq, 42);
        assert_eq!(f.msg, msg);
    }

    #[test]
    fn every_variant_roundtrips() {
        let msgs = vec![
            Msg::StartAcq(StartAcq { sources: 0b11, enc_mode: 2, imu_hz: 1666 }),
            Msg::Stop,
            Msg::Config(ImuConfig {
                imu_odr: 7,
                fs_accel: 2,
                fs_gyro: 3,
                imu_lpf: 1,
                enc_mask: 0x0F,
                telemetry_hz: 10,
                reserved0: 0,
                reserved1: 0,
            }),
            Msg::Ack(Ack { acked_type: 0x03, status: 0, seq_echo: 7 }),
            Msg::AckM0(Ack { acked_type: 0x01, status: 2, seq_echo: 0xFFFF }),
            Msg::TimeSync(TimeSync { t_a7_ns: 1_700_000_000_123_456_789, t_m0_echo: 99 }),
            Msg::Ping,
            Msg::EncoderTick(EncoderTick {
                t_m0_us: 1,
                encoder_id: 2,
                flags: 1,
                delta: -3,
                position: 4,
                period_us: 5,
            }),
            Msg::Telemetry(Telemetry {
                t_m0_us: 1,
                state: 1,
                cpu_load_pct: 60,
                imu_hz: 1666,
                enc_hz: 500,
                dropped: 2,
                overrun: 3,
                temp_m0_c: 4000,
            }),
            Msg::Error(ErrorReport { t_m0_us: 1, code: 0x01, sub: 0, detail: 0x6A }),
            Msg::TimeSyncResp(TimeSyncResp { t_m0_us: 123, t_a7_echo: 456 }),
        ];
        for (i, msg) in msgs.into_iter().enumerate() {
            let bytes = encode(&msg, i as u16).unwrap();
            let f = decode(&bytes).unwrap();
            assert_eq!(f.msg, msg, "variant {i}");
            // Decoding then re-encoding gives back the very same bytes.
            assert_eq!(encode(&f.msg, f.seq).unwrap(), bytes, "variant {i}");
        }
    }

    // Golden frames, computed independently (Python) from the layout in the
    // crate docs: the M0 firmware's C encoder must produce these bytes.
    #[test]
    fn golden_ping_frame() {
        let b = encode(&Msg::Ping, 0x0102).unwrap();
        assert_eq!(b, [0x4d, 0x30, 0x01, 0x06, 0x02, 0x01, 0x00, 0x00, 0x7a, 0x9a]);
    }

    #[test]
    fn golden_m0_ack_frame() {
        let b = [0x4d, 0x30, 0x01, 0x85, 0x09, 0x00, 0x04, 0x00, 0x2f, 0x49, 0x03, 0x00, 0x07, 0x00];
        let f = decode(&b).unwrap();
        assert_eq!(f.seq, 9);
        assert_eq!(f.msg, Msg::AckM0(Ack { acked_type: 3, status: 0, seq_echo: 7 }));
        assert!(MsgType::AckM0.from_m0() && !MsgType::Ack.from_m0());
    }

    #[test]
    fn crc_single_bit_flips_are_caught() {
        let good = encode(&Msg::TimeSync(TimeSync { t_a7_ns: 0x0123_4567_89AB_CDEF, t_m0_echo: 5 }), 3).unwrap();
        for byte in 0..good.len() {
            for bit in 0..8 {
                let mut b = good.clone();
                b[byte] ^= 1 << bit;
                assert!(decode(&b).is_err(), "flip at byte {byte} bit {bit} accepted");
            }
        }
    }

    #[test]
    fn garbage_never_panics() {
        // Every prefix and a sweep of corrupted headers: errors, never a panic.
        let good = encode(&Msg::Telemetry(Telemetry {
            t_m0_us: 1, state: 1, cpu_load_pct: 2, imu_hz: 3, enc_hz: 4, dropped: 5, overrun: 6, temp_m0_c: -7,
        }), 1).unwrap();
        for n in 0..good.len() {
            assert!(decode(&good[..n]).is_err());
        }
        for v in 0..=255u8 {
            let mut b = good.clone();
            b[3] = v; // type
            let _ = decode(&b);
            let mut b = good.clone();
            b[6] = v; // payload length
            b[7] = v;
            let _ = decode(&b);
        }
        assert_eq!(decode(&[]), Err(DecodeError::Truncated));
    }

    #[test]
    fn length_field_must_match_the_type() {
        // A Ping header claiming a 4-byte payload, with a valid CRC: the
        // frame is well formed but Ping carries nothing.
        let mut b = vec![0x4d, 0x30, 0x01, 0x06, 0x00, 0x00, 0x04, 0x00];
        let payload = [1u8, 2, 3, 4];
        let c = crc16_update(crc16_ccitt(&b), &payload);
        b.extend_from_slice(&c.to_le_bytes());
        b.extend_from_slice(&payload);
        assert_eq!(decode(&b), Err(DecodeError::TrailingBytes(4)));
    }

    /// A channel that has nothing: what the A7 sees with no M0 firmware.
    struct Silent;
    impl M0Channel for Silent {
        type Error = ();
        fn send_frame(&mut self, _: &[u8]) -> Result<(), ()> {
            Ok(())
        }
        fn recv_frame(&mut self) -> Result<Option<Vec<u8>>, ()> {
            Ok(None)
        }
    }

    #[test]
    fn a_silent_m0_times_out_instead_of_hanging() {
        let mut link = M0Link::new(Silent);
        let t = std::time::Instant::now();
        let r = link.recv_timeout(std::time::Duration::from_millis(20), std::time::Duration::from_millis(5));
        assert!(matches!(r, Ok(None)));
        assert!(t.elapsed() < std::time::Duration::from_secs(2));
        assert!(matches!(link.next_imu(), Ok(None)));
    }

    /// A queue of frames, to check `next_imu` skips to the IMU sample.
    struct Queue(std::collections::VecDeque<Vec<u8>>);
    impl M0Channel for Queue {
        type Error = ();
        fn send_frame(&mut self, f: &[u8]) -> Result<(), ()> {
            self.0.push_back(f.to_vec());
            Ok(())
        }
        fn recv_frame(&mut self) -> Result<Option<Vec<u8>>, ()> {
            Ok(self.0.pop_front())
        }
    }

    #[test]
    fn next_imu_skips_other_frames_and_seq_advances() {
        let imu = ImuSample {
            t_m0_us: 10, seq: 1, accel_x: 1, accel_y: 2, accel_z: 3, gyro_x: 4, gyro_y: 5, gyro_z: 6, temp_c: 7, flags: 3,
        };
        let mut link = M0Link::new(Queue(Default::default()));
        assert_eq!(link.send(&Msg::Ping).unwrap(), 0);
        assert_eq!(link.send(&Msg::ImuSample(imu)).unwrap(), 1);
        assert_eq!(link.next_imu().unwrap(), Some(imu));
        assert_eq!(link.next_imu().unwrap(), None);
    }

    #[test]
    fn dt_across_the_microsecond_wrap() {
        let mut a = ImuSample {
            t_m0_us: u32::MAX - 499, seq: 0, accel_x: 0, accel_y: 0, accel_z: 0, gyro_x: 0, gyro_y: 0, gyro_z: 0, temp_c: 0, flags: 0,
        };
        let mut b = a;
        b.t_m0_us = 500;
        assert!((b.dt_since(&a) - 0.001).abs() < 1e-12);
        a.t_m0_us = 3_600_000_000;
        assert!((a.t_m0_s() - 3600.0).abs() < 1e-9, "f64 keeps µs over an hour");
    }

    #[test]
    fn rejects_bad_magic() {
        let mut b = encode(&Msg::Ping, 0).unwrap();
        b[0] = 0x00;
        assert_eq!(decode(&b), Err(DecodeError::BadMagic));
    }

    #[test]
    fn rejects_bad_checksum() {
        let mut b = encode(&Msg::Ping, 0).unwrap();
        let last = b.len() - 1;
        b[last] ^= 0xFF;
        assert!(matches!(decode(&b), Err(DecodeError::Checksum { .. })));
    }

    #[test]
    fn rejects_truncated() {
        let b = encode(&Msg::ImuSample(ImuSample {
            t_m0_us: 0,
            seq: 0,
            accel_x: 0,
            accel_y: 0,
            accel_z: 0,
            gyro_x: 0,
            gyro_y: 0,
            gyro_z: 0,
            temp_c: 0,
            flags: 0,
        }), 0)
        .unwrap();
        assert_eq!(decode(&b[..HEADER_LEN - 1]), Err(DecodeError::Truncated));
        assert_eq!(decode(&b[..b.len() - 1]), Err(DecodeError::BadLength { expected: b.len(), got: b.len() - 1 }));
    }

    #[test]
    fn fixed_point_scales_are_exact() {
        let s = ImuSample {
            t_m0_us: 0,
            seq: 0,
            accel_x: 9807,
            accel_y: 0,
            accel_z: 0,
            gyro_x: 0,
            gyro_y: 0,
            gyro_z: 100000,
            temp_c: 3150,
            flags: 0,
        };
        let sample = s.to_sample();
        assert!((sample.lin_acc.x - 9.807).abs() < 1e-4);
        assert!((sample.ang_vel.z - 1.0).abs() < 1e-5);
        assert_eq!(s.t_m0_s(), 0.0);
        // to_obs wraps it as an Imu observation.
        assert!(matches!(s.to_obs(), sensor_merge::Obs::Imu(_)));
    }
}
