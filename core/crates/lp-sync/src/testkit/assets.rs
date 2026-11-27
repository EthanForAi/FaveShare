//! In-memory `AssetStore` with fault injection.

use super::MemStore;
use lp_model::{AssetHash, AssetPresence, AssetRef, AssetStore, CoreError, Result, WantedAsset};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Default)]
struct Inner {
    full: BTreeMap<AssetHash, Arc<Vec<u8>>>,
    partial: BTreeMap<AssetHash, Vec<u8>>,
    explicit_wants: BTreeMap<AssetHash, u64>,
    free: u64,
    corrupt_writes: BTreeMap<AssetHash, u32>,
    no_space_at: BTreeMap<AssetHash, u64>,
    unreadable: BTreeSet<AssetHash>,
}

/// An in-memory [`AssetStore`]. `wanted()` lists every asset referenced by a non-purged
/// favorite of the linked [`MemStore`] (Mac policy) plus explicit wants, smallest first.
pub struct MemAssets {
    inner: Mutex<Inner>,
    store: Mutex<Option<Arc<MemStore>>>,
    /// Bytes handed out by `read_chunk`.
    pub bytes_read: AtomicU64,
    /// Bytes accepted by `write_chunk`.
    pub bytes_written: AtomicU64,
    /// Number of `finish` calls that failed verification.
    pub verify_failures: AtomicU64,
}

/// SHA-256 of some bytes as an [`AssetHash`].
pub fn hash_bytes(b: &[u8]) -> AssetHash {
    let d = Sha256::digest(b);
    let mut h = [0u8; 32];
    h.copy_from_slice(&d);
    AssetHash(h)
}

impl Default for MemAssets {
    fn default() -> Self {
        MemAssets {
            inner: Mutex::new(Inner {
                free: u64::MAX / 4,
                ..Inner::default()
            }),
            store: Mutex::new(None),
            bytes_read: AtomicU64::new(0),
            bytes_written: AtomicU64::new(0),
            verify_failures: AtomicU64::new(0),
        }
    }
}

impl MemAssets {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Want every asset referenced by `store`'s favorites.
    pub fn with_store(store: Arc<MemStore>) -> Arc<Self> {
        let a = Self::default();
        if let Ok(mut s) = a.store.lock() {
            *s = Some(store);
        }
        Arc::new(a)
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    /// Store a complete file and return a reference to it.
    pub fn add_file(&self, bytes: Vec<u8>, filename: &str) -> AssetRef {
        let hash = hash_bytes(&bytes);
        let size = bytes.len() as u64;
        self.lock().full.insert(hash, Arc::new(bytes));
        AssetRef {
            hash,
            size,
            mime: "application/octet-stream".into(),
            filename: filename.into(),
            thumb: None,
            info: None,
            thumb_size: None,
        }
    }

    /// The complete bytes of an asset, if held.
    pub fn bytes(&self, hash: &AssetHash) -> Option<Vec<u8>> {
        self.lock().full.get(hash).map(|b| b.as_ref().clone())
    }

    /// Additionally want this asset (e.g. the user opened it).
    pub fn want(&self, hash: AssetHash, size: u64) {
        self.lock().explicit_wants.insert(hash, size);
    }

    pub fn set_free_space(&self, bytes: u64) {
        self.lock().free = bytes;
    }

    /// Corrupt the next `n` chunk writes of this asset (one flipped bit each).
    pub fn corrupt_next_writes(&self, hash: AssetHash, n: u32) {
        self.lock().corrupt_writes.insert(hash, n);
    }

    /// Fail writes of this asset with `NoSpace` once they reach `offset`.
    pub fn no_space_at(&self, hash: AssetHash, offset: u64) {
        self.lock().no_space_at.insert(hash, offset);
    }

    /// Make reads of a complete asset fail.
    pub fn make_unreadable(&self, hash: AssetHash) {
        self.lock().unreadable.insert(hash);
    }

    /// Remove a complete asset.
    pub fn remove(&self, hash: &AssetHash) {
        self.lock().full.remove(hash);
    }

    /// Hashes of complete assets.
    pub fn full_hashes(&self) -> BTreeSet<AssetHash> {
        self.lock().full.keys().copied().collect()
    }
}

impl AssetStore for MemAssets {
    fn presence(&self, hash: &AssetHash) -> Result<AssetPresence> {
        let g = self.lock();
        Ok(if let Some(b) = g.full.get(hash) {
            AssetPresence::Full {
                size: b.len() as u64,
            }
        } else if let Some(p) = g.partial.get(hash) {
            AssetPresence::Partial {
                have: p.len() as u64,
            }
        } else {
            AssetPresence::Missing
        })
    }

    fn read_chunk(&self, hash: &AssetHash, offset: u64, len: usize) -> Result<Vec<u8>> {
        let g = self.lock();
        if g.unreadable.contains(hash) {
            return Err(CoreError::SourceMissing);
        }
        let b = g
            .full
            .get(hash)
            .ok_or_else(|| CoreError::NotFound("asset".into()))?;
        let start = usize::try_from(offset).map_err(|_| CoreError::Invalid("offset".into()))?;
        if start > b.len() {
            return Err(CoreError::Invalid("offset beyond end".into()));
        }
        let end = start.saturating_add(len).min(b.len());
        self.bytes_read
            .fetch_add((end - start) as u64, Ordering::Relaxed);
        Ok(b[start..end].to_vec())
    }

    fn write_chunk(&self, hash: &AssetHash, offset: u64, data: &[u8]) -> Result<()> {
        let mut g = self.lock();
        let have = g.partial.get(hash).map(|p| p.len() as u64).unwrap_or(0);
        if offset != have {
            return Err(CoreError::Invalid(format!(
                "write at {offset}, have {have}"
            )));
        }
        if let Some(limit) = g.no_space_at.get(hash) {
            if offset + data.len() as u64 > *limit {
                return Err(CoreError::NoSpace {
                    needed: data.len() as u64,
                });
            }
        }
        if (data.len() as u64) > g.free {
            return Err(CoreError::NoSpace {
                needed: data.len() as u64,
            });
        }
        let mut data = data.to_vec();
        if let Some(n) = g.corrupt_writes.get_mut(hash) {
            if *n > 0 && !data.is_empty() {
                *n -= 1;
                data[0] ^= 0x01;
            }
        }
        g.free -= data.len() as u64;
        g.partial.entry(*hash).or_default().extend_from_slice(&data);
        self.bytes_written
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        Ok(())
    }

    fn finish(&self, hash: &AssetHash, expected_size: u64) -> Result<bool> {
        let mut g = self.lock();
        let p = match g.partial.remove(hash) {
            Some(p) => p,
            // Already complete (as in lp-store).
            None if g.full.contains_key(hash) => return Ok(true),
            // An empty file: no chunk was written, so there is no partial yet (as in lp-store).
            None if expected_size == 0 => Vec::new(),
            None => return Err(CoreError::NotFound("partial asset".into())),
        };
        if p.len() as u64 == expected_size && hash_bytes(&p) == *hash {
            g.full.insert(*hash, Arc::new(p));
            g.explicit_wants.remove(hash);
            Ok(true)
        } else {
            g.free += p.len() as u64;
            self.verify_failures.fetch_add(1, Ordering::Relaxed);
            Ok(false)
        }
    }

    fn discard_partial(&self, hash: &AssetHash) -> Result<()> {
        let mut g = self.lock();
        if let Some(p) = g.partial.remove(hash) {
            g.free += p.len() as u64;
        }
        Ok(())
    }

    fn wanted(&self) -> Result<Vec<WantedAsset>> {
        let store = self.store.lock().ok().and_then(|s| s.clone());
        let mut want: BTreeMap<AssetHash, u64> = BTreeMap::new();
        if let Some(store) = store {
            for f in store.favorites() {
                if f.purged {
                    continue;
                }
                if let Some(a) = &f.asset.value {
                    want.insert(a.hash, a.size);
                }
            }
        }
        let g = self.lock();
        for (h, s) in &g.explicit_wants {
            want.insert(*h, *s);
        }
        let mut out: Vec<WantedAsset> = want
            .into_iter()
            .filter(|(h, _)| !g.full.contains_key(h))
            .map(|(hash, size)| WantedAsset { hash, size })
            .collect();
        out.sort_by_key(|w| (w.size, w.hash));
        Ok(out)
    }

    fn free_space(&self) -> Result<u64> {
        Ok(self.lock().free)
    }
}
