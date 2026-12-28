//! The worker pool: a fixed number of threads, a bounded queue, a deadline
//! per request, and a panic in a job caught and answered.
//!
//! Every request gets exactly one response:
//!
//! - parse errors and unknown jobs are answered at once, without queueing;
//! - a full queue is answered `busy` at once;
//! - a job that ends is answered with its result or error;
//! - a job that panics is answered `job panicked: …` (the worker carries on);
//! - a job still queued or running at its deadline is answered `timeout`,
//!   and its [`Ctx`] says so, so the job stops at its next check. Whatever
//!   it returns after that is dropped.
//!
//! The deadline counts from when the request arrived, so time spent waiting
//! in the queue counts too: it is what the robot waits.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::request;

/// What a running job can ask: whether it should stop.
#[derive(Clone, Debug)]
pub struct Ctx {
    deadline: Instant,
    cancel: Arc<AtomicBool>,
}

impl Ctx {
    /// A context that ends at `deadline` (tests, `arc-jobs call`).
    pub fn until(deadline: Instant) -> Ctx {
        Ctx { deadline, cancel: Arc::new(AtomicBool::new(false)) }
    }

    /// The request's deadline.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }

    /// True once the job has been answered `timeout` or its deadline passed:
    /// stop and return anything (it is dropped).
    pub fn expired(&self) -> bool {
        self.cancel.load(Ordering::Relaxed) || Instant::now() >= self.deadline
    }
}

/// A job: its arguments in, its result or an error out.
pub type JobFn = dyn Fn(&Value, &Ctx) -> Result<Value, String> + Send + Sync;

/// One job the service offers.
pub struct JobSpec {
    pub name: &'static str,
    /// From the request's arrival to the `timeout` answer.
    pub timeout: Duration,
    pub run: Box<JobFn>,
}

/// Where responses go (to the NetworkTables link, or a test's channel).
pub type Reply = Arc<dyn Fn(String) + Send + Sync>;

/// The answer to one request, given once.
struct Slot {
    id: u64,
    received: Instant,
    deadline: Instant,
    answered: AtomicBool,
    cancel: Arc<AtomicBool>,
}

impl Slot {
    /// Claim the right to answer; false when already answered.
    fn claim(&self) -> bool {
        !self.answered.swap(true, Ordering::AcqRel)
    }

    fn ms(&self) -> f64 {
        self.received.elapsed().as_secs_f64() * 1000.0
    }
}

struct Task {
    job: Arc<JobSpec>,
    args: Value,
    slot: Arc<Slot>,
}

struct State {
    queue: VecDeque<Task>,
    /// Queued and running requests, for the deadline watch.
    live: Vec<Arc<Slot>>,
    stop: bool,
}

struct Inner {
    jobs: BTreeMap<&'static str, Arc<JobSpec>>,
    state: Mutex<State>,
    work: Condvar,
    watch: Condvar,
    capacity: usize,
    workers: usize,
    running: AtomicUsize,
    reply: Reply,
}

/// The pool. Dropping it stops the threads once their jobs end.
pub struct Pool {
    inner: Arc<Inner>,
}

/// Counts for the Status topic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load {
    pub queued: usize,
    pub running: usize,
    pub workers: usize,
}

impl Pool {
    /// Start `workers` threads (at least 1) with room for `capacity` waiting
    /// requests (at least 1).
    pub fn new(jobs: Vec<JobSpec>, workers: usize, capacity: usize, reply: Reply) -> Pool {
        let workers = workers.max(1);
        let inner = Arc::new(Inner {
            jobs: jobs.into_iter().map(|j| (j.name, Arc::new(j))).collect(),
            state: Mutex::new(State { queue: VecDeque::new(), live: Vec::new(), stop: false }),
            work: Condvar::new(),
            watch: Condvar::new(),
            capacity: capacity.max(1),
            workers,
            running: AtomicUsize::new(0),
            reply,
        });
        for n in 0..workers {
            let inner = inner.clone();
            thread::Builder::new()
                .name(format!("job-{n}"))
                .spawn(move || worker(&inner))
                .expect("spawn a worker");
        }
        let watcher = inner.clone();
        thread::Builder::new()
            .name("job-deadlines".into())
            .spawn(move || watch_deadlines(&watcher))
            .expect("spawn the deadline watch");
        Pool { inner }
    }

    /// The job names, in order.
    pub fn names(&self) -> Vec<String> {
        self.inner.jobs.keys().map(|s| s.to_string()).collect()
    }

    pub fn load(&self) -> Load {
        let queued = self.inner.state.lock().unwrap().queue.len();
        Load { queued, running: self.inner.running.load(Ordering::Relaxed), workers: self.inner.workers }
    }

    /// Take one request's text, received at `received`. Always answered,
    /// now or later.
    pub fn submit(&self, text: &str, received: Instant) {
        let reply = &self.inner.reply;
        let ms = || received.elapsed().as_secs_f64() * 1000.0;
        let req = match request::parse(text) {
            Ok(r) => r,
            Err(e) => return reply(request::err(e.id, &e.error, ms())),
        };
        let Some(job) = self.inner.jobs.get(req.job.as_str()).cloned() else {
            return reply(request::err(req.id, &format!("unknown job {:?}", req.job), ms()));
        };
        let slot = Arc::new(Slot {
            id: req.id,
            received,
            deadline: received + job.timeout,
            answered: AtomicBool::new(false),
            cancel: Arc::new(AtomicBool::new(false)),
        });
        {
            let mut st = self.inner.state.lock().unwrap();
            if st.queue.len() >= self.inner.capacity {
                drop(st);
                return reply(request::err(req.id, "busy", ms()));
            }
            st.live.push(slot.clone());
            st.queue.push_back(Task { job, args: req.args, slot });
        }
        self.inner.work.notify_one();
        self.inner.watch.notify_one();
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.inner.state.lock().unwrap().stop = true;
        self.inner.work.notify_all();
        self.inner.watch.notify_all();
    }
}

fn worker(inner: &Inner) {
    loop {
        let task = {
            let mut st = inner.state.lock().unwrap();
            loop {
                if st.stop {
                    return;
                }
                if let Some(t) = st.queue.pop_front() {
                    break t;
                }
                st = inner.work.wait(st).unwrap();
            }
        };
        if task.slot.answered.load(Ordering::Acquire) {
            continue; // timed out while it waited
        }
        inner.running.fetch_add(1, Ordering::Relaxed);
        let ctx = Ctx { deadline: task.slot.deadline, cancel: task.slot.cancel.clone() };
        let outcome = catch_unwind(AssertUnwindSafe(|| (task.job.run)(&task.args, &ctx)));
        inner.running.fetch_sub(1, Ordering::Relaxed);
        let slot = &task.slot;
        if slot.claim() {
            let late = Instant::now() >= slot.deadline;
            let text = match outcome {
                // Finished at or past its deadline: the robot was told (or
                // is about to be) that it timed out, so it is a timeout.
                _ if late => request::err(slot.id, "timeout", slot.ms()),
                Ok(Ok(result)) => request::ok(slot.id, result, slot.ms()),
                Ok(Err(e)) => request::err(slot.id, &e, slot.ms()),
                Err(panic) => request::err(slot.id, &format!("job panicked: {}", panic_text(&*panic)), slot.ms()),
            };
            (inner.reply)(text);
        }
        inner.state.lock().unwrap().live.retain(|s| !Arc::ptr_eq(s, slot));
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        s.to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "(no message)".into()
    }
}

/// Answer `timeout` for every request past its deadline, and tell its job.
fn watch_deadlines(inner: &Inner) {
    let mut st = inner.state.lock().unwrap();
    loop {
        if st.stop {
            return;
        }
        let now = Instant::now();
        let mut expired = Vec::new();
        st.live.retain(|s| {
            if s.answered.load(Ordering::Acquire) {
                return false;
            }
            if s.deadline <= now {
                expired.push(s.clone());
                return false;
            }
            true
        });
        let next = st.live.iter().map(|s| s.deadline).min();
        if !expired.is_empty() {
            drop(st);
            for s in expired {
                s.cancel.store(true, Ordering::Relaxed);
                if s.claim() {
                    (inner.reply)(request::err(s.id, "timeout", s.ms()));
                }
            }
            st = inner.state.lock().unwrap();
            continue;
        }
        st = match next {
            Some(d) => inner.watch.wait_timeout(st, d.saturating_duration_since(now)).unwrap().0,
            None => inner.watch.wait(st).unwrap(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;

    fn spec(name: &'static str, timeout_ms: u64, run: impl Fn(&Value, &Ctx) -> Result<Value, String> + Send + Sync + 'static) -> JobSpec {
        JobSpec { name, timeout: Duration::from_millis(timeout_ms), run: Box::new(run) }
    }

    fn pool(jobs: Vec<JobSpec>, workers: usize, capacity: usize) -> (Pool, mpsc::Receiver<Value>) {
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let reply: Reply = Arc::new(move |s: String| {
            tx.lock().unwrap().send(serde_json::from_str(&s).unwrap()).unwrap();
        });
        (Pool::new(jobs, workers, capacity, reply), rx)
    }

    fn next(rx: &mpsc::Receiver<Value>) -> Value {
        rx.recv_timeout(Duration::from_secs(5)).expect("a response")
    }

    fn sleeper(name: &'static str, timeout_ms: u64) -> JobSpec {
        spec(name, timeout_ms, |a, ctx| {
            let until = Instant::now() + Duration::from_millis(a["ms"].as_u64().unwrap_or(0));
            while Instant::now() < until && !ctx.expired() {
                thread::sleep(Duration::from_millis(1));
            }
            Ok(json!({"slept": true}))
        })
    }

    #[test]
    fn results_errors_and_unknown_jobs_are_answered() {
        let (p, rx) = pool(
            vec![
                spec("add", 1000, |a, _| Ok(json!(a["a"].as_i64().unwrap_or(0) + a["b"].as_i64().unwrap_or(0)))),
                spec("fail", 1000, |_, _| Err("no".into())),
            ],
            2,
            4,
        );
        assert_eq!(p.names(), vec!["add", "fail"]);
        p.submit(r#"{"id":1,"job":"add","args":{"a":2,"b":3}}"#, Instant::now());
        let r = next(&rx);
        assert_eq!((r["id"].as_u64(), r["ok"].as_bool(), r["result"].as_i64()), (Some(1), Some(true), Some(5)));
        assert!(r["ms"].as_f64().unwrap() >= 0.0);
        p.submit(r#"{"id":2,"job":"fail"}"#, Instant::now());
        let r = next(&rx);
        assert_eq!((r["id"].as_u64(), r["ok"].as_bool(), r["error"].as_str()), (Some(2), Some(false), Some("no")));
        p.submit(r#"{"id":3,"job":"nope"}"#, Instant::now());
        assert_eq!(next(&rx)["error"], "unknown job \"nope\"");
        p.submit("{{{", Instant::now());
        let r = next(&rx);
        assert_eq!(r["id"], 0);
        assert!(r["error"].as_str().unwrap().starts_with("bad JSON"));
    }

    #[test]
    fn a_full_queue_answers_busy_and_everything_is_answered_once() {
        let (p, rx) = pool(vec![sleeper("sleep", 5000)], 1, 2);
        // One runs, two wait, the rest are refused.
        for id in 1..=6 {
            p.submit(&format!(r#"{{"id":{id},"job":"sleep","args":{{"ms":150}}}}"#), Instant::now());
            thread::sleep(Duration::from_millis(10));
        }
        let mut seen = BTreeMap::new();
        for _ in 0..6 {
            let r = next(&rx);
            seen.insert(r["id"].as_u64().unwrap(), r);
        }
        assert_eq!(seen.len(), 6, "each id answered");
        for id in 1..=3 {
            assert_eq!(seen[&id]["ok"], true, "{id}");
        }
        for id in 4..=6 {
            assert_eq!(seen[&id]["error"], "busy", "{id}");
        }
        assert!(rx.recv_timeout(Duration::from_millis(300)).is_err(), "nothing answered twice");
    }

    #[test]
    fn a_slow_job_is_answered_timeout_and_told_to_stop() {
        let stopped = Arc::new(AtomicBool::new(false));
        let s2 = stopped.clone();
        let (p, rx) = pool(
            vec![spec("slow", 100, move |_, ctx| {
                while !ctx.expired() {
                    thread::sleep(Duration::from_millis(1));
                }
                s2.store(true, Ordering::Relaxed);
                Ok(json!("late"))
            })],
            1,
            4,
        );
        let t0 = Instant::now();
        p.submit(r#"{"id":9,"job":"slow"}"#, Instant::now());
        let r = next(&rx);
        assert_eq!((r["id"].as_u64(), r["error"].as_str()), (Some(9), Some("timeout")));
        let took = t0.elapsed();
        assert!(took >= Duration::from_millis(95) && took < Duration::from_millis(1000), "{took:?}");
        thread::sleep(Duration::from_millis(50));
        assert!(stopped.load(Ordering::Relaxed), "the job saw its context expire");
        assert!(rx.recv_timeout(Duration::from_millis(200)).is_err(), "its late result is dropped");
        // The worker is free again.
        p.submit(r#"{"id":10,"job":"slow"}"#, Instant::now());
        assert_eq!(next(&rx)["id"], 10);
    }

    #[test]
    fn a_request_that_waits_past_its_deadline_is_answered_and_never_run() {
        let runs = Arc::new(AtomicUsize::new(0));
        let r2 = runs.clone();
        let (p, rx) = pool(
            vec![sleeper("sleep", 5000), spec("quick", 50, move |_, _| {
                r2.fetch_add(1, Ordering::Relaxed);
                Ok(json!(1))
            })],
            1,
            4,
        );
        p.submit(r#"{"id":1,"job":"sleep","args":{"ms":200}}"#, Instant::now());
        p.submit(r#"{"id":2,"job":"quick"}"#, Instant::now());
        let first = next(&rx);
        assert_eq!((first["id"].as_u64(), first["error"].as_str()), (Some(2), Some("timeout")));
        assert_eq!(next(&rx)["id"], 1);
        thread::sleep(Duration::from_millis(50));
        assert_eq!(runs.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_panic_is_answered_and_the_worker_lives_on() {
        let (p, rx) = pool(
            vec![
                spec("boom", 1000, |_, _| panic!("kaboom")),
                spec("fine", 1000, |_, _| Ok(json!("ok"))),
            ],
            1,
            4,
        );
        p.submit(r#"{"id":1,"job":"boom"}"#, Instant::now());
        let r = next(&rx);
        assert_eq!(r["id"], 1);
        assert_eq!(r["error"], "job panicked: kaboom");
        p.submit(r#"{"id":2,"job":"fine"}"#, Instant::now());
        assert_eq!(next(&rx)["result"], "ok");
        assert_eq!(p.load(), Load { queued: 0, running: 0, workers: 1 });
    }

    #[test]
    fn load_counts_queued_and_running() {
        let (p, rx) = pool(vec![sleeper("sleep", 5000)], 2, 8);
        for id in 1..=5 {
            p.submit(&format!(r#"{{"id":{id},"job":"sleep","args":{{"ms":200}}}}"#), Instant::now());
        }
        thread::sleep(Duration::from_millis(50));
        assert_eq!(p.load(), Load { queued: 3, running: 2, workers: 2 });
        for _ in 0..5 {
            next(&rx);
        }
    }
}
