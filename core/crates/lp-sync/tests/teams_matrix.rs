//! Teams case matrix (`docs/protocol-sync.md` §2.7): what each person's devices hold after
//! sync for every kind of visibility, sharing changed in both directions, sharing changed
//! concurrently with edits, files, and full reconciliation.
//!
//! Anna owns devices 1 and 2, Ben device 3, Cara device 4.
#![cfg(feature = "testkit")]

mod common;

use common::*;
use lp_model::{
    AssetPresence, AssetStore, CoreEvent, DeviceId, Hlc, People, PeerCursor, RecordId,
    SyncRecord, SyncStore, Visibility,
};
use lp_sync::{Message, SessionMode};
use std::collections::BTreeMap;

const ANNA: DeviceId = DeviceId([1; 16]);
const BEN: DeviceId = DeviceId([3; 16]);
const CARA: DeviceId = DeviceId([4; 16]);

fn people() -> People {
    let persons = BTreeMap::from([
        (DeviceId([1; 16]), ANNA),
        (DeviceId([2; 16]), ANNA),
        (BEN, BEN),
        (CARA, CARA),
    ]);
    People::new(persons, BTreeMap::new(), ANNA)
}

/// (Anna's Mac, Anna's phone, Ben's device, Cara's device).
fn team() -> (Node, Node, Node, Node) {
    let nodes = (Node::new(1), Node::new(2), Node::new(3), Node::new(4));
    for n in [&nodes.0, &nodes.1, &nodes.2, &nodes.3] {
        n.auth.set_people(people());
    }
    nodes
}

/// Sync every pair of devices, twice, so that everything that can travel has travelled.
async fn mesh(nodes: &[&Node]) {
    for _ in 0..2 {
        for i in 0..nodes.len() {
            for j in i + 1..nodes.len() {
                sync(nodes[i], nodes[j]).await;
            }
        }
    }
}

/// What a device holds for a record.
#[derive(Debug, PartialEq, Clone)]
enum Held {
    /// No record at all.
    Absent,
    /// Only a withdrawn copy (no content).
    Withdrawn,
    /// The full record; the string is the favorite's body or the collection's name.
    Full(String),
}

fn held(n: &Node, id: &RecordId) -> Held {
    match n.store.all_records().get(id) {
        None => Held::Absent,
        Some(SyncRecord::Favorite(f)) if f.hidden => {
            assert_eq!(f.title.value, "", "withdrawn copies carry no title");
            assert_eq!(f.body.value, None, "withdrawn copies carry no body");
            assert_eq!(f.notes.value, "");
            assert!(f.tags.0.is_empty() && f.extra.is_empty());
            Held::Withdrawn
        }
        Some(SyncRecord::Favorite(f)) => Held::Full(f.body.value.clone().unwrap_or_default()),
        Some(SyncRecord::Collection(c)) if c.hidden => {
            assert_eq!(c.name.value, "", "withdrawn copies carry no name");
            Held::Withdrawn
        }
        Some(SyncRecord::Collection(c)) => Held::Full(c.name.value.clone()),
    }
}

fn full(s: &str) -> Held {
    Held::Full(s.to_string())
}

// =====================================================================================
// who holds what
// =====================================================================================

// Case: Anna's Mac makes 5 favorites and 3 collections with different visibility, all four
// devices sync, then some are made private again (and Ben takes one) and they sync again.
// Expected: each device holds each record as in the table below (collections: never shared on
// Anna's devices only, team everywhere, shared-then-private withdrawn for Ben and Cara), and all
// holders of a shared record have equal version vectors.
#[tokio::test(start_paused = true)]
async fn who_holds_what_for_every_kind_of_visibility() {
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    // Favorites and collections made on Anna's Mac.
    let f_never = a1.store.create_text("never", "never shared");
    let f_team = a1.store.create_text("team", "shared");
    let f_back = a1.store.create_text("back", "shared then private");
    let f_explicit = a1.store.create_text("explicit", "private by choice");
    let f_bens = a1.store.create_text("bens", "taken by ben");
    let c_never = a1.store.create_collection("Never", None);
    let c_team = a1.store.create_collection("Team", None);
    let c_back = a1.store.create_collection("Back", None);
    for id in [&f_team, &f_back, &f_bens] {
        a1.store.set_visibility(id, Visibility::Team).unwrap();
    }
    a1.store
        .set_visibility(&f_explicit, Visibility::Private(ANNA))
        .unwrap();
    for id in [&c_team, &c_back] {
        a1.store.set_collection_visibility(id, Visibility::Team).unwrap();
    }
    mesh(&all).await;
    // Sharing is then taken back for the "back" records, and Ben makes "bens" his own.
    a1.store
        .set_visibility(&f_back, Visibility::Private(ANNA))
        .unwrap();
    a1.store
        .set_collection_visibility(&c_back, Visibility::Private(ANNA))
        .unwrap();
    b.store
        .set_visibility(&f_bens, Visibility::Private(BEN))
        .unwrap();
    mesh(&all).await;

    use Held::{Absent, Withdrawn};
    // (label, record, expected on [Anna's Mac, Anna's phone, Ben, Cara])
    let rows: Vec<(&str, RecordId, [Held; 4])> = vec![
        // Case: never shared.
        // Expected: only Anna's devices; nobody else even knows of it.
        (
            "favorite, never shared",
            f_never,
            [full("never shared"), full("never shared"), Absent, Absent],
        ),
        // Case: shared with the team.
        // Expected: everyone holds it in full.
        (
            "favorite, team",
            f_team,
            [full("shared"), full("shared"), full("shared"), full("shared")],
        ),
        // Case: shared, then made private to Anna again.
        // Expected: Anna's devices keep it;
        //       Ben and Cara keep only withdrawn copies without content.
        (
            "favorite, shared then private",
            f_back,
            [
                full("shared then private"),
                full("shared then private"),
                Withdrawn,
                Withdrawn,
            ],
        ),
        // Case: explicitly private from the start (never team).
        // Expected: Anna's devices in
        //       full; the others get a withdrawn copy (an explicit visibility is announced).
        (
            "favorite, explicitly private",
            f_explicit,
            [
                full("private by choice"),
                full("private by choice"),
                Withdrawn,
                Withdrawn,
            ],
        ),
        // Case: Anna's team favorite that Ben made private to himself.
        // Expected: only Ben
        //       holds it; Anna's devices and Cara keep withdrawn copies.
        (
            "favorite, made private by ben",
            f_bens,
            [Withdrawn, Withdrawn, full("taken by ben"), Withdrawn],
        ),
        ("collection, never shared", c_never, [full("Never"), full("Never"), Absent, Absent]),
        ("collection, team", c_team, [full("Team"), full("Team"), full("Team"), full("Team")]),
        (
            "collection, shared then private",
            c_back,
            [full("Back"), full("Back"), Withdrawn, Withdrawn],
        ),
    ];
    for (label, id, expected) in rows {
        let got: Vec<Held> = all.iter().map(|n| held(n, &id)).collect();
        assert_eq!(got, expected.to_vec(), "{label}");
    }
    // Every device agrees on the version of every record it holds in common with another.
    for id in [f_team, f_back, f_explicit, f_bens, c_team, c_back] {
        let vvs: Vec<_> = all
            .iter()
            .map(|n| n.store.all_records()[&id].vv().clone())
            .collect();
        assert!(vvs.windows(2).all(|w| w[0] == w[1]), "version vectors differ for {id:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn never_shared_favorite_reaches_the_team_once_shared() {
    // Case: Anna's favorite was synced around while never shared; then she shares it.
    // Expected: before: Ben and Cara hold nothing. After: everyone holds it in full, and Ben
    //           and Cara each get one ItemArrived naming Anna's device as the origin.
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let id = a1.store.create_text("list", "milk, eggs");
    mesh(&all).await;
    assert_eq!(held(&b, &id), Held::Absent);
    assert_eq!(held(&c, &id), Held::Absent);
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&all).await;
    for n in all {
        assert_eq!(held(n, &id), full("milk, eggs"));
    }
    for n in [&b, &c] {
        assert_eq!(
            n.sink
                .events()
                .into_iter()
                .filter(|e| matches!(e, CoreEvent::ItemArrived { .. }))
                .collect::<Vec<_>>(),
            vec![CoreEvent::ItemArrived {
                id,
                title: "list".into(),
                from: a1.dev
            }]
        );
    }
}

#[tokio::test(start_paused = true)]
async fn sharing_changed_back_and_forth_restores_the_latest_content() {
    // Case: a favorite and a collection are shared, made private (and edited while private),
    //       then shared again.
    // Expected: shared → all full; private → Ben and Cara withdrawn, Anna's phone sees the
    //           edit; shared again → everyone holds the edited content.
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let f = a1.store.create_text("price list", "v1");
    let col = a1.store.create_collection("Prices", None);
    a1.store.set_visibility(&f, Visibility::Team).unwrap();
    a1.store.set_collection_visibility(&col, Visibility::Team).unwrap();
    mesh(&all).await;
    for n in all {
        assert_eq!((held(n, &f), held(n, &col)), (full("v1"), full("Prices")));
    }

    a1.store.set_visibility(&f, Visibility::Private(ANNA)).unwrap();
    a1.store
        .set_collection_visibility(&col, Visibility::Private(ANNA))
        .unwrap();
    a1.store.set_body(&f, "v2 while private").unwrap();
    a1.store.rename_collection(&col, "Prices 2026").unwrap();
    mesh(&all).await;
    assert_eq!((held(&a2, &f), held(&a2, &col)), (full("v2 while private"), full("Prices 2026")));
    for n in [&b, &c] {
        assert_eq!((held(n, &f), held(n, &col)), (Held::Withdrawn, Held::Withdrawn));
    }

    a2.store.set_visibility(&f, Visibility::Team).unwrap(); // from Anna's other device
    a2.store.set_collection_visibility(&col, Visibility::Team).unwrap();
    mesh(&all).await;
    for n in all {
        assert_eq!(
            (held(n, &f), held(n, &col)),
            (full("v2 while private"), full("Prices 2026"))
        );
    }
    assert_eq!(a1.store.all_records(), b.store.all_records());
    assert_eq!(a1.store.all_records(), c.store.all_records());
}

#[tokio::test(start_paused = true)]
async fn withdrawal_reaches_a_device_that_only_meets_another_withdrawn_one() {
    // Case: Cara holds the shared favorite. Anna makes it private and syncs only with Ben;
    //       Cara then syncs only with Ben.
    // Expected: Cara's copy is withdrawn through Ben's withdrawn copy; Ben does not get the
    //           content back from Cara's stale full copy; neither stores a conflict.
    let (a1, _a2, b, c) = team();
    let id = a1.store.create_text("plan", "secret plan");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&[&a1, &b, &c]).await;
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), Held::Withdrawn);
    assert_eq!(held(&c, &id), full("secret plan"));
    sync(&c, &b).await;
    assert_eq!(held(&c, &id), Held::Withdrawn);
    assert_eq!(held(&b, &id), Held::Withdrawn);
    assert!(b.store.conflicts_list().is_empty() && c.store.conflicts_list().is_empty());
}

#[tokio::test(start_paused = true)]
async fn deleting_and_purging_a_private_again_favorite_reaches_the_withdrawn_copies() {
    // Case: a favorite was shared, made private, then Anna deletes and purges it.
    // Expected: Ben's withdrawn copy learns both (deleted set, purged = true) and still has
    //           no content; Anna's devices hold the purged tombstone.
    let (a1, a2, b, _c) = team();
    let id = a1.store.create_text("old", "old stuff");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&[&a1, &a2, &b]).await;
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    a1.store.delete(&id).unwrap();
    a1.store.purge(&id).unwrap();
    mesh(&[&a1, &a2, &b]).await;
    let on_ben = b.store.favorite(&id).unwrap();
    assert!(on_ben.hidden && on_ben.purged);
    assert!(on_ben.deleted.value.is_some());
    assert_eq!(on_ben.body.value, None);
    let on_a2 = a2.store.favorite(&id).unwrap();
    assert!(on_a2.purged && !on_a2.hidden);
}

// =====================================================================================
// sharing changed concurrently with edits
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn edit_concurrent_with_withdrawal_reaches_the_owner_when_they_sync_directly() {
    // Case: Ben edits the body of a shared favorite while Anna makes it private; then Ben and
    //       Anna's Mac sync directly (both first batches cross).
    // Expected: Anna keeps the favorite in full, private, WITH Ben's edit; Ben keeps only a
    //           withdrawn copy; Anna's phone gets the edit from her Mac.
    let (a1, a2, b, _c) = team();
    let id = a1.store.create_text("notes", "v0");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&[&a1, &a2, &b]).await;
    b.store.set_body(&id, "ben's edit").unwrap();
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&a1, &id), full("ben's edit"));
    assert_eq!(held(&b, &id), Held::Withdrawn);
    assert_eq!(
        a1.store.favorite(&id).unwrap().visibility.map(|v| v.value),
        Some(Visibility::Private(ANNA))
    );
    sync(&a1, &a2).await;
    assert_eq!(held(&a2, &id), full("ben's edit"));
}

#[tokio::test(start_paused = true)]
async fn edit_concurrent_with_withdrawal_is_dropped_when_the_withdrawal_arrives_first() {
    // Case (characterization of §2.7: "a record this device may not see is stored only as a
    //       withdrawn copy"): Ben edits the body while Anna makes the favorite private, but
    //       the withdrawal reaches Ben through Cara before Ben talks to any of Anna's devices.
    // Expected: Ben's and Cara's copies are withdrawn; Ben's concurrent edit never reaches
    //           Anna (her copy keeps "v0"); all of this converges (same version vectors).
    let (a1, _a2, b, c) = team();
    let id = a1.store.create_text("notes", "v0");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&[&a1, &b, &c]).await;
    b.store.set_body(&id, "ben's edit").unwrap();
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &c).await;
    sync(&c, &b).await;
    assert_eq!(held(&b, &id), Held::Withdrawn);
    assert_eq!(held(&c, &id), Held::Withdrawn);
    mesh(&[&a1, &b, &c]).await;
    assert_eq!(held(&a1, &id), full("v0"));
    assert_eq!(held(&b, &id), Held::Withdrawn);
}

#[tokio::test(start_paused = true)]
async fn concurrent_share_and_unshare_from_annas_two_devices() {
    for (label, private_later, expected_ben) in [
        ("unshare is the later write", true, Held::Withdrawn),
        ("share is the later write", false, Held::Full("v0".to_string())),
    ] {
        // Case: Anna's Mac makes the (shared) favorite private while her phone, offline,
        //       shares it again; the two writes are concurrent and one has the later clock.
        // Expected: last writer wins everywhere: Ben ends with a withdrawn copy if the
        //           unshare is later, with the full favorite if the share is later.
        let (a1, a2, b, _c) = team();
        let id = a1.store.create_text("t", "v0");
        a1.store.set_visibility(&id, Visibility::Team).unwrap();
        mesh(&[&a1, &a2, &b]).await;
        if private_later {
            a2.store.set_visibility(&id, Visibility::Team).unwrap();
            a1.store.advance_wall_ms(5_000);
            a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
        } else {
            a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
            a2.store.advance_wall_ms(5_000);
            a2.store.set_visibility(&id, Visibility::Team).unwrap();
        }
        // Ben hears from the Mac first, then everything settles.
        sync(&a1, &b).await;
        mesh(&[&a1, &a2, &b]).await;
        assert_eq!(held(&b, &id), expected_ben, "{label}");
        assert_eq!(held(&a1, &id), full("v0"), "{label}");
        assert_eq!(held(&a2, &id), full("v0"), "{label}");
        assert_eq!(
            a1.store.favorite(&id).unwrap().visibility,
            a2.store.favorite(&id).unwrap().visibility,
            "{label}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn concurrent_team_edits_conflict_for_every_person() {
    // Case: Ben and Cara edit the body of a shared favorite concurrently.
    // Expected: after sync every device of every person shows the same live body (Cara's,
    //           the later one) and the same single conflict.
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let id = a1.store.create_text("menu", "v0");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&all).await;
    b.store.set_body(&id, "ben's version").unwrap();
    c.store.advance_wall_ms(5_000);
    c.store.set_body(&id, "cara's version").unwrap();
    mesh(&all).await;
    let conflicts = a1.store.conflicts(&id);
    assert_eq!(conflicts.len(), 1);
    for n in all {
        assert_eq!(held(n, &id), full("cara's version"));
        assert_eq!(n.store.conflicts(&id), conflicts);
    }
}

#[tokio::test(start_paused = true)]
async fn edits_after_resharing_converge_even_if_an_earlier_edit_was_dropped() {
    // Case: 1. Anna shares a favorite; everyone has it.
    //       2. Ben edits the body ("ben1") while Anna's Mac makes it private.
    //       3. Anna's Mac syncs with her phone; Ben then syncs with the PHONE: the phone
    //          receives Ben's edit, Ben receives the withdrawal (his copy is withdrawn).
    //       4. Anna's Mac (which has not seen Ben's edit) shares the favorite again and syncs
    //          with Ben, who gets the full record back.
    //       5. Ben edits the body again ("ben2").
    //       6. Everyone syncs with everyone.
    // Expected: all four devices show the same body, Ben's latest edit "ben2", and hold the
    //           same record. (Ben's second edit must not be mistaken for his first one.)
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let id = a1.store.create_text("notes", "v0");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&all).await;

    b.store.set_body(&id, "ben1").unwrap();
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &a2).await;
    sync(&a2, &b).await;
    assert_eq!(held(&a2, &id), full("ben1"));
    assert_eq!(held(&b, &id), Held::Withdrawn);

    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), full("v0"));

    b.store.advance_wall_ms(60_000);
    b.store.set_body(&id, "ben2").unwrap();
    mesh(&all).await;
    mesh(&all).await;
    let bodies: Vec<Held> = all.iter().map(|n| held(n, &id)).collect();
    assert_eq!(
        bodies,
        vec![full("ben2"), full("ben2"), full("ben2"), full("ben2")]
    );
    for n in &all[1..] {
        assert_eq!(n.store.favorite(&id), a1.store.favorite(&id));
    }
}

#[tokio::test(start_paused = true)]
async fn collection_edits_after_resharing_converge_even_if_an_earlier_edit_was_dropped() {
    // Case: the collection counterpart of the scenario above: Ben renames a shared collection
    //       ("Ben 1") while Anna's Mac makes it private; the phone gets the rename, Ben the
    //       withdrawal; the Mac shares it again; Ben renames it again ("Ben 2").
    // Expected: all four devices show "Ben 2" and hold the same record.
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let id = a1.store.create_collection("Shared", None);
    a1.store.set_collection_visibility(&id, Visibility::Team).unwrap();
    mesh(&all).await;

    b.store.rename_collection(&id, "Ben 1").unwrap();
    a1.store
        .set_collection_visibility(&id, Visibility::Private(ANNA))
        .unwrap();
    sync(&a1, &a2).await;
    sync(&a2, &b).await;
    assert_eq!(held(&a2, &id), full("Ben 1"));
    assert_eq!(held(&b, &id), Held::Withdrawn);

    a1.store.set_collection_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), full("Shared"));

    b.store.advance_wall_ms(60_000);
    b.store.rename_collection(&id, "Ben 2").unwrap();
    mesh(&all).await;
    mesh(&all).await;
    let names: Vec<Held> = all.iter().map(|n| held(n, &id)).collect();
    assert_eq!(
        names,
        vec![full("Ben 2"), full("Ben 2"), full("Ben 2"), full("Ben 2")]
    );
    for n in &all[1..] {
        assert_eq!(n.store.collection(&id), a1.store.collection(&id));
    }
}

#[tokio::test(start_paused = true)]
async fn reshared_record_relayed_by_the_withdrawn_writer_keeps_his_dropped_edit() {
    // Case: as in `edits_after_resharing_converge_even_if_an_earlier_edit_was_dropped` up to
    //       step 4 (the phone holds Ben's "ben1", Ben's own copy was withdrawn, the Mac
    //       shared the favorite again and Ben got it back as "v0"), but Ben does NOT edit
    //       again: he syncs with the phone first (relaying the re-shared record, whose
    //       version vector keeps his own write counter), then everyone syncs.
    // Expected: Ben's "ben1" is the latest write to the body and nobody overwrote it after
    //           seeing it, so all four devices end with body "ben1", no conflict, and the
    //           same record.
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let id = a1.store.create_text("notes", "v0");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&all).await;
    b.store.set_body(&id, "ben1").unwrap();
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &a2).await;
    sync(&a2, &b).await;
    assert_eq!(held(&a2, &id), full("ben1"));
    assert_eq!(held(&b, &id), Held::Withdrawn);
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), full("v0"));

    sync(&b, &a2).await;
    mesh(&all).await;
    let bodies: Vec<Held> = all.iter().map(|n| held(n, &id)).collect();
    assert_eq!(
        bodies,
        vec![full("ben1"), full("ben1"), full("ben1"), full("ben1")]
    );
    for n in all {
        assert_eq!(n.store.conflicts(&id), vec![]);
        assert_eq!(n.store.favorite(&id), a1.store.favorite(&id));
    }
}

#[tokio::test(start_paused = true)]
async fn sharing_on_one_device_concurrent_with_an_edit_on_the_owners_other_device() {
    // Case: a favorite that was shared and made private again; Anna's phone (offline) edits
    //       the body while her Mac shares the favorite again; then everyone syncs.
    // Expected: the edit and the share are both kept: every device holds the full favorite
    //           with the phone's body, visibility Team, the same record, no conflict.
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let id = a1.store.create_text("list", "v0");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    mesh(&all).await;
    assert_eq!(held(&b, &id), Held::Withdrawn);
    a2.store.set_body(&id, "phone edit").unwrap();
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    // Ben hears the share from the Mac before the phone's edit exists anywhere else.
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), full("v0"));
    mesh(&all).await;
    for n in all {
        assert_eq!(held(n, &id), full("phone edit"));
        assert_eq!(
            n.store.favorite(&id).unwrap().visibility.map(|v| v.value),
            Some(Visibility::Team)
        );
        assert_eq!(n.store.conflicts(&id), vec![]);
        assert_eq!(n.store.favorite(&id), a1.store.favorite(&id));
    }
}

#[tokio::test(start_paused = true)]
async fn collection_rename_concurrent_with_withdrawal_reaches_the_owner() {
    // Case: Ben renames a shared collection while Anna's Mac makes it private; Ben and the
    //       Mac then sync directly, then Anna's phone syncs with the Mac and Cara with Ben.
    // Expected: Anna's devices keep the collection in full, private, named "Ben's name";
    //           Ben and Cara hold withdrawn copies (no name).
    let (a1, a2, b, c) = team();
    let all = [&a1, &a2, &b, &c];
    let id = a1.store.create_collection("Trips", None);
    a1.store.set_collection_visibility(&id, Visibility::Team).unwrap();
    mesh(&all).await;
    b.store.rename_collection(&id, "Ben's name").unwrap();
    a1.store
        .set_collection_visibility(&id, Visibility::Private(ANNA))
        .unwrap();
    sync(&a1, &b).await;
    sync(&a1, &a2).await;
    sync(&b, &c).await;
    let got: Vec<Held> = all.iter().map(|n| held(n, &id)).collect();
    assert_eq!(
        got,
        vec![full("Ben's name"), full("Ben's name"), Held::Withdrawn, Held::Withdrawn]
    );
    assert_eq!(
        a2.store.collection(&id).unwrap().visibility.map(|v| v.value),
        Some(Visibility::Private(ANNA))
    );
}

// =====================================================================================
// records from an earlier group, events
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn record_created_by_a_device_outside_the_group_stays_with_its_holder() {
    // Case: Ben's device holds a favorite whose creator (device 9) is not in the membership
    //       log (it comes from an earlier group) and that was never shared.
    // Expected: it counts as Ben's own: it is sent to nobody; after Ben shares it, everyone
    //           gets it.
    let (a1, _a2, b, c) = team();
    let id = b.store.create_text("old group", "kept by ben");
    b.store
        .edit_favorite(&id, |r, _, _| r.origin_device = DeviceId([9; 16]))
        .unwrap();
    mesh(&[&a1, &b, &c]).await;
    assert_eq!(held(&a1, &id), Held::Absent);
    assert_eq!(held(&c, &id), Held::Absent);
    assert_eq!(held(&b, &id), full("kept by ben"));
    b.store.set_visibility(&id, Visibility::Team).unwrap();
    mesh(&[&a1, &b, &c]).await;
    assert_eq!(held(&a1, &id), full("kept by ben"));
    assert_eq!(held(&c, &id), full("kept by ben"));
}

#[tokio::test(start_paused = true)]
async fn arrival_events_for_withdrawn_and_reshared_favorites() {
    // Case: Ben first hears of a favorite as a withdrawn copy (explicitly private to Anna);
    //       later Anna shares it.
    // Expected: no ItemArrived for the withdrawn copy. When it becomes visible the record is
    //           not new to Ben's store, so (characterization) no ItemArrived is emitted then
    //           either; the library change is reported by the store (LibraryChanged).
    let (a1, _a2, b, _c) = team();
    let id = a1.store.create_text("gift idea", "for ben");
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), Held::Withdrawn);
    let arrivals = |n: &Node| count_events(n, |e| matches!(e, CoreEvent::ItemArrived { .. }));
    assert_eq!(arrivals(&b), 0);
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), full("for ben"));
    assert_eq!(arrivals(&b), 0);
}

// =====================================================================================
// what goes over the wire
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn nothing_private_is_put_on_the_wire_for_another_person() {
    // Case: Anna's Mac holds a never-shared favorite, a never-shared collection, a team
    //       favorite and a favorite made private again; a hand-driven peer authenticated as
    //       Ben's device reads everything the session sends, asks for the index, and requests
    //       every record by id.
    // Expected: the private titles and bodies never appear in any frame. Records stream and
    //           record_reply: the team favorite in full, the private-again one as a withdrawn
    //           copy, nothing for the never-shared ones. Index: only the two announced ids.
    let (a1, _a2, _b, _c) = team();
    let never = a1.store.create_text("NEVER-TITLE", "NEVER-BODY");
    let never_col = a1.store.create_collection("NEVER-COLLECTION", None);
    let shared = a1.store.create_text("team title", "team body");
    a1.store.set_visibility(&shared, Visibility::Team).unwrap();
    let back = a1.store.create_text("BACK-TITLE", "BACK-BODY");
    a1.store.set_visibility(&back, Visibility::Team).unwrap();
    a1.store.set_visibility(&back, Visibility::Private(ANNA)).unwrap();

    let mut d = drive(&a1, 3, test_config(SessionMode::Persistent));
    d.peer.handshake_and_catch_up().await;
    let mut frames: Vec<Message> = Vec::new();
    d.peer.send(Message::IndexRequest).await;
    d.peer
        .send(Message::RecordRequest {
            ids: vec![
                (lp_model::RecordKind::Favorite, never),
                (lp_model::RecordKind::Collection, never_col),
                (lp_model::RecordKind::Favorite, shared),
                (lp_model::RecordKind::Favorite, back),
            ],
        })
        .await;
    frames.extend(d.peer.until_quiet().await);
    d.peer.send(Message::Bye).await;
    let out = d.session.await.unwrap().unwrap();

    // The first batch was read by handshake_and_catch_up; re-run a session to capture it too.
    a1.store.set_peer_cursor(&BEN, &PeerCursor::default()).unwrap();
    let mut d = drive(&a1, 3, test_config(SessionMode::Persistent));
    d.peer.handshake(false).await;
    frames.extend(d.peer.until_quiet().await);
    d.peer.send(Message::Bye).await;
    d.session.await.unwrap().unwrap();

    let wire = format!("{frames:?}");
    for secret in ["NEVER-TITLE", "NEVER-BODY", "NEVER-COLLECTION", "BACK-TITLE", "BACK-BODY"] {
        assert!(!wire.contains(secret), "{secret} leaked");
    }
    assert!(wire.contains("team body"));
    let mut index_ids = Vec::new();
    let mut reply_ids = Vec::new();
    let mut stream_ids = Vec::new();
    for m in &frames {
        match m {
            Message::Index { entries, .. } => index_ids.extend(entries.iter().map(|e| e.1)),
            Message::RecordReply { records, .. } => {
                reply_ids.extend(records.iter().map(|r| (r.id(), r.is_hidden())))
            }
            Message::Records { records, .. } => {
                stream_ids.extend(records.iter().map(|r| (r.id(), r.is_hidden())))
            }
            _ => {}
        }
    }
    let mut expected_ids = vec![shared, back];
    expected_ids.sort();
    index_ids.sort();
    assert_eq!(index_ids, expected_ids);
    assert_eq!(reply_ids, vec![(shared, false), (back, true)]);
    stream_ids.sort();
    let mut expected_stream = vec![(shared, false), (back, true)];
    expected_stream.sort();
    assert_eq!(stream_ids, expected_stream);
    assert_eq!(out.records_sent, 4, "first session: 2 in the first batch, 2 in the reply");
}

#[tokio::test(start_paused = true)]
async fn withdrawn_copy_is_relayed_only_to_people_who_may_not_see_the_record() {
    // Case: Ben holds a withdrawn copy of Anna's private-again favorite. A hand-driven peer
    //       reads what Ben's session sends, once as Cara's device and once as Anna's phone.
    // Expected: to Cara: the withdrawn copy (so she withdraws hers). To Anna's phone:
    //           nothing (her own devices give her the full record).
    let (a1, _a2, b, _c) = team();
    let id = a1.store.create_text("t", "body");
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), Held::Withdrawn);
    for (label, peer, expected) in [("cara", 4u8, vec![(id, true)]), ("anna's phone", 2, vec![])] {
        let mut d = drive(&b, peer, test_config(SessionMode::Persistent));
        d.peer.handshake(false).await;
        let got = d.peer.until_quiet().await;
        d.peer.send(Message::Bye).await;
        d.session.await.unwrap().unwrap();
        let sent: Vec<(RecordId, bool)> = got
            .iter()
            .filter_map(|m| match m {
                Message::Records { records, .. } => Some(records),
                _ => None,
            })
            .flatten()
            .map(|r| (r.id(), r.is_hidden()))
            .collect();
        assert_eq!(sent, expected, "{label}");
    }
}

// =====================================================================================
// files
// =====================================================================================

// Case: Ben asks Anna's Mac for five files by hash: team, never shared, private + team, shared
// then private, and unreferenced.
// Expected: per-file results below; Ben's assets_unavailable is exactly the private, back and
// orphan hashes.
#[tokio::test(start_paused = true)]
async fn file_access_follows_the_favorites_that_use_the_file() {
    let (a1, _a2, b, _c) = team();
    let shared_file = a1.assets.add_file(bytes(1, 3_000), "menu.pdf");
    let private_file = a1.assets.add_file(bytes(2, 3_000), "contract.pdf");
    let both_file = a1.assets.add_file(bytes(3, 3_000), "logo.png");
    let back_file = a1.assets.add_file(bytes(4, 3_000), "draft.pdf");
    let orphan_file = a1.assets.add_file(bytes(5, 3_000), "orphan.bin");
    let menu = a1.store.create_file("menu", shared_file.clone());
    a1.store.set_visibility(&menu, Visibility::Team).unwrap();
    a1.store.create_file("contract", private_file.clone());
    a1.store.create_file("logo (private)", both_file.clone());
    let logo = a1.store.create_file("logo (team)", both_file.clone());
    a1.store.set_visibility(&logo, Visibility::Team).unwrap();
    let draft = a1.store.create_file("draft", back_file.clone());
    a1.store.set_visibility(&draft, Visibility::Team).unwrap();
    a1.store.set_visibility(&draft, Visibility::Private(ANNA)).unwrap();
    // Ben asks for every file by hash (as if he knew them).
    for f in [&shared_file, &private_file, &both_file, &back_file, &orphan_file] {
        b.assets.want(f.hash, f.size);
    }
    let (_, ob) = sync(&a1, &b).await;
    let has = |f: &lp_model::AssetRef| b.assets.bytes(&f.hash).is_some();
    // Case: a file used by a team favorite.
    // Expected: served.
    assert!(has(&shared_file));
    // Case: a file used only by a never-shared favorite.
    // Expected: refused (unavailable).
    assert!(!has(&private_file));
    // Case: a file used by a private AND a team favorite.
    // Expected: served.
    assert!(has(&both_file));
    // Case: a file of a favorite that was shared and made private again.
    // Expected: refused.
    assert!(!has(&back_file));
    // Case: a file no favorite uses (not referenced by any record).
    // Expected: refused
    //       (§2.5: a file is served only if a favorite the peer may see uses it).
    assert!(!has(&orphan_file));
    let mut refused = ob.assets_unavailable.clone();
    refused.sort();
    let mut expected = vec![private_file.hash, back_file.hash, orphan_file.hash];
    expected.sort();
    assert_eq!(refused, expected);
}

#[tokio::test(start_paused = true)]
async fn withdrawn_copy_does_not_give_access_to_its_file() {
    // Case: Ben downloaded the file of a team favorite; Anna then makes the favorite private
    //       (Ben keeps a withdrawn copy; the bytes are still in his asset store). Cara, who
    //       never had the file, asks Ben for it.
    // Expected: Ben refuses (asset_unavailable): a withdrawn copy shares nothing.
    let (a1, _a2, b, c) = team();
    let file = a1.assets.add_file(bytes(6, 4_000), "plan.pdf");
    let id = a1.store.create_file("plan", file.clone());
    a1.store.set_visibility(&id, Visibility::Team).unwrap();
    sync(&a1, &b).await;
    assert!(b.assets.bytes(&file.hash).is_some());
    a1.store.set_visibility(&id, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &b).await;
    assert_eq!(held(&b, &id), Held::Withdrawn);
    c.assets.want(file.hash, file.size);
    let (_, oc) = sync(&b, &c).await;
    assert_eq!(oc.assets_unavailable, vec![file.hash]);
    assert_eq!(c.assets.presence(&file.hash).unwrap(), AssetPresence::Missing);
    // Ben's own device no longer wants or shows the file's favorite.
    assert_eq!(b.assets.wanted().unwrap(), vec![]);
}

#[tokio::test(start_paused = true)]
async fn same_person_devices_exchange_private_files() {
    // Case: Anna's never-shared file favorite; her phone syncs with her Mac.
    // Expected: the phone gets the record and the verified file.
    let (a1, a2, _b, _c) = team();
    let data = bytes(7, 5_000);
    let file = a1.assets.add_file(data.clone(), "passport.jpg");
    let id = a1.store.create_file("passport", file.clone());
    let (_, o2) = sync(&a1, &a2).await;
    assert!(a2.store.favorite(&id).unwrap().is_live());
    assert_eq!(a2.assets.bytes(&file.hash), Some(data));
    assert_eq!(o2.assets_received, vec![file.hash]);
}

// =====================================================================================
// full reconciliation
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn full_reconciliation_with_withdrawn_copies_purges_nothing() {
    // Case: Anna's Mac and Ben are in sync on: a team favorite, a favorite made private
    //       again (Ben holds a withdrawn copy) and a never-shared favorite (Ben holds
    //       nothing). Both then do a full reconciliation with intact cursors.
    // Expected: nothing is purged on either side; every record is held as before.
    let (a1, _a2, b, _c) = team();
    let shared = a1.store.create_text("team", "shared");
    a1.store.set_visibility(&shared, Visibility::Team).unwrap();
    let back = a1.store.create_text("back", "private again");
    a1.store.set_visibility(&back, Visibility::Team).unwrap();
    let never = a1.store.create_text("never", "mine");
    sync(&a1, &b).await;
    a1.store.set_visibility(&back, Visibility::Private(ANNA)).unwrap();
    sync(&a1, &b).await;
    for (n, peer) in [(&a1, b.dev), (&b, a1.dev)] {
        let mut cur = n.store.peer_cursor(&peer).unwrap();
        cur.needs_full_reconcile = true;
        cur.last_seen = Hlc::ZERO;
        n.store.set_peer_cursor(&peer, &cur).unwrap();
    }
    let (oa, ob) = sync(&a1, &b).await;
    assert!(oa.full_reconcile && ob.full_reconcile);
    assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0));
    assert_eq!(held(&a1, &shared), full("shared"));
    assert_eq!(held(&a1, &back), full("private again"));
    assert_eq!(held(&a1, &never), full("mine"));
    assert_eq!(held(&b, &shared), full("shared"));
    assert_eq!(held(&b, &back), Held::Withdrawn);
    assert_eq!(held(&b, &never), Held::Absent);
    assert!(!a1.store.peer_cursor(&b.dev).unwrap().needs_full_reconcile);
}

#[tokio::test(start_paused = true)]
async fn full_reconciliation_fills_gaps_for_team_records_only() {
    // Case: both cursors were lost (reset and flagged) while Anna's Mac holds a team favorite
    //       and a never-shared one that Ben never received, and Ben holds a team favorite of
    //       his own that Anna never received.
    // Expected: the team favorites cross; the never-shared one stays with Anna; nothing is
    //           purged.
    let (a1, _a2, b, _c) = team();
    let anna_team = a1.store.create_text("a", "from anna");
    a1.store.set_visibility(&anna_team, Visibility::Team).unwrap();
    let anna_private = a1.store.create_text("p", "anna only");
    let ben_team = b.store.create_text("b", "from ben");
    b.store.set_visibility(&ben_team, Visibility::Team).unwrap();
    for (n, peer) in [(&a1, b.dev), (&b, a1.dev)] {
        n.store
            .set_peer_cursor(
                &peer,
                &PeerCursor {
                    sent_acked_seq: 0,
                    last_seen: Hlc::ZERO,
                    needs_full_reconcile: true,
                },
            )
            .unwrap();
    }
    let (oa, ob) = sync(&a1, &b).await;
    assert!(oa.full_reconcile && ob.full_reconcile);
    assert_eq!((oa.purged_by_reconcile, ob.purged_by_reconcile), (0, 0));
    assert_eq!(held(&b, &anna_team), full("from anna"));
    assert_eq!(held(&a1, &ben_team), full("from ben"));
    assert_eq!(held(&b, &anna_private), Held::Absent);
    assert_eq!(held(&a1, &anna_private), full("anna only"));
}
