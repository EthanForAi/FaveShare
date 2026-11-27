//! Interfaces between crates.

use crate::clock::Hlc;
use crate::error::{CoreError, Result};
use crate::ids::{AssetHash, DeviceId, RecordId};
use crate::people::People;
use crate::records::{ConflictCopy, FavoriteRecord, MemberEntry, RecordKind, SyncRecord};
use crate::vv::VersionVector;
use std::future::Future;

/// A batch of local record changes for a peer.
#[derive(Clone, Debug, Default)]
pub struct ChangeBatch {
    /// Current state of each record changed after the requested sequence number (each at most once).
    pub records: Vec<SyncRecord>,
    /// Highest change-log sequence number included. Send this back as the ack.
    pub last_seq: u64,
    /// More changes remain after `last_seq`.
    pub more: bool,
}

/// What this device remembers about a peer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PeerCursor {
    /// The peer has acknowledged all our changes up to this sequence number.
    pub sent_acked_seq: u64,
    /// When we last completed a sync round with this peer.
    pub last_seen: Hlc,
    /// Set when the peer was stale (or we lost our cursor) and must do a full reconciliation.
    pub needs_full_reconcile: bool,
}

/// What [`SyncStore::merge_put`] hands to the merge function.
#[derive(Clone, Copy, Debug)]
pub struct MergeBase<'a> {
    /// The stored record, if any.
    pub local: Option<&'a SyncRecord>,
    /// The favorite's stored conflicts (empty for collections).
    pub conflicts: &'a [ConflictCopy],
    /// `local` is `None` because the record's tombstone was collected ([`SyncStore::was_collected`]).
    pub collected: bool,
}

/// Merge function for [`SyncStore::merge_put`]: `Ok(None)` = write nothing.
pub type MergeFn<'f> =
    dyn FnMut(&MergeBase<'_>) -> Result<Option<(SyncRecord, Vec<ConflictCopy>)>> + 'f;

/// Storage operations the sync engine needs. Implemented by `lp-store`, and by an
/// in-memory store in `lp-sync` tests. All methods are synchronous and thread-safe;
/// the engine calls them from `tokio::task::spawn_blocking` when they may be slow.
pub trait SyncStore: Send + Sync + 'static {
    fn local_device(&self) -> DeviceId;
    /// Highest local change-log sequence number.
    fn current_seq(&self) -> Result<u64>;
    /// Records changed after `after_seq`, oldest change first, at most `limit` records.
    fn changes_since(&self, after_seq: u64, limit: usize) -> Result<ChangeBatch>;
    fn get(&self, kind: RecordKind, id: &RecordId) -> Result<Option<SyncRecord>>;
    /// Atomically merge into one record: inside a single store transaction (holding the
    /// store's write lock, so no local edit can land in between), read the current record, its
    /// stored conflicts and whether its id was collected as a tombstone, and call `merge` once.
    /// If `merge` returns `Some((record, conflicts))` and that differs from what is stored, it
    /// is written exactly like a merge result: appended to the change log (so it is relayed to
    /// other peers), the favorite's stored conflicts replaced with `conflicts`, the search index
    /// updated, and `LibraryChanged` emitted. Returns whether anything was written.
    ///
    /// `merge` must not call back into the store.
    fn merge_put(&self, kind: RecordKind, id: &RecordId, merge: &mut MergeFn<'_>) -> Result<bool>;
    /// Store a record without merging (tools and tests). Fails with `CoreError::Invalid` if the
    /// stored record's version vector is not covered by `record`'s (it changed locally
    /// meanwhile). Prefer [`SyncStore::merge_put`].
    fn put_merged(&self, record: SyncRecord, conflicts: Vec<ConflictCopy>) -> Result<()> {
        let (kind, id) = (record.kind(), record.id());
        let mut slot = Some((record, conflicts));
        self.merge_put(kind, &id, &mut |base: &MergeBase<'_>| {
            let (record, conflicts) = slot
                .take()
                .ok_or_else(|| CoreError::Invalid("merge called twice".into()))?;
            if let Some(local) = base.local {
                if !record.vv().dominates(local.vv()) {
                    return Err(CoreError::Invalid(
                        "stale merge: record changed locally; merge again".into(),
                    ));
                }
            }
            Ok(Some((record, conflicts)))
        })
        .map(|_| ())
    }
    /// Whether a favorite with this id existed here and its tombstone was collected (removed
    /// for good after every member acknowledged it). A record with such an id that arrives
    /// again comes from a member that was away (TC16/TC43) and must not be resurrected.
    fn was_collected(&self, id: &RecordId) -> Result<bool>;
    /// Every record id with its version vector. Used for full reconciliation.
    fn record_index(&self) -> Result<Vec<(RecordKind, RecordId, VersionVector)>>;
    /// Favorites that reference this file (as file, thumbnail or conflict side), so the sync
    /// engine serves a file only to a peer allowed to see one of them. `None`: unknown (the
    /// file is served as before teams).
    fn favorites_with_asset(&self, _hash: &AssetHash) -> Result<Option<Vec<FavoriteRecord>>> {
        Ok(None)
    }
    fn peer_cursor(&self, peer: &DeviceId) -> Result<PeerCursor>;
    fn set_peer_cursor(&self, peer: &DeviceId, cursor: &PeerCursor) -> Result<()>;
    /// Advance the local clock past a timestamp seen from a peer.
    fn observe_hlc(&self, hlc: Hlc);
    /// Current local clock value (ticks the clock).
    fn now_hlc(&self) -> Hlc;
    /// The full membership log, in the order entries were appended locally.
    fn membership_log(&self) -> Result<Vec<MemberEntry>>;
    /// Append entries that were already verified. Entries already present (same id) are skipped.
    fn append_members(&self, entries: &[MemberEntry]) -> Result<()>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetPresence {
    Missing,
    /// Some bytes of an incomplete download are on disk.
    Partial {
        have: u64,
    },
    /// Complete and verified.
    Full {
        size: u64,
    },
}

/// An asset this device wants to download now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WantedAsset {
    pub hash: AssetHash,
    pub size: u64,
}

/// File storage operations the transfer code needs. Implemented by `lp-store`.
pub trait AssetStore: Send + Sync + 'static {
    fn presence(&self, hash: &AssetHash) -> Result<AssetPresence>;
    /// Read `len` bytes at `offset` of a complete asset.
    fn read_chunk(&self, hash: &AssetHash, offset: u64, len: usize) -> Result<Vec<u8>>;
    /// Append to a partial download. `offset` must equal the bytes already held, otherwise
    /// `CoreError::Invalid`. Returns `CoreError::NoSpace` if the disk is full.
    fn write_chunk(&self, hash: &AssetHash, offset: u64, data: &[u8]) -> Result<()>;
    /// Verify a complete download against its hash. On success the asset becomes `Full`
    /// and `true` is returned; on mismatch the partial file is deleted and `false` is returned.
    fn finish(&self, hash: &AssetHash, expected_size: u64) -> Result<bool>;
    /// Drop a partial download (cancel).
    fn discard_partial(&self, hash: &AssetHash) -> Result<()>;
    /// Assets referenced by records that this device's policy wants now, smallest first.
    /// (Mac: every missing asset. iPhone: thumbnails, small files, Keep-offline and
    /// explicitly requested files.)
    fn wanted(&self) -> Result<Vec<WantedAsset>>;
    /// Free bytes on the volume holding the asset store.
    fn free_space(&self) -> Result<u64>;
}

/// Group membership and configuration authority. Implemented by `lp-crypto`; the sync
/// engine calls it to exchange membership and group configuration with a peer that has
/// already been authenticated as a current member.
pub trait GroupAuthority: Send + Sync + 'static {
    /// Verify `incoming` entries against `local_log` (signatures, authorship rules) and return
    /// the valid entries that are not yet in `local_log`, in an order that can be appended.
    fn accept_members(
        &self,
        local_log: &[MemberEntry],
        incoming: &[MemberEntry],
    ) -> Vec<MemberEntry>;
    /// Whether `device` is a current (not removed) member according to `log`.
    fn is_member(&self, log: &[MemberEntry], device: &DeviceId) -> bool;
    /// Device → person view of `log`, for visibility decisions. The default is the
    /// single-person view (everything visible to every member).
    fn people(&self, _log: &[MemberEntry]) -> People {
        People::single()
    }
    /// Opaque group configuration (password verifier, salt, epoch, group secret) to give to an
    /// authenticated member over the encrypted session. `None` if this device has no group.
    fn group_config(&self) -> Option<Vec<u8>>;
    /// Apply a configuration received from an authenticated member. The newest epoch wins.
    /// Returns `true` if the local configuration changed.
    fn apply_group_config(&self, blob: &[u8]) -> Result<bool>;
    /// Between one person's own devices: the person's shared group state to send to `peer`
    /// (opaque; `None`: nothing to send to that peer).
    fn shared_state(&self, _peer: &crate::DeviceId) -> Option<Vec<u8>> {
        None
    }
    /// Apply a shared group state received from `from`, another device of this person.
    /// Returns `true` if anything changed here.
    fn apply_shared_state(&self, _blob: &[u8], _from: &crate::DeviceId) -> Result<bool> {
        Ok(false)
    }
}

/// Sending half of a message channel (one frame = one message).
pub trait FrameSender: Send + 'static {
    fn send(&mut self, frame: Vec<u8>) -> impl Future<Output = Result<()>> + Send;
}

/// Receiving half of a message channel. `Ok(None)` means the peer closed cleanly.
pub trait FrameReceiver: Send + 'static {
    fn recv(&mut self) -> impl Future<Output = Result<Option<Vec<u8>>>> + Send;
}

/// In-memory channel pair for tests.
pub mod memory {
    use super::*;
    use crate::error::CoreError;
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};

    pub struct MemSender(mpsc::Sender<Vec<u8>>);
    pub struct MemReceiver(Arc<Mutex<mpsc::Receiver<Vec<u8>>>>);

    impl FrameSender for MemSender {
        async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
            self.0.send(frame).map_err(|_| CoreError::Closed)
        }
    }

    impl FrameReceiver for MemReceiver {
        async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
            // Poll without blocking the async runtime thread.
            loop {
                let r = self.0.lock().expect("lock").try_recv();
                match r {
                    Ok(f) => return Ok(Some(f)),
                    Err(mpsc::TryRecvError::Disconnected) => return Ok(None),
                    Err(mpsc::TryRecvError::Empty) => yield_now().await,
                }
            }
        }
    }

    async fn yield_now() {
        struct Y(bool);
        impl Future for Y {
            type Output = ();
            fn poll(
                mut self: std::pin::Pin<&mut Self>,
                cx: &mut std::task::Context<'_>,
            ) -> std::task::Poll<()> {
                if self.0 {
                    std::task::Poll::Ready(())
                } else {
                    self.0 = true;
                    cx.waker().wake_by_ref();
                    std::task::Poll::Pending
                }
            }
        }
        Y(false).await
    }

    /// Two connected endpoints: `(a_tx, a_rx)` talks to `(b_tx, b_rx)`.
    /// Prefer a tokio-based channel in async tests; this one has no runtime dependency.
    pub fn pair() -> ((MemSender, MemReceiver), (MemSender, MemReceiver)) {
        let (atx, brx) = mpsc::channel();
        let (btx, arx) = mpsc::channel();
        (
            (MemSender(atx), MemReceiver(Arc::new(Mutex::new(arx)))),
            (MemSender(btx), MemReceiver(Arc::new(Mutex::new(brx)))),
        )
    }
}
