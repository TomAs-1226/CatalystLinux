//! catalyst-cpu: the Catalyst Arc's CPU clock (docs/arc-performance.md).
//!
//!   catalyst-cpu status                 frequencies, governor, temperatures, throttling, qualification
//!   catalyst-cpu qualify [options]      find the fastest clock this board runs correctly at
//!       --step-seconds N   load each frequency this long (default 180)
//!       --temp-limit C     stop if the die passes this (default 75)
//!       --up-to MHZ        do not try above this
//!       --cool-seconds N   wait up to this long for the die to cool between steps (default 180)
//!   catalyst-cpu set MHZ [--unqualified]   run no faster than MHZ (held to the qualification)
//!   catalyst-cpu auto                   run at the qualified maximum (the default)
//!   catalyst-cpu governor NAME          performance (default), ondemand, schedutil, conservative
//!   catalyst-cpu apply                  apply cpu.conf now (what the boot service does)
//!   catalyst-cpu selftest               one round of the load on this core, checked
//!
//! CATALYST_CPU_ROOT moves /sys and /proc, CATALYST_CPU_CONF the config,
//! for testing.

use std::env;
use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use arc_cpu::conf::{self, CpuConf, Max};
use arc_cpu::plan::{self, Decision, Failure, Sample};
use arc_cpu::sysfs::Sys;
use arc_cpu::{affinity, clock, status, stress};

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: i32) {
    INTERRUPTED.store(true, Ordering::SeqCst);
}

extern "C" {
    fn signal(signum: i32, handler: extern "C" fn(i32)) -> usize;
}

struct Env {
    sys: Sys,
    conf: PathBuf,
    marker: PathBuf,
}

impl Env {
    fn new() -> Env {
        let root = env::var("CATALYST_CPU_ROOT").unwrap_or_else(|_| "/".into());
        let conf = env::var("CATALYST_CPU_CONF").map(PathBuf::from).unwrap_or_else(|_| conf::PATH.into());
        let marker = env::var("CATALYST_CPU_MARKER").map(PathBuf::from).unwrap_or_else(|_| conf::RUN_MARKER.into());
        Env { sys: Sys::new(root), conf, marker }
    }

    /// cpu.conf, or None when there is none.
    fn load(&self) -> Option<CpuConf> {
        let text = fs::read_to_string(&self.conf).ok()?;
        let (c, warn) = CpuConf::parse(&text);
        for w in warn {
            eprintln!("catalyst-cpu: {}: {w}", self.conf.display());
        }
        Some(c)
    }

    fn save(&self, c: &CpuConf) -> Result<(), String> {
        write_synced(&self.conf, &c.render())
    }

    /// The step an unfinished qualification was on.
    fn crashed_at(&self) -> Option<u32> {
        let t = fs::read_to_string(&self.marker).ok()?;
        t.lines().find_map(|l| l.strip_prefix("STEP_KHZ=")?.trim().parse().ok()).or(Some(0))
    }

    /// Applies cpu.conf to cpufreq; prints what it set.
    fn apply(&self) -> Result<Decision, String> {
        let p = self.sys.policy().ok_or("no cpufreq on this board (docs/arc-performance.md)")?;
        let c = self.load().unwrap_or_default();
        let d = plan::decide(&c, &p, self.sys.serial().as_deref(), self.crashed_at());
        for w in &d.warnings {
            eprintln!("catalyst-cpu: {w}");
        }
        for (path, v) in plan::writes(&p, &d) {
            self.sys.write(&path, &v).map_err(|e| format!("{e} (catalyst-cpu needs root)"))?;
        }
        println!("CPU: up to {} MHz ({}), governor {}", d.max_khz / 1000, d.why, d.governor);
        Ok(d)
    }
}

/// Writes a file whole and on the card before returning (a robot's power
/// is cut without warning), through a temporary file and a rename.
fn write_synced(path: &PathBuf, text: &str) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    let r = (|| {
        if let Some(d) = path.parent() {
            fs::create_dir_all(d)?;
        }
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, path)?;
        if let Some(d) = path.parent() {
            fs::File::open(d)?.sync_all()?;
        }
        Ok::<(), std::io::Error>(())
    })();
    r.map_err(|e| format!("{}: {e}", path.display()))
}

fn usage() -> String {
    include_str!("main.rs")
        .lines()
        .take_while(|l| l.starts_with("//!"))
        .map(|l| {
            let s = l.trim_start_matches("//!");
            s.strip_prefix(' ').unwrap_or(s)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let e = Env::new();
    let r = match args.first().map(String::as_str) {
        None | Some("status") => cmd_status(&e),
        Some("qualify") => cmd_qualify(&e, &args[1..]),
        Some("set") => cmd_set(&e, &args[1..]),
        Some("auto") => edit(&e, |c| {
            c.max = Max::Auto;
            c.unqualified = false;
            Ok(())
        }),
        Some("governor") => {
            let g = args.get(1).cloned().unwrap_or_default();
            if plan::GOVERNORS.contains(&g.as_str()) {
                edit(&e, |c| {
                    c.governor = g.clone();
                    Ok(())
                })
            } else {
                Err(format!("governor: one of {}", plan::GOVERNORS.join(", ")))
            }
        }
        Some("apply") => e.apply().map(|_| 0),
        Some("selftest") => cmd_selftest(),
        Some("golden") => {
            print!("{}", stress::golden_source());
            Ok(0)
        }
        Some("worker") => cmd_worker(&args[1..]),
        Some("-h" | "--help" | "help") => {
            println!("{}", usage());
            Ok(0)
        }
        Some(other) => Err(format!("no command '{other}'\n\n{}", usage())),
    };
    match r {
        Ok(code) => ExitCode::from(code),
        Err(msg) => {
            eprintln!("catalyst-cpu: {msg}");
            ExitCode::from(1)
        }
    }
}

fn cmd_status(e: &Env) -> Result<u8, String> {
    for (k, v) in status::lines(&e.sys, e.load().as_ref(), e.crashed_at()) {
        println!("{k}: {v}");
    }
    Ok(0)
}

/// Changes cpu.conf and applies it.
fn edit(e: &Env, f: impl FnOnce(&mut CpuConf) -> Result<(), String>) -> Result<u8, String> {
    let mut c = e.load().unwrap_or_default();
    f(&mut c)?;
    e.save(&c)?;
    e.apply()?;
    Ok(0)
}

fn cmd_set(e: &Env, args: &[String]) -> Result<u8, String> {
    let mut freq = None;
    let mut unqualified = false;
    for a in args {
        match a.as_str() {
            "--unqualified" => unqualified = true,
            s => freq = Some(plan::parse_freq(s).ok_or_else(|| format!("set: '{s}' is not a frequency (e.g. 1416 or 1416MHz)"))?),
        }
    }
    let f = freq.ok_or("set: which frequency? e.g. catalyst-cpu set 1416")?;
    let p = e.sys.policy().ok_or("no cpufreq on this board")?;
    if !p.all().contains(&f) {
        let offered: Vec<String> = p.all().iter().map(|k| (k / 1000).to_string()).collect();
        return Err(format!("set: {} MHz is not offered; the kernel offers {} MHz", f / 1000, offered.join(" ")));
    }
    edit(e, |c| {
        c.max = Max::Khz(f);
        c.unqualified = unqualified;
        Ok(())
    })
}

fn cmd_selftest() -> Result<u8, String> {
    let mut buf = vec![0u32; stress::MEM_WORDS];
    let t = Instant::now();
    for s in 0..stress::SEEDS {
        let r = stress::round(s, &mut buf);
        if let Err(m) = stress::check(s, &r) {
            println!("FAIL {} seed {}: got {:#018x}, want {:#018x}", m.kernel, m.seed, m.got, m.want);
            return Ok(1);
        }
    }
    let mhz = clock::measure_mhz().map_or("not measured on this machine".into(), |m| format!("{m:.0} MHz"));
    println!(
        "ok: {} rounds in {:.2} s (NEON {}), this core {mhz}",
        stress::SEEDS,
        t.elapsed().as_secs_f64(),
        if stress::NEON_IS_SIMD { "on the NEON unit" } else { "modelled" }
    );
    Ok(0)
}

/// One core's load: pinned, its clock measured, then rounds until time is up.
fn cmd_worker(args: &[String]) -> Result<u8, String> {
    let mut cpu = 0usize;
    let mut seconds = 10.0f64;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let v = it.next().ok_or("worker: missing value")?;
        match a.as_str() {
            "--cpu" => cpu = v.parse().map_err(|_| "worker: --cpu")?,
            "--seconds" => seconds = v.parse().map_err(|_| "worker: --seconds")?,
            _ => return Err(format!("worker: {a}")),
        }
    }
    affinity::pin(cpu).map_err(|e| format!("worker: pinning to cpu{cpu}: {e}"))?;
    let mhz = clock::measure_mhz();
    println!("mhz {}", mhz.map_or("none".into(), |m| format!("{m:.0}")));
    let _ = std::io::stdout().flush();
    let mut buf = vec![0u32; stress::MEM_WORDS];
    let start = Instant::now();
    let mut n = 0usize;
    // Each core starts on its own seed.
    let offset = cpu * 3;
    while n == 0 || start.elapsed().as_secs_f64() < seconds {
        let seed = n + offset;
        let r = stress::round(seed, &mut buf);
        if let Err(m) = stress::check(seed, &r) {
            println!(
                "mismatch on cpu{cpu} round {n}: {} seed {} got {:#018x} want {:#018x}",
                m.kernel, m.seed, m.got, m.want
            );
            return Ok(3);
        }
        n += 1;
    }
    println!("done {n}");
    Ok(0)
}

struct Options {
    step_seconds: u32,
    limit_millic: i32,
    up_to: Option<u32>,
    cool_seconds: u64,
}

fn parse_qualify(args: &[String]) -> Result<Options, String> {
    let mut o = Options { step_seconds: 180, limit_millic: 75_000, up_to: None, cool_seconds: 180 };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = || it.next().cloned().ok_or(format!("qualify: {a} needs a value"));
        match a.as_str() {
            "--step-seconds" => {
                o.step_seconds = val()?.parse().ok().filter(|&s| s >= 1).ok_or("qualify: --step-seconds: whole seconds, 1 or more")?
            }
            "--temp-limit" => {
                let c: f64 = val()?.parse().map_err(|_| "qualify: --temp-limit: degrees C")?;
                if !(40.0..=85.0).contains(&c) {
                    return Err("qualify: --temp-limit must be 40-85 C (the CPU throttles at 80 C)".into());
                }
                o.limit_millic = (c * 1000.0) as i32;
            }
            "--up-to" => o.up_to = Some(plan::parse_freq(&val()?).ok_or("qualify: --up-to: a frequency")?),
            "--cool-seconds" => o.cool_seconds = val()?.parse().map_err(|_| "qualify: --cool-seconds: whole seconds")?,
            _ => return Err(format!("qualify: unknown option {a}")),
        }
    }
    Ok(o)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Waits for every worker of a step and judges it.
fn run_step(e: &Env, exe: &PathBuf, target: u32, o: &Options, temp_max: &mut i32) -> (Option<Failure>, Option<u32>) {
    let cpus = e.sys.online();
    let mut kids: Vec<(usize, Child)> = Vec::new();
    for &cpu in &cpus {
        match Command::new(exe)
            .args(["worker", "--cpu", &cpu.to_string(), "--seconds", &o.step_seconds.to_string()])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
        {
            Ok(c) => kids.push((cpu, c)),
            Err(err) => {
                kill_all(&mut kids);
                return (Some(Failure::NotSet(format!("starting a worker: {err}"))), None);
            }
        }
    }
    let start = Instant::now();
    let deadline = Duration::from_secs(u64::from(o.step_seconds) + 120);
    let mut failure = None;
    let mut outputs: Vec<String> = Vec::new();
    let mut last_print = Instant::now();
    while failure.is_none() && !kids.is_empty() {
        sleep(Duration::from_millis(500));
        if INTERRUPTED.load(Ordering::SeqCst) {
            failure = Some(Failure::Interrupted);
            break;
        }
        let s = Sample { millic: e.sys.soc_millic(), cur_khz: e.sys.cur_khz(0) };
        if let Some(t) = s.millic {
            *temp_max = (*temp_max).max(t);
        }
        if let Some(f) = plan::judge(&s, target, o.limit_millic) {
            failure = Some(f);
            break;
        }
        let mut i = 0;
        while i < kids.len() {
            match kids[i].1.try_wait() {
                Ok(Some(st)) => {
                    let (cpu, mut child) = kids.remove(i);
                    let out = read_all(&mut child);
                    if st.success() {
                        outputs.push(out);
                    } else if INTERRUPTED.load(Ordering::SeqCst) {
                        failure = Some(Failure::Interrupted);
                    } else if st.code() == Some(3) {
                        let line = out.lines().find(|l| l.starts_with("mismatch")).unwrap_or("mismatch");
                        failure = Some(Failure::Checksum(line.to_string()));
                    } else {
                        failure = Some(Failure::WorkerDied(format!("cpu{cpu}: {st} {}", out.trim())));
                    }
                }
                Ok(None) => i += 1,
                Err(err) => {
                    failure = Some(Failure::WorkerDied(err.to_string()));
                    i += 1;
                }
            }
        }
        if start.elapsed() > deadline {
            failure = Some(Failure::WorkerDied("a worker did not finish in time".into()));
        }
        if last_print.elapsed() > Duration::from_secs(15) && failure.is_none() {
            last_print = Instant::now();
            println!(
                "  {:>3.0} s  {}  {} MHz",
                start.elapsed().as_secs_f64(),
                s.millic.map_or("? C".into(), |t| format!("{:.1} C", t as f64 / 1000.0)),
                s.cur_khz.map_or("?".into(), |k| (k / 1000).to_string())
            );
        }
    }
    kill_all(&mut kids);
    // The clock each worker measured before loading its core: the median.
    let mut mhz: Vec<u32> = outputs
        .iter()
        .filter_map(|o| o.lines().find_map(|l| l.strip_prefix("mhz ")?.trim().parse::<u32>().ok()))
        .collect();
    mhz.sort_unstable();
    (failure, mhz.get(mhz.len() / 2).copied())
}

fn read_all(c: &mut Child) -> String {
    let mut s = String::new();
    if let Some(mut o) = c.stdout.take() {
        let _ = o.read_to_string(&mut s);
    }
    if let Some(mut o) = c.stderr.take() {
        let _ = o.read_to_string(&mut s);
    }
    s
}

fn kill_all(kids: &mut Vec<(usize, Child)>) {
    for (_, k) in kids.iter_mut() {
        let _ = k.kill();
        let _ = k.wait();
    }
    kids.clear();
}

fn cmd_qualify(e: &Env, args: &[String]) -> Result<u8, String> {
    let o = parse_qualify(args)?;
    let p = e.sys.policy().ok_or("no cpufreq on this board: nothing to qualify (docs/arc-performance.md)")?;
    let old = e.load().unwrap_or_default();
    let crashed = e.crashed_at().filter(|&k| k > 0);
    if let Some(k) = crashed {
        println!("The last qualification stopped at {} MHz without finishing: that step counts as failed.", k / 1000);
    }
    let cands = plan::candidates(&p, o.up_to, crashed);
    if cands.is_empty() {
        return Err("no frequencies to try".into());
    }
    let exe = env::current_exe().map_err(|e| format!("finding myself: {e}"))?;
    // SAFETY: installs a handler that only stores to an atomic.
    unsafe {
        signal(2, on_signal);
        signal(15, on_signal);
    }
    let mhz: Vec<String> = cands.iter().map(|k| (k / 1000).to_string()).collect();
    println!(
        "Qualifying {} MHz, {} s each on all {} cores (integer, FP, NEON, memory; checksummed), stopping above {:.0} C.",
        mhz.join(", "),
        o.step_seconds,
        e.sys.online().len(),
        o.limit_millic as f64 / 1000.0
    );
    println!("Run it on the bench, not in a match: it loads every core. Ctrl-C stops it and puts the CPU back.");

    let mut steps: Vec<(u32, Option<Failure>)> = Vec::new();
    let mut measured: Vec<(u32, u32)> = Vec::new();
    let mut temp_max = e.sys.soc_millic().unwrap_or(0);
    for &f in &cands {
        // Let the die cool before a step if a previous one warmed it.
        let cool_from = o.limit_millic - 10_000;
        let t0 = Instant::now();
        while e.sys.soc_millic().is_some_and(|t| t > cool_from) && t0.elapsed() < Duration::from_secs(o.cool_seconds) {
            if INTERRUPTED.load(Ordering::SeqCst) {
                break;
            }
            sleep(Duration::from_secs(2));
        }
        // If the board dies during this step, the next boot finds this.
        write_synced(&e.marker, &format!("STEP_KHZ={f}\nSTARTED={}\n", now()))?;
        let cur = e.sys.policy().unwrap_or_else(|| p.clone());
        let d = Decision { max_khz: f, boost: f > p.base_max(), governor: "performance".into(), why: String::new(), warnings: Vec::new() };
        let mut failure = None;
        for (path, v) in plan::writes(&cur, &d) {
            if let Err(err) = e.sys.write(&path, &v) {
                failure = Some(Failure::NotSet(format!("{err} (catalyst-cpu needs root)")));
                break;
            }
        }
        sleep(Duration::from_millis(300));
        if failure.is_none() {
            if let Some(c) = e.sys.cur_khz(0).filter(|&c| c != f) {
                failure = Some(Failure::NotSet(format!("cpufreq is at {} MHz", c / 1000)));
            }
        }
        println!("{} MHz:", f / 1000);
        let mut step_mhz = None;
        if failure.is_none() {
            let (fail, m) = run_step(e, &exe, f, &o, &mut temp_max);
            failure = fail;
            step_mhz = m;
        }
        if let Some(m) = step_mhz {
            measured.push((f, m));
        }
        match &failure {
            None => println!(
                "  passed{}, hottest so far {:.1} C",
                step_mhz.map_or(String::new(), |m| format!(" (measured clock {m} MHz)")),
                temp_max as f64 / 1000.0
            ),
            Some(fl) => println!("  FAILED: {}", fl.describe()),
        }
        steps.push((f, failure.clone()));
        if failure.is_some() {
            break;
        }
    }
    let _ = fs::remove_file(&e.marker);
    if let Some(k) = crashed {
        steps.push((k, Some(Failure::Crashed)));
    }

    let interrupted = steps.iter().any(|(_, f)| f == &Some(Failure::Interrupted));
    if interrupted {
        println!("Stopped: cpu.conf is unchanged.");
        e.apply()?;
        return Ok(130);
    }
    let q = plan::qualified(&steps);
    let failed = steps.iter().find_map(|(k, f)| f.as_ref().map(|f| format!("{k}:{}", f.word()))).unwrap_or_default();
    let new = CpuConf {
        serial: e.sys.serial().unwrap_or_default(),
        qualified_khz: q,
        qualified_at: plan::utc(now()),
        step_seconds: o.step_seconds,
        passed: steps.iter().take_while(|(_, f)| f.is_none()).map(|(k, _)| *k).collect(),
        failed,
        temp_max_millic: temp_max,
        measured,
        max: old.max.clone(),
        unqualified: old.unqualified,
        governor: old.governor.clone(),
    };
    e.save(&new)?;
    println!();
    let first_failure = steps.iter().find_map(|(k, f)| f.as_ref().map(|f| (*k, f)));
    if q == 0 {
        match first_failure {
            Some((k, f)) if f.is_instability() => {
                println!("Not even {} MHz passed ({}): this board computes wrong results at", k / 1000, f.describe());
                println!("Rockchip's own operating point. Check the 0.94 V rail and the cooling; it stays at the boot cap.");
            }
            Some((k, f)) => {
                println!("{} MHz did not finish ({}): nothing is qualified, the board stays at the boot cap.", k / 1000, f.describe());
                println!("Run it again with the board cooler.");
            }
            None => println!("Nothing passed: the board stays at the boot cap."),
        }
    } else {
        println!(
            "Qualified: {} MHz (one step below the fastest that passed; written to {}).",
            q / 1000,
            e.conf.display()
        );
        if let Some((k, f)) = first_failure {
            if !f.is_instability() {
                println!(
                    "{} MHz did not finish ({}), which says nothing about the chip: run again cooler for a higher result.",
                    k / 1000,
                    f.describe()
                );
            }
        }
    }
    e.apply()?;
    Ok(if q == 0 { 2 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options() {
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let o = parse_qualify(&a(&["--step-seconds", "5", "--temp-limit", "70", "--up-to", "1416"])).unwrap();
        assert_eq!((o.step_seconds, o.limit_millic, o.up_to), (5, 70_000, Some(1_416_000)));
        assert!(parse_qualify(&a(&["--temp-limit", "95"])).is_err());
        assert!(parse_qualify(&a(&["--step-seconds", "0"])).is_err());
        assert!(parse_qualify(&a(&["--step-seconds"])).is_err());
        assert!(parse_qualify(&a(&["--fast"])).is_err());
        let d = parse_qualify(&[]).unwrap();
        assert_eq!((d.step_seconds, d.limit_millic, d.up_to, d.cool_seconds), (180, 75_000, None, 180));
        assert_eq!(parse_qualify(&a(&["--cool-seconds", "0"])).unwrap().cool_seconds, 0);
    }

    #[test]
    fn usage_is_the_header() {
        let u = usage();
        assert!(u.starts_with("catalyst-cpu: the Catalyst Arc's CPU clock"));
        assert!(u.contains("catalyst-cpu qualify [options]"));
        assert!(!u.contains("//!"));
    }
}
