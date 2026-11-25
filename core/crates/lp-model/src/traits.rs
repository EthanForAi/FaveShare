//! Interfaces between crates.

use crate::clock::Hlc;
use crate::error::Result;
use crate::ids::{AssetHash, DeviceId, RecordId};
use crate::records::{ConflictCopy, MemberEntry, RecordKind, SyncRecord};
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
    /// Store the result of merging a remote record. Must append to the change log (so the
    /// record can be relayed to other peers), replace the favorite's stored conflicts with
    /// `conflicts`, update the search index, and emit `LibraryChanged`.
    fn put_merged(&self, record: SyncRecord, conflicts: Vec<ConflictCopy>) -> Result<()>;
    /// Every record id with its version vector. Used for full reconciliation.
    fn record_index(&self) -> Result<Vec<(RecordKind, RecordId, VersionVector)>>;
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
    Partial { have: u64 },
    /// Complete and verified.
    Full { size: u64 },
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
    fn accept_members(&self, local_log: &[MemberEntry], incoming: &[MemberEntry]) -> Vec<MemberEntry>;
    /// Whether `device` is a current (not removed) member according to `log`.
    fn is_member(&self, log: &[MemberEntry], device: &DeviceId) -> bool;
    /// Opaque group configuration (password verifier, salt, epoch, group secret) to give to an
    /// authenticated member over the encrypted session. `None` if this device has no group.
    fn group_config(&self) -> Option<Vec<u8>>;
    /// Apply a configuration received from an authenticated member. The newest epoch wins.
    /// Returns `true` if the local configuration changed.
    fn apply_group_config(&self, blob: &[u8]) -> Result<bool>;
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
            fn poll(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<()> {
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
