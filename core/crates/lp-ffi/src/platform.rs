//! Interfaces the app implements for the core (architecture §4, "Core → app").
//!
//! Discovery (Bonjour) and the network monitor stay on the app side and drive the core through
//! `LocalPocketNode::peers_changed` / `set_network_allowed`; thumbnails are pushed with
//! `LocalPocketNode::set_thumbnail`. Only the Keychain is called *by* the core.

use crate::error::FfiError;
use lp_model::{CoreError, Result};
use std::sync::Arc;

/// Key/value secret storage backed by the Keychain on Apple platforms. Keys are short ASCII
/// names chosen by the core (e.g. `lp.identity.sign`); values are opaque bytes.
///
/// Called from core background threads. Implementations should throw `FfiError` cases; any
/// other thrown error arrives in Rust as `FfiError::Internal`.
#[uniffi::export(foreign)]
pub trait FfiSecretStore: Send + Sync {
    /// The stored value, or `None` if the key is absent.
    fn get(&self, key: String) -> std::result::Result<Option<Vec<u8>>, FfiError>;
    /// Creates or replaces a value.
    fn set(&self, key: String, value: Vec<u8>) -> std::result::Result<(), FfiError>;
    /// Removes a value. Removing an absent key is not an error.
    fn delete(&self, key: String) -> std::result::Result<(), FfiError>;
}

/// Adapts the foreign store to the core's `SecretStore` trait.
pub(crate) struct SecretsAdapter(pub Arc<dyn FfiSecretStore>);

fn to_core(e: FfiError) -> CoreError {
    match e {
        FfiError::NotFound { what } => CoreError::NotFound(what),
        FfiError::Invalid { detail } => CoreError::Invalid(detail),
        FfiError::Io { detail } | FfiError::Internal { detail } => {
            CoreError::Io(format!("keychain: {detail}"))
        }
        other => CoreError::Io(format!("keychain: {other}")),
    }
}

impl lp_node::SecretStore for SecretsAdapter {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        lp_crypto::secret_store::validate_name(name)?;
        self.0.get(name.to_string()).map_err(to_core)
    }
    fn set(&self, name: &str, value: &[u8]) -> Result<()> {
        lp_crypto::secret_store::validate_name(name)?;
        self.0
            .set(name.to_string(), value.to_vec())
            .map_err(to_core)
    }
    fn delete(&self, name: &str) -> Result<()> {
        lp_crypto::secret_store::validate_name(name)?;
        self.0.delete(name.to_string()).map_err(to_core)
    }
}
