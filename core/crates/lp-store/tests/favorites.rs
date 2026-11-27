//! Favorites: every kind (text, link, code, image, video, file) through create, edit, pin,
//! move, tag, delete, restore and purge, plus the validation and no-op rules of each call.

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, FavoriteKind, RecordId};
use lp_store::{CollectionFilter, ListQuery, LocalState, NewText, Profile};

fn tags(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

fn new_text(kind: FavoriteKind, title: Option<&str>, body: &str) -> NewText {
    NewText {
        kind,
        title: title.map(str::to_string),
        body: body.to_string(),
        collection: None,
        tags: Vec::new(),
    }
}

// ---------------------------------------------------------------------------------------
// Kind matrix
// ---------------------------------------------------------------------------------------

#[test]
fn create_each_kind_stores_exact_summary_and_detail() {
    // Case: one favorite of each kind in a fresh library (text kinds via create_text with no
    // title, file kinds via import_file with no title).
    // Expected: the summary and detail fields listed below, exactly; one change-log entry;
    // exactly one LibraryChanged event.
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
        let m = make_favorite(&s, src.path(), kind);
        assert_eq!(
            events.take(),
            vec![CoreEvent::LibraryChanged],
            "{kind:?} events"
        );
        assert_eq!(seq(&s), 1, "{kind:?} seq");

        let d = s.favorite(&m.id).unwrap();
        let sm = &d.summary;
        assert_eq!(sm.id, m.id, "{kind:?}");
        assert_eq!(sm.kind, kind, "{kind:?}");
        assert_eq!(sm.title, m.title, "{kind:?} title");
        assert_eq!(
            sm.excerpt.as_deref(),
            m.body,
            "{kind:?} excerpt (text kinds only)"
        );
        assert_eq!(sm.filename.as_deref(), m.filename, "{kind:?} filename");
        assert_eq!(sm.mime.as_deref(), m.mime, "{kind:?} mime");
        assert_eq!(sm.info, None, "{kind:?} info");
        assert_eq!(sm.collection, None, "{kind:?} collection");
        assert!(!sm.pinned, "{kind:?} pinned");
        assert_eq!(
            sm.byte_size,
            m.bytes.map(|b| b.len() as u64),
            "{kind:?} size"
        );
        assert_eq!(sm.asset, m.bytes.map(sha), "{kind:?} asset hash");
        assert_eq!(sm.thumb, None, "{kind:?} thumb");
        assert_eq!(sm.thumb_path, None, "{kind:?} thumb path");
        assert_eq!(
            sm.local_state,
            if m.bytes.is_some() {
                LocalState::Local
            } else {
                LocalState::None
            },
            "{kind:?} local state"
        );
        assert!(!sm.has_conflict, "{kind:?}");
        assert_eq!(sm.last_change_seq, 1, "{kind:?}");
        assert_eq!(sm.origin_device, s.device_id(), "{kind:?}");
        assert_eq!(sm.created, sm.updated, "{kind:?} created == updated");

        assert_eq!(d.body.as_deref(), m.body, "{kind:?} body");
        assert_eq!(d.notes, "", "{kind:?} notes");
        assert_eq!(d.tags, Vec::<String>::new(), "{kind:?} tags");
        assert_eq!(
            d.file_path,
            m.bytes.map(|b| s.paths().asset(&sha(b))),
            "{kind:?} file path"
        );
        assert!(!d.keep_offline, "{kind:?}");
        assert_eq!(d.deleted_at, None, "{kind:?}");
        assert!(!d.purged, "{kind:?}");
        assert!(d.conflicts.is_empty(), "{kind:?}");
        assert_eq!(d.vv.get(&s.device_id()), 1, "{kind:?} vv");
        assert_eq!(d.vv.0.len(), 1, "{kind:?} vv has one device");
        assert!(!d.team, "{kind:?}");
        if let Some(bytes) = m.bytes {
            assert_eq!(
                std::fs::read(d.file_path.unwrap()).unwrap(),
                bytes,
                "{kind:?} stored bytes"
            );
        }
    }
}

#[test]
fn edit_title_and_notes_works_for_each_kind() {
    // Case: for each kind, change the title to "Renamed" and the notes to "note ✓" in one call.
    // Expected: both values stored; body/file unchanged; seq 1 → 2; the title and notes carry
    // dot 2 while the body and asset keep dot 1; updated > created; one LibraryChanged.
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
        let m = make_favorite(&s, src.path(), kind);
        events.take();
        s.update(&m.id, Some("Renamed"), None, Some("note ✓"))
            .unwrap();
        assert_eq!(events.take(), vec![CoreEvent::LibraryChanged], "{kind:?}");
        let d = s.favorite(&m.id).unwrap();
        assert_eq!(d.summary.title, "Renamed", "{kind:?}");
        assert_eq!(d.notes, "note ✓", "{kind:?}");
        assert_eq!(d.body.as_deref(), m.body, "{kind:?} body untouched");
        assert_eq!(d.summary.asset, m.bytes.map(sha), "{kind:?} file untouched");
        assert_eq!(d.summary.last_change_seq, 2, "{kind:?}");
        assert_eq!(seq(&s), 2, "{kind:?}");
        assert!(d.summary.updated > d.summary.created, "{kind:?}");
        let rec = s.favorite_record(&m.id).unwrap().unwrap();
        assert_eq!(
            (
                rec.title.dot.counter,
                rec.notes.dot.counter,
                rec.body.dot.counter,
                rec.asset.dot.counter
            ),
            (2, 2, 1, 1),
            "{kind:?} dots"
        );
        assert_eq!(rec.vv.get(&s.device_id()), 2, "{kind:?}");
    }
}

#[test]
fn edit_body_is_allowed_for_text_kinds_and_refused_for_files() {
    // Case: for each kind, replace the body with "new body".
    // Expected: text, link, code → body and excerpt become "new body", the title stays as it
    // was (it is not re-derived), seq 2. Image, video, file →
    // Err(Invalid("files have no editable body")), nothing written (seq stays 1, no event).
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
        let m = make_favorite(&s, src.path(), kind);
        events.take();
        let r = s.update(&m.id, None, Some("new body"), None);
        let d = s.favorite(&m.id).unwrap();
        if kind.is_textual() {
            assert_eq!(r, Ok(()), "{kind:?}");
            assert_eq!(d.body.as_deref(), Some("new body"), "{kind:?}");
            assert_eq!(d.summary.excerpt.as_deref(), Some("new body"), "{kind:?}");
            assert_eq!(d.summary.title, m.title, "{kind:?} title kept");
            assert_eq!(seq(&s), 2, "{kind:?}");
            assert_eq!(events.take(), vec![CoreEvent::LibraryChanged], "{kind:?}");
        } else {
            assert_eq!(
                r,
                Err(CoreError::Invalid("files have no editable body".into())),
                "{kind:?}"
            );
            assert_eq!(d.body, None, "{kind:?}");
            assert_eq!(seq(&s), 1, "{kind:?}");
            assert_eq!(events.take(), vec![], "{kind:?} no event");
        }
    }
}

#[test]
fn a_refused_body_edit_also_rolls_back_the_title_given_in_the_same_call() {
    // Case: update(title = "T2", body = "x") on a file favorite (the body part is invalid).
    // Expected: Err(Invalid); the title is still the file name; no change-log entry.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let m = make_favorite(&s, dir.path(), FavoriteKind::File);
    assert_eq!(
        s.update(&m.id, Some("T2"), Some("x"), None),
        Err(CoreError::Invalid("files have no editable body".into()))
    );
    assert_eq!(s.favorite(&m.id).unwrap().summary.title, "report.pdf");
    assert_eq!(seq(&s), 1);
    assert_eq!(change_log_rows(&s), 1);
}

#[test]
fn pin_and_unpin_each_kind() {
    // Case: for each kind, a library with that favorite (created first) and a newer plain
    // note; pin the first, then unpin it.
    // Expected: before pinning the newer note is listed first; while pinned the favorite is
    // first and `pinned` is true (seq 3); after unpinning the newer note is first again
    // (seq 4). Pinning twice writes nothing.
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let m = make_favorite(&s, src.path(), kind);
        let newer = s
            .create_text(FavoriteKind::Text, None, "newer note", None)
            .unwrap();
        assert_eq!(
            ids_of(&s.list(&ListQuery::default()).unwrap()),
            vec![newer, m.id],
            "{kind:?} newest first"
        );
        s.set_pinned(&m.id, true).unwrap();
        assert_eq!(seq(&s), 3, "{kind:?}");
        let l = s.list(&ListQuery::default()).unwrap();
        assert_eq!(ids_of(&l), vec![m.id, newer], "{kind:?} pinned first");
        assert!(l[0].pinned && !l[1].pinned, "{kind:?}");
        s.set_pinned(&m.id, true).unwrap();
        assert_eq!(seq(&s), 3, "{kind:?} pinning again is a no-op");
        s.set_pinned(&m.id, false).unwrap();
        assert_eq!(seq(&s), 4, "{kind:?}");
        assert_eq!(
            ids_of(&s.list(&ListQuery::default()).unwrap()),
            vec![newer, m.id],
            "{kind:?} unpinned"
        );
        s.set_pinned(&m.id, false).unwrap();
        assert_eq!(seq(&s), 4, "{kind:?} unpinning again is a no-op");
    }
}

#[test]
fn move_each_kind_between_collections_and_unsorted() {
    // Case: for each kind, move the favorite Unsorted → A → B → Unsorted, then to Unsorted again.
    // Expected: `collection` follows each move; the collection counts are (A,B) = (1,0),
    // (0,1), (0,0); the sidebar "unsorted" count is 0, 0, 1; the last move writes nothing.
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let a = s.create_collection("A", None).unwrap();
        let b = s.create_collection("B", None).unwrap();
        let m = make_favorite(&s, src.path(), kind);
        let counts = |s: &lp_store::Store| -> (u64, u64) {
            let c = s.collections().unwrap();
            (
                c.iter().find(|c| c.id == a).unwrap().count,
                c.iter().find(|c| c.id == b).unwrap().count,
            )
        };
        assert_eq!(s.library_counts().unwrap().unsorted, 1, "{kind:?}");

        s.move_to(&[m.id], Some(a)).unwrap();
        assert_eq!(
            s.favorite(&m.id).unwrap().summary.collection,
            Some(a),
            "{kind:?}"
        );
        assert_eq!(counts(&s), (1, 0), "{kind:?}");
        assert_eq!(s.library_counts().unwrap().unsorted, 0, "{kind:?}");

        s.move_to(&[m.id], Some(b)).unwrap();
        assert_eq!(
            s.favorite(&m.id).unwrap().summary.collection,
            Some(b),
            "{kind:?}"
        );
        assert_eq!(counts(&s), (0, 1), "{kind:?}");

        s.move_to(&[m.id], None).unwrap();
        assert_eq!(
            s.favorite(&m.id).unwrap().summary.collection,
            None,
            "{kind:?}"
        );
        assert_eq!(counts(&s), (0, 0), "{kind:?}");
        assert_eq!(s.library_counts().unwrap().unsorted, 1, "{kind:?}");

        let before = seq(&s);
        s.move_to(&[m.id], None).unwrap();
        assert_eq!(
            seq(&s),
            before,
            "{kind:?} moving to where it is writes nothing"
        );
    }
}

#[test]
fn tag_each_kind() {
    // Case: for each kind, set tags ["b", "a"], then ["a", "c"], then [].
    // Expected: tags read back sorted: ["a","b"], then ["a","c"], then none; one change-log
    // entry per call (seq 2, 3, 4).
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let m = make_favorite(&s, src.path(), kind);
        s.set_tags(&m.id, &tags(&["b", "a"])).unwrap();
        assert_eq!(
            s.favorite(&m.id).unwrap().tags,
            tags(&["a", "b"]),
            "{kind:?}"
        );
        assert_eq!(seq(&s), 2, "{kind:?}");
        s.set_tags(&m.id, &tags(&["a", "c"])).unwrap();
        assert_eq!(
            s.favorite(&m.id).unwrap().tags,
            tags(&["a", "c"]),
            "{kind:?}"
        );
        assert_eq!(seq(&s), 3, "{kind:?}");
        s.set_tags(&m.id, &[]).unwrap();
        assert_eq!(s.favorite(&m.id).unwrap().tags, tags(&[]), "{kind:?}");
        assert_eq!(seq(&s), 4, "{kind:?}");
    }
}

#[test]
fn delete_restore_each_kind_keeps_everything() {
    // Case: for each kind: give the favorite a title, notes, tags, a pin and a collection;
    // delete it; restore it.
    // Expected: while deleted it is not in the list or the search, the counts are
    // all=0 / trash=1, the file (if any) is still on disk and `deleted_at` is set. After the
    // restore every field is as before the delete and `deleted_at` is None.
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let c = s.create_collection("Keep", None).unwrap();
        let m = make_favorite(&s, src.path(), kind);
        s.update(&m.id, Some("Findable title"), None, Some("my notes"))
            .unwrap();
        s.set_tags(&m.id, &tags(&["t1", "t2"])).unwrap();
        s.set_pinned(&m.id, true).unwrap();
        s.move_to(&[m.id], Some(c)).unwrap();
        let before = s.favorite(&m.id).unwrap();

        s.delete(&[m.id]).unwrap();
        assert!(
            s.list(&ListQuery::default()).unwrap().is_empty(),
            "{kind:?}"
        );
        assert!(s.search("Findable", 10).unwrap().is_empty(), "{kind:?}");
        let counts = s.library_counts().unwrap();
        assert_eq!(
            (counts.all, counts.unsorted, counts.trash),
            (0, 0, 1),
            "{kind:?}"
        );
        let trashed = s.favorite(&m.id).unwrap();
        assert!(trashed.deleted_at.is_some(), "{kind:?}");
        assert!(!trashed.purged, "{kind:?}");
        if let Some(bytes) = m.bytes {
            assert_eq!(
                s.file_path(&sha(bytes)),
                Some(s.paths().asset(&sha(bytes))),
                "{kind:?} file kept while in Recently Deleted"
            );
        }

        s.restore(&[m.id]).unwrap();
        let after = s.favorite(&m.id).unwrap();
        assert_eq!(after.deleted_at, None, "{kind:?}");
        assert_eq!(after.summary.title, "Findable title", "{kind:?}");
        assert_eq!(after.notes, "my notes", "{kind:?}");
        assert_eq!(after.tags, tags(&["t1", "t2"]), "{kind:?}");
        assert!(after.summary.pinned, "{kind:?}");
        assert_eq!(after.summary.collection, Some(c), "{kind:?}");
        assert_eq!(after.body, before.body, "{kind:?}");
        assert_eq!(after.summary.asset, before.summary.asset, "{kind:?}");
        assert_eq!(after.file_path, before.file_path, "{kind:?}");
        assert_eq!(
            ids_of(&s.search("Findable", 10).unwrap()),
            vec![m.id],
            "{kind:?} searchable again"
        );
        let counts = s.library_counts().unwrap();
        assert_eq!(
            (counts.all, counts.unsorted, counts.trash),
            (1, 0, 0),
            "{kind:?}"
        );
    }
}

#[test]
fn purge_each_kind_leaves_an_empty_tombstone_and_removes_the_file() {
    // Case: for each kind: favorite with notes, tags, pin and collection; delete; purge.
    // Expected: the record stays as a tombstone: purged = true, title "", body None, asset
    // None, notes "", collection None, pinned false, no tags, `deleted` still set, version
    // vector kept and advanced. It is in no list, no search and not in Recently Deleted; the
    // counts are (live, trashed, purged) = (0, 0, 1); the file is gone from assets/.
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let c = s.create_collection("Keep", None).unwrap();
        let m = make_favorite(&s, src.path(), kind);
        s.update(&m.id, Some("Findable title"), None, Some("my notes"))
            .unwrap();
        s.set_tags(&m.id, &tags(&["t1"])).unwrap();
        s.set_pinned(&m.id, true).unwrap();
        s.move_to(&[m.id], Some(c)).unwrap();
        s.delete(&[m.id]).unwrap();
        let vv_before = s.favorite_record(&m.id).unwrap().unwrap().vv;
        s.purge(&[m.id]).unwrap();

        let rec = s.favorite_record(&m.id).unwrap().unwrap();
        assert!(rec.purged, "{kind:?}");
        assert_eq!(rec.kind, kind, "{kind:?} kind kept");
        assert_eq!(rec.title.value, "", "{kind:?}");
        assert_eq!(rec.body.value, None, "{kind:?}");
        assert_eq!(rec.asset.value, None, "{kind:?}");
        assert_eq!(rec.notes.value, "", "{kind:?}");
        assert_eq!(rec.collection.value, None, "{kind:?}");
        assert!(!rec.pinned.value, "{kind:?}");
        assert!(rec.tags.0.is_empty(), "{kind:?}");
        assert!(rec.deleted.value.is_some(), "{kind:?}");
        assert_eq!(
            rec.vv.get(&s.device_id()),
            vv_before.get(&s.device_id()) + 1,
            "{kind:?} one more write"
        );

        assert!(
            s.list(&ListQuery::default()).unwrap().is_empty(),
            "{kind:?}"
        );
        assert!(s.search("Findable", 10).unwrap().is_empty(), "{kind:?}");
        assert!(s.trash(lp_model::wall_ms()).unwrap().is_empty(), "{kind:?}");
        assert_eq!(s.favorite_state_counts().unwrap(), (0, 0, 1), "{kind:?}");
        assert_eq!(s.collections().unwrap()[0].count, 0, "{kind:?}");
        assert_eq!(count_files(&s.paths().assets), 0, "{kind:?} file released");
        // The detail call still answers for a tombstone, with everything empty.
        let d = s.favorite(&m.id).unwrap();
        assert!(d.purged, "{kind:?}");
        assert_eq!(
            (d.summary.title.as_str(), d.body, d.file_path),
            ("", None, None),
            "{kind:?}"
        );
        assert_eq!(d.summary.local_state, LocalState::None, "{kind:?}");
    }
}

#[test]
fn edits_while_in_recently_deleted_per_operation() {
    // Case: a trashed text favorite; then update, set_tags, set_pinned, move_to are applied.
    // Characterization: Recently Deleted items stay editable records (a later restore brings
    // the edited values back); only purged tombstones refuse edits.
    // Expected: every call succeeds and is visible after restore.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    let id = s
        .create_text(FavoriteKind::Text, Some("T"), "body", None)
        .unwrap();
    s.delete(&[id]).unwrap();
    s.update(&id, Some("T2"), Some("body2"), Some("n")).unwrap();
    s.set_tags(&id, &tags(&["x"])).unwrap();
    s.set_pinned(&id, true).unwrap();
    s.move_to(&[id], Some(c)).unwrap();
    assert!(s.list(&ListQuery::default()).unwrap().is_empty());
    s.restore(&[id]).unwrap();
    let d = s.favorite(&id).unwrap();
    assert_eq!(
        (
            d.summary.title.as_str(),
            d.body.as_deref(),
            d.notes.as_str(),
            d.tags,
            d.summary.pinned,
            d.summary.collection
        ),
        ("T2", Some("body2"), "n", tags(&["x"]), true, Some(c))
    );
}

#[test]
fn edits_of_a_purged_tombstone_per_operation() {
    // Case: a purged favorite; every edit call is tried on it.
    // Expected: update → Err(NotFound); set_pinned, move_to, delete, restore, purge → Ok and
    // nothing written (the change log does not grow); the record stays a tombstone.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    let id = s
        .create_text(FavoriteKind::Text, None, "body", None)
        .unwrap();
    s.delete(&[id]).unwrap();
    s.purge(&[id]).unwrap();
    let before = seq(&s);
    assert_eq!(
        s.update(&id, Some("x"), None, None),
        Err(CoreError::NotFound(format!("favorite {id}")))
    );
    assert_eq!(s.set_pinned(&id, true), Ok(()));
    assert_eq!(s.move_to(&[id], Some(c)), Ok(()));
    assert_eq!(s.delete(&[id]), Ok(()));
    assert_eq!(s.restore(&[id]), Ok(()));
    assert_eq!(s.purge(&[id]), Ok(()));
    assert_eq!(seq(&s), before);
    let rec = s.favorite_record(&id).unwrap().unwrap();
    assert!(rec.purged && !rec.pinned.value && rec.collection.value.is_none());
}

#[test]
fn every_call_on_an_unknown_id_is_not_found() {
    // Case: an id that was never stored, passed to each favorite call.
    // Expected: Err(NotFound("favorite <id>")) from favorite, update, set_tags, set_pinned,
    // move_to, delete, restore, purge; Ok(None) from favorite_record and last_change_seq;
    // drop_tombstones returns 0. Nothing is written.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = RecordId::new();
    let nf = Err(CoreError::NotFound(format!("favorite {id}")));
    assert_eq!(s.favorite(&id).map(|_| ()), nf);
    assert_eq!(s.update(&id, Some("x"), None, None), nf);
    assert_eq!(s.set_tags(&id, &tags(&["x"])), nf);
    assert_eq!(s.set_pinned(&id, true), nf);
    assert_eq!(s.move_to(&[id], None), nf);
    assert_eq!(s.delete(&[id]), nf);
    assert_eq!(s.restore(&[id]), nf);
    assert_eq!(s.purge(&[id]), nf);
    assert_eq!(s.favorite_record(&id).unwrap(), None);
    assert_eq!(s.last_change_seq(&id).unwrap(), None);
    assert_eq!(s.drop_tombstones(&[id]).unwrap(), 0);
    assert_eq!(seq(&s), 0);
}

// ---------------------------------------------------------------------------------------
// create_text / create_texts
// ---------------------------------------------------------------------------------------

#[test]
fn create_text_title_rules() {
    // Case: create_text with each title argument below and the body "First line\nsecond".
    // Expected: a non-blank title is stored trimmed; a missing, empty or blank title falls back
    // to the first line of the body.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rows: [(&str, Option<&str>, &str); 6] = [
        ("no title", None, "First line"),
        ("empty title", Some(""), "First line"),
        ("blank title", Some("  \t "), "First line"),
        ("plain title", Some("Mine"), "Mine"),
        ("title is trimmed", Some("  Mine  "), "Mine"),
        ("unicode title", Some("购物清单 🛒"), "购物清单 🛒"),
    ];
    for (label, title, want) in rows {
        let id = s
            .create_text(FavoriteKind::Text, title, "First line\nsecond", None)
            .unwrap();
        assert_eq!(s.favorite(&id).unwrap().summary.title, want, "{label}");
    }
}

#[test]
fn create_text_keeps_the_body_verbatim() {
    // Case: bodies with leading/trailing whitespace, CRLF, tabs, emoji and 10,000 characters.
    // Expected: favorite().body returns exactly the bytes given (no trimming).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let long = "长文本 long text ".repeat(1000);
    for body in [
        "  padded  \n",
        "a\r\nb\r\n",
        "\tindented",
        "🎉🎉",
        long.as_str(),
    ] {
        let id = s.create_text(FavoriteKind::Text, None, body, None).unwrap();
        assert_eq!(s.favorite(&id).unwrap().body.as_deref(), Some(body));
    }
}

#[test]
fn excerpt_is_the_first_200_characters_of_the_body() {
    // Case: bodies of 199, 200 and 201 ASCII characters and of 250 Chinese characters.
    // Expected: the excerpt is the whole body up to 200 characters, otherwise exactly the first
    // 200 characters (counted in characters, not bytes).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for (label, body, want_chars) in [
        ("199", "a".repeat(199), 199usize),
        ("200", "a".repeat(200), 200),
        ("201", "a".repeat(201), 200),
        ("250 Chinese", "字".repeat(250), 200),
    ] {
        let id = s
            .create_text(FavoriteKind::Text, None, &body, None)
            .unwrap();
        let ex = s.favorite(&id).unwrap().summary.excerpt.unwrap();
        assert_eq!(ex.chars().count(), want_chars, "{label}");
        assert!(body.starts_with(&ex), "{label}");
    }
}

#[test]
fn create_text_rejects_empty_bodies_and_file_kinds() {
    // Case: empty / whitespace-only bodies for each text kind; any body for a file kind.
    // Expected: Err(Invalid("empty favorite")) and Err(Invalid("not a textual kind")); the
    // library stays empty and the change log is untouched.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    for kind in [FavoriteKind::Text, FavoriteKind::Link, FavoriteKind::Code] {
        for body in ["", " ", "\n\t \r\n", "\u{3000}"] {
            assert_eq!(
                s.create_text(kind, Some("title"), body, None),
                Err(CoreError::Invalid("empty favorite".into())),
                "{kind:?} {body:?}"
            );
        }
    }
    for kind in [FavoriteKind::Image, FavoriteKind::Video, FavoriteKind::File] {
        assert_eq!(
            s.create_text(kind, None, "x", None),
            Err(CoreError::Invalid("not a textual kind".into())),
            "{kind:?}"
        );
    }
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(seq(&s), 0);
    assert_eq!(events.take(), vec![]);
}

#[test]
fn create_text_into_missing_or_deleted_collection_is_not_found() {
    // Case: create_text into a collection id that never existed, and into a deleted collection.
    // Expected: Err(NotFound("collection <id>")) both times; no favorite is created.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ghost = RecordId::new();
    assert_eq!(
        s.create_text(FavoriteKind::Text, None, "x", Some(ghost)),
        Err(CoreError::NotFound(format!("collection {ghost}")))
    );
    let c = s.create_collection("Gone", None).unwrap();
    s.delete_collection(&c, false).unwrap();
    assert_eq!(
        s.create_text(FavoriteKind::Text, None, "x", Some(c)),
        Err(CoreError::NotFound(format!("collection {c}")))
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
}

#[test]
fn create_texts_batch_creates_all_in_order_with_cleaned_tags() {
    // Case: a batch of three items (text with tags [" #a ", "b", "a"], link, code) in one call.
    // Expected: three ids in input order; one change-log entry each (seq 3); one LibraryChanged
    // event for the whole batch; the first item's tags are ["a", "b"]; the list shows them
    // newest first (reverse input order).
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    let mut first = new_text(FavoriteKind::Text, None, "one");
    first.tags = tags(&[" #a ", "b", "a"]);
    let ids = s
        .create_texts(&[
            first,
            new_text(FavoriteKind::Link, Some("L"), "https://example.com"),
            new_text(FavoriteKind::Code, None, "x = 1"),
        ])
        .unwrap();
    assert_eq!(ids.len(), 3);
    assert_eq!(seq(&s), 3);
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged]);
    assert_eq!(s.favorite(&ids[0]).unwrap().tags, tags(&["a", "b"]));
    let l = s.list(&ListQuery::default()).unwrap();
    assert_eq!(ids_of(&l), vec![ids[2], ids[1], ids[0]]);
    assert_eq!(
        l.iter().map(|f| f.kind).collect::<Vec<_>>(),
        vec![FavoriteKind::Code, FavoriteKind::Link, FavoriteKind::Text]
    );
    assert_eq!(titles_of(&l), vec!["x = 1", "L", "one"]);
}

#[test]
fn create_texts_with_one_bad_item_creates_nothing() {
    // Case: batches whose 2nd of 3 items is invalid: (a) empty body, (b) file kind,
    // (c) unknown collection.
    // Expected: (a) Invalid("empty favorite"), (b) Invalid("not a textual kind"),
    // (c) NotFound; in every case no favorite exists and the change log is empty.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ok = || new_text(FavoriteKind::Text, None, "fine");
    let ghost = RecordId::new();
    let mut in_ghost = ok();
    in_ghost.collection = Some(ghost);
    let rows = [
        (
            "empty body",
            new_text(FavoriteKind::Text, None, "  "),
            CoreError::Invalid("empty favorite".into()),
        ),
        (
            "file kind",
            new_text(FavoriteKind::Image, None, "x"),
            CoreError::Invalid("not a textual kind".into()),
        ),
        (
            "unknown collection",
            in_ghost,
            CoreError::NotFound(format!("collection {ghost}")),
        ),
    ];
    for (label, bad, want) in rows {
        assert_eq!(s.create_texts(&[ok(), bad, ok()]), Err(want), "{label}");
        assert_eq!(s.library_counts().unwrap().all, 0, "{label}");
        assert_eq!(seq(&s), 0, "{label}");
        assert_eq!(change_log_rows(&s), 0, "{label}");
    }
}

#[test]
fn create_texts_with_an_empty_batch_is_a_no_op() {
    // Case: create_texts(&[]).
    // Expected: Ok(empty list); nothing written; no event.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    assert_eq!(s.create_texts(&[]), Ok(Vec::new()));
    assert_eq!(seq(&s), 0);
    assert_eq!(events.take(), vec![]);
}

// ---------------------------------------------------------------------------------------
// update
// ---------------------------------------------------------------------------------------

#[test]
fn update_field_combinations() {
    // Case: a text favorite (title "T", body "B", notes ""); each row applies one update call
    // to a fresh copy.
    // Expected: the (title, body, notes) triple in the row afterwards, and whether a
    // change-log entry was written.
    type Row<'a> = (
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
        (&'a str, &'a str, &'a str),
        bool,
    );
    let rows: [Row; 10] = [
        ("nothing given", None, None, None, ("T", "B", ""), false),
        ("same title", Some("T"), None, None, ("T", "B", ""), false),
        ("same body", None, Some("B"), None, ("T", "B", ""), false),
        ("same notes", None, None, Some(""), ("T", "B", ""), false),
        (
            "all same",
            Some("T"),
            Some("B"),
            Some(""),
            ("T", "B", ""),
            false,
        ),
        ("title only", Some("T2"), None, None, ("T2", "B", ""), true),
        ("body only", None, Some("B2"), None, ("T", "B2", ""), true),
        ("notes only", None, None, Some("N"), ("T", "B", "N"), true),
        (
            "all three",
            Some("T2"),
            Some("B2"),
            Some("N"),
            ("T2", "B2", "N"),
            true,
        ),
        (
            "unicode everywhere",
            Some("标题 😀"),
            Some("正文\n第二行"),
            Some("备注"),
            ("标题 😀", "正文\n第二行", "备注"),
            true,
        ),
    ];
    for (label, title, body, notes, want, writes) in rows {
        let dir = tempfile::tempdir().unwrap();
        let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
        let id = s
            .create_text(FavoriteKind::Text, Some("T"), "B", None)
            .unwrap();
        events.take();
        s.update(&id, title, body, notes).unwrap();
        let d = s.favorite(&id).unwrap();
        assert_eq!(
            (
                d.summary.title.as_str(),
                d.body.as_deref().unwrap(),
                d.notes.as_str()
            ),
            want,
            "{label}"
        );
        assert_eq!(seq(&s), if writes { 2 } else { 1 }, "{label} seq");
        assert_eq!(
            events.take(),
            if writes {
                vec![CoreEvent::LibraryChanged]
            } else {
                vec![]
            },
            "{label} events"
        );
    }
}

#[test]
fn update_refuses_a_blank_body_and_changes_nothing() {
    // Case: update with body "", " " and "\n\t" (with a new title in the same call).
    // Expected: Err(Invalid("empty favorite")); title and body unchanged; nothing written.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .create_text(FavoriteKind::Text, Some("T"), "B", None)
        .unwrap();
    for body in ["", " ", "\n\t"] {
        assert_eq!(
            s.update(&id, Some("other"), Some(body), None),
            Err(CoreError::Invalid("empty favorite".into())),
            "{body:?}"
        );
    }
    let d = s.favorite(&id).unwrap();
    assert_eq!(
        (d.summary.title.as_str(), d.body.as_deref()),
        ("T", Some("B"))
    );
    assert_eq!(seq(&s), 1);
}

#[test]
fn update_stores_the_title_exactly_as_given() {
    // Case: update the title to "  spaced  " and then to "".
    // Characterization: unlike create_text, update does not trim or re-derive the title; the
    // apps validate it before calling (lp-ffi passes it through unchanged).
    // Expected: the title is stored verbatim both times.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .create_text(FavoriteKind::Text, Some("T"), "B", None)
        .unwrap();
    s.update(&id, Some("  spaced  "), None, None).unwrap();
    assert_eq!(s.favorite(&id).unwrap().summary.title, "  spaced  ");
    s.update(&id, Some(""), None, None).unwrap();
    assert_eq!(s.favorite(&id).unwrap().summary.title, "");
}

#[test]
fn a_no_op_edit_leaves_the_record_byte_for_byte_identical() {
    // Case: after creating a favorite, call update / set_tags / set_pinned / move_to / restore /
    // purge with values that change nothing.
    // Expected: the stored record (including its version vector) is identical before and
    // after, and the change log has still one row.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .create_text(FavoriteKind::Text, Some("T"), "B", None)
        .unwrap();
    let before = s.favorite_record(&id).unwrap().unwrap();
    s.update(&id, Some("T"), Some("B"), Some("")).unwrap();
    s.set_tags(&id, &[]).unwrap();
    s.set_pinned(&id, false).unwrap();
    s.move_to(&[id], None).unwrap();
    s.restore(&[id]).unwrap();
    s.purge(&[id]).unwrap();
    assert_eq!(s.favorite_record(&id).unwrap().unwrap(), before);
    assert_eq!(change_log_rows(&s), 1);
}

// ---------------------------------------------------------------------------------------
// Tags
// ---------------------------------------------------------------------------------------

#[test]
fn set_tags_cleans_input() {
    // Case: set_tags with messy input (see labels).
    // Expected: the stored tags, sorted by code point, as listed.
    let rows: [(&str, Vec<String>, Vec<String>); 8] = [
        (
            "trim and hash",
            tags(&[" #work ", "home"]),
            tags(&["home", "work"]),
        ),
        ("duplicates collapse", tags(&["a", "a", "#a"]), tags(&["a"])),
        (
            "blank entries dropped",
            tags(&["", "  ", "#", "x"]),
            tags(&["x"]),
        ),
        (
            "case is significant",
            tags(&["Work", "work"]),
            tags(&["Work", "work"]),
        ),
        ("Chinese", tags(&["客户", "#销售"]), tags(&["客户", "销售"])),
        ("emoji", tags(&["🔥", "✅"]), tags(&["✅", "🔥"])),
        ("inner space kept", tags(&["to do"]), tags(&["to do"])),
        ("all blank means no tags", tags(&[" ", "#"]), tags(&[])),
    ];
    for (label, input, want) in rows {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
        s.set_tags(&id, &input).unwrap();
        assert_eq!(s.favorite(&id).unwrap().tags, want, "{label}");
    }
}

#[test]
fn set_tags_same_set_in_any_order_writes_nothing() {
    // Case: tags ["a","b"] are set; then set again as ["b","a"], ["#a"," b "] and ["a","b","a"].
    // Expected: no further change-log entry (seq stays 2) and no event.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    s.set_tags(&id, &tags(&["a", "b"])).unwrap();
    events.take();
    for again in [
        tags(&["b", "a"]),
        tags(&["#a", " b "]),
        tags(&["a", "b", "a"]),
    ] {
        s.set_tags(&id, &again).unwrap();
        assert_eq!(seq(&s), 2, "{again:?}");
    }
    assert_eq!(events.take(), vec![]);
}

#[test]
fn a_removed_tag_can_be_added_again() {
    // Case: add "a", remove it, add it again, remove it again.
    // Expected: tags are ["a"], [], ["a"], [] after the four calls (a re-add is not hidden by
    // the earlier removal).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    for (i, want) in [tags(&["a"]), tags(&[]), tags(&["a"]), tags(&[])]
        .into_iter()
        .enumerate()
    {
        s.set_tags(&id, &want).unwrap();
        assert_eq!(s.favorite(&id).unwrap().tags, want, "step {i}");
    }
    assert_eq!(seq(&s), 5);
}

#[test]
fn renaming_a_tag_is_remove_plus_add_in_one_edit() {
    // Case: tags ["old", "keep"] → ["new", "keep"] (how the apps rename a tag).
    // Expected: tags are ["keep", "new"]; one change-log entry for the rename; searching the
    // old name finds nothing, the new name finds the favorite.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    s.set_tags(&id, &tags(&["oldname", "keep"])).unwrap();
    let before = seq(&s);
    s.set_tags(&id, &tags(&["newname", "keep"])).unwrap();
    assert_eq!(seq(&s), before + 1);
    assert_eq!(s.favorite(&id).unwrap().tags, tags(&["keep", "newname"]));
    assert!(s.search("oldname", 10).unwrap().is_empty());
    assert_eq!(ids_of(&s.search("newname", 10).unwrap()), vec![id]);
}

#[test]
fn many_tags_and_a_very_long_tag_round_trip() {
    // Case: 200 distinct tags, one of them 500 characters long.
    // Expected: all 200 come back (sorted), including the long one unchanged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    let mut input: Vec<String> = (0..199).map(|i| format!("tag{i:03}")).collect();
    input.push("z".repeat(500));
    s.set_tags(&id, &input).unwrap();
    let mut want = input.clone();
    want.sort();
    assert_eq!(s.favorite(&id).unwrap().tags, want);
}

// ---------------------------------------------------------------------------------------
// Batches, ordering, counters
// ---------------------------------------------------------------------------------------

#[test]
fn batch_delete_restore_purge_with_mixed_states() {
    // Case: favorites a (live), b (already in trash), c (purged). delete([a,b,c]); then
    // restore([a,b,c]); then delete([a]) and purge([a,b,c]).
    // Expected: delete trashes only a (b and c unchanged) → 1 new change; restore brings back
    // a and b, c stays purged → 2 changes; purge affects only a (b is live) → 2 changes
    // (delete a + purge a). Final states: a purged, b live, c purged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_text(FavoriteKind::Text, None, "a", None).unwrap();
    let b = s.create_text(FavoriteKind::Text, None, "b", None).unwrap();
    let c = s.create_text(FavoriteKind::Text, None, "c", None).unwrap();
    s.delete(&[b, c]).unwrap();
    s.purge(&[c]).unwrap();
    assert_eq!(s.favorite_state_counts().unwrap(), (1, 1, 1));

    let n = seq(&s);
    s.delete(&[a, b, c]).unwrap();
    assert_eq!(seq(&s), n + 1);
    assert_eq!(s.favorite_state_counts().unwrap(), (0, 2, 1));

    s.restore(&[a, b, c]).unwrap();
    assert_eq!(seq(&s), n + 3);
    assert_eq!(s.favorite_state_counts().unwrap(), (2, 0, 1));

    s.delete(&[a]).unwrap();
    s.purge(&[a, b, c]).unwrap();
    assert_eq!(seq(&s), n + 5);
    assert_eq!(s.favorite_state_counts().unwrap(), (1, 0, 2));
    assert!(s.favorite_record(&a).unwrap().unwrap().purged);
    assert!(s.favorite_record(&b).unwrap().unwrap().is_live());
    assert!(s.favorite_record(&c).unwrap().unwrap().purged);
}

#[test]
fn a_batch_with_an_unknown_id_rolls_back_completely() {
    // Case: delete([a, unknown]), then restore / purge / move_to with the same shape.
    // Expected: each returns NotFound for the unknown id and leaves a exactly as it was
    // (the change log does not grow).
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    let a = s.create_text(FavoriteKind::Text, None, "a", None).unwrap();
    let ghost = RecordId::new();
    let nf = Err(CoreError::NotFound(format!("favorite {ghost}")));
    events.take();

    assert_eq!(s.delete(&[a, ghost]), nf);
    assert!(s.favorite_record(&a).unwrap().unwrap().is_live());
    s.delete(&[a]).unwrap();
    let n = seq(&s);
    events.take();
    assert_eq!(s.restore(&[a, ghost]), nf);
    assert_eq!(s.purge(&[a, ghost]), nf);
    assert_eq!(s.move_to(&[a, ghost], None), nf);
    assert!(s.favorite_record(&a).unwrap().unwrap().in_trash());
    assert_eq!(seq(&s), n);
    assert_eq!(events.take(), vec![], "a rolled-back edit emits nothing");
}

#[test]
fn empty_id_lists_are_no_ops() {
    // Case: delete, restore, purge, move_to and drop_tombstones with an empty id list.
    // Expected: Ok (0 for drop_tombstones); nothing written; no event.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    assert_eq!(s.delete(&[]), Ok(()));
    assert_eq!(s.restore(&[]), Ok(()));
    assert_eq!(s.purge(&[]), Ok(()));
    assert_eq!(s.move_to(&[], None), Ok(()));
    assert_eq!(s.drop_tombstones(&[]), Ok(0));
    assert_eq!(seq(&s), 0);
    assert_eq!(events.take(), vec![]);
}

#[test]
fn the_same_id_twice_in_one_batch_is_applied_once() {
    // Case: delete([a, a]) and then purge([a, a]).
    // Expected: one change-log entry per call (the second mention is a no-op).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_text(FavoriteKind::Text, None, "a", None).unwrap();
    s.delete(&[a, a]).unwrap();
    assert_eq!(seq(&s), 2);
    s.purge(&[a, a]).unwrap();
    assert_eq!(seq(&s), 3);
}

#[test]
fn move_to_missing_or_deleted_collection_moves_nothing() {
    // Case: move a favorite into an unknown collection and into a deleted one.
    // Expected: Err(NotFound("collection <id>")); the favorite stays in Unsorted.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_text(FavoriteKind::Text, None, "a", None).unwrap();
    let ghost = RecordId::new();
    assert_eq!(
        s.move_to(&[a], Some(ghost)),
        Err(CoreError::NotFound(format!("collection {ghost}")))
    );
    let c = s.create_collection("C", None).unwrap();
    s.delete_collection(&c, false).unwrap();
    assert_eq!(
        s.move_to(&[a], Some(c)),
        Err(CoreError::NotFound(format!("collection {c}")))
    );
    assert_eq!(s.favorite(&a).unwrap().summary.collection, None);
}

#[test]
fn list_order_is_pinned_first_then_newest_created() {
    // Case: five notes n0..n4 created in order; n1 and n3 pinned (n1 pinned last); n0 edited last.
    // Expected: [n3, n1, n4, n2, n0]: pinned ones first, each group newest *created* first;
    // neither the time of pinning nor a later edit reorders anything.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let n: Vec<RecordId> = (0..5)
        .map(|i| {
            s.create_text(FavoriteKind::Text, None, &format!("note {i}"), None)
                .unwrap()
        })
        .collect();
    s.set_pinned(&n[3], true).unwrap();
    s.set_pinned(&n[1], true).unwrap();
    s.update(&n[0], Some("edited last"), None, None).unwrap();
    assert_eq!(
        ids_of(&s.list(&ListQuery::default()).unwrap()),
        vec![n[3], n[1], n[4], n[2], n[0]]
    );
}

#[test]
fn library_counts_follow_every_state() {
    // Case: 3 unsorted + 2 in a collection; then one unsorted is trashed, one in the
    // collection is trashed and purged.
    // Expected: (all, unsorted, trash) = (5,3,0) → (3,2,1); state counts (live, trashed,
    // purged) = (3,1,1); the collection's count is 1.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("C", None).unwrap();
    let u: Vec<RecordId> = (0..3)
        .map(|i| {
            s.create_text(FavoriteKind::Text, None, &format!("u{i}"), None)
                .unwrap()
        })
        .collect();
    let k: Vec<RecordId> = (0..2)
        .map(|i| {
            s.create_text(FavoriteKind::Text, None, &format!("k{i}"), Some(c))
                .unwrap()
        })
        .collect();
    let counts = |s: &lp_store::Store| {
        let c = s.library_counts().unwrap();
        (c.all, c.unsorted, c.trash)
    };
    assert_eq!(counts(&s), (5, 3, 0));
    s.delete(&[u[0], k[0]]).unwrap();
    s.purge(&[k[0]]).unwrap();
    assert_eq!(counts(&s), (3, 2, 1));
    assert_eq!(s.favorite_state_counts().unwrap(), (3, 1, 1));
    assert_eq!(s.collections().unwrap()[0].count, 1);
    let in_c = s
        .list(&ListQuery {
            collection: CollectionFilter::In(c),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(ids_of(&in_c), vec![k[1]]);
}

#[test]
fn an_empty_library_reports_zero_everywhere() {
    // Case: a freshly created library.
    // Expected: no favorites, no collections, empty trash, all counters 0, seq 0.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert!(s.list(&ListQuery::default()).unwrap().is_empty());
    assert!(s.collections().unwrap().is_empty());
    assert!(s.trash(0).unwrap().is_empty());
    assert_eq!(
        s.library_counts().unwrap(),
        lp_store::LibraryCounts::default()
    );
    assert_eq!(s.favorite_state_counts().unwrap(), (0, 0, 0));
    assert_eq!(seq(&s), 0);
    assert_eq!(s.count_changes_after(0).unwrap(), 0);
    assert!(s.duplicate_suggestions().unwrap().is_empty());
}

#[test]
fn last_change_seq_and_count_changes_after_track_edits() {
    // Case: a (seq 1), b (seq 2), collection c (seq 3); then a is edited (seq 4).
    // Expected: last_change_seq(a) = 4, (b) = 2; count_changes_after(0) = 3 records,
    // (2) = 2 (c and a), (3) = 1 (a), (4) = 0.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_text(FavoriteKind::Text, None, "a", None).unwrap();
    let b = s.create_text(FavoriteKind::Text, None, "b", None).unwrap();
    s.create_collection("c", None).unwrap();
    s.update(&a, Some("a2"), None, None).unwrap();
    assert_eq!(s.last_change_seq(&a).unwrap(), Some(4));
    assert_eq!(s.last_change_seq(&b).unwrap(), Some(2));
    for (after, want) in [(0u64, 3u64), (1, 3), (2, 2), (3, 1), (4, 0), (99, 0)] {
        assert_eq!(s.count_changes_after(after).unwrap(), want, "after {after}");
    }
}

#[test]
fn stored_columns_match_the_record_for_every_kind() {
    // Case: one favorite per kind with tags ["t1","t2"], pinned, in a collection; the raw
    // `favorite` row is read with a second connection.
    // Expected: each denormalized column equals the value in the record: kind name, title,
    // tags joined by a space, pinned 1, collection id, purged 0, hidden 0, team 0,
    // has_conflict 0, deleted_hlc NULL, origin device, created_hlc; `excerpt` and `dup_key`
    // only for text kinds; file name / MIME / size / hash only for file kinds.
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let c = s.create_collection("C", None).unwrap();
        let m = make_favorite(&s, src.path(), kind);
        s.set_tags(&m.id, &tags(&["t2", "t1"])).unwrap();
        s.set_pinned(&m.id, true).unwrap();
        s.move_to(&[m.id], Some(c)).unwrap();
        let rec = s.favorite_record(&m.id).unwrap().unwrap();
        let conn = raw_library(&s);
        type Row = (
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<i64>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            i64,
            Option<i64>,
            i64,
            i64,
            Vec<u8>,
            String,
            i64,
            i64,
        );
        let row: Row = conn
            .query_row(
                "SELECT kind, title, excerpt, filename, mime, byte_size, asset_hash, collection_id,
                        pinned, deleted_hlc, purged, created_hlc, origin_device, tags, has_conflict,
                        last_change_seq
                 FROM favorite WHERE id = ?1",
                [&m.id.0[..]],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                        r.get(10)?,
                        r.get(11)?,
                        r.get(12)?,
                        r.get(13)?,
                        r.get(14)?,
                        r.get(15)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, kind.as_str(), "{kind:?}");
        assert_eq!(row.1, m.title, "{kind:?}");
        assert_eq!(row.2.as_deref(), m.body, "{kind:?} excerpt");
        assert_eq!(row.3.as_deref(), m.filename, "{kind:?}");
        assert_eq!(row.4.as_deref(), m.mime, "{kind:?}");
        assert_eq!(row.5, m.bytes.map(|b| b.len() as i64), "{kind:?}");
        assert_eq!(row.6, m.bytes.map(|b| sha(b).0.to_vec()), "{kind:?}");
        assert_eq!(row.7, Some(c.0.to_vec()), "{kind:?}");
        assert_eq!(row.8, 1, "{kind:?} pinned");
        assert_eq!(row.9, None, "{kind:?} deleted_hlc");
        assert_eq!(row.10, 0, "{kind:?} purged");
        assert_eq!(row.11, rec.created.0 as i64, "{kind:?}");
        assert_eq!(row.12, s.device_id().0.to_vec(), "{kind:?}");
        assert_eq!(row.13, "t1 t2", "{kind:?} tags");
        assert_eq!(row.14, 0, "{kind:?}");
        assert_eq!(row.15, seq(&s) as i64, "{kind:?} last change");
        type Extra = (Option<Vec<u8>>, i64, i64, Option<Vec<u8>>, Option<i64>);
        let (dup, hidden, team, thumb, thumb_size): Extra = conn
            .query_row(
                "SELECT dup_key, hidden, team, thumb_hash, thumb_size FROM favorite WHERE id = ?1",
                [&m.id.0[..]],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(dup.is_some(), kind.is_textual(), "{kind:?} dup_key");
        assert_eq!(
            (hidden, team, thumb, thumb_size),
            (0, 0, None, None),
            "{kind:?}"
        );
    }
}

#[test]
fn a_row_with_an_unknown_kind_or_odd_blobs_still_reads() {
    // Case: the raw row of a text favorite is altered as a future build or a damaged file
    // might leave it: kind 'audio', a 5-byte collection id, a 3-byte origin device.
    // Expected: list() still returns the row: unknown kind reads as File, the malformed
    // collection id reads as None, the malformed device id as all zeroes; no error.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .create_text(FavoriteKind::Text, Some("Odd"), "body", None)
        .unwrap();
    raw_library(&s)
        .execute(
            "UPDATE favorite SET kind = 'audio', collection_id = x'0102030405', origin_device = x'010203' WHERE id = ?1",
            [&id.0[..]],
        )
        .unwrap();
    let l = s.list(&ListQuery::default()).unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].kind, FavoriteKind::File);
    assert_eq!(l[0].collection, None);
    assert_eq!(l[0].origin_device, lp_model::DeviceId([0; 16]));
    assert_eq!(l[0].title, "Odd");
}

#[test]
fn a_damaged_record_blob_is_an_error_not_a_panic() {
    // Case: the CBOR `rec` blob of a favorite is overwritten with garbage.
    // Expected: favorite() and favorite_record() return an error (no panic); list(), which
    // reads only the columns, still shows the row.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .create_text(FavoriteKind::Text, Some("Damaged"), "body", None)
        .unwrap();
    raw_library(&s)
        .execute(
            "UPDATE favorite SET rec = x'ff00ff00' WHERE id = ?1",
            [&id.0[..]],
        )
        .unwrap();
    assert!(s.favorite(&id).is_err());
    assert!(s.favorite_record(&id).is_err());
    assert_eq!(
        titles_of(&s.list(&ListQuery::default()).unwrap()),
        vec!["Damaged"]
    );
}

#[test]
fn large_sizes_and_unicode_file_names_round_trip_through_the_columns() {
    // Case: a synced file record of 5 GiB named "年度报告 📊 final.pdf" with display info
    // "12 pages" and a thumbnail of 2,345 bytes.
    // Expected: the summary returns exactly those values (size above 32 bits intact), state
    // Remote (the file is not on this device), no thumbnail path.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut rec = remote_file_record(b"x", "年度报告 📊 final.pdf", Some((b"thumb", Some(2_345))));
    let five_gib = 5u64 * 1024 * 1024 * 1024;
    let mut a = rec.asset.value.clone().unwrap();
    a.size = five_gib;
    a.info = Some("12 pages".into());
    a.mime = "application/pdf".into();
    rec.asset.value = Some(a);
    put(&s, &rec);
    let d = s.favorite(&rec.id).unwrap();
    assert_eq!(d.summary.byte_size, Some(five_gib));
    assert_eq!(d.summary.filename.as_deref(), Some("年度报告 📊 final.pdf"));
    assert_eq!(d.summary.info.as_deref(), Some("12 pages"));
    assert_eq!(d.summary.mime.as_deref(), Some("application/pdf"));
    assert_eq!(d.summary.thumb, Some(sha(b"thumb")));
    assert_eq!(d.summary.thumb_path, None);
    assert_eq!(d.summary.local_state, LocalState::Remote);
    assert_eq!(d.summary.origin_device, REMOTE);
    assert_eq!(d.file_path, None);
    let size: i64 = raw_library(&s)
        .query_row(
            "SELECT thumb_size FROM favorite WHERE id = ?1",
            [&rec.id.0[..]],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(size, 2_345);
}

// Case: a favorite of each kind is deleted and then purged; set_keep_offline(true) and
// set_keep_offline(false) are called on its id.
// Expected: Err(NotFound("favorite <id>")) each time, like every other call that names a
// permanently deleted favorite (update, local_state, ...), and no local-flag row is written.
// Before the fix both calls returned Ok(()) because the purged tombstone still exists.
#[test]
fn keep_offline_on_a_purged_favorite_is_not_found() {
    for kind in ALL_KINDS {
        let dir = tempfile::tempdir().unwrap();
        let src = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        let m = make_favorite(&s, src.path(), kind);
        s.delete(&[m.id]).unwrap();
        s.purge(&[m.id]).unwrap();
        for keep in [true, false] {
            assert_eq!(
                s.set_keep_offline(&m.id, keep),
                Err(CoreError::NotFound(format!("favorite {}", m.id))),
                "{kind:?} keep={keep}"
            );
        }
    }
}
