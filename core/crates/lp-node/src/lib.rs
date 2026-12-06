//! lp-node — the running FaveShare core on one device.
//!
//! A [`Node`] ties the crates together (architecture §3, §6.3, §7, §8, §11):
//!
//! * **Store** (`lp-store`): library, history, assets, settings — [`Node::store`].
//! * **Group** (`lp-crypto`): create, join (PAKE), remove, change password, rename —
//!   [`Node::create_group`], [`Node::join`], [`Node::remove_member`], …
//! * **Network** (`lp-net`): a listener that follows the network gate and an inbound router
//!   (join or sync, see [`wire`](crate) preamble), dialers for Bonjour results
//!   ([`Node::peers_changed`]) and static addresses ([`Node::add_static_peer`]).
//! * **Sync** (`lp-sync`): one persistent session per connected member over Noise; local edits
//!   wake every session; membership changes are pushed into running sessions.
//! * **Status**: [`Node::group_state`], [`Node::sync_status`], [`Node::delivery`].
//! * **Maintenance**: trash expiry, tombstone collection, stale members, phone eviction.
//!
//! The FFI layer wraps one `Node`; the CLI (`lp serve`) runs one per process.

mod ask;
mod config;
mod conn;
mod diag;
mod hub;
mod invite;
mod layer;
mod merge;
mod node;
mod send;
mod shared;
mod status;
mod types;
mod wire;

pub use ask::{MAX_JOIN_REQUESTS_PER_WINDOW, MAX_REQUESTS_PER_DEVICE};
pub use config::{FrameTap, NodeConfig, Tuning};
pub use node::{kind_code, Invite, JoinChoice, Node, DEVICE_CODE_TTL};
pub use send::{
    send_with_kit, KitTarget, SendItem, SendKit, SendOutcome, SendProgress, SendRefusal,
    SendTarget, MAX_SEND_ITEMS,
};
pub use types::*;

// Re-exports so users of the node need not depend on every crate.
pub use lp_crypto::{FileSecretStore, KdfParams, MemorySecretStore, SecretStore};
pub use lp_store::{Profile, Store};
