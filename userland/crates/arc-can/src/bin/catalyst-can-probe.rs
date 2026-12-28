//! `catalyst-can-probe`: sets the Arc's CAN bus as `/data/catalyst/can` says,
//! and in `auto` (the default) finds the robot's mode by listening first.
//!
//! ```text
//! catalyst-can-probe [--iface can0] [--config /data/catalyst/can]
//!                    [--state /run/catalyst/can] [--once | --apply]
//! ```
//!
//! * `off`: can0 down, exit.
//! * `<bitrate>` / `<bitrate> <data bitrate>`: set exactly that, exit.
//! * `auto` (or no file): runs until stopped. Tries each candidate mode in
//!   listen-only, sets the one the robot uses, then watches it (see
//!   `arc_can::probe`). `--once` exits after the first mode is found.
//! * `--apply`: only apply a fixed or off setting; exit 2, touching nothing,
//!   when the config says auto or does not parse (the service then starts
//!   the prober without it).
//!
//! What it chose is in the state file (`catalyst-status can` shows it); what
//! it did goes to stderr (the service sends it to the system log).
//!
//! Linux only (iproute2's `ip` and socketcan); it compiles elsewhere.

use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::process::{exit, Command};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_can::busmode::{BusState, CanMode, CanSetting, LinkStats, Phase, CONFIG_PATH, STATE_PATH};
use arc_can::probe::{Action, Observation, ProbeConfig, Prober};
use arc_can::socketcan::{CanFrame, CanSocket, Rx, CANFD_BRS};

const HELP: &str = "catalyst-can-probe [--iface can0] [--config FILE] [--state FILE] [--once | --apply]

Sets the CAN bus as the config file says: `off`, `<bitrate>`,
`<bitrate> <data bitrate>`, or `auto` (the default), which listens in each
of 1M/8M FD, 1M/5M FD, 1M/2M FD and 1M classic without sending anything,
and sets the first the robot's traffic proves. --once exits once found;
--apply only applies a fixed or off setting (exit 2 for auto or a bad one).";

struct Args {
    iface: String,
    config: String,
    state: String,
    once: bool,
    apply_only: bool,
}

fn parse_args() -> Args {
    let mut a = Args { iface: "can0".into(), config: CONFIG_PATH.into(), state: STATE_PATH.into(), once: false, apply_only: false };
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| {
            it.next().unwrap_or_else(|| {
                eprintln!("catalyst-can-probe: {name} needs a value");
                exit(2)
            })
        };
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                exit(0);
            }
            "--iface" => a.iface = value("--iface"),
            "--config" => a.config = value("--config"),
            "--state" => a.state = value("--state"),
            "--once" => a.once = true,
            "--apply" => a.apply_only = true,
            other => {
                eprintln!("catalyst-can-probe: unknown argument {other}\n\n{HELP}");
                exit(2);
            }
        }
    }
    a
}

fn log(msg: &str) {
    eprintln!("catalyst-can: {msg}");
}

fn now_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The link and the state file.
struct Link {
    iface: String,
    state: String,
}

impl Link {
    fn ip(&self, args: &[String]) -> io::Result<()> {
        let out = Command::new("ip").args(args).output()?;
        if out.status.success() {
            return Ok(());
        }
        let err = String::from_utf8_lossy(&out.stderr);
        Err(io::Error::other(format!("ip {}: {}", args.join(" "), err.trim())))
    }

    fn set(&self, rest: &[&str]) -> io::Result<()> {
        let mut args: Vec<String> = vec!["link".into(), "set".into(), self.iface.clone()];
        args.extend(rest.iter().map(|s| s.to_string()));
        self.ip(&args)
    }

    /// Whether the interface is administratively up (`IFF_UP` in its
    /// sysfs flags). False when it cannot be read.
    fn is_up(&self) -> bool {
        fs::read_to_string(format!("/sys/class/net/{}/flags", self.iface))
            .ok()
            .and_then(|t| u32::from_str_radix(t.trim().trim_start_matches("0x"), 16).ok())
            .is_some_and(|f| f & 1 != 0)
    }

    fn down(&self) {
        let _ = self.set(&["down"]);
    }

    /// Set `mode`, listen-only or not, and bring the link up.
    fn apply(&self, mode: CanMode, listen_only: bool) -> io::Result<()> {
        self.down();
        let args = mode.ip_args(listen_only);
        let words: Vec<&str> = args.iter().map(String::as_str).collect();
        self.set(&words)?;
        let _ = self.set(&["txqueuelen", "256"]);
        self.set(&["up"])
    }

    fn stats(&self) -> LinkStats {
        Command::new("ip")
            .args(["-details", "-statistics", "link", "show", &self.iface])
            .output()
            .map(|o| LinkStats::parse(&String::from_utf8_lossy(&o.stdout)))
            .unwrap_or_default()
    }

    fn write_state(&self, phase: Phase, mode: Option<CanMode>, listen_only: bool) {
        let text = BusState { phase, mode, listen_only, since_s: now_s() }.to_text();
        let path = Path::new(&self.state);
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }
        let tmp = path.with_extension("new");
        if let Err(e) = fs::write(&tmp, text).and_then(|_| fs::rename(&tmp, path)) {
            log(&format!("cannot write {}: {e}", self.state));
        }
    }

    /// Listen for `ms` in whatever mode is set, counting frames by kind and
    /// errors from both the error messages and the driver's counters.
    fn listen(&self, ms: u64) -> Observation {
        let before = self.stats();
        let deadline = Instant::now() + Duration::from_millis(ms);
        let mut obs = Observation::default();
        let mut error_messages = 0u64;
        match CanSocket::open(&self.iface) {
            Ok(sock) => {
                let _ = sock.receive_errors(true);
                let _ = sock.set_recv_timeout(Duration::from_millis(100));
                let mut f = CanFrame::new(0, &[]);
                while Instant::now() < deadline {
                    match sock.recv_rx(&mut f) {
                        Ok(Rx::Frame) if f.is_fd() => {
                            obs.fd_frames += 1;
                            obs.brs_frames += (f.flags & CANFD_BRS != 0) as u64;
                        }
                        Ok(Rx::Frame) => obs.frames += 1,
                        Ok(Rx::Error { .. }) => error_messages += 1,
                        Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted) => {}
                        // ENETDOWN and the like: wait out the period.
                        Err(_) => sleep(deadline.saturating_duration_since(Instant::now()).min(Duration::from_millis(100))),
                    }
                }
            }
            Err(e) => {
                log(&format!("cannot open {}: {e}", self.iface));
                sleep(deadline.saturating_duration_since(Instant::now()));
            }
        }
        let after = self.stats();
        obs.errors = counter_errors(&before, &after).max(error_messages);
        obs.rx_error_counter = after.rx_error_counter;
        obs.healthy = after.up && after.healthy();
        obs
    }

    /// Wait `ms` in the found mode and say what the counters did.
    fn watch(&self, ms: u64) -> Observation {
        let before = self.stats();
        sleep(Duration::from_millis(ms));
        let after = self.stats();
        Observation {
            frames: after.rx_packets.saturating_sub(before.rx_packets),
            errors: counter_errors(&before, &after),
            rx_error_counter: after.rx_error_counter,
            healthy: after.up && after.healthy(),
            ..Default::default()
        }
    }
}

/// Bus errors between two readings: the larger of the two counters' growth
/// (drivers count them in one, the other or both).
fn counter_errors(before: &LinkStats, after: &LinkStats) -> u64 {
    let bus = after.bus_errors.saturating_sub(before.bus_errors);
    let rx = after.rx_errors.saturating_sub(before.rx_errors);
    bus.max(rx)
}

fn run_auto(link: &Link, once: bool) -> ! {
    let mut prober = Prober::new(ProbeConfig::default()).expect("the auto candidates are not empty");
    let mut action = prober.start();
    let mut last_phase = None;
    // The mode last set and still up. Setting a mode takes the link down and
    // up again, which drops every socket on it (telemetryd, the sniffer):
    // an unchanged mode, such as the idle listen on a silent bus, is left as
    // it is.
    let mut applied: Option<(CanMode, bool)> = None;
    log("auto: listening for the robot's CAN mode (listen-only; nothing is sent)");
    loop {
        action = match action {
            Action::Listen { mode, ms } => {
                let phase = prober.phase();
                if last_phase != Some(phase) {
                    if phase == Phase::Holding {
                        log(&format!("1 Mbit/s traffic, no BRS frame yet: listening in {mode} until the data rate shows"));
                    }
                    last_phase = Some(phase);
                }
                link.write_state(phase, Some(mode), true);
                let set = if applied == Some((mode, true)) && link.is_up() {
                    Ok(())
                } else {
                    applied = None;
                    link.apply(mode, true).map(|()| applied = Some((mode, true)))
                };
                match set {
                    Ok(()) => prober.feed(&link.listen(ms)),
                    Err(e) => {
                        log(&format!("{mode}: {e}"));
                        sleep(Duration::from_millis(ms));
                        prober.feed(&Observation { healthy: false, ..Default::default() })
                    }
                }
            }
            Action::Commit { mode } => match link.apply(mode, false) {
                Ok(()) => {
                    applied = Some((mode, false));
                    log(&format!("found the robot's bus: {mode}"));
                    link.write_state(Phase::Found, Some(mode), false);
                    last_phase = Some(Phase::Found);
                    if once {
                        exit(0);
                    }
                    prober.committed()
                }
                Err(e) => {
                    applied = None;
                    log(&format!("cannot set {mode}: {e}; probing again"));
                    sleep(Duration::from_secs(1));
                    prober.start()
                }
            },
            Action::Watch { ms } => {
                let next = prober.feed(&link.watch(ms));
                if matches!(next, Action::Listen { .. }) {
                    log("errors on the bus in the found mode: probing again");
                }
                next
            }
        };
    }
}

fn main() {
    let args = parse_args();
    let link = Link { iface: args.iface.clone(), state: args.state.clone() };
    let text = fs::read_to_string(&args.config).unwrap_or_default();
    let setting = match CanSetting::parse(&text) {
        Ok(s) => s,
        Err(e) if args.apply_only => {
            log(&format!("{}: {e}", args.config));
            exit(2);
        }
        Err(e) => {
            log(&format!("{}: {e}; using auto", args.config));
            CanSetting::Auto
        }
    };
    if args.apply_only && setting == CanSetting::Auto {
        log(&format!("{} says auto: nothing to apply", args.config));
        exit(2);
    }
    match setting {
        CanSetting::Off => {
            link.down();
            link.write_state(Phase::Off, None, false);
            log(&format!("off ({} says so)", args.config));
        }
        CanSetting::Fixed(mode) => {
            if let Err(e) = link.apply(mode, false) {
                log(&format!("cannot set {mode}: {e}"));
                exit(1);
            }
            link.write_state(Phase::Fixed, Some(mode), false);
            log(&format!("{mode}, as {} says", args.config));
        }
        CanSetting::Auto => run_auto(&link, args.once),
    }
}
