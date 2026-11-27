//! File transfer tests (XFER-01…03; TC11, TC12, TC24, TC25).
//!
//! 1 GB is too large for unit tests; these use 2–20 MB in memory with 64 KiB chunks, which
//! exercises the same window, resume and verification paths.

mod common;

use common::*;
use lp_model::{AssetPresence, AssetStore, CoreEvent, PauseReason};
use lp_sync::testkit::{hash_bytes, link_with, LinkOptions};
use lp_sync::{run_session, CancelToken, EndReason, SessionConfig, SessionMode};
use std::sync::atomic::Ordering;
use std::time::Duration;

const MB: usize = 1024 * 1024;

fn finished(n: &Node, ok: bool, incoming: bool) -> usize {
    n.sink
        .events()
        .iter()
        .filter(|e| matches!(e, CoreEvent::TransferFinished { ok: o, incoming: i, .. } if *o == ok && *i == incoming))
        .count()
}

// Case: A holds a 2 MB + 123 B file favorite and syncs with B; then each side adds a file and
// they sync again (both directions at once).
// Expected: B has the favorite and the full file with matching hash; assets_received/sent list
// the hash; one ok TransferFinished on each side and at least one incoming TransferProgress on B;
// after the second sync each side has the other's file in full.
#[tokio::test(start_paused = true)]
async fn file_transfers_and_verifies() {
    let a = Node::new(1);
    let b = Node::new(2);
    let data = bytes(1, 2 * MB + 123);
    let r = a.assets.add_file(data.clone(), "clip.mov");
    let id = a.store.create_file("clip", r.clone());
    let (oa, ob) = sync(&a, &b).await;
    assert!(b.store.favorite(&id).is_some());
    assert_eq!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { size: r.size }
    );
    assert_eq!(hash_bytes(&b.assets.bytes(&r.hash).unwrap()), r.hash); // TC12
    assert_eq!(ob.assets_received, vec![r.hash]);
    assert_eq!(oa.assets_sent, vec![r.hash]);
    assert_eq!(finished(&b, true, true), 1);
    assert_eq!(finished(&a, true, false), 1);
    assert!(b
        .sink
        .events()
        .iter()
        .any(|e| matches!(e, CoreEvent::TransferProgress { incoming: true, .. })));
    // Both directions at once.
    let d2 = bytes(2, MB / 2);
    let r2 = b.assets.add_file(d2, "photo.jpg");
    b.store.create_file("photo", r2.clone());
    let d3 = bytes(3, MB / 3);
    let r3 = a.assets.add_file(d3, "doc.pdf");
    a.store.create_file("doc", r3.clone());
    sync(&a, &b).await;
    assert!(matches!(
        a.assets.presence(&r2.hash).unwrap(),
        AssetPresence::Full { .. }
    ));
    assert!(matches!(
        b.assets.presence(&r3.hash).unwrap(),
        AssetPresence::Full { .. }
    ));
}

// TC11, TC25: interrupt a large transfer; the next session resumes from the partial offset.
// Case: a 20 MB transfer is cut after 200 frames, then the devices sync again.
// Expected: first run ends ChannelClosed on both sides with B holding a partial file (0 < have <
// size); the second run sends and reads exactly size - have bytes, and B ends with the full file
// whose hash matches.
#[tokio::test(start_paused = true)]
async fn interrupted_transfer_resumes_from_offset() {
    let a = Node::new(1);
    let b = Node::new(2);
    let data = bytes(7, 20 * MB);
    let r = a.assets.add_file(data, "big.mov");
    a.store.create_file("big", r.clone());
    let cfg = test_config(SessionMode::UntilIdle);
    let opts = LinkOptions {
        frame_budget: Some(200),
        ..LinkOptions::default()
    };
    let (ra, rb, cut) = sync_with(&a, &b, cfg.clone(), cfg.clone(), opts).await;
    assert!(cut.is_cut());
    assert_eq!(ra.unwrap().reason, EndReason::ChannelClosed);
    assert_eq!(rb.unwrap().reason, EndReason::ChannelClosed);
    let have = match b.assets.presence(&r.hash).unwrap() {
        AssetPresence::Partial { have } => have,
        other => panic!("expected partial, got {other:?}"),
    };
    assert!(have > 0 && have < r.size);
    let read_before = a.assets.bytes_read.load(Ordering::SeqCst);
    let (oa, ob) = sync(&a, &b).await;
    let read_after = a.assets.bytes_read.load(Ordering::SeqCst);
    assert_eq!(ob.assets_received, vec![r.hash]);
    assert_eq!(
        oa.bytes_sent,
        r.size - have,
        "only the missing bytes are sent"
    );
    assert_eq!(read_after - read_before, r.size - have);
    assert_eq!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { size: r.size }
    );
    assert_eq!(hash_bytes(&b.assets.bytes(&r.hash).unwrap()), r.hash);
}

// TC12: a corrupted chunk fails verification, the file is retried once and then verifies.
// Case: B's first write of a 3 MB file is corrupted.
// Expected: exactly 1 verify failure, the file is still received with a matching hash, and no
// failed TransferFinished on B.
#[tokio::test(start_paused = true)]
async fn corrupt_chunk_is_retried() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(9, 3 * MB), "x.bin");
    a.store.create_file("x", r.clone());
    b.assets.corrupt_next_writes(r.hash, 1);
    let (_, ob) = sync(&a, &b).await;
    assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 1);
    assert_eq!(ob.assets_received, vec![r.hash]);
    assert_eq!(hash_bytes(&b.assets.bytes(&r.hash).unwrap()), r.hash);
    assert_eq!(finished(&b, false, true), 0);
}

// TC12: when the retry fails too, the failure is reported and nothing is shown as available.
// Case: every write of a 1 MB file on B is corrupted; later the fault is removed and they sync again.
// Expected: 2 verify failures, assets_failed lists the hash, presence Missing, one failed
// TransferFinished; after the fault is gone the next sync leaves the file Full.
#[tokio::test(start_paused = true)]
async fn repeated_corruption_reports_failure() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(10, MB), "x.bin");
    a.store.create_file("x", r.clone());
    b.assets.corrupt_next_writes(r.hash, 1000);
    let (_, ob) = sync(&a, &b).await;
    assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 2);
    assert_eq!(ob.assets_failed, vec![r.hash]);
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
    assert_eq!(finished(&b, false, true), 1);
    // A later session (or an explicit request) tries again and succeeds once the fault is gone.
    b.assets.corrupt_next_writes(r.hash, 0);
    sync(&a, &b).await;
    assert!(matches!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { .. }
    ));
}

// TC24: not enough space (size + 10 %) pauses the download: no partial, no complete file.
// Case: B's free space is the file size + 5 %, below the size + 10 % needed; later 100 MB is free.
// Expected: the record arrives but the file stays Missing; one paused asset needing >= size +
// 10 %; no failed TransferFinished and one TransferPaused(NoSpace); after space frees, the file is Full.
#[tokio::test(start_paused = true)]
async fn low_free_space_pauses_download() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(11, 4 * MB), "big.bin");
    let id = a.store.create_file("big", r.clone());
    b.assets.set_free_space(r.size + r.size / 20); // enough for the file, not the headroom
    let (_, ob) = sync(&a, &b).await;
    assert!(b.store.favorite(&id).is_some(), "the record still arrives");
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
    assert_eq!(ob.assets_paused.len(), 1);
    assert!(ob.assets_paused[0].1 >= r.size + r.size / 10);
    // Paused, not failed (TransferPaused instead of TransferFinished{ok: false}).
    assert_eq!(finished(&b, false, true), 0);
    let paused: Vec<_> = b
        .sink
        .events()
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                CoreEvent::TransferPaused {
                    reason: PauseReason::NoSpace { .. },
                    ..
                }
            )
        })
        .collect();
    assert_eq!(paused.len(), 1);
    b.assets.set_free_space(100 * MB as u64);
    sync(&a, &b).await;
    assert!(matches!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { .. }
    ));
}

// TC24: the disk fills up mid-transfer: paused with the partial file kept, then resumed.
// Case: B runs out of space after 1 MB of a 4 MB file; then the limit is lifted and they sync again.
// Expected: one paused asset and Partial { have: 1 MB }; the next sync sends size - 1 MB bytes
// and the file is Full.
#[tokio::test(start_paused = true)]
async fn disk_full_mid_transfer_keeps_partial_and_resumes() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(12, 4 * MB), "big.bin");
    a.store.create_file("big", r.clone());
    b.assets.no_space_at(r.hash, MB as u64);
    let (_, ob) = sync(&a, &b).await;
    assert_eq!(ob.assets_paused.len(), 1);
    assert_eq!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Partial { have: MB as u64 }
    );
    b.assets.no_space_at(r.hash, u64::MAX);
    let (oa, _) = sync(&a, &b).await;
    assert_eq!(oa.bytes_sent, r.size - MB as u64);
    assert!(matches!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { .. }
    ));
}

// Case: A has a file favorite but has lost the file bytes.
// Expected: B's outcome lists the hash in assets_unavailable and B's presence is Missing.
#[tokio::test(start_paused = true)]
async fn missing_on_peer_is_unavailable() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(13, 1000), "x");
    a.store.create_file("x", r.clone());
    a.assets.remove(&r.hash); // A lost the file
    let (_, ob) = sync(&a, &b).await;
    assert_eq!(ob.assets_unavailable, vec![r.hash]);
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
}

// On-demand (iPhone): an explicitly requested file downloads in a running session.
// Case: persistent session where B does not want the file until it calls want() and notifies
// asset_req after 1 s.
// Expected: Missing before the request; Full 1 s after it; both sessions end Ok when cancelled.
#[tokio::test(start_paused = true)]
async fn explicit_request_wakes_running_session() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(14, 300_000), "x");
    // B's policy does not want it until the user asks: use a store-less asset store on B.
    let mut b = b;
    b.assets = lp_sync::testkit::MemAssets::new();
    a.store.create_file("x", r.clone());
    let ((atx, arx), (btx, brx), _) = link_with(LinkOptions::default());
    let cancel = CancelToken::new();
    let ha = tokio::spawn(run_session(
        atx,
        arx,
        a.ctx(&b, test_config(SessionMode::Persistent), cancel.clone()),
    ));
    let hb = tokio::spawn(run_session(
        btx,
        brx,
        b.ctx(&a, test_config(SessionMode::Persistent), CancelToken::new()),
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
    b.assets.want(r.hash, r.size);
    b.asset_req.notify_one();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(matches!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { .. }
    ));
    cancel.cancel();
    ha.await.unwrap().unwrap();
    hb.await.unwrap().unwrap();
}

// XFER-01: a text note is delivered while a large file is still streaming.
// Case: a 20 MB file streams over a ~10 MB/s link; once B has > 2 MB, A creates a text note.
// Expected: the note reaches B in under 600 ms of virtual time while the file is still Partial;
// the file later completes with a matching hash and both sessions end Ok.
#[tokio::test(start_paused = true)]
async fn text_note_overtakes_large_file() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(15, 20 * MB), "video.mov");
    a.store.create_file("video", r.clone());
    // ~10 MB/s link: the file takes about 2 s of (virtual) time.
    let opts = LinkOptions {
        bytes_per_ms: Some(10_000),
        ..LinkOptions::default()
    };
    let ((atx, arx), (btx, brx), _) = link_with(opts);
    let cancel = CancelToken::new();
    let cfg = test_config(SessionMode::Persistent);
    let ha = tokio::spawn(run_session(
        atx,
        arx,
        a.ctx(&b, cfg.clone(), cancel.clone()),
    ));
    let hb = tokio::spawn(run_session(btx, brx, b.ctx(&a, cfg, CancelToken::new())));
    // Wait until the transfer is under way.
    loop {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if let AssetPresence::Partial { have } = b.assets.presence(&r.hash).unwrap() {
            if have > 2 * MB as u64 {
                break;
            }
        }
    }
    let start = tokio::time::Instant::now();
    let note = a.store.create_text("urgent", "call me");
    while b.store.favorite(&note).is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let took = start.elapsed();
    assert!(took < Duration::from_millis(600), "note took {took:?}");
    assert!(
        matches!(
            b.assets.presence(&r.hash).unwrap(),
            AssetPresence::Partial { .. }
        ),
        "the file is still streaming"
    );
    while !matches!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { .. }
    ) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    cancel.cancel();
    ha.await.unwrap().unwrap();
    hb.await.unwrap().unwrap();
    assert_eq!(hash_bytes(&b.assets.bytes(&r.hash).unwrap()), r.hash);
}

// The sliding window bounds chunks in flight regardless of file size.
// Case: 5 MB file with chunk_window 4 over a 5 ms latency link.
// Expected: bytes read on A minus bytes written on B never exceed 4 chunks; the file ends Full.
#[tokio::test(start_paused = true)]
async fn window_bounds_chunks_in_flight() {
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(16, 5 * MB), "x");
    a.store.create_file("x", r.clone());
    let opts = LinkOptions {
        latency: Duration::from_millis(5),
        ..LinkOptions::default()
    };
    let cfg = SessionConfig {
        chunk_window: 4,
        ..test_config(SessionMode::UntilIdle)
    };
    let ((atx, arx), (btx, brx), _) = link_with(opts);
    let ha = tokio::spawn(run_session(
        atx,
        arx,
        a.ctx(&b, cfg.clone(), CancelToken::new()),
    ));
    let hb = tokio::spawn(run_session(
        btx,
        brx,
        b.ctx(&a, cfg.clone(), CancelToken::new()),
    ));
    let chunk = cfg.chunk_bytes as u64;
    let mut max_gap = 0;
    while !hb.is_finished() {
        let read = a.assets.bytes_read.load(Ordering::SeqCst);
        let written = b.assets.bytes_written.load(Ordering::SeqCst);
        max_gap = max_gap.max(read.saturating_sub(written));
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    ha.await.unwrap().unwrap();
    hb.await.unwrap().unwrap();
    assert!(max_gap <= 4 * chunk, "gap {max_gap} exceeds window");
    assert!(matches!(
        b.assets.presence(&r.hash).unwrap(),
        AssetPresence::Full { .. }
    ));
}
