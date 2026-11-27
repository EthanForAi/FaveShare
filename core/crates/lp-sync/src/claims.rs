//! Per-device registry of downloads in progress, shared by all sessions of one device, so
//! two sessions never write the same partial file at the same time.

use lp_model::AssetHash;
use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

#[derive(Default)]
struct Inner {
    held: Mutex<BTreeSet<AssetHash>>,
    generation: AtomicU64,
    released: Notify,
}

/// Cloneable handle; clones share the registry. Create one per device and pass it to every
/// session of that device.
#[derive(Clone, Default)]
pub struct DownloadClaims {
    inner: Arc<Inner>,
}

impl DownloadClaims {
    pub fn new() -> Self {
        Self::default()
    }

    /// Claim `hash` for this session. `None` if another session is downloading it.
    pub fn try_claim(&self, hash: AssetHash) -> Option<Claim> {
        let mut held = self.inner.held.lock().unwrap_or_else(|p| p.into_inner());
        if held.insert(hash) {
            Some(Claim {
                claims: self.clone(),
                hash,
            })
        } else {
            None
        }
    }

    pub fn is_claimed(&self, hash: &AssetHash) -> bool {
        self.inner
            .held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(hash)
    }

    /// Increases every time a claim is released.
    pub fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::SeqCst)
    }

    /// Completes when some claim is released.
    pub async fn released(&self) {
        self.inner.released.notified().await
    }
}

/// A held claim; released on drop.
pub struct Claim {
    claims: DownloadClaims,
    hash: AssetHash,
}

impl Drop for Claim {
    fn drop(&mut self) {
        let inner = &self.claims.inner;
        inner
            .held
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&self.hash);
        inner.generation.fetch_add(1, Ordering::SeqCst);
        inner.released.notify_waiters();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: claim an asset hash, try to claim it again through a clone, then drop the guard and claim again.
    // Expected: the second claim is None and is_claimed is true; after the drop is_claimed is false,
    // generation went up by 1, and a new claim succeeds.
    #[test]
    fn exclusive_until_dropped() {
        let c = DownloadClaims::new();
        let h = AssetHash([1; 32]);
        let g = c.try_claim(h).unwrap();
        assert!(c.clone().try_claim(h).is_none());
        assert!(c.is_claimed(&h));
        let gen = c.generation();
        drop(g);
        assert!(!c.is_claimed(&h));
        assert_eq!(c.generation(), gen + 1);
        assert!(c.try_claim(h).is_some());
    }
}
