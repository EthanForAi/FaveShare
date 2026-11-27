//! Group configuration (password verifier, salt, epoch, group secret), group creation,
//! password change, discovery tags and the [`GroupAuthority`] implementation.

use crate::identity::DeviceIdentity;
use crate::kdf::{check_password_rules, derive_verifier, KdfParams};
use crate::membership::{self, sign_entry, sign_entry_with_id};
use crate::secret_store::SecretStore;
use hmac::{Hmac, Mac};
use lp_model::bytes::{de_array, from_cbor, ser_array, to_cbor, to_hex};
use lp_model::{
    CoreError, DeviceId, DeviceKind, GroupAuthority, Hlc, MemberEntry, MemberOp, RecordId, Result,
};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::fmt;
use std::sync::{Arc, Mutex};
use subtle::ConstantTimeEq;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Secret-store name of the CBOR-encoded [`GroupConfig`].
pub const GROUP_CONFIG_SECRET: &str = "lp.group.config";
/// Secret-store name of the plain password (only where it was typed).
pub const GROUP_PASSWORD_SECRET: &str = "lp.group.password";

/// Everything a member needs to admit new devices and recognise the group.
/// Shared with authenticated members only (inside a Noise session or the join welcome).
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct GroupConfig {
    /// Id of the founder's membership entry.
    #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
    pub group_id: [u8; 16],
    /// Password epoch; starts at 1 and increases with every password change.
    pub epoch: u32,
    #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
    pub salt: [u8; 16],
    #[zeroize(skip)]
    pub kdf: KdfParams,
    /// `Argon2id(password, salt)` — the PAKE input. Password-equivalent for joining.
    #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
    pub password_verifier: [u8; 32],
    /// Random; derives the discovery tag. Rotated with every password change.
    #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
    pub group_secret: [u8; 32],
    /// The password is random and nobody knows it (a group made by a nearby invite). Members
    /// then change it by themselves after a device leaves or is removed. Omitted when false,
    /// so configurations of older devices stay byte-identical.
    #[serde(default, skip_serializing_if = "is_false")]
    pub auto: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

impl fmt::Debug for GroupConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GroupConfig")
            .field("group_id", &to_hex(&self.group_id))
            .field("epoch", &self.epoch)
            .field("kdf", &self.kdf)
            .finish_non_exhaustive()
    }
}

/// Day number used for discovery tags: whole UTC days since the Unix epoch.
pub fn day_number(unix_ms: u64) -> u64 {
    unix_ms / 86_400_000
}

/// Discovery tag for `day`: hex of the first 8 bytes of
/// `HMAC-SHA256(group_secret, "tag" || day as u64 big-endian)`.
pub fn discovery_tag(group_secret: &[u8; 32], day: u64) -> String {
    to_hex(&tag_bytes(group_secret, day))
}

fn tag_bytes(group_secret: &[u8; 32], day: u64) -> [u8; 8] {
    let mut mac =
        <Hmac<Sha256> as Mac>::new_from_slice(group_secret).expect("hmac accepts any key length");
    mac.update(b"tag");
    mac.update(&day.to_be_bytes());
    let out = mac.finalize().into_bytes();
    let mut t = [0u8; 8];
    t.copy_from_slice(&out[..8]);
    t
}

/// Whether `tag` belongs to the group on `today`, yesterday or tomorrow (clock skew).
pub fn tag_matches(group_secret: &[u8; 32], tag: &str, today: u64) -> bool {
    let Some(given) = lp_model::bytes::from_hex::<8>(&tag.to_ascii_lowercase()) else {
        return false;
    };
    let mut ok = 0u8;
    for day in [today.saturating_sub(1), today, today.saturating_add(1)] {
        ok |= tag_bytes(group_secret, day).ct_eq(&given).unwrap_u8();
    }
    ok == 1
}

impl GroupConfig {
    /// A new configuration with fresh salt and group secret.
    pub fn new(group_id: [u8; 16], epoch: u32, password: &str, kdf: KdfParams) -> Result<Self> {
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        let mut group_secret = [0u8; 32];
        OsRng.fill_bytes(&mut group_secret);
        let verifier = derive_verifier(password, &salt, kdf)?;
        let cfg = GroupConfig {
            group_id,
            epoch,
            salt,
            kdf,
            password_verifier: *verifier,
            group_secret,
            auto: false,
        };
        group_secret.zeroize();
        Ok(cfg)
    }
    pub fn to_bytes(&self) -> Result<Zeroizing<Vec<u8>>> {
        Ok(Zeroizing::new(to_cbor(self)?))
    }
    pub fn from_bytes(b: &[u8]) -> Result<Self> {
        from_cbor(b).map_err(|_| CoreError::Corrupt("group configuration".into()))
    }
    /// Today's discovery tag.
    pub fn discovery_tag(&self, day: u64) -> String {
        discovery_tag(&self.group_secret, day)
    }
    /// Verify an advertised tag (accepts `today` ± 1 day).
    pub fn tag_matches(&self, tag: &str, today: u64) -> bool {
        tag_matches(&self.group_secret, tag, today)
    }
}

/// Owns this device's group secrets in a [`SecretStore`]. Implements [`GroupAuthority`].
pub struct GroupManager {
    store: Arc<dyn SecretStore>,
    identity: Arc<DeviceIdentity>,
    lock: Mutex<()>,
    /// Secret-store names of the configuration and the typed password.
    config_name: &'static str,
    password_name: &'static str,
}

/// Secret-store name of a shared group's configuration (design-shared-groups.md).
pub const SHARED_CONFIG_SECRET: &str = "lp.shared.config";
/// Secret-store name of a shared group's password (random; kept for completeness).
pub const SHARED_PASSWORD_SECRET: &str = "lp.shared.password";

impl GroupManager {
    pub fn new(store: Arc<dyn SecretStore>, identity: Arc<DeviceIdentity>) -> Self {
        GroupManager {
            store,
            identity,
            lock: Mutex::new(()),
            config_name: GROUP_CONFIG_SECRET,
            password_name: GROUP_PASSWORD_SECRET,
        }
    }

    /// The manager of this device's shared group (its own secret names).
    pub fn shared(store: Arc<dyn SecretStore>, identity: Arc<DeviceIdentity>) -> Self {
        GroupManager {
            store,
            identity,
            lock: Mutex::new(()),
            config_name: SHARED_CONFIG_SECRET,
            password_name: SHARED_PASSWORD_SECRET,
        }
    }

    /// The secret store this manager writes to.
    pub fn secret_store(&self) -> &Arc<dyn SecretStore> {
        &self.store
    }

    pub fn identity(&self) -> &Arc<DeviceIdentity> {
        &self.identity
    }

    fn guard(&self) -> Result<std::sync::MutexGuard<'_, ()>> {
        self.lock
            .lock()
            .map_err(|_| CoreError::Io("group lock poisoned".into()))
    }

    /// The stored configuration, if this device is in a group.
    pub fn config(&self) -> Result<Option<GroupConfig>> {
        match self.store.get(self.config_name)? {
            Some(b) => {
                let b = Zeroizing::new(b);
                Ok(Some(GroupConfig::from_bytes(&b)?))
            }
            None => Ok(None),
        }
    }

    fn save_config(&self, cfg: &GroupConfig) -> Result<()> {
        self.store.set(self.config_name, &cfg.to_bytes()?)
    }

    /// The password as typed on this device ("Show password"), if known for the current epoch.
    pub fn stored_password(&self) -> Result<Option<Zeroizing<String>>> {
        match self.store.get(self.password_name)? {
            Some(b) => {
                let b = Zeroizing::new(b);
                let s = std::str::from_utf8(&b)
                    .map_err(|_| CoreError::Corrupt("stored password".into()))?;
                Ok(Some(Zeroizing::new(s.to_string())))
            }
            None => Ok(None),
        }
    }

    /// Create a group with this device as founder. Returns the configuration and the
    /// founder's self-signed `Add` entry (append it to the membership log). Runs Argon2id;
    /// call from a blocking context.
    pub fn create_group(
        &self,
        password: &str,
        name: &str,
        kind: DeviceKind,
        hlc: Hlc,
    ) -> Result<(GroupConfig, MemberEntry)> {
        self.create_group_with_params(password, name, kind, hlc, KdfParams::DEFAULT)
    }

    /// [`create_group`](Self::create_group) with explicit KDF parameters. Parameters below
    /// [`KdfParams::MIN`] are refused unless they are exactly [`KdfParams::INSECURE_TEST`]
    /// (for tests of other crates).
    pub fn create_group_with_params(
        &self,
        password: &str,
        name: &str,
        kind: DeviceKind,
        hlc: Hlc,
        kdf: KdfParams,
    ) -> Result<(GroupConfig, MemberEntry)> {
        self.create_group_full(password, name, kind, hlc, kdf, false)
    }

    /// [`create_group_with_params`](Self::create_group_with_params); `auto`: the password is
    /// random and never shown (see [`GroupConfig::auto`]).
    pub fn create_group_full(
        &self,
        password: &str,
        name: &str,
        kind: DeviceKind,
        hlc: Hlc,
        kdf: KdfParams,
        auto: bool,
    ) -> Result<(GroupConfig, MemberEntry)> {
        self.create_group_as(password, name, kind, hlc, kdf, auto, None)
    }

    /// [`create_group_full`](Self::create_group_full) with the founder's person (a shared group
    /// names its founder by the founder's My devices person).
    #[allow(clippy::too_many_arguments)]
    pub fn create_group_as(
        &self,
        password: &str,
        name: &str,
        kind: DeviceKind,
        hlc: Hlc,
        kdf: KdfParams,
        auto: bool,
        person: Option<DeviceId>,
    ) -> Result<(GroupConfig, MemberEntry)> {
        check_password_rules(password)?;
        check_kdf_for_new_config(kdf)?;
        let _g = self.guard()?;
        if self.store.get(self.config_name)?.is_some() {
            return Err(CoreError::Invalid(
                "this device is already in a group".into(),
            ));
        }
        let id = RecordId::new();
        let op = MemberOp::Add {
            device: self.identity.device(),
            // Cleaned like a joiner's name: a name over the membership limit would make the
            // founder entry (and with it the whole group) invalid.
            name: crate::join::sanitize_name(name),
            kind,
            sign_pub: self.identity.sign_pub(),
            dh_pub: self.identity.dh_pub(),
            person: person.filter(|p| *p != self.identity.device()),
        };
        let entry = sign_entry_with_id(&self.identity, id, op, hlc);
        let mut cfg = GroupConfig::new(id.0, 1, password, kdf)?;
        cfg.auto = auto;
        self.save_config(&cfg)?;
        self.store.set(self.password_name, password.as_bytes())?;
        Ok((cfg, entry))
    }

    /// Change the group password: new salt and verifier, epoch + 1, new group secret.
    /// Returns the new configuration and a signed `PasswordChanged{epoch}` entry.
    /// Runs Argon2id; call from a blocking context.
    pub fn change_password(
        &self,
        new_password: &str,
        hlc: Hlc,
    ) -> Result<(GroupConfig, MemberEntry)> {
        self.change_password_full(new_password, hlc, false)
    }

    /// [`change_password`](Self::change_password); `auto`: a random password nobody sees
    /// (automatic change after a removal in a group made by a nearby invite).
    pub fn change_password_full(
        &self,
        new_password: &str,
        hlc: Hlc,
        auto: bool,
    ) -> Result<(GroupConfig, MemberEntry)> {
        check_password_rules(new_password)?;
        let _g = self.guard()?;
        let old = self.config()?.ok_or(CoreError::NoGroup)?;
        let epoch = old
            .epoch
            .checked_add(1)
            .ok_or_else(|| CoreError::Invalid("epoch overflow".into()))?;
        let kdf = if old.kdf.meets_min() || old.kdf == KdfParams::INSECURE_TEST {
            old.kdf
        } else {
            KdfParams::DEFAULT
        };
        let mut cfg = GroupConfig::new(old.group_id, epoch, new_password, kdf)?;
        cfg.auto = auto;
        let entry = sign_entry(&self.identity, MemberOp::PasswordChanged { epoch }, hlc);
        self.save_config(&cfg)?;
        self.store
            .set(self.password_name, new_password.as_bytes())?;
        Ok((cfg, entry))
    }

    /// Store the result of a successful join (see [`crate::join::join`]). The caller
    /// appends the membership log to its store.
    pub fn store_joined(&self, config: &GroupConfig, password: &str) -> Result<()> {
        let _g = self.guard()?;
        self.save_config(config)?;
        self.store.set(self.password_name, password.as_bytes())
    }

    /// Store the configuration of a group joined with an invite (no password is known here,
    /// so "Show password" is not possible on this device).
    pub fn store_config_only(&self, config: &GroupConfig) -> Result<()> {
        let _g = self.guard()?;
        self.save_config(config)?;
        self.store.delete(self.password_name)
    }

    /// Forget the group (leave, or after being removed).
    pub fn clear_group(&self) -> Result<()> {
        let _g = self.guard()?;
        self.store.delete(self.config_name)?;
        self.store.delete(self.password_name)
    }

    /// Today's discovery tag, or `None` without a group.
    pub fn discovery_tag(&self, day: u64) -> Result<Option<String>> {
        Ok(self.config()?.map(|c| c.discovery_tag(day)))
    }

    /// Whether an advertised tag belongs to our group (today ± 1 day).
    pub fn tag_matches(&self, tag: &str, today: u64) -> Result<bool> {
        Ok(self
            .config()?
            .map(|c| c.tag_matches(tag, today))
            .unwrap_or(false))
    }

    /// This device's id.
    pub fn device(&self) -> DeviceId {
        self.identity.device()
    }
}

fn check_kdf_for_new_config(kdf: KdfParams) -> Result<()> {
    if kdf == KdfParams::INSECURE_TEST || (kdf.meets_min() && kdf.within_max()) {
        Ok(())
    } else {
        Err(CoreError::Invalid(
            "KDF parameters below the minimum".into(),
        ))
    }
}

impl GroupAuthority for GroupManager {
    fn accept_members(
        &self,
        local_log: &[MemberEntry],
        incoming: &[MemberEntry],
    ) -> Vec<MemberEntry> {
        membership::accept_members(local_log, incoming)
    }

    fn is_member(&self, log: &[MemberEntry], device: &DeviceId) -> bool {
        membership::is_member(log, device)
    }

    fn people(&self, log: &[MemberEntry]) -> lp_model::People {
        membership::people(log)
    }

    fn group_config(&self) -> Option<Vec<u8>> {
        // A read error is reported as "no configuration to share"; the session continues.
        let cfg = self.config().ok().flatten()?;
        cfg.to_bytes().ok().map(|b| b.to_vec())
    }

    fn apply_group_config(&self, blob: &[u8]) -> Result<bool> {
        let incoming = GroupConfig::from_bytes(blob)?;
        if !incoming.kdf.within_max() {
            return Err(CoreError::Invalid("KDF parameters out of range".into()));
        }
        let _g = self.guard()?;
        let Some(local) = self.config()? else {
            return Err(CoreError::NoGroup);
        };
        if local.group_id != incoming.group_id {
            return Err(CoreError::Invalid("configuration of another group".into()));
        }
        // Newest epoch wins. Two members may change the password at the same time (the
        // automatic change after a removal): for the same epoch the configuration with the
        // larger SHA-256(group_secret) wins everywhere, so the group ends up on one secret.
        let newer = incoming.epoch > local.epoch
            || (incoming.epoch == local.epoch
                && incoming.group_secret != local.group_secret
                && tie_rank(&incoming) > tie_rank(&local));
        if !newer {
            return Ok(false);
        }
        self.save_config(&incoming)?;
        // The password typed here belongs to an older epoch now.
        self.store.delete(self.password_name)?;
        Ok(true)
    }
}

/// Orders two configurations of the same epoch (see `apply_group_config`).
fn tie_rank(c: &GroupConfig) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(c.group_secret).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret_store::MemorySecretStore;

    pub(crate) fn manager(n: u8) -> GroupManager {
        let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        let id =
            Arc::new(DeviceIdentity::load_or_create(store.as_ref(), DeviceId([n; 16])).unwrap());
        GroupManager::new(store, id)
    }

    // Case: create a group with "short", with a too-weak KDF (1024 KiB), with valid input, and a
    // second time (another password); then format the config with Debug.
    // Expected: "short" → Invalid("password must have at least 10 characters"); weak KDF →
    // Invalid("KDF parameters below the minimum"); after both, no config and no password stored;
    // valid → epoch 1, group_id == entry id, log verifies with this device a member, config and
    // password stored; the second create → Invalid("this device is already in a group") and the
    // stored config and password are unchanged; Debug output has neither the group secret nor the
    // verifier in hex.
    #[test]
    fn create_group_rules() {
        let m = manager(1);
        assert_eq!(
            m.create_group_with_params(
                "short",
                "Mac",
                DeviceKind::Mac,
                Hlc::new(1, 0),
                KdfParams::INSECURE_TEST
            )
            .unwrap_err(),
            CoreError::Invalid("password must have at least 10 characters".into())
        );
        assert_eq!(
            m.create_group_with_params(
                "long enough pw",
                "Mac",
                DeviceKind::Mac,
                Hlc::new(1, 0),
                KdfParams {
                    m_kib: 1024,
                    t: 1,
                    p: 1
                }
            )
            .unwrap_err(),
            CoreError::Invalid("KDF parameters below the minimum".into())
        );
        // Neither refused create stored anything.
        assert_eq!(m.config().unwrap(), None);
        assert!(m.stored_password().unwrap().is_none());
        let (cfg, entry) = m
            .create_group_with_params(
                "long enough pw",
                "Mac",
                DeviceKind::Mac,
                Hlc::new(1, 0),
                KdfParams::INSECURE_TEST,
            )
            .unwrap();
        assert_eq!(cfg.epoch, 1);
        assert_eq!(cfg.group_id, entry.id.0);
        let st = membership::verify_log(&cfg.group_id, &[entry]).unwrap();
        assert!(st.is_member(&m.device()));
        assert_eq!(m.config().unwrap(), Some(cfg.clone()));
        assert_eq!(
            m.stored_password().unwrap().as_deref().map(|s| s.as_str()),
            Some("long enough pw")
        );
        assert_eq!(
            m.create_group_with_params(
                "another password",
                "Mac",
                DeviceKind::Mac,
                Hlc::new(1, 0),
                KdfParams::INSECURE_TEST
            )
            .unwrap_err(),
            CoreError::Invalid("this device is already in a group".into())
        );
        // The refused second create left the first group as it was.
        assert_eq!(m.config().unwrap(), Some(cfg.clone()));
        assert_eq!(
            m.stored_password().unwrap().as_deref().map(|s| s.as_str()),
            Some("long enough pw")
        );
        // Debug output never contains secrets.
        let cfg = m.config().unwrap().unwrap();
        let dbg = format!("{cfg:?}");
        assert!(
            !dbg.contains(&to_hex(&cfg.group_secret))
                && !dbg.contains(&to_hex(&cfg.password_verifier))
        );
    }

    // TC33 (config part): password change bumps the epoch and rotates every secret.
    // Case: A changes the password; member B applies A's new config, then the old and the same
    // config again; then another group's config (epoch 99) and garbage.
    // Expected: epoch 2, entry PasswordChanged{epoch: 2}, new salt, verifier and secret, same group
    // id; B applies it (true), epoch 2, no stored password; older and equal configs return false, B
    // keeps c2; the foreign config and garbage are errors.
    #[test]
    fn change_password_and_apply_newest_epoch() {
        let a = manager(1);
        let (c1, _) = a
            .create_group_with_params(
                "first password",
                "Mac",
                DeviceKind::Mac,
                Hlc::new(1, 0),
                KdfParams::INSECURE_TEST,
            )
            .unwrap();
        // B is another member holding the same configuration.
        let b = manager(2);
        b.store_joined(&c1, "first password").unwrap();

        let (c2, e) = a
            .change_password("second password", Hlc::new(2, 0))
            .unwrap();
        assert_eq!(c2.epoch, 2);
        assert_eq!(e.op, MemberOp::PasswordChanged { epoch: 2 });
        assert_ne!(c2.salt, c1.salt);
        assert_ne!(c2.password_verifier, c1.password_verifier);
        assert_ne!(c2.group_secret, c1.group_secret);
        assert_eq!(c2.group_id, c1.group_id);

        // Newest epoch wins; older or equal is ignored.
        assert!(b.apply_group_config(&a.group_config().unwrap()).unwrap());
        assert_eq!(b.config().unwrap().unwrap().epoch, 2);
        assert!(b.stored_password().unwrap().is_none());
        assert!(!b.apply_group_config(&c1.to_bytes().unwrap()).unwrap());
        assert!(!b.apply_group_config(&c2.to_bytes().unwrap()).unwrap());
        assert_eq!(b.config().unwrap().unwrap(), c2);

        // Another group's configuration is refused.
        let x = manager(3);
        let (cx, _) = x
            .create_group_with_params(
                "other password",
                "Mac",
                DeviceKind::Mac,
                Hlc::new(1, 0),
                KdfParams::INSECURE_TEST,
            )
            .unwrap();
        let mut cx = cx.clone();
        cx.epoch = 99;
        assert!(b.apply_group_config(&cx.to_bytes().unwrap()).is_err());
        assert!(b.apply_group_config(b"garbage").is_err());
    }

    // Case: discovery tags of a secret for day 20,000, neighbouring days, another secret, upper
    // case and a bad tag.
    // Expected: 16 chars; differs by day and by secret; matches on days 19,999-20,001 and in upper
    // case; no match on 20,002, with another secret or for "zz"; day_number(3 days + 5 ms) == 3.
    #[test]
    fn discovery_tags() {
        let secret = [5u8; 32];
        let t = discovery_tag(&secret, 20_000);
        assert_eq!(t.len(), 16);
        assert_ne!(t, discovery_tag(&secret, 20_001));
        assert_ne!(t, discovery_tag(&[6u8; 32], 20_000));
        assert!(tag_matches(&secret, &t, 20_000));
        assert!(tag_matches(&secret, &t, 20_001));
        assert!(tag_matches(&secret, &t, 19_999));
        assert!(tag_matches(&secret, &t.to_uppercase(), 20_000));
        assert!(!tag_matches(&secret, &t, 20_002));
        assert!(!tag_matches(&[6u8; 32], &t, 20_000));
        assert!(!tag_matches(&secret, "zz", 20_000));
        assert_eq!(day_number(86_400_000 * 3 + 5), 3);
    }
}
