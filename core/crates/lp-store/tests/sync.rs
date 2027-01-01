mod common;

use common::*;
use lp_model::ids::Key32;
use lp_model::{
    ConflictCopy, ConflictField, ConflictSide, ConflictValue, CoreError, CoreEvent, DeviceId,
    DeviceKind, FavoriteKind, Field, Hlc, MemberEntry, MemberOp, PeerCursor, RecordId, RecordKind,
    SyncRecord, SyncStore,
};
use lp_store::{ConflictChoice, ListQuery, Profile, Store};

/// Naive one-way sync for tests: send everything `from` changed since the cursor; the
/// receiver takes a record if it dominates (no merge logic — that lives in lp-sync).
fn push(from: &Store, to: &Store) -> usize {
    let peer = to.device_id();
    let mut cursor = from.peer_cursor(&peer).unwrap();
    let mut n = 0;
    loop {
        let batch = from.changes_since(cursor.sent_acked_seq, 3).unwrap();
        for r in batch.records {
            let local = to.get(r.kind(), &r.id()).unwrap();
            let take = match &local {
                None => true,
                Some(l) => r.vv().dominates(l.vv()) && r != *l,
            };
            if take {
                to.put_merged(r, vec![]).unwrap();
                n += 1;
            }
        }
        cursor.sent_acked_seq = batch.last_seq;
        from.set_peer_cursor(&peer, &cursor).unwrap();
        if !batch.more {
            break;
        }
    }
    n
}

// Case: A makes a collection, 7 notes, one edit, one tag and one delete, pushes to B; B pushes
// back; B edits a body and restores the deleted note and pushes to A.
// Expected: seq 11; changes_since(0,3) gives 3 records with more=true, (0,100) gives 8 once each,
// last_seq 11; B gets 8 records, LibraryChanged and no ItemArrived, 6 listed, 1 in trash, tag "x",
// collection count 6, search "first" finds 1; pushing back sends 0 and an identical put writes
// nothing; B's 2 changes reach A; record indexes match; B's cursor is acked to its current seq
// with 0 changes after it.
#[test]
fn round_trip_converges() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, _) = open_with(da.path(), "MacBook", Profile::Desktop);
    let (b, events_b) = open_with(db.path(), "iPhone", Profile::Phone);
    let c = a.create_collection("Work", None).unwrap();
    let mut ids = Vec::new();
    for i in 0..7 {
        ids.push(
            a.create_text(FavoriteKind::Text, None, &format!("note {i}"), Some(c))
                .unwrap(),
        );
    }
    a.update(&ids[0], Some("first"), None, None).unwrap();
    a.set_tags(&ids[1], &["x".into()]).unwrap();
    a.delete(&[ids[2]]).unwrap();
    assert_eq!(a.current_seq().unwrap(), 11);

    // Each record at most once per batch, current state, more=true until done.
    let first = a.changes_since(0, 3).unwrap();
    assert_eq!(first.records.len(), 3);
    assert!(first.more);
    let all = a.changes_since(0, 100).unwrap();
    assert_eq!(
        all.records.len(),
        8,
        "1 collection + 7 favorites, each once"
    );
    assert_eq!(all.last_seq, 11);
    assert!(!all.more);
    let SyncRecord::Favorite(f0) = all.records.iter().find(|r| r.id() == ids[0]).unwrap() else {
        panic!()
    };
    assert_eq!(f0.title.value, "first");

    assert_eq!(push(&a, &b), 8);
    let ev = events_b.take();
    assert!(ev.contains(&CoreEvent::LibraryChanged));
    // ItemArrived is emitted by the sync engine (lp-sync), not by the store.
    assert_eq!(
        ev.iter()
            .filter(|e| matches!(e, CoreEvent::ItemArrived { .. }))
            .count(),
        0
    );
    assert_eq!(b.list(&ListQuery::default()).unwrap().len(), 6);
    assert_eq!(b.trash(lp_model::wall_ms()).unwrap().len(), 1);
    assert_eq!(b.favorite(&ids[1]).unwrap().tags, vec!["x".to_string()]);
    assert_eq!(b.collections().unwrap()[0].count, 6);
    // B's search index is updated too.
    assert_eq!(b.search("first", 10).unwrap().len(), 1);

    // Relay: b logged the merges, but pushing back is a no-op (identical records).
    let seq_a = a.current_seq().unwrap();
    assert_eq!(push(&b, &a), 0);
    assert_eq!(a.current_seq().unwrap(), seq_a);
    // Storing an identical record writes nothing.
    let seq_b = b.current_seq().unwrap();
    b.put_merged(
        a.get(RecordKind::Favorite, &ids[0]).unwrap().unwrap(),
        vec![],
    )
    .unwrap();
    assert_eq!(b.current_seq().unwrap(), seq_b);

    // B edits and restores; A catches up. Clock on A advances past B's timestamps.
    b.update(&ids[3], None, Some("edited on phone"), None)
        .unwrap();
    b.restore(&[ids[2]]).unwrap();
    assert_eq!(push(&b, &a), 2);
    assert_eq!(
        a.favorite(&ids[3]).unwrap().body.as_deref(),
        Some("edited on phone")
    );
    assert!(a.favorite(&ids[2]).unwrap().deleted_at.is_none());
    let mut ia = a.record_index().unwrap();
    let mut ib = b.record_index().unwrap();
    ia.sort_by_key(|x| x.1);
    ib.sort_by_key(|x| x.1);
    assert_eq!(ia, ib, "converged");

    // Delivery status helpers.
    let cur = b.peer_cursor(&a.device_id()).unwrap();
    assert_eq!(cur.sent_acked_seq, b.current_seq().unwrap());
    assert!(b.last_change_seq(&ids[3]).unwrap().unwrap() <= cur.sent_acked_seq);
    assert_eq!(b.count_changes_after(cur.sent_acked_seq).unwrap(), 0);
}

// Case: B takes a snapshot of a record, edits it locally to "local edit", then puts the old snapshot.
// Expected: put_merged fails with CoreError::Invalid and the title stays "local edit".
#[test]
fn stale_put_is_rejected() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = open(da.path());
    let b = open(db.path());
    let id = a.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    push(&a, &b);
    let snapshot = b.get(RecordKind::Favorite, &id).unwrap().unwrap();
    b.update(&id, Some("local edit"), None, None).unwrap();
    // A merge computed from the old snapshot would lose the local edit.
    assert!(matches!(
        b.put_merged(snapshot, vec![]),
        Err(CoreError::Invalid(_))
    ));
    assert_eq!(b.favorite(&id).unwrap().summary.title, "local edit");
}

// Case: the store observes an HLC 10,000 s in the future, then creates a note.
// Expected: now_hlc() is greater than the observed HLC, and so is the note's created stamp.
#[test]
fn hlc_observe_and_now() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let far = Hlc::new(lp_model::wall_ms() + 10_000_000, 7);
    s.observe_hlc(far);
    assert!(s.now_hlc() > far);
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    assert!(s.favorite_record(&id).unwrap().unwrap().created > far);
}

// Case: append an Add entry, then the same Add again with a Rename; set a peer cursor.
// Expected: the log is [add, rename] (no duplicate), MembersChanged is emitted, display name is
// "Wen's iPhone"; the cursor starts default and reads back as set, peer_cursors lists only it.
#[test]
fn membership_log_and_cursors() {
    let d = tempfile::tempdir().unwrap();
    let (s, ev) = open_with(d.path(), "MacBook", Profile::Desktop);
    let phone = DeviceId([5; 16]);
    let e1 = MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Add {
            device: phone,
            name: "iPhone".into(),
            kind: DeviceKind::Iphone,
            sign_pub: Key32([1; 32]),
            dh_pub: Key32([2; 32]),
            person: None,
        },
        author: s.device_id(),
        hlc: Hlc::new(1000, 0),
        sig: vec![0; 64],
    };
    let e2 = MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Rename {
            device: phone,
            name: "Wen's iPhone".into(),
        },
        author: phone,
        hlc: Hlc::new(2000, 0),
        sig: vec![1; 64],
    };
    s.append_members(std::slice::from_ref(&e1)).unwrap();
    s.append_members(&[e1.clone(), e2.clone()]).unwrap();
    assert_eq!(s.membership_log().unwrap(), vec![e1, e2]);
    assert!(ev.take().contains(&CoreEvent::MembersChanged));
    assert_eq!(s.device_display_name(&phone), "Wen's iPhone");

    assert_eq!(s.peer_cursor(&phone).unwrap(), PeerCursor::default());
    let c = PeerCursor {
        sent_acked_seq: 42,
        last_seen: Hlc::new(5, 0),
        needs_full_reconcile: true,
    };
    s.set_peer_cursor(&phone, &c).unwrap();
    assert_eq!(s.peer_cursor(&phone).unwrap(), c);
    assert_eq!(s.peer_cursors().unwrap(), vec![(phone, c)]);
}

fn text_side(v: &str, dev: DeviceId, counter: u64, hlc: Hlc) -> ConflictSide {
    ConflictSide {
        value: ConflictValue::Text(Some(v.into())),
        dot: lp_model::Dot {
            device: dev,
            counter,
        },
        hlc,
    }
}

/// Build the state lp-sync would produce after merging concurrent body edits from A and B.
fn conflicted(s: &Store, other: DeviceId) -> (RecordId, lp_model::FavoriteRecord) {
    let id = s
        .create_text(FavoriteKind::Text, Some("Plan"), "base", None)
        .unwrap();
    let mut rec = s.favorite_record(&id).unwrap().unwrap();
    let me = s.device_id();
    let h1 = s.now_hlc();
    let (dot_a, _) = rec.begin_edit(me, h1);
    let h2 = s.now_hlc();
    rec.vv.0.insert(other, 1);
    let dot_b = lp_model::Dot {
        device: other,
        counter: 1,
    };
    rec.body = Field::new(Some("version from phone".into()), dot_b, h2); // LWW side live
    rec.extra
        .insert("_lp_siblings".into(), ciborium::Value::Bytes(vec![1, 2, 3])); // as lp-sync stores them
    let c = ConflictCopy {
        favorite_id: id,
        field: ConflictField::Body,
        a: text_side("version from mac", me, dot_a.counter, h1),
        b: text_side("version from phone", other, 1, h2),
    };
    s.put_merged(SyncRecord::Favorite(rec.clone()), vec![c])
        .unwrap();
    (id, rec)
}

// Case: a body conflict between "version from mac" and "version from phone", resolved by A, by B,
// by KeepBoth, and by a later local edit.
// Expected: A: returns None, body "version from mac", vv dominates with own counter raised, no
// conflicts, has_conflict false, "_lp_siblings" removed; B: body "version from phone"; KeepBoth:
// original keeps the mac text and a copy "Plan (iPhone version)" holds the phone text; a local
// edit of the body clears the conflict.
#[test]
fn resolve_conflict_choices() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let phone = DeviceId([5; 16]);
    s.append_members(&[MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Add {
            device: phone,
            name: "iPhone".into(),
            kind: DeviceKind::Iphone,
            sign_pub: Key32([1; 32]),
            dh_pub: Key32([2; 32]),
            person: None,
        },
        author: phone,
        hlc: Hlc::new(1, 0),
        sig: vec![],
    }])
    .unwrap();

    // Choose A.
    let (id, merged) = conflicted(&s, phone);
    let det = s.favorite(&id).unwrap();
    assert!(det.summary.has_conflict);
    assert_eq!(det.conflicts.len(), 1);
    assert_eq!(s.resolve_conflict(&id, ConflictChoice::A).unwrap(), None);
    let after = s.favorite_record(&id).unwrap().unwrap();
    assert_eq!(after.body.value.as_deref(), Some("version from mac"));
    assert!(after.vv.dominates(&merged.vv), "new dot covers both sides");
    assert!(after.vv.get(&s.device_id()) > merged.vv.get(&s.device_id()));
    assert!(s.conflicts(&id).unwrap().is_empty());
    assert!(!s.favorite(&id).unwrap().summary.has_conflict);
    assert!(
        !after.extra.contains_key("_lp_siblings"),
        "siblings dropped after resolution"
    );

    // Choose B.
    let (id, _) = conflicted(&s, phone);
    s.resolve_conflict(&id, ConflictChoice::B).unwrap();
    assert_eq!(
        s.favorite(&id).unwrap().body.as_deref(),
        Some("version from phone")
    );

    // Keep both: A stays, B becomes a new favorite named after the other device.
    let (id, _) = conflicted(&s, phone);
    let copy = s
        .resolve_conflict(&id, ConflictChoice::KeepBoth)
        .unwrap()
        .unwrap();
    assert_eq!(
        s.favorite(&id).unwrap().body.as_deref(),
        Some("version from mac")
    );
    let c = s.favorite(&copy).unwrap();
    assert_eq!(c.summary.title, "Plan (iPhone version)");
    assert_eq!(c.body.as_deref(), Some("version from phone"));

    // A later local edit of the field also clears a conflict.
    let (id, _) = conflicted(&s, phone);
    s.update(&id, None, Some("rewritten"), None).unwrap();
    assert!(s.conflicts(&id).unwrap().is_empty());
}

// Case: two texts equal after case/space folding, one different text, and the same file imported twice.
// Expected: 2 suggestion groups, [f1, f2] and [a, b]; library count stays 5 (nothing merged).
#[test]
fn duplicate_suggestions_never_merge() {
    // TC42
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let a = s
        .create_text(FavoriteKind::Text, None, "Hello   World", None)
        .unwrap();
    let b = s
        .create_text(FavoriteKind::Text, Some("other title"), "hello world", None)
        .unwrap();
    s.create_text(FavoriteKind::Text, None, "different", None)
        .unwrap();
    let p = write_file(d.path(), "x.bin", b"same");
    let f1 = s.import_file(&p, None, None).unwrap().favorite_id;
    let f2 = s.import_file(&p, None, None).unwrap().favorite_id;
    let groups = s.duplicate_suggestions().unwrap();
    assert_eq!(groups.len(), 2);
    let ids: Vec<Vec<RecordId>> = groups.iter().map(|g| g.favorite_ids.clone()).collect();
    assert!(ids.contains(&vec![f1, f2]));
    assert!(ids.contains(&vec![a, b]));
    assert_eq!(s.library_counts().unwrap().all, 5, "nothing merged");
}

// Case: import a 1000-byte file, record a 300-byte image clip, write a 50-byte partial file.
// Expected: favorites 1000 B, history cache 300 B with limit 500 MiB, partial 50 B, database > 0 B.
#[test]
fn storage_report_counts() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let p = write_file(d.path(), "x.bin", &[1u8; 1000]);
    s.import_file(&p, None, None).unwrap();
    s.record_clip(lp_store::NewClip {
        content: lp_store::ClipContent::Image {
            bytes: vec![1; 300],
            mime: "image/png".into(),
        },
        source_app: None,
        copied_at_ms: None,
    })
    .unwrap();
    std::fs::write(s.paths().partial.join("ab.part"), [0u8; 50]).unwrap();
    let r = s.storage_report().unwrap();
    assert_eq!(r.favorites_bytes, 1000);
    assert_eq!(r.history_cache_bytes, 300);
    assert_eq!(r.history_cache_limit_bytes, 500 * 1024 * 1024);
    assert_eq!(r.partial_bytes, 50);
    assert!(r.database_bytes > 0);
}

// Case: per row, a favorite with title "Plan" and a body conflict (live "phone", other "mac") or,
// where `conflict` is false, body "base"; a text "tablet" arrives in the rows with `arrives`. Then an
// edit that began with the `seen` texts is saved.
// Expected: the new text is live; exactly the versions not in `seen` and not equal to it stay as the
// other side, newest first; the conflict table, has_conflict and the record say the same.
#[test]
fn save_edit_keeps_only_what_was_not_seen() {
    let rows: [(&str, bool, bool, &[&str], &str, &[&str]); 8] = [
        ("nothing new", false, false, &["base"], "mine", &[]),
        (
            "changed meanwhile",
            false,
            true,
            &["base"],
            "mine",
            &["tablet"],
        ),
        (
            "changed to the same text",
            false,
            true,
            &["base"],
            "tablet",
            &[],
        ),
        (
            "conflict was shown",
            true,
            false,
            &["phone", "mac"],
            "mine",
            &[],
        ),
        (
            "conflict came meanwhile",
            true,
            false,
            &["phone"],
            "mine",
            &["mac"],
        ),
        (
            "live side came meanwhile",
            true,
            false,
            &["mac"],
            "mine",
            &["phone"],
        ),
        (
            "both unseen",
            true,
            false,
            &["base"],
            "mine",
            &["phone", "mac"],
        ),
        (
            "one becomes the text",
            true,
            false,
            &["base"],
            "mac",
            &["phone"],
        ),
    ];
    for (label, conflict, arrives, seen, text, kept) in rows {
        let d = tempfile::tempdir().unwrap();
        let s = open(d.path());
        let (me, phone) = (s.device_id(), DeviceId([5; 16]));
        let id = s
            .create_text(FavoriteKind::Text, Some("Plan"), "base", None)
            .unwrap();
        let base = s.favorite_record(&id).unwrap().unwrap();
        if conflict {
            let (mut a, mut b) = (base.clone(), base);
            lp_sync::edit::set_body(&mut a, me, s.now_hlc(), Some("mac".into()));
            lp_sync::edit::set_body(&mut b, phone, s.now_hlc(), Some("phone".into()));
            let m = lp_sync::merge::merge_favorite(Some(&a), &b, &[]);
            s.put_merged(SyncRecord::Favorite(m.record), m.conflicts)
                .unwrap();
        } else if arrives {
            let mut b = base;
            lp_sync::edit::set_body(&mut b, phone, s.now_hlc(), Some("tablet".into()));
            s.put_merged(SyncRecord::Favorite(b), vec![]).unwrap();
        }
        let seen: Vec<String> = seen.iter().map(|t| t.to_string()).collect();
        s.save_edit(&id, None, Some(text), None, &[], &seen)
            .unwrap();

        let f = s.favorite(&id).unwrap();
        assert_eq!(f.body.as_deref(), Some(text), "{label}");
        let others: Vec<_> = f.conflicts.iter().map(|c| c.b.value.clone()).collect();
        let want: Vec<_> = kept
            .iter()
            .map(|t| lp_model::ConflictValue::Text(Some(t.to_string())))
            .collect();
        assert_eq!(others, want, "{label}");
        assert_eq!(f.summary.has_conflict, !kept.is_empty(), "{label}");
        let rec = s.favorite_record(&id).unwrap().unwrap();
        assert_eq!(
            lp_sync::merge::conflicts_of(&rec),
            f.conflicts,
            "{label}: the record that is sent"
        );
    }
}

// Case: title "Plan", body "base", both changed by the phone ("Phone plan", "phone"); an edit that
// began before that saves a title, then one that began before it a text; then notes only.
// Expected: the title conflict ("Mac plan" / "Phone plan") leaves the phone's body live; the body then
// conflicts too, and the title's conflict stays; saving notes changes neither.
#[test]
fn save_edit_treats_title_and_body_apart() {
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let phone = DeviceId([5; 16]);
    let id = s
        .create_text(FavoriteKind::Text, Some("Plan"), "base", None)
        .unwrap();
    let mut b = s.favorite_record(&id).unwrap().unwrap();
    lp_sync::edit::set_title(&mut b, phone, s.now_hlc(), "Phone plan".into());
    lp_sync::edit::set_body(&mut b, phone, s.now_hlc(), Some("phone".into()));
    s.put_merged(SyncRecord::Favorite(b), vec![]).unwrap();
    let (title, body) = (["Plan".to_string()], ["base".to_string()]);
    let fields =
        || -> Vec<ConflictField> { s.conflicts(&id).unwrap().iter().map(|c| c.field).collect() };

    s.save_edit(&id, Some("Mac plan"), None, None, &title, &body)
        .unwrap();
    let f = s.favorite(&id).unwrap();
    assert_eq!(f.summary.title, "Mac plan");
    assert_eq!(f.body.as_deref(), Some("phone"));
    assert_eq!(fields(), [ConflictField::Title]);

    s.save_edit(&id, None, Some("mine"), None, &title, &body)
        .unwrap();
    assert_eq!(fields(), [ConflictField::Title, ConflictField::Body]);

    s.save_edit(&id, None, None, Some("note"), &title, &body)
        .unwrap();
    assert_eq!(s.favorite(&id).unwrap().notes, "note");
    assert_eq!(fields(), [ConflictField::Title, ConflictField::Body]);
}

// Case: an edit begun at "base" is saved as "mine" after "mac" and "phone" (newer) arrived, so the
// card shows "mine" / "phone"; then each choice.
// Expected: the choice settles what the card showed and "mac" is offered next: A leaves "mine" /
// "mac"; B leaves "phone" / "mac"; KeepBoth leaves "mine" / "mac" and a copy with "phone". Choosing
// once more ends it.
#[test]
fn resolving_one_of_three_versions_offers_the_next() {
    for (choice, live, copied) in [
        (ConflictChoice::A, "mine", None),
        (ConflictChoice::B, "phone", None),
        (ConflictChoice::KeepBoth, "mine", Some("phone")),
    ] {
        let d = tempfile::tempdir().unwrap();
        let s = open(d.path());
        let id = s
            .create_text(FavoriteKind::Text, Some("Plan"), "base", None)
            .unwrap();
        let base = s.favorite_record(&id).unwrap().unwrap();
        let (mut a, mut b) = (base.clone(), base);
        lp_sync::edit::set_body(&mut a, DeviceId([4; 16]), s.now_hlc(), Some("mac".into()));
        lp_sync::edit::set_body(&mut b, DeviceId([5; 16]), s.now_hlc(), Some("phone".into()));
        let m = lp_sync::merge::merge_favorite(Some(&a), &b, &[]);
        s.put_merged(SyncRecord::Favorite(m.record), m.conflicts)
            .unwrap();
        s.save_edit(&id, None, Some("mine"), None, &[], &["base".into()])
            .unwrap();

        let copy = s.resolve_conflict(&id, choice).unwrap();
        assert_eq!(
            copy.map(|c| s.favorite(&c).unwrap().body.unwrap())
                .as_deref(),
            copied,
            "{choice:?}"
        );
        let f = s.favorite(&id).unwrap();
        assert_eq!(f.body.as_deref(), Some(live), "{choice:?}");
        let others: Vec<_> = f.conflicts.iter().map(|c| c.b.value.clone()).collect();
        assert_eq!(
            others,
            [lp_model::ConflictValue::Text(Some("mac".into()))],
            "{choice:?}"
        );
        s.resolve_conflict(&id, ConflictChoice::B).unwrap();
        let f = s.favorite(&id).unwrap();
        assert_eq!(f.body.as_deref(), Some("mac"), "{choice:?}");
        assert!(f.conflicts.is_empty(), "{choice:?}");
    }
}
