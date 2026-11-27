//! Storage for small secrets (keys, group configuration, the typed password).
//!
//! The apps implement [`SecretStore`] on the Keychain (device-only, not synchronizable).
//! [`FileSecretStore`] is for the CLI and tests; [`MemorySecretStore`] for unit tests.

use lp_model::{CoreError, Result};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use zeroize::Zeroize;

/// A key/value store for secrets. Names are short ASCII identifiers such as
/// `lp.identity.sign` (letters, digits, `.`, `_`, `-`; at most 128 bytes).
pub trait SecretStore: Send + Sync + 'static {
    /// The secret stored under `name`, or `None`.
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>>;
    /// Create or replace a secret.
    fn set(&self, name: &str, value: &[u8]) -> Result<()>;
    /// Remove a secret. Removing a missing secret is not an error.
    fn delete(&self, name: &str) -> Result<()>;
}

/// Check a secret name. Every store applies the same rule so names stay portable.
pub fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-');
    if ok {
        Ok(())
    } else {
        Err(CoreError::Invalid("bad secret name".into()))
    }
}

/// In-memory store for tests. Values are wiped when replaced, deleted or dropped.
#[derive(Default)]
pub struct MemorySecretStore {
    map: Mutex<HashMap<String, Vec<u8>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
    fn lock(&self) -> Result<std::sync::MutexGuard<'_, HashMap<String, Vec<u8>>>> {
        self.map
            .lock()
            .map_err(|_| CoreError::Io("secret store lock poisoned".into()))
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        validate_name(name)?;
        Ok(self.lock()?.get(name).cloned())
    }
    fn set(&self, name: &str, value: &[u8]) -> Result<()> {
        validate_name(name)?;
        if let Some(mut old) = self.lock()?.insert(name.to_string(), value.to_vec()) {
            old.zeroize();
        }
        Ok(())
    }
    fn delete(&self, name: &str) -> Result<()> {
        validate_name(name)?;
        if let Some(mut old) = self.lock()?.remove(name) {
            old.zeroize();
        }
        Ok(())
    }
}

impl Drop for MemorySecretStore {
    fn drop(&mut self) {
        if let Ok(map) = self.map.get_mut() {
            for v in map.values_mut() {
                v.zeroize();
            }
        }
    }
}

/// One file per secret in a directory. The directory is created with mode 0700 and every
/// file with mode 0600; writes go to a temporary file that is then renamed, so a crash
/// never leaves a half-written secret. For the CLI and tests only — the apps use the Keychain.
pub struct FileSecretStore {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl FileSecretStore {
    /// Open (and create if needed) a store in `dir`.
    pub fn open(dir: impl AsRef<Path>) -> Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        }
        Ok(FileSecretStore {
            dir,
            lock: Mutex::new(()),
        })
    }

    fn path(&self, name: &str) -> Result<PathBuf> {
        validate_name(name)?;
        Ok(self.dir.join(name))
    }

    fn guard(&self) -> Result<std::sync::MutexGuard<'_, ()>> {
        self.lock
            .lock()
            .map_err(|_| CoreError::Io("secret store lock poisoned".into()))
    }
}

impl SecretStore for FileSecretStore {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        let path = self.path(name)?;
        let _g = self.guard()?;
        match fs::read(&path) {
            Ok(v) => Ok(Some(v)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn set(&self, name: &str, value: &[u8]) -> Result<()> {
        let path = self.path(name)?;
        let tmp = self.dir.join(format!(".{name}.tmp"));
        let _g = self.guard()?;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        #[cfg(unix)]
        {
            // `mode` only applies when the file is created; enforce it for a stale temp file too.
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(value)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &path)?;
        Ok(())
    }

    fn delete(&self, name: &str) -> Result<()> {
        let path = self.path(name)?;
        let _g = self.guard()?;
        match fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exercise(s: &dyn SecretStore) {
        assert_eq!(s.get("a.b").unwrap(), None);
        s.set("a.b", b"one").unwrap();
        assert_eq!(s.get("a.b").unwrap().as_deref(), Some(&b"one"[..]));
        s.set("a.b", b"two").unwrap();
        assert_eq!(s.get("a.b").unwrap().as_deref(), Some(&b"two"[..]));
        s.delete("a.b").unwrap();
        s.delete("a.b").unwrap();
        assert_eq!(s.get("a.b").unwrap(), None);
        assert!(s.set("../etc", b"x").is_err());
        assert!(s.set("a/b", b"x").is_err());
        assert!(s.set("", b"x").is_err());
    }

    // Case: run the shared exercise on MemorySecretStore: get/set/overwrite/delete a key, bad names.
    // Expected: missing key is None; values read back "one" then "two"; delete (twice) leaves None;
    // names "../etc", "a/b" and "" are refused with an error.
    #[test]
    fn memory_store() {
        exercise(&MemorySecretStore::new());
    }

    // Case: run the same exercise on FileSecretStore, store "k" = "secret", reopen the folder.
    // Expected: the exercise passes; on Unix the key file is mode 0600 and the folder 0700; a second
    // instance reads "secret" back.
    #[test]
    fn file_store_round_trip_and_permissions() {
        let dir =
            std::env::temp_dir().join(format!("lp-crypto-secrets-{}", lp_model::RecordId::new()));
        let s = FileSecretStore::open(&dir).unwrap();
        exercise(&s);
        s.set("k", b"secret").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("k")).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let dmode = fs::metadata(&dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(dmode, 0o700);
        }
        // A second instance sees the same data (survives "relaunch").
        let s2 = FileSecretStore::open(&dir).unwrap();
        assert_eq!(s2.get("k").unwrap().as_deref(), Some(&b"secret"[..]));
        fs::remove_dir_all(&dir).unwrap();
    }
}
