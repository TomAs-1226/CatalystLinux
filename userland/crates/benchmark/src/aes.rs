//! AES-256 ECB 加密吞吐: 内核 crypto-v4 硬件引擎 (AF_ALG) vs neon-dsp 软件 NEON。

use std::hint::black_box;
use std::time::{Duration, Instant};

use crate::BenchResult;

/// AES 后端的统一抽象。硬件实现走内核 AF_ALG `ecb(aes)`, 软件实现走 neon-dsp;
/// 在没有硬件引擎的环境下, 软件路径仍可跑通单测。
pub trait CryptoBackend: Send + Sync {
    /// 后端名 (用于结果 note)。
    fn name(&self) -> &'static str;
    /// 当前环境是否可用 (例如 AF_ALG 引擎是否存在)。
    fn available(&self) -> bool;
    /// AES-256 ECB 加密; 长度不是 16 的倍数返回 `None`。
    fn encrypt_ecb(&self, key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>>;
    /// AES-256 ECB 解密; 长度不是 16 的倍数返回 `None`。
    fn decrypt_ecb(&self, key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>>;
}

/// 软件后端: neon-dsp 的 AES-256 (NEON 加速 AddRoundKey)。
pub struct SoftwareAes;

impl CryptoBackend for SoftwareAes {
    fn name(&self) -> &'static str {
        "neon-dsp 软件 AES-256 (NEON)"
    }
    fn available(&self) -> bool {
        true
    }
    fn encrypt_ecb(&self, key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
        neon_dsp::Aes::aes256(*key).encrypt_ecb(data)
    }
    fn decrypt_ecb(&self, key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
        neon_dsp::Aes::aes256(*key).decrypt_ecb(data)
    }
}

#[cfg(target_os = "linux")]
mod afalg {
    //! Linux 内核 crypto API 的 AF_ALG 接口 (crypto-v4 引擎)。
    //!
    //! 流程: socket(AF_ALG, SOCK_SEQPACKET) → bind(sockaddr_alg{skcipher,
    //! "ecb(aes)"}) → setsockopt(ALG_SET_KEY) → accept() → write 明文 / read 密文
    //! (解密时再 setsockopt(ALG_SET_OP, ALG_OP_DECRYPT))。

    use std::io;
    use std::mem;
    use std::os::raw::{c_int, c_void};
    use std::sync::OnceLock;

    // if_alg.h 常量 (不依赖 libc 是否导出, 自行声明)。
    const AF_ALG: c_int = 38;
    const SOL_ALG: c_int = 279;
    const ALG_SET_KEY: c_int = 1;
    const ALG_SET_OP: c_int = 3;
    const ALG_OP_DECRYPT: c_int = 0;

    #[repr(C)]
    struct SockAddrAlg {
        salg_family: u16,
        salg_type: [u8; 14],
        salg_feat: u32,
        salg_mask: u32,
        salg_name: [u8; 64],
    }

    fn copy_bytes(dst: &mut [u8], src: &[u8]) {
        for (d, &b) in dst.iter_mut().zip(src) {
            *d = b;
        }
    }

    fn crypt(key: &[u8], input: &[u8], decrypt: bool) -> io::Result<Vec<u8>> {
        unsafe {
            let fd = libc::socket(AF_ALG, libc::SOCK_SEQPACKET, 0);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }

            let mut sa = SockAddrAlg {
                salg_family: AF_ALG as u16,
                salg_type: [0; 14],
                salg_feat: 0,
                salg_mask: 0,
                salg_name: [0; 64],
            };
            copy_bytes(&mut sa.salg_type, b"skcipher");
            copy_bytes(&mut sa.salg_name, b"ecb(aes)");

            let r = libc::bind(
                fd,
                &sa as *const SockAddrAlg as *const libc::sockaddr,
                mem::size_of::<SockAddrAlg>() as libc::socklen_t,
            );
            if r < 0 {
                libc::close(fd);
                return Err(io::Error::last_os_error());
            }

            let r = libc::setsockopt(
                fd,
                SOL_ALG,
                ALG_SET_KEY,
                key.as_ptr() as *const c_void,
                key.len() as libc::socklen_t,
            );
            if r < 0 {
                libc::close(fd);
                return Err(io::Error::last_os_error());
            }

            let opfd = libc::accept(fd, std::ptr::null_mut(), std::ptr::null_mut());
            libc::close(fd);
            if opfd < 0 {
                return Err(io::Error::last_os_error());
            }

            if decrypt {
                let op: c_int = ALG_OP_DECRYPT;
                let r = libc::setsockopt(
                    opfd,
                    SOL_ALG,
                    ALG_SET_OP,
                    &op as *const c_int as *const c_void,
                    mem::size_of::<c_int>() as libc::socklen_t,
                );
                if r < 0 {
                    libc::close(opfd);
                    return Err(io::Error::last_os_error());
                }
            }

            // SOCK_SEQPACKET: 一次 write 提交一整块, 一次 read 读回等长的结果。
            let w = libc::write(opfd, input.as_ptr() as *const c_void, input.len());
            if w != input.len() as isize {
                libc::close(opfd);
                return Err(io::Error::last_os_error());
            }

            let mut out = vec![0u8; input.len()];
            let r = libc::read(opfd, out.as_mut_ptr() as *mut c_void, out.len());
            libc::close(opfd);
            if r != out.len() as isize {
                return Err(io::Error::last_os_error());
            }
            Ok(out)
        }
    }

    pub fn encrypt(key: &[u8], input: &[u8]) -> io::Result<Vec<u8>> {
        crypt(key, input, false)
    }

    pub fn decrypt(key: &[u8], input: &[u8]) -> io::Result<Vec<u8>> {
        crypt(key, input, true)
    }

    /// 探测 AF_ALG `ecb(aes)` 是否可用 (结果缓存)。
    pub fn available() -> bool {
        static AVAIL: OnceLock<bool> = OnceLock::new();
        *AVAIL.get_or_init(|| encrypt(&[0u8; 32], &[0u8; 16]).is_ok())
    }
}

/// 硬件后端: 内核 crypto-v4 引擎, 通过 AF_ALG socket 使用 `ecb(aes)`。
pub struct HardwareAes;

#[cfg(target_os = "linux")]
impl CryptoBackend for HardwareAes {
    fn name(&self) -> &'static str {
        "crypto-v4 硬件 AES (AF_ALG)"
    }
    fn available(&self) -> bool {
        afalg::available()
    }
    fn encrypt_ecb(&self, key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
        if data.len() % 16 != 0 {
            return None;
        }
        afalg::encrypt(key, data).ok()
    }
    fn decrypt_ecb(&self, key: &[u8; 32], data: &[u8]) -> Option<Vec<u8>> {
        if data.len() % 16 != 0 {
            return None;
        }
        afalg::decrypt(key, data).ok()
    }
}

#[cfg(not(target_os = "linux"))]
impl CryptoBackend for HardwareAes {
    fn name(&self) -> &'static str {
        "crypto-v4 硬件 AES (AF_ALG)"
    }
    fn available(&self) -> bool {
        false
    }
    fn encrypt_ecb(&self, _: &[u8; 32], _: &[u8]) -> Option<Vec<u8>> {
        None
    }
    fn decrypt_ecb(&self, _: &[u8; 32], _: &[u8]) -> Option<Vec<u8>> {
        None
    }
}

/// 测 AES-256 ECB 加密吞吐。软件后端始终返回 (`aes_sw`), 硬件引擎可用时
/// 追加 (`aes_hw`), 两者对比体现 crypto-v4 的价值。
pub fn bench_aes() -> Vec<BenchResult> {
    let key = [0x2bu8; 32];
    let mut out = Vec::with_capacity(2);

    let sw = SoftwareAes;
    out.push(measure(&sw, &key, "aes_sw", "neon-dsp 软件 AES (NEON)"));

    let hw = HardwareAes;
    if hw.available() {
        out.push(measure(&hw, &key, "aes_hw", "crypto-v4 硬件 AES (AF_ALG)"));
    }
    out
}

fn measure(b: &dyn CryptoBackend, key: &[u8; 32], name: &str, note: &str) -> BenchResult {
    const BYTES: usize = 1 << 20; // 1 MiB, 16 的倍数
    const TARGET: Duration = Duration::from_millis(250);

    let data = vec![0xA7u8; BYTES];
    b.encrypt_ecb(key, &data).expect("后端应能加密 1 MiB"); // 预热 + 可用性校验

    let mut iters = 0u64;
    let t0 = Instant::now();
    loop {
        black_box(b.encrypt_ecb(key, &data).expect("加密失败"));
        iters += 1;
        if t0.elapsed() >= TARGET {
            break;
        }
    }
    let secs = t0.elapsed().as_secs_f64();
    let mbps = (BYTES as f64 * iters as f64) / secs / 1e6;
    BenchResult::new(name, mbps, "MB/s", note)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_aes256_fips197_c3() {
        // FIPS-197 附录 C.3 AES-256 已知答案 (与 neon-dsp 的测试同源)。
        let key: [u8; 32] = core::array::from_fn(|i| i as u8);
        let pt: [u8; 16] = core::array::from_fn(|i| (i as u8) * 0x11);
        let ct = [
            0x8e, 0xa2, 0xb7, 0xca, 0x51, 0x67, 0x45, 0xbf, 0xea, 0xfc, 0x49, 0x90, 0x4b, 0x49,
            0x60, 0x89,
        ];
        let sw = SoftwareAes;
        assert_eq!(sw.encrypt_ecb(&key, &pt).unwrap(), ct);
        assert_eq!(sw.decrypt_ecb(&key, &ct).unwrap(), pt);
    }

    #[test]
    fn software_rejects_non_block_len() {
        let sw = SoftwareAes;
        assert!(sw.encrypt_ecb(&[0; 32], &[0u8; 15]).is_none());
        assert!(sw.decrypt_ecb(&[0; 32], &[0u8; 17]).is_none());
    }

    #[test]
    fn hardware_matches_software_when_available() {
        let hw = HardwareAes;
        if !hw.available() {
            return; // 无硬件引擎的环境跳过
        }
        let sw = SoftwareAes;
        let key = [0x2b; 32];
        let data: Vec<u8> = (0..256u8).collect();
        assert_eq!(
            hw.encrypt_ecb(&key, &data).unwrap(),
            sw.encrypt_ecb(&key, &data).unwrap(),
            "硬件与软件密文应一致"
        );
        assert_eq!(hw.decrypt_ecb(&key, &hw.encrypt_ecb(&key, &data).unwrap()).unwrap(), data);
    }

    #[test]
    fn bench_aes_reports_positive() {
        let results = bench_aes();
        assert!(results.iter().any(|r| r.name == "aes_sw"), "软件 AES 必须始终存在");
        for r in &results {
            assert!(!r.name.is_empty());
            assert_eq!(r.unit, "MB/s");
            assert!(r.value.is_finite() && r.value > 0.0, "{} = {}", r.name, r.value);
        }
    }
}
