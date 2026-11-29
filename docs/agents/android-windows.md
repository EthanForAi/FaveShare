# Android and Windows — progress log

Design: [../architecture-android-windows.md](../architecture-android-windows.md). Branch `android-windows` (worktree `.claude/worktrees/android-windows`), started from `main` 465a516 on 2026-11-28.

Every agent appends to this file when it finishes a step: what was done, what was verified (commands and results), what is left. Anyone resuming (for example after a usage-limit pause) starts here and does not redo steps marked done.

## Plan

| # | Step | Branch / worktree | Status |
|---|---|---|---|
| 1 | Design (architecture-android-windows.md) | android-windows | done 2026-11-28 |
| 2 | Foundation: core portability, cdylib, build-core-kotlin.sh, Gradle project, :core bindings + wrapper, :shared models/state/theme/strings | android-windows | done 2026-11-28 |
| 3 | Cross-platform test plan (test-plan-cross-platform.md, 273 cases) + 13 core cross-platform tests | aw-tests | done 2026-11-28 (47d8437, not merged yet) |
| 4a | Android app (:android) | aw-android | done 2026-11-28 (c4c41f2, not merged; log android-app.md; JVM 28, UI 15, device 4, emulator↔Mac 2 pass) |
| 4b | Windows app (:windows) | aw-windows | done 2026-11-28 (29b933b; 106 tests pass on the Mac JVM; Windows-only services compile-checked only) |
| 4c | Apple apps show Android/Windows devices | aw-apple | done 2026-11-28 (6d386a6, not merged yet; user approved the 3 wording changes) |
| 5 | Automated cross-platform tests (emulator ↔ Mac ↔ desktop ↔ simulator) | aw-xp | done 2026-11-28 (c5f8102, merged as 76e7afe): 163 of 273 automated, 155 pass, 0 fail, 8 not run; 110 manual/not automatable (log: cross-platform-qa.md) |
| 6 | Full test run, bug fixes, regression | aw-fix | done 2026-11-28 (2c6db92, merged as 0e592c4; all runnable suites green; Mac UI tests and Windows CI not run here; log: regression-fix.md) |
| 6b | Port the 2026-11-28 join/removal decisions to Android + Windows | aw-join | done 2026-11-28 (merged as 33b82c9 with main b53347f): every suite green incl. iPhone UI 32/32 on a fresh simulator (paywall test now waits for the sheet; StoreKit loads slowly on a new simulator); four-app run 144 pass / 0 fail / 6 not run; Mac UI tests run by the other session; log join-port.md |
| 7 | Release, only after steps 5 and 6 are fully green and merged: App Store (iPhone + Mac, new version, build 12+) and Google Play (Android: release signing, Play Billing product, store listing) submitted for review and release | release branch from android-windows | waiting on 5 and 6; Google Play: user is creating an organization developer account (OPENIM CORPORATION LIMITED), chosen 2026-11-28 |
| 8 | Website: update faveshare.wiseengage.ai for everything shipped (Android, Windows, all features), then redeploy (see website-deployment notes: rsync with --exclude /downloads/) | website | after 7 |

## Log

### Step 2 — Foundation (done 2026-11-28)

Commits on `android-windows`: 7b1f2df (core portability, cdylib, build script), b033c80 (`:core`), 58425f7 (`:shared`, skeleton apps, strings, catalog).

**What exists**
- Core (§3): `lp-ffi` is also a `cdylib`; `lp-store/src/portable.rs` (`export_file_name`: NFC, `<>:"/\|?*` and control chars → `-`, reserved device names prefixed `_`, trailing dots/spaces, ≤ 255 UTF-8 bytes and UTF-16 units keeping the extension; `link_or_copy`: hard link, copy fallback via temp + rename; `rename_with_retry`: retries Windows codes 5/32/33 for ~1 s, used for asset renames); Windows free space (`GetDiskFreeSpaceExW`) and disk-full codes 39/112 in `util.rs`; no keepalive retry count on Windows (`lp-net`); `failure_injection.rs` is `cfg(unix)`. **Additive FFI** (recorded in the design §3): `export_file_name(name, fallback)`, `link_or_copy_file(src, dst) -> bool`. No wire/schema/existing-signature change.
- `scripts/build-core-kotlin.sh [debug|release] [--if-needed] [--targets "..."]` + `scripts/env-kotlin.sh` (NDK r28 API 26 and mingw-w64 linkers/CCs). Outputs (gitignored): `kotlin/core/build/generated/uniffi/.../lp_ffi.kt`, `kotlin/core/build/generated/jna/{darwin-aarch64,win32-x86-64}/`, `kotlin/android/src/main/jniLibs/{arm64-v8a,x86_64}/`. `uniffi.toml` has `[bindings.kotlin]` (package `com.localpocket.core.ffi`, cdylib `lp_ffi`); Swift settings untouched (iOS lib build checked).
- Gradle `kotlin/` (wrapper 9.8.1, Kotlin 2.4.10, AGP 9.4.1, Compose Multiplatform **1.10.0** — 1.12 needs compileSdk 37; compileSdk 36, min 26, JDK 21; `gradle/libs.versions.toml`). Gradle runs the build script itself (`--if-needed`; host lib for `:core`, Android ABIs for `:android`).
  - `:core` (KMP jvm + android). commonMain: `Models.kt` (Models.swift; times are epoch ms, paths are strings), `FaveCore` (LocalPocketCore.swift; suspend + `Flow<CoreEvent>`), `CoreText` (Apple wording, pluggable `translator`, Apple `%@/%lld` formatter), `SecretStore`. `src/jnaShared` (compiled into jvm and android): `RustFaveCore.start(dataDir, name, kind, secrets, profile?, Options(networkAllowed, listenPort, testMode, modelName))`, `Mapping.kt` (Mapping.swift incl. errors → `CoreError`), `NamedFiles` (`named/<id>/<name>` via the new FFI), `MemorySecretStore`, `FileSecretStore` (dev only).
  - `:shared` (KMP jvm + android, Compose). `src/jvmShared`: `FakeCore` (MockCore.swift rules; `FakeCore.link(a,b)` syncs deterministically, queues while offline/paused), state holders `FavoritesState`, `CollectionsState`, `FavoriteDetailState`, `TrashState`, `HistoryState`, `DevicesState`, `SyncState`, `SettingsState`, `OnboardingState`, `SubscriptionState` (+ `Billing` interface), `FaveAppState` (all of them for one core). commonMain: `FaveTheme`/`Fave.colors`/`FaveSpace`/`FaveShape`/`FaveType`, `KindTile`, `DeliveryBadge`, `StatusPill`, `Strings` (`keyFor`, `installCoreTranslations(mac)`), generated `StringKeys` and `composeResources/values*/strings.xml` (1,035 strings, 21 languages; `Res` package `com.localpocket.shared.res`).
  - `:android` (`com.localpocket.android`, ABIs arm64-v8a + x86_64) and `:windows` (Compose Desktop, MSI config; data dir `-Dlp.dataDir`, else `%LOCALAPPDATA%\LocalPocket` on Windows, else `$TMPDIR/LocalPocket-desktop-dev` — never the Mac app's folder): start the real core and show the favorites count. Verified on the `wavumi35` emulator: core starts in `no_backup/LocalPocket`, screen shows "0 favorites · core 0.1.0".
- `scripts/l10n_export_kotlin.py [--check]`: key = English source in snake_case (placeholders → `x`); > 40 chars, leading digit or slug collision → cut + `_` + 6 hex of SHA-1; Mac wording that differs from iPhone → `<key>_mac` (Windows). Placeholders → `%1$s`/`%1$d`, `%%` → `%`, plurals → `<plurals>`; zh-Hans → `values-zh-rCN` + `values-zh`, zh-Hant → `values-zh-rTW` + `values-zh-rHK`.
- `scripts/test_catalog.py` reads Kotlin tests (`@Test` + `// Case:`/`// Expected:`) under `kotlin/**/src/*Test*/` as new areas 17–20 after the existing ones (existing sections unchanged), and Gradle JUnit XML via `--results`.

**Commands**
```
source scripts/env.sh && source scripts/env-kotlin.sh
(cd core && cargo test --workspace)
(cd core && cargo check -p lp-ffi --target x86_64-pc-windows-gnu)   # also aarch64-linux-android, x86_64-linux-android
scripts/build-core-kotlin.sh debug                                    # all four targets + bindings
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
(cd kotlin && ./gradlew :core:check :shared:check :android:assembleDebug :windows:jar)
(cd kotlin && ./gradlew :windows:run)                                 # desktop skeleton on the Mac
scripts/l10n_export_kotlin.py --check
python3 scripts/test_catalog.py --results kotlin/*/build/test-results/*/*.xml
```

**Results**: Rust: 15 new `portable` tests + 1 Windows-code test + 2 FFI tests pass; `cargo check` (lp-ffi, lp-store with tests) passes for the Windows and both Android targets; iOS lib build passes. Workspace `cargo test`: 1,892 passed, 4 ignored, 10 failed — all failures in timing-sensitive lp-node multi-device tests (`four_devices_*`, which are **untracked files another session put in this worktree**, and `leaving`), each passing when its binary runs alone (`leaving` passed 1 of 2 runs alone); not caused by these changes (on macOS the changes are no-ops apart from the rename retry on EINTR). Kotlin: `:core` 20 tests (8 model/text + 12 real-core incl. two cores joining with the password over loopback and syncing both ways, and a new person + Team collection), `:shared` 40 tests; all pass; `:android:assembleDebug` and `:windows:jar` build.

**Known gaps / for the platform agents**
- Platform services not done (by design): Keystore / DPAPI secret stores, NSD / DNS-SD, network monitors, thumbnails (`RustFaveCore.importFile` does not schedule one; Apple's ThumbnailService equivalent is needed), clipboard, share in/out, tray, quick panel, Play Billing (`SubscriptionState.Billing`). See TODOs in `MainActivity.kt` and `windows/.../Main.kt`.
- Android skeleton draws under the status bar (no insets handling yet) and owns the core in the activity; move it to an Application-scoped holder.
- Windows DLL is cross-built but never run on Windows here; the Windows `free_space`/rename code is only compile-checked (needs the planned windows-latest CI).
- Kotlin-only strings: none yet; add a Kotlin-side catalog in the xcstrings format if needed (§5.3).
- The real core sorts tags and reports 0-count collections in `counts().byCollection`; `FakeCore` follows that (MockCore.swift keeps tag order — a Swift mock divergence, not changed here).

**API to build on**: `RustFaveCore.start(...)` → `FaveCore`; `FaveAppState(core, scope, SubscriptionState(alwaysUnlocked, forced, billing))` gives every state holder (StateFlows: `ui`, `error`, notices, `paywallRequested`); `SyncState.networkChanged/foregroundChanged/peersChanged` and `core.discoveryInfo()` are the hooks for discovery and network monitors; `Strings.installCoreTranslations(mac = isWindows)` at start; screens use `stringResource(Res.string.<key>)` with keys from `StringKeys.byEnglish`; `FaveTheme { … Fave.colors … }`; `FakeCore` for previews and UI tests.

### 2026-11-28 — coordinator notes
- Full `cargo test --workspace` on android-windows after the foundation: 1,789 pass, 0 fail, 3 ignored (the foundation agent's 10 failures came from another session's stray untracked test files, since removed).
- Android open items for the test/fix pass: status-bar icons are light on the light background in screenshots (edge-to-edge without light/dark system-bar appearance — check `1-favorites.png`); Play Billing untested against a Play Console product; NSD between two physical phones untested; release signing/minify.
- 2026-11-28 08:30: aw-tests, aw-apple, aw-android, aw-windows merged into android-windows (8b3d648, no conflicts). Steps 5 and 6 started from it.

### 2026-11-28 ~10:00 — before release (coordinator)
- Blocker: the Android and Windows apps still offer password join, Change password and QR joining, which the user removed on 2026-11-28 (join-and-removal decisions: only invitations, Add my device and Ask to join; teammates removable only as a whole person). The Apple side of that change is uncommitted in worktree four-device-tests (another session, stopped ~09:53). android-windows also lacks main's bf7f94f and 0e09ac3.
- Open observation from aw-xp: a removed teammate is not told (`lp-node/src/shared.rs::on_removed_from_shared`); check against the other session's removal work.

### 2026-11-28 ~12:40 — release started (coordinator)
- App Store: 1.1.0 (11) is still Waiting for Review on iOS and macOS. Plan: replace it with 1.1.0 build 12 from branch release-1.1 (worktree aw-join, from android-windows 9940304): withdraw, pick build 12, re-add FaveShare Monthly + group to the iOS draft, rewrite review notes (no password/QR; invitations, Add my device, Ask to join; Android/Windows devices), resubmit.
- Release-build agent: Apple build 12 upload (iOS + Mac App Store), Developer ID DMG, Android upload key (~/.faveshare-keys, password in Keychain "faveshare-android-upload"), signed AAB versionCode 12, Play listing text + images in release/google-play/. Log: docs/agents/release-1.1.md.
- Play Console: app FaveShare created (Lynavo account, app ID 4974558773557480183). Coordinator fills listing/app content, uploads the AAB, creates the subscription, submits.
- Windows MSI only builds on GitHub's windows-latest runner: needs a push (asked the user).

### 2026-11-28 ~14:45 — release submitted (coordinator)
- App Store: iOS + macOS 1.1.0 (12) Waiting for Review (iOS auto-release, Mac manual release).
- Google Play: FaveShare (Lynavo account) production 14 (1.1.0) in review; en-US listing only so far; subscription com.localpocket.faveshare.monthly ($0.99, free first month) active; reviewer code until 2027-01-31; all countries except France; managed publishing off.
- Website live with four platforms (Android/Windows "Coming soon"); privacy covers all apps. Windows installers being built on GitHub by session "Comprehensive multi-device test suite" (run 46113623460).
- Release work lives on branch release-1.1 (worktree aw-join): build 12/13/14 changes, reviewer code, Play listing kit. Not merged into android-windows yet.

### 2026-11-29 — Android parity: sync pill wording, share-in links (parity worktree, release-1.1.1)
- Sync pill: when every other device is away, Favorites now shows the iPhone's `PeerWording.awayLabel` wording instead of always "Mac away": no other device or all Macs → "Mac away"; all others one kind → "<kind> away" ("Android phone away", "PC away", "iPhone away"…); mixed kinds → "Devices away". Pure port in `kotlin/shared/.../state/PeerWording.kt` (also `displayName(DeviceKind)`), used in `ui/Favorites.kt` `SyncPill` with `groupState.members`. Existing keys only.
- Share-in: the iPhone extension keeps the URL attachment (drops the page text, titles the link with the share's text); Android apps send "Title https://…" in one EXTRA_TEXT, so `TextClassifier.shared(text, subject)` now turns text with exactly one http(s) URL and a one-line rest into a Link (body = URL, title = EXTRA_SUBJECT, else the rest without separators). Two or more URLs, a multi-line message around the URL, or code stay Text/Code (nothing dropped). `SharedItem.fromText` uses it. In-app Add/Paste unchanged: both platforms take only a bare link there.
- Tests: shared `PeerWordingTest` (10), android `ShareTextTest` (9, incl. ShareSaver + FakeCore end to end), Robolectric `SyncPillTest` (4: Android/PC/Mac away, Synced). `:shared:check :android:testDebugUnitTest` green (shared jvmTest 83, android unit 63), `l10n_export_kotlin.py --check` clean.

### 2026-11-29 — Windows parity with the Mac: shortcuts, Save Clipboard, detail drag, taskbar flash (parity worktree, release-1.1.1)
- Shortcuts (`Main.kt` `shortcuts`): Ctrl+1…4 now match the Mac's Go menu: All Favorites, History, Recently deleted (Ctrl+3, was Devices), Devices (Ctrl+4, new). Ctrl+Shift+N switches to All before the collection editor, like ⇧⌘N. No UI shows these key texts, so nothing else changed.
- Ctrl+Shift+S = the Mac's ⇧⌘S "Save Clipboard to Favorites" from any screen (`LibraryModel.saveClipboard`: same paid gate, "The clipboard is empty." toast; text/links switch to All, pictures/files save where you are, as on the Mac). Ctrl+V on the Favorites list is unchanged.
- Detail preview drags out (the Mac's `.onDrag`): `favoriteDragTransferable` (shared with the list row) + `detailDragTransferable` in `DetailPanel.kt`; file kinds only, and only when the file is on this PC. Text/code/link previews are not drag sources so their text stays selectable (the Mac also drags text from the preview — not ported).
- Invitation / join request: `AppEnv.handle` calls `services.attention.request()` once per `InviteReceived` / `JoinRequestReceived`. New `platform/Attention.kt`: `TaskbarFlash` flashes the main window's taskbar button with JNA `User32.FlashWindowEx(FLASHW_ALL | FLASHW_TIMERNOFG)` 400 ms later if the window still lacks focus; no-op off Windows and in tests/dev (`NoAttention`). jna-platform was already a dependency.
- Tests: `MacParityTest` (11): Go shortcuts from all 7 screens, Ctrl+N/Ctrl+Shift+N, Ctrl+Shift+S text/link/picture/file from All/History/Devices/Recently deleted, empty and blank clipboard, Ctrl+V History-only, detail drag only when downloaded, attention once per invitation and per join request, TaskbarFlash platform/focus rules. `:windows:test` 132 pass (was 121).

### 2026-11-29 — Phone wording: kind-aware delete, share card, device's address (iPhone + Android, 21 languages)
- Android delete sheet now names the other devices like the iPhone: `PeerWording.deleteMessage(members)` (shared jvmShared, port of Components.swift) via `DeleteConfirmSheet(title, members, …)` (Detail + Favorites pass `groupState.members`). Android overrides (Android.xcstrings + android-en.tsv): "It leaves this phone and your Mac. …" (over the iPhone's "…your iPhone and your Mac…") and new "It leaves this phone and your %@. …"; mixed stays "It leaves all your devices. …".
- Share card (iPhone Share Extension + Android ShareActivity): "It syncs to your other devices the next time FaveShare is open on Wi-Fi." Old key removed from the Share Extension catalog and from Android.xcstrings (Android-only key; the Kotlin exporter does not read the Share Extension catalog).
- Devices link "Not connecting? Enter the device's address" and the ManualAddressSheet title "Enter the device's address" (iPhone: the sheet lives in OnboardingFlow.swift but is only opened from Devices; Android Devices.kt). Old iPhone keys removed; Mac/Windows untouched. The sheet's subtitle still says "On your Mac, open FaveShare > Devices." (not changed).
- Tests: shared `PeerWordingTest` +2 (deleteMessage every branch, zh-Hans) → shared 85; android `PeerTextTest` (5, Robolectric: PC-only / Mac-only / no-peer delete sheet, address link + sheet, en + zh-Hans overrides) → android 68; windows 132.
