//! Clipboard history: what a clip stores, consecutive-duplicate handling, limits and eviction
//! order, retention and cache expiry boundaries, file references that disappear, search,
//! paging, and saving a clip as a favorite.

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, FavoriteKind, RecordId};
use lp_store::{
    CleanupReport, ClipContent, HistoryClip, HistoryPolicy, NewClip, Profile, Store, StoredAs,
};
use std::path::PathBuf;

const DAY: u64 = 24 * 60 * 60 * 1000;
/// A fixed "now" so nothing depends on the wall clock.
const T: u64 = 1_764_079_402_000; // 2025-11-25 14:03:22 UTC

fn at(content: ClipContent, ms: u64) -> NewClip {
    NewClip {
        content,
        source_app: None,
        copied_at_ms: Some(ms),
    }
}

fn text(s: &str, ms: u64) -> NewClip {
    at(ClipContent::Text(s.to_string()), ms)
}

fn image(bytes: &[u8], ms: u64) -> NewClip {
    at(
        ClipContent::Image {
            bytes: bytes.to_vec(),
            mime: "image/png".into(),
        },
        ms,
    )
}

fn file(path: &std::path::Path, ms: u64) -> NewClip {
    at(
        ClipContent::File {
            path: path.to_path_buf(),
            bookmark: None,
            name_only: false,
            byte_size: None,
        },
        ms,
    )
}

/// A policy that never cleans anything up by itself.
fn lax() -> HistoryPolicy {
    HistoryPolicy {
        retention_days: 0,
        max_entries: 1_000_000,
        cache_cap_bytes: u64::MAX / 2,
        cache_max_age_ms: u64::MAX / 2,
    }
}

fn rec(s: &Store, clip: NewClip) -> RecordId {
    s.history()
        .record(clip, &lax())
        .unwrap()
        .expect("a new clip, not a duplicate")
}

fn listed(s: &Store) -> Vec<RecordId> {
    s.history()
        .list("", 0, 1000)
        .unwrap()
        .iter()
        .map(|c| c.id)
        .collect()
}

fn texts(s: &Store, search: &str) -> Vec<String> {
    s.history()
        .list(search, 0, 1000)
        .unwrap()
        .into_iter()
        .map(|c| c.text)
        .collect()
}

// ---------------------------------------------------------------------------------------
// What a clip stores
// ---------------------------------------------------------------------------------------

#[test]
fn text_link_and_code_clips_store_every_field() {
    // Case: one Text, one Link and one Code clip with a source app, copied at T, T+1, T+2.
    // Expected: each reads back with exactly the fields below; the size is the UTF-8 byte
    // length ("héllo 世界" = 13 bytes).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rows = [
        (
            ClipContent::Text("héllo 世界".into()),
            FavoriteKind::Text,
            "héllo 世界",
            13u64,
        ),
        (
            ClipContent::Link("https://example.com/a?b=c".into()),
            FavoriteKind::Link,
            "https://example.com/a?b=c",
            25,
        ),
        (
            ClipContent::Code("let x = 1;".into()),
            FavoriteKind::Code,
            "let x = 1;",
            10,
        ),
    ];
    for (i, (content, kind, text, bytes)) in rows.into_iter().enumerate() {
        let id = s
            .history()
            .record(
                NewClip {
                    content,
                    source_app: Some("com.apple.Notes".into()),
                    copied_at_ms: Some(T + i as u64),
                },
                &lax(),
            )
            .unwrap()
            .unwrap();
        assert_eq!(
            s.history().get(&id).unwrap(),
            HistoryClip {
                id,
                kind,
                text: text.to_string(),
                source_app: Some("com.apple.Notes".into()),
                copied_at_ms: T + i as u64,
                byte_size: Some(bytes),
                stored_as: StoredAs::Text { bytes },
                pinned: false,
                source_missing: false,
                favorited_as: None,
                file_path: None,
                bookmark: None,
                mime: None,
                cache_path: None,
                from_device: None,
                asset_hash: None,
                want: false,
                downloaded_at_ms: None,
                sent: false,
            },
            "{kind:?}"
        );
    }
    assert_eq!(s.history().count().unwrap(), 3);
}

#[test]
fn empty_text_clips_are_refused_for_every_text_kind() {
    // Case: record Text(""), Link("") and Code("").
    // Expected: Err(Invalid("empty clip")) each time; history stays empty.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for content in [
        ClipContent::Text(String::new()),
        ClipContent::Link(String::new()),
        ClipContent::Code(String::new()),
    ] {
        assert_eq!(
            s.history().record(at(content.clone(), T), &lax()),
            Err(CoreError::Invalid("empty clip".into())),
            "{content:?}"
        );
    }
    assert_eq!(s.history().count().unwrap(), 0);
}

#[test]
fn a_whitespace_only_clip_is_recorded_but_cannot_become_a_favorite() {
    // Case: record Text("   ") (history keeps exactly what was copied), then star it.
    // Expected: the clip is recorded with 3 bytes; favorite_from_history returns
    // Invalid("empty favorite"), creates nothing and leaves the clip unmarked.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = rec(&s, text("   ", T));
    assert_eq!(s.history().get(&id).unwrap().byte_size, Some(3));
    assert_eq!(
        s.favorite_from_history(&id, None),
        Err(CoreError::Invalid("empty favorite".into()))
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
    let c = s.history().get(&id).unwrap();
    assert_eq!((c.favorited_as, c.source_missing), (None, false));
}

#[test]
fn image_clip_is_cached_under_its_id_with_the_extension_of_its_type() {
    // Case: image clips of 300 bytes with MIME image/png, image/jpeg, image/tiff and an
    // unknown type.
    // Expected: kind Image, empty text, size 300, CachedCopy{300}, and a cache file named
    // "<clip id hex>.<ext>" (png, jpg, tiff, bin) holding exactly the bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for (i, (mime, ext)) in [
        ("image/png", "png"),
        ("image/jpeg", "jpg"),
        ("image/tiff", "tiff"),
        ("image/x-unknown", "bin"),
    ]
    .into_iter()
    .enumerate()
    {
        let bytes = vec![i as u8 + 1; 300];
        let id = rec(
            &s,
            at(
                ClipContent::Image {
                    bytes: bytes.clone(),
                    mime: mime.into(),
                },
                T + i as u64,
            ),
        );
        let c = s.history().get(&id).unwrap();
        let want_path = s
            .paths()
            .history_cache
            .join(format!("{}.{ext}", id.to_hex()));
        assert_eq!(
            (
                c.kind,
                c.text.as_str(),
                c.byte_size,
                c.stored_as,
                c.mime.as_deref()
            ),
            (
                FavoriteKind::Image,
                "",
                Some(300),
                StoredAs::CachedCopy { bytes: 300 },
                Some(mime)
            ),
            "{mime}"
        );
        assert_eq!(c.cache_path, Some(want_path.clone()), "{mime}");
        assert_eq!(std::fs::read(want_path).unwrap(), bytes, "{mime}");
        assert!(!c.source_missing, "{mime}");
    }
    assert_eq!(s.history().cache_bytes(), 1200);
}

#[test]
fn image_at_the_cache_cap_is_cached_and_one_byte_over_is_not() {
    // Case: cache cap 1,000 bytes; an image of exactly 1,000 bytes, then (fresh store) one of 1,001.
    // Expected: 1,000 → CachedCopy{1000}; 1,001 → not cached: Expired, source_missing = true,
    // size still 1,001, no file in history-cache/.
    let policy = HistoryPolicy {
        cache_cap_bytes: 1_000,
        ..lax()
    };
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .history()
        .record(image(&[1; 1000], T), &policy)
        .unwrap()
        .unwrap();
    assert_eq!(
        s.history().get(&id).unwrap().stored_as,
        StoredAs::CachedCopy { bytes: 1000 }
    );

    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .history()
        .record(image(&[1; 1001], T), &policy)
        .unwrap()
        .unwrap();
    let c = s.history().get(&id).unwrap();
    assert_eq!(
        (c.stored_as, c.source_missing, c.byte_size, c.cache_path),
        (StoredAs::Expired, true, Some(1001), None)
    );
    assert_eq!(count_files(&s.paths().history_cache), 0);
}

#[test]
fn file_clip_table() {
    // Case: file clips for the paths in the table (each file exists with the given bytes).
    // Expected: kind and MIME from the extension, text = file name, size = the file's size,
    // stored as a Reference with the path and bookmark; no bytes are copied anywhere.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rows = [
        ("holiday.PNG", FavoriteKind::Image, "image/png", 10usize),
        ("clip.mov", FavoriteKind::Video, "video/quicktime", 20),
        (
            "年度报告 final.pdf",
            FavoriteKind::File,
            "application/pdf",
            30,
        ),
        (
            "noextension",
            FavoriteKind::File,
            "application/octet-stream",
            0,
        ),
    ];
    for (i, (name, kind, mime, len)) in rows.into_iter().enumerate() {
        let p = write_file(src.path(), name, &vec![1u8; len]);
        let id = rec(
            &s,
            at(
                ClipContent::File {
                    path: p.clone(),
                    bookmark: Some(vec![0xb0, 0x0c]),
                    name_only: false,
                    byte_size: None,
                },
                T + i as u64,
            ),
        );
        let c = s.history().get(&id).unwrap();
        assert_eq!(
            (
                c.kind,
                c.text.as_str(),
                c.byte_size,
                c.stored_as,
                c.mime.as_deref(),
                c.file_path,
                c.bookmark,
                c.source_missing
            ),
            (
                kind,
                name,
                Some(len as u64),
                StoredAs::Reference,
                Some(mime),
                Some(p),
                Some(vec![0xb0, 0x0c]),
                false
            ),
            "{name}"
        );
    }
    assert_eq!(s.history().cache_bytes(), 0);
    assert_eq!(count_files(&s.paths().history_cache), 0);
    assert_eq!(count_files(&s.paths().assets), 0);
}

#[test]
fn file_clip_for_a_path_that_does_not_exist_is_still_a_reference() {
    // Case: record a file clip whose path does not exist (the file was removed between the
    // copy and the monitor reading it), without and with an explicit size.
    // Expected: a Reference clip named after the file; size None when unknown, the given
    // size when the monitor supplied one; not yet marked missing.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let gone = dir.path().join("vanished.mov");
    let id = rec(&s, file(&gone, T));
    let c = s.history().get(&id).unwrap();
    assert_eq!(
        (c.text.as_str(), c.byte_size, c.stored_as, c.source_missing),
        ("vanished.mov", None, StoredAs::Reference, false)
    );
    let other = dir.path().join("vanished2.mov");
    let id = rec(
        &s,
        at(
            ClipContent::File {
                path: other,
                bookmark: None,
                name_only: false,
                byte_size: Some(524_288_000),
            },
            T + 1,
        ),
    );
    assert_eq!(s.history().get(&id).unwrap().byte_size, Some(524_288_000));
}

#[test]
fn an_explicit_size_wins_over_the_size_on_disk() {
    // Case: a 5-byte file recorded with byte_size = Some(99).
    // Expected: the clip reports 99.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(dir.path(), "a.txt", b"12345");
    let id = rec(
        &s,
        at(
            ClipContent::File {
                path: p,
                bookmark: None,
                name_only: true,
                byte_size: Some(99),
            },
            T,
        ),
    );
    assert_eq!(s.history().get(&id).unwrap().byte_size, Some(99));
}

#[test]
fn name_only_clip_stores_neither_path_nor_bookmark_nor_size() {
    // Case: a name-only clip (App Store build) for an existing 5-byte file, with a bookmark
    // passed in by mistake.
    // Expected: NameOnly; text = file name; file_path None; bookmark None; size None.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(dir.path(), "secret plan.docx", b"12345");
    let id = rec(
        &s,
        at(
            ClipContent::File {
                path: p,
                bookmark: Some(vec![1, 2, 3]),
                name_only: true,
                byte_size: None,
            },
            T,
        ),
    );
    let c = s.history().get(&id).unwrap();
    assert_eq!(
        (
            c.stored_as,
            c.text.as_str(),
            c.file_path,
            c.bookmark,
            c.byte_size
        ),
        (StoredAs::NameOnly, "secret plan.docx", None, None, None)
    );
    assert_eq!(
        c.mime.as_deref(),
        Some("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
    );
}

// ---------------------------------------------------------------------------------------
// Consecutive duplicates
// ---------------------------------------------------------------------------------------

#[test]
fn consecutive_identical_copies_keep_one_entry_with_the_latest_time() {
    // Case: the same text is copied five times in a row at T, T+10, …, T+40.
    // Expected: the first call returns an id, the next four return None; history holds one
    // entry whose time is T+40.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let id = rec(&s, text("same", T));
    events.take();
    for i in 1..5u64 {
        assert_eq!(
            s.history().record(text("same", T + i * 10), &lax()),
            Ok(None),
            "copy {i}"
        );
    }
    assert_eq!(s.history().count().unwrap(), 1);
    assert_eq!(s.history().get(&id).unwrap().copied_at_ms, T + 40);
    assert_eq!(events.take(), vec![CoreEvent::HistoryChanged; 4]);
}

#[test]
fn a_duplicate_with_an_older_timestamp_never_moves_the_time_back() {
    // Case: text copied at T+100, then the same text reported with time T.
    // Expected: still one entry; its time stays T+100.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = rec(&s, text("same", T + 100));
    assert_eq!(s.history().record(text("same", T), &lax()), Ok(None));
    assert_eq!(s.history().get(&id).unwrap().copied_at_ms, T + 100);
}

#[test]
fn a_duplicate_updates_the_source_app_only_when_one_is_given() {
    // Case: copied from Safari; duplicate with no source app; duplicate from Notes.
    // Expected: source app Safari → Safari → Notes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut c = text("same", T);
    c.source_app = Some("Safari".into());
    let id = rec(&s, c);
    s.history().record(text("same", T + 1), &lax()).unwrap();
    assert_eq!(
        s.history().get(&id).unwrap().source_app.as_deref(),
        Some("Safari")
    );
    let mut c = text("same", T + 2);
    c.source_app = Some("Notes".into());
    s.history().record(c, &lax()).unwrap();
    assert_eq!(
        s.history().get(&id).unwrap().source_app.as_deref(),
        Some("Notes")
    );
}

#[test]
fn a_copy_b_copy_a_makes_three_entries() {
    // Case: copy "A", then "B", then "A" again.
    // Expected: three entries, newest first: A, B, A (only *consecutive* repeats collapse).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a1 = rec(&s, text("A", T));
    let b = rec(&s, text("B", T + 1));
    let a2 = rec(&s, text("A", T + 2));
    assert_eq!(listed(&s), vec![a2, b, a1]);
    assert_eq!(texts(&s, ""), vec!["A", "B", "A"]);
}

#[test]
fn near_duplicates_are_separate_entries() {
    // Case: "hello", "hello " (trailing space), "Hello" (case), and the same string as a
    // Link and as Code, copied one after the other.
    // Expected: five entries (duplicate detection is exact and per kind).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    rec(&s, text("hello", T));
    rec(&s, text("hello ", T + 1));
    rec(&s, text("Hello", T + 2));
    rec(&s, at(ClipContent::Link("Hello".into()), T + 3));
    rec(&s, at(ClipContent::Code("Hello".into()), T + 4));
    assert_eq!(s.history().count().unwrap(), 5);
}

#[test]
fn duplicate_detection_for_images_is_by_bytes_and_for_files_by_path() {
    // Case: image X twice (second time with another MIME type), then image Y; file /a/f.txt
    // twice, then /b/f.txt (same name, other folder).
    // Expected: X is one entry, Y a second; /a/f.txt one entry, /b/f.txt another: 4 in total.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    std::fs::create_dir_all(dir.path().join("a")).unwrap();
    std::fs::create_dir_all(dir.path().join("b")).unwrap();
    let fa = write_file(&dir.path().join("a"), "f.txt", b"1");
    let fb = write_file(&dir.path().join("b"), "f.txt", b"1");
    rec(&s, image(&[1; 50], T));
    assert_eq!(
        s.history().record(
            at(
                ClipContent::Image {
                    bytes: vec![1; 50],
                    mime: "image/jpeg".into()
                },
                T + 1
            ),
            &lax()
        ),
        Ok(None)
    );
    rec(&s, image(&[2; 50], T + 2));
    rec(&s, file(&fa, T + 3));
    assert_eq!(s.history().record(file(&fa, T + 4), &lax()), Ok(None));
    rec(&s, file(&fb, T + 5));
    assert_eq!(s.history().count().unwrap(), 4);
}

#[test]
fn a_picture_file_that_comes_back_as_image_data_stays_one_entry() {
    // Case: "Prices.png" is copied in Finder at T (offered to the iPhone or not); the same bytes
    // come back from the iPhone's clipboard as bare image data at T+7 s and again at T+11 s,
    // while another app is in front (2026-12-09).
    // Expected: both return None; one entry, still named Prices.png, a file reference from
    // Finder, at T+11 s; nothing in the image cache.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let bytes = [7u8; 5000];
    let p = write_file(dir.path(), "Prices.png", &bytes);
    let mut c = file(&p, T);
    c.source_app = Some("Finder".into());
    let id = rec(&s, c);
    events.take();
    for ms in [7_000, 11_000] {
        let mut back = image(&bytes, T + ms);
        back.source_app = Some("Claude".into());
        assert_eq!(s.history().record(back, &lax()), Ok(None), "+{ms} ms");
    }
    assert_eq!(events.take(), vec![CoreEvent::HistoryChanged; 2]);
    assert_eq!(listed(&s), vec![id]);
    let c = s.history().get(&id).unwrap();
    assert_eq!(
        (c.text.as_str(), c.source_app.as_deref(), c.copied_at_ms),
        ("Prices.png", Some("Finder"), T + 11_000)
    );
    assert_eq!((c.file_path, c.cache_path), (Some(p), None));
}

#[test]
fn image_data_that_is_not_the_file_just_copied_gets_its_own_entry() {
    // Case: after "a.png" is copied as a file, image data arrives that is (a) another picture of
    // the same size, (b) the file's old bytes after the file was edited (same size), (c) the
    // file's bytes after the file was deleted, (d) the file's bytes after something else was
    // copied in between.
    // Expected: a new entry holding its own bytes each time; nothing the user copied is lost.
    let old = [1u8; 300];
    for case in [
        "other picture",
        "file edited",
        "file deleted",
        "other copy between",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let p = write_file(dir.path(), "a.png", &old);
        let f = rec(&s, file(&p, T));
        let mut data = old;
        let mut want = vec![f];
        match case {
            "other picture" => data = [2u8; 300],
            "file edited" => std::fs::write(&p, [3u8; 300]).unwrap(),
            "file deleted" => std::fs::remove_file(&p).unwrap(),
            _ => want.insert(0, rec(&s, text("between", T + 1))),
        }
        let i = rec(&s, image(&data, T + 2));
        want.insert(0, i);
        assert_eq!(listed(&s), want, "{case}");
        let cached = s.history().get(&i).unwrap().cache_path.expect(case);
        assert_eq!(std::fs::read(cached).unwrap(), data, "{case}");
    }
}

#[test]
fn several_files_copied_together_absorb_the_last_one_coming_back() {
    // Case: a.png and b.png are copied together in Finder (one entry each, b last); the iPhone
    // takes the newest one, b, and it comes back as image data.
    // Expected: still two entries, b then a.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = rec(&s, file(&write_file(dir.path(), "a.png", &[1; 90]), T));
    let b = rec(&s, file(&write_file(dir.path(), "b.png", &[2; 90]), T));
    assert_eq!(s.history().record(image(&[2; 90], T + 5), &lax()), Ok(None));
    assert_eq!(listed(&s), vec![b, a]);
}

#[test]
fn a_pinned_latest_entry_still_absorbs_its_duplicate() {
    // Case: copy "A", pin it, copy "A" again.
    // Expected: still one entry, still pinned, with the new time.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = rec(&s, text("A", T));
    s.history().set_pinned(&id, true).unwrap();
    assert_eq!(s.history().record(text("A", T + 5), &lax()), Ok(None));
    let c = s.history().get(&id).unwrap();
    assert_eq!(
        (s.history().count().unwrap(), c.pinned, c.copied_at_ms),
        (1, true, T + 5)
    );
}

#[test]
fn copying_a_file_again_after_it_was_marked_missing_makes_it_available_again() {
    // Case: a file is copied; the app later finds it gone and marks the clip "source
    // missing"; the file is put back and the user copies it again (a consecutive duplicate).
    // Expected: still one entry, with the new time, and no longer marked missing (the apps
    // refuse to star or copy a clip that is marked missing, so the mark must not outlive a
    // fresh copy); starring it then imports the file.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(dir.path(), "notes.txt", b"file content");
    let id = rec(&s, file(&p, T));
    std::fs::remove_file(&p).unwrap();
    s.history().mark_source_missing(&id, true).unwrap();
    assert!(s.history().get(&id).unwrap().source_missing);

    std::fs::write(&p, b"file content").unwrap();
    assert_eq!(s.history().record(file(&p, T + 60_000), &lax()), Ok(None));
    let c = s.history().get(&id).unwrap();
    assert_eq!(s.history().count().unwrap(), 1);
    assert_eq!((c.copied_at_ms, c.source_missing), (T + 60_000, false));
    let saved = s.favorite_from_history(&id, None).unwrap();
    assert_eq!(
        s.favorite(&saved.favorite_id)
            .unwrap()
            .summary
            .filename
            .as_deref(),
        Some("notes.txt")
    );
}

#[test]
fn copying_an_image_again_after_its_cached_copy_expired_caches_it_again() {
    // Case: an image is copied; eight days later its cached copy has expired (metadata only);
    // the user copies the very same image again (a consecutive duplicate).
    // Expected: still one entry, with the new time, holding a cached copy of the bytes again
    // (CachedCopy{1000}, not marked missing), so it can be starred: the favorite gets the bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let policy = HistoryPolicy {
        retention_days: 30,
        max_entries: 100,
        cache_cap_bytes: 10_000,
        cache_max_age_ms: 7 * DAY,
    };
    let bytes = vec![7u8; 1000];
    let id = s
        .history()
        .record(image(&bytes, T), &policy)
        .unwrap()
        .unwrap();
    s.history().cleanup(&policy, T + 8 * DAY).unwrap();
    assert_eq!(s.history().get(&id).unwrap().stored_as, StoredAs::Expired);

    assert_eq!(
        s.history().record(image(&bytes, T + 8 * DAY + 1), &policy),
        Ok(None)
    );
    let c = s.history().get(&id).unwrap();
    assert_eq!(s.history().count().unwrap(), 1);
    assert_eq!(
        (c.copied_at_ms, c.stored_as, c.source_missing),
        (T + 8 * DAY + 1, StoredAs::CachedCopy { bytes: 1000 }, false)
    );
    assert_eq!(std::fs::read(c.cache_path.unwrap()).unwrap(), bytes);
    // The fresh copy starts a fresh 7-day life: a cleanup right away keeps it.
    s.history().cleanup(&policy, T + 8 * DAY + 2).unwrap();
    assert_eq!(
        s.history().get(&id).unwrap().stored_as,
        StoredAs::CachedCopy { bytes: 1000 }
    );
    let saved = s.favorite_from_history(&id, None).unwrap();
    assert_eq!(
        std::fs::read(s.favorite_file_path(&saved.favorite_id).unwrap().unwrap()).unwrap(),
        bytes
    );
}

#[test]
fn an_image_cached_again_on_a_repeated_copy_counts_against_the_cache_cap() {
    // Case: image X (1,000 bytes) is copied and cached (cap 1,500); image A (2,000 bytes) is
    // copied and is too big to cache; A is copied again right away with a cap of 2,500 (the
    // user raised the limit), so A gets cached now.
    // Expected: A is CachedCopy{2000}; the cache then holds 3,000 bytes > 2,500, so cleanup
    // drops the oldest cached copy: X becomes Expired; the cache holds exactly 2,000 bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let small = HistoryPolicy {
        retention_days: 0,
        max_entries: 100,
        cache_cap_bytes: 1_500,
        cache_max_age_ms: 7 * DAY,
    };
    let x = s
        .history()
        .record(image(&[1u8; 1000], T), &small)
        .unwrap()
        .unwrap();
    let a_bytes = vec![2u8; 2000];
    let a = s
        .history()
        .record(image(&a_bytes, T + 1), &small)
        .unwrap()
        .unwrap();
    assert_eq!(s.history().get(&a).unwrap().stored_as, StoredAs::Expired);
    let bigger = HistoryPolicy {
        cache_cap_bytes: 2_500,
        ..small
    };
    assert_eq!(
        s.history().record(image(&a_bytes, T + 2), &bigger),
        Ok(None)
    );
    assert_eq!(
        s.history().get(&a).unwrap().stored_as,
        StoredAs::CachedCopy { bytes: 2000 }
    );
    assert_eq!(s.history().get(&x).unwrap().stored_as, StoredAs::Expired);
    assert_eq!(s.history().cache_bytes(), 2000);
}

#[test]
fn a_repeated_image_that_is_too_big_to_cache_stays_one_uncached_entry() {
    // Case: cache cap 1,000 bytes; a 2,000-byte image is copied twice in a row.
    // Expected: one entry, not cached (Expired, marked missing) both times; nothing in the cache.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let policy = HistoryPolicy {
        cache_cap_bytes: 1_000,
        ..lax()
    };
    let id = s
        .history()
        .record(image(&[3; 2000], T), &policy)
        .unwrap()
        .unwrap();
    assert_eq!(
        s.history().record(image(&[3; 2000], T + 1), &policy),
        Ok(None)
    );
    let c = s.history().get(&id).unwrap();
    assert_eq!(s.history().count().unwrap(), 1);
    assert_eq!((c.stored_as, c.source_missing), (StoredAs::Expired, true));
    assert_eq!(count_files(&s.paths().history_cache), 0);
}

// ---------------------------------------------------------------------------------------
// Listing, search, paging
// ---------------------------------------------------------------------------------------

#[test]
fn list_is_pinned_first_then_newest_and_pages_without_gaps() {
    // Case: clips c0..c5 at T..T+5; c1 and c4 pinned.
    // Expected: full order [c4, c1, c5, c3, c2, c0]; pages of 4 are [c4,c1,c5,c3] and
    // [c2,c0]; limit 0 → empty; offset past the end → empty.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c: Vec<RecordId> = (0..6u64)
        .map(|i| rec(&s, text(&format!("clip {i}"), T + i)))
        .collect();
    s.history().set_pinned(&c[1], true).unwrap();
    s.history().set_pinned(&c[4], true).unwrap();
    assert_eq!(listed(&s), vec![c[4], c[1], c[5], c[3], c[2], c[0]]);
    let page = |offset, limit| -> Vec<RecordId> {
        s.history()
            .list("", offset, limit)
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect()
    };
    assert_eq!(page(0, 4), vec![c[4], c[1], c[5], c[3]]);
    assert_eq!(page(4, 4), vec![c[2], c[0]]);
    assert_eq!(page(0, 0), vec![]);
    assert_eq!(page(6, 10), vec![]);
    s.history().set_pinned(&c[4], false).unwrap();
    assert_eq!(listed(&s), vec![c[1], c[5], c[4], c[3], c[2], c[0]]);
}

#[test]
fn history_search_table() {
    // Case: clips "Hello World", "50% off_today", "销售报告 Q3", "back\\slash", a file
    // "Budget_2025.xlsx" and an image; searched with each query in the table.
    // Expected: the matching clip texts (newest first). Matching is by substring, ignores
    // ASCII case, treats % _ \ literally, trims the query, covers file names, and a
    // non-empty query never matches an image (it has no text).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    rec(&s, text("Hello World", T));
    rec(&s, text("50% off_today", T + 1));
    rec(&s, text("销售报告 Q3", T + 2));
    rec(&s, text("back\\slash", T + 3));
    rec(&s, file(&dir.path().join("Budget_2025.xlsx"), T + 4));
    rec(&s, image(&[1; 10], T + 5));
    let rows: [(&str, &[&str]); 16] = [
        ("hello", &["Hello World"]),
        ("WORLD", &["Hello World"]),
        ("lo wo", &["Hello World"]),
        ("  hello  ", &["Hello World"]),
        ("%", &["50% off_today"]),
        ("_", &["Budget_2025.xlsx", "50% off_today"]),
        ("f_t", &["50% off_today"]),
        ("fXt", &[]),
        ("\\", &["back\\slash"]),
        ("销售", &["销售报告 Q3"]),
        ("报", &["销售报告 Q3"]),
        ("budget", &["Budget_2025.xlsx"]),
        (".xlsx", &["Budget_2025.xlsx"]),
        ("image", &[]),
        ("png", &[]),
        ("nomatch", &[]),
    ];
    for (q, want) in rows {
        assert_eq!(texts(&s, q), want.to_vec(), "query {q:?}");
    }
    // An empty or blank query lists everything, the image included.
    assert_eq!(texts(&s, "").len(), 6);
    assert_eq!(texts(&s, "   ").len(), 6);
}

#[test]
fn history_search_ignores_nul_characters_and_huge_offsets_stay_past_the_end() {
    // Case: clips "hello world" and "other"; searches "hel\0lo", "zz\0z" and "\0"; then a
    // list with offset usize::MAX, and one with limit usize::MAX.
    // Expected: NULs are ignored: "hel\0lo" finds "hello world", "zz\0z" nothing, "\0" lists
    // both. Offset usize::MAX → nothing (not the first page); limit usize::MAX → both.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    rec(&s, text("hello world", T));
    rec(&s, text("other", T + 1));
    assert_eq!(texts(&s, "hel\0lo"), vec!["hello world"]);
    assert_eq!(texts(&s, "zz\0z"), Vec::<String>::new());
    assert_eq!(texts(&s, "\0"), vec!["other", "hello world"]);
    assert_eq!(s.history().list("", usize::MAX, 10).unwrap().len(), 0);
    assert_eq!(s.history().list("", 0, usize::MAX).unwrap().len(), 2);
    assert_eq!(s.history().list("", 1, usize::MAX).unwrap().len(), 1);
}

#[test]
fn search_combined_with_paging() {
    // Case: 10 clips "match 0".."match 9" interleaved with 10 "other N"; search "match",
    // offset 3, limit 4.
    // Expected: "match 6", "match 5", "match 4", "match 3" (newest first, the first three skipped).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for i in 0..10u64 {
        rec(&s, text(&format!("match {i}"), T + 2 * i));
        rec(&s, text(&format!("other {i}"), T + 2 * i + 1));
    }
    let got: Vec<String> = s
        .history()
        .list("match", 3, 4)
        .unwrap()
        .into_iter()
        .map(|c| c.text)
        .collect();
    assert_eq!(got, vec!["match 6", "match 5", "match 4", "match 3"]);
}

// ---------------------------------------------------------------------------------------
// get / pin / missing / remove / clear
// ---------------------------------------------------------------------------------------

#[test]
fn unknown_clip_ids() {
    // Case: an id that is not in history, passed to get, set_pinned, remove and
    // favorite_from_history.
    // Expected: get, set_pinned and favorite_from_history → NotFound("clip <id>");
    // remove → Ok(0).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = RecordId::new();
    let nf = CoreError::NotFound(format!("clip {id}"));
    assert_eq!(s.history().get(&id).map(|_| ()), Err(nf.clone()));
    assert_eq!(s.history().set_pinned(&id, true), Err(nf.clone()));
    assert_eq!(s.favorite_from_history(&id, None).map(|_| ()), Err(nf));
    assert_eq!(s.history().remove(&[id]), Ok(0));
}

#[test]
fn mark_source_missing_sets_and_clears() {
    // Case: mark a file clip missing, then clear the mark.
    // Expected: source_missing true, then false; each call emits one HistoryChanged.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let id = rec(&s, file(&dir.path().join("f.pdf"), T));
    events.take();
    s.history().mark_source_missing(&id, true).unwrap();
    assert!(s.history().get(&id).unwrap().source_missing);
    s.history().mark_source_missing(&id, false).unwrap();
    assert!(!s.history().get(&id).unwrap().source_missing);
    assert_eq!(events.take(), vec![CoreEvent::HistoryChanged; 2]);
}

#[test]
fn remove_deletes_the_named_clips_and_their_cached_files() {
    // Case: text A, image B (cached 500 bytes), text C; remove([A, B, unknown]).
    // Expected: returns 2; only C is left; the cache directory is empty.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = rec(&s, text("A", T));
    let b = rec(&s, image(&[1; 500], T + 1));
    let c = rec(&s, text("C", T + 2));
    assert_eq!(s.history().cache_bytes(), 500);
    assert_eq!(s.history().remove(&[a, b, RecordId::new()]), Ok(2));
    assert_eq!(listed(&s), vec![c]);
    assert_eq!(s.history().cache_bytes(), 0);
    assert_eq!(count_files(&s.paths().history_cache), 0);
}

#[test]
fn clear_removes_everything_except_pinned_clips() {
    // Case: 4 clips, 1 pinned text and 1 pinned image (cached), 1 unpinned image (cached).
    // clear(), then clear() again.
    // Expected: first returns 2 (the unpinned ones), second returns 0; the pinned clips
    // remain with the pinned image's cached copy; the unpinned image's cache file is gone.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p1 = rec(&s, text("pinned text", T));
    let p2 = rec(&s, image(&[1; 100], T + 1));
    rec(&s, text("plain", T + 2));
    rec(&s, image(&[2; 300], T + 3));
    s.history().set_pinned(&p1, true).unwrap();
    s.history().set_pinned(&p2, true).unwrap();
    assert_eq!(s.history().clear(), Ok(2));
    assert_eq!(s.history().clear(), Ok(0));
    assert_eq!(listed(&s), vec![p2, p1]);
    assert_eq!(s.history().cache_bytes(), 100);
    assert_eq!(
        s.history().get(&p2).unwrap().stored_as,
        StoredAs::CachedCopy { bytes: 100 }
    );
}

#[test]
fn clear_on_empty_history_returns_zero() {
    // Case: clear() with no clips at all.
    // Expected: Ok(0).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert_eq!(s.history().clear(), Ok(0));
    assert_eq!(s.history().count().unwrap(), 0);
}

// ---------------------------------------------------------------------------------------
// Cleanup: retention, entry limit, cache age, cache cap, orphans
// ---------------------------------------------------------------------------------------

#[test]
fn retention_boundary_is_exactly_n_days() {
    // Case: retention 30 days, now = T. Clips copied at T-30d-1ms, exactly T-30d, T-30d+1ms,
    // and a pinned clip from T-100d.
    // Expected: only the clip older than 30 days by 1 ms is removed (clips_removed = 1);
    // the one at exactly 30 days, the newer one and the pinned one stay.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let too_old = rec(&s, text("too old", T - 30 * DAY - 1));
    let edge = rec(&s, text("edge", T - 30 * DAY));
    let fresh = rec(&s, text("fresh", T - 30 * DAY + 1));
    let pinned = rec(&s, text("pinned", T - 100 * DAY));
    s.history().set_pinned(&pinned, true).unwrap();
    let policy = HistoryPolicy {
        retention_days: 30,
        ..lax()
    };
    let rep = s.history().cleanup(&policy, T).unwrap();
    assert_eq!(
        rep,
        CleanupReport {
            clips_removed: 1,
            cache_files_removed: 0,
            cache_bytes_freed: 0
        }
    );
    assert!(s.history().get(&too_old).is_err());
    let mut left = listed(&s);
    left.sort();
    let mut want = vec![edge, fresh, pinned];
    want.sort();
    assert_eq!(left, want);
}

#[test]
fn retention_table_for_each_setting() {
    // Case: clips aged 1, 8, 31, 91 and 400 days; cleanup with retention 7, 30, 90 and 0 days.
    // Expected: clips left = 1 (7 days), 2 (30), 3 (90), all 5 (0 = keep forever).
    for (days, left) in [(7u32, 1u64), (30, 2), (90, 3), (0, 5)] {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        for age in [1u64, 8, 31, 91, 400] {
            rec(&s, text(&format!("age {age}"), T - age * DAY));
        }
        let policy = HistoryPolicy {
            retention_days: days,
            ..lax()
        };
        s.history().cleanup(&policy, T).unwrap();
        assert_eq!(s.history().count().unwrap(), left, "retention {days}");
    }
}

#[test]
fn entry_limit_evicts_the_oldest_unpinned_clips_first() {
    // Case: 8 clips c0..c7 (oldest first), c0 and c2 pinned, limit 5.
    // Expected: 3 clips are removed, exactly the three oldest unpinned ones (c1, c3, c4);
    // c0 and c2 (pinned) and c5, c6, c7 remain.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c: Vec<RecordId> = (0..8u64)
        .map(|i| rec(&s, text(&format!("c{i}"), T + i)))
        .collect();
    s.history().set_pinned(&c[0], true).unwrap();
    s.history().set_pinned(&c[2], true).unwrap();
    let policy = HistoryPolicy {
        max_entries: 5,
        ..lax()
    };
    let rep = s.history().cleanup(&policy, T + 100).unwrap();
    assert_eq!(rep.clips_removed, 3);
    assert_eq!(listed(&s), vec![c[2], c[0], c[7], c[6], c[5]]);
}

#[test]
fn entry_limit_boundaries() {
    // Case: 5 unpinned clips; cleanup with limit 6, 5, 4, 1.
    // Expected: clips left = 5, 5, 4, 1 (nothing is removed at or under the limit); the
    // survivor at limit 1 is the newest.
    for (limit, left) in [(6usize, 5u64), (5, 5), (4, 4), (1, 1)] {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let c: Vec<RecordId> = (0..5u64)
            .map(|i| rec(&s, text(&format!("c{i}"), T + i)))
            .collect();
        let policy = HistoryPolicy {
            max_entries: limit,
            ..lax()
        };
        s.history().cleanup(&policy, T + 100).unwrap();
        assert_eq!(s.history().count().unwrap(), left, "limit {limit}");
        assert_eq!(listed(&s)[0], c[4], "limit {limit}: newest survives");
    }
}

#[test]
fn pinned_clips_are_never_evicted_by_the_entry_limit() {
    // Case: 4 pinned clips and a limit of 2.
    // Expected: nothing is removed (the limit only removes unpinned clips).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for i in 0..4u64 {
        let id = rec(&s, text(&format!("p{i}"), T + i));
        s.history().set_pinned(&id, true).unwrap();
    }
    let policy = HistoryPolicy {
        max_entries: 2,
        ..lax()
    };
    assert_eq!(
        s.history().cleanup(&policy, T + 100).unwrap().clips_removed,
        0
    );
    assert_eq!(s.history().count().unwrap(), 4);
}

#[test]
fn recording_applies_the_entry_limit_immediately() {
    // Case: limit 3; clips c0..c5 recorded one after another with that policy.
    // Expected: after every record at most 3 clips exist; at the end exactly c5, c4, c3.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let policy = HistoryPolicy {
        max_entries: 3,
        ..lax()
    };
    let mut ids = Vec::new();
    for i in 0..6u64 {
        ids.push(
            s.history()
                .record(text(&format!("c{i}"), T + i), &policy)
                .unwrap()
                .unwrap(),
        );
        assert!(s.history().count().unwrap() <= 3, "after clip {i}");
    }
    assert_eq!(listed(&s), vec![ids[5], ids[4], ids[3]]);
}

#[test]
fn cached_copies_expire_by_age_at_the_exact_boundary() {
    // Case: cache max age 7 days, now = T. Images cached at T-7d-1ms, exactly T-7d, and T-1d.
    // Expected: only the first loses its cached copy (file removed, 100 bytes freed,
    // stored_as Expired, metadata kept, 3 clips still listed).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let old = rec(&s, image(&[1; 100], T - 7 * DAY - 1));
    let edge = rec(&s, image(&[2; 200], T - 7 * DAY));
    let fresh = rec(&s, image(&[3; 300], T - DAY));
    let policy = HistoryPolicy {
        cache_max_age_ms: 7 * DAY,
        ..lax()
    };
    let rep = s.history().cleanup(&policy, T).unwrap();
    assert_eq!(
        rep,
        CleanupReport {
            clips_removed: 0,
            cache_files_removed: 1,
            cache_bytes_freed: 100
        }
    );
    let o = s.history().get(&old).unwrap();
    assert_eq!(
        (o.stored_as, o.cache_path, o.byte_size, o.kind),
        (StoredAs::Expired, None, Some(100), FavoriteKind::Image)
    );
    assert_eq!(
        s.history().get(&edge).unwrap().stored_as,
        StoredAs::CachedCopy { bytes: 200 }
    );
    assert_eq!(
        s.history().get(&fresh).unwrap().stored_as,
        StoredAs::CachedCopy { bytes: 300 }
    );
    assert_eq!(s.history().count().unwrap(), 3);
    assert_eq!(s.history().cache_bytes(), 500);
}

#[test]
fn cache_cap_evicts_oldest_cached_copies_until_under_the_cap() {
    // Case: images of 400 bytes cached at T, T+1, T+2, T+3 (1,600 bytes in total); cleanup
    // with a cap of 1,000 bytes; then with a cap of exactly 800; then 799.
    // Expected: cap 1,000 → the two oldest lose their copies (800 left); cap 800 → nothing
    // more (at the cap is allowed); cap 799 → one more (400 left). Clips are never removed.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c: Vec<RecordId> = (0..4u64)
        .map(|i| rec(&s, image(&[i as u8 + 1; 400], T + i)))
        .collect();
    let cap = |bytes| HistoryPolicy {
        cache_cap_bytes: bytes,
        ..lax()
    };
    let stored = |s: &Store| -> Vec<bool> {
        c.iter()
            .map(|id| {
                matches!(
                    s.history().get(id).unwrap().stored_as,
                    StoredAs::CachedCopy { .. }
                )
            })
            .collect()
    };
    let rep = s.history().cleanup(&cap(1_000), T + 10).unwrap();
    assert_eq!(
        rep,
        CleanupReport {
            clips_removed: 0,
            cache_files_removed: 2,
            cache_bytes_freed: 800
        }
    );
    assert_eq!(stored(&s), vec![false, false, true, true]);
    assert_eq!(
        s.history().cleanup(&cap(800), T + 10).unwrap(),
        CleanupReport::default()
    );
    assert_eq!(stored(&s), vec![false, false, true, true]);
    let rep = s.history().cleanup(&cap(799), T + 10).unwrap();
    assert_eq!((rep.cache_files_removed, rep.cache_bytes_freed), (1, 400));
    assert_eq!(stored(&s), vec![false, false, false, true]);
    assert_eq!(s.history().count().unwrap(), 4);
    assert_eq!(s.history().cache_bytes(), 400);
}

#[test]
fn cleanup_removes_orphaned_cache_files() {
    // Case: a stray 77-byte file in history-cache/ that no clip refers to (a crash between
    // writing the file and inserting the row), next to one real cached image.
    // Expected: cleanup removes exactly the stray file (1 file, 77 bytes) and keeps the real one.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let real = rec(&s, image(&[1; 100], T));
    std::fs::write(s.paths().history_cache.join("stray.png"), [0u8; 77]).unwrap();
    let rep = s.history().cleanup(&lax(), T).unwrap();
    assert_eq!(
        rep,
        CleanupReport {
            clips_removed: 0,
            cache_files_removed: 1,
            cache_bytes_freed: 77
        }
    );
    assert_eq!(count_files(&s.paths().history_cache), 1);
    assert!(s
        .history()
        .get(&real)
        .unwrap()
        .cache_path
        .unwrap()
        .is_file());
}

#[test]
fn cleanup_with_nothing_to_do_reports_zero_and_emits_nothing() {
    // Case: three fresh clips and a policy none of them violates.
    // Expected: an all-zero report and no HistoryChanged event.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    for i in 0..3u64 {
        rec(&s, text(&format!("c{i}"), T + i));
    }
    events.take();
    assert_eq!(
        s.history()
            .cleanup(&HistoryPolicy::default(), T + 10)
            .unwrap(),
        CleanupReport::default()
    );
    assert_eq!(events.take(), vec![]);
}

#[test]
fn removing_a_clip_by_retention_also_removes_its_cached_copy() {
    // Case: a 250-byte image clip older than the retention period.
    // Expected: the clip is removed and so is its cache file (report: 1 clip, 1 file, 250 bytes).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    rec(&s, image(&[1; 250], T - 40 * DAY));
    let policy = HistoryPolicy {
        retention_days: 30,
        ..lax()
    };
    assert_eq!(
        s.history().cleanup(&policy, T).unwrap(),
        CleanupReport {
            clips_removed: 1,
            cache_files_removed: 1,
            cache_bytes_freed: 250
        }
    );
    assert_eq!(count_files(&s.paths().history_cache), 0);
}

// ---------------------------------------------------------------------------------------
// Settings → policy, record_clip
// ---------------------------------------------------------------------------------------

#[test]
fn history_policy_follows_settings() {
    // Case: default settings; then retention 7 days and cache limit 200 MB; then the raw
    // settings history.max_entries = 50 and history.cache_max_age_days = 2.
    // Expected: defaults (30 days, 10,000 entries, 500 MiB, 7 days); then (7, 10,000,
    // 200 MiB, 7 days); then (7, 50, 200 MiB, 2 days).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert_eq!(s.history_policy().unwrap(), HistoryPolicy::default());
    let mut st = s.settings().unwrap();
    st.history_retention_days = 7;
    st.history_cache_limit_mb = 200;
    s.update_settings(&st).unwrap();
    assert_eq!(
        s.history_policy().unwrap(),
        HistoryPolicy {
            retention_days: 7,
            max_entries: 10_000,
            cache_cap_bytes: 200 * 1024 * 1024,
            cache_max_age_ms: 7 * DAY,
        }
    );
    s.set_setting("history.max_entries", &serde_json::json!(50))
        .unwrap();
    s.set_setting("history.cache_max_age_days", &serde_json::json!(2))
        .unwrap();
    assert_eq!(
        s.history_policy().unwrap(),
        HistoryPolicy {
            retention_days: 7,
            max_entries: 50,
            cache_cap_bytes: 200 * 1024 * 1024,
            cache_max_age_ms: 2 * DAY,
        }
    );
}

#[test]
fn record_clip_respects_the_switch_and_the_excluded_apps() {
    // Case: (1) history off; (2) history on, source app in the exclusion list; (3) another
    // app; (4) no source app; (5) an app whose id merely starts with an excluded id.
    // Expected: (1) and (2) record nothing and return None; (3), (4), (5) are recorded.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let clip = |text: &str, app: Option<&str>| NewClip {
        content: ClipContent::Text(text.into()),
        source_app: app.map(str::to_string),
        copied_at_ms: None,
    };
    let mut st = s.settings().unwrap();
    st.history_enabled = false;
    s.update_settings(&st).unwrap();
    assert_eq!(
        s.record_clip(clip("off", Some("com.apple.Notes"))),
        Ok(None)
    );
    assert_eq!(s.history().count().unwrap(), 0);

    st.history_enabled = true;
    st.excluded_apps = vec!["com.1password.1password".into(), "com.bank.app".into()];
    s.update_settings(&st).unwrap();
    assert_eq!(
        s.record_clip(clip("secret", Some("com.bank.app"))),
        Ok(None)
    );
    assert_eq!(s.history().count().unwrap(), 0);
    assert!(s
        .record_clip(clip("a", Some("com.apple.Notes")))
        .unwrap()
        .is_some());
    assert!(s.record_clip(clip("b", None)).unwrap().is_some());
    assert!(s
        .record_clip(clip("c", Some("com.bank.app.helper")))
        .unwrap()
        .is_some());
    assert_eq!(s.history().count().unwrap(), 3);
}

#[test]
fn record_clip_uses_the_entry_limit_from_settings() {
    // Case: history.max_entries = 2; three different clips recorded through record_clip.
    // Expected: 2 clips remain, the two newest.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.set_setting("history.max_entries", &serde_json::json!(2))
        .unwrap();
    let now = lp_model::wall_ms();
    for i in 0..3u64 {
        s.record_clip(text(&format!("c{i}"), now + i))
            .unwrap()
            .unwrap();
    }
    assert_eq!(texts(&s, ""), vec!["c2", "c1"]);
}

#[test]
fn history_survives_a_restart() {
    // Case: a pinned text clip and a cached image clip; the store is closed and reopened.
    // Expected: both clips read back identical (same ids, fields, cached bytes).
    let dir = tempfile::tempdir().unwrap();
    let (a, b, before);
    {
        let s = open(dir.path());
        a = rec(&s, text("keep me", T));
        b = rec(&s, image(&[9; 64], T + 1));
        s.history().set_pinned(&a, true).unwrap();
        before = s.history().list("", 0, 10).unwrap();
    }
    let s = open(dir.path());
    assert_eq!(s.history().list("", 0, 10).unwrap(), before);
    assert_eq!(listed(&s), vec![a, b]);
    assert_eq!(
        std::fs::read(s.history().get(&b).unwrap().cache_path.unwrap()).unwrap(),
        vec![9u8; 64]
    );
}

// ---------------------------------------------------------------------------------------
// Saving a clip as a favorite
// ---------------------------------------------------------------------------------------

#[test]
fn text_kinds_become_favorites_of_the_same_kind() {
    // Case: a Text, a Link and a Code clip are starred.
    // Expected: favorites of kind Text / Link / Code with the clip text as body, in
    // Unsorted, no "already saved" hint; each clip remembers its favorite.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rows = [
        (
            ClipContent::Text("Buy milk\nand bread".into()),
            FavoriteKind::Text,
            "Buy milk",
        ),
        (
            ClipContent::Link("https://example.com".into()),
            FavoriteKind::Link,
            "https://example.com",
        ),
        (
            ClipContent::Code("fn main() {}".into()),
            FavoriteKind::Code,
            "fn main() {}",
        ),
    ];
    for (i, (content, kind, title)) in rows.into_iter().enumerate() {
        let body = match &content {
            ClipContent::Text(t) | ClipContent::Link(t) | ClipContent::Code(t) => t.clone(),
            _ => unreachable!(),
        };
        let clip = rec(&s, at(content, T + i as u64));
        let r = s.favorite_from_history(&clip, None).unwrap();
        assert_eq!(r.already_in, None, "{kind:?}");
        let d = s.favorite(&r.favorite_id).unwrap();
        assert_eq!(
            (
                d.summary.kind,
                d.summary.title.as_str(),
                d.body,
                d.summary.collection
            ),
            (kind, title, Some(body), None),
            "{kind:?}"
        );
        assert_eq!(
            s.history().get(&clip).unwrap().favorited_as,
            Some(r.favorite_id),
            "{kind:?}"
        );
    }
    assert_eq!(s.library_counts().unwrap().all, 3);
}

#[test]
fn starring_twice_returns_the_same_favorite_until_it_is_deleted() {
    // Case: star a clip twice; delete the favorite; star again; purge and drop that second
    // favorite; star again.
    // Expected: 2nd star returns the same id (1 favorite); after the delete a new favorite
    // is created and the clip points at it; after purge+drop a third one is created.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let clip = rec(&s, text("note", T));
    let f1 = s.favorite_from_history(&clip, None).unwrap().favorite_id;
    assert_eq!(
        s.favorite_from_history(&clip, None).unwrap().favorite_id,
        f1
    );
    assert_eq!(s.library_counts().unwrap().all, 1);

    s.delete(&[f1]).unwrap();
    let f2 = s.favorite_from_history(&clip, None).unwrap().favorite_id;
    assert_ne!(f2, f1);
    assert_eq!(s.history().get(&clip).unwrap().favorited_as, Some(f2));
    assert_eq!(s.library_counts().unwrap().all, 1);

    s.delete(&[f2]).unwrap();
    s.purge(&[f2]).unwrap();
    s.drop_tombstones(&[f2]).unwrap();
    let f3 = s.favorite_from_history(&clip, None).unwrap().favorite_id;
    assert!(f3 != f1 && f3 != f2);
    assert_eq!(s.history().get(&clip).unwrap().favorited_as, Some(f3));
}

#[test]
fn a_cached_image_becomes_an_image_favorite_named_after_its_copy_time() {
    // Case: a PNG image clip copied at 2025-11-25 14:03:22 UTC is starred; then a JPEG one.
    // Expected: favorites of kind Image, file name and title "Image 2025-11-25 14.03.22.png"
    // (".jpg" for the JPEG, one second later), MIME as copied, the bytes stored in assets/.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let png = rec(&s, image(&[5; 2048], T));
    let r = s.favorite_from_history(&png, None).unwrap();
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(
        (
            d.summary.kind,
            d.summary.title.as_str(),
            d.summary.filename.as_deref(),
            d.summary.mime.as_deref(),
            d.summary.byte_size
        ),
        (
            FavoriteKind::Image,
            "Image 2025-11-25 14.03.22.png",
            Some("Image 2025-11-25 14.03.22.png"),
            Some("image/png"),
            Some(2048)
        )
    );
    assert_eq!(
        std::fs::read(d.file_path.unwrap()).unwrap(),
        vec![5u8; 2048]
    );

    let jpg = rec(
        &s,
        at(
            ClipContent::Image {
                bytes: vec![6; 10],
                mime: "image/jpeg".into(),
            },
            T + 1000,
        ),
    );
    let r = s.favorite_from_history(&jpg, None).unwrap();
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(
        (
            d.summary.filename.as_deref(),
            d.summary.mime.as_deref(),
            d.summary.kind
        ),
        (
            Some("Image 2025-11-25 14.03.23.jpg"),
            Some("image/jpeg"),
            FavoriteKind::Image
        )
    );
}

#[test]
fn an_image_of_an_unlisted_type_is_still_saved_as_an_image() {
    // Case: an image clip with MIME image/heif (no known extension → ".bin" cache file) is starred.
    // Expected: the favorite's kind is Image and its MIME image/heif, although the generated
    // file name ends in ".bin".
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let clip = rec(
        &s,
        at(
            ClipContent::Image {
                bytes: vec![1; 10],
                mime: "image/heif".into(),
            },
            T,
        ),
    );
    let r = s.favorite_from_history(&clip, None).unwrap();
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(
        (
            d.summary.kind,
            d.summary.mime.as_deref(),
            d.summary.filename.as_deref()
        ),
        (
            FavoriteKind::Image,
            Some("image/heif"),
            Some("Image 2025-11-25 14.03.22.bin")
        )
    );
}

#[test]
fn an_expired_image_cannot_be_starred_and_is_marked() {
    // Case: an image clip whose cached copy expired is starred (no path supplied).
    // Expected: Err(SourceMissing); no favorite and no asset is created; the clip is marked
    // source_missing and stays un-favorited.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let clip = rec(&s, image(&[5; 100], T));
    let policy = HistoryPolicy {
        cache_max_age_ms: DAY,
        ..lax()
    };
    s.history().cleanup(&policy, T + 2 * DAY).unwrap();
    assert_eq!(
        s.favorite_from_history(&clip, None),
        Err(CoreError::SourceMissing)
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(count_files(&s.paths().assets), 0);
    let c = s.history().get(&clip).unwrap();
    assert_eq!((c.source_missing, c.favorited_as), (true, None));
}

#[test]
fn a_file_clip_is_imported_from_its_recorded_path_under_its_recorded_name() {
    // Case: a file clip for "notes.txt" (12 bytes) is starred, once from the recorded path
    // and (second clip) with a resolved path whose file has a different name.
    // Expected: both favorites are named "notes.txt" (the name recorded at copy time), kind
    // File, MIME text/plain, 12 bytes; the second reports "already saved" pointing at the
    // first; the bytes are stored once.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "notes.txt", b"file content");
    let clip = rec(&s, file(&p, T));
    let r1 = s.favorite_from_history(&clip, None).unwrap();
    assert_eq!(r1.already_in, None);
    let d = s.favorite(&r1.favorite_id).unwrap();
    assert_eq!(
        (
            d.summary.kind,
            d.summary.title.as_str(),
            d.summary.filename.as_deref(),
            d.summary.mime.as_deref(),
            d.summary.byte_size
        ),
        (
            FavoriteKind::File,
            "notes.txt",
            Some("notes.txt"),
            Some("text/plain"),
            Some(12)
        )
    );

    let moved = write_file(src.path(), "renamed-copy.bin", b"file content");
    rec(&s, text("something in between", T + 1));
    let clip2 = rec(&s, file(&p, T + 2));
    std::fs::remove_file(&p).unwrap();
    let r2 = s.favorite_from_history(&clip2, Some(moved)).unwrap();
    assert_eq!(
        s.favorite(&r2.favorite_id)
            .unwrap()
            .summary
            .filename
            .as_deref(),
        Some("notes.txt")
    );
    let hint = r2.already_in.unwrap();
    assert_eq!(
        (hint.favorite_id, hint.collection, hint.collection_name),
        (r1.favorite_id, None, None)
    );
    assert_eq!(count_files(&s.paths().assets), 1);
}

#[test]
fn a_file_reference_that_disappeared_fails_cleanly_and_works_once_it_is_back() {
    // Case: a file clip; the file is deleted; star (fails); the file is restored; star again.
    // Expected: first star → Err(SourceMissing), no favorite, nothing in assets/ or
    // import-tmp/, clip marked missing. Second star → the favorite is created with the
    // file's bytes and the clip is no longer marked missing.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "movie.mov", b"video bytes");
    let clip = rec(&s, file(&p, T));
    std::fs::remove_file(&p).unwrap();
    assert_eq!(
        s.favorite_from_history(&clip, None),
        Err(CoreError::SourceMissing)
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(count_files(&s.paths().assets), 0);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
    assert!(s.history().get(&clip).unwrap().source_missing);

    std::fs::write(&p, b"video bytes").unwrap();
    let r = s.favorite_from_history(&clip, None).unwrap();
    assert_eq!(
        std::fs::read(s.favorite_file_path(&r.favorite_id).unwrap().unwrap()).unwrap(),
        b"video bytes"
    );
    let c = s.history().get(&clip).unwrap();
    assert_eq!(
        (c.favorited_as, c.source_missing),
        (Some(r.favorite_id), false)
    );
}

#[test]
fn a_resolved_path_that_is_not_a_file_is_source_missing() {
    // Case: star a file clip with a resolved path that is a directory, and one that does not
    // exist, while the recorded path is still fine.
    // Expected: Err(SourceMissing) both times (the resolved path is authoritative); nothing created.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "a.txt", b"x");
    let clip = rec(&s, file(&p, T));
    for bad in [src.path().to_path_buf(), src.path().join("nope")] {
        assert_eq!(
            s.favorite_from_history(&clip, Some(bad.clone())),
            Err(CoreError::SourceMissing),
            "{bad:?}"
        );
    }
    assert_eq!(s.library_counts().unwrap().all, 0);
}

#[test]
fn a_name_only_clip_needs_a_picked_file() {
    // Case: a name-only clip "plan.pdf" is starred without a path, then with the picked file.
    // Expected: without → Err(SourceMissing), nothing created. With the picked file → a File
    // favorite named "plan.pdf" holding the picked file's bytes.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let picked = write_file(src.path(), "plan.pdf", b"%PDF-1.7 plan");
    let clip = rec(
        &s,
        at(
            ClipContent::File {
                path: PathBuf::from("/somewhere/else/plan.pdf"),
                bookmark: None,
                name_only: true,
                byte_size: None,
            },
            T,
        ),
    );
    assert_eq!(
        s.favorite_from_history(&clip, None),
        Err(CoreError::SourceMissing)
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
    let r = s.favorite_from_history(&clip, Some(picked)).unwrap();
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(
        (d.summary.filename.as_deref(), d.summary.mime.as_deref()),
        (Some("plan.pdf"), Some("application/pdf"))
    );
    assert_eq!(
        std::fs::read(d.file_path.unwrap()).unwrap(),
        b"%PDF-1.7 plan"
    );
}

#[test]
fn starring_when_the_disk_is_full_creates_nothing_and_does_not_mark_the_clip() {
    // Case: free space is 10 bytes; a 5,000-byte file clip is starred.
    // Expected: Err(NoSpace{needed: 5500}) (size + 10 %); no favorite; the clip is not
    // marked missing (the file is there) and can be starred once space is available.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "big.bin", &[1u8; 5000]);
    let clip = rec(&s, file(&p, T));
    s.set_free_space_override(Some(10));
    assert_eq!(
        s.favorite_from_history(&clip, None),
        Err(CoreError::NoSpace { needed: 5500 })
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
    let c = s.history().get(&clip).unwrap();
    assert_eq!((c.source_missing, c.favorited_as), (false, None));
    s.set_free_space_override(None);
    assert!(s.favorite_from_history(&clip, None).is_ok());
}

#[test]
fn history_operations_never_write_to_the_library() {
    // Case: record, pin, mark missing, remove, cleanup and clear on history, with one
    // favorite in the library (TC04, TC09).
    // Expected: the library's change sequence and favorite are unchanged, and no
    // LibraryChanged event was emitted.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let fav = s
        .create_text(FavoriteKind::Text, None, "keep", None)
        .unwrap();
    let before = s.favorite_record(&fav).unwrap();
    let n = seq(&s);
    events.take();
    let a = rec(&s, text("a", T));
    let b = rec(&s, image(&[1; 10], T + 1));
    s.history().set_pinned(&a, true).unwrap();
    s.history().mark_source_missing(&b, true).unwrap();
    s.history().remove(&[b]).unwrap();
    s.history()
        .cleanup(&HistoryPolicy::default(), T + 400 * DAY)
        .unwrap();
    s.history().clear().unwrap();
    assert_eq!(seq(&s), n);
    assert_eq!(s.favorite_record(&fav).unwrap(), before);
    assert!(!events.take().contains(&CoreEvent::LibraryChanged));
}

// Case: three different texts recorded with the same copy time (the same millisecond), in the
// order "first", "second", "third".
// Expected: History lists them newest first, exactly [third, second, first], like clips copied
// in different milliseconds (the "latest clip" check already broke such ties by insertion
// order). Before the fix the list was ordered by copy time only, so they came oldest first.
#[test]
fn clips_copied_in_the_same_millisecond_are_listed_newest_first() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let first = rec(&s, text("first", 5_000));
    let second = rec(&s, text("second", 5_000));
    let third = rec(&s, text("third", 5_000));
    assert_eq!(listed(&s), vec![third, second, first]);
}
