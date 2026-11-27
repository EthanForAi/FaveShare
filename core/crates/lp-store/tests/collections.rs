//! Collections: create, rename, colour, nesting, moving, cycles, delete with and without
//! contents, counts, ordering, and the Team / Only me rules that depend on the collection.

mod common;

use common::*;
use lp_model::{
    CollectionRecord, CoreError, CoreEvent, DeviceId, FavoriteKind, Hlc, People, RecordId,
    RecordKind, SyncRecord, SyncStore, Visibility,
};
use lp_store::{CollectionFilter, CollectionInfo, ListQuery, Profile, Store};
use std::collections::BTreeMap;
use std::sync::Arc;

fn info(s: &Store, id: RecordId) -> CollectionInfo {
    s.collections()
        .unwrap()
        .into_iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("collection {id} is not listed"))
}

fn names(s: &Store) -> Vec<String> {
    s.collections()
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect()
}

fn note(s: &Store, body: &str, c: Option<RecordId>) -> RecordId {
    s.create_text(FavoriteKind::Text, None, body, c).unwrap()
}

fn in_collection(s: &Store, c: RecordId) -> Vec<RecordId> {
    ids_of(
        &s.list(&ListQuery {
            collection: CollectionFilter::In(c),
            ..Default::default()
        })
        .unwrap(),
    )
}

fn unsorted(s: &Store) -> Vec<RecordId> {
    ids_of(
        &s.list(&ListQuery {
            collection: CollectionFilter::Unsorted,
            ..Default::default()
        })
        .unwrap(),
    )
}

/// A store whose device belongs to Anna, in a team with Ben (device [9; 16]).
fn anna(dir: &std::path::Path) -> (Store, DeviceId) {
    let (s, _) = open_with(dir, "Anna's Mac", Profile::Desktop);
    let me = s.device_id();
    s.set_people_source(Arc::new(move |_log, _shared, _me| {
        People::new(
            BTreeMap::from([(me, me), (REMOTE, REMOTE)]),
            BTreeMap::new(),
            me,
        )
    }));
    (s, me)
}

fn vis(s: &Store, id: &RecordId) -> Option<Visibility> {
    s.favorite_record(id)
        .unwrap()
        .unwrap()
        .visibility
        .map(|f| f.value)
}

fn coll_vis(s: &Store, id: &RecordId) -> Option<Visibility> {
    s.collection_record(id)
        .unwrap()
        .unwrap()
        .visibility
        .map(|f| f.value)
}

// ---------------------------------------------------------------------------------------
// Create
// ---------------------------------------------------------------------------------------

#[test]
fn create_collection_defaults() {
    // Case: create a top-level collection "Work" in an empty library.
    // Expected: it is listed with name "Work", no parent, colour 0, count 0, not shared;
    // one change-log entry and one LibraryChanged event.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    let id = s.create_collection("Work", None).unwrap();
    assert_eq!(
        s.collections().unwrap(),
        vec![CollectionInfo {
            id,
            name: "Work".into(),
            parent: None,
            color: 0,
            count: 0,
            team: false,
        }]
    );
    assert_eq!(seq(&s), 1);
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged]);
    let rec = s.collection_record(&id).unwrap().unwrap();
    assert_eq!(rec.vv.get(&s.device_id()), 1);
    assert_eq!(rec.deleted.value, None);
    assert_eq!(rec.visibility, None);
}

#[test]
fn collection_names_are_trimmed_and_must_not_be_blank() {
    // Case: create and rename with the names in the table.
    // Expected: surrounding whitespace is removed; "", " " and "\t\n" are refused with
    // Invalid("empty collection name") and write nothing.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ok = [
        ("  Work  ", "Work"),
        ("家庭\n", "家庭"),
        ("🍕 Food", "🍕 Food"),
        ("a  b", "a  b"),
    ];
    for (input, want) in ok {
        let id = s.create_collection(input, None).unwrap();
        assert_eq!(info(&s, id).name, want, "create {input:?}");
        let other = s.create_collection("tmp", None).unwrap();
        s.rename_collection(&other, input).unwrap();
        assert_eq!(info(&s, other).name, want, "rename {input:?}");
    }
    let before = seq(&s);
    let target = s.collections().unwrap()[0].id;
    for blank in ["", " ", "\t\n", "\u{3000}"] {
        assert_eq!(
            s.create_collection(blank, None),
            Err(CoreError::Invalid("empty collection name".into())),
            "create {blank:?}"
        );
        assert_eq!(
            s.rename_collection(&target, blank),
            Err(CoreError::Invalid("empty collection name".into())),
            "rename {blank:?}"
        );
    }
    assert_eq!(seq(&s), before);
}

#[test]
fn two_collections_may_share_a_name() {
    // Case: create "Same" twice (top level) and once more under the first.
    // Expected: three distinct collections, all listed with the name "Same".
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("Same", None).unwrap();
    let b = s.create_collection("Same", None).unwrap();
    let c = s.create_collection("Same", Some(a)).unwrap();
    assert!(a != b && b != c && a != c);
    assert_eq!(names(&s), vec!["Same", "Same", "Same"]);
}

#[test]
fn create_collection_under_missing_or_deleted_parent_is_not_found() {
    // Case: create a collection under an unknown parent, and under a deleted parent.
    // Expected: Err(NotFound("collection <parent>")); nothing is created.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ghost = RecordId::new();
    assert_eq!(
        s.create_collection("X", Some(ghost)),
        Err(CoreError::NotFound(format!("collection {ghost}")))
    );
    let p = s.create_collection("P", None).unwrap();
    s.delete_collection(&p, false).unwrap();
    assert_eq!(
        s.create_collection("X", Some(p)),
        Err(CoreError::NotFound(format!("collection {p}")))
    );
    assert!(s.collections().unwrap().is_empty());
}

#[test]
fn collections_are_listed_by_name_ignoring_ascii_case() {
    // Case: collections created in the order "banana", "Cherry", "apple", "Banana2".
    // Expected: listed as apple, banana, Banana2, Cherry.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for n in ["banana", "Cherry", "apple", "Banana2"] {
        s.create_collection(n, None).unwrap();
    }
    assert_eq!(names(&s), vec!["apple", "banana", "Banana2", "Cherry"]);
}

// ---------------------------------------------------------------------------------------
// Rename and colour
// ---------------------------------------------------------------------------------------

#[test]
fn rename_and_recolour_write_only_when_something_changes() {
    // Case: rename "A" → "B" → "B" (again) → " B " (same after trimming); colour 0 → 7 → 7 → 255.
    // Expected: change-log entries only for the real changes: seq 1 (create), 2 (rename),
    // 3 (colour 7), 4 (colour 255); final name "B", colour 255.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s.create_collection("A", None).unwrap();
    s.rename_collection(&id, "B").unwrap();
    assert_eq!(seq(&s), 2);
    s.rename_collection(&id, "B").unwrap();
    s.rename_collection(&id, " B ").unwrap();
    assert_eq!(seq(&s), 2);
    s.set_collection_color(&id, 0).unwrap();
    assert_eq!(seq(&s), 2, "colour 0 is already set");
    s.set_collection_color(&id, 7).unwrap();
    assert_eq!(seq(&s), 3);
    s.set_collection_color(&id, 7).unwrap();
    assert_eq!(seq(&s), 3);
    s.set_collection_color(&id, 255).unwrap();
    assert_eq!(seq(&s), 4);
    let i = info(&s, id);
    assert_eq!((i.name.as_str(), i.color), ("B", 255));
    let rec = s.collection_record(&id).unwrap().unwrap();
    assert_eq!(rec.vv.get(&s.device_id()), 4);
    assert_eq!((rec.name.dot.counter, rec.color.dot.counter), (2, 4));
}

#[test]
fn editing_a_missing_or_deleted_collection_is_not_found() {
    // Case: rename, recolour, re-parent and team-switch an unknown id and a deleted collection.
    // Expected: Err(NotFound("collection <id>")) for each call; nothing written.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let gone = s.create_collection("Gone", None).unwrap();
    s.delete_collection(&gone, false).unwrap();
    let before = seq(&s);
    for id in [RecordId::new(), gone] {
        let nf = Err(CoreError::NotFound(format!("collection {id}")));
        assert_eq!(s.rename_collection(&id, "x"), nf);
        assert_eq!(s.set_collection_color(&id, 1), nf);
        assert_eq!(s.set_collection_parent(&id, None), nf);
        assert_eq!(s.set_collection_team(&id, true), nf);
    }
    assert_eq!(seq(&s), before);
}

// ---------------------------------------------------------------------------------------
// Nesting, moving, cycles
// ---------------------------------------------------------------------------------------

#[test]
fn nest_three_levels_and_move_between_parents() {
    // Case: A > B > C (three levels); then C is moved to the top level, then under A.
    // Expected: the listed parents are (A: none, B: A, C: B) → (C: none) → (C: A).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    let c = s.create_collection("C", Some(b)).unwrap();
    assert_eq!(
        (info(&s, a).parent, info(&s, b).parent, info(&s, c).parent),
        (None, Some(a), Some(b))
    );
    s.set_collection_parent(&c, None).unwrap();
    assert_eq!(info(&s, c).parent, None);
    s.set_collection_parent(&c, Some(a)).unwrap();
    assert_eq!(info(&s, c).parent, Some(a));
    assert_eq!(info(&s, b).parent, Some(a), "sibling untouched");
}

#[test]
fn setting_the_same_parent_writes_nothing() {
    // Case: B is under A; set its parent to A again. A is top level; set its parent to None again.
    // Expected: no change-log entry for either call.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    let before = seq(&s);
    s.set_collection_parent(&b, Some(a)).unwrap();
    s.set_collection_parent(&a, None).unwrap();
    assert_eq!(seq(&s), before);
}

#[test]
fn cycles_are_refused_at_every_depth() {
    // Case: chain A > B > C > D. Try: A under A (itself), A under B (child), A under D
    // (great-grandchild), B under D.
    // Expected: each is refused with Invalid("a collection cannot contain itself"); the tree
    // and the change log are unchanged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    let c = s.create_collection("C", Some(b)).unwrap();
    let d = s.create_collection("D", Some(c)).unwrap();
    let before = seq(&s);
    let cycle = Err(CoreError::Invalid(
        "a collection cannot contain itself".into(),
    ));
    for (label, id, parent) in [
        ("itself", a, a),
        ("its child", a, b),
        ("its great-grandchild", a, d),
        ("middle under its grandchild", b, d),
    ] {
        assert_eq!(s.set_collection_parent(&id, Some(parent)), cycle, "{label}");
    }
    assert_eq!(seq(&s), before);
    assert_eq!(
        (
            info(&s, a).parent,
            info(&s, b).parent,
            info(&s, c).parent,
            info(&s, d).parent
        ),
        (None, Some(a), Some(b), Some(c))
    );
    // A legal move still works afterwards: D to the top, then A under D.
    s.set_collection_parent(&d, None).unwrap();
    s.set_collection_parent(&a, Some(d)).unwrap();
    assert_eq!(info(&s, a).parent, Some(d));
}

#[test]
fn moving_under_a_missing_or_deleted_parent_is_not_found() {
    // Case: move A under an unknown id, and under a deleted collection.
    // Expected: Err(NotFound("collection <parent>")); A stays at the top level.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let ghost = RecordId::new();
    assert_eq!(
        s.set_collection_parent(&a, Some(ghost)),
        Err(CoreError::NotFound(format!("collection {ghost}")))
    );
    let gone = s.create_collection("Gone", None).unwrap();
    s.delete_collection(&gone, false).unwrap();
    assert_eq!(
        s.set_collection_parent(&a, Some(gone)),
        Err(CoreError::NotFound(format!("collection {gone}")))
    );
    assert_eq!(info(&s, a).parent, None);
}

#[test]
fn a_synced_collection_whose_parent_is_unknown_is_shown_at_the_top_level() {
    // Case: a collection record arrives from another device with a parent id this device
    // does not have (TC36 repair rule).
    // Expected: it is listed with parent None; the stored record still names the parent.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ghost = RecordId::new();
    let rec = CollectionRecord::new(
        RecordId::new(),
        REMOTE,
        Hlc::new(1_000, 0),
        "Orphan".into(),
        Some(ghost),
        4,
    );
    s.put_merged(SyncRecord::Collection(rec.clone()), vec![])
        .unwrap();
    let i = info(&s, rec.id);
    assert_eq!((i.name.as_str(), i.parent, i.color), ("Orphan", None, 4));
    assert_eq!(
        s.collection_record(&rec.id).unwrap().unwrap().parent.value,
        Some(ghost)
    );
}

// ---------------------------------------------------------------------------------------
// Counts
// ---------------------------------------------------------------------------------------

#[test]
fn counts_are_direct_live_favorites_only() {
    // Case: A holds 2 live notes, 1 trashed and 1 purged; its sub-collection B holds 3 live.
    // Expected: count(A) = 2 (not 5: sub-collections are not included, trash and tombstones
    // do not count); count(B) = 3.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    note(&s, "a1", Some(a));
    note(&s, "a2", Some(a));
    let trashed = note(&s, "a3", Some(a));
    let purged = note(&s, "a4", Some(a));
    for i in 0..3 {
        note(&s, &format!("b{i}"), Some(b));
    }
    s.delete(&[trashed, purged]).unwrap();
    s.purge(&[purged]).unwrap();
    assert_eq!((info(&s, a).count, info(&s, b).count), (2, 3));
}

// ---------------------------------------------------------------------------------------
// Delete
// ---------------------------------------------------------------------------------------

#[test]
fn delete_keeping_contents_moves_the_whole_subtree_to_unsorted() {
    // Case: A > B > C with one note in each, plus an unrelated collection Z with one note.
    // delete_collection(A, delete_contents = false).
    // Expected: A, B and C are no longer listed; their three notes are live in Unsorted;
    // Z and its note are untouched; nothing is in Recently Deleted. Change log: 3 collection
    // changes + 3 favorite changes.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    let c = s.create_collection("C", Some(b)).unwrap();
    let z = s.create_collection("Z", None).unwrap();
    let (na, nb, nc, nz) = (
        note(&s, "in a", Some(a)),
        note(&s, "in b", Some(b)),
        note(&s, "in c", Some(c)),
        note(&s, "in z", Some(z)),
    );
    let before = seq(&s);
    events.take();
    s.delete_collection(&a, false).unwrap();
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged]);
    assert_eq!(seq(&s), before + 6);
    assert_eq!(names(&s), vec!["Z"]);
    let mut u = unsorted(&s);
    u.sort();
    let mut want = vec![na, nb, nc];
    want.sort();
    assert_eq!(u, want);
    assert_eq!(in_collection(&s, z), vec![nz]);
    assert!(s.trash(lp_model::wall_ms()).unwrap().is_empty());
    let counts = s.library_counts().unwrap();
    assert_eq!((counts.all, counts.unsorted, counts.trash), (4, 3, 0));
    // The records stay as deleted collections (they sync as such).
    for id in [a, b, c] {
        assert!(s
            .collection_record(&id)
            .unwrap()
            .unwrap()
            .deleted
            .value
            .is_some());
    }
}

#[test]
fn delete_with_contents_moves_the_whole_subtree_to_recently_deleted() {
    // Case: A > B with two notes in A and one in B, plus a note in Unsorted.
    // delete_collection(A, delete_contents = true).
    // Expected: A and B are gone; the three notes are in Recently Deleted (30 days left);
    // the Unsorted note is the only live favorite.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    let mut inside = vec![
        note(&s, "a1", Some(a)),
        note(&s, "a2", Some(a)),
        note(&s, "b1", Some(b)),
    ];
    let outside = note(&s, "free", None);
    s.delete_collection(&a, true).unwrap();
    assert!(s.collections().unwrap().is_empty());
    assert_eq!(
        ids_of(&s.list(&ListQuery::default()).unwrap()),
        vec![outside]
    );
    let t = s.trash(lp_model::wall_ms()).unwrap();
    let mut trashed: Vec<RecordId> = t.iter().map(|i| i.id).collect();
    trashed.sort();
    inside.sort();
    assert_eq!(trashed, inside);
    assert!(t.iter().all(|i| i.days_left == 30));
    let counts = s.library_counts().unwrap();
    assert_eq!((counts.all, counts.unsorted, counts.trash), (1, 1, 3));
}

#[test]
fn restoring_after_the_collection_was_deleted_returns_to_unsorted() {
    // Case: (1) a note is trashed, then its collection is deleted keeping contents;
    // (2) a collection is deleted with contents. Both notes are then restored.
    // Expected: both come back live in Unsorted (collection None), with their bodies.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c1 = s.create_collection("C1", None).unwrap();
    let c2 = s.create_collection("C2", None).unwrap();
    let n1 = note(&s, "first", Some(c1));
    let n2 = note(&s, "second", Some(c2));
    s.delete(&[n1]).unwrap();
    s.delete_collection(&c1, false).unwrap();
    // The trashed note was not touched by the collection delete: it still names C1.
    assert_eq!(
        s.favorite_record(&n1).unwrap().unwrap().collection.value,
        Some(c1)
    );
    s.delete_collection(&c2, true).unwrap();
    s.restore(&[n1, n2]).unwrap();
    for (id, body) in [(n1, "first"), (n2, "second")] {
        let d = s.favorite(&id).unwrap();
        assert_eq!(
            (d.summary.collection, d.deleted_at, d.body.as_deref()),
            (None, None, Some(body))
        );
    }
}

#[test]
fn restoring_into_a_collection_that_still_exists_keeps_it() {
    // Case: a note in collection C is deleted and restored while C still exists.
    // Expected: it is back in C.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    let n = note(&s, "x", Some(c));
    s.delete(&[n]).unwrap();
    s.restore(&[n]).unwrap();
    assert_eq!(in_collection(&s, c), vec![n]);
}

#[test]
fn deleting_a_sub_collection_leaves_parent_and_siblings() {
    // Case: A > (B, C); delete B with contents.
    // Expected: A and C remain with their notes; only B's note is in Recently Deleted.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    let c = s.create_collection("C", Some(a)).unwrap();
    let (na, nb, nc) = (
        note(&s, "na", Some(a)),
        note(&s, "nb", Some(b)),
        note(&s, "nc", Some(c)),
    );
    s.delete_collection(&b, true).unwrap();
    assert_eq!(names(&s), vec!["A", "C"]);
    assert_eq!(in_collection(&s, a), vec![na]);
    assert_eq!(in_collection(&s, c), vec![nc]);
    assert_eq!(
        s.trash(lp_model::wall_ms())
            .unwrap()
            .iter()
            .map(|t| t.id)
            .collect::<Vec<_>>(),
        vec![nb]
    );
}

#[test]
fn deleting_twice_is_a_no_op_and_unknown_is_not_found() {
    // Case: delete a collection, delete it again, delete an unknown id.
    // Expected: the second delete returns Ok and writes nothing; the unknown id returns
    // NotFound("collection <id>").
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    s.delete_collection(&c, true).unwrap();
    let before = seq(&s);
    assert_eq!(s.delete_collection(&c, true), Ok(()));
    assert_eq!(s.delete_collection(&c, false), Ok(()));
    assert_eq!(seq(&s), before);
    let ghost = RecordId::new();
    assert_eq!(
        s.delete_collection(&ghost, false),
        Err(CoreError::NotFound(format!("collection {ghost}")))
    );
}

#[test]
fn an_empty_collection_deletes_cleanly() {
    // Case: delete a collection that holds nothing.
    // Expected: exactly one change-log entry (the collection); no favorites touched.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let keep = note(&s, "keep", None);
    let c = s.create_collection("Empty", None).unwrap();
    let before = seq(&s);
    s.delete_collection(&c, true).unwrap();
    assert_eq!(seq(&s), before + 1);
    assert_eq!(ids_of(&s.list(&ListQuery::default()).unwrap()), vec![keep]);
}

#[test]
fn a_deleted_collection_filter_lists_nothing() {
    // Case: list favorites filtered by a collection that was deleted keeping its contents,
    // and by an unknown collection id.
    // Expected: both lists are empty (the notes are in Unsorted now).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    note(&s, "x", Some(c));
    s.delete_collection(&c, false).unwrap();
    assert!(in_collection(&s, c).is_empty());
    assert!(in_collection(&s, RecordId::new()).is_empty());
    assert_eq!(unsorted(&s).len(), 1);
}

#[test]
fn a_deleted_collection_arriving_by_sync_disappears_from_the_list() {
    // Case: a collection synced from another device, then its deleted state arrives.
    // Expected: listed after the first merge, not listed after the second.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut rec = CollectionRecord::new(
        RecordId::new(),
        REMOTE,
        Hlc::new(1_000, 0),
        "Shared".into(),
        None,
        0,
    );
    s.put_merged(SyncRecord::Collection(rec.clone()), vec![])
        .unwrap();
    assert_eq!(names(&s), vec!["Shared"]);
    let (dot, hlc) = rec.begin_edit(REMOTE, Hlc::new(2_000, 0));
    rec.deleted = lp_model::Field::new(Some(hlc), dot, hlc);
    s.put_merged(SyncRecord::Collection(rec.clone()), vec![])
        .unwrap();
    assert!(s.collections().unwrap().is_empty());
    assert!(s.get(RecordKind::Collection, &rec.id).unwrap().is_some());
}

// ---------------------------------------------------------------------------------------
// Team / Only me
// ---------------------------------------------------------------------------------------

#[test]
fn new_favorites_take_the_visibility_of_their_collection() {
    // Case: a Team collection and a private one; a note and an imported file are created in
    // each, and one note in Unsorted.
    // Expected: in the Team collection both are Visibility::Team (detail.team = true); in the
    // private collection and in Unsorted there is no explicit visibility (team = false).
    let dir = tempfile::tempdir().unwrap();
    let (s, _me) = anna(dir.path());
    let team = s.create_collection("Team", None).unwrap();
    s.set_collection_team(&team, true).unwrap();
    let mine = s.create_collection("Mine", None).unwrap();
    let file = write_file(dir.path(), "menu.pdf", b"menu");
    let rows = [
        (
            "team note",
            note(&s, "t", Some(team)),
            Some(Visibility::Team),
        ),
        (
            "team file",
            s.import_file(&file, None, Some(team)).unwrap().favorite_id,
            Some(Visibility::Team),
        ),
        ("private note", note(&s, "p", Some(mine)), None),
        (
            "private file",
            s.import_file(&file, None, Some(mine)).unwrap().favorite_id,
            None,
        ),
        ("unsorted note", note(&s, "u", None), None),
    ];
    for (label, id, want) in rows {
        assert_eq!(vis(&s, &id), want, "{label}");
        assert_eq!(s.favorite(&id).unwrap().team, want.is_some(), "{label}");
    }
    assert!(info(&s, team).team);
    assert!(!info(&s, mine).team);
}

#[test]
fn moving_between_team_and_private_places_sets_visibility() {
    // Case: a note is moved Unsorted → Team A → Team B → private P → Team A → Unsorted.
    // Expected: visibility None → Team → Team → Private(me) → Team → Private(me).
    let dir = tempfile::tempdir().unwrap();
    let (s, me) = anna(dir.path());
    let ta = s.create_collection("TA", None).unwrap();
    let tb = s.create_collection("TB", None).unwrap();
    s.set_collection_team(&ta, true).unwrap();
    s.set_collection_team(&tb, true).unwrap();
    let p = s.create_collection("P", None).unwrap();
    let n = note(&s, "x", None);
    assert_eq!(vis(&s, &n), None);
    let steps = [
        ("into Team A", Some(ta), Some(Visibility::Team)),
        ("to Team B", Some(tb), Some(Visibility::Team)),
        ("to private P", Some(p), Some(Visibility::Private(me))),
        ("back to Team A", Some(ta), Some(Visibility::Team)),
        ("out to Unsorted", None, Some(Visibility::Private(me))),
    ];
    for (label, dest, want) in steps {
        s.move_to(&[n], dest).unwrap();
        assert_eq!(vis(&s, &n), want, "{label}");
        assert_eq!(s.favorite(&n).unwrap().summary.collection, dest, "{label}");
    }
}

#[test]
fn a_never_shared_favorite_stays_without_visibility_when_moved_privately() {
    // Case: a note moves Unsorted → private P → private Q → Unsorted (never into a Team collection).
    // Expected: its visibility field stays absent the whole time ("never shared").
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = anna(dir.path());
    let p = s.create_collection("P", None).unwrap();
    let q = s.create_collection("Q", None).unwrap();
    let n = note(&s, "x", None);
    for dest in [Some(p), Some(q), None] {
        s.move_to(&[n], dest).unwrap();
        assert_eq!(vis(&s, &n), None, "{dest:?}");
    }
}

#[test]
fn team_switch_is_idempotent_and_covers_trashed_favorites() {
    // Case: collection C with a live note and a trashed note; Team on, Team on again,
    // Team off, Team off again.
    // Expected: first "on" writes 3 changes (collection + 2 favorites, the trashed one
    // included); the second writes nothing; "off" writes 3; the second "off" nothing.
    // Visibility: Team after on, Private(me) after off, for collection and both notes.
    let dir = tempfile::tempdir().unwrap();
    let (s, me) = anna(dir.path());
    let c = s.create_collection("C", None).unwrap();
    let live = note(&s, "live", Some(c));
    let trashed = note(&s, "trashed", Some(c));
    s.delete(&[trashed]).unwrap();
    let n0 = seq(&s);

    s.set_collection_team(&c, true).unwrap();
    assert_eq!(seq(&s), n0 + 3);
    s.set_collection_team(&c, true).unwrap();
    assert_eq!(seq(&s), n0 + 3);
    assert_eq!(coll_vis(&s, &c), Some(Visibility::Team));
    assert_eq!(vis(&s, &live), Some(Visibility::Team));
    assert_eq!(vis(&s, &trashed), Some(Visibility::Team));

    s.set_collection_team(&c, false).unwrap();
    assert_eq!(seq(&s), n0 + 6);
    s.set_collection_team(&c, false).unwrap();
    assert_eq!(seq(&s), n0 + 6);
    assert_eq!(coll_vis(&s, &c), Some(Visibility::Private(me)));
    assert_eq!(vis(&s, &live), Some(Visibility::Private(me)));
    assert_eq!(vis(&s, &trashed), Some(Visibility::Private(me)));
    assert!(!info(&s, c).team);
}

#[test]
fn team_switch_on_a_sub_collection_leaves_the_parent_private() {
    // Case: A > B, a note in each; Team is switched on for B only.
    // Expected: B and its note are Team; A and its note have no visibility.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = anna(dir.path());
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", Some(a)).unwrap();
    let (na, nb) = (note(&s, "na", Some(a)), note(&s, "nb", Some(b)));
    s.set_collection_team(&b, true).unwrap();
    assert_eq!(
        (coll_vis(&s, &a), coll_vis(&s, &b)),
        (None, Some(Visibility::Team))
    );
    assert_eq!((vis(&s, &na), vis(&s, &nb)), (None, Some(Visibility::Team)));
    assert_eq!((info(&s, a).team, info(&s, b).team), (false, true));
}

#[test]
fn a_collection_created_in_a_team_collection_is_shared_and_elsewhere_is_not() {
    // Case: sub-collections created under a Team collection and under a private one.
    // Expected: the first is Team from the start; the second has no visibility.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = anna(dir.path());
    let team = s.create_collection("Team", None).unwrap();
    s.set_collection_team(&team, true).unwrap();
    let mine = s.create_collection("Mine", None).unwrap();
    let under_team = s.create_collection("Sub", Some(team)).unwrap();
    let under_mine = s.create_collection("Sub", Some(mine)).unwrap();
    assert_eq!(coll_vis(&s, &under_team), Some(Visibility::Team));
    assert_eq!(coll_vis(&s, &under_mine), None);
}

#[test]
fn moving_a_team_collection_out_of_its_team_parent_keeps_it_shared() {
    // Case: Team collection T with sub-collection S (shared with it); S is moved to the top level.
    // Characterization: only moving *into* a Team collection changes sharing (doc comment on
    // set_collection_parent); moving out leaves the Team switch as the user set it.
    // Expected: S is still Team.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = anna(dir.path());
    let t = s.create_collection("T", None).unwrap();
    s.set_collection_team(&t, true).unwrap();
    let sub = s.create_collection("S", Some(t)).unwrap();
    s.set_collection_parent(&sub, None).unwrap();
    assert_eq!(coll_vis(&s, &sub), Some(Visibility::Team));
    assert!(info(&s, sub).team);
}

#[test]
fn deleting_a_team_collection_keeping_contents_leaves_the_favorites_shared() {
    // Case: a Team collection with one note is deleted with delete_contents = false.
    // Characterization (intent not written down): the note lands in Unsorted on every
    // device and keeps Visibility::Team, so no teammate loses it; move_to(None), by
    // contrast, makes a favorite private to the mover.
    // Expected: collection None, visibility still Team.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = anna(dir.path());
    let t = s.create_collection("T", None).unwrap();
    s.set_collection_team(&t, true).unwrap();
    let n = note(&s, "shared", Some(t));
    s.delete_collection(&t, false).unwrap();
    assert_eq!(s.favorite(&n).unwrap().summary.collection, None);
    assert_eq!(vis(&s, &n), Some(Visibility::Team));
}

#[test]
fn without_a_people_source_the_store_uses_the_single_person_view() {
    // Case: a store with no people source; a Team collection is switched off.
    // Expected: my_person() is the all-zero id of the single-person view, and the collection
    // becomes Private(that id).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert!(s.people().unwrap().is_single());
    assert_eq!(s.my_person().unwrap(), DeviceId::default());
    let c = s.create_collection("C", None).unwrap();
    s.set_collection_team(&c, true).unwrap();
    s.set_collection_team(&c, false).unwrap();
    assert_eq!(
        coll_vis(&s, &c),
        Some(Visibility::Private(DeviceId::default()))
    );
}
