# mac-wiring — the Mac app on the real core

Owner paths: `apple/Mac/**`, this file. No shared package was edited (`apple/Packages/*`, `apple/iOS`, `core/` untouched).

## 1. What changed

**Project** (`apple/Mac/project.yml`): both app targets now link `LocalPocketRustCore`, `LocalPocketCoreFFI` and `LocalPocketPlatform` (product `LocalPocketPlatform`) besides Kit/UI. `scripts/build-core.sh` must have run first (no pre-build phase: `ENABLE_USER_SCRIPT_SANDBOXING` blocks it; see gaps).

**Core selection** (`App/CoreProvider.swift`)
- `CoreProvider.makeCore()` → `RustCore.make(dataDirectory:deviceName:kind: .mac, profile: .desktop, secrets:)`. Default data dir `RustCore.defaultDataDirectory()` = `~/Library/Application Support/LocalPocket` (Direct) / the sandbox container's Application Support (App Store); device name = computer name; secrets = `KeychainSecretStore`. A failure shows a critical alert and quits (no `fatalError`).
- `LaunchOptions` (launch arguments, below). With `-LPDataDir` the secrets go to `FileSecretStore` (files, mode 0600, in `<dataDir>/test-secrets/`), so test instances never share or write Keychain items. Snapshot/self-test runs without `-LPDataDir` get a fresh temp folder: **debug runs can't touch the real library**.
- `MockCore` for unit tests (`XCTestConfigurationFilePath`) and `-LPMock YES`.

**Discovery** — `Services/NetworkMonitor.swift` (`DiscoveryService` hook) deleted. `AppEnvironment.startSync()` creates LocalPocketPlatform's `SyncCoordinator(core:)`, `start()`s it and calls `enterForeground()` once; `enterBackground()` is never called on the Mac. With MockCore it only runs the platform `NetworkMonitor(policy: .desktop)` → `setNetworkAllowed` (no fake Bonjour adverts). Quit: `applicationWillTerminate` stops discovery and waits ≤ 2 s for `RustCore.shutdown()` on a detached task (an earlier `.terminateLater` version deadlocked when `terminate` was called from a main-actor task — fixed).
- `Services/LocalAddress.swift`: Bonjour host name (`SCDynamicStoreCopyLocalHostName` + `.local`), LAN IPv4, `parse("host:port" | "[v6]:port" | "host port")`.
- `DevicesModel`: `sync`, `shortCode` (`GroupState.shortCode`), `manualAddresses` (`<host>.local:<port>`, `<ip>:<port>` from `discoveryInfo().port`), `localNetworkDenied` (`browserState == .permissionDenied`), `networkUnavailable`, `nearby` (Bonjour results), `join(_:password:)`, `join(address:password:)`, `connect(address:)` → `addPeer`.
- Devices screen: **new "Or join a group you already have" card** on the no-group screen (pick a nearby device showing its code, or type an address, + password; errors such as "That password didn't work. 4 tries left…" inline) — needed for a second Mac. "Add a device" shows **This Mac's code**, both addresses, and "Connect to a device by address…" (`addPeer`). Banners: Local Network access off (button opens System Settings › Privacy & Security › Local Network), not on Wi-Fi/Ethernet.

**Contract v1.1/1.2 adoptions**
- Sidebar counts from `counts()` (`allCount`, `unsortedCount`, `collectionCounts`, `historyCount`); the 100k-row scan and `LibraryModel.visible`/`scanLimit` are gone. Unsorted uses `FavoriteQuery.unsortedOnly` and pages like every other list.
- History: `needsFilePick` uses `HistoryClip.nameOnly`; "Copy" re-copies text/links, and files/images through `clipContent(id:)` (`.file` → file URL on the pasteboard; `.unavailable` → "The original is gone…" toast). `Fmt.storedAs` localizes the stored-as wording (incl. `nameOnly`).
- "Where it lives" lines come from `DeviceDelivery.code` (`Fmt.deliveryLine`, incl. `paused`, `updateRequired`, `downloading … %`); `.other` falls back to the core text.
- `transferPaused`: clears the row/detail progress, records the reason, the detail shows a "Download paused" card with the reason; no-space keeps its toast.
- Clipboard file clips use `Bookmarks.make(for:)` (security-scoped) in the Direct build; App Store: name only.
- String Catalog: +53 keys (all new UI and code-based lines) with zh-Hans and zh-Hant; plus `Only here` / `Synced` / `Waiting` / `Pick a version` (`extractionState: manual`) so LocalPocketUI's `DeliveryBadge` (NSLocalizedString in the main bundle) is localized. FavoriteKind label keys already existed.

**Thumbnails** — `ImageLoader` (FileServices): ImageIO downsampling off the main thread, sniffs the extension-less JPEG, NSCache. List `Thumb` loads `thumbnailURL` asynchronously (fill for images/videos, fit-on-card for documents) and falls back to `KindTile`. Detail preview: core thumbnail first, then a 1400 px image decode / QuickLook for the local file; the image preview no longer decodes full-size images synchronously in `body`.

**Debug** — Debug menu: "Simulate iPhone" items only with MockCore (hidden on the real core — chosen over a second in-process RustCore; two real instances are tested with `-LPDataDir` instead); real core shows "Copy a Test Text", "Copy a Test File (as in Finder)", "Reveal Data Folder". `SnapshotRunner` works on both cores (mock-only steps skipped). New `App/SelfTestRunner.swift` (DEBUG): scripted end-to-end runs that drive the app's own models; see §2.

## 2. How to run

```sh
source scripts/env.sh && scripts/build-core.sh release      # or debug; regenerates the XCFramework + bindings
cd apple/Mac && xcodegen generate
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct   -configuration Debug -derivedDataPath build build
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-AppStore -configuration Debug -derivedDataPath build build
xcodebuild test -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct -configuration Debug -derivedDataPath build
APP=build/Build/Products/Debug/LocalPocketMac.app/Contents/MacOS/LocalPocketMac
$APP -LPDataDir /tmp/lp-a                      # real core, isolated library (no Keychain)
$APP -LPMock YES                               # sample data + Debug ▸ Simulate iPhone
```

| Launch argument | Effect |
|---|---|
| `-LPMock YES` | MockCore |
| `-LPDataDir <path>` | real core in that folder; secrets in files there |
| `-LPDeviceName <name>` | device name instead of the computer name |
| `-LPSnapshotDir <path>` | (Debug) render all screens light/dark + quick panel, quit |
| `-LPSelfTest <path>` | (Debug) scripted run → `<path>/selftest.log` + PNGs, quit; `-LPStayOpen YES` keeps it open |
| `-LPSelfTestRole solo\|reopen\|host\|join` | which script (default `solo`) |
| `-LPTestPassword <pw>` | group password for host/join |
| `-LPJoinInfo <host-out>/host.json` | join: where the host wrote its port/code |

Two instances on one Mac:
```sh
$APP -LPDataDir /tmp/lp-h -LPSelfTest /tmp/out-h -LPSelfTestRole host -LPTestPassword violet-comet-2741-test -LPDeviceName "Test Mac 1" &
$APP -LPDataDir /tmp/lp-j -LPSelfTest /tmp/out-j -LPSelfTestRole join -LPTestPassword violet-comet-2741-test -LPDeviceName "Test Mac 2" -LPJoinInfo /tmp/out-h/host.json
```
The sandboxed App Store build can't write outside its container: run it without `-LPDataDir` (temp folder in the container) and read the `[selftest]` lines on stdout.

## 3. Results (25 Nov 2026, release core, Xcode 26.4)

- **Unit tests: 43 pass, 0 fail** (34 existing + 9 new in `RealCoreWiringTests.swift`: RustCore in a temp dir — fresh library has no group, counts/unsortedOnly, Chinese 2-char search, History re-copy via `clipContent` incl. missing original, transferPaused; address parsing, delivery-code wording, nameOnly → file pick, FileSecretStore 0600 round trip).
- **Both schemes build**, 0 errors, 0 warnings in app sources.
- **Solo self-test (Direct, real core, temp dir): 46/46 PASS, ~23 s, clean exit.** Fresh library → no group, Devices shows Create (+ Join); create group → short code, port, TXT `c g k n v`, Bonjour advert running, addresses shown, password reveal; text / Chinese / code favorites; search `northwind`, `会议`, `春季`, no-match; collection + Unsorted + counts; import PNG 1600×900 → **512×288 JPEG thumbnail** (no extension), `.txt` → 512×512 QuickLook thumbnail, row loads it, file keeps its name, `savedHere` line, "already saved in Unsorted" hint; delete → Recently deleted (≥ 29 days) → restore; History records a string put on `NSPasteboard.general` and a Chinese one (2-char search), copy-again restores it and is not re-recorded; **a file URL put on the general pasteboard → History row "Reference only · 0 bytes copied", bookmark still resolves after renaming the file, copy-again puts the file back, star → favorite with identical bytes, survives deleting the original, clip then reports unavailable**; quick panel finds "northwind" and a real Enter key event copies it.
- **Reopen (second launch on the same folder): 5/5 PASS** — group, favorites, secrets (file store) and thumbnails persist.
- **App Store build self-test: 41/41 PASS** — same flow; Finder file kept as *name only* ("File name only · drag it in to save"), needs a file pick, can't be re-copied (TC44). Temp folder removed afterwards.
- **Two processes on this Mac: host 8/8, joiner 10/10 PASS.** Joiner's Bonjour browser found the host (`<host>.local:<port>`, matching short code), wrong password → "That password didn't work. 4 tries left before a short wait.", right password joined (2 members), host's note (with Chinese) and an 11 KB file arrived on the joiner, file complete and byte-identical with its name; joiner's reply arrived on the host with `itemArrived(from: "Test Mac 2")`; host's note shows "Test Mac 2: Up to date", badge Synced; joiner's reply acknowledged.
- `-LPMock YES -LPSnapshotDir` still produces all 16 mock screenshots.
- Screenshots of the real-core app: `apple/Mac/screenshots/real-core/` — `favorites-thumbnails.png`, `history.png`, `devices-code-and-address.png`, `second-mac-after-sync.png`.
- `~/Library/Application Support/LocalPocket` was never created; no Keychain items written; no instance left running.

## 4. Not verified / known gaps

- **Normal launch on the real library + Keychain** was not run (by rule). Ad-hoc-signed builds use the login-keychain fallback, which may prompt after each rebuild; check once in a signed build.
- The self-test drives the **models**, not clicks; the new Join card and address field were checked in screenshots only. The Local Network **denied** banner was not seen live (Bonjour worked here), nor the macOS paste-privacy prompt (the self-test sets `assumeConsent` without persisting it; reading the app's own pasteboard writes raised no prompt).
- Snapshots taken late in a long scripted run sometimes show a faded band (an offscreen-render artifact after many pasteboard/toast changes); the shipped screenshots come from the clean `reopen` pass. The live app is unaffected.
- `DeviceInfo.status` (member lines on Devices, e.g. "Nearby · up to date") is still the core's English text.
- Bonjour `n` is the generic kind ("Mac"), so the Join list identifies devices by code, not name (by design, §8.5). Other LocalPocket instances on the LAN (e.g. the iOS agent's) also appear in that list.
- No Xcode pre-build phase runs `build-core.sh` (user-script sandboxing); run it by hand after core changes.
- Debug menu's simulated iPhone is MockCore-only.

## 5. Contract requests

1. `HistoryClip`: a machine-readable storage kind (`enum ClipStorage { text(bytes), reference, nameOnly, cachedCopy(bytes), expired }`). The Mac maps the English `storedAs` prefixes (`Fmt.storedAs`).
2. `DeviceInfo`: a status code (like `DeliveryCode`) so member lines can be localized.
3. `history(search:offset:limit:)` (RustCore caps at 5,000).
4. LocalPocketUI: ship a package String Catalog (`bundle: .module`); today its keys must exist in each app's catalog (the Mac adds them with `extractionState: manual`).
5. Optional: `setCollectionColor` / `moveCollection(id:parentId:)` on `LocalPocketCore` (the Mac has no UI for them yet).
