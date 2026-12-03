//! Records and enums that cross the FFI boundary, and their conversions from the core types.
//!
//! Conventions: ids and hashes are lowercase hex strings; times are Unix milliseconds (`i64`);
//! sizes are `u64` bytes; paths are absolute strings. Display wording is built by the apps.

use crate::error::FfiError;
use lp_model::{
    AssetHash, ConflictCopy, ConflictField, ConflictValue, DeviceId, DeviceKind, FavoriteKind, Hlc,
    RecordId,
};
use lp_node as node;
use lp_store as store;
use std::collections::HashMap;
use std::path::Path;

// ------------------------------------------------------------------ ids and times

pub(crate) fn rid(s: &str) -> Result<RecordId, FfiError> {
    RecordId::from_hex(s.trim()).ok_or_else(|| FfiError::NotFound {
        what: format!("id {s}"),
    })
}

pub(crate) fn rids(v: &[String]) -> Result<Vec<RecordId>, FfiError> {
    v.iter().map(|s| rid(s)).collect()
}

pub(crate) fn opt_rid(s: &Option<String>) -> Result<Option<RecordId>, FfiError> {
    s.as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(rid)
        .transpose()
}

pub(crate) fn did(s: &str) -> Result<DeviceId, FfiError> {
    DeviceId::from_hex(s.trim()).ok_or_else(|| FfiError::NotFound {
        what: format!("device {s}"),
    })
}

pub(crate) fn ms(h: Hlc) -> i64 {
    h.millis() as i64
}

pub(crate) fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

// ------------------------------------------------------------------ small enums

/// Kind of device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeviceKind {
    Mac,
    Iphone,
    Ipad,
    Windows,
    Android,
    Other,
}

impl From<DeviceKind> for FfiDeviceKind {
    fn from(k: DeviceKind) -> Self {
        match k {
            DeviceKind::Mac => Self::Mac,
            DeviceKind::Iphone => Self::Iphone,
            DeviceKind::Ipad => Self::Ipad,
            DeviceKind::Windows => Self::Windows,
            DeviceKind::Android => Self::Android,
            DeviceKind::Other => Self::Other,
        }
    }
}

impl From<FfiDeviceKind> for DeviceKind {
    fn from(k: FfiDeviceKind) -> Self {
        match k {
            FfiDeviceKind::Mac => Self::Mac,
            FfiDeviceKind::Iphone => Self::Iphone,
            FfiDeviceKind::Ipad => Self::Ipad,
            FfiDeviceKind::Windows => Self::Windows,
            FfiDeviceKind::Android => Self::Android,
            FfiDeviceKind::Other => Self::Other,
        }
    }
}

/// Storage and sync policy of this device: desktop keeps full copies; phone downloads large
/// files on demand and winds down in the background.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiProfile {
    Desktop,
    Phone,
}

impl From<FfiProfile> for store::Profile {
    fn from(p: FfiProfile) -> Self {
        match p {
            FfiProfile::Desktop => Self::Desktop,
            FfiProfile::Phone => Self::Phone,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiFavoriteKind {
    Text,
    Link,
    Image,
    Video,
    File,
    Code,
}

impl From<FavoriteKind> for FfiFavoriteKind {
    fn from(k: FavoriteKind) -> Self {
        match k {
            FavoriteKind::Text => Self::Text,
            FavoriteKind::Link => Self::Link,
            FavoriteKind::Image => Self::Image,
            FavoriteKind::Video => Self::Video,
            FavoriteKind::File => Self::File,
            FavoriteKind::Code => Self::Code,
        }
    }
}

impl From<FfiFavoriteKind> for FavoriteKind {
    fn from(k: FfiFavoriteKind) -> Self {
        match k {
            FfiFavoriteKind::Text => Self::Text,
            FfiFavoriteKind::Link => Self::Link,
            FfiFavoriteKind::Image => Self::Image,
            FfiFavoriteKind::Video => Self::Video,
            FfiFavoriteKind::File => Self::File,
            FfiFavoriteKind::Code => Self::Code,
        }
    }
}

/// Type filter chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiKindFilter {
    All,
    /// Text and code.
    Text,
    Links,
    Images,
    /// Files and videos.
    Files,
}

impl From<FfiKindFilter> for store::KindFilter {
    fn from(k: FfiKindFilter) -> Self {
        match k {
            FfiKindFilter::All => Self::All,
            FfiKindFilter::Text => Self::Text,
            FfiKindFilter::Links => Self::Links,
            FfiKindFilter::Images => Self::Images,
            FfiKindFilter::Files => Self::Files,
        }
    }
}

/// Where a favorite's file is on this device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLocalState {
    /// Textual favorite; no file.
    None,
    /// Complete and verified here.
    Local,
    /// Only the record (and maybe the thumbnail) is here.
    Remote,
    /// Being downloaded; `have` bytes so far.
    Downloading { have: u64 },
}

impl From<store::LocalState> for FfiLocalState {
    fn from(s: store::LocalState) -> Self {
        match s {
            store::LocalState::None => Self::None,
            store::LocalState::Local => Self::Local,
            store::LocalState::Remote => Self::Remote,
            store::LocalState::Downloading { have } => Self::Downloading { have },
        }
    }
}

/// List badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeliveryState {
    OnlyHere,
    Synced,
    Sending,
    Waiting,
    Conflict,
}

impl From<node::DeliveryState> for FfiDeliveryState {
    fn from(s: node::DeliveryState) -> Self {
        match s {
            node::DeliveryState::OnlyHere => Self::OnlyHere,
            node::DeliveryState::Synced => Self::Synced,
            node::DeliveryState::Sending => Self::Sending,
            node::DeliveryState::Waiting => Self::Waiting,
            node::DeliveryState::Conflict => Self::Conflict,
        }
    }
}

/// Per-device status (detail "Where it lives" lines and the Devices screen). Codes only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDeviceStatus {
    SavedHere,
    DownloadsWhenOpened,
    Downloading { have: u64, total: u64 },
    UpToDate,
    Sending,
    WaitingForNetwork,
    Paused,
    Offline,
    UpdateRequired,
}

impl From<node::DeviceStatus> for FfiDeviceStatus {
    fn from(s: node::DeviceStatus) -> Self {
        use node::DeviceStatus as D;
        match s {
            D::SavedHere => Self::SavedHere,
            D::DownloadsWhenOpened => Self::DownloadsWhenOpened,
            D::Downloading { have, total } => Self::Downloading { have, total },
            D::UpToDate => Self::UpToDate,
            D::Sending => Self::Sending,
            D::WaitingForNetwork => Self::WaitingForNetwork,
            D::Paused => Self::Paused,
            D::Offline => Self::Offline,
            D::UpdateRequired => Self::UpdateRequired,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiConflictChoice {
    /// Keep side `a` of every conflicting field.
    A,
    /// Keep side `b`.
    B,
    /// Keep `a` here and save `b` as a new favorite.
    KeepBoth,
}

impl From<FfiConflictChoice> for store::ConflictChoice {
    fn from(c: FfiConflictChoice) -> Self {
        match c {
            FfiConflictChoice::A => Self::A,
            FfiConflictChoice::B => Self::B,
            FfiConflictChoice::KeepBoth => Self::KeepBoth,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSyncPhase {
    NoGroup,
    RemovedFromGroup,
    Paused,
    WaitingForNetwork,
    /// In a group, no member connected.
    Offline,
    Syncing,
    UpToDate,
}

impl From<node::SyncPhase> for FfiSyncPhase {
    fn from(p: node::SyncPhase) -> Self {
        use node::SyncPhase as P;
        match p {
            P::NoGroup => Self::NoGroup,
            P::RemovedFromGroup => Self::RemovedFromGroup,
            P::Paused => Self::Paused,
            P::WaitingForNetwork => Self::WaitingForNetwork,
            P::Offline => Self::Offline,
            P::Syncing => Self::Syncing,
            P::UpToDate => Self::UpToDate,
        }
    }
}

// ------------------------------------------------------------------ start

/// What `LocalPocketNode::start` needs.
#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiNodeConfig {
    /// Data directory (Application Support on the Mac, the App Group container on iPhone).
    pub data_dir: String,
    /// Used when the data directory is created; afterwards the stored name wins.
    pub device_name: String,
    pub device_kind: FfiDeviceKind,
    pub profile: FfiProfile,
    /// TCP port to listen on; `None` = any free port (see `discovery_info`).
    pub listen_port: Option<u16>,
    /// Whether the current network allows sync at start (the platform monitor updates it).
    pub network_allowed: bool,
    /// Tests only: insecure fast password hashing, short back-offs, no periodic maintenance,
    /// listens on loopback.
    pub test_mode: bool,
}

// ------------------------------------------------------------------ favorites

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFavoriteQuery {
    pub text: String,
    /// `None` = all collections.
    pub collection_id: Option<String>,
    /// Only favorites in no collection. Ignored when `collection_id` is set.
    pub unsorted_only: bool,
    pub kind: FfiKindFilter,
    pub offset: u32,
    pub limit: u32,
}

/// One list row.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFavoriteSummary {
    pub id: String,
    pub kind: FfiFavoriteKind,
    pub title: String,
    /// First 200 characters of the body (textual kinds).
    pub excerpt: Option<String>,
    pub filename: Option<String>,
    pub mime: Option<String>,
    /// "2:14", "2400×1200", "6 pages"…
    pub info: Option<String>,
    pub collection_id: Option<String>,
    pub pinned: bool,
    pub byte_size: Option<u64>,
    pub asset_hash: Option<String>,
    /// The favorite has a thumbnail (it may not be on this device yet).
    pub has_thumbnail: bool,
    /// Local JPEG thumbnail, when present.
    pub thumbnail_path: Option<String>,
    pub local_state: FfiLocalState,
    pub delivery: FfiDeliveryState,
    pub has_conflict: bool,
    pub origin_device_id: String,
    pub origin_is_this_device: bool,
    pub created_ms: i64,
    pub updated_ms: i64,
}

pub(crate) fn summary(
    s: store::FavoriteSummary,
    delivery: node::DeliveryState,
    me: DeviceId,
) -> FfiFavoriteSummary {
    FfiFavoriteSummary {
        id: s.id.to_hex(),
        kind: s.kind.into(),
        title: s.title,
        excerpt: s.excerpt,
        filename: s.filename,
        mime: s.mime,
        info: s.info,
        collection_id: s.collection.map(|c| c.to_hex()),
        pinned: s.pinned,
        byte_size: s.byte_size,
        asset_hash: s.asset.map(|h| h.to_hex()),
        has_thumbnail: s.thumb.is_some(),
        thumbnail_path: s.thumb_path.as_deref().map(path_str),
        local_state: s.local_state.into(),
        delivery: delivery.into(),
        has_conflict: s.has_conflict,
        origin_device_id: s.origin_device.to_hex(),
        origin_is_this_device: s.origin_device == me,
        created_ms: ms(s.created),
        updated_ms: ms(s.updated),
    }
}

/// One line of the detail view's per-device list (this device first).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDeviceLine {
    pub device_id: String,
    pub name: String,
    pub kind: FfiDeviceKind,
    pub is_this_device: bool,
    pub status: FfiDeviceStatus,
}

impl From<node::DeviceLine> for FfiDeviceLine {
    fn from(l: node::DeviceLine) -> Self {
        FfiDeviceLine {
            device_id: l.device.to_hex(),
            name: l.name,
            kind: l.kind.into(),
            is_this_device: l.is_self,
            status: l.status.into(),
        }
    }
}

/// One side of a conflict.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiConflictSide {
    pub device_id: String,
    pub device_name: String,
    pub edited_ms: i64,
    /// The text (title/body) or, for a file conflict, the file name.
    pub text: String,
    /// For a file conflict: that side's file hash.
    pub asset_hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiConflict {
    /// "title", "body" or "asset".
    pub field: String,
    pub a: FfiConflictSide,
    pub b: FfiConflictSide,
}

pub(crate) fn conflict(c: ConflictCopy, name: &dyn Fn(&DeviceId) -> String) -> FfiConflict {
    let side = |s: lp_model::ConflictSide| {
        let (text, asset_hash) = match s.value {
            ConflictValue::Text(t) => (t.unwrap_or_default(), None),
            ConflictValue::Asset(a) => match a {
                Some(a) => (a.filename, Some(a.hash.to_hex())),
                None => (String::new(), None),
            },
        };
        FfiConflictSide {
            device_id: s.dot.device.to_hex(),
            device_name: name(&s.dot.device),
            edited_ms: ms(s.hlc),
            text,
            asset_hash,
        }
    };
    FfiConflict {
        field: match c.field {
            ConflictField::Title => "title",
            ConflictField::Body => "body",
            ConflictField::Asset => "asset",
        }
        .to_string(),
        a: side(c.a),
        b: side(c.b),
    }
}

/// Everything the detail pane shows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiFavoriteDetail {
    pub summary: FfiFavoriteSummary,
    /// Text, URL or code for textual kinds.
    pub body: Option<String>,
    pub notes: String,
    pub tags: Vec<String>,
    /// The complete local file, when `summary.local_state == Local`.
    pub file_path: Option<String>,
    pub keep_offline: bool,
    pub origin_name: String,
    /// Shared with the whole team (teams). `false`: only this person's devices have it.
    pub team: bool,
    /// Name of the person who added it, when that is someone else (teams).
    pub added_by: Option<String>,
    /// Set while in Recently Deleted.
    pub deleted_ms: Option<i64>,
    pub delivery_lines: Vec<FfiDeviceLine>,
    pub conflicts: Vec<FfiConflict>,
}

/// An existing favorite that already holds the same bytes ("Already saved in X").
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDedupeHint {
    pub favorite_id: String,
    pub collection_id: Option<String>,
    /// `None` = Unsorted.
    pub collection_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSaveResult {
    pub favorite_id: String,
    pub already_in: Option<FfiDedupeHint>,
}

impl From<store::SaveResult> for FfiSaveResult {
    fn from(r: store::SaveResult) -> Self {
        FfiSaveResult {
            favorite_id: r.favorite_id.to_hex(),
            already_in: r.already_in.map(|h| FfiDedupeHint {
                favorite_id: h.favorite_id.to_hex(),
                collection_id: h.collection.map(|c| c.to_hex()),
                collection_name: h.collection_name,
            }),
        }
    }
}

/// A History clip to save, with the file path the app resolved from its bookmark (if any).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiClipToSave {
    pub clip_id: String,
    pub resolved_path: Option<String>,
}

/// What happened to one clip in `save_clips_to_collection`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiClipSaveOutcome {
    /// A new favorite in the collection.
    Saved { result: FfiSaveResult },
    /// It was already a favorite elsewhere and moved into the collection.
    Moved { favorite_id: String },
    /// It was already a favorite in the collection; nothing changed.
    AlreadyThere { favorite_id: String },
    /// An image or file still on another of my devices: download it first.
    NotDownloaded,
    /// The original file is gone (the clip is marked).
    SourceMissing,
    /// The clip was removed or expired.
    NotFound,
    /// Anything else (disk full, I/O error…): the core's message, for the log.
    Failed { message: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiClipSave {
    pub clip_id: String,
    pub outcome: FfiClipSaveOutcome,
}

impl From<(RecordId, store::ClipSaveOutcome)> for FfiClipSave {
    fn from((id, o): (RecordId, store::ClipSaveOutcome)) -> Self {
        use store::ClipSaveOutcome as O;
        FfiClipSave {
            clip_id: id.to_hex(),
            outcome: match o {
                O::Saved(r) => FfiClipSaveOutcome::Saved { result: r.into() },
                O::Moved(f) => FfiClipSaveOutcome::Moved {
                    favorite_id: f.to_hex(),
                },
                O::AlreadyThere(f) => FfiClipSaveOutcome::AlreadyThere {
                    favorite_id: f.to_hex(),
                },
                O::NotDownloaded => FfiClipSaveOutcome::NotDownloaded,
                O::SourceMissing => FfiClipSaveOutcome::SourceMissing,
                O::NotFound => FfiClipSaveOutcome::NotFound,
                O::Failed(e) => FfiClipSaveOutcome::Failed {
                    message: e.to_string(),
                },
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiTrashItem {
    pub id: String,
    pub kind: FfiFavoriteKind,
    pub title: String,
    pub deleted_ms: i64,
    pub days_left: u32,
    pub byte_size: Option<u64>,
}

impl From<store::TrashItem> for FfiTrashItem {
    fn from(t: store::TrashItem) -> Self {
        FfiTrashItem {
            id: t.id.to_hex(),
            kind: t.kind.into(),
            title: t.title,
            deleted_ms: ms(t.deleted_at),
            days_left: t.days_left,
            byte_size: t.byte_size,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCollection {
    pub id: String,
    pub name: String,
    pub parent_id: Option<String>,
    /// Index into the apps' collection palette.
    pub color: u8,
    /// Live favorites directly in this collection.
    pub count: u64,
    /// Shared with the whole team (teams).
    pub team: bool,
}

impl From<store::CollectionInfo> for FfiCollection {
    fn from(c: store::CollectionInfo) -> Self {
        FfiCollection {
            id: c.id.to_hex(),
            name: c.name,
            parent_id: c.parent.map(|p| p.to_hex()),
            color: c.color,
            count: c.count,
            team: c.team,
        }
    }
}

/// Sidebar counts.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiCounts {
    pub all: u64,
    pub unsorted: u64,
    pub trash: u64,
    pub history: u64,
    /// Collection id → live favorites directly in it.
    pub by_collection: HashMap<String, u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDuplicateGroup {
    /// Stable key: "asset:<hash>" or "text:<hash>".
    pub key: String,
    pub favorite_ids: Vec<String>,
    pub title: String,
}

impl From<store::DuplicateGroup> for FfiDuplicateGroup {
    fn from(g: store::DuplicateGroup) -> Self {
        FfiDuplicateGroup {
            key: g.key,
            favorite_ids: g.favorite_ids.iter().map(|i| i.to_hex()).collect(),
            title: g.title,
        }
    }
}

/// A favorite created on this device whose file is here but has no thumbnail yet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThumbnailJob {
    pub favorite_id: String,
    pub kind: FfiFavoriteKind,
    pub file_path: String,
    pub filename: Option<String>,
    pub mime: Option<String>,
}

// ------------------------------------------------------------------ history

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiStoredAs {
    /// Text in the database.
    Text { bytes: u64 },
    /// File reference (path/bookmark); 0 bytes copied.
    Reference,
    /// Only the file name (Mac App Store build).
    NameOnly,
    /// Temporary copy in the history cache.
    CachedCopy { bytes: u64 },
    /// The cached copy expired; metadata only.
    Expired,
}

impl From<store::StoredAs> for FfiStoredAs {
    fn from(s: store::StoredAs) -> Self {
        match s {
            store::StoredAs::Text { bytes } => Self::Text { bytes },
            store::StoredAs::Reference => Self::Reference,
            store::StoredAs::NameOnly => Self::NameOnly,
            store::StoredAs::CachedCopy { bytes } => Self::CachedCopy { bytes },
            store::StoredAs::Expired => Self::Expired,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiHistoryClip {
    pub id: String,
    pub kind: FfiFavoriteKind,
    /// Text, URL or code; the file name for files; empty for pathless images.
    pub text: String,
    pub source_app: Option<String>,
    pub copied_ms: i64,
    pub byte_size: Option<u64>,
    pub stored_as: FfiStoredAs,
    pub pinned: bool,
    pub source_missing: bool,
    /// The favorite created from this clip, while it is live (deleting it anywhere clears this;
    /// restoring it brings it back). History shows the star from it.
    pub favorited_as: Option<String>,
    /// That favorite is in a Team collection: removing it from History removes it for the team.
    pub favorite_team: bool,
    pub mime: Option<String>,
    /// Name of the device it was copied on, when it came from another of your devices.
    pub from_device_name: Option<String>,
    /// For an image or file from another of your devices: download state and expiry.
    pub received_file: Option<FfiReceivedFile>,
    /// Sent here on purpose from another of your devices ("Send to …"). It stays like a clip
    /// copied here (no expiry: `received_file.expires_ms` is 0) and its file is here.
    pub sent: bool,
}

/// What a phone does with the clip copied on one of your computers (see
/// `LocalPocketNode::desktop_clip_for_clipboard`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiDesktopClipAction {
    /// Text, link or code: put `clip.text` on the clipboard now.
    Text,
    /// The file is here under a real name (`path`): put it on the clipboard as its type.
    Ready { path: String },
    /// It is downloading; ask again when the transfer finishes (History changes).
    Downloading,
    /// Larger than the automatic limit (200 MB): show a hint, the user downloads it by hand.
    TooBig,
}

/// The clip a phone should put on its clipboard when it opens.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDesktopClip {
    pub clip: FfiHistoryClip,
    pub action: FfiDesktopClipAction,
}

/// A clipboard file copied on another of your devices (downloads by itself when it qualifies,
/// see `lp_store::clip_auto`; otherwise on a tap).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReceivedFile {
    /// Being downloaded or downloaded: the user tapped it, or it downloads by itself.
    pub requested: bool,
    /// The file is on this device.
    pub downloaded: bool,
    /// When it is deleted here (or can no longer be downloaded), Unix ms.
    pub expires_ms: i64,
}

/// A one-time invite this device shows as a QR code and as text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiInvite {
    /// `XXXX-XXXX`.
    pub code: String,
    /// The joiner becomes another of your devices ("Add my device"); otherwise a new person
    /// ("Invite family").
    pub my_device: bool,
    pub expires_ms: i64,
    /// Port this device listens on (for the QR code; the app adds its addresses).
    pub port: Option<u16>,
}

impl From<store::HistoryClip> for FfiHistoryClip {
    fn from(c: store::HistoryClip) -> Self {
        FfiHistoryClip {
            id: c.id.to_hex(),
            kind: c.kind.into(),
            text: c.text,
            source_app: c.source_app,
            copied_ms: c.copied_at_ms as i64,
            byte_size: c.byte_size,
            stored_as: c.stored_as.into(),
            pinned: c.pinned,
            source_missing: c.source_missing,
            favorited_as: c.favorited_as.map(|f| f.to_hex()),
            favorite_team: false,
            from_device_name: None,
            received_file: None,
            mime: c.mime,
            sent: c.sent,
        }
    }
}

/// What the clipboard monitor captured.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiClipInput {
    Text {
        text: String,
    },
    Link {
        text: String,
    },
    Code {
        text: String,
    },
    /// Image bytes with no file behind them (screenshot); cached under the size cap.
    Image {
        bytes: Vec<u8>,
        mime: String,
    },
    /// A file reference (0 bytes copied). `bookmark`: security-scoped bookmark data;
    /// `name_only`: only the name is recorded (Mac App Store build).
    File {
        path: String,
        bookmark: Option<Vec<u8>>,
        name_only: bool,
        byte_size: Option<u64>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNewClip {
    pub content: FfiClipInput,
    pub source_app: Option<String>,
}

impl From<FfiNewClip> for store::NewClip {
    fn from(c: FfiNewClip) -> Self {
        use store::ClipContent as C;
        let content = match c.content {
            FfiClipInput::Text { text } => C::Text(text),
            FfiClipInput::Link { text } => C::Link(text),
            FfiClipInput::Code { text } => C::Code(text),
            FfiClipInput::Image { bytes, mime } => C::Image { bytes, mime },
            FfiClipInput::File {
                path,
                bookmark,
                name_only,
                byte_size,
            } => C::File {
                path: path.into(),
                bookmark,
                name_only,
                byte_size,
            },
        };
        store::NewClip {
            content,
            source_app: c.source_app.filter(|s| !s.is_empty()),
            copied_at_ms: None,
        }
    }
}

/// One file of a clipboard batch (`files_for_clipboard`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiClipboardFile {
    pub clip_id: String,
    /// Absolute path to put on the clipboard.
    pub path: String,
    /// False when only the stored file (no name, no extension) could be given.
    pub named: bool,
}

/// A clip's content, for copying it again.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiClipContent {
    Text {
        text: String,
    },
    /// A cached copy owned by the core (pathless image).
    File {
        path: String,
    },
    /// The original file. When `bookmark` is set the app resolves it (security scope) and
    /// uses `path` only as a fallback.
    Reference {
        path: String,
        bookmark: Option<Vec<u8>>,
    },
    /// Gone: source moved, cache expired, or name-only.
    Unavailable,
}

pub(crate) fn clip_content(c: store::HistoryClip) -> FfiClipContent {
    if c.kind.is_textual() {
        return FfiClipContent::Text { text: c.text };
    }
    match c.stored_as {
        store::StoredAs::CachedCopy { .. } => match c.cache_path {
            Some(p) => FfiClipContent::File { path: path_str(&p) },
            None => FfiClipContent::Unavailable,
        },
        store::StoredAs::Reference if !c.source_missing => match c.file_path {
            Some(p) => FfiClipContent::Reference {
                path: path_str(&p),
                bookmark: c.bookmark,
            },
            None => FfiClipContent::Unavailable,
        },
        _ => FfiClipContent::Unavailable,
    }
}

// ------------------------------------------------------------------ group and sync

/// What a joining device becomes (teams).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiJoinAs {
    /// A new person in the team; `name` is what teammates see.
    NewPerson { name: Option<String> },
    /// Another device of the person whose device it joins through, with the code that device
    /// shows under "Add my device".
    MyDevice { code: String },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMember {
    pub device_id: String,
    pub name: String,
    pub kind: FfiDeviceKind,
    pub is_this_device: bool,
    pub online: bool,
    pub removed: bool,
    /// `SavedHere` for this device; otherwise delivery of this device's changes to it.
    pub status: FfiDeviceStatus,
    /// Last completed exchange (0 = never).
    pub last_seen_ms: i64,
    pub pending_changes: u64,
    /// The person this device belongs to (teams): equal ids = the same person.
    pub person_id: String,
    /// That person's name, if they set one.
    pub person_name: Option<String>,
}

impl From<node::MemberInfo> for FfiMember {
    fn from(m: node::MemberInfo) -> Self {
        FfiMember {
            device_id: m.device.to_hex(),
            name: m.name,
            kind: m.kind.into(),
            is_this_device: m.is_self,
            online: m.online,
            removed: m.removed,
            status: m.status.into(),
            last_seen_ms: ms(m.last_seen),
            pending_changes: m.pending_changes,
            person_id: m.person.to_hex(),
            person_name: m.person_name,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiGroupState {
    /// Linked to other devices of mine, or in a shared group.
    pub in_group: bool,
    /// In a shared group (other people; Team collections). My devices stay linked either way.
    pub in_shared: bool,
    /// Another member removed this device; sync stopped, data kept.
    pub removed: bool,
    pub this_device_id: String,
    pub this_name: String,
    /// Password epoch (1 = original password).
    pub epoch: Option<u32>,
    /// Every device in the log (removed ones flagged), this device first.
    pub members: Vec<FfiMember>,
    pub password_change_recommended: bool,
    pub password_known: bool,
    /// Wrong passwords tried against this device since start.
    pub join_failures: u32,
    /// Short code this device shows during setup (TXT `c`).
    pub short_code: String,
    /// This device's person (teams).
    pub my_person_id: String,
    pub my_person_name: Option<String>,
    /// More than one person: favorites are "Only me" unless in a Team collection.
    pub is_team: bool,
    /// Made by a nearby invite: the password is random, nobody knows it, and it changes by
    /// itself after a removal (no password to show, type or change).
    pub auto_password: bool,
}

impl From<node::GroupState> for FfiGroupState {
    fn from(g: node::GroupState) -> Self {
        FfiGroupState {
            in_group: g.in_group,
            in_shared: g.in_shared,
            removed: g.removed,
            this_device_id: g.this_device.to_hex(),
            this_name: g.this_name,
            epoch: g.epoch,
            members: g.members.into_iter().map(Into::into).collect(),
            password_change_recommended: g.password_change_recommended,
            password_known: g.password_known,
            join_failures: g.join_failures,
            short_code: g.short_code,
            my_person_id: g.my_person.to_hex(),
            my_person_name: g.my_person_name,
            is_team: g.is_team,
            auto_password: g.auto_password,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiJoinResult {
    pub admitter_name: String,
    pub members: Vec<FfiMember>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSyncStatus {
    pub phase: FfiSyncPhase,
    pub online_peers: u32,
    pub total_peers: u32,
    /// Records some member has not acknowledged yet.
    pub pending_changes: u64,
    pub transfers_in_flight: u32,
}

impl From<node::SyncStatus> for FfiSyncStatus {
    fn from(s: node::SyncStatus) -> Self {
        FfiSyncStatus {
            phase: s.phase.into(),
            online_peers: s.online_peers,
            total_peers: s.total_peers,
            pending_changes: s.pending_changes,
            transfers_in_flight: s.transfers_in_flight,
        }
    }
}

/// What the app advertises over Bonjour.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiDiscoveryInfo {
    /// `_localpocket._tcp`
    pub service_type: String,
    pub instance_name: String,
    pub port: u16,
    /// Keys `v`, `k`, `n`, `c` and (in a group) `g`.
    pub txt: HashMap<String, String>,
}

impl From<node::DiscoveryInfo> for FfiDiscoveryInfo {
    fn from(d: node::DiscoveryInfo) -> Self {
        FfiDiscoveryInfo {
            service_type: d.service_type,
            instance_name: d.instance_name,
            port: d.port,
            txt: d.txt.into_iter().collect(),
        }
    }
}

/// One Bonjour result (or a manual entry).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiPeer {
    pub host: String,
    pub port: u16,
    /// TXT `c`.
    pub short_code: Option<String>,
    /// TXT `g` (My devices).
    pub group_tag: Option<String>,
    /// TXT `s` (the shared group).
    pub shared_tag: Option<String>,
    pub instance_name: Option<String>,
    /// TXT `k`.
    pub kind: Option<String>,
    /// TXT `n` (the model, never the user's device name).
    pub model: Option<String>,
    /// TXT `i == "1"`: accepts nearby invites.
    pub invites: bool,
    /// TXT `j == "1"`: takes "Ask to join" requests (in a group). Older builds never send it.
    pub join_requests: bool,
}

impl From<FfiPeer> for node::DiscoveredPeer {
    fn from(p: FfiPeer) -> Self {
        node::DiscoveredPeer {
            host: p.host,
            port: p.port,
            short_code: p.short_code,
            group_tag: p.group_tag,
            shared_tag: p.shared_tag,
            instance_name: p.instance_name,
            kind: p.kind,
            model: p.model,
            invites: p.invites,
            join_requests: p.join_requests,
        }
    }
}

// ------------------------------------------------------------------ nearby invites

/// A device on this network that can be invited (not in this device's group).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiNearbyDevice {
    /// Pass to `invite`.
    pub id: String,
    /// What it advertises ("iPhone 17"); never the user's device name.
    pub model: String,
    pub kind: FfiDeviceKind,
    /// Four digits that device shows on its Devices screen.
    pub short_code: Option<String>,
    /// It is in another group (it leaves that one if it accepts).
    pub in_other_group: bool,
    /// It is in a group and takes "Ask to join" requests (`ask_to_join`).
    pub can_ask_to_join: bool,
}

impl From<node::NearbyDevice> for FfiNearbyDevice {
    fn from(d: node::NearbyDevice) -> Self {
        FfiNearbyDevice {
            id: d.id,
            model: d.model,
            kind: d.kind.into(),
            short_code: d.short_code,
            in_other_group: d.in_other_group,
            can_ask_to_join: d.can_ask_to_join,
        }
    }
}

/// An "Ask to join" request this device sent; the answer arrives as
/// `FfiEvent::JoinRequestAnswered`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutgoingJoinRequest {
    pub id: u64,
    /// Two digits (0–99) the other device shows too. Show with two digits ("07").
    pub number: u8,
}

/// Someone nearby asks to join this device's shared group.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiIncomingJoinRequest {
    pub id: u64,
    /// The name they typed, else their device model ("iPhone 17").
    pub from_name: String,
    pub from_kind: FfiDeviceKind,
    /// Must match the number on the asking device.
    pub number: u8,
}

impl From<node::IncomingJoinRequest> for FfiIncomingJoinRequest {
    fn from(r: node::IncomingJoinRequest) -> Self {
        FfiIncomingJoinRequest {
            id: r.id,
            from_name: r.from_name,
            from_kind: r.from_kind.into(),
            number: r.number,
        }
    }
}

/// An invitation this device sent; the answer arrives as `FfiEvent::InviteAnswered`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiOutgoingInvite {
    pub id: u64,
    /// Two digits (0–99) the other device shows too. Show with two digits ("07").
    pub number: u8,
}

/// The invitation waiting for an answer on this device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiIncomingInvite {
    pub id: u64,
    /// The inviting device's name.
    pub from_name: String,
    pub from_kind: FfiDeviceKind,
    /// The inviting person's name, if set.
    pub person_name: Option<String>,
    /// Named people in that group (the inviter's person first).
    pub people: Vec<String>,
    /// Must match the number on the inviting device.
    pub number: u8,
    /// "Add my device": accepting makes this another device of the inviter's person (it then
    /// gets all favorites, Only me included).
    pub mine: bool,
}

impl From<node::IncomingInvite> for FfiIncomingInvite {
    fn from(i: node::IncomingInvite) -> Self {
        FfiIncomingInvite {
            id: i.id,
            from_name: i.from_name,
            from_kind: i.from_kind.into(),
            person_name: i.person_name,
            people: i.people,
            number: i.number,
            mine: i.mine,
        }
    }
}

/// How an invitation this device sent ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiInviteOutcome {
    Joined,
    Declined,
    Busy,
    AlreadyMember,
    NoAnswer,
    Failed,
}

impl From<lp_model::InviteOutcome> for FfiInviteOutcome {
    fn from(o: lp_model::InviteOutcome) -> Self {
        use lp_model::InviteOutcome as O;
        match o {
            O::Joined => Self::Joined,
            O::Declined => Self::Declined,
            O::Busy => Self::Busy,
            O::AlreadyMember => Self::AlreadyMember,
            O::NoAnswer => Self::NoAnswer,
            O::Failed => Self::Failed,
        }
    }
}

// ------------------------------------------------------------------ settings and storage

/// App settings (local, never synced). Mirrors LocalPocketKit's `Settings`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSettings {
    pub history_enabled: bool,
    /// 7, 30, 90; 0 = forever.
    pub history_retention_days: u32,
    pub history_cache_limit_mb: u64,
    pub skip_concealed: bool,
    pub excluded_apps: Vec<String>,
    /// 5, 20, 100; -1 = always.
    pub phone_auto_download_mb: i64,
    pub check_clipboard_on_open: bool,
    pub sync_paused: bool,
    /// Share copied text, images and files with your other devices (never teammates).
    pub clipboard_sync: bool,
    /// Minutes a received image or file stays (default 30).
    pub clip_file_minutes: u32,
    /// Put what your other devices send here ("Send to …") on the clipboard (default on).
    pub sent_to_clipboard: bool,
    /// On a phone: put what was just copied on one of your computers on this phone's
    /// clipboard when the app opens (default on; only while `clipboard_sync` is on).
    pub desktop_clip_to_clipboard: bool,
}

impl From<store::Settings> for FfiSettings {
    fn from(s: store::Settings) -> Self {
        FfiSettings {
            history_enabled: s.history_enabled,
            history_retention_days: s.history_retention_days,
            history_cache_limit_mb: s.history_cache_limit_mb,
            skip_concealed: s.skip_concealed,
            excluded_apps: s.excluded_apps,
            phone_auto_download_mb: s.phone_auto_download_mb,
            check_clipboard_on_open: s.check_clipboard_on_open,
            sync_paused: s.sync_paused,
            clipboard_sync: s.clipboard_sync,
            clip_file_minutes: s.clip_file_minutes,
            sent_to_clipboard: s.sent_to_clipboard,
            desktop_clip_to_clipboard: s.desktop_clip_to_clipboard,
        }
    }
}

impl From<FfiSettings> for store::Settings {
    fn from(s: FfiSettings) -> Self {
        store::Settings {
            history_enabled: s.history_enabled,
            history_retention_days: s.history_retention_days,
            history_cache_limit_mb: s.history_cache_limit_mb,
            skip_concealed: s.skip_concealed,
            excluded_apps: s.excluded_apps,
            phone_auto_download_mb: s.phone_auto_download_mb,
            check_clipboard_on_open: s.check_clipboard_on_open,
            sync_paused: s.sync_paused,
            clipboard_sync: s.clipboard_sync,
            clip_file_minutes: s.clip_file_minutes,
            sent_to_clipboard: s.sent_to_clipboard,
            desktop_clip_to_clipboard: s.desktop_clip_to_clipboard,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiStorageReport {
    pub favorites_bytes: u64,
    pub history_cache_bytes: u64,
    pub history_cache_limit_bytes: u64,
    pub trash_bytes: u64,
    pub partial_bytes: u64,
    pub database_bytes: u64,
}

impl From<store::StorageReport> for FfiStorageReport {
    fn from(r: store::StorageReport) -> Self {
        FfiStorageReport {
            favorites_bytes: r.favorites_bytes,
            history_cache_bytes: r.history_cache_bytes,
            history_cache_limit_bytes: r.history_cache_limit_bytes,
            trash_bytes: r.trash_bytes,
            partial_bytes: r.partial_bytes,
            database_bytes: r.database_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiMaintenanceReport {
    pub trash_purged: u64,
    pub clips_removed: u64,
    pub cache_bytes_freed: u64,
    pub assets_removed: u64,
    pub asset_bytes_freed: u64,
    pub tombstones_collected: u64,
    pub members_marked_stale: u64,
    pub bytes_evicted: u64,
}

impl From<node::NodeMaintenanceReport> for FfiMaintenanceReport {
    fn from(r: node::NodeMaintenanceReport) -> Self {
        FfiMaintenanceReport {
            trash_purged: r.store.trash_purged as u64,
            clips_removed: r.store.history.clips_removed as u64,
            cache_bytes_freed: r.store.history.cache_bytes_freed,
            assets_removed: r.store.gc.assets_removed as u64,
            asset_bytes_freed: r.store.gc.bytes_freed,
            tombstones_collected: r.tombstones_collected as u64,
            members_marked_stale: r.members_marked_stale as u64,
            bytes_evicted: r.bytes_evicted,
        }
    }
}

/// `host:port` with IPv6 literals bracketed.
pub(crate) fn endpoint(host: &str, port: u16) -> String {
    let h = host.trim().trim_end_matches('.');
    if h.contains(':') && !h.starts_with('[') {
        format!("[{h}]:{port}")
    } else {
        format!("{h}:{port}")
    }
}

#[allow(dead_code)]
pub(crate) fn hash(s: &str) -> Result<AssetHash, FfiError> {
    AssetHash::from_hex(s.trim()).ok_or_else(|| FfiError::NotFound {
        what: format!("hash {s}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: parse a record id's hex (as is, padded with whitespace, upper case), "zz", blank and
    // missing optional ids, a padded optional id; the device id "ab" x 16 (as is, padded, upper
    // case), and bad device ids: 30 hex chars, 30 hex chars + "zz", 34 hex chars.
    // Expected: each record-id form gives back the same id; "zz" gives exactly
    // NotFound{what: "id zz"}; "  " and None give Ok(None); the padded optional id gives Some(id);
    // every device-id form gives exactly DeviceId([0xab; 16]); each bad device id gives exactly
    // NotFound{what: "device <that text>"}.
    #[test]
    fn ids_parse_and_reject() {
        let id = RecordId::new();
        let hex = id.to_hex();
        assert_eq!(rid(&hex).unwrap(), id);
        assert_eq!(rid(&format!("  {hex}\n")).unwrap(), id);
        assert_eq!(rid(&hex.to_uppercase()).unwrap(), id);
        assert_eq!(
            rid("zz"),
            Err(FfiError::NotFound {
                what: "id zz".into()
            })
        );
        assert_eq!(opt_rid(&Some("  ".into())).unwrap(), None);
        assert_eq!(opt_rid(&None).unwrap(), None);
        assert_eq!(opt_rid(&Some(format!(" {hex} "))).unwrap(), Some(id));

        let dev = DeviceId([0xab; 16]);
        let dhex = "ab".repeat(16);
        assert_eq!(did(&dhex), Ok(dev));
        assert_eq!(did(&format!(" {dhex}\t")), Ok(dev));
        assert_eq!(did(&dhex.to_uppercase()), Ok(dev));
        let short = "ab".repeat(15);
        assert_eq!(
            did(&short),
            Err(FfiError::NotFound {
                what: format!("device {short}")
            })
        );
        let bad = format!("{}zz", "ab".repeat(15));
        assert_eq!(
            did(&bad),
            Err(FfiError::NotFound {
                what: format!("device {bad}")
            })
        );
        let long = "ab".repeat(17);
        assert_eq!(
            did(&long),
            Err(FfiError::NotFound {
                what: format!("device {long}")
            })
        );
    }

    // Case: format host + port for IPv4, a name with a trailing dot, scoped IPv6, bracketed IPv6.
    // Expected: "127.0.0.1:5", "Studio.local:7" (dot dropped), "[fe80::1%en0]:9", "[::1]:9".
    #[test]
    fn endpoints_bracket_ipv6() {
        assert_eq!(endpoint("127.0.0.1", 5), "127.0.0.1:5");
        assert_eq!(endpoint("Studio.local.", 7), "Studio.local:7");
        assert_eq!(endpoint("fe80::1%en0", 9), "[fe80::1%en0]:9");
        assert_eq!(endpoint("[::1]", 9), "[::1]:9");
    }

    // Case: convert every FavoriteKind and DeviceKind, a Settings value and LocalState::Downloading
    // to the FFI types and back.
    // Expected: every kind and the Settings come back equal; Downloading{have: 3} maps to
    // FfiLocalState::Downloading{have: 3}.
    #[test]
    fn enums_round_trip() {
        for k in [
            FavoriteKind::Text,
            FavoriteKind::Link,
            FavoriteKind::Image,
            FavoriteKind::Video,
            FavoriteKind::File,
            FavoriteKind::Code,
        ] {
            assert_eq!(FavoriteKind::from(FfiFavoriteKind::from(k)), k);
        }
        for k in [
            DeviceKind::Mac,
            DeviceKind::Iphone,
            DeviceKind::Ipad,
            DeviceKind::Windows,
            DeviceKind::Android,
            DeviceKind::Other,
        ] {
            assert_eq!(DeviceKind::from(FfiDeviceKind::from(k)), k);
        }
        let s = store::Settings {
            excluded_apps: vec!["com.x".into()],
            phone_auto_download_mb: -1,
            ..Default::default()
        };
        assert_eq!(store::Settings::from(FfiSettings::from(s.clone())), s);
        assert_eq!(
            FfiLocalState::from(store::LocalState::Downloading { have: 3 }),
            FfiLocalState::Downloading { have: 3 }
        );
    }

    // Case: a file clip stored by Reference, then with source_missing, stored as NameOnly, and as a Link.
    // Expected: Reference{path "/tmp/a.pdf", bookmark [1, 2]}; source_missing and NameOnly give
    // Unavailable; the link gives Text{"https://x"}.
    #[test]
    fn clip_content_by_storage() {
        let base = store::HistoryClip {
            id: RecordId::new(),
            kind: FavoriteKind::File,
            text: "a.pdf".into(),
            source_app: None,
            copied_at_ms: 1,
            byte_size: None,
            stored_as: store::StoredAs::Reference,
            pinned: false,
            source_missing: false,
            favorited_as: None,
            file_path: Some("/tmp/a.pdf".into()),
            bookmark: Some(vec![1, 2]),
            mime: None,
            cache_path: None,
            from_device: None,
            asset_hash: None,
            want: false,
            downloaded_at_ms: None,
            sent: false,
        };
        assert_eq!(
            clip_content(base.clone()),
            FfiClipContent::Reference {
                path: "/tmp/a.pdf".into(),
                bookmark: Some(vec![1, 2])
            }
        );
        assert_eq!(
            clip_content(store::HistoryClip {
                source_missing: true,
                ..base.clone()
            }),
            FfiClipContent::Unavailable
        );
        assert_eq!(
            clip_content(store::HistoryClip {
                stored_as: store::StoredAs::NameOnly,
                ..base.clone()
            }),
            FfiClipContent::Unavailable
        );
        assert_eq!(
            clip_content(store::HistoryClip {
                kind: FavoriteKind::Link,
                text: "https://x".into(),
                ..base
            }),
            FfiClipContent::Text {
                text: "https://x".into()
            }
        );
    }
}

/// Every conversion across the boundary, variant by variant and field by field.
#[cfg(test)]
mod conversion_tests {
    use super::*;
    use lp_model::{AssetRef, ConflictSide, Dot};
    use std::path::PathBuf;

    const ID_A: RecordId = RecordId([0xa1; 16]);
    const ID_B: RecordId = RecordId([0xb2; 16]);
    const DEV: DeviceId = DeviceId([0xd0; 16]);
    const OTHER: DeviceId = DeviceId([0x0e; 16]);
    const HASH: AssetHash = AssetHash([0x5a; 32]);
    const THUMB: AssetHash = AssetHash([0x7b; 32]);

    fn hex16(b: &str) -> String {
        b.repeat(16)
    }

    // ---------------------------------------------------------------- ids, times, paths

    // Case: record ids as strings: exact, upper case, with surrounding spaces, too short,
    // too long, non-hex, empty, unicode.
    // Expected: the first three parse to the id; everything else is NotFound{"id <input>"}
    // with the input echoed unchanged.
    #[test]
    fn rid_table() {
        let good = hex16("a1");
        assert_eq!(rid(&good), Ok(ID_A));
        assert_eq!(rid(&good.to_uppercase()), Ok(ID_A));
        assert_eq!(rid(&format!("  {good}\n")), Ok(ID_A));
        for bad in [
            "",
            " ",
            "a1",
            &good[..31],
            &format!("{good}a1"),
            &"zz".repeat(16),
            "收藏夹",
            "😀😀😀😀😀😀😀😀",
        ] {
            assert_eq!(
                rid(bad),
                Err(FfiError::NotFound {
                    what: format!("id {bad}")
                }),
                "{bad:?}"
            );
        }
    }

    // Case: lists of ids: empty, all valid, one invalid in the middle.
    // Expected: empty → empty; valid → the ids in order; any invalid one fails the whole
    // list with NotFound naming that entry.
    #[test]
    fn rids_table() {
        assert_eq!(rids(&[]), Ok(vec![]));
        assert_eq!(rids(&[hex16("b2"), hex16("a1")]), Ok(vec![ID_B, ID_A]));
        assert_eq!(
            rids(&[hex16("a1"), "nope".into(), hex16("b2")]),
            Err(FfiError::NotFound {
                what: "id nope".into()
            })
        );
    }

    // Case: optional ids: None, empty, spaces, valid, invalid.
    // Expected: None, empty and spaces mean "no id" (Ok(None)); valid → Some(id); invalid →
    // NotFound.
    #[test]
    fn opt_rid_table() {
        assert_eq!(opt_rid(&None), Ok(None));
        assert_eq!(opt_rid(&Some(String::new())), Ok(None));
        assert_eq!(opt_rid(&Some(" \t".into())), Ok(None));
        assert_eq!(opt_rid(&Some(hex16("a1"))), Ok(Some(ID_A)));
        assert_eq!(
            opt_rid(&Some("xyz".into())),
            Err(FfiError::NotFound {
                what: "id xyz".into()
            })
        );
    }

    // Case: device ids and asset hashes as strings (valid with spaces, and invalid).
    // Expected: valid ones parse; invalid ones are NotFound{"device <s>"} / {"hash <s>"}.
    #[test]
    fn did_and_hash_table() {
        assert_eq!(did(&format!(" {} ", hex16("d0"))), Ok(DEV));
        assert_eq!(
            did("d0"),
            Err(FfiError::NotFound {
                what: "device d0".into()
            })
        );
        assert_eq!(
            did(&"5a".repeat(32)),
            Err(FfiError::NotFound {
                what: format!("device {}", "5a".repeat(32))
            }),
            "a 32-byte hash is not a device id"
        );
        assert_eq!(hash(&"5a".repeat(32)), Ok(HASH));
        assert_eq!(
            hash(&hex16("5a")),
            Err(FfiError::NotFound {
                what: format!("hash {}", hex16("5a"))
            })
        );
    }

    // Case: hybrid logical clock values converted to milliseconds.
    // Expected: the wall-clock part only (the counter is dropped); zero stays 0.
    #[test]
    fn ms_drops_the_counter() {
        assert_eq!(ms(Hlc::ZERO), 0);
        assert_eq!(ms(Hlc::new(1_700_000_000_123, 0)), 1_700_000_000_123);
        assert_eq!(ms(Hlc::new(1_700_000_000_123, 65535)), 1_700_000_000_123);
        assert_eq!(ms(Hlc::new(1, 7)), 1);
    }

    // Case: paths with spaces, unicode and an emoji.
    // Expected: the same text back.
    #[test]
    fn path_str_keeps_unicode() {
        for p in [
            "/tmp/a b/c.pdf",
            "/用户/文档/报告.pdf",
            "/x/📎 clip.png",
            "",
        ] {
            assert_eq!(path_str(Path::new(p)), p);
        }
    }

    // Case: host and port pairs as the apps pass them (Bonjour host names with a trailing
    // dot, spaces, IPv4, bare and bracketed IPv6, scoped IPv6, upper case).
    // Expected: `host:port`, the trailing dot and spaces removed, bare IPv6 bracketed, case
    // kept.
    #[test]
    fn endpoint_table() {
        let rows = [
            (("192.168.1.20", 52011), "192.168.1.20:52011"),
            (("  Studio-Mac.local.  ", 7), "Studio-Mac.local:7"),
            (("localhost", 65535), "localhost:65535"),
            (("::1", 9), "[::1]:9"),
            (("[::1]", 9), "[::1]:9"),
            (("fe80::1%en0", 9), "[fe80::1%en0]:9"),
            (("MAC.LOCAL", 1), "MAC.LOCAL:1"),
            (("", 5), ":5"),
        ];
        for ((host, port), want) in rows {
            assert_eq!(endpoint(host, port), want, "{host:?}");
        }
    }

    // ---------------------------------------------------------------- enums

    // Case: every variant of every enum that crosses the boundary, in each direction that
    // exists.
    // Expected: the variant of the same name (payloads unchanged).
    #[test]
    fn every_enum_variant_maps_to_its_namesake() {
        use node::{DeliveryState as NS, DeviceStatus as ND, SyncPhase as NP};
        use store::{ConflictChoice as SC, KindFilter as SK, LocalState as SL, StoredAs as SS};

        // Profile (FFI → core only).
        assert_eq!(
            store::Profile::from(FfiProfile::Desktop),
            store::Profile::Desktop
        );
        assert_eq!(
            store::Profile::from(FfiProfile::Phone),
            store::Profile::Phone
        );

        // Device kind, both directions.
        let kinds = [
            (DeviceKind::Mac, FfiDeviceKind::Mac),
            (DeviceKind::Iphone, FfiDeviceKind::Iphone),
            (DeviceKind::Ipad, FfiDeviceKind::Ipad),
            (DeviceKind::Windows, FfiDeviceKind::Windows),
            (DeviceKind::Android, FfiDeviceKind::Android),
            (DeviceKind::Other, FfiDeviceKind::Other),
        ];
        for (core, ffi) in kinds {
            assert_eq!(FfiDeviceKind::from(core), ffi);
            assert_eq!(DeviceKind::from(ffi), core);
        }

        // Favorite kind, both directions.
        let fav = [
            (FavoriteKind::Text, FfiFavoriteKind::Text),
            (FavoriteKind::Link, FfiFavoriteKind::Link),
            (FavoriteKind::Image, FfiFavoriteKind::Image),
            (FavoriteKind::Video, FfiFavoriteKind::Video),
            (FavoriteKind::File, FfiFavoriteKind::File),
            (FavoriteKind::Code, FfiFavoriteKind::Code),
        ];
        for (core, ffi) in fav {
            assert_eq!(FfiFavoriteKind::from(core), ffi);
            assert_eq!(FavoriteKind::from(ffi), core);
        }

        // Kind filter (FFI → core).
        let filters = [
            (FfiKindFilter::All, SK::All),
            (FfiKindFilter::Text, SK::Text),
            (FfiKindFilter::Links, SK::Links),
            (FfiKindFilter::Images, SK::Images),
            (FfiKindFilter::Files, SK::Files),
        ];
        for (ffi, core) in filters {
            assert_eq!(SK::from(ffi), core);
        }

        // Local state (core → FFI), including boundary byte counts.
        let local = [
            (SL::None, FfiLocalState::None),
            (SL::Local, FfiLocalState::Local),
            (SL::Remote, FfiLocalState::Remote),
            (
                SL::Downloading { have: 0 },
                FfiLocalState::Downloading { have: 0 },
            ),
            (
                SL::Downloading { have: u64::MAX },
                FfiLocalState::Downloading { have: u64::MAX },
            ),
        ];
        for (core, ffi) in local {
            assert_eq!(FfiLocalState::from(core), ffi);
        }

        // Delivery badge (core → FFI).
        let delivery = [
            (NS::OnlyHere, FfiDeliveryState::OnlyHere),
            (NS::Synced, FfiDeliveryState::Synced),
            (NS::Sending, FfiDeliveryState::Sending),
            (NS::Waiting, FfiDeliveryState::Waiting),
            (NS::Conflict, FfiDeliveryState::Conflict),
        ];
        for (core, ffi) in delivery {
            assert_eq!(FfiDeliveryState::from(core), ffi);
        }

        // Device status (core → FFI).
        let status = [
            (ND::SavedHere, FfiDeviceStatus::SavedHere),
            (
                ND::DownloadsWhenOpened,
                FfiDeviceStatus::DownloadsWhenOpened,
            ),
            (
                ND::Downloading { have: 3, total: 9 },
                FfiDeviceStatus::Downloading { have: 3, total: 9 },
            ),
            (
                ND::Downloading { have: 0, total: 0 },
                FfiDeviceStatus::Downloading { have: 0, total: 0 },
            ),
            (ND::UpToDate, FfiDeviceStatus::UpToDate),
            (ND::Sending, FfiDeviceStatus::Sending),
            (ND::WaitingForNetwork, FfiDeviceStatus::WaitingForNetwork),
            (ND::Paused, FfiDeviceStatus::Paused),
            (ND::Offline, FfiDeviceStatus::Offline),
            (ND::UpdateRequired, FfiDeviceStatus::UpdateRequired),
        ];
        for (core, ffi) in status {
            assert_eq!(FfiDeviceStatus::from(core), ffi);
        }

        // Conflict choice (FFI → core).
        assert_eq!(SC::from(FfiConflictChoice::A), SC::A);
        assert_eq!(SC::from(FfiConflictChoice::B), SC::B);
        assert_eq!(SC::from(FfiConflictChoice::KeepBoth), SC::KeepBoth);

        // Sync phase (core → FFI).
        let phases = [
            (NP::NoGroup, FfiSyncPhase::NoGroup),
            (NP::RemovedFromGroup, FfiSyncPhase::RemovedFromGroup),
            (NP::Paused, FfiSyncPhase::Paused),
            (NP::WaitingForNetwork, FfiSyncPhase::WaitingForNetwork),
            (NP::Offline, FfiSyncPhase::Offline),
            (NP::Syncing, FfiSyncPhase::Syncing),
            (NP::UpToDate, FfiSyncPhase::UpToDate),
        ];
        for (core, ffi) in phases {
            assert_eq!(FfiSyncPhase::from(core), ffi);
        }

        // History storage (core → FFI).
        let stored = [
            (SS::Text { bytes: 0 }, FfiStoredAs::Text { bytes: 0 }),
            (SS::Text { bytes: 12 }, FfiStoredAs::Text { bytes: 12 }),
            (SS::Reference, FfiStoredAs::Reference),
            (SS::NameOnly, FfiStoredAs::NameOnly),
            (
                SS::CachedCopy { bytes: 4096 },
                FfiStoredAs::CachedCopy { bytes: 4096 },
            ),
            (SS::Expired, FfiStoredAs::Expired),
        ];
        for (core, ffi) in stored {
            assert_eq!(FfiStoredAs::from(core), ffi);
        }
    }

    // ---------------------------------------------------------------- favorites

    fn full_summary() -> store::FavoriteSummary {
        store::FavoriteSummary {
            id: ID_A,
            kind: FavoriteKind::Video,
            title: "演示 demo 🎬".into(),
            excerpt: Some("first words".into()),
            filename: Some("demo.mov".into()),
            mime: Some("video/quicktime".into()),
            info: Some("2:14".into()),
            collection: Some(ID_B),
            pinned: true,
            byte_size: Some(5_000_000_000),
            asset: Some(HASH),
            thumb: Some(THUMB),
            thumb_path: Some(PathBuf::from("/data/assets/7b/7b/thumb")),
            local_state: store::LocalState::Downloading { have: 77 },
            has_conflict: true,
            last_change_seq: 42,
            origin_device: OTHER,
            created: Hlc::new(1_000, 5),
            updated: Hlc::new(2_000, 9),
        }
    }

    // Case: a list row with every optional field set, created on another device.
    // Expected: every field carried over: ids and hashes as lower-case hex, times in ms,
    // `has_thumbnail` true, `origin_is_this_device` false, the delivery badge as given.
    #[test]
    fn summary_with_every_field() {
        assert_eq!(
            summary(full_summary(), node::DeliveryState::Sending, DEV),
            FfiFavoriteSummary {
                id: hex16("a1"),
                kind: FfiFavoriteKind::Video,
                title: "演示 demo 🎬".into(),
                excerpt: Some("first words".into()),
                filename: Some("demo.mov".into()),
                mime: Some("video/quicktime".into()),
                info: Some("2:14".into()),
                collection_id: Some(hex16("b2")),
                pinned: true,
                byte_size: Some(5_000_000_000),
                asset_hash: Some("5a".repeat(32)),
                has_thumbnail: true,
                thumbnail_path: Some("/data/assets/7b/7b/thumb".into()),
                local_state: FfiLocalState::Downloading { have: 77 },
                delivery: FfiDeliveryState::Sending,
                has_conflict: true,
                origin_device_id: hex16("0e"),
                origin_is_this_device: false,
                created_ms: 1_000,
                updated_ms: 2_000,
            }
        );
    }

    // Case: a list row with every optional field empty, created on this device; and a row
    // whose thumbnail exists in the record but is not on this device.
    // Expected: all options None, `has_thumbnail` false, `origin_is_this_device` true; with a
    // thumbnail hash but no local path: `has_thumbnail` true and `thumbnail_path` None.
    #[test]
    fn summary_with_no_optional_field() {
        let bare = store::FavoriteSummary {
            kind: FavoriteKind::Text,
            title: String::new(),
            excerpt: None,
            filename: None,
            mime: None,
            info: None,
            collection: None,
            pinned: false,
            byte_size: None,
            asset: None,
            thumb: None,
            thumb_path: None,
            local_state: store::LocalState::None,
            has_conflict: false,
            origin_device: DEV,
            created: Hlc::ZERO,
            updated: Hlc::ZERO,
            ..full_summary()
        };
        assert_eq!(
            summary(bare.clone(), node::DeliveryState::OnlyHere, DEV),
            FfiFavoriteSummary {
                id: hex16("a1"),
                kind: FfiFavoriteKind::Text,
                title: String::new(),
                excerpt: None,
                filename: None,
                mime: None,
                info: None,
                collection_id: None,
                pinned: false,
                byte_size: None,
                asset_hash: None,
                has_thumbnail: false,
                thumbnail_path: None,
                local_state: FfiLocalState::None,
                delivery: FfiDeliveryState::OnlyHere,
                has_conflict: false,
                origin_device_id: hex16("d0"),
                origin_is_this_device: true,
                created_ms: 0,
                updated_ms: 0,
            }
        );
        let remote_thumb = store::FavoriteSummary {
            thumb: Some(THUMB),
            ..bare
        };
        let s = summary(remote_thumb, node::DeliveryState::Synced, DEV);
        assert!(s.has_thumbnail);
        assert_eq!(s.thumbnail_path, None);
    }

    // Case: a delivery line for this device and one for another device.
    // Expected: id in hex, name, kind, the "this device" flag and the status carried over.
    #[test]
    fn device_line_conversion() {
        let line = |is_self, status| node::DeviceLine {
            device: DEV,
            name: "书房 Mac".into(),
            kind: DeviceKind::Ipad,
            is_self,
            status,
        };
        assert_eq!(
            FfiDeviceLine::from(line(true, node::DeviceStatus::SavedHere)),
            FfiDeviceLine {
                device_id: hex16("d0"),
                name: "书房 Mac".into(),
                kind: FfiDeviceKind::Ipad,
                is_this_device: true,
                status: FfiDeviceStatus::SavedHere,
            }
        );
        assert_eq!(
            FfiDeviceLine::from(line(
                false,
                node::DeviceStatus::Downloading { have: 1, total: 2 }
            ))
            .status,
            FfiDeviceStatus::Downloading { have: 1, total: 2 }
        );
        assert!(!FfiDeviceLine::from(line(false, node::DeviceStatus::Offline)).is_this_device);
    }

    fn side(device: DeviceId, hlc_ms: u64, value: ConflictValue) -> ConflictSide {
        ConflictSide {
            value,
            dot: Dot { device, counter: 3 },
            hlc: Hlc::new(hlc_ms, 1),
        }
    }

    fn asset_ref(name: &str) -> AssetRef {
        AssetRef {
            hash: HASH,
            size: 10,
            mime: "application/pdf".into(),
            filename: name.into(),
            thumb: None,
            info: None,
            thumb_size: None,
        }
    }

    // Case: conflicts of each field (title, body, asset) with every kind of side value: text,
    // cleared text (None), a file, a removed file (None).
    // Expected: `field` is "title" / "body" / "asset"; a text side carries the text (empty
    // when cleared) and no hash; a file side carries the file name and its hash; a removed
    // file is empty text and no hash; each side has its device id, the name the lookup gives
    // and its edit time in ms.
    #[test]
    fn conflict_conversion_table() {
        let name = |d: &DeviceId| {
            if *d == DEV {
                "This Mac".to_string()
            } else {
                "Laptop".to_string()
            }
        };
        let text = |t: Option<&str>| ConflictValue::Text(t.map(str::to_string));
        let c = conflict(
            ConflictCopy {
                favorite_id: ID_A,
                field: ConflictField::Title,
                a: side(DEV, 100, text(Some("Shopping (Mac)"))),
                b: side(OTHER, 200, text(None)),
            },
            &name,
        );
        assert_eq!(
            c,
            FfiConflict {
                field: "title".into(),
                a: FfiConflictSide {
                    device_id: hex16("d0"),
                    device_name: "This Mac".into(),
                    edited_ms: 100,
                    text: "Shopping (Mac)".into(),
                    asset_hash: None,
                },
                b: FfiConflictSide {
                    device_id: hex16("0e"),
                    device_name: "Laptop".into(),
                    edited_ms: 200,
                    text: String::new(),
                    asset_hash: None,
                },
            }
        );
        let c = conflict(
            ConflictCopy {
                favorite_id: ID_A,
                field: ConflictField::Body,
                a: side(OTHER, 1, text(Some("正文 A"))),
                b: side(DEV, 2, text(Some(""))),
            },
            &name,
        );
        assert_eq!(c.field, "body");
        assert_eq!((c.a.text.as_str(), c.b.text.as_str()), ("正文 A", ""));
        assert_eq!(
            (c.a.device_name.as_str(), c.b.device_name.as_str()),
            ("Laptop", "This Mac")
        );
        let c = conflict(
            ConflictCopy {
                favorite_id: ID_A,
                field: ConflictField::Asset,
                a: side(DEV, 1, ConflictValue::Asset(Some(asset_ref("v2.pdf")))),
                b: side(OTHER, 2, ConflictValue::Asset(None)),
            },
            &name,
        );
        assert_eq!(c.field, "asset");
        assert_eq!(c.a.text, "v2.pdf");
        assert_eq!(c.a.asset_hash, Some("5a".repeat(32)));
        assert_eq!(c.b.text, "");
        assert_eq!(c.b.asset_hash, None);
    }

    // Case: a save result without a duplicate; with a duplicate in Unsorted; with a duplicate
    // in a named collection.
    // Expected: `already_in` is None / a hint with no collection / a hint with the
    // collection's id and name.
    #[test]
    fn save_result_conversion() {
        let plain = store::SaveResult {
            favorite_id: ID_A,
            already_in: None,
        };
        assert_eq!(
            FfiSaveResult::from(plain),
            FfiSaveResult {
                favorite_id: hex16("a1"),
                already_in: None
            }
        );
        let hint = |collection, collection_name: Option<&str>| store::SaveResult {
            favorite_id: ID_A,
            already_in: Some(store::DedupeHint {
                favorite_id: ID_B,
                collection,
                collection_name: collection_name.map(str::to_string),
            }),
        };
        assert_eq!(
            FfiSaveResult::from(hint(None, None)).already_in,
            Some(FfiDedupeHint {
                favorite_id: hex16("b2"),
                collection_id: None,
                collection_name: None,
            })
        );
        assert_eq!(
            FfiSaveResult::from(hint(Some(ID_A), Some("工作"))).already_in,
            Some(FfiDedupeHint {
                favorite_id: hex16("b2"),
                collection_id: Some(hex16("a1")),
                collection_name: Some("工作".into()),
            })
        );
    }

    // Case: a trash item with and without a size; a collection with and without a parent; a
    // duplicate group.
    // Expected: field-for-field copies with ids in hex and the deletion time in ms.
    #[test]
    fn trash_collection_and_duplicate_conversions() {
        let t = store::TrashItem {
            id: ID_A,
            kind: FavoriteKind::File,
            title: "old.pdf".into(),
            deleted_at: Hlc::new(5_000, 2),
            days_left: 0,
            byte_size: Some(9),
        };
        assert_eq!(
            FfiTrashItem::from(t.clone()),
            FfiTrashItem {
                id: hex16("a1"),
                kind: FfiFavoriteKind::File,
                title: "old.pdf".into(),
                deleted_ms: 5_000,
                days_left: 0,
                byte_size: Some(9),
            }
        );
        let t2 = FfiTrashItem::from(store::TrashItem {
            days_left: 30,
            byte_size: None,
            ..t
        });
        assert_eq!((t2.days_left, t2.byte_size), (30, None));

        let c = store::CollectionInfo {
            id: ID_A,
            name: "Menus 🍜".into(),
            parent: Some(ID_B),
            color: 255,
            count: 7,
            team: true,
        };
        assert_eq!(
            FfiCollection::from(c.clone()),
            FfiCollection {
                id: hex16("a1"),
                name: "Menus 🍜".into(),
                parent_id: Some(hex16("b2")),
                color: 255,
                count: 7,
                team: true,
            }
        );
        let top = FfiCollection::from(store::CollectionInfo {
            parent: None,
            color: 0,
            count: 0,
            team: false,
            ..c
        });
        assert_eq!(
            (top.parent_id, top.color, top.count, top.team),
            (None, 0, 0, false)
        );

        let g = store::DuplicateGroup {
            key: "text:abc".into(),
            favorite_ids: vec![ID_B, ID_A],
            title: "Meeting".into(),
        };
        assert_eq!(
            FfiDuplicateGroup::from(g),
            FfiDuplicateGroup {
                key: "text:abc".into(),
                favorite_ids: vec![hex16("b2"), hex16("a1")],
                title: "Meeting".into(),
            }
        );
    }

    // ---------------------------------------------------------------- history

    fn clip() -> store::HistoryClip {
        store::HistoryClip {
            id: ID_A,
            kind: FavoriteKind::Image,
            text: String::new(),
            source_app: Some("com.apple.Safari".into()),
            copied_at_ms: 1_700_000_000_000,
            byte_size: Some(4),
            stored_as: store::StoredAs::CachedCopy { bytes: 4 },
            pinned: true,
            source_missing: false,
            favorited_as: Some(ID_B),
            file_path: None,
            bookmark: None,
            mime: Some("image/png".into()),
            cache_path: Some(PathBuf::from("/data/history-cache/x.png")),
            from_device: Some(OTHER),
            asset_hash: Some(HASH),
            want: true,
            downloaded_at_ms: Some(1_700_000_060_000),
            sent: true,
        }
    }

    // Case: a history clip with every optional field set (including one received from another
    // of my devices: from_device, asset_hash, want, downloaded_at_ms), and one with none.
    // Expected: field-for-field copies (id and "favorited as" in hex, time in ms); the
    // core-only fields (paths, bookmark, sender id, asset hash) do not cross here, `sent` is
    // copied, and from_device_name / received_file stay None (the node fills them from the
    // store).
    #[test]
    fn history_clip_conversion() {
        assert_eq!(
            FfiHistoryClip::from(clip()),
            FfiHistoryClip {
                id: hex16("a1"),
                kind: FfiFavoriteKind::Image,
                text: String::new(),
                source_app: Some("com.apple.Safari".into()),
                copied_ms: 1_700_000_000_000,
                byte_size: Some(4),
                stored_as: FfiStoredAs::CachedCopy { bytes: 4 },
                pinned: true,
                source_missing: false,
                favorited_as: Some(hex16("b2")),
                favorite_team: false,
                mime: Some("image/png".into()),
                from_device_name: None,
                received_file: None,
                sent: true,
            }
        );
        let bare = FfiHistoryClip::from(store::HistoryClip {
            kind: FavoriteKind::Text,
            text: "复制的文字".into(),
            source_app: None,
            byte_size: None,
            stored_as: store::StoredAs::Text { bytes: 15 },
            pinned: false,
            source_missing: true,
            favorited_as: None,
            mime: None,
            cache_path: None,
            from_device: None,
            asset_hash: None,
            want: false,
            downloaded_at_ms: None,
            sent: false,
            ..clip()
        });
        assert_eq!(
            bare,
            FfiHistoryClip {
                id: hex16("a1"),
                kind: FfiFavoriteKind::Text,
                text: "复制的文字".into(),
                source_app: None,
                copied_ms: 1_700_000_000_000,
                byte_size: None,
                stored_as: FfiStoredAs::Text { bytes: 15 },
                pinned: false,
                source_missing: true,
                favorited_as: None,
                favorite_team: false,
                mime: None,
                from_device_name: None,
                received_file: None,
                sent: false,
            }
        );
    }

    // Case: every kind of captured clip converted for the store, with a source app, without
    // one, and with an empty one.
    // Expected: the matching `ClipContent` with the same payload; an empty source app counts
    // as none; the copy time is left for the store to fill in.
    #[test]
    fn new_clip_conversion_table() {
        use store::ClipContent as C;
        let rows: Vec<(FfiClipInput, C)> = vec![
            (FfiClipInput::Text { text: "t".into() }, C::Text("t".into())),
            (
                FfiClipInput::Text {
                    text: String::new(),
                },
                C::Text(String::new()),
            ),
            (
                FfiClipInput::Link {
                    text: "https://例子.example/路径".into(),
                },
                C::Link("https://例子.example/路径".into()),
            ),
            (
                FfiClipInput::Code {
                    text: "fn main() {}".into(),
                },
                C::Code("fn main() {}".into()),
            ),
            (
                FfiClipInput::Image {
                    bytes: vec![1, 2, 3],
                    mime: "image/png".into(),
                },
                C::Image {
                    bytes: vec![1, 2, 3],
                    mime: "image/png".into(),
                },
            ),
            (
                FfiClipInput::File {
                    path: "/Users/x/报告.pdf".into(),
                    bookmark: Some(vec![9, 8]),
                    name_only: false,
                    byte_size: Some(1234),
                },
                C::File {
                    path: PathBuf::from("/Users/x/报告.pdf"),
                    bookmark: Some(vec![9, 8]),
                    name_only: false,
                    byte_size: Some(1234),
                },
            ),
            (
                FfiClipInput::File {
                    path: "Secret.key".into(),
                    bookmark: None,
                    name_only: true,
                    byte_size: None,
                },
                C::File {
                    path: PathBuf::from("Secret.key"),
                    bookmark: None,
                    name_only: true,
                    byte_size: None,
                },
            ),
        ];
        for (input, want) in rows {
            for (app, want_app) in [
                (Some("com.apple.Notes"), Some("com.apple.Notes")),
                (None, None),
                (Some(""), None),
            ] {
                let got = store::NewClip::from(FfiNewClip {
                    content: input.clone(),
                    source_app: app.map(str::to_string),
                });
                assert_eq!(
                    got,
                    store::NewClip {
                        content: want.clone(),
                        source_app: want_app.map(str::to_string),
                        copied_at_ms: None,
                    },
                    "{input:?} from {app:?}"
                );
            }
        }
    }

    // Case: "copy this clip again" for every combination of clip kind and storage.
    // Expected: textual kinds (text, link, code) → Text whatever the storage says; a cached
    // image with its cache file → File(path); a cached image whose cache path is gone →
    // Unavailable; a file reference → Reference(path, bookmark) unless the source is missing
    // or the path is unknown → Unavailable; name-only, expired and (for files) text storage
    // → Unavailable.
    #[test]
    fn clip_content_table() {
        use store::StoredAs as S;
        let base = store::HistoryClip {
            kind: FavoriteKind::File,
            text: "a.pdf".into(),
            stored_as: S::Reference,
            file_path: Some(PathBuf::from("/tmp/a.pdf")),
            bookmark: None,
            cache_path: None,
            ..clip()
        };
        let reference = FfiClipContent::Reference {
            path: "/tmp/a.pdf".into(),
            bookmark: None,
        };
        let cached = FfiClipContent::File {
            path: "/data/history-cache/x.png".into(),
        };
        let rows: Vec<(&str, store::HistoryClip, FfiClipContent)> = vec![
            (
                "text",
                store::HistoryClip {
                    kind: FavoriteKind::Text,
                    text: "hello".into(),
                    stored_as: S::Text { bytes: 5 },
                    ..base.clone()
                },
                FfiClipContent::Text {
                    text: "hello".into(),
                },
            ),
            (
                "code, even if marked expired",
                store::HistoryClip {
                    kind: FavoriteKind::Code,
                    text: "x = 1".into(),
                    stored_as: S::Expired,
                    source_missing: true,
                    ..base.clone()
                },
                FfiClipContent::Text {
                    text: "x = 1".into(),
                },
            ),
            (
                "empty link",
                store::HistoryClip {
                    kind: FavoriteKind::Link,
                    text: String::new(),
                    stored_as: S::Text { bytes: 0 },
                    ..base.clone()
                },
                FfiClipContent::Text {
                    text: String::new(),
                },
            ),
            ("file reference without a bookmark", base.clone(), reference),
            (
                "video reference with a bookmark",
                store::HistoryClip {
                    kind: FavoriteKind::Video,
                    bookmark: Some(vec![7]),
                    ..base.clone()
                },
                FfiClipContent::Reference {
                    path: "/tmp/a.pdf".into(),
                    bookmark: Some(vec![7]),
                },
            ),
            (
                "reference, source missing",
                store::HistoryClip {
                    source_missing: true,
                    ..base.clone()
                },
                FfiClipContent::Unavailable,
            ),
            (
                "reference without a path",
                store::HistoryClip {
                    file_path: None,
                    ..base.clone()
                },
                FfiClipContent::Unavailable,
            ),
            (
                "cached image",
                store::HistoryClip {
                    kind: FavoriteKind::Image,
                    stored_as: S::CachedCopy { bytes: 4 },
                    cache_path: Some(PathBuf::from("/data/history-cache/x.png")),
                    file_path: None,
                    ..base.clone()
                },
                cached.clone(),
            ),
            (
                "cached image, also flagged missing (the cache copy still serves)",
                store::HistoryClip {
                    kind: FavoriteKind::Image,
                    stored_as: S::CachedCopy { bytes: 4 },
                    cache_path: Some(PathBuf::from("/data/history-cache/x.png")),
                    source_missing: true,
                    ..base.clone()
                },
                cached,
            ),
            (
                "cached image without its cache file",
                store::HistoryClip {
                    kind: FavoriteKind::Image,
                    stored_as: S::CachedCopy { bytes: 4 },
                    cache_path: None,
                    ..base.clone()
                },
                FfiClipContent::Unavailable,
            ),
            (
                "name only",
                store::HistoryClip {
                    stored_as: S::NameOnly,
                    ..base.clone()
                },
                FfiClipContent::Unavailable,
            ),
            (
                "expired cache",
                store::HistoryClip {
                    kind: FavoriteKind::Image,
                    stored_as: S::Expired,
                    ..base.clone()
                },
                FfiClipContent::Unavailable,
            ),
            (
                "a file clip stored as text (never written, but must not panic)",
                store::HistoryClip {
                    stored_as: S::Text { bytes: 1 },
                    ..base
                },
                FfiClipContent::Unavailable,
            ),
        ];
        for (label, clip, want) in rows {
            assert_eq!(clip_content(clip), want, "{label}");
        }
    }

    // ---------------------------------------------------------------- group and sync

    fn member_info() -> node::MemberInfo {
        node::MemberInfo {
            device: OTHER,
            name: "Ben's iPhone".into(),
            kind: DeviceKind::Iphone,
            is_self: false,
            online: true,
            removed: false,
            status: node::DeviceStatus::Sending,
            last_seen: Hlc::new(9_000, 3),
            pending_changes: 12,
            person: OTHER,
            person_name: Some("Ben".into()),
        }
    }

    // Case: a group member with every field set, and this device's own entry (never seen,
    // no person name, removed flag set on a third).
    // Expected: field-for-field copies; `last_seen_ms` 0 means never.
    #[test]
    fn member_conversion() {
        assert_eq!(
            FfiMember::from(member_info()),
            FfiMember {
                device_id: hex16("0e"),
                name: "Ben's iPhone".into(),
                kind: FfiDeviceKind::Iphone,
                is_this_device: false,
                online: true,
                removed: false,
                status: FfiDeviceStatus::Sending,
                last_seen_ms: 9_000,
                pending_changes: 12,
                person_id: hex16("0e"),
                person_name: Some("Ben".into()),
            }
        );
        let me = FfiMember::from(node::MemberInfo {
            device: DEV,
            is_self: true,
            online: false,
            removed: true,
            status: node::DeviceStatus::SavedHere,
            last_seen: Hlc::ZERO,
            pending_changes: 0,
            person: DEV,
            person_name: None,
            ..member_info()
        });
        assert_eq!(
            (
                me.device_id.as_str(),
                me.is_this_device,
                me.online,
                me.removed,
                me.status,
                me.last_seen_ms,
                me.pending_changes,
                me.person_name
            ),
            (
                hex16("d0").as_str(),
                true,
                false,
                true,
                FfiDeviceStatus::SavedHere,
                0,
                0,
                None
            )
        );
    }

    // Case: a group state in a team with two members, in a shared group (shared epoch 2) and
    // auto_password set, and the state of a device without a group (no epoch, no shared
    // group, no members, all-zero person, auto_password unset).
    // Expected: field-for-field copies (the conversion copies flags as they are, it does not
    // derive password_known from auto_password), in_shared copied, members in the same order.
    #[test]
    fn group_state_conversion() {
        let g = node::GroupState {
            in_group: true,
            in_shared: true,
            removed: false,
            this_device: DEV,
            this_name: "Studio".into(),
            epoch: Some(3),
            shared_epoch: Some(2),
            members: vec![
                node::MemberInfo {
                    device: DEV,
                    is_self: true,
                    ..member_info()
                },
                member_info(),
            ],
            password_change_recommended: true,
            password_known: true,
            join_failures: 4,
            short_code: "0042".into(),
            my_person: DEV,
            my_person_name: Some("Wen".into()),
            is_team: true,
            auto_password: true,
        };
        let f = FfiGroupState::from(g);
        assert!(f.auto_password);
        assert!(f.in_group && f.in_shared && !f.removed && f.is_team);
        assert_eq!(f.this_device_id, hex16("d0"));
        assert_eq!(f.this_name, "Studio");
        assert_eq!(f.epoch, Some(3));
        assert_eq!(
            f.members
                .iter()
                .map(|m| (m.device_id.clone(), m.is_this_device))
                .collect::<Vec<_>>(),
            vec![(hex16("d0"), true), (hex16("0e"), false)]
        );
        assert!(f.password_change_recommended && f.password_known);
        assert_eq!(f.join_failures, 4);
        assert_eq!(f.short_code, "0042");
        assert_eq!(f.my_person_id, hex16("d0"));
        assert_eq!(f.my_person_name.as_deref(), Some("Wen"));

        let none = FfiGroupState::from(node::GroupState {
            in_group: false,
            in_shared: false,
            removed: true,
            this_device: DEV,
            this_name: String::new(),
            epoch: None,
            shared_epoch: None,
            members: vec![],
            password_change_recommended: false,
            password_known: false,
            join_failures: 0,
            short_code: "9999".into(),
            my_person: DeviceId::default(),
            my_person_name: None,
            is_team: false,
            auto_password: false,
        });
        assert_eq!(
            none,
            FfiGroupState {
                in_group: false,
                in_shared: false,
                removed: true,
                this_device_id: hex16("d0"),
                this_name: String::new(),
                epoch: None,
                members: vec![],
                password_change_recommended: false,
                password_known: false,
                join_failures: 0,
                short_code: "9999".into(),
                my_person_id: hex16("00"),
                my_person_name: None,
                is_team: false,
                auto_password: false,
            }
        );
    }

    // Case: sync status, discovery info (TXT pairs → map) and a Bonjour result (FFI → core),
    // with and without the optional fields (shared tag, kind, model, invites, join requests).
    // Expected: field-for-field copies; TXT pairs become a map with the same keys and values.
    #[test]
    fn sync_status_discovery_and_peer_conversions() {
        assert_eq!(
            FfiSyncStatus::from(node::SyncStatus {
                phase: node::SyncPhase::Syncing,
                online_peers: 2,
                total_peers: 3,
                pending_changes: u64::MAX,
                transfers_in_flight: 1,
            }),
            FfiSyncStatus {
                phase: FfiSyncPhase::Syncing,
                online_peers: 2,
                total_peers: 3,
                pending_changes: u64::MAX,
                transfers_in_flight: 1,
            }
        );
        let d = FfiDiscoveryInfo::from(node::DiscoveryInfo {
            service_type: "_localpocket._tcp".into(),
            instance_name: "lp-0123456789ab".into(),
            port: 65535,
            txt: vec![
                ("v".into(), "2".into()),
                ("k".into(), "mac".into()),
                ("n".into(), "Mac".into()),
                ("c".into(), "0042".into()),
                ("g".into(), "00112233aabbccdd".into()),
            ],
        });
        assert_eq!(d.service_type, "_localpocket._tcp");
        assert_eq!(d.instance_name, "lp-0123456789ab");
        assert_eq!(d.port, 65535);
        let want: HashMap<String, String> = [
            ("v", "2"),
            ("k", "mac"),
            ("n", "Mac"),
            ("c", "0042"),
            ("g", "00112233aabbccdd"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
        assert_eq!(d.txt, want);
        let empty = FfiDiscoveryInfo::from(node::DiscoveryInfo {
            service_type: String::new(),
            instance_name: String::new(),
            port: 1,
            txt: vec![],
        });
        assert_eq!(empty.txt, HashMap::new());

        assert_eq!(
            node::DiscoveredPeer::from(FfiPeer {
                host: "Studio.local.".into(),
                port: 52011,
                short_code: Some("0042".into()),
                group_tag: Some("aabb".into()),
                shared_tag: Some("ccdd".into()),
                instance_name: Some("lp-1".into()),
                kind: Some("iphone".into()),
                model: Some("iPhone 17".into()),
                invites: true,
                join_requests: true,
            }),
            node::DiscoveredPeer {
                host: "Studio.local.".into(),
                port: 52011,
                short_code: Some("0042".into()),
                group_tag: Some("aabb".into()),
                shared_tag: Some("ccdd".into()),
                instance_name: Some("lp-1".into()),
                kind: Some("iphone".into()),
                model: Some("iPhone 17".into()),
                invites: true,
                join_requests: true,
            }
        );
        assert_eq!(
            node::DiscoveredPeer::from(FfiPeer {
                host: "10.0.0.2".into(),
                port: 1,
                short_code: None,
                group_tag: None,
                shared_tag: None,
                instance_name: None,
                kind: None,
                model: None,
                invites: false,
                join_requests: false,
            }),
            node::DiscoveredPeer {
                host: "10.0.0.2".into(),
                port: 1,
                short_code: None,
                group_tag: None,
                shared_tag: None,
                instance_name: None,
                kind: None,
                model: None,
                invites: false,
                join_requests: false,
            }
        );
    }

    // ---------------------------------------------------------------- nearby invites

    // Case: nearby devices of every kind (with and without a short code, in another group or
    // not), an incoming invitation with and without the optional fields, and every outcome.
    // Expected: field-for-field copies; the kind maps to the FFI kind of the same name; each
    // of the six outcomes maps to the FFI outcome of the same name.
    #[test]
    fn nearby_invite_conversions() {
        let kinds = [
            (DeviceKind::Mac, FfiDeviceKind::Mac),
            (DeviceKind::Iphone, FfiDeviceKind::Iphone),
            (DeviceKind::Ipad, FfiDeviceKind::Ipad),
            (DeviceKind::Windows, FfiDeviceKind::Windows),
            (DeviceKind::Android, FfiDeviceKind::Android),
            (DeviceKind::Other, FfiDeviceKind::Other),
        ];
        for (i, (k, fk)) in kinds.into_iter().enumerate() {
            let code = (i % 2 == 0).then(|| format!("00{i:02}"));
            let other = i % 3 == 0;
            let ask = i % 2 == 1;
            assert_eq!(
                FfiNearbyDevice::from(node::NearbyDevice {
                    id: format!("lp-{i}"),
                    model: format!("Model {i}"),
                    kind: k,
                    short_code: code.clone(),
                    in_other_group: other,
                    can_ask_to_join: ask,
                }),
                FfiNearbyDevice {
                    id: format!("lp-{i}"),
                    model: format!("Model {i}"),
                    kind: fk,
                    short_code: code,
                    in_other_group: other,
                    can_ask_to_join: ask,
                },
                "{k:?}"
            );
        }
        assert_eq!(
            FfiIncomingInvite::from(node::IncomingInvite {
                id: u64::MAX,
                from_name: "王的 Mac 😀".into(),
                from_kind: DeviceKind::Iphone,
                person_name: Some("Wen".into()),
                people: vec!["Wen".into(), "Anna".into()],
                number: 99,
                mine: true,
            }),
            FfiIncomingInvite {
                id: u64::MAX,
                from_name: "王的 Mac 😀".into(),
                from_kind: FfiDeviceKind::Iphone,
                person_name: Some("Wen".into()),
                people: vec!["Wen".into(), "Anna".into()],
                number: 99,
                mine: true,
            }
        );
        assert_eq!(
            FfiIncomingInvite::from(node::IncomingInvite {
                id: 0,
                from_name: String::new(),
                from_kind: DeviceKind::Other,
                person_name: None,
                people: vec![],
                number: 0,
                mine: false,
            }),
            FfiIncomingInvite {
                id: 0,
                from_name: String::new(),
                from_kind: FfiDeviceKind::Other,
                person_name: None,
                people: vec![],
                number: 0,
                mine: false,
            }
        );
        use lp_model::InviteOutcome as O;
        for (o, f) in [
            (O::Joined, FfiInviteOutcome::Joined),
            (O::Declined, FfiInviteOutcome::Declined),
            (O::Busy, FfiInviteOutcome::Busy),
            (O::AlreadyMember, FfiInviteOutcome::AlreadyMember),
            (O::NoAnswer, FfiInviteOutcome::NoAnswer),
            (O::Failed, FfiInviteOutcome::Failed),
        ] {
            assert_eq!(FfiInviteOutcome::from(o), f, "{o:?}");
        }
    }

    // Case: incoming "Ask to join" requests of every kind, with a typed CJK/emoji name and an
    // empty one, at the number extremes.
    // Expected: field-for-field copies; the kind maps to the FFI kind of the same name.
    #[test]
    fn join_request_conversions() {
        for (i, (k, fk)) in [
            (DeviceKind::Mac, FfiDeviceKind::Mac),
            (DeviceKind::Iphone, FfiDeviceKind::Iphone),
            (DeviceKind::Ipad, FfiDeviceKind::Ipad),
            (DeviceKind::Windows, FfiDeviceKind::Windows),
            (DeviceKind::Android, FfiDeviceKind::Android),
            (DeviceKind::Other, FfiDeviceKind::Other),
        ]
        .into_iter()
        .enumerate()
        {
            let name = if i == 0 {
                String::new()
            } else {
                format!("安娜 😀 {i}")
            };
            let number = if i % 2 == 0 { 0 } else { 99 };
            assert_eq!(
                FfiIncomingJoinRequest::from(node::IncomingJoinRequest {
                    id: i as u64 * 1000,
                    from_name: name.clone(),
                    from_kind: k,
                    number,
                }),
                FfiIncomingJoinRequest {
                    id: i as u64 * 1000,
                    from_name: name,
                    from_kind: fk,
                    number,
                },
                "{k:?}"
            );
        }
    }

    // ---------------------------------------------------------------- settings and reports

    // Case: settings with every field away from its default (including "forever" = 0,
    // "always download" = -1, a unicode bundle id, clipboard sharing off, 5-minute clip
    // files), converted to FFI and back; and the default settings.
    // Expected: the FFI record has exactly those values and converting back gives the
    // original.
    #[test]
    fn settings_round_trip_both_directions() {
        let s = store::Settings {
            history_enabled: false,
            history_retention_days: 0,
            history_cache_limit_mb: 2048,
            skip_concealed: false,
            excluded_apps: vec!["com.example.pw".into(), "com.例子.app".into()],
            phone_auto_download_mb: -1,
            check_clipboard_on_open: false,
            sync_paused: true,
            clipboard_sync: false,
            clip_file_minutes: 5,
            sent_to_clipboard: false,
            desktop_clip_to_clipboard: false,
        };
        let f = FfiSettings::from(s.clone());
        assert_eq!(
            f,
            FfiSettings {
                history_enabled: false,
                history_retention_days: 0,
                history_cache_limit_mb: 2048,
                skip_concealed: false,
                excluded_apps: vec!["com.example.pw".into(), "com.例子.app".into()],
                phone_auto_download_mb: -1,
                check_clipboard_on_open: false,
                sync_paused: true,
                clipboard_sync: false,
                clip_file_minutes: 5,
                sent_to_clipboard: false,
                desktop_clip_to_clipboard: false,
            }
        );
        assert_eq!(store::Settings::from(f), s);
        let d = store::Settings::default();
        let fd = FfiSettings::from(d.clone());
        assert_eq!(
            (
                fd.history_enabled,
                fd.history_retention_days,
                fd.history_cache_limit_mb,
                fd.skip_concealed,
                fd.excluded_apps.len(),
                fd.phone_auto_download_mb,
                fd.check_clipboard_on_open,
                fd.sync_paused,
                fd.clipboard_sync,
                fd.clip_file_minutes
            ),
            // 1 day of History and "Download automatically: Always" since 1.2.1.
            (true, 1, 500, true, 0, -1, true, false, true, 30),
            "the documented defaults"
        );
        assert_eq!(store::Settings::from(fd), d);
    }

    // Case: a storage report and a maintenance report with a different number in every field.
    // Expected: each number lands in the field of the same meaning (nothing swapped).
    #[test]
    fn storage_and_maintenance_reports() {
        assert_eq!(
            FfiStorageReport::from(store::StorageReport {
                favorites_bytes: 1,
                history_cache_bytes: 2,
                history_cache_limit_bytes: 3,
                trash_bytes: 4,
                partial_bytes: 5,
                database_bytes: 6,
            }),
            FfiStorageReport {
                favorites_bytes: 1,
                history_cache_bytes: 2,
                history_cache_limit_bytes: 3,
                trash_bytes: 4,
                partial_bytes: 5,
                database_bytes: 6,
            }
        );
        let rep = node::NodeMaintenanceReport {
            store: store::MaintenanceReport {
                trash_purged: 1,
                history: store::CleanupReport {
                    clips_removed: 2,
                    cache_files_removed: 99,
                    cache_bytes_freed: 3,
                },
                gc: store::GcReport {
                    assets_removed: 4,
                    bytes_freed: 5,
                    corrupt_removed: 98,
                },
                recovery: Default::default(),
                change_log_compacted: 97,
            },
            tombstones_collected: 6,
            members_marked_stale: 7,
            bytes_evicted: 8,
        };
        assert_eq!(
            FfiMaintenanceReport::from(rep),
            FfiMaintenanceReport {
                trash_purged: 1,
                clips_removed: 2,
                cache_bytes_freed: 3,
                assets_removed: 4,
                asset_bytes_freed: 5,
                tombstones_collected: 6,
                members_marked_stale: 7,
                bytes_evicted: 8,
            }
        );
        assert_eq!(
            FfiMaintenanceReport::from(node::NodeMaintenanceReport::default()),
            FfiMaintenanceReport {
                trash_purged: 0,
                clips_removed: 0,
                cache_bytes_freed: 0,
                assets_removed: 0,
                asset_bytes_freed: 0,
                tombstones_collected: 0,
                members_marked_stale: 0,
                bytes_evicted: 0,
            }
        );
    }
}
