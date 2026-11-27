mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, FavoriteKind, RecordId, SyncStore, TRASH_RETENTION_MS};
use lp_store::{CollectionFilter, KindFilter, ListQuery, Profile, Store, StoreOptions};

const DAY: u64 = 24 * 3600 * 1000;

// Case: create a two-line text favorite, edit its title and notes, repeat the same edit, then try
// empty bodies and a text Image.
// Expected: seq goes 0 -> 1 with LibraryChanged; title is the first line, body kept, origin this
// device; after the edit title "Sales", notes "for Monday", seq 2, vv 2, title dot 2, body dot 1,
// title hlc > created; no-op edit keeps seq 2; empty body, empty create and Image text give Invalid.
#[test]
fn create_read_update_with_change_log() {
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "MacBook", Profile::Desktop);
    assert_eq!(s.current_seq().unwrap(), 0);

    let id = s
        .create_text(
            FavoriteKind::Text,
            None,
            "Quarterly sales notes\nline two",
            None,
        )
        .unwrap();
    assert_eq!(s.current_seq().unwrap(), 1);
    assert!(events.take().contains(&CoreEvent::LibraryChanged));

    let d = s.favorite(&id).unwrap();
    assert_eq!(d.summary.title, "Quarterly sales notes");
    assert_eq!(d.body.as_deref(), Some("Quarterly sales notes\nline two"));
    assert_eq!(d.summary.last_change_seq, 1);
    assert_eq!(d.summary.origin_device, s.device_id());

    s.update(&id, Some("Sales"), None, Some("for Monday"))
        .unwrap();
    let d2 = s.favorite(&id).unwrap();
    assert_eq!(d2.summary.title, "Sales");
    assert_eq!(d2.notes, "for Monday");
    assert_eq!(d2.summary.last_change_seq, 2);
    assert_eq!(s.current_seq().unwrap(), 2);
    // A new dot from this device for the edit.
    assert_eq!(d2.vv.get(&s.device_id()), 2);
    let rec = s.favorite_record(&id).unwrap().unwrap();
    assert_eq!(rec.title.dot.counter, 2);
    assert_eq!(rec.body.dot.counter, 1);
    assert!(rec.title.hlc > rec.created);

    // No-op edit writes nothing.
    s.update(&id, Some("Sales"), None, None).unwrap();
    assert_eq!(s.current_seq().unwrap(), 2);

    // Empty body is refused (never an empty favorite).
    assert!(matches!(
        s.update(&id, None, Some("  "), None),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        s.create_text(FavoriteKind::Text, None, "", None),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        s.create_text(FavoriteKind::Image, None, "x", None),
        Err(CoreError::Invalid(_))
    ));
}

// Case: move an existing favorite and an unknown id into a collection in one call.
// Expected: Err(CoreError::NotFound); current_seq stays at its value before the move and the
// existing favorite is still in no collection.
#[test]
fn failed_batch_rolls_back_records_and_log() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s.create_text(FavoriteKind::Text, None, "a", None).unwrap();
    let seq = s.current_seq().unwrap();
    let coll = s.create_collection("Work", None).unwrap();
    let seq2 = s.current_seq().unwrap();
    assert_eq!(seq2, seq + 1);
    // Second id does not exist: the whole move rolls back, including the change log.
    let err = s.move_to(&[a, RecordId::new()], Some(coll)).unwrap_err();
    assert!(matches!(err, CoreError::NotFound(_)));
    assert_eq!(s.current_seq().unwrap(), seq2);
    assert_eq!(s.favorite(&a).unwrap().summary.collection, None);
}

// Case: tag, pin, move favorites into a sub-collection, rename/color the parent, try a cycle,
// filter by kind, then delete the parent without contents.
// Expected: tags dedupe/trim to ["q3", "sales"] then ["q3"]; pinned item lists first; sub holds 2
// with parent Work; parent is "Office" color 3; cycle gives Invalid; Text filter gives [b], Links
// gives 1; after delete no collections, 2 Unsorted favorites, library count all = 2.
#[test]
fn tags_pin_move_and_collections() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let work = s.create_collection("Work", None).unwrap();
    let sub = s.create_collection("Clients", Some(work)).unwrap();
    let a = s
        .create_text(
            FavoriteKind::Link,
            Some("Docs"),
            "https://example.com",
            Some(work),
        )
        .unwrap();
    let b = s
        .create_text(FavoriteKind::Code, None, "fn main() {}", None)
        .unwrap();

    s.set_tags(&a, &["sales".into(), " #q3 ".into(), "sales".into()])
        .unwrap();
    assert_eq!(
        s.favorite(&a).unwrap().tags,
        vec!["q3".to_string(), "sales".to_string()]
    );
    s.set_tags(&a, &["q3".into()]).unwrap();
    assert_eq!(s.favorite(&a).unwrap().tags, vec!["q3".to_string()]);

    s.set_pinned(&b, true).unwrap();
    let all = s.list(&ListQuery::default()).unwrap();
    assert_eq!(all[0].id, b, "pinned first");

    s.move_to(&[a, b], Some(sub)).unwrap();
    let in_sub = s
        .list(&ListQuery {
            collection: CollectionFilter::In(sub),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(in_sub.len(), 2);
    let cols = s.collections().unwrap();
    let c = cols.iter().find(|c| c.id == sub).unwrap();
    assert_eq!((c.count, c.parent), (2, Some(work)));

    s.rename_collection(&work, "Office").unwrap();
    s.set_collection_color(&work, 3).unwrap();
    let w = s
        .collections()
        .unwrap()
        .into_iter()
        .find(|c| c.id == work)
        .unwrap();
    assert_eq!((w.name.as_str(), w.color), ("Office", 3));

    // Cycles are refused.
    assert!(matches!(
        s.set_collection_parent(&work, Some(sub)),
        Err(CoreError::Invalid(_))
    ));

    // Kind filters.
    let text = s
        .list(&ListQuery {
            kind: KindFilter::Text,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(text.iter().map(|f| f.id).collect::<Vec<_>>(), vec![b]);
    let links = s
        .list(&ListQuery {
            kind: KindFilter::Links,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(links.len(), 1);

    // Delete without contents: favorites go to Unsorted; the sub-collection goes too.
    s.delete_collection(&work, false).unwrap();
    assert!(s.collections().unwrap().is_empty());
    let unsorted = s
        .list(&ListQuery {
            collection: CollectionFilter::Unsorted,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(unsorted.len(), 2);
    assert_eq!(s.library_counts().unwrap().all, 2);
}

// Case: delete a collection with contents, then restore its favorite.
// Expected: trash holds exactly that favorite; after restore its collection is None (Unsorted).
#[test]
fn delete_collection_with_contents_moves_to_trash() {
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("Temp", None).unwrap();
    let a = s
        .create_text(FavoriteKind::Text, None, "x", Some(c))
        .unwrap();
    s.delete_collection(&c, true).unwrap();
    let t = s.trash(lp_model::wall_ms()).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(t[0].id, a);
    // Restoring puts it in Unsorted because its collection is gone.
    s.restore(&[a]).unwrap();
    assert_eq!(s.favorite(&a).unwrap().summary.collection, None);
}

// Case: delete two of three favorites, restore one, purge a live one and a trashed one, let one
// expire past TRASH_RETENTION_MS, then drop tombstones.
// Expected: list 1, trash 2 with 30 days left (20 after 10 days); restore brings back the body;
// purging a live item does nothing; the purged record is an empty tombstone (vv >= 3), not in trash
// or search, and cannot be restored; expiry purges 0 a day early and 1 a day late; counts go
// (1, 0, 2) then drop_tombstones returns 2 and counts are (1, 0, 0).
#[test]
fn trash_restore_purge_and_expiry() {
    // TC37/TC38 (local side)
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = s
        .create_text(FavoriteKind::Text, Some("A"), "alpha body", None)
        .unwrap();
    let b = s
        .create_text(FavoriteKind::Text, Some("B"), "beta body", None)
        .unwrap();
    let c = s
        .create_text(FavoriteKind::Text, Some("C"), "gamma body", None)
        .unwrap();

    s.delete(&[a, b]).unwrap();
    assert_eq!(s.list(&ListQuery::default()).unwrap().len(), 1);
    let now = lp_model::wall_ms();
    let t = s.trash(now).unwrap();
    assert_eq!(t.len(), 2);
    assert!(t.iter().all(|i| i.days_left == 30));
    assert_eq!(s.trash(now + 10 * DAY).unwrap()[0].days_left, 20);

    // Restore brings back the full item.
    s.restore(&[a]).unwrap();
    let d = s.favorite(&a).unwrap();
    assert_eq!(d.body.as_deref(), Some("alpha body"));
    assert!(d.deleted_at.is_none());

    // Purge only affects trash items.
    s.purge(&[c]).unwrap();
    assert!(s.favorite(&c).unwrap().deleted_at.is_none());
    s.purge(&[b]).unwrap();
    let rec = s.favorite_record(&b).unwrap().unwrap();
    assert!(rec.purged);
    assert_eq!(rec.title.value, "");
    assert_eq!(rec.body.value, None);
    assert!(
        rec.vv.get(&s.device_id()) >= 3,
        "tombstone keeps its version vector"
    );
    assert!(rec.extra.is_empty() && rec.tags.0.is_empty() && rec.deleted.value.is_some());
    assert!(s.trash(now).unwrap().is_empty());
    assert!(s.search("beta", 10).unwrap().is_empty());
    // A tombstone cannot be restored.
    s.restore(&[b]).unwrap();
    assert!(s.favorite_record(&b).unwrap().unwrap().purged);

    // Expiry after 30 days.
    s.delete(&[c]).unwrap();
    assert_eq!(s.purge_expired(now + TRASH_RETENTION_MS - DAY).unwrap(), 0);
    assert_eq!(s.purge_expired(now + TRASH_RETENTION_MS + DAY).unwrap(), 1);
    assert!(s.favorite_record(&c).unwrap().unwrap().purged);
    assert_eq!(s.favorite_state_counts().unwrap(), (1, 0, 2));
    // Acknowledged tombstones can be dropped; live items cannot.
    assert_eq!(s.drop_tombstones(&[b, c, a]).unwrap(), 2);
    assert_eq!(s.favorite_state_counts().unwrap(), (1, 0, 0));
    assert!(s.favorite_record(&b).unwrap().is_none());
}

// Case: push the store's clock an hour ahead, edit, then reopen with a different name.
// Expected: the device id and the original name "MacBook" are kept; a new favorite's created hlc is
// later than the last hlc before the restart.
#[test]
fn hlc_and_device_survive_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (dev, last) = {
        let s = open(dir.path());
        let id = s.create_text(FavoriteKind::Text, None, "x", None).unwrap();
        // Push the clock far ahead (as if a peer's clock were ahead).
        s.observe_hlc(lp_model::Hlc::new(lp_model::wall_ms() + 3_600_000, 5));
        s.update(&id, Some("y"), None, None).unwrap();
        (
            s.device_id(),
            s.favorite_record(&id).unwrap().unwrap().title.hlc,
        )
    };
    let s = Store::open(dir.path(), StoreOptions::desktop("Other name")).unwrap();
    assert_eq!(s.device_id(), dev);
    assert_eq!(s.device_name(), "MacBook");
    let id = s.create_text(FavoriteKind::Text, None, "z", None).unwrap();
    assert!(s.favorite_record(&id).unwrap().unwrap().created > last);
}
