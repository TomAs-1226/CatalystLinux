//! End to end: the service against a small NetworkTables 4.1 server in this
//! process, over a real socket, as FrcCatalyst's client would use it.

use std::collections::BTreeMap;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use arc_jobs::jobs::{self, can::CanMonitor, log::Recorder, sys::Sys, Env};
use arc_jobs::pool::{Pool, Reply};
use arc_jobs::{nt, Service, BASE};
use serde_json::{json, Value};
use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::{Message, WebSocket};

const REQUEST_ID: i64 = 7;

/// What the robot side sees and does.
enum ToServer {
    /// Publish these request texts, all in one WebSocket message.
    Requests(Vec<String>),
    /// Drop the connection (the robot's link blips).
    Drop,
}

struct Robot {
    to: Sender<ToServer>,
    responses: Receiver<Value>,
    status: Receiver<Vec<f64>>,
    jobs: Receiver<Vec<String>>,
    subscriptions: Receiver<Value>,
}

fn msgpack(v: &rmpv::Value) -> Vec<u8> {
    let mut b = Vec::new();
    rmpv::encode::write_value(&mut b, v).unwrap();
    b
}

/// The handshake callback's signature is tungstenite's.
#[allow(clippy::result_large_err)]
fn nt4_protocol(_: &Request, mut r: Response) -> Result<Response, ErrorResponse> {
    r.headers_mut().insert("Sec-WebSocket-Protocol", "v4.1.networktables.first.wpi.edu".parse().unwrap());
    Ok(r)
}

/// A one-client NT4 server: it keeps `Request`'s last value and sends it to
/// a client that subscribes (as a real server does), sends every request to
/// the subscriber, answers time syncs, and reports what the client publishes.
fn server() -> (u16, Robot) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (to_tx, to_rx) = mpsc::channel();
    let (resp_tx, responses) = mpsc::channel();
    let (status_tx, status) = mpsc::channel();
    let (jobs_tx, jobs) = mpsc::channel();
    let (sub_tx, subscriptions) = mpsc::channel();
    thread::spawn(move || {
        let epoch = Instant::now();
        let server_us = move || 1_000_000_000 + epoch.elapsed().as_micros() as i64;
        let mut last: Option<(String, i64)> = None;
        for stream in listener.incoming() {
            let stream = stream.unwrap();
            let mut ws: WebSocket<TcpStream> = tungstenite::accept_hdr(stream, nt4_protocol).unwrap();
            ws.get_ref().set_read_timeout(Some(Duration::from_millis(2))).unwrap();
            let mut pubs: BTreeMap<i64, String> = BTreeMap::new();
            let mut subscribed = false;
            'conn: loop {
                while let Ok(cmd) = to_rx.try_recv() {
                    match cmd {
                        ToServer::Drop => break 'conn,
                        ToServer::Requests(texts) => {
                            let mut buf = Vec::new();
                            for t in texts {
                                let ts = server_us();
                                last = Some((t.clone(), ts));
                                buf.extend(msgpack(&rmpv::Value::Array(vec![REQUEST_ID.into(), ts.into(), 4.into(), t.into()])));
                            }
                            if subscribed {
                                ws.send(Message::binary(buf)).unwrap();
                            }
                        }
                    }
                }
                match ws.read() {
                    Ok(Message::Text(t)) => {
                        let v: Value = serde_json::from_str(t.as_str()).unwrap();
                        for m in v.as_array().unwrap() {
                            let p = &m["params"];
                            match m["method"].as_str().unwrap() {
                                "publish" => {
                                    pubs.insert(p["pubuid"].as_i64().unwrap(), p["name"].as_str().unwrap().to_string());
                                }
                                "subscribe" => {
                                    sub_tx.send(p.clone()).unwrap();
                                    if p["topics"][0] == format!("{BASE}/Request") {
                                        subscribed = true;
                                        let a = json!([{"method": "announce", "params": {"name": format!("{BASE}/Request"), "id": REQUEST_ID, "type": "string", "properties": {}}}]);
                                        ws.send(Message::text(a.to_string())).unwrap();
                                        if let Some((text, ts)) = &last {
                                            let f = rmpv::Value::Array(vec![REQUEST_ID.into(), (*ts).into(), 4.into(), text.clone().into()]);
                                            ws.send(Message::binary(msgpack(&f))).unwrap();
                                        }
                                    }
                                }
                                _ => {}
                            }
                        }
                    }
                    Ok(Message::Binary(b)) => {
                        let mut cur: &[u8] = &b;
                        while !cur.is_empty() {
                            let f = rmpv::decode::read_value(&mut cur).unwrap();
                            let f = f.as_array().unwrap();
                            let id = f[0].as_i64().unwrap();
                            if id == -1 {
                                let reply = rmpv::Value::Array(vec![(-1).into(), server_us().into(), 2.into(), f[3].clone()]);
                                ws.send(Message::binary(msgpack(&reply))).unwrap();
                                continue;
                            }
                            let name = pubs[&id].clone();
                            if name.ends_with("/Response") {
                                let _ = resp_tx.send(serde_json::from_str(f[3].as_str().unwrap()).unwrap());
                            } else if name.ends_with("/Status") {
                                let _ = status_tx.send(f[3].as_array().unwrap().iter().map(|x| x.as_f64().unwrap()).collect());
                            } else if name.ends_with("/Jobs") {
                                let _ = jobs_tx.send(f[3].as_array().unwrap().iter().map(|x| x.as_str().unwrap().to_string()).collect());
                            }
                        }
                    }
                    Ok(Message::Close(_)) => break,
                    Ok(_) => {}
                    Err(tungstenite::Error::Io(e))
                        if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
                    Err(_) => break,
                }
            }
        }
    });
    (port, Robot { to: to_tx, responses, status, jobs, subscriptions })
}

/// The service, connected to the server on `port`.
fn service(port: u16, workers: usize, queue: usize) -> Arc<AtomicBool> {
    let logs = std::env::temp_dir().join(format!("arc-jobs-e2e-{}-{port}", std::process::id()));
    let env = Arc::new(Env {
        can: CanMonitor::new("", "/"),
        logs: Arc::new(Recorder::new(logs, 64 << 20, 16 << 20)),
        sys: Arc::new(Sys::new("/", "/")),
    });
    let (tx, rx) = mpsc::channel::<String>();
    let tx = Mutex::new(tx);
    let waker = Arc::new(nt::Waker::new().unwrap());
    let w2 = waker.clone();
    let reply: Reply = Arc::new(move |s| {
        let _ = tx.lock().unwrap().send(s);
        w2.wake();
    });
    let svc = Service { pool: Pool::new(jobs::registry(env.clone()), workers, queue, reply), env };
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    thread::spawn(move || {
        let cfg = nt::Config {
            address: format!("127.0.0.1:{port}"),
            client_name: "arc-jobs-test".into(),
            topics: nt::Topics::under(BASE),
            pose_topic: None,
            status_period: Duration::from_millis(100),
        };
        nt::run(&cfg, &svc, &rx, &waker, &s2);
    });
    stop
}

fn send(robot: &Robot, texts: Vec<String>) {
    robot.to.send(ToServer::Requests(texts)).unwrap();
}

fn response(robot: &Robot) -> Value {
    robot.responses.recv_timeout(Duration::from_secs(10)).expect("a response")
}

fn connected(robot: &Robot) {
    let sub = robot.subscriptions.recv_timeout(Duration::from_secs(10)).expect("the service subscribes");
    assert_eq!(sub["topics"], json!([format!("{BASE}/Request")]));
    assert_eq!(sub["options"]["all"], true, "every value, not just the latest");
}

#[test]
fn requests_are_answered_over_networktables() {
    let (port, robot) = server();
    let stop = service(port, 2, 64);
    connected(&robot);
    let jobs = robot.jobs.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(jobs, ["can.health", "echo", "ghost.smooth", "log.list", "log.start", "log.stop", "path.plan", "sys.status"]);

    send(&robot, vec![json!({"id": 1, "job": "echo", "args": {"payload": {"hello": "arc"}}}).to_string()]);
    let r = response(&robot);
    assert_eq!((r["id"].as_u64(), r["ok"].as_bool()), (Some(1), Some(true)));
    assert_eq!(r["result"]["payload"], json!({"hello": "arc"}));
    assert!(r["ms"].as_f64().unwrap() >= 0.0);

    // Failures are answered too, with the id when it can be read.
    send(&robot, vec![r#"{"id": 2, "job": "nope"}"#.into(), r#"{"id": 3, "job": "echo", "#.into(), "garbage".into()]);
    let mut got: Vec<Value> = (0..3).map(|_| response(&robot)).collect();
    got.sort_by_key(|r| r["id"].as_u64());
    assert_eq!((got[0]["id"].as_u64(), got[0]["ok"].as_bool()), (Some(0), Some(false)));
    assert_eq!(got[1]["error"], "unknown job \"nope\"");
    assert_eq!(got[2]["id"], 3);
    assert!(got[2]["error"].as_str().unwrap().starts_with("bad JSON"));

    // A plan, end to end.
    send(&robot, vec![json!({"id": 4, "job": "path.plan", "args": {
        "from": {"x": 1, "y": 1, "theta": 0}, "to": {"x": 3, "y": 1, "theta": 0}}}).to_string()]);
    let r = response(&robot);
    assert_eq!(r["id"], 4);
    if r["ok"] == true {
        assert!(r["result"]["duration"].as_f64().unwrap() > 0.5);
    } else {
        // Only under a slow emulator (armv7 tests on x86): its budget ran out.
        assert_eq!(r["error"], "no route within 200 ms of compute", "{r}");
    }

    // Status: every 100 ms, the beat counting up, the pool's size.
    let a = robot.status.recv_timeout(Duration::from_secs(2)).unwrap();
    let b = robot.status.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(a.len(), 5);
    assert!(b[0] > a[0], "the beat goes up");
    assert_eq!(b[3], 2.0, "workers");
    stop.store(true, Ordering::Relaxed);
}

#[test]
fn back_to_back_requests_are_all_answered_and_latency_is_low() {
    let (port, robot) = server();
    let stop = service(port, 2, 64);
    connected(&robot);
    // Fifty in one robot loop (one WebSocket message): none lost.
    send(&robot, (1..=50).map(|id| json!({"id": id, "job": "echo", "args": {"payload": id}}).to_string()).collect());
    let mut ids: Vec<u64> = (0..50).map(|_| response(&robot)["id"].as_u64().unwrap()).collect();
    ids.sort();
    assert_eq!(ids, (1..=50).collect::<Vec<u64>>());

    // Round trips one at a time, robot to Arc and back, over loopback.
    // The test server polls its socket every 2 ms, so part of this is its own.
    let mut rtt = Vec::new();
    let mut service_ms = 0.0;
    for id in 100..300u64 {
        let t0 = Instant::now();
        send(&robot, vec![json!({"id": id, "job": "echo", "args": {"payload": "x"}}).to_string()]);
        let r = response(&robot);
        assert_eq!(r["id"], id);
        rtt.push(t0.elapsed().as_secs_f64() * 1000.0);
        service_ms += r["ms"].as_f64().unwrap();
    }
    rtt.sort_by(f64::total_cmp);
    let (p50, p99) = (rtt[rtt.len() / 2], rtt[rtt.len() * 99 / 100]);
    let mean = rtt.iter().sum::<f64>() / rtt.len() as f64;
    eprintln!(
        "echo round trip over in-process NT4: mean {mean:.2} ms, p50 {p50:.2} ms, p99 {p99:.2} ms; in the service (\"ms\") mean {:.3} ms",
        service_ms / rtt.len() as f64
    );
    assert!(p50 < 20.0, "p50 {p50} ms");
    stop.store(true, Ordering::Relaxed);
}

#[test]
fn a_full_queue_is_busy_and_a_reconnect_does_not_answer_twice() {
    let (port, robot) = server();
    let stop = service(port, 1, 1);
    connected(&robot);
    // One runs, one waits, the third is refused.
    let slow = |id: u64| json!({"id": id, "job": "echo", "args": {"work_ms": 300}}).to_string();
    send(&robot, vec![slow(1)]);
    thread::sleep(Duration::from_millis(100));
    send(&robot, vec![slow(2), slow(3)]);
    let mut got: Vec<Value> = (0..3).map(|_| response(&robot)).collect();
    got.sort_by_key(|r| r["id"].as_u64());
    assert_eq!(got[0]["ok"], true);
    assert_eq!(got[1]["ok"], true);
    assert_eq!(got[2]["error"], "busy");

    // The link drops and comes back: the server replays Request's last
    // value (id 3, answered), which must not be answered again.
    robot.to.send(ToServer::Drop).unwrap();
    connected(&robot);
    send(&robot, vec![json!({"id": 4, "job": "echo"}).to_string()]);
    let r = response(&robot);
    assert_eq!(r["id"], 4, "the replayed id 3 was skipped: {r}");
    stop.store(true, Ordering::Relaxed);
}
