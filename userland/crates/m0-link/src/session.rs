//! The A7's side of the link to the M0, as a pure state machine: no I/O, no
//! clock. The daemon (`catalyst-m0`) feeds it the time, the bytes it read and
//! the outcome of opening the device, and carries out the [`Action`]s it asks
//! for. That keeps every decision (when to open, when to ping, when the link
//! counts as up or lost, what a round trip took) testable without a board.
//!
//! The handshake, as the firmware (`firmware/m0/app/link.c`) implements it:
//!
//! 1. The A7 speaks first. Nothing reaches the M0 until Linux kicks its
//!    mailbox, and Linux only kicks when it has something for the M0: our
//!    first frame (a `PING` to the M0's endpoint, address 30) is that kick.
//!    The M0 brings rpmsg-lite up on it (`link_ups` 0 → 1) and announces the
//!    endpoint `rpmsg-raw` (state `linked`). That first frame itself arrives
//!    before the endpoint exists and is dropped, so pings repeat.
//! 2. The next frame reaches the endpoint; its source address is how the M0
//!    learns where the A7 is (`a7_addr`, 0 until then). It answers `PING`
//!    with `TELEMETRY`. The first valid frame from the M0 = link up here.
//! 3. The M0 stops sending after 3 s without a frame from the A7, so a
//!    linked A7 sends a `TIME_SYNC` every second; its `TIME_SYNC_RESP`
//!    echoes our timestamp, which gives the round trip.
//! 4. No valid frame from the M0 for [`LINK_TIMEOUT`] = link lost: back to
//!    pinging. A device that fails or vanishes = closed: reopen with backoff.

use crate::{decode, Msg, Telemetry, TimeSync};

const MS: u64 = 1_000_000;

/// Pings while waiting for the M0, at first: one a second.
pub const PING_FAST_NS: u64 = 1000 * MS;
/// How many fast pings before slowing down.
pub const FAST_PINGS: u32 = 10;
/// Then one every 5 s: each unanswered frame holds one of Linux's 64 rpmsg
/// transmit buffers until the M0 comes up, so a missing M0 must not use
/// them up quickly (64 last about 4.5 minutes at this pace).
pub const PING_SLOW_NS: u64 = 5000 * MS;
/// A linked A7 sends a `TIME_SYNC` this often; the M0 gives up after 3 s.
pub const KEEPALIVE_NS: u64 = 1000 * MS;
/// No valid frame from the M0 for this long: the link is lost. The M0
/// streams `TELEMETRY` at 10 Hz while linked, so 3 s is 30 missed frames.
pub const LINK_TIMEOUT_NS: u64 = 3000 * MS;
/// A `TIME_SYNC` unanswered this long is given up on.
pub const SYNC_TIMEOUT_NS: u64 = 500 * MS;
/// Reopening the device: first after this, doubling up to [`REOPEN_MAX_NS`].
pub const REOPEN_MIN_NS: u64 = 1000 * MS;
pub const REOPEN_MAX_NS: u64 = 30_000 * MS;
/// At most this many `TIME_SYNC`s waiting for an answer at once.
pub const MAX_OUTSTANDING: usize = 8;

/// Where the link is, as the status page shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkState {
    /// No endpoint device open (none could be made, or it went away).
    NoDevice,
    /// The device is open; pinging, no answer yet.
    Handshaking,
    /// The M0 answers.
    Linked,
}

impl LinkState {
    pub fn as_str(self) -> &'static str {
        match self {
            LinkState::NoDevice => "no-device",
            LinkState::Handshaking => "handshaking",
            LinkState::Linked => "linked",
        }
    }
}

/// What the session wants done next.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Open (or create) the endpoint device; report with [`Session::opened`]
    /// or [`Session::open_failed`].
    Open,
    /// Send this message; report with [`Session::sent`].
    Send(Msg),
}

/// Who asked for a `TIME_SYNC`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Keepalive,
    /// A `catalyst-m0 ping` client, by the daemon's id for it.
    Client(u64),
}

/// A round trip that completed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoundTrip {
    pub origin: Origin,
    pub rtt_ns: u64,
    /// The M0's clock when it answered, µs since it booted.
    pub t_m0_us: u32,
}

#[derive(Debug, Clone, Copy)]
struct Outstanding {
    t_a7_ns: u64,
    origin: Origin,
}

/// Why a client's ping could not be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PingRefused {
    NotLinked(LinkState),
    Busy,
}

/// The counters and last values the daemon writes for the status page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Stats {
    /// Times the device was opened.
    pub opens: u32,
    /// Times the link came up (first answer after open or after a loss).
    pub links: u32,
    pub tx_frames: u64,
    /// Sends that failed without closing the device (no buffer free).
    pub tx_busy: u64,
    pub rx_frames: u64,
    /// Frames that did not decode.
    pub rx_bad: u64,
    /// The last round trip, ns.
    pub rtt_ns: Option<u64>,
    /// The M0's own report, from its last `TELEMETRY`.
    pub telemetry: Option<Telemetry>,
    /// The last `ERROR` code the M0 sent.
    pub last_error_code: Option<u8>,
}

/// The link's state machine. Times are nanoseconds on any monotonic clock;
/// `TIME_SYNC` carries them to the M0 and back, which only echoes them.
#[derive(Debug, Clone)]
pub struct Session {
    state: LinkState,
    since_ns: u64,
    next_open_ns: u64,
    backoff_ns: u64,
    next_tx_ns: u64,
    pings: u32,
    last_rx_ns: u64,
    outstanding: Vec<Outstanding>,
    stats: Stats,
}

impl Session {
    pub fn new(now_ns: u64) -> Self {
        Session {
            state: LinkState::NoDevice,
            since_ns: now_ns,
            next_open_ns: now_ns,
            backoff_ns: REOPEN_MIN_NS,
            next_tx_ns: now_ns,
            pings: 0,
            last_rx_ns: now_ns,
            outstanding: Vec::new(),
            stats: Stats::default(),
        }
    }

    pub fn state(&self) -> LinkState {
        self.state
    }

    /// When the current state began.
    pub fn since_ns(&self) -> u64 {
        self.since_ns
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// When the last valid frame from the M0 arrived (meaningful once linked).
    pub fn last_rx_ns(&self) -> u64 {
        self.last_rx_ns
    }

    fn set_state(&mut self, s: LinkState, now_ns: u64) {
        if self.state != s {
            self.state = s;
            self.since_ns = now_ns;
        }
    }

    /// The next thing to do now, if any. Call until it returns `None`.
    pub fn poll(&mut self, now_ns: u64) -> Option<Action> {
        match self.state {
            LinkState::NoDevice => {
                if now_ns >= self.next_open_ns {
                    // Not again until told how it went (or the backoff passes).
                    self.next_open_ns = now_ns.saturating_add(self.backoff_ns);
                    return Some(Action::Open);
                }
                None
            }
            LinkState::Handshaking => {
                if now_ns >= self.next_tx_ns {
                    self.pings = self.pings.saturating_add(1);
                    let gap = if self.pings < FAST_PINGS { PING_FAST_NS } else { PING_SLOW_NS };
                    self.next_tx_ns = now_ns.saturating_add(gap);
                    return Some(Action::Send(Msg::Ping));
                }
                None
            }
            LinkState::Linked => {
                if now_ns.saturating_sub(self.last_rx_ns) > LINK_TIMEOUT_NS {
                    self.set_state(LinkState::Handshaking, now_ns);
                    self.pings = 0;
                    self.next_tx_ns = now_ns;
                    return self.poll(now_ns);
                }
                if now_ns >= self.next_tx_ns {
                    self.next_tx_ns = now_ns.saturating_add(KEEPALIVE_NS);
                    if let Some(t) = self.track(now_ns, Origin::Keepalive) {
                        return Some(Action::Send(Msg::TimeSync(TimeSync { t_a7_ns: t, t_m0_echo: 0 })));
                    }
                    // Too many unanswered: still keep the M0 talking.
                    return Some(Action::Send(Msg::Ping));
                }
                None
            }
        }
    }

    /// Record a `TIME_SYNC` about to leave; its timestamp is unique among
    /// those outstanding. `None` when [`MAX_OUTSTANDING`] are already waiting.
    fn track(&mut self, now_ns: u64, origin: Origin) -> Option<u64> {
        if self.outstanding.len() >= MAX_OUTSTANDING {
            return None;
        }
        let mut t = now_ns;
        while self.outstanding.iter().any(|o| o.t_a7_ns == t) {
            t = t.wrapping_add(1);
        }
        self.outstanding.push(Outstanding { t_a7_ns: t, origin });
        Some(t)
    }

    /// When the next timed event is due, so the daemon can sleep until then.
    pub fn next_deadline_ns(&self) -> u64 {
        let base = match self.state {
            LinkState::NoDevice => self.next_open_ns,
            LinkState::Handshaking => self.next_tx_ns,
            LinkState::Linked => self.next_tx_ns.min(self.last_rx_ns.saturating_add(LINK_TIMEOUT_NS + 1)),
        };
        self.outstanding
            .iter()
            .map(|o| o.t_a7_ns.saturating_add(SYNC_TIMEOUT_NS))
            .fold(base, u64::min)
    }

    /// The device is open: start the handshake.
    pub fn opened(&mut self, now_ns: u64) {
        self.stats.opens = self.stats.opens.saturating_add(1);
        self.set_state(LinkState::Handshaking, now_ns);
        self.pings = 0;
        self.next_tx_ns = now_ns;
    }

    /// Opening failed: try again later, waiting longer each time.
    pub fn open_failed(&mut self, now_ns: u64) {
        self.next_open_ns = now_ns.saturating_add(self.backoff_ns);
        self.backoff_ns = (self.backoff_ns * 2).min(REOPEN_MAX_NS);
    }

    /// The device failed or went away. Returns the clients still waiting
    /// for an answer, to be told it will not come.
    pub fn closed(&mut self, now_ns: u64) -> Vec<u64> {
        self.set_state(LinkState::NoDevice, now_ns);
        self.next_open_ns = now_ns.saturating_add(self.backoff_ns);
        self.backoff_ns = (self.backoff_ns * 2).min(REOPEN_MAX_NS);
        self.drain_clients()
    }

    fn drain_clients(&mut self) -> Vec<u64> {
        self.outstanding
            .drain(..)
            .filter_map(|o| match o.origin {
                Origin::Client(id) => Some(id),
                Origin::Keepalive => None,
            })
            .collect()
    }

    /// How a send went: `true` sent, `false` no buffer free (the device stays
    /// open; a real failure is [`closed`](Self::closed)).
    pub fn sent(&mut self, ok: bool) {
        if ok {
            self.stats.tx_frames += 1;
        } else {
            self.stats.tx_busy += 1;
        }
    }

    /// A frame read from the device. Returns the round trip it completes, if
    /// it is the answer to one of our `TIME_SYNC`s.
    pub fn received(&mut self, now_ns: u64, bytes: &[u8]) -> Option<RoundTrip> {
        let Ok(frame) = decode(bytes) else {
            self.stats.rx_bad += 1;
            return None;
        };
        if !frame_type_is_from_m0(&frame.msg) {
            // Our own type coming back would be a loop or a misrouted
            // endpoint, not the M0: it does not count as an answer.
            self.stats.rx_bad += 1;
            return None;
        }
        self.stats.rx_frames += 1;
        self.last_rx_ns = now_ns;
        if self.state != LinkState::Linked {
            self.set_state(LinkState::Linked, now_ns);
            self.stats.links = self.stats.links.saturating_add(1);
            self.backoff_ns = REOPEN_MIN_NS;
            // Measure a round trip straight away.
            self.next_tx_ns = now_ns;
        }
        match frame.msg {
            Msg::Telemetry(t) => {
                self.stats.telemetry = Some(t);
                None
            }
            Msg::Error(e) => {
                self.stats.last_error_code = Some(e.code);
                None
            }
            Msg::TimeSyncResp(r) => {
                let i = self.outstanding.iter().position(|o| o.t_a7_ns == r.t_a7_echo)?;
                let o = self.outstanding.swap_remove(i);
                let rtt_ns = now_ns.saturating_sub(o.t_a7_ns);
                self.stats.rtt_ns = Some(rtt_ns);
                Some(RoundTrip { origin: o.origin, rtt_ns, t_m0_us: r.t_m0_us })
            }
            _ => None,
        }
    }

    /// A client asks for a round trip. Returns the `TIME_SYNC` to send.
    pub fn client_ping(&mut self, now_ns: u64, id: u64) -> Result<Msg, PingRefused> {
        if self.state != LinkState::Linked {
            return Err(PingRefused::NotLinked(self.state));
        }
        let t = self.track(now_ns, Origin::Client(id)).ok_or(PingRefused::Busy)?;
        Ok(Msg::TimeSync(TimeSync { t_a7_ns: t, t_m0_echo: 0 }))
    }

    /// Forget `TIME_SYNC`s unanswered for [`SYNC_TIMEOUT_NS`]; returns the
    /// clients among them, to be told there was no answer.
    pub fn expire(&mut self, now_ns: u64) -> Vec<u64> {
        let mut gone = Vec::new();
        self.outstanding.retain(|o| {
            let keep = now_ns.saturating_sub(o.t_a7_ns) < SYNC_TIMEOUT_NS;
            if !keep {
                if let Origin::Client(id) = o.origin {
                    gone.push(id);
                }
            }
            keep
        });
        gone
    }

    /// The daemon's run file (`/run/catalyst/m0`): `key=value` lines, the
    /// same shape as `/run/catalyst/can`. `wall_s` is the Unix time now,
    /// written as `updated` so a reader can tell a dead daemon's file.
    pub fn status_text(&self, now_ns: u64, wall_s: u64, device: &str) -> String {
        let s = &self.stats;
        let mut out = String::new();
        let mut kv = |k: &str, v: String| {
            out.push_str(k);
            out.push('=');
            out.push_str(&v);
            out.push('\n');
        };
        kv("state", self.state.as_str().into());
        kv("for_s", (now_ns.saturating_sub(self.since_ns) / 1_000_000_000).to_string());
        kv("device", if device.is_empty() { "none".into() } else { device.into() });
        kv("opens", s.opens.to_string());
        kv("links", s.links.to_string());
        kv("tx_frames", s.tx_frames.to_string());
        kv("tx_busy", s.tx_busy.to_string());
        kv("rx_frames", s.rx_frames.to_string());
        kv("rx_bad", s.rx_bad.to_string());
        kv("rtt_us", s.rtt_ns.map(|n| (n / 1000).to_string()).unwrap_or_default());
        kv(
            "last_rx_ms",
            if s.rx_frames > 0 { (now_ns.saturating_sub(self.last_rx_ns) / 1_000_000).to_string() } else { String::new() },
        );
        kv("m0_state", s.telemetry.map(|t| t.state.to_string()).unwrap_or_default());
        kv("m0_load_pct", s.telemetry.map(|t| t.cpu_load_pct.to_string()).unwrap_or_default());
        kv("m0_error", s.last_error_code.map(|c| format!("0x{c:02x}")).unwrap_or_default());
        kv("updated", wall_s.to_string());
        out
    }
}

fn frame_type_is_from_m0(m: &Msg) -> bool {
    matches!(
        m,
        Msg::ImuSample(_) | Msg::EncoderTick(_) | Msg::Telemetry(_) | Msg::Error(_) | Msg::AckM0(_) | Msg::TimeSyncResp(_)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{encode, ErrorReport, TimeSyncResp};

    const S: u64 = 1_000_000_000;

    fn telemetry() -> Vec<u8> {
        encode(
            &Msg::Telemetry(Telemetry {
                t_m0_us: 5,
                state: 0,
                cpu_load_pct: 3,
                imu_hz: 0,
                enc_hz: 0,
                dropped: 0,
                overrun: 0,
                temp_m0_c: -32768,
            }),
            0,
        )
        .unwrap()
    }

    fn resp(echo: u64) -> Vec<u8> {
        encode(&Msg::TimeSyncResp(TimeSyncResp { t_m0_us: 77, t_a7_echo: echo }), 1).unwrap()
    }

    fn drain(s: &mut Session, now: u64) -> Vec<Action> {
        let mut v = Vec::new();
        while let Some(a) = s.poll(now) {
            v.push(a);
            assert!(v.len() < 10, "poll must settle");
        }
        v
    }

    #[test]
    fn opens_first_then_pings_until_the_m0_answers() {
        let mut s = Session::new(0);
        assert_eq!(s.state(), LinkState::NoDevice);
        assert_eq!(drain(&mut s, 0), [Action::Open]);
        assert!(drain(&mut s, 0).is_empty(), "one open at a time");
        s.opened(0);
        assert_eq!(s.state(), LinkState::Handshaking);
        // The A7 speaks first: a PING straight away.
        assert_eq!(drain(&mut s, 0), [Action::Send(Msg::Ping)]);
        s.sent(true);
        assert!(drain(&mut s, S / 2).is_empty());
        assert_eq!(drain(&mut s, S), [Action::Send(Msg::Ping)], "repeats: the first one is dropped by the M0");
        // The answer: linked.
        assert_eq!(s.received(S + 1000, &telemetry()), None);
        assert_eq!(s.state(), LinkState::Linked);
        assert_eq!(s.stats().links, 1);
        assert_eq!(s.stats().telemetry.unwrap().cpu_load_pct, 3);
    }

    #[test]
    fn handshake_pings_slow_down_to_spare_linux_buffers() {
        let mut s = Session::new(0);
        drain(&mut s, 0);
        s.opened(0);
        let mut t = 0;
        let mut times = Vec::new();
        while times.len() < 14 {
            if s.poll(t) == Some(Action::Send(Msg::Ping)) {
                times.push(t);
            }
            t += S / 10;
        }
        let gaps: Vec<u64> = times.windows(2).map(|w| (w[1] - w[0] + S / 20) / S).collect();
        assert_eq!(&gaps[..9], &[1; 9], "{gaps:?}");
        assert!(gaps[9..].iter().all(|&g| g == 5), "{gaps:?}");
        // 64 transmit buffers last minutes, not seconds.
        const { assert!(PING_FAST_NS * FAST_PINGS as u64 + PING_SLOW_NS * (64 - FAST_PINGS as u64) > 240 * S) };
    }

    #[test]
    fn keepalive_measures_the_round_trip_inside_the_m0_silence_window() {
        let mut s = Session::new(0);
        drain(&mut s, 0);
        s.opened(0);
        drain(&mut s, 0);
        s.received(10, &telemetry());
        let a = drain(&mut s, 10);
        let [Action::Send(Msg::TimeSync(ts))] = a.as_slice() else { panic!("{a:?}") };
        assert_eq!(ts.t_a7_ns, 10);
        let rt = s.received(10 + 850_000, &resp(10)).expect("matches");
        assert_eq!(rt, RoundTrip { origin: Origin::Keepalive, rtt_ns: 850_000, t_m0_us: 77 });
        assert_eq!(s.stats().rtt_ns, Some(850_000));
        // Next keepalive a second later: well inside the M0's 3 s.
        assert!(drain(&mut s, S).is_empty());
        const { assert!(KEEPALIVE_NS * 2 < 3 * S) };
        assert!(matches!(drain(&mut s, S + 10).as_slice(), [Action::Send(Msg::TimeSync(_))]));
        // An echo nobody asked for is no round trip.
        assert_eq!(s.received(S + 20, &resp(12345)), None);
    }

    #[test]
    fn silence_drops_back_to_handshaking_and_answers_relink() {
        let mut s = Session::new(0);
        drain(&mut s, 0);
        s.opened(0);
        drain(&mut s, 0);
        s.received(0, &telemetry());
        drain(&mut s, 0);
        s.received(2 * S, &telemetry());
        assert_eq!(s.state(), LinkState::Linked);
        drain(&mut s, 2 * S + LINK_TIMEOUT_NS);
        assert_eq!(s.state(), LinkState::Linked, "exactly the timeout is not yet lost");
        let a = drain(&mut s, 2 * S + LINK_TIMEOUT_NS + 1);
        assert_eq!(s.state(), LinkState::Handshaking);
        assert_eq!(a, [Action::Send(Msg::Ping)], "pings again at once");
        s.received(6 * S, &telemetry());
        assert_eq!(s.state(), LinkState::Linked);
        assert_eq!(s.stats().links, 2);
    }

    #[test]
    fn a_vanished_device_reopens_with_backoff_and_fails_waiting_clients() {
        let mut s = Session::new(0);
        drain(&mut s, 0);
        s.open_failed(0);
        assert!(drain(&mut s, S / 2).is_empty());
        assert_eq!(drain(&mut s, S), [Action::Open]);
        s.open_failed(S);
        assert!(drain(&mut s, 2 * S).is_empty(), "backoff doubled to 2 s");
        assert_eq!(drain(&mut s, 3 * S), [Action::Open]);
        s.opened(3 * S);
        drain(&mut s, 3 * S);
        s.received(3 * S, &telemetry());
        drain(&mut s, 3 * S);
        let Ok(Msg::TimeSync(_)) = s.client_ping(3 * S + 5, 42) else { panic!() };
        let failed = s.closed(4 * S);
        assert_eq!(failed, [42]);
        assert_eq!(s.state(), LinkState::NoDevice);
        // Linking reset the backoff, so the reopen comes a second later.
        assert!(drain(&mut s, 4 * S + S / 2).is_empty());
        assert_eq!(drain(&mut s, 5 * S), [Action::Open]);
        // Backoff never exceeds the cap.
        for i in 0..20 {
            s.open_failed(i);
        }
        assert!(s.backoff_ns <= REOPEN_MAX_NS);
    }

    #[test]
    fn client_pings_need_a_link_and_are_matched_by_echo() {
        let mut s = Session::new(0);
        assert_eq!(s.client_ping(0, 1), Err(PingRefused::NotLinked(LinkState::NoDevice)));
        drain(&mut s, 0);
        s.opened(0);
        assert_eq!(s.client_ping(0, 1), Err(PingRefused::NotLinked(LinkState::Handshaking)));
        drain(&mut s, 0);
        s.received(100, &telemetry());
        let keep = drain(&mut s, 100);
        let [Action::Send(Msg::TimeSync(k))] = keep.as_slice() else { panic!() };
        // Same instant as the keepalive: still a distinct timestamp.
        let Ok(Msg::TimeSync(c)) = s.client_ping(100, 7) else { panic!() };
        assert_ne!(c.t_a7_ns, k.t_a7_ns);
        let rt = s.received(400_100, &resp(c.t_a7_ns)).unwrap();
        assert_eq!(rt.origin, Origin::Client(7));
        // Unanswered ones expire, and their clients are named.
        let Ok(Msg::TimeSync(_)) = s.client_ping(S, 8) else { panic!() };
        assert!(s.expire(S + SYNC_TIMEOUT_NS - 1).is_empty());
        assert_eq!(s.expire(S + SYNC_TIMEOUT_NS), [8]);
        // A bounded number wait at once.
        for i in 0..MAX_OUTSTANDING as u64 {
            let _ = s.client_ping(2 * S, 100 + i);
        }
        assert_eq!(s.client_ping(2 * S, 999), Err(PingRefused::Busy));
    }

    #[test]
    fn garbage_and_our_own_frames_do_not_count_as_the_m0() {
        let mut s = Session::new(0);
        drain(&mut s, 0);
        s.opened(0);
        assert_eq!(s.received(1, b"not a frame"), None);
        assert_eq!(s.received(1, &encode(&Msg::Ping, 0).unwrap()), None);
        assert_eq!(s.state(), LinkState::Handshaking);
        assert_eq!(s.stats().rx_bad, 2);
        s.received(2, &encode(&Msg::Error(ErrorReport { t_m0_us: 0, code: 0x06, sub: 0, detail: 120 }), 0).unwrap());
        assert_eq!(s.state(), LinkState::Linked, "any valid M0 frame is an answer");
        assert_eq!(s.stats().last_error_code, Some(0x06));
    }

    #[test]
    fn deadline_is_the_earliest_pending_event() {
        let mut s = Session::new(0);
        assert_eq!(s.next_deadline_ns(), 0);
        drain(&mut s, 0);
        s.opened(0);
        drain(&mut s, 0);
        assert_eq!(s.next_deadline_ns(), PING_FAST_NS);
        s.received(10, &telemetry());
        drain(&mut s, 10);
        // Keepalive at 10 + 1 s, the sync expires at 10 + 0.5 s.
        assert_eq!(s.next_deadline_ns(), 10 + SYNC_TIMEOUT_NS);
        s.expire(10 + SYNC_TIMEOUT_NS);
        assert_eq!(s.next_deadline_ns(), 10 + KEEPALIVE_NS);
    }

    #[test]
    fn run_file_has_the_keys_the_status_page_reads() {
        let mut s = Session::new(0);
        drain(&mut s, 0);
        s.opened(0);
        drain(&mut s, 0);
        s.sent(true);
        s.received(S, &telemetry());
        drain(&mut s, S);
        s.received(S + 900_000, &resp(S));
        let text = s.status_text(3 * S, 1_700_000_000, "/dev/rpmsg1");
        let get = |k: &str| {
            text.lines().find_map(|l| l.strip_prefix(k).and_then(|r| r.strip_prefix('='))).map(str::to_string)
        };
        assert_eq!(get("state").as_deref(), Some("linked"));
        assert_eq!(get("device").as_deref(), Some("/dev/rpmsg1"));
        assert_eq!(get("links").as_deref(), Some("1"));
        assert_eq!(get("rtt_us").as_deref(), Some("900"));
        assert_eq!(get("for_s").as_deref(), Some("2"));
        assert_eq!(get("last_rx_ms").as_deref(), Some("1999"));
        assert_eq!(get("m0_load_pct").as_deref(), Some("3"));
        assert_eq!(get("updated").as_deref(), Some("1700000000"));
        let fresh = Session::new(0).status_text(0, 1, "");
        assert!(fresh.contains("state=no-device\n") && fresh.contains("device=none\n") && fresh.contains("rtt_us=\n"));
    }
}
