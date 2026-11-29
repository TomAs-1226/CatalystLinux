//! catalyst-bridge against BRIDGE.md: the arguments, the JSON shapes with
//! every field there, the exit codes, the deploy's plan and its safety at
//! every cut, rolling back, the lock, and the consoles' parsing.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::deploy::{self, Artifact, Layout, Op, Outcome, Robot};
use super::probe::{Port, Ran, Target};
use super::*;

fn args(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

// ------------------------------------------------------ the robot's key ---

#[test]
fn a_changed_robot_key_is_named_and_forget_robot_drops_only_its_lines() {
    // dbclient's own words when a kept key and the robot's differ.
    assert!(probe::key_changed("\n\nssh-ed25519 host key mismatch for 10.58.5.2 !\nFingerprint is SHA256:x\nExpected SHA256:y"));
    assert!(!probe::key_changed("Permission denied (publickey,password)"));
    assert!(probe::KEY_CHANGED.contains("catalyst-bridge forget-robot"));
    // Its lines go at every address it is looked for at; others stay.
    let text = "10.58.5.2 ssh-ed25519 AAAA1\nrobot.local ssh-ed25519 AAAA2\n[172.22.11.2]:22 ssh-rsa AAAA3\nother.host ssh-rsa AAAA4\nfoo,10.58.5.2 ssh-rsa AAAA5\n# a note\n";
    let hosts = vec!["10.58.5.2".to_owned(), "robot.local".to_owned(), "172.22.11.2".to_owned()];
    let (kept, gone) = probe::forget(text, &hosts);
    assert_eq!(kept, "other.host ssh-rsa AAAA4\n# a note\n");
    assert_eq!(gone, vec!["10.58.5.2", "robot.local", "172.22.11.2"]);
    // Nothing kept: nothing to forget, the file as it was.
    assert_eq!(probe::forget("other.host ssh-rsa AAAA4\n", &hosts), ("other.host ssh-rsa AAAA4\n".to_owned(), Vec::new()));
    assert_eq!(parse(&args("forget-robot --json")), Ok(Command::ForgetRobot { json: true }));
    assert_eq!(parse(&args("forget-robot")), Ok(Command::ForgetRobot { json: false }));
    assert!(parse(&args("forget-robot --follow")).is_err());
    assert!(parse(&args("forget-robot 10.58.5.2")).is_err());
}

// -------------------------------------------------------------- arguments ---

#[test]
fn bridge_arguments_parse_as_the_spec_writes_them() {
    assert_eq!(parse(&args("status --json")), Ok(Command::Status { json: true }));
    assert_eq!(
        parse(&args("deploy build/libs/Robot.jar --json --dry-run")),
        Ok(Command::Deploy { artifact: "build/libs/Robot.jar".into(), json: true, dry_run: true, rollback: true, deploy_dir: None })
    );
    assert_eq!(
        parse(&args("deploy x.jar --no-rollback --deploy-dir src/main/deploy")),
        Ok(Command::Deploy { artifact: "x.jar".into(), json: false, dry_run: false, rollback: false, deploy_dir: Some("src/main/deploy".into()) })
    );
    assert_eq!(parse(&args("logs")), Ok(Command::Logs { follow: false, lines: 200 }), "200 lines unless told");
    assert_eq!(parse(&args("logs --follow --lines 5")), Ok(Command::Logs { follow: true, lines: 5 }));
    assert_eq!(parse(&args("diag --json")), Ok(Command::Diag { json: true }));
    assert_eq!(parse(&args("rollback --json")), Ok(Command::Rollback { json: true }));
    assert_eq!(parse(&args("wpilog list --json")), Ok(Command::WpilogList { json: true }));
    assert_eq!(parse(&args("wpilog pull FRC_1.wpilog")), Ok(Command::WpilogPull { name: "FRC_1.wpilog".into() }));
    assert_eq!(parse(&args("password systemcore")), Ok(Command::Password { kind: Kind::Systemcore, clear: false }));
}

#[test]
fn bridge_bad_arguments_are_refused_with_exit_2() {
    for bad in ["", "frobnicate", "status --follow", "status extra", "deploy", "deploy a.jar b.jar", "deploy a.jar --force", "logs --lines", "logs --lines 0", "logs --lines many", "logs --json", "diag --lines 5", "wpilog", "wpilog pull", "wpilog list --follow", "password", "password laptop", "status --deploy-dir x"] {
        assert!(parse(&args(bad)).is_err(), "{bad:?} is refused");
    }
    assert_eq!(cli(&args("deploy")), 2);
    assert_eq!(cli(&args("logs --lines nope")), 2);
    assert_eq!(cli(&args("nothing-like-this")), 2);
}

// ------------------------------------------------------------------ status ---

fn has(v: &Value, path: &str) -> bool {
    let mut at = v;
    for key in path.split('.') {
        match at.get(key) {
            Some(next) => at = next,
            None => return false,
        }
    }
    true
}

#[test]
fn bridge_status_has_every_field_null_when_unknown() {
    let links: Vec<Value> = LINKS.iter().map(|(n, k)| json!({"name": n, "kind": k, "up": false, "address": null})).collect();
    let v = status_json(None, None, None, None, links, None, None, None);
    for path in ["api", "team", "robot.address", "robot.kind", "robot.reachable", "robot.rttMs", "robot.program", "robot.catalyst", "links", "internet", "storage.freeMB", "battery.percent", "battery.charging"] {
        assert!(has(&v, path), "status has {path}");
    }
    assert_eq!(v["api"], 1);
    assert_eq!(v["robot"]["reachable"], false, "no robot is not reachable");
    for path in ["team", "internet"] {
        assert!(v[path].is_null());
    }
    assert!(v["robot"]["kind"].is_null() && v["robot"]["program"].is_null() && v["robot"]["catalyst"].is_null() && v["robot"]["rttMs"].is_null());
    assert!(v["storage"]["freeMB"].is_null() && v["battery"]["percent"].is_null());
    // One line, as catalyst-host reads it.
    assert!(!v.to_string().contains('\n'));
}

#[test]
fn bridge_status_reports_a_robot_it_sees() {
    let seen = Seen { reachable: true, rtt: Some(1.83), nt: Port::Open(2.0), agent: Some(json!({"robotProgram": {"state": "active", "subState": "running"}})), catalyst: Some("2.0.0-rc.1".into()), systemcore_table: true };
    let v = status_json(Some(5805), Some("10.58.5.2"), Some(Kind::Systemcore), Some(&seen), vec![], Some(true), Some(812), Some((74, false)));
    assert_eq!(v["team"], 5805);
    assert_eq!(v["robot"], json!({"address": "10.58.5.2", "kind": "systemcore", "reachable": true, "rttMs": 1.8, "program": "running", "catalyst": "2.0.0-rc.1"}));
    assert_eq!(v["storage"]["freeMB"], 812);
    assert_eq!(v["battery"], json!({"percent": 74, "charging": false}));
}

#[test]
fn bridge_program_state_comes_from_the_agent_else_networktables() {
    let unit = |state: &str, sub: &str| json!({"state": state, "subState": sub});
    assert_eq!(program_from(Some(&unit("active", "running")), Port::Silent, true), Some("running"));
    assert_eq!(program_from(Some(&unit("failed", "failed")), Port::Silent, true), Some("crashed"));
    assert_eq!(program_from(Some(&unit("activating", "auto-restart")), Port::Silent, true), Some("crashed"));
    assert_eq!(program_from(Some(&unit("inactive", "dead")), Port::Silent, true), Some("stopped"));
    assert_eq!(program_from(Some(&unit("activating", "start")), Port::Silent, true), None, "starting is not a state the spec has");
    assert_eq!(program_from(None, Port::Open(1.0), true), Some("running"));
    assert_eq!(program_from(None, Port::Refused(1.0), true), Some("stopped"));
    assert_eq!(program_from(None, Port::Silent, false), None, "unknown is not false");
}

#[test]
fn bridge_kind_is_known_from_the_agent_its_tables_or_its_names() {
    assert_eq!(kind_from("10.58.5.2", true, false), Some(Kind::Systemcore));
    assert_eq!(kind_from("10.58.5.2", false, true), Some(Kind::Systemcore));
    assert_eq!(kind_from("roborio-5805-frc.local", false, false), Some(Kind::RoboRio));
    assert_eq!(kind_from("172.22.11.2", false, false), Some(Kind::RoboRio));
    assert_eq!(kind_from("10.58.5.2", false, false), None);
}

#[test]
fn bridge_links_and_internet_read_as_meant() {
    assert!(link_up(Some("up"), Some(0x1003), true));
    assert!(!link_up(Some("down"), Some(0x1002), false));
    assert!(link_up(Some("unknown"), Some(0x10d1), true), "a tunnel up with an address");
    assert!(!link_up(Some("unknown"), Some(0x1090), false));
    assert!(!link_up(None, None, false), "no such interface");
    assert_eq!(internet(false, Some(10)), Some(false));
    assert_eq!(internet(true, Some(600)), Some(true));
    assert_eq!(internet(true, Some(13 * 3600)), None, "a route and nothing more: unknown");
    assert_eq!(internet(true, None), None);
}

#[test]
fn bridge_target_follows_the_shells_robot_setting() {
    assert_eq!(probe::target_from(Some("5805")), Target { address: Some("10.58.5.2".into()), team: Some(5805) });
    assert_eq!(probe::target_from(Some("10.2.54.2")), Target { address: Some("10.2.54.2".into()), team: Some(254) });
    assert_eq!(probe::target_from(Some("10.58.5.2:5810")).address.as_deref(), Some("10.58.5.2"));
    assert_eq!(probe::target_from(Some("demo")), Target::default());
    assert_eq!(probe::target_from(None), Target::default());
    let t = Target { address: Some("10.58.5.2".into()), team: Some(5805) };
    assert_eq!(probe::candidates(&t, Some(Kind::Systemcore)), ["10.58.5.2", "robot.local"]);
    assert_eq!(probe::candidates(&t, Some(Kind::RoboRio)), ["10.58.5.2", "roborio-5805-frc.local", "172.22.11.2"]);
}

// ------------------------------------------------------------------ recipes ---

#[test]
fn bridge_each_kind_has_its_recipe() {
    let rio = deploy::recipe(Kind::RoboRio);
    assert_eq!((rio.user, rio.password, rio.home), ("admin", "", "/home/lvuser"));
    assert_eq!(rio.restart, ". /etc/profile.d/natinst-path.sh; /usr/local/frc/bin/frcKillRobot.sh -t -r");
    let sc = deploy::recipe(Kind::Systemcore);
    assert_eq!((sc.user, sc.password, sc.home, sc.classpath), ("systemcore", "systemcore", "/home/systemcore", "/home/systemcore/wpilib/classpath"));
    assert!(sc.restart.starts_with("sudo systemctl stop robot;") && sc.restart.contains("sudo systemctl start robot"));
    assert_eq!(probe::password_for(Kind::Systemcore, None), "systemcore");
    assert_eq!(probe::password_for(Kind::Systemcore, Some("roborio=x\nsystemcore=team5805\n")), "team5805", "a password set on the handheld wins");
    assert_eq!(probe::password_for(Kind::RoboRio, Some("systemcore=team5805\n")), "");
}

fn systemcore_layout() -> Layout {
    deploy::parse_layout(
        "@@command\n/usr/bin/java @/home/systemcore/robotCommand.args\n\n@@args\n-XX:+UseG1GC -Djava.library.path=/home/systemcore/wpilib/third-party/lib -cp /home/systemcore/wpilib/classpath/Robot.jar:/home/systemcore/wpilib/classpath/wpilibj.jar edu.wpi.first.wpilibj.RobotBase\n\n@@files\nRobot.jar\nwpilibj.jar\n",
    )
}

#[test]
fn bridge_code_only_takes_the_program_the_robot_runs() {
    let sc = deploy::recipe(Kind::Systemcore);
    let layout = systemcore_layout();
    assert_eq!(layout.files, ["Robot.jar", "wpilibj.jar"]);
    assert_eq!(deploy::place(&layout, "Robot.jar", sc).as_deref(), Some("/home/systemcore/wpilib/classpath/Robot.jar"));
    assert_eq!(deploy::place(&layout, "Other.jar", sc), None, "a jar the robot does not run is refused");
    let rio = deploy::recipe(Kind::RoboRio);
    let layout = deploy::parse_layout("@@command\n/usr/local/frc/JRE/bin/java -XX:+UseG1GC -Djava.library.path=/usr/local/frc/third-party/lib -jar \"/home/lvuser/Robot.jar\"\n@@args\n\n@@files\n");
    assert_eq!(deploy::place(&layout, "Robot.jar", rio).as_deref(), Some("/home/lvuser/Robot.jar"));
    let cpp = deploy::parse_layout("@@command\n/home/lvuser/frcUserProgram\n@@args\n@@files\n");
    assert_eq!(deploy::place(&cpp, "frcUserProgram", rio).as_deref(), Some("/home/lvuser/frcUserProgram"));
    // A class path of the whole folder takes the jar the folder has.
    let star = deploy::parse_layout("@@command\njava -cp /home/systemcore/wpilib/classpath/* Main\n@@args\n@@files\nRobot.jar\n");
    assert_eq!(deploy::place(&star, "Robot.jar", sc).as_deref(), Some("/home/systemcore/wpilib/classpath/Robot.jar"));
    assert_eq!(deploy::place(&star, "New.jar", sc), None);
    // Never a full deploy: nothing to replace.
    assert_eq!(deploy::place(&Layout::default(), "Robot.jar", sc), None);
    assert_eq!(deploy::DEPENDENCIES_CHANGED, "dependencies changed since the last full deploy; deploy from a laptop with GradleRIO once");
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("catalyst-bridge-test-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn bridge_artifacts_are_a_jar_or_a_folder_with_a_program() {
    let dir = temp("artifact");
    let jar = dir.join("Robot.jar");
    std::fs::write(&jar, b"PK\x03\x04rest").unwrap();
    let art = deploy::check_artifact(&jar).unwrap();
    assert_eq!((art.name.as_str(), art.bytes, art.executable), ("Robot.jar", 8, false));
    std::fs::write(dir.join("notes.txt"), b"hi").unwrap();
    assert!(deploy::check_artifact(&dir.join("notes.txt")).is_err());
    std::fs::write(dir.join("Fake.jar"), b"not a zip").unwrap();
    assert!(deploy::check_artifact(&dir.join("Fake.jar")).is_err());
    assert!(deploy::check_artifact(&dir.join("missing.jar")).is_err());
    let exe = dir.join("cpp");
    std::fs::create_dir_all(exe.join("lib")).unwrap();
    std::fs::write(exe.join("lib/libwpi.so"), b"\x7fELFlib").unwrap();
    assert!(deploy::check_artifact(&exe).is_err(), "a library is not the program");
    std::fs::write(exe.join("frcUserProgram"), b"\x7fELFprogram").unwrap();
    let art = deploy::check_artifact(&exe).unwrap();
    assert_eq!((art.name.as_str(), art.executable), ("frcUserProgram", true));
    std::fs::remove_dir_all(&dir).ok();
}

// ---------------------------------------------------------------- the plan ---

fn art() -> Artifact {
    Artifact { file: PathBuf::from("Robot.jar"), name: "Robot.jar".into(), bytes: 1234, executable: false }
}

const PATH: &str = "/home/systemcore/wpilib/classpath/Robot.jar";

#[test]
fn bridge_the_program_is_stopped_only_after_the_new_one_is_in_place() {
    let ops = deploy::plan(PATH, &art(), None);
    let at = |want: fn(&Op) -> bool| ops.iter().position(want).unwrap();
    let (upload, swap, restart, verify) = (at(|o| matches!(o, Op::Upload { .. })), at(|o| matches!(o, Op::Swap { .. })), at(|o| *o == Op::Restart), at(|o| *o == Op::Verify));
    assert!(upload < swap && swap < restart && restart < verify, "{ops:?}");
    let sc = deploy::recipe(Kind::Systemcore);
    // Nothing before the swap stops anything.
    for op in &ops[..=swap] {
        let line = deploy::sh(op, sc).unwrap_or_default();
        assert!(!line.contains("stop") && !line.contains("frcKillRobot"), "{line}");
    }
    let swap_sh = deploy::sh(&ops[swap], sc).unwrap();
    let keep = swap_sh.find("ln -f").expect("the old one kept");
    let rename = swap_sh.find("mv -f").expect("one rename");
    assert!(swap_sh.find("wc -c").unwrap() < keep && keep < rename, "checked whole, kept, then renamed: {swap_sh}");
    assert!(swap_sh.contains("'/home/systemcore/wpilib/classpath/.Robot.jar.catalyst-new'") && swap_sh.contains("'/home/systemcore/wpilib/classpath/Robot.jar.prev'"));
    assert_eq!(swap_sh.matches("mv -f").count(), 1, "exactly one rename into place");
    let restart_sh = deploy::sh(&Op::Restart, sc).unwrap();
    assert!(restart_sh.starts_with("nohup sh -c ") && restart_sh.ends_with("& wait $!"), "finishes on the robot when cut off: {restart_sh}");
    // The deploy folder, when given, goes up with the program, before the swap.
    let with_files = deploy::plan(PATH, &art(), Some(Path::new("src/main/deploy")));
    assert!(matches!(with_files[1], Op::Files { .. }) && matches!(with_files[2], Op::Swap { .. }));
}

/// The robot's program folder as the plan's steps leave it: what `Robot.jar`
/// is, what is kept, what is half-copied, and what runs.
#[derive(Clone, Debug, PartialEq)]
struct Folder {
    program: Option<&'static str>,
    prev: Option<&'static str>,
    temp: Option<&'static str>,
    running: Option<&'static str>,
}

/// Each step taken in its parts (a cut can fall between any two), on the model.
fn parts(op: &Op) -> Vec<fn(&mut Folder)> {
    match op {
        Op::Upload { .. } => vec![|f| f.temp = Some("half new"), |f| f.temp = Some("new")],
        Op::Files { .. } => vec![],
        Op::Swap { .. } => vec![|f| f.prev = f.program, |f| f.program = f.temp.take()],
        Op::Restart => vec![|f| f.running = None, |f| f.running = f.program],
        Op::Verify => vec![],
        Op::Restore { .. } => vec![|f| f.program = f.prev.take()],
    }
}

#[test]
fn bridge_a_deploy_cut_off_anywhere_leaves_a_whole_program() {
    let mut steps: Vec<fn(&mut Folder)> = Vec::new();
    for op in deploy::plan(PATH, &art(), None).iter().chain(deploy::rollback_plan(PATH).iter()) {
        steps.extend(parts(op));
    }
    for cut in 0..=steps.len() {
        let mut folder = Folder { program: Some("old"), prev: None, temp: None, running: Some("old") };
        for step in &steps[..cut] {
            step(&mut folder);
        }
        assert!(matches!(folder.program, Some("old") | Some("new")), "cut after {cut} parts: {folder:?}");
        // Stopped only within the restart, which runs on the robot to its end.
        if folder.running.is_none() {
            assert!(folder.program.is_some(), "stopped with a program to start: {folder:?}");
        }
    }
}

// -------------------------------------------------------------- the robot ---

/// A pretend robot: says yes to everything, records what it was asked, and
/// brings the program up after `comes_up_after` checks (never, if None).
struct Pretend {
    asked: Vec<String>,
    checks: usize,
    comes_up_after: Option<usize>,
    now: Instant,
    started: Instant,
}

impl Pretend {
    fn new(comes_up_after: Option<usize>) -> Pretend {
        let now = Instant::now();
        Pretend { asked: Vec::new(), checks: 0, comes_up_after, now, started: now }
    }
}

impl Robot for Pretend {
    fn run(&mut self, sh: &str, _: Duration) -> Result<Ran, String> {
        self.asked.push(sh.to_owned());
        Ok(Ran::default())
    }
    fn upload(&mut self, _: &Path, sh: &str, _: Duration, sent: &mut dyn FnMut(u64)) -> Result<Ran, String> {
        self.asked.push(format!("upload: {sh}"));
        sent(1234);
        Ok(Ran::default())
    }
    fn files(&mut self, _: &Path, to: &str, _: Duration) -> Result<(), String> {
        self.asked.push(format!("files: {to}"));
        Ok(())
    }
    fn program_up(&mut self, _: &str) -> (bool, bool) {
        self.checks += 1;
        let up = self.comes_up_after.is_some_and(|n| self.checks > n);
        (up, up)
    }
    fn pause(&mut self, d: Duration) {
        self.now += d;
    }
    fn clock(&self) -> Instant {
        self.now
    }
}

#[test]
fn bridge_a_good_deploy_is_verified() {
    let sc = deploy::recipe(Kind::Systemcore);
    let mut robot = Pretend::new(Some(3));
    let mut out = Outcome::default();
    deploy::carry_out(&mut robot, sc, &art(), PATH, None, true, &mut out, &mut |_| {});
    assert!(out.ok && out.restarted && out.verified && !out.rolled_back, "{out:?}");
    assert_eq!(out.exit_code(), 0);
    assert!(robot.asked[0].starts_with("upload: cat > "));
    assert!(robot.asked[1].contains("mv -f") && robot.asked[2].starts_with("nohup sh -c 'sudo systemctl stop robot;"), "{:?}", robot.asked);
    let v = out.deploy_json();
    for key in ["ok", "robot", "kind", "bytes", "seconds", "restarted", "verified", "rolledBack", "dryRun", "stage", "error"] {
        assert!(v.get(key).is_some(), "deploy JSON has {key}");
    }
    assert!(v["stage"].is_null() && v["error"].is_null());
}

#[test]
fn bridge_a_program_that_does_not_come_up_is_rolled_back() {
    let sc = deploy::recipe(Kind::Systemcore);
    // Never up after the deploy; the kept one then comes up (checks after the first 21).
    let mut robot = Pretend::new(Some(21));
    let mut out = Outcome { robot: Some("10.58.5.2".into()), kind: Some(Kind::Systemcore), ..Outcome::default() };
    deploy::carry_out(&mut robot, sc, &art(), PATH, None, true, &mut out, &mut |_| {});
    assert!(!out.ok && out.rolled_back && out.restarted && !out.verified, "{out:?}");
    assert_eq!(out.stage, Some(Stage::Verify));
    assert!(out.error.as_deref().unwrap().contains("rolled back"), "{:?}", out.error);
    assert!(robot.now.duration_since(robot.started) >= deploy::VERIFY, "it waited the whole 20 s");
    let restore = robot.asked.iter().position(|a| a.contains(".prev' '/home/systemcore/wpilib/classpath/Robot.jar'")).expect("the kept one renamed back");
    assert!(robot.asked[restore + 1].starts_with("nohup sh -c "), "and restarted: {:?}", robot.asked);
    let v = out.deploy_json();
    assert_eq!((v["ok"].clone(), v["stage"].clone(), v["rolledBack"].clone()), (json!(false), json!("verify"), json!(true)));
    assert_eq!(out.exit_code(), 1);

    // --no-rollback: left as it is, for a crash wanted on purpose.
    let mut robot = Pretend::new(None);
    let mut out = Outcome::default();
    deploy::carry_out(&mut robot, sc, &art(), PATH, None, false, &mut out, &mut |_| {});
    assert!(!out.ok && !out.rolled_back && out.stage == Some(Stage::Verify));
    assert!(!robot.asked.iter().any(|a| a.contains(".prev' '")), "nothing put back");
}

#[test]
fn bridge_exit_codes_follow_the_spec() {
    assert_eq!(Outcome { ok: true, ..Outcome::default() }.exit_code(), 0);
    assert_eq!(Outcome::failed(Stage::Copy, "x").exit_code(), 1);
    assert_eq!(Outcome { unreachable: true, ..Outcome::failed(Stage::Connect, "x") }.exit_code(), 3);
    let v = Outcome::failed(Stage::Artifact, deploy::ALREADY_RUNNING).deploy_json();
    assert_eq!((v["ok"].clone(), v["stage"].clone(), v["error"].clone()), (json!(false), json!("artifact"), json!("A deploy is already running.")));
    let r = Outcome::failed(Stage::Artifact, "no previous program is kept on the robot").rollback_json();
    for key in ["ok", "robot", "restored", "error"] {
        assert!(r.get(key).is_some(), "rollback JSON has {key}");
    }
}

#[test]
fn bridge_a_deploy_with_no_robot_set_is_unreachable() {
    let out = deploy::connect(&Target::default(), None, &mut |_| {}).err().unwrap();
    assert_eq!((out.stage, out.exit_code()), (Some(Stage::Connect), 3));
}

#[test]
fn bridge_one_deploy_at_a_time() {
    let dir = temp("lock");
    let first = deploy::Lock::take(&dir).expect("the first takes it");
    assert_eq!(deploy::Lock::take(&dir).err().as_deref(), Some(deploy::ALREADY_RUNNING), "a second is refused at once");
    drop(first);
    assert!(deploy::Lock::take(&dir).is_ok(), "free again once the first ends");
    std::fs::remove_dir_all(&dir).ok();
}

// --------------------------------------------------------------- consoles ---

#[test]
fn bridge_netconsole_datagrams_become_lines() {
    let mut nc = console::Netconsole::default();
    assert!(nc.feed(b"Robot program sta").is_empty(), "half a line waits");
    assert_eq!(nc.feed(b"rting\r\nWarning: loop overrun\n\0\0"), ["Robot program starting", "Warning: loop overrun"]);
    assert_eq!(nc.feed(b"one\ntwo\nthr"), ["one", "two"]);
    assert_eq!(nc.flush().as_deref(), Some("thr"));
    assert_eq!(nc.flush(), None);
    assert_eq!(nc.feed(b"\n"), [""], "an empty line is a line");
    assert_eq!(nc.feed("caf\u{e9} \u{2713}\n".as_bytes()), ["caf\u{e9} \u{2713}"]);
}

#[test]
fn bridge_journal_lines_read_as_the_console_said_them() {
    assert_eq!(console::console_line("2026-11-16T10:02:11+0000 systemcore robot[812]: ********** Robot program starting **********"), "********** Robot program starting **********");
    assert_eq!(console::console_line("Error at frc.robot.Robot: ]: odd"), "Error at frc.robot.Robot: ]: odd");
    assert_eq!(console::console_line("plain"), "plain");
}

#[test]
fn bridge_the_agents_log_window_gives_only_new_lines() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(console::new_lines(&s(&["a", "b", "c"]), &s(&["b", "c", "d", "e"])), &s(&["d", "e"])[..]);
    assert_eq!(console::new_lines(&s(&["a", "b"]), &s(&["a", "b"])), &[] as &[String]);
    assert_eq!(console::new_lines(&s(&["x"]), &s(&["p", "q"])), &s(&["p", "q"])[..], "no overlap: all of it");
    assert_eq!(console::new_lines(&s(&["a", "a"]), &s(&["a", "a", "a"])), &s(&["a"])[..], "repeated lines");
}

// ----------------------------------------------------------------- wpilog ---

#[test]
fn bridge_wpilog_listing_merges_robot_and_handheld() {
    let robot = vec![json!({"name": "FRC_2.wpilog", "bytes": 10, "modified": "2026-11-16T10:00:00Z"}), json!({"name": "../etc/passwd", "bytes": 1}), json!({"name": "FRC_1.wpilog", "bytes": 5})];
    let local = vec![("FRC_1.wpilog".to_owned(), 5, None), ("FRC_0.wpilog".to_owned(), 3, Some("2026-11-15T09:00:00+00:00".to_owned()))];
    let logs = merge_logs(&robot, &local);
    let names: Vec<&str> = logs.iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["FRC_2.wpilog", "FRC_1.wpilog", "FRC_0.wpilog"], "no path names; newest first");
    for l in &logs {
        for key in ["name", "bytes", "modified"] {
            assert!(l.get(key).is_some(), "{key} in {l}");
        }
    }
    assert!(logs[1]["modified"].is_null() && logs[1]["onHandheld"] == true);
    assert!(plain_log_name("FRC_20261116_100000.wpilog") && !plain_log_name("../x.wpilog") && !plain_log_name("x.txt"));
}
