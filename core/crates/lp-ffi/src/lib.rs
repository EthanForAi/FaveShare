//! lp-ffi — the UniFFI boundary of the LocalPocket core. This is the only crate the Apple apps
//! link (as a static library inside `LocalPocketCoreFFI.xcframework`); the Swift bindings are
//! generated from this crate in library mode by `scripts/build-core.sh`.
//!
//! Layout (extend in place; see `docs/agents/core-net.md` → "Extending the FFI"):
//! - [`error`]: [`FfiError`], the closed error enum the apps see, mapped from `lp_model::CoreError`.
//! - [`events`]: [`FfiEvent`] (mirror of `lp_model::CoreEvent`), the foreign [`EventListener`]
//!   trait and [`ListenerSink`], an `lp_model::EventSink` that forwards to it.
//! - [`platform`]: interfaces the app implements for the core (`SecretStore` = Keychain).
//! - [`runtime`]: the Tokio runtime owned by the core object; async FFI methods run on it.
//! - [`core`]: [`CoreHandle`], the object the app creates. Its spike methods (CORE-00) live in
//!   [`spike`] and can be removed once the real API (CORE-07) replaces them.
//!
//! Rules (architecture §4 "The FFI boundary"): every exported call is safe from any thread; long
//! operations are `async`; lists are paged; nothing here logs user content.

uniffi::setup_scaffolding!();

pub mod core;
pub mod error;
pub mod events;
pub mod platform;
pub mod runtime;
pub mod spike;

pub use crate::core::CoreHandle;
pub use error::FfiError;
pub use events::{EventListener, FfiEvent, ListenerSink};
pub use platform::SecretStore;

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
