# Android app — progress log

Branch `aw-android` (worktree `.claude/worktrees/aw-android`), from `android-windows` ddb2e17. Design: [../architecture-android-windows.md](../architecture-android-windows.md); foundation hand-off: [android-windows.md](android-windows.md). A replacement agent continues from the last commit and this file.

## Layout (`kotlin/android/src/main/kotlin/com/localpocket/android/`)

| File | What |
|---|---|
| `FaveApp.kt` | Application: owns the core (`AppHolder`: RustFaveCore, SyncCoordinator, AppModel, ThumbnailService, PlayBilling, ClipboardAccess); process lifecycle → foreground/background; `LaunchOptions` for tests |
| `MainActivity.kt` | edge-to-edge window, `AndroidPlatform` (pickers, share, clipboard, Play, language), `faveshare://join` links, `Inbox` (stream copies into cache) |
| `ShareActivity.kt` | ACTION_SEND / SEND_MULTIPLE card (port of the iOS share extension); `SharedItem`, `ShareSaver` |
| `model/AppModel.kt` | port of iPhone `AppModel` (toasts, transfers, invites, onboarding entry, download / keep offline, delete + undo, saved message…) |
| `model/Helpers.kt` | `TextClassifier`, `PasswordStrength`, `Fmt`, `DeviceNames` |
| `platform/` | `KeystoreSecretStore` (+`SecretCipher`), `NsdAdvertiser`/`NsdBrowser`, `DiscoveryTxt`, `AndroidNetworkMonitor`/`NetworkRule`, `SyncCoordinator` (port of SyncCoordinator.swift, `SyncControl`), `Background` (WorkManager expedited finish + 15-min periodic), `Thumbnails`/`ThumbnailService` (core thumbnail jobs → JPEG ≤ 512 px), `ClipThumbs` (≤ 24 KB), `Clipboard` (`PastedContent`, sensitive flag), `Files` (`ShareOut` FileProvider named copies via `export_file_name` + `link_or_copy_file`), `PlayBilling`, `QrCodes` (ZXing), `LanguagePrefs` |
| `ui/` | Compose screens: Root (tabs Favorites · History · Devices · Settings, toast, invite sheets), Favorites, Detail, Add, History, Devices, Onboarding, Settings (+ Trash, Language, Paywall), Scanner (CameraX + ZXing), Components |
| `l10n/` | `Tr` (installs Android overrides over the exported Apple strings), generated `AndroidStrings.kt` |

Strings: screens use the iPhone English keys through `t()` / `tf()` (CoreText). Android wording ("this phone", Google Play) and Android-only strings live in `kotlin/android/l10n/Android.xcstrings` (21 languages; source `android-en.tsv`), exported by `scripts/l10n_export_android.py [--check]`.

Build flag: `BuildConfig.LP_UNLOCKED` — debug `true`, release `false`; override with `-PlpUnlocked=true|false`.

Shared-module changes: none so far.

## Log

### 1. App code (commit 956e0e5)
All screens and services written; `:android:compileDebugKotlin` passes. Not yet run on the emulator; no tests yet.

### 2. Tests and fixes (2026-11-28)
Commands (`source scripts/env.sh scripts/env-kotlin.sh`, `JAVA_HOME` = Android Studio JBR, emulator `wavumi35` booted):
```
cd kotlin && ./gradlew :android:testDebugUnitTest                 # JVM: 28 tests
./gradlew :android:connectedDebugAndroidTest                       # emulator: Compose UI 15 (FakeCore) + real core 4 + screenshot 1 (cross-device tests skip without the peer)
scripts/android-cross-device.sh                                    # emulator ↔ Mac (:androidpeer, real cores, adb reverse/forward): 2 tests
```
Results: all pass — JVM 28/28; Compose UI 15/15; real-core device tests 4/4 (Keystore round trip, restart keeps identity/group/password, create/import/search/duplicate/thumbnail, share-in text + file through ShareActivity); cross-device 2/2 (my device: password + Add-my-device code, notes both ways, file both ways incl. 25 MB on-demand download, delete/restore both ways; teammate: Team note arrives, Only me never does, teammate's Team note reaches the Mac); `:core`/`:shared` jvmTest still pass (60).

Bugs found and fixed:
- **Core wrapper (shared `:core`, `Mapping.kt` + `RustFaveCore.kt`)**: a coroutine resumed inline on the UniFFI future callback thread (Rust thread attached by JNA) made its next FFI call from inside that callback → ART abort "attempting to detach while still running code". Every FFI call now runs in `withContext(Dispatchers.IO)` (`ffi {}` / new `io {}`), so resumes are always dispatched. Windows agent: same file, behaviour-only change, no API change.
- Strings: "Try again in"/"Valid for" used the wrong key shape (now `%lld:%@` like iPhone); "Paste" added to the Android catalog (iPhone's PasteButton is system-localized).
- Tests' own wrong expectations fixed (automatic downloads finish quietly, as on iPhone).

Shared-module changes: `kotlin/core/src/jnaShared/.../Mapping.kt` (`ffi` on IO, new `io`), `RustFaveCore.kt` (direct node calls wrapped in `io {}`), `kotlin/settings.gradle.kts` (+ `include(":androidpeer")`), `gradle/libs.versions.toml` (additive Android entries). New module `kotlin/androidpeer` (Mac test peer).

Screenshots: `kotlin/android/screenshots/` (ScreenshotTest, sample library). Compared with `apple/iOS/screenshots/`: same structure, tokens and words; Android conventions kept (Material bottom bar, top app bar with back arrow on detail, bottom sheets, system back).

### Parity gaps (platform)
- No Reminders / Apple Notes import (Apple-only).
- Clipboard History: read on open + Paste button (Android 10+ blocks background reads); Android may show its own "pasted from" toast.
- Sync while closed is best effort (expedited job to finish, 15-min periodic on unmetered Wi-Fi).
- Purchases don't carry over between App Store and Play.
- QR scanning: CameraX + ZXing; also "Paste the code" for a copied invite link.

### Left / not verified
- Play Billing against a real Play Console product (needs the app uploaded; no test product here).
- Real NSD discovery between two physical devices (emulator NAT blocks multicast; covered by static peers in tests).
- Translations of new Android strings were machine-written by an agent; a native review is advisable.
- Release signing/minify config; Play listing.
