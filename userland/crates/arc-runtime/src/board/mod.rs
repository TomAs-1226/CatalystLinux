//! The real board: [`BoardHardware`] implements [`crate::Hardware`] over
//! the Catalyst Arc's devices.
//!
//! | channel / call | device |
//! |---|---|
//! | `imu.yaw/pitch/roll`, `accel.*`, event `collision` | the LSM6DS3TR-C, streamed from its FIFO by the `lsm6ds3` crate on a thread; angles from [`attitude`] |
//! | `can_send`, `can.id`, `can.data`, event `can` | `arc-can`'s `CanSocket` on `can0` |
//! | `din.N` | GPIO line `DIN+1` as an input (uAPI v1, [`gpio`]) |
//! | `gpio.N` | a GPIO output line named in the board config (none by default) |
//! | `led.N` | `/sys/class/leds/<name>` (`led.0` is the status LED) |
//! | `adc.N` | the SARADC, volts at the pin |
//! | `flow.*`, `pwm.*`, `uart.*` | not on this backend: a clear error before the program starts |
//!
//! Only what the program uses is opened, and all of it before the first
//! instruction runs: a missing device is reported then, with every other
//! missing one, not halfway through a match. [`config::BoardConfig`] says
//! which lines and devices the channels map to.

pub mod attitude;
pub mod config;
pub mod gpio;
pub mod sysfs;

pub use config::BoardConfig;

#[cfg(target_os = "linux")]
pub use real::{BoardHardware, BoardPaths};

#[cfg(target_os = "linux")]
mod real {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    use arc_can::{CanFrame, CanSocket};
    use imu_fusion::Sample;
    use lsm6ds3::{Lsm6ds3, Stream};

    use super::attitude::Attitude;
    use super::config::{BoardConfig, SLOTS};
    use super::gpio::LineHandle;
    use super::sysfs::{Adc, Led};
    use crate::channel::{Channel, Hardware, LogLevel};
    use crate::pkg::HardwarePerm;
    use crate::program::Program;
    use crate::{perm, Error, Result, Value};

    /// Where the board's sysfs and device nodes are (`/sys`, `/dev`).
    #[derive(Clone, Debug)]
    pub struct BoardPaths {
        pub sys: PathBuf,
        pub dev: PathBuf,
    }

    impl Default for BoardPaths {
        fn default() -> BoardPaths {
            BoardPaths { sys: PathBuf::from(lsm6ds3::SYS_ROOT), dev: PathBuf::from(lsm6ds3::DEV_ROOT) }
        }
    }

    /// CAN frames taken per drain: the FRC bus can carry thousands a second,
    /// and the newest is what `can.id` shows.
    const CAN_DRAIN_MAX: usize = 256;
    /// How long the IMU may take to give its first sample.
    const IMU_FIRST_SAMPLE: Duration = Duration::from_secs(1);
    /// No sample for this long and reads become errors.
    const IMU_STALE: Duration = Duration::from_millis(500);

    /// What the IMU thread shares.
    struct ImuShared {
        attitude: Attitude,
        last: Option<(Instant, Sample)>,
        error: Option<String>,
        collision: bool,
        notes: Vec<String>,
    }

    /// The IMU streaming on its own thread, so the attitude keeps
    /// integrating while the program `wait`s.
    struct ImuWorker {
        shared: Arc<Mutex<ImuShared>>,
        stop: Arc<AtomicBool>,
        thread: Option<JoinHandle<()>>,
    }

    fn lock(m: &Mutex<ImuShared>) -> MutexGuard<'_, ImuShared> {
        // A panic on the IMU thread poisons the lock; the data is still the
        // last good state, so keep reading it.
        m.lock().unwrap_or_else(|p| p.into_inner())
    }

    impl ImuWorker {
        fn start(cfg: &BoardConfig, paths: &BoardPaths) -> Result<ImuWorker> {
            let e = |e: lsm6ds3::Error| Error::new(format!("imu: {e}"));
            let imu = Lsm6ds3::find_part(&paths.sys, cfg.imu_part.as_deref()).map_err(e)?.with_mount(cfg.imu_mount);
            let (_, rate) = imu.set_sampling_frequency(cfg.imu_rate_hz).map_err(e)?;
            let mut stream = Stream::open(&imu, &paths.dev).map_err(e)?;
            let shared = Arc::new(Mutex::new(ImuShared {
                attitude: Attitude::new(cfg.imu_bias_ms, cfg.collision_mps2),
                last: None,
                error: None,
                collision: false,
                notes: vec![format!(
                    "imu: {} + {} at {rate} Hz, mounted {}",
                    imu.accel.node, imu.gyro.node, imu.mount
                )],
            }));
            let stop = Arc::new(AtomicBool::new(false));
            let (sh, st) = (Arc::clone(&shared), Arc::clone(&stop));
            let fallback_dt = 1.0 / rate.max(1.0);
            let thread = std::thread::Builder::new()
                .name("arc-imu".into())
                .spawn(move || {
                    let mut last_t: Option<i64> = None;
                    while !st.load(Ordering::Relaxed) {
                        match stream.read(Duration::from_millis(100)) {
                            Ok(samples) => {
                                let now = Instant::now();
                                let mut s = lock(&sh);
                                for ts in samples {
                                    // Kernel timestamps when the buffer has them, else the rate.
                                    let dt = match (last_t, ts.t_ns) {
                                        (Some(a), Some(b)) => (b - a) as f64 * 1e-9,
                                        (None, _) => 0.0,
                                        (Some(_), None) => fallback_dt,
                                    };
                                    last_t = Some(ts.t_ns.unwrap_or(0));
                                    let u = s.attitude.update(&ts.sample, dt);
                                    s.collision |= u.collision;
                                    match u.bias_done {
                                        Some(true) => {
                                            let b = s.attitude.bias();
                                            s.notes.push(format!("imu: gyro bias {b:?} rad/s removed"));
                                        }
                                        Some(false) => s.notes.push(
                                            "imu: the robot moved during the bias window: no gyro bias removed, yaw will drift more".into(),
                                        ),
                                        None => {}
                                    }
                                    s.last = Some((now, ts.sample));
                                    s.error = None;
                                }
                            }
                            Err(err) => {
                                lock(&sh).error = Some(format!("imu: {err}"));
                                break;
                            }
                        }
                    }
                })
                .map_err(|e| Error::new(format!("imu: cannot start its thread: {e}")))?;
            let worker = ImuWorker { shared, stop, thread: Some(thread) };
            let deadline = Instant::now() + IMU_FIRST_SAMPLE;
            loop {
                {
                    let s = lock(&worker.shared);
                    if let Some(err) = &s.error {
                        return Err(Error::new(err.clone()));
                    }
                    if s.last.is_some() {
                        break;
                    }
                }
                if Instant::now() >= deadline {
                    return Err(Error::new(
                        "imu: the stream gave no sample within 1 s (is the INT1 interrupt firing? `grep st_lsm6dsx /proc/interrupts`)",
                    ));
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(worker)
        }

        /// The newest state, or why there is none.
        fn with<T>(&self, f: impl FnOnce(&ImuShared, &Sample) -> T) -> Result<T> {
            let s = lock(&self.shared);
            if let Some(err) = &s.error {
                return Err(Error::new(err.clone()));
            }
            match &s.last {
                Some((at, sample)) if at.elapsed() <= IMU_STALE => Ok(f(&s, sample)),
                Some(_) => Err(Error::new("imu: no sample for over 0.5 s (the stream stalled)")),
                None => Err(Error::new("imu: no sample yet")),
            }
        }
    }

    impl Drop for ImuWorker {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(t) = self.thread.take() {
                let _ = t.join();
            }
        }
    }

    /// The Catalyst Arc as a [`Hardware`].
    pub struct BoardHardware {
        start: Instant,
        can: Option<(String, CanSocket)>,
        last_can: Option<(u32, Vec<u8>)>,
        can_event: bool,
        imu: Option<ImuWorker>,
        din: [Option<LineHandle>; SLOTS],
        gpio: [Option<LineHandle>; SLOTS],
        leds: [Option<Led>; SLOTS],
        adc: Option<Adc>,
    }

    fn slot<T>(slots: &[Option<T>], i: u8, ch: Channel) -> Result<&T> {
        slots
            .get(i as usize)
            .and_then(Option::as_ref)
            .ok_or_else(|| Error::new(format!("`{}` was not opened (the program did not declare it)", ch.name())))
    }

    impl BoardHardware {
        /// Open what `program` uses — and only that — reporting every
        /// device that is missing at once.
        pub fn open(cfg: &BoardConfig, paths: &BoardPaths, program: &Program) -> Result<BoardHardware> {
            let perms = perm::perms_used(program);
            let channels = perm::channels_used(program);
            let mut hw = BoardHardware {
                start: Instant::now(),
                can: None,
                last_can: None,
                can_event: false,
                imu: None,
                din: Default::default(),
                gpio: Default::default(),
                leds: Default::default(),
                adc: None,
            };
            let mut problems: Vec<String> = Vec::new();
            let mut note = |r: Result<()>| {
                if let Err(e) = r {
                    problems.push(e.message);
                }
            };

            for p in &perms {
                match p {
                    HardwarePerm::Imu if !cfg.imu => {
                        note(Err(Error::new("imu: switched off in the board config (imu = off)")))
                    }
                    HardwarePerm::Imu => note(ImuWorker::start(cfg, paths).map(|w| hw.imu = Some(w))),
                    HardwarePerm::Can => note(
                        CanSocket::open(&cfg.can)
                            .map(|s| hw.can = Some((cfg.can.clone(), s)))
                            .map_err(|e| {
                                Error::new(format!(
                                    "can: {}: {e} (is CAN up? `rc-service catalyst-can status`, `catalyst-status can`)",
                                    cfg.can
                                ))
                            }),
                    ),
                    HardwarePerm::Flow => note(Err(Error::new(
                        "flow: arc-run's board backend does not read the flow sensor (ghostd does)",
                    ))),
                    HardwarePerm::Uart => {
                        note(Err(Error::new("uart: the Catalyst Arc has no user UART (UART0 is the console)")))
                    }
                    HardwarePerm::Pwm => note(Err(Error::new("pwm: the Catalyst Arc has no PWM outputs"))),
                    // Opened per channel below; `record` is the engine's own.
                    HardwarePerm::Gpio | HardwarePerm::Adc | HardwarePerm::Led | HardwarePerm::Record => {}
                }
            }
            for ch in channels {
                match ch {
                    Channel::DigitalIn(i) => {
                        let name = &cfg.din[i as usize];
                        note(
                            LineHandle::request(&paths.dev, name, false, false)
                                .map(|h| hw.din[i as usize] = Some(h))
                                .map_err(|e| Error::new(format!("din.{i}: {e}"))),
                        );
                    }
                    Channel::Gpio(i) => match &cfg.gpio[i as usize] {
                        Some(name) => note(
                            LineHandle::request(&paths.dev, name, true, false)
                                .map(|h| hw.gpio[i as usize] = Some(h))
                                .map_err(|e| Error::new(format!("gpio.{i}: {e}"))),
                        ),
                        None => note(Err(Error::new(format!(
                            "gpio.{i}: not mapped to a line (the Arc's DI ports are inputs; \
                             set `gpio.{i} = LINE` in /data/catalyst/arc-board.conf)"
                        )))),
                    },
                    Channel::Led(i) => match &cfg.led[i as usize] {
                        Some(name) => note(
                            Led::open(&paths.sys, name)
                                .map(|l| hw.leds[i as usize] = Some(l))
                                .map_err(|e| Error::new(format!("led.{i}: {e}"))),
                        ),
                        None => note(Err(Error::new(format!("led.{i}: no LED mapped (led.{i} = NAME)")))),
                    },
                    Channel::Adc(_) if hw.adc.is_none() => {
                        note(Adc::find(&paths.sys, cfg.adc.as_deref()).map(|a| hw.adc = Some(a)))
                    }
                    _ => {}
                }
            }
            if problems.is_empty() {
                Ok(hw)
            } else {
                Err(Error::new(format!("the board cannot run this program: {}", problems.join("; "))))
            }
        }

        /// Lines worth logging once (what the IMU found, its bias).
        pub fn take_notes(&mut self) -> Vec<String> {
            match &self.imu {
                Some(w) => std::mem::take(&mut lock(&w.shared).notes),
                None => Vec::new(),
            }
        }

        /// Take the frames waiting on the socket; the newest is `can.id`/`can.data`.
        fn drain_can(&mut self) -> Result<()> {
            let Some((name, sock)) = &self.can else { return Ok(()) };
            let mut f = CanFrame::new(0, &[]);
            for _ in 0..CAN_DRAIN_MAX {
                match sock.try_recv(&mut f) {
                    Ok(true) => {
                        self.last_can = Some((f.id, f.data[..f.len as usize].to_vec()));
                        self.can_event = true;
                    }
                    Ok(false) => break,
                    Err(e) => return Err(Error::new(format!("can: {name}: {e}"))),
                }
            }
            Ok(())
        }

        fn imu(&self) -> Result<&ImuWorker> {
            self.imu.as_ref().ok_or_else(|| Error::new("imu: not opened"))
        }
    }

    impl Hardware for BoardHardware {
        fn read(&mut self, ch: Channel) -> Result<Value> {
            Ok(match ch {
                Channel::ImuYaw => Value::Number(self.imu()?.with(|s, _| s.attitude.yaw_deg())?),
                Channel::ImuPitch => Value::Number(self.imu()?.with(|s, _| s.attitude.pitch_deg())?),
                Channel::ImuRoll => Value::Number(self.imu()?.with(|s, _| s.attitude.roll_deg())?),
                Channel::AccelX => Value::Number(self.imu()?.with(|_, x| f64::from(x.lin_acc.x))?),
                Channel::AccelY => Value::Number(self.imu()?.with(|_, x| f64::from(x.lin_acc.y))?),
                Channel::AccelZ => Value::Number(self.imu()?.with(|_, x| f64::from(x.lin_acc.z))?),
                Channel::DigitalIn(i) => Value::Bool(slot(&self.din, i, ch)?.get()?),
                Channel::Adc(i) => Value::Number(self.adc.as_ref().ok_or_else(|| Error::new("adc: not opened"))?.volts(i)?),
                Channel::CanId | Channel::CanData => {
                    self.drain_can()?;
                    match &self.last_can {
                        Some((id, _)) if ch == Channel::CanId => Value::Number(f64::from(*id)),
                        Some((_, d)) => {
                            Value::Text(d.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" "))
                        }
                        None => return Err(Error::new("no CAN frame received yet")),
                    }
                }
                Channel::Millis => Value::Number(self.now_ms() as f64),
                Channel::FlowDx | Channel::FlowDy | Channel::UartRx => {
                    return Err(Error::new(format!("`{}` is not on this board backend", ch.name())))
                }
                Channel::Led(_) | Channel::Pwm(_) | Channel::Gpio(_) => {
                    return Err(Error::new(format!("`{}` is write-only", ch.name())))
                }
            })
        }

        fn write(&mut self, ch: Channel, v: &Value) -> Result<()> {
            let n = v.as_number()?;
            match ch {
                Channel::Gpio(i) => slot(&self.gpio, i, ch)?.set(n != 0.0),
                Channel::Led(i) => slot(&self.leds, i, ch)?.set(n),
                _ => Err(Error::new(format!("`{}` cannot be written on this board", ch.name()))),
            }
        }

        fn can_send(&mut self, id: u32, data: &[u8]) -> Result<()> {
            let Some((name, sock)) = &self.can else { return Err(Error::new("can: not opened")) };
            if data.len() > 64 {
                return Err(Error::new("a CAN frame carries at most 64 bytes"));
            }
            sock.send(&CanFrame::new(id, data)).map_err(|e| Error::new(format!("can: {name}: send: {e}")))
        }

        fn uart_write(&mut self, _: &[u8]) -> Result<()> {
            Err(Error::new("uart: the Catalyst Arc has no user UART"))
        }

        fn log(&mut self, level: LogLevel, msg: &str) {
            let tag = match level {
                LogLevel::Debug => "debug",
                LogLevel::Info => "info",
                LogLevel::Warn => "warn",
                LogLevel::Error => "error",
            };
            println!("[{tag}] {msg}");
        }

        fn now_ms(&self) -> u64 {
            self.start.elapsed().as_millis() as u64
        }

        /// At most one event per call (collision first), so the engine —
        /// which handles one per step — never falls behind; frames and hits
        /// that arrive meanwhile are folded into the one pending event.
        fn poll_events(&mut self) -> Vec<String> {
            if self.can.is_some() {
                if let Err(e) = self.drain_can() {
                    self.log(LogLevel::Error, &e.message);
                }
            }
            if let Some(w) = &self.imu {
                let mut s = lock(&w.shared);
                if s.collision {
                    s.collision = false;
                    return vec!["collision".to_owned()];
                }
            }
            if std::mem::take(&mut self.can_event) {
                return vec!["can".to_owned()];
            }
            Vec::new()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::board::sysfs::tests::Tmp;
        use crate::Engine;

        fn paths(t: &Tmp) -> BoardPaths {
            std::fs::create_dir_all(t.0.join("sys")).unwrap();
            std::fs::create_dir_all(t.0.join("dev")).unwrap();
            BoardPaths { sys: t.0.join("sys"), dev: t.0.join("dev") }
        }

        #[test]
        fn every_missing_device_is_named_before_the_program_starts() {
            let t = Tmp::new("board-missing");
            let cfg = BoardConfig { can: "nosuchcan9".into(), ..BoardConfig::default() };
            let program = Program::parse(
                "read y imu.yaw\nread d din.0\nwrite gpio.2 1\nwrite pwm.0 0.5\nuart_write hi\ncan_send 1 2\nread f flow.dx\nhalt\n",
            )
            .unwrap();
            let e = match BoardHardware::open(&cfg, &paths(&t), &program) {
                Err(e) => e.message,
                Ok(_) => panic!("opened a board that is not there"),
            };
            for want in [
                "imu: no LSM6DS3 IMU in IIO",
                "can: nosuchcan9",
                "flow:",
                "uart:",
                "pwm:",
                "din.0: no GPIO chips",
                "gpio.2: not mapped",
            ] {
                assert!(e.contains(want), "missing `{want}` in: {e}");
            }
        }

        #[test]
        fn imu_off_in_the_config_is_its_own_error() {
            let t = Tmp::new("board-imu-off");
            let cfg = BoardConfig { imu: false, ..BoardConfig::default() };
            let program = Program::parse("on collision goto h\nhalt\nh:\nret\n").unwrap();
            let e = BoardHardware::open(&cfg, &paths(&t), &program).err().unwrap().message;
            assert!(e.contains("imu = off"), "{e}");
        }

        #[test]
        fn leds_and_the_adc_run_on_sysfs() {
            let t = Tmp::new("board-led");
            t.put("sys/class/leds/red:status/trigger", "[heartbeat]\n");
            t.put("sys/class/leds/red:status/max_brightness", "1\n");
            t.put("sys/class/leds/red:status/brightness", "0\n");
            t.put("sys/bus/iio/devices/iio:device2/name", "ff4e8000.adc\n");
            t.put("sys/bus/iio/devices/iio:device2/in_voltage2_raw", "2048\n");
            t.put("sys/bus/iio/devices/iio:device2/in_voltage_scale", "0.439453125\n");
            let program = Program::parse("read v adc.2\nwrite led.0 1\nhalt\n").unwrap();
            let hw = BoardHardware::open(&BoardConfig::default(), &paths(&t), &program).unwrap();
            let mut eng = Engine::new(program, hw);
            eng.run().unwrap();
            assert_eq!(t.get("sys/class/leds/red:status/brightness"), "1");
            assert_eq!(t.get("sys/class/leds/red:status/trigger"), "none");
            let v = eng.vars["v"].as_number().unwrap();
            assert!((v - 0.9).abs() < 1e-9, "{v}");
        }

        #[test]
        fn a_program_with_no_hardware_opens_nothing_and_runs() {
            let t = Tmp::new("board-none");
            let program = Program::parse("read t millis\nlog info t={t}\nhalt\n").unwrap();
            let hw = BoardHardware::open(&BoardConfig::default(), &paths(&t), &program).unwrap();
            let mut eng = Engine::new(program, hw);
            eng.run().unwrap();
            // Channels it did not open are errors, not panics.
            assert!(eng.hw.read(Channel::DigitalIn(3)).is_err());
            assert!(eng.hw.read(Channel::ImuYaw).is_err());
            assert!(eng.hw.can_send(1, &[]).is_err());
            assert!(eng.hw.poll_events().is_empty());
        }
    }
}
