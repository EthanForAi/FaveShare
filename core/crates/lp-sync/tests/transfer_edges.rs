//! File transfer edge cases (`docs/protocol-sync.md` §2.5): sizes around chunk and window
//! boundaries, every resume offset, misbehaving senders and receivers, duplicate requests,
//! cancellation, free-space boundaries, claims, and a link cut after every frame.
//!
//! Chunks are 1,000 bytes here (window 8) so that boundaries are easy to read.
#![cfg(feature = "testkit")]

mod common;

use common::*;
use lp_model::{
    AssetHash, AssetPresence, AssetStore, CoreEvent, DeviceId, PauseReason, SyncStore,
};
use lp_sync::testkit::{hash_bytes, LinkOptions, MemAssets};
use lp_sync::{run_session, CancelToken, EndReason, Message, SessionConfig, SessionMode};
use std::sync::atomic::Ordering;
use std::time::Duration;

const PEER: u8 = 2;
const CHUNK: usize = 1_000;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn cfg(mode: SessionMode) -> SessionConfig {
    SessionConfig {
        chunk_bytes: CHUNK,
        ..test_config(mode)
    }
}
fn persistent() -> SessionConfig {
    cfg(SessionMode::Persistent)
}
fn until_idle() -> SessionConfig {
    cfg(SessionMode::UntilIdle)
}

fn transfer_events(n: &Node) -> Vec<CoreEvent> {
    n.sink
        .events()
        .into_iter()
        .filter(|e| {
            matches!(
                e,
                CoreEvent::TransferProgress { .. }
                    | CoreEvent::TransferFinished { .. }
                    | CoreEvent::TransferPaused { .. }
            )
        })
        .collect()
}

fn progress(hash: AssetHash, done: u64, total: u64, incoming: bool) -> CoreEvent {
    CoreEvent::TransferProgress {
        hash,
        done,
        total,
        incoming,
    }
}
fn finished(hash: AssetHash, ok: bool, incoming: bool) -> CoreEvent {
    CoreEvent::TransferFinished { hash, ok, incoming }
}

/// How a hand-driven download ended.
#[derive(Debug, PartialEq)]
enum End {
    Done,
    Unavailable,
}

/// As the downloading peer: ask for `hash` from `offset`, ack every chunk, and return the
/// chunks as (offset, length), the bytes received and how it ended.
async fn fetch(peer: &mut RawPeer, hash: AssetHash, offset: u64) -> (Vec<(u64, usize)>, Vec<u8>, End) {
    peer.send(Message::AssetWant { hash, offset }).await;
    let mut chunks = Vec::new();
    let mut bytes = Vec::new();
    loop {
        match peer.recv().await.expect("link open") {
            Message::AssetChunk {
                hash: h,
                offset,
                data,
            } if h == hash => {
                chunks.push((offset, data.len()));
                let held = offset + data.len() as u64;
                bytes.extend_from_slice(&data);
                peer.send(Message::AssetAck { hash, offset: held }).await;
            }
            Message::AssetDone { hash: h } if h == hash => return (chunks, bytes, End::Done),
            Message::AssetUnavailable { hash: h } if h == hash => {
                return (chunks, bytes, End::Unavailable)
            }
            _ => {}
        }
    }
}

/// Chunk messages (offset, length) in a list of messages; everything else is dropped.
fn chunk_list(msgs: &[Message]) -> Vec<(u64, usize)> {
    msgs.iter()
        .filter_map(|m| match m {
            Message::AssetChunk { offset, data, .. } => Some((*offset, data.len())),
            _ => None,
        })
        .collect()
}

// =====================================================================================
// serving: sizes, window, resume offsets
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn served_chunk_layout_for_sizes_around_chunk_and_window_boundaries() {
    // (file size, expected chunks as (offset, length))
    let k = CHUNK as u64;
    let full = |n: u64| -> Vec<(u64, usize)> { (0..n).map(|i| (i * k, CHUNK)).collect() };
    let mut eight_plus_one = full(8);
    eight_plus_one.push((8 * k, 1));
    let rows: Vec<(usize, Vec<(u64, usize)>)> = vec![
        // Case: an empty file.
        // Expected: no chunk, just asset_done.
        (0, vec![]),
        // Case: one byte.
        (1, vec![(0, 1)]),
        // Case: one byte less than a chunk.
        (999, vec![(0, 999)]),
        // Case: exactly one chunk.
        // Expected: one full chunk, no empty trailer.
        (1_000, vec![(0, 1_000)]),
        // Case: one byte more than a chunk.
        (1_001, vec![(0, 1_000), (1_000, 1)]),
        // Case: exactly two chunks.
        (2_000, full(2)),
        // Case: exactly one window (8 chunks) and one byte more.
        (8_000, full(8)),
        (8_001, eight_plus_one),
    ];
    for (size, expected) in rows {
        // Expected: for every size, the chunks match the row and the bytes received equal the
        //           file; the serving side reports the file as sent with bytes_sent = size and emits
        //           TransferFinished{ok, outgoing} once.
        let a = Node::new(1);
        let data = bytes(size as u64 + 1, size);
        let r = a.assets.add_file(data.clone(), "f.bin");
        let mut d = drive(&a, PEER, persistent());
        d.peer.handshake_and_catch_up().await;
        let (chunks, got, end) = fetch(&mut d.peer, r.hash, 0).await;
        assert_eq!(end, End::Done, "size {size}");
        assert_eq!(chunks, expected, "size {size}");
        assert_eq!(got, data, "size {size}");
        tokio::time::sleep(Duration::from_millis(10)).await; // let the last ack arrive
        d.peer.send(Message::Bye).await;
        let out = d.session.await.unwrap().unwrap();
        assert_eq!(out.assets_sent, vec![r.hash], "size {size}");
        assert_eq!(out.bytes_sent, size as u64, "size {size}");
        assert_eq!(
            transfer_events(&a)
                .into_iter()
                .filter(|e| matches!(e, CoreEvent::TransferFinished { .. }))
                .collect::<Vec<_>>(),
            vec![finished(r.hash, true, false)],
            "size {size}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn serving_resumes_from_every_class_of_offset() {
    let size = 2_500usize;
    // (requested offset, expected chunks; None = asset_unavailable)
    type Chunks = Option<Vec<(u64, usize)>>;
    let rows: Vec<(u64, Chunks)> = vec![
        // Case: from the start.
        (0, Some(vec![(0, 1_000), (1_000, 1_000), (2_000, 500)])),
        // Case: one byte in (chunks are counted from the offset, not aligned to the file).
        (1, Some(vec![(1, 1_000), (1_001, 1_000), (2_001, 499)])),
        // Case: just before, at and just after a chunk boundary.
        (999, Some(vec![(999, 1_000), (1_999, 501)])),
        (1_000, Some(vec![(1_000, 1_000), (2_000, 500)])),
        (1_001, Some(vec![(1_001, 1_000), (2_001, 499)])),
        // Case: the last byte only.
        (2_499, Some(vec![(2_499, 1)])),
        // Case: everything already held (offset = size). Expected: asset_done at once.
        (2_500, Some(vec![])),
        // Case: an offset beyond the file. Expected: asset_unavailable.
        (2_501, None),
        (u64::MAX, None),
    ];
    for (offset, expected) in rows {
        let a = Node::new(1);
        let data = bytes(7, size);
        let r = a.assets.add_file(data.clone(), "f.bin");
        let mut d = drive(&a, PEER, persistent());
        d.peer.handshake_and_catch_up().await;
        let (chunks, got, end) = fetch(&mut d.peer, r.hash, offset).await;
        match expected {
            Some(exp) => {
                // Expected: only the bytes from `offset` on are read and sent.
                assert_eq!(end, End::Done, "offset {offset}");
                assert_eq!(chunks, exp, "offset {offset}");
                assert_eq!(got, data[offset as usize..], "offset {offset}");
                assert_eq!(
                    a.assets.bytes_read.load(Ordering::SeqCst),
                    size as u64 - offset,
                    "offset {offset}"
                );
            }
            None => {
                assert_eq!(end, End::Unavailable, "offset {offset}");
                assert_eq!(chunks, vec![], "offset {offset}");
                assert_eq!(a.assets.bytes_read.load(Ordering::SeqCst), 0);
            }
        }
        d.peer.send(Message::Bye).await;
        d.session.await.unwrap().unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn serving_never_has_more_than_a_window_unacked() {
    // Case: a 20-chunk file, window 8; the receiver acks nothing at first.
    // Expected: exactly chunks 0..8 are sent, no asset_done.
    let k = CHUNK as u64;
    let a = Node::new(1);
    let r = a.assets.add_file(bytes(3, 20 * CHUNK), "f.bin");
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let hash = r.hash;
    d.peer.send(Message::AssetWant { hash, offset: 0 }).await;
    let got = d.peer.until_quiet().await;
    assert_eq!(
        chunk_list(&got),
        (0..8).map(|i| (i * k, CHUNK)).collect::<Vec<_>>()
    );
    assert!(!got.contains(&Message::AssetDone { hash }));

    // Case: the receiver acks the first chunk (offset 1,000).
    // Expected: exactly one more chunk (offset 8,000).
    d.peer.send(Message::AssetAck { hash, offset: k }).await;
    assert_eq!(chunk_list(&d.peer.until_quiet().await), vec![(8 * k, CHUNK)]);

    // Case: a stale ack (offset 500, lower than the last one) and an ack for another file.
    // Expected: nothing more is sent.
    d.peer.send(Message::AssetAck { hash, offset: 500 }).await;
    d.peer
        .send(Message::AssetAck {
            hash: AssetHash([9; 32]),
            offset: 20 * k,
        })
        .await;
    assert_eq!(chunk_list(&d.peer.until_quiet().await), vec![]);

    // Case: an ack for 3 chunks at once (offset 4,000).
    // Expected: three more chunks (9, 10, 11).
    d.peer.send(Message::AssetAck { hash, offset: 4 * k }).await;
    assert_eq!(
        chunk_list(&d.peer.until_quiet().await),
        vec![(9 * k, CHUNK), (10 * k, CHUNK), (11 * k, CHUNK)]
    );

    // Case: an ack beyond what was sent (u64::MAX).
    // Expected: it counts as "everything sent so far": the last 8 chunks (12..20) follow,
    //           then asset_done; the transfer is not finished until those are acked.
    d.peer
        .send(Message::AssetAck {
            hash,
            offset: u64::MAX,
        })
        .await;
    let got = d.peer.until_quiet().await;
    assert_eq!(
        chunk_list(&got),
        (12..20).map(|i| (i * k, CHUNK)).collect::<Vec<_>>()
    );
    assert_eq!(
        got.iter().filter(|m| **m == Message::AssetDone { hash }).count(),
        1
    );
    assert!(!transfer_events(&a).contains(&finished(hash, true, false)));
    d.peer.send(Message::AssetAck { hash, offset: 20 * k }).await;
    d.peer.until_quiet().await;
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_sent, vec![hash]);
    assert_eq!(out.bytes_sent, 20 * k);
    assert!(transfer_events(&a).contains(&finished(hash, true, false)));
}

#[tokio::test(start_paused = true)]
async fn outgoing_progress_events_every_window() {
    // Case: a 20-chunk file served to a receiver that acks every chunk.
    // Expected: outgoing TransferProgress after 8 and 16 acked chunks (done = 8,000 and
    //           16,000 of 20,000), then TransferFinished{ok: true, incoming: false}.
    let a = Node::new(1);
    let r = a.assets.add_file(bytes(4, 20 * CHUNK), "f.bin");
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let (_, _, end) = fetch(&mut d.peer, r.hash, 0).await;
    assert_eq!(end, End::Done);
    tokio::time::sleep(Duration::from_millis(10)).await;
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
    assert_eq!(
        transfer_events(&a),
        vec![
            progress(r.hash, 8_000, 20_000, false),
            progress(r.hash, 16_000, 20_000, false),
            finished(r.hash, true, false),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn files_the_sender_cannot_serve_are_unavailable() {
    type Setup = fn(&Node, &lp_model::AssetRef);
    let rows: [(&str, Setup, SessionConfig); 5] = [
        // Case: the file is not in the store at all.
        ("missing", |a, r| a.assets.remove(&r.hash), persistent()),
        // Case: the sender itself holds only part of the file (an unfinished download).
        (
            "only partial",
            |a, r| {
                a.assets.remove(&r.hash);
                a.assets.write_chunk(&r.hash, 0, &[1, 2, 3]).unwrap();
            },
            persistent(),
        ),
        // Case: the file exists but cannot be read.
        ("unreadable", |a, r| a.assets.make_unreadable(r.hash), persistent()),
        // Case: this session does not serve files (serve_assets = false).
        (
            "serving disabled",
            |_, _| {},
            SessionConfig {
                serve_assets: false,
                ..persistent()
            },
        ),
        // Case: control row: nothing wrong.
        ("available", |_, _| {}, persistent()),
    ];
    for (label, setup, config) in rows {
        // Expected: asset_unavailable without any chunk (asset_done for the control row);
        //           nothing is reported as sent.
        let a = Node::new(1);
        let r = a.assets.add_file(bytes(5, 2_500), "f.bin");
        setup(&a, &r);
        let mut d = drive(&a, PEER, config);
        d.peer.handshake_and_catch_up().await;
        let (chunks, _, end) = fetch(&mut d.peer, r.hash, 0).await;
        d.peer.send(Message::Bye).await;
        let out = d.session.await.unwrap().unwrap();
        if label == "available" {
            assert_eq!(end, End::Done, "{label}");
            assert_eq!(chunks.len(), 3, "{label}");
        } else {
            assert_eq!(end, End::Unavailable, "{label}");
            assert_eq!(chunks, vec![], "{label}");
            assert_eq!(out.assets_sent, vec![], "{label}");
            assert_eq!(out.bytes_sent, 0, "{label}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn file_that_disappears_mid_transfer_becomes_unavailable() {
    for (label, remove) in [("removed", true), ("unreadable", false)] {
        // Case: a 20-chunk file; after the first window (8 chunks) is sent the file is
        //       removed from (or becomes unreadable in) the sender's store; the receiver then
        //       acks the window.
        // Expected: no further chunk; asset_unavailable; no asset_done; not reported as sent.
        let a = Node::new(1);
        let r = a.assets.add_file(bytes(6, 20 * CHUNK), "f.bin");
        let hash = r.hash;
        let mut d = drive(&a, PEER, persistent());
        d.peer.handshake_and_catch_up().await;
        d.peer.send(Message::AssetWant { hash, offset: 0 }).await;
        assert_eq!(chunk_list(&d.peer.until_quiet().await).len(), 8, "{label}");
        if remove {
            a.assets.remove(&hash);
        } else {
            a.assets.make_unreadable(hash);
        }
        d.peer
            .send(Message::AssetAck {
                hash,
                offset: 8 * CHUNK as u64,
            })
            .await;
        let got = d.peer.until_quiet().await;
        assert_eq!(chunk_list(&got), vec![], "{label}");
        assert!(got.contains(&Message::AssetUnavailable { hash }), "{label}: {got:?}");
        assert!(!got.contains(&Message::AssetDone { hash }), "{label}");
        d.peer.send(Message::Bye).await;
        let out = d.session.await.unwrap().unwrap();
        assert_eq!(out.assets_sent, vec![], "{label}");
    }
}

// =====================================================================================
// serving: duplicate requests, queue, cancel
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn repeated_request_for_the_file_being_served_restarts_at_its_offset() {
    // Case: a 20-chunk file is being served (first window sent, nothing acked); the receiver
    //       asks for the same file again from offset 3,000 (it restarted).
    // Expected: the window is reset: 8 chunks from 3,000 (3,000 … 10,000), not a second
    //           parallel transfer.
    let k = CHUNK as u64;
    let a = Node::new(1);
    let r = a.assets.add_file(bytes(8, 20 * CHUNK), "f.bin");
    let hash = r.hash;
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    d.peer.send(Message::AssetWant { hash, offset: 0 }).await;
    assert_eq!(chunk_list(&d.peer.until_quiet().await).len(), 8);
    d.peer.send(Message::AssetWant { hash, offset: 3 * k }).await;
    assert_eq!(
        chunk_list(&d.peer.until_quiet().await),
        (3..11).map(|i| (i * k, CHUNK)).collect::<Vec<_>>()
    );
    // Case: a restart from offset 0 after everything was sent and acked up to the end.
    // Expected: the whole file is sent again from 0 (first window).
    d.peer.send(Message::AssetWant { hash, offset: 0 }).await;
    assert_eq!(
        chunk_list(&d.peer.until_quiet().await),
        (0..8).map(|i| (i * k, CHUNK)).collect::<Vec<_>>()
    );
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_sent, vec![], "never completed");
}

#[tokio::test(start_paused = true)]
async fn requests_are_queued_one_file_at_a_time_and_deduplicated() {
    // Case: file 1 (2 chunks) is being served and not yet acked; meanwhile the receiver asks
    //       for file 2 (offset 0), for file 2 again (offset 500) and for an unknown file 3.
    // Expected: nothing of file 2 or 3 is sent while file 1 is unfinished. After file 1 is
    //           acked: file 2 is served ONCE, from the latest offset 500 (1,500 bytes of
    //           2,000). Only after file 2 is acked too: asset_unavailable for file 3.
    let a = Node::new(1);
    let d1 = bytes(11, 2_000);
    let d2 = bytes(12, 2_000);
    let r1 = a.assets.add_file(d1, "one.bin");
    let r2 = a.assets.add_file(d2.clone(), "two.bin");
    let h3 = AssetHash([3; 32]);
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    d.peer
        .send(Message::AssetWant {
            hash: r1.hash,
            offset: 0,
        })
        .await;
    for (hash, offset) in [(r2.hash, 0), (r2.hash, 500), (h3, 0)] {
        d.peer.send(Message::AssetWant { hash, offset }).await;
    }
    let got = d.peer.until_quiet().await;
    let assets_seen: Vec<AssetHash> = got
        .iter()
        .filter_map(|m| match m {
            Message::AssetChunk { hash, .. }
            | Message::AssetDone { hash }
            | Message::AssetUnavailable { hash } => Some(*hash),
            _ => None,
        })
        .collect();
    assert_eq!(assets_seen, vec![r1.hash, r1.hash, r1.hash], "2 chunks + done of file 1 only");

    d.peer
        .send(Message::AssetAck {
            hash: r1.hash,
            offset: 2_000,
        })
        .await;
    let got = d.peer.until_quiet().await;
    let file2: Vec<(u64, usize)> = got
        .iter()
        .filter_map(|m| match m {
            Message::AssetChunk { hash, offset, data } if *hash == r2.hash => {
                Some((*offset, data.len()))
            }
            _ => None,
        })
        .collect();
    assert_eq!(file2, vec![(500, 1_000), (1_500, 500)]);
    let order: Vec<&str> = got
        .iter()
        .filter(|m| !matches!(m, Message::Idle))
        .map(Message::type_name)
        .collect();
    assert_eq!(order, vec!["asset_chunk", "asset_chunk", "asset_done"]);
    d.peer
        .send(Message::AssetAck {
            hash: r2.hash,
            offset: 2_000,
        })
        .await;
    let got: Vec<Message> = d
        .peer
        .until_quiet()
        .await
        .into_iter()
        .filter(|m| !matches!(m, Message::Idle))
        .collect();
    assert_eq!(got, vec![Message::AssetUnavailable { hash: h3 }]);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_sent, vec![r1.hash, r2.hash]);
}

#[tokio::test(start_paused = true)]
async fn receiver_cancel_stops_the_upload_and_a_new_request_starts_over() {
    // Case: a 20-chunk file; after the first window the receiver sends asset_cancel, then
    //       (late) acks the window.
    // Expected: no more chunks and no asset_done; nothing reported as sent; no outgoing
    //           TransferFinished event.
    let k = CHUNK as u64;
    let a = Node::new(1);
    let data = bytes(9, 20 * CHUNK);
    let r = a.assets.add_file(data.clone(), "f.bin");
    let hash = r.hash;
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    d.peer.send(Message::AssetWant { hash, offset: 0 }).await;
    assert_eq!(chunk_list(&d.peer.until_quiet().await).len(), 8);
    d.peer.send(Message::AssetCancel { hash }).await;
    d.peer.send(Message::AssetAck { hash, offset: 8 * k }).await;
    let got = d.peer.until_quiet().await;
    assert_eq!(chunk_list(&got), vec![]);
    assert!(!got.contains(&Message::AssetDone { hash }));
    assert!(transfer_events(&a)
        .iter()
        .all(|e| !matches!(e, CoreEvent::TransferFinished { .. })));

    // Case: the receiver asks again from where it stopped (8,000).
    // Expected: the remaining 12 chunks arrive and the bytes match the file's tail.
    let (chunks, got, end) = fetch(&mut d.peer, hash, 8 * k).await;
    assert_eq!(end, End::Done);
    assert_eq!(chunks.len(), 12);
    assert_eq!(got, data[8 * CHUNK..]);

    // Case: asset_cancel for a file that is only queued.
    // Expected: it is dropped from the queue: after the current file is acked nothing of the
    //           cancelled file is sent.
    let r2 = a.assets.add_file(bytes(10, 1_500), "g.bin");
    d.peer.send(Message::AssetWant { hash, offset: 0 }).await;
    d.peer
        .send(Message::AssetWant {
            hash: r2.hash,
            offset: 0,
        })
        .await;
    d.peer.send(Message::AssetCancel { hash: r2.hash }).await;
    d.peer.send(Message::AssetCancel { hash }).await;
    let got = d.peer.until_quiet().await;
    assert!(
        !got.iter().any(
            |m| matches!(m, Message::AssetChunk { hash: h, .. } | Message::AssetDone { hash: h } if *h == r2.hash)
        ),
        "{:?}",
        got.iter().map(Message::type_name).collect::<Vec<_>>()
    );
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();
}

#[tokio::test(start_paused = true)]
#[ignore = "slow (about 40 s in a debug build): needs 100,002 queued requests; run with --ignored"]
async fn too_many_queued_requests_is_a_protocol_error() {
    // Case: one upload is stuck (never acked) and the receiver queues 100,002 more requests
    //       for different files (limit: 100,000 queued).
    // Expected: Protocol("too many asset requests").
    let a = Node::new(1);
    let r = a.assets.add_file(bytes(13, 20 * CHUNK), "f.bin");
    let mut d = drive(&a, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    d.peer
        .send(Message::AssetWant {
            hash: r.hash,
            offset: 0,
        })
        .await;
    for i in 0..100_002u32 {
        let mut h = [0x77u8; 32];
        h[..4].copy_from_slice(&i.to_be_bytes());
        d.peer
            .send_lossy(Message::AssetWant {
                hash: AssetHash(h),
                offset: 0,
            })
            .await;
    }
    assert_eq!(
        d.session.await.unwrap(),
        Err(lp_model::CoreError::Protocol("too many asset requests".into()))
    );
}

// =====================================================================================
// downloading from a hand-driven sender
// =====================================================================================

/// A device that wants one file (explicit request) and its session against a raw sender,
/// after the handshake; returns the first `asset_want` it sends.
async fn downloader(data: &[u8]) -> (Node, Driven, AssetHash) {
    let b = Node::new(1);
    let hash = hash_bytes(data);
    b.assets.want(hash, data.len() as u64);
    let mut d = drive(&b, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let ((h, offset), _) = d
        .peer
        .until(|m| match m {
            Message::AssetWant { hash, offset } => Some((*hash, *offset)),
            _ => None,
        })
        .await;
    assert_eq!((h, offset), (hash, 0));
    (b, d, hash)
}

fn chunk(hash: AssetHash, data: &[u8], from: usize, to: usize) -> Message {
    Message::AssetChunk {
        hash,
        offset: from as u64,
        data: data[from..to].to_vec(),
    }
}

#[tokio::test(start_paused = true)]
async fn download_acks_each_chunk_with_the_bytes_held_and_verifies() {
    // Case: a 2,500-byte file arrives in chunks of 1, 999, 1,000 and 500 bytes, then
    //       asset_done.
    // Expected: acks with offsets 1, 1,000, 2,000, 2,500; the file is complete and verified;
    //           events: progress 0/2,500 at the start, 2,500/2,500 at the end, then
    //           TransferFinished{ok, incoming}; outcome lists it with 2,500 bytes received.
    let data = bytes(21, 2_500);
    let (b, mut d, hash) = downloader(&data).await;
    for (from, to) in [(0, 1), (1, 1_000), (1_000, 2_000), (2_000, 2_500)] {
        d.peer.send(chunk(hash, &data, from, to)).await;
    }
    d.peer.send(Message::AssetDone { hash }).await;
    let got = d.peer.until_quiet().await;
    let acks: Vec<u64> = got
        .iter()
        .filter_map(|m| match m {
            Message::AssetAck { hash: h, offset } if *h == hash => Some(*offset),
            _ => None,
        })
        .collect();
    assert_eq!(acks, vec![1, 1_000, 2_000, 2_500]);
    assert_eq!(b.assets.bytes(&hash), Some(data.clone()));
    assert_eq!(
        transfer_events(&b),
        vec![
            progress(hash, 0, 2_500, true),
            progress(hash, 2_500, 2_500, true),
            finished(hash, true, true),
        ]
    );
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_received, vec![hash]);
    assert_eq!(out.bytes_received, 2_500);
    assert!(out.assets_failed.is_empty() && out.assets_unavailable.is_empty());
}

#[tokio::test(start_paused = true)]
async fn incoming_progress_events_every_window() {
    // Case: a 20-chunk file (20,000 bytes) arrives chunk by chunk.
    // Expected: incoming progress at 0, 8,000, 16,000 and 20,000, then finished ok. For a
    //           16-chunk file the last progress (16,000) is emitted once, not twice.
    for (chunks, expected_done) in [
        (20usize, vec![0u64, 8_000, 16_000, 20_000]),
        (16, vec![0, 8_000, 16_000]),
    ] {
        let data = bytes(22, chunks * CHUNK);
        let (b, mut d, hash) = downloader(&data).await;
        for i in 0..chunks {
            d.peer.send(chunk(hash, &data, i * CHUNK, (i + 1) * CHUNK)).await;
        }
        d.peer.send(Message::AssetDone { hash }).await;
        d.peer.until_quiet().await;
        let total = (chunks * CHUNK) as u64;
        let mut expected: Vec<CoreEvent> = expected_done
            .iter()
            .map(|done| progress(hash, *done, total, true))
            .collect();
        expected.push(finished(hash, true, true));
        assert_eq!(transfer_events(&b), expected, "{chunks} chunks");
        d.peer.send(Message::Bye).await;
        d.session.await.unwrap().unwrap();
    }
}

#[tokio::test(start_paused = true)]
async fn stale_and_foreign_chunks_are_ignored() {
    // Case: before the right chunks the sender sends: a chunk at the wrong offset (500), a
    //       chunk for another file, the first chunk twice, an asset_done and an
    //       asset_unavailable for another file.
    // Expected: only the in-order chunks are written and acked (acks 1,000, 2,000, 2,500, one
    //           each); the download completes and verifies; nothing is reported unavailable.
    let data = bytes(23, 2_500);
    let (b, mut d, hash) = downloader(&data).await;
    let other = AssetHash([0xee; 32]);
    d.peer.send(chunk(hash, &data, 500, 1_500)).await;
    d.peer
        .send(Message::AssetChunk {
            hash: other,
            offset: 0,
            data: vec![1; 100],
        })
        .await;
    d.peer.send(chunk(hash, &data, 0, 1_000)).await;
    d.peer.send(chunk(hash, &data, 0, 1_000)).await; // duplicate
    d.peer.send(Message::AssetDone { hash: other }).await;
    d.peer.send(Message::AssetUnavailable { hash: other }).await;
    d.peer.send(chunk(hash, &data, 1_000, 2_000)).await;
    d.peer.send(chunk(hash, &data, 2_000, 2_500)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    let got = d.peer.until_quiet().await;
    let acks: Vec<u64> = got
        .iter()
        .filter_map(|m| match m {
            Message::AssetAck { offset, .. } => Some(*offset),
            _ => None,
        })
        .collect();
    assert_eq!(acks, vec![1_000, 2_000, 2_500]);
    assert_eq!(b.assets.bytes(&hash), Some(data));
    assert_eq!(b.assets.bytes_written.load(Ordering::SeqCst), 2_500);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_received, vec![hash]);
    assert_eq!(out.assets_unavailable, vec![]);
}

#[tokio::test(start_paused = true)]
async fn sender_sending_more_than_the_file_or_an_empty_chunk_fails_the_download() {
    for (label, overshoot) in [("too many bytes", true), ("empty chunk", false)] {
        // Case: after 1,000 good bytes of a 2,500-byte file the sender sends either a chunk
        //       that would exceed the size (2,000 more bytes) or a chunk with no data.
        // Expected: asset_cancel is sent, the partial file is discarded, the download is
        //           reported failed (TransferFinished{ok: false}) and is not asked for again
        //           in this session.
        let data = bytes(24, 2_500);
        let (b, mut d, hash) = downloader(&data).await;
        d.peer.send(chunk(hash, &data, 0, 1_000)).await;
        let bad = if overshoot {
            Message::AssetChunk {
                hash,
                offset: 1_000,
                data: vec![7; 2_000],
            }
        } else {
            Message::AssetChunk {
                hash,
                offset: 1_000,
                data: vec![],
            }
        };
        d.peer.send(bad).await;
        let got = d.peer.until_quiet().await;
        assert!(got.contains(&Message::AssetCancel { hash }), "{label}: {got:?}");
        assert!(
            !got.iter().any(|m| matches!(m, Message::AssetWant { .. })),
            "{label}: not retried"
        );
        assert_eq!(b.assets.presence(&hash).unwrap(), AssetPresence::Missing, "{label}");
        assert_eq!(
            transfer_events(&b),
            vec![progress(hash, 0, 2_500, true), finished(hash, false, true)],
            "{label}"
        );
        d.peer.send(Message::Bye).await;
        let out = d.session.await.unwrap().unwrap();
        assert_eq!(out.assets_failed, vec![hash], "{label}");
        assert_eq!(out.assets_received, vec![], "{label}");
    }
}

#[tokio::test(start_paused = true)]
async fn hash_mismatch_is_retried_once_from_zero_then_reported() {
    // Case: the sender delivers 2,500 bytes of the right length but wrong content, twice.
    // Expected: after the first asset_done the download is asked for again from offset 0
    //           (one retry, TC12); after the second it is reported failed: two verification
    //           failures, TransferFinished{ok: false}, nothing stored, no third request.
    //           Progress events: 0 and 2,500 for the first attempt; 0 when the bad file is
    //           dropped and 0 again when the retry is requested; 2,500; then the failure.
    let data = bytes(25, 2_500);
    let wrong = bytes(26, 2_500);
    let (b, mut d, hash) = downloader(&data).await;
    d.peer.send(chunk(hash, &wrong, 0, 2_500)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    let (retry, _) = d
        .peer
        .until(|m| match m {
            Message::AssetWant { hash: h, offset } if *h == hash => Some(*offset),
            _ => None,
        })
        .await;
    assert_eq!(retry, 0);
    assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 1);
    d.peer.send(chunk(hash, &wrong, 0, 2_500)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    let got = d.peer.until_quiet().await;
    assert!(!got.iter().any(|m| matches!(m, Message::AssetWant { .. })), "{got:?}");
    assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 2);
    assert_eq!(b.assets.presence(&hash).unwrap(), AssetPresence::Missing);
    assert_eq!(
        transfer_events(&b),
        vec![
            progress(hash, 0, 2_500, true),
            progress(hash, 2_500, 2_500, true),
            progress(hash, 0, 2_500, true), // the unverified file was dropped
            progress(hash, 0, 2_500, true), // the retry was requested
            progress(hash, 2_500, 2_500, true),
            finished(hash, false, true),
        ]
    );

    // Case: the user asks for the file again (asset_requests notify) and the sender now
    //       delivers the right bytes.
    // Expected: a new request from 0; the file is stored and verified.
    b.asset_req.notify_one();
    let (again, _) = d
        .peer
        .until(|m| match m {
            Message::AssetWant { hash: h, offset } if *h == hash => Some(*offset),
            _ => None,
        })
        .await;
    assert_eq!(again, 0);
    d.peer.send(chunk(hash, &data, 0, 2_500)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    d.peer.until_quiet().await;
    assert_eq!(b.assets.bytes(&hash), Some(data));
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_failed, vec![hash]);
    assert_eq!(out.assets_received, vec![hash]);
}

#[tokio::test(start_paused = true)]
async fn asset_done_before_all_bytes_fails_verification_and_retries() {
    // Case: the sender says asset_done after only 1,000 of 2,500 bytes.
    // Expected: verification fails (size), the partial is dropped, and the file is asked for
    //           again from 0; delivering it properly then succeeds.
    let data = bytes(27, 2_500);
    let (b, mut d, hash) = downloader(&data).await;
    d.peer.send(chunk(hash, &data, 0, 1_000)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    let (retry, _) = d
        .peer
        .until(|m| match m {
            Message::AssetWant { hash: h, offset } if *h == hash => Some(*offset),
            _ => None,
        })
        .await;
    assert_eq!(retry, 0);
    assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 1);
    d.peer.send(chunk(hash, &data, 0, 2_500)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    d.peer.until_quiet().await;
    assert_eq!(b.assets.bytes(&hash), Some(data));
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_received, vec![hash]);
    assert_eq!(out.assets_failed, vec![]);
}

#[tokio::test(start_paused = true)]
async fn asset_done_without_any_byte_of_a_non_empty_file_fails_without_retry() {
    // Case: the sender answers the request for a 2,500-byte file with asset_done only.
    // Expected: (characterization) there is nothing to verify, so the download is reported
    //           failed at once (no retry, no file).
    let data = bytes(28, 2_500);
    let (b, mut d, hash) = downloader(&data).await;
    d.peer.send(Message::AssetDone { hash }).await;
    let got = d.peer.until_quiet().await;
    assert!(!got.iter().any(|m| matches!(m, Message::AssetWant { .. })), "{got:?}");
    assert_eq!(b.assets.presence(&hash).unwrap(), AssetPresence::Missing);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_failed, vec![hash]);
    assert_eq!(
        transfer_events(&b),
        vec![progress(hash, 0, 2_500, true), finished(hash, false, true)]
    );
}

#[tokio::test(start_paused = true)]
async fn partial_file_that_vanishes_mid_download_fails_the_download() {
    // Case: after 1,000 bytes were written, the partial file is removed behind the session's
    //       back; the next in-order chunk arrives.
    // Expected: the write is refused by the store; asset_cancel is sent and the download is
    //           reported failed (TransferFinished{ok: false}), not paused.
    let data = bytes(29, 2_500);
    let (b, mut d, hash) = downloader(&data).await;
    d.peer.send(chunk(hash, &data, 0, 1_000)).await;
    d.peer
        .until(|m| matches!(m, Message::AssetAck { offset: 1_000, .. }).then_some(()))
        .await;
    b.assets.discard_partial(&hash).unwrap();
    d.peer.send(chunk(hash, &data, 1_000, 2_000)).await;
    let got = d.peer.until_quiet().await;
    assert!(got.contains(&Message::AssetCancel { hash }), "{got:?}");
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_failed, vec![hash]);
    assert_eq!(out.assets_paused, vec![]);
    assert!(transfer_events(&b).contains(&finished(hash, false, true)));
}

#[tokio::test(start_paused = true)]
async fn unavailable_file_is_asked_for_again_later_and_when_something_changes() {
    // Case: the sender answers asset_unavailable every time, nothing else changes (a relay
    //       that is still fetching the file itself, or a peer that never gets it).
    // Expected: the file is asked for again (offset 0) after exactly 1 s, then 2, 4, 8, 16,
    //           32 s, then every 60 s (60, 60): no other asset_want in between.
    let data = bytes(30, 2_500);
    let (b, mut d, hash) = downloader(&data).await;
    let mut waits = Vec::new();
    for _ in 0..8 {
        d.peer.send(Message::AssetUnavailable { hash }).await;
        let sent = tokio::time::Instant::now();
        let (offset, skipped) = d
            .peer
            .until(|m| match m {
                Message::AssetWant { hash: h, offset } if *h == hash => Some(*offset),
                _ => None,
            })
            .await;
        assert_eq!(offset, 0);
        assert!(!skipped.iter().any(|m| matches!(m, Message::AssetWant { .. })), "{skipped:?}");
        waits.push(sent.elapsed().as_secs());
    }
    assert_eq!(waits, vec![1, 2, 4, 8, 16, 32, 60, 60]);
    d.peer.send(Message::AssetUnavailable { hash }).await;

    // Case: a new record arrives from the peer (the peer may now have the file) well before
    //       the next 60 s retry.
    // Expected: the file is requested again at once (no time passes).
    let f = lp_model::FavoriteRecord::new(
        lp_model::RecordId([5; 16]),
        lp_model::FavoriteKind::Text,
        dev(PEER),
        lp_model::Hlc::new(1_000, 0),
        "news".into(),
        Some("x".into()),
        None,
        None,
    );
    let sent = tokio::time::Instant::now();
    d.peer
        .send(Message::Records {
            records: vec![lp_model::SyncRecord::Favorite(f)],
            last_seq: 1,
            more: false,
        })
        .await;
    let (offset, _) = d
        .peer
        .until(|m| match m {
            Message::AssetWant { hash: h, offset } if *h == hash => Some(*offset),
            _ => None,
        })
        .await;
    assert_eq!(offset, 0);
    assert_eq!(sent.elapsed().as_secs(), 0);
    d.peer.send(Message::AssetUnavailable { hash }).await;
    // The next retry is 60 s away: nothing until the session's ping (20 s of quiet).
    let got = d.peer.until_quiet().await;
    assert!(!got.iter().any(|m| matches!(m, Message::AssetWant { .. })), "{got:?}");

    // Case: the user asks for the file explicitly (asset_requests notify).
    // Expected: requested again at once; after that answer the retries start over at 1 s.
    let sent = tokio::time::Instant::now();
    b.asset_req.notify_one();
    d.peer
        .until(|m| matches!(m, Message::AssetWant { hash: h, .. } if *h == hash).then_some(()))
        .await;
    assert_eq!(sent.elapsed().as_secs(), 0);
    d.peer.send(Message::AssetUnavailable { hash }).await;
    let sent = tokio::time::Instant::now();
    d.peer
        .until(|m| matches!(m, Message::AssetWant { hash: h, .. } if *h == hash).then_some(()))
        .await;
    assert_eq!(sent.elapsed().as_secs(), 1);

    // Case: this time the sender has it (sends the whole file).
    // Expected: received; the outcome lists the 11 unavailable answers and the file.
    d.peer.send(chunk(hash, &data, 0, 2_500)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    d.peer
        .until(|m| matches!(m, Message::AssetAck { offset: 2_500, .. }).then_some(()))
        .await;
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_unavailable, vec![hash; 11]);
    assert_eq!(out.assets_received, vec![hash]);
}

#[tokio::test(start_paused = true)]
async fn files_are_requested_one_at_a_time_smallest_first() {
    // Case: the device wants three files of 3,000, 1,000 and 2,000 bytes.
    // Expected: it asks for the 1,000-byte one first, and for the next only after the
    //           previous one finished: order 1,000 → 2,000 → 3,000.
    let b = Node::new(1);
    let files: Vec<Vec<u8>> = vec![bytes(31, 3_000), bytes(32, 1_000), bytes(33, 2_000)];
    for f in &files {
        b.assets.want(hash_bytes(f), f.len() as u64);
    }
    let mut d = drive(&b, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let mut order = Vec::new();
    for _ in 0..3 {
        let (hash, before) = d
            .peer
            .until(|m| match m {
                Message::AssetWant { hash, offset: 0 } => Some(*hash),
                _ => None,
            })
            .await;
        assert!(!before.iter().any(|m| matches!(m, Message::AssetWant { .. })));
        let data = files.iter().find(|f| hash_bytes(f) == hash).unwrap().clone();
        order.push(data.len());
        // No second request while this one is running.
        let quiet = d.peer.until_quiet().await;
        assert!(!quiet.iter().any(|m| matches!(m, Message::AssetWant { .. })), "{quiet:?}");
        d.peer.send(chunk(hash, &data, 0, data.len())).await;
        d.peer.send(Message::AssetDone { hash }).await;
    }
    assert_eq!(order, vec![1_000, 2_000, 3_000]);
    d.peer.until_quiet().await;
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.assets_received.len(), 3);
    assert_eq!(out.bytes_received, 6_000);
}

#[tokio::test(start_paused = true)]
async fn wind_down_finishes_the_running_download_and_starts_no_new_one() {
    // Case: the device wants two files; while the first (smaller) one is downloading the
    //       owner requests wind-down.
    // Expected: the running download completes; the second file is never requested; once the
    //           peer says idle the session ends with reason Idle.
    let b = Node::new(1);
    let small = bytes(34, 1_500);
    let big = bytes(35, 4_000);
    b.assets.want(hash_bytes(&small), 1_500);
    b.assets.want(hash_bytes(&big), 4_000);
    let mut d = drive(&b, PEER, persistent());
    d.peer.handshake_and_catch_up().await;
    let hash = hash_bytes(&small);
    d.peer
        .until(|m| matches!(m, Message::AssetWant { hash: h, .. } if *h == hash).then_some(()))
        .await;
    d.peer.send(chunk(hash, &small, 0, 1_000)).await;
    d.control.wind_down.notify_one();
    d.peer.send(chunk(hash, &small, 1_000, 1_500)).await;
    d.peer.send(Message::AssetDone { hash }).await;
    d.peer.send(Message::Idle).await;
    let mut rest = Vec::new();
    while let Some(m) = d.peer.recv().await {
        rest.push(m);
    }
    assert!(!rest.iter().any(|m| matches!(m, Message::AssetWant { .. })), "{rest:?}");
    assert_eq!(rest.last(), Some(&Message::Bye));
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.reason, EndReason::Idle);
    assert_eq!(out.assets_received, vec![hash]);
    assert_eq!(b.assets.presence(&hash_bytes(&big)).unwrap(), AssetPresence::Missing);
}

// =====================================================================================
// two devices
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn files_of_every_boundary_size_transfer_and_verify() {
    for size in [0usize, 1, 999, 1_000, 1_001, 7_999, 8_000, 8_001, 16_000, 20_500] {
        // Case: a favorite with a file of `size` bytes (chunk 1,000, window 8) on A; one
        //       UntilIdle session with an empty B.
        // Expected: B holds the complete, verified file; A read and sent exactly `size`
        //           bytes; B wrote exactly `size` bytes; one received / one sent; no failure.
        let a = Node::new(1);
        let b = Node::new(2);
        let data = bytes(100 + size as u64, size);
        let r = a.assets.add_file(data.clone(), "f.bin");
        let id = a.store.create_file("file", r.clone());
        let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
        let (oa, ob) = (ra.unwrap(), rb.unwrap());
        assert!(b.store.favorite(&id).is_some(), "size {size}");
        assert_eq!(
            b.assets.presence(&r.hash).unwrap(),
            AssetPresence::Full { size: size as u64 },
            "size {size}"
        );
        assert_eq!(b.assets.bytes(&r.hash), Some(data), "size {size}");
        assert_eq!(ob.assets_received, vec![r.hash], "size {size}");
        assert_eq!(oa.assets_sent, vec![r.hash], "size {size}");
        assert_eq!((oa.bytes_sent, ob.bytes_received), (size as u64, size as u64), "size {size}");
        assert_eq!(a.assets.bytes_read.load(Ordering::SeqCst), size as u64, "size {size}");
        assert_eq!(b.assets.bytes_written.load(Ordering::SeqCst), size as u64, "size {size}");
        assert!(ob.assets_failed.is_empty() && ob.assets_paused.is_empty(), "size {size}");
        assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 0, "size {size}");
    }
}

#[tokio::test(start_paused = true)]
async fn download_resumes_from_every_class_of_partial_file() {
    let size = 2_500usize;
    // (bytes already held by the receiver, expected bytes sent in the session)
    let rows: [(usize, u64); 7] = [
        (0, 2_500),
        (1, 2_499),
        (999, 1_501),
        (1_000, 1_500),
        (1_001, 1_499),
        (2_499, 1),
        // Case: every byte is already there, only verification is missing. Expected: no
        //       bytes are sent; the file is verified and becomes complete.
        (2_500, 0),
    ];
    for (have, expected_sent) in rows {
        // Case: B already holds the first `have` bytes of the file as a partial download.
        // Expected: only the rest is sent; B ends with the complete, verified file.
        let a = Node::new(1);
        let b = Node::new(2);
        let data = bytes(40, size);
        let r = a.assets.add_file(data.clone(), "f.bin");
        a.store.create_file("file", r.clone());
        if have > 0 {
            b.assets.write_chunk(&r.hash, 0, &data[..have]).unwrap();
        }
        let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
        let (oa, ob) = (ra.unwrap(), rb.unwrap());
        assert_eq!(oa.bytes_sent, expected_sent, "have {have}");
        assert_eq!(a.assets.bytes_read.load(Ordering::SeqCst), expected_sent, "have {have}");
        assert_eq!(ob.assets_received, vec![r.hash], "have {have}");
        assert_eq!(b.assets.bytes(&r.hash), Some(data), "have {have}");
        assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 0, "have {have}");
        // The first progress event reports the bytes already held.
        assert_eq!(
            transfer_events(&b).first(),
            Some(&progress(r.hash, have as u64, size as u64, true)),
            "have {have}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn partial_file_longer_than_the_file_is_discarded_and_restarted() {
    // Case: B's partial download holds 3,000 bytes of a file that is only 2,500 bytes long.
    // Expected: the partial is discarded, the whole file is sent (2,500 bytes) and verifies.
    let a = Node::new(1);
    let b = Node::new(2);
    let data = bytes(41, 2_500);
    let r = a.assets.add_file(data.clone(), "f.bin");
    a.store.create_file("file", r.clone());
    b.assets.write_chunk(&r.hash, 0, &[9u8; 3_000]).unwrap();
    let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
    assert_eq!(ra.unwrap().bytes_sent, 2_500);
    assert_eq!(rb.unwrap().assets_received, vec![r.hash]);
    assert_eq!(b.assets.bytes(&r.hash), Some(data));
    assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 0);
}

#[tokio::test(start_paused = true)]
async fn corrupt_partial_file_is_caught_by_verification_and_downloaded_again() {
    // Case: B's partial download holds 1,000 bytes that are NOT the file's first 1,000 bytes.
    // Expected: the rest (1,500 bytes) is sent, verification fails once, the whole file
    //           (2,500 bytes) is sent again and verifies: 4,000 bytes sent in total.
    let a = Node::new(1);
    let b = Node::new(2);
    let data = bytes(42, 2_500);
    let r = a.assets.add_file(data.clone(), "f.bin");
    a.store.create_file("file", r.clone());
    b.assets.write_chunk(&r.hash, 0, &[0x55u8; 1_000]).unwrap();
    let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
    let (oa, ob) = (ra.unwrap(), rb.unwrap());
    assert_eq!(oa.bytes_sent, 4_000);
    assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 1);
    assert_eq!(ob.assets_received, vec![r.hash]);
    assert_eq!(ob.assets_failed, vec![]);
    assert_eq!(b.assets.bytes(&r.hash), Some(data));
}

#[tokio::test(start_paused = true)]
async fn free_space_boundaries() {
    let size = 2_000u64;
    // (label, bytes already held, headroom %, free space, expected: None = downloads,
    //  Some(needed) = paused with that many bytes needed)
    let rows: [(&str, u64, u64, u64, Option<u64>); 8] = [
        // Case: exactly size + 10 % free.
        // Expected: downloads.
        ("exactly enough", 0, 10, 2_200, None),
        // Case: one byte less.
        // Expected: paused, needs 2,200.
        ("one byte short", 0, 10, 2_199, Some(2_200)),
        // Case: enough for the file but not the headroom.
        // Expected: paused.
        ("no headroom", 0, 10, 2_000, Some(2_200)),
        // Case: no free space at all.
        ("disk full", 0, 10, 0, Some(2_200)),
        // Case: 1,500 bytes already held: needs the missing 500 + 10 % of the whole file.
        ("partial, exactly enough", 1_500, 10, 700, None),
        ("partial, one byte short", 1_500, 10, 699, Some(700)),
        // Case: headroom 0 %: the file size itself is enough.
        ("no headroom configured", 0, 0, 2_000, None),
        ("no headroom configured, short", 0, 0, 1_999, Some(2_000)),
    ];
    for (label, have, headroom, free, expected) in rows {
        let a = Node::new(1);
        let b = Node::new(2);
        let data = bytes(43, size as usize);
        let r = a.assets.add_file(data.clone(), "f.bin");
        let id = a.store.create_file("file", r.clone());
        if have > 0 {
            b.assets.write_chunk(&r.hash, 0, &data[..have as usize]).unwrap();
        }
        b.assets.set_free_space(free);
        let config = SessionConfig {
            free_space_headroom_pct: headroom,
            ..until_idle()
        };
        let (ra, rb, _) = sync_with(&a, &b, config.clone(), config, LinkOptions::default()).await;
        let (oa, ob) = (ra.unwrap(), rb.unwrap());
        assert!(b.store.favorite(&id).is_some(), "{label}: the record always arrives");
        match expected {
            None => {
                assert_eq!(ob.assets_received, vec![r.hash], "{label}");
                assert_eq!(ob.assets_paused, vec![], "{label}");
                assert_eq!(b.assets.bytes(&r.hash), Some(data), "{label}");
            }
            Some(needed) => {
                // Expected: when paused, nothing is requested or sent, the partial (if any) is
                // kept as it was, one TransferPaused{NoSpace{needed}} event and no
                // TransferFinished; the outcome lists (hash, needed).
                assert_eq!(ob.assets_paused, vec![(r.hash, needed)], "{label}");
                assert_eq!(ob.assets_received, vec![], "{label}");
                assert_eq!(oa.bytes_sent, 0, "{label}");
                let presence = if have > 0 {
                    AssetPresence::Partial { have }
                } else {
                    AssetPresence::Missing
                };
                assert_eq!(b.assets.presence(&r.hash).unwrap(), presence, "{label}");
                assert_eq!(
                    transfer_events(&b),
                    vec![CoreEvent::TransferPaused {
                        hash: r.hash,
                        reason: PauseReason::NoSpace { needed }
                    }],
                    "{label}"
                );
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn paused_download_starts_when_asked_again_after_space_was_freed() {
    // Case: a persistent session; B has no space, so the download is paused. Space is freed
    //       and the app signals `asset_requests`.
    // Expected: the same session downloads the file; exactly one TransferPaused event.
    let a = Node::new(1);
    let b = Node::new(2);
    let data = bytes(44, 5_000);
    let r = a.assets.add_file(data.clone(), "f.bin");
    a.store.create_file("file", r.clone());
    b.assets.set_free_space(100);
    let ((atx, arx), (btx, brx), _) = lp_sync::testkit::link_with(LinkOptions::default());
    let cancel = CancelToken::new();
    let ha = tokio::spawn(run_session(atx, arx, a.ctx(&b, persistent(), cancel.clone())));
    let hb = tokio::spawn(run_session(btx, brx, b.ctx(&a, persistent(), cancel.clone())));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
    assert_eq!(
        count_events(&b, |e| matches!(e, CoreEvent::TransferPaused { .. })),
        1
    );
    b.assets.set_free_space(1_000_000);
    b.asset_req.notify_one();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(b.assets.bytes(&r.hash), Some(data));
    cancel.cancel();
    ha.await.unwrap().unwrap();
    let ob = hb.await.unwrap().unwrap();
    assert_eq!(ob.assets_paused, vec![(r.hash, 5_500)]);
    assert_eq!(ob.assets_received, vec![r.hash]);
    assert_eq!(
        count_events(&b, |e| matches!(e, CoreEvent::TransferPaused { .. })),
        1
    );
}

#[tokio::test(start_paused = true)]
async fn session_that_does_not_download_still_syncs_records() {
    // Case: B runs with download_assets = false (e.g. on a metered network).
    // Expected: the favorite arrives, the file is not requested, the session ends idle, and
    //           nothing is reported as failed, paused or unavailable.
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(45, 3_000), "f.bin");
    let id = a.store.create_file("file", r.clone());
    let no_dl = SessionConfig {
        download_assets: false,
        ..until_idle()
    };
    let (ra, rb, _) = sync_with(&a, &b, until_idle(), no_dl, LinkOptions::default()).await;
    let (oa, ob) = (ra.unwrap(), rb.unwrap());
    assert!(b.store.favorite(&id).is_some());
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
    assert_eq!(oa.bytes_sent, 0);
    assert!(ob.assets_received.is_empty() && ob.assets_failed.is_empty());
    assert!(ob.assets_paused.is_empty() && ob.assets_unavailable.is_empty());
    assert_eq!(transfer_events(&b), vec![]);
}

#[tokio::test(start_paused = true)]
async fn two_sessions_of_one_device_download_a_file_only_once() {
    // Case: A and C both hold the file; B (empty) runs sessions with both at the same time,
    //       sharing one DownloadClaims registry.
    // Expected: the file is transferred once: A and C together read exactly `size` bytes, B
    //           wrote exactly `size` bytes, exactly one of B's two sessions lists it as
    //           received, and no claim is left afterwards.
    let a = Node::new(1);
    let b = Node::new(2);
    let c = Node::new(3);
    let data = bytes(46, 12_000);
    let ra = a.assets.add_file(data.clone(), "f.bin");
    let id = a.store.create_file("file", ra.clone());
    sync(&a, &c).await; // C gets the record and the file first
    assert_eq!(c.assets.bytes(&ra.hash), Some(data.clone()));
    let read_before = a.assets.bytes_read.load(Ordering::SeqCst);
    let (r1, r2) = tokio::join!(
        sync_with(&b, &a, until_idle(), until_idle(), LinkOptions::default()),
        sync_with(&b, &c, until_idle(), until_idle(), LinkOptions::default()),
    );
    let (ob1, ob2) = (r1.0.unwrap(), r2.0.unwrap());
    r1.1.unwrap();
    r2.1.unwrap();
    assert!(b.store.favorite(&id).is_some());
    assert_eq!(b.assets.bytes(&ra.hash), Some(data));
    assert_eq!(ob1.assets_received.len() + ob2.assets_received.len(), 1);
    assert_eq!(b.assets.bytes_written.load(Ordering::SeqCst), 12_000);
    let read_a = a.assets.bytes_read.load(Ordering::SeqCst) - read_before;
    let read_c = c.assets.bytes_read.load(Ordering::SeqCst);
    assert_eq!(read_a + read_c, 12_000);
    assert!(!b.claims.is_claimed(&ra.hash));
}

#[tokio::test(start_paused = true)]
async fn file_claimed_by_another_session_is_left_alone_until_released() {
    // Case: another session of B holds the claim for the file (simulated by taking the claim
    //       by hand); B's persistent session with A is up.
    // Expected: B's session does not request the file. When the claim is released, it
    //           downloads the file.
    let a = Node::new(1);
    let b = Node::new(2);
    let data = bytes(47, 5_000);
    let r = a.assets.add_file(data.clone(), "f.bin");
    a.store.create_file("file", r.clone());
    let claim = b.claims.try_claim(r.hash);
    assert!(claim.is_some());
    let ((atx, arx), (btx, brx), _) = lp_sync::testkit::link_with(LinkOptions::default());
    let cancel = CancelToken::new();
    let ha = tokio::spawn(run_session(atx, arx, a.ctx(&b, persistent(), cancel.clone())));
    let hb = tokio::spawn(run_session(btx, brx, b.ctx(&a, persistent(), cancel.clone())));
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
    assert_eq!(a.assets.bytes_read.load(Ordering::SeqCst), 0);
    drop(claim);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(b.assets.bytes(&r.hash), Some(data));
    cancel.cancel();
    ha.await.unwrap().unwrap();
    hb.await.unwrap().unwrap();
    assert!(!b.claims.is_claimed(&r.hash));
}

#[tokio::test(start_paused = true)]
async fn cancelling_the_receiver_mid_transfer_keeps_the_partial_and_releases_the_claim() {
    // Case: a 40-chunk file over a slow link (1 chunk per 10 ms); B's session is cancelled
    //       once at least 5 chunks have arrived.
    // Expected: B ends with reason Cancelled, keeps a partial file (not complete, not
    //           empty), holds no claim, and reports nothing as received or failed. A second
    //           session sends only the missing bytes; B wrote each byte exactly once.
    let a = Node::new(1);
    let b = Node::new(2);
    let size = 40 * CHUNK;
    let data = bytes(48, size);
    let r = a.assets.add_file(data.clone(), "f.bin");
    a.store.create_file("file", r.clone());
    let opts = LinkOptions {
        latency: Duration::from_millis(10),
        ..LinkOptions::default()
    };
    let ((atx, arx), (btx, brx), _) = lp_sync::testkit::link_with(opts);
    let cancel_b = CancelToken::new();
    let ha = tokio::spawn(run_session(atx, arx, a.ctx(&b, persistent(), CancelToken::new())));
    let hb = tokio::spawn(run_session(btx, brx, b.ctx(&a, persistent(), cancel_b.clone())));
    let have = loop {
        tokio::time::sleep(Duration::from_millis(5)).await;
        if let AssetPresence::Partial { have } = b.assets.presence(&r.hash).unwrap() {
            if have >= 5 * CHUNK as u64 {
                break have;
            }
        }
    };
    assert!(have < size as u64);
    cancel_b.cancel();
    let ob = hb.await.unwrap().unwrap();
    let oa = ha.await.unwrap().unwrap();
    assert_eq!(ob.reason, EndReason::Cancelled);
    assert_eq!(oa.reason, EndReason::PeerBye);
    assert!(ob.assets_received.is_empty() && ob.assets_failed.is_empty());
    assert!(!b.claims.is_claimed(&r.hash));
    let held = match b.assets.presence(&r.hash).unwrap() {
        AssetPresence::Partial { have } => have,
        other => panic!("expected a partial file, got {other:?}"),
    };
    assert!(held >= have && held < size as u64);

    let (oa, ob) = {
        let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
        (ra.unwrap(), rb.unwrap())
    };
    assert_eq!(oa.bytes_sent, size as u64 - held);
    assert_eq!(ob.assets_received, vec![r.hash]);
    assert_eq!(b.assets.bytes(&r.hash), Some(data));
    assert_eq!(b.assets.bytes_written.load(Ordering::SeqCst), size as u64);
}

#[tokio::test(start_paused = true)]
async fn link_cut_after_every_frame_of_a_transfer_resumes_cleanly() {
    let make = || {
        let a = Node::new(1);
        let b = Node::new(2);
        let data = bytes(49, 12 * CHUNK + 345);
        let r = a.assets.add_file(data.clone(), "f.bin");
        a.store.create_file("file", r.clone());
        (a, b, r, data)
    };
    let (a, b, _, _) = make();
    let (ra, rb, cut) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
    ra.unwrap();
    rb.unwrap();
    let total = cut.frames();
    assert!(total > 30, "{total}");

    for budget in 0..=total {
        // Case: a 12,345-byte file; the link dies after `budget` frames; then an uncut
        //       session runs.
        // Expected: neither session side errors; B never holds a wrong or oversized file; in
        //           the end B has the complete, verified file having written each byte
        //           exactly once (12,345 bytes, no verification failure).
        let (a, b, r, data) = make();
        let opts = LinkOptions {
            frame_budget: Some(budget),
            ..LinkOptions::default()
        };
        let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), opts).await;
        ra.unwrap_or_else(|e| panic!("budget {budget}, a: {e}"));
        rb.unwrap_or_else(|e| panic!("budget {budget}, b: {e}"));
        match b.assets.presence(&r.hash).unwrap() {
            AssetPresence::Missing => {}
            AssetPresence::Partial { have } => assert!(have <= r.size, "budget {budget}"),
            AssetPresence::Full { size } => assert_eq!(size, r.size, "budget {budget}"),
        }
        assert!(!b.claims.is_claimed(&r.hash), "budget {budget}");
        let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
        ra.unwrap();
        rb.unwrap();
        assert_eq!(b.assets.bytes(&r.hash), Some(data), "budget {budget}");
        assert_eq!(
            b.assets.bytes_written.load(Ordering::SeqCst),
            r.size,
            "budget {budget}"
        );
        assert_eq!(b.assets.verify_failures.load(Ordering::SeqCst), 0, "budget {budget}");
        assert_eq!(a.store.all_records(), b.store.all_records(), "budget {budget}");
    }
}

#[tokio::test(start_paused = true)]
async fn favorite_that_is_purged_releases_its_file_from_the_wanted_list() {
    // Case: A has a file favorite; B never downloaded the file (downloads off). A then
    //       deletes and purges the favorite; B syncs again with downloads on.
    // Expected: B holds only the tombstone and does not request the file.
    let a = Node::new(1);
    let b = Node::new(2);
    let r = a.assets.add_file(bytes(50, 3_000), "f.bin");
    let id = a.store.create_file("file", r.clone());
    let no_dl = SessionConfig {
        download_assets: false,
        ..until_idle()
    };
    let (x, y, _) = sync_with(&a, &b, until_idle(), no_dl, LinkOptions::default()).await;
    x.unwrap();
    y.unwrap();
    a.store.delete(&id).unwrap();
    a.store.purge(&id).unwrap();
    let (ra, rb, _) = sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default()).await;
    let (oa, ob) = (ra.unwrap(), rb.unwrap());
    assert!(b.store.favorite(&id).unwrap().purged);
    assert_eq!(oa.bytes_sent, 0);
    assert!(ob.assets_received.is_empty() && ob.assets_unavailable.is_empty());
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
}

#[tokio::test(start_paused = true)]
async fn store_without_library_link_wants_only_explicit_files() {
    // Case (testkit policy check): B uses an asset store that is not linked to its library
    //       (stands in for the phone policy: big files only on request). A has a file favorite.
    // Expected: the record arrives, the file is not downloaded and wanted() is empty; after
    //           an explicit want the next session downloads it.
    let a = Node::new(1);
    let mut b = Node::new(2);
    b.assets = MemAssets::new();
    let data = bytes(51, 2_000);
    let r = a.assets.add_file(data.clone(), "f.bin");
    let id = a.store.create_file("file", r.clone());
    sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default())
        .await
        .0
        .unwrap();
    assert!(b.store.favorite(&id).is_some());
    assert_eq!(b.assets.wanted().unwrap(), vec![]);
    assert_eq!(b.assets.presence(&r.hash).unwrap(), AssetPresence::Missing);
    b.assets.want(r.hash, r.size);
    sync_with(&a, &b, until_idle(), until_idle(), LinkOptions::default())
        .await
        .0
        .unwrap();
    assert_eq!(b.assets.bytes(&r.hash), Some(data));
    assert_eq!(b.store.current_seq().unwrap(), 1);
}
