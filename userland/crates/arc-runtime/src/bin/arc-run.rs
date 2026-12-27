//! `arc-run`: run a `.arc` script — or a packed `.arc` package — on the
//! simulator, printing the log, the CAN frames and the UART bytes.
//!
//! ```text
//! arc-run examples/imu_broadcast.arc
//! arc-run imu_broadcast-1.0.0.tar.gz
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use arc_runtime::{ArcPackage, Engine, MockHardware, Program};

const HELP: &str = "arc-run: run a .arc script or package on the simulator

  arc-run FILE.arc
  arc-run FILE.tar.gz";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first().map(PathBuf::from) else {
        println!("{HELP}");
        return ExitCode::FAILURE;
    };

    let bytes = match std::fs::read(&path) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("arc-run: {}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };

    // A gzip magic number marks a package; otherwise it is a plain script.
    let (script, note) = if bytes.starts_with(&[0x1f, 0x8b]) {
        match ArcPackage::load(&bytes) {
            Ok(p) => (
                p.script,
                Some(format!("{} {}", p.manifest.name, p.manifest.version)),
            ),
            Err(e) => {
                eprintln!("arc-run: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        (String::from_utf8_lossy(&bytes).into_owned(), None)
    };

    let program = match Program::parse(&script) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("arc-run: {e}");
            return ExitCode::FAILURE;
        }
    };

    if let Some(note) = note {
        println!("running {note}");
    }

    let mut engine = Engine::new(program, MockHardware::default());
    if let Err(e) = engine.run() {
        eprintln!("arc-run: {e}");
        return ExitCode::FAILURE;
    }

    for (level, msg) in &engine.hw.logs {
        println!("[{level:?}] {msg}");
    }
    if !engine.hw.can_tx.is_empty() {
        println!("-- CAN frames --");
        for (id, data) in &engine.hw.can_tx {
            let hex: Vec<String> = data.iter().map(|b| format!("{b:02X}")).collect();
            println!("  id=0x{id:03X} data={}", hex.join(" "));
        }
    }
    if !engine.hw.uart_tx.is_empty() {
        println!("-- UART --");
        println!("  {}", String::from_utf8_lossy(&engine.hw.uart_tx));
    }

    ExitCode::SUCCESS
}
