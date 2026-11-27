//! Recently Deleted: the 30-day countdown, the exact purge boundary, purge, tombstones and
//! their collection.

mod common;

use common::*;
use lp_model::{CoreEvent, FavoriteKind, Field, Hlc, RecordId, SyncStore, TRASH_RETENTION_MS};
use lp_store::{ListQuery, Profile, Store, TrashItem};

const DAY: u64 = 24 * 60 * 60 * 1000;

/// A text favorite that another device deleted at exactly `deleted`.
fn trashed_at(s: &Store, title: &str, deleted: Hlc) -> RecordId {
    let mut rec = remote_text_record(title, "body of the deleted note");
    let (dot, _) = rec.begin_edit(REMOTE, deleted);
    rec.deleted = Field::new(Some(deleted), dot, deleted);
    put(s, &rec);
    rec.id
}

fn days_left(s: &Store, now: u64) -> Vec<u32> {
    s.trash(now).unwrap().iter().map(|t| t.days_left).collect()
}

#[test]
fn retention_is_thirty_days() {
    // Case: the retention constant.
    // Expected: exactly 30 days in milliseconds (2,592,000,000).
    assert_eq!(TRASH_RETENTION_MS, 30 * DAY);
    assert_eq!(TRASH_RETENTION_MS, 2_592_000_000);
}

#[test]
fn days_left_counts_down_in_whole_days_rounded_up() {
    // Case: one item deleted at T = 1,700,000,000,000 ms; the trash is read at the times in
    // the table (offsets from T).
    // Expected: days_left as listed: 30 at the moment of deletion, 30 until a full day has
    // passed, 29 from exactly one day, 1 during the last day, 0 from exactly 30 days on.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let t = 1_700_000_000_000u64;
    trashed_at(&s, "x", Hlc::new(t, 0));
    let rows: [(&str, u64, u32); 12] = [
        ("at deletion", 0, 30),
        ("1 ms later", 1, 30),
        ("1 ms before one day", DAY - 1, 30),
        ("exactly one day", DAY, 29),
        ("one day and 1 ms", DAY + 1, 29),
        ("10 days", 10 * DAY, 20),
        ("29 days", 29 * DAY, 1),
        ("29 days and 1 ms", 29 * DAY + 1, 1),
        ("1 ms before 30 days", 30 * DAY - 1, 1),
        ("exactly 30 days", 30 * DAY, 0),
        ("31 days", 31 * DAY, 0),
        ("a year", 365 * DAY, 0),
    ];
    for (label, offset, want) in rows {
        assert_eq!(days_left(&s, t + offset), vec![want], "{label}");
    }
}

#[test]
fn days_left_when_the_clock_is_behind_the_deletion_time() {
    // Case: an item deleted at T (by a device whose clock is ahead); the trash is read with
    // now = T - 2 days, and with now = 0.
    // Expected: 32 days left; and ceil((T + 30 days) / 1 day) for now = 0 (no underflow).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let t = 1_700_000_000_000u64;
    trashed_at(&s, "x", Hlc::new(t, 0));
    assert_eq!(days_left(&s, t - 2 * DAY), vec![32]);
    assert_eq!(days_left(&s, 0), vec![(t + 30 * DAY).div_ceil(DAY) as u32]);
}

#[test]
fn purge_expired_boundary_is_exactly_thirty_days() {
    // Case: an item deleted at T; purge_expired is run at T + 30 days - 1 ms and then at
    // exactly T + 30 days.
    // Expected: 0 purged one millisecond early (the item is still in Recently Deleted with
    // 1 day left); 1 purged at exactly 30 days.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let t = 1_700_000_000_000u64;
    let id = trashed_at(&s, "x", Hlc::new(t, 0));
    assert_eq!(s.purge_expired(t + TRASH_RETENTION_MS - 1).unwrap(), 0);
    assert_eq!(days_left(&s, t + TRASH_RETENTION_MS - 1), vec![1]);
    assert!(s.favorite_record(&id).unwrap().unwrap().in_trash());
    assert_eq!(s.purge_expired(t + TRASH_RETENTION_MS).unwrap(), 1);
    assert!(s.favorite_record(&id).unwrap().unwrap().purged);
    assert!(s.trash(t + TRASH_RETENTION_MS).unwrap().is_empty());
}

#[test]
fn purge_boundary_ignores_the_logical_counter_of_the_deletion_time() {
    // Case: two items deleted in the same millisecond T with HLC counters 0 and 65535.
    // Expected: neither is purged at T + 30 days - 1 ms; both are purged at T + 30 days.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let t = 1_700_000_000_000u64;
    trashed_at(&s, "first", Hlc::new(t, 0));
    trashed_at(&s, "last", Hlc::new(t, u16::MAX));
    assert_eq!(s.purge_expired(t + TRASH_RETENTION_MS - 1).unwrap(), 0);
    assert_eq!(s.purge_expired(t + TRASH_RETENTION_MS).unwrap(), 2);
}

#[test]
fn days_left_zero_exactly_when_purge_expired_would_purge() {
    // Case: an item deleted at T; for offsets around every day boundary of the last two days.
    // Expected: trash() reports 0 days left if and only if purge_expired at the same instant
    // purges the item (checked on a fresh copy per instant).
    let t = 1_700_000_000_000u64;
    for offset in [
        28 * DAY,
        29 * DAY - 1,
        29 * DAY,
        30 * DAY - 2,
        30 * DAY - 1,
        30 * DAY,
        30 * DAY + 1,
        31 * DAY,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        trashed_at(&s, "x", Hlc::new(t, 7));
        let left = days_left(&s, t + offset)[0];
        let purged = s.purge_expired(t + offset).unwrap();
        assert_eq!(
            left == 0,
            purged == 1,
            "offset {offset}: {left} days left, purged {purged}"
        );
        assert_eq!(purged, usize::from(offset >= 30 * DAY), "offset {offset}");
    }
}

#[test]
fn purge_expired_only_touches_expired_trash() {
    // Case: a live note, a note deleted 31 days ago, a note deleted 29 days ago, and an
    // existing tombstone. purge_expired(now), twice.
    // Expected: first run returns 1 (the 31-day item) and emits one LibraryChanged; the
    // second returns 0 and emits nothing. States afterwards (live, trashed, purged) = (1,1,2).
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    let now = 1_700_000_000_000u64 + 100 * DAY;
    let live = s
        .create_text(FavoriteKind::Text, None, "live", None)
        .unwrap();
    let old = trashed_at(&s, "old", Hlc::new(now - 31 * DAY, 0));
    let recent = trashed_at(&s, "recent", Hlc::new(now - 29 * DAY, 0));
    let tomb = trashed_at(&s, "tomb", Hlc::new(now - 90 * DAY, 0));
    s.purge(&[tomb]).unwrap();
    events.take();

    assert_eq!(s.purge_expired(now).unwrap(), 1);
    assert_eq!(events.take(), vec![CoreEvent::LibraryChanged]);
    assert_eq!(s.purge_expired(now).unwrap(), 0);
    assert_eq!(events.take(), vec![]);
    assert_eq!(s.favorite_state_counts().unwrap(), (1, 1, 2));
    assert!(s.favorite_record(&live).unwrap().unwrap().is_live());
    assert!(s.favorite_record(&old).unwrap().unwrap().purged);
    assert!(s.favorite_record(&recent).unwrap().unwrap().in_trash());
}

#[test]
fn purge_expired_before_1970_plus_30_days_does_not_underflow() {
    // Case: purge_expired(0) and purge_expired(5) with an item deleted at a normal time.
    // Expected: 0 purged both times (the cut-off saturates at the epoch).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    trashed_at(&s, "x", Hlc::new(1_700_000_000_000, 0));
    assert_eq!(s.purge_expired(0).unwrap(), 0);
    assert_eq!(s.purge_expired(5).unwrap(), 0);
}

#[test]
fn an_item_with_zero_days_left_can_still_be_restored_until_maintenance_runs() {
    // Case: an item deleted 40 days ago that maintenance has not purged yet; it is restored,
    // then purge_expired runs.
    // Expected: trash shows it with 0 days left; restore brings it back live with its body;
    // purge_expired then purges nothing.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = 1_700_000_000_000u64 + 100 * DAY;
    let id = trashed_at(&s, "late", Hlc::new(now - 40 * DAY, 0));
    assert_eq!(days_left(&s, now), vec![0]);
    s.restore(&[id]).unwrap();
    let d = s.favorite(&id).unwrap();
    assert_eq!(
        (d.deleted_at, d.body.as_deref()),
        (None, Some("body of the deleted note"))
    );
    assert_eq!(s.purge_expired(now).unwrap(), 0);
    assert!(s.favorite_record(&id).unwrap().unwrap().is_live());
}

#[test]
fn trash_lists_newest_deletion_first_with_kind_title_and_size() {
    // Case: three items deleted at T+1 (text "one"), T+3 (a 1,234-byte file "doc.pdf") and
    // T+2 (text "two").
    // Expected: order file, "two", "one"; each row carries its kind, title, deletion time
    // and (file only) byte size.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let t = 1_700_000_000_000u64;
    let one = trashed_at(&s, "one", Hlc::new(t + 1, 0));
    let mut file = remote_file_record(&[7u8; 1234], "doc.pdf", None);
    let h = Hlc::new(t + 3, 0);
    let (dot, _) = file.begin_edit(REMOTE, h);
    file.deleted = Field::new(Some(h), dot, h);
    put(&s, &file);
    let two = trashed_at(&s, "two", Hlc::new(t + 2, 0));
    assert_eq!(
        s.trash(t + 3).unwrap(),
        vec![
            TrashItem {
                id: file.id,
                kind: FavoriteKind::File,
                title: "doc.pdf".into(),
                deleted_at: Hlc::new(t + 3, 0),
                days_left: 30,
                byte_size: Some(1234),
            },
            TrashItem {
                id: two,
                kind: FavoriteKind::Text,
                title: "two".into(),
                deleted_at: Hlc::new(t + 2, 0),
                days_left: 30,
                byte_size: None,
            },
            TrashItem {
                id: one,
                kind: FavoriteKind::Text,
                title: "one".into(),
                deleted_at: Hlc::new(t + 1, 0),
                days_left: 30,
                byte_size: None,
            },
        ]
    );
}

#[test]
fn deleting_again_does_not_restart_the_countdown() {
    // Case: delete a note, remember its deletion time, call delete on it again.
    // Expected: the deletion time is unchanged and nothing is written.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    s.delete(&[id]).unwrap();
    let first = s.favorite(&id).unwrap().deleted_at.unwrap();
    let n = seq(&s);
    s.delete(&[id]).unwrap();
    assert_eq!(s.favorite(&id).unwrap().deleted_at, Some(first));
    assert_eq!(seq(&s), n);
}

#[test]
fn delete_restore_delete_restarts_the_countdown() {
    // Case: delete, restore, delete again.
    // Expected: the second deletion time is later than the first; the deletion time equals
    // the record's `deleted` stamp; the item is in Recently Deleted once.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    s.delete(&[id]).unwrap();
    let first = s.favorite(&id).unwrap().deleted_at.unwrap();
    s.restore(&[id]).unwrap();
    s.delete(&[id]).unwrap();
    let second = s.favorite(&id).unwrap().deleted_at.unwrap();
    assert!(second > first);
    let rec = s.favorite_record(&id).unwrap().unwrap();
    assert_eq!(rec.deleted.value, Some(rec.deleted.hlc));
    let t = s.trash(second.millis()).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!((t[0].id, t[0].deleted_at, t[0].days_left), (id, second, 30));
}

#[test]
fn a_locally_deleted_item_expires_thirty_days_after_its_own_deletion_stamp() {
    // Case: a note deleted locally now; D = the millisecond part of its deletion stamp.
    // Expected: purge_expired(D + 30 days - 1) purges nothing; purge_expired(D + 30 days)
    // purges it.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
    s.delete(&[id]).unwrap();
    let d = s.favorite(&id).unwrap().deleted_at.unwrap().millis();
    assert_eq!(s.purge_expired(d + TRASH_RETENTION_MS - 1).unwrap(), 0);
    assert_eq!(s.purge_expired(d + TRASH_RETENTION_MS).unwrap(), 1);
}

#[test]
fn expiry_releases_files_of_expired_items_only() {
    // Case: two imported files; A deleted 31 days ago (as a remote delete at that time),
    // B deleted 1 day ago. Maintenance runs now.
    // Expected: trash_purged = 1; A's file is gone from assets/, B's file is still there.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = lp_model::wall_ms() + 1_000 * DAY;
    let pa = write_file(src.path(), "a.bin", b"file A bytes");
    let pb = write_file(src.path(), "b.bin", b"file B bytes!");
    let a = s.import_file(&pa, None, None).unwrap().favorite_id;
    let b = s.import_file(&pb, None, None).unwrap().favorite_id;
    for (id, when) in [(a, now - 31 * DAY), (b, now - DAY)] {
        // The delete arrives from another device with that device's deletion time.
        let mut rec = s.favorite_record(&id).unwrap().unwrap();
        let h = Hlc::new(when, 0);
        let (dot, _) = rec.begin_edit(REMOTE, h);
        rec.deleted = Field::new(Some(h), dot, h);
        put(&s, &rec);
    }
    assert_eq!(count_files(&s.paths().assets), 2);
    let rep = s.run_maintenance(Some(now)).unwrap();
    assert_eq!(rep.trash_purged, 1);
    assert_eq!(s.file_path(&sha(b"file A bytes")), None);
    assert_eq!(
        s.file_path(&sha(b"file B bytes!")),
        Some(s.paths().asset(&sha(b"file B bytes!")))
    );
    assert_eq!(s.favorite_state_counts().unwrap(), (0, 1, 1));
}

#[test]
fn drop_tombstones_removes_only_purged_records_and_remembers_them() {
    // Case: live L, trashed T, purged P. drop_tombstones([L, T, P]) and then again.
    // Expected: returns 1 then 0; P has no record and no search rows left and
    // was_collected(P) is true; L and T are untouched and was_collected is false for them.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let l = s
        .create_text(FavoriteKind::Text, None, "live one", None)
        .unwrap();
    let t = s
        .create_text(FavoriteKind::Text, None, "trashed one", None)
        .unwrap();
    let p = s
        .create_text(FavoriteKind::Text, None, "purged one", None)
        .unwrap();
    s.delete(&[t, p]).unwrap();
    s.purge(&[p]).unwrap();
    assert_eq!(s.drop_tombstones(&[l, t, p]).unwrap(), 1);
    assert_eq!(s.drop_tombstones(&[l, t, p]).unwrap(), 0);
    assert_eq!(s.favorite_record(&p).unwrap(), None);
    assert!(s.was_collected(&p).unwrap());
    assert!(!s.was_collected(&l).unwrap());
    assert!(!s.was_collected(&t).unwrap());
    assert_eq!(s.favorite_state_counts().unwrap(), (1, 1, 0));
    let conn = raw_library(&s);
    let n = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
    assert_eq!(n("SELECT COUNT(*) FROM favorite"), 2);
    assert_eq!(n("SELECT COUNT(*) FROM fav_short"), 2);
    assert_eq!(n("SELECT COUNT(*) FROM favorite_fts"), 2);
    assert_eq!(n("SELECT COUNT(*) FROM collected"), 1);
}

#[test]
fn dropping_a_tombstone_writes_no_change_and_survives_restart() {
    // Case: a purged favorite is dropped; the store is reopened.
    // Expected: drop_tombstones adds no change-log entry (it is a local clean-up, nothing to
    // sync); after reopening, was_collected is still true and the record is still gone.
    let dir = tempfile::tempdir().unwrap();
    let id;
    {
        let s = open(dir.path());
        id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
        s.delete(&[id]).unwrap();
        s.purge(&[id]).unwrap();
        let n = seq(&s);
        assert_eq!(s.drop_tombstones(&[id]).unwrap(), 1);
        assert_eq!(seq(&s), n);
    }
    let s = open(dir.path());
    assert!(s.was_collected(&id).unwrap());
    assert_eq!(s.favorite_record(&id).unwrap(), None);
    assert!(s.list(&ListQuery::default()).unwrap().is_empty());
}

#[test]
fn collectable_tombstones_lists_only_purged_records_up_to_the_sequence() {
    // Case: P1 purged at seq 5, a trashed item, a live item, P2 purged at seq 9.
    // Expected: collectable_tombstones(4) = [], (5) = [P1], (8) = [P1], (9) = [P1, P2];
    // trashed and live items never appear.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p1 = s.create_text(FavoriteKind::Text, None, "p1", None).unwrap(); // seq 1
    let tr = s.create_text(FavoriteKind::Text, None, "tr", None).unwrap(); // 2
    s.create_text(FavoriteKind::Text, None, "live", None)
        .unwrap(); // 3
    s.delete(&[p1]).unwrap(); // 4
    s.purge(&[p1]).unwrap(); // 5
    s.delete(&[tr]).unwrap(); // 6
    let p2 = s.create_text(FavoriteKind::Text, None, "p2", None).unwrap(); // 7
    s.delete(&[p2]).unwrap(); // 8
    s.purge(&[p2]).unwrap(); // 9
    assert_eq!(seq(&s), 9);
    let sorted = |mut v: Vec<RecordId>| {
        v.sort();
        v
    };
    assert_eq!(s.collectable_tombstones(4).unwrap(), vec![]);
    assert_eq!(s.collectable_tombstones(5).unwrap(), vec![p1]);
    assert_eq!(s.collectable_tombstones(8).unwrap(), vec![p1]);
    assert_eq!(
        sorted(s.collectable_tombstones(9).unwrap()),
        sorted(vec![p1, p2])
    );
}

#[test]
fn purge_clears_the_keep_offline_flag_row() {
    // Case: a file favorite marked Keep offline and opened; then deleted and purged.
    // Expected: its favorite_local row (keep offline / requested / last opened) is removed.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(dir.path(), "a.bin", b"bytes");
    let id = s.import_file(&p, None, None).unwrap().favorite_id;
    s.set_keep_offline(&id, true).unwrap();
    s.mark_opened(&id, 123).unwrap();
    let rows = |s: &Store| -> i64 {
        raw_library(s)
            .query_row("SELECT COUNT(*) FROM favorite_local", [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(rows(&s), 1);
    s.delete(&[id]).unwrap();
    assert_eq!(
        rows(&s),
        1,
        "Recently Deleted keeps the flags for a restore"
    );
    s.purge(&[id]).unwrap();
    assert_eq!(rows(&s), 0);
}
