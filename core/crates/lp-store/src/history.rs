//! Clipboard history (`history.sqlite` + `history-cache/`).
//!
//! History is never synced as a whole and never reaches teammates. [`HistoryStore`] has its
//! own connection to `history.sqlite` and no access to the library database, so no history
//! operation can change a favorite (TC04, TC09, TC27). Recent clips are *offered* to this
//! person's other devices (`crate::clips`): text lands in their History, files are downloaded
//! only on tap and the received copy expires. Favoriting a clip is done by [`Store::favorite_from_history`], which
//! reads the clip here and then runs the normal library commit flow.

use crate::assets::{ImportOptions, SaveResult};
use crate::schema;
use crate::util::{
    detect_kind, ext_for_mime, file_len, hash_file, io_err, like_escape, lock, sha256, utc_stamp,
    DbExt,
};
use crate::Store;
use lp_model::{
    wall_ms, AssetHash, ClipOffer, CoreError, CoreEvent, DeviceId, EventSink, FavoriteKind,
    RecordId, Result,
};
use rusqlite::{params, Connection, OptionalExtension, Row};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

/// What was copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipContent {
    Text(String),
    Link(String),
    Code(String),
    /// Image bytes with no file behind them (screenshot); cached under the size cap.
    Image {
        bytes: Vec<u8>,
        mime: String,
    },
    /// A file reference: 0 bytes are copied. `bookmark` is a security-scoped bookmark;
    /// `name_only` (Mac App Store build) records only the name. `byte_size` defaults to the
    /// file's current size when readable.
    File {
        path: PathBuf,
        bookmark: Option<Vec<u8>>,
        name_only: bool,
        byte_size: Option<u64>,
    },
}

/// A clip captured by the platform clipboard monitor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewClip {
    pub content: ClipContent,
    pub source_app: Option<String>,
    /// Defaults to now.
    pub copied_at_ms: Option<u64>,
}

impl NewClip {
    pub fn text(s: &str) -> Self {
        NewClip {
            content: ClipContent::Text(s.to_string()),
            source_app: None,
            copied_at_ms: None,
        }
    }
}

/// How a clip's content is held on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoredAs {
    /// Text in the database.
    Text { bytes: u64 },
    /// File reference (path/bookmark); 0 bytes copied.
    Reference,
    /// Only the file name (App Store build); 0 bytes copied.
    NameOnly,
    /// Temporary copy in `history-cache/`.
    CachedCopy { bytes: u64 },
    /// The cached copy expired or was evicted; metadata only.
    Expired,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryClip {
    pub id: RecordId,
    pub kind: FavoriteKind,
    /// Text, URL or code; the file name for files; empty for pathless images.
    pub text: String,
    pub source_app: Option<String>,
    pub copied_at_ms: u64,
    pub byte_size: Option<u64>,
    pub stored_as: StoredAs,
    pub pinned: bool,
    pub source_missing: bool,
    /// The favorite created from this clip, if any.
    pub favorited_as: Option<RecordId>,
    pub file_path: Option<PathBuf>,
    pub bookmark: Option<Vec<u8>>,
    pub mime: Option<String>,
    /// Cached image file, when present.
    pub cache_path: Option<PathBuf>,
    /// The device it was copied on, when it came from another of this person's devices.
    pub from_device: Option<DeviceId>,
    /// SHA-256 of the file or image (offered to, or downloadable from, our other devices).
    pub asset_hash: Option<AssetHash>,
    /// A received file the user tapped to download.
    pub want: bool,
    /// When a received file finished downloading.
    pub downloaded_at_ms: Option<u64>,
    /// Sent on purpose from another of this person's devices ("Send to …"): kept like a clip
    /// copied here (History limits, not the clipboard window) and never offered on.
    pub sent: bool,
}

/// What happened to one clip in [`Store::save_clips_to_collection`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClipSaveOutcome {
    /// A new favorite in the collection.
    Saved(SaveResult),
    /// It was already a favorite elsewhere and moved into the collection.
    Moved(RecordId),
    /// It was already a favorite in the collection; nothing changed.
    AlreadyThere(RecordId),
    /// An image or file still on another of my devices: download it first.
    NotDownloaded,
    /// The original file is gone (the clip is marked, as for the star).
    SourceMissing,
    /// The clip was removed or expired.
    NotFound,
    /// Anything else (disk full, I/O error…).
    Failed(CoreError),
}

/// Cleanup limits (from settings).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HistoryPolicy {
    /// 0 = keep forever; default 1 (24 hours).
    pub retention_days: u32,
    pub max_entries: usize,
    pub cache_cap_bytes: u64,
    pub cache_max_age_ms: u64,
}

impl Default for HistoryPolicy {
    fn default() -> Self {
        HistoryPolicy {
            retention_days: lp_model::HISTORY_RETENTION_DEFAULT_DAYS,
            max_entries: 10_000,
            cache_cap_bytes: 500 * 1024 * 1024,
            cache_max_age_ms: 7 * DAY_MS,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CleanupReport {
    pub clips_removed: usize,
    pub cache_files_removed: usize,
    pub cache_bytes_freed: u64,
}

/// Clipboard history storage. Never touches `library.sqlite`.
pub struct HistoryStore {
    conn: Mutex<Connection>,
    cache_dir: PathBuf,
    events: Arc<dyn EventSink>,
}

const CLIP_COLS: &str =
    "id, kind, text, file_path, file_bookmark, name_only, file_name, byte_size, mime, cache_name, \
     cache_bytes, source_app, copied_at, pinned, source_missing, favorited_as, origin_device, \
     asset_hash, want, downloaded_at, sent";

fn rid(b: Vec<u8>) -> RecordId {
    RecordId(<[u8; 16]>::try_from(b.as_slice()).unwrap_or_default())
}

/// The newest clip, if it is a file copied on this device that now holds exactly `bytes`. The
/// file itself is read (only when its size matches): if it changed or is gone, the picture is the
/// only copy of these bytes and must get an entry of its own.
fn latest_file_with_bytes(conn: &Connection, bytes: &[u8]) -> Result<Option<Vec<u8>>> {
    let latest: Option<(Vec<u8>, Option<String>, bool)> = conn
        .query_row(
            "SELECT id, file_path, origin_device IS NULL FROM clip
             ORDER BY copied_at DESC, rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .db()?;
    let Some((id, Some(path), true)) = latest else {
        return Ok(None);
    };
    let path = PathBuf::from(path);
    if file_len(&path) != Some(bytes.len() as u64) {
        return Ok(None);
    }
    Ok(match hash_file(&path) {
        Ok((h, _)) if h == sha256(bytes) => Some(id),
        _ => None,
    })
}

impl HistoryStore {
    pub(crate) fn open(db: &Path, cache_dir: PathBuf, events: Arc<dyn EventSink>) -> Result<Self> {
        let mut conn = schema::open_conn(db)?;
        schema::migrate(&mut conn, schema::HISTORY_MIGRATIONS)?;
        fs::create_dir_all(&cache_dir).map_err(io_err)?;
        Ok(HistoryStore {
            conn: Mutex::new(conn),
            cache_dir,
            events,
        })
    }

    fn clip_from_row(&self, r: &Row<'_>) -> rusqlite::Result<HistoryClip> {
        let kind = FavoriteKind::parse(&r.get::<_, String>(1)?).unwrap_or(FavoriteKind::Text);
        let text: Option<String> = r.get(2)?;
        let file_path: Option<String> = r.get(3)?;
        let name_only = r.get::<_, i64>(5)? != 0;
        let file_name: Option<String> = r.get(6)?;
        let byte_size: Option<i64> = r.get(7)?;
        let cache_name: Option<String> = r.get(9)?;
        let cache_bytes: i64 = r.get(10)?;
        let cache_path = cache_name
            .map(|n| self.cache_dir.join(n))
            .filter(|p| p.is_file());
        let stored_as = if kind.is_textual() {
            StoredAs::Text {
                bytes: text.as_ref().map(|t| t.len() as u64).unwrap_or(0),
            }
        } else if file_path.is_some() {
            StoredAs::Reference
        } else if name_only {
            StoredAs::NameOnly
        } else if cache_path.is_some() {
            StoredAs::CachedCopy {
                bytes: cache_bytes as u64,
            }
        } else {
            StoredAs::Expired
        };
        let text = if kind.is_textual() {
            text.unwrap_or_default()
        } else {
            file_name.unwrap_or_default()
        };
        Ok(HistoryClip {
            id: rid(r.get(0)?),
            kind,
            text,
            source_app: r.get(11)?,
            copied_at_ms: r.get::<_, i64>(12)? as u64,
            byte_size: byte_size.map(|b| b as u64),
            stored_as,
            pinned: r.get::<_, i64>(13)? != 0,
            source_missing: r.get::<_, i64>(14)? != 0,
            favorited_as: r.get::<_, Option<Vec<u8>>>(15)?.map(rid),
            file_path: file_path.map(PathBuf::from),
            bookmark: r.get(4)?,
            mime: r.get(8)?,
            cache_path,
            from_device: r
                .get::<_, Option<Vec<u8>>>(16)?
                .and_then(|b| <[u8; 16]>::try_from(b.as_slice()).ok())
                .map(DeviceId),
            asset_hash: r
                .get::<_, Option<Vec<u8>>>(17)?
                .and_then(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
                .map(AssetHash),
            want: r.get::<_, i64>(18)? != 0,
            downloaded_at_ms: r.get::<_, Option<i64>>(19)?.map(|v| v as u64),
            sent: r.get::<_, i64>(20)? != 0,
        })
    }

    fn changed(&self) {
        self.events.emit(CoreEvent::HistoryChanged);
    }

    pub(crate) fn notify_changed(&self) {
        self.changed();
    }

    /// Record a clip. Returns the new clip id, or `None` if it repeats the latest clip (whose
    /// time is updated instead). Cleanup limits from `policy` are applied afterwards.
    ///
    /// A picture with exactly the bytes of the file copied just before it is a repeat too: a
    /// picture file copied on the Mac goes onto the iPhone's clipboard, and from iPhone apps
    /// that don't keep it there Universal Clipboard hands it back as bare image data. The entry
    /// with the file's name stays.
    pub fn record(&self, clip: NewClip, policy: &HistoryPolicy) -> Result<Option<RecordId>> {
        let now = clip.copied_at_ms.unwrap_or_else(wall_ms);
        let (kind, key_material): (FavoriteKind, Vec<u8>) = match &clip.content {
            ClipContent::Text(t) => (
                FavoriteKind::Text,
                [b"t:".as_slice(), t.as_bytes()].concat(),
            ),
            ClipContent::Link(t) => (
                FavoriteKind::Link,
                [b"l:".as_slice(), t.as_bytes()].concat(),
            ),
            ClipContent::Code(t) => (
                FavoriteKind::Code,
                [b"c:".as_slice(), t.as_bytes()].concat(),
            ),
            ClipContent::Image { bytes, .. } => (
                FavoriteKind::Image,
                [b"i:".as_slice(), &sha256(bytes).0].concat(),
            ),
            ClipContent::File { path, .. } => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (
                    detect_kind(&name).0,
                    [b"f:".as_slice(), path.to_string_lossy().as_bytes()].concat(),
                )
            }
        };
        if let ClipContent::Text(t) | ClipContent::Link(t) | ClipContent::Code(t) = &clip.content {
            if t.is_empty() {
                return Err(CoreError::Invalid("empty clip".into()));
            }
        }
        let key = sha256(&key_material).0.to_vec();
        let conn = lock(&self.conn);
        let latest: Option<(Vec<u8>, Vec<u8>, Option<String>)> = conn
            .query_row(
                "SELECT id, content_key, cache_name FROM clip ORDER BY copied_at DESC, rowid DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .db()?;
        if let Some((id, k, cache_name)) = latest {
            if k == key {
                conn.execute(
                    "UPDATE clip SET copied_at = MAX(copied_at, ?2), source_app = COALESCE(?3, source_app) WHERE id = ?1",
                    params![id, now as i64, clip.source_app],
                )
                .db()?;
                // The content was just copied again, so it is available again: an earlier
                // "source missing" mark or an expired cached copy must not outlive this copy
                // (the apps refuse to star or copy a clip that is marked missing).
                let mut recached = false;
                match &clip.content {
                    ClipContent::File { .. } => {
                        conn.execute("UPDATE clip SET source_missing = 0 WHERE id = ?1", [&id])
                            .db()?;
                    }
                    ClipContent::Image { bytes, mime }
                        if (bytes.len() as u64) <= policy.cache_cap_bytes
                            && !cache_name.is_some_and(|n| self.cache_dir.join(n).is_file()) =>
                    {
                        let name = format!("{}.{}", rid(id.clone()).to_hex(), ext_for_mime(mime));
                        let path = self.cache_dir.join(&name);
                        match fs::File::create(&path).and_then(|mut f| f.write_all(bytes)) {
                            Ok(()) => {
                                conn.execute(
                                    "UPDATE clip SET cache_name = ?2, cache_bytes = ?3, cached_at = ?4, source_missing = 0 WHERE id = ?1",
                                    params![id, name, bytes.len() as i64, now as i64],
                                )
                                .db()?;
                                recached = true;
                            }
                            Err(_) => {
                                let _ = fs::remove_file(&path);
                            }
                        }
                    }
                    _ => {}
                }
                drop(conn);
                if recached {
                    // The new cached copy counts against the cache cap like any other.
                    self.cleanup(policy, now)?;
                }
                self.changed();
                return Ok(None);
            }
        }

        if let ClipContent::Image { bytes, .. } = &clip.content {
            if let Some(id) = latest_file_with_bytes(&conn, bytes)? {
                // The app in front when the picture came back is not where it was copied.
                conn.execute(
                    "UPDATE clip SET copied_at = MAX(copied_at, ?2) WHERE id = ?1",
                    params![id, now as i64],
                )
                .db()?;
                drop(conn);
                self.changed();
                return Ok(None);
            }
        }

        let id = RecordId::new();
        let mut text = None;
        let mut file_path = None;
        let mut bookmark = None;
        let mut name_only = false;
        let mut file_name = None;
        let byte_size: Option<u64>;
        let mut mime = None;
        let mut cache_name = None;
        let mut cache_bytes = 0u64;
        let mut source_missing = false;
        match clip.content {
            ClipContent::Text(t) | ClipContent::Link(t) | ClipContent::Code(t) => {
                byte_size = Some(t.len() as u64);
                text = Some(t);
            }
            ClipContent::Image { bytes, mime: m } => {
                byte_size = Some(bytes.len() as u64);
                if (bytes.len() as u64) <= policy.cache_cap_bytes {
                    let name = format!("{}.{}", id.to_hex(), ext_for_mime(&m));
                    let path = self.cache_dir.join(&name);
                    let w = fs::File::create(&path).and_then(|mut f| f.write_all(&bytes));
                    match w {
                        Ok(()) => {
                            cache_name = Some(name);
                            cache_bytes = bytes.len() as u64;
                        }
                        Err(_) => {
                            let _ = fs::remove_file(&path);
                            source_missing = true;
                        }
                    }
                } else {
                    source_missing = true;
                }
                mime = Some(m);
            }
            ClipContent::File {
                path,
                bookmark: bm,
                name_only: no,
                byte_size: bs,
            } => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                mime = Some(detect_kind(&name).1.to_string());
                file_name = Some(name);
                name_only = no;
                byte_size = bs.or_else(|| if no { None } else { file_len(&path) });
                if !no {
                    file_path = Some(path.to_string_lossy().into_owned());
                    bookmark = bm;
                }
            }
        }
        conn.execute(
            "INSERT INTO clip(id, kind, text, file_path, file_bookmark, name_only, file_name, byte_size, mime,
               cache_name, cache_bytes, cached_at, source_app, copied_at, pinned, source_missing, content_key)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, 0, ?15, ?16)",
            params![
                &id.0[..],
                kind.as_str(),
                text,
                file_path,
                bookmark,
                name_only as i64,
                file_name,
                byte_size.map(|b| b as i64),
                mime,
                cache_name,
                cache_bytes as i64,
                cache_name.as_ref().map(|_| now as i64),
                clip.source_app,
                now as i64,
                source_missing as i64,
                key,
            ],
        )
        .db()?;
        drop(conn);
        self.cleanup(policy, now)?;
        self.changed();
        Ok(Some(id))
    }

    // ---- clipboard sharing with this person's other devices (see `crate::clips`) ----

    /// Clips copied at or after `since_ms`, newest first.
    pub(crate) fn clips_since(&self, since_ms: u64) -> Result<Vec<HistoryClip>> {
        let conn = lock(&self.conn);
        let sql = format!(
            "SELECT {CLIP_COLS} FROM clip WHERE copied_at >= ?1 ORDER BY copied_at DESC LIMIT 500"
        );
        let mut st = conn.prepare(&sql).db()?;
        let rows = st
            .query_map([since_ms as i64], |r| self.clip_from_row(r))
            .db()?;
        rows.collect::<rusqlite::Result<Vec<_>>>().db()
    }

    /// Remember the hash and size of a clip's file (computed when it is first offered).
    pub(crate) fn set_hash(&self, id: &RecordId, hash: &AssetHash, size: u64) -> Result<()> {
        let conn = lock(&self.conn);
        conn.execute(
            "UPDATE clip SET asset_hash = ?2, byte_size = ?3 WHERE id = ?1",
            params![&id.0[..], &hash.0[..], size as i64],
        )
        .db()?;
        Ok(())
    }

    /// Store a clip offered by another of our devices. `false` if it is already here.
    pub(crate) fn insert_received(&self, o: &ClipOffer) -> Result<bool> {
        let conn = lock(&self.conn);
        let key = sha256(&[b"r:".as_slice(), &o.id.0].concat()).0.to_vec();
        let textual = o.kind.is_textual();
        let n = conn
            .execute(
                "INSERT OR IGNORE INTO clip(id, kind, text, file_name, byte_size, mime, cache_bytes,
                   copied_at, pinned, source_missing, content_key, origin_device, asset_hash, thumb)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, 0, 0, ?8, ?9, ?10, ?11)",
                params![
                    &o.id.0[..],
                    o.kind.as_str(),
                    if textual { o.text.clone() } else { None },
                    if textual { None } else { o.file_name.clone() },
                    o.size.map(|v| v as i64),
                    o.mime,
                    o.copied_at_ms as i64,
                    key,
                    &o.origin.0[..],
                    o.hash.map(|h| h.0.to_vec()),
                    thumb_ok(o.thumb.as_deref()),
                ],
            )
            .db()?;
        if n > 0 {
            return Ok(true);
        }
        // Already here: the preview may have come later than the offer.
        let Some(t) = thumb_ok(o.thumb.as_deref()) else {
            return Ok(false);
        };
        let n = conn
            .execute(
                "UPDATE clip SET thumb = ?2 WHERE id = ?1 AND thumb IS NULL AND origin_device IS NOT NULL",
                params![&o.id.0[..], t],
            )
            .db()?;
        Ok(n > 0)
    }

    /// An item another of this person's devices sent here ("Send to …"): text in the row, a
    /// file already in the asset store under `hash`. Always a new clip (never merged with the
    /// latest one), counted as downloaded now.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn insert_sent(
        &self,
        from: &DeviceId,
        kind: FavoriteKind,
        text: Option<&str>,
        file_name: Option<&str>,
        mime: Option<&str>,
        size: Option<u64>,
        hash: Option<&AssetHash>,
        thumb: Option<&[u8]>,
        now_ms: u64,
    ) -> Result<RecordId> {
        let id = RecordId::new();
        let key = sha256(&[b"s:".as_slice(), &id.0].concat()).0.to_vec();
        let textual = kind.is_textual();
        let conn = lock(&self.conn);
        conn.execute(
            "INSERT INTO clip(id, kind, text, file_name, byte_size, mime, cache_bytes, copied_at,
               pinned, source_missing, content_key, origin_device, asset_hash, want, downloaded_at,
               thumb, sent)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0, ?7, 0, 0, ?8, ?9, ?10, 0, ?11, ?12, 1)",
            params![
                &id.0[..],
                kind.as_str(),
                if textual { text } else { None },
                if textual { None } else { file_name },
                size.map(|v| v as i64),
                mime,
                now_ms as i64,
                key,
                &from.0[..],
                hash.map(|h| h.0.to_vec()),
                if textual { None } else { Some(now_ms as i64) },
                thumb_ok(thumb),
            ],
        )
        .db()?;
        Ok(id)
    }

    /// Store the preview of an image or file clip (made by the app). Too big ones are ignored.
    pub fn set_thumb(&self, id: &RecordId, thumb: &[u8]) -> Result<()> {
        let Some(t) = thumb_ok(Some(thumb)) else {
            return Err(CoreError::Invalid("preview too large".into()));
        };
        let conn = lock(&self.conn);
        conn.execute(
            "UPDATE clip SET thumb = ?2 WHERE id = ?1",
            params![&id.0[..], t],
        )
        .db()?;
        drop(conn);
        self.changed();
        Ok(())
    }

    /// The preview of a clip, if there is one.
    pub fn thumb(&self, id: &RecordId) -> Result<Option<Vec<u8>>> {
        let conn = lock(&self.conn);
        conn.query_row("SELECT thumb FROM clip WHERE id = ?1", [&id.0[..]], |r| {
            r.get::<_, Option<Vec<u8>>>(0)
        })
        .optional()
        .db()
        .map(Option::flatten)
    }

    /// The user tapped a received file: download it.
    pub(crate) fn request_download(&self, id: &RecordId) -> Result<HistoryClip> {
        let clip = self.get(id)?;
        if clip.from_device.is_none() || clip.asset_hash.is_none() {
            return Err(CoreError::Invalid("not a file from another device".into()));
        }
        let conn = lock(&self.conn);
        conn.execute("UPDATE clip SET want = 1 WHERE id = ?1", [&id.0[..]])
            .db()?;
        drop(conn);
        self.changed();
        Ok(clip)
    }

    /// Received files to download (automatic download, `crate::clip_auto`): one change event.
    pub(crate) fn set_want(&self, ids: &[RecordId]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let conn = lock(&self.conn);
        for id in ids {
            conn.execute(
                "UPDATE clip SET want = 1 WHERE id = ?1 AND origin_device IS NOT NULL AND asset_hash IS NOT NULL",
                [&id.0[..]],
            )
            .db()?;
        }
        drop(conn);
        self.changed();
        Ok(())
    }

    /// A received file arrived (verified).
    pub(crate) fn mark_downloaded(&self, hash: &AssetHash, now_ms: u64) -> Result<bool> {
        let conn = lock(&self.conn);
        let n = conn
            .execute(
                "UPDATE clip SET downloaded_at = ?2
                 WHERE asset_hash = ?1 AND origin_device IS NOT NULL AND downloaded_at IS NULL",
                params![&hash.0[..], now_ms as i64],
            )
            .db()?;
        drop(conn);
        if n > 0 {
            self.changed();
        }
        Ok(n > 0)
    }

    /// Delete received files (and offers of them) older than `ttl_ms`: counted from the
    /// download when there was one, else from the copy. Text clips follow the normal History
    /// limits. Returns the hashes whose files may now be released.
    pub(crate) fn expire_received(&self, now_ms: u64, ttl_ms: u64) -> Result<Vec<AssetHash>> {
        let conn = lock(&self.conn);
        let cutoff = now_ms.saturating_sub(ttl_ms) as i64;
        let cond = "origin_device IS NOT NULL AND asset_hash IS NOT NULL AND pinned = 0 AND sent = 0 AND
             ((downloaded_at IS NULL AND copied_at < ?1) OR (downloaded_at IS NOT NULL AND downloaded_at < ?1))";
        let hashes: Vec<Vec<u8>> = {
            let mut st = conn
                .prepare(&format!("SELECT asset_hash FROM clip WHERE {cond}"))
                .db()?;
            let r = st
                .query_map([cutoff], |r| r.get(0))
                .db()?
                .collect::<rusqlite::Result<_>>()
                .db()?;
            r
        };
        let n = conn
            .execute(&format!("DELETE FROM clip WHERE {cond}"), [cutoff])
            .db()?;
        drop(conn);
        if n > 0 {
            self.changed();
        }
        Ok(hashes
            .into_iter()
            .filter_map(|b| <[u8; 32]>::try_from(b.as_slice()).ok().map(AssetHash))
            .collect())
    }

    /// Received files the user tapped and that have not arrived yet: (hash, size).
    pub(crate) fn wanted_files(&self) -> Result<Vec<(AssetHash, u64)>> {
        let conn = lock(&self.conn);
        let mut st = conn
            .prepare(
                "SELECT asset_hash, COALESCE(byte_size, 0) FROM clip
                 WHERE origin_device IS NOT NULL AND want = 1 AND downloaded_at IS NULL
                   AND asset_hash IS NOT NULL",
            )
            .db()?;
        let rows = st
            .query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))
            .db()?;
        let mut out = Vec::new();
        for r in rows {
            let (h, n) = r.db()?;
            if let Ok(a) = <[u8; 32]>::try_from(h.as_slice()) {
                out.push((AssetHash(a), n.max(0) as u64));
            }
        }
        Ok(out)
    }

    /// Whether some clip here (copied here or received) has this file.
    pub(crate) fn holds_hash(&self, hash: &AssetHash) -> Result<bool> {
        let conn = lock(&self.conn);
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM clip WHERE asset_hash = ?1)",
            [&hash.0[..]],
            |r| r.get::<_, i64>(0),
        )
        .db()
        .map(|v| v != 0)
    }

    /// Whether a received clip still needs this file (wanted or downloaded, not expired).
    pub(crate) fn received_needs(&self, hash: &AssetHash) -> Result<bool> {
        let conn = lock(&self.conn);
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM clip WHERE asset_hash = ?1 AND origin_device IS NOT NULL
               AND (want = 1 OR downloaded_at IS NOT NULL))",
            [&hash.0[..]],
            |r| r.get::<_, i64>(0),
        )
        .db()
        .map(|v| v != 0)
    }

    /// The file behind a clip copied on this device with this hash (to serve it).
    pub(crate) fn local_file_for(&self, hash: &AssetHash) -> Result<Option<PathBuf>> {
        let conn = lock(&self.conn);
        let row: Option<(Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT file_path, cache_name FROM clip
                 WHERE asset_hash = ?1 AND origin_device IS NULL ORDER BY copied_at DESC LIMIT 1",
                [&hash.0[..]],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .db()?;
        Ok(row.and_then(|(path, cache)| {
            path.map(PathBuf::from)
                .or_else(|| cache.map(|c| self.cache_dir.join(c)))
                .filter(|p| p.is_file())
        }))
    }

    /// History, pinned first then newest. `search` filters by text / file name (substring).
    pub fn list(&self, search: &str, offset: usize, limit: usize) -> Result<Vec<HistoryClip>> {
        let conn = lock(&self.conn);
        // NUL characters would cut the LIKE pattern short; ignore them (as favorites search does).
        let pattern = format!("%{}%", like_escape(search.replace('\0', "").trim()));
        let sql = format!(
            "SELECT {CLIP_COLS} FROM clip
             WHERE (?1 = '%%' OR text LIKE ?1 ESCAPE '\\' OR file_name LIKE ?1 ESCAPE '\\')
             ORDER BY pinned DESC, copied_at DESC, rowid DESC LIMIT ?2 OFFSET ?3"
        );
        let mut st = conn.prepare_cached(&sql).db()?;
        let rows = st
            .query_map(
                // Clamped so a huge value never wraps to a negative (= unlimited / no) one.
                params![
                    pattern,
                    limit.min(i64::MAX as usize) as i64,
                    offset.min(i64::MAX as usize) as i64
                ],
                |r| self.clip_from_row(r),
            )
            .db()?;
        rows.collect::<rusqlite::Result<Vec<_>>>().db()
    }

    pub fn get(&self, id: &RecordId) -> Result<HistoryClip> {
        let conn = lock(&self.conn);
        conn.query_row(
            &format!("SELECT {CLIP_COLS} FROM clip WHERE id = ?1"),
            [&id.0[..]],
            |r| self.clip_from_row(r),
        )
        .optional()
        .db()?
        .ok_or_else(|| CoreError::NotFound(format!("clip {id}")))
    }

    pub fn count(&self) -> Result<u64> {
        let conn = lock(&self.conn);
        conn.query_row("SELECT COUNT(*) FROM clip", [], |r| r.get::<_, i64>(0))
            .db()
            .map(|n| n as u64)
    }

    /// Pin a clip (local ordering and retention only; never synced).
    pub fn set_pinned(&self, id: &RecordId, pinned: bool) -> Result<()> {
        let n = lock(&self.conn)
            .execute(
                "UPDATE clip SET pinned = ?2 WHERE id = ?1",
                params![&id.0[..], pinned as i64],
            )
            .db()?;
        if n == 0 {
            return Err(CoreError::NotFound(format!("clip {id}")));
        }
        self.changed();
        Ok(())
    }

    /// Mark (or clear) "source unavailable" on a file clip.
    pub fn mark_source_missing(&self, id: &RecordId, missing: bool) -> Result<()> {
        lock(&self.conn)
            .execute(
                "UPDATE clip SET source_missing = ?2 WHERE id = ?1",
                params![&id.0[..], missing as i64],
            )
            .db()?;
        self.changed();
        Ok(())
    }

    pub(crate) fn mark_favorited(&self, id: &RecordId, favorite: &RecordId) -> Result<()> {
        lock(&self.conn)
            .execute(
                "UPDATE clip SET favorited_as = ?2 WHERE id = ?1",
                params![&id.0[..], &favorite.0[..]],
            )
            .db()?;
        self.changed();
        Ok(())
    }

    fn delete_where(
        &self,
        conn: &Connection,
        filter: &str,
        args: &[&dyn rusqlite::ToSql],
    ) -> Result<CleanupReport> {
        let mut rep = CleanupReport::default();
        let names: Vec<(Vec<u8>, Option<String>)> = {
            let mut st = conn
                .prepare(&format!("SELECT id, cache_name FROM clip WHERE {filter}"))
                .db()?;
            let rows = st.query_map(args, |r| Ok((r.get(0)?, r.get(1)?))).db()?;
            rows.collect::<rusqlite::Result<_>>().db()?
        };
        for (id, cache) in names {
            if let Some(n) = cache {
                rep.cache_bytes_freed += self.remove_cache_file(&n);
                rep.cache_files_removed += 1;
            }
            conn.execute("DELETE FROM clip WHERE id = ?1", [id]).db()?;
            rep.clips_removed += 1;
        }
        Ok(rep)
    }

    fn remove_cache_file(&self, name: &str) -> u64 {
        // Only plain names inside the cache directory.
        if name.contains('/') || name.contains("..") {
            return 0;
        }
        let p = self.cache_dir.join(name);
        let len = file_len(&p).unwrap_or(0);
        let _ = fs::remove_file(&p);
        len
    }

    /// Remove clips (and their cached copies).
    pub fn remove(&self, ids: &[RecordId]) -> Result<usize> {
        let conn = lock(&self.conn);
        let mut n = 0;
        for id in ids {
            n += self
                .delete_where(&conn, "id = ?1", &[&&id.0[..]])?
                .clips_removed;
        }
        drop(conn);
        self.changed();
        Ok(n)
    }

    /// Clear history. Pinned clips stay.
    pub fn clear(&self) -> Result<usize> {
        let conn = lock(&self.conn);
        let rep = self.delete_where(&conn, "pinned = 0", &[])?;
        drop(conn);
        self.changed();
        Ok(rep.clips_removed)
    }

    /// Bytes held in `history-cache/`.
    pub fn cache_bytes(&self) -> u64 {
        crate::util::dir_size(&self.cache_dir)
    }

    /// Apply the cleanup policy: retention (unpinned), entry count (oldest unpinned first),
    /// cache age and cache size cap (cached copies of pinned clips may expire; their metadata
    /// stays), and orphaned cache files. Touches only `history.sqlite` and `history-cache/`.
    pub fn cleanup(&self, policy: &HistoryPolicy, now_ms: u64) -> Result<CleanupReport> {
        let conn = lock(&self.conn);
        let mut rep = CleanupReport::default();
        let merge = |rep: &mut CleanupReport, r: CleanupReport| {
            rep.clips_removed += r.clips_removed;
            rep.cache_files_removed += r.cache_files_removed;
            rep.cache_bytes_freed += r.cache_bytes_freed;
        };
        if policy.retention_days > 0 {
            let cutoff = now_ms.saturating_sub(policy.retention_days as u64 * DAY_MS) as i64;
            let r = self.delete_where(&conn, "pinned = 0 AND copied_at < ?1", &[&cutoff])?;
            merge(&mut rep, r);
        }
        let total: i64 = conn
            .query_row("SELECT COUNT(*) FROM clip", [], |r| r.get(0))
            .db()?;
        if total as usize > policy.max_entries {
            let excess = total - policy.max_entries as i64;
            let r = self.delete_where(
                &conn,
                "id IN (SELECT id FROM clip WHERE pinned = 0 ORDER BY copied_at ASC LIMIT ?1)",
                &[&excess],
            )?;
            merge(&mut rep, r);
        }
        // Cache age.
        let age_cutoff = now_ms.saturating_sub(policy.cache_max_age_ms) as i64;
        let expired: Vec<(Vec<u8>, String)> = {
            let mut st = conn
                .prepare("SELECT id, cache_name FROM clip WHERE cache_name IS NOT NULL AND cached_at < ?1")
                .db()?;
            let rows = st
                .query_map([age_cutoff], |r| Ok((r.get(0)?, r.get(1)?)))
                .db()?;
            rows.collect::<rusqlite::Result<_>>().db()?
        };
        for (id, name) in expired {
            rep.cache_bytes_freed += self.remove_cache_file(&name);
            rep.cache_files_removed += 1;
            conn.execute(
                "UPDATE clip SET cache_name = NULL, cache_bytes = 0 WHERE id = ?1",
                [id],
            )
            .db()?;
        }
        // Cache cap, oldest first.
        let mut cached: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(cache_bytes), 0) FROM clip WHERE cache_name IS NOT NULL",
                [],
                |r| r.get(0),
            )
            .db()?;
        if cached as u64 > policy.cache_cap_bytes {
            let list: Vec<(Vec<u8>, String, i64)> = {
                let mut st = conn
                    .prepare("SELECT id, cache_name, cache_bytes FROM clip WHERE cache_name IS NOT NULL ORDER BY cached_at ASC")
                    .db()?;
                let rows = st
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .db()?;
                rows.collect::<rusqlite::Result<_>>().db()?
            };
            for (id, name, bytes) in list {
                if cached as u64 <= policy.cache_cap_bytes {
                    break;
                }
                rep.cache_bytes_freed += self.remove_cache_file(&name);
                rep.cache_files_removed += 1;
                cached -= bytes;
                conn.execute(
                    "UPDATE clip SET cache_name = NULL, cache_bytes = 0 WHERE id = ?1",
                    [id],
                )
                .db()?;
            }
        }
        // Orphaned cache files (e.g. after a crash between write and insert).
        let known: std::collections::HashSet<String> = {
            let mut st = conn
                .prepare("SELECT cache_name FROM clip WHERE cache_name IS NOT NULL")
                .db()?;
            let rows = st.query_map([], |r| r.get::<_, String>(0)).db()?;
            rows.collect::<rusqlite::Result<_>>().db()?
        };
        if let Ok(rd) = fs::read_dir(&self.cache_dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !known.contains(&name) {
                    rep.cache_bytes_freed += self.remove_cache_file(&name);
                    rep.cache_files_removed += 1;
                }
            }
        }
        drop(conn);
        if rep.clips_removed > 0 || rep.cache_files_removed > 0 {
            self.changed();
        }
        Ok(rep)
    }
}

impl Store {
    /// Current history policy from settings.
    pub fn history_policy(&self) -> Result<HistoryPolicy> {
        let s = self.settings()?;
        let mut p = HistoryPolicy {
            retention_days: s.history_retention_days,
            cache_cap_bytes: s.history_cache_limit_mb.saturating_mul(1024 * 1024),
            ..HistoryPolicy::default()
        };
        if let Some(n) = self
            .get_setting("history.max_entries")?
            .and_then(|v| v.as_u64())
        {
            p.max_entries = n as usize;
        }
        if let Some(d) = self
            .get_setting("history.cache_max_age_days")?
            .and_then(|v| v.as_u64())
        {
            p.cache_max_age_ms = d.saturating_mul(DAY_MS);
        }
        Ok(p)
    }

    /// Record a clip with the current settings. Returns `None` for a consecutive duplicate,
    /// when history is turned off, or when the source app is in the exclusion list.
    pub fn record_clip(&self, clip: NewClip) -> Result<Option<RecordId>> {
        let settings = self.settings()?;
        if !settings.history_enabled {
            return Ok(None);
        }
        if clip
            .source_app
            .as_ref()
            .is_some_and(|a| settings.excluded_apps.contains(a))
        {
            return Ok(None);
        }
        let policy = self.history_policy()?;
        self.history.record(clip, &policy)
    }

    /// Save a history clip as a favorite (the normal commit flow) and mark the clip.
    ///
    /// Text kinds become text favorites; a cached image is imported; a file is imported from
    /// `resolved_path` (the app resolves bookmarks) or the recorded path. If the source is
    /// gone, the clip is marked and `SourceMissing` is returned; nothing is created (TC05).
    pub fn favorite_from_history(
        &self,
        clip_id: &RecordId,
        resolved_path: Option<PathBuf>,
    ) -> Result<SaveResult> {
        let clip = self.history.get(clip_id)?;
        if let Some(fav) = clip.favorited_as {
            if let Some(rec) = self.favorite_record(&fav)? {
                if rec.is_live() {
                    return Ok(SaveResult {
                        favorite_id: fav,
                        already_in: None,
                    });
                }
            }
        }
        self.save_clip_as_new_favorite(clip, resolved_path, None)
    }

    /// Whether a clip is an image or file still on another of my devices (offered, not
    /// downloaded here yet): it can't be saved until it is here.
    fn clip_not_downloaded(&self, clip: &HistoryClip, resolved_path: &Option<PathBuf>) -> bool {
        match (clip.from_device, clip.asset_hash) {
            (Some(_), Some(h)) if !clip.kind.is_textual() && resolved_path.is_none() => {
                !self.paths.asset(&h).is_file()
            }
            _ => false,
        }
    }

    /// Save History clips into one collection ("Save to collection…", one clip or a
    /// selection). `collection`: `None` = Unsorted; a Team collection shares the new favorites
    /// with the team. Each clip gets its own outcome, in the order given (a repeated id is
    /// handled once, at its first place); one clip that can't be saved never stops the others:
    ///
    /// - not a favorite yet → a new favorite in `collection` (`Saved`);
    /// - already a live favorite elsewhere → that favorite moves into `collection` (`Moved`),
    ///   like "Move to" in Favorites; already in it → `AlreadyThere`, nothing changes;
    /// - an image or file still on another of my devices → `NotDownloaded` (download it first;
    ///   the clip is not marked as missing);
    /// - the original file is gone → `SourceMissing` (the clip is marked, as for the star);
    /// - the clip was removed or expired → `NotFound`.
    ///
    /// The whole call fails (nothing saved) only when `collection` doesn't exist or was
    /// deleted. `resolved`: file paths the app resolved from bookmarks, by clip id.
    pub fn save_clips_to_collection(
        &self,
        clip_ids: &[RecordId],
        resolved: &[(RecordId, PathBuf)],
        collection: Option<RecordId>,
    ) -> Result<Vec<(RecordId, ClipSaveOutcome)>> {
        if let Some(cid) = collection {
            match self.collection_record(&cid)? {
                Some(c) if c.deleted.value.is_none() && !c.hidden => {}
                _ => return Err(CoreError::NotFound(format!("collection {cid}"))),
            }
        }
        let mut out: Vec<(RecordId, ClipSaveOutcome)> = Vec::with_capacity(clip_ids.len());
        for id in clip_ids {
            if out.iter().any(|(done, _)| done == id) {
                continue;
            }
            let path = resolved
                .iter()
                .find(|(c, _)| c == id)
                .map(|(_, p)| p.clone());
            let outcome = match self.save_clip_into(id, path, collection) {
                Ok(o) => o,
                Err(CoreError::SourceMissing) => ClipSaveOutcome::SourceMissing,
                Err(CoreError::NotFound(_)) => ClipSaveOutcome::NotFound,
                Err(e) => ClipSaveOutcome::Failed(e),
            };
            out.push((*id, outcome));
        }
        Ok(out)
    }

    fn save_clip_into(
        &self,
        clip_id: &RecordId,
        resolved_path: Option<PathBuf>,
        collection: Option<RecordId>,
    ) -> Result<ClipSaveOutcome> {
        let clip = self.history.get(clip_id)?;
        if let Some(fav) = clip.favorited_as {
            if let Some(rec) = self.favorite_record(&fav)? {
                if rec.is_live() {
                    let team_now = crate::rows::is_team(&rec.visibility);
                    let team_there = match collection {
                        Some(c) => self
                            .collection_record(&c)?
                            .is_some_and(|c| crate::rows::is_team(&c.visibility)),
                        None => false,
                    };
                    if rec.collection.value == collection && team_now == team_there {
                        return Ok(ClipSaveOutcome::AlreadyThere(fav));
                    }
                    self.move_to(&[fav], collection)?;
                    self.history.notify_changed();
                    return Ok(ClipSaveOutcome::Moved(fav));
                }
            }
        }
        if self.clip_not_downloaded(&clip, &resolved_path) {
            return Ok(ClipSaveOutcome::NotDownloaded);
        }
        Ok(ClipSaveOutcome::Saved(self.save_clip_as_new_favorite(
            clip,
            resolved_path,
            collection,
        )?))
    }

    /// Remove the favorite a History clip was saved as (the star turned off): it goes to
    /// Recently Deleted, on every device that has it, like Delete in Favorites (a Team
    /// favorite leaves every teammate's devices too). The clip keeps its link, so restoring
    /// the favorite (Undo) shows the star again. Returns the favorite's id, or `None` when the
    /// clip is not a live favorite (nothing changes).
    pub fn unfavorite_clip(&self, clip_id: &RecordId) -> Result<Option<RecordId>> {
        let clip = self.history.get(clip_id)?;
        let Some(fav) = clip.favorited_as else {
            return Ok(None);
        };
        match self.favorite_record(&fav)? {
            Some(rec) if rec.is_live() => {}
            _ => return Ok(None),
        }
        self.delete(&[fav])?;
        self.history.notify_changed();
        Ok(Some(fav))
    }

    /// The favorite a clip is saved as, if it is live (not in Recently Deleted, not purged or
    /// withdrawn), and whether it is shared with the team. History shows the star from this,
    /// so deleting the favorite anywhere turns the star off and restoring it turns it on.
    pub fn clip_favorite(&self, clip: &HistoryClip) -> Result<Option<(RecordId, bool)>> {
        let Some(fav) = clip.favorited_as else {
            return Ok(None);
        };
        Ok(self
            .favorite_record(&fav)?
            .filter(|r| r.is_live())
            .map(|r| (fav, crate::rows::is_team(&r.visibility))))
    }

    /// Create a new favorite from a clip in `collection` and link the clip to it.
    fn save_clip_as_new_favorite(
        &self,
        clip: HistoryClip,
        resolved_path: Option<PathBuf>,
        collection: Option<RecordId>,
    ) -> Result<SaveResult> {
        let clip_id = &clip.id;
        if self.clip_not_downloaded(&clip, &resolved_path) {
            // Still on another of my devices: not missing, just not here yet.
            return Err(CoreError::Invalid("download it first".into()));
        }
        // A file from another of my devices (sent here, or a downloaded clipboard file): its
        // bytes are in the asset store under its hash, with no path of its own.
        let received_asset = match (clip.from_device, clip.asset_hash) {
            (Some(_), Some(h)) if !clip.kind.is_textual() && resolved_path.is_none() => {
                Some(self.paths.asset(&h)).filter(|p| p.is_file())
            }
            _ => None,
        };
        let result = match clip.kind {
            _ if received_asset.is_some() => {
                let asset = received_asset.expect("checked");
                let filename =
                    crate::clips::clip_file_name(&clip.text, clip.kind, clip.mime.as_deref());
                self.import_file_with(
                    &asset,
                    ImportOptions {
                        filename: Some(filename),
                        mime: clip.mime.clone(),
                        collection,
                        ..Default::default()
                    },
                )?
            }
            k if k.is_textual() => {
                let id = self.create_text(k, None, &clip.text, collection)?;
                SaveResult {
                    favorite_id: id,
                    already_in: None,
                }
            }
            _ if clip.cache_path.is_some()
                || (clip.file_path.is_none() && resolved_path.is_none()) =>
            {
                let Some(cache) = clip.cache_path.clone() else {
                    self.history.mark_source_missing(clip_id, true)?;
                    return Err(CoreError::SourceMissing);
                };
                let mime = clip.mime.clone().unwrap_or_else(|| "image/png".into());
                let filename = format!(
                    "Image {}.{}",
                    utc_stamp(clip.copied_at_ms),
                    ext_for_mime(&mime)
                );
                self.import_file_with(
                    &cache,
                    ImportOptions {
                        filename: Some(filename),
                        mime: Some(mime),
                        collection,
                        ..Default::default()
                    },
                )?
            }
            _ => {
                let path = resolved_path.or(clip.file_path.clone());
                let Some(path) = path.filter(|p| p.is_file()) else {
                    self.history.mark_source_missing(clip_id, true)?;
                    return Err(CoreError::SourceMissing);
                };
                let filename = if clip.text.is_empty() {
                    None
                } else {
                    Some(clip.text.clone())
                };
                match self.import_file_with(
                    &path,
                    ImportOptions {
                        filename,
                        collection,
                        ..Default::default()
                    },
                ) {
                    Err(CoreError::SourceMissing) => {
                        self.history.mark_source_missing(clip_id, true)?;
                        return Err(CoreError::SourceMissing);
                    }
                    r => r?,
                }
            }
        };
        self.history.mark_favorited(clip_id, &result.favorite_id)?;
        if clip.source_missing {
            // The source was read just now, so an earlier "source missing" mark is stale.
            self.history.mark_source_missing(clip_id, false)?;
        }
        Ok(result)
    }
}

/// A preview small enough to keep and send.
fn thumb_ok(t: Option<&[u8]>) -> Option<&[u8]> {
    t.filter(|t| !t.is_empty() && t.len() <= lp_model::clips::CLIP_THUMB_MAX_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rid_reads_16_bytes_and_falls_back_to_zero() {
        // Case: a 16-byte id blob; blobs of the wrong length.
        // Expected: the id; the all-zero id for a malformed blob (never a panic).
        assert_eq!(rid(vec![4; 16]), RecordId([4; 16]));
        assert_eq!(rid(vec![4; 15]), RecordId([0; 16]));
        assert_eq!(rid(Vec::new()), RecordId([0; 16]));
    }

    #[test]
    fn default_policy_values() {
        // Case: HistoryPolicy::default().
        // Expected: 1 day (24 hours, the default since 1.2.1), 10,000 entries, 500 MiB cache,
        // cached copies kept 7 days.
        assert_eq!(
            HistoryPolicy::default(),
            HistoryPolicy {
                retention_days: 1,
                max_entries: 10_000,
                cache_cap_bytes: 500 * 1024 * 1024,
                cache_max_age_ms: 7 * 24 * 60 * 60 * 1000,
            }
        );
    }

    #[test]
    fn new_clip_text_shorthand() {
        // Case: NewClip::text("hi").
        // Expected: a Text clip with no source app and no explicit time.
        assert_eq!(
            NewClip::text("hi"),
            NewClip {
                content: ClipContent::Text("hi".into()),
                source_app: None,
                copied_at_ms: None,
            }
        );
    }
}
