# mac-app — LocalPocket for macOS (SwiftUI + AppKit)

Owner paths: `apple/Mac/**`, this file. Built against `LocalPocketCore` with `MockCore`; no shared package was edited.

## 1. What was built

Plan tasks MAC-01…MAC-10, plus the Mac UI parts of UI-02 (group/devices), UI-03 (sync status, arrival highlight), UI-04 (transfer progress), SYNC-03 (conflict card). SYNC-08 has no Mac screen yet (see gaps).

**Project** (`apple/Mac/project.yml`, xcodegen → `LocalPocketMac.xcodeproj`)
- Targets: `LocalPocketMac` (Direct: no sandbox, hardened runtime, `FULL_FILE_ACCESS`), `LocalPocketMacAppStore` (sandbox: network client+server, user-selected read-write, bookmarks app-scope, app group in Release), `LocalPocketMacTests`. Both apps use bundle id `com.localpocket.mac`, macOS 14, ad-hoc "Sign to Run Locally".
- Schemes `LocalPocketMac-Direct` and `LocalPocketMac-AppStore`, each with standard Debug/Release, so `-configuration Debug` always builds the right flavour. Product names differ (`LocalPocketMac.app`, `LocalPocketMacAppStore.app`) so both fit in one derived-data folder; both show as "LocalPocket".
- `Info.plist`: `LSUIElement` NO, `NSLocalNetworkUsageDescription`, `NSBonjourServices = _localpocket._tcp`, en/zh-Hans/zh-Hant. Asset catalog with violet AccentColor and a generated app icon.

**App structure** (`LocalPocketMac/`)
- `App/CoreProvider.swift`: `CoreProvider.makeCore()` is the one line to swap to `RustCore`; `BuildFlavor`; `AppRuntime` (test/snapshot detection); `CoreSettings` alias (SwiftUI's `Settings` clashes with the core's).
- `App/AppEnvironment.swift`: owns the core, view models and services; one `core.events()` loop routes events to the models (re-query, no library copy). Starts clipboard monitor, `NWPathMonitor`, quick panel and hotkey (not under XCTest).
- `App/LocalPocketMacApp.swift`: `Window` main scene, `Settings` scene, `MenuBarExtra`, commands (New ⌘N, Save files ⌘O, Save clipboard ⇧⌘S, New collection ⇧⌘N, Go ⌘1–4, Quick Panel), Debug menu (`#if DEBUG`): Simulate iPhone, iPhone: Add a Note, iPhone: Leave/Rejoin Wi-Fi. Closing the window keeps the app running; Dock click reopens it.
- `App/QuickPanelController.swift`: pre-created non-activating floating `NSPanel` near the mouse, joins all spaces and full-screen apps; ↑/↓/Enter/Esc (and ⌃N/⌃P) through a local key monitor; Enter copies and closes; closes on resign-key.
- `Models/`: `LibraryModel` (sidebar, paging 200/page, search debounce, kind chips, multi-select, detail, arrivals, transfers, all favorite/collection/trash actions, drop/picker import with "Already saved in X"), `HistoryModel` (star, pin, remove, clear-keeps-pinned, App Store file-pick star), `DevicesModel` + `PasswordStrength`, `SettingsModel`, `SyncStatusModel` (pill, menu title, save/delete wording), `QuickPanelModel` (pure key handling), `ToastCenter` (one toast, Undo), `DebugSimulator`, `Fmt`.
- `Services/`: `ClipboardReader` (pure: priority file URLs → image → URL → string, link/code heuristic, concealed/transient/auto-generated/own-write markers, bookmark vs name-only clips), `ClipboardMonitor` (500 ms `changeCount` poll, excluded apps, History on/off, pasteboard-privacy handling), `PasteboardWriter` (text/link/file URL + image data, marks own writes), `HotKey` (Carbon `RegisterEventHotKey`, configurable, persisted), `NetworkMonitor` (Wi-Fi/Ethernet → `setNetworkAllowed`) and `DiscoveryService` (**INTEGRATION HOOK** for Bonjour, clearly marked), `FileServices` (drag-out hard-link named with the original file name, `NSSharingServicePicker`, `SMAppService` login item, QuickLook thumbnails).
- `Views/`: sidebar, favorites list + rows, detail panel (text/code with edit, link, image, video via AVKit `VideoPlayer`, files via `QLPreviewView`, conflict card "Keep this one" ×2 + keep both, transfer progress, collection picker, tags, notes, "Where it lives"), bulk panel (copy/share/move/delete), new favorite sheet, collection editor, History, Recently deleted, Devices (create group with strength meter + show/hide + suggestion, members, remove confirmation from the prototype, password show/change, nudge banner, add-a-device steps with manual address, version-mismatch banner, removed state), Settings (History on/off, retention, cache, skip passwords, excluded apps, clipboard access status, hotkey recorder, start at login, pause sync, storage bars, Clean up now), menu bar content, quick panel, shared components (pill buttons, chips, cards, toast, star burst, pocket brand mark, flow layout).
- Pasteboard privacy (macOS 15.4+): the monitor never reads until the user taps **Turn on** on the History explanation card (unless macOS already reports "Always allow"), so the system prompt only appears right after the user asked for it; `alwaysDeny` shows a "blocked" card with a link to Privacy settings. Settings shows the current macOS state.
- Localization: `Resources/Localizable.xcstrings`, 362 keys, English complete, zh-Hans hand-translated, zh-Hant derived (ICU Hans→Hant plus Taiwan vocabulary fixes; worth a native review). Only debug-menu strings are untranslated.
- `App/SnapshotRunner.swift` (DEBUG only): `LocalPocketMac -LPSnapshotDir <dir>` turns on the simulated iPhone, renders every screen in light and dark plus the quick panel to PNGs, then quits. Used because `screencapture` is not permitted here.

## 2. Build and test

```sh
cd apple/Mac
xcodegen generate
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct   -configuration Debug -derivedDataPath build build
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-AppStore -configuration Debug -derivedDataPath build build
xcodebuild test -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct -configuration Debug -derivedDataPath build
open build/Build/Products/Debug/LocalPocketMac.app            # Debug ▸ Simulate iPhone to exercise sync UI
osascript -e 'quit app id "com.localpocket.mac"'
```

Results: both schemes build with 0 errors and 0 warnings in app sources; **34 tests, 0 failures** (clipboard type selection and markers, own-write marking, file copy, App Store vs Direct clips (TC44), filters/collections/Unsorted/search/paging, create/delete+Undo/purge/move/tags/pin, collection delete to Unsorted, "Already saved in" hint and no re-import of drag files, History star/missing source (TC05)/clear keeps pinned/App Store file pick, quick-panel keys and search, status wording, password strength, remove → password nudge → change, drag-out naming (TC23), hotkey display). Both apps launch and quit cleanly. Screenshots: `apple/Mac/screenshots/` (favorites with conflict, History dark, Devices, quick panel).

## 3. Deviations

- **Two targets instead of two configurations** for the flavours, so the brief's `-scheme … -configuration Debug` command picks the flavour by scheme alone.
- **App Store Debug omits the App Group entitlement** (`AppStore-Local.entitlements`): ad-hoc signing cannot carry an App Group (Xcode demands a provisioning profile). Release uses `AppStore.entitlements` with `group.com.localpocket.shared` and needs the team's profile (architecture Q2).
- Settings are both a sidebar screen and the standard ⌘, window (same view).
- The macOS 26 sidebar is a glass panel drawn through portal layers that offscreen rendering cannot capture; the snapshot runner renders the same `SidebarView` offscreen and composites it into the sidebar slot. The live app is unaffected.
- History "Copy something" demo button dropped (real monitor), per the brief.

## 4. Contract requests (LocalPocketKit / LocalPocketUI — not edited)

1. `FavoriteQuery`: a way to ask for **Unsorted** (e.g. `enum CollectionFilter { case all, unsorted, collection(String) }`). Now: fetch up to 100,000 and filter in the app (`LibraryModel.visible`).
2. `func favoriteCount(_ query: FavoriteQuery) async throws -> Int` (or counts on `collections()` incl. All/Unsorted). Now: sidebar counts come from a 100,000-row scan — will not scale to TC35.
3. `HistoryClip.nameOnly: Bool` (App Store name-only file clips). Now: heuristic on kind/`storedAs` (`HistoryModel.needsFilePick`).
4. `func clipContent(id:) -> NewClip.Content?` (or file URL/bookmark on `HistoryClip`) so History can re-copy files and images, not only text.
5. Localization in `LocalPocketUI`: `DeliveryBadge` texts, `FavoriteKind.label`, `KindTile` accessibility label are English literals (`Text(String)`), so they are not localized. Suggest `LocalizedStringResource`/`String(localized:bundle: .module)` with a package catalog.
6. Core-provided display strings (`HistoryClip.storedAs`, `DeviceInfo.status`, `DeviceDelivery.status`, `FavoriteSummary.subtitle`) are English; architecture §11.3 says the core returns codes. Suggest enums/codes + values so apps localize.
7. `MockCore`: no unlink API (the simulator relies on the weak `peer`), and conflict `keepBoth` writes `"(… version)"` titles in English. Minor.

## 5. Known gaps / TODOs

- Bonjour advertise/browse not implemented: `DiscoveryService` (`TODO(mac-app)`) documents the integration steps; Info.plist keys are in place.
- Duplicate suggestions review screen (SYNC-08) not built; `duplicateSuggestions()` returns [] in the mock.
- Drag-out: single-item drags only (SwiftUI `onDrag`); multi-file drag is not done (bulk Share/Copy work). Not verified against real WeChat/Slack/Mail (TC23 needs a manual run).
- History re-copy of files/images and per-file status for multi-file copies wait on contract request 4.
- The clipboard monitor was verified only through unit tests on private pasteboards and code paths; live capture and the macOS privacy prompt were not exercised (no "Turn on" click, to avoid prompting on this machine). App exclusions, hotkey conflicts and Start at login were not exercised live.
- Quick panel "first page cached" is the model's last results; the ≤ 300 ms target was not measured.
- Thumbnails come from QuickLook on demand; the mock's sample "files" are text, so image/video previews show the coloured media card.
- Arrival highlight uses a scale + sun glow on the row, not the prototype's exact keyframes; star burst is a spring.
- zh-Hant wording is machine-derived from zh-Hans; needs a native-speaker pass.
