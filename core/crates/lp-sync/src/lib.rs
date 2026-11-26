//! FaveShare sync engine: record merge, sync sessions and chunked file transfer.
//!
//! The engine is independent of TCP and cryptography: it talks to its peer through
//! [`lp_model::FrameSender`] / [`lp_model::FrameReceiver`] and to storage through
//! [`lp_model::SyncStore`] / [`lp_model::AssetStore`].
//!
//! * [`merge`]: pure merge rules for favorites and collections (architecture §6.1).
//! * [`collections`]: deterministic collection-tree repair (cycles, missing parents).
//! * [`protocol`]: CBOR messages and version negotiation (`docs/protocol-sync.md`).
//! * [`session`]: [`run_session`], one sync session including file transfer.
//! * [`delivery`]: delivery status and tombstone-collection helpers.
//! * [`duplicates`]: probable duplicates after a first merge (suggestions only).
//! * [`edit`]: local edits that stamp new dots.
//! * `testkit` (feature `testkit`): in-memory stores, links and a permissive authority.

pub mod cancel;
pub mod claims;
pub mod collections;
pub mod delivery;
pub mod duplicates;
pub mod edit;
pub mod merge;
pub mod protocol;
pub mod session;

#[cfg(feature = "testkit")]
pub mod testkit;

pub use cancel::CancelToken;
pub use claims::DownloadClaims;
pub use collections::{effective_parents, resolve_cycles, FixReason, ParentFix};
pub use delivery::{delivery_state, is_delivered, safe_tombstone_seq, DeliveryState};
pub use duplicates::{find_duplicates, DuplicateGroup, DuplicateReason};
pub use merge::{
    conflicts_of, merge_collection, merge_collection_for, merge_favorite, merge_favorite_for,
    outgoing, MergeResult,
};
pub use protocol::{negotiate, Message};
pub use session::{
    run_session, EndReason, SessionConfig, SessionControl, SessionCtx, SessionMode, SessionOutcome,
};
