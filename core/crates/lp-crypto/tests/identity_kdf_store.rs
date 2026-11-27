//! Device identity, password stretching and the secret stores.

mod common;

use ciborium::Value;
use common::{dev_id, TempDir};
use lp_crypto::identity::{verify_signature, IDENTITY_SECRET};
use lp_crypto::kdf::{derive_verifier, MIN_PASSWORD_CHARS};
use lp_crypto::secret_store::validate_name;
use lp_crypto::{
    check_password_rules, DeviceIdentity, FileSecretStore, KdfParams, MemorySecretStore,
    SecretStore,
};
use lp_model::bytes::{from_cbor, from_hex, to_cbor, to_hex};
use lp_model::ids::Key32;
use lp_model::{CoreError, Result};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

// RFC 8032 §7.1 TEST 1 (Ed25519) and RFC 7748 §6.1 (X25519, Alice).
const ED_SEED: &str = "9d61b19deffd5a60ba844af492ec2cc44449c5697b326919703bac031cae7f60";
const ED_PUB: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const ED_SIG_EMPTY: &str = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";
const X_SECRET: &str = "77076d0a7318a57d3c16c17251b26645df4c2f87ebc0992ab177fba51db92c2a";
const X_PUB: &str = "8520f0098930a754748b7ddcb43ef75a0dbf3a0d26381af4eba4a98eaa9b4e6a";

fn stored_identity_blob(device: u8, sign_seed: [u8; 32], dh_secret: [u8; 32]) -> Vec<u8> {
    let v = Value::Map(vec![
        (Value::Text("device".into()), Value::Bytes(vec![device; 16])),
        (
            Value::Text("sign_seed".into()),
            Value::Bytes(sign_seed.to_vec()),
        ),
        (
            Value::Text("dh_secret".into()),
            Value::Bytes(dh_secret.to_vec()),
        ),
    ]);
    to_cbor(&v).unwrap()
}

fn rfc_blob(device: u8) -> Vec<u8> {
    stored_identity_blob(
        device,
        from_hex::<32>(ED_SEED).unwrap(),
        from_hex::<32>(X_SECRET).unwrap(),
    )
}

fn map_get<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_map()?
        .iter()
        .find(|(kk, _)| kk.as_text() == Some(k))
        .map(|(_, v)| v)
}

/// A store whose operations can be made to fail.
#[derive(Default)]
struct FlakyStore {
    inner: MemorySecretStore,
    fail_get: bool,
    fail_set: bool,
    sets: AtomicUsize,
}

impl SecretStore for FlakyStore {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>> {
        if self.fail_get {
            return Err(CoreError::Io("keychain locked".into()));
        }
        self.inner.get(name)
    }
    fn set(&self, name: &str, value: &[u8]) -> Result<()> {
        if self.fail_set {
            return Err(CoreError::Io("keychain full".into()));
        }
        self.sets.fetch_add(1, Ordering::SeqCst);
        self.inner.set(name, value)
    }
    fn delete(&self, name: &str) -> Result<()> {
        self.inner.delete(name)
    }
}

// ================================================================== identity

#[test]
fn stored_identity_loads_to_the_rfc_test_vector_keys() {
    // Case: the store holds the documented blob {device, sign_seed, dh_secret} with the RFC 8032
    // TEST 1 seed and the RFC 7748 private key.
    // Expected: sign_pub and dh_pub are the RFC public keys; signing the empty message gives
    // the RFC signature; nothing is rewritten in the store.
    let store = FlakyStore::default();
    store.inner.set(IDENTITY_SECRET, &rfc_blob(1)).unwrap();
    let id = DeviceIdentity::load_or_create(&store, dev_id(1)).unwrap();
    assert_eq!(id.device(), dev_id(1));
    assert_eq!(id.sign_pub().to_hex(), ED_PUB);
    assert_eq!(id.dh_pub().to_hex(), X_PUB);
    assert_eq!(to_hex(&id.sign(b"")), ED_SIG_EMPTY);
    assert_eq!(store.sets.load(Ordering::SeqCst), 0);
    assert_eq!(store.inner.get(IDENTITY_SECRET).unwrap(), Some(rfc_blob(1)));
}

#[test]
fn identity_secret_name_and_blob_layout() {
    // Case: load_or_create on an empty store.
    // Expected: one secret named "lp.identity": a CBOR map with exactly device (16 bytes, the
    // device id), sign_seed (32 bytes) and dh_secret (32 bytes).
    assert_eq!(IDENTITY_SECRET, "lp.identity");
    let store = MemorySecretStore::new();
    DeviceIdentity::load_or_create(&store, dev_id(7)).unwrap();
    let blob = store.get("lp.identity").unwrap().expect("identity stored");
    let v: Value = from_cbor(&blob).unwrap();
    let mut keys: Vec<&str> = v
        .as_map()
        .unwrap()
        .iter()
        .map(|(k, _)| k.as_text().unwrap())
        .collect();
    keys.sort_unstable();
    assert_eq!(keys, ["device", "dh_secret", "sign_seed"]);
    assert_eq!(map_get(&v, "device"), Some(&Value::Bytes(vec![7; 16])));
    assert_eq!(
        map_get(&v, "sign_seed").and_then(|b| b.as_bytes()).map(Vec::len),
        Some(32)
    );
    assert_eq!(
        map_get(&v, "dh_secret").and_then(|b| b.as_bytes()).map(Vec::len),
        Some(32)
    );
}

#[test]
fn identity_is_created_once_and_reloaded_unchanged() {
    // Case: load_or_create three times for the same device on one store.
    // Expected: the same keys each time; the store is written exactly once.
    let store = FlakyStore::default();
    let a = DeviceIdentity::load_or_create(&store, dev_id(1)).unwrap();
    let b = DeviceIdentity::load_or_create(&store, dev_id(1)).unwrap();
    let c = DeviceIdentity::load_or_create(&store, dev_id(1)).unwrap();
    assert_eq!(a.sign_pub(), b.sign_pub());
    assert_eq!(a.dh_pub(), b.dh_pub());
    assert_eq!(a.sign_pub(), c.sign_pub());
    assert_eq!(a.dh_pub(), c.dh_pub());
    assert_eq!(store.sets.load(Ordering::SeqCst), 1);
}

#[test]
fn identity_survives_reopening_a_file_store() {
    // Case: create the identity in a FileSecretStore, open the directory again ("relaunch").
    // Expected: the same public keys; a signature made before verifies with the reloaded key.
    let tmp = TempDir::new("identity");
    let first = {
        let store = FileSecretStore::open(tmp.path()).unwrap();
        DeviceIdentity::load_or_create(&store, dev_id(3)).unwrap()
    };
    let sig = first.sign(b"before relaunch");
    let store = FileSecretStore::open(tmp.path()).unwrap();
    let again = DeviceIdentity::load_or_create(&store, dev_id(3)).unwrap();
    assert_eq!(again.sign_pub(), first.sign_pub());
    assert_eq!(again.dh_pub(), first.dh_pub());
    assert!(verify_signature(&again.sign_pub(), b"before relaunch", &sig));
}

#[test]
fn stored_keys_of_another_device_are_replaced() {
    // Case: the store holds the RFC keys for device 1; the identity for device 2 is requested
    // (database reset while the Keychain survived); then device 1 is requested again.
    // Expected: device 2 gets new keys (not the RFC ones) and the blob now names device 2;
    // asking for device 1 afterwards makes new keys again (the old ones are gone).
    let store = MemorySecretStore::new();
    store.set(IDENTITY_SECRET, &rfc_blob(1)).unwrap();
    let two = DeviceIdentity::load_or_create(&store, dev_id(2)).unwrap();
    assert_eq!(two.device(), dev_id(2));
    assert_ne!(two.sign_pub().to_hex(), ED_PUB);
    assert_ne!(two.dh_pub().to_hex(), X_PUB);
    let v: Value = from_cbor(&store.get(IDENTITY_SECRET).unwrap().unwrap()).unwrap();
    assert_eq!(map_get(&v, "device"), Some(&Value::Bytes(vec![2; 16])));
    let two_again = DeviceIdentity::load_or_create(&store, dev_id(2)).unwrap();
    assert_eq!(two_again.sign_pub(), two.sign_pub());
    let one = DeviceIdentity::load_or_create(&store, dev_id(1)).unwrap();
    assert_ne!(one.sign_pub().to_hex(), ED_PUB);
    assert_ne!(one.sign_pub(), two.sign_pub());
}

#[test]
fn corrupt_stored_identity_is_an_error_and_is_not_overwritten() {
    // Case: the identity secret holds garbage, an empty value, a truncated blob, a blob with a
    // 31-byte seed, or a blob without dh_secret.
    // Expected: Corrupt("stored identity") each time, and the stored bytes stay as they were
    // (keys are never silently replaced).
    let full = rfc_blob(1);
    let short_seed = to_cbor(&Value::Map(vec![
        (Value::Text("device".into()), Value::Bytes(vec![1; 16])),
        (Value::Text("sign_seed".into()), Value::Bytes(vec![1; 31])),
        (Value::Text("dh_secret".into()), Value::Bytes(vec![1; 32])),
    ]))
    .unwrap();
    let no_dh = to_cbor(&Value::Map(vec![
        (Value::Text("device".into()), Value::Bytes(vec![1; 16])),
        (Value::Text("sign_seed".into()), Value::Bytes(vec![1; 32])),
    ]))
    .unwrap();
    let rows: [(&str, Vec<u8>); 5] = [
        ("garbage", b"not cbor at all".to_vec()),
        ("empty", Vec::new()),
        ("truncated", full[..full.len() - 5].to_vec()),
        ("31-byte seed", short_seed),
        ("missing dh_secret", no_dh),
    ];
    for (label, blob) in rows {
        let store = MemorySecretStore::new();
        store.set(IDENTITY_SECRET, &blob).unwrap();
        let err = DeviceIdentity::load_or_create(&store, dev_id(1)).unwrap_err();
        assert_eq!(err, CoreError::Corrupt("stored identity".into()), "{label}");
        assert_eq!(store.get(IDENTITY_SECRET).unwrap(), Some(blob), "{label}");
    }
}

#[test]
fn store_failures_are_reported_when_loading_or_saving_the_identity() {
    // Case: the store fails on get; the store fails on set (first launch).
    // Expected: the store's error is returned unchanged in both cases.
    let failing_get = FlakyStore {
        fail_get: true,
        ..Default::default()
    };
    assert_eq!(
        DeviceIdentity::load_or_create(&failing_get, dev_id(1)).unwrap_err(),
        CoreError::Io("keychain locked".into())
    );
    let failing_set = FlakyStore {
        fail_set: true,
        ..Default::default()
    };
    assert_eq!(
        DeviceIdentity::load_or_create(&failing_set, dev_id(1)).unwrap_err(),
        CoreError::Io("keychain full".into())
    );
    assert_eq!(failing_set.inner.get(IDENTITY_SECRET).unwrap(), None);
}

#[test]
fn generate_makes_distinct_keys_and_does_not_need_a_store() {
    // Case: generate() twice for the same device id.
    // Expected: both carry the device id; all four public keys differ.
    let a = DeviceIdentity::generate(dev_id(5));
    let b = DeviceIdentity::generate(dev_id(5));
    assert_eq!(a.device(), dev_id(5));
    assert_eq!(b.device(), dev_id(5));
    assert_ne!(a.sign_pub(), b.sign_pub());
    assert_ne!(a.dh_pub(), b.dh_pub());
    assert_ne!(a.sign_pub().0, a.dh_pub().0);
}

#[test]
fn signatures_are_deterministic_64_bytes_and_bound_to_message_and_key() {
    // Case: sign the same message twice, a different message, and with another key.
    // Expected: 64 bytes; identical for the same key and message; verification succeeds only
    // for the matching key and message.
    let a = DeviceIdentity::generate(dev_id(1));
    let b = DeviceIdentity::generate(dev_id(2));
    let s1 = a.sign(b"message");
    let s2 = a.sign(b"message");
    assert_eq!(s1.len(), 64);
    assert_eq!(s1, s2);
    assert_ne!(s1, a.sign(b"messagf"));
    assert!(verify_signature(&a.sign_pub(), b"message", &s1));
    assert!(!verify_signature(&a.sign_pub(), b"messagf", &s1));
    assert!(!verify_signature(&b.sign_pub(), b"message", &s1));
    assert!(!verify_signature(&a.sign_pub(), b"", &s1));
}

#[test]
fn verify_signature_accepts_the_rfc_vector_and_empty_and_large_messages() {
    // Case: the RFC 8032 TEST 1 signature of the empty message; a 1 MiB message signed here.
    // Expected: both verify.
    let pk = Key32::from_hex(ED_PUB).unwrap();
    let sig = from_hex::<64>(ED_SIG_EMPTY).unwrap();
    assert!(verify_signature(&pk, b"", &sig));
    let id = DeviceIdentity::generate(dev_id(1));
    let big = vec![0x5a; 1 << 20];
    assert!(verify_signature(&id.sign_pub(), &big, &id.sign(&big)));
}

#[test]
fn verify_signature_rejects_malformed_signatures_and_keys() {
    // Case: signatures of 0, 63 and 65 bytes; a signature with one flipped bit in R and in S;
    // an all-zero signature; a public key that is not a curve point; the all-zero (small
    // order) public key.
    // Expected: false for every row.
    let id = DeviceIdentity::generate(dev_id(1));
    let msg = b"hello";
    let good = id.sign(msg);
    assert!(verify_signature(&id.sign_pub(), msg, &good));
    let mut flip_r = good;
    flip_r[0] ^= 1;
    let mut flip_s = good;
    flip_s[40] ^= 1;
    let mut long = good.to_vec();
    long.push(0);
    let rows: [(&str, Vec<u8>); 6] = [
        ("empty signature", Vec::new()),
        ("63 bytes", good[..63].to_vec()),
        ("65 bytes", long),
        ("flipped bit in R", flip_r.to_vec()),
        ("flipped bit in S", flip_s.to_vec()),
        ("all zero", vec![0; 64]),
    ];
    for (label, sig) in rows {
        assert!(!verify_signature(&id.sign_pub(), msg, &sig), "{label}");
    }
    // y = 2 is not on the curve.
    let mut not_a_point = [0u8; 32];
    not_a_point[0] = 2;
    assert!(!verify_signature(&Key32(not_a_point), msg, &good));
    assert!(!verify_signature(&Key32([0; 32]), msg, &good));
    assert!(!verify_signature(&Key32([0xff; 32]), msg, &good));
}

#[test]
fn debug_output_shows_public_parts_only() {
    // Case: Debug of an identity loaded from the RFC blob (known secrets).
    // Expected: it names the device and the first 8 hex digits of both public keys, and
    // contains neither secret (full or first 8 hex digits).
    let store = MemorySecretStore::new();
    store.set(IDENTITY_SECRET, &rfc_blob(1)).unwrap();
    let id = DeviceIdentity::load_or_create(&store, dev_id(1)).unwrap();
    let dbg = format!("{id:?}");
    assert!(dbg.contains("DeviceId(01010101)"), "{dbg}");
    assert!(dbg.contains(&ED_PUB[..8]), "{dbg}");
    assert!(dbg.contains(&X_PUB[..8]), "{dbg}");
    for secret in [ED_SEED, X_SECRET] {
        assert!(!dbg.contains(secret), "{dbg}");
        assert!(!dbg.contains(&secret[..8]), "{dbg}");
    }
}

// ================================================================== KDF parameters

#[test]
fn kdf_parameter_sets() {
    // Case: the four named parameter sets.
    // Expected: DEFAULT 64 MiB / 8 / 1; MIN 19 MiB / 2 / 1; MAX 512 MiB / 16 / 8;
    // INSECURE_TEST 64 KiB / 1 / 1.
    assert_eq!(
        KdfParams::DEFAULT,
        KdfParams {
            m_kib: 65_536,
            t: 8,
            p: 1
        }
    );
    assert_eq!(
        KdfParams::MIN,
        KdfParams {
            m_kib: 19_456,
            t: 2,
            p: 1
        }
    );
    assert_eq!(
        KdfParams::MAX,
        KdfParams {
            m_kib: 524_288,
            t: 16,
            p: 8
        }
    );
    assert_eq!(
        KdfParams::INSECURE_TEST,
        KdfParams {
            m_kib: 64,
            t: 1,
            p: 1
        }
    );
}

#[test]
fn kdf_range_checks_table() {
    // Case: parameter sets at and around the floor and the ceiling.
    // Expected: (within_max, meets_min) per row.
    let k = |m_kib, t, p| KdfParams { m_kib, t, p };
    let rows = [
        ("DEFAULT", KdfParams::DEFAULT, true, true),
        ("MIN", KdfParams::MIN, true, true),
        ("MAX", KdfParams::MAX, true, true),
        ("INSECURE_TEST", KdfParams::INSECURE_TEST, true, false),
        ("memory one below floor", k(19_455, 2, 1), true, false),
        ("passes one below floor", k(19_456, 1, 1), true, false),
        ("lanes zero", k(19_456, 2, 0), false, false),
        ("passes zero", k(19_456, 0, 1), false, false),
        ("memory one above ceiling", k(524_289, 16, 8), false, true),
        ("passes one above ceiling", k(524_288, 17, 8), false, true),
        ("lanes one above ceiling", k(524_288, 16, 9), false, true),
        ("memory zero", k(0, 1, 1), true, false),
        ("everything at u32::MAX", k(u32::MAX, u32::MAX, u32::MAX), false, true),
    ];
    for (label, params, within, min) in rows {
        assert_eq!(params.within_max(), within, "within_max: {label}");
        assert_eq!(params.meets_min(), min, "meets_min: {label}");
    }
}

#[test]
fn kdf_params_wire_form() {
    // Case: INSECURE_TEST as CBOR.
    // Expected: a map with exactly m_kib, t and p; round trip.
    let v: Value = from_cbor(&to_cbor(&KdfParams::INSECURE_TEST).unwrap()).unwrap();
    assert_eq!(map_get(&v, "m_kib"), Some(&Value::from(64u8)));
    assert_eq!(map_get(&v, "t"), Some(&Value::from(1u8)));
    assert_eq!(map_get(&v, "p"), Some(&Value::from(1u8)));
    assert_eq!(v.as_map().unwrap().len(), 3);
    assert_eq!(
        from_cbor::<KdfParams>(&to_cbor(&KdfParams::MAX).unwrap()),
        Ok(KdfParams::MAX)
    );
}

// ================================================================== derive_verifier

const TEST: KdfParams = KdfParams::INSECURE_TEST;

#[test]
fn verifier_is_32_bytes_and_deterministic() {
    // Case: the same password, salt and parameters twice.
    // Expected: identical 32-byte outputs, not all zero.
    let a = derive_verifier("correct horse battery", &[7; 16], TEST).unwrap();
    let b = derive_verifier("correct horse battery", &[7; 16], TEST).unwrap();
    assert_eq!(a.len(), 32);
    assert_eq!(*a, *b);
    assert_ne!(*a, [0u8; 32]);
}

#[test]
fn verifier_changes_with_every_input() {
    // Case: change one input at a time: password case, a trailing space, one salt byte,
    // memory, passes, lanes.
    // Expected: each output differs from the base and from each other.
    let base = derive_verifier("correct horse battery", &[7; 16], TEST).unwrap();
    let mut salt = [7u8; 16];
    salt[15] = 8;
    let variants = [
        derive_verifier("Correct horse battery", &[7; 16], TEST).unwrap(),
        derive_verifier("correct horse battery ", &[7; 16], TEST).unwrap(),
        derive_verifier("correct horse battery", &salt, TEST).unwrap(),
        derive_verifier("correct horse battery", &[7; 16], KdfParams { m_kib: 128, ..TEST })
            .unwrap(),
        derive_verifier("correct horse battery", &[7; 16], KdfParams { t: 2, ..TEST }).unwrap(),
        derive_verifier("correct horse battery", &[7; 16], KdfParams { p: 2, ..TEST }).unwrap(),
    ];
    let mut all: Vec<[u8; 32]> = variants.iter().map(|v| **v).collect();
    all.push(*base);
    let distinct: std::collections::HashSet<[u8; 32]> = all.iter().copied().collect();
    assert_eq!(distinct.len(), 7);
}

#[test]
fn verifier_accepts_empty_long_and_unicode_passwords() {
    // Case: an empty password, a 10 000-character one, and CJK / emoji passwords
    // (the length rule is checked separately by check_password_rules).
    // Expected: each derives a verifier; all differ.
    let outs = [
        derive_verifier("", &[1; 16], TEST).unwrap(),
        derive_verifier(&"p".repeat(10_000), &[1; 16], TEST).unwrap(),
        derive_verifier("密码密码密码密码密码", &[1; 16], TEST).unwrap(),
        derive_verifier("🔑🔑🔑🔑🔑🔑🔑🔑🔑🔑", &[1; 16], TEST).unwrap(),
    ];
    let distinct: std::collections::HashSet<[u8; 32]> = outs.iter().map(|v| **v).collect();
    assert_eq!(distinct.len(), 4);
}

#[test]
fn verifier_uses_the_password_bytes_as_typed_without_unicode_normalisation() {
    // Case: "é" as one code point (U+00E9) and as "e" + combining accent (U+0065 U+0301).
    // Expected: (characterization) different verifiers — the password is hashed byte for byte,
    // so two devices must produce the same code points for the same password.
    let composed = derive_verifier("caf\u{e9} password", &[1; 16], TEST).unwrap();
    let decomposed = derive_verifier("cafe\u{301} password", &[1; 16], TEST).unwrap();
    assert_ne!(*composed, *decomposed);
}

#[test]
fn verifier_refuses_parameters_outside_the_accepted_range() {
    // Case: memory, passes or lanes above the ceiling; zero passes; zero lanes.
    // Expected: Invalid("KDF parameters out of range") for each, at once (no hashing).
    let k = |m_kib, t, p| KdfParams { m_kib, t, p };
    for (label, params) in [
        ("memory above ceiling", k(524_289, 1, 1)),
        ("passes above ceiling", k(64, 17, 1)),
        ("lanes above ceiling", k(64, 1, 9)),
        ("zero passes", k(64, 0, 1)),
        ("zero lanes", k(64, 1, 0)),
        ("1 TiB of memory", k(1 << 30, 1, 1)),
    ] {
        assert_eq!(
            derive_verifier("x", &[0; 16], params).map(|v| *v),
            Err(CoreError::Invalid("KDF parameters out of range".into())),
            "{label}"
        );
    }
}

#[test]
fn verifier_memory_floor_of_argon2_is_8_kib_per_lane() {
    // Case: 7 KiB with 1 lane (below Argon2's own minimum), 8 KiB with 1 lane, 15 KiB with
    // 2 lanes, 0 KiB.
    // Expected: 8 KiB works; the others fail with a Crypto error (rejected by Argon2 itself).
    let k = |m_kib, p| KdfParams { m_kib, t: 1, p };
    assert_eq!(derive_verifier("x", &[0; 16], k(8, 1)).map(|v| v.len()), Ok(32));
    for (label, params) in [("7 KiB", k(7, 1)), ("15 KiB, 2 lanes", k(15, 2)), ("0 KiB", k(0, 1))] {
        let r = derive_verifier("x", &[0; 16], params).map(|v| *v);
        assert!(matches!(r, Err(CoreError::Crypto(_))), "{label}: {r:?}");
    }
}

// ================================================================== password rules

#[test]
fn password_rule_is_at_least_ten_characters() {
    // Case: passwords of 0, 1, 9, 10, 11 and 1 000 characters.
    // Expected: fewer than 10 → Invalid("password must have at least 10 characters");
    // 10 or more → Ok.
    assert_eq!(MIN_PASSWORD_CHARS, 10);
    let too_short = Err(CoreError::Invalid(
        "password must have at least 10 characters".into(),
    ));
    for n in [0usize, 1, 9] {
        assert_eq!(check_password_rules(&"a".repeat(n)), too_short, "{n} chars");
    }
    for n in [10usize, 11, 1000] {
        assert_eq!(check_password_rules(&"a".repeat(n)), Ok(()), "{n} chars");
    }
}

#[test]
fn password_length_counts_characters_not_bytes() {
    // Case: 9 and 10 CJK characters (27 / 30 bytes); 9 and 10 emoji (36 / 40 bytes);
    // 4 emoji (16 bytes, more than 10 bytes but only 4 characters).
    // Expected: 9 → too short; 10 → Ok; 4 emoji → too short.
    let too_short = Err(CoreError::Invalid(
        "password must have at least 10 characters".into(),
    ));
    assert_eq!(check_password_rules(&"密".repeat(9)), too_short);
    assert_eq!(check_password_rules(&"密".repeat(10)), Ok(()));
    assert_eq!(check_password_rules(&"🔑".repeat(9)), too_short);
    assert_eq!(check_password_rules(&"🔑".repeat(10)), Ok(()));
    assert_eq!(check_password_rules(&"🔑".repeat(4)), too_short);
}

#[test]
fn password_rule_only_checks_length() {
    // Case: ten spaces; ten identical digits; " 12345678 " (digits wrapped in spaces).
    // Expected: (characterization) all three accepted (Ok(())) — the only rule is the length; whitespace is
    // neither trimmed nor refused.
    assert_eq!(check_password_rules("          "), Ok(()));
    assert_eq!(check_password_rules("0000000000"), Ok(()));
    assert_eq!(check_password_rules(" 12345678 "), Ok(()));
}

// ================================================================== secret names

#[test]
fn secret_name_rules_table() {
    // Case: names at and around every rule (non-empty, at most 128 bytes, no leading dot,
    // only ASCII letters, digits, '.', '_', '-').
    // Expected: Ok or Invalid("bad secret name") per row.
    let n128 = "a".repeat(128);
    let n129 = "a".repeat(129);
    let rows: Vec<(&str, bool)> = vec![
        ("lp.identity", true),
        ("lp.group.config", true),
        ("a", true),
        ("A-Z_0.9", true),
        ("a..b", true),
        ("trailing.", true),
        ("-leading-dash", true),
        (&n128, true),
        (&n129, false),
        ("", false),
        (".hidden", false),
        ("..", false),
        ("../etc", false),
        ("a/b", false),
        ("a\\b", false),
        ("a b", false),
        ("a\tb", false),
        ("a\0b", false),
        ("a:b", false),
        ("a*b", false),
        ("名前", false),
        ("café", false),
        ("a\n", false),
    ];
    for (name, ok) in rows {
        let want = if ok {
            Ok(())
        } else {
            Err(CoreError::Invalid("bad secret name".into()))
        };
        assert_eq!(validate_name(name), want, "{name:?}");
    }
}

// ================================================================== secret stores (both implementations)

fn with_both_stores(test: impl Fn(&dyn SecretStore, &str)) {
    test(&MemorySecretStore::new(), "memory");
    let tmp = TempDir::new("store");
    test(&FileSecretStore::open(tmp.path()).unwrap(), "file");
}

#[test]
fn missing_secret_reads_as_none() {
    // Case: get on a fresh store.
    // Expected: Ok(None).
    with_both_stores(|s, kind| {
        assert_eq!(s.get("nothing.here"), Ok(None), "{kind}");
    });
}

#[test]
fn set_then_get_returns_the_value_including_empty_and_binary_values() {
    // Case: an empty value, a value with NUL and 0xff bytes, and a 1 MiB value.
    // Expected: each reads back exactly; an empty value is Some(empty), not None.
    with_both_stores(|s, kind| {
        s.set("empty", b"").unwrap();
        assert_eq!(s.get("empty"), Ok(Some(Vec::new())), "{kind}");
        let binary = vec![0u8, 255, 0, 10, 13, 0];
        s.set("binary", &binary).unwrap();
        assert_eq!(s.get("binary"), Ok(Some(binary)), "{kind}");
        let big: Vec<u8> = (0..(1 << 20)).map(|i| (i % 251) as u8).collect();
        s.set("big", &big).unwrap();
        assert_eq!(s.get("big"), Ok(Some(big)), "{kind}");
    });
}

#[test]
fn overwrite_replaces_the_value_also_with_a_shorter_one() {
    // Case: set a long value, then a short one, then an empty one under the same name.
    // Expected: each get returns exactly the latest value (no leftover bytes).
    with_both_stores(|s, kind| {
        s.set("k", b"a long first value").unwrap();
        s.set("k", b"short").unwrap();
        assert_eq!(s.get("k"), Ok(Some(b"short".to_vec())), "{kind}");
        s.set("k", b"").unwrap();
        assert_eq!(s.get("k"), Ok(Some(Vec::new())), "{kind}");
    });
}

#[test]
fn delete_removes_only_the_named_secret_and_is_idempotent() {
    // Case: two secrets; delete one twice; delete a name that never existed.
    // Expected: all deletes Ok; the deleted one reads None; the other is untouched; setting
    // the deleted name again works.
    with_both_stores(|s, kind| {
        s.set("one", b"1").unwrap();
        s.set("two", b"2").unwrap();
        assert_eq!(s.delete("one"), Ok(()), "{kind}");
        assert_eq!(s.delete("one"), Ok(()), "{kind}");
        assert_eq!(s.delete("never"), Ok(()), "{kind}");
        assert_eq!(s.get("one"), Ok(None), "{kind}");
        assert_eq!(s.get("two"), Ok(Some(b"2".to_vec())), "{kind}");
        s.set("one", b"again").unwrap();
        assert_eq!(s.get("one"), Ok(Some(b"again".to_vec())), "{kind}");
    });
}

#[test]
fn names_are_exact() {
    // Case: secrets "key", "key.2" and "key_2".
    // Expected: three independent values; a similar name that was never set reads None.
    with_both_stores(|s, kind| {
        s.set("key", b"plain").unwrap();
        s.set("key.2", b"dotted").unwrap();
        s.set("key_2", b"underscore").unwrap();
        assert_eq!(s.get("key"), Ok(Some(b"plain".to_vec())), "{kind}");
        assert_eq!(s.get("key.2"), Ok(Some(b"dotted".to_vec())), "{kind}");
        assert_eq!(s.get("key_2"), Ok(Some(b"underscore".to_vec())), "{kind}");
        assert_eq!(s.get("key-2"), Ok(None), "{kind}");
        assert_eq!(s.get("ke"), Ok(None), "{kind}");
    });
}

#[test]
fn memory_store_names_are_case_sensitive() {
    // Case: "key" and "KEY" in the in-memory store.
    // Expected: two independent values. (The file store follows the volume: on a
    // case-insensitive volume such as the default macOS one, both names are the same file —
    // the product only uses lower-case names.)
    let s = MemorySecretStore::new();
    s.set("key", b"lower").unwrap();
    s.set("KEY", b"upper").unwrap();
    assert_eq!(s.get("key"), Ok(Some(b"lower".to_vec())));
    assert_eq!(s.get("KEY"), Ok(Some(b"upper".to_vec())));
}

#[test]
fn every_operation_refuses_a_bad_name() {
    // Case: get, set and delete with an empty name, a path traversal and a slash.
    // Expected: Invalid("bad secret name") for all nine calls; nothing is stored.
    let bad = Err(CoreError::Invalid("bad secret name".into()));
    with_both_stores(|s, kind| {
        for name in ["", "../escape", "a/b"] {
            assert_eq!(s.get(name), bad.clone().map(|()| None), "{kind} get {name:?}");
            assert_eq!(s.set(name, b"x"), bad, "{kind} set {name:?}");
            assert_eq!(s.delete(name), bad, "{kind} delete {name:?}");
        }
    });
}

#[test]
fn stores_can_be_used_from_many_threads() {
    // Case: 8 threads each write and read back 50 of their own secrets, sharing one store.
    // Expected: every thread reads its own values; afterwards all 400 secrets are present.
    let tmp = TempDir::new("threads");
    let stores: [(Arc<dyn SecretStore>, &str); 2] = [
        (Arc::new(MemorySecretStore::new()), "memory"),
        (Arc::new(FileSecretStore::open(tmp.path()).unwrap()), "file"),
    ];
    for (store, kind) in stores {
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let s = store.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        let name = format!("t{t}.k{i}");
                        let value = format!("v{t}-{i}").into_bytes();
                        s.set(&name, &value).unwrap();
                        assert_eq!(s.get(&name).unwrap(), Some(value));
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        for t in 0..8 {
            for i in 0..50 {
                assert_eq!(
                    store.get(&format!("t{t}.k{i}")).unwrap(),
                    Some(format!("v{t}-{i}").into_bytes()),
                    "{kind}"
                );
            }
        }
    }
}

// ================================================================== FileSecretStore only

#[test]
fn file_store_creates_missing_parent_directories() {
    // Case: open a store three levels below a directory that does not exist yet.
    // Expected: the directories are created and the store works.
    let tmp = TempDir::new("nested");
    let dir = tmp.path().join("a").join("b").join("c");
    let s = FileSecretStore::open(&dir).unwrap();
    s.set("k", b"v").unwrap();
    assert!(dir.is_dir());
    assert_eq!(std::fs::read(dir.join("k")).unwrap(), b"v");
}

#[test]
fn file_store_writes_one_file_per_secret_and_leaves_no_temporary_files() {
    // Case: set two secrets (one of them twice) and delete one.
    // Expected: the directory holds exactly the remaining secret's file with its bytes.
    let tmp = TempDir::new("files");
    let s = FileSecretStore::open(tmp.path()).unwrap();
    s.set("keep", b"first").unwrap();
    s.set("keep", b"second").unwrap();
    s.set("drop", b"x").unwrap();
    s.delete("drop").unwrap();
    let mut names: Vec<String> = std::fs::read_dir(tmp.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["keep"]);
    assert_eq!(std::fs::read(tmp.path().join("keep")).unwrap(), b"second");
}

#[cfg(unix)]
#[test]
fn file_store_tightens_permissions_of_an_existing_directory_and_of_overwritten_files() {
    // Case: the directory exists with mode 0755 and holds a secret file with mode 0644 and a
    // stale temporary file with mode 0644; the store is opened and the secret overwritten.
    // Expected: directory 0700; the secret file 0600 with the new content.
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("perms");
    std::fs::create_dir_all(tmp.path()).unwrap();
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    for name in ["k", ".k.tmp"] {
        let p = tmp.path().join(name);
        std::fs::write(&p, b"old").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    let s = FileSecretStore::open(tmp.path()).unwrap();
    assert_eq!(mode(tmp.path()), 0o700);
    assert_eq!(s.get("k"), Ok(Some(b"old".to_vec())));
    s.set("k", b"new").unwrap();
    assert_eq!(mode(&tmp.path().join("k")), 0o600);
    assert_eq!(s.get("k"), Ok(Some(b"new".to_vec())));
    assert!(!tmp.path().join(".k.tmp").exists());
}

#[test]
fn file_store_open_fails_when_the_path_is_a_file() {
    // Case: open a store at a path that is a regular file.
    // Expected: CoreError::Io.
    let tmp = TempDir::new("notadir");
    std::fs::create_dir_all(tmp.path()).unwrap();
    let file = tmp.path().join("plain-file");
    std::fs::write(&file, b"x").unwrap();
    let r = FileSecretStore::open(&file);
    assert!(matches!(r.as_ref().err(), Some(CoreError::Io(_))), "{:?}", r.err());
}

#[test]
fn file_store_reports_io_errors_when_its_directory_disappears() {
    // Case: the store's directory is deleted after opening.
    // Expected: get reads None (nothing there), delete is Ok, set fails with CoreError::Io.
    let tmp = TempDir::new("vanish");
    let s = FileSecretStore::open(tmp.path()).unwrap();
    s.set("k", b"v").unwrap();
    std::fs::remove_dir_all(tmp.path()).unwrap();
    assert_eq!(s.get("k"), Ok(None));
    assert_eq!(s.delete("k"), Ok(()));
    assert!(matches!(s.set("k", b"v"), Err(CoreError::Io(_))));
}

#[test]
fn file_store_reports_an_io_error_when_a_secret_is_not_a_readable_file() {
    // Case: a directory sits where the secret file should be.
    // Expected: get, set and delete each fail with CoreError::Io (not None, not a panic).
    let tmp = TempDir::new("isdir");
    let s = FileSecretStore::open(tmp.path()).unwrap();
    std::fs::create_dir(tmp.path().join("k")).unwrap();
    std::fs::write(tmp.path().join("k").join("inner"), b"x").unwrap();
    assert!(matches!(s.get("k"), Err(CoreError::Io(_))), "{:?}", s.get("k"));
    assert!(matches!(s.set("k", b"v"), Err(CoreError::Io(_))));
    assert!(matches!(s.delete("k"), Err(CoreError::Io(_))));
}

#[cfg(unix)]
#[test]
fn file_store_reports_an_io_error_for_an_unreadable_secret() {
    // Case: the secret file's permissions are changed to 000.
    // Expected: get fails with CoreError::Io. (Skipped when running as root, which can read
    // any file.)
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new("unreadable");
    let s = FileSecretStore::open(tmp.path()).unwrap();
    s.set("k", b"v").unwrap();
    let p = tmp.path().join("k");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read(&p).is_ok() {
        eprintln!("running as root; skipping");
        return;
    }
    assert!(matches!(s.get("k"), Err(CoreError::Io(_))), "{:?}", s.get("k"));
}

#[test]
fn two_file_stores_on_one_directory_share_their_secrets() {
    // Case: two store instances opened on the same directory.
    // Expected: a value set through one is read, overwritten and deleted through the other.
    let tmp = TempDir::new("shared");
    let a = FileSecretStore::open(tmp.path()).unwrap();
    let b = FileSecretStore::open(tmp.path()).unwrap();
    a.set("k", b"from a").unwrap();
    assert_eq!(b.get("k"), Ok(Some(b"from a".to_vec())));
    b.set("k", b"from b").unwrap();
    assert_eq!(a.get("k"), Ok(Some(b"from b".to_vec())));
    b.delete("k").unwrap();
    assert_eq!(a.get("k"), Ok(None));
}

#[test]
fn memory_stores_are_independent() {
    // Case: two MemorySecretStore instances.
    // Expected: a secret set in one is not visible in the other.
    let a = MemorySecretStore::new();
    let b = MemorySecretStore::default();
    a.set("k", b"v").unwrap();
    assert_eq!(b.get("k"), Ok(None));
    assert_eq!(a.get("k"), Ok(Some(b"v".to_vec())));
}
