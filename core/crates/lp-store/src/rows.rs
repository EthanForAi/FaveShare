//! Reading and writing record rows: CBOR blob plus denormalized query columns, search
//! index rows, conflicts and the change log.

use crate::util::{
    kind_for_mime, name_says_nothing, prefix_chars, sha256, sniff_file, with_extension, DbExt,
};
use crate::WriteCtx;
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::{
    AssetHash, CollectionRecord, ConflictCopy, ConflictField, ConflictValue, CoreEvent, DeviceId,
    FavoriteKind, FavoriteRecord, Hlc, RecordId, Result, VersionVector,
};
use rusqlite::{params, Connection, OptionalExtension};

pub(crate) const KIND_FAVORITE: &str = "favorite";
pub(crate) const KIND_COLLECTION: &str = "collection";

pub(crate) fn load_favorite(conn: &Connection, id: &RecordId) -> Result<Option<FavoriteRecord>> {
    let blob: Option<Vec<u8>> = conn
        .prepare_cached("SELECT rec FROM favorite WHERE id = ?1")
        .db()?
        .query_row([&id.0[..]], |r| r.get(0))
        .optional()
        .db()?;
    blob.map(|b| from_cbor(&b)).transpose()
}

pub(crate) fn load_collection(
    conn: &Connection,
    id: &RecordId,
) -> Result<Option<CollectionRecord>> {
    let blob: Option<Vec<u8>> = conn
        .prepare_cached("SELECT rec FROM collection WHERE id = ?1")
        .db()?
        .query_row([&id.0[..]], |r| r.get(0))
        .optional()
        .db()?;
    blob.map(|b| from_cbor(&b)).transpose()
}

pub(crate) fn load_conflicts(conn: &Connection, id: &RecordId) -> Result<Vec<ConflictCopy>> {
    let mut st = conn
        .prepare_cached("SELECT data FROM conflict WHERE favorite_id = ?1 ORDER BY idx")
        .db()?;
    let rows = st.query_map([&id.0[..]], |r| r.get::<_, Vec<u8>>(0)).db()?;
    let mut out = Vec::new();
    for b in rows {
        out.push(from_cbor(&b.db()?)?);
    }
    Ok(out)
}

/// Newest field timestamp of a favorite.
pub(crate) fn favorite_updated(rec: &FavoriteRecord) -> Hlc {
    [
        rec.created,
        rec.title.hlc,
        rec.body.hlc,
        rec.asset.hlc,
        rec.collection.hlc,
        rec.pinned.hlc,
        rec.notes.hlc,
        rec.deleted.hlc,
    ]
    .into_iter()
    .max()
    .unwrap_or(rec.created)
}

/// Newest timestamp anywhere in a record (for advancing the local clock).
pub(crate) fn collection_updated(rec: &CollectionRecord) -> Hlc {
    [
        rec.name.hlc,
        rec.parent.hlc,
        rec.sort_key.hlc,
        rec.color.hlc,
        rec.deleted.hlc,
    ]
    .into_iter()
    .max()
    .unwrap_or(Hlc::ZERO)
}

fn conflict_hashes(c: &ConflictCopy) -> Vec<AssetHash> {
    let mut v = Vec::new();
    for side in [&c.a, &c.b] {
        if let ConflictValue::Asset(Some(a)) = &side.value {
            v.push(a.hash);
            if let Some(t) = a.thumb {
                v.push(t);
            }
        }
    }
    v
}

fn field_name(f: ConflictField) -> &'static str {
    match f {
        ConflictField::Title => "title",
        ConflictField::Body => "body",
        ConflictField::Asset => "asset",
    }
}

pub(crate) fn append_change(conn: &Connection, kind: &str, id: &RecordId, hlc: Hlc) -> Result<u64> {
    conn.prepare_cached("INSERT INTO change_log(kind, row_id, hlc) VALUES (?1, ?2, ?3)")
        .db()?
        .execute(params![kind, &id.0[..], hlc.0 as i64])
        .db()?;
    Ok(conn.last_insert_rowid() as u64)
}

const UNKNOWN_MIME: &str = "application/octet-stream";

/// What the apps show, search and filter by. The record itself is never changed for this.
pub(crate) struct Shown {
    kind: FavoriteKind,
    pub(crate) title: String,
    filename: Option<String>,
    mime: Option<String>,
}

impl WriteCtx<'_> {
    /// A file whose MIME type says picture or video is one, whatever the record's fixed `kind`
    /// says (see [`crate::Store::repair_unknown_files`]).
    ///
    /// A file another device saved as unknown ("64.pic_hd") is shown as what this device's copy
    /// of it is. The device that saved it corrects the record, but it may run an older version
    /// or be gone, and until then the picture could not be previewed here (2026-12-25).
    pub(crate) fn shown(&self, rec: &FavoriteRecord) -> Result<Shown> {
        let mut shown = Shown {
            kind: rec.kind,
            title: rec.title.value.clone(),
            filename: rec.asset.value.as_ref().map(|a| a.filename.clone()),
            mime: rec.asset.value.as_ref().map(|a| a.mime.clone()),
        };
        let (FavoriteKind::File, Some(a)) = (rec.kind, &rec.asset.value) else {
            return Ok(shown);
        };
        shown.kind = kind_for_mime(&a.mime);
        if a.mime != UNKNOWN_MIME
            || rec.origin_device == self.device
            || rec.purged
            || !name_says_nothing(&a.filename)
        {
            return Ok(shown);
        }
        let found = match sniff_file(&self.paths.asset(&a.hash)) {
            Some((_, mime, ext)) => Some((mime.to_string(), ext.to_string())),
            // Not here any more (freed for space): what it was recognized as still holds.
            None => self.recognized_before(&rec.id, &a.hash)?,
        };
        if let Some((mime, ext)) = found {
            let name = with_extension(&a.filename, &ext);
            if shown.title == a.filename {
                shown.title = name.clone();
            }
            shown.kind = kind_for_mime(&mime);
            shown.filename = Some(name);
            shown.mime = Some(mime);
        }
        Ok(shown)
    }

    /// MIME type and extension the stored row already shows for the same file.
    fn recognized_before(
        &self,
        id: &RecordId,
        hash: &AssetHash,
    ) -> Result<Option<(String, String)>> {
        let row: Option<(String, String)> = self
            .tx
            .prepare_cached(
                "SELECT mime, filename FROM favorite WHERE id = ?1 AND asset_hash = ?2 AND mime <> ?3",
            )
            .db()?
            .query_row(params![&id.0[..], &hash.0[..], UNKNOWN_MIME], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .optional()
            .db()?;
        Ok(row.and_then(|(mime, name)| {
            let ext = name.rsplit_once('.')?.1.to_string();
            Some((mime, ext))
        }))
    }

    /// Show files other devices saved as unknown as what they are, now that their bytes are
    /// here: all of them (`None`, when the library opens) or those with one file (a finished
    /// download). Rewrites only this device's rows: no edit, nothing to sync.
    pub(crate) fn recognize_files(&mut self, hash: Option<&AssetHash>) -> Result<()> {
        for (id, seq) in unknown_files(&self.tx, &self.device, hash)? {
            let rec = self.favorite(&id)?;
            let shown = self.shown(&rec)?;
            if shown.mime.as_deref() != Some(UNKNOWN_MIME) {
                let conflicts = load_conflicts(&self.tx, &id)?;
                write_favorite_row(&self.tx, &rec, &shown, &conflicts, seq)?;
            }
        }
        Ok(())
    }
}

/// Favorites other devices saved that are shown as unknown files, with their change-log entry.
pub(crate) fn unknown_files(
    conn: &Connection,
    me: &DeviceId,
    hash: Option<&AssetHash>,
) -> Result<Vec<(RecordId, u64)>> {
    let sql = format!(
        "SELECT id, last_change_seq FROM favorite
         WHERE {} kind = 'file' AND mime = ?1 AND origin_device <> ?2 AND purged = 0",
        if hash.is_some() {
            "asset_hash = ?3 AND"
        } else {
            "?3 IS NULL AND"
        }
    );
    let mut st = conn.prepare_cached(&sql).db()?;
    let rows = st
        .query_map(
            params![UNKNOWN_MIME, &me.0[..], hash.map(|h| h.0.to_vec())],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)),
        )
        .db()?;
    let mut out = Vec::new();
    for r in rows {
        let (id, seq) = r.db()?;
        if let Ok(id) = <[u8; 16]>::try_from(id.as_slice()) {
            out.push((RecordId(id), seq as u64));
        }
    }
    Ok(out)
}

/// Write a favorite row, its search rows and its conflicts. `seq` is its change-log entry.
fn write_favorite_row(
    conn: &Connection,
    rec: &FavoriteRecord,
    shown: &Shown,
    conflicts: &[ConflictCopy],
    seq: u64,
) -> Result<()> {
    let body = rec.body.value.as_deref().unwrap_or("");
    let asset = rec.asset.value.as_ref();
    let tags = rec.tags.tags();
    let tags_joined = tags.join(" ");
    let excerpt = if rec.kind.is_textual() {
        Some(prefix_chars(body, 200).to_string())
    } else {
        None
    };
    let dup_key: Option<Vec<u8>> = if rec.kind.is_textual() && !body.trim().is_empty() {
        let norm = crate::util::normalize_text(body);
        Some(
            sha256(format!("{}\n{}", rec.kind.as_str(), norm).as_bytes())
                .0
                .to_vec(),
        )
    } else {
        None
    };
    let vv = to_cbor(&rec.vv)?;
    let blob = to_cbor(rec)?;
    let deleted = rec.deleted.value.map(|h| h.0 as i64);
    conn.prepare_cached(
        "INSERT INTO favorite(id, kind, title, excerpt, filename, mime, info, byte_size, asset_hash, thumb_hash,
            collection_id, pinned, deleted_hlc, purged, created_hlc, updated_hlc, origin_device, tags, has_conflict,
            last_change_seq, dup_key, vv, rec, thumb_size, hidden, team)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22, ?23, ?24, ?25, ?26)
         ON CONFLICT(id) DO UPDATE SET kind=excluded.kind, title=excluded.title, excerpt=excluded.excerpt,
            filename=excluded.filename, mime=excluded.mime, info=excluded.info, byte_size=excluded.byte_size,
            asset_hash=excluded.asset_hash, thumb_hash=excluded.thumb_hash, collection_id=excluded.collection_id,
            pinned=excluded.pinned, deleted_hlc=excluded.deleted_hlc, purged=excluded.purged,
            created_hlc=excluded.created_hlc, updated_hlc=excluded.updated_hlc, origin_device=excluded.origin_device,
            tags=excluded.tags, has_conflict=excluded.has_conflict, last_change_seq=excluded.last_change_seq,
            dup_key=excluded.dup_key, vv=excluded.vv, rec=excluded.rec, thumb_size=excluded.thumb_size,
            hidden=excluded.hidden, team=excluded.team",
    )
    .db()?
    .execute(params![
        &rec.id.0[..],
        shown.kind.as_str(),
        shown.title,
        excerpt,
        shown.filename,
        shown.mime,
        asset.and_then(|a| a.info.clone()),
        asset.map(|a| a.size as i64),
        asset.map(|a| a.hash.0.to_vec()),
        asset.and_then(|a| a.thumb).map(|t| t.0.to_vec()),
        rec.collection.value.map(|c| c.0.to_vec()),
        rec.pinned.value as i64,
        deleted,
        (rec.purged || rec.hidden) as i64,
        rec.created.0 as i64,
        favorite_updated(rec).0 as i64,
        &rec.origin_device.0[..],
        tags_joined,
        (!conflicts.is_empty()) as i64,
        seq as i64,
        dup_key,
        vv,
        blob,
        asset.and_then(|a| a.thumb.and(a.thumb_size)).map(|s| s as i64),
        rec.hidden as i64,
        is_team(&rec.visibility) as i64,
    ])
    .db()?;
    let rid: i64 = conn
        .prepare_cached("SELECT rid FROM favorite WHERE id = ?1")
        .db()?
        .query_row([&rec.id.0[..]], |r| r.get(0))
        .db()?;

    conn.prepare_cached("DELETE FROM favorite_fts WHERE rowid = ?1")
        .db()?
        .execute([rid])
        .db()?;
    if rec.purged || rec.hidden {
        conn.prepare_cached("DELETE FROM fav_short WHERE rid = ?1")
            .db()?
            .execute([rid])
            .db()?;
    } else {
        let filename = shown.filename.as_deref().unwrap_or("");
        conn.prepare_cached(
            "INSERT INTO favorite_fts(rowid, title, body, filename, tags, notes) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .db()?
        .execute(params![rid, shown.title, body, filename, tags_joined, rec.notes.value])
        .db()?;
        let short = format!(
            "{}\n{}\n{}\n{}",
            shown.title,
            tags_joined,
            filename,
            prefix_chars(body, 200)
        );
        conn.prepare_cached("INSERT OR REPLACE INTO fav_short(rid, txt) VALUES (?1, ?2)")
            .db()?
            .execute(params![rid, short])
            .db()?;
    }

    conn.prepare_cached("DELETE FROM conflict WHERE favorite_id = ?1")
        .db()?
        .execute([&rec.id.0[..]])
        .db()?;
    conn.prepare_cached("DELETE FROM conflict_ref WHERE favorite_id = ?1")
        .db()?
        .execute([&rec.id.0[..]])
        .db()?;
    for (i, c) in conflicts.iter().enumerate() {
        conn.prepare_cached(
            "INSERT INTO conflict(favorite_id, idx, field, data) VALUES (?1, ?2, ?3, ?4)",
        )
        .db()?
        .execute(params![
            &rec.id.0[..],
            i as i64,
            field_name(c.field),
            to_cbor(c)?
        ])
        .db()?;
        for h in conflict_hashes(c) {
            conn.prepare_cached("INSERT INTO conflict_ref(favorite_id, hash) VALUES (?1, ?2)")
                .db()?
                .execute(params![&rec.id.0[..], &h.0[..]])
                .db()?;
        }
    }
    Ok(())
}

fn write_collection_row(conn: &Connection, rec: &CollectionRecord, seq: u64) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO collection(id, name, parent_id, color, sort_key, deleted, last_change_seq, vv, rec, hidden, team)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
         ON CONFLICT(id) DO UPDATE SET name=excluded.name, parent_id=excluded.parent_id, color=excluded.color,
           sort_key=excluded.sort_key, deleted=excluded.deleted, last_change_seq=excluded.last_change_seq,
           vv=excluded.vv, rec=excluded.rec, hidden=excluded.hidden, team=excluded.team",
    )
    .db()?
    .execute(params![
        &rec.id.0[..],
        rec.name.value,
        rec.parent.value.map(|p| p.0.to_vec()),
        rec.color.value as i64,
        rec.sort_key.value,
        (rec.deleted.value.is_some() || rec.hidden) as i64,
        seq as i64,
        to_cbor(&rec.vv)?,
        to_cbor(rec)?,
        rec.hidden as i64,
        is_team(&rec.visibility) as i64,
    ])
    .db()?;
    Ok(())
}

/// Whether a visibility field shares the record with the whole team.
pub(crate) fn is_team(v: &Option<lp_model::Field<lp_model::Visibility>>) -> bool {
    matches!(
        v,
        Some(lp_model::Field {
            value: lp_model::Visibility::Team,
            ..
        })
    )
}

pub(crate) fn decode_vv(b: &[u8]) -> Result<VersionVector> {
    from_cbor(b)
}

impl WriteCtx<'_> {
    /// Persist a favorite after a local edit or a merge.
    ///
    /// `conflicts`: `Some` replaces the stored conflicts; `None` derives them from the record's
    /// siblings (`lp_sync::merge::conflicts_of`, the same rule merges use). `old` is the
    /// previous state (for releasing unreferenced assets).
    pub(crate) fn store_favorite(
        &mut self,
        rec: &FavoriteRecord,
        conflicts: Option<Vec<ConflictCopy>>,
        old: Option<&FavoriteRecord>,
        hlc: Hlc,
    ) -> Result<u64> {
        let old_conflicts = load_conflicts(&self.tx, &rec.id)?;
        let conflicts = match conflicts {
            Some(c) => c,
            None => lp_sync::merge::conflicts_of(rec),
        };
        let conflicts = if rec.purged || rec.hidden {
            Vec::new()
        } else {
            conflicts
        };
        let seq = append_change(&self.tx, KIND_FAVORITE, &rec.id, hlc)?;
        let shown = self.shown(rec)?;
        write_favorite_row(&self.tx, rec, &shown, &conflicts, seq)?;
        // Assets the old state or old conflicts referenced but the new state may not.
        let mut before: Vec<AssetHash> = old.map(|o| o.asset_hashes()).unwrap_or_default();
        before.extend(old_conflicts.iter().flat_map(conflict_hashes));
        let mut after = rec.asset_hashes();
        after.extend(conflicts.iter().flat_map(conflict_hashes));
        for h in before {
            if !after.contains(&h) && !self.released.contains(&h) {
                self.released.push(h);
            }
        }
        self.event(CoreEvent::LibraryChanged);
        Ok(seq)
    }

    pub(crate) fn store_collection(&mut self, rec: &CollectionRecord, hlc: Hlc) -> Result<u64> {
        let seq = append_change(&self.tx, KIND_COLLECTION, &rec.id, hlc)?;
        write_collection_row(&self.tx, rec, seq)?;
        self.event(CoreEvent::LibraryChanged);
        Ok(seq)
    }

    pub(crate) fn favorite(&self, id: &RecordId) -> Result<FavoriteRecord> {
        load_favorite(&self.tx, id)?
            .ok_or_else(|| lp_model::CoreError::NotFound(format!("favorite {id}")))
    }

    pub(crate) fn collection(&self, id: &RecordId) -> Result<CollectionRecord> {
        load_collection(&self.tx, id)?
            .ok_or_else(|| lp_model::CoreError::NotFound(format!("collection {id}")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::{AssetRef, ConflictSide, DeviceId, Dot, FavoriteKind, Field, Visibility};

    fn dot(counter: u64) -> Dot {
        Dot {
            device: DeviceId([1; 16]),
            counter,
        }
    }

    fn fav() -> FavoriteRecord {
        FavoriteRecord::new(
            RecordId([2; 16]),
            FavoriteKind::Text,
            DeviceId([1; 16]),
            Hlc::new(100, 0),
            "t".into(),
            Some("b".into()),
            None,
            None,
        )
    }

    fn asset(hash: u8, thumb: Option<u8>) -> AssetRef {
        AssetRef {
            hash: AssetHash([hash; 32]),
            size: 1,
            mime: "x/y".into(),
            filename: "f".into(),
            thumb: thumb.map(|t| AssetHash([t; 32])),
            info: None,
            thumb_size: None,
        }
    }

    #[test]
    fn favorite_updated_is_the_newest_field_timestamp() {
        // Case: a favorite created at 100 whose fields are then stamped one at a time with a
        // later time (title 200, body 300, asset 400, collection 500, pinned 600, notes 700,
        // deleted 800).
        // Expected: `updated` equals the creation time first, then each newer stamp in turn.
        let mut r = fav();
        assert_eq!(favorite_updated(&r), Hlc::new(100, 0));
        r.title.hlc = Hlc::new(200, 0);
        assert_eq!(favorite_updated(&r), Hlc::new(200, 0));
        r.body.hlc = Hlc::new(300, 0);
        assert_eq!(favorite_updated(&r), Hlc::new(300, 0));
        r.asset.hlc = Hlc::new(400, 0);
        assert_eq!(favorite_updated(&r), Hlc::new(400, 0));
        r.collection.hlc = Hlc::new(500, 0);
        assert_eq!(favorite_updated(&r), Hlc::new(500, 0));
        r.pinned.hlc = Hlc::new(600, 0);
        assert_eq!(favorite_updated(&r), Hlc::new(600, 0));
        r.notes.hlc = Hlc::new(700, 0);
        assert_eq!(favorite_updated(&r), Hlc::new(700, 0));
        r.deleted.hlc = Hlc::new(800, 0);
        assert_eq!(favorite_updated(&r), Hlc::new(800, 0));
        // The counter part orders timestamps within one millisecond.
        r.title.hlc = Hlc::new(800, 1);
        assert_eq!(favorite_updated(&r), Hlc::new(800, 1));
    }

    #[test]
    fn collection_updated_is_the_newest_field_timestamp() {
        // Case: a collection created at 100; then name 200, parent 300, sort key 400,
        // colour 500, deleted 600.
        // Expected: the newest of those after each step.
        let mut c = CollectionRecord::new(
            RecordId([3; 16]),
            DeviceId([1; 16]),
            Hlc::new(100, 0),
            "n".into(),
            None,
            0,
        );
        assert_eq!(collection_updated(&c), Hlc::new(100, 0));
        c.name.hlc = Hlc::new(200, 0);
        assert_eq!(collection_updated(&c), Hlc::new(200, 0));
        c.parent.hlc = Hlc::new(300, 0);
        assert_eq!(collection_updated(&c), Hlc::new(300, 0));
        c.sort_key.hlc = Hlc::new(400, 0);
        assert_eq!(collection_updated(&c), Hlc::new(400, 0));
        c.color.hlc = Hlc::new(500, 0);
        assert_eq!(collection_updated(&c), Hlc::new(500, 0));
        c.deleted.hlc = Hlc::new(600, 0);
        assert_eq!(collection_updated(&c), Hlc::new(600, 0));
    }

    #[test]
    fn conflict_hashes_lists_files_and_thumbnails_of_both_sides() {
        // Case: conflicts whose sides are text, an asset without thumbnail, an asset with
        // thumbnail, and a removed asset (None).
        // Expected: text → no hashes; assets → file hash then thumbnail hash, side a before b.
        let side = |value| ConflictSide {
            value,
            dot: dot(1),
            hlc: Hlc::new(1, 0),
        };
        let copy = |field, a, b| ConflictCopy {
            favorite_id: RecordId([2; 16]),
            field,
            a: side(a),
            b: side(b),
        };
        let text = copy(
            ConflictField::Body,
            ConflictValue::Text(Some("x".into())),
            ConflictValue::Text(None),
        );
        assert_eq!(conflict_hashes(&text), Vec::<AssetHash>::new());
        let assets = copy(
            ConflictField::Asset,
            ConflictValue::Asset(Some(asset(10, None))),
            ConflictValue::Asset(Some(asset(20, Some(21)))),
        );
        assert_eq!(
            conflict_hashes(&assets),
            vec![
                AssetHash([10; 32]),
                AssetHash([20; 32]),
                AssetHash([21; 32])
            ]
        );
        let removed = copy(
            ConflictField::Asset,
            ConflictValue::Asset(None),
            ConflictValue::Asset(Some(asset(30, None))),
        );
        assert_eq!(conflict_hashes(&removed), vec![AssetHash([30; 32])]);
    }

    #[test]
    fn field_names_and_team_flag() {
        // Case: each conflict field; each visibility value.
        // Expected: "title" / "body" / "asset"; only Some(Team) counts as shared with the team.
        assert_eq!(field_name(ConflictField::Title), "title");
        assert_eq!(field_name(ConflictField::Body), "body");
        assert_eq!(field_name(ConflictField::Asset), "asset");
        let f = |v| Some(Field::new(v, dot(1), Hlc::new(1, 0)));
        assert!(is_team(&f(Visibility::Team)));
        assert!(!is_team(&f(Visibility::Private(DeviceId([1; 16])))));
        assert!(!is_team(&None));
    }

    #[test]
    fn decode_vv_round_trips_and_rejects_garbage() {
        // Case: a version vector {dev1: 3} encoded with to_cbor; then bytes that are not CBOR.
        // Expected: the same vector back; an error for the garbage.
        let mut vv = VersionVector::new();
        for _ in 0..3 {
            vv.next_dot(DeviceId([1; 16]));
        }
        assert_eq!(decode_vv(&to_cbor(&vv).unwrap()).unwrap(), vv);
        assert!(decode_vv(&[0xff, 0x00, 0x13]).is_err());
    }
}
