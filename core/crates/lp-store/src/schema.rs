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
    // 4: sent on purpose from another of this person's devices ("Send to …" in the share
    // sheet, docs/protocol-send.md). The file is here already; it follows the normal History
    // limits instead of the clipboard window, and is never offered on to other devices.
    r#"
ALTER TABLE clip ADD COLUMN sent INTEGER NOT NULL DEFAULT 0;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn versions(conn: &Connection) -> Vec<i64> {
        let mut st = conn
            .prepare("SELECT version FROM schema_version ORDER BY version")
            .unwrap();
        let v = st
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<i64>>>()
            .unwrap();
        v
    }

    fn tables(conn: &Connection) -> Vec<String> {
        let mut st = conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE 'favorite_fts_%' ORDER BY name")
            .unwrap();
        let v = st
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<String>>>()
            .unwrap();
        v
    }

    fn columns(conn: &Connection, table: &str) -> Vec<String> {
        let mut st = conn
            .prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))
            .unwrap();
        let v = st
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<String>>>()
            .unwrap();
        v
    }

    #[test]
    fn library_migrations_from_empty_create_every_table_at_version_4() {
        // Case: migrate an empty database with the library migrations.
        // Expected: schema_version holds 1, 2, 3, 4 and exactly the 16 tables below exist
        // (1.1's migration 4 adds `shared_member_log`, the shared group's membership log).
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        assert_eq!(LIBRARY_MIGRATIONS.len(), 4);
        assert_eq!(versions(&conn), vec![1, 2, 3, 4]);
        assert_eq!(
            tables(&conn),
            vec![
                "asset_local",
                "change_log",
                "collected",
                "collection",
                "conflict",
                "conflict_ref",
                "fav_short",
                "favorite",
                "favorite_fts",
                "favorite_local",
                "member_log",
                "meta",
                "peer_cursor",
                "schema_version",
                "setting",
                "shared_member_log",
            ]
        );
        assert_eq!(
            columns(&conn, "shared_member_log"),
            vec!["pos".to_string(), "id".to_string(), "entry".to_string()]
        );
        // Columns added by migrations 2 and 3 are present.
        let fav = columns(&conn, "favorite");
        for c in ["thumb_size", "hidden", "team"] {
            assert!(fav.contains(&c.to_string()), "favorite.{c}");
        }
        let col = columns(&conn, "collection");
        for c in ["hidden", "team"] {
            assert!(col.contains(&c.to_string()), "collection.{c}");
        }
    }

    #[test]
    fn migrating_twice_changes_nothing() {
        // Case: run the library migrations on a database that is already current.
        // Expected: Ok, and schema_version still holds exactly 1, 2, 3, 4.
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        migrate(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        assert_eq!(versions(&conn), vec![1, 2, 3, 4]);
    }

    #[test]
    fn a_version_1_database_is_upgraded_and_keeps_its_rows() {
        // Case: a database written by the first build (migration 1 only) holding one favorite
        // and one collection, opened by the current build.
        // Expected: versions 1–4; both rows intact; new columns take their defaults
        // (thumb_size NULL, hidden 0, team 0); the tables added by migrations 2 and 4 exist
        // and are empty.
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &LIBRARY_MIGRATIONS[..1]).unwrap();
        assert_eq!(versions(&conn), vec![1]);
        conn.execute(
            "INSERT INTO favorite(id, kind, title, created_hlc, updated_hlc, origin_device, last_change_seq, vv, rec)
             VALUES (x'01', 'text', 'old row', 5, 6, x'02', 7, x'a0', x'a0')",
            [],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO collection(id, name, color, sort_key, deleted, last_change_seq, vv, rec)
             VALUES (x'03', 'Work', 2, '', 0, 8, x'a0', x'a0')",
            [],
        )
        .unwrap();
        migrate(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        assert_eq!(versions(&conn), vec![1, 2, 3, 4]);
        let row: (String, Option<i64>, i64, i64) = conn
            .query_row(
                "SELECT title, thumb_size, hidden, team FROM favorite WHERE id = x'01'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        assert_eq!(row, ("old row".to_string(), None, 0, 0));
        let row: (String, i64, i64) = conn
            .query_row(
                "SELECT name, hidden, team FROM collection WHERE id = x'03'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!(row, ("Work".to_string(), 0, 0));
        // The tables added by migrations 2 and 4 exist and are empty.
        for t in ["collected", "shared_member_log"] {
            let n: i64 = conn
                .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "{t}");
        }
    }

    #[test]
    fn a_database_from_a_newer_build_is_refused() {
        // Case: schema_version says 5 (one more than this build knows) and, separately, 99.
        // Expected: Err(Invalid("database schema N is newer than this build (4)")); nothing is
        // changed (the version table still holds only that row).
        for newer in [5i64, 99] {
            let mut conn = Connection::open_in_memory().unwrap();
            conn.execute_batch("CREATE TABLE schema_version(version INTEGER NOT NULL)")
                .unwrap();
            conn.execute("INSERT INTO schema_version(version) VALUES (?1)", [newer])
                .unwrap();
            assert_eq!(
                migrate(&mut conn, LIBRARY_MIGRATIONS),
                Err(CoreError::Invalid(format!(
                    "database schema {newer} is newer than this build (4)"
                )))
            );
            assert_eq!(versions(&conn), vec![newer]);
            assert_eq!(tables(&conn), vec!["schema_version".to_string()]);
        }
    }

    #[test]
    fn a_failing_migration_rolls_back_and_can_be_retried() {
        // Case: migration 2 of 2 fails halfway (valid statement, then invalid SQL).
        // Expected: Err(Db); version stays 1; the table created by the failed migration's
        // first statement does not exist. Running a corrected list then reaches version 2.
        let mut conn = Connection::open_in_memory().unwrap();
        let bad: &[&str] = &["CREATE TABLE a(x);", "CREATE TABLE b(x); THIS IS NOT SQL;"];
        assert!(matches!(migrate(&mut conn, bad), Err(CoreError::Db(_))));
        assert_eq!(versions(&conn), vec![1]);
        assert_eq!(
            tables(&conn),
            vec!["a".to_string(), "schema_version".to_string()]
        );
        let good: &[&str] = &["CREATE TABLE a(x);", "CREATE TABLE b(x);"];
        migrate(&mut conn, good).unwrap();
        assert_eq!(versions(&conn), vec![1, 2]);
        assert_eq!(
            tables(&conn),
            vec![
                "a".to_string(),
                "b".to_string(),
                "schema_version".to_string()
            ]
        );
    }

    #[test]
    fn no_migrations_only_creates_the_version_table() {
        // Case: migrate with an empty migration list.
        // Expected: Ok; schema_version exists and is empty.
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &[]).unwrap();
        assert_eq!(versions(&conn), Vec::<i64>::new());
        assert_eq!(tables(&conn), vec!["schema_version".to_string()]);
    }

    #[test]
    fn history_migrations_create_the_clip_table_at_version_4() {
        // Case: migrate an empty database with the history migrations.
        // Expected: (release-1.0 added migrations 2 and 3 for clipboard sharing, 1.2 added 4
        // for items sent from another device) versions 1, 2, 3, 4; tables clip and
        // schema_version; clip has the 24 columns below; indexes clip_time and clip_hash.
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, HISTORY_MIGRATIONS).unwrap();
        assert_eq!(HISTORY_MIGRATIONS.len(), 4);
        assert_eq!(versions(&conn), vec![1, 2, 3, 4]);
        assert_eq!(
            tables(&conn),
            vec!["clip".to_string(), "schema_version".to_string()]
        );
        assert_eq!(
            columns(&conn, "clip"),
            vec![
                "id",
                "kind",
                "text",
                "file_path",
                "file_bookmark",
                "name_only",
                "file_name",
                "byte_size",
                "mime",
                "cache_name",
                "cache_bytes",
                "cached_at",
                "source_app",
                "copied_at",
                "pinned",
                "source_missing",
                "favorited_as",
                "content_key",
                "origin_device",
                "asset_hash",
                "want",
                "downloaded_at",
                "thumb",
                "sent"
            ]
        );
        let idx: Vec<String> = {
            let mut st = conn
                .prepare("SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = 'clip' AND sql IS NOT NULL ORDER BY name")
                .unwrap();
            let v = st
                .query_map([], |r| r.get(0))
                .unwrap()
                .collect::<rusqlite::Result<Vec<String>>>()
                .unwrap();
            v
        };
        assert_eq!(idx, vec!["clip_hash".to_string(), "clip_time".to_string()]);
        // Case: migrate again.
        // Expected: still exactly 1, 2, 3, 4.
        migrate(&mut conn, HISTORY_MIGRATIONS).unwrap();
        assert_eq!(versions(&conn), vec![1, 2, 3, 4]);
    }

    #[test]
    fn a_version_1_history_database_is_upgraded_and_keeps_its_clips() {
        // Case: a history database from before clipboard sharing (migration 1 only) holding
        // one clip, opened by the current build.
        // Expected: versions 1, 2, 3, 4; the clip is intact; the new columns take their
        // defaults (origin_device NULL = copied here, asset_hash NULL, want 0, downloaded_at
        // NULL, thumb NULL, sent 0).
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &HISTORY_MIGRATIONS[..1]).unwrap();
        conn.execute(
            "INSERT INTO clip(id, kind, text, cache_bytes, copied_at, pinned, source_missing, content_key)
             VALUES (x'01', 'text', 'old clip', 0, 5, 1, 0, x'02')",
            [],
        )
        .unwrap();
        migrate(&mut conn, HISTORY_MIGRATIONS).unwrap();
        assert_eq!(versions(&conn), vec![1, 2, 3, 4]);
        let sent: i64 = conn
            .query_row("SELECT sent FROM clip WHERE id = x'01'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sent, 0);
        type Row = (
            String,
            i64,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            i64,
            Option<i64>,
            Option<Vec<u8>>,
        );
        let row: Row = conn
            .query_row(
                "SELECT text, pinned, origin_device, asset_hash, want, downloaded_at, thumb FROM clip WHERE id = x'01'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row, ("old clip".to_string(), 1, None, None, 0, None, None));
    }

    #[test]
    fn open_conn_sets_wal_and_pragmas() {
        // Case: open a new database file with open_conn.
        // Expected: journal_mode = wal, synchronous = 1 (NORMAL), foreign_keys = 0,
        // temp_store = 2 (MEMORY), busy timeout = 10000 ms.
        let d = tempfile::tempdir().unwrap();
        let conn = open_conn(&d.path().join("x.sqlite")).unwrap();
        let s = |sql: &str| -> String { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        let i = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(s("PRAGMA journal_mode"), "wal");
        assert_eq!(i("PRAGMA synchronous"), 1);
        assert_eq!(i("PRAGMA foreign_keys"), 0);
        assert_eq!(i("PRAGMA temp_store"), 2);
        assert_eq!(i("PRAGMA busy_timeout"), 10_000);
    }

    #[test]
    fn open_conn_fails_cleanly_on_bad_paths_and_garbage_files() {
        // Case: a path inside a missing directory; a file that is not an SQLite database.
        // Expected: Err(CoreError::Db(_)) in both cases (no panic).
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(
            open_conn(&d.path().join("missing-dir").join("x.sqlite")),
            Err(CoreError::Db(_))
        ));
        let junk = d.path().join("junk.sqlite");
        std::fs::write(&junk, vec![0x5au8; 4096]).unwrap();
        assert!(matches!(open_conn(&junk), Err(CoreError::Db(_))));
    }
}
