//! The Arc's CAN bus mode: classic or CAN FD, at which rates; how to set it
//! with iproute2, how to read the link back, and the state file the board's
//! CAN service writes so the rest of the system knows what it chose.
//!
//! Everything here is plain text in, plain text out: the probe binary
//! (`catalyst-can-probe`) does the I/O, this module and [`crate::probe`]
//! decide, so both are tested without a bus.
//!
//! # Bit timing on the Arc (RK3506, `rk3576_can` driver, 300 MHz CAN clock)
//!
//! The controller divides its 300 MHz clock by an even prescaler, so a time
//! quantum is a multiple of 6.67 ns. With the settings [`CanMode::ip_args`]
//! passes (nominal sample point 80 %, data 75 %, SJW as wide as the phase
//! segment), the kernel's bit-timing calculation gives:
//!
//! | phase | rate | prescaler | tq/bit | sample point | SJW | rate error |
//! |-------|------|-----------|--------|--------------|-----|-----------|
//! | nominal | 1 Mbit/s | 2 | 150 | 80.0 % | 30 | 0 |
//! | data | 2 Mbit/s | 10 | 15 | 73.3 % | 4 | 0 |
//! | data | 5 Mbit/s | 2 | 30 | 73.3 % | 8 | 0 |
//! | data | 8 Mbit/s | 2 | 19 | 73.6 % | 5 | −1.3 % (7.89 Mbit/s) |
//!
//! 8 Mbit/s cannot be made exactly from this clock (300 MHz / 2 / 8 MHz =
//! 18.75 tq): the nearest is 7.89 Mbit/s. The widest SJW (5 tq) absorbs that
//! in theory (10 bits × 1.3 % = 2.5 tq between resynchronising edges), but
//! it spends half the margin, so 8 Mbit/s is accepted only once the probe has
//! received error-free BRS frames at it. 2 and 5 Mbit/s are exact.
//!
//! Transmitter delay compensation: the driver turns it on by itself above
//! 2.2 Mbit/s with the offset at the data sample point; it offers no `tdcv` /
//! `tdco` to set, so `ip` is given none. The TCAN3413's loop delay is up to
//! 180 ns (210 ns at 1.8 V I/O), longer than a 5 Mbit/s bit (200 ns), which is
//! why compensation is needed there.

use std::fmt;

/// Nominal (arbitration) sample point, per mille: CiA 601-3's 80 %.
pub const NOMINAL_SAMPLE_POINT: u32 = 800;
/// Data-phase sample point, per mille.
pub const DATA_SAMPLE_POINT: u32 = 750;
/// SJW asked for; the kernel clamps it to the phase segment and the
/// controller's maximum (128 nominal, 16 data), which is the widest allowed.
pub const NOMINAL_SJW: u32 = 128;
pub const DATA_SJW: u32 = 16;
/// Bus-off recovery delay given to the kernel, in milliseconds.
pub const RESTART_MS: u32 = 100;

/// One way to run the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanMode {
    /// CAN 2.0 at one rate, FD off.
    Classic { bitrate: u32 },
    /// CAN FD: arbitration at `bitrate`, BRS data phases at `dbitrate`.
    Fd { bitrate: u32, dbitrate: u32 },
}

/// The modes `auto` tries, in order: the Systemcore's FD data rates fastest
/// first, then classic CAN. All at the FRC nominal rate of 1 Mbit/s.
pub const AUTO_CANDIDATES: [CanMode; 4] = [
    CanMode::Fd { bitrate: 1_000_000, dbitrate: 8_000_000 },
    CanMode::Fd { bitrate: 1_000_000, dbitrate: 5_000_000 },
    CanMode::Fd { bitrate: 1_000_000, dbitrate: 2_000_000 },
    CanMode::Classic { bitrate: 1_000_000 },
];

impl CanMode {
    pub fn bitrate(&self) -> u32 {
        match *self {
            CanMode::Classic { bitrate } | CanMode::Fd { bitrate, .. } => bitrate,
        }
    }

    pub fn dbitrate(&self) -> Option<u32> {
        match *self {
            CanMode::Classic { .. } => None,
            CanMode::Fd { dbitrate, .. } => Some(dbitrate),
        }
    }

    pub fn is_fd(&self) -> bool {
        matches!(self, CanMode::Fd { .. })
    }

    /// The arguments after `ip link set <iface>` that set this mode, with
    /// listen-only on (never ACKs, never sends: for probing) or off. Every
    /// flag is given explicitly, because `ip` leaves out-of-command flags as
    /// they were.
    pub fn ip_args(&self, listen_only: bool) -> Vec<String> {
        let mut a: Vec<String> = vec!["type".into(), "can".into()];
        let mut push = |k: &str, v: String| {
            a.push(k.into());
            a.push(v);
        };
        push("bitrate", self.bitrate().to_string());
        push("sample-point", per_mille(NOMINAL_SAMPLE_POINT));
        push("sjw", NOMINAL_SJW.to_string());
        match self.dbitrate() {
            Some(d) => {
                push("dbitrate", d.to_string());
                push("dsample-point", per_mille(DATA_SAMPLE_POINT));
                push("dsjw", DATA_SJW.to_string());
                push("fd", "on".into());
            }
            None => push("fd", "off".into()),
        }
        push("listen-only", if listen_only { "on" } else { "off" }.into());
        push("restart-ms", RESTART_MS.to_string());
        a
    }

    /// `1000000 5000000` or `1000000`: the config file's spelling.
    pub fn rates(&self) -> String {
        match self.dbitrate() {
            Some(d) => format!("{} {d}", self.bitrate()),
            None => self.bitrate().to_string(),
        }
    }
}

impl fmt::Display for CanMode {
    /// `1000000/5000000 FD` or `1000000 classic`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.dbitrate() {
            Some(d) => write!(f, "{}/{d} FD", self.bitrate()),
            None => write!(f, "{} classic", self.bitrate()),
        }
    }
}

fn per_mille(v: u32) -> String {
    format!("{}.{:03}", v / 1000, v % 1000)
}

/// What `/data/catalyst/can` asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CanSetting {
    /// Leave the bus down.
    Off,
    /// Find the robot's rates (the default: no file, an empty one, `auto`).
    Auto,
    /// Exactly this, no probing.
    Fixed(CanMode),
}

/// Rates outside these are refused: below 10 kbit/s nothing in FRC runs,
/// above 1 Mbit/s nominal is not CAN, above 8 Mbit/s data the transceiver
/// is out of its rating.
pub const MIN_BITRATE: u32 = 10_000;
pub const MAX_BITRATE: u32 = 1_000_000;
pub const MAX_DBITRATE: u32 = 8_000_000;

impl CanSetting {
    /// Read the config file's text: its first non-comment line.
    ///
    /// ```text
    /// auto                 (or nothing) probe for the robot's rates
    /// off                  leave can0 down
    /// 1000000              classic CAN at 1 Mbit/s
    /// 1000000 5000000      CAN FD, data phase at 5 Mbit/s
    /// ```
    pub fn parse(text: &str) -> Result<Self, String> {
        let line = text
            .lines()
            .map(|l| l.split('#').next().unwrap_or("").trim())
            .find(|l| !l.is_empty())
            .unwrap_or("");
        let words: Vec<&str> = line.split_whitespace().collect();
        let rate = |w: &str, max: u32, what: &str| -> Result<u32, String> {
            let v: u32 = w.parse().map_err(|_| format!("{what} `{w}` is not a number of bit/s"))?;
            if !(MIN_BITRATE..=max).contains(&v) {
                return Err(format!("{what} {v} is outside {MIN_BITRATE}..={max} bit/s"));
            }
            Ok(v)
        };
        match words.as_slice() {
            [] | ["auto"] => Ok(CanSetting::Auto),
            ["off"] => Ok(CanSetting::Off),
            [b] => Ok(CanSetting::Fixed(CanMode::Classic { bitrate: rate(b, MAX_BITRATE, "bitrate")? })),
            [b, d] => {
                let bitrate = rate(b, MAX_BITRATE, "bitrate")?;
                let dbitrate = rate(d, MAX_DBITRATE, "data bitrate")?;
                if dbitrate < bitrate {
                    return Err(format!("data bitrate {dbitrate} is below the bitrate {bitrate}"));
                }
                Ok(CanSetting::Fixed(CanMode::Fd { bitrate, dbitrate }))
            }
            _ => Err(format!("`{line}` is not auto, off, `<bitrate>` or `<bitrate> <data bitrate>`")),
        }
    }
}

// ---------------------------------------------------------------------------
// Reading the link back: `ip -details -statistics link show can0`
// ---------------------------------------------------------------------------

/// What `ip -details -statistics link show <can>` says, the parts the
/// probe and the status line use. Missing parts stay `None` / 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkStats {
    /// The interface is up (`UP` among its flags).
    pub up: bool,
    /// `ERROR-ACTIVE`, `ERROR-WARNING`, `ERROR-PASSIVE`, `BUS-OFF`, `STOPPED`.
    pub state: Option<String>,
    /// The controller-mode flags, e.g. `LISTEN-ONLY`, `FD`.
    pub ctrlmode: Vec<String>,
    pub bitrate: Option<u32>,
    pub dbitrate: Option<u32>,
    /// The controller's transmit / receive error counters, when the driver
    /// reports them (the RK3506's does).
    pub tx_error_counter: Option<u32>,
    pub rx_error_counter: Option<u32>,
    pub restarts: u64,
    pub bus_errors: u64,
    pub error_warning: u64,
    pub error_passive: u64,
    pub bus_off: u64,
    pub rx_packets: u64,
    pub rx_errors: u64,
    pub tx_packets: u64,
    pub tx_errors: u64,
}

impl LinkStats {
    /// Parse the command's output. Works with the iproute2 versions that
    /// print `RX: bytes packets errors …` and `RX:  bytes packets errors …`.
    pub fn parse(text: &str) -> Self {
        let mut s = LinkStats::default();
        let lines: Vec<&str> = text.lines().collect();
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i].trim();
            let words: Vec<&str> = line.split_whitespace().collect();
            if i == 0 {
                if let Some(flags) = line.split('<').nth(1).and_then(|r| r.split('>').next()) {
                    s.up = flags.split(',').any(|f| f == "UP");
                }
            }
            if words.first() == Some(&"can") {
                // can <LISTEN-ONLY,FD> state ERROR-ACTIVE (berr-counter tx 0 rx 0) restart-ms 100
                if let Some(flags) = words.get(1).and_then(|w| w.strip_prefix('<')).and_then(|w| w.strip_suffix('>')) {
                    s.ctrlmode = flags.split(',').filter(|f| !f.is_empty()).map(str::to_owned).collect();
                }
                s.state = after(&words, "state").map(str::to_owned);
                if let Some(at) = words.iter().position(|w| *w == "(berr-counter") {
                    s.tx_error_counter = after(&words[at..], "tx").and_then(|v| v.parse().ok());
                    s.rx_error_counter = after(&words[at..], "rx").and_then(|v| v.trim_end_matches(')').parse().ok());
                }
            } else if words.first() == Some(&"bitrate") {
                s.bitrate = words.get(1).and_then(|v| v.parse().ok());
            } else if words.first() == Some(&"dbitrate") {
                s.dbitrate = words.get(1).and_then(|v| v.parse().ok());
            } else if words.first() == Some(&"re-started") {
                let values = numbers(lines.get(i + 1).copied().unwrap_or(""));
                for (name, v) in words.iter().zip(values) {
                    match *name {
                        "re-started" => s.restarts = v,
                        "bus-errors" => s.bus_errors = v,
                        "error-warn" => s.error_warning = v,
                        "error-pass" => s.error_passive = v,
                        "bus-off" => s.bus_off = v,
                        _ => {}
                    }
                }
                i += 1;
            } else if matches!(words.first(), Some(&"RX:") | Some(&"TX:")) {
                let rx = words[0] == "RX:";
                let values = numbers(lines.get(i + 1).copied().unwrap_or(""));
                for (name, v) in words[1..].iter().zip(values) {
                    match (rx, *name) {
                        (true, "packets") => s.rx_packets = v,
                        (true, "errors") => s.rx_errors = v,
                        (false, "packets") => s.tx_packets = v,
                        (false, "errors") => s.tx_errors = v,
                        _ => {}
                    }
                }
                i += 1;
            }
            i += 1;
        }
        s
    }

    pub fn listen_only(&self) -> bool {
        self.ctrlmode.iter().any(|f| f == "LISTEN-ONLY")
    }

    pub fn fd(&self) -> bool {
        self.ctrlmode.iter().any(|f| f == "FD")
    }

    /// The controller is error-active (or has not said otherwise).
    pub fn healthy(&self) -> bool {
        matches!(self.state.as_deref(), None | Some("ERROR-ACTIVE"))
    }

    /// The mode the link is set to, from its rates and flags.
    pub fn mode(&self) -> Option<CanMode> {
        let bitrate = self.bitrate?;
        Some(match (self.fd(), self.dbitrate) {
            (true, Some(dbitrate)) => CanMode::Fd { bitrate, dbitrate },
            _ => CanMode::Classic { bitrate },
        })
    }
}

fn after<'a>(words: &[&'a str], key: &str) -> Option<&'a str> {
    words.iter().position(|w| *w == key).and_then(|p| words.get(p + 1)).copied()
}

fn numbers(line: &str) -> Vec<u64> {
    line.split_whitespace().map_while(|w| w.parse().ok()).collect()
}

// ---------------------------------------------------------------------------
// The state file (/run/catalyst/can)
// ---------------------------------------------------------------------------

/// Where the CAN service says what it chose.
pub const STATE_PATH: &str = "/run/catalyst/can";
/// Where the setting lives.
pub const CONFIG_PATH: &str = "/data/catalyst/can";

/// How far the CAN service has got.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// The setting is off: can0 is down.
    Off,
    /// A fixed setting from the config, applied as is.
    Fixed,
    /// `auto`, still trying modes in listen-only.
    Probing,
    /// `auto`, the nominal rate is known but not the data rate: listening only.
    Holding,
    /// `auto`, the robot's mode found and set (no longer listen-only).
    Found,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Off => "off",
            Phase::Fixed => "fixed",
            Phase::Probing => "probing",
            Phase::Holding => "holding",
            Phase::Found => "found",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "off" => Phase::Off,
            "fixed" => Phase::Fixed,
            "probing" => Phase::Probing,
            "holding" => Phase::Holding,
            "found" => Phase::Found,
            _ => return None,
        })
    }
}

/// The state file's contents: `key=value` lines a shell reads with `sed`.
///
/// ```text
/// phase=found
/// mode=fd
/// bitrate=1000000
/// dbitrate=5000000
/// listen_only=no
/// since=1700000000
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusState {
    pub phase: Phase,
    /// The mode set now (`None` when off).
    pub mode: Option<CanMode>,
    pub listen_only: bool,
    /// Unix seconds of the last change.
    pub since_s: u64,
}

impl BusState {
    pub fn to_text(&self) -> String {
        let mut out = format!("phase={}\n", self.phase.name());
        match self.mode {
            Some(m) => {
                out += &format!("mode={}\nbitrate={}\n", if m.is_fd() { "fd" } else { "classic" }, m.bitrate());
                if let Some(d) = m.dbitrate() {
                    out += &format!("dbitrate={d}\n");
                }
            }
            None => out += "mode=off\n",
        }
        out += &format!("listen_only={}\nsince={}\n", if self.listen_only { "yes" } else { "no" }, self.since_s);
        out
    }

    pub fn parse(text: &str) -> Option<Self> {
        let get = |key: &str| {
            text.lines().find_map(|l| l.trim().strip_prefix(key).and_then(|r| r.strip_prefix('=')))
        };
        let phase = Phase::parse(get("phase")?)?;
        let bitrate = get("bitrate").and_then(|v| v.parse().ok());
        let mode = match (get("mode")?, bitrate) {
            ("off", _) => None,
            ("classic", Some(bitrate)) => Some(CanMode::Classic { bitrate }),
            ("fd", Some(bitrate)) => Some(CanMode::Fd { bitrate, dbitrate: get("dbitrate")?.parse().ok()? }),
            _ => return None,
        };
        Some(Self {
            phase,
            mode,
            listen_only: get("listen_only") == Some("yes"),
            since_s: get("since").and_then(|v| v.parse().ok()).unwrap_or(0),
        })
    }

    /// The state the board's CAN service wrote, if it is running.
    pub fn current() -> Option<Self> {
        Self::parse(&std::fs::read_to_string(STATE_PATH).ok()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FD: CanMode = CanMode::Fd { bitrate: 1_000_000, dbitrate: 5_000_000 };

    #[test]
    fn ip_args_set_every_flag() {
        assert_eq!(
            FD.ip_args(true).join(" "),
            "type can bitrate 1000000 sample-point 0.800 sjw 128 dbitrate 5000000 dsample-point 0.750 dsjw 16 fd on listen-only on restart-ms 100"
        );
        assert_eq!(
            CanMode::Classic { bitrate: 1_000_000 }.ip_args(false).join(" "),
            "type can bitrate 1000000 sample-point 0.800 sjw 128 fd off listen-only off restart-ms 100"
        );
    }

    #[test]
    fn the_auto_candidates_try_fd_fastest_first_then_classic() {
        assert_eq!(AUTO_CANDIDATES.iter().filter_map(|m| m.dbitrate()).collect::<Vec<_>>(), [8_000_000, 5_000_000, 2_000_000]);
        assert_eq!(AUTO_CANDIDATES[3], CanMode::Classic { bitrate: 1_000_000 });
        assert!(AUTO_CANDIDATES.iter().all(|m| m.bitrate() == 1_000_000));
    }

    #[test]
    fn settings_parse() {
        assert_eq!(CanSetting::parse(""), Ok(CanSetting::Auto));
        assert_eq!(CanSetting::parse("# just a comment\n\n"), Ok(CanSetting::Auto));
        assert_eq!(CanSetting::parse("auto\n"), Ok(CanSetting::Auto));
        assert_eq!(CanSetting::parse(" off "), Ok(CanSetting::Off));
        assert_eq!(CanSetting::parse("500000"), Ok(CanSetting::Fixed(CanMode::Classic { bitrate: 500_000 })));
        assert_eq!(CanSetting::parse("1000000 5000000 # robot"), Ok(CanSetting::Fixed(FD)));
        for bad in ["fast", "1000000 5M", "1 2 3", "2000000", "1000000 10000000", "1000000 500000", "5000"] {
            assert!(CanSetting::parse(bad).is_err(), "{bad:?}");
        }
        assert_eq!(FD.rates(), "1000000 5000000");
        assert_eq!(CanSetting::parse(&FD.rates()), Ok(CanSetting::Fixed(FD)));
    }

    const IP_FD: &str = "3: can0: <NOARP,UP,LOWER_UP,ECHO> mtu 72 qdisc pfifo_fast state UP mode DEFAULT group default qlen 256
    link/can  promiscuity 0 allmulti 0 minmtu 0 maxmtu 0
    can <LISTEN-ONLY,FD> state ERROR-PASSIVE (berr-counter tx 0 rx 135) restart-ms 100
	  bitrate 1000000 sample-point 0.800
	  tq 6 prop-seg 59 phase-seg1 60 phase-seg2 30 sjw 30 brp 2
	  rockchip_canfd: tseg1 1..128 tseg2 1..128 sjw 1..128 brp 1..256 brp_inc 2
	  dbitrate 5000000 dsample-point 0.733
	  dtq 6 dprop-seg 10 dphase-seg1 11 dphase-seg2 8 dsjw 8 dbrp 2
	  rockchip_canfd: dtseg1 1..32 dtseg2 1..16 dsjw 1..16 dbrp 1..256 dbrp_inc 2
	  clock 300000000
	  re-started bus-errors arbit-lost error-warn error-pass bus-off
	  0          17         0          1          1          0
    numtxqueues 1 numrxqueues 1 gso_max_size 65536 gso_max_segs 65535
    RX:  bytes packets errors dropped  missed   mcast
          9600     420      3       0       0       0
    TX:  bytes packets errors dropped carrier collsns
             0       0      0       0       0       0
";

    #[test]
    fn link_stats_parse_an_fd_link() {
        let s = LinkStats::parse(IP_FD);
        assert!(s.up && s.listen_only() && s.fd());
        assert_eq!(s.state.as_deref(), Some("ERROR-PASSIVE"));
        assert!(!s.healthy());
        assert_eq!((s.bitrate, s.dbitrate), (Some(1_000_000), Some(5_000_000)));
        assert_eq!((s.tx_error_counter, s.rx_error_counter), (Some(0), Some(135)));
        assert_eq!((s.restarts, s.bus_errors, s.error_warning, s.error_passive, s.bus_off), (0, 17, 1, 1, 0));
        assert_eq!((s.rx_packets, s.rx_errors, s.tx_packets, s.tx_errors), (420, 3, 0, 0));
        assert_eq!(s.mode(), Some(FD));
    }

    #[test]
    fn link_stats_parse_an_older_classic_link() {
        // Older iproute2: no ctrlmode flags, `RX: bytes  packets` spacing.
        let text = "3: can0: <NOARP,UP,LOWER_UP,ECHO> mtu 16 qdisc pfifo_fast state UP qlen 10
    link/can  promiscuity 0
    can state ERROR-ACTIVE (berr-counter tx 0 rx 0) restart-ms 100
	  bitrate 1000000 sample-point 0.750
	  re-started bus-errors arbit-lost error-warn error-pass bus-off
	  2          5          0          1          0          2
    RX: bytes  packets  errors  dropped overrun mcast
    800        100      0       0       0       0
    TX: bytes  packets  errors  dropped carrier collsns
    16         2        0       0       0       0
";
        let s = LinkStats::parse(text);
        assert!(s.up && !s.fd() && !s.listen_only() && s.healthy());
        assert_eq!(s.mode(), Some(CanMode::Classic { bitrate: 1_000_000 }));
        assert_eq!((s.restarts, s.bus_errors, s.bus_off), (2, 5, 2));
        assert_eq!((s.rx_packets, s.tx_packets), (100, 2));
        // A down link with nothing set.
        let down = LinkStats::parse("3: can0: <NOARP,ECHO> mtu 16 qdisc noop state DOWN\n    link/can\n    can state STOPPED restart-ms 0\n");
        assert!(!down.up);
        assert_eq!(down.state.as_deref(), Some("STOPPED"));
        assert_eq!(down.mode(), None);
        assert_eq!(LinkStats::parse(""), LinkStats::default());
    }

    #[test]
    fn the_state_file_round_trips() {
        for st in [
            BusState { phase: Phase::Found, mode: Some(FD), listen_only: false, since_s: 1_700_000_000 },
            BusState { phase: Phase::Probing, mode: Some(CanMode::Classic { bitrate: 1_000_000 }), listen_only: true, since_s: 5 },
            BusState { phase: Phase::Off, mode: None, listen_only: false, since_s: 0 },
        ] {
            assert_eq!(BusState::parse(&st.to_text()), Some(st), "{}", st.to_text());
        }
        assert_eq!(
            BusState { phase: Phase::Found, mode: Some(FD), listen_only: false, since_s: 9 }.to_text(),
            "phase=found\nmode=fd\nbitrate=1000000\ndbitrate=5000000\nlisten_only=no\nsince=9\n"
        );
        assert_eq!(BusState::parse("phase=found\nmode=fd\nbitrate=1000000\n"), None, "FD needs its data rate");
        assert_eq!(BusState::parse("nonsense"), None);
    }

    #[test]
    fn modes_print() {
        assert_eq!(FD.to_string(), "1000000/5000000 FD");
        assert_eq!(CanMode::Classic { bitrate: 1_000_000 }.to_string(), "1000000 classic");
    }
}
