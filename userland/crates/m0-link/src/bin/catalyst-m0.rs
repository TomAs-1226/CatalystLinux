//! catalyst-m0: keeps the A7's rpmsg link to the Cortex-M0 up.
//!
//! ```text
//! catalyst-m0 [run]        the daemon (OpenRC: catalyst-m0)
//! catalyst-m0 ping [N]     N round trips through the daemon (default 1)
//! catalyst-m0 status       the daemon's view, then the firmware's status page
//! ```
//!
//! The kernel lets one program hold an rpmsg endpoint device, and the M0
//! answers whichever address spoke last, so the daemon is the only one that
//! talks to the M0. Everything else goes through it: `ping` and `status`
//! ask over the Unix socket `/run/catalyst/m0.sock` (one line in, one line
//! out), and the status page reads `/run/catalyst/m0`, rewritten every
//! second. The handshake and its timing are in `m0_link::session`.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("catalyst-m0: runs on the Catalyst Arc (Linux) only");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    std::process::exit(linux::main());
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fs;
    use std::io::{self, BufRead, BufReader, ErrorKind, Write};
    use std::os::unix::io::AsRawFd;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

    use m0_link::rpmsg::{self, Paths, RpmsgChannel};
    use m0_link::session::{Action, LinkState, Origin, PingRefused, Session};
    use m0_link::{encode, M0Channel, Msg};

    const HELP: &str = "\
catalyst-m0: the A7's link to the Catalyst Arc's Cortex-M0

  catalyst-m0 [run]      keep the link up (the catalyst-m0 service runs this)
  catalyst-m0 ping [N]   N round trips to the M0 through the running daemon
  catalyst-m0 status     the link as the daemon sees it, and the M0's status page

Environment (tests and bring-up only):
  CATALYST_M0_CTRL      the rpmsg control device   (/dev/rpmsg_ctrl0)
  CATALYST_M0_RUN_DIR   run file and socket        (/run/catalyst)
";
    const M0_STATUS: &str = "/sys/devices/platform/fff84000.mcu/status";

    fn run_dir() -> PathBuf {
        std::env::var_os("CATALYST_M0_RUN_DIR").map(PathBuf::from).unwrap_or_else(|| "/run/catalyst".into())
    }

    pub fn main() -> i32 {
        let args: Vec<String> = std::env::args().skip(1).collect();
        match args.first().map(String::as_str) {
            None | Some("run") => daemon(),
            Some("ping") => {
                let n = match args.get(1).map(|s| s.parse::<u32>()) {
                    None => 1,
                    Some(Ok(n)) if (1..=1000).contains(&n) => n,
                    _ => {
                        eprintln!("catalyst-m0: ping takes a count from 1 to 1000");
                        return 2;
                    }
                };
                ping(n)
            }
            Some("status") => status(),
            Some("-h" | "--help") => {
                print!("{HELP}");
                0
            }
            Some("--version") => {
                println!("catalyst-m0 {}", env!("CARGO_PKG_VERSION"));
                0
            }
            Some(a) => {
                eprintln!("catalyst-m0: unknown command {a:?} (see --help)");
                2
            }
        }
    }

    // ---- the clients ----------------------------------------------------

    fn ask(line: &str) -> io::Result<String> {
        let sock = run_dir().join("m0.sock");
        let mut s = UnixStream::connect(&sock).map_err(|e| {
            io::Error::new(e.kind(), format!("{}: {e} (is the catalyst-m0 service running?)", sock.display()))
        })?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.set_write_timeout(Some(Duration::from_secs(1)))?;
        s.write_all(line.as_bytes())?;
        s.write_all(b"\n")?;
        let mut out = String::new();
        io::Read::read_to_string(&mut s, &mut out)?;
        Ok(out)
    }

    fn ping(n: u32) -> i32 {
        let mut ok = 0;
        let mut best = u64::MAX;
        for i in 0..n {
            if i > 0 {
                std::thread::sleep(Duration::from_millis(200));
            }
            match ask("ping") {
                Ok(r) => {
                    let r = r.trim();
                    let get = |k: &str| r.split(' ').find_map(|w| w.strip_prefix(k)?.strip_prefix('='));
                    if r.starts_with("ok ") {
                        let rtt: u64 = get("rtt_us").and_then(|v| v.parse().ok()).unwrap_or(0);
                        let m0: u64 = get("m0_us").and_then(|v| v.parse().ok()).unwrap_or(0);
                        println!("M0 answered: round trip {rtt} us (M0 clock {:.6} s)", m0 as f64 / 1e6);
                        ok += 1;
                        best = best.min(rtt);
                    } else {
                        eprintln!("catalyst-m0: {r}");
                    }
                }
                Err(e) => {
                    eprintln!("catalyst-m0: {e}");
                    return 1;
                }
            }
        }
        if n > 1 && ok > 0 {
            println!("{ok}/{n} answered, best round trip {best} us");
        }
        if ok == n {
            0
        } else {
            1
        }
    }

    fn status() -> i32 {
        let mut code = 0;
        match ask("status") {
            Ok(s) => print!("{s}"),
            Err(e) => {
                eprintln!("catalyst-m0: {e}");
                code = 1;
            }
        }
        match fs::read_to_string(M0_STATUS) {
            Ok(s) => {
                println!("--- {M0_STATUS}");
                print!("{s}");
            }
            Err(e) => eprintln!("catalyst-m0: {M0_STATUS}: {e}"),
        }
        code
    }

    // ---- the daemon -----------------------------------------------------

    /// Bind the socket, which also makes this the only daemon: a socket
    /// that answers belongs to a running one; one that does not is stale.
    fn bind(path: &Path) -> io::Result<UnixListener> {
        match UnixListener::bind(path) {
            Ok(l) => Ok(l),
            Err(e) if e.kind() == ErrorKind::AddrInUse => {
                if UnixStream::connect(path).is_ok() {
                    return Err(io::Error::new(ErrorKind::AddrInUse, "another catalyst-m0 is already running"));
                }
                fs::remove_file(path)?;
                UnixListener::bind(path)
            }
            Err(e) => Err(e),
        }
    }

    fn wall_s() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }

    fn write_run_file(dir: &Path, text: &str) {
        let tmp = dir.join("m0.tmp");
        if fs::write(&tmp, text).is_ok() {
            let _ = fs::rename(&tmp, dir.join("m0"));
        }
    }

    fn reply(waiting: &mut HashMap<u64, UnixStream>, id: u64, line: &str) {
        if let Some(mut s) = waiting.remove(&id) {
            let _ = s.write_all(line.as_bytes());
            let _ = s.write_all(b"\n");
        }
    }

    struct Daemon {
        start: Instant,
        sess: Session,
        chan: Option<RpmsgChannel>,
        tx_seq: u16,
        paths: Paths,
        waiting: HashMap<u64, UnixStream>,
        next_id: u64,
        last_open_error: String,
    }

    impl Daemon {
        fn now(&self) -> u64 {
            self.start.elapsed().as_nanos() as u64
        }

        fn device(&self) -> String {
            self.chan.as_ref().map(|c| c.path().display().to_string()).unwrap_or_default()
        }

        fn close(&mut self, why: &str) {
            eprintln!("catalyst-m0: {}: {why}; reopening", self.device());
            self.chan = None;
            let now = self.now();
            for id in self.sess.closed(now) {
                reply(&mut self.waiting, id, "error the rpmsg device went away");
            }
        }

        /// Send one message. Returns false if the device had to be closed.
        fn send(&mut self, msg: &Msg) -> bool {
            let Some(chan) = self.chan.as_mut() else { return false };
            let frame = match encode(msg, self.tx_seq) {
                Ok(f) => f,
                Err(e) => {
                    eprintln!("catalyst-m0: cannot encode {msg:?}: {e:?}");
                    return true;
                }
            };
            match chan.send_frame(&frame) {
                Ok(()) => {
                    self.tx_seq = self.tx_seq.wrapping_add(1);
                    self.sess.sent(true);
                    true
                }
                Err(e) if rpmsg::is_busy(&e) => {
                    self.sess.sent(false);
                    true
                }
                Err(e) => {
                    self.close(&format!("write: {e}"));
                    false
                }
            }
        }

        fn act(&mut self) {
            loop {
                let now = self.now();
                let Some(a) = self.sess.poll(now) else { break };
                match a {
                    Action::Open => match RpmsgChannel::open(&self.paths) {
                        Ok(c) => {
                            eprintln!(
                                "catalyst-m0: opened {} ({}); handshaking with the M0",
                                c.path().display(),
                                if c.created() { "created through the control device" } else { "already there" }
                            );
                            self.last_open_error.clear();
                            self.chan = Some(c);
                            self.sess.opened(self.now());
                        }
                        Err(e) => {
                            let msg = e.to_string();
                            if msg != self.last_open_error {
                                eprintln!("catalyst-m0: no M0 endpoint: {msg}; retrying");
                                self.last_open_error = msg;
                            }
                            self.sess.open_failed(self.now());
                        }
                    },
                    Action::Send(m) => {
                        self.send(&m);
                    }
                }
            }
            let now = self.now();
            for id in self.sess.expire(now) {
                reply(&mut self.waiting, id, "error no answer from the M0 within 500 ms");
            }
        }

        fn read_device(&mut self) {
            loop {
                let Some(chan) = self.chan.as_mut() else { return };
                match chan.recv_frame() {
                    Ok(Some(bytes)) => {
                        let now = self.now();
                        if let Some(rt) = self.sess.received(now, &bytes) {
                            if let Origin::Client(id) = rt.origin {
                                let line = format!("ok rtt_us={} m0_us={}", rt.rtt_ns / 1000, rt.t_m0_us);
                                reply(&mut self.waiting, id, &line);
                            }
                        }
                    }
                    Ok(None) => return,
                    Err(e) => {
                        self.close(&format!("read: {e}"));
                        return;
                    }
                }
            }
        }

        fn client(&mut self, s: UnixStream) {
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
            let _ = s.set_write_timeout(Some(Duration::from_millis(200)));
            let mut line = String::new();
            let Ok(c) = s.try_clone() else { return };
            if BufReader::new(io::Read::take(c, 64)).read_line(&mut line).is_err() {
                return;
            }
            let mut s = s;
            match line.trim() {
                "ping" => {
                    let id = self.next_id;
                    self.next_id += 1;
                    let now = self.now();
                    match self.sess.client_ping(now, id) {
                        Ok(msg) => {
                            // The answer, the 500 ms expiry or a closed device
                            // replies to it.
                            self.waiting.insert(id, s);
                            self.send(&msg);
                        }
                        Err(PingRefused::NotLinked(st)) => {
                            let _ = writeln!(s, "error the M0 is not linked (link {})", st.as_str());
                        }
                        Err(PingRefused::Busy) => {
                            let _ = writeln!(s, "error too many pings waiting");
                        }
                    }
                }
                "status" => {
                    let now = self.now();
                    let _ = s.write_all(self.sess.status_text(now, wall_s(), &self.device()).as_bytes());
                }
                other => {
                    let _ = writeln!(s, "error unknown request {other:?}");
                }
            }
        }
    }

    fn daemon() -> i32 {
        let dir = run_dir();
        if let Err(e) = fs::create_dir_all(&dir) {
            eprintln!("catalyst-m0: {}: {e}", dir.display());
            return 1;
        }
        let sock = dir.join("m0.sock");
        let listener = match bind(&sock) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("catalyst-m0: {}: {e}", sock.display());
                return 1;
            }
        };
        if let Err(e) = listener.set_nonblocking(true) {
            eprintln!("catalyst-m0: {e}");
            return 1;
        }
        rpmsg::catch_stop_signals();

        let mut paths = Paths::default();
        if let Some(c) = std::env::var_os("CATALYST_M0_CTRL") {
            paths.ctrl = c.into();
        }
        let start = Instant::now();
        let mut d = Daemon {
            start,
            sess: Session::new(0),
            chan: None,
            tx_seq: 0,
            paths,
            waiting: HashMap::new(),
            next_id: 0,
            last_open_error: String::new(),
        };
        let mut last_state = d.sess.state();
        let mut next_write = 0u64;
        eprintln!("catalyst-m0: started; socket {}", sock.display());

        while !rpmsg::stop_requested() {
            d.act();

            let now = d.now();
            let wait_ns = d.sess.next_deadline_ns().saturating_sub(now).min(next_write.saturating_sub(now));
            // At most 250 ms, so a stop request is seen promptly.
            let timeout_ms = (wait_ns / 1_000_000).min(250) as i32;
            let mut fds = vec![listener.as_raw_fd()];
            if let Some(c) = &d.chan {
                fds.push(c.as_raw_fd());
            }
            let ready = match rpmsg::poll_readable(&fds, timeout_ms) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("catalyst-m0: poll: {e}");
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            if ready.get(1) == Some(&true) {
                d.read_device();
            }
            if ready[0] {
                while let Ok((s, _)) = listener.accept() {
                    d.client(s);
                }
            }

            let now = d.now();
            let st = d.sess.state();
            if st != last_state {
                match st {
                    LinkState::Linked => eprintln!("catalyst-m0: the M0 answers: link up"),
                    LinkState::Handshaking if last_state == LinkState::Linked => {
                        eprintln!("catalyst-m0: the M0 has been silent for 3 s: link lost, pinging")
                    }
                    _ => {}
                }
                last_state = st;
                next_write = now;
            }
            if now >= next_write {
                write_run_file(&dir, &d.sess.status_text(now, wall_s(), &d.device()));
                next_write = now + 1_000_000_000;
            }
        }

        eprintln!("catalyst-m0: stopping");
        let ids: Vec<u64> = d.waiting.keys().copied().collect();
        for id in ids {
            reply(&mut d.waiting, id, "error the daemon is stopping");
        }
        d.chan = None; // removes an endpoint this run made
        let _ = fs::remove_file(&sock);
        write_run_file(&dir, &format!("state=stopped\nupdated={}\n", wall_s()));
        0
    }
}
