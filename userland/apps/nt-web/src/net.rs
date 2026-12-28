//! Sockets and threads: one accept loop per port and one short-lived thread
//! per connection, as telemetryd does. A connection thread alternates
//! between sending what the server queued for it and reading (with a short
//! timeout) what its client sends.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::{HeaderValue, StatusCode};
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Message, WebSocket};

use crate::http::{self, Route};
use crate::server::{Out, Server};
use crate::web;

/// What every connection thread shares.
pub struct Ctx {
    pub server: Mutex<Server>,
    /// The topics the page shows, e.g. `/Catalyst/Demo/`.
    pub prefix: String,
    /// Open sockets, both ports; more than `max_connections` are refused
    /// before a thread is spent on them.
    connections: AtomicUsize,
    max_connections: usize,
}

impl Ctx {
    pub fn new(server: Server, prefix: &str, max_connections: usize) -> Ctx {
        Ctx { server: Mutex::new(server), prefix: prefix.to_string(), connections: AtomicUsize::new(0), max_connections }
    }

    pub fn lock(&self) -> MutexGuard<'_, Server> {
        // A panic in one connection must not take the table with it.
        self.server.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// How long each read waits before the thread checks its queue again.
const POLL: Duration = Duration::from_millis(10);
/// Values queued per client before it counts as too slow and is dropped.
const QUEUE: usize = 2048;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Port {
    Nt,
    Web,
}

/// Holds one connection slot until dropped.
struct Slot<'a>(&'a AtomicUsize);
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Serves `listener` forever.
pub fn accept_loop(listener: TcpListener, ctx: Arc<Ctx>, port: Port) {
    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                // EMFILE and friends: back off instead of spinning.
                eprintln!("nt-web: accept: {e}");
                std::thread::sleep(Duration::from_millis(200));
                continue;
            }
        };
        let ctx = ctx.clone();
        // Small stacks: the board has 128 MB.
        let spawned = std::thread::Builder::new()
            .name("nt-web-client".into())
            .stack_size(256 * 1024)
            .spawn(move || serve(stream, &ctx, port));
        if let Err(e) = spawned {
            eprintln!("nt-web: spawn: {e}");
        }
    }
}

/// Waits (bounded) for a whole request head without consuming it, so a
/// WebSocket handshake can still read it.
fn peek_head(s: &TcpStream) -> Result<Vec<u8>, Route> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = vec![0u8; http::MAX_HEAD];
    loop {
        let n = s.peek(&mut buf).map_err(|_| Route::BadRequest)?;
        if n == 0 {
            return Err(Route::BadRequest);
        }
        if let Some(end) = http::head_end(&buf[..n]) {
            buf.truncate(end);
            return Ok(buf);
        }
        if n == buf.len() || Instant::now() >= deadline {
            return Err(Route::BadRequest);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn serve(mut stream: TcpStream, ctx: &Ctx, port: Port) {
    let _ = stream.set_nonblocking(false); // accepted sockets inherit it on some systems
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let _ = stream.set_nodelay(true);

    if ctx.connections.fetch_add(1, Ordering::Relaxed) >= ctx.max_connections {
        ctx.connections.fetch_sub(1, Ordering::Relaxed);
        let _ = stream.write_all(&http::busy_response());
        return;
    }
    let _slot = Slot(&ctx.connections);

    let head = match peek_head(&stream) {
        Ok(h) => h,
        Err(r) => {
            let _ = stream.write_all(&http::error_response(&r));
            return;
        }
    };
    let route = match port {
        Port::Nt => http::nt_route(&head),
        Port::Web => http::web_route(&head),
    };
    match route {
        Route::Nt(name) => return nt_session(stream, ctx, &name),
        Route::Feed => return web_session(stream, ctx),
        _ => {}
    }
    // Consume the request before answering: closing a socket with unread
    // input makes Linux send a reset, which can destroy the response.
    let mut sink = vec![0u8; head.len()];
    let _ = stream.read_exact(&mut sink);
    let body = match route {
        Route::Page => http::page_response(http::safe_host(&head).as_deref()),
        r => http::error_response(&r),
    };
    let _ = stream.write_all(&body);
    let _ = stream.flush();
}

fn reject(status: StatusCode, why: &str) -> ErrorResponse {
    let mut r = ErrorResponse::new(Some(why.to_string()));
    *r.status_mut() = status;
    r
}

/// Sends everything queued; false when the client is gone or was dropped.
fn send_queued(ws: &mut WebSocket<TcpStream>, rx: &Receiver<Out>) -> bool {
    let mut sent = false;
    loop {
        let m = match rx.try_recv() {
            Ok(Out::Text(t)) => Message::text(t),
            Ok(Out::Binary(b)) => Message::binary(b),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => return false,
        };
        if ws.write(m).is_err() {
            return false;
        }
        sent = true;
    }
    !sent || ws.flush().is_ok()
}

fn timed_out(e: &tungstenite::Error) -> bool {
    matches!(e, tungstenite::Error::Io(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut))
}

/// The NT handshake: answer with the NT4 subprotocol the client offered, or
/// refuse a client that offers none. (The error type is tungstenite's.)
#[allow(clippy::result_large_err)]
fn nt_handshake(req: &Request, mut resp: Response) -> Result<Response, ErrorResponse> {
    let offered = req.headers().get("Sec-WebSocket-Protocol").and_then(|v| v.to_str().ok());
    let Some(p) = http::pick_subprotocol(offered) else {
        return Err(reject(StatusCode::BAD_REQUEST, "nt-web: not an NT4 client (no NT4 subprotocol)"));
    };
    resp.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static(p));
    Ok(resp)
}

fn nt_session(stream: TcpStream, ctx: &Ctx, name: &str) {
    // Values are small; a schema or a big string array still fits in 1 MiB.
    let wcfg = WebSocketConfig::default().max_message_size(Some(1 << 20)).max_frame_size(Some(1 << 20));
    let Ok(mut ws) = tungstenite::accept_hdr_with_config(stream, nt_handshake, Some(wcfg)) else { return };
    let (tx, rx) = sync_channel(QUEUE);
    let Some(id) = ctx.lock().connect_nt(name, tx) else {
        eprintln!("nt-web: refusing NT client {name}: too many clients");
        let _ = ws.close(None);
        let _ = ws.flush();
        return;
    };
    eprintln!("nt-web: NT client {name} connected");
    let _ = ws.get_ref().set_read_timeout(Some(POLL));
    loop {
        if !send_queued(&mut ws, &rx) {
            break;
        }
        let r = match ws.read() {
            Ok(Message::Text(t)) => ctx.lock().handle_text(id, t.as_str()),
            Ok(Message::Binary(b)) => ctx.lock().handle_binary(id, &b),
            Ok(Message::Close(_)) => break,
            Ok(_) => Ok(()),
            Err(e) if timed_out(&e) => Ok(()),
            Err(_) => break,
        };
        if let Err(e) = r {
            eprintln!("nt-web: {name}: {e}");
        }
    }
    ctx.lock().disconnect(id);
    eprintln!("nt-web: NT client {name} left");
}

fn web_session(stream: TcpStream, ctx: &Ctx) {
    // The page sends nothing but closes: refuse anything bigger than 4 KiB.
    let wcfg = WebSocketConfig::default().max_message_size(Some(4096)).max_frame_size(Some(4096));
    let Ok(mut ws) = tungstenite::accept_with_config(stream, Some(wcfg)) else { return };
    let (tx, rx) = sync_channel(QUEUE);
    let Some(id) = ctx.lock().connect_web(&ctx.prefix, tx) else {
        let _ = ws.send(Message::text(r#"{"type":"full"}"#));
        let _ = ws.close(None);
        let _ = ws.flush();
        return;
    };
    let _ = ws.get_ref().set_read_timeout(Some(POLL));
    let mut last_ping = Instant::now();
    loop {
        if !send_queued(&mut ws, &rx) {
            break;
        }
        // A heartbeat, so the page can tell a quiet board from a dead link.
        if last_ping.elapsed() >= Duration::from_secs(1) {
            last_ping = Instant::now();
            let ping = web::ping(ctx.lock().stats());
            if ws.send(Message::text(ping)).is_err() {
                break;
            }
        }
        match ws.read() {
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(e) if timed_out(&e) => {}
            Err(_) => break,
        }
    }
    ctx.lock().disconnect(id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use catalyst_nt::{Publisher, Value};
    use serde_json::{json, Value as Json};
    use tungstenite::client::IntoClientRequest;

    /// Both ports on ephemeral addresses, served in the background.
    fn start() -> (Arc<Ctx>, u16, u16) {
        let ctx = Arc::new(Ctx::new(Server::default(), "/Catalyst/Demo/", 16));
        let nt = TcpListener::bind("127.0.0.1:0").unwrap();
        let web = TcpListener::bind("127.0.0.1:0").unwrap();
        let (np, wp) = (nt.local_addr().unwrap().port(), web.local_addr().unwrap().port());
        {
            let c = ctx.clone();
            std::thread::spawn(move || accept_loop(nt, c, Port::Nt));
            let c = ctx.clone();
            std::thread::spawn(move || accept_loop(web, c, Port::Web));
        }
        (ctx, np, wp)
    }

    fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn nt_client(port: u16, name: &str) -> WebSocket<TcpStream> {
        let s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut req = format!("ws://127.0.0.1:{port}/nt/{name}").into_client_request().unwrap();
        req.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static("v4.1.networktables.first.wpi.edu, networktables.first.wpi.edu"));
        tungstenite::client(req, s).unwrap().0
    }

    /// catalyst-demo's own publisher, connected to this server, publishes
    /// what catalyst-demo publishes; the table, an NT subscriber and the page
    /// feed all see it.
    #[test]
    fn catalyst_nt_publisher_end_to_end() {
        let (ctx, np, wp) = start();

        // A subscriber first, as AdvantageScope would be.
        let mut sub = nt_client(np, "AdvantageScope");
        let m = json!([{ "method": "subscribe", "params": { "topics": ["/Catalyst/"], "subuid": 1, "options": { "prefix": true } } }]);
        sub.send(Message::text(m.to_string())).unwrap();
        wait_for("the subscriber", || ctx.lock().stats().nt_clients == 1);

        let mut p = Publisher::connect_to("127.0.0.1", np, "catalyst-demo").unwrap();
        p.set("Demo/Bench/mem_bw", Value::Double(3.25)).unwrap();
        p.set_pose2d("Demo/Pose", 1.0, 2.0, 0.5).unwrap();
        p.set("Demo/Velocity", Value::DoubleArray(vec![0.1, 0.2, 0.3])).unwrap();
        p.set("Demo/Summary", Value::String("RK3506".into())).unwrap();
        p.flush().unwrap();

        wait_for("the values", || {
            p.pump();
            let s = ctx.lock();
            s.value("/Catalyst/Demo/Summary").and_then(|v| v.1).is_some()
                && s.value("/Catalyst/Demo/Pose").and_then(|v| v.1).is_some()
        });
        {
            let s = ctx.lock();
            assert_eq!(s.value("/Catalyst/Demo/Bench/mem_bw"), Some(("double", Some(&rmpv::Value::F64(3.25)))));
            let (ty, v) = s.value("/Catalyst/Demo/Pose").unwrap();
            assert_eq!(ty, "struct:Pose2d");
            assert_eq!(v.and_then(|v| v.as_slice()).map(<[u8]>::len), Some(24));
            assert!(s.value("/.schema/struct:Pose2d").is_some(), "the schema is published too");
            assert_eq!(s.stats().publishers, 1);
        }

        // The subscriber hears the topics announced and their values.
        let mut announced = 0;
        let mut values = 0;
        while announced < 4 || values < 4 {
            match sub.read().unwrap() {
                Message::Text(t) => {
                    let v: Json = serde_json::from_str(t.as_str()).unwrap();
                    announced += v.as_array().unwrap().iter().filter(|m| m["method"] == "announce").count();
                }
                Message::Binary(b) => values += crate::frame::decode(&b).unwrap().len(),
                _ => {}
            }
        }

        // The page's feed: hello, then the last values under the prefix.
        let s = TcpStream::connect(("127.0.0.1", wp)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let (mut ws, _) = tungstenite::client(format!("ws://127.0.0.1:{wp}/ws"), s).unwrap();
        let hello: Json = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
        assert_eq!(hello["type"], "hello");
        assert_eq!(hello["prefix"], "/Catalyst/Demo/");
        let mut seen = std::collections::BTreeMap::new();
        while seen.len() < 4 {
            let m: Json = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            if m["type"] == "value" {
                seen.insert(m["topic"].as_str().unwrap().to_string(), m["value"].clone());
            }
        }
        assert_eq!(seen["/Catalyst/Demo/Pose"], json!({ "x": 1.0, "y": 2.0, "theta": 0.5 }));
        assert_eq!(seen["/Catalyst/Demo/Velocity"], json!([0.1, 0.2, 0.3]));
        assert_eq!(seen["/Catalyst/Demo/Summary"], json!("RK3506"));
        // A live value reaches the page too.
        p.set("Demo/IMU/AccelZ", Value::Double(9.81)).unwrap();
        p.flush().unwrap();
        loop {
            let m: Json = serde_json::from_str(ws.read().unwrap().to_text().unwrap()).unwrap();
            if m["type"] == "value" && m["topic"] == "/Catalyst/Demo/IMU/AccelZ" {
                assert_eq!(m["value"], 9.81);
                break;
            }
        }

        // The publisher leaving takes its topics with it (the schema is retained).
        drop(p);
        wait_for("the publisher to leave", || ctx.lock().stats().publishers == 0);
        assert!(ctx.lock().value("/Catalyst/Demo/Pose").is_none());
        assert!(ctx.lock().value("/.schema/struct:Pose2d").is_some());
    }

    /// The handshake answers with 4.1, and time sync gives catalyst-nt an offset.
    #[test]
    fn handshake_and_time_sync() {
        let (_ctx, np, _wp) = start();
        let s = TcpStream::connect(("127.0.0.1", np)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut req = format!("ws://127.0.0.1:{np}/nt/test").into_client_request().unwrap();
        req.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static("v4.1.networktables.first.wpi.edu, networktables.first.wpi.edu"));
        let (mut ws, resp) = tungstenite::client(req, s).unwrap();
        assert_eq!(resp.headers().get("Sec-WebSocket-Protocol").unwrap(), "v4.1.networktables.first.wpi.edu");
        ws.send(Message::binary(catalyst_nt::time_sync_frame(1000))).unwrap();
        let reply = loop {
            if let Message::Binary(b) = ws.read().unwrap() {
                break b;
            }
        };
        assert!(catalyst_nt::offset_from_reply(&reply, 1200).is_some());

        // A client offering no NT subprotocol is refused at the handshake.
        let s = TcpStream::connect(("127.0.0.1", np)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        assert!(tungstenite::client(format!("ws://127.0.0.1:{np}/nt/x"), s).is_err());
    }

    /// The page over HTTP, with its CSP; nothing else on either port.
    #[test]
    fn serves_the_page_and_refuses_the_rest() {
        let (_ctx, np, wp) = start();
        let get = |port: u16, req: &str| {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s.write_all(req.as_bytes()).unwrap();
            let mut out = Vec::new();
            s.read_to_end(&mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let page = get(wp, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{wp}\r\n\r\n"));
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{}", &page[..page.len().min(200)]);
        assert!(page.contains(&format!("connect-src 'self' ws://127.0.0.1:{wp} wss://127.0.0.1:{wp};")));
        assert!(page.contains("<!DOCTYPE html>"));
        assert!(get(wp, "POST / HTTP/1.1\r\nContent-Length: 0\r\n\r\n").starts_with("HTTP/1.1 405"));
        assert!(get(wp, "GET /secret HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
        assert!(get(np, "GET / HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
    }
}
