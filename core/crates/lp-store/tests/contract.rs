//! Contract additions from the integration pass: atomic merge, collected tombstones,
//! thumbnail size and ownership, shared edit rules, repaired collection tree.

mod common;

use common::*;
use lp_model::{
    AssetStore, CoreError, FavoriteKind, MergeBase, RecordKind, SyncRecord, SyncStore, WantedAsset,
};
use lp_store::{ConflictChoice, Profile};

// The merge function runs inside the store's write transaction and sees the current record.
// Case: merge_put returning the stored record unchanged; returning None; returning another record; returning an error.
// Expected: first two return false and seq is unchanged; the wrong id gives Err(Invalid);
// the merge error is returned as Err(Protocol("nope")).
#[test]
fn merge_put_is_atomic_and_skips_identical() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    let seq = s.current_seq().unwrap();
    // Returning the stored record unchanged writes nothing.
    let changed = s
        .merge_put(RecordKind::Favorite, &id, &mut |b: &MergeBase<'_>| {
            Ok(b.local.cloned().map(|r| (r, Vec::new())))
        })
        .unwrap();
    assert!(!changed);
    assert_eq!(s.current_seq().unwrap(), seq);
    // `None` writes nothing either.
    assert!(!s
        .merge_put(RecordKind::Favorite, &id, &mut |_| Ok(None))
        .unwrap());
    // Returning another record's id is refused.
    let other = s.create_text(FavoriteKind::Text, None, "y", None).unwrap();
    let rec = s.get(RecordKind::Favorite, &other).unwrap().unwrap();
    let r = s.merge_put(RecordKind::Favorite, &id, &mut |_| {
        Ok(Some((rec.clone(), Vec::new())))
    });
    assert!(matches!(r, Err(CoreError::Invalid(_))));
    // An error inside the merge function rolls back and is returned.
    let r = s.merge_put(RecordKind::Favorite, &id, &mut |_| {
        Err(CoreError::Protocol("nope".into()))
    });
    assert_eq!(r, Err(CoreError::Protocol("nope".into())));
}

// TC16 / TC43: dropped tombstones are remembered.
// Case: delete + purge a favorite, list collectable tombstones at seq and seq-1, drop it, then merge_put on that id.
// Expected: was_collected false before; collectable at seq is [id], at seq-1 empty; drop returns 1;
// was_collected true; the merge base has local None and collected true.
#[test]
fn collected_tombstones_are_remembered() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    assert!(!s.was_collected(&id).unwrap());
    s.delete(&[id]).unwrap();
    s.purge(&[id]).unwrap();
    let seq = s.current_seq().unwrap();
    assert_eq!(s.collectable_tombstones(seq).unwrap(), vec![id]);
    assert!(s.collectable_tombstones(seq - 1).unwrap().is_empty());
    assert_eq!(s.drop_tombstones(&[id]).unwrap(), 1);
    assert!(s.was_collected(&id).unwrap());
    let mut seen = None;
    s.merge_put(RecordKind::Favorite, &id, &mut |b: &MergeBase<'_>| {
        seen = Some((b.local.is_none(), b.collected));
        Ok(None)
    })
    .unwrap();
    assert_eq!(seen, Some((true, true)));
}

// Thumbnails: only the importing device makes one, and its size travels with the record.
// Case: Mac imports a photo and sets a 10-byte thumbnail; the phone merges the record and tries its own thumbnail.
// Expected: record's thumb_size is Some(10); phone's wanted list contains the thumb hash with size 10;
// phone's set_thumbnail gives Err(Invalid).
#[test]
fn thumbnails_have_size_and_owner() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = open(da.path());
    let (b, _) = open_with(db.path(), "iPhone", Profile::Phone);
    let p = write_file(da.path(), "photo.png", &vec![7u8; 5000]);
    let id = a.import_file(&p, None, None).unwrap().favorite_id;
    let thumb = a.set_thumbnail(&id, b"small jpeg").unwrap();
    let SyncRecord::Favorite(rec) = a.get(RecordKind::Favorite, &id).unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(rec.asset.value.as_ref().unwrap().thumb_size, Some(10));
    b.put_merged(SyncRecord::Favorite(rec), vec![]).unwrap();
    // The phone wants the thumbnail with its real size (and the small file).
    let wanted = b.wanted().unwrap();
    assert!(wanted.contains(&WantedAsset {
        hash: thumb,
        size: 10
    }));
    // Another device may not make a thumbnail for this favorite.
    assert!(matches!(
        b.set_thumbnail(&id, b"other jpeg"),
        Err(CoreError::Invalid(_))
    ));
}

// An empty file transfers: `finish` with size 0 works without any chunk.
// Case: finish() the SHA-256 of empty input with size 0 and no chunks.
// Expected: finish returns true and presence is Full { size: 0 }.
#[test]
fn empty_file_finishes() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let empty = lp_model::AssetHash(*b"\xe3\xb0\xc4\x42\x98\xfc\x1c\x14\x9a\xfb\xf4\xc8\x99\x6f\xb9\x24\x27\xae\x41\xe4\x64\x9b\x93\x4c\xa4\x95\x99\x1b\x78\x52\xb8\x55");
    assert!(s.finish(&empty, 0).unwrap());
    assert_eq!(
        s.presence(&empty).unwrap(),
        lp_model::AssetPresence::Full { size: 0 }
    );
}

// Local edits use lp-sync's rules: a conflict is cleared by the user's choice everywhere.
// Case: A creates a text and B receives it; both concurrently change its title and body; A
// merges B's copy with lp_sync::merge_favorite. Then A edits only the notes, then edits the title,
// then resolve_conflict(A), then resolve_conflict(A) again; finally B merges A's copy.
// Expected: before the merge there are no conflicts; after it A stores exactly the merge's
// conflicts: one Title and one Body conflict whose sides are {A's, B's} values, side a being the
// record's current value. The notes edit keeps both conflicts unchanged; the title edit clears the
// Title conflict (title now "t") and keeps the Body one; resolve_conflict(A) returns None, clears
// every conflict and keeps side a's body; the second resolve_conflict returns None and changes
// nothing (same change seq). B, after merging A's copy, has no conflicts and the same title and
// body as A.
#[test]
fn local_edit_derives_conflicts_like_merges() {
    use lp_model::{ConflictField, ConflictValue, FavoriteRecord};

    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = open(da.path());
    let b = open(db.path());
    let fav = |s: &lp_store::Store, id| -> FavoriteRecord {
        match s.get(RecordKind::Favorite, id).unwrap().unwrap() {
            SyncRecord::Favorite(f) => f,
            other => panic!("not a favorite: {other:?}"),
        }
    };
    let text = |v: &ConflictValue| match v {
        ConflictValue::Text(t) => t.clone(),
        other => panic!("not text: {other:?}"),
    };

    let id = a.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    b.put_merged(SyncRecord::Favorite(fav(&a, &id)), vec![])
        .unwrap();
    a.update(&id, Some("title A"), Some("body A"), None)
        .unwrap();
    b.update(&id, Some("title B"), Some("body B"), None)
        .unwrap();
    assert!(a.conflicts(&id).unwrap().is_empty());
    assert!(b.conflicts(&id).unwrap().is_empty());

    let m = lp_sync::merge_favorite(Some(&fav(&a, &id)), &fav(&b, &id), &[]);
    a.put_merged(SyncRecord::Favorite(m.record.clone()), m.conflicts.clone())
        .unwrap();
    let merged = a.conflicts(&id).unwrap();
    assert_eq!(merged, m.conflicts);
    assert_eq!(
        merged.iter().map(|c| c.field).collect::<Vec<_>>(),
        vec![ConflictField::Title, ConflictField::Body]
    );
    let rec = fav(&a, &id);
    for c in &merged {
        assert_eq!(c.favorite_id, id);
        let mut sides = vec![text(&c.a.value), text(&c.b.value)];
        sides.sort();
        let current = match c.field {
            ConflictField::Title => {
                assert_eq!(sides, vec![Some("title A".into()), Some("title B".into())]);
                Some(rec.title.value.clone())
            }
            ConflictField::Body => {
                assert_eq!(sides, vec![Some("body A".into()), Some("body B".into())]);
                rec.body.value.clone()
            }
            ConflictField::Asset => unreachable!(),
        };
        assert_eq!(text(&c.a.value), current);
    }

    // A local edit of another field derives the same conflicts as before.
    a.update(&id, None, None, Some("notes")).unwrap();
    assert_eq!(a.conflicts(&id).unwrap(), merged);

    // A local title edit has seen both titles: the Title conflict is gone, the Body one stays.
    a.update(&id, Some("t"), None, None).unwrap();
    let left = a.conflicts(&id).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].field, ConflictField::Body);
    assert_eq!(left[0].a.value, merged[1].a.value);
    assert_eq!(left[0].b.value, merged[1].b.value);
    assert_eq!(fav(&a, &id).title.value, "t");

    let kept_body = text(&left[0].a.value);
    assert_eq!(a.resolve_conflict(&id, ConflictChoice::A).unwrap(), None);
    assert!(a.conflicts(&id).unwrap().is_empty());
    let resolved = fav(&a, &id);
    assert_eq!(resolved.body.value, kept_body);
    assert_eq!(resolved.title.value, "t");
    let seq = a.current_seq().unwrap();
    assert_eq!(a.resolve_conflict(&id, ConflictChoice::A).unwrap(), None);
    assert_eq!(a.current_seq().unwrap(), seq);

    // The choice clears the conflict on the other device too.
    let mb = lp_sync::merge_favorite(Some(&fav(&b, &id)), &resolved, &b.conflicts(&id).unwrap());
    assert!(mb.conflicts.is_empty());
    b.put_merged(SyncRecord::Favorite(mb.record), mb.conflicts)
        .unwrap();
    assert!(b.conflicts(&id).unwrap().is_empty());
    let on_b = fav(&b, &id);
    assert_eq!(on_b.title.value, "t");
    assert_eq!(on_b.body.value, kept_body);
}

// TC36: the collection list shows the repaired tree, not the stored (cyclic) parents.
// Case: A sets X under Y while B sets Y under X; merged both ways with merge_collection.
// Expected: both stores list identical (id, parent) pairs and at least one collection has no parent.
#[test]
fn collections_show_repaired_tree() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = open(da.path());
    let b = open(db.path());
    let x = a.create_collection("X", None).unwrap();
    let y = a.create_collection("Y", None).unwrap();
    for id in [x, y] {
        b.put_merged(a.get(RecordKind::Collection, &id).unwrap().unwrap(), vec![])
            .unwrap();
    }
    a.set_collection_parent(&x, Some(y)).unwrap();
    b.set_collection_parent(&y, Some(x)).unwrap();
    // Merge both ways by hand (lp-sync's merge rule for collections).
    for id in [x, y] {
        let ra = a.get(RecordKind::Collection, &id).unwrap().unwrap();
        let rb = b.get(RecordKind::Collection, &id).unwrap().unwrap();
        let (SyncRecord::Collection(ca), SyncRecord::Collection(cb)) = (ra, rb) else {
            panic!()
        };
        let m = lp_sync::merge_collection(Some(&ca), &cb);
        a.put_merged(SyncRecord::Collection(m.clone()), vec![])
            .unwrap();
        b.put_merged(SyncRecord::Collection(m), vec![]).unwrap();
    }
    let ta: Vec<_> = a
        .collections()
        .unwrap()
        .into_iter()
        .map(|c| (c.id, c.parent))
        .collect();
    let tb: Vec<_> = b
        .collections()
        .unwrap()
        .into_iter()
        .map(|c| (c.id, c.parent))
        .collect();
    assert_eq!(ta, tb);
    assert!(ta.iter().any(|(_, p)| p.is_none()), "the cycle is broken");
}
