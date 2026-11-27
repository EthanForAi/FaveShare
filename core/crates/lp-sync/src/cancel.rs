//! A small cancellation token (like `tokio_util::sync::CancellationToken`).

use std::sync::Arc;
use tokio::sync::watch;

/// Cloneable cancellation flag. Cancelling any clone cancels all of them.
#[derive(Clone, Debug)]
pub struct CancelToken {
    tx: Arc<watch::Sender<bool>>,
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl CancelToken {
    pub fn new() -> Self {
        let (tx, _rx) = watch::channel(false);
        CancelToken { tx: Arc::new(tx) }
    }
    /// Request cancellation.
    pub fn cancel(&self) {
        self.tx.send_replace(true);
    }
    pub fn is_cancelled(&self) -> bool {
        *self.tx.borrow()
    }
    /// Completes once cancelled (immediately if already cancelled).
    pub async fn cancelled(&self) {
        let mut rx = self.tx.subscribe();
        let _ = rx.wait_for(|v| *v).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: two tasks wait on cancelled() of clones; the token is cancelled.
    // Expected: neither waiter finishes before cancel(); both finish within 2 s after it,
    // is_cancelled() is true on every clone, and cancelled() on the cancelled token returns within
    // 2 s (each wait has a deadline, so a waiter that is never woken fails instead of hanging).
    #[tokio::test]
    async fn cancel_wakes_waiters() {
        use std::time::Duration;
        const DEADLINE: Duration = Duration::from_secs(2);
        let t = CancelToken::new();
        let (t2, t3) = (t.clone(), t.clone());
        let h2 = tokio::spawn(async move { t2.cancelled().await });
        let h3 = tokio::spawn(async move { t3.cancelled().await });
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!h2.is_finished(), "waiter finished before cancel");
        assert!(!h3.is_finished(), "waiter finished before cancel");
        assert!(!t.is_cancelled());
        t.cancel();
        tokio::time::timeout(DEADLINE, h2)
            .await
            .expect("first waiter was not woken")
            .unwrap();
        tokio::time::timeout(DEADLINE, h3)
            .await
            .expect("second waiter was not woken")
            .unwrap();
        assert!(t.is_cancelled());
        assert!(t.clone().is_cancelled());
        tokio::time::timeout(DEADLINE, t.cancelled())
            .await
            .expect("cancelled() on a cancelled token did not return at once");
    }
}
