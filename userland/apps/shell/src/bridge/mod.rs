//! `catalyst-bridge`: the robot's side of the Catalyst bridge (bridge API 1,
//! Catalyst Code's host/BRIDGE.md), new in 1.6.0. catalyst-host on the
//! handheld asks it for `status` every 15 s; the iPad runs the rest as jobs.
//!
//! ```text
//! catalyst-bridge status --json
//! catalyst-bridge deploy <artifact> [--json] [--dry-run] [--no-rollback] [--deploy-dir <dir>]
//! catalyst-bridge rollback [--json]
//! catalyst-bridge logs [--follow] [--lines N]
//! catalyst-bridge diag --json
//! catalyst-bridge wpilog list --json
//! catalyst-bridge wpilog pull <name>
//! catalyst-bridge password <systemcore|roborio> [--clear]   (the new one on stdin)
//! catalyst-bridge forget-robot [--json]   (after a reimage: its new SSH key is taken, 1.6.1)
//! ```
//!
//! The shell by another name (`/usr/bin/catalyst-bridge` is a link to it),
//! so it reuses the shell's robot, agent, network and battery code; it is
//! dispatched before anything else in `main`, and never opens the display,
//! fonts, sound or the camera. Exit codes: 0 done, 1 failed (the JSON says
//! why), 2 bad arguments, 3 the robot isn't reachable. With `--json` the
//! last line of stdout is one JSON object, every field there whether known
//! or not (null when not).

pub mod console;
pub mod deploy;
pub mod probe;
#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use probe::{Port, Target};

pub const API: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Systemcore,
    RoboRio,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Systemcore => "systemcore",
            Kind::RoboRio => "roborio",
        }
    }
    pub fn words(self) -> &'static str {
        match self {
            Kind::Systemcore => "Systemcore",
            Kind::RoboRio => "roboRIO",
        }
    }
    pub fn from_name(s: &str) -> Option<Kind> {
        match s {
            "systemcore" => Some(Kind::Systemcore),
            "roborio" => Some(Kind::RoboRio),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Artifact,
    Connect,
    Copy,
    Restart,
    Verify,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Artifact => "artifact",
            Stage::Connect => "connect",
            Stage::Copy => "copy",
            Stage::Restart => "restart",
            Stage::Verify => "verify",
        }
    }
}

// ------------------------------------------------------------- arguments ---

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Status { json: bool },
    Deploy { artifact: String, json: bool, dry_run: bool, rollback: bool, deploy_dir: Option<String> },
    Rollback { json: bool },
    Logs { follow: bool, lines: usize },
    Diag { json: bool },
    WpilogList { json: bool },
    WpilogPull { name: String },
    Password { kind: Kind, clear: bool },
    ForgetRobot { json: bool },
    Help,
}

pub const USAGE: &str = "usage: catalyst-bridge status --json
       catalyst-bridge deploy <artifact> [--json] [--dry-run] [--no-rollback] [--deploy-dir <dir>]
       catalyst-bridge rollback [--json]
       catalyst-bridge logs [--follow] [--lines N]
       catalyst-bridge diag --json
       catalyst-bridge wpilog list --json
       catalyst-bridge wpilog pull <name>
       catalyst-bridge password <systemcore|roborio> [--clear]
       catalyst-bridge forget-robot [--json]";

pub fn parse(args: &[String]) -> Result<Command, String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (command, rest) = words.split_first().ok_or("no command given")?;
    let mut flags: Vec<&str> = Vec::new();
    let mut plain: Vec<&str> = Vec::new();
    let mut lines = 200usize;
    let mut deploy_dir = None;
    let mut i = 0;
    while i < rest.len() {
        match rest[i] {
            "--lines" => {
                let n = rest.get(i + 1).ok_or("--lines needs a number")?;
                lines = n.parse::<usize>().ok().filter(|n| *n > 0 && *n <= 100_000).ok_or_else(|| format!("--lines takes a number from 1 to 100000, not {n}"))?;
                i += 1;
            }
            "--deploy-dir" => {
                deploy_dir = Some(rest.get(i + 1).ok_or("--deploy-dir needs a folder")?.to_string());
                i += 1;
            }
            f if f.starts_with("--") => flags.push(f),
            p => plain.push(p),
        }
        i += 1;
    }
    let allow = |ok: &[&str]| -> Result<(), String> {
        match flags.iter().find(|f| !ok.contains(f)) {
            Some(f) => Err(format!("{command} does not take {f}")),
            None => Ok(()),
        }
    };
    let has = |f: &str| flags.contains(&f);
    let none_plain = |plain: &[&str]| match plain.first() {
        Some(p) => Err(format!("{command} does not take {p}")),
        None => Ok(()),
    };
    let not_lines = |ok: bool| if ok || lines == 200 { Ok(()) } else { Err(format!("{command} does not take --lines")) };
    if *command != "deploy" && deploy_dir.is_some() {
        return Err(format!("{command} does not take --deploy-dir"));
    }
    match *command {
        "status" => {
            allow(&["--json"])?;
            none_plain(&plain)?;
            not_lines(false)?;
            Ok(Command::Status { json: has("--json") })
        }
        "deploy" => {
            allow(&["--json", "--dry-run", "--no-rollback"])?;
            not_lines(false)?;
            match plain[..] {
                [artifact] => Ok(Command::Deploy { artifact: artifact.to_owned(), json: has("--json"), dry_run: has("--dry-run"), rollback: !has("--no-rollback"), deploy_dir }),
                [] => Err("deploy needs the artifact: the jar (build/libs/<name>.jar) or a folder with the C++ program".into()),
                _ => Err("deploy takes one artifact".into()),
            }
        }
        "rollback" => {
            allow(&["--json"])?;
            none_plain(&plain)?;
            not_lines(false)?;
            Ok(Command::Rollback { json: has("--json") })
        }
        "logs" => {
            allow(&["--follow"])?;
            none_plain(&plain)?;
            Ok(Command::Logs { follow: has("--follow"), lines })
        }
        "diag" => {
            allow(&["--json"])?;
            none_plain(&plain)?;
            not_lines(false)?;
            Ok(Command::Diag { json: has("--json") })
        }
        "wpilog" => {
            not_lines(false)?;
            match plain[..] {
                ["list"] => {
                    allow(&["--json"])?;
                    Ok(Command::WpilogList { json: has("--json") })
                }
                ["pull", name] => {
                    allow(&[])?;
                    Ok(Command::WpilogPull { name: name.to_owned() })
                }
                ["pull"] => Err("wpilog pull needs the log's name".into()),
                _ => Err("wpilog takes list or pull <name>".into()),
            }
        }
        "password" => {
            allow(&["--clear"])?;
            not_lines(false)?;
            match plain[..] {
                [kind] => Ok(Command::Password { kind: Kind::from_name(kind).ok_or("password is for systemcore or roborio")?, clear: has("--clear") }),
                _ => Err("password takes the robot's kind: systemcore or roborio".into()),
            }
        }
        "forget-robot" => {
            allow(&["--json"])?;
            none_plain(&plain)?;
            not_lines(false)?;
            Ok(Command::ForgetRobot { json: has("--json") })
        }
        "help" | "--help" | "-h" => Ok(Command::Help),
        other => Err(format!("no command {other}")),
    }
}

// ---------------------------------------------------------------- signals ---

static STOP: AtomicBool = AtomicBool::new(false);

/// SIGTERM (a job cancelled) or SIGINT asks a following command to end.
pub fn stopping() -> bool {
    STOP.load(Ordering::Relaxed)
}

#[cfg(unix)]
extern "C" fn on_term(_: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

/// A closed pipe ends the program quietly, as for any Unix tool (Rust
/// ignores SIGPIPE, which makes printing to a closed pipe panic); SIGTERM
/// and SIGINT end a follow at its next line.
fn signals() {
    #[cfg(unix)]
    // SAFETY: setting handlers before any thread starts; the handler only stores an atomic.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::signal(libc::SIGTERM, on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_term as extern "C" fn(libc::c_int) as libc::sighandler_t);
    }
}

// --------------------------------------------------------------------- cli ---

/// `catalyst-bridge …`: returns the exit code.
pub fn cli(args: &[String]) -> i32 {
    signals();
    // The service sets where the robot's address is; a job's login shell
    // or a terminal may not have it.
    if std::env::var_os("CATALYST_CONF").is_none() && Path::new("/data/catalyst/robot").exists() {
        std::env::set_var("CATALYST_CONF", "/data/catalyst/robot");
    }
    let command = match parse(args) {
        Ok(c) => c,
        Err(why) => {
            eprintln!("catalyst-bridge: {why}\n{USAGE}");
            return 2;
        }
    };
    let target = probe::target_from(probe::saved_setting().as_deref());
    match command {
        Command::Help => {
            println!("{USAGE}");
            0
        }
        Command::Status { json } => {
            let status = status(&target);
            if json {
                println!("{status}");
            } else {
                for line in status_words(&status) {
                    println!("{line}");
                }
            }
            0
        }
        Command::Deploy { artifact, json, dry_run, rollback, deploy_dir } => {
            let started = Instant::now();
            let mut out = run_deploy(&target, Path::new(&artifact), dry_run, rollback, deploy_dir.as_deref().map(Path::new));
            out.seconds = started.elapsed().as_secs_f64();
            finish(&out, json, out.deploy_json(), if out.ok { "deployed" } else { "deploy failed" })
        }
        Command::Rollback { json } => {
            let out = run_rollback(&target);
            finish(&out, json, out.rollback_json(), if out.ok { "rolled back" } else { "rollback failed" })
        }
        Command::Logs { follow, lines } => console::run(&target, follow, lines),
        Command::Diag { json } => {
            let (ok, code, checks) = diag(&target);
            let value = json!({ "ok": ok, "checks": checks });
            if json {
                println!("{value}");
            }
            code
        }
        Command::WpilogList { json } => wpilog_list(&target, json),
        Command::WpilogPull { name } => wpilog_pull(&target, &name),
        Command::Password { kind, clear } => set_password(kind, clear),
        Command::ForgetRobot { json } => forget_robot(&target, json),
    }
}

/// The robot's kept SSH keys forgotten, at every address it is looked for
/// at, so the next deploy takes (and keeps) the key it has now.
fn forget_robot(target: &probe::Target, json: bool) -> i32 {
    let mut hosts = probe::candidates(target, None);
    hosts.sort();
    hosts.dedup();
    let Some(file) = probe::known_hosts() else {
        println!("no robot key was kept");
        if json {
            println!("{}", json!({ "ok": true, "forgot": [] }));
        }
        return 0;
    };
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let (kept, gone) = probe::forget(&text, &hosts);
    if !gone.is_empty() {
        if let Err(e) = crate::sys::write_atomic(&file, kept.as_bytes()) {
            println!("forget-robot failed: saving {}: {e}", file.display());
            if json {
                println!("{}", json!({ "ok": false, "error": format!("cannot save {}: {e}", file.display()) }));
            }
            return 1;
        }
    }
    match gone.is_empty() {
        true => println!("no robot key was kept"),
        false => println!("forgot the robot's key at {}: the next deploy takes the one it has now", gone.join(", ")),
    }
    if json {
        println!("{}", json!({ "ok": true, "forgot": gone }));
    }
    0
}

fn finish(out: &deploy::Outcome, json: bool, value: Value, words: &str) -> i32 {
    match &out.error {
        Some(e) => println!("{words}: {e}"),
        None => println!("{words}"),
    }
    if json {
        println!("{value}");
    }
    out.exit_code()
}

fn say(line: &str) {
    println!("{line}");
}

// ------------------------------------------------------------- the kind ---

/// The kind last seen at an address, kept under /run until the next start
/// (a deploy's login says for certain; status then knows without asking).
fn kind_file() -> PathBuf {
    deploy::lock_dir().join("kind")
}

pub fn known_kind(host: &str) -> Option<Kind> {
    let text = std::fs::read_to_string(kind_file()).ok()?;
    let (at, kind) = text.trim().split_once(' ')?;
    (at == host).then(|| Kind::from_name(kind)).flatten()
}

pub fn remember_kind(host: &str, kind: Kind) {
    if known_kind(host) != Some(kind) {
        crate::sys::write_atomic(&kind_file(), format!("{host} {}\n", kind.name()).as_bytes()).ok();
    }
}

/// A robot's kind from what it shows without logging in: the Catalyst
/// Agent runs only on a Systemcore, and Catalyst publishes a `Systemcore`
/// table there (the shell's own test); a roboRIO is known by its names.
pub fn kind_from(host: &str, agent: bool, nt_tables_systemcore: bool) -> Option<Kind> {
    if agent || nt_tables_systemcore {
        Some(Kind::Systemcore)
    } else if host == "172.22.11.2" || host.starts_with("roborio-") {
        Some(Kind::RoboRio)
    } else {
        None
    }
}

/// The program's state from the agent (systemd's words for the robot unit)
/// or, without one, from NetworkTables: open means the program runs (its
/// server is in it); refused, on a robot that answers, means it does not.
pub fn program_from(agent: Option<&Value>, nt: Port, reachable: bool) -> Option<&'static str> {
    if let Some(p) = agent {
        let (state, sub) = (p["state"].as_str().unwrap_or(""), p["subState"].as_str().unwrap_or(""));
        return match (state, sub) {
            ("active", "running") | ("active", "") => Some("running"),
            ("failed", _) | (_, "failed") | (_, "auto-restart") => Some("crashed"),
            ("inactive", _) | (_, "dead") => Some("stopped"),
            _ => None,
        };
    }
    match nt {
        Port::Open(_) => Some("running"),
        Port::Refused(_) if reachable => Some("stopped"),
        _ => None,
    }
}

// --------------------------------------------------------------- status ---

/// What the robot side knows right now, every probe at once, none waiting
/// over a second.
pub struct Seen {
    pub reachable: bool,
    pub rtt: Option<f32>,
    pub nt: Port,
    pub agent: Option<Value>,
    pub catalyst: Option<String>,
    pub systemcore_table: bool,
}

pub fn look(host: &str, limit: Duration) -> Seen {
    std::thread::scope(|s| {
        let reach = s.spawn(|| probe::reach(host, limit));
        let nt = s.spawn(|| probe::port(host, 5810, limit));
        let agent = s.spawn(|| crate::agent::get_within(host, "/api/system", limit, limit).ok());
        // NetworkTables for Catalyst's version, and its Systemcore table.
        let client = nt4::Client::connect(host, "catalyst-bridge", &["/Catalyst/Robot/Software/", "/Catalyst/Systemcore/"]);
        let started = Instant::now();
        let mut catalyst = None;
        let mut table = false;
        while started.elapsed() < limit {
            catalyst = client.string("/Catalyst/Robot/Software/CatalystVersion");
            table = !client.with_prefix("/Catalyst/Systemcore/").is_empty();
            if catalyst.is_some() && table {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let (reachable, rtt) = reach.join().unwrap_or((false, None));
        let nt = nt.join().unwrap_or(Port::Silent);
        let agent = agent.join().ok().flatten();
        Seen { reachable: reachable || nt.answered() || agent.is_some(), rtt, nt, agent, catalyst, systemcore_table: table }
    })
}

pub const LINKS: [(&str, &str); 4] = [("eth0", "ethernet"), ("wlan0", "wifi"), ("tailscale0", "tailscale"), ("usb0", "usb")];

fn net_file(iface: &str, name: &str) -> Option<String> {
    std::fs::read_to_string(format!("/sys/class/net/{iface}/{name}")).ok().map(|s| s.trim().to_owned())
}

/// Up: the kernel says so, or (a tunnel such as Tailscale's, whose state is
/// "unknown") it is switched up and has an address.
pub fn link_up(operstate: Option<&str>, flags: Option<u32>, address: bool) -> bool {
    match operstate {
        Some("up") => true,
        Some("unknown") => flags.is_some_and(|f| f & 1 != 0) && address,
        _ => false,
    }
}

pub fn links() -> Vec<Value> {
    LINKS
        .iter()
        .map(|(name, kind)| {
            let address = crate::sys::ipv4(name);
            let flags = net_file(name, "flags").and_then(|f| u32::from_str_radix(f.trim_start_matches("0x"), 16).ok());
            let up = link_up(net_file(name, "operstate").as_deref(), flags, address.is_some());
            let mut link = json!({ "name": name, "kind": kind, "up": up, "address": address });
            if *kind == "wifi" {
                link["ssid"] = json!(up.then(ssid).flatten());
            }
            link
        })
        .collect()
}

/// The Wi-Fi network's name: kept by udhcpc's hook (60-catalyst-ssid) for
/// anyone, else asked of wpa_supplicant (root only).
fn ssid() -> Option<String> {
    if let Ok(name) = std::fs::read_to_string("/run/catalyst/wlan0.ssid") {
        return Some(crate::wifi::unescape(name.trim())).filter(|s| !s.is_empty());
    }
    let out = std::process::Command::new("wpa_cli").args(["-p", "/run/wpa_supplicant", "-i", "wlan0", "status"]).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    crate::wifi::parse_status(&String::from_utf8_lossy(&out.stdout)).1
}

/// Whether the handheld has the internet, from what it already knows: a
/// default route, and the clock set from the internet within the last 12
/// hours (catalyst-time, after each DHCP lease). No route: false. A route
/// with nothing to say it leads anywhere: null.
pub fn internet(route: bool, synced_age: Option<u64>) -> Option<bool> {
    match (route, synced_age) {
        (false, _) => Some(false),
        (true, Some(age)) if age < 12 * 3600 => Some(true),
        _ => None,
    }
}

fn default_route() -> bool {
    std::fs::read_to_string("/proc/net/route").is_ok_and(|t| t.lines().skip(1).any(|l| l.split_whitespace().nth(1) == Some("00000000")))
}

fn synced_age() -> Option<u64> {
    let at: u64 = std::fs::read_to_string("/run/catalyst/time-synced").ok()?.trim().parse().ok()?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    now.checked_sub(at)
}

fn data_dir() -> PathBuf {
    std::env::var_os("CATALYST_DATA").map_or_else(|| PathBuf::from("/data"), PathBuf::from)
}

#[cfg(target_os = "linux")]
pub fn free_mb(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the struct it is given.
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
        return None;
    }
    Some(stat.f_bavail as u64 * stat.f_frsize as u64 / (1024 * 1024))
}

#[cfg(not(target_os = "linux"))]
pub fn free_mb(_dir: &Path) -> Option<u64> {
    None
}

/// The status object, as BRIDGE.md §3 lays it out.
pub fn status_json(team: Option<u32>, address: Option<&str>, kind: Option<Kind>, seen: Option<&Seen>, links: Vec<Value>, internet: Option<bool>, free: Option<u64>, battery: Option<(u32, bool)>) -> Value {
    let program = seen.and_then(|s| program_from(s.agent.as_ref().map(|a| &a["robotProgram"]), s.nt, s.reachable));
    json!({
        "api": API,
        "team": team,
        "robot": {
            "address": address,
            "kind": kind.map(Kind::name),
            "reachable": seen.is_some_and(|s| s.reachable),
            "rttMs": seen.and_then(|s| s.rtt).map(|ms| (ms as f64 * 10.0).round() / 10.0),
            "program": program,
            "catalyst": seen.and_then(|s| s.catalyst.clone()),
        },
        "links": links,
        "internet": internet,
        "storage": { "freeMB": free },
        "battery": { "percent": battery.map(|b| b.0), "charging": battery.map(|b| b.1) },
    })
}

pub fn status(target: &Target) -> Value {
    let limit = Duration::from_millis(900);
    let seen = target.address.as_deref().map(|host| look(host, limit));
    let kind = target.address.as_deref().and_then(|host| {
        let seen = seen.as_ref()?;
        let kind = known_kind(host).or_else(|| kind_from(host, seen.agent.is_some(), seen.systemcore_table));
        if let Some(k) = kind {
            if seen.agent.is_some() || seen.systemcore_table {
                remember_kind(host, k);
            }
        }
        kind
    });
    let battery = crate::power::Reading::read().map(|r| (r.percent, r.flow == crate::power::Flow::Charging));
    status_json(target.team, target.address.as_deref(), kind, seen.as_ref(), links(), internet(default_route(), synced_age()), free_mb(&data_dir()), battery)
}

fn status_words(v: &Value) -> Vec<String> {
    let r = &v["robot"];
    let or = |x: &Value| if x.is_null() { "unknown".to_owned() } else { x.to_string().trim_matches('"').to_owned() };
    let mut lines = vec![
        format!("team {}", or(&v["team"])),
        format!("robot {} ({}): {}, program {}", or(&r["address"]), or(&r["kind"]), if r["reachable"] == true { "reachable" } else { "not reachable" }, or(&r["program"])),
    ];
    for l in v["links"].as_array().into_iter().flatten() {
        lines.push(format!("{} {}{}", l["name"].as_str().unwrap_or(""), if l["up"] == true { "up" } else { "down" }, l["address"].as_str().map(|a| format!(", {a}")).unwrap_or_default()));
    }
    lines.push(format!("internet {}, {} MB free", or(&v["internet"]), or(&v["storage"]["freeMB"])));
    lines
}

// ------------------------------------------------------------------ diag ---

fn check(name: &str, ok: bool, detail: impl Into<String>) -> Value {
    let detail = detail.into();
    println!("{} {name}: {detail}", if ok { "ok  " } else { "FAIL" });
    json!({ "name": name, "ok": ok, "detail": detail })
}

/// Every check, in BRIDGE.md's order, none stopping the rest. Returns
/// (all ok, exit code, the checks).
pub fn diag(target: &Target) -> (bool, i32, Vec<Value>) {
    let mut checks = Vec::new();
    let links = links();
    let up: Vec<&Value> = links.iter().filter(|l| l["up"] == true && l["kind"] != "tailscale").collect();
    checks.push(match up.first() {
        Some(l) => check(l["kind"].as_str().unwrap_or("link"), true, format!("{} up, {}", l["name"].as_str().unwrap_or(""), l["address"].as_str().unwrap_or("no address"))),
        None => check("link", false, "no link up: plug the Ethernet cable into the robot, or join its network"),
    });
    let host = target.address.clone();
    checks.push(match host.as_deref() {
        None => check("robot network", false, "no robot set on the handheld: Settings › Robot"),
        Some(h) => match h.parse::<std::net::Ipv4Addr>() {
            Ok(ip) => {
                let o = ip.octets();
                let mine = LINKS.iter().find_map(|(n, _)| crate::sys::ipv4(n).filter(|a| a.parse::<std::net::Ipv4Addr>().is_ok_and(|a| a.octets()[..3] == o[..3])).map(|a| format!("{a} on {n}")));
                match mine {
                    Some(m) => check("robot network", true, m),
                    None => check("robot network", false, format!("no address on {}.{}.{}.x, the robot's network", o[0], o[1], o[2])),
                }
            }
            Err(_) => check("robot network", true, format!("the robot is set by name ({h})")),
        },
    });
    let mut reachable = false;
    if let Some(h) = host.as_deref() {
        checks.push(match probe::ping(h, Duration::from_secs(1)) {
            probe::Ping::Reply(ms) => {
                reachable = true;
                check("robot ping", true, format!("{ms:.1} ms"))
            }
            probe::Ping::NoReply => check("robot ping", false, format!("no reply from {h} in 1 s")),
            probe::Ping::NotAllowed => check("robot ping", false, "this user may not ping (ping_group_range): the ports below say whether it is there"),
        });
        let ssh = probe::port(h, 22, Duration::from_millis(1500));
        reachable |= ssh.answered();
        checks.push(match ssh {
            Port::Open(ms) => check("robot ssh", true, format!("22 open ({ms:.1} ms)")),
            Port::Refused(_) => check("robot ssh", false, "22 refused: SSH is off on the robot"),
            Port::Silent => check("robot ssh", false, "no answer on 22"),
        });
        let nt = probe::port(h, 5810, Duration::from_millis(1500));
        reachable |= nt.answered();
        checks.push(match nt {
            Port::Open(ms) => check("networktables", true, format!("5810 open ({ms:.1} ms)")),
            Port::Refused(_) => check("networktables", false, "5810 refused: is the robot program running?"),
            Port::Silent => check("networktables", false, "no answer on 5810"),
        });
        let agent = crate::agent::get_within(h, "/api/system", Duration::from_millis(1500), Duration::from_secs(3)).ok();
        let program = program_from(agent.as_ref().map(|a| &a["robotProgram"]), nt, reachable);
        checks.push(match program {
            Some("running") => check("robot program", true, if agent.is_some() { "running (the Catalyst Agent says)" } else { "running (NetworkTables answers)" }),
            Some(p) => check("robot program", false, p),
            None => check("robot program", false, "can't tell: no Catalyst Agent answers, and NetworkTables is closed"),
        });
    } else {
        for name in ["robot ping", "robot ssh", "networktables", "robot program"] {
            checks.push(check(name, false, "no robot set"));
        }
    }
    let age = synced_age();
    let built = std::fs::read_to_string("/etc/catalyst/version").ok().and_then(|t| t.lines().find_map(|l| l.strip_prefix("build=")?.trim().parse::<u64>().ok()));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let stamp = chrono::DateTime::from_timestamp(now as i64, 0).map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string()).unwrap_or_default();
    checks.push(match (age, built) {
        (Some(a), _) => check("clock", true, format!("{stamp}, set from the network {} ago", crate::sys::minutes_text(a / 60))),
        (None, Some(b)) if now < b => check("clock", false, format!("{stamp}: earlier than this system was built; not set from a network since starting")),
        _ => check("clock", true, format!("{stamp}, not set from a network since starting")),
    });
    checks.push(match free_mb(&data_dir()) {
        Some(mb) if mb >= 200 => check("storage", true, format!("{mb} MB free on /data")),
        Some(mb) => check("storage", false, format!("only {mb} MB free on /data")),
        None => check("storage", false, "can't read /data's free space"),
    });
    let ok = checks.iter().all(|c| c["ok"] == true);
    let code = if ok {
        0
    } else if !reachable {
        3
    } else {
        1
    };
    (ok, code, checks)
}

// ---------------------------------------------------------------- deploy ---

fn run_deploy(target: &Target, artifact: &Path, dry_run: bool, rollback: bool, files: Option<&Path>) -> deploy::Outcome {
    use deploy::Outcome;
    // One at a time; a dry run changes nothing and takes no lock.
    let _lock = if dry_run {
        None
    } else {
        match deploy::Lock::take(&deploy::lock_dir()) {
            Ok(l) => Some(l),
            Err(e) => return Outcome::failed(Stage::Artifact, e),
        }
    };
    let art = match deploy::check_artifact(artifact) {
        Ok(a) => a,
        Err(e) => return Outcome::failed(Stage::Artifact, e),
    };
    if let Some(dir) = files {
        if !dir.is_dir() {
            return Outcome::failed(Stage::Artifact, format!("{} is not a folder", dir.display()));
        }
    }
    say(&format!("{} ({}), checked", art.name, crate::tools::bytes(art.bytes as f64)));
    let hint = target.address.as_deref().and_then(known_kind);
    let mut c = match deploy::connect(target, hint, &mut say) {
        Ok(c) => c,
        Err(mut o) => {
            o.dry_run = dry_run;
            o.bytes = Some(art.bytes);
            return o;
        }
    };
    let recipe = c.ssh.recipe;
    let mut out = Outcome { robot: Some(c.ssh.login.host.clone()), kind: Some(recipe.kind), bytes: Some(art.bytes), dry_run, ..Outcome::default() };
    let Some(path) = deploy::place(&c.layout, &art.name, recipe) else {
        out.stage = Some(Stage::Artifact);
        out.error = Some(deploy::DEPENDENCIES_CHANGED.into());
        return out;
    };
    say(&format!("the robot runs {path}: it takes this program"));
    if dry_run {
        out.ok = true;
        say("dry run: nothing changed");
        return out;
    }
    deploy::carry_out(&mut c.ssh, recipe, &art, &path, files, rollback, &mut out, &mut say);
    out
}

fn run_rollback(target: &Target) -> deploy::Outcome {
    use deploy::Outcome;
    let _lock = match deploy::Lock::take(&deploy::lock_dir()) {
        Ok(l) => l,
        Err(e) => return Outcome::failed(Stage::Artifact, e),
    };
    let hint = target.address.as_deref().and_then(known_kind);
    let mut c = match deploy::connect(target, hint, &mut say) {
        Ok(c) => c,
        Err(o) => return o,
    };
    let recipe = c.ssh.recipe;
    let mut out = Outcome { robot: Some(c.ssh.login.host.clone()), kind: Some(recipe.kind), ..Outcome::default() };
    // The program the robot runs that has a kept one beside it.
    let kept = c.layout.files.iter().filter_map(|f| f.strip_suffix(".prev")).find_map(|name| deploy::place(&c.layout, name, recipe).map(|p| (name.to_owned(), p)));
    let kept = kept.or_else(|| {
        // A program kept outside the class path folder (a roboRIO's /home/lvuser).
        let names: Vec<String> = format!("{}\n{}", c.layout.command, c.layout.args).split(|ch: char| ch.is_whitespace() || "\"':=,;".contains(ch)).filter(|t| t.starts_with('/')).map(str::to_owned).collect();
        names.into_iter().find(|p| c.ssh.login.run(&format!("test -e {}", probe::q(&format!("{p}.prev"))), Duration::from_secs(5)).is_ok_and(|r| r.code == 0)).map(|p| (p.rsplit('/').next().unwrap_or(&p).to_owned(), p))
    });
    let Some((name, path)) = kept else {
        out.stage = Some(Stage::Artifact);
        out.error = Some("no previous program is kept on the robot".into());
        return out;
    };
    say(&format!("putting back the kept {name}"));
    // The rollback's own steps; with nothing to fall back to, a verify that fails is reported as it is.
    let mut probe_out = out.clone();
    for op in deploy::rollback_plan(&path) {
        let stage = op.stage();
        let result = match &op {
            deploy::Op::Verify => deploy::verify(&mut c.ssh, &name, &mut say),
            _ => {
                let line = deploy::sh(&op, recipe).unwrap_or_default();
                match c.ssh.login.run(&line, deploy::RESTART) {
                    Ok(r) if r.code == 0 => Ok(()),
                    Ok(r) if r.code == 44 => Err("no previous program is kept on the robot".into()),
                    Ok(r) => Err(deploy::first_words(&r.err, "the robot said no")),
                    Err(e) => Err(e),
                }
            }
        };
        if let Err(e) = result {
            probe_out.stage = Some(if matches!(op, deploy::Op::Restore { .. }) { Stage::Copy } else { stage });
            probe_out.error = Some(e);
            return probe_out;
        }
        match op {
            deploy::Op::Restart => probe_out.restarted = true,
            deploy::Op::Verify => probe_out.verified = true,
            _ => {}
        }
    }
    probe_out.ok = true;
    probe_out.restored = Some(name);
    out = probe_out;
    out
}

// ---------------------------------------------------------------- wpilog ---

/// A log's name as the robot gives it: a plain `.wpilog` file name.
pub fn plain_log_name(name: &str) -> bool {
    name.ends_with(".wpilog") && !name.contains(['/', '\\']) && !name.starts_with('.') && name.len() < 256
}

/// The robot's logs (the agent's listing) and the copies the handheld has
/// already pulled, as one list by name, newest first.
pub fn merge_logs(robot: &[Value], local: &[(String, u64, Option<String>)]) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    for e in robot {
        let Some(name) = e["name"].as_str().filter(|n| plain_log_name(n)) else { continue };
        let modified = e.get("modified").or_else(|| e.get("mtime")).cloned().map(|m| match m.as_f64() {
            Some(secs) => json!(chrono::DateTime::from_timestamp(secs as i64, 0).map(|t| t.to_rfc3339())),
            None => m,
        });
        let here = local.iter().any(|(n, b, _)| n == name && Some(*b) == e["bytes"].as_u64());
        out.push(json!({ "name": name, "bytes": e["bytes"].as_u64(), "modified": modified.unwrap_or(Value::Null), "onHandheld": here }));
    }
    for (name, bytes, modified) in local {
        if !out.iter().any(|v| v["name"] == name.as_str()) {
            out.push(json!({ "name": name, "bytes": bytes, "modified": modified, "onHandheld": true }));
        }
    }
    out.sort_by(|a, b| b["name"].as_str().cmp(&a["name"].as_str()));
    out
}

fn local_logs() -> Vec<(String, u64, Option<String>)> {
    let dir = crate::logs::kept_dir();
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let meta = e.metadata().ok()?;
            let modified = meta.modified().ok().map(|t| chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339());
            (plain_log_name(&name) && meta.is_file()).then_some((name, meta.len(), modified))
        })
        .collect()
}

fn wpilog_list(target: &Target, json: bool) -> i32 {
    let local = local_logs();
    let listing = target.address.as_deref().and_then(|h| crate::agent::get_within(h, "/api/logs", Duration::from_millis(1500), Duration::from_secs(2)).ok());
    let robot: Vec<Value> = listing.as_ref().and_then(|l| l["logs"].as_array().cloned()).unwrap_or_default();
    let logs = merge_logs(&robot, &local);
    for l in &logs {
        println!("{} {}", l["name"].as_str().unwrap_or(""), l["bytes"]);
    }
    let code = match (&listing, target.address.as_deref()) {
        (Some(_), _) => 0,
        (None, None) => 3,
        (None, Some(h)) => {
            if probe::reach(h, Duration::from_millis(900)).0 {
                println!("the robot answers, but its Catalyst Agent gives no logs: these are the handheld's copies");
                1
            } else {
                println!("the robot is not reachable: these are the handheld's copies");
                3
            }
        }
    };
    if json {
        println!("{}", json!({ "logs": logs, "robot": listing.is_some() }));
    }
    code
}

fn wpilog_pull(target: &Target, name: &str) -> i32 {
    if !plain_log_name(name) {
        eprintln!("catalyst-bridge: {name} is not a log's name (a .wpilog file)");
        return 2;
    }
    let to = std::env::current_dir().unwrap_or_default().join(name);
    let local = crate::logs::kept_dir().join(name);
    let robot_size = target.address.as_deref().and_then(|h| {
        let listing = crate::agent::get_within(h, "/api/logs", Duration::from_millis(1500), Duration::from_secs(2)).ok()?;
        listing["logs"].as_array()?.iter().find(|e| e["name"] == name)?["bytes"].as_u64()
    });
    let have = std::fs::metadata(&local).map(|m| m.len()).ok();
    // The handheld's copy when it is whole, or all there is.
    if have.is_some() && (robot_size.is_none() || have >= robot_size) {
        return match std::fs::copy(&local, &to) {
            Ok(_) => {
                println!("{}", to.display());
                0
            }
            Err(e) => {
                eprintln!("catalyst-bridge: copying {name}: {e}");
                1
            }
        };
    }
    let (Some(host), Some(_)) = (target.address.as_deref(), robot_size) else {
        eprintln!("catalyst-bridge: no log {name} on the robot or the handheld");
        return if target.address.as_deref().is_some_and(|h| probe::reach(h, Duration::from_millis(900)).0) { 1 } else { 3 };
    };
    let part = to.with_extension("wpilog.part");
    let progress = std::sync::atomic::AtomicU64::new(0);
    let result = std::fs::File::create(&part).map_err(|e| e.to_string()).and_then(|mut f| crate::agent::download(host, name, 0, &mut f, &progress));
    match result.and_then(|_| std::fs::rename(&part, &to).map_err(|e| e.to_string())) {
        Ok(()) => {
            println!("{}", to.display());
            0
        }
        Err(e) => {
            std::fs::remove_file(&part).ok();
            eprintln!("catalyst-bridge: pulling {name}: {e}");
            1
        }
    }
}

// -------------------------------------------------------------- password ---

/// The robot's SSH password as the team set it, read from stdin (never an
/// argument: those show in `ps`); `--clear` goes back to GradleRIO's.
fn set_password(kind: Kind, clear: bool) -> i32 {
    let file = probe::password_file();
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().filter(|l| !l.starts_with(&format!("{}=", kind.name()))).map(str::to_owned).collect();
    if !clear {
        let mut line = String::new();
        if std::io::stdin().read_line(&mut line).is_err() {
            eprintln!("catalyst-bridge: give the password on a line of its own");
            return 2;
        }
        let password = line.trim_end_matches(['\r', '\n']);
        if password.contains('\n') {
            return 2;
        }
        lines.push(format!("{}={password}", kind.name()));
    }
    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
    if let Err(e) = crate::sys::write_private(&file, body.as_bytes()) {
        eprintln!("catalyst-bridge: saving {}: {e}", file.display());
        return 1;
    }
    share_with_bridge_group(&file);
    println!("{} password {}", kind.words(), if clear { "back to GradleRIO's" } else { "saved" });
    0
}

/// Readable by the catalyst group too (catalyst-host's), and no one else.
fn share_with_bridge_group(file: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        use std::os::unix::fs::PermissionsExt;
        let gid = std::fs::read_to_string("/etc/group").ok().and_then(|t| t.lines().find_map(|l| {
            let mut f = l.split(':');
            (f.next() == Some("catalyst")).then(|| f.nth(1)?.parse::<u32>().ok()).flatten()
        }));
        if let (Some(gid), Ok(path)) = (gid, std::ffi::CString::new(file.as_os_str().as_bytes())) {
            // SAFETY: chown(2) on a path we just wrote; -1 keeps the owner.
            if unsafe { libc::chown(path.as_ptr(), u32::MAX, gid) } == 0 {
                std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o640)).ok();
            }
        }
    }
    #[cfg(not(unix))]
    let _ = file;
}
