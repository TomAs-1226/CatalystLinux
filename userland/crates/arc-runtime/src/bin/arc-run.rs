//! `arc-run`: check, simulate, or run a `.arc` script or package.
//!
//! ```text
//! arc-run FILE                 simulate (as `sim`)
//! arc-run sim FILE             on the simulator: prints the log, CAN frames, UART bytes
//! arc-run check FILE [--board] parse, permissions, signature; --board applies the
//!                              board's signature policy too (what `run` would refuse)
//! arc-run run FILE             on the board's hardware (see below)
//! arc-run sign FILE --seed F   write FILE.sig with the Ed25519 seed (hex) in F
//! arc-run probe                what the board backend finds: IMU, CAN, lines, LEDs, ADC
//! ```
//!
//! Options for `check --board` / `run` / `probe`:
//! `--allow-unsigned`, `--sig FILE` (default FILE.sig), `--keys PATH` (repeatable;
//! default /etc/catalyst/arc.pub and /data/catalyst/arc-keys), `--config FILE`
//! (repeatable; default /etc/catalyst/arc-board.conf then /data/catalyst/arc-board.conf).
//!
//! `run` refuses an unsigned program unless `--allow-unsigned` is given or
//! /data/catalyst/arc-allow-unsigned exists, never runs one whose signature
//! fails, and holds the program to its manifest's `hardware =`. It runs
//! until the program halts or SIGTERM/SIGINT, then releases the hardware.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use arc_runtime::board::BoardConfig;
use arc_runtime::trust::{self, Loaded, Trust};
use arc_runtime::{perm, ArcPackage, Engine, Gated, HardwarePerm, MockHardware, Program};

const HELP: &str = "arc-run: check, simulate or run a .arc script or package

  arc-run FILE                  simulate (same as `sim`)
  arc-run sim FILE              run on the simulator
  arc-run check FILE [--board]  check; --board: also the board's signature policy
  arc-run run FILE              run on the board's hardware
  arc-run sign FILE --seed F    write FILE.sig (F holds the Ed25519 seed, hex)
  arc-run probe                 show what the board backend finds

  --allow-unsigned   run an unsigned package or bare script
  --sig FILE         its signature (default FILE.sig)
  --keys PATH        a trusted .pub file or folder (default /etc/catalyst/arc.pub,
                     /data/catalyst/arc-keys)
  --config FILE      a board config (default /etc/catalyst/arc-board.conf, then
                     /data/catalyst/arc-board.conf)";

const BOARD_CONFIGS: [&str; 2] = ["/etc/catalyst/arc-board.conf", "/data/catalyst/arc-board.conf"];

/// The command line, parsed.
#[derive(Debug, Default, PartialEq)]
struct Args {
    command: String,
    file: Option<PathBuf>,
    board: bool,
    allow_unsigned: bool,
    sig: Option<PathBuf>,
    seed: Option<PathBuf>,
    keys: Vec<PathBuf>,
    configs: Vec<PathBuf>,
}

fn parse_args(raw: &[String]) -> Result<Args, String> {
    let mut a = Args::default();
    let mut it = raw.iter();
    let first = it.next().ok_or("no command")?;
    match first.as_str() {
        "sim" | "check" | "run" | "sign" | "probe" => a.command = first.clone(),
        "-h" | "--help" | "help" => return Err(String::new()),
        _ => {
            a.command = "sim".into();
            a.file = Some(PathBuf::from(first));
        }
    }
    while let Some(arg) = it.next() {
        let mut value = |name: &str| it.next().map(PathBuf::from).ok_or(format!("{name} needs a value"));
        match arg.as_str() {
            "--board" => a.board = true,
            "--allow-unsigned" => a.allow_unsigned = true,
            "--sig" => a.sig = Some(value("--sig")?),
            "--seed" => a.seed = Some(value("--seed")?),
            "--keys" => a.keys.push(value("--keys")?),
            "--config" => a.configs.push(value("--config")?),
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            s if a.file.is_none() => a.file = Some(PathBuf::from(s)),
            s => return Err(format!("unexpected `{s}`")),
        }
    }
    if a.command != "probe" && a.file.is_none() {
        return Err(format!("`{}` needs a FILE", a.command));
    }
    Ok(a)
}

/// FILE.sig next to FILE.
fn sig_path(file: &Path) -> PathBuf {
    let mut s = file.as_os_str().to_owned();
    s.push(".sig");
    PathBuf::from(s)
}

fn main() -> ExitCode {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&raw) {
        Ok(a) => a,
        Err(e) => {
            if !e.is_empty() {
                eprintln!("arc-run: {e}");
            }
            println!("{HELP}");
            return ExitCode::FAILURE;
        }
    };
    let result = match args.command.as_str() {
        "sim" => sim(&args),
        "check" => check(&args),
        "run" => run(&args),
        "sign" => sign(&args),
        "probe" => probe(&args),
        _ => unreachable!("parse_args admits only these"),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("arc-run: {e}");
            ExitCode::FAILURE
        }
    }
}

type Res = Result<(), String>;

fn file_of(args: &Args) -> &Path {
    args.file.as_deref().expect("parse_args requires a FILE for this command")
}

fn read_file(p: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(p).map_err(|e| format!("{}: {e}", p.display()))
}

/// The file, loaded for the board: signature policy and permissions.
fn admit(args: &Args) -> Result<Loaded, String> {
    let file = file_of(args);
    let bytes = read_file(file)?;
    let sig_file = args.sig.clone().unwrap_or_else(|| sig_path(file));
    let signature = match std::fs::read_to_string(&sig_file) {
        Ok(s) => Some(s),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && args.sig.is_none() => None,
        Err(e) => return Err(format!("{}: {e}", sig_file.display())),
    };
    let key_paths: Vec<PathBuf> =
        if args.keys.is_empty() { trust::KEY_PATHS.iter().map(PathBuf::from).collect() } else { args.keys.clone() };
    let keys = arc_runtime::trusted_keys(&key_paths);
    let allow = args.allow_unsigned || Path::new(trust::ALLOW_UNSIGNED_FILE).exists();
    trust::admit(&bytes, signature.as_deref(), &keys, allow).map_err(|e| e.to_string())
}

fn describe(l: &Loaded) -> String {
    let what = l.title.clone().unwrap_or_else(|| "bare script".into());
    let hw: Vec<&str> = l.granted.iter().map(|p| p.name()).collect();
    let hw = if hw.is_empty() { "none".to_owned() } else { hw.join(", ") };
    let trust = match &l.trust {
        Trust::Signed(k) => format!("signed by {}…", &k[..k.len().min(16)]),
        Trust::Unsigned => "UNSIGNED (allowed)".into(),
    };
    format!("{what}: hardware {hw}; {trust}")
}

/// A program as loaded for the simulator.
struct Unchecked {
    program: Program,
    title: Option<String>,
    /// A package's manifest hardware; `None` for a bare script.
    declared: Option<Vec<HardwarePerm>>,
}

/// Load for the simulator: no signature policy, but a package's manifest
/// still bounds what it may touch.
fn load_unchecked(file: &Path) -> Result<Unchecked, String> {
    let bytes = read_file(file)?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let p = ArcPackage::load(&bytes).map_err(|e| e.to_string())?;
        let program = Program::parse(&p.script).map_err(|e| e.to_string())?;
        perm::check_program(&program, &p.manifest.hardware).map_err(|e| e.to_string())?;
        Ok(Unchecked {
            program,
            title: Some(format!("{} {}", p.manifest.name, p.manifest.version)),
            declared: Some(p.manifest.hardware),
        })
    } else {
        let program = Program::parse(&String::from_utf8_lossy(&bytes)).map_err(|e| e.to_string())?;
        Ok(Unchecked { program, title: None, declared: None })
    }
}

fn sim(args: &Args) -> Res {
    let u = load_unchecked(file_of(args))?;
    if let Some(t) = &u.title {
        println!("running {t}");
    }
    let granted = u.declared.unwrap_or_else(|| perm::perms_used(&u.program));
    let mut engine = Engine::new(u.program, Gated::new(MockHardware::default(), &granted));
    engine.run().map_err(|e| e.to_string())?;
    let hw = &engine.hw.inner;
    for (level, msg) in &hw.logs {
        println!("[{level:?}] {msg}");
    }
    if !hw.can_tx.is_empty() {
        println!("-- CAN frames --");
        for (id, data) in &hw.can_tx {
            let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
            println!("  id=0x{id:03X} data={}", hex.join(" "));
        }
    }
    if !hw.uart_tx.is_empty() {
        println!("-- UART --");
        println!("  {}", String::from_utf8_lossy(&hw.uart_tx));
    }
    Ok(())
}

fn check(args: &Args) -> Res {
    if args.board {
        let l = admit(args)?;
        println!("ok: {}", describe(&l));
        return Ok(());
    }
    let u = load_unchecked(file_of(args))?;
    let used: Vec<&str> = perm::perms_used(&u.program).iter().map(|p| p.name()).collect();
    println!(
        "ok: {} ({} instructions; uses {}{})",
        u.title.unwrap_or_else(|| "bare script".into()),
        u.program.instrs.len(),
        if used.is_empty() { "no hardware".to_owned() } else { used.join(", ") },
        if u.declared.is_some() { "" } else { "; a bare script runs on the board only if unsigned programs are allowed" }
    );
    Ok(())
}

fn sign(args: &Args) -> Res {
    let file = file_of(args);
    let seed_file = args.seed.as_deref().ok_or("sign needs --seed FILE")?;
    let seed = std::fs::read_to_string(seed_file).map_err(|e| format!("{}: {e}", seed_file.display()))?;
    let bytes = read_file(file)?;
    let pkg = ArcPackage::load(&bytes).map_err(|e| e.to_string())?;
    // Sign these exact bytes (not a re-pack of them): that is what `run` checks.
    let statement = arc_runtime::statement(&pkg.manifest.id, &pkg.manifest.version, &appkg::sha256_hex(&bytes));
    let sig = appkg::sign(statement.as_bytes(), seed.trim()).map_err(|e| e.to_string())?;
    let out = sig_path(file);
    std::fs::write(&out, format!("{sig}\n")).map_err(|e| format!("{}: {e}", out.display()))?;
    println!("wrote {}", out.display());
    Ok(())
}

/// The board config: the defaults, then each file that exists.
fn board_config(args: &Args) -> Result<BoardConfig, String> {
    let mut cfg = BoardConfig::default();
    let explicit = !args.configs.is_empty();
    let files: Vec<PathBuf> =
        if explicit { args.configs.clone() } else { BOARD_CONFIGS.iter().map(PathBuf::from).collect() };
    for f in files {
        match std::fs::read_to_string(&f) {
            Ok(text) => cfg.apply(&text, &f.display().to_string()).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && !explicit => {}
            Err(e) => return Err(format!("{}: {e}", f.display())),
        }
    }
    Ok(cfg)
}

#[cfg(target_os = "linux")]
mod signals {
    use std::os::raw::c_int;
    use std::sync::atomic::{AtomicBool, Ordering};

    static STOP: AtomicBool = AtomicBool::new(false);

    extern "C" fn on_signal(_: c_int) {
        STOP.store(true, Ordering::Relaxed);
    }

    extern "C" {
        fn signal(sig: c_int, handler: extern "C" fn(c_int)) -> usize;
    }

    const SIGINT: c_int = 2;
    const SIGTERM: c_int = 15;

    /// SIGINT and SIGTERM end the run cleanly, so the IMU's buffers are
    /// switched off and the GPIO lines released.
    pub fn install() {
        // SAFETY: the handler only stores to an atomic, which is signal-safe.
        unsafe {
            signal(SIGINT, on_signal);
            signal(SIGTERM, on_signal);
        }
    }

    pub fn stopped() -> bool {
        STOP.load(Ordering::Relaxed)
    }
}

#[cfg(target_os = "linux")]
fn run(args: &Args) -> Res {
    use arc_runtime::board::{BoardHardware, BoardPaths};
    use arc_runtime::Step;

    let loaded = admit(args)?;
    let cfg = board_config(args)?;
    println!("arc-run: {}", describe(&loaded));
    let mut hw = BoardHardware::open(&cfg, &BoardPaths::default(), &loaded.program).map_err(|e| e.to_string())?;
    for n in hw.take_notes() {
        println!("arc-run: {n}");
    }
    signals::install();
    let mut engine = Engine::new(loaded.program, Gated::new(hw, &loaded.granted));
    loop {
        if signals::stopped() {
            println!("arc-run: stopped by a signal");
            return Ok(());
        }
        match engine.step().map_err(|e| e.to_string())? {
            Step::Halted => break,
            Step::Waiting => std::thread::sleep(std::time::Duration::from_millis(1)),
            Step::Running => {}
        }
        for n in engine.hw.inner.take_notes() {
            println!("arc-run: {n}");
        }
    }
    println!("arc-run: the program halted");
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn run(_: &Args) -> Res {
    Err("the board backend needs Linux; use `arc-run sim` here".into())
}

#[cfg(target_os = "linux")]
fn probe(args: &Args) -> Res {
    use arc_runtime::board::gpio::find_line;
    use arc_runtime::board::sysfs::Adc;
    use lsm6ds3::{whoami, Lsm6ds3, WhoAmI};

    let cfg = board_config(args)?;
    let sys = Path::new(lsm6ds3::SYS_ROOT);
    let dev = Path::new(lsm6ds3::DEV_ROOT);
    match whoami::check(sys) {
        WhoAmI::Verified { part } => {
            println!("imu: {part}, WHO_AM_I passed (the driver bound)");
            match Lsm6ds3::find_part(sys, cfg.imu_part.as_deref()).and_then(|i| i.with_mount(cfg.imu_mount).sample()) {
                Ok(s) => println!(
                    "imu: robot frame ({}) accel {:?} m/s², gyro {:?} rad/s",
                    cfg.imu_mount, s.lin_acc, s.ang_vel
                ),
                Err(e) => println!("imu: reading failed: {e}"),
            }
        }
        WhoAmI::NotVerified(d) => println!("imu: NOT FOUND: {}", d.explain()),
    }
    match arc_can::CanSocket::open(&cfg.can) {
        Ok(_) => println!("can: {} opens", cfg.can),
        Err(e) => println!("can: {}: {e}", cfg.can),
    }
    let lines = cfg.din.iter().enumerate().map(|(i, n)| (format!("din.{i}"), n.clone()));
    let outputs = cfg.gpio.iter().enumerate().filter_map(|(i, n)| Some((format!("gpio.{i}"), n.clone()?)));
    for (ch, name) in lines.chain(outputs) {
        match find_line(dev, &name) {
            Ok((chip, off, holder)) => println!(
                "{ch}: {name} = {}:{off}{}",
                chip.display(),
                holder.map(|h| format!(" (in use by `{h}`)")).unwrap_or_default()
            ),
            Err(e) => println!("{ch}: {e}"),
        }
    }
    for (i, name) in cfg.led.iter().enumerate() {
        if let Some(name) = name {
            // Only looked at: opening would switch its trigger off.
            let present = sys.join("class/leds").join(name).is_dir();
            println!("led.{i}: {name} {}", if present { "present" } else { "MISSING" });
        }
    }
    match Adc::find(sys, cfg.adc.as_deref()) {
        Ok(adc) => {
            for input in 0..4u8 {
                if let Ok(v) = adc.volts(input) {
                    println!("adc.{input}: {v:.3} V at the pin");
                }
            }
        }
        Err(e) => println!("adc: {e}"),
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn probe(_: &Args) -> Res {
    Err("probe needs the board (Linux)".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Result<Args, String> {
        parse_args(&s.split_whitespace().map(String::from).collect::<Vec<_>>())
    }

    #[test]
    fn a_bare_file_is_the_simulator_as_before() {
        let a = p("examples/imu_broadcast.arc").unwrap();
        assert_eq!((a.command.as_str(), a.file.unwrap()), ("sim", PathBuf::from("examples/imu_broadcast.arc")));
    }

    #[test]
    fn run_options() {
        let a = p("run /data/catalyst/autorun.arc --allow-unsigned --keys k.pub --keys d --config c.conf").unwrap();
        assert_eq!(a.command, "run");
        assert!(a.allow_unsigned);
        assert_eq!(a.keys, vec![PathBuf::from("k.pub"), PathBuf::from("d")]);
        assert_eq!(a.configs, vec![PathBuf::from("c.conf")]);
        assert!(p("check x.arc --board").unwrap().board);
        assert!(p("probe").is_ok());
    }

    #[test]
    fn mistakes_are_refused() {
        assert!(p("run").unwrap_err().contains("needs a FILE"));
        assert!(p("run a b").unwrap_err().contains("unexpected"));
        assert!(p("run a --sig").unwrap_err().contains("--sig needs a value"));
        assert!(p("run a --frobnicate").unwrap_err().contains("unknown option"));
        assert_eq!(p("--help").unwrap_err(), "");
    }

    #[test]
    fn the_signature_sits_next_to_the_file() {
        assert_eq!(sig_path(Path::new("/data/catalyst/autorun.arc")), PathBuf::from("/data/catalyst/autorun.arc.sig"));
    }
}
