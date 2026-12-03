//! Storage for small secrets (keys, group configuration, the typed password).
//!
//! The apps implement [`SecretStore`] on the Keychain (device-only, not synchronizable).
//! [`FileSecretStore`] is for the CLI and tests; [`MemorySecretStore`] for unit tests.

use lp_model::DeviceId;
use lp_model::{CoreError, Result};
use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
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

/// The secrets of one device, kept under names ending in its id (`lp.identity.<device hex>`).
///
/// Before 1.2.1 the names had no device part, so two installs sharing one secret store (on a
/// Mac: the App Store app and the direct download, both in the login Keychain under service
/// `com.localpocket.core`) read each other's identity, found it was not theirs, and each made a
/// new one over it: the device that started last kept a key its group did not know, and its
/// devices refused it. With per-device names neither can see the other's.
///
/// [`DeviceSecrets::open`] moves an install's secrets from the old names the first time, but
/// only when the old identity is this device's own; the old items are left in place, so an
/// older build of the same app still finds them.
pub struct DeviceSecrets {
    inner: Arc<dyn SecretStore>,
    suffix: String,
}

/// What [`DeviceSecrets::open`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretsOrigin {
    /// Already under this device's names.
    Own,
    /// Moved from the old shared names (this device's identity was there).
    Moved,
    /// Nothing stored for this device yet (a new install).
    New,
    /// The old names hold another device's identity: this device's own secrets are gone
    /// (overwritten by another install before 1.2.1, or never stored here).
    OtherDevice(DeviceId),
}

/// Every secret name the core stores (all of them per device).
pub const SECRET_NAMES: [&str; 5] = [
    crate::identity::IDENTITY_SECRET,
    crate::group::GROUP_CONFIG_SECRET,
    crate::group::GROUP_PASSWORD_SECRET,
    crate::group::SHARED_CONFIG_SECRET,
    crate::group::SHARED_PASSWORD_SECRET,
];

impl DeviceSecrets {
    /// `device`'s secrets in `inner`, moving them from the old names if they are there.
    pub fn open(inner: Arc<dyn SecretStore>, device: DeviceId) -> Result<(Self, SecretsOrigin)> {
        let me = Self {
            inner,
            suffix: device.to_hex(),
        };
        let id = crate::identity::IDENTITY_SECRET;
        if me.inner.get(&me.scoped(id))?.is_some() {
            return Ok((me, SecretsOrigin::Own));
        }
        let Some(old) = me.inner.get(id)? else {
            return Ok((me, SecretsOrigin::New));
        };
        // Unreadable: refuse to start rather than replace what may be this device's keys
        // (as `DeviceIdentity::load_or_create` does for its own name).
        let owner = crate::identity::stored_identity_device(&old)
            .ok_or_else(|| CoreError::Corrupt("stored identity".into()))?;
        if owner != device {
            return Ok((me, SecretsOrigin::OtherDevice(owner)));
        }
        // The identity goes last: until it is there, the move runs again at the next start.
        for name in SECRET_NAMES.iter().filter(|n| **n != id) {
            if let Some(mut v) = me.inner.get(name)? {
                me.inner.set(&me.scoped(name), &v)?;
                v.zeroize();
            }
        }
        me.inner.set(&me.scoped(id), &old)?;
        let mut old = old;
        old.zeroize();
        Ok((me, SecretsOrigin::Moved))
    }

    fn scoped(&self, name: &str) -> String {
        format!("{name}.{}", self.suffix)
    }
}

impl SecretStore for DeviceSecrets {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        self.inner.get(&self.scoped(name))
    }
    fn set(&self, name: &str, value: &[u8]) -> Result<()> {
        self.inner.set(&self.scoped(name), value)
    }
    fn delete(&self, name: &str) -> Result<()> {
        self.inner.delete(&self.scoped(name))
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
    use crate::group::GROUP_CONFIG_SECRET;
    use crate::identity::{DeviceIdentity, IDENTITY_SECRET};

    fn dev(n: u8) -> DeviceId {
        DeviceId([n; 16])
    }

    fn open(raw: &Arc<MemorySecretStore>, d: DeviceId) -> (DeviceSecrets, SecretsOrigin) {
        DeviceSecrets::open(raw.clone(), d).unwrap()
    }

    // Case: two installs (devices A and B) share one secret store, as the Mac App Store app and
    // the direct download share the login Keychain; they start A, B, A, B, A.
    // Expected: each keeps the key it made first (same Noise key at every start); the store has
    // one identity per device under its own name and none under the old shared name.
    #[test]
    fn two_devices_on_one_store_keep_their_own_keys() {
        let raw = Arc::new(MemorySecretStore::new());
        let (a, b) = (dev(1), dev(2));
        let key = |d| {
            let (s, _) = open(&raw, d);
            DeviceIdentity::load_or_create(&s, d).unwrap().dh_pub()
        };
        let (ka, kb) = (key(a), key(b));
        assert_ne!(ka, kb);
        for _ in 0..2 {
            assert_eq!(key(a), ka, "A keeps its key");
            assert_eq!(key(b), kb, "B keeps its key");
        }
        assert!(raw
            .get(&format!("{IDENTITY_SECRET}.{}", a.to_hex()))
            .unwrap()
            .is_some());
        assert!(raw
            .get(&format!("{IDENTITY_SECRET}.{}", b.to_hex()))
            .unwrap()
            .is_some());
        assert_eq!(raw.get(IDENTITY_SECRET).unwrap(), None);
        assert_eq!(open(&raw, a).1, SecretsOrigin::Own);
    }

    // Case: an install from before 1.2.1 (secrets under the old names: identity and group
    // configuration of device A) starts with per-device names, then starts again.
    // Expected: first start Moved, same key as before, the group configuration readable; the old
    // items are still there; the second start Own (nothing moved again).
    #[test]
    fn old_names_move_once_to_their_owner() {
        let raw = Arc::new(MemorySecretStore::new());
        let a = dev(1);
        let old_key = DeviceIdentity::load_or_create(raw.as_ref(), a)
            .unwrap()
            .dh_pub();
        raw.set(GROUP_CONFIG_SECRET, b"config").unwrap();
        let (s, origin) = open(&raw, a);
        assert_eq!(origin, SecretsOrigin::Moved);
        assert_eq!(
            DeviceIdentity::load_or_create(&s, a).unwrap().dh_pub(),
            old_key
        );
        assert_eq!(
            s.get(GROUP_CONFIG_SECRET).unwrap().as_deref(),
            Some(&b"config"[..])
        );
        assert!(
            raw.get(IDENTITY_SECRET).unwrap().is_some(),
            "old identity kept"
        );
        assert!(
            raw.get(GROUP_CONFIG_SECRET).unwrap().is_some(),
            "old config kept"
        );
        assert_eq!(open(&raw, a).1, SecretsOrigin::Own);
    }

    // Case: the old names hold device B's identity and group configuration (B wrote them
    // last); device A starts.
    // Expected: OtherDevice(B); A gets a new key of its own, does not see B's group
    // configuration, and B's old items are untouched (B still moves them later).
    #[test]
    fn another_devices_old_secrets_are_not_taken() {
        let raw = Arc::new(MemorySecretStore::new());
        let (a, b) = (dev(1), dev(2));
        let b_key = DeviceIdentity::load_or_create(raw.as_ref(), b)
            .unwrap()
            .dh_pub();
        raw.set(GROUP_CONFIG_SECRET, b"b's config").unwrap();
        let (s, origin) = open(&raw, a);
        assert_eq!(origin, SecretsOrigin::OtherDevice(b));
        assert_ne!(
            DeviceIdentity::load_or_create(&s, a).unwrap().dh_pub(),
            b_key
        );
        assert_eq!(s.get(GROUP_CONFIG_SECRET).unwrap(), None);
        let (sb, origin) = open(&raw, b);
        assert_eq!(origin, SecretsOrigin::Moved);
        assert_eq!(
            DeviceIdentity::load_or_create(&sb, b).unwrap().dh_pub(),
            b_key
        );
        assert_eq!(
            sb.get(GROUP_CONFIG_SECRET).unwrap().as_deref(),
            Some(&b"b's config"[..])
        );
    }

    // Case: an empty store; and a store whose old identity is not readable.
    // Expected: New for the empty store; Corrupt("stored identity") for the unreadable one
    // (the start fails instead of replacing keys that may be this device's).
    #[test]
    fn new_and_unreadable_old_identity() {
        let raw = Arc::new(MemorySecretStore::new());
        let (s1, origin) = open(&raw, dev(1));
        assert_eq!(origin, SecretsOrigin::New);
        DeviceIdentity::load_or_create(&s1, dev(1)).unwrap();
        raw.set(IDENTITY_SECRET, b"not cbor").unwrap();
        let err = DeviceSecrets::open(raw.clone(), dev(3)).err().unwrap();
        assert_eq!(err, CoreError::Corrupt("stored identity".into()));
        // A device that already has its own items is not affected by the old one.
        assert_eq!(open(&raw, dev(1)).1, SecretsOrigin::Own);
    }

    // Case: set, get and delete through the per-device store of A and of B.
    // Expected: each sees only its own values; deleting A's leaves B's.
    #[test]
    fn per_device_set_get_delete() {
        let raw = Arc::new(MemorySecretStore::new());
        let (sa, _) = open(&raw, dev(1));
        let (sb, _) = open(&raw, dev(2));
        sa.set("lp.group.password", b"a").unwrap();
        sb.set("lp.group.password", b"b").unwrap();
        assert_eq!(
            sa.get("lp.group.password").unwrap().as_deref(),
            Some(&b"a"[..])
        );
        assert_eq!(
            sb.get("lp.group.password").unwrap().as_deref(),
            Some(&b"b"[..])
        );
        sa.delete("lp.group.password").unwrap();
        assert_eq!(sa.get("lp.group.password").unwrap(), None);
        assert_eq!(
            sb.get("lp.group.password").unwrap().as_deref(),
            Some(&b"b"[..])
        );
    }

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
