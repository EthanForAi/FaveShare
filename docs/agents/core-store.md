# core-store — `lp-store` and `lp-cli`

Plan tasks: CORE-02 … CORE-06, CORE-08.

## 1. What was built

### `lp-store` (`core/crates/lp-store`)

Synchronous, thread-safe (`Store: Send + Sync`) storage. One writer connection and one read-only
connection to `library.sqlite` (WAL, `synchronous=NORMAL`), and a separate connection to
`history.sqlite`. Async callers use `spawn_blocking`.

| Module | Contents |
|---|---|
| `lib.rs` | `Store::open(dir, StoreOptions { device_name, device_kind, profile: Profile::{Desktop, Phone}, events })`, `Paths`, the write-transaction helper (`WriteCtx`: HLC tick, events, released assets) |
| `schema.rs` | Both schemas, `schema_version` table, ordered migrations (newer-than-build → `CoreError::Invalid`) |
| `rows.rs` | Favorite/collection rows: CBOR `rec` + denormalized columns, FTS and short-query rows, conflicts, change-log append |
| `library.rs` | Favorites and collections (local edits) |
| `search.rs` | `list(ListQuery)` / `search(text, limit)` |
| `assets.rs` | Import, thumbnails, `AssetStore` impl, phone policy, eviction, GC, startup recovery |
| `sync.rs` | `SyncStore` impl, membership log, peer cursors, conflict resolution |
| `history.rs` | `HistoryStore` (own DB connection) and `Store::favorite_from_history` |
| `settings.rs` | Settings, storage report, duplicate suggestions, maintenance |
| `testgen.rs` | Deterministic test-library generator (English, Chinese, links, code, tags) |

On-disk layout: `db/library.sqlite`, `db/history.sqlite`, `assets/ab/cd/<sha256>`, `history-cache/`,
`partial/<sha256>.part`, `import-tmp/`. The DeviceId, device name and last HLC are kept in
`library.sqlite` `meta`. The HLC is persisted in the same transaction as each edit, so timestamps
stay monotonic across restarts.

**Public API (all on `Store` unless noted)**

- Identity: `device_id`, `device_name`, `set_device_name`, `device_kind`, `profile`, `paths`, `history()`.
- Favorites:
  - Create and read: `create_text(kind, title, body, collection)`, `create_texts(&[NewText])` (batch), `favorite(id) -> FavoriteDetail`, `favorite_record(id)`, `list(&ListQuery)`, `search(text, limit)`.
  - Edit: `update(id, title, body, notes)`, `set_tags(id, &[String])`, `move_to(&[id], collection)`, `set_pinned`.
  - Trash: `delete(&[id])`, `restore(&[id])`, `purge(&[id])`, `trash(now_ms) -> Vec<TrashItem>` (with `days_left`), `purge_expired(now_ms)`, `drop_tombstones(&[id])`.
  - Counts and status: `library_counts()`, `last_change_seq(id)`, `count_changes_after(seq)`.
  - Every local edit does the following in one transaction: ticks the HLC, calls `begin_edit` (new dot), stamps the changed fields, appends to `change_log`, updates `last_change_seq`, FTS and short-index rows, and prunes superseded conflicts. It then emits `LibraryChanged`. If nothing changed, nothing is written.
- Collections: `create_collection(name, parent)`, `rename_collection`, `set_collection_color`, `set_collection_parent` (refuses cycles), `delete_collection(id, delete_contents)` (cascades to sub-collections), `collections() -> Vec<CollectionInfo>` (with live counts), `collection_record`.
- Files:
  - Import: `import_file(path, title, collection) -> SaveResult { favorite_id, already_in: Option<DedupeHint> }` and `import_file_with(path, ImportOptions)`.
  - Access: `set_thumbnail(id, jpeg)`, `file_path(hash)`, `favorite_file_path(id)`, `local_state(id) -> LocalState::{None, Local, Remote, Downloading{have}}`.
  - Phone policy: `set_keep_offline`, `request_download`, `mark_opened`, `mark_asset_peer_verified(hash)`, `is_unreplicated_local_asset(hash)`, `evict_for_space(target, now)`.
  - Cleanup: `gc_assets()`, `recover()`.
  - Tests: `set_free_space_override(Option<u64>)`.
- `impl AssetStore for Store`: `presence`, `read_chunk`, `write_chunk` (offset must equal the current length; on disk full returns `NoSpace` and rolls back to the previous length), `finish` (SHA-256 and size check, then atomic rename; on mismatch deletes the partial file and returns `false`), `discard_partial`, `wanted` (by profile, smallest first), `free_space`.
- `impl SyncStore for Store`: all trait methods.
  - `changes_since` returns each record at most once with its current state, ordered by its latest change.
  - `put_merged` replaces conflicts, emits `ItemArrived` the first time a live favorite from another device arrives, and is a no-op for identical records. It rejects a stale merge (see §3).
  - Extras: `peer_cursors()`, `member_names()`, `device_display_name(dev)`.
- Conflicts: `conflicts(id)`, `resolve_conflict(id, ConflictChoice::{A, B, KeepBoth}) -> Option<RecordId>` (the copy made by KeepBoth).
- History (`store.history()`): `record(NewClip, &HistoryPolicy)`, `list(search, offset, limit)`, `get`, `count`, `set_pinned`, `remove`, `clear` (keeps pinned clips), `cleanup(policy, now)`, `mark_source_missing`, `cache_bytes`.
  - On `Store`: `record_clip` (applies settings, the history on/off switch and excluded apps), `history_policy()`, `favorite_from_history(clip_id, resolved_path)`.
- Settings and maintenance: `get_setting` / `set_setting` (JSON), `settings()` / `update_settings(&Settings)` (mirrors the Swift `Settings`), `storage_report()`, `duplicate_suggestions()`, `compact_change_log()`, `run_maintenance(now)`.

### `lp-cli` (`core/crates/lp-cli`, binary `lp`)

Global flags: `--dir <DIR>` (or `LP_DIR`), `--phone`, `--json`. Subcommands: `init --name`, `info`, `add-text`,
`import`, `list [--q --kind --collection --limit --offset]`, `search`, `show`, `edit`, `tag`, `pin`, `move`,
`delete`, `restore`, `purge`, `trash`, `collection {list,add,rename,delete}`,
`history {add,list,star,pin,remove,clear}`, `gen-library --count N [--files K --seed S]`, `bench [queries…]`,
`report`, `duplicates`, `maintenance`, `changes [--since --limit]`.

Errors map to exit codes: 2 = invalid, 3 = not found, 4 = source missing, 5 = no space. To add a
command, add a variant to `Command` and an arm to `run`.

## 2. Build and test

```sh
source scripts/env.sh
cd core
export CARGO_TARGET_DIR=$PWD/target/store
cargo test -p lp-store -p lp-cli
# TC35 benchmark at 100,000 favorites:
cargo test -p lp-store --release --test search -- --ignored --nocapture
# CLI: 100k-item test library in one command
cargo run --release -p lp-cli -- --dir /tmp/lib init --name Bench
cargo run --release -p lp-cli -- --dir /tmp/lib gen-library --count 100000
cargo run --release -p lp-cli -- --dir /tmp/lib bench
```

Results: 32 tests pass, plus 1 ignored benchmark. The tests break down as 4 unit tests, `assets` 8, `history` 4, `library` 6, `search` 2, `sync` 7 and CLI end-to-end 1. Clippy is clean for both crates.

| Area | Test(s) | PRD |
|---|---|---|
| CRUD; edit and change log in one transaction; failed batch rolls back log and rows; HLC and device survive restart | `library::*` | |
| Import streams, hashes and dedupes ("Already saved in Work"); bytes stored once; source deleted and favorite intact | `assets::import_streams_hashes_and_dedupes` | TC10, TC02 |
| Missing source or directory creates nothing | `assets::missing_source_creates_nothing` | TC05 |
| Free-space refusal | `assets::no_space_refuses_import` | TC24 |
| Crash mid-import (temp file plus orphan asset plus stale partials, then reopen) | `assets::crash_mid_import_leaves_no_broken_favorite` | TC05, TC24 |
| `write_chunk` offset check, simulated disk full, resume across reopen, `finish` hash and size failure | `assets::write_chunk_finish_and_verification_failure` | TC11, TC12, TC24 |
| `wanted()` per profile, threshold setting, keep offline, request | `assets::wanted_by_profile` | TC39 (local side) |
| Eviction rules (keep offline, recently opened, unverified local file) | `assets::phone_eviction_rules` | |
| Trash, restore, purge into tombstone, 30-day expiry, tombstone drop | `library::trash_restore_purge_and_expiry` | TC37, TC38 (local side) |
| FTS in English; Chinese 1, 2 and 3+ characters; tags and notes; filters; paging | `search::english_and_chinese_queries` | |
| History: dedupe, pin, file reference (0 bytes), name-only, cache caps, cleanup never touches library | `history::*` | TC01, TC03, TC04, TC09, TC44 |
| SyncStore round trip converges; no relay ping-pong; stale merge rejected; membership; cursors | `sync::*` | |
| Conflict A / B / KeepBoth; a local edit clears the conflict | `sync::resolve_conflict_choices` | TC15 (local side) |
| Duplicate suggestions, never merged | `sync::duplicate_suggestions_never_merge` | TC42 |

**Search timings (TC35, target ≤ 500 ms).** Release build on this Mac, 100,000 generated favorites, worst of 3 runs, 200-row page:

| Query | Path | In-process (test) | `lp bench`, warm process |
|---|---|---|---|
| `invoice` (English) | FTS trigram | 4–12 ms | 6 ms |
| `服务器`, `销售报告` (Chinese, 3+ characters) | FTS trigram | 1 ms | 1–2 ms |
| `销售` (Chinese, 2 characters) | LIKE fallback | 21–24 ms | 19–30 ms |
| `菜` (1 character) | LIKE fallback | 21–23 ms | 19 ms |
| `qu` (English, 2 characters) | LIKE fallback | 19 ms | 27 ms |
| `客户 计划` (two short terms) | LIKE + LIKE | — | 39 ms |
| `鲸鱼` (no match, full scan) | LIKE fallback | 26–29 ms | 34 ms |
| First page, no query | index | 0 ms | — |

- Right after generating the library (cold OS cache), the slowest query was 166 ms.
- Generating 100k favorites takes 3.3 s (5.9 s through the CLI with 20 files), and the library is about 260 MB (database plus FTS).
- The LIKE fallback meets the target with a wide margin, so **no bigram side index was added**.

## 3. Deviations from the architecture

- **Thumbnails are ordinary assets** (`assets/…`, referenced by `AssetRef.thumb`), not `thumbs/<sha>.jpg`, as the brief asked. `set_thumbnail` is a local edit of the `asset` field.
- **`changes_since` uses each record's `last_change_seq` column**, not a GROUP BY over `change_log`. This is equivalent because the current state is sent, and acking `last_seq` covers every record whose latest change is ≤ it. `change_log` is still appended in every transaction. `compact_change_log()` (run in maintenance) keeps the latest row per record.
- **`put_merged` is a no-op for identical records.** Without this, relayed records would bounce between peers forever.
- **`put_merged` rejects stale merges.** If the stored record's vv is not covered by the incoming one (a local edit landed between `get` and `put_merged`), it returns `CoreError::Invalid("stale merge: …")` so the engine re-merges instead of losing the edit.
- **Startup recovery is limited to `import-tmp/` and `partial/`.**
  - At startup, everything in `import-tmp/` is deleted. Partial files are kept only if they are resumable: the hash is still referenced and the asset is not complete.
  - The full walk of `assets/` runs in `gc_assets()` / `run_maintenance()`, not at every launch, because walking 100k files would delay launch. That walk deletes unreferenced files and files whose size differs from the recorded size.
  - Maintenance only removes import temp files older than 24 h, so running imports are safe.
- **Partial downloads have no `.json` sidecar.** The resume offset is the `.part` length, and `write_chunk` truncates back after a failed write.
- **List order is pinned first, then newest *created*.** Editing a note does not reorder the list.
- **The short-query fallback also covers the file name.** It scans a narrow side table (`fav_short`: title, tags, file name, first 200 body characters).
- **Trash expiry is a local edit** (a new dot) on each device. lp-sync's "purged dominates" rule makes concurrent purges converge.
  - Purge clears content and `extra`, as `lp_sync::merge::purge_favorite` does, and keeps id, vv, dots and `deleted`.
  - `resolve_conflict` removes `extra["_lp_siblings"]` (lp-sync's sibling key) because the new dot covers every sibling.
- **Device name:** the name in `StoreOptions` is used only when the data directory is created. After that the stored name wins, and `set_device_name` changes it.
- **Dedupe hint:** `DedupeHint.collection_name == None` means Unsorted. The hint only considers live favorites.
- **Collection delete cascades to sub-collections.** A restored favorite whose collection is gone returns to Unsorted.
- **`record_clip` returns `None` for an excluded source app**, in addition to the history on/off switch.
- **The `Profile` enum lives in `lp-store`**, not in `lp-model`.

## 4. Contract requests (lp-model, for the lead)

1. **Thumbnail size.** `AssetRef.thumb` is `Option<AssetHash>` with no size, so `wanted()` reports thumbnails with `size: 0`, meaning unknown. `AssetStore::finish(hash, 0)` then skips the size check, and the hash alone verifies. Request: `thumb_size: Option<u64>` in `AssetRef` (serde default), or document that `expected_size == 0` means unknown.
2. **A stale-merge error.** Add `CoreError::Stale` (or document `Invalid("stale merge…")` on `SyncStore::put_merged`) so lp-sync can retry the merge when a local edit races a merge.
3. **Canonicalize local edits.** Move `normalize_favorite` / `purge_favorite` (sibling handling for `extra["_lp_siblings"]`) from lp-sync into lp-model, or confirm that lp-store may depend on lp-sync, so local edits can canonicalize siblings.
   - Today lp-store drops stale siblings only on resolve and purge.
   - Other local edits leave stale siblings in `extra` until the next merge normalizes them. The stored conflicts table is pruned correctly either way.
4. **Thumbnail conflicts (needs a design decision).** A thumbnail is an edit of the `asset` field. If two devices generate thumbnails for the same favorite concurrently, lp-sync will raise an asset conflict. Suggestion: make `thumb` its own LWW field, or have lp-sync merge siblings that differ only in `thumb` as LWW. Until then, only the device that imports a file should create its thumbnail.

## 5. Known gaps / TODOs

- There is one reader connection, not a pool, so long reads serialize with other reads. Writes are unaffected (WAL).
- Free space comes from `statvfs`. On iOS the app may prefer `volumeAvailableCapacityForImportantUsage` and can pass it via `set_free_space_override`.
- Bookmark resolution, iOS Data Protection classes and the `inbox/` Share Extension ingest belong to the apps or FFI. `favorite_from_history` takes an already resolved path.
- History is missing two parts of the policy:
  - "Source content changed, confirm current version" (PRD §3.4) is not implemented.
  - The "skip concealed" setting is stored but must be applied by the clipboard monitor.
- `ListQuery` has no date filter yet. Architecture §5.5 mentions one; it would be one more SQL condition.
- Tombstone lifecycle (ack tracking across members, the 90-day stale rule) is SYNC-06. The store provides `drop_tombstones(ids)` and peer cursors with `needs_full_reconcile`.
- `evict_for_space` decides "recently opened" from `mark_opened`, which the apps must call when a file is opened.
- Dependencies resolved by cargo: rusqlite 0.32.1 (bundled SQLite with FTS5), serde_json 1.0.154, clap 4.6.10, and tempfile 3.27.0 (dev). Cargo picked the newest compatible versions into the shared `Cargo.lock`. Pin them if the two-week rule must hold strictly.
