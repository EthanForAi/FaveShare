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

#[cfg(test)]
mod tests {
    use super::*;
    use lp_node::SecretStore;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// A foreign store that records calls and fails `get`/`set`/`delete` with a chosen error.
    #[derive(Default)]
    struct Foreign {
        data: Mutex<HashMap<String, Vec<u8>>>,
        calls: Mutex<Vec<String>>,
        fail: Mutex<Option<FfiError>>,
    }
    impl Foreign {
        fn check(&self, call: String) -> std::result::Result<(), FfiError> {
            self.calls.lock().unwrap().push(call);
            match self.fail.lock().unwrap().clone() {
                Some(e) => Err(e),
                None => Ok(()),
            }
        }
    }
    impl FfiSecretStore for Foreign {
        fn get(&self, key: String) -> std::result::Result<Option<Vec<u8>>, FfiError> {
            self.check(format!("get {key}"))?;
            Ok(self.data.lock().unwrap().get(&key).cloned())
        }
        fn set(&self, key: String, value: Vec<u8>) -> std::result::Result<(), FfiError> {
            self.check(format!("set {key}"))?;
            self.data.lock().unwrap().insert(key, value);
            Ok(())
        }
        fn delete(&self, key: String) -> std::result::Result<(), FfiError> {
            self.check(format!("delete {key}"))?;
            self.data.lock().unwrap().remove(&key);
            Ok(())
        }
    }

    // Case: errors a Swift Keychain adapter may throw, converted for the core.
    // Expected: NotFound and Invalid keep their kind and text; Io and Internal become
    // Io("keychain: <detail>"); every other case becomes Io("keychain: <its message>").
    #[test]
    fn foreign_errors_map_to_core_errors() {
        let rows: Vec<(FfiError, CoreError)> = vec![
            (
                FfiError::NotFound { what: "k".into() },
                CoreError::NotFound("k".into()),
            ),
            (
                FfiError::Invalid { detail: "d".into() },
                CoreError::Invalid("d".into()),
            ),
            (
                FfiError::Io {
                    detail: "errSecInteractionNotAllowed".into(),
                },
                CoreError::Io("keychain: errSecInteractionNotAllowed".into()),
            ),
            (
                FfiError::Internal {
                    detail: "NSError".into(),
                },
                CoreError::Io("keychain: NSError".into()),
            ),
            (
                FfiError::Closed,
                CoreError::Io("keychain: connection closed".into()),
            ),
            (
                FfiError::NoSpace { needed: 5 },
                CoreError::Io("keychain: not enough free space: need 5 bytes".into()),
            ),
            (
                FfiError::Db {
                    detail: "busy".into(),
                },
                CoreError::Io("keychain: database error: busy".into()),
            ),
            (
                FfiError::Timeout,
                CoreError::Io("keychain: timed out".into()),
            ),
        ];
        for (ffi, core) in rows {
            let label = format!("{ffi:?}");
            assert_eq!(to_core(ffi), core, "{label}");
        }
    }

    // Case: set, get, delete and get again through the adapter, with empty and binary values.
    // Expected: values come back byte for byte; a missing key is `None`; deleting a missing
    // key is fine; the foreign store saw exactly those calls with the core's key names.
    #[test]
    fn adapter_round_trips_values() {
        let f = Arc::new(Foreign::default());
        let a = SecretsAdapter(f.clone());
        assert_eq!(a.get("lp.identity"), Ok(None));
        a.set("lp.identity", &[0, 255, 1, 2]).unwrap();
        a.set("lp.group.config", &[]).unwrap();
        assert_eq!(a.get("lp.identity"), Ok(Some(vec![0, 255, 1, 2])));
        assert_eq!(a.get("lp.group.config"), Ok(Some(vec![])));
        a.delete("lp.identity").unwrap();
        a.delete("lp.identity").unwrap();
        assert_eq!(a.get("lp.identity"), Ok(None));
        assert_eq!(
            *f.calls.lock().unwrap(),
            vec![
                "get lp.identity",
                "set lp.identity",
                "set lp.group.config",
                "get lp.identity",
                "get lp.group.config",
                "delete lp.identity",
                "delete lp.identity",
                "get lp.identity",
            ]
        );
    }

    // Case: key names the core would never use (empty, with a slash, with a space, `..`).
    // Expected: each call fails with Invalid before the foreign store is called at all.
    #[test]
    fn invalid_names_never_reach_the_foreign_store() {
        let f = Arc::new(Foreign::default());
        let a = SecretsAdapter(f.clone());
        for name in ["", "a/b", "a b", "..", "../x"] {
            assert!(
                matches!(a.get(name), Err(CoreError::Invalid(_))),
                "get {name:?}"
            );
            assert!(
                matches!(a.set(name, b"v"), Err(CoreError::Invalid(_))),
                "set {name:?}"
            );
            assert!(
                matches!(a.delete(name), Err(CoreError::Invalid(_))),
                "delete {name:?}"
            );
        }
        assert_eq!(*f.calls.lock().unwrap(), Vec::<String>::new());
    }

    // Case: the foreign store throws (an `Internal` error, as a non-FfiError Swift error
    // arrives) from get, set and delete.
    // Expected: each returns Io("keychain: boom") to the core.
    #[test]
    fn adapter_maps_failures_of_every_call() {
        let f = Arc::new(Foreign::default());
        *f.fail.lock().unwrap() = Some(FfiError::Internal {
            detail: "boom".into(),
        });
        let a = SecretsAdapter(f);
        let want = CoreError::Io("keychain: boom".into());
        assert_eq!(a.get("lp.identity"), Err(want.clone()));
        assert_eq!(a.set("lp.identity", b"x"), Err(want.clone()));
        assert_eq!(a.delete("lp.identity"), Err(want));
    }
}
