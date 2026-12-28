//! NT4's binary frames: each WebSocket binary message holds one or more
//! MessagePack arrays `[id, timestamp µs, type id, value]`, back to back.
//! `id` is a client's pubuid going to the server and the server's topic id
//! coming back; `-1` is the time-sync channel.

use rmpv::Value as Mp;

/// The deepest nesting accepted in a value (NT values are at most an array of
/// scalars, so the frame is depth 2).
const MAX_DEPTH: usize = 8;
/// The most value frames taken from one WebSocket message.
pub const MAX_FRAMES: usize = 4096;

/// The time-sync channel's id.
pub const TIME_SYNC_ID: i64 = -1;

/// One value frame.
#[derive(Clone, Debug, PartialEq)]
pub struct ValueFrame {
    pub id: i64,
    pub timestamp_us: i64,
    pub type_id: u8,
    pub value: Mp,
}

/// Every frame in one binary message, or why it is not NT4.
pub fn decode(mut buf: &[u8]) -> Result<Vec<ValueFrame>, String> {
    let mut out = Vec::new();
    while !buf.is_empty() {
        if out.len() >= MAX_FRAMES {
            return Err(format!("more than {MAX_FRAMES} values in one message"));
        }
        let v = rmpv::decode::read_value_with_max_depth(&mut buf, MAX_DEPTH).map_err(|e| e.to_string())?;
        let Mp::Array(mut a) = v else { return Err("a value frame is not an array".into()) };
        if a.len() != 4 {
            return Err(format!("a value frame has {} elements, not 4", a.len()));
        }
        let value = a.pop().unwrap_or(Mp::Nil);
        let type_id = a[2].as_u64().filter(|t| *t <= u8::MAX as u64).ok_or("bad type id")? as u8;
        let timestamp_us = a[1].as_i64().ok_or("bad timestamp")?;
        let id = a[0].as_i64().ok_or("bad id")?;
        out.push(ValueFrame { id, timestamp_us, type_id, value });
    }
    Ok(out)
}

/// Appends one frame's MessagePack to `out`.
pub fn encode_into(f: &ValueFrame, out: &mut Vec<u8>) {
    let a = Mp::Array(vec![
        Mp::from(f.id),
        Mp::from(f.timestamp_us),
        Mp::from(f.type_id),
        f.value.clone(),
    ]);
    rmpv::encode::write_value(out, &a).expect("writing to a Vec cannot fail");
}

/// One frame as its own message.
pub fn encode(f: &ValueFrame) -> Vec<u8> {
    let mut out = Vec::new();
    encode_into(f, &mut out);
    out
}

/// The server's answer to a client's time-sync frame: the server's clock as
/// the timestamp, the client's own time sent back as the value.
pub fn time_sync_reply(request: &ValueFrame, server_us: i64) -> Vec<u8> {
    encode(&ValueFrame { id: TIME_SYNC_ID, timestamp_us: server_us, type_id: request.type_id, value: request.value.clone() })
}

/// The NT4 type id a type string is sent with (`struct:...` and other raw
/// data as `raw`, 5). `None` for a type NT4 does not name.
pub fn type_id_of(type_string: &str) -> Option<u8> {
    Some(match type_string {
        "boolean" => 0,
        "double" => 1,
        "int" => 2,
        "float" => 3,
        "string" | "json" => 4,
        "boolean[]" => 16,
        "double[]" => 17,
        "int[]" => 18,
        "float[]" => 19,
        "string[]" => 20,
        "raw" | "rpc" | "msgpack" | "protobuf" | "structschema" => 5,
        t if t.starts_with("struct:") || t.starts_with("proto:") => 5,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_one_and_several() {
        let a = ValueFrame { id: 3, timestamp_us: 1_234_567, type_id: 1, value: Mp::F64(2.5) };
        let b = ValueFrame {
            id: 4,
            timestamp_us: 9,
            type_id: 17,
            value: Mp::Array(vec![Mp::F64(1.0), Mp::F64(-2.0), Mp::F64(0.0)]),
        };
        let c = ValueFrame { id: 5, timestamp_us: 0, type_id: 4, value: Mp::from("RK3506: 1.2 GFLOPS") };
        assert_eq!(decode(&encode(&a)).unwrap(), vec![a.clone()]);
        let mut buf = Vec::new();
        for f in [&a, &b, &c] {
            encode_into(f, &mut buf);
        }
        assert_eq!(decode(&buf).unwrap(), vec![a, b, c]);
        assert_eq!(decode(&[]).unwrap(), vec![]);
    }

    #[test]
    fn small_ints_use_the_short_forms() {
        // [0, 0, 0, true] is four one-byte values after the fixarray marker.
        let f = ValueFrame { id: 0, timestamp_us: 0, type_id: 0, value: Mp::Boolean(true) };
        assert_eq!(encode(&f), vec![0x94, 0x00, 0x00, 0x00, 0xc3]);
        let f = ValueFrame { id: -1, timestamp_us: 0, type_id: 2, value: Mp::from(42) };
        assert_eq!(encode(&f), vec![0x94, 0xff, 0x00, 0x02, 0x2a]);
    }

    /// The frames catalyst-nt's publisher writes decode here unchanged.
    #[test]
    fn reads_catalyst_nt_frames() {
        use catalyst_nt::{pose2d_bytes, value_frame, Value};
        let f = decode(&value_frame(7, 123, &Value::Double(4.5))).unwrap();
        assert_eq!(f, vec![ValueFrame { id: 7, timestamp_us: 123, type_id: 1, value: Mp::F64(4.5) }]);
        let pose = pose2d_bytes(1.0, 2.0, 0.5).to_vec();
        let v = Value::Struct { type_string: "struct:Pose2d".into(), bytes: pose.clone() };
        let f = decode(&value_frame(0, 1, &v)).unwrap();
        assert_eq!((f[0].type_id, &f[0].value), (5, &Mp::Binary(pose)));
        let f = decode(&value_frame(2, 1, &Value::DoubleArray(vec![1.0, 2.0, 3.0]))).unwrap();
        assert_eq!(f[0].type_id, 17);
        let f = decode(&catalyst_nt::time_sync_frame(42)).unwrap();
        assert_eq!((f[0].id, f[0].timestamp_us, f[0].value.as_i64()), (TIME_SYNC_ID, 0, Some(42)));
    }

    /// catalyst-nt takes its clock offset from our reply.
    #[test]
    fn time_sync_reply_is_what_catalyst_nt_expects() {
        let req = decode(&catalyst_nt::time_sync_frame(1000)).unwrap().remove(0);
        let reply = time_sync_reply(&req, 50_000);
        assert_eq!(catalyst_nt::offset_from_reply(&reply, 1200), Some(48_900));
    }

    #[test]
    fn refuses_what_is_not_a_value_frame() {
        let mut buf = Vec::new();
        rmpv::encode::write_value(&mut buf, &Mp::from(5)).unwrap();
        assert!(decode(&buf).is_err(), "not an array");
        buf.clear();
        rmpv::encode::write_value(&mut buf, &Mp::Array(vec![Mp::from(1), Mp::from(2)])).unwrap();
        assert!(decode(&buf).is_err(), "too short");
        buf.clear();
        rmpv::encode::write_value(&mut buf, &Mp::Array(vec![Mp::from(1), Mp::from(2), Mp::from(300), Mp::Nil]))
            .unwrap();
        assert!(decode(&buf).is_err(), "type id over 255");
        // A truncated frame.
        let good = encode(&ValueFrame { id: 1, timestamp_us: 2, type_id: 1, value: Mp::F64(1.0) });
        assert!(decode(&good[..good.len() - 3]).is_err());
        // An array that claims four billion elements does not allocate them.
        assert!(decode(&[0xdd, 0xff, 0xff, 0xff, 0xff]).is_err());
        // Nesting deeper than any NT value is refused.
        assert!(decode(&[0x91; 64]).is_err());
    }

    #[test]
    fn type_ids_follow_the_nt4_spec() {
        assert_eq!(type_id_of("boolean"), Some(0));
        assert_eq!(type_id_of("double"), Some(1));
        assert_eq!(type_id_of("int"), Some(2));
        assert_eq!(type_id_of("string"), Some(4));
        assert_eq!(type_id_of("double[]"), Some(17));
        assert_eq!(type_id_of("struct:Pose2d"), Some(5));
        assert_eq!(type_id_of("structschema"), Some(5));
        assert_eq!(type_id_of("banana"), None);
    }
}
