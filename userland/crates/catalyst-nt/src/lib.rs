//! # catalyst-nt
//!
//! A NetworkTables 4.1 **publisher** for the Catalyst Arc. It pushes sensor
//! telemetry into the `/Catalyst/` table that the user's [FrcCatalyst] library,
//! AdvantageScope and Shuffleboard all read, so a system package on the board
//! can publish values the driver station already knows how to display.
//!
//! The existing `nt4` crate is read-only by design (it subscribes, it never
//! publishes). This crate does the other half: it announces topics with the
//! NT4 `publish` method and streams values as MessagePack binary frames, the
//! same wire format WPILib's own clients produce.
//!
//! [FrcCatalyst]: https://github.com/TomAs-1226/FrcCatalyst
//!
//! ## The Catalyst packet convention
//!
//! FrcCatalyst's `NetworkTablesSink` publishes everything under a root table
//! named `Catalyst` (so the full topic is `/Catalyst/<key>`), with one
//! NetworkTables topic per value. [`Publisher`] prefixes every key you give it
//! with `Catalyst/`. A topic's type is fixed by the first value written to it,
//! as in WPILib; writing a value of another type to it is an error.
//!
//! ## Structs
//!
//! WPILib publishes geometry as *structs*: a raw topic whose type string is
//! `struct:<Name>`, with the layout described once on `/.schema/struct:<Name>`.
//! [`Publisher::set_pose2d`] and [`Publisher::set_pose2d_array`] publish
//! `Pose2d` exactly as `getStructTopic(key, Pose2d.struct)` does, so
//! AdvantageScope draws them as robot poses. Other structs go through
//! [`Publisher::set_struct`] with their own [`StructType`].
//!
//! ```no_run
//! use catalyst_nt::{Publisher, Value};
//!
//! let mut p = Publisher::connect("10.58.5.2", "catalyst-arc")?;
//! p.set("imu/pitch", Value::Double(-3.2))?;
//! p.set("di/1", Value::Bool(true))?;
//! p.set_pose2d("Ghost/Pose", 1.0, 2.0, 0.5)?;
//! p.flush()?;
//! # Ok::<(), String>(())
//! ```

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, BTreeSet};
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

/// The NT4 data-type id for raw bytes, which structs are sent as.
const RAW_TYPE_ID: u8 = 5;

/// A NetworkTables value. Type ids follow the NT4.1 spec.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Double(f64),
    Int(i64),
    Float(f32),
    String(String),
    BoolArray(Vec<bool>),
    DoubleArray(Vec<f64>),
    IntArray(Vec<i64>),
    FloatArray(Vec<f32>),
    StringArray(Vec<String>),
    /// Raw bytes, published with the type string `raw`.
    Raw(Vec<u8>),
    /// A WPILib struct (or array of structs), or a struct schema: raw bytes
    /// published under the given type string (`struct:<Name>`,
    /// `struct:<Name>[]` or `structschema`).
    Struct { type_string: String, bytes: Vec<u8> },
}

impl Value {
    /// The NT4 data-type id that goes in each binary value frame.
    pub fn type_id(&self) -> u8 {
        match self {
            Value::Bool(_) => 0,
            Value::Double(_) => 1,
            Value::Int(_) => 2,
            Value::Float(_) => 3,
            Value::String(_) => 4,
            Value::Raw(_) | Value::Struct { .. } => RAW_TYPE_ID,
            Value::BoolArray(_) => 16,
            Value::DoubleArray(_) => 17,
            Value::IntArray(_) => 18,
            Value::FloatArray(_) => 19,
            Value::StringArray(_) => 20,
        }
    }

    /// The type string a topic carrying this value is announced with.
    pub fn type_string(&self) -> &str {
        match self {
            Value::Bool(_) => "boolean",
            Value::Double(_) => "double",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::String(_) => "string",
            Value::Raw(_) => "raw",
            Value::Struct { type_string, .. } => type_string,
            Value::BoolArray(_) => "boolean[]",
            Value::DoubleArray(_) => "double[]",
            Value::IntArray(_) => "int[]",
            Value::FloatArray(_) => "float[]",
            Value::StringArray(_) => "string[]",
        }
    }
}

/// A WPILib struct type: its name and its schema, plus the struct types its
/// fields use (which need their own schemas published).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructType {
    /// The type name, e.g. `Pose2d`.
    pub name: &'static str,
    /// The schema, in WPILib's struct schema language.
    pub schema: &'static str,
    /// Struct types the schema refers to.
    pub nested: &'static [StructType],
}

/// WPILib's `Translation2d`: two doubles, metres.
pub const TRANSLATION2D: StructType =
    StructType { name: "Translation2d", schema: "double x;double y", nested: &[] };
/// WPILib's `Rotation2d`: one double, radians.
pub const ROTATION2D: StructType = StructType { name: "Rotation2d", schema: "double value", nested: &[] };
/// WPILib's `Pose2d`: a translation then a rotation, 24 bytes little-endian.
pub const POSE2D: StructType = StructType {
    name: "Pose2d",
    schema: "Translation2d translation;Rotation2d rotation",
    nested: &[TRANSLATION2D, ROTATION2D],
};

/// The bytes of one `Pose2d` struct: x and y in metres, rotation in radians,
/// each a little-endian `f64`.
pub fn pose2d_bytes(x_m: f64, y_m: f64, theta_rad: f64) -> [u8; 24] {
    let mut out = [0u8; 24];
    out[0..8].copy_from_slice(&x_m.to_le_bytes());
    out[8..16].copy_from_slice(&y_m.to_le_bytes());
    out[16..24].copy_from_slice(&theta_rad.to_le_bytes());
    out
}

/// The full topic name for a key under the Catalyst root.
pub fn topic_name(key: &str) -> String {
    format!("/{ROOT}/{}", key.trim_start_matches('/'))
}

/// The topic a struct type's schema is published on.
pub fn schema_topic(t: &StructType) -> String {
    format!("/.schema/struct:{}", t.name)
}

/// The JSON text frame that announces a topic.
pub fn publish_message(name: &str, type_string: &str, pubuid: i64, retained: bool) -> String {
    let mut props = serde_json::Map::new();
    if retained {
        props.insert("retained".into(), serde_json::Value::Bool(true));
    }
    serde_json::json!([{
        "method": "publish",
        "params": { "name": name, "type": type_string, "pubuid": pubuid, "properties": props }
    }])
    .to_string()
}

/// The binary frame for one value: `[pubuid, timestamp µs, type id, value]`.
pub fn value_frame(pubuid: i64, timestamp_us: i64, value: &Value) -> Vec<u8> {
    let frame = rmpv::Value::Array(vec![
        rmpv::Value::Integer(pubuid.into()),
        rmpv::Value::Integer(timestamp_us.into()),
        rmpv::Value::Integer((value.type_id() as i64).into()),
        value_to_msgpack(value),
    ]);
    let mut buf = Vec::new();
    rmpv::encode::write_value(&mut buf, &frame).expect("writing to a Vec cannot fail");
    buf
}

/// The client's time-sync frame: `[-1, 0, int, client time µs]`.
pub fn time_sync_frame(client_us: i64) -> Vec<u8> {
    let frame = rmpv::Value::Array(vec![(-1).into(), 0.into(), 2.into(), client_us.into()]);
    let mut buf = Vec::new();
    rmpv::encode::write_value(&mut buf, &frame).expect("writing to a Vec cannot fail");
    buf
}

/// From the server's time-sync reply `[-1, server µs, int, our sent µs]`
/// received at client time `now_us`, the offset to add to client time to get
/// server time. `None` when the frame is not a time-sync reply.
pub fn offset_from_reply(frame: &[u8], now_us: i64) -> Option<i64> {
    let v = rmpv::decode::read_value(&mut &frame[..]).ok()?;
    let a = v.as_array()?;
    if a.len() != 4 || a[0].as_i64()? != -1 {
        return None;
    }
    let server_us = a[1].as_i64()?;
    let sent_us = a[3].as_i64()?;
    let rtt = (now_us - sent_us).max(0);
    Some(server_us + rtt / 2 - now_us)
}

struct Topic {
    pubuid: i64,
    type_string: String,
}

/// A live connection to a NetworkTables server, publishing under `/Catalyst/`.
pub struct Publisher {
    ws: WebSocket<TcpStream>,
    /// Full topic name -> its pubuid and the type it was announced with.
    topics: BTreeMap<String, Topic>,
    next_uid: i64,
    /// Struct schemas already published.
    schemas: BTreeSet<&'static str>,
    /// Values written but not yet sent; [`Publisher::flush`] sends them.
    pending: Vec<(i64, i64, Value)>,
    epoch: Instant,
    last_sync: Instant,
    /// Server time minus client time, µs, once the server has answered a sync.
    offset_us: i64,
}

impl Publisher {
    /// Connect to the robot's NetworkTables server at `address` (a robot IP or
    /// host name) and start publishing as `client_name` under `/Catalyst/`.
    pub fn connect(address: &str, client_name: &str) -> Result<Publisher, String> {
        Publisher::connect_to(address, PORT, client_name)
    }

    /// [`Publisher::connect`] to a server on another port than NT4's 5810
    /// (a test server, or one behind a port forward).
    pub fn connect_to(address: &str, port: u16, client_name: &str) -> Result<Publisher, String> {
        let addr = (address, port)
            .to_socket_addrs()
            .map_err(|_| format!("cannot resolve {address}"))?
            .next()
            .ok_or_else(|| format!("cannot resolve {address}"))?;

        let stream = TcpStream::connect_timeout(&addr, Duration::from_millis(1500))
            .map_err(|_| "robot code not running".to_string())?;
        stream.set_nodelay(true).ok();
        stream.set_read_timeout(Some(Duration::from_secs(3))).ok();
        stream.set_write_timeout(Some(Duration::from_secs(3))).ok();

        let mut req = format!("ws://{address}:{port}/nt/{client_name}")
            .into_client_request()
            .map_err(|e| e.to_string())?;
        req.headers_mut()
            .insert("Sec-WebSocket-Protocol", HeaderValue::from_static(SUBPROTOCOLS));

        let (ws, _) = tungstenite::client(req, stream).map_err(|_| "handshake refused".to_string())?;
        // Short, so pump() returns as soon as nothing is waiting.
        ws.get_ref().set_read_timeout(Some(Duration::from_millis(2))).ok();

        let mut p = Publisher {
            ws,
            topics: BTreeMap::new(),
            next_uid: 0,
            schemas: BTreeSet::new(),
            pending: Vec::new(),
            epoch: Instant::now(),
            last_sync: Instant::now(),
            offset_us: 0,
        };
        p.send_time_sync()?;
        Ok(p)
    }

    fn client_us(&self) -> i64 {
        self.epoch.elapsed().as_micros() as i64
    }

    fn send_time_sync(&mut self) -> Result<(), String> {
        let frame = time_sync_frame(self.client_us());
        self.ws.send(Message::Binary(frame.into())).map_err(|e| e.to_string())
    }

    /// Announce a topic by its full name, or check that an existing one has the
    /// same type, and return its pubuid.
    fn announce(&mut self, full: &str, type_string: &str, retained: bool) -> Result<i64, String> {
        if let Some(t) = self.topics.get(full) {
            if t.type_string != type_string {
                return Err(format!("{full} is a {} topic, not {type_string}", t.type_string));
            }
            return Ok(t.pubuid);
        }
        // pubuids are ours to choose. They start at 0: -1 is the time-sync channel.
        let pubuid = self.next_uid;
        self.next_uid += 1;
        let msg = publish_message(full, type_string, pubuid, retained);
        self.ws.send(Message::text(msg)).map_err(|e| e.to_string())?;
        self.topics.insert(full.to_string(), Topic { pubuid, type_string: type_string.to_string() });
        Ok(pubuid)
    }

    fn stage(&mut self, full: &str, value: Value, retained: bool) -> Result<(), String> {
        let type_string = value.type_string().to_string();
        let id = self.announce(full, &type_string, retained)?;
        let ts = self.client_us() + self.offset_us;
        self.pending.push((id, ts, value));
        Ok(())
    }

    /// Stage a value for `/Catalyst/<key>`. Call [`Publisher::flush`] to send it.
    pub fn set(&mut self, key: &str, value: Value) -> Result<(), String> {
        self.stage(&topic_name(key), value, false)
    }

    /// Publish a struct type's schema (and those of its fields) once.
    fn ensure_schema(&mut self, t: &StructType) -> Result<(), String> {
        if self.schemas.contains(t.name) {
            return Ok(());
        }
        for n in t.nested {
            self.ensure_schema(n)?;
        }
        let v = Value::Struct { type_string: "structschema".into(), bytes: t.schema.as_bytes().to_vec() };
        self.stage(&schema_topic(t), v, true)?;
        self.schemas.insert(t.name);
        Ok(())
    }

    /// Stage one struct value of type `t` (its bytes already laid out).
    pub fn set_struct(&mut self, key: &str, t: &StructType, bytes: Vec<u8>) -> Result<(), String> {
        self.ensure_schema(t)?;
        self.set(key, Value::Struct { type_string: format!("struct:{}", t.name), bytes })
    }

    /// Stage an array of struct values of type `t` (their bytes concatenated).
    pub fn set_struct_array(&mut self, key: &str, t: &StructType, bytes: Vec<u8>) -> Result<(), String> {
        self.ensure_schema(t)?;
        self.set(key, Value::Struct { type_string: format!("struct:{}[]", t.name), bytes })
    }

    /// Stage a `Pose2d` (metres, radians), as WPILib's `Pose2d.struct`.
    pub fn set_pose2d(&mut self, key: &str, x_m: f64, y_m: f64, theta_rad: f64) -> Result<(), String> {
        self.set_struct(key, &POSE2D, pose2d_bytes(x_m, y_m, theta_rad).to_vec())
    }

    /// Stage a `Pose2d[]` from `(x m, y m, theta rad)` triples.
    pub fn set_pose2d_array(&mut self, key: &str, poses: &[(f64, f64, f64)]) -> Result<(), String> {
        let bytes = poses.iter().flat_map(|&(x, y, t)| pose2d_bytes(x, y, t)).collect();
        self.set_struct_array(key, &POSE2D, bytes)
    }

    /// Send every value staged since the last flush, and keep the clock synced.
    pub fn flush(&mut self) -> Result<(), String> {
        if self.last_sync.elapsed() > Duration::from_secs(2) {
            self.last_sync = Instant::now();
            self.send_time_sync()?;
        }
        for (id, ts, value) in std::mem::take(&mut self.pending) {
            let frame = value_frame(id, ts, &value);
            self.ws.send(Message::Binary(frame.into())).map_err(|e| e.to_string())?;
        }
        self.pump();
        Ok(())
    }

    /// Read whatever the server has sent, so the socket never backs up, and
    /// take the clock offset from time-sync replies. Returns when nothing is
    /// waiting.
    pub fn pump(&mut self) {
        while let Ok(msg) = self.ws.read() {
            if let Message::Binary(b) = msg {
                let now = self.client_us();
                if let Some(off) = offset_from_reply(&b, now) {
                    self.offset_us = off;
                }
            }
        }
    }
}

fn value_to_msgpack(v: &Value) -> rmpv::Value {
    match v {
        Value::Bool(b) => rmpv::Value::Boolean(*b),
        Value::Double(d) => rmpv::Value::F64(*d),
        Value::Int(i) => rmpv::Value::Integer((*i).into()),
        Value::Float(f) => rmpv::Value::F32(*f),
        Value::String(s) => rmpv::Value::String(s.clone().into()),
        Value::BoolArray(a) => rmpv::Value::Array(a.iter().map(|b| rmpv::Value::Boolean(*b)).collect()),
        Value::DoubleArray(a) => rmpv::Value::Array(a.iter().map(|d| rmpv::Value::F64(*d)).collect()),
        Value::IntArray(a) => rmpv::Value::Array(a.iter().map(|i| rmpv::Value::Integer((*i).into())).collect()),
        Value::FloatArray(a) => rmpv::Value::Array(a.iter().map(|f| rmpv::Value::F32(*f)).collect()),
        Value::StringArray(a) => {
            rmpv::Value::Array(a.iter().map(|s| rmpv::Value::String(s.clone().into())).collect())
        }
        Value::Raw(b) | Value::Struct { bytes: b, .. } => rmpv::Value::Binary(b.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(buf: &[u8]) -> Vec<rmpv::Value> {
        rmpv::decode::read_value(&mut &buf[..]).unwrap().as_array().unwrap().clone()
    }

    #[test]
    fn type_ids_follow_the_nt4_spec() {
        assert_eq!(Value::Bool(true).type_id(), 0);
        assert_eq!(Value::Double(0.0).type_id(), 1);
        assert_eq!(Value::Int(0).type_id(), 2);
        assert_eq!(Value::Float(0.0).type_id(), 3);
        assert_eq!(Value::String(String::new()).type_id(), 4);
        assert_eq!(Value::Raw(vec![]).type_id(), 5);
        assert_eq!(Value::Struct { type_string: "struct:Pose2d".into(), bytes: vec![] }.type_id(), 5);
        assert_eq!(Value::DoubleArray(vec![]).type_id(), 17);
        assert_eq!(Value::FloatArray(vec![]).type_id(), 19);
        assert_eq!(Value::StringArray(vec![]).type_id(), 20);
    }

    #[test]
    fn topics_are_announced_with_their_own_type() {
        assert_eq!(Value::Bool(true).type_string(), "boolean");
        assert_eq!(Value::Int(1).type_string(), "int");
        assert_eq!(Value::DoubleArray(vec![]).type_string(), "double[]");
        let msg: serde_json::Value =
            serde_json::from_str(&publish_message("/Catalyst/x", "boolean", 3, false)).unwrap();
        assert_eq!(msg[0]["method"], "publish");
        assert_eq!(msg[0]["params"]["name"], "/Catalyst/x");
        assert_eq!(msg[0]["params"]["type"], "boolean");
        assert_eq!(msg[0]["params"]["pubuid"], 3);
        let retained: serde_json::Value =
            serde_json::from_str(&publish_message("/.schema/struct:Pose2d", "structschema", 0, true)).unwrap();
        assert_eq!(retained[0]["params"]["properties"]["retained"], true);
    }

    #[test]
    fn pose2d_is_three_little_endian_doubles() {
        let b = pose2d_bytes(1.5, -2.0, std::f64::consts::FRAC_PI_2);
        assert_eq!(b.len(), 24);
        assert_eq!(f64::from_le_bytes(b[0..8].try_into().unwrap()), 1.5);
        assert_eq!(f64::from_le_bytes(b[8..16].try_into().unwrap()), -2.0);
        assert_eq!(f64::from_le_bytes(b[16..24].try_into().unwrap()), std::f64::consts::FRAC_PI_2);
    }

    #[test]
    fn pose2d_schema_matches_wpilib() {
        assert_eq!(POSE2D.schema, "Translation2d translation;Rotation2d rotation");
        assert_eq!(TRANSLATION2D.schema, "double x;double y");
        assert_eq!(ROTATION2D.schema, "double value");
        assert_eq!(schema_topic(&POSE2D), "/.schema/struct:Pose2d");
    }

    #[test]
    fn struct_value_frame_is_raw_binary() {
        let v = Value::Struct { type_string: "struct:Pose2d".into(), bytes: pose2d_bytes(1.0, 2.0, 3.0).to_vec() };
        let f = decode(&value_frame(0, 1234, &v));
        assert_eq!(f[0].as_i64(), Some(0));
        assert_eq!(f[1].as_i64(), Some(1234));
        assert_eq!(f[2].as_u64(), Some(5));
        assert_eq!(f[3].as_slice().unwrap().len(), 24);
    }

    #[test]
    fn time_sync_uses_the_reserved_channel() {
        let f = decode(&time_sync_frame(42));
        assert_eq!(f[0].as_i64(), Some(-1));
        assert_eq!(f[1].as_i64(), Some(0));
        assert_eq!(f[2].as_u64(), Some(2));
        assert_eq!(f[3].as_i64(), Some(42));
    }

    #[test]
    fn offset_comes_from_the_reply_and_half_the_round_trip() {
        // Sent at client 1000, answered with server time 50_000, received at
        // client 1200: rtt 200, so server now = 50_100 and offset = 48_900.
        let v = rmpv::Value::Array(vec![(-1).into(), 50_000.into(), 2.into(), 1000.into()]);
        let mut reply = Vec::new();
        rmpv::encode::write_value(&mut reply, &v).unwrap();
        assert_eq!(offset_from_reply(&reply, 1200), Some(48_900));
        // A value frame for topic 7 is not a sync reply.
        assert_eq!(offset_from_reply(&value_frame(7, 0, &Value::Bool(true)), 0), None);
    }

    #[test]
    fn keys_go_under_the_catalyst_root() {
        assert_eq!(topic_name("Ghost/Pose"), "/Catalyst/Ghost/Pose");
        assert_eq!(topic_name("/Ghost/Pose"), "/Catalyst/Ghost/Pose");
    }
}
