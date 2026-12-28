//! catalyst-cpu: the Catalyst Arc's three Cortex-A7s at the fastest clock
//! this board has shown it runs correctly at, and no faster.
//!
//! The core rail is a fixed 0.937 V buck, so there is no overvolting; the
//! faster operating points (1.296, 1.416, 1.512 GHz) are boost frequencies
//! the kernel keeps off at boot. `catalyst-cpu qualify` steps through them
//! with a deterministic, checksummed load on every core and keeps the
//! fastest that passed less one step; the boot service applies that.
//! See docs/arc-performance.md.

pub mod affinity;
pub mod clock;
pub mod conf;
pub mod plan;
pub mod status;
pub mod stress;
pub mod sysfs;
