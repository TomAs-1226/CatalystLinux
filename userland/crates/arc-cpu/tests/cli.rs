//! catalyst-cpu end to end against a made-up board: qualify (with real
//! workers, one-second steps), set, auto, and a qualification the board
//! died during. The fake cpufreq's current frequency is a link to its
//! maximum, so it follows what catalyst-cpu sets, as the performance
//! governor does on the Arc.
//!
//! Not on armv7 under qemu-user: the workers are this binary started again,
//! and qemu-user cannot start an ARM program from inside one.
#![cfg(not(target_arch = "arm"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const POLICY: &str = "sys/devices/system/cpu/cpu0/cpufreq";

fn board(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("arc-cpu-cli-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    let w = |rel: &str, s: &str| {
        let p = d.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, s).unwrap();
    };
    w(&format!("{POLICY}/scaling_governor"), "ondemand\n");
    w(&format!("{POLICY}/scaling_available_governors"), "ondemand userspace performance\n");
    w(&format!("{POLICY}/scaling_available_frequencies"), "600000 800000 1008000 1200000\n");
    w(&format!("{POLICY}/scaling_boost_frequencies"), "1296000 1416000 1512000\n");
    w(&format!("{POLICY}/scaling_max_freq"), "1200000\n");
    w(&format!("{POLICY}/scaling_min_freq"), "600000\n");
    w("sys/devices/system/cpu/cpufreq/boost", "0\n");
    w("sys/devices/system/cpu/online", "0-2\n");
    w("sys/class/thermal/thermal_zone0/type", "soc-thermal\n");
    w("sys/class/thermal/thermal_zone0/temp", "45000\n");
    w("proc/cpuinfo", "Serial\t\t: 00aa11bb22cc\n");
    #[cfg(unix)]
    std::os::unix::fs::symlink("scaling_max_freq", d.join(POLICY).join("scaling_cur_freq")).unwrap();
    d
}

fn run(d: &Path, args: &[&str]) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_catalyst-cpu"))
        .args(args)
        .env("CATALYST_CPU_ROOT", d)
        .env("CATALYST_CPU_CONF", d.join("data/cpu.conf"))
        .env("CATALYST_CPU_MARKER", d.join("data/cpu.qualify.run"))
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

fn read(d: &Path, rel: &str) -> String {
    fs::read_to_string(d.join(rel)).unwrap().trim().to_string()
}

#[test]
fn qualify_set_auto() {
    let d = board("q");
    let (code, out) = run(&d, &["qualify", "--step-seconds", "1"]);
    assert_eq!(code, 0, "{out}");
    let conf = read(&d, "data/cpu.conf");
    assert!(conf.contains("QUALIFIED_KHZ=1416000"), "{conf}");
    assert!(conf.contains("PASSED=1200000,1296000,1416000,1512000"), "{conf}");
    assert!(conf.contains("SERIAL=00aa11bb22cc"), "{conf}");
    assert!(conf.contains("MAX=auto"), "{conf}");
    assert!(!d.join("data/cpu.qualify.run").exists());
    // Left running at the qualified maximum, boost on, performance.
    assert_eq!(read(&d, &format!("{POLICY}/scaling_max_freq")), "1416000");
    assert_eq!(read(&d, "sys/devices/system/cpu/cpufreq/boost"), "1");
    assert_eq!(read(&d, &format!("{POLICY}/scaling_governor")), "performance");

    // Above the qualification: capped, unless asked for.
    let (code, out) = run(&d, &["set", "1512"]);
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("UNQUALIFIED"), "{out}");
    assert_eq!(read(&d, &format!("{POLICY}/scaling_max_freq")), "1416000");
    let (code, _) = run(&d, &["set", "1512MHz", "--unqualified"]);
    assert_eq!(code, 0);
    assert_eq!(read(&d, &format!("{POLICY}/scaling_max_freq")), "1512000");
    // Down to a non-boost frequency: boost goes off.
    run(&d, &["set", "1008"]);
    assert_eq!(read(&d, &format!("{POLICY}/scaling_max_freq")), "1008000");
    assert_eq!(read(&d, "sys/devices/system/cpu/cpufreq/boost"), "0");
    // Not offered: refused, nothing changed.
    let (code, out) = run(&d, &["set", "1350"]);
    assert_eq!(code, 1, "{out}");
    assert_eq!(read(&d, &format!("{POLICY}/scaling_max_freq")), "1008000");
    let (code, _) = run(&d, &["auto"]);
    assert_eq!(code, 0);
    assert_eq!(read(&d, &format!("{POLICY}/scaling_max_freq")), "1416000");
    let (code, _) = run(&d, &["governor", "ondemand"]);
    assert_eq!(code, 0);
    assert_eq!(read(&d, &format!("{POLICY}/scaling_governor")), "ondemand");
    assert_eq!(run(&d, &["governor", "turbo"]).0, 1);

    let (code, out) = run(&d, &["status"]);
    assert_eq!(code, 0);
    assert!(out.contains("qualified: 1416 MHz on "), "{out}");
    assert!(out.contains("max: 1416 MHz\n"), "{out}");
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_step_the_board_died_in_is_failed() {
    let d = board("crash");
    fs::create_dir_all(d.join("data")).unwrap();
    fs::write(d.join("data/cpu.qualify.run"), "STEP_KHZ=1416000\n").unwrap();
    // Until it runs again, the board stays at the boot cap.
    let (_, out) = run(&d, &["apply"]);
    assert!(out.contains("up to 1200 MHz"), "{out}");
    let (code, out) = run(&d, &["qualify", "--step-seconds", "1"]);
    assert_eq!(code, 0, "{out}");
    let conf = read(&d, "data/cpu.conf");
    assert!(conf.contains("PASSED=1200000,1296000\n"), "{conf}");
    assert!(conf.contains("FAILED=1416000:crashed"), "{conf}");
    assert!(conf.contains("QUALIFIED_KHZ=1200000"), "{conf}");
    assert!(!d.join("data/cpu.qualify.run").exists());
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn hot_boards_stop() {
    let d = board("hot");
    fs::write(d.join("sys/class/thermal/thermal_zone0/temp"), "79000\n").unwrap();
    // 79 C is above the limit: the first step stops as too hot, which
    // proves nothing about the chip, so nothing is qualified.
    let (code, out) = run(&d, &["qualify", "--step-seconds", "1", "--temp-limit", "78", "--cool-seconds", "0"]);
    assert_eq!(code, 2, "{out}");
    let conf = read(&d, "data/cpu.conf");
    assert!(conf.contains("QUALIFIED_KHZ=0") && conf.contains("FAILED=1200000:too-hot"), "{conf}");
    fs::remove_dir_all(d).unwrap();
}
