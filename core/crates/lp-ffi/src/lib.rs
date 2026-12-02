//! lp-ffi — the UniFFI boundary of the FaveShare core. This is the only crate the Apple apps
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

pub mod activity_log;
pub mod error;
pub mod events;
pub mod node;
pub mod platform;
pub mod runtime;
pub mod send;
pub mod types;

pub use activity_log::{
    log_clear, log_event, log_export, log_info, log_start, FfiLogConfig, FfiLogInfo, FfiLogLevel,
};
pub use error::FfiError;
pub use events::{FfiEvent, FfiEventListener, FfiPauseReason};
pub use node::LocalPocketNode;
pub use platform::FfiSecretStore;
pub use send::{
    FfiKitSender, FfiSendItem, FfiSendOutcome, FfiSendProgress, FfiSendRefusal, FfiSendTarget,
};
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

/// A file name valid on Windows, macOS, iOS and Android for exporting or sharing a file named
/// `name` (NFC, no reserved characters or device names, no trailing dots or spaces, at most 255
/// UTF-8 bytes and UTF-16 units). Empty results become `fallback`, then `"file"`.
/// Used by the Kotlin apps for `named/` links and Save as (architecture-android-windows §3).
#[uniffi::export]
pub fn export_file_name(name: String, fallback: String) -> String {
    lp_store::portable::export_file_name(&name, &fallback)
}

/// Makes `dst` refer to the bytes of `src`: a hard link, or a copy when the volume has no hard
/// links (FAT/exFAT, some network drives). Returns `true` for a link, `false` for a copy.
#[uniffi::export]
pub fn link_or_copy_file(src: String, dst: String) -> Result<bool, FfiError> {
    match lp_store::portable::link_or_copy(std::path::Path::new(&src), std::path::Path::new(&dst)) {
        Ok(o) => Ok(o == lp_store::portable::LinkOutcome::Linked),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Err(FfiError::NotFound {
            what: format!("file {src}"),
        }),
        Err(e) => Err(FfiError::Io {
            detail: e.to_string(),
        }),
    }
}

#[cfg(test)]
mod portable_tests {
    use super::*;

    #[test]
    fn export_file_name_is_exported_unchanged() {
        // Case: "a:b.txt" with fallback "x", and "" with fallback "01HXYZ".
        // Expected: "a-b.txt" and "01HXYZ" (the lp-store rule, unchanged through the FFI).
        assert_eq!(export_file_name("a:b.txt".into(), "x".into()), "a-b.txt");
        assert_eq!(export_file_name("".into(), "01HXYZ".into()), "01HXYZ");
    }

    #[test]
    fn link_or_copy_file_links_and_reports_missing_sources() {
        // Case: an existing file linked into the same temp dir; then a missing source.
        // Expected: Ok(true) and identical bytes; then Err(NotFound).
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("s");
        std::fs::write(&src, b"abc").unwrap();
        let dst = d.path().join("d.txt");
        let r = link_or_copy_file(src.display().to_string(), dst.display().to_string());
        assert_eq!(r, Ok(true));
        assert_eq!(std::fs::read(&dst).unwrap(), b"abc");
        let r = link_or_copy_file(
            d.path().join("none").display().to_string(),
            dst.display().to_string(),
        );
        assert!(matches!(r, Err(FfiError::NotFound { .. })), "{r:?}");
    }
}
