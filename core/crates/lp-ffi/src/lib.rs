//! lp-ffi — the UniFFI boundary of the LocalPocket core. This is the only crate the Apple apps
//! link (as a static library inside `LocalPocketCoreFFI.xcframework`); the Swift bindings are
//! generated from this crate in library mode by `scripts/build-core.sh`.
//!
//! Layout:
//! - [`node`]: [`LocalPocketNode`], the object the app creates. It wraps one `lp_node::Node`
//!   on its own Tokio runtime and exposes the library, history, group, sync, settings and
//!   storage API that `LocalPocketCore` (Swift) needs.
//! - [`types`]: records and enums crossing the boundary (`Ffi*`), converted from core types.
//! - [`error`]: [`FfiError`], the closed error enum the apps see, mapped from `CoreError`.
//! - [`events`]: [`FfiEvent`], the foreign [`FfiEventListener`] trait and the event pump.
//! - [`platform`]: [`FfiSecretStore`], the Keychain interface the app implements.
//! - [`runtime`]: the Tokio runtime owned by the node object.
//!
//! Rules (architecture §4 "The FFI boundary"): every exported call is safe from any thread; long
//! operations are `async`; lists are paged; nothing here logs user content.

uniffi::setup_scaffolding!();

pub mod error;
pub mod events;
pub mod node;
pub mod platform;
pub mod runtime;
pub mod types;

pub use error::FfiError;
pub use events::{FfiEvent, FfiEventListener, FfiPauseReason};
pub use node::LocalPocketNode;
pub use platform::FfiSecretStore;
pub use types::*;

/// Version of the core library (Cargo package version).
#[uniffi::export]
pub fn core_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

/// Wire protocol version this build speaks.
#[uniffi::export]
pub fn protocol_version() -> u32 {
    lp_model::PROTOCOL_VERSION
}
