//! The page's own JSON feed on `ws://<arc>:5806/ws`. Every message is one
//! object with a `type`:
//!
//! | type    | when                | fields |
//! |---------|---------------------|--------|
//! | `hello` | on connecting       | `prefix`, `nt_clients`, `publishers`, `topics` |
//! | `value` | a topic's new value | `topic`, `ntype` (the NT type string), `ts` (server µs), `value` |
//! | `gone`  | a topic went away   | `topic` |
//! | `ping`  | once a second       | `nt_clients`, `publishers`, `topics` |
//!
//! `value` is the NT value as JSON: numbers, strings, booleans and arrays as
//! themselves (a NaN or infinity as `null`), a `struct:Pose2d` as
//! `{"x","y","theta"}` (metres, radians), and any other raw data as
//! `{"bytes": <length>}`.

use rmpv::Value as Mp;
use serde_json::{json, Value as Json};

use crate::server::Stats;

/// An NT value as the page's JSON.
pub fn to_json(type_string: &str, v: &Mp) -> Json {
    match v {
        Mp::Nil => Json::Null,
        Mp::Boolean(b) => Json::Bool(*b),
        Mp::Integer(i) => i.as_i64().map(Json::from).or_else(|| i.as_u64().map(Json::from)).unwrap_or(Json::Null),
        Mp::F32(f) => num(*f as f64),
        Mp::F64(f) => num(*f),
        Mp::String(s) => Json::String(s.as_str().map(str::to_string).unwrap_or_else(|| String::from_utf8_lossy(s.as_bytes()).into_owned())),
        Mp::Array(a) => Json::Array(a.iter().map(|e| to_json("", e)).collect()),
        Mp::Binary(b) if type_string == "struct:Pose2d" && b.len() == 24 => {
            let f = |i: usize| f64::from_le_bytes(b[i..i + 8].try_into().expect("8 bytes"));
            json!({ "x": num(f(0)), "y": num(f(8)), "theta": num(f(16)) })
        }
        Mp::Binary(b) => json!({ "bytes": b.len() }),
        Mp::Map(_) | Mp::Ext(..) => Json::Null,
    }
}

fn num(f: f64) -> Json {
    serde_json::Number::from_f64(f).map(Json::Number).unwrap_or(Json::Null)
}

pub fn hello(prefix: &str, s: Stats) -> String {
    json!({
        "type": "hello", "prefix": prefix,
        "nt_clients": s.nt_clients, "publishers": s.publishers, "topics": s.topics,
    })
    .to_string()
}

pub fn value(topic: &str, type_string: &str, ts: i64, v: &Mp) -> String {
    json!({ "type": "value", "topic": topic, "ntype": type_string, "ts": ts, "value": to_json(type_string, v) }).to_string()
}

pub fn gone(topic: &str) -> String {
    json!({ "type": "gone", "topic": topic }).to_string()
}

pub fn ping(s: Stats) -> String {
    json!({ "type": "ping", "nt_clients": s.nt_clients, "publishers": s.publishers, "topics": s.topics }).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_as_json() {
        assert_eq!(to_json("double", &Mp::F64(1.5)), json!(1.5));
        assert_eq!(to_json("double", &Mp::F64(f64::NAN)), Json::Null);
        assert_eq!(to_json("int", &Mp::from(-3)), json!(-3));
        assert_eq!(to_json("boolean", &Mp::Boolean(true)), json!(true));
        assert_eq!(to_json("string", &Mp::from("a<b>")), json!("a<b>"));
        assert_eq!(
            to_json("double[]", &Mp::Array(vec![Mp::F64(1.0), Mp::F64(f64::INFINITY)])),
            json!([1.0, null])
        );
        assert_eq!(to_json("raw", &Mp::Binary(vec![1, 2, 3])), json!({ "bytes": 3 }));
    }

    #[test]
    fn pose2d_is_three_little_endian_doubles() {
        let b = catalyst_nt::pose2d_bytes(1.5, -2.0, std::f64::consts::FRAC_PI_2).to_vec();
        let j = to_json("struct:Pose2d", &Mp::Binary(b));
        assert_eq!(j, json!({ "x": 1.5, "y": -2.0, "theta": std::f64::consts::FRAC_PI_2 }));
        // The wrong length is not read as a pose.
        assert_eq!(to_json("struct:Pose2d", &Mp::Binary(vec![0; 16])), json!({ "bytes": 16 }));
    }

    #[test]
    fn messages_carry_their_type() {
        let v: Json = serde_json::from_str(&value("/Catalyst/Demo/Summary", "string", 9, &Mp::from("hi"))).unwrap();
        assert_eq!((v["type"].as_str(), v["topic"].as_str(), v["ntype"].as_str()), (Some("value"), Some("/Catalyst/Demo/Summary"), Some("string")));
        assert_eq!(v["ts"], 9);
        let v: Json = serde_json::from_str(&ping(Stats { nt_clients: 2, web_clients: 1, publishers: 1, topics: 7 })).unwrap();
        assert_eq!((v["type"].as_str(), v["publishers"].as_u64(), v["topics"].as_u64()), (Some("ping"), Some(1), Some(7)));
        let v: Json = serde_json::from_str(&gone("/x")).unwrap();
        assert_eq!(v["type"], "gone");
    }
}
