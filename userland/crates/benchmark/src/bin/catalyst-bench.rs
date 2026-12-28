//! `catalyst-bench`: the Arc's benchmarks from a shell.
//!
//! ```text
//! catalyst-bench [--json] [all|fma|dsp|aes|mem|fusion|multicore]
//! ```
//!
//! Prints a table, or with `--json` one JSON array of
//! `{name, value, unit, note}` (the same records telemetryd's `bench`
//! message carries). Run it with the robot idle: it loads every core.

use std::process::ExitCode;

const USAGE: &str = "usage: catalyst-bench [--json] [all|fma|dsp|aes|mem|fusion|multicore]\n";

fn main() -> ExitCode {
    let mut json = false;
    let mut which = None;
    for a in std::env::args().skip(1) {
        match a.as_str() {
            "--json" => json = true,
            "-h" | "--help" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            s if which.is_none() && benchmark::SELECTIONS.contains(&s) => which = Some(a),
            _ => {
                eprint!("catalyst-bench: unexpected {a:?}\n{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let results = benchmark::run(which.as_deref().unwrap_or("all"));
    if json {
        match serde_json::to_string(&results) {
            Ok(s) => println!("{s}"),
            Err(e) => {
                eprintln!("catalyst-bench: {e}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        for r in &results {
            println!("{:<22} {:>12.3} {:<8} {}", r.name, r.value, r.unit, r.note);
        }
    }
    ExitCode::SUCCESS
}
