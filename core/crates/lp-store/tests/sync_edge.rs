//! The store side of sync: sequence numbers, the change feed (ordering, paging, each record
//! once), applying remote records (idempotent, stale, tombstones, collected ids), the record
//! index, file lookups, peer cursors, the membership log and conflict resolution.

mod common;

use common::*;
use lp_model::ids::Key32;
use lp_model::{
    AssetRef, CollectionRecord, ConflictCopy, ConflictField, ConflictSide, ConflictValue,
    CoreError, CoreEvent, DeviceId, DeviceKind, Dot, FavoriteKind, FavoriteRecord, Field, Hlc,
    MemberEntry, MemberOp, MergeBase, PeerCursor, RecordId, RecordKind, SyncRecord, SyncStore,
    Visibility,
};
use lp_store::{ConflictChoice, ListQuery, Profile, Store};

fn note(s: &Store, body: &str) -> RecordId {
    s.create_text(FavoriteKind::Text, None, body, None).unwrap()
}

fn fav(r: &SyncRecord) -> &FavoriteRecord {
    match r {
        SyncRecord::Favorite(f) => f,
        SyncRecord::Collection(_) => panic!("expected a favorite"),
    }
}

fn feed_ids(s: &Store, after: u64, limit: usize) -> Vec<RecordId> {
    s.changes_since(after, limit)
        .unwrap()
        .records
        .iter()
        .map(|r| r.id())
        .collect()
}

fn add_entry(device: DeviceId, name: &str, author: DeviceId, hlc: u64) -> MemberEntry {
    MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Add {
            device,
            name: name.into(),
            kind: DeviceKind::Iphone,
            sign_pub: Key32([1; 32]),
            dh_pub: Key32([2; 32]),
            person: None,
        },
        author,
        hlc: Hlc::new(hlc, 0),
        sig: vec![7; 64],
    }
}

fn entry(op: MemberOp, author: DeviceId, hlc: u64) -> MemberEntry {
    MemberEntry {
        id: RecordId::new(),
        op,
        author,
        hlc: Hlc::new(hlc, 0),
        sig: vec![7; 64],
    }
}

fn text_side(v: &str, device: DeviceId, counter: u64, ms: u64) -> ConflictSide {
    ConflictSide {
        value: ConflictValue::Text(Some(v.into())),
        dot: Dot { device, counter },
        hlc: Hlc::new(ms, 0),
    }
}

fn asset_ref(bytes: &[u8], name: &str) -> AssetRef {
    AssetRef {
        hash: sha(bytes),
        size: bytes.len() as u64,
        mime: "application/octet-stream".into(),
        filename: name.into(),
        thumb: None,
        info: None,
        thumb_size: None,
    }
}

/// Store `rec` together with the given conflicts, as a sync merge would.
fn put_with(s: &Store, rec: &FavoriteRecord, conflicts: Vec<ConflictCopy>) {
    s.put_merged(SyncRecord::Favorite(rec.clone()), conflicts)
        .unwrap();
}

// ---------------------------------------------------------------------------------------
// Sequence numbers
// ---------------------------------------------------------------------------------------

#[test]
fn current_seq_counts_changes_only() {
    // Case: a new store; one create; a no-op edit; a refused edit; a real edit; a history
    // clip; a settings change; a restart.
    // Expected: 0 → 1 → 1 → 1 → 2 → 2 → 2 → 2.
    let dir = tempfile::tempdir().unwrap();
    {
        let s = open(dir.path());
        assert_eq!(seq(&s), 0);
        let id = note(&s, "x");
        assert_eq!(seq(&s), 1);
        s.set_pinned(&id, false).unwrap();
        assert_eq!(seq(&s), 1);
        assert!(s.update(&id, None, Some(""), None).is_err());
        assert_eq!(seq(&s), 1);
        s.set_pinned(&id, true).unwrap();
        assert_eq!(seq(&s), 2);
        s.record_clip(lp_store::NewClip::text("clip")).unwrap();
        s.set_setting("k", &serde_json::json!(1)).unwrap();
        assert_eq!(seq(&s), 2);
    }
    assert_eq!(seq(&open(dir.path())), 2);
}

// ---------------------------------------------------------------------------------------
// Change feed
// ---------------------------------------------------------------------------------------

#[test]
fn change_feed_of_an_empty_store() {
    // Case: changes_since(0) and changes_since(5) on a store with no changes.
    // Expected: no records, more = false; last_seq 0, and 5 for the second call (a cursor
    // never moves backwards).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let b = s.changes_since(0, 10).unwrap();
    assert_eq!((b.records.len(), b.last_seq, b.more), (0, 0, false));
    let b = s.changes_since(5, 10).unwrap();
    assert_eq!((b.records.len(), b.last_seq, b.more), (0, 5, false));
}

#[test]
fn change_feed_is_ordered_by_latest_change_with_each_record_once() {
    // Case: note A (seq 1), collection C (2), note B (3), then A is edited twice (4, 5) and
    // C renamed (6).
    // Expected: changes_since(0) = [B, A, C] (order of each record's latest change: 3, 5, 6),
    // each once, carrying its current state (A's latest title, C's new name); last_seq 6.
    // changes_since(3) = [A, C]; (5) = [C]; (6) = [].
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = note(&s, "a");
    let c = s.create_collection("old name", None).unwrap();
    let b = note(&s, "b");
    s.update(&a, Some("a v2"), None, None).unwrap();
    s.update(&a, Some("a v3"), None, None).unwrap();
    s.rename_collection(&c, "new name").unwrap();

    let batch = s.changes_since(0, 100).unwrap();
    assert_eq!(
        batch.records.iter().map(|r| r.id()).collect::<Vec<_>>(),
        vec![b, a, c]
    );
    assert_eq!((batch.last_seq, batch.more), (6, false));
    assert_eq!(fav(&batch.records[1]).title.value, "a v3");
    assert_eq!(fav(&batch.records[1]).vv.get(&s.device_id()), 3);
    let SyncRecord::Collection(col) = &batch.records[2] else {
        panic!("third record is the collection")
    };
    assert_eq!(col.name.value, "new name");
    assert_eq!(
        batch.records.iter().map(|r| r.kind()).collect::<Vec<_>>(),
        vec![
            RecordKind::Favorite,
            RecordKind::Favorite,
            RecordKind::Collection
        ]
    );

    assert_eq!(feed_ids(&s, 3, 100), vec![a, c]);
    assert_eq!(feed_ids(&s, 5, 100), vec![c]);
    assert_eq!(feed_ids(&s, 6, 100), vec![]);
    assert_eq!(s.changes_since(6, 100).unwrap().last_seq, 6);
    assert_eq!(s.changes_since(99, 100).unwrap().last_seq, 99);
}

#[test]
fn change_feed_pages_cover_everything_exactly_once() {
    // Case: 5 notes (seq 1..5); the feed is read with limit 2 following last_seq.
    // Expected: pages [n0,n1] (last_seq 2, more), [n2,n3] (4, more), [n4] (5, done).
    // With limit 5 (exactly the number left): all 5 and more = false. With limit 4: 4 and
    // more = true. A limit of 0 behaves like 1.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let n: Vec<RecordId> = (0..5).map(|i| note(&s, &format!("n{i}"))).collect();
    let mut after = 0;
    let mut pages = Vec::new();
    loop {
        let b = s.changes_since(after, 2).unwrap();
        pages.push((
            b.records.iter().map(|r| r.id()).collect::<Vec<_>>(),
            b.last_seq,
            b.more,
        ));
        after = b.last_seq;
        if !b.more {
            break;
        }
    }
    assert_eq!(
        pages,
        vec![
            (vec![n[0], n[1]], 2, true),
            (vec![n[2], n[3]], 4, true),
            (vec![n[4]], 5, false),
        ]
    );
    let b = s.changes_since(0, 5).unwrap();
    assert_eq!((b.records.len(), b.last_seq, b.more), (5, 5, false));
    let b = s.changes_since(0, 4).unwrap();
    assert_eq!((b.records.len(), b.last_seq, b.more), (4, 4, true));
    let b = s.changes_since(0, 0).unwrap();
    assert_eq!((b.records.len(), b.last_seq, b.more), (1, 1, true));
    let b = s.changes_since(4, 0).unwrap();
    assert_eq!((b.records.len(), b.last_seq, b.more), (1, 5, false));
}

#[test]
fn a_record_edited_between_pages_is_sent_again_and_nothing_is_skipped() {
    // Case: notes n0..n3; page 1 (limit 2) returns n0, n1; then n0 is edited; the feed is
    // read on from the cursor.
    // Expected: the remaining pages contain n2, n3 and n0 again (its new state): nothing
    // changed after the cursor is ever missed.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let n: Vec<RecordId> = (0..4).map(|i| note(&s, &format!("n{i}"))).collect();
    let first = s.changes_since(0, 2).unwrap();
    assert_eq!(
        first.records.iter().map(|r| r.id()).collect::<Vec<_>>(),
        vec![n[0], n[1]]
    );
    s.update(&n[0], Some("edited"), None, None).unwrap();
    let rest = s.changes_since(first.last_seq, 100).unwrap();
    assert_eq!(
        rest.records.iter().map(|r| r.id()).collect::<Vec<_>>(),
        vec![n[2], n[3], n[0]]
    );
    assert_eq!(fav(&rest.records[2]).title.value, "edited");
    assert_eq!((rest.last_seq, rest.more), (5, false));
}

#[test]
fn change_feed_carries_trash_tombstones_and_deleted_collections() {
    // Case: a trashed note, a purged note, a deleted collection and a live note.
    // Expected: the feed has all four records: the trashed one with `deleted` set, the purged
    // one with purged = true and no content, the collection with `deleted` set. After the
    // tombstone is dropped (collected) it no longer appears, and last_seq stays the same.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let live = note(&s, "live");
    let trashed = note(&s, "trashed");
    let purged = note(&s, "purged");
    let c = s.create_collection("c", None).unwrap();
    s.delete(&[trashed, purged]).unwrap();
    s.purge(&[purged]).unwrap();
    s.delete_collection(&c, false).unwrap();
    let b = s.changes_since(0, 100).unwrap();
    assert_eq!(b.records.len(), 4);
    let by_id = |id: RecordId| b.records.iter().find(|r| r.id() == id).unwrap();
    assert!(fav(by_id(live)).is_live());
    assert!(fav(by_id(trashed)).in_trash());
    let p = fav(by_id(purged));
    assert!(p.purged && p.title.value.is_empty() && p.body.value.is_none());
    let SyncRecord::Collection(col) = by_id(c) else {
        panic!()
    };
    assert!(col.deleted.value.is_some());

    let last = b.last_seq;
    assert_eq!(s.drop_tombstones(&[purged]).unwrap(), 1);
    let b = s.changes_since(0, 100).unwrap();
    assert_eq!(b.records.len(), 3);
    assert!(b.records.iter().all(|r| r.id() != purged));
    assert_eq!(b.last_seq, last);
}

#[test]
fn change_feed_survives_compaction_and_restart() {
    // Case: three records with several edits; the change log is compacted; the store is reopened.
    // Expected: changes_since(0) returns the same ids in the same order with the same
    // last_seq before compaction, after it, and after the restart.
    let dir = tempfile::tempdir().unwrap();
    let (before, last);
    {
        let s = open(dir.path());
        let a = note(&s, "a");
        let b = note(&s, "b");
        let c = note(&s, "c");
        s.update(&a, Some("a2"), None, None).unwrap();
        s.set_pinned(&c, true).unwrap();
        s.update(&b, Some("b2"), None, None).unwrap();
        before = feed_ids(&s, 0, 100);
        last = s.changes_since(0, 100).unwrap().last_seq;
        assert_eq!(before, vec![a, c, b]);
        assert_eq!(s.compact_change_log().unwrap(), 3);
        assert_eq!(feed_ids(&s, 0, 100), before);
        assert_eq!(s.changes_since(0, 100).unwrap().last_seq, last);
    }
    let s = open(dir.path());
    assert_eq!(feed_ids(&s, 0, 100), before);
    assert_eq!(s.changes_since(0, 100).unwrap().last_seq, last);
    assert_eq!(seq(&s), 6);
}

// ---------------------------------------------------------------------------------------
// get / record index / file lookups
// ---------------------------------------------------------------------------------------

#[test]
fn get_by_kind_and_id() {
    // Case: a note and a collection; each id is looked up under both kinds; an unknown id.
    // Expected: found only under its own kind; the other kind and the unknown id give None.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let n = note(&s, "n");
    let c = s.create_collection("c", None).unwrap();
    assert_eq!(
        s.get(RecordKind::Favorite, &n).unwrap().map(|r| r.id()),
        Some(n)
    );
    assert_eq!(
        s.get(RecordKind::Collection, &c).unwrap().map(|r| r.kind()),
        Some(RecordKind::Collection)
    );
    assert_eq!(s.get(RecordKind::Collection, &n).unwrap(), None);
    assert_eq!(s.get(RecordKind::Favorite, &c).unwrap(), None);
    assert_eq!(s.get(RecordKind::Favorite, &RecordId::new()).unwrap(), None);
    // get returns exactly the stored record.
    assert_eq!(
        s.get(RecordKind::Favorite, &n).unwrap(),
        s.favorite_record(&n).unwrap().map(SyncRecord::Favorite)
    );
    assert_eq!(
        s.get(RecordKind::Collection, &c).unwrap(),
        s.collection_record(&c).unwrap().map(SyncRecord::Collection)
    );
}

#[test]
fn record_index_lists_every_record_with_its_version_vector() {
    // Case: a live note edited once (vv 2), a trashed note (2), a tombstone (3), a deleted
    // collection (2) and a live collection (1).
    // Expected: record_index has exactly those five entries with the kinds and version
    // vectors of the stored records; after dropping the tombstone, four.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let me = s.device_id();
    let live = note(&s, "live");
    s.set_pinned(&live, true).unwrap();
    let trashed = note(&s, "trashed");
    let purged = note(&s, "purged");
    s.delete(&[trashed, purged]).unwrap();
    s.purge(&[purged]).unwrap();
    let gone = s.create_collection("gone", None).unwrap();
    s.delete_collection(&gone, false).unwrap();
    let kept = s.create_collection("kept", None).unwrap();
    let mut index: Vec<(RecordKind, RecordId, u64)> = s
        .record_index()
        .unwrap()
        .into_iter()
        .map(|(k, id, vv)| {
            assert_eq!(vv.0.len(), 1, "only this device wrote");
            (k, id, vv.get(&me))
        })
        .collect();
    index.sort_by_key(|x| x.1);
    let mut want = vec![
        (RecordKind::Favorite, live, 2),
        (RecordKind::Favorite, trashed, 2),
        (RecordKind::Favorite, purged, 3),
        (RecordKind::Collection, gone, 2),
        (RecordKind::Collection, kept, 1),
    ];
    want.sort_by_key(|x| x.1);
    assert_eq!(index, want);
    s.drop_tombstones(&[purged]).unwrap();
    assert_eq!(s.record_index().unwrap().len(), 4);
}

#[test]
fn favorites_with_asset_finds_file_thumbnail_and_conflict_side() {
    // Case: favorite A has file X and thumbnail T; favorite B (in Recently Deleted) also has
    // file X; favorite C has file Y with a stored conflict whose other side is file Z.
    // Expected: X → {A, B}; T → {A}; Y → {C}; Z → {C}; an unknown hash → Some(empty).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let px = write_file(src.path(), "x.bin", b"file X");
    let a = s.import_file(&px, None, None).unwrap().favorite_id;
    let t = s.set_thumbnail(&a, b"thumb T").unwrap();
    let b = s.import_file(&px, None, None).unwrap().favorite_id;
    s.delete(&[b]).unwrap();
    let c = remote_file_record(b"file Y", "y.bin", None);
    let side = |bytes: &[u8], counter| ConflictSide {
        value: ConflictValue::Asset(Some(asset_ref(bytes, "y.bin"))),
        dot: Dot {
            device: REMOTE,
            counter,
        },
        hlc: Hlc::new(1_000, 0),
    };
    put_with(
        &s,
        &c,
        vec![ConflictCopy {
            favorite_id: c.id,
            field: ConflictField::Asset,
            a: side(b"file Y", 1),
            b: side(b"file Z", 2),
        }],
    );
    let ids = |bytes: &[u8]| -> Vec<RecordId> {
        let mut v: Vec<RecordId> = s
            .favorites_with_asset(&sha(bytes))
            .unwrap()
            .expect("the store always knows")
            .iter()
            .map(|f| f.id)
            .collect();
        v.sort();
        v.dedup();
        v
    };
    let mut ab = vec![a, b];
    ab.sort();
    assert_eq!(ids(b"file X"), ab);
    assert_eq!(
        s.favorites_with_asset(&t)
            .unwrap()
            .unwrap()
            .iter()
            .map(|f| f.id)
            .collect::<Vec<_>>(),
        vec![a]
    );
    assert_eq!(ids(b"file Y"), vec![c.id]);
    assert_eq!(ids(b"file Z"), vec![c.id]);
    assert_eq!(ids(b"unknown"), vec![]);
}

// ---------------------------------------------------------------------------------------
// Applying remote records
// ---------------------------------------------------------------------------------------

#[test]
fn a_new_remote_record_is_stored_logged_indexed_and_announced() {
    // Case: a text record from another device is merged into an empty store.
    // Expected: merge_put returns true; the merge function saw no local record, no conflicts
    // and collected = false; the record is stored unchanged; seq 0 → 1; one LibraryChanged
    // event; the favorite is listed, searchable, and credited to the other device.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let rec = remote_text_record("From phone", "hello from the phone");
    let mut seen = None;
    let wrote = s
        .merge_put(RecordKind::Favorite, &rec.id, &mut |b: &MergeBase<'_>| {
            seen = Some((b.local.is_none(), b.conflicts.len(), b.collected));
            Ok(Some((SyncRecord::Favorite(rec.clone()), Vec::new())))
        })
        .unwrap();
    assert!(wrote);
    assert_eq!(seen, Some((true, 0, false)));
    assert_eq!(s.favorite_record(&rec.id).unwrap(), Some(rec.clone()));
    assert_eq!(seq(&s), 1);
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged]);
    let l = s.list(&ListQuery::default()).unwrap();
    assert_eq!(titles_of(&l), vec!["From phone"]);
    assert_eq!(l[0].origin_device, REMOTE);
    assert_eq!(l[0].last_change_seq, 1);
    assert_eq!(ids_of(&s.search("phone", 10).unwrap()), vec![rec.id]);
}

#[test]
fn applying_the_same_record_again_is_a_no_op() {
    // Case: the same remote favorite and the same remote collection are applied three times.
    // Expected: only the first application of each writes (seq 2 in total); later ones emit
    // no event and leave the stored record identical.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let rec = remote_text_record("T", "B");
    let col = CollectionRecord::new(
        RecordId::new(),
        REMOTE,
        Hlc::new(500, 0),
        "C".into(),
        None,
        1,
    );
    for round in 0..3 {
        put(&s, &rec);
        s.put_merged(SyncRecord::Collection(col.clone()), vec![])
            .unwrap();
        assert_eq!(seq(&s), 2, "round {round}");
        let ev = events.take();
        if round == 0 {
            assert_eq!(ev, vec![CoreEvent::LibraryChanged; 2]);
        } else {
            assert_eq!(ev, vec![], "round {round}");
        }
    }
    assert_eq!(s.favorite_record(&rec.id).unwrap(), Some(rec));
    assert_eq!(s.collection_record(&col.id).unwrap(), Some(col));
    assert_eq!(change_log_rows(&s), 2);
}

#[test]
fn a_newer_remote_state_replaces_the_stored_one() {
    // Case: a remote note arrives; then its newer state (title edited, pinned, tagged, moved
    // to trash) arrives.
    // Expected: the stored record equals the newer state; the columns follow (title, pinned,
    // tags, deleted); the favorite leaves the list and appears in Recently Deleted.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut rec = remote_text_record("v1", "body");
    put(&s, &rec);
    let h = Hlc::new(2_000, 0);
    let (dot, _) = rec.begin_edit(REMOTE, h);
    rec.title = Field::new("v2".into(), dot, h);
    rec.pinned = Field::new(true, dot, h);
    rec.tags.add("urgent", dot);
    rec.deleted = Field::new(Some(h), dot, h);
    put(&s, &rec);
    assert_eq!(s.favorite_record(&rec.id).unwrap(), Some(rec.clone()));
    let d = s.favorite(&rec.id).unwrap();
    assert_eq!(
        (
            d.summary.title.as_str(),
            d.summary.pinned,
            d.tags,
            d.deleted_at
        ),
        ("v2", true, vec!["urgent".to_string()], Some(h))
    );
    assert_eq!(d.summary.updated, h);
    assert!(s.list(&ListQuery::default()).unwrap().is_empty());
    assert_eq!(s.trash(2_000).unwrap()[0].id, rec.id);
}

#[test]
fn put_merged_refuses_older_and_concurrent_states() {
    // Case: the store holds a note it edited locally (vv {me: 2}). put_merged is called with
    // (a) the older snapshot (vv {me: 1}) and (b) a concurrent state (vv {me: 1, other: 1}).
    // Expected: both fail with Invalid("stale merge: record changed locally; merge again");
    // the local edit is intact and nothing is logged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = note(&s, "original");
    let snapshot = s.favorite_record(&id).unwrap().unwrap();
    s.update(&id, Some("local edit"), None, None).unwrap();
    let n = seq(&s);
    let stale = Err(CoreError::Invalid(
        "stale merge: record changed locally; merge again".into(),
    ));
    assert_eq!(
        s.put_merged(SyncRecord::Favorite(snapshot.clone()), vec![]),
        stale
    );
    let mut concurrent = snapshot;
    let h = Hlc::new(lp_model::wall_ms() + 60_000, 0);
    let (dot, _) = concurrent.begin_edit(REMOTE, h);
    concurrent.title = Field::new("remote edit".into(), dot, h);
    assert_eq!(
        s.put_merged(SyncRecord::Favorite(concurrent), vec![]),
        stale
    );
    assert_eq!(s.favorite(&id).unwrap().summary.title, "local edit");
    assert_eq!(seq(&s), n);
}

#[test]
fn merge_put_rejects_a_result_of_the_wrong_kind_or_id() {
    // Case: the merge function returns (a) a collection for a favorite slot, (b) a favorite
    // with another id.
    // Expected: Err(Invalid("merge returned another record")) and nothing stored.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = RecordId::new();
    let col = CollectionRecord::new(id, REMOTE, Hlc::new(1, 0), "c".into(), None, 0);
    let other = remote_text_record("other", "x");
    let wrong = Err(CoreError::Invalid("merge returned another record".into()));
    assert_eq!(
        s.merge_put(RecordKind::Favorite, &id, &mut |_| Ok(Some((
            SyncRecord::Collection(col.clone()),
            Vec::new()
        )))),
        wrong
    );
    assert_eq!(
        s.merge_put(RecordKind::Favorite, &id, &mut |_| Ok(Some((
            SyncRecord::Favorite(other.clone()),
            Vec::new()
        )))),
        wrong
    );
    assert_eq!(seq(&s), 0);
    assert_eq!(s.record_index().unwrap().len(), 0);
}

#[test]
fn the_merge_function_sees_the_stored_record_and_its_conflicts() {
    // Case: a stored favorite with one stored conflict; merge_put is called for it.
    // Expected: the merge function receives the stored record and exactly that conflict;
    // returning the same record with an empty conflict list is a change (returns true) that
    // clears the conflict and the "has conflict" flag.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rec = remote_text_record("T", "winner");
    let conflict = ConflictCopy {
        favorite_id: rec.id,
        field: ConflictField::Body,
        a: text_side("winner", REMOTE, 1, 1_000),
        b: text_side("loser", DeviceId([8; 16]), 1, 900),
    };
    put_with(&s, &rec, vec![conflict.clone()]);
    assert!(s.favorite(&rec.id).unwrap().summary.has_conflict);
    assert_eq!(s.conflicts(&rec.id).unwrap(), vec![conflict.clone()]);
    let mut seen = None;
    let wrote = s
        .merge_put(RecordKind::Favorite, &rec.id, &mut |b: &MergeBase<'_>| {
            seen = Some((b.local.cloned(), b.conflicts.to_vec()));
            Ok(b.local.cloned().map(|r| (r, Vec::new())))
        })
        .unwrap();
    assert!(wrote);
    assert_eq!(
        seen,
        Some((Some(SyncRecord::Favorite(rec.clone())), vec![conflict]))
    );
    assert_eq!(s.conflicts(&rec.id).unwrap(), vec![]);
    assert!(!s.favorite(&rec.id).unwrap().summary.has_conflict);
}

#[test]
fn a_remote_tombstone_clears_content_conflicts_and_search_rows() {
    // Case: a stored remote note with a conflict; its purged state arrives together with a
    // (stale) conflict list.
    // Expected: the record is a tombstone; no conflicts are stored for it; it is in no list,
    // not searchable and not in Recently Deleted; it is offered for collection.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut rec = remote_text_record("Doomed", "soon gone");
    let conflict = ConflictCopy {
        favorite_id: rec.id,
        field: ConflictField::Title,
        a: text_side("Doomed", REMOTE, 1, 1_000),
        b: text_side("Other", DeviceId([8; 16]), 1, 900),
    };
    put_with(&s, &rec, vec![conflict.clone()]);
    let h = Hlc::new(5_000, 0);
    let (dot, _) = rec.begin_edit(REMOTE, h);
    rec.deleted = Field::new(Some(h), dot, h);
    lp_sync::merge::purge_favorite(&mut rec);
    put_with(&s, &rec, vec![conflict]);
    let stored = s.favorite_record(&rec.id).unwrap().unwrap();
    assert!(stored.purged);
    assert_eq!(s.conflicts(&rec.id).unwrap(), vec![]);
    assert!(s.search("doomed", 10).unwrap().is_empty());
    assert!(s.list(&ListQuery::default()).unwrap().is_empty());
    assert!(s.trash(5_000).unwrap().is_empty());
    assert_eq!(s.collectable_tombstones(seq(&s)).unwrap(), vec![rec.id]);
}

#[test]
fn a_collected_id_is_flagged_when_it_arrives_again() {
    // Case: a tombstone is dropped (collected); the same id arrives again from a device that
    // was away. First the merge function declines (returns None), then it accepts.
    // Expected: both times the merge function is told local = None and collected = true.
    // Declining stores nothing and was_collected stays true. Accepting stores the record
    // (the decision belongs to the sync engine); the record then exists, so was_collected
    // reports false.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rec = remote_text_record("Zombie", "should stay gone");
    put(&s, &rec);
    s.delete(&[rec.id]).unwrap();
    s.purge(&[rec.id]).unwrap();
    assert_eq!(s.drop_tombstones(&[rec.id]).unwrap(), 1);
    assert!(s.was_collected(&rec.id).unwrap());
    let n = seq(&s);

    let mut flags = Vec::new();
    let wrote = s
        .merge_put(RecordKind::Favorite, &rec.id, &mut |b: &MergeBase<'_>| {
            flags.push((b.local.is_none(), b.collected));
            Ok(None)
        })
        .unwrap();
    assert!(!wrote);
    assert_eq!(seq(&s), n);
    assert!(s.was_collected(&rec.id).unwrap());
    assert_eq!(s.favorite_record(&rec.id).unwrap(), None);

    let wrote = s
        .merge_put(RecordKind::Favorite, &rec.id, &mut |b: &MergeBase<'_>| {
            flags.push((b.local.is_none(), b.collected));
            Ok(Some((SyncRecord::Favorite(rec.clone()), Vec::new())))
        })
        .unwrap();
    assert!(wrote);
    assert_eq!(flags, vec![(true, true), (true, true)]);
    assert!(!s.was_collected(&rec.id).unwrap());
    // A collection id is never "collected".
    let mut seen = None;
    s.merge_put(
        RecordKind::Collection,
        &RecordId::new(),
        &mut |b: &MergeBase<'_>| {
            seen = Some(b.collected);
            Ok(None)
        },
    )
    .unwrap();
    assert_eq!(seen, Some(false));
}

#[test]
fn applying_a_remote_record_moves_the_local_clock_past_it() {
    // Case: a remote record stamped one hour in the future is applied; then a local note is
    // created and the remote record is edited locally.
    // Expected: both local timestamps are later than the remote one (so local edits made
    // after seeing a record always win last-writer-wins against it).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let far = Hlc::new(lp_model::wall_ms() + 3_600_000, 3);
    let mut rec = remote_text_record("Future", "from a fast clock");
    rec.created = far;
    rec.title.hlc = far;
    put(&s, &rec);
    let local = note(&s, "after");
    assert!(s.favorite_record(&local).unwrap().unwrap().created > far);
    s.update(&rec.id, Some("edited here"), None, None).unwrap();
    assert!(s.favorite_record(&rec.id).unwrap().unwrap().title.hlc > far);
    // The same holds for a collection stamped in the future.
    let far2 = Hlc::new(far.millis() + 3_600_000, 0);
    let col = CollectionRecord::new(RecordId::new(), REMOTE, far2, "C".into(), None, 0);
    s.put_merged(SyncRecord::Collection(col), vec![]).unwrap();
    let c2 = s.create_collection("mine", None).unwrap();
    assert!(s.collection_record(&c2).unwrap().unwrap().name.hlc > far2);
}

#[test]
fn a_failed_merge_writes_nothing_and_emits_nothing() {
    // Case: the merge function returns an error after the store handed it the record.
    // Expected: the error is returned as is; the record, the sequence number and the event
    // stream are untouched.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let id = note(&s, "safe");
    let before = s.favorite_record(&id).unwrap();
    events.take();
    assert_eq!(
        s.merge_put(RecordKind::Favorite, &id, &mut |_| Err(CoreError::Corrupt(
            "bad record".into()
        ))),
        Err(CoreError::Corrupt("bad record".into()))
    );
    assert_eq!(s.favorite_record(&id).unwrap(), before);
    assert_eq!(seq(&s), 1);
    assert_eq!(events.take(), vec![]);
}

// ---------------------------------------------------------------------------------------
// Peer cursors
// ---------------------------------------------------------------------------------------

#[test]
fn peer_cursors_default_set_overwrite_and_list() {
    // Case: an unknown peer; cursors set for two peers; one overwritten; extreme values.
    // Expected: unknown → the default cursor (0, Hlc 0, no full reconcile); each set reads
    // back exactly; the overwrite replaces all three fields; u64::MAX values round-trip;
    // peer_cursors() lists both peers; each set emits DeliveryChanged for that peer.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let (p1, p2) = (DeviceId([1; 16]), DeviceId([2; 16]));
    assert_eq!(s.peer_cursor(&p1).unwrap(), PeerCursor::default());
    assert_eq!(
        PeerCursor::default(),
        PeerCursor {
            sent_acked_seq: 0,
            last_seen: Hlc::ZERO,
            needs_full_reconcile: false
        }
    );
    assert_eq!(s.peer_cursors().unwrap(), vec![]);
    let c1 = PeerCursor {
        sent_acked_seq: 10,
        last_seen: Hlc::new(1_000, 2),
        needs_full_reconcile: false,
    };
    let c2 = PeerCursor {
        sent_acked_seq: u64::MAX,
        last_seen: Hlc(u64::MAX),
        needs_full_reconcile: true,
    };
    s.set_peer_cursor(&p1, &c1).unwrap();
    s.set_peer_cursor(&p2, &c2).unwrap();
    assert_eq!(
        events.take(),
        vec![
            CoreEvent::DeliveryChanged { peer: p1 },
            CoreEvent::DeliveryChanged { peer: p2 }
        ]
    );
    assert_eq!(s.peer_cursor(&p1).unwrap(), c1);
    assert_eq!(s.peer_cursor(&p2).unwrap(), c2);
    let c1b = PeerCursor {
        sent_acked_seq: 3,
        last_seen: Hlc::new(5, 0),
        needs_full_reconcile: true,
    };
    s.set_peer_cursor(&p1, &c1b).unwrap();
    assert_eq!(s.peer_cursor(&p1).unwrap(), c1b);
    let mut all = s.peer_cursors().unwrap();
    all.sort_by_key(|x| x.0);
    assert_eq!(all, vec![(p1, c1b), (p2, c2)]);
    assert_eq!(seq(&s), 0, "cursors are local, not changes");
}

// ---------------------------------------------------------------------------------------
// Membership log
// ---------------------------------------------------------------------------------------

#[test]
fn membership_log_keeps_append_order_and_skips_known_entries() {
    // Case: entries e1, e2 appended; then [e2, e3, e1] appended; then an empty list; then
    // [e1] again.
    // Expected: the log is [e1, e2, e3] (local append order, known ids skipped);
    // MembersChanged is emitted for the first two calls only (nothing new in the last two).
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let me = s.device_id();
    let phone = DeviceId([5; 16]);
    let e1 = add_entry(phone, "iPhone", me, 3_000);
    let e2 = entry(
        MemberOp::Rename {
            device: phone,
            name: "Wen's iPhone".into(),
        },
        phone,
        1_000,
    );
    let e3 = entry(MemberOp::PasswordChanged { epoch: 2 }, me, 2_000);
    s.append_members(&[e1.clone(), e2.clone()]).unwrap();
    assert_eq!(events.take(), vec![CoreEvent::MembersChanged]);
    s.append_members(&[e2.clone(), e3.clone(), e1.clone()])
        .unwrap();
    assert_eq!(events.take(), vec![CoreEvent::MembersChanged]);
    s.append_members(&[]).unwrap();
    s.append_members(std::slice::from_ref(&e1)).unwrap();
    assert_eq!(events.take(), vec![]);
    assert_eq!(s.membership_log().unwrap(), vec![e1, e2, e3]);
    assert_eq!(
        seq(&s),
        0,
        "membership is not part of the record change log"
    );
}

#[test]
fn member_names_follow_adds_and_renames_and_the_local_name_wins() {
    // Case: log: Add(phone "iPhone"), Add(ipad "iPad"), Rename(phone → "Wen's iPhone"),
    // Remove(ipad), PersonName, PasswordChanged, and an Add for this device named "Old name".
    // Expected: phone → "Wen's iPhone"; ipad → "iPad" (a removed device keeps its name);
    // this device → its own current name, not the log's; an unknown device → the first 8
    // hex digits of its id.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = open_with(dir.path(), "My Mac", Profile::Desktop);
    let me = s.device_id();
    let phone = DeviceId([0x11; 16]);
    let ipad = DeviceId([0x22; 16]);
    s.append_members(&[
        add_entry(phone, "iPhone", me, 1),
        add_entry(ipad, "iPad", me, 2),
        entry(
            MemberOp::Rename {
                device: phone,
                name: "Wen's iPhone".into(),
            },
            phone,
            3,
        ),
        entry(MemberOp::Remove { device: ipad }, me, 4),
        entry(
            MemberOp::PersonName {
                person: me,
                name: "Wen".into(),
            },
            me,
            5,
        ),
        entry(MemberOp::PasswordChanged { epoch: 1 }, me, 6),
        add_entry(me, "Old name", me, 7),
    ])
    .unwrap();
    let names = s.member_names().unwrap();
    assert_eq!(names.len(), 3);
    assert_eq!(names[&phone], "Wen's iPhone");
    assert_eq!(names[&ipad], "iPad");
    assert_eq!(names[&me], "My Mac");
    assert_eq!(s.device_display_name(&phone), "Wen's iPhone");
    assert_eq!(s.device_display_name(&me), "My Mac");
    assert_eq!(s.device_display_name(&DeviceId([0xcd; 16])), "cdcdcdcd");
    s.set_device_name("Renamed Mac").unwrap();
    assert_eq!(s.device_display_name(&me), "Renamed Mac");
}

#[test]
fn member_names_include_the_shared_groups_devices() {
    // Case: My devices' log names my phone "iPhone"; the shared group's log names a
    // teammate's Mac "Ben's Mac", names my phone "Old phone name" and renames the teammate's
    // Mac to "Ben's Studio".
    // Expected: the teammate's Mac → "Ben's Studio" (1.1: names come from the shared group's
    // log too; before the fix it fell back to "bbbbbbbb"); my phone → "iPhone" (My devices
    // wins for my own devices); 3 names in all (with this device).
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = open_with(dir.path(), "My Mac", Profile::Desktop);
    let me = s.device_id();
    let phone = DeviceId([0x11; 16]);
    let ben = DeviceId([0xbb; 16]);
    s.append_members(&[add_entry(phone, "iPhone", me, 1)])
        .unwrap();
    s.append_shared(&[
        add_entry(ben, "Ben's Mac", ben, 2),
        add_entry(phone, "Old phone name", me, 3),
        entry(
            MemberOp::Rename {
                device: ben,
                name: "Ben's Studio".into(),
            },
            ben,
            4,
        ),
    ])
    .unwrap();
    let names = s.member_names().unwrap();
    assert_eq!(names.len(), 3);
    assert_eq!(s.device_display_name(&ben), "Ben's Studio");
    assert_eq!(s.device_display_name(&phone), "iPhone");
    assert_eq!(s.device_display_name(&me), "My Mac");
}

#[test]
fn appending_members_moves_the_clock_past_their_timestamps() {
    // Case: a membership entry stamped one hour in the future is appended.
    // Expected: the next local timestamp is later than the entry's.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let far = lp_model::wall_ms() + 3_600_000;
    s.append_members(&[add_entry(DeviceId([5; 16]), "P", s.device_id(), far)])
        .unwrap();
    assert!(s.now_hlc() > Hlc::new(far, 0));
}

// ---------------------------------------------------------------------------------------
// Conflict resolution
// ---------------------------------------------------------------------------------------

const PHONE: DeviceId = DeviceId([5; 16]);

/// A text favorite with a title conflict and a body conflict between this Mac (side a, the
/// live values) and the phone (side b), built with lp-sync's own merge so the record carries
/// the losing sides exactly as a real sync leaves them.
fn two_field_conflict(s: &Store) -> (RecordId, FavoriteRecord) {
    let id = s
        .create_text(FavoriteKind::Text, Some("Base title"), "base body", None)
        .unwrap();
    s.set_tags(&id, &["keep".to_string()]).unwrap();
    s.update(&id, None, None, Some("my notes")).unwrap();
    let base = s.favorite_record(&id).unwrap().unwrap();
    // This Mac's edit is the later one, so it is the live (last-writer-wins) side.
    let h_mac = s.now_hlc();
    let h_phone = Hlc(h_mac.0 - 1);
    let mut mine = base.clone();
    let (dot, _) = mine.begin_edit(s.device_id(), h_mac);
    mine.title = Field::new("Mac title".into(), dot, h_mac);
    mine.body = Field::new(Some("mac body".into()), dot, h_mac);
    let mut theirs = base.clone();
    let (dot, _) = theirs.begin_edit(PHONE, h_phone);
    theirs.title = Field::new("Phone title".into(), dot, h_phone);
    theirs.body = Field::new(Some("phone body".into()), dot, h_phone);
    let merged = lp_sync::merge::merge_favorite(Some(&mine), &theirs, &[]);
    assert_eq!(
        merged
            .conflicts
            .iter()
            .map(|c| (c.field, c.a.dot.device, c.b.dot.device))
            .collect::<Vec<_>>(),
        vec![
            (ConflictField::Title, s.device_id(), PHONE),
            (ConflictField::Body, s.device_id(), PHONE)
        ],
        "fixture: side a is this Mac, side b the phone"
    );
    s.put_merged(
        SyncRecord::Favorite(merged.record.clone()),
        merged.conflicts,
    )
    .unwrap();
    (id, merged.record)
}

#[test]
fn resolve_table_for_title_and_body_conflicts() {
    // Case: a favorite with a title conflict and a body conflict (side a = Mac, b = phone),
    // resolved with A, with B, and with KeepBoth (each on a fresh copy).
    // Expected: A → ("Mac title", "mac body"), no copy; B → ("Phone title", "phone body"),
    // no copy; KeepBoth → this favorite keeps A and a copy holds B. In every case the
    // conflicts are cleared, `has_conflict` is false, one more write by this device is
    // recorded and the version vector still covers the phone's write.
    for choice in [
        ConflictChoice::A,
        ConflictChoice::B,
        ConflictChoice::KeepBoth,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let (id, merged) = two_field_conflict(&s);
        assert_eq!(s.conflicts(&id).unwrap().len(), 2);
        assert!(s.favorite(&id).unwrap().summary.has_conflict);
        let n = seq(&s);
        let copy = s.resolve_conflict(&id, choice).unwrap();
        let d = s.favorite(&id).unwrap();
        let want = match choice {
            ConflictChoice::B => ("Phone title", "phone body"),
            _ => ("Mac title", "mac body"),
        };
        assert_eq!(
            (d.summary.title.as_str(), d.body.as_deref().unwrap()),
            want,
            "{choice:?}"
        );
        assert_eq!(s.conflicts(&id).unwrap(), vec![], "{choice:?}");
        assert!(!d.summary.has_conflict, "{choice:?}");
        assert_eq!(
            d.vv.get(&s.device_id()),
            merged.vv.get(&s.device_id()) + 1,
            "{choice:?}"
        );
        assert_eq!(d.vv.get(&PHONE), 1, "{choice:?}");
        assert_eq!(
            (d.notes.as_str(), d.tags.clone()),
            ("my notes", vec!["keep".to_string()])
        );
        match choice {
            ConflictChoice::KeepBoth => {
                assert!(copy.is_some());
                assert_eq!(seq(&s), n + 2, "the resolution and the copy");
            }
            _ => {
                assert_eq!(copy, None, "{choice:?}");
                assert_eq!(seq(&s), n + 1, "{choice:?}");
            }
        }
    }
}

#[test]
fn keep_both_copy_details() {
    // Case: KeepBoth on the two-field conflict; the phone is known as "Wen's iPhone" in the
    // membership log; the favorite is pinned, tagged, has notes and sits in a collection.
    // Expected: the copy is a new favorite created by this device with title
    // "Phone title (Wen's iPhone version)", body "phone body", the same notes, tags and
    // collection, not pinned, no conflicts, version vector {this device: 1}; the library
    // holds two live favorites.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.append_members(&[add_entry(PHONE, "Wen's iPhone", s.device_id(), 1)])
        .unwrap();
    let c = s.create_collection("Plans", None).unwrap();
    let (id, _) = two_field_conflict(&s);
    // Collection and pin are set after the conflict exists (they are not conflicting fields).
    s.move_to(&[id], Some(c)).unwrap();
    s.set_pinned(&id, true).unwrap();
    assert_eq!(
        s.conflicts(&id).unwrap().len(),
        2,
        "unrelated edits keep the conflict"
    );
    let copy = s
        .resolve_conflict(&id, ConflictChoice::KeepBoth)
        .unwrap()
        .unwrap();
    assert_ne!(copy, id);
    let d = s.favorite(&copy).unwrap();
    assert_eq!(d.summary.title, "Phone title (Wen's iPhone version)");
    assert_eq!(d.body.as_deref(), Some("phone body"));
    assert_eq!(d.notes, "my notes");
    assert_eq!(d.tags, vec!["keep".to_string()]);
    assert_eq!(d.summary.collection, Some(c));
    assert!(!d.summary.pinned);
    assert_eq!(d.summary.kind, FavoriteKind::Text);
    assert_eq!(d.summary.origin_device, s.device_id());
    assert!(d.conflicts.is_empty() && !d.summary.has_conflict);
    assert_eq!(d.vv.0.len(), 1);
    assert_eq!(d.vv.get(&s.device_id()), 1);
    assert_eq!(d.deleted_at, None);
    assert_eq!(s.library_counts().unwrap().all, 2);
    assert_eq!(s.collections().unwrap()[0].count, 2);
    // The original keeps side A and its pin.
    let o = s.favorite(&id).unwrap();
    assert_eq!(
        (o.summary.title.as_str(), o.summary.pinned),
        ("Mac title", true)
    );
}

#[test]
fn keep_both_names_an_unknown_device_by_its_short_id() {
    // Case: KeepBoth when the other device ([5; 16]) is not in the membership log.
    // Expected: the copy is titled "Phone title (05050505 version)".
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let (id, _) = two_field_conflict(&s);
    let copy = s
        .resolve_conflict(&id, ConflictChoice::KeepBoth)
        .unwrap()
        .unwrap();
    assert_eq!(
        s.favorite(&copy).unwrap().summary.title,
        "Phone title (05050505 version)"
    );
}

#[test]
fn keep_both_with_only_a_body_conflict_reuses_the_title() {
    // Case: only the body conflicts; KeepBoth; the phone is named "iPhone".
    // Expected: the copy's title is "<the favorite's title> (iPhone version)" and its body is
    // the phone's.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.append_members(&[add_entry(PHONE, "iPhone", s.device_id(), 1)])
        .unwrap();
    let id = s
        .create_text(FavoriteKind::Text, Some("Trip plan"), "mac body", None)
        .unwrap();
    let mut rec = s.favorite_record(&id).unwrap().unwrap();
    rec.vv.0.insert(PHONE, 1);
    let c = ConflictCopy {
        favorite_id: id,
        field: ConflictField::Body,
        a: ConflictSide {
            value: ConflictValue::Text(Some("mac body".into())),
            dot: rec.body.dot,
            hlc: rec.body.hlc,
        },
        b: text_side("phone body", PHONE, 1, 1_000),
    };
    put_with(&s, &rec, vec![c]);
    let copy = s
        .resolve_conflict(&id, ConflictChoice::KeepBoth)
        .unwrap()
        .unwrap();
    let d = s.favorite(&copy).unwrap();
    assert_eq!(
        (d.summary.title.as_str(), d.body.as_deref()),
        ("Trip plan (iPhone version)", Some("phone body"))
    );
}

#[test]
fn keep_both_inside_recently_deleted_keeps_the_copy_there_too() {
    // Case: the conflicted favorite is in Recently Deleted; KeepBoth.
    // Expected: the copy is also in Recently Deleted with the same deletion time; no live
    // favorites; restoring both brings back both versions.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let (id, _) = two_field_conflict(&s);
    s.delete(&[id]).unwrap();
    assert_eq!(s.conflicts(&id).unwrap().len(), 2);
    let deleted_at = s.favorite(&id).unwrap().deleted_at;
    let copy = s
        .resolve_conflict(&id, ConflictChoice::KeepBoth)
        .unwrap()
        .unwrap();
    assert_eq!(s.favorite(&copy).unwrap().deleted_at, deleted_at);
    assert_eq!(s.favorite_state_counts().unwrap(), (0, 2, 0));
    s.restore(&[id, copy]).unwrap();
    let mut bodies: Vec<String> = s
        .list(&ListQuery::default())
        .unwrap()
        .iter()
        .map(|f| f.excerpt.clone().unwrap())
        .collect();
    bodies.sort();
    assert_eq!(bodies, vec!["mac body", "phone body"]);
}

#[test]
fn keep_both_copy_is_shared_like_the_original() {
    // Case: the conflicted favorite is shared with the team (Visibility::Team); KeepBoth.
    // Expected: the copy is Team too. For a never-shared favorite the copy has no visibility.
    for shared in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let (id, _) = two_field_conflict(&s);
        if shared {
            let c = s.create_collection("Team", None).unwrap();
            s.set_collection_team(&c, true).unwrap();
            s.move_to(&[id], Some(c)).unwrap();
        }
        let copy = s
            .resolve_conflict(&id, ConflictChoice::KeepBoth)
            .unwrap()
            .unwrap();
        let v = s
            .favorite_record(&copy)
            .unwrap()
            .unwrap()
            .visibility
            .map(|f| f.value);
        assert_eq!(v, shared.then_some(Visibility::Team), "shared = {shared}");
        assert_eq!(s.favorite(&copy).unwrap().team, shared);
    }
}

#[test]
fn resolving_a_file_conflict_swaps_or_keeps_the_file_and_releases_the_other() {
    // Case: a file favorite whose asset conflicts: side a = file X (the live value), side
    // b = file Y; both files are on disk. Resolved with A, with B and with KeepBoth.
    // Expected: A → the favorite has X, Y's file is removed. B → it has Y (name "y.bin"),
    // X's file is removed. KeepBoth → it has X, a copy has Y, both files stay.
    let (x, y) = (b"file X bytes".as_slice(), b"file Y bytes!".as_slice());
    for choice in [
        ConflictChoice::A,
        ConflictChoice::B,
        ConflictChoice::KeepBoth,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let rec = remote_file_record(x, "x.bin", None);
        let side = |bytes: &[u8], name: &str, device, counter| ConflictSide {
            value: ConflictValue::Asset(Some(asset_ref(bytes, name))),
            dot: Dot { device, counter },
            hlc: Hlc::new(1_000, 0),
        };
        put_with(
            &s,
            &rec,
            vec![ConflictCopy {
                favorite_id: rec.id,
                field: ConflictField::Asset,
                a: side(x, "x.bin", REMOTE, 1),
                b: side(y, "y.bin", PHONE, 1),
            }],
        );
        download(&s, x);
        download(&s, y);
        let copy = s.resolve_conflict(&rec.id, choice).unwrap();
        let d = s.favorite(&rec.id).unwrap();
        let has = |bytes: &[u8]| s.file_path(&sha(bytes)).is_some();
        match choice {
            ConflictChoice::A => {
                assert_eq!(d.summary.asset, Some(sha(x)));
                assert_eq!((has(x), has(y)), (true, false));
                assert_eq!(copy, None);
            }
            ConflictChoice::B => {
                assert_eq!(d.summary.asset, Some(sha(y)));
                assert_eq!(d.summary.filename.as_deref(), Some("y.bin"));
                assert_eq!((has(x), has(y)), (false, true));
                assert_eq!(copy, None);
            }
            ConflictChoice::KeepBoth => {
                assert_eq!(d.summary.asset, Some(sha(x)));
                let c = s.favorite(&copy.unwrap()).unwrap();
                assert_eq!(c.summary.asset, Some(sha(y)));
                assert_eq!(c.summary.filename.as_deref(), Some("y.bin"));
                assert_eq!(c.summary.kind, FavoriteKind::File);
                assert_eq!(c.summary.title, "x.bin (05050505 version)");
                assert_eq!((has(x), has(y)), (true, true));
            }
        }
        assert_eq!(s.conflicts(&rec.id).unwrap(), vec![], "{choice:?}");
    }
}

#[test]
fn resolving_without_conflicts_does_nothing() {
    // Case: resolve_conflict on a favorite without conflicts (each choice) and on an unknown id.
    // Expected: Ok(None) every time; nothing written, no event.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let id = note(&s, "calm");
    events.take();
    for choice in [
        ConflictChoice::A,
        ConflictChoice::B,
        ConflictChoice::KeepBoth,
    ] {
        assert_eq!(s.resolve_conflict(&id, choice), Ok(None), "{choice:?}");
        assert_eq!(s.resolve_conflict(&RecordId::new(), choice), Ok(None));
    }
    assert_eq!(seq(&s), 1);
    assert_eq!(events.take(), vec![]);
    assert_eq!(s.library_counts().unwrap().all, 1);
}

#[test]
fn a_conflict_with_a_mismatched_value_type_is_cleared_without_changing_the_value() {
    // Case: a stored title conflict whose sides wrongly carry asset values (damaged data).
    // Expected: resolving with B keeps the current title, clears the conflict and records a
    // new write (no panic).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rec = remote_text_record("Keep this title", "body");
    let odd = |counter| ConflictSide {
        value: ConflictValue::Asset(None),
        dot: Dot {
            device: PHONE,
            counter,
        },
        hlc: Hlc::new(1, 0),
    };
    put_with(
        &s,
        &rec,
        vec![ConflictCopy {
            favorite_id: rec.id,
            field: ConflictField::Title,
            a: odd(1),
            b: odd(2),
        }],
    );
    assert_eq!(s.resolve_conflict(&rec.id, ConflictChoice::B), Ok(None));
    let d = s.favorite(&rec.id).unwrap();
    assert_eq!(d.summary.title, "Keep this title");
    assert!(d.conflicts.is_empty());
    assert_eq!(d.vv.get(&s.device_id()), 1);
}

#[test]
fn conflicts_are_returned_in_stored_order() {
    // Case: three conflicts stored in the order body, title, body (two losers for the body).
    // Expected: conflicts() and favorite().conflicts return them in exactly that order.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rec = remote_text_record("T", "B");
    let c = |field, v: &str, n| ConflictCopy {
        favorite_id: rec.id,
        field,
        a: text_side("live", REMOTE, 1, 1_000),
        b: text_side(v, PHONE, n, 900),
    };
    let stored = vec![
        c(ConflictField::Body, "body loser 1", 1),
        c(ConflictField::Title, "title loser", 2),
        c(ConflictField::Body, "body loser 2", 3),
    ];
    put_with(&s, &rec, stored.clone());
    assert_eq!(s.conflicts(&rec.id).unwrap(), stored);
    assert_eq!(s.favorite(&rec.id).unwrap().conflicts, stored);
    assert_eq!(s.conflicts(&RecordId::new()).unwrap(), vec![]);
}

#[test]
fn a_local_edit_of_another_field_keeps_the_conflict_and_an_edit_of_that_field_clears_it() {
    // Case: a body conflict as lp-sync stores it (the losing side kept in the record's
    // sibling list). The favorite is pinned (another field); then its body is rewritten.
    // Expected: after the pin the conflict is still there; after the body edit it is gone.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = note(&s, "base");
    // Build the conflict with lp-sync's own merge so the sibling bookkeeping is real.
    let base = s.favorite_record(&id).unwrap().unwrap();
    let mut mine = base.clone();
    let h1 = s.now_hlc();
    let (d1, _) = mine.begin_edit(s.device_id(), h1);
    mine.body = Field::new(Some("mac version".into()), d1, h1);
    let mut theirs = base.clone();
    let h2 = s.now_hlc();
    let (d2, _) = theirs.begin_edit(PHONE, h2);
    theirs.body = Field::new(Some("phone version".into()), d2, h2);
    let merged = lp_sync::merge::merge_favorite(Some(&mine), &theirs, &[]);
    assert_eq!(merged.conflicts.len(), 1);
    s.put_merged(SyncRecord::Favorite(merged.record), merged.conflicts)
        .unwrap();
    assert_eq!(s.conflicts(&id).unwrap().len(), 1);

    s.set_pinned(&id, true).unwrap();
    assert_eq!(
        s.conflicts(&id).unwrap().len(),
        1,
        "pinning does not resolve"
    );
    assert!(s.favorite(&id).unwrap().summary.has_conflict);

    s.update(&id, None, Some("rewritten by hand"), None)
        .unwrap();
    assert_eq!(s.conflicts(&id).unwrap(), vec![]);
    assert!(!s.favorite(&id).unwrap().summary.has_conflict);
}
