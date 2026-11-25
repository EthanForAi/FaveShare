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
    ItemArrived {
        id: RecordId,
        title: String,
        from: DeviceId,
    },
    /// Delivery status of local changes to a peer changed.
    DeliveryChanged { peer: DeviceId },
    /// A peer connected or disconnected.
    PeerStatus { peer: DeviceId, online: bool },
    /// File transfer progress (either direction).
    TransferProgress {
        hash: AssetHash,
        done: u64,
        total: u64,
        incoming: bool,
    },
    /// A file transfer finished. `ok == false` means it failed verification or was cancelled.
    TransferFinished {
        hash: AssetHash,
        ok: bool,
        incoming: bool,
    },
    /// An incoming transfer stopped without failing; it resumes from where it stopped once the
    /// reason goes away (the partial file is kept).
    TransferPaused {
        hash: AssetHash,
        reason: PauseReason,
    },
    /// Sync paused because a peer runs an incompatible protocol version.
    VersionMismatch { peer: DeviceId, peer_max: u32 },
    /// This device was removed from the group by another member.
    RemovedFromGroup,
    /// A wrong password was tried against this device while admitting a new device.
    JoinAttemptFailed { attempts: u32 },
}

/// Why a transfer paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseReason {
    /// Not enough free space ("Free up space"); `needed` bytes are required (TC24).
    NoSpace { needed: u64 },
    /// Sync is not allowed on the current network, or sync was paused by the user (TC40).
    NetworkNotAllowed,
    /// The connection to the peer ended (peer went away, app went to the background).
    Disconnected,
}

pub trait EventSink: Send + Sync {
    fn emit(&self, event: CoreEvent);
}

/// Discards events. Useful in tests.
pub struct NullSink;
impl EventSink for NullSink {
    fn emit(&self, _event: CoreEvent) {}
}
