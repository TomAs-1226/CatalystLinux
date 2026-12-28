//! Fan-out of serialized messages to WebSocket clients, with a bounded
//! queue per client. A client that stops reading loses messages (they are
//! counted) instead of growing telemetryd's memory: the first version gave
//! each client an unbounded channel, so one stalled browser tab on a 128 MB
//! board would grow the queue by ~10 snapshots a second until the OOM killer
//! came.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard};

/// One serialized message, shared by every client's queue.
pub type Shared = Arc<str>;

struct Slot {
    id: u64,
    tx: SyncSender<Shared>,
    dropped: Arc<AtomicU64>,
}

/// The set of connected clients.
pub struct Hub {
    slots: Mutex<Vec<Slot>>,
    next_id: AtomicU64,
    max_clients: usize,
    queue: usize,
}

/// One client's end. Dropping it leaves the hub.
pub struct Subscription {
    hub: Arc<Hub>,
    id: u64,
    pub rx: Receiver<Shared>,
    dropped: Arc<AtomicU64>,
}

impl Subscription {
    /// Messages dropped because this client's queue was full.
    pub fn dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.hub.lock().retain(|s| s.id != self.id);
    }
}

impl Hub {
    /// At most `max_clients` at once, each holding at most `queue` unsent
    /// messages.
    pub fn new(max_clients: usize, queue: usize) -> Arc<Hub> {
        Arc::new(Hub { slots: Mutex::new(Vec::new()), next_id: AtomicU64::new(1), max_clients, queue: queue.max(1) })
    }

    // A client thread that panicked while holding the lock must not take
    // the whole feed down: the list itself is always consistent.
    fn lock(&self) -> MutexGuard<'_, Vec<Slot>> {
        self.slots.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Joins, or `None` when every slot is taken.
    pub fn join(self: &Arc<Self>) -> Option<Subscription> {
        let mut slots = self.lock();
        if slots.len() >= self.max_clients {
            return None;
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = sync_channel(self.queue);
        let dropped = Arc::new(AtomicU64::new(0));
        slots.push(Slot { id, tx, dropped: dropped.clone() });
        Some(Subscription { hub: self.clone(), id, rx, dropped })
    }

    /// Queues `msg` for every client; never blocks.
    pub fn broadcast(&self, msg: &str) {
        let shared: Shared = Arc::from(msg);
        self.lock().retain(|s| match s.tx.try_send(shared.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                s.dropped.fetch_add(1, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        });
    }

    pub fn clients(&self) -> usize {
        self.lock().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stalled_client_is_bounded_and_counts_drops() {
        let hub = Hub::new(4, 3);
        let slow = hub.join().unwrap();
        let fast = hub.join().unwrap();
        for i in 0..10 {
            hub.broadcast(&format!("m{i}"));
            assert_eq!(&*fast.rx.try_recv().unwrap(), format!("m{i}"));
        }
        let got: Vec<String> = slow.rx.try_iter().map(|m| m.to_string()).collect();
        assert_eq!(got, ["m0", "m1", "m2"], "oldest kept, newest dropped, queue never grows");
        assert_eq!(slow.dropped(), 7);
        assert_eq!(fast.dropped(), 0);
    }

    #[test]
    fn max_clients_and_leaving() {
        let hub = Hub::new(2, 1);
        let a = hub.join().unwrap();
        let _b = hub.join().unwrap();
        assert!(hub.join().is_none());
        drop(a);
        assert_eq!(hub.clients(), 1);
        assert!(hub.join().is_some());
    }

    #[test]
    fn broadcast_with_nobody_is_fine() {
        let hub = Hub::new(1, 1);
        hub.broadcast("x");
        assert_eq!(hub.clients(), 0);
    }
}
