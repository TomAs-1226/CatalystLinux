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
use std::os::unix::fs::OpenOptionsExt;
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
    // gpio-leds names the LED from its color and function: "red:status".
    // Prefer anything ending in ":status"; fall back to the first LED.
    let mut all: Vec<PathBuf> = fs::read_dir("/sys/class/leds")
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .collect();
    all.sort();
    all.iter()
        .find(|p| p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(":status")))
        .or_else(|| all.first())
        .cloned()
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

    // Non-blocking, so waiting for a client never stalls the LED loop.
    let listener = UnixListener::bind(&sock_path).ok();
    if let Some(l) = &listener {
        let _ = l.set_nonblocking(true);
    }
    let mut clients: Vec<UnixStream> = Vec::new();

    // Find the BOOT button input device (adc-keys -> KEY_PROG1, code 148).
    let mut input_dev = find_button_device();

    let mut decoder = Decoder::new(Timing::default());
    let mut last_state: Option<State> = None;
    let mut tick: u64 = 0;
    let start = Instant::now();

    loop {
        // Milliseconds since the daemon started (monotonic), for the decoder.
        let now_ms = start.elapsed().as_millis() as u64;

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
        // adc-keys may probe after we start (or be unplugged by a driver
        // reload): look again about once a second until it is there.
        if input_dev.is_none() && tick.is_multiple_of(50) {
            input_dev = find_button_device();
        }
        accept_clients(&listener, &mut clients);
        let down = read_button_down(&mut input_dev);
        for g in decoder.poll(down, now_ms) {
            publish(&mut clients, &ev_file, g);
        }

        tick += 1;
        thread::sleep(Duration::from_millis(POLL_MS));
    }
}

/// Locate the BOOT button as an `adc-keys` input device, or a generic key
/// device. Returns an open handle plus the key code we watch.
fn find_button_device() -> Option<InputDev> {
    // The adc-keys driver names its input device "adc-keys"; sysfs gives each
    // eventN's name without an ioctl. If it is absent we report "no button"
    // and keep running (the LED still works); the caller looks again later.
    let rd = fs::read_dir("/sys/class/input").ok()?;
    for e in rd.filter_map(|e| e.ok()) {
        let node = e.file_name().to_string_lossy().to_string();
        if !node.starts_with("event") {
            continue;
        }
        if read_line(&e.path().join("device/name")).as_deref() != Some("adc-keys") {
            continue;
        }
        // O_NONBLOCK: a read with no pending event must return at once, or the
        // LED loop would stop until someone pressed the button.
        if let Ok(f) = fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(Path::new("/dev/input").join(&node))
        {
            return Some(InputDev { file: f, down: false });
        }
    }
    None
}

/// `O_NONBLOCK` on Linux for every architecture the Arc builds for.
const O_NONBLOCK: i32 = 0o4000;

/// Minimal evdev reader: open the device, return whether KEY_PROG1 (148) is
/// currently down. This is deliberately simple; a full evdev parser lives in
/// `read_button_down`.
struct InputDev {
    file: fs::File,
    /// last seen key state (down) for KEY_PROG1
    down: bool,
}

const EV_KEY: u16 = 0x01;
const KEY_PROG1: u16 = 148;

/// Size of the kernel's `struct input_event`: a timestamp of two
/// `__kernel_ulong_t` (4 bytes each on armv7, 8 on a 64-bit kernel), then
/// type (u16), code (u16) and value (i32). 16 bytes on the Arc, 24 on x86-64.
const EVENT_SIZE: usize = 2 * std::mem::size_of::<usize>() + 8;

/// Decode one `input_event` into (type, code, value). `ev` is EVENT_SIZE long.
fn decode_event(ev: &[u8]) -> (u16, u16, i32) {
    let o = EVENT_SIZE - 8;
    (
        u16::from_le_bytes([ev[o], ev[o + 1]]),
        u16::from_le_bytes([ev[o + 2], ev[o + 3]]),
        i32::from_le_bytes([ev[o + 4], ev[o + 5], ev[o + 6], ev[o + 7]]),
    )
}

/// Read pending evdev events and return the current KEY_PROG1 down state.
/// If the device has gone away it is dropped, and the caller finds it again.
fn read_button_down(dev: &mut Option<InputDev>) -> bool {
    let d = match dev.as_mut() {
        Some(d) => d,
        None => return false,
    };
    let mut buf = [0u8; EVENT_SIZE * 16];
    loop {
        let n = match d.file.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(_) => {
                // ENODEV and the like: the device is gone.
                *dev = None;
                return false;
            }
        };
        let (events, _) = buf[..n].as_chunks::<EVENT_SIZE>();
        for ev in events {
            let (ty, code, value) = decode_event(ev);
            if ty == EV_KEY && code == KEY_PROG1 {
                d.down = value != 0; // 1 = down, 0 = up, 2 = repeat
            }
        }
    }
    d.down
}

/// Take any clients waiting on the socket (non-blocking).
fn accept_clients(listener: &Option<UnixListener>, clients: &mut Vec<UnixStream>) {
    if let Some(l) = listener {
        while let Ok((s, _)) = l.accept() {
            // A client that stops reading must not stall the daemon.
            let _ = s.set_nonblocking(true);
            clients.push(s);
        }
    }
}

/// Publish a gesture to the JSON-lines file and all connected Unix clients.
fn publish(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_size_matches_the_kernel_struct() {
        // 16 bytes on a 32-bit kernel (the Arc), 24 on a 64-bit one.
        #[cfg(target_pointer_width = "32")]
        assert_eq!(EVENT_SIZE, 16);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(EVENT_SIZE, 24);
    }

    #[test]
    fn decodes_a_key_event() {
        let mut ev = vec![0u8; EVENT_SIZE];
        let o = EVENT_SIZE - 8;
        ev[o..o + 2].copy_from_slice(&EV_KEY.to_le_bytes());
        ev[o + 2..o + 4].copy_from_slice(&KEY_PROG1.to_le_bytes());
        ev[o + 4..o + 8].copy_from_slice(&1i32.to_le_bytes());
        assert_eq!(decode_event(&ev), (EV_KEY, KEY_PROG1, 1));
    }
}
