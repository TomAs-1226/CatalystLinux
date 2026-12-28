//! `arc-jobs`: the Catalyst Arc's background job service. See the README.

use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use arc_jobs::jobs::{self, can::CanMonitor, log::Recorder, sys::Sys, Env};
use arc_jobs::pool::{Pool, Reply};
use arc_jobs::{affinity, nt, Service, BASE, GHOST_POSE};

const USAGE: &str = "\
arc-jobs — the Catalyst Arc's background job service

  arc-jobs serve --rio <address> [options]
      Take jobs from the robot on /Catalyst/Arc/Jobs/Request and answer on
      .../Response (see docs/arc-jobs-契约.md).
        --cpus <list>        pin to these cores, e.g. 2 or 1,2 (default: all)
        --workers <n>        worker threads (default: one per pinned core)
        --queue <n>          requests that may wait (default 16)
        --can <iface|none>   the CAN bus to listen to, never send on (default can0)
        --logs <dir>         black-box logs (default /data/catalyst/logs)
        --log-total-mb <n>   all logs together at most (default 1024)
        --log-cap-mb <n>     one log at most (default 256)
        --pose-topic <t|none> fused pose to record (default /Catalyst/Ghost/Rebuilt/Pose)
        --name <client>      NetworkTables client name (default arc-jobs)

  arc-jobs call '<request JSON>' [--can <iface|none>] [--logs <dir>]
      Run one request here and print the response (no robot needed).
";

struct Opts {
    kv: Vec<(String, String)>,
    pos: Vec<String>,
}

impl Opts {
    fn parse(args: &[String]) -> Result<Opts, String> {
        let mut o = Opts { kv: vec![], pos: vec![] };
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if let Some(k) = a.strip_prefix("--") {
                let v = it.next().ok_or_else(|| format!("--{k} needs a value"))?;
                o.kv.push((k.to_string(), v.clone()));
            } else {
                o.pos.push(a.clone());
            }
        }
        Ok(o)
    }

    fn get(&self, k: &str) -> Option<&str> {
        self.kv.iter().rev().find(|(key, _)| key == k).map(|(_, v)| v.as_str())
    }

    fn num(&self, k: &str, default: u64, lo: u64, hi: u64) -> Result<u64, String> {
        match self.get(k) {
            None => Ok(default),
            Some(v) => v.parse().ok().filter(|n| (lo..=hi).contains(n)).ok_or(format!("--{k}: want a whole number from {lo} to {hi}")),
        }
    }

    fn check(&self, known: &[&str]) -> Result<(), String> {
        match self.kv.iter().find(|(k, _)| !known.contains(&k.as_str())) {
            Some((k, _)) => Err(format!("unknown option --{k}\n\n{USAGE}")),
            None => Ok(()),
        }
    }
}

fn env_of(o: &Opts) -> Result<Arc<Env>, String> {
    let iface = match o.get("can").unwrap_or("can0") {
        "none" => "",
        i => i,
    };
    let logs = Recorder::new(
        o.get("logs").unwrap_or("/data/catalyst/logs"),
        o.num("log-total-mb", 1024, 16, 1 << 20)? << 20,
        o.num("log-cap-mb", 256, 1, 1 << 20)? << 20,
    );
    Ok(Arc::new(Env { can: CanMonitor::new(iface, "/"), logs: Arc::new(logs), sys: Arc::new(Sys::new("/", "/data")) }))
}

fn serve(args: &[String]) -> Result<(), String> {
    let o = Opts::parse(args)?;
    o.check(&["rio", "cpus", "workers", "queue", "can", "logs", "log-total-mb", "log-cap-mb", "pose-topic", "name"])?;
    let rio = o.get("rio").ok_or(format!("--rio is required\n\n{USAGE}"))?.to_string();
    let cpus = match o.get("cpus") {
        Some(list) => {
            let cpus = affinity::parse_cpus(list)?;
            // Before any thread starts, so every one of them inherits it.
            match affinity::pin(&cpus) {
                Ok(()) => eprintln!("arc-jobs: on cores {cpus:?}"),
                Err(e) => eprintln!("arc-jobs: not pinned ({e}); running on any core"),
            }
            cpus
        }
        None => affinity::current(),
    };
    let workers = o.num("workers", cpus.len().max(1) as u64, 1, 16)? as usize;
    let queue = o.num("queue", 16, 1, 1024)? as usize;
    if !cfg!(panic = "unwind") {
        eprintln!("arc-jobs: built with panic=abort: a panicking job ends the service (build with --profile arc-jobs)");
    }

    let env = env_of(&o)?;
    env.can.start(env.logs.clone());
    let sys = env.sys.clone();
    thread::Builder::new()
        .name("cpu-sample".into())
        .spawn(move || loop {
            sys.sample_cpu();
            thread::sleep(Duration::from_secs(1));
        })
        .map_err(|e| e.to_string())?;

    let (tx, rx) = mpsc::channel::<String>();
    let tx = Mutex::new(tx);
    let waker = Arc::new(nt::Waker::new().map_err(|e| format!("a pipe: {e}"))?);
    let w2 = waker.clone();
    let reply: Reply = Arc::new(move |s| {
        let _ = tx.lock().unwrap().send(s);
        w2.wake();
    });
    let pool = Pool::new(jobs::registry(env.clone()), workers, queue, reply);
    eprintln!("arc-jobs: {workers} workers, queue {queue}, jobs: {}", pool.names().join(" "));
    let service = Service { pool, env };
    let cfg = nt::Config {
        address: rio,
        client_name: o.get("name").unwrap_or("arc-jobs").to_string(),
        topics: nt::Topics::under(BASE),
        pose_topic: match o.get("pose-topic").unwrap_or(GHOST_POSE) {
            "none" => None,
            t => Some(t.to_string()),
        },
        status_period: Duration::from_millis(100),
    };
    let stop = AtomicBool::new(false);
    nt::run(&cfg, &service, &rx, &waker, &stop);
    Ok(())
}

/// Run one request here and print its response.
fn call(args: &[String]) -> Result<(), String> {
    let o = Opts::parse(args)?;
    o.check(&["can", "logs", "log-total-mb", "log-cap-mb"])?;
    let [text] = &o.pos[..] else { return Err(format!("call wants one request\n\n{USAGE}")) };
    let env = env_of(&o)?;
    env.can.start(env.logs.clone());
    env.sys.sample_cpu();
    if text.contains("can.health") || text.contains("sys.status") {
        // A second's worth of bus traffic and CPU load to report.
        thread::sleep(Duration::from_secs(1));
        env.sys.sample_cpu();
    }
    let (tx, rx) = mpsc::channel::<String>();
    let tx = Mutex::new(tx);
    let reply: Reply = Arc::new(move |s| {
        let _ = tx.lock().unwrap().send(s);
    });
    let pool = Pool::new(jobs::registry(env), 1, 1, reply);
    pool.submit(text, Instant::now());
    let out = rx.recv_timeout(Duration::from_secs(30)).map_err(|_| "no response".to_string())?;
    println!("{out}");
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let r = match args.first().map(String::as_str) {
        Some("serve") => serve(&args[1..]),
        Some("call") => call(&args[1..]),
        _ => {
            eprint!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Err(e) = r {
        eprintln!("arc-jobs: {e}");
        std::process::exit(1);
    }
}
