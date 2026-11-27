//! Clipboard sharing in the session (`docs/protocol-sync.md` §3 `clips`): offers go only to
//! devices of the same person, offers are never sent back where they came from or twice,
//! clipboard files are served only to the same person's devices, and a teammate can neither
//! receive nor inject clips.
//!
//! Anna has two devices (1, 2), Ben one (3), Cara one (4). Time is paused.
#![cfg(feature = "testkit")]

mod common;

use common::*;
use lp_model::clips::CLIP_MAX_TEXT_BYTES;
use lp_model::{
    AssetHash, ClipOffer, ClipSource, CoreError, DeviceId, FavoriteKind, People, RecordId,
    Visibility, MAX_FRAME_BYTES,
};
use lp_sync::{Message, SessionMode};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const ANNA: DeviceId = DeviceId([1; 16]);
const BEN: DeviceId = DeviceId([3; 16]);
const CARA: DeviceId = DeviceId([4; 16]);

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}

fn people() -> People {
    People::new(
        BTreeMap::from([(dev(1), ANNA), (dev(2), ANNA), (dev(3), BEN), (dev(4), CARA)]),
        BTreeMap::new(),
        ANNA,
    )
}

/// An in-memory clipboard store that records what the session does with it.
#[derive(Default)]
struct MemClips {
    offers: Mutex<Vec<ClipOffer>>,
    received: Mutex<Vec<(DeviceId, Vec<ClipOffer>)>>,
    files: Mutex<BTreeSet<AssetHash>>,
    offer_calls: AtomicUsize,
    fail_offers: AtomicBool,
    fail_receive: AtomicBool,
}

impl MemClips {
    fn offering(offers: Vec<ClipOffer>) -> Arc<MemClips> {
        let c = MemClips::default();
        *c.offers.lock().unwrap() = offers;
        Arc::new(c)
    }
    fn set_offers(&self, offers: Vec<ClipOffer>) {
        *self.offers.lock().unwrap() = offers;
    }
    fn received(&self) -> Vec<(DeviceId, Vec<ClipOffer>)> {
        self.received.lock().unwrap().clone()
    }
    /// Every offer received, flattened, with the device that sent it.
    fn received_ids(&self) -> Vec<(DeviceId, RecordId)> {
        self.received()
            .into_iter()
            .flat_map(|(from, v)| v.into_iter().map(move |o| (from, o.id)))
            .collect()
    }
    fn calls(&self) -> usize {
        self.offer_calls.load(Ordering::SeqCst)
    }
}

impl ClipSource for MemClips {
    fn clip_offers(&self) -> lp_model::Result<Vec<ClipOffer>> {
        self.offer_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_offers.load(Ordering::SeqCst) {
            return Err(CoreError::Io("history unreadable".into()));
        }
        Ok(self.offers.lock().unwrap().clone())
    }
    fn receive_clips(&self, from: &DeviceId, offers: &[ClipOffer]) -> lp_model::Result<usize> {
        if self.fail_receive.load(Ordering::SeqCst) {
            return Err(CoreError::Db("disk full".into()));
        }
        self.received.lock().unwrap().push((*from, offers.to_vec()));
        Ok(offers.len())
    }
    fn is_clip_file(&self, hash: &AssetHash) -> lp_model::Result<bool> {
        Ok(self.files.lock().unwrap().contains(hash))
    }
}

fn text_offer(id: u8, origin: DeviceId, text: &str) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::Text,
        text: Some(text.into()),
        file_name: None,
        mime: None,
        size: Some(text.len() as u64),
        hash: None,
        copied_at_ms: 1_000,
        origin,
        thumb: None,
    }
}

fn file_offer(id: u8, origin: DeviceId, hash: AssetHash, thumb: Option<Vec<u8>>) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::File,
        text: None,
        file_name: Some("report.pdf".into()),
        mime: Some("application/pdf".into()),
        size: Some(10),
        hash: Some(hash),
        copied_at_ms: 1_000,
        origin,
        thumb,
    }
}

/// Four team devices, each with a clipboard store offering one text clip it copied.
fn team_with_clips() -> (Vec<Node>, Vec<Arc<MemClips>>) {
    let mut nodes = Vec::new();
    let mut clips = Vec::new();
    for n in 1..=4u8 {
        let mut node = Node::new(n);
        node.auth.set_people(people());
        let c = MemClips::offering(vec![text_offer(10 + n, dev(n), &format!("copied on {n}"))]);
        node.clips = Some(c.clone() as Arc<dyn ClipSource>);
        nodes.push(node);
        clips.push(c);
    }
    (nodes, clips)
}

// =====================================================================================
// who receives clips
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn clips_reach_exactly_the_same_persons_devices_for_every_pair() {
    // Case: every ordered pair (x, y) of the four team devices runs one session, each device
    //       offering one clip it copied.
    // Expected: y received x's clip (from x, exactly that one offer) iff x and y belong to
    //           the same person (only 1↔2, Anna's). For every other pair nothing is received
    //           AND neither side even asks its clipboard store for offers.
    for x in 0..4usize {
        for y in 0..4usize {
            if x == y {
                continue;
            }
            let (nodes, clips) = team_with_clips();
            sync(&nodes[x], &nodes[y]).await;
            let same = x < 2 && y < 2;
            let label = format!("{} → {}", x + 1, y + 1);
            if same {
                assert_eq!(
                    clips[y].received_ids(),
                    vec![(dev(x as u8 + 1), rid(11 + x as u8))],
                    "{label}"
                );
                assert_eq!(
                    clips[x].received_ids(),
                    vec![(dev(y as u8 + 1), rid(11 + y as u8))],
                    "{label} (other way)"
                );
            } else {
                assert_eq!(clips[y].received(), vec![], "{label}");
                assert_eq!(clips[x].received(), vec![], "{label} (other way)");
                assert_eq!((clips[x].calls(), clips[y].calls()), (0, 0), "{label}");
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_teammate_cannot_inject_clips() {
    // Case: Ben's device (3), in a hand-driven session with Anna's device 1, sends a clips
    //       frame claiming to be an offer copied on Anna's other device (origin 2).
    // Expected: Anna's clipboard store is never called (nothing received); the session goes
    //           on normally and ends with PeerBye.
    let mut a = Node::new(1);
    a.auth.set_people(people());
    let c = MemClips::offering(vec![text_offer(1, dev(1), "secret")]);
    a.clips = Some(c.clone());
    let mut d = drive(&a, 3, test_config(SessionMode::Persistent));
    d.peer.handshake_and_catch_up().await;
    d.peer
        .send(Message::Clips {
            clips: vec![text_offer(9, dev(2), "injected")],
        })
        .await;
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();
    assert_eq!(out.reason, lp_sync::EndReason::PeerBye);
    assert_eq!(c.received(), vec![]);
    assert_eq!(c.calls(), 0);
}

#[tokio::test(start_paused = true)]
async fn a_teammate_session_never_sends_a_clips_frame() {
    // Case: Anna's device 1 (offering a clip) in a hand-driven session with Ben's device 3;
    //       the clipboard History changes twice during the session.
    // Expected: no `clips` message at all among everything the session sends.
    let mut a = Node::new(1);
    a.auth.set_people(people());
    let c = MemClips::offering(vec![text_offer(1, dev(1), "secret")]);
    a.clips = Some(c.clone());
    let mut d = drive(&a, 3, test_config(SessionMode::Persistent));
    let first = d.peer.handshake_and_catch_up().await;
    assert!(matches!(first, Message::Records { .. }));
    let mut seen = d.peer.until_quiet().await;
    d.control.clips_changed.notify_one();
    seen.extend(d.peer.until_quiet().await);
    c.set_offers(vec![text_offer(2, dev(1), "more")]);
    d.control.clips_changed.notify_one();
    seen.extend(d.peer.until_quiet().await);
    assert!(
        !seen.iter().any(|m| matches!(m, Message::Clips { .. })),
        "{seen:?}"
    );
    assert_eq!(c.calls(), 0);
    d.cancel.cancel();
    let _ = d.session.await;
}

#[tokio::test(start_paused = true)]
async fn groups_without_teams_are_one_person() {
    // Case: (a) the authority knows no group (People::single); (b) a group from before teams:
    //       every device maps to the founder's person. Device 1 offers a clip; it syncs with 3.
    // Expected: in both, device 3 receives the clip (all devices are the same person).
    let legacy = People::new(
        BTreeMap::from([(dev(1), dev(1)), (dev(3), dev(1))]),
        BTreeMap::new(),
        dev(1),
    );
    for (label, p) in [("single", People::single()), ("before teams", legacy)] {
        let mut a = Node::new(1);
        let mut b = Node::new(3);
        a.auth.set_people(p.clone());
        b.auth.set_people(p);
        let ca = MemClips::offering(vec![text_offer(1, dev(1), "hello")]);
        let cb = MemClips::offering(vec![]);
        a.clips = Some(ca.clone());
        b.clips = Some(cb.clone());
        sync(&a, &b).await;
        assert_eq!(cb.received_ids(), vec![(dev(1), rid(1))], "{label}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_side_without_a_clipboard_store_neither_offers_nor_receives() {
    // Case: Anna's devices 1 (clipboard store offering one clip) and 2 (no clipboard store:
    //       `clips: None`, e.g. sharing not set up).
    // Expected: the session ends cleanly on both sides; 1 receives nothing; 2 has nothing to
    //           receive into (1's offer is ignored without an error).
    let (mut nodes, clips) = team_with_clips();
    nodes[1].clips = None;
    sync(&nodes[0], &nodes[1]).await;
    assert_eq!(clips[0].received(), vec![]);
    assert_eq!(clips[1].received(), vec![]);
    assert_eq!(clips[1].calls(), 0);
}

// =====================================================================================
// what is offered (hand-driven peer = Anna's device 2)
// =====================================================================================

/// Anna's device 1 with a clipboard store, in a session with a hand-driven device 2.
fn anna_driven(offers: Vec<ClipOffer>) -> (Node, Arc<MemClips>, Driven) {
    let mut a = Node::new(1);
    a.auth.set_people(people());
    let c = MemClips::offering(offers);
    a.clips = Some(c.clone());
    let d = drive(&a, 2, test_config(SessionMode::Persistent));
    (a, c, d)
}

fn clips_in(msgs: &[Message]) -> Vec<Vec<ClipOffer>> {
    msgs.iter()
        .filter_map(|m| match m {
            Message::Clips { clips } => Some(clips.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(start_paused = true)]
async fn offers_skip_the_peers_own_clips_and_too_long_text() {
    // Case: offers: a text copied on 1; a text copied on 2 (the peer itself); a text of
    //       exactly CLIP_MAX_TEXT_BYTES; one of CLIP_MAX_TEXT_BYTES + 1; a file offer (no
    //       text) copied on 1; a text relayed from Cara's device 4 (should not exist, but the
    //       session does not filter by origin person).
    // Expected: one clips frame, before the first records batch, with exactly: the text from
    //           1, the max-length text, the file offer and the relayed one, in that order.
    let max = "a".repeat(CLIP_MAX_TEXT_BYTES);
    let over = "b".repeat(CLIP_MAX_TEXT_BYTES + 1);
    let own = text_offer(1, dev(1), "from one");
    let peers = text_offer(2, dev(2), "from two");
    let at_max = text_offer(3, dev(1), &max);
    let too_long = text_offer(4, dev(1), &over);
    let file = file_offer(5, dev(1), AssetHash([5; 32]), None);
    let relayed = text_offer(6, dev(4), "relayed");
    let (_a, _c, mut d) = anna_driven(vec![
        own.clone(),
        peers,
        at_max.clone(),
        too_long,
        file.clone(),
        relayed.clone(),
    ]);
    d.peer.handshake(false).await;
    let (first, skipped) = d
        .peer
        .until(|m| matches!(m, Message::Records { .. }).then_some(()))
        .await;
    let _: () = first;
    assert_eq!(
        clips_in(&skipped),
        vec![vec![own, at_max, file, relayed]]
    );
    d.cancel.cancel();
    let _ = d.session.await;
}

// Case: a session starts with a text offer and a file offer without a preview; History then changes 4 times (no change, a new clip, the file's preview ready, no change).
// Expected: clips frames, in order: both offers once at start; nothing; only the new clip; only the file offer with its preview; nothing.
#[tokio::test(start_paused = true)]
async fn offers_are_sent_once_new_ones_on_change_and_again_only_when_a_preview_arrives() {
    let hash = AssetHash([7; 32]);
    let text = text_offer(1, dev(1), "first");
    let file_no_thumb = file_offer(2, dev(1), hash, None);
    let (_a, c, mut d) = anna_driven(vec![text.clone(), file_no_thumb.clone()]);
    d.peer.handshake(false).await;
    let ((), skipped) = d
        .peer
        .until(|m| matches!(m, Message::Records { .. }).then_some(()))
        .await;
    // Case: session start. Expected: both offers once.
    assert_eq!(clips_in(&skipped), vec![vec![text.clone(), file_no_thumb.clone()]]);
    d.peer.send(Message::Ack { seq: 0 }).await;
    d.peer
        .send(Message::Records {
            records: vec![],
            last_seq: 0,
            more: false,
        })
        .await;
    let quiet = d.peer.until_quiet().await;
    assert_eq!(clips_in(&quiet), Vec::<Vec<ClipOffer>>::new());

    // Case: History changed but the offers are the same. Expected: nothing re-sent.
    d.control.clips_changed.notify_one();
    assert_eq!(clips_in(&d.peer.until_quiet().await), Vec::<Vec<ClipOffer>>::new());

    // Case: a new clip. Expected: only the new one.
    let second = text_offer(3, dev(1), "second");
    c.set_offers(vec![text.clone(), file_no_thumb.clone(), second.clone()]);
    d.control.clips_changed.notify_one();
    assert_eq!(clips_in(&d.peer.until_quiet().await), vec![vec![second.clone()]]);

    // Case: the file's preview became ready. Expected: the file offer again, with it.
    let file_thumb = file_offer(2, dev(1), hash, Some(vec![1, 2, 3]));
    c.set_offers(vec![text.clone(), file_thumb.clone(), second.clone()]);
    d.control.clips_changed.notify_one();
    assert_eq!(clips_in(&d.peer.until_quiet().await), vec![vec![file_thumb.clone()]]);

    // Case: another change; the preview is still there. Expected: nothing re-sent.
    d.control.clips_changed.notify_one();
    assert_eq!(clips_in(&d.peer.until_quiet().await), Vec::<Vec<ClipOffer>>::new());
    d.cancel.cancel();
    let _ = d.session.await;
}

#[tokio::test(start_paused = true)]
async fn clips_received_from_the_peer_are_not_offered_back_to_it() {
    // Case: the peer (Anna's 2) sends offer 9 (copied on 2) and offer 8 (copied on a third
    //       device 5 and relayed by 2). Both then appear in device 1's offers (as a relay
    //       would offer them), and History changes.
    // Expected: device 1 stores both (received from 2, one call) and offers neither back to
    //           2: no clips frame.
    let (_a, c, mut d) = anna_driven(vec![]);
    d.peer.handshake_and_catch_up().await;
    d.peer.until_quiet().await;
    let from_peer = text_offer(9, dev(2), "copied on two");
    let relayed = text_offer(8, dev(5), "relayed by two");
    d.peer
        .send(Message::Clips {
            clips: vec![from_peer.clone(), relayed.clone()],
        })
        .await;
    d.peer.send(Message::Ping).await;
    d.peer.until_quiet().await;
    assert_eq!(c.received(), vec![(dev(2), vec![from_peer.clone(), relayed.clone()])]);
    c.set_offers(vec![from_peer, relayed]);
    d.control.clips_changed.notify_one();
    assert_eq!(clips_in(&d.peer.until_quiet().await), Vec::<Vec<ClipOffer>>::new());
    d.cancel.cancel();
    let _ = d.session.await;
}

#[tokio::test(start_paused = true)]
async fn large_offers_are_split_into_frames_of_at_most_half_the_frame_limit() {
    // Case: 10 text offers of CLIP_MAX_TEXT_BYTES each (each counts text + 512 bytes against a
    //       budget of MAX_FRAME_BYTES / 2 = 1 MiB).
    // Expected: frames of 3, 3, 3 and 1 offers, in order, every frame within MAX_FRAME_BYTES.
    let offers: Vec<ClipOffer> = (0..10u8)
        .map(|i| text_offer(i + 1, dev(1), &((b'a' + i) as char).to_string().repeat(CLIP_MAX_TEXT_BYTES)))
        .collect();
    let (_a, _c, mut d) = anna_driven(offers.clone());
    d.peer.handshake(false).await;
    let ((), skipped) = d
        .peer
        .until(|m| matches!(m, Message::Records { .. }).then_some(()))
        .await;
    let frames = clips_in(&skipped);
    assert_eq!(frames.iter().map(Vec::len).collect::<Vec<_>>(), vec![3, 3, 3, 1]);
    assert_eq!(frames.concat(), offers);
    for f in &frames {
        let len = Message::Clips { clips: f.clone() }.encode(2).unwrap().len();
        assert!(len <= MAX_FRAME_BYTES, "{len}");
    }
    d.cancel.cancel();
    let _ = d.session.await;
}

#[tokio::test(start_paused = true)]
async fn at_most_ten_thousand_clips_per_frame_are_accepted() {
    // Case: the peer sends exactly 10,000 offers in one frame, then (new session) 10,001.
    // Expected: 10,000 are passed to the clipboard store in one call; 10,001 end the session
    //           with Protocol("too many clips in one frame") and nothing is stored.
    for (n, ok) in [(10_000usize, true), (10_001, false)] {
        let (_a, c, mut d) = anna_driven(vec![]);
        d.peer.handshake_and_catch_up().await;
        let many: Vec<ClipOffer> = (0..n)
            .map(|i| ClipOffer {
                id: RecordId({
                    let mut b = [0u8; 16];
                    b[..8].copy_from_slice(&(i as u64).to_be_bytes());
                    b
                }),
                text: Some(String::new()),
                ..text_offer(0, dev(2), "")
            })
            .collect();
        d.peer.send_lossy(Message::Clips { clips: many }).await;
        if ok {
            d.peer.send(Message::Bye).await;
            let out = d.session.await.unwrap().unwrap();
            assert_eq!(out.reason, lp_sync::EndReason::PeerBye, "{n}");
            let got = c.received();
            assert_eq!(got.len(), 1, "{n}");
            assert_eq!(got[0].1.len(), n);
        } else {
            assert_eq!(
                d.session.await.unwrap(),
                Err(CoreError::Protocol("too many clips in one frame".into())),
                "{n}"
            );
            assert_eq!(c.received(), vec![]);
        }
    }
}

#[tokio::test(start_paused = true)]
async fn favorites_keep_syncing_while_the_clipboard_store_fails_and_clips_resume_after() {
    // Case: Anna's devices 1 and 2; device 1's clipboard store fails every call (clip_offers
    //       with Io, receive_clips with Db), device 2's works and offers its clip. Device 1 has
    //       a new favorite. They sync; then device 1's store works again; they sync again.
    // Expected: first session: both sides end cleanly, device 2 has the favorite, device 1
    //           stored no clip and device 2 got none. Second session: each receives the
    //           other's clip.
    let (nodes, clips) = team_with_clips();
    clips[0].fail_offers.store(true, Ordering::SeqCst);
    clips[0].fail_receive.store(true, Ordering::SeqCst);
    let fav = nodes[0].store.create_text("menu", "soup on friday");
    sync(&nodes[0], &nodes[1]).await;
    assert_eq!(
        nodes[1].store.favorite(&fav).and_then(|f| f.body.value).as_deref(),
        Some("soup on friday")
    );
    assert_eq!((clips[0].received(), clips[1].received()), (vec![], vec![]));
    clips[0].fail_offers.store(false, Ordering::SeqCst);
    clips[0].fail_receive.store(false, Ordering::SeqCst);
    sync(&nodes[0], &nodes[1]).await;
    assert_eq!(clips[1].received_ids(), vec![(dev(1), rid(11))]);
    assert_eq!(clips[0].received_ids(), vec![(dev(2), rid(12))]);
}

#[tokio::test(start_paused = true)]
async fn a_failing_clipboard_store_skips_one_round_and_the_session_goes_on() {
    // Case: (a) clip_offers fails at session start, then works again and History changes;
    //       (b) receive_clips fails for one clips frame from the peer, then works for the next.
    // Expected: (a) no clips frame at first, the session stays up, and after the change the
    //           offer goes out; (b) the failed frame is dropped, the session stays up, and the
    //           next frame is stored. Both sessions then end with PeerBye.
    let offer = text_offer(1, dev(1), "hello");
    let (_a, c, mut d) = anna_driven(vec![offer.clone()]);
    c.fail_offers.store(true, Ordering::SeqCst);
    d.peer.handshake_and_catch_up().await;
    assert_eq!(clips_in(&d.peer.until_quiet().await), Vec::<Vec<ClipOffer>>::new());
    c.fail_offers.store(false, Ordering::SeqCst);
    d.control.clips_changed.notify_one();
    assert_eq!(clips_in(&d.peer.until_quiet().await), vec![vec![offer]]);
    d.peer.send(Message::Bye).await;
    assert_eq!(
        d.session.await.unwrap().unwrap().reason,
        lp_sync::EndReason::PeerBye
    );

    let (_a, c, mut d) = anna_driven(vec![]);
    d.peer.handshake_and_catch_up().await;
    c.fail_receive.store(true, Ordering::SeqCst);
    d.peer
        .send(Message::Clips {
            clips: vec![text_offer(1, dev(2), "lost")],
        })
        .await;
    d.peer.send(Message::Ping).await;
    d.peer.until_quiet().await;
    c.fail_receive.store(false, Ordering::SeqCst);
    d.peer
        .send(Message::Clips {
            clips: vec![text_offer(2, dev(2), "kept")],
        })
        .await;
    d.peer.send(Message::Bye).await;
    assert_eq!(
        d.session.await.unwrap().unwrap().reason,
        lp_sync::EndReason::PeerBye
    );
    assert_eq!(c.received_ids(), vec![(dev(2), rid(2))]);
}

// =====================================================================================
// which files are served
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn clipboard_and_unused_files_are_served_by_person_and_use() {
    // Each row: who asks (device), whether the file is a clipboard file on the serving device,
    // which favorite (if any) uses it, whether the server has a clipboard store at all, and
    // whether the file must be served.
    #[derive(Clone, Copy, Debug)]
    enum Use {
        None,
        Private,
        Team,
    }
    let rows: [(&str, u8, bool, Use, bool, bool); 12] = [
        ("clip file → my other device", 2, true, Use::None, true, true),
        ("clip file → teammate", 3, true, Use::None, true, false),
        ("clip file → teammate 2", 4, true, Use::None, true, false),
        ("clip file, private favorite uses it → teammate", 3, true, Use::Private, true, false),
        ("clip file, private favorite uses it → my device", 2, true, Use::Private, true, true),
        // The bytes are already shared with the team through the favorite.
        ("clip file, team favorite uses it → teammate", 3, true, Use::Team, true, true),
        ("unused non-clip file → teammate", 3, false, Use::None, true, false),
        ("unused non-clip file → my other device", 2, false, Use::None, true, false),
        ("unused file, no clipboard store → my other device", 2, false, Use::None, false, false),
        ("private favorite's file → my other device", 2, false, Use::Private, true, true),
        ("private favorite's file → teammate", 3, false, Use::Private, true, false),
        ("team favorite's file → teammate", 4, false, Use::Team, false, true),
    ];
    for (label, asker, is_clip, used, has_store, served) in rows {
        let (nodes, _) = team_with_clips();
        let mut a = Node::new(1);
        a.auth.set_people(people());
        let file = a.assets.add_file(bytes(9, 70_000), "copied.mov");
        if has_store {
            let c = MemClips::offering(vec![]);
            if is_clip {
                c.files.lock().unwrap().insert(file.hash);
            }
            a.clips = Some(c);
        }
        match used {
            Use::None => {}
            Use::Private => {
                a.store.create_file("mine", file.clone());
            }
            Use::Team => {
                let id = a.store.create_file("shared", file.clone());
                a.store.set_visibility(&id, Visibility::Team).unwrap();
            }
        }
        let b = &nodes[asker as usize - 1];
        b.assets.want(file.hash, file.size);
        let (_, ob) = sync(&a, b).await;
        // Expected: the bytes arrive iff `served`; otherwise asset_unavailable for that hash.
        assert_eq!(b.assets.bytes(&file.hash).is_some(), served, "{label}");
        assert_eq!(
            ob.assets_unavailable.contains(&file.hash),
            !served,
            "{label}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn in_a_single_person_group_every_file_is_served() {
    // Case: no team information (People::single): an unused non-clip file and a clip file,
    //       asked for by device 3.
    // Expected: both are served (everyone is the same person; nothing to withhold).
    let mut a = Node::new(1);
    let b = Node::new(3);
    let unused = a.assets.add_file(bytes(1, 5_000), "a.bin");
    let clip = a.assets.add_file(bytes(2, 5_000), "b.bin");
    let c = MemClips::offering(vec![]);
    c.files.lock().unwrap().insert(clip.hash);
    a.clips = Some(c);
    b.assets.want(unused.hash, unused.size);
    b.assets.want(clip.hash, clip.size);
    let (_, ob) = sync(&a, &b).await;
    assert!(b.assets.bytes(&unused.hash).is_some());
    assert!(b.assets.bytes(&clip.hash).is_some());
    assert_eq!(ob.assets_unavailable, vec![]);
}
