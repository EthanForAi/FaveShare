# Windows app (`:windows`) — progress log

Step 4b of [android-windows.md](android-windows.md). Branch `aw-windows` (worktree `.claude/worktrees/aw-windows`), from `android-windows` ddb2e17. Design: [../architecture-android-windows.md](../architecture-android-windows.md) D8–D12, §4–§7. A replacement agent continues from the last "Status" below and the commits.

## Commands

```
source scripts/env.sh && source scripts/env-kotlin.sh
scripts/build-core-kotlin.sh debug --targets "aarch64-apple-darwin x86_64-pc-windows-gnu"
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
cd kotlin && ./gradlew :windows:compileKotlin          # (macOS has no `timeout`; run long builds in the background)
./gradlew :windows:test                                  # unit + Compose UI + real-core integration tests
./gradlew :windows:snapshots                             # renders screens into kotlin/windows/screenshots/
./gradlew :windows:run -Dlp.dataDir=/tmp/x               # dev run on the Mac (never the real data folder)
```

## Layout of `kotlin/windows/src/main/kotlin/com/localpocket/windows`

- `Main.kt` — single instance + hand-off, WinText, core start (DPAPI secrets on Windows), tray menu (Mac menu-bar menu), main window (close = hide to tray), Settings window, quick panel window (undecorated, always on top, near the cursor, hides on focus loss), drop target, Ctrl shortcuts.
- `AppEnv.kt` — the Windows AppEnvironment: models, `Services` (platform or fakes), core event handling, start/stop.
- `WinText.kt` — strings: Mac wording + Windows adaptations (⌘ → Ctrl+, "Mac" → PC per language for `pcKeys`) + Windows-only catalog `resources/strings/Windows.xcstrings`.
- `model/` — ports of the Mac models: LibraryModel, HistoryModel, DevicesModel (+ PasswordStrength, LocalAddress), SettingsModel + QuickPanelModel, SyncStatusModel, Toasts, Fmt.
- `platform/` — services behind interfaces: Secrets (DPAPI), HotKey (RegisterHotKey thread), StartAtLogin (HKCU Run) + AppPrefs, SingleInstance, ClipboardRules (format/concealed decisions, CF_HDROP, DIB↔PNG), Clipboard (Windows JNA / AWT / memory), Discovery (DiscoveryTxt, SyncCoordinator port, network watcher, JmDNS), WinDnsSd (DnsServiceRegister/Browse/Resolve), Thumbnails (ImageIO, Shell IShellItemImageFactory, core thumbnail jobs), Files (desktop actions, Save as, Send to shortcut).
- `ui/` — Components, Overlays (in-window sheets/dialogs, context menus, menus, switch), MainWindow (sidebar, toolbar band, dialogs), FavoritesScreen (+ Trash, New favorite), DetailPanel, HistoryScreen, DevicesScreen (+ welcome, join/create, invites, QR), SettingsScreen, QuickPanel.

## Status

### 2026-11-28 — built, tested, screenshots, packaging config, CI workflow
- `:windows:test`: 106 tests, all pass on the Mac (PlatformTest 27, ClipboardTest 23, LogicTest 22, ScreensUiTest 31 Compose UI, RealCoreIntegrationTest 3 incl. the lp-cli cross-device run: notes + files both ways, conflict, delete/restore, Only me vs Team with a second person, clipboard to own devices only).
- Screenshots: `./gradlew :windows:snapshots` → `kotlin/windows/screenshots/` (favorites/history/devices/welcome/trash/settings/quick panel); compared with `apple/Mac/screenshots/`, fixed: Devices/Settings max width, sidebar footnote wrapping, switch size.
- Packaging: MSI/EXE config with `packaging/FaveShare.ico` (`:windows:appIcon`); `packageMsi` only on Windows (Android Studio JBR has no jpackage on this Mac). `.github/workflows/windows.yml`: MSVC core build + `cargo test`, bindings, lp-cli, `:core:jvmTest :windows:test`, MSI artifact (runs once pushed).
- Shared modules: NOT changed (`:core`, `:shared`, settings, libs.versions.toml untouched). The Android agent changed Mapping.kt/RustFaveCore.kt (FFI on Dispatchers.IO) on aw-android; `:windows` only uses the public API plus `RustFaveCore.node.thumbnailJobs/setThumbnail` (called from Dispatchers.IO), so the merge should be clean.
- Only compile-checked (needs Windows): DPAPI, RegisterHotKey thread, HKCU Run, JNA clipboard, DNS-SD, Shell thumbnails, Send-to shortcut, MSI.
- Parity gaps: Apple Notes/Reminders import (Apple-only); system share sheet (Save as… / copy / drag out instead; DataTransferManager needs WinRT); Quick Look → "Open" in the default app; video plays in the default app; no paywall (D12); dates use Windows-only short relative strings.

### 2026-11-28 — app code written, compiles on the Mac
- Everything above compiles (`:windows:compileKotlin`). No shared-module (`:core`, `:shared`) changes so far: thumbnail jobs use the public `RustFaveCore.node` directly.
- Next: tests (unit, Compose UI, real-core integration, lp-cli cross-device), Windows-only strings + translations, screenshots, packaging (icon, MSI), `.github/workflows/windows.yml`.
