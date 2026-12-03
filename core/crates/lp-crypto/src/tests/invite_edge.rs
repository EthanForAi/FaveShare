//! Nearby invites (`invite.rs`, docs/protocol.md §3.5): the shown number, the wire form of
//! every message, cleaning and bounds on what the other device sends, every answer, the
//! checks on the joiner's keys and on the welcome, tampered / replayed / out-of-order /
//! oversized messages, timeouts, and `invite_entry` for every membership situation.

use super::join_edge::failures_recorded;
use super::*;
use crate::channel::{secure_initiate_hashed, secure_respond_hashed, SecureReceiver, SecureSender};
use crate::invite::{
    invite_entries_in, invite_entry, invite_number, InviteAnswer, InviteChannel, InviteJoiner,
    InviteOffer, INVITE_ANSWER_TIMEOUT, INVITE_PROLOGUE, INVITE_VERSION,
};
use crate::join::{JoinAs, JoinSecret};
use ciborium::Value;
use lp_model::bytes::vec_bytes;
use lp_model::ids::Key32;
use lp_model::RecordId;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

// ------------------------------------------------------------------ wire mirrors (§3.5)

/// `JoinerInfo` as specified (the invited device's keys and proof of possession).
#[derive(Serialize, Deserialize, Clone, Debug)]
struct InfoW {
    device: DeviceId,
    name: String,
    kind: DeviceKind,
    sign_pub: Key32,
    dh_pub: Key32,
    #[serde(with = "vec_bytes")]
    pop: Vec<u8>,
    #[serde(default)]
    join_as: Option<JoinAs>,
}

/// Inviter → invited device, as specified.
#[derive(Serialize, Deserialize, Debug)]
enum InviterW {
    Invite {
        v: u32,
        name: String,
        kind: DeviceKind,
        person_name: Option<String>,
        people: Vec<String>,
        tag: Option<String>,
        port: u16,
        #[serde(default)]
        mine: bool,
    },
    Welcome {
        config: GroupConfig,
        log: Vec<MemberEntry>,
    },
    Refused,
}

/// Invited device → inviter, as specified.
#[derive(Serialize, Deserialize, Debug)]
enum InviteeW {
    Busy,
    AlreadyMember,
    Declined,
    Accepted { info: InfoW },
}

type Raw = (
    SecureSender<TSender>,
    SecureReceiver<TReceiver>,
    Key32,
    [u8; 32],
);
type Chan = InviteChannel<TSender, TReceiver>;

/// `th` as specified: SHA-256("lp-invite-v1 transcript" ‖ h).
fn th_of(hash: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"lp-invite-v1 transcript");
    h.update(hash);
    h.finalize().into()
}

fn pop_over(id: &DeviceIdentity, th: &[u8; 32]) -> Vec<u8> {
    let mut m = b"lp-join-v1 pop".to_vec();
    m.extend_from_slice(th);
    id.sign(&m).to_vec()
}

fn info_for(id: &DeviceIdentity, th: &[u8; 32], name: &str) -> InfoW {
    InfoW {
        device: id.device(),
        name: name.into(),
        kind: DeviceKind::Iphone,
        sign_pub: id.sign_pub(),
        dh_pub: id.dh_pub(),
        pop: pop_over(id, th),
        join_as: Some(JoinAs::NewPerson),
    }
}

async fn raw_send<T: Serialize>(tx: &mut SecureSender<TSender>, m: &T) {
    tx.send(to_cbor(m).unwrap()).await.unwrap();
}

async fn raw_recv<T: DeserializeOwned>(rx: &mut SecureReceiver<TReceiver>) -> Option<T> {
    rx.recv()
        .await
        .unwrap()
        .map(|f| from_cbor(&f).expect("a message in the specified form"))
}

fn protocol(m: &str) -> CoreError {
    CoreError::Protocol(m.into())
}

fn invalid(m: &str) -> CoreError {
    CoreError::Invalid(m.into())
}

fn err_of<T>(r: Result<T>) -> CoreError {
    match r {
        Ok(_) => panic!("expected an error"),
        Err(e) => e,
    }
}

fn the_offer() -> InviteOffer {
    InviteOffer {
        name: "Wen's Mac".into(),
        kind: DeviceKind::Mac,
        person_name: Some("Wen".into()),
        people: vec!["Wen".into(), "Anna".into()],
        tag: Some("abcdef0123456789".into()),
        port: 4242,
        mine: false,
    }
}

fn invite_w(v: u32) -> InviterW {
    InviterW::Invite {
        v,
        name: "Wen's Mac".into(),
        kind: DeviceKind::Mac,
        person_name: Some("Wen".into()),
        people: vec!["Wen".into()],
        tag: None,
        port: 4242,
        mine: false,
    }
}

/// A raw (specification-driven) inviter talking to the real invited device `b`: the raw side
/// runs `script` after the handshake; the invited side runs `invited`.
async fn raw_inviter_vs<T, U>(
    a: &DeviceIdentity,
    b: &DeviceIdentity,
    script: impl AsyncFnOnce(Raw) -> T,
    invited: impl AsyncFnOnce(Chan) -> U,
) -> (T, U) {
    let ((atx, arx), (btx, brx)) = pair();
    tokio::join!(
        async {
            let raw = secure_initiate_hashed(atx, arx, a, INVITE_PROLOGUE)
                .await
                .unwrap();
            script(raw).await
        },
        async {
            let ch = InviteChannel::respond(btx, brx, b).await.unwrap();
            invited(ch).await
        }
    )
}

/// The real inviter `a` against a raw invited device `b`.
async fn raw_invitee_vs<T, U>(
    a: &DeviceIdentity,
    b: &DeviceIdentity,
    inviter: impl AsyncFnOnce(Chan) -> T,
    script: impl AsyncFnOnce(Raw) -> U,
) -> (T, U) {
    let ((atx, arx), (btx, brx)) = pair();
    tokio::join!(
        async {
            let ch = InviteChannel::initiate(atx, arx, a).await.unwrap();
            inviter(ch).await
        },
        async {
            let raw = secure_respond_hashed(btx, brx, b, INVITE_PROLOGUE)
                .await
                .unwrap();
            script(raw).await
        }
    )
}

/// Both sides real, through a relay: `edit(n, frame)` returns what to deliver for the n-th
/// frame from the inviter (0 = Noise message 1, 1 = Noise message 3, 2 = the Invite, 3 = the
/// Welcome …). Frames from the invited device pass unchanged.
async fn relayed_vs<T, U>(
    a: &DeviceIdentity,
    b: &DeviceIdentity,
    mut edit: impl FnMut(usize, Vec<u8>) -> Vec<Vec<u8>>,
    inviter: impl AsyncFnOnce(Chan) -> T,
    invited: impl AsyncFnOnce(Chan) -> U,
) -> (T, U) {
    let ((atx, arx), (mut r_atx, mut r_arx)) = pair();
    let ((mut r_btx, mut r_brx), (btx, brx)) = pair();
    let a_to_b = async move {
        let mut n = 0;
        while let Some(f) = r_arx.recv().await.unwrap() {
            for out in edit(n, f) {
                if r_btx.send(out).await.is_err() {
                    return;
                }
            }
            n += 1;
        }
    };
    let b_to_a = async move {
        while let Some(f) = r_brx.recv().await.unwrap() {
            if r_atx.send(f).await.is_err() {
                return;
            }
        }
    };
    let (t, u, (), ()) = tokio::join!(
        async {
            let ch = InviteChannel::initiate(atx, arx, a).await.unwrap();
            inviter(ch).await
        },
        async {
            let ch = InviteChannel::respond(btx, brx, b).await.unwrap();
            invited(ch).await
        },
        a_to_b,
        b_to_a
    );
    (t, u)
}

/// The whole real flow: `inviter_log` is the inviter's stored log; returns what the invited
/// device's `accept` returned and the log the inviter sent (before any filtering).
async fn full_invite(
    f: &Founder,
    inviter_log: &[MemberEntry],
    b: &DeviceIdentity,
) -> (Result<(GroupConfig, Vec<MemberEntry>)>, Vec<MemberEntry>) {
    let ((atx, arx), (btx, brx)) = pair();
    let a = f.mgr.identity();
    let (sent, got) = tokio::join!(
        async {
            let mut ch = InviteChannel::initiate(atx, arx, a).await.unwrap();
            ch.offer(&the_offer()).await.unwrap();
            let InviteAnswer::Accepted(j) = ch.answer(Duration::from_secs(5)).await.unwrap() else {
                panic!("expected Accepted");
            };
            let entry = invite_entry(inviter_log, a, &j, Hlc::new(5_000, 0), false).unwrap();
            let mut full = inviter_log.to_vec();
            full.push(entry);
            ch.welcome(&f.config, full.clone()).await.unwrap();
            full
        },
        async {
            let mut ch = InviteChannel::respond(btx, brx, b).await.unwrap();
            ch.read_offer().await.unwrap();
            ch.accept(b, "Anna's iPhone", DeviceKind::Iphone, false, None)
                .await
        }
    );
    (got, sent)
}

fn dev(n: u8) -> DeviceIdentity {
    DeviceIdentity::generate(DeviceId([n; 16]))
}

// ================================================================== constants and the number

#[test]
fn invite_constants() {
    // Case: the invite protocol constants.
    // Expected: prologue "faveshare-invite-v1", version 1, 120 s for the user's answer.
    assert_eq!(INVITE_PROLOGUE, b"faveshare-invite-v1");
    assert_eq!(INVITE_VERSION, 1);
    assert_eq!(INVITE_ANSWER_TIMEOUT, Duration::from_secs(120));
}

#[test]
fn invite_number_follows_the_specification_and_covers_0_to_99() {
    // Case: invite_number for 20 000 hashes h_i = SHA-256(i).
    // Expected: each equals u16_be(SHA-256("lp-invite-v1 number" ‖ h)[0..2]) mod 100; every
    // value 0..=99 occurs and none is ≥ 100; the all-zero hash gives the value computed the
    // same way.
    let spec = |h: &[u8; 32]| -> u8 {
        let mut s = Sha256::new();
        s.update(b"lp-invite-v1 number");
        s.update(h);
        let d = s.finalize();
        (u16::from_be_bytes([d[0], d[1]]) % 100) as u8
    };
    let mut seen = [false; 100];
    for i in 0u32..20_000 {
        let h: [u8; 32] = Sha256::digest(i.to_be_bytes()).into();
        let n = invite_number(&h);
        assert_eq!(n, spec(&h), "hash {i}");
        seen[n as usize] = true;
    }
    assert!(seen.iter().all(|s| *s), "every number occurs");
    assert_eq!(invite_number(&[0; 32]), spec(&[0; 32]));
}

#[tokio::test]
async fn both_ends_show_the_same_number_and_know_each_others_key() {
    // Case: a real inviter (device 1) and a real invited device (device 2) complete the
    // handshake.
    // Expected: both channels carry the same hash and number; number = invite_number(hash);
    // each side's `peer` is the other's X25519 key.
    let (a, b) = (dev(1), dev(2));
    let ((atx, arx), (btx, brx)) = pair();
    let (ca, cb) = tokio::join!(
        InviteChannel::initiate(atx, arx, &a),
        InviteChannel::respond(btx, brx, &b)
    );
    let (ca, cb) = (ca.unwrap(), cb.unwrap());
    assert_eq!(ca.hash, cb.hash);
    assert_eq!(ca.number, cb.number);
    assert_eq!(ca.number, invite_number(&ca.hash));
    assert_eq!(ca.peer, b.dh_pub());
    assert_eq!(cb.peer, a.dh_pub());
}

#[tokio::test]
async fn an_invite_handshake_does_not_complete_against_a_group_session() {
    // Case: the inviter runs the invite handshake against a responder using a group session
    // prologue (a member's sync listener).
    // Expected: the inviter fails with the Noise handshake failure; the responder sees the
    // connection close.
    let (a, b) = (dev(1), dev(2));
    let ((atx, arx), (btx, brx)) = pair();
    let p = crate::channel::session_prologue(&[9; 16]);
    let (ra, rb) = tokio::join!(
        InviteChannel::initiate(atx, arx, &a),
        secure_respond(btx, brx, &b, &p)
    );
    assert_eq!(
        err_of(ra),
        CoreError::Crypto("noise handshake failed (different group or bad key)".into())
    );
    assert_eq!(err_of(rb), CoreError::Closed);
}

// ================================================================== the Invite message

#[tokio::test]
async fn invite_wire_form() {
    // Case: the real inviter sends the_offer(); a raw invited device decodes the frame.
    // Expected: {"Invite": {v: 1, name: "Wen's Mac", kind: "mac", person_name: "Wen",
    // people: ["Wen", "Anna"], tag: "abcdef0123456789", port: 4242, mine: false}} in that key
    // order (`mine` added by the "Add my device by invitation" change, always sent).
    let (a, b) = (dev(1), dev(2));
    let ((), v) = raw_invitee_vs(
        &a,
        &b,
        async |mut ch| ch.offer(&the_offer()).await.unwrap(),
        async |(_tx, mut rx, _, _)| {
            let f = rx.recv().await.unwrap().unwrap();
            from_cbor::<Value>(&f).unwrap()
        },
    )
    .await;
    let t = |s: &str| Value::Text(s.into());
    assert_eq!(
        v,
        Value::Map(vec![(
            t("Invite"),
            Value::Map(vec![
                (t("v"), Value::from(1u8)),
                (t("name"), t("Wen's Mac")),
                (t("kind"), t("mac")),
                (t("person_name"), t("Wen")),
                (t("people"), Value::Array(vec![t("Wen"), t("Anna")])),
                (t("tag"), t("abcdef0123456789")),
                (t("port"), Value::from(4242u16)),
                (t("mine"), Value::Bool(false)),
            ])
        )])
    );
}

#[tokio::test]
async fn the_inviter_cleans_and_bounds_what_it_sends() {
    // Case: an offer whose name has control characters and 100 characters, whose person name
    // has a newline, with 40 people names (one with a tab) and no person name / tag variant.
    // Expected: on the wire the name is cleaned and cut to 64 characters, the person name is
    // cleaned, only the first 32 people are sent (cleaned), tag, port and mine (true) as given.
    let (a, b) = (dev(1), dev(2));
    let people: Vec<String> = (0..40).map(|i| format!("P\t{i}")).collect();
    let offer = InviteOffer {
        name: format!("\u{7}{}", "m".repeat(100)),
        kind: DeviceKind::Windows,
        person_name: Some("Wen\nXu".into()),
        people,
        tag: None,
        port: 1,
        mine: true,
    };
    let ((), got) = raw_invitee_vs(
        &a,
        &b,
        async |mut ch| ch.offer(&offer).await.unwrap(),
        async |(_tx, mut rx, _, _)| raw_recv::<InviterW>(&mut rx).await.unwrap(),
    )
    .await;
    let InviterW::Invite {
        v,
        name,
        kind,
        person_name,
        people,
        tag,
        port,
        mine,
    } = got
    else {
        panic!("expected an Invite");
    };
    assert_eq!(v, 1);
    assert_eq!(name, "m".repeat(64));
    assert_eq!(kind, DeviceKind::Windows);
    assert_eq!(person_name.as_deref(), Some("WenXu"));
    assert_eq!(people.len(), 32);
    assert_eq!(people[0], "P0");
    assert_eq!(people[31], "P31");
    assert_eq!(tag, None);
    assert_eq!(port, 1);
    assert!(mine);
}

#[tokio::test]
async fn the_invited_device_cleans_and_bounds_a_hostile_invite() {
    // Case: a raw inviter sends Invite messages with: (a) a name with control characters,
    // (b) 50 people names, (c) a tag of 64 bytes, (d) a tag of 65 bytes, (e) port 0 and
    // 65535, (f) person name absent, (g) person name "" or only control characters / spaces,
    // (h) a 200-character person name of emoji.
    // Expected: (a) "EvilMac"; (b) the first 32; (c) kept; (d) dropped (None); (e) passed
    // through; (f) None; (g) None (an empty person name is no name); (h) cut to 32 emoji
    // (128 bytes).
    struct Row {
        label: &'static str,
        name: String,
        person_name: Option<String>,
        people: usize,
        tag: Option<String>,
        port: u16,
        want_name: String,
        want_person: Option<String>,
        want_people: usize,
        want_tag: Option<String>,
    }
    let row = |label: &'static str| Row {
        label,
        name: "Mac".into(),
        person_name: Some("Wen".into()),
        people: 1,
        tag: None,
        port: 4242,
        want_name: "Mac".into(),
        want_person: Some("Wen".into()),
        want_people: 1,
        want_tag: None,
    };
    let rows = vec![
        Row {
            name: "\u{7}Evil\nMac\u{0}".into(),
            want_name: "EvilMac".into(),
            ..row("control characters in the name")
        },
        Row {
            people: 50,
            want_people: 32,
            ..row("50 people")
        },
        Row {
            tag: Some("t".repeat(64)),
            want_tag: Some("t".repeat(64)),
            ..row("64-byte tag")
        },
        Row {
            tag: Some("t".repeat(65)),
            want_tag: None,
            ..row("65-byte tag")
        },
        Row {
            port: 0,
            ..row("port 0")
        },
        Row {
            port: 65535,
            ..row("port 65535")
        },
        Row {
            person_name: None,
            want_person: None,
            ..row("no person name")
        },
        Row {
            person_name: Some("".into()),
            want_person: None,
            ..row("empty person name")
        },
        Row {
            person_name: Some(" \n\t\u{0} ".into()),
            want_person: None,
            ..row("person name of only spaces and control characters")
        },
        Row {
            person_name: Some("😀".repeat(200)),
            want_person: Some("😀".repeat(32)),
            ..row("very long person name")
        },
    ];
    for r in rows {
        let (a, b) = (dev(1), dev(2));
        let msg = InviterW::Invite {
            v: 1,
            name: r.name.clone(),
            kind: DeviceKind::Android,
            person_name: r.person_name.clone(),
            people: (0..r.people).map(|i| format!("Person {i}")).collect(),
            tag: r.tag.clone(),
            port: r.port,
            mine: false,
        };
        let ((), got) = raw_inviter_vs(
            &a,
            &b,
            async |(mut tx, _rx, _, _)| raw_send(&mut tx, &msg).await,
            async |mut ch| ch.read_offer().await,
        )
        .await;
        let got = got.unwrap();
        assert_eq!(got.name, r.want_name, "{}", r.label);
        assert_eq!(got.kind, DeviceKind::Android, "{}", r.label);
        assert_eq!(got.person_name, r.want_person, "{}", r.label);
        assert_eq!(got.people.len(), r.want_people, "{}", r.label);
        if r.want_people > 0 {
            assert_eq!(got.people[0], "Person 0", "{}", r.label);
        }
        assert_eq!(got.tag, r.want_tag, "{}", r.label);
        assert_eq!(got.port, r.port, "{}", r.label);
    }
}

#[tokio::test]
async fn an_invite_message_from_an_older_or_minimal_inviter_is_read() {
    // Case: an Invite map with only v, name, kind and port (no person_name, people, tag), plus
    // an unknown key.
    // Expected: read; person name None, no people, no tag.
    let (a, b) = (dev(1), dev(2));
    let t = |s: &str| Value::Text(s.into());
    let msg = Value::Map(vec![(
        t("Invite"),
        Value::Map(vec![
            (t("v"), Value::from(1u8)),
            (t("name"), t("Old Mac")),
            (t("kind"), t("mac")),
            (t("port"), Value::from(7u8)),
            (t("future"), Value::Bool(true)),
        ]),
    )]);
    let ((), got) = raw_inviter_vs(
        &a,
        &b,
        async |(mut tx, _rx, _, _)| raw_send(&mut tx, &msg).await,
        async |mut ch| ch.read_offer().await,
    )
    .await;
    assert_eq!(
        got.unwrap(),
        InviteOffer {
            name: "Old Mac".into(),
            kind: DeviceKind::Mac,
            person_name: None,
            people: vec![],
            tag: None,
            port: 7,
            mine: false,
        }
    );
}

/// Bytes of an Invite whose CBOR encoding is exactly `size` bytes (padded with an unknown key).
fn invite_of_size(size: usize) -> Vec<u8> {
    let t = |s: &str| Value::Text(s.into());
    let enc = |pad: usize| {
        to_cbor(&Value::Map(vec![(
            t("Invite"),
            Value::Map(vec![
                (t("v"), Value::from(1u8)),
                (t("name"), t("Mac")),
                (t("kind"), t("mac")),
                (t("port"), Value::from(7u8)),
                (t("pad"), Value::Bytes(vec![0; pad])),
            ]),
        )]))
        .unwrap()
    };
    let mut pad = size.saturating_sub(enc(0).len() + 3);
    loop {
        let b = enc(pad);
        match b.len().cmp(&size) {
            std::cmp::Ordering::Equal => return b,
            std::cmp::Ordering::Less => pad += 1,
            std::cmp::Ordering::Greater => pad -= 1,
        }
    }
}

#[tokio::test]
async fn read_offer_refusals() {
    // Case: instead of a valid Invite the raw inviter sends (a) Invite v 0, (b) Invite v 2,
    // (c) a Welcome, (d) Refused, (e) bytes that are not CBOR, (f) an unknown message
    // "Hello", (g) an Invite of 16 385 bytes; and (h) an Invite of exactly 16 384 bytes.
    // Expected: (a), (b) Protocol("invite protocol version not supported"); (c), (d)
    // Protocol("unexpected invite message"); (e), (f) Protocol("malformed invite message");
    // (g) Protocol("invite message too large"); (h) read.
    let f = founder();
    let rows: Vec<(&str, Vec<u8>, Option<CoreError>)> = vec![
        (
            "v 0",
            to_cbor(&invite_w(0)).unwrap(),
            Some(protocol("invite protocol version not supported")),
        ),
        (
            "v 2",
            to_cbor(&invite_w(2)).unwrap(),
            Some(protocol("invite protocol version not supported")),
        ),
        (
            "welcome first",
            to_cbor(&InviterW::Welcome {
                config: f.config.clone(),
                log: f.log.clone(),
            })
            .unwrap(),
            Some(protocol("unexpected invite message")),
        ),
        (
            "refused first",
            to_cbor(&InviterW::Refused).unwrap(),
            Some(protocol("unexpected invite message")),
        ),
        (
            "not CBOR",
            vec![0xff, 0x00, 0x13],
            Some(protocol("malformed invite message")),
        ),
        (
            "unknown message",
            to_cbor(&Value::Text("Hello".into())).unwrap(),
            Some(protocol("malformed invite message")),
        ),
        (
            "16 385 bytes",
            invite_of_size(16 * 1024 + 1),
            Some(protocol("invite message too large")),
        ),
        ("16 384 bytes", invite_of_size(16 * 1024), None),
    ];
    for (label, frame, want) in rows {
        let (a, b) = (dev(1), dev(2));
        let ((), got) = raw_inviter_vs(
            &a,
            &b,
            async |(mut tx, _rx, _, _)| tx.send(frame.clone()).await.unwrap(),
            async |mut ch| ch.read_offer().await,
        )
        .await;
        match want {
            Some(e) => assert_eq!(err_of(got), e, "{label}"),
            None => assert_eq!(got.unwrap().name, "Mac", "{label}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn read_offer_when_the_inviter_closes_or_stays_silent() {
    // Case: after the handshake the inviter (a) closes the connection, (b) stays silent.
    // Expected: (a) Closed; (b) Timeout after exactly 30 s (paused clock).
    let (a, b) = (dev(1), dev(2));
    let ((), got) = raw_inviter_vs(
        &a,
        &b,
        async |raw| drop(raw),
        async |mut ch| ch.read_offer().await,
    )
    .await;
    assert_eq!(err_of(got), CoreError::Closed);

    let (keep, (got, waited)) = raw_inviter_vs(
        &a,
        &b,
        async |raw| raw,
        async |mut ch| {
            let start = tokio::time::Instant::now();
            let r = ch.read_offer().await;
            (r, start.elapsed())
        },
    )
    .await;
    drop(keep);
    assert_eq!(err_of(got), CoreError::Timeout);
    assert_eq!(waited, Duration::from_secs(30));
}

#[tokio::test]
async fn a_tampered_or_replayed_frame_is_never_read_as_a_message() {
    // Case: through a relay, (a) one bit of the encrypted Invite is flipped; (b) the Invite is
    // delivered twice, the second copy arriving while the invited device waits for the
    // welcome after accepting.
    // Expected: (a) read_offer fails with Crypto("message failed authentication"); (b) the
    // first copy is read; accept then fails with the same authentication error (the replay
    // is not taken for a Welcome or anything else).
    let f = founder();
    let a = f.mgr.identity();
    let b = dev(2);
    let ((), got) = relayed_vs(
        a,
        &b,
        |n, mut fr| {
            if n == 2 {
                fr[5] ^= 0x01;
            }
            vec![fr]
        },
        async |mut ch| ch.offer(&the_offer()).await.unwrap(),
        async |mut ch| ch.read_offer().await,
    )
    .await;
    assert_eq!(
        err_of(got),
        CoreError::Crypto("message failed authentication".into())
    );

    let ((), (offer, accepted)) = relayed_vs(
        a,
        &b,
        |n, fr| {
            if n == 2 {
                vec![fr.clone(), fr]
            } else {
                vec![fr]
            }
        },
        async |mut ch| {
            ch.offer(&the_offer()).await.unwrap();
            // Wait for the answer, so the connection stays open while the replay arrives.
            let _ = ch.answer(Duration::from_secs(5)).await;
        },
        async |mut ch| {
            let o = ch.read_offer().await;
            let r = ch.accept(&b, "Anna", DeviceKind::Iphone, false, None).await;
            (o, r)
        },
    )
    .await;
    assert_eq!(offer.unwrap(), the_offer());
    assert_eq!(
        err_of(accepted),
        CoreError::Crypto("message failed authentication".into())
    );
}

// ================================================================== the answer

#[tokio::test]
async fn every_refusal_answer_reaches_the_inviter_in_the_specified_form() {
    // Case: the invited device answers decline(false), decline(true) and already_member().
    // Expected: on the wire the text "Declined", "Busy", "AlreadyMember"; the real inviter
    // reads InviteAnswer::Declined, Busy and AlreadyMember.
    for (label, want) in [
        ("declined", "Declined"),
        ("busy", "Busy"),
        ("already member", "AlreadyMember"),
    ] {
        let (a, b) = (dev(1), dev(2));
        let answer = async |mut ch: Chan| {
            ch.read_offer().await.unwrap();
            match label {
                "declined" => ch.decline(false).await,
                "busy" => ch.decline(true).await,
                _ => ch.already_member().await,
            }
        };
        let (wire, ()) = raw_inviter_vs(
            &a,
            &b,
            async |(mut tx, mut rx, _, _)| {
                raw_send(&mut tx, &invite_w(1)).await;
                let f = rx.recv().await.unwrap().unwrap();
                from_cbor::<Value>(&f).unwrap()
            },
            answer,
        )
        .await;
        assert_eq!(wire, Value::Text(want.into()), "{label}");

        let (got, ()) = raw_invitee_vs(
            &a,
            &b,
            async |mut ch| {
                ch.offer(&the_offer()).await.unwrap();
                ch.answer(Duration::from_secs(5)).await
            },
            async |(mut tx, mut rx, _, _)| {
                let _: InviterW = raw_recv(&mut rx).await.unwrap();
                raw_send(
                    &mut tx,
                    &match label {
                        "declined" => InviteeW::Declined,
                        "busy" => InviteeW::Busy,
                        _ => InviteeW::AlreadyMember,
                    },
                )
                .await;
            },
        )
        .await;
        let ok = matches!(
            (label, got.unwrap()),
            ("declined", InviteAnswer::Declined)
                | ("busy", InviteAnswer::Busy)
                | ("already member", InviteAnswer::AlreadyMember)
        );
        assert!(ok, "{label}");
    }
}

#[tokio::test]
async fn an_acceptance_carries_the_specified_keys_and_proof() {
    // Case: the real invited device accepts as "  Anna's\niPhone "; a raw inviter decodes it
    // and then refuses.
    // Expected: Accepted.info has the device id, the cleaned name "Anna'siPhone", kind,
    // Ed25519 key, the X25519 key it used in the handshake, join_as "new_person", and a pop
    // that verifies over "lp-join-v1 pop" ‖ SHA-256("lp-invite-v1 transcript" ‖ h); after
    // Refused, accept fails with Protocol("invite refused").
    let (a, b) = (dev(1), dev(2));
    let ((info, hash), (accepted, hash_b)) = raw_inviter_vs(
        &a,
        &b,
        async |(mut tx, mut rx, peer, hash)| {
            assert_eq!(peer, b.dh_pub());
            raw_send(&mut tx, &invite_w(1)).await;
            let InviteeW::Accepted { info } = raw_recv(&mut rx).await.unwrap() else {
                panic!("expected Accepted");
            };
            raw_send(&mut tx, &InviterW::Refused).await;
            (info, hash)
        },
        async |mut ch| {
            ch.read_offer().await.unwrap();
            let h = ch.hash;
            (
                ch.accept(&b, "  Anna's\niPhone ", DeviceKind::Ipad, false, None)
                    .await,
                h,
            )
        },
    )
    .await;
    assert_eq!(hash, hash_b);
    assert_eq!(info.device, b.device());
    assert_eq!(info.name, "Anna'siPhone");
    assert_eq!(info.kind, DeviceKind::Ipad);
    assert_eq!(info.sign_pub, b.sign_pub());
    assert_eq!(info.dh_pub, b.dh_pub());
    assert_eq!(info.join_as, Some(JoinAs::NewPerson));
    let mut m = b"lp-join-v1 pop".to_vec();
    m.extend_from_slice(&th_of(&hash));
    assert!(crate::identity::verify_signature(
        &b.sign_pub(),
        &m,
        &info.pop
    ));
    assert_eq!(err_of(accepted), protocol("invite refused"));
}

#[tokio::test]
async fn the_inviter_checks_the_acceptance() {
    // Case: a raw invited device (device 2) accepts with: (a) correct info; (b) another
    // device's X25519 key; (c) a pop over a zero transcript; (d) a pop over the raw handshake
    // hash instead of th; (e) a pop made by another signing key (with that key's sign_pub);
    // (f) the sign_pub of another device but its own pop; (g) an empty pop; (h) a pop
    // recorded from an earlier invite session (replay); (i) a hostile name; (j) join_as
    // "my device" with a code.
    // Expected: (a), (i), (j) Accepted with the claimed device, kind and keys and the cleaned
    // name; (b) Invalid("invited device used another key"); (c)–(h) Invalid("invited device
    // key proof failed").
    let a = dev(1);
    let b = dev(2);
    let other = dev(4);
    // A pop from an earlier session between the same two devices.
    let (old_pop, ()) = raw_inviter_vs(
        &a,
        &b,
        async |(mut tx, mut rx, _, _)| {
            raw_send(&mut tx, &invite_w(1)).await;
            let InviteeW::Accepted { info } = raw_recv(&mut rx).await.unwrap() else {
                panic!()
            };
            info.pop
        },
        async |mut ch| {
            ch.read_offer().await.unwrap();
            let _ = ch.accept(&b, "B", DeviceKind::Iphone, false, None).await;
        },
    )
    .await;
    let rows: Vec<(&str, Option<CoreError>)> = vec![
        ("correct", None),
        (
            "other X25519 key",
            Some(invalid("invited device used another key")),
        ),
        (
            "pop over zeros",
            Some(invalid("invited device key proof failed")),
        ),
        (
            "pop over the raw hash",
            Some(invalid("invited device key proof failed")),
        ),
        (
            "pop by another signing key",
            Some(invalid("invited device key proof failed")),
        ),
        (
            "another device's sign_pub",
            Some(invalid("invited device key proof failed")),
        ),
        (
            "empty pop",
            Some(invalid("invited device key proof failed")),
        ),
        (
            "replayed pop",
            Some(invalid("invited device key proof failed")),
        ),
        ("hostile name", None),
        ("my device", None),
    ];
    for (label, want) in rows {
        let (got, ()) = raw_invitee_vs(
            &a,
            &b,
            async |mut ch| {
                ch.offer(&the_offer()).await.unwrap();
                ch.answer(Duration::from_secs(5)).await
            },
            async |(mut tx, mut rx, _, hash)| {
                let _: InviterW = raw_recv(&mut rx).await.unwrap();
                let th = th_of(&hash);
                let mut info = info_for(&b, &th, "Anna");
                match label {
                    "other X25519 key" => info.dh_pub = other.dh_pub(),
                    "pop over zeros" => info.pop = pop_over(&b, &[0; 32]),
                    "pop over the raw hash" => info.pop = pop_over(&b, &hash),
                    "pop by another signing key" => {
                        info.sign_pub = other.sign_pub();
                        info.pop = pop_over(&other, &[1; 32]);
                    }
                    "another device's sign_pub" => info.sign_pub = other.sign_pub(),
                    "empty pop" => info.pop = vec![],
                    "replayed pop" => info.pop = old_pop.clone(),
                    "hostile name" => info.name = "\u{1b}[31mAnna\u{0}".into(),
                    "my device" => {
                        info.join_as = Some(JoinAs::MyDevice {
                            code: "K7Q2M9XD".into(),
                        })
                    }
                    _ => {}
                }
                raw_send(&mut tx, &InviteeW::Accepted { info }).await;
            },
        )
        .await;
        match want {
            Some(e) => assert_eq!(err_of(got), e, "{label}"),
            None => {
                let InviteAnswer::Accepted(j) = got.unwrap() else {
                    panic!("{label}: expected Accepted");
                };
                let want_name = if label == "hostile name" {
                    "[31mAnna"
                } else {
                    "Anna"
                };
                assert_eq!(
                    j,
                    InviteJoiner {
                        device: b.device(),
                        name: want_name.into(),
                        kind: DeviceKind::Iphone,
                        sign_pub: b.sign_pub(),
                        dh_pub: b.dh_pub(),
                        person: None,
                    },
                    "{label}"
                );
            }
        }
    }
}

#[tokio::test]
async fn answer_errors() {
    // Case: after the Invite the raw invited device (a) closes, (b) sends bytes that are not
    // CBOR, (c) sends an inviter message ("Refused"), (d) sends an Accepted of more than
    // 16 KiB (a 20 000-character name).
    // Expected: (a) Closed; (b), (c) Protocol("malformed invite message"); (d)
    // Protocol("invite message too large").
    let (a, b) = (dev(1), dev(2));
    for label in ["closed", "not CBOR", "inviter message", "too large"] {
        let (got, ()) = raw_invitee_vs(
            &a,
            &b,
            async |mut ch| {
                ch.offer(&the_offer()).await.unwrap();
                ch.answer(Duration::from_secs(5)).await
            },
            async |(mut tx, mut rx, _, hash)| {
                let _: InviterW = raw_recv(&mut rx).await.unwrap();
                match label {
                    "closed" => {}
                    "not CBOR" => tx.send(vec![0xff]).await.unwrap(),
                    "inviter message" => raw_send(&mut tx, &InviterW::Refused).await,
                    _ => {
                        let mut info = info_for(&b, &th_of(&hash), "x");
                        info.name = "n".repeat(20_000);
                        raw_send(&mut tx, &InviteeW::Accepted { info }).await;
                    }
                }
            },
        )
        .await;
        let want = match label {
            "closed" => CoreError::Closed,
            "too large" => protocol("invite message too large"),
            _ => protocol("malformed invite message"),
        };
        assert_eq!(err_of(got), want, "{label}");
    }
}

#[tokio::test(start_paused = true)]
async fn answer_waits_exactly_as_long_as_asked() {
    // Case: the invited device shows the invitation and never answers; the inviter waits
    // (a) INVITE_ANSWER_TIMEOUT (120 s), (b) 3 s.
    // Expected: Timeout after exactly 120 s and 3 s (not the 30 s step timeout).
    let (a, b) = (dev(1), dev(2));
    for wait in [INVITE_ANSWER_TIMEOUT, Duration::from_secs(3)] {
        let ((got, waited), _keep) = raw_invitee_vs(
            &a,
            &b,
            async |mut ch| {
                ch.offer(&the_offer()).await.unwrap();
                let start = tokio::time::Instant::now();
                let r = ch.answer(wait).await;
                (r, start.elapsed())
            },
            async |raw| raw,
        )
        .await;
        assert_eq!(err_of(got), CoreError::Timeout, "{wait:?}");
        assert_eq!(waited, wait);
    }
}

// ================================================================== welcome and accept

#[tokio::test]
async fn an_accepted_invite_admits_a_new_person_and_both_logs_agree() {
    // Case: the founder invites device 2, which accepts as "Anna's iPhone".
    // Expected: accept returns the founder's configuration and exactly the log the inviter
    // sent (founder + new Add); device 2 is a current member, its own person, named
    // "Anna's iPhone", kind iPhone, with its keys; the entry is signed by the founder.
    let f = founder();
    let b = dev(2);
    let (got, sent) = full_invite(&f, &f.log, &b).await;
    let (cfg, log) = got.unwrap();
    assert_eq!(cfg, f.config);
    assert_eq!(log, sent);
    assert_eq!(log.len(), 2);
    assert_eq!(log[1].author, f.mgr.device());
    let st = membership::verify_log(&f.config.group_id, &log).unwrap();
    let m = st.member(&b.device()).unwrap();
    assert!(!m.removed);
    assert_eq!(m.person, b.device());
    assert_eq!(m.name, "Anna's iPhone");
    assert_eq!(m.kind, DeviceKind::Iphone);
    assert_eq!((m.sign_pub, m.dh_pub), (b.sign_pub(), b.dh_pub()));
}

/// The founder's log after a laptop joined, renamed itself at t = 3 100 and was removed with a
/// removal dated t = 3 050 that arrived later: the stored rename no longer counts.
async fn log_with_a_superseded_entry() -> (Founder, RecordId) {
    let mut f = founder();
    let (_, rl) = limiter();
    let laptop = dev(3);
    let (_, a, _) = attempt(&f, &laptop, PW, &rl, None).await;
    f.log.push(a.unwrap().new_entry);
    let rename = sign_entry(
        &laptop,
        MemberOp::Rename {
            device: laptop.device(),
            name: "Laptop".into(),
        },
        Hlc::new(3_100, 0),
    );
    let id = rename.id;
    f.log.extend(membership::accept_members(
        &f.log,
        std::slice::from_ref(&rename),
    ));
    let removal = sign_entry(
        f.mgr.identity(),
        MemberOp::Remove {
            device: laptop.device(),
        },
        Hlc::new(3_050, 0),
    );
    f.log.extend(membership::accept_members(
        &f.log,
        std::slice::from_ref(&removal),
    ));
    assert_eq!(f.log.len(), 4);
    assert!(!membership::derive(&f.log).valid.contains(&id));
    (f, id)
}

#[tokio::test]
async fn an_inviter_whose_log_holds_a_superseded_entry_can_still_invite() {
    // Case: the inviter's stored log holds an entry that no longer counts (see
    // log_with_a_superseded_entry); it invites device 2, which accepts.
    // Expected: accept succeeds; the log received holds the four entries that count (founder,
    // laptop Add, its removal, the new Add) and not the superseded rename; it verifies with
    // device 2 current and the laptop removed.
    let (f, rename) = log_with_a_superseded_entry().await;
    let b = dev(2);
    let (got, _) = full_invite(&f, &f.log, &b).await;
    let (_, log) = got.expect("the invited device must accept the welcome");
    assert_eq!(log.len(), 4);
    assert!(log.iter().all(|e| e.id != rename));
    let st = membership::verify_log(&f.config.group_id, &log).unwrap();
    assert!(st.is_member(&b.device()));
    assert!(st.is_removed(&DeviceId([3; 16])));
}

#[tokio::test]
async fn the_invited_device_checks_the_welcome() {
    // Case: a raw inviter (the founder) answers the acceptance with a Welcome whose
    // (a) configuration and log are correct; (b) KDF passes are 0; (c) log lacks the invited
    // device; (d) log adds it with another signing key; (e) log adds and then removes it;
    // (f) log has the inviter removed; (g) log is empty; (h) configuration names another
    // group; (i) log has an entry with a broken signature; (j) log holds an entry that no
    // longer counts (unfiltered).
    // Expected: (a) accepted, returning that configuration and log; (b) Protocol("KDF
    // parameters out of range"); (c)–(f) Protocol("welcome log does not admit this device");
    // (g), (h) Corrupt("membership log has the wrong founder"); (i), (j) Corrupt("membership
    // log has invalid entries").
    let f = founder();
    let (g, _) = log_with_a_superseded_entry().await;
    let a = f.mgr.identity();
    let ga = g.mgr.identity();
    let b = dev(2);
    let other = dev(4);
    let add = |by: &DeviceIdentity, who: &DeviceIdentity, ms: u64| {
        sign_entry(
            by,
            MemberOp::Add {
                device: who.device(),
                name: "B".into(),
                kind: DeviceKind::Iphone,
                sign_pub: who.sign_pub(),
                dh_pub: who.dh_pub(),
                person: Some(who.device()),
            },
            Hlc::new(ms, 0),
        )
    };
    let wrong_founder = CoreError::Corrupt("membership log has the wrong founder".into());
    let invalid_entries = CoreError::Corrupt("membership log has invalid entries".into());
    let not_admitted = protocol("welcome log does not admit this device");
    let rows: Vec<(&str, Option<CoreError>)> = vec![
        ("correct", None),
        (
            "kdf out of range",
            Some(protocol("KDF parameters out of range")),
        ),
        ("lacks the invited device", Some(not_admitted.clone())),
        ("other signing key", Some(not_admitted.clone())),
        ("invited device removed", Some(not_admitted.clone())),
        ("inviter removed", Some(not_admitted.clone())),
        ("empty log", Some(wrong_founder.clone())),
        ("another group", Some(wrong_founder)),
        ("broken signature", Some(invalid_entries.clone())),
        ("superseded entry", Some(invalid_entries)),
    ];
    for (label, want) in rows {
        let inviter = if label == "superseded entry" { ga } else { a };
        let (sent, got) = raw_inviter_vs(
            inviter,
            &b,
            async |(mut tx, mut rx, _, _)| {
                raw_send(&mut tx, &invite_w(1)).await;
                let _: InviteeW = raw_recv(&mut rx).await.unwrap();
                let mut cfg = f.config.clone();
                let mut log = [f.log.clone(), vec![add(a, &b, 2_000)]].concat();
                match label {
                    "kdf out of range" => cfg.kdf.t = 0,
                    "lacks the invited device" => log.truncate(1),
                    "other signing key" => {
                        let mut e = add(a, &b, 2_000);
                        if let MemberOp::Add { sign_pub, .. } = &mut e.op {
                            *sign_pub = other.sign_pub();
                        }
                        log = vec![f.log[0].clone(), sign_entry(a, e.op, Hlc::new(2_000, 0))];
                    }
                    "invited device removed" => log.push(sign_entry(
                        a,
                        MemberOp::Remove { device: b.device() },
                        Hlc::new(2_500, 0),
                    )),
                    "inviter removed" => log.push(sign_entry(
                        &b,
                        MemberOp::Remove { device: a.device() },
                        Hlc::new(2_500, 0),
                    )),
                    "empty log" => log.clear(),
                    "another group" => cfg.group_id[0] ^= 1,
                    "broken signature" => {
                        let mut e = add(a, &other, 2_100);
                        e.sig[0] ^= 1;
                        log.push(e);
                    }
                    "superseded entry" => {
                        cfg = g.config.clone();
                        log = [g.log.clone(), vec![add(ga, &b, 5_000)]].concat();
                    }
                    _ => {}
                }
                raw_send(
                    &mut tx,
                    &InviterW::Welcome {
                        config: cfg.clone(),
                        log: log.clone(),
                    },
                )
                .await;
                (cfg, log)
            },
            async |mut ch| {
                ch.read_offer().await.unwrap();
                ch.accept(&b, "B", DeviceKind::Iphone, false, None).await
            },
        )
        .await;
        match want {
            Some(e) => assert_eq!(err_of(got), e, "{label}"),
            None => assert_eq!(got.unwrap(), sent, "{label}"),
        }
    }
}

#[tokio::test(start_paused = true)]
async fn accept_reply_errors() {
    // Case: after the acceptance the raw inviter (a) sends Refused, (b) sends a second Invite,
    // (c) sends bytes that are not CBOR, (d) closes, (e) stays silent (paused clock).
    // Expected: (a) Protocol("invite refused"); (b) Protocol("unexpected invite message");
    // (c) Protocol("malformed invite message"); (d) Closed; (e) Timeout after exactly 30 s.
    let (a, b) = (dev(1), dev(2));
    for label in ["refused", "second invite", "not CBOR", "closed"] {
        let ((), got) = raw_inviter_vs(
            &a,
            &b,
            async |(mut tx, mut rx, _, _)| {
                raw_send(&mut tx, &invite_w(1)).await;
                let _: InviteeW = raw_recv(&mut rx).await.unwrap();
                match label {
                    "refused" => raw_send(&mut tx, &InviterW::Refused).await,
                    "second invite" => raw_send(&mut tx, &invite_w(1)).await,
                    "not CBOR" => tx.send(vec![0xff]).await.unwrap(),
                    _ => {}
                }
            },
            async |mut ch| {
                ch.read_offer().await.unwrap();
                ch.accept(&b, "B", DeviceKind::Iphone, false, None).await
            },
        )
        .await;
        let want = match label {
            "refused" => protocol("invite refused"),
            "second invite" => protocol("unexpected invite message"),
            "not CBOR" => protocol("malformed invite message"),
            _ => CoreError::Closed,
        };
        assert_eq!(err_of(got), want, "{label}");
    }

    let (_keep, (got, waited)) = raw_inviter_vs(
        &a,
        &b,
        async |(mut tx, mut rx, k, h)| {
            raw_send(&mut tx, &invite_w(1)).await;
            let _: InviteeW = raw_recv(&mut rx).await.unwrap();
            (tx, rx, k, h)
        },
        async |mut ch| {
            ch.read_offer().await.unwrap();
            let start = tokio::time::Instant::now();
            let r = ch.accept(&b, "B", DeviceKind::Iphone, false, None).await;
            (r, start.elapsed())
        },
    )
    .await;
    assert_eq!(err_of(got), CoreError::Timeout);
    assert_eq!(waited, Duration::from_secs(30));
}

#[tokio::test]
async fn a_welcome_too_large_for_one_frame_is_not_sent() {
    // Case: the inviter's log is about 2.7 MiB (one valid rename stored 9 000 times) plus the
    // new entry; it calls welcome, then refuse.
    // Expected: welcome fails with Invalid("membership log too large") and sends nothing; the
    // invited device then reads the Refused and fails with Protocol("invite refused").
    let f = founder();
    let a = f.mgr.identity();
    let b = dev(2);
    let rename = sign_entry(
        a,
        MemberOp::Rename {
            device: a.device(),
            name: "n".repeat(100),
        },
        Hlc::new(1_500, 0),
    );
    let mut big = f.log.clone();
    big.extend(std::iter::repeat_n(rename, 9_000));
    let (welcomed, got) = raw_invitee_vs(
        a,
        &b,
        async |mut ch| {
            ch.offer(&the_offer()).await.unwrap();
            let InviteAnswer::Accepted(_) = ch.answer(Duration::from_secs(5)).await.unwrap() else {
                panic!()
            };
            let r = ch.welcome(&f.config, big.clone()).await;
            ch.refuse().await;
            r
        },
        async |(mut tx, mut rx, _, hash)| {
            let _: InviterW = raw_recv(&mut rx).await.unwrap();
            let info = info_for(&b, &th_of(&hash), "B");
            raw_send(&mut tx, &InviteeW::Accepted { info }).await;
            let next: InviterW = raw_recv(&mut rx).await.unwrap();
            let after = rx.recv().await.unwrap();
            (next, after)
        },
    )
    .await;
    assert_eq!(err_of(welcomed), invalid("membership log too large"));
    assert!(matches!(got.0, InviterW::Refused), "{:?}", got.0);
    assert_eq!(got.1, None);
}

// ================================================================== waiting for the inviter to give up

#[tokio::test]
async fn closed_reports_the_inviter_giving_up_or_misbehaving() {
    // Case: while the invitation is shown, the inviter (a) closes the connection, (b) sends
    // another message, (c) sends a tampered frame.
    // Expected: (a) Ok(()); (b) Err(Protocol("unexpected invite message")); (c) Ok(()) (a
    // broken connection counts as gone).
    let f = founder();
    let a = f.mgr.identity();
    let b = dev(2);
    for label in ["closes", "sends", "tampers"] {
        let ((), got) = relayed_vs(
            a,
            &b,
            |n, mut fr| {
                if label == "tampers" && n == 3 {
                    fr[3] ^= 0x80;
                }
                vec![fr]
            },
            async |mut ch| {
                ch.offer(&the_offer()).await.unwrap();
                if label != "closes" {
                    ch.refuse().await;
                }
            },
            async |mut ch| {
                ch.read_offer().await.unwrap();
                ch.closed().await
            },
        )
        .await;
        match label {
            "sends" => assert_eq!(err_of(got), protocol("unexpected invite message")),
            _ => assert_eq!(got, Ok(()), "{label}"),
        }
    }
}

#[tokio::test]
async fn answering_after_the_inviter_went_away_does_not_fail() {
    // Case: the inviter sends the Invite and closes; the invited device then declines,
    // says busy, says already member, and accepts.
    // Expected: decline / busy / already member return without error or panic; accept fails
    // with Closed (nothing to wait for).
    let (a, b) = (dev(1), dev(2));
    let ((), got) = raw_inviter_vs(
        &a,
        &b,
        async |(mut tx, rx, k, h)| {
            raw_send(&mut tx, &invite_w(1)).await;
            drop((tx, rx, k, h));
        },
        async |mut ch| {
            ch.read_offer().await.unwrap();
            ch.closed().await.unwrap();
            ch.decline(false).await;
            ch.decline(true).await;
            ch.already_member().await;
            ch.accept(&b, "B", DeviceKind::Iphone, false, None).await
        },
    )
    .await;
    assert_eq!(err_of(got), CoreError::Closed);
}

// ================================================================== invite_entry

fn joiner_of(id: &DeviceIdentity, name: &str, kind: DeviceKind) -> InviteJoiner {
    InviteJoiner {
        device: id.device(),
        name: name.into(),
        kind,
        sign_pub: id.sign_pub(),
        dh_pub: id.dh_pub(),
        person: None,
    }
}

#[test]
fn invite_entry_makes_a_new_person_of_every_kind() {
    // Case: invite_entry for a new device of each kind, by the founder at t = 2 000.
    // Expected: an Add signed by the founder at t = 2 000 with the device, name, kind, both
    // keys and person = the device itself; accepted by accept_members.
    let f = founder();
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
        let d = dev(10 + n as u8);
        let e = invite_entry(
            &f.log,
            f.mgr.identity(),
            &joiner_of(&d, "Dev", kind),
            Hlc::new(2_000, 0),
            false,
        )
        .unwrap();
        assert_eq!(e.author, f.mgr.device(), "{kind:?}");
        assert_eq!(e.hlc, Hlc::new(2_000, 0), "{kind:?}");
        assert_eq!(
            e.op,
            MemberOp::Add {
                device: d.device(),
                name: "Dev".into(),
                kind,
                sign_pub: d.sign_pub(),
                dh_pub: d.dh_pub(),
                person: Some(d.device()),
            },
            "{kind:?}"
        );
        assert_eq!(
            membership::accept_members(&f.log, std::slice::from_ref(&e)),
            vec![e],
            "{kind:?}"
        );
    }
}

#[tokio::test]
async fn invite_entry_is_always_a_new_person_even_from_a_second_device_of_a_person() {
    // Case: the founder's own second device (joined with "Add my device", same person) invites
    // a new device.
    // Expected: the new device's person is itself, not the inviter's person.
    let f = founder();
    let (_, rl) = limiter();
    let second = dev(3);
    let code_ok = |c: &str| c == "DEVCODE1";
    let (_, a, _) = attempt_as(
        &f,
        &second,
        PW,
        &rl,
        None,
        JoinAs::MyDevice {
            code: "DEVCODE1".into(),
        },
        Some(&code_ok),
    )
    .await;
    let mut log = f.log.clone();
    let add = a.unwrap().new_entry;
    log.push(add);
    assert_eq!(
        membership::derive(&log).person_of(&second.device()),
        Some(f.mgr.device())
    );
    let d = dev(5);
    let e = invite_entry(
        &log,
        &second,
        &joiner_of(&d, "New", DeviceKind::Iphone),
        Hlc::new(3_000, 0),
        false,
    )
    .unwrap();
    let MemberOp::Add { person, .. } = &e.op else {
        panic!("an Add")
    };
    assert_eq!(*person, Some(d.device()));
}

#[test]
fn invite_entry_cleans_the_name() {
    // Case: joiner names "  Anna\n ", 64 CJK characters, 64 emoji, "\u{0}".
    // Expected: "Anna", 42 CJK characters, 32 emoji, "Device"; each entry is accepted.
    let f = founder();
    let rows = [
        ("  Anna\n ".to_string(), "Anna".to_string()),
        ("名".repeat(64), "名".repeat(42)),
        ("📱".repeat(64), "📱".repeat(32)),
        ("\u{0}".to_string(), "Device".to_string()),
    ];
    for (i, (raw, want)) in rows.into_iter().enumerate() {
        let d = dev(20 + i as u8);
        let e = invite_entry(
            &f.log,
            f.mgr.identity(),
            &joiner_of(&d, &raw, DeviceKind::Mac),
            Hlc::new(2_000, 0),
            false,
        )
        .unwrap();
        let MemberOp::Add { name, .. } = &e.op else {
            panic!()
        };
        assert_eq!(*name, want, "{raw:?}");
        assert_eq!(
            membership::accept_members(&f.log, std::slice::from_ref(&e)).len(),
            1,
            "{raw:?}"
        );
    }
}

#[tokio::test]
async fn invite_entry_for_every_membership_situation() {
    // Case: invite_entry when (a) the joiner is already a current member with the same keys,
    // (b) its device id is a current member with other keys, (c) it was removed (new keys),
    // (d) its X25519 key is already a member's, (e) its device id is the inviter's own, (f) the
    // inviter was removed, (g) the log is empty, (h) the log's founder entry has a broken
    // signature.
    // Expected: (a) its existing Add entry (same id); (b), (e) Invalid("device id already in
    // use"); (c) a new Add that makes it a current member again; (d) Invalid("joiner cannot be
    // added"); (f), (g), (h) NotMember.
    let f = founder();
    let a = f.mgr.identity();
    let phone = dev(2);
    let (_, rl) = limiter();
    let (_, adm, _) = attempt(&f, &phone, PW, &rl, None).await;
    let phone_add = adm.unwrap().new_entry;
    let with_phone = [f.log.clone(), vec![phone_add.clone()]].concat();
    let now = Hlc::new(4_000, 0);

    // (a)
    let e = invite_entry(
        &with_phone,
        a,
        &joiner_of(&phone, "P", DeviceKind::Iphone),
        now,
        false,
    )
    .unwrap();
    assert_eq!(e, phone_add);
    // (b)
    let impostor = DeviceIdentity::generate(phone.device());
    assert_eq!(
        invite_entry(
            &with_phone,
            a,
            &joiner_of(&impostor, "P", DeviceKind::Iphone),
            now,
            false
        ),
        Err(invalid("device id already in use"))
    );
    // (c)
    let removed = [
        with_phone.clone(),
        vec![sign_entry(
            a,
            MemberOp::Remove {
                device: phone.device(),
            },
            Hlc::new(3_000, 0),
        )],
    ]
    .concat();
    let again = DeviceIdentity::generate(phone.device());
    let e = invite_entry(
        &removed,
        a,
        &joiner_of(&again, "P", DeviceKind::Iphone),
        now,
        false,
    )
    .unwrap();
    assert_ne!(e.id, phone_add.id);
    let log = [removed.clone(), vec![e]].concat();
    let st = membership::derive(&log);
    assert!(st.is_member(&phone.device()));
    assert_eq!(
        st.member(&phone.device()).unwrap().sign_pub,
        again.sign_pub()
    );
    // (d)
    let mut thief = joiner_of(&dev(7), "T", DeviceKind::Mac);
    thief.dh_pub = phone.dh_pub();
    assert_eq!(
        invite_entry(&with_phone, a, &thief, now, false),
        Err(invalid("joiner cannot be added"))
    );
    // (e)
    let me_again = DeviceIdentity::generate(a.device());
    assert_eq!(
        invite_entry(
            &f.log,
            a,
            &joiner_of(&me_again, "Me", DeviceKind::Mac),
            now,
            false
        ),
        Err(invalid("device id already in use"))
    );
    // (f): the phone was removed and tries to invite.
    let d = dev(8);
    assert_eq!(
        invite_entry(
            &removed,
            &phone,
            &joiner_of(&d, "D", DeviceKind::Mac),
            now,
            false
        ),
        Err(CoreError::NotMember)
    );
    // (g)
    assert_eq!(
        invite_entry(&[], a, &joiner_of(&d, "D", DeviceKind::Mac), now, false),
        Err(CoreError::NotMember)
    );
    // (h)
    let mut broken = f.log.clone();
    broken[0].sig[0] ^= 1;
    assert_eq!(
        invite_entry(&broken, a, &joiner_of(&d, "D", DeviceKind::Mac), now, false),
        Err(CoreError::NotMember)
    );
}

// ================================================================== interactions between features

/// A password or invite-code join of `phone` against the founder showing `shown`, sharing the
/// limiter `rl` (one admitter, one joiner address).
async fn code_or_password_join(
    f: &Founder,
    phone: &DeviceIdentity,
    secret: crate::join::JoinSecret<'_>,
    rl: &RateLimiter,
    shown: Option<&crate::join::InviteSecret>,
    name: &str,
) -> (Result<join::JoinOutcome>, Result<join::AdmitOutcome>) {
    let ((mut jtx, mut jrx), (mut atx, mut arx)) = pair();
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
        persist: None,
        device_code: None,
        invite: shown,
        on_invite: None,
        shared: None,
        persist_shared: None,
        legacy_people: true,
    };
    tokio::join!(
        async {
            let r = join(
                &mut jtx,
                &mut jrx,
                secret,
                phone,
                name,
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
    )
}

/// A nearby invite from the founder to `b` (accepting as `name`); returns what accept
/// returned and the entry the inviter made.
async fn nearby_invite(
    f: &Founder,
    b: &DeviceIdentity,
    name: &str,
    offer: &InviteOffer,
) -> (
    Result<(GroupConfig, Vec<MemberEntry>)>,
    MemberEntry,
    InviteOffer,
) {
    let ((atx, arx), (btx, brx)) = pair();
    let a = f.mgr.identity();
    let now = f
        .log
        .iter()
        .map(|e| e.hlc.plus_ms(1))
        .fold(Hlc::new(2_000, 0), Hlc::max);
    let (entry, (got, seen)) = tokio::join!(
        async {
            let mut ch = InviteChannel::initiate(atx, arx, a).await.unwrap();
            ch.offer(offer).await.unwrap();
            let InviteAnswer::Accepted(j) = ch.answer(Duration::from_secs(5)).await.unwrap() else {
                panic!("expected Accepted");
            };
            let entry = invite_entry(&f.log, a, &j, now, offer.mine).unwrap();
            let mut full = f.log.clone();
            if !full.iter().any(|e| e.id == entry.id) {
                full.push(entry.clone());
            }
            ch.welcome(&f.config, full).await.unwrap();
            entry
        },
        async {
            let mut ch = InviteChannel::respond(btx, brx, b).await.unwrap();
            let seen = ch.read_offer().await.unwrap();
            (
                ch.accept(b, name, DeviceKind::Iphone, seen.mine, None)
                    .await,
                seen,
            )
        }
    );
    (got, entry, seen)
}

fn push_new(f: &mut Founder, e: MemberEntry) {
    if !f.log.iter().any(|x| x.id == e.id) {
        f.log.push(e);
    }
}

#[tokio::test]
async fn password_join_code_join_and_nearby_invite_one_after_another_on_one_admitter() {
    // Case: the founder admits, in turn and each time from its updated log: a phone with the
    // password, a tablet with a "my device" invite code, a laptop by nearby invite; then a
    // fourth device with the password again.
    // Expected: every admission succeeds and every joiner's log verifies; persons: phone own,
    // tablet = founder's person, laptop own, fourth own; the final log has 5 members, all
    // current; the shared limiter holds no failure.
    let mut f = founder();
    let (_, rl) = limiter();
    let (phone, tablet, laptop, fourth) = (dev(2), dev(3), dev(4), dev(5));
    let (j, a) = code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P").await;
    j.unwrap();
    push_new(&mut f, a.unwrap().new_entry);
    let shown = crate::join::InviteSecret {
        code: "K7Q2M9XD".into(),
        my_device: true,
    };
    let (j, a) = code_or_password_join(
        &f,
        &tablet,
        JoinSecret::Invite("K7Q2M9XD"),
        &rl,
        Some(&shown),
        "T",
    )
    .await;
    assert!(j.unwrap().invited);
    push_new(&mut f, a.unwrap().new_entry);
    let (got, entry, _) = nearby_invite(&f, &laptop, "L", &the_offer()).await;
    got.unwrap();
    push_new(&mut f, entry);
    let (j, a) = code_or_password_join(&f, &fourth, JoinSecret::Password(PW), &rl, None, "F").await;
    let out = j.unwrap();
    push_new(&mut f, a.unwrap().new_entry);
    assert_eq!(out.log, f.log);
    let st = membership::verify_log(&f.config.group_id, &f.log).unwrap();
    assert_eq!(st.members.iter().filter(|m| !m.removed).count(), 5);
    assert_eq!(st.person_of(&phone.device()), Some(phone.device()));
    assert_eq!(st.person_of(&tablet.device()), Some(f.mgr.device()));
    assert_eq!(st.person_of(&laptop.device()), Some(laptop.device()));
    assert_eq!(st.person_of(&fourth.device()), Some(fourth.device()));
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn password_join_code_join_and_nearby_invite_interleaved_on_one_admitter() {
    // Case: a password join, an invite-code join and a nearby invite run at the same time
    // against the same founder state (same log snapshot, same limiter).
    // Expected: all three succeed; each entry is accepted on top of the others
    // (accept_members of all three onto the snapshot returns three entries); the merged log
    // verifies with 4 current members; the limiter holds no failure.
    let f = founder();
    let (_, rl) = limiter();
    let (phone, tablet, laptop) = (dev(2), dev(3), dev(4));
    let shown = crate::join::InviteSecret {
        code: "K7Q2M9XD".into(),
        my_device: false,
    };
    let offer = the_offer();
    let ((pj, pa), (cj, ca), (nj, ne, _)) = tokio::join!(
        code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P"),
        code_or_password_join(
            &f,
            &tablet,
            JoinSecret::Invite("K7Q2M9XD"),
            &rl,
            Some(&shown),
            "T"
        ),
        nearby_invite(&f, &laptop, "L", &offer)
    );
    pj.unwrap();
    cj.unwrap();
    nj.unwrap();
    let entries = vec![pa.unwrap().new_entry, ca.unwrap().new_entry, ne];
    let accepted = membership::accept_members(&f.log, &entries);
    assert_eq!(accepted.len(), 3);
    let merged = [f.log.clone(), accepted].concat();
    let st = membership::verify_log(&f.config.group_id, &merged).unwrap();
    assert_eq!(st.members.iter().filter(|m| !m.removed).count(), 4);
    assert_eq!(failures_recorded(&rl), 0);
}

#[tokio::test]
async fn a_lockout_from_wrong_passwords_also_blocks_the_invite_code_but_not_a_nearby_invite() {
    // Case: from one address, 5 wrong passwords; then the right invite code; then the right
    // password; meanwhile the founder invites the same device nearby.
    // Expected: the code join and the password join are both refused with TooManyAttempts
    // { 300 } (one limiter for both secrets); the nearby invite (inviter-initiated, no
    // limiter) admits the device as a new person.
    let f = founder();
    let (_, rl) = limiter();
    let phone = dev(2);
    for _ in 0..5 {
        let (j, _) =
            code_or_password_join(&f, &phone, JoinSecret::Password(WRONG), &rl, None, "P").await;
        assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    }
    let locked = CoreError::TooManyAttempts {
        retry_after_secs: 300,
    };
    let shown = crate::join::InviteSecret {
        code: "K7Q2M9XD".into(),
        my_device: false,
    };
    let (j, a) = code_or_password_join(
        &f,
        &phone,
        JoinSecret::Invite("K7Q2M9XD"),
        &rl,
        Some(&shown),
        "P",
    )
    .await;
    assert_eq!(j.unwrap_err(), locked);
    assert_eq!(a.unwrap_err(), locked);
    let (j, _) = code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P").await;
    assert_eq!(j.unwrap_err(), locked);
    let (got, entry, _) = nearby_invite(&f, &phone, "P", &the_offer()).await;
    let (_, log) = got.unwrap();
    assert!(log.contains(&entry));
    assert_eq!(
        membership::derive(&log).person_of(&phone.device()),
        Some(phone.device())
    );
}

#[tokio::test]
async fn wrong_codes_and_wrong_passwords_add_up_to_one_lockout() {
    // Case: from one address: 3 wrong passwords, then 2 wrong invite codes, then the right
    // password.
    // Expected: the first five fail with WrongPassword ×3 and WrongDeviceCode ×2; the sixth is
    // refused with TooManyAttempts { 300 } (both kinds of failure count together).
    let f = founder();
    let (_, rl) = limiter();
    let phone = dev(2);
    let shown = crate::join::InviteSecret {
        code: "K7Q2M9XD".into(),
        my_device: false,
    };
    for _ in 0..3 {
        let (j, _) =
            code_or_password_join(&f, &phone, JoinSecret::Password(WRONG), &rl, None, "P").await;
        assert_eq!(j.unwrap_err(), CoreError::WrongPassword);
    }
    for _ in 0..2 {
        let (j, _) = code_or_password_join(
            &f,
            &phone,
            JoinSecret::Invite("WRONG000"),
            &rl,
            Some(&shown),
            "P",
        )
        .await;
        assert_eq!(j.unwrap_err(), CoreError::WrongDeviceCode);
    }
    let (j, _) = code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P").await;
    assert_eq!(
        j.unwrap_err(),
        CoreError::TooManyAttempts {
            retry_after_secs: 300
        }
    );
}

#[tokio::test]
async fn a_device_that_joined_with_the_password_and_is_then_invited_nearby_is_added_once() {
    // Case: the phone joins with the password; later the founder (stale nearby list) invites
    // it nearby and it accepts with the same keys.
    // Expected: invite_entry hands back the phone's existing Add (same id); the welcome log
    // holds it once (2 entries); the phone stays its own person.
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = dev(2);
    let (_, a) = code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P").await;
    let first = a.unwrap().new_entry;
    push_new(&mut f, first.clone());
    let (got, entry, _) = nearby_invite(&f, &phone, "P", &the_offer()).await;
    assert_eq!(entry, first);
    let (_, log) = got.unwrap();
    assert_eq!(log.len(), 2);
    assert_eq!(log.iter().filter(|e| e.id == first.id).count(), 1);
}

#[tokio::test]
async fn a_removed_device_invited_nearby_after_a_password_change_rejoins_the_new_epoch() {
    // Case: the phone joins with the password, is removed, the founder changes the password
    // (epoch 2), then (a) the phone tries the old password, (b) the founder invites it nearby
    // with new keys, (c) the re-added phone retries a password join with the new password and
    // the same keys.
    // Expected: (a) WrongPassword; (b) the welcome carries the epoch 2 configuration and a
    // log [founder, Add, Remove, PasswordChanged, new Add] that verifies with the phone
    // current under its new keys; (c) a retried join: the admitter hands back the nearby
    // invite's entry (same id), no second Add.
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = dev(2);
    let (_, a) = code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P").await;
    push_new(&mut f, a.unwrap().new_entry);
    f.log.push(sign_entry(
        f.mgr.identity(),
        MemberOp::Remove {
            device: phone.device(),
        },
        Hlc::new(3_000, 0),
    ));
    let (cfg2, changed) = f
        .mgr
        .change_password("a brand new password", Hlc::new(3_100, 0))
        .unwrap();
    assert_eq!(cfg2.epoch, 2);
    f.config = cfg2.clone();
    f.log.push(changed);

    let (j, _) = code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P").await;
    assert_eq!(j.unwrap_err(), CoreError::WrongPassword);

    let again = DeviceIdentity::generate(phone.device());
    let (got, entry, _) = nearby_invite(&f, &again, "P", &the_offer()).await;
    let (cfg, log) = got.unwrap();
    assert_eq!(cfg, cfg2);
    assert_eq!(log.len(), 5);
    let st = membership::verify_log(&cfg2.group_id, &log).unwrap();
    let m = st.member(&phone.device()).unwrap();
    assert!(!m.removed);
    assert_eq!(m.sign_pub, again.sign_pub());
    push_new(&mut f, entry.clone());

    let (_, rl) = limiter();
    let (j, a) = code_or_password_join(
        &f,
        &again,
        JoinSecret::Password("a brand new password"),
        &rl,
        None,
        "P",
    )
    .await;
    j.unwrap();
    assert_eq!(a.unwrap().new_entry.id, entry.id);
}

#[test]
fn invite_entry_after_several_epochs_and_removals_signs_at_the_admitters_time() {
    // Case: a log [founder, Add phone, PasswordChanged 2, Remove phone, PasswordChanged 3];
    // invite_entry for the phone (new keys) and for a laptop at t = 9 000.
    // Expected: both are new Add entries at t = 9 000 signed by the founder, accepted
    // together on top of the log; the phone is current again, the laptop current; epochs
    // leave the entries unchanged (an Add carries no epoch).
    let f = founder();
    let a = f.mgr.identity();
    let phone = dev(2);
    let add = sign_entry(
        a,
        MemberOp::Add {
            device: phone.device(),
            name: "P".into(),
            kind: DeviceKind::Iphone,
            sign_pub: phone.sign_pub(),
            dh_pub: phone.dh_pub(),
            person: Some(phone.device()),
        },
        Hlc::new(2_000, 0),
    );
    let log = vec![
        f.log[0].clone(),
        add,
        sign_entry(
            a,
            MemberOp::PasswordChanged { epoch: 2 },
            Hlc::new(2_500, 0),
        ),
        sign_entry(
            a,
            MemberOp::Remove {
                device: phone.device(),
            },
            Hlc::new(3_000, 0),
        ),
        sign_entry(
            a,
            MemberOp::PasswordChanged { epoch: 3 },
            Hlc::new(3_500, 0),
        ),
    ];
    assert!(membership::verify_log(&f.config.group_id, &log).is_ok());
    let now = Hlc::new(9_000, 0);
    let again = DeviceIdentity::generate(phone.device());
    let laptop = dev(3);
    let e1 = invite_entry(
        &log,
        a,
        &joiner_of(&again, "P", DeviceKind::Iphone),
        now,
        false,
    )
    .unwrap();
    let e2 = invite_entry(
        &log,
        a,
        &joiner_of(&laptop, "L", DeviceKind::Mac),
        now,
        false,
    )
    .unwrap();
    for e in [&e1, &e2] {
        assert_eq!(e.hlc, now);
        assert_eq!(e.author, a.device());
    }
    let accepted = membership::accept_members(&log, &[e1, e2]);
    assert_eq!(accepted.len(), 2);
    let st = membership::verify_log(&f.config.group_id, &[log, accepted].concat()).unwrap();
    assert!(st.is_member(&phone.device()));
    assert!(st.is_member(&laptop.device()));
}

#[tokio::test]
async fn long_cjk_and_emoji_names_through_a_nearby_invite() {
    // Case: a nearby invite whose offer has a 64-emoji device name, a 64-CJK person name and
    // people with 70-character names; the invited device accepts as 64 CJK characters.
    // Expected: the invited device sees 32 emoji, 42 CJK characters and each person name cut
    // to ≤ 128 bytes; its entry name is 42 CJK characters (126 bytes); the welcome log
    // verifies (no name over the 128-byte limit).
    let f = founder();
    let b = dev(2);
    let offer = InviteOffer {
        name: "📱".repeat(64),
        kind: DeviceKind::Mac,
        person_name: Some("名".repeat(64)),
        people: vec!["é".repeat(70), "😀".repeat(70)],
        tag: None,
        port: 1,
        mine: false,
    };
    let (got, entry, seen) = nearby_invite(&f, &b, &"名".repeat(64), &offer).await;
    assert_eq!(seen.name, "📱".repeat(32));
    assert_eq!(seen.person_name, Some("名".repeat(42)));
    assert_eq!(seen.people, vec!["é".repeat(64), "😀".repeat(32)]);
    let MemberOp::Add { name, .. } = &entry.op else {
        panic!("an Add")
    };
    assert_eq!(*name, "名".repeat(42));
    assert_eq!(name.len(), 126);
    let (_, log) = got.unwrap();
    assert!(membership::verify_log(&f.config.group_id, &log).is_ok());
}

#[tokio::test]
async fn long_emoji_names_through_an_invite_code_join() {
    // Case: an invite-code join by a device named with 64 emoji, admitted by a founder whose
    // name is 64 CJK characters.
    // Expected: the joiner is admitted with 32 emoji (128 bytes); it sees the admitter's name
    // cut to 42 CJK characters; its log verifies.
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = dev(2);
    let shown = crate::join::InviteSecret {
        code: "K7Q2M9XD".into(),
        my_device: false,
    };
    let ((mut jtx, mut jrx), (mut atx, mut arx)) = pair();
    let long_admitter = "名".repeat(64);
    let ctx = AdmitContext {
        config: &f.config,
        log: &f.log,
        identity: f.mgr.identity(),
        rate_limiter: &rl,
        peer_addr: addr(),
        name: &long_admitter,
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
            let r = join(
                &mut jtx,
                &mut jrx,
                JoinSecret::Invite("K7Q2M9XD"),
                &phone,
                &"📱".repeat(64),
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
    let out = j.unwrap();
    let a = a.unwrap();
    assert_eq!(a.member.name, "📱".repeat(32));
    assert_eq!(out.admitter_name, "名".repeat(42));
    assert!(membership::verify_log(&f.config.group_id, &out.log).is_ok());
    f.log.push(a.new_entry);
}

// ================================================================== "Add my device" by invitation (`mine`)

/// A nearby invite by `inviter` (a member of `log`) to `b`: the offer says `offer_mine`, the
/// inviter makes the entry with `entry_mine`, the invited device accepts what it was shown.
/// Returns accept's result and invite_entry's result (on an error the inviter refuses).
async fn nearby_by(
    config: &GroupConfig,
    log: &[MemberEntry],
    inviter: &DeviceIdentity,
    b: &DeviceIdentity,
    offer_mine: bool,
    entry_mine: bool,
) -> (Result<(GroupConfig, Vec<MemberEntry>)>, Result<MemberEntry>) {
    let ((atx, arx), (btx, brx)) = pair();
    let now = log
        .iter()
        .map(|e| e.hlc.plus_ms(1))
        .fold(Hlc::new(2_000, 0), Hlc::max);
    let (entry, got) = tokio::join!(
        async {
            let mut ch = InviteChannel::initiate(atx, arx, inviter).await.unwrap();
            ch.offer(&InviteOffer {
                mine: offer_mine,
                ..the_offer()
            })
            .await
            .unwrap();
            let InviteAnswer::Accepted(j) = ch.answer(Duration::from_secs(5)).await.unwrap() else {
                panic!("expected Accepted");
            };
            let entry = invite_entry(log, inviter, &j, now, entry_mine);
            match &entry {
                Ok(e) => {
                    let mut full = log.to_vec();
                    if !full.iter().any(|x| x.id == e.id) {
                        full.push(e.clone());
                    }
                    ch.welcome(config, full).await.unwrap();
                }
                Err(_) => ch.refuse().await,
            }
            entry
        },
        async {
            let mut ch = InviteChannel::respond(btx, brx, b).await.unwrap();
            let seen = ch.read_offer().await.unwrap();
            assert_eq!(seen.mine, offer_mine);
            ch.accept(b, "My iPhone", DeviceKind::Iphone, seen.mine, None)
                .await
        }
    );
    (got, entry)
}

/// The founder's log with its second device (`dev(3)`, same person, joined with "Add my
/// device") and a teammate (`dev(4)`, own person).
async fn founder_with_second_device_and_teammate() -> (Founder, DeviceIdentity, DeviceIdentity) {
    let mut f = founder();
    let (_, rl) = limiter();
    let second = dev(3);
    let code_ok = |c: &str| c == "DEVCODE1";
    let (_, a, _) = attempt_as(
        &f,
        &second,
        PW,
        &rl,
        None,
        JoinAs::MyDevice {
            code: "DEVCODE1".into(),
        },
        Some(&code_ok),
    )
    .await;
    f.log.push(a.unwrap().new_entry);
    let mate = dev(4);
    let (_, a, _) = attempt(&f, &mate, PW, &rl, None).await;
    f.log.push(a.unwrap().new_entry);
    (f, second, mate)
}

#[tokio::test]
async fn the_mine_flag_on_the_wire() {
    // Case: a raw inviter sends an Invite with "mine": true, "mine": false, no "mine", and
    // "mine": 1.
    // Expected: read_offer gives mine true, false, false; the integer is refused with
    // Protocol("malformed invite message").
    let t = |s: &str| Value::Text(s.into());
    for (label, mine, want) in [
        ("true", Some(Value::Bool(true)), Ok(true)),
        ("false", Some(Value::Bool(false)), Ok(false)),
        ("absent", None, Ok(false)),
        (
            "integer",
            Some(Value::from(1u8)),
            Err(protocol("malformed invite message")),
        ),
    ] {
        let mut fields = vec![
            (t("v"), Value::from(1u8)),
            (t("name"), t("Mac")),
            (t("kind"), t("mac")),
            (t("port"), Value::from(7u8)),
        ];
        if let Some(m) = mine {
            fields.push((t("mine"), m));
        }
        let msg = Value::Map(vec![(t("Invite"), Value::Map(fields))]);
        let (a, b) = (dev(1), dev(2));
        let ((), got) = raw_inviter_vs(
            &a,
            &b,
            async |(mut tx, _rx, _, _)| raw_send(&mut tx, &msg).await,
            async |mut ch| ch.read_offer().await,
        )
        .await;
        assert_eq!(got.map(|o| o.mine), want, "{label}");
    }
}

#[test]
fn a_my_device_invite_entry_joins_the_inviters_person_for_every_kind() {
    // Case: invite_entry(mine = true) by the founder for a new device of each kind.
    // Expected: an Add with person = the founder's person (the founder itself), the device's
    // kind and keys; accepted by accept_members; the group then still has one person.
    let f = founder();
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
        let d = dev(10 + n as u8);
        let e = invite_entry(
            &f.log,
            f.mgr.identity(),
            &joiner_of(&d, "Dev", kind),
            Hlc::new(2_000, 0),
            true,
        )
        .unwrap();
        assert_eq!(
            e.op,
            MemberOp::Add {
                device: d.device(),
                name: "Dev".into(),
                kind,
                sign_pub: d.sign_pub(),
                dh_pub: d.dh_pub(),
                person: Some(f.mgr.device()),
            },
            "{kind:?}"
        );
        let accepted = membership::accept_members(&f.log, std::slice::from_ref(&e));
        assert_eq!(accepted, vec![e], "{kind:?}");
        let log = [f.log.clone(), accepted].concat();
        assert_eq!(membership::derive(&log).people().count(), 1, "{kind:?}");
    }
}

#[tokio::test]
async fn a_my_device_invite_by_a_persons_second_device_or_by_a_teammate() {
    // Case: in a group of the founder, its second device (same person) and a teammate:
    // invite_entry(mine = true) by (a) the second device, (b) the teammate, (c) the founder;
    // invite_entry(mine = false) by the second device.
    // Expected: (a), (c) person = the founder's person (now 3 devices); (b) person = the
    // teammate; the mine = false entry is its own person.
    let (f, second, mate) = founder_with_second_device_and_teammate().await;
    let now = Hlc::new(9_000, 0);
    let person = |by: &DeviceIdentity, mine: bool, n: u8| {
        let d = dev(n);
        let e = invite_entry(&f.log, by, &joiner_of(&d, "D", DeviceKind::Ipad), now, mine).unwrap();
        let MemberOp::Add { person, .. } = e.op else {
            panic!("an Add")
        };
        person
    };
    assert_eq!(person(&second, true, 20), Some(f.mgr.device()));
    assert_eq!(person(&mate, true, 21), Some(mate.device()));
    assert_eq!(person(f.mgr.identity(), true, 22), Some(f.mgr.device()));
    assert_eq!(person(&second, false, 23), Some(DeviceId([23; 16])));
}

#[tokio::test]
async fn a_my_device_invite_end_to_end_into_a_person_with_devices() {
    // Case: the founder's second device invites a new iPad with "Add my device"; the iPad
    // accepts what it was shown (mine).
    // Expected: accept succeeds; the iPad's person is the founder's person, which now has 3
    // current devices; the teammate keeps its own person.
    let (f, second, mate) = founder_with_second_device_and_teammate().await;
    let ipad = dev(5);
    let (got, entry) = nearby_by(&f.config, &f.log, &second, &ipad, true, true).await;
    let (_, log) = got.unwrap();
    assert!(log.contains(&entry.unwrap()));
    let st = membership::verify_log(&f.config.group_id, &log).unwrap();
    assert_eq!(st.person_of(&ipad.device()), Some(f.mgr.device()));
    let same: Vec<_> = st
        .members
        .iter()
        .filter(|m| !m.removed && m.person == f.mgr.device())
        .collect();
    assert_eq!(same.len(), 3);
    assert_eq!(st.person_of(&mate.device()), Some(mate.device()));
}

#[tokio::test]
async fn a_removed_inviter_cannot_add_its_device() {
    // Case: the founder's second device was removed; it still tries a my-device invite
    // (its stale log).
    // Expected: invite_entry fails with NotMember; the invited device is refused
    // (Protocol("invite refused")).
    let (mut f, second, _) = founder_with_second_device_and_teammate().await;
    f.log.push(sign_entry(
        f.mgr.identity(),
        MemberOp::Remove {
            device: second.device(),
        },
        Hlc::new(8_000, 0),
    ));
    let (got, entry) = nearby_by(&f.config, &f.log, &second, &dev(5), true, true).await;
    assert_eq!(entry, Err(CoreError::NotMember));
    assert_eq!(err_of(got), protocol("invite refused"));
}

#[tokio::test]
async fn the_invited_device_refuses_a_welcome_that_is_not_what_it_accepted() {
    // Case: the offer and the entry disagree: (a) offer mine, entry a new person; (b) offer
    // new person, entry mine; and the agreeing pairs (c) mine / mine, (d) new / new.
    // Expected: (a), (b) Protocol("welcome log does not admit this device"); (c) the
    // inviter's person; (d) its own person.
    let f = founder();
    for (offer_mine, entry_mine) in [(true, false), (false, true), (true, true), (false, false)] {
        let b = dev(2);
        let (got, _) = nearby_by(
            &f.config,
            &f.log,
            f.mgr.identity(),
            &b,
            offer_mine,
            entry_mine,
        )
        .await;
        let label = format!("offer {offer_mine}, entry {entry_mine}");
        if offer_mine != entry_mine {
            assert_eq!(
                err_of(got),
                protocol("welcome log does not admit this device"),
                "{label}"
            );
        } else {
            let (_, log) = got.unwrap();
            let want = if offer_mine {
                f.mgr.device()
            } else {
                b.device()
            };
            assert_eq!(
                membership::derive(&log).person_of(&b.device()),
                Some(want),
                "{label}"
            );
        }
    }
}

#[tokio::test]
async fn a_hostile_inviter_cannot_put_the_device_into_a_third_persons_devices() {
    // Case: the founder (inviter) offers "Add my device" but hand-signs an Add that puts the
    // invited device into the teammate's person (a person other than the inviter's), and sends
    // that welcome.
    // Expected: the membership rules already refuse that Add (only a device of that person
    // adds devices to it), so the log does not verify and accept fails with
    // Corrupt("membership log has invalid entries").
    let (f, _, mate) = founder_with_second_device_and_teammate().await;
    let a = f.mgr.identity();
    let b = dev(2);
    let ((), got) = raw_inviter_vs(
        a,
        &b,
        async |(mut tx, mut rx, _, _)| {
            let mut inv = invite_w(1);
            if let InviterW::Invite { mine, .. } = &mut inv {
                *mine = true;
            }
            raw_send(&mut tx, &inv).await;
            let InviteeW::Accepted { info } = raw_recv(&mut rx).await.unwrap() else {
                panic!()
            };
            let add = sign_entry(
                a,
                MemberOp::Add {
                    device: info.device,
                    name: info.name,
                    kind: info.kind,
                    sign_pub: info.sign_pub,
                    dh_pub: info.dh_pub,
                    person: Some(mate.device()),
                },
                Hlc::new(9_000, 0),
            );
            let log = [f.log.clone(), vec![add]].concat();
            assert_eq!(
                membership::verify_log(&f.config.group_id, &log).map(|_| ()),
                Err(CoreError::Corrupt(
                    "membership log has invalid entries".into()
                ))
            );
            raw_send(
                &mut tx,
                &InviterW::Welcome {
                    config: f.config.clone(),
                    log,
                },
            )
            .await;
        },
        async |mut ch| {
            let o = ch.read_offer().await.unwrap();
            assert!(o.mine);
            ch.accept(&b, "B", DeviceKind::Iphone, o.mine, None).await
        },
    )
    .await;
    assert_eq!(
        err_of(got),
        CoreError::Corrupt("membership log has invalid entries".into())
    );
}

#[tokio::test]
async fn a_my_device_invite_to_a_device_already_in_the_group_as_its_own_person_fails_cleanly() {
    // Case: the phone is already a member as its own person (password join); the founder
    // (stale list) sends it an "Add my device" invite and it accepts with the same keys.
    // Expected: invite_entry hands back the existing entry (a member is not moved to another
    // person); the phone refuses the welcome with Protocol("welcome log does not admit this
    // device") since it is not the founder's device; nothing new is signed.
    let mut f = founder();
    let (_, rl) = limiter();
    let phone = dev(2);
    let (_, a, _) = attempt(&f, &phone, PW, &rl, None).await;
    let existing = a.unwrap().new_entry;
    f.log.push(existing.clone());
    let (got, entry) = nearby_by(&f.config, &f.log, f.mgr.identity(), &phone, true, true).await;
    assert_eq!(entry, Ok(existing));
    assert_eq!(
        err_of(got),
        protocol("welcome log does not admit this device")
    );
}

#[tokio::test]
async fn a_my_device_invite_is_not_blocked_by_a_lockout_and_mixes_with_password_and_code_joins() {
    // Case: one address is locked out after 5 wrong invite codes; the founder then adds that
    // device by a my-device nearby invite; a second device joins with the password (new
    // person) and a third with a "my device" invite code, all on the updated log.
    // Expected: the code and password joins from the locked address are refused with
    // TooManyAttempts { 300 } before the invite; the nearby my-device invite succeeds (the
    // founder's person); then, with a fresh address limiter, the password joiner is its own
    // person and the code joiner the founder's person; final log: 4 current members, 2 persons.
    let mut f = founder();
    let (_, rl) = limiter();
    let shown = crate::join::InviteSecret {
        code: "K7Q2M9XD".into(),
        my_device: true,
    };
    let laptop = dev(2);
    for _ in 0..5 {
        let (j, _) = code_or_password_join(
            &f,
            &laptop,
            JoinSecret::Invite("WRONG000"),
            &rl,
            Some(&shown),
            "L",
        )
        .await;
        assert_eq!(j.unwrap_err(), CoreError::WrongDeviceCode);
    }
    let locked = CoreError::TooManyAttempts {
        retry_after_secs: 300,
    };
    let (j, _) = code_or_password_join(
        &f,
        &laptop,
        JoinSecret::Invite("K7Q2M9XD"),
        &rl,
        Some(&shown),
        "L",
    )
    .await;
    assert_eq!(j.unwrap_err(), locked);
    let (j, _) = code_or_password_join(&f, &laptop, JoinSecret::Password(PW), &rl, None, "L").await;
    assert_eq!(j.unwrap_err(), locked);

    let (got, entry) = nearby_by(&f.config, &f.log, f.mgr.identity(), &laptop, true, true).await;
    got.unwrap();
    push_new(&mut f, entry.unwrap());

    let (_, rl) = limiter();
    let (phone, tablet) = (dev(3), dev(4));
    let (j, a) = code_or_password_join(&f, &phone, JoinSecret::Password(PW), &rl, None, "P").await;
    j.unwrap();
    push_new(&mut f, a.unwrap().new_entry);
    let (j, a) = code_or_password_join(
        &f,
        &tablet,
        JoinSecret::Invite("K7Q2M9XD"),
        &rl,
        Some(&shown),
        "T",
    )
    .await;
    j.unwrap();
    push_new(&mut f, a.unwrap().new_entry);

    let st = membership::verify_log(&f.config.group_id, &f.log).unwrap();
    assert_eq!(st.members.iter().filter(|m| !m.removed).count(), 4);
    assert_eq!(st.person_of(&laptop.device()), Some(f.mgr.device()));
    assert_eq!(st.person_of(&phone.device()), Some(phone.device()));
    assert_eq!(st.person_of(&tablet.device()), Some(f.mgr.device()));
    assert_eq!(st.people().count(), 2);
}

#[tokio::test]
async fn a_device_that_left_can_be_invited_back_as_my_device_or_as_a_new_person() {
    // Case: the founder's second device leaves (signs its own Remove); then it is invited back
    // nearby with new keys (a) as "Add my device", (b) as a new person.
    // Expected: (a) a current member again in the founder's person; (b) a current member as its
    // own person; in both the old removal stays in the log and the log verifies.
    let (mut f, second, _) = founder_with_second_device_and_teammate().await;
    f.log.push(sign_entry(
        &second,
        MemberOp::Remove {
            device: second.device(),
        },
        Hlc::new(8_000, 0),
    ));
    assert!(membership::derive(&f.log).is_removed(&second.device()));
    for mine in [true, false] {
        let again = DeviceIdentity::generate(second.device());
        let (got, _) = nearby_by(&f.config, &f.log, f.mgr.identity(), &again, mine, mine).await;
        let (_, log) = got.unwrap();
        let st = membership::verify_log(&f.config.group_id, &log).unwrap();
        let m = st.member(&second.device()).unwrap();
        assert!(!m.removed, "mine {mine}");
        assert_eq!(m.sign_pub, again.sign_pub(), "mine {mine}");
        let want = if mine {
            f.mgr.device()
        } else {
            second.device()
        };
        assert_eq!(m.person, want, "mine {mine}");
        assert_eq!(log.len(), f.log.len() + 1, "mine {mine}");
    }
}

// ================================================================== a device back with new keys

/// The founder's group with a second device of the founder's person (device 30).
fn founder_with_device_30() -> (Founder, DeviceIdentity) {
    let mut f = founder();
    let d = dev(30);
    let e = invite_entry(
        &f.log,
        f.mgr.identity(),
        &joiner_of(&d, "Mac", DeviceKind::Mac),
        Hlc::new(2_000, 0),
        true,
    )
    .unwrap();
    f.log.push(e);
    (f, d)
}

#[test]
fn one_of_my_devices_back_with_new_keys_is_removed_and_added_again() {
    // Case: device 30 (the founder's Mac) lost its keys and comes back with new ones under the
    // same device id; the founder admits it with "Add my device" (invite_entries_in, mine).
    // Expected: two entries, Remove(30) then Add(30, new keys, the founder's person); both
    // accepted; afterwards 30 is a current member with the new keys only, the old keys are
    // nobody's, and the group still has one person with two devices.
    let (f, old) = founder_with_device_30();
    let new = DeviceIdentity::generate(old.device());
    let now = Hlc::new(5_000, 0);
    let entries = invite_entries_in(
        &f.log,
        f.mgr.identity(),
        &joiner_of(&new, "Mac", DeviceKind::Mac),
        now,
        true,
        None,
    )
    .unwrap();
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries[0].op,
        MemberOp::Remove {
            device: old.device()
        }
    );
    assert_eq!(
        entries[1].op,
        MemberOp::Add {
            device: old.device(),
            name: "Mac".into(),
            kind: DeviceKind::Mac,
            sign_pub: new.sign_pub(),
            dh_pub: new.dh_pub(),
            person: Some(f.mgr.device()),
        }
    );
    assert!(entries[0].hlc < entries[1].hlc);
    assert_eq!(membership::accept_members(&f.log, &entries), entries);
    let log = [f.log.clone(), entries].concat();
    let st = membership::derive(&log);
    let m = st.member(&old.device()).unwrap();
    assert!(!m.removed);
    assert_eq!((m.sign_pub, m.dh_pub), (new.sign_pub(), new.dh_pub()));
    assert_eq!(membership::member_by_dh_key(&log, &old.dh_pub()), None);
    assert_eq!(
        membership::member_by_dh_key(&log, &new.dh_pub()),
        Some(old.device())
    );
    assert_eq!(st.people().count(), 1);
    assert_eq!(st.members.iter().filter(|m| !m.removed).count(), 2);
}

#[test]
fn a_device_back_with_its_old_keys_gets_its_existing_entry_only() {
    // Case: invite_entries_in for device 30 with the keys it is listed with (a retried invite).
    // Expected: one entry, the existing Add (nothing removed).
    let (f, d) = founder_with_device_30();
    let entries = invite_entries_in(
        &f.log,
        f.mgr.identity(),
        &joiner_of(&d, "Mac", DeviceKind::Mac),
        Hlc::new(5_000, 0),
        true,
        None,
    )
    .unwrap();
    assert_eq!(entries, vec![f.log.last().unwrap().clone()]);
}

#[tokio::test]
async fn new_keys_for_a_listed_device_are_refused_outside_my_own_devices() {
    // Case: a device id that is a current member comes back with new keys, admitted:
    // (a) as a new person (mine = false); (b) by the founder as "my device" although it is the
    // teammate's device; (c) the inviter's own id with other keys; (d) through the old
    // single-entry invite_entry.
    // Expected: every one refused with Invalid("device id already in use") and nothing signed.
    let (f, second, mate) = founder_with_second_device_and_teammate().await;
    let now = Hlc::new(9_000, 0);
    let back = |of: &DeviceIdentity| DeviceIdentity::generate(of.device());
    let in_use = invalid("device id already in use");
    let try_ = |by: &DeviceIdentity, who: &DeviceIdentity, mine: bool| {
        err_of(invite_entries_in(
            &f.log,
            by,
            &joiner_of(who, "D", DeviceKind::Mac),
            now,
            mine,
            None,
        ))
    };
    assert_eq!(try_(f.mgr.identity(), &back(&second), false), in_use, "(a)");
    assert_eq!(try_(f.mgr.identity(), &back(&mate), true), in_use, "(b)");
    assert_eq!(try_(&second, &back(&second), true), in_use, "(c)");
    // The founder is the second device's own person: it may be re-added by it.
    let founder_back = back(f.mgr.identity());
    let ok = invite_entries_in(
        &f.log,
        &second,
        &joiner_of(&founder_back, "Founder", DeviceKind::Mac),
        now,
        true,
        None,
    )
    .unwrap();
    assert_eq!(ok.len(), 2);
    assert_eq!(membership::accept_members(&f.log, &ok), ok);
    assert_eq!(
        err_of(invite_entry(
            &f.log,
            f.mgr.identity(),
            &joiner_of(&back(&second), "D", DeviceKind::Mac),
            now,
            true,
        )),
        in_use,
        "(d)"
    );
}
