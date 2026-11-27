//! The "sync is allowed on this network" flag (architecture §7.4, TC40).
//!
//! The platform's network monitor decides (iPhone: Wi-Fi only; Mac: Wi-Fi or Ethernet) and the
//! core calls [`NetworkGate::set_allowed`]. Listeners, dialers and sessions watch the gate and
//! close / stop while it is `false`.

use std::sync::Arc;
use tokio::sync::watch;

/// Shared, cloneable network-allowed flag.
#[derive(Clone, Debug)]
pub struct NetworkGate {
    tx: Arc<watch::Sender<bool>>,
}

impl NetworkGate {
    /// Creates a gate in the given state. Start with `false` until the platform reports.
    pub fn new(allowed: bool) -> Self {
        Self {
            tx: Arc::new(watch::Sender::new(allowed)),
        }
    }

    /// Updates the flag; watchers wake only when the value actually changes.
    pub fn set_allowed(&self, allowed: bool) {
        self.tx.send_if_modified(|v| {
            let changed = *v != allowed;
            *v = allowed;
            changed
        });
    }

    /// Current value.
    pub fn is_allowed(&self) -> bool {
        *self.tx.borrow()
    }

    /// A receiver for `select!` loops.
    pub fn subscribe(&self) -> watch::Receiver<bool> {
        self.tx.subscribe()
    }

    /// Resolves when the gate is (or becomes) closed. Sessions select on this to drop their
    /// connection when the device leaves Wi-Fi.
    pub async fn closed(&self) {
        let mut rx = self.subscribe();
        // The sender lives as long as `self`, so `wait_for` cannot fail here.
        let _ = rx.wait_for(|v| !*v).await;
    }

    /// Resolves when the gate is (or becomes) open.
    pub async fn opened(&self) {
        let mut rx = self.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // Case: a closed gate; a task waits for opened(); the gate is then allowed.
    // Expected: is_allowed false and closed() returns at once; the waiter is not finished after 10
    // ms; after set_allowed(true) it finishes within 1 s and is_allowed is true.
    #[tokio::test]
    async fn waits_for_transitions() {
        let gate = NetworkGate::new(false);
        assert!(!gate.is_allowed());
        gate.closed().await; // already closed: immediate
        let g2 = gate.clone();
        let t = tokio::spawn(async move { g2.opened().await });
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(!t.is_finished());
        gate.set_allowed(true);
        tokio::time::timeout(Duration::from_secs(1), t)
            .await
            .unwrap()
            .unwrap();
        assert!(gate.is_allowed());
    }
}
