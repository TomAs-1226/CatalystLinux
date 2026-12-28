//! Which cores the service runs on: `CATALYST_JOBS_CPUS` (`2`, `1,2`, `1-2`).

/// The most CPUs a list may name (the Arc has three).
pub const MAX_CPU: usize = 63;

/// Parse a CPU list as the kernel writes them: numbers and ranges separated
/// by commas. Sorted, without repeats; never empty.
pub fn parse_cpus(text: &str) -> Result<Vec<usize>, String> {
    let bad = || format!("{text:?} is not a CPU list (like 2, 1,2 or 1-2)");
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let a: usize = a.parse().map_err(|_| bad())?;
        let b: usize = b.parse().map_err(|_| bad())?;
        if a > b || b > MAX_CPU {
            return Err(bad());
        }
        out.extend(a..=b);
    }
    out.sort_unstable();
    out.dedup();
    if out.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

/// Pin the calling thread, and every thread it starts afterwards, to `cpus`.
#[cfg(target_os = "linux")]
pub fn pin(cpus: &[usize]) -> Result<(), String> {
    // SAFETY: a zeroed cpu_set_t filled with CPU_SET, passed with its size.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        for &c in cpus {
            libc::CPU_SET(c, &mut set);
        }
        if libc::sched_setaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &set) != 0 {
            return Err(format!("sched_setaffinity: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

#[cfg(not(target_os = "linux"))]
pub fn pin(_: &[usize]) -> Result<(), String> {
    Err("pinning to CPUs needs Linux".into())
}

/// The CPUs the calling thread may run on.
#[cfg(target_os = "linux")]
pub fn current() -> Vec<usize> {
    // SAFETY: as in `pin`.
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
            return Vec::new();
        }
        (0..=MAX_CPU).filter(|&c| libc::CPU_ISSET(c, &set)).collect()
    }
}

#[cfg(not(target_os = "linux"))]
pub fn current() -> Vec<usize> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_lists_parse_like_the_kernels() {
        assert_eq!(parse_cpus("2"), Ok(vec![2]));
        assert_eq!(parse_cpus("1,2"), Ok(vec![1, 2]));
        assert_eq!(parse_cpus("2-1").unwrap_err(), "\"2-1\" is not a CPU list (like 2, 1,2 or 1-2)");
        assert_eq!(parse_cpus(" 0-1 , 1 "), Ok(vec![0, 1]));
        for bad in ["", "a", "1;2", "-1", "64", "1,,2", "1-"] {
            assert!(parse_cpus(bad).is_err(), "{bad:?}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_thread_can_be_pinned() {
        std::thread::spawn(|| {
            let mine = current();
            assert!(!mine.is_empty());
            let first = mine[0];
            pin(&[first]).unwrap();
            assert_eq!(current(), vec![first]);
            // Threads started afterwards inherit it.
            assert_eq!(std::thread::spawn(current).join().unwrap(), vec![first]);
        })
        .join()
        .unwrap();
    }
}
