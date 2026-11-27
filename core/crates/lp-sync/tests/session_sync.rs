//! Whole-session scenarios (`docs/protocol-sync.md` §2.3, §2.4, §2.6): empty libraries,
//! batch boundaries, frame-size splitting, cursors behind / ahead / reset, full
//! reconciliation, and a link cut after every possible frame.
#![cfg(feature = "testkit")]

mod common;

use common::*;
use lp_model::{
    CoreError, CoreEvent, DeviceId, Hlc, PeerCursor, RecordId, RecordKind, SyncRecord, SyncStore,
    STALE_MEMBER_MS,
};
use lp_sync::testkit::LinkOptions;
use lp_sync::{
    run_session, safe_tombstone_seq, CancelToken, EndReason, Message, SessionConfig, SessionMode,
    SessionOutcome,
};
use std::time::Duration;

const PEER: u8 = 2;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn until_idle() -> SessionConfig {
    test_config(SessionMode::UntilIdle)
}
fn persistent() -> SessionConfig {
    test_config(SessionMode::Persistent)
}
fn cursor(acked: u64, full: bool) -> PeerCursor {
    PeerCursor {
        sent_acked_seq: acked,
        last_seen: Hlc::ZERO,
        needs_full_reconcile: full,
    }
}

// =====================================================================================
// empty libraries
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn two_empty_libraries() {
    // Case: neither device holds anything; one UntilIdle session.
    // Expected: both end without error at version 2 with nothing sent, received or changed,
    //           no full reconciliation; each side stored a cursor (acked 0, peer seen) and
    //           emitted exactly one event, DeliveryChanged for the other device.
    let a = Node::new(1);
    let b = Node::new(2);
    let (oa, ob) = sync(&a, &b).await;
    for (label, o) in [("a", &oa), ("b", &ob)] {
        assert!(
            matches!(o.reason, EndReason::Idle | EndReason::PeerBye),
            "{label}: {:?}",
            o.reason
        );
        assert_eq!(o.version, 2, "{label}");
        assert_eq!(
            (o.records_sent, o.records_received, o.records_changed),
            (0, 0, 0),
            "{label}"
        );
        assert!(!o.full_reconcile, "{label}");
        assert_eq!(o.purged_by_reconcile, 0, "{label}");
        assert!(o.assets_received.is_empty() && o.assets_sent.is_empty(), "{label}");
    }
    assert!(oa.reason == EndReason::Idle || ob.reason == EndReason::Idle);
    for (n, peer) in [(&a, b.dev), (&b, a.dev)] {
        let cur = n.store.peer_cursor(&peer).unwrap();
        assert_eq!(cur.sent_acked_seq, 0);
        assert_ne!(cur.last_seen, Hlc::ZERO);
        assert!(!cur.needs_full_reconcile);
        assert_eq!(n.sink.events(), vec![CoreEvent::DeliveryChanged { peer }]);
        assert!(n.store.all_records().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn one_empty_library_in_either_role() {
    for full_side_starts in [true, false] {
        // Case: one device holds 3 favorites and 1 collection, the other is empty; the
        //       session is started with either device as the first argument.
        // Expected: the empty device ends with the same 4 records; the full one sent 4 and
        //           received 0; the empty one received 4, changed 4 and sent 0; three
        //           ItemArrived events on the empty device, none on the full one.
        let full = Node::new(1);
        let empty = Node::new(2);
        for i in 0..3 {
            full.store.create_text(&format!("n{i}"), "x");
        }
        full.store.create_collection("Work", None);
        let (of, oe) = if full_side_starts {
            sync(&full, &empty).await
        } else {
            let (oe, of) = sync(&empty, &full).await;
            (of, oe)
        };
        assert_eq!((of.records_sent, of.records_received), (4, 0));
        assert_eq!(
            (oe.records_sent, oe.records_received, oe.records_changed),
            (0, 4, 4)
        );
        assert_eq!(full.store.all_records(), empty.store.all_records());
        assert_eq!(empty.store.all_records().len(), 4);
        let arrived =
            |n: &Node| count_events(n, |e| matches!(e, CoreEvent::ItemArrived { .. }));
        assert_eq!((arrived(&empty), arrived(&full)), (3, 0));
        assert_eq!(full.store.peer_cursor(&empty.dev).unwrap().sent_acked_seq, 4);
        assert_eq!(empty.store.peer_cursor(&full.dev).unwrap().sent_acked_seq, 4);
    }
}

// =====================================================================================
// batches
// =====================================================================================

/// Run a session of a device holding `n` text favorites against a hand-driven peer that acks
/// every batch. Returns (record count, last_seq, more) per `records` frame, and the result.
async fn batches_of(
    n: usize,
    body: &str,
    cfg: SessionConfig,
) -> (Vec<(usize, u64, bool)>, lp_model::Result<SessionOutcome>) {
    let a = Node::new(1);
    for i in 0..n {
        a.store.create_text(&format!("n{i}"), body);
    }
    let mut d = drive(&a, PEER, cfg);
    d.peer.handshake(false).await;
    let mut out = Vec::new();
    while let Some(m) = d.peer.recv().await {
        if let Message::Records {
            records,
            last_seq,
            more,
        } = m
        {
            out.push((records.len(), last_seq, more));
            d.peer.send_lossy(Message::Ack { seq: last_seq }).await;
            if !more {
                d.peer.send_lossy(Message::Bye).await;
            }
        }
    }
    (out, d.session.await.unwrap())
}

// Case: a table of (records held, batch_size, max_inflight) from 0 records up to 450, incl. 0/0 settings.
// Expected: the Records frames sent are exactly the listed (count, last_seq, more) rows; each run
// reports records_sent == records held and ends with EndReason::PeerBye.
#[tokio::test(start_paused = true)]
async fn batch_boundaries() {
    // (records held, batch_size, max_inflight, expected frames as (count, last_seq, more))
    type Row = (usize, usize, usize, Vec<(usize, u64, bool)>);
    let rows: Vec<Row> = vec![
        // Case: nothing to send.
        // Expected: one empty batch (the peer learns it is caught up).
        (0, 3, 4, vec![(0, 0, false)]),
        // Case: fewer records than a batch.
        (1, 3, 4, vec![(1, 1, false)]),
        (2, 3, 4, vec![(2, 2, false)]),
        // Case: exactly one batch.
        // Expected: one frame, more = false (no empty trailer).
        (3, 3, 4, vec![(3, 3, false)]),
        // Case: one more than a batch.
        (4, 3, 4, vec![(3, 3, true), (1, 4, false)]),
        // Case: exactly two batches.
        (6, 3, 4, vec![(3, 3, true), (3, 6, false)]),
        // Case: two batches and one.
        (7, 3, 4, vec![(3, 3, true), (3, 6, true), (1, 7, false)]),
        // Case: more batches than may be in flight (the rest follows the acks).
        (
            7,
            1,
            2,
            vec![
                (1, 1, true),
                (1, 2, true),
                (1, 3, true),
                (1, 4, true),
                (1, 5, true),
                (1, 6, true),
                (1, 7, false),
            ],
        ),
        // Case: batch_size 0 and max_inflight 0 are treated as 1.
        (2, 0, 0, vec![(1, 1, true), (1, 2, false)]),
        // Case: the default batch size (200) with 450 records.
        (450, 200, 4, vec![(200, 200, true), (200, 400, true), (50, 450, false)]),
    ];
    for (n, batch_size, max_inflight, expected) in rows {
        let cfg = SessionConfig {
            batch_size,
            max_inflight_batches: max_inflight,
            ..persistent()
        };
        let (frames, result) = batches_of(n, "x", cfg).await;
        let label = format!("{n} records, batch {batch_size}, inflight {max_inflight}");
        assert_eq!(frames, expected, "{label}");
        let out = result.unwrap();
        assert_eq!(out.records_sent, n as u64, "{label}");
        assert_eq!(out.reason, EndReason::PeerBye, "{label}");
    }
}

// Case: send 3, 4 and 7 records of 600 kB each (a 2 MiB frame holds 3).
// Expected: frames (3,3,false); (2,2,true),(2,4,false); (3,3,true),(2,5,true),(2,7,false);
// records_sent equals the record count each time.
#[tokio::test(start_paused = true)]
async fn batch_that_does_not_fit_in_a_frame_is_halved() {
    let body = "x".repeat(600_000);
    // (records of 600 kB each, expected frames)
    type Frames = Vec<(usize, u64, bool)>;
    let rows: Vec<(usize, Frames)> = vec![
        // Case: 3 records = 1.8 MB.
        // Expected: fits in one 2 MiB frame.
        (3, vec![(3, 3, false)]),
        // Case: 4 records = 2.4 MB.
        // Expected: halved to 2, then the remaining 2.
        (4, vec![(2, 2, true), (2, 4, false)]),
        // Case: 7 records = 4.2 MB.
        // Expected: 7 → 3; then 4 → 2; then 2.
        (7, vec![(3, 3, true), (2, 5, true), (2, 7, false)]),
    ];
    for (n, expected) in rows {
        let (frames, result) = batches_of(n, &body, persistent()).await;
        assert_eq!(frames, expected, "{n} records");
        assert_eq!(result.unwrap().records_sent, n as u64, "{n} records");
    }
}

#[tokio::test(start_paused = true)]
async fn record_larger_than_a_frame_stops_the_session_after_the_ones_before_it() {
    // Case: three favorites in change-log order: small, small, and one with a 2.2 MB body
    //       (larger than a 2 MiB frame; documented limit, docs/agents/core-sync.md §5).
    // Expected: the two small ones are delivered in single-record batches; then the session
    //           fails with Invalid("a record is larger than the maximum frame size"); the
    //           cursor has moved past the small ones only.
    let a = Node::new(1);
    a.store.create_text("small 1", "x");
    a.store.create_text("small 2", "y");
    a.store.create_text("huge", &"z".repeat(2_200_000));
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    let mut frames = Vec::new();
    while let Some(m) = d.peer.recv().await {
        if let Message::Records {
            records,
            last_seq,
            more,
        } = m
        {
            frames.push((records.len(), last_seq, more));
            d.peer.send_lossy(Message::Ack { seq: last_seq }).await;
        }
    }
    assert_eq!(frames, vec![(1, 1, true), (1, 2, true)]);
    assert_eq!(
        d.session.await.unwrap(),
        Err(CoreError::Invalid(
            "a record is larger than the maximum frame size".into()
        ))
    );
    assert!(a.store.peer_cursor(&dev(PEER)).unwrap().sent_acked_seq <= 2);
}

#[tokio::test(start_paused = true)]
async fn a_thousand_records_each_way() {
    // Case: 1,000 favorites on each device, default batch size 200.
    // Expected: both end with 2,000 identical records; each side sent 1,000 of its own and
    //           received 1,000; both cursors are at the sender's change-log end (1,000 own
    //           changes + 1,000 merged = seq 2,000).
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..1_000 {
        a.store.create_text(&format!("a{i}"), "x");
        b.store.create_text(&format!("b{i}"), "y");
    }
    let (oa, ob) = sync(&a, &b).await;
    assert_eq!(a.store.all_records().len(), 2_000);
    assert_eq!(a.store.all_records(), b.store.all_records());
    assert_eq!((oa.records_sent, oa.records_received, oa.records_changed), (1_000, 1_000, 1_000));
    assert_eq!((ob.records_sent, ob.records_received, ob.records_changed), (1_000, 1_000, 1_000));
    assert_eq!(a.store.peer_cursor(&b.dev).unwrap().sent_acked_seq, 2_000);
    assert_eq!(b.store.peer_cursor(&a.dev).unwrap().sent_acked_seq, 2_000);
}

// =====================================================================================
// cursors
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn cursor_reset_resends_everything_and_changes_nothing() {
    // Case: A and B are in sync (5 favorites). A's cursor for B is lost and comes back as the
    //       default (0, never seen, no flag).
    // Expected: A sends all 5 again; B receives 5 and changes 0; records stay identical; A's
    //           cursor is back at 5.
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..5 {
        a.store.create_text(&format!("n{i}"), "x");
    }
    sync(&a, &b).await;
    let before = b.store.all_records();
    a.store.set_peer_cursor(&b.dev, &PeerCursor::default()).unwrap();
    let (oa, ob) = sync(&a, &b).await;
    assert_eq!(oa.records_sent, 5);
    assert_eq!((ob.records_received, ob.records_changed), (5, 0));
    assert_eq!(b.store.all_records(), before);
    assert_eq!(a.store.peer_cursor(&b.dev).unwrap().sent_acked_seq, 5);
    assert_eq!(
        count_events(&b, |e| matches!(e, CoreEvent::ItemArrived { .. })),
        5,
        "only the first session announced arrivals"
    );
}

#[tokio::test(start_paused = true)]
async fn cursor_behind_resends_only_what_follows_it() {
    // Case: A holds 6 favorites, all delivered to B; A's cursor for B is set back to 4.
    // Expected: A sends exactly the 2 records after seq 4; B changes nothing.
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..6 {
        a.store.create_text(&format!("n{i}"), "x");
    }
    sync(&a, &b).await;
    a.store.set_peer_cursor(&b.dev, &cursor(4, false)).unwrap();
    let (oa, ob) = sync(&a, &b).await;
    assert_eq!(oa.records_sent, 2);
    assert_eq!((ob.records_received, ob.records_changed), (2, 0));
    assert_eq!(a.store.peer_cursor(&b.dev).unwrap().sent_acked_seq, 6);
}

#[tokio::test(start_paused = true)]
async fn cursor_ahead_sends_nothing_until_a_full_reconciliation_is_flagged() {
    // Case: A holds 3 favorites B never received, but A's cursor for B says seq 100 (ahead of
    //       A's own change log, e.g. after a damaged store), without the reconcile flag.
    // Expected (characterization): nothing is sent; B stays empty. Whoever detects a damaged
    //           cursor must set needs_full_reconcile.
    let a = Node::new(1);
    let b = Node::new(2);
    let ids: Vec<RecordId> = (0..3).map(|i| a.store.create_text(&format!("n{i}"), "x")).collect();
    a.store.set_peer_cursor(&b.dev, &cursor(100, false)).unwrap();
    let (oa, _) = sync(&a, &b).await;
    assert_eq!(oa.records_sent, 0);
    assert!(b.store.all_records().is_empty());

    // Case: the cursor is reset (0) and flagged for a full reconciliation.
    // Expected: B gets all 3 favorites, live; nothing is purged; the flag is cleared.
    a.store.set_peer_cursor(&b.dev, &cursor(0, true)).unwrap();
    let (oa, ob) = sync(&a, &b).await;
    assert!(oa.full_reconcile && ob.full_reconcile);
    assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0));
    for id in &ids {
        assert!(b.store.favorite(id).unwrap().is_live());
        assert!(a.store.favorite(id).unwrap().is_live());
    }
    assert!(!a.store.peer_cursor(&b.dev).unwrap().needs_full_reconcile);
}

// =====================================================================================
// full reconciliation between two devices
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn full_reconciliation_of_two_empty_libraries() {
    // Case: both devices are empty and both cursors are flagged.
    // Expected: both outcomes report a full reconciliation, nothing purged, flags cleared.
    let a = Node::new(1);
    let b = Node::new(2);
    a.store.set_peer_cursor(&b.dev, &cursor(0, true)).unwrap();
    b.store.set_peer_cursor(&a.dev, &cursor(0, true)).unwrap();
    let (oa, ob) = sync(&a, &b).await;
    assert!(oa.full_reconcile && ob.full_reconcile);
    assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0));
    assert!(!a.store.peer_cursor(&b.dev).unwrap().needs_full_reconcile);
    assert!(!b.store.peer_cursor(&a.dev).unwrap().needs_full_reconcile);
}

#[tokio::test(start_paused = true)]
async fn one_sided_flag_makes_both_sides_reconcile() {
    // Case: A and B are in sync (4 favorites); then A creates 2 and B creates 1 offline, and
    //       only A's cursor is flagged (its cursor row was lost: acked 0, flag set).
    // Expected: both outcomes say full_reconcile; both end with the same 7 live favorites;
    //           nothing purged; A's flag is cleared and B's cursor never had it.
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..4 {
        a.store.create_text(&format!("n{i}"), "x");
    }
    sync(&a, &b).await;
    a.store.create_text("a new 1", "x");
    a.store.create_text("a new 2", "x");
    b.store.create_text("b new", "y");
    a.store.set_peer_cursor(&b.dev, &cursor(0, true)).unwrap();
    let (oa, ob) = sync(&a, &b).await;
    assert!(oa.full_reconcile && ob.full_reconcile);
    assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0));
    assert_eq!(a.store.all_records(), b.store.all_records());
    assert_eq!(a.store.favorites().iter().filter(|f| f.is_live()).count(), 7);
    assert!(!a.store.peer_cursor(&b.dev).unwrap().needs_full_reconcile);
    assert!(!b.store.peer_cursor(&a.dev).unwrap().needs_full_reconcile);
    // Case: the next session.
    // Expected: no full reconciliation and nothing to change.
    let (oa, ob) = sync(&a, &b).await;
    assert!(!oa.full_reconcile && !ob.full_reconcile);
    assert_eq!(oa.records_changed + ob.records_changed, 0);
}

#[tokio::test(start_paused = true)]
async fn deleted_and_trashed_favorites_survive_reconciliation_as_they_are() {
    // Case: A and B are in sync. A deletes X (trash) and purges Y; B edits Z. Both cursors are
    //       reset and flagged (lost cursors).
    // Expected: after one session both hold X in trash, Y purged, Z with B's edit; nothing is
    //           counted as purged_by_reconcile (tombstones are in the index like any record).
    let a = Node::new(1);
    let b = Node::new(2);
    let x = a.store.create_text("x", "x");
    let y = a.store.create_text("y", "y");
    let z = a.store.create_text("z", "z");
    sync(&a, &b).await;
    a.store.delete(&x).unwrap();
    a.store.delete(&y).unwrap();
    a.store.purge(&y).unwrap();
    b.store.set_title(&z, "z edited").unwrap();
    a.store.set_peer_cursor(&b.dev, &cursor(0, true)).unwrap();
    b.store.set_peer_cursor(&a.dev, &cursor(0, true)).unwrap();
    let (oa, ob) = sync(&a, &b).await;
    assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0));
    for n in [&a, &b] {
        assert!(n.store.favorite(&x).unwrap().in_trash());
        assert!(n.store.favorite(&y).unwrap().purged);
        assert_eq!(n.store.favorite(&z).unwrap().title.value, "z edited");
    }
    assert_eq!(a.store.all_records(), b.store.all_records());
}

#[tokio::test(start_paused = true)]
async fn peer_that_lost_acknowledged_favorites_makes_them_tombstones() {
    // Case: (documented gap, docs/agents/core-sync.md §5 "restored from an old backup with the
    //       same device id"): A delivered 3 favorites and 1 collection to B and B acked them.
    //       B is then replaced by an EMPTY store with the same device id, and a full
    //       reconciliation runs.
    // Expected: (characterization of the documented behaviour) A cannot tell "B lost them"
    //           from "B collected their tombstones", so A turns the 3 favorites into purged
    //           tombstones (purged_by_reconcile = 3); the collection survives and reaches the
    //           new B. A restore must therefore use a new device id.
    let a = Node::new(1);
    let b = Node::new(2);
    let favs: Vec<RecordId> = (0..3).map(|i| a.store.create_text(&format!("n{i}"), "x")).collect();
    let col = a.store.create_collection("Work", None);
    sync(&a, &b).await;
    let b_restored = Node::new(2);
    let mut flagged = a.store.peer_cursor(&b.dev).unwrap();
    flagged.needs_full_reconcile = true;
    a.store.set_peer_cursor(&b.dev, &flagged).unwrap();
    let (oa, _) = sync(&a, &b_restored).await;
    assert_eq!(oa.purged_by_reconcile, 3);
    for id in &favs {
        assert!(a.store.favorite(id).unwrap().purged);
    }
    assert!(a.store.collection(&col).is_some());
    assert_eq!(
        b_restored.store.collection(&col).map(|c| c.name.value),
        Some("Work".to_string())
    );
}

#[tokio::test(start_paused = true)]
async fn collected_tombstone_meeting_a_remote_tombstone_stores_nothing() {
    // Case: A purged favorite G and collected the tombstone after B acked it. B still holds
    //       the purged tombstone and (cursor reset) sends it again.
    // Expected: A stores nothing for G (it stays collected); B keeps its tombstone; no
    //           records change on A.
    let a = Node::new(1);
    let b = Node::new(2);
    let g = a.store.create_text("gone", "x");
    sync(&a, &b).await;
    a.store.delete(&g).unwrap();
    a.store.purge(&g).unwrap();
    sync(&a, &b).await;
    let cursors = vec![a.store.peer_cursor(&b.dev).unwrap()];
    let safe = safe_tombstone_seq(&cursors, a.store.now_hlc(), a.store.current_seq().unwrap());
    assert_eq!(a.store.collect_tombstones(safe), 1);
    assert!(a.store.was_collected(&g).unwrap());
    b.store.set_peer_cursor(&a.dev, &PeerCursor::default()).unwrap();
    let (oa, ob) = sync(&a, &b).await;
    assert_eq!(ob.records_sent, 1);
    assert_eq!((oa.records_received, oa.records_changed), (1, 0));
    assert!(a.store.favorite(&g).is_none());
    assert!(a.store.was_collected(&g).unwrap());
    assert!(b.store.favorite(&g).unwrap().purged);
}

#[tokio::test(start_paused = true)]
async fn index_is_split_every_8192_entries() {
    // Case: a device holds exactly 8,192 favorites (all acked by the peer); the peer asks for
    //       the index.
    // Expected: one index frame with 8,192 entries and more = false.
    let a = Node::new(1);
    for i in 0..8_192 {
        a.store.create_text(&format!("n{i}"), "x");
    }
    a.store
        .set_peer_cursor(&dev(PEER), &cursor(a.store.current_seq().unwrap(), false))
        .unwrap();
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let read_index = |msgs: Vec<Message>| -> Vec<(usize, bool)> {
        msgs.into_iter()
            .filter_map(|m| match m {
                Message::Index { entries, more } => Some((entries.len(), more)),
                _ => None,
            })
            .collect()
    };
    d.peer.send(Message::IndexRequest).await;
    assert_eq!(read_index(d.peer.until_quiet().await), vec![(8_192, false)]);

    // Case: 8 more favorites (8,200 in all); the peer asks again.
    // Expected: two frames: 8,192 entries with more = true, then 8 with more = false.
    for i in 0..8 {
        a.store.create_text(&format!("extra{i}"), "x");
    }
    d.peer.send(Message::IndexRequest).await;
    assert_eq!(
        read_index(d.peer.until_quiet().await),
        vec![(8_192, true), (8, false)]
    );
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
}

// =====================================================================================
// a link cut after every frame
// =====================================================================================

fn seeded_pair() -> (Node, Node) {
    let a = Node::new(1);
    let b = Node::new(2);
    for i in 0..12 {
        a.store.create_text(&format!("a{i}"), "from a");
    }
    a.store.create_collection("A's", None);
    for i in 0..5 {
        b.store.create_text(&format!("b{i}"), "from b");
    }
    (a, b)
}

fn small_batches() -> SessionConfig {
    SessionConfig {
        batch_size: 4,
        max_inflight_batches: 2,
        ..until_idle()
    }
}

#[tokio::test(start_paused = true)]
async fn link_cut_after_every_frame_of_a_record_sync_resumes_cleanly() {
    // The uncut session, to learn how many frames it takes.
    let (a, b) = seeded_pair();
    let (ra, rb, cut) = sync_with(&a, &b, small_batches(), small_batches(), LinkOptions::default()).await;
    ra.unwrap();
    rb.unwrap();
    let total = cut.frames();
    assert!(total > 20, "enough frames to make the matrix meaningful: {total}");
    let expected = a.store.all_records();
    assert_eq!(expected.len(), 18);

    for budget in 0..=total {
        // Case: the same two libraries; the link dies after `budget` frames (0 = before the
        //       first hello), then a second, uncut session runs.
        // Expected: the cut session never returns an error on either side (ChannelClosed, or
        //           a normal end if only the final bye was lost); nothing is stored twice or
        //           lost: after the second session both hold exactly the 18 records of the
        //           uncut run, cursors point at the end of each change log.
        let (a, b) = seeded_pair();
        let opts = LinkOptions {
            frame_budget: Some(budget),
            ..LinkOptions::default()
        };
        let (ra, rb, _) = sync_with(&a, &b, small_batches(), small_batches(), opts).await;
        for (side, r) in [("a", ra), ("b", rb)] {
            let o = r.unwrap_or_else(|e| panic!("budget {budget}, side {side}: {e}"));
            if budget + 2 < total {
                assert_eq!(o.reason, EndReason::ChannelClosed, "budget {budget}, side {side}");
            }
        }
        assert!(a.store.all_records().len() <= 18 && b.store.all_records().len() <= 18);
        let (oa, ob) = sync(&a, &b).await;
        assert_eq!(a.store.all_records(), expected, "budget {budget}");
        assert_eq!(b.store.all_records(), expected, "budget {budget}");
        assert!(matches!(oa.reason, EndReason::Idle | EndReason::PeerBye), "budget {budget}");
        assert!(matches!(ob.reason, EndReason::Idle | EndReason::PeerBye), "budget {budget}");
        assert_eq!(
            a.store.peer_cursor(&b.dev).unwrap().sent_acked_seq,
            a.store.current_seq().unwrap(),
            "budget {budget}"
        );
        assert_eq!(
            b.store.peer_cursor(&a.dev).unwrap().sent_acked_seq,
            b.store.current_seq().unwrap(),
            "budget {budget}"
        );
        assert!(a.store.conflicts_list().is_empty() && b.store.conflicts_list().is_empty());
    }
}

/// Two devices in sync on 6 favorites, then 3 new on A and 2 new on B, one edit and one
/// delete on shared records, and both cursors lost (reset + flagged).
fn diverged_and_flagged() -> (Node, Node) {
    let a = Node::new(1);
    let b = Node::new(2);
    (a, b)
}

async fn prepare_diverged(a: &Node, b: &Node) {
    let shared: Vec<RecordId> = (0..6).map(|i| a.store.create_text(&format!("s{i}"), "x")).collect();
    sync(a, b).await;
    for i in 0..3 {
        a.store.create_text(&format!("a{i}"), "x");
    }
    for i in 0..2 {
        b.store.create_text(&format!("b{i}"), "y");
    }
    a.store.set_title(&shared[0], "edited on a").unwrap();
    b.store.delete(&shared[1]).unwrap();
    a.store.set_peer_cursor(&b.dev, &cursor(0, true)).unwrap();
    b.store.set_peer_cursor(&a.dev, &cursor(0, true)).unwrap();
}

#[tokio::test(start_paused = true)]
async fn link_cut_after_every_frame_of_a_full_reconciliation_resumes_cleanly() {
    let (a, b) = diverged_and_flagged();
    prepare_diverged(&a, &b).await;
    let (ra, rb, cut) = sync_with(&a, &b, small_batches(), small_batches(), LinkOptions::default()).await;
    assert!(ra.unwrap().full_reconcile && rb.unwrap().full_reconcile);
    let total = cut.frames();
    let expected = a.store.all_records();
    assert_eq!(expected.len(), 11);
    assert_eq!(b.store.all_records(), expected);

    for budget in 0..=total {
        // Case: the same diverged, flagged pair; the link dies after `budget` frames; then
        //       uncut sessions run until one of them is not a full reconciliation.
        // Expected: no error; while the reconciliation was not finished on a side its flag
        //           stays set (so the next session is a full one again); at the end both hold
        //           the 11 records of the uncut run, nothing was purged, both flags are clear.
        let (a, b) = diverged_and_flagged();
        prepare_diverged(&a, &b).await;
        let opts = LinkOptions {
            frame_budget: Some(budget),
            ..LinkOptions::default()
        };
        let (ra, rb, _) = sync_with(&a, &b, small_batches(), small_batches(), opts).await;
        let oa = ra.unwrap_or_else(|e| panic!("budget {budget}, a: {e}"));
        let ob = rb.unwrap_or_else(|e| panic!("budget {budget}, b: {e}"));
        assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0), "budget {budget}");
        let flag_a = a.store.peer_cursor(&b.dev).unwrap().needs_full_reconcile;
        let flag_b = b.store.peer_cursor(&a.dev).unwrap().needs_full_reconcile;
        if budget + 4 < total {
            assert!(flag_a && flag_b, "budget {budget}: cut before the end keeps the flags");
        }
        let (oa, ob) = sync(&a, &b).await;
        assert_eq!(oa.full_reconcile, flag_a || flag_b, "budget {budget}");
        assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0), "budget {budget}");
        assert_eq!(a.store.all_records(), expected, "budget {budget}");
        assert_eq!(b.store.all_records(), expected, "budget {budget}");
        assert!(!a.store.peer_cursor(&b.dev).unwrap().needs_full_reconcile, "budget {budget}");
        assert!(!b.store.peer_cursor(&a.dev).unwrap().needs_full_reconcile, "budget {budget}");
    }
}

// =====================================================================================
// several sessions at once
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn one_device_in_two_sessions_at_once() {
    // Case: A, B and C each hold 4 favorites of their own. A runs UntilIdle sessions with B
    //       and with C at the same time.
    // Expected: A ends with all 12. After a second concurrent round all three hold the same
    //           12 live favorites and nobody has a conflict.
    let a = Node::new(1);
    let b = Node::new(2);
    let c = Node::new(3);
    for i in 0..4 {
        a.store.create_text(&format!("a{i}"), "x");
        b.store.create_text(&format!("b{i}"), "y");
        c.store.create_text(&format!("c{i}"), "z");
    }
    for round in 0..2 {
        let (r1, r2) = tokio::join!(
            sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()),
            sync_with(&a, &c, until_idle(), until_idle(), LinkOptions::default()),
        );
        for r in [r1.0, r1.1, r2.0, r2.1] {
            r.unwrap();
        }
        if round == 0 {
            assert_eq!(a.store.all_records().len(), 12);
        }
    }
    assert_eq!(a.store.all_records().len(), 12);
    assert_eq!(a.store.all_records(), b.store.all_records());
    assert_eq!(a.store.all_records(), c.store.all_records());
    for n in [&a, &b, &c] {
        assert!(n.store.conflicts_list().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn change_is_relayed_through_a_chain_of_persistent_sessions() {
    // Case: persistent sessions A—B and B—C (A and C never talk). A creates a favorite.
    // Expected: it reaches C through B after two batch delays (2 × 300 ms) and within 2 s;
    //           C gets an ItemArrived naming A as the origin; an edit on C travels back to A.
    let a = Node::new(1);
    let b = Node::new(2);
    let c = Node::new(3);
    let cancel = CancelToken::new();
    let mut handles = Vec::new();
    for (x, y) in [(&a, &b), (&b, &c)] {
        let ((xtx, xrx), (ytx, yrx), _) = lp_sync::testkit::link_with(LinkOptions::default());
        handles.push(tokio::spawn(run_session(xtx, xrx, x.ctx(y, persistent(), cancel.clone()))));
        handles.push(tokio::spawn(run_session(ytx, yrx, y.ctx(x, persistent(), cancel.clone()))));
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let start = tokio::time::Instant::now();
    let id = a.store.create_text("hop", "v1");
    while c.store.favorite(&id).is_none() {
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(start.elapsed() < Duration::from_secs(2), "not relayed within 2 s");
    }
    assert!(start.elapsed() >= Duration::from_millis(600), "{:?}", start.elapsed());
    assert!(c.sink.events().contains(&CoreEvent::ItemArrived {
        id,
        title: "hop".into(),
        from: a.dev
    }));
    c.store.set_body(&id, "v2 from c").unwrap();
    let start = tokio::time::Instant::now();
    while a.store.favorite(&id).unwrap().body.value.as_deref() != Some("v2 from c") {
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert!(start.elapsed() < Duration::from_secs(2), "edit not relayed back within 2 s");
    }
    cancel.cancel();
    for h in handles {
        h.await.unwrap().unwrap();
    }
    assert_eq!(a.store.all_records(), c.store.all_records());
}

#[tokio::test(start_paused = true)]
async fn stale_member_boundary_between_two_devices() {
    for (label, away, expect_full) in [
        ("90 days minus 1 s", STALE_MEMBER_MS - 1_000, false),
        ("91 days", STALE_MEMBER_MS + 24 * 3600 * 1000, true),
    ] {
        // Case: A and B synced, then both clocks move forward by `away` and they sync again.
        // Expected: a full reconciliation only when the peer was away for more than 90 days;
        //           either way nothing is purged and records stay identical.
        let a = Node::new(1);
        let b = Node::new(2);
        a.store.create_text("n", "x");
        sync(&a, &b).await;
        for n in [&a, &b] {
            n.store.advance_wall_ms(away);
        }
        b.store.create_text("later", "y");
        let (oa, ob) = sync(&a, &b).await;
        assert_eq!(oa.full_reconcile, expect_full, "{label}");
        assert_eq!(ob.full_reconcile, expect_full, "{label}");
        assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0), "{label}");
        assert_eq!(a.store.all_records(), b.store.all_records(), "{label}");
        assert_eq!(a.store.all_records().len(), 2, "{label}");
    }
}

#[tokio::test(start_paused = true)]
async fn unknown_kind_of_index_entry_is_ignored_by_kind_filtered_lookup() {
    // Case: a peer asks (record_request) for an existing favorite id but as a collection, and
    //       for an existing collection id as a favorite.
    // Expected: neither is returned (ids are looked up within their kind): an empty reply.
    let a = Node::new(1);
    let f = a.store.create_text("n", "x");
    let c = a.store.create_collection("Work", None);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    d.peer
        .send(Message::RecordRequest {
            ids: vec![(RecordKind::Collection, f), (RecordKind::Favorite, c)],
        })
        .await;
    let (reply, _) = d
        .peer
        .until(|m| matches!(m, Message::RecordReply { .. }).then(|| m.clone()))
        .await;
    assert_eq!(
        reply,
        Message::RecordReply {
            records: Vec::<SyncRecord>::new(),
            done: true
        }
    );
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
}
