//! Content-addressed file storage: import, thumbnails, downloads ([`AssetStore`]),
//! the per-device download/eviction policy, garbage collection and startup recovery.
//!
//! Invariants:
//! - A file appears in `assets/` only complete, fsynced and (for downloads) verified, via an
//!   atomic rename. Imports stream through `import-tmp/`; downloads through `partial/`.
//! - A favorite row that references an asset is only created after the asset is in place
//!   (on the device that creates it), so a crash never leaves a broken favorite (TC05, TC24).
//! - Renames into `assets/`, favorite inserts and garbage collection all happen under the
//!   writer lock, so GC never removes a file that a commit is about to reference.

use crate::util::{
    self, detect_kind, file_len, fsync_dir, hash_file, io_err, is_no_space, kind_for_mime, lock,
    name_says_nothing, sha256, sniff_file, with_extension, DbExt,
};
use crate::{Profile, Store};
use lp_model::{
    AssetHash, AssetPresence, AssetRef, AssetStore, CoreError, CoreEvent, FavoriteRecord, RecordId,
    Result, WantedAsset,
};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// Files opened within this window are never evicted.
pub const RECENT_OPEN_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Where a favorite's file is on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LocalState {
    /// Textual favorite; no file.
    None,
    /// Complete and verified here.
    Local,
    /// Only the record (and maybe thumbnail) is here.
    Remote,
    /// A partial download exists.
    Downloading { have: u64 },
}

/// Options for [`Store::import_file_with`].
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    pub title: Option<String>,
    pub collection: Option<RecordId>,
    /// File name to record (default: the source's file name).
    pub filename: Option<String>,
    /// MIME type (default: from the extension).
    pub mime: Option<String>,
    /// Display info such as "2:14" or "2400×1200".
    pub info: Option<String>,
    pub tags: Vec<String>,
}

/// An existing favorite that already holds the same bytes ("Already saved in X").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DedupeHint {
    pub favorite_id: RecordId,
    pub collection: Option<RecordId>,
    /// Name of that collection; `None` = Unsorted.
    pub collection_name: Option<String>,
}

/// Result of saving a file or a history clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveResult {
    pub favorite_id: RecordId,
    /// Set when identical bytes were already saved in a live favorite (stored once, TC10).
    pub already_in: Option<DedupeHint>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub import_temps_removed: usize,
    pub partials_removed: usize,
    pub partials_kept: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcReport {
    pub assets_removed: usize,
    pub bytes_freed: u64,
    pub corrupt_removed: usize,
}

/// A file copied into `import-tmp/`, hashed and fsynced, not yet in `assets/`.
pub(crate) struct Staged {
    pub tmp: PathBuf,
    pub hash: AssetHash,
    pub size: u64,
}

fn hash_from_name(name: &str) -> Option<AssetHash> {
    AssetHash::from_hex(name)
}

impl Store {
    fn free_bytes(&self) -> Result<u64> {
        if let Some(v) = *lock(&self.free_space_override) {
            return Ok(v);
        }
        util::free_space(&self.paths.root)
    }

    pub(crate) fn asset_local_state(&self, h: &AssetHash) -> LocalState {
        if self.paths.asset(h).is_file() {
            LocalState::Local
        } else if let Some(have) = file_len(&self.paths.partial(h)) {
            LocalState::Downloading { have }
        } else {
            LocalState::Remote
        }
    }

    /// Stream `src` into `import-tmp/` while hashing. Never reads the whole file into memory.
    pub(crate) fn stage_file(&self, src: &Path) -> Result<Staged> {
        let md = fs::metadata(src).map_err(|_| CoreError::SourceMissing)?;
        if !md.is_file() {
            return Err(CoreError::SourceMissing);
        }
        let needed = md.len() + md.len() / 10;
        if self.free_bytes()? < needed {
            return Err(CoreError::NoSpace { needed });
        }
        let mut input = File::open(src).map_err(|_| CoreError::SourceMissing)?;
        let tmp = self
            .paths
            .import_tmp
            .join(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
        let result = (|| -> Result<Staged> {
            let mut out = File::create(&tmp).map_err(io_err)?;
            let mut hasher = Sha256::new();
            let mut buf = vec![0u8; 1 << 20];
            let mut size = 0u64;
            loop {
                let n = match input.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err(CoreError::SourceMissing),
                };
                hasher.update(&buf[..n]);
                out.write_all(&buf[..n]).map_err(|e| {
                    if is_no_space(&e) {
                        CoreError::NoSpace { needed }
                    } else {
                        io_err(e)
                    }
                })?;
                size += n as u64;
            }
            out.sync_all().map_err(|e| {
                if is_no_space(&e) {
                    CoreError::NoSpace { needed }
                } else {
                    io_err(e)
                }
            })?;
            Ok(Staged {
                tmp: tmp.clone(),
                hash: lp_model::AssetHash(hasher.finalize().into()),
                size,
            })
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }

    /// Write bytes into `import-tmp/` (thumbnails, cached clipboard images).
    pub(crate) fn stage_bytes(&self, bytes: &[u8]) -> Result<Staged> {
        let needed = bytes.len() as u64;
        if self.free_bytes()? < needed {
            return Err(CoreError::NoSpace { needed });
        }
        let tmp = self
            .paths
            .import_tmp
            .join(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
        let r = (|| -> Result<()> {
            let mut f = File::create(&tmp).map_err(io_err)?;
            f.write_all(bytes).map_err(io_err)?;
            f.sync_all().map_err(io_err)?;
            Ok(())
        })();
        if let Err(e) = r {
            let _ = fs::remove_file(&tmp);
            return Err(match e {
                CoreError::NoSpace { .. } => CoreError::NoSpace { needed },
                e => e,
            });
        }
        Ok(Staged {
            tmp,
            hash: sha256(bytes),
            size: bytes.len() as u64,
        })
    }

    /// Move a staged file into `assets/` (caller holds the writer lock). Returns `true` if
    /// the asset already existed (the staged copy is discarded).
    fn place_staged(&self, staged: &Staged) -> Result<bool> {
        let dest = self.paths.asset(&staged.hash);
        if file_len(&dest) == Some(staged.size) {
            let _ = fs::remove_file(&staged.tmp);
            return Ok(true);
        }
        let parent = dest
            .parent()
            .ok_or_else(|| CoreError::Io("bad asset path".into()))?;
        fs::create_dir_all(parent).map_err(io_err)?;
        crate::portable::rename_with_retry(&staged.tmp, &dest).map_err(io_err)?;
        fsync_dir(parent)?;
        Ok(false)
    }

    /// A thumbnail another favorite with these bytes has, when its file is on this device.
    fn existing_thumb(
        &self,
        conn: &Connection,
        hash: &AssetHash,
    ) -> Result<Option<(AssetHash, Option<u64>)>> {
        let mut stmt = conn
            .prepare(
                "SELECT thumb_hash, thumb_size FROM favorite
                 WHERE asset_hash = ?1 AND thumb_hash IS NOT NULL AND purged = 0
                 ORDER BY deleted_hlc IS NOT NULL, created_hlc DESC",
            )
            .db()?;
        let rows = stmt
            .query_map([&hash.0[..]], |r| {
                Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<i64>>(1)?))
            })
            .db()?;
        for row in rows {
            let (t, size) = row.db()?;
            let Ok(t) = <[u8; 32]>::try_from(t.as_slice()) else {
                continue;
            };
            let t = AssetHash(t);
            if self.paths.asset(&t).is_file() {
                return Ok(Some((t, size.and_then(|n| u64::try_from(n).ok()))));
            }
        }
        Ok(None)
    }

    fn dedupe_hint(conn: &Connection, hash: &AssetHash) -> Result<Option<DedupeHint>> {
        conn.query_row(
            "SELECT f.id, f.collection_id, c.name FROM favorite f
               LEFT JOIN collection c ON c.id = f.collection_id AND c.deleted = 0
             WHERE f.asset_hash = ?1 AND f.deleted_hlc IS NULL AND f.purged = 0
             ORDER BY f.created_hlc LIMIT 1",
            [&hash.0[..]],
            |r| {
                let id: Vec<u8> = r.get(0)?;
                let coll: Option<Vec<u8>> = r.get(1)?;
                let name: Option<String> = r.get(2)?;
                Ok((id, coll, name))
            },
        )
        .optional()
        .db()
        .map(|o| {
            o.and_then(|(id, coll, name)| {
                let id: [u8; 16] = id.as_slice().try_into().ok()?;
                let coll = coll
                    .and_then(|c| <[u8; 16]>::try_from(c.as_slice()).ok())
                    .map(RecordId);
                Some(DedupeHint {
                    favorite_id: RecordId(id),
                    collection: if name.is_some() { coll } else { None },
                    collection_name: name,
                })
            })
        })
    }

    /// Save a file as a favorite (streamed, hashed, de-duplicated).
    pub fn import_file(
        &self,
        path: &Path,
        title: Option<&str>,
        collection: Option<RecordId>,
    ) -> Result<SaveResult> {
        self.import_file_with(
            path,
            ImportOptions {
                title: title.map(str::to_string),
                collection,
                ..Default::default()
            },
        )
    }

    /// Save a file as a favorite with explicit metadata.
    ///
    /// Missing or unreadable source → `SourceMissing`, not enough space → `NoSpace`; in both
    /// cases nothing is created.
    pub fn import_file_with(&self, path: &Path, opts: ImportOptions) -> Result<SaveResult> {
        if let Some(cid) = opts.collection {
            match self.collection_record(&cid)? {
                Some(c) if c.deleted.value.is_none() && !c.hidden => {}
                _ => return Err(CoreError::NotFound(format!("collection {cid}"))),
            }
        }
        let filename = opts
            .filename
            .clone()
            .or_else(|| path.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_else(|| "file".to_string());
        let staged = self.stage_file(path)?;
        self.commit_import(staged, filename, opts)
    }

    pub(crate) fn commit_import(
        &self,
        staged: Staged,
        filename: String,
        opts: ImportOptions,
    ) -> Result<SaveResult> {
        let (detected_kind, detected_mime) = detect_kind(&filename);
        let unknown = "application/octet-stream";
        let given_mime = opts.mime.clone().filter(|m| !m.is_empty() && m != unknown);
        // Neither the name nor the caller says what it is: look at the bytes. WeChat shares its
        // pictures as "64.pic_hd" files, which were saved as unknown files (2026-12-13).
        let says_nothing = detected_mime == unknown && name_says_nothing(&filename);
        let sniffed = (says_nothing && given_mime.is_none())
            .then(|| sniff_file(&staged.tmp))
            .flatten();
        let (filename, kind, mime) = if let Some((k, m, ext)) = sniffed {
            (with_extension(&filename, ext), k, m.to_string())
        } else {
            let mime = opts
                .mime
                .clone()
                .unwrap_or_else(|| detected_mime.to_string());
            let kind = if opts.mime.is_some() && detected_mime == unknown {
                kind_for_mime(&mime)
            } else {
                detected_kind
            };
            (filename, kind, mime)
        };
        let title = opts
            .title
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| filename.clone());
        let hash = staged.hash;
        let size = staged.size;
        // Everything below runs under the writer lock (`write`), including the rename.
        let mut placed_new = false;
        let r = self.write(|ctx| {
            if let Some(cid) = opts.collection {
                let c = ctx.collection(&cid)?;
                if c.deleted.value.is_some() || c.hidden {
                    return Err(CoreError::NotFound(format!("collection {cid}")));
                }
            }
            let hint = Self::dedupe_hint(&ctx.tx, &hash)?;
            // The same bytes saved again keep the thumbnail they already have (also from a
            // favorite in the trash): the apps made one only for new bytes, so a repeat had none
            // (2026-12-13, a WeChat picture).
            let thumb = self.existing_thumb(&ctx.tx, &hash)?;
            let existed = self.place_staged(&staged)?;
            placed_new = !existed;
            if !existed {
                ctx.tx
                    .execute(
                        "INSERT INTO asset_local(hash, created_here) VALUES (?1, 1)
                         ON CONFLICT(hash) DO UPDATE SET evicted = 0",
                        [&hash.0[..]],
                    )
                    .db()?;
            } else {
                ctx.tx
                    .execute(
                        "UPDATE asset_local SET evicted = 0 WHERE hash = ?1",
                        [&hash.0[..]],
                    )
                    .db()?;
            }
            let hlc = ctx.tick();
            let id = RecordId::new();
            let asset = AssetRef {
                hash,
                size,
                mime: mime.clone(),
                filename: filename.clone(),
                thumb: thumb.map(|t| t.0),
                info: opts.info.clone(),
                thumb_size: thumb.and_then(|t| t.1),
            };
            let mut rec = FavoriteRecord::new(
                id,
                kind,
                ctx.device,
                hlc,
                title.clone(),
                None,
                Some(asset),
                opts.collection,
            );
            let dot = rec.title.dot;
            // Same cleaning as `set_tags` / `create_texts` (trim, leading '#', blanks, duplicates).
            for t in crate::library::clean_tags(&opts.tags) {
                rec.tags.add(&t, dot);
            }
            if let Some(cid) = opts.collection {
                if crate::rows::is_team(&ctx.collection(&cid)?.visibility) {
                    rec.visibility =
                        Some(lp_model::Field::new(lp_model::Visibility::Team, dot, hlc));
                }
            }
            ctx.store_favorite(&rec, Some(Vec::new()), None, hlc)?;
            Ok(SaveResult {
                favorite_id: id,
                already_in: hint,
            })
        });
        if r.is_err() {
            let _ = fs::remove_file(&staged.tmp);
            if placed_new {
                // The transaction failed after the rename: remove the orphan unless referenced.
                let conn = lock(&self.db);
                let _ = self.gc_hashes_locked(&conn, &[hash]);
            }
        }
        r
    }

    /// Correct pictures, videos and PDFs saved as unknown files before imports looked at the
    /// bytes ("64.pic_hd", see [`Store::commit_import`]): the type, the file name and, unless
    /// the user typed another one, the title. Runs when the library opens; returns how many
    /// were corrected.
    ///
    /// An ordinary edit that syncs, made only by the device that saved the file (like
    /// [`Store::set_thumbnail`]), so two devices never edit the same file entry. The record's
    /// `kind` is left as it is: merging keeps the alphabetically first of two kinds, so an
    /// older device would turn it back into "file". The kind shown comes from the MIME type
    /// (`rows::Shown`). Files other devices saved are only shown as what they are
    /// (`WriteCtx::recognize_files`).
    pub(crate) fn repair_unknown_files(&self) -> Result<usize> {
        self.write(|ctx| {
            // Corrected by another device while this one still ran a version that listed the
            // record's own kind.
            ctx.tx
                .execute(
                    "UPDATE favorite SET kind = CASE WHEN mime LIKE 'image/%' THEN 'image' ELSE 'video' END
                     WHERE kind = 'file' AND (mime LIKE 'image/%' OR mime LIKE 'video/%')",
                    [],
                )
                .db()?;
            let ids = {
                let mut st = ctx
                    .tx
                    .prepare(
                        "SELECT id FROM favorite WHERE kind = 'file' AND mime = 'application/octet-stream'
                           AND origin_device = ?1 AND purged = 0 AND has_conflict = 0",
                    )
                    .db()?;
                let rows = st
                    .query_map([&ctx.device.0[..]], |r| r.get::<_, Vec<u8>>(0))
                    .db()?;
                let mut ids = Vec::new();
                for r in rows {
                    if let Ok(id) = <[u8; 16]>::try_from(r.db()?.as_slice()) {
                        ids.push(RecordId(id));
                    }
                }
                ids
            };
            let mut repaired = 0;
            for id in ids {
                let Some(a) = ctx.favorite(&id)?.asset.value else {
                    continue;
                };
                if !name_says_nothing(&a.filename) {
                    continue;
                }
                let Some((_, mime, ext)) = sniff_file(&self.paths.asset(&a.hash)) else {
                    continue;
                };
                let name = with_extension(&a.filename, ext);
                repaired += Self::edit_in(ctx, &id, |rec, dot, hlc| {
                    if rec.title.value == a.filename {
                        rec.title = lp_model::Field::new(name.clone(), dot, hlc);
                    }
                    let fixed = AssetRef {
                        mime: mime.to_string(),
                        filename: name,
                        ..a
                    };
                    rec.asset = lp_model::Field::new(Some(fixed), dot, hlc);
                    Ok(true)
                })? as usize;
            }
            ctx.recognize_files(None)?;
            Ok(repaired)
        })
    }

    /// Store a JPEG thumbnail for a favorite's file (a local edit of the asset field).
    ///
    /// Only the device that imported the file makes its thumbnail (`CoreError::Invalid` on any
    /// other device), so two devices never edit the `asset` field concurrently just for a
    /// preview, which would show up as a conflict.
    pub fn set_thumbnail(&self, favorite_id: &RecordId, jpeg: &[u8]) -> Result<AssetHash> {
        let staged = self.stage_bytes(jpeg)?;
        let hash = staged.hash;
        let thumb_size = staged.size;
        let r = self.write(|ctx| {
            let rec = ctx.favorite(favorite_id)?;
            if rec.asset.value.is_none() || rec.purged {
                return Err(CoreError::Invalid("favorite has no file".into()));
            }
            if rec.origin_device != ctx.device {
                return Err(CoreError::Invalid(
                    "only the device that saved the file makes its thumbnail".into(),
                ));
            }
            self.place_staged(&staged)?;
            Self::edit_in(ctx, favorite_id, |rec, dot, hlc| {
                let Some(mut a) = rec.asset.value.clone() else {
                    return Ok(false);
                };
                if a.thumb == Some(hash) {
                    return Ok(false);
                }
                a.thumb = Some(hash);
                a.thumb_size = Some(thumb_size);
                rec.asset = lp_model::Field::new(Some(a), dot, hlc);
                Ok(true)
            })?;
            Ok(hash)
        });
        if r.is_err() {
            let _ = fs::remove_file(&staged.tmp);
            let conn = lock(&self.db);
            let _ = self.gc_hashes_locked(&conn, &[hash]);
        }
        r
    }

    /// Path of a complete asset on this device.
    pub fn file_path(&self, hash: &AssetHash) -> Option<PathBuf> {
        let p = self.paths.asset(hash);
        p.is_file().then_some(p)
    }

    /// Path of a favorite's complete file on this device.
    pub fn favorite_file_path(&self, id: &RecordId) -> Result<Option<PathBuf>> {
        let rec = self
            .favorite_record(id)?
            .ok_or_else(|| CoreError::NotFound(format!("favorite {id}")))?;
        Ok(rec.asset.value.and_then(|a| self.file_path(&a.hash)))
    }

    /// Local file state of a favorite.
    pub fn local_state(&self, id: &RecordId) -> Result<LocalState> {
        let rec = self
            .favorite_record(id)?
            .ok_or_else(|| CoreError::NotFound(format!("favorite {id}")))?;
        Ok(match rec.asset.value {
            None => LocalState::None,
            Some(a) => self.asset_local_state(&a.hash),
        })
    }

    fn set_local_flag(&self, id: &RecordId, column: &str, value: i64) -> Result<()> {
        // A purged favorite is only a tombstone: gone for every caller, like `update`.
        let rec = self
            .favorite_record(id)?
            .filter(|r| !r.purged)
            .ok_or_else(|| CoreError::NotFound(format!("favorite {id}")))?;
        {
            let conn = lock(&self.db);
            let sql = format!(
                "INSERT INTO favorite_local(favorite_id, {column}) VALUES (?1, ?2)
                 ON CONFLICT(favorite_id) DO UPDATE SET {column} = excluded.{column}"
            );
            conn.execute(&sql, params![&id.0[..], value]).db()?;
            if value != 0 {
                if let Some(a) = &rec.asset.value {
                    conn.execute(
                        "UPDATE asset_local SET evicted = 0 WHERE hash = ?1",
                        [&a.hash.0[..]],
                    )
                    .db()?;
                }
            }
        }
        self.emit(CoreEvent::LibraryChanged);
        Ok(())
    }

    /// Keep a favorite's file on this device even when space is low (phones).
    pub fn set_keep_offline(&self, id: &RecordId, keep: bool) -> Result<()> {
        self.set_local_flag(id, "keep_offline", keep as i64)
    }

    /// Ask for a favorite's file to be downloaded (on-demand files on phones).
    pub fn request_download(&self, id: &RecordId) -> Result<()> {
        self.set_local_flag(id, "requested", 1)
    }

    /// Remember that a favorite was opened (recently opened files are not evicted).
    pub fn mark_opened(&self, id: &RecordId, now_ms: u64) -> Result<()> {
        let conn = lock(&self.db);
        conn.execute(
            "INSERT INTO favorite_local(favorite_id, last_opened) VALUES (?1, ?2)
             ON CONFLICT(favorite_id) DO UPDATE SET last_opened = excluded.last_opened",
            params![&id.0[..], now_ms as i64],
        )
        .db()?;
        Ok(())
    }

    /// A peer confirmed it holds a verified copy of an asset created here; from now on the
    /// asset may be evicted on a phone.
    pub fn mark_asset_peer_verified(&self, hash: &AssetHash) -> Result<()> {
        let conn = lock(&self.db);
        conn.execute(
            "INSERT INTO asset_local(hash, peer_verified) VALUES (?1, 1)
             ON CONFLICT(hash) DO UPDATE SET peer_verified = 1",
            [&hash.0[..]],
        )
        .db()?;
        Ok(())
    }

    /// Whether an asset was created on this device and no peer has confirmed a copy yet.
    pub fn is_unreplicated_local_asset(&self, hash: &AssetHash) -> Result<bool> {
        self.read(|c| {
            c.query_row(
                "SELECT created_here AND NOT peer_verified FROM asset_local WHERE hash = ?1",
                [&hash.0[..]],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .db()
            .map(|o| o.unwrap_or(0) != 0)
        })
    }

    /// Auto-download threshold for phones (setting `phone_auto_download_mb`; -1 = always, the
    /// default; an unreadable value counts as the default, as in [`Store::settings`]).
    pub(crate) fn phone_threshold(&self) -> Result<u64> {
        let mb = self
            .get_setting("phone_auto_download_mb")?
            .and_then(|v| v.as_i64())
            .unwrap_or(lp_model::PHONE_AUTO_DOWNLOAD_DEFAULT_MB);
        Ok(if mb < 0 {
            u64::MAX
        } else {
            (mb as u64).saturating_mul(1024 * 1024)
        })
    }

    /// Free space on a phone by deleting downloaded files until `target_bytes` are freed.
    ///
    /// Never evicts: Keep-offline files, files opened in the last [`RECENT_OPEN_MS`], files
    /// created here that no peer has verified, thumbnails. Least recently opened go first.
    /// Returns the bytes freed. Desktop never evicts (returns 0).
    pub fn evict_for_space(&self, target_bytes: u64, now_ms: u64) -> Result<u64> {
        if self.profile != Profile::Phone || target_bytes == 0 {
            return Ok(0);
        }
        let conn = lock(&self.db);
        // Per asset: protected if any referencing favorite is kept offline or recently opened.
        let mut st = conn
            .prepare(
                "SELECT f.asset_hash, MAX(f.byte_size),
                        MAX(COALESCE(l.keep_offline, 0)),
                        MAX(COALESCE(l.last_opened, 0)),
                        COALESCE(a.created_here, 0) AND NOT COALESCE(a.peer_verified, 0)
                 FROM favorite f
                   LEFT JOIN favorite_local l ON l.favorite_id = f.id
                   LEFT JOIN asset_local a ON a.hash = f.asset_hash
                 WHERE f.asset_hash IS NOT NULL AND f.purged = 0
                 GROUP BY f.asset_hash",
            )
            .db()?;
        let mut candidates: Vec<(AssetHash, u64, u64)> = Vec::new();
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, Option<i64>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })
            .db()?;
        for row in rows {
            let (h, _size, keep, opened, unreplicated) = row.db()?;
            let Ok(arr) = <[u8; 32]>::try_from(h.as_slice()) else {
                continue;
            };
            let hash = AssetHash(arr);
            if keep != 0
                || unreplicated != 0
                || (opened as u64).saturating_add(RECENT_OPEN_MS) > now_ms
            {
                continue;
            }
            let Some(len) = file_len(&self.paths.asset(&hash)) else {
                continue;
            };
            candidates.push((hash, len, opened as u64));
        }
        drop(st);
        // Least recently opened first, then largest first.
        candidates.sort_by(|a, b| a.2.cmp(&b.2).then(b.1.cmp(&a.1)));
        let mut freed = 0u64;
        for (hash, len, _) in candidates {
            if freed >= target_bytes {
                break;
            }
            if fs::remove_file(self.paths.asset(&hash)).is_ok() {
                freed += len;
                conn.execute(
                    "INSERT INTO asset_local(hash, evicted) VALUES (?1, 1) ON CONFLICT(hash) DO UPDATE SET evicted = 1",
                    [&hash.0[..]],
                )
                .db()?;
            }
        }
        drop(conn);
        if freed > 0 {
            self.emit(CoreEvent::LibraryChanged);
        }
        Ok(freed)
    }

    /// Whether anything still needs this asset: a live or trashed favorite, a conflict copy,
    /// or an in-progress download.
    fn asset_referenced(&self, conn: &Connection, hash: &AssetHash) -> Result<bool> {
        if self.paths.partial(hash).exists() {
            return Ok(true);
        }
        // A file received from another of our devices, until its clip expires.
        if self.history().received_needs(hash)? {
            return Ok(true);
        }
        conn.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM favorite WHERE purged = 0 AND asset_hash = ?1)
                 OR EXISTS(SELECT 1 FROM favorite WHERE purged = 0 AND thumb_hash = ?1)
                 OR EXISTS(SELECT 1 FROM conflict_ref WHERE hash = ?1)",
        )
        .db()?
        .query_row([&hash.0[..]], |r| r.get::<_, i64>(0))
        .db()
        .map(|v| v != 0)
    }

    /// Delete the given assets if nothing references them (caller holds the writer lock).
    pub(crate) fn gc_hashes_locked(
        &self,
        conn: &Connection,
        hashes: &[AssetHash],
    ) -> Result<GcReport> {
        let mut rep = GcReport::default();
        for h in hashes {
            if self.asset_referenced(conn, h)? {
                continue;
            }
            let p = self.paths.asset(h);
            if let Some(len) = file_len(&p) {
                if fs::remove_file(&p).is_ok() {
                    rep.assets_removed += 1;
                    rep.bytes_freed += len;
                }
            }
            conn.execute("DELETE FROM asset_local WHERE hash = ?1", [&h.0[..]])
                .db()?;
        }
        Ok(rep)
    }

    /// Full garbage collection: walk `assets/`, delete unreferenced files and files whose
    /// size does not match the size recorded for them (corrupt).
    pub fn gc_assets(&self) -> Result<GcReport> {
        let conn = lock(&self.db);
        let mut rep = GcReport::default();
        let mut files = Vec::new();
        walk_files(&self.paths.assets, &mut files);
        for p in files {
            let name = p
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let Some(hash) = hash_from_name(&name) else {
                let len = file_len(&p).unwrap_or(0);
                if fs::remove_file(&p).is_ok() {
                    rep.corrupt_removed += 1;
                    rep.bytes_freed += len;
                }
                continue;
            };
            let len = file_len(&p).unwrap_or(0);
            let expected: Option<i64> = conn
                .prepare_cached(
                    "SELECT byte_size FROM favorite WHERE asset_hash = ?1 AND purged = 0 LIMIT 1",
                )
                .db()?
                .query_row([&hash.0[..]], |r| r.get(0))
                .optional()
                .db()?
                .flatten();
            if let Some(exp) = expected {
                if exp as u64 != len {
                    if fs::remove_file(&p).is_ok() {
                        rep.corrupt_removed += 1;
                        rep.bytes_freed += len;
                    }
                    continue;
                }
            }
            if !self.asset_referenced(&conn, &hash)? && fs::remove_file(&p).is_ok() {
                rep.assets_removed += 1;
                rep.bytes_freed += len;
                conn.execute("DELETE FROM asset_local WHERE hash = ?1", [&hash.0[..]])
                    .db()?;
            }
        }
        Ok(rep)
    }

    /// Startup recovery: delete every file in `import-tmp/` (its state is unknown), and
    /// partial downloads that are malformed, already complete, or no longer wanted.
    /// Resumable partial downloads are kept (TC11, TC25).
    pub fn recover(&self) -> Result<RecoveryReport> {
        self.recover_inner(None)
    }

    /// Like [`Store::recover`], but only removes import temp files older than `min_age`
    /// (safe while imports run, used by maintenance).
    pub(crate) fn recover_inner(
        &self,
        min_age: Option<std::time::Duration>,
    ) -> Result<RecoveryReport> {
        let conn = lock(&self.db);
        let mut rep = RecoveryReport::default();
        if let Ok(rd) = fs::read_dir(&self.paths.import_tmp) {
            for e in rd.flatten() {
                let p = e.path();
                if let Some(min) = min_age {
                    let age = e
                        .metadata()
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok());
                    if age.map(|a| a < min).unwrap_or(true) {
                        continue;
                    }
                }
                let ok = if p.is_dir() {
                    fs::remove_dir_all(&p).is_ok()
                } else {
                    fs::remove_file(&p).is_ok()
                };
                if ok {
                    rep.import_temps_removed += 1;
                }
            }
        }
        if let Ok(rd) = fs::read_dir(&self.paths.partial) {
            for e in rd.flatten() {
                let p = e.path();
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let hash = name.strip_suffix(".part").and_then(hash_from_name);
                let keep = match hash {
                    None => false,
                    Some(h) => {
                        !self.paths.asset(&h).is_file()
                            && (conn
                                .query_row(
                                    "SELECT EXISTS(SELECT 1 FROM favorite WHERE purged = 0 AND (asset_hash = ?1 OR thumb_hash = ?1))",
                                    [&h.0[..]],
                                    |r| r.get::<_, i64>(0),
                                )
                                .db()?
                                != 0
                                // A clipboard file still being downloaded (tapped or
                                // automatic): resume it instead of starting over.
                                || self.history().received_needs(&h)?)
                    }
                };
                if keep {
                    rep.partials_kept += 1;
                } else if fs::remove_file(&p).is_ok() {
                    rep.partials_removed += 1;
                }
            }
        }
        Ok(rep)
    }

    /// Bytes of distinct present assets referenced by live favorites, and by trashed-only ones.
    pub(crate) fn asset_usage(&self) -> Result<(u64, u64)> {
        let (live, trash) = self.read(|c| {
            let collect = |sql: &str| -> Result<HashSet<AssetHash>> {
                let mut st = c.prepare(sql).db()?;
                let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0)).db()?;
                let mut out = HashSet::new();
                for r in rows {
                    if let Ok(a) = <[u8; 32]>::try_from(r.db()?.as_slice()) {
                        out.insert(AssetHash(a));
                    }
                }
                Ok(out)
            };
            let live = collect(
                "SELECT asset_hash FROM favorite WHERE deleted_hlc IS NULL AND purged = 0 AND asset_hash IS NOT NULL
                 UNION SELECT thumb_hash FROM favorite WHERE deleted_hlc IS NULL AND purged = 0 AND thumb_hash IS NOT NULL",
            )?;
            let trash = collect(
                "SELECT asset_hash FROM favorite WHERE deleted_hlc IS NOT NULL AND purged = 0 AND asset_hash IS NOT NULL
                 UNION SELECT thumb_hash FROM favorite WHERE deleted_hlc IS NOT NULL AND purged = 0 AND thumb_hash IS NOT NULL",
            )?;
            Ok((live, trash))
        })?;
        let size = |h: &AssetHash| file_len(&self.paths.asset(h)).unwrap_or(0);
        let live_bytes = live.iter().map(size).sum();
        let trash_bytes = trash.iter().filter(|h| !live.contains(h)).map(size).sum();
        Ok((live_bytes, trash_bytes))
    }
}

fn walk_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk_files(&p, out);
        } else {
            out.push(p);
        }
    }
}

impl AssetStore for Store {
    fn presence(&self, hash: &AssetHash) -> Result<AssetPresence> {
        if let Some(size) = file_len(&self.paths.asset(hash)) {
            return Ok(AssetPresence::Full { size });
        }
        if let Some(have) = file_len(&self.paths.partial(hash)) {
            return Ok(AssetPresence::Partial { have });
        }
        // A file copied here, offered to our other devices: served from where it is.
        if let Some(size) = self
            .history()
            .local_file_for(hash)?
            .and_then(|p| file_len(&p))
        {
            return Ok(AssetPresence::Full { size });
        }
        Ok(AssetPresence::Missing)
    }

    fn read_chunk(&self, hash: &AssetHash, offset: u64, len: usize) -> Result<Vec<u8>> {
        let path = if self.paths.asset(hash).is_file() {
            self.paths.asset(hash)
        } else {
            self.history()
                .local_file_for(hash)?
                .ok_or_else(|| CoreError::NotFound(format!("asset {hash}")))?
        };
        let mut f = File::open(path).map_err(|_| CoreError::NotFound(format!("asset {hash}")))?;
        let total = f.metadata().map_err(io_err)?.len();
        if offset > total {
            return Err(CoreError::Invalid("offset past end of file".into()));
        }
        f.seek(SeekFrom::Start(offset)).map_err(io_err)?;
        let want = len.min((total - offset) as usize);
        let mut buf = vec![0u8; want];
        f.read_exact(&mut buf).map_err(io_err)?;
        Ok(buf)
    }

    fn write_chunk(&self, hash: &AssetHash, offset: u64, data: &[u8]) -> Result<()> {
        let _g = lock(&self.partial_lock);
        if self.paths.asset(hash).is_file() {
            return Err(CoreError::Invalid("asset already complete".into()));
        }
        let path = self.paths.partial(hash);
        let have = file_len(&path).unwrap_or(0);
        if offset != have {
            return Err(CoreError::Invalid(format!(
                "chunk offset {offset} but {have} bytes held"
            )));
        }
        let needed = data.len() as u64;
        if self.free_bytes()? < needed {
            return Err(CoreError::NoSpace { needed });
        }
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(io_err)?;
        if let Err(e) = f.write_all(data) {
            // Roll back to the last complete chunk so the next resume offset is right.
            let _ = f.set_len(have);
            return Err(if is_no_space(&e) {
                CoreError::NoSpace { needed }
            } else {
                io_err(e)
            });
        }
        Ok(())
    }

    fn finish(&self, hash: &AssetHash, expected_size: u64) -> Result<bool> {
        let _g = lock(&self.partial_lock);
        let partial = self.paths.partial(hash);
        if !partial.is_file() && expected_size == 0 && !self.paths.asset(hash).is_file() {
            // An empty file: no chunk was written, so there is no partial file yet.
            File::create(&partial).map_err(io_err)?;
        }
        if !partial.is_file() {
            if self.paths.asset(hash).is_file() {
                return Ok(true);
            }
            return Err(CoreError::NotFound(format!("partial {hash}")));
        }
        let (actual, size) = hash_file(&partial)?;
        let ok = actual == *hash && size == expected_size;
        if !ok {
            let _ = fs::remove_file(&partial);
            return Ok(false);
        }
        // Write access: Windows refuses to flush a read-only handle ("Access is denied").
        OpenOptions::new()
            .write(true)
            .open(&partial)
            .and_then(|f| f.sync_all())
            .map_err(io_err)?;
        let unknown = {
            // Under the writer lock so GC cannot interleave.
            let conn = lock(&self.db);
            let dest = self.paths.asset(hash);
            let parent = dest
                .parent()
                .ok_or_else(|| CoreError::Io("bad asset path".into()))?;
            fs::create_dir_all(parent).map_err(io_err)?;
            crate::portable::rename_with_retry(&partial, &dest).map_err(io_err)?;
            fsync_dir(parent)?;
            conn.execute(
                "INSERT INTO asset_local(hash) VALUES (?1) ON CONFLICT(hash) DO UPDATE SET evicted = 0",
                [&hash.0[..]],
            )
            .db()?;
            crate::rows::unknown_files(&conn, &self.device, Some(hash)).unwrap_or_default()
        };
        if !unknown.is_empty() {
            // Best effort: the file is here either way; the next start tries again.
            let _ = self.write(|ctx| ctx.recognize_files(Some(hash)));
        }
        // A tapped clipboard file arrived: its 30 minutes start now.
        self.history().mark_downloaded(hash, lp_model::wall_ms())?;
        self.emit(CoreEvent::LibraryChanged);
        Ok(true)
    }

    fn discard_partial(&self, hash: &AssetHash) -> Result<()> {
        let _g = lock(&self.partial_lock);
        match fs::remove_file(self.paths.partial(hash)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(io_err(e)),
        }
    }

    fn wanted(&self) -> Result<Vec<WantedAsset>> {
        let threshold = if self.profile == Profile::Phone {
            self.phone_threshold()?
        } else {
            u64::MAX
        };
        let rows: Vec<(Vec<u8>, i64, i64)> = self.read(|c| {
            // (hash, size, wanted-by-policy). Thumbnails without a known size are skipped: the size
            // bounds the transfer.
            let sql = match self.profile {
                Profile::Desktop => {
                    "SELECT asset_hash, COALESCE(byte_size, 0), 1 FROM favorite WHERE purged = 0 AND asset_hash IS NOT NULL
                     UNION ALL SELECT thumb_hash, thumb_size, 1 FROM favorite
                       WHERE purged = 0 AND thumb_hash IS NOT NULL AND thumb_size IS NOT NULL"
                }
                Profile::Phone => {
                    "SELECT f.asset_hash, COALESCE(f.byte_size, 0),
                        (f.deleted_hlc IS NULL AND (
                            (COALESCE(f.byte_size, 0) <= ?1 AND COALESCE(a.evicted, 0) = 0)
                            OR COALESCE(l.keep_offline, 0) = 1 OR COALESCE(l.requested, 0) = 1))
                     FROM favorite f
                       LEFT JOIN favorite_local l ON l.favorite_id = f.id
                       LEFT JOIN asset_local a ON a.hash = f.asset_hash
                     WHERE f.purged = 0 AND f.asset_hash IS NOT NULL
                     UNION ALL SELECT thumb_hash, thumb_size, 1 FROM favorite
                       WHERE purged = 0 AND thumb_hash IS NOT NULL AND thumb_size IS NOT NULL"
                }
            };
            let mut st = c.prepare_cached(sql).db()?;
            let mapped = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get(1)?, r.get(2)?));
            let rows = if self.profile == Profile::Phone {
                st.query_map([threshold.min(i64::MAX as u64) as i64], mapped).db()?.collect::<rusqlite::Result<Vec<_>>>()
            } else {
                st.query_map([], mapped).db()?.collect::<rusqlite::Result<Vec<_>>>()
            };
            rows.db()
        })?;
        let mut by_hash: BTreeMap<AssetHash, (u64, bool)> = BTreeMap::new();
        for (h, size, want) in rows {
            let Ok(arr) = <[u8; 32]>::try_from(h.as_slice()) else {
                continue;
            };
            let e = by_hash
                .entry(AssetHash(arr))
                .or_insert((size as u64, false));
            e.0 = e.0.max(size as u64);
            e.1 |= want != 0;
        }
        // Clipboard files the user tapped on this device.
        for (hash, size) in self.history().wanted_files()? {
            let e = by_hash.entry(hash).or_insert((size, true));
            e.1 = true;
        }
        let mut out: Vec<WantedAsset> = by_hash
            .into_iter()
            .filter(|(h, (_, want))| *want && !self.paths.asset(h).is_file())
            .map(|(hash, (size, _))| WantedAsset { hash, size })
            .collect();
        out.sort_by_key(|w| (w.size, w.hash));
        Ok(out)
    }

    fn free_space(&self) -> Result<u64> {
        self.free_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_from_name_accepts_only_64_hex_digits() {
        // Case: file names found while walking assets/ and partial/.
        // Expected: Some(hash) only for exactly 64 hexadecimal digits.
        let hex = "ab".repeat(32);
        assert_eq!(hash_from_name(&hex), Some(AssetHash([0xab; 32])));
        assert_eq!(
            hash_from_name(&hex.to_uppercase()),
            Some(AssetHash([0xab; 32]))
        );
        assert_eq!(hash_from_name(&hex[..63]), None);
        assert_eq!(hash_from_name(&format!("{hex}0")), None);
        assert_eq!(hash_from_name(&format!("{}zz", &hex[..62])), None);
        assert_eq!(hash_from_name(""), None);
        assert_eq!(hash_from_name(".DS_Store"), None);
        assert_eq!(hash_from_name(&format!("{hex}.part")), None);
    }

    #[test]
    fn walk_files_lists_every_regular_file_below_a_directory() {
        // Case: files at depth 0, 2 and 3, an empty sub-directory, and a missing directory.
        // Expected: exactly the three files (directories are not listed); nothing for the missing one.
        let d = tempfile::tempdir().unwrap();
        fs::create_dir_all(d.path().join("ab/cd")).unwrap();
        fs::create_dir_all(d.path().join("ab/ef/gh")).unwrap();
        fs::create_dir_all(d.path().join("empty")).unwrap();
        fs::write(d.path().join("top"), b"1").unwrap();
        fs::write(d.path().join("ab/cd/x"), b"2").unwrap();
        fs::write(d.path().join("ab/ef/gh/y"), b"3").unwrap();
        let mut out = Vec::new();
        walk_files(d.path(), &mut out);
        out.sort();
        let mut want = vec![
            d.path().join("ab/cd/x"),
            d.path().join("ab/ef/gh/y"),
            d.path().join("top"),
        ];
        want.sort();
        assert_eq!(out, want);
        let mut none = Vec::new();
        walk_files(&d.path().join("missing"), &mut none);
        assert_eq!(none, Vec::<PathBuf>::new());
    }
}
