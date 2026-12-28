//! candump's log format (`candump -l`), written and read, so a capture from
//! the Arc opens in can-utils, SavvyCAN or cantools, and a log from any of
//! them replays into the [`Sniffer`](crate::sniff::Sniffer).
//!
//! ```text
//! (1700000000.123456) can0 0A040001#DEADBEEF        classic, 29-bit id
//! (1700000000.123789) can0 0A080400##100112233      FD: `##`, one flag digit, data
//! (1700000000.124000) can0 123#                     11-bit id, no data
//! ```
//!
//! The flag digit is the kernel's `canfd_frame.flags` low nibble (1 = BRS,
//! 2 = ESI, 4 = FDF), as can-utils prints it. A remote frame (`#R`) is read as
//! a frame without data: this crate's [`CanFrame`] has no RTR flag.

use std::fmt::Write as _;
use std::io::{self, BufRead};

use crate::sniff::{FrameSource, TimedFrame};
use crate::socketcan::{CanFrame, CANFD_FDF};

/// One line of a candump log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CandumpLine {
    /// Microseconds since the Unix epoch.
    pub ts_us: u64,
    pub iface: String,
    pub frame: CanFrame,
}

/// Why a line is not a candump line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError(pub String);

impl std::fmt::Display for ParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ParseError {}

fn err<T>(msg: impl Into<String>) -> Result<T, ParseError> {
    Err(ParseError(msg.into()))
}

/// `(seconds.micros) iface ID#DATA`, or `ID##<flag>DATA` for a CAN FD frame.
/// The id is always written as 8 hex digits: every frame this crate sees is
/// a 29-bit FRC frame.
pub fn format(ts_us: u64, iface: &str, frame: &CanFrame) -> String {
    let len = (frame.len as usize).min(64);
    let mut out = String::with_capacity(40 + 2 * len);
    let _ = write!(out, "({}.{:06}) {iface} {:08X}#", ts_us / 1_000_000, ts_us % 1_000_000, frame.id);
    if frame.is_fd() {
        let _ = write!(out, "#{:X}", frame.flags & 0x0F);
    }
    for b in &frame.data[..len] {
        let _ = write!(out, "{b:02X}");
    }
    out
}

/// Read one log line. Anything after the frame (some tools add a direction
/// or a comment) is ignored.
pub fn parse(line: &str) -> Result<CandumpLine, ParseError> {
    let mut words = line.split_whitespace();
    let (Some(stamp), Some(iface), Some(body)) = (words.next(), words.next(), words.next()) else {
        return err(format!("expected `(time) iface ID#DATA`, got `{}`", line.trim()));
    };
    let ts_us = parse_stamp(stamp)?;
    let frame = parse_body(body)?;
    Ok(CandumpLine { ts_us, iface: iface.to_owned(), frame })
}

fn parse_stamp(stamp: &str) -> Result<u64, ParseError> {
    let Some(inner) = stamp.strip_prefix('(').and_then(|s| s.strip_suffix(')')) else {
        return err(format!("timestamp `{stamp}` is not `(seconds.micros)`"));
    };
    let (secs, frac) = inner.split_once('.').unwrap_or((inner, ""));
    let bad = || ParseError(format!("timestamp `{stamp}` is not a number"));
    if secs.is_empty() || frac.len() > 9 || !frac.bytes().all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let secs: u64 = secs.parse().map_err(|_| bad())?;
    // Any number of fraction digits; keep microseconds.
    let mut micros = 0u64;
    for (i, d) in frac.bytes().take(6).enumerate() {
        micros += (d - b'0') as u64 * 10u64.pow(5 - i as u32);
    }
    secs.checked_mul(1_000_000).and_then(|s| s.checked_add(micros)).ok_or_else(bad)
}

fn parse_body(body: &str) -> Result<CanFrame, ParseError> {
    let Some((id_text, rest)) = body.split_once('#') else {
        return err(format!("`{body}` has no `#`"));
    };
    // 3 digits = 11-bit, 8 = 29-bit; both are kept as the id they spell.
    if !(id_text.len() == 3 || id_text.len() == 8) {
        return err(format!("id `{id_text}` is neither 3 nor 8 hex digits"));
    }
    let id = u32::from_str_radix(id_text, 16).map_err(|_| ParseError(format!("id `{id_text}` is not hex")))?;
    if id > 0x1FFF_FFFF {
        return err(format!("id `{id_text}` is wider than 29 bits"));
    }
    let (fd_flags, data_text) = match rest.strip_prefix('#') {
        Some(fd) => {
            let mut chars = fd.chars();
            let flag = chars.next().and_then(|c| c.to_digit(16));
            let Some(flag) = flag else {
                return err(format!("CAN FD frame `{body}` has no flag digit after `##`"));
            };
            (Some(flag as u8), chars.as_str())
        }
        None => (None, rest),
    };
    if fd_flags.is_none() && data_text.starts_with(['R', 'r']) {
        return Ok(CanFrame::new(id, &[])); // remote frame: no data
    }
    let data_text: String = data_text.chars().filter(|c| *c != '.').collect();
    if !data_text.len().is_multiple_of(2) {
        return err(format!("data `{data_text}` has an odd number of hex digits"));
    }
    let max = if fd_flags.is_some() { 64 } else { 8 };
    if data_text.len() / 2 > max {
        return err(format!("{} data bytes; at most {max}", data_text.len() / 2));
    }
    let mut data = Vec::with_capacity(data_text.len() / 2);
    for pair in data_text.as_bytes().chunks(2) {
        let hex = std::str::from_utf8(pair).unwrap_or("??");
        data.push(u8::from_str_radix(hex, 16).map_err(|_| ParseError(format!("data byte `{hex}` is not hex")))?);
    }
    let mut frame = CanFrame::new(id, &data);
    if let Some(flags) = fd_flags {
        // A `##` frame is FD whatever its length: mark it so it stays FD.
        frame.flags = flags | CANFD_FDF;
    }
    Ok(frame)
}

/// A candump log as a [`FrameSource`]: one frame per line, blank lines and
/// `#` / `;` comments skipped. A line that does not parse is an
/// `InvalidData` error naming its line number.
pub struct CandumpReader<R> {
    input: R,
    line: String,
    line_no: usize,
}

impl<R: BufRead> CandumpReader<R> {
    pub fn new(input: R) -> Self {
        Self { input, line: String::new(), line_no: 0 }
    }

    /// The next line's full contents, interface included.
    pub fn next_line(&mut self) -> io::Result<Option<CandumpLine>> {
        loop {
            self.line.clear();
            if self.input.read_line(&mut self.line)? == 0 {
                return Ok(None);
            }
            self.line_no += 1;
            let text = self.line.trim();
            if text.is_empty() || text.starts_with('#') || text.starts_with(';') {
                continue;
            }
            return parse(text)
                .map(Some)
                .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("line {}: {e}", self.line_no)));
        }
    }
}

impl<R: BufRead> FrameSource for CandumpReader<R> {
    fn next_frame(&mut self) -> io::Result<Option<TimedFrame>> {
        Ok(self.next_line()?.map(|l| TimedFrame { ts_us: l.ts_us, frame: l.frame }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::socketcan::CANFD_BRS;

    #[test]
    fn classic_frame_round_trip() {
        let f = CanFrame::new(0x0A04_0001, &[0xDE, 0xAD, 0xBE, 0xEF]);
        let line = format(1_700_000_000_123_456, "can0", &f);
        assert_eq!(line, "(1700000000.123456) can0 0A040001#DEADBEEF");
        let back = parse(&line).unwrap();
        assert_eq!(back, CandumpLine { ts_us: 1_700_000_000_123_456, iface: "can0".into(), frame: f });
    }

    #[test]
    fn fd_frame_round_trip() {
        let mut f = CanFrame::new(0x0A08_0400, &[0x11; 12]);
        f.flags = CANFD_BRS | CANFD_FDF;
        let line = format(5, "can1", &f);
        assert_eq!(line, format!("(0.000005) can1 0A080400##5{}", "11".repeat(12)));
        assert_eq!(parse(&line).unwrap().frame, f);
        // A short FD frame stays FD after the round trip.
        let mut short = CanFrame::new(1, &[1, 2]);
        short.flags = CANFD_BRS;
        let back = parse(&format(0, "can0", &short)).unwrap().frame;
        assert!(back.is_fd());
        assert_eq!(back.flags, CANFD_BRS | CANFD_FDF);
    }

    #[test]
    fn fd_frames_of_every_kind_round_trip() {
        use crate::socketcan::CANFD_ESI;
        // 64 bytes, BRS and ESI: flag digit 7 (BRS | ESI | FDF).
        let data: Vec<u8> = (0..64).collect();
        let mut big = CanFrame::new_fd(0x1FFF_FFFF, &data, true);
        big.flags |= CANFD_ESI;
        let line = format(1, "can0", &big);
        assert!(line.contains("1FFFFFFF##7000102"), "{line}");
        assert!(line.ends_with("3D3E3F"));
        assert_eq!(parse(&line).unwrap().frame, big);
        // FD without BRS (flag 4 = FDF only), and an empty FD frame.
        for f in [CanFrame::new_fd(0x0A08_0400, &[0xAB; 20], false), CanFrame::new_fd(5, &[], true)] {
            let back = parse(&format(0, "can0", &f)).unwrap().frame;
            assert_eq!(back, f);
            assert!(back.is_fd());
        }
        assert_eq!(format(0, "can0", &CanFrame::new_fd(5, &[], false)), "(0.000000) can0 00000005##4");
    }

    #[test]
    fn can_utils_fd_lines_parse() {
        // As can-utils' candump -l writes them (flags without FDF, as older
        // kernels report), and with dots, as cansend takes them.
        let l = parse("(1700000000.000001) can0 0A080400##1000102030405060708090A0B").unwrap();
        assert_eq!((l.frame.len, l.frame.flags), (12, CANFD_BRS | CANFD_FDF));
        let l = parse("(1.0) can0 123##0.11.22.33").unwrap();
        assert_eq!((l.frame.id, l.frame.len, l.frame.flags), (0x123, 3, CANFD_FDF));
        assert!(l.frame.is_fd(), "an FD frame without BRS is still FD");
        // More than 64 bytes is not CAN FD.
        assert!(parse(&format!("(1.0) can0 123##1{}", "00".repeat(65))).is_err());
        assert!(parse("(1.0) can0 123##G00").is_err());
    }

    #[test]
    fn other_tools_lines_parse() {
        let l = parse("(1.5) vcan0 123#R extra words").unwrap();
        assert_eq!((l.ts_us, l.frame.id, l.frame.len), (1_500_000, 0x123, 0));
        let l = parse("(0.000001) can0 1FFFFFFF#").unwrap();
        assert_eq!((l.frame.id, l.frame.len), (0x1FFF_FFFF, 0));
        let l = parse("(2.1234567) can0 00000001#01.02").unwrap();
        assert_eq!((l.ts_us, &l.frame.data[..2]), (2_123_456, &[1u8, 2][..]));
    }

    #[test]
    fn bad_lines_are_errors() {
        for bad in [
            "",
            "can0 123#00",
            "(x) can0 123#00",
            "(1.0) can0 12#00",
            "(1.0) can0 123:00",
            "(1.0) can0 123#0",
            "(1.0) can0 123#GG",
            "(1.0) can0 123#000000000000000000",
            "(1.0) can0 FFFFFFFF#",
            "(1.0) can0 123##",
        ] {
            assert!(parse(bad).is_err(), "{bad:?} should not parse");
        }
    }

    #[test]
    fn the_reader_skips_comments_and_names_bad_lines() {
        let log = "# capture\n\n(1.000000) can0 00000001#01\n(2.000000) can0 00000002#02\nnonsense\n";
        let mut r = CandumpReader::new(log.as_bytes());
        assert_eq!(r.next_frame().unwrap().unwrap().ts_us, 1_000_000);
        assert_eq!(r.next_frame().unwrap().unwrap().frame.id, 2);
        let e = r.next_frame().unwrap_err();
        assert!(e.to_string().starts_with("line 5:"), "{e}");
        assert!(r.next_frame().unwrap().is_none());
    }
}
