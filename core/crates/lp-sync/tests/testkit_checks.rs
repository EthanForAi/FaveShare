//! The `testkit` module itself (feature `testkit`): the in-memory store, asset store, link,
//! authority and event sink are used by every session test here and by `lp-node`'s tests, so
//! they must honour the `lp-model` trait contracts exactly.
#![cfg(feature = "testkit")]

use lp_model::ids::Key32;
use lp_model::{
    AssetHash, AssetPresence, AssetStore, CoreError, CoreEvent, DeviceId, DeviceKind, EventSink,
    FrameReceiver, FrameSender, GroupAuthority, Hlc, MemberEntry, MemberOp, MergeBase, PeerCursor,
    People, RecordId, RecordKind, SyncRecord, SyncStore, WantedAsset,
};
use lp_sync::testkit::{
    hash_bytes, link, link_with, LinkOptions, MemAssets, MemStore, RecordingSink, TestAuthority,
};
use std::collections::BTreeMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}

fn ids_of(batch: &lp_model::ChangeBatch) -> Vec<RecordId> {
    batch.records.iter().map(SyncRecord::id).collect()
}

// =====================================================================================
// MemStore
// =====================================================================================

#[test]
fn store_ids_are_deterministic_and_sequence_numbers_count_changes() {
    // Case: a new store for device 5 creates two favorites and a collection, then edits the
    //       first favorite.
    // Expected: ids are the device's first 8 bytes followed by a big-endian counter 1, 2, 3;
    //           current_seq goes 0 → 3 → 4; each record's seq is that of its latest change.
    let s = MemStore::new(dev(5));
    assert_eq!(s.local_device(), dev(5));
    assert_eq!(s.current_seq().unwrap(), 0);
    let a = s.create_text("a", "x");
    let b = s.create_text("b", "y");
    let c = s.create_collection("C", None);
    let id = |n: u8| {
        let mut bytes = [5u8; 16];
        bytes[8..].copy_from_slice(&(n as u64).to_be_bytes());
        RecordId(bytes)
    };
    assert_eq!((a, b, c), (id(1), id(2), id(3)));
    assert_eq!(s.current_seq().unwrap(), 3);
    assert_eq!(
        (s.record_seq(&a), s.record_seq(&b), s.record_seq(&c)),
        (Some(1), Some(2), Some(3))
    );
    s.set_title(&a, "a2").unwrap();
    assert_eq!(s.current_seq().unwrap(), 4);
    assert_eq!(s.record_seq(&a), Some(4));
    assert_eq!(s.record_seq(&RecordId([0; 16])), None);
}

#[test]
fn changes_since_lists_each_record_once_oldest_change_first() {
    let s = MemStore::new(dev(1));
    let a = s.create_text("a", "x"); // seq 1
    let b = s.create_text("b", "y"); // seq 2
    let c = s.create_text("c", "z"); // seq 3
    s.set_title(&a, "a2").unwrap(); // a moves to seq 4

    // Case: everything since 0.
    // Expected: b, c, a (a once, at its latest change); last_seq 4.
    let all = s.changes_since(0, 100).unwrap();
    assert_eq!(ids_of(&all), vec![b, c, a]);
    assert_eq!((all.last_seq, all.more), (4, false));
    match &all.records[2] {
        SyncRecord::Favorite(f) => assert_eq!(f.title.value, "a2", "current state, not history"),
        other => panic!("{other:?}"),
    }

    // Case: limit 2.
    // Expected: b, c; more = true; last_seq = the last included change (3).
    let first = s.changes_since(0, 2).unwrap();
    assert_eq!(ids_of(&first), vec![b, c]);
    assert_eq!((first.last_seq, first.more), (3, true));

    // Case: continue after 3.
    // Expected: a; more = false; last_seq 4.
    let rest = s.changes_since(3, 2).unwrap();
    assert_eq!(ids_of(&rest), vec![a]);
    assert_eq!((rest.last_seq, rest.more), (4, false));

    // Case: limit exactly equal to what is left.
    // Expected: more = false.
    let exact = s.changes_since(0, 3).unwrap();
    assert_eq!((exact.records.len(), exact.last_seq, exact.more), (3, 4, false));

    // Case: limit 0.
    // Expected: treated as 1.
    let one = s.changes_since(0, 0).unwrap();
    assert_eq!((ids_of(&one), one.last_seq, one.more), (vec![b], 2, true));

    // Case: nothing after the current seq.
    // Expected: empty, last_seq = current seq.
    let none = s.changes_since(4, 10).unwrap();
    assert_eq!((none.records.len(), none.last_seq, none.more), (0, 4, false));

    // Case: a cursor beyond the log.
    // Expected: empty, last_seq = the cursor itself.
    let beyond = s.changes_since(100, 10).unwrap();
    assert_eq!((beyond.records.len(), beyond.last_seq, beyond.more), (0, 100, false));
}

#[test]
fn get_and_index_are_by_kind() {
    // Case: one favorite and one collection.
    // Expected: get returns a record only for its own kind; the index lists both with their
    //           kind and version vector; an unknown id gives None.
    let s = MemStore::new(dev(1));
    let f = s.create_text("f", "x");
    let c = s.create_collection("C", None);
    assert!(matches!(
        s.get(RecordKind::Favorite, &f).unwrap(),
        Some(SyncRecord::Favorite(_))
    ));
    assert_eq!(s.get(RecordKind::Collection, &f).unwrap(), None);
    assert!(matches!(
        s.get(RecordKind::Collection, &c).unwrap(),
        Some(SyncRecord::Collection(_))
    ));
    assert_eq!(s.get(RecordKind::Favorite, &c).unwrap(), None);
    assert_eq!(s.get(RecordKind::Favorite, &RecordId([0; 16])).unwrap(), None);
    let index = s.record_index().unwrap();
    assert_eq!(
        index,
        vec![
            (RecordKind::Favorite, f, s.favorite(&f).unwrap().vv),
            (RecordKind::Collection, c, s.collection(&c).unwrap().vv),
        ]
    );
    assert_eq!(s.favorites().len(), 1);
    assert_eq!(s.collections().len(), 1);
    assert!(s.favorite(&c).is_none() && s.collection(&f).is_none());
}

#[test]
fn merge_put_contract() {
    let s = MemStore::new(dev(1));
    let sink = Arc::new(RecordingSink::new());
    s.set_events(sink.clone());
    let id = s.create_text("t", "x");
    sink.clear();
    let stored = s.favorite(&id).unwrap();

    // Case: the merge function returns None.
    // Expected: false; nothing written; no event; the function saw the stored record, no
    //           conflicts and collected = false.
    let mut seen = None;
    let wrote = s
        .merge_put(RecordKind::Favorite, &id, &mut |base: &MergeBase<'_>| {
            seen = Some((base.local.cloned(), base.conflicts.len(), base.collected));
            Ok(None)
        })
        .unwrap();
    assert!(!wrote);
    assert_eq!(seen, Some((Some(SyncRecord::Favorite(stored.clone())), 0, false)));
    assert_eq!(s.current_seq().unwrap(), 1);
    assert_eq!(sink.events(), vec![]);

    // Case: it returns the stored record unchanged.
    // Expected: false; nothing written.
    let same = SyncRecord::Favorite(stored.clone());
    let wrote = s
        .merge_put(RecordKind::Favorite, &id, &mut |_| Ok(Some((same.clone(), vec![]))))
        .unwrap();
    assert!(!wrote);
    assert_eq!(s.current_seq().unwrap(), 1);

    // Case: it returns a changed record.
    // Expected: true; stored; appended to the change log (seq 2); LibraryChanged emitted.
    let mut changed = stored.clone();
    lp_sync::edit::set_title(&mut changed, dev(2), Hlc::new(u64::MAX >> 20, 0), "new".into());
    let rec = SyncRecord::Favorite(changed.clone());
    let wrote = s
        .merge_put(RecordKind::Favorite, &id, &mut |_| Ok(Some((rec.clone(), vec![]))))
        .unwrap();
    assert!(wrote);
    assert_eq!(s.favorite(&id), Some(changed));
    assert_eq!(s.current_seq().unwrap(), 2);
    assert_eq!(sink.events(), vec![CoreEvent::LibraryChanged]);

    // Case: it returns a record with another id.
    // Expected: Invalid("merge returned another record"); nothing written.
    let other = {
        let o = MemStore::new(dev(9));
        let oid = o.create_text("other", "y");
        SyncRecord::Favorite(o.favorite(&oid).unwrap())
    };
    let r = s.merge_put(RecordKind::Favorite, &id, &mut |_| Ok(Some((other.clone(), vec![]))));
    assert_eq!(r, Err(CoreError::Invalid("merge returned another record".into())));
    assert_eq!(s.current_seq().unwrap(), 2);

    // Case: the merge function fails.
    // Expected: its error is returned; nothing written.
    let r = s.merge_put(RecordKind::Favorite, &id, &mut |_| Err(CoreError::Corrupt("boom".into())));
    assert_eq!(r, Err(CoreError::Corrupt("boom".into())));
    assert_eq!(s.current_seq().unwrap(), 2);

    // Case: an id the store does not hold.
    // Expected: the function sees local = None.
    let mut local_was_none = false;
    s.merge_put(RecordKind::Favorite, &RecordId([0xaa; 16]), &mut |base| {
        local_was_none = base.local.is_none();
        Ok(None)
    })
    .unwrap();
    assert!(local_was_none);
}

#[test]
fn put_merged_refuses_a_record_that_does_not_cover_the_stored_version() {
    // Case: the stored favorite was edited locally (vv {1:2}); put_merged is called with the
    //       older version (vv {1:1}).
    // Expected: Invalid("stale merge: record changed locally; merge again"); the store keeps
    //           the local edit. With the current version plus a remote edit it is accepted.
    let s = MemStore::new(dev(1));
    let id = s.create_text("t", "x");
    let old = s.favorite(&id).unwrap();
    s.set_title(&id, "local edit").unwrap();
    let r = s.put_merged(SyncRecord::Favorite(old), vec![]);
    assert_eq!(
        r,
        Err(CoreError::Invalid(
            "stale merge: record changed locally; merge again".into()
        ))
    );
    assert_eq!(s.favorite(&id).unwrap().title.value, "local edit");
    let mut newer = s.favorite(&id).unwrap();
    lp_sync::edit::set_notes(&mut newer, dev(2), Hlc::new(u64::MAX >> 20, 0), "n".into());
    s.put_merged(SyncRecord::Favorite(newer.clone()), vec![]).unwrap();
    assert_eq!(s.favorite(&id), Some(newer));
}

#[test]
fn local_edit_errors() {
    // Case: edits of records that do not exist, of the wrong kind, or of a purged favorite.
    // Expected: NotFound with the texts "favorite", "collection", "favorite was purged";
    //           purging twice is fine and writes nothing the second time.
    let s = MemStore::new(dev(1));
    let f = s.create_text("t", "x");
    let c = s.create_collection("C", None);
    let missing = RecordId([0xaa; 16]);
    assert_eq!(s.set_title(&missing, "x"), Err(CoreError::NotFound("favorite".into())));
    assert_eq!(s.set_title(&c, "x"), Err(CoreError::NotFound("favorite".into())));
    assert_eq!(
        s.rename_collection(&missing, "x"),
        Err(CoreError::NotFound("collection".into()))
    );
    assert_eq!(s.rename_collection(&f, "x"), Err(CoreError::NotFound("collection".into())));
    assert_eq!(s.purge(&missing), Err(CoreError::NotFound("favorite".into())));
    s.delete(&f).unwrap();
    s.purge(&f).unwrap();
    let seq = s.current_seq().unwrap();
    s.purge(&f).unwrap();
    assert_eq!(s.current_seq().unwrap(), seq);
    assert_eq!(
        s.set_title(&f, "x"),
        Err(CoreError::NotFound("favorite was purged".into()))
    );
}

#[test]
fn tombstone_collection_and_collected_memory() {
    // Case: favorites A (purged at seq 5), B (purged at seq 8), C (only deleted), D (live).
    // Expected: collect_tombstones(5) removes only A; collect_tombstones(100) then removes B;
    //           C and D stay. was_collected is true for A and B, false for C, D and unknown
    //           ids. merge_put for a collected id reports collected = true.
    let s = MemStore::new(dev(1));
    let a = s.create_text("a", "x"); // 1
    let b = s.create_text("b", "x"); // 2
    let c = s.create_text("c", "x"); // 3
    let d = s.create_text("d", "x"); // 4
    s.delete(&a).unwrap();
    s.purge(&a).unwrap(); // a → 6
    s.delete(&b).unwrap();
    s.purge(&b).unwrap(); // b → 8
    s.delete(&c).unwrap(); // 9
    assert_eq!((s.record_seq(&a), s.record_seq(&b)), (Some(6), Some(8)));
    assert_eq!(s.collect_tombstones(5), 0);
    assert_eq!(s.collect_tombstones(6), 1);
    assert!(s.favorite(&a).is_none() && s.favorite(&b).is_some());
    assert_eq!(s.collect_tombstones(100), 1);
    assert_eq!(s.collect_tombstones(100), 0);
    assert!(s.favorite(&c).unwrap().in_trash() && s.favorite(&d).unwrap().is_live());
    assert_eq!(
        [a, b, c, d, RecordId([0xaa; 16])].map(|id| s.was_collected(&id).unwrap()),
        [true, true, false, false, false]
    );
    assert_eq!(ids_of(&s.changes_since(0, 100).unwrap()), vec![d, c]);
    let mut collected = false;
    s.merge_put(RecordKind::Favorite, &a, &mut |base| {
        collected = base.collected && base.local.is_none();
        Ok(None)
    })
    .unwrap();
    assert!(collected);
}

#[test]
fn cursors_membership_and_clock() {
    let s = MemStore::new(dev(1));
    // Case: a peer never seen.
    // Expected: the default cursor (0, never, no flag).
    assert_eq!(s.peer_cursor(&dev(2)).unwrap(), PeerCursor::default());
    let c = PeerCursor {
        sent_acked_seq: 7,
        last_seen: Hlc::new(5, 0),
        needs_full_reconcile: true,
    };
    // Case: store a cursor.
    // Expected: read back unchanged; other peers unaffected.
    s.set_peer_cursor(&dev(2), &c).unwrap();
    assert_eq!(s.peer_cursor(&dev(2)).unwrap(), c);
    assert_eq!(s.peer_cursor(&dev(3)).unwrap(), PeerCursor::default());
    assert_eq!(s.cursors().len(), 1);

    // Case: append two entries, one of them twice.
    // Expected: the log holds two, in order.
    let entry = |n: u8| MemberEntry {
        id: RecordId([n; 16]),
        op: MemberOp::Remove { device: dev(n) },
        author: dev(1),
        hlc: Hlc::new(n as u64, 0),
        sig: vec![],
    };
    s.append_members(&[entry(1), entry(2), entry(1)]).unwrap();
    s.append_members(&[entry(2)]).unwrap();
    assert_eq!(s.membership_log().unwrap(), vec![entry(1), entry(2)]);

    // Case: the manual clock.
    // Expected: timestamps strictly increase; advancing the wall
    //       clock moves the millisecond part; a negative skew cannot move time backwards;
    //       observing a remote timestamp makes later local ones larger.
    let t1 = s.now_hlc();
    let t2 = s.now_hlc();
    assert!(t2 > t1);
    assert_eq!(t1.millis(), s.wall_ms());
    s.advance_wall_ms(1_000);
    let t3 = s.now_hlc();
    assert_eq!(t3.millis(), t1.millis() + 1_000);
    s.set_skew_ms(-5_000);
    let t4 = s.now_hlc();
    assert!(t4 > t3);
    assert_eq!(t4.millis(), t3.millis());
    s.set_skew_ms(0);
    s.set_wall_ms(10);
    assert!(s.now_hlc() > t4, "the clock never goes back");
    let far = Hlc::new(t4.millis() + 1_000_000, 3);
    s.observe_hlc(far);
    assert!(s.now_hlc() > far);
}

#[tokio::test(start_paused = true)]
async fn subscribers_are_notified_of_local_edits_and_merges() {
    // Case: a subscriber registered before a local edit and before a merge.
    // Expected: each change leaves a notification (the wait completes); with no change the
    //           wait stays pending.
    let s = MemStore::new(dev(1));
    let n = s.subscribe();
    let id = s.create_text("t", "x");
    tokio::time::timeout(Duration::from_secs(1), n.notified())
        .await
        .expect("notified after a local edit");
    assert!(tokio::time::timeout(Duration::from_secs(60), n.notified())
        .await
        .is_err());
    let mut f = s.favorite(&id).unwrap();
    lp_sync::edit::set_notes(&mut f, dev(2), Hlc::new(u64::MAX >> 20, 0), "n".into());
    s.put_merged(SyncRecord::Favorite(f), vec![]).unwrap();
    tokio::time::timeout(Duration::from_secs(1), n.notified())
        .await
        .expect("notified after a merge");
}

#[test]
fn favorites_with_asset_matches_file_and_thumbnail() {
    // Case: favorite 1 uses file F with thumbnail T; favorite 2 uses file G.
    // Expected: F → [1]; T → [1]; G → [2]; an unknown hash → [] (known: nobody uses it).
    let s = MemStore::new(dev(1));
    let assets = MemAssets::new();
    let mut f = assets.add_file(vec![1; 10], "f");
    let t = AssetHash([7; 32]);
    f.thumb = Some(t);
    f.thumb_size = Some(3);
    let g = assets.add_file(vec![2; 10], "g");
    let id1 = s.create_file("one", f.clone());
    let id2 = s.create_file("two", g.clone());
    let users = |h: &AssetHash| -> Vec<RecordId> {
        s.favorites_with_asset(h)
            .unwrap()
            .expect("the store knows")
            .iter()
            .map(|f| f.id)
            .collect()
    };
    assert_eq!(users(&f.hash), vec![id1]);
    assert_eq!(users(&t), vec![id1]);
    assert_eq!(users(&g.hash), vec![id2]);
    assert_eq!(users(&AssetHash([0; 32])), Vec::<RecordId>::new());
}

// =====================================================================================
// MemAssets
// =====================================================================================

#[test]
fn hash_bytes_is_sha256() {
    // Case: the empty input and "abc".
    // Expected: the well-known SHA-256 digests.
    assert_eq!(
        hash_bytes(b"").to_hex(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hash_bytes(b"abc").to_hex(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn asset_presence_and_reads() {
    let a = MemAssets::new();
    let data: Vec<u8> = (0..100u8).collect();
    let r = a.add_file(data.clone(), "f.bin");
    // Case: a stored file. Expected: Full{100}; the reference has the SHA-256 hash, size 100
    //       and the given file name.
    assert_eq!(r.hash, hash_bytes(&data));
    assert_eq!((r.size, r.filename.as_str()), (100, "f.bin"));
    assert_eq!(a.presence(&r.hash).unwrap(), AssetPresence::Full { size: 100 });
    assert_eq!(a.bytes(&r.hash), Some(data.clone()));
    assert_eq!(a.full_hashes().into_iter().collect::<Vec<_>>(), vec![r.hash]);
    // Case: reads inside, across the end and exactly at the end.
    // Expected: the bytes; a short read at the end; an empty read at offset = size.
    assert_eq!(a.read_chunk(&r.hash, 10, 5).unwrap(), data[10..15]);
    assert_eq!(a.read_chunk(&r.hash, 95, 50).unwrap(), data[95..]);
    assert_eq!(a.read_chunk(&r.hash, 100, 10).unwrap(), Vec::<u8>::new());
    assert_eq!(a.bytes_read.load(Ordering::SeqCst), 10);
    // Case: a read beyond the end, of a missing file, of an unreadable file.
    // Expected: Invalid("offset beyond end"), NotFound("asset"), SourceMissing.
    assert_eq!(
        a.read_chunk(&r.hash, 101, 1),
        Err(CoreError::Invalid("offset beyond end".into()))
    );
    let missing = AssetHash([9; 32]);
    assert_eq!(a.read_chunk(&missing, 0, 1), Err(CoreError::NotFound("asset".into())));
    assert_eq!(a.presence(&missing).unwrap(), AssetPresence::Missing);
    a.make_unreadable(r.hash);
    assert_eq!(a.read_chunk(&r.hash, 0, 1), Err(CoreError::SourceMissing));
    // Case: remove the file. Expected: Missing.
    a.remove(&r.hash);
    assert_eq!(a.presence(&r.hash).unwrap(), AssetPresence::Missing);
    assert_eq!(a.bytes(&r.hash), None);
}

#[test]
fn asset_download_lifecycle() {
    let a = MemAssets::new();
    let data: Vec<u8> = (0..200u8).collect();
    let hash = hash_bytes(&data);
    a.set_free_space(1_000);
    // Case: a write that does not start at the bytes held.
    // Expected: Invalid.
    assert_eq!(
        a.write_chunk(&hash, 5, &data[..10]),
        Err(CoreError::Invalid("write at 5, have 0".into()))
    );
    // Case: two in-order writes.
    // Expected: Partial{100}, then Partial{200}; free space
    //       shrinks by the bytes written.
    a.write_chunk(&hash, 0, &data[..100]).unwrap();
    assert_eq!(a.presence(&hash).unwrap(), AssetPresence::Partial { have: 100 });
    assert_eq!(
        a.write_chunk(&hash, 0, &data[..100]),
        Err(CoreError::Invalid("write at 0, have 100".into()))
    );
    a.write_chunk(&hash, 100, &data[100..]).unwrap();
    assert_eq!(a.free_space().unwrap(), 800);
    assert_eq!(a.bytes_written.load(Ordering::SeqCst), 200);
    // Case: finish with a wrong expected size.
    // Expected: false; the partial is deleted, its
    //       space returned, one verification failure counted.
    assert_eq!(a.finish(&hash, 199), Ok(false));
    assert_eq!(a.presence(&hash).unwrap(), AssetPresence::Missing);
    assert_eq!(a.free_space().unwrap(), 1_000);
    assert_eq!(a.verify_failures.load(Ordering::SeqCst), 1);
    // Case: finish with nothing downloaded (non-empty file).
    // Expected: NotFound.
    assert_eq!(a.finish(&hash, 200), Err(CoreError::NotFound("partial asset".into())));
    // Case: download again and finish with the right size.
    // Expected: true; Full{200}.
    a.write_chunk(&hash, 0, &data).unwrap();
    assert_eq!(a.finish(&hash, 200), Ok(true));
    assert_eq!(a.presence(&hash).unwrap(), AssetPresence::Full { size: 200 });
    // Case: finish again on a complete file.
    // Expected: true (already complete).
    assert_eq!(a.finish(&hash, 200), Ok(true));
}

#[test]
fn asset_finish_of_an_empty_file_needs_no_chunk() {
    // Case: finish(hash of nothing, 0) without any write (an empty file has no chunks).
    // Expected: true; the file is Full{0} (as lp-store does).
    let a = MemAssets::new();
    let hash = hash_bytes(b"");
    assert_eq!(a.finish(&hash, 0), Ok(true));
    assert_eq!(a.presence(&hash).unwrap(), AssetPresence::Full { size: 0 });
    assert_eq!(a.bytes(&hash), Some(vec![]));
    // Case: finish(other hash, 0) without any write.
    // Expected: false (the empty content does not have that hash); nothing is stored.
    let other = AssetHash([1; 32]);
    assert_eq!(a.finish(&other, 0), Ok(false));
    assert_eq!(a.presence(&other).unwrap(), AssetPresence::Missing);
}

#[test]
fn asset_fault_injection() {
    let a = MemAssets::new();
    let data = vec![0u8; 100];
    let hash = hash_bytes(&data);
    // Case: corrupt_next_writes(1). Expected: the next write flips one bit of its first
    //       byte, so verification fails; the write after it is clean.
    a.corrupt_next_writes(hash, 1);
    a.write_chunk(&hash, 0, &data).unwrap();
    assert_eq!(a.finish(&hash, 100), Ok(false));
    a.write_chunk(&hash, 0, &data).unwrap();
    assert_eq!(a.finish(&hash, 100), Ok(true));
    a.remove(&hash);

    // Case: no_space_at(60): a write ending at 60 is fine, one crossing 60 fails.
    // Expected: NoSpace{needed: the chunk length}; the partial keeps the bytes before it.
    a.no_space_at(hash, 60);
    a.write_chunk(&hash, 0, &data[..60]).unwrap();
    assert_eq!(
        a.write_chunk(&hash, 60, &data[60..]),
        Err(CoreError::NoSpace { needed: 40 })
    );
    assert_eq!(a.presence(&hash).unwrap(), AssetPresence::Partial { have: 60 });
    // Case: discard the partial. Expected: Missing; discarding again is fine.
    a.discard_partial(&hash).unwrap();
    a.discard_partial(&hash).unwrap();
    assert_eq!(a.presence(&hash).unwrap(), AssetPresence::Missing);

    // Case: free space 10, a 11-byte write. Expected: NoSpace{needed: 11}; a 10-byte write
    //       fits and leaves 0 free.
    let b = MemAssets::new();
    b.set_free_space(10);
    assert_eq!(
        b.write_chunk(&hash, 0, &data[..11]),
        Err(CoreError::NoSpace { needed: 11 })
    );
    b.write_chunk(&hash, 0, &data[..10]).unwrap();
    assert_eq!(b.free_space().unwrap(), 0);
}

#[test]
fn wanted_lists_missing_files_of_the_library_smallest_first() {
    // Case: the linked store has favorites with files of 300, 100 and 200 bytes (the
    //       200-byte one is already held), a purged file favorite, and a text favorite; plus
    //       one explicit want of 50 bytes.
    // Expected: wanted = [50 explicit, 100, 300]; after the 100-byte file is downloaded and
    //           verified it leaves the list; an explicit want leaves it once finished.
    let store = MemStore::new(dev(1));
    let assets = MemAssets::with_store(store.clone());
    let other = MemAssets::new();
    let big = other.add_file(vec![3; 300], "big");
    let small_data = vec![1u8; 100];
    let small = other.add_file(small_data.clone(), "small");
    let held = assets.add_file(vec![2; 200], "held");
    let gone = other.add_file(vec![4; 400], "gone");
    store.create_file("big", big.clone());
    store.create_file("small", small.clone());
    store.create_file("held", held);
    let gone_id = store.create_file("gone", gone);
    store.delete(&gone_id).unwrap();
    store.purge(&gone_id).unwrap();
    store.create_text("text", "no file");
    let explicit_data = vec![9u8; 50];
    let explicit = hash_bytes(&explicit_data);
    assets.want(explicit, 50);
    let w = |hash, size| WantedAsset { hash, size };
    assert_eq!(
        assets.wanted().unwrap(),
        vec![w(explicit, 50), w(small.hash, 100), w(big.hash, 300)]
    );
    assets.write_chunk(&small.hash, 0, &small_data).unwrap();
    assert_eq!(assets.finish(&small.hash, 100), Ok(true));
    assets.write_chunk(&explicit, 0, &explicit_data).unwrap();
    assert_eq!(assets.finish(&explicit, 50), Ok(true));
    assert_eq!(assets.wanted().unwrap(), vec![w(big.hash, 300)]);
    // Case: a store-less asset store. Expected: only explicit wants.
    assert_eq!(other.wanted().unwrap(), vec![]);
}

// =====================================================================================
// link
// =====================================================================================

#[tokio::test(start_paused = true)]
async fn link_delivers_frames_in_order_both_ways_and_counts_them() {
    // Case: three frames one way and one the other way.
    // Expected: each side receives the other's frames in order; frames() = 4; not cut.
    let ((mut atx, mut arx), (mut btx, mut brx), cut) = link_with(LinkOptions::default());
    for f in [vec![1], vec![2, 2], vec![]] {
        atx.send(f).await.unwrap();
    }
    btx.send(vec![9]).await.unwrap();
    assert_eq!(brx.recv().await.unwrap(), Some(vec![1]));
    assert_eq!(brx.recv().await.unwrap(), Some(vec![2, 2]));
    assert_eq!(brx.recv().await.unwrap(), Some(vec![]));
    assert_eq!(arx.recv().await.unwrap(), Some(vec![9]));
    assert_eq!(cut.frames(), 4);
    assert!(!cut.is_cut());
}

#[tokio::test(start_paused = true)]
async fn link_frame_budget_cuts_both_directions() {
    // Case: budget 2; three sends in total (two from A, one from B).
    // Expected: the first two are accepted; the third fails with Closed and cuts the link;
    //           later sends from either side fail; receivers get None, even for frames that
    //           were accepted but not yet read.
    let opts = LinkOptions {
        frame_budget: Some(2),
        ..LinkOptions::default()
    };
    let ((mut atx, mut arx), (mut btx, mut brx), cut) = link_with(opts);
    atx.send(vec![1]).await.unwrap();
    atx.send(vec![2]).await.unwrap();
    assert_eq!(btx.send(vec![3]).await, Err(CoreError::Closed));
    assert!(cut.is_cut());
    assert_eq!(atx.send(vec![4]).await, Err(CoreError::Closed));
    assert_eq!(brx.recv().await.unwrap(), None);
    assert_eq!(arx.recv().await.unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn link_cut_wakes_a_waiting_receiver() {
    // Case: a receiver is waiting for a frame when the link is cut from outside.
    // Expected: it returns None; a budget of 0 refuses the very first frame.
    let ((_atx, _arx), (_btx, mut brx), cut) = link_with(LinkOptions::default());
    let waiter = tokio::spawn(async move { brx.recv().await });
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());
    cut.cut();
    assert_eq!(waiter.await.unwrap().unwrap(), None);

    let ((mut atx, _arx), _b, cut) = link_with(LinkOptions {
        frame_budget: Some(0),
        ..LinkOptions::default()
    });
    assert_eq!(atx.send(vec![1]).await, Err(CoreError::Closed));
    assert!(cut.is_cut());
}

#[tokio::test(start_paused = true)]
async fn link_ends_cleanly_when_the_other_sender_is_dropped() {
    // Case: A sends one frame and drops its sender.
    // Expected: B receives the frame, then None (clean close), without the link being cut.
    let ((mut atx, _arx), (_btx, mut brx)) = link();
    atx.send(vec![7]).await.unwrap();
    drop(atx);
    assert_eq!(brx.recv().await.unwrap(), Some(vec![7]));
    assert_eq!(brx.recv().await.unwrap(), None);
}

#[tokio::test(start_paused = true)]
async fn link_latency_and_bandwidth_delay_the_sender() {
    // Case: latency 50 ms.
    // Expected: each send takes 50 ms of virtual time.
    let opts = LinkOptions {
        latency: Duration::from_millis(50),
        ..LinkOptions::default()
    };
    let ((mut atx, _arx), (_btx, mut brx), _) = link_with(opts);
    let start = tokio::time::Instant::now();
    atx.send(vec![1]).await.unwrap();
    assert_eq!(start.elapsed(), Duration::from_millis(50));
    assert_eq!(brx.recv().await.unwrap(), Some(vec![1]));

    // Case: 1,000 bytes per ms, a 5,000-byte frame.
    // Expected: the send takes 5 ms.
    let opts = LinkOptions {
        bytes_per_ms: Some(1_000),
        ..LinkOptions::default()
    };
    let ((mut atx, _arx), _b, _) = link_with(opts);
    let start = tokio::time::Instant::now();
    atx.send(vec![0; 5_000]).await.unwrap();
    assert_eq!(start.elapsed(), Duration::from_millis(5));
}

// =====================================================================================
// TestAuthority and RecordingSink
// =====================================================================================

fn add(n: u8, d: DeviceId) -> MemberEntry {
    MemberEntry {
        id: RecordId([n; 16]),
        op: MemberOp::Add {
            device: d,
            name: format!("dev{n}"),
            kind: DeviceKind::Mac,
            sign_pub: Key32([n; 32]),
            dh_pub: Key32([n; 32]),
            person: None,
        },
        author: d,
        hlc: Hlc::new(n as u64, 0),
        sig: vec![],
    }
}
fn remove(n: u8, d: DeviceId) -> MemberEntry {
    MemberEntry {
        id: RecordId([n; 16]),
        op: MemberOp::Remove { device: d },
        author: dev(1),
        hlc: Hlc::new(n as u64, 0),
        sig: vec![],
    }
}

#[test]
fn authority_accepts_only_new_entries_once() {
    // Case: the local log has entries 1 and 2; incoming has 2, 3, 3 again and 4.
    // Expected: [3, 4] (new ones, each once, in incoming order); nothing for an empty or
    //           fully known incoming list.
    let auth = TestAuthority::new();
    let local = vec![add(1, dev(1)), add(2, dev(2))];
    let incoming = vec![add(2, dev(2)), add(3, dev(3)), add(3, dev(3)), remove(4, dev(2))];
    assert_eq!(
        auth.accept_members(&local, &incoming),
        vec![add(3, dev(3)), remove(4, dev(2))]
    );
    assert_eq!(auth.accept_members(&local, &[]), vec![]);
    assert_eq!(auth.accept_members(&local, &local), vec![]);
}

#[test]
fn authority_membership_follows_the_log() {
    let auth = TestAuthority::new();
    // Case: a log without any Add. Expected: everyone is a member.
    assert!(auth.is_member(&[], &dev(1)));
    assert!(auth.is_member(&[remove(1, dev(1))], &dev(1)));
    // Case: devices 1 and 2 added, 2 removed, 3 never added.
    // Expected: 1 is a member, 2 and 3 are not.
    let log = vec![add(1, dev(1)), add(2, dev(2)), remove(3, dev(2))];
    assert!(auth.is_member(&log, &dev(1)));
    assert!(!auth.is_member(&log, &dev(2)));
    assert!(!auth.is_member(&log, &dev(3)));
    // Case: device 2 is added again after its removal. Expected: a member again.
    let mut again = log.clone();
    again.push(add(4, dev(2)));
    assert!(auth.is_member(&again, &dev(2)));
}

#[test]
fn authority_group_configuration_newest_epoch_wins() {
    // Case: config_blob(3, "abc").
    // Expected: 4 big-endian epoch bytes then the payload.
    assert_eq!(
        TestAuthority::config_blob(3, b"abc"),
        vec![0, 0, 0, 3, b'a', b'b', b'c']
    );
    let auth = TestAuthority::new();
    assert_eq!(auth.group_config(), None);
    // Case: the first configuration (epoch 0).
    // Expected: applied.
    assert_eq!(auth.apply_group_config(&TestAuthority::config_blob(0, b"a")), Ok(true));
    // Case: a newer epoch.
    // Expected: applied. Same or older: not applied.
    assert_eq!(auth.apply_group_config(&TestAuthority::config_blob(2, b"b")), Ok(true));
    assert_eq!(auth.apply_group_config(&TestAuthority::config_blob(2, b"c")), Ok(false));
    assert_eq!(auth.apply_group_config(&TestAuthority::config_blob(1, b"d")), Ok(false));
    assert_eq!(auth.group_config(), Some(TestAuthority::config_blob(2, b"b")));
    assert_eq!(auth.config(), auth.group_config());
    // Case: a blob shorter than an epoch.
    // Expected: Invalid("bad group config").
    assert_eq!(
        auth.apply_group_config(&[1, 2, 3]),
        Err(CoreError::Invalid("bad group config".into()))
    );
    // Case: with_config.
    // Expected: that configuration from the start.
    let preset = TestAuthority::with_config(TestAuthority::config_blob(9, b"z"));
    assert_eq!(preset.group_config(), Some(TestAuthority::config_blob(9, b"z")));
}

#[test]
fn authority_people_view() {
    // Case: no people set.
    // Expected: the single-person view (everything visible).
    let auth = TestAuthority::new();
    assert!(auth.people(&[]).is_single());
    // Case: a team view is set.
    // Expected: it is returned whatever the log says.
    let team = People::new(
        BTreeMap::from([(dev(1), dev(1)), (dev(2), dev(2))]),
        BTreeMap::new(),
        dev(1),
    );
    auth.set_people(team.clone());
    assert_eq!(auth.people(&[add(1, dev(1))]), team);
    assert_eq!(auth.people(&[]).count(), 2);
}

#[test]
fn recording_sink_keeps_events_in_order() {
    // Case: three events, then clear, then one more.
    // Expected: the three in order; after clear only the new one.
    let sink = RecordingSink::new();
    assert_eq!(sink.events(), vec![]);
    sink.emit(CoreEvent::LibraryChanged);
    sink.emit(CoreEvent::MembersChanged);
    sink.emit(CoreEvent::DeliveryChanged { peer: dev(2) });
    assert_eq!(
        sink.events(),
        vec![
            CoreEvent::LibraryChanged,
            CoreEvent::MembersChanged,
            CoreEvent::DeliveryChanged { peer: dev(2) }
        ]
    );
    sink.clear();
    sink.emit(CoreEvent::RemovedFromGroup);
    assert_eq!(sink.events(), vec![CoreEvent::RemovedFromGroup]);
}
