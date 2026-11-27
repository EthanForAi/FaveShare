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
    /// The favorite created from this clip, if any.
    pub favorited_as: Option<String>,
    pub mime: Option<String>,
    /// Name of the device it was copied on, when it came from another of your devices.
    pub from_device_name: Option<String>,
    /// For an image or file from another of your devices: download state and expiry.
    pub received_file: Option<FfiReceivedFile>,
}

/// A clipboard file copied on another of your devices (downloaded only on tap).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiReceivedFile {
    /// The user tapped to download it.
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
            from_device_name: None,
            received_file: None,
            mime: c.mime,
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
}

impl From<node::NearbyDevice> for FfiNearbyDevice {
    fn from(d: node::NearbyDevice) -> Self {
        FfiNearbyDevice {
            id: d.id,
            model: d.model,
            kind: d.kind.into(),
            short_code: d.short_code,
            in_other_group: d.in_other_group,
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

    #[test]
    fn ids_parse_and_reject() {
        let id = RecordId::new();
        assert_eq!(rid(&id.to_hex()).unwrap(), id);
        assert!(matches!(rid("zz"), Err(FfiError::NotFound { .. })));
        assert_eq!(opt_rid(&Some("  ".into())).unwrap(), None);
        assert_eq!(opt_rid(&None).unwrap(), None);
        assert!(did(&"ab".repeat(16)).is_ok());
    }

    #[test]
    fn endpoints_bracket_ipv6() {
        assert_eq!(endpoint("127.0.0.1", 5), "127.0.0.1:5");
        assert_eq!(endpoint("Studio.local.", 7), "Studio.local:7");
        assert_eq!(endpoint("fe80::1%en0", 9), "[fe80::1%en0]:9");
        assert_eq!(endpoint("[::1]", 9), "[::1]:9");
    }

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
