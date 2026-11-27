//! Collection tree repair case matrix for `lp_sync::collections` (TC36,
//! `docs/protocol-sync.md` §4: missing or deleted parents mean top level; in each cycle the
//! move with the lowest `(hlc, device)` is undone).

use lp_model::{
    CollectionRecord, DeviceId, FavoriteKind, FavoriteRecord, Hlc, RecordId, Visibility,
};
use lp_sync::collections::{effective_collection, effective_parents, resolve_cycles};
use lp_sync::merge::hide_collection;
use lp_sync::{edit, merge_collection, FixReason, ParentFix};
use std::collections::BTreeMap;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}
fn h(ms: u64) -> Hlc {
    Hlc::new(ms, 0)
}

/// Collection `id` whose parent link was written by `device` at time `at`.
fn col(id: u8, parent: Option<u8>, at: u64, device: u8) -> CollectionRecord {
    CollectionRecord::new(
        rid(id),
        dev(device),
        h(at),
        format!("c{id}"),
        parent.map(rid),
        0,
    )
}

fn fix(id: u8, stored: u8, reason: FixReason) -> ParentFix {
    ParentFix {
        id: rid(id),
        stored_parent: Some(rid(stored)),
        effective_parent: None,
        reason,
    }
}

fn parents(pairs: &[(u8, Option<u8>)]) -> BTreeMap<RecordId, Option<RecordId>> {
    pairs.iter().map(|(c, p)| (rid(*c), p.map(rid))).collect()
}

/// Every ordering of a small slice.
fn permutations<T: Clone>(items: &[T]) -> Vec<Vec<T>> {
    if items.len() <= 1 {
        return vec![items.to_vec()];
    }
    let mut out = Vec::new();
    for i in 0..items.len() {
        let mut rest = items.to_vec();
        let first = rest.remove(i);
        for mut p in permutations(&rest) {
            p.insert(0, first.clone());
            out.push(p);
        }
    }
    out
}

// Case: resolve_cycles and effective_parents on an empty collection list.
// Expected: no fixes and an empty parent map.
#[test]
fn no_collections_no_fixes() {
    // Case: an empty list. Expected: no fixes and an empty parent map.
    assert_eq!(resolve_cycles(&[]), vec![]);
    assert_eq!(effective_parents(&[]), BTreeMap::new());
}

#[test]
fn healthy_tree_is_left_alone() {
    // Case: 1 is a root, 2 under 1, 3 under 2, 4 under 1.
    // Expected: no fixes; the parent map is the stored one.
    let cols = vec![
        col(1, None, 1, 1),
        col(2, Some(1), 2, 1),
        col(3, Some(2), 3, 1),
        col(4, Some(1), 4, 1),
    ];
    assert_eq!(resolve_cycles(&cols), vec![]);
    assert_eq!(
        effective_parents(&cols),
        parents(&[(1, None), (2, Some(1)), (3, Some(2)), (4, Some(1))])
    );
}

#[test]
fn cycle_of_length_one_goes_to_the_top_level() {
    // Case: collection 4 is its own parent.
    // Expected: one Cycle fix for 4 (stored parent 4, effective parent none).
    let cols = vec![col(4, Some(4), 1, 1), col(5, None, 1, 1)];
    assert_eq!(resolve_cycles(&cols), vec![fix(4, 4, FixReason::Cycle)]);
    assert_eq!(effective_parents(&cols), parents(&[(4, None), (5, None)]));
}

// Case: 1 under 2 and 2 under 1, with 4 rows of (HLC, device) for each move.
// Expected: exactly one Cycle fix per row: the older HLC's move is undone, on an HLC tie the lower
// device's, on a full tie the lower collection id; the victim becomes a root and the other sits under it.
#[test]
fn cycle_of_length_two_undoes_the_older_move() {
    // (label, hlc and device of 1's move, hlc and device of 2's move, expected victim)
    let rows = [
        // Case: 1→2 written at t=10, 2→1 at t=20. Expected: the older move (1) is undone.
        ("older hlc loses", (10, 1), (20, 1), 1u8),
        // Case: 1→2 at t=30, 2→1 at t=20. Expected: 2 is undone.
        ("older hlc loses (other side)", (30, 1), (20, 1), 2),
        // Case: same HLC; 1's move by device 5, 2's move by device 3. Expected: the lower
        //       device id's move (2) is undone.
        ("hlc tie: lower device loses", (20, 5), (20, 3), 2),
        // Case: same HLC and device. Expected: the lower collection id (1) is undone.
        ("full tie: lower id loses", (20, 3), (20, 3), 1),
    ];
    for (label, (at1, d1), (at2, d2), victim) in rows {
        let cols = vec![col(1, Some(2), at1, d1), col(2, Some(1), at2, d2)];
        let other = if victim == 1 { 2 } else { 1 };
        assert_eq!(
            resolve_cycles(&cols),
            vec![fix(victim, other, FixReason::Cycle)],
            "{label}"
        );
        assert_eq!(
            effective_parents(&cols),
            parents(&[(victim, None), (other, Some(victim))]),
            "{label}"
        );
    }
}

#[test]
fn cycle_of_length_three_undoes_only_the_oldest_move_in_every_input_order() {
    // Case: 1→2 (t=5), 2→3 (t=3), 3→1 (t=7), given in all 6 input orders.
    // Expected: always exactly one fix: 2 (the oldest move) goes to the top level; 1 stays
    //           under 2 and 3 under 1.
    let cols = vec![
        col(1, Some(2), 5, 1),
        col(2, Some(3), 3, 1),
        col(3, Some(1), 7, 1),
    ];
    for order in permutations(&cols) {
        assert_eq!(resolve_cycles(&order), vec![fix(2, 3, FixReason::Cycle)]);
        assert_eq!(
            effective_parents(&order),
            parents(&[(1, Some(2)), (2, None), (3, Some(1))])
        );
    }
}

#[test]
fn chain_leading_into_a_cycle_keeps_its_links() {
    // Case: 5→4→1, and 1→2→3→1 is a cycle whose oldest move is 3's (t=2).
    // Expected: one fix (3 to the top level); 4 and 5 keep their parents.
    let cols = vec![
        col(1, Some(2), 9, 1),
        col(2, Some(3), 8, 1),
        col(3, Some(1), 2, 1),
        col(4, Some(1), 1, 1),
        col(5, Some(4), 1, 1),
    ];
    for order in permutations(&cols) {
        assert_eq!(resolve_cycles(&order), vec![fix(3, 1, FixReason::Cycle)]);
        assert_eq!(
            effective_parents(&order),
            parents(&[
                (1, Some(2)),
                (2, Some(3)),
                (3, None),
                (4, Some(1)),
                (5, Some(4))
            ])
        );
    }
}

#[test]
fn disjoint_cycles_are_fixed_independently() {
    // Case: cycle A: 1↔2 (moves at t=10 and t=20); cycle B: 3→4→5→3 (t=9, 8, 7); a self loop
    //       6; an orphan 7 under missing 99... written as id 90.
    // Expected: fixes sorted by id: 1 (Cycle), 5 (Cycle), 6 (Cycle), 7 (MissingParent).
    let cols = vec![
        col(1, Some(2), 10, 1),
        col(2, Some(1), 20, 1),
        col(3, Some(4), 9, 1),
        col(4, Some(5), 8, 1),
        col(5, Some(3), 7, 1),
        col(6, Some(6), 1, 1),
        col(7, Some(90), 1, 1),
    ];
    assert_eq!(
        resolve_cycles(&cols),
        vec![
            fix(1, 2, FixReason::Cycle),
            fix(5, 3, FixReason::Cycle),
            fix(6, 6, FixReason::Cycle),
            fix(7, 90, FixReason::MissingParent),
        ]
    );
}

#[test]
fn missing_and_deleted_parents_mean_top_level() {
    // Case: 2 is under 1 which is deleted; 3 is under 9 which does not exist; 4 under 2.
    // Expected: fixes for 2 and 3 (MissingParent); 4 stays under 2; deleted 1 is not in the
    //           parent map.
    let mut deleted = col(1, None, 1, 1);
    edit::delete_collection(&mut deleted, dev(1), h(5));
    let cols = vec![
        deleted,
        col(2, Some(1), 2, 1),
        col(3, Some(9), 3, 1),
        col(4, Some(2), 4, 1),
    ];
    assert_eq!(
        resolve_cycles(&cols),
        vec![
            fix(2, 1, FixReason::MissingParent),
            fix(3, 9, FixReason::MissingParent)
        ]
    );
    assert_eq!(
        effective_parents(&cols),
        parents(&[(2, None), (3, None), (4, Some(2))])
    );
}

#[test]
fn deleting_a_member_breaks_the_cycle() {
    // Case: 1→2→3→1 where 2 has been deleted.
    // Expected: no Cycle fix; 1 (under deleted 2) gets MissingParent; 3 stays under 1.
    let mut two = col(2, Some(3), 3, 1);
    edit::delete_collection(&mut two, dev(1), h(9));
    let cols = vec![col(1, Some(2), 5, 1), two, col(3, Some(1), 7, 1)];
    assert_eq!(
        resolve_cycles(&cols),
        vec![fix(1, 2, FixReason::MissingParent)]
    );
    assert_eq!(
        effective_parents(&cols),
        parents(&[(1, None), (3, Some(1))])
    );
}

#[test]
fn deleted_self_loop_is_ignored() {
    // Case: a deleted collection that is its own parent.
    // Expected: no fixes, empty parent map.
    let mut c = col(1, Some(1), 1, 1);
    edit::delete_collection(&mut c, dev(1), h(2));
    assert_eq!(resolve_cycles(&[c.clone()]), vec![]);
    assert_eq!(effective_parents(&[c]), BTreeMap::new());
}

// TC36 with three devices.
#[test]
fn three_concurrent_moves_form_a_cycle_that_every_replica_repairs_alike() {
    // Case: A, B, C are roots on three devices. Concurrently device 1 moves A under B (t=10),
    //       device 2 moves B under C (t=30), device 3 moves C under A (t=20). Every device
    //       merges the other two changes (in its own order).
    // Expected: all three hold the same records; exactly one fix: A (the oldest move) goes to
    //           the top level; B stays under C and C under A.
    let a0 = col(1, None, 1, 1);
    let b0 = col(2, None, 1, 1);
    let c0 = col(3, None, 1, 1);
    let mut a1 = a0.clone();
    edit::move_collection(&mut a1, dev(1), h(10), Some(rid(2)));
    let mut b2 = b0.clone();
    edit::move_collection(&mut b2, dev(2), h(30), Some(rid(3)));
    let mut c3 = c0.clone();
    edit::move_collection(&mut c3, dev(3), h(20), Some(rid(1)));
    let on1 = vec![
        a1.clone(),
        merge_collection(Some(&b0), &b2),
        merge_collection(Some(&c0), &c3),
    ];
    let on2 = vec![
        merge_collection(Some(&c0), &c3),
        b2.clone(),
        merge_collection(Some(&a0), &a1),
    ];
    let on3 = vec![
        merge_collection(Some(&b0), &b2),
        merge_collection(Some(&a0), &a1),
        c3.clone(),
    ];
    let expected_fix = vec![fix(1, 2, FixReason::Cycle)];
    let expected_tree = parents(&[(1, None), (2, Some(3)), (3, Some(1))]);
    for (label, cols) in [("device 1", on1), ("device 2", on2), ("device 3", on3)] {
        assert_eq!(resolve_cycles(&cols), expected_fix, "{label}");
        assert_eq!(effective_parents(&cols), expected_tree, "{label}");
    }
}

#[test]
fn concurrent_moves_of_one_collection_resolve_by_hlc_without_any_fix() {
    // Case: device 1 moves collection 3 under 1 (t=10); device 2 concurrently moves it under
    //       2 (t=20). Both merge.
    // Expected: 3 is under 2 (later move) on both devices; no fix is needed.
    let roots = [col(1, None, 1, 1), col(2, None, 1, 1)];
    let c0 = col(3, None, 1, 1);
    let mut x = c0.clone();
    edit::move_collection(&mut x, dev(1), h(10), Some(rid(1)));
    let mut y = c0.clone();
    edit::move_collection(&mut y, dev(2), h(20), Some(rid(2)));
    let on1 = merge_collection(Some(&x), &y);
    let on2 = merge_collection(Some(&y), &x);
    assert_eq!(on1, on2);
    let cols = vec![roots[0].clone(), roots[1].clone(), on1];
    assert_eq!(resolve_cycles(&cols), vec![]);
    assert_eq!(effective_parents(&cols)[&rid(3)], Some(rid(2)));
}

#[test]
fn parent_deleted_while_a_child_moves_in() {
    // Case: device 1 deletes collection P (t=20) while device 2 concurrently moves collection
    //       C under P (t=30) and files favorite F in P. After merging, both hold: P deleted,
    //       C.parent = P, F.collection = P.
    // Expected: C is shown at the top level (MissingParent fix), F in Unsorted (None);
    //           nothing is lost and nothing points at a deleted collection.
    let p0 = col(1, None, 1, 1);
    let c0 = col(2, None, 1, 1);
    let mut p_deleted = p0.clone();
    edit::delete_collection(&mut p_deleted, dev(1), h(20));
    let mut c_moved = c0.clone();
    edit::move_collection(&mut c_moved, dev(2), h(30), Some(rid(1)));
    let on1 = vec![p_deleted.clone(), merge_collection(Some(&c0), &c_moved)];
    let on2 = vec![merge_collection(Some(&p0), &p_deleted), c_moved.clone()];
    assert_eq!(on1, on2);
    assert_eq!(
        resolve_cycles(&on1),
        vec![fix(2, 1, FixReason::MissingParent)]
    );
    assert_eq!(effective_parents(&on1), parents(&[(2, None)]));

    let fav = FavoriteRecord::new(
        rid(9),
        FavoriteKind::Text,
        dev(2),
        h(31),
        "t".into(),
        Some("b".into()),
        None,
        Some(rid(1)),
    );
    assert_eq!(effective_collection(&fav, &on1), None);
}

// Case: a favorite with no collection, in a live one, in a deleted one, in an unknown one, and with no collections at all.
// Expected: Some(rid(1)) only for the live collection; None (Unsorted) in every other case.
#[test]
fn effective_collection_cases() {
    let live = col(1, None, 1, 1);
    let mut deleted = col(2, None, 1, 1);
    edit::delete_collection(&mut deleted, dev(1), h(5));
    let cols = vec![live, deleted];
    let fav = |c: Option<u8>| {
        FavoriteRecord::new(
            rid(9),
            FavoriteKind::Text,
            dev(1),
            h(1),
            "t".into(),
            None,
            None,
            c.map(rid),
        )
    };
    // Case: favorite without a collection. Expected: Unsorted (None).
    assert_eq!(effective_collection(&fav(None), &cols), None);
    // Case: favorite in a live collection. Expected: that collection.
    assert_eq!(effective_collection(&fav(Some(1)), &cols), Some(rid(1)));
    // Case: favorite in a deleted collection. Expected: Unsorted.
    assert_eq!(effective_collection(&fav(Some(2)), &cols), None);
    // Case: favorite in a collection this device does not have. Expected: Unsorted.
    assert_eq!(effective_collection(&fav(Some(7)), &cols), None);
    // Case: no collections at all. Expected: Unsorted.
    assert_eq!(effective_collection(&fav(Some(1)), &[]), None);
}

// Teams: a withdrawn copy is "never listed" (docs/protocol-sync.md §2.7), so for the tree it
// is the same as a missing parent.
#[test]
fn withdrawn_parent_counts_as_missing() {
    // Case: Ben's device holds Team collection C (2) under collection P (1), and P has become
    //       private to Anna, so Ben only keeps a withdrawn copy of P (hidden, not deleted).
    //       A Team favorite is filed in P.
    // Expected: C is shown at the top level (MissingParent fix); the withdrawn copy is not
    //           part of the tree; the favorite is shown in Unsorted.
    let mut p = col(1, None, 1, 1);
    edit::set_collection_visibility(&mut p, dev(1), h(2), Visibility::Private(dev(1)));
    hide_collection(&mut p);
    assert!(p.hidden && p.deleted.value.is_none());
    let c = col(2, Some(1), 3, 3);
    let cols = vec![p, c];
    assert_eq!(
        resolve_cycles(&cols),
        vec![fix(2, 1, FixReason::MissingParent)]
    );
    assert_eq!(effective_parents(&cols), parents(&[(2, None)]));
    let fav = FavoriteRecord::new(
        rid(9),
        FavoriteKind::Text,
        dev(3),
        h(4),
        "t".into(),
        None,
        None,
        Some(rid(1)),
    );
    assert_eq!(effective_collection(&fav, &cols), None);
}

#[test]
fn long_chain_and_long_cycle() {
    // Case: 200 collections in one chain (i under i+1, the last one a root).
    // Expected: no fixes.
    let id = |i: u16| {
        let mut b = [0u8; 16];
        b[..2].copy_from_slice(&i.to_be_bytes());
        RecordId(b)
    };
    let mk = |i: u16, parent: Option<u16>, at: u64| {
        CollectionRecord::new(id(i), dev(1), h(at), format!("c{i}"), parent.map(id), 0)
    };
    let chain: Vec<_> = (0..200u16)
        .map(|i| mk(i, (i < 199).then_some(i + 1), 1_000 + i as u64))
        .collect();
    assert_eq!(resolve_cycles(&chain), vec![]);

    // Case: the same 200 collections closed into one cycle (199 under 0); the move of
    //       collection 57 has the lowest HLC (t=1).
    // Expected: exactly one fix, for collection 57, with reason Cycle; every other link kept.
    let cycle: Vec<_> = (0..200u16)
        .map(|i| {
            let at = if i == 57 { 1 } else { 1_000 + i as u64 };
            mk(i, Some((i + 1) % 200), at)
        })
        .collect();
    assert_eq!(
        resolve_cycles(&cycle),
        vec![ParentFix {
            id: id(57),
            stored_parent: Some(id(58)),
            effective_parent: None,
            reason: FixReason::Cycle,
        }]
    );
    let tree = effective_parents(&cycle);
    assert_eq!(tree.len(), 200);
    assert_eq!(tree[&id(57)], None);
    assert_eq!(tree[&id(56)], Some(id(57)));
    assert_eq!(tree[&id(199)], Some(id(0)));
}
