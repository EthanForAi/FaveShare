//! A file saved again keeps the thumbnail its bytes already have. The apps make a thumbnail only
//! for new bytes, so on 2026-12-13 a WeChat picture that was already in the library (as a poster
//! saved on 12-04) was saved as "82.png" with no thumbnail.

mod common;

use common::*;
use lp_model::FavoriteKind;
use lp_store::Store;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x04b\0\0\x05z\x08\x02\0\0\0 poster";

fn import(s: &Store, dir: &std::path::Path, name: &str, bytes: &[u8]) -> lp_model::RecordId {
    let p = write_file(dir, name, bytes);
    s.import_file(&p, None, None).unwrap().favorite_id
}

#[test]
fn a_repeat_gets_the_thumbnail_its_twin_has() {
    // Case: "poster.png" saved and given thumbnail T; the same bytes saved again as "82.png".
    // Expected: the second save reports the first as already saved, and its summary has thumb T
    // with a path that exists; the stored record has T's size (5 bytes).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let first = import(&s, src.path(), "poster.png", PNG);
    let t = s.set_thumbnail(&first, b"thumb").unwrap();
    let p = write_file(src.path(), "82.png", PNG);
    let r = s.import_file(&p, None, None).unwrap();
    assert_eq!(r.already_in.map(|h| h.favorite_id), Some(first));
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(d.summary.thumb, Some(t));
    assert!(d.summary.thumb_path.unwrap().is_file());
    let rec = s.favorite_record(&r.favorite_id).unwrap().unwrap();
    assert_eq!(rec.asset.value.unwrap().thumb_size, Some(5));
}

#[test]
fn the_wechat_case_end_to_end() {
    // Case: a poster PNG saved with thumbnail T; then the same bytes arrive from WeChat as
    // "82.pic_hd" (no title, no MIME type).
    // Expected: Image, image/png, "82.png", thumb T.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let first = import(&s, src.path(), "Poster.png", PNG);
    let t = s.set_thumbnail(&first, b"thumb").unwrap();
    let id = import(&s, src.path(), "82.pic_hd", PNG);
    let d = s.favorite(&id).unwrap();
    assert_eq!(
        (
            d.summary.kind,
            d.summary.filename.as_deref(),
            d.summary.mime.as_deref(),
            d.summary.thumb
        ),
        (
            FavoriteKind::Image,
            Some("82.png"),
            Some("image/png"),
            Some(t)
        )
    );
}

#[test]
fn no_thumbnail_to_copy() {
    // Case: (a) a first save of new bytes; (b) a repeat whose twin has no thumbnail yet.
    // Expected: no thumbnail on either (the app makes one; nothing is invented).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = import(&s, src.path(), "a.png", PNG);
    let b = import(&s, src.path(), "b.png", PNG);
    assert_eq!(s.favorite(&a).unwrap().summary.thumb, None);
    assert_eq!(s.favorite(&b).unwrap().summary.thumb, None);
}

#[test]
fn a_twin_in_the_trash_still_lends_its_thumbnail_a_purged_one_does_not() {
    // Case: (1) twin with thumbnail T moved to the trash, then the bytes saved again;
    // (2) a fresh store: twin with T purged, then the bytes saved again.
    // Expected: (1) the new favorite has T; (2) none (a purged favorite holds no file or
    // thumbnail, and T's file is gone).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let twin = import(&s, src.path(), "a.png", PNG);
    let t = s.set_thumbnail(&twin, b"thumb").unwrap();
    s.delete(&[twin]).unwrap();
    let again = import(&s, src.path(), "b.png", PNG);
    assert_eq!(s.favorite(&again).unwrap().summary.thumb, Some(t));

    let dir2 = tempfile::tempdir().unwrap();
    let s2 = open(dir2.path());
    let twin = import(&s2, src.path(), "a.png", PNG);
    s2.set_thumbnail(&twin, b"thumb").unwrap();
    s2.delete(&[twin]).unwrap();
    s2.purge(&[twin]).unwrap();
    let again = import(&s2, src.path(), "b.png", PNG);
    assert_eq!(s2.favorite(&again).unwrap().summary.thumb, None);
}

#[test]
fn a_thumbnail_whose_file_is_missing_is_not_copied() {
    // Case: twin with thumbnail T whose file was removed from assets/ (e.g. evicted); the bytes
    // saved again.
    // Expected: no thumbnail on the new favorite (one pointing at a missing file would show a
    // blank tile and stop the app from making one).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let twin = import(&s, src.path(), "a.png", PNG);
    let t = s.set_thumbnail(&twin, b"thumb").unwrap();
    std::fs::remove_file(s.paths().asset(&t)).unwrap();
    let again = import(&s, src.path(), "b.png", PNG);
    assert_eq!(s.favorite(&again).unwrap().summary.thumb, None);
}

#[test]
fn a_shared_thumbnail_outlives_either_favorite() {
    // Case: twin A with thumbnail T; B saved with the same bytes (gets T). Then A is purged
    // and garbage collected; then B's thumbnail is replaced with T2.
    // Expected: after A goes, T's file is still there (B uses it) and B still shows T; after
    // the replacement B shows T2 and T's file is released.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = import(&s, src.path(), "a.png", PNG);
    let t = s.set_thumbnail(&a, b"thumb").unwrap();
    let b = import(&s, src.path(), "b.png", PNG);
    s.delete(&[a]).unwrap();
    s.purge(&[a]).unwrap();
    s.gc_assets().unwrap();
    assert!(s.file_path(&t).is_some(), "B still uses T");
    assert_eq!(s.favorite(&b).unwrap().summary.thumb, Some(t));
    assert!(s.file_path(&sha(PNG)).is_some(), "B still uses the file");

    let t2 = s.set_thumbnail(&b, b"thumb-2").unwrap();
    assert_eq!(s.favorite(&b).unwrap().summary.thumb, Some(t2));
    s.gc_assets().unwrap();
    assert_eq!(s.file_path(&t), None, "nobody uses T any more");
}

#[test]
fn replacing_one_twins_thumbnail_keeps_the_other_ones() {
    // Case: A with thumbnail T; B saved with the same bytes (gets T); A's thumbnail replaced
    // with T2.
    // Expected: A shows T2; B still shows T and T's file is kept.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = import(&s, src.path(), "a.png", PNG);
    let t = s.set_thumbnail(&a, b"thumb").unwrap();
    let b = import(&s, src.path(), "b.png", PNG);
    let t2 = s.set_thumbnail(&a, b"thumb-2").unwrap();
    s.gc_assets().unwrap();
    assert_eq!(s.favorite(&a).unwrap().summary.thumb, Some(t2));
    assert_eq!(s.favorite(&b).unwrap().summary.thumb, Some(t));
    assert!(s.file_path(&t).is_some());
}

#[test]
fn the_repeat_is_offered_to_other_devices_with_its_thumbnail() {
    // Case: A with thumbnail T; B saved with the same bytes. Then B's record as synced.
    // Expected: the record's asset carries thumb T (other devices show it without a new
    // thumbnail being made, and already have or fetch T by hash).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = import(&s, src.path(), "a.png", PNG);
    let t = s.set_thumbnail(&a, b"thumb").unwrap();
    let b = import(&s, src.path(), "b.png", PNG);
    let rec = s.favorite_record(&b).unwrap().unwrap();
    assert_eq!(rec.asset.value.unwrap().thumb, Some(t));
}
