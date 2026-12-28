//! AES-256 ECB encryption throughput: the kernel's `ecb(aes)` through
//! AF_ALG versus `neon-dsp`'s software AES.
//!
//! The Cortex-A7 has no AES instructions. "Hardware AES" on the RK3506 can
//! only mean Rockchip's crypto engine, reached through the kernel crypto API.
//! The kernel serves `ecb(aes)` from whichever driver has the highest
//! priority — the engine's driver when it is loaded, otherwise the kernel's
//! own software `aes-generic`/`aes-arm`. So this module reads `/proc/crypto`,
//! binds AF_ALG to one named driver, and labels the result by what that
//! driver is: `aes_hw` only for a driver that is not a known software one,
//! `aes_kernel_sw` otherwise. The driver name is always in the note.
//!
//! Two bugs in the first version, fixed here: the operation (encrypt or
//! decrypt) is not a socket option but a control message on `sendmsg`
//! (`setsockopt(ALG_SET_OP)` fails with ENOPROTOOPT, and a plain `write`
//! with no control message *decrypts*: the kernel's default is
//! `ALG_OP_DECRYPT = 0`); and the whole 1 MiB went in one `write`, larger
//! than the socket's send buffer, which blocks forever because nothing reads
//! until the write returns. Requests are now 16 KiB.

use std::hint::black_box;
use std::time::{Duration, Instant};

use crate::BenchResult;

/// An AES-256 ECB implementation to measure.
pub trait CryptoBackend {
    /// Short description, for the result's note.
    fn describe(&self) -> String;
    /// AES-256 ECB encryption; `None` when `data` is not whole blocks or the
    /// backend failed.
    fn encrypt_ecb(&mut self, data: &[u8]) -> Option<Vec<u8>>;
    /// AES-256 ECB decryption; `None` as for [`encrypt_ecb`](Self::encrypt_ecb).
    fn decrypt_ecb(&mut self, data: &[u8]) -> Option<Vec<u8>>;
}

/// `neon-dsp`'s table-driven AES-256: scalar SubBytes/ShiftRows/MixColumns,
/// NEON only for the 16-byte AddRoundKey XOR.
pub struct SoftwareAes(neon_dsp::Aes);

impl SoftwareAes {
    pub fn new(key: &[u8; 32]) -> Self {
        SoftwareAes(neon_dsp::Aes::aes256(*key))
    }
}

impl CryptoBackend for SoftwareAes {
    fn describe(&self) -> String {
        "neon-dsp 软件 AES-256 (查表; 仅 AddRoundKey 用 NEON)".into()
    }
    fn encrypt_ecb(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        self.0.encrypt_ecb(data)
    }
    fn decrypt_ecb(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        self.0.decrypt_ecb(data)
    }
}

/// One `skcipher` implementation of `ecb(aes)` listed in `/proc/crypto`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KernelAesDriver {
    pub driver: String,
    pub priority: i64,
}

impl KernelAesDriver {
    /// Whether this is one of the kernel's software (CPU) implementations
    /// rather than a crypto engine's driver.
    pub fn is_software(&self) -> bool {
        const SOFTWARE: [&str; 7] = ["generic", "aes-arm", "neonbs", "fixed-time", "aes-asm", "aesni", "-ce"];
        SOFTWARE.iter().any(|s| self.driver.contains(s))
    }
}

/// The `ecb(aes)` skcipher drivers in a `/proc/crypto` listing, best
/// (highest priority) first. Internal-only and self-test-failed entries are
/// left out: AF_ALG cannot use them.
pub fn ecb_aes_drivers(proc_crypto: &str) -> Vec<KernelAesDriver> {
    let mut out = Vec::new();
    for block in proc_crypto.split("\n\n") {
        let mut name = None;
        let mut driver = None;
        let mut priority = 0i64;
        let mut ty = None;
        let mut internal = false;
        let mut selftest_ok = true;
        for line in block.lines() {
            let Some((k, v)) = line.split_once(':') else { continue };
            let (k, v) = (k.trim(), v.trim());
            match k {
                "name" => name = Some(v),
                "driver" => driver = Some(v),
                "priority" => priority = v.parse().unwrap_or(0),
                "type" => ty = Some(v),
                "internal" => internal = v == "yes",
                "selftest" => selftest_ok = v == "passed",
                _ => {}
            }
        }
        if name == Some("ecb(aes)") && ty == Some("skcipher") && !internal && selftest_ok {
            if let Some(d) = driver {
                out.push(KernelAesDriver { driver: d.to_string(), priority });
            }
        }
    }
    out.sort_by_key(|d| std::cmp::Reverse(d.priority));
    out
}

#[cfg(target_os = "linux")]
mod afalg {
    //! The kernel crypto API's AF_ALG socket, for one `skcipher` driver.

    use std::io;
    use std::mem;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::raw::{c_int, c_void};

    // <linux/if_alg.h>
    const AF_ALG: c_int = 38;
    const SOL_ALG: c_int = 279;
    const ALG_SET_KEY: c_int = 1;
    const ALG_SET_OP: c_int = 3;
    const ALG_OP_DECRYPT: u32 = 0;
    const ALG_OP_ENCRYPT: u32 = 1;

    /// Bytes per request: well under any socket send buffer.
    pub const CHUNK: usize = 16 * 1024;

    #[repr(C)]
    struct SockAddrAlg {
        salg_family: u16,
        salg_type: [u8; 14],
        salg_feat: u32,
        salg_mask: u32,
        salg_name: [u8; 64],
    }

    fn check(r: c_int) -> io::Result<c_int> {
        if r < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(r)
        }
    }

    /// An operation socket with the key set, bound to one driver.
    pub struct AlgOp {
        op: OwnedFd,
    }

    impl AlgOp {
        pub fn open(driver: &str, key: &[u8]) -> io::Result<AlgOp> {
            if driver.len() >= 64 {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "driver name too long"));
            }
            let mut sa = SockAddrAlg {
                salg_family: AF_ALG as u16,
                salg_type: [0; 14],
                salg_feat: 0,
                salg_mask: 0,
                salg_name: [0; 64],
            };
            sa.salg_type[..8].copy_from_slice(b"skcipher");
            sa.salg_name[..driver.len()].copy_from_slice(driver.as_bytes());

            // SAFETY: plain socket calls on descriptors this function owns;
            // every pointer passed points at a live local of the stated size.
            unsafe {
                let tfm = OwnedFd::from_raw_fd(check(libc::socket(
                    AF_ALG,
                    libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC,
                    0,
                ))?);
                check(libc::bind(
                    tfm.as_raw_fd(),
                    &sa as *const SockAddrAlg as *const libc::sockaddr,
                    mem::size_of::<SockAddrAlg>() as libc::socklen_t,
                ))?;
                check(libc::setsockopt(
                    tfm.as_raw_fd(),
                    SOL_ALG,
                    ALG_SET_KEY,
                    key.as_ptr() as *const c_void,
                    key.len() as libc::socklen_t,
                ))?;
                let op = OwnedFd::from_raw_fd(check(libc::accept4(
                    tfm.as_raw_fd(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    libc::SOCK_CLOEXEC,
                ))?);
                // A hung engine must not hang the caller: bound every wait.
                let tv = libc::timeval { tv_sec: 2, tv_usec: 0 };
                for opt in [libc::SO_RCVTIMEO, libc::SO_SNDTIMEO] {
                    check(libc::setsockopt(
                        op.as_raw_fd(),
                        libc::SOL_SOCKET,
                        opt,
                        &tv as *const libc::timeval as *const c_void,
                        mem::size_of::<libc::timeval>() as libc::socklen_t,
                    ))?;
                }
                Ok(AlgOp { op })
            }
        }

        /// Encrypts or decrypts `input` (whole blocks) into `out` (same
        /// length), one `CHUNK`-sized request at a time.
        pub fn crypt(&self, input: &[u8], out: &mut [u8], encrypt: bool) -> io::Result<()> {
            assert_eq!(input.len(), out.len());
            let op: u32 = if encrypt { ALG_OP_ENCRYPT } else { ALG_OP_DECRYPT };
            for (src, dst) in input.chunks(CHUNK).zip(out.chunks_mut(CHUNK)) {
                self.send(src, op)?;
                let mut got = 0;
                while got < dst.len() {
                    // SAFETY: reading into the unfilled tail of `dst`.
                    let n = unsafe {
                        libc::read(self.op.as_raw_fd(), dst[got..].as_mut_ptr() as *mut c_void, dst.len() - got)
                    };
                    if n < 0 {
                        return Err(io::Error::last_os_error());
                    }
                    if n == 0 {
                        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "AF_ALG returned no data"));
                    }
                    got += n as usize;
                }
            }
            Ok(())
        }

        /// One `sendmsg` carrying `data` and the operation as an
        /// `ALG_SET_OP` control message; no MSG_MORE, so it is a complete
        /// request.
        fn send(&self, data: &[u8], op: u32) -> io::Result<()> {
            // Room for one cmsghdr + a u32, 8-byte aligned.
            let mut cbuf = [0u64; 4];
            // SAFETY: CMSG_* compute sizes and walk the control buffer we
            // own; the buffer is large enough for CMSG_SPACE(4) (asserted).
            unsafe {
                let space = libc::CMSG_SPACE(mem::size_of::<u32>() as u32) as usize;
                assert!(space <= mem::size_of_val(&cbuf));
                let mut iov = libc::iovec { iov_base: data.as_ptr() as *mut c_void, iov_len: data.len() };
                let mut msg: libc::msghdr = mem::zeroed();
                msg.msg_iov = &mut iov;
                msg.msg_iovlen = 1;
                msg.msg_control = cbuf.as_mut_ptr() as *mut c_void;
                msg.msg_controllen = space as _;
                let c = libc::CMSG_FIRSTHDR(&msg);
                (*c).cmsg_level = SOL_ALG;
                (*c).cmsg_type = ALG_SET_OP;
                (*c).cmsg_len = libc::CMSG_LEN(mem::size_of::<u32>() as u32) as _;
                std::ptr::write_unaligned(libc::CMSG_DATA(c) as *mut u32, op);
                let n = libc::sendmsg(self.op.as_raw_fd(), &msg, 0);
                if n < 0 {
                    return Err(io::Error::last_os_error());
                }
                if n as usize != data.len() {
                    return Err(io::Error::other(format!("AF_ALG took {n} of {} bytes", data.len())));
                }
            }
            Ok(())
        }
    }
}

/// AES-256 ECB through the kernel's AF_ALG interface, bound to one driver.
#[cfg(target_os = "linux")]
pub struct KernelAes {
    driver: KernelAesDriver,
    op: afalg::AlgOp,
}

#[cfg(target_os = "linux")]
impl KernelAes {
    /// Opens the best `ecb(aes)` driver `/proc/crypto` lists.
    pub fn open(key: &[u8; 32]) -> Option<KernelAes> {
        let listing = std::fs::read_to_string("/proc/crypto").ok()?;
        let driver = ecb_aes_drivers(&listing).into_iter().next()?;
        Self::with_driver(driver, key).ok()
    }

    pub fn with_driver(driver: KernelAesDriver, key: &[u8; 32]) -> std::io::Result<KernelAes> {
        let op = afalg::AlgOp::open(&driver.driver, key)?;
        Ok(KernelAes { driver, op })
    }

    pub fn driver(&self) -> &KernelAesDriver {
        &self.driver
    }

    fn run(&mut self, data: &[u8], encrypt: bool) -> Option<Vec<u8>> {
        if !data.len().is_multiple_of(16) {
            return None;
        }
        let mut out = vec![0u8; data.len()];
        self.op.crypt(data, &mut out, encrypt).ok()?;
        Some(out)
    }
}

#[cfg(target_os = "linux")]
impl CryptoBackend for KernelAes {
    fn describe(&self) -> String {
        format!("内核 AF_ALG ecb(aes), 驱动 {}, 16 KiB/请求 (含系统调用开销)", self.driver.driver)
    }
    fn encrypt_ecb(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        self.run(data, true)
    }
    fn decrypt_ecb(&mut self, data: &[u8]) -> Option<Vec<u8>> {
        self.run(data, false)
    }
}

/// FIPS-197 appendix C.3 (AES-256): key 00..1f, plaintext 00112233…ff.
pub const FIPS197_C3_CT: [u8; 16] =
    [0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b, 0x49, 0x60, 0x89];

fn fips197_c3() -> ([u8; 32], [u8; 16]) {
    (core::array::from_fn(|i| i as u8), core::array::from_fn(|i| (i as u8) * 0x11))
}

/// Whether a backend built with the FIPS-197 C.3 key gets the known answer
/// both ways. A backend that fails is not timed: a fast wrong answer is not
/// a throughput.
fn known_answer_ok(b: &mut dyn CryptoBackend) -> bool {
    let (_, pt) = fips197_c3();
    b.encrypt_ecb(&pt).as_deref() == Some(&FIPS197_C3_CT[..])
        && b.decrypt_ecb(&FIPS197_C3_CT).as_deref() == Some(&pt[..])
}

/// AES-256 ECB encryption throughput. `aes_sw` always; the kernel's
/// `ecb(aes)` as `aes_hw` (a crypto engine's driver) or `aes_kernel_sw`
/// (the kernel's own software) when AF_ALG works here.
pub fn bench_aes() -> Vec<BenchResult> {
    let (key, _) = fips197_c3();
    let mut out = Vec::with_capacity(2);

    let mut sw = SoftwareAes::new(&key);
    if known_answer_ok(&mut sw) {
        out.push(measure(&mut sw, "aes_sw"));
    }

    #[cfg(target_os = "linux")]
    if let Some(mut k) = KernelAes::open(&key) {
        if known_answer_ok(&mut k) {
            let name = if k.driver().is_software() { "aes_kernel_sw" } else { "aes_hw" };
            out.push(measure(&mut k, name));
        } else {
            eprintln!("benchmark: kernel ecb(aes) driver {} failed FIPS-197 C.3; not timed", k.driver().driver);
        }
    }
    out
}

fn measure(b: &mut dyn CryptoBackend, name: &str) -> BenchResult {
    const BYTES: usize = 1 << 20; // 1 MiB, whole blocks
    const TARGET: Duration = Duration::from_millis(250);

    let data = vec![0xA7u8; BYTES];
    black_box(b.encrypt_ecb(&data)); // warm-up

    let mut iters = 0u64;
    let t0 = Instant::now();
    loop {
        black_box(b.encrypt_ecb(black_box(&data)));
        iters += 1;
        if t0.elapsed() >= TARGET {
            break;
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let mbps = (BYTES as f64 * iters as f64) / secs / 1e6;
    BenchResult::new(name, mbps, "MB/s", b.describe())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_aes256_fips197_c3() {
        let (key, pt) = fips197_c3();
        let mut sw = SoftwareAes::new(&key);
        assert_eq!(sw.encrypt_ecb(&pt).unwrap(), FIPS197_C3_CT);
        assert_eq!(sw.decrypt_ecb(&FIPS197_C3_CT).unwrap(), pt);
    }

    #[test]
    fn software_rejects_non_block_len() {
        let mut sw = SoftwareAes::new(&[0; 32]);
        assert!(sw.encrypt_ecb(&[0u8; 15]).is_none());
        assert!(sw.decrypt_ecb(&[0u8; 17]).is_none());
    }

    const PROC_CRYPTO: &str = "\
name         : ecb(aes)
driver       : ecb(aes-generic)
module       : kernel
priority     : 100
refcnt       : 1
selftest     : passed
internal     : no
type         : skcipher

name         : ecb(aes)
driver       : ecb-aes-rk
module       : kernel
priority     : 300
selftest     : passed
internal     : no
type         : skcipher

name         : ecb(aes)
driver       : __ecb-aes-neonbs
module       : kernel
priority     : 250
selftest     : passed
internal     : yes
type         : skcipher

name         : aes
driver       : aes-generic
module       : kernel
priority     : 100
type         : cipher

name         : ecb(aes)
driver       : ecb-aes-broken
priority     : 900
selftest     : unknown
internal     : no
type         : skcipher
";

    #[test]
    fn proc_crypto_picks_the_engine_and_skips_internal_and_untested() {
        let d = ecb_aes_drivers(PROC_CRYPTO);
        let names: Vec<&str> = d.iter().map(|x| x.driver.as_str()).collect();
        assert_eq!(names, ["ecb-aes-rk", "ecb(aes-generic)"]);
        assert!(!d[0].is_software());
        assert!(d[1].is_software());
    }

    #[test]
    fn software_driver_names_are_not_called_hardware() {
        for sw in ["ecb(aes-generic)", "ecb(aes-arm)", "ecb-aes-neonbs", "ecb(aes-fixed-time)", "ecb-aes-aesni", "ecb-aes-ce"] {
            assert!(KernelAesDriver { driver: sw.into(), priority: 1 }.is_software(), "{sw}");
        }
    }

    /// On a Linux host with AF_ALG (the x86 test container usually has it;
    /// qemu-user usually does not) this checks the real socket path, which
    /// the first version got wrong: its "encrypt" decrypted.
    #[cfg(target_os = "linux")]
    #[test]
    fn kernel_aes_matches_fips197_and_software_when_available() {
        let (key, pt) = fips197_c3();
        let Some(mut k) = KernelAes::open(&key) else {
            eprintln!("no usable AF_ALG ecb(aes) here; skipped");
            return;
        };
        assert_eq!(k.encrypt_ecb(&pt).unwrap(), FIPS197_C3_CT, "driver {}", k.driver().driver);
        assert_eq!(k.decrypt_ecb(&FIPS197_C3_CT).unwrap(), pt);
        // Several requests' worth, including a partial last chunk.
        let data: Vec<u8> = (0..(40 * 1024 + 48)).map(|i| (i * 7) as u8).collect();
        let mut sw = SoftwareAes::new(&key);
        let ct = k.encrypt_ecb(&data).unwrap();
        assert_eq!(ct, sw.encrypt_ecb(&data).unwrap());
        assert_eq!(k.decrypt_ecb(&ct).unwrap(), data);
        assert!(k.encrypt_ecb(&data[..17]).is_none());
    }

    #[test]
    fn bench_aes_reports_positive() {
        let results = bench_aes();
        assert!(results.iter().any(|r| r.name == "aes_sw"), "软件 AES 必须始终存在");
        for r in &results {
            assert!(["aes_sw", "aes_hw", "aes_kernel_sw"].contains(&r.name.as_str()), "{}", r.name);
            assert_eq!(r.unit, "MB/s");
            assert!(r.value.is_finite() && r.value > 0.0, "{} = {}", r.name, r.value);
        }
    }
}
