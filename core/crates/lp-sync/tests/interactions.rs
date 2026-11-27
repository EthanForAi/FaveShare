//! Feature interactions in the session: clipboard sharing × Teams × invites (a device added
//! a moment ago) × removal / leaving, leaving × in-flight sync and transfers, and withdrawn /
//! re-shared favorites × clipboard files.
//!
//! The authority here derives people from the membership log itself (the rules of
//! `lp_model::people`), so a device added during the handshake is seen as whoever the log
//! says. Anna = device 1 (founder) and her device 2; Ben = device 3. Time is paused.
#![cfg(feature = "testkit")]

mod common;

use common::*;
use lp_model::ids::Key32;
use lp_model::{
    AssetHash, ClipOffer, ClipSource, CoreError, DeviceId, DeviceKind, FavoriteKind,
    GroupAuthority, Hlc, MemberEntry, MemberOp, People, RecordId, SyncStore, Visibility,
};
use lp_sync::testkit::{link_with, LinkOptions};
use lp_sync::{run_session, CancelToken, EndReason, Message, SessionCtx, SessionMode};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

const ANNA: DeviceId = DeviceId([1; 16]);
const BEN: DeviceId = DeviceId([3; 16]);

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}

// ---------- an authority that follows the log ----------

/// Accepts every new entry; membership and people follow the log (`lp_model::people` rules:
/// `person: None` = the author's person, `Some(d)` with d = the device = a new person,
/// `Some(p)` = person p).
struct LogAuthority;

fn derive(log: &[MemberEntry]) -> People {
    let mut persons: BTreeMap<DeviceId, DeviceId> = BTreeMap::new();
    let mut founder = None;
    for e in log {
        if let MemberOp::Add { device, person, .. } = &e.op {
            let founder = *founder.get_or_insert(*device);
            let p = match person {
                Some(p) => *p,
                None => persons.get(&e.author).copied().unwrap_or(founder),
            };
            persons.insert(*device, p);
        }
    }
    match founder {
        Some(f) => People::new(persons, BTreeMap::new(), f),
        None => People::single(),
    }
}

impl GroupAuthority for LogAuthority {
    fn accept_members(&self, local: &[MemberEntry], incoming: &[MemberEntry]) -> Vec<MemberEntry> {
        let mut seen: BTreeSet<_> = local.iter().map(|e| e.id).collect();
        incoming.iter().filter(|e| seen.insert(e.id)).cloned().collect()
    }
    fn is_member(&self, log: &[MemberEntry], device: &DeviceId) -> bool {
        let mut member = false;
        for e in log {
            match &e.op {
                MemberOp::Add { device: d, .. } if d == device => member = true,
                MemberOp::Remove { device: d } if d == device => member = false,
                _ => {}
            }
        }
        member
    }
    fn people(&self, log: &[MemberEntry]) -> People {
        derive(log)
    }
    fn group_config(&self) -> Option<Vec<u8>> {
        None
    }
    fn apply_group_config(&self, _blob: &[u8]) -> lp_model::Result<bool> {
        Ok(false)
    }
}

/// `Add` of `device` written by `author`, for `person`.
fn add(n: u8, device: DeviceId, author: DeviceId, person: Option<DeviceId>) -> MemberEntry {
    MemberEntry {
        id: rid(100 + n),
        op: MemberOp::Add {
            device,
            name: format!("device {n}"),
            kind: DeviceKind::Iphone,
            sign_pub: Key32([n; 32]),
            dh_pub: Key32([n; 32]),
            person,
        },
        author,
        hlc: Hlc::new(n as u64, 0),
        sig: vec![],
    }
}

fn remove(n: u8, device: DeviceId, author: DeviceId) -> MemberEntry {
    MemberEntry {
        id: rid(100 + n),
        op: MemberOp::Remove { device },
        author,
        hlc: Hlc::new(n as u64, 0),
        sig: vec![],
    }
}

/// Anna founded the team (1), added her phone (2) and Ben as a new person (3).
fn base_log() -> Vec<MemberEntry> {
    vec![
        add(1, ANNA, ANNA, None),
        add(2, dev(2), ANNA, Some(ANNA)),
        add(3, BEN, ANNA, Some(BEN)),
    ]
}

// ---------- clipboard store ----------

#[derive(Default)]
struct Clips {
    offers: Mutex<Vec<ClipOffer>>,
    received: Mutex<Vec<ClipOffer>>,
    files: Mutex<BTreeSet<AssetHash>>,
    calls: Mutex<usize>,
}

impl ClipSource for Clips {
    fn clip_offers(&self) -> lp_model::Result<Vec<ClipOffer>> {
        *self.calls.lock().unwrap() += 1;
        Ok(self.offers.lock().unwrap().clone())
    }
    fn receive_clips(&self, _from: &DeviceId, offers: &[ClipOffer]) -> lp_model::Result<usize> {
        self.received.lock().unwrap().extend_from_slice(offers);
        Ok(offers.len())
    }
    fn is_clip_file(&self, hash: &AssetHash) -> lp_model::Result<bool> {
        Ok(self.files.lock().unwrap().contains(hash))
    }
}

fn offer(id: u8, text: &str) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::Text,
        text: Some(text.into()),
        file_name: None,
        mime: None,
        size: Some(text.len() as u64),
        hash: None,
        copied_at_ms: 1,
        origin: ANNA,
        thumb: None,
    }
}

fn clips_frames(msgs: &[Message]) -> usize {
    msgs.iter()
        .filter(|m| matches!(m, Message::Clips { .. }))
        .count()
}

/// Anna's device 1 with `log`, a clipboard store offering one clip, and a session against a
/// hand-driven device `peer`.
struct Setup {
    node: Node,
    clips: Arc<Clips>,
    d: Driven,
}

fn setup(log: Vec<MemberEntry>, peer: u8) -> Setup {
    let node = Node::new(1);
    node.store.append_members(&log).unwrap();
    let clips = Arc::new(Clips::default());
    *clips.offers.lock().unwrap() = vec![offer(1, "anna's copy")];
    let ((atx, arx), (ptx, prx), cut) = link_with(LinkOptions::default());
    let cancel = CancelToken::new();
    let ctx = SessionCtx {
        authority: Arc::new(LogAuthority),
        clips: Some(clips.clone()),
        ..node.ctx_for(dev(peer), test_config(SessionMode::Persistent), cancel.clone())
    };
    let control = ctx.control.clone();
    let session = tokio::spawn(run_session(atx, arx, ctx));
    let d = Driven {
        session,
        peer: RawPeer {
            dev: dev(peer),
            tx: ptx,
            rx: prx,
            cut,
            version: 2,
        },
        cancel,
        control,
    };
    Setup { node, clips, d }
}

/// The peer's handshake with `entries` as its membership log; returns everything the session
/// sends until it goes quiet after the catch-up.
async fn handshake_with(d: &mut Driven, entries: Vec<MemberEntry>) -> Vec<Message> {
    let mut seen = Vec::new();
    d.peer.send(d.peer.hello(1, 2)).await;
    d.peer.send(Message::Members { entries }).await;
    d.peer.send(Message::GroupConfig { blob: None }).await;
    d.peer.send(Message::SyncState { need_full: false }).await;
    let (first, skipped) = d
        .peer
        .until(|m| matches!(m, Message::Records { .. }).then(|| m.clone()))
        .await;
    seen.extend(skipped);
    if let Message::Records { last_seq, .. } = &first {
        d.peer.send(Message::Ack { seq: *last_seq }).await;
    }
    seen.push(first);
    d.peer
        .send(Message::Records {
            records: vec![],
            last_seq: 0,
            more: false,
        })
        .await;
    seen.extend(d.peer.until_quiet().await);
    seen
}

// =====================================================================================
// clipboard × invites × Teams
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn clip_not_sent_to_teammate_invited_a_moment_ago() {
    // Case: Ben (3) invited Cara (5) as a new person a moment ago; Anna's device 1 has not
    //       seen that Add yet. Cara's device connects and its handshake carries the Add.
    // Expected: device 1 accepts the entry (its log now has 4 entries), treats 5 as another
    //           person: no clips frame at all, and its clipboard store is never asked.
    let mut s = setup(base_log(), 5);
    let mut log = base_log();
    log.push(add(5, dev(5), BEN, Some(dev(5))));
    let seen = handshake_with(&mut s.d, log).await;
    s.d.control.clips_changed.notify_one();
    let more = s.d.peer.until_quiet().await;
    assert_eq!(clips_frames(&seen) + clips_frames(&more), 0);
    assert_eq!(*s.clips.calls.lock().unwrap(), 0);
    assert_eq!(s.node.store.membership_log().unwrap().len(), 4);
    s.d.cancel.cancel();
    let _ = s.d.session.await;
}

#[tokio::test(start_paused = true)]
async fn clip_not_sent_to_new_person_my_own_device_invited_a_moment_ago() {
    // Case: Anna's phone (2) invited Dan (6) as a new person ("invite as new person", not as
    //       my device); device 1 learns it in Dan's handshake.
    // Expected: no clips frame; the clipboard store is never asked.
    let mut s = setup(base_log(), 6);
    let mut log = base_log();
    log.push(add(6, dev(6), dev(2), Some(dev(6))));
    let seen = handshake_with(&mut s.d, log).await;
    assert_eq!(clips_frames(&seen), 0);
    assert_eq!(*s.clips.calls.lock().unwrap(), 0);
    s.d.cancel.cancel();
    let _ = s.d.session.await;
}

#[tokio::test(start_paused = true)]
async fn clip_sent_to_my_device_added_a_moment_ago() {
    // Case: Anna's phone (2) added Anna's new iPad (7) as her device a moment ago, once with
    //       an explicit person (Some(Anna)) and once the pre-teams way (person None, author 2).
    // Expected: device 1 sends the iPad exactly one clips frame with Anna's clip.
    for (label, person) in [("as my device", Some(ANNA)), ("pre-teams entry", None)] {
        let mut s = setup(base_log(), 7);
        let mut log = base_log();
        log.push(add(7, dev(7), dev(2), person));
        let seen = handshake_with(&mut s.d, log).await;
        let frames: Vec<_> = seen
            .iter()
            .filter_map(|m| match m {
                Message::Clips { clips } => Some(clips.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(frames, vec![vec![offer(1, "anna's copy")]], "{label}");
        s.d.cancel.cancel();
        let _ = s.d.session.await;
    }
}

#[tokio::test(start_paused = true)]
async fn clips_from_a_teammate_invited_a_moment_ago_are_ignored() {
    // Case: Cara (5, new person invited by Ben) sends a clips frame after her handshake.
    // Expected: nothing reaches Anna's clipboard store; the session continues (PeerBye).
    let mut s = setup(base_log(), 5);
    let mut log = base_log();
    log.push(add(5, dev(5), BEN, Some(dev(5))));
    handshake_with(&mut s.d, log).await;
    s.d.peer
        .send(Message::Clips {
            clips: vec![ClipOffer {
                origin: dev(5),
                ..offer(9, "cara's")
            }],
        })
        .await;
    s.d.peer.send(Message::Bye).await;
    assert_eq!(s.d.session.await.unwrap().unwrap().reason, EndReason::PeerBye);
    assert_eq!(*s.clips.received.lock().unwrap(), vec![]);
}

// =====================================================================================
// clipboard × removal / leaving
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn clip_not_sent_to_my_device_after_it_was_removed() {
    // Case: Anna removed her phone (2) earlier; the phone (still holding the old log) connects.
    // Expected: Err(NotMember) during the handshake; the phone never sees a clips frame or a
    //           records batch; the clipboard store is never asked.
    let mut log = base_log();
    log.push(remove(8, dev(2), ANNA));
    let mut s = setup(log, 2);
    s.d.peer.send(s.d.peer.hello(1, 2)).await;
    s.d.peer
        .send(Message::Members {
            entries: base_log(),
        })
        .await;
    let mut seen = Vec::new();
    while let Some(m) = s.d.peer.recv().await {
        seen.push(m);
    }
    assert_eq!(s.d.session.await.unwrap(), Err(CoreError::NotMember));
    assert_eq!(clips_frames(&seen), 0);
    assert!(!seen.iter().any(|m| matches!(m, Message::Records { .. })));
    assert_eq!(*s.clips.calls.lock().unwrap(), 0);
}

#[tokio::test(start_paused = true)]
async fn clip_not_sent_to_my_device_removed_during_the_session() {
    // Case: a running session between Anna's 1 and her phone 2. Anna removes the phone on
    //       device 1 and, at the same moment, copies something new (both wakes at once).
    // Expected: the removal is handled first: device 1 sends members, group_config and bye,
    //           the session ends with Err(NotMember), and the new clip is never sent.
    let mut s = setup(base_log(), 2);
    let seen = handshake_with(&mut s.d, base_log()).await;
    assert_eq!(clips_frames(&seen), 1);
    s.node
        .store
        .append_members(&[remove(8, dev(2), ANNA)])
        .unwrap();
    *s.clips.offers.lock().unwrap() = vec![offer(1, "anna's copy"), offer(2, "after removal")];
    s.d.control.membership_changed.notify_one();
    s.d.control.clips_changed.notify_one();
    let mut tail = Vec::new();
    while let Some(m) = s.d.peer.recv().await {
        tail.push(m);
    }
    assert_eq!(s.d.session.await.unwrap(), Err(CoreError::NotMember));
    let names: Vec<&str> = tail.iter().map(Message::type_name).collect();
    assert_eq!(names, vec!["members", "group_config", "bye"]);
}

#[tokio::test(start_paused = true)]
async fn clips_stop_when_my_device_learns_it_was_removed_mid_session() {
    // Case: during a session with Anna's phone (2), the phone pushes a log in which Anna's
    //       device 1 was removed (by device 2: this device "left" from the user's view).
    //       History changes at the same moment (the clips wake is handled before the
    //       peer's queued members frame).
    // Expected: the session ends with RemovedFromGroup, one RemovedFromGroup event is
    //           emitted; bye is the last frame (nothing follows the removal). A clips frame
    //           sent before the members frame was read holds only Anna's clip and went to
    //           Anna's own phone, which is still her device (no other person involved).
    let mut s = setup(base_log(), 2);
    handshake_with(&mut s.d, base_log()).await;
    let mut log = base_log();
    log.push(remove(9, ANNA, dev(2)));
    *s.clips.offers.lock().unwrap() = vec![offer(1, "anna's copy"), offer(3, "late")];
    s.d.peer.send(Message::Members { entries: log }).await;
    s.d.control.clips_changed.notify_one();
    let mut tail = Vec::new();
    while let Some(m) = s.d.peer.recv().await {
        tail.push(m);
    }
    let out = s.d.session.await.unwrap().unwrap();
    assert_eq!(out.reason, EndReason::RemovedFromGroup);
    assert_eq!(tail.last(), Some(&Message::Bye));
    for m in &tail {
        if let Message::Clips { clips } = m {
            assert!(clips.iter().all(|o| o.origin == ANNA), "{clips:?}");
        }
    }
    assert_eq!(
        count_events(&s.node, |e| *e == lp_model::CoreEvent::RemovedFromGroup),
        1
    );
}

// =====================================================================================
// leaving / removal × in-flight sync and transfers
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn removed_mid_download_keeps_the_partial_file_and_the_records_already_received() {
    // Case: device 1 downloads a 200,000-byte file from its peer (Anna's phone 2): the phone
    //       sent the record and the first 64 KiB chunk; then the phone pushes a log that
    //       removes device 1.
    // Expected: the session ends with RemovedFromGroup; the favorite stays in device 1's
    //           store; the file is Partial{65,536} (kept for a later resume, nothing
    //           corrupt), not Full.
    let mut s = setup(base_log(), 2);
    handshake_with(&mut s.d, base_log()).await;
    let data = bytes(5, 200_000);
    let hash = lp_sync::testkit::hash_bytes(&data);
    let asset = lp_model::AssetRef {
        hash,
        size: data.len() as u64,
        mime: "application/pdf".into(),
        filename: "plan.pdf".into(),
        thumb: None,
        info: None,
        thumb_size: None,
    };
    let rec = lp_model::FavoriteRecord::new(
        rid(40),
        FavoriteKind::File,
        dev(2),
        Hlc::new(50, 0),
        "plan".into(),
        None,
        Some(asset),
        None,
    );
    s.d.peer
        .send(Message::Records {
            records: vec![lp_model::SyncRecord::Favorite(rec)],
            last_seq: 1,
            more: false,
        })
        .await;
    let (want, _) = s
        .d
        .peer
        .until(|m| match m {
            Message::AssetWant { hash: h, offset } if *h == hash => Some(*offset),
            _ => None,
        })
        .await;
    assert_eq!(want, 0);
    s.d.peer
        .send(Message::AssetChunk {
            hash,
            offset: 0,
            data: data[..65_536].to_vec(),
        })
        .await;
    let mut log = base_log();
    log.push(remove(9, ANNA, dev(2)));
    s.d.peer.send(Message::Members { entries: log }).await;
    while s.d.peer.recv().await.is_some() {}
    let out = s.d.session.await.unwrap().unwrap();
    assert_eq!(out.reason, EndReason::RemovedFromGroup);
    assert!(s.node.store.favorite(&rid(40)).is_some_and(|f| f.is_live()));
    use lp_model::AssetStore;
    assert_eq!(
        s.node.assets.presence(&hash).unwrap(),
        lp_model::AssetPresence::Partial { have: 65_536 }
    );
}

#[tokio::test(start_paused = true)]
async fn a_device_that_leaves_mid_upload_gets_no_more_chunks() {
    // Case: device 1 serves a 300,000-byte favorite file to Anna's phone (2); after the first
    //       chunk arrives, the phone is removed on device 1 (local membership change).
    // Expected: the session ends with Err(NotMember); after the bye no chunk follows; the
    //           file and favorite on device 1 are untouched.
    let mut s = setup(base_log(), 2);
    let data = bytes(6, 300_000);
    let file = s.node.assets.add_file(data.clone(), "big.mov");
    let id = s.node.store.create_file("big", file.clone());
    handshake_with(&mut s.d, base_log()).await;
    s.d.peer
        .send(Message::AssetWant {
            hash: file.hash,
            offset: 0,
        })
        .await;
    s.d.peer
        .until(|m| matches!(m, Message::AssetChunk { .. }).then_some(()))
        .await;
    s.node
        .store
        .append_members(&[remove(8, dev(2), ANNA)])
        .unwrap();
    s.d.control.membership_changed.notify_one();
    let mut tail = Vec::new();
    while let Some(m) = s.d.peer.recv().await {
        tail.push(m);
    }
    assert_eq!(s.d.session.await.unwrap(), Err(CoreError::NotMember));
    let bye = tail.iter().position(|m| *m == Message::Bye).expect("bye");
    assert_eq!(bye, tail.len() - 1, "{:?}", tail.iter().map(Message::type_name).collect::<Vec<_>>());
    assert_eq!(s.node.assets.bytes(&file.hash), Some(data));
    assert!(s.node.store.favorite(&id).is_some_and(|f| f.is_live()));
}

// =====================================================================================
// withdrawn / re-shared favorites × clipboard files
// =====================================================================================

fn team(n: &[u8]) -> Vec<Node> {
    let people = People::new(
        BTreeMap::from([
            (dev(1), ANNA),
            (dev(2), ANNA),
            (dev(3), BEN),
            (dev(5), BEN),
            (dev(4), dev(4)),
        ]),
        BTreeMap::new(),
        ANNA,
    );
    n.iter()
        .map(|&i| {
            let node = Node::new(i);
            node.auth.set_people(people.clone());
            node
        })
        .collect()
}

/// Whether `asker` gets `hash` from `server` in one session.
async fn served(server: &Node, asker: &Node, hash: AssetHash, size: u64) -> bool {
    asker.assets.want(hash, size);
    let (_, o) = sync(server, asker).await;
    let got = asker.assets.bytes(&hash).is_some();
    assert_eq!(o.assets_unavailable.contains(&hash), !got);
    got
}

#[tokio::test(start_paused = true)]
async fn clip_file_of_a_favorite_made_private_again_is_refused_to_teammates_until_reshared() {
    // Case: Anna's device 1 copied a file that is also a Team favorite (clipboard file and
    //       favorite share the bytes). Ben asks for it: (a) while shared, (b) after Anna made
    //       the favorite private again, (c) after she shared it again. Anna's phone asks in (b).
    // Expected: (a) served, (b) refused to Ben but served to Anna's phone, (c) served to Ben.
    let mut nodes = team(&[1, 2, 3]);
    let data = bytes(8, 20_000);
    let file = nodes[0].assets.add_file(data, "menu.pdf");
    let c = Arc::new(Clips::default());
    c.files.lock().unwrap().insert(file.hash);
    nodes[0].clips = Some(c);
    let fav = nodes[0].store.create_file("menu", file.clone());
    nodes[0].store.set_visibility(&fav, Visibility::Team).unwrap();
    let (a1, rest) = nodes.split_first().unwrap();
    let (a2, b) = (&rest[0], &rest[1]);
    assert!(served(a1, b, file.hash, file.size).await, "(a) shared");

    a1.store.set_visibility(&fav, Visibility::Private(ANNA)).unwrap();
    let b2 = &team(&[3])[0];
    assert!(!served(a1, b2, file.hash, file.size).await, "(b) Ben");
    assert!(served(a1, a2, file.hash, file.size).await, "(b) Anna's phone");

    a1.store.set_visibility(&fav, Visibility::Team).unwrap();
    let b3 = &team(&[3])[0];
    assert!(served(a1, b3, file.hash, file.size).await, "(c) reshared");
}

#[tokio::test(start_paused = true)]
async fn a_teammate_keeps_his_clipboard_copy_of_a_withdrawn_file_for_his_own_devices_only() {
    // Case: Ben received a Team favorite's file, then Anna made it private (Ben keeps a
    //       withdrawn copy, the bytes stay); Ben had copied that file, so it is a clipboard
    //       file on his device 3. His second device (5) and Cara (4) ask Ben's device for it.
    // Expected: served to Ben's own device 5 (it is his clipboard), refused to Cara.
    let mut nodes = team(&[1, 3, 5, 4]);
    let file = nodes[0].assets.add_file(bytes(9, 9_000), "plan.pdf");
    let fav = nodes[0].store.create_file("plan", file.clone());
    nodes[0].store.set_visibility(&fav, Visibility::Team).unwrap();
    sync(&nodes[0], &nodes[1]).await;
    assert!(nodes[1].assets.bytes(&file.hash).is_some());
    nodes[0]
        .store
        .set_visibility(&fav, Visibility::Private(ANNA))
        .unwrap();
    sync(&nodes[0], &nodes[1]).await;
    assert!(nodes[1].store.favorite(&fav).unwrap().hidden);
    let c = Arc::new(Clips::default());
    c.files.lock().unwrap().insert(file.hash);
    nodes[1].clips = Some(c);
    assert!(served(&nodes[1], &nodes[2], file.hash, file.size).await, "Ben's device 5");
    assert!(!served(&nodes[1], &nodes[3], file.hash, file.size).await, "Cara");
}

#[tokio::test(start_paused = true)]
async fn my_clips_never_reach_my_other_device_through_a_teammate() {
    // Case: Anna's 1 syncs with Ben's 3, then Ben's 3 syncs with Anna's 2 (Anna's devices
    //       never meet).
    // Expected: Anna's phone has no clip at all (a teammate never receives, so never relays).
    let mut nodes = team(&[1, 3, 2]);
    let stores: Vec<Arc<Clips>> = (0..3).map(|_| Arc::new(Clips::default())).collect();
    *stores[0].offers.lock().unwrap() = vec![offer(1, "anna's copy")];
    for (n, c) in nodes.iter_mut().zip(&stores) {
        n.clips = Some(c.clone());
    }
    sync(&nodes[0], &nodes[1]).await;
    sync(&nodes[1], &nodes[2]).await;
    assert_eq!(*stores[1].received.lock().unwrap(), vec![]);
    assert_eq!(*stores[2].received.lock().unwrap(), vec![]);
}
