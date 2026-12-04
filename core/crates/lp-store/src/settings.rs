//! Local settings (key → JSON value), storage report, duplicate suggestions and maintenance.

use crate::util::{dir_size, lock, DbExt};
use crate::Store;
use lp_model::{wall_ms, AssetHash, RecordId, Result};
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::collections::BTreeMap;

/// App settings. Stored locally, never synced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub history_enabled: bool,
    /// 1, 7, 30, 90; 0 = forever. Default 1 (24 hours).
    pub history_retention_days: u32,
    /// 200, 500, 1024, 2048.
    pub history_cache_limit_mb: u64,
    /// Skip clips marked concealed by password managers.
    pub skip_concealed: bool,
    /// Bundle ids whose copies are not recorded.
    pub excluded_apps: Vec<String>,
    /// 5, 20, 100; -1 = always download (the default). On a phone it limits favorites' files
    /// and, with the 200 MB cap, clipboard files from my other devices (`clip_auto`).
    pub phone_auto_download_mb: i64,
    pub check_clipboard_on_open: bool,
    pub sync_paused: bool,
    /// Share copied text, images and files with this person's other devices.
    pub clipboard_sync: bool,
    /// Minutes a received clipboard file stays (and a copied file can be tapped).
    pub clip_file_minutes: u32,
    /// Put what another of this person's devices sends here ("Send to …") on the clipboard,
    /// ready to paste. The apps read it; the core only stores it.
    pub sent_to_clipboard: bool,
    /// Put what this person just copied on their other devices on this device's clipboard.
    /// On a phone: a computer's copy, when the app opens (see `desktop_clip`). On a computer:
    /// text copied on a phone, when it arrives (see `phone_clip`). Default on. Stored under
    /// its first key, `clips.to_phone_clipboard`.
    pub desktop_clip_to_clipboard: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            history_enabled: true,
            history_retention_days: lp_model::HISTORY_RETENTION_DEFAULT_DAYS,
            history_cache_limit_mb: 500,
            skip_concealed: true,
            excluded_apps: Vec::new(),
            phone_auto_download_mb: lp_model::PHONE_AUTO_DOWNLOAD_DEFAULT_MB,
            check_clipboard_on_open: true,
            sync_paused: false,
            clipboard_sync: true,
            clip_file_minutes: (lp_model::clips::CLIP_FILE_TTL_MS / 60_000) as u32,
            sent_to_clipboard: true,
            desktop_clip_to_clipboard: true,
        }
    }
}

/// Disk usage by category.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StorageReport {
    /// Files (and thumbnails) of live favorites present on this device.
    pub favorites_bytes: u64,
    pub history_cache_bytes: u64,
    pub history_cache_limit_bytes: u64,
    /// Files referenced only by items in Recently Deleted.
    pub trash_bytes: u64,
    /// In-progress downloads and imports.
    pub partial_bytes: u64,
    /// Both databases including WAL files.
    pub database_bytes: u64,
}

/// Probable duplicates for the user to review (never merged automatically, TC42).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateGroup {
    /// Stable key: "asset:<hash>" or "text:<hash>".
    pub key: String,
    pub favorite_ids: Vec<RecordId>,
    pub title: String,
}

/// Result of [`Store::run_maintenance`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MaintenanceReport {
    pub trash_purged: usize,
    pub history: crate::history::CleanupReport,
    pub gc: crate::assets::GcReport,
    pub recovery: crate::assets::RecoveryReport,
    pub change_log_compacted: usize,
}

impl Store {
    /// Raw setting value.
    pub fn get_setting(&self, key: &str) -> Result<Option<Value>> {
        let s: Option<String> = self.read(|c| {
            c.query_row("SELECT value FROM setting WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()
            .db()
        })?;
        Ok(s.and_then(|s| serde_json::from_str(&s).ok()))
    }

    /// Set a raw setting value.
    pub fn set_setting(&self, key: &str, value: &Value) -> Result<()> {
        let conn = lock(&self.db);
        conn.execute(
            "INSERT INTO setting(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            rusqlite::params![key, value.to_string()],
        )
        .db()?;
        Ok(())
    }

    /// Typed settings (missing keys take defaults).
    pub fn settings(&self) -> Result<Settings> {
        let d = Settings::default();
        let all: BTreeMap<String, Value> = self.read(|c| {
            let mut st = c.prepare("SELECT key, value FROM setting").db()?;
            let rows = st
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .db()?;
            let mut m = BTreeMap::new();
            for r in rows {
                let (k, v) = r.db()?;
                if let Ok(v) = serde_json::from_str(&v) {
                    m.insert(k, v);
                }
            }
            Ok(m)
        })?;
        let b = |k: &str, def: bool| all.get(k).and_then(Value::as_bool).unwrap_or(def);
        Ok(Settings {
            history_enabled: b("history.enabled", d.history_enabled),
            history_retention_days: all
                .get("history.retention_days")
                .and_then(Value::as_u64)
                // Clamp, never wrap: 2^32 + 7 must not read as "7 days" (or 2^32 as 0 = forever).
                .map(|v| v.min(u32::MAX as u64) as u32)
                .unwrap_or(d.history_retention_days),
            history_cache_limit_mb: all
                .get("history.cache_limit_mb")
                .and_then(Value::as_u64)
                .unwrap_or(d.history_cache_limit_mb),
            skip_concealed: b("history.skip_concealed", d.skip_concealed),
            excluded_apps: all
                .get("history.excluded_apps")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or(d.excluded_apps),
            phone_auto_download_mb: all
                .get("phone_auto_download_mb")
                .and_then(Value::as_i64)
                .unwrap_or(d.phone_auto_download_mb),
            check_clipboard_on_open: b("check_clipboard_on_open", d.check_clipboard_on_open),
            sync_paused: b("sync_paused", d.sync_paused),
            clipboard_sync: b("clips.sync", d.clipboard_sync),
            clip_file_minutes: all
                .get("clips.file_minutes")
                .and_then(Value::as_u64)
                .map(|v| v.clamp(1, 24 * 60) as u32)
                .unwrap_or(d.clip_file_minutes),
            sent_to_clipboard: b("sent.clipboard", d.sent_to_clipboard),
            desktop_clip_to_clipboard: b("clips.to_phone_clipboard", d.desktop_clip_to_clipboard),
        })
    }

    /// Save typed settings. Only values that differ from the current ones are written: a
    /// setting the user never changed stays unstored and follows the default, so a later
    /// release can change a default (as 1.2.1 did for History retention and automatic
    /// downloads) without overriding anyone's choice. Then re-checks automatic clip downloads.
    pub fn update_settings(&self, s: &Settings) -> Result<()> {
        let current = Self::setting_pairs(&self.settings()?);
        let pairs: Vec<(&str, Value)> = Self::setting_pairs(s)
            .into_iter()
            .zip(current)
            .filter(|((_, new), (_, old))| new != old)
            .map(|(p, _)| p)
            .collect();
        if pairs.is_empty() {
            return Ok(());
        }
        {
            let mut conn = lock(&self.db);
            let tx = conn.transaction().db()?;
            for (k, v) in pairs {
                tx.execute(
                    "INSERT INTO setting(key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    rusqlite::params![k, v.to_string()],
                )
                .db()?;
            }
            tx.commit().db()?;
        }
        // A bigger size, clipboard sharing turned on, …: start what now qualifies.
        self.auto_download_clips()?;
        Ok(())
    }

    /// Every typed setting as (key, stored value), in a fixed order.
    fn setting_pairs(s: &Settings) -> [(&'static str, Value); 12] {
        [
            ("history.enabled", Value::from(s.history_enabled)),
            (
                "history.retention_days",
                Value::from(s.history_retention_days),
            ),
            (
                "history.cache_limit_mb",
                Value::from(s.history_cache_limit_mb),
            ),
            ("history.skip_concealed", Value::from(s.skip_concealed)),
            (
                "history.excluded_apps",
                Value::from(s.excluded_apps.clone()),
            ),
            (
                "phone_auto_download_mb",
                Value::from(s.phone_auto_download_mb),
            ),
            (
                "check_clipboard_on_open",
                Value::from(s.check_clipboard_on_open),
            ),
            ("sync_paused", Value::from(s.sync_paused)),
            ("clips.sync", Value::from(s.clipboard_sync)),
            (
                "clips.file_minutes",
                Value::from(s.clip_file_minutes.clamp(1, 24 * 60)),
            ),
            ("sent.clipboard", Value::from(s.sent_to_clipboard)),
            (
                "clips.to_phone_clipboard",
                Value::from(s.desktop_clip_to_clipboard),
            ),
        ]
    }

    /// Disk usage report.
    pub fn storage_report(&self) -> Result<StorageReport> {
        let (favorites_bytes, trash_bytes) = self.asset_usage()?;
        let mut db_bytes = 0;
        if let Ok(rd) = std::fs::read_dir(&self.paths.db_dir) {
            for e in rd.flatten() {
                db_bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
        Ok(StorageReport {
            favorites_bytes,
            history_cache_bytes: self.history.cache_bytes(),
            history_cache_limit_bytes: self
                .settings()?
                .history_cache_limit_mb
                .saturating_mul(1024 * 1024),
            trash_bytes,
            partial_bytes: dir_size(&self.paths.partial) + dir_size(&self.paths.import_tmp),
            database_bytes: db_bytes,
        })
    }

    /// Probable duplicates among live favorites: same file bytes, or same normalized text.
    pub fn duplicate_suggestions(&self) -> Result<Vec<DuplicateGroup>> {
        self.read(|c| {
            let mut out = Vec::new();
            for (prefix, col) in [("asset", "asset_hash"), ("text", "dup_key")] {
                let sql = format!(
                    "SELECT {col}, id, title FROM favorite
                     WHERE {col} IN (SELECT {col} FROM favorite WHERE {col} IS NOT NULL AND deleted_hlc IS NULL AND purged = 0
                                     GROUP BY {col} HAVING COUNT(*) > 1)
                       AND deleted_hlc IS NULL AND purged = 0
                     ORDER BY {col}, created_hlc"
                );
                let mut st = c.prepare(&sql).db()?;
                let rows = st
                    .query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, String>(2)?)))
                    .db()?;
                let mut cur: Option<DuplicateGroup> = None;
                let mut cur_key: Vec<u8> = Vec::new();
                for row in rows {
                    let (k, id, title) = row.db()?;
                    let Ok(id) = <[u8; 16]>::try_from(id.as_slice()) else { continue };
                    if cur.is_none() || k != cur_key {
                        if let Some(g) = cur.take() {
                            out.push(g);
                        }
                        let hex = <[u8; 32]>::try_from(k.as_slice()).map(|a| AssetHash(a).to_hex()).unwrap_or_default();
                        cur = Some(DuplicateGroup { key: format!("{prefix}:{hex}"), favorite_ids: Vec::new(), title });
                        cur_key = k;
                    }
                    if let Some(g) = cur.as_mut() {
                        g.favorite_ids.push(RecordId(id));
                    }
                }
                if let Some(g) = cur.take() {
                    out.push(g);
                }
            }
            Ok(out)
        })
    }

    /// Drop change-log rows superseded by a later change to the same record. Cursors and
    /// `changes_since` use each record's latest sequence number, so this loses nothing.
    pub fn compact_change_log(&self) -> Result<usize> {
        let conn = lock(&self.db);
        conn.execute(
            "DELETE FROM change_log WHERE seq NOT IN (SELECT MAX(seq) FROM change_log GROUP BY kind, row_id)",
            [],
        )
        .db()
    }

    /// Periodic cleanup: trash purge after 30 days, history policy, asset GC, temp files,
    /// change-log compaction.
    pub fn run_maintenance(&self, now_ms: Option<u64>) -> Result<MaintenanceReport> {
        let now = now_ms.unwrap_or_else(wall_ms);
        let trash_purged = self.purge_expired(now)?;
        let policy = self.history_policy()?;
        let history = self.history.cleanup(&policy, now)?;
        let recovery = self.recover_inner(Some(std::time::Duration::from_secs(24 * 3600)))?;
        let gc = self.gc_assets()?;
        let change_log_compacted = self.compact_change_log()?;
        Ok(MaintenanceReport {
            trash_purged,
            history,
            gc,
            recovery,
            change_log_compacted,
        })
    }
}
