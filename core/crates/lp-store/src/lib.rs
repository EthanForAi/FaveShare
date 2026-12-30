//! FaveShare storage layer.
//!
//! A [`Store`] owns one data directory:
//!
//! ```text
//! <dir>/db/library.sqlite    favorites, collections, conflicts, members, change log, settings
//! <dir>/db/history.sqlite    clipboard history (never synced; separate connection)
//! <dir>/assets/ab/cd/<sha256> content-addressed files (favorite files and thumbnails)
//! <dir>/history-cache/        temporary copies of pathless clipboard images
//! <dir>/partial/<sha256>.part in-progress downloads
//! <dir>/import-tmp/           files being imported (deleted on startup)
//! ```
//!
//! The API is synchronous and thread-safe (`Store: Send + Sync`); async callers use
//! `spawn_blocking`. There is one writer connection (behind a mutex) and one reader
//! connection for `library.sqlite`, in WAL mode. Every local edit ticks the hybrid logical
//! clock, stamps the changed fields with a new dot, appends to the change log and updates
//! the search index in one transaction, then emits [`CoreEvent::LibraryChanged`].
//!
//! [`Store`] implements [`lp_model::SyncStore`] and [`lp_model::AssetStore`].

mod assets;
mod clip_auto;
mod clipboard_batch;
mod clips;
mod desktop_clip;
mod history;
mod library;
mod phone_clip;
pub mod portable;
mod rows;
mod schema;
mod search;
mod sent;
mod settings;
mod sync;
pub mod testgen;
mod util;

pub use assets::{
    DedupeHint, GcReport, ImportOptions, LocalState, RecoveryReport, SaveResult, RECENT_OPEN_MS,
};
pub use clip_auto::{
    pick_auto_downloads, ClipAutoRules, CLIP_AUTO_DOWNLOAD_MAX_BYTES, CLIP_REMOVED_KEEP,
};
pub use clipboard_batch::{
    BatchSweep, ClipboardBatchInfo, ClipboardFile, CLIPBOARD_GRACE_MS, CLIPBOARD_JOIN_MS,
};
pub use desktop_clip::{
    pick_desktop_clip, DesktopClipAction, DesktopClipPick, DesktopClipRules,
    DESKTOP_CLIP_APPLIED_KEEP, DESKTOP_CLIP_AUTO_MAX_BYTES,
};
pub use phone_clip::{pick_phone_clip, PhoneClipRules};
pub use history::{
    CleanupReport, ClipContent, ClipSaveOutcome, HistoryClip, HistoryPolicy, HistoryStore, NewClip,
    StoredAs,
};
pub use library::{
    CollectionInfo, FavoriteDetail, FavoriteSummary, LibraryCounts, NewText, TrashItem,
};
pub use search::{CollectionFilter, KindFilter, ListQuery};
pub use sent::SentRoute;
pub use settings::{DuplicateGroup, MaintenanceReport, Settings, StorageReport};
pub use sync::ConflictChoice;

use lp_model::{
    CoreError, CoreEvent, DeviceId, DeviceKind, EventSink, Hlc, HlcClock, MemberEntry, People,
    Result, SyncStore,
};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use util::{lock, DbExt};

/// Storage policy of this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// Mac: keeps a full copy of every file.
    Desktop,
    /// iPhone: files above the auto-download threshold download on demand and may be evicted.
    Phone,
}

/// Options for [`Store::open`].
#[derive(Clone)]
pub struct StoreOptions {
    /// Name used when this data directory is created. Later opens keep the stored name
    /// (change it with [`Store::set_device_name`]).
    pub device_name: String,
    pub device_kind: DeviceKind,
    pub profile: Profile,
    pub events: Arc<dyn EventSink>,
}

impl StoreOptions {
    /// Desktop options with events discarded. Handy for tests and the CLI.
    pub fn desktop(name: &str) -> Self {
        StoreOptions {
            device_name: name.to_string(),
            device_kind: DeviceKind::Mac,
            profile: Profile::Desktop,
            events: Arc::new(lp_model::NullSink),
        }
    }
}

/// Locations inside the data directory.
#[derive(Clone, Debug)]
pub struct Paths {
    pub root: PathBuf,
    pub db_dir: PathBuf,
    pub library_db: PathBuf,
    pub history_db: PathBuf,
    pub assets: PathBuf,
    pub history_cache: PathBuf,
    pub partial: PathBuf,
    pub import_tmp: PathBuf,
}

impl Paths {
    fn new(root: &Path) -> Self {
        let db_dir = root.join("db");
        Paths {
            root: root.to_path_buf(),
            library_db: db_dir.join("library.sqlite"),
            history_db: db_dir.join("history.sqlite"),
            db_dir,
            assets: root.join("assets"),
            history_cache: root.join("history-cache"),
            partial: root.join("partial"),
            import_tmp: root.join("import-tmp"),
        }
    }
    /// Final location of an asset: `assets/ab/cd/<hex>`.
    pub fn asset(&self, hash: &lp_model::AssetHash) -> PathBuf {
        let hex = hash.to_hex();
        self.assets.join(&hex[0..2]).join(&hex[2..4]).join(hex)
    }
    /// In-progress download of an asset.
    pub fn partial(&self, hash: &lp_model::AssetHash) -> PathBuf {
        self.partial.join(format!("{}.part", hash.to_hex()))
    }
}

/// The FaveShare store. See the crate docs.
pub struct Store {
    paths: Paths,
    device: DeviceId,
    device_kind: DeviceKind,
    device_name: Mutex<String>,
    profile: Profile,
    events: Arc<dyn EventSink>,
    /// Writer connection for `library.sqlite`. Lock order: `db` before `clock`.
    db: Mutex<Connection>,
    /// Read-only connection for list/search queries.
    reader: Mutex<Connection>,
    clock: Mutex<HlcClock>,
    history: HistoryStore,
    free_space_override: Mutex<Option<u64>>,
    /// Serializes partial-download writes.
    partial_lock: Mutex<()>,
    /// Derives who belongs to whom from the membership log (teams); see [`Store::people`].
    people_source: Mutex<Option<PeopleFn>>,
    /// Last derived view, keyed by the log's length and last entry.
    people_cache: Mutex<Option<PeopleCache>>,
}

/// Derives the device → person view from a (verified) membership log.
/// Cached people view: (log sizes, last ids) → view.
type PeopleCache = (
    usize,
    Option<lp_model::RecordId>,
    (People, Option<lp_model::RecordId>),
);

/// Derives people from the My devices log and the shared group's log, as seen from a device.
pub type PeopleFn = Arc<dyn Fn(&[MemberEntry], &[MemberEntry], DeviceId) -> People + Send + Sync>;

impl Store {
    /// Open (or create) the data directory `dir`. Runs migrations and startup recovery
    /// (orphaned import temp files, stale partial downloads).
    pub fn open(dir: impl AsRef<Path>, opts: StoreOptions) -> Result<Store> {
        let paths = Paths::new(dir.as_ref());
        for d in [
            &paths.root,
            &paths.db_dir,
            &paths.assets,
            &paths.history_cache,
            &paths.partial,
            &paths.import_tmp,
        ] {
            std::fs::create_dir_all(d).map_err(util::io_err)?;
        }
        let mut conn = schema::open_conn(&paths.library_db)?;
        schema::migrate(&mut conn, schema::LIBRARY_MIGRATIONS)?;

        let meta_get = |conn: &Connection, key: &str| -> Result<Option<rusqlite::types::Value>> {
            conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
                .optional()
                .db()
        };
        let device = match meta_get(&conn, "device_id")? {
            Some(rusqlite::types::Value::Blob(b)) => {
                let arr: [u8; 16] = b
                    .as_slice()
                    .try_into()
                    .map_err(|_| CoreError::Corrupt("device id".into()))?;
                DeviceId(arr)
            }
            Some(_) => return Err(CoreError::Corrupt("device id".into())),
            None => {
                let d = DeviceId::random();
                conn.execute(
                    "INSERT INTO meta(key, value) VALUES ('device_id', ?1)",
                    [d.0.to_vec()],
                )
                .db()?;
                d
            }
        };
        let device_name = match meta_get(&conn, "device_name")? {
            Some(rusqlite::types::Value::Text(s)) => s,
            _ => {
                conn.execute(
                    "INSERT OR REPLACE INTO meta(key, value) VALUES ('device_name', ?1)",
                    [&opts.device_name],
                )
                .db()?;
                opts.device_name.clone()
            }
        };
        let last_hlc = match meta_get(&conn, "hlc")? {
            Some(rusqlite::types::Value::Integer(i)) => Hlc(i as u64),
            _ => Hlc::ZERO,
        };
        let reader = schema::open_conn(&paths.library_db)?;
        // 16 MB page cache keeps the short-query side table and hot index pages in memory.
        reader
            .execute_batch("PRAGMA query_only=1; PRAGMA cache_size=-16384;")
            .db()?;

        let history = HistoryStore::open(
            &paths.history_db,
            paths.history_cache.clone(),
            opts.events.clone(),
        )?;

        let store = Store {
            paths,
            device,
            device_kind: opts.device_kind,
            device_name: Mutex::new(device_name),
            profile: opts.profile,
            events: opts.events,
            db: Mutex::new(conn),
            reader: Mutex::new(reader),
            clock: Mutex::new(HlcClock::with_last(last_hlc)),
            history,
            free_space_override: Mutex::new(None),
            partial_lock: Mutex::new(()),
            people_source: Mutex::new(None),
            people_cache: Mutex::new(None),
        };
        store.recover()?;
        // Best effort: the library must open even if this fails; the next start tries again.
        let _ = store.repair_unknown_files();
        Ok(store)
    }

    /// This device's id.
    pub fn device_id(&self) -> DeviceId {
        self.device
    }

    /// Set how people are derived from the membership log (the node passes
    /// `lp_crypto::membership::people`). Without it the store uses the single-person view.
    pub fn set_people_source(&self, f: PeopleFn) {
        *lock(&self.people_source) = Some(f);
        *lock(&self.people_cache) = None;
    }

    /// Who belongs to whom, from the current membership log.
    pub fn people(&self) -> Result<People> {
        let Some(f) = lock(&self.people_source).clone() else {
            return Ok(People::single());
        };
        let log = self.membership_log()?;
        let shared = self.shared_log()?;
        let key = (
            log.len() * 100_000 + shared.len(),
            log.last().map(|e| e.id).or(shared.last().map(|e| e.id)),
        );
        if let Some((n, last, p)) = lock(&self.people_cache).as_ref() {
            if (*n, *last) == key && shared.last().map(|e| e.id) == p.1 {
                return Ok(p.0.clone());
            }
        }
        let p = f(&log, &shared, self.device).seen_from(self.device);
        *lock(&self.people_cache) = Some((key.0, key.1, (p.clone(), shared.last().map(|e| e.id))));
        Ok(p)
    }

    pub(crate) fn forget_people(&self) {
        *lock(&self.people_cache) = None;
    }

    /// This device's person (see `lp_model::people`).
    pub fn my_person(&self) -> Result<DeviceId> {
        Ok(self.people()?.person_of(&self.device))
    }
    pub fn device_kind(&self) -> DeviceKind {
        self.device_kind
    }
    pub fn device_name(&self) -> String {
        lock(&self.device_name).clone()
    }
    /// Rename this device locally. (The group-wide name lives in the membership log.)
    pub fn set_device_name(&self, name: &str) -> Result<()> {
        let conn = lock(&self.db);
        conn.execute(
            "INSERT OR REPLACE INTO meta(key, value) VALUES ('device_name', ?1)",
            [name],
        )
        .db()?;
        *lock(&self.device_name) = name.to_string();
        Ok(())
    }
    pub fn profile(&self) -> Profile {
        self.profile
    }
    pub fn paths(&self) -> &Paths {
        &self.paths
    }
    /// The clipboard history store (separate database).
    pub fn history(&self) -> &HistoryStore {
        &self.history
    }

    /// Pretend the volume has this many free bytes (tests and simulations); `None` = real value.
    pub fn set_free_space_override(&self, bytes: Option<u64>) {
        *lock(&self.free_space_override) = bytes;
    }

    pub(crate) fn emit(&self, e: CoreEvent) {
        self.events.emit(e);
    }

    /// Run `f` in an immediate write transaction on the writer connection. After commit,
    /// released assets are garbage-collected and queued events are emitted.
    pub(crate) fn write<T>(&self, f: impl FnOnce(&mut WriteCtx<'_>) -> Result<T>) -> Result<T> {
        let mut conn = lock(&self.db);
        let (out, events, released) = {
            let tx = conn
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .db()?;
            let mut ctx = WriteCtx {
                tx,
                device: self.device,
                paths: &self.paths,
                clock: &self.clock,
                clock_dirty: false,
                events: Vec::new(),
                released: Vec::new(),
            };
            let out = f(&mut ctx)?;
            if ctx.clock_dirty {
                let last = lock(&self.clock).last();
                ctx.tx
                    .execute(
                        "INSERT OR REPLACE INTO meta(key, value) VALUES ('hlc', ?1)",
                        [last.0 as i64],
                    )
                    .db()?;
            }
            let WriteCtx {
                tx,
                events,
                released,
                ..
            } = ctx;
            tx.commit().db()?;
            (out, events, released)
        };
        if !released.is_empty() {
            // Best effort: a failure here only leaves an unreferenced file for the next GC.
            let _ = self.gc_hashes_locked(&conn, &released);
        }
        drop(conn);
        let mut seen = Vec::new();
        for e in events {
            if !seen.contains(&e) {
                seen.push(e.clone());
                self.emit(e);
            }
        }
        Ok(out)
    }

    /// Run a read-only query on the reader connection.
    pub(crate) fn read<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        let conn = lock(&self.reader);
        f(&conn)
    }
}

/// State of one write transaction.
pub(crate) struct WriteCtx<'a> {
    pub(crate) tx: rusqlite::Transaction<'a>,
    pub(crate) device: DeviceId,
    pub(crate) paths: &'a Paths,
    clock: &'a Mutex<HlcClock>,
    clock_dirty: bool,
    pub(crate) events: Vec<CoreEvent>,
    /// Asset hashes that may have lost their last reference.
    pub(crate) released: Vec<lp_model::AssetHash>,
}

impl WriteCtx<'_> {
    /// Next local timestamp (persisted at commit).
    pub(crate) fn tick(&mut self) -> Hlc {
        self.clock_dirty = true;
        lock(self.clock).now()
    }
    /// Advance the clock past a remote timestamp.
    pub(crate) fn observe(&mut self, hlc: Hlc) {
        self.clock_dirty = true;
        lock(self.clock).observe(hlc);
    }
    pub(crate) fn event(&mut self, e: CoreEvent) {
        self.events.push(e);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_send_sync<T: Send + Sync + 'static>() {}

    // Case: Store is used as a type argument requiring Send + Sync + 'static.
    // Expected: it compiles (a compile-time check only; there are no runtime assertions).
    #[test]
    fn store_is_send_sync() {
        assert_send_sync::<Store>();
    }
}
