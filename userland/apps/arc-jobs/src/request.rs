//! The request and response JSON (see `docs/arc-jobs-契约.md`).
//!
//! Request: `{"id": <u64>, "job": "<name>", "args": {...}}`.
//! Response: `{"id": <u64>, "ok": true, "result": {...}, "ms": <float>}` or
//! `{"id": <u64>, "ok": false, "error": "<text>", "ms": <float>}`.

use serde_json::{json, Map, Value};

/// The largest request accepted, bytes. A bigger one is answered with an
/// error (its id read from the start of the text when it can be).
pub const MAX_REQUEST_BYTES: usize = 256 * 1024;

/// The longest job name.
const MAX_JOB_NAME: usize = 64;

/// A request that parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: u64,
    pub job: String,
    /// Always an object (`{}` when the request had none).
    pub args: Value,
}

/// Why a request could not be taken: the id to answer with (0 when it could
/// not be read) and the error text.
#[derive(Debug, Clone, PartialEq)]
pub struct Rejected {
    pub id: u64,
    pub error: String,
}

fn reject(id: u64, error: impl Into<String>) -> Rejected {
    Rejected { id, error: error.into() }
}

/// Parse one request.
pub fn parse(text: &str) -> Result<Request, Rejected> {
    if text.len() > MAX_REQUEST_BYTES {
        return Err(reject(
            sniff_id(text),
            format!("request too large: {} bytes (at most {MAX_REQUEST_BYTES})", text.len()),
        ));
    }
    let v: Value = serde_json::from_str(text).map_err(|e| reject(sniff_id(text), format!("bad JSON: {e}")))?;
    let Value::Object(mut o) = v else {
        return Err(reject(0, "a request must be a JSON object"));
    };
    let id = match o.get("id") {
        Some(Value::Number(n)) => n.as_u64().ok_or_else(|| reject(0, "id must be a whole number from 0"))?,
        Some(_) => return Err(reject(0, "id must be a whole number from 0")),
        None => return Err(reject(0, "the request has no id")),
    };
    let job = match o.get("job") {
        Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_JOB_NAME => s.clone(),
        Some(Value::String(_)) => return Err(reject(id, "job must be a name of 1 to 64 characters")),
        Some(_) => return Err(reject(id, "job must be a string")),
        None => return Err(reject(id, "the request has no job")),
    };
    let args = match o.remove("args") {
        None | Some(Value::Null) => Value::Object(Map::new()),
        Some(a @ Value::Object(_)) => a,
        Some(_) => return Err(reject(id, "args must be an object")),
    };
    Ok(Request { id, job, args })
}

/// The id of a request that does not parse, read from its text when an
/// `"id": <digits>` comes early enough (within the first 4 KiB); 0 otherwise.
pub fn sniff_id(text: &str) -> u64 {
    let head = &text.as_bytes()[..text.len().min(4096)];
    let mut i = 0;
    while let Some(pos) = find(&head[i..], b"\"id\"") {
        let mut j = i + pos + 4;
        while j < head.len() && head[j].is_ascii_whitespace() {
            j += 1;
        }
        if j < head.len() && head[j] == b':' {
            j += 1;
            while j < head.len() && head[j].is_ascii_whitespace() {
                j += 1;
            }
            let start = j;
            while j < head.len() && head[j].is_ascii_digit() {
                j += 1;
            }
            if j > start {
                return std::str::from_utf8(&head[start..j]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            }
        }
        i += pos + 4;
    }
    0
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

/// Milliseconds rounded to a microsecond.
fn round_ms(ms: f64) -> f64 {
    if ms.is_finite() {
        (ms.max(0.0) * 1000.0).round() / 1000.0
    } else {
        0.0
    }
}

/// A successful response.
pub fn ok(id: u64, result: Value, ms: f64) -> String {
    json!({ "id": id, "ok": true, "result": result, "ms": round_ms(ms) }).to_string()
}

/// A failed response.
pub fn err(id: u64, error: &str, ms: f64) -> String {
    json!({ "id": id, "ok": false, "error": error, "ms": round_ms(ms) }).to_string()
}

/// Round to `decimals` places, for smaller responses (positions to 0.1 mm
/// need no more than 4). Non-finite values become 0.
pub fn round(v: f64, decimals: i32) -> f64 {
    if !v.is_finite() {
        return 0.0;
    }
    let k = 10f64.powi(decimals);
    (v * k).round() / k
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_good_request_parses() {
        let r = parse(r#"{"id": 42, "job": "echo", "args": {"payload": [1, 2]}}"#).unwrap();
        assert_eq!(r.id, 42);
        assert_eq!(r.job, "echo");
        assert_eq!(r.args["payload"], json!([1, 2]));
        let r = parse(r#"{"job": "sys.status", "id": 18446744073709551615}"#).unwrap();
        assert_eq!(r.id, u64::MAX);
        assert_eq!(r.args, json!({}), "no args is an empty object");
        assert_eq!(parse(r#"{"id":1,"job":"x","args":null}"#).unwrap().args, json!({}));
    }

    #[test]
    fn malformed_requests_say_why_with_the_id_when_it_can_be_read() {
        let e = parse(r#"{"id": 7, "job": "echo", "args": {"#).unwrap_err();
        assert_eq!(e.id, 7, "id read from the broken text");
        assert!(e.error.starts_with("bad JSON"), "{}", e.error);
        assert_eq!(parse("not json at all").unwrap_err().id, 0);
        assert_eq!(parse("[1,2]").unwrap_err().error, "a request must be a JSON object");
        assert_eq!(parse(r#"{"job":"echo"}"#).unwrap_err().error, "the request has no id");
        assert_eq!(parse(r#"{"id":-1,"job":"echo"}"#).unwrap_err().id, 0);
        assert_eq!(parse(r#"{"id":1.5,"job":"echo"}"#).unwrap_err().id, 0);
        assert_eq!(parse(r#"{"id":"3","job":"echo"}"#).unwrap_err().id, 0);
        let e = parse(r#"{"id":3}"#).unwrap_err();
        assert_eq!((e.id, e.error.as_str()), (3, "the request has no job"));
        assert_eq!(parse(r#"{"id":3,"job":5}"#).unwrap_err().error, "job must be a string");
        assert_eq!(parse(r#"{"id":3,"job":""}"#).unwrap_err().id, 3);
        let long = format!(r#"{{"id":3,"job":"{}"}}"#, "x".repeat(65));
        assert!(parse(&long).unwrap_err().error.starts_with("job must be a name"));
        assert_eq!(parse(r#"{"id":3,"job":"echo","args":[1]}"#).unwrap_err().error, "args must be an object");
    }

    #[test]
    fn huge_requests_are_refused_before_parsing() {
        let big = format!(r#"{{"id": 99, "job": "echo", "args": {{"payload": "{}"}}}}"#, "a".repeat(MAX_REQUEST_BYTES));
        let e = parse(&big).unwrap_err();
        assert_eq!(e.id, 99);
        assert!(e.error.starts_with("request too large"), "{}", e.error);
        // Deep nesting is refused by the JSON parser's own limit, not a crash.
        let deep = format!(r#"{{"id":5,"job":"echo","args":{{"p":{}{}}}}}"#, "[".repeat(10_000), "]".repeat(10_000));
        assert_eq!(parse(&deep).unwrap_err().id, 5);
    }

    #[test]
    fn the_id_is_found_in_broken_text() {
        assert_eq!(sniff_id(r#"{"job":"x","id" :  123,"#), 123);
        assert_eq!(sniff_id(r#"{"idx": 5, "id": 6"#), 6);
        assert_eq!(sniff_id(r#"{"id": "7"}"#), 0);
        assert_eq!(sniff_id(""), 0);
        assert_eq!(sniff_id(r#"{"id": 99999999999999999999999}"#), 0, "too big for u64");
    }

    #[test]
    fn responses_have_the_contract_fields() {
        let v: Value = serde_json::from_str(&ok(5, json!({"a": 1}), 1.23456789)).unwrap();
        assert_eq!(v, json!({"id": 5, "ok": true, "result": {"a": 1}, "ms": 1.235}));
        let v: Value = serde_json::from_str(&err(0, "busy", f64::NAN)).unwrap();
        assert_eq!(v, json!({"id": 0, "ok": false, "error": "busy", "ms": 0.0}));
        assert_eq!(round(1.234_56, 2), 1.23);
        assert_eq!(round(f64::INFINITY, 2), 0.0);
    }
}
