//! Pinning the calling thread to one CPU (sched_setaffinity), without a
//! libc crate: the one call, declared here. Linux on x86-64 and armv7, glibc
//! and musl alike.

use std::io;

extern "C" {
    fn sched_setaffinity(pid: i32, cpusetsize: usize, mask: *const u8) -> i32;
}

/// A cpu_set_t: 1024 bits, little-endian (bit n is byte n / 8, bit n % 8).
pub fn mask(cpus: &[usize]) -> [u8; 128] {
    let mut m = [0u8; 128];
    for &c in cpus {
        if c < 1024 {
            m[c / 8] |= 1 << (c % 8);
        }
    }
    m
}

/// Runs the calling thread on `cpu` only.
pub fn pin(cpu: usize) -> io::Result<()> {
    let m = mask(&[cpu]);
    // SAFETY: m is a valid 128-byte cpu_set_t for the duration of the call.
    let r = unsafe { sched_setaffinity(0, m.len(), m.as_ptr()) };
    if r == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks() {
        let m = mask(&[0, 2, 9]);
        assert_eq!((m[0], m[1], m[2]), (0b101, 0b10, 0));
        assert_eq!(mask(&[5000]), [0u8; 128]);
    }

    #[test]
    fn pins_to_cpu0() {
        // Every Linux machine has CPU 0 (qemu-user passes the call through).
        pin(0).unwrap();
    }
}
