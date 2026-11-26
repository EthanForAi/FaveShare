# chinese-l10n — in-app language choice and Chinese for core text

> Since 26 Nov 2026 the apps ship 21 languages, not 3; the mechanism below is unchanged. See
> `docs/launch-and-distribution.md` §1 for the list and the translation workflow.

Owner paths: `apple/**`, this file.

## 1. What changed

**Language setting (both apps)**
- `LocalPocketKit/AppLanguage.swift`: `AppLanguage` = `system` / `english` / `simplifiedChinese` / `traditionalChinese`. `apply()` writes `AppleLanguages = ["zh-Hans"]` (etc.) to the app's own defaults domain, or removes the key for "Follow system". `current()` reads only the app's persistent domain (not the global list, not a `-AppleLanguages` launch argument), so it also picks up a choice made in iOS Settings › FaveShare › Language or macOS System Settings › Language & Region › Applications. `atLaunch` is the choice the running process uses, so the UI knows when a restart is needed.
- Mac `Views/SettingsView.swift`: a **Language** section at the top of Settings (sidebar screen and ⌘,). The options are "Follow system" (localized), then "English", "简体中文" and "繁體中文", each always shown in its own language. After a change it shows "Restart FaveShare to switch language" with a **Restart now** button. `AppDelegate.relaunch()` sets a flag and calls `NSApp.terminate`. `applicationWillTerminate` stops discovery and waits for `RustCore.shutdown()` as before. Only after that does it open a new instance (`NSWorkspace.openApplication(at: Bundle.main.bundleURL)`, `createsNewApplicationInstance = true`), so the new process never opens the library while the old one still holds it. The new instance keeps the launch arguments, minus `-AppleLanguages`/`-AppleLocale`/`-LPSnapshotDir`/`-LPSelfTest`.
- iPhone `Features/Settings/SettingsView.swift`: the old "open iPhone Settings" row is replaced by the same picker, at the top of Settings. The footer reads "Close and reopen FaveShare to switch language".
- Mac `Support/Info.plist` already had `CFBundleLocalizations = en, zh-Hans, zh-Hant`. It is a static file (`GENERATE_INFOPLIST_FILE: NO`), so `project.yml` needs no change. iOS already set it in `project.yml`.
- New `InfoPlist.xcstrings` in both apps, so the Local Network prompt, Photos prompts and copyright line are translated.

**Core text in Chinese**
- `LocalPocketKit/CoreText.swift`: `NSLocalizedString(key, bundle: .main)` plus `String(format:)`, so the **app's** catalog translates it. Without a catalog (`swift test`) the English is byte-identical. It covers delivery lines, member lines, "This device", "Unsorted", type words, History "stored as", and all `CoreError` wording.
- `RustCore` `Mapping.swift` and `RustCore.swift`: delivery lines, member status, list subtitles ("图片 · 311 KB"), stored-as, "Unsorted", "This device", error texts ("Couldn't reach that device…", "friendly" `Invalid` details, closed/timeout) all go through `CoreText`.
- `MockCore`: the same wording, now with `DeliveryCode`/`MemberStatusCode` set, and the sample History and subtitles localized. `CoreError.errorDescription` is localized too.
- `LocalPocketPlatform`: "Unreadable shared item." and the Share inbox fallback name "Shared file" (in the Share Extension catalog).
- Mac `Fmt.storedAs` is removed (redundant). `HistoryModel.subtitle` uses `clip.storedAs`. `Fmt.deliveryLine`/`memberLine` still map from codes and fall back to the (now localized) core text.

**Catalogs** (Mac, iOS, Share Extension)
- All core keys were added (`extractionState: manual`) with zh-Hans and zh-Hant to both app catalogs. Missing debug strings were translated. Stale keys were removed, and the new code keys were checked against the build's `.stringsdata`.
- zh-Hant review covered all three catalogs, with Taiwan usage: 儲存, 開啟, 建立/新增, 貼上, 裝置, 檔案, 快取, 位址, 連接埠, 同步群組/群組密碼, 字元/位元組, 快速鍵, 透過, 「」 quotes, spaces around App/Finder. A few regex over-corrections were reverted by hand.
- Markdown bold fixed in zh: "**…。**text" does not render as bold (CommonMark's flanking rule with CJK punctuation), so the punctuation now sits after the closing `**`. This showed up as literal `**` on the iPhone History banner.

## 2. How to switch language
Settings › Language (top section) on Mac or iPhone, then restart. Mac: **Restart now**. iPhone: close the app in the app switcher and reopen it. The system per-app language settings (iOS Settings › FaveShare › Language, macOS Language & Region › Applications) set the same thing.

## 3. Build and test (25 Nov 2026)
- `swift test`: LocalPocketKit 7/7 (4 new in `LocalizationTests`: language round trip on a private defaults suite, identifier mapping, English byte-identical, MockCore codes). LocalPocketRustCore 9 (1 Keychain test skipped as before). LocalPocketPlatform 41 (1 skipped).
- Mac `LocalPocketMac-Direct` and `-AppStore` and iPhone (simulator) build with 0 errors.
- Mac unit tests: 43/43 pass, run once **before** the lead's warning that the Mac test host can touch the real library. Do not re-run them until the lead's `CoreProvider` fix lands.
- Visual check:
  - Mac, zh-Hans and zh-Hant: `-LPMock YES -LPSnapshotDir`, plus a real-core host/join self-test pair with `-LPDataDir` in scratch folders. Favorites, detail "Where it lives", History, Devices and Settings are Chinese apart from user data. The self-test's "tries left" check is now language-independent.
  - iPhone simulator, zh-Hans then zh-Hant (`-LPFreshData YES`): real core, paired with an `lp` CLI node so the "Where it lives" and Devices lines come from the core. Picking 简体中文 in Settings and relaunching without `-AppleLanguages` opened in Simplified Chinese.
- Screenshots are in `apple/screenshots-zh/`.

## 4. English left, and why
- User data and sample data: titles, bodies, collection names ("Sales kit"), source app names, the mock's "6 pages".
- `CoreError.other(detail)` for low-level I/O, DB and protocol errors (technical, rare).
- The Bonjour TXT kind names ("Mac", "Windows PC") are protocol data.
- Brand names (FaveShare, Bonjour, App Store) and Developer-section values (RustCore, "shared").
- Mac and iPhone catalogs word some things differently: 收藏夹 vs 合集 for collections, and 文字 vs 文本 for Text (zh-Hans). Unifying them is a product wording call.

## 5. Not verified
- The Mac **Restart now** flow was not clicked live. The Debug build shares the defaults domain `com.localpocket.mac` with the user's installed app, so picking a language there would change the user's installed app too.
- A native-speaker review of zh-Hant is still worth doing.
- iPhone Devices showed "0 个收藏" for this device right after a favorite was created (the count refreshes later). This was already there before; it is not a localization issue.
