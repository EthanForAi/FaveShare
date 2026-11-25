# ios-app agent notes

Scope: iPhone app (`apple/iOS/**`), Share Extension, and the shared Apple platform-services package
(`apple/Packages/LocalPocketPlatform/**`). Built against the `LocalPocketCore` protocol with `MockCore`.

## 1. What was built

### LocalPocketPlatform (Swift package, macOS 14 + iOS 17)

Two products:

- **`LocalPocketInbox`** (no dependencies, linked by the Share Extension)
  - `AppGroup` — `group.com.localpocket.shared` container (`inbox/`, `collections.json`), falls back to a private folder if the group is not provisioned.
  - `InboxManifest` / `InboxItemType` — versioned `manifest.json` (type, payloadFile, originalFilename, title, text, url, collectionId, sourceApp, createdAt); unknown fields tolerated.
  - `InboxWriter` — `writeText`, `writeLink`, `writeFile(copying:)`. Files are copied with `FileManager.copyItem` (copyfile/clonefile, streamed) under `NSFileCoordinator`; the manifest is written last with an atomic rename, so a folder without a manifest is incomplete. File names are sanitized.
  - `CollectionsSnapshot` — collections list the app writes for the extension's picker.
  - `InboxSignal` — Darwin notification post + `Observer`.
- **`LocalPocketPlatform`**
  - `DiscoveryTXT` — RFC 6763 TXT encode/decode and `PeerEndpoint` mapping. Keys: `v` version, `k` kind, `n` display name, `c` short code, `g` group tag (long aliases accepted).
  - `BonjourAdvertiser` — `DNSServiceRegister` for `_localpocket._tcp` with name/port/TXT from `core.discoveryInfo()`; TXT-only changes use `DNSServiceUpdateRecord`; nil stops.
  - `BonjourBrowser` — `NWBrowser` (`bonjourWithTXTRecord`), each result resolved with `DNSServiceResolve` (no probe connection to the peer). Exposes `BrowserState` incl. `.permissionDenied` (`kDNSServiceErr_PolicyDenied`).
  - `NetworkMonitor` + `NetworkPolicy` — `NWPathMonitor`; phone = Wi-Fi only (cellular never; a joined hotspot is Wi-Fi); desktop = Wi-Fi or Ethernet; simulator = like the host Mac. Path "satisfied" is not required (LAN without internet still syncs, TC19).
  - `SyncCoordinator` (`@Observable`, main actor) — wires monitor/advertiser/browser to a core: always tells the core `setNetworkAllowed`; advertises and browses only in foreground **and** when allowed; re-advertises on `membersChanged`/`syncStatusChanged`; filters its own instance from results, calls `peersChanged`, exposes `discovered` for onboarding; `enterForeground`/`enterBackground`; `networkOverride` for the demo "Leave Wi-Fi".
  - `InboxIngestor` (actor) — imports complete inbox folders via `createText`/`importFile` in share order; writes an `.imported` marker then deletes the folder; permanent errors drop the folder, transient ones (e.g. `noSpace`) keep it; stale manifest-less folders (>1 h) are cleaned; overlapping calls coalesce; a deleted target collection falls back to Unsorted.
  - `CoreAdapter`, `SyncControllable`, `InboxImporting` — narrow protocols over `LocalPocketCore` so tests can use spies.

### iPhone app (`apple/iOS`, xcodegen)

Targets: `LocalPocketiOS` (com.localpocket.ios), `ShareExtension` (com.localpocket.ios.share), `LocalPocketiOSTests`, `LocalPocketiOSUITests`. Both app and extension carry the App Group entitlement.
Info.plist: `NSLocalNetworkUsageDescription`, `NSBonjourServices` [`_localpocket._tcp`], photo library usage strings, `UIBackgroundModes` [fetch], `BGTaskSchedulerPermittedIdentifiers` [`com.localpocket.ios.refresh`], `CFBundleLocalizations` en/zh-Hans/zh-Hant.

- `App/CoreProvider.swift` — **the one line** that picks the core (`MockCore(deviceName: "iPhone", kind: .iphone)`); swap for `RustCore` at integration. Also `LaunchOptions` (`-LPOnboarding`, `-LPNoClipboardCheck`, `-LPSimulateMac`, `-LPScreen favorites|history|devices|settings|add|onboarding|removed|detail:<id>`, `-LPOffWiFi`).
- `App/AppModel.swift` — app state, event handling (library/history/members/sync status, item arrived → highlight + toast, transfer progress, version mismatch, removed), lifecycle (foreground → `setForeground(true)`, ingest inbox, advertise/browse, sync, clipboard check; background → `setForeground(false)` inside `beginBackgroundTask`; `BGAppRefreshTask` via SwiftUI `.backgroundTask(.appRefresh)` → ingest + `syncNow`), toasts with Undo, `DemoMac` (second linked `MockCore`).
- Screens (SwiftUI, prototype look: violet primary, sun-yellow FAB/star, mint synced, rounded heavy titles, soft cards, springs):
  - **Favorites** — title + sync pill (Synced / Off Wi-Fi / Syncing / Mac away / Not paired), search, type filter, collection chips, rows (KindTile/thumbnail, pin, subtitle, `DeliveryBadge` with size + download icon for remote files, progress while downloading), swipe pin/delete, pull to refresh = sync now, arrival highlight, staggered appear, yellow + button.
  - **Detail** — preview (text/code, link with Open, image downsampled via ImageIO, video cover → AVKit player when local, files → QuickLook), "Not on this iPhone yet · size" card with Download / progress / "Download on Wi-Fi", Keep offline toggle, conflict card (keep A / B / both), collection (move menu), added, sync, "Where it lives", notes/tags, Edit sheet, pin + delete in the nav bar, delete confirmation sheet + Undo toast, bottom Copy + Share. Share = `UIActivityViewController` with text / URL / a correctly named copy (hard link) of the file; remote files open an explanation sheet with Download instead (TC21/29/30). Copy puts text/URL, or an `NSItemProvider` for files, on the pasteboard.
  - **Add sheet** — system `PasteButton` (no prompt), `PhotosPicker` (original file via `FileRepresentation`, streamed to a temp file, never loaded into memory), `fileImporter` (security-scoped), Write a note / Add a link composer (pushed in the sheet, collection chips, validation).
  - **History** — "Only on this iPhone" note, Paste card with `PasteButton`, list with copy + star (burst animation), swipe pin/remove, search, clear. Clipboard read once on foreground when `checkClipboardOnOpen`, only if `UIPasteboard.changeCount` changed and `hasStrings/hasURLs/hasImages` (non-prompting checks first) (TC45).
  - **Devices** — status card (Wi-Fi state, Sync now, demo Leave/Reconnect Wi-Fi), Local Network denied banner with Settings link, members with remove (confirmation), Add a device sheet (password reveal), change-password nudge + sheet with strength meter, demo card when no Mac linked.
  - **Settings** (4th tab, as PRD §9.2) — check clipboard on open, auto-download threshold (5/20/100 MB/Always), storage report + Clean up now, Recently Deleted (restore / delete now), language note, About, Developer section (Debug): simulate Mac, add a note on the Mac, Mac Wi-Fi, Mac removes this iPhone, this iPhone Wi-Fi, show onboarding, ingest inbox.
  - **Onboarding** — welcome → local-network explanation → "Finding your Mac" (Bonjour results + simulated Mac in demo builds, code shown, manual `host:port` entry) → password (attempts left / lockout countdown from `CoreError`, shake) → "You are in" with progress → app. "This is my first device" → create group with strength meter. "This iPhone was removed" screen with Join again.
- **Share Extension** — UIKit `ShareViewController` hosting a SwiftUI compose card: item previews, collection chips from the snapshot, Save. Handles movies, images, files/PDFs, URLs and text (Safari's URL+text collapses to the link). Files are copied inside the `loadFileRepresentation` callback with `InboxWriter` (flat memory for large videos), then `InboxSignal.post()` and `completeRequest`. Links `LocalPocketInbox` + `LocalPocketUI` (tokens) only; never the core or a database.
- Localization — `Localizable.xcstrings` for the app (292 keys) and extension (19 keys); English source, Simplified Chinese written by hand, Traditional Chinese generated from it with the ICU Hans-Hant transform plus Taiwan wording fixes (檔案, 影片, 設定, 網路, 連結, 剪貼簿, 「」). Best effort; a native reviewer should pass over zh-Hant.
- Accessibility — Dynamic Type text styles throughout, VoiceOver labels on icon buttons, combined row elements, 44 pt targets, Reduce Motion respected for staggered/pulse animations.

## 2. Build and test

```sh
# Package (39 tests; plus an opt-in real Bonjour round trip)
cd apple/Packages/LocalPocketPlatform && swift test
LP_BONJOUR_IT=1 swift test --filter BonjourIntegration   # advertises + browses + resolves on this Mac

# App
cd apple/iOS && xcodegen generate
xcodebuild -project LocalPocketiOS.xcodeproj -scheme LocalPocketiOS \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' -derivedDataPath build build
xcodebuild -project LocalPocketiOS.xcodeproj -scheme LocalPocketiOS \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' -derivedDataPath build test
```

Results (25 Nov 2026, Xcode 26.4, iPhone 17 Pro simulator, iOS 26.4):
- `swift test`: 40 tests, 0 failures (the opt-in Bonjour round trip is skipped by default; run with `LP_BONJOUR_IT=1` it passes: advertise → browse → resolve in under 1 s).
- `xcodebuild build`: succeeds, no warnings in our targets.
- `xcodebuild test`: 13 unit tests + 5 UI tests pass — open favorite → system share sheet appears; remote 486 MB video → share blocked with Download; add a note via the composer; History has the Paste button; onboarding finds the simulated Mac, wrong password shows "tries left", right password joins.
- Checked visually in light, dark and Simplified Chinese.

Under XCTest the app never reads the pasteboard on open (it would block on the system paste prompt).

Screenshots: `apple/iOS/screenshots/` (Favorites, detail of the 486 MB video, add sheet, History, Devices, onboarding).

### Device builds

Simulator builds use `CODE_SIGN_IDENTITY "-"` (Sign to Run Locally) with no team; the App Group entitlement is embedded and the simulator honours it. For a device: set `DEVELOPMENT_TEAM` and `CODE_SIGN_STYLE: Automatic` in `project.yml` (base settings), register the App Group `group.com.localpocket.shared` and both bundle ids in the developer account, then regenerate. Background refresh only runs on device (`BGTaskScheduler.submit` fails in the simulator and is ignored).

## 3. Deviations

- **Navigation titles**: root tabs hide the navigation bar and draw their own rounded heavy title + search field (prototype look). UIKit large-title appearance customization rendered no title on iOS 26, so it is not used.
- **Settings is a 4th tab** (PRD §9.2 lists it in the bottom bar).
- **Bonjour resolution** uses `DNSServiceResolve` and hands the core the mDNS host name (e.g. `Studio-Mac.local`) rather than an IP address. The core must resolve `.local` names (getaddrinfo does on Apple platforms). See TODO.
- **Onboarding trigger**: `MockCore` always reports `hasGroup == true`, so onboarding also opens with `-LPOnboarding YES` or Settings > Developer > Show onboarding. With a real core it opens when `groupState().hasGroup == false`.
- **Simulator network policy** allows wired Ethernet because the simulator reports the host Mac's interfaces.
- The extension links `LocalPocketUI` (for colours and `KindTile`), which brings in `LocalPocketKit` Swift code (no Rust core).
- `.xcodeproj` and `build/` are git-ignored in `apple/iOS/.gitignore` (generated). Remove the project line if the lead prefers to commit it.

## 4. Contract requests

1. **`MockCore` init parameter for a fresh device** — `MockCore(deviceName:kind:seed:hasGroup:)` (`LocalPocketKit/MockCore.swift`) so onboarding can be exercised without launch flags.
2. **TXT key convention** — please confirm/adopt `v`, `k`, `n`, `c`, `g` (see `DiscoveryTXT`) in `DiscoveryInfo.txt` produced by the Rust core, and that `instanceName` is the random per-install label.
3. **`DeliveryBadge` / `FavoriteKind.label` localization** (`LocalPocketUI/Tokens.swift`) — they return plain English `String`s; make them `LocalizedStringKey`/`LocalizedStringResource` with `bundle: .module` and ship a catalog in the package.
4. **MockCore sizes** — sample subtitles use binary MB ("486 MB") while `ByteCountFormatter` shows 509.6 MB for the same byte count; pick one so list subtitle and badge agree.
5. **`PeerEndpoint` instance name** — add `instanceName: String?` so the core can tell its own advertisement apart and keep per-service identity across address changes (the coordinator filters locally for now).

## 5. Known gaps / TODOs

- Real-device checks not done: Local Network prompt flow, `UIPasteControl` look on device, a 500 MB+ share through the extension (memory), background refresh, share to WeChat/WhatsApp/Telegram/Mail (TC21/22/29/30 need real apps).
- Bonjour resolution returns a host name, not addresses; if the core prefers IPs, add `DNSServiceGetAddrInfo` in `ServiceResolver` (TODO(ios-app)).
- No thumbnails are generated in the app (the core supplies `thumbnailURL`; `ItemThumb` shows it when present).
- History rows show `HistoryClip.text`; image clips from the Paste button are stored via `NewClip.imageData` (loaded into memory, as the protocol requires).
- Share Extension shows type tiles, not image thumbnails (keeps memory low).
- Collection-level "Keep offline" (PRD journey 18.1) is not exposed: the core API only has per-favorite `setKeepOffline`.
- zh-Hant strings are machine-converted from zh-Hans. Strings from `LocalPocketUI` and status text that the core returns (`DeviceInfo.status`, `DeviceDelivery.status`, `CoreError.errorDescription`) stay English; architecture §11.3 says the core should return codes, so these need codes or localized keys at integration.
