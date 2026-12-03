//! Device identity: an Ed25519 signing key (membership entries) and an X25519 static key
//! (Noise). Created once per device id and kept in the [`SecretStore`].

use crate::secret_store::SecretStore;
use ed25519_dalek::{Signer, SigningKey};
use lp_model::bytes::{de_array, from_cbor, ser_array, to_cbor};
use lp_model::ids::Key32;
use lp_model::{CoreError, DeviceId, Result};
use rand::rngs::OsRng;
use rand::RngCore;
use serde::{Deserialize, Serialize};
use std::fmt;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// Secret-store name of the identity blob.
pub const IDENTITY_SECRET: &str = "lp.identity";

/// The device a stored identity (`IDENTITY_SECRET`'s value) belongs to, or `None` if the
/// value cannot be read.
pub fn stored_identity_device(blob: &[u8]) -> Option<DeviceId> {
    from_cbor::<StoredIdentity>(blob).ok().map(|s| s.device)
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct StoredIdentity {
    #[zeroize(skip)]
    device: DeviceId,
    #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
    sign_seed: [u8; 32],
    #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
    dh_secret: [u8; 32],
}

/// This device's long-term keys. Secret parts are wiped on drop and never printed.
pub struct DeviceIdentity {
    device: DeviceId,
    signing: SigningKey,
    dh_secret: Zeroizing<[u8; 32]>,
    dh_pub: [u8; 32],
}

impl DeviceIdentity {
    /// Fresh random keys for `device` (not stored).
    pub fn generate(device: DeviceId) -> Self {
        let mut seed = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(seed.as_mut());
        let mut dh = [0u8; 32];
        OsRng.fill_bytes(&mut dh);
        let id = Self::from_parts(device, &seed, dh);
        dh.zeroize();
        id
    }

    fn from_parts(device: DeviceId, sign_seed: &[u8; 32], dh_secret: [u8; 32]) -> Self {
        let signing = SigningKey::from_bytes(sign_seed);
        let sec = x25519_dalek::StaticSecret::from(dh_secret);
        let dh_pub = x25519_dalek::PublicKey::from(&sec).to_bytes();
        DeviceIdentity {
            device,
            signing,
            dh_secret: Zeroizing::new(sec.to_bytes()),
            dh_pub,
        }
    }

    /// Load the identity for `device` from `store`, creating and saving it on first use.
    /// If the store holds keys made for a different device id (for example the database
    /// was reset while the Keychain survived), new keys are made for `device`.
    pub fn load_or_create(store: &dyn SecretStore, device: DeviceId) -> Result<Self> {
        if let Some(blob) = store.get(IDENTITY_SECRET)? {
            let blob = Zeroizing::new(blob);
            let stored: StoredIdentity =
                from_cbor(&blob).map_err(|_| CoreError::Corrupt("stored identity".into()))?;
            if stored.device == device {
                return Ok(Self::from_parts(
                    device,
                    &stored.sign_seed,
                    stored.dh_secret,
                ));
            }
        }
        let id = Self::generate(device);
        let stored = StoredIdentity {
            device,
            sign_seed: id.signing.to_bytes(),
            dh_secret: *id.dh_secret,
        };
        let blob = Zeroizing::new(to_cbor(&stored)?);
        store.set(IDENTITY_SECRET, &blob)?;
        Ok(id)
    }

    /// This device's Noise key only (device id + X25519 secret), for a helper process that may
    /// open encrypted connections as this device but must not sign membership changes (the
    /// iPhone Share Extension sending to one of my devices, `docs/protocol-send.md`).
    pub fn export_noise_key(&self) -> Zeroizing<[u8; 32]> {
        Zeroizing::new(*self.dh_secret)
    }

    /// An identity for Noise only, from [`DeviceIdentity::export_noise_key`]. Its signing key is
    /// random and thrown away with it, so nothing it signs is accepted by any member.
    pub fn noise_only(device: DeviceId, dh_secret: &[u8; 32]) -> Self {
        let mut seed = Zeroizing::new([0u8; 32]);
        OsRng.fill_bytes(seed.as_mut());
        Self::from_parts(device, &seed, *dh_secret)
    }

    pub fn device(&self) -> DeviceId {
        self.device
    }
    /// Ed25519 public key.
    pub fn sign_pub(&self) -> Key32 {
        Key32(self.signing.verifying_key().to_bytes())
    }
    /// X25519 public (static) key used in Noise.
    pub fn dh_pub(&self) -> Key32 {
        Key32(self.dh_pub)
    }
    /// Ed25519 signature over `msg`.
    pub fn sign(&self, msg: &[u8]) -> [u8; 64] {
        self.signing.sign(msg).to_bytes()
    }
    /// X25519 private key bytes for the Noise handshake.
    pub(crate) fn dh_secret(&self) -> &[u8; 32] {
        &self.dh_secret
    }
}

impl fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceIdentity")
            .field("device", &self.device)
            .field("sign_pub", &self.sign_pub())
            .field("dh_pub", &self.dh_pub())
            .finish_non_exhaustive()
    }
}

/// Verify an Ed25519 signature (strict verification: rejects malleable/small-order forms).
pub fn verify_signature(sign_pub: &Key32, msg: &[u8], sig: &[u8]) -> bool {
    let Ok(vk) = ed25519_dalek::VerifyingKey::from_bytes(&sign_pub.0) else {
        return false;
    };
    let Ok(sig) = ed25519_dalek::Signature::from_slice(sig) else {
        return false;
    };
    vk.verify_strict(msg, &sig).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret_store::MemorySecretStore;

    // Case: load_or_create twice for device 1 from the same secret store, sign "hello", then load for device 2.
    // Expected: both loads give the same signing and DH public keys; the signature verifies for
    // "hello" but not "hellO"; Debug output does not contain the DH secret in hex; device 2 gets a
    // different signing key.
    #[test]
    fn identity_persists_and_signs() {
        let store = MemorySecretStore::new();
        let dev = DeviceId([1; 16]);
        let a = DeviceIdentity::load_or_create(&store, dev).unwrap();
        let b = DeviceIdentity::load_or_create(&store, dev).unwrap();
        assert_eq!(a.sign_pub(), b.sign_pub());
        assert_eq!(a.dh_pub(), b.dh_pub());
        let sig = a.sign(b"hello");
        assert!(verify_signature(&b.sign_pub(), b"hello", &sig));
        assert!(!verify_signature(&b.sign_pub(), b"hellO", &sig));
        assert!(!format!("{a:?}").contains(&lp_model::bytes::to_hex(a.dh_secret())));
        // A different device id gets new keys.
        let c = DeviceIdentity::load_or_create(&store, DeviceId([2; 16])).unwrap();
        assert_ne!(c.sign_pub(), a.sign_pub());
    }
}
