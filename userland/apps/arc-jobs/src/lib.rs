//! # arc-jobs
//!
//! The Catalyst Arc's background job service. The robot program
//! (FrcCatalyst, on the Systemcore) sends a job as JSON on the NetworkTables
//! topic `/Catalyst/Arc/Jobs/Request`; the Arc runs it on its own cores and
//! answers on `/Catalyst/Arc/Jobs/Response`. The contract, with every job's
//! arguments and results, is `docs/arc-jobs-契约.md`.
//!
//! - [`request`]: the request and response JSON;
//! - [`pool`]: workers, the bounded queue, deadlines, panics;
//! - [`jobs`]: the jobs themselves;
//! - [`nt`]: the NetworkTables link;
//! - [`affinity`]: pinning to `CATALYST_JOBS_CPUS`.

pub mod affinity;
pub mod jobs;
pub mod nt;
pub mod pool;
pub mod request;

use std::sync::Arc;
use std::time::Instant;

/// The base of the service's topics.
pub const BASE: &str = "/Catalyst/Arc/Jobs";

/// ghostd's fused pose, recorded into the black box when present.
pub const GHOST_POSE: &str = "/Catalyst/Ghost/Rebuilt/Pose";

/// The pool and the board, served over [`nt`].
pub struct Service {
    pub pool: pool::Pool,
    pub env: Arc<jobs::Env>,
}

impl nt::Handler for Service {
    fn request(&self, text: &str, received: Instant) {
        self.pool.submit(text, received);
    }

    fn jobs(&self) -> Vec<String> {
        self.pool.names()
    }

    fn status(&self) -> [f64; 4] {
        let l = self.pool.load();
        [l.queued as f64, l.running as f64, l.workers as f64, self.env.sys.cpu_temp_c()]
    }

    fn pose(&self, x: f64, y: f64, theta: f64) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
        self.env.logs.pose(now, x, y, theta);
    }
}
