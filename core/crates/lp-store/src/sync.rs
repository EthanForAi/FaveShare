//! [`SyncStore`] implementation, membership log and conflict resolution.

use crate::rows::{self, decode_vv, load_conflicts};
use crate::util::{lock, DbExt};
use crate::Store;
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::{
    ChangeBatch, ConflictCopy, ConflictField, ConflictValue, CoreError, CoreEvent, DeviceId,
    FavoriteRecord, Field, Hlc, MemberEntry, MemberOp, MergeBase, MergeFn, PeerCursor, RecordId,
    RecordKind, Result, SyncRecord, SyncStore, VersionVector,
};
use rusqlite::{params, OptionalExtension};
use std::collections::HashMap;

/// How the user resolved a conflict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictChoice {
    /// Keep side `a` of every conflicting field.
    A,
    /// Keep side `b`.
    B,
    /// Keep `a` in this favorite and save `b` as a new favorite titled "<title> (<device> version)".
    KeepBoth,
}

/// Key under which `lp-sync` keeps concurrent siblings of title/body/asset in
/// `FavoriteRecord::extra` (`lp_sync::merge::CONFLICTS_KEY`).
const SIBLINGS_KEY: &str = "_lp_siblings";

fn id16(b: &[u8]) -> Result<RecordId> {
    <[u8; 16]>::try_from(b)
        .map(RecordId)
        .map_err(|_| CoreError::Corrupt("record id".into()))
}

impl Store {
    /// Display names of devices, from the membership logs (adds and renames): the shared
    /// group's (teammates' devices), then My devices' (which wins for my own devices).
    pub fn member_names(&self) -> Result<HashMap<DeviceId, String>> {
        let mut names = HashMap::new();
        for e in self.shared_log()?.into_iter().chain(self.membership_log()?) {
            match e.op {
                MemberOp::Add { device, name, .. } | MemberOp::Rename { device, name } => {
                    names.insert(device, name);
                }
                _ => {}
            }
        }
        names.insert(self.device, self.device_name());
        Ok(names)
    }

    /// Name of a device for display ("MacBook"); falls back to a short id.
    pub fn device_display_name(&self, d: &DeviceId) -> String {
        self.member_names()
            .ok()
            .and_then(|m| m.get(d).cloned())
            .unwrap_or_else(|| d.to_hex()[..8].to_string())
    }

    /// The shared group's membership log (design-shared-groups.md), oldest first.
    pub fn shared_log(&self) -> Result<Vec<MemberEntry>> {
        self.read(|c| {
            let mut st = c
                .prepare("SELECT entry FROM shared_member_log ORDER BY pos")
                .db()?;
            let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(from_cbor(&r.db()?)?);
            }
            Ok(out)
        })
    }

    /// Append verified entries to the shared group's log (duplicates ignored).
    pub fn append_shared(&self, entries: &[MemberEntry]) -> Result<()> {
        self.append_log("shared_member_log", entries)
    }

    /// Forget the shared group's log (left or removed; My devices stay).
    pub fn clear_shared_log(&self) -> Result<()> {
        {
            let conn = lock(&self.db);
            conn.execute("DELETE FROM shared_member_log", []).db()?;
        }
        self.forget_people();
        self.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// Forget the membership log (before joining a group again after this device was removed).
    pub fn clear_membership_log(&self) -> Result<()> {
        {
            let conn = lock(&self.db);
            conn.execute("DELETE FROM member_log", []).db()?;
        }
        self.forget_people();
        self.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// Stored conflicts of a favorite.
    pub fn conflicts(&self, favorite_id: &RecordId) -> Result<Vec<ConflictCopy>> {
        self.read(|c| load_conflicts(c, favorite_id))
    }

    /// Every peer cursor.
    pub fn peer_cursors(&self) -> Result<Vec<(DeviceId, PeerCursor)>> {
        self.read(|c| {
            let mut st = c
                .prepare("SELECT peer_id, sent_acked_seq, last_seen, needs_full FROM peer_cursor")
                .db()?;
            let rows = st
                .query_map([], |r| {
                    Ok((
                        r.get::<_, Vec<u8>>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                })
                .db()?;
            let mut out = Vec::new();
            for row in rows {
                let (p, s, l, n) = row.db()?;
                let Ok(arr) = <[u8; 16]>::try_from(p.as_slice()) else {
                    continue;
                };
                out.push((
                    DeviceId(arr),
                    PeerCursor {
                        sent_acked_seq: s as u64,
                        last_seen: Hlc(l as u64),
                        needs_full_reconcile: n != 0,
                    },
                ));
            }
            Ok(out)
        })
    }

    /// Resolve a favorite's conflicts. This is a local edit: each conflicting field gets the
    /// chosen side's value with a new dot, so the version vector covers both sides, and the
    /// stored conflicts are cleared. Of a field with more than two versions this settles the
    /// newest two, the ones the apps show; the others stay as the next conflict.
    pub fn resolve_conflict(
        &self,
        favorite_id: &RecordId,
        choice: ConflictChoice,
    ) -> Result<Option<RecordId>> {
        let names = self.member_names()?;
        self.write(|ctx| {
            let conflicts = load_conflicts(&ctx.tx, favorite_id)?;
            if conflicts.is_empty() {
                return Ok(None);
            }
            let old = ctx.favorite(favorite_id)?;
            let mut rec = old.clone();
            let hlc = ctx.tick();
            let (dot, hlc) = rec.begin_edit(ctx.device, hlc);
            let mut other = old.clone();
            let mut other_device = None;
            let mut shown: Vec<&ConflictCopy> = Vec::new();
            for c in &conflicts {
                if !shown.iter().any(|s| s.field == c.field) {
                    shown.push(c);
                }
            }
            for c in &shown {
                let (keep, alt) = match choice {
                    ConflictChoice::A | ConflictChoice::KeepBoth => (&c.a, &c.b),
                    ConflictChoice::B => (&c.b, &c.a),
                };
                apply_side(&mut rec, c.field, &keep.value, dot, hlc);
                apply_side(&mut other, c.field, &alt.value, dot, hlc);
                other_device.get_or_insert(alt.dot.device);
            }
            // Every conflicting field now holds a write that has seen both shown siblings.
            rec.extra.remove(SIBLINGS_KEY);
            for c in &shown {
                if let (ConflictValue::Text(a), ConflictValue::Text(b)) = (&c.a.value, &c.b.value) {
                    let seen = [a, b].map(|t| t.clone().unwrap_or_default());
                    lp_sync::merge::keep_unseen(&old, &mut rec, c.field, &seen);
                }
            }
            ctx.store_favorite(&rec, None, Some(&old), hlc)?;

            if choice != ConflictChoice::KeepBoth {
                return Ok(None);
            }
            let dev = other_device.unwrap_or(ctx.device);
            let dev_name = names
                .get(&dev)
                .cloned()
                .unwrap_or_else(|| dev.to_hex()[..8].to_string());
            let base = if other.title.value.trim().is_empty() {
                rec.title.value.clone()
            } else {
                other.title.value.clone()
            };
            let hlc2 = ctx.tick();
            let id = RecordId::new();
            let mut copy = FavoriteRecord::new(
                id,
                other.kind,
                ctx.device,
                hlc2,
                format!("{base} ({dev_name} version)"),
                other.body.value.clone(),
                other.asset.value.clone(),
                other.collection.value,
            );
            copy.notes.value = other.notes.value.clone();
            let first = copy.title.dot;
            // The kept copy is shared exactly like the original.
            copy.visibility = rec
                .visibility
                .as_ref()
                .map(|v| Field::new(v.value, first, hlc2));
            for t in other.tags.tags() {
                copy.tags.add(&t, first);
            }
            if let Some(d) = rec.deleted.value {
                // Resolving inside Recently Deleted keeps the copy there too.
                copy.deleted = Field::new(Some(d), first, hlc2);
            }
            ctx.store_favorite(&copy, Some(Vec::new()), None, hlc2)?;
            Ok(Some(id))
        })
    }
}

fn apply_side(
    rec: &mut FavoriteRecord,
    field: ConflictField,
    v: &ConflictValue,
    dot: lp_model::Dot,
    hlc: Hlc,
) {
    match (field, v) {
        (ConflictField::Title, ConflictValue::Text(t)) => {
            rec.title = Field::new(t.clone().unwrap_or_default(), dot, hlc);
        }
        (ConflictField::Body, ConflictValue::Text(t)) => rec.body = Field::new(t.clone(), dot, hlc),
        (ConflictField::Asset, ConflictValue::Asset(a)) => {
            rec.asset = Field::new(a.clone(), dot, hlc)
        }
        // Mismatched value type: keep the current value but restamp so the vv covers it.
        (ConflictField::Title, _) => rec.title.dot = dot,
        (ConflictField::Body, _) => rec.body.dot = dot,
        (ConflictField::Asset, _) => rec.asset.dot = dot,
    }
}

impl SyncStore for Store {
    fn local_device(&self) -> DeviceId {
        self.device
    }

    fn current_seq(&self) -> Result<u64> {
        self.read(|c| {
            c.query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'change_log'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .db()
            .map(|o| o.unwrap_or(0) as u64)
        })
    }

    fn changes_since(&self, after_seq: u64, limit: usize) -> Result<ChangeBatch> {
        let limit = limit.max(1);
        let conn = lock(&self.reader);
        // One read transaction so records and `current_seq` are consistent.
        let tx = conn.unchecked_transaction().db()?;
        let current: u64 = tx
            .query_row(
                "SELECT seq FROM sqlite_sequence WHERE name = 'change_log'",
                [],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .db()?
            .unwrap_or(0) as u64;
        let mut st = tx
            .prepare_cached(
                "SELECT 'f', rec, last_change_seq FROM favorite WHERE last_change_seq > ?1
                 UNION ALL
                 SELECT 'c', rec, last_change_seq FROM collection WHERE last_change_seq > ?1
                 ORDER BY 3 LIMIT ?2",
            )
            .db()?;
        let rows = st
            .query_map(params![after_seq as i64, (limit + 1) as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })
            .db()?;
        let mut records = Vec::new();
        let mut last_seq = after_seq;
        let mut more = false;
        for row in rows {
            let (k, blob, seq) = row.db()?;
            if records.len() == limit {
                more = true;
                break;
            }
            let rec = if k == "f" {
                SyncRecord::Favorite(from_cbor(&blob)?)
            } else {
                SyncRecord::Collection(from_cbor(&blob)?)
            };
            records.push(rec);
            last_seq = seq as u64;
        }
        drop(st);
        if !more {
            last_seq = last_seq.max(current);
        }
        tx.finish().db()?;
        Ok(ChangeBatch {
            records,
            last_seq,
            more,
        })
    }

    fn get(&self, kind: RecordKind, id: &RecordId) -> Result<Option<SyncRecord>> {
        self.read(|c| {
            Ok(match kind {
                RecordKind::Favorite => rows::load_favorite(c, id)?.map(SyncRecord::Favorite),
                RecordKind::Collection => rows::load_collection(c, id)?.map(SyncRecord::Collection),
            })
        })
    }

    /// Merge into one record under the writer lock (one immediate transaction), so a local
    /// edit can never land between reading the record and storing the merge. Storing a record
    /// identical to the stored one (and its conflicts) is a no-op without a change-log entry,
    /// so records do not bounce between peers. `ItemArrived` is left to the sync engine.
    fn merge_put(&self, kind: RecordKind, id: &RecordId, merge: &mut MergeFn<'_>) -> Result<bool> {
        self.write(|ctx| {
            let local = match kind {
                RecordKind::Favorite => rows::load_favorite(&ctx.tx, id)?.map(SyncRecord::Favorite),
                RecordKind::Collection => {
                    rows::load_collection(&ctx.tx, id)?.map(SyncRecord::Collection)
                }
            };
            let stored = match kind {
                RecordKind::Favorite => load_conflicts(&ctx.tx, id)?,
                RecordKind::Collection => Vec::new(),
            };
            let collected = local.is_none()
                && ctx
                    .tx
                    .query_row("SELECT 1 FROM collected WHERE id = ?1", [&id.0[..]], |_| {
                        Ok(())
                    })
                    .optional()
                    .db()?
                    .is_some();
            let base = MergeBase {
                local: local.as_ref(),
                conflicts: &stored,
                collected,
            };
            let Some((record, conflicts)) = merge(&base)? else {
                return Ok(false);
            };
            if record.id() != *id || record.kind() != kind {
                return Err(CoreError::Invalid("merge returned another record".into()));
            }
            if local.as_ref() == Some(&record) && stored == conflicts {
                return Ok(false);
            }
            match record {
                SyncRecord::Favorite(rec) => {
                    let old = match local {
                        Some(SyncRecord::Favorite(f)) => Some(f),
                        _ => None,
                    };
                    let h = rows::favorite_updated(&rec);
                    ctx.observe(h);
                    ctx.store_favorite(&rec, Some(conflicts), old.as_ref(), h)?;
                }
                SyncRecord::Collection(rec) => {
                    let h = rows::collection_updated(&rec);
                    ctx.observe(h);
                    ctx.store_collection(&rec, h)?;
                }
            }
            Ok(true)
        })
    }

    fn was_collected(&self, id: &RecordId) -> Result<bool> {
        self.read(|c| {
            c.query_row(
                "SELECT 1 FROM collected WHERE id = ?1 AND NOT EXISTS(SELECT 1 FROM favorite WHERE id = ?1)",
                [&id.0[..]],
                |_| Ok(()),
            )
            .optional()
            .db()
            .map(|o| o.is_some())
        })
    }

    fn favorites_with_asset(
        &self,
        hash: &lp_model::AssetHash,
    ) -> Result<Option<Vec<FavoriteRecord>>> {
        self.read(|c| {
            let mut st = c
                .prepare(
                    "SELECT rec FROM favorite WHERE asset_hash = ?1 OR thumb_hash = ?1
                     UNION ALL
                     SELECT f.rec FROM favorite f JOIN conflict_ref r ON r.favorite_id = f.id
                     WHERE r.hash = ?1",
                )
                .db()?;
            let rows = st
                .query_map([&hash.0[..]], |r| r.get::<_, Vec<u8>>(0))
                .db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(from_cbor(&r.db()?)?);
            }
            Ok(Some(out))
        })
    }

    fn record_index(&self) -> Result<Vec<(RecordKind, RecordId, VersionVector)>> {
        self.read(|c| {
            let mut out = Vec::new();
            for (kind, sql) in [
                (RecordKind::Favorite, "SELECT id, vv FROM favorite"),
                (RecordKind::Collection, "SELECT id, vv FROM collection"),
            ] {
                let mut st = c.prepare(sql).db()?;
                let rows = st
                    .query_map([], |r| {
                        Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?))
                    })
                    .db()?;
                for row in rows {
                    let (id, vv) = row.db()?;
                    out.push((kind, id16(&id)?, decode_vv(&vv)?));
                }
            }
            Ok(out)
        })
    }

    fn peer_cursor(&self, peer: &DeviceId) -> Result<PeerCursor> {
        self.read(|c| {
            c.query_row(
                "SELECT sent_acked_seq, last_seen, needs_full FROM peer_cursor WHERE peer_id = ?1",
                [&peer.0[..]],
                |r| {
                    Ok(PeerCursor {
                        sent_acked_seq: r.get::<_, i64>(0)? as u64,
                        last_seen: Hlc(r.get::<_, i64>(1)? as u64),
                        needs_full_reconcile: r.get::<_, i64>(2)? != 0,
                    })
                },
            )
            .optional()
            .db()
            .map(|o| o.unwrap_or_default())
        })
    }

    fn set_peer_cursor(&self, peer: &DeviceId, cursor: &PeerCursor) -> Result<()> {
        {
            let conn = lock(&self.db);
            conn.execute(
                "INSERT INTO peer_cursor(peer_id, sent_acked_seq, last_seen, needs_full) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(peer_id) DO UPDATE SET sent_acked_seq = excluded.sent_acked_seq,
                   last_seen = excluded.last_seen, needs_full = excluded.needs_full",
                params![
                    &peer.0[..],
                    cursor.sent_acked_seq as i64,
                    cursor.last_seen.0 as i64,
                    cursor.needs_full_reconcile as i64
                ],
            )
            .db()?;
        }
        self.emit(CoreEvent::DeliveryChanged { peer: *peer });
        Ok(())
    }

    fn observe_hlc(&self, hlc: Hlc) {
        let conn = lock(&self.db);
        let last = {
            let mut c = lock(&self.clock);
            c.observe(hlc);
            c.last()
        };
        let _ = conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('hlc', ?1)",
            [last.0 as i64],
        );
    }

    fn now_hlc(&self) -> Hlc {
        let conn = lock(&self.db);
        let h = lock(&self.clock).now();
        let _ = conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('hlc', ?1)",
            [h.0 as i64],
        );
        h
    }

    fn membership_log(&self) -> Result<Vec<MemberEntry>> {
        self.read(|c| {
            let mut st = c
                .prepare("SELECT entry FROM member_log ORDER BY pos")
                .db()?;
            let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(from_cbor(&r.db()?)?);
            }
            Ok(out)
        })
    }

    fn append_members(&self, entries: &[MemberEntry]) -> Result<()> {
        self.append_log("member_log", entries)
    }
}

impl Store {
    fn append_log(&self, table: &str, entries: &[MemberEntry]) -> Result<()> {
        let added = {
            let mut conn = lock(&self.db);
            let tx = conn.transaction().db()?;
            let mut added = 0;
            for e in entries {
                added += tx
                    .execute(
                        &format!("INSERT OR IGNORE INTO {table}(id, entry) VALUES (?1, ?2)"),
                        params![&e.id.0[..], to_cbor(e)?],
                    )
                    .db()?;
            }
            if let Some(max) = entries.iter().map(|e| e.hlc).max() {
                let mut c = lock(&self.clock);
                c.observe(max);
                tx.execute(
                    "INSERT OR REPLACE INTO meta(key, value) VALUES ('hlc', ?1)",
                    [c.last().0 as i64],
                )
                .db()?;
            }
            tx.commit().db()?;
            added
        };
        if added > 0 {
            self.emit(CoreEvent::MembersChanged);
        }
        Ok(())
    }
}
