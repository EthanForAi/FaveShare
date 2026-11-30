//! Opening a data directory: first creation, reopening, identity, damaged or newer
//! databases, two handles on one directory, the people view, and concurrent use.

mod common;

use common::*;
use lp_model::{
    CoreError, CoreEvent, DeviceId, DeviceKind, FavoriteKind, Hlc, MemberEntry, MemberOp,
    PeerCursor, People, RecordId, SyncStore,
};
use lp_store::{ListQuery, NewClip, Profile, Settings, Store, StoreOptions};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

fn rename_entry(device: DeviceId, name: &str, hlc: u64) -> MemberEntry {
    MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Rename {
            device,
            name: name.into(),
        },
        author: device,
        hlc: Hlc::new(hlc, 0),
        sig: vec![0; 64],
    }
}

fn open_err(dir: &std::path::Path) -> CoreError {
    match Store::open(dir, StoreOptions::desktop("Mac")) {
        Ok(_) => panic!("open unexpectedly succeeded"),
        Err(e) => e,
    }
}

// ---------------------------------------------------------------------------------------
// First open and reopen
// ---------------------------------------------------------------------------------------

#[test]
fn first_open_creates_the_layout_and_an_identity() {
    // Case: open a directory that does not exist yet (two levels deep) as "Kitchen Mac".
    // Expected: the directory tree and both databases are created; the device name, kind and
    // profile are the ones given; the device id is not all zeroes; the library is empty.
    let base = tempfile::tempdir().unwrap();
    let dir = base.path().join("a").join("b");
    let (s, events) = open_with(&dir, "Kitchen Mac", Profile::Desktop);
    for sub in ["db", "assets", "history-cache", "partial", "import-tmp"] {
        assert!(dir.join(sub).is_dir(), "{sub}");
    }
    assert!(dir.join("db/library.sqlite").is_file());
    assert!(dir.join("db/history.sqlite").is_file());
    assert_eq!(s.device_name(), "Kitchen Mac");
    assert_eq!(s.device_kind(), DeviceKind::Mac);
    assert_eq!(s.profile(), Profile::Desktop);
    assert_ne!(s.device_id(), DeviceId::default());
    assert_eq!(s.local_device(), s.device_id());
    assert_eq!(seq(&s), 0);
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(s.history().count().unwrap(), 0);
    assert_eq!(events.take(), vec![], "opening emits no events");
}

#[test]
fn desktop_options_shorthand() {
    // Case: StoreOptions::desktop("Studio").
    // Expected: name "Studio", kind Mac, profile Desktop.
    let o = StoreOptions::desktop("Studio");
    assert_eq!(
        (o.device_name.as_str(), o.device_kind, o.profile),
        ("Studio", DeviceKind::Mac, Profile::Desktop)
    );
}

#[test]
fn two_new_stores_get_different_device_ids() {
    // Case: two data directories created one after the other.
    // Expected: different device ids.
    let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    assert_ne!(open(a.path()).device_id(), open(b.path()).device_id());
}

#[test]
fn reopening_keeps_identity_and_the_stored_name() {
    // Case: created as "First name" (Mac); reopened with the options name "Second name" as an
    // iPhone profile; then renamed with set_device_name and reopened again.
    // Expected: the device id never changes; the name stays "First name" on the second open
    // (the stored name wins); after the rename it is "Wen's Mac" and stays so after another
    // reopen; kind and profile follow the options of each open.
    let dir = tempfile::tempdir().unwrap();
    let id = {
        let (s, _) = open_with(dir.path(), "First name", Profile::Desktop);
        s.device_id()
    };
    {
        let (s, _) = open_with(dir.path(), "Second name", Profile::Phone);
        assert_eq!(s.device_id(), id);
        assert_eq!(s.device_name(), "First name");
        assert_eq!(
            (s.device_kind(), s.profile()),
            (DeviceKind::Iphone, Profile::Phone)
        );
        s.set_device_name("Wen's Mac").unwrap();
        assert_eq!(s.device_name(), "Wen's Mac");
    }
    let (s, _) = open_with(dir.path(), "Third name", Profile::Desktop);
    assert_eq!(s.device_id(), id);
    assert_eq!(s.device_name(), "Wen's Mac");
    assert_eq!(
        s.member_names().unwrap().get(&id).map(String::as_str),
        Some("Wen's Mac")
    );
}

#[test]
fn device_names_with_unicode_and_empty_names_round_trip() {
    // Case: rename the device to "文的 MacBook 💻" and then to "" (empty), reopening each time.
    // Expected: exactly the name that was set, both times.
    let dir = tempfile::tempdir().unwrap();
    for name in ["文的 MacBook 💻", ""] {
        {
            let s = open(dir.path());
            s.set_device_name(name).unwrap();
        }
        assert_eq!(open(dir.path()).device_name(), name);
    }
}

#[test]
fn everything_survives_a_restart() {
    // Case: a library with a collection, a tagged pinned note, an imported file, a trashed
    // note, a tombstone, changed settings, a history clip, a peer cursor and a membership
    // entry; the store is dropped and reopened.
    // Expected: every one of them reads back identical: records, list order, trash, counts,
    // change sequence, settings, clip, cursor and membership log.
    let dir = tempfile::tempdir().unwrap();
    let peer = DeviceId([5; 16]);
    let cursor = PeerCursor {
        sent_acked_seq: 3,
        last_seen: Hlc::new(77, 1),
        needs_full_reconcile: true,
    };
    let entry = rename_entry(peer, "Phone", 1000);
    let settings = Settings {
        history_retention_days: 90,
        sync_paused: true,
        ..Settings::default()
    };
    let (ids, before_list, before_records, before_seq, clip_before, coll_before);
    {
        let s = open(dir.path());
        let c = s.create_collection("Work", None).unwrap();
        let note = s
            .create_text(FavoriteKind::Text, Some("Pinned"), "body text", Some(c))
            .unwrap();
        s.set_tags(&note, &["t1".to_string()]).unwrap();
        s.set_pinned(&note, true).unwrap();
        let p = write_file(dir.path(), "doc.pdf", b"pdf bytes");
        let file = s.import_file(&p, None, None).unwrap().favorite_id;
        let trashed = s
            .create_text(FavoriteKind::Text, None, "trashed", None)
            .unwrap();
        let purged = s
            .create_text(FavoriteKind::Text, None, "purged", None)
            .unwrap();
        s.delete(&[trashed, purged]).unwrap();
        s.purge(&[purged]).unwrap();
        s.update_settings(&settings).unwrap();
        let clip = s.record_clip(NewClip::text("clip text")).unwrap().unwrap();
        s.set_peer_cursor(&peer, &cursor).unwrap();
        s.append_members(std::slice::from_ref(&entry)).unwrap();
        ids = [note, file, trashed, purged];
        before_list = s.list(&ListQuery::default()).unwrap();
        before_records = ids.map(|i| s.favorite_record(&i).unwrap());
        before_seq = seq(&s);
        clip_before = s.history().get(&clip).unwrap();
        coll_before = s.collections().unwrap();
    }
    let s = open(dir.path());
    assert_eq!(s.list(&ListQuery::default()).unwrap(), before_list);
    assert_eq!(ids.map(|i| s.favorite_record(&i).unwrap()), before_records);
    assert_eq!(seq(&s), before_seq);
    assert_eq!(s.collections().unwrap(), coll_before);
    assert_eq!(s.favorite_state_counts().unwrap(), (2, 1, 1));
    assert_eq!(s.trash(lp_model::wall_ms()).unwrap().len(), 1);
    assert_eq!(s.settings().unwrap(), settings);
    assert_eq!(s.history().get(&clip_before.id).unwrap(), clip_before);
    assert_eq!(s.peer_cursor(&peer).unwrap(), cursor);
    assert_eq!(s.membership_log().unwrap(), vec![entry]);
    assert_eq!(
        std::fs::read(s.favorite_file_path(&ids[1]).unwrap().unwrap()).unwrap(),
        b"pdf bytes"
    );
    assert_eq!(ids_of(&s.search("body text", 10).unwrap()), vec![ids[0]]);
}

#[test]
fn the_clock_never_goes_back_across_restarts() {
    // Case: the clock is pushed one hour ahead with observe_hlc (as after syncing with a
    // device whose clock is ahead), with no other write; the store is reopened.
    // Expected: the first timestamp after the restart is still later than the observed one,
    // and a favorite created then is stamped later too.
    let dir = tempfile::tempdir().unwrap();
    let far = Hlc::new(lp_model::wall_ms() + 3_600_000, 9);
    {
        let s = open(dir.path());
        s.observe_hlc(far);
    }
    let s = open(dir.path());
    let now = s.now_hlc();
    assert!(now > far, "{now:?} must be after {far:?}");
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    assert!(s.favorite_record(&id).unwrap().unwrap().created > now);
}

#[test]
fn now_hlc_is_strictly_increasing_and_observing_the_past_changes_nothing() {
    // Case: 2,000 calls to now_hlc; then observe_hlc with a timestamp from 1970.
    // Expected: every value is greater than the one before; the next value after observing
    // an old timestamp is still greater than the last one.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut last = s.now_hlc();
    for i in 0..2000 {
        let next = s.now_hlc();
        assert!(next > last, "call {i}");
        last = next;
    }
    s.observe_hlc(Hlc::new(1, 0));
    assert!(s.now_hlc() > last);
}

// ---------------------------------------------------------------------------------------
// Damaged, foreign and newer databases
// ---------------------------------------------------------------------------------------

#[test]
fn a_zero_byte_database_file_is_treated_as_new() {
    // Case: db/library.sqlite and db/history.sqlite exist but are empty files (a crash right
    // after creation).
    // Expected: open succeeds, the schema is created, and the store works.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("db")).unwrap();
    std::fs::write(dir.path().join("db/library.sqlite"), b"").unwrap();
    std::fs::write(dir.path().join("db/history.sqlite"), b"").unwrap();
    let s = open(dir.path());
    let id = s
        .create_text(FavoriteKind::Text, None, "works", None)
        .unwrap();
    assert_eq!(s.favorite(&id).unwrap().body.as_deref(), Some("works"));
    assert!(s.record_clip(NewClip::text("clip")).unwrap().is_some());
}

#[test]
fn a_file_that_is_not_a_database_is_a_db_error() {
    // Case: db/library.sqlite holds 8 KiB of garbage; separately, db/history.sqlite does.
    // Expected: Store::open returns Err(CoreError::Db(_)) in both cases (no panic), and the
    // garbage file is left as it was (not overwritten).
    for name in ["library.sqlite", "history.sqlite"] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("db")).unwrap();
        let junk = vec![0xa5u8; 8192];
        std::fs::write(dir.path().join("db").join(name), &junk).unwrap();
        assert!(matches!(open_err(dir.path()), CoreError::Db(_)), "{name}");
        assert_eq!(
            std::fs::read(dir.path().join("db").join(name)).unwrap(),
            junk,
            "{name}"
        );
    }
}

#[test]
fn a_library_written_by_a_newer_build_is_refused_and_left_untouched() {
    // Case: an existing library with one favorite whose schema_version gets an extra row 99
    // (as a newer build would have written); then the same for the history database with 7.
    // Expected: open fails with Invalid("database schema 99 is newer than this build (4)")
    // (the library is at 4 since 1.1 added the shared group's membership log) / "... 7 is
    // newer than this build (3)" (history is at 3 since release-1.0 added the
    // clipboard-sharing migrations); after removing the extra row the store opens
    // again with the favorite intact.
    let dir = tempfile::tempdir().unwrap();
    let id = {
        let s = open(dir.path());
        s.create_text(FavoriteKind::Text, None, "precious", None)
            .unwrap()
    };
    let lib = dir.path().join("db/library.sqlite");
    let hist = dir.path().join("db/history.sqlite");
    rusqlite::Connection::open(&lib)
        .unwrap()
        .execute("INSERT INTO schema_version(version) VALUES (99)", [])
        .unwrap();
    assert_eq!(
        open_err(dir.path()),
        CoreError::Invalid("database schema 99 is newer than this build (4)".into())
    );
    rusqlite::Connection::open(&lib)
        .unwrap()
        .execute("DELETE FROM schema_version WHERE version = 99", [])
        .unwrap();

    rusqlite::Connection::open(&hist)
        .unwrap()
        .execute("INSERT INTO schema_version(version) VALUES (7)", [])
        .unwrap();
    assert_eq!(
        open_err(dir.path()),
        CoreError::Invalid("database schema 7 is newer than this build (4)".into())
    );
    rusqlite::Connection::open(&hist)
        .unwrap()
        .execute("DELETE FROM schema_version WHERE version = 7", [])
        .unwrap();

    let s = open(dir.path());
    assert_eq!(s.favorite(&id).unwrap().body.as_deref(), Some("precious"));
}

#[test]
fn a_damaged_device_id_is_reported_as_corrupt() {
    // Case: the stored device id is replaced by (a) a 5-byte blob, (b) a text value.
    // Expected: open fails with Corrupt("device id") both times; a new identity is never
    // silently generated over the old data.
    for bad in ["x'0102030405'", "'not-a-blob'"] {
        let dir = tempfile::tempdir().unwrap();
        drop(open(dir.path()));
        rusqlite::Connection::open(dir.path().join("db/library.sqlite"))
            .unwrap()
            .execute(
                &format!("UPDATE meta SET value = {bad} WHERE key = 'device_id'"),
                [],
            )
            .unwrap();
        assert_eq!(
            open_err(dir.path()),
            CoreError::Corrupt("device id".into()),
            "{bad}"
        );
    }
}

#[test]
fn a_missing_name_or_clock_value_is_repaired_on_open() {
    // Case: the stored device name is deleted and the stored clock value is replaced by text.
    // Expected: open succeeds; the name falls back to the one in the options and is stored
    // again (it survives the next open with other options); the device id is unchanged;
    // timestamps keep working.
    let dir = tempfile::tempdir().unwrap();
    let id = open(dir.path()).device_id();
    {
        let conn = rusqlite::Connection::open(dir.path().join("db/library.sqlite")).unwrap();
        conn.execute("DELETE FROM meta WHERE key = 'device_name'", [])
            .unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('hlc', 'garbage')",
            [],
        )
        .unwrap();
    }
    {
        let (s, _) = open_with(dir.path(), "Fallback name", Profile::Desktop);
        assert_eq!(s.device_id(), id);
        assert_eq!(s.device_name(), "Fallback name");
        let f = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
        assert!(s.favorite_record(&f).unwrap().unwrap().created > Hlc::ZERO);
    }
    let (s, _) = open_with(dir.path(), "Another", Profile::Desktop);
    assert_eq!(s.device_name(), "Fallback name");
}

#[test]
fn opening_a_path_that_is_a_file_fails_with_an_io_error() {
    // Case: the data directory path points at a regular file.
    // Expected: Err(CoreError::Io(_)); the file is untouched.
    let base = tempfile::tempdir().unwrap();
    let p = write_file(base.path(), "not-a-dir", b"hello");
    assert!(matches!(open_err(&p), CoreError::Io(_)));
    assert_eq!(std::fs::read(&p).unwrap(), b"hello");
}

// ---------------------------------------------------------------------------------------
// Two handles, threads
// ---------------------------------------------------------------------------------------

#[test]
fn two_handles_on_one_directory_see_each_others_commits() {
    // Case: the same directory opened twice (as the app and the `lp` tool would); A creates a
    // note and a clip, B edits the note.
    // Expected: both have the same device id; B sees A's note and clip; A sees B's edit;
    // sequence numbers continue across the two handles (1, then 2).
    let dir = tempfile::tempdir().unwrap();
    let a = open(dir.path());
    let b = open(dir.path());
    assert_eq!(a.device_id(), b.device_id());
    let id = a
        .create_text(FavoriteKind::Text, Some("from A"), "x", None)
        .unwrap();
    a.record_clip(NewClip::text("clip from A"))
        .unwrap()
        .unwrap();
    assert_eq!(
        titles_of(&b.list(&ListQuery::default()).unwrap()),
        vec!["from A"]
    );
    assert_eq!(b.history().count().unwrap(), 1);
    assert_eq!(seq(&b), 1);
    b.update(&id, Some("edited by B"), None, None).unwrap();
    assert_eq!(a.favorite(&id).unwrap().summary.title, "edited by B");
    assert_eq!(seq(&a), 2);
    assert_eq!(
        a.favorite_record(&id)
            .unwrap()
            .unwrap()
            .vv
            .get(&a.device_id()),
        2
    );
}

#[test]
fn concurrent_writers_and_readers_lose_nothing() {
    // Case: 4 threads each create 50 notes and edit each one once, while 2 threads list and
    // search continuously.
    // Expected: no call fails; afterwards there are exactly 200 live notes, the change
    // sequence is 400, every note's title is its edited one, and all 400 change-log
    // timestamps are distinct and increasing with the sequence number.
    let dir = tempfile::tempdir().unwrap();
    let s = Arc::new(open(dir.path()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let (s, stop) = (s.clone(), stop.clone());
            std::thread::spawn(move || {
                let mut n = 0usize;
                while !stop.load(Ordering::Relaxed) {
                    s.list(&ListQuery::default()).unwrap();
                    s.search("note", 50).unwrap();
                    s.library_counts().unwrap();
                    n += 1;
                }
                n
            })
        })
        .collect();
    let writers: Vec<_> = (0..4)
        .map(|t| {
            let s = s.clone();
            std::thread::spawn(move || {
                for i in 0..50 {
                    let id = s
                        .create_text(FavoriteKind::Text, None, &format!("note {t}-{i}"), None)
                        .unwrap();
                    s.update(&id, Some(&format!("edited {t}-{i}")), None, None)
                        .unwrap();
                }
            })
        })
        .collect();
    for w in writers {
        w.join().unwrap();
    }
    stop.store(true, Ordering::Relaxed);
    for r in readers {
        assert!(r.join().unwrap() > 0);
    }
    let all = s
        .list(&ListQuery {
            limit: 1000,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(all.len(), 200);
    assert!(all.iter().all(|f| f.title.starts_with("edited ")));
    assert_eq!(seq(&s), 400);
    let conn = raw_library(&s);
    let mut st = conn
        .prepare("SELECT hlc FROM change_log ORDER BY seq")
        .unwrap();
    let hlcs: Vec<i64> = st
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(hlcs.len(), 400);
    assert!(
        hlcs.windows(2).all(|w| w[0] < w[1]),
        "timestamps strictly increase"
    );
}

// ---------------------------------------------------------------------------------------
// People view
// ---------------------------------------------------------------------------------------

#[test]
fn people_view_is_derived_from_the_log_and_cached_until_it_changes() {
    // Case: a people source that counts its calls and maps this device to itself; people()
    // is read twice; a membership entry is appended; people() is read twice more; the log
    // is cleared; people() is read again.
    // Expected: the source runs once per distinct log (1, then 2, then 3 calls in total);
    // my_person() is this device; the source receives the current log each time (lengths
    // 0, 1, 0).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert!(s.people().unwrap().is_single());
    let me = s.device_id();
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
    let (c2, seen2) = (calls.clone(), seen.clone());
    s.set_people_source(Arc::new(move |log, _shared, _me| {
        c2.fetch_add(1, Ordering::SeqCst);
        seen2.lock().unwrap().push(log.len());
        People::new(BTreeMap::from([(me, me)]), BTreeMap::new(), me)
    }));
    assert_eq!(s.my_person().unwrap(), me);
    assert!(!s.people().unwrap().is_single());
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    s.append_members(&[rename_entry(me, "Mac", 10)]).unwrap();
    s.people().unwrap();
    s.people().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    s.clear_membership_log().unwrap();
    s.people().unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert_eq!(*seen.lock().unwrap(), vec![0, 1, 0]);
}

#[test]
fn clearing_the_membership_log_empties_it_and_notifies() {
    // Case: two entries appended, then clear_membership_log.
    // Expected: the log is empty; a MembersChanged event is emitted; names fall back to the
    // short id for the forgotten device; entries can be appended again afterwards.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", Profile::Desktop);
    let phone = DeviceId([0xab; 16]);
    let e1 = rename_entry(phone, "Phone", 1);
    let e2 = rename_entry(phone, "Phone 2", 2);
    s.append_members(&[e1.clone(), e2]).unwrap();
    assert_eq!(s.device_display_name(&phone), "Phone 2");
    events.take();
    s.clear_membership_log().unwrap();
    assert_eq!(s.membership_log().unwrap(), vec![]);
    assert_eq!(events.take(), vec![CoreEvent::MembersChanged]);
    assert_eq!(s.device_display_name(&phone), "abababab");
    s.append_members(std::slice::from_ref(&e1)).unwrap();
    assert_eq!(s.membership_log().unwrap(), vec![e1]);
}
