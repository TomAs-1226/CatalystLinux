//! # catalyst-nt
//!
//! A NetworkTables 4.1 **publisher** for the Catalyst Arc. It pushes sensor
//! telemetry into the `/Catalyst/` table that the user's [FrcCatalyst] library,
//! AdvantageScope and Shuffleboard all read, so a system package on the board
//! can publish values the driver station already knows how to display.
//!
//! The existing [`nt4`] crate is read-only by design (it subscribes, it never
//! publishes). This crate does the other half: it announces topics with the
//! NT4 `publish` method and streams values as MessagePack binary frames, the
//! same wire format WPILib's own `NetworkTablesSink` produces.
//!
//! [FrcCatalyst]: https://github.com/TomAs-1226/FrcCatalyst
//!
//! ## The Catalyst packet convention
//!
//! FrcCatalyst's `NetworkTablesSink` publishes everything under a root table
//! named `Catalyst` (so the full topic is `/Catalyst/<key>`), with one
//! NetworkTables *entry* per value. This crate mirrors that: [`Publisher`]
//! prefixes every key you give it with `Catalyst/`, and [`Publisher::set`]
//! writes a single value of a known NT type.
//!
//! ```no_run
//! use catalyst_nt::{Publisher, Value};
//!
//! let mut p = Publisher::connect("10.58.5.2", "catalyst-arc")?;
//! p.set("imu/pitch", Value::Double(-3.2));
//! p.set("imu/yaw", Value::Double(180.0));
//! p.set("di/1", Value::Bool(true));
//! p.flush();
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::{Message, WebSocket};

/// The NT4 port, and the WPILib subprotocols a server expects.
pub const PORT: u16 = 5810;
const SUBPROTOCOLS: &str = "v4.1.networktables.first.wpi.edu, networktables.first.wpi.edu";

/// The root table FrcCatalyst reads from.
pub const ROOT: &str = "Catalyst";

/// A NetworkTables value. Types follow WPILib's NT4 type ids.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    /// NT4 has no float; a float is published as a double.
    Double(f64),
    Int(i64),
    String(String),
    BoolArray(Vec<bool>),
    DoubleArray(Vec<f64>),
    IntArray(Vec<i64>),
    StringArray(Vec<String>),
    /// Raw bytes: structs, protobuf, or anything custom.
    Raw(Vec<u8>),
}

impl Value {
    fn type_id(&self) -> u8 {
        match self {
            Value::Bool(_) => 0,
            Value::Double(_) => 1,
            Value::Int(_) => 2,
            Value::String(_) => 4,
            Value::BoolArray(_) => 16,
            Value::DoubleArray(_) => 17,
            Value::IntArray(_) => 18,
            Value::StringArray(_) => 20,
            Value::Raw(_) => 21,
        }
    }
}

/// A live connection to a NetworkTables server, publishing under `/Catalyst/`.
pub struct Publisher {
    ws: WebSocket<TcpStream>,
    /// topic name -> the numeric id the server assigned when we announced it.
    topics: BTreeMap<String, i64>,
    next_id: i64,
    /// Values written but not yet sent; [`Publisher::flush`] sends them.
    pending: Vec<(i64, u64, Value)>,
    epoch: Instant,
    last_sync: Instant,
}

impl Publisher {
    /// Connect to the robot's NetworkTables server at `address` (a robot IP or
    /// host) and start publishing as `client_name` under `/Catalyst/`.
    pub fn connect(address: &str, client_name: &str) -> Result<Publisher, String> {
        let addr = address
            .to_socket_addrs()
            .map_err(|_| format!("cannot resolve {address}"))?
            .next()
            .ok_or_else(|| format!("cannot resolve {address}"))?;

        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500))
            .map_err(|_| "robot code not running".to_string())?;
        stream.set_nodelay(true).ok();
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
        stream.set_write_timeout(Some(Duration::from_secs(3))).ok();

        let mut req = format!("ws://{address}/nt/{client_name}")
            .into_client_request()
            .map_err(|e| e.to_string())?;
        req.headers_mut()
            .insert("Sec-WebSocket-Protocol", HeaderValue::from_static(SUBPROTOCOLS));

        let (ws, _) = tungstenite::client(req, stream).map_err(|_| "handshake refused".to_string())?;
        ws.get_ref().set_read_timeout(Some(Duration::from_millis(100))).ok();

        let mut p = Publisher {
            ws,
            topics: BTreeMap::new(),
            next_id: 0,
            pending: Vec::new(),
            epoch: Instant::now(),
            last_sync: Instant::now() - Duration::from_secs(10),
        };
        p.send_time_sync()?;
        Ok(p)
    }

    fn send_time_sync(&mut self) -> Result<(), String> {
        // NT4 time sync: [0, 0, [server_time_us, client_time_us]] in msgpack.
        let now = self.epoch.elapsed().as_micros() as i64;
        let payload = rmpv::Value::Array(vec![
            rmpv::Value::Integer(0.into()),
            rmpv::Value::Integer(0.into()),
            rmpv::Value::Array(vec![
                rmpv::Value::Integer(now.into()),
                rmpv::Value::Integer(now.into()),
            ]),
        ]);
        let mut buf = Vec::new();
        rmpv::encode::write_value(&mut buf, &payload).map_err(|e| e.to_string())?;
        self.ws.send(Message::Binary(buf)).map_err(|e| e.to_string())
    }

    /// Announce a topic (create it if needed) and return its numeric id.
    fn announce(&mut self, key: &str) -> Result<i64, String> {
        if let Some(&id) = self.topics.get(key) {
            return Ok(id);
        }
        // The server assigns ids; ours are negatives of a running counter, the
        // convention NT4 clients use for client-side topics.
        let id = -1 - self.next_id;
        self.next_id += 1;

        let full = format!("/{ROOT}/{key}");
        let announce = serde_json::json!([{
            "method": "publish",
            "params": {
                "name": full,
                "type": "double",       // re-typed per value before each set
                "pubuid": id,
                "properties": { "persistent": false }
            }
        }]);
        self.ws
            .send(Message::text(announce.to_string()))
            .map_err(|e| e.to_string())?;

        self.topics.insert(key.to_string(), id);
        Ok(id)
    }

    /// Stage a value for a topic. Call [`Publisher::flush`] to send it.
    pub fn set(&mut self, key: &str, value: Value) -> Result<(), String> {
        let id = self.announce(key)?;
        let now = self.epoch.elapsed().as_micros() as u64;
        self.pending.push((id, now, value));
        Ok(())
    }

    /// Send every value staged since the last flush.
    pub fn flush(&mut self) -> Result<(), String> {
        // Re-sync the clock at most every 2 s, as the read-only client does.
        if self.last_sync.elapsed() > Duration::from_secs(2) {
            self.last_sync = Instant::now();
            self.send_time_sync()?;
        }

        let batch = std::mem::take(&mut self.pending);
        for (id, ts, value) in batch {
            let v = value_to_msgpack(&value);
            // A binary value frame: [id, timestamp_us, type_id, value].
            let frame = rmpv::Value::Array(vec![
                rmpv::Value::Integer(id.into()),
                rmpv::Value::Integer((ts as i64).into()),
                rmpv::Value::Integer((value.type_id() as i64).into()),
                v,
            ]);
            let mut buf = Vec::new();
            rmpv::encode::write_value(&mut buf, &frame).map_err(|e| e.to_string())?;
            self.ws.send(Message::Binary(buf)).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Drain the read side so the socket never backs up. Returns on timeout.
    pub fn pump(&mut self) {
        let _ = self.ws.read();
    }
}

fn value_to_msgpack(v: &Value) -> rmpv::Value {
    match v {
        Value::Bool(b) => rmpv::Value::Boolean(*b),
        Value::Double(d) => rmpv::Value::F64(*d),
        Value::Int(i) => rmpv::Value::Integer((*i).into()),
        Value::String(s) => rmpv::Value::String(s.clone().into()),
        Value::BoolArray(a) => {
            rmpv::Value::Array(a.iter().map(|b| rmpv::Value::Boolean(*b)).collect())
        }
        Value::DoubleArray(a) => {
            rmpv::Value::Array(a.iter().map(|d| rmpv::Value::F64(*d)).collect())
        }
        Value::IntArray(a) => {
            rmpv::Value::Array(a.iter().map(|i| rmpv::Value::Integer((*i).into())).collect())
        }
        Value::StringArray(a) => {
            rmpv::Value::Array(a.iter().map(|s| rmpv::Value::String(s.clone().into())).collect())
        }
        Value::Raw(b) => rmpv::Value::Binary(b.clone()),
    }
}
