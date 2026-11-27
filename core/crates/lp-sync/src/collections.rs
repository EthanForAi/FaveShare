//! Collection tree repair (TC36).
//!
//! `parent` is a last-writer-wins field, so two concurrent moves can form a cycle
//! (A under B on one device, B under A on the other). The stored records keep the merged
//! values; the tree is repaired deterministically when it is read, so every replica holding
//! the same records shows the same tree without writing anything:
//!
//! * a parent that is missing, deleted or only a withdrawn copy (teams: private to another
//!   person, never listed) is treated as the top level (no orphans);
//! * in every remaining cycle, the move with the lowest `(hlc, device)` is undone: that
//!   collection goes to the top level.

use lp_model::{CollectionRecord, DeviceId, FavoriteRecord, Hlc, RecordId};
use std::collections::{BTreeMap, BTreeSet};

/// Why a collection's parent was overridden.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FixReason {
    /// The parent does not exist or is deleted.
    MissingParent,
    /// The parent link was part of a cycle and was the oldest move in it.
    Cycle,
}

/// A parent link the tree view must override.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParentFix {
    pub id: RecordId,
    /// The stored (merged) parent.
    pub stored_parent: Option<RecordId>,
    /// The parent to use instead (always the top level).
    pub effective_parent: Option<RecordId>,
    pub reason: FixReason,
}

/// Parent fixes for a set of collections. Deleted collections and withdrawn copies are
/// ignored. Deterministic: the result does not depend on input order.
pub fn resolve_cycles(collections: &[CollectionRecord]) -> Vec<ParentFix> {
    let live: BTreeMap<RecordId, &CollectionRecord> = collections
        .iter()
        .filter(|c| c.deleted.value.is_none() && !c.hidden)
        .map(|c| (c.id, c))
        .collect();
    let mut fixes = Vec::new();
    let mut parent: BTreeMap<RecordId, Option<RecordId>> = BTreeMap::new();
    for (id, c) in &live {
        let p = c.parent.value;
        match p {
            Some(pid) if pid == *id => {
                fixes.push(ParentFix {
                    id: *id,
                    stored_parent: p,
                    effective_parent: None,
                    reason: FixReason::Cycle,
                });
                parent.insert(*id, None);
            }
            Some(pid) if !live.contains_key(&pid) => {
                fixes.push(ParentFix {
                    id: *id,
                    stored_parent: p,
                    effective_parent: None,
                    reason: FixReason::MissingParent,
                });
                parent.insert(*id, None);
            }
            _ => {
                parent.insert(*id, p);
            }
        }
    }
    // Functional graph: each node has at most one parent, so cycles are disjoint.
    let mut done: BTreeSet<RecordId> = BTreeSet::new();
    let ids: Vec<RecordId> = parent.keys().copied().collect();
    for start in ids {
        if done.contains(&start) {
            continue;
        }
        let mut path: Vec<RecordId> = Vec::new();
        let mut on_path: BTreeSet<RecordId> = BTreeSet::new();
        let mut cur = Some(start);
        while let Some(n) = cur {
            if done.contains(&n) {
                break;
            }
            if on_path.contains(&n) {
                // Cycle: from n's position to the end of the path.
                let pos = path.iter().position(|x| *x == n).unwrap_or(0);
                let cycle = &path[pos..];
                let key = |id: &RecordId| -> (Hlc, DeviceId, RecordId) {
                    let c = live[id];
                    (c.parent.hlc, c.parent.dot.device, *id)
                };
                if let Some(victim) = cycle.iter().min_by_key(|id| key(id)).copied() {
                    fixes.push(ParentFix {
                        id: victim,
                        stored_parent: live[&victim].parent.value,
                        effective_parent: None,
                        reason: FixReason::Cycle,
                    });
                    parent.insert(victim, None);
                }
                break;
            }
            on_path.insert(n);
            path.push(n);
            cur = parent.get(&n).copied().flatten();
        }
        done.extend(path);
    }
    fixes.sort_by_key(|f| f.id);
    fixes
}

/// The parent of every live collection after repair.
pub fn effective_parents(collections: &[CollectionRecord]) -> BTreeMap<RecordId, Option<RecordId>> {
    let mut out: BTreeMap<RecordId, Option<RecordId>> = collections
        .iter()
        .filter(|c| c.deleted.value.is_none() && !c.hidden)
        .map(|c| (c.id, c.parent.value))
        .collect();
    for f in resolve_cycles(collections) {
        out.insert(f.id, f.effective_parent);
    }
    out
}

/// The collection a favorite is shown in: its stored collection if that exists and is neither
/// deleted nor a withdrawn copy, otherwise Unsorted (`None`).
pub fn effective_collection(
    fav: &FavoriteRecord,
    collections: &[CollectionRecord],
) -> Option<RecordId> {
    let c = fav.collection.value?;
    collections
        .iter()
        .find(|x| x.id == c && x.deleted.value.is_none() && !x.hidden)
        .map(|x| x.id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit;
    use crate::merge::merge_collection;
    use lp_model::Hlc;

    fn dev(n: u8) -> DeviceId {
        DeviceId([n; 16])
    }
    fn col(id: u8, parent: Option<u8>, hlc: u64) -> CollectionRecord {
        CollectionRecord::new(
            RecordId([id; 16]),
            dev(1),
            Hlc::new(hlc, 0),
            format!("c{id}"),
            parent.map(|p| RecordId([p; 16])),
            0,
        )
    }

    fn assert_acyclic(cols: &[CollectionRecord]) {
        let p = effective_parents(cols);
        for start in p.keys() {
            let mut seen = BTreeSet::new();
            let mut cur = Some(*start);
            while let Some(n) = cur {
                assert!(seen.insert(n), "cycle through {n:?}");
                cur = p.get(&n).copied().flatten();
                if let Some(x) = cur {
                    assert!(p.contains_key(&x), "orphan parent");
                }
            }
        }
    }

    // TC36: concurrent moves A→B and B→A resolve without a cycle, same on every device.
    // Case: device 1 moves A under B (t=10) while device 2 moves B under A (t=20); each merges the
    // other.
    // Expected: both devices hold identical records; resolve_cycles gives exactly 1 fix, for A with
    // reason Cycle, the same in reversed input order; the result is acyclic and B's effective
    // parent is A.
    #[test]
    fn concurrent_moves_resolve_without_cycle() {
        let a0 = col(1, None, 1);
        let b0 = col(2, None, 1);
        // Device 1 moves A under B; device 2 moves B under A.
        let mut a1 = a0.clone();
        edit::move_collection(&mut a1, dev(1), Hlc::new(10, 0), Some(RecordId([2; 16])));
        let mut b2 = b0.clone();
        edit::move_collection(&mut b2, dev(2), Hlc::new(20, 0), Some(RecordId([1; 16])));
        // Each device merges the other's change.
        let on1 = vec![a1.clone(), merge_collection(Some(&b0), &b2)];
        let on2 = vec![merge_collection(Some(&a0), &a1), b2.clone()];
        assert_eq!(on1, on2);
        let fixes = resolve_cycles(&on1);
        assert_eq!(fixes.len(), 1);
        // The older move (A under B at t=10) is undone.
        assert_eq!(fixes[0].id, RecordId([1; 16]));
        assert_eq!(fixes[0].reason, FixReason::Cycle);
        let mut rev = on2.clone();
        rev.reverse();
        assert_eq!(resolve_cycles(&rev), fixes);
        assert_acyclic(&on1);
        assert_eq!(
            effective_parents(&on1)[&RecordId([2; 16])],
            Some(RecordId([1; 16]))
        );
    }

    // Case: a child of a deleted collection and a collection whose parent id does not exist.
    // Expected: exactly 2 fixes, both MissingParent with effective parent None (root); the tree is
    // acyclic.
    #[test]
    fn missing_or_deleted_parent_becomes_root() {
        let mut p = col(1, None, 1);
        let c = col(2, Some(1), 2);
        let orphan = col(3, Some(9), 3);
        edit::delete_collection(&mut p, dev(1), Hlc::new(5, 0));
        let cols = vec![p, c, orphan];
        let fixes = resolve_cycles(&cols);
        assert_eq!(fixes.len(), 2);
        assert!(fixes
            .iter()
            .all(|f| f.reason == FixReason::MissingParent && f.effective_parent.is_none()));
        assert_acyclic(&cols);
    }

    // Case: a 3-cycle 1→2→3→1, a self-loop on 4, and 5 under 1.
    // Expected: exactly 2 Cycle fixes, one for collection 2 and one for 4; the tree is acyclic.
    #[test]
    fn long_cycle_and_self_loop() {
        let cols = vec![
            col(1, Some(2), 5),
            col(2, Some(3), 3),
            col(3, Some(1), 7),
            col(4, Some(4), 1),
            col(5, Some(1), 9),
        ];
        let fixes = resolve_cycles(&cols);
        assert_eq!(
            fixes
                .iter()
                .filter(|f| f.reason == FixReason::Cycle)
                .count(),
            2
        );
        assert!(fixes.iter().any(|f| f.id == RecordId([2; 16])));
        assert!(fixes.iter().any(|f| f.id == RecordId([4; 16])));
        assert_acyclic(&cols);
    }
}
