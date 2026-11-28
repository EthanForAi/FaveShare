//! Values the node reports to the apps. Codes only; the apps turn them into words (§11.3).

use lp_model::{DeviceId, DeviceKind, Hlc};
use lp_store::MaintenanceReport;

/// Bonjour service type.
pub const SERVICE_TYPE: &str = "_localpocket._tcp";

/// What to advertise over Bonjour (architecture §8.5). TXT keys match the apps'
/// `DiscoveryTXT`: `v` protocol version, `k` device kind, `n` generic display name ("Mac"),
/// `c` short code, `g` rotating group tag (absent without a group), `s` the shared group's tag,
/// `i=1` accepts nearby invites, `j=1` takes "Ask to join" requests (1.2; only while in a group
/// and sync is allowed; older builds ignore it).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveryInfo {
    pub service_type: String,
    /// Random per install, not the device name.
    pub instance_name: String,
    pub port: u16,
    pub txt: Vec<(String, String)>,
}

/// One resolved Bonjour result (mirrors the apps' `PeerEndpoint`), or a manual entry.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoveredPeer {
    /// Host name (`Studio-Mac.local`) or IP literal.
    pub host: String,
    pub port: u16,
    /// TXT `c`.
    pub short_code: Option<String>,
    /// TXT `g` (My devices).
    pub group_tag: Option<String>,
    /// TXT `s` (the shared group).
    pub shared_tag: Option<String>,
    /// Bonjour instance name, if found by browsing (used to skip ourselves and to group
    /// several addresses of one device).
    pub instance_name: Option<String>,
    /// TXT `k` (device kind code, `mac`, `iphone`, …).
    pub kind: Option<String>,
    /// TXT `n` (the model, "iPhone 17"; never the user's device name).
    pub model: Option<String>,
    /// TXT `i=1`: accepts nearby invites.
    pub invites: bool,
    /// TXT `j=1`: takes "Ask to join" requests (in a group, sync allowed).
    pub join_requests: bool,
}

/// A device on this network that can be invited (not in this device's group).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NearbyDevice {
    /// Stable while the device stays on the network (its Bonjour instance).
    pub id: String,
    /// What it advertises ("iPhone 17"); the user's device name never goes on the network.
    pub model: String,
    pub kind: DeviceKind,
    /// TXT `c`: four digits the device shows under its own name.
    pub short_code: Option<String>,
    /// It is in some other group (it would leave it to join).
    pub in_other_group: bool,
    /// It is in a group and takes "Ask to join" requests ([`crate::Node::ask_to_join`]).
    pub can_ask_to_join: bool,
}

/// An "Ask to join" request this device sent (see `Node::ask_to_join`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingJoinRequest {
    pub id: u64,
    /// The two digits both screens show.
    pub number: u8,
}

/// Someone nearby asks to join this device's shared group (see `Node::answer_join_request`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingJoinRequest {
    pub id: u64,
    /// The name its user typed, else its device model ("iPhone 17"); never its device name
    /// unless typed.
    pub from_name: String,
    pub from_kind: DeviceKind,
    pub number: u8,
}

/// An invitation this device just sent (see `Node::invite`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingInvite {
    pub id: u64,
    /// The two digits both screens show.
    pub number: u8,
}

/// The invitation waiting for an answer on this device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IncomingInvite {
    pub id: u64,
    pub from_name: String,
    pub from_kind: DeviceKind,
    pub person_name: Option<String>,
    pub people: Vec<String>,
    pub number: u8,
    /// "Add my device": accepting makes this another device of the inviter's person (it then
    /// shares everything, Only me included); else a new person in the group.
    pub mine: bool,
}

/// Delivery of one favorite, summarised for list badges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryState {
    /// Every other member has acknowledged the latest change.
    Synced,
    /// Not everywhere yet; a session with a missing member is running.
    Sending,
    /// Not everywhere yet; the missing member(s) are unreachable or sync is off.
    Waiting,
    /// The favorite has a conflict to resolve.
    Conflict,
    /// No other member (no group yet, or alone in it).
    OnlyHere,
}

/// One line of the detail view's per-device list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeviceStatus {
    /// This device holds the favorite (and its file).
    SavedHere,
    /// This device holds the record; the file downloads when opened (phones).
    DownloadsWhenOpened,
    /// This device is downloading the file.
    Downloading { have: u64, total: u64 },
    /// A peer acknowledged the latest change.
    UpToDate,
    /// Being sent to a connected peer.
    Sending,
    /// Sync is not allowed on this network ("Waiting for Wi-Fi").
    WaitingForNetwork,
    /// Sync is paused by the user.
    Paused,
    /// The peer is not reachable now.
    Offline,
    /// The peer runs an incompatible protocol version ("Update FaveShare on …").
    UpdateRequired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceLine {
    pub device: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub is_self: bool,
    pub status: DeviceStatus,
}

/// Delivery of one favorite with per-device lines (this device first).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FavoriteDelivery {
    pub state: DeliveryState,
    pub lines: Vec<DeviceLine>,
}

/// Overall sync phase for the status bar / menu bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncPhase {
    NoGroup,
    RemovedFromGroup,
    Paused,
    WaitingForNetwork,
    /// In a group, no member connected.
    Offline,
    /// Connected and changes or transfers are pending.
    Syncing,
    UpToDate,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SyncStatus {
    pub phase: SyncPhase,
    pub online_peers: u32,
    /// Other current members.
    pub total_peers: u32,
    /// Records some member has not acknowledged yet (maximum over members).
    pub pending_changes: u64,
    /// Incoming file transfers in progress.
    pub transfers_in_flight: u32,
}

/// A device in the group, for the Devices screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberInfo {
    pub device: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub is_self: bool,
    pub online: bool,
    pub removed: bool,
    /// For other current members: `UpToDate`, `Sending`, `WaitingForNetwork`, `Paused`,
    /// `Offline` or `UpdateRequired` for this device's changes. `SavedHere` for this device.
    pub status: DeviceStatus,
    /// Last completed exchange with that member (`Hlc::ZERO` = never).
    pub last_seen: Hlc,
    /// This device's changes that member has not acknowledged.
    pub pending_changes: u64,
    /// The person this device belongs to (teams).
    pub person: DeviceId,
    /// That person's name, if they set one.
    pub person_name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupState {
    /// Linked to other devices of mine, or in a shared group.
    pub in_group: bool,
    /// In a shared group (other people; Team collections only). My devices stay linked
    /// whether or not.
    pub in_shared: bool,
    /// Another member removed this device; sync stopped, data kept.
    pub removed: bool,
    pub this_device: DeviceId,
    pub this_name: String,
    /// Password epoch (1 = original password) of My devices.
    pub epoch: Option<u32>,
    /// Password epoch of the shared group (changes by itself after a removal).
    pub shared_epoch: Option<u32>,
    /// Every device in the log (removed ones flagged), this device first.
    pub members: Vec<MemberInfo>,
    /// A member was removed since the last password change (prompt for a new password).
    pub password_change_recommended: bool,
    /// "Show password" is possible on this device.
    pub password_known: bool,
    /// The group's password is random and nobody knows it (made by a nearby invite): it
    /// changes by itself after a removal; there is no password to show or type.
    pub auto_password: bool,
    /// Wrong passwords tried against this device since start (JoinAttemptFailed).
    pub join_failures: u32,
    /// Short code this device shows during setup (TXT `c`).
    pub short_code: String,
    /// This device's person (teams).
    pub my_person: DeviceId,
    /// This person's name, if set.
    pub my_person_name: Option<String>,
    /// The group has more than one person: favorites are "Only me" unless shared with the team.
    pub is_team: bool,
}

/// Result of a successful [`crate::Node::join`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinResult {
    /// The admitting device's display name.
    pub admitter_name: String,
    pub members: Vec<MemberInfo>,
}

/// Result of [`crate::Node::run_maintenance`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeMaintenanceReport {
    pub store: MaintenanceReport,
    /// Tombstones removed for good (acknowledged by every current, non-stale member).
    pub tombstones_collected: usize,
    /// Members newly marked stale (unseen for 90+ days: full reconciliation next time).
    pub members_marked_stale: usize,
    /// Bytes freed by phone eviction.
    pub bytes_evicted: u64,
}
