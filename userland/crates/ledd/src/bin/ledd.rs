//! catalyst-ledd daemon: drive the status LED from board health, and publish
//! BOOT-button gestures.
//!
//! Everything hardware-specific lives here; the state machine and button
//! decoder are pure in `catalyst_ledd::{led, button}`.
//!
//! Behaviour:
//! - Every `POLL_MS` read health (thermal, cpufreq throttling, CAN link, IMU
//!   presence) and set the LED trigger / manual pattern accordingly.
//! - Poll the BOOT button's `adc-keys` input device; recognized gestures are
//!   written as JSON lines to `/run/catalyst/button-events` and to clients of
//!   the Unix socket `/run/catalyst/button.sock`.
//!
//! The daemon never decides *what* a press does — it only reports it, so the
//! robot code or a `.arc` program can map it. See README.md.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use catalyst_ledd::button::{Decoder, Gesture, Timing};
use catalyst_ledd::{classify, Health, State};

/// Poll period for the LED state machine (and button long-press detection).
const POLL_MS: u64 = 20;

/// Read the first line of a sysfs/procfs file, trimmed.
fn read_line(p: &Path) -> Option<String> {
    fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// Read an integer from a file, if it parses.
fn read_int(p: &Path) -> Option<i64> {
    read_line(p).and_then(|s| s.parse().ok())
}

/// Read the die temperature in millidegrees C, or 0 if unreadable.
fn read_temp_mc(root: &Path) -> i32 {
    root.read_dir()
        .ok()
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| {
                    e.file_name()
                        .to_string_lossy()
                        .starts_with("thermal_zone")
                })
                .filter_map(|e| read_int(&e.path().join("temp")))
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0) as i32
}

/// Is cpufreq cooling actively throttling?
fn read_throttled(root: &Path) -> bool {
    // Any cpufreq cooling device with cur_state > 0 is throttling.
    if let Ok(rd) = root.read_dir() {
        for e in rd.filter_map(|e| e.ok()) {
            let ty = e.path().join("type");
            if read_line(&ty).as_deref() == Some("cpufreq") {
                if let Some(st) = read_int(&e.path().join("cur_state")) {
                    if st > 0 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

/// Is there a CAN interface that is UP? Read can0's operstate ("up") or
/// carrier (1), whichever exists.
fn read_can_up() -> bool {
    let carrier = read_int(Path::new("/sys/class/net/can0/carrier"));
    if carrier == Some(1) {
        return true;
    }
    read_line(Path::new("/sys/class/net/can0/operstate"))
        .map(|s| s == "up")
        .unwrap_or(false)
}

/// Is the LSM6DS3 IMU present? Look for a *-accel / *-gyro IIO device name.
fn read_imu_present() -> bool {
    if let Ok(rd) = fs::read_dir("/sys/bus/iio/devices") {
        for e in rd.filter_map(|e| e.ok()) {
            if let Some(name) = read_line(&e.path().join("name")) {
                let n = name.to_ascii_lowercase();
                if n.contains("lsm6") || n.contains("accel") || n.contains("gyro") {
                    return true;
                }
            }
        }
    }
    false
}

fn read_health(root: &Path) -> Health {
    Health {
        temp_mc: read_temp_mc(root),
        throttled: read_throttled(root),
        can_up: read_can_up(),
        imu_present: read_imu_present(),
        driving: false, // the robot signals this; see README for the hook
    }
}

/// The LED device directory, resolved once.
fn led_dir() -> Option<PathBuf> {
    // Prefer the named led-status; fall back to any led.
    let named = Path::new("/sys/class/leds/led-status");
    if named.is_dir() {
        return Some(named.to_path_buf());
    }
    if let Ok(rd) = fs::read_dir("/sys/class/leds") {
        return rd.filter_map(|e| e.ok()).map(|e| e.path()).next();
    }
    None
}

fn write_led(path: &Path, value: &str) {
    let _ = fs::write(path, value);
}

/// Apply a state to the LED.
fn apply_state(dir: &Path, state: State) {
    let trigger = dir.join("trigger");
    let brightness = dir.join("brightness");
    let delay_on = dir.join("delay_on");
    let delay_off = dir.join("delay_off");

    match catalyst_ledd::led::trigger_for(state) {
        Some(t) => {
            write_led(&trigger, t);
            if t == "timer" {
                let (on, off) = catalyst_ledd::led::timer_delays_ms(state);
                write_led(&delay_on, &on.to_string());
                write_led(&delay_off, &off.to_string());
            } else if t == "default-on" {
                // solid: ensure brightness is fully on
                write_led(&brightness, "1");
            }
        }
        None => {
            // Warn: manual slow double-blink via brightness.
            write_led(&trigger, "none");
        }
    }
}

fn main() {
    let led = led_dir();
    let root = PathBuf::from("/sys/class/thermal");

    // Button event sink: a JSON-lines file + a Unix socket.
    let run_dir = Path::new("/run/catalyst");
    let _ = fs::create_dir_all(run_dir);
    let ev_file = run_dir.join("button-events");
    let sock_path = run_dir.join("button.sock");
    let _ = fs::remove_file(&sock_path);

    let listener = UnixListener::bind(&sock_path).ok();
    let mut clients: Vec<UnixStream> = Vec::new();

    // Find the BOOT button input device (adc-keys -> KEY_PROG1, code 148).
    let mut input_dev = find_button_device();

    let mut decoder = Decoder::new(Timing::default());
    let mut last_state: Option<State> = None;
    let mut tick: u64 = 0;

    loop {
        let now_ms = Instant::now().elapsed().as_millis() as u64;

        // --- LED state ---
        let health = read_health(&root);
        let state = classify(&health);
        if last_state != Some(state) {
            if let Some(dir) = &led {
                apply_state(dir, state);
            }
            last_state = Some(state);
        }
        // Manual warn pattern needs per-tick driving.
        if state == State::Warn {
            if let Some(dir) = &led {
                let on = catalyst_ledd::led::warn_on(tick, POLL_MS);
                write_led(&dir.join("brightness"), if on { "1" } else { "0" });
            }
        }

        // --- Button ---
        let down = read_button_down(&mut input_dev);
        for g in decoder.poll(down, now_ms) {
            publish(&listener, &mut clients, &ev_file, g);
        }

        tick += 1;
        thread::sleep(Duration::from_millis(POLL_MS));
    }
}

/// Locate the BOOT button as an `adc-keys` input device, or a generic key
/// device. Returns an open handle plus the key code we watch.
fn find_button_device() -> Option<InputDev> {
    // On this kernel the adc-keys device shows up under /dev/input/event* with
    // a name like "adc-keys". We scan for it; if absent, fall back to reading
    // the SARADC channel directly is not possible without the iio trigger, so
    // we simply report "no button" and keep running (LED still works).
    let dir = Path::new("/dev/input");
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.filter_map(|e| e.ok()) {
            let p = e.path();
            let name = p.file_name()?.to_string_lossy().to_string();
            if name.starts_with("event") {
                // Can't easily read the device name without ioctl; accept any
                // event device and filter by key code at read time.
                if let Ok(f) = fs::File::open(&p) {
                    return Some(InputDev { file: f, down: false });
                }
            }
        }
    }
    None
}

/// Minimal evdev reader: open the device, return whether KEY_PROG1 (148) is
/// currently down. This is deliberately simple; a full evdev parser lives in
/// `read_button_down`.
struct InputDev {
    file: fs::File,
    /// last seen key state (down) for KEY_PROG1
    down: bool,
}

/// `struct input_event` layout on Linux (all fields are `u32` on armv7, with
/// 8 bytes of padding after `value`). We only need `type`, `code`, `value`.
const EV_KEY: u16 = 0x01;
const KEY_PROG1: u16 = 148;

/// Read pending evdev events and return the current KEY_PROG1 down state.
/// `input_event` is 24 bytes: timeval(8) + type(u16) + code(u16) + value(i32).
fn read_button_down(dev: &mut Option<InputDev>) -> bool {
    let d = match dev.as_mut() {
        Some(d) => d,
        None => return false,
    };
    let mut buf = [0u8; 24 * 8];
    loop {
        let n = match d.file.read(&mut buf) {
            Ok(n) => n,
            Err(_) => break, // e.g. EAGAIN on a nonblocking fd
        };
        if n == 0 {
            break;
        }
        let events = n / 24;
        for i in 0..events {
            let ev = &buf[i * 24..(i + 1) * 24];
            let ty = u16::from_le_bytes([ev[8], ev[9]]);
            let code = u16::from_le_bytes([ev[10], ev[11]]);
            let value = i32::from_le_bytes([ev[12], ev[13], ev[14], ev[15]]);
            if ty == EV_KEY && code == KEY_PROG1 {
                d.down = value != 0; // 1 = down, 0 = up, 2 = repeat
            }
        }
    }
    d.down
}

/// Publish a gesture to the JSON-lines file and all connected Unix clients.
fn publish(
    listener: &Option<UnixListener>,
    clients: &mut Vec<UnixStream>,
    ev_file: &Path,
    g: Gesture,
) {
    let line = format!(
        "{{\"event\":\"{}\",\"ts_ms\":{}}}\n",
        match g {
            Gesture::Press => "press",
            Gesture::DoublePress => "double",
            Gesture::LongPress => "long",
        },
        now_ms()
    );
    // Append to file.
    if let Ok(mut f) = fs::OpenOptions::new().append(true).create(true).open(ev_file) {
        let _ = f.write_all(line.as_bytes());
    }
    // Accept new clients.
    if let Some(l) = listener {
        if let Ok((s, _)) = l.accept() {
            clients.push(s);
        }
    }
    // Write to clients, dropping dead ones.
    clients.retain_mut(|c| c.write_all(line.as_bytes()).is_ok());
}

fn now_ms() -> u64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
