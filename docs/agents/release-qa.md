# release-qa — cross-device test, full test pass, fixes, docs

Release-QA pass on 25 November 2026 (Xcode 26.4, Swift 6.3, macOS 26 host on Apple silicon, iPhone 17 Pro simulator iOS 26.4). The product-level summary — the PRD matrix, release criteria and risks — is in `docs/release-status.md`.

## 1. What I did

1. **Ran the real cross-device scenario** four times: the Mac app (Direct, Debug, real core, `-LPDataDir` scratch folder, `-LPDeviceName "QA Mac"`) and the iPhone app freshly installed in the simulator (real core, real Keychain, App Group). The final run happened after all code changes and passed 38/38 checks. I did the onboarding by hand in the simulator UI: Find my Mac, check the code, wrong password, right password, Open LocalPocket. The rest was scripted through each app's own models.
   - New Mac self-test role `e2e` (`SelfTestRunner.crossDevice`, Debug only).
   - New iPhone debug agent `E2EAgent` (`apple/iOS/LocalPocketiOS/App/E2EAgent.swift`, `LP_DEMO`/Debug only, `-LPE2EDir <folder>`). It runs the commands the Mac writes as `cmd-N.json` into a shared host folder against `AppModel` and the core, then answers with `res-N.json`. Commands: state, find, detail, createText, importFile, download, file (SHA-256), delete, restore, trash, network (the coordinator's Wi-Fi override), updateBody, resolve, recordClip, history, arrived (itemArrived time), ui (tab/detail).
   - iPhone screenshots are taken with `xcrun simctl io <udid> screenshot` from the Mac runner (`-LPSimulator <udid>`).
   - Steps and timings: `docs/release-status.md` §3. Screenshots: `apple/screenshots-e2e/` (8 PNGs, 880 KB).
2. **Ran the full test pass** from clean (§3).
3. **Fixed** the bugs and backlog items in §2.
4. **Wrote the docs**: `README.md`, `docs/release-status.md`, this file, and three decision rows in `docs/architecture.md` §14.

## 2. Bugs found and fixed

| # | Severity | Bug | Fix | Evidence |
|---|---|---|---|---|
| 1 | **High (blocker, data safety)** | **iPhone reinstall with a surviving Keychain.** iOS keeps Keychain items when an app is deleted. A reinstalled app started on an empty library with the old group config still in the Keychain: `group_state` said "no group" (empty membership log), so onboarding showed, but `join` and `create_group` refused with "this device is already in a group". The user could never sync again without wiping the simulator or device Keychain. | `lp-node::Node::start`: a group config with an empty membership log is left over from an earlier install, so it is cleared (`GroupManager::clear_group`). Identity keys were already re-made on a device-id mismatch. Recorded in architecture §14. | New `lp-node::e2e::reinstall_with_stale_keychain_can_join_again` (fails without the fix at the `join` step, passes with it). Simulator: 3 reinstalls over a Keychain holding an old (even removed) group config all showed onboarding and joined. Keychain items checked in the simulator DB: access group `…com.localpocket.ios`, accessibility `cku` (AfterFirstUnlockThisDeviceOnly), `sync = 0`. This closes ios-wiring contract request 1. |
| 2 | Medium (UX) | **Default title of text favorites** was the first line cut at 80 characters, mid-word. The brief's "Studio is open Satur" came from a test-driving artifact (truncated body), but the 80-character mid-word cut was real. | `lp-store::util::derive_title`: first non-empty line, whitespace collapsed, ≤ 40 characters, cut at the last word boundary that keeps ≥ 20 characters (a hard cut for text without spaces such as Chinese or URLs), trailing punctuation dropped, then "…". `MockCore.defaultTitle` mirrors it. | `lp-store` unit test `titles_and_prefixes` (+5 cases); `MockCoreTests.testDefaultTitleMatchesTheCore`; `LocalTests` checks it through RustCore; e2e 3 checks it across devices ("Pickup code … from the iPhone. Studio…"). |
| 3 | Medium (UI) | **Cover title clipped on images/videos with a thumbnail** (iPhone detail "Not on this iPhone yet", Mac detail cover). A `scaledToFill` image inside the `ZStack` made the stack taller than the 210/150 pt frame, so the title and size were pushed below the clipped bottom edge. | `PreviewBlock.mediaCover` (iOS) and the Mac `DetailPanel` cover now place the image as an overlay of `Color.clear`, which takes exactly the cover's size. | Before and after compared in e2e screenshot 3. |
| 4 | Low (l10n) | **Member lines on Devices** ("Nearby · up to date", …) were the core's English text, although the FFI has a code. | New `MemberStatusCode` and `DeviceInfo.statusCode` / `pendingChanges` (additive, default nil/0). RustCore maps `FfiMember.status`. `Fmt.memberLine` on Mac and iPhone localizes it. Seven new zh-Hans/zh-Hant catalog entries in each app. | `LoopbackTests` checks the codes; e2e state shows "Nearby · up to date". Closes mac-wiring contract request 2. |
| 5 | Low (build) | **Clean checkout didn't build**: the XCFramework and bindings had to be built by hand first, and core changes were not picked up. | `scripts/build-core.sh [debug\|release\|auto] [--if-needed]`: a < 1 s no-op when the XCFramework and Swift file are newer than every core source. `auto` reuses the last profile, or release if none. Xcode's environment is cleared for cargo. Both `project.yml` files got `options.preGenCommand` (runs before `xcodegen generate`, so the local package resolves) and a **scheme build pre-action** on all three app schemes (log `core/target/build-core-xcode.log`). I used a pre-action rather than a target script phase: it must finish before the FFI package copies the XCFramework, and user-script sandboxing blocks cargo in build phases. | Moved the XCFramework and generated Swift away, then `xcodegen generate` rebuilt both (2.2 s with a warm cargo cache). The pre-action log shows "up to date" on normal builds. |
| 6 | Low (API) | `ensureLocal` returned nothing, so the iPhone re-queried `favorite(id:)` to clear its spinner. | `LocalPocketCore.ensureLocal` now returns `AssetLocalState` (`@discardableResult`); MockCore and RustCore implement it. `AppModel.download` uses it and only re-queries for remote/downloading. MockCore now throws `notFound` for an unknown id. | `LocalTests` (`.local` for an imported file, `.none` for text), `MockCoreTests`; e2e 4 downloads through `AppModel.download`. Closes ios-wiring contract request 2. |
| 7 | Trivial | Warnings in our sources: Swift 6 main-actor access in the iPhone `backgroundTask` closure; `var` → `let` in the Mac self-test. | Fixed. | Both apps build with 0 warnings in app sources. |

Also added: a `steps` counter in the simulator stats, so release criterion 2 (1,000,000 steps) can be measured.

**Observed but not bugs**

- Twice the simulator UI typing went wrong: the join used the previous password, or a tap did nothing. In both cases a tap was sent right after the injected keystrokes, without waiting for the screen to settle. With a short settle (screenshot) between typing and tapping, wrong password → "4 tries left" and right password → joined, every time. This is the same artifact ios-wiring saw with the composer.
- The iPhone password field shows the text by default; that matches the prototype (`<input>` without `type=password`).
- A favorite that just arrived shows "Sending" for under a second on the receiver, then "Synced" (the receiver's merge gets a local sequence number that the sender then acknowledges). e2e 4 now checks that it settles.
- The first Mac → iPhone note right after onboarding took 2.4 s and 3.8 s in 2 of 4 runs (steady state 0.04–0.35 s). See release-status §4; not investigated further.

## 3. Test results (all from clean, after the fixes)

| Suite | Command | Result |
|---|---|---|
| Rust workspace | `cargo test --workspace --features lp-sync/testkit` (`CARGO_TARGET_DIR=core/target/ffi`) | **195 passed**, 0 failed, 3 ignored (2 benchmarks + the long simulation) |
| Clippy | `cargo clippy --workspace --all-targets --features lp-sync/testkit` | **clean** |
| Long simulation | `LP_SIM_SEEDS=20000 cargo test -p lp-sync --features testkit --test sim -- --ignored --nocapture` | **pass**: 20,000 seeds, **1,089,233 steps**, 832,872 sessions (24,178 cut), 902,627 records changed, 103,522 assets received, 39,615 full reconciliations, 4,613 tombstones collected, 153 s |
| Core for apps | `scripts/build-core.sh release` | OK (42.6 s after the core changes), 180 MB XCFramework |
| `LocalPocketKit` | `swift test` | **3 passed** |
| `LocalPocketCoreFFI` | `swift test` | **5 passed** |
| `LocalPocketRustCore` | `swift test` | **8 passed**, 1 skipped (Keychain test, opt-in `LP_KEYCHAIN_TESTS=1`) |
| `LocalPocketPlatform` | `swift test` | **40 passed**, 1 skipped (opt-in Bonjour round trip) |
| Mac unit tests | `xcodebuild test -scheme LocalPocketMac-Direct` | **43 passed** (TEST SUCCEEDED) |
| Mac App Store scheme | `xcodebuild build -scheme LocalPocketMac-AppStore` (the scheme has no test target) | BUILD SUCCEEDED |
| Mac self-tests (real core) | `-LPSelfTest` roles solo / reopen; App Store build solo | **46/46**, **5/5**, **41/41** |
| iPhone | `xcodebuild test -scheme LocalPocketiOS` on iPhone 17 Pro | **17 unit + 6 UI passed** (TEST SUCCEEDED) |
| Cross-device e2e | Mac `-LPSelfTestRole e2e` + iPhone app in the simulator | **4 runs: 35/35, 37/37, 38/38, 38/38** |

`cargo fmt --check` reports differences in most Rust files. The code base was never `rustfmt`-formatted, and I didn't reformat it.

## 4. How to rerun the cross-device test

```sh
UDID=$(xcrun simctl list devices | awk -F'[()]' '/iPhone 17 Pro \(/{print $2; exit}')
xcrun simctl boot $UDID; xcrun simctl uninstall $UDID com.localpocket.ios
xcrun simctl install $UDID apple/iOS/build/Build/Products/Debug-iphonesimulator/LocalPocketiOS.app
E=/tmp/lp-e2e; mkdir -p $E/chan
apple/Mac/build/Build/Products/Debug/LocalPocketMac.app/Contents/MacOS/LocalPocketMac \
  -LPDataDir $E/mac -LPSelfTest $E/out -LPSelfTestRole e2e -LPE2EDir $E/chan \
  -LPDeviceName "QA Mac" -LPTestPassword violet-comet-2741-test -LPSimulator $UDID &
xcrun simctl launch $UDID com.localpocket.ios -LPE2EDir $E/chan -LPNoClipboardCheck YES
# In the simulator: Find my Mac → Continue → pick the Mac (code = Mac's Devices screen) →
# a wrong password, then violet-comet-2741-test → Join → Open LocalPocket.
# Result: $E/out/selftest.log (last line RESULT: …), screenshots in $E/out/.
```

The runner waits up to 20 minutes for the join and 5 minutes for "Open LocalPocket". Its watchdog quits after 30 minutes. It puts two strings on the Mac's general pasteboard (History step).

## 5. Cleanup done

All app instances quit. No `lp serve` was started. The iPhone app was uninstalled and the simulator shut down. Scratch data was deleted: the e2e data folders, self-test folders, the App Store self-test temp library in the container, and the debug file and drag folders this pass created in `$TMPDIR`. `~/Library/Application Support/LocalPocket` was never created. No Mac Keychain items were written (`-LPDataDir` uses file secrets). LocalPocket Keychain items stay in the simulator's Keychain from the runs; they are harmless now (fix 1). Erase the simulator to remove them.

## 6. Left for later (not done here)

- Accept joins only while "Add a device" is open (protocol.md O4); this is a security hardening item.
- Codes for `HistoryClip.storedAs`, `FavoriteSummary.subtitle` type words and `CoreError.other` text.
- `history(search:offset:limit:)`; display info (`info`) on `importFile`.
- Device rename UI.
- Investigate the first-note-after-onboarding latency.
- A debug temp library made for a self-test run without `-LPDataDir` is not deleted on quit. This only affects Debug builds.
- Everything that needs a physical iPhone, Wi-Fi changes, third-party apps, signing or the external review (release-status §4).
- `apple/iOS/LocalPocketiOS.xcodeproj` is git-ignored (generated) while `apple/Mac/LocalPocketMac.xcodeproj` is tracked. Pick one convention. The README tells users to run `xcodegen generate` either way.
