# ffi-bridge — the real core behind `LocalPocketCore` (`lp-ffi` + `LocalPocketRustCore`)

Owner paths: `core/crates/lp-ffi/**`, `scripts/build-core.sh`, `apple/Packages/LocalPocketCoreFFI/**`,
`apple/Packages/LocalPocketRustCore/**`, this file. One small additive change in `lp-store`.

## 1. What was built

### 1.1 `lp-ffi` (UniFFI 0.32.2, proc-macros, library mode)

The spike (`spike.rs`, `CoreHandle`, the spike tests) is gone. The crate now wraps `lp_node::Node`.

| File | Contents |
|---|---|
| `node.rs` | `#[uniffi::Object] LocalPocketNode`: owns a `CoreRuntime` (2-worker Tokio), the running `Node`, the event pump, a per-host join-failure counter. All API methods (below). |
| `types.rs` | Every record/enum crossing the boundary (`Ffi*`) and `From` conversions from lp-store / lp-node / lp-model types. Ids and hashes are lowercase hex `String`s, times Unix ms `i64`, sizes `u64`, paths absolute `String`s. |
| `events.rs` | `FfiEvent`, foreign trait `FfiEventListener`, `EventPump` (the node's `EventSink`). |
| `error.rs` | `FfiError` (one case per `CoreError` + `Internal`); `WrongPassword { attempts_left: Option<u32> }`. |
| `platform.rs` | Foreign trait `FfiSecretStore { get, set, delete }` + `SecretsAdapter` (→ `lp_crypto::SecretStore`, names validated). |
| `runtime.rs` | Unchanged from the spike. |

**Start.** `LocalPocketNode.start(config: FfiNodeConfig, secrets: FfiSecretStore, listener: FfiEventListener) throws`
— a *synchronous* constructor (blocks briefly while SQLite opens: `block_on(Node::start)` on the
core runtime), so the apps' synchronous `CoreProvider.makeCore()` can stay synchronous.
`FfiNodeConfig { data_dir, device_name, device_kind, profile (Desktop|Phone), listen_port?, network_allowed, test_mode }`.
`test_mode` = insecure fast KDF, short back-offs, no periodic maintenance, listener on 127.0.0.1 (tests only).

**API** (Swift names; `async` unless marked *sync*):

| Area | Methods |
|---|---|
| Lifecycle | `shutdown()`, *sync* `setEventListener`, `deviceId`, `deviceName`, `deviceKind`, `shortCode`, `dataDir` |
| Favorites | `favorites(query: FfiFavoriteQuery{text, collectionId, unsortedOnly, kind, offset, limit≤2000})` → `[FfiFavoriteSummary]` (incl. `delivery`, `localState`, `thumbnailPath`, `hasThumbnail`, `originIsThisDevice`, `assetHash`, created/updated ms); `favorite(id)` → `FfiFavoriteDetail` (body, notes, tags, `filePath`, keepOffline, `originName`, `deletedMs`, `deliveryLines: [FfiDeviceLine{…, status: FfiDeviceStatus}]`, `conflicts: [FfiConflict{field, a, b: FfiConflictSide{deviceId, deviceName, editedMs, text, assetHash}}]`); `createText(kind,title,body,collectionId)`; `importFile(path,title,collectionId)` → `FfiSaveResult{favoriteId, alreadyIn: FfiDedupeHint?}`; `update`; `setTags`; `moveFavorites(ids, collectionId)`; `setPinned`; `delete`/`restore`/`purge`; `trash()`; `resolveConflict(id, .a/.b/.keepBoth)` → copy id; `duplicateSuggestions()`; `counts()` → `FfiCounts{all, unsorted, trash, history, byCollection}` |
| Collections | `collections()`, `createCollection(name,parentId)`, `renameCollection`, `setCollectionColor`, `setCollectionParent`, `deleteCollection(id, deleteContents)` |
| Files | `ensureLocal(id)` → `FfiLocalState`; `setKeepOffline`; `filePath(id)` (also marks "opened" for phone eviction); `setThumbnail(id, jpeg)`; `thumbnailJobs(limit)` (own-origin local files without a thumbnail) |
| History | `history(search, offset, limit)`; `recordClip(FfiNewClip{content: .text/.link/.code/.image(bytes,mime)/.file(path,bookmark?,nameOnly,byteSize?), sourceApp})` → id?; `favoriteFromHistory(clipId, resolvedPath?)`; `clipContent(id)` → `.text / .file(path) (cached copy) / .reference(path, bookmark?) / .unavailable`; `markClipSourceMissing`; `setClipPinned`; `removeClips`; `clearHistory` |
| Group | `groupState()` → `FfiGroupState` (members with status/online/removed/lastSeen/pending, epoch, shortCode, passwordKnown, joinFailures…); `createGroup(password)`; `join(host, port, password)` → `FfiJoinResult`; `removeMember(deviceId)`; `changePassword`; `revealPassword`; `renameThisDevice` |
| Sync/platform | `syncStatus()`; *sync* `syncNow()`; `setNetworkAllowed(allowed)` and `setForeground(fg)` (wait ≤ 0.5 s for the listener when the gate opens, so `discoveryInfo()` right after has a port); *sync* `discoveryInfo()` → `FfiDiscoveryInfo{serviceType, instanceName, port, txt{v,k,n,c,g}}`; *sync* `peersChanged([FfiPeer{host, port, shortCode, groupTag, instanceName}])`; *sync* `addStaticPeer(host,port)`, `removeStaticPeer`, `staticPeers()` |
| Settings | `settings()`, `updateSettings(FfiSettings)` (applies pause → gate, download threshold → re-check wanted files; waits for the listener after un-pausing), `storageReport()`, `runMaintenance()` → `FfiMaintenanceReport` |
| Free functions | `coreVersion()`, `protocolVersion()` |

Sync methods that may spawn Tokio tasks (`peersChanged`, `syncNow`, `setNetworkAllowed`, …) enter the
core runtime first (`Handle::enter`), so they are safe from any Swift thread. Store calls run on the
runtime's blocking pool. After `shutdown()` every call throws `Closed` (or is a no-op for the
non-throwing ones).

**Events.** `EventPump` is the `EventSink` given to the node: `emit` only queues. A dedicated
`lp-events` thread drains the queue, merges repeats of the simple "re-query" events in a burst
(`LibraryChanged`, `HistoryChanged`, `MembersChanged`, `DeliveryChanged`, `PeerStatus`), resolves what
the UI needs and calls the listener — so the Swift callback never runs under a core lock and a slow
callback never slows the core. Resolution: transfer events get `favoriteId` + `isThumbnail` (store
lookup by file/thumbnail hash, new `Store::favorite_for_hash`); `ItemArrived` gets `fromName`;
`VersionMismatch` gets `peerName`. `TransferPaused` carries `FfiPauseReason {noSpace, networkNotAllowed, disconnected}` + `needed`.

**Wrong password.** The joiner cannot see the admitter's counter, so `join` keeps its own count of
consecutive wrong passwords per host and returns `WrongPassword { attemptsLeft: 5 − n }` (5 =
`RateLimitConfig::failures_per_lockout`); success or `TooManyAttempts` resets it. It can over-count if
the admitter restarted (its limiter is in memory) — the safe direction.

### 1.2 `lp-store` (additive)

`Store::favorite_for_hash(&AssetHash) -> Result<Option<(RecordId, bool /*is thumbnail*/)>>` — prefers
live favorites; test `favorite_for_hash_finds_file_and_thumbnail` in `tests/assets.rs`.

### 1.3 `apple/Packages/LocalPocketCoreFFI`

Generated `LocalPocketCoreFFI.swift` + XCFramework (from `scripts/build-core.sh`, unchanged script).
`EventStream.swift` now implements `FfiEventListener`. `SpikeTests.swift` replaced by
`BindingsTests.swift` (5 smoke tests: versions; start/create/list + first event; typed errors incl.
`Closed` after shutdown; a throwing Swift secret store fails start with `Io`; 40 concurrent async calls).

### 1.4 `apple/Packages/LocalPocketRustCore` (new; product `LocalPocketRustCore`, macOS 14 / iOS 17, Swift 5 mode)

| File | Contents |
|---|---|
| `RustCore.swift` | `public final class RustCore: LocalPocketCore` — **every** protocol method incl. v1.1 `counts()` and `clipContent(id:)`, no stubs. `RustCore.make(dataDirectory:deviceName:kind:profile:secrets:options:) throws`, `RustCore.defaultDataDirectory()`, `shutdown()`, `waitForThumbnails()`, `public let node` (escape hatch for calls the protocol lacks). `EventHub` (the `FfiEventListener`) fans out to every `events()` stream (buffer newest 1024). |
| `Mapping.swift` | FFI ↔ LocalPocketKit models, wording (mirrors MockCore), `FfiEvent → [CoreEvent]`, `FfiError → CoreError` (+ friendly `invalid` texts: "Use at least 10 characters.", "Write something first."…). |
| `SecretStores.swift` | `KeychainSecretStore` (generic password, service `com.localpocket.core`, `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, `kSecAttrSynchronizable = false`; macOS: data-protection keychain, falls back to the login keychain on `errSecMissingEntitlement` for unsigned builds). `InMemorySecretStore` for tests/previews. |
| `FileAccess.swift` | `Bookmarks.make(for:)` / `Bookmarks.resolve(_:)` (security-scoped on macOS, `.withoutUI`; stale-but-existing → used; unresolvable/missing → nil). `NamedFiles`: hard links `<data>/named/<favoriteId>/<original name>` so QuickLook/drag-out/share see the right name and type (assets are stored by hash, without a name). Cleared at start and after `runMaintenance` (> 1 h old). |
| `ThumbnailService.swift` | After `importFile` / starring a file clip (new bytes only), and as a backfill (≤ 200, at start and after maintenance) for own-origin files without one: hard-links the asset under its name, `QLThumbnailGenerator` 512 px (15 s timeout) → ImageIO fallback for images → JPEG q 0.8 ≤ 512 px → `setThumbnail`. Never for favorites from other devices (architecture §14). |

Mapping decisions:
- `CoreEvent`: `deliveryChanged` → `libraryChanged` + `syncStatusChanged`; `peerStatus` → `syncStatusChanged` + `membersChanged`; file `transferFinished` → `transferFinished(favoriteId:ok:)` + `libraryChanged` + `syncStatusChanged`; thumbnail transfers → only `libraryChanged` on finish; `transferPaused` → `libraryChanged` + `syncStatusChanged` (not a failure); `removedFromGroup` → + `membersChanged` + `syncStatusChanged`; `joinAttemptFailed` → `membersChanged`. RustCore also emits `syncStatusChanged` after `setNetworkAllowed`/`setForeground`/`updateSettings`, `membersChanged` after group calls, so `SyncCoordinator` re-advertises.
- `SyncPhase`: `removedFromGroup` → `.noGroup` (with `GroupState.removedFromGroup`), `waitingForNetwork` → `.offline` on a Mac / `.waitingForWiFi` on phones (as MockCore), `upToDate` → `.idle`.
- `DeviceDelivery.code`: `paused` and `updateRequired` → `.other` ("Sync paused", "Needs a LocalPocket update"); when the favorite has a conflict the other devices' lines are `.differentVersion`.
- `GroupState.members`: removed devices are hidden; this device is always listed (also without a group); `favoriteCount` for this device only.
- `FavoriteSummary.subtitle`: textual → one-line excerpt; files → "PDF · 2.4 MB" / "Image · 2400×1200 · 3.1 MB" (info when present).
- `fileURL(favoriteId:)` and `FavoriteDetail.fileURL` return the *named* hard link.
- `ensureLocal` throws `.networkNotAllowed` (after queuing the request) when sync is waiting for the network, like MockCore.
- `join` maps `Io`/`Closed`/`Timeout` to `.other("Couldn't reach that device…")`.

## 2. How the apps adopt `RustCore`

Both app targets add the local package `apple/Packages/LocalPocketRustCore` (product
`LocalPocketRustCore`) in `project.yml`, and `scripts/build-core.sh` must have run (consider a
pre-build script phase: `"$SRCROOT/../../scripts/build-core.sh"`; it is a ~4 s no-op when nothing changed).

**Mac — `apple/Mac/LocalPocketMac/App/CoreProvider.swift`:**

```swift
import LocalPocketRustCore

enum CoreProvider {
    static func makeCore() -> any LocalPocketCore {
        // Unit tests and snapshot runs keep the mock.
        if AppRuntime.isTesting || AppRuntime.snapshotDirectory != nil { return MockCore(deviceName: thisMacName, kind: .mac) }
        do {
            return try RustCore.make(dataDirectory: RustCore.defaultDataDirectory(), deviceName: thisMacName, kind: .mac)
        } catch {
            fatalError("LocalPocket could not open its library: \(error.localizedDescription)")  // or show an error window
        }
    }
    // thisMacName unchanged
}
```

- `defaultDataDirectory()` = `~/Library/Application Support/LocalPocket` (inside the container for the sandboxed App Store build).
- Direct build: record file clips with `NewClip(content: .file(url: url, bookmark: Bookmarks.make(for: url), nameOnly: false), …)`; App Store build: `nameOnly: true`, no bookmark. Starring/copying resolves bookmarks inside RustCore.
- On quit (`applicationWillTerminate`), `await (core as? RustCore)?.shutdown()` lets sessions say goodbye (optional; data is safe either way).
- **The Mac must run `SyncCoordinator` too**, or iPhones cannot find it during setup: `let sync = SyncCoordinator(core: core); sync.start(); Task { await sync.enterForeground() }` once at launch, and **never** call `enterBackground()` on the Mac (that stops advertising; the desktop profile keeps syncing regardless of window state). Info.plist: `NSLocalNetworkUsageDescription` and `NSBonjourServices = [_localpocket._tcp]` (macOS 15+ local-network privacy); App Store entitlements: network client + server.

**iPhone — `apple/iOS/LocalPocketiOS/App/CoreProvider.swift`:**

```swift
import UIKit
import LocalPocketRustCore
import LocalPocketInbox

enum CoreProvider {
    static func makeCore() -> any LocalPocketCore {
        if ProcessInfo.processInfo.environment["XCTestConfigurationFilePath"] != nil { return MockCore(deviceName: "iPhone", kind: .iphone) }
        let dir = AppGroup.shared().root.appendingPathComponent("LocalPocket", isDirectory: true)
        do {
            return try RustCore.make(dataDirectory: dir, deviceName: UIDevice.current.name, kind: .iphone)
        } catch {
            fatalError("LocalPocket could not open its library: \(error.localizedDescription)")
        }
    }
}
```

- Data lives in `<App Group>/LocalPocket/` next to the Share Extension's `<App Group>/inbox/`; RustCore sets the folder's protection class to "until first user authentication" (§5.1).
- The phone profile starts with the network **not** allowed; `SyncCoordinator` must be given the core (`SyncCoordinator(core: core)`), `start()` at launch, `enterForeground()` on scene-active and `enterBackground()` inside a `beginBackgroundTask` window (the core winds sessions down for 25 s). `InboxIngestor(group: .shared(), importer: CoreAdapter(core))` works unchanged.
- `LaunchOptions.simulateMac` only applies to MockCore.

**Both:** `FavoriteSummary.thumbnailURL` is a JPEG asset file **without an extension** — load it with `UIImage(contentsOfFile:)` / `NSImage(contentsOf:)` / ImageIO (they sniff content), not by UTType-from-extension.

## 3. Build and test

```sh
source scripts/env.sh
export CARGO_TARGET_DIR=$PWD/core/target/ffi
(cd core && cargo test --workspace --features lp-sync/testkit)
(cd core && cargo clippy -p lp-ffi -p lp-store --all-targets)
scripts/build-core.sh            # debug XCFramework + bindings
scripts/build-core.sh release
(cd apple/Packages/LocalPocketCoreFFI && swift test)
(cd apple/Packages/LocalPocketRustCore && swift test)
cd apple/Packages/LocalPocketRustCore
xcodebuild -scheme LocalPocketRustCore -destination 'generic/platform=iOS Simulator' -derivedDataPath build build
xcodebuild test -scheme LocalPocketRustCore -destination 'platform=iOS Simulator,name=iPhone 17 Pro' -derivedDataPath build
xcodebuild build-for-testing -scheme LocalPocketRustCore -destination 'generic/platform=iOS' -derivedDataPath build CODE_SIGNING_ALLOWED=NO
rm -rf build
```

Results (25 Nov 2026, Apple silicon, Xcode 26.4, Swift 6.3):

- **Rust workspace: 194 tests pass** (181 before + lp-ffi 8 unit + 4 integration + 1 lp-store), 0 failed, 3 ignored benchmarks. lp-ffi suite run 3× — stable. Clippy clean (lp-ffi, lp-store).
  - lp-ffi integration (`tests/node.rs`, node built outside any runtime as Swift does): empty data dir rejected; full library round trip (filters, unsorted, search, edit, tags, pin order, counts by collection, trash/restore/purge, collections, import + dedupe hint + missing source, duplicates, thumbnail jobs, set thumbnail, file path, keep offline, settings, storage, maintenance, `Closed` after shutdown); history round trip (text, repeat, link, file+bookmark, name-only, image cache, clip content of each kind, starring each kind, `SourceMissing`, pin/remove/clear, excluded app); two nodes on loopback (TXT keys, wrong password ×2 → attempts 4 then 3, `JoinAttemptFailed` on the admitter, join, note sync + `ItemArrived.fromName`, delivery `Synced`/`UpToDate` lines, removal → `RemovedFromGroup`, password change).
- **`LocalPocketCoreFFI` swift test: 5/5 pass.**
- **`LocalPocketRustCore` swift test (macOS): 8 pass + 1 skipped** (Keychain, opt-in `LP_KEYCHAIN_TESTS=1`); 4 runs, against both debug and release cores, no failure. Same suite on the **iPhone 17 Pro simulator: 8 pass, TEST SUCCEEDED**. iOS Simulator `build`: **BUILD SUCCEEDED**; iOS device `build-for-testing` (links the device slice): **TEST BUILD SUCCEEDED**.
  - `LoopbackTests.testJoinSyncFilesTrashHistoryAndRemoval`: group on A; B joins `127.0.0.1:<A's discoveryInfo().port>` with a wrong password (`.wrongPassword(attemptsLeft: 4)`) then the right one; TXT keys exactly `v k n c g`, `n` generic; note on A → `itemArrived(fromDevice: "Studio Mac")` on B in **≈ 25 ms**; A's badge `.synced`, lines `[.savedHere, .upToDate]`; 5 MiB file imported on B → `transferFinished(favoriteId:ok: true)` on A in **≈ 340–380 ms**, bytes identical, named `Product demo.mov`, progress events carry the favorite id; delete on A → in B's trash (TC37); history clip on A never on B (TC27); counts on B; A removes B → `.removedFromGroup` on B, B keeps its data, password change recommended then cleared (TC18/26/33).
  - `LoopbackTests.testConcurrentEditsMakeAConflictThatResolvesEverywhere`: both off the network (no advert, badge `.waiting`), concurrent body edits, back on → conflict on both (field `body`, both device names, badge `.conflict`, other line `.differentVersion`), resolve `.b` on A → cleared with the same body on both (TC15, TC40).
  - `LocalTests`: library/collections/counts; error mapping (`notFound`, friendly `invalid`, `sourceMissing`, `noGroup`); files named + deduplicated ("Unsorted"), subtitle, storage, maintenance keeps files; history with a real bookmark (resolves after the file is **renamed**), name-only, cached image, starring each, missing source creates nothing (TC05) and marks the clip; settings round trip, excluded app, history off, pause → no advert → resume → advert immediately; QuickLook thumbnail of an imported 1600×800 PNG is a JPEG ≤ 512 px (QuickLook itself works under `swift test`: 512×256 for a PNG, 512×512 for a .txt).

### Build time and size

| Build | Time |
|---|---|
| `build-core.sh` debug after the API change (deps cached, host bindgen rebuilt) | 37.6 s (cargo 16.0 s, bindgen 20.7 s, xcframework 0.9 s) |
| `build-core.sh release` (lp-* crates rebuilt, thin LTO) | 51.0 s (cargo 49.0 s) |
| `build-core.sh release` after an lp-ffi edit | 39.7 s |
| `swift test` LocalPocketRustCore (incremental) | ≈ 1.5 s of tests |

| XCFramework | Size |
|---|---|
| debug | 311 MB (≈ 104 MB per slice) |
| release | 180 MB (60 MB per slice) — **this is what is in the package now** |

Static archives include every dependency's objects; the linker dead-strips. The macOS test binary
linked against the release core (RustCore + tests + all Rust) is **13.4 MB**.
Disk: `core/target/ffi` ≈ 6.8 GB (host debug for tests, 3 targets × debug + release);
`cargo clean --target-dir core/target/ffi` if space is short.

## 4. Deviations

- **Synchronous constructor** (`LocalPocketNode.start`, `RustCore.make`) instead of async, so `makeCore()` stays a one-line swap. It blocks only while the databases open.
- `FfiNodeConfig` has two fields beyond the brief: `network_allowed` (initial gate) and `test_mode`.
- Event conversion happens on a dedicated `lp-events` thread (not on core threads), with coalescing.
- `ThumbnailService` and bookmarks live in Swift (no `Thumbnailer` foreign trait): Swift pushes thumbnails with `setThumbnail`.
- `fileURL` returns a hard-linked, correctly named file in `<data>/named/` rather than the raw `assets/ab/cd/<sha>` path.
- The XCFramework left in the package is the **release** build (smaller on a tight disk). `scripts/build-core.sh` (debug) restores the debug one; the generated Swift is identical.

## 5. Contract requests (LocalPocketKit, for the lead)

1. `DeliveryCode`: add `paused` and `updateRequired` (today `.other` + English text).
2. `CoreEvent`: add `transferPaused(favoriteId: String?, reason: …, neededBytes: Int64)` so the phone can say "Free up space" for a paused download (TC24). Today it only triggers `libraryChanged` / `syncStatusChanged`.
3. `GroupState`: add `shortCode: String` (the code this device shows during setup, §8.5) — available now as `(core as? RustCore)?.node.shortCode()`.
4. `LocalPocketCore`: `addPeer(host:port:)` for the manual-address fallback (§8.5) — available as `node.addStaticPeer(host:port:)`; `setCollectionColor(id:index:)` / `moveCollection(id:parentId:)` — available as `node.setCollectionColor` / `node.setCollectionParent`.
5. `history(search:)` has no paging; RustCore returns at most 5,000 clips. Suggest `history(search:offset:limit:)`.
6. `importFile(at:title:collectionId:)` cannot pass display info ("2:14", "2400×1200", page count); the core supports it (`ImportOptions.info`). Suggest an `info: String?` parameter (the apps can read it with AVFoundation/ImageIO), or let the ThumbnailService fill it (needs an `lp-store` "set info" edit).
7. Optional: `SyncPhase.removedFromGroup` (today `.noGroup` + `GroupState.removedFromGroup`).

## 6. Known gaps / TODOs

- **Keychain store not exercised by automated tests** (opt-in test; unsigned `swift test` runners may prompt). Must be checked once in a signed app on each platform; on macOS confirm the data-protection keychain path (needs the app's keychain access group) vs the login-keychain fallback.
- **attemptsLeft is a joiner-side estimate** (see §1.1).
- **Free space on iPhone** comes from `statvfs` in lp-store; `volumeAvailableCapacityForImportantUsage` is not passed down (no FFI for `set_free_space_override` yet).
- **Display info** (`info`) is never set for imports (contract request 6), so file subtitles show type and size only.
- **UniFFI async calls are not cancelled** when the Swift task is cancelled; they run to completion (short store calls; `join` is bounded by the core's timeouts).
- Thumbnail backfill handles ≤ 200 favorites per launch/maintenance run; very large own libraries catch up over several runs.
- `RustCore` released without `shutdown()` stops the runtime abruptly (sessions are cut, data is safe; a partial download resumes later).
- The real-device "done when" (both apps on a Mac + iPhone over Wi-Fi with Bonjour) is for the app agents; this package was verified on loopback, the iOS simulator and by linking the device slice.
