//! Interfaces the app implements for the core (architecture §4, "Core → app").
//!
//! Add `Discovery`, `Thumbnailer`, `NetworkMonitor`, `Logger` here the same way.

use crate::error::FfiError;

/// Key/value secret storage backed by the Keychain on Apple platforms. Keys are short ASCII
/// names chosen by the core (e.g. `device-key`); values are opaque bytes.
///
/// Called from core background threads. Implementations should throw `FfiError` cases; any
/// other thrown error arrives in Rust as `FfiError::Internal`.
#[uniffi::export(foreign)]
pub trait SecretStore: Send + Sync {
    /// The stored value, or `None` if the key is absent.
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, FfiError>;
    /// Creates or replaces a value.
    fn set(&self, key: String, value: Vec<u8>) -> Result<(), FfiError>;
    /// Removes a value. Removing an absent key is not an error.
    fn delete(&self, key: String) -> Result<(), FfiError>;
}
