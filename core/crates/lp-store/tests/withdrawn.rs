//! Withdrawn copies (records that became private to another person): they are kept only so
//! sync can relay them, and must never be listed, opened, edited, used as a destination or
//! collected. Also `favorite_for_hash`, which attributes a transfer to a favorite.

mod common;

use common::*;
use lp_model::{
    CollectionRecord, CoreError, FavoriteKind, FavoriteRecord, Field, Hlc, RecordId, RecordKind,
    SyncRecord, SyncStore, Visibility, TRASH_RETENTION_MS,
};
use lp_store::{ConflictChoice, ListQuery, LocalState, Store};

/// A withdrawn copy of a favorite that is private to another person.
fn hidden_favorite(s: &Store, deleted: Option<Hlc>) -> FavoriteRecord {
    let mut rec = remote_text_record("secret title", "secret body");
    let dot = rec.title.dot;
    rec.visibility = Some(Field::new(
        Visibility::Private(REMOTE),
        dot,
        Hlc::new(1_000, 0),
    ));
    if let Some(d) = deleted {
        rec.deleted = Field::new(Some(d), dot, d);
    }
    lp_sync::merge::hide_favorite(&mut rec);
    put(s, &rec);
    rec
}

/// A withdrawn copy of a collection that is private to another person.
fn hidden_collection(s: &Store) -> CollectionRecord {
    let mut rec = CollectionRecord::new(
        RecordId::new(),
        REMOTE,
        Hlc::new(1_000, 0),
        "Private plans".into(),
        None,
        3,
    );
    rec.visibility = Some(Field::new(
        Visibility::Private(REMOTE),
        rec.name.dot,
        Hlc::new(1_000, 0),
    ));
    lp_sync::merge::hide_collection(&mut rec);
    s.put_merged(SyncRecord::Collection(rec.clone()), vec![])
        .unwrap();
    rec
}

#[test]
fn a_withdrawn_favorite_is_invisible_everywhere() {
    // Case: a withdrawn copy of another person's favorite is stored next to one own note.
    // Expected: it is in no list, search, trash or duplicate suggestion; the counts see only
    // the own note; favorite() says NotFound; it has no file state. The record itself is
    // kept (favorite_record, get, record_index, the change feed) so sync can relay it, and
    // it carries no content.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let own = s
        .create_text(FavoriteKind::Text, None, "secret body", None)
        .unwrap();
    let h = hidden_favorite(&s, None);
    assert_eq!(ids_of(&s.list(&ListQuery::default()).unwrap()), vec![own]);
    assert_eq!(ids_of(&s.search("secret", 10).unwrap()), vec![own]);
    assert_eq!(ids_of(&s.search("se", 10).unwrap()), vec![own]);
    assert!(s.trash(lp_model::wall_ms()).unwrap().is_empty());
    assert_eq!(s.duplicate_suggestions().unwrap(), vec![]);
    let c = s.library_counts().unwrap();
    assert_eq!((c.all, c.unsorted, c.trash), (1, 1, 0));
    assert_eq!(
        s.favorite(&h.id).map(|_| ()),
        Err(CoreError::NotFound(format!("favorite {}", h.id)))
    );
    assert_eq!(s.local_state(&h.id), Ok(LocalState::None));
    assert_eq!(s.favorite_file_path(&h.id), Ok(None));

    let stored = s.favorite_record(&h.id).unwrap().unwrap();
    assert!(stored.hidden);
    assert_eq!(
        (stored.title.value.as_str(), stored.body.value.clone()),
        ("", None)
    );
    assert_eq!(
        s.get(RecordKind::Favorite, &h.id).unwrap(),
        Some(SyncRecord::Favorite(stored))
    );
    assert_eq!(s.record_index().unwrap().len(), 2);
    assert_eq!(s.changes_since(0, 10).unwrap().records.len(), 2);
}

#[test]
fn a_withdrawn_favorite_cannot_be_edited_by_any_call() {
    // Case: every editing call is tried on a withdrawn copy.
    // Expected: update, set_tags, set_pinned, move_to, delete, restore and purge return
    // NotFound("favorite <id>"); set_thumbnail returns Invalid("favorite has no file");
    // resolve_conflict returns Ok(None); nothing is written and the record is unchanged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = hidden_favorite(&s, None);
    let before = s.favorite_record(&h.id).unwrap();
    let n = seq(&s);
    let nf = Err(CoreError::NotFound(format!("favorite {}", h.id)));
    assert_eq!(s.update(&h.id, Some("mine"), None, None), nf);
    assert_eq!(s.set_tags(&h.id, &["t".to_string()]), nf);
    assert_eq!(s.set_pinned(&h.id, true), nf);
    assert_eq!(s.move_to(&[h.id], None), nf);
    assert_eq!(s.delete(&[h.id]), nf);
    assert_eq!(s.restore(&[h.id]), nf);
    assert_eq!(s.purge(&[h.id]), nf);
    assert_eq!(
        s.set_thumbnail(&h.id, b"jpeg").map(|_| ()),
        Err(CoreError::Invalid("favorite has no file".into()))
    );
    assert_eq!(s.resolve_conflict(&h.id, ConflictChoice::A), Ok(None));
    assert_eq!(s.favorite_record(&h.id).unwrap(), before);
    assert_eq!(seq(&s), n);
    assert_eq!(count_files(&s.paths().assets), 0);
}

#[test]
fn a_withdrawn_favorite_is_never_purged_or_collected() {
    // Case: a withdrawn copy whose owner deleted it 60 days ago; expiry, maintenance and
    // tombstone collection run.
    // Expected: purge_expired returns 0; collectable_tombstones is empty; drop_tombstones
    // returns 0; the copy is still stored and still hidden; was_collected is false.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = 1_800_000_000_000u64;
    let h = hidden_favorite(&s, Some(Hlc::new(now - 2 * TRASH_RETENTION_MS, 0)));
    assert_eq!(s.purge_expired(now).unwrap(), 0);
    assert_eq!(s.run_maintenance(Some(now)).unwrap().trash_purged, 0);
    assert_eq!(s.collectable_tombstones(seq(&s)).unwrap(), vec![]);
    assert_eq!(s.drop_tombstones(&[h.id]).unwrap(), 0);
    assert!(s.favorite_record(&h.id).unwrap().unwrap().hidden);
    assert!(!s.was_collected(&h.id).unwrap());
    assert_eq!(
        s.favorite_state_counts().unwrap().0,
        0,
        "not counted as live"
    );
}

#[test]
fn a_withdrawn_favorite_becomes_visible_again_when_it_is_shared() {
    // Case: a withdrawn copy; then the owner shares the favorite with the team and its full
    // record arrives (a newer write).
    // Expected: afterwards the favorite is listed and searchable with its content.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = hidden_favorite(&s, None);
    let mut full = remote_text_record("secret title", "secret body");
    full.id = h.id;
    full.vv = h.vv.clone();
    let hlc = Hlc::new(9_000, 0);
    let (dot, _) = full.begin_edit(REMOTE, hlc);
    full.visibility = Some(Field::new(Visibility::Team, dot, hlc));
    put(&s, &full);
    let d = s.favorite(&h.id).unwrap();
    assert_eq!(
        (d.summary.title.as_str(), d.body.as_deref(), d.team),
        ("secret title", Some("secret body"), true)
    );
    assert_eq!(ids_of(&s.search("secret", 10).unwrap()), vec![h.id]);
}

#[test]
fn a_withdrawn_collection_is_not_listed_and_cannot_be_edited_or_deleted() {
    // Case: a withdrawn copy of another person's collection; every collection call is tried.
    // Expected: it is not in collections(); rename, recolour, re-parent, Team switch and
    // delete (with or without contents) return NotFound("collection <id>"); nothing is
    // written and the stored copy is unchanged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mine = s.create_collection("Mine", None).unwrap();
    let h = hidden_collection(&s);
    assert_eq!(
        s.collections()
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![mine]
    );
    let before = s.collection_record(&h.id).unwrap();
    let n = seq(&s);
    let nf = Err(CoreError::NotFound(format!("collection {}", h.id)));
    assert_eq!(s.rename_collection(&h.id, "Taken over"), nf);
    assert_eq!(s.set_collection_color(&h.id, 5), nf);
    assert_eq!(s.set_collection_parent(&h.id, Some(mine)), nf);
    assert_eq!(s.set_collection_team(&h.id, true), nf);
    assert_eq!(s.delete_collection(&h.id, false), nf);
    assert_eq!(s.delete_collection(&h.id, true), nf);
    assert_eq!(s.collection_record(&h.id).unwrap(), before);
    assert_eq!(seq(&s), n);
}

#[test]
fn a_withdrawn_collection_is_never_a_destination() {
    // Case: creating a note, importing a file, creating a sub-collection, moving a note and
    // moving a collection into a withdrawn collection.
    // Expected: each returns NotFound("collection <id>"); nothing is created or moved and
    // no file is left in assets/ or import-tmp/.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = hidden_collection(&s);
    let own_note = s
        .create_text(FavoriteKind::Text, None, "mine", None)
        .unwrap();
    let own_coll = s.create_collection("Mine", None).unwrap();
    let file = write_file(src.path(), "f.bin", b"file bytes");
    let n = seq(&s);
    let nf = CoreError::NotFound(format!("collection {}", h.id));
    assert_eq!(
        s.create_text(FavoriteKind::Text, None, "x", Some(h.id)),
        Err(nf.clone())
    );
    assert_eq!(
        s.import_file(&file, None, Some(h.id)).map(|_| ()),
        Err(nf.clone())
    );
    assert_eq!(s.create_collection("Sub", Some(h.id)), Err(nf.clone()));
    assert_eq!(s.move_to(&[own_note], Some(h.id)), Err(nf.clone()));
    assert_eq!(s.set_collection_parent(&own_coll, Some(h.id)), Err(nf));
    assert_eq!(seq(&s), n);
    assert_eq!(s.library_counts().unwrap().all, 1);
    assert_eq!(s.favorite(&own_note).unwrap().summary.collection, None);
    assert_eq!(
        s.collection_record(&own_coll)
            .unwrap()
            .unwrap()
            .parent
            .value,
        None
    );
    assert_eq!(count_files(&s.paths().assets), 0);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
}

// ---------------------------------------------------------------------------------------
// favorite_for_hash
// ---------------------------------------------------------------------------------------

#[test]
fn favorite_for_hash_prefers_live_favorites_and_files_over_thumbnails() {
    // Case: hash H is (1) the file of a favorite in Recently Deleted, (2) the thumbnail of a
    // live favorite and (3) the file of another live favorite.
    // Expected: favorite_for_hash(H) = (the live favorite whose *file* it is, thumbnail =
    // false). After that one is trashed: (the live favorite whose thumbnail it is, true).
    // After that one is trashed too: one of the trashed file owners, thumbnail = false.
    // After all are purged: None.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h_bytes = b"shared hash bytes";
    let p = write_file(src.path(), "h.bin", h_bytes);
    let trashed_owner = s.import_file(&p, None, None).unwrap().favorite_id;
    s.delete(&[trashed_owner]).unwrap();
    let other = write_file(src.path(), "other.png", b"another file");
    let thumb_owner = s.import_file(&other, None, None).unwrap().favorite_id;
    assert_eq!(
        s.set_thumbnail(&thumb_owner, h_bytes).unwrap(),
        sha(h_bytes)
    );
    let live_owner = s.import_file(&p, None, None).unwrap().favorite_id;

    assert_eq!(
        s.favorite_for_hash(&sha(h_bytes)).unwrap(),
        Some((live_owner, false))
    );
    s.delete(&[live_owner]).unwrap();
    assert_eq!(
        s.favorite_for_hash(&sha(h_bytes)).unwrap(),
        Some((thumb_owner, true))
    );
    s.delete(&[thumb_owner]).unwrap();
    let (id, is_thumb) = s.favorite_for_hash(&sha(h_bytes)).unwrap().unwrap();
    assert!(!is_thumb);
    assert!(id == trashed_owner || id == live_owner);
    s.purge(&[trashed_owner, live_owner, thumb_owner]).unwrap();
    assert_eq!(s.favorite_for_hash(&sha(h_bytes)).unwrap(), None);
}
