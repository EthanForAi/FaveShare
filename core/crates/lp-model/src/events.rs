//! Events the core emits to the apps.

use crate::ids::{AssetHash, DeviceId, RecordId};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CoreEvent {
    /// Favorites, collections or trash changed; re-query what is on screen.
    LibraryChanged,
    /// Clipboard history changed.
    HistoryChanged,
    /// Group members changed (join, removal, rename, password change).
    MembersChanged,
    /// A favorite created on another device arrived here.
    ItemArrived { id: RecordId, title: String, from: DeviceId },
    /// Delivery status of local changes to a peer changed.
    DeliveryChanged { peer: DeviceId },
    /// A peer connected or disconnected.
    PeerStatus { peer: DeviceId, online: bool },
    /// File transfer progress (either direction).
    TransferProgress { hash: AssetHash, done: u64, total: u64, incoming: bool },
    /// A file transfer finished. `ok == false` means it failed verification or was cancelled.
    TransferFinished { hash: AssetHash, ok: bool, incoming: bool },
    /// Sync paused because a peer runs an incompatible protocol version.
    VersionMismatch { peer: DeviceId, peer_max: u32 },
    /// This device was removed from the group by another member.
    RemovedFromGroup,
    /// A wrong password was tried against this device while admitting a new device.
    JoinAttemptFailed { attempts: u32 },
}

pub trait EventSink: Send + Sync {
    fn emit(&self, event: CoreEvent);
}

/// Discards events. Useful in tests.
pub struct NullSink;
impl EventSink for NullSink {
    fn emit(&self, _event: CoreEvent) {}
}
