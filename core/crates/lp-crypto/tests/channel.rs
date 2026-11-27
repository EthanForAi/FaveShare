//! The Noise XX channel between members: handshake failures, message sizes, fragmentation,
//! tampering, replay, reordering, truncation and what happens after an error.

mod common;

use common::{dev, link, pair, TReceiver, TSender};
use lp_crypto::channel::{
    HANDSHAKE_STEP_TIMEOUT, MAX_FRAGMENT, NOISE_MAX_MSG, NOISE_PARAMS, PROLOGUE_PREFIX,
};
use lp_crypto::{
    secure_initiate, secure_respond, session_prologue, DeviceIdentity, SecureReceiver, SecureSender,
};
use lp_model::ids::Key32;
use lp_model::{CoreError, FrameReceiver, FrameSender, Result, MAX_FRAME_BYTES};
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Secure = (SecureSender<TSender>, SecureReceiver<TReceiver>, Key32);

fn prologue() -> Vec<u8> {
    session_prologue(&[9; 16])
}

fn auth_failed() -> CoreError {
    CoreError::Crypto("message failed authentication".into())
}

fn handshake_failed() -> CoreError {
    CoreError::Crypto("noise handshake failed (different group or bad key)".into())
}

fn bad_size() -> CoreError {
    CoreError::Protocol("bad encrypted message size".into())
}

fn err_of<T>(r: Result<T>) -> CoreError {
    match r {
        Ok(_) => panic!("expected an error"),
        Err(e) => e,
    }
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

/// A completed session between two fresh identities over a direct in-memory link.
async fn session() -> (Secure, Secure) {
    let a = dev(1);
    let b = dev(2);
    let p = prologue();
    let ((atx, arx), (btx, brx)) = pair();
    let (ra, rb) = tokio::join!(
        secure_initiate(atx, arx, &a, &p),
        secure_respond(btx, brx, &b, &p)
    );
    (ra.unwrap(), rb.unwrap())
}

/// A session where the test carries every A→B transport message by hand.
struct Intercepted {
    a_tx: SecureSender<TSender>,
    b_rx: SecureReceiver<TReceiver>,
    /// Raw (encrypted) messages A has sent and that were not yet delivered.
    from_a: TReceiver,
    /// Feeds B's receiver.
    to_b: TSender,
}

impl Intercepted {
    async fn new() -> Self {
        let a = dev(1);
        let b = dev(2);
        let p = prologue();
        let (a_out, mut from_a) = link();
        let (mut to_b, b_in) = link();
        let (b_out, a_in) = link();
        let forward = async {
            // Handshake messages 1 and 3 travel from A to B.
            for _ in 0..2 {
                let m = from_a.recv().await.unwrap().unwrap();
                to_b.send(m).await.unwrap();
            }
        };
        let (ra, rb, ()) = tokio::join!(
            secure_initiate(a_out, a_in, &a, &p),
            secure_respond(b_out, b_in, &b, &p),
            forward
        );
        let (a_tx, _a_rx, _) = ra.unwrap();
        let (_b_tx, b_rx, _) = rb.unwrap();
        Intercepted {
            a_tx,
            b_rx,
            from_a,
            to_b,
        }
    }

    /// Next encrypted message A put on the wire.
    async fn take(&mut self) -> Vec<u8> {
        self.from_a.recv().await.unwrap().unwrap()
    }

    async fn deliver(&mut self, m: Vec<u8>) {
        self.to_b.send(m).await.unwrap();
    }
}

/// The other end of a session, driven directly with `snow` so that the test can send
/// messages the product's own sender never would.
struct RawPeer {
    state: snow::StatelessTransportState,
    tx: TSender,
    nonce: u64,
}

impl RawPeer {
    /// Encrypts `flag || data` with the next nonce and sends it.
    async fn send_fragment(&mut self, flag: u8, data: &[u8]) {
        let mut plain = vec![flag];
        plain.extend_from_slice(data);
        let mut out = vec![0u8; plain.len() + 16];
        let n = self
            .state
            .write_message(self.nonce, &plain, &mut out)
            .unwrap();
        out.truncate(n);
        self.nonce += 1;
        self.tx.send(out).await.unwrap();
    }
}

/// Completes a handshake as a raw `snow` responder against the product's initiator.
async fn session_with_raw_responder() -> (Secure, RawPeer) {
    let a = dev(1);
    let p = prologue();
    let ((atx, arx), (mut btx, mut brx)) = pair();
    let raw = async {
        let params: snow::params::NoiseParams = NOISE_PARAMS.parse().unwrap();
        let key = snow::Builder::new(params.clone())
            .generate_keypair()
            .unwrap();
        let mut hs = snow::Builder::new(params)
            .local_private_key(&key.private)
            .prologue(&p)
            .build_responder()
            .unwrap();
        let mut buf = vec![0u8; NOISE_MAX_MSG];
        let m1 = brx.recv().await.unwrap().unwrap();
        hs.read_message(&m1, &mut buf).unwrap();
        let n = hs.write_message(&[], &mut buf).unwrap();
        btx.send(buf[..n].to_vec()).await.unwrap();
        let m3 = brx.recv().await.unwrap().unwrap();
        hs.read_message(&m3, &mut buf).unwrap();
        (hs.into_stateless_transport_mode().unwrap(), key.public)
    };
    let (ra, (state, raw_public)) = tokio::join!(secure_initiate(atx, arx, &a, &p), raw);
    let secure = ra.unwrap();
    assert_eq!(secure.2 .0.to_vec(), raw_public);
    (
        secure,
        RawPeer {
            state,
            tx: btx,
            nonce: 0,
        },
    )
}

// ================================================================== constants and prologue

#[test]
fn channel_constants() {
    // Case: the public constants of the channel.
    // Expected: Noise XX with X25519 / ChaCha20-Poly1305 / BLAKE2s; 65 535-byte messages;
    // 65 518 payload bytes per message (65 535 − 16 tag − 1 flag); 15 s per handshake step.
    assert_eq!(NOISE_PARAMS, "Noise_XX_25519_ChaChaPoly_BLAKE2s");
    assert_eq!(NOISE_MAX_MSG, 65_535);
    assert_eq!(MAX_FRAGMENT, 65_518);
    assert_eq!(HANDSHAKE_STEP_TIMEOUT, Duration::from_secs(15));
    assert_eq!(PROLOGUE_PREFIX, b"localpocket-v1");
}

#[test]
fn session_prologue_is_the_prefix_followed_by_the_group_id() {
    // Case: group id 0x00..=0x0f.
    // Expected: the 14 bytes "localpocket-v1" followed by the 16 id bytes (30 bytes).
    let id: [u8; 16] = std::array::from_fn(|i| i as u8);
    let p = session_prologue(&id);
    assert_eq!(p.len(), 30);
    assert_eq!(&p[..14], b"localpocket-v1");
    assert_eq!(&p[14..], &id);
    assert_ne!(session_prologue(&[1; 16]), session_prologue(&[2; 16]));
}

// ================================================================== handshake

#[tokio::test]
async fn handshake_reports_the_peers_static_key_on_both_sides() {
    // Case: A initiates, B responds, same prologue.
    // Expected: A learns B's Noise key and B learns A's.
    let a = dev(1);
    let b = dev(2);
    let p = prologue();
    let ((atx, arx), (btx, brx)) = pair();
    let (ra, rb) = tokio::join!(
        secure_initiate(atx, arx, &a, &p),
        secure_respond(btx, brx, &b, &p)
    );
    assert_eq!(ra.unwrap().2, b.dh_pub());
    assert_eq!(rb.unwrap().2, a.dh_pub());
}

#[tokio::test]
async fn handshake_messages_have_the_noise_xx_sizes() {
    // Case: record every frame of a handshake (empty payloads).
    // Expected: three messages — 32 bytes (e), 96 bytes (e, ee, s, es) from the responder,
    // 64 bytes (s, se) — and nothing else.
    let a = dev(1);
    let b = dev(2);
    let p = prologue();
    let tap_a = Arc::new(Mutex::new(Vec::new()));
    let tap_b = Arc::new(Mutex::new(Vec::new()));
    let ((mut atx, arx), (mut btx, brx)) = pair();
    atx.tap = Some(tap_a.clone());
    btx.tap = Some(tap_b.clone());
    let (ra, rb) = tokio::join!(
        secure_initiate(atx, arx, &a, &p),
        secure_respond(btx, brx, &b, &p)
    );
    ra.unwrap();
    rb.unwrap();
    let sizes = |t: &Arc<Mutex<Vec<Vec<u8>>>>| -> Vec<usize> {
        t.lock().unwrap().iter().map(Vec::len).collect()
    };
    assert_eq!(sizes(&tap_a), [32, 64]);
    assert_eq!(sizes(&tap_b), [96]);
}

#[tokio::test]
async fn handshake_fails_when_the_prologues_differ() {
    // Case: prologues of two different groups; a prologue that is a prefix of the other; an
    // empty prologue against a group prologue.
    // Expected: the initiator fails with the "noise handshake failed" Crypto error at message
    // 2; the responder ends with Closed (the initiator went away).
    let cases: [(Vec<u8>, Vec<u8>); 3] = [
        (session_prologue(&[1; 16]), session_prologue(&[2; 16])),
        (
            session_prologue(&[1; 16]),
            session_prologue(&[1; 16])[..29].to_vec(),
        ),
        (Vec::new(), session_prologue(&[1; 16])),
    ];
    for (i, (pa, pb)) in cases.into_iter().enumerate() {
        let a = dev(1);
        let b = dev(2);
        let ((atx, arx), (btx, brx)) = pair();
        let (ra, rb) = tokio::join!(
            secure_initiate(atx, arx, &a, &pa),
            secure_respond(btx, brx, &b, &pb)
        );
        assert_eq!(err_of(ra), handshake_failed(), "case {i}");
        assert_eq!(err_of(rb), CoreError::Closed, "case {i}");
    }
}

/// Runs a handshake in which the `index`-th frame on the wire (0 = message 1) is replaced by
/// `mutate(frame)`.
async fn handshake_with_modified_message(
    index: usize,
    mutate: impl Fn(Vec<u8>) -> Vec<u8>,
) -> (Result<Secure>, Result<Secure>) {
    let a = dev(1);
    let b = dev(2);
    let p = prologue();
    let (a_out, mut from_a) = link();
    let (mut to_b, b_in) = link();
    let (b_out, mut from_b) = link();
    let (mut to_a, a_in) = link();
    let relay = async {
        // Wire order: m1 (A→B), m2 (B→A), m3 (A→B).
        for i in 0..3 {
            let (src, dst) = if i == 1 {
                (&mut from_b, &mut to_a)
            } else {
                (&mut from_a, &mut to_b)
            };
            let Some(m) = src.recv().await.unwrap() else {
                break;
            };
            let m = if i == index { mutate(m) } else { m };
            if dst.send(m).await.is_err() {
                break;
            }
        }
        drop((to_a, to_b));
    };
    let (ra, rb, ()) = tokio::join!(
        async {
            let r = secure_initiate(a_out, a_in, &a, &p).await;
            r
        },
        async {
            let r = secure_respond(b_out, b_in, &b, &p).await;
            r
        },
        relay
    );
    (ra, rb)
}

#[tokio::test]
async fn a_modified_handshake_message_fails_the_handshake() {
    // Case: one bit is flipped in handshake message 1, 2 or 3 (in transit).
    // Expected: message 1 or 2 changed → the initiator fails with the handshake Crypto error
    // and the responder sees Closed; message 3 changed → the responder fails with the
    // handshake Crypto error (the initiator has already finished its part).
    let flip_last = |mut m: Vec<u8>| {
        let last = m.len() - 1;
        m[last] ^= 0x01;
        m
    };
    for index in [0usize, 1] {
        let (ra, rb) = handshake_with_modified_message(index, flip_last).await;
        assert_eq!(err_of(ra), handshake_failed(), "message {}", index + 1);
        assert_eq!(err_of(rb), CoreError::Closed, "message {}", index + 1);
    }
    let (ra, rb) = handshake_with_modified_message(2, flip_last).await;
    assert!(
        ra.is_ok(),
        "the initiator finished before message 3 was changed"
    );
    assert_eq!(err_of(rb), handshake_failed());
}

#[tokio::test]
async fn a_truncated_or_empty_handshake_message_fails_the_handshake() {
    // Case: message 2 cut to 95 bytes; message 2 replaced by an empty frame; message 1 cut to
    // 31 bytes.
    // Expected: the side reading the damaged message fails with the handshake Crypto error.
    let (ra, _) = handshake_with_modified_message(1, |mut m| {
        m.truncate(95);
        m
    })
    .await;
    assert_eq!(err_of(ra), handshake_failed());
    let (ra, _) = handshake_with_modified_message(1, |_| Vec::new()).await;
    assert_eq!(err_of(ra), handshake_failed());
    let (_, rb) = handshake_with_modified_message(0, |mut m| {
        m.truncate(31);
        m
    })
    .await;
    assert_eq!(err_of(rb), handshake_failed());
}

#[tokio::test]
async fn an_oversized_handshake_message_is_a_protocol_error() {
    // Case: handshake message 2 replaced by 65 535 zero bytes (largest allowed size, wrong
    // content) and by 65 536 bytes (over the Noise limit); message 1 replaced by 65 536 bytes.
    // Expected: 65 535 → the handshake Crypto error; 65 536 →
    // Protocol("handshake message too large") on the side that reads it.
    let (ra, _) = handshake_with_modified_message(1, |_| vec![0u8; 65_535]).await;
    assert_eq!(err_of(ra), handshake_failed());
    let (ra, _) = handshake_with_modified_message(1, |_| vec![0u8; 65_536]).await;
    assert_eq!(
        err_of(ra),
        CoreError::Protocol("handshake message too large".into())
    );
    let (_, rb) = handshake_with_modified_message(0, |_| vec![0u8; 65_536]).await;
    assert_eq!(
        err_of(rb),
        CoreError::Protocol("handshake message too large".into())
    );
}

#[tokio::test]
async fn extra_bytes_in_message_1_are_caught_by_the_initiator_at_message_2() {
    // Case: handshake message 1 (not yet protected by any key) is replaced in transit by
    // 65 535 zero bytes.
    // Expected: the responder cannot tell yet and answers; the initiator rejects message 2
    // with the handshake Crypto error (the transcripts differ), and the responder then sees
    // the connection close. No session is established.
    let (ra, rb) = handshake_with_modified_message(0, |_| vec![0u8; 65_535]).await;
    assert_eq!(err_of(ra), handshake_failed());
    assert_eq!(err_of(rb), CoreError::Closed);
}

#[tokio::test]
async fn peer_closing_during_the_handshake_is_reported_as_closed() {
    // Case: the responder's peer closes without sending anything; the initiator's peer closes
    // after receiving message 1; the responder's peer closes after message 2.
    // Expected: CoreError::Closed in all three cases.
    let b = dev(2);
    let p = prologue();
    let ((atx, arx), (btx, brx)) = pair();
    drop((atx, arx));
    assert_eq!(
        err_of(secure_respond(btx, brx, &b, &p).await),
        CoreError::Closed
    );

    let a = dev(1);
    let ((atx, arx), (btx, mut brx)) = pair();
    let peer = async {
        let m1 = brx.recv().await.unwrap();
        assert_eq!(m1.map(|m| m.len()), Some(32));
        drop(btx);
    };
    let (ra, ()) = tokio::join!(secure_initiate(atx, arx, &a, &p), peer);
    assert_eq!(err_of(ra), CoreError::Closed);

    // A real initiator that is dropped after message 1 has been answered.
    let ((mut atx, mut arx), (btx, brx)) = pair();
    let peer = async {
        let params: snow::params::NoiseParams = NOISE_PARAMS.parse().unwrap();
        let key = snow::Builder::new(params.clone())
            .generate_keypair()
            .unwrap();
        let mut hs = snow::Builder::new(params)
            .local_private_key(&key.private)
            .prologue(&p)
            .build_initiator()
            .unwrap();
        let mut buf = vec![0u8; NOISE_MAX_MSG];
        let n = hs.write_message(&[], &mut buf).unwrap();
        atx.send(buf[..n].to_vec()).await.unwrap();
        let m2 = arx.recv().await.unwrap().unwrap();
        assert_eq!(m2.len(), 96);
        drop((atx, arx));
    };
    let (rb, ()) = tokio::join!(secure_respond(btx, brx, &b, &p), peer);
    assert_eq!(err_of(rb), CoreError::Closed);
}

#[tokio::test(start_paused = true)]
async fn a_silent_peer_times_out_each_handshake_step_after_15_seconds() {
    // Case: the responder never receives message 1; the initiator never receives message 2
    // (the peer keeps the connection open but sends nothing).
    // Expected: CoreError::Timeout after 15 s in both cases.
    let a = dev(1);
    let b = dev(2);
    let p = prologue();

    let ((_atx, _arx), (btx, brx)) = pair();
    let start = tokio::time::Instant::now();
    assert_eq!(
        err_of(secure_respond(btx, brx, &b, &p).await),
        CoreError::Timeout
    );
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_secs(15) && waited < Duration::from_secs(16),
        "{waited:?}"
    );

    let ((atx, arx), (_btx, _brx)) = pair();
    let start = tokio::time::Instant::now();
    assert_eq!(
        err_of(secure_initiate(atx, arx, &a, &p).await),
        CoreError::Timeout
    );
    let waited = start.elapsed();
    assert!(
        waited >= Duration::from_secs(15) && waited < Duration::from_secs(16),
        "{waited:?}"
    );
}

#[tokio::test]
async fn two_initiators_cannot_complete_a_handshake() {
    // Case: both sides run the initiator role (wrong role on one side).
    // Expected: both fail with the handshake Crypto error (each reads the other's 32-byte
    // message 1 where message 2 is expected).
    let a = dev(1);
    let b = dev(2);
    let p = prologue();
    let ((atx, arx), (btx, brx)) = pair();
    let (ra, rb) = tokio::join!(
        secure_initiate(atx, arx, &a, &p),
        secure_initiate(btx, brx, &b, &p)
    );
    assert_eq!(err_of(ra), handshake_failed());
    assert_eq!(err_of(rb), handshake_failed());
}

#[tokio::test(start_paused = true)]
async fn two_responders_time_out() {
    // Case: both sides run the responder role.
    // Expected: both wait for message 1 and fail with Timeout.
    let a = dev(1);
    let b = dev(2);
    let p = prologue();
    let ((atx, arx), (btx, brx)) = pair();
    // Keep both directions open after one side gives up, so that each side's result does not
    // depend on which of them is polled first when the two timeouts fire together.
    let _keep_open = (atx.tx.clone(), btx.tx.clone());
    let (ra, rb) = tokio::join!(
        secure_respond(atx, arx, &a, &p),
        secure_respond(btx, brx, &b, &p)
    );
    assert_eq!(err_of(ra), CoreError::Timeout);
    assert_eq!(err_of(rb), CoreError::Timeout);
}

#[tokio::test]
async fn the_same_identity_can_run_many_sessions() {
    // Case: one pair of identities performs three handshakes in a row.
    // Expected: each succeeds and reports the same peer keys.
    let a = dev(1);
    let b = dev(2);
    let p = prologue();
    for round in 0..3 {
        let ((atx, arx), (btx, brx)) = pair();
        let (ra, rb) = tokio::join!(
            secure_initiate(atx, arx, &a, &p),
            secure_respond(btx, brx, &b, &p)
        );
        assert_eq!(ra.unwrap().2, b.dh_pub(), "round {round}");
        assert_eq!(rb.unwrap().2, a.dh_pub(), "round {round}");
    }
}

// ================================================================== transport: sizes and fragmentation

#[tokio::test]
async fn ciphertext_sizes_and_fragment_counts() {
    // Case: frames of 0, 1, 65 517, 65 518 (one full fragment), 65 519, 131 036 (two full
    // fragments) and 131 037 bytes.
    // Expected: each fragment is one message of payload + 17 bytes (flag + tag); the frame is
    // split into ceil(len / 65 518) messages (at least one), and arrives intact.
    let mut s = Intercepted::new().await;
    let rows: [(usize, &[usize]); 7] = [
        (0, &[17]),
        (1, &[18]),
        (65_517, &[65_534]),
        (65_518, &[65_535]),
        (65_519, &[65_535, 18]),
        (131_036, &[65_535, 65_535]),
        (131_037, &[65_535, 65_535, 18]),
    ];
    for (len, want_sizes) in rows {
        let frame = pattern(len);
        s.a_tx.send(frame.clone()).await.unwrap();
        let mut sizes = Vec::new();
        for _ in 0..want_sizes.len() {
            let m = s.take().await;
            sizes.push(m.len());
            s.deliver(m).await;
        }
        assert_eq!(sizes, want_sizes, "frame of {len} bytes");
        let got = s.b_rx.recv().await.unwrap().unwrap();
        assert!(got == frame, "frame of {len} bytes arrived changed");
    }
}

#[tokio::test]
async fn the_largest_frame_takes_33_messages_and_one_byte_more_is_refused() {
    // Case: a frame of exactly MAX_FRAME_BYTES (2 MiB); then one of MAX_FRAME_BYTES + 1.
    // Expected: 33 messages (32 full fragments + 576 bytes) and the frame arrives intact; the
    // larger frame is refused with Invalid("frame of 2097153 bytes exceeds the limit") without
    // putting anything on the wire, and the sender keeps working.
    let mut s = Intercepted::new().await;
    let frame = pattern(MAX_FRAME_BYTES);
    s.a_tx.send(frame.clone()).await.unwrap();
    let mut count = 0;
    let mut last_len = 0;
    while let Ok(m) = s.from_a.0.try_recv() {
        count += 1;
        last_len = m.len();
        s.deliver(m).await;
    }
    assert_eq!(count, 33);
    assert_eq!(last_len, MAX_FRAME_BYTES - 32 * MAX_FRAGMENT + 17);
    let got = s.b_rx.recv().await.unwrap().unwrap();
    assert!(got == frame, "the 2 MiB frame arrived changed");

    assert_eq!(
        s.a_tx.send(vec![0u8; MAX_FRAME_BYTES + 1]).await,
        Err(CoreError::Invalid(
            "frame of 2097153 bytes exceeds the limit".into()
        ))
    );
    assert!(s.from_a.0.try_recv().is_err(), "nothing was sent");
    s.a_tx.send(b"still works".to_vec()).await.unwrap();
    let m = s.take().await;
    s.deliver(m).await;
    assert_eq!(s.b_rx.recv().await, Ok(Some(b"still works".to_vec())));
}

#[tokio::test]
async fn a_thousand_frames_arrive_in_order() {
    // Case: 1 000 numbered frames in one direction and 10 in the other.
    // Expected: all arrive in order (each direction counts its own nonces from 0).
    let ((mut a_tx, mut a_rx, _), (mut b_tx, mut b_rx, _)) = session().await;
    for i in 0..1000u32 {
        a_tx.send(i.to_be_bytes().to_vec()).await.unwrap();
    }
    for i in 0..10u32 {
        b_tx.send(i.to_be_bytes().to_vec()).await.unwrap();
    }
    for i in 0..1000u32 {
        assert_eq!(b_rx.recv().await, Ok(Some(i.to_be_bytes().to_vec())));
    }
    for i in 0..10u32 {
        assert_eq!(a_rx.recv().await, Ok(Some(i.to_be_bytes().to_vec())));
    }
}

#[tokio::test]
async fn the_same_plaintext_never_produces_the_same_ciphertext() {
    // Case: the same frame sent twice in one session, and once in a second session between
    // two other identities.
    // Expected: three different ciphertexts, none containing the plaintext.
    let plain = b"the same clipboard text".to_vec();
    let mut s1 = Intercepted::new().await;
    s1.a_tx.send(plain.clone()).await.unwrap();
    s1.a_tx.send(plain.clone()).await.unwrap();
    let c1 = s1.take().await;
    let c2 = s1.take().await;
    let mut s2 = Intercepted::new().await;
    s2.a_tx.send(plain.clone()).await.unwrap();
    let c3 = s2.take().await;
    assert_ne!(c1, c2);
    assert_ne!(c1, c3);
    assert_ne!(c2, c3);
    for c in [&c1, &c2, &c3] {
        assert_eq!(c.len(), plain.len() + 17);
        assert!(!c.windows(plain.len()).any(|w| w == plain.as_slice()));
    }
}

// ================================================================== transport: tampering, replay, order

#[tokio::test]
async fn a_flipped_bit_anywhere_in_a_message_is_detected() {
    // Case: one bit flipped in the first byte, in the middle, and in the last byte (the tag)
    // of an encrypted message.
    // Expected: Crypto("message failed authentication") each time; the receiver then stays
    // Closed even for intact messages.
    for position in ["first", "middle", "last"] {
        let mut s = Intercepted::new().await;
        s.a_tx.send(pattern(100)).await.unwrap();
        s.a_tx.send(b"intact".to_vec()).await.unwrap();
        let mut m = s.take().await;
        let i = match position {
            "first" => 0,
            "middle" => m.len() / 2,
            _ => m.len() - 1,
        };
        m[i] ^= 0x01;
        s.deliver(m).await;
        assert_eq!(s.b_rx.recv().await, Err(auth_failed()), "{position}");
        let intact = s.take().await;
        s.deliver(intact).await;
        assert_eq!(s.b_rx.recv().await, Err(CoreError::Closed), "{position}");
        assert_eq!(s.b_rx.recv().await, Err(CoreError::Closed), "{position}");
    }
}

#[tokio::test]
async fn a_replayed_message_is_rejected() {
    // Case: the same encrypted message is delivered twice.
    // Expected: the first delivery yields the frame; the replay fails authentication (the
    // receiver expects the next nonce).
    let mut s = Intercepted::new().await;
    s.a_tx.send(b"pay once".to_vec()).await.unwrap();
    let m = s.take().await;
    s.deliver(m.clone()).await;
    assert_eq!(s.b_rx.recv().await, Ok(Some(b"pay once".to_vec())));
    s.deliver(m).await;
    assert_eq!(s.b_rx.recv().await, Err(auth_failed()));
    assert_eq!(s.b_rx.recv().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn reordered_messages_are_rejected() {
    // Case: two messages are delivered in swapped order.
    // Expected: authentication fails on the first one delivered; nothing is handed out.
    let mut s = Intercepted::new().await;
    s.a_tx.send(b"first".to_vec()).await.unwrap();
    s.a_tx.send(b"second".to_vec()).await.unwrap();
    let m1 = s.take().await;
    let m2 = s.take().await;
    s.deliver(m2).await;
    s.deliver(m1).await;
    assert_eq!(s.b_rx.recv().await, Err(auth_failed()));
    assert_eq!(s.b_rx.recv().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn a_dropped_message_is_detected_at_the_next_one() {
    // Case: the first of two messages is lost in transit.
    // Expected: the second fails authentication (no silent gap in the stream).
    let mut s = Intercepted::new().await;
    s.a_tx.send(b"lost".to_vec()).await.unwrap();
    s.a_tx.send(b"arrives".to_vec()).await.unwrap();
    let _lost = s.take().await;
    let m2 = s.take().await;
    s.deliver(m2).await;
    assert_eq!(s.b_rx.recv().await, Err(auth_failed()));
}

#[tokio::test]
async fn a_message_from_another_session_is_rejected() {
    // Case: a message encrypted in one session is injected into another session.
    // Expected: authentication fails.
    let mut s1 = Intercepted::new().await;
    let mut s2 = Intercepted::new().await;
    s1.a_tx.send(b"session one".to_vec()).await.unwrap();
    let foreign = s1.take().await;
    s2.deliver(foreign).await;
    assert_eq!(s2.b_rx.recv().await, Err(auth_failed()));
}

#[tokio::test]
async fn messages_of_impossible_size_are_protocol_errors() {
    // Case: an encrypted message of 0 bytes, of 16 bytes (a tag without the flag byte) and of
    // 65 536 bytes arrives.
    // Expected: Protocol("bad encrypted message size") each time; afterwards Closed.
    for len in [0usize, 16, 65_536] {
        let mut s = Intercepted::new().await;
        s.deliver(vec![0u8; len]).await;
        assert_eq!(s.b_rx.recv().await, Err(bad_size()), "{len} bytes");
        assert_eq!(s.b_rx.recv().await, Err(CoreError::Closed), "{len} bytes");
    }
}

#[tokio::test]
async fn a_message_cut_short_in_transit_fails_authentication() {
    // Case: a 100-byte frame's message (117 bytes) loses its last byte; another loses all but
    // 17 bytes; a 17-byte message of zeros arrives.
    // Expected: Crypto("message failed authentication") each time.
    for keep in [116usize, 17] {
        let mut s = Intercepted::new().await;
        s.a_tx.send(pattern(100)).await.unwrap();
        let mut m = s.take().await;
        assert_eq!(m.len(), 117);
        m.truncate(keep);
        s.deliver(m).await;
        assert_eq!(s.b_rx.recv().await, Err(auth_failed()), "kept {keep} bytes");
    }
    let mut s = Intercepted::new().await;
    s.deliver(vec![0u8; 17]).await;
    assert_eq!(s.b_rx.recv().await, Err(auth_failed()));
}

// ================================================================== transport: close

#[tokio::test]
async fn close_between_frames_is_a_clean_end() {
    // Case: A sends one frame and closes.
    // Expected: B receives the frame, then Ok(None), and Ok(None) again.
    let mut s = Intercepted::new().await;
    s.a_tx.send(b"bye".to_vec()).await.unwrap();
    let m = s.take().await;
    s.deliver(m).await;
    let Intercepted { mut b_rx, to_b, .. } = s;
    drop(to_b);
    assert_eq!(b_rx.recv().await, Ok(Some(b"bye".to_vec())));
    assert_eq!(b_rx.recv().await, Ok(None));
    assert_eq!(b_rx.recv().await, Ok(None));
}

#[tokio::test]
async fn close_inside_a_fragmented_frame_is_an_error() {
    // Case: a two-fragment frame; only the first fragment arrives, then the connection closes.
    // Expected: Protocol("connection closed inside a frame") — never a partial frame — and
    // afterwards Closed.
    let mut s = Intercepted::new().await;
    s.a_tx.send(pattern(MAX_FRAGMENT + 10)).await.unwrap();
    let first = s.take().await;
    s.deliver(first).await;
    let Intercepted { mut b_rx, to_b, .. } = s;
    drop(to_b);
    assert_eq!(
        b_rx.recv().await,
        Err(CoreError::Protocol(
            "connection closed inside a frame".into()
        ))
    );
    assert_eq!(b_rx.recv().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn sender_fails_with_closed_once_the_connection_is_gone() {
    // Case: the peer's raw receiver is dropped; A sends twice.
    // Expected: Closed both times.
    let s = Intercepted::new().await;
    let Intercepted {
        mut a_tx, from_a, ..
    } = s;
    drop(from_a);
    assert_eq!(a_tx.send(b"x".to_vec()).await, Err(CoreError::Closed));
    assert_eq!(a_tx.send(b"y".to_vec()).await, Err(CoreError::Closed));
}

// ================================================================== transport: malformed fragments from a raw peer

#[tokio::test]
async fn fragments_from_a_raw_peer_are_reassembled() {
    // Case: a raw Noise peer sends [more "ab"], [final "cd"]; then [final ""]; then
    // [more ""], [more ""], [final "x"].
    // Expected: the frames "abcd", "" and "x".
    let ((_tx, mut rx, _), mut raw) = session_with_raw_responder().await;
    raw.send_fragment(0x01, b"ab").await;
    raw.send_fragment(0x00, b"cd").await;
    raw.send_fragment(0x00, b"").await;
    raw.send_fragment(0x01, b"").await;
    raw.send_fragment(0x01, b"").await;
    raw.send_fragment(0x00, b"x").await;
    assert_eq!(rx.recv().await, Ok(Some(b"abcd".to_vec())));
    assert_eq!(rx.recv().await, Ok(Some(Vec::new())));
    assert_eq!(rx.recv().await, Ok(Some(b"x".to_vec())));
}

#[tokio::test]
async fn an_unknown_fragment_flag_is_a_protocol_error() {
    // Case: a correctly encrypted message whose flag byte is 0x02, and one with 0xff.
    // Expected: Protocol("bad fragment flag"); afterwards Closed.
    for flag in [0x02u8, 0xff] {
        let ((_tx, mut rx, _), mut raw) = session_with_raw_responder().await;
        raw.send_fragment(flag, b"data").await;
        assert_eq!(
            rx.recv().await,
            Err(CoreError::Protocol("bad fragment flag".into())),
            "flag {flag:#04x}"
        );
        raw.send_fragment(0x00, b"ok").await;
        assert_eq!(rx.recv().await, Err(CoreError::Closed), "flag {flag:#04x}");
    }
}

#[tokio::test]
async fn a_reassembled_frame_over_the_limit_is_refused() {
    // Case: a raw peer sends 33 full "more" fragments (33 × 65 518 = 2 162 094 bytes, over
    // the 2 MiB limit) without ever finishing the frame.
    // Expected: Protocol("frame exceeds the limit") as soon as the limit is crossed (the
    // receiver does not buffer without bound); afterwards Closed.
    let ((_tx, mut rx, _), mut raw) = session_with_raw_responder().await;
    let chunk = vec![0x5a; MAX_FRAGMENT];
    for _ in 0..33 {
        raw.send_fragment(0x01, &chunk).await;
    }
    assert_eq!(
        rx.recv().await,
        Err(CoreError::Protocol("frame exceeds the limit".into()))
    );
    assert_eq!(rx.recv().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn a_reassembled_frame_of_exactly_the_limit_is_accepted() {
    // Case: a raw peer sends 32 full "more" fragments and a final fragment of 576 bytes
    // (exactly 2 MiB in total).
    // Expected: one frame of 2 097 152 bytes.
    let ((_tx, mut rx, _), mut raw) = session_with_raw_responder().await;
    let chunk = vec![0x5a; MAX_FRAGMENT];
    for _ in 0..32 {
        raw.send_fragment(0x01, &chunk).await;
    }
    raw.send_fragment(0x00, &vec![0x5a; MAX_FRAME_BYTES - 32 * MAX_FRAGMENT])
        .await;
    let got = rx.recv().await.unwrap().unwrap();
    assert_eq!(got.len(), MAX_FRAME_BYTES);
    assert!(got.iter().all(|b| *b == 0x5a));
}

#[tokio::test]
async fn a_raw_peer_using_the_wrong_nonce_is_rejected() {
    // Case: a raw peer encrypts its first message with nonce 1 instead of 0.
    // Expected: authentication fails.
    let ((_tx, mut rx, _), mut raw) = session_with_raw_responder().await;
    raw.nonce = 1;
    raw.send_fragment(0x00, b"skipped a nonce").await;
    assert_eq!(rx.recv().await, Err(auth_failed()));
}

// ================================================================== identity binding

#[tokio::test]
async fn sessions_with_different_static_keys_report_different_peers() {
    // Case: device id 2 responds once with one key pair and once with another (re-created
    // identity).
    // Expected: the initiator sees two different peer keys, each equal to the key used.
    let a = dev(1);
    let p = prologue();
    let mut seen = Vec::new();
    for _ in 0..2 {
        let b: DeviceIdentity = dev(2);
        let ((atx, arx), (btx, brx)) = pair();
        let (ra, rb) = tokio::join!(
            secure_initiate(atx, arx, &a, &p),
            secure_respond(btx, brx, &b, &p)
        );
        rb.unwrap();
        let peer = ra.unwrap().2;
        assert_eq!(peer, b.dh_pub());
        seen.push(peer);
    }
    assert_ne!(seen[0], seen[1]);
}

// ================================================================== handshake hash (nearby invites)

mod hashed {
    use super::*;
    use lp_crypto::channel::{secure_initiate_hashed, secure_respond_hashed};
    use lp_crypto::invite::INVITE_PROLOGUE;

    async fn hashed_session(
        a: &DeviceIdentity,
        b: &DeviceIdentity,
        pa: &[u8],
        pb: &[u8],
    ) -> (
        Result<lp_crypto::channel::HashedChannel<TSender, TReceiver>>,
        Result<lp_crypto::channel::HashedChannel<TSender, TReceiver>>,
    ) {
        let ((atx, arx), (btx, brx)) = pair();
        tokio::join!(
            secure_initiate_hashed(atx, arx, a, pa),
            secure_respond_hashed(btx, brx, b, pb)
        )
    }

    #[tokio::test]
    async fn both_ends_get_the_same_hash_and_each_others_static_key() {
        // Case: a hashed handshake between devices 1 and 2 with the invite prologue.
        // Expected: both ends return the same 32-byte hash (not all zero); each end's peer key
        // is the other device's X25519 key; messages flow both ways afterwards.
        let (a, b) = (dev(1), dev(2));
        let (ra, rb) = hashed_session(&a, &b, INVITE_PROLOGUE, INVITE_PROLOGUE).await;
        let (mut atx, mut arx, a_peer, ha) = ra.unwrap();
        let (mut btx, mut brx, b_peer, hb) = rb.unwrap();
        assert_eq!(ha, hb);
        assert_ne!(ha, [0; 32]);
        assert_eq!(a_peer, b.dh_pub());
        assert_eq!(b_peer, a.dh_pub());
        atx.send(b"to b".to_vec()).await.unwrap();
        assert_eq!(brx.recv().await.unwrap(), Some(b"to b".to_vec()));
        btx.send(b"to a".to_vec()).await.unwrap();
        assert_eq!(arx.recv().await.unwrap(), Some(b"to a".to_vec()));
    }

    #[tokio::test]
    async fn every_handshake_has_its_own_hash() {
        // Case: two hashed handshakes between the same two identities and prologue.
        // Expected: the hashes differ (fresh ephemeral keys each time).
        let (a, b) = (dev(1), dev(2));
        let (r1, _) = hashed_session(&a, &b, INVITE_PROLOGUE, INVITE_PROLOGUE).await;
        let (r2, _) = hashed_session(&a, &b, INVITE_PROLOGUE, INVITE_PROLOGUE).await;
        assert_ne!(r1.unwrap().3, r2.unwrap().3);
    }

    #[tokio::test]
    async fn different_prologues_fail_the_hashed_handshake() {
        // Case: the initiator uses the invite prologue, the responder a group session prologue
        // (and the other way round).
        // Expected: the initiator cannot read message 2 (Noise failure) and gives up; the
        // responder then sees the connection close (Closed).
        let (a, b) = (dev(1), dev(2));
        let session = prologue();
        for (pa, pb) in [
            (INVITE_PROLOGUE, session.as_slice()),
            (session.as_slice(), INVITE_PROLOGUE),
        ] {
            let (ra, rb) = hashed_session(&a, &b, pa, pb).await;
            assert_eq!(err_of(ra), handshake_failed());
            assert_eq!(err_of(rb), CoreError::Closed);
        }
    }

    #[tokio::test]
    async fn hashed_and_plain_handshakes_interoperate() {
        // Case: a hashed initiator against a plain responder, and a plain initiator against a
        // hashed responder (same prologue).
        // Expected: both complete; peer keys are right; a message gets through.
        let (a, b) = (dev(1), dev(2));
        let p = prologue();
        let ((atx, arx), (btx, brx)) = pair();
        let (ra, rb) = tokio::join!(
            secure_initiate_hashed(atx, arx, &a, &p),
            secure_respond(btx, brx, &b, &p)
        );
        let (mut atx, _, a_peer, _) = ra.unwrap();
        let (_, mut brx, b_peer) = rb.unwrap();
        assert_eq!((a_peer, b_peer), (b.dh_pub(), a.dh_pub()));
        atx.send(vec![1, 2, 3]).await.unwrap();
        assert_eq!(brx.recv().await.unwrap(), Some(vec![1, 2, 3]));

        let ((atx, arx), (btx, brx)) = pair();
        let (ra, rb) = tokio::join!(
            secure_initiate(atx, arx, &a, &p),
            secure_respond_hashed(btx, brx, &b, &p)
        );
        let (mut atx, _, a_peer) = ra.unwrap();
        let (_, mut brx, b_peer, _) = rb.unwrap();
        assert_eq!((a_peer, b_peer), (b.dh_pub(), a.dh_pub()));
        atx.send(vec![4]).await.unwrap();
        assert_eq!(brx.recv().await.unwrap(), Some(vec![4]));
    }

    #[tokio::test]
    async fn hashed_handshake_failures_are_reported() {
        // Case: (a) the responder's peer closes before message 1; (b) the initiator gets a
        // garbage message 2; (c) message 1 is larger than a Noise message.
        // Expected: (a) Closed; (b) the Noise failure; (c) Protocol("handshake message too
        // large").
        let b = dev(2);
        let ((atx, arx), (btx, brx)) = pair();
        drop((atx, arx));
        assert_eq!(
            err_of(secure_respond_hashed(btx, brx, &b, INVITE_PROLOGUE).await),
            CoreError::Closed
        );

        let a = dev(1);
        let ((atx, arx), (mut btx, mut brx)) = pair();
        let peer = async {
            let _m1 = brx.recv().await.unwrap();
            btx.send(vec![7; 96]).await.unwrap();
            (btx, brx)
        };
        let (r, _keep) = tokio::join!(secure_initiate_hashed(atx, arx, &a, INVITE_PROLOGUE), peer);
        assert_eq!(err_of(r), handshake_failed());

        let ((mut atx, _arx), (btx, brx)) = pair();
        atx.send(vec![0; NOISE_MAX_MSG + 1]).await.unwrap();
        assert_eq!(
            err_of(secure_respond_hashed(btx, brx, &b, INVITE_PROLOGUE).await),
            CoreError::Protocol("handshake message too large".into())
        );
    }

    #[tokio::test(start_paused = true)]
    async fn hashed_handshake_times_out_like_the_plain_one() {
        // Case: the initiator's peer never answers message 1.
        // Expected: Timeout after HANDSHAKE_STEP_TIMEOUT (15 s).
        let a = dev(1);
        let ((atx, arx), (_btx, _brx)) = pair();
        let start = tokio::time::Instant::now();
        let r = secure_initiate_hashed(atx, arx, &a, INVITE_PROLOGUE).await;
        assert_eq!(err_of(r), CoreError::Timeout);
        assert_eq!(start.elapsed(), HANDSHAKE_STEP_TIMEOUT);
    }
}
