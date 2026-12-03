//! The content-addressed file store: imports (zero-byte files, identical content under
//! different names, options), thumbnails, reference counting and garbage collection, missing
//! and damaged files, the chunk API (interrupted writes, hash and size mismatch), startup
//! recovery, the download policy per device profile, eviction and the storage report.

mod common;

use common::*;
use lp_model::{
    AssetHash, AssetPresence, AssetRef, AssetStore, ConflictCopy, ConflictField, ConflictSide,
    ConflictValue, CoreError, CoreEvent, Dot, FavoriteKind, Hlc, RecordId, SyncRecord, SyncStore,
    WantedAsset,
};
use lp_store::{
    ConflictChoice, GcReport, ImportOptions, LocalState, Profile, RecoveryReport, Store,
    RECENT_OPEN_MS,
};

const MIB: u64 = 1024 * 1024;
const EMPTY_SHA: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

fn import(s: &Store, dir: &std::path::Path, name: &str, bytes: &[u8]) -> RecordId {
    let p = write_file(dir, name, bytes);
    s.import_file(&p, None, None).unwrap().favorite_id
}

/// A remote file record with a declared size but no bytes anywhere (for policy tests).
fn remote_sized(seed: u8, size: u64) -> lp_model::FavoriteRecord {
    let mut r = remote_file_record(&[seed], &format!("f{seed}.bin"), None);
    let mut a = r.asset.value.clone().unwrap();
    a.hash = AssetHash([seed; 32]);
    a.size = size;
    r.asset.value = Some(a);
    r
}

fn wanted_hashes(s: &Store) -> Vec<AssetHash> {
    s.wanted().unwrap().into_iter().map(|w| w.hash).collect()
}

// ---------------------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------------------

#[test]
fn asset_and_partial_paths_follow_the_documented_layout() {
    // Case: the hash e3b0c442…b855 in a store rooted at <dir>.
    // Expected: asset path <dir>/assets/e3/b0/<64 hex>; partial path <dir>/partial/<64 hex>.part;
    // databases at <dir>/db/library.sqlite and <dir>/db/history.sqlite; the other folders exist.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = AssetHash::from_hex(EMPTY_SHA).unwrap();
    let p = s.paths();
    assert_eq!(p.root, dir.path());
    assert_eq!(
        p.asset(&h),
        dir.path()
            .join("assets")
            .join("e3")
            .join("b0")
            .join(EMPTY_SHA)
    );
    assert_eq!(
        p.partial(&h),
        dir.path().join("partial").join(format!("{EMPTY_SHA}.part"))
    );
    assert_eq!(p.library_db, dir.path().join("db").join("library.sqlite"));
    assert_eq!(p.history_db, dir.path().join("db").join("history.sqlite"));
    for d in [
        &p.assets,
        &p.history_cache,
        &p.partial,
        &p.import_tmp,
        &p.db_dir,
    ] {
        assert!(d.is_dir(), "{d:?}");
    }
    assert!(p.library_db.is_file() && p.history_db.is_file());
}

// ---------------------------------------------------------------------------------------
// Import
// ---------------------------------------------------------------------------------------

#[test]
fn a_zero_byte_file_imports_as_a_normal_favorite() {
    // Case: import an empty file "empty.txt".
    // Expected: a File favorite of size 0 whose hash is the SHA-256 of nothing; the stored
    // file exists with length 0 and state Local; garbage collection keeps it; reading it
    // returns no bytes; presence is Full{0}.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = import(&s, src.path(), "empty.txt", b"");
    let h = AssetHash::from_hex(EMPTY_SHA).unwrap();
    let d = s.favorite(&id).unwrap();
    assert_eq!(
        (
            d.summary.kind,
            d.summary.byte_size,
            d.summary.asset,
            d.summary.local_state
        ),
        (FavoriteKind::File, Some(0), Some(h), LocalState::Local)
    );
    assert_eq!(std::fs::metadata(d.file_path.unwrap()).unwrap().len(), 0);
    assert_eq!(s.gc_assets().unwrap(), GcReport::default());
    assert_eq!(s.presence(&h).unwrap(), AssetPresence::Full { size: 0 });
    assert_eq!(s.read_chunk(&h, 0, 100).unwrap(), Vec::<u8>::new());
    assert_eq!(count_files(&s.paths().assets), 1);
}

#[test]
fn identical_content_under_different_names_is_stored_once() {
    // Case: the same 9 bytes imported as "a.pdf", "b.txt" and "c" (no extension).
    // Expected: three favorites, each with its own name, kind and MIME type; one file in
    // assets/; the 2nd and 3rd report "already saved" pointing at the first (the earliest).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"same data";
    let r1 = s
        .import_file(&write_file(src.path(), "a.pdf", bytes), None, None)
        .unwrap();
    let r2 = s
        .import_file(&write_file(src.path(), "b.txt", bytes), None, None)
        .unwrap();
    let r3 = s
        .import_file(&write_file(src.path(), "c", bytes), None, None)
        .unwrap();
    assert_eq!(r1.already_in, None);
    assert_eq!(r2.already_in.as_ref().unwrap().favorite_id, r1.favorite_id);
    assert_eq!(r3.already_in.as_ref().unwrap().favorite_id, r1.favorite_id);
    assert_eq!(count_files(&s.paths().assets), 1);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
    let rows = [
        (r1.favorite_id, "a.pdf", "application/pdf"),
        (r2.favorite_id, "b.txt", "text/plain"),
        (r3.favorite_id, "c", "application/octet-stream"),
    ];
    for (id, name, mime) in rows {
        let d = s.favorite(&id).unwrap();
        assert_eq!(
            (
                d.summary.title.as_str(),
                d.summary.filename.as_deref(),
                d.summary.mime.as_deref(),
                d.summary.asset,
                d.summary.byte_size
            ),
            (name, Some(name), Some(mime), Some(sha(bytes)), Some(9)),
            "{name}"
        );
    }
    assert_eq!(s.library_counts().unwrap().all, 3);
}

#[test]
fn already_saved_hint_follows_live_favorites_only() {
    // Case: bytes saved as A (in collection "Work") and B (Unsorted). Import again → hint;
    // trash A, import → hint; trash B too, import → hint; delete "Work" keeping contents after
    // restoring A, import → hint.
    // Expected: hints are A/"Work" → B/Unsorted → none (items in Recently Deleted do not
    // count) → A with no collection (its collection is gone). The bytes stay stored once.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let work = s.create_collection("Work", None).unwrap();
    let p = write_file(src.path(), "x.bin", b"shared bytes");
    let a = s.import_file(&p, None, Some(work)).unwrap().favorite_id;
    let b = s.import_file(&p, None, None).unwrap().favorite_id;

    let h = s.import_file(&p, None, None).unwrap();
    let hint = h.already_in.unwrap();
    assert_eq!(
        (
            hint.favorite_id,
            hint.collection,
            hint.collection_name.as_deref()
        ),
        (a, Some(work), Some("Work"))
    );
    s.delete(&[h.favorite_id, a]).unwrap();
    let h = s.import_file(&p, None, None).unwrap();
    let hint = h.already_in.unwrap();
    assert_eq!(
        (hint.favorite_id, hint.collection, hint.collection_name),
        (b, None, None)
    );
    s.delete(&[h.favorite_id, b]).unwrap();
    let h = s.import_file(&p, None, None).unwrap();
    assert_eq!(h.already_in, None);
    s.delete(&[h.favorite_id]).unwrap();
    assert_eq!(count_files(&s.paths().assets), 1);

    s.restore(&[a]).unwrap();
    s.delete_collection(&work, false).unwrap();
    let hint = s.import_file(&p, None, None).unwrap().already_in.unwrap();
    assert_eq!(
        (hint.favorite_id, hint.collection, hint.collection_name),
        (a, None, None)
    );
}

#[test]
fn import_options_table() {
    // Case: import "data.bin" / "photo.png" with each combination of options in the table.
    // Expected: (kind, title, file name, MIME, info) as listed. Rules: a blank title falls
    // back to the file name; a file-name override also drives kind and MIME; a MIME override
    // decides the kind only when the extension is unknown.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bin = write_file(src.path(), "data.bin", b"0123456789");
    let png = write_file(src.path(), "photo.png", b"png0123456789");
    let o = ImportOptions::default;
    type Want = (
        FavoriteKind,
        &'static str,
        &'static str,
        &'static str,
        Option<&'static str>,
    );
    let rows: Vec<(&str, &std::path::Path, ImportOptions, Want)> = vec![
        (
            "defaults",
            &bin,
            o(),
            (
                FavoriteKind::File,
                "data.bin",
                "data.bin",
                "application/octet-stream",
                None,
            ),
        ),
        (
            "title is trimmed",
            &bin,
            ImportOptions {
                title: Some("  My data  ".into()),
                ..o()
            },
            (
                FavoriteKind::File,
                "My data",
                "data.bin",
                "application/octet-stream",
                None,
            ),
        ),
        (
            "blank title falls back to the file name",
            &bin,
            ImportOptions {
                title: Some("   ".into()),
                ..o()
            },
            (
                FavoriteKind::File,
                "data.bin",
                "data.bin",
                "application/octet-stream",
                None,
            ),
        ),
        (
            "file-name override decides kind and MIME",
            &bin,
            ImportOptions {
                filename: Some("Holiday.MOV".into()),
                ..o()
            },
            (
                FavoriteKind::Video,
                "Holiday.MOV",
                "Holiday.MOV",
                "video/quicktime",
                None,
            ),
        ),
        (
            "MIME override on an unknown extension: image",
            &bin,
            ImportOptions {
                mime: Some("image/avif".into()),
                ..o()
            },
            (
                FavoriteKind::Image,
                "data.bin",
                "data.bin",
                "image/avif",
                None,
            ),
        ),
        (
            "MIME override on an unknown extension: video",
            &bin,
            ImportOptions {
                mime: Some("video/3gpp".into()),
                ..o()
            },
            (
                FavoriteKind::Video,
                "data.bin",
                "data.bin",
                "video/3gpp",
                None,
            ),
        ),
        (
            "MIME override on an unknown extension: other",
            &bin,
            ImportOptions {
                mime: Some("application/x-custom".into()),
                ..o()
            },
            (
                FavoriteKind::File,
                "data.bin",
                "data.bin",
                "application/x-custom",
                None,
            ),
        ),
        (
            "MIME override on a known extension keeps the extension's kind",
            &png,
            ImportOptions {
                mime: Some("application/pdf".into()),
                ..o()
            },
            (
                FavoriteKind::Image,
                "photo.png",
                "photo.png",
                "application/pdf",
                None,
            ),
        ),
        (
            "display info is stored",
            &png,
            ImportOptions {
                info: Some("2400×1200".into()),
                ..o()
            },
            (
                FavoriteKind::Image,
                "photo.png",
                "photo.png",
                "image/png",
                Some("2400×1200"),
            ),
        ),
        (
            "unicode title and name",
            &bin,
            ImportOptions {
                title: Some("发票 🧾".into()),
                filename: Some("发票 2025.pdf".into()),
                ..o()
            },
            (
                FavoriteKind::File,
                "发票 🧾",
                "发票 2025.pdf",
                "application/pdf",
                None,
            ),
        ),
    ];
    for (label, path, opts, want) in rows {
        let id = s.import_file_with(path, opts).unwrap().favorite_id;
        let d = s.favorite(&id).unwrap();
        assert_eq!(
            (
                d.summary.kind,
                d.summary.title.as_str(),
                d.summary.filename.as_deref().unwrap(),
                d.summary.mime.as_deref().unwrap(),
                d.summary.info.as_deref()
            ),
            want,
            "{label}"
        );
    }
}

#[test]
fn import_tags_are_cleaned_like_set_tags() {
    // Case: import with tags [" #q3 ", "q3", "", "#", "work"].
    // Expected: the favorite's tags are ["q3", "work"]: trimmed, leading '#' removed, blanks
    // and duplicates dropped (the same rule as set_tags and create_texts).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(dir.path(), "a.bin", b"x");
    let id = s
        .import_file_with(
            &p,
            ImportOptions {
                tags: [" #q3 ", "q3", "", "#", "work"]
                    .iter()
                    .map(|t| t.to_string())
                    .collect(),
                ..Default::default()
            },
        )
        .unwrap()
        .favorite_id;
    assert_eq!(
        s.favorite(&id).unwrap().tags,
        vec!["q3".to_string(), "work".to_string()]
    );
    // And set_tags with the same cleaned list is then a no-op.
    let n = seq(&s);
    s.set_tags(&id, &["#q3".to_string(), "work".to_string()])
        .unwrap();
    assert_eq!(seq(&s), n);
}

#[test]
fn import_into_a_collection_and_into_missing_ones() {
    // Case: import into an existing collection; into an unknown id; into a deleted collection.
    // Expected: first → the favorite is in the collection. Others → NotFound("collection <id>"),
    // no favorite, nothing left in assets/ or import-tmp/.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    let p = write_file(src.path(), "a.bin", b"in collection");
    let id = s.import_file(&p, None, Some(c)).unwrap().favorite_id;
    assert_eq!(s.favorite(&id).unwrap().summary.collection, Some(c));

    let other = write_file(src.path(), "b.bin", b"never stored");
    let ghost = RecordId::new();
    assert_eq!(
        s.import_file(&other, None, Some(ghost)),
        Err(CoreError::NotFound(format!("collection {ghost}")))
    );
    let gone = s.create_collection("Gone", None).unwrap();
    s.delete_collection(&gone, false).unwrap();
    assert_eq!(
        s.import_file(&other, None, Some(gone)),
        Err(CoreError::NotFound(format!("collection {gone}")))
    );
    assert_eq!(s.library_counts().unwrap().all, 1);
    assert_eq!(count_files(&s.paths().assets), 1);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
}

#[test]
fn free_space_check_needs_the_file_size_plus_ten_percent() {
    // Case: a 1,000-byte file; free space reported as 1,099 and then as 1,100 bytes.
    // Expected: 1,099 → Err(NoSpace{needed: 1100}), nothing created; 1,100 → imported.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let p = write_file(src.path(), "k.bin", &[3u8; 1000]);
    s.set_free_space_override(Some(1_099));
    assert_eq!(s.free_space().unwrap(), 1_099);
    assert_eq!(
        s.import_file(&p, None, None),
        Err(CoreError::NoSpace { needed: 1_100 })
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(count_files(&s.paths().assets), 0);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
    assert_eq!(events.take(), vec![]);
    s.set_free_space_override(Some(1_100));
    assert!(s.import_file(&p, None, None).is_ok());
    s.set_free_space_override(None);
    assert!(s.free_space().unwrap() > 0);
}

#[test]
fn the_stored_copy_is_independent_of_the_source_file() {
    // Case: import a file, then overwrite the source with other bytes and import it again.
    // Expected: the first favorite still reads the original bytes; the second is a new
    // asset; two files in assets/.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "doc.txt", b"version one");
    let a = s.import_file(&p, None, None).unwrap().favorite_id;
    std::fs::write(&p, b"version two!").unwrap();
    let b = s.import_file(&p, None, None).unwrap();
    assert_eq!(b.already_in, None);
    assert_eq!(
        std::fs::read(s.favorite_file_path(&a).unwrap().unwrap()).unwrap(),
        b"version one"
    );
    assert_eq!(
        std::fs::read(s.favorite_file_path(&b.favorite_id).unwrap().unwrap()).unwrap(),
        b"version two!"
    );
    assert_eq!(count_files(&s.paths().assets), 2);
}

#[test]
fn importing_again_repairs_a_truncated_stored_file() {
    // Case: the stored file of a favorite was truncated on disk (damage); the same bytes are
    // imported again.
    // Expected: the stored file has the full, correct bytes again and both favorites read them.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"complete content";
    let p = write_file(src.path(), "f.bin", bytes);
    let a = s.import_file(&p, None, None).unwrap().favorite_id;
    let stored = s.favorite_file_path(&a).unwrap().unwrap();
    std::fs::write(&stored, b"comp").unwrap();
    let b = s.import_file(&p, None, None).unwrap().favorite_id;
    assert_eq!(std::fs::read(&stored).unwrap(), bytes);
    assert_eq!(s.favorite_file_path(&b).unwrap(), Some(stored));
    assert_eq!(count_files(&s.paths().assets), 1);
}

#[test]
fn a_larger_file_round_trips_bit_for_bit() {
    // Case: import a 2.5 MiB file (crosses the 1 MiB streaming buffer twice).
    // Expected: the recorded hash and size match the bytes, and the stored file is identical.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes: Vec<u8> = (0..(5 * MIB / 2) as u32).map(|i| (i % 241) as u8).collect();
    let id = import(&s, src.path(), "big.zip", &bytes);
    let d = s.favorite(&id).unwrap();
    assert_eq!(d.summary.asset, Some(sha(&bytes)));
    assert_eq!(d.summary.byte_size, Some(bytes.len() as u64));
    assert_eq!(std::fs::read(d.file_path.unwrap()).unwrap(), bytes);
}

// ---------------------------------------------------------------------------------------
// Thumbnails
// ---------------------------------------------------------------------------------------

#[test]
fn thumbnail_set_replace_and_repeat() {
    // Case: set thumbnail T1 on a file favorite; set T1 again; replace with T2.
    // Expected: after T1: summary.thumb = sha(T1), a thumbnail path that exists, size 4
    // recorded, seq +1. Setting T1 again writes nothing. After T2: thumb = sha(T2), T1's
    // file is removed from assets/ (2 files: the file and T2).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = import(&s, src.path(), "p.png", b"image bytes");
    let n = seq(&s);
    let t1 = s.set_thumbnail(&id, b"jpg1").unwrap();
    assert_eq!(t1, sha(b"jpg1"));
    assert_eq!(seq(&s), n + 1);
    let d = s.favorite(&id).unwrap();
    assert_eq!(d.summary.thumb, Some(t1));
    assert_eq!(d.summary.thumb_path, Some(s.paths().asset(&t1)));
    assert_eq!(std::fs::read(s.paths().asset(&t1)).unwrap(), b"jpg1");
    let rec = s.favorite_record(&id).unwrap().unwrap();
    assert_eq!(rec.asset.value.as_ref().unwrap().thumb_size, Some(4));
    assert_eq!(rec.asset.value.as_ref().unwrap().hash, sha(b"image bytes"));

    assert_eq!(s.set_thumbnail(&id, b"jpg1").unwrap(), t1);
    assert_eq!(seq(&s), n + 1, "same thumbnail again is a no-op");

    let t2 = s.set_thumbnail(&id, b"jpeg-2").unwrap();
    assert_eq!(seq(&s), n + 2);
    assert_eq!(s.favorite(&id).unwrap().summary.thumb, Some(t2));
    assert_eq!(s.file_path(&t1), None, "replaced thumbnail is released");
    assert_eq!(count_files(&s.paths().assets), 2);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
}

#[test]
fn thumbnail_error_table_leaves_no_files_behind() {
    // Case: set_thumbnail on (a) an unknown id, (b) a text favorite, (c) a purged file
    // favorite, (d) a file favorite created on another device.
    // Expected: (a) NotFound("favorite <id>"); (b) and (c) Invalid("favorite has no file");
    // (d) Invalid("only the device that saved the file makes its thumbnail"). In every case
    // nothing is written and no thumbnail file stays in assets/ or import-tmp/.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ghost = RecordId::new();
    let text = s.create_text(FavoriteKind::Text, None, "t", None).unwrap();
    let purged = import(&s, src.path(), "gone.bin", b"gone");
    s.delete(&[purged]).unwrap();
    s.purge(&[purged]).unwrap();
    let foreign = remote_file_record(b"remote bytes", "r.bin", None);
    put(&s, &foreign);
    let n = seq(&s);
    let files = count_files(&s.paths().assets);
    let rows = [
        (
            "unknown",
            ghost,
            CoreError::NotFound(format!("favorite {ghost}")),
        ),
        (
            "text",
            text,
            CoreError::Invalid("favorite has no file".into()),
        ),
        (
            "purged",
            purged,
            CoreError::Invalid("favorite has no file".into()),
        ),
        (
            "other device",
            foreign.id,
            CoreError::Invalid("only the device that saved the file makes its thumbnail".into()),
        ),
    ];
    for (label, id, want) in rows {
        assert_eq!(s.set_thumbnail(&id, b"thumb bytes"), Err(want), "{label}");
        assert_eq!(seq(&s), n, "{label}");
        assert_eq!(count_files(&s.paths().assets), files, "{label}");
        assert_eq!(count_files(&s.paths().import_tmp), 0, "{label}");
        assert_eq!(s.file_path(&sha(b"thumb bytes")), None, "{label}");
    }
}

#[test]
fn thumbnail_needs_free_space_for_its_bytes() {
    // Case: free space 3 bytes; a 4-byte thumbnail.
    // Expected: Err(NoSpace{needed: 4}); the favorite has no thumbnail.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = import(&s, dir.path(), "p.png", b"image");
    s.set_free_space_override(Some(3));
    assert_eq!(
        s.set_thumbnail(&id, b"1234"),
        Err(CoreError::NoSpace { needed: 4 })
    );
    assert_eq!(s.favorite(&id).unwrap().summary.thumb, None);
}

#[test]
fn a_thumbnail_shared_by_two_favorites_lives_until_both_are_gone() {
    // Case: two different files with the same thumbnail bytes; the first favorite is purged,
    // then the second.
    // Expected: after the first purge the thumbnail file is still there (1 file + thumb = 2
    // files); after the second, assets/ is empty.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = import(&s, src.path(), "a.png", b"file a");
    let b = import(&s, src.path(), "b.png", b"file b");
    let t = s.set_thumbnail(&a, b"same thumb").unwrap();
    assert_eq!(s.set_thumbnail(&b, b"same thumb").unwrap(), t);
    assert_eq!(count_files(&s.paths().assets), 3);
    s.delete(&[a]).unwrap();
    s.purge(&[a]).unwrap();
    assert_eq!(s.file_path(&t), Some(s.paths().asset(&t)));
    assert_eq!(count_files(&s.paths().assets), 2);
    s.delete(&[b]).unwrap();
    s.purge(&[b]).unwrap();
    assert_eq!(count_files(&s.paths().assets), 0);
}

// ---------------------------------------------------------------------------------------
// Reference counting and garbage collection
// ---------------------------------------------------------------------------------------

#[test]
fn a_file_shared_by_three_favorites_is_removed_with_the_last_one() {
    // Case: the same bytes imported three times; the favorites are purged one by one.
    // Expected: 1 stored file after purge 1 and 2; 0 after purge 3. Deleting (Recently
    // Deleted) alone never removes the file.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "x.bin", b"three owners");
    let ids: Vec<RecordId> = (0..3)
        .map(|_| s.import_file(&p, None, None).unwrap().favorite_id)
        .collect();
    s.delete(&ids).unwrap();
    assert_eq!(count_files(&s.paths().assets), 1);
    for (i, want) in [(0usize, 1usize), (1, 1), (2, 0)] {
        s.purge(&[ids[i]]).unwrap();
        assert_eq!(count_files(&s.paths().assets), want, "after purge {i}");
    }
    assert_eq!(s.gc_assets().unwrap(), GcReport::default());
}

#[test]
fn a_tombstone_arriving_by_sync_releases_the_local_file() {
    // Case: a favorite with a local file; the purged state of that favorite arrives from
    // another device.
    // Expected: the favorite becomes a tombstone here and its file is removed from assets/.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = import(&s, dir.path(), "x.bin", b"to be purged remotely");
    assert_eq!(count_files(&s.paths().assets), 1);
    let mut rec = s.favorite_record(&id).unwrap().unwrap();
    let h = Hlc::new(lp_model::wall_ms() + 5_000, 0);
    let (dot, _) = rec.begin_edit(REMOTE, h);
    rec.deleted = lp_model::Field::new(Some(h), dot, h);
    rec.title = lp_model::Field::new(String::new(), dot, h);
    rec.asset = lp_model::Field::new(None, dot, h);
    rec.purged = true;
    put(&s, &rec);
    assert!(s.favorite_record(&id).unwrap().unwrap().purged);
    assert_eq!(count_files(&s.paths().assets), 0);
}

#[test]
fn gc_removes_unreferenced_damaged_and_foreign_files_only() {
    // Case: assets/ holds (1) a favorite's file, (2) its thumbnail, (3) an unreferenced file
    // of 6 bytes under a valid hash name, (4) a 4-byte file whose name is not a hash,
    // (5) a second favorite's file truncated from 12 to 3 bytes.
    // Expected: gc_assets reports assets_removed = 1 (3), corrupt_removed = 2 (4 and 5),
    // bytes_freed = 6 + 4 + 3 = 13. (1) and (2) stay; the damaged favorite's state becomes
    // Remote. A second run removes nothing.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let good = import(&s, src.path(), "good.png", b"good file bytes");
    let thumb = s.set_thumbnail(&good, b"thumb").unwrap();
    let orphan = sha(b"orphan");
    let op = s.paths().asset(&orphan);
    std::fs::create_dir_all(op.parent().unwrap()).unwrap();
    std::fs::write(&op, b"orphan").unwrap();
    std::fs::write(s.paths().assets.join("notes.txt"), b"junk").unwrap();
    let damaged = import(&s, src.path(), "damaged.bin", b"twelve bytes");
    std::fs::write(s.favorite_file_path(&damaged).unwrap().unwrap(), b"twe").unwrap();

    assert_eq!(
        s.gc_assets().unwrap(),
        GcReport {
            assets_removed: 1,
            bytes_freed: 13,
            corrupt_removed: 2,
        }
    );
    assert_eq!(s.local_state(&good).unwrap(), LocalState::Local);
    assert_eq!(s.file_path(&thumb), Some(s.paths().asset(&thumb)));
    assert_eq!(s.local_state(&damaged).unwrap(), LocalState::Remote);
    assert_eq!(count_files(&s.paths().assets), 2);
    assert_eq!(s.gc_assets().unwrap(), GcReport::default());
}

#[test]
fn gc_keeps_files_of_trashed_favorites_conflict_sides_and_running_downloads() {
    // Case: assets/ holds the file of a trashed favorite, the file of the losing side of an
    // asset conflict, and a complete file whose hash also has a partial download in progress.
    // Expected: gc_assets removes nothing.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let trashed = import(&s, src.path(), "t.bin", b"trashed file");
    s.delete(&[trashed]).unwrap();

    let (winner, loser) = (b"winner bytes".as_slice(), b"loser bytes!".as_slice());
    let rec = remote_file_record(winner, "c.bin", None);
    let side = |bytes: &[u8], counter| ConflictSide {
        value: ConflictValue::Asset(Some(AssetRef {
            hash: sha(bytes),
            size: bytes.len() as u64,
            mime: "application/octet-stream".into(),
            filename: "c.bin".into(),
            thumb: None,
            info: None,
            thumb_size: None,
        })),
        dot: Dot {
            device: REMOTE,
            counter,
        },
        hlc: Hlc::new(1_000, 0),
    };
    s.put_merged(
        SyncRecord::Favorite(rec.clone()),
        vec![ConflictCopy {
            favorite_id: rec.id,
            field: ConflictField::Asset,
            a: side(winner, 1),
            b: side(loser, 2),
        }],
    )
    .unwrap();
    download(&s, winner);
    download(&s, loser);

    let busy = sha(b"busy");
    let bp = s.paths().asset(&busy);
    std::fs::create_dir_all(bp.parent().unwrap()).unwrap();
    std::fs::write(&bp, b"busy").unwrap();
    std::fs::write(s.paths().partial(&busy), b"bu").unwrap();

    assert_eq!(s.gc_assets().unwrap(), GcReport::default());
    assert_eq!(count_files(&s.paths().assets), 4);

    // Resolving the conflict for side A releases the losing side's file.
    assert_eq!(
        s.resolve_conflict(&rec.id, ConflictChoice::A).unwrap(),
        None
    );
    assert_eq!(s.file_path(&sha(loser)), None);
    assert_eq!(
        s.file_path(&sha(winner)),
        Some(s.paths().asset(&sha(winner)))
    );
}

#[test]
fn gc_on_an_empty_store_reports_nothing() {
    // Case: gc_assets on a new store.
    // Expected: an all-zero report.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert_eq!(s.gc_assets().unwrap(), GcReport::default());
}

// ---------------------------------------------------------------------------------------
// Missing files, paths and local state
// ---------------------------------------------------------------------------------------

#[test]
fn local_state_and_paths_table() {
    // Case: a text favorite; a remote file (nothing here); a remote file with 5 bytes of a
    // partial download; an imported file; an unknown id.
    // Expected: local_state None / Remote / Downloading{5} / Local / NotFound;
    // favorite_file_path None / None / None / Some(path) / NotFound.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let text = s.create_text(FavoriteKind::Text, None, "t", None).unwrap();
    let remote = remote_file_record(b"remote file", "r.bin", None);
    put(&s, &remote);
    let partial = remote_file_record(b"partially here", "p.bin", None);
    put(&s, &partial);
    s.write_chunk(&sha(b"partially here"), 0, b"parti").unwrap();
    let local = import(&s, src.path(), "l.bin", b"local file");
    let ghost = RecordId::new();

    assert_eq!(s.local_state(&text), Ok(LocalState::None));
    assert_eq!(s.local_state(&remote.id), Ok(LocalState::Remote));
    assert_eq!(
        s.local_state(&partial.id),
        Ok(LocalState::Downloading { have: 5 })
    );
    assert_eq!(s.local_state(&local), Ok(LocalState::Local));
    assert_eq!(
        s.local_state(&ghost),
        Err(CoreError::NotFound(format!("favorite {ghost}")))
    );

    assert_eq!(s.favorite_file_path(&text), Ok(None));
    assert_eq!(s.favorite_file_path(&remote.id), Ok(None));
    assert_eq!(s.favorite_file_path(&partial.id), Ok(None));
    assert_eq!(
        s.favorite_file_path(&local),
        Ok(Some(s.paths().asset(&sha(b"local file"))))
    );
    assert_eq!(
        s.favorite_file_path(&ghost),
        Err(CoreError::NotFound(format!("favorite {ghost}")))
    );
    // The summaries agree with local_state.
    assert_eq!(
        s.favorite(&partial.id).unwrap().summary.local_state,
        LocalState::Downloading { have: 5 }
    );
    assert_eq!(s.favorite(&partial.id).unwrap().file_path, None);
    assert_eq!(s.file_path(&sha(b"nothing")), None);
}

#[test]
fn a_file_that_vanished_from_disk_reads_as_remote_and_is_wanted_again() {
    // Case: the stored file of an imported favorite is deleted behind the store's back.
    // Expected: local_state Remote; file paths None; presence Missing; read_chunk
    // NotFound("asset <hash>"); the desktop wants the file again (hash and size); importing
    // the same bytes again brings it back to Local.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"now you see me";
    let p = write_file(src.path(), "v.bin", bytes);
    let id = s.import_file(&p, None, None).unwrap().favorite_id;
    let h = sha(bytes);
    std::fs::remove_file(s.paths().asset(&h)).unwrap();

    assert_eq!(s.local_state(&id), Ok(LocalState::Remote));
    assert_eq!(s.favorite_file_path(&id), Ok(None));
    assert_eq!(s.favorite(&id).unwrap().file_path, None);
    assert_eq!(s.presence(&h), Ok(AssetPresence::Missing));
    assert_eq!(
        s.read_chunk(&h, 0, 10),
        Err(CoreError::NotFound(format!("asset {h}")))
    );
    assert_eq!(
        s.wanted().unwrap(),
        vec![WantedAsset {
            hash: h,
            size: bytes.len() as u64
        }]
    );
    s.import_file(&p, None, None).unwrap();
    assert_eq!(s.local_state(&id), Ok(LocalState::Local));
    assert_eq!(s.wanted().unwrap(), vec![]);
}

// ---------------------------------------------------------------------------------------
// Chunk API
// ---------------------------------------------------------------------------------------

#[test]
fn read_chunk_table() {
    // Case: a stored 10-byte file "0123456789" read with each (offset, length) in the table.
    // Expected: the listed bytes; reads past the end are shortened; offset = size gives
    // nothing; offset > size → Invalid("offset past end of file").
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = download(&s, b"0123456789");
    let rows: [(u64, usize, &[u8]); 8] = [
        (0, 10, b"0123456789"),
        (0, 4, b"0123"),
        (3, 4, b"3456"),
        (8, 100, b"89"),
        (0, 1_000_000, b"0123456789"),
        (10, 5, b""),
        (5, 0, b""),
        (9, 1, b"9"),
    ];
    for (offset, len, want) in rows {
        assert_eq!(
            s.read_chunk(&h, offset, len).unwrap(),
            want,
            "offset {offset} len {len}"
        );
    }
    assert_eq!(
        s.read_chunk(&h, 11, 1),
        Err(CoreError::Invalid("offset past end of file".into()))
    );
    // A partial download cannot be read as an asset.
    let other = sha(b"incomplete");
    s.write_chunk(&other, 0, b"inc").unwrap();
    assert_eq!(
        s.read_chunk(&other, 0, 3),
        Err(CoreError::NotFound(format!("asset {other}")))
    );
}

#[test]
fn presence_follows_the_download_life_cycle() {
    // Case: an asset before any chunk, after an empty chunk, after 4 of 8 bytes, after all
    // 8 bytes, after finish, and after a discard_partial call on the finished asset.
    // Expected: Missing → Partial{0} → Partial{4} → Partial{8} → Full{8} → Full{8}.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"abcdefgh";
    let h = sha(bytes);
    assert_eq!(s.presence(&h), Ok(AssetPresence::Missing));
    s.write_chunk(&h, 0, b"").unwrap();
    assert_eq!(s.presence(&h), Ok(AssetPresence::Partial { have: 0 }));
    s.write_chunk(&h, 0, &bytes[..4]).unwrap();
    assert_eq!(s.presence(&h), Ok(AssetPresence::Partial { have: 4 }));
    s.write_chunk(&h, 4, &bytes[4..]).unwrap();
    assert_eq!(s.presence(&h), Ok(AssetPresence::Partial { have: 8 }));
    assert_eq!(s.finish(&h, 8), Ok(true));
    assert_eq!(s.presence(&h), Ok(AssetPresence::Full { size: 8 }));
    assert!(!s.paths().partial(&h).exists());
    assert_eq!(std::fs::read(s.paths().asset(&h)).unwrap(), bytes);
    assert_eq!(s.discard_partial(&h), Ok(()));
    assert_eq!(s.presence(&h), Ok(AssetPresence::Full { size: 8 }));
}

#[test]
fn write_chunk_rejects_wrong_offsets_with_the_expected_offset_in_the_message() {
    // Case: 3 bytes are held; chunks arrive at offset 5 (gap), 0 (repeat) and 2 (overlap).
    // Expected: each is refused with Invalid("chunk offset N but 3 bytes held") and the
    // partial file still holds exactly the first 3 bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = sha(b"abcdefgh");
    s.write_chunk(&h, 0, b"abc").unwrap();
    for offset in [5u64, 0, 2] {
        assert_eq!(
            s.write_chunk(&h, offset, b"zz"),
            Err(CoreError::Invalid(format!(
                "chunk offset {offset} but 3 bytes held"
            ))),
            "offset {offset}"
        );
    }
    assert_eq!(std::fs::read(s.paths().partial(&h)).unwrap(), b"abc");
    // A first chunk that does not start at 0 is refused too.
    let other = sha(b"other");
    assert_eq!(
        s.write_chunk(&other, 1, b"x"),
        Err(CoreError::Invalid("chunk offset 1 but 0 bytes held".into()))
    );
    assert_eq!(s.presence(&other), Ok(AssetPresence::Missing));
}

#[test]
fn write_chunk_after_completion_and_without_space() {
    // Case: (1) a chunk for an asset that is already complete; (2) a 100-byte chunk with
    // 99 bytes free, then with exactly 100 bytes free.
    // Expected: (1) Invalid("asset already complete"), no partial file is created;
    // (2) NoSpace{needed: 100} and nothing written, then Ok.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = download(&s, b"done");
    assert_eq!(
        s.write_chunk(&h, 0, b"done"),
        Err(CoreError::Invalid("asset already complete".into()))
    );
    assert!(!s.paths().partial(&h).exists());

    let data = [8u8; 100];
    let h2 = sha(&data);
    s.set_free_space_override(Some(99));
    assert_eq!(
        s.write_chunk(&h2, 0, &data),
        Err(CoreError::NoSpace { needed: 100 })
    );
    assert_eq!(s.presence(&h2), Ok(AssetPresence::Missing));
    s.set_free_space_override(Some(100));
    assert_eq!(s.write_chunk(&h2, 0, &data), Ok(()));
    assert_eq!(s.presence(&h2), Ok(AssetPresence::Partial { have: 100 }));
}

#[test]
fn finish_failure_table_deletes_the_partial_and_marks_nothing_available() {
    // Case: downloads that must not be accepted: (a) one flipped byte, (b) interrupted after
    // half of the bytes, (c) right bytes but the announced size is one too large, (d) one too
    // small, (e) trailing extra byte, (f) announced size 0 for a non-empty asset with no chunk.
    // Expected: finish returns Ok(false) each time; the partial file is deleted; presence is
    // Missing; nothing appears in assets/.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let good = b"the real content";
    let h = sha(good);
    let mut flipped = good.to_vec();
    flipped[3] ^= 0xff;
    let mut longer = good.to_vec();
    longer.push(b'!');
    let rows: [(&str, &[u8], u64); 5] = [
        ("flipped byte", &flipped, 16),
        ("interrupted halfway", &good[..8], 16),
        ("announced size too large", good, 17),
        ("announced size too small", good, 15),
        ("extra trailing byte", &longer, 16),
    ];
    for (label, written, announced) in rows {
        s.write_chunk(&h, 0, written).unwrap();
        assert_eq!(s.finish(&h, announced), Ok(false), "{label}");
        assert!(!s.paths().partial(&h).exists(), "{label}");
        assert_eq!(s.presence(&h), Ok(AssetPresence::Missing), "{label}");
    }
    assert_eq!(s.finish(&h, 0), Ok(false), "size 0 for a non-empty asset");
    assert_eq!(s.presence(&h), Ok(AssetPresence::Missing));
    assert_eq!(count_files(&s.paths().assets), 0);
    assert_eq!(count_files(&s.paths().partial), 0);
    // After all those failures a correct download still succeeds.
    s.write_chunk(&h, 0, good).unwrap();
    assert_eq!(s.finish(&h, 16), Ok(true));
    assert_eq!(s.presence(&h), Ok(AssetPresence::Full { size: 16 }));
}

#[test]
fn finish_without_a_download_and_finish_twice() {
    // Case: finish for an asset nothing was written for; finish again after a successful finish.
    // Expected: the first → Err(NotFound("partial <hash>")); the repeat → Ok(true) (already
    // complete), with the asset unchanged.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let h = sha(b"payload");
    assert_eq!(
        s.finish(&h, 7),
        Err(CoreError::NotFound(format!("partial {h}")))
    );
    assert_eq!(events.take(), vec![]);
    s.write_chunk(&h, 0, b"payload").unwrap();
    assert_eq!(s.finish(&h, 7), Ok(true));
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged]);
    assert_eq!(s.finish(&h, 7), Ok(true));
    assert_eq!(
        s.finish(&h, 999),
        Ok(true),
        "already complete: nothing to verify"
    );
    assert_eq!(std::fs::read(s.paths().asset(&h)).unwrap(), b"payload");
}

#[test]
fn discard_partial_cancels_a_download_and_is_idempotent() {
    // Case: 5 bytes downloaded, then discard_partial twice; then the download starts over.
    // Expected: presence Missing after the first discard; the second discard is Ok; the new
    // download starts at offset 0 again.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let h = sha(b"0123456789");
    s.write_chunk(&h, 0, b"01234").unwrap();
    assert_eq!(s.discard_partial(&h), Ok(()));
    assert_eq!(s.presence(&h), Ok(AssetPresence::Missing));
    assert_eq!(s.discard_partial(&h), Ok(()));
    assert_eq!(
        s.write_chunk(&h, 5, b"56789"),
        Err(CoreError::Invalid("chunk offset 5 but 0 bytes held".into()))
    );
    s.write_chunk(&h, 0, b"0123456789").unwrap();
    assert_eq!(s.finish(&h, 10), Ok(true));
}

#[test]
fn a_download_in_many_small_chunks_verifies() {
    // Case: 1,000 bytes written in 7-byte chunks, each at the offset presence() reports.
    // Expected: every chunk is accepted; finish returns true; the stored bytes are identical.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let data: Vec<u8> = (0..1000u32).map(|i| (i * 31 % 256) as u8).collect();
    let h = sha(&data);
    for chunk in data.chunks(7) {
        let have = match s.presence(&h).unwrap() {
            AssetPresence::Missing => 0,
            AssetPresence::Partial { have } => have,
            AssetPresence::Full { .. } => panic!("complete too early"),
        };
        s.write_chunk(&h, have, chunk).unwrap();
    }
    assert_eq!(s.finish(&h, 1000), Ok(true));
    assert_eq!(s.read_chunk(&h, 0, 2000).unwrap(), data);
}

// ---------------------------------------------------------------------------------------
// Startup recovery
// ---------------------------------------------------------------------------------------

#[test]
fn recovery_report_counts_each_kind_of_leftover() {
    // Case: import-tmp/ holds two files and a directory; partial/ holds (a) a resumable
    // download a favorite still references, (b) a download nothing references, (c) a file
    // with a malformed name, (d) a partial for an asset that is already complete.
    // Expected: recover() reports import_temps_removed = 3, partials_removed = 3,
    // partials_kept = 1; only (a) is left, with its bytes intact.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = s.paths().clone();
    std::fs::write(p.import_tmp.join("one.tmp"), b"1").unwrap();
    std::fs::write(p.import_tmp.join("two.tmp"), b"22").unwrap();
    std::fs::create_dir_all(p.import_tmp.join("dir/inner")).unwrap();
    std::fs::write(p.import_tmp.join("dir/inner/x"), b"333").unwrap();

    let wanted = remote_file_record(b"still wanted file", "w.bin", None);
    put(&s, &wanted);
    s.write_chunk(&sha(b"still wanted file"), 0, b"still")
        .unwrap();
    std::fs::write(p.partial(&sha(b"nobody wants this")), b"nob").unwrap();
    std::fs::write(p.partial.join("garbage.part"), b"g").unwrap();
    import(&s, src.path(), "done.bin", b"already complete");
    std::fs::write(p.partial(&sha(b"already complete")), b"alr").unwrap();

    assert_eq!(
        s.recover().unwrap(),
        RecoveryReport {
            import_temps_removed: 3,
            partials_removed: 3,
            partials_kept: 1,
        }
    );
    assert_eq!(count_files(&p.import_tmp), 0);
    assert_eq!(count_files(&p.partial), 1);
    assert_eq!(
        std::fs::read(p.partial(&sha(b"still wanted file"))).unwrap(),
        b"still"
    );
    assert_eq!(
        s.recover().unwrap().partials_kept,
        1,
        "a second run keeps it too"
    );
}

#[test]
fn a_partial_download_of_a_trashed_favorite_is_kept_but_not_of_a_purged_one() {
    // Case: partial downloads for a favorite in Recently Deleted and for a purged favorite;
    // the store is reopened (startup recovery).
    // Expected: the trashed favorite's partial survives (it may be restored); the purged
    // favorite's partial is removed.
    let dir = tempfile::tempdir().unwrap();
    let (keep, drop_) = (
        b"trashed file bytes".as_slice(),
        b"purged file bytes".as_slice(),
    );
    {
        let s = open(dir.path());
        let a = remote_file_record(keep, "a.bin", None);
        let b = remote_file_record(drop_, "b.bin", None);
        put(&s, &a);
        put(&s, &b);
        s.write_chunk(&sha(keep), 0, b"tra").unwrap();
        s.write_chunk(&sha(drop_), 0, b"pur").unwrap();
        s.delete(&[a.id, b.id]).unwrap();
        s.purge(&[b.id]).unwrap();
    }
    let s = open(dir.path());
    assert_eq!(
        s.presence(&sha(keep)),
        Ok(AssetPresence::Partial { have: 3 })
    );
    assert_eq!(s.presence(&sha(drop_)), Ok(AssetPresence::Missing));
}

// ---------------------------------------------------------------------------------------
// What each device wants to download
// ---------------------------------------------------------------------------------------

#[test]
fn desktop_wants_every_missing_file_smallest_first() {
    // Case (Mac): remote files of 300, 100 and 200 bytes (the 200-byte one in Recently
    // Deleted), one with a 50-byte thumbnail, one with a thumbnail of unknown size, plus an
    // imported local file and a text note.
    // Expected: wanted() = thumbnail(50), 100, 200, 300 in that order. The thumbnail without
    // a size is skipped, the local file and the note are not listed.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut big = remote_sized(3, 300);
    let mut a = big.asset.value.clone().unwrap();
    a.thumb = Some(AssetHash([33; 32]));
    a.thumb_size = Some(50);
    big.asset.value = Some(a);
    let mut small = remote_sized(1, 100);
    let mut a = small.asset.value.clone().unwrap();
    a.thumb = Some(AssetHash([11; 32]));
    a.thumb_size = None;
    small.asset.value = Some(a);
    let trashed = remote_sized(2, 200);
    for r in [&big, &small, &trashed] {
        put(&s, r);
    }
    s.delete(&[trashed.id]).unwrap();
    import(&s, dir.path(), "local.bin", b"local");
    s.create_text(FavoriteKind::Text, None, "note", None)
        .unwrap();
    assert_eq!(
        s.wanted().unwrap(),
        vec![
            WantedAsset {
                hash: AssetHash([33; 32]),
                size: 50
            },
            WantedAsset {
                hash: AssetHash([1; 32]),
                size: 100
            },
            WantedAsset {
                hash: AssetHash([2; 32]),
                size: 200
            },
            WantedAsset {
                hash: AssetHash([3; 32]),
                size: 300
            },
        ]
    );
}

#[test]
fn wanted_lists_a_file_shared_by_several_favorites_once() {
    // Case: two remote favorites referencing the same hash, and a purged third one.
    // Expected: one wanted entry for that hash; after the bytes arrive, none.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"shared remote file";
    let a = remote_file_record(bytes, "a.bin", None);
    let b = remote_file_record(bytes, "b.bin", None);
    put(&s, &a);
    put(&s, &b);
    assert_eq!(
        s.wanted().unwrap(),
        vec![WantedAsset {
            hash: sha(bytes),
            size: bytes.len() as u64
        }]
    );
    download(&s, bytes);
    assert_eq!(s.wanted().unwrap(), vec![]);
    assert_eq!(s.local_state(&a.id), Ok(LocalState::Local));
    assert_eq!(s.local_state(&b.id), Ok(LocalState::Local));
}

#[test]
fn purged_favorites_want_nothing() {
    // Case: a remote file favorite is deleted and purged before its file was downloaded.
    // Expected: wanted() is empty.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let r = remote_sized(7, 1000);
    put(&s, &r);
    assert_eq!(wanted_hashes(&s), vec![AssetHash([7; 32])]);
    s.delete(&[r.id]).unwrap();
    s.purge(&[r.id]).unwrap();
    assert_eq!(s.wanted().unwrap(), vec![]);
}

#[test]
fn phone_auto_download_threshold_table() {
    // Case (iPhone): remote files of 0 bytes, 5 MiB, exactly 20 MiB, 20 MiB + 1 and 100 MiB;
    // the setting phone_auto_download_mb is unset, 20, 5, 100, 0, -1, and the invalid values
    // "abc" and 2.5.
    // Expected: files at or under the threshold are wanted: unset = the default Always (since
    // 1.2.1) → all five; 20 → the first three; 5 → two; 100 → all five; 0 → only the empty
    // file; -1 → all five; an invalid value falls back to the default Always → all five.
    let sizes = [0, 5 * MIB, 20 * MIB, 20 * MIB + 1, 100 * MIB];
    let rows: [(&str, Option<serde_json::Value>, usize); 8] = [
        ("unset", None, 5),
        ("20", Some(serde_json::json!(20)), 3),
        ("5", Some(serde_json::json!(5)), 2),
        ("100", Some(serde_json::json!(100)), 5),
        ("0", Some(serde_json::json!(0)), 1),
        ("-1", Some(serde_json::json!(-1)), 5),
        ("text", Some(serde_json::json!("abc")), 5),
        ("fraction", Some(serde_json::json!(2.5)), 5),
    ];
    for (label, setting, want) in rows {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = open_with(dir.path(), "iPhone", Profile::Phone);
        if let Some(v) = &setting {
            s.set_setting("phone_auto_download_mb", v).unwrap();
        }
        for (i, size) in sizes.iter().enumerate() {
            put(&s, &remote_sized(i as u8 + 1, *size));
        }
        let got = s.wanted().unwrap();
        assert_eq!(got.len(), want, "setting {label}");
        // Always the smallest ones, in ascending size.
        assert_eq!(
            got.iter().map(|w| w.size).collect::<Vec<_>>(),
            sizes[..want].to_vec(),
            "setting {label}"
        );
    }
}

#[test]
fn phone_policy_per_favorite_state() {
    // Case (iPhone, "Up to 20 MB"): a 100 MiB remote file (above the threshold) in each state: plain,
    // Keep offline, requested, Keep offline but in Recently Deleted; and a small file in
    // Recently Deleted that has a thumbnail.
    // Expected: wanted = the Keep-offline file and the requested file, plus the trashed
    // favorite's thumbnail; not the plain large file, not files of trashed favorites.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = open_with(dir.path(), "iPhone", Profile::Phone);
    s.set_setting("phone_auto_download_mb", &serde_json::json!(20))
        .unwrap();
    let plain = remote_sized(1, 100 * MIB);
    let keep = remote_sized(2, 100 * MIB);
    let requested = remote_sized(3, 100 * MIB);
    let keep_trashed = remote_sized(4, 100 * MIB);
    let mut small_trashed = remote_sized(5, 1000);
    let mut a = small_trashed.asset.value.clone().unwrap();
    a.thumb = Some(AssetHash([55; 32]));
    a.thumb_size = Some(10);
    small_trashed.asset.value = Some(a);
    for r in [&plain, &keep, &requested, &keep_trashed, &small_trashed] {
        put(&s, r);
    }
    s.set_keep_offline(&keep.id, true).unwrap();
    s.request_download(&requested.id).unwrap();
    s.set_keep_offline(&keep_trashed.id, true).unwrap();
    s.delete(&[keep_trashed.id, small_trashed.id]).unwrap();
    let mut got = wanted_hashes(&s);
    got.sort();
    assert_eq!(
        got,
        vec![AssetHash([2; 32]), AssetHash([3; 32]), AssetHash([55; 32])]
    );
    // Turning Keep offline off again stops wanting the file.
    s.set_keep_offline(&keep.id, false).unwrap();
    assert!(!wanted_hashes(&s).contains(&AssetHash([2; 32])));
    assert!(!s.favorite(&keep.id).unwrap().keep_offline);
}

#[test]
fn local_flags_on_unknown_favorites_are_not_found() {
    // Case: set_keep_offline and request_download with an unknown id.
    // Expected: NotFound("favorite <id>") and no event.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "iPhone", Profile::Phone);
    let ghost = RecordId::new();
    let nf = Err(CoreError::NotFound(format!("favorite {ghost}")));
    assert_eq!(s.set_keep_offline(&ghost, true), nf);
    assert_eq!(s.request_download(&ghost), nf);
    assert_eq!(events.take(), vec![]);
}

#[test]
fn keep_offline_round_trips_and_notifies() {
    // Case: Keep offline on, then off, for a file favorite.
    // Expected: detail.keep_offline true then false; one LibraryChanged per call; no
    // change-log entry (the flag is local, never synced).
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "iPhone", Profile::Phone);
    let id = import(&s, dir.path(), "a.bin", b"x");
    let n = seq(&s);
    events.take();
    s.set_keep_offline(&id, true).unwrap();
    assert!(s.favorite(&id).unwrap().keep_offline);
    s.set_keep_offline(&id, false).unwrap();
    assert!(!s.favorite(&id).unwrap().keep_offline);
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged; 2]);
    assert_eq!(seq(&s), n);
}

// ---------------------------------------------------------------------------------------
// Replication flags and eviction
// ---------------------------------------------------------------------------------------

#[test]
fn unreplicated_flag_table() {
    // Case: an asset imported here; the same after a peer verified it; an asset downloaded
    // from a peer; an unknown hash.
    // Expected: is_unreplicated_local_asset = true, false, false, false.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    import(&s, dir.path(), "mine.bin", b"made here");
    let mine = sha(b"made here");
    assert_eq!(s.is_unreplicated_local_asset(&mine), Ok(true));
    s.mark_asset_peer_verified(&mine).unwrap();
    assert_eq!(s.is_unreplicated_local_asset(&mine), Ok(false));
    let got = download(&s, b"came from a peer");
    assert_eq!(s.is_unreplicated_local_asset(&got), Ok(false));
    assert_eq!(s.is_unreplicated_local_asset(&sha(b"unknown")), Ok(false));
}

#[test]
fn eviction_frees_least_recently_opened_first_and_stops_at_the_target() {
    // Case (iPhone): downloaded files A (1,000 bytes, opened 30 days ago), B (3,000, never
    // opened), C (2,000, never opened). Evict with target 1 byte, then target 2,001 bytes.
    // Expected: target 1 → frees B only (3,000: never-opened first, larger first);
    // target 2,001 → frees C (2,000) and then A (1,000) = 3,000. Each state follows.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "iPhone", Profile::Phone);
    let now = 1_800_000_000_000u64;
    let mk = |seed: u8, len: usize| {
        let bytes = vec![seed; len];
        let r = remote_file_record(&bytes, &format!("{seed}.bin"), None);
        put(&s, &r);
        download(&s, &bytes);
        r.id
    };
    let (a, b, c) = (mk(1, 1000), mk(2, 3000), mk(3, 2000));
    s.mark_opened(&a, now - 30 * 24 * 3600 * 1000).unwrap();
    events.take();

    assert_eq!(s.evict_for_space(1, now), Ok(3000));
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged]);
    assert_eq!(
        (s.local_state(&a), s.local_state(&b), s.local_state(&c)),
        (
            Ok(LocalState::Local),
            Ok(LocalState::Remote),
            Ok(LocalState::Local)
        )
    );
    assert_eq!(s.evict_for_space(2001, now), Ok(3000));
    assert_eq!(
        (s.local_state(&a), s.local_state(&c)),
        (Ok(LocalState::Remote), Ok(LocalState::Remote))
    );
    // Nothing left to evict: 0 freed and no event.
    events.take();
    assert_eq!(s.evict_for_space(u64::MAX, now), Ok(0));
    assert_eq!(events.take(), vec![]);
}

#[test]
fn eviction_recently_opened_boundary_is_exactly_seven_days() {
    // Case (iPhone): a downloaded file opened at time O. Evict at O + 7 days - 1 ms, then at
    // exactly O + 7 days.
    // Expected: protected one millisecond before (0 freed); evictable at exactly 7 days
    // (500 freed).
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = open_with(dir.path(), "iPhone", Profile::Phone);
    let bytes = vec![4u8; 500];
    let r = remote_file_record(&bytes, "f.bin", None);
    put(&s, &r);
    download(&s, &bytes);
    let opened = 1_800_000_000_000u64;
    s.mark_opened(&r.id, opened).unwrap();
    assert_eq!(RECENT_OPEN_MS, 7 * 24 * 60 * 60 * 1000);
    assert_eq!(
        s.evict_for_space(u64::MAX, opened + RECENT_OPEN_MS - 1),
        Ok(0)
    );
    assert_eq!(
        s.evict_for_space(u64::MAX, opened + RECENT_OPEN_MS),
        Ok(500)
    );
}

#[test]
fn eviction_protects_a_file_if_any_favorite_using_it_is_kept_offline() {
    // Case (iPhone): two favorites share one downloaded file; one of them is Keep offline.
    // Then Keep offline is switched off.
    // Expected: nothing evicted while one is kept offline; the 800 bytes are freed afterwards.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = open_with(dir.path(), "iPhone", Profile::Phone);
    let bytes = vec![6u8; 800];
    let a = remote_file_record(&bytes, "a.bin", None);
    let b = remote_file_record(&bytes, "b.bin", None);
    put(&s, &a);
    put(&s, &b);
    download(&s, &bytes);
    s.set_keep_offline(&b.id, true).unwrap();
    let now = 1_800_000_000_000u64;
    assert_eq!(s.evict_for_space(u64::MAX, now), Ok(0));
    s.set_keep_offline(&b.id, false).unwrap();
    assert_eq!(s.evict_for_space(u64::MAX, now), Ok(800));
}

#[test]
fn eviction_with_target_zero_or_on_a_mac_frees_nothing() {
    // Case: a downloaded, evictable file; evict with target 0 on an iPhone, and with a huge
    // target on a Mac.
    // Expected: 0 bytes freed in both cases; the files stay Local.
    let bytes = vec![2u8; 300];
    for (profile, target) in [(Profile::Phone, 0u64), (Profile::Desktop, u64::MAX)] {
        let dir = tempfile::tempdir().unwrap();
        let (s, _) = open_with(dir.path(), "device", profile);
        let r = remote_file_record(&bytes, "f.bin", None);
        put(&s, &r);
        download(&s, &bytes);
        assert_eq!(
            s.evict_for_space(target, 1_800_000_000_000),
            Ok(0),
            "{profile:?}"
        );
        assert_eq!(s.local_state(&r.id), Ok(LocalState::Local), "{profile:?}");
    }
}

#[test]
fn eviction_never_touches_thumbnails() {
    // Case (iPhone): a downloaded file with a downloaded thumbnail; evict everything.
    // Expected: the file's bytes are freed (400); the thumbnail stays on disk.
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = open_with(dir.path(), "iPhone", Profile::Phone);
    let bytes = vec![1u8; 400];
    let r = remote_file_record(&bytes, "f.bin", Some((b"thumbnail", Some(9))));
    put(&s, &r);
    download(&s, &bytes);
    let t = download(&s, b"thumbnail");
    assert_eq!(s.evict_for_space(u64::MAX, 1_800_000_000_000), Ok(400));
    assert_eq!(s.file_path(&t), Some(s.paths().asset(&t)));
    assert_eq!(
        s.favorite(&r.id).unwrap().summary.thumb_path,
        Some(s.paths().asset(&t))
    );
}

// ---------------------------------------------------------------------------------------
// Storage report
// ---------------------------------------------------------------------------------------

#[test]
fn storage_report_by_category() {
    // Case: a live file of 1,000 bytes with a 40-byte thumbnail; the same 1,000 bytes saved
    // a second time (shared); a trashed file of 300 bytes; a trashed copy of the live file;
    // a remote file that is not here; a 70-byte partial download; a 25-byte import temp file.
    // Expected: favorites_bytes = 1,040 (shared bytes counted once); trash_bytes = 300 (the
    // trashed copy of a live file is not trash-only); partial_bytes = 95;
    // history_cache_bytes = 0; limit = 500 MiB; database_bytes > 0.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let live = write_file(src.path(), "live.bin", &[1u8; 1000]);
    let a = s.import_file(&live, None, None).unwrap().favorite_id;
    s.set_thumbnail(&a, &[2u8; 40]).unwrap();
    s.import_file(&live, None, None).unwrap();
    let dup_trashed = s.import_file(&live, None, None).unwrap().favorite_id;
    let trashed = import(&s, src.path(), "old.bin", &[3u8; 300]);
    s.delete(&[trashed, dup_trashed]).unwrap();
    put(&s, &remote_sized(9, 5_000));
    std::fs::write(s.paths().partial(&AssetHash([9; 32])), [0u8; 70]).unwrap();
    std::fs::write(s.paths().import_tmp.join("x.tmp"), [0u8; 25]).unwrap();
    let r = s.storage_report().unwrap();
    assert_eq!(r.favorites_bytes, 1_040);
    assert_eq!(r.trash_bytes, 300);
    assert_eq!(r.partial_bytes, 95);
    assert_eq!(r.history_cache_bytes, 0);
    assert_eq!(r.history_cache_limit_bytes, 500 * MIB);
    assert!(r.database_bytes > 0);
}

#[test]
fn storage_report_of_an_empty_store() {
    // Case: storage_report on a new store.
    // Expected: every category 0 except the databases (> 0) and the cache limit (500 MiB).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let r = s.storage_report().unwrap();
    assert_eq!(
        (
            r.favorites_bytes,
            r.trash_bytes,
            r.partial_bytes,
            r.history_cache_bytes,
            r.history_cache_limit_bytes
        ),
        (0, 0, 0, 0, 500 * MIB)
    );
    assert!(r.database_bytes > 0);
}
