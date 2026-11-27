//! Group configuration, group creation, password change, discovery tags and the
//! `GroupAuthority` implementation.

mod common;

use ciborium::Value;
use common::{add_op, dev, dev_id, genesis, h, remove_op, rename_op};
use lp_crypto::group::{GROUP_CONFIG_SECRET, GROUP_PASSWORD_SECRET};
use lp_crypto::kdf::derive_verifier;
use lp_crypto::membership::{self, sign_entry, signature_valid};
use lp_crypto::{
    day_number, discovery_tag, tag_matches, DeviceIdentity, GroupConfig, GroupManager, KdfParams,
    MemorySecretStore, SecretStore,
};
use lp_model::bytes::{from_cbor, to_cbor, to_hex};
use lp_model::{CoreError, DeviceKind, GroupAuthority, MemberOp, Visibility};
use std::sync::Arc;

const PW: &str = "correct horse battery";
const TEST: KdfParams = KdfParams::INSECURE_TEST;

/// A manager for device `n` plus direct access to its secret store.
fn manager(n: u8) -> (GroupManager, Arc<MemorySecretStore>) {
    let store = Arc::new(MemorySecretStore::new());
    let id = Arc::new(DeviceIdentity::load_or_create(store.as_ref(), dev_id(n)).unwrap());
    let dyn_store: Arc<dyn SecretStore> = store.clone();
    (GroupManager::new(dyn_store, id), store)
}

fn create(m: &GroupManager) -> (GroupConfig, lp_model::MemberEntry) {
    m.create_group_with_params(PW, "Studio Mac", DeviceKind::Mac, h(1000), TEST)
        .unwrap()
}

fn config(group: u8, epoch: u32) -> GroupConfig {
    GroupConfig {
        group_id: [group; 16],
        epoch,
        salt: [3; 16],
        kdf: TEST,
        password_verifier: [4; 32],
        group_secret: [5; 32],
        auto: false,
    }
}

fn corrupt_config() -> CoreError {
    CoreError::Corrupt("group configuration".into())
}

fn map_get<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_map()?
        .iter()
        .find(|(kk, _)| kk.as_text() == Some(k))
        .map(|(_, v)| v)
}

// ================================================================== GroupConfig

#[test]
fn secret_names() {
    // Case: the names under which group secrets are stored.
    // Expected: "lp.group.config" and "lp.group.password".
    assert_eq!(GROUP_CONFIG_SECRET, "lp.group.config");
    assert_eq!(GROUP_PASSWORD_SECRET, "lp.group.password");
}

#[test]
fn new_config_derives_the_verifier_from_password_and_fresh_salt() {
    // Case: GroupConfig::new(group id 9…, epoch 3, PW, test parameters).
    // Expected: id, epoch and parameters as given; verifier = Argon2id(PW, salt, parameters);
    // salt and group secret are not all-zero.
    let c = GroupConfig::new([9; 16], 3, PW, TEST).unwrap();
    assert_eq!(c.group_id, [9; 16]);
    assert_eq!(c.epoch, 3);
    assert_eq!(c.kdf, TEST);
    assert_eq!(
        c.password_verifier,
        *derive_verifier(PW, &c.salt, TEST).unwrap()
    );
    assert_ne!(c.salt, [0; 16]);
    assert_ne!(c.group_secret, [0; 32]);
}

#[test]
fn every_new_config_has_its_own_salt_and_group_secret() {
    // Case: two configurations made from the same inputs.
    // Expected: different salt, verifier and group secret.
    let a = GroupConfig::new([9; 16], 1, PW, TEST).unwrap();
    let b = GroupConfig::new([9; 16], 1, PW, TEST).unwrap();
    assert_ne!(a.salt, b.salt);
    assert_ne!(a.password_verifier, b.password_verifier);
    assert_ne!(a.group_secret, b.group_secret);
    assert_ne!(a, b);
}

#[test]
fn new_config_refuses_out_of_range_parameters() {
    // Case: parameters above the ceiling a joiner accepts.
    // Expected: Invalid("KDF parameters out of range").
    let too_big = KdfParams {
        m_kib: 1 << 30,
        t: 1,
        p: 1,
    };
    assert_eq!(
        GroupConfig::new([9; 16], 1, PW, too_big).unwrap_err(),
        CoreError::Invalid("KDF parameters out of range".into())
    );
}

#[test]
fn config_wire_form_and_round_trip() {
    // Case: a configuration with known bytes, encoded with to_bytes.
    // Expected: a CBOR map with exactly group_id (16 B), epoch, salt (16 B), kdf {m_kib, t, p},
    // password_verifier (32 B), group_secret (32 B); from_bytes gives the same configuration.
    let c = config(1, 7);
    let bytes = c.to_bytes().unwrap();
    let v: Value = from_cbor(&bytes).unwrap();
    let mut keys: Vec<&str> = v
        .as_map()
        .unwrap()
        .iter()
        .map(|(k, _)| k.as_text().unwrap())
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "epoch",
            "group_id",
            "group_secret",
            "kdf",
            "password_verifier",
            "salt"
        ]
    );
    assert_eq!(map_get(&v, "group_id"), Some(&Value::Bytes(vec![1; 16])));
    assert_eq!(map_get(&v, "epoch"), Some(&Value::from(7u8)));
    assert_eq!(map_get(&v, "salt"), Some(&Value::Bytes(vec![3; 16])));
    assert_eq!(
        map_get(&v, "password_verifier"),
        Some(&Value::Bytes(vec![4; 32]))
    );
    assert_eq!(
        map_get(&v, "group_secret"),
        Some(&Value::Bytes(vec![5; 32]))
    );
    assert_eq!(
        map_get(map_get(&v, "kdf").unwrap(), "m_kib"),
        Some(&Value::from(64u8))
    );
    assert_eq!(GroupConfig::from_bytes(&bytes), Ok(c));
}

#[test]
fn from_bytes_rejects_damaged_configurations() {
    // Case: empty input, garbage, a truncated blob, a blob without group_secret, one with a
    // 31-byte verifier, one with a negative epoch.
    // Expected: Corrupt("group configuration") for each.
    let good = config(1, 7).to_bytes().unwrap().to_vec();
    let v: Value = from_cbor(&good).unwrap();
    let edit = |key: &str, new: Option<Value>| -> Vec<u8> {
        let mut m: Vec<(Value, Value)> = v
            .as_map()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.as_text() != Some(key))
            .cloned()
            .collect();
        if let Some(n) = new {
            m.push((Value::Text(key.into()), n));
        }
        to_cbor(&Value::Map(m)).unwrap()
    };
    let rows: [(&str, Vec<u8>); 6] = [
        ("empty", Vec::new()),
        ("garbage", b"garbage".to_vec()),
        ("truncated", good[..good.len() - 1].to_vec()),
        ("missing group_secret", edit("group_secret", None)),
        (
            "31-byte verifier",
            edit("password_verifier", Some(Value::Bytes(vec![4; 31]))),
        ),
        ("negative epoch", edit("epoch", Some(Value::from(-1i8)))),
    ];
    for (label, bytes) in rows {
        assert_eq!(
            GroupConfig::from_bytes(&bytes),
            Err(corrupt_config()),
            "{label}"
        );
    }
}

#[test]
fn config_debug_shows_id_epoch_and_parameters_but_no_secret() {
    // Case: Debug of a configuration with known bytes.
    // Expected: contains the group id in hex and the epoch; contains neither the verifier,
    // the group secret nor the salt.
    let c = config(0xab, 7);
    let dbg = format!("{c:?}");
    assert!(dbg.contains(&"ab".repeat(16)), "{dbg}");
    assert!(dbg.contains("epoch: 7"), "{dbg}");
    assert!(dbg.contains("m_kib: 64"), "{dbg}");
    for secret in [to_hex(&[4; 32]), to_hex(&[5; 32]), to_hex(&[3; 16])] {
        assert!(!dbg.contains(&secret), "{dbg}");
    }
    assert!(!dbg.contains("[4, 4") && !dbg.contains("[5, 5"), "{dbg}");
}

// ================================================================== discovery tags

#[test]
fn day_number_is_whole_utc_days_since_1970() {
    // Case: timestamps at and around day boundaries.
    // Expected: 0 ms → 0; 86 399 999 ms → 0; 86 400 000 ms → 1; 2026-11-27 00:00 UTC
    // (1 795 737 600 000 ms) → 20 784; u64::MAX → 213 503 982 334.
    assert_eq!(day_number(0), 0);
    assert_eq!(day_number(86_399_999), 0);
    assert_eq!(day_number(86_400_000), 1);
    assert_eq!(day_number(86_400_001), 1);
    assert_eq!(day_number(1_795_737_600_000), 20_784);
    assert_eq!(day_number(1_795_737_599_999), 20_783);
    assert_eq!(day_number(u64::MAX), 213_503_982_334);
}

#[test]
fn discovery_tag_known_answers() {
    // Case: tag = hex(HMAC-SHA-256(secret, "tag" || day as u64 big-endian)[0..8]) computed
    // independently for five (secret, day) pairs.
    // Expected: the 16 lower-case hex digits in each row.
    let counting: [u8; 32] = std::array::from_fn(|i| i as u8);
    let rows: [([u8; 32], u64, &str); 5] = [
        ([5; 32], 20_000, "71f4ea9d7711e297"),
        ([5; 32], 0, "4c56d47098d399dd"),
        ([5; 32], u64::MAX, "a3f4a1759a93ee8a"),
        (counting, 20_419, "d7f6f78933028b11"),
        ([0; 32], 1, "b0dd305246e84deb"),
    ];
    for (secret, day, want) in rows {
        assert_eq!(discovery_tag(&secret, day), want, "day {day}");
    }
}

#[test]
fn config_tag_methods_use_the_group_secret() {
    // Case: a configuration whose group secret is 05×32.
    // Expected: its tag for day 20 000 is the known answer and matches on that day.
    let c = config(1, 1);
    assert_eq!(c.discovery_tag(20_000), "71f4ea9d7711e297");
    assert!(c.tag_matches("71f4ea9d7711e297", 20_000));
    assert!(!c.tag_matches("71f4ea9d7711e297", 20_002));
}

#[test]
fn tag_matches_accepts_yesterday_today_and_tomorrow_only() {
    // Case: the tag of day 20 000 checked on days 19 997 … 20 003.
    // Expected: true on 19 999, 20 000 and 20 001; false on the others.
    let secret = [5u8; 32];
    let tag = discovery_tag(&secret, 20_000);
    for (today, want) in [
        (19_997u64, false),
        (19_998, false),
        (19_999, true),
        (20_000, true),
        (20_001, true),
        (20_002, false),
        (20_003, false),
    ] {
        assert_eq!(tag_matches(&secret, &tag, today), want, "today = {today}");
    }
}

#[test]
fn tag_matches_at_the_ends_of_the_day_range() {
    // Case: today = 0 (there is no yesterday) and today = u64::MAX (no tomorrow).
    // Expected: day 0 accepts the tags of days 0 and 1, not 2; the last day accepts the tags
    // of the last two days, not of day 0.
    let secret = [5u8; 32];
    assert!(tag_matches(&secret, &discovery_tag(&secret, 0), 0));
    assert!(tag_matches(&secret, &discovery_tag(&secret, 1), 0));
    assert!(!tag_matches(&secret, &discovery_tag(&secret, 2), 0));
    assert!(tag_matches(
        &secret,
        &discovery_tag(&secret, u64::MAX),
        u64::MAX
    ));
    assert!(tag_matches(
        &secret,
        &discovery_tag(&secret, u64::MAX - 1),
        u64::MAX
    ));
    assert!(!tag_matches(&secret, &discovery_tag(&secret, 0), u64::MAX));
}

#[test]
fn tag_matches_rejects_malformed_and_foreign_tags() {
    // Case: upper / mixed case of a valid tag; the tag of another group; 15 and 17 digits;
    // empty; non-hex; padded with spaces; the right tag with one digit changed.
    // Expected: letter case does not matter; everything else is false.
    let secret = [5u8; 32];
    assert!(tag_matches(&secret, "71F4EA9D7711E297", 20_000));
    assert!(tag_matches(&secret, "71f4EA9d7711e297", 20_000));
    for (label, tag) in [
        ("another group's tag", discovery_tag(&[6; 32], 20_000)),
        ("15 digits", "71f4ea9d7711e29".to_string()),
        ("17 digits", "71f4ea9d7711e2970".to_string()),
        ("empty", String::new()),
        ("non-hex", "zzzzzzzzzzzzzzzz".to_string()),
        ("leading space", " 71f4ea9d7711e297".to_string()),
        ("trailing newline", "71f4ea9d7711e297\n".to_string()),
        ("one digit changed", "71f4ea9d7711e296".to_string()),
        ("0x prefix", "0x71f4ea9d7711e2".to_string()),
    ] {
        assert!(!tag_matches(&secret, &tag, 20_000), "{label}");
    }
}

// ================================================================== GroupManager without a group

#[test]
fn manager_without_a_group() {
    // Case: a fresh manager.
    // Expected: no configuration, no password, no tag, no tag matches, nothing to share;
    // password change and applying a configuration fail with NoGroup; clear_group is a no-op.
    let (m, _store) = manager(1);
    assert_eq!(m.device(), dev_id(1));
    assert_eq!(m.identity().device(), dev_id(1));
    assert_eq!(m.config(), Ok(None));
    assert_eq!(m.stored_password().map(|p| p.is_none()), Ok(true));
    assert_eq!(m.discovery_tag(20_000), Ok(None));
    assert_eq!(m.tag_matches("71f4ea9d7711e297", 20_000), Ok(false));
    assert_eq!(m.group_config(), None);
    assert_eq!(
        m.change_password("another password", h(2)).unwrap_err(),
        CoreError::NoGroup
    );
    assert_eq!(
        m.apply_group_config(&config(1, 2).to_bytes().unwrap()),
        Err(CoreError::NoGroup)
    );
    assert_eq!(m.clear_group(), Ok(()));
    assert_eq!(m.clear_group(), Ok(()));
}

// ================================================================== create_group

#[test]
fn create_group_returns_the_configuration_and_the_founder_entry() {
    // Case: create a group as device 1 ("Studio Mac", Mac) at t = 1000.
    // Expected: epoch 1; the given KDF parameters; verifier of the password; the entry is a
    // self-signed Add of this device with its keys, the given name, kind and time and no
    // person; its id is the group id; the one-entry log verifies with the device as member.
    let (m, _store) = manager(1);
    let (cfg, entry) = create(&m);
    assert_eq!(cfg.epoch, 1);
    assert_eq!(cfg.kdf, TEST);
    assert_eq!(
        cfg.password_verifier,
        *derive_verifier(PW, &cfg.salt, TEST).unwrap()
    );
    assert_eq!(entry.id.0, cfg.group_id);
    assert_eq!(entry.author, dev_id(1));
    assert_eq!(entry.hlc, h(1000));
    assert_eq!(
        entry.op,
        MemberOp::Add {
            device: dev_id(1),
            name: "Studio Mac".into(),
            kind: DeviceKind::Mac,
            sign_pub: m.identity().sign_pub(),
            dh_pub: m.identity().dh_pub(),
            person: None,
        }
    );
    assert!(signature_valid(&entry, &m.identity().sign_pub()));
    let st = membership::verify_log(&cfg.group_id, std::slice::from_ref(&entry)).unwrap();
    assert!(st.is_member(&dev_id(1)));
    assert_eq!(st.founder, Some(dev_id(1)));
}

#[test]
fn create_group_stores_configuration_and_password() {
    // Case: after create_group.
    // Expected: config() returns the same configuration; stored_password() the typed password;
    // the raw secrets are the CBOR configuration and the UTF-8 password; the discovery tag
    // and tag check work through the manager.
    let (m, store) = manager(1);
    let (cfg, _) = create(&m);
    assert_eq!(m.config(), Ok(Some(cfg.clone())));
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some(PW.to_string())
    );
    assert_eq!(
        store.get(GROUP_CONFIG_SECRET).unwrap(),
        Some(cfg.to_bytes().unwrap().to_vec())
    );
    assert_eq!(
        store.get(GROUP_PASSWORD_SECRET).unwrap(),
        Some(PW.as_bytes().to_vec())
    );
    let tag = cfg.discovery_tag(20_000);
    assert_eq!(m.discovery_tag(20_000), Ok(Some(tag.clone())));
    assert_eq!(m.tag_matches(&tag, 20_001), Ok(true));
    assert_eq!(m.tag_matches(&tag, 20_002), Ok(false));
    assert_eq!(m.group_config(), Some(cfg.to_bytes().unwrap().to_vec()));
}

#[test]
fn create_group_keeps_each_device_kind() {
    // Case: create a group with every device kind.
    // Expected: the founder entry carries that kind.
    for (n, kind) in [
        DeviceKind::Mac,
        DeviceKind::Iphone,
        DeviceKind::Ipad,
        DeviceKind::Windows,
        DeviceKind::Android,
        DeviceKind::Other,
    ]
    .into_iter()
    .enumerate()
    {
        let (m, _store) = manager(n as u8 + 1);
        let (_, entry) = m
            .create_group_with_params(PW, "Device", kind, h(1), TEST)
            .unwrap();
        assert!(
            matches!(&entry.op, MemberOp::Add { kind: k, .. } if *k == kind),
            "{kind:?}"
        );
    }
}

#[test]
fn create_group_password_length_boundary() {
    // Case: a 9-character password, then a 10-character one, then a 10-character CJK one on
    // another device.
    // Expected: 9 → Invalid("password must have at least 10 characters") and nothing is
    // stored; 10 → created.
    let (m, store) = manager(1);
    assert_eq!(
        m.create_group_with_params("123456789", "Mac", DeviceKind::Mac, h(1), TEST)
            .unwrap_err(),
        CoreError::Invalid("password must have at least 10 characters".into())
    );
    assert_eq!(store.get(GROUP_CONFIG_SECRET), Ok(None));
    assert_eq!(store.get(GROUP_PASSWORD_SECRET), Ok(None));
    assert!(m
        .create_group_with_params("1234567890", "Mac", DeviceKind::Mac, h(1), TEST)
        .is_ok());
    let (m2, _s2) = manager(2);
    assert!(m2
        .create_group_with_params("密码密码密码密码密码", "Mac", DeviceKind::Mac, h(1), TEST)
        .is_ok());
    assert_eq!(
        m2.stored_password().unwrap().map(|p| p.to_string()),
        Some("密码密码密码密码密码".to_string())
    );
}

#[test]
fn create_group_refuses_weak_or_excessive_kdf_parameters() {
    // Case: parameters just below the production floor (memory, passes), zero lanes, and
    // parameters above the ceiling.
    // Expected: Invalid("KDF parameters below the minimum") for each (the same message is used
    // for parameters above the ceiling) and nothing is stored.
    let k = |m_kib, t, p| KdfParams { m_kib, t, p };
    for (label, params) in [
        ("memory below floor", k(19_455, 2, 1)),
        ("passes below floor", k(19_456, 1, 1)),
        ("zero lanes", k(19_456, 2, 0)),
        ("memory above ceiling", k(524_289, 2, 1)),
        ("passes above ceiling", k(19_456, 17, 1)),
        ("1 KiB more than the test parameters", k(65, 1, 1)),
    ] {
        let (m, store) = manager(1);
        assert_eq!(
            m.create_group_with_params(PW, "Mac", DeviceKind::Mac, h(1), params)
                .unwrap_err(),
            CoreError::Invalid("KDF parameters below the minimum".into()),
            "{label}"
        );
        assert_eq!(store.get(GROUP_CONFIG_SECRET), Ok(None), "{label}");
    }
}

#[test]
fn create_group_accepts_the_production_floor() {
    // Case: create a group with exactly KdfParams::MIN.
    // Expected: created with those parameters.
    let (m, _store) = manager(1);
    let (cfg, _) = m
        .create_group_with_params(PW, "Mac", DeviceKind::Mac, h(1), KdfParams::MIN)
        .unwrap();
    assert_eq!(cfg.kdf, KdfParams::MIN);
}

#[test]
fn create_group_uses_the_production_parameters_by_default() {
    // Case: create_group (no explicit parameters).
    // Expected: the configuration carries KdfParams::DEFAULT (64 MiB, 8 passes, 1 lane).
    let (m, _store) = manager(1);
    let (cfg, entry) = m.create_group(PW, "Mac", DeviceKind::Mac, h(1)).unwrap();
    assert_eq!(cfg.kdf, KdfParams::DEFAULT);
    assert_eq!(entry.id.0, cfg.group_id);
}

#[test]
fn a_device_that_is_in_a_group_cannot_create_another() {
    // Case: create a group twice on the same manager.
    // Expected: the second call fails with Invalid("this device is already in a group") and
    // the first configuration and password stay.
    let (m, _store) = manager(1);
    let (cfg, _) = create(&m);
    assert_eq!(
        m.create_group_with_params("another password", "Mac", DeviceKind::Mac, h(2), TEST)
            .unwrap_err(),
        CoreError::Invalid("this device is already in a group".into())
    );
    assert_eq!(m.config(), Ok(Some(cfg)));
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some(PW.to_string())
    );
}

#[test]
fn concurrent_create_group_calls_make_exactly_one_group() {
    // Case: 8 threads call create_group on the same manager at once.
    // Expected: exactly one succeeds; the stored configuration is that one's.
    let (m, _store) = manager(1);
    let m = Arc::new(m);
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let m = m.clone();
            std::thread::spawn(move || {
                m.create_group_with_params(PW, "Mac", DeviceKind::Mac, h(1), TEST)
                    .ok()
                    .map(|(cfg, _)| cfg)
            })
        })
        .collect();
    let created: Vec<GroupConfig> = handles
        .into_iter()
        .filter_map(|h| h.join().unwrap())
        .collect();
    assert_eq!(created.len(), 1);
    assert_eq!(m.config(), Ok(Some(created[0].clone())));
}

#[test]
fn founder_with_a_very_long_device_name_is_still_a_member_of_its_own_group() {
    // Case: create a group on a device named with 200 ASCII characters, with 50 CJK characters
    // (150 bytes) and with 40 emoji (160 bytes) — all longer than the 128 bytes a membership
    // entry may carry.
    // Expected: the founder entry is valid (the device is a member of the group it created);
    // the name in the entry is cut to at most 64 characters and 128 bytes at a character
    // boundary: 64 × "x"; 42 × "名" (126 bytes); 32 × "📱" (128 bytes).
    let rows = [
        ("x".repeat(200), "x".repeat(64)),
        ("名".repeat(50), "名".repeat(42)),
        ("📱".repeat(40), "📱".repeat(32)),
    ];
    for (i, (name, want)) in rows.into_iter().enumerate() {
        let (m, _store) = manager(i as u8 + 1);
        let (cfg, entry) = m
            .create_group_with_params(PW, &name, DeviceKind::Mac, h(1), TEST)
            .unwrap();
        let st = membership::verify_log(&cfg.group_id, std::slice::from_ref(&entry))
            .unwrap_or_else(|e| panic!("founder entry for a {}-byte name: {e}", name.len()));
        assert!(st.is_member(&m.device()));
        assert_eq!(st.member(&m.device()).unwrap().name, want);
    }
}

#[test]
fn founder_name_is_cleaned_like_a_joiners_name() {
    // Case: device names with control characters, surrounding spaces, or nothing printable.
    // Expected: control characters removed and spaces trimmed; an empty result becomes "Device".
    let rows = [
        ("  Studio\u{0} Mac\n", "Studio Mac"),
        ("", "Device"),
        (" \t ", "Device"),
        ("书房的 Mac", "书房的 Mac"),
    ];
    for (i, (name, want)) in rows.into_iter().enumerate() {
        let (m, _store) = manager(i as u8 + 1);
        let (_, entry) = m
            .create_group_with_params(PW, name, DeviceKind::Mac, h(1), TEST)
            .unwrap();
        assert!(
            matches!(&entry.op, MemberOp::Add { name: n, .. } if n == want),
            "{name:?} -> {:?}",
            entry.op
        );
    }
}

// ================================================================== change_password

#[test]
fn change_password_rotates_every_secret_and_bumps_the_epoch() {
    // Case: change the password of a new group at t = 2000.
    // Expected: epoch 2; same group id and KDF parameters; new salt, verifier (of the new
    // password) and group secret; a PasswordChanged{2} entry signed by this device at t = 2000;
    // configuration and password are stored; the old discovery tag no longer matches.
    let (m, _store) = manager(1);
    let (c1, _) = create(&m);
    let (c2, entry) = m.change_password("a brand new password", h(2000)).unwrap();
    assert_eq!(c2.epoch, 2);
    assert_eq!(c2.group_id, c1.group_id);
    assert_eq!(c2.kdf, c1.kdf);
    assert_ne!(c2.salt, c1.salt);
    assert_ne!(c2.group_secret, c1.group_secret);
    assert_eq!(
        c2.password_verifier,
        *derive_verifier("a brand new password", &c2.salt, TEST).unwrap()
    );
    assert_eq!(entry.op, MemberOp::PasswordChanged { epoch: 2 });
    assert_eq!(entry.author, dev_id(1));
    assert_eq!(entry.hlc, h(2000));
    assert!(signature_valid(&entry, &m.identity().sign_pub()));
    assert_eq!(m.config(), Ok(Some(c2.clone())));
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some("a brand new password".to_string())
    );
    assert!(!c2.tag_matches(&c1.discovery_tag(20_000), 20_000));
}

#[test]
fn change_password_to_the_same_password_still_rotates() {
    // Case: change the password to the same text twice.
    // Expected: epochs 2 and 3; salt and group secret differ each time.
    let (m, _store) = manager(1);
    let (c1, _) = create(&m);
    let (c2, e2) = m.change_password(PW, h(2)).unwrap();
    let (c3, e3) = m.change_password(PW, h(3)).unwrap();
    assert_eq!((c2.epoch, c3.epoch), (2, 3));
    assert_eq!(e2.op, MemberOp::PasswordChanged { epoch: 2 });
    assert_eq!(e3.op, MemberOp::PasswordChanged { epoch: 3 });
    assert_ne!(c1.salt, c2.salt);
    assert_ne!(c2.salt, c3.salt);
    assert_ne!(c2.group_secret, c3.group_secret);
}

#[test]
fn change_password_with_a_short_password_changes_nothing() {
    // Case: change to a 9-character password.
    // Expected: Invalid("password must have at least 10 characters"); configuration and stored
    // password unchanged.
    let (m, _store) = manager(1);
    let (c1, _) = create(&m);
    assert_eq!(
        m.change_password("too short", h(2)).unwrap_err(),
        CoreError::Invalid("password must have at least 10 characters".into())
    );
    assert_eq!(m.config(), Ok(Some(c1)));
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some(PW.to_string())
    );
}

#[test]
fn change_password_at_the_last_epoch_fails_without_changing_anything() {
    // Case: the stored configuration has epoch u32::MAX.
    // Expected: Invalid("epoch overflow"); the configuration is unchanged.
    let (m, _store) = manager(1);
    let c = config(1, u32::MAX);
    m.store_joined(&c, PW).unwrap();
    assert_eq!(
        m.change_password("a brand new password", h(2)).unwrap_err(),
        CoreError::Invalid("epoch overflow".into())
    );
    assert_eq!(m.config(), Ok(Some(c)));
}

#[test]
fn change_password_upgrades_parameters_below_the_floor() {
    // Case: a joined group whose parameters are below the production floor (1 MiB, 1 pass —
    // not the test set); the password is changed.
    // Expected: the new configuration uses KdfParams::DEFAULT.
    let (m, _store) = manager(1);
    let mut c = config(1, 4);
    c.kdf = KdfParams {
        m_kib: 1024,
        t: 1,
        p: 1,
    };
    m.store_joined(&c, PW).unwrap();
    let (c2, _) = m.change_password("a brand new password", h(2)).unwrap();
    assert_eq!(c2.kdf, KdfParams::DEFAULT);
    assert_eq!(c2.epoch, 5);
}

#[test]
fn change_password_keeps_parameters_at_or_above_the_floor() {
    // Case: a joined group with KdfParams::MIN; the password is changed.
    // Expected: the new configuration keeps KdfParams::MIN.
    let (m, _store) = manager(1);
    let mut c = config(1, 1);
    c.kdf = KdfParams::MIN;
    m.store_joined(&c, PW).unwrap();
    let (c2, _) = m.change_password("a brand new password", h(2)).unwrap();
    assert_eq!(c2.kdf, KdfParams::MIN);
}

// ================================================================== store_joined / clear_group / damaged secrets

#[test]
fn store_joined_saves_configuration_and_password_and_replaces_older_ones() {
    // Case: store a joined configuration; then store another one over it.
    // Expected: each time config() and stored_password() return what was stored last.
    let (m, _store) = manager(1);
    m.store_joined(&config(1, 1), "first password").unwrap();
    assert_eq!(m.config(), Ok(Some(config(1, 1))));
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some("first password".to_string())
    );
    m.store_joined(&config(2, 9), "second password").unwrap();
    assert_eq!(m.config(), Ok(Some(config(2, 9))));
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some("second password".to_string())
    );
}

#[test]
fn store_config_only_saves_the_configuration_and_forgets_any_password() {
    // Case: an invite join stores only the configuration: (a) on a device that had stored a
    // password for an earlier group, (b) on a device that never stored one, (c) twice.
    // Expected: config() returns the last stored configuration; stored_password() is None and
    // the password secret is gone from the store in every case.
    let (m, store) = manager(1);
    m.store_joined(&config(1, 1), "first password").unwrap();
    assert_eq!(m.store_config_only(&config(2, 4)), Ok(()));
    assert_eq!(m.config(), Ok(Some(config(2, 4))));
    assert_eq!(m.stored_password().map(|p| p.is_none()), Ok(true));
    assert_eq!(store.get(GROUP_PASSWORD_SECRET), Ok(None));
    let raw = store.get(GROUP_CONFIG_SECRET).unwrap().unwrap();
    assert_eq!(GroupConfig::from_bytes(&raw), Ok(config(2, 4)));

    let (m, store) = manager(2);
    assert_eq!(m.store_config_only(&config(3, 1)), Ok(()));
    assert_eq!(m.store_config_only(&config(3, 2)), Ok(()));
    assert_eq!(m.config(), Ok(Some(config(3, 2))));
    assert_eq!(m.stored_password().map(|p| p.is_none()), Ok(true));
    assert_eq!(store.get(GROUP_PASSWORD_SECRET), Ok(None));
}

#[test]
fn a_device_joined_by_invite_is_in_a_group_and_can_still_change_the_password() {
    // Case: after store_config_only (no password known): create a group; change the password;
    // clear the group.
    // Expected: create fails with Invalid("this device is already in a group"); the password
    // change works without the old password (epoch + 1, the new password is stored); clearing
    // leaves no configuration and no password.
    let (m, store) = manager(1);
    m.store_config_only(&config(2, 4)).unwrap();
    assert_eq!(
        m.create_group_with_params("another password", "Mac", DeviceKind::Mac, h(2), TEST)
            .unwrap_err(),
        CoreError::Invalid("this device is already in a group".into())
    );
    let (c, _) = m.change_password("a brand new password", h(3)).unwrap();
    assert_eq!(c.group_id, [2; 16]);
    assert_eq!(c.epoch, 5);
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some("a brand new password".to_string())
    );
    m.clear_group().unwrap();
    assert_eq!(m.config(), Ok(None));
    assert_eq!(store.get(GROUP_PASSWORD_SECRET), Ok(None));
}

#[test]
fn clear_group_forgets_everything_and_allows_a_new_group() {
    // Case: create a group, clear it (twice), create again.
    // Expected: after clearing there is no configuration, password or tag; the second group
    // has a different id and starts at epoch 1.
    let (m, store) = manager(1);
    let (c1, _) = create(&m);
    assert_eq!(m.clear_group(), Ok(()));
    assert_eq!(m.clear_group(), Ok(()));
    assert_eq!(m.config(), Ok(None));
    assert_eq!(m.stored_password().map(|p| p.is_none()), Ok(true));
    assert_eq!(m.discovery_tag(20_000), Ok(None));
    assert_eq!(store.get(GROUP_CONFIG_SECRET), Ok(None));
    assert_eq!(store.get(GROUP_PASSWORD_SECRET), Ok(None));
    let (c2, _) = create(&m);
    assert_ne!(c2.group_id, c1.group_id);
    assert_eq!(c2.epoch, 1);
}

#[test]
fn clear_group_keeps_the_device_identity() {
    // Case: clear the group of a manager whose store also holds the device identity.
    // Expected: the identity secret is still there and loads to the same keys.
    let (m, store) = manager(1);
    create(&m);
    m.clear_group().unwrap();
    let again = DeviceIdentity::load_or_create(store.as_ref(), dev_id(1)).unwrap();
    assert_eq!(again.sign_pub(), m.identity().sign_pub());
    assert_eq!(again.dh_pub(), m.identity().dh_pub());
}

#[test]
fn a_damaged_stored_configuration_is_reported_not_hidden() {
    // Case: the configuration secret holds garbage.
    // Expected: config(), discovery_tag(), tag_matches(), change_password() and
    // apply_group_config() fail with Corrupt("group configuration"); group_config() (what is
    // shared with peers) is None; creating a group is refused because a group secret exists.
    let (m, store) = manager(1);
    store
        .set(GROUP_CONFIG_SECRET, b"\xff\xff not cbor")
        .unwrap();
    assert_eq!(m.config(), Err(corrupt_config()));
    assert_eq!(m.discovery_tag(1), Err(corrupt_config()));
    assert_eq!(m.tag_matches("71f4ea9d7711e297", 1), Err(corrupt_config()));
    assert_eq!(
        m.change_password("a brand new password", h(2)).unwrap_err(),
        corrupt_config()
    );
    assert_eq!(
        m.apply_group_config(&config(1, 2).to_bytes().unwrap()),
        Err(corrupt_config())
    );
    assert_eq!(m.group_config(), None);
    assert_eq!(
        m.create_group_with_params(PW, "Mac", DeviceKind::Mac, h(1), TEST)
            .unwrap_err(),
        CoreError::Invalid("this device is already in a group".into())
    );
}

#[test]
fn a_stored_password_that_is_not_utf8_is_reported_as_corrupt() {
    // Case: the password secret holds invalid UTF-8; then an empty value.
    // Expected: Corrupt("stored password"); the empty value reads as an empty password.
    let (m, store) = manager(1);
    store
        .set(GROUP_PASSWORD_SECRET, &[0xff, 0xfe, 0x00])
        .unwrap();
    assert_eq!(
        m.stored_password().map(|p| p.map(|s| s.to_string())),
        Err(CoreError::Corrupt("stored password".into()))
    );
    store.set(GROUP_PASSWORD_SECRET, b"").unwrap();
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some(String::new())
    );
}

// ================================================================== apply_group_config

fn joined(epoch: u32) -> (GroupManager, Arc<MemorySecretStore>) {
    let (m, store) = manager(2);
    m.store_joined(&config(1, epoch), PW).unwrap();
    (m, store)
}

#[test]
fn apply_group_config_epoch_table() {
    // Case: a member at epoch 5 receives configurations of the same group with epochs 1, 4,
    // 5 (identical configuration), 6 and 100 (the others with another group secret).
    // Expected: older or identical → Ok(false), nothing changes (password kept); newer →
    // Ok(true), the configuration is replaced and the stored password (now outdated) is
    // deleted. (Same epoch with another secret: see apply_group_config_same_epoch_table.)
    for (incoming_epoch, changes) in [
        (1u32, false),
        (4, false),
        (5, false),
        (6, true),
        (100, true),
    ] {
        let (m, _store) = joined(5);
        let mut incoming = config(1, incoming_epoch);
        if incoming_epoch != 5 {
            incoming.group_secret = [0xee; 32];
        }
        let got = m.apply_group_config(&incoming.to_bytes().unwrap());
        assert_eq!(got, Ok(changes), "epoch {incoming_epoch}");
        if changes {
            assert_eq!(m.config(), Ok(Some(incoming)), "epoch {incoming_epoch}");
            assert_eq!(
                m.stored_password().map(|p| p.is_none()),
                Ok(true),
                "epoch {incoming_epoch}"
            );
        } else {
            assert_eq!(m.config(), Ok(Some(config(1, 5))), "epoch {incoming_epoch}");
            assert_eq!(
                m.stored_password().unwrap().map(|p| p.to_string()),
                Some(PW.to_string()),
                "epoch {incoming_epoch}"
            );
        }
    }
}

fn rank(secret: &[u8; 32]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(secret).into()
}

#[test]
fn apply_group_config_same_epoch_table() {
    // Case: a member at epoch 5 with group secret [5; 32] receives a configuration of the
    // same epoch with each of the secrets [n; 32], n in 0..=40 and 0xee (and n = 5: the same).
    // Expected: Ok(true) and replaced (password deleted) exactly when SHA-256(incoming
    // secret) > SHA-256([5; 32]) (docs/protocol.md §3.5); otherwise Ok(false) and nothing
    // changes; both outcomes occur in the table; the same secret is Ok(false).
    let local = [5u8; 32];
    let mut outcomes = (0, 0);
    for n in (0u8..=40).chain([0xee]) {
        let (m, _store) = joined(5);
        let mut incoming = config(1, 5);
        incoming.group_secret = [n; 32];
        let wins = n != 5 && rank(&[n; 32]) > rank(&local);
        let got = m.apply_group_config(&incoming.to_bytes().unwrap());
        assert_eq!(got, Ok(wins), "secret {n}");
        if wins {
            outcomes.0 += 1;
            assert_eq!(m.config(), Ok(Some(incoming)), "secret {n}");
            assert_eq!(
                m.stored_password().map(|p| p.is_none()),
                Ok(true),
                "secret {n}"
            );
        } else {
            outcomes.1 += 1;
            assert_eq!(m.config(), Ok(Some(config(1, 5))), "secret {n}");
            assert_eq!(
                m.stored_password().unwrap().map(|p| p.to_string()),
                Some(PW.to_string()),
                "secret {n}"
            );
        }
    }
    assert!(outcomes.0 > 0 && outcomes.1 > 0, "{outcomes:?}");
}

#[test]
fn the_epoch_decides_before_the_secret_rank() {
    // Case: at epoch 5, a configuration of epoch 6 whose secret ranks lowest of all tried,
    // and one of epoch 4 whose secret ranks highest.
    // Expected: epoch 6 is applied (Ok(true)); epoch 4 is not (Ok(false)), whatever the rank.
    let secrets: Vec<[u8; 32]> = (0u8..=20).map(|n| [n; 32]).collect();
    let low = *secrets.iter().min_by_key(|s| rank(s)).unwrap();
    let high = *secrets.iter().max_by_key(|s| rank(s)).unwrap();
    let (m, _store) = joined(5);
    let mut older = config(1, 4);
    older.group_secret = high;
    assert_eq!(m.apply_group_config(&older.to_bytes().unwrap()), Ok(false));
    let mut newer = config(1, 6);
    newer.group_secret = low;
    assert_eq!(m.apply_group_config(&newer.to_bytes().unwrap()), Ok(true));
    assert_eq!(m.config(), Ok(Some(newer)));
}

#[test]
fn three_simultaneous_changes_converge_in_any_order() {
    // Case: three members of one group each changed the password at the same epoch (6, auto)
    // with their own secret; every member applies the other two configurations, in every
    // order, then all three again.
    // Expected: every member ends on the configuration with the largest SHA-256 secret, auto
    // kept; applying it again returns Ok(false).
    let secrets = [[0x21u8; 32], [0x42; 32], [0x63; 32]];
    let cfgs: Vec<GroupConfig> = secrets
        .iter()
        .map(|s| {
            let mut c = config(1, 6);
            c.group_secret = *s;
            c.auto = true;
            c
        })
        .collect();
    let winner = cfgs
        .iter()
        .max_by_key(|c| rank(&c.group_secret))
        .unwrap()
        .clone();
    let orders = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    for own in 0..3 {
        for order in orders {
            let (m, _store) = manager(2);
            m.store_config_only(&cfgs[own]).unwrap();
            for i in order {
                m.apply_group_config(&cfgs[i].to_bytes().unwrap()).unwrap();
            }
            assert_eq!(
                m.config(),
                Ok(Some(winner.clone())),
                "own {own}, order {order:?}"
            );
            for c in &cfgs {
                assert_eq!(
                    m.apply_group_config(&c.to_bytes().unwrap()),
                    Ok(false),
                    "own {own}, order {order:?}"
                );
            }
        }
    }
}

#[test]
fn create_group_full_sets_the_auto_flag() {
    // Case: create_group_full with auto = true, and with auto = false; create_group_with_params.
    // Expected: the returned and stored configurations carry auto as given (false for
    // create_group_with_params); the password is stored either way; the founder entry is
    // valid; on the wire "auto": true appears only for the auto group.
    for auto in [true, false] {
        let (m, _store) = manager(1);
        let (cfg, entry) = m
            .create_group_full(PW, "Studio Mac", DeviceKind::Mac, h(1000), TEST, auto)
            .unwrap();
        assert_eq!(cfg.auto, auto);
        assert_eq!(m.config().unwrap().unwrap().auto, auto);
        assert_eq!(
            m.stored_password().unwrap().map(|p| p.to_string()),
            Some(PW.to_string())
        );
        assert!(membership::verify_log(&cfg.group_id, &[entry]).is_ok());
        let v: Value = from_cbor(&cfg.to_bytes().unwrap()).unwrap();
        assert_eq!(
            map_get(&v, "auto"),
            auto.then_some(&Value::Bool(true)),
            "auto {auto}"
        );
    }
    let (m, _store) = manager(1);
    let (cfg, _) = create(&m);
    assert!(!cfg.auto);
}

#[test]
fn change_password_full_sets_the_auto_flag_as_given() {
    // Case: from an auto group and from a typed-password group: change_password_full with
    // auto true and false, and change_password.
    // Expected: the new configuration's auto is exactly the argument (change_password: false),
    // epoch + 1, the new password is stored.
    for start in [true, false] {
        for (label, auto) in [
            ("full true", Some(true)),
            ("full false", Some(false)),
            ("plain", None),
        ] {
            let (m, _store) = manager(1);
            let (c0, _) = m
                .create_group_full(PW, "Mac", DeviceKind::Mac, h(1), TEST, start)
                .unwrap();
            let (c, _) = match auto {
                Some(a) => m.change_password_full("next password 123", h(2), a),
                None => m.change_password("next password 123", h(2)),
            }
            .unwrap();
            assert_eq!(c.auto, auto.unwrap_or(false), "start {start}, {label}");
            assert_eq!(c.epoch, c0.epoch + 1, "start {start}, {label}");
            assert_eq!(m.config(), Ok(Some(c)), "start {start}, {label}");
            assert_eq!(
                m.stored_password().unwrap().map(|p| p.to_string()),
                Some("next password 123".to_string()),
                "start {start}, {label}"
            );
        }
    }
}

#[test]
fn the_auto_flag_on_the_wire() {
    // Case: decode configurations with "auto": true, "auto": false, no "auto", and "auto": 1.
    // Expected: true, false, false; the integer is rejected (Corrupt("group configuration")).
    let base = || -> Vec<(Value, Value)> {
        let v: Value = from_cbor(&config(1, 1).to_bytes().unwrap()).unwrap();
        v.as_map().unwrap().clone()
    };
    let with = |val: Option<Value>| {
        let mut m = base();
        if let Some(val) = val {
            m.push((Value::Text("auto".into()), val));
        }
        to_cbor(&Value::Map(m)).unwrap()
    };
    assert!(
        GroupConfig::from_bytes(&with(Some(Value::Bool(true))))
            .unwrap()
            .auto
    );
    assert!(
        !GroupConfig::from_bytes(&with(Some(Value::Bool(false))))
            .unwrap()
            .auto
    );
    assert!(!GroupConfig::from_bytes(&with(None)).unwrap().auto);
    assert_eq!(
        GroupConfig::from_bytes(&with(Some(Value::from(1u8)))),
        Err(corrupt_config())
    );
}

#[test]
fn apply_group_config_refuses_other_groups_bad_parameters_and_garbage() {
    // Case: a newer configuration of another group; one of this group with KDF parameters
    // above the ceiling; garbage bytes; an empty blob.
    // Expected: Invalid("configuration of another group"); Invalid("KDF parameters out of
    // range"); Corrupt("group configuration") twice; the local configuration stays.
    let (m, _store) = joined(5);
    assert_eq!(
        m.apply_group_config(&config(9, 99).to_bytes().unwrap()),
        Err(CoreError::Invalid("configuration of another group".into()))
    );
    let mut heavy = config(1, 99);
    heavy.kdf = KdfParams {
        m_kib: 524_289,
        t: 1,
        p: 1,
    };
    assert_eq!(
        m.apply_group_config(&heavy.to_bytes().unwrap()),
        Err(CoreError::Invalid("KDF parameters out of range".into()))
    );
    assert_eq!(m.apply_group_config(b"garbage"), Err(corrupt_config()));
    assert_eq!(m.apply_group_config(b""), Err(corrupt_config()));
    assert_eq!(m.config(), Ok(Some(config(1, 5))));
    assert_eq!(
        m.stored_password().unwrap().map(|p| p.to_string()),
        Some(PW.to_string())
    );
}

#[test]
fn a_password_change_travels_from_one_member_to_another() {
    // Case: A creates a group and B holds its configuration; A changes the password; B applies
    // what A shares (group_config), twice.
    // Expected: B ends with A's new configuration; the first apply returns true, the second
    // false; B's discovery tag equals A's.
    let (a, _sa) = manager(1);
    let (c1, _) = create(&a);
    let (b, _sb) = manager(2);
    b.store_joined(&c1, PW).unwrap();
    let (c2, _) = a.change_password("a brand new password", h(2)).unwrap();
    let blob = a.group_config().unwrap();
    assert_eq!(b.apply_group_config(&blob), Ok(true));
    assert_eq!(b.apply_group_config(&blob), Ok(false));
    assert_eq!(b.config(), Ok(Some(c2)));
    assert_eq!(b.discovery_tag(20_000), a.discovery_tag(20_000));
}

// ================================================================== GroupAuthority delegation

#[test]
fn group_authority_methods_follow_the_membership_rules() {
    // Case: through the GroupAuthority trait object: a log [A founder, A adds B as a new
    // person], an incoming batch with a valid rename and an entry by a non-member.
    // Expected: is_member true for A and B, false for a stranger; accept_members returns only
    // the valid rename; people() counts 2 persons and hides A's private records from B.
    let (m, _store) = manager(1);
    let authority: &dyn GroupAuthority = &m;
    let a = dev(1);
    let b = dev(2);
    let stranger = dev(9);
    let log = vec![
        genesis(&a, 1),
        sign_entry(&a, add_op(&b, "B", Some(b.device())), h(2)),
    ];
    assert!(authority.is_member(&log, &a.device()));
    assert!(authority.is_member(&log, &b.device()));
    assert!(!authority.is_member(&log, &stranger.device()));
    let good = sign_entry(&b, rename_op(&a, "Renamed"), h(3));
    let bad = sign_entry(&stranger, remove_op(&a), h(4));
    assert_eq!(
        authority.accept_members(&log, &[bad, good.clone()]),
        vec![good]
    );
    let people = authority.people(&log);
    assert_eq!(people.count(), 2);
    assert!(!people.allows(&Visibility::Private(a.device()), &b.device()));
    assert!(people.allows(&Visibility::Team, &b.device()));
    assert!(authority.people(&[]).is_single());
}
