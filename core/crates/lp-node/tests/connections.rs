//! Inbound connections that must be refused: bad or missing preambles, sync or join against a
//! device that cannot serve them, broken handshakes. Each ends closed without an answer and
//! leaves the node working.

mod common;

use common::*;
use lp_crypto::{secure_initiate, session_prologue, DeviceIdentity, GroupManager};
use lp_model::{CoreError, CoreEvent, DeviceId, FrameReceiver, FrameSender};
use lp_node::Profile;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// Waits (at most 5 s) for the node to close the connection; panics if a frame arrives.
async fn expect_closed(rx: &mut lp_net::TcpFrameReceiver, what: &str) {
    let got = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .unwrap_or_else(|_| panic!("{what}: not closed within 5 s"));
    assert!(
        matches!(got, Ok(None) | Err(CoreError::Closed)),
        "{what}: expected the connection to be closed without an answer, got {got:?}"
    );
}

// Case: first frames that are not a valid preamble: empty, a short one, an HTTP request line,
// a wrong magic, an unknown kind, non-zero padding, 17 bytes, 64 KiB of zeros.
// Expected: each connection is closed without any answer; afterwards a real device can still
// join and sync, and no join failure was counted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bad_preambles_are_closed_without_an_answer() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    a.node.create_group(PW).await.unwrap();
    let port = a.port().await;
    let mut padded = sync_preamble(1);
    padded[6] = 1;
    let mut long = sync_preamble(1);
    long.push(0);
    let rows: Vec<(&str, Vec<u8>)> = vec![
        ("empty frame", vec![]),
        ("short", b"LPv1S".to_vec()),
        ("http", b"GET / HTTP/1.1\r\n".to_vec()),
        ("wrong magic", b"LPv2S\0\0\0\0\0\0\0\0\0\0\x01".to_vec()),
        ("unknown kind", b"LPv1X\0\0\0\0\0\0\0\0\0\0\x01".to_vec()),
        ("non-zero padding", padded),
        ("17 bytes", long),
        ("64 KiB of zeros", vec![0u8; 64 * 1024]),
    ];
    for (label, frame) in rows {
        let (mut tx, mut rx) = raw_dial(port).await;
        tx.send(frame).await.unwrap();
        expect_closed(&mut rx, label).await;
    }
    assert_eq!(a.node.group_state().unwrap().join_failures, 0);
    assert_eq!(a.online(), 0);
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    b.join_mine(&a, PW).await.unwrap();
    let id = a.note("still serving");
    wait_until(10, "synced", || b.has(&id)).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: a connection that never sends anything; the handshake time limit is 400 ms.
// Expected: the node closes it after roughly that long (no sooner than 300 ms, well within
// 5 s).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_connection_is_closed_after_the_handshake_timeout() {
    let root = tmp();
    let mut t = tuning();
    t.handshake_timeout = Duration::from_millis(400);
    let a = Dev::start_with("Mac", root.path(), Profile::Desktop, t).await;
    a.node.create_group(PW).await.unwrap();
    let (_tx, mut rx) = raw_dial(a.port().await).await;
    let start = Instant::now();
    expect_closed(&mut rx, "silent").await;
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(300), "{took:?}");
    a.node.shutdown().await;
}

// Case: a valid sync preamble and a valid join preamble sent to a device that is in no group.
// Expected: both connections are closed without an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_without_a_group_serves_neither_sync_nor_join() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    let port = a.port().await;
    for (label, pre) in [("sync", sync_preamble(7)), ("join", join_preamble())] {
        let (mut tx, mut rx) = raw_dial(port).await;
        tx.send(pre).await.unwrap();
        expect_closed(&mut rx, label).await;
    }
    assert_eq!(a.events.events(), vec![]);
    a.node.shutdown().await;
}

// Case: a sync preamble followed by garbage instead of a Noise handshake; and a sync preamble
// followed by a real Noise handshake for ANOTHER group id.
// Expected: the garbage connection is closed; the handshake for the wrong group fails on the
// dialing side with an error (no secure channel), and the node shows no peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn broken_sync_handshakes_are_refused() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.node.create_group(PW).await.unwrap();
    let port = a.port().await;

    let (mut tx, mut rx) = raw_dial(port).await;
    tx.send(sync_preamble(1)).await.unwrap();
    // Any 48 bytes pass as the first Noise message (a key share and an opaque payload), so
    // the node answers with its own handshake message; the garbage third message then fails.
    tx.send(vec![0xAA; 48]).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("handshake reply within 5 s");
    assert!(matches!(reply, Ok(Some(_))), "{reply:?}");
    tx.send(vec![0xBB; 64]).await.unwrap();
    expect_closed(&mut rx, "garbage as the final handshake message").await;

    let (mut tx, rx) = raw_dial(port).await;
    tx.send(sync_preamble(2)).await.unwrap();
    let stranger = DeviceIdentity::generate(DeviceId::random());
    let r = tokio::time::timeout(
        Duration::from_secs(5),
        secure_initiate(tx, rx, &stranger, &session_prologue(&[9u8; 16])),
    )
    .await
    .expect("answers within 5 s");
    assert!(r.is_err(), "a handshake for another group must fail");
    assert_eq!(a.online(), 0);
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::PeerStatus { .. })),
        0
    );
    a.node.shutdown().await;
}

// Case: a device that knows the group id and completes the Noise handshake, but whose key
// was REMOVED from the group (it kept its old keys), connects with a raw sync connection.
// Expected: it is not served: no PeerStatus(online) on the member, and nothing but
// membership information can arrive before the connection is closed (checked by the member
// staying at 0 peers and the removed device learning only that it was removed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_members_key_gets_only_the_eviction() {
    let root = tmp();
    // A short handshake limit on A: the eviction session ends after at most twice that.
    let mut t = tuning();
    t.handshake_timeout = Duration::from_secs(1);
    let a = Dev::start_with("Mac", &root.path().join("a"), Profile::Desktop, t).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1).await;
    let devs = [a, b];
    let (a, b) = (&devs[0], &devs[1]);
    // Take B off the network first so it cannot be told by its own session.
    b.node.set_network_allowed(false);
    wait_until(5, "apart", || a.online() == 0).await;
    a.node.remove_member(&b.node.device_id()).unwrap();
    let secret = a.note("written after the removal");
    a.events.clear();

    // B's identity and group id, read from B's secret store as B itself would.
    let (bs, _) = lp_crypto::DeviceSecrets::open(b.secrets.clone(), b.node.device_id()).unwrap();
    let bs: Arc<dyn lp_crypto::SecretStore> = Arc::new(bs);
    let identity =
        Arc::new(DeviceIdentity::load_or_create(bs.as_ref(), b.node.device_id()).unwrap());
    let cfg = GroupManager::new(bs, identity.clone())
        .config()
        .unwrap()
        .unwrap();
    let (mut tx, rx) = raw_dial(a.port().await).await;
    tx.send(sync_preamble(3)).await.unwrap();
    let (_stx, mut srx, _) = secure_initiate(tx, rx, &identity, &session_prologue(&cfg.group_id))
        .await
        .expect("the Noise handshake itself succeeds");
    // Read until A closes; A must close by itself within twice the handshake limit plus
    // slack, and nothing it sends may contain the note written after the removal.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let got = tokio::time::timeout_at(deadline.into(), srx.recv())
            .await
            .expect("closed by the member");
        match got {
            Ok(Some(frame)) => assert!(
                !frame
                    .windows(b"written after the removal".len())
                    .any(|w| w == b"written after the removal"),
                "a record reached a removed device"
            ),
            Ok(None) | Err(_) => break,
        }
    }
    assert_eq!(a.online(), 0);
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::PeerStatus { online: true, .. })),
        0
    );
    assert!(!b.has(&secret));
    for d in &devs {
        d.node.shutdown().await;
    }
}

/// A sender that lets only its first frame through (the join hello) and then fails, like a
/// joiner that hangs up before proving the password.
struct FirstFrameOnly<S> {
    inner: S,
    sent: usize,
}

impl<S: FrameSender> FrameSender for FirstFrameOnly<S> {
    async fn send(&mut self, frame: Vec<u8>) -> lp_model::Result<()> {
        if self.sent >= 1 {
            return Err(CoreError::Closed);
        }
        self.sent += 1;
        self.inner.send(frame).await
    }
}

// Case: a join preamble followed by garbage; then five joiners that say hello, receive the
// challenge and hang up before proving the password; then a real join with the right
// password from the same address.
// Expected: garbage → closed, not counted as a wrong password. The five abandoned joins are
// not counted as wrong passwords either (0 failures, no event), but each started attempt
// counts towards the address's five tries until the password is proven, so the real join is
// refused with TooManyAttempts (1–300 s) and that refusal is the first counted failure.
// (Characterization of the lock-out rule in lp-crypto.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn abandoned_joins_count_towards_the_lock_out() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    a.node.create_group(PW).await.unwrap();
    let port = a.port().await;

    let (mut tx, mut rx) = raw_dial(port).await;
    tx.send(join_preamble()).await.unwrap();
    tx.send(vec![0xFF; 20]).await.unwrap();
    expect_closed(&mut rx, "garbage after the join preamble").await;
    assert_eq!(a.node.group_state().unwrap().join_failures, 0);

    for i in 0..5 {
        let (mut tx, mut rx) = raw_dial(port).await;
        tx.send(join_preamble()).await.unwrap();
        let mut tx = FirstFrameOnly { inner: tx, sent: 0 };
        let id = DeviceIdentity::generate(DeviceId::random());
        let r = lp_crypto::join(
            &mut tx,
            &mut rx,
            lp_crypto::JoinSecret::Password(PW),
            &id,
            "Joiner",
            lp_model::DeviceKind::Mac,
            lp_crypto::JoinAs::NewPerson,
            None,
        )
        .await;
        assert_eq!(r.err(), Some(CoreError::Closed), "abandoned join {i}");
        drop((tx, rx));
    }
    assert_eq!(a.node.group_state().unwrap().join_failures, 0);
    assert_eq!(a.node.group_state().unwrap().members.len(), 1);

    let late = Dev::start("Late", &root.path().join("late")).await;
    match late.node.join(&format!("127.0.0.1:{port}"), PW).await {
        Err(CoreError::TooManyAttempts { retry_after_secs }) => {
            assert!((1..=300).contains(&retry_after_secs), "{retry_after_secs}");
        }
        other => panic!("expected TooManyAttempts, got {other:?}"),
    }
    wait_until(5, "refusal counted", || {
        a.node.group_state().unwrap().join_failures == 1
    })
    .await;
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::JoinAttemptFailed { .. })),
        1
    );
    a.node.shutdown().await;
    late.node.shutdown().await;
}

// Case: forty connections arrive at once, each sending a bad preamble, while a real device
// joins.
// Expected: the join succeeds and syncs; none of the bad connections gets an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_burst_of_bad_connections_does_not_block_a_real_join() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let port = a.port().await;
    let mut tasks = Vec::new();
    for i in 0..40u8 {
        tasks.push(tokio::spawn(async move {
            let (mut tx, mut rx) = raw_dial(port).await;
            tx.send(vec![i; 16]).await.unwrap();
            expect_closed(&mut rx, "burst").await;
        }));
    }
    b.join_mine(&a, PW).await.unwrap();
    for t in tasks {
        t.await.unwrap();
    }
    let id = a.note("after the burst");
    wait_until(10, "synced", || b.has(&id)).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}
