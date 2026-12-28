//! The link to the robot: one NetworkTables 4.1 client connection that both
//! subscribes and publishes.
//!
//! Neither of the workspace's NT crates fits alone: `nt4` keeps only each
//! topic's latest value (two requests in one robot loop would lose one) and
//! never publishes, and `catalyst-nt`'s `Publisher` discards what it reads.
//! This module uses `catalyst-nt`'s frame helpers and runs its own session:
//!
//! - subscribes to `<base>/Request` with `"all": true` (every value, not
//!   just the latest) and, optionally, ghostd's fused pose;
//! - publishes `<base>/Response` (string), `<base>/Status` (double[]) and
//!   `<base>/Jobs` (string[], retained);
//! - reconnects on its own, every 2 s, while the robot is away.
//!
//! On (re)connecting, the server sends `Request`'s current value, which may
//! be a request already answered before the link dropped. A value older than
//! the subscription (by the server's clock) whose id was already taken is
//! skipped; anything else is taken, so a request is never lost to this rule.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::{Duration, Instant};

use catalyst_nt::{publish_message, time_sync_frame, value_frame, Value as NtValue};
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::{Message, WebSocket};

const SUBPROTOCOLS: &str = "v4.1.networktables.first.wpi.edu, networktables.first.wpi.edu";
/// The NT4 port.
pub const PORT: u16 = 5810;

/// The topics, under `base` (`/Catalyst/Arc/Jobs`).
#[derive(Clone, Debug)]
pub struct Topics {
    pub request: String,
    pub response: String,
    pub status: String,
    pub jobs: String,
}

impl Topics {
    pub fn under(base: &str) -> Topics {
        let b = base.trim_end_matches('/');
        Topics {
            request: format!("{b}/Request"),
            response: format!("{b}/Response"),
            status: format!("{b}/Status"),
            jobs: format!("{b}/Jobs"),
        }
    }
}

/// What the link serves.
pub trait Handler: Send + Sync {
    /// One request's text, as it arrived.
    fn request(&self, text: &str, received: Instant);
    /// The job names, published on `Jobs` at each connection.
    fn jobs(&self) -> Vec<String>;
    /// `[queued, running, workers, cpu_temp_c]`; the link adds the beat.
    fn status(&self) -> [f64; 4];
    /// The fused pose from ghostd (m, m, rad), when subscribed.
    fn pose(&self, _x: f64, _y: f64, _theta: f64) {}
}

/// The link's settings.
#[derive(Clone, Debug)]
pub struct Config {
    /// `host` or `host:port`.
    pub address: String,
    pub client_name: String,
    pub topics: Topics,
    /// A `struct:Pose2d` topic to hand to [`Handler::pose`], or none.
    pub pose_topic: Option<String>,
    pub status_period: Duration,
}

/// The ids of requests already taken, the last [`Seen::CAP`] of them.
#[derive(Default)]
pub struct Seen {
    order: VecDeque<u64>,
    set: HashSet<u64>,
}

impl Seen {
    pub const CAP: usize = 1024;

    pub fn contains(&self, id: u64) -> bool {
        self.set.contains(&id)
    }

    pub fn add(&mut self, id: u64) {
        if self.set.insert(id) {
            self.order.push_back(id);
            if self.order.len() > Self::CAP {
                if let Some(old) = self.order.pop_front() {
                    self.set.remove(&old);
                }
            }
        }
    }
}

/// Whether to take a Request value: skip it only when it is the replay of a
/// value from before this subscription and its id has been taken already.
pub fn take(seen: &Seen, id: u64, from_before_subscribing: bool) -> bool {
    !(from_before_subscribing && id != 0 && seen.contains(id))
}

/// Run the link until `stop` is set: connect, serve, reconnect.
pub fn run(cfg: &Config, handler: &dyn Handler, responses: &Receiver<String>, waker: &Waker, stop: &AtomicBool) {
    let mut seen = Seen::default();
    let mut beat = 0.0;
    let mut said = String::new();
    while !stop.load(Ordering::Relaxed) {
        let why = match session(cfg, handler, responses, waker, stop, &mut seen, &mut beat) {
            Ok(()) => return,
            Err(e) => e,
        };
        // Responses for a robot that is gone are of no use to the next one.
        while responses.try_recv().is_ok() {}
        if why != said {
            eprintln!("arc-jobs: {}: {why}", cfg.address);
            said = why;
        }
        let until = Instant::now() + Duration::from_secs(2);
        while Instant::now() < until && !stop.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(50));
        }
    }
}

struct Session {
    ws: WebSocket<TcpStream>,
    epoch: Instant,
    /// Server time minus client time, µs, once the server has answered.
    offset: Option<i64>,
    subscribed_at: i64,
}

impl Session {
    fn client_us(&self) -> i64 {
        self.epoch.elapsed().as_micros() as i64
    }

    fn server_us(&self) -> i64 {
        self.client_us() + self.offset.unwrap_or(0)
    }

    fn send_text(&mut self, text: String) -> Result<(), String> {
        self.ws.send(Message::text(text)).map_err(|e| format!("link lost ({e})"))
    }

    fn send_value(&mut self, pubuid: i64, v: &NtValue) -> Result<(), String> {
        let frame = value_frame(pubuid, self.server_us(), v);
        self.ws.send(Message::binary(frame)).map_err(|e| format!("link lost ({e})"))
    }

    fn sync(&mut self) -> Result<(), String> {
        let f = time_sync_frame(self.client_us());
        self.ws.send(Message::binary(f)).map_err(|e| format!("link lost ({e})"))
    }
}

const RESPONSE_UID: i64 = 0;
const STATUS_UID: i64 = 1;
const JOBS_UID: i64 = 2;

fn connect(address: &str, name: &str) -> Result<WebSocket<TcpStream>, String> {
    let address = if address.contains(':') { address.to_string() } else { format!("{address}:{PORT}") };
    let addr = address
        .to_socket_addrs()
        .map_err(|_| format!("cannot resolve {address}"))?
        .next()
        .ok_or_else(|| format!("cannot resolve {address}"))?;
    let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).map_err(|e| match e.kind() {
        std::io::ErrorKind::TimedOut => "no answer".to_string(),
        std::io::ErrorKind::ConnectionRefused => "robot code not running".to_string(),
        _ => format!("unreachable ({e})"),
    })?;
    stream.set_nodelay(true).ok();
    stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(3))).ok();
    let mut req = format!("ws://{address}/nt/{name}").into_client_request().map_err(|e| e.to_string())?;
    req.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static(SUBPROTOCOLS));
    let (ws, _) = tungstenite::client(req, stream).map_err(|e| format!("handshake refused ({e})"))?;
    Ok(ws)
}

fn session(
    cfg: &Config,
    handler: &dyn Handler,
    responses: &Receiver<String>,
    waker: &Waker,
    stop: &AtomicBool,
    seen: &mut Seen,
    beat: &mut f64,
) -> Result<(), String> {
    let ws = connect(&cfg.address, &cfg.client_name)?;
    let mut s = Session { ws, epoch: Instant::now(), offset: None, subscribed_at: 0 };
    let t = &cfg.topics;
    // The sync first, so its answer (and so the server's clock) comes back
    // before the subscription's first values.
    s.sync()?;
    let (resp, status, jobs, request) = (t.response.clone(), t.status.clone(), t.jobs.clone(), t.request.clone());
    s.send_text(publish_message(&resp, "string", RESPONSE_UID, false))?;
    s.send_text(publish_message(&status, "double[]", STATUS_UID, false))?;
    s.send_text(publish_message(&jobs, "string[]", JOBS_UID, true))?;
    s.subscribed_at = s.client_us();
    s.send_text(
        serde_json::json!([{
            "method": "subscribe",
            "params": { "topics": [request], "subuid": 1, "options": { "all": true } }
        }])
        .to_string(),
    )?;
    if let Some(pose) = &cfg.pose_topic {
        let msg = serde_json::json!([{
            "method": "subscribe",
            "params": { "topics": [pose], "subuid": 2, "options": { "periodic": 0.02 } }
        }]);
        s.send_text(msg.to_string())?;
    }
    s.send_value(JOBS_UID, &NtValue::StringArray(handler.jobs()))?;
    eprintln!("arc-jobs: connected to {}", cfg.address);

    let mut names: BTreeMap<i64, String> = BTreeMap::new();
    let mut first_request = true;
    let mut last_sync = Instant::now();
    let mut last_status = Instant::now().checked_sub(cfg.status_period).unwrap_or_else(Instant::now);
    let mut last_heard = Instant::now();
    let sync_every = Duration::from_secs(2);
    loop {
        if stop.load(Ordering::Relaxed) {
            s.ws.close(None).ok();
            return Ok(());
        }
        waker.drain();
        while let Ok(text) = responses.try_recv() {
            s.send_value(RESPONSE_UID, &NtValue::String(text))?;
        }
        if last_status.elapsed() >= cfg.status_period {
            last_status = Instant::now();
            *beat += 1.0;
            let [q, r, w, temp] = handler.status();
            s.send_value(STATUS_UID, &NtValue::DoubleArray(vec![*beat, q, r, w, temp]))?;
        }
        if last_sync.elapsed() >= sync_every {
            last_sync = Instant::now();
            s.sync()?;
        }
        // Everything the robot has sent, without waiting for more.
        s.ws.get_ref().set_nonblocking(true).map_err(|e| format!("link lost ({e})"))?;
        let read = loop {
            match s.ws.read() {
                Ok(Message::Text(text)) => {
                    last_heard = Instant::now();
                    announcements(&mut names, text.as_str());
                }
                Ok(Message::Binary(bytes)) => {
                    last_heard = Instant::now();
                    let mut cursor: &[u8] = &bytes;
                    while !cursor.is_empty() {
                        let Ok(rmpv::Value::Array(f)) = rmpv::decode::read_value(&mut cursor) else { break };
                        if f.len() != 4 {
                            continue;
                        }
                        let (Some(id), Some(ts)) = (f[0].as_i64(), f[1].as_i64()) else { continue };
                        if id == -1 {
                            if let Some(sent) = f[3].as_i64() {
                                let now = s.client_us();
                                s.offset = Some(ts + (now - sent).max(0) / 2 - now);
                            }
                            continue;
                        }
                        let Some(name) = names.get(&id) else { continue };
                        if *name == request {
                            let Some(text) = f[3].as_str() else { continue };
                            let received = Instant::now();
                            let before = match s.offset {
                                Some(off) => ts < s.subscribed_at + off,
                                None => first_request,
                            };
                            first_request = false;
                            let rid = crate::request::sniff_id(text);
                            if take(seen, rid, before) {
                                seen.add(rid);
                                handler.request(text, received);
                            }
                        } else if cfg.pose_topic.as_deref() == Some(name.as_str()) {
                            if let Some(b) = f[3].as_slice().filter(|b| b.len() == 24) {
                                let d = |i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
                                handler.pose(d(0), d(8), d(16));
                            }
                        }
                    }
                }
                Ok(Message::Close(_)) => break Err("closed by the robot".to_string()),
                Ok(_) => last_heard = Instant::now(),
                Err(tungstenite::Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => break Ok(()),
                Err(e) => break Err(format!("link lost ({e})")),
            }
        };
        s.ws.get_ref().set_nonblocking(false).map_err(|e| format!("link lost ({e})"))?;
        read?;
        // The sync every 2 s is answered, so silence means the link is gone.
        if last_heard.elapsed() > Duration::from_secs(6) {
            return Err("link lost (silent)".into());
        }
        // Sleep until the robot sends, a response is ready, or the next
        // status or sync is due.
        let due = (last_status + cfg.status_period).min(last_sync + sync_every);
        let wait = due.saturating_duration_since(Instant::now()).min(Duration::from_millis(100));
        wait_for(s.ws.get_ref(), waker, wait);
    }
}

/// Wakes the link when a response is ready: a pipe the link polls along
/// with its socket, so a response goes out at once, and the link otherwise
/// sleeps (about ten wakeups a second for the Status topic).
pub struct Waker {
    read: OwnedFd,
    write: OwnedFd,
}

impl Waker {
    pub fn new() -> std::io::Result<Waker> {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: pipe2 fills both descriptors, which are then owned here.
        unsafe {
            if libc::pipe2(fds.as_mut_ptr(), libc::O_NONBLOCK | libc::O_CLOEXEC) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Waker { read: OwnedFd::from_raw_fd(fds[0]), write: OwnedFd::from_raw_fd(fds[1]) })
        }
    }

    /// Wake the link (a full pipe already will).
    pub fn wake(&self) {
        // SAFETY: one byte from a valid buffer to our own pipe.
        unsafe {
            libc::write(self.write.as_raw_fd(), [1u8].as_ptr().cast(), 1);
        }
    }

    fn drain(&self) {
        let mut buf = [0u8; 64];
        // SAFETY: reading into a local buffer of its own length; non-blocking.
        while unsafe { libc::read(self.read.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
    }
}

/// Wait up to `wait` for the socket to be readable or the waker to be woken.
fn wait_for(sock: &TcpStream, waker: &Waker, wait: Duration) {
    let mut fds = [
        libc::pollfd { fd: sock.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        libc::pollfd { fd: waker.read.as_raw_fd(), events: libc::POLLIN, revents: 0 },
    ];
    // SAFETY: two valid pollfds, their count, a timeout in milliseconds.
    unsafe {
        libc::poll(fds.as_mut_ptr(), 2, wait.as_millis().min(1000) as libc::c_int);
    }
}

/// Topic announcements and removals: id → name.
fn announcements(names: &mut BTreeMap<i64, String>, text: &str) {
    let Ok(serde_json::Value::Array(messages)) = serde_json::from_str::<serde_json::Value>(text) else { return };
    for m in messages {
        let p = &m["params"];
        match (m["method"].as_str(), p["name"].as_str(), p["id"].as_i64()) {
            (Some("announce"), Some(name), Some(id)) => {
                names.insert(id, name.to_string());
            }
            (Some("unannounce"), _, Some(id)) => {
                names.remove(&id);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_sit_under_the_base() {
        let t = Topics::under("/Catalyst/Arc/Jobs/");
        assert_eq!(t.request, "/Catalyst/Arc/Jobs/Request");
        assert_eq!(t.response, "/Catalyst/Arc/Jobs/Response");
        assert_eq!(t.status, "/Catalyst/Arc/Jobs/Status");
        assert_eq!(t.jobs, "/Catalyst/Arc/Jobs/Jobs");
    }

    #[test]
    fn a_replayed_request_is_skipped_only_when_already_taken() {
        let mut seen = Seen::default();
        seen.add(5);
        assert!(!take(&seen, 5, true), "the replay of an answered request");
        assert!(take(&seen, 5, false), "a live value is always taken");
        assert!(take(&seen, 6, true), "a request from before the link that was never answered");
        assert!(take(&seen, 0, true), "no readable id: answered (with id 0)");
        for id in 100..100 + Seen::CAP as u64 {
            seen.add(id);
        }
        assert!(!seen.contains(5), "only the last {} are kept", Seen::CAP);
        assert!(seen.contains(100 + Seen::CAP as u64 - 1));
    }

    #[test]
    fn announcements_map_ids_to_names() {
        let mut names = BTreeMap::new();
        announcements(&mut names, r#"[{"method":"announce","params":{"name":"/a","id":3,"type":"string"}},{"method":"announce","params":{"name":"/b","id":4}}]"#);
        assert_eq!(names.get(&3).map(String::as_str), Some("/a"));
        announcements(&mut names, r#"[{"method":"unannounce","params":{"name":"/a","id":3}}]"#);
        assert!(!names.contains_key(&3));
        announcements(&mut names, "not json");
        assert_eq!(names.len(), 1);
    }
}
