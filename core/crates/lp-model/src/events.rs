//! Events the core emits to the apps.

use crate::ids::{AssetHash, DeviceId, RecordId};
use crate::DeviceKind;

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
    /// The devices on this network that can be invited changed.
    NearbyChanged,
    /// Another device invites this one into its group; answer with `answer_invite(id, …)`.
    /// `number` must match the number the inviting device shows.
    InviteReceived {
        id: u64,
        from_name: String,
        from_kind: DeviceKind,
        person_name: Option<String>,
        people: Vec<String>,
        number: u8,
        /// "Add my device" (this device would become the inviter's own device).
        mine: bool,
    },
    /// The invitation `id` on this device is gone (answered, withdrawn, or timed out).
    InviteClosed { id: u64 },
    /// An invitation this device sent was answered. `name` is the invited device's name when
    /// it joined, else what the nearby list called it.
    InviteAnswered {
        id: u64,
        outcome: InviteOutcome,
        name: String,
    },
    /// Someone nearby asks to join this device's shared group; answer with
    /// `answer_join_request(id, …)`. `from_name`: the name they typed, else their device model.
    /// `number` must match the number the asking device shows.
    JoinRequestReceived {
        id: u64,
        from_name: String,
        from_kind: DeviceKind,
        number: u8,
    },
    /// The request `id` on this device is gone (answered, withdrawn, timed out).
    JoinRequestClosed { id: u64 },
    /// How an "Ask to join" request this device sent ended (`Joined`: my person is now in
    /// the member's shared group).
    JoinRequestAnswered { id: u64, outcome: InviteOutcome },
    /// Another of my devices sent items here on purpose ("Send to …"); they are in History as
    /// `clips` (oldest first). The apps put them on the clipboard when the setting says so.
    SentItemsArrived {
        from: DeviceId,
        clips: Vec<RecordId>,
    },
    /// The device at `address` ("host:port", entered by hand: "Not connecting? Enter the
    /// device's address") answered, but it is in another group: the sync handshake failed, so
    /// it never syncs from there. It has to be added with "Add my device". Reported once per
    /// address, again after it is entered again or after it connected as a device of my group.
    PeerInOtherGroup { address: String },
}

/// How an invitation this device sent ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InviteOutcome {
    /// It accepted and is now in the group.
    Joined,
    /// Its user said no.
    Declined,
    /// It is showing another invitation (or got too many lately).
    Busy,
    /// It is already in this group.
    AlreadyMember,
    /// Nobody answered in time, or it went away.
    NoAnswer,
    /// It accepted but could not be added.
    Failed,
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
