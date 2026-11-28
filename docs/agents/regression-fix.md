# Regression and fix pass on the merged android-windows code — progress log

Branch `aw-fix` (worktree `.claude/worktrees/aw-fix`), from `android-windows` 8b3d648 (merge of aw-tests, aw-apple, aw-android, aw-windows), started 2026-11-28. A second agent runs cross-platform device tests in `aw-xp` at the same time. A replacement agent continues from the last entry here and the commits on `aw-fix`.

Task: run every suite, fix failures at the root cause, fix the known issues (a) Android status-bar icons, (b) byte formatter vs Mac `Fmt`, (c) business demo data → family examples, (d) the PENDING rows of test-plan-cross-platform.md, (e) review `.github/workflows/windows.yml`; rerun; regenerate docs/test-cases.md.

## Commands

```
source scripts/env.sh && source scripts/env-kotlin.sh
export JAVA_HOME="/Applications/Android Studio.app/Contents/jbr/Contents/Home"
scripts/build-core.sh debug && scripts/build-core-kotlin.sh debug
(cd apple/Mac && xcodegen generate) && (cd apple/iOS && xcodegen generate)
(cd core && cargo test --workspace --no-fail-fast)
(cd core && cargo check -p lp-ffi --target x86_64-pc-windows-gnu)   # + aarch64-linux-android, x86_64-linux-android
for p in apple/Packages/*; do (cd $p && swift test); done
xcodebuild test -project apple/Mac/LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct -only-testing:LocalPocketMacTests -testLanguage en -testRegion US
xcodebuild test -project apple/iOS/LocalPocketiOS.xcodeproj -scheme LocalPocketiOS -destination "id=<own simulator>"
(cd kotlin && ./gradlew :core:check :shared:check :android:testDebugUnitTest :windows:test)
(cd kotlin && ./gradlew :android:connectedDebugAndroidTest)   # emulator wavumi35 (shared with aw-xp)
scripts/android-cross-device.sh
scripts/l10n_export_kotlin.py --check; scripts/l10n_export_android.py --check
python3 scripts/test_catalog.py --results <logs and JUnit XML>
```

## Log

### 2026-11-28 — start
- Fresh worktree build started; **the disk filled up** (`/System/Volumes/Data` 140 MB free): `build-core.sh` and the baseline `cargo test` failed with "No space left on device" (os error 28). Other worktrees hold most of the space (android-windows core/target 19 GB, merge-main 14 GB, four-device-tests 7.3 GB, …); not touched (out of scope). Reported to the coordinator; meanwhile code-only work on the known issues.
- Baseline before the disk filled: the Rust crates that ran passed (lp-cli 12+19+2, lp-crypto, lp-net, lp-ffi 57 …); later binaries failed only from ENOSPC — not a code failure.

### 2026-11-28 — resumed after disk cleanup
- Coordinator freed ~40 GB (android-windows core/target deleted; merged worktrees removed). Rules from the coordinator: check `df -h /System/Volumes/Data` before each big build, stop below 5 GB free; debug profiles only; at most one simulator; emulator-5554 is ours (aw-xp uses port 5580) — scope `adb` calls in android-cross-device.sh to `-s emulator-5554`.
- (c): replace sample content in MockCore/Snapshots only; the catalog placeholders "Sales kit" / "Reply: refund policy" stay (wording change awaiting the user).
- (d): the case-collision "report (2).pdf" row → not applicable (Windows exports through Save as/Explorer; product question raised with the user). Fix Windows `FileExport.fallbackSafeName` to match the core rules.

### 2026-11-28 — replacement agent
- Took over at 9589fca (WIP, untested). Reviewed it: byte formatter checked value for value against `ByteCountFormatter(.file)` run with swift on this Mac (all 48 table values plus extra ones match; de_DE "524,3 MB", de_CH "524.3 MB"; fr_FR localises the unit to "Mo", which the Kotlin apps don't — out of scope, noted). Status-bar fix kept (Compose `SystemBarIcons` from the same `dark` the theme uses); also applied to `StartupErrorView`; the app-level instrumentation test now flips the configuration's night mode light → dark → light instead of reading the emulator's mode.
- (c) Windows `Snapshots.kt` conflict sample → "Grandma's apple pie". Stale comments in two Apple tests updated.
- (d) c591e12: `cross_platform.rs::received_files_export_with_safe_names` (Mac saves 11 awkward names, Windows receives, exports with `export_file_name` + `link_or_copy`, linked and with a failing link → copy). Windows `FileExport.fallbackSafeName` rewritten to mirror `portable.rs`; `PlatformTest.fallbackNamesMatchTheCore` compares it to the FFI on 29 names × 4 fallbacks. Plan rows updated; F02 not applicable.
- (e) windows.yml: path filters, `permissions: contents: read`, concurrency, cache key refreshes with sources, `+crt-static` for lp_ffi.dll (no VC++ redistributable needed), `:shared:jvmTest` added, `if-no-files-found: error` for the MSI. Not run (no Windows runner here).

### 2026-11-28 — full run, all green
| Suite | Result |
|---|---|
| `cargo test --workspace --no-fail-fast` | 1803 passed, 0 failed, 3 ignored (incl. new `received_files_export_with_safe_names`) |
| `cargo test -p lp-sync --features testkit` (the workspace run compiles these files without the feature: 0 tests) | 431 passed, 0 failed, 2 ignored |
| `scripts/build-core.sh debug`, `scripts/build-core-kotlin.sh debug` (4 targets) | built |
| swift test: LocalPocketKit / Platform / RustCore / CoreFFI | 304 / 168 (1 skipped) / 232 (1 skipped) / 5 passed; LocalPocketUI has no tests. Kit failed 3 at first (family sample: Messages source, star title, search words) → tests fixed |
| Mac unit (`-testLanguage en -testRegion US`) | 233 passed |
| iOS unit (own simulator "AWFix iPhone 17 Pro", deleted afterwards) | 160 passed |
| iOS UI (same simulator) | 29 run: `testOpenFavoriteAndShare` failed (WIP compared against half old, half new text → fixed); `testAcceptWithoutSubscriptionOpensPaywallAndKeepsPrompt` failed once as the first test on a cold simulator, passed on rerun (flaky, not changed); both rerun green |
| Gradle `:core:check :shared:check :android:testDebugUnitTest :windows:test` | 23 / 40 / 29 / 108 passed |
| `:android:connectedDebugAndroidTest` (ANDROID_SERIAL=emulator-5554) | 22 passed incl. both SystemBarsTest cases; CrossDeviceTest ×2 skip by assumption there and pass through `scripts/android-cross-device.sh` (OK ×2) |
| l10n: `l10n_export_kotlin.py --check` | **failed** (Compose resources missing 5 Apple strings since the merge) → regenerated, passes; `l10n_export_android.py --check` passes |
| Mac UI tests | not run: they take over the mouse, use the shared pasteboard and the installed app's bundle id / UserDefaults |
| Windows CI | not run (no Windows runner here); workflow reviewed and fixed |
- Emulator 5554 was found paused ("virtual device is stopped", adb shell hung); resumed with `adb -s emulator-5554 emu avd start`.
- `scripts/test_catalog.py` missed one-line `@Test fun x()` Kotlin tests (and attributed results to helper functions); fixed; docs/test-cases.md regenerated: 3406 cases, 3386 match, 0 differ, 7 skipped, 13 not run (ignored-by-default benchmarks / long runs and the Mac UI tests).
