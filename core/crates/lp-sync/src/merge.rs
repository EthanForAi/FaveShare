//! Merge rules for synced records (architecture §6.1).
//!
//! All functions here are pure. Merging is a join: commutative, associative and idempotent,
//! so replicas that have seen the same writes hold identical records, whatever the order in
//! which records arrived (property-tested below and in `tests/sim.rs`).
//!
//! ## Field rules
//!
//! * `title`, `body`, `asset` are multi-value registers. Every field keeps the set of
//!   concurrent latest writes ("siblings"). The live value is the last-writer-wins sibling by
//!   `(hlc, device)`, so every replica shows the same value. When more than one sibling
//!   exists the favorite has a conflict ([`ConflictCopy`]): `a` is the live side, `b` the
//!   other. Siblings travel inside the record (in `extra[CONFLICTS_KEY]`), so a replica that
//!   only ever receives the already-merged record still shows the same conflict.
//!   A conflict disappears once a newer write (one that has seen both sides, such as the
//!   user's "keep this one" choice) replaces the field.
//! * `collection`, `pinned`, `notes`, `deleted` (and every collection field): if one side
//!   has already seen the other's write, the newer write wins; concurrent writes resolve by
//!   last-writer-wins on `(hlc, device)`.
//! * `tags`: add-wins observed-remove set ([`TagSet::merge`]).
//! * `purged` dominates: once purged, the record stays a tombstone with its content cleared.
//! * `visibility` (teams) is last-writer-wins; an explicit value beats an absent one.
//!   Merging with a person's view ([`merge_favorite_for`], [`merge_collection_for`]) also
//!   decides whether this device keeps the content or only a withdrawn copy (`hidden`).
//! * `vv` is the point-wise maximum.
//! * Unknown fields (`extra`) are unioned; when both sides hold a key with different values,
//!   the side whose version vector is strictly newer wins, otherwise the side with the later
//!   last write.
//!
//! Delete vs. concurrent edit needs no special case: `deleted` is its own field, so the
//! delete keeps the record in Recently Deleted while the concurrent edit is merged into the
//! trashed record (it is restored together with the record). Nothing is resurrected.

use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::{
    AssetRef, CollectionRecord, ConflictCopy, ConflictField, ConflictSide, ConflictValue, DeviceId,
    Dot, Extra, FavoriteRecord, Field, Hlc, People, RecordId, TagSet, VersionVector, Visibility,
};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

/// Key in [`FavoriteRecord::extra`] that carries the concurrent siblings of title/body/asset.
pub const CONFLICTS_KEY: &str = "_lp_siblings";

/// Result of merging a remote favorite into the local copy.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeResult {
    /// The merged record to store.
    pub record: FavoriteRecord,
    /// The favorite's conflicts after the merge (replace the stored ones with these).
    pub conflicts: Vec<ConflictCopy>,
    /// Whether `record` or `conflicts` differ from the local state.
    pub changed: bool,
}

const FIELDS: [ConflictField; 3] = [
    ConflictField::Title,
    ConflictField::Body,
    ConflictField::Asset,
];

fn field_index(f: ConflictField) -> usize {
    match f {
        ConflictField::Title => 0,
        ConflictField::Body => 1,
        ConflictField::Asset => 2,
    }
}

/// Serialized form of the sibling sets stored in `extra[CONFLICTS_KEY]`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
struct StoredSiblings {
    sets: Vec<StoredSet>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct StoredSet {
    field: ConflictField,
    /// Dot of the field's live value when the set was written. If the field now has another
    /// dot, a local edit replaced the field after seeing every sibling, so the set is stale.
    winner: Dot,
    losers: Vec<ConflictSide>,
}

/// Total order used for last-writer-wins: hlc, then device id, then counter.
fn side_key(s: &ConflictSide) -> (Hlc, DeviceId, u64) {
    (s.hlc, s.dot.device, s.dot.counter)
}

fn field_key<T>(f: &Field<T>) -> (Hlc, DeviceId, u64) {
    (f.hlc, f.dot.device, f.dot.counter)
}

/// The current value of a conflict-able field as a [`ConflictSide`].
pub fn side_of(rec: &FavoriteRecord, field: ConflictField) -> ConflictSide {
    match field {
        ConflictField::Title => ConflictSide {
            value: ConflictValue::Text(Some(rec.title.value.clone())),
            dot: rec.title.dot,
            hlc: rec.title.hlc,
        },
        ConflictField::Body => ConflictSide {
            value: ConflictValue::Text(rec.body.value.clone()),
            dot: rec.body.dot,
            hlc: rec.body.hlc,
        },
        ConflictField::Asset => ConflictSide {
            value: ConflictValue::Asset(rec.asset.value.clone()),
            dot: rec.asset.dot,
            hlc: rec.asset.hlc,
        },
    }
}

/// Set a conflict-able field from a side (value, dot and hlc).
fn apply_side(rec: &mut FavoriteRecord, field: ConflictField, side: &ConflictSide) {
    match field {
        ConflictField::Title => {
            let v = match &side.value {
                ConflictValue::Text(t) => t.clone().unwrap_or_default(),
                ConflictValue::Asset(_) => String::new(),
            };
            rec.title = Field::new(v, side.dot, side.hlc);
        }
        ConflictField::Body => {
            let v = match &side.value {
                ConflictValue::Text(t) => t.clone(),
                ConflictValue::Asset(_) => None,
            };
            rec.body = Field::new(v, side.dot, side.hlc);
        }
        ConflictField::Asset => {
            let v: Option<AssetRef> = match &side.value {
                ConflictValue::Asset(a) => a.clone(),
                ConflictValue::Text(_) => None,
            };
            rec.asset = Field::new(v, side.dot, side.hlc);
        }
    }
}

fn field_dot(rec: &FavoriteRecord, field: ConflictField) -> Dot {
    match field {
        ConflictField::Title => rec.title.dot,
        ConflictField::Body => rec.body.dot,
        ConflictField::Asset => rec.asset.dot,
    }
}

/// Valid losing siblings per field (index by [`field_index`]), read from the record.
/// Falls back to `fallback` conflicts when the record carries none (e.g. a store that lost
/// `extra`). Stale or malformed entries are ignored.
fn read_siblings(rec: &FavoriteRecord, fallback: &[ConflictCopy]) -> [Vec<ConflictSide>; 3] {
    let mut out: [Vec<ConflictSide>; 3] = Default::default();
    let stored: Option<StoredSiblings> = match rec.extra.get(CONFLICTS_KEY) {
        Some(ciborium::Value::Bytes(b)) => from_cbor(b).ok(),
        _ => None,
    };
    match stored {
        Some(s) => {
            for set in s.sets {
                let i = field_index(set.field);
                let live = field_dot(rec, set.field);
                if set.winner != live {
                    continue; // replaced by a local edit that saw every sibling
                }
                for l in set.losers {
                    if l.dot != live && !out[i].iter().any(|x| x.dot == l.dot) {
                        out[i].push(l);
                    }
                }
            }
        }
        None => {
            for c in fallback {
                if c.favorite_id != rec.id {
                    continue;
                }
                let i = field_index(c.field);
                let live = field_dot(rec, c.field);
                let other = if c.a.dot == live {
                    &c.b
                } else if c.b.dot == live {
                    &c.a
                } else {
                    continue;
                };
                if other.dot != live && !out[i].iter().any(|x| x.dot == other.dot) {
                    out[i].push(other.clone());
                }
            }
        }
    }
    for v in out.iter_mut() {
        v.sort_by_key(|s| std::cmp::Reverse(side_key(s)));
    }
    out
}

fn write_siblings(rec: &mut FavoriteRecord, losers: &[Vec<ConflictSide>; 3]) {
    let mut sets = Vec::new();
    for f in FIELDS {
        let l = &losers[field_index(f)];
        if !l.is_empty() {
            sets.push(StoredSet {
                field: f,
                winner: field_dot(rec, f),
                losers: l.clone(),
            });
        }
    }
    if sets.is_empty() {
        rec.extra.remove(CONFLICTS_KEY);
    } else {
        match to_cbor(&StoredSiblings { sets }) {
            Ok(b) => {
                rec.extra
                    .insert(CONFLICTS_KEY.to_string(), ciborium::Value::Bytes(b));
            }
            Err(_) => {
                rec.extra.remove(CONFLICTS_KEY);
            }
        }
    }
}

/// Conflicts of a favorite, derived from its siblings. Deterministic order: title, body,
/// asset; within a field, newest losing side first.
pub fn conflicts_of(rec: &FavoriteRecord) -> Vec<ConflictCopy> {
    if rec.purged {
        return Vec::new();
    }
    let losers = read_siblings(rec, &[]);
    conflicts_from(rec, &losers)
}

fn conflicts_from(rec: &FavoriteRecord, losers: &[Vec<ConflictSide>; 3]) -> Vec<ConflictCopy> {
    let mut out = Vec::new();
    for f in FIELDS {
        let a = side_of(rec, f);
        for b in &losers[field_index(f)] {
            out.push(ConflictCopy {
                favorite_id: rec.id,
                field: f,
                a: a.clone(),
                b: b.clone(),
            });
        }
    }
    out
}

/// Clear a favorite's content, turning it into a purged tombstone. Dots, `vv`, `id` and
/// `deleted` stay so the tombstone still merges correctly. Idempotent.
pub fn purge_favorite(rec: &mut FavoriteRecord) {
    rec.purged = true;
    rec.title.value = String::new();
    rec.body.value = None;
    rec.asset.value = None;
    rec.notes.value = String::new();
    rec.collection.value = None;
    rec.pinned.value = false;
    rec.tags = TagSet::default();
    rec.extra = Extra::new();
}

/// Turn a favorite into a withdrawn copy (it became private to another person): content
/// cleared like a tombstone, but `purged` keeps its own value and `hidden` is set, so the
/// copy is never shown, never collected, and comes back to life if it is shared again.
pub fn hide_favorite(rec: &mut FavoriteRecord) {
    let purged = rec.purged;
    purge_favorite(rec);
    rec.purged = purged;
    rec.hidden = true;
}

/// Collection counterpart of [`hide_favorite`].
pub fn hide_collection(rec: &mut CollectionRecord) {
    rec.hidden = true;
    rec.name.value = String::new();
    rec.parent.value = None;
    rec.sort_key.value = String::new();
    rec.color.value = 0;
    rec.extra = Extra::new();
}

/// Merge the optional visibility register.
pub fn merge_visibility(
    l: &Option<Field<Visibility>>,
    lvv: &VersionVector,
    r: &Option<Field<Visibility>>,
    rvv: &VersionVector,
) -> Option<Field<Visibility>> {
    match (l, r) {
        (None, None) => None,
        (Some(a), None) => Some(a.clone()),
        (None, Some(b)) => Some(b.clone()),
        (Some(a), Some(b)) => Some(merge_lww(a, lvv, b, rvv)),
    }
}

/// Bring a favorite into canonical form: drop stale or malformed siblings and clear purged
/// content. Local edits should call this (or merge will do it on the next sync).
pub fn normalize_favorite(rec: &mut FavoriteRecord) {
    if rec.hidden {
        hide_favorite(rec);
        return;
    }
    if rec.purged {
        purge_favorite(rec);
        return;
    }
    let losers = read_siblings(rec, &[]);
    write_siblings(rec, &losers);
}

/// After a local edit of `field` (`old` → `rec`): keep the versions the person had not seen when
/// they started, as siblings of what they wrote. `seen` are the texts they saw. The result is an
/// ordinary conflict, the same as after merging two concurrent edits.
pub fn keep_unseen(
    old: &FavoriteRecord,
    rec: &mut FavoriteRecord,
    field: ConflictField,
    seen: &[String],
) {
    if field_dot(old, field) == field_dot(rec, field) {
        return;
    }
    let i = field_index(field);
    let written = side_of(rec, field).value;
    let mut kept = std::mem::take(&mut read_siblings(old, &[])[i]);
    kept.push(side_of(old, field));
    kept.retain(|s| {
        s.value != written
            && !matches!(&s.value, ConflictValue::Text(t) if seen.contains(t.as_ref().unwrap_or(&String::new())))
    });
    kept.sort_by_key(|s| std::cmp::Reverse(side_key(s)));
    let mut losers = read_siblings(rec, &[]);
    losers[i] = kept;
    write_siblings(rec, &losers);
}

/// Merge one multi-value register. Returns all surviving siblings, newest first.
fn merge_mv(
    l_sides: Vec<ConflictSide>,
    lvv: &VersionVector,
    r_sides: Vec<ConflictSide>,
    rvv: &VersionVector,
) -> Vec<ConflictSide> {
    let mut out: Vec<ConflictSide> = Vec::new();
    for w in &l_sides {
        if r_sides.iter().any(|x| x.dot == w.dot) || !rvv.covers(&w.dot) {
            out.push(w.clone());
        }
    }
    for w in &r_sides {
        if out.iter().any(|x| x.dot == w.dot) {
            continue;
        }
        if l_sides.iter().any(|x| x.dot == w.dot) || !lvv.covers(&w.dot) {
            out.push(w.clone());
        }
    }
    if out.is_empty() {
        // Inconsistent histories (should not happen): fall back to last-writer-wins.
        let lw = l_sides
            .into_iter()
            .max_by(|a, b| side_key(a).cmp(&side_key(b)));
        let rw = r_sides
            .into_iter()
            .max_by(|a, b| side_key(a).cmp(&side_key(b)));
        out.extend(match (lw, rw) {
            (Some(a), Some(b)) => Some(if side_key(&a) >= side_key(&b) { a } else { b }),
            (a, b) => a.or(b),
        });
    }
    out.sort_by_key(|s| std::cmp::Reverse(side_key(s)));
    out
}

/// Merge a single-value (last-writer-wins) field.
pub fn merge_lww<T: Clone>(
    l: &Field<T>,
    lvv: &VersionVector,
    r: &Field<T>,
    rvv: &VersionVector,
) -> Field<T> {
    if l.dot == r.dot {
        return l.clone();
    }
    let l_saw_r = lvv.covers(&r.dot);
    let r_saw_l = rvv.covers(&l.dot);
    match (l_saw_r, r_saw_l) {
        (true, false) => l.clone(),
        (false, true) => r.clone(),
        _ => {
            if field_key(l) >= field_key(r) {
                l.clone()
            } else {
                r.clone()
            }
        }
    }
}

/// Latest write time of a favorite (any field).
pub fn favorite_stamp(rec: &FavoriteRecord) -> (Hlc, DeviceId) {
    [
        (rec.title.hlc, rec.title.dot.device),
        (rec.body.hlc, rec.body.dot.device),
        (rec.asset.hlc, rec.asset.dot.device),
        (rec.collection.hlc, rec.collection.dot.device),
        (rec.pinned.hlc, rec.pinned.dot.device),
        (rec.notes.hlc, rec.notes.dot.device),
        (rec.deleted.hlc, rec.deleted.dot.device),
    ]
    .into_iter()
    .max()
    .unwrap_or_default()
}

/// Latest write time of a collection (any field).
pub fn collection_stamp(rec: &CollectionRecord) -> (Hlc, DeviceId) {
    [
        (rec.name.hlc, rec.name.dot.device),
        (rec.parent.hlc, rec.parent.dot.device),
        (rec.sort_key.hlc, rec.sort_key.dot.device),
        (rec.color.hlc, rec.color.dot.device),
        (rec.deleted.hlc, rec.deleted.dot.device),
    ]
    .into_iter()
    .max()
    .unwrap_or_default()
}

/// Highest HLC anywhere in a favorite (fields, tags excluded). Used to advance the local clock.
pub fn favorite_max_hlc(rec: &FavoriteRecord) -> Hlc {
    let v = rec.visibility.as_ref().map(|f| f.hlc).unwrap_or_default();
    favorite_stamp(rec).0.max(rec.created).max(v)
}

/// Highest HLC anywhere in a collection.
pub fn collection_max_hlc(rec: &CollectionRecord) -> Hlc {
    let v = rec.visibility.as_ref().map(|f| f.hlc).unwrap_or_default();
    collection_stamp(rec).0.max(v)
}

fn value_bytes(v: &ciborium::Value) -> Vec<u8> {
    let mut out = Vec::new();
    let _ = ciborium::into_writer(v, &mut out);
    out
}

/// Union of unknown fields; see the module docs for the tie rules. The `skip` key (if any) is
/// handled elsewhere.
fn merge_extra(
    l: &Extra,
    lvv: &VersionVector,
    lstamp: (Hlc, DeviceId),
    r: &Extra,
    rvv: &VersionVector,
    rstamp: (Hlc, DeviceId),
    skip: Option<&str>,
) -> Extra {
    let mut out = Extra::new();
    let order = lvv.compare(rvv);
    for (k, lv) in l {
        if skip == Some(k.as_str()) {
            continue;
        }
        let v = match r.get(k) {
            None => lv.clone(),
            Some(rv) if rv == lv => lv.clone(),
            Some(rv) => {
                let remote_wins = match order {
                    lp_model::Causality::Before => true,
                    lp_model::Causality::After => false,
                    _ => match rstamp.cmp(&lstamp) {
                        Ordering::Greater => true,
                        Ordering::Less => false,
                        Ordering::Equal => value_bytes(rv) > value_bytes(lv),
                    },
                };
                if remote_wins {
                    rv.clone()
                } else {
                    lv.clone()
                }
            }
        };
        out.insert(k.clone(), v);
    }
    for (k, rv) in r {
        if skip == Some(k.as_str()) || out.contains_key(k) {
            continue;
        }
        out.insert(k.clone(), rv.clone());
    }
    out
}

/// Validate a record received from the network: every field's dot must be covered by the
/// record's own version vector.
pub fn validate_favorite(rec: &FavoriteRecord) -> bool {
    let vv = &rec.vv;
    [
        rec.title.dot,
        rec.body.dot,
        rec.asset.dot,
        rec.collection.dot,
        rec.pinned.dot,
        rec.notes.dot,
        rec.deleted.dot,
    ]
    .iter()
    .chain(rec.visibility.as_ref().map(|f| &f.dot))
    .all(|d| d.counter > 0 && vv.covers(d))
}

/// See [`validate_favorite`].
pub fn validate_collection(rec: &CollectionRecord) -> bool {
    let vv = &rec.vv;
    [
        rec.name.dot,
        rec.parent.dot,
        rec.sort_key.dot,
        rec.color.dot,
        rec.deleted.dot,
    ]
    .iter()
    .chain(rec.visibility.as_ref().map(|f| &f.dot))
    .all(|d| d.counter > 0 && vv.covers(d))
}

/// Merge a remote favorite into the local copy (or `None` if this device has never seen it).
///
/// `local_conflicts` are the conflicts currently stored for the favorite; they are only used
/// when the local record carries no siblings of its own.
pub fn merge_favorite(
    local: Option<&FavoriteRecord>,
    remote: &FavoriteRecord,
    local_conflicts: &[ConflictCopy],
) -> MergeResult {
    let Some(local) = local else {
        let mut record = remote.clone();
        normalize_favorite(&mut record);
        let conflicts = conflicts_of(&record);
        return MergeResult {
            record,
            conflicts,
            changed: true,
        };
    };

    let mut out = local.clone();

    // Immutable fields: identical on every replica in practice; pick deterministically if not.
    let lk = (local.created, local.origin_device, local.kind.as_str());
    let rk = (remote.created, remote.origin_device, remote.kind.as_str());
    if rk < lk {
        out.created = remote.created;
        out.origin_device = remote.origin_device;
        out.kind = remote.kind;
    }

    // Multi-value fields.
    let l_losers = read_siblings(local, local_conflicts);
    let r_losers = read_siblings(remote, &[]);
    let mut losers: [Vec<ConflictSide>; 3] = Default::default();
    for f in FIELDS {
        let i = field_index(f);
        let mut ls = vec![side_of(local, f)];
        ls.extend(l_losers[i].iter().cloned());
        let mut rs = vec![side_of(remote, f)];
        rs.extend(r_losers[i].iter().cloned());
        let merged = merge_mv(ls, &local.vv, rs, &remote.vv);
        if let Some((winner, rest)) = merged.split_first() {
            apply_side(&mut out, f, winner);
            losers[i] = rest.to_vec();
        }
    }

    out.collection = merge_lww(&local.collection, &local.vv, &remote.collection, &remote.vv);
    out.pinned = merge_lww(&local.pinned, &local.vv, &remote.pinned, &remote.vv);
    out.notes = merge_lww(&local.notes, &local.vv, &remote.notes, &remote.vv);
    out.deleted = merge_lww(&local.deleted, &local.vv, &remote.deleted, &remote.vv);
    out.purged = local.purged || remote.purged;
    out.visibility = merge_visibility(&local.visibility, &local.vv, &remote.visibility, &remote.vv);
    out.tags = local.tags.clone();
    out.tags.merge(&remote.tags);
    out.vv = local.vv.merged(&remote.vv);
    out.extra = merge_extra(
        &local.extra,
        &local.vv,
        favorite_stamp(local),
        &remote.extra,
        &remote.vv,
        favorite_stamp(remote),
        Some(CONFLICTS_KEY),
    );
    write_siblings(&mut out, &losers);
    if out.purged {
        purge_favorite(&mut out);
    }
    let conflicts = conflicts_of(&out);
    let changed = out != *local || conflicts != local_conflicts;
    MergeResult {
        record: out,
        conflicts,
        changed,
    }
}

/// Merge a remote collection into the local copy. Parent cycles are not fixed here: they
/// are resolved deterministically on read with [`crate::collections::effective_parents`].
pub fn merge_collection(
    local: Option<&CollectionRecord>,
    remote: &CollectionRecord,
) -> CollectionRecord {
    let Some(local) = local else {
        return remote.clone();
    };
    let (lv, rv) = (&local.vv, &remote.vv);
    CollectionRecord {
        id: local.id,
        name: merge_lww(&local.name, lv, &remote.name, rv),
        parent: merge_lww(&local.parent, lv, &remote.parent, rv),
        sort_key: merge_lww(&local.sort_key, lv, &remote.sort_key, rv),
        color: merge_lww(&local.color, lv, &remote.color, rv),
        deleted: merge_lww(&local.deleted, lv, &remote.deleted, rv),
        vv: lv.merged(rv),
        visibility: merge_visibility(&local.visibility, lv, &remote.visibility, rv),
        hidden: local.hidden,
        extra: merge_extra(
            &local.extra,
            lv,
            collection_stamp(local),
            &remote.extra,
            rv,
            collection_stamp(remote),
            None,
        ),
    }
}

/// A withdrawn copy is replaced by the full record: keep this device's own write counter.
///
/// The withdrawn copy may know of local writes that the full record never saw (their content
/// was dropped when the copy was withdrawn). If the counter went back to the full record's,
/// the next local edit would reuse the dot of such a write, and replicas that still hold the
/// old write would take the two for the same one and never converge.
fn keep_own_counter(vv: &mut VersionVector, withdrawn: &VersionVector, me: &DeviceId) {
    let mine = withdrawn.get(me);
    if mine > vv.get(me) {
        vv.0.insert(*me, mine);
    }
}

/// Merge a remote favorite as seen by device `me` of a team ([`People`]).
///
/// On top of [`merge_favorite`]: if the merged record is private to another person, only a
/// withdrawn copy is kept (content cleared, [`FavoriteRecord::hidden`]). A withdrawn copy
/// that meets a newer write sharing it again (or making it ours) is replaced by that full
/// record; one that meets an older full copy stays withdrawn and only learns its clock.
pub fn merge_favorite_for(
    local: Option<&FavoriteRecord>,
    remote: &FavoriteRecord,
    local_conflicts: &[ConflictCopy],
    people: &People,
    me: &DeviceId,
) -> MergeResult {
    let allowed = |v: &Option<Field<Visibility>>, origin: &FavoriteRecord| {
        let mut probe = origin.clone();
        probe.visibility = v.clone();
        people.allows(&people.favorite_visibility(&probe), me)
    };
    let withdrawn_merge = |l: &FavoriteRecord, v: Option<Field<Visibility>>| {
        let mut out = l.clone();
        out.visibility = v;
        out.vv = l.vv.merged(&remote.vv);
        out.deleted = merge_lww(&l.deleted, &l.vv, &remote.deleted, &remote.vv);
        out.purged = l.purged || remote.purged;
        hide_favorite(&mut out);
        let changed = out != *l;
        MergeResult {
            record: out,
            conflicts: Vec::new(),
            changed,
        }
    };
    match local {
        None => {
            let mut res = merge_favorite(None, remote, &[]);
            if remote.hidden || !allowed(&res.record.visibility, &res.record) {
                hide_favorite(&mut res.record);
                res.conflicts.clear();
            }
            res
        }
        Some(l) => {
            let v = merge_visibility(&l.visibility, &l.vv, &remote.visibility, &remote.vv);
            match (l.hidden, remote.hidden) {
                (false, false) => {
                    let mut res = merge_favorite(Some(l), remote, local_conflicts);
                    if !allowed(&res.record.visibility, &res.record) {
                        hide_favorite(&mut res.record);
                        res.conflicts.clear();
                        res.changed = res.record != *l || !local_conflicts.is_empty();
                    }
                    res
                }
                (false, true) => {
                    if allowed(&v, l) {
                        // A withdrawn copy that still lets us see it: ours is the better one.
                        MergeResult {
                            record: l.clone(),
                            conflicts: local_conflicts.to_vec(),
                            changed: false,
                        }
                    } else {
                        withdrawn_merge(l, v)
                    }
                }
                (true, false) => {
                    if allowed(&v, remote) {
                        let mut res = merge_favorite(None, remote, &[]);
                        if l.purged && !res.record.purged {
                            purge_favorite(&mut res.record);
                            res.conflicts.clear();
                        }
                        keep_own_counter(&mut res.record.vv, &l.vv, me);
                        res.changed = res.record != *l;
                        res
                    } else {
                        withdrawn_merge(l, v)
                    }
                }
                (true, true) => withdrawn_merge(l, v),
            }
        }
    }
}

/// Collection counterpart of [`merge_favorite_for`]. Returns the record to store.
pub fn merge_collection_for(
    local: Option<&CollectionRecord>,
    remote: &CollectionRecord,
    people: &People,
    me: &DeviceId,
) -> CollectionRecord {
    let allowed = |v: &Option<Field<Visibility>>, origin: &CollectionRecord| {
        let mut probe = origin.clone();
        probe.visibility = v.clone();
        people.allows(&people.collection_visibility(&probe), me)
    };
    let withdrawn_merge = |l: &CollectionRecord, v: Option<Field<Visibility>>| {
        let mut out = l.clone();
        out.visibility = v;
        out.vv = l.vv.merged(&remote.vv);
        out.deleted = merge_lww(&l.deleted, &l.vv, &remote.deleted, &remote.vv);
        hide_collection(&mut out);
        out
    };
    match local {
        None => {
            let mut out = remote.clone();
            if remote.hidden || !allowed(&out.visibility, &out) {
                hide_collection(&mut out);
            }
            out
        }
        Some(l) => {
            let v = merge_visibility(&l.visibility, &l.vv, &remote.visibility, &remote.vv);
            match (l.hidden, remote.hidden) {
                (false, false) => {
                    let mut out = merge_collection(Some(l), remote);
                    if !allowed(&out.visibility, &out) {
                        hide_collection(&mut out);
                    }
                    out
                }
                (false, true) if allowed(&v, l) => l.clone(),
                (true, false) if allowed(&v, remote) => {
                    let mut out = remote.clone();
                    out.hidden = false;
                    keep_own_counter(&mut out.vv, &l.vv, me);
                    out
                }
                _ => withdrawn_merge(l, v),
            }
        }
    }
}

/// What to send to `peer` for a stored record, or `None` to send nothing.
///
/// - A record the peer may see goes as it is.
/// - A record private to another person goes as a withdrawn copy, but only if it was ever
///   shared (it has an explicit visibility); a record that was always private is never
///   mentioned to anyone else.
/// - A withdrawn copy goes only to peers that may not see the record either (it tells them to
///   withdraw theirs); a peer allowed to see it gets the full record from somewhere else.
pub fn outgoing(
    rec: &lp_model::SyncRecord,
    people: &People,
    peer: &DeviceId,
) -> Option<lp_model::SyncRecord> {
    use lp_model::SyncRecord;
    if people.is_single() {
        return Some(rec.clone());
    }
    let allowed = people.may_see(rec, peer);
    match (rec.is_hidden(), allowed) {
        (false, true) => Some(rec.clone()),
        (true, true) => None,
        (true, false) => Some(rec.clone()),
        (false, false) => {
            rec.visibility_field()?;
            Some(match rec {
                SyncRecord::Favorite(f) => {
                    let mut f = f.clone();
                    hide_favorite(&mut f);
                    SyncRecord::Favorite(f)
                }
                SyncRecord::Collection(c) => {
                    let mut c = c.clone();
                    hide_collection(&mut c);
                    SyncRecord::Collection(c)
                }
            })
        }
    }
}

/// The id a conflict refers to; convenience for stores.
pub fn conflict_favorite(c: &ConflictCopy) -> RecordId {
    c.favorite_id
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit;
    use lp_model::{FavoriteKind, HlcClock, RecordId};
    use proptest::prelude::*;

    fn dev(n: u8) -> DeviceId {
        DeviceId([n; 16])
    }

    fn new_fav(d: DeviceId, hlc: Hlc) -> FavoriteRecord {
        FavoriteRecord::new(
            RecordId([9; 16]),
            FavoriteKind::Text,
            d,
            hlc,
            "title".into(),
            Some("body".into()),
            None,
            None,
        )
    }

    fn join(a: &FavoriteRecord, b: &FavoriteRecord) -> FavoriteRecord {
        merge_favorite(Some(a), b, &conflicts_of(a)).record
    }

    // Case: local copy (hlc 10) merges a remote copy whose title device 2 set to "new" at hlc 20;
    // then the reverse (local newer, remote old).
    // Expected: title "new", no conflicts, changed = true; the reverse gives changed = false and
    // the local record unchanged.
    #[test]
    fn remote_newer_edit_is_taken() {
        let a = new_fav(dev(1), Hlc::new(10, 0));
        let mut b = a.clone();
        edit::set_title(&mut b, dev(2), Hlc::new(20, 0), "new".into());
        let m = merge_favorite(Some(&a), &b, &[]);
        assert_eq!(m.record.title.value, "new");
        assert!(m.conflicts.is_empty());
        assert!(m.changed);
        // Local newer, remote old → keep local, unchanged.
        let m2 = merge_favorite(Some(&b), &a, &[]);
        assert!(!m2.changed);
        assert_eq!(m2.record, b);
    }

    // TC15: concurrent edits of the same text keep both versions.
    // Case: concurrent title edits "from mac" (dev 1, hlc 20) and "from phone" (dev 2, hlc 30).
    // Expected: both merge orders give the same record, live title "from phone" and one Title
    // conflict (a = "from phone", b = "from mac"); a third replica and a fresh one see the same
    // conflict; a newer write of "from mac" clears the conflict and the title is "from mac".
    #[test]
    fn concurrent_title_edits_make_conflict_with_lww_live_value() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut x = base.clone();
        let mut y = base.clone();
        edit::set_title(&mut x, dev(1), Hlc::new(20, 0), "from mac".into());
        edit::set_title(&mut y, dev(2), Hlc::new(30, 0), "from phone".into());
        let xy = merge_favorite(Some(&x), &y, &[]);
        let yx = merge_favorite(Some(&y), &x, &[]);
        assert_eq!(xy.record, yx.record);
        assert_eq!(xy.record.title.value, "from phone");
        assert_eq!(xy.conflicts.len(), 1);
        assert_eq!(xy.conflicts, yx.conflicts);
        let c = &xy.conflicts[0];
        assert_eq!(c.field, ConflictField::Title);
        assert_eq!(c.a.value, ConflictValue::Text(Some("from phone".into())));
        assert_eq!(c.b.value, ConflictValue::Text(Some("from mac".into())));

        // A third replica that only receives the merged record shows the same conflict.
        let z = merge_favorite(Some(&base), &xy.record, &[]);
        assert_eq!(z.conflicts, xy.conflicts);
        let fresh = merge_favorite(None, &xy.record, &[]);
        assert_eq!(fresh.conflicts, xy.conflicts);

        // Resolving (a newer write that saw both sides) clears the conflict everywhere.
        let mut resolved = xy.record.clone();
        edit::set_title(&mut resolved, dev(1), Hlc::new(40, 0), "from mac".into());
        assert!(conflicts_of(&resolved).is_empty());
        let back = merge_favorite(Some(&yx.record), &resolved, &yx.conflicts);
        assert!(back.conflicts.is_empty());
        assert_eq!(back.record.title.value, "from mac");
    }

    // Case: concurrent notes edits "x" (hlc 20) and "y" (hlc 15), plus pinned = true on the "y" side.
    // Expected: notes "x", pinned true, no conflicts.
    #[test]
    fn concurrent_lww_fields_have_no_conflict() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut x = base.clone();
        let mut y = base.clone();
        edit::set_notes(&mut x, dev(1), Hlc::new(20, 0), "x".into());
        edit::set_notes(&mut y, dev(2), Hlc::new(15, 0), "y".into());
        edit::set_pinned(&mut y, dev(2), Hlc::new(16, 0), true);
        let m = merge_favorite(Some(&x), &y, &[]);
        assert_eq!(m.record.notes.value, "x");
        assert!(m.record.pinned.value);
        assert!(m.conflicts.is_empty());
    }

    // Case: one replica sets the title "t2", the other concurrently sets the body "b2".
    // Expected: title "t2", body Some("b2"), no conflicts.
    #[test]
    fn different_fields_merge_without_conflict() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut x = base.clone();
        let mut y = base.clone();
        edit::set_title(&mut x, dev(1), Hlc::new(20, 0), "t2".into());
        edit::set_body(&mut y, dev(2), Hlc::new(21, 0), Some("b2".into()));
        let m = merge_favorite(Some(&x), &y, &[]);
        assert_eq!(m.record.title.value, "t2");
        assert_eq!(m.record.body.value.as_deref(), Some("b2"));
        assert!(m.conflicts.is_empty());
    }

    // PRD §6.6 / TC37: delete wins the live state; the concurrent edit is kept in the trash copy.
    // Case: one replica deletes (hlc 20), another sets the title "edited" (hlc 30).
    // Expected: both merge orders give the same record; it is in the trash with title "edited".
    #[test]
    fn delete_vs_concurrent_edit_is_not_resurrected() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut del = base.clone();
        let mut ed = base.clone();
        edit::delete(&mut del, dev(1), Hlc::new(20, 0));
        edit::set_title(&mut ed, dev(2), Hlc::new(30, 0), "edited".into());
        let a = merge_favorite(Some(&del), &ed, &[]).record;
        let b = merge_favorite(Some(&ed), &del, &[]).record;
        assert_eq!(a, b);
        assert!(a.in_trash());
        assert_eq!(a.title.value, "edited");
    }

    // Case: one replica deletes and purges; another restores and sets the title "secret" later.
    // Expected: both merge orders equal; purged = true, not live, title "".
    #[test]
    fn purge_dominates() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut p = base.clone();
        edit::delete(&mut p, dev(1), Hlc::new(20, 0));
        purge_favorite(&mut p);
        let mut r = base.clone();
        edit::restore(&mut r, dev(2), Hlc::new(30, 0));
        edit::set_title(&mut r, dev(2), Hlc::new(31, 0), "secret".into());
        let a = merge_favorite(Some(&p), &r, &[]).record;
        let b = merge_favorite(Some(&r), &p, &[]).record;
        assert_eq!(a, b);
        assert!(a.purged && !a.is_live());
        assert_eq!(a.title.value, "");
    }

    // Case: x adds tag "work", y (copied from x) removes it, then x adds it again; merge y with x.
    // Expected: the merged tags contain "work".
    #[test]
    fn tags_add_wins_across_merge() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut x = base.clone();
        edit::add_tag(&mut x, dev(1), Hlc::new(11, 0), "work");
        let mut y = x.clone();
        edit::remove_tag(&mut y, dev(2), Hlc::new(12, 0), "work");
        edit::add_tag(&mut x, dev(1), Hlc::new(13, 0), "work");
        let m = join(&y, &x);
        assert!(m.tags.contains("work"));
    }

    // Case: x carries unknown field future_a = 1, y carries future_b = "x" and a notes edit.
    // Expected: both join orders equal, both unknown keys kept, and a CBOR round trip of the
    // merged record gives back an equal record.
    #[test]
    fn unknown_fields_preserved_and_unioned() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut x = base.clone();
        x.extra
            .insert("future_a".into(), ciborium::Value::Integer(1.into()));
        let mut y = base.clone();
        edit::set_notes(&mut y, dev(2), Hlc::new(20, 0), "n".into());
        y.extra
            .insert("future_b".into(), ciborium::Value::Text("x".into()));
        let a = join(&x, &y);
        let b = join(&y, &x);
        assert_eq!(a, b);
        assert!(a.extra.contains_key("future_a") && a.extra.contains_key("future_b"));
        // Round trip through CBOR keeps siblings and unknown fields.
        let bytes = to_cbor(&lp_model::SyncRecord::Favorite(a.clone())).unwrap();
        let back: lp_model::SyncRecord = from_cbor(&bytes).unwrap();
        assert_eq!(back, lp_model::SyncRecord::Favorite(a));
    }

    // Case: concurrent titles "x"/"y" make a conflict; the merged record's extra (where conflicts
    // are stored) is cleared and merged with y again, passing the earlier conflicts as local.
    // Expected: the same conflicts as the first merge.
    #[test]
    fn local_conflicts_fallback_when_extra_lost() {
        let base = new_fav(dev(1), Hlc::new(10, 0));
        let mut x = base.clone();
        let mut y = base.clone();
        edit::set_title(&mut x, dev(1), Hlc::new(20, 0), "x".into());
        edit::set_title(&mut y, dev(2), Hlc::new(30, 0), "y".into());
        let m = merge_favorite(Some(&x), &y, &[]);
        let mut stripped = m.record.clone();
        stripped.extra.clear();
        let again = merge_favorite(Some(&stripped), &y, &m.conflicts);
        assert_eq!(again.conflicts, m.conflicts);
    }

    // Case: collection "A" renamed concurrently to "A1" (dev 1, hlc 5) and "A2" (dev 2, hlc 6).
    // Expected: both merge orders equal, name "A2".
    #[test]
    fn collection_merge_lww() {
        let d1 = dev(1);
        let mut a =
            CollectionRecord::new(RecordId([3; 16]), d1, Hlc::new(1, 0), "A".into(), None, 0);
        let mut b = a.clone();
        let (dot, h) = a.begin_edit(d1, Hlc::new(5, 0));
        a.name = Field::new("A1".into(), dot, h);
        let (dot, h) = b.begin_edit(dev(2), Hlc::new(6, 0));
        b.name = Field::new("A2".into(), dot, h);
        let x = merge_collection(Some(&a), &b);
        let y = merge_collection(Some(&b), &a);
        assert_eq!(x, y);
        assert_eq!(x.name.value, "A2");
    }

    // ---- property tests (TC15, TC28) ----

    #[derive(Clone, Debug)]
    enum Op {
        Title(u8),
        Body(u8),
        Asset(u8),
        Notes(u8),
        Pinned(bool),
        Collection(u8),
        Delete,
        Restore,
        Purge,
        AddTag(u8),
        RemoveTag(u8),
        Resolve,
        Tick(u16),
        Sync(usize),
    }

    fn op_strategy(n: usize) -> impl Strategy<Value = (usize, Op)> {
        let op = prop_oneof![
            4 => (0u8..4).prop_map(Op::Title),
            3 => (0u8..4).prop_map(Op::Body),
            2 => (0u8..3).prop_map(Op::Asset),
            2 => (0u8..4).prop_map(Op::Notes),
            1 => any::<bool>().prop_map(Op::Pinned),
            2 => (0u8..3).prop_map(Op::Collection),
            1 => Just(Op::Delete),
            1 => Just(Op::Restore),
            1 => Just(Op::Purge),
            2 => (0u8..3).prop_map(Op::AddTag),
            2 => (0u8..3).prop_map(Op::RemoveTag),
            1 => Just(Op::Resolve),
            2 => any::<u16>().prop_map(Op::Tick),
            6 => (0..n).prop_map(Op::Sync),
        ];
        (0..n, op)
    }

    struct Rep {
        dev: DeviceId,
        clock: HlcClock,
        skew: i64,
        rec: Option<FavoriteRecord>,
    }

    fn asset(n: u8) -> AssetRef {
        AssetRef {
            hash: lp_model::AssetHash([n; 32]),
            size: n as u64 * 100,
            mime: "image/png".into(),
            filename: format!("f{n}.png"),
            thumb: None,
            info: None,
            thumb_size: None,
        }
    }

    fn apply(reps: &mut [Rep], wall: &mut u64, who: usize, op: &Op) {
        *wall += 1;
        if let Op::Sync(from) = op {
            let from = *from;
            if from == who {
                return;
            }
            if let Some(r) = reps[from].rec.clone() {
                let me = &mut reps[who];
                me.clock.observe(favorite_max_hlc(&r));
                let lc = me.rec.as_ref().map(conflicts_of).unwrap_or_default();
                let m = merge_favorite(me.rec.as_ref(), &r, &lc);
                me.rec = Some(m.record);
            }
            return;
        }
        if let Op::Tick(ms) = op {
            *wall += *ms as u64;
            return;
        }
        let me = &mut reps[who];
        let now = me.clock.tick((*wall as i64 + me.skew).max(0) as u64);
        let d = me.dev;
        let Some(rec) = me.rec.as_mut() else { return };
        if rec.purged {
            return;
        }
        match op {
            Op::Title(n) => edit::set_title(rec, d, now, format!("t{n}")),
            Op::Body(n) => edit::set_body(rec, d, now, Some(format!("b{n}"))),
            Op::Asset(n) => edit::set_asset(rec, d, now, Some(asset(*n))),
            Op::Notes(n) => edit::set_notes(rec, d, now, format!("n{n}")),
            Op::Pinned(p) => edit::set_pinned(rec, d, now, *p),
            Op::Collection(n) => edit::set_collection(rec, d, now, Some(RecordId([*n; 16]))),
            Op::Delete => edit::delete(rec, d, now),
            Op::Restore => edit::restore(rec, d, now),
            Op::Purge => {
                if rec.in_trash() {
                    purge_favorite(rec)
                }
            }
            Op::AddTag(n) => edit::add_tag(rec, d, now, &format!("tag{n}")),
            Op::RemoveTag(n) => edit::remove_tag(rec, d, now, &format!("tag{n}")),
            Op::Resolve => {
                if let Some(c) = conflicts_of(rec).first().cloned() {
                    edit::resolve_conflict(rec, d, now, &c, false);
                }
            }
            Op::Tick(_) | Op::Sync(_) => {}
        }
    }

    fn run_model(n: usize, ops: &[(usize, Op)], final_order: &[usize]) -> Vec<FavoriteRecord> {
        let mut wall = 1_000u64;
        let mut reps: Vec<Rep> = (0..n)
            .map(|i| Rep {
                dev: dev(i as u8 + 1),
                clock: HlcClock::new(),
                skew: [0i64, -500, 700, 40][i % 4],
                rec: None,
            })
            .collect();
        let h = reps[0].clock.tick(wall);
        reps[0].rec = Some(new_fav(reps[0].dev, h));
        for (who, op) in ops {
            apply(&mut reps, &mut wall, *who, op);
        }
        // Final anti-entropy: every replica merges every other in the given order, twice.
        for _ in 0..2 {
            for &i in final_order {
                for j in 0..n {
                    apply(&mut reps, &mut wall, i % n, &Op::Sync(j));
                }
            }
        }
        reps.into_iter().map(|r| r.rec.expect("record")).collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 256, .. ProptestConfig::default() })]

        // TC15, TC28: random edits on 3 replicas, merged in random orders, converge to
        // identical records and identical conflict sets.
        // Case: up to 60 random ops on 3 replicas with skewed clocks, then two full sync rounds in a
        // shuffled order.
        // Expected: all 3 records are equal and have identical conflict sets.
        #[test]
        fn replicas_converge(ops in proptest::collection::vec(op_strategy(3), 0..60),
                             order in Just(vec![0usize, 1, 2]).prop_shuffle()) {
            let recs = run_model(3, &ops, &order);
            for r in &recs[1..] {
                prop_assert_eq!(r, &recs[0]);
                prop_assert_eq!(conflicts_of(r), conflicts_of(&recs[0]));
            }
        }

        // Case: up to 80 random ops on 4 replicas, then two full sync rounds in a shuffled order.
        // Expected: all 4 records are equal, and conflicts_of gives an identical conflict list on
        // every replica (compared on its own, field by field and side by side, not only through
        // the records), each conflict naming this favorite.
        #[test]
        fn four_replicas_converge(ops in proptest::collection::vec(op_strategy(4), 0..80),
                                  order in Just(vec![0usize, 1, 2, 3]).prop_shuffle()) {
            let recs = run_model(4, &ops, &order);
            let first = conflicts_of(&recs[0]);
            prop_assert!(first.iter().all(|c| c.favorite_id == recs[0].id));
            for r in &recs[1..] {
                prop_assert_eq!(r, &recs[0]);
                prop_assert_eq!(conflicts_of(r), first.clone());
            }
        }

        // Algebraic laws on states reached by random histories.
        // Case: 3 replicas from one base after up to 50 random ops.
        // Expected: join(a, a) = normalized a; join is commutative and associative; join(ab, b) and
        // join(ab, a) both equal ab.
        #[test]
        fn merge_is_a_join(ops in proptest::collection::vec(op_strategy(3), 0..50)) {
            let mut wall = 1_000u64;
            let mut reps: Vec<Rep> = (0..3).map(|i| Rep { dev: dev(i as u8 + 1), clock: HlcClock::new(), skew: 0, rec: None }).collect();
            let h = reps[0].clock.tick(wall);
            let base = new_fav(reps[0].dev, h);
            for r in reps.iter_mut() { r.rec = Some(base.clone()); }
            for (who, op) in &ops { apply(&mut reps, &mut wall, *who, op); }
            let a = reps[0].rec.clone().unwrap();
            let b = reps[1].rec.clone().unwrap();
            let c = reps[2].rec.clone().unwrap();
            // idempotent
            prop_assert_eq!(join(&a, &a), {let mut x = a.clone(); normalize_favorite(&mut x); x});
            // commutative
            prop_assert_eq!(join(&a, &b), join(&b, &a));
            // associative
            prop_assert_eq!(join(&join(&a, &b), &c), join(&a, &join(&b, &c)));
            // absorbing repeats
            let ab = join(&a, &b);
            prop_assert_eq!(join(&ab, &b), ab.clone());
            prop_assert_eq!(join(&ab, &a), ab);
        }
    }
}

/// Tests of the private helpers that the public merge functions cannot reach with honest
/// inputs (named case matrix: `tests/merge_matrix.rs`).
#[cfg(test)]
mod private_tests {
    use super::*;
    use lp_model::{AssetHash, FavoriteKind};

    fn dev(n: u8) -> DeviceId {
        DeviceId([n; 16])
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
    fn text(s: &str, d: Dot, ms: u64) -> ConflictSide {
        ConflictSide {
            value: ConflictValue::Text(Some(s.into())),
            dot: d,
            hlc: Hlc::new(ms, 0),
        }
    }
    fn fav() -> FavoriteRecord {
        FavoriteRecord::new(
            RecordId([9; 16]),
            FavoriteKind::Text,
            dev(1),
            Hlc::new(10, 0),
            "title".into(),
            Some("body".into()),
            None,
            None,
        )
    }
    fn file() -> AssetRef {
        AssetRef {
            hash: AssetHash([1; 32]),
            size: 1,
            mime: "x".into(),
            filename: "f".into(),
            thumb: None,
            info: None,
            thumb_size: None,
        }
    }

    #[test]
    fn field_index_order_is_title_body_asset() {
        // Case: the three conflict-able fields.
        // Expected: indexes 0, 1, 2 for Title, Body, Asset.
        assert_eq!(field_index(ConflictField::Title), 0);
        assert_eq!(field_index(ConflictField::Body), 1);
        assert_eq!(field_index(ConflictField::Asset), 2);
    }

    #[test]
    fn apply_side_with_a_value_of_the_wrong_kind_writes_the_empty_value() {
        let d = dot(2, 1);
        let asset_side = ConflictSide {
            value: ConflictValue::Asset(Some(file())),
            dot: d,
            hlc: Hlc::new(20, 0),
        };
        let text_side = text("x", d, 20);
        // Case: a file value applied to the title.
        // Expected: title "" with the side's dot.
        let mut r = fav();
        apply_side(&mut r, ConflictField::Title, &asset_side);
        assert_eq!(r.title, Field::new(String::new(), d, Hlc::new(20, 0)));
        // Case: a file value applied to the body.
        // Expected: body None with the side's dot.
        let mut r = fav();
        apply_side(&mut r, ConflictField::Body, &asset_side);
        assert_eq!(r.body, Field::new(None, d, Hlc::new(20, 0)));
        // Case: a text value applied to the asset.
        // Expected: asset None with the side's dot.
        let mut r = fav();
        apply_side(&mut r, ConflictField::Asset, &text_side);
        assert_eq!(r.asset, Field::new(None, d, Hlc::new(20, 0)));
        // Case: a title side without text (Text(None)).
        // Expected: title "".
        let none_side = ConflictSide {
            value: ConflictValue::Text(None),
            dot: d,
            hlc: Hlc::new(20, 0),
        };
        let mut r = fav();
        apply_side(&mut r, ConflictField::Title, &none_side);
        assert_eq!(r.title.value, "");
    }

    #[test]
    fn merge_mv_cases() {
        let a = text("a", dot(1, 2), 20);
        let b = text("b", dot(2, 1), 30);
        // Case: both sides empty. Expected: empty.
        assert_eq!(merge_mv(vec![], &vv(&[]), vec![], &vv(&[])), vec![]);
        // Case: only the remote has a sibling the local side has not seen. Expected: it.
        assert_eq!(
            merge_mv(vec![], &vv(&[]), vec![b.clone()], &vv(&[(2, 1)])),
            vec![b.clone()]
        );
        // Case: the local sibling was seen by the remote, which holds none (inconsistent).
        // Expected: the fallback keeps the only candidate.
        assert_eq!(
            merge_mv(vec![a.clone()], &vv(&[(1, 2)]), vec![], &vv(&[(1, 2)])),
            vec![a.clone()]
        );
        // Case: the same, mirrored. Expected: the remote one.
        assert_eq!(
            merge_mv(vec![], &vv(&[(2, 1)]), vec![b.clone()], &vv(&[(2, 1)])),
            vec![b.clone()]
        );
        // Case: concurrent siblings. Expected: both, newest first.
        assert_eq!(
            merge_mv(
                vec![a.clone()],
                &vv(&[(1, 2)]),
                vec![b.clone()],
                &vv(&[(2, 1)])
            ),
            vec![b.clone(), a.clone()]
        );
        // Case: both sides hold the same two siblings. Expected: both, once each.
        assert_eq!(
            merge_mv(
                vec![a.clone(), b.clone()],
                &vv(&[(1, 2), (2, 1)]),
                vec![b.clone(), a.clone()],
                &vv(&[(1, 2), (2, 1)])
            ),
            vec![b.clone(), a.clone()]
        );
        // Case: both vectors cover both dots but each side holds only its own (inconsistent).
        // Expected: the fallback picks the later write only.
        assert_eq!(
            merge_mv(
                vec![a.clone()],
                &vv(&[(1, 2), (2, 1)]),
                vec![b.clone()],
                &vv(&[(1, 2), (2, 1)])
            ),
            vec![b]
        );
    }

    #[test]
    fn stored_siblings_are_read_deduplicated_newest_first_and_only_for_the_live_winner() {
        // Case: the stored title set (winner = the live title dot) lists: a loser at t=20, the
        //       same loser again, a loser at t=30, and an entry with the live dot itself. A
        //       body set names a winner that is not the live body dot.
        // Expected: title losers = [t=30, t=20]; body losers = []; asset losers = [].
        let mut r = fav();
        let live = r.title.dot;
        let l20 = text("x", dot(2, 1), 20);
        let l30 = text("y", dot(3, 1), 30);
        let stored = StoredSiblings {
            sets: vec![
                StoredSet {
                    field: ConflictField::Title,
                    winner: live,
                    losers: vec![l20.clone(), l20.clone(), l30.clone(), text("title", live, 10)],
                },
                StoredSet {
                    field: ConflictField::Body,
                    winner: dot(7, 7),
                    losers: vec![text("stale", dot(2, 1), 20)],
                },
            ],
        };
        r.extra.insert(
            CONFLICTS_KEY.into(),
            ciborium::Value::Bytes(to_cbor(&stored).unwrap()),
        );
        let got = read_siblings(&r, &[]);
        assert_eq!(got[0], vec![l30, l20]);
        assert!(got[1].is_empty() && got[2].is_empty());
        assert_eq!(conflicts_of(&r).len(), 2);
    }

    #[test]
    fn write_siblings_stores_only_fields_with_losers_and_removes_the_key_when_none() {
        // Case: one loser for the body only.
        // Expected: the key holds exactly one set (body, winner = the live body dot).
        let mut r = fav();
        let loser = text("old", dot(2, 1), 5);
        let mut losers: [Vec<ConflictSide>; 3] = Default::default();
        losers[1] = vec![loser.clone()];
        write_siblings(&mut r, &losers);
        let Some(ciborium::Value::Bytes(b)) = r.extra.get(CONFLICTS_KEY) else {
            panic!("siblings key missing");
        };
        let stored: StoredSiblings = from_cbor(b).unwrap();
        assert_eq!(
            stored,
            StoredSiblings {
                sets: vec![StoredSet {
                    field: ConflictField::Body,
                    winner: r.body.dot,
                    losers: vec![loser],
                }]
            }
        );
        // Case: no losers at all. Expected: the key is removed.
        write_siblings(&mut r, &Default::default());
        assert!(!r.extra.contains_key(CONFLICTS_KEY));
    }

    #[test]
    fn merge_extra_skips_only_the_named_key() {
        let int = |n: i64| ciborium::Value::Integer(n.into());
        let l: Extra = [("skip".to_string(), int(1)), ("".to_string(), int(2))].into();
        let r: Extra = [("skip".to_string(), int(3)), ("other".to_string(), int(4))].into();
        let stamp = (Hlc::new(1, 0), dev(1));
        // Case: skip = Some("skip").
        // Expected: "skip" is left out; "" and "other" are kept.
        let out = merge_extra(&l, &vv(&[]), stamp, &r, &vv(&[]), stamp, Some("skip"));
        assert_eq!(out.keys().cloned().collect::<Vec<_>>(), vec!["", "other"]);
        // Case: skip = None.
        // Expected: all three keys; on equal vectors and stamps the larger
        //       encoding (3) wins for "skip".
        let out = merge_extra(&l, &vv(&[]), stamp, &r, &vv(&[]), stamp, None);
        assert_eq!(out.len(), 3);
        assert_eq!(out.get("skip"), Some(&int(3)));
    }

    #[test]
    fn keep_own_counter_only_raises_this_devices_entry() {
        // Case: the withdrawn copy knows {1:3, 3:2, 4:5}; the full record has {1:4, 3:1}.
        // Expected: for device 3, {1:4, 3:2} (own counter raised, device 4's not copied).
        let mut v = vv(&[(1, 4), (3, 1)]);
        keep_own_counter(&mut v, &vv(&[(1, 3), (3, 2), (4, 5)]), &dev(3));
        assert_eq!(v, vv(&[(1, 4), (3, 2)]));
        // Case: the full record already has a higher own counter.
        // Expected: unchanged.
        let mut v = vv(&[(1, 4), (3, 7)]);
        keep_own_counter(&mut v, &vv(&[(3, 2)]), &dev(3));
        assert_eq!(v, vv(&[(1, 4), (3, 7)]));
        // Case: the device never wrote the record.
        // Expected: no entry is added.
        let mut v = vv(&[(1, 4)]);
        keep_own_counter(&mut v, &vv(&[(1, 3)]), &dev(3));
        assert_eq!(v, vv(&[(1, 4)]));
    }
}
