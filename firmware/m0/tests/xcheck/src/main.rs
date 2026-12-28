//! Reads the frames the C codec (firmware/m0/app/proto.c) produced for the
//! shared test vectors and checks, for every one, that
//!   1. m0-link decodes the C bytes into exactly the message the C side meant;
//!   2. m0-link encodes that message into exactly the C bytes.
//! Usage: m0-xcheck <vectors.txt>   (written by `test_proto --emit`)

use m0_link::*;
use std::collections::HashMap;

fn expected() -> Vec<(&'static str, u16, Msg)> {
    vec![
        ("start_acq", 0, Msg::StartAcq(StartAcq { sources: 0x03, imu_hz: 0xFF, enc_mode: 2, reserved: 0 })),
        ("stop", 1, Msg::Stop),
        ("config", 2, Msg::Config(ImuConfig {
            imu_odr: 7, fs_accel: 2, fs_gyro: 3, imu_lpf: 1,
            enc_mask: 0x0F, telemetry_hz: 10, reserved0: 0, reserved1: 0,
        })),
        ("ack", 3, Msg::Ack(Ack { acked_type: 0x03, status: 0, seq_echo: 7 })),
        ("time_sync", 4, Msg::TimeSync(TimeSync { t_a7_ns: 1_700_000_000_123_456_789, t_m0_echo: 99 })),
        ("ping", 5, Msg::Ping),
        ("imu_sample", 42, Msg::ImuSample(ImuSample {
            t_m0_us: 0xDEAD_BEEF, seq: 0x1234,
            accel_x: 9807, accel_y: -100, accel_z: 100000,
            gyro_x: 100000, gyro_y: -250000, gyro_z: 50000,
            temp_c: 3150, flags: 3,
        })),
        ("encoder_tick", 7, Msg::EncoderTick(EncoderTick {
            t_m0_us: 1, encoder_id: 2, flags: 1, delta: -3, position: 4, period_us: 5,
        })),
        ("telemetry", 8, Msg::Telemetry(Telemetry {
            t_m0_us: 1, state: 1, imu_hz: 200, enc_hz: 50, cpu_load_pct: 60,
            dropped: 2, overrun: 3, temp_m0_c: -32768,
        })),
        ("error", 9, Msg::Error(ErrorReport { t_m0_us: 1, code: 0x01, sub: 0, detail: 0x6A })),
        // ACK_M0 (0x85): m0-link decodes it into Msg::Ack, but encodes every
        // Msg::Ack as type 0x04, so only the decode direction can be checked.
        ("ack_m0", 10, Msg::Ack(Ack { acked_type: 0x01, status: 2, seq_echo: 0xBEEF })),
        ("time_sync_resp", 0xFFFF, Msg::TimeSyncResp(TimeSyncResp { t_m0_us: 123, t_a7_echo: 456 })),
    ]
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: m0-xcheck <vectors.txt>");
    let text = std::fs::read_to_string(&path).expect("read vectors");
    let c_frames: HashMap<&str, Vec<u8>> = text
        .lines()
        .filter_map(|l| l.split_once(' '))
        .map(|(n, h)| (n, unhex(h.trim())))
        .collect();

    let mut failed = 0;
    let mut checked = 0;
    for (name, seq, msg) in expected() {
        let Some(c) = c_frames.get(name) else {
            eprintln!("{name}: missing from {path}");
            failed += 1;
            continue;
        };
        match decode(c) {
            Ok(f) if f.seq == seq && f.msg == msg => {}
            other => {
                eprintln!("{name}: m0-link decoded the C frame as {other:?}, expected seq {seq} {msg:?}");
                failed += 1;
            }
        }
        checked += 1;
        if name != "ack_m0" {
            let r = encode(&msg, seq).expect("encode");
            if &r != c {
                eprintln!("{name}: bytes differ\n  C:    {c:02x?}\n  Rust: {r:02x?}");
                failed += 1;
            }
            checked += 1;
        }
    }
    if crc16_ccitt(b"123456789") != 0x29B1 {
        eprintln!("m0-link CRC check value wrong");
        failed += 1;
    }
    checked += 1;
    println!("m0-xcheck: {checked} checks, {failed} failed");
    std::process::exit(if failed == 0 { 0 } else { 1 });
}
