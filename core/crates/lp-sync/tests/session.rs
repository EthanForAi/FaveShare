//! Sync session tests (records, membership, versions, reconciliation).

mod common;

use common::*;
use lp_model::ids::Key32;
use lp_model::{
    CoreError, CoreEvent, DeviceId, DeviceKind, FrameReceiver, FrameSender, Hlc, MemberEntry,
    MemberOp, RecordId, SyncRecord, SyncStore, STALE_MEMBER_MS,
};
use lp_sync::protocol::{decode, Decoded, Envelope, Hello};
use lp_sync::testkit::{link, link_with, LinkOptions};
use lp_sync::{
    conflicts_of, delivery_state, is_delivered, run_session, safe_tombstone_seq, CancelToken,
    DeliveryState, EndReason, Message, SessionConfig, SessionMode,
};
use std::time::Duration;

// Case: A has 3 texts, B has 1 text and a "Work" collection; they sync, then sync again.
// Expected: A ends Idle (B Idle or PeerBye); both hold the same 5 live records incl. the
// collection; B emits 3 ItemArrived, A gets ItemArrived for "b0" from B; every A record is
// delivered/Synced per B's ack cursor, A emits DeliveryChanged; second sync changes 0 records.
#[tokio::test(start_paused = true)]
async fn two_way_sync_and_delivery() {
    let a = Node::new(1);
    let b = Node::new(2);
    let a_ids: Vec<RecordId> = (0..3)
        .map(|i| a.store.create_text(&format!("a{i}"), "x"))
        .collect();
    let b_id = b.store.create_text("b0", "y");
    let col = b.store.create_collection("Work", None);
    let (oa, ob) = sync(&a, &b).await;
    assert_eq!(oa.reason, EndReason::Idle);
    assert!(matches!(ob.reason, EndReason::Idle | EndReason::PeerBye));
    assert_eq!(a.live_records(), b.live_records());
    assert_eq!(a.live_records().len(), 5);
    assert!(a.store.collection(&col).is_some());
    // ItemArrived for favorites created elsewhere.
    let arrived: Vec<_> = b
        .sink
        .events()
        .into_iter()
        .filter(|e| matches!(e, CoreEvent::ItemArrived { .. }))
        .collect();
    assert_eq!(arrived.len(), 3);
    assert!(a.sink.events().contains(&CoreEvent::ItemArrived {
        id: b_id,
        title: "b0".into(),
        from: b.dev
    }));
    // Delivery: every local record of A is acked by B.
    let cur = a.store.peer_cursor(&b.dev).unwrap();
    for id in &a_ids {
        let seq = a.store.record_seq(id).unwrap();
        assert!(is_delivered(seq, cur.sent_acked_seq));
        assert_eq!(
            delivery_state(seq, cur.sent_acked_seq, false),
            DeliveryState::Synced
        );
    }
    assert!(a
        .sink
        .events()
        .contains(&CoreEvent::DeliveryChanged { peer: b.dev }));
    // A second session finds nothing new to send.
    let (oa2, ob2) = sync(&a, &b).await;
    assert_eq!(oa2.records_changed + ob2.records_changed, 0);
}

// TC13: changes made offline are caught up on reconnect; TC14: no primary device.
// Case: A edits a note offline, syncs with B; C only syncs with B, edits the title, syncs back via B to A.
// Expected: C sees body "v2 offline"; A ends with title "from c"; A and C live records are equal.
#[tokio::test(start_paused = true)]
async fn offline_catch_up_through_a_relay() {
    let a = Node::new(1);
    let b = Node::new(2);
    let c = Node::new(3);
    let id = a.store.create_text("note", "v1");
    sync(&a, &b).await;
    a.store.set_body(&id, "v2 offline").unwrap();
    sync(&a, &b).await;
    // C only ever talks to B.
    sync(&b, &c).await;
    assert_eq!(
        c.store.favorite(&id).unwrap().body.value.as_deref(),
        Some("v2 offline")
    );
    c.store.set_title(&id, "from c").unwrap();
    sync(&c, &b).await;
    sync(&b, &a).await;
    assert_eq!(a.store.favorite(&id).unwrap().title.value, "from c");
    assert_eq!(a.live_records(), c.live_records());
}

// TC15: concurrent edits show both versions on both devices; resolving clears them everywhere.
// Case: A and B edit the same body concurrently, sync; B resolves the conflict keeping the loser, sync.
// Expected: after first sync both have exactly 1 identical conflict and equal favorites; after
// resolving, A has no conflicts (store and record) and both favorites are equal.
#[tokio::test(start_paused = true)]
async fn concurrent_edits_make_identical_conflicts() {
    let a = Node::new(1);
    let b = Node::new(2);
    let id = a.store.create_text("t", "body");
    sync(&a, &b).await;
    a.store.set_body(&id, "mac version").unwrap();
    b.store.advance_wall_ms(5);
    b.store.set_body(&id, "phone version").unwrap();
    sync(&a, &b).await;
    let ca = a.store.conflicts(&id);
    assert_eq!(ca.len(), 1);
    assert_eq!(ca, b.store.conflicts(&id));
    assert_eq!(a.store.favorite(&id), b.store.favorite(&id));
    // Resolve on B, keeping the losing side.
    b.store.resolve_conflict(&ca[0], true).unwrap();
    sync(&a, &b).await;
    assert!(a.store.conflicts(&id).is_empty());
    assert!(conflicts_of(&a.store.favorite(&id).unwrap()).is_empty());
    assert_eq!(a.store.favorite(&id), b.store.favorite(&id));
}

// TC37: delete moves to Recently Deleted everywhere; restore on the other device restores everywhere.
// Case: A deletes a synced favorite and syncs; B restores it and syncs back.
// Expected: B sees it in trash; after restore A sees it live again.
#[tokio::test(start_paused = true)]
async fn delete_and_restore_sync() {
    let a = Node::new(1);
    let b = Node::new(2);
    let id = a.store.create_text("t", "body");
    sync(&a, &b).await;
    a.store.delete(&id).unwrap();
    sync(&a, &b).await;
    assert!(b.store.favorite(&id).unwrap().in_trash());
    b.store.restore(&id).unwrap();
    sync(&b, &a).await;
    assert!(a.store.favorite(&id).unwrap().is_live());
}

// SYNC-05: a persistent session delivers a new favorite shortly after the local change.
// Case: persistent session A<->B; A creates a favorite after 2 s; wait 60 s quiet; cancel A.
// Expected: B gets it within 5 s but not before 300 ms (batch delay); both sessions still
// running after 60 s; A ends Cancelled, B ends PeerBye.
#[tokio::test(start_paused = true)]
async fn persistent_session_sends_local_changes_after_batch_delay() {
    let a = Node::new(1);
    let b = Node::new(2);
    let ((atx, arx), (btx, brx)) = link();
    let cancel = CancelToken::new();
    let ca = a.ctx(&b, test_config(SessionMode::Persistent), cancel.clone());
    let cb = b.ctx(&a, test_config(SessionMode::Persistent), CancelToken::new());
    let ha = tokio::spawn(run_session(atx, arx, ca));
    let hb = tokio::spawn(run_session(btx, brx, cb));
    tokio::time::sleep(Duration::from_secs(2)).await;
    let start = tokio::time::Instant::now();
    let id = a.store.create_text("fresh", "hello");
    while b.store.favorite(&id).is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "favorite not delivered within 5 s"
        );
    }
    assert!(
        start.elapsed() >= Duration::from_millis(300),
        "batch delay applies"
    );
    // Quiet for a minute: pings keep the session alive.
    tokio::time::sleep(Duration::from_secs(60)).await;
    assert!(!ha.is_finished() && !hb.is_finished());
    cancel.cancel();
    let oa = ha.await.unwrap().unwrap();
    let ob = hb.await.unwrap().unwrap();
    assert_eq!(oa.reason, EndReason::Cancelled);
    assert_eq!(ob.reason, EndReason::PeerBye);
}

// TC41: incompatible versions stop with a clear error and event on both sides.
// Case: A supports protocol 2..3, B supports only 1.
// Expected: A gets Err(VersionMismatch{peer_max: 1}), B gets Err(VersionMismatch{peer_max: 3});
// each emits a VersionMismatch event naming the other device and its max.
#[tokio::test(start_paused = true)]
async fn version_mismatch() {
    let a = Node::new(1);
    let b = Node::new(2);
    let cfg_a = SessionConfig {
        proto_min: 2,
        proto_max: 3,
        ..test_config(SessionMode::UntilIdle)
    };
    let cfg_b = SessionConfig {
        proto_min: 1,
        proto_max: 1,
        ..test_config(SessionMode::UntilIdle)
    };
    let (ra, rb, _) = sync_with(&a, &b, cfg_a, cfg_b, LinkOptions::default()).await;
    assert!(matches!(
        ra,
        Err(CoreError::VersionMismatch { peer_max: 1, .. })
    ));
    assert!(matches!(
        rb,
        Err(CoreError::VersionMismatch { peer_max: 3, .. })
    ));
    assert!(a.sink.events().contains(&CoreEvent::VersionMismatch {
        peer: b.dev,
        peer_max: 1
    }));
    assert!(b.sink.events().contains(&CoreEvent::VersionMismatch {
        peer: a.dev,
        peer_max: 3
    }));
}

// Case: A supports protocol 1..3, B supports 1..2.
// Expected: both sessions succeed with negotiated version 2.
#[tokio::test(start_paused = true)]
async fn overlapping_versions_pick_highest_common() {
    let a = Node::new(1);
    let b = Node::new(2);
    let cfg_a = SessionConfig {
        proto_min: 1,
        proto_max: 3,
        ..test_config(SessionMode::UntilIdle)
    };
    let cfg_b = SessionConfig {
        proto_min: 1,
        proto_max: 2,
        ..test_config(SessionMode::UntilIdle)
    };
    let (ra, rb, _) = sync_with(&a, &b, cfg_a, cfg_b, LinkOptions::default()).await;
    assert_eq!(ra.unwrap().version, 2);
    assert_eq!(rb.unwrap().version, 2);
}

/// A sender that slips an unknown message type in front of every frame.
struct Noisy<T>(T);
impl<T: FrameSender> FrameSender for Noisy<T> {
    async fn send(&mut self, frame: Vec<u8>) -> lp_model::Result<()> {
        let env = Envelope {
            v: 9,
            t: "from_the_future".into(),
            m: vec![0xa1, 0x61, 0x78, 0x01],
        };
        self.0.send(lp_model::bytes::to_cbor(&env)?).await?;
        self.0.send(frame).await
    }
}

// TC41: unknown message types are ignored; unknown record fields survive a round trip.
// Case: A's sender injects an unknown message type before every frame; A's favorite carries an
// unknown "future_field"; B edits the title and syncs back.
// Expected: both sessions succeed; B keeps future_field = "keep me"; back on A the title is
// "edited on b" and future_field is still "keep me".
#[tokio::test(start_paused = true)]
async fn unknown_messages_and_fields_survive() {
    let a = Node::new(1);
    let b = Node::new(2);
    let id = a.store.create_text("t", "b");
    a.store
        .edit_favorite(&id, |r, _, _| {
            r.extra.insert(
                "future_field".into(),
                ciborium::Value::Text("keep me".into()),
            );
        })
        .unwrap();
    let ((atx, arx), (btx, brx)) = link();
    let ca = a.ctx(&b, test_config(SessionMode::UntilIdle), CancelToken::new());
    let cb = b.ctx(&a, test_config(SessionMode::UntilIdle), CancelToken::new());
    let (ra, rb) = tokio::join!(run_session(Noisy(atx), arx, ca), run_session(btx, brx, cb));
    ra.unwrap();
    rb.unwrap();
    let got = b.store.favorite(&id).unwrap();
    assert_eq!(
        got.extra.get("future_field"),
        Some(&ciborium::Value::Text("keep me".into()))
    );
    // B edits and sends back: the unknown field is still there on A.
    b.store.set_title(&id, "edited on b").unwrap();
    sync(&b, &a).await;
    let back = a.store.favorite(&id).unwrap();
    assert_eq!(back.title.value, "edited on b");
    assert_eq!(
        back.extra.get("future_field"),
        Some(&ciborium::Value::Text("keep me".into()))
    );
}

fn entry(n: u8, op: MemberOp, author: DeviceId) -> MemberEntry {
    MemberEntry {
        id: RecordId([n; 16]),
        op,
        author,
        hlc: Hlc::new(n as u64, 0),
        sig: vec![],
    }
}
fn add(n: u8, d: DeviceId) -> MemberEntry {
    entry(
        n,
        MemberOp::Add {
            device: d,
            name: format!("dev{n}"),
            kind: DeviceKind::Mac,
            sign_pub: Key32([n; 32]),
            dh_pub: Key32([n; 32]),
            person: None,
        },
        d,
    )
}

// TC18, TC26: a removal propagates; the removed device learns it and stops.
// Case: B removes C from a 3-member group and syncs with A (which then has a new favorite); C connects to A.
// Expected: A's membership log has 4 entries and emits MembersChanged; C's session ends
// RemovedFromGroup with a RemovedFromGroup event; A's side errors NotMember; C never gets the new favorite.
#[tokio::test(start_paused = true)]
async fn removed_device_is_told_and_rejected() {
    let a = Node::new(1);
    let b = Node::new(2);
    let c = Node::new(3);
    for n in [&a, &b, &c] {
        n.store.add_member_entry(add(1, a.dev));
        n.store.add_member_entry(add(2, b.dev));
        n.store.add_member_entry(add(3, c.dev));
    }
    // B removes C, then syncs with A: A learns the removal (membership syncs first).
    b.store
        .add_member_entry(entry(4, MemberOp::Remove { device: c.dev }, b.dev));
    let secret = a.store.create_text("private", "after removal");
    sync(&a, &b).await;
    assert_eq!(a.store.membership_log().unwrap().len(), 4);
    assert!(a.sink.events().contains(&CoreEvent::MembersChanged));
    // C connects to A (still authenticated by an old key): C is told and A refuses.
    let (rc, ra, _) = sync_with(
        &c,
        &a,
        test_config(SessionMode::UntilIdle),
        test_config(SessionMode::UntilIdle),
        LinkOptions::default(),
    )
    .await;
    assert_eq!(rc.unwrap().reason, EndReason::RemovedFromGroup);
    assert!(c.sink.events().contains(&CoreEvent::RemovedFromGroup));
    assert!(matches!(ra, Err(CoreError::NotMember)));
    assert!(c.store.favorite(&secret).is_none(), "no data after removal");
}

// Case: A holds group config epoch 2 ("new"), B holds epoch 1 ("old"); they sync.
// Expected: B's config equals A's; B emits MembersChanged, A does not.
#[tokio::test(start_paused = true)]
async fn group_config_newest_epoch_wins() {
    let mut a = Node::new(1);
    let mut b = Node::new(2);
    a.auth = std::sync::Arc::new(lp_sync::testkit::TestAuthority::with_config(
        lp_sync::testkit::TestAuthority::config_blob(2, b"new"),
    ));
    b.auth = std::sync::Arc::new(lp_sync::testkit::TestAuthority::with_config(
        lp_sync::testkit::TestAuthority::config_blob(1, b"old"),
    ));
    sync(&a, &b).await;
    assert_eq!(b.auth.config(), a.auth.config());
    assert!(b.sink.events().contains(&CoreEvent::MembersChanged));
    assert!(!a.sink.events().contains(&CoreEvent::MembersChanged));
}

// TC25: a session cut at any point resumes from the stored cursor.
// Case: A has 60 favorites; first sync uses batch 5 and a link cut after 20 frames; then a clean sync.
// Expected: link is cut, both end ChannelClosed; B has between 1 and 59 records and A's acked seq > 0;
// the second sync sends at most (60 - received + 5) records and both libraries end equal.
#[tokio::test(start_paused = true)]
async fn cut_session_resumes_from_cursor() {
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..60 {
        a.store.create_text(&format!("n{i}"), "body");
    }
    let cfg = SessionConfig {
        batch_size: 5,
        max_inflight_batches: 1,
        ..test_config(SessionMode::UntilIdle)
    };
    let opts = LinkOptions {
        frame_budget: Some(20),
        ..LinkOptions::default()
    };
    let (ra, rb, cut) = sync_with(&a, &b, cfg.clone(), cfg.clone(), opts).await;
    assert!(cut.is_cut());
    assert_eq!(ra.unwrap().reason, EndReason::ChannelClosed);
    assert_eq!(rb.unwrap().reason, EndReason::ChannelClosed);
    let got = b.live_records().len();
    assert!(got > 0 && got < 60, "partial progress: {got}");
    let acked = a.store.peer_cursor(&b.dev).unwrap().sent_acked_seq;
    assert!(acked > 0);
    let (ra, _, _) = sync_with(&a, &b, cfg.clone(), cfg, LinkOptions::default()).await;
    let oa = ra.unwrap();
    assert!(
        oa.records_sent as usize <= 60 - got + 5,
        "resent only the rest: {}",
        oa.records_sent
    );
    assert_eq!(a.live_records(), b.live_records());
}

// TC16, TC43: a device away for 90+ days does a full reconciliation and does not bring back
// a favorite whose tombstone the others already collected.
// Case: C is away past STALE_MEMBER_MS; A deletes+purges a favorite and collects tombstones; C (created
// a new favorite offline) then syncs with A, and again.
// Expected: A collects 1 tombstone and forgets the favorite while C still has it live; the sync is a
// full reconcile on both sides with 1 purged on C; the favorite is not live on A or C; "stays" is live;
// C's offline favorite reaches A; needs_full_reconcile cleared both ways; next sync is not full; libraries equal.
#[tokio::test(start_paused = true)]
async fn stale_member_full_reconciliation_does_not_resurrect() {
    let a = Node::new(1);
    let b = Node::new(2);
    let c = Node::new(3);
    let gone = a.store.create_text("will be deleted", "x");
    let kept = a.store.create_text("stays", "y");
    sync(&a, &c).await;
    sync(&a, &b).await;
    // C goes away for 91 days.
    let later = STALE_MEMBER_MS + 24 * 3600 * 1000;
    for n in [&a, &b, &c] {
        n.store.advance_wall_ms(later);
    }
    a.store.delete(&gone).unwrap();
    a.store.purge(&gone).unwrap();
    let edited_while_away = c.store.create_text("written by c offline", "z");
    sync(&a, &b).await;
    // A collects tombstones acked by every non-stale member (C is stale, so it is skipped).
    let now = a.store.now_hlc();
    let cursors: Vec<_> = [b.dev, c.dev]
        .iter()
        .map(|d| a.store.peer_cursor(d).unwrap())
        .collect();
    let safe = safe_tombstone_seq(&cursors, now, a.store.current_seq().unwrap());
    assert_eq!(a.store.collect_tombstones(safe), 1);
    assert!(a.store.favorite(&gone).is_none());
    assert!(c.store.favorite(&gone).unwrap().is_live());

    let (oc, oa) = sync(&c, &a).await;
    assert!(oc.full_reconcile && oa.full_reconcile);
    assert_eq!(oc.purged_by_reconcile, 1);
    assert!(
        !c.store.favorite(&gone).is_some_and(|f| !f.purged),
        "not resurrected on C"
    );
    assert!(
        !a.store.favorite(&gone).is_some_and(|f| !f.purged),
        "not resurrected on A"
    );
    assert!(a.store.favorite(&kept).unwrap().is_live());
    assert!(
        a.store.favorite(&edited_while_away).is_some(),
        "C's new work arrives"
    );
    // The stale flag is cleared once both sides finished.
    assert!(!a.store.peer_cursor(&c.dev).unwrap().needs_full_reconcile);
    assert!(!c.store.peer_cursor(&a.dev).unwrap().needs_full_reconcile);
    let (oc2, _) = sync(&c, &a).await;
    assert!(!oc2.full_reconcile);
    assert_eq!(a.live_records(), c.live_records());
}

// A lost cursor (needs_full_reconcile) makes both sides exchange indexes and fill gaps.
// Case: after a first sync A adds 5 favorites, then sets B's cursor to its current seq with needs_full_reconcile.
// Expected: the sync is a full reconcile; B receives all 5 late favorites; libraries equal.
#[tokio::test(start_paused = true)]
async fn lost_cursor_full_reconciliation_fills_gaps() {
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..10 {
        a.store.create_text(&format!("a{i}"), "x");
    }
    sync(&a, &b).await;
    let ids: Vec<_> = (0..5)
        .map(|i| a.store.create_text(&format!("late{i}"), "y"))
        .collect();
    // Pretend A believes B has everything (corrupt cursor) but flags a full reconciliation.
    let cur = a.store.current_seq().unwrap();
    a.store
        .set_peer_cursor(
            &b.dev,
            &lp_model::PeerCursor {
                sent_acked_seq: cur,
                last_seen: Hlc::ZERO,
                needs_full_reconcile: true,
            },
        )
        .unwrap();
    let (oa, _) = sync(&a, &b).await;
    assert!(oa.full_reconcile);
    for id in ids {
        assert!(b.store.favorite(&id).is_some());
    }
    assert_eq!(a.live_records(), b.live_records());
}

// Runs on a multi-threaded runtime with spawn_blocking and lp-model's in-memory pair.
// Case: multi-threaded runtime, lp-model memory pair; A and B each create 20 favorites and sync.
// Expected: both sessions return Ok; A has 40 live records equal to B's.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn works_with_blocking_pool_and_model_pair() {
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..20 {
        a.store.create_text(&format!("a{i}"), "x");
        b.store.create_text(&format!("b{i}"), "y");
    }
    let ((atx, arx), (btx, brx)) = lp_model::memory::pair();
    let cfg = SessionConfig {
        mode: SessionMode::UntilIdle,
        batch_delay: Duration::from_millis(20),
        ..SessionConfig::default()
    };
    let ca = a.ctx(&b, cfg.clone(), CancelToken::new());
    let cb = b.ctx(&a, cfg, CancelToken::new());
    let (ra, rb) = tokio::join!(run_session(atx, arx, ca), run_session(btx, brx, cb));
    ra.unwrap();
    rb.unwrap();
    assert_eq!(a.live_records().len(), 40);
    assert_eq!(a.live_records(), b.live_records());
}

// ---- raw peer: drive one side by hand ----

async fn recv_msg(rx: &mut lp_sync::testkit::LinkRx) -> Message {
    loop {
        let f = rx.recv().await.unwrap().expect("frame");
        if let Decoded::Msg { msg, .. } = decode(&f).unwrap() {
            return msg;
        }
    }
}

async fn raw_handshake(
    tx: &mut lp_sync::testkit::LinkTx,
    rx: &mut lp_sync::testkit::LinkRx,
    me: DeviceId,
) {
    let send = |m: Message| m.encode(1).unwrap();
    tx.send(send(Message::Hello(Hello {
        proto_min: 1,
        proto_max: 1,
        device: me,
        capabilities: vec![],
    })))
    .await
    .unwrap();
    tx.send(send(Message::Members { entries: vec![] }))
        .await
        .unwrap();
    tx.send(send(Message::GroupConfig { blob: None }))
        .await
        .unwrap();
    tx.send(send(Message::SyncState { need_full: false }))
        .await
        .unwrap();
    loop {
        if let Message::SyncState { .. } = recv_msg(rx).await {
            return;
        }
    }
}

// Case: a raw peer sends a favorite whose version vector does not cover its dots.
// Expected: A's session ends Err(Protocol(_)) and the favorite is not stored.
#[tokio::test(start_paused = true)]
async fn invalid_record_is_a_protocol_error() {
    let a = Node::new(1);
    let peer = Node::new(2);
    let ((atx, arx), (mut ptx, mut prx)) = link();
    let h = tokio::spawn(run_session(
        atx,
        arx,
        a.ctx(
            &peer,
            test_config(SessionMode::Persistent),
            CancelToken::new(),
        ),
    ));
    raw_handshake(&mut ptx, &mut prx, peer.dev).await;
    let id = peer.store.create_text("t", "b");
    let mut f = peer.store.favorite(&id).unwrap();
    f.vv = lp_model::VersionVector::new(); // dots not covered by the vector
    ptx.send(
        Message::Records {
            records: vec![SyncRecord::Favorite(f)],
            last_seq: 1,
            more: false,
        }
        .encode(1)
        .unwrap(),
    )
    .await
    .unwrap();
    let r = h.await.unwrap();
    assert!(matches!(r, Err(CoreError::Protocol(_))), "{r:?}");
    assert!(a.store.favorite(&id).is_none());
}

// Case: a raw peer sends one favorite with last_seq 7, then Bye.
// Expected: A replies Ack{seq: 7}; A's session ends PeerBye and the favorite is stored.
#[tokio::test(start_paused = true)]
async fn raw_peer_records_are_acked_then_bye_ends() {
    let a = Node::new(1);
    let peer = Node::new(2);
    let ((atx, arx), (mut ptx, mut prx)) = link();
    let h = tokio::spawn(run_session(
        atx,
        arx,
        a.ctx(
            &peer,
            test_config(SessionMode::Persistent),
            CancelToken::new(),
        ),
    ));
    raw_handshake(&mut ptx, &mut prx, peer.dev).await;
    let id = peer.store.create_text("hello", "world");
    let f = peer.store.favorite(&id).unwrap();
    ptx.send(
        Message::Records {
            records: vec![SyncRecord::Favorite(f)],
            last_seq: 7,
            more: false,
        }
        .encode(1)
        .unwrap(),
    )
    .await
    .unwrap();
    loop {
        if let Message::Ack { seq } = recv_msg(&mut prx).await {
            assert_eq!(seq, 7);
            break;
        }
    }
    ptx.send(Message::Bye.encode(1).unwrap()).await.unwrap();
    let o = h.await.unwrap().unwrap();
    assert_eq!(o.reason, EndReason::PeerBye);
    assert!(a.store.favorite(&id).is_some());
}

// Case: persistent session against a peer that never sends anything.
// Expected: run_session returns Err(Timeout).
#[tokio::test(start_paused = true)]
async fn silent_peer_times_out() {
    let a = Node::new(1);
    let peer = Node::new(2);
    let ((atx, arx), (_ptx, _prx), _cut) = link_with(LinkOptions::default());
    let r = run_session(
        atx,
        arx,
        a.ctx(
            &peer,
            test_config(SessionMode::Persistent),
            CancelToken::new(),
        ),
    )
    .await;
    assert!(matches!(r, Err(CoreError::Timeout)));
}

// TC42: two libraries that hold the same items merge without loss and list duplicates.
// Case: A and B hold the same file (different names/titles) and near-identical texts, A one extra text; first sync.
// Expected: 5 live records on both (nothing merged), libraries equal; find_duplicates gives the same 2 groups on both.
#[tokio::test(start_paused = true)]
async fn first_merge_keeps_everything_and_lists_duplicates() {
    let a = Node::new(1);
    let b = Node::new(2);
    let file = bytes(5, 10_000);
    let fa = a.assets.add_file(file.clone(), "report.pdf");
    let fb = b.assets.add_file(file, "report (1).pdf");
    a.store.create_file("report", fa);
    b.store.create_file("Report", fb);
    a.store.create_text("addr", "1 Infinite Loop");
    b.store.create_text("address", "1  infinite loop ");
    a.store.create_text("only a", "x");
    sync(&a, &b).await;
    assert_eq!(a.live_records().len(), 5, "nothing merged automatically");
    assert_eq!(a.live_records(), b.live_records());
    let ga = lp_sync::find_duplicates(&a.store.favorites());
    let gb = lp_sync::find_duplicates(&b.store.favorites());
    assert_eq!(ga.len(), 2);
    assert_eq!(ga, gb);
}

// TC16, TC43 (integration): a stale member that *edited* a favorite whose tombstone the others
// already collected does not bring it back: the collector keeps a purged tombstone instead.
// Case: C goes stale; A deletes+purges and collects the tombstone; C edits that favorite's title, syncs twice.
// Expected: A collects 1 tombstone and was_collected is true; afterwards the favorite is not live on A
// nor on C; libraries equal.
#[tokio::test(start_paused = true)]
async fn stale_member_edit_of_collected_favorite_is_not_resurrected() {
    let a = Node::new(1);
    let c = Node::new(3);
    let gone = a.store.create_text("will be deleted", "x");
    sync(&a, &c).await;
    let later = STALE_MEMBER_MS + 24 * 3600 * 1000;
    for n in [&a, &c] {
        n.store.advance_wall_ms(later);
    }
    a.store.delete(&gone).unwrap();
    a.store.purge(&gone).unwrap();
    // C edits the favorite while away (its change is unacked, so it is sent normally).
    c.store.set_title(&gone, "edited while away").unwrap();
    let now = a.store.now_hlc();
    let cursors = vec![a.store.peer_cursor(&c.dev).unwrap()];
    let safe = safe_tombstone_seq(&cursors, now, a.store.current_seq().unwrap());
    assert_eq!(a.store.collect_tombstones(safe), 1);
    assert!(a.store.was_collected(&gone).unwrap());

    sync(&c, &a).await;
    sync(&c, &a).await;
    assert!(
        !a.store.favorite(&gone).is_some_and(|f| !f.purged),
        "not resurrected on A"
    );
    assert!(
        !c.store.favorite(&gone).is_some_and(|f| !f.purged),
        "purged on C as well"
    );
    assert_eq!(a.live_records(), c.live_records());
}

// A local membership change is pushed into a running session; a removed peer is told at once.
// Case: running persistent session; A adds a Remove(B) entry and notifies membership_changed.
// Expected: A's session ends Err(NotMember); B's ends RemovedFromGroup and emits RemovedFromGroup.
#[tokio::test(start_paused = true)]
async fn membership_push_tells_removed_peer() {
    let a = Node::new(1);
    let b = Node::new(2);
    for n in [&a, &b] {
        n.store.add_member_entry(add(1, a.dev));
        n.store.add_member_entry(add(2, b.dev));
    }
    let ((atx, arx), (btx, brx)) = link();
    let ca = a.ctx(&b, test_config(SessionMode::Persistent), CancelToken::new());
    let control = ca.control.clone();
    let cb = b.ctx(&a, test_config(SessionMode::Persistent), CancelToken::new());
    let ha = tokio::spawn(run_session(atx, arx, ca));
    let hb = tokio::spawn(run_session(btx, brx, cb));
    tokio::time::sleep(Duration::from_secs(2)).await;
    a.store
        .add_member_entry(entry(3, MemberOp::Remove { device: b.dev }, a.dev));
    control.membership_changed.notify_one();
    let ra = ha.await.unwrap();
    let rb = hb.await.unwrap().unwrap();
    assert!(matches!(ra, Err(CoreError::NotMember)));
    assert_eq!(rb.reason, EndReason::RemovedFromGroup);
    assert!(b.sink.events().contains(&CoreEvent::RemovedFromGroup));
}

// Wind-down: a persistent session finishes what is in flight and ends once both are idle.
// Case: persistent session; A creates a favorite then signals wind_down.
// Expected: A ends Idle, B ends PeerBye, and B has the pending favorite.
#[tokio::test(start_paused = true)]
async fn wind_down_ends_persistent_session_when_idle() {
    let a = Node::new(1);
    let b = Node::new(2);
    let ((atx, arx), (btx, brx)) = link();
    let ca = a.ctx(&b, test_config(SessionMode::Persistent), CancelToken::new());
    let control = ca.control.clone();
    let cb = b.ctx(&a, test_config(SessionMode::Persistent), CancelToken::new());
    let ha = tokio::spawn(run_session(atx, arx, ca));
    let hb = tokio::spawn(run_session(btx, brx, cb));
    tokio::time::sleep(Duration::from_secs(1)).await;
    let id = a.store.create_text("last note", "before background");
    control.wind_down.notify_one();
    let oa = ha.await.unwrap().unwrap();
    let ob = hb.await.unwrap().unwrap();
    assert_eq!(oa.reason, EndReason::Idle);
    assert_eq!(ob.reason, EndReason::PeerBye);
    assert!(
        b.store.favorite(&id).is_some(),
        "the pending change was delivered first"
    );
}
