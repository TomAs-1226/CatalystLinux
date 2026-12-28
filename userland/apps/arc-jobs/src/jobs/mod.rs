//! The jobs: what each one is called, how long it may take, and what runs.
//! Each job's logic is its own module and a function of its arguments (and,
//! for the CAN, log and system jobs, of the board state in [`Env`]).

pub mod can;
pub mod log;
pub mod path;
pub mod sys;

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::pool::{Ctx, JobSpec};

/// The board state the jobs read.
pub struct Env {
    pub can: Arc<can::CanMonitor>,
    pub logs: Arc<log::Recorder>,
    pub sys: Arc<sys::Sys>,
}

/// `echo`'s longest `work_ms`.
pub const MAX_WORK_MS: u64 = 1000;

/// `echo`: the payload back, after burning `work_ms` of CPU (0–1000).
pub fn echo(args: &Value, ctx: &Ctx) -> Result<Value, String> {
    let work_ms = match args.get("work_ms") {
        None | Some(Value::Null) => 0,
        Some(v) => v.as_u64().filter(|n| *n <= MAX_WORK_MS).ok_or(format!("work_ms must be a whole number from 0 to {MAX_WORK_MS}"))?,
    };
    let started = Instant::now();
    let until = started + Duration::from_millis(work_ms);
    // Real arithmetic the optimiser cannot drop, checking the clock now and then.
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut rounds: u64 = 0;
    while Instant::now() < until && !ctx.expired() {
        for _ in 0..1000 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
        }
        rounds += 1;
    }
    std::hint::black_box(x);
    Ok(json!({
        "payload": args.get("payload").cloned().unwrap_or(Value::Null),
        "worked_ms": crate::request::round(started.elapsed().as_secs_f64() * 1000.0, 3),
        "rounds": rounds,
    }))
}

fn job(
    name: &'static str,
    timeout_ms: u64,
    run: impl Fn(&Value, &Ctx) -> Result<Value, String> + Send + Sync + 'static,
) -> JobSpec {
    JobSpec { name, timeout: Duration::from_millis(timeout_ms), run: Box::new(run) }
}

/// Every job, with its deadline (from the request's arrival).
pub fn registry(env: Arc<Env>) -> Vec<JobSpec> {
    let (e1, e2, e3, e4, e5) = (env.clone(), env.clone(), env.clone(), env.clone(), env);
    vec![
        job("echo", MAX_WORK_MS + 1000, echo),
        job("path.plan", 1000, path::plan),
        job("ghost.smooth", 5000, path::smooth),
        job("can.health", 1000, move |_, _| e1.can.health(arc_can::sniff::wall_clock_us())),
        job("log.start", 3000, move |a, _| {
            let name = match a.get("name") {
                None | Some(Value::Null) => "log",
                Some(v) => v.as_str().ok_or("name must be a string")?,
            };
            e2.logs.start(name)
        }),
        job("log.stop", 3000, move |_, _| e3.logs.stop()),
        job("log.list", 3000, move |_, _| e4.logs.list()),
        job("sys.status", 1000, move |_, _| Ok(e5.sys.status())),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echo_returns_the_payload_and_burns_what_it_was_asked() {
        let ctx = Ctx::until(Instant::now() + Duration::from_secs(5));
        let r = echo(&json!({"payload": {"a": [1, "two", null]}}), &ctx).unwrap();
        assert_eq!(r["payload"], json!({"a": [1, "two", null]}));
        let r = echo(&json!({"payload": 5, "work_ms": 30}), &ctx).unwrap();
        assert!(r["worked_ms"].as_f64().unwrap() >= 30.0);
        assert!(r["rounds"].as_u64().unwrap() > 0);
        assert_eq!(echo(&json!({}), &ctx).unwrap()["payload"], Value::Null);
        for bad in [json!(-1), json!(1001), json!(1.5), json!("10")] {
            assert_eq!(echo(&json!({"work_ms": bad}), &ctx).unwrap_err(), "work_ms must be a whole number from 0 to 1000");
        }
        // Stopped by its deadline.
        let short = Ctx::until(Instant::now() + Duration::from_millis(20));
        let r = echo(&json!({"work_ms": 1000}), &short).unwrap();
        assert!(r["worked_ms"].as_f64().unwrap() < 500.0);
    }

    #[test]
    fn the_registry_offers_the_contracts_jobs() {
        let env = Arc::new(Env {
            can: can::CanMonitor::new("", "/"),
            logs: Arc::new(log::Recorder::new(std::env::temp_dir().join("arc-jobs-reg"), log::DEFAULT_TOTAL_CAP, log::DEFAULT_PER_LOG_CAP)),
            sys: Arc::new(sys::Sys::new("/", "/")),
        });
        let mut names: Vec<&str> = registry(env).iter().map(|j| j.name).collect();
        names.sort();
        assert_eq!(names, ["can.health", "echo", "ghost.smooth", "log.list", "log.start", "log.stop", "path.plan", "sys.status"]);
    }
}
