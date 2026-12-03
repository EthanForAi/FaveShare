//! Teams in the store: the Team switch on collections and where favorites land.

mod common;

use common::*;
use lp_model::{
    DeviceId, FavoriteKind, FavoriteRecord, Field, Hlc, People, RecordKind, SyncRecord, SyncStore,
    Visibility,
};
use lp_store::{ListQuery, Profile, Store};
use std::collections::BTreeMap;
use std::sync::Arc;

/// A store whose device is Anna's, in a team with Ben.
fn anna(dir: &std::path::Path) -> (Store, DeviceId) {
    let (s, _) = open_with(dir, "Anna's Mac", Profile::Desktop);
    let me = s.device_id();
    let ben = DeviceId([9; 16]);
    s.set_people_source(Arc::new(move |_log, _shared, _me| {
        People::new(BTreeMap::from([(me, me), (ben, ben)]), BTreeMap::new(), me)
    }));
    (s, me)
}

fn vis(s: &Store, id: &lp_model::RecordId) -> Option<Visibility> {
    s.favorite_record(id)
        .unwrap()
        .unwrap()
        .visibility
        .map(|f| f.value)
}

// Case: "Menus" > "Lunch" with favorite "soup"; Menus is switched to Team, new items are added, one is moved out and back, then Team is switched off.
// Expected: soup starts with no visibility, then Team (and team true) with every collection team; new favorite and sub-collection
// are Team; moved to Unsorted it is Private(me), back in it is Team; after switching off no collection is team and soup is Private(me).
#[test]
fn team_switch_shares_and_unshares_a_collection_and_its_favorites() {
    let d = tempfile::tempdir().unwrap();
    let (s, me) = anna(d.path());
    let menus = s.create_collection("Menus", None).unwrap();
    let sub = s.create_collection("Lunch", Some(menus)).unwrap();
    let a = s
        .create_text(FavoriteKind::Text, None, "soup", Some(sub))
        .unwrap();
    assert_eq!(vis(&s, &a), None, "private and never shared");

    s.set_collection_team(&menus, true).unwrap();
    let info: Vec<_> = s.collections().unwrap();
    assert!(info.iter().all(|c| c.team));
    assert_eq!(vis(&s, &a), Some(Visibility::Team));
    assert!(s.favorite(&a).unwrap().team);

    // New things inside a Team collection are shared from the start.
    let b = s
        .create_text(FavoriteKind::Text, None, "salad", Some(sub))
        .unwrap();
    assert_eq!(vis(&s, &b), Some(Visibility::Team));
    let deeper = s.create_collection("Desserts", Some(sub)).unwrap();
    assert!(s
        .collection_record(&deeper)
        .unwrap()
        .unwrap()
        .visibility
        .is_some_and(|v| v.value == Visibility::Team));

    // Moving a shared favorite out to Unsorted makes it private to the mover.
    s.move_to(&[b], None).unwrap();
    assert_eq!(vis(&s, &b), Some(Visibility::Private(me)));
    // And back in shares it again.
    s.move_to(&[b], Some(sub)).unwrap();
    assert_eq!(vis(&s, &b), Some(Visibility::Team));

    s.set_collection_team(&menus, false).unwrap();
    assert!(s.collections().unwrap().iter().all(|c| !c.team));
    assert_eq!(vis(&s, &a), Some(Visibility::Private(me)));
}

// Case: private collection "Drafts" with a favorite is moved under the Team collection "Shop".
// Expected: the favorite's visibility becomes Team.
#[test]
fn moving_a_collection_into_a_team_collection_shares_it() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = anna(d.path());
    let team = s.create_collection("Shop", None).unwrap();
    s.set_collection_team(&team, true).unwrap();
    let mine = s.create_collection("Drafts", None).unwrap();
    let f = s
        .create_text(FavoriteKind::Text, None, "draft", Some(mine))
        .unwrap();
    s.set_collection_parent(&mine, Some(team)).unwrap();
    assert_eq!(vis(&s, &f), Some(Visibility::Team));
}

// Case: a hidden withdrawn copy of Ben's private favorite is stored via put_merged.
// Expected: it is not in list(); update() returns Err; collectable_tombstones is empty; the raw record still exists (get is Some).
#[test]
fn withdrawn_copies_are_never_listed_edited_or_collected() {
    let d = tempfile::tempdir().unwrap();
    let (s, _) = anna(d.path());
    let ben = DeviceId([9; 16]);
    // A copy of Ben's favorite that Ben made private again: only a withdrawn copy is stored.
    let mut rec = FavoriteRecord::new(
        lp_model::RecordId::new(),
        FavoriteKind::Text,
        ben,
        Hlc::new(5, 0),
        String::new(),
        None,
        None,
        None,
    );
    let dot = rec.title.dot;
    rec.visibility = Some(Field::new(Visibility::Private(ben), dot, Hlc::new(5, 0)));
    rec.hidden = true;
    let id = rec.id;
    s.put_merged(SyncRecord::Favorite(rec), vec![]).unwrap();

    let all = s.list(&ListQuery::default()).unwrap();
    assert!(all.iter().all(|f| f.id != id));
    assert!(s.update(&id, Some("mine now"), None, None).is_err());
    let seq = s.current_seq().unwrap();
    assert!(s.collectable_tombstones(seq).unwrap().is_empty());
    assert!(s.get(RecordKind::Favorite, &id).unwrap().is_some());
}

// ---------------------------------------------------------------------------------------
// reset_sharing (this device moved to a different group)
// ---------------------------------------------------------------------------------------

/// A record of Ben's: shared with the team (`hidden` false) or a withdrawn copy.
fn bens(s: &Store, title: &str, hidden: bool) -> lp_model::RecordId {
    let ben = DeviceId([9; 16]);
    let mut rec = FavoriteRecord::new(
        lp_model::RecordId::new(),
        FavoriteKind::Text,
        ben,
        Hlc::new(5, 0),
        title.into(),
        Some(format!("{title} body")),
        None,
        None,
    );
    let dot = rec.title.dot;
    let v = if hidden {
        Visibility::Private(ben)
    } else {
        Visibility::Team
    };
    rec.visibility = Some(Field::new(v, dot, Hlc::new(5, 0)));
    if hidden {
        lp_sync::merge::hide_favorite(&mut rec);
    }
    let id = rec.id;
    s.put_merged(SyncRecord::Favorite(rec), vec![]).unwrap();
    id
}

#[test]
fn reset_sharing_makes_everything_mine_and_drops_withdrawn_copies() {
    // Case: Anna's store holds: her own never-shared note; a Team collection with her note in
    //       it; Ben's team note; a withdrawn copy of Ben's private note; a withdrawn copy of a
    //       collection; a purged favorite. reset_sharing(Anna's person).
    // Expected: returns 5 (her team note, Ben's team note and the Shop collection made
    //           private; the withdrawn favorite and collection dropped); every remaining
    //           favorite and collection is Private(Anna) (her untouched note keeps no explicit
    //           visibility); the withdrawn copies are gone (get → None, not found by search);
    //           the purged favorite is untouched; each edit is a new local change (seq grows).
    let d = tempfile::tempdir().unwrap();
    let (s, me) = anna(d.path());
    let own = s
        .create_text(FavoriteKind::Text, None, "own note", None)
        .unwrap();
    let shop = s.create_collection("Shop", None).unwrap();
    s.set_collection_team(&shop, true).unwrap();
    let in_team = s
        .create_text(FavoriteKind::Text, None, "milk", Some(shop))
        .unwrap();
    let ben_team = bens(&s, "bens shared", false);
    let ben_hidden = bens(&s, "bens secret", true);
    let mut hc = lp_model::CollectionRecord::new(
        lp_model::RecordId::new(),
        DeviceId([9; 16]),
        Hlc::new(5, 0),
        "Bens plans".into(),
        None,
        1,
    );
    hc.visibility = Some(Field::new(
        Visibility::Private(DeviceId([9; 16])),
        hc.name.dot,
        Hlc::new(5, 0),
    ));
    lp_sync::merge::hide_collection(&mut hc);
    s.put_merged(SyncRecord::Collection(hc.clone()), vec![])
        .unwrap();
    let gone = s
        .create_text(FavoriteKind::Text, None, "purged", None)
        .unwrap();
    s.delete(&[gone]).unwrap();
    s.purge(&[gone]).unwrap();
    let purged_before = s.get(RecordKind::Favorite, &gone).unwrap();
    let seq = s.current_seq().unwrap();

    let n = s.reset_sharing(me).unwrap();
    // Changed: in_team, ben_team (favorites), shop (collection); dropped: ben_hidden, hc.
    assert_eq!(n, 5);
    assert_eq!(vis(&s, &own), None);
    assert_eq!(vis(&s, &in_team), Some(Visibility::Private(me)));
    assert_eq!(vis(&s, &ben_team), Some(Visibility::Private(me)));
    assert!(!s.favorite(&in_team).unwrap().team);
    assert!(s.collections().unwrap().iter().all(|c| !c.team));
    assert_eq!(
        s.collection_record(&shop)
            .unwrap()
            .unwrap()
            .visibility
            .map(|v| v.value),
        Some(Visibility::Private(me))
    );
    assert_eq!(s.get(RecordKind::Favorite, &ben_hidden).unwrap(), None);
    assert_eq!(s.get(RecordKind::Collection, &hc.id).unwrap(), None);
    assert!(s.search("secret", 10).unwrap().is_empty());
    assert_eq!(s.search("shared", 10).unwrap().len(), 1);
    assert_eq!(s.get(RecordKind::Favorite, &gone).unwrap(), purged_before);
    assert!(s.current_seq().unwrap() > seq);

    // Case: run again. Expected: 0, nothing changes.
    let seq = s.current_seq().unwrap();
    assert_eq!(s.reset_sharing(me).unwrap(), 0);
    assert_eq!(s.current_seq().unwrap(), seq);
}
