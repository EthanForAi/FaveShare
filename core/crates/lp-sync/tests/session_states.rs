//! The session state machine, message by message (`docs/protocol-sync.md` §2).
//!
//! One side is a real session (`run_session`), the other a hand-driven peer, so every state,
//! every transition and every unexpected message has an exact expected reaction. Time is
//! paused: "20 s" and "75 s" below are virtual and exact.
#![cfg(feature = "testkit")]

mod common;

use common::*;
use lp_model::{
    CoreError, CoreEvent, DeviceId, FavoriteKind, FavoriteRecord, Hlc, MemberOp, RecordId,
    RecordKind, SyncRecord, SyncStore, VersionVector, MAX_FRAME_BYTES,
};
use lp_sync::merge::purge_favorite;
use lp_sync::protocol::Envelope;
use lp_sync::testkit::TestAuthority;
use lp_sync::{edit, EndReason, Message, SessionConfig, SessionMode};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

const PEER: u8 = 2;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}
fn persistent() -> SessionConfig {
    test_config(SessionMode::Persistent)
}
fn until_idle() -> SessionConfig {
    test_config(SessionMode::UntilIdle)
}

/// A favorite written by `origin` at `at` ms, valid on its own.
fn remote_fav(id: u8, origin: u8, at: u64, title: &str) -> FavoriteRecord {
    FavoriteRecord::new(
        rid(id),
        FavoriteKind::Text,
        dev(origin),
        Hlc::new(at, 0),
        title.into(),
        Some("body".into()),
        None,
        None,
    )
}

fn records(recs: Vec<SyncRecord>, last_seq: u64) -> Message {
    Message::Records {
        records: recs,
        last_seq,
        more: false,
    }
}

const STAGES: [&str; 4] = ["hello", "members", "group_config", "sync_state"];

// =====================================================================================
// handshake
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn handshake_reaction_to_every_message_at_every_step() {
    for (stage, expected_name) in STAGES.iter().enumerate() {
        for probe in sample_messages(dev(PEER)) {
            let name = probe.type_name();
            if name == *expected_name {
                continue; // the message this step waits for
            }
            let label = format!("waiting for {expected_name}, got {name}");
            let a = Node::new(1);
            let mut d = drive(&a, PEER, persistent());
            let steps = d.peer.handshake_messages(false);
            for m in &steps[..stage] {
                d.peer.send(m.clone()).await;
            }
            d.peer.send(probe.clone()).await;
            match name {
                "ping" | "idle" => {
                    // Case: a `ping` or `idle` arrives while the handshake waits for a step.
                    // Expected: it is skipped; the handshake completes (the session sends its
                    //           sync_state) and a later `bye` ends it with PeerBye, version 2.
                    for m in &steps[stage..] {
                        d.peer.send(m.clone()).await;
                    }
                    d.peer
                        .until(|m| matches!(m, Message::SyncState { .. }).then_some(()))
                        .await;
                    d.peer.send(Message::Bye).await;
                    let out = d.session.await.unwrap().expect(&label);
                    assert_eq!(out.reason, EndReason::PeerBye, "{label}");
                    assert_eq!(out.version, 2, "{label}");
                }
                "bye" => {
                    // Case: `bye` during the handshake.
                    // Expected: the session ends without error, reason PeerBye; the version is
                    //           0 if hello was not exchanged yet, else the negotiated 2.
                    let out = d.session.await.unwrap().expect(&label);
                    assert_eq!(out.reason, EndReason::PeerBye, "{label}");
                    assert_eq!(out.version, if stage == 0 { 0 } else { 2 }, "{label}");
                }
                _ => {
                    // Case: any other message out of order.
                    // Expected: Protocol("expected <step>, got <message>"); nothing stored.
                    let r = d.session.await.unwrap();
                    assert_eq!(
                        r,
                        Err(CoreError::Protocol(format!(
                            "expected {expected_name}, got {name}"
                        ))),
                        "{label}"
                    );
                }
            }
            assert!(a.store.all_records().is_empty(), "{label}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn handshake_sends_its_four_messages_in_order() {
    // Case: an empty device (no members, no group configuration, default cursor) meets a peer.
    // Expected: it sends exactly hello{1..=2, own device, 4 capabilities}, members{[]},
    //           group_config{None}, sync_state{need_full: false}, then an empty first batch
    //           records{[], last_seq 0, more false}. hello travels in a version-2 envelope.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    let (v, hello) = d.peer.recv_versioned().await.unwrap();
    assert_eq!(v, 2);
    assert_eq!(
        hello,
        Message::Hello(lp_sync::protocol::Hello {
            proto_min: 1,
            proto_max: 2,
            device: dev(1),
            capabilities: vec![
                "records".into(),
                "assets".into(),
                "reconcile".into(),
                "idle".into()
            ],
        })
    );
    for m in d.peer.handshake_messages(false) {
        d.peer.send(m).await;
    }
    assert_eq!(d.peer.recv().await, Some(Message::Members { entries: vec![] }));
    assert_eq!(d.peer.recv().await, Some(Message::GroupConfig { blob: None }));
    assert_eq!(
        d.peer.recv().await,
        Some(Message::SyncState { need_full: false })
    );
    assert_eq!(d.peer.recv().await, Some(records(vec![], 0)));
    d.peer.send(Message::Bye).await;
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::PeerBye);
}

#[tokio::test(start_paused = true)]
async fn peer_disconnect_at_each_handshake_step_ends_quietly() {
    for sent in 0..=4usize {
        // Case: the peer sends the first `sent` handshake messages and then the link drops.
        // Expected: Ok with reason ChannelClosed (never an error); version 0 before hello was
        //           read, else 2; nothing received.
        let a = Node::new(1);
        let mut d = drive(&a, PEER, persistent());
        for m in &d.peer.handshake_messages(false)[..sent] {
            d.peer.send(m.clone()).await;
        }
        if sent == 4 {
            // Let the handshake finish before cutting.
            d.peer
                .until(|m| matches!(m, Message::Records { .. }).then_some(()))
                .await;
        }
        // Let the session read what was sent, then drop the link.
        tokio::time::sleep(Duration::from_secs(1)).await;
        d.peer.cut.cut();
        let out = d.session.await.unwrap().unwrap_or_else(|e| panic!("sent {sent}: {e}"));
        assert_eq!(out.reason, EndReason::ChannelClosed, "sent {sent}");
        assert_eq!(out.version, if sent == 0 { 0 } else { 2 }, "sent {sent}");
        assert_eq!(out.records_received, 0, "sent {sent}");
    }
}

#[tokio::test(start_paused = true)]
async fn silent_peer_at_each_handshake_step_times_out_after_75_seconds() {
    for sent in 0..4usize {
        // Case: the peer sends the first `sent` handshake messages and then nothing.
        // Expected: Err(Timeout) exactly 75 s (idle_timeout) later.
        let a = Node::new(1);
        let mut d = drive(&a, PEER, persistent());
        let start = Instant::now();
        for m in &d.peer.handshake_messages(false)[..sent] {
            d.peer.send(m.clone()).await;
        }
        let r = d.session.await.unwrap();
        assert_eq!(r, Err(CoreError::Timeout), "sent {sent}");
        assert_eq!(start.elapsed(), Duration::from_secs(75), "sent {sent}");
    }
}

#[tokio::test(start_paused = true)]
async fn handshake_without_idle_timeout_waits_until_cancelled() {
    // Case: idle_timeout = None and a peer that never says hello; cancelled after a day.
    // Expected: still running after 24 h; cancelling ends it with reason Cancelled.
    let a = Node::new(1);
    let cfg = SessionConfig {
        idle_timeout: None,
        ..persistent()
    };
    let d = drive(&a, PEER, cfg);
    tokio::time::sleep(Duration::from_secs(24 * 3600)).await;
    assert!(!d.session.is_finished());
    d.cancel.cancel();
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::Cancelled);
}

#[tokio::test(start_paused = true)]
async fn cancel_at_each_handshake_step_says_bye() {
    for sent in 0..4usize {
        // Case: the local side cancels while the handshake waits for step `sent`.
        // Expected: Ok with reason Cancelled; the last message the peer receives is `bye`.
        let a = Node::new(1);
        let mut d = drive(&a, PEER, persistent());
        for m in &d.peer.handshake_messages(false)[..sent] {
            d.peer.send(m.clone()).await;
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
        d.cancel.cancel();
        let out = d.session.await.unwrap().unwrap();
        assert_eq!(out.reason, EndReason::Cancelled, "sent {sent}");
        let mut last = None;
        while let Some(m) = d.peer.recv().await {
            last = Some(m);
        }
        assert_eq!(last, Some(Message::Bye), "sent {sent}");
    }
}

#[tokio::test(start_paused = true)]
async fn session_started_with_a_cancelled_token_only_says_hello_and_bye() {
    // Case: the cancel token is already cancelled when the session starts.
    // Expected: reason Cancelled; the peer receives exactly hello then bye.
    let a = Node::new(1);
    let ((atx, arx), (_ptx, mut prx), _cut) =
        lp_sync::testkit::link_with(lp_sync::testkit::LinkOptions::default());
    let cancel = lp_sync::CancelToken::new();
    cancel.cancel();
    let out = lp_sync::run_session(atx, arx, a.ctx_for(dev(PEER), persistent(), cancel))
        .await
        .unwrap();
    assert_eq!(out.reason, EndReason::Cancelled);
    assert_eq!(out.version, 0);
    let mut names = Vec::new();
    while let Ok(Some(f)) = lp_model::FrameReceiver::recv(&mut prx).await {
        if let lp_sync::protocol::Decoded::Msg { msg, .. } = lp_sync::protocol::decode(&f).unwrap()
        {
            names.push(msg.type_name());
        }
    }
    assert_eq!(names, vec!["hello", "bye"]);
}

#[tokio::test(start_paused = true)]
async fn hello_from_another_device_than_the_authenticated_one_is_refused() {
    // Case: the transport authenticated device 2, but the hello names device 9.
    // Expected: Protocol("hello from a different device than authenticated").
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer
        .send(Message::Hello(lp_sync::protocol::Hello {
            proto_min: 1,
            proto_max: 2,
            device: dev(9),
            capabilities: vec![],
        }))
        .await;
    assert_eq!(
        d.session.await.unwrap(),
        Err(CoreError::Protocol(
            "hello from a different device than authenticated".into()
        ))
    );
}

#[tokio::test(start_paused = true)]
async fn version_negotiation_with_every_kind_of_peer_range() {
    // (peer_min, peer_max, negotiated version or None for a mismatch)
    let rows: [(u32, u32, Option<u32>); 8] = [
        (1, 1, Some(1)),
        (1, 2, Some(2)),
        (2, 2, Some(2)),
        (2, 9, Some(2)),
        (1, 9, Some(2)),
        (3, 5, None),
        (0, 0, None),
        (5, 3, None), // inverted range
    ];
    for (pmin, pmax, expected) in rows {
        let label = format!("peer {pmin}..={pmax}");
        let a = Node::new(1);
        let mut d = drive(&a, PEER, persistent());
        d.peer.send(d.peer.hello(pmin, pmax)).await;
        match expected {
            Some(v) => {
                // Case: the ranges overlap.
                // Expected: the highest common version; every frame after hello uses it; the
                //           outcome reports it; no VersionMismatch event.
                let (hv, hello) = d.peer.recv_versioned().await.unwrap();
                assert_eq!((hv, hello.type_name()), (2, "hello"), "{label}");
                let (mv, members) = d.peer.recv_versioned().await.unwrap();
                assert_eq!((mv, members.type_name()), (v, "members"), "{label}");
                d.peer.send(Message::Bye).await;
                let out = d.session.await.unwrap().unwrap();
                assert_eq!(out.version, v, "{label}");
                assert_eq!(
                    count_events(&a, |e| matches!(e, CoreEvent::VersionMismatch { .. })),
                    0,
                    "{label}"
                );
            }
            None => {
                // Case: no common version (TC41).
                // Expected: Err(VersionMismatch) with both ranges; one VersionMismatch event
                //           naming the peer and its maximum; the peer receives hello then bye.
                assert_eq!(
                    d.session.await.unwrap(),
                    Err(CoreError::VersionMismatch {
                        peer_min: pmin,
                        peer_max: pmax,
                        ours_min: 1,
                        ours_max: 2,
                    }),
                    "{label}"
                );
                assert_eq!(
                    a.sink.events(),
                    vec![CoreEvent::VersionMismatch {
                        peer: dev(PEER),
                        peer_max: pmax
                    }],
                    "{label}"
                );
                let mut names = Vec::new();
                while let Some(m) = d.peer.recv().await {
                    names.push(m.type_name());
                }
                assert_eq!(names, vec!["hello", "bye"], "{label}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn version_one_peer_is_refused_once_the_local_log_uses_teams() {
    // Case: the local membership log has an Add that names a person (teams); the peer only
    //       speaks version 1.
    // Expected: Err(VersionMismatch{peer 1..=1, ours 2..=2}); a VersionMismatch event; the
    //           peer receives hello and bye but never the membership log.
    let a = Node::new(1);
    a.store.add_member_entry(member_add(1, dev(1), Some(dev(1))));
    a.store.add_member_entry(member_add(2, dev(PEER), Some(dev(PEER))));
    let mut d = drive(&a, PEER, persistent());
    d.peer.send(d.peer.hello(1, 1)).await;
    assert_eq!(
        d.session.await.unwrap(),
        Err(CoreError::VersionMismatch {
            peer_min: 1,
            peer_max: 1,
            ours_min: 2,
            ours_max: 2,
        })
    );
    assert_eq!(
        a.sink.events(),
        vec![CoreEvent::VersionMismatch {
            peer: dev(PEER),
            peer_max: 1
        }]
    );
    let mut names = Vec::new();
    while let Some(m) = d.peer.recv().await {
        names.push(m.type_name());
    }
    assert_eq!(names, vec!["hello", "bye"]);
}

#[tokio::test(start_paused = true)]
async fn version_one_session_is_refused_when_the_peer_log_brings_teams() {
    // Case: a version-1 session; the peer's membership log contains a PersonName entry
    //       (teams), which the local log did not have.
    // Expected: Err(VersionMismatch{peer 1..=1, ours 2..=2}) right after the members step; no
    //           records are exchanged.
    let a = Node::new(1);
    a.store.create_text("private", "must not leave");
    let mut d = drive(&a, PEER, persistent());
    d.peer.version = 1;
    d.peer.send(d.peer.hello(1, 1)).await;
    d.peer
        .send(Message::Members {
            entries: vec![member_entry(
                7,
                MemberOp::PersonName {
                    person: dev(PEER),
                    name: "Ben".into(),
                },
                dev(PEER),
            )],
        })
        .await;
    assert_eq!(
        d.session.await.unwrap(),
        Err(CoreError::VersionMismatch {
            peer_min: 1,
            peer_max: 1,
            ours_min: 2,
            ours_max: 2,
        })
    );
    let mut names = Vec::new();
    while let Some(m) = d.peer.recv().await {
        names.push(m.type_name());
    }
    assert_eq!(names, vec!["hello", "members", "bye"]);
}

// =====================================================================================
// membership and group configuration (handshake and later)
// =====================================================================================

#[derive(Clone, Copy, Debug, PartialEq)]
enum When {
    Handshake,
    Streaming,
}

/// Run a session in which the peer's `members` message (sent in the handshake or later)
/// carries `extra` on top of the shared two-member log.
async fn session_with_peer_members(
    when: When,
    extra: Vec<lp_model::MemberEntry>,
) -> (Node, lp_model::Result<lp_sync::SessionOutcome>, Vec<&'static str>) {
    let a = Node::new(1);
    let shared = vec![member_add(1, dev(1), None), member_add(2, dev(PEER), None)];
    for e in &shared {
        a.store.add_member_entry(e.clone());
    }
    let mut log = shared.clone();
    log.extend(extra);
    let mut d = drive(&a, PEER, persistent());
    let mut steps = d.peer.handshake_messages(false);
    if when == When::Handshake {
        steps[1] = Message::Members { entries: log.clone() };
    } else {
        steps[1] = Message::Members { entries: shared };
    }
    for m in steps {
        d.peer.send(m).await;
    }
    if when == When::Streaming {
        d.peer
            .until(|m| matches!(m, Message::Records { .. }).then_some(()))
            .await;
        d.peer.send(Message::Members { entries: log }).await;
        // If the session survives the message, end it.
        tokio::time::sleep(Duration::from_secs(1)).await;
        d.peer.send_lossy(Message::Bye).await;
    } else {
        tokio::time::sleep(Duration::from_secs(1)).await;
        d.peer.send_lossy(Message::Bye).await;
    }
    let r = d.session.await.unwrap();
    let mut names = Vec::new();
    while let Some(m) = d.peer.recv().await {
        names.push(m.type_name());
    }
    (a, r, names)
}

#[tokio::test(start_paused = true)]
async fn membership_changes_from_the_peer_matrix() {
    let rename = || {
        member_entry(
            5,
            MemberOp::Rename {
                device: dev(PEER),
                name: "Ben's phone".into(),
            },
            dev(PEER),
        )
    };
    let remove = |n: u8, who: u8| member_entry(n, MemberOp::Remove { device: dev(who) }, dev(PEER));
    for when in [When::Handshake, When::Streaming] {
        // Case: the peer's log has nothing new.
        // Expected: no MembersChanged; the log stays at 2 entries; the session ends with the
        //           peer's bye.
        let (a, r, _) = session_with_peer_members(when, vec![]).await;
        assert_eq!(r.unwrap().reason, EndReason::PeerBye, "{when:?} nothing new");
        assert_eq!(a.store.membership_log().unwrap().len(), 2);
        assert_eq!(count_events(&a, |e| *e == CoreEvent::MembersChanged), 0);

        // Case: the peer's log has one new entry (a rename).
        // Expected: it is appended (3 entries), MembersChanged is emitted once, sync goes on.
        let (a, r, _) = session_with_peer_members(when, vec![rename()]).await;
        assert_eq!(r.unwrap().reason, EndReason::PeerBye, "{when:?} rename");
        assert_eq!(a.store.membership_log().unwrap().len(), 3);
        assert_eq!(count_events(&a, |e| *e == CoreEvent::MembersChanged), 1);

        // Case: the peer's log says THIS device was removed (TC18).
        // Expected: the entry is stored, RemovedFromGroup is emitted once, the session ends
        //           without error with reason RemovedFromGroup, and the last frame is bye.
        let (a, r, names) = session_with_peer_members(when, vec![remove(6, 1)]).await;
        assert_eq!(r.unwrap().reason, EndReason::RemovedFromGroup, "{when:?} me removed");
        assert_eq!(a.store.membership_log().unwrap().len(), 3);
        assert_eq!(count_events(&a, |e| *e == CoreEvent::RemovedFromGroup), 1);
        assert_eq!(names.last(), Some(&"bye"), "{when:?} me removed");

        // Case: the peer's log says the PEER itself was removed (TC26).
        // Expected: Err(NotMember); bye is the last frame; no RemovedFromGroup event.
        let (a, r, names) = session_with_peer_members(when, vec![remove(6, PEER)]).await;
        assert_eq!(r, Err(CoreError::NotMember), "{when:?} peer removed");
        assert_eq!(count_events(&a, |e| *e == CoreEvent::RemovedFromGroup), 0);
        assert_eq!(names.last(), Some(&"bye"), "{when:?} peer removed");

        // Case: both devices were removed.
        // Expected: this device's own removal is reported first: RemovedFromGroup.
        let (a, r, _) =
            session_with_peer_members(when, vec![remove(6, 1), remove(7, PEER)]).await;
        assert_eq!(r.unwrap().reason, EndReason::RemovedFromGroup, "{when:?} both removed");
        assert_eq!(count_events(&a, |e| *e == CoreEvent::RemovedFromGroup), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn removed_peer_gets_no_records() {
    // Case: the local log already says the peer was removed; the device holds a favorite.
    // Expected: Err(NotMember); the peer receives hello, members, bye and no records frame.
    let a = Node::new(1);
    a.store.create_text("secret", "after removal");
    a.store.add_member_entry(member_add(1, dev(1), None));
    a.store.add_member_entry(member_add(2, dev(PEER), None));
    a.store
        .add_member_entry(member_entry(3, MemberOp::Remove { device: dev(PEER) }, dev(1)));
    let mut d = drive(&a, PEER, persistent());
    for m in d.peer.handshake_messages(false) {
        d.peer.send(m).await;
    }
    assert_eq!(d.session.await.unwrap(), Err(CoreError::NotMember));
    let mut names = Vec::new();
    while let Some(m) = d.peer.recv().await {
        names.push(m.type_name());
    }
    assert_eq!(names, vec!["hello", "members", "bye"]);
}

#[tokio::test(start_paused = true)]
async fn group_configuration_from_the_peer_matrix() {
    let blob = |epoch: u32, tag: &[u8]| TestAuthority::config_blob(epoch, tag);
    // (label, local config, incoming blob, config afterwards, MembersChanged events)
    type Row = (&'static str, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, usize);
    let rows: Vec<Row> = vec![
        // Case: the peer has no configuration. Expected: nothing changes.
        ("peer has none", Some(blob(2, b"mine")), None, Some(blob(2, b"mine")), 0),
        // Case: the peer's epoch is newer. Expected: applied, one MembersChanged (TC33).
        ("newer epoch", Some(blob(2, b"mine")), Some(blob(3, b"new")), Some(blob(3, b"new")), 1),
        // Case: same epoch. Expected: kept, no event.
        ("same epoch", Some(blob(2, b"mine")), Some(blob(2, b"other")), Some(blob(2, b"mine")), 0),
        // Case: older epoch. Expected: kept, no event.
        ("older epoch", Some(blob(2, b"mine")), Some(blob(1, b"old")), Some(blob(2, b"mine")), 0),
        // Case: this device has no configuration yet. Expected: the peer's is applied.
        ("local has none", None, Some(blob(0, b"first")), Some(blob(0, b"first")), 1),
    ];
    for when in [When::Handshake, When::Streaming] {
        for (label, local, incoming, after, events) in rows.clone() {
            let mut a = Node::new(1);
            a.auth = Arc::new(match local {
                Some(b) => TestAuthority::with_config(b),
                None => TestAuthority::new(),
            });
            let mut d = drive(&a, PEER, persistent());
            let mut steps = d.peer.handshake_messages(false);
            if when == When::Handshake {
                steps[2] = Message::GroupConfig { blob: incoming.clone() };
            }
            for m in steps {
                d.peer.send(m).await;
            }
            if when == When::Streaming {
                d.peer.send(Message::GroupConfig { blob: incoming }).await;
            }
            d.peer.send(Message::Bye).await;
            let out = d.session.await.unwrap().unwrap();
            assert_eq!(out.reason, EndReason::PeerBye, "{when:?} {label}");
            assert_eq!(a.auth.config(), after, "{when:?} {label}");
            assert_eq!(
                count_events(&a, |e| *e == CoreEvent::MembersChanged),
                events,
                "{when:?} {label}"
            );
        }
        // Case: a configuration blob the authority rejects (too short to hold an epoch).
        // Expected: the session fails with the authority's error, Invalid("bad group config").
        let a = Node::new(1);
        let mut d = drive(&a, PEER, persistent());
        let mut steps = d.peer.handshake_messages(false);
        if when == When::Handshake {
            steps[2] = Message::GroupConfig { blob: Some(vec![1, 2]) };
        }
        for m in steps {
            d.peer.send(m).await;
        }
        if when == When::Streaming {
            d.peer
                .send(Message::GroupConfig { blob: Some(vec![1, 2]) })
                .await;
        }
        assert_eq!(
            d.session.await.unwrap(),
            Err(CoreError::Invalid("bad group config".into())),
            "{when:?} bad blob"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn local_group_configuration_is_offered_in_the_handshake_and_on_push() {
    // Case: this device has configuration epoch 4; later the owner signals a membership or
    //       configuration change (`control.membership_changed`).
    // Expected: group_config{epoch-4 blob} in the handshake; after the signal, members and
    //           group_config are sent again (same content), and the session keeps running.
    let mut a = Node::new(1);
    let blob = TestAuthority::config_blob(4, b"cfg");
    a.auth = Arc::new(TestAuthority::with_config(blob.clone()));
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let quiet = d.peer.until_quiet().await;
    assert_eq!(quiet, vec![Message::Idle]);
    d.control.membership_changed.notify_one();
    let pushed = d.peer.until_quiet().await;
    assert_eq!(
        pushed,
        vec![
            Message::Members { entries: vec![] },
            Message::GroupConfig {
                blob: Some(blob.clone())
            }
        ]
    );
    assert!(!d.session.is_finished());
    d.peer.send(Message::Bye).await;
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::PeerBye);
}

// =====================================================================================
// streaming state: every message
// =====================================================================================

// Case: in the streaming state an empty-library device receives each tolerated message in turn,
// each followed by an empty probe batch.
// Expected: before acking each probe the session sends exactly the listed answers (Idle ignored);
// the store stays empty; the session ends with PeerBye and no assets_unavailable.
#[tokio::test(start_paused = true)]
async fn streaming_reaction_to_every_tolerated_message() {
    let hash = lp_model::AssetHash([0xaa; 32]);
    // (message, what the session answers before it acks the probe batch that follows)
    let rows: Vec<(Message, Vec<Message>)> = vec![
        // Case: membership or configuration with nothing new.
        // Expected: no answer.
        (Message::Members { entries: vec![] }, vec![]),
        (Message::GroupConfig { blob: None }, vec![]),
        // Case: an ack nobody asked for.
        // Expected: no answer.
        (Message::Ack { seq: 5 }, vec![]),
        // Case: index_request on an empty library.
        // Expected: index{[], more: false}.
        (
            Message::IndexRequest,
            vec![Message::Index {
                entries: vec![],
                more: false,
            }],
        ),
        // Case: an unsolicited empty index.
        // Expected: no request, no answer.
        (
            Message::Index {
                entries: vec![],
                more: false,
            },
            vec![],
        ),
        // Case: record_request for an id this device does not hold.
        // Expected: an empty
        //       record_reply with done = true.
        (
            Message::RecordRequest {
                ids: vec![(RecordKind::Favorite, rid(0xbb))],
            },
            vec![Message::RecordReply {
                records: vec![],
                done: true,
            }],
        ),
        // Case: record_request with no ids.
        // Expected: an empty record_reply, done = true.
        (
            Message::RecordRequest { ids: vec![] },
            vec![Message::RecordReply {
                records: vec![],
                done: true,
            }],
        ),
        // Case: a record_reply nobody asked for.
        // Expected: no answer (replies are not acked).
        (
            Message::RecordReply {
                records: vec![],
                done: true,
            },
            vec![],
        ),
        // Case: asset_want for a file this device does not have.
        // Expected: asset_unavailable.
        (
            Message::AssetWant { hash, offset: 0 },
            vec![Message::AssetUnavailable { hash }],
        ),
        // Case: file messages for a transfer that does not exist.
        // Expected: ignored.
        (
            Message::AssetChunk {
                hash,
                offset: 0,
                data: vec![1, 2, 3],
            },
            vec![],
        ),
        (Message::AssetAck { hash, offset: 3 }, vec![]),
        (Message::AssetDone { hash }, vec![]),
        (Message::AssetUnavailable { hash }, vec![]),
        (Message::AssetCancel { hash }, vec![]),
        // Case: idle and ping.
        // Expected: no answer.
        (Message::Idle, vec![]),
        (Message::Ping, vec![]),
    ];
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    for (i, (msg, expected)) in rows.into_iter().enumerate() {
        let name = msg.type_name();
        let probe_seq = 100 + i as u64;
        d.peer.send(msg).await;
        // The probe: an empty batch that must be acked with its last_seq, proving the session
        // is alive and in order after the message.
        d.peer.send(records(vec![], probe_seq)).await;
        let (_, before) = d
            .peer
            .until(|m| (*m == Message::Ack { seq: probe_seq }).then_some(()))
            .await;
        let answers: Vec<Message> = before.into_iter().filter(|m| *m != Message::Idle).collect();
        assert_eq!(answers, expected, "after {name}");
    }
    assert!(a.store.all_records().is_empty());
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.reason, EndReason::PeerBye);
    assert_eq!(out.assets_unavailable, vec![]);
}

#[tokio::test(start_paused = true)]
async fn streaming_fatal_messages_matrix() {
    let invalid_fav = {
        let mut f = remote_fav(5, PEER, 1_000, "t");
        f.vv = VersionVector::new(); // dots not covered
        SyncRecord::Favorite(f)
    };
    let invalid_col = {
        let mut c = lp_model::CollectionRecord::new(
            rid(6),
            dev(PEER),
            Hlc::new(1_000, 0),
            "c".into(),
            None,
            0,
        );
        c.vv = VersionVector::new();
        SyncRecord::Collection(c)
    };
    let too_many_ids: Vec<(RecordKind, RecordId)> = (0..16_385u32)
        .map(|i| {
            let mut id = [0u8; 16];
            id[..4].copy_from_slice(&i.to_be_bytes());
            (RecordKind::Favorite, RecordId(id))
        })
        .collect();
    let oversized = vec![0u8; MAX_FRAME_BYTES + 1];
    let garbage = vec![0xff, 0x00, 0x13];
    enum Send {
        Msg(Message),
        Frame(Vec<u8>),
    }
    // (label, what the peer sends after the handshake, expected error; None = any Protocol error)
    let rows: Vec<(&str, Send, Option<CoreError>)> = vec![
        // Case: hello again after the handshake.
        (
            "hello",
            Send::Msg(sample_messages(dev(PEER))[0].clone()),
            Some(CoreError::Protocol("unexpected hello after handshake".into())),
        ),
        // Case: sync_state again after the handshake.
        (
            "sync_state",
            Send::Msg(Message::SyncState { need_full: true }),
            Some(CoreError::Protocol("unexpected sync_state after handshake".into())),
        ),
        // Case: a favorite whose dots are not covered by its version vector (records stream).
        (
            "invalid favorite in records",
            Send::Msg(records(vec![invalid_fav.clone()], 1)),
            Some(CoreError::Protocol("invalid favorite record".into())),
        ),
        // Case: an invalid collection in the records stream.
        (
            "invalid collection in records",
            Send::Msg(records(vec![invalid_col.clone()], 1)),
            Some(CoreError::Protocol("invalid collection record".into())),
        ),
        // Case: invalid records inside a record_reply.
        (
            "invalid favorite in record_reply",
            Send::Msg(Message::RecordReply {
                records: vec![invalid_fav],
                done: true,
            }),
            Some(CoreError::Protocol("invalid favorite record".into())),
        ),
        (
            "invalid collection in record_reply",
            Send::Msg(Message::RecordReply {
                records: vec![invalid_col],
                done: true,
            }),
            Some(CoreError::Protocol("invalid collection record".into())),
        ),
        // Case: a record_request with 16,385 ids (limit 16,384).
        (
            "record_request too large",
            Send::Msg(Message::RecordRequest { ids: too_many_ids }),
            Some(CoreError::Protocol("record request too large".into())),
        ),
        // Case: a frame of 2 MiB + 1 bytes.
        (
            "oversized frame",
            Send::Frame(oversized),
            Some(CoreError::Protocol("frame too large: 2097153 bytes".into())),
        ),
        // Case: a frame that is not CBOR.
        ("garbage frame", Send::Frame(garbage), None),
    ];
    for (label, send, expected) in rows {
        // Expected: the session ends with the given protocol error, stores nothing, and
        //           closes the link without a bye.
        let a = Node::new(1);
        let mut d = drive(&a, PEER, persistent());
        d.peer.handshake(false).await;
        match send {
            Send::Msg(m) => d.peer.send(m).await,
            Send::Frame(f) => d.peer.send_frame(f).await,
        }
        let r = d.session.await.unwrap();
        match expected {
            Some(e) => assert_eq!(r, Err(e), "{label}"),
            None => assert!(matches!(r, Err(CoreError::Protocol(_))), "{label}: {r:?}"),
        }
        assert!(a.store.all_records().is_empty(), "{label}");
        let mut rest = Vec::new();
        while let Some(m) = d.peer.recv().await {
            rest.push(m.type_name());
        }
        assert!(!rest.contains(&"bye"), "{label}: {rest:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn record_request_at_the_limit_is_answered() {
    // Case: a record_request with exactly 16,384 ids, none of which exist here.
    // Expected: one empty record_reply with done = true; the session goes on.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let ids: Vec<(RecordKind, RecordId)> = (0..16_384u32)
        .map(|i| {
            let mut id = [0u8; 16];
            id[..4].copy_from_slice(&i.to_be_bytes());
            (RecordKind::Favorite, RecordId(id))
        })
        .collect();
    d.peer.send(Message::RecordRequest { ids }).await;
    let (reply, _) = d
        .peer
        .until(|m| matches!(m, Message::RecordReply { .. }).then(|| m.clone()))
        .await;
    assert_eq!(
        reply,
        Message::RecordReply {
            records: vec![],
            done: true
        }
    );
    d.peer.send(Message::Bye).await;
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::PeerBye);
}

#[tokio::test(start_paused = true)]
async fn unknown_message_types_are_skipped_in_every_state() {
    // Case: a frame with an unknown type "from_the_future" is slipped in before each
    //       handshake message and again while streaming.
    // Expected: the session behaves as if the frames were not there: handshake completes at
    //           version 2, a record sent afterwards is stored and acked, bye ends it.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    let noise = lp_model::bytes::to_cbor(&Envelope {
        v: 9,
        t: "from_the_future".into(),
        m: vec![0xa1, 0x61, 0x78, 0x01],
    })
    .unwrap();
    for m in d.peer.handshake_messages(false) {
        d.peer.send_frame(noise.clone()).await;
        d.peer.send(m).await;
    }
    d.peer.send_frame(noise.clone()).await;
    let f = remote_fav(5, PEER, 1_000, "hello");
    d.peer
        .send(records(vec![SyncRecord::Favorite(f.clone())], 1))
        .await;
    d.peer.send_frame(noise).await;
    d.peer
        .until(|m| (*m == Message::Ack { seq: 1 }).then_some(()))
        .await;
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!((out.reason, out.version), (EndReason::PeerBye, 2));
    assert_eq!(a.store.favorite(&rid(5)), Some(f));
}

// =====================================================================================
// receiving records
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn each_batch_is_acked_with_its_last_seq_and_counted() {
    // Case: the peer sends three batches: 2 records (last_seq 7, more), 0 records (last_seq
    //       9, more) and 1 record (last_seq 12, last).
    // Expected: acks 7, 9, 12 in that order; all three records stored; outcome counts
    //           records_received 3 and records_changed 3.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    let fav = |n: u8| SyncRecord::Favorite(remote_fav(n, PEER, 1_000 + n as u64, "t"));
    for (recs, last_seq, more) in [
        (vec![fav(1), fav(2)], 7u64, true),
        (vec![], 9, true),
        (vec![fav(3)], 12, false),
    ] {
        d.peer
            .send(Message::Records {
                records: recs,
                last_seq,
                more,
            })
            .await;
    }
    let mut acks = Vec::new();
    while acks.len() < 3 {
        if let Some(Message::Ack { seq }) = d.peer.recv().await {
            acks.push(seq);
        }
    }
    assert_eq!(acks, vec![7, 9, 12]);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!((out.records_received, out.records_changed), (3, 3));
    assert_eq!(a.store.favorites().len(), 3);
}

#[tokio::test(start_paused = true)]
async fn receiving_the_same_record_twice_changes_nothing_the_second_time() {
    // Case: the same favorite arrives in two batches.
    // Expected: both are acked; records_received 2, records_changed 1; one ItemArrived.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    let f = SyncRecord::Favorite(remote_fav(1, PEER, 1_000, "once"));
    d.peer.send(records(vec![f.clone()], 1)).await;
    d.peer.send(records(vec![f], 1)).await;
    let mut acks = 0;
    while acks < 2 {
        if let Some(Message::Ack { seq: 1 }) = d.peer.recv().await {
            acks += 1;
        }
    }
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!((out.records_received, out.records_changed), (2, 1));
    assert_eq!(
        count_events(&a, |e| matches!(e, CoreEvent::ItemArrived { .. })),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn item_arrived_event_matrix() {
    let mut trashed = remote_fav(1, PEER, 1_000, "trashed");
    edit::delete(&mut trashed, dev(PEER), Hlc::new(1_001, 0));
    let mut purged = trashed.clone();
    purge_favorite(&mut purged);
    let mut hidden = remote_fav(1, PEER, 1_000, "hidden");
    lp_sync::merge::hide_favorite(&mut hidden);
    let col = lp_model::CollectionRecord::new(
        rid(1),
        dev(PEER),
        Hlc::new(1_000, 0),
        "Work".into(),
        None,
        0,
    );
    // (label, record sent by the peer, expected ItemArrived events)
    let rows: Vec<(&str, SyncRecord, Vec<CoreEvent>)> = vec![
        // Case: a new, live favorite created on the peer. Expected: one ItemArrived with its
        //       id, title and origin device.
        (
            "new favorite",
            SyncRecord::Favorite(remote_fav(1, PEER, 1_000, "fresh")),
            vec![CoreEvent::ItemArrived {
                id: rid(1),
                title: "fresh".into(),
                from: dev(PEER),
            }],
        ),
        // Case: a new favorite relayed by the peer but created on device 7. Expected: `from`
        //       is the creating device 7.
        (
            "relayed favorite",
            SyncRecord::Favorite(remote_fav(1, 7, 1_000, "relayed")),
            vec![CoreEvent::ItemArrived {
                id: rid(1),
                title: "relayed".into(),
                from: dev(7),
            }],
        ),
        // Case: a favorite that was created on THIS device (e.g. coming back after a reset).
        // Expected: no ItemArrived.
        (
            "own favorite coming back",
            SyncRecord::Favorite(remote_fav(1, 1, 1_000, "mine")),
            vec![],
        ),
        // Case: a new favorite that is already in Recently Deleted. Expected: none.
        ("trashed favorite", SyncRecord::Favorite(trashed), vec![]),
        // Case: a purged tombstone. Expected: none.
        ("purged tombstone", SyncRecord::Favorite(purged), vec![]),
        // Case: a withdrawn copy. Expected: none.
        ("withdrawn copy", SyncRecord::Favorite(hidden), vec![]),
        // Case: a new collection. Expected: none (the event is about favorites).
        ("collection", SyncRecord::Collection(col), vec![]),
    ];
    for (label, rec, expected) in rows {
        let a = Node::new(1);
        let mut d = drive(&a, PEER, persistent());
        d.peer.handshake(false).await;
        d.peer.send(records(vec![rec], 1)).await;
        d.peer
            .until(|m| (*m == Message::Ack { seq: 1 }).then_some(()))
            .await;
        d.peer.send(Message::Bye).await;
        d.session.await.unwrap().unwrap();
        let got: Vec<CoreEvent> = a
            .sink
            .events()
            .into_iter()
            .filter(|e| matches!(e, CoreEvent::ItemArrived { .. }))
            .collect();
        assert_eq!(got, expected, "{label}");
    }
}

#[tokio::test(start_paused = true)]
async fn update_of_a_known_favorite_is_not_an_arrival() {
    // Case: the device already holds favorite X (created here); the peer sends X with a new
    //       title.
    // Expected: the title is updated, records_changed 1, and no ItemArrived.
    let a = Node::new(1);
    let id = a.store.create_text("old", "body");
    let mut newer = a.store.favorite(&id).unwrap();
    edit::set_title(&mut newer, dev(PEER), Hlc::new(u64::MAX >> 20, 0), "new".into());
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer
        .send(records(vec![SyncRecord::Favorite(newer)], 1))
        .await;
    d.peer
        .until(|m| (*m == Message::Ack { seq: 1 }).then_some(()))
        .await;
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.records_changed, 1);
    assert_eq!(a.store.favorite(&id).unwrap().title.value, "new");
    assert_eq!(
        count_events(&a, |e| matches!(e, CoreEvent::ItemArrived { .. })),
        0
    );
}

#[tokio::test(start_paused = true)]
async fn local_clock_moves_past_every_received_timestamp() {
    // Case: the peer's clock is a year ahead: its favorite has created/field HLC = now + 1 y,
    //       and its collection's visibility was written at now + 2 y.
    // Expected: after merging, the local clock issues timestamps later than both, so a local
    //           edit made right afterwards wins over the peer's write (last-writer-wins).
    let a = Node::new(1);
    let year = 365 * 24 * 3600 * 1000u64;
    let ahead = a.store.wall_ms() + year;
    let f = remote_fav(1, PEER, ahead, "future");
    let mut c = lp_model::CollectionRecord::new(
        rid(2),
        dev(PEER),
        Hlc::new(1_000, 0),
        "c".into(),
        None,
        0,
    );
    edit::set_collection_visibility(
        &mut c,
        dev(PEER),
        Hlc::new(ahead + year, 0),
        lp_model::Visibility::Team,
    );
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer
        .send(records(
            vec![SyncRecord::Favorite(f), SyncRecord::Collection(c)],
            2,
        ))
        .await;
    d.peer
        .until(|m| (*m == Message::Ack { seq: 2 }).then_some(()))
        .await;
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
    assert!(a.store.now_hlc() > Hlc::new(ahead + year, 0));
    a.store.set_notes(&rid(1), "local note").unwrap();
    let edited = a.store.favorite(&rid(1)).unwrap();
    assert!(edited.notes.hlc > Hlc::new(ahead + year, 0));
}

#[tokio::test(start_paused = true)]
async fn record_merged_from_the_peer_is_not_echoed_back() {
    // Case: the peer sends favorite F to an empty device in a persistent session.
    // Expected: ack 1; then, after the batch delay, the relay batch for the peer is EMPTY
    //           (records = [], last_seq = 1): the record identical to what the peer sent is
    //           suppressed, but the batch is still sent so the peer's ack covers it.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    let f = remote_fav(1, PEER, 1_000, "from peer");
    d.peer
        .send(records(vec![SyncRecord::Favorite(f.clone())], 1))
        .await;
    let got = d.peer.until_quiet().await;
    assert_eq!(
        got,
        vec![
            records(vec![], 0), // the session's first batch
            Message::Ack { seq: 1 },
            records(vec![], 1), // relay batch with the echo removed
        ]
    );
    // Case: the peer acks both batches.
    // Expected: the session reports idle exactly once.
    d.peer.send(Message::Ack { seq: 0 }).await;
    d.peer.send(Message::Ack { seq: 1 }).await;
    assert_eq!(d.peer.until_quiet().await, vec![Message::Idle]);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.records_sent, 0);
    assert_eq!(a.store.favorite(&rid(1)), Some(f));
}

#[tokio::test(start_paused = true)]
async fn merged_record_that_differs_from_the_peers_copy_is_sent_back() {
    // Case: both sides edited the title of the same favorite concurrently; the peer sends its
    //       version.
    // Expected: the device merges (one conflict) and sends the merged record back, because
    //           it differs from what the peer sent; the record sent equals the stored one.
    let a = Node::new(1);
    let id = a.store.create_text("base", "body");
    let base = a.store.favorite(&id).unwrap();
    a.store.set_title(&id, "local edit").unwrap();
    let mut theirs = base.clone();
    edit::set_title(
        &mut theirs,
        dev(PEER),
        Hlc::new(a.store.wall_ms() + 60_000, 0),
        "peer edit".into(),
    );
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer
        .send(records(vec![SyncRecord::Favorite(theirs)], 1))
        .await;
    let got = d.peer.until_quiet().await;
    let stored = a.store.favorite(&id).unwrap();
    assert_eq!(stored.title.value, "peer edit");
    assert_eq!(a.store.conflicts(&id).len(), 1);
    let sent_back: Vec<&Message> = got
        .iter()
        .filter(|m| matches!(m, Message::Records { records, .. } if !records.is_empty()))
        .collect();
    assert_eq!(sent_back.len(), 2, "first batch (local version) and the merged record: {got:?}");
    assert_eq!(
        sent_back[1],
        &Message::Records {
            records: vec![SyncRecord::Favorite(stored)],
            last_seq: a.store.current_seq().unwrap(),
            more: false
        }
    );
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
}

// =====================================================================================
// sending records: cursor, acks, back-pressure
// =====================================================================================

// Case: a device with 3 favorites sends its first batch (3 records, last_seq 3, more false); the
// peer sends the acks of each row, then Bye.
// Expected: sent_acked_seq and the DeliveryChanged count match each row; is_delivered per record
// follows the cursor; last_seen is set exactly when at least one ack was sent.
#[tokio::test(start_paused = true)]
async fn cursor_moves_only_on_ack_matrix() {
    // The device holds 3 favorites (change-log seq 1..3); its first batch has last_seq 3.
    // (label, acks sent by the peer, expected sent_acked_seq, expected DeliveryChanged events)
    let rows: [(&str, &[u64], u64, usize); 6] = [
        // Case: no ack at all.
        // Expected: cursor stays 0, no event.
        ("no ack", &[], 0, 0),
        // Case: the batch is acked.
        // Expected: cursor 3, one event.
        ("exact ack", &[3], 3, 1),
        // Case: an ack beyond what was sent.
        // Expected: clamped to 3.
        ("ack ahead of what was sent", &[999], 3, 1),
        // Case: a partial ack (2).
        // Expected: cursor 2.
        ("partial ack", &[2], 2, 1),
        // Case: acks going backwards (2, then 1).
        // Expected: cursor stays 2; one event.
        ("ack going backwards", &[2, 1], 2, 1),
        // Case: partial then full (2, then 3).
        // Expected: cursor 3; two events.
        ("partial then full", &[2, 3], 3, 2),
    ];
    for (label, acks, expected_seq, expected_events) in rows {
        let a = Node::new(1);
        let ids: Vec<RecordId> = (0..3).map(|i| a.store.create_text(&format!("n{i}"), "x")).collect();
        let mut d = drive(&a, PEER, persistent());
        d.peer.handshake(false).await;
        let (first, _) = d
            .peer
            .until(|m| matches!(m, Message::Records { .. }).then(|| m.clone()))
            .await;
        match &first {
            Message::Records {
                records,
                last_seq,
                more,
            } => {
                assert_eq!((records.len(), *last_seq, *more), (3, 3, false), "{label}");
            }
            other => panic!("{other:?}"),
        }
        for seq in acks {
            d.peer.send(Message::Ack { seq: *seq }).await;
        }
        d.peer.send(Message::Bye).await;
        d.session.await.unwrap().unwrap();
        let cur = a.store.peer_cursor(&dev(PEER)).unwrap();
        assert_eq!(cur.sent_acked_seq, expected_seq, "{label}");
        assert_eq!(
            count_events(&a, |e| *e == CoreEvent::DeliveryChanged { peer: dev(PEER) }),
            expected_events,
            "{label}"
        );
        // Delivery status per record follows the cursor.
        for (i, id) in ids.iter().enumerate() {
            let seq = a.store.record_seq(id).unwrap();
            assert_eq!(
                lp_sync::is_delivered(seq, cur.sent_acked_seq),
                (i as u64 + 1) <= expected_seq,
                "{label}: record {i}"
            );
        }
        // last_seen is set by the first ack only.
        assert_eq!(cur.last_seen != Hlc::ZERO, !acks.is_empty(), "{label}");
    }
}

#[tokio::test(start_paused = true)]
async fn ack_of_an_empty_first_batch_records_that_the_peer_was_seen() {
    // Case: an empty device; the peer acks the empty first batch (seq 0).
    // Expected: the cursor is stored with sent_acked_seq 0 and a non-zero last_seen; one
    //           DeliveryChanged event; a second ack 0 adds no event.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer.send(Message::Ack { seq: 0 }).await;
    d.peer.send(Message::Ack { seq: 0 }).await;
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
    let cur = a.store.peer_cursor(&dev(PEER)).unwrap();
    assert_eq!(cur.sent_acked_seq, 0);
    assert_ne!(cur.last_seen, Hlc::ZERO);
    assert!(!cur.needs_full_reconcile);
    assert_eq!(
        count_events(&a, |e| *e == CoreEvent::DeliveryChanged { peer: dev(PEER) }),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn at_most_max_inflight_batches_are_unacked() {
    // Case: 10 favorites, batch_size 1, max_inflight_batches 2; the peer acks nothing at
    //       first, then acks one batch at a time.
    // Expected: exactly 2 batches (seq 1 and 2) are sent and then nothing; each ack releases
    //           exactly one more batch; no idle while batches are outstanding.
    let a = Node::new(1);
    for i in 0..10 {
        a.store.create_text(&format!("n{i}"), "x");
    }
    let cfg = SessionConfig {
        batch_size: 1,
        max_inflight_batches: 2,
        ..persistent()
    };
    let mut d = drive(&a, PEER, cfg);
    d.peer.handshake(false).await;
    let seqs = |msgs: &[Message]| -> Vec<(u64, bool)> {
        msgs.iter()
            .map(|m| match m {
                Message::Records { last_seq, more, records } => {
                    assert_eq!(records.len(), 1);
                    (*last_seq, *more)
                }
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    };
    let first = d.peer.until_quiet().await;
    assert_eq!(seqs(&first), vec![(1, true), (2, true)]);
    d.peer.send(Message::Ack { seq: 1 }).await;
    let next = d.peer.until_quiet().await;
    assert_eq!(seqs(&next), vec![(3, true)]);
    d.peer.send(Message::Ack { seq: 2 }).await;
    d.peer.send(Message::Ack { seq: 3 }).await;
    let next = d.peer.until_quiet().await;
    assert_eq!(seqs(&next), vec![(4, true), (5, true)]);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.records_sent, 5);
    assert_eq!(a.store.peer_cursor(&dev(PEER)).unwrap().sent_acked_seq, 3);
}

// =====================================================================================
// idle, ping, timeout, bye, cancel, wind-down
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn idle_is_announced_once_and_again_only_after_peer_activity() {
    let hash = lp_model::AssetHash([0xaa; 32]);
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    // Case: handshake done, the peer acked the first batch and sent its catch-up batch.
    // Expected: exactly one idle.
    d.peer.handshake_and_catch_up().await;
    assert_eq!(d.peer.until_quiet().await, vec![Message::Idle]);

    // (message from the peer, number of idle messages the session sends afterwards)
    let rows: Vec<(Message, usize)> = vec![
        // Case: messages that cannot make the session busy. Expected: no new idle.
        (Message::Ping, 0),
        (Message::Idle, 0),
        (Message::Ack { seq: 0 }, 0),
        (Message::AssetAck { hash, offset: 1 }, 0),
        (Message::AssetCancel { hash }, 0),
        (
            Message::RecordReply {
                records: vec![],
                done: true,
            },
            0,
        ),
        // Case: messages that may make it busy (§2.6). Expected: idle is announced again.
        (records(vec![], 0), 1),
        (Message::IndexRequest, 1),
        (
            Message::Index {
                entries: vec![],
                more: false,
            },
            1,
        ),
        (Message::RecordRequest { ids: vec![] }, 1),
        (Message::AssetWant { hash, offset: 0 }, 1),
    ];
    for (msg, expected) in rows {
        let name = msg.type_name();
        d.peer.send(msg).await;
        let got = d.peer.until_quiet().await;
        let idles = got.iter().filter(|m| **m == Message::Idle).count();
        assert_eq!(idles, expected, "after {name}: {got:?}");
    }
    assert!(!d.session.is_finished(), "a persistent session does not end on idle");
    d.peer.send(Message::Bye).await;
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::PeerBye);
}

#[tokio::test(start_paused = true)]
async fn no_idle_before_the_peer_caught_up_or_acked() {
    // Case 1: the peer never acks the session's first batch.
    // Expected: no idle is sent.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer.send(records(vec![], 0)).await;
    let got = d.peer.until_quiet().await;
    assert!(!got.contains(&Message::Idle), "{got:?}");
    // Case 2: it acks, but its own batches so far all said `more = true`.
    // Expected: still no idle; after a final batch with more = false, idle arrives.
    let b = Node::new(1);
    let mut d2 = drive(&b, PEER, persistent());
    d2.peer.handshake(false).await;
    d2.peer.send(Message::Ack { seq: 0 }).await;
    d2.peer
        .send(Message::Records {
            records: vec![],
            last_seq: 4,
            more: true,
        })
        .await;
    let got = d2.peer.until_quiet().await;
    assert!(!got.contains(&Message::Idle), "{got:?}");
    d2.peer.send(records(vec![], 5)).await;
    let got = d2.peer.until_quiet().await;
    assert_eq!(got, vec![Message::Ack { seq: 5 }, Message::Idle]);
    for d in [d, d2] {
        d.cancel.cancel();
        d.session.await.unwrap().unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn until_idle_session_says_bye_only_after_the_peers_idle() {
    // Case: an UntilIdle session is idle, but the peer has not said idle yet.
    // Expected: it sends idle and stays (only pings follow).
    let a = Node::new(1);
    let mut d = drive(&a, PEER, until_idle());
    d.peer.handshake_and_catch_up().await;
    assert_eq!(d.peer.until_quiet().await, vec![Message::Idle]);
    assert!(!d.session.is_finished());
    // Case: the peer says idle.
    // Expected: bye, and the session ends with reason Idle.
    d.peer.send(Message::Idle).await;
    assert_eq!(d.peer.recv().await, Some(Message::Bye));
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.reason, EndReason::Idle);
    assert_eq!(out.version, 2);
}

#[tokio::test(start_paused = true)]
async fn peers_idle_is_forgotten_when_this_side_sends_new_work() {
    // Case: UntilIdle; the peer says idle early (before acking). The session then has to send
    //       its first batch of one record.
    // Expected: it does not end on the stale idle: after the peer acks and says idle again,
    //           it says bye.
    let a = Node::new(1);
    a.store.create_text("n", "x");
    let mut d = drive(&a, PEER, until_idle());
    for m in d.peer.handshake_messages(false) {
        d.peer.send(m).await;
    }
    d.peer.send(Message::Idle).await; // stale: sent before the session's batch
    d.peer.send(records(vec![], 0)).await;
    d.peer.send(Message::Ack { seq: 1 }).await;
    let got = d.peer.until_quiet().await;
    assert!(!got.contains(&Message::Bye), "{got:?}");
    assert!(got.contains(&Message::Idle), "{got:?}");
    d.peer.send(Message::Idle).await;
    assert_eq!(d.peer.recv().await, Some(Message::Bye));
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::Idle);
}

#[tokio::test(start_paused = true)]
async fn ping_every_20_seconds_of_silence_and_timeout_after_75() {
    // Case: after both sides are idle the peer stops sending anything.
    // Expected: the session pings 20, 40 and 60 s after its last frame and fails with Timeout
    //           exactly 75 s after the last frame it received.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    d.peer
        .until(|m| (*m == Message::Idle).then_some(()))
        .await;
    let quiet_since = Instant::now();
    let mut ping_times = Vec::new();
    while let Some(m) = d.peer.recv().await {
        assert_eq!(m, Message::Ping);
        ping_times.push(quiet_since.elapsed());
    }
    assert_eq!(
        ping_times,
        vec![
            Duration::from_secs(20),
            Duration::from_secs(40),
            Duration::from_secs(60)
        ]
    );
    assert_eq!(d.session.await.unwrap(), Err(CoreError::Timeout));
    assert_eq!(quiet_since.elapsed(), Duration::from_secs(75));
}

#[tokio::test(start_paused = true)]
async fn any_message_from_the_peer_keeps_the_session_alive() {
    // Case: the peer sends only a ping every 60 s for 10 minutes.
    // Expected: the session is still running after 10 minutes (no timeout), then ends with
    //           the peer's bye.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    for _ in 0..10 {
        tokio::time::sleep(Duration::from_secs(60)).await;
        d.peer.send(Message::Ping).await;
    }
    assert!(!d.session.is_finished());
    d.peer.send(Message::Bye).await;
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::PeerBye);
}

#[tokio::test(start_paused = true)]
async fn without_idle_timeout_a_silent_peer_is_tolerated() {
    // Case: idle_timeout = None; the peer is silent for an hour (and 10 s) after the session's
    //       idle.
    // Expected: the session is still running; it sent a ping every 20 s (180 pings).
    let a = Node::new(1);
    let cfg = SessionConfig {
        idle_timeout: None,
        ..persistent()
    };
    let mut d = drive(&a, PEER, cfg);
    d.peer.handshake_and_catch_up().await;
    d.peer
        .until(|m| (*m == Message::Idle).then_some(()))
        .await;
    tokio::time::sleep(Duration::from_secs(3610)).await;
    assert!(!d.session.is_finished());
    d.cancel.cancel();
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::Cancelled);
    let mut pings = 0;
    let mut last = None;
    while let Some(m) = d.peer.recv().await {
        if m == Message::Ping {
            pings += 1;
        }
        last = Some(m);
    }
    assert_eq!(pings, 180);
    assert_eq!(last, Some(Message::Bye));
}

#[tokio::test(start_paused = true)]
async fn cancel_while_streaming_says_bye_and_keeps_unacked_work_for_next_time() {
    // Case: the device sent a batch of 2 records that the peer has not acked; the session is
    //       cancelled.
    // Expected: bye is sent; reason Cancelled; the cursor is still 0, so the next session
    //           sends the same 2 records again.
    let a = Node::new(1);
    a.store.create_text("n1", "x");
    a.store.create_text("n2", "x");
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer
        .until(|m| matches!(m, Message::Records { .. }).then_some(()))
        .await;
    d.cancel.cancel();
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::Cancelled);
    let mut last = None;
    while let Some(m) = d.peer.recv().await {
        last = Some(m);
    }
    assert_eq!(last, Some(Message::Bye));
    assert_eq!(a.store.peer_cursor(&dev(PEER)).unwrap().sent_acked_seq, 0);

    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    let (n, _) = d
        .peer
        .until(|m| match m {
            Message::Records { records, .. } => Some(records.len()),
            _ => None,
        })
        .await;
    assert_eq!(n, 2);
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn wind_down_turns_a_persistent_session_into_until_idle() {
    // Case: a persistent session is idle and so is the peer; the owner requests wind-down.
    // Expected: idle is announced again under the new mode; after the peer's next idle the
    //           session says bye and ends with reason Idle.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    d.peer.send(Message::Idle).await;
    assert_eq!(d.peer.until_quiet().await, vec![Message::Idle]);
    assert!(!d.session.is_finished());
    d.control.wind_down.notify_one();
    // The peer's earlier idle still counts, so the session can leave at once.
    let mut got = Vec::new();
    while let Some(m) = d.peer.recv().await {
        got.push(m);
    }
    assert_eq!(got, vec![Message::Idle, Message::Bye]);
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::Idle);
}

#[tokio::test(start_paused = true)]
async fn local_change_in_a_persistent_session_is_sent_after_the_batch_delay() {
    // Case: both sides idle; the device creates two favorites 100 ms apart.
    // Expected: one batch with both records, sent 300 ms (batch_delay) after the first
    //           change; idle is announced again once the peer acks it.
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    d.peer
        .until(|m| (*m == Message::Idle).then_some(()))
        .await;
    let start = Instant::now();
    a.store.create_text("one", "x");
    tokio::time::sleep(Duration::from_millis(100)).await;
    a.store.create_text("two", "y");
    let batch = d.peer.recv().await.unwrap();
    assert_eq!(start.elapsed(), Duration::from_millis(300));
    match batch {
        Message::Records {
            records,
            last_seq,
            more,
        } => assert_eq!((records.len(), last_seq, more), (2, 2, false)),
        other => panic!("{other:?}"),
    }
    d.peer.send(Message::Ack { seq: 2 }).await;
    assert_eq!(d.peer.until_quiet().await, vec![Message::Idle]);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.records_sent, 2);
}

// =====================================================================================
// full reconciliation, message level
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn peer_asking_for_full_reconciliation_gets_the_index_first() {
    // Case: the device holds 2 favorites and 1 collection; the peer's sync_state says
    //       need_full = true (the device itself does not need one).
    // Expected: sync_state{need_full: false}, then one index frame with the 3 ids and their
    //           version vectors (more = false), before the first records batch; the outcome
    //           says full_reconcile; the device's own cursor flag stays false.
    let a = Node::new(1);
    let f1 = a.store.create_text("a", "x");
    let c1 = a.store.create_collection("Work", None);
    let f2 = a.store.create_text("b", "y");
    a.store.set_title(&f2, "b2").unwrap();
    let mut d = drive(&a, PEER, persistent());
    let need = d.peer.handshake(true).await;
    assert!(!need);
    let index = d.peer.recv().await.unwrap();
    let mut expected: Vec<(RecordKind, RecordId, VersionVector)> = vec![
        (RecordKind::Favorite, f1, a.store.favorite(&f1).unwrap().vv),
        (RecordKind::Collection, c1, a.store.collection(&c1).unwrap().vv),
        (RecordKind::Favorite, f2, a.store.favorite(&f2).unwrap().vv),
    ];
    expected.sort_by_key(|e| e.1);
    assert_eq!(
        index,
        Message::Index {
            entries: expected,
            more: false
        }
    );
    assert_eq!(a.store.favorite(&f2).unwrap().vv.get(&dev(1)), 2);
    let next = d.peer.recv().await.unwrap();
    assert_eq!(next.type_name(), "records");
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert!(out.full_reconcile);
    assert!(!a.store.peer_cursor(&dev(PEER)).unwrap().needs_full_reconcile);
}

#[tokio::test(start_paused = true)]
async fn own_full_reconciliation_flag_is_announced_and_cleared_only_when_both_are_idle() {
    // Case: the device's cursor for the peer says needs_full_reconcile.
    // Expected: sync_state{need_full: true} and an (empty) index. The flag stays set while
    //           the peer has not sent its index, and after the session is idle but the peer
    //           has not said idle; it is cleared once the peer says idle.
    let a = Node::new(1);
    a.store
        .set_peer_cursor(
            &dev(PEER),
            &lp_model::PeerCursor {
                sent_acked_seq: 0,
                last_seen: Hlc::ZERO,
                needs_full_reconcile: true,
            },
        )
        .unwrap();
    let flag = |a: &Node| a.store.peer_cursor(&dev(PEER)).unwrap().needs_full_reconcile;
    let mut d = drive(&a, PEER, persistent());
    assert!(d.peer.handshake(false).await);
    assert_eq!(
        d.peer.recv().await,
        Some(Message::Index {
            entries: vec![],
            more: false
        })
    );
    d.peer.send(Message::Ack { seq: 0 }).await;
    d.peer.send(records(vec![], 0)).await;
    let got = d.peer.until_quiet().await;
    assert!(!got.contains(&Message::Idle), "not idle before the peer's index: {got:?}");
    assert!(flag(&a));

    d.peer
        .send(Message::Index {
            entries: vec![],
            more: false,
        })
        .await;
    assert_eq!(d.peer.until_quiet().await, vec![Message::Idle]);
    assert!(flag(&a), "idle here, but the peer has not finished");

    d.peer.send(Message::Idle).await;
    d.peer.until_quiet().await;
    assert!(!flag(&a), "both sides finished");
    d.peer.send(Message::Bye).await;
    assert!(d.session.await.unwrap().unwrap().full_reconcile);
}

#[tokio::test(start_paused = true)]
async fn stale_peer_is_flagged_before_sync_state_is_sent() {
    for (label, away_ms, expect_full) in [
        ("exactly 90 days", lp_model::STALE_MEMBER_MS, false),
        ("90 days and 1 ms", lp_model::STALE_MEMBER_MS + 1, true),
    ] {
        // Case: the peer was last seen `away_ms` ago (cursor.last_seen), flag not set.
        // Expected: need_full only if it is MORE than 90 days; in that case the flag is
        //           already stored when sync_state goes out, so a cut cannot lose it.
        let a = Node::new(1);
        let now = a.store.wall_ms();
        a.store
            .set_peer_cursor(
                &dev(PEER),
                &lp_model::PeerCursor {
                    sent_acked_seq: 0,
                    last_seen: Hlc::new(now - away_ms, 0),
                    needs_full_reconcile: false,
                },
            )
            .unwrap();
        let mut d = drive(&a, PEER, persistent());
        assert_eq!(d.peer.handshake(false).await, expect_full, "{label}");
        assert_eq!(
            a.store.peer_cursor(&dev(PEER)).unwrap().needs_full_reconcile,
            expect_full,
            "{label}"
        );
        d.peer.cut.cut();
        let out = d.session.await.unwrap().unwrap();
        assert_eq!(out.full_reconcile, expect_full, "{label}");
        assert_eq!(
            a.store.peer_cursor(&dev(PEER)).unwrap().needs_full_reconcile,
            expect_full,
            "{label}: survives the cut"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn index_is_compared_and_only_newer_or_unknown_records_are_requested() {
    // Case: the device holds favorites K (known, same version), O (the peer's is older),
    //       N (the peer's is newer), C (concurrent). The peer's index (sent in two frames)
    //       lists K, O, N, C and an unknown favorite U and unknown collection V.
    // Expected: nothing is requested until the last index frame; then one record_request for
    //           exactly N, C, U, V, in index order.
    let a = Node::new(1);
    let k = a.store.create_text("k", "x");
    let o = a.store.create_text("o", "x");
    let n = a.store.create_text("n", "x");
    let c = a.store.create_text("c", "x");
    a.store.set_title(&o, "o2").unwrap(); // local vv {1:2}
    let vv_of = |id: &RecordId| a.store.favorite(id).unwrap().vv;
    let mut newer = vv_of(&n);
    newer.next_dot(dev(PEER));
    let mut concurrent = VersionVector::new();
    concurrent.next_dot(dev(PEER));
    let mut older = VersionVector::new();
    older.next_dot(dev(1));
    let (u, v) = (rid(0xe1), rid(0xe2));
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(true).await;
    d.peer
        .send(Message::Index {
            entries: vec![
                (RecordKind::Favorite, k, vv_of(&k)),
                (RecordKind::Favorite, o, older),
                (RecordKind::Favorite, n, newer),
            ],
            more: true,
        })
        .await;
    let got = d.peer.until_quiet().await;
    assert!(
        !got.iter().any(|m| matches!(m, Message::RecordRequest { .. })),
        "no request before the index is complete: {got:?}"
    );
    d.peer
        .send(Message::Index {
            entries: vec![
                (RecordKind::Favorite, c, concurrent),
                (RecordKind::Favorite, u, VersionVector::new()),
                (RecordKind::Collection, v, VersionVector::new()),
            ],
            more: false,
        })
        .await;
    let (req, _) = d
        .peer
        .until(|m| matches!(m, Message::RecordRequest { .. }).then(|| m.clone()))
        .await;
    assert_eq!(
        req,
        Message::RecordRequest {
            ids: vec![
                (RecordKind::Favorite, n),
                (RecordKind::Favorite, c),
                (RecordKind::Favorite, u),
                (RecordKind::Collection, v),
            ]
        }
    );
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.purged_by_reconcile, 0, "nothing was acked before, so nothing is purged");
}

#[tokio::test(start_paused = true)]
async fn requests_are_split_every_4096_ids_and_idle_waits_for_every_reply() {
    // Case: full reconciliation; the peer's index lists 5,000 favorites unknown here.
    // Expected: two record_request frames (4,096 and 904 ids). The session is not idle until
    //           both are answered with done = true (a reply with done = false does not count).
    let a = Node::new(1);
    let ids: Vec<RecordId> = (0..5_000u32)
        .map(|i| {
            let mut id = [0xc0u8; 16];
            id[..4].copy_from_slice(&i.to_be_bytes());
            RecordId(id)
        })
        .collect();
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(true).await;
    d.peer.send(Message::Ack { seq: 0 }).await;
    d.peer.send(records(vec![], 0)).await;
    d.peer
        .send(Message::Index {
            entries: ids
                .iter()
                .map(|id| (RecordKind::Favorite, *id, VersionVector::new()))
                .collect(),
            more: false,
        })
        .await;
    let got = d.peer.until_quiet().await;
    let sizes: Vec<usize> = got
        .iter()
        .filter_map(|m| match m {
            Message::RecordRequest { ids } => Some(ids.len()),
            _ => None,
        })
        .collect();
    assert_eq!(sizes, vec![4_096, 904]);
    assert!(!got.contains(&Message::Idle), "{:?}", got.iter().map(Message::type_name).collect::<Vec<_>>());

    let reply = |done| Message::RecordReply {
        records: vec![],
        done,
    };
    d.peer.send(reply(false)).await;
    d.peer.send(reply(true)).await;
    let got = d.peer.until_quiet().await;
    assert!(!got.contains(&Message::Idle), "one request is still open: {got:?}");
    d.peer.send(reply(true)).await;
    assert_eq!(d.peer.until_quiet().await, vec![Message::Idle]);
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn unsolicited_index_fills_gaps_but_never_purges() {
    // Case: NO full reconciliation was agreed. The device holds favorite L, which the peer
    //       acknowledged in an earlier session. The peer sends an index that lacks L and
    //       lists an unknown favorite U.
    // Expected: U is requested; L is NOT turned into a tombstone (purging needs an agreed
    //           full reconciliation); purged_by_reconcile = 0.
    let a = Node::new(1);
    let l = a.store.create_text("keep me", "x");
    a.store
        .set_peer_cursor(
            &dev(PEER),
            &lp_model::PeerCursor {
                sent_acked_seq: a.store.current_seq().unwrap(),
                last_seen: Hlc::new(a.store.wall_ms(), 0),
                needs_full_reconcile: false,
            },
        )
        .unwrap();
    let u = rid(0xe1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer
        .send(Message::Index {
            entries: vec![(RecordKind::Favorite, u, VersionVector::new())],
            more: false,
        })
        .await;
    let (req, _) = d
        .peer
        .until(|m| matches!(m, Message::RecordRequest { .. }).then(|| m.clone()))
        .await;
    assert_eq!(
        req,
        Message::RecordRequest {
            ids: vec![(RecordKind::Favorite, u)]
        }
    );
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.purged_by_reconcile, 0);
    assert!(!out.full_reconcile);
    assert!(a.store.favorite(&l).unwrap().is_live());
}

#[tokio::test(start_paused = true)]
async fn full_reconciliation_purges_only_acknowledged_favorites_missing_from_the_peer() {
    // Case: full reconciliation. The device holds: favorite ACKED (acknowledged by the peer
    //       earlier), favorite NEW (created after the last ack), collection COL (acknowledged)
    //       and an already purged tombstone TOMB (acknowledged). The peer's index is empty.
    // Expected: ACKED becomes a purged tombstone (the peer collected it, TC43); NEW stays
    //           live (it is new to the peer); COL stays (collections are never purged this
    //           way); TOMB is not counted again; purged_by_reconcile = 1.
    let a = Node::new(1);
    let acked = a.store.create_text("acked", "x");
    let col = a.store.create_collection("Col", None);
    let tomb = a.store.create_text("tomb", "x");
    a.store.delete(&tomb).unwrap();
    a.store.purge(&tomb).unwrap();
    a.store
        .set_peer_cursor(
            &dev(PEER),
            &lp_model::PeerCursor {
                sent_acked_seq: a.store.current_seq().unwrap(),
                last_seen: Hlc::new(a.store.wall_ms(), 0),
                needs_full_reconcile: true,
            },
        )
        .unwrap();
    let new = a.store.create_text("new", "y");
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer
        .send(Message::Index {
            entries: vec![],
            more: false,
        })
        .await;
    d.peer.until_quiet().await;
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.purged_by_reconcile, 1);
    assert!(a.store.favorite(&acked).unwrap().purged);
    assert!(a.store.favorite(&new).unwrap().is_live());
    assert!(a.store.collection(&col).unwrap().deleted.value.is_none());
    assert!(a.store.favorite(&tomb).unwrap().purged);
}

#[tokio::test(start_paused = true)]
async fn record_requests_are_answered_in_frames_of_batch_size() {
    // Case: the device holds 5 favorites and 1 collection; batch_size = 2. The peer requests
    //       the 5 favorites, one unknown id, and the collection's id as kind "favorite".
    // Expected: three record_reply frames with 2, 2 and 1 records, `done` only on the last;
    //           the unknown id and the wrong-kind id are skipped; records in request order.
    let a = Node::new(1);
    let favs: Vec<RecordId> = (0..5).map(|i| a.store.create_text(&format!("n{i}"), "x")).collect();
    let col = a.store.create_collection("Work", None);
    let cfg = SessionConfig {
        batch_size: 2,
        ..persistent()
    };
    let mut d = drive(&a, PEER, cfg);
    d.peer.handshake(false).await;
    let mut ids: Vec<(RecordKind, RecordId)> =
        favs.iter().map(|id| (RecordKind::Favorite, *id)).collect();
    ids.insert(2, (RecordKind::Favorite, rid(0xee)));
    ids.push((RecordKind::Favorite, col));
    d.peer.send(Message::RecordRequest { ids }).await;
    let mut replies: Vec<(Vec<RecordId>, bool)> = Vec::new();
    while replies.last().is_none_or(|(_, done)| !done) {
        if let Some(Message::RecordReply { records, done }) = d.peer.recv().await {
            replies.push((records.iter().map(SyncRecord::id).collect(), done));
        }
    }
    assert_eq!(
        replies,
        vec![
            (vec![favs[0], favs[1]], false),
            (vec![favs[2], favs[3]], false),
            (vec![favs[4]], true),
        ]
    );
    // Case: the collection requested with the right kind.
    // Expected: one reply with the collection record, done = true.
    d.peer
        .send(Message::RecordRequest {
            ids: vec![(RecordKind::Collection, col)],
        })
        .await;
    let (reply, _) = d
        .peer
        .until(|m| matches!(m, Message::RecordReply { .. }).then(|| m.clone()))
        .await;
    assert_eq!(
        reply,
        Message::RecordReply {
            records: vec![SyncRecord::Collection(a.store.collection(&col).unwrap())],
            done: true
        }
    );
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
async fn record_reply_is_merged_without_an_ack() {
    // Case: the peer sends a record_reply with one new favorite.
    // Expected: the favorite is stored; no ack is sent for it (replies are not acked); the
    //           outcome counts records_changed 1 but records_received 0 (stream records only).
    let a = Node::new(1);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let f = remote_fav(1, PEER, 1_000, "via reply");
    d.peer
        .send(Message::RecordReply {
            records: vec![SyncRecord::Favorite(f.clone())],
            done: true,
        })
        .await;
    let got = d.peer.until_quiet().await;
    assert!(
        !got.iter().any(|m| matches!(m, Message::Ack { .. })),
        "{got:?}"
    );
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!((out.records_received, out.records_changed), (0, 1));
    assert_eq!(a.store.favorite(&rid(1)), Some(f));
}
