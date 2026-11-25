# core-integration — contract changes, `lp-node`, sync CLI, end-to-end tests

Owner (this task): `core/crates/lp-model`, `lp-store`, `lp-sync`, `lp-crypto`, `lp-net`, `lp-node`,
`lp-cli`, this file, and decision records in `docs/architecture.md` (§14).

## 0. Action needed by the lead: lp-ffi does not compile until this patch is applied

`CoreEvent` gained a variant (`TransferPaused`), and `lp-ffi/src/events.rs` matches on it
exhaustively. Editing lp-ffi was outside my ownership (the edit was refused), so
`cargo build -p lp-ffi` and `scripts/build-core.sh` fail with
`non-exhaustive patterns: CoreEvent::TransferPaused { .. } not covered` until this is applied:

```rust
// crates/lp-ffi/src/events.rs — in `pub enum FfiEvent`, after TransferFinished:
    /// An incoming transfer paused (resumes later). `reason`: `no_space` (then `needed` bytes
    /// are required), `network_not_allowed` or `disconnected`.
    TransferPaused { hash: String, reason: String, needed: u64 },

// in `impl From<CoreEvent> for FfiEvent`, before the VersionMismatch arm:
            CoreEvent::TransferPaused { hash, reason } => {
                let (reason, needed) = match reason {
                    lp_model::PauseReason::NoSpace { needed } => ("no_space", needed),
                    lp_model::PauseReason::NetworkNotAllowed => ("network_not_allowed", 0),
                    lp_model::PauseReason::Disconnected => ("disconnected", 0),
                };
                Self::TransferPaused { hash: hash.to_hex(), reason: reason.to_string(), needed }
            }
```

The apps switch on LocalPocketKit's own `CoreEvent`, not on `FfiEvent`, so the new Swift enum
case breaks no Swift code. All other tests and builds below exclude lp-ffi.

## 1. What was built

### Contract changes (lp-model), each one wire-compatible

| Change | Decision |
|---|---|
| `SyncStore::merge_put(kind, id, &mut MergeFn) -> Result<bool>` with `MergeBase { local, conflicts, collected }` | The merge closure runs **inside one store write transaction** (lp-store: the immediate SQLite transaction under the writer mutex; MemStore: its lock), so a local edit can never land between "read" and "write" and be lost. `Ok(None)` or an identical result writes nothing. The closure must not call back into the store. |
| `put_merged` kept as a **provided** trait method (on top of `merge_put`) | For tools and tests only. It still refuses a stale record with `CoreError::Invalid("stale merge…")`. Nothing matches on that string any more (the engine uses `merge_put`), so no dedicated error variant was added. |
| `SyncStore::was_collected(id)`, plus `MergeBase::collected` | lp-store keeps the `collected` table (migration 2). `drop_tombstones` records the ids it drops. When a favorite arrives whose id was collected here, the session stores a **purged tombstone** instead of the record (TC16/TC43). Relaying that tombstone also purges it on the stale member. This closes core-sync's known gap ("stale member edited a collected favorite"). |
| `CoreEvent::TransferPaused { hash, reason: PauseReason }` where `PauseReason::{NoSpace { needed }, NetworkNotAllowed, Disconnected }` | lp-sync emits `NoSpace` instead of `TransferFinished { ok: false }` (TC24). lp-node emits `NetworkNotAllowed` or `Disconnected` for incoming downloads still in flight when a session ends (gate closed, peer gone, background, shutdown). A failed verification is still `TransferFinished { ok: false }`. |
| `AssetRef.thumb_size: Option<u64>` (`#[serde(default)]`) | Chosen over "0 = unknown". Before this change, thumbnails had size 0, and the session's bound check (`have + len > size`) failed **every** thumbnail download. The size is now written by `set_thumbnail`, stored in the new column `favorite.thumb_size`, and reported by `wanted()`. Thumbnails without a size (records from before this change) are not downloaded. `finish` now always checks the size, and a 0-byte file finishes without any chunk. |
| Thumbnails | **Only the device that imported a file makes its thumbnail.** `Store::set_thumbnail` returns `Invalid` when `origin_device != this device`. This avoids concurrent writes to the `asset` field, which would show up as a conflict. Documented on `AssetRef.thumb`. |
| lp-store uses lp-sync's rules (lp-store now depends on lp-sync; lp-sync still depends only on lp-model) | Local edits call `merge::normalize_favorite`. A purge calls `merge::purge_favorite` (the same canonical tombstone as merges). Stored conflicts after a local edit come from `merge::conflicts_of`, and the old `prune_conflicts` was removed. `Store::collections()` returns the **repaired tree** (`collections::effective_parents`, TC36). |
| `ItemArrived` | Emitted only by the sync session, which knows atomically inside `merge_put` that the record is new. The store no longer emits it, which avoided duplicates. |
| `MemberEntry.prev` (crypto request, causal links) | **Not implemented; documented as v2.** Signatures would have to cover `prev` (new signing bytes), and `accept_members` would need new causal rules. That is security-critical work which needs the external review (protocol.md O1/O2). The conservative "already removed" rule stays. |
| Clippy | `#[allow]` on `FavoriteRecord::new` (too many arguments) and `SyncRecord` (large variant), which were pre-existing. |

### lp-sync additions

- `SessionCtx.control: Arc<SessionControl>`, which has two signals:
  - `membership_changed`: the session re-sends `members` + `group_config` mid-session, and ends with `NotMember` if the peer was removed. This is how a removal, rename or password change reaches connected members, and how a removed device that is still connected is told at once.
  - `wind_down`: the session switches to `UntilIdle`, starts no new downloads, and ends with `bye` once both sides are idle (phone going to the background).
- Merging uses `merge_put`, including the full-reconciliation purge, and applies the collected-id rule.
- New tests:
  - `stale_member_edit_of_collected_favorite_is_not_resurrected`
  - `membership_push_tells_removed_peer`
  - `wind_down_ends_persistent_session_when_idle`
  - The TC24 test now asserts `TransferPaused`.

### lp-store additions

- Migration 2 adds `favorite.thumb_size` and the `collected(id)` table.
- `merge_put`, `was_collected`, `collectable_tombstones(max_seq)`, `clear_membership_log()`.
- New test file `tests/contract.rs` (6 tests).

### lp-net

Host names were already supported: `Endpoint` and `dial_endpoint` resolve through the OS resolver, which also resolves mDNS `.local` names on Apple platforms. Added the test `peer_dialer_resolves_host_names` (`localhost`, dual-stack listener).

### `lp-node` — the running core

`Node` is `Clone + Send + Sync`. It runs on the Tokio runtime it is started on. The FFI should start it with `CoreRuntime::run(Node::start(cfg))` and keep the handle.

```rust
// lifecycle
Node::start(NodeConfig { data_dir, device_name, device_kind, profile, secrets: Arc<dyn SecretStore>,
                         events: Arc<dyn EventSink>, listen_port: Option<u16>, listen_addr: Option<IpAddr>,
                         network_allowed: bool, tuning: Tuning }) -> Result<Node>          // async
node.shutdown()                                                                     // async
node.store() -> &Arc<Store>          // library, history, collections, settings, reports (sync)
node.blocking(|s: &Store| ...)       // async helper: run a store call on the blocking pool
node.device_id(), node.short_code(), node.listen_port(), node.wait_listening(timeout)
node.discovery_info() -> Option<DiscoveryInfo { service_type, instance_name, port, txt }>

// platform hooks
node.set_network_allowed(bool)       // Wi-Fi/Ethernet rule → gate (TC40)
node.set_foreground(bool)            // phone: wind down, close after grace; foreground: reconnect + sync
node.set_sync_paused(bool)           // persisted setting
node.peers_changed(Vec<DiscoveredPeer { host, port, short_code, group_tag, instance_name }>)
node.add_static_peer("host:port") / remove_static_peer / static_peers()   // persisted
node.sync_now(), node.notify_local_change(), node.notify_membership_changed(), node.notify_assets_changed()

// group
node.create_group(pw)                 // async; Argon2id on the blocking pool
node.join("host:port", pw) -> JoinResult { admitter_name, members }   // async
node.remove_member(&DeviceId)         // signed Remove; connected members/removed device told at once
node.change_password(pw)              // async; epoch+1, new salt/verifier/group secret
node.reveal_password() -> Option<String>
node.rename_this_device(name)         // local name + signed Rename
node.group_state() -> GroupState { in_group, removed, this_device, this_name, epoch, members: Vec<MemberInfo>,
                                   password_change_recommended, password_known, join_failures, short_code }

// status
node.sync_status() -> SyncStatus { phase: NoGroup|RemovedFromGroup|Paused|WaitingForNetwork|Offline|Syncing|UpToDate,
                                   online_peers, total_peers, pending_changes, transfers_in_flight }
node.delivery(&id) -> FavoriteDelivery { state: Synced|Sending|Waiting|Conflict|OnlyHere, lines: Vec<DeviceLine> }
node.delivery_states(&[id]) -> Vec<DeliveryState>     // list badges
//   DeviceStatus: SavedHere | DownloadsWhenOpened | Downloading{have,total} | UpToDate | Sending
//                 | WaitingForNetwork | Paused | Offline | UpdateRequired       (codes, not words)

// files and maintenance
node.ensure_local(&id) -> LocalState       // on-demand download (requests + wakes sessions)
node.set_keep_offline(&id, bool)
node.run_maintenance() -> NodeMaintenanceReport  // async; also periodic (Tuning::maintenance_interval, 6 h)
```

`Tuning` covers: session config, the KDF (`KdfParams::INSECURE_TEST` only in tests), connect and handshake timeouts, dial and reconnect back-off, join timeout, maintenance interval, background grace (25 s), phone minimum free space (1 GiB), and `frame_tap` (a test hook that sees every plaintext frame).

**Inside the node:**

- **Hub** (the node's event sink, shared by the store and every session):
  - It forwards every event to the app.
  - `LibraryChanged` (a local edit, or a merge in any session) wakes every session. Editors never need to "kick" sync, and records from one peer are relayed to the others within the 300 ms batch delay.
  - `MembersChanged` makes every session push `members` + `group_config` (`SessionControl::membership_changed`).
- **Two gates** (lp-net `NetworkGate`):
  - `gate` = network allowed ∧ ¬paused ∧ ¬removed ∧ ¬shut down ∧ (desktop ∨ foreground). It drives the listener, the dialers and admission of new sessions.
  - `session_gate` is the same but stays open during the phone's background grace. Sessions end when it closes.
  - Bonjour advertising follows `discovery_info()`, which is `None` while `gate` is closed.
- **Removal:**
  - A session that ends with `RemovedFromGroup`, or a peer log that no longer lists this device, sets `removed` (persisted as setting `node.removed`).
  - All sync then stops, and the data is kept.
  - `create_group` and `join` are allowed again from that state: they clear the old configuration and membership log.

### Connection preamble (first plain lp-net frame, exactly 16 bytes)

```
"LPv1" | kind: 'J' (join) or 'S' (sync) | 0 0 0 | nonce: u64 big-endian (0 for join)
```

- **Join:**
  - `lp_crypto::join`/`admit` run over plain frames, using the node's `RateLimiter` keyed by the canonical peer IP.
  - The new entry is persisted before the welcome is sent.
  - `WrongPassword` and `TooManyAttempts` increment `join_failures` and emit `JoinAttemptFailed { attempts }`.
  - The connection closes afterwards, and the joiner dials a sync connection to the same address. That address is saved as a static peer, so the joiner reconnects after a restart even without Bonjour.
- **Sync:**
  - Noise XX with `session_prologue(group_id)` (a different group fails the handshake).
  - Then the peer's static key is looked up in the membership log:
    - unknown key → close at once (TC17);
    - our own key → self-connection, and that dialer parks;
    - **a removed member's key** → an "eviction" session (`UntilIdle`, short timeout). It exchanges hello and members, so the removed device learns its removal; our side ends with `NotMember` before any configuration or record is sent;
    - a current member → `run_session` (persistent).
- **One session per peer:** each connection's key is `(initiator == lower DeviceId, nonce)`. Both ends compute the same key, and each keeps the larger one and closes the other. The lower id's connection therefore wins deterministically, and two connections from the same side are settled by the nonce. A dialer whose connection lost waits until the winning session ends before it dials again (no churn; tested).
- **Dialers:**
  - One lp-net `PeerDialer` per key: `mdns:<instance>` for Bonjour results whose `g` tag matches today ±1 day (our own instance is skipped), or `static:<host:port>`.
  - Each session runs in its own task, so removing a dialer never cuts a running session.
  - Reconnect delay:
    - 200 ms after a session that lasted ≥ 10 s;
    - otherwise the reconnect back-off (0.5 s up to 30 s);
    - 5 min after a version mismatch.
  - "Gate opened" and `sync_now()` cut these delays short.

### Discovery (matches the apps' `DiscoveryTXT`)

- Service `_localpocket._tcp`.
- Instance `lp-<12 hex>`: random per install, stored as setting `node.instance`.
- TXT keys:
  - `v` = protocol version;
  - `k` = kind (`mac`, `iphone`, …);
  - `n` = generic name ("Mac", "iPhone": never the user's device name, §8.5);
  - `c` = short code (4 digits from SHA-256 of the device's Noise key);
  - `g` = rotating group tag (absent without a group or when removed).
- `DiscoveredPeer.host` can be a `.local` host name (a trailing dot is trimmed); it is resolved by the system resolver.

### Maintenance (`run_maintenance`)

1. Store maintenance: trash expiry after 30 days, history cleanup, orphan sweep, change-log compaction.
2. Members unseen for `STALE_MEMBER_MS` are marked `needs_full_reconcile`.
3. Tombstones up to `safe_tombstone_seq` are dropped and remembered in `collected`. That value is computed over current, non-removed members; removed members do not hold collection back, and stale members are ignored.
4. On phones, files are evicted when free space falls below `phone_min_free_bytes`.

### lp-cli

New commands:

- `lp serve [--port P] [--bind IP] [--peer host:port …]`
  - Prints events: JSON lines with `--json`; titles are never printed.
  - Polls the database every 250 ms, so changes made by other `lp` processes sync.
  - Stops on Ctrl-C; the hidden flag `--until-stdin-closes` is for scripts.
- `lp group create --password …` (hidden flag `--insecure-test-kdf`)
- `lp group show-password`
- `lp join host:port --password …`
- `lp members`
- `lp remove <id|prefix|name>`
- `lp status`
- `lp passwd --password …`

Keys and the group configuration are stored in `<dir>/secrets` (`FileSecretStore`).

## 2. Build and test

```sh
source scripts/env.sh
cd core
export CARGO_TARGET_DIR=$PWD/target/integ
cargo test --workspace --exclude lp-ffi --features lp-sync/testkit      # everything (~23 s wall)
cargo test -p lp-node -- --nocapture                                     # e2e with timings
cargo clippy --workspace --exclude lp-ffi --all-targets --features lp-sync/testkit   # clean
LP_SIM_SEEDS=1000 cargo test -p lp-sync --features testkit --test sim -- sim_many_seeds --nocapture
```

Results (25 Nov 2026, debug build, Apple silicon):

- **Workspace (excluding lp-ffi): 181 tests pass, 0 fail, 3 ignored benchmarks.** The lp-node e2e suite (12 tests) was rerun 5 or more times with no failure.
- Simulator, 1,000 seeds: passed in 7.6 s. Numbers: 41,564 sessions, 1,248 cut, 5,176 file transfers, 1,990 full reconciliations, 187 tombstones collected.
- Clippy is clean.

| Test (`lp-node/tests/e2e.rs`) | PRD | Measured |
|---|---|---|
| `join_then_first_merge_then_live_sync`: wrong password fails and is counted (JoinAttemptFailed 1); right password joins; two filled libraries (12 each, incl. same note and same file) merge to 24 on both with duplicate suggestions; files transfer; a note each way | TC31, TC42, TC07, TC13 | join ≈ 2 ms (test KDF); first merge ≈ 22 ms; A→B 285–305 ms, B→A 280–306 ms (300 ms batch delay) |
| `large_file_resumes_after_restart`: 32 MiB file; B is shut down mid-transfer (TransferPaused, partial kept, no failure event); restarted on the same data → resumes from the partial offset, verifies, bytes identical | TC12, TC11, TC25 | resume of the rest ≈ 240–260 ms (resumed at 9–11 MiB) |
| `network_gate_queues_and_catches_up`: gate off → sessions end, listener closed, no advert, status WaitingForNetwork, delivery lines "WaitingForNetwork", 5 pending; edits on both sides; gate on → catch-up; TXT keys `v k n c g` | TC13, TC40 | catch-up 65–440 ms |
| `delete_restore_and_conflicts`: delete → in Recently Deleted on both; restore on the other → live on both; concurrent title edits apart → identical conflict on both, same live value, delivery `Conflict`; resolve → cleared on both | TC37, TC15 | — |
| `collection_move_cycle_is_repaired_identically`: X→Y on one, Y→X on the other → same acyclic tree | TC36 | — |
| `remove_member_then_change_password` (3 nodes): removed device gets RemovedFromGroup and keeps data; third device learns the removal; "change password" recommended; removed device can't sync even when it dials; password change reaches C (epoch 2); old password → WrongPassword; new password → rejoins and catches up | TC18, TC26, TC33 | removal reached the connected removed device in ≈ 23 ms |
| `non_members_are_refused`: stranger with the right group id but unknown key is closed right after Noise; a device of another group never syncs | TC17 | — |
| `history_never_crosses_the_wire`: every plaintext frame (sync and join) on both nodes is inspected: history text never appears, favorites do (incl. a starred clip) | TC27 | — |
| `phone_background_and_foreground`: background → pending change delivered, then sessions close and stay closed; foreground → reconnect and catch up | D6, §10.3 | — |
| `maintenance_collects_acknowledged_tombstones`: purged tombstone collected on both once acked; `was_collected` | TC16, TC38 | — |
| `mutual_dialing_keeps_one_session`: both dial each other → one session per pair, no churn, sync works | §6.3 | — |
| `bonjour_results_are_dialed_by_group_tag`: wrong/missing `g` not dialed, own instance skipped, matching tag dialed via a host name | §8.5 | — |
| `lp-cli/tests/cli.rs::two_serve_processes_sync_a_note`: two real `lp serve` processes; `lp join` wrong then right password; note both ways; `members`, `status` | NET-02 | whole test ≈ 1.4 s |

## 3. Deviations from the architecture and the briefs

- **lp-store depends on lp-sync**, so local edits use the same rules as merges.
- **Collection cycles** are repaired on read in `Store::collections()`. Nothing is written for the repair.
- **TXT `n`** is the generic kind name. This follows the apps' `DiscoveryTXT` and architecture §8.5.
- **The joiner's admitter address is saved as a static peer** (setting `node.static_peers`), in addition to Bonjour.
- **No new event variants beyond `TransferPaused`.** `PeerStatus` is emitted when a peer's first session starts or its last session ends. `DeliveryChanged` is emitted twice on an ack, once by the store and once by the session. That is harmless; the UI re-queries.
- **Phone background:** new sessions stop at once; running ones wind down and are closed after `background_grace`. A large download in flight is cut at the deadline and reported as paused (`Disconnected`), then resumes later.
- **`Node::start` uses the caller's runtime** and does not create one. In the FFI, that is `CoreRuntime`.

## 4. Contract requests / follow-ups for others

1. **lp-ffi:** the patch in §0. Then wrap `Node`. Each async method maps to `self.rt.run(...)`; `Node::store()` calls go through `spawn_blocking`.
2. **`docs/protocol-sync.md`**, owned by core-sync (I did not edit it), needs three updates:
   - §2.5 should say `TransferPaused { NoSpace }` instead of `TransferFinished { ok: false }`;
   - §2.2 should add the mid-session `members`/`group_config` push;
   - §2.6 should add the wind-down.
3. **`docs/protocol.md`** (crypto) could add the 16-byte preamble (§3 / §4 prefix) and the eviction session for removed members.

## 5. Known gaps / TODOs

- **The join path lets any connector reach the PAKE step while a member is in a group.** Rate limits apply. The architecture's "accept joins only while *Add device* is open" (protocol.md O4) is not enforced; an `accept_joins(bool)` switch on `Node` would be a small addition.
- **Rate-limiter state is in memory**, and `join_failures` counts only since the node started.
- **Multiple processes on one data directory:** `lp serve` polls for external changes. The apps must keep to one writer process, as in §11.1.
- **`delivery_states` makes one query per id**, which is fine for one page of rows; it is not meant for whole lists.
- **TC24 on a real full disk** is covered in lp-store and lp-sync. The node-level test uses only `set_free_space_override` (not added as an e2e test).
- **Version-mismatch UI path:** a 5-minute redial and the `UpdateRequired` status are implemented but have no e2e test. lp-sync's unit tests cover the session side.
- **`MemberEntry.prev`** (causal links) is deferred to v2; see §1.
- **The periodic maintenance task** holds only a weak handle. A dropped `Node` without `shutdown()` keeps its listener task until the runtime ends, so always call `shutdown()`.
