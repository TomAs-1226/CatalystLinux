//! `catalyst-bridge logs`: the robot program's console. A Systemcore's from
//! the Catalyst Agent's recent log (polled), else its journal over SSH; a
//! roboRIO's from its user program log over SSH, then its netconsole (UDP
//! 6666, broadcast on the robot network) as it comes.

use std::time::{Duration, Instant};

use super::probe::{self, Login, Target};
use super::{deploy, stopping, Kind};

/// Netconsole's datagrams as console lines: a line may come in pieces, or
/// several in one datagram; carriage returns and padding go.
#[derive(Default)]
pub struct Netconsole {
    partial: Vec<u8>,
}

impl Netconsole {
    pub fn feed(&mut self, datagram: &[u8]) -> Vec<String> {
        let mut lines = Vec::new();
        for &b in datagram {
            match b {
                b'\n' => lines.push(self.take()),
                b'\r' | 0 => {}
                _ => self.partial.push(b),
            }
        }
        // A runaway line without an end is let go in pieces.
        if self.partial.len() > 8192 {
            lines.push(self.take());
        }
        lines
    }

    /// What is left without its end, as a line.
    pub fn flush(&mut self) -> Option<String> {
        (!self.partial.is_empty()).then(|| self.take())
    }

    fn take(&mut self) -> String {
        let line = String::from_utf8_lossy(&self.partial).into_owned();
        self.partial.clear();
        line
    }
}

/// A journal line as the console said it: without its time, host and unit
/// (`2026-11-16T10:02:11+0000 systemcore robot[812]: Robot program starting`).
pub fn console_line(line: &str) -> &str {
    if let Some((head, rest)) = line.split_once("]: ") {
        let words: Vec<&str> = head.split(' ').collect();
        if words.len() == 3 && words[2].contains('[') && words[0].contains(':') {
            return rest;
        }
    }
    line
}

/// The lines of `now` that come after what was already printed: the
/// agent's recent log is a window that moves on, so the overlap is found
/// and only what follows it is new.
pub fn new_lines<'a>(seen: &[String], now: &'a [String]) -> &'a [String] {
    for k in (1..=seen.len().min(now.len())).rev() {
        if seen[seen.len() - k..] == now[..k] {
            return &now[k..];
        }
    }
    now
}

fn agent_log(host: &str) -> Option<Vec<String>> {
    let v = crate::agent::get_within(host, "/api/system", Duration::from_millis(800), Duration::from_millis(1500)).ok()?;
    Some(v["robotProgram"]["log"].as_array()?.iter().filter_map(|l| l.as_str().map(str::to_owned)).collect())
}

fn print(line: &str) {
    println!("{line}");
}

/// Run `logs`. Returns the exit code.
pub fn run(target: &Target, follow: bool, lines: usize) -> i32 {
    let started = Instant::now();
    let Some(host) = target.address.clone() else {
        eprintln!("catalyst-bridge: no robot set on the handheld (Settings › Robot)");
        return 3;
    };
    let hint = super::known_kind(&host);
    // The agent (a Systemcore's) and whether the robot is there at all,
    // asked at once: an unreachable robot is known within 3 s.
    let asked = host.clone();
    let agent = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || if hint != Some(Kind::RoboRio) { agent_log(&asked) } else { None });
    let (reachable, _) = probe::reach(&host, Duration::from_secs(1));
    let agent = agent.ok().and_then(|t| t.join().ok()).flatten();
    if let Some(log) = agent {
        super::remember_kind(&host, Kind::Systemcore);
        let mut seen: Vec<String> = log;
        for l in &seen[seen.len().saturating_sub(lines)..] {
            print(console_line(l));
        }
        if !follow {
            return 0;
        }
        while !stopping() {
            std::thread::sleep(Duration::from_secs(1));
            let Some(now) = agent_log(&host) else { continue };
            for l in new_lines(&seen, &now) {
                print(console_line(l));
            }
            seen = now;
        }
        return 0;
    }
    if !reachable {
        eprintln!("catalyst-bridge: the robot is not reachable at {host}");
        return 3;
    }
    // Over SSH: the kind's own record of its console, then (following) the
    // journal, or the roboRIO's netconsole.
    let kinds: Vec<Kind> = match hint {
        Some(k) => vec![k],
        None => vec![Kind::Systemcore, Kind::RoboRio],
    };
    let mut kind = hint;
    for k in kinds {
        let left = Duration::from_secs(5).saturating_sub(started.elapsed());
        if left < Duration::from_millis(500) {
            break;
        }
        let r = deploy::recipe(k);
        let login = Login::for_kind(&host, k);
        match login.run(&r.history.replace("{lines}", &lines.to_string()), left.min(Duration::from_secs(3))) {
            Ok(ran) if ran.code == 0 || !ran.out.is_empty() => {
                for l in ran.out.lines() {
                    print(l);
                }
                kind = Some(k);
                super::remember_kind(&host, k);
                break;
            }
            // Not the robot first met: say so once, and log in no further.
            Ok(ran) if super::probe::key_changed(&ran.err) => {
                print(&format!("catalyst-bridge: {}", super::probe::KEY_CHANGED));
                return 1;
            }
            _ => {}
        }
    }
    if !follow {
        return 0;
    }
    match kind {
        Some(Kind::Systemcore) => {
            let login = Login::for_kind(&host, Kind::Systemcore);
            login.follow("journalctl -u robot -f -n 0 --no-pager -o cat", &mut |l| {
                print(l);
                !stopping()
            })
            .map(|_| 0)
            .unwrap_or(1)
        }
        _ => netconsole(),
    }
}

/// The roboRIO's netconsole, as it comes, until stopped.
fn netconsole() -> i32 {
    let socket = match bind(6666) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("catalyst-bridge: cannot listen for netconsole on UDP 6666: {e}");
            return 1;
        }
    };
    socket.set_read_timeout(Some(Duration::from_millis(250))).ok();
    let mut console = Netconsole::default();
    let mut buf = [0u8; 2048];
    while !stopping() {
        if let Ok(n) = socket.recv(&mut buf) {
            for l in console.feed(&buf[..n]) {
                print(&l);
            }
        }
    }
    if let Some(l) = console.flush() {
        print(&l);
    }
    0
}

/// UDP 6666 shared with any other listener (a second `logs --follow`):
/// netconsole is broadcast, so each gets every line.
#[cfg(target_os = "linux")]
fn bind(port: u16) -> std::io::Result<std::net::UdpSocket> {
    use std::os::fd::FromRawFd;
    // SAFETY: plain socket calls on a descriptor owned by the UdpSocket after.
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        let socket = std::net::UdpSocket::from_raw_fd(fd);
        let one: libc::c_int = 1;
        let size = std::mem::size_of::<libc::c_int>() as libc::socklen_t;
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEADDR, &one as *const _ as *const libc::c_void, size);
        libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_REUSEPORT, &one as *const _ as *const libc::c_void, size);
        let mut addr: libc::sockaddr_in = std::mem::zeroed();
        addr.sin_family = libc::AF_INET as libc::sa_family_t;
        addr.sin_port = port.to_be();
        if libc::bind(fd, &addr as *const _ as *const libc::sockaddr, std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(socket)
    }
}

#[cfg(not(target_os = "linux"))]
fn bind(port: u16) -> std::io::Result<std::net::UdpSocket> {
    std::net::UdpSocket::bind(("0.0.0.0", port))
}
