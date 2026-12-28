//! Finding the robot's CAN mode by listening: the decisions only.
//!
//! The Systemcore runs each bus as classic CAN at 1 Mbit/s, or as CAN FD at
//! 1 Mbit/s with a 2, 5 or 8 Mbit/s data phase, and nothing on the bus says
//! which. A node set to the wrong mode is not harmless: in normal mode it
//! answers every frame it cannot read with an error flag and destroys it.
//! So the Arc listens first. [`Prober`] is the state machine that decides;
//! the `catalyst-can-probe` binary does what it says (sets the link, counts
//! frames for a while) and feeds back what it saw as an [`Observation`].
//!
//! # What auto does
//!
//! 1. **Probe.** Each candidate ([`AUTO_CANDIDATES`]: 1M/8M FD, 1M/5M FD,
//!    1M/2M FD, 1M classic) is set in **listen-only** mode, where the
//!    controller never ACKs, never sends an error flag and never transmits,
//!    and the frames and errors it sees for [`ProbeConfig::dwell_ms`] are
//!    judged ([`judge`]).
//! 2. **An FD mode is found** as soon as one receives at least
//!    [`ProbeConfig::min_brs`] FD frames with the bit-rate switch (their data
//!    phase ran at the candidate's data rate and passed its CRC, which a
//!    wrong data rate cannot do) and at most [`ProbeConfig::error_permille`]
//!    errors.
//! 3. **Classic frames alone prove only the nominal rate**: an FD controller
//!    reads them at any data rate. When a cycle sees error-free traffic but
//!    no BRS frame, the Arc keeps listening (still listen-only) on the first
//!    FD candidate that read the traffic, for [`ProbeConfig::hold_ms`], then
//!    cycles again. Classic mode is chosen only after
//!    [`ProbeConfig::classic_cycles`] cycles in a row in which the classic
//!    candidate read at least [`ProbeConfig::min_frames`] frames with no
//!    error at all and no candidate saw a single FD frame.
//! 4. **Found**: the mode is set normally (listen-only off) and watched.
//!    [`ProbeConfig::watch_strikes`] bad intervals in a row (errors over the
//!    limit, or the controller error-passive or bus-off) send it back to 1.
//!    A silent bus (robot off) changes nothing.
//! 5. A silent bus while probing: after one cycle in which no candidate saw
//!    a frame or an error, the Arc stops cycling and listens (still
//!    listen-only) in [`ProbeConfig::idle`] for [`ProbeConfig::idle_ms`] at a
//!    time, until anything shows up, then probes again. The idle mode is one
//!    whose bit timing is exact (1M/5M FD): it reads classic and 5 Mbit/s
//!    traffic and counts other data rates as errors, so any traffic wakes it.
//!    Re-setting the 8 Mbit/s candidate every few seconds made the kernel log
//!    `bitrate error 1.3%` each time (7.89 Mbit/s is the nearest rate the
//!    300 MHz CAN clock gives; see busmode.rs); now it is logged once per
//!    sweep, not once every 4 s while the robot is off.
//!
//! A fixed setting in `/data/catalyst/can` skips all of this.

use crate::busmode::{CanMode, Phase, AUTO_CANDIDATES};

/// What one listening period (or one watch interval) saw.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Observation {
    /// Valid classic frames.
    pub frames: u64,
    /// Valid CAN FD frames, BRS or not.
    pub fd_frames: u64,
    /// Of those, frames with the bit-rate switch.
    pub brs_frames: u64,
    /// Bus errors (the larger of the driver's counters' growth and the
    /// error messages received).
    pub errors: u64,
    /// The controller's receive error counter at the end, if reported.
    pub rx_error_counter: Option<u32>,
    /// The controller was error-active at the end.
    pub healthy: bool,
}

impl Observation {
    pub fn total(&self) -> u64 {
        self.frames + self.fd_frames
    }

    /// Anything at all on the bus: a frame or an error.
    pub fn active(&self) -> bool {
        self.total() > 0 || self.errors > 0
    }
}

/// The receive error counter at which a controller warns (ISO 11898-1).
pub const REC_WARNING: u32 = 96;

/// What a listening period says about the mode it ran in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing, or too little to judge, and no errors: robot off?
    Silent,
    /// Errors, or the controller unhappy: not the bus's mode.
    Wrong,
    /// Traffic read well enough, but no BRS frame: the nominal rate is
    /// right, the data rate unproven. `clean`: not a single error.
    /// `fd_seen`: at least one FD frame (so the bus is FD).
    NominalOnly { clean: bool, fd_seen: bool },
    /// FD frames with BRS read at this data rate.
    Confirmed,
}

/// The probe's thresholds. Times in milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeConfig {
    pub candidates: Vec<CanMode>,
    /// How long each candidate listens.
    pub dwell_ms: u64,
    /// How long to keep listening when only the nominal rate is known.
    pub hold_ms: u64,
    /// Frames needed to judge a candidate (the heartbeat alone is 50 a second).
    pub min_frames: u64,
    /// BRS frames needed to accept a data rate.
    pub min_brs: u64,
    /// Errors allowed per thousand frames before a mode is wrong.
    pub error_permille: u64,
    /// Clean classic-only cycles in a row before classic mode is chosen.
    pub classic_cycles: u32,
    /// How often a found mode is checked.
    pub watch_ms: u64,
    /// Bad checks in a row that send a found mode back to probing.
    pub watch_strikes: u32,
    /// Where to listen once a whole cycle was silent; `None` keeps cycling.
    pub idle: Option<CanMode>,
    /// How long each idle listen lasts.
    pub idle_ms: u64,
}

impl Default for ProbeConfig {
    fn default() -> Self {
        Self {
            candidates: AUTO_CANDIDATES.to_vec(),
            dwell_ms: 1000,
            hold_ms: 5000,
            min_frames: 20,
            min_brs: 3,
            error_permille: 20,
            classic_cycles: 3,
            watch_ms: 1000,
            watch_strikes: 3,
            idle: AUTO_CANDIDATES.iter().copied().find(|m| *m == IDLE_MODE),
            idle_ms: 5000,
        }
    }
}

/// The idle listening mode: 1 Mbit/s nominal, 5 Mbit/s data, both exact at
/// the 300 MHz CAN clock.
pub const IDLE_MODE: CanMode = CanMode::Fd { bitrate: 1_000_000, dbitrate: 5_000_000 };

/// Judge one listening period in `mode`.
pub fn judge(mode: &CanMode, obs: &Observation, cfg: &ProbeConfig) -> Verdict {
    let rec_high = obs.rx_error_counter.is_some_and(|r| r >= REC_WARNING);
    let total = obs.total();
    if !obs.healthy || rec_high || obs.errors > total * cfg.error_permille / 1000 {
        return Verdict::Wrong;
    }
    if mode.is_fd() && obs.brs_frames >= cfg.min_brs {
        return Verdict::Confirmed;
    }
    if total < cfg.min_frames {
        return Verdict::Silent;
    }
    Verdict::NominalOnly { clean: obs.errors == 0, fd_seen: obs.fd_frames > 0 }
}

/// What to do next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Set `mode` listen-only, listen for `ms`, then [`Prober::feed`] what was seen.
    Listen { mode: CanMode, ms: u64 },
    /// Set `mode` normally (listen-only off), then watch it: the next
    /// action is [`Action::Watch`].
    Commit { mode: CanMode },
    /// Leave the link as it is; after `ms`, feed what the interval saw.
    Watch { ms: u64 },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Cycle {
    /// The first FD candidate that read the traffic without BRS.
    nominal: Option<CanMode>,
    /// Any FD frame seen this cycle.
    fd_seen: bool,
    /// The classic candidate read enough with no error.
    classic_clean: bool,
    /// Any candidate saw a frame or an error.
    activity: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Probing { index: usize },
    Holding { mode: CanMode },
    /// The last cycle was silent: listening in the idle mode.
    Idle { mode: CanMode },
    Found { mode: CanMode, strikes: u32 },
}

/// The auto-mode state machine. `start`, then `feed` each observation and
/// do the action it returns.
#[derive(Debug, Clone)]
pub struct Prober {
    cfg: ProbeConfig,
    stage: Stage,
    cycle: Cycle,
    classic_streak: u32,
}

impl Prober {
    /// `None` when there are no candidates.
    pub fn new(cfg: ProbeConfig) -> Option<Self> {
        if cfg.candidates.is_empty() {
            return None;
        }
        Some(Self { cfg, stage: Stage::Probing { index: 0 }, cycle: Cycle::default(), classic_streak: 0 })
    }

    pub fn config(&self) -> &ProbeConfig {
        &self.cfg
    }

    /// The first action: listen in the first candidate.
    pub fn start(&mut self) -> Action {
        self.restart()
    }

    fn restart(&mut self) -> Action {
        self.stage = Stage::Probing { index: 0 };
        self.cycle = Cycle::default();
        self.classic_streak = 0;
        self.listen_at(0)
    }

    fn listen_at(&self, index: usize) -> Action {
        Action::Listen { mode: self.cfg.candidates[index], ms: self.cfg.dwell_ms }
    }

    /// Where it is, for the state file.
    pub fn phase(&self) -> Phase {
        match self.stage {
            Stage::Probing { .. } | Stage::Idle { .. } => Phase::Probing,
            Stage::Holding { .. } => Phase::Holding,
            Stage::Found { .. } => Phase::Found,
        }
    }

    /// The mode the link is (being) set to.
    pub fn mode(&self) -> CanMode {
        match self.stage {
            Stage::Probing { index } => self.cfg.candidates[index],
            Stage::Holding { mode } | Stage::Idle { mode } | Stage::Found { mode, .. } => mode,
        }
    }

    /// The mode found, once there is one.
    pub fn found(&self) -> Option<CanMode> {
        match self.stage {
            Stage::Found { mode, .. } => Some(mode),
            _ => None,
        }
    }

    /// Take in what the last action's period saw, and say what to do next.
    pub fn feed(&mut self, obs: &Observation) -> Action {
        match self.stage {
            Stage::Probing { index } => {
                let mode = self.cfg.candidates[index];
                self.cycle.activity |= obs.active();
                match judge(&mode, obs, &self.cfg) {
                    Verdict::Confirmed => return self.commit(mode),
                    Verdict::NominalOnly { clean, fd_seen } => {
                        self.cycle.fd_seen |= fd_seen;
                        if mode.is_fd() {
                            self.cycle.nominal.get_or_insert(mode);
                        } else if clean {
                            self.cycle.classic_clean = true;
                        }
                    }
                    Verdict::Silent | Verdict::Wrong => {}
                }
                if index + 1 < self.cfg.candidates.len() {
                    self.stage = Stage::Probing { index: index + 1 };
                    return self.listen_at(index + 1);
                }
                self.end_cycle()
            }
            Stage::Holding { mode } => {
                match judge(&mode, obs, &self.cfg) {
                    Verdict::Confirmed => self.commit(mode),
                    _ => {
                        // Holding is the end of a cycle: start the next one,
                        // keeping the classic streak (it is reset by the
                        // cycle's own evidence, not by the hold).
                        let streak = self.classic_streak;
                        self.stage = Stage::Probing { index: 0 };
                        self.cycle = Cycle::default();
                        self.classic_streak = streak;
                        self.listen_at(0)
                    }
                }
            }
            Stage::Idle { mode } => {
                if obs.active() {
                    return self.restart();
                }
                Action::Listen { mode, ms: self.cfg.idle_ms }
            }
            Stage::Found { mode, strikes } => {
                let bad = matches!(judge(&mode, obs, &self.cfg), Verdict::Wrong);
                let strikes = if bad { strikes + 1 } else { 0 };
                if strikes >= self.cfg.watch_strikes {
                    return self.restart();
                }
                self.stage = Stage::Found { mode, strikes };
                Action::Watch { ms: self.cfg.watch_ms }
            }
        }
    }

    fn end_cycle(&mut self) -> Action {
        let c = self.cycle;
        if c.classic_clean && !c.fd_seen {
            self.classic_streak += 1;
        } else {
            self.classic_streak = 0;
        }
        if self.classic_streak >= self.cfg.classic_cycles {
            if let Some(classic) = self.cfg.candidates.iter().copied().find(|m| !m.is_fd()) {
                return self.commit(classic);
            }
        }
        if let Some(mode) = c.nominal {
            self.stage = Stage::Holding { mode };
            return Action::Listen { mode, ms: self.cfg.hold_ms };
        }
        if !c.activity {
            if let Some(mode) = self.cfg.idle {
                self.stage = Stage::Idle { mode };
                self.cycle = Cycle::default();
                return Action::Listen { mode, ms: self.cfg.idle_ms };
            }
        }
        self.stage = Stage::Probing { index: 0 };
        self.cycle = Cycle::default();
        self.listen_at(0)
    }

    fn commit(&mut self, mode: CanMode) -> Action {
        self.stage = Stage::Found { mode, strikes: 0 };
        self.cycle = Cycle::default();
        self.classic_streak = 0;
        Action::Commit { mode }
    }

    /// After a [`Action::Commit`] was carried out: the first watch.
    pub fn committed(&self) -> Action {
        Action::Watch { ms: self.cfg.watch_ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FD8: CanMode = CanMode::Fd { bitrate: 1_000_000, dbitrate: 8_000_000 };
    const FD5: CanMode = CanMode::Fd { bitrate: 1_000_000, dbitrate: 5_000_000 };
    const FD2: CanMode = CanMode::Fd { bitrate: 1_000_000, dbitrate: 2_000_000 };
    const CLASSIC: CanMode = CanMode::Classic { bitrate: 1_000_000 };

    /// A made-up robot bus, as a listen-only controller in `mode` would see
    /// one second of it: `classic` classic frames, `brs` BRS FD frames at
    /// `rate`, `plain_fd` FD frames without BRS.
    #[derive(Clone, Copy)]
    struct Bus {
        nominal: u32,
        rate: Option<u32>,
        classic: u64,
        brs: u64,
        plain_fd: u64,
    }

    impl Bus {
        fn seen_in(&self, mode: CanMode) -> Observation {
            if mode.bitrate() != self.nominal {
                // Wrong nominal rate: nothing reads; errors pile up, the
                // controller goes error-passive.
                let n = self.classic + self.brs + self.plain_fd;
                return Observation { errors: n, rx_error_counter: Some(128.min(n as u32 * 8)), healthy: n == 0, ..Default::default() };
            }
            match mode.dbitrate() {
                None => {
                    // A classic controller reads classic frames; every FD frame is an error.
                    let bad = self.brs + self.plain_fd;
                    Observation { frames: self.classic, errors: bad, healthy: bad < 16, rx_error_counter: Some(bad.min(128) as u32), ..Default::default() }
                }
                Some(d) => {
                    let brs_ok = self.rate == Some(d);
                    let bad = if brs_ok { 0 } else { self.brs };
                    Observation {
                        frames: self.classic,
                        fd_frames: self.plain_fd + if brs_ok { self.brs } else { 0 },
                        brs_frames: if brs_ok { self.brs } else { 0 },
                        errors: bad,
                        rx_error_counter: Some(bad.min(128) as u32),
                        healthy: bad < 16,
                    }
                }
            }
        }
    }

    const QUIET: Observation = Observation { frames: 0, fd_frames: 0, brs_frames: 0, errors: 0, rx_error_counter: Some(0), healthy: true };

    /// Drive the prober against `bus` until it commits or `max` steps pass.
    fn run(p: &mut Prober, bus: Bus, max: usize) -> (Option<CanMode>, Vec<Action>) {
        let mut log = vec![p.start()];
        for _ in 0..max {
            match *log.last().unwrap() {
                Action::Listen { mode, .. } => log.push(p.feed(&bus.seen_in(mode))),
                Action::Commit { mode } => return (Some(mode), log),
                Action::Watch { .. } => unreachable!(),
            }
        }
        (None, log)
    }

    fn prober() -> Prober {
        Prober::new(ProbeConfig::default()).unwrap()
    }

    #[test]
    fn finds_each_fd_data_rate() {
        for (rate, want) in [(8_000_000, FD8), (5_000_000, FD5), (2_000_000, FD2)] {
            let bus = Bus { nominal: 1_000_000, rate: Some(rate), classic: 200, brs: 100, plain_fd: 0 };
            let mut p = prober();
            let (found, log) = run(&mut p, bus, 20);
            assert_eq!(found, Some(want), "{log:?}");
            assert_eq!(p.phase(), Phase::Found);
            // Every step before the commit listened only.
            assert!(log[..log.len() - 1].iter().all(|a| matches!(a, Action::Listen { .. })));
        }
    }

    #[test]
    fn a_classic_bus_is_chosen_only_after_three_clean_cycles() {
        let bus = Bus { nominal: 1_000_000, rate: None, classic: 300, brs: 0, plain_fd: 0 };
        let mut p = prober();
        let (found, log) = run(&mut p, bus, 100);
        assert_eq!(found, Some(CLASSIC));
        // 3 cycles of 4 candidates, each but the last followed by a hold on 8M.
        let listens = log.iter().filter(|a| matches!(a, Action::Listen { .. })).count();
        assert_eq!(listens, 3 * 4 + 2, "{log:?}");
        let holds = log.iter().filter(|a| matches!(a, Action::Listen { ms: 5000, .. })).count();
        assert_eq!(holds, 2);
    }

    #[test]
    fn rare_fd_frames_without_brs_never_make_it_classic() {
        // An FD bus whose FD traffic has no BRS: the data rate cannot be
        // proven, and classic would destroy those frames. Listen, forever.
        let bus = Bus { nominal: 1_000_000, rate: Some(5_000_000), classic: 300, brs: 0, plain_fd: 2 };
        let mut p = prober();
        let (found, log) = run(&mut p, bus, 200);
        assert_eq!(found, None);
        assert!(log.iter().all(|a| matches!(a, Action::Listen { .. })));
        assert!(log.iter().any(|a| matches!(a, Action::Listen { mode: FD8, ms: 5000 })), "holds on the first FD candidate");
    }

    #[test]
    fn a_silent_bus_keeps_probing_and_is_found_when_the_robot_turns_on() {
        let mut p = prober();
        let mut a = p.start();
        for _ in 0..50 {
            let Action::Listen { .. } = a else { panic!("{a:?}") };
            a = p.feed(&QUIET);
            assert_eq!(p.phase(), Phase::Probing);
        }
        // Robot on, 1/5 FD.
        let bus = Bus { nominal: 1_000_000, rate: Some(5_000_000), classic: 50, brs: 20, plain_fd: 0 };
        for _ in 0..10 {
            match a {
                Action::Listen { mode, .. } => a = p.feed(&bus.seen_in(mode)),
                Action::Commit { mode } => {
                    assert_eq!(mode, FD5);
                    return;
                }
                Action::Watch { .. } => unreachable!(),
            }
        }
        panic!("not found");
    }

    #[test]
    fn a_silent_bus_stops_resetting_the_8m_mode_and_still_finds_8m() {
        let mut p = prober();
        let mut a = p.start();
        let mut fd8_listens = 0;
        for _ in 0..50 {
            let Action::Listen { mode, ms } = a else { panic!("{a:?}") };
            if mode == FD8 {
                fd8_listens += 1;
            } else if mode == IDLE_MODE && ms == 5000 {
                assert_eq!(p.phase(), Phase::Probing);
            }
            a = p.feed(&QUIET);
        }
        assert_eq!(fd8_listens, 1, "one sweep, then idle");
        assert_eq!(a, Action::Listen { mode: IDLE_MODE, ms: 5000 });
        // Robot on at 1/8: the idle listener sees errors, which wakes the sweep.
        let bus = Bus { nominal: 1_000_000, rate: Some(8_000_000), classic: 50, brs: 20, plain_fd: 0 };
        for _ in 0..12 {
            match a {
                Action::Listen { mode, .. } => a = p.feed(&bus.seen_in(mode)),
                Action::Commit { mode } => {
                    assert_eq!(mode, FD8);
                    return;
                }
                Action::Watch { .. } => unreachable!(),
            }
        }
        panic!("not found");
    }

    #[test]
    fn without_an_idle_mode_a_silent_bus_keeps_cycling() {
        let mut p = Prober::new(ProbeConfig { idle: None, ..ProbeConfig::default() }).unwrap();
        let mut a = p.start();
        let mut fd8_listens = 0;
        for _ in 0..40 {
            if let Action::Listen { mode: FD8, .. } = a {
                fd8_listens += 1;
            }
            a = p.feed(&QUIET);
        }
        assert_eq!(fd8_listens, 10);
    }

    #[test]
    fn a_wrong_nominal_rate_finds_nothing() {
        // A 500 kbit/s bus: no candidate reads it.
        let bus = Bus { nominal: 500_000, rate: None, classic: 300, brs: 0, plain_fd: 0 };
        let mut p = prober();
        let (found, _) = run(&mut p, bus, 60);
        assert_eq!(found, None);
    }

    #[test]
    fn a_found_mode_is_watched_and_reprobed_after_three_bad_intervals() {
        let mut p = prober();
        let bus = Bus { nominal: 1_000_000, rate: Some(8_000_000), classic: 100, brs: 50, plain_fd: 0 };
        let (found, _) = run(&mut p, bus, 10);
        assert_eq!(found, Some(FD8));
        assert_eq!(p.committed(), Action::Watch { ms: 1000 });
        let good = Observation { frames: 150, healthy: true, rx_error_counter: Some(0), ..Default::default() };
        let bad = Observation { frames: 100, errors: 40, healthy: true, rx_error_counter: Some(40), ..Default::default() };
        // Silence (robot off) and good intervals change nothing; strikes must be in a row.
        assert_eq!(p.feed(&QUIET), Action::Watch { ms: 1000 });
        assert_eq!(p.feed(&bad), Action::Watch { ms: 1000 });
        assert_eq!(p.feed(&bad), Action::Watch { ms: 1000 });
        assert_eq!(p.feed(&good), Action::Watch { ms: 1000 });
        assert_eq!(p.feed(&bad), Action::Watch { ms: 1000 });
        assert_eq!(p.feed(&bad), Action::Watch { ms: 1000 });
        assert_eq!(p.found(), Some(FD8));
        assert_eq!(p.feed(&bad), Action::Listen { mode: FD8, ms: 1000 });
        assert_eq!(p.phase(), Phase::Probing);
        // Bus-off counts as bad on its own.
        let mut q = prober();
        run(&mut q, bus, 10);
        let off = Observation { healthy: false, ..QUIET };
        q.feed(&off);
        q.feed(&off);
        assert!(matches!(q.feed(&off), Action::Listen { .. }));
    }

    #[test]
    fn judging() {
        let cfg = ProbeConfig::default();
        let obs = |frames, fd, brs, errors| Observation { frames, fd_frames: fd, brs_frames: brs, errors, rx_error_counter: Some(0), healthy: true };
        assert_eq!(judge(&FD5, &obs(0, 0, 0, 0), &cfg), Verdict::Silent);
        assert_eq!(judge(&FD5, &obs(5, 0, 0, 0), &cfg), Verdict::Silent, "too few to judge");
        assert_eq!(judge(&FD5, &obs(0, 0, 0, 3), &cfg), Verdict::Wrong, "errors with nothing read");
        assert_eq!(judge(&FD5, &obs(100, 3, 3, 0), &cfg), Verdict::Confirmed);
        assert_eq!(judge(&FD5, &obs(0, 3, 3, 0), &cfg), Verdict::Confirmed, "three BRS frames are enough on their own");
        assert_eq!(judge(&FD5, &obs(100, 2, 2, 0), &cfg), Verdict::NominalOnly { clean: true, fd_seen: true });
        // 2 % errors tolerated, 3 % not.
        assert_eq!(judge(&FD5, &obs(97, 3, 3, 2), &cfg), Verdict::Confirmed);
        assert_eq!(judge(&FD5, &obs(97, 3, 3, 3), &cfg), Verdict::Wrong);
        assert_eq!(judge(&CLASSIC, &obs(100, 0, 0, 1), &cfg), Verdict::NominalOnly { clean: false, fd_seen: false });
        // Classic never confirms by BRS (it cannot see FD frames).
        assert_eq!(judge(&CLASSIC, &obs(100, 0, 0, 0), &cfg), Verdict::NominalOnly { clean: true, fd_seen: false });
        // An unhappy controller or a high receive error counter is wrong.
        assert_eq!(judge(&FD5, &Observation { healthy: false, ..obs(100, 5, 5, 0) }, &cfg), Verdict::Wrong);
        assert_eq!(judge(&FD5, &Observation { rx_error_counter: Some(96), ..obs(100, 5, 5, 0) }, &cfg), Verdict::Wrong);
        assert_eq!(judge(&FD5, &Observation { rx_error_counter: None, ..obs(100, 5, 5, 0) }, &cfg), Verdict::Confirmed);
    }

    #[test]
    fn no_candidates_no_prober() {
        assert!(Prober::new(ProbeConfig { candidates: vec![], ..Default::default() }).is_none());
    }

    #[test]
    fn a_classic_only_candidate_list_still_needs_clean_cycles() {
        let mut p = Prober::new(ProbeConfig { candidates: vec![CLASSIC], ..Default::default() }).unwrap();
        let bus = Bus { nominal: 1_000_000, rate: None, classic: 100, brs: 0, plain_fd: 0 };
        let (found, log) = run(&mut p, bus, 10);
        assert_eq!(found, Some(CLASSIC));
        assert_eq!(log.len(), 4, "three listens, then the commit: {log:?}");
    }
}
