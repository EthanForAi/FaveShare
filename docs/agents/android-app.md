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
