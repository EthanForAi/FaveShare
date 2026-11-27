//! Schemas and migrations for `library.sqlite` and `history.sqlite`.
//!
//! Each database has a `schema_version` table. Migrations are applied in order, each in its
//! own transaction. Opening a database written by a newer build fails with `CoreError::Invalid`.

use crate::util::DbExt;
use lp_model::{CoreError, Result};
use rusqlite::Connection;

/// `library.sqlite`. Synced records are stored as CBOR (`rec`) plus denormalized query columns;
/// tables after the `-- local only` marker never leave the device.
pub(crate) const LIBRARY_MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE meta(key TEXT PRIMARY KEY, value) WITHOUT ROWID;

CREATE TABLE favorite(
  rid INTEGER PRIMARY KEY,
  id BLOB NOT NULL UNIQUE,
  kind TEXT NOT NULL,
  title TEXT NOT NULL,
  excerpt TEXT,
  filename TEXT,
  mime TEXT,
  info TEXT,
  byte_size INTEGER,
  asset_hash BLOB,
  thumb_hash BLOB,
  collection_id BLOB,
  pinned INTEGER NOT NULL DEFAULT 0,
  deleted_hlc INTEGER,
  purged INTEGER NOT NULL DEFAULT 0,
  created_hlc INTEGER NOT NULL,
  updated_hlc INTEGER NOT NULL,
  origin_device BLOB NOT NULL,
  tags TEXT NOT NULL DEFAULT '',
  has_conflict INTEGER NOT NULL DEFAULT 0,
  last_change_seq INTEGER NOT NULL,
  dup_key BLOB,
  vv BLOB NOT NULL,
  rec BLOB NOT NULL
);
CREATE INDEX fav_order ON favorite(deleted_hlc, pinned, created_hlc);
CREATE INDEX fav_coll ON favorite(collection_id, deleted_hlc, pinned, created_hlc);
CREATE INDEX fav_asset ON favorite(asset_hash) WHERE asset_hash IS NOT NULL;
CREATE INDEX fav_thumb ON favorite(thumb_hash) WHERE thumb_hash IS NOT NULL;
CREATE INDEX fav_seq ON favorite(last_change_seq);
CREATE INDEX fav_dup ON favorite(dup_key) WHERE dup_key IS NOT NULL;

-- Narrow copy of title / tags / first 200 body characters for short (1-2 character) queries.
CREATE TABLE fav_short(rid INTEGER PRIMARY KEY, txt TEXT NOT NULL);
CREATE VIRTUAL TABLE favorite_fts USING fts5(title, body, filename, tags, notes, tokenize = 'trigram');

CREATE TABLE collection(
  id BLOB PRIMARY KEY,
  name TEXT NOT NULL,
  parent_id BLOB,
  color INTEGER NOT NULL,
  sort_key TEXT NOT NULL,
  deleted INTEGER NOT NULL,
  last_change_seq INTEGER NOT NULL,
  vv BLOB NOT NULL,
  rec BLOB NOT NULL
);
CREATE INDEX col_seq ON collection(last_change_seq);

CREATE TABLE conflict(
  favorite_id BLOB NOT NULL,
  idx INTEGER NOT NULL,
  field TEXT NOT NULL,
  data BLOB NOT NULL,
  PRIMARY KEY(favorite_id, idx)
);
CREATE TABLE conflict_ref(favorite_id BLOB NOT NULL, hash BLOB NOT NULL);
CREATE INDEX conflict_ref_hash ON conflict_ref(hash);
CREATE INDEX conflict_ref_fav ON conflict_ref(favorite_id);

CREATE TABLE member_log(pos INTEGER PRIMARY KEY AUTOINCREMENT, id BLOB NOT NULL UNIQUE, entry BLOB NOT NULL);

-- local only
CREATE TABLE change_log(seq INTEGER PRIMARY KEY AUTOINCREMENT, kind TEXT NOT NULL, row_id BLOB NOT NULL, hlc INTEGER NOT NULL);
CREATE TABLE peer_cursor(peer_id BLOB PRIMARY KEY, sent_acked_seq INTEGER NOT NULL, last_seen INTEGER NOT NULL, needs_full INTEGER NOT NULL);
CREATE TABLE favorite_local(
  favorite_id BLOB PRIMARY KEY,
  keep_offline INTEGER NOT NULL DEFAULT 0,
  requested INTEGER NOT NULL DEFAULT 0,
  last_opened INTEGER
);
CREATE TABLE asset_local(
  hash BLOB PRIMARY KEY,
  created_here INTEGER NOT NULL DEFAULT 0,
  peer_verified INTEGER NOT NULL DEFAULT 0,
  evicted INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE setting(key TEXT PRIMARY KEY, value TEXT NOT NULL);
"#,
    // 2: thumbnail size (AssetRef.thumb_size) and ids of collected tombstones (TC16/TC43).
    r#"
ALTER TABLE favorite ADD COLUMN thumb_size INTEGER;
-- local only: favorites whose tombstone was removed for good; never resurrect them.
CREATE TABLE collected(id BLOB PRIMARY KEY) WITHOUT ROWID;
"#,
    // 3: teams. `hidden`: withdrawn copy of a record private to another person (also stored
    // as purged/deleted so no list shows it, but never collected). `team`: shared with the team.
    r#"
ALTER TABLE favorite ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
ALTER TABLE favorite ADD COLUMN team INTEGER NOT NULL DEFAULT 0;
ALTER TABLE collection ADD COLUMN hidden INTEGER NOT NULL DEFAULT 0;
ALTER TABLE collection ADD COLUMN team INTEGER NOT NULL DEFAULT 0;
"#,
    // 4: shared groups (design-shared-groups.md). `member_log` is the person's own group (My
    // devices); this is the shared group's signed membership log.
    r#"
CREATE TABLE shared_member_log(pos INTEGER PRIMARY KEY AUTOINCREMENT, id BLOB NOT NULL UNIQUE, entry BLOB NOT NULL);
"#,
];

/// `history.sqlite`. Never synced, never opened by sync code.
pub(crate) const HISTORY_MIGRATIONS: &[&str] = &[
    r#"
CREATE TABLE clip(
  id BLOB PRIMARY KEY,
  kind TEXT NOT NULL,
  text TEXT,
  file_path TEXT,
  file_bookmark BLOB,
  name_only INTEGER NOT NULL DEFAULT 0,
  file_name TEXT,
  byte_size INTEGER,
  mime TEXT,
  cache_name TEXT,
  cache_bytes INTEGER NOT NULL DEFAULT 0,
  cached_at INTEGER,
  source_app TEXT,
  copied_at INTEGER NOT NULL,
  pinned INTEGER NOT NULL DEFAULT 0,
  source_missing INTEGER NOT NULL DEFAULT 0,
  favorited_as BLOB,
  content_key BLOB NOT NULL
);
CREATE INDEX clip_time ON clip(copied_at);
"#,
    // 2: clipboard sharing between one person's devices. `origin_device` NULL = copied here.
    // `asset_hash`: SHA-256 of the file/image (offered, or what a tap downloads). `want`: the
    // user tapped to download. `downloaded_at`: when the received file arrived.
    r#"
ALTER TABLE clip ADD COLUMN origin_device BLOB;
ALTER TABLE clip ADD COLUMN asset_hash BLOB;
ALTER TABLE clip ADD COLUMN want INTEGER NOT NULL DEFAULT 0;
ALTER TABLE clip ADD COLUMN downloaded_at INTEGER;
CREATE INDEX clip_hash ON clip(asset_hash) WHERE asset_hash IS NOT NULL;
"#,
    // 3: a small preview of an image or file clip (made by the app, sent with the offer).
    r#"
ALTER TABLE clip ADD COLUMN thumb BLOB;
"#,
];

/// Apply pending migrations.
pub(crate) fn migrate(conn: &mut Connection, migrations: &[&str]) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS schema_version(version INTEGER NOT NULL)")
        .db()?;
    let current: i64 = conn
        .query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_version",
            [],
            |r| r.get(0),
        )
        .db()?;
    if current as usize > migrations.len() {
        return Err(CoreError::Invalid(format!(
            "database schema {current} is newer than this build ({})",
            migrations.len()
        )));
    }
    for (i, sql) in migrations.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction().db()?;
        tx.execute_batch(sql).db()?;
        tx.execute(
            "INSERT INTO schema_version(version) VALUES (?1)",
            [(i + 1) as i64],
        )
        .db()?;
        tx.commit().db()?;
    }
    Ok(())
}

/// Open a connection with the pragmas every FaveShare database uses.
pub(crate) fn open_conn(path: &std::path::Path) -> Result<Connection> {
    let conn = Connection::open(path).db()?;
    conn.busy_timeout(std::time::Duration::from_secs(10)).db()?;
    let _mode: String = conn
        .query_row("PRAGMA journal_mode=WAL", [], |r| r.get(0))
        .db()?;
    conn.execute_batch(
        "PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=OFF; PRAGMA temp_store=MEMORY;",
    )
    .db()?;
    Ok(conn)
}
