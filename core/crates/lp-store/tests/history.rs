mod common;

use common::*;
use lp_model::{CoreError, FavoriteKind, SyncStore};
use lp_store::{ClipContent, HistoryPolicy, NewClip, StoredAs};

const DAY: u64 = 24 * 3600 * 1000;

fn clip(c: ClipContent, at: u64) -> NewClip {
    NewClip {
        content: c,
        source_app: Some("com.apple.Safari".into()),
        copied_at_ms: Some(at),
    }
}

// Case: record a text twice in a row, a link, the text again, a file reference and a name-only file; pin and search.
// Expected: the repeat returns None, count stays 1 and copied_at updates; the later repeat is a new id;
// HistoryChanged fires; list order is [c, b, a], newest stored as Text{11}; pinned a lists first;
// "example" finds 1; the .mov is Video, 5000 bytes, Reference, cache 0 bytes; name-only is NameOnly with
// no path/size; library seq and count stay 0.
#[test]
fn record_dedupe_list_pin_search() {
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", lp_store::Profile::Desktop);
    let now = lp_model::wall_ms();
    let a = s
        .record_clip(clip(ClipContent::Text("hello world".into()), now - 1000))
        .unwrap()
        .unwrap();
    // Consecutive duplicate: time updated, no new entry.
    assert!(s
        .record_clip(clip(ClipContent::Text("hello world".into()), now))
        .unwrap()
        .is_none());
    assert_eq!(s.history().count().unwrap(), 1);
    assert_eq!(s.history().get(&a).unwrap().copied_at_ms, now);
    let b = s
        .record_clip(clip(
            ClipContent::Link("https://example.com".into()),
            now + 1,
        ))
        .unwrap()
        .unwrap();
    // Not consecutive any more → new entry.
    let c = s
        .record_clip(clip(ClipContent::Text("hello world".into()), now + 2))
        .unwrap()
        .unwrap();
    assert_ne!(a, c);
    assert!(events.take().contains(&lp_model::CoreEvent::HistoryChanged));

    let list = s.history().list("", 0, 100).unwrap();
    assert_eq!(list.iter().map(|c| c.id).collect::<Vec<_>>(), vec![c, b, a]);
    assert_eq!(list[0].stored_as, StoredAs::Text { bytes: 11 });
    s.history().set_pinned(&a, true).unwrap();
    assert_eq!(s.history().list("", 0, 100).unwrap()[0].id, a);
    assert_eq!(s.history().list("example", 0, 100).unwrap().len(), 1);

    // File reference: 0 bytes copied (TC01).
    let src = write_file(dir.path(), "movie.mov", &[0u8; 5000]);
    let f = s
        .record_clip(clip(
            ClipContent::File {
                path: src.clone(),
                bookmark: Some(vec![1, 2]),
                name_only: false,
                byte_size: None,
            },
            now + 3,
        ))
        .unwrap()
        .unwrap();
    let fc = s.history().get(&f).unwrap();
    assert_eq!(
        (fc.kind, fc.text.as_str(), fc.byte_size, fc.stored_as),
        (
            FavoriteKind::Video,
            "movie.mov",
            Some(5000),
            StoredAs::Reference
        )
    );
    assert_eq!(s.history().cache_bytes(), 0);
    // Name only (App Store build).
    let n = s
        .record_clip(clip(
            ClipContent::File {
                path: dir.path().join("other.mov"),
                bookmark: None,
                name_only: true,
                byte_size: None,
            },
            now + 4,
        ))
        .unwrap()
        .unwrap();
    let nc = s.history().get(&n).unwrap();
    assert_eq!(
        (nc.stored_as, nc.file_path.clone(), nc.byte_size),
        (StoredAs::NameOnly, None, None)
    );
    // History is never in the library.
    assert_eq!(s.current_seq().unwrap(), 0);
    assert_eq!(s.library_counts().unwrap().all, 0);
}

// Case: history policy 30 days / 5 entries / 2500-byte cache / 7-day cache age; record images (one 8 days
// old, three 1000-byte, one 3000-byte), old text, pin one image, add 10 texts, cleanup, clear, cleanup later.
// Expected: new image CachedCopy{1000} on disk, old one Expired; over the cap the oldest copy is Expired,
// cache <= 2500; the 3000-byte image is source_missing; 40-day text gone, count <= 5, pinned kept;
// clear leaves only the pinned image, whose copy later Expires; library seq, favorite, file and asset count unchanged.
#[test]
fn image_cache_caps_and_cleanup_never_touch_library() {
    // TC03, TC04
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let fav = s
        .create_text(FavoriteKind::Text, None, "keep me", None)
        .unwrap();
    let p = write_file(dir.path(), "doc.pdf", b"pdf bytes");
    let ffav = s.import_file(&p, None, None).unwrap().favorite_id;
    let seq = s.current_seq().unwrap();
    let assets_before = count_files(&s.paths().assets);

    let now = lp_model::wall_ms();
    let policy = HistoryPolicy {
        retention_days: 30,
        max_entries: 5,
        cache_cap_bytes: 2500,
        cache_max_age_ms: 7 * DAY,
    };
    let h = s.history();
    let img_old = h
        .record(
            clip(
                ClipContent::Image {
                    bytes: vec![1; 1000],
                    mime: "image/png".into(),
                },
                now - 8 * DAY,
            ),
            &policy,
        )
        .unwrap()
        .unwrap();
    let img1 = h
        .record(
            clip(
                ClipContent::Image {
                    bytes: vec![2; 1000],
                    mime: "image/png".into(),
                },
                now - 2,
            ),
            &policy,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        h.get(&img1).unwrap().stored_as,
        StoredAs::CachedCopy { bytes: 1000 }
    );
    assert!(h.get(&img1).unwrap().cache_path.unwrap().is_file());
    // Old image's cached copy expired by age on the last cleanup (metadata stays).
    assert_eq!(h.get(&img_old).unwrap().stored_as, StoredAs::Expired);
    let img2 = h
        .record(
            clip(
                ClipContent::Image {
                    bytes: vec![3; 1000],
                    mime: "image/png".into(),
                },
                now - 1,
            ),
            &policy,
        )
        .unwrap()
        .unwrap();
    let img3 = h
        .record(
            clip(
                ClipContent::Image {
                    bytes: vec![4; 1000],
                    mime: "image/png".into(),
                },
                now,
            ),
            &policy,
        )
        .unwrap()
        .unwrap();
    // Cap 2500: the oldest cached copy was evicted.
    assert_eq!(h.get(&img1).unwrap().stored_as, StoredAs::Expired);
    assert!(matches!(
        h.get(&img2).unwrap().stored_as,
        StoredAs::CachedCopy { .. }
    ));
    assert!(matches!(
        h.get(&img3).unwrap().stored_as,
        StoredAs::CachedCopy { .. }
    ));
    assert!(h.cache_bytes() <= 2500);
    // Too big to cache at all.
    let huge = h
        .record(
            clip(
                ClipContent::Image {
                    bytes: vec![5; 3000],
                    mime: "image/png".into(),
                },
                now + 1,
            ),
            &policy,
        )
        .unwrap()
        .unwrap();
    assert!(h.get(&huge).unwrap().source_missing);

    // Retention and count limits; pinned survive.
    let old = h
        .record(
            clip(ClipContent::Text("old".into()), now - 40 * DAY),
            &policy,
        )
        .unwrap()
        .unwrap();
    h.set_pinned(&img2, true).unwrap();
    for i in 0..10 {
        h.record(
            clip(ClipContent::Text(format!("t{i}")), now + 10 + i),
            &policy,
        )
        .unwrap();
    }
    h.cleanup(&policy, now + 100).unwrap();
    assert!(h.get(&old).is_err());
    assert!(h.count().unwrap() <= 5);
    assert!(h.get(&img2).is_ok(), "pinned kept");

    // Clear keeps pinned.
    h.clear().unwrap();
    assert_eq!(
        h.list("", 0, 100)
            .unwrap()
            .iter()
            .map(|c| c.id)
            .collect::<Vec<_>>(),
        vec![img2]
    );
    // Pinned entry's cache may still expire by age; metadata stays.
    h.cleanup(&policy, now + 8 * DAY).unwrap();
    assert_eq!(h.get(&img2).unwrap().stored_as, StoredAs::Expired);

    // TC04: the library is untouched.
    assert_eq!(s.current_seq().unwrap(), seq);
    assert_eq!(s.favorite(&fav).unwrap().body.as_deref(), Some("keep me"));
    assert!(s.favorite_file_path(&ffav).unwrap().is_some());
    assert_eq!(count_files(&s.paths().assets), assets_before);
}

// Case: favorite_from_history for a code clip (twice), a cached image, a file reference, a deleted
// file, and a name-only clip with and without a resolved path.
// Expected: code favorite with body "SELECT 1;" and favorited_as set, same id on repeat; image favorite
// .png whose bytes survive history clear; file favorite named "notes.txt"; deleted source gives
// SourceMissing, no new favorite, clip marked source_missing; name-only gives SourceMissing, with a path already_in is Some.
#[test]
fn favorite_from_history_flows() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = lp_model::wall_ms();
    // Text.
    let t = s
        .record_clip(clip(ClipContent::Code("SELECT 1;".into()), now))
        .unwrap()
        .unwrap();
    let r = s.favorite_from_history(&t, None).unwrap();
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(
        (d.summary.kind, d.body.as_deref()),
        (FavoriteKind::Code, Some("SELECT 1;"))
    );
    assert_eq!(
        s.history().get(&t).unwrap().favorited_as,
        Some(r.favorite_id)
    );
    // Starring again returns the same favorite.
    assert_eq!(
        s.favorite_from_history(&t, None).unwrap().favorite_id,
        r.favorite_id
    );

    // Cached image → full copy in the library (survives cache cleanup, TC03/TC04).
    let i = s
        .record_clip(clip(
            ClipContent::Image {
                bytes: vec![9; 2048],
                mime: "image/png".into(),
            },
            now + 1,
        ))
        .unwrap()
        .unwrap();
    let r = s.favorite_from_history(&i, None).unwrap();
    let d = s.favorite(&r.favorite_id).unwrap();
    assert_eq!(d.summary.kind, FavoriteKind::Image);
    assert!(d.summary.filename.unwrap().ends_with(".png"));
    s.history().clear().unwrap();
    assert_eq!(
        std::fs::read(s.favorite_file_path(&r.favorite_id).unwrap().unwrap()).unwrap(),
        vec![9; 2048]
    );

    // File reference → imported from the path.
    let src = write_file(dir.path(), "notes.txt", b"file content");
    let f = s
        .record_clip(clip(
            ClipContent::File {
                path: src.clone(),
                bookmark: None,
                name_only: false,
                byte_size: None,
            },
            now + 2,
        ))
        .unwrap()
        .unwrap();
    let r = s.favorite_from_history(&f, None).unwrap();
    assert_eq!(
        s.favorite(&r.favorite_id)
            .unwrap()
            .summary
            .filename
            .as_deref(),
        Some("notes.txt")
    );

    // Source gone → SourceMissing, nothing created, clip marked (TC05).
    let src2 = write_file(dir.path(), "gone.mov", b"video");
    let g = s
        .record_clip(clip(
            ClipContent::File {
                path: src2.clone(),
                bookmark: None,
                name_only: false,
                byte_size: None,
            },
            now + 3,
        ))
        .unwrap()
        .unwrap();
    std::fs::remove_file(&src2).unwrap();
    let before = s.library_counts().unwrap().all;
    assert_eq!(
        s.favorite_from_history(&g, None).unwrap_err(),
        CoreError::SourceMissing
    );
    assert_eq!(s.library_counts().unwrap().all, before);
    assert!(s.history().get(&g).unwrap().source_missing);

    // Name-only clip needs a resolved path (picker / drag-and-drop).
    let n = s
        .record_clip(clip(
            ClipContent::File {
                path: src.clone(),
                bookmark: None,
                name_only: true,
                byte_size: None,
            },
            now + 4,
        ))
        .unwrap()
        .unwrap();
    assert_eq!(
        s.favorite_from_history(&n, None).unwrap_err(),
        CoreError::SourceMissing
    );
    let r = s.favorite_from_history(&n, Some(src)).unwrap();
    assert!(r.already_in.is_some(), "same bytes as notes.txt");
}

// Case: history disabled, record a clip; enable with 1Password excluded, record from 1Password and from no app.
// Expected: disabled returns None and count 0; settings round-trip; the excluded app's clip is None,
// the other is recorded; final count 1.
#[test]
fn history_disabled_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut st = s.settings().unwrap();
    st.history_enabled = false;
    s.update_settings(&st).unwrap();
    assert!(s.record_clip(NewClip::text("x")).unwrap().is_none());
    assert_eq!(s.history().count().unwrap(), 0);
    st.history_enabled = true;
    st.excluded_apps = vec!["com.agilebits.onepassword".into()];
    s.update_settings(&st).unwrap();
    assert_eq!(s.settings().unwrap(), st);
    let mut c = NewClip::text("secret");
    c.source_app = Some("com.agilebits.onepassword".into());
    assert!(s.record_clip(c).unwrap().is_none());
    assert!(s.record_clip(NewClip::text("ok")).unwrap().is_some());
    assert_eq!(s.history().count().unwrap(), 1);
}
