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
