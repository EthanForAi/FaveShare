//! Join protocol: every error path of `join` and `admit`, messages modified, replaced, dropped
//! or replayed at each step, hand-driven peers (wrong role, bad proofs, bad welcomes), limits
//! and timeouts, and the attempt accounting.

use super::*;
use crate::join::{
    invite_verifier, normalize_code, sanitize_name, AdmitOutcome, DeviceCodeFn, InviteSecret,
    JoinAs, JoinKeys, JoinOutcome, JoinSecret, RefuseCode, JOIN_STEP_TIMEOUT, JOIN_VERSION,
    MAX_DEVICE_NAME_CHARS,
};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use lp_model::bytes::{to_hex, vec_bytes};
use lp_model::ids::Key32;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// ------------------------------------------------------------------ wire mirrors (docs/protocol.md §3.3)

/// `JoinerInfo` as specified: what the joiner seals after key confirmation.
#[derive(Serialize, Deserialize, Clone)]
struct InfoWire {
    device: DeviceId,
    name: String,
    kind: DeviceKind,
    sign_pub: Key32,
    dh_pub: Key32,
    #[serde(with = "vec_bytes")]
    pop: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    join_as: Option<JoinAs>,
}

/// `Welcome` as specified: what the admitter seals at the end.
#[derive(Serialize, Deserialize)]
struct WelcomeWire {
    config: GroupConfig,
    log: Vec<MemberEntry>,
}

/// ChaCha20-Poly1305 with a zero nonce and the transcript hash as associated data.
fn seal_with(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Vec<u8> {
    ChaCha20Poly1305::new(key.into())
        .encrypt((&[0u8; 12]).into(), Payload { msg: plain, aad })
        .unwrap()
}

fn open_with(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Vec<u8> {
    ChaCha20Poly1305::new(key.into())
        .decrypt((&[0u8; 12]).into(), Payload { msg: sealed, aad })
        .expect("sealed payload must open with the derived key")
}

fn pop_for(id: &DeviceIdentity, th: &[u8; 32]) -> Vec<u8> {
    let mut m = b"lp-join-v1 pop".to_vec();
    m.extend_from_slice(th);
    id.sign(&m).to_vec()
}

fn info_for(id: &DeviceIdentity, th: &[u8; 32], name: &str, join_as: Option<JoinAs>) -> InfoWire {
    InfoWire {
        device: id.device(),
        name: name.into(),
        kind: DeviceKind::Iphone,
        sign_pub: id.sign_pub(),
        dh_pub: id.dh_pub(),
        pop: pop_for(id, th),
        join_as,
    }
}

fn protocol(msg: &str) -> CoreError {
    CoreError::Protocol(msg.into())
}

fn sealed_failed() -> CoreError {
    CoreError::Crypto("join message failed authentication".into())
}

// ------------------------------------------------------------------ running the real sides

/// Runs the real joiner on its end of a channel (closing the channel when it returns).
async fn run_join(
    joiner: &DeviceIdentity,
    password: &str,
    name: &str,
    tx: TSender,
    rx: TReceiver,
) -> Result<JoinOutcome> {
    let (mut tx, mut rx) = (tx, rx);
    let r = join(
        &mut tx,
        &mut rx,
        JoinSecret::Password(password),
        joiner,
        name,
        DeviceKind::Iphone,
        JoinAs::NewPerson,
        None,
    )
    .await;
    drop((tx, rx));
    r
}

/// Runs the real admitter on its end of a channel; returns its result and what it persisted.
async fn run_admit(
    f: &Founder,
    rl: &RateLimiter,
    tx: TSender,
    rx: TReceiver,
) -> (Result<AdmitOutcome>, Vec<MemberEntry>) {
    let (mut tx, mut rx) = (tx, rx);
    let persisted = Mutex::new(Vec::new());
    let persist = |e: &MemberEntry| -> Result<()> {
        persisted.lock().unwrap().push(e.clone());
        Ok(())
    };
    // t = 2 000, or 1 ms after the newest stored entry (the admitter's clock is never behind
    // what it has seen).
    let now = f
        .log
        .iter()
        .map(|e| e.hlc.plus_ms(1))
        .fold(Hlc::new(2_000, 0), Hlc::max);
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now,
        persist: Some(&persist),
        device_code: None,
        invite: None,
        on_invite: None,
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    let r = admit(&mut tx, &mut rx, &ctx).await;
    drop((tx, rx));
    let p = persisted.lock().unwrap().clone();
    (r, p)
}

/// How many failed attempts the limiter holds for the test address (0..=5), found by
/// counting how many more attempts it allows before the lockout.
pub(super) fn failures_recorded(rl: &RateLimiter) -> u32 {
    let mut allowed = 0;
    while rl.begin(addr()).is_ok() {
        allowed += 1;
        assert!(allowed <= 5, "the limiter never locked");
    }
    5 - allowed
}

fn joiner_dev() -> DeviceIdentity {
    DeviceIdentity::generate(DeviceId([2; 16]))
}

// ------------------------------------------------------------------ a relay that can rewrite frames

/// What the relay does with a frame.
enum Relay {
    Pass(Vec<u8>),
    /// Stop relaying and close both connections.
    Cut,
}

/// Frame numbers on the wire of an undisturbed join.
const HELLO: usize = 0;
const CHALLENGE: usize = 1;
const PAKE_J: usize = 2;
const PAKE_A: usize = 3;
const CONFIRM: usize = 4;
const WELCOME: usize = 5;

struct Relayed {
    joiner: Result<JoinOutcome>,
    admitter: Result<AdmitOutcome>,
    persisted: Vec<MemberEntry>,
}

/// A real joiner and a real admitter talk through a relay; `mutate(n, frame)` decides what
/// happens to the n-th frame (frames alternate joiner → admitter, admitter → joiner).
async fn relayed(
    f: &Founder,
    joiner: &DeviceIdentity,
    password: &str,
    rl: &RateLimiter,
    mutate: &(dyn Fn(usize, Vec<u8>) -> Relay + Sync),
) -> Relayed {
    let ((jtx, jrx), (mut r_jtx, mut r_jrx)) = pair();
    let ((mut r_atx, mut r_arx), (atx, arx)) = pair();
    let relay = async move {
        for n in 0..8 {
            let from_joiner = n % 2 == 0;
            let frame = if from_joiner {
                r_jrx.recv().await.unwrap()
            } else {
                r_arx.recv().await.unwrap()
            };
            let Some(frame) = frame else { break };
            let Relay::Pass(frame) = mutate(n, frame) else {
                break;
            };
            let sent = if from_joiner {
                r_atx.send(frame).await
            } else {
                r_jtx.send(frame).await
            };
            if sent.is_err() {
                break;
            }
        }
        // Dropping the relay's ends closes both connections.
    };
    let (joiner, (admitter, persisted), ()) = tokio::join!(
        run_join(joiner, password, "Wen's iPhone", jtx, jrx),
        run_admit(f, rl, atx, arx),
        relay
    );
    Relayed {
        joiner,
        admitter,
        persisted,
    }
}

fn edit_admitter(frame: &[u8], f: impl FnOnce(&mut AdmitterMsg)) -> Vec<u8> {
    let mut m: AdmitterMsg = from_cbor(frame).unwrap();
    f(&mut m);
    to_cbor(&m).unwrap()
}

fn edit_joiner(frame: &[u8], f: impl FnOnce(&mut JoinerMsg)) -> Vec<u8> {
    let mut m: JoinerMsg = from_cbor(frame).unwrap();
    f(&mut m);
    to_cbor(&m).unwrap()
}

/// A SPAKE2 message made with a wrong password guess, for the given role.
fn foreign_spake_message(cfg: &GroupConfig, as_joiner: bool) -> Vec<u8> {
    let guess = derive_verifier("some other guess", &cfg.salt, cfg.kdf).unwrap();
    let (id_j, id_a) = join::spake_ids(&cfg.group_id, cfg.epoch);
    let pw = Password::new(guess.as_slice());
    if as_joiner {
        Spake2::<Ed25519Group>::start_a_with_rng(&pw, &id_j, &id_a, OsRng).1
    } else {
        Spake2::<Ed25519Group>::start_b_with_rng(&pw, &id_j, &id_a, OsRng).1
    }
}

// ================================================================== constants and small helpers

#[test]
fn join_constants() {
    // Case: the protocol constants.
    // Expected: version 1; 30 s per step; names of at most 64 characters.
    assert_eq!(JOIN_VERSION, 1);
    assert_eq!(JOIN_STEP_TIMEOUT, Duration::from_secs(30));
    assert_eq!(MAX_DEVICE_NAME_CHARS, 64);
}

#[test]
fn sanitize_name_table() {
    // Case: display names received from another device.
    // Expected: control characters removed, at most 64 characters and 128 bytes, surrounding
    // whitespace trimmed, and "Device" when nothing is left.
    let rows: Vec<(String, String)> = vec![
        ("Wen's iPhone".into(), "Wen's iPhone".into()),
        ("  padded  ".into(), "padded".into()),
        (
            "line1\nline2\ttab\u{0}nul\u{7f}".into(),
            "line1line2tabnul".into(),
        ),
        ("".into(), "Device".into()),
        ("   ".into(), "Device".into()),
        ("\n\t\u{0}".into(), "Device".into()),
        ("x".repeat(64), "x".repeat(64)),
        ("x".repeat(65), "x".repeat(64)),
        ("x".repeat(1000), "x".repeat(64)),
        // 64 characters of 2 bytes each are exactly 128 bytes.
        ("é".repeat(70), "é".repeat(64)),
        // CJK: 3 bytes per character, so 42 characters (126 bytes) fit.
        ("名".repeat(43), "名".repeat(42)),
        ("名".repeat(64), "名".repeat(42)),
        // Emoji: 4 bytes per character, so 32 characters (128 bytes) fit.
        ("📱".repeat(33), "📱".repeat(32)),
        ("书房的 Mac 📚".into(), "书房的 Mac 📚".into()),
        ("مرحبا بالعالم".into(), "مرحبا بالعالم".into()),
        // The cut happens before trimming, so a space left at the cut is removed.
        (format!("{} tail", "y".repeat(63)), "y".repeat(63)),
    ];
    for (input, want) in rows {
        let got = sanitize_name(&input);
        assert_eq!(got, want, "input {input:?}");
        assert!(got.chars().count() <= 64, "input {input:?}");
        assert!(got.len() <= membership::MAX_NAME_BYTES, "input {input:?}");
    }
}

#[test]
fn sanitized_names_are_always_valid_in_a_membership_entry() {
    // Case: an Add entry whose name is the sanitised form of 64 CJK characters (192 bytes
    // before cleaning) and of 64 emoji (256 bytes).
    // Expected: the entry is accepted into the log (a name over 128 bytes would be refused).
    let f = founder();
    for raw in ["名".repeat(64), "📱".repeat(64)] {
        let phone = joiner_dev();
        let entry = sign_entry(
            f.mgr.identity(),
            MemberOp::Add {
                device: phone.device(),
                name: sanitize_name(&raw),
                kind: DeviceKind::Iphone,
                sign_pub: phone.sign_pub(),
                dh_pub: phone.dh_pub(),
                person: Some(phone.device()),
            },
            Hlc::new(2_000, 0),
        );
        assert_eq!(
            membership::accept_members(&f.log, std::slice::from_ref(&entry)),
            vec![entry]
        );
    }
}

#[test]
fn transcript_hash_known_answers() {
    // Case: an empty transcript, and one with the items "" and "abc" added.
    // Expected: SHA-256 over the length-prefixed items starting with "lp-join-v1"
    // (values computed independently).
    let t = Transcript::new();
    assert_eq!(
        to_hex(&t.hash()),
        "f6fc04274af58769490b50b1222ad29f46832ad9b43589e920d142ca7c7944a9"
    );
    let mut t = Transcript::new();
    t.add(b"");
    t.add(b"abc");
    assert_eq!(
        to_hex(&t.hash()),
        "a863e45b82783125e4a3ec43509746a422f2510dca8e28f404d6d410c2d6fbd5"
    );
    // Reading the hash does not change the transcript.
    assert_eq!(t.hash(), t.hash());
}

#[test]
fn transcript_items_are_length_prefixed() {
    // Case: the items ("ab", "c") against ("a", "bc") and ("abc").
    // Expected: three different hashes (item boundaries are part of the hash).
    let hash = |items: &[&[u8]]| {
        let mut t = Transcript::new();
        for i in items {
            t.add(i);
        }
        t.hash()
    };
    let a = hash(&[b"ab", b"c"]);
    let b = hash(&[b"a", b"bc"]);
    let c = hash(&[b"abc"]);
    assert!(a != b && b != c && a != c);
}

#[test]
fn key_schedule_known_answers() {
    // Case: HKDF-SHA-256(salt = th = 02×32, ikm = K = 01×32) with the four labels, and
    // HMAC-SHA-256(key = 07×32, th) (values computed independently).
    // Expected: the four keys and the MAC below.
    let keys: JoinKeys = join::derive_keys(&[1u8; 32], &[2u8; 32]).unwrap();
    assert_eq!(
        to_hex(&*keys.confirm_admitter),
        "3be5df31bf64d524e28ff2372e66f836d33ee2de54f91612a0512c4f33fb2d7d"
    );
    assert_eq!(
        to_hex(&*keys.confirm_joiner),
        "16fa764eadc89553de967a6b28c8aad450682d83e4ace35d50e09efa11693afc"
    );
    assert_eq!(
        to_hex(&*keys.seal_joiner),
        "85f7106913a5b4b0b1aeb938cede3fe45840adac94b24cd11a726cb11a818a21"
    );
    assert_eq!(
        to_hex(&*keys.seal_admitter),
        "b75029314c615d23cb0bf9c68d2a925dcb8779c7c69c23834f3aec93d7ed8040"
    );
    assert_eq!(
        to_hex(&join::confirm_mac(&[7u8; 32], &[2u8; 32])),
        "621346b05ebe8c62f7443d08dd6338833d861e198183cfe503aef8917ebb589d"
    );
}

#[test]
fn key_schedule_depends_on_key_and_transcript() {
    // Case: change the SPAKE2 key or the transcript hash by one byte.
    // Expected: all four derived keys change.
    let base = join::derive_keys(&[1u8; 32], &[2u8; 32]).unwrap();
    let other_key = join::derive_keys(&[9u8; 32], &[2u8; 32]).unwrap();
    let other_th = join::derive_keys(&[1u8; 32], &[9u8; 32]).unwrap();
    for other in [&other_key, &other_th] {
        assert_ne!(*base.confirm_admitter, *other.confirm_admitter);
        assert_ne!(*base.confirm_joiner, *other.confirm_joiner);
        assert_ne!(*base.seal_joiner, *other.seal_joiner);
        assert_ne!(*base.seal_admitter, *other.seal_admitter);
    }
}

#[test]
fn wire_names_of_join_messages() {
    // Case: the CBOR form of the join choice and of the handshake messages.
    // Expected: join_as is "new_person" or {"my_device": {"code": …}}; messages are
    // externally tagged ({"Hello": {"v": 1, "invite": false}}, "Abort",
    // {"Refused": {code: "WrongPassword", …}}); a Hello without "invite" (a joiner built before
    // invites) reads as invite = false. (release-1.0 added the `invite` field on purpose.)
    use ciborium::Value;
    let v = |x: &dyn Fn() -> Vec<u8>| -> Value { from_cbor(&x()).unwrap() };
    let text = |s: &str| Value::Text(s.into());
    assert_eq!(
        v(&|| to_cbor(&JoinAs::NewPerson).unwrap()),
        text("new_person")
    );
    assert_eq!(
        v(&|| to_cbor(&JoinAs::MyDevice {
            code: "K7Q2-M9XD".into()
        })
        .unwrap()),
        Value::Map(vec![(
            text("my_device"),
            Value::Map(vec![(text("code"), text("K7Q2-M9XD"))])
        )])
    );
    assert_eq!(
        v(&|| to_cbor(&JoinerMsg::Hello {
            v: 1,
            invite: false
        })
        .unwrap()),
        Value::Map(vec![(
            text("Hello"),
            Value::Map(vec![
                (text("v"), Value::from(1u8)),
                (text("invite"), Value::Bool(false))
            ])
        )])
    );
    assert_eq!(
        v(&|| to_cbor(&JoinerMsg::Hello { v: 1, invite: true }).unwrap()),
        Value::Map(vec![(
            text("Hello"),
            Value::Map(vec![
                (text("v"), Value::from(1u8)),
                (text("invite"), Value::Bool(true))
            ])
        )])
    );
    let old_hello = to_cbor(&Value::Map(vec![(
        text("Hello"),
        Value::Map(vec![(text("v"), Value::from(1u8))]),
    )]))
    .unwrap();
    assert!(matches!(
        from_cbor::<JoinerMsg>(&old_hello).unwrap(),
        JoinerMsg::Hello {
            v: 1,
            invite: false
        }
    ));
    assert_eq!(v(&|| to_cbor(&JoinerMsg::Abort).unwrap()), text("Abort"));
    assert_eq!(
        v(&|| to_cbor(&AdmitterMsg::Refused {
            code: RefuseCode::WrongPassword,
            retry_after_secs: 0
        })
        .unwrap()),
        Value::Map(vec![(
            text("Refused"),
            Value::Map(vec![
                (text("code"), text("WrongPassword")),
                (text("retry_after_secs"), Value::from(0u8))
            ])
        )])
    );
}

// ================================================================== undisturbed joins: accounting and outcome details

#[tokio::test]
async fn a_successful_join_leaves_no_failure_behind() {
    // Case: one join with the right password through the relay (nothing modified).
    // Expected: both sides succeed; one entry is persisted; the limiter holds 0 failures.
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let r = relayed(&f, &phone, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    let out = r.joiner.unwrap();
    let adm = r.admitter.unwrap();
    assert_eq!(r.persisted, vec![adm.new_entry.clone()]);
    assert_eq!(out.log, [f.log.clone(), vec![adm.new_entry]].concat());
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn a_wrong_password_costs_exactly_one_attempt() {
    // Case: one join with a wrong password.
    // Expected: WrongPassword on both sides; nothing persisted; the limiter holds 1 failure.
    let f = founder();
    let (_, rl) = limiter();
    let r = relayed(&f, &joiner_dev(), WRONG, &rl, &|_, fr| Relay::Pass(fr)).await;
    assert_eq!(r.joiner.unwrap_err(), CoreError::WrongPassword);
    assert_eq!(r.admitter.unwrap_err(), CoreError::WrongPassword);
    assert!(r.persisted.is_empty());
    assert_eq!(failures_recorded(&rl), 1);
}

#[tokio::test]
async fn password_comparison_is_exact() {
    // Case: the right password with different letter case, with a trailing space, with a
    // leading space, and empty.
    // Expected: WrongPassword for each (no trimming, no case folding).
    let f = founder();
    for pw in [
        "Correct horse battery",
        "correct horse battery ",
        " correct horse battery",
        "",
    ] {
        let (_, rl) = limiter();
        let r = relayed(&f, &joiner_dev(), pw, &rl, &|_, fr| Relay::Pass(fr)).await;
        assert_eq!(r.joiner.unwrap_err(), CoreError::WrongPassword, "{pw:?}");
        assert_eq!(r.admitter.unwrap_err(), CoreError::WrongPassword, "{pw:?}");
    }
}

#[tokio::test]
async fn join_works_with_a_unicode_password() {
    // Case: a group whose password is CJK text with an emoji; one joiner with the same text.
    // Expected: the join succeeds.
    let mgr = new_manager(1);
    let pw = "密码密码密码密码密码🔑";
    let (config, entry) = mgr
        .create_group_with_params(
            pw,
            "Studio Mac",
            DeviceKind::Mac,
            Hlc::new(1_000, 0),
            KdfParams::INSECURE_TEST,
        )
        .unwrap();
    let f = Founder {
        mgr,
        config,
        log: vec![entry],
    };
    let (_, rl) = limiter();
    let r = relayed(&f, &joiner_dev(), pw, &rl, &|_, fr| Relay::Pass(fr)).await;
    assert_eq!(r.joiner.unwrap().config, f.config);
    assert!(r.admitter.is_ok());
}

#[tokio::test]
async fn names_are_cleaned_on_both_sides() {
    // Case: the joiner calls itself "  Wen's\n iPhone\u{0} " and the admitter "\tStudio Mac\n".
    // Expected: the member is recorded as "Wen's iPhone"; the joiner is told "Studio Mac".
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let ((jtx, jrx), (mut atx, mut arx)) = pair();
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: &rl,
        peer_addr: addr(),
        name: "\tStudio Mac\n",
        now: Hlc::new(2_000, 0),
        persist: None,
        device_code: None,
        invite: None,
        on_invite: None,
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    let (j, a) = tokio::join!(
        run_join(&phone, PW, "  Wen's\n iPhone\u{0} ", jtx, jrx),
        admit(&mut atx, &mut arx, &ctx)
    );
    assert_eq!(j.unwrap().admitter_name, "Studio Mac");
    assert_eq!(a.unwrap().member.name, "Wen's iPhone");
}

#[tokio::test]
async fn a_joiner_with_a_very_long_cjk_or_emoji_name_can_join() {
    // Case: the joining device is named with 64 CJK characters (192 bytes) or 64 emoji
    // (256 bytes).
    // Expected: the join succeeds on both sides; the member's name is cut to what a membership
    // entry may carry (42 CJK characters = 126 bytes; 32 emoji = 128 bytes).
    let f = founder();
    for (raw, want) in [
        ("名".repeat(64), "名".repeat(42)),
        ("📱".repeat(64), "📱".repeat(32)),
    ] {
        let (_, rl) = limiter();
        let phone = joiner_dev();
        let ((jtx, jrx), (atx, arx)) = pair();
        let (j, (a, persisted)) = tokio::join!(
            run_join(&phone, PW, &raw, jtx, jrx),
            run_admit(&f, &rl, atx, arx)
        );
        let adm = a.unwrap_or_else(|e| panic!("admit with a {}-byte name: {e}", raw.len()));
        assert_eq!(adm.member.name, want);
        assert_eq!(persisted.len(), 1);
        let out = j.unwrap_or_else(|e| panic!("join with a {}-byte name: {e}", raw.len()));
        assert!(membership::is_member(&out.log, &phone.device()));
    }
}

#[tokio::test]
async fn every_device_kind_is_recorded() {
    // Case: joiners of each device kind.
    // Expected: the admitted member carries that kind.
    let f = founder();
    for kind in [
        DeviceKind::Mac,
        DeviceKind::Iphone,
        DeviceKind::Ipad,
        DeviceKind::Windows,
        DeviceKind::Android,
        DeviceKind::Other,
    ] {
        let (_, rl) = limiter();
        let phone = joiner_dev();
        let ((mut jtx, mut jrx), (atx, arx)) = pair();
        let (j, (a, _)) = tokio::join!(
            join(
                &mut jtx,
                &mut jrx,
                JoinSecret::Password(PW),
                &phone,
                "D",
                kind,
                JoinAs::NewPerson,
                None,
            ),
            run_admit(&f, &rl, atx, arx)
        );
        j.unwrap();
        assert_eq!(a.unwrap().member.kind, kind);
    }
}

#[tokio::test]
async fn join_and_admit_work_without_a_persist_hook() {
    // Case: AdmitContext.persist = None.
    // Expected: the join succeeds and the new entry is returned in the outcome.
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let ((jtx, jrx), (mut atx, mut arx)) = pair();
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: &rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now: Hlc::new(2_000, 0),
        persist: None,
        device_code: None,
        invite: None,
        on_invite: None,
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    let (j, a) = tokio::join!(
        run_join(&phone, PW, "Phone", jtx, jrx),
        admit(&mut atx, &mut arx, &ctx)
    );
    let adm = a.unwrap();
    assert_eq!(adm.new_entry.hlc, Hlc::new(2_000, 0));
    assert_eq!(adm.new_entry.author, f.mgr.device());
    assert_eq!(j.unwrap().log.last(), Some(&adm.new_entry));
}

#[tokio::test]
async fn a_failing_persist_hook_stops_the_admission_before_the_welcome() {
    // Case: the persist hook returns an error.
    // Expected: admit returns that error; the joiner never gets a welcome (Closed); the
    // attempt is not counted as a wrong password.
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let ((jtx, jrx), (atx, arx)) = pair();
    let persist = |_: &MemberEntry| -> Result<()> { Err(CoreError::Db("disk full".into())) };
    let admit_side = async {
        let (mut atx, mut arx) = (atx, arx);
        let ctx = AdmitContext {
            config: &f.config,
            log: &f.log,
            identity: f.mgr.identity(),
            rate_limiter: &rl,
            peer_addr: addr(),
            name: "Studio Mac",
            now: Hlc::new(2_000, 0),
            persist: Some(&persist),
            device_code: None,
            invite: None,
            on_invite: None,
            shared: None,
            persist_shared: None,
            legacy_people: true,
        };
        let r = admit(&mut atx, &mut arx, &ctx).await;
        drop((atx, arx));
        r
    };
    let (j, a) = tokio::join!(run_join(&phone, PW, "Phone", jtx, jrx), admit_side);
    assert_eq!(a.unwrap_err(), CoreError::Db("disk full".into()));
    assert_eq!(j.unwrap_err(), CoreError::Closed);
    assert_eq!(failures_recorded(&rl), 0);
}

// ================================================================== membership situations at the admitter

#[tokio::test]
async fn a_removed_device_can_join_again_with_the_current_password() {
    // Case: the phone joined (t = 2 000), was removed (t = 2 500, no password change), and
    // joins again with new keys (the admitter's clock is then past the removal).
    // Expected: it is admitted with a new Add entry and is a current member with the new keys.
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let r = relayed(&f, &phone, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    let first = r.admitter.unwrap().new_entry;
    f.log.push(first.clone());
    f.log.push(sign_entry(
        f.mgr.identity(),
        MemberOp::Remove {
            device: phone.device(),
        },
        Hlc::new(2_500, 0),
    ));
    assert!(!membership::is_member(&f.log, &phone.device()));
    let phone_again = joiner_dev();
    let r = relayed(&f, &phone_again, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    let adm = r.admitter.unwrap();
    assert_ne!(adm.new_entry.id, first.id);
    assert!(!adm.member.removed);
    assert_eq!(adm.member.dh_pub, phone_again.dh_pub());
    let out = r.joiner.unwrap();
    assert!(membership::is_member(&out.log, &phone.device()));
    assert_eq!(
        authenticate_member(&out.log, &phone_again.dh_pub()),
        Ok(phone.device())
    );
}

#[tokio::test]
async fn a_device_id_that_is_a_member_with_other_keys_is_refused() {
    // Case: a second device presents the device id of a current member (the founder's, and
    // an already admitted phone's) with its own keys and the right password.
    // Expected: admit fails with Invalid("device id already in use"); the joiner is told the
    // join was refused; nothing is persisted; no failed attempt is counted (the password was
    // right).
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let r = relayed(&f, &phone, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    f.log.push(r.admitter.unwrap().new_entry);
    for id in [f.mgr.device(), phone.device()] {
        let impostor = DeviceIdentity::generate(id);
        let (_, rl) = limiter();
        let r = relayed(&f, &impostor, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
        assert_eq!(
            r.admitter.unwrap_err(),
            CoreError::Invalid("device id already in use".into())
        );
        assert_eq!(r.joiner.unwrap_err(), protocol("join refused"));
        assert!(r.persisted.is_empty());
        assert_eq!(failures_recorded(&rl), 0);
    }
}

#[tokio::test]
async fn an_admitter_that_was_removed_from_the_group_refuses() {
    // Case: the admitting device's own log says it was removed (by another member).
    // Expected: admit fails with NotMember; the joiner is told the join was refused.
    let mut f = founder();
    let (_, rl) = limiter();
    let laptop = DeviceIdentity::generate(DeviceId([3; 16]));
    let r = relayed(&f, &laptop, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    f.log.push(r.admitter.unwrap().new_entry);
    f.log.push(sign_entry(
        &laptop,
        MemberOp::Remove {
            device: f.mgr.device(),
        },
        Hlc::new(3_000, 0),
    ));
    let r = relayed(&f, &joiner_dev(), PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    assert_eq!(r.admitter.unwrap_err(), CoreError::NotMember);
    assert_eq!(r.joiner.unwrap_err(), protocol("join refused"));
    assert!(r.persisted.is_empty());
}

#[tokio::test]
async fn an_admitter_without_a_valid_log_refuses() {
    // Case: the admitter's log is empty.
    // Expected: NotMember on the admitter; "join refused" for the joiner.
    let mut f = founder();
    f.log.clear();
    let (_, rl) = limiter();
    let r = relayed(&f, &joiner_dev(), PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    assert_eq!(r.admitter.unwrap_err(), CoreError::NotMember);
    assert_eq!(r.joiner.unwrap_err(), protocol("join refused"));
}

// A member's log can hold entries that stopped counting after they were accepted (an entry by
// a device whose earlier-dated removal arrived later, see docs/protocol.md §8 O1/O2). Such a
// log must still let the member admit new devices.
#[tokio::test]
async fn an_admitter_whose_log_holds_superseded_entries_can_still_admit() {
    // Case: the admitter accepted a rename by the laptop (t = 3 100) and afterwards the
    // laptop's removal dated t = 3 050; its stored log therefore contains one entry that no
    // longer counts. A new phone joins with the right password.
    // Expected: the join succeeds on both sides; the log the joiner receives holds the four
    // entries that count (founder, laptop's Add, its removal, phone's Add; not the rename),
    // verifies, and lists founder (current), laptop (removed) and phone (current).
    let mut f = founder();
    let (_, rl) = limiter();
    let laptop = DeviceIdentity::generate(DeviceId([3; 16]));
    let r = relayed(&f, &laptop, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    f.log.push(r.admitter.unwrap().new_entry);
    let rename = sign_entry(
        &laptop,
        MemberOp::Rename {
            device: laptop.device(),
            name: "Laptop".into(),
        },
        Hlc::new(3_100, 0),
    );
    let rename_id = rename.id;
    let accepted = membership::accept_members(&f.log, std::slice::from_ref(&rename));
    assert_eq!(accepted, vec![rename]);
    f.log.extend(accepted);
    let removal = sign_entry(
        f.mgr.identity(),
        MemberOp::Remove {
            device: laptop.device(),
        },
        Hlc::new(3_050, 0),
    );
    let accepted = membership::accept_members(&f.log, std::slice::from_ref(&removal));
    assert_eq!(accepted, vec![removal]);
    f.log.extend(accepted);

    let phone = joiner_dev();
    let (_, rl) = limiter();
    let r = relayed(&f, &phone, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    let adm = r.admitter.unwrap();
    assert_eq!(r.persisted, vec![adm.new_entry]);
    let out = r.joiner.expect("the joiner must accept the welcome");
    let st = membership::verify_log(&f.config.group_id, &out.log).unwrap();
    assert!(st.is_member(&f.mgr.device()));
    assert!(st.is_removed(&laptop.device()));
    assert!(st.is_member(&phone.device()));
    // The superseded rename is left out of the welcome; the other four entries are sent.
    assert!(out.log.iter().all(|e| e.id != rename_id));
    assert_eq!(out.log.len(), 4);
    // Leaving it out changes nothing the log means: founder and laptop look the same as in
    // the admitter's full log (the laptop keeps the name from its Add, "Wen's iPhone").
    let full = membership::members(&f.log);
    assert_eq!(st.members[..2], full[..]);
    assert_eq!(st.members[1].name, "Wen's iPhone");
}

#[tokio::test]
async fn a_membership_log_too_large_for_one_frame_is_refused() {
    // Case: the admitter's stored log is larger than a frame can carry (the same valid
    // 128-byte rename entry stored 9 000 times, about 2.7 MiB).
    // Expected: admit fails with Invalid("membership log too large"); the joiner is told the
    // join was refused; nothing is persisted.
    let mut f = founder();
    let rename = sign_entry(
        f.mgr.identity(),
        MemberOp::Rename {
            device: f.mgr.device(),
            name: "n".repeat(128),
        },
        Hlc::new(1_500, 0),
    );
    f.log.extend(std::iter::repeat_n(rename, 9_000));
    let (_, rl) = limiter();
    let r = relayed(&f, &joiner_dev(), PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    assert_eq!(
        r.admitter.unwrap_err(),
        CoreError::Invalid("membership log too large".into())
    );
    assert_eq!(r.joiner.unwrap_err(), protocol("join refused"));
    assert!(r.persisted.is_empty());
}

// ================================================================== messages modified, replaced or dropped in transit

struct Case {
    label: &'static str,
    frame: usize,
    change: Box<dyn Fn(Vec<u8>) -> Relay + Sync>,
    joiner: CoreError,
    /// `None`: the admitter finishes successfully.
    admitter: Option<CoreError>,
    failures: u32,
}

fn case(
    label: &'static str,
    frame: usize,
    change: impl Fn(Vec<u8>) -> Relay + Sync + 'static,
    joiner: CoreError,
    admitter: Option<CoreError>,
    failures: u32,
) -> Case {
    Case {
        label,
        frame,
        change: Box::new(change),
        joiner,
        admitter,
        failures,
    }
}

fn transit_cases(cfg: &GroupConfig) -> Vec<Case> {
    use CoreError::{Closed, WrongPassword};
    let version = || protocol("join protocol version not supported");
    let malformed = || protocol("malformed join message");
    let unexpected = || protocol("unexpected join message");
    let too_large = || protocol("join message too large");
    let pass = Relay::Pass;
    let garbage = || Relay::Pass(b"\xff\xfe not cbor".to_vec());
    let oversized = || Relay::Pass(vec![0x61; 17_000]);
    let foreign_j = foreign_spake_message(cfg, true);
    let foreign_a = foreign_spake_message(cfg, false);
    let challenge_again = to_cbor(&AdmitterMsg::Challenge {
        v: JOIN_VERSION,
        group_id: cfg.group_id,
        epoch: cfg.epoch,
        salt: cfg.salt,
        kdf: cfg.kdf,
        name: "again".into(),
    })
    .unwrap();
    vec![
        // ---- frame 0: Hello (joiner → admitter)
        case(
            "hello: version 2",
            HELLO,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    *m = JoinerMsg::Hello {
                        v: 2,
                        invite: false,
                    }
                }))
            },
            version(),
            Some(version()),
            0,
        ),
        case(
            "hello: version 0",
            HELLO,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    *m = JoinerMsg::Hello {
                        v: 0,
                        invite: false,
                    }
                }))
            },
            version(),
            Some(version()),
            0,
        ),
        case(
            "hello: garbage",
            HELLO,
            move |_| garbage(),
            Closed,
            Some(malformed()),
            0,
        ),
        case(
            "hello: empty frame",
            HELLO,
            move |_| pass(Vec::new()),
            Closed,
            Some(malformed()),
            0,
        ),
        case(
            "hello: replaced by Abort",
            HELLO,
            move |_| pass(to_cbor(&JoinerMsg::Abort).unwrap()),
            Closed,
            Some(unexpected()),
            0,
        ),
        case(
            "hello: 17 000 bytes",
            HELLO,
            move |_| oversized(),
            Closed,
            Some(too_large()),
            0,
        ),
        case(
            "hello: dropped",
            HELLO,
            |_| Relay::Cut,
            Closed,
            Some(Closed),
            0,
        ),
        // ---- frame 1: Challenge (admitter → joiner)
        case(
            "challenge: epoch changed",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { epoch, .. } = m {
                        *epoch += 1;
                    }
                }))
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "challenge: salt changed",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { salt, .. } = m {
                        salt[0] ^= 1;
                    }
                }))
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "challenge: group id changed",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { group_id, .. } = m {
                        group_id[15] ^= 1;
                    }
                }))
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "challenge: admitter name changed",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { name, .. } = m {
                        *name = "Evil Mac".into();
                    }
                }))
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "challenge: KDF memory changed",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { kdf, .. } = m {
                        kdf.m_kib = 128;
                    }
                }))
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "challenge: KDF above the ceiling",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { kdf, .. } = m {
                        kdf.m_kib = 524_289;
                    }
                }))
            },
            protocol("KDF parameters out of range"),
            Some(Closed),
            1,
        ),
        case(
            "challenge: zero KDF passes",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { kdf, .. } = m {
                        kdf.t = 0;
                    }
                }))
            },
            protocol("KDF parameters out of range"),
            Some(Closed),
            1,
        ),
        case(
            "challenge: version 2",
            CHALLENGE,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Challenge { v, .. } = m {
                        *v = 2;
                    }
                }))
            },
            version(),
            Some(Closed),
            1,
        ),
        case(
            "challenge: garbage",
            CHALLENGE,
            move |_| garbage(),
            malformed(),
            Some(Closed),
            1,
        ),
        case(
            "challenge: replaced by a Welcome",
            CHALLENGE,
            move |_| {
                pass(
                    to_cbor(&AdmitterMsg::Welcome {
                        sealed: vec![1; 40],
                    })
                    .unwrap(),
                )
            },
            unexpected(),
            Some(Closed),
            1,
        ),
        case(
            "challenge: 17 000 bytes",
            CHALLENGE,
            move |_| oversized(),
            too_large(),
            Some(Closed),
            1,
        ),
        case(
            "challenge: dropped",
            CHALLENGE,
            |_| Relay::Cut,
            Closed,
            Some(Closed),
            1,
        ),
        // ---- frame 2: joiner's PAKE message
        case(
            "joiner pake: cut to 32 bytes",
            PAKE_J,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    if let JoinerMsg::Pake { msg } = m {
                        msg.truncate(32);
                    }
                }))
            },
            protocol("join refused"),
            Some(protocol("bad PAKE message")),
            1,
        ),
        case(
            "joiner pake: empty",
            PAKE_J,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    if let JoinerMsg::Pake { msg } = m {
                        msg.clear();
                    }
                }))
            },
            protocol("join refused"),
            Some(protocol("bad PAKE message")),
            1,
        ),
        case(
            "joiner pake: replaced by one made with another password",
            PAKE_J,
            {
                let foreign = foreign_j.clone();
                move |_| {
                    pass(
                        to_cbor(&JoinerMsg::Pake {
                            msg: foreign.clone(),
                        })
                        .unwrap(),
                    )
                }
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "joiner pake: replaced by an admitter-side message (wrong role)",
            PAKE_J,
            {
                let foreign = foreign_a.clone();
                move |_| {
                    pass(
                        to_cbor(&JoinerMsg::Pake {
                            msg: foreign.clone(),
                        })
                        .unwrap(),
                    )
                }
            },
            protocol("join refused"),
            Some(protocol("bad PAKE message")),
            1,
        ),
        case(
            "joiner pake: replaced by a second Hello",
            PAKE_J,
            move |_| {
                pass(
                    to_cbor(&JoinerMsg::Hello {
                        v: 1,
                        invite: false,
                    })
                    .unwrap(),
                )
            },
            Closed,
            Some(unexpected()),
            1,
        ),
        case(
            "joiner pake: garbage",
            PAKE_J,
            move |_| garbage(),
            Closed,
            Some(malformed()),
            1,
        ),
        case(
            "joiner pake: 17 000 bytes",
            PAKE_J,
            move |_| oversized(),
            Closed,
            Some(too_large()),
            1,
        ),
        case(
            "joiner pake: dropped",
            PAKE_J,
            |_| Relay::Cut,
            Closed,
            Some(Closed),
            1,
        ),
        // ---- frame 3: admitter's PAKE message and key confirmation
        case(
            "admitter pake: confirmation MAC changed",
            PAKE_A,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Pake { mac, .. } = m {
                        mac[31] ^= 1;
                    }
                }))
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "admitter pake: cut to 32 bytes",
            PAKE_A,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Pake { msg, .. } = m {
                        msg.truncate(32);
                    }
                }))
            },
            protocol("bad PAKE message"),
            Some(WrongPassword),
            1,
        ),
        case(
            "admitter pake: replaced by one made with another password",
            PAKE_A,
            {
                let foreign = foreign_a.clone();
                move |fr| {
                    pass(edit_admitter(&fr, |m| {
                        if let AdmitterMsg::Pake { msg, .. } = m {
                            *msg = foreign.clone();
                        }
                    }))
                }
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "admitter pake: replaced by a joiner-side message (wrong role)",
            PAKE_A,
            {
                let foreign = foreign_j.clone();
                move |fr| {
                    pass(edit_admitter(&fr, |m| {
                        if let AdmitterMsg::Pake { msg, .. } = m {
                            *msg = foreign.clone();
                        }
                    }))
                }
            },
            protocol("bad PAKE message"),
            Some(WrongPassword),
            1,
        ),
        case(
            "admitter pake: replaced by a second Challenge",
            PAKE_A,
            move |_| pass(challenge_again.clone()),
            unexpected(),
            Some(WrongPassword),
            1,
        ),
        case(
            "admitter pake: garbage",
            PAKE_A,
            move |_| garbage(),
            malformed(),
            Some(WrongPassword),
            1,
        ),
        case(
            "admitter pake: dropped",
            PAKE_A,
            |_| Relay::Cut,
            Closed,
            Some(WrongPassword),
            1,
        ),
        // ---- frame 4: joiner's confirmation and sealed info
        case(
            "confirm: MAC changed",
            CONFIRM,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    if let JoinerMsg::Confirm { mac, .. } = m {
                        mac[0] ^= 1;
                    }
                }))
            },
            WrongPassword,
            Some(WrongPassword),
            1,
        ),
        case(
            "confirm: sealed info changed",
            CONFIRM,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    if let JoinerMsg::Confirm { sealed, .. } = m {
                        sealed[5] ^= 1;
                    }
                }))
            },
            Closed,
            Some(sealed_failed()),
            0,
        ),
        case(
            "confirm: sealed info cut short",
            CONFIRM,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    if let JoinerMsg::Confirm { sealed, .. } = m {
                        sealed.truncate(20);
                    }
                }))
            },
            Closed,
            Some(sealed_failed()),
            0,
        ),
        case(
            "confirm: sealed info empty",
            CONFIRM,
            move |fr| {
                pass(edit_joiner(&fr, |m| {
                    if let JoinerMsg::Confirm { sealed, .. } = m {
                        sealed.clear();
                    }
                }))
            },
            Closed,
            Some(sealed_failed()),
            0,
        ),
        case(
            "confirm: replaced by Abort",
            CONFIRM,
            move |_| pass(to_cbor(&JoinerMsg::Abort).unwrap()),
            Closed,
            Some(WrongPassword),
            1,
        ),
        case(
            "confirm: replaced by a Hello",
            CONFIRM,
            move |_| {
                pass(
                    to_cbor(&JoinerMsg::Hello {
                        v: 1,
                        invite: false,
                    })
                    .unwrap(),
                )
            },
            Closed,
            Some(unexpected()),
            1,
        ),
        case(
            "confirm: garbage",
            CONFIRM,
            move |_| garbage(),
            Closed,
            Some(malformed()),
            1,
        ),
        case(
            "confirm: 17 000 bytes",
            CONFIRM,
            move |_| oversized(),
            Closed,
            Some(too_large()),
            1,
        ),
        case(
            "confirm: dropped",
            CONFIRM,
            |_| Relay::Cut,
            Closed,
            Some(WrongPassword),
            1,
        ),
        // ---- frame 5: Welcome (the admitter has already finished)
        case(
            "welcome: sealed payload changed",
            WELCOME,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Welcome { sealed } = m {
                        sealed[10] ^= 1;
                    }
                }))
            },
            sealed_failed(),
            None,
            0,
        ),
        case(
            "welcome: sealed payload cut short",
            WELCOME,
            move |fr| {
                pass(edit_admitter(&fr, |m| {
                    if let AdmitterMsg::Welcome { sealed } = m {
                        sealed.truncate(sealed.len() - 1);
                    }
                }))
            },
            sealed_failed(),
            None,
            0,
        ),
        case(
            "welcome: replaced by Refused(Invalid)",
            WELCOME,
            move |_| {
                pass(
                    to_cbor(&AdmitterMsg::Refused {
                        code: RefuseCode::Invalid,
                        retry_after_secs: 0,
                    })
                    .unwrap(),
                )
            },
            protocol("join refused"),
            None,
            0,
        ),
        case(
            "welcome: garbage",
            WELCOME,
            move |_| garbage(),
            malformed(),
            None,
            0,
        ),
        case("welcome: dropped", WELCOME, |_| Relay::Cut, Closed, None, 0),
    ]
}

#[tokio::test]
async fn a_join_disturbed_in_transit_never_admits_by_mistake() {
    // Case: joiner and admitter both use the right password; one frame of the exchange is
    // modified, replaced or dropped (one table row per frame and kind of change).
    // Expected: the joiner fails with the row's error; the admitter fails with the row's error
    // (or, for the last frame, has already finished: then exactly one entry was persisted);
    // the limiter holds the row's number of failed attempts; nothing is persisted when the
    // admitter fails.
    let f = founder();
    let cases = transit_cases(&f.config);
    assert_eq!(cases.len(), 48);
    for c in cases {
        let (_, rl) = limiter();
        let mutate = |n: usize, fr: Vec<u8>| -> Relay {
            if n == c.frame {
                (c.change)(fr)
            } else {
                Relay::Pass(fr)
            }
        };
        let r = relayed(&f, &joiner_dev(), PW, &rl, &mutate).await;
        assert_eq!(
            r.joiner.as_ref().map(|_| ()).err(),
            Some(&c.joiner),
            "joiner: {}",
            c.label
        );
        assert_eq!(
            r.admitter.as_ref().map(|_| ()).err(),
            c.admitter.as_ref(),
            "admitter: {}",
            c.label
        );
        let want_persisted = usize::from(c.admitter.is_none());
        assert_eq!(r.persisted.len(), want_persisted, "persisted: {}", c.label);
        assert_eq!(failures_recorded(&rl), c.failures, "failures: {}", c.label);
    }
}

// ================================================================== replay

#[tokio::test]
async fn replaying_a_recorded_joiner_does_not_admit_and_costs_an_attempt() {
    // Case: an attacker records a successful join and later replays the joiner's three frames
    // (Hello, PAKE, Confirm) to the same admitter.
    // Expected: the admitter answers the replayed confirmation with Refused(WrongPassword)
    // and fails with WrongPassword (its PAKE share is fresh every time); nothing is
    // persisted; one failed attempt is counted.
    let f = founder();
    let (_, rl) = limiter();
    let tap = Arc::new(Mutex::new(Vec::new()));
    let phone = joiner_dev();
    let (j, a, _) = attempt(&f, &phone, PW, &rl, Some(tap.clone())).await;
    j.unwrap();
    a.unwrap();
    let frames = tap.lock().unwrap().clone();
    assert_eq!(frames.len(), 6);

    let (_, rl) = limiter();
    let ((mut jtx, mut jrx), (atx, arx)) = pair();
    let replay = async {
        let mut replies = Vec::new();
        for n in [HELLO, PAKE_J, CONFIRM] {
            jtx.send(frames[n].clone()).await.unwrap();
            match jrx.recv().await.unwrap() {
                Some(r) => replies.push(from_cbor::<AdmitterMsg>(&r).unwrap()),
                None => break,
            }
        }
        replies
    };
    let ((a, persisted), replies) = tokio::join!(run_admit(&f, &rl, atx, arx), replay);
    assert_eq!(a.unwrap_err(), CoreError::WrongPassword);
    assert!(persisted.is_empty());
    assert_eq!(replies.len(), 3);
    assert!(matches!(replies[0], AdmitterMsg::Challenge { .. }));
    assert!(matches!(replies[1], AdmitterMsg::Pake { .. }));
    assert!(matches!(
        replies[2],
        AdmitterMsg::Refused {
            code: RefuseCode::WrongPassword,
            retry_after_secs: 0
        }
    ));
    assert_eq!(failures_recorded(&rl), 1);
}

#[tokio::test]
async fn replaying_a_recorded_admitter_does_not_convince_a_joiner() {
    // Case: an attacker replays the admitter's recorded frames (Challenge, PAKE + MAC,
    // Welcome) to a new joiner that uses the right password.
    // Expected: the joiner rejects the replayed key confirmation with WrongPassword and sends
    // Abort; it never accepts the old welcome.
    let f = founder();
    let (_, rl) = limiter();
    let tap = Arc::new(Mutex::new(Vec::new()));
    let (j, a, _) = attempt(&f, &joiner_dev(), PW, &rl, Some(tap.clone())).await;
    j.unwrap();
    a.unwrap();
    let frames = tap.lock().unwrap().clone();

    let victim = DeviceIdentity::generate(DeviceId([5; 16]));
    let ((jtx, jrx), (mut atx, mut arx)) = pair();
    let replay = async {
        let mut seen = Vec::new();
        for n in [CHALLENGE, PAKE_A, WELCOME] {
            match arx.recv().await.unwrap() {
                Some(m) => seen.push(from_cbor::<JoinerMsg>(&m).unwrap()),
                None => break,
            }
            if atx.send(frames[n].clone()).await.is_err() {
                break;
            }
        }
        seen
    };
    let (j, seen) = tokio::join!(run_join(&victim, PW, "Victim", jtx, jrx), replay);
    assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    assert_eq!(seen.len(), 3);
    assert!(matches!(
        seen[0],
        JoinerMsg::Hello {
            v: 1,
            invite: false
        }
    ));
    assert!(matches!(seen[1], JoinerMsg::Pake { .. }));
    assert!(matches!(seen[2], JoinerMsg::Abort));
}

// ================================================================== wrong role

#[tokio::test]
async fn two_joiners_talking_to_each_other_fail_cleanly() {
    // Case: both ends run the joiner role (each sends Hello and expects a Challenge).
    // Expected: both fail with Protocol("malformed join message") — a Hello is not a message
    // an admitter sends.
    let a = joiner_dev();
    let b = DeviceIdentity::generate(DeviceId([3; 16]));
    let ((atx, arx), (btx, brx)) = pair();
    let (ra, rb) = tokio::join!(
        run_join(&a, PW, "A", atx, arx),
        run_join(&b, PW, "B", btx, brx)
    );
    assert_eq!(ra.unwrap_err(), protocol("malformed join message"));
    assert_eq!(rb.unwrap_err(), protocol("malformed join message"));
}

#[tokio::test(start_paused = true)]
async fn two_admitters_talking_to_each_other_time_out() {
    // Case: both ends run the admitter role (each waits for a Hello).
    // Expected: both fail with Timeout after 30 s; no attempt is counted.
    let f = founder();
    let (_, rl) = limiter();
    let ((atx, arx), (btx, brx)) = pair();
    // Keep both directions open so that neither side sees the other one give up first.
    let _keep_open = (atx.0.clone(), btx.0.clone());
    let start = tokio::time::Instant::now();
    let ((ra, _), (rb, _)) =
        tokio::join!(run_admit(&f, &rl, atx, arx), run_admit(&f, &rl, btx, brx));
    assert_eq!(ra.unwrap_err(), CoreError::Timeout);
    assert_eq!(rb.unwrap_err(), CoreError::Timeout);
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_secs(30) && waited < Duration::from_secs(31),
        "{waited:?}"
    );
    assert_eq!(failures_recorded(&rl), 0);
}

// ================================================================== a hand-driven joiner against the real admitter

/// The joiner's side up to (not including) its confirmation message.
struct JoinerSide {
    tx: TSender,
    rx: TReceiver,
    th: [u8; 32],
    keys: JoinKeys,
}

/// Plays an honest joiner by hand until both PAKE messages are exchanged and the admitter's
/// confirmation is verified.
async fn joiner_until_confirm(mut tx: TSender, mut rx: TReceiver, password: &str) -> JoinerSide {
    let mut tr = Transcript::new();
    let hello = to_cbor(&JoinerMsg::Hello {
        v: JOIN_VERSION,
        invite: false,
    })
    .unwrap();
    tx.send(hello.clone()).await.unwrap();
    tr.add(&hello);
    let challenge = rx.recv().await.unwrap().unwrap();
    tr.add(&challenge);
    let AdmitterMsg::Challenge {
        group_id,
        epoch,
        salt,
        kdf,
        ..
    } = from_cbor(&challenge).unwrap()
    else {
        panic!("expected a Challenge");
    };
    let w = derive_verifier(password, &salt, kdf).unwrap();
    let (id_j, id_a) = join::spake_ids(&group_id, epoch);
    let (spake, x) =
        Spake2::<Ed25519Group>::start_a_with_rng(&Password::new(w.as_slice()), &id_j, &id_a, OsRng);
    tx.send(to_cbor(&JoinerMsg::Pake { msg: x.clone() }).unwrap())
        .await
        .unwrap();
    tr.add(&x);
    let AdmitterMsg::Pake { msg: y, mac } = from_cbor(&rx.recv().await.unwrap().unwrap()).unwrap()
    else {
        panic!("expected the admitter's PAKE message");
    };
    let k = spake.finish(&y).unwrap();
    tr.add(&y);
    let th = tr.hash();
    let keys = join::derive_keys(&k, &th).unwrap();
    assert_eq!(mac, join::confirm_mac(&keys.confirm_admitter, &th));
    JoinerSide { tx, rx, th, keys }
}

impl JoinerSide {
    /// Sends a correct confirmation MAC with `plain` sealed as the joiner's info.
    async fn confirm_with(&mut self, plain: &[u8]) {
        let sealed = seal_with(&self.keys.seal_joiner, &self.th, plain);
        let mac = join::confirm_mac(&self.keys.confirm_joiner, &self.th);
        self.tx
            .send(to_cbor(&JoinerMsg::Confirm { mac, sealed }).unwrap())
            .await
            .unwrap();
    }

    async fn reply(&mut self) -> Option<AdmitterMsg> {
        self.rx
            .recv()
            .await
            .unwrap()
            .map(|f| from_cbor(&f).unwrap())
    }

    /// Opens a Welcome with the admitter's sealing key.
    fn open_welcome(&self, sealed: &[u8]) -> WelcomeWire {
        from_cbor(&open_with(&self.keys.seal_admitter, &self.th, sealed)).unwrap()
    }
}

/// Runs a hand-driven joiner whose sealed info is built by `make_info`, against the real
/// admitter. Returns the admitter's result, what it persisted and its last reply.
async fn admit_scripted(
    f: &Founder,
    rl: &RateLimiter,
    make_info: impl FnOnce(&[u8; 32]) -> Vec<u8>,
) -> (Result<AdmitOutcome>, Vec<MemberEntry>, Option<AdmitterMsg>) {
    let ((jtx, jrx), (atx, arx)) = pair();
    let script = async {
        let mut side = joiner_until_confirm(jtx, jrx, PW).await;
        let plain = make_info(&side.th);
        side.confirm_with(&plain).await;
        side.reply().await
    };
    let ((a, persisted), reply) = tokio::join!(run_admit(f, rl, atx, arx), script);
    (a, persisted, reply)
}

fn refused_with(reply: &Option<AdmitterMsg>, want: RefuseCode) -> bool {
    matches!(reply, Some(AdmitterMsg::Refused { code, retry_after_secs: 0 }) if *code == want)
}

#[tokio::test]
async fn a_hand_driven_joiner_following_the_specification_is_admitted() {
    // Case: a joiner implemented from docs/protocol.md (own transcript, key schedule, sealing)
    // sends a correct JoinerInfo with join_as = "new_person".
    // Expected: the admitter admits it as a new person; the Welcome opens with the admitter's
    // sealing key and holds the configuration and a log ending with the new Add entry.
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let ((jtx, jrx), (atx, arx)) = pair();
    let script = async {
        let mut side = joiner_until_confirm(jtx, jrx, PW).await;
        let info = info_for(&phone, &side.th, "Hand Phone", Some(JoinAs::NewPerson));
        side.confirm_with(&to_cbor(&info).unwrap()).await;
        let Some(AdmitterMsg::Welcome { sealed }) = side.reply().await else {
            panic!("expected a Welcome");
        };
        side.open_welcome(&sealed)
    };
    let ((a, persisted), welcome) = tokio::join!(run_admit(&f, &rl, atx, arx), script);
    let adm = a.unwrap();
    assert_eq!(adm.member.device, phone.device());
    assert_eq!(adm.member.name, "Hand Phone");
    assert_eq!(adm.member.person, phone.device());
    assert_eq!(persisted, vec![adm.new_entry.clone()]);
    assert_eq!(welcome.config, f.config);
    assert_eq!(welcome.log, [f.log.clone(), vec![adm.new_entry]].concat());
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn a_joiner_built_before_teams_becomes_a_new_person() {
    // Case: the sealed JoinerInfo has no join_as field (older app version).
    // Expected: admitted; the member's person is the device itself.
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let (a, _, reply) = admit_scripted(&f, &rl, |th| {
        to_cbor(&info_for(&phone, th, "Old Phone", None)).unwrap()
    })
    .await;
    assert_eq!(a.unwrap().member.person, phone.device());
    assert!(matches!(reply, Some(AdmitterMsg::Welcome { .. })));
}

#[tokio::test]
async fn a_bad_proof_of_possession_is_refused() {
    // Case: the JoinerInfo's proof is (a) a signature over the wrong transcript, (b) made
    // with another device's key, (c) empty, (d) 63 bytes long.
    // Expected: admit fails with Invalid("joiner key proof failed"); the joiner receives
    // Refused(Invalid); nothing is persisted. No failed attempt is counted (the password was
    // proven).
    let f = founder();
    let phone = joiner_dev();
    let other = DeviceIdentity::generate(DeviceId([8; 16]));
    for variant in ["wrong transcript", "other key", "empty", "63 bytes"] {
        let (_, rl) = limiter();
        let (a, persisted, reply) = admit_scripted(&f, &rl, |th| {
            let mut info = info_for(&phone, th, "Phone", Some(JoinAs::NewPerson));
            info.pop = match variant {
                "wrong transcript" => pop_for(&phone, &[0u8; 32]),
                "other key" => pop_for(&other, th),
                "empty" => Vec::new(),
                _ => info.pop[..63].to_vec(),
            };
            to_cbor(&info).unwrap()
        })
        .await;
        assert_eq!(
            a.unwrap_err(),
            CoreError::Invalid("joiner key proof failed".into()),
            "{variant}"
        );
        assert!(refused_with(&reply, RefuseCode::Invalid), "{variant}");
        assert!(persisted.is_empty(), "{variant}");
        assert_eq!(failures_recorded(&rl), 0, "{variant}");
    }
}

#[tokio::test]
async fn a_joiner_cannot_claim_a_signing_key_it_does_not_hold() {
    // Case: the JoinerInfo names another device's signing key but carries the joiner's own
    // proof.
    // Expected: Invalid("joiner key proof failed").
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let victim = DeviceIdentity::generate(DeviceId([8; 16]));
    let (a, persisted, reply) = admit_scripted(&f, &rl, |th| {
        let mut info = info_for(&phone, th, "Phone", Some(JoinAs::NewPerson));
        info.sign_pub = victim.sign_pub();
        to_cbor(&info).unwrap()
    })
    .await;
    assert_eq!(
        a.unwrap_err(),
        CoreError::Invalid("joiner key proof failed".into())
    );
    assert!(refused_with(&reply, RefuseCode::Invalid));
    assert!(persisted.is_empty());
}

#[tokio::test]
async fn a_joiner_cannot_reuse_a_members_noise_key() {
    // Case: a new device id presents the founder's Noise key as its own.
    // Expected: Invalid("joiner cannot be added") — a Noise key identifies exactly one member;
    // the joiner receives Refused(Invalid); nothing is persisted.
    let f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let founder_dh = f.mgr.identity().dh_pub();
    let (a, persisted, reply) = admit_scripted(&f, &rl, |th| {
        let mut info = info_for(&phone, th, "Phone", Some(JoinAs::NewPerson));
        info.dh_pub = founder_dh;
        to_cbor(&info).unwrap()
    })
    .await;
    assert_eq!(
        a.unwrap_err(),
        CoreError::Invalid("joiner cannot be added".into())
    );
    assert!(refused_with(&reply, RefuseCode::Invalid));
    assert!(persisted.is_empty());
}

#[tokio::test]
async fn sealed_joiner_info_that_is_not_valid_cbor_is_a_protocol_error() {
    // Case: the sealed payload opens correctly but is garbage, or lacks the device field.
    // Expected: Protocol("malformed joiner info"); the connection is closed without a reply.
    let f = founder();
    let phone = joiner_dev();
    for variant in ["garbage", "missing device"] {
        let (_, rl) = limiter();
        let (a, persisted, reply) = admit_scripted(&f, &rl, |th| match variant {
            "garbage" => b"\xff\xff".to_vec(),
            _ => {
                let v: ciborium::Value =
                    from_cbor(&to_cbor(&info_for(&phone, th, "P", None)).unwrap()).unwrap();
                let m: Vec<_> = v
                    .as_map()
                    .unwrap()
                    .iter()
                    .filter(|(k, _)| k.as_text() != Some("device"))
                    .cloned()
                    .collect();
                to_cbor(&ciborium::Value::Map(m)).unwrap()
            }
        })
        .await;
        assert_eq!(
            a.unwrap_err(),
            protocol("malformed joiner info"),
            "{variant}"
        );
        assert!(reply.is_none(), "{variant}");
        assert!(persisted.is_empty(), "{variant}");
    }
}

#[tokio::test]
async fn my_device_code_table() {
    // Case: a hand-driven joiner asks to join as "my device" with a code; the admitter's code
    // check accepts only "K7Q2M9XD".
    // Expected: the right code (also with surrounding spaces) → admitted as the admitter's
    // person; a wrong, empty or differently-cased code → WrongDeviceCode on the admitter and
    // Refused(WrongDeviceCode) for the joiner, nothing persisted.
    let f = founder();
    let check = |c: &str| c == "K7Q2M9XD";
    let rows = [
        ("K7Q2M9XD", true),
        ("  K7Q2M9XD\n", true),
        ("K7Q2M9XE", false),
        ("k7q2m9xd", false),
        ("", false),
    ];
    for (code, ok) in rows {
        let (_, rl) = limiter();
        let phone = joiner_dev();
        let ((jtx, jrx), (atx, arx)) = pair();
        let script = async {
            let mut side = joiner_until_confirm(jtx, jrx, PW).await;
            let info = info_for(
                &phone,
                &side.th,
                "Second Mac",
                Some(JoinAs::MyDevice { code: code.into() }),
            );
            side.confirm_with(&to_cbor(&info).unwrap()).await;
            side.reply().await
        };
        let admit_side = async {
            let (mut atx, mut arx) = (atx, arx);
            let ctx = AdmitContext {
                config: &f.config,
                log: &f.log,
                identity: f.mgr.identity(),
                rate_limiter: &rl,
                peer_addr: addr(),
                name: "Studio Mac",
                now: Hlc::new(2_000, 0),
                persist: None,
                device_code: Some(&check),
                invite: None,
                on_invite: None,
                shared: None,
                persist_shared: None,
                legacy_people: true,
            };
            let r = admit(&mut atx, &mut arx, &ctx).await;
            drop((atx, arx));
            r
        };
        let (a, reply) = tokio::join!(admit_side, script);
        if ok {
            assert_eq!(a.unwrap().member.person, f.mgr.device(), "code {code:?}");
            assert!(
                matches!(reply, Some(AdmitterMsg::Welcome { .. })),
                "code {code:?}"
            );
        } else {
            assert_eq!(a.unwrap_err(), CoreError::WrongDeviceCode, "code {code:?}");
            assert!(
                refused_with(&reply, RefuseCode::WrongDeviceCode),
                "code {code:?}"
            );
        }
    }
}

#[tokio::test]
async fn locked_out_address_is_refused_at_the_hello_with_the_waiting_time() {
    // Case: the address already has 5 failures; a hand-driven joiner sends Hello.
    // Expected: the only reply is Refused(TooManyAttempts, 300 s) and admit fails with
    // TooManyAttempts { 300 }; no challenge (salt, group id) is revealed.
    let f = founder();
    let (_, rl) = limiter();
    for _ in 0..5 {
        rl.begin(addr()).unwrap();
    }
    let ((mut jtx, mut jrx), (atx, arx)) = pair();
    let script = async {
        jtx.send(
            to_cbor(&JoinerMsg::Hello {
                v: JOIN_VERSION,
                invite: false,
            })
            .unwrap(),
        )
        .await
        .unwrap();
        let first: AdmitterMsg = from_cbor(&jrx.recv().await.unwrap().unwrap()).unwrap();
        let second = jrx.recv().await.unwrap();
        (first, second)
    };
    let ((a, _), (first, second)) = tokio::join!(run_admit(&f, &rl, atx, arx), script);
    assert_eq!(
        a.unwrap_err(),
        CoreError::TooManyAttempts {
            retry_after_secs: 300
        }
    );
    assert!(matches!(
        first,
        AdmitterMsg::Refused {
            code: RefuseCode::TooManyAttempts,
            retry_after_secs: 300
        }
    ));
    assert_eq!(second, None);
}

#[tokio::test(start_paused = true)]
async fn admitter_times_out_at_each_step_after_30_seconds() {
    // Case: a joiner that stops (a) before Hello, (b) after the Challenge, (c) after the
    // admitter's PAKE message — keeping the connection open.
    // Expected: admit fails with Timeout 30 s after its last message; (a) counts no attempt,
    // (b) and (c) count one.
    let f = founder();
    for (stop_after, failures) in [(0usize, 0u32), (1, 1), (2, 1)] {
        let (_, rl) = limiter();
        let ((mut jtx, mut jrx), (atx, arx)) = pair();
        let script = async {
            if stop_after >= 1 {
                jtx.send(
                    to_cbor(&JoinerMsg::Hello {
                        v: JOIN_VERSION,
                        invite: false,
                    })
                    .unwrap(),
                )
                .await
                .unwrap();
                let challenge = jrx.recv().await.unwrap().unwrap();
                if stop_after >= 2 {
                    let AdmitterMsg::Challenge {
                        group_id, epoch, ..
                    } = from_cbor(&challenge).unwrap()
                    else {
                        panic!("expected a Challenge");
                    };
                    let (id_j, id_a) = join::spake_ids(&group_id, epoch);
                    let (_state, x) = Spake2::<Ed25519Group>::start_a_with_rng(
                        &Password::new(b"whatever"),
                        &id_j,
                        &id_a,
                        OsRng,
                    );
                    jtx.send(to_cbor(&JoinerMsg::Pake { msg: x }).unwrap())
                        .await
                        .unwrap();
                    let _pake = jrx.recv().await.unwrap().unwrap();
                }
            }
            // Stay connected and silent until the admitter gives up.
            let end = jrx.recv().await.unwrap();
            assert_eq!(end, None);
            drop(jtx);
        };
        let start = tokio::time::Instant::now();
        let ((a, persisted), ()) = tokio::join!(run_admit(&f, &rl, atx, arx), script);
        let waited = start.elapsed();
        assert_eq!(
            a.unwrap_err(),
            CoreError::Timeout,
            "stopped after step {stop_after}"
        );
        assert!(
            waited >= Duration::from_secs(30) && waited < Duration::from_secs(31),
            "stopped after step {stop_after}: {waited:?}"
        );
        assert!(persisted.is_empty());
        assert_eq!(
            failures_recorded(&rl),
            failures,
            "stopped after step {stop_after}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn joiner_times_out_when_the_admitter_never_answers_the_hello() {
    // Case: the other side accepts the Hello and stays silent (connection open).
    // Expected: join fails with Timeout after 30 s.
    let phone = joiner_dev();
    let ((jtx, jrx), (_atx, mut arx)) = pair();
    let start = tokio::time::Instant::now();
    let (j, hello) = tokio::join!(run_join(&phone, PW, "Phone", jtx, jrx), arx.recv());
    assert_eq!(j.unwrap_err(), CoreError::Timeout);
    assert!(matches!(
        from_cbor::<JoinerMsg>(&hello.unwrap().unwrap()).unwrap(),
        JoinerMsg::Hello {
            v: 1,
            invite: false
        }
    ));
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_secs(30) && waited < Duration::from_secs(31),
        "{waited:?}"
    );
}

// ================================================================== a hand-driven admitter against the real joiner

#[tokio::test]
async fn refusal_codes_map_to_joiner_errors_at_the_first_step() {
    // Case: the admitter answers the Hello with Refused carrying each code.
    // Expected: TooManyAttempts{77} → TooManyAttempts{77}; NoGroup → NoGroup; Version →
    // Protocol("join protocol version not supported"); WrongPassword → WrongPassword;
    // Invalid → Protocol("join refused"); WrongDeviceCode → WrongDeviceCode.
    let rows = [
        (
            RefuseCode::TooManyAttempts,
            77u64,
            CoreError::TooManyAttempts {
                retry_after_secs: 77,
            },
        ),
        (RefuseCode::NoGroup, 0, CoreError::NoGroup),
        (
            RefuseCode::Version,
            0,
            protocol("join protocol version not supported"),
        ),
        (RefuseCode::WrongPassword, 0, CoreError::WrongPassword),
        (RefuseCode::Invalid, 0, protocol("join refused")),
        (RefuseCode::WrongDeviceCode, 0, CoreError::WrongDeviceCode),
    ];
    for (code, retry_after_secs, want) in rows {
        let phone = joiner_dev();
        let ((jtx, jrx), (mut atx, mut arx)) = pair();
        let script = async {
            let _hello = arx.recv().await.unwrap().unwrap();
            atx.send(
                to_cbor(&AdmitterMsg::Refused {
                    code,
                    retry_after_secs,
                })
                .unwrap(),
            )
            .await
            .unwrap();
        };
        let (j, ()) = tokio::join!(run_join(&phone, PW, "Phone", jtx, jrx), script);
        assert_eq!(j.unwrap_err(), want, "{code:?}");
    }
}

/// The admitter's side after the joiner's confirmation was received and checked.
struct AdmitterSide {
    tx: TSender,
    rx: TReceiver,
    th: [u8; 32],
    keys: JoinKeys,
    info: InfoWire,
}

/// Plays an honest admitter by hand (with `cfg`'s verifier) up to the joiner's confirmation.
async fn admitter_until_confirm(
    mut tx: TSender,
    mut rx: TReceiver,
    cfg: &GroupConfig,
    name: &str,
) -> AdmitterSide {
    let mut tr = Transcript::new();
    let hello = rx.recv().await.unwrap().unwrap();
    tr.add(&hello);
    let challenge = to_cbor(&AdmitterMsg::Challenge {
        v: JOIN_VERSION,
        group_id: cfg.group_id,
        epoch: cfg.epoch,
        salt: cfg.salt,
        kdf: cfg.kdf,
        name: name.into(),
    })
    .unwrap();
    tx.send(challenge.clone()).await.unwrap();
    tr.add(&challenge);
    let JoinerMsg::Pake { msg: x } = from_cbor(&rx.recv().await.unwrap().unwrap()).unwrap() else {
        panic!("expected the joiner's PAKE message");
    };
    let (id_j, id_a) = join::spake_ids(&cfg.group_id, cfg.epoch);
    let (spake, y) = Spake2::<Ed25519Group>::start_b_with_rng(
        &Password::new(cfg.password_verifier.as_slice()),
        &id_j,
        &id_a,
        OsRng,
    );
    let k = spake.finish(&x).unwrap();
    tr.add(&x);
    tr.add(&y);
    let th = tr.hash();
    let keys = join::derive_keys(&k, &th).unwrap();
    tx.send(
        to_cbor(&AdmitterMsg::Pake {
            msg: y,
            mac: join::confirm_mac(&keys.confirm_admitter, &th),
        })
        .unwrap(),
    )
    .await
    .unwrap();
    let JoinerMsg::Confirm { mac, sealed } = from_cbor(&rx.recv().await.unwrap().unwrap()).unwrap()
    else {
        panic!("expected the joiner's confirmation");
    };
    assert_eq!(mac, join::confirm_mac(&keys.confirm_joiner, &th));
    let info: InfoWire = from_cbor(&open_with(&keys.seal_joiner, &th, &sealed)).unwrap();
    AdmitterSide {
        tx,
        rx,
        th,
        keys,
        info,
    }
}

impl AdmitterSide {
    async fn send_welcome(&mut self, config: &GroupConfig, log: &[MemberEntry]) {
        let plain = to_cbor(&WelcomeWire {
            config: config.clone(),
            log: log.to_vec(),
        })
        .unwrap();
        self.send_sealed(&self.keys.seal_admitter.clone(), &self.th.clone(), &plain)
            .await;
    }

    async fn send_sealed(&mut self, key: &[u8; 32], aad: &[u8], plain: &[u8]) {
        let sealed = seal_with(key, aad, plain);
        self.tx
            .send(to_cbor(&AdmitterMsg::Welcome { sealed }).unwrap())
            .await
            .unwrap();
    }

    /// The founder's signed Add for the joiner, as an honest admitter would write it.
    fn add_entry(&self, f: &Founder) -> MemberEntry {
        sign_entry(
            f.mgr.identity(),
            MemberOp::Add {
                device: self.info.device,
                name: self.info.name.clone(),
                kind: self.info.kind,
                sign_pub: self.info.sign_pub,
                dh_pub: self.info.dh_pub,
                person: Some(self.info.device),
            },
            Hlc::new(2_000, 0),
        )
    }
}

/// Runs the real joiner against a hand-driven admitter that finishes with `finish`.
async fn join_scripted<Fut: std::future::Future<Output = ()>>(
    f: &Founder,
    phone: &DeviceIdentity,
    admitter_name: &str,
    finish: impl FnOnce(AdmitterSide) -> Fut,
) -> Result<JoinOutcome> {
    let ((jtx, jrx), (atx, arx)) = pair();
    let script = async {
        let side = admitter_until_confirm(atx, arx, &f.config, admitter_name).await;
        finish(side).await;
    };
    let (j, ()) = tokio::join!(run_join(phone, PW, "Wen's iPhone", jtx, jrx), script);
    j
}

#[tokio::test]
async fn joiner_seals_exactly_the_specified_info() {
    // Case: an admitter implemented from the specification opens the real joiner's
    // confirmation.
    // Expected: the sealed info opens with the joiner's sealing key and carries the joiner's
    // device id, cleaned name, kind, both public keys, a valid proof of possession over
    // "lp-join-v1 pop" || th, and join_as = new person.
    let f = founder();
    let phone = joiner_dev();
    let ((jtx, jrx), (atx, arx)) = pair();
    let script = async {
        let side = admitter_until_confirm(atx, arx, &f.config, "Studio Mac").await;
        (side.info.clone(), side.th)
    };
    let (_j, (info, th)) = tokio::join!(run_join(&phone, PW, " Wen's\tiPhone ", jtx, jrx), script);
    assert_eq!(info.device, phone.device());
    assert_eq!(info.name, "Wen'siPhone");
    assert_eq!(info.kind, DeviceKind::Iphone);
    assert_eq!(info.sign_pub, phone.sign_pub());
    assert_eq!(info.dh_pub, phone.dh_pub());
    assert_eq!(info.join_as, Some(JoinAs::NewPerson));
    let mut msg = b"lp-join-v1 pop".to_vec();
    msg.extend_from_slice(&th);
    assert!(crate::identity::verify_signature(
        &phone.sign_pub(),
        &msg,
        &info.pop
    ));
}

#[tokio::test]
async fn a_correct_welcome_from_a_hand_driven_admitter_is_accepted() {
    // Case: the hand-driven admitter (named "\u{7}Studio\nMac ") sends the configuration and
    // the log with a founder-signed Add for the joiner.
    // Expected: join returns that configuration and log, and the cleaned name "StudioMac".
    let f = &founder();
    let phone = joiner_dev();
    let expected_log = &std::sync::Mutex::new(Vec::new());
    let out = join_scripted(f, &phone, "\u{7}Studio\nMac ", |mut side| async move {
        let log = [f.log.clone(), vec![side.add_entry(f)]].concat();
        *expected_log.lock().unwrap() = log.clone();
        side.send_welcome(&f.config, &log).await;
    })
    .await
    .unwrap();
    assert_eq!(out.config, f.config);
    assert_eq!(out.log, *expected_log.lock().unwrap());
    assert_eq!(out.admitter_name, "StudioMac");
}

#[tokio::test]
async fn welcome_that_does_not_match_the_challenge_is_rejected() {
    // Case: the welcome's configuration differs from the challenge in group id, epoch, salt or
    // KDF parameters.
    // Expected: Protocol("welcome does not match the challenge") for each.
    let f = &founder();
    for field in ["group_id", "epoch", "salt", "kdf"] {
        let phone = joiner_dev();
        let r = join_scripted(f, &phone, "Mac", |mut side| async move {
            let mut cfg = f.config.clone();
            match field {
                "group_id" => cfg.group_id[0] ^= 1,
                "epoch" => cfg.epoch += 1,
                "salt" => cfg.salt[0] ^= 1,
                _ => cfg.kdf.t += 1,
            }
            let log = [f.log.clone(), vec![side.add_entry(f)]].concat();
            side.send_welcome(&cfg, &log).await;
        })
        .await;
        assert_eq!(
            r.unwrap_err(),
            protocol("welcome does not match the challenge"),
            "{field}"
        );
    }
}

#[tokio::test]
async fn welcome_with_another_verifier_is_rejected() {
    // Case: the welcome's configuration carries a password verifier that is not the one the
    // joiner derived from its password.
    // Expected: Protocol("welcome has a different verifier").
    let f = &founder();
    let phone = joiner_dev();
    let r = join_scripted(f, &phone, "Mac", |mut side| async move {
        let mut cfg = f.config.clone();
        cfg.password_verifier[31] ^= 1;
        let log = [f.log.clone(), vec![side.add_entry(f)]].concat();
        side.send_welcome(&cfg, &log).await;
    })
    .await;
    assert_eq!(r.unwrap_err(), protocol("welcome has a different verifier"));
}

#[tokio::test]
async fn welcome_log_table() {
    // Case: the welcome's log (a) lacks the joiner, (b) adds the joiner with another signing
    // key, (c) with another Noise key, (d) adds and then removes the joiner, (e) is empty,
    // (f) belongs to another group, (g) contains an entry with a broken signature.
    // Expected: (a)–(d) Protocol("welcome log does not admit this device"); (e), (f)
    // Corrupt("membership log has the wrong founder"); (g) Corrupt("membership log has
    // invalid entries").
    let f = &founder();
    let not_admitted = protocol("welcome log does not admit this device");
    let wrong_founder = CoreError::Corrupt("membership log has the wrong founder".into());
    let invalid = CoreError::Corrupt("membership log has invalid entries".into());
    let rows = [
        ("joiner missing", not_admitted.clone()),
        ("other signing key", not_admitted.clone()),
        ("other noise key", not_admitted.clone()),
        ("added then removed", not_admitted),
        ("empty log", wrong_founder.clone()),
        ("log of another group", wrong_founder),
        ("entry with a broken signature", invalid),
    ];
    for (variant, want) in rows {
        let phone = joiner_dev();
        let stranger = DeviceIdentity::generate(DeviceId([8; 16]));
        let r = join_scripted(f, &phone, "Mac", |mut side| async move {
            let founder_id = f.mgr.identity();
            let add_with = |sign_pub: Key32, dh_pub: Key32| {
                sign_entry(
                    founder_id,
                    MemberOp::Add {
                        device: side.info.device,
                        name: "P".into(),
                        kind: DeviceKind::Iphone,
                        sign_pub,
                        dh_pub,
                        person: Some(side.info.device),
                    },
                    Hlc::new(2_000, 0),
                )
            };
            let good = side.add_entry(f);
            let log: Vec<MemberEntry> = match variant {
                "joiner missing" => f.log.clone(),
                "other signing key" => [
                    f.log.clone(),
                    vec![add_with(stranger.sign_pub(), side.info.dh_pub)],
                ]
                .concat(),
                "other noise key" => [
                    f.log.clone(),
                    vec![add_with(side.info.sign_pub, stranger.dh_pub())],
                ]
                .concat(),
                "added then removed" => [
                    f.log.clone(),
                    vec![
                        good,
                        sign_entry(
                            founder_id,
                            MemberOp::Remove {
                                device: side.info.device,
                            },
                            Hlc::new(2_001, 0),
                        ),
                    ],
                ]
                .concat(),
                "empty log" => Vec::new(),
                "log of another group" => {
                    let other = founder();
                    let add = sign_entry(
                        other.mgr.identity(),
                        MemberOp::Add {
                            device: side.info.device,
                            name: "P".into(),
                            kind: DeviceKind::Iphone,
                            sign_pub: side.info.sign_pub,
                            dh_pub: side.info.dh_pub,
                            person: Some(side.info.device),
                        },
                        Hlc::new(2_000, 0),
                    );
                    [other.log.clone(), vec![add]].concat()
                }
                _ => {
                    let mut broken = sign_entry(
                        founder_id,
                        MemberOp::PasswordChanged { epoch: 1 },
                        Hlc::new(2_001, 0),
                    );
                    broken.sig[0] ^= 1;
                    [f.log.clone(), vec![good, broken]].concat()
                }
            };
            side.send_welcome(&f.config, &log).await;
        })
        .await;
        assert_eq!(r.unwrap_err(), want, "{variant}");
    }
}

#[tokio::test]
async fn welcome_sealing_table() {
    // Case: the welcome is sealed (a) with the joiner's sealing key instead of the
    // admitter's, (b) with other associated data than the transcript hash, (c) correctly but
    // containing garbage instead of CBOR.
    // Expected: (a), (b) Crypto("join message failed authentication"); (c)
    // Protocol("malformed welcome").
    let f = &founder();
    let rows = [
        ("wrong key", sealed_failed()),
        ("wrong associated data", sealed_failed()),
        ("garbage plaintext", protocol("malformed welcome")),
    ];
    for (variant, want) in rows {
        let phone = joiner_dev();
        let r = join_scripted(f, &phone, "Mac", |mut side| async move {
            let log = [f.log.clone(), vec![side.add_entry(f)]].concat();
            let plain = to_cbor(&WelcomeWire {
                config: f.config.clone(),
                log,
            })
            .unwrap();
            let th = side.th;
            match variant {
                "wrong key" => {
                    let key = *side.keys.seal_joiner;
                    side.send_sealed(&key, &th, &plain).await
                }
                "wrong associated data" => {
                    let key = *side.keys.seal_admitter;
                    side.send_sealed(&key, &[0u8; 32], &plain).await
                }
                _ => {
                    let key = *side.keys.seal_admitter;
                    side.send_sealed(&key, &th, b"\xff\xfe").await
                }
            }
        })
        .await;
        assert_eq!(r.unwrap_err(), want, "{variant}");
    }
}

#[tokio::test]
async fn last_step_reply_table() {
    // Case: instead of a Welcome the admitter sends (a) Refused(WrongDeviceCode),
    // (b) Refused(TooManyAttempts, 12), (c) a second Challenge, (d) a frame larger than
    // MAX_FRAME_BYTES, (e) nothing and closes.
    // Expected: (a) WrongDeviceCode; (b) TooManyAttempts{12}; (c) Protocol("unexpected join
    // message"); (d) Protocol("join message too large"); (e) Closed.
    let f = founder();
    let rows = [
        ("refused: wrong device code", CoreError::WrongDeviceCode),
        (
            "refused: too many attempts",
            CoreError::TooManyAttempts {
                retry_after_secs: 12,
            },
        ),
        ("a second challenge", protocol("unexpected join message")),
        ("oversized frame", protocol("join message too large")),
        ("closed", CoreError::Closed),
    ];
    for (variant, want) in rows {
        let phone = joiner_dev();
        let r = join_scripted(&f, &phone, "Mac", |mut side| async move {
            let frame = match variant {
                "refused: wrong device code" => to_cbor(&AdmitterMsg::Refused {
                    code: RefuseCode::WrongDeviceCode,
                    retry_after_secs: 0,
                })
                .unwrap(),
                "refused: too many attempts" => to_cbor(&AdmitterMsg::Refused {
                    code: RefuseCode::TooManyAttempts,
                    retry_after_secs: 12,
                })
                .unwrap(),
                "a second challenge" => to_cbor(&AdmitterMsg::Challenge {
                    v: JOIN_VERSION,
                    group_id: f.config.group_id,
                    epoch: f.config.epoch,
                    salt: f.config.salt,
                    kdf: f.config.kdf,
                    name: "Mac".into(),
                })
                .unwrap(),
                "oversized frame" => vec![0u8; MAX_FRAME_BYTES + 1],
                _ => return,
            };
            side.tx.send(frame).await.unwrap();
            // Wait until the joiner has read the frame and gone away.
            let _ = side.rx.recv().await;
        })
        .await;
        assert_eq!(r.unwrap_err(), want, "{variant}");
    }
}

#[tokio::test]
async fn refusal_instead_of_the_admitters_pake_message_is_reported() {
    // Case: after the joiner's PAKE message the admitter answers Refused(Invalid) or
    // Refused(TooManyAttempts, 9).
    // Expected: Protocol("join refused") and TooManyAttempts{9}.
    let f = founder();
    let rows = [
        (RefuseCode::Invalid, 0u64, protocol("join refused")),
        (
            RefuseCode::TooManyAttempts,
            9,
            CoreError::TooManyAttempts {
                retry_after_secs: 9,
            },
        ),
    ];
    for (code, retry_after_secs, want) in rows {
        let phone = joiner_dev();
        let ((jtx, jrx), (mut atx, mut arx)) = pair();
        let script = async {
            let _hello = arx.recv().await.unwrap().unwrap();
            atx.send(
                to_cbor(&AdmitterMsg::Challenge {
                    v: JOIN_VERSION,
                    group_id: f.config.group_id,
                    epoch: f.config.epoch,
                    salt: f.config.salt,
                    kdf: f.config.kdf,
                    name: "Mac".into(),
                })
                .unwrap(),
            )
            .await
            .unwrap();
            let _pake = arx.recv().await.unwrap().unwrap();
            atx.send(
                to_cbor(&AdmitterMsg::Refused {
                    code,
                    retry_after_secs,
                })
                .unwrap(),
            )
            .await
            .unwrap();
        };
        let (j, ()) = tokio::join!(run_join(&phone, PW, "Phone", jtx, jrx), script);
        assert_eq!(j.unwrap_err(), want, "{code:?}");
    }
}

// ================================================================== joining with a one-time invite code

const CODE: &str = "K7Q2M9XD";

fn invite(code: &str, my_device: bool) -> InviteSecret {
    InviteSecret {
        code: code.into(),
        my_device,
    }
}

struct InviteRun {
    joiner: Result<JoinOutcome>,
    admitter: Result<AdmitOutcome>,
    /// In order: "persist" when the persist hook ran, "invite true/false" for each
    /// `on_invite` call, "code <c>" for each device-code check.
    events: Vec<String>,
}

impl InviteRun {
    fn invite_calls(&self) -> Vec<&str> {
        self.events
            .iter()
            .filter(|e| e.starts_with("invite"))
            .map(|e| e.as_str())
            .collect()
    }
}

/// The real joiner (with `secret`) against the real admitter showing `shown` (with an
/// `on_invite` hook and a device-code check that accepts only "DEVCODE1"), both recording
/// what they are asked to do.
async fn invite_attempt(
    f: &Founder,
    phone: &DeviceIdentity,
    secret: JoinSecret<'_>,
    rl: &RateLimiter,
    shown: Option<&InviteSecret>,
    join_as: JoinAs,
    tap: Option<Arc<Mutex<Vec<Vec<u8>>>>>,
) -> InviteRun {
    let ((mut jtx, mut jrx), (mut atx, mut arx)) = tapped_pair(tap);
    let events = Mutex::new(Vec::<String>::new());
    let persist = |_: &MemberEntry| -> Result<()> {
        events.lock().unwrap().push("persist".into());
        Ok(())
    };
    let on_invite = |ok: bool| events.lock().unwrap().push(format!("invite {ok}"));
    let check = |c: &str| {
        events.lock().unwrap().push(format!("code {c}"));
        c == "DEVCODE1"
    };
    let device_code: DeviceCodeFn<'_> = &check;
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now: Hlc::new(2_000, 0),
        persist: Some(&persist),
        device_code: Some(device_code),
        invite: shown,
        on_invite: Some(&on_invite),
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    let (joiner, admitter) = tokio::join!(
        async {
            let r = join(
                &mut jtx,
                &mut jrx,
                secret,
                phone,
                "Wen's iPad",
                DeviceKind::Iphone,
                join_as,
                None,
            )
            .await;
            drop(jtx);
            r
        },
        async {
            let r = admit(&mut atx, &mut arx, &ctx).await;
            drop(atx);
            r
        }
    );
    let events = events.lock().unwrap().clone();
    InviteRun {
        joiner,
        admitter,
        events,
    }
}

#[test]
fn normalize_code_table() {
    // Case: codes as typed or scanned.
    // Expected: only ASCII letters and digits are kept, upper-cased; everything else (dash,
    // spaces, punctuation, non-ASCII letters and digits) is dropped.
    let rows = [
        ("K7Q2M9XD", "K7Q2M9XD"),
        ("k7q2-m9xd", "K7Q2M9XD"),
        (" K7Q2 M9XD\n", "K7Q2M9XD"),
        ("k7q2_m9xd!", "K7Q2M9XD"),
        ("K7Q2–M9XD", "K7Q2M9XD"), // en dash
        ("ＫＱ２é名", ""),         // full-width letters and digits, accented, CJK
        ("", ""),
        ("----", ""),
    ];
    for (input, want) in rows {
        assert_eq!(normalize_code(input), want, "input {input:?}");
    }
}

#[test]
fn invite_verifier_is_sha256_of_the_labelled_normalized_code() {
    // Case: invite_verifier of "K7Q2M9XD" and of other spellings of it; of another code.
    // Expected: SHA-256("lp-invite-v1 " || "K7Q2M9XD") for every spelling of the same code;
    // a different value for "K7Q2M9XE" and for the empty code; never the password verifier.
    let want: [u8; 32] = Sha256::digest(b"lp-invite-v1 K7Q2M9XD").into();
    for spelling in ["K7Q2M9XD", "k7q2-m9xd", " K7Q2 M9XD "] {
        assert_eq!(*invite_verifier(spelling), want, "{spelling:?}");
    }
    assert_ne!(*invite_verifier("K7Q2M9XE"), want);
    let empty: [u8; 32] = Sha256::digest(b"lp-invite-v1 ").into();
    assert_eq!(*invite_verifier(""), empty);
    let f = founder();
    assert_ne!(*invite_verifier(PW), f.config.password_verifier);
}

#[tokio::test]
async fn invite_and_password_combinations() {
    // Case: every combination of what the joiner uses (password, wrong password, the invite
    // code, the code in another spelling, a wrong code, the password typed as a code, the code
    // typed as a password) and what the admitter shows (no invite, an invite for a new person).
    // Expected: (joiner result, admitter result, on_invite calls, failures counted)
    // a password join works whether or not an invite is shown and never touches the invite;
    // an invite join works only with the shown code (any spelling), reports invited = true and
    // uses the invite up once; a wrong code is WrongDeviceCode on both sides and one wrong
    // try; a code join while no invite is shown is refused with WrongDeviceCode before the
    // challenge; a code typed as a password is just a wrong password.
    let shown = invite(CODE, false);
    struct Row {
        label: &'static str,
        secret: JoinSecret<'static>,
        shown: bool,
        joiner: std::result::Result<bool, CoreError>, // Ok(invited)
        admitter: Option<CoreError>,
        calls: &'static [&'static str],
        failures: u32,
    }
    let rows = [
        Row {
            label: "password, no invite shown",
            secret: JoinSecret::Password(PW),
            shown: false,
            joiner: Ok(false),
            admitter: None,
            calls: &[],
            failures: 0,
        },
        Row {
            label: "password while an invite is shown",
            secret: JoinSecret::Password(PW),
            shown: true,
            joiner: Ok(false),
            admitter: None,
            calls: &[],
            failures: 0,
        },
        Row {
            label: "wrong password while an invite is shown",
            secret: JoinSecret::Password(WRONG),
            shown: true,
            joiner: Err(CoreError::WrongPassword),
            admitter: Some(CoreError::WrongPassword),
            calls: &[],
            failures: 1,
        },
        Row {
            label: "the shown code",
            secret: JoinSecret::Invite(CODE),
            shown: true,
            joiner: Ok(true),
            admitter: None,
            calls: &["invite true"],
            failures: 0,
        },
        Row {
            label: "the shown code, typed lower case with a dash",
            secret: JoinSecret::Invite("k7q2-m9xd"),
            shown: true,
            joiner: Ok(true),
            admitter: None,
            calls: &["invite true"],
            failures: 0,
        },
        Row {
            label: "a wrong code",
            secret: JoinSecret::Invite("K7Q2M9XE"),
            shown: true,
            joiner: Err(CoreError::WrongDeviceCode),
            admitter: Some(CoreError::WrongDeviceCode),
            calls: &["invite false"],
            failures: 1,
        },
        Row {
            label: "a prefix of the code",
            secret: JoinSecret::Invite("K7Q2M9X"),
            shown: true,
            joiner: Err(CoreError::WrongDeviceCode),
            admitter: Some(CoreError::WrongDeviceCode),
            calls: &["invite false"],
            failures: 1,
        },
        Row {
            label: "the group password used as a code",
            secret: JoinSecret::Invite(PW),
            shown: true,
            joiner: Err(CoreError::WrongDeviceCode),
            admitter: Some(CoreError::WrongDeviceCode),
            calls: &["invite false"],
            failures: 1,
        },
        Row {
            label: "the code typed as the password",
            secret: JoinSecret::Password(CODE),
            shown: true,
            joiner: Err(CoreError::WrongPassword),
            admitter: Some(CoreError::WrongPassword),
            calls: &[],
            failures: 1,
        },
        Row {
            label: "a code while no invite is shown",
            secret: JoinSecret::Invite(CODE),
            shown: false,
            joiner: Err(CoreError::WrongDeviceCode),
            admitter: Some(CoreError::WrongDeviceCode),
            calls: &[],
            failures: 1,
        },
    ];
    let f = founder();
    for row in rows {
        let (_, rl) = limiter();
        let phone = joiner_dev();
        let r = invite_attempt(
            &f,
            &phone,
            row.secret,
            &rl,
            row.shown.then_some(&shown),
            JoinAs::NewPerson,
            None,
        )
        .await;
        match (&row.joiner, &r.joiner) {
            (Ok(invited), Ok(out)) => {
                assert_eq!(out.invited, *invited, "{}", row.label);
                assert_eq!(out.config, f.config, "{}", row.label);
                assert_eq!(out.admitter_name, "Studio Mac", "{}", row.label);
            }
            (Err(want), Err(got)) => assert_eq!(got, want, "{}", row.label),
            (want, got) => panic!("{}: joiner {got:?}, expected {want:?}", row.label),
        }
        match (&row.admitter, &r.admitter) {
            (None, Ok(a)) => {
                assert_eq!(a.member.person, phone.device(), "{}", row.label);
                assert_eq!(a.member.name, "Wen's iPad", "{}", row.label);
            }
            (Some(want), Err(got)) => assert_eq!(got, want, "{}", row.label),
            (want, got) => panic!("{}: admitter {got:?}, expected {want:?}", row.label),
        }
        assert_eq!(r.invite_calls(), row.calls, "{}", row.label);
        let persisted = r.events.iter().filter(|e| *e == "persist").count();
        assert_eq!(
            persisted,
            usize::from(row.admitter.is_none()),
            "{}",
            row.label
        );
        assert_eq!(failures_recorded(&rl), row.failures, "{}", row.label);
    }
}

#[tokio::test]
async fn the_invite_decides_whose_device_the_joiner_is() {
    // Case: invite joins for each pair of (invite kind: my device / new person) and (the
    // joiner's own join_as: new person / my device with the valid device code / my device
    // with a wrong code).
    // Expected: a "my device" invite makes the joiner the admitter's person, a "new person"
    // invite its own person, whatever join_as says; the device-code check is never consulted
    // and a wrong device code in join_as does not matter.
    let f = founder();
    let join_as_rows = [
        ("new person", JoinAs::NewPerson),
        (
            "my device, valid code",
            JoinAs::MyDevice {
                code: "DEVCODE1".into(),
            },
        ),
        (
            "my device, wrong code",
            JoinAs::MyDevice {
                code: "NOPE".into(),
            },
        ),
    ];
    for my_device in [true, false] {
        for (label, join_as) in join_as_rows.clone() {
            let (_, rl) = limiter();
            let phone = joiner_dev();
            let shown = invite(CODE, my_device);
            let r = invite_attempt(
                &f,
                &phone,
                JoinSecret::Invite(CODE),
                &rl,
                Some(&shown),
                join_as,
                None,
            )
            .await;
            let want = if my_device {
                f.mgr.device()
            } else {
                phone.device()
            };
            let a = r.admitter.unwrap();
            assert_eq!(a.member.person, want, "my_device {my_device}, {label}");
            let out = r.joiner.unwrap();
            let st = membership::derive(&out.log);
            assert_eq!(
                st.person_of(&phone.device()),
                Some(want),
                "my_device {my_device}, {label}"
            );
            assert_eq!(
                r.events,
                vec!["persist".to_string(), "invite true".to_string()],
                "my_device {my_device}, {label}"
            );
        }
    }
}

#[tokio::test]
async fn a_password_join_still_uses_the_device_code_while_an_invite_is_shown() {
    // Case: an invite for a new person is shown; a joiner with the password asks to join as
    // "my device" with the valid device code, then another with a wrong device code.
    // Expected: the valid code makes it the admitter's person (the code is checked once, the
    // invite is untouched); the wrong code is WrongDeviceCode on both sides, nothing is
    // persisted, the invite is untouched, and no failure is counted (the password was right).
    let f = founder();
    let shown = invite(CODE, false);
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let r = invite_attempt(
        &f,
        &phone,
        JoinSecret::Password(PW),
        &rl,
        Some(&shown),
        JoinAs::MyDevice {
            code: "DEVCODE1".into(),
        },
        None,
    )
    .await;
    assert_eq!(r.admitter.unwrap().member.person, f.mgr.device());
    assert!(!r.joiner.unwrap().invited);
    assert_eq!(r.events, ["code DEVCODE1", "persist"]);

    let (_, rl) = limiter();
    let r = invite_attempt(
        &f,
        &joiner_dev(),
        JoinSecret::Password(PW),
        &rl,
        Some(&shown),
        JoinAs::MyDevice {
            code: "NOPE".into(),
        },
        None,
    )
    .await;
    assert_eq!(r.admitter.unwrap_err(), CoreError::WrongDeviceCode);
    assert_eq!(r.joiner.unwrap_err(), CoreError::WrongDeviceCode);
    assert_eq!(r.events, ["code NOPE"]);
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn an_invite_join_sends_the_invite_flag_and_uses_the_invite_up_after_the_welcome() {
    // Case: a successful invite join, all frames recorded.
    // Expected: six frames; the Hello is {v: 1, invite: true}; the persist hook runs before
    // on_invite(true), which is called exactly once; the joiner's log is the founder's log
    // plus the new entry; no failure is left behind.
    let f = founder();
    let (_, rl) = limiter();
    let tap = Arc::new(Mutex::new(Vec::new()));
    let phone = joiner_dev();
    let shown = invite(CODE, false);
    let r = invite_attempt(
        &f,
        &phone,
        JoinSecret::Invite(CODE),
        &rl,
        Some(&shown),
        JoinAs::NewPerson,
        Some(tap.clone()),
    )
    .await;
    let frames = tap.lock().unwrap().clone();
    assert_eq!(frames.len(), 6);
    assert!(matches!(
        from_cbor::<JoinerMsg>(&frames[HELLO]).unwrap(),
        JoinerMsg::Hello { v: 1, invite: true }
    ));
    assert!(matches!(
        from_cbor::<AdmitterMsg>(&frames[WELCOME]).unwrap(),
        AdmitterMsg::Welcome { .. }
    ));
    assert_eq!(r.events, ["persist", "invite true"]);
    let a = r.admitter.unwrap();
    let out = r.joiner.unwrap();
    assert!(out.invited);
    assert_eq!(out.log, [f.log.clone(), vec![a.new_entry]].concat());
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn a_successful_invite_join_clears_earlier_failures_of_the_address() {
    // Case: the address has 3 failed attempts (wrong codes); then the right code.
    // Expected: three on_invite(false), then one on_invite(true); the limiter holds 0
    // failures afterwards.
    let f = founder();
    let (_, rl) = limiter();
    let shown = invite(CODE, false);
    let mut calls = Vec::new();
    for code in ["AAAAAAAA", "BBBBBBBB", "CCCCCCCC", CODE] {
        let r = invite_attempt(
            &f,
            &joiner_dev(),
            JoinSecret::Invite(code),
            &rl,
            Some(&shown),
            JoinAs::NewPerson,
            None,
        )
        .await;
        calls.extend(r.invite_calls().into_iter().map(String::from));
    }
    assert_eq!(
        calls,
        [
            "invite false",
            "invite false",
            "invite false",
            "invite true"
        ]
    );
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn a_locked_out_address_is_refused_before_the_invite_is_looked_at() {
    // Case: the address has 5 failures; a joiner tries the right invite code.
    // Expected: TooManyAttempts { 300 } on both sides; on_invite is not called (the invite is
    // neither used up nor charged a wrong try); nothing persisted.
    let f = founder();
    let (_, rl) = limiter();
    for _ in 0..5 {
        rl.begin(addr()).unwrap();
    }
    let shown = invite(CODE, true);
    let r = invite_attempt(
        &f,
        &joiner_dev(),
        JoinSecret::Invite(CODE),
        &rl,
        Some(&shown),
        JoinAs::NewPerson,
        None,
    )
    .await;
    let locked = CoreError::TooManyAttempts {
        retry_after_secs: 300,
    };
    assert_eq!(r.joiner.unwrap_err(), locked);
    assert_eq!(r.admitter.unwrap_err(), locked);
    assert!(r.events.is_empty());
}

#[tokio::test]
async fn a_code_join_without_a_shown_invite_reveals_no_challenge() {
    // Case: a hand-driven joiner sends Hello { invite: true } to an admitter showing no invite.
    // Expected: the only reply is Refused(WrongDeviceCode, 0), then the connection closes (no
    // challenge, so no salt or group id leaves the device); admit fails with
    // WrongDeviceCode; the attempt counts as one failure.
    let f = founder();
    let (_, rl) = limiter();
    let ((mut jtx, mut jrx), (atx, arx)) = pair();
    let script = async {
        jtx.send(
            to_cbor(&JoinerMsg::Hello {
                v: JOIN_VERSION,
                invite: true,
            })
            .unwrap(),
        )
        .await
        .unwrap();
        let first: AdmitterMsg = from_cbor(&jrx.recv().await.unwrap().unwrap()).unwrap();
        let second = jrx.recv().await.unwrap();
        (first, second)
    };
    let ((a, persisted), (first, second)) = tokio::join!(run_admit(&f, &rl, atx, arx), script);
    assert_eq!(a.unwrap_err(), CoreError::WrongDeviceCode);
    assert!(persisted.is_empty());
    assert!(matches!(
        first,
        AdmitterMsg::Refused {
            code: RefuseCode::WrongDeviceCode,
            retry_after_secs: 0
        }
    ));
    assert_eq!(second, None);
    assert_eq!(failures_recorded(&rl), 1);
}

/// The real admitter showing `shown` against a hand-driven invite joiner that sends Hello
/// and its PAKE message for `code`, then does what `after_pake` says: "close" (go away after
/// the admitter's PAKE reply), or "close before pake" (go away after the Challenge).
async fn invite_joiner_that_leaves(
    f: &Founder,
    rl: &RateLimiter,
    shown: &InviteSecret,
    code: &str,
    before_pake: bool,
) -> (Result<AdmitOutcome>, Vec<bool>) {
    let ((jtx, jrx), (mut atx, mut arx)) = pair();
    let calls = Mutex::new(Vec::new());
    let on_invite = |ok: bool| calls.lock().unwrap().push(ok);
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now: Hlc::new(2_000, 0),
        persist: None,
        device_code: None,
        invite: Some(shown),
        on_invite: Some(&on_invite),
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    let script = async move {
        let (mut jtx, mut jrx) = (jtx, jrx);
        jtx.send(
            to_cbor(&JoinerMsg::Hello {
                v: JOIN_VERSION,
                invite: true,
            })
            .unwrap(),
        )
        .await
        .unwrap();
        let challenge = jrx.recv().await.unwrap().unwrap();
        let AdmitterMsg::Challenge {
            group_id, epoch, ..
        } = from_cbor(&challenge).unwrap()
        else {
            panic!("expected a Challenge");
        };
        if before_pake {
            return;
        }
        let w = invite_verifier(code);
        let (id_j, id_a) = join::spake_ids(&group_id, epoch);
        let (_spake, x) = Spake2::<Ed25519Group>::start_a_with_rng(
            &Password::new(w.as_slice()),
            &id_j,
            &id_a,
            OsRng,
        );
        jtx.send(to_cbor(&JoinerMsg::Pake { msg: x }).unwrap())
            .await
            .unwrap();
        // The admitter's PAKE message and MAC: enough for a guesser to test its guess.
        let _ = jrx.recv().await.unwrap().unwrap();
    };
    let (a, ()) = tokio::join!(
        async {
            let r = admit(&mut atx, &mut arx, &ctx).await;
            drop(atx);
            r
        },
        // The script owns the joiner's ends: returning closes the connection.
        script
    );
    let calls = calls.lock().unwrap().clone();
    (a, calls)
}

#[tokio::test]
async fn a_guesser_that_leaves_after_the_admitters_pake_message_still_costs_a_wrong_try() {
    // Case: an invite joiner sends its PAKE message (right or wrong code), reads the
    // admitter's PAKE message and MAC (which lets it check its guess offline), then closes
    // without confirming.
    // Expected: admit fails with WrongDeviceCode and calls on_invite(false) once, for the
    // right code as well (it cannot tell); one failure is counted.
    let f = founder();
    let shown = invite(CODE, false);
    for code in [CODE, "WRONG000"] {
        let (_, rl) = limiter();
        let (a, calls) = invite_joiner_that_leaves(&f, &rl, &shown, code, false).await;
        assert_eq!(a.unwrap_err(), CoreError::WrongDeviceCode, "{code}");
        assert_eq!(calls, [false], "{code}");
        assert_eq!(failures_recorded(&rl), 1, "{code}");
    }
}

#[tokio::test]
async fn a_joiner_that_leaves_before_its_pake_message_is_not_a_wrong_try() {
    // Case: an invite joiner reads the Challenge and closes before sending its PAKE message.
    // Expected: admit fails with Closed; on_invite is not called (nothing was guessed); the
    // attempt still counts as one failure (counted at the Hello).
    let f = founder();
    let shown = invite(CODE, false);
    let (_, rl) = limiter();
    let (a, calls) = invite_joiner_that_leaves(&f, &rl, &shown, CODE, true).await;
    assert_eq!(a.unwrap_err(), CoreError::Closed);
    assert!(calls.is_empty());
    assert_eq!(failures_recorded(&rl), 1);
}

#[tokio::test]
async fn replaying_a_recorded_invite_join_does_not_admit() {
    // Case: an attacker records a successful invite join and replays the joiner's Hello, PAKE
    // and Confirm frames to the admitter while the same invite is still shown.
    // Expected: Challenge and PAKE replies, then Refused(WrongPassword) for the stale
    // confirmation; admit fails with WrongDeviceCode, calls on_invite(false) once; nothing is
    // persisted; one failure is counted.
    let f = founder();
    let (_, rl) = limiter();
    let tap = Arc::new(Mutex::new(Vec::new()));
    let shown = invite(CODE, false);
    let r = invite_attempt(
        &f,
        &joiner_dev(),
        JoinSecret::Invite(CODE),
        &rl,
        Some(&shown),
        JoinAs::NewPerson,
        Some(tap.clone()),
    )
    .await;
    r.joiner.unwrap();
    let frames = tap.lock().unwrap().clone();

    let (_, rl) = limiter();
    let ((mut jtx, mut jrx), (mut atx, mut arx)) = pair();
    let calls = Mutex::new(Vec::new());
    let on_invite = |ok: bool| calls.lock().unwrap().push(ok);
    let persisted = Mutex::new(0);
    let persist = |_: &MemberEntry| -> Result<()> {
        *persisted.lock().unwrap() += 1;
        Ok(())
    };
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: &rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now: Hlc::new(2_000, 0),
        persist: Some(&persist),
        device_code: None,
        invite: Some(&shown),
        on_invite: Some(&on_invite),
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    let replay = async {
        let mut replies = Vec::new();
        for n in [HELLO, PAKE_J, CONFIRM] {
            jtx.send(frames[n].clone()).await.unwrap();
            match jrx.recv().await.unwrap() {
                Some(r) => replies.push(from_cbor::<AdmitterMsg>(&r).unwrap()),
                None => break,
            }
        }
        drop((jtx, jrx));
        replies
    };
    let (a, replies) = tokio::join!(
        async {
            let r = admit(&mut atx, &mut arx, &ctx).await;
            drop(atx);
            r
        },
        replay
    );
    assert_eq!(a.unwrap_err(), CoreError::WrongDeviceCode);
    assert_eq!(replies.len(), 3);
    assert!(matches!(replies[0], AdmitterMsg::Challenge { .. }));
    assert!(matches!(replies[1], AdmitterMsg::Pake { .. }));
    assert!(matches!(
        replies[2],
        AdmitterMsg::Refused {
            code: RefuseCode::WrongPassword,
            retry_after_secs: 0
        }
    ));
    assert_eq!(*calls.lock().unwrap(), [false]);
    assert_eq!(*persisted.lock().unwrap(), 0);
    assert_eq!(failures_recorded(&rl), 1);
}

#[tokio::test]
async fn an_invite_that_was_used_up_and_withdrawn_admits_no_second_device() {
    // Case: one device joins with the code; the caller withdraws the invite (as on_invite(true)
    // asks); a second device then tries the same code.
    // Expected: the first is admitted; the second gets WrongDeviceCode on both sides with the
    // Hello refused before the challenge, and on_invite is not called again.
    let f = founder();
    let (_, rl) = limiter();
    let shown = invite(CODE, true);
    let first = invite_attempt(
        &f,
        &joiner_dev(),
        JoinSecret::Invite(CODE),
        &rl,
        Some(&shown),
        JoinAs::NewPerson,
        None,
    )
    .await;
    assert_eq!(first.invite_calls(), ["invite true"]);
    first.admitter.unwrap();
    let second = invite_attempt(
        &f,
        &DeviceIdentity::generate(DeviceId([3; 16])),
        JoinSecret::Invite(CODE),
        &rl,
        None,
        JoinAs::NewPerson,
        None,
    )
    .await;
    assert_eq!(second.joiner.unwrap_err(), CoreError::WrongDeviceCode);
    assert_eq!(second.admitter.unwrap_err(), CoreError::WrongDeviceCode);
    assert!(second.events.is_empty());
}

#[tokio::test]
async fn a_right_code_whose_admission_fails_does_not_use_the_invite_up() {
    // Case: the right code, but the joiner's device id is already a member with other keys
    // (the admission check refuses it).
    // Expected: admit fails with Invalid("device id already in use"); the joiner gets
    // Protocol("join refused"); on_invite is not called at all (neither used up nor a wrong
    // try); nothing persisted; no failure counted (the code was right).
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = joiner_dev();
    let r = relayed(&f, &phone, PW, &rl, &|_, fr| Relay::Pass(fr)).await;
    f.log.push(r.admitter.unwrap().new_entry);
    let impostor = DeviceIdentity::generate(phone.device());
    let shown = invite(CODE, false);
    let (_, rl) = limiter();
    let r = invite_attempt(
        &f,
        &impostor,
        JoinSecret::Invite(CODE),
        &rl,
        Some(&shown),
        JoinAs::NewPerson,
        None,
    )
    .await;
    assert_eq!(
        r.admitter.unwrap_err(),
        CoreError::Invalid("device id already in use".into())
    );
    assert_eq!(r.joiner.unwrap_err(), protocol("join refused"));
    assert!(r.events.is_empty());
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn a_failing_persist_hook_does_not_use_the_invite_up() {
    // Case: an invite join with the right code whose persist hook fails.
    // Expected: admit returns the hook's error; the joiner sees Closed; on_invite is not
    // called.
    let f = founder();
    let (_, rl) = limiter();
    let shown = invite(CODE, false);
    let ((jtx, jrx), (mut atx, mut arx)) = pair();
    let calls = Mutex::new(Vec::new());
    let on_invite = |ok: bool| calls.lock().unwrap().push(ok);
    let persist = |_: &MemberEntry| -> Result<()> { Err(CoreError::Db("disk full".into())) };
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: &rl,
        peer_addr: addr(),
        name: "Studio Mac",
        now: Hlc::new(2_000, 0),
        persist: Some(&persist),
        device_code: None,
        invite: Some(&shown),
        on_invite: Some(&on_invite),
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    let phone = joiner_dev();
    let (j, a) = tokio::join!(
        async {
            let (mut jtx, mut jrx) = (jtx, jrx);
            let r = join(
                &mut jtx,
                &mut jrx,
                JoinSecret::Invite(CODE),
                &phone,
                "Phone",
                DeviceKind::Iphone,
                JoinAs::NewPerson,
                None,
            )
            .await;
            drop((jtx, jrx));
            r
        },
        async {
            let r = admit(&mut atx, &mut arx, &ctx).await;
            drop((atx, arx));
            r
        }
    );
    assert_eq!(a.unwrap_err(), CoreError::Db("disk full".into()));
    assert_eq!(j.unwrap_err(), CoreError::Closed);
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_invite_join_works_without_an_on_invite_hook() {
    // Case: the admitter shows an invite but has no on_invite hook (and no persist hook).
    // Expected: the right code is admitted (invited = true); a wrong code is WrongDeviceCode.
    let f = founder();
    let shown = invite(CODE, false);
    for (code, ok) in [(CODE, true), ("K7Q2M9XE", false)] {
        let (_, rl) = limiter();
        let phone = joiner_dev();
        let ((jtx, jrx), (mut atx, mut arx)) = pair();
        let ctx = AdmitContext {
            config: &f.config,
            log: &f.log,
            identity: f.mgr.identity(),
            rate_limiter: &rl,
            peer_addr: addr(),
            name: "Studio Mac",
            now: Hlc::new(2_000, 0),
            persist: None,
            device_code: None,
            invite: Some(&shown),
            on_invite: None,
            shared: None,
            persist_shared: None,
            legacy_people: true,
        };
        let (j, a) = tokio::join!(
            async {
                let (mut jtx, mut jrx) = (jtx, jrx);
                let r = join(
                    &mut jtx,
                    &mut jrx,
                    JoinSecret::Invite(code),
                    &phone,
                    "Phone",
                    DeviceKind::Iphone,
                    JoinAs::NewPerson,
                    None,
                )
                .await;
                drop((jtx, jrx));
                r
            },
            async {
                let r = admit(&mut atx, &mut arx, &ctx).await;
                drop((atx, arx));
                r
            }
        );
        if ok {
            assert!(j.unwrap().invited, "{code}");
            assert_eq!(a.unwrap().member.person, phone.device(), "{code}");
        } else {
            assert_eq!(j.unwrap_err(), CoreError::WrongDeviceCode, "{code}");
            assert_eq!(a.unwrap_err(), CoreError::WrongDeviceCode, "{code}");
        }
    }
}

/// The real invite joiner (code `CODE`) against a hand-driven admitter that runs the
/// exchange with the invite verifier and then does `finish`.
async fn invite_join_scripted<Fut: std::future::Future<Output = ()>>(
    f: &Founder,
    phone: &DeviceIdentity,
    finish: impl FnOnce(AdmitterSide) -> Fut,
) -> Result<JoinOutcome> {
    let ((jtx, jrx), (atx, arx)) = pair();
    let mut spake_cfg = f.config.clone();
    spake_cfg.password_verifier = *invite_verifier(CODE);
    let script = async {
        let side = admitter_until_confirm(atx, arx, &spake_cfg, "Studio Mac").await;
        finish(side).await;
    };
    let (j, ()) = tokio::join!(
        async {
            let (mut jtx, mut jrx) = (jtx, jrx);
            let r = join(
                &mut jtx,
                &mut jrx,
                JoinSecret::Invite(CODE),
                phone,
                "Wen's iPad",
                DeviceKind::Iphone,
                JoinAs::NewPerson,
                None,
            )
            .await;
            drop((jtx, jrx));
            r
        },
        script
    );
    j
}

#[tokio::test]
async fn an_invited_joiner_accepts_any_password_verifier_but_still_checks_the_rest() {
    // Case: a hand-driven admitter (invite verifier for the PAKE) sends a welcome whose
    // configuration carries (a) the real password verifier, (b) an all-zero verifier,
    // (c) the right verifier but another epoch.
    // Expected: (a) and (b) are accepted with invited = true and that configuration returned
    // as sent (the invited joiner cannot know the verifier); (c) Protocol("welcome does not
    // match the challenge").
    let f = &founder();
    for variant in ["real verifier", "zero verifier", "other epoch"] {
        let phone = joiner_dev();
        let sent = &Mutex::new(None);
        let r = invite_join_scripted(f, &phone, |mut side| async move {
            let mut cfg = f.config.clone();
            match variant {
                "zero verifier" => cfg.password_verifier = [0; 32],
                "other epoch" => cfg.epoch += 1,
                _ => {}
            }
            *sent.lock().unwrap() = Some(cfg.clone());
            let log = [f.log.clone(), vec![side.add_entry(f)]].concat();
            side.send_welcome(&cfg, &log).await;
        })
        .await;
        if variant == "other epoch" {
            assert_eq!(
                r.unwrap_err(),
                protocol("welcome does not match the challenge"),
                "{variant}"
            );
        } else {
            let out = r.unwrap();
            assert!(out.invited, "{variant}");
            assert_eq!(Some(out.config), sent.lock().unwrap().clone(), "{variant}");
        }
    }
}

#[tokio::test]
async fn an_invited_joiner_reports_a_refused_confirmation_as_a_wrong_code() {
    // Case: after the invited joiner's confirmation the hand-driven admitter answers
    // Refused(WrongPassword), Refused(WrongDeviceCode) or Refused(Invalid).
    // Expected: WrongDeviceCode for the first two (an invited joiner has no password to be
    // wrong), Protocol("join refused") for Invalid.
    let f = &founder();
    let rows = [
        (RefuseCode::WrongPassword, CoreError::WrongDeviceCode),
        (RefuseCode::WrongDeviceCode, CoreError::WrongDeviceCode),
        (RefuseCode::Invalid, protocol("join refused")),
    ];
    for (code, want) in rows {
        let phone = joiner_dev();
        let r = invite_join_scripted(f, &phone, |mut side| async move {
            side.tx
                .send(
                    to_cbor(&AdmitterMsg::Refused {
                        code,
                        retry_after_secs: 0,
                    })
                    .unwrap(),
                )
                .await
                .unwrap();
            let _ = side.rx.recv().await;
        })
        .await;
        assert_eq!(r.unwrap_err(), want, "{code:?}");
    }
}

#[tokio::test]
async fn an_invited_joiner_seals_its_info_like_a_password_joiner() {
    // Case: the hand-driven admitter opens the invited joiner's confirmation.
    // Expected: device id, cleaned name "Wen's iPad", kind, both keys and join_as = new
    // person, sealed under the keys from the invite verifier.
    let f = &founder();
    let phone = joiner_dev();
    let seen = &Mutex::new(None);
    let _ = invite_join_scripted(f, &phone, |side| async move {
        *seen.lock().unwrap() = Some(side.info.clone());
    })
    .await;
    let info = seen.lock().unwrap().clone().unwrap();
    assert_eq!(info.device, phone.device());
    assert_eq!(info.name, "Wen's iPad");
    assert_eq!(info.kind, DeviceKind::Iphone);
    assert_eq!(info.sign_pub, phone.sign_pub());
    assert_eq!(info.dh_pub, phone.dh_pub());
    assert_eq!(info.join_as, Some(JoinAs::NewPerson));
}
