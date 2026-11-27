//! Failure injection for sessions: a store, an asset store or a channel that fails at a
//! chosen point. A session must end with exactly that error (or, for a closed channel, end
//! quietly), never hang and never report success.
#![cfg(feature = "testkit")]

mod common;

use common::*;
use lp_model::{
    AssetHash, AssetPresence, AssetStore, ChangeBatch, CoreError, DeviceId, FavoriteKind,
    FavoriteRecord, FrameReceiver, FrameSender, Hlc, MemberEntry, MemberOp, MergeFn, PeerCursor,
    People, RecordId, RecordKind, Result, SyncRecord, SyncStore, VersionVector, WantedAsset,
};
use lp_sync::testkit::{hash_bytes, link_with, LinkOptions, MemAssets, MemStore};
use lp_sync::{
    run_session, CancelToken, EndReason, Message, SessionConfig, SessionCtx, SessionMode,
    SessionOutcome,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

const PEER: u8 = 2;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn persistent() -> SessionConfig {
    SessionConfig {
        chunk_bytes: 1_000,
        ..test_config(SessionMode::Persistent)
    }
}

// ---------- a store that fails one operation ----------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    MembershipLog,
    AppendMembers,
    PeerCursor,
    SetPeerCursor,
    ChangesSince,
    CurrentSeq,
    MergePut,
    RecordIndex,
    Get,
    FavoritesWithAsset,
}

/// Delegates to a [`MemStore`]; the armed operation fails with `Db("injected <Op>")`.
struct FailingStore {
    inner: Arc<MemStore>,
    fail: Op,
}

impl FailingStore {
    fn check(&self, op: Op) -> Result<()> {
        if self.fail == op {
            Err(CoreError::Db(format!("injected {op:?}")))
        } else {
            Ok(())
        }
    }
}

impl SyncStore for FailingStore {
    fn local_device(&self) -> DeviceId {
        self.inner.local_device()
    }
    fn current_seq(&self) -> Result<u64> {
        self.check(Op::CurrentSeq)?;
        self.inner.current_seq()
    }
    fn changes_since(&self, after_seq: u64, limit: usize) -> Result<ChangeBatch> {
        self.check(Op::ChangesSince)?;
        self.inner.changes_since(after_seq, limit)
    }
    fn get(&self, kind: RecordKind, id: &RecordId) -> Result<Option<SyncRecord>> {
        self.check(Op::Get)?;
        self.inner.get(kind, id)
    }
    fn merge_put(&self, kind: RecordKind, id: &RecordId, merge: &mut MergeFn<'_>) -> Result<bool> {
        self.check(Op::MergePut)?;
        self.inner.merge_put(kind, id, merge)
    }
    fn was_collected(&self, id: &RecordId) -> Result<bool> {
        self.inner.was_collected(id)
    }
    fn record_index(&self) -> Result<Vec<(RecordKind, RecordId, VersionVector)>> {
        self.check(Op::RecordIndex)?;
        self.inner.record_index()
    }
    fn favorites_with_asset(&self, hash: &AssetHash) -> Result<Option<Vec<FavoriteRecord>>> {
        self.check(Op::FavoritesWithAsset)?;
        self.inner.favorites_with_asset(hash)
    }
    fn peer_cursor(&self, peer: &DeviceId) -> Result<PeerCursor> {
        self.check(Op::PeerCursor)?;
        self.inner.peer_cursor(peer)
    }
    fn set_peer_cursor(&self, peer: &DeviceId, cursor: &PeerCursor) -> Result<()> {
        self.check(Op::SetPeerCursor)?;
        self.inner.set_peer_cursor(peer, cursor)
    }
    fn observe_hlc(&self, hlc: Hlc) {
        self.inner.observe_hlc(hlc)
    }
    fn now_hlc(&self) -> Hlc {
        self.inner.now_hlc()
    }
    fn membership_log(&self) -> Result<Vec<MemberEntry>> {
        self.check(Op::MembershipLog)?;
        self.inner.membership_log()
    }
    fn append_members(&self, entries: &[MemberEntry]) -> Result<()> {
        self.check(Op::AppendMembers)?;
        self.inner.append_members(entries)
    }
}

/// Start a session with a custom context against a hand-driven peer.
fn drive_ctx(ctx_of: impl FnOnce(SessionCtx) -> SessionCtx, node: &Node) -> Driven {
    let ((atx, arx), (ptx, prx), cut) = link_with(LinkOptions::default());
    let cancel = CancelToken::new();
    let ctx = ctx_of(node.ctx_for(dev(PEER), persistent(), cancel.clone()));
    let control = ctx.control.clone();
    let session = tokio::spawn(run_session(atx, arx, ctx));
    Driven {
        session,
        peer: RawPeer {
            dev: dev(PEER),
            tx: ptx,
            rx: prx,
            cut,
            version: 2,
        },
        cancel,
        control,
    }
}

#[tokio::test(start_paused = true)]
async fn store_error_at_each_operation_ends_the_session_with_that_error() {
    let ops = [
        Op::MembershipLog,
        Op::AppendMembers,
        Op::PeerCursor,
        Op::SetPeerCursor,
        Op::ChangesSince,
        Op::CurrentSeq,
        Op::MergePut,
        Op::RecordIndex,
        Op::Get,
        Op::FavoritesWithAsset,
    ];
    for op in ops {
        // Case: the store fails one operation with Db("injected <op>"); the peer sends a
        //       normal handshake followed by one of every kind of request (ack, a record, an
        //       index request, a record request, a file request).
        // Expected: the session ends with exactly that Db error (not a timeout, not Ok).
        let a = Node::new(1);
        let own = a.store.create_text("own", "x");
        let file = a.assets.add_file(bytes(1, 2_500), "f.bin");
        a.store.create_file("with file", file.clone());
        // Team view, so that serving a file consults the store.
        a.auth.set_people(People::new(
            BTreeMap::from([(dev(1), dev(1)), (dev(PEER), dev(1))]),
            BTreeMap::new(),
            dev(1),
        ));
        let store = a.store.clone();
        let mut d = drive_ctx(
            |mut ctx| {
                ctx.store = Arc::new(FailingStore {
                    inner: store,
                    fail: op,
                });
                ctx
            },
            &a,
        );
        let mut steps = d.peer.handshake_messages(false);
        steps[1] = Message::Members {
            entries: vec![member_entry(
                9,
                MemberOp::Rename {
                    device: dev(PEER),
                    name: "new name".into(),
                },
                dev(PEER),
            )],
        };
        let incoming = FavoriteRecord::new(
            RecordId([7; 16]),
            FavoriteKind::Text,
            dev(PEER),
            Hlc::new(1_000, 0),
            "theirs".into(),
            Some("y".into()),
            None,
            None,
        );
        // current_seq is read when the session is idle, which it only is if nothing has to
        // be relayed: for that row the peer's batch is empty.
        let batch = if op == Op::CurrentSeq {
            vec![]
        } else {
            vec![SyncRecord::Favorite(incoming)]
        };
        let script = vec![
            Message::Ack { seq: 99 },
            Message::Records {
                records: batch,
                last_seq: 1,
                more: false,
            },
            Message::IndexRequest,
            Message::RecordRequest {
                ids: vec![(RecordKind::Favorite, own)],
            },
            Message::AssetWant {
                hash: file.hash,
                offset: 0,
            },
        ];
        for m in steps.into_iter().chain(script) {
            d.peer.send_lossy(m).await;
        }
        let r = d.session.await.unwrap();
        assert_eq!(r, Err(CoreError::Db(format!("injected {op:?}"))), "{op:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn healthy_store_runs_the_same_script_to_the_end() {
    // Case: control for the test above: the same script with nothing failing; then bye.
    // Expected: Ok(PeerBye); the peer's favorite is stored; the file was served.
    let a = Node::new(1);
    let own = a.store.create_text("own", "x");
    let file = a.assets.add_file(bytes(1, 2_500), "f.bin");
    a.store.create_file("with file", file.clone());
    a.auth.set_people(People::new(
        BTreeMap::from([(dev(1), dev(1)), (dev(PEER), dev(1))]),
        BTreeMap::new(),
        dev(1),
    ));
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake(false).await;
    let incoming = FavoriteRecord::new(
        RecordId([7; 16]),
        FavoriteKind::Text,
        dev(PEER),
        Hlc::new(1_000, 0),
        "theirs".into(),
        Some("y".into()),
        None,
        None,
    );
    for m in [
        Message::Ack { seq: 99 },
        Message::Records {
            records: vec![SyncRecord::Favorite(incoming)],
            last_seq: 1,
            more: false,
        },
        Message::IndexRequest,
        Message::RecordRequest {
            ids: vec![(RecordKind::Favorite, own)],
        },
        Message::AssetWant {
            hash: file.hash,
            offset: 0,
        },
    ] {
        d.peer.send(m).await;
    }
    let got = d.peer.until_quiet().await;
    let names: Vec<&str> = got.iter().map(Message::type_name).collect();
    for expected in ["ack", "index", "record_reply", "asset_chunk", "asset_done"] {
        assert!(names.contains(&expected), "{expected} missing in {names:?}");
    }
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.reason, EndReason::PeerBye);
    assert!(a.store.favorite(&RecordId([7; 16])).is_some());
    assert_eq!(out.bytes_sent, 2_500);
}

// ---------- an asset store that fails one operation ----------

#[derive(Clone, Copy, Debug, PartialEq)]
enum AssetOp {
    Wanted,
    Presence,
    FreeSpace,
    DiscardPartial,
}

struct FailingAssets {
    inner: Arc<MemAssets>,
    fail: AssetOp,
}

impl FailingAssets {
    fn check(&self, op: AssetOp) -> Result<()> {
        if self.fail == op {
            Err(CoreError::Io(format!("injected {op:?}")))
        } else {
            Ok(())
        }
    }
}

impl AssetStore for FailingAssets {
    fn presence(&self, hash: &AssetHash) -> Result<AssetPresence> {
        self.check(AssetOp::Presence)?;
        self.inner.presence(hash)
    }
    fn read_chunk(&self, hash: &AssetHash, offset: u64, len: usize) -> Result<Vec<u8>> {
        self.inner.read_chunk(hash, offset, len)
    }
    fn write_chunk(&self, hash: &AssetHash, offset: u64, data: &[u8]) -> Result<()> {
        self.inner.write_chunk(hash, offset, data)
    }
    fn finish(&self, hash: &AssetHash, expected_size: u64) -> Result<bool> {
        self.inner.finish(hash, expected_size)
    }
    fn discard_partial(&self, hash: &AssetHash) -> Result<()> {
        self.check(AssetOp::DiscardPartial)?;
        self.inner.discard_partial(hash)
    }
    fn wanted(&self) -> Result<Vec<WantedAsset>> {
        self.check(AssetOp::Wanted)?;
        self.inner.wanted()
    }
    fn free_space(&self) -> Result<u64> {
        self.check(AssetOp::FreeSpace)?;
        self.inner.free_space()
    }
}

#[tokio::test(start_paused = true)]
async fn asset_store_error_while_choosing_a_download_ends_the_session_with_that_error() {
    for op in [AssetOp::Wanted, AssetOp::Presence, AssetOp::FreeSpace] {
        // Case: the device wants one file; listing the wanted files, checking what is held,
        //       or reading the free space fails with Io("injected <op>").
        // Expected: the session ends with exactly that error once the peer has caught up
        //           (downloads start then); no file request was sent.
        let a = Node::new(1);
        let data = bytes(2, 2_500);
        a.assets.want(hash_bytes(&data), 2_500);
        let assets = a.assets.clone();
        let mut d = drive_ctx(
            |mut ctx| {
                ctx.assets = Arc::new(FailingAssets {
                    inner: assets,
                    fail: op,
                });
                ctx
            },
            &a,
        );
        for m in d.peer.handshake_messages(false) {
            d.peer.send(m).await;
        }
        d.peer
            .send_lossy(Message::Records {
                records: vec![],
                last_seq: 0,
                more: false,
            })
            .await;
        let r = d.session.await.unwrap();
        assert_eq!(r, Err(CoreError::Io(format!("injected {op:?}"))), "{op:?}");
        let mut names = Vec::new();
        while let Some(m) = d.peer.recv().await {
            names.push(m.type_name());
        }
        assert!(!names.contains(&"asset_want"), "{op:?}: {names:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn asset_store_error_while_serving_is_answered_with_unavailable() {
    // Case: the peer asks for a file; the asset store cannot say whether it is held
    //       (presence fails).
    // Expected: asset_unavailable; the session keeps running (a serving problem is the
    //           peer's "not here", not a session error).
    let a = Node::new(1);
    let file = a.assets.add_file(bytes(3, 2_500), "f.bin");
    let assets = a.assets.clone();
    let cfg = SessionConfig {
        download_assets: false,
        ..persistent()
    };
    let mut d = drive_ctx(
        |mut ctx| {
            ctx.config = cfg;
            ctx.assets = Arc::new(FailingAssets {
                inner: assets,
                fail: AssetOp::Presence,
            });
            ctx
        },
        &a,
    );
    d.peer.handshake_and_catch_up().await;
    d.peer
        .send(Message::AssetWant {
            hash: file.hash,
            offset: 0,
        })
        .await;
    let got: Vec<Message> = d
        .peer
        .until_quiet()
        .await
        .into_iter()
        .filter(|m| *m != Message::Idle)
        .collect();
    assert_eq!(got, vec![Message::AssetUnavailable { hash: file.hash }]);
    d.peer.send(Message::Bye).await;
    assert_eq!(d.session.await.unwrap().unwrap().reason, EndReason::PeerBye);
}

#[tokio::test(start_paused = true)]
async fn failing_to_discard_a_bad_download_ends_the_session_with_that_error() {
    // Case: the sender sends more bytes than the file has; dropping the partial file fails
    //       with Io("injected DiscardPartial").
    // Expected: asset_cancel was sent, and the session ends with that Io error.
    let a = Node::new(1);
    let data = bytes(4, 2_500);
    let hash = hash_bytes(&data);
    a.assets.want(hash, 2_500);
    let assets = a.assets.clone();
    let mut d = drive_ctx(
        |mut ctx| {
            ctx.assets = Arc::new(FailingAssets {
                inner: assets,
                fail: AssetOp::DiscardPartial,
            });
            ctx
        },
        &a,
    );
    d.peer.handshake_and_catch_up().await;
    d.peer
        .until(|m| matches!(m, Message::AssetWant { .. }).then_some(()))
        .await;
    d.peer
        .send(Message::AssetChunk {
            hash,
            offset: 0,
            data: vec![1; 3_000],
        })
        .await;
    assert_eq!(
        d.session.await.unwrap(),
        Err(CoreError::Io("injected DiscardPartial".into()))
    );
    let mut rest = Vec::new();
    while let Some(m) = d.peer.recv().await {
        rest.push(m);
    }
    assert!(rest.contains(&Message::AssetCancel { hash }), "{rest:?}");
}

// ---------- channels that fail ----------

/// Passes `ok` frames through, then fails every receive with the given result.
struct FlakyRx<R> {
    inner: R,
    ok: usize,
    seen: Arc<AtomicUsize>,
    then: fn() -> Result<Option<Vec<u8>>>,
}

impl<R: FrameReceiver> FrameReceiver for FlakyRx<R> {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        if self.seen.load(Ordering::SeqCst) >= self.ok {
            return (self.then)();
        }
        let f = self.inner.recv().await;
        self.seen.fetch_add(1, Ordering::SeqCst);
        f
    }
}

/// Passes `ok` frames through, then fails every send with `Io("send failed")`.
struct FlakyTx<S> {
    inner: S,
    ok: usize,
    sent: usize,
}

impl<S: FrameSender> FrameSender for FlakyTx<S> {
    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        if self.sent >= self.ok {
            return Err(CoreError::Io("send failed".into()));
        }
        self.sent += 1;
        self.inner.send(frame).await
    }
}

async fn session_with_flaky_rx(
    ok: usize,
    then: fn() -> Result<Option<Vec<u8>>>,
) -> Result<SessionOutcome> {
    let a = Node::new(1);
    let b = Node::new(2);
    a.store.create_text("n", "x");
    let ((atx, arx), (btx, brx), _) = link_with(LinkOptions::default());
    let rx = FlakyRx {
        inner: arx,
        ok,
        seen: Arc::new(AtomicUsize::new(0)),
        then,
    };
    let cfg = test_config(SessionMode::UntilIdle);
    let ca = a.ctx(&b, cfg.clone(), CancelToken::new());
    let cb = b.ctx(&a, cfg, CancelToken::new());
    let hb = tokio::spawn(run_session(btx, brx, cb));
    let ra = run_session(atx, rx, ca).await;
    // The other side must end too (its peer went away), without an error.
    let rb = tokio::time::timeout(Duration::from_secs(600), hb)
        .await
        .expect("peer session ended")
        .unwrap();
    assert!(rb.is_ok(), "peer side: {rb:?}");
    ra
}

#[tokio::test(start_paused = true)]
async fn receive_error_at_any_point_ends_the_session_with_that_error() {
    for ok in 0..8usize {
        // Case: the channel delivers `ok` frames and then fails with Io("link reset")
        //       (0..3 = during the handshake, 4.. = while streaming).
        // Expected: Err(Io("link reset")); the other side ends without error.
        let r = session_with_flaky_rx(ok, || Err(CoreError::Io("link reset".into()))).await;
        assert_eq!(r, Err(CoreError::Io("link reset".into())), "after {ok} frames");
    }
}

#[tokio::test(start_paused = true)]
async fn clean_close_or_closed_error_at_any_point_ends_quietly() {
    for ok in 0..8usize {
        for (label, then) in [
            ("Ok(None)", (|| Ok(None)) as fn() -> Result<Option<Vec<u8>>>),
            ("Err(Closed)", || Err(CoreError::Closed)),
        ] {
            // Case: after `ok` frames the channel reports a clean close (Ok(None)) or
            //       CoreError::Closed.
            // Expected: Ok with reason ChannelClosed in both cases, at any point.
            let r = session_with_flaky_rx(ok, then).await;
            let out = r.unwrap_or_else(|e| panic!("{label} after {ok} frames: {e}"));
            assert_eq!(out.reason, EndReason::ChannelClosed, "{label} after {ok} frames");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn send_error_at_any_point_ends_quietly_and_loses_nothing() {
    for ok in 0..10usize {
        // Case: A's channel accepts `ok` frames and then fails every send with an I/O error.
        // Expected: A's session ends without error (reason ChannelClosed, or a normal end if
        //           only its last frames were lost); a later healthy session delivers A's
        //           favorite to B.
        let a = Node::new(1);
        let b = Node::new(2);
        let id = a.store.create_text("n", "x");
        let ((atx, arx), (btx, brx), cut) = link_with(LinkOptions::default());
        let tx = FlakyTx {
            inner: atx,
            ok,
            sent: 0,
        };
        let cfg = test_config(SessionMode::UntilIdle);
        let ca = a.ctx(&b, cfg.clone(), CancelToken::new());
        let cb = b.ctx(&a, cfg, CancelToken::new());
        let hb = tokio::spawn(run_session(btx, brx, cb));
        let ra = run_session(tx, arx, ca).await;
        let oa = ra.unwrap_or_else(|e| panic!("after {ok} frames: {e}"));
        assert!(
            matches!(
                oa.reason,
                EndReason::ChannelClosed | EndReason::Idle | EndReason::PeerBye
            ),
            "after {ok} frames: {:?}",
            oa.reason
        );
        cut.cut();
        hb.await.unwrap().unwrap();
        sync(&a, &b).await;
        assert!(b.store.favorite(&id).is_some(), "after {ok} frames");
    }
}

// ---------- defaults ----------

#[test]
fn session_config_defaults_follow_the_protocol_document() {
    // Case: SessionConfig::default().
    // Expected: batch 200, batch delay 300 ms, 4 batches in flight, window 8 × 1 MiB chunks,
    //           ping after 20 s, timeout after 75 s, persistent, versions 1..=2, blocking
    //           offload on, downloads and serving on, 10 % free-space headroom.
    let c = SessionConfig::default();
    assert_eq!(c.batch_size, 200);
    assert_eq!(c.batch_delay, Duration::from_millis(300));
    assert_eq!(c.max_inflight_batches, 4);
    assert_eq!(c.chunk_window, 8);
    assert_eq!(c.chunk_bytes, 1024 * 1024);
    assert_eq!(c.idle_ping, Duration::from_secs(20));
    assert_eq!(c.idle_timeout, Some(Duration::from_secs(75)));
    assert_eq!(c.mode, SessionMode::Persistent);
    assert_eq!((c.proto_min, c.proto_max), (1, 2));
    assert!(c.offload_blocking && c.download_assets && c.serve_assets);
    assert_eq!(c.free_space_headroom_pct, 10);
}

#[test]
fn session_outcome_default_is_an_unfinished_closed_session() {
    // Case: SessionOutcome::default().
    // Expected: reason ChannelClosed, version 0, all counters 0, all lists empty.
    let o = SessionOutcome::default();
    assert_eq!(o.reason, EndReason::ChannelClosed);
    assert_eq!(o.version, 0);
    assert_eq!(
        (o.records_sent, o.records_received, o.records_changed, o.purged_by_reconcile),
        (0, 0, 0, 0)
    );
    assert!(!o.full_reconcile);
    assert!(o.assets_received.is_empty() && o.assets_sent.is_empty());
    assert!(o.assets_failed.is_empty() && o.assets_paused.is_empty());
    assert!(o.assets_unavailable.is_empty());
    assert_eq!((o.bytes_received, o.bytes_sent), (0, 0));
}

#[tokio::test(start_paused = true)]
async fn degenerate_config_values_are_clamped() {
    // Case: chunk_bytes 0, chunk_window 0, batch_size 0, max_inflight_batches 0 on both
    //       sides; A has two favorites and a 5-byte file.
    // Expected: each is treated as 1: the session completes, B gets both records and the
    //           file (five 1-byte chunks).
    let a = Node::new(1);
    let b = Node::new(2);
    a.store.create_text("n", "x");
    let r = a.assets.add_file(vec![1, 2, 3, 4, 5], "tiny.bin");
    a.store.create_file("tiny", r.clone());
    let cfg = SessionConfig {
        chunk_bytes: 0,
        chunk_window: 0,
        batch_size: 0,
        max_inflight_batches: 0,
        ..test_config(SessionMode::UntilIdle)
    };
    let (ra, rb, _) = sync_with(&a, &b, cfg.clone(), cfg, LinkOptions::default()).await;
    let (oa, ob) = (ra.unwrap(), rb.unwrap());
    assert_eq!(b.store.all_records(), a.store.all_records());
    assert_eq!(b.assets.bytes(&r.hash), Some(vec![1, 2, 3, 4, 5]));
    assert_eq!(oa.bytes_sent, 5);
    assert_eq!(ob.assets_received, vec![r.hash]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn store_error_is_reported_with_blocking_offload_too() {
    // Case: offload_blocking = true (store calls run on the blocking pool) and the store
    //       fails changes_since.
    // Expected: the same Db error comes back through the blocking task.
    let a = Node::new(1);
    let ((atx, arx), (mut ptx, _prx), _) = link_with(LinkOptions::default());
    let mut ctx = a.ctx_for(
        dev(PEER),
        SessionConfig {
            mode: SessionMode::Persistent,
            ..SessionConfig::default()
        },
        CancelToken::new(),
    );
    ctx.store = Arc::new(FailingStore {
        inner: a.store.clone(),
        fail: Op::ChangesSince,
    });
    let session = tokio::spawn(run_session(atx, arx, ctx));
    let hello = Message::Hello(lp_sync::protocol::Hello {
        proto_min: 1,
        proto_max: 2,
        device: dev(PEER),
        capabilities: vec![],
    });
    for m in [
        hello,
        Message::Members { entries: vec![] },
        Message::GroupConfig { blob: None },
        Message::SyncState { need_full: false },
    ] {
        ptx.send(m.encode(2).unwrap()).await.unwrap();
    }
    let r = tokio::time::timeout(Duration::from_secs(30), session)
        .await
        .expect("session ended")
        .unwrap();
    assert_eq!(r, Err(CoreError::Db("injected ChangesSince".into())));
}
