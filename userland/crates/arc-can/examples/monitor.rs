//! 监听一个 CAN 接口并打印每一帧（含 FRC ID 解析）。
//!
//! 用法（板子上）：
//! ```sh
//! cargo run --example monitor -- can0
//! ```
//!
//! 用 cansend 喂一帧测试（29-bit 扩展帧，Team Use 传感器姿态帧示例见 README）：
//! ```sh
//! cansend can0 123#DEADBEEF
//! ```

use std::env;
use std::process::exit;

use arc_can::{CanFrame, CanId, CanSocket};

fn main() {
    let iface = env::args().nth(1).unwrap_or_else(|| {
        eprintln!("usage: monitor <interface>");
        exit(2);
    });

    let sock = match CanSocket::open(&iface) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("open {iface}: {e}");
            exit(1);
        }
    };

    eprintln!("listening on {iface} (Ctrl-C to stop)");

    let mut frame = CanFrame::new(0, &[]);
    loop {
        if let Err(e) = sock.recv(&mut frame) {
            eprintln!("recv: {e}");
            continue;
        }
        let id = CanId::decode(frame.id);
        let data: String = frame.data[..frame.len as usize]
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<Vec<_>>()
            .join(" ");
        println!(
            "id=0x{:08X} dt={} mfr={} class={}.{} dev={} fd={} len={} [{data}]",
            frame.id,
            id.device_type,
            id.manufacturer,
            id.api_class,
            id.api_index,
            id.device_id,
            frame.is_fd(),
            frame.len,
        );
    }
}
