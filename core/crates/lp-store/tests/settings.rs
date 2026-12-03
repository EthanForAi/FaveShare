//! Settings (defaults, round trips, invalid stored values), duplicate suggestions, change-log
//! compaction and the maintenance run.

mod common;

use common::*;
use lp_model::{FavoriteKind, Hlc, RecordId, SyncStore};
use lp_store::{
    CleanupReport, ClipContent, DuplicateGroup, GcReport, MaintenanceReport, NewClip,
    RecoveryReport, Settings, Store,
};
use serde_json::json;

const DAY: u64 = 24 * 60 * 60 * 1000;

/// Write a setting row exactly as given (possibly not JSON), bypassing the store.
fn raw_setting(s: &Store, key: &str, raw: &str) {
    raw_library(s)
        .execute(
            "INSERT INTO setting(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, raw],
        )
        .unwrap();
}

// ---------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------

#[test]
fn default_settings() {
    // Case: settings() on a new store (nothing stored).
    // Expected: history on, 1 day (24 hours, since 1.2.1), 500 MB cache, skip concealed on, no
    // excluded apps, phone auto-download Always (-1, since 1.2.1), check clipboard on open on, sync not paused, clipboard
    // sharing with my devices on, received clipboard files kept 30 minutes; and
    // Settings::default() is the same value.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let want = Settings {
        history_enabled: true,
        history_retention_days: 1,
        history_cache_limit_mb: 500,
        skip_concealed: true,
        excluded_apps: Vec::new(),
        phone_auto_download_mb: -1,
        check_clipboard_on_open: true,
        sync_paused: false,
        clipboard_sync: true,
        clip_file_minutes: 30,
        sent_to_clipboard: true,
        desktop_clip_to_clipboard: true,
    };
    assert_eq!(s.settings().unwrap(), want);
    assert_eq!(Settings::default(), want);
    assert_eq!(s.get_setting("history.enabled").unwrap(), None);
}

#[test]
fn typed_settings_round_trip_and_survive_a_restart() {
    // Case: every field is changed from its default, saved, read back, and read again after
    // reopening the store.
    // Expected: the same Settings value each time; each key holds the JSON value listed.
    let dir = tempfile::tempdir().unwrap();
    let changed = Settings {
        history_enabled: false,
        history_retention_days: 0,
        history_cache_limit_mb: 2048,
        skip_concealed: false,
        excluded_apps: vec!["com.1password.1password".into(), "银行.app".into()],
        phone_auto_download_mb: 100,
        check_clipboard_on_open: false,
        sync_paused: true,
        clipboard_sync: false,
        clip_file_minutes: 1440,
        sent_to_clipboard: false,
        desktop_clip_to_clipboard: false,
    };
    {
        let s = open(dir.path());
        s.update_settings(&changed).unwrap();
        assert_eq!(s.settings().unwrap(), changed);
        let rows = [
            ("history.enabled", json!(false)),
            ("history.retention_days", json!(0)),
            ("history.cache_limit_mb", json!(2048)),
            ("history.skip_concealed", json!(false)),
            (
                "history.excluded_apps",
                json!(["com.1password.1password", "银行.app"]),
            ),
            ("phone_auto_download_mb", json!(100)),
            ("check_clipboard_on_open", json!(false)),
            ("sync_paused", json!(true)),
            ("clips.sync", json!(false)),
            ("clips.file_minutes", json!(1440)),
            ("sent.clipboard", json!(false)),
            ("clips.to_phone_clipboard", json!(false)),
        ];
        for (key, want) in rows {
            assert_eq!(s.get_setting(key).unwrap(), Some(want), "{key}");
        }
    }
    let s = open(dir.path());
    assert_eq!(s.settings().unwrap(), changed);
    // Saving the defaults again restores them.
    s.update_settings(&Settings::default()).unwrap();
    assert_eq!(s.settings().unwrap(), Settings::default());
}

#[test]
fn settings_do_not_touch_the_library_change_log() {
    // Case: set_setting and update_settings on a store with one favorite.
    // Expected: the change sequence is unchanged (settings are local, never synced).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    let n = seq(&s);
    s.set_setting("anything", &json!(1)).unwrap();
    s.update_settings(&Settings::default()).unwrap();
    assert_eq!(seq(&s), n);
    assert_eq!(s.count_changes_after(n).unwrap(), 0);
}

#[test]
fn raw_settings_round_trip_every_json_type() {
    // Case: set_setting / get_setting with null, booleans, integers (0, negative, 2^53),
    // a fraction, strings (empty, unicode, with quotes), arrays and nested objects; then a
    // key is overwritten.
    // Expected: get returns exactly the JSON value that was set; the overwrite wins; an
    // unknown key reads as None.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let values = [
        json!(null),
        json!(true),
        json!(false),
        json!(0),
        json!(-42),
        json!(9_007_199_254_740_992u64),
        json!(2.5),
        json!(""),
        json!("中文 and emoji 🎉"),
        json!("quote \" backslash \\ newline \n"),
        json!([]),
        json!([1, "two", null, [3]]),
        json!({"a": {"b": [1, 2, {"c": "d"}]}, "e": false}),
    ];
    for (i, v) in values.iter().enumerate() {
        let key = format!("test.key{i}");
        s.set_setting(&key, v).unwrap();
        assert_eq!(s.get_setting(&key).unwrap().as_ref(), Some(v), "{v}");
    }
    s.set_setting("test.key0", &json!("replaced")).unwrap();
    assert_eq!(s.get_setting("test.key0").unwrap(), Some(json!("replaced")));
    assert_eq!(s.get_setting("never.set").unwrap(), None);
    assert_eq!(s.get_setting("").unwrap(), None);
    // Unusual key names are just keys.
    s.set_setting("键 with spaces ' \" %", &json!(1)).unwrap();
    assert_eq!(
        s.get_setting("键 with spaces ' \" %").unwrap(),
        Some(json!(1))
    );
}

#[test]
fn stored_values_of_the_wrong_type_fall_back_to_the_default() {
    // Case: each typed setting holds a value of the wrong JSON type, or text that is not
    // JSON at all (one row of the table at a time).
    // Expected: settings() succeeds and that field has its default; all other fields too.
    let rows: [(&str, &str); 24] = [
        ("history.enabled", "\"yes\""),
        ("history.enabled", "1"),
        ("history.enabled", "not json"),
        ("history.retention_days", "-5"),
        ("history.retention_days", "\"7\""),
        ("history.retention_days", "7.5"),
        ("history.retention_days", "null"),
        ("history.cache_limit_mb", "-1"),
        ("history.cache_limit_mb", "true"),
        ("history.skip_concealed", "\"false\""),
        ("history.excluded_apps", "\"com.app\""),
        ("history.excluded_apps", "{\"a\":1}"),
        ("phone_auto_download_mb", "\"5\""),
        ("phone_auto_download_mb", "5.5"),
        ("phone_auto_download_mb", "{broken"),
        ("check_clipboard_on_open", "0"),
        ("sync_paused", "1"),
        ("sync_paused", ""),
        ("clips.sync", "1"),
        ("clips.sync", "\"true\""),
        ("clips.file_minutes", "-5"),
        ("clips.file_minutes", "\"10\""),
        ("clips.file_minutes", "2.5"),
        ("clips.file_minutes", "null"),
    ];
    for (key, raw) in rows {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        raw_setting(&s, key, raw);
        assert_eq!(
            s.settings().unwrap(),
            Settings::default(),
            "{key} = {raw:?}"
        );
    }
}

#[test]
fn text_that_is_not_json_reads_as_no_value() {
    // Case: a setting row whose stored text is not valid JSON.
    // Expected: get_setting returns None (not an error); setting it again repairs it.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    raw_setting(&s, "broken", "{not json");
    assert_eq!(s.get_setting("broken").unwrap(), None);
    s.set_setting("broken", &json!(5)).unwrap();
    assert_eq!(s.get_setting("broken").unwrap(), Some(json!(5)));
}

#[test]
fn excluded_apps_keeps_only_the_strings() {
    // Case: history.excluded_apps = ["a", 1, null, "b", ["c"], ""].
    // Expected: excluded_apps = ["a", "b", ""] (non-strings are dropped, order kept).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.set_setting(
        "history.excluded_apps",
        &json!(["a", 1, null, "b", ["c"], ""]),
    )
    .unwrap();
    assert_eq!(
        s.settings().unwrap().excluded_apps,
        vec!["a".to_string(), "b".to_string(), String::new()]
    );
}

#[test]
fn numeric_settings_boundaries() {
    // Case: retention 0, 1, 4,294,967,295 (largest), 4,294,967,296 and 4,294,967,303 (too
    // large for the field); cache limit 0 and u64::MAX; phone threshold i64::MIN and i64::MAX.
    // Expected: in-range values are returned as stored. A retention that does not fit is
    // clamped to 4,294,967,295, never wrapped (wrapping would turn 4,294,967,303 into
    // "7 days" and 4,294,967,296 into 0 = "keep forever").
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for (stored, want) in [
        (0u64, 0u32),
        (1, 1),
        (4_294_967_295, u32::MAX),
        (4_294_967_296, u32::MAX),
        (4_294_967_303, u32::MAX),
        (u64::MAX, u32::MAX),
    ] {
        s.set_setting("history.retention_days", &json!(stored))
            .unwrap();
        assert_eq!(
            s.settings().unwrap().history_retention_days,
            want,
            "retention {stored}"
        );
    }
    for v in [0u64, u64::MAX] {
        s.set_setting("history.cache_limit_mb", &json!(v)).unwrap();
        assert_eq!(s.settings().unwrap().history_cache_limit_mb, v);
    }
    for v in [i64::MIN, -1, 0, i64::MAX] {
        s.set_setting("phone_auto_download_mb", &json!(v)).unwrap();
        assert_eq!(s.settings().unwrap().phone_auto_download_mb, v);
    }
}

#[test]
fn clip_file_minutes_is_clamped_to_one_minute_through_one_day() {
    // Case: clips.file_minutes stored raw as 0, 1, 30, 1440, 1441, u64::MAX.
    // Expected: read back as 1, 1, 30, 1440, 1440, 1440 (clamped, never wrapped), and the
    // clip file lifetime is that many minutes in ms.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for (stored, want) in [
        (0u64, 1u32),
        (1, 1),
        (30, 30),
        (1440, 1440),
        (1441, 1440),
        (u64::MAX, 1440),
    ] {
        s.set_setting("clips.file_minutes", &json!(stored)).unwrap();
        assert_eq!(
            s.settings().unwrap().clip_file_minutes,
            want,
            "stored {stored}"
        );
        assert_eq!(s.clip_file_ttl_ms(), want as u64 * 60_000, "ttl {stored}");
    }
    // Case: update_settings with 0 and with u32::MAX minutes.
    // Expected: the stored JSON value is 1 and 1440 respectively.
    for (given, stored) in [(0u32, 1u32), (u32::MAX, 1440)] {
        let st = Settings {
            clip_file_minutes: given,
            ..Settings::default()
        };
        s.update_settings(&st).unwrap();
        assert_eq!(
            s.get_setting("clips.file_minutes").unwrap(),
            Some(json!(stored)),
            "given {given}"
        );
        assert_eq!(s.settings().unwrap().clip_file_minutes, stored);
    }
}

#[test]
fn history_policy_never_overflows_on_huge_settings() {
    // Case: cache limit u64::MAX MB, history.cache_max_age_days = u64::MAX,
    // history.max_entries = u64::MAX, retention clamped as above; then a clip is recorded
    // and cleanup runs.
    // Expected: history_policy() returns saturated values (no arithmetic overflow, no
    // panic): cache_cap_bytes = u64::MAX, cache_max_age_ms = u64::MAX; the clip is kept.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.set_setting("history.cache_limit_mb", &json!(u64::MAX))
        .unwrap();
    s.set_setting("history.cache_max_age_days", &json!(u64::MAX))
        .unwrap();
    s.set_setting("history.max_entries", &json!(u64::MAX))
        .unwrap();
    s.set_setting("history.retention_days", &json!(u64::MAX))
        .unwrap();
    let p = s.history_policy().unwrap();
    assert_eq!(p.cache_cap_bytes, u64::MAX);
    assert_eq!(p.cache_max_age_ms, u64::MAX);
    assert_eq!(p.max_entries, usize::MAX);
    assert_eq!(p.retention_days, u32::MAX);
    let id = s
        .record_clip(NewClip {
            content: ClipContent::Image {
                bytes: vec![1; 10],
                mime: "image/png".into(),
            },
            source_app: None,
            copied_at_ms: None,
        })
        .unwrap()
        .unwrap();
    assert_eq!(
        s.history().cleanup(&p, lp_model::wall_ms()).unwrap(),
        CleanupReport::default()
    );
    assert!(s.history().get(&id).unwrap().cache_path.is_some());
    assert_eq!(
        s.storage_report().unwrap().history_cache_limit_bytes,
        u64::MAX
    );
}

#[test]
fn raw_history_overrides_of_the_wrong_type_are_ignored() {
    // Case: history.max_entries = "many" and history.cache_max_age_days = -3.
    // Expected: the policy keeps its defaults for both (10,000 entries, 7 days).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.set_setting("history.max_entries", &json!("many"))
        .unwrap();
    s.set_setting("history.cache_max_age_days", &json!(-3))
        .unwrap();
    let p = s.history_policy().unwrap();
    assert_eq!((p.max_entries, p.cache_max_age_ms), (10_000, 7 * DAY));
}

// ---------------------------------------------------------------------------------------
// Duplicate suggestions
// ---------------------------------------------------------------------------------------

#[test]
fn duplicate_groups_have_stable_keys_titles_and_order() {
    // Case: three notes with the same text up to case and spacing ("Call  Mum", "call mum",
    // "CALL MUM\n", the first titled by its body), two imports of the same bytes, and
    // unrelated items.
    // Expected: two groups, the file group first: key "asset:<sha256 of the bytes>", ids in
    // creation order, title = the first favorite's title; then key
    // "text:<sha256 of "text\ncall mum">" with the three notes in creation order and the
    // first note's title.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let t1 = s
        .create_text(FavoriteKind::Text, None, "Call  Mum", None)
        .unwrap();
    let t2 = s
        .create_text(FavoriteKind::Text, Some("second"), "call mum", None)
        .unwrap();
    let t3 = s
        .create_text(FavoriteKind::Text, Some("third"), "CALL MUM\n", None)
        .unwrap();
    s.create_text(FavoriteKind::Text, None, "call dad", None)
        .unwrap();
    let p1 = write_file(src.path(), "first.bin", b"same bytes");
    let p2 = write_file(src.path(), "second.bin", b"same bytes");
    let f1 = s.import_file(&p1, None, None).unwrap().favorite_id;
    let f2 = s.import_file(&p2, None, None).unwrap().favorite_id;
    s.import_file(
        &write_file(src.path(), "other.bin", b"other bytes"),
        None,
        None,
    )
    .unwrap();
    assert_eq!(
        s.duplicate_suggestions().unwrap(),
        vec![
            DuplicateGroup {
                key: format!("asset:{}", sha(b"same bytes").to_hex()),
                favorite_ids: vec![f1, f2],
                title: "first.bin".into(),
            },
            DuplicateGroup {
                key: format!("text:{}", sha(b"text\ncall mum").to_hex()),
                favorite_ids: vec![t1, t2, t3],
                title: "Call Mum".into(),
            },
        ]
    );
}

#[test]
fn duplicates_are_per_kind_and_only_among_live_favorites() {
    // Case: the same string saved as Text, Link and Code (one each); a pair of identical
    // notes where one is in Recently Deleted; a pair of identical files where one is purged.
    // Expected: no suggestions at all. After restoring the trashed note: one group of two.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for kind in [FavoriteKind::Text, FavoriteKind::Link, FavoriteKind::Code] {
        s.create_text(kind, None, "https://example.com", None)
            .unwrap();
    }
    let a = s
        .create_text(FavoriteKind::Text, None, "twin", None)
        .unwrap();
    let b = s
        .create_text(FavoriteKind::Text, None, "twin", None)
        .unwrap();
    s.delete(&[b]).unwrap();
    let p = write_file(dir.path(), "f.bin", b"file twin");
    s.import_file(&p, None, None).unwrap();
    let f2 = s.import_file(&p, None, None).unwrap().favorite_id;
    s.delete(&[f2]).unwrap();
    s.purge(&[f2]).unwrap();
    assert_eq!(s.duplicate_suggestions().unwrap(), vec![]);
    s.restore(&[b]).unwrap();
    let groups = s.duplicate_suggestions().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].favorite_ids, vec![a, b]);
}

#[test]
fn editing_a_note_updates_its_duplicate_group() {
    // Case: notes "one" and "two"; "two" is edited to "ONE"; then edited to "three".
    // Expected: no group → a group of both → no group.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s
        .create_text(FavoriteKind::Text, None, "one", None)
        .unwrap();
    let b = s
        .create_text(FavoriteKind::Text, None, "two", None)
        .unwrap();
    assert_eq!(s.duplicate_suggestions().unwrap(), vec![]);
    s.update(&b, None, Some("ONE"), None).unwrap();
    let g = s.duplicate_suggestions().unwrap();
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].favorite_ids, vec![a, b]);
    s.update(&b, None, Some("three"), None).unwrap();
    assert_eq!(s.duplicate_suggestions().unwrap(), vec![]);
}

// ---------------------------------------------------------------------------------------
// Change-log compaction and maintenance
// ---------------------------------------------------------------------------------------

#[test]
fn compaction_keeps_the_latest_row_per_record_and_loses_nothing() {
    // Case: note A changed 4 times in total, note B once, collection C twice (7 rows).
    // compact_change_log(), then again.
    // Expected: 4 superseded rows removed, 3 left (one per record); the second run removes
    // 0; current_seq is still 7 and changes_since(0) still returns the 3 records with
    // last_seq 7.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_text(FavoriteKind::Text, None, "a", None).unwrap();
    s.create_text(FavoriteKind::Text, None, "b", None).unwrap();
    let c = s.create_collection("c", None).unwrap();
    s.update(&a, Some("a2"), None, None).unwrap();
    s.set_pinned(&a, true).unwrap();
    s.rename_collection(&c, "c2").unwrap();
    s.set_tags(&a, &["t".to_string()]).unwrap();
    assert_eq!(change_log_rows(&s), 7);
    assert_eq!(s.compact_change_log().unwrap(), 4);
    assert_eq!(change_log_rows(&s), 3);
    assert_eq!(s.compact_change_log().unwrap(), 0);
    assert_eq!(seq(&s), 7);
    let batch = s.changes_since(0, 100).unwrap();
    assert_eq!(
        (batch.records.len(), batch.last_seq, batch.more),
        (3, 7, false)
    );
    // New changes continue after the old sequence numbers.
    s.create_text(FavoriteKind::Text, None, "later", None)
        .unwrap();
    assert_eq!(seq(&s), 8);
}

#[test]
fn compaction_of_an_empty_log_removes_nothing() {
    // Case: compact_change_log on a new store.
    // Expected: 0.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert_eq!(s.compact_change_log().unwrap(), 0);
}

#[test]
fn maintenance_on_a_tidy_store_reports_all_zeroes() {
    // Case: run_maintenance on a new store, with an explicit time and with the wall clock.
    // Expected: a default (all-zero) report both times.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert_eq!(
        s.run_maintenance(Some(1_800_000_000_000)).unwrap(),
        MaintenanceReport::default()
    );
    assert_eq!(
        s.run_maintenance(None).unwrap(),
        MaintenanceReport::default()
    );
}

#[test]
fn maintenance_does_every_job_once() {
    // Case: at time NOW the store holds: a favorite deleted 31 days ago; a history clip from
    // 40 days ago; an orphaned 6-byte asset; an import temp file older than 24 hours and a
    // fresh one; a stale partial download; a favorite edited twice (2 superseded log rows).
    // Expected: the report says trash_purged 1; history: 1 clip removed; recovery: 1 old
    // temp file and 1 partial removed (the fresh temp file is left for the running import);
    // gc: 1 asset, 6 bytes; change_log_compacted: 3 (two from the edits and one from the
    // delete → purge of the same record). A second run reports all zeroes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = lp_model::wall_ms() + 1_000 * DAY;

    let mut old = remote_text_record("old trash", "bye");
    let h = Hlc::new(now - 31 * DAY, 0);
    let (dot, _) = old.begin_edit(REMOTE, h);
    old.deleted = lp_model::Field::new(Some(h), dot, h);
    put(&s, &old);

    s.history()
        .record(
            NewClip {
                content: ClipContent::Text("ancient".into()),
                source_app: None,
                copied_at_ms: Some(now - 40 * DAY),
            },
            &lp_store::HistoryPolicy::default(),
        )
        .unwrap();

    let orphan = sha(b"orphan");
    let op = s.paths().asset(&orphan);
    std::fs::create_dir_all(op.parent().unwrap()).unwrap();
    std::fs::write(&op, b"orphan").unwrap();

    let old_tmp = s.paths().import_tmp.join("old.tmp");
    std::fs::write(&old_tmp, b"old").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&old_tmp)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 3600))
        .unwrap();
    let fresh_tmp = s.paths().import_tmp.join("fresh.tmp");
    std::fs::write(&fresh_tmp, b"fresh").unwrap();
    std::fs::write(s.paths().partial(&sha(b"stale")), b"st").unwrap();

    let edited = s.create_text(FavoriteKind::Text, None, "v1", None).unwrap();
    s.update(&edited, Some("v2"), None, None).unwrap();
    s.update(&edited, Some("v3"), None, None).unwrap();

    let rep = s.run_maintenance(Some(now)).unwrap();
    assert_eq!(
        rep,
        MaintenanceReport {
            trash_purged: 1,
            history: CleanupReport {
                clips_removed: 1,
                cache_files_removed: 0,
                cache_bytes_freed: 0
            },
            gc: GcReport {
                assets_removed: 1,
                bytes_freed: 6,
                corrupt_removed: 0
            },
            recovery: RecoveryReport {
                import_temps_removed: 1,
                partials_removed: 1,
                partials_kept: 0
            },
            change_log_compacted: 3,
        }
    );
    assert!(fresh_tmp.is_file() && !old_tmp.exists());
    assert!(s.favorite_record(&old.id).unwrap().unwrap().purged);
    assert_eq!(s.history().count().unwrap(), 0);
    assert_eq!(s.favorite(&edited).unwrap().summary.title, "v3");
    assert_eq!(
        s.run_maintenance(Some(now)).unwrap(),
        MaintenanceReport::default()
    );
}

#[test]
fn maintenance_never_removes_live_data() {
    // Case: a library with a note, a file with a thumbnail, a collection, a trashed item
    // from yesterday and a pinned history clip; maintenance runs "400 days later".
    // Expected: note, file (bytes on disk), thumbnail, collection and pinned clip are all
    // still there; only the trashed item was purged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("Keep", None).unwrap();
    let n = s
        .create_text(FavoriteKind::Text, None, "note", Some(c))
        .unwrap();
    let p = write_file(dir.path(), "f.bin", b"file bytes");
    let f = s.import_file(&p, None, None).unwrap().favorite_id;
    let thumb = s.set_thumbnail(&f, b"thumb").unwrap();
    let gone: RecordId = s
        .create_text(FavoriteKind::Text, None, "trash me", None)
        .unwrap();
    s.delete(&[gone]).unwrap();
    let clip = s
        .record_clip(NewClip::text("pinned clip"))
        .unwrap()
        .unwrap();
    s.history().set_pinned(&clip, true).unwrap();

    let rep = s
        .run_maintenance(Some(lp_model::wall_ms() + 400 * DAY))
        .unwrap();
    assert_eq!(rep.trash_purged, 1);
    assert_eq!(rep.gc, GcReport::default());
    assert_eq!(s.favorite(&n).unwrap().body.as_deref(), Some("note"));
    assert_eq!(
        std::fs::read(s.favorite_file_path(&f).unwrap().unwrap()).unwrap(),
        b"file bytes"
    );
    assert!(s.file_path(&thumb).is_some());
    assert_eq!(s.collections().unwrap().len(), 1);
    assert_eq!(s.history().get(&clip).unwrap().text, "pinned clip");
    assert_eq!(s.favorite_state_counts().unwrap(), (2, 0, 1));
}
