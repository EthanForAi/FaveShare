//! Shared data model and interfaces for the FaveShare core.
//!
//! This crate is the contract between the other crates:
//! - `lp-store` implements [`SyncStore`] and [`AssetStore`] on SQLite and the file system.
//! - `lp-sync` merges [`SyncRecord`]s and runs sync sessions over a [`FrameSender`]/[`FrameReceiver`] pair.
//! - `lp-crypto` turns a raw frame pair into an encrypted one and verifies [`MemberEntry`]s.
//! - `lp-net` provides frame pairs over TCP.
//!
//! Change this crate only with care: every other crate compiles against it.

pub mod bytes;
pub mod clips;
pub mod clock;
pub mod error;
pub mod events;
pub mod ids;
pub mod people;
pub mod records;
pub mod traits;
pub mod vv;

pub use clips::{ClipOffer, ClipSource};
pub use clock::{wall_ms, Hlc, HlcClock};
pub use error::{CoreError, Result};
pub use events::{CoreEvent, EventSink, InviteOutcome, NullSink, PauseReason};
pub use ids::{AssetHash, DeviceId, RecordId};
pub use people::{log_uses_teams, People, Visibility};
pub use records::*;
pub use traits::*;
pub use vv::{Causality, Dot, VersionVector};

/// Wire protocol version spoken by this build. `lp-sync` negotiates with peers.
pub const PROTOCOL_VERSION: u32 = 2;
/// First protocol version that understands teams (people, visibility, withdrawn copies).
/// Sessions at an older version are refused once a group has more than one person.
pub const TEAM_PROTOCOL_VERSION: u32 = 2;
/// Lowest protocol version this build can still talk to.
pub const MIN_PROTOCOL_VERSION: u32 = 1;
/// Largest frame any channel accepts (bytes, after decryption).
pub const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;
/// Size of one file-transfer chunk.
pub const CHUNK_BYTES: usize = 1024 * 1024;
/// How long deleted favorites stay in Recently Deleted.
pub const TRASH_RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1000;
/// A member not seen for this long is stale and must do a full reconciliation.
pub const STALE_MEMBER_MS: u64 = 90 * 24 * 60 * 60 * 1000;
/// The "Up to 20 MB" choice of the phone "Download automatically" setting (the default until
/// 1.2.1; files larger than the chosen size download on demand on phones).
pub const PHONE_AUTO_DOWNLOAD_BYTES: u64 = 20 * 1024 * 1024;
/// Default of the phone "Download automatically" setting (`phone_auto_download_mb`): -1 = Always.
pub const PHONE_AUTO_DOWNLOAD_DEFAULT_MB: i64 = -1;
/// Default History retention in days (1 = 24 hours).
pub const HISTORY_RETENTION_DEFAULT_DAYS: u32 = 1;
