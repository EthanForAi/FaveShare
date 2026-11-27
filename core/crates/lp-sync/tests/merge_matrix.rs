//! Named case matrix for `lp_sync::merge` (record merge rules, architecture §6.1,
//! `docs/protocol-sync.md` §4 and §2.7).
//!
//! The property tests in `src/merge.rs` and the simulator give random coverage; this file pins
//! every rule down with fixed fixtures and exact expected values. Devices: 1 and 2 are Anna's,
//! 3 is Ben's, 4 is Cara's (teams tests only).

use lp_model::{
    AssetHash, AssetRef, CollectionRecord, ConflictCopy, ConflictField, ConflictSide,
    ConflictValue, DeviceId, Dot, FavoriteKind, FavoriteRecord, Field, Hlc, People, RecordId,
    SyncRecord, VersionVector, Visibility,
};
use lp_sync::merge::{
    collection_max_hlc, collection_stamp, conflict_favorite, favorite_max_hlc, favorite_stamp,
    hide_collection, hide_favorite, merge_lww, merge_visibility, normalize_favorite,
    purge_favorite, side_of, validate_collection, validate_favorite, CONFLICTS_KEY,
};
use lp_sync::{
    conflicts_of, edit, merge_collection, merge_collection_for, merge_favorite,
    merge_favorite_for, outgoing,
};
use std::collections::BTreeMap;

// ---------- fixtures ----------

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}
fn h(ms: u64) -> Hlc {
    Hlc::new(ms, 0)
}
fn dot(d: u8, counter: u64) -> Dot {
    Dot {
        device: dev(d),
        counter,
    }
}
fn vv(entries: &[(u8, u64)]) -> VersionVector {
    VersionVector(entries.iter().map(|(d, c)| (dev(*d), *c)).collect())
}

fn asset(n: u8) -> AssetRef {
    AssetRef {
        hash: AssetHash([n; 32]),
        size: n as u64 * 100,
        mime: "image/png".into(),
        filename: format!("f{n}.png"),
        thumb: None,
        info: None,
        thumb_size: None,
    }
}

/// Favorite 9, created by device 1 at t=10: title "title", body "body", every dot (1,1).
fn base() -> FavoriteRecord {
    FavoriteRecord::new(
        rid(9),
        FavoriteKind::Text,
        dev(1),
        h(10),
        "title".into(),
        Some("body".into()),
        None,
        None,
    )
}

/// Collection 7, created by device 1 at t=10: name "Work", top level, colour 2.
fn base_col() -> CollectionRecord {
    CollectionRecord::new(rid(7), dev(1), h(10), "Work".into(), None, 2)
}

/// Merge `b` into `a` the way a store does (conflicts derived from the local record).
fn join(a: &FavoriteRecord, b: &FavoriteRecord) -> FavoriteRecord {
    merge_favorite(Some(a), b, &conflicts_of(a)).record
}

fn side(value: ConflictValue, d: Dot, hlc: Hlc) -> ConflictSide {
    ConflictSide {
        value,
        dot: d,
        hlc,
    }
}

/// The three multi-value (conflict-able) fields.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Mv {
    Title,
    Body,
    Asset,
}

const MV: [Mv; 3] = [Mv::Title, Mv::Body, Mv::Asset];

impl Mv {
    fn field(self) -> ConflictField {
        match self {
            Mv::Title => ConflictField::Title,
            Mv::Body => ConflictField::Body,
            Mv::Asset => ConflictField::Asset,
        }
    }
    /// The `n`-th test value of this field.
    fn val(self, n: u8) -> ConflictValue {
        match self {
            Mv::Title => ConflictValue::Text(Some(format!("t{n}"))),
            Mv::Body => ConflictValue::Text(Some(format!("b{n}"))),
            Mv::Asset => ConflictValue::Asset(Some(asset(n))),
        }
    }
    /// Local edit: write the `n`-th test value.
    fn set(self, rec: &mut FavoriteRecord, d: u8, at: u64, n: u8) {
        match self {
            Mv::Title => edit::set_title(rec, dev(d), h(at), format!("t{n}")),
            Mv::Body => edit::set_body(rec, dev(d), h(at), Some(format!("b{n}"))),
            Mv::Asset => edit::set_asset(rec, dev(d), h(at), Some(asset(n))),
        }
    }
    fn get(self, rec: &FavoriteRecord) -> ConflictSide {
        side_of(rec, self.field())
    }
}

/// The four single-value (last-writer-wins) fields of a favorite.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lww {
    Collection,
    Pinned,
    Notes,
    Deleted,
}

const LWW: [Lww; 4] = [Lww::Collection, Lww::Pinned, Lww::Notes, Lww::Deleted];

impl Lww {
    /// Local edit number `n` (odd and even `n` write different values).
    fn set(self, rec: &mut FavoriteRecord, d: u8, at: u64, n: u8) {
        match self {
            Lww::Collection => edit::set_collection(rec, dev(d), h(at), Some(rid(n))),
            Lww::Pinned => edit::set_pinned(rec, dev(d), h(at), n % 2 == 1),
            Lww::Notes => edit::set_notes(rec, dev(d), h(at), format!("n{n}")),
            Lww::Deleted => {
                if n % 2 == 1 {
                    edit::delete(rec, dev(d), h(at))
                } else {
                    edit::restore(rec, dev(d), h(at))
                }
            }
        }
    }
    /// The field as (value, dot, hlc), value in debug form.
    fn get(self, rec: &FavoriteRecord) -> (String, Dot, Hlc) {
        match self {
            Lww::Collection => (
                format!("{:?}", rec.collection.value),
                rec.collection.dot,
                rec.collection.hlc,
            ),
            Lww::Pinned => (
                format!("{:?}", rec.pinned.value),
                rec.pinned.dot,
                rec.pinned.hlc,
            ),
            Lww::Notes => (
                format!("{:?}", rec.notes.value),
                rec.notes.dot,
                rec.notes.hlc,
            ),
            Lww::Deleted => (
                format!("{:?}", rec.deleted.value),
                rec.deleted.dot,
                rec.deleted.hlc,
            ),
        }
    }
    /// Debug form of the value written by edit `n` at time `at`.
    fn val(self, n: u8, at: u64) -> String {
        match self {
            Lww::Collection => format!("{:?}", Some(rid(n))),
            Lww::Pinned => format!("{:?}", n % 2 == 1),
            Lww::Notes => format!("{:?}", format!("n{n}")),
            Lww::Deleted => format!("{:?}", (n % 2 == 1).then_some(h(at))),
        }
    }
}

// ---------- first sight of a record ----------

#[test]
fn unknown_record_is_stored_as_received() {
    // Case: this device has never seen favorite 9; a remote copy with one later title edit arrives.
    // Expected: the stored record equals the remote one, no conflicts, changed = true.
    let mut remote = base();
    edit::set_title(&mut remote, dev(2), h(20), "new".into());
    let m = merge_favorite(None, &remote, &[]);
    assert_eq!(m.record, remote);
    assert_eq!(m.conflicts, vec![]);
    assert!(m.changed);
}

#[test]
fn unknown_record_ignores_local_conflicts_of_another_favorite() {
    // Case: no local record; the caller passes a stale conflict that belongs to favorite 8.
    // Expected: the result has no conflicts (the fallback list is not used for a new record).
    let stale = ConflictCopy {
        favorite_id: rid(8),
        field: ConflictField::Title,
        a: side(ConflictValue::Text(Some("a".into())), dot(1, 1), h(10)),
        b: side(ConflictValue::Text(Some("b".into())), dot(2, 1), h(11)),
    };
    let m = merge_favorite(None, &base(), &[stale]);
    assert_eq!(m.conflicts, vec![]);
    assert_eq!(m.record, base());
}

#[test]
fn unknown_record_with_conflict_shows_the_same_conflict() {
    // Case: a replica that never saw favorite 9 receives the already-merged record of two
    //       concurrent title edits ("t1" by device 1 at t=20, "t2" by device 2 at t=30).
    // Expected: it shows title "t2" and one conflict, a = "t2" (2,1)@30, b = "t1" (1,2)@20.
    let mut x = base();
    let mut y = base();
    Mv::Title.set(&mut x, 1, 20, 1);
    Mv::Title.set(&mut y, 2, 30, 2);
    let merged = join(&x, &y);
    let fresh = merge_favorite(None, &merged, &[]);
    assert_eq!(fresh.record.title.value, "t2");
    assert_eq!(
        fresh.conflicts,
        vec![ConflictCopy {
            favorite_id: rid(9),
            field: ConflictField::Title,
            a: side(Mv::Title.val(2), dot(2, 1), h(30)),
            b: side(Mv::Title.val(1), dot(1, 2), h(20)),
        }]
    );
    assert!(fresh.changed);
}

// ---------- multi-value fields: title, body, asset ----------

#[test]
fn mv_remote_newer_write_is_taken() {
    for f in MV {
        // Case: local = base; remote = base plus one later write of the field by device 2 at t=20.
        // Expected: the merged record equals the remote one (value "…1", dot (2,1), hlc 20,
        //           vv {1:1, 2:1}), no conflict, changed = true.
        let local = base();
        let mut remote = base();
        f.set(&mut remote, 2, 20, 1);
        let m = merge_favorite(Some(&local), &remote, &[]);
        assert_eq!(f.get(&m.record), side(f.val(1), dot(2, 1), h(20)), "{f:?}");
        assert_eq!(m.record.vv, vv(&[(1, 1), (2, 1)]), "{f:?}");
        assert_eq!(m.record, remote, "{f:?}");
        assert_eq!(m.conflicts, vec![], "{f:?}");
        assert!(m.changed, "{f:?}");
    }
}

#[test]
fn mv_local_newer_write_is_kept() {
    for f in MV {
        // Case: local = base plus a later write by device 2; remote = the older base.
        // Expected: the local record is returned unchanged, no conflict, changed = false.
        let mut local = base();
        f.set(&mut local, 2, 20, 1);
        let remote = base();
        let m = merge_favorite(Some(&local), &remote, &[]);
        assert_eq!(m.record, local, "{f:?}");
        assert_eq!(m.conflicts, vec![], "{f:?}");
        assert!(!m.changed, "{f:?}");
    }
}

#[test]
fn mv_identical_records_merge_to_no_change() {
    for f in MV {
        // Case: local and remote are the same record (same write, same version vector).
        // Expected: unchanged record, no conflict, changed = false.
        let mut local = base();
        f.set(&mut local, 2, 20, 1);
        let m = merge_favorite(Some(&local), &local.clone(), &[]);
        assert_eq!(m.record, local, "{f:?}");
        assert_eq!(m.conflicts, vec![], "{f:?}");
        assert!(!m.changed, "{f:?}");
    }
}

#[test]
fn mv_concurrent_different_values_keep_both_with_lww_live_value() {
    for f in MV {
        // Case: device 1 writes value 1 at t=20 and device 2 writes value 2 at t=30, neither
        //       having seen the other.
        // Expected: (both merge directions) live value = value 2 with dot (2,1)@30; exactly one
        //           conflict with a = value 2 (2,1)@30 and b = value 1 (1,2)@20; vv {1:2, 2:1};
        //           changed = true on both sides.
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 30, 2);
        let expected = vec![ConflictCopy {
            favorite_id: rid(9),
            field: f.field(),
            a: side(f.val(2), dot(2, 1), h(30)),
            b: side(f.val(1), dot(1, 2), h(20)),
        }];
        let xy = merge_favorite(Some(&x), &y, &[]);
        let yx = merge_favorite(Some(&y), &x, &[]);
        assert_eq!(f.get(&xy.record), side(f.val(2), dot(2, 1), h(30)), "{f:?}");
        assert_eq!(xy.record.vv, vv(&[(1, 2), (2, 1)]), "{f:?}");
        assert_eq!(xy.conflicts, expected, "{f:?}");
        assert_eq!(yx.conflicts, expected, "{f:?}");
        assert_eq!(xy.record, yx.record, "{f:?}");
        assert!(xy.changed && yx.changed, "{f:?}");
        assert_eq!(conflicts_of(&xy.record), expected, "{f:?}");
    }
}

#[test]
fn mv_concurrent_writes_with_equal_hlc_break_the_tie_by_device_id() {
    for f in MV {
        // Case: devices 1 and 2 write different values concurrently at the same HLC (t=20).
        // Expected: the higher device id (2) is the live value; the conflict's b side is
        //           device 1's value; both merge directions agree.
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 20, 2);
        let xy = merge_favorite(Some(&x), &y, &[]);
        let yx = merge_favorite(Some(&y), &x, &[]);
        assert_eq!(f.get(&xy.record), side(f.val(2), dot(2, 1), h(20)), "{f:?}");
        assert_eq!(xy.conflicts.len(), 1, "{f:?}");
        assert_eq!(xy.conflicts[0].b, side(f.val(1), dot(1, 2), h(20)), "{f:?}");
        assert_eq!(xy.record, yx.record, "{f:?}");
        assert_eq!(xy.conflicts, yx.conflicts, "{f:?}");
    }
}

#[test]
fn mv_concurrent_writes_of_the_same_value_are_still_a_conflict() {
    for f in MV {
        // Case: devices 1 (t=20) and 2 (t=30) concurrently write the SAME value.
        // Expected: (characterization: conflicts are detected by concurrency, not by comparing
        //           values, architecture §6.1): one conflict whose two sides hold the same
        //           value with different dots, a = (2,1)@30, b = (1,2)@20.
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 5);
        f.set(&mut y, 2, 30, 5);
        let m = merge_favorite(Some(&x), &y, &[]);
        assert_eq!(
            m.conflicts,
            vec![ConflictCopy {
                favorite_id: rid(9),
                field: f.field(),
                a: side(f.val(5), dot(2, 1), h(30)),
                b: side(f.val(5), dot(1, 2), h(20)),
            }],
            "{f:?}"
        );
    }
}

#[test]
fn mv_three_way_concurrency_keeps_all_three_in_every_merge_order() {
    for f in MV {
        // Case: devices 1, 2 and 3 write values 1 (t=20), 2 (t=30) and 3 (t=25) concurrently;
        //       the three records are merged in all 6 orders and in both groupings.
        // Expected: always the same record; live value = value 2 (2,1)@30; two conflicts in
        //           newest-loser-first order: (a = value 2, b = value 3 (3,1)@25) then
        //           (a = value 2, b = value 1 (1,2)@20); vv {1:2, 2:1, 3:1}.
        let mut x = base();
        let mut y = base();
        let mut z = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 30, 2);
        f.set(&mut z, 3, 25, 3);
        let live = side(f.val(2), dot(2, 1), h(30));
        let expected = vec![
            ConflictCopy {
                favorite_id: rid(9),
                field: f.field(),
                a: live.clone(),
                b: side(f.val(3), dot(3, 1), h(25)),
            },
            ConflictCopy {
                favorite_id: rid(9),
                field: f.field(),
                a: live.clone(),
                b: side(f.val(1), dot(1, 2), h(20)),
            },
        ];
        let reference = join(&join(&x, &y), &z);
        assert_eq!(f.get(&reference), live, "{f:?}");
        assert_eq!(reference.vv, vv(&[(1, 2), (2, 1), (3, 1)]), "{f:?}");
        assert_eq!(conflicts_of(&reference), expected, "{f:?}");
        let recs = [&x, &y, &z];
        for (i, j, k) in [
            (0, 1, 2),
            (0, 2, 1),
            (1, 0, 2),
            (1, 2, 0),
            (2, 0, 1),
            (2, 1, 0),
        ] {
            let left = join(&join(recs[i], recs[j]), recs[k]);
            let right = join(recs[i], &join(recs[j], recs[k]));
            assert_eq!(left, reference, "{f:?} left fold {i}{j}{k}");
            assert_eq!(right, reference, "{f:?} right fold {i}{j}{k}");
        }
    }
}

#[test]
fn mv_write_that_saw_both_sides_clears_the_conflict_everywhere() {
    for f in MV {
        // Case: a conflict (value 2 live, value 1 losing) is resolved on device 1 at t=40 by
        //       keeping the losing side b; the resolved record then reaches a replica that
        //       still holds the conflict, and a replica that only has one of the two writes.
        // Expected: the resolved record has value 1 with dot (1,3)@40 and no conflict; after
        //           merging it, both other replicas equal it, with no conflict.
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 30, 2);
        let merged = merge_favorite(Some(&x), &y, &[]);
        let mut resolved = merged.record.clone();
        edit::resolve_conflict(&mut resolved, dev(1), h(40), &merged.conflicts[0], true);
        assert_eq!(f.get(&resolved), side(f.val(1), dot(1, 3), h(40)), "{f:?}");
        assert_eq!(conflicts_of(&resolved), vec![], "{f:?}");
        assert!(!resolved.extra.contains_key(CONFLICTS_KEY), "{f:?}");

        let other = merge_favorite(Some(&merged.record), &resolved, &merged.conflicts);
        assert_eq!(other.record, resolved, "{f:?}");
        assert_eq!(other.conflicts, vec![], "{f:?}");
        assert!(other.changed, "{f:?}");

        let behind = merge_favorite(Some(&y), &resolved, &[]);
        assert_eq!(behind.record, resolved, "{f:?}");
        assert_eq!(behind.conflicts, vec![], "{f:?}");
    }
}

#[test]
fn mv_keeping_the_live_side_also_clears_the_conflict() {
    for f in MV {
        // Case: the same conflict resolved on device 2 at t=40 by keeping the live side a.
        // Expected: value 2 rewritten with dot (2,2)@40, no conflict; an old replica that
        //           still has the conflict ends up equal after merging.
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 30, 2);
        let merged = merge_favorite(Some(&x), &y, &[]);
        let mut resolved = merged.record.clone();
        edit::resolve_conflict(&mut resolved, dev(2), h(40), &merged.conflicts[0], false);
        assert_eq!(f.get(&resolved), side(f.val(2), dot(2, 2), h(40)), "{f:?}");
        assert_eq!(conflicts_of(&resolved), vec![], "{f:?}");
        let other = merge_favorite(Some(&merged.record), &resolved, &merged.conflicts);
        assert_eq!(other.record, resolved, "{f:?}");
        assert_eq!(other.conflicts, vec![], "{f:?}");
    }
}

#[test]
fn mv_new_concurrent_write_joins_an_existing_conflict() {
    for f in MV {
        // Case: replica M holds the conflict value 2 (2,1)@30 vs value 1 (1,2)@20; device 3,
        //       which only ever saw the base record, writes value 3 at t=50.
        // Expected: three siblings: live = value 3 (3,1)@50, conflicts (3 vs 2) then (3 vs 1).
        let mut x = base();
        let mut y = base();
        let mut z = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 30, 2);
        f.set(&mut z, 3, 50, 3);
        let m = join(&x, &y);
        let r = merge_favorite(Some(&m), &z, &conflicts_of(&m));
        let live = side(f.val(3), dot(3, 1), h(50));
        assert_eq!(f.get(&r.record), live, "{f:?}");
        assert_eq!(
            r.conflicts,
            vec![
                ConflictCopy {
                    favorite_id: rid(9),
                    field: f.field(),
                    a: live.clone(),
                    b: side(f.val(2), dot(2, 1), h(30)),
                },
                ConflictCopy {
                    favorite_id: rid(9),
                    field: f.field(),
                    a: live.clone(),
                    b: side(f.val(1), dot(1, 2), h(20)),
                },
            ],
            "{f:?}"
        );
        assert_eq!(join(&z, &m), r.record, "{f:?} commutes");
    }
}

#[test]
fn mv_write_that_saw_only_one_side_replaces_that_side_only() {
    for f in MV {
        // Case: replica M holds the conflict value 2 (2,1)@30 vs value 1 (1,2)@20. Device 2,
        //       which never saw device 1's write, writes value 4 at t=40 on top of its own.
        // Expected: device 2's old sibling is replaced, device 1's stays: live = value 4
        //           (2,2)@40 and one conflict (a = value 4, b = value 1 (1,2)@20).
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 30, 2);
        let m = join(&x, &y);
        let mut y2 = y.clone();
        f.set(&mut y2, 2, 40, 4);
        let r = merge_favorite(Some(&m), &y2, &conflicts_of(&m));
        let live = side(f.val(4), dot(2, 2), h(40));
        assert_eq!(f.get(&r.record), live, "{f:?}");
        assert_eq!(
            r.conflicts,
            vec![ConflictCopy {
                favorite_id: rid(9),
                field: f.field(),
                a: live,
                b: side(f.val(1), dot(1, 2), h(20)),
            }],
            "{f:?}"
        );
        assert_eq!(join(&y2, &m), r.record, "{f:?} commutes");
    }
}

#[test]
fn mv_merging_twice_changes_nothing() {
    for f in MV {
        // Case: a merged record with a conflict is merged again with each input and itself.
        // Expected: every repeat returns the same record and conflicts with changed = false.
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 30, 2);
        let m = merge_favorite(Some(&x), &y, &[]);
        for (label, again) in [("y", &y), ("x", &x), ("self", &m.record)] {
            let r = merge_favorite(Some(&m.record), again, &m.conflicts);
            assert_eq!(r.record, m.record, "{f:?} {label}");
            assert_eq!(r.conflicts, m.conflicts, "{f:?} {label}");
            assert!(!r.changed, "{f:?} {label}");
        }
    }
}

#[test]
fn conflicts_on_two_fields_are_listed_title_then_body_then_asset() {
    // Case: device 1 writes title, body and asset at t=20..22; device 2 writes all three
    //       concurrently at t=30..32.
    // Expected: three conflicts in the order title, body, asset, each with device 2's value
    //           as the live side a.
    let mut x = base();
    let mut y = base();
    for (i, f) in MV.into_iter().enumerate() {
        f.set(&mut x, 1, 20 + i as u64, 1);
        f.set(&mut y, 2, 30 + i as u64, 2);
    }
    let m = merge_favorite(Some(&x), &y, &[]);
    assert_eq!(
        m.conflicts.iter().map(|c| c.field).collect::<Vec<_>>(),
        vec![
            ConflictField::Title,
            ConflictField::Body,
            ConflictField::Asset
        ]
    );
    for (c, f) in m.conflicts.iter().zip(MV) {
        assert_eq!(c.a.value, f.val(2), "{f:?}");
        assert_eq!(c.b.value, f.val(1), "{f:?}");
    }
}

#[test]
fn edits_to_different_fields_merge_without_conflict() {
    // Case: device 1 edits the title at t=20, device 2 concurrently edits body (t=21),
    //       asset (t=22), notes (t=23), pin (t=24) and collection (t=25).
    // Expected: all six values are present, no conflict, both merge directions equal.
    let mut x = base();
    let mut y = base();
    Mv::Title.set(&mut x, 1, 20, 1);
    Mv::Body.set(&mut y, 2, 21, 2);
    Mv::Asset.set(&mut y, 2, 22, 2);
    Lww::Notes.set(&mut y, 2, 23, 2);
    Lww::Pinned.set(&mut y, 2, 24, 1);
    Lww::Collection.set(&mut y, 2, 25, 4);
    let m = merge_favorite(Some(&x), &y, &[]);
    assert_eq!(m.record.title.value, "t1");
    assert_eq!(m.record.body.value.as_deref(), Some("b2"));
    assert_eq!(m.record.asset.value, Some(asset(2)));
    assert_eq!(m.record.notes.value, "n2");
    assert!(m.record.pinned.value);
    assert_eq!(m.record.collection.value, Some(rid(4)));
    assert_eq!(m.conflicts, vec![]);
    assert_eq!(join(&y, &x), m.record);
}

#[test]
fn body_can_be_cleared_and_the_clear_conflicts_like_any_write() {
    // Case: device 1 clears the body (None) at t=20; device 2 concurrently writes "b2" at t=30.
    // Expected: live body "b2"; one body conflict whose b side is Text(None) (1,2)@20.
    let mut x = base();
    let mut y = base();
    edit::set_body(&mut x, dev(1), h(20), None);
    Mv::Body.set(&mut y, 2, 30, 2);
    let m = merge_favorite(Some(&x), &y, &[]);
    assert_eq!(m.record.body.value.as_deref(), Some("b2"));
    assert_eq!(
        m.conflicts,
        vec![ConflictCopy {
            favorite_id: rid(9),
            field: ConflictField::Body,
            a: side(Mv::Body.val(2), dot(2, 1), h(30)),
            b: side(ConflictValue::Text(None), dot(1, 2), h(20)),
        }]
    );
}

// ---------- siblings storage ----------

#[test]
fn siblings_are_ignored_once_the_field_has_another_dot() {
    // Case: a record with a title conflict is edited by a store that does not know the
    //       siblings key: it only replaces `title` (new dot (1,3)) and leaves `extra` alone.
    // Expected: conflicts_of reports nothing (the stored set names another winner), and
    //           normalize_favorite removes the stale key.
    let mut x = base();
    let mut y = base();
    Mv::Title.set(&mut x, 1, 20, 1);
    Mv::Title.set(&mut y, 2, 30, 2);
    let mut m = join(&x, &y);
    assert!(m.extra.contains_key(CONFLICTS_KEY));
    let (d, at) = m.begin_edit(dev(1), h(40));
    m.title = Field::new("plain".into(), d, at);
    assert_eq!(conflicts_of(&m), vec![]);
    assert!(m.extra.contains_key(CONFLICTS_KEY), "not yet normalized");
    normalize_favorite(&mut m);
    assert!(!m.extra.contains_key(CONFLICTS_KEY));
    assert_eq!(m.title.value, "plain");
}

#[test]
fn malformed_siblings_key_is_ignored_and_removed() {
    for (label, bad) in [
        ("text instead of bytes", ciborium::Value::Text("x".into())),
        ("garbage bytes", ciborium::Value::Bytes(vec![0xff, 0x00, 0x13])),
        ("empty bytes", ciborium::Value::Bytes(vec![])),
    ] {
        // Case: `extra["_lp_siblings"]` holds something that is not a valid sibling set.
        // Expected: no conflicts; merging with an equal clean record drops the key; the title
        //           stays "title".
        let mut rec = base();
        rec.extra.insert(CONFLICTS_KEY.into(), bad);
        assert_eq!(conflicts_of(&rec), vec![], "{label}");
        let m = merge_favorite(Some(&rec), &base(), &[]);
        assert!(!m.record.extra.contains_key(CONFLICTS_KEY), "{label}");
        assert_eq!(m.record, base(), "{label}");
        assert_eq!(m.conflicts, vec![], "{label}");
        assert!(m.changed, "{label}: the stored record lost the bad key");
    }
}

#[test]
fn stored_conflicts_are_used_only_when_the_record_lost_its_siblings() {
    // Case: a store kept the conflict list but stripped `extra` from the record; the same
    //       version (still with its siblings key) is merged from a peer.
    // Expected: the conflict (a = "t2", b = "t1") is kept and the record gets its siblings
    //           key back (it equals the peer's record).
    let mut x = base();
    let mut y = base();
    Mv::Title.set(&mut x, 1, 20, 1);
    Mv::Title.set(&mut y, 2, 30, 2);
    let m = merge_favorite(Some(&x), &y, &[]);
    let mut stripped = m.record.clone();
    stripped.extra.clear();
    let again = merge_favorite(Some(&stripped), &m.record, &m.conflicts);
    assert_eq!(again.conflicts, m.conflicts);
    assert_eq!(again.record, m.record);
    assert!(again.changed);

    // Case: the stripped record is merged with device 2's original write only (which has not
    //       seen device 1's write).
    // Expected: the same conflict, taken from the stored list.
    let from_y = merge_favorite(Some(&stripped), &y, &m.conflicts);
    assert_eq!(from_y.conflicts, m.conflicts);
    assert_eq!(from_y.record, m.record);

    // Case (characterization): the peer's copy has the same live title, covers device 1's
    //       write in its version vector and lists no sibling for it.
    // Expected: that reads as "the peer has already dropped that side": the stored conflict
    //           is cleared (multi-value register rule).
    let cleared = merge_favorite(Some(&stripped), &stripped.clone(), &m.conflicts);
    assert_eq!(cleared.conflicts, vec![]);
    assert!(cleared.changed);
}

#[test]
fn stored_conflicts_that_do_not_match_the_live_value_are_dropped() {
    // Case: the record has no siblings key; the stored list holds (1) a conflict of another
    //       favorite and (2) a conflict of this favorite whose sides are both not the live dot.
    // Expected: no conflicts after the merge; changed = true because the stored list differs.
    let local = base();
    let other_fav = ConflictCopy {
        favorite_id: rid(8),
        field: ConflictField::Title,
        a: side(ConflictValue::Text(Some("title".into())), dot(1, 1), h(10)),
        b: side(ConflictValue::Text(Some("zzz".into())), dot(2, 1), h(11)),
    };
    let unrelated = ConflictCopy {
        favorite_id: rid(9),
        field: ConflictField::Title,
        a: side(ConflictValue::Text(Some("p".into())), dot(3, 5), h(11)),
        b: side(ConflictValue::Text(Some("q".into())), dot(4, 5), h(12)),
    };
    let stored = vec![other_fav, unrelated];
    let m = merge_favorite(Some(&local), &local.clone(), &stored);
    assert_eq!(m.conflicts, vec![]);
    assert_eq!(m.record, local);
    assert!(m.changed);
}

#[test]
fn stored_conflict_fallback_accepts_the_live_value_on_either_side() {
    for live_is_a in [true, false] {
        // Case: no siblings key; the stored conflict names the live title dot (1,1) as side
        //       a (or as side b) and another write (2,1)@5 as the other side.
        // Expected: one conflict, normalized so that a = live "title" (1,1)@10 and
        //           b = "other" (2,1)@5.
        let local = base();
        let live = side(ConflictValue::Text(Some("title".into())), dot(1, 1), h(10));
        let other = side(ConflictValue::Text(Some("other".into())), dot(2, 1), h(5));
        let stored = ConflictCopy {
            favorite_id: rid(9),
            field: ConflictField::Title,
            a: if live_is_a { live.clone() } else { other.clone() },
            b: if live_is_a { other.clone() } else { live.clone() },
        };
        let m = merge_favorite(Some(&local), &local.clone(), &[stored]);
        assert_eq!(
            m.conflicts,
            vec![ConflictCopy {
                favorite_id: rid(9),
                field: ConflictField::Title,
                a: live,
                b: other,
            }],
            "live_is_a = {live_is_a}"
        );
    }
}

#[test]
fn inconsistent_histories_fall_back_to_last_writer_wins() {
    // Case: both records claim (in their version vectors) to have seen the other's title
    //       write, yet hold different title dots: local (1,2)@20 "t1", remote (2,2)@30 "t2",
    //       both with vv {1:2, 2:2}. This cannot come from honest replicas.
    // Expected: no panic, no conflict, the later write "t2" wins in both directions.
    let mut l = base();
    let mut r = base();
    Mv::Title.set(&mut l, 1, 20, 1);
    Mv::Title.set(&mut r, 2, 29, 9);
    Mv::Title.set(&mut r, 2, 30, 2);
    l.vv = vv(&[(1, 2), (2, 2)]);
    r.vv = vv(&[(1, 2), (2, 2)]);
    let lr = merge_favorite(Some(&l), &r, &[]);
    let rl = merge_favorite(Some(&r), &l, &[]);
    assert_eq!(lr.record.title, Field::new("t2".to_string(), dot(2, 2), h(30)));
    assert_eq!(rl.record.title, lr.record.title);
    assert_eq!(lr.conflicts, vec![]);
    assert_eq!(rl.conflicts, vec![]);
}

// ---------- single-value fields: collection, pinned, notes, deleted ----------

#[test]
fn lww_remote_newer_write_is_taken() {
    for f in LWW {
        // Case: local = base; remote = base plus edit 1 of the field by device 2 at t=20.
        // Expected: field = edit 1's value with dot (2,1)@20; record equals the remote one;
        //           no conflict; changed = true.
        let local = base();
        let mut remote = base();
        f.set(&mut remote, 2, 20, 1);
        let m = merge_favorite(Some(&local), &remote, &[]);
        assert_eq!(f.get(&m.record), (f.val(1, 20), dot(2, 1), h(20)), "{f:?}");
        assert_eq!(m.record, remote, "{f:?}");
        assert_eq!(m.conflicts, vec![], "{f:?}");
        assert!(m.changed, "{f:?}");
    }
}

#[test]
fn lww_local_newer_write_is_kept() {
    for f in LWW {
        // Case: local = base plus edit 1 by device 2 at t=20; remote = the older base.
        // Expected: local record unchanged, changed = false.
        let mut local = base();
        f.set(&mut local, 2, 20, 1);
        let m = merge_favorite(Some(&local), &base(), &[]);
        assert_eq!(m.record, local, "{f:?}");
        assert!(!m.changed, "{f:?}");
    }
}

#[test]
fn lww_causally_newer_write_wins_even_with_an_older_clock() {
    for f in LWW {
        // Case: device 1 writes edit 1 at t=50; device 2 sees it and then writes edit 2 with
        //       a clock that is behind (t=20). The old and the new record are merged.
        // Expected: edit 2 wins in both directions (it has seen edit 1): dot (2,1)@20.
        let mut first = base();
        f.set(&mut first, 1, 50, 1);
        let mut second = first.clone();
        f.set(&mut second, 2, 20, 2);
        for (label, m) in [
            ("old←new", join(&first, &second)),
            ("new←old", join(&second, &first)),
        ] {
            assert_eq!(f.get(&m), (f.val(2, 20), dot(2, 1), h(20)), "{f:?} {label}");
        }
    }
}

#[test]
fn lww_concurrent_writes_resolve_by_hlc_without_conflict() {
    for f in LWW {
        for (label, at1, at2, winner) in [("device 1 later", 40, 30, 1u8), ("device 2 later", 20, 30, 2)] {
            // Case: device 1 writes edit 1 at `at1` and device 2 writes edit 2 at `at2`,
            //       concurrently.
            // Expected: the write with the later HLC wins in both merge directions, there is
            //           no conflict, and vv = {1:2, 2:1}.
            let mut x = base();
            let mut y = base();
            f.set(&mut x, 1, at1, 1);
            f.set(&mut y, 2, at2, 2);
            let expected = if winner == 1 {
                (f.val(1, at1), dot(1, 2), h(at1))
            } else {
                (f.val(2, at2), dot(2, 1), h(at2))
            };
            let xy = merge_favorite(Some(&x), &y, &[]);
            let yx = merge_favorite(Some(&y), &x, &[]);
            assert_eq!(f.get(&xy.record), expected, "{f:?} {label}");
            assert_eq!(xy.record, yx.record, "{f:?} {label}");
            assert_eq!(xy.record.vv, vv(&[(1, 2), (2, 1)]), "{f:?} {label}");
            assert_eq!(xy.conflicts, vec![], "{f:?} {label}");
            assert_eq!(yx.conflicts, vec![], "{f:?} {label}");
        }
    }
}

#[test]
fn lww_concurrent_writes_with_equal_hlc_break_the_tie_by_device_id() {
    for f in LWW {
        // Case: devices 1 and 2 write concurrently at the same HLC t=20.
        // Expected: device 2 (higher id) wins in both directions: dot (2,1)@20.
        let mut x = base();
        let mut y = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 20, 2);
        assert_eq!(f.get(&join(&x, &y)), (f.val(2, 20), dot(2, 1), h(20)), "{f:?}");
        assert_eq!(f.get(&join(&y, &x)), (f.val(2, 20), dot(2, 1), h(20)), "{f:?}");
    }
}

#[test]
fn lww_three_way_concurrency_converges_in_every_order() {
    for f in LWW {
        // Case: devices 1, 2, 3 write edits 1 (t=20), 2 (t=40), 3 (t=30) concurrently.
        // Expected: edit 2 (latest HLC) wins whatever the merge order or grouping.
        let mut x = base();
        let mut y = base();
        let mut z = base();
        f.set(&mut x, 1, 20, 1);
        f.set(&mut y, 2, 40, 2);
        f.set(&mut z, 3, 30, 3);
        let reference = join(&join(&x, &y), &z);
        assert_eq!(f.get(&reference), (f.val(2, 40), dot(2, 1), h(40)), "{f:?}");
        let recs = [&x, &y, &z];
        for (i, j, k) in [(0, 2, 1), (1, 0, 2), (1, 2, 0), (2, 0, 1), (2, 1, 0)] {
            assert_eq!(join(&join(recs[i], recs[j]), recs[k]), reference, "{f:?}");
            assert_eq!(join(recs[i], &join(recs[j], recs[k])), reference, "{f:?}");
        }
    }
}

// Case: merge_lww on 8 local/remote field pairs (same dot, either side saw the other, concurrent later/earlier, ties, both saw both).
// Expected: the winning value per row as listed below: "l","l","r","r","l","r","l","r".
#[test]
fn merge_lww_direct_cases() {
    let f = |v: &str, d: Dot, at: u64| Field::new(v.to_string(), d, h(at));
    // (label, local field, local vv, remote field, remote vv, expected value)
    let rows = [
        // Case: both sides hold the same write. Expected: the local field.
        ("same dot", f("l", dot(1, 1), 10), vv(&[(1, 1)]), f("r", dot(1, 1), 99), vv(&[(1, 1)]), "l"),
        // Case: local has seen the remote write and overwrote it. Expected: local.
        ("local saw remote", f("l", dot(1, 2), 5), vv(&[(1, 2), (2, 1)]), f("r", dot(2, 1), 50), vv(&[(2, 1)]), "l"),
        // Case: remote has seen the local write and overwrote it. Expected: remote.
        ("remote saw local", f("l", dot(1, 1), 50), vv(&[(1, 1)]), f("r", dot(2, 1), 5), vv(&[(1, 1), (2, 1)]), "r"),
        // Case: neither has seen the other; remote HLC is later. Expected: remote.
        ("concurrent, remote later", f("l", dot(1, 1), 10), vv(&[(1, 1)]), f("r", dot(2, 1), 11), vv(&[(2, 1)]), "r"),
        // Case: neither has seen the other; local HLC is later. Expected: local.
        ("concurrent, local later", f("l", dot(1, 1), 12), vv(&[(1, 1)]), f("r", dot(2, 1), 11), vv(&[(2, 1)]), "l"),
        // Case: concurrent, same HLC; the remote device id is higher. Expected: remote.
        ("concurrent tie, higher device", f("l", dot(1, 1), 10), vv(&[(1, 1)]), f("r", dot(2, 1), 10), vv(&[(2, 1)]), "r"),
        // Case: same HLC and device, different counters (not honest). Expected: higher counter.
        ("same device tie, higher counter", f("l", dot(1, 3), 10), vv(&[(1, 3)]), f("r", dot(1, 2), 10), vv(&[(1, 2)]), "l"),
        // Case: both vectors cover both dots but the dots differ (not honest). Expected: later HLC.
        ("both saw both", f("l", dot(1, 1), 10), vv(&[(1, 1), (2, 1)]), f("r", dot(2, 1), 20), vv(&[(1, 1), (2, 1)]), "r"),
    ];
    for (label, l, lvv, r, rvv, expected) in rows {
        assert_eq!(merge_lww(&l, &lvv, &r, &rvv).value, expected, "{label}");
    }
}

// ---------- delete, restore, purge ----------

#[test]
fn delete_versus_each_concurrent_edit_stays_in_trash_with_the_edit() {
    // (label, edit by device 2 at t=30, check on the merged record)
    type Edit = fn(&mut FavoriteRecord);
    type Check = fn(&FavoriteRecord) -> bool;
    let rows: [(&str, Edit, Check); 7] = [
        ("title", |r| Mv::Title.set(r, 2, 30, 2), |m| m.title.value == "t2"),
        ("body", |r| Mv::Body.set(r, 2, 30, 2), |m| m.body.value.as_deref() == Some("b2")),
        ("asset", |r| Mv::Asset.set(r, 2, 30, 2), |m| m.asset.value == Some(asset(2))),
        ("notes", |r| Lww::Notes.set(r, 2, 30, 2), |m| m.notes.value == "n2"),
        ("pinned", |r| Lww::Pinned.set(r, 2, 30, 1), |m| m.pinned.value),
        ("collection", |r| Lww::Collection.set(r, 2, 30, 4), |m| m.collection.value == Some(rid(4))),
        ("tag", |r| edit::add_tag(r, dev(2), h(30), "work"), |m| m.tags.tags() == vec!["work".to_string()]),
    ];
    for (label, edit_fn, check) in rows {
        // Case: device 1 deletes at t=20 while device 2 concurrently edits one field at t=30
        //       (a later clock than the delete).
        // Expected: (both directions) the record is in Recently Deleted (deleted = Some(t=20),
        //           dot (1,2)), the edit is merged in, there is no conflict, nothing is live.
        let mut del = base();
        let mut ed = base();
        edit::delete(&mut del, dev(1), h(20));
        edit_fn(&mut ed);
        let a = merge_favorite(Some(&del), &ed, &[]);
        let b = merge_favorite(Some(&ed), &del, &[]);
        assert_eq!(a.record, b.record, "{label}");
        assert_eq!(a.record.deleted, Field::new(Some(h(20)), dot(1, 2), h(20)), "{label}");
        assert!(a.record.in_trash() && !a.record.is_live(), "{label}");
        assert!(check(&a.record), "{label}: edit merged in");
        assert_eq!(a.conflicts, vec![], "{label}");
        assert_eq!(b.conflicts, vec![], "{label}");
    }
}

#[test]
fn delete_versus_concurrent_delete_keeps_the_later_delete() {
    // Case: device 1 deletes at t=20, device 2 deletes concurrently at t=30.
    // Expected: in trash; deleted = Some(t=30) with dot (2,1); same in both directions.
    let mut x = base();
    let mut y = base();
    edit::delete(&mut x, dev(1), h(20));
    edit::delete(&mut y, dev(2), h(30));
    let a = join(&x, &y);
    assert_eq!(a.deleted, Field::new(Some(h(30)), dot(2, 1), h(30)));
    assert!(a.in_trash());
    assert_eq!(join(&y, &x), a);
}

#[test]
fn restore_after_delete_brings_back_the_concurrently_edited_version() {
    // Case: device 1 deletes at t=20; device 2 concurrently edits the title at t=30; after
    //       merging, device 1 restores at t=40.
    // Expected: live again, title "t2", deleted = None with dot (1,3)@40, no conflict; a
    //           replica that still has the trashed copy becomes live after merging.
    let mut del = base();
    let mut ed = base();
    edit::delete(&mut del, dev(1), h(20));
    Mv::Title.set(&mut ed, 2, 30, 2);
    let trashed = join(&del, &ed);
    let mut restored = trashed.clone();
    edit::restore(&mut restored, dev(1), h(40));
    assert!(restored.is_live());
    assert_eq!(restored.title.value, "t2");
    assert_eq!(restored.deleted, Field::new(None, dot(1, 3), h(40)));
    let other = merge_favorite(Some(&trashed), &restored, &[]);
    assert_eq!(other.record, restored);
    assert!(other.record.is_live());
    assert_eq!(other.conflicts, vec![]);
}

#[test]
fn restore_versus_concurrent_edit_is_live_with_the_edit() {
    // Case: both devices hold the trashed record (deleted by device 1 at t=20). Device 1
    //       restores at t=30; device 2 concurrently edits the body at t=35 in the trash copy.
    // Expected: live, body "b2", no conflict, both directions equal.
    let mut trashed = base();
    edit::delete(&mut trashed, dev(1), h(20));
    let mut restored = trashed.clone();
    edit::restore(&mut restored, dev(1), h(30));
    let mut edited = trashed.clone();
    Mv::Body.set(&mut edited, 2, 35, 2);
    let a = merge_favorite(Some(&restored), &edited, &[]);
    let b = merge_favorite(Some(&edited), &restored, &[]);
    assert_eq!(a.record, b.record);
    assert!(a.record.is_live());
    assert_eq!(a.record.body.value.as_deref(), Some("b2"));
    assert_eq!(a.conflicts, vec![]);
}

#[test]
fn restore_versus_concurrent_second_delete_resolves_by_hlc() {
    for (label, restore_at, delete_at, live) in [
        ("delete later", 30, 40, false),
        ("restore later", 40, 30, true),
    ] {
        // Case: both devices hold the trashed record. Device 1 restores at `restore_at`;
        //       device 2 concurrently deletes it again at `delete_at`.
        // Expected: last writer wins: live only if the restore has the later HLC.
        let mut trashed = base();
        edit::delete(&mut trashed, dev(1), h(20));
        let mut restored = trashed.clone();
        edit::restore(&mut restored, dev(1), h(restore_at));
        let mut redeleted = trashed.clone();
        edit::delete(&mut redeleted, dev(2), h(delete_at));
        let a = join(&restored, &redeleted);
        assert_eq!(a.is_live(), live, "{label}");
        assert_eq!(a.in_trash(), !live, "{label}");
        assert_eq!(join(&redeleted, &restored), a, "{label}");
    }
}

#[test]
fn purge_clears_content_and_keeps_identity() {
    // Case: a favorite with title, body, asset, notes, pin, collection, a tag and an unknown
    //       field is deleted at t=30 and purged.
    // Expected: purged = true; title "", body None, asset None, notes "", collection None,
    //           pinned false, no tags, no extra; id, dots, vv and `deleted` are unchanged; the
    //           record is neither live nor in trash; purging again changes nothing.
    let mut f = base();
    Mv::Asset.set(&mut f, 1, 20, 1);
    Lww::Notes.set(&mut f, 1, 21, 1);
    Lww::Pinned.set(&mut f, 1, 22, 1);
    Lww::Collection.set(&mut f, 1, 23, 4);
    edit::add_tag(&mut f, dev(1), h(24), "work");
    f.extra
        .insert("future".into(), ciborium::Value::Integer(1.into()));
    edit::delete(&mut f, dev(1), h(30));
    let before = f.clone();
    purge_favorite(&mut f);
    assert!(f.purged);
    assert_eq!(f.title.value, "");
    assert_eq!(f.body.value, None);
    assert_eq!(f.asset.value, None);
    assert_eq!(f.notes.value, "");
    assert_eq!(f.collection.value, None);
    assert!(!f.pinned.value);
    assert_eq!(f.tags.tags(), Vec::<String>::new());
    assert!(f.extra.is_empty());
    assert_eq!(f.id, before.id);
    assert_eq!(f.vv, before.vv);
    assert_eq!(f.title.dot, before.title.dot);
    assert_eq!(f.asset.dot, before.asset.dot);
    assert_eq!(f.deleted, before.deleted);
    assert!(!f.is_live() && !f.in_trash());
    let once = f.clone();
    purge_favorite(&mut f);
    assert_eq!(f, once);
    assert_eq!(conflicts_of(&f), vec![]);
}

#[test]
fn purge_dominates_every_concurrent_edit() {
    type EditFn = fn(&mut FavoriteRecord);
    let rows: [(&str, EditFn); 6] = [
        ("title", |r| Mv::Title.set(r, 2, 40, 2)),
        ("body", |r| Mv::Body.set(r, 2, 40, 2)),
        ("asset", |r| Mv::Asset.set(r, 2, 40, 2)),
        ("notes+pin+collection", |r| {
            Lww::Notes.set(r, 2, 40, 2);
            Lww::Pinned.set(r, 2, 41, 1);
            Lww::Collection.set(r, 2, 42, 4);
        }),
        ("tag", |r| edit::add_tag(r, dev(2), h(40), "work")),
        ("restore", |r| edit::restore(r, dev(2), h(40))),
    ];
    for (label, edit_fn) in rows {
        // Case: device 1 deletes (t=20) and purges; device 2 concurrently makes a later edit.
        // Expected: (both directions) purged, all content empty, no tags, no conflicts, not
        //           live; the version vector still covers both devices' writes.
        let mut p = base();
        edit::delete(&mut p, dev(1), h(20));
        purge_favorite(&mut p);
        let mut e = base();
        edit_fn(&mut e);
        let a = merge_favorite(Some(&p), &e, &[]);
        let b = merge_favorite(Some(&e), &p, &[]);
        assert_eq!(a.record, b.record, "{label}");
        assert!(a.record.purged && !a.record.is_live() && !a.record.in_trash(), "{label}");
        assert_eq!(a.record.title.value, "", "{label}");
        assert_eq!(a.record.body.value, None, "{label}");
        assert_eq!(a.record.asset.value, None, "{label}");
        assert_eq!(a.record.notes.value, "", "{label}");
        assert_eq!(a.record.collection.value, None, "{label}");
        assert!(!a.record.pinned.value, "{label}");
        assert_eq!(a.record.tags.tags(), Vec::<String>::new(), "{label}");
        assert_eq!(a.conflicts, vec![], "{label}");
        assert_eq!(b.conflicts, vec![], "{label}");
        assert_eq!(a.record.vv.get(&dev(1)), 2, "{label}");
        assert!(a.record.vv.get(&dev(2)) >= 1, "{label}");
        assert!(b.changed, "{label}: the editing replica must store the tombstone");
    }
}

#[test]
fn purge_clears_an_existing_conflict() {
    // Case: a replica holds a title conflict; a purged tombstone of the same favorite arrives.
    // Expected: purged, no conflicts, no siblings key, changed = true.
    let mut x = base();
    let mut y = base();
    Mv::Title.set(&mut x, 1, 20, 1);
    Mv::Title.set(&mut y, 2, 30, 2);
    let m = merge_favorite(Some(&x), &y, &[]);
    let mut tomb = base();
    edit::delete(&mut tomb, dev(3), h(40));
    purge_favorite(&mut tomb);
    let r = merge_favorite(Some(&m.record), &tomb, &m.conflicts);
    assert!(r.record.purged);
    assert_eq!(r.conflicts, vec![]);
    assert!(r.record.extra.is_empty());
    assert!(r.changed);
}

#[test]
fn two_purged_tombstones_merge_to_the_same_tombstone() {
    // Case: both replicas hold the same purged tombstone.
    // Expected: unchanged, changed = false.
    let mut p = base();
    edit::delete(&mut p, dev(1), h(20));
    purge_favorite(&mut p);
    let m = merge_favorite(Some(&p), &p.clone(), &[]);
    assert_eq!(m.record, p);
    assert!(!m.changed);
}

#[test]
fn unknown_purged_tombstone_is_stored_as_tombstone() {
    // Case: this device never saw the favorite; a purged tombstone arrives that (wrongly)
    //       still carries a title.
    // Expected: stored purged with the title cleared, no conflicts.
    let mut p = base();
    edit::delete(&mut p, dev(1), h(20));
    p.purged = true; // content not cleared by the sender
    let m = merge_favorite(None, &p, &[]);
    assert!(m.record.purged);
    assert_eq!(m.record.title.value, "");
    assert_eq!(m.record.body.value, None);
    assert_eq!(m.conflicts, vec![]);
}

// ---------- tags ----------

// Case: 8 scripted tag add/remove sequences on two replicas of the same favorite, merged.
// Expected: the merged tag list equals each row's listed tags (e.g. [a], [a, b], [a], [], [], [a], ...).
#[test]
fn tag_matrix() {
    // Every row starts from the base record held by devices 1 and 2.
    type Script = fn(&mut FavoriteRecord, &mut FavoriteRecord);
    let rows: [(&str, Script, &[&str]); 8] = [
        // Case: device 1 adds "a". Expected: tags = [a].
        ("add on one side", |x, _| edit::add_tag(x, dev(1), h(20), "a"), &["a"]),
        // Case: device 1 adds "a", device 2 adds "b" concurrently. Expected: [a, b].
        (
            "concurrent adds of different tags",
            |x, y| {
                edit::add_tag(x, dev(1), h(20), "b");
                edit::add_tag(y, dev(2), h(21), "a");
            },
            &["a", "b"],
        ),
        // Case: both devices add "a" concurrently; device 1 then removes it (it only saw its
        //       own add). Expected: [a] (device 2's add was not observed by the remove).
        (
            "concurrent adds of the same tag, one removed",
            |x, y| {
                edit::add_tag(x, dev(1), h(20), "a");
                edit::add_tag(y, dev(2), h(21), "a");
                edit::remove_tag(x, dev(1), h(22), "a");
            },
            &["a"],
        ),
        // Case: device 1 adds "a" and removes it again. Expected: [].
        (
            "add then remove on one side",
            |x, _| {
                edit::add_tag(x, dev(1), h(20), "a");
                edit::remove_tag(x, dev(1), h(21), "a");
            },
            &[],
        ),
        // Case: device 1 removes a tag that was never added. Expected: [].
        ("remove of unknown tag", |x, _| edit::remove_tag(x, dev(1), h(20), "ghost"), &[]),
        // Case: device 1 adds "a" twice. Expected: [a] once.
        (
            "add twice",
            |x, _| {
                edit::add_tag(x, dev(1), h(20), "a");
                edit::add_tag(x, dev(1), h(21), "a");
            },
            &["a"],
        ),
        // Case: tags with CJK, emoji and different case. Expected: all kept, byte order.
        (
            "unicode and case",
            |x, y| {
                edit::add_tag(x, dev(1), h(20), "工作");
                edit::add_tag(x, dev(1), h(21), "Work");
                edit::add_tag(y, dev(2), h(22), "work");
                edit::add_tag(y, dev(2), h(23), "🎉");
            },
            &["Work", "work", "工作", "🎉"],
        ),
        // Case: device 1 adds the empty tag. Expected (characterization): it is kept as "".
        ("empty tag", |x, _| edit::add_tag(x, dev(1), h(20), ""), &[""]),
    ];
    for (label, script, expected) in rows {
        let mut x = base();
        let mut y = base();
        script(&mut x, &mut y);
        let expected: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
        assert_eq!(join(&x, &y).tags.tags(), expected, "{label} (x←y)");
        assert_eq!(join(&y, &x).tags.tags(), expected, "{label} (y←x)");
        assert_eq!(join(&x, &y), join(&y, &x), "{label} commutes");
    }
}

#[test]
fn tag_removed_after_seeing_every_add_stays_removed() {
    // Case: devices 1 and 2 both add "a"; device 1 merges device 2's record and then removes
    //       "a"; device 2's old record (still containing its add) is merged in again.
    // Expected: "a" stays removed in both merge directions (removes are remembered).
    let mut x = base();
    let mut y = base();
    edit::add_tag(&mut x, dev(1), h(20), "a");
    edit::add_tag(&mut y, dev(2), h(21), "a");
    let mut m = join(&x, &y);
    edit::remove_tag(&mut m, dev(1), h(30), "a");
    assert!(!m.tags.contains("a"));
    assert!(!join(&m, &y).tags.contains("a"));
    assert!(!join(&y, &m).tags.contains("a"));
}

#[test]
fn tag_readded_concurrently_with_a_remove_wins() {
    // Case: both hold tag "a". Device 2 removes it at t=30; device 1 concurrently adds it
    //       again at t=25 (an earlier clock).
    // Expected: add wins: "a" is present in both directions.
    let mut x = base();
    edit::add_tag(&mut x, dev(1), h(20), "a");
    let mut y = x.clone();
    edit::remove_tag(&mut y, dev(2), h(30), "a");
    edit::add_tag(&mut x, dev(1), h(25), "a");
    assert_eq!(join(&x, &y).tags.tags(), vec!["a".to_string()]);
    assert_eq!(join(&y, &x).tags.tags(), vec!["a".to_string()]);
}

#[test]
fn tag_pin_and_move_concurrent_with_body_edit_all_apply() {
    // Case: device 1 edits the body at t=20; device 2 concurrently pins (t=21), tags "x"
    //       (t=22) and moves to collection 4 (t=23).
    // Expected: body "b1", pinned, tags [x], collection 4, no conflict, vv {1:2, 2:3}.
    let mut x = base();
    let mut y = base();
    Mv::Body.set(&mut x, 1, 20, 1);
    Lww::Pinned.set(&mut y, 2, 21, 1);
    edit::add_tag(&mut y, dev(2), h(22), "x");
    Lww::Collection.set(&mut y, 2, 23, 4);
    let m = merge_favorite(Some(&x), &y, &[]);
    assert_eq!(m.record.body.value.as_deref(), Some("b1"));
    assert!(m.record.pinned.value);
    assert_eq!(m.record.tags.tags(), vec!["x".to_string()]);
    assert_eq!(m.record.collection.value, Some(rid(4)));
    assert_eq!(m.record.vv, vv(&[(1, 2), (2, 3)]));
    assert_eq!(m.conflicts, vec![]);
    assert_eq!(join(&y, &x), m.record);
}

// ---------- unknown fields ----------

fn int(n: i64) -> ciborium::Value {
    ciborium::Value::Integer(n.into())
}

#[test]
fn unknown_field_clash_matrix() {
    type Script = fn(&mut FavoriteRecord, &mut FavoriteRecord);
    let rows: [(&str, Script, i64); 4] = [
        // Case: y was written after seeing x (y's vector is strictly newer) and changed k.
        // Expected: y's value 2 wins.
        (
            "causally newer side wins",
            |x, y| {
                x.extra.insert("k".into(), int(1));
                *y = x.clone();
                Lww::Notes.set(y, 2, 5, 2); // an older clock does not matter
                y.extra.insert("k".into(), int(2));
            },
            2,
        ),
        // Case: concurrent records; x's last write is at t=40, y's at t=30.
        // Expected: the side with the later last write (x, value 1) wins.
        (
            "concurrent: later last write wins",
            |x, y| {
                Lww::Notes.set(x, 1, 40, 1);
                x.extra.insert("k".into(), int(1));
                Lww::Notes.set(y, 2, 30, 2);
                y.extra.insert("k".into(), int(2));
            },
            1,
        ),
        // Case: same version vector and same last write, different values of k.
        // Expected: the value with the larger CBOR encoding (2) wins.
        (
            "equal vectors: larger encoding wins",
            |x, y| {
                x.extra.insert("k".into(), int(1));
                y.extra.insert("k".into(), int(2));
            },
            2,
        ),
        // Case: both sides hold the same value.
        // Expected: that value (7).
        (
            "same value",
            |x, y| {
                Lww::Notes.set(x, 1, 40, 1);
                x.extra.insert("k".into(), int(7));
                Lww::Notes.set(y, 2, 30, 2);
                y.extra.insert("k".into(), int(7));
            },
            7,
        ),
    ];
    for (label, script, expected) in rows {
        let mut x = base();
        let mut y = base();
        script(&mut x, &mut y);
        assert_eq!(join(&x, &y).extra.get("k"), Some(&int(expected)), "{label} (x←y)");
        assert_eq!(join(&y, &x).extra.get("k"), Some(&int(expected)), "{label} (y←x)");
    }
}

#[test]
fn unknown_fields_on_one_side_only_are_kept() {
    // Case: x holds unknown field "only_x", y holds "only_y" (nested map value), concurrent.
    // Expected: the merged record holds both, values untouched, in both directions.
    let nested = ciborium::Value::Map(vec![(ciborium::Value::Text("n".into()), int(3))]);
    let mut x = base();
    let mut y = base();
    Lww::Notes.set(&mut x, 1, 20, 1);
    Lww::Notes.set(&mut y, 2, 30, 2);
    x.extra.insert("only_x".into(), int(1));
    y.extra.insert("only_y".into(), nested.clone());
    for m in [join(&x, &y), join(&y, &x)] {
        assert_eq!(m.extra.get("only_x"), Some(&int(1)));
        assert_eq!(m.extra.get("only_y"), Some(&nested));
        assert_eq!(m.extra.len(), 2);
    }
}

// ---------- immutable fields ----------

// Case: two copies differ in created / origin device / kind (3 rows), merged in both directions.
// Expected: both merges keep the smaller (created, origin_device, kind) triple listed for each row.
#[test]
fn differing_immutable_fields_resolve_to_the_smaller_triple() {
    type Triple = (u64, u8, FavoriteKind);
    let rows: [(&str, u64, u8, FavoriteKind, Triple); 3] = [
        // Case: the other copy says created t=5 (earlier). Expected: its whole triple wins.
        ("earlier created", 5, 2, FavoriteKind::Link, (5, 2, FavoriteKind::Link)),
        // Case: same created, the other copy names origin device 0 < 1. Expected: it wins.
        ("lower origin device", 10, 0, FavoriteKind::Text, (10, 0, FavoriteKind::Text)),
        // Case: same created and origin, kind "link" < "text". Expected: link.
        ("smaller kind name", 10, 1, FavoriteKind::Link, (10, 1, FavoriteKind::Link)),
    ];
    for (label, created, origin, kind, expected) in rows {
        let x = base();
        let mut y = base();
        y.created = h(created);
        y.origin_device = dev(origin);
        y.kind = kind;
        for m in [join(&x, &y), join(&y, &x)] {
            assert_eq!(
                (m.created, m.origin_device, m.kind),
                (h(expected.0), dev(expected.1), expected.2),
                "{label}"
            );
        }
    }
}

// ---------- visibility register ----------

// Case: merge_visibility with none, local only, remote only, and concurrent Team@20 vs Private@30 (both orders).
// Expected: None; the local Team field; the remote Private field; Private in both orders.
#[test]
fn merge_visibility_cases() {
    let team = Field::new(Visibility::Team, dot(1, 2), h(20));
    let private = Field::new(Visibility::Private(dev(1)), dot(2, 1), h(30));
    let (lvv, rvv) = (vv(&[(1, 2)]), vv(&[(1, 1), (2, 1)]));
    // Case: neither side has a visibility. Expected: None.
    assert_eq!(merge_visibility(&None, &lvv, &None, &rvv), None);
    // Case: only the local side has one. Expected: the local one.
    assert_eq!(
        merge_visibility(&Some(team.clone()), &lvv, &None, &rvv),
        Some(team.clone())
    );
    // Case: only the remote side has one. Expected: the remote one.
    assert_eq!(
        merge_visibility(&None, &lvv, &Some(private.clone()), &rvv),
        Some(private.clone())
    );
    // Case: concurrent Team@20 and Private@30. Expected: Private (later HLC), both directions.
    assert_eq!(
        merge_visibility(&Some(team.clone()), &lvv, &Some(private.clone()), &rvv),
        Some(private.clone())
    );
    assert_eq!(
        merge_visibility(&Some(private.clone()), &rvv, &Some(team), &lvv),
        Some(private)
    );
}

#[test]
fn explicit_visibility_beats_absent_even_when_the_other_side_is_newer() {
    // Case: device 1 shares the favorite (Team, dot (1,2)@20). Device 2, which has not seen
    //       that, edits the title at t=30. Both directions are merged.
    // Expected: visibility = Team (1,2)@20 and title "t2"; no conflict.
    let mut x = base();
    edit::set_visibility(&mut x, dev(1), h(20), Visibility::Team);
    let mut y = base();
    Mv::Title.set(&mut y, 2, 30, 2);
    for m in [join(&x, &y), join(&y, &x)] {
        assert_eq!(
            m.visibility,
            Some(Field::new(Visibility::Team, dot(1, 2), h(20)))
        );
        assert_eq!(m.title.value, "t2");
    }
}

#[test]
fn concurrent_share_and_unshare_resolve_by_hlc() {
    for (label, team_at, private_at, expected) in [
        ("private later", 20, 30, Visibility::Private(dev(1))),
        ("team later", 40, 30, Visibility::Team),
    ] {
        // Case: device 1 sets Team at `team_at`, device 2 sets Private(1) at `private_at`,
        //       concurrently.
        // Expected: the later write wins in both directions.
        let mut x = base();
        let mut y = base();
        edit::set_visibility(&mut x, dev(1), h(team_at), Visibility::Team);
        edit::set_visibility(&mut y, dev(2), h(private_at), Visibility::Private(dev(1)));
        assert_eq!(join(&x, &y).visibility.map(|f| f.value), Some(expected), "{label}");
        assert_eq!(join(&y, &x).visibility.map(|f| f.value), Some(expected), "{label}");
    }
}

// ---------- validation and stamps ----------

#[test]
fn validate_favorite_requires_every_dot_to_be_covered() {
    // Case: a well-formed record. Expected: valid.
    let mut ok = base();
    edit::set_visibility(&mut ok, dev(2), h(20), Visibility::Team);
    assert!(validate_favorite(&ok));

    type Break = fn(&mut FavoriteRecord);
    let rows: [(&str, Break); 10] = [
        ("title dot beyond vv", |r| r.title.dot = dot(1, 9)),
        ("body dot beyond vv", |r| r.body.dot = dot(1, 9)),
        ("asset dot beyond vv", |r| r.asset.dot = dot(1, 9)),
        ("collection dot beyond vv", |r| r.collection.dot = dot(1, 9)),
        ("pinned dot beyond vv", |r| r.pinned.dot = dot(1, 9)),
        ("notes dot beyond vv", |r| r.notes.dot = dot(1, 9)),
        ("deleted dot beyond vv", |r| r.deleted.dot = dot(1, 9)),
        ("visibility dot beyond vv", |r| {
            r.visibility = Some(Field::new(Visibility::Team, dot(2, 9), h(20)))
        }),
        ("dot of a device missing from vv", |r| r.title.dot = dot(5, 1)),
        ("counter zero", |r| r.notes.dot = dot(1, 0)),
    ];
    for (label, break_it) in rows {
        // Case: one dot is not covered by the record's version vector (or has counter 0).
        // Expected: invalid.
        let mut bad = ok.clone();
        break_it(&mut bad);
        assert!(!validate_favorite(&bad), "{label}");
    }
    // Case: an empty version vector. Expected: invalid.
    let mut empty = base();
    empty.vv = VersionVector::new();
    assert!(!validate_favorite(&empty));
}

// Case: a well-formed collection, then 7 copies each with one field dot not covered by the vv (or counter 0).
// Expected: validate_collection is true for the good one and false for each broken copy.
#[test]
fn validate_collection_requires_every_dot_to_be_covered() {
    // Case: a well-formed collection. Expected: valid.
    let mut ok = base_col();
    edit::set_collection_visibility(&mut ok, dev(2), h(20), Visibility::Team);
    assert!(validate_collection(&ok));

    type Break = fn(&mut CollectionRecord);
    let rows: [(&str, Break); 7] = [
        ("name", |r| r.name.dot = dot(1, 9)),
        ("parent", |r| r.parent.dot = dot(1, 9)),
        ("sort_key", |r| r.sort_key.dot = dot(1, 9)),
        ("color", |r| r.color.dot = dot(1, 9)),
        ("deleted", |r| r.deleted.dot = dot(1, 9)),
        ("visibility", |r| {
            r.visibility = Some(Field::new(Visibility::Team, dot(2, 9), h(20)))
        }),
        ("counter zero", |r| r.color.dot = dot(1, 0)),
    ];
    for (label, break_it) in rows {
        // Case: one field's dot is not covered (or has counter 0). Expected: invalid.
        let mut bad = ok.clone();
        break_it(&mut bad);
        assert!(!validate_collection(&bad), "{label}");
    }
}

#[test]
fn stamps_and_max_hlc() {
    // Case: favorite created at t=10 by device 1; notes written by device 2 at t=50;
    //       visibility written by device 3 at t=70.
    // Expected: favorite_stamp = (t=50, device 2) (visibility is not part of the stamp);
    //           favorite_max_hlc = t=70.
    let mut f = base();
    Lww::Notes.set(&mut f, 2, 50, 1);
    assert_eq!(favorite_stamp(&f), (h(50), dev(2)));
    assert_eq!(favorite_max_hlc(&f), h(50));
    edit::set_visibility(&mut f, dev(3), h(70), Visibility::Team);
    assert_eq!(favorite_stamp(&f), (h(50), dev(2)));
    assert_eq!(favorite_max_hlc(&f), h(70));
    // Case: `created` is later than every field write. Expected: max = created.
    let mut g = base();
    g.created = h(99);
    assert_eq!(favorite_max_hlc(&g), h(99));

    // Case: collection created at t=10; parent moved by device 2 at t=40; visibility at t=60.
    // Expected: collection_stamp = (t=40, device 2); collection_max_hlc = t=60.
    let mut c = base_col();
    edit::move_collection(&mut c, dev(2), h(40), Some(rid(3)));
    assert_eq!(collection_stamp(&c), (h(40), dev(2)));
    assert_eq!(collection_max_hlc(&c), h(40));
    edit::set_collection_visibility(&mut c, dev(3), h(60), Visibility::Team);
    assert_eq!(collection_stamp(&c), (h(40), dev(2)));
    assert_eq!(collection_max_hlc(&c), h(60));
}

#[test]
fn side_of_and_conflict_favorite() {
    // Case: the base record with an asset set by device 2 at t=20.
    // Expected: side_of returns each field's value, dot and hlc; conflict_favorite returns
    //           the conflict's favorite id.
    let mut f = base();
    Mv::Asset.set(&mut f, 2, 20, 3);
    assert_eq!(
        side_of(&f, ConflictField::Title),
        side(ConflictValue::Text(Some("title".into())), dot(1, 1), h(10))
    );
    assert_eq!(
        side_of(&f, ConflictField::Body),
        side(ConflictValue::Text(Some("body".into())), dot(1, 1), h(10))
    );
    assert_eq!(
        side_of(&f, ConflictField::Asset),
        side(ConflictValue::Asset(Some(asset(3))), dot(2, 1), h(20))
    );
    let c = ConflictCopy {
        favorite_id: rid(9),
        field: ConflictField::Title,
        a: side_of(&f, ConflictField::Title),
        b: side_of(&f, ConflictField::Title),
    };
    assert_eq!(conflict_favorite(&c), rid(9));
}

// ---------- collections ----------

/// The five last-writer-wins fields of a collection.
#[derive(Clone, Copy, Debug)]
enum Cf {
    Name,
    Parent,
    SortKey,
    Color,
    Deleted,
}

const CF: [Cf; 5] = [Cf::Name, Cf::Parent, Cf::SortKey, Cf::Color, Cf::Deleted];

impl Cf {
    fn set(self, rec: &mut CollectionRecord, d: u8, at: u64, n: u8) {
        match self {
            Cf::Name => edit::rename_collection(rec, dev(d), h(at), format!("name{n}")),
            Cf::Parent => edit::move_collection(rec, dev(d), h(at), Some(rid(n))),
            Cf::SortKey => {
                let (dt, hl) = rec.begin_edit(dev(d), h(at));
                rec.sort_key = Field::new(format!("k{n}"), dt, hl);
            }
            Cf::Color => {
                let (dt, hl) = rec.begin_edit(dev(d), h(at));
                rec.color = Field::new(n, dt, hl);
            }
            Cf::Deleted => edit::delete_collection(rec, dev(d), h(at)),
        }
    }
    fn get(self, rec: &CollectionRecord) -> (String, Dot, Hlc) {
        match self {
            Cf::Name => (format!("{:?}", rec.name.value), rec.name.dot, rec.name.hlc),
            Cf::Parent => (
                format!("{:?}", rec.parent.value),
                rec.parent.dot,
                rec.parent.hlc,
            ),
            Cf::SortKey => (
                format!("{:?}", rec.sort_key.value),
                rec.sort_key.dot,
                rec.sort_key.hlc,
            ),
            Cf::Color => (
                format!("{:?}", rec.color.value),
                rec.color.dot,
                rec.color.hlc,
            ),
            Cf::Deleted => (
                format!("{:?}", rec.deleted.value),
                rec.deleted.dot,
                rec.deleted.hlc,
            ),
        }
    }
    fn val(self, n: u8, at: u64) -> String {
        match self {
            Cf::Name => format!("{:?}", format!("name{n}")),
            Cf::Parent => format!("{:?}", Some(rid(n))),
            Cf::SortKey => format!("{:?}", format!("k{n}")),
            Cf::Color => format!("{n:?}"),
            Cf::Deleted => format!("{:?}", Some(h(at))),
        }
    }
}

// Case: merge_collection with no local copy of the collection.
// Expected: the returned record equals the remote record unchanged.
#[test]
fn collection_unknown_record_is_stored_as_received() {
    // Case: no local copy of collection 7. Expected: the remote record is returned as is.
    assert_eq!(merge_collection(None, &base_col()), base_col());
}

#[test]
fn collection_field_matrix() {
    for f in CF {
        // Case: remote = base plus one later write by device 2 at t=20.
        // Expected: merged record equals the remote one (field dot (2,1)@20, vv {1:1, 2:1}).
        let local = base_col();
        let mut remote = base_col();
        f.set(&mut remote, 2, 20, 3);
        let m = merge_collection(Some(&local), &remote);
        assert_eq!(f.get(&m), (f.val(3, 20), dot(2, 1), h(20)), "{f:?} remote newer");
        assert_eq!(m, remote, "{f:?} remote newer");

        // Case: local is the newer one. Expected: unchanged local record.
        assert_eq!(merge_collection(Some(&remote), &local), remote, "{f:?} local newer");

        // Case: identical records. Expected: unchanged.
        assert_eq!(merge_collection(Some(&remote), &remote.clone()), remote, "{f:?} equal");

        // Case: device 1 writes at t=40, device 2 concurrently at t=30.
        // Expected: device 1's write (later HLC) wins in both directions; vv {1:2, 2:1}.
        let mut x = base_col();
        let mut y = base_col();
        f.set(&mut x, 1, 40, 4);
        f.set(&mut y, 2, 30, 5);
        let xy = merge_collection(Some(&x), &y);
        assert_eq!(f.get(&xy), (f.val(4, 40), dot(1, 2), h(40)), "{f:?} concurrent");
        assert_eq!(xy.vv, vv(&[(1, 2), (2, 1)]), "{f:?} concurrent");
        assert_eq!(merge_collection(Some(&y), &x), xy, "{f:?} concurrent commutes");

        // Case: concurrent writes at the same HLC t=30.
        // Expected: device 2 (higher id) wins in both directions.
        let mut x = base_col();
        let mut y = base_col();
        f.set(&mut x, 1, 30, 4);
        f.set(&mut y, 2, 30, 5);
        let xy = merge_collection(Some(&x), &y);
        assert_eq!(f.get(&xy), (f.val(5, 30), dot(2, 1), h(30)), "{f:?} tie");
        assert_eq!(merge_collection(Some(&y), &x), xy, "{f:?} tie commutes");

        // Case: merge the result again with both inputs.
        // Expected: no change (idempotent, absorbing).
        assert_eq!(merge_collection(Some(&xy), &x), xy, "{f:?} absorbs x");
        assert_eq!(merge_collection(Some(&xy), &y), xy, "{f:?} absorbs y");
    }
}

#[test]
fn collection_concurrent_edits_of_different_fields_all_apply() {
    // Case: device 1 renames at t=20; device 2 moves under collection 3 at t=21; device 3
    //       recolours to 5 at t=22 and deletes at t=23; merged in all 6 orders, both groupings.
    // Expected: always name "name1", parent 3, colour 5, deleted Some(t=23), vv {1:2,2:1,3:2}.
    let mut x = base_col();
    let mut y = base_col();
    let mut z = base_col();
    Cf::Name.set(&mut x, 1, 20, 1);
    Cf::Parent.set(&mut y, 2, 21, 3);
    Cf::Color.set(&mut z, 3, 22, 5);
    Cf::Deleted.set(&mut z, 3, 23, 0);
    let j = |a: &CollectionRecord, b: &CollectionRecord| merge_collection(Some(a), b);
    let reference = j(&j(&x, &y), &z);
    assert_eq!(reference.name.value, "name1");
    assert_eq!(reference.parent.value, Some(rid(3)));
    assert_eq!(reference.color.value, 5);
    assert_eq!(reference.deleted.value, Some(h(23)));
    assert_eq!(reference.vv, vv(&[(1, 2), (2, 1), (3, 2)]));
    let recs = [&x, &y, &z];
    for (a, b, c) in [(0, 2, 1), (1, 0, 2), (1, 2, 0), (2, 0, 1), (2, 1, 0)] {
        assert_eq!(j(&j(recs[a], recs[b]), recs[c]), reference);
        assert_eq!(j(recs[a], &j(recs[b], recs[c])), reference);
    }
}

#[test]
fn collection_delete_versus_concurrent_rename_stays_deleted_with_the_new_name() {
    // Case: device 1 deletes collection 7 at t=20; device 2 concurrently renames it at t=30.
    // Expected: deleted = Some(t=20) and name "name2" in both directions (there is no
    //           restore for collections; the delete is not undone by the later rename).
    let mut x = base_col();
    let mut y = base_col();
    Cf::Deleted.set(&mut x, 1, 20, 0);
    Cf::Name.set(&mut y, 2, 30, 2);
    for m in [merge_collection(Some(&x), &y), merge_collection(Some(&y), &x)] {
        assert_eq!(m.deleted.value, Some(h(20)));
        assert_eq!(m.name.value, "name2");
    }
}

#[test]
fn collection_unknown_fields_are_unioned() {
    // Case: x holds unknown field "a" = 1, y holds "b" = 2 and both hold "k" with different
    //       values; y's last write (t=30) is later than x's (t=20).
    // Expected: a = 1, b = 2, k = y's value 9, in both directions.
    let mut x = base_col();
    let mut y = base_col();
    Cf::Name.set(&mut x, 1, 20, 1);
    Cf::Color.set(&mut y, 2, 30, 4);
    x.extra.insert("a".into(), int(1));
    x.extra.insert("k".into(), int(8));
    y.extra.insert("b".into(), int(2));
    y.extra.insert("k".into(), int(9));
    for m in [merge_collection(Some(&x), &y), merge_collection(Some(&y), &x)] {
        assert_eq!(m.extra.get("a"), Some(&int(1)));
        assert_eq!(m.extra.get("b"), Some(&int(2)));
        assert_eq!(m.extra.get("k"), Some(&int(9)));
    }
}

#[test]
fn collection_unknown_field_with_empty_name_is_kept() {
    // Case: a newer build wrote an unknown collection field whose key is the empty string;
    //       the record is merged with an older copy in both directions.
    // Expected: the field survives (docs/protocol-sync.md §1: unknown record fields are kept).
    let mut x = base_col();
    Cf::Name.set(&mut x, 1, 20, 1);
    x.extra.insert(String::new(), int(5));
    let y = base_col();
    assert_eq!(merge_collection(Some(&x), &y).extra.get(""), Some(&int(5)));
    assert_eq!(merge_collection(Some(&y), &x).extra.get(""), Some(&int(5)));
}

#[test]
fn collection_merge_keeps_the_local_hidden_flag() {
    // Case: plain merge_collection (no team view) of a local withdrawn copy with a full remote
    //       record, and of a full local record with a withdrawn remote copy.
    // Expected: `hidden` follows the local record in both cases (the team-aware decision is
    //           made by merge_collection_for).
    let full = base_col();
    let mut hidden = base_col();
    hide_collection(&mut hidden);
    assert!(merge_collection(Some(&hidden), &full).hidden);
    assert!(!merge_collection(Some(&full), &hidden).hidden);
}

// ---------- withdrawn copies ----------

#[test]
fn hide_favorite_clears_content_and_keeps_purged_as_it_was() {
    for purged in [false, true] {
        // Case: a favorite with content (purged or not) becomes a withdrawn copy.
        // Expected: hidden = true; title "", body None, asset None, notes "", no tags, no
        //           extra; `purged` keeps its value; id, vv, dots, deleted, visibility stay;
        //           it is neither live nor in trash; hiding twice changes nothing.
        let mut f = base();
        Mv::Asset.set(&mut f, 1, 20, 1);
        edit::add_tag(&mut f, dev(1), h(21), "x");
        edit::set_visibility(&mut f, dev(1), h(22), Visibility::Private(dev(1)));
        edit::delete(&mut f, dev(1), h(23));
        f.extra.insert("future".into(), int(1));
        if purged {
            purge_favorite(&mut f);
        }
        let before = f.clone();
        hide_favorite(&mut f);
        assert!(f.hidden, "purged = {purged}");
        assert_eq!(f.purged, purged);
        assert_eq!(f.title.value, "");
        assert_eq!(f.body.value, None);
        assert_eq!(f.asset.value, None);
        assert_eq!(f.notes.value, "");
        assert_eq!(f.tags.tags(), Vec::<String>::new());
        assert!(f.extra.is_empty());
        assert_eq!(f.vv, before.vv);
        assert_eq!(f.deleted, before.deleted);
        assert_eq!(f.visibility, before.visibility);
        assert_eq!(f.title.dot, before.title.dot);
        assert!(!f.is_live() && !f.in_trash());
        let once = f.clone();
        hide_favorite(&mut f);
        assert_eq!(f, once);
    }
}

#[test]
fn hide_collection_clears_content() {
    // Case: a named, coloured, nested collection with an unknown field becomes a withdrawn copy.
    // Expected: hidden; name "", parent None, sort key "", colour 0, no extra; id, vv, dots,
    //           deleted and visibility unchanged.
    let mut c = base_col();
    Cf::Parent.set(&mut c, 1, 20, 3);
    Cf::SortKey.set(&mut c, 1, 21, 3);
    edit::set_collection_visibility(&mut c, dev(1), h(22), Visibility::Private(dev(1)));
    c.extra.insert("future".into(), int(1));
    let before = c.clone();
    hide_collection(&mut c);
    assert!(c.hidden);
    assert_eq!(c.name.value, "");
    assert_eq!(c.parent.value, None);
    assert_eq!(c.sort_key.value, "");
    assert_eq!(c.color.value, 0);
    assert!(c.extra.is_empty());
    assert_eq!(c.id, before.id);
    assert_eq!(c.vv, before.vv);
    assert_eq!(c.name.dot, before.name.dot);
    assert_eq!(c.deleted, before.deleted);
    assert_eq!(c.visibility, before.visibility);
}

// Case: normalize_favorite on a hidden record with content, a purged record with content, and a clean record.
// Expected: hidden: title "" and hidden true, purged false; purged: title "" and body None; clean: equals base() unchanged.
#[test]
fn normalize_favorite_canonical_forms() {
    // Case: a record flagged hidden that still has content. Expected: content cleared.
    let mut hidden = base();
    hidden.hidden = true;
    normalize_favorite(&mut hidden);
    assert_eq!(hidden.title.value, "");
    assert!(hidden.hidden && !hidden.purged);

    // Case: a record flagged purged that still has content. Expected: content cleared.
    let mut purged = base();
    purged.purged = true;
    normalize_favorite(&mut purged);
    assert_eq!(purged.title.value, "");
    assert_eq!(purged.body.value, None);

    // Case: a clean record. Expected: unchanged.
    let mut clean = base();
    normalize_favorite(&mut clean);
    assert_eq!(clean, base());
}

// ---------- teams: merge as seen by one device ----------

const ANNA: u8 = 1;
const ANNA2: u8 = 2;
const BEN: u8 = 3;
const CARA: u8 = 4;

/// Anna owns devices 1 and 2, Ben device 3, Cara device 4. Anna founded the group.
fn people() -> People {
    let persons = BTreeMap::from([
        (dev(ANNA), dev(ANNA)),
        (dev(ANNA2), dev(ANNA)),
        (dev(BEN), dev(BEN)),
        (dev(CARA), dev(CARA)),
    ]);
    People::new(persons, BTreeMap::new(), dev(ANNA))
}

/// Base favorite shared with the team by device 1 at t=11: visibility Team (1,2), vv {1:2}.
fn team_fav() -> FavoriteRecord {
    let mut f = base();
    edit::set_visibility(&mut f, dev(ANNA), h(11), Visibility::Team);
    f
}

/// `team_fav` made private to Anna by device 1 at t=12: visibility Private(1) (1,3), vv {1:3}.
fn private_again() -> FavoriteRecord {
    let mut f = team_fav();
    edit::set_visibility(&mut f, dev(ANNA), h(12), Visibility::Private(dev(ANNA)));
    f
}

fn withdrawn(f: &FavoriteRecord) -> FavoriteRecord {
    let mut w = f.clone();
    hide_favorite(&mut w);
    w
}

#[test]
fn for_unknown_record_matrix() {
    let mut never_shared = base();
    Mv::Title.set(&mut never_shared, ANNA, 20, 1);
    // (label, remote, me, single-person view?, expected hidden)
    let rows: [(&str, FavoriteRecord, u8, bool, bool); 8] = [
        // Case: a Team favorite reaches Ben. Expected: stored in full.
        ("team → ben", team_fav(), BEN, false, false),
        // Case: a favorite private to Anna reaches Ben in full. Expected: withdrawn copy.
        ("private(anna) → ben", private_again(), BEN, false, true),
        // Case: the same reaches Anna's second device. Expected: stored in full.
        ("private(anna) → anna2", private_again(), ANNA2, false, false),
        // Case: a never-shared favorite of Anna's reaches Ben. Expected: withdrawn copy.
        ("never shared → ben", never_shared.clone(), BEN, false, true),
        // Case: a never-shared favorite of Anna's reaches her second device. Expected: full.
        ("never shared → anna2", never_shared.clone(), ANNA2, false, false),
        // Case: a withdrawn copy reaches a device that could see the record (Anna's second).
        // Expected: it stays a withdrawn copy (it has no content to show).
        ("withdrawn copy → anna2", withdrawn(&private_again()), ANNA2, false, true),
        // Case: a withdrawn copy reaches Cara. Expected: withdrawn copy.
        ("withdrawn copy → cara", withdrawn(&private_again()), CARA, false, true),
        // Case: no team information (single-person view): a "private" record reaches device 3.
        // Expected: stored in full, as before teams.
        ("single view: private → 3", private_again(), BEN, true, false),
    ];
    for (label, remote, me, single, expect_hidden) in rows {
        let p = if single { People::single() } else { people() };
        let m = merge_favorite_for(None, &remote, &[], &p, &dev(me));
        assert_eq!(m.record.hidden, expect_hidden, "{label}");
        assert!(m.changed, "{label}");
        assert_eq!(m.record.vv, remote.vv, "{label}");
        assert_eq!(m.record.visibility, remote.visibility, "{label}");
        if expect_hidden {
            assert_eq!(m.record.title.value, "", "{label}");
            assert_eq!(m.record.body.value, None, "{label}");
            assert_eq!(m.conflicts, vec![], "{label}");
        } else {
            assert_eq!(m.record, remote, "{label}");
        }
    }
}

#[test]
fn for_unknown_record_with_conflict_withdrawn_has_no_conflicts() {
    // Case: Ben receives, in full, a favorite private to Anna that carries a title conflict.
    // Expected: withdrawn copy, conflicts empty, no siblings key left.
    let mut x = private_again();
    let mut y = private_again();
    Mv::Title.set(&mut x, ANNA, 20, 1);
    Mv::Title.set(&mut y, ANNA2, 30, 2);
    let conflicted = join(&x, &y);
    assert_eq!(conflicts_of(&conflicted).len(), 1);
    let m = merge_favorite_for(None, &conflicted, &[], &people(), &dev(BEN));
    assert!(m.record.hidden);
    assert_eq!(m.conflicts, vec![]);
    assert!(m.record.extra.is_empty());
}

#[test]
fn for_full_local_and_full_remote_that_withdraws() {
    // Case: Ben holds the Team favorite; the full record arrives after Anna made it private
    //       (Private(1) with dot (1,3)@12).
    // Expected: Ben keeps only a withdrawn copy: hidden, title "", body None, visibility
    //           Private(1) (1,3)@12, vv {1:3}; conflicts empty; changed = true.
    let local = team_fav();
    let m = merge_favorite_for(Some(&local), &private_again(), &[], &people(), &dev(BEN));
    assert!(m.record.hidden);
    assert_eq!(m.record.title.value, "");
    assert_eq!(m.record.body.value, None);
    assert_eq!(
        m.record.visibility,
        Some(Field::new(Visibility::Private(dev(ANNA)), dot(ANNA, 3), h(12)))
    );
    assert_eq!(m.record.vv, vv(&[(ANNA, 3)]));
    assert_eq!(m.conflicts, vec![]);
    assert!(m.changed);
}

#[test]
fn for_full_local_and_full_remote_same_person_keeps_content() {
    // Case: Anna's second device holds the Team favorite; the private version arrives.
    // Expected: full record equal to the remote one (title "title"), not hidden.
    let local = team_fav();
    let m = merge_favorite_for(Some(&local), &private_again(), &[], &people(), &dev(ANNA2));
    assert_eq!(m.record, private_again());
    assert!(!m.record.hidden);
    assert!(m.changed);
}

#[test]
fn for_full_local_with_conflict_that_is_withdrawn_drops_the_conflict() {
    // Case: Ben holds a Team favorite with a title conflict (stored conflicts non-empty); a
    //       record arrives whose only news is Private(Anna).
    // Expected: withdrawn copy, conflicts empty, changed = true.
    let mut x = team_fav();
    let mut y = team_fav();
    Mv::Title.set(&mut x, ANNA, 20, 1);
    Mv::Title.set(&mut y, BEN, 30, 2);
    let local = merge_favorite(Some(&x), &y, &[]);
    assert_eq!(local.conflicts.len(), 1);
    let mut remote = local.record.clone();
    edit::set_visibility(&mut remote, dev(ANNA), h(40), Visibility::Private(dev(ANNA)));
    let m = merge_favorite_for(
        Some(&local.record),
        &remote,
        &local.conflicts,
        &people(),
        &dev(BEN),
    );
    assert!(m.record.hidden);
    assert_eq!(m.conflicts, vec![]);
    assert!(m.changed);
}

#[test]
fn for_full_local_meets_withdrawn_copy_it_may_still_see() {
    // Case 1: Anna (device 1) holds her private favorite in full; Ben's withdrawn copy of the
    //         same version comes back.
    // Expected: Anna's record is untouched, stored conflicts passed through, changed = false.
    let local = private_again();
    let m = merge_favorite_for(
        Some(&local),
        &withdrawn(&local),
        &[],
        &people(),
        &dev(ANNA),
    );
    assert_eq!(m.record, local);
    assert!(!m.changed);

    // Case 2: Ben holds the re-shared favorite (Team (1,4)@13, vv {1:4}); Cara's stale
    //         withdrawn copy (Private(1) (1,3), vv {1:3}) arrives.
    // Expected: Ben's full record is untouched, changed = false.
    let mut reshared = private_again();
    edit::set_visibility(&mut reshared, dev(ANNA), h(13), Visibility::Team);
    let m = merge_favorite_for(
        Some(&reshared),
        &withdrawn(&private_again()),
        &[],
        &people(),
        &dev(BEN),
    );
    assert_eq!(m.record, reshared);
    assert!(!m.changed);
}

#[test]
fn for_full_local_meets_newer_withdrawn_copy_is_withdrawn_too() {
    // Case: Cara still holds the Team favorite in full (vv {1:2}); Ben relays his withdrawn
    //       copy (Private(1) (1,3)@12, vv {1:3}).
    // Expected: Cara's copy becomes a withdrawn copy: hidden, content cleared, visibility
    //           Private(1) (1,3)@12, vv {1:3}, conflicts empty, changed = true.
    let local = team_fav();
    let m = merge_favorite_for(
        Some(&local),
        &withdrawn(&private_again()),
        &[],
        &people(),
        &dev(CARA),
    );
    assert_eq!(m.record, withdrawn(&private_again()));
    assert_eq!(m.record.vv, vv(&[(ANNA, 3)]));
    assert_eq!(m.conflicts, vec![]);
    assert!(m.changed);
}

#[test]
fn for_withdrawn_local_meets_reshared_full_record() {
    // Case: Ben holds a withdrawn copy (Private(1) (1,3)); Anna edits the body ("v2", (1,4)@20)
    //       and shares it again (Team (1,5)@21); the full record reaches Ben.
    // Expected: Ben stores exactly the remote record (body "v2", not hidden), changed = true.
    let local = withdrawn(&private_again());
    let mut remote = private_again();
    edit::set_body(&mut remote, dev(ANNA), h(20), Some("v2".into()));
    edit::set_visibility(&mut remote, dev(ANNA), h(21), Visibility::Team);
    let m = merge_favorite_for(Some(&local), &remote, &[], &people(), &dev(BEN));
    assert_eq!(m.record, remote);
    assert!(!m.record.hidden);
    assert_eq!(m.record.body.value.as_deref(), Some("v2"));
    assert!(m.changed);
}

#[test]
fn for_withdrawn_local_meets_older_full_copy_stays_withdrawn() {
    // Case 1: Ben holds a withdrawn copy (vv {1:3}); Cara's stale full Team copy (vv {1:2})
    //         arrives.
    // Expected: Ben's copy is unchanged (still hidden, no content), changed = false.
    let local = withdrawn(&private_again());
    let m = merge_favorite_for(Some(&local), &team_fav(), &[], &people(), &dev(BEN));
    assert_eq!(m.record, local);
    assert!(!m.changed);
    assert_eq!(m.conflicts, vec![]);

    // Case 2: Cara's stale full copy also carries her own title edit (4,1)@30.
    // Expected: Ben's copy stays withdrawn with no content and only learns the version
    //           vector: vv {1:3, 4:1}; changed = true (so it is relayed and withdraws Cara's).
    let mut stale = team_fav();
    Mv::Title.set(&mut stale, CARA, 30, 4);
    let m = merge_favorite_for(Some(&local), &stale, &[], &people(), &dev(BEN));
    assert!(m.record.hidden);
    assert_eq!(m.record.title.value, "");
    assert_eq!(m.record.vv, vv(&[(ANNA, 3), (CARA, 1)]));
    assert_eq!(
        m.record.visibility.as_ref().map(|f| f.value),
        Some(Visibility::Private(dev(ANNA)))
    );
    assert!(m.changed);
}

#[test]
fn for_withdrawn_purged_local_meets_reshared_record_stays_a_tombstone() {
    // Case: Ben's withdrawn copy is also purged; a full, re-shared, unpurged record arrives.
    // Expected: purged tombstone (content empty, purged = true), no conflicts.
    let mut local = withdrawn(&private_again());
    local.purged = true;
    let mut remote = private_again();
    edit::set_visibility(&mut remote, dev(ANNA), h(21), Visibility::Team);
    let m = merge_favorite_for(Some(&local), &remote, &[], &people(), &dev(BEN));
    assert!(m.record.purged);
    assert_eq!(m.record.title.value, "");
    assert_eq!(m.record.body.value, None);
    assert_eq!(m.conflicts, vec![]);
}

#[test]
fn for_two_withdrawn_copies_merge_clock_delete_and_purge() {
    // Case: Ben holds a withdrawn copy (vv {1:3}); Cara's withdrawn copy has seen more: Anna
    //       deleted it ((1,4)@20) and purged it.
    // Expected: still hidden; vv {1:4}; deleted = Some(t=20) (1,4); purged = true; changed.
    let local = withdrawn(&private_again());
    let mut newer = private_again();
    edit::delete(&mut newer, dev(ANNA), h(20));
    purge_favorite(&mut newer);
    let remote = withdrawn(&newer);
    assert!(remote.purged && remote.hidden);
    let m = merge_favorite_for(Some(&local), &remote, &[], &people(), &dev(BEN));
    assert!(m.record.hidden);
    assert!(m.record.purged);
    assert_eq!(m.record.vv, vv(&[(ANNA, 4)]));
    assert_eq!(m.record.deleted, Field::new(Some(h(20)), dot(ANNA, 4), h(20)));
    assert!(m.changed);

    // Case: the same two copies merged again. Expected: no change.
    let again = merge_favorite_for(Some(&m.record), &remote, &[], &people(), &dev(BEN));
    assert_eq!(again.record, m.record);
    assert!(!again.changed);
}

#[test]
fn for_concurrent_share_change_and_edit() {
    // Case: Ben edits the body of a Team favorite ("ben", (3,1)@30) while Anna concurrently
    //       makes it private (Private(1) (1,3)@12). Anna's device 1 merges Ben's full record;
    //       Ben merges the withdrawn copy Anna's device sends him.
    // Expected: Anna keeps the record in full with Ben's edit (body "ben") and visibility
    //           Private(1); Ben keeps a withdrawn copy with vv {1:3, 3:1}.
    let mut ben = team_fav();
    edit::set_body(&mut ben, dev(BEN), h(30), Some("ben".into()));
    let anna = private_again();

    let on_anna = merge_favorite_for(Some(&anna), &ben, &[], &people(), &dev(ANNA));
    assert!(!on_anna.record.hidden);
    assert_eq!(on_anna.record.body.value.as_deref(), Some("ben"));
    assert_eq!(
        on_anna.record.visibility.as_ref().map(|f| f.value),
        Some(Visibility::Private(dev(ANNA)))
    );
    assert_eq!(on_anna.record.vv, vv(&[(ANNA, 3), (BEN, 1)]));

    let sent = match outgoing(&SyncRecord::Favorite(anna.clone()), &people(), &dev(BEN)) {
        Some(SyncRecord::Favorite(f)) => f,
        other => panic!("expected a withdrawn favorite, got {other:?}"),
    };
    let on_ben = merge_favorite_for(Some(&ben), &sent, &[], &people(), &dev(BEN));
    assert!(on_ben.record.hidden);
    assert_eq!(on_ben.record.body.value, None);
    assert_eq!(on_ben.record.vv, vv(&[(ANNA, 3), (BEN, 1)]));
    assert!(on_ben.changed);
}

#[test]
fn for_reshared_record_keeps_this_devices_own_write_counter() {
    // Case: Ben edited the body of a team favorite ((3,1)); then his copy was withdrawn, so
    //       it holds no content but vv {1:3, 3:1}. Anna, who never saw Ben's edit, shares the
    //       favorite again (vv {1:4}) and the full record reaches Ben.
    // Expected: Ben stores the full record, but his own counter stays at 1: vv {1:4, 3:1}.
    //           His next edit therefore gets the fresh dot (3,2), not (3,1) again.
    let mut ben = team_fav();
    edit::set_body(&mut ben, dev(BEN), h(30), Some("ben1".into()));
    let w = withdrawn(&private_again());
    let hidden = merge_favorite_for(Some(&ben), &w, &[], &people(), &dev(BEN)).record;
    assert!(hidden.hidden);
    assert_eq!(hidden.vv, vv(&[(ANNA, 3), (BEN, 1)]));
    let mut reshared = private_again();
    edit::set_visibility(&mut reshared, dev(ANNA), h(40), Visibility::Team);
    let m = merge_favorite_for(Some(&hidden), &reshared, &[], &people(), &dev(BEN));
    assert!(!m.record.hidden);
    assert_eq!(m.record.body.value.as_deref(), Some("body"));
    assert_eq!(m.record.vv, vv(&[(ANNA, 4), (BEN, 1)]));
    assert!(m.changed);
    let mut next = m.record.clone();
    edit::set_body(&mut next, dev(BEN), h(50), Some("ben2".into()));
    assert_eq!(next.body.dot, dot(BEN, 2));

    // Case: the same full record reaches Cara, whose withdrawn copy learned vv {1:3, 3:1}
    //       from Ben's relay but who never wrote the record herself.
    // Expected: Cara stores exactly the remote record, vv {1:4} (only a device's OWN counter
    //           is carried over; she cannot vouch for Ben's write).
    let on_cara = merge_favorite_for(Some(&hidden), &reshared, &[], &people(), &dev(CARA));
    assert_eq!(on_cara.record, reshared);
    assert_eq!(on_cara.record.vv, vv(&[(ANNA, 4)]));
}

#[test]
fn for_dropped_edit_and_later_edit_converge_with_a_replica_that_kept_the_first() {
    // Case: as above, and Anna's phone (device 2) received Ben's first edit "ben1" (3,1)
    //       before the withdrawal. After the re-share Ben writes "ben2". Ben's record and the
    //       phone's record are merged in both directions.
    // Expected: both end with body "ben2" (Ben's later write supersedes his earlier one).
    let mut ben1 = team_fav();
    edit::set_body(&mut ben1, dev(BEN), h(30), Some("ben1".into()));
    let phone = merge_favorite_for(Some(&private_again()), &ben1, &[], &people(), &dev(ANNA2));
    assert_eq!(phone.record.body.value.as_deref(), Some("ben1"));
    let hidden =
        merge_favorite_for(Some(&ben1), &withdrawn(&private_again()), &[], &people(), &dev(BEN))
            .record;
    let mut reshared = private_again();
    edit::set_visibility(&mut reshared, dev(ANNA), h(40), Visibility::Team);
    let mut ben = merge_favorite_for(Some(&hidden), &reshared, &[], &people(), &dev(BEN)).record;
    edit::set_body(&mut ben, dev(BEN), h(50), Some("ben2".into()));
    let on_phone = merge_favorite_for(Some(&phone.record), &ben, &[], &people(), &dev(ANNA2));
    let on_ben = merge_favorite_for(Some(&ben), &phone.record, &[], &people(), &dev(BEN));
    assert_eq!(on_phone.record.body.value.as_deref(), Some("ben2"));
    assert_eq!(on_ben.record.body.value.as_deref(), Some("ben2"));
    assert_eq!(on_phone.record, on_ben.record);
    assert_eq!(on_phone.conflicts, vec![]);
}

#[test]
fn for_reshared_record_relayed_by_the_withdrawn_writer_keeps_his_edit_in_either_order() {
    // Case: Ben wrote body "ben1" (3,1) @30 on a team favorite; Anna's phone (device 2) got it;
    //       Anna (device 1, never saw it) made the favorite private @12 and then shared it
    //       again @40 (vv {1:4}). Ben's copy was withdrawn, then replaced by the re-shared
    //       record, which Ben relays (vv {1:4, 3:1}, body "body") without editing again.
    //       The phone receives Anna's record and Ben's relay in each of the two orders; Anna
    //       and Ben then merge the phone's result.
    // Expected: in both orders all three devices hold the same record with body "ben1" (Ben's
    //           write is the latest body write; it is not lost because Ben's relay claims it).
    let mut ben1 = team_fav();
    edit::set_body(&mut ben1, dev(BEN), h(30), Some("ben1".into()));
    let phone0 = merge_favorite_for(Some(&private_again()), &ben1, &[], &people(), &dev(ANNA2));
    let hidden =
        merge_favorite_for(Some(&ben1), &withdrawn(&private_again()), &[], &people(), &dev(BEN))
            .record;
    let mut reshared = private_again();
    edit::set_visibility(&mut reshared, dev(ANNA), h(40), Visibility::Team);
    let relay = merge_favorite_for(Some(&hidden), &reshared, &[], &people(), &dev(BEN)).record;
    assert_eq!(relay.vv, vv(&[(ANNA, 4), (BEN, 1)]));
    for (label, first, second) in [("anna first", &reshared, &relay), ("ben first", &relay, &reshared)]
    {
        let p1 = merge_favorite_for(Some(&phone0.record), first, &[], &people(), &dev(ANNA2));
        let p2 = merge_favorite_for(Some(&p1.record), second, &[], &people(), &dev(ANNA2)).record;
        let anna = merge_favorite_for(Some(&reshared), &p2, &[], &people(), &dev(ANNA)).record;
        let ben = merge_favorite_for(Some(&relay), &p2, &[], &people(), &dev(BEN)).record;
        assert_eq!(p2.body.value.as_deref(), Some("ben1"), "{label}: phone");
        assert_eq!(anna, p2, "{label}: anna");
        assert_eq!(ben, p2, "{label}: ben");
    }
}

#[test]
fn collection_for_reshared_record_keeps_this_devices_own_write_counter() {
    // Case: Ben renamed a team collection ((3,1)); his copy was withdrawn (vv {1:3, 3:1});
    //       Anna, who never saw the rename, shares it again (vv {1:4}).
    // Expected: Ben stores the full record with vv {1:4, 3:1}; his next rename gets (3,2).
    //           On Cara's device (same withdrawn vv, no own writes) the vv is the remote {1:4}.
    let mut ben = team_col();
    edit::rename_collection(&mut ben, dev(BEN), h(30), "Ben 1".into());
    let hidden = merge_collection_for(
        Some(&ben),
        &withdrawn_col(&private_col()),
        &people(),
        &dev(BEN),
    );
    assert!(hidden.hidden);
    assert_eq!(hidden.vv, vv(&[(ANNA, 3), (BEN, 1)]));
    let mut reshared = private_col();
    edit::set_collection_visibility(&mut reshared, dev(ANNA), h(40), Visibility::Team);
    let mut got = merge_collection_for(Some(&hidden), &reshared, &people(), &dev(BEN));
    assert!(!got.hidden);
    assert_eq!(got.name.value, "Work");
    assert_eq!(got.vv, vv(&[(ANNA, 4), (BEN, 1)]));
    edit::rename_collection(&mut got, dev(BEN), h(50), "Ben 2".into());
    assert_eq!(got.name.dot, dot(BEN, 2));
    let on_cara = merge_collection_for(Some(&hidden), &reshared, &people(), &dev(CARA));
    assert_eq!(on_cara, reshared);
}

// ---------- teams: collections ----------

fn team_col() -> CollectionRecord {
    let mut c = base_col();
    edit::set_collection_visibility(&mut c, dev(ANNA), h(11), Visibility::Team);
    c
}
fn private_col() -> CollectionRecord {
    let mut c = team_col();
    edit::set_collection_visibility(&mut c, dev(ANNA), h(12), Visibility::Private(dev(ANNA)));
    c
}
fn withdrawn_col(c: &CollectionRecord) -> CollectionRecord {
    let mut w = c.clone();
    hide_collection(&mut w);
    w
}

#[test]
fn collection_for_matrix() {
    let mut reshared = private_col();
    edit::rename_collection(&mut reshared, dev(ANNA), h(20), "Prices".into());
    edit::set_collection_visibility(&mut reshared, dev(ANNA), h(21), Visibility::Team);
    let mut stale_edit = team_col();
    edit::rename_collection(&mut stale_edit, dev(CARA), h(30), "Cara's name".into());

    // (label, local, remote, me, expected stored record)
    let rows: Vec<(&str, Option<CollectionRecord>, CollectionRecord, u8, CollectionRecord)> = vec![
        // Case: unknown Team collection reaches Ben. Expected: stored in full.
        ("none + team → ben", None, team_col(), BEN, team_col()),
        // Case: unknown collection private to Anna reaches Ben in full. Expected: withdrawn copy.
        ("none + private → ben", None, private_col(), BEN, withdrawn_col(&private_col())),
        // Case: the same reaches Anna's second device. Expected: full.
        ("none + private → anna2", None, private_col(), ANNA2, private_col()),
        // Case: unknown never-shared collection (name written by device 1) reaches Ben.
        // Expected: withdrawn copy.
        ("none + never shared → ben", None, base_col(), BEN, withdrawn_col(&base_col())),
        // Case: a withdrawn copy reaches Anna's second device. Expected: stays withdrawn.
        (
            "none + withdrawn → anna2",
            None,
            withdrawn_col(&private_col()),
            ANNA2,
            withdrawn_col(&private_col()),
        ),
        // Case: Ben holds the Team collection; the private version arrives in full.
        // Expected: withdrawn copy with Private(1) and vv {1:3}.
        ("full + full private → ben", Some(team_col()), private_col(), BEN, withdrawn_col(&private_col())),
        // Case: Anna's second device holds the Team collection; the private version arrives.
        // Expected: the full private record.
        ("full + full private → anna2", Some(team_col()), private_col(), ANNA2, private_col()),
        // Case: Anna holds her private collection; Ben's withdrawn copy comes back.
        // Expected: unchanged full record.
        ("full + withdrawn, allowed", Some(private_col()), withdrawn_col(&private_col()), ANNA, private_col()),
        // Case: Cara holds the Team collection; Ben relays his newer withdrawn copy.
        // Expected: Cara's becomes the withdrawn copy.
        ("full + newer withdrawn → cara", Some(team_col()), withdrawn_col(&private_col()), CARA, withdrawn_col(&private_col())),
        // Case: Ben holds a withdrawn copy; the renamed, re-shared record arrives in full.
        // Expected: the full remote record (name "Prices"), not hidden.
        ("withdrawn + reshared → ben", Some(withdrawn_col(&private_col())), reshared.clone(), BEN, reshared.clone()),
        // Case: Ben holds a withdrawn copy; Cara's stale full Team copy arrives.
        // Expected: unchanged withdrawn copy.
        ("withdrawn + older full → ben", Some(withdrawn_col(&private_col())), team_col(), BEN, withdrawn_col(&private_col())),
        // Case: two equal withdrawn copies. Expected: unchanged.
        (
            "withdrawn + withdrawn",
            Some(withdrawn_col(&private_col())),
            withdrawn_col(&private_col()),
            BEN,
            withdrawn_col(&private_col()),
        ),
    ];
    for (label, local, remote, me, expected) in rows {
        let got = merge_collection_for(local.as_ref(), &remote, &people(), &dev(me));
        assert_eq!(got, expected, "{label}");
    }

    // Case: Ben's withdrawn copy meets Cara's stale full copy that carries her own rename
    //       ((4,1)@30).
    // Expected: still withdrawn (name ""), vv {1:3, 4:1}, visibility Private(1).
    let got = merge_collection_for(
        Some(&withdrawn_col(&private_col())),
        &stale_edit,
        &people(),
        &dev(BEN),
    );
    assert!(got.hidden);
    assert_eq!(got.name.value, "");
    assert_eq!(got.vv, vv(&[(ANNA, 3), (CARA, 1)]));
    assert_eq!(
        got.visibility.as_ref().map(|f| f.value),
        Some(Visibility::Private(dev(ANNA)))
    );
}

#[test]
fn collection_for_withdrawn_copy_learns_a_delete() {
    // Case: Ben holds a withdrawn copy; a newer withdrawn copy says the collection was
    //       deleted by Anna ((1,4)@20).
    // Expected: hidden, deleted = Some(t=20) (1,4), vv {1:4}.
    let mut deleted = private_col();
    edit::delete_collection(&mut deleted, dev(ANNA), h(20));
    let got = merge_collection_for(
        Some(&withdrawn_col(&private_col())),
        &withdrawn_col(&deleted),
        &people(),
        &dev(BEN),
    );
    assert!(got.hidden);
    assert_eq!(got.deleted, Field::new(Some(h(20)), dot(ANNA, 4), h(20)));
    assert_eq!(got.vv, vv(&[(ANNA, 4)]));
}

#[test]
fn collection_for_single_person_view_keeps_everything() {
    // Case: no team information; a collection "private to Anna" reaches device 3.
    // Expected: stored in full.
    let got = merge_collection_for(None, &private_col(), &People::single(), &dev(BEN));
    assert_eq!(got, private_col());
}

// ---------- teams: what is sent ----------

#[derive(Debug, PartialEq)]
enum Sent {
    Full,
    Withdrawn,
    Nothing,
}

fn classify(rec: &SyncRecord, out: Option<SyncRecord>) -> Sent {
    match out {
        None => Sent::Nothing,
        Some(o) if o == *rec => Sent::Full,
        Some(o) => {
            assert!(o.is_hidden(), "a changed outgoing record must be a withdrawn copy");
            assert_eq!(o.id(), rec.id());
            assert_eq!(o.vv(), rec.vv());
            assert_eq!(o.visibility_field(), rec.visibility_field());
            Sent::Withdrawn
        }
    }
}

#[test]
fn outgoing_favorite_matrix() {
    let mut private_ben = team_fav();
    edit::set_visibility(&mut private_ben, dev(BEN), h(20), Visibility::Private(dev(BEN)));
    let mut foreign = base();
    foreign.origin_device = dev(9); // creator from an earlier group, not in the log
    // (label, stored record, people view, peer, expected)
    let rows: Vec<(&str, FavoriteRecord, People, u8, Sent)> = vec![
        // Case: Team favorite → any peer. Expected: the record itself.
        ("team → ben", team_fav(), people(), BEN, Sent::Full),
        ("team → anna2", team_fav(), people(), ANNA2, Sent::Full),
        // Case: never shared (no visibility), origin Anna → Anna's other device. Expected: full.
        ("never shared → anna2", base(), people(), ANNA2, Sent::Full),
        // Case: never shared → another person. Expected: nothing at all.
        ("never shared → ben", base(), people(), BEN, Sent::Nothing),
        ("never shared → cara", base(), people(), CARA, Sent::Nothing),
        // Case: explicit Private(Anna) (was shared once) → Ben. Expected: withdrawn copy.
        ("private(anna) → ben", private_again(), people(), BEN, Sent::Withdrawn),
        // Case: explicit Private(Anna) → Anna's other device. Expected: full.
        ("private(anna) → anna2", private_again(), people(), ANNA2, Sent::Full),
        // Case: Private(Ben) → Anna. Expected: withdrawn copy. → Ben: full.
        ("private(ben) → anna", private_ben.clone(), people(), ANNA, Sent::Withdrawn),
        ("private(ben) → ben", private_ben.clone(), people(), BEN, Sent::Full),
        // Case: a withdrawn copy held here → a peer that may not see it either. Expected: the
        //       withdrawn copy as stored (classified Full = identical to the stored record).
        ("withdrawn copy → cara", withdrawn(&private_again()), people(), CARA, Sent::Full),
        // Case: a withdrawn copy → a peer allowed to see the record. Expected: nothing.
        ("withdrawn copy → anna", withdrawn(&private_again()), people(), ANNA, Sent::Nothing),
        // Case: single-person view (no team information): everything goes as it is.
        ("single view: private → 3", private_again(), People::single(), BEN, Sent::Full),
        ("single view: never shared → 3", base(), People::single(), BEN, Sent::Full),
        ("single view: withdrawn → 1", withdrawn(&private_again()), People::single(), ANNA, Sent::Full),
        // Case: creator unknown to the log, seen from Ben's device: counts as Ben's.
        // Expected: full to Ben's person, nothing to Anna.
        ("foreign origin seen from ben → ben", foreign.clone(), people().seen_from(dev(BEN)), BEN, Sent::Full),
        ("foreign origin seen from ben → anna", foreign.clone(), people().seen_from(dev(BEN)), ANNA, Sent::Nothing),
        // Case: creator unknown to the log, no viewing device: counts as the founder's (Anna).
        ("foreign origin, founder view → anna2", foreign.clone(), people(), ANNA2, Sent::Full),
        ("foreign origin, founder view → ben", foreign, people(), BEN, Sent::Nothing),
    ];
    for (label, rec, p, peer, expected) in rows {
        let rec = SyncRecord::Favorite(rec);
        let got = classify(&rec, outgoing(&rec, &p, &dev(peer)));
        assert_eq!(got, expected, "{label}");
    }
}

#[test]
fn outgoing_withdrawn_favorite_has_no_content_but_keeps_delete_and_purge() {
    // Case: Anna's private (once shared) favorite, deleted at t=20 and purged, with a tag and
    //       notes before the purge, is prepared for Ben.
    // Expected: hidden copy with title "", body None, asset None, notes "", no tags;
    //           deleted = Some(t=20), purged = true, vv {1:4}, visibility Private(1) (1,3).
    let mut f = private_again();
    edit::delete(&mut f, dev(ANNA), h(20));
    purge_favorite(&mut f);
    let out = outgoing(&SyncRecord::Favorite(f), &people(), &dev(BEN));
    let Some(SyncRecord::Favorite(w)) = out else {
        panic!("expected a withdrawn favorite");
    };
    assert!(w.hidden && w.purged);
    assert_eq!(w.title.value, "");
    assert_eq!(w.body.value, None);
    assert_eq!(w.asset.value, None);
    assert_eq!(w.notes.value, "");
    assert_eq!(w.tags.tags(), Vec::<String>::new());
    assert_eq!(w.deleted.value, Some(h(20)));
    assert_eq!(w.vv, vv(&[(ANNA, 4)]));
    assert_eq!(
        w.visibility,
        Some(Field::new(Visibility::Private(dev(ANNA)), dot(ANNA, 3), h(12)))
    );

    // Case: an unpurged private favorite with content is prepared for Ben.
    // Expected: no title, body, notes or tags leak; purged stays false.
    let mut g = private_again();
    Lww::Notes.set(&mut g, ANNA, 30, 1);
    edit::add_tag(&mut g, dev(ANNA), h(31), "secret");
    let Some(SyncRecord::Favorite(w)) = outgoing(&SyncRecord::Favorite(g), &people(), &dev(BEN))
    else {
        panic!("expected a withdrawn favorite");
    };
    assert!(w.hidden && !w.purged);
    assert_eq!(w.title.value, "");
    assert_eq!(w.body.value, None);
    assert_eq!(w.notes.value, "");
    assert!(w.tags.0.is_empty());
    assert!(w.extra.is_empty());
}

#[test]
fn outgoing_collection_matrix() {
    let rows: Vec<(&str, CollectionRecord, People, u8, Sent)> = vec![
        // Case: Team collection → Ben. Expected: full.
        ("team → ben", team_col(), people(), BEN, Sent::Full),
        // Case: never shared (name written by Anna's device) → Anna's other device: full.
        ("never shared → anna2", base_col(), people(), ANNA2, Sent::Full),
        // Case: never shared → Ben. Expected: nothing.
        ("never shared → ben", base_col(), people(), BEN, Sent::Nothing),
        // Case: once shared, now Private(Anna) → Ben. Expected: withdrawn copy.
        ("private(anna) → ben", private_col(), people(), BEN, Sent::Withdrawn),
        ("private(anna) → anna2", private_col(), people(), ANNA2, Sent::Full),
        // Case: withdrawn copy → Cara (may not see): relayed as stored. → Anna: nothing.
        ("withdrawn → cara", withdrawn_col(&private_col()), people(), CARA, Sent::Full),
        ("withdrawn → anna", withdrawn_col(&private_col()), people(), ANNA, Sent::Nothing),
        // Case: single-person view. Expected: full.
        ("single view → 3", private_col(), People::single(), BEN, Sent::Full),
    ];
    for (label, rec, p, peer, expected) in rows {
        let rec = SyncRecord::Collection(rec);
        let got = classify(&rec, outgoing(&rec, &p, &dev(peer)));
        assert_eq!(got, expected, "{label}");
    }
    // Case: the withdrawn copy of a named, nested collection.
    // Expected: name "", parent None, colour 0.
    let mut c = private_col();
    edit::move_collection(&mut c, dev(ANNA), h(20), Some(rid(3)));
    let Some(SyncRecord::Collection(w)) =
        outgoing(&SyncRecord::Collection(c), &people(), &dev(BEN))
    else {
        panic!("expected a withdrawn collection");
    };
    assert_eq!(w.name.value, "");
    assert_eq!(w.parent.value, None);
    assert_eq!(w.color.value, 0);
}

#[test]
fn never_shared_collection_renamed_by_another_person_changes_owner() {
    // Case (characterization of lp_model::People::collection_visibility): a collection
    //       without explicit visibility is private to the person of the device that wrote
    //       its NAME. Created by Anna, it is not sent to Ben; if a record arrives in which
    //       Ben's device wrote the name, it counts as Ben's.
    // Expected: created by Anna → nothing to Ben; name written by Ben → full to Ben, nothing
    //           to Anna's second device.
    let c = base_col();
    let rec = SyncRecord::Collection(c.clone());
    assert_eq!(outgoing(&rec, &people(), &dev(BEN)), None);
    let mut renamed = c;
    edit::rename_collection(&mut renamed, dev(BEN), h(20), "Ben's".into());
    let rec = SyncRecord::Collection(renamed);
    assert_eq!(outgoing(&rec, &people(), &dev(BEN)), Some(rec.clone()));
    assert_eq!(outgoing(&rec, &people(), &dev(ANNA2)), None);
}
