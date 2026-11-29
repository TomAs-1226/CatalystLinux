//! What catalyst-bridge asks of the network, each with a time limit: the
//! robot's address and kind, a ping, a port, and SSH to the robot through
//! the image's Dropbear client.

use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::Kind;

// ---------------------------------------------------------------- target ---

/// The robot as the handheld has it set: the address it reaches it at and
/// the team, as the shell works them out (Settings › Robot, or the team
/// number from setup).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Target {
    pub address: Option<String>,
    pub team: Option<u32>,
}

/// The saved robot setting: a team number, an address, a name, or "demo".
pub fn saved_setting() -> Option<String> {
    std::fs::read_to_string(crate::config_path()).ok().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
}

/// The target from the saved setting, through the shell's own rules
/// (`screens::resolve_address`, `tools::robot_address`, `tools::team`). The
/// demo robot is no robot here.
pub fn target_from(setting: Option<&str>) -> Target {
    let Some(setting) = setting.filter(|s| *s != "demo") else { return Target::default() };
    let mut robot = crate::robot::Robot::none();
    robot.address = crate::screens::resolve_address(setting);
    // An address may carry NetworkTables' port; SSH and ping want the host.
    let address = crate::tools::robot_address(&robot).map(|a| host_of(&a).to_owned());
    Target { address, team: crate::tools::team(&robot) }
}

/// `host` from `host:port` (not an IPv6 address, which robots are not given).
pub fn host_of(address: &str) -> &str {
    match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') && port.parse::<u16>().is_ok() => host,
        _ => address,
    }
}

/// The places to look for the robot, in GradleRIO's order: the address set
/// first, then the kind's own names (a Systemcore's `robot.local`, a
/// roboRIO's mDNS name and its USB address).
pub fn candidates(target: &Target, kind: Option<Kind>) -> Vec<String> {
    let mut list: Vec<String> = target.address.iter().cloned().collect();
    let team = target.team;
    if kind != Some(Kind::RoboRio) {
        list.push("robot.local".into());
    }
    if kind != Some(Kind::Systemcore) {
        if let Some(team) = team {
            list.push(format!("roborio-{team}-frc.local"));
        }
        list.push("172.22.11.2".into());
    }
    list.dedup();
    list
}

/// The address resolved without waiting long: an IP address at once, a name
/// on a thread given `limit` (musl's resolver may wait seconds for a DNS
/// server that is not there).
pub fn resolve(host: &str, port: u16, limit: Duration) -> Option<SocketAddr> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, port));
    }
    let (tx, rx) = std::sync::mpsc::channel();
    let name = host.to_owned();
    std::thread::Builder::new()
        .stack_size(64 * 1024)
        .spawn(move || {
            let found = (name.as_str(), port).to_socket_addrs().ok().and_then(|mut a| a.find(SocketAddr::is_ipv4));
            tx.send(found).ok();
        })
        .ok()?;
    rx.recv_timeout(limit).ok().flatten()
}

// ----------------------------------------------------------------- ports ---

/// What a TCP port said when asked.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Port {
    /// Accepted, in this many ms.
    Open(f32),
    /// Refused: the machine is there, nothing listens.
    Refused(f32),
    /// No answer in time (or no route).
    Silent,
}

impl Port {
    pub fn answered(self) -> bool {
        !matches!(self, Port::Silent)
    }
    pub fn open(self) -> bool {
        matches!(self, Port::Open(_))
    }
    pub fn ms(self) -> Option<f32> {
        match self {
            Port::Open(ms) | Port::Refused(ms) => Some(ms),
            Port::Silent => None,
        }
    }
}

pub fn port(host: &str, port: u16, limit: Duration) -> Port {
    let started = Instant::now();
    let Some(addr) = resolve(host, port, limit) else { return Port::Silent };
    let left = limit.saturating_sub(started.elapsed()).max(Duration::from_millis(50));
    let at = Instant::now();
    match TcpStream::connect_timeout(&addr, left) {
        Ok(_) => Port::Open(at.elapsed().as_secs_f32() * 1000.0),
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionRefused => Port::Refused(at.elapsed().as_secs_f32() * 1000.0),
        Err(_) => Port::Silent,
    }
}

// ------------------------------------------------------------------ ping ---

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ping {
    Reply(f32),
    NoReply,
    /// This user may not open an ICMP socket here (the kernel's
    /// `ping_group_range`; the catalyst-host service lets its group).
    NotAllowed,
}

/// One echo request on an ICMP datagram socket, which needs no root.
#[cfg(target_os = "linux")]
pub fn ping(host: &str, limit: Duration) -> Ping {
    use std::os::fd::FromRawFd;
    let started = Instant::now();
    let Some(SocketAddr::V4(addr)) = resolve(host, 0, limit) else { return Ping::NoReply };
    // SAFETY: a plain socket(2); the descriptor is owned by the UdpSocket below.
    let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::IPPROTO_ICMP) };
    if fd < 0 {
        return Ping::NotAllowed;
    }
    // SAFETY: fd is a fresh, valid socket nothing else owns.
    let socket = unsafe { std::net::UdpSocket::from_raw_fd(fd) };
    let seq: u16 = (std::process::id() as u16).wrapping_mul(31);
    let mut packet = [0u8; 16];
    packet[0] = 8; // echo request
    packet[6..8].copy_from_slice(&seq.to_be_bytes());
    packet[8..].copy_from_slice(b"catalyst");
    let sum = checksum(&packet);
    packet[2..4].copy_from_slice(&sum.to_be_bytes());
    let sent = Instant::now();
    if socket.send_to(&packet, (*addr.ip(), 0)).is_err() {
        return Ping::NoReply;
    }
    let mut buf = [0u8; 128];
    loop {
        let left = limit.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Ping::NoReply;
        }
        socket.set_read_timeout(Some(left)).ok();
        match socket.recv(&mut buf) {
            Ok(n) if n >= 8 && buf[0] == 0 && buf[6..8] == seq.to_be_bytes() => return Ping::Reply(sent.elapsed().as_secs_f32() * 1000.0),
            Ok(_) => continue,
            Err(_) => return Ping::NoReply,
        }
    }
}

#[cfg(not(target_os = "linux"))]
pub fn ping(_host: &str, _limit: Duration) -> Ping {
    Ping::NotAllowed
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn checksum(bytes: &[u8]) -> u16 {
    let mut sum: u32 = bytes.chunks(2).map(|c| u32::from(c[0]) << 8 | u32::from(*c.get(1).unwrap_or(&0))).sum();
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// Whether the robot is there, and its round trip: a ping, or where ping is
/// not allowed, how fast its SSH port answers.
/// Both asked at once, so the whole takes `limit` at most.
pub fn reach(host: &str, limit: Duration) -> (bool, Option<f32>) {
    let name = host.to_owned();
    let ssh = std::thread::Builder::new().stack_size(64 * 1024).spawn(move || port(&name, 22, limit));
    let pinged = ping(host, limit);
    let ssh = ssh.ok().and_then(|t| t.join().ok()).unwrap_or(Port::Silent);
    match pinged {
        Ping::Reply(ms) => (true, Some(ms)),
        Ping::NoReply | Ping::NotAllowed => (ssh.answered(), ssh.ms()),
    }
}

// ------------------------------------------------------------------- ssh ---

/// The robot's SSH login: the kind's user, its password (GradleRIO's
/// default unless one is set on the handheld), and a key if one is
/// installed.
#[derive(Clone, Debug)]
pub struct Login {
    pub host: String,
    pub user: String,
    pub password: String,
    pub key: Option<PathBuf>,
}

/// What a remote command gave back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ran {
    pub code: i32,
    pub out: String,
    pub err: String,
}

/// The key catalyst-bridge logs in with when there is one: Dropbear's own
/// default place in the home of whoever runs it (`/data/catalyst-host/.ssh`
/// for the service).
pub fn installed_key() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let key = Path::new(&home).join(".ssh/id_dropbear");
    key.is_file().then_some(key)
}

/// Passwords set on the handheld, one `kind=password` a line; GradleRIO's
/// defaults otherwise.
pub fn password_file() -> PathBuf {
    crate::config_dir().join("robot-passwords")
}

pub fn password_for(kind: Kind, text: Option<&str>) -> String {
    text.and_then(|t| t.lines().find_map(|l| l.strip_prefix(kind.name())?.strip_prefix('=').map(str::to_owned)))
        .unwrap_or_else(|| super::deploy::recipe(kind).password.to_owned())
}

impl Login {
    pub fn for_kind(host: &str, kind: Kind) -> Login {
        let saved = std::fs::read_to_string(password_file()).ok();
        Login { host: host.to_owned(), user: super::deploy::recipe(kind).user.to_owned(), password: password_for(kind, saved.as_deref()), key: installed_key() }
    }

    /// dbclient, the password from the environment rather than a prompt.
    /// The robot's key is pinned on first contact (1.6.1): one `-y` takes a
    /// key never seen and keeps it in `~/.ssh/known_hosts`, and refuses one
    /// that changed, so nothing else answering at the robot's address is
    /// handed the team's password. A reimaged robot is let in again by
    /// `catalyst-bridge forget-robot` ([`KEY_CHANGED`] says so).
    fn command(&self, remote: &str) -> Command {
        let mut c = Command::new(ssh_program());
        c.args(["-y", "-T"]);
        if let Some(key) = &self.key {
            c.arg("-i").arg(key);
        }
        c.arg(format!("{}@{}", self.user, self.host)).arg(remote);
        c.env("DROPBEAR_PASSWORD", &self.password);
        c
    }

    /// Run `remote` (a line for the robot's `sh`), giving it `input` on its
    /// standard input when there is some, within `limit`.
    pub fn run(&self, remote: &str, limit: Duration) -> Result<Ran, String> {
        self.run_with(remote, None, limit, &mut |_| {})
    }

    /// Run `remote` with a file on its standard input, telling `sent` how
    /// much has gone.
    pub fn run_with(&self, remote: &str, input: Option<&Path>, limit: Duration, sent: &mut dyn FnMut(u64)) -> Result<Ran, String> {
        let mut command = self.command(remote);
        command.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = command.spawn().map_err(|e| format!("cannot start the SSH client ({}): {e}", ssh_program()))?;
        let started = Instant::now();
        let out = drain(child.stdout.take());
        let err = drain(child.stderr.take());
        if let (Some(path), Some(mut stdin)) = (input, child.stdin.take()) {
            let mut file = std::fs::File::open(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            let mut buf = vec![0u8; 64 * 1024];
            let mut total = 0u64;
            loop {
                if started.elapsed() > limit {
                    child.kill().ok();
                    child.wait().ok();
                    return Err(format!("timed out after {} s", limit.as_secs()));
                }
                let n = file.read(&mut buf).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
                if n == 0 {
                    break;
                }
                if stdin.write_all(&buf[..n]).is_err() {
                    break;
                }
                total += n as u64;
                sent(total);
            }
        }
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    let code = status.code().unwrap_or(-1);
                    return Ok(Ran { code, out: out.join().unwrap_or_default(), err: err.join().unwrap_or_default() });
                }
                Ok(None) if started.elapsed() < limit => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    child.kill().ok();
                    child.wait().ok();
                    return Err(format!("timed out after {} s", limit.as_secs()));
                }
            }
        }
    }

    /// Follow a remote command's output a line at a time until it ends or
    /// `stop` says so. The client stays in this process's group, so a job
    /// cancelled by its group leaves nothing behind.
    pub fn follow(&self, remote: &str, line: &mut dyn FnMut(&str) -> bool) -> Result<i32, String> {
        let mut command = self.command(remote);
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn().map_err(|e| format!("cannot start the SSH client: {e}"))?;
        let reader = std::io::BufReader::new(child.stdout.take().ok_or("no output")?);
        use std::io::BufRead;
        for text in reader.lines() {
            let Ok(text) = text else { break };
            if !line(&text) {
                break;
            }
        }
        child.kill().ok();
        Ok(child.wait().ok().and_then(|s| s.code()).unwrap_or(0))
    }
}

/// What a deploy says when the robot's key is not the one first met.
pub const KEY_CHANGED: &str = "the robot's SSH key changed since the handheld first met it. If the robot was reimaged, run `catalyst-bridge forget-robot` and deploy again; if not, something else may be answering at its address";

/// dbclient's words for a host whose key is not the one it kept
/// ("ssh-ed25519 host key mismatch for 10.58.5.2 !").
pub fn key_changed(err: &str) -> bool {
    err.to_ascii_lowercase().contains("host key mismatch")
}

/// Where dbclient keeps the keys it has met: `~/.ssh/known_hosts` of whoever
/// runs it (`/data/catalyst-host` for the service).
pub fn known_hosts() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| Path::new(&home).join(".ssh/known_hosts"))
}

/// `known_hosts` without the lines for `hosts` (a line's first field: a
/// name, `[name]:port`, or several of those with commas), and which of
/// `hosts` had one.
pub fn forget(text: &str, hosts: &[String]) -> (String, Vec<String>) {
    let name_of = |field: &str| -> String {
        let f = field.trim();
        match f.strip_prefix('[').and_then(|r| r.split_once(']')) {
            Some((name, _)) => name.to_owned(),
            None => f.to_owned(),
        }
    };
    let mut kept = String::new();
    let mut gone: Vec<String> = Vec::new();
    for line in text.lines() {
        let first = line.split_whitespace().next().unwrap_or("");
        let names: Vec<String> = first.split(',').map(name_of).collect();
        let matched: Vec<&String> = hosts.iter().filter(|h| names.iter().any(|n| n == *h)).collect();
        if matched.is_empty() || line.trim_start().starts_with('#') {
            kept.push_str(line);
            kept.push('\n');
        } else {
            for h in matched {
                if !gone.contains(h) {
                    gone.push(h.clone());
                }
            }
        }
    }
    (kept, gone)
}

/// An SSH client's words for a login it was refused, as opposed to a robot
/// it could not reach.
pub fn refused_login(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    ["auth", "permission denied", "password"].iter().any(|w| e.contains(w))
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut p) = pipe {
            let mut bytes = Vec::new();
            p.read_to_end(&mut bytes).ok();
            text = String::from_utf8_lossy(&bytes).into_owned();
        }
        text
    })
}

/// The image's Dropbear client; `CATALYST_SSH` for a test.
fn ssh_program() -> String {
    std::env::var("CATALYST_SSH").unwrap_or_else(|_| "dbclient".into())
}

/// A string as one word for the robot's `sh`.
pub fn q(s: &str) -> String {
    crate::tools::shell_quote(s)
}
