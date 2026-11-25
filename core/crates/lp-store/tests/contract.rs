//! Contract additions from the integration pass: atomic merge, collected tombstones,
//! thumbnail size and ownership, shared edit rules, repaired collection tree.

mod common;

use common::*;
use lp_model::{
    AssetStore, CoreError, FavoriteKind, MergeBase, RecordKind, SyncRecord, SyncStore, WantedAsset,
};
use lp_store::{ConflictChoice, Profile};

// The merge function runs inside the store's write transaction and sees the current record.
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
#[test]
fn local_edit_derives_conflicts_like_merges() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    s.update(&id, Some("t"), None, None).unwrap();
    assert!(s.conflicts(&id).unwrap().is_empty());
    assert_eq!(s.resolve_conflict(&id, ConflictChoice::A).unwrap(), None);
}

// TC36: the collection list shows the repaired tree, not the stored (cyclic) parents.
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
