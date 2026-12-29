//! The IIO buffer: the chip's hardware FIFO, read through `/dev/iio:deviceN`.
//!
//! This is how to read the IMU continuously. st_lsm6dsx fills its kernel
//! buffer from the chip's FIFO on the INT1 interrupt (wired on the Arc), so
//! no trigger is set up; each enabled device then yields fixed-size records
//! of its enabled scan elements. The record layout is pure arithmetic over
//! `scan_elements/*_{en,index,type}` ([`ScanLayout`]), decoding a record is
//! pure ([`ScanType::decode`]), and lining the accelerometer's records up
//! with the gyroscope's is pure ([`Pairer`]); only [`Stream`] touches files.

use imu_fusion::Sample;

use crate::iio::IioDevice;
use crate::mount::Mount;
use crate::{Error, Result};

/// How one scan element is stored, from its `_type` file: `le:s16/16>>0`
/// is little-endian, signed, 16 significant bits in 16 stored, no shift.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanType {
    pub big_endian: bool,
    pub signed: bool,
    pub realbits: u32,
    pub storagebits: u32,
    pub repeat: u32,
    pub shift: u32,
}

impl ScanType {
    /// Parse the kernel's `%s:%c%d/%d>>%u` (or `%s:%c%d/%dX%d>>%u` with a repeat).
    pub fn parse(text: &str) -> Result<ScanType> {
        let t = text.trim();
        let bad = || Error::Invalid(format!("scan element type `{t}` is not `le:s16/16>>0`-shaped"));
        let (endian, rest) = t.split_once(':').ok_or_else(bad)?;
        let big_endian = match endian {
            "be" => true,
            "le" => false,
            _ => return Err(bad()),
        };
        let mut chars = rest.chars();
        let signed = match chars.next() {
            Some('s') => true,
            Some('u') => false,
            _ => return Err(bad()),
        };
        let rest = chars.as_str();
        let (bits, shift) = rest.split_once(">>").ok_or_else(bad)?;
        let (realbits, storage) = bits.split_once('/').ok_or_else(bad)?;
        let (storagebits, repeat) = match storage.split_once('X') {
            Some((s, r)) => (s, r.parse().map_err(|_| bad())?),
            None => (storage, 1),
        };
        let st = ScanType {
            big_endian,
            signed,
            realbits: realbits.parse().map_err(|_| bad())?,
            storagebits: storagebits.parse().map_err(|_| bad())?,
            repeat,
            shift: shift.parse().map_err(|_| bad())?,
        };
        let storage_ok = matches!(st.storagebits, 8 | 16 | 32 | 64);
        if !storage_ok || st.realbits == 0 || st.realbits + st.shift > st.storagebits || st.repeat == 0 {
            return Err(bad());
        }
        Ok(st)
    }

    /// Bytes one element takes in a record (all its repeats).
    pub fn bytes(&self) -> usize {
        (self.storagebits / 8 * self.repeat) as usize
    }

    /// The value of the (first) element stored at the start of `b`.
    pub fn decode(&self, b: &[u8]) -> Option<i64> {
        let n = (self.storagebits / 8) as usize;
        let b = b.get(..n)?;
        let mut v: u64 = 0;
        for i in 0..n {
            let byte = if self.big_endian { b[i] } else { b[n - 1 - i] };
            v = (v << 8) | u64::from(byte);
        }
        v >>= self.shift;
        if self.realbits < 64 {
            v &= (1u64 << self.realbits) - 1;
            if self.signed && v & (1u64 << (self.realbits - 1)) != 0 {
                v |= !((1u64 << self.realbits) - 1);
            }
        }
        Some(v as i64)
    }
}

/// One enabled element and where it sits in a record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Element {
    /// `in_accel_x`, `in_timestamp`, …
    pub name: String,
    pub index: u32,
    pub ty: ScanType,
    pub offset: usize,
}

/// The record layout of an IIO buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScanLayout {
    pub elements: Vec<Element>,
    pub record_bytes: usize,
}

impl ScanLayout {
    /// Lay out enabled elements the way the kernel does
    /// (`iio_compute_scan_bytes`): in index order, each aligned to its own
    /// size, the record padded to the largest element.
    pub fn new(mut enabled: Vec<(String, u32, ScanType)>) -> ScanLayout {
        enabled.sort_by_key(|e| e.1);
        let mut offset = 0usize;
        let mut largest = 1usize;
        let mut elements = Vec::with_capacity(enabled.len());
        for (name, index, ty) in enabled {
            let len = ty.bytes().max(1);
            offset = offset.div_ceil(len) * len;
            elements.push(Element { name, index, ty, offset });
            offset += len;
            largest = largest.max(len);
        }
        ScanLayout { elements, record_bytes: offset.div_ceil(largest) * largest }
    }

    /// Read the enabled elements of `dev`'s `scan_elements`.
    pub fn read(dev: &IioDevice) -> Result<ScanLayout> {
        let dir = dev.dir.join("scan_elements");
        let entries = std::fs::read_dir(&dir).map_err(|e| Error::path(&dir, e))?;
        let mut enabled = Vec::new();
        for entry in entries.flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let Some(name) = file.strip_suffix("_en") else { continue };
            let on = std::fs::read_to_string(entry.path()).map_err(|e| Error::path(&entry.path(), e))?;
            if on.trim() != "1" {
                continue;
            }
            let attr = |suffix: &str| {
                let p = dir.join(format!("{name}_{suffix}"));
                std::fs::read_to_string(&p).map_err(|e| Error::path(&p, e))
            };
            let index = attr("index")?
                .trim()
                .parse()
                .map_err(|_| Error::Invalid(format!("{}: bad {name}_index", dir.display())))?;
            enabled.push((name.to_owned(), index, ScanType::parse(&attr("type")?)?));
        }
        Ok(ScanLayout::new(enabled))
    }

    /// Where `name` sits, if it is enabled.
    pub fn find(&self, name: &str) -> Option<&Element> {
        self.elements.iter().find(|e| e.name == name)
    }
}

/// How to turn one device's records into an SI vector.
#[derive(Clone, Debug, PartialEq)]
pub struct VectorDecoder {
    layout: ScanLayout,
    axes: [Element; 3],
    timestamp: Option<Element>,
    /// Per axis: (scale, offset), the IIO `(raw + offset) * scale`.
    scaling: [(f64, f64); 3],
}

impl VectorDecoder {
    /// For the elements `{prefix}_x/_y/_z` (`in_accel`, `in_anglvel`).
    pub fn new(layout: ScanLayout, prefix: &str, scaling: [(f64, f64); 3]) -> Result<VectorDecoder> {
        let axis = |a: &str| {
            layout
                .find(&format!("{prefix}_{a}"))
                .cloned()
                .ok_or_else(|| Error::Invalid(format!("{prefix}_{a} is not enabled in the buffer")))
        };
        let axes = [axis("x")?, axis("y")?, axis("z")?];
        let timestamp = layout.find("in_timestamp").cloned();
        Ok(VectorDecoder { layout, axes, timestamp, scaling })
    }

    pub fn record_bytes(&self) -> usize {
        self.layout.record_bytes
    }

    /// One record: (timestamp in ns if enabled, the vector in SI units).
    pub fn decode(&self, record: &[u8]) -> Option<(Option<i64>, [f32; 3])> {
        if record.len() < self.layout.record_bytes {
            return None;
        }
        let mut v = [0f32; 3];
        for (i, e) in self.axes.iter().enumerate() {
            let raw = e.ty.decode(&record[e.offset..])? as f64;
            let (scale, offset) = self.scaling[i];
            v[i] = ((raw + offset) * scale) as f32;
        }
        let t = match &self.timestamp {
            Some(e) => Some(e.ty.decode(&record[e.offset..])?),
            None => None,
        };
        Some((t, v))
    }
}

/// One IMU sample in the robot frame, with the time the kernel stamped it
/// (nanoseconds on the IIO clock, CLOCK_REALTIME unless changed; only
/// differences mean anything).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TimedSample {
    pub t_ns: Option<i64>,
    pub sample: Sample,
}

/// Lines up the two devices' records: a sample is made for each gyroscope
/// record, with the newest accelerometer reading not later than it. Records
/// without timestamps are taken as they come, accelerometer first.
#[derive(Clone, Debug, Default)]
pub struct Pairer {
    last_accel: Option<[f32; 3]>,
}

impl Pairer {
    /// Merge one batch from each device (sensor frame) into robot-frame samples.
    pub fn merge(
        &mut self,
        mount: &Mount,
        accel: &[(Option<i64>, [f32; 3])],
        gyro: &[(Option<i64>, [f32; 3])],
    ) -> Vec<TimedSample> {
        let mut out = Vec::with_capacity(gyro.len());
        let mut a = accel.iter().peekable();
        for &(tg, g) in gyro {
            // Take every accel record at or before this gyro record (all of
            // them when there are no timestamps to compare).
            while let Some(&&(ta, v)) = a.peek() {
                let due = match (ta, tg) {
                    (Some(ta), Some(tg)) => ta <= tg,
                    _ => true,
                };
                if !due {
                    break;
                }
                self.last_accel = Some(v);
                a.next();
            }
            if let Some(acc) = self.last_accel {
                out.push(TimedSample { t_ns: tg, sample: crate::imu::to_sample(mount, acc, g) });
            }
        }
        // Accel records newer than the last gyro record still count next time.
        if let Some(&(_, v)) = a.last() {
            self.last_accel = Some(v);
        }
        out
    }
}

/// Split complete records off the front of `pending`, keeping a partial tail.
pub fn take_records(pending: &mut Vec<u8>, record_bytes: usize) -> Vec<Vec<u8>> {
    if record_bytes == 0 {
        pending.clear();
        return Vec::new();
    }
    let whole = pending.len() / record_bytes * record_bytes;
    let records = pending[..whole].chunks(record_bytes).map(<[u8]>::to_vec).collect();
    pending.drain(..whole);
    records
}

/// Configure `dev`'s buffer for `{prefix}_x/y/z` plus the timestamp, with
/// every other element off. The buffer must be disabled.
pub fn configure(dev: &IioDevice, prefix: &str, length: u32) -> Result<()> {
    let dir = dev.dir.join("scan_elements");
    let entries = std::fs::read_dir(&dir).map_err(|e| Error::path(&dir, e))?;
    let want: Vec<String> =
        ["x", "y", "z"].iter().map(|a| format!("{prefix}_{a}_en")).chain(["in_timestamp_en".to_owned()]).collect();
    for w in &want[..3] {
        if !dir.join(w).exists() {
            return Err(Error::NotFound(format!("{}: no {w}", dir.display())));
        }
    }
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.ends_with("_en") {
            let on = if want.contains(&file) { "1" } else { "0" };
            std::fs::write(entry.path(), on).map_err(|e| Error::path(&entry.path(), e))?;
        }
    }
    if dev.has("buffer/length") {
        dev.write("buffer/length", &length.to_string())?;
    }
    Ok(())
}

/// The scale and offset for each axis of `prefix`.
pub fn scaling(dev: &IioDevice, prefix: &str) -> Result<[(f64, f64); 3]> {
    Ok([
        crate::iio::axis_scaling(dev, prefix, "x")?,
        crate::iio::axis_scaling(dev, prefix, "y")?,
        crate::iio::axis_scaling(dev, prefix, "z")?,
    ])
}

#[cfg(target_os = "linux")]
pub use stream::Stream;

#[cfg(target_os = "linux")]
mod stream {
    use std::fs::File;
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;
    use std::time::Duration;

    use super::*;
    use crate::imu::Lsm6ds3;

    const O_NONBLOCK: i32 = 0o4000;
    const POLLIN: i16 = 0x001;
    const EINTR: i32 = 4;
    /// Records the kernel buffer holds before the oldest are dropped.
    const BUFFER_LENGTH: u32 = 256;

    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    extern "C" {
        fn poll(fds: *mut PollFd, nfds: std::os::raw::c_ulong, timeout: i32) -> i32;
    }

    /// One device streaming.
    struct Device {
        dev: IioDevice,
        file: File,
        decoder: VectorDecoder,
        pending: Vec<u8>,
    }

    impl Device {
        fn open(dev: &IioDevice, dev_root: &Path, prefix: &str) -> Result<Device> {
            let node = dev_root.join(&dev.node);
            // Opening the character device first claims it (the kernel
            // allows one reader), so a stale buffer left enabled by a killed
            // reader can be switched off and reconfigured safely.
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(O_NONBLOCK)
                .open(&node)
                .map_err(|e| match Error::path(&node, e) {
                    Error::Busy(m) => Error::Busy(format!(
                        "{m}: another program is streaming the IMU (telemetryd, ghostd, another arc-run?)"
                    )),
                    other => other,
                })?;
            dev.write("buffer/enable", "0")?;
            configure(dev, prefix, BUFFER_LENGTH)?;
            let decoder = VectorDecoder::new(ScanLayout::read(dev)?, prefix, scaling(dev, prefix)?)?;
            dev.write("buffer/enable", "1")?;
            Ok(Device { dev: dev.clone(), file, decoder, pending: Vec::new() })
        }

        /// Everything readable now, decoded.
        fn drain(&mut self) -> Result<Vec<(Option<i64>, [f32; 3])>> {
            let mut buf = [0u8; 4096];
            loop {
                match self.file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => self.pending.extend_from_slice(&buf[..n]),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(Error::io(format!("/dev/{}", self.dev.node), e)),
                }
            }
            let records = take_records(&mut self.pending, self.decoder.record_bytes());
            Ok(records.iter().filter_map(|r| self.decoder.decode(r)).collect())
        }
    }

    impl Drop for Device {
        fn drop(&mut self) {
            let _ = self.dev.write("buffer/enable", "0");
        }
    }

    /// The IMU streaming from its FIFO: accelerometer and gyroscope buffers
    /// enabled, read together, paired into robot-frame samples. Dropping it
    /// switches the buffers off again.
    pub struct Stream {
        accel: Device,
        gyro: Device,
        pairer: Pairer,
        mount: Mount,
    }

    impl Stream {
        /// Start streaming `imu`, whose `/dev` nodes are under `dev_root`
        /// (`/dev`). [`Error::Busy`] when another program has it.
        pub fn open(imu: &Lsm6ds3, dev_root: &Path) -> Result<Stream> {
            let accel = Device::open(&imu.accel, dev_root, "in_accel")?;
            let gyro = Device::open(&imu.gyro, dev_root, "in_anglvel")?;
            Ok(Stream { accel, gyro, pairer: Pairer::default(), mount: imu.mount })
        }

        /// Wait up to `timeout` for data, then return every sample that came.
        /// An empty list means nothing arrived in time.
        pub fn read(&mut self, timeout: Duration) -> Result<Vec<TimedSample>> {
            let mut fds = [
                PollFd { fd: self.accel.file.as_raw_fd(), events: POLLIN, revents: 0 },
                PollFd { fd: self.gyro.file.as_raw_fd(), events: POLLIN, revents: 0 },
            ];
            let ms = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
            // SAFETY: two live pollfd structs, matching nfds.
            let n = unsafe { poll(fds.as_mut_ptr(), 2, ms) };
            if n < 0 {
                let e = std::io::Error::last_os_error();
                if e.raw_os_error() == Some(EINTR) {
                    return Ok(Vec::new());
                }
                return Err(Error::io("poll on the IMU buffers", e));
            }
            let a = self.accel.drain()?;
            let g = self.gyro.drain()?;
            Ok(self.pairer.merge(&self.mount, &a, &g))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::iio::fake::FakeRoot;
    use crate::iio::list_devices;

    fn st(t: &str) -> ScanType {
        ScanType::parse(t).unwrap()
    }

    #[test]
    fn scan_types_parse() {
        let s = st("le:s16/16>>0");
        assert_eq!((s.big_endian, s.signed, s.realbits, s.storagebits, s.repeat, s.shift), (false, true, 16, 16, 1, 0));
        let s = st("be:u12/16>>4");
        assert_eq!((s.big_endian, s.signed, s.realbits, s.shift), (true, false, 12, 4));
        assert_eq!(st("le:s16/16X3>>0").bytes(), 6);
        assert_eq!(st("le:s64/64>>0").bytes(), 8);
        for bad in ["", "le:s16", "xx:s16/16>>0", "le:q16/16>>0", "le:s20/16>>0", "le:s16/12>>0", "le:s12/16>>8"] {
            assert!(ScanType::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn decoding_handles_sign_endianness_and_shift() {
        assert_eq!(st("le:s16/16>>0").decode(&[0xFE, 0xFF]), Some(-2));
        assert_eq!(st("be:s16/16>>0").decode(&[0xFF, 0xFE]), Some(-2));
        assert_eq!(st("le:u16/16>>0").decode(&[0xFE, 0xFF]), Some(65534));
        // 12 bits left-justified in 16: 0x800 is -2048.
        assert_eq!(st("be:s12/16>>4").decode(&[0x80, 0x00]), Some(-2048));
        assert_eq!(st("be:u12/16>>4").decode(&[0x80, 0x0F]), Some(0x800));
        assert_eq!(st("le:s64/64>>0").decode(&(-5i64).to_le_bytes()), Some(-5));
        assert_eq!(st("le:s16/16>>0").decode(&[1]), None);
    }

    #[test]
    fn the_layout_matches_the_kernels() {
        // st_lsm6dsx: x, y, z (s16) at 0, 2, 4; the s64 timestamp aligned to 8.
        let l = ScanLayout::new(vec![
            ("in_timestamp".into(), 3, st("le:s64/64>>0")),
            ("in_accel_z".into(), 2, st("le:s16/16>>0")),
            ("in_accel_x".into(), 0, st("le:s16/16>>0")),
            ("in_accel_y".into(), 1, st("le:s16/16>>0")),
        ]);
        let at: Vec<_> = l.elements.iter().map(|e| (e.name.as_str(), e.offset)).collect();
        assert_eq!(at, vec![("in_accel_x", 0), ("in_accel_y", 2), ("in_accel_z", 4), ("in_timestamp", 8)]);
        assert_eq!(l.record_bytes, 16);
        // Without the timestamp: 6 bytes, padded to the 2-byte element.
        let l = ScanLayout::new(vec![
            ("a".into(), 0, st("le:s16/16>>0")),
            ("b".into(), 1, st("le:s16/16>>0")),
            ("c".into(), 2, st("le:s16/16>>0")),
        ]);
        assert_eq!(l.record_bytes, 6);
        // A byte then a word: the word is aligned, the record padded to 4.
        let l = ScanLayout::new(vec![("a".into(), 0, st("le:u8/8>>0")), ("b".into(), 1, st("le:u32/32>>0"))]);
        assert_eq!((l.elements[1].offset, l.record_bytes), (4, 8));
    }

    fn accel_record(x: i16, y: i16, z: i16, t: i64) -> Vec<u8> {
        let mut r = Vec::new();
        for v in [x, y, z] {
            r.extend_from_slice(&v.to_le_bytes());
        }
        r.extend_from_slice(&[0, 0]);
        r.extend_from_slice(&t.to_le_bytes());
        r
    }

    /// A buffer-capable device in the fake tree, as st_lsm6dsx lays it out.
    fn with_scan_elements(f: &FakeRoot, node: &str, prefix: &str) {
        let s = format!("sys/bus/iio/devices/{node}/scan_elements");
        let mut files = Vec::new();
        for (i, a) in ["x", "y", "z"].iter().enumerate() {
            files.push((format!("{s}/{prefix}_{a}_en"), "0\n".to_owned()));
            files.push((format!("{s}/{prefix}_{a}_index"), format!("{i}\n")));
            files.push((format!("{s}/{prefix}_{a}_type"), "le:s16/16>>0\n".to_owned()));
        }
        files.push((format!("{s}/in_timestamp_en"), "0\n".to_owned()));
        files.push((format!("{s}/in_timestamp_index"), "3\n".to_owned()));
        files.push((format!("{s}/in_timestamp_type"), "le:s64/64>>0\n".to_owned()));
        files.push((format!("sys/bus/iio/devices/{node}/buffer/length"), "1\n".to_owned()));
        files.push((format!("sys/bus/iio/devices/{node}/buffer/enable"), "0\n".to_owned()));
        let refs: Vec<(&str, &str)> = files.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
        f.files(&refs);
    }

    #[test]
    fn configure_then_decode_against_a_fake_tree() {
        let f = FakeRoot::new();
        f.lsm6ds3_at_rest("iio:device0", "iio:device1");
        with_scan_elements(&f, "iio:device0", "in_accel");
        let dev = list_devices(&f.path("sys")).unwrap().remove(0);
        configure(&dev, "in_accel", 256).unwrap();
        assert_eq!(f.read("sys/bus/iio/devices/iio:device0/scan_elements/in_accel_y_en"), "1");
        assert_eq!(f.read("sys/bus/iio/devices/iio:device0/scan_elements/in_timestamp_en"), "1");
        assert_eq!(f.read("sys/bus/iio/devices/iio:device0/buffer/length"), "256");
        let dec = VectorDecoder::new(ScanLayout::read(&dev).unwrap(), "in_accel", scaling(&dev, "in_accel").unwrap())
            .unwrap();
        assert_eq!(dec.record_bytes(), 16);
        let (t, v) = dec.decode(&accel_record(0, -100, 16393, 1_000_000)).unwrap();
        assert_eq!(t, Some(1_000_000));
        assert!((v[2] - 9.803).abs() < 0.01 && (v[1] + 0.0598).abs() < 1e-4, "{v:?}");
        assert!(dec.decode(&[0u8; 8]).is_none());
        // A gyro prefix on the accel device is not enabled: a clear error.
        assert!(VectorDecoder::new(ScanLayout::read(&dev).unwrap(), "in_anglvel", [(1.0, 0.0); 3]).is_err());
    }

    #[test]
    fn records_split_and_keep_a_partial_tail() {
        let mut p: Vec<u8> = (0..40).collect();
        let r = take_records(&mut p, 16);
        assert_eq!(r.len(), 2);
        assert_eq!(r[1][0], 16);
        assert_eq!(p, (32..40).collect::<Vec<u8>>());
        assert!(take_records(&mut p, 16).is_empty());
    }

    /// The kernel hands out whole records (st_lsm6dsx sorts the chip's FIFO
    /// pattern, gyro then accel, into the two devices' buffers), but a
    /// read() may end mid-record. Records split anywhere must come back in
    /// step: every gyro value exactly what was written, in order.
    #[test]
    fn gyro_records_read_in_odd_pieces_stay_aligned() {
        let ty = |t: &str| ScanType::parse(t).unwrap();
        let layout = ScanLayout::new(vec![
            ("in_anglvel_x".into(), 0, ty("le:s16/16>>0")),
            ("in_anglvel_y".into(), 1, ty("le:s16/16>>0")),
            ("in_anglvel_z".into(), 2, ty("le:s16/16>>0")),
            ("in_timestamp".into(), 3, ty("le:s64/64>>0")),
        ]);
        assert_eq!(layout.record_bytes, 16, "6 bytes of axes, padded to 8, then the timestamp");
        let scale = 0.000610865; // ±1000 °/s
        let dec = VectorDecoder::new(layout, "in_anglvel", [(scale, 0.0); 3]).unwrap();
        let mut stream = Vec::new();
        let mut want = Vec::new();
        for k in 0..100i64 {
            let v = [(k * 37 % 2000 - 1000) as i16, -(k as i16) * 11, i16::MAX - k as i16];
            for x in v {
                stream.extend_from_slice(&x.to_le_bytes());
            }
            stream.extend_from_slice(&[0, 0]);
            stream.extend_from_slice(&(1_000_000 + k * 2_403_846).to_le_bytes());
            want.push((1_000_000 + k * 2_403_846, v));
        }
        let mut pending = Vec::new();
        let mut got = Vec::new();
        let mut at = 0;
        for piece in [7, 13, 1, 30, 16, 5, 64, 3].iter().cycle() {
            if at >= stream.len() {
                break;
            }
            let end = (at + piece).min(stream.len());
            pending.extend_from_slice(&stream[at..end]);
            at = end;
            got.extend(take_records(&mut pending, dec.record_bytes()).iter().filter_map(|r| dec.decode(r)));
        }
        assert!(pending.is_empty());
        assert_eq!(got.len(), want.len());
        for ((t, v), (wt, wv)) in got.iter().zip(&want) {
            assert_eq!(*t, Some(*wt));
            for i in 0..3 {
                assert!((f64::from(v[i]) - f64::from(wv[i]) * scale).abs() < 1e-6, "{v:?} {wv:?}");
            }
        }
    }

    #[test]
    fn pairing_uses_the_newest_accel_not_after_each_gyro() {
        let mut p = Pairer::default();
        let m = Mount::IDENTITY;
        let accel = [(Some(10), [1.0, 0.0, 9.8]), (Some(20), [2.0, 0.0, 9.8]), (Some(35), [3.0, 0.0, 9.8])];
        let gyro = [(Some(5), [0.0, 0.0, 0.1]), (Some(15), [0.0, 0.0, 0.2]), (Some(30), [0.0, 0.0, 0.3])];
        let out = p.merge(&m, &accel, &gyro);
        // The gyro record at t=5 has no accel yet: no sample.
        assert_eq!(out.len(), 2);
        assert_eq!((out[0].t_ns, out[0].sample.lin_acc.x, out[0].sample.ang_vel.z), (Some(15), 1.0, 0.2));
        assert_eq!((out[1].t_ns, out[1].sample.lin_acc.x), (Some(30), 2.0));
        // The accel at t=35 carries over to the next batch.
        let out = p.merge(&m, &[], &[(Some(40), [0.0; 3])]);
        assert_eq!(out[0].sample.lin_acc.x, 3.0);
    }

    #[test]
    fn pairing_without_timestamps_and_with_a_mount() {
        let mut p = Pairer::default();
        let m = Mount::parse("-y,x,z").unwrap();
        let out = p.merge(&m, &[(None, [0.0, 1.0, 9.8])], &[(None, [0.5, 0.0, 0.0]), (None, [0.0, 0.0, 1.0])]);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].sample.lin_acc.x, -1.0);
        assert_eq!(out[0].sample.ang_vel.y, 0.5);
        assert_eq!(out[1].sample.ang_vel.z, 1.0);
    }
}
