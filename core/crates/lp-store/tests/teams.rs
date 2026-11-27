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
