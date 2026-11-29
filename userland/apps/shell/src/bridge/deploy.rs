//! `catalyst-bridge deploy` and `rollback`: a team's own program onto the
//! robot between matches, and back again.
//!
//! Code only (bridge API 1): the one file the team's project builds (its jar,
//! or its C++ program) replaces the file of the same name the last full
//! GradleRIO deploy left on the robot. Dependency jars, native libraries and
//! `robotCommand(.args)` are never touched; a program whose name the robot's
//! command does not run is refused, since its dependencies may have changed.
//!
//! Safe to cut off at any moment (the iPad's cancel is a SIGKILL to the
//! whole job): the new file goes up under a temporary name, the old one is
//! kept as `<name>.prev` (a second name for the same file), and one rename
//! puts the new one in place. Only then is the program restarted, by a
//! command that finishes on the robot even if this end is gone. At every
//! point the robot has a whole program: the old one or the new one.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::probe::{self, Login, Port, Ran, Target};
use super::{Kind, Stage};

// --------------------------------------------------------------- recipes ---

/// How each kind of robot takes a program. The one place to change when a
/// robot's layout does.
pub struct Recipe {
    pub kind: Kind,
    /// The SSH login GradleRIO uses, and its default password (a team's own
    /// is set on the handheld: `catalyst-bridge password <kind>`).
    pub user: &'static str,
    pub password: &'static str,
    /// Where `robotCommand` and `robotCommand.args` are.
    pub home: &'static str,
    /// Where the team's program is, when the command names it without a folder.
    pub classpath: &'static str,
    /// Run after the new program is in place: stops the old one and starts it.
    pub restart: &'static str,
    /// Exits 0 while the robot program's process runs; `{name}` is the program's file name.
    pub running: &'static str,
    /// Where `--deploy-dir` puts the project's static files.
    pub deploy_dir: &'static str,
    /// The program's console so far, for `logs` (`{lines}`).
    pub history: &'static str,
}

pub const RECIPES: [Recipe; 2] = [
    // GradleRIO's roboRIO: admin with no password; the program in
    // /home/lvuser; frcKillRobot.sh -t -r stops it and has it started again.
    Recipe {
        kind: Kind::RoboRio,
        user: "admin",
        password: "",
        home: "/home/lvuser",
        classpath: "/home/lvuser",
        restart: ". /etc/profile.d/natinst-path.sh; /usr/local/frc/bin/frcKillRobot.sh -t -r",
        running: r#"for p in /proc/[0-9]*; do [ "${p#/proc/}" = "$$" ] && continue; c=$(tr '\0' ' ' < "$p/cmdline" 2>/dev/null) || continue; case "$c" in */{name}*) exit 0 ;; esac; done; exit 1"#,
        deploy_dir: "/home/lvuser/deploy",
        history: "tail -n {lines} /var/local/natinst/log/FRC_UserProgram.log 2>/dev/null",
    },
    // GradleRIO's Systemcore (its deploy/systemcore sources, as read for
    // Catalyst Code; first tried on a Systemcore with 1.6.0): systemcore /
    // systemcore; every jar of the program in wpilib/classpath, the native
    // libraries in wpilib/third-party/lib; the program is the robot unit.
    Recipe {
        kind: Kind::Systemcore,
        user: "systemcore",
        password: "systemcore",
        home: "/home/systemcore",
        classpath: "/home/systemcore/wpilib/classpath",
        restart: "sudo systemctl stop robot; sudo systemctl enable robot; sudo systemctl start robot; sudo sync",
        running: "systemctl is-active --quiet robot",
        deploy_dir: "/home/systemcore/deploy",
        history: "journalctl -u robot -n {lines} --no-pager -o cat 2>/dev/null",
    },
];

pub fn recipe(kind: Kind) -> &'static Recipe {
    RECIPES.iter().find(|r| r.kind == kind).expect("a recipe for every kind")
}

/// Each stage's limit (BRIDGE.md §4).
pub const CONNECT: Duration = Duration::from_secs(5);
pub const COPY: Duration = Duration::from_secs(60);
pub const RESTART: Duration = Duration::from_secs(15);
pub const VERIFY: Duration = Duration::from_secs(20);

// -------------------------------------------------------------- artifact ---

/// The program as built, checked here before anything is asked of the robot.
#[derive(Clone, Debug, PartialEq)]
pub struct Artifact {
    pub file: PathBuf,
    /// Its name on the robot: the jar's, or the C++ program's.
    pub name: String,
    pub bytes: u64,
    pub executable: bool,
}

/// A jar (a ZIP file named .jar), or a folder with one C++ program in it
/// (an ELF file that is not a library; `frcUserProgram` if there are more).
pub fn check_artifact(path: &Path) -> Result<Artifact, String> {
    let meta = std::fs::metadata(path).map_err(|_| format!("{} is not there", path.display()))?;
    if meta.is_file() {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if !name.ends_with(".jar") {
            return Err(format!("{name} is not a jar: give the jar from build/libs, or a folder with the C++ program"));
        }
        if magic(path, b"PK\x03\x04").is_none() {
            return Err(format!("{name} is not a jar (not a ZIP file)"));
        }
        return Ok(Artifact { file: path.to_owned(), name, bytes: meta.len(), executable: false });
    }
    let mut programs: Vec<PathBuf> = Vec::new();
    for dir in [path.to_owned(), path.join("lib")] {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if p.is_file() && !name.contains(".so") && magic(&p, b"\x7fELF").is_some() {
                programs.push(p);
            }
        }
    }
    let program = match programs.len() {
        0 => return Err(format!("{} has no C++ program in it", path.display())),
        1 => programs.remove(0),
        _ => programs.into_iter().find(|p| p.file_name().is_some_and(|n| n == "frcUserProgram")).ok_or_else(|| format!("{} has more than one program in it", path.display()))?,
    };
    let bytes = std::fs::metadata(&program).map(|m| m.len()).unwrap_or(0);
    let name = program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Ok(Artifact { file: program, name, bytes, executable: true })
}

fn magic(path: &Path, want: &[u8]) -> Option<()> {
    use std::io::Read;
    let mut head = vec![0u8; want.len()];
    std::fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    (head == want).then_some(())
}

// ------------------------------------------------------------- the robot ---

/// What the robot said of itself when asked first: its command and what
/// its program folder holds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub command: String,
    pub args: String,
    pub files: Vec<String>,
}

pub fn probe_sh(r: &Recipe) -> String {
    format!(
        "test -d {home} || exit 41; echo @@command; cat {home}/robotCommand 2>/dev/null; echo; echo @@args; cat {home}/robotCommand.args 2>/dev/null; echo; echo @@files; ls -1 {cp} 2>/dev/null; exit 0",
        home = probe::q(r.home),
        cp = probe::q(r.classpath)
    )
}

pub fn parse_layout(out: &str) -> Layout {
    let mut layout = Layout::default();
    let mut part = "";
    for line in out.lines() {
        match line.trim_end() {
            "@@command" | "@@args" | "@@files" => part = line.trim_end(),
            text => match part {
                "@@command" => layout.command.push_str(&format!("{text}\n")),
                "@@args" => layout.args.push_str(&format!("{text}\n")),
                "@@files" if !text.is_empty() => layout.files.push(text.to_owned()),
                _ => {}
            },
        }
    }
    layout
}

pub const DEPENDENCIES_CHANGED: &str = "dependencies changed since the last full deploy; deploy from a laptop with GradleRIO once";

/// Where the program goes on the robot: the file the robot's command names
/// by this name (in `robotCommand`, or on `-cp` in `robotCommand.args`), or
/// the one a `folder/*` class path takes in. None: the robot does not run a
/// program of this name, and the program is refused.
pub fn place(layout: &Layout, name: &str, r: &Recipe) -> Option<String> {
    let text = format!("{}\n{}", layout.command, layout.args);
    let tokens: Vec<&str> = text.split(|c: char| c.is_whitespace() || "\"':=,;".contains(c)).filter(|t| !t.is_empty()).collect();
    for t in &tokens {
        if t.rsplit('/').next() == Some(name) {
            return Some(if t.starts_with('/') { (*t).to_owned() } else { format!("{}/{name}", r.classpath) });
        }
    }
    let star = format!("{}/*", r.classpath);
    (tokens.contains(&star.as_str()) && layout.files.iter().any(|f| f == name)).then(|| format!("{}/{name}", r.classpath))
}

// ------------------------------------------------------------------ plan ---

/// One step of a deploy, as planned before any is taken.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// The new program, whole, under a temporary name beside the old one.
    Upload { tmp: String },
    /// The project's static files (`--deploy-dir`).
    Files { from: PathBuf },
    /// Checked whole (its size), the old one kept as `.prev`, then one
    /// rename puts the new one in place.
    Swap { tmp: String, path: String, bytes: u64, mode: &'static str },
    /// Stopped and started again, finishing on the robot even if cut off here.
    Restart,
    /// Its process up and NetworkTables answering within 20 s.
    Verify,
    /// The kept program renamed back into place.
    Restore { path: String },
}

impl Op {
    pub fn stage(&self) -> Stage {
        match self {
            Op::Upload { .. } | Op::Files { .. } | Op::Swap { .. } => Stage::Copy,
            Op::Restart => Stage::Restart,
            Op::Verify | Op::Restore { .. } => Stage::Verify,
        }
    }
}

pub fn temp_name(path: &str) -> String {
    match path.rsplit_once('/') {
        Some((dir, name)) => format!("{dir}/.{name}.catalyst-new"),
        None => format!(".{path}.catalyst-new"),
    }
}

/// A deploy's steps: up, swapped, restarted, verified. The program is never
/// stopped before the new one is in place.
pub fn plan(path: &str, art: &Artifact, files: Option<&Path>) -> Vec<Op> {
    let tmp = temp_name(path);
    let mut ops = vec![Op::Upload { tmp: tmp.clone() }];
    if let Some(from) = files {
        ops.push(Op::Files { from: from.to_owned() });
    }
    ops.push(Op::Swap { tmp, path: path.to_owned(), bytes: art.bytes, mode: if art.executable { "0755" } else { "0644" } });
    ops.push(Op::Restart);
    ops.push(Op::Verify);
    ops
}

/// What the deploy does when its program does not come up: the kept one back.
pub fn rollback_plan(path: &str) -> Vec<Op> {
    vec![Op::Restore { path: path.to_owned() }, Op::Restart, Op::Verify]
}

/// The robot's `sh` line for a step.
pub fn sh(op: &Op, r: &Recipe) -> Option<String> {
    let q = probe::q;
    Some(match op {
        Op::Upload { tmp } => format!("cat > {}", q(tmp)),
        Op::Swap { tmp, path, bytes, mode } => {
            let prev = format!("{path}.prev");
            format!(
                "test \"$(wc -c < {t})\" -eq {bytes} || {{ echo 'the copy on the robot is not whole' >&2; exit 1; }}; chmod {mode} {t} && {{ [ ! -e {p} ] || ln -f {p} {v}; }} && mv -f {t} {p} && sync",
                t = q(tmp),
                p = q(path),
                v = q(&prev)
            )
        }
        // nohup and a wait: the restart finishes on the robot however this end goes.
        Op::Restart => format!("nohup sh -c {} </dev/null >/dev/null 2>&1 & wait $!", q(r.restart)),
        Op::Restore { path } => {
            let prev = format!("{path}.prev");
            format!("test -e {v} || {{ echo 'no program kept' >&2; exit 44; }}; mv -f {v} {p} && sync", v = q(&prev), p = q(path))
        }
        Op::Files { .. } | Op::Verify => return None,
    })
}

// ------------------------------------------------------------- transport ---

/// The robot as a deploy sees it. The real one is SSH (`Ssh`); the tests
/// give a pretend one.
pub trait Robot {
    fn run(&mut self, sh: &str, limit: Duration) -> Result<Ran, String>;
    fn upload(&mut self, from: &Path, sh: &str, limit: Duration, sent: &mut dyn FnMut(u64)) -> Result<Ran, String>;
    fn files(&mut self, from: &Path, to: &str, limit: Duration) -> Result<(), String>;
    /// (its process runs, NetworkTables answers)
    fn program_up(&mut self, name: &str) -> (bool, bool);
    fn pause(&mut self, d: Duration);
    fn clock(&self) -> Instant;
}

pub struct Ssh {
    pub login: Login,
    pub recipe: &'static Recipe,
}

impl Robot for Ssh {
    fn run(&mut self, sh: &str, limit: Duration) -> Result<Ran, String> {
        self.login.run(sh, limit)
    }
    fn upload(&mut self, from: &Path, sh: &str, limit: Duration, sent: &mut dyn FnMut(u64)) -> Result<Ran, String> {
        self.login.run_with(sh, Some(from), limit, sent)
    }
    /// The project's static files: packed here with BusyBox's tar, unpacked
    /// there into a fresh folder, which then replaces the old in one rename.
    fn files(&mut self, from: &Path, to: &str, limit: Duration) -> Result<(), String> {
        let pack = std::env::temp_dir().join(format!("catalyst-bridge-deploy-{}.tar", std::process::id()));
        let made = std::process::Command::new("tar").arg("-C").arg(from).args(["-cf"]).arg(&pack).arg(".").status();
        if !made.is_ok_and(|s| s.success()) {
            return Err(format!("could not pack {}", from.display()));
        }
        let new = format!("{to}.catalyst-new");
        let line = format!("rm -rf {n} && mkdir -p {n} && tar -C {n} -xf - && rm -rf {o}.prev && {{ [ ! -e {o} ] || mv -f {o} {o}.prev; }} && mv -f {n} {o} && rm -rf {o}.prev && sync", n = probe::q(&new), o = probe::q(to));
        let ran = self.login.run_with(&line, Some(&pack), limit, &mut |_| {});
        std::fs::remove_file(&pack).ok();
        match ran {
            Ok(r) if r.code == 0 => Ok(()),
            Ok(r) => Err(first_words(&r.err, "the deploy folder could not be written")),
            Err(e) => Err(e),
        }
    }
    fn program_up(&mut self, name: &str) -> (bool, bool) {
        let nt = probe::port(&self.login.host, 5810, Duration::from_secs(1)).open();
        let line = self.recipe.running.replace("{name}", name);
        let process = self.login.run(&line, Duration::from_secs(5)).is_ok_and(|r| r.code == 0);
        (process, nt)
    }
    fn pause(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
    fn clock(&self) -> Instant {
        Instant::now()
    }
}

pub fn first_words(err: &str, otherwise: &str) -> String {
    err.lines().map(str::trim).rfind(|l| !l.is_empty()).map_or_else(|| otherwise.to_owned(), str::to_owned)
}

// ---------------------------------------------------------------- doing ---

/// How a deploy or rollback ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub ok: bool,
    pub robot: Option<String>,
    pub kind: Option<Kind>,
    pub bytes: Option<u64>,
    pub seconds: f64,
    pub restarted: bool,
    pub verified: bool,
    pub rolled_back: bool,
    pub dry_run: bool,
    pub restored: Option<String>,
    pub stage: Option<Stage>,
    pub error: Option<String>,
    /// The robot could not be reached at all (exit 3).
    pub unreachable: bool,
}

impl Outcome {
    pub fn failed(stage: Stage, error: impl Into<String>) -> Outcome {
        Outcome { stage: Some(stage), error: Some(error.into()), ..Outcome::default() }
    }

    pub fn exit_code(&self) -> i32 {
        match (self.ok, self.unreachable) {
            (true, _) => 0,
            (false, true) => 3,
            (false, false) => 1,
        }
    }

    pub fn deploy_json(&self) -> Value {
        json!({
            "ok": self.ok, "robot": self.robot, "kind": self.kind.map(Kind::name), "bytes": self.bytes,
            "seconds": (self.seconds * 10.0).round() / 10.0, "restarted": self.restarted, "verified": self.verified,
            "rolledBack": self.rolled_back, "dryRun": self.dry_run,
            "stage": self.stage.map(Stage::name), "error": self.error,
        })
    }

    pub fn rollback_json(&self) -> Value {
        json!({
            "ok": self.ok, "robot": self.robot, "kind": self.kind.map(Kind::name), "restored": self.restored,
            "restarted": self.restarted, "verified": self.verified,
            "stage": self.stage.map(Stage::name), "error": self.error,
        })
    }
}

/// Wait for the program: its process and NetworkTables, both, within 20 s.
pub fn verify(robot: &mut dyn Robot, name: &str, say: &mut dyn FnMut(&str)) -> Result<(), String> {
    say("waiting for the robot program and NetworkTables (up to 20 s)");
    let started = robot.clock();
    loop {
        let (process, nt) = robot.program_up(name);
        if process && nt {
            say(&format!("the robot program is up, NetworkTables answering ({:.1} s)", robot.clock().duration_since(started).as_secs_f32()));
            return Ok(());
        }
        if robot.clock().duration_since(started) >= VERIFY {
            return Err(match (process, nt) {
                (false, _) => "the robot program did not start within 20 s".into(),
                (true, false) => "the robot program runs but NetworkTables (5810) did not answer within 20 s".into(),
                _ => unreachable!(),
            });
        }
        robot.pause(Duration::from_secs(1));
    }
}

/// Carry out a deploy's plan on a robot that is already connected and has
/// said where the program goes. Rolls back on its own when verify fails,
/// unless told not to.
pub fn carry_out(robot: &mut dyn Robot, r: &Recipe, art: &Artifact, path: &str, files: Option<&Path>, rollback: bool, out: &mut Outcome, say: &mut dyn FnMut(&str)) {
    for op in plan(path, art, files) {
        if let Err(why) = take(robot, r, &op, art, say) {
            if op.stage() == Stage::Verify && rollback {
                say(&format!("{why}: putting the kept program back"));
                out.rolled_back = true;
                let mut back = Ok(());
                for undo in rollback_plan(path) {
                    if let Err(e) = take(robot, r, &undo, art, say) {
                        back = Err(e);
                        break;
                    }
                }
                *out = Outcome {
                    error: Some(match back {
                        Ok(()) => format!("{why}; rolled back to the kept program, which is running"),
                        Err(e) => format!("{why}; rolling back: {e}"),
                    }),
                    stage: Some(Stage::Verify),
                    ..out.clone()
                };
            } else {
                out.stage = Some(op.stage());
                out.error = Some(why);
            }
            return;
        }
        match op {
            Op::Restart => out.restarted = true,
            Op::Verify => out.verified = true,
            _ => {}
        }
    }
    out.ok = true;
}

fn take(robot: &mut dyn Robot, r: &Recipe, op: &Op, art: &Artifact, say: &mut dyn FnMut(&str)) -> Result<(), String> {
    match op {
        Op::Upload { .. } => {
            say(&format!("copying {} ({})", art.name, crate::tools::bytes(art.bytes as f64)));
            let line = sh(op, r).unwrap_or_default();
            let (total, mut told) = (art.bytes.max(1), 0u64);
            let ran = robot.upload(&art.file, &line, COPY, &mut |sent| {
                let tenth = sent * 10 / total;
                if tenth > told && tenth < 10 {
                    told = tenth;
                    println!("copied {}%", tenth * 10);
                }
            })?;
            if ran.code != 0 {
                return Err(first_words(&ran.err, "the robot did not take the copy"));
            }
            Ok(())
        }
        Op::Files { from } => {
            say(&format!("copying {} to {}", from.display(), r.deploy_dir));
            robot.files(from, r.deploy_dir, COPY)
        }
        Op::Swap { .. } | Op::Restore { .. } => {
            say(if matches!(op, Op::Swap { .. }) { "putting the new program in place (the old one kept)" } else { "putting the kept program back" });
            let ran = robot.run(&sh(op, r).unwrap_or_default(), RESTART)?;
            match ran.code {
                0 => Ok(()),
                44 => Err("no previous program is kept on the robot".into()),
                _ => Err(first_words(&ran.err, "the robot could not put the program in place")),
            }
        }
        Op::Restart => {
            say("restarting the robot program");
            let ran = robot.run(&sh(op, r).unwrap_or_default(), RESTART)?;
            if ran.code != 0 {
                return Err(first_words(&ran.err, "the robot's restart command failed"));
            }
            Ok(())
        }
        Op::Verify => verify(robot, &art.name, say),
    }
}

// ------------------------------------------------------------ connecting ---

/// The robot found and logged in to: which host answered, which kind it
/// is, and its layout.
pub struct Connected {
    pub ssh: Ssh,
    pub layout: Layout,
}

/// Find the robot (its address, then GradleRIO's other places for it) and
/// log in as the kind it is (the kind already known first). Within 5 s.
pub fn connect(target: &Target, hint: Option<Kind>, say: &mut dyn FnMut(&str)) -> Result<Connected, Outcome> {
    let started = Instant::now();
    if target.address.is_none() && target.team.is_none() {
        return Err(Outcome { unreachable: true, ..Outcome::failed(Stage::Connect, "no robot set on the handheld: set the team or the robot's address in Settings › Robot") });
    }
    let mut host = None;
    let mut refused = None;
    for place in probe::candidates(target, hint) {
        let left = CONNECT.saturating_sub(started.elapsed());
        if left < Duration::from_millis(200) {
            break;
        }
        match probe::port(&place, 22, left.min(Duration::from_millis(1200))) {
            Port::Open(_) => {
                host = Some(place);
                break;
            }
            Port::Refused(_) => refused = refused.or(Some(place)),
            Port::Silent => {}
        }
    }
    let Some(host) = host else {
        return Err(match refused {
            Some(at) => Outcome { robot: Some(at.clone()), ..Outcome::failed(Stage::Connect, format!("the robot at {at} refuses SSH (port 22)")) },
            None => Outcome {
                robot: target.address.clone(),
                unreachable: true,
                ..Outcome::failed(Stage::Connect, format!("the robot is not reachable at {}: is the cable in, and the robot on?", target.address.as_deref().unwrap_or("its usual addresses")))
            },
        });
    };
    let kinds: Vec<Kind> = hint.into_iter().chain([Kind::Systemcore, Kind::RoboRio].into_iter().filter(|k| Some(*k) != hint)).collect();
    let mut why = String::from("the robot refused the SSH login");
    for kind in kinds {
        let r = recipe(kind);
        let login = Login::for_kind(&host, kind);
        let left = CONNECT.saturating_sub(started.elapsed()).max(Duration::from_secs(2));
        match login.run(&probe_sh(r), left) {
            Ok(ran) if ran.code == 0 => {
                say(&format!("connected to the {} at {host} as {}", kind.words(), r.user));
                super::remember_kind(&host, kind);
                return Ok(Connected { ssh: Ssh { login, recipe: r }, layout: parse_layout(&ran.out) });
            }
            Ok(ran) if ran.code == 41 => {}
            // Not the robot first met (or the same one, reimaged): no other
            // login is tried, and nothing is sent to it.
            Ok(ran) if probe::key_changed(&ran.err) => {
                return Err(Outcome { robot: Some(host), ..Outcome::failed(Stage::Connect, probe::KEY_CHANGED) });
            }
            Ok(ran) if probe::refused_login(&ran.err) => {
                why = format!("the robot at {host} refused the login as {} (set its password with `catalyst-bridge password {}`)", r.user, kind.name());
            }
            Ok(ran) => why = first_words(&ran.err, "the robot's SSH said no"),
            Err(e) => why = e,
        }
    }
    Err(Outcome { robot: Some(host), ..Outcome::failed(Stage::Connect, why) })
}

// ------------------------------------------------------------------ lock ---

/// One deploy or rollback at a time: a lock under /run, let go when the
/// process ends, however it ends (the kernel drops an flock with the file).
pub struct Lock {
    _file: std::fs::File,
    #[cfg(not(unix))]
    path: PathBuf,
}

pub const ALREADY_RUNNING: &str = "A deploy is already running.";

pub fn lock_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CATALYST_BRIDGE_RUN") {
        return dir.into();
    }
    let run = Path::new("/run/catalyst-bridge");
    if run.is_dir() { run.to_owned() } else { std::env::temp_dir() }
}

impl Lock {
    pub fn take(dir: &Path) -> Result<Lock, String> {
        std::fs::create_dir_all(dir).ok();
        let path = dir.join("deploy.lock");
        #[cfg(unix)]
        {
            use std::os::fd::AsRawFd;
            let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|e| format!("cannot take the deploy lock: {e}"))?;
            // SAFETY: flock on a descriptor this File owns.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
                return Err(ALREADY_RUNNING.into());
            }
            Ok(Lock { _file: file })
        }
        #[cfg(not(unix))]
        {
            let file = std::fs::OpenOptions::new().create_new(true).write(true).open(&path).map_err(|_| ALREADY_RUNNING.to_string())?;
            Ok(Lock { _file: file, path })
        }
    }
}

#[cfg(not(unix))]
impl Drop for Lock {
    fn drop(&mut self) {
        std::fs::remove_file(&self.path).ok();
    }
}
