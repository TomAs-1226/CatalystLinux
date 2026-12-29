//! The Cortex-M0's link, for the dashboard: the `m0` message (contract §4a).
//!
//! Two read-only sources, both files:
//!
//! * the firmware's status page, through its loader:
//!   `/sys/devices/platform/fff84000.mcu/status` (`key value` lines: state,
//!   link_ups, a7_addr, heartbeat, ...). It works without rpmsg.
//! * the link daemon's run file `/run/catalyst/m0` (`key=value`, rewritten
//!   every second by `catalyst-m0`): its state and the last round trip.
//!
//! telemetryd never opens the rpmsg device itself: the daemon owns it.

use std::fs;
use std::path::Path;

use serde::Serialize;

/// The loader's status page, relative to the root.
pub const STATUS_PAGE: &str = "sys/devices/platform/fff84000.mcu/status";
/// The daemon's run file, relative to the root.
pub const RUN_FILE: &str = "run/catalyst/m0";
/// A run file older than this belongs to a daemon that is not running.
pub const RUN_FILE_STALE_S: u64 = 5;

/// `{"type":"m0", ...}`, once a second.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct M0Report {
    #[serde(rename = "type")]
    pub msg_type: String,
    pub t: f64,
    /// The firmware runs: the status page exists and carries its magic.
    pub present: bool,
    /// The firmware's own state: `waiting-for-rpmsg`, `linked`, `acquiring`,
    /// `stalled`, `fault`, ... or `none` without a loader.
    pub state: String,
    /// rpmsg handshakes the firmware has seen.
    pub link_ups: Option<u64>,
    /// The A7 address the firmware answers (0 until the A7 has spoken).
    pub a7_addr: Option<u64>,
    /// +1 per 1 kHz cycle on the M0.
    pub heartbeat: Option<u64>,
    /// The daemon's state: `linked`, `handshaking`, `no-device`, `stopped`,
    /// or `none` (no fresh run file: the daemon is not running).
    pub daemon: String,
    /// The last round trip through the daemon, µs.
    pub rtt_us: Option<u64>,
    /// Both ends agree: the firmware is linked (or acquiring) and the daemon
    /// gets answers.
    pub linked: bool,
}

fn kv_space(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once(' ')?;
        (k == key).then(|| v.trim().to_string())
    })
}

fn kv_eq(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k == key).then(|| v.trim().to_string())
    })
}

/// Read both files under `root`; `now_wall_s` is the Unix time now, to tell
/// a fresh run file from a dead daemon's.
pub fn read(root: &Path, t: f64, now_wall_s: u64) -> M0Report {
    let page = fs::read_to_string(root.join(STATUS_PAGE)).unwrap_or_default();
    let num = |k: &str| kv_space(&page, k).and_then(|v| v.parse::<u64>().ok());
    let present = kv_space(&page, "magic").as_deref() == Some("5453304d");
    let state = if page.is_empty() { "none".to_string() } else { kv_space(&page, "state").unwrap_or_else(|| "unknown".into()) };

    let run = fs::read_to_string(root.join(RUN_FILE)).unwrap_or_default();
    let updated = kv_eq(&run, "updated").and_then(|v| v.parse::<u64>().ok());
    let fresh = updated.is_some_and(|u| now_wall_s.saturating_sub(u) <= RUN_FILE_STALE_S);
    let daemon = match kv_eq(&run, "state") {
        Some(s) if s == "stopped" => s,
        Some(s) if fresh => s,
        _ => "none".to_string(),
    };
    let rtt_us = if daemon == "linked" { kv_eq(&run, "rtt_us").and_then(|v| v.parse().ok()) } else { None };
    let linked = present && matches!(state.as_str(), "linked" | "acquiring") && daemon == "linked";

    M0Report {
        msg_type: "m0".into(),
        t,
        present,
        state,
        link_ups: if present { num("link_ups") } else { None },
        a7_addr: if present { num("a7_addr") } else { None },
        heartbeat: if present { num("heartbeat") } else { None },
        daemon,
        rtt_us,
        linked,
    }
}

impl M0Report {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("serialize m0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::DASHBOARD_HTML;
    use serde_json::Value;
    use std::path::PathBuf;

    struct Tree(PathBuf);
    impl Tree {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("telemetryd-m0-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Tree(p)
        }
        fn put(&self, rel: &str, text: &str) {
            let p = self.0.join(rel);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// What the 1.8.4 board showed: running, never linked.
    const WAITING: &str = "magic 5453304d\nstate waiting-for-rpmsg\nfw_version 1.0.0\nheartbeat 23844\n\
        uptime_ms 23844\ncore_hz 187502700\ntimer_hz 24000000\nlink_ups 0\nrx_frames 0\nrx_bad 0\n\
        tx_frames 0\ntx_dropped 0\nenc_illegal 0\ncpu_load_pct 1\ncycle_max_us 12\nlate_cycles 0\na7_addr 0\n\
        fault_count 0\nfault_pc 00000000\nfault_lr 00000000\nfault_psr 00000000\nfault_ipsr 0\n";

    #[test]
    fn no_loader_no_daemon() {
        let t = Tree::new("none");
        let r = read(&t.0, 1.0, 100);
        assert!(!r.present && !r.linked);
        assert_eq!((r.state.as_str(), r.daemon.as_str()), ("none", "none"));
        assert_eq!((r.link_ups, r.a7_addr, r.heartbeat, r.rtt_us), (None, None, None, None));
    }

    #[test]
    fn waiting_for_rpmsg_is_present_but_not_linked() {
        let t = Tree::new("wait");
        t.put(STATUS_PAGE, WAITING);
        t.put(RUN_FILE, "state=handshaking\nrtt_us=\nupdated=100\n");
        let r = read(&t.0, 1.0, 101);
        assert!(r.present && !r.linked);
        assert_eq!(r.state, "waiting-for-rpmsg");
        assert_eq!((r.link_ups, r.a7_addr, r.heartbeat), (Some(0), Some(0), Some(23844)));
        assert_eq!(r.daemon, "handshaking");
        assert_eq!(r.rtt_us, None);
    }

    #[test]
    fn linked_needs_both_ends_and_a_fresh_run_file() {
        let t = Tree::new("linked");
        t.put(
            STATUS_PAGE,
            &WAITING.replace("state waiting-for-rpmsg", "state linked").replace("link_ups 0", "link_ups 1").replace("a7_addr 0", "a7_addr 1024"),
        );
        t.put(RUN_FILE, "state=linked\nrtt_us=850\nupdated=100\n");
        let r = read(&t.0, 1.0, 102);
        assert!(r.linked);
        assert_eq!((r.link_ups, r.a7_addr, r.rtt_us), (Some(1), Some(1024), Some(850)));
        // The daemon died: its last word does not count.
        let r = read(&t.0, 1.0, 100 + RUN_FILE_STALE_S + 1);
        assert_eq!(r.daemon, "none");
        assert!(!r.linked && r.rtt_us.is_none());
        // A daemon that stopped cleanly says so, whatever the age.
        t.put(RUN_FILE, "state=stopped\nupdated=1\n");
        assert_eq!(read(&t.0, 1.0, 10_000).daemon, "stopped");
        // A page without the magic is not a running firmware.
        t.put(STATUS_PAGE, "magic 00000000\nstate off\n");
        t.put(RUN_FILE, "state=linked\nupdated=100\n");
        assert!(!read(&t.0, 1.0, 100).linked);
    }

    /// The key set of contract §4a. The dashboard reads these names; change
    /// the doc, this list and `dashboard/index.html` together.
    #[test]
    fn json_keys_match_the_contract_and_the_dashboard() {
        let t = Tree::new("json");
        let v: Value = serde_json::from_str(&read(&t.0, 1.5, 0).to_json()).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["a7_addr", "daemon", "heartbeat", "link_ups", "linked", "present", "rtt_us", "state", "t", "type"]
        );
        assert_eq!(v["type"], "m0");
        assert!(v["rtt_us"].is_null(), "absent numbers are null, which the page shows as --");
        assert!(DASHBOARD_HTML.contains("case 'm0'"), "the dashboard must handle the m0 message");
        for f in ["m0.linked", "m0.present", "m0.state", "m0.link_ups", "m0.a7_addr", "m0.heartbeat", "m0.rtt_us", "m0.daemon"] {
            assert!(DASHBOARD_HTML.contains(f), "dashboard does not read {f}");
        }
    }
}
