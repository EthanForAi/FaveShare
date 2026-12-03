# FaveShare — Technical Architecture (macOS + iPhone)

Version 0.1 · 25 November 2026 · Based on PRD v1.2 and the web prototype in `prototype/localpocket-prototype.html`

This document covers the first release: **macOS and iPhone only**. Windows and Android stay in the PRD but are out of scope here; the design keeps the door open for them (see §2, decision D1).

**Update 28 Nov 2026:** Android and Windows are designed in [architecture-android-windows.md](architecture-android-windows.md) (decisions D8–D12: one Kotlin / Compose Multiplatform code base for both, the same Rust core through UniFFI Kotlin bindings, no protocol change).

Companion document: [development-plan.md](development-plan.md) breaks this architecture into tasks.

---

## 1. Scope of the first release

| In scope (PRD P0, Mac + iPhone) | Out of scope for this release |
|---|---|
| Clipboard History on the Mac (reference-first, bounded cache) | Windows and Android apps |
| History on iPhone (capture on app open + Paste button) | Encrypted backup/restore (P1) |
| Favorites: text, links, images, video, files; collections, tags, search, edit, pin | Comprehensive bulk operations (P1) |
| Recently Deleted (30 days, synced) | Full revision history, OCR, selective sync (P2) |
| Sync group joined with one group password; teams: people, "Only me" or Team collections | iPad-specific layouts (iPhone layout runs on iPad) |
| Two-way sync, conflict copies, offline catch-up | Remote analytics |
| Chunked, resumable, verified file transfer | |
| iPhone: large files download on demand, Wi-Fi only | |
| Mac quick panel, global hotkey, menu bar, drag-out, start at login | |
| iPhone Share Extension (import) and share sheet (export) | |
| Mac App Store build **and** direct-download build | |

PRD test cases that apply to this release: all 45 except TC06 (Windows) and TC34 (Android), reading "phone" as iPhone and "desktop" as Mac. TC08 and TC09 mention four platforms and are run for Mac and iPhone only.

---

## 2. Key decisions

These are the choices that shape everything else. Each one states what was chosen, why, and what the alternative would cost.

### D1. Shared core in Rust, native SwiftUI apps on top — confirmed 25 Nov 2026

- **Chosen:** one Rust library holds storage, search, the sync engine, the protocol and cryptography. The Mac and iPhone apps are native Swift/SwiftUI and call the core through generated Swift bindings (UniFFI).
- **Why:** the sync engine is the hardest part of the product to get right, and the PRD plans Windows and Android later. A second hand-written sync engine in another language is the most likely source of data-loss bugs. Rust runs on all four platforms, so the engine is written and tested once.
- **Why not Tauri/React for the Mac UI (the PRD's v1.1 proposal):** the Mac app is mostly system integration: pasteboard, menu bar, floating quick panel, drag-out, sandbox bookmarks, share menu. Those are simpler and more reliable in AppKit/SwiftUI, and SwiftUI code and design tokens are shared with the iPhone app. Tauri can be reconsidered for Windows. (28 Nov 2026: Windows and Android use Kotlin and Compose Multiplatform instead; see architecture-android-windows.md D8.)
- **Alternative considered — all Swift, no Rust:** about 2–3 weeks faster for this release (no bindings, one toolchain), but the core would have to be rewritten for Windows/Android. Rejected; the product owner confirmed the Rust core on 25 Nov 2026.

### D2. Two separate databases: `library.sqlite` and `history.sqlite`

History lives in a different file from the library, and the sync engine never reads it directly. The only way out is the clipboard offer (`ClipSource`): new clips are offered to devices of the same person and never to anyone else, and only while clipboard sharing is on. With it off, "History never syncs" (TC27) holds as before.

### D3. State-based sync with per-record version vectors

Devices exchange the current state of changed records, not a log of operations. Each record carries a version vector, and each field carries the "dot" (device, counter) of its last write. This detects concurrent edits exactly (needed for conflict copies), merges edits to different fields automatically, and makes sync idempotent: receiving the same record twice is harmless.

### D4. Join with a password-authenticated key exchange, then device keys

The group password is used only in the join step, inside a PAKE, so someone recording the network traffic cannot guess the password offline (TC32). After joining, devices authenticate each other with their own long-term keys; the password is never sent and is not used for normal sync.

### D5. Content-addressed asset store

Every file is stored once under its SHA-256. Favorites point to hashes. This gives deduplication (TC10), integrity checks (TC12) and resumable transfer for free, and it lets the iPhone hold a favorite's metadata and thumbnail without the file (TC39).

### D6. Foreground-first sync on iPhone

iOS does not allow a continuously running LAN service. The iPhone syncs when the app is open, finishes in-flight work in the short background window iOS grants, and uses background refresh only as a bonus. The UI always says honestly what is and is not on the phone.

### D7. Minimum OS versions

macOS 14 and iOS 17. This allows `MenuBarExtra`, `SMAppService`, the Observation framework, `UIPasteControl` and `PhotosPicker` without fallbacks.

---

## 3. System overview

```mermaid
flowchart LR
  subgraph Mac["macOS app (Swift)"]
    MUI["SwiftUI + AppKit UI<br/>main window, quick panel, menu bar"]
    MPL["Platform services<br/>clipboard monitor, hotkey, drag-out,<br/>bookmarks, thumbnails, login item"]
  end
  subgraph Phone["iPhone app (Swift)"]
    PUI["SwiftUI UI<br/>tabs, detail, sheets, onboarding"]
    PPL["Platform services<br/>paste control, pickers, share sheet,<br/>thumbnails, background tasks"]
    EXT["Share Extension<br/>writes to App Group inbox"]
  end
  subgraph Core["FaveShare Core (Rust, same code on both)"]
    API["FFI API (UniFFI)"]
    LIB["Library<br/>favorites, collections, tags, trash"]
    AST["Asset store<br/>SHA-256 files, thumbnails"]
    SRCH["Search<br/>FTS5"]
    HIS["History store"]
    SYNC["Sync engine<br/>version vectors, merge, cursors"]
    XFER["Transfer<br/>chunked, resumable"]
    SEC["Security<br/>identity, PAKE join, Noise sessions, membership"]
    NET["Transport (TCP)"]
  end
  MUI --> API
  MPL --> API
  PUI --> API
  PPL --> API
  EXT -. files + manifest .-> PPL
  API --> LIB & HIS & SRCH & SYNC
  LIB --> AST
  SYNC --> XFER --> NET
  SYNC --> SEC --> NET
  NET <-. "encrypted, LAN only" .-> NET
```

Three layers:

1. **Core (Rust).** All product logic that must behave identically on every device.
2. **Platform services (Swift).** Everything that needs an Apple API: pasteboard, Bonjour, Keychain, thumbnails, file bookmarks, background tasks. The core asks for these through small interfaces.
3. **UI (SwiftUI).** Screens from the prototype. The UI holds no business rules; it observes the core and sends commands.

### What the prototype maps to

| Prototype element | Module that implements it |
|---|---|
| Mac sidebar, list, detail panel | macOS UI → `Library`, `Search` |
| Mac History + star | Clipboard monitor → `History store` → `Library.favorite_from_history` |
| Quick panel (⌘⇧V) | Floating `NSPanel` + hotkey → `Search` |
| "Synced / Sending / Waiting" badges | `Sync engine` per-record delivery status |
| Sync wire, "Leave Wi-Fi" | `Transport` + network path monitor |
| Conflict card ("Edited on both devices") | `Sync engine` conflict records |
| Recently deleted | `Library` soft delete + tombstones |
| iPhone "Not on this iPhone yet" + Download | `Asset store` presence + `Transfer` on demand |
| iPhone share sheet | `UIActivityViewController` with asset file URL |
| First-time setup, password, "You are in" | `Security` discovery + PAKE join |
| Devices, Remove, change password | `Security` membership log |

---

## 4. Repository and module layout

```
LocalPocket/
├─ core/                         Rust workspace
│  ├─ lp-model/                  IDs, HLC, version vectors, record types, protobuf schema
│  ├─ lp-store/                  SQLite schema + migrations, library, history, search, asset store
│  ├─ lp-crypto/                 identity keys, PAKE join, Noise session, membership log
│  ├─ lp-sync/                   sync engine, merge rules, cursors, transfer, protocol codec
│  ├─ lp-net/                    TCP listener/dialer, framing, reconnect, peer sessions
│  ├─ lp-ffi/                    UniFFI API: the only crate the apps link
│  ├─ lp-cli/                    headless peer for testing and debugging
│  └─ lp-sim/                    deterministic multi-peer simulator for sync tests
├─ apple/
│  ├─ LocalPocketKit/            Swift package: bindings, async wrappers, shared models
│  ├─ LocalPocketUI/             Swift package: design tokens, shared SwiftUI components
│  ├─ LocalPocketMac/            macOS app target (two schemes: AppStore, Direct)
│  ├─ LocalPocketiOS/            iPhone app target
│  ├─ ShareExtension/            iOS share extension
│  └─ FaveShare.xcodeproj
├─ docs/                         this document, the plan, protocol spec
├─ prototype/                    web prototype (design reference)
└─ scripts/                      build-xcframework.sh, CI helpers
```

Build pipeline: `cargo build` for `aarch64-apple-darwin`, `x86_64-apple-darwin`, `aarch64-apple-ios`, `aarch64-apple-ios-sim` → `LocalPocketCore.xcframework` + generated Swift → consumed by `LocalPocketKit` as a binary target. A debug build of the core plus bindings should take under a minute so UI work is not blocked.

### The FFI boundary

Keep it narrow and coarse-grained. The apps call roughly 40 functions; the core calls back through a handful of interfaces.

App → core (examples):

```
library.list(query, filters, page) -> [FavoriteSummary]
library.get(id) -> Favorite
library.create_text / create_link / import_file(path, options) -> FavoriteId
library.update(id, patch) / move / pin / delete / restore
library.resolve_conflict(conflictId, choice)
history.record(clip) / list / remove / clear / favorite(id)
assets.ensure_local(hash) -> progress stream        // on-demand download
assets.file_url(hash) -> path                        // for preview, drag-out, share
group.create(password) / join(endpoint, password) / leave
group.members() / remove_member(id) / change_password(new)
sync.start() / stop() / status() / sync_now()
events() -> stream of CoreEvent                      // list changed, item arrived, transfer progress…
```

Core → app (interfaces the app implements):

| Interface | Why the core needs it |
|---|---|
| `SecretStore` | Read/write keys in the Keychain |
| `Discovery` | Advertise and browse with Bonjour |
| `Thumbnailer` | Make a thumbnail for a file (QuickLook) |
| `NetworkMonitor` | "Is sync allowed right now?" (Wi-Fi/Ethernet only) |
| `Clock` / `Logger` | Testability; redacted logging |

Rules: every FFI call is safe to call from any thread; long operations are `async` and report progress through events; no FFI call returns more than one page of rows (lists are paged, the UI virtualizes).

---

## 5. Data model and storage

### 5.1 Files on disk

Data directory: Mac `~/Library/Application Support/LocalPocket` (sandboxed builds: inside the app's container); iPhone `<App Group>/LocalPocket`.

| Path (inside the data directory) | Contents | Synced? |
|---|---|---|
| `db/library.sqlite` | Favorites, collections, tags, trash, conflicts, members, change log | Records sync; local columns do not |
| `db/history.sqlite` | Clipboard history | **Never** |
| `assets/ab/cd/<sha256>` | Favorite files and their thumbnails (≤ 512 px), each stored once by hash, without a name | By hash, on request (thumbnails are small and always fetched) |
| `history-cache/` | Temporary copies of pathless images (500 MB cap, 7 days) | Never |
| `partial/<sha256>.part` | In-progress downloads (the file length is the resume offset) | No |
| `import-tmp/` | Files being hashed before they move into `assets/` (cleared at startup) | No |
| `named/<favoriteId>/<original name>` | Hard links to assets under their original names, for QuickLook, drag-out and the share sheet (cleared at startup and by maintenance) | No |
| Keychain | Device private keys, group secret, password-derived key | No |

Thumbnails are ordinary content-addressed assets rather than a separate `thumbs/` folder: only the importing device creates one, so on a phone without the file the thumbnail cannot be regenerated and must sync like content (see §14). Nothing in the data directory is meant to be browsed in Finder or Files; users get files out through the app.

On iPhone the data directory is inside the **App Group** container so the Share Extension can write into `inbox/` (at the container root, beside `LocalPocket/`). Files use Data Protection class "until first unlock" so sync can finish in the background. On the Mac, disk encryption is FileVault's job; private keys are in the Keychain either way.

### 5.2 Identifiers and clocks

- **Record IDs:** UUIDv7 (time-ordered, generated on any device without coordination).
- **Device ID:** 16 random bytes, created at first launch.
- **Hybrid logical clock (HLC):** 48-bit wall-clock milliseconds + 16-bit counter + device ID as tie-break. Used for ordering and for "last writer wins" fields. It tolerates wrong device clocks: a device never issues a timestamp lower than one it has seen.
- **Version vector:** per record, a small map `device → counter`. With two devices it has two entries.

### 5.3 Library schema (simplified)

```sql
-- synced records
favorite(
  id BLOB PRIMARY KEY,           -- UUIDv7
  kind TEXT,                     -- text | link | image | video | file | code
  title TEXT, body TEXT,         -- body = text or URL
  asset_hash BLOB, thumb_hash BLOB, filename TEXT, byte_size INTEGER, mime TEXT,
  collection_id BLOB, pinned INTEGER, notes TEXT,
  origin_device BLOB, created_hlc INTEGER,
  deleted_hlc INTEGER,           -- set = in Recently Deleted
  purge_after INTEGER,           -- deleted time + 30 days
  vv BLOB,                       -- version vector
  dots BLOB                      -- per-field dot: title, body, asset, collection, pinned, notes, deleted
)
favorite_tag(favorite_id, tag, add_dot, remove_dot)        -- add-wins set
collection(id, name, parent_id, sort_key, deleted_hlc, vv, dots)
conflict(id, favorite_id, field, value_a, dot_a, value_b, dot_b, resolved_dot)
member(device_id, name, kind, identity_pub, added_by, add_hlc, removed_hlc, sig)   -- membership log
group_meta(group_id, password_epoch, pake_salt, ...)

-- local only (never leave the device)
asset_local(hash PRIMARY KEY, state, bytes_have, keep_offline, last_opened)   -- none | partial | full
change_log(seq INTEGER PRIMARY KEY AUTOINCREMENT, table_name, row_id, hlc)
peer_cursor(peer_id PRIMARY KEY, sent_acked_seq, received_seq, last_seen_hlc)
favorite_fts(...)                                                              -- FTS5 index
setting(key, value)
```

`history.sqlite`:

```sql
clip(id, kind, text, file_bookmark, file_name, byte_size, cache_path,
     source_app, copied_at, pinned, source_missing, favorited_as)
```

### 5.4 Saving a favorite (the commit flow from PRD §4.2)

1. Validate the source and free space.
2. Stream the file into `partial/` while hashing; never load it whole into memory.
3. If `assets/<hash>` already exists → reuse it and discard the temp file (dedupe; show "Already saved in *X*" as a hint).
4. Otherwise `fsync`, then rename into `assets/` (same volume, atomic).
5. One SQLite transaction: insert `favorite`, bump its version vector, append `change_log`.
6. Report success to the UI, ask the `Thumbnailer` for a thumbnail, wake the sync engine.

On launch, a recovery pass deletes orphaned temp files and re-verifies any asset whose row says `partial`. A favorite row never exists without its complete asset on the device that created it (TC05, TC24).

### 5.5 Search

SQLite FTS5 over title, body, file name, tags and notes.

- Tokenizer: **trigram**, so Chinese text is searchable without a dictionary.
- Trigram cannot match queries under 3 characters, and most Chinese words are 2 characters. For 1–2 character queries the core falls back to an indexed `LIKE` scan over titles, tags and the first 200 characters of body. At 100,000 favorites this must still meet the 500 ms target (TC35); if it does not, the fallback is a bigram side-index. This is measured in milestone M1, not assumed.
- Filters (type, collection, date) are plain SQL joined with the FTS result.

### 5.6 History rules

- **Mac:** the clipboard monitor records text, links, images and file references. A copied file is stored as a bookmark plus name and size (0 bytes copied, TC01). Pathless images go to `history-cache/` under the size and age caps.
- **iPhone:** a clip is recorded only when the app opens and reads the pasteboard (system prompt) or when the user taps the Paste button (`UIPasteControl`, no prompt) (TC45).
- Cleanup: 1 day by default (setting "Keep History for": 1 / 7 / 30 / 90 days / Forever, in Settings on every app; each device keeps its own value), 10,000 entries, cache 500 MB / 7 days; pinned entries keep their metadata. Cleanup touches `history.sqlite` and `history-cache/` only (TC04).
- Starring a clip runs the commit flow in §5.4. If the source file is gone, the star fails with a clear message and nothing is created (TC05).

---

## 6. Sync design

### 6.1 Model

Every device holds a full copy of all records. Phones may hold a record without its file (§7.3). There is no primary device.

For each record the engine keeps a version vector `vv` and, per field, the dot of the write that set it.

**Merging an incoming record** (field by field):

| Situation | Result |
|---|---|
| Incoming field dot is already covered by local `vv` | Keep local (we have seen that write) |
| Local field dot is covered by incoming `vv` | Take incoming (it is newer) |
| Neither covers the other (concurrent), field is `title`, `body` or `asset` | **Conflict copy:** keep local value live, store both in `conflict`, flag the record |
| Concurrent, field is `collection`, `pinned`, `notes` | Higher HLC wins, deterministic on every device |
| Tags | Add-wins set: a tag added on one side and removed concurrently on the other stays |
| Delete vs. concurrent edit | Delete wins the live state; the edited version is kept as a conflict copy inside Recently Deleted so the user can restore it. It is never resurrected automatically (PRD §6.6) |

Then `vv = max(local.vv, incoming.vv)`. Merging is commutative and idempotent, so order and repeats do not matter.

**Collections:** `parent_id` is a last-writer-wins field. After merging, if a move created a cycle, the move with the lower HLC is undone (TC36). Deleting a collection moves its favorites to Unsorted unless the user chose "delete contents", in which case those favorites go to Recently Deleted.

### 6.2 What travels

- Each local change appends a row to `change_log` with an increasing `seq`.
- For each peer the device remembers `sent_acked_seq` (the peer has everything up to here) and `received_seq`.
- A sync round sends the **current state** of every record changed after `sent_acked_seq`, in batches, and waits for an ack. Records are small; files are not included (§7).
- The membership log syncs first in every session, before any favorite data.

**Delivery status** shown in the UI comes straight from this: a record is "Synced" for a peer when its last change `seq ≤ sent_acked_seq`, "Sending" when a session is active, "Waiting" when the peer is unreachable.

### 6.3 A sync session

```mermaid
sequenceDiagram
  participant A as Mac
  participant B as iPhone
  Note over A,B: Bonjour finds the peer, TCP connects
  A->>B: Noise handshake (device keys)
  B->>A: Noise handshake
  Note over A,B: both check the other key is a current group member
  A->>B: Hello (protocol versions, capabilities)
  B->>A: Hello
  A->>B: MemberLog (entries the other may lack)
  B->>A: MemberLog
  A->>B: SyncState (my cursors)
  B->>A: SyncState
  par both directions
    A->>B: Records batch (changed since cursor)
    B->>A: Ack(seq)
  and
    B->>A: Records batch
    A->>B: Ack(seq)
  end
  B->>A: AssetWant(hashes I need now)
  A->>B: AssetChunk … AssetChunk
  B->>A: AssetDone(hash, verified)
  Note over A,B: connection stays open while both apps are active
```

Triggers: app launch/foreground, a local change, a peer appearing, a network change, "Sync now", and a slow periodic check on the Mac. Changes are batched for ~300 ms so a burst becomes one round.

### 6.4 Deletion and Recently Deleted

- Delete sets `deleted_hlc` and `purge_after = now + 30 days`. It syncs like any other field, so the item moves to Recently Deleted on both devices (TC37). Restore clears the field.
- After `purge_after`, the row becomes a **tombstone**: content fields are cleared, the ID and `vv` stay. The asset is released when no live favorite, trash item, conflict copy or pending transfer references it.
- Tombstones are removed only when every current member has acked them. A removed device is dropped from that set immediately. A member not seen for 90 days is marked stale: tombstones may be collected, and when it returns it must do a **full reconciliation** (compare all record IDs and version vectors) instead of trusting its cursors (TC16, TC38, TC43).

### 6.5 First merge and duplicates

When two devices that both already hold favorites join, records merge by ID, so nothing is overwritten. Afterwards the core lists probable duplicates (same asset hash, or same normalized text) for the user to merge by hand; it merges nothing automatically (TC42).

### 6.6 Protocol versions

`Hello` carries `min_version`, `max_version` and capability flags. Messages are Protocol Buffers; unknown fields are preserved and re-sent untouched, so an older app does not strip data written by a newer one. If the ranges do not overlap, sync pauses and both apps show "Update FaveShare on *device*" (TC41).

---

## 7. File transfer

### 7.1 Protocol

- Files are requested by hash: `AssetWant{hash, offset}` → a stream of `AssetChunk{hash, offset, bytes}` (1 MiB chunks) → `AssetDone`.
- The receiver writes to `partial/<hash>.part` and records progress every few chunks. After a disconnect or app restart it asks again with its current `offset` (TC11, TC25).
- On completion the receiver hashes the whole file. Match → rename into `assets/`, mark `full`. Mismatch → delete the partial file, retry once, then surface an error. A file is never shown as available before it verifies (TC12).
- Before starting, the receiver checks free space (file size + 10% headroom). Not enough → the transfer pauses with "Free up space" and the favorite stays "not downloaded" (TC24).
- Flow control: a sliding window of 8 chunks. One connection carries records and chunks; records have priority so a 1 GB video does not delay a text note.

### 7.2 Mac policy

The Mac keeps full copies. It downloads every missing asset automatically, smallest first.

### 7.3 iPhone policy (on-demand)

| File size | Behaviour |
|---|---|
| Up to the "Download automatically" setting (Never / 5 / 20 / 100 MB / Always; default Always) | Downloads automatically on Wi-Fi |
| Larger | Record + thumbnail arrive; the file downloads when the user opens it or turns on **Keep offline** |

Images, videos and files copied on my other devices (History clips) follow the same setting on a phone, capped at 200 MB (`lp_store::clip_auto`); a computer downloads them up to 200 MB whatever the phone setting says. Teammates never get them.

`asset_local.state` drives the UI ("Not on this iPhone yet · 486 MB"). When storage is low, the core may evict files that are not marked Keep offline, are not the only copy in the group, and were not opened recently. A file created on the iPhone is never evicted until the Mac has confirmed it holds a verified copy.

### 7.4 Wi-Fi-only rule

The `NetworkMonitor` (an `NWPathMonitor` wrapper) tells the core whether sync is allowed: on iPhone only when the active path is Wi-Fi; on the Mac, Wi-Fi or Ethernet. On mobile data the core closes its listener, queues changes and reports "Waiting for Wi-Fi" (TC40). The iPhone joining another device's hotspot counts as Wi-Fi.

---

## 8. Security

### 8.1 Keys

| Key | Where it lives | Purpose |
|---|---|---|
| Device identity key (Ed25519) | Keychain, this device only | Signs membership entries |
| Device static key (X25519) | Keychain, this device only | Noise handshake |
| Group secret (32 random bytes) | Keychain, each member | Derives the discovery tag; proves group membership in transit |
| Password key = Argon2id(password, group salt) | Keychain, each member | Member's side of the PAKE |
| Password (plain) | Keychain, only on devices where it was typed | "Show password" on the Devices screen |

Keychain items are not synced to iCloud (`kSecAttrSynchronizable = false`) and are "this device only".

### 8.2 Joining a group

```mermaid
sequenceDiagram
  participant N as New iPhone
  participant M as Mac (member)
  N->>M: TCP connect to the device found by Bonjour
  N->>M: JoinHello (group salt request)
  M->>N: group salt, attempt counter state
  Note over N,M: PAKE (SPAKE2) using the password key
  N->>M: PAKE message 1
  M->>N: PAKE message 2 + key confirmation
  N->>M: key confirmation
  Note over N,M: wrong password fails here; nothing useful was revealed
  N->>M: my device name + public keys (encrypted with the PAKE session key)
  M->>N: group secret + membership log incl. a new signed entry for N
  Note over N,M: N is a member; normal Noise session starts, initial sync runs
```

- **Rate limiting:** 5 wrong attempts per joining address, then a 5-minute wait that doubles each time; a global cap across all addresses. The member device shows a notice after repeated failures.
- **Password rules:** at least 10 characters; the UI shows strength.
- **PAKE choice:** SPAKE2 (RustCrypto `spake2`) is the default. Its exact parameters, and whether to prefer CPace or OPAQUE, are confirmed in the security spike (plan task SEC-01) and fixed in `docs/protocol.md` before implementation. This component should get an external review before public release.

### 8.3 Sessions between members

Noise `XX` pattern (`Noise_XX_25519_ChaChaPoly_BLAKE2s`, `snow` crate). After the handshake each side checks that the peer's static key belongs to a member that is in the log and not removed; otherwise it closes the connection (TC17). All records and chunks travel inside this session. Nothing is sent in clear except the Bonjour advertisement and the handshake.

### 8.4 Membership and removal

- The membership log is an append-only list of signed entries: *add device X (signed by member Y)*, *remove device X (signed by member Y)*. It syncs first in every session.
- **Remove a device:** the removing device appends a remove entry, closes any session with that device and stops answering it. Other members apply the entry the next time they sync with anyone who has it (TC18, TC26). The removed device keeps data it already has; this cannot be undone remotely and the UI says so.
- **After a removal** the app prompts for a password change. A change creates a new salt and password key, bumps `password_epoch`, and syncs to members. The removed device knows only the old password, so it cannot rejoin (TC33). The group secret is also rotated so the removed device can no longer recognize the group's discovery tag.
- With two devices this is simple; the design already works for more.

### 8.4.1 Teams

A group can hold several people (a family, a small shop). Everyone is trusted equally; there
are no roles. Each device belongs to a person; a joining device is either **another of my
devices** (proven with the one-time code the admitting device shows under "Add my device") or
**a new person** with a name. Favorites are **Only me** unless they are in a **Team**
collection; only Team records and a person's own records reach that person's devices.
Making a collection private again withdraws it from teammates' devices (copies they saved
elsewhere stay with them, and the apps say so). Details: `protocol.md` §3.3 and §5.1,
`protocol-sync.md` §2.7.

### 8.5 Discovery privacy

- Service type `_localpocket._tcp`, advertised only while sync is allowed.
- Instance name: a random per-install label, not the device's real name.
- TXT record: protocol version and a **rotating group tag** = first 8 bytes of HMAC(group secret, current day). Members recognize each other; outsiders cannot link the tag across days or learn the group ID. A device that is not yet in a group shows all nearby FaveShare instances as "Mac" / "iPhone" plus a short code that the member device also displays, so the user can pick the right one.
- Manual fallback: the Mac's Devices screen shows `address:port` for networks that block Bonjour.

### 8.6 Input hardening

Every incoming message is size-limited and schema-checked. Asset paths are derived from hashes only, never from remote file names. Remote file names are sanitized for display and export. The protocol parser is fuzzed (plan task REL-04). Logs never contain clipboard text, favorite bodies, file names or passwords; they carry record IDs and sizes only.

---

## 9. macOS app

### 9.1 Structure

| Component | Technology | Notes |
|---|---|---|
| Main window | SwiftUI `NavigationSplitView` (sidebar · list · detail) | Matches the prototype; list is paged and virtualized |
| Menu bar item | `MenuBarExtra` | Sync status, pause, open quick panel, quit |
| Quick panel | `NSPanel` (floating, non-activating) hosting SwiftUI | Appears near the cursor; ↑ ↓ Enter Esc; target ≤ 300 ms |
| Global hotkey | Carbon `RegisterEventHotKey` (via a small wrapper) | Works in the sandbox; user-configurable |
| Clipboard monitor | Poll `NSPasteboard.general.changeCount` every 500 ms | Details below |
| Drag-out | `NSItemProvider` with the asset's file URL and original file name | Hard-link or copy into a temp folder so the name is right (TC23) |
| Copy file | Write file URL + file contents types to the pasteboard | Marks the write so the monitor ignores it |
| Share | `NSSharingServicePicker` | |
| Previews | QuickLook (`QLPreviewView`), AVKit for video | |
| Start at login | `SMAppService.mainApp` | Needed for background sync |
| Keep-alive | The app stays running as a menu-bar app when the window closes | |

### 9.2 Clipboard monitor

- On each change: read available types in priority order (file URLs → image → URL → string); ignore our own writes; skip if the frontmost app is on the exclusion list.
- Respect the `org.nspasteboard.ConcealedType` and `TransientType` markers that password managers set (PRD §11.2).
- De-duplicate: an identical copy within a short interval updates the existing entry's time.
- Record the source app from `NSWorkspace.shared.frontmostApplication`.
- **macOS pasteboard privacy:** recent macOS versions can prompt when an app reads the pasteboard without a user action, and give the user an "always allow" choice per app. Onboarding must explain this and deep-link to the setting; the monitor uses the non-prompting `detect` APIs to decide when a read is worthwhile. Exact behaviour on the current macOS is verified in spike MAC-00.

### 9.3 Two builds

| | Mac App Store | Direct download |
|---|---|---|
| Sandbox | On | Off (hardened runtime, notarized) |
| Copied Finder files in History | Full reference (security-scoped bookmark): reading a file URL from the clipboard gives the sandbox access (checked 2026-12-01). **Name only** (favorite by drag-in or file picker, TC44) only when no bookmark can be made | Full reference (bookmark), star works directly |
| Updates | App Store | Sparkle |
| Entitlements | network client + server, user-selected files, app group | network client + server |

One code base, a build flag `FULL_FILE_ACCESS`. The History UI adapts its wording to the build. Whether a sandboxed app can read a pasted file URL at all is confirmed in spike MAC-00; the table above assumes the pessimistic answer.

---

## 10. iPhone app

### 10.1 Structure

| Component | Technology | Notes |
|---|---|---|
| Navigation | `TabView` (Favorites · History · Devices) + `NavigationStack` | Matches the prototype |
| Add | Sheet: Paste (`UIPasteControl`), `PhotosPicker`, `fileImporter`, note, link | Photos are imported at original quality |
| Detail + preview | QuickLook, AVKit | Shows download state for large files |
| Share out | `UIActivityViewController` with the asset file URL (or text/URL) | The user picks the chat and sends in the target app (TC21, 29, 30) |
| Share in | Share Extension | Below |
| Onboarding | Local-network explanation → find Mac → password → first sync | Matches the prototype |
| Permissions | `NSLocalNetworkUsageDescription`, `NSBonjourServices` | If denied: explain and link to Settings |

### 10.2 Share Extension

The extension must be small: iOS gives extensions a low memory limit (roughly 120 MB) and little time.

1. Copy the shared item into `AppGroup/inbox/<uuid>/` using file coordination and streaming, never loading it into memory.
2. Write a small `manifest.json` (type, original name, chosen collection, source app if known).
3. Show "Saved to FaveShare" and finish.

The extension does not open the database and does not link the Rust core. The main app ingests `inbox/` on launch and on returning to the foreground, running the normal commit flow (§5.4), and then syncs. If the main app is running, a Darwin notification wakes it immediately.

### 10.3 Lifecycle and background

- **Foreground:** start listener and browser, connect, sync, keep the connection open.
- **Going to background:** request a background task (about 30 s) to finish the current record batch and flush progress; large transfers pause safely and resume later.
- **Background refresh (`BGAppRefreshTask`):** best effort: if the Mac is reachable on Wi-Fi, run one short sync round. Not relied upon.
- **Force-quit:** nothing runs. On next launch the recovery pass and a normal sync catch up (TC20). The UI never claims the Mac has something until the Mac acked it.

---

## 11. Cross-cutting concerns

### 11.1 Concurrency

- The core runs on a small Tokio runtime. SQLite uses one writer connection and a pool of readers in WAL mode.
- The UI subscribes to `events()` and re-queries the page it shows; it does not hold a copy of the library.
- All writes go through the core, including those from the Share Extension inbox, so there is exactly one writer process per database.

### 11.2 Errors

Core errors are a closed enum with a user-facing category (`NoSpace`, `SourceMissing`, `PeerUnreachable`, `WrongPassword`, `TooManyAttempts`, `VersionTooOld`, `Corrupt`…). The apps map each category to the wording in PRD §14. No error path may leave a half-written favorite.

### 11.3 Localization

English, Simplified Chinese, Traditional Chinese from the first release, using String Catalogs. The core returns codes, never display strings.

### 11.4 Diagnostics

No analytics. A local, redacted log (IDs, sizes, timings, error codes) that the user can export from Settings when reporting a problem. Local counters for the PRD's success metrics (sync latency, verification failures) are shown in a hidden diagnostics screen for beta testers.

### 11.5 Performance budget

| PRD target | Where it is won or lost |
|---|---|
| Quick panel ≤ 300 ms | Panel is pre-created and hidden; first page of results is cached |
| Text capture ≤ 100 ms | One small insert in `history.sqlite`; no hashing for text |
| Search over 100,000 favorites ≤ 500 ms | FTS5 + paging; short-query fallback (§5.5) |
| Save text favorite ≤ 300 ms | Single transaction; sync is triggered after returning |
| Favorite < 1 MB to the other device ≤ 5 s | Open connection while both apps are active; 300 ms batching |
| Join ≤ 10 s | PAKE + membership only; library sync continues after "You are in" |
| 100,000 favorites / 200 GB on the Mac | Paged lists, streaming I/O, incremental thumbnailing |

---

## 12. Testing strategy

| Layer | How | Covers |
|---|---|---|
| Merge rules | Property tests: random edit sequences on N replicas must converge, and conflicts appear exactly when edits are concurrent | TC15, 28, 36 |
| Sync engine | `lp-sim`: deterministic simulator with 2–4 peers, scripted partitions, clock skew, crashes at every step | TC13, 16, 25, 37, 38, 43 |
| Transfer | Kill the connection or process at random offsets; fill the disk; corrupt a chunk | TC11, 12, 24 |
| Security | Wrong passwords, replayed handshakes, a non-member key, a removed member; fuzz the parser | TC17, 18, 31, 32, 33 |
| Core end-to-end | Two `lp-cli` peers on one machine in CI | Most of the above, on every commit |
| Apps | XCUITest for the main flows; manual matrix on real devices for clipboard, share sheet, drag-out and permissions | TC01–05, 21, 23, 29, 30, 39, 40, 44, 45 |
| Scale | Generated library of 100,000 favorites / 200 GB on a Mac | TC35 |

The simulator and the CLI are built early (milestone M1/M5) because they make every later sync bug reproducible.

---

## 13. Risks and open questions

| # | Risk or question | Plan |
|---|---|---|
| R1 | macOS pasteboard privacy prompts could make automatic History capture annoying or impossible without a user setting | Spike MAC-00 in week 1; onboarding step; worst case History becomes "capture on hotkey" |
| R2 | A sandboxed (App Store) Mac app may not be able to read copied Finder files | Resolved 2026-12-01: a sandboxed app that reads a Finder copy from the clipboard can read the file and make a security-scoped bookmark; the App Store build keeps a bookmark like the Direct build, name only (TC44) is the fallback |
| R3 | UniFFI async + callbacks + XCFramework build is new plumbing | Spike CORE-00 in week 1 with a real round trip on device |
| R4 | PAKE and membership design is security-critical and custom | Spike SEC-01, written protocol spec, external review before public release |
| R5 | Short Chinese queries may miss the 500 ms target at 100,000 items | Measured in M1; bigram side-index as fallback |
| R6 | iPhone-only-foreground sync may feel unreliable to users | Clear status wording; background task + refresh; measure in beta |
| R7 | Local-network permission denied on iPhone | Detect, explain, link to Settings; manual address entry does not bypass it |
| R8 | Maximum single file size is undefined in the PRD | Engineering limit none (streaming); test to 5 GB; free-space check is the real limit |
| Q1 | Team size and target date | The plan assumes 1–2 developers; see development-plan.md §1 |
| Q2 | Apple Developer account, bundle IDs, App Group ID | Needed in week 1 |

---

## 14. Integration decisions (25 November 2026)

Recorded when the core crates were joined into `lp-node`; details in `docs/agents/core-integration.md`.

| Topic | Decision |
|---|---|
| Atomic merge | `SyncStore::merge_put` runs the merge inside one store write transaction, so a concurrent local edit is never lost. `put_merged` remains only for tools and tests. |
| Tombstone memory | Ids of collected tombstones are kept (`collected` table, `SyncStore::was_collected`). A favorite with a collected id that comes back from a member who was away is stored as a purged tombstone, never resurrected (TC16/TC43). |
| Paused transfers | `CoreEvent::TransferPaused { hash, reason: NoSpace \| NetworkNotAllowed \| Disconnected }`. A pause is not reported as a failure. |
| Thumbnails | `AssetRef.thumb_size` carries the size, which bounds the transfer. Only the device that imported a file creates its thumbnail, so previews never cause `asset` conflicts. Thumbnails are ordinary content-addressed assets, not `thumbs/<sha>.jpg`. |
| One rule set | lp-store applies lp-sync's edit, purge, conflict and collection-tree rules (lp-store → lp-sync → lp-model). |
| Running core | `lp-node::Node` owns the store, group manager, listener, dialers and one session per member. It runs on the caller's Tokio runtime. The FFI and the CLI both wrap it. |
| Connection preamble | The first plain frame on every connection is 16 bytes: `"LPv1"`, then `J`/`S`, then three zero bytes, then a 64-bit nonce. A join runs the PAKE on that connection, which is then closed. A sync connection runs Noise, then membership authentication, then the session. |
| One session per peer | Each connection is keyed by (initiated by the lower device id, nonce). Both ends keep the larger key, so the result is deterministic. |
| Membership in running sessions | Every local membership or configuration change is pushed into the running sessions. A connected device that was removed learns it at once. A removed device that connects later gets the membership log only, then the connection is closed. |
| Discovery TXT | Keys `v`, `k`, `n`, `c`, `g`, matching the apps. `n` is the generic kind name. Static peers, including the member a device joined through, are remembered. |
| Phone background | New connections stop at once. Running sessions finish in-flight work (`wind_down`) and are closed after a grace period (25 s by default). |
| Deferred to v2 | `MemberEntry.prev` (causal links in the membership log, protocol.md O1/O2). It needs new signing bytes and the external review. |
| Secrets that outlive the library (release QA) | iOS keeps Keychain items when the app is deleted. At start, a group configuration with an empty membership log is treated as left over from an earlier install and forgotten, so a reinstalled app can join or create a group again. The device identity is already re-made when its device id doesn't match the database. |
| Default titles (release QA) | A text favorite saved without a title gets the first non-empty line, at most 40 characters, cut at a word boundary (hard cut for text without spaces) with "…". |
| Member status codes (release QA) | `DeviceInfo.statusCode` (`MemberStatusCode`) carries the member line as a code; the apps word and localize it. The English `status` text remains as a fallback. |
