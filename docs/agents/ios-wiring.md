# ios-wiring — the iPhone app on the real core

Scope: `apple/iOS/**`, `apple/Packages/LocalPocketPlatform/**`, this file. The iPhone app now runs on
`RustCore` (Rust core → UniFFI → `LocalPocketRustCore`). `MockCore` stays available for UI tests,
screenshots and the demo tools.

## 1. What changed

### Project (`apple/iOS/project.yml`)
- Local package `../Packages/LocalPocketRustCore`, linked by the **app target only**. The Share
  Extension still links only `LocalPocketInbox` + `LocalPocketUI` + `LocalPocketKit`. Checked in the
  built product: `ShareExtension.appex` is 1.9 MB and has no `uniffi`/`lp_ffi` symbols; the app's
  debug dylib has them.
- No pre-build script phase for `scripts/build-core.sh` (user-script sandboxing is on and cargo
  writes outside the project). Run `scripts/build-core.sh` before building the app.

### Core selection (`App/CoreProvider.swift`, `App/LocalPocketApp.swift`)
- `CoreProvider.makeCore(launch:) throws` → `RustCore.make(dataDirectory:deviceName:kind: .iphone, profile: .phone)`
  with the default `KeychainSecretStore`.
  - Data: `<App Group>/LocalPocket` (next to the extension's `inbox/`). If the App Group is not
    provisioned it falls back to `Application Support/LocalPocket` (`RustCore.defaultDataDirectory()`),
    and the Share Extension then cannot hand items over. In the simulator with the ad-hoc signing in
    `project.yml` the App Group **is** honoured (verified: data landed in
    `…/Containers/Shared/AppGroup/<uuid>/LocalPocket`).
  - Device name: `UIDevice.current.name` (generic "iPhone" on iOS 16+ devices without the
    user-assigned-name entitlement; the simulator reports "iPhone 17 Pro"), "iPhone" if empty.
- `MockCore` when `-LPMock YES` or under unit tests (`XCTestConfigurationFilePath`).
- Debug only: `-LPFreshData YES` starts the real core on an empty temporary library with
  `InMemorySecretStore` (used by the real-core UI test).
- If the library cannot be opened the app shows `StartupErrorView` (message + Try again) instead of
  crashing (`Boot.open()`).
- Settings > Developer shows Core (RustCore/MockCore), library location, this iPhone's short code and
  the listening port; "Simulate a Mac" only with MockCore. The Devices demo card and the demo password
  hint only appear with the simulated Mac.

### App model (`App/AppModel.swift`)
- `start()` is now single-flight: `didBecomeActive()` waits for the first run. Before, on a fresh install
  activation could read the clipboard (paste prompt) before onboarding had been decided, so Favorites
  flashed first. Found while testing in the simulator.
- `counts: LibraryCounts?` from `core.counts()`, reloaded on `libraryChanged`.
- Downloads: `download(_:)` marks the request, clears the spinner if `ensureLocal` finds the file
  already local; `transferFinished` toasts only for downloads the user asked for (automatic downloads and
  History clips, which have no favorite id, arrive quietly; failures always toast); `pausedTransfers[id]` keeps the pause reason for
  the detail screen; `transferPaused` toasts only for requested downloads.
- `setKeepOffline(_:keep:isRemote:)`: turning it on for a remote file also starts the download (on
  Wi-Fi) so progress shows.
- `connect(to:)` → `core.addPeer(host:port:)` + `syncNow()` (Devices > "Not connecting? Enter the device's address").
- `backgroundRefresh()`: the phone core makes no new connections in the background, so the refresh
  opens the gate (`setForeground(true)`), runs `syncNow`, waits until idle with nothing pending
  (≤ 20 s), then closes it again unless the app came forward meanwhile.

### Screens
- Favorites: chips **All · n**, each collection **· n**, **Unsorted · n** (shown when non-empty;
  `FavoriteQuery(unsortedOnly: true)`); selection falls back to All if the collection disappears.
- Detail: "Where it lives" lines use `DeliveryCode` → localized strings (core English text only for
  `.other`; `.downloading` shows the live percentage); download card shows the pause reason; remote
  images/videos show the core thumbnail behind the cover.
- Thumbnails: `ImageLoader.coreThumbnail` reads the extension-less JPEG with
  `UIImage(contentsOfFile:)` and downsizes it (`ItemThumb`, `PreviewBlock`).
- History copy-again uses `core.clipContent(id:)`: text/link → pasteboard, files → `NSItemProvider`,
  images → `UIImage`, `.unavailable` → "This copy is no longer available. Star clips you want to keep."
- Onboarding on the real core: opens on its own when `groupState().hasGroup == false`; "Finding your
  Mac" lists Bonjour results with their short code; manual address → `join(endpoint:)` (the core keeps
  the admitter as a static peer); `wrongPassword(attemptsLeft:)` / `tooManyAttempts` use the existing
  UI; "You are in" count follows the library live during the first sync; "Your group is ready" (first
  device) shows this iPhone's `shortCode` for the Mac.
- String Catalog: 33 new zh-Hans/zh-Hant entries (delivery lines, pause messages, startup error,
  address link, the `LocalPocketUI` `DeliveryBadge`/`FavoriteKind.label` keys looked up in the app
  bundle — marked `extractionState: manual`). Developer-section strings stay English.

### LocalPocketPlatform (backward compatible)
- `DiscoveryTXT.endpoint(host:port:txt:instanceName:)` — new optional `instanceName` (default nil);
  `BonjourBrowser` now fills `PeerEndpoint.instanceName`, so `RustCore.peersChanged` gets it.
  New test `testEndpointCarriesInstanceName`.

## 2. How to run

```sh
source scripts/env.sh && scripts/build-core.sh debug          # XCFramework + bindings
(cd apple/Packages/LocalPocketPlatform && swift test)
cd apple/iOS && xcodegen generate
xcodebuild -project LocalPocketiOS.xcodeproj -scheme LocalPocketiOS \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' -derivedDataPath build build   # or: test
```

Launch arguments: `-LPMock YES` (MockCore + simulated Mac), `-LPFreshData YES` (debug, empty real
library), plus the existing `-LPOnboarding`, `-LPNoClipboardCheck`, `-LPScreen …`, `-LPOffWiFi`.

Real sync against a Mac-side core (what was done here):

```sh
LP=core/target/ffi/debug/lp            # CARGO_TARGET_DIR=core/target/ffi cargo build -p lp-cli
$LP --dir /tmp/lp-mac init --name "Test Mac"
$LP --dir /tmp/lp-mac group create --password harbor-maple-71
$LP --dir /tmp/lp-mac serve --port 47700
# optional, to test the real Bonjour path (lp serve does not advertise):
dns-sd -R lp-test-mac _localpocket._tcp local 47700 v=1 k=mac n=Mac c=<code printed by serve>
# in the app: Find my Mac → pick "Mac · code …" (or enter 127.0.0.1:47700) → password
```

## 3. Results (25 Nov 2026, Xcode 26.4, iPhone 17 Pro simulator iOS 26.4, debug core)

- `swift test` LocalPocketPlatform: **41 tests, 0 failures** (1 skipped: opt-in Bonjour round trip).
- `xcodebuild build`: **BUILD SUCCEEDED**, no warnings in app/extension sources.
- `xcodebuild test`: **17 unit + 6 UI tests, 0 failures.**
  - New `RustCoreAppTests` (real `RustCore`, temp dirs, in-memory secrets, test KDF, fake discovery):
    fresh install → onboarding; create group → short code; Share-inbox ingest of a text + a 64 KB
    file into the real core (named file, counts, inbox emptied); join a "Mac" core by address (wrong
    password → `attemptsLeft: 4`, then right), Mac→phone note with arrival toast, phone→Mac note,
    24 MB file stays `.remote` with `downloadsWhenOpened`, `download()` → local, correct name and
    size, finish toast, delete on phone → Mac trash.
  - New `RealCoreUITests.testFreshInstallCreatesGroupAndSavesANote` (`-LPFreshData`): onboarding
    opens by itself, "This is my first device" → group + code shown, empty list, note via composer,
    Unsorted chip appears.
  - The 5 existing UI tests run on `-LPMock YES` and pass.

### Real sync, simulator app ↔ `lp serve` (manual, all passed)
1. Fresh install (uninstalled first) → onboarding opens without flags, no paste prompt.
2. "Finding your Mac": the service advertised with `dns-sd` was found by the app's real
   `BonjourBrowser`, shown as **Mac · code 4272**; joining used the resolved `.local` host name.
3. Wrong password → "4 tries left", a second wrong one → "3 tries left"; right password → "You are in"
   (real Argon2 KDF, Keychain secret store in the simulator — worked).
4. Two notes added with `lp add-text` while on "You are in": count went 0 → 2 live.
5. Note written on the iPhone → `lp list` shows it.
6. `lp import` of a 30.7 MB TIFF → iPhone row shows the download badge "30.7 MB", detail says
   "Not on this iPhone yet · stored on your Test Mac"; Download → "Downloaded and checked", image
   preview, QuickLook opens it as "Studio poster"; SHA-256 of the file in
   `<App Group>/LocalPocket/named/…` equals the source.
7. `lp delete` on the Mac → gone from the iPhone list, in iPhone Recently Deleted; delete on the
   iPhone ("Delete on both") → `lp trash` lists it.
8. A Share-Extension-style inbox item written into the real App Group container + Darwin signal
   (`notifyutil -p com.localpocket.shared.inbox-changed`) → imported and synced to the Mac.
9. HOME → after the background grace the Mac's change stays pending for the iPhone; foreground →
   delivered (pending 0) with the "arrived from Test Mac" toast.
10. Clipboard-on-open recorded a History clip; Copy (via `clipContent`) worked; the clip never reached
    the Mac (`lp search` 0 results, TC27).

Screenshots: `apple/iOS/screenshots/real-core/` — `1-onboarding-found-mac.png`,
`2-favorites-synced.png`, `3-detail-not-on-iphone-yet.png`, `4-detail-downloaded.png`.
Afterwards: `lp serve` and `dns-sd` stopped, app uninstalled, simulator shut down, scratch dirs deleted.

### Not verified here
- **Real Wi-Fi between a physical iPhone and a Mac** (the simulator shares the Mac's network stack;
  loopback/host-name only). Also not: the Local Network permission prompt and denial path, device
  Keychain/data-protection behaviour (locked device, background after first unlock), `BGAppRefreshTask`
  (doesn't run in the simulator), the Share Extension UI end to end with large files on device memory
  limits, cellular → "Waiting for Wi-Fi" on a real path change (only the demo override).
- Thumbnails from another device (the CLI never makes thumbnails; only the importing device does), so
  the thumbnail-behind-cover path was exercised only by code, not on screen.
- The Mac app itself (owned by the mac agent); the counterpart here was `lp serve`.

## 4. Deviations
- `CoreProvider.makeCore` throws (instead of `fatalError`) and the app shows an error screen.
- `-LPFreshData` (debug) added for UI tests on the real core.
- Background refresh toggles `setForeground(true/false)` around one sync round (needed by the phone
  profile; architecture §10.3 "one short sync round").
- `scripts/build-core.sh debug` was run as asked, so the package now holds the **debug** XCFramework
  (311 MB) instead of the release one (180 MB) the ffi-bridge agent left; run `build-core.sh release`
  to switch back.

## 5. Contract requests
1. **Keychain on reinstall** (`LocalPocketRustCore/SecretStores.swift`): Keychain items survive app
   deletion on iOS, the data dir does not. Please confirm the core tolerates stale secrets with an
   empty data dir (or namespace secrets by a per-install id stored in the data dir).
2. **`ensureLocal` return value** (`LocalPocketCore`): return `AssetLocalState` (or a Bool "already
   local") so the app need not re-query `favorite(id:)` to clear its spinner.
3. **`DeliveryCode.downloading` progress**: add the fraction to `DeviceDelivery` (today only in the
   English `status` text); the app uses its own transfer progress instead.
4. **Device name**: `UIDevice.current.name` is "iPhone" on iOS 16+; consider letting the user name the
   device during onboarding (`renameThisDevice` exists; no UI asked for in the PRD).

## 6. Known gaps / TODOs
- Status strings the core still returns in English: member status ("Nearby · up to date"),
  `CoreError.other` / `invalid` texts, `HistoryClip.storedAs`, `FavoriteSummary.subtitle` type words
  ("Image · 30.7 MB"). They need codes in the contract to be localized.
- During typing in the simulator a note was saved with only the first 20 characters (the automation
  tapped Save before the typed text landed) — a test-driving artifact, not an app bug; noted because
  the row "Studio is open Satur" appears in `2-favorites-synced.png`.
- The "Off Wi-Fi" pill can show for a moment at launch until `NWPathMonitor` reports (pre-existing).
- `apple/iOS/build` (723 MB derived data) is left for re-runs; delete it when space is needed.
