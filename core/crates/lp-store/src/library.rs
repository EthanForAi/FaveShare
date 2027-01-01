//! Favorites and collections: local edits.

use crate::assets::LocalState;
use crate::rows::{self, load_conflicts};
use crate::util::{derive_title, DbExt};
use crate::{Store, WriteCtx};
use lp_model::{
    AssetHash, CollectionRecord, ConflictCopy, ConflictField, CoreError, DeviceId, FavoriteKind,
    FavoriteRecord, Field, Hlc, RecordId, Result, VersionVector, Visibility, TRASH_RETENTION_MS,
};
use rusqlite::{params, OptionalExtension, Row};
use std::path::PathBuf;

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// One row of a favorites list. Display strings are built by the apps.
#[derive(Clone, Debug, PartialEq)]
pub struct FavoriteSummary {
    pub id: RecordId,
    pub kind: FavoriteKind,
    pub title: String,
    /// First 200 characters of the body (textual kinds).
    pub excerpt: Option<String>,
    pub filename: Option<String>,
    pub mime: Option<String>,
    /// Extra display info such as "2:14" or "2400×1200".
    pub info: Option<String>,
    pub collection: Option<RecordId>,
    pub pinned: bool,
    pub byte_size: Option<u64>,
    pub asset: Option<AssetHash>,
    pub thumb: Option<AssetHash>,
    /// Local path of the thumbnail if it is on this device.
    pub thumb_path: Option<PathBuf>,
    pub local_state: LocalState,
    pub has_conflict: bool,
    /// Change-log sequence of the latest change; compare with peer cursors for delivery status.
    pub last_change_seq: u64,
    pub origin_device: DeviceId,
    pub created: Hlc,
    pub updated: Hlc,
}

/// Everything the detail pane shows.
#[derive(Clone, Debug, PartialEq)]
pub struct FavoriteDetail {
    pub summary: FavoriteSummary,
    pub body: Option<String>,
    pub notes: String,
    pub tags: Vec<String>,
    /// Local file when `summary.local_state == Local`.
    pub file_path: Option<PathBuf>,
    pub keep_offline: bool,
    /// `Some` while in Recently Deleted.
    pub deleted_at: Option<Hlc>,
    pub purged: bool,
    pub conflicts: Vec<ConflictCopy>,
    pub vv: VersionVector,
    /// Shared with the whole team.
    pub team: bool,
}

/// A text, link or code favorite to create.
#[derive(Clone, Debug)]
pub struct NewText {
    pub kind: FavoriteKind,
    pub title: Option<String>,
    pub body: String,
    pub collection: Option<RecordId>,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TrashItem {
    pub id: RecordId,
    pub kind: FavoriteKind,
    pub title: String,
    pub deleted_at: Hlc,
    /// Whole days until automatic purge (0 = purged at the next maintenance run).
    pub days_left: u32,
    pub byte_size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CollectionInfo {
    pub id: RecordId,
    pub name: String,
    pub parent: Option<RecordId>,
    pub color: u8,
    /// Live favorites directly in this collection.
    pub count: u64,
    /// Shared with the whole team (otherwise only this person's devices have it).
    pub team: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LibraryCounts {
    pub all: u64,
    pub unsorted: u64,
    pub trash: u64,
}

pub(crate) const SUMMARY_COLS: &str = "f.id, f.kind, f.title, f.excerpt, f.filename, f.mime, f.info, f.collection_id, \
     f.pinned, f.byte_size, f.asset_hash, f.thumb_hash, f.has_conflict, f.last_change_seq, f.origin_device, \
     f.created_hlc, f.updated_hlc";

fn blob16(b: Option<Vec<u8>>) -> Option<[u8; 16]> {
    b.and_then(|v| v.as_slice().try_into().ok())
}
fn blob32(b: Option<Vec<u8>>) -> Option<[u8; 32]> {
    b.and_then(|v| v.as_slice().try_into().ok())
}

/// Clean a user-supplied tag list: trimmed, non-empty, unique, in order.
pub(crate) fn clean_tags(tags: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim().trim_start_matches('#').trim();
        if !t.is_empty() && !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    }
    out
}

impl Store {
    pub(crate) fn summary_from_row(&self, r: &Row<'_>) -> rusqlite::Result<FavoriteSummary> {
        let kind_s: String = r.get(1)?;
        let kind = FavoriteKind::parse(&kind_s).unwrap_or(FavoriteKind::File);
        let asset = blob32(r.get(10)?).map(AssetHash);
        let thumb = blob32(r.get(11)?).map(AssetHash);
        let byte_size: Option<i64> = r.get(9)?;
        let local_state = match asset {
            None => LocalState::None,
            Some(h) => self.asset_local_state(&h),
        };
        let thumb_path = thumb.map(|t| self.paths.asset(&t)).filter(|p| p.is_file());
        Ok(FavoriteSummary {
            id: RecordId(blob16(r.get(0)?).unwrap_or_default()),
            kind,
            title: r.get(2)?,
            excerpt: r.get(3)?,
            filename: r.get(4)?,
            mime: r.get(5)?,
            info: r.get(6)?,
            collection: blob16(r.get(7)?).map(RecordId),
            pinned: r.get::<_, i64>(8)? != 0,
            byte_size: byte_size.map(|b| b as u64),
            asset,
            thumb,
            thumb_path,
            local_state,
            has_conflict: r.get::<_, i64>(12)? != 0,
            last_change_seq: r.get::<_, i64>(13)? as u64,
            origin_device: DeviceId(blob16(r.get(14)?).unwrap_or_default()),
            created: Hlc(r.get::<_, i64>(15)? as u64),
            updated: Hlc(r.get::<_, i64>(16)? as u64),
        })
    }

    /// The stored record of a favorite (any state, including tombstones).
    pub fn favorite_record(&self, id: &RecordId) -> Result<Option<FavoriteRecord>> {
        self.read(|c| rows::load_favorite(c, id))
    }

    /// Detail view of a favorite (also works for items in Recently Deleted).
    pub fn favorite(&self, id: &RecordId) -> Result<FavoriteDetail> {
        self.read(|c| {
            let sql = format!("SELECT {SUMMARY_COLS} FROM favorite f WHERE f.id = ?1");
            let summary = c
                .query_row(&sql, [&id.0[..]], |r| self.summary_from_row(r))
                .optional()
                .db()?
                .ok_or_else(|| CoreError::NotFound(format!("favorite {id}")))?;
            let rec = rows::load_favorite(c, id)?
                .filter(|r| !r.hidden)
                .ok_or_else(|| CoreError::NotFound(format!("favorite {id}")))?;
            let keep_offline: bool = c
                .query_row(
                    "SELECT keep_offline FROM favorite_local WHERE favorite_id = ?1",
                    [&id.0[..]],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .db()?
                .unwrap_or(0)
                != 0;
            let file_path = match (&summary.local_state, summary.asset) {
                (LocalState::Local, Some(h)) => Some(self.paths.asset(&h)),
                _ => None,
            };
            Ok(FavoriteDetail {
                body: rec.body.value.clone(),
                notes: rec.notes.value.clone(),
                tags: rec.tags.tags(),
                file_path,
                keep_offline,
                deleted_at: rec.deleted.value,
                purged: rec.purged,
                conflicts: load_conflicts(c, id)?,
                vv: rec.vv.clone(),
                team: rows::is_team(&rec.visibility),
                summary,
            })
        })
    }

    /// Change-log sequence of a favorite's latest change (for per-peer delivery status).
    pub fn last_change_seq(&self, id: &RecordId) -> Result<Option<u64>> {
        self.read(|c| {
            c.query_row(
                "SELECT last_change_seq FROM favorite WHERE id = ?1",
                [&id.0[..]],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .db()
            .map(|o| o.map(|s| s as u64))
        })
    }

    /// Number of records (favorites and collections) whose latest change is after `seq`.
    pub fn count_changes_after(&self, seq: u64) -> Result<u64> {
        self.read(|c| {
            c.query_row(
                "SELECT (SELECT COUNT(*) FROM favorite WHERE last_change_seq > ?1)
                      + (SELECT COUNT(*) FROM collection WHERE last_change_seq > ?1)",
                [seq as i64],
                |r| r.get::<_, i64>(0),
            )
            .db()
            .map(|n| n as u64)
        })
    }

    fn check_collection(ctx: &WriteCtx<'_>, collection: Option<RecordId>) -> Result<()> {
        if let Some(cid) = collection {
            let c = ctx.collection(&cid)?;
            if c.deleted.value.is_some() || c.hidden {
                return Err(CoreError::NotFound(format!("collection {cid}")));
            }
        }
        Ok(())
    }

    /// Whether a collection is shared with the team (`None` = Unsorted, never shared).
    fn collection_is_team(ctx: &WriteCtx<'_>, collection: Option<RecordId>) -> Result<bool> {
        Ok(match collection {
            Some(cid) => rows::is_team(&ctx.collection(&cid)?.visibility),
            None => false,
        })
    }

    /// The visibility a favorite gets when it lands in `collection` (teams): a Team
    /// collection shares it; Unsorted or a private collection makes a shared favorite private
    /// to `me` (the person moving it). `None`: leave it as it is.
    fn visibility_in(
        ctx: &WriteCtx<'_>,
        collection: Option<RecordId>,
        current: &Option<Field<Visibility>>,
        me: DeviceId,
    ) -> Result<Option<Visibility>> {
        let target = Self::collection_is_team(ctx, collection)?;
        Ok(match (target, rows::is_team(current)) {
            (true, false) => Some(Visibility::Team),
            (false, true) => Some(Visibility::Private(me)),
            _ => None,
        })
    }

    /// A collection and every live collection below it.
    fn subtree(ctx: &WriteCtx<'_>, id: &RecordId) -> Result<Vec<RecordId>> {
        let mut subtree = vec![*id];
        let mut i = 0;
        while i < subtree.len() {
            let parent = subtree[i];
            let mut st = ctx
                .tx
                .prepare("SELECT id FROM collection WHERE parent_id = ?1 AND deleted = 0")
                .db()?;
            let kids: Vec<Vec<u8>> = st
                .query_map([&parent.0[..]], |r| r.get(0))
                .db()?
                .collect::<rusqlite::Result<_>>()
                .db()?;
            drop(st);
            for k in kids {
                if let Some(a) = blob16(Some(k)) {
                    if !subtree.contains(&RecordId(a)) {
                        subtree.push(RecordId(a));
                    }
                }
            }
            i += 1;
        }
        Ok(subtree)
    }

    /// Create a text, link or code favorite. Returns its id.
    pub fn create_text(
        &self,
        kind: FavoriteKind,
        title: Option<&str>,
        body: &str,
        collection: Option<RecordId>,
    ) -> Result<RecordId> {
        let ids = self.create_texts(&[NewText {
            kind,
            title: title.map(str::to_string),
            body: body.to_string(),
            collection,
            tags: Vec::new(),
        }])?;
        Ok(ids[0])
    }

    /// Create many textual favorites in one transaction (imports, test-library generation).
    pub fn create_texts(&self, items: &[NewText]) -> Result<Vec<RecordId>> {
        for it in items {
            if !it.kind.is_textual() {
                return Err(CoreError::Invalid("not a textual kind".into()));
            }
            if it.body.trim().is_empty() {
                return Err(CoreError::Invalid("empty favorite".into()));
            }
        }
        self.write(|ctx| {
            let mut ids = Vec::with_capacity(items.len());
            for it in items {
                Self::check_collection(ctx, it.collection)?;
                let hlc = ctx.tick();
                let title = match it.title.as_deref().map(str::trim) {
                    Some(t) if !t.is_empty() => t.to_string(),
                    _ => derive_title(&it.body),
                };
                let id = RecordId::new();
                let mut rec = FavoriteRecord::new(
                    id,
                    it.kind,
                    ctx.device,
                    hlc,
                    title,
                    Some(it.body.clone()),
                    None,
                    it.collection,
                );
                let first = rec.title.dot;
                for t in clean_tags(&it.tags) {
                    rec.tags.add(&t, first);
                }
                if Self::collection_is_team(ctx, it.collection)? {
                    rec.visibility = Some(Field::new(Visibility::Team, first, hlc));
                }
                ctx.store_favorite(&rec, Some(Vec::new()), None, hlc)?;
                ids.push(id);
            }
            Ok(ids)
        })
    }

    /// Apply a local edit to one favorite: new HLC, new dot, `f` stamps the changed fields.
    /// `f` returns `false` if nothing changed (then nothing is written).
    pub(crate) fn edit_in<F>(ctx: &mut WriteCtx<'_>, id: &RecordId, f: F) -> Result<bool>
    where
        F: FnOnce(&mut FavoriteRecord, lp_model::Dot, Hlc) -> Result<bool>,
    {
        let old = ctx.favorite(id)?;
        if old.hidden {
            // A withdrawn copy of another person's private favorite: not ours to edit.
            return Err(CoreError::NotFound(format!("favorite {id}")));
        }
        let mut rec = old.clone();
        let hlc = ctx.tick();
        let (dot, hlc) = rec.begin_edit(ctx.device, hlc);
        if !f(&mut rec, dot, hlc)? {
            return Ok(false);
        }
        // Same canonical form as merges: drop siblings a new write superseded, clear purged content.
        lp_sync::merge::normalize_favorite(&mut rec);
        ctx.store_favorite(&rec, None, Some(&old), hlc)?;
        Ok(true)
    }

    /// Edit title, body (textual kinds) and/or notes. `None` leaves a field unchanged.
    pub fn update(
        &self,
        id: &RecordId,
        title: Option<&str>,
        body: Option<&str>,
        notes: Option<&str>,
    ) -> Result<()> {
        self.update_with(id, title, body, notes, None)
    }

    /// [`Store::update`] for an edit that took a while: `seen_title` and `seen_body` are the
    /// versions shown when it started. Whatever another device wrote since is kept as a conflict
    /// next to the new text instead of being replaced.
    pub fn save_edit(
        &self,
        id: &RecordId,
        title: Option<&str>,
        body: Option<&str>,
        notes: Option<&str>,
        seen_title: &[String],
        seen_body: &[String],
    ) -> Result<()> {
        self.update_with(id, title, body, notes, Some((seen_title, seen_body)))
    }

    fn update_with(
        &self,
        id: &RecordId,
        title: Option<&str>,
        body: Option<&str>,
        notes: Option<&str>,
        seen: Option<(&[String], &[String])>,
    ) -> Result<()> {
        self.write(|ctx| {
            let shown_title = match seen {
                Some(_) => Some(ctx.shown(&ctx.favorite(id)?)?.title),
                None => None,
            };
            Self::edit_in(ctx, id, |rec, dot, hlc| {
                let old = rec.clone();
                if rec.purged {
                    return Err(CoreError::NotFound(format!("favorite {id}")));
                }
                let mut changed = false;
                if let Some(t) = title {
                    if rec.title.value != t {
                        rec.title = lp_model::Field::new(t.to_string(), dot, hlc);
                        changed = true;
                    }
                }
                if let Some(b) = body {
                    if !rec.kind.is_textual() {
                        return Err(CoreError::Invalid("files have no editable body".into()));
                    }
                    if b.trim().is_empty() {
                        return Err(CoreError::Invalid("empty favorite".into()));
                    }
                    if rec.body.value.as_deref() != Some(b) {
                        rec.body = lp_model::Field::new(Some(b.to_string()), dot, hlc);
                        changed = true;
                    }
                }
                if let Some(n) = notes {
                    if rec.notes.value != n {
                        rec.notes = lp_model::Field::new(n.to_string(), dot, hlc);
                        changed = true;
                    }
                }
                if let Some((title, body)) = seen {
                    let mut title = title.to_vec();
                    // A received picture can be shown under a better name than its record has.
                    if shown_title.is_some_and(|t| title.contains(&t)) {
                        title.push(old.title.value.clone());
                    }
                    lp_sync::merge::keep_unseen(&old, rec, ConflictField::Title, &title);
                    lp_sync::merge::keep_unseen(&old, rec, ConflictField::Body, body);
                }
                Ok(changed)
            })
            .map(|_| ())
        })
    }

    /// Replace the tag list (add-wins set: adds get the edit's dot, removals cover seen adds).
    pub fn set_tags(&self, id: &RecordId, tags: &[String]) -> Result<()> {
        let wanted = clean_tags(tags);
        self.write(|ctx| {
            Self::edit_in(ctx, id, |rec, dot, _| {
                let current = rec.tags.tags();
                let mut changed = false;
                for t in &wanted {
                    if !current.contains(t) {
                        rec.tags.add(t, dot);
                        changed = true;
                    }
                }
                for t in &current {
                    if !wanted.contains(t) {
                        rec.tags.remove(t);
                        changed = true;
                    }
                }
                Ok(changed)
            })
            .map(|_| ())
        })
    }

    /// Move favorites to a collection (`None` = Unsorted). Into a Team collection shares
    /// them with the team; out of one into Unsorted or a private collection makes them
    /// private to this device's person.
    pub fn move_to(&self, ids: &[RecordId], collection: Option<RecordId>) -> Result<()> {
        let me = self.my_person()?;
        self.write(|ctx| {
            Self::check_collection(ctx, collection)?;
            for id in ids {
                let current = ctx.favorite(id)?.visibility;
                let vis = Self::visibility_in(ctx, collection, &current, me)?;
                Self::edit_in(ctx, id, |rec, dot, hlc| {
                    if (rec.collection.value == collection && vis.is_none()) || rec.purged {
                        return Ok(false);
                    }
                    rec.collection = lp_model::Field::new(collection, dot, hlc);
                    if let Some(v) = vis {
                        rec.visibility = Some(Field::new(v, dot, hlc));
                    }
                    Ok(true)
                })?;
            }
            Ok(())
        })
    }

    /// Pin or unpin (pins sync to every device).
    pub fn set_pinned(&self, id: &RecordId, pinned: bool) -> Result<()> {
        self.write(|ctx| {
            Self::edit_in(ctx, id, |rec, dot, hlc| {
                if rec.pinned.value == pinned || rec.purged {
                    return Ok(false);
                }
                rec.pinned = lp_model::Field::new(pinned, dot, hlc);
                Ok(true)
            })
            .map(|_| ())
        })
    }

    /// Move favorites to Recently Deleted (on every group device once synced).
    pub fn delete(&self, ids: &[RecordId]) -> Result<()> {
        self.write(|ctx| {
            for id in ids {
                Self::edit_in(ctx, id, |rec, dot, hlc| {
                    if !rec.is_live() {
                        return Ok(false);
                    }
                    rec.deleted = lp_model::Field::new(Some(hlc), dot, hlc);
                    Ok(true)
                })?;
            }
            Ok(())
        })
    }

    /// Bring favorites back from Recently Deleted. A favorite whose collection is gone
    /// returns to Unsorted.
    pub fn restore(&self, ids: &[RecordId]) -> Result<()> {
        self.write(|ctx| {
            for id in ids {
                let coll_gone = match ctx.favorite(id)?.collection.value {
                    Some(c) => ctx
                        .collection(&c)
                        .map(|c| c.deleted.value.is_some())
                        .unwrap_or(true),
                    None => false,
                };
                Self::edit_in(ctx, id, |rec, dot, hlc| {
                    if !rec.in_trash() {
                        return Ok(false);
                    }
                    rec.deleted = lp_model::Field::new(None, dot, hlc);
                    if coll_gone {
                        rec.collection = lp_model::Field::new(None, dot, hlc);
                    }
                    Ok(true)
                })?;
            }
            Ok(())
        })
    }

    fn purge_in(ctx: &mut WriteCtx<'_>, id: &RecordId) -> Result<bool> {
        let changed = Self::edit_in(ctx, id, |rec, dot, hlc| {
            if !rec.in_trash() {
                return Ok(false);
            }
            rec.title = lp_model::Field::new(String::new(), dot, hlc);
            rec.body = lp_model::Field::new(None, dot, hlc);
            rec.asset = lp_model::Field::new(None, dot, hlc);
            rec.notes = lp_model::Field::new(String::new(), dot, hlc);
            rec.collection = lp_model::Field::new(None, dot, hlc);
            rec.pinned = lp_model::Field::new(false, dot, hlc);
            // Canonical tombstone, identical to the one merges produce.
            lp_sync::merge::purge_favorite(rec);
            Ok(true)
        })?;
        if changed {
            ctx.tx
                .execute(
                    "DELETE FROM favorite_local WHERE favorite_id = ?1",
                    [&id.0[..]],
                )
                .db()?;
        }
        Ok(changed)
    }

    /// Permanently delete favorites that are in Recently Deleted. Each becomes a tombstone
    /// (content cleared; id and version vector kept) and its files are released.
    pub fn purge(&self, ids: &[RecordId]) -> Result<()> {
        self.write(|ctx| {
            for id in ids {
                Self::purge_in(ctx, id)?;
            }
            Ok(())
        })
    }

    /// Purge trash items deleted more than `TRASH_RETENTION_MS` before `now_ms`. Returns the count.
    pub fn purge_expired(&self, now_ms: u64) -> Result<usize> {
        let cutoff = Hlc::new(now_ms.saturating_sub(TRASH_RETENTION_MS), u16::MAX);
        self.write(|ctx| {
            let ids: Vec<Vec<u8>> = {
                let mut st = ctx
                    .tx
                    .prepare("SELECT id FROM favorite WHERE deleted_hlc IS NOT NULL AND purged = 0 AND deleted_hlc <= ?1")
                    .db()?;
                let rows = st.query_map([cutoff.0 as i64], |r| r.get(0)).db()?;
                rows.collect::<rusqlite::Result<_>>().db()?
            };
            let mut n = 0;
            for b in ids {
                if let Some(arr) = blob16(Some(b)) {
                    if Self::purge_in(ctx, &RecordId(arr))? {
                        n += 1;
                    }
                }
            }
            Ok(n)
        })
    }

    /// Physically remove purged tombstones (once every current member has acknowledged them;
    /// that decision belongs to the sync engine). Live or trashed favorites are never touched.
    /// Returns the number removed.
    pub fn drop_tombstones(&self, ids: &[RecordId]) -> Result<usize> {
        self.write(|ctx| {
            let mut n = 0;
            for id in ids {
                let rid: Option<i64> = ctx
                    .tx
                    .query_row(
                        "SELECT rid FROM favorite WHERE id = ?1 AND purged = 1 AND hidden = 0",
                        [&id.0[..]],
                        |r| r.get(0),
                    )
                    .optional()
                    .db()?;
                let Some(rid) = rid else { continue };
                // Remember the id so a member that was away cannot bring it back (TC16/TC43).
                ctx.tx
                    .execute(
                        "INSERT OR IGNORE INTO collected(id) VALUES (?1)",
                        [&id.0[..]],
                    )
                    .db()?;
                ctx.tx
                    .execute("DELETE FROM favorite WHERE rid = ?1", [rid])
                    .db()?;
                ctx.tx
                    .execute("DELETE FROM fav_short WHERE rid = ?1", [rid])
                    .db()?;
                ctx.tx
                    .execute("DELETE FROM favorite_fts WHERE rowid = ?1", [rid])
                    .db()?;
                ctx.tx
                    .execute("DELETE FROM conflict WHERE favorite_id = ?1", [&id.0[..]])
                    .db()?;
                ctx.tx
                    .execute(
                        "DELETE FROM conflict_ref WHERE favorite_id = ?1",
                        [&id.0[..]],
                    )
                    .db()?;
                ctx.tx
                    .execute(
                        "DELETE FROM favorite_local WHERE favorite_id = ?1",
                        [&id.0[..]],
                    )
                    .db()?;
                n += 1;
            }
            Ok(n)
        })
    }

    /// Purged tombstones whose latest change is at or below `max_seq` (candidates for
    /// [`Store::drop_tombstones`] once every current member acknowledged `max_seq`).
    pub fn collectable_tombstones(&self, max_seq: u64) -> Result<Vec<RecordId>> {
        self.read(|c| {
            let mut st = c
                .prepare("SELECT id FROM favorite WHERE purged = 1 AND hidden = 0 AND last_change_seq <= ?1")
                .db()?;
            let rows = st
                .query_map([max_seq as i64], |r| r.get::<_, Vec<u8>>(0))
                .db()?;
            let mut out = Vec::new();
            for r in rows {
                if let Some(a) = blob16(Some(r.db()?)) {
                    out.push(RecordId(a));
                }
            }
            Ok(out)
        })
    }

    /// Recently Deleted, newest deletion first.
    pub fn trash(&self, now_ms: u64) -> Result<Vec<TrashItem>> {
        self.read(|c| {
            let mut st = c
                .prepare(
                    "SELECT id, kind, title, deleted_hlc, byte_size FROM favorite
                     WHERE deleted_hlc IS NOT NULL AND purged = 0 ORDER BY deleted_hlc DESC",
                )
                .db()?;
            let rows = st
                .query_map([], |r| {
                    let deleted = Hlc(r.get::<_, i64>(3)? as u64);
                    let purge_at = deleted.millis().saturating_add(TRASH_RETENTION_MS);
                    let left_ms = purge_at.saturating_sub(now_ms);
                    Ok(TrashItem {
                        id: RecordId(blob16(r.get(0)?).unwrap_or_default()),
                        kind: FavoriteKind::parse(&r.get::<_, String>(1)?)
                            .unwrap_or(FavoriteKind::File),
                        title: r.get(2)?,
                        deleted_at: deleted,
                        days_left: left_ms.div_ceil(DAY_MS) as u32,
                        byte_size: r.get::<_, Option<i64>>(4)?.map(|b| b as u64),
                    })
                })
                .db()?;
            rows.collect::<rusqlite::Result<Vec<_>>>().db()
        })
    }

    /// Counts for the sidebar.
    pub fn library_counts(&self) -> Result<LibraryCounts> {
        self.read(|c| {
            c.query_row(
                "SELECT
                   (SELECT COUNT(*) FROM favorite WHERE deleted_hlc IS NULL AND purged = 0),
                   (SELECT COUNT(*) FROM favorite WHERE deleted_hlc IS NULL AND purged = 0 AND collection_id IS NULL),
                   (SELECT COUNT(*) FROM favorite WHERE deleted_hlc IS NOT NULL AND purged = 0)",
                [],
                |r| {
                    Ok(LibraryCounts {
                        all: r.get::<_, i64>(0)? as u64,
                        unsorted: r.get::<_, i64>(1)? as u64,
                        trash: r.get::<_, i64>(2)? as u64,
                    })
                },
            )
            .db()
        })
    }

    // ---- Collections ----

    /// Create a collection (optionally nested). Returns its id.
    pub fn create_collection(&self, name: &str, parent: Option<RecordId>) -> Result<RecordId> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CoreError::Invalid("empty collection name".into()));
        }
        self.write(|ctx| {
            Self::check_collection(ctx, parent)?;
            let hlc = ctx.tick();
            let id = RecordId::new();
            let mut rec = CollectionRecord::new(id, ctx.device, hlc, name.to_string(), parent, 0);
            if Self::collection_is_team(ctx, parent)? {
                rec.visibility = Some(Field::new(Visibility::Team, rec.name.dot, hlc));
            }
            ctx.store_collection(&rec, hlc)?;
            Ok(id)
        })
    }

    fn edit_collection<F>(&self, id: &RecordId, f: F) -> Result<()>
    where
        F: FnOnce(&WriteCtx<'_>, &mut CollectionRecord, lp_model::Dot, Hlc) -> Result<bool>,
    {
        self.write(|ctx| {
            let mut rec = ctx.collection(id)?;
            if rec.deleted.value.is_some() || rec.hidden {
                return Err(CoreError::NotFound(format!("collection {id}")));
            }
            let hlc = ctx.tick();
            let (dot, hlc) = rec.begin_edit(ctx.device, hlc);
            if f(ctx, &mut rec, dot, hlc)? {
                ctx.store_collection(&rec, hlc)?;
            }
            Ok(())
        })
    }

    pub fn rename_collection(&self, id: &RecordId, name: &str) -> Result<()> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(CoreError::Invalid("empty collection name".into()));
        }
        self.edit_collection(id, |_, rec, dot, hlc| {
            if rec.name.value == name {
                return Ok(false);
            }
            rec.name = lp_model::Field::new(name, dot, hlc);
            Ok(true)
        })
    }

    /// Set the palette colour index.
    pub fn set_collection_color(&self, id: &RecordId, color: u8) -> Result<()> {
        self.edit_collection(id, |_, rec, dot, hlc| {
            if rec.color.value == color {
                return Ok(false);
            }
            rec.color = lp_model::Field::new(color, dot, hlc);
            Ok(true)
        })
    }

    /// Move a collection under another one (`None` = top level). Refuses cycles. Moving it
    /// into a Team collection shares it (and everything in it) with the team.
    pub fn set_collection_parent(&self, id: &RecordId, parent: Option<RecordId>) -> Result<()> {
        self.set_collection_parent_only(id, parent)?;
        let (parent_team, own_team) = self.write(|ctx| {
            Ok((
                Self::collection_is_team(ctx, parent)?,
                Self::collection_is_team(ctx, Some(*id))?,
            ))
        })?;
        if parent_team && !own_team {
            self.set_collection_team(id, true)?;
        }
        Ok(())
    }

    /// Share a collection, its sub-collections and their favorites (live and in Recently
    /// Deleted) with the whole team, or make them private to this device's person. Making
    /// a collection private withdraws it from teammates' devices, including favorites they
    /// added to it.
    pub fn set_collection_team(&self, id: &RecordId, team: bool) -> Result<()> {
        let me = self.my_person()?;
        let v = if team {
            Visibility::Team
        } else {
            Visibility::Private(me)
        };
        self.write(|ctx| {
            Self::check_collection(ctx, Some(*id))?;
            for cid in Self::subtree(ctx, id)? {
                let mut rec = ctx.collection(&cid)?;
                if rec.deleted.value.is_some() || rec.hidden {
                    continue;
                }
                if rows::is_team(&rec.visibility) != team {
                    let hlc = ctx.tick();
                    let (dot, hlc) = rec.begin_edit(ctx.device, hlc);
                    rec.visibility = Some(Field::new(v, dot, hlc));
                    ctx.store_collection(&rec, hlc)?;
                }
                let favs: Vec<Vec<u8>> = {
                    let mut st = ctx
                        .tx
                        .prepare("SELECT id FROM favorite WHERE collection_id = ?1 AND purged = 0")
                        .db()?;
                    let r = st
                        .query_map([&cid.0[..]], |r| r.get(0))
                        .db()?
                        .collect::<rusqlite::Result<_>>()
                        .db()?;
                    r
                };
                for f in favs {
                    let Some(a) = blob16(Some(f)) else { continue };
                    Self::edit_in(ctx, &RecordId(a), |rec, dot, hlc| {
                        if rows::is_team(&rec.visibility) == team {
                            return Ok(false);
                        }
                        rec.visibility = Some(Field::new(v, dot, hlc));
                        Ok(true)
                    })?;
                }
            }
            Ok(())
        })
    }

    /// After this device moved to a **different** group: everything it holds becomes private
    /// to `me` (its person in the new group), so nothing shared with the old group reaches the
    /// new one, and its own favorites keep reaching its own devices. Withdrawn copies of other
    /// people's records from the old group are dropped. Returns how many records changed.
    pub fn reset_sharing(&self, me: DeviceId) -> Result<usize> {
        let people = self.people()?;
        let mine = Visibility::Private(me);
        self.write(|ctx| {
            let mut n = 0;
            // Withdrawn copies belong to the old group only.
            n += ctx
                .tx
                .execute("DELETE FROM fav_short WHERE rid IN (SELECT rid FROM favorite WHERE hidden = 1)", [])
                .db()?;
            ctx.tx
                .execute("DELETE FROM favorite_fts WHERE rowid IN (SELECT rid FROM favorite WHERE hidden = 1)", [])
                .db()?;
            n += ctx.tx.execute("DELETE FROM favorite WHERE hidden = 1", []).db()?;
            n += ctx.tx.execute("DELETE FROM collection WHERE hidden = 1", []).db()?;

            let favs: Vec<Vec<u8>> = {
                let mut st = ctx
                    .tx
                    .prepare("SELECT rec FROM favorite WHERE purged = 0")
                    .db()?;
                let r = st
                    .query_map([], |r| r.get(0))
                    .db()?
                    .collect::<rusqlite::Result<_>>()
                    .db()?;
                r
            };
            for blob in favs {
                let rec: FavoriteRecord = lp_model::bytes::from_cbor(&blob)?;
                if people.favorite_visibility(&rec) == mine {
                    continue;
                }
                if Self::edit_in(ctx, &rec.id, |r, dot, hlc| {
                    r.visibility = Some(Field::new(mine, dot, hlc));
                    Ok(true)
                })? {
                    n += 1;
                }
            }
            let colls: Vec<Vec<u8>> = {
                let mut st = ctx.tx.prepare("SELECT rec FROM collection").db()?;
                let r = st
                    .query_map([], |r| r.get(0))
                    .db()?
                    .collect::<rusqlite::Result<_>>()
                    .db()?;
                r
            };
            for blob in colls {
                let mut rec: CollectionRecord = lp_model::bytes::from_cbor(&blob)?;
                if people.collection_visibility(&rec) == mine {
                    continue;
                }
                let hlc = ctx.tick();
                let (dot, hlc) = rec.begin_edit(ctx.device, hlc);
                rec.visibility = Some(Field::new(mine, dot, hlc));
                ctx.store_collection(&rec, hlc)?;
                n += 1;
            }
            Ok(n)
        })
    }

    fn set_collection_parent_only(&self, id: &RecordId, parent: Option<RecordId>) -> Result<()> {
        self.edit_collection(id, |ctx, rec, dot, hlc| {
            if rec.parent.value == parent {
                return Ok(false);
            }
            // Walk up from the new parent; reaching `id` would make a cycle.
            let mut cur = parent;
            let mut steps = 0;
            while let Some(p) = cur {
                if p == *id || steps > 10_000 {
                    return Err(CoreError::Invalid(
                        "a collection cannot contain itself".into(),
                    ));
                }
                let pc = ctx.collection(&p)?;
                if pc.deleted.value.is_some() || pc.hidden {
                    return Err(CoreError::NotFound(format!("collection {p}")));
                }
                cur = pc.parent.value;
                steps += 1;
            }
            rec.parent = lp_model::Field::new(parent, dot, hlc);
            Ok(true)
        })
    }

    /// Delete a collection and its sub-collections. `delete_contents`: their favorites go to
    /// Recently Deleted; otherwise they move to Unsorted.
    pub fn delete_collection(&self, id: &RecordId, delete_contents: bool) -> Result<()> {
        self.write(|ctx| {
            if ctx.collection(id)?.hidden {
                // A withdrawn copy of another person's collection: not ours to delete.
                return Err(CoreError::NotFound(format!("collection {id}")));
            }
            let subtree = Self::subtree(ctx, id)?;
            for cid in &subtree {
                let mut rec = ctx.collection(cid)?;
                if rec.deleted.value.is_some() {
                    continue;
                }
                let hlc = ctx.tick();
                let (dot, hlc) = rec.begin_edit(ctx.device, hlc);
                rec.deleted = lp_model::Field::new(Some(hlc), dot, hlc);
                ctx.store_collection(&rec, hlc)?;

                let favs: Vec<Vec<u8>> = {
                    let mut st = ctx
                        .tx
                        .prepare("SELECT id FROM favorite WHERE collection_id = ?1 AND deleted_hlc IS NULL AND purged = 0")
                        .db()?;
                    let r = st.query_map([&cid.0[..]], |r| r.get(0)).db()?.collect::<rusqlite::Result<_>>().db()?;
                    r
                };
                for f in favs {
                    let Some(a) = blob16(Some(f)) else { continue };
                    Self::edit_in(ctx, &RecordId(a), |rec, dot, hlc| {
                        if delete_contents {
                            rec.deleted = lp_model::Field::new(Some(hlc), dot, hlc);
                        } else {
                            rec.collection = lp_model::Field::new(None, dot, hlc);
                        }
                        Ok(true)
                    })?;
                }
            }
            Ok(())
        })
    }

    /// Live collections with their live favorite counts, ordered by name. `parent` is the
    /// repaired tree (`lp_sync::collections::effective_parents`): a parent that is missing or
    /// deleted means top level, and concurrent moves that formed a cycle are undone the same
    /// way on every device (TC36).
    pub fn collections(&self) -> Result<Vec<CollectionInfo>> {
        let records: Vec<CollectionRecord> = self.read(|c| {
            let mut st = c.prepare("SELECT rec FROM collection").db()?;
            let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()?;
            let mut out = Vec::new();
            for r in rows {
                out.push(lp_model::bytes::from_cbor(&r.db()?)?);
            }
            Ok(out)
        })?;
        let parents = lp_sync::collections::effective_parents(&records);
        let mut list = self.read(|c| {
            let mut st = c
                .prepare(
                    "SELECT c.id, c.name, c.parent_id, c.color,
                       (SELECT COUNT(*) FROM favorite f WHERE f.collection_id = c.id AND f.deleted_hlc IS NULL AND f.purged = 0),
                       c.team
                     FROM collection c WHERE c.deleted = 0 ORDER BY c.name COLLATE NOCASE",
                )
                .db()?;
            let rows = st
                .query_map([], |r| {
                    Ok(CollectionInfo {
                        id: RecordId(blob16(r.get(0)?).unwrap_or_default()),
                        name: r.get(1)?,
                        parent: blob16(r.get(2)?).map(RecordId),
                        color: r.get::<_, i64>(3)?.clamp(0, 255) as u8,
                        count: r.get::<_, i64>(4)? as u64,
                        team: r.get::<_, i64>(5)? != 0,
                    })
                })
                .db()?;
            rows.collect::<rusqlite::Result<Vec<_>>>().db()
        })?;
        for info in &mut list {
            if let Some(p) = parents.get(&info.id) {
                info.parent = *p;
            }
        }
        Ok(list)
    }

    /// The stored record of a collection.
    pub fn collection_record(&self, id: &RecordId) -> Result<Option<CollectionRecord>> {
        self.read(|c| rows::load_collection(c, id))
    }

    /// The favorite whose file (`thumbnail == false`) or thumbnail (`thumbnail == true`) has
    /// this hash, preferring live favorites. Used to attribute transfer events to a favorite.
    pub fn favorite_for_hash(&self, hash: &AssetHash) -> Result<Option<(RecordId, bool)>> {
        self.read(|c| {
            c.query_row(
                "SELECT id, asset_hash = ?1 FROM favorite WHERE asset_hash = ?1 OR thumb_hash = ?1
                 ORDER BY (deleted_hlc IS NULL AND purged = 0) DESC, (asset_hash = ?1) DESC LIMIT 1",
                [&hash.0[..]],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(0) != 0)),
            )
            .optional()
            .db()
            .map(|o| o.and_then(|(id, is_file)| blob16(Some(id)).map(|b| (RecordId(b), !is_file))))
        })
    }

    /// Ids of favorites in a given state, for tooling: `(live, trashed, purged)` counts.
    pub fn favorite_state_counts(&self) -> Result<(u64, u64, u64)> {
        self.read(|c| {
            c.query_row(
                "SELECT
                   COALESCE(SUM(deleted_hlc IS NULL AND purged = 0), 0),
                   COALESCE(SUM(deleted_hlc IS NOT NULL AND purged = 0), 0),
                   COALESCE(SUM(purged), 0)
                 FROM favorite",
                params![],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)? as u64,
                    ))
                },
            )
            .db()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn clean_tags_table() {
        // Case: user-typed tag lists (see each label).
        // Expected: trimmed, leading '#' removed, empties dropped, duplicates dropped, input order.
        let rows: Vec<(&str, Vec<String>, Vec<String>)> = vec![
            ("empty list", v(&[]), v(&[])),
            ("plain", v(&["work", "home"]), v(&["work", "home"])),
            (
                "order is kept, not sorted",
                v(&["zeta", "alpha"]),
                v(&["zeta", "alpha"]),
            ),
            (
                "surrounding spaces",
                v(&["  work  ", "\thome\n"]),
                v(&["work", "home"]),
            ),
            ("leading hash", v(&["#work"]), v(&["work"])),
            ("several hashes and spaces", v(&[" ## work "]), v(&["work"])),
            ("hash inside is kept", v(&["c#", "a#b"]), v(&["c#", "a#b"])),
            ("only a hash", v(&["#", " # ", ""]), v(&[])),
            ("whitespace only", v(&["   ", "\t"]), v(&[])),
            ("exact duplicates", v(&["a", "a", "b", "a"]), v(&["a", "b"])),
            (
                "duplicate after cleaning",
                v(&["a", "#a", " a "]),
                v(&["a"]),
            ),
            (
                "case is significant",
                v(&["Work", "work"]),
                v(&["Work", "work"]),
            ),
            ("inner space is kept", v(&["to do"]), v(&["to do"])),
            (
                "Chinese and emoji",
                v(&["#客户", "🔥", "客户"]),
                v(&["客户", "🔥"]),
            ),
        ];
        for (label, input, want) in rows {
            assert_eq!(clean_tags(&input), want, "{label}");
        }
    }

    #[test]
    fn blob_helpers_reject_wrong_lengths() {
        // Case: byte vectors of the right and wrong length, and NULL.
        // Expected: Some(array) only for exactly 16 (blob16) or 32 (blob32) bytes.
        assert_eq!(blob16(Some(vec![7; 16])), Some([7u8; 16]));
        assert_eq!(blob16(Some(vec![7; 15])), None);
        assert_eq!(blob16(Some(vec![7; 17])), None);
        assert_eq!(blob16(Some(Vec::new())), None);
        assert_eq!(blob16(None), None);
        assert_eq!(blob32(Some(vec![9; 32])), Some([9u8; 32]));
        assert_eq!(blob32(Some(vec![9; 16])), None);
        assert_eq!(blob32(None), None);
    }
}
