//! Teams: what each person's devices receive (see `lp_model::people`).
//!
//! Anna has two devices (1, 2), Ben one (3), Cara one (4).

mod common;

use common::*;
use lp_model::{
    CoreError, DeviceId, Hlc, MemberEntry, MemberOp, People, RecordId, SyncStore, Visibility,
};
use lp_sync::testkit::LinkOptions;
use lp_sync::{SessionConfig, SessionMode};
use std::collections::BTreeMap;

const ANNA: DeviceId = DeviceId([1; 16]);
const BEN: DeviceId = DeviceId([3; 16]);

fn team() -> (Node, Node, Node, Node) {
    let persons = BTreeMap::from([
        (DeviceId([1; 16]), ANNA),
        (DeviceId([2; 16]), ANNA),
        (DeviceId([3; 16]), BEN),
        (DeviceId([4; 16]), DeviceId([4; 16])),
    ]);
    let people = People::new(persons, BTreeMap::new(), ANNA);
    let nodes = (Node::new(1), Node::new(2), Node::new(3), Node::new(4));
    for n in [&nodes.0, &nodes.1, &nodes.2, &nodes.3] {
        n.auth.set_people(people.clone());
    }
    nodes
}

/// The favorite as a device shows it: `None` if absent or only a withdrawn copy.
fn shown(n: &Node, id: &RecordId) -> Option<String> {
    n.store
        .favorite(id)
        .filter(|f| !f.hidden && !f.purged)
        .and_then(|f| f.body.value)
}

// Case: Anna (a1) has a private and a Team favorite; she syncs with Ben and her a2, Ben syncs with Cara; Ben edits the Team one.
// Expected: a2 shows the private body "anna only"; Ben and Cara show "for everyone" and hold no record at all of the
// private one; Ben's edit "edited by ben" reaches a2, whose private favorite is unchanged.
#[tokio::test(start_paused = true)]
async fn private_favorites_stay_with_their_person() {
    let (a1, a2, b, c) = team();
    let private = a1.store.create_text("mine", "anna only");
    let shared = a1.store.create_text("team", "for everyone");
    a1.store.set_visibility(&shared, Visibility::Team).unwrap();

    sync(&a1, &b).await;
    sync(&a1, &a2).await;
    sync(&b, &c).await; // Cara only meets Ben.

    assert_eq!(shown(&a2, &private).as_deref(), Some("anna only"));
    assert_eq!(shown(&b, &shared).as_deref(), Some("for everyone"));
    assert_eq!(shown(&c, &shared).as_deref(), Some("for everyone"));
    // Never shared: not even a withdrawn copy reaches anyone else.
    assert!(b.store.favorite(&private).is_none());
    assert!(c.store.favorite(&private).is_none());

    // Ben's edits to the shared favorite reach Anna; nothing of Anna's private one leaks back.
    b.store.set_body(&shared, "edited by ben").unwrap();
    sync(&b, &a2).await;
    assert_eq!(shown(&a2, &shared).as_deref(), Some("edited by ben"));
    assert_eq!(shown(&a2, &private).as_deref(), Some("anna only"));
}

// Case: a Team favorite "v1" reaches Ben and Cara; Anna makes it Private and syncs with Ben; Cara (stale) syncs with Ben; Anna edits to "v2" and shares again.
// Expected: Ben keeps a hidden copy with empty title and body None; after Cara meets Ben both copies are hidden and
// Anna still shows "v1"; after re-sharing Ben and Cara both show "v2".
#[tokio::test(start_paused = true)]
async fn making_private_withdraws_copies_and_sharing_again_restores_them() {
    let (a1, _a2, b, c) = team();
    let id = a1.store.create_text("price list", "v1");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    sync(&b, &c).await;
    assert_eq!(shown(&c, &id).as_deref(), Some("v1"));

    a1.store
        .set_visibility(&id, Visibility::Private(ANNA))
        .unwrap();
    sync(&a1, &b).await;
    let wb = b.store.favorite(&id).unwrap();
    assert!(wb.hidden, "Ben keeps only a withdrawn copy");
    assert_eq!(wb.title.value, "");
    assert_eq!(wb.body.value, None);

    // Cara still has the old shared copy and meets only Ben: she withdraws hers, and Ben does
    // not get the content back from her stale copy.
    sync(&c, &b).await;
    assert!(c.store.favorite(&id).unwrap().hidden);
    assert!(b.store.favorite(&id).unwrap().hidden);
    assert_eq!(shown(&a1, &id).as_deref(), Some("v1"));

    // Shared again: the content comes back everywhere.
    a1.store.set_body(&id, "v2").unwrap();
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    sync(&b, &c).await;
    assert_eq!(shown(&b, &id).as_deref(), Some("v2"));
    assert_eq!(shown(&c, &id).as_deref(), Some("v2"));
}

// Case: Anna has a private collection and a Team one ("Price lists"); syncs with Ben and a2; then makes "Price lists" Private.
// Expected: Ben has no private collection but has "Price lists"; a2 has "Anna's"; after the change Ben's copy is hidden with an empty name.
#[tokio::test(start_paused = true)]
async fn private_collections_stay_with_their_person() {
    let (a1, a2, b, _c) = team();
    let mine = a1.store.create_collection("Anna's", None);
    let ours = a1.store.create_collection("Price lists", None);
    a1.store
        .set_collection_visibility(&ours, Visibility::Team)
        .unwrap();
    sync(&a1, &b).await;
    sync(&a1, &a2).await;
    assert!(b.store.collection(&mine).is_none());
    assert_eq!(b.store.collection(&ours).unwrap().name.value, "Price lists");
    assert_eq!(a2.store.collection(&mine).unwrap().name.value, "Anna's");

    a1.store
        .set_collection_visibility(&ours, Visibility::Private(ANNA))
        .unwrap();
    sync(&a1, &b).await;
    let c = b.store.collection(&ours).unwrap();
    assert!(c.hidden && c.name.value.is_empty());
}

// Case: Anna has a private file and a Team file; Ben asks for both by hash during sync.
// Expected: Ben receives the Team file bytes, not the private file's; the private hash is in assets_unavailable.
#[tokio::test(start_paused = true)]
async fn files_are_served_only_to_people_who_may_see_them() {
    let (a1, _a2, b, _c) = team();
    let private_file = a1.assets.add_file(bytes(1, 300_000), "contract.pdf");
    let team_file = a1.assets.add_file(bytes(2, 200_000), "menu.pdf");
    a1.store.create_file("contract", private_file.clone());
    let shared = a1.store.create_file("menu", team_file.clone());
    a1.store.set_visibility(&shared, Visibility::Team).unwrap();
    // Ben somehow knows the private file's hash and asks for it.
    b.assets.want(private_file.hash, private_file.size);
    b.assets.want(team_file.hash, team_file.size);
    let (_, ob) = sync(&a1, &b).await;
    assert!(b.assets.bytes(&team_file.hash).is_some());
    assert!(b.assets.bytes(&private_file.hash).is_none());
    assert!(ob.assets_unavailable.contains(&private_file.hash));
}

// Case: Anna and Ben (synced once) both mark their cursors needs_full_reconcile and sync again.
// Expected: the session reports full_reconcile with purged_by_reconcile 0; Anna still shows her private favorite,
// Ben still has no copy of it, and Ben shows the shared one ("shared").
#[tokio::test(start_paused = true)]
async fn full_reconciliation_never_purges_private_records() {
    let (a1, _a2, b, _c) = team();
    let private = a1.store.create_text("mine", "anna only");
    let shared = a1.store.create_text("team", "shared");
    a1.store.set_visibility(&shared, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    // Both lose their cursors: full reconciliation. Ben's index lacks Anna's private record;
    // that must not look like a tombstone Ben collected.
    for (n, peer) in [(&a1, b.dev), (&b, a1.dev)] {
        let cur = n.store.current_seq().unwrap();
        n.store
            .set_peer_cursor(
                &peer,
                &lp_model::PeerCursor {
                    sent_acked_seq: cur,
                    last_seen: Hlc::ZERO,
                    needs_full_reconcile: true,
                },
            )
            .unwrap();
    }
    let (oa, _) = sync(&a1, &b).await;
    assert!(oa.full_reconcile);
    assert_eq!(oa.purged_by_reconcile, 0);
    assert_eq!(shown(&a1, &private).as_deref(), Some("anna only"));
    assert!(b.store.favorite(&private).is_none());
    assert_eq!(shown(&b, &shared).as_deref(), Some("shared"));
}

// Case: Anna's membership log has a PersonName entry; Ben only speaks protocol 1 (proto_min = proto_max = 1).
// Expected: Anna's session result is Err(CoreError::VersionMismatch) and Ben receives no favorites.
#[tokio::test(start_paused = true)]
async fn devices_without_team_support_are_refused_once_the_log_uses_teams() {
    let (a1, _a2, b, _c) = team();
    a1.store.add_member_entry(MemberEntry {
        id: RecordId::new(),
        op: MemberOp::PersonName {
            person: ANNA,
            name: "Anna".into(),
        },
        author: a1.dev,
        hlc: Hlc::new(1, 0),
        sig: Vec::new(),
    });
    let old = SessionConfig {
        proto_min: 1,
        proto_max: 1,
        ..test_config(SessionMode::UntilIdle)
    };
    let (ra, _rb, _) = sync_with(
        &a1,
        &b,
        test_config(SessionMode::UntilIdle),
        old,
        LinkOptions::default(),
    )
    .await;
    assert!(matches!(ra, Err(CoreError::VersionMismatch { .. })));
    assert!(b.store.favorites().is_empty());
}

/// A clipboard store that says one file is a clipboard file and offers nothing.
struct OneClipFile(lp_model::AssetHash);

impl lp_model::ClipSource for OneClipFile {
    fn clip_offers(&self) -> lp_model::Result<Vec<lp_model::ClipOffer>> {
        Ok(Vec::new())
    }
    fn receive_clips(
        &self,
        _from: &DeviceId,
        _offers: &[lp_model::ClipOffer],
    ) -> lp_model::Result<usize> {
        Ok(0)
    }
    fn is_clip_file(&self, hash: &lp_model::AssetHash) -> lp_model::Result<bool> {
        Ok(*hash == self.0)
    }
}

// Case: a file is marked as a clipboard file on a1; Ben and then a2 (Anna's other device) ask for it by hash.
// Expected: Ben gets no bytes and the hash is in assets_unavailable; a2 receives the bytes.
#[tokio::test(start_paused = true)]
async fn clipboard_files_are_served_to_my_own_devices_only() {
    let (mut a1, a2, b, _c) = team();
    let file = a1.assets.add_file(bytes(7, 120_000), "copied.mov");
    a1.clips = Some(std::sync::Arc::new(OneClipFile(file.hash)));
    // Ben knows the hash somehow and asks for it: refused.
    b.assets.want(file.hash, file.size);
    let (_, ob) = sync(&a1, &b).await;
    assert!(b.assets.bytes(&file.hash).is_none());
    assert!(ob.assets_unavailable.contains(&file.hash));
    // My other device gets it.
    a2.assets.want(file.hash, file.size);
    sync(&a1, &a2).await;
    assert!(a2.assets.bytes(&file.hash).is_some());
}
