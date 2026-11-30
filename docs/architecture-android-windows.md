# FaveShare — Technical Architecture: Android and Windows

Version 0.1 · 28 November 2026 · Extends [architecture.md](architecture.md) (macOS + iPhone). Everything in that document still holds unless this one says otherwise. Progress log: [agents/android-windows.md](agents/android-windows.md).

The reference for behaviour, wording and look is the shipped iPhone app (for Android) and Mac app (for Windows), on branch `main`. A user who knows FaveShare on an iPhone should find the same screens, words and flows on an Android phone; the same holds for Mac → Windows. Differences are allowed only where the platform forces them (§6).

---

## 1. Decisions

### D8. One Kotlin code base for Android and Windows (Compose Multiplatform)

- **Chosen:** Kotlin with Compose Multiplatform. Android is a normal Jetpack Compose app; Windows is a Compose for Desktop app on the JVM. They share a Kotlin module the way the Mac and iPhone apps share `LocalPocketKit` and `LocalPocketUI`: the core bindings, the async wrapper, models, state holders (view models), design tokens, shared components and the translated strings. Screens are separate per platform: Android follows the iPhone layout (tabs), Windows follows the Mac layout (sidebar · list · detail, quick panel, tray menu).
- **Why:**
  - UniFFI generates Kotlin bindings officially (same tool and version as the Swift ones, 0.32). The same generated Kotlin runs on Android and on the desktop JVM through JNA, so both apps call the Rust core exactly like the Apple apps do (D1 still holds: one sync engine).
  - Windows cannot be built or run on the Mac this project is developed on. The desktop JVM app runs on macOS too, against the macOS build of the core, so its logic, its UI tests and its sync with the Mac and iPhone apps can be tested here every day. Only the Windows-specific services (§4) need a real Windows machine.
  - One UI toolkit for both new platforms halves the UI work and keeps them consistent with each other.
- **Alternatives considered:**
  - *WinUI 3 / C#:* most native look on Windows, but it only builds on Windows, and C# UniFFI bindings come from a third-party generator that lags UniFFI releases. Rejected for now; it could replace the Windows UI later without touching the core.
  - *Tauri (web UI):* a third UI stack (HTML) next to SwiftUI and Compose, and a second binding layer. Rejected.
  - *Flutter:* unofficial Dart bindings, and Android would not look like a normal Android app. Rejected.
- **Cost accepted:** the Windows app bundles a Java runtime (about 60–80 MB installed). The look is FaveShare's own design (as on the Mac), not WinUI's.

### D9. Core packaging for the new targets

- `lp-ffi` additionally builds as a `cdylib` (`liblp_ffi.so` / `lp_ffi.dll` / `liblp_ffi.dylib`). The Apple `staticlib` is unchanged.
- Bindings: `uniffi-bindgen generate --library … --language kotlin`, package `com.localpocket.core.ffi`, generated at build time, not checked in (like the Swift file).
- Targets:

| Target | Used by | Built with |
|---|---|---|
| `aarch64-linux-android` | Android phones, the Apple-silicon emulator | Android NDK r28 (min API 26) |
| `x86_64-linux-android` | Intel emulators | NDK |
| `x86_64-pc-windows-gnu` | Windows 10/11 x64 | mingw-w64 cross linker from macOS |
| `aarch64-apple-darwin` | Running the Windows app and the JVM tests on the Mac | host toolchain |

  Windows on Arm runs the x64 build under emulation; a native `aarch64-pc-windows-gnullvm` build is a later addition.
- One script, `scripts/build-core-kotlin.sh [debug|release] [--if-needed] [--targets …]`, builds the libraries, copies them where Gradle expects them (`jniLibs/<abi>/` for Android, JNA resource folders `win32-x86-64/` and `darwin-aarch64/` for the desktop app) and regenerates the bindings.

### D10. No wire, schema or protocol change

Android and Windows devices speak protocol version 2 exactly as the Apple apps do. `DeviceKind::Android` and `DeviceKind::Windows` already exist in the model, the FFI and the membership log, so Mac and iPhone apps already in users' hands accept them; they only need the right icon and name in their UI (§5). The Bonjour service type `_localpocket._tcp`, the TXT keys (`v`, `k`, `n`, `c`, `g`), the data folder name `LocalPocket` and the crypto labels are unchanged. Any change that turns out to be needed is written here first.

### D11. Device policy

The app picks the core profile at start (`FfiNodeConfig.profile`, as the Apple apps do): Android starts the core with the phone profile (on-demand large files, background wind-down) and `device_kind = Android`; Windows with the desktop profile (full copies) and `device_kind = Windows`. The Wi-Fi-only rule is the network monitor's job (§4). Android tablets use the phone profile too (as iPad does).

### D12. Subscription

- **Android (changed 2026-11-30):** completely free, like Windows. Every build (Play, sideload, debug) uses `SubscriptionState(alwaysUnlocked = true)` (`freeSubscription()` in `FaveApp.kt`); no Play Billing Library, so the manifest has no `com.android.vending.BILLING` permission and Play shows no "In-app purchases" label. No paywall, Subscribe button, "Sync is paused" banner, Settings › Subscription, price text or Play reviewer code (`LP_REVIEW_*`, `ReviewPrefs`, `LP_UNLOCKED` removed); `SyncCoordinator` pauses sync only for the network. The shared `SubscriptionState`/`ReviewUnlock` stay for the gating API (Apple keeps its StoreKit 2 subscription). First free Play build: 1.1.0 (17).
- **Windows:** distributed as a free direct download, always unlocked, like the direct-download Mac build. A Microsoft Store listing can add a subscription later.

---

## 2. Repository layout

```
kotlin/                          Gradle build (Kotlin, Compose Multiplatform)
├─ settings.gradle.kts, gradle/libs.versions.toml, gradlew
├─ core/        :core            Kotlin Multiplatform (jvm + android). commonMain: the models (Models.kt,
│                                mirrors Models.swift), the FaveCore interface, CoreText, SecretStore.
│                                jnaShared (compiled into jvmMain and androidMain): UniFFI-generated
│                                bindings + JNA, RustFaveCore, Mapping, events as Flow
├─ shared/      :shared          state holders (FavoritesState, HistoryState, DevicesState,
│                                OnboardingState, SettingsState, SubscriptionState), FakeCore for
│                                tests and previews, design tokens (FaveTheme), shared components,
│                                Compose resources: strings in the 21 app languages, icons
├─ android/     :android         Android app (com.localpocket.android): screens, platform services
└─ windows/     :windows         Windows desktop app: screens, tray, quick panel, platform services
scripts/build-core-kotlin.sh     §D9
scripts/l10n_export_kotlin.py    Apple String Catalogs → Compose string resources (§5.3)
```

The application ID on Android is `com.localpocket.android` (internal identifiers keep the `localpocket` name; the user-facing name is FaveShare).

---

## 3. Core changes needed for the new platforms

Small and portable; each gets Rust tests and must keep every existing test passing.

| Area | Change |
|---|---|
| `lp-ffi` crate type | add `cdylib` |
| Free space (`lp-store/src/util.rs`) | `statvfs` is Unix-only: add a Windows path (`GetDiskFreeSpaceExW`) |
| "Disk full" detection | also recognise Windows `ERROR_DISK_FULL` (112) and `ERROR_HANDLE_DISK_FULL` (39) |
| File permissions (`lp-crypto/src/secret_store.rs`) | already `cfg(unix)`; Windows files rely on the per-user profile ACL |
| `named/` hard links | fall back to a copy when the volume has no hard links (FAT/exFAT SD cards, some network drives) |
| Renames on Windows | `rename` fails if the target is open in another process: retry briefly, then report; never leave a half file |
| Exported file names | names coming from other devices must be valid on Windows: replace `<>:"/\|?*` and control characters, avoid reserved names (`CON`, `PRN`, `AUX`, `NUL`, `COM1`…, `LPT1`…), trailing dots and spaces, keep under 255 UTF-16 units; macOS NFD names are shown and exported in NFC |
| Shared helpers (added in step 2) | the rules above live in `lp-store/src/portable.rs` (`export_file_name`, `link_or_copy`, `rename_with_retry`; asset renames use the retry). Two **additive** FFI free functions expose them to the Kotlin apps, which own `named/` (as the Swift `NamedFiles` does on Apple): `export_file_name(name, fallback) -> String` and `link_or_copy_file(src, dst) -> bool` (true = hard link, false = copy). No existing FFI signature changes. |
| TCP keepalive | `socket2` has no keepalive retry count on Windows; the system default (10) applies there |
| Long paths | the data folder is short (`%LOCALAPPDATA%\LocalPocket`); asset paths are fixed-length hashes, so `MAX_PATH` is not reached |

---

## 4. Platform services

The core asks each app for the same small set of services as on Apple (architecture.md §4).

| Service | iPhone / Mac (reference) | Android | Windows |
|---|---|---|---|
| `SecretStore` | Keychain, this device only, not synced | Android Keystore AES-256-GCM key (non-exportable) wraps each secret, ciphertext in `noBackupFilesDir`; app backup off (`allowBackup=false`, data-extraction rules exclude everything) | DPAPI (`CryptProtectData`, current user) wraps each secret, files in `%LOCALAPPDATA%\LocalPocket\secrets`; on the Mac dev build a file store under the scratch data dir |
| Discovery | Bonjour (`NWBrowser`/`NWListener`) | `NsdManager` register + discover + resolve; multicast lock while browsing | Windows DNS-SD API (`DnsServiceRegister` / `DnsServiceBrowse`, Windows 10 1809+) through JNA; JmDNS fallback (also used when the desktop app runs on macOS for tests) |
| Network monitor | `NWPathMonitor`: iPhone Wi-Fi only; Mac Wi-Fi/Ethernet | `ConnectivityManager` callback: Wi-Fi or Ethernet transport (hotspot client counts as Wi-Fi) | any Wi-Fi or Ethernet adapter up (`GetAdaptersAddresses` / Java `NetworkInterface`) |
| Thumbnails | QuickLook | `ImageDecoder` / `MediaMetadataRetriever` / `PdfRenderer` → JPEG ≤ 512 px | ImageIO for images; Windows Shell thumbnail (`IShellItemImageFactory`) for video and documents where available, otherwise the type icon |
| Clipboard in History | Mac: poll `changeCount` every 500 ms; iPhone: read on app open + Paste button | like iPhone: read on app open (Android only lets the visible app read the clipboard) + Paste button; skip clips marked `EXTRA_IS_SENSITIVE` | like Mac: poll `GetClipboardSequenceNumber` every 500 ms; text, links, images (`PNG`/`CF_DIB`), files (`CF_HDROP` as full references, like the direct Mac build); skip `ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0` and `Clipboard Viewer Ignore` (password managers); source app from `GetClipboardOwner` → process name; ignore our own writes |
| Clipboard sharing (`clipboard_sync`) | received clips are placed on the pasteboard | same, while the app is visible | same, always (tray app) |
| Share in | Share Extension → App Group inbox | an `ACTION_SEND` / `SEND_MULTIPLE` activity in the app process; streams into `inbox/` and runs the normal commit flow | drag onto the window or the tray quick panel, file picker, paste, and a "Send to → FaveShare" shortcut (single instance: a second launch hands its files to the running app) |
| Share out | share sheet / `NSSharingServicePicker` | `ACTION_SEND` chooser with `FileProvider` URIs (original file name) | copy (text, image, or files as `CF_HDROP`), drag out with the original name, Save as…; the Windows share UI (`DataTransferManager`) when available |
| Quick panel + hotkey | `NSPanel`, ⌘⇧V | — (no iPhone equivalent either) | undecorated always-on-top window near the cursor, `RegisterHotKey`; default **Ctrl+Alt+V** (Ctrl+Shift+V pastes plain text in many Windows apps), configurable |
| Menu bar / start at login | `MenuBarExtra`, `SMAppService` | — | tray icon with the same menu; `HKCU\…\Run` entry, on by default like the Mac |
| Background | iPhone foreground-first (D6); Mac always on | same as iPhone: sync while visible, finish in-flight work with an expedited `WorkManager` job, a periodic job as a bonus | same as Mac: keeps running in the tray when the window closes |
| Data folder | Application Support / App Group | `noBackupFilesDir/LocalPocket` | `%LOCALAPPDATA%\LocalPocket` |
| Device name | `Host` name / auto name | `Settings.Global.DEVICE_NAME`, else "<person>'s <model>" | computer name |

---

## 5. User experience

### 5.1 Same everywhere

Words, screens, order of steps and every rule come from the Apple apps: onboarding (create a group or join one, password, nearby invites and invite codes, "Add my device" code, "I'm new to this team"), Favorites (collections, Only me / Team, tags, search, pin, edit, conflicts, duplicates), History (retention, pin, star to save, clear), Recently Deleted (30 days), Devices (people, devices, status lines from `MemberStatusCode`, remove, change and show password, leave), Settings (the same options and defaults), the paywall, and error messages mapped from the same core error categories.

### 5.2 Layout

- **Android** mirrors the iPhone app: bottom tabs Favorites · History · Devices, Settings from the toolbar, the Add sheet (Paste, photos and videos via the photo picker, files, note, link), detail with preview and download state, onboarding. Android conventions where they differ: system back, Material bottom sheets, edge-to-edge.
- **Windows** mirrors the Mac app: sidebar · list · detail, History screen, Devices, Settings window, quick panel, tray menu. Windows conventions: Ctrl instead of ⌘, right-click context menus, the system title bar, Delete key.
- Both use the FaveShare design tokens from `LocalPocketUI` (colours light and dark, type scale, corner radii, spacing, icons), so the four apps look like one product.

### 5.3 Strings

The Apple String Catalogs stay the source: `scripts/l10n_export_kotlin.py` exports the keys the Kotlin apps use into Compose resources for all 21 languages (`values/`, `values-zh-rCN/`, `values-b+zh+Hant/`, …), keeping placeholders and plurals. New Kotlin-only strings are added to a Kotlin-side catalog in the same format and translated with the same brief (`docs/translation-brief.md`).

### 5.4 Apple apps

Mac and iPhone apps must show Android and Windows devices correctly (icon, kind name in all languages, status lines, invite flows). This is a small UI change on the Apple side and is tested like any other.

---

## 6. What cannot be the same (platform limits)

| Feature | Android | Windows | Reason |
|---|---|---|---|
| Apple Notes import, Reminders import | not offered | not offered | Apple-only data stores |
| Automatic clipboard History in the background | not possible; capture on open + Paste button (as iPhone) | yes (as Mac) | Android 10+ blocks background clipboard reads |
| Quick panel and global hotkey | not offered (as iPhone) | yes | — |
| System share sheet into FaveShare | yes (share target) | drag-and-drop, Send to, file picker | Windows share targets need a packaged (MSIX) app |
| Universal purchase with Apple | no | n/a (free) | different stores |
| Background sync while the app is closed | best effort (as iPhone) | yes (tray) | Android background limits |

---

## 7. Testing

| Layer | How |
|---|---|
| Core portability | Rust unit tests for the §3 changes; `cargo check --target x86_64-pc-windows-gnu` and the Android targets in every build |
| Bindings | JVM tests on the Mac that start a real core (macOS `dylib`) through the generated Kotlin: create, list, search, events, errors |
| Shared Kotlin | JVM unit tests for every state holder, against `FakeCore` and against the real core |
| Android | JVM unit tests; Compose UI tests and instrumentation tests on the arm64 emulator (`wavumi35`) |
| Windows | desktop Compose UI tests and integration tests on the Mac JVM; Windows-only services behind interfaces with fakes; a GitHub Actions `windows-latest` workflow that builds the DLL and the installer and runs the JVM tests on real Windows (added to the repo; it runs once the user pushes) |
| Cross-platform | two or more real cores in different apps syncing: Android emulator ↔ Mac (`lp-cli` or the Mac app with `-LPDataDir`), desktop app ↔ iPhone simulator, Android ↔ desktop app; the emulator reaches the Mac through `adb reverse`/`adb forward` and static peers, because multicast does not cross the emulator's NAT |
| Catalog | `scripts/test_catalog.py` reads Kotlin tests (`// Case:` / `// Expected:`) as well; cross-platform cases are listed in [test-plan-cross-platform.md](test-plan-cross-platform.md) |

Test builds always use their own data folder; nothing touches the user's real FaveShare library or keys (see `docs/agents/release-qa.md`).
