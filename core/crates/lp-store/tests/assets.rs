mod common;

use common::*;
use lp_model::{AssetPresence, AssetStore, CoreError, FavoriteKind, SyncRecord, SyncStore};
use lp_store::{LocalState, Profile, Store, StoreOptions};
use sha2::{Digest, Sha256};

fn sha(b: &[u8]) -> lp_model::AssetHash {
    lp_model::AssetHash(Sha256::digest(b).into())
}

// Case: import a 3,000,000-byte Report.pdf into Work, the same bytes again as "copy.pdf", delete
// the source, then import shot.PNG and demo.mov.
// Expected: first import has no already_in; File kind, title "Report.pdf", mime application/pdf,
// exact size and SHA-256, Local, same bytes on disk; second is a new favorite whose hint names the
// first and "Work"; 1 asset file, empty import-tmp.
// Expected: the stored file still exists after the source is deleted; the PNG imports as Image and
// the MOV as Video.
#[test]
fn import_streams_hashes_and_dedupes() {
    // TC10
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    let p = write_file(src.path(), "Report.pdf", &bytes);
    let work = s.create_collection("Work", None).unwrap();

    let r1 = s.import_file(&p, None, Some(work)).unwrap();
    assert!(r1.already_in.is_none());
    let d = s.favorite(&r1.favorite_id).unwrap();
    assert_eq!(d.summary.kind, FavoriteKind::File);
    assert_eq!(d.summary.title, "Report.pdf");
    assert_eq!(d.summary.mime.as_deref(), Some("application/pdf"));
    assert_eq!(d.summary.byte_size, Some(bytes.len() as u64));
    assert_eq!(d.summary.asset, Some(sha(&bytes)));
    assert_eq!(d.summary.local_state, LocalState::Local);
    assert_eq!(std::fs::read(d.file_path.unwrap()).unwrap(), bytes);

    // Same bytes again under another name: a separate favorite sharing the stored bytes.
    let p2 = write_file(src.path(), "copy.pdf", &bytes);
    let r2 = s.import_file(&p2, Some("Copy"), None).unwrap();
    assert_ne!(r2.favorite_id, r1.favorite_id);
    let hint = r2.already_in.unwrap();
    assert_eq!(hint.favorite_id, r1.favorite_id);
    assert_eq!(hint.collection_name.as_deref(), Some("Work"));
    assert_eq!(count_files(&s.paths().assets), 1, "bytes stored once");
    assert_eq!(count_files(&s.paths().import_tmp), 0);

    // TC02: deleting the source keeps the favorite intact.
    std::fs::remove_file(&p).unwrap();
    assert!(s
        .favorite_file_path(&r1.favorite_id)
        .unwrap()
        .unwrap()
        .is_file());

    // Kinds by extension.
    let img = write_file(src.path(), "shot.PNG", b"png-bytes");
    assert_eq!(
        s.favorite(&s.import_file(&img, None, None).unwrap().favorite_id)
            .unwrap()
            .summary
            .kind,
        FavoriteKind::Image
    );
    let vid = write_file(src.path(), "demo.mov", b"mov-bytes");
    assert_eq!(
        s.favorite(&s.import_file(&vid, None, None).unwrap().favorite_id)
            .unwrap()
            .summary
            .kind,
        FavoriteKind::Video
    );
}

// Case: import a missing path, then a directory.
// Expected: both fail with CoreError::SourceMissing; change seq unchanged, 0 favorites, no asset or
// import-tmp files.
#[test]
fn missing_source_creates_nothing() {
    // TC05
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let seq = s.current_seq().unwrap();
    let err = s
        .import_file(&dir.path().join("nope.mov"), None, None)
        .unwrap_err();
    assert_eq!(err, CoreError::SourceMissing);
    let err = s.import_file(dir.path(), None, None).unwrap_err();
    assert_eq!(
        err,
        CoreError::SourceMissing,
        "a directory is not a file source"
    );
    assert_eq!(s.current_seq().unwrap(), seq);
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(count_files(&s.paths().assets), 0);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
}

// Case: import a 10,000-byte big.bin with free space forced to 5,000, then with the override
// removed.
// Expected: first exactly CoreError::NoSpace{needed: 11000} (size plus 10%), with the change seq
// unchanged, 0 favorites, no asset or import-tmp files; then the import succeeds with no
// already_in hint, 1 favorite of kind File titled "big.bin", byte_size 10000, the bytes' SHA-256,
// Local, the same bytes on disk, 1 asset file and an empty import-tmp.
#[test]
fn no_space_refuses_import() {
    // TC24
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = vec![7u8; 10_000];
    let p = write_file(dir.path(), "big.bin", &bytes);
    let seq = s.current_seq().unwrap();
    s.set_free_space_override(Some(5_000));
    assert_eq!(
        s.import_file(&p, None, None).unwrap_err(),
        CoreError::NoSpace { needed: 11_000 }
    );
    assert_eq!(s.current_seq().unwrap(), seq);
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(count_files(&s.paths().assets), 0);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
    s.set_free_space_override(None);
    let r = s.import_file(&p, None, None).unwrap();
    assert!(r.already_in.is_none());
    assert_eq!(s.library_counts().unwrap().all, 1);
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(d.summary.kind, FavoriteKind::File);
    assert_eq!(d.summary.title, "big.bin");
    assert_eq!(d.summary.byte_size, Some(10_000));
    assert_eq!(d.summary.asset, Some(sha(&bytes)));
    assert_eq!(d.summary.local_state, LocalState::Local);
    assert_eq!(std::fs::read(d.file_path.unwrap()).unwrap(), bytes);
    assert_eq!(count_files(&s.paths().assets), 1);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
}

// Case: leave a temp import file, an orphan asset and two stray partial downloads, then reopen and
// run maintenance.
// Expected: import-tmp and partial dirs are empty after reopening, 0 favorites; maintenance reports
// 1 asset removed and the assets dir is empty.
#[test]
fn crash_mid_import_leaves_no_broken_favorite() {
    // TC05 / TC24: simulate a crash after streaming into import-tmp (and one after the rename
    // but before the database commit). Reopen: temp files are gone, no favorite exists, and
    // maintenance removes the orphaned asset.
    let dir = tempfile::tempdir().unwrap();
    {
        let s = open(dir.path());
        std::fs::write(s.paths().import_tmp.join("abc.tmp"), b"half a file").unwrap();
        let orphan = sha(b"orphan");
        let p = s.paths().asset(&orphan);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, b"orphan").unwrap();
        // And a stale partial download nobody references.
        std::fs::write(s.paths().partial(&sha(b"zzz")), b"zz").unwrap();
        std::fs::write(s.paths().partial.join("garbage.part"), b"zz").unwrap();
    }
    let s = open(dir.path());
    assert_eq!(count_files(&s.paths().import_tmp), 0);
    assert_eq!(count_files(&s.paths().partial), 0);
    assert_eq!(s.library_counts().unwrap().all, 0);
    let rep = s.run_maintenance(None).unwrap();
    assert_eq!(rep.gc.assets_removed, 1);
    assert_eq!(count_files(&s.paths().assets), 0);
}

// Case: two favorites share one file; the first gets a 4-byte thumbnail; delete and purge the
// first, then the second.
// Expected: 2 asset files; after delete still 2 and trash_bytes 4; after purging the first the
// thumbnail is gone and 1 file remains; after purging both, 0.
#[test]
fn purge_releases_unreferenced_assets_only() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(dir.path(), "a.txt", b"shared bytes");
    let a = s.import_file(&p, None, None).unwrap().favorite_id;
    let b = s.import_file(&p, None, None).unwrap().favorite_id;
    let thumb = s.set_thumbnail(&a, b"jpeg").unwrap();
    assert!(s.favorite(&a).unwrap().summary.thumb_path.is_some());
    assert_eq!(count_files(&s.paths().assets), 2);

    s.delete(&[a]).unwrap();
    assert_eq!(count_files(&s.paths().assets), 2, "trash keeps files");
    let rep = s.storage_report().unwrap();
    assert_eq!(rep.trash_bytes, 4, "only the thumbnail is trash-only");
    s.purge(&[a]).unwrap();
    assert!(s.file_path(&thumb).is_none(), "thumbnail released");
    assert_eq!(count_files(&s.paths().assets), 1, "file still used by b");
    s.delete(&[b]).unwrap();
    s.purge(&[b]).unwrap();
    assert_eq!(count_files(&s.paths().assets), 0);
}

// Case: download a 2,500,000-byte asset in chunks with a wrong offset, a disk-full refusal and a
// restart; then finish corrupted and wrong-size downloads.
// Expected: Missing → Partial{1,000,000}; wrong offset CoreError::Invalid; disk full
// CoreError::NoSpace with have unchanged; after reopen Partial{1,000,000} and
// Downloading{1,000,000}; finish true → Full{size}, read_chunk at 2,000,000 returns the tail,
// Local.
// Expected: corrupted bytes and a wrong size make finish return false and leave it Missing;
// discard_partial also leaves it Missing.
#[test]
fn write_chunk_finish_and_verification_failure() {
    // TC11 / TC12 / TC24
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let data: Vec<u8> = (0..2_500_000u32).map(|i| (i * 7 % 256) as u8).collect();
    let h = sha(&data);
    assert_eq!(s.presence(&h).unwrap(), AssetPresence::Missing);

    s.write_chunk(&h, 0, &data[..1_000_000]).unwrap();
    assert_eq!(
        s.presence(&h).unwrap(),
        AssetPresence::Partial { have: 1_000_000 }
    );
    // Wrong offset.
    assert!(matches!(
        s.write_chunk(&h, 5, &data[..10]),
        Err(CoreError::Invalid(_))
    ));
    // Disk full: refused, partial length unchanged.
    s.set_free_space_override(Some(100));
    assert!(matches!(
        s.write_chunk(&h, 1_000_000, &data[1_000_000..2_000_000]),
        Err(CoreError::NoSpace { .. })
    ));
    s.set_free_space_override(None);
    assert_eq!(
        s.presence(&h).unwrap(),
        AssetPresence::Partial { have: 1_000_000 }
    );

    // Resume after a "restart" (partial kept because a record references it).
    let rec = lp_model::FavoriteRecord::new(
        lp_model::RecordId::new(),
        FavoriteKind::Video,
        lp_model::DeviceId([9; 16]),
        lp_model::Hlc::new(1_000, 0),
        "Demo".into(),
        None,
        Some(lp_model::AssetRef {
            hash: h,
            size: data.len() as u64,
            mime: "video/mp4".into(),
            filename: "demo.mp4".into(),
            thumb: None,
            info: None,
            thumb_size: None,
        }),
        None,
    );
    s.put_merged(SyncRecord::Favorite(rec.clone()), vec![])
        .unwrap();
    drop(s);
    let s = open(dir.path());
    assert_eq!(
        s.presence(&h).unwrap(),
        AssetPresence::Partial { have: 1_000_000 }
    );
    assert_eq!(
        s.local_state(&rec.id).unwrap(),
        LocalState::Downloading { have: 1_000_000 }
    );
    s.write_chunk(&h, 1_000_000, &data[1_000_000..]).unwrap();
    assert!(s.finish(&h, data.len() as u64).unwrap());
    assert_eq!(
        s.presence(&h).unwrap(),
        AssetPresence::Full {
            size: data.len() as u64
        }
    );
    assert_eq!(
        s.read_chunk(&h, 2_000_000, 1 << 20).unwrap(),
        data[2_000_000..].to_vec()
    );
    assert_eq!(s.local_state(&rec.id).unwrap(), LocalState::Local);

    // Corrupted download: finish fails, partial deleted, nothing marked available.
    let other: Vec<u8> = vec![1, 2, 3, 4];
    let h2 = sha(&other);
    s.write_chunk(&h2, 0, &[1, 2, 9, 4]).unwrap();
    assert!(!s.finish(&h2, 4).unwrap());
    assert_eq!(s.presence(&h2).unwrap(), AssetPresence::Missing);
    // Wrong size with right hash prefix is also rejected.
    s.write_chunk(&h2, 0, &other).unwrap();
    assert!(!s.finish(&h2, 5).unwrap());
    s.write_chunk(&h2, 0, &other).unwrap();
    s.discard_partial(&h2).unwrap();
    assert_eq!(s.presence(&h2).unwrap(), AssetPresence::Missing);
}

fn remote_file(size: u64, seed: u8) -> lp_model::FavoriteRecord {
    lp_model::FavoriteRecord::new(
        lp_model::RecordId::new(),
        FavoriteKind::File,
        lp_model::DeviceId([9; 16]),
        lp_model::Hlc::new(1_000, seed as u16),
        format!("file {seed}"),
        None,
        Some(lp_model::AssetRef {
            hash: lp_model::AssetHash([seed; 32]),
            size,
            mime: "application/octet-stream".into(),
            filename: format!("f{seed}.bin"),
            thumb: Some(lp_model::AssetHash([seed.wrapping_add(100); 32])),
            info: None,
            thumb_size: Some(2_000),
        }),
        None,
    )
}

// Case: a 1 MiB and a 500 MiB remote file (each with a thumbnail) on a desktop, a phone, a phone
// with auto-download -1 and a phone with keep offline.
// Expected: desktop wants 4, largest last; phone set to "Up to 20 MB" wants 3 (not the big
// file) and the big file is Remote until request_download adds it; always-download phone wants 2; keep-offline goes from 1 to
// 2 and keep_offline is true.
#[test]
fn wanted_by_profile() {
    let mb = 1024 * 1024;
    let small = remote_file(mb, 1);
    let big = remote_file(500 * mb, 2);

    let dd = tempfile::tempdir().unwrap();
    let desk = open(dd.path());
    for r in [&small, &big] {
        desk.put_merged(SyncRecord::Favorite(r.clone()), vec![])
            .unwrap();
    }
    let w = desk.wanted().unwrap();
    assert_eq!(w.len(), 4, "desktop wants every file and thumbnail");
    assert_eq!(w.last().unwrap().size, 500 * mb, "smallest first");

    let pd = tempfile::tempdir().unwrap();
    let (phone, _) = open_with(pd.path(), "iPhone", Profile::Phone);
    // "Up to 20 MB" (the default is Always since 1.2.1).
    phone
        .set_setting("phone_auto_download_mb", &serde_json::json!(20))
        .unwrap();
    for r in [&small, &big] {
        phone
            .put_merged(SyncRecord::Favorite(r.clone()), vec![])
            .unwrap();
    }
    let w: Vec<_> = phone
        .wanted()
        .unwrap()
        .into_iter()
        .map(|w| w.hash)
        .collect();
    assert_eq!(w.len(), 3, "thumbnails + the small file");
    assert!(!w.contains(&lp_model::AssetHash([2; 32])));
    assert_eq!(phone.local_state(&big.id).unwrap(), LocalState::Remote);

    phone.request_download(&big.id).unwrap();
    assert!(phone
        .wanted()
        .unwrap()
        .iter()
        .any(|w| w.hash == lp_model::AssetHash([2; 32])));

    // Setting: always download.
    let pd2 = tempfile::tempdir().unwrap();
    let (phone2, _) = open_with(pd2.path(), "iPhone", Profile::Phone);
    phone2
        .set_setting("phone_auto_download_mb", &serde_json::json!(-1))
        .unwrap();
    phone2
        .put_merged(SyncRecord::Favorite(big.clone()), vec![])
        .unwrap();
    assert_eq!(phone2.wanted().unwrap().len(), 2);
    // Keep offline ("Up to 20 MB").
    let pd3 = tempfile::tempdir().unwrap();
    let (phone3, _) = open_with(pd3.path(), "iPhone", Profile::Phone);
    phone3
        .set_setting("phone_auto_download_mb", &serde_json::json!(20))
        .unwrap();
    phone3
        .put_merged(SyncRecord::Favorite(big.clone()), vec![])
        .unwrap();
    assert_eq!(phone3.wanted().unwrap().len(), 1);
    phone3.set_keep_offline(&big.id, true).unwrap();
    assert_eq!(phone3.wanted().unwrap().len(), 2);
    assert!(phone3.favorite(&big.id).unwrap().keep_offline);
}

// Case: a phone holds a kept-offline, a recently opened and a plain downloaded file plus its own
// unverified import; evict for unlimited space now, then a week later after the Mac verified the
// import; a desktop store also evicts.
// Expected: the import is unreplicated; first eviction frees 3000 (plain only, now Remote, others
// Local); nothing is wanted until request_download (then 1); later eviction frees 6000; desktop
// frees 0.
#[test]
fn phone_eviction_rules() {
    let pd = tempfile::tempdir().unwrap();
    let (phone, _) = open_with(pd.path(), "iPhone", Profile::Phone);
    let now = lp_model::wall_ms();
    let mk = |seed: u8, len: usize| -> (lp_model::FavoriteRecord, Vec<u8>) {
        let bytes = vec![seed; len];
        let mut r = remote_file(len as u64, seed);
        let mut a = r.asset.value.clone().unwrap();
        a.hash = sha(&bytes);
        a.thumb = None;
        r.asset.value = Some(a);
        (r, bytes)
    };
    let (kept, kb) = mk(1, 1000);
    let (opened, ob) = mk(2, 2000);
    let (plain, pb) = mk(3, 3000);
    for (r, b) in [(&kept, &kb), (&opened, &ob), (&plain, &pb)] {
        phone
            .put_merged(SyncRecord::Favorite(r.clone()), vec![])
            .unwrap();
        let h = r.asset.value.as_ref().unwrap().hash;
        phone.write_chunk(&h, 0, b).unwrap();
        assert!(phone.finish(&h, b.len() as u64).unwrap());
    }
    // A file created on the phone that no peer has verified yet.
    let src = write_file(pd.path(), "mine.bin", &[5u8; 4000]);
    let mine = phone.import_file(&src, None, None).unwrap().favorite_id;
    let mine_hash = phone.favorite(&mine).unwrap().summary.asset.unwrap();
    assert!(phone.is_unreplicated_local_asset(&mine_hash).unwrap());

    phone.set_keep_offline(&kept.id, true).unwrap();
    phone.mark_opened(&opened.id, now).unwrap();

    let freed = phone.evict_for_space(u64::MAX, now).unwrap();
    assert_eq!(freed, 3000, "only the plain file is evictable");
    assert_eq!(phone.local_state(&plain.id).unwrap(), LocalState::Remote);
    assert_eq!(phone.local_state(&kept.id).unwrap(), LocalState::Local);
    assert_eq!(phone.local_state(&opened.id).unwrap(), LocalState::Local);
    assert_eq!(phone.local_state(&mine).unwrap(), LocalState::Local);
    // Evicted small files are not auto-downloaded again; an explicit request re-wants them.
    assert!(phone.wanted().unwrap().is_empty());
    phone.request_download(&plain.id).unwrap();
    assert_eq!(phone.wanted().unwrap().len(), 1);

    // After the Mac verifies the phone's file, and a week after opening, both may go.
    phone.mark_asset_peer_verified(&mine_hash).unwrap();
    let later = now + lp_store::RECENT_OPEN_MS + 1;
    assert_eq!(phone.evict_for_space(u64::MAX, later).unwrap(), 2000 + 4000);

    // Desktop never evicts.
    let dd = tempfile::tempdir().unwrap();
    let desk = Store::open(dd.path(), StoreOptions::desktop("Mac")).unwrap();
    assert_eq!(desk.evict_for_space(u64::MAX, now).unwrap(), 0);
}

// Case: import a file, set its thumbnail, then look up hashes.
// Expected: the file hash gives (favorite, false), the thumbnail hash (favorite, true), an unknown
// hash None.
#[test]
fn favorite_for_hash_finds_file_and_thumbnail() {
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"some file bytes".to_vec();
    let p = write_file(src.path(), "a.pdf", &bytes);
    let r = s.import_file(&p, None, None).unwrap();
    assert_eq!(
        s.favorite_for_hash(&sha(&bytes)).unwrap(),
        Some((r.favorite_id, false))
    );
    let jpeg = [0xff, 0xd8, 0xff, 0xd9];
    s.set_thumbnail(&r.favorite_id, &jpeg).unwrap();
    assert_eq!(
        s.favorite_for_hash(&sha(&jpeg)).unwrap(),
        Some((r.favorite_id, true))
    );
    assert_eq!(s.favorite_for_hash(&sha(b"unknown")).unwrap(), None);
}
