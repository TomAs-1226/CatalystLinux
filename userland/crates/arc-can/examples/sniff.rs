//! Watch a CAN bus without ever transmitting: every frame decoded, or a
//! per-device table refreshed each second, with alerts for silent devices,
//! duplicate ids and the robot controller's heartbeat.
//!
//! ```sh
//! cargo run --example sniff -- can0                       # one line per frame
//! cargo run --example sniff -- can0 --table               # refreshing table
//! cargo run --example sniff -- can0 --mfr rev --log m.log # REV frames, candump log of every frame
//! cargo run --example sniff -- --replay m.log --table     # a log, offline
//! ```

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::process::exit;
use std::time::Duration;

use arc_can::candump::{self, CandumpReader};
use arc_can::sniff::{wall_clock_us, Alert, BusTiming, Filter, FrameSource, Sniffer, SnifferConfig};
use arc_can::{device_type, manufacturer, BusState, CanSocket};

const HELP: &str = "\
usage: sniff [IFACE] [options]
  IFACE               interface to listen on (default can0)
  --replay FILE       read a candump log instead of a socket
  --table             a per-device table each second instead of every frame
  --quiet             no per-frame lines (alerts and the final table only)
  --log FILE          write every frame (filtered or not) as a candump log
  --mfr M             manufacturer: number or word (rev, ctre, team, ni, ...)
  --type T            device type: number or word (motor, gyro, misc, ...)
  --dev N             device number
  --class N           API class
  --index N           API index
  --mask ID[/MASK]    hex id and mask, e.g. 00050000/00FF0000
  --bitrate BPS       nominal bit rate (default: what the CAN service set,
                      from /run/catalyst/can, else 1000000)
  --data-bitrate BPS  CAN FD data rate for BRS frames (default: the same
                      file's, else the nominal rate)
  --silent-ms MS      a device is silent after this long (default 1000)";

struct Args {
    iface: String,
    replay: Option<String>,
    table: bool,
    quiet: bool,
    log: Option<String>,
    filter: Filter,
    config: SnifferConfig,
}

fn fail(msg: &str) -> ! {
    eprintln!("sniff: {msg}\n{HELP}");
    exit(2);
}

fn number(text: &str, what: &str) -> u64 {
    let t = text.trim();
    let parsed = match t.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => t.parse().ok(),
    };
    parsed.unwrap_or_else(|| fail(&format!("{what}: `{text}` is not a number")))
}

fn small(text: &str, what: &str, max: u64) -> u8 {
    let n = number(text, what);
    if n > max {
        fail(&format!("{what}: {n} is more than {max}"));
    }
    n as u8
}

fn parse_args() -> Args {
    let mut a = Args {
        iface: "can0".into(),
        replay: None,
        table: false,
        quiet: false,
        log: None,
        filter: Filter::any(),
        config: SnifferConfig::default(),
    };
    // The rates the board's CAN service chose (auto or fixed), for the load.
    let mut bus = BusState::current().and_then(|s| s.mode).map(|m| BusTiming::of_mode(&m)).unwrap_or_default();
    let mut data_rate = None;
    let mut it = std::env::args().skip(1);
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().unwrap_or_else(|| fail(&format!("{name} needs a value")));
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{HELP}");
                exit(0);
            }
            "--table" => a.table = true,
            "--quiet" => a.quiet = true,
            "--replay" => a.replay = Some(value("--replay")),
            "--log" => a.log = Some(value("--log")),
            "--mfr" => {
                let v = value("--mfr");
                let m = manufacturer::parse(&v).unwrap_or_else(|| fail(&format!("--mfr: unknown `{v}`")));
                a.filter = a.filter.manufacturer(m);
            }
            "--type" => {
                let v = value("--type");
                let t = device_type::parse(&v).unwrap_or_else(|| fail(&format!("--type: unknown `{v}`")));
                a.filter = a.filter.device_type(t);
            }
            "--dev" => a.filter = a.filter.device_number(small(&value("--dev"), "--dev", 63)),
            "--class" => a.filter = a.filter.api_class(small(&value("--class"), "--class", 63)),
            "--index" => a.filter = a.filter.api_index(small(&value("--index"), "--index", 15)),
            "--mask" => {
                let v = value("--mask");
                let (id, mask) = Filter::parse_id_mask(&v).unwrap_or_else(|| fail(&format!("--mask: `{v}` is not ID/MASK in hex")));
                a.filter = a.filter.id_mask(id, mask);
            }
            "--bitrate" => bus.nominal_bps = number(&value("--bitrate"), "--bitrate").clamp(1, u32::MAX as u64) as u32,
            "--data-bitrate" => data_rate = Some(number(&value("--data-bitrate"), "--data-bitrate").clamp(1, u32::MAX as u64) as u32),
            "--silent-ms" => a.config.silent_after_us = number(&value("--silent-ms"), "--silent-ms").saturating_mul(1000),
            s if s.starts_with('-') => fail(&format!("unknown option {s}")),
            iface => a.iface = iface.to_owned(),
        }
    }
    if let Some(d) = data_rate {
        bus.data_bps = d;
    }
    // A data rate below the nominal one is a classic bus: count at nominal.
    bus.data_bps = bus.data_bps.max(bus.nominal_bps);
    a.config.bus = bus;
    a
}

/// Wraps the frame source to copy every frame, filtered or not, into the log.
struct Logged<'a, S> {
    inner: S,
    iface: &'a str,
    log: Option<BufWriter<File>>,
}

impl<S: FrameSource> FrameSource for Logged<'_, S> {
    fn next_frame(&mut self) -> io::Result<Option<arc_can::TimedFrame>> {
        let next = self.inner.next_frame()?;
        if let (Some(t), Some(log)) = (&next, self.log.as_mut()) {
            writeln!(log, "{}", candump::format(t.ts_us, self.iface, &t.frame))?;
        }
        Ok(next)
    }
}

fn print_alerts(alerts: &[Alert]) {
    for a in alerts {
        eprintln!("! {a}");
    }
}

fn main() {
    let args = parse_args();
    let log = args.log.as_ref().map(|path| {
        BufWriter::new(File::create(path).unwrap_or_else(|e| {
            eprintln!("sniff: {path}: {e}");
            exit(1);
        }))
    });
    let mut sniffer = Sniffer::new(args.config.clone()).with_filter(args.filter);
    let per_frame = !args.table && !args.quiet;

    if let Some(path) = &args.replay {
        let file = File::open(path).unwrap_or_else(|e| {
            eprintln!("sniff: {path}: {e}");
            exit(1);
        });
        let mut source = Logged { inner: CandumpReader::new(BufReader::new(file)), iface: &args.iface, log };
        let result = sniffer.run(&mut source, |seen| {
            if per_frame {
                println!("{}", seen.frame);
            }
            print_alerts(&seen.alerts);
        });
        let end = sniffer.now_us();
        print_alerts(&sniffer.check(end));
        print!("{}", sniffer.table(end));
        if let Some(mut log) = source.log {
            let _ = log.flush();
        }
        if let Err(e) = result {
            eprintln!("sniff: {path}: {e}");
            exit(1);
        }
        return;
    }

    let socket = CanSocket::open(&args.iface).unwrap_or_else(|e| {
        eprintln!("sniff: open {}: {e}", args.iface);
        exit(1);
    });
    // Wake up regularly so silences are noticed and the table refreshes
    // even when the bus is quiet.
    if let Err(e) = socket.set_recv_timeout(Duration::from_millis(100)) {
        eprintln!("sniff: {e}");
    }
    eprintln!("listening on {} (receive only; Ctrl-C to stop)", args.iface);
    let iface = args.iface.clone();
    let mut source = Logged { inner: socket, iface: &iface, log };
    let mut next_table = wall_clock_us();
    loop {
        match source.next_frame() {
            Ok(Some(t)) => {
                if let Some(seen) = sniffer.observe(&t) {
                    if per_frame {
                        println!("{}", seen.frame);
                    }
                    print_alerts(&seen.alerts);
                }
            }
            Ok(None) => break,
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {}
            Err(e) => {
                eprintln!("sniff: recv: {e}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let now = wall_clock_us();
        print_alerts(&sniffer.check(now));
        if now >= next_table {
            next_table = now + 1_000_000;
            if let Some(log) = source.log.as_mut() {
                let _ = log.flush();
            }
            if args.table {
                // Clear the screen and redraw from the top.
                print!("\x1b[2J\x1b[H{}", sniffer.table(now));
                let _ = io::stdout().flush();
            }
        }
    }
}
