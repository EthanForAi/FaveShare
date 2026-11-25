# core-sync — notes

Owner of `core/crates/lp-sync`, `docs/protocol-sync.md` and this file.
Plan tasks: SYNC-01…SYNC-08 (core parts), XFER-01…XFER-03.

## 1. What was built

`lp-sync` depends only on `lp-model` (plus tokio, serde/ciborium, tracing; `sha2` for the
testkit). It does not depend on lp-store, lp-crypto or lp-net.

| Module | Public API | Notes |
|---|---|---|
| `merge` | `merge_favorite(local, remote, local_conflicts) -> MergeResult{record, conflicts, changed}`, `merge_collection`, `merge_lww`, `conflicts_of`, `normalize_favorite`, `purge_favorite`, `validate_*`, `CONFLICTS_KEY` | Pure. Commutative, associative, idempotent (proptests). |
| `collections` | `resolve_cycles(&[CollectionRecord]) -> Vec<ParentFix>`, `effective_parents`, `effective_collection` | Deterministic tree repair on read (TC36). |
| `protocol` | `Message` (19 types), `Envelope`, `decode`, `negotiate`, `CAPABILITIES` | CBOR envelope `{v, t, m}`; unknown types ignored. |
| `session` | `run_session(tx, rx, SessionCtx) -> Result<SessionOutcome>`, `SessionConfig`, `SessionMode::{Persistent, UntilIdle}`, `EndReason` | Handshake, membership, config, records, full reconciliation, file transfer, idle/ping/bye. |
| `claims` | `DownloadClaims` | One per device, shared by its sessions (one download per hash at a time). |
| `delivery` | `is_delivered(last_change_seq, sent_acked_seq)`, `delivery_state(..)`, `is_stale`, `safe_tombstone_seq(member_cursors, now, local_seq)` | |
| `duplicates` | `find_duplicates(&[FavoriteRecord]) -> Vec<DuplicateGroup>`, `normalize_text` | SYNC-08 / TC42 detection only. |
| `edit` | `set_title`, `set_body`, `set_asset`, `set_notes`, `set_pinned`, `set_collection`, `delete`, `restore`, `add_tag`, `remove_tag`, `resolve_conflict`, collection edits | Local edits that stamp a new dot. lp-store should use them (see contract requests). |
| `cancel` | `CancelToken` | Small watch-based token (no tokio-util). |
| `testkit` (feature `testkit`) | `MemStore`, `MemAssets`, `TestAuthority`, `link`/`link_with` (`LinkOptions{frame_budget, latency, bytes_per_ms}`, `LinkCut`), `RecordingSink`, `hash_bytes` | For lp-node tests too. |

`SessionCtx` = `{ store, assets, authority, peer, events, local_changes, asset_requests, cancel, downloads, config }`.
Wake sessions with `Notify::notify_one` (a stored permit is not lost while a session is busy).

## 2. Build and test

```sh
source scripts/env.sh
export CARGO_TARGET_DIR=$PWD/core/target/sync
cd core
cargo test -p lp-sync --features testkit                     # everything below
cargo test -p lp-sync --features testkit --test sim -- --ignored --nocapture   # 10,000 seeds (~80 s)
LP_SIM_SEED=1234 cargo test -p lp-sync --features testkit --test sim -- sim_replay --nocapture
LP_SIM_SEEDS=1000 cargo test -p lp-sync --features testkit --test sim -- sim_many_seeds --nocapture
```

Results (25 Nov 2026): **57 passed, 0 failed**, plus the ignored long run (10,000 seeds: passed in 78 s).
`cargo clippy -p lp-sync --features testkit --tests` is clean for lp-sync. Builds and unit-tests without the feature too.

| Suite | Tests | Covers |
|---|---|---|
| unit (26) | merge rules, 3 proptests (3 and 4 replicas × random edits × random merge orders converge to identical records and conflicts; join laws), collections, protocol round trips / unknown types / oversize, negotiation, delivery, claims, duplicates | TC15, TC28, TC36, TC41 |
| `tests/session.rs` (18) | two-way sync + delivery, relay catch-up, conflicts, delete/restore, persistent session ≤ 5 s with 300 ms batching and pings, version mismatch, unknown messages and fields, removal (RemovedFromGroup / NotMember), group-config epoch, cut-and-resume from cursor, stale member full reconciliation without resurrection, lost-cursor reconciliation, multi-thread runtime + spawn_blocking + `lp_model::memory::pair`, raw-peer protocol checks, idle timeout, first-merge duplicates | TC13, TC14, TC15, TC16, TC18, TC25, TC26, TC37, TC41, TC42, TC43 |
| `tests/transfer.rs` (10) | 2 MB transfer and verify, both directions, 20 MB cut mid-transfer and resumed from offset (only missing bytes re-sent), corrupt chunk → retry → OK, repeated corruption → failure reported, low free space → paused with nothing written, disk full mid-transfer → partial kept and resumed, unavailable on peer, on-demand request wakes a running session, **text note delivered in < 600 ms while a 20 MB file streams**, sliding window bound | TC11, TC12, TC24, TC25, XFER-01…03 |
| `tests/sim.rs` (3 + 1 ignored) | 200 seeds per run: 2–4 replicas, random edits (text, files, tags, moves, deletes, purges, conflict resolution, collection moves forming cycles), several concurrent sessions, cut links, persistent sessions cancelled at random times, partitions, clock skew, 90-day jumps (full reconciliation), corrupted chunks, tombstone collection; then full mesh; asserts identical records and conflicts, all files present and verified, acyclic identical trees, no purged favorite alive. Deterministic (single-thread runtime, paused time, seeded RNG); a failing seed prints a replay command and the last 40 steps. | TC13, TC14, TC15, TC16, TC28, TC36, TC38 |

200-seed run statistics: ~8,000 sessions (230 cut), ~8,700 record changes, ~1,000 file transfers, 360 full reconciliations, 39 tombstones collected, 34 conflicts and 120 cycle fixes left at the end, 0 failures.

## 3. Deviations from the architecture

1. **Conflicts travel inside the record.** The live value of title/body/asset is the
   last-writer-wins sibling (as the brief asked), and the losing concurrent siblings are stored
   in `extra["_lp_siblings"]` (CBOR bytes). Without this, a device that only receives the
   already-merged record could not show the conflict, so conflict sets would not converge.
   `ConflictCopy.a` is the live side, `b` the other. A sibling set is ignored once the field
   has another dot (a local edit after seeing all siblings), so stores that do not know about the
   key stay correct. `local_conflicts` is used only when the record has no siblings key.
2. **Delete vs. concurrent edit** produces no `ConflictCopy`: `deleted` is its own field, so the
   record stays in Recently Deleted with the edit merged in; restoring brings the edited version
   back. `ConflictField` has no variant for "deleted", and nothing is resurrected.
3. **Collection cycles are repaired on read**, not written: `effective_parents` gives every
   replica the same tree from the same records, without churn. "Undo the move" = that collection
   goes to the top level (the previous parent is not known).
4. **CBOR instead of Protocol Buffers** (per brief). Extra messages: `record_reply`, `asset_ack`,
   `asset_cancel`, `idle`; `index` has `more`. See `docs/protocol-sync.md`.
5. **Full reconciliation purges** favorites that the peer acknowledged earlier but no longer
   holds (the peer collected their tombstones) — this is what prevents resurrection for TC43.
6. **No-space pause** is reported as `TransferFinished{ok: false, incoming: true}` plus
   `SessionOutcome::assets_paused` (no dedicated event exists).
7. `SessionCtx` has an extra `downloads: DownloadClaims` field; `PeerStatus` events are left to
   the caller (lp-node knows about connections).
8. Unknown-field (`extra`) merge is commutative and idempotent but not strictly associative when
   three replicas write *different* values of the same unknown key concurrently (no per-key
   version exists). Known fields are fully associative.

## 4. Contract requests

1. **`lp-model` / `lp-store` — atomic merge.** `SyncStore` has no compare-and-swap, so a local
   edit that lands between the engine's `get` and `put_merged` would be overwritten. Proposal:
   `fn merge_put(&self, kind, id, f: &mut dyn FnMut(Option<SyncRecord>) -> Option<(SyncRecord, Vec<ConflictCopy>)>) -> Result<bool>`
   run under the store's write lock (the engine already does get+merge+put in one blocking
   closure, so it would switch with a few lines). Until then lp-store should take its writer
   lock for local edits and keep `put_merged` short.
2. **`lp-model` — `CoreEvent::TransferPaused { hash, needed: u64 }`** for TC24 ("Free up
   space"), instead of `TransferFinished{ok: false}`.
3. **`lp-store` — collected-tombstone memory.** A stale member that *edited* a favorite after
   the others collected its tombstone will bring it back (its change is unacked, so it is sent
   normally). Proposal: `SyncStore::was_collected(&RecordId) -> Result<bool>` backed by a compact
   set of collected ids (16 bytes each); the engine would then purge instead of accept.
4. **`lp-store` — use `lp_sync::edit` and `merge::purge_favorite`** for local edits and purges
   (or move them into `lp-model`), so local purges have the same canonical cleared form as merged
   ones, every edit (including tag removal) bumps the version vector, and conflicts are derived
   with `merge::conflicts_of`. Build the collection tree with
   `collections::effective_parents` and show favorites with
   `collections::effective_collection` (deleted collection → Unsorted).
5. **Optional, `lp-model` — a typed `siblings` field on `FavoriteRecord`** instead of the
   `_lp_siblings` extra key (same format can be kept).

## 5. Known gaps / TODOs

- The contract-request-3 case (stale member edits a collected favorite) can still resurrect it;
  covered only by documentation. The simulator collects tombstones treating every member as fresh,
  and the targeted test covers the stale member without such an edit.
- If a device is restored from an old backup **with the same device id**, full reconciliation
  may purge favorites the peer acked but the restored device no longer has. Restores should
  create a new device id (backup is P1).
- Membership is exchanged at session start (and processed if received later), but a running
  session does not push a new local membership entry by itself: lp-node should restart sessions
  (or call `run_session` again) after a local membership change.
- One download per session at a time (smallest first) and one upload at a time; throughput
  relies on the 8-chunk window. Thumbnails need a size in `WantedAsset`, which lp-store must
  provide (`AssetRef.thumb` has no size).
- User-level pause/cancel of a single download is not a session API: lp-node can drop it from
  `wanted()` and `discard_partial`, then notify `asset_requests`.
- Records larger than a 2 MiB frame (huge text bodies) cannot be sent (`CoreError::Invalid`).
- Transfer tests use 2–20 MB with 64 KiB chunks in memory; 1 GB is not exercised in tests.
