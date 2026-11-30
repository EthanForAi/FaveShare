# Release 1.1 log (branch release-1.1)

## 2026-11-28 — Apple 1.1.0 (12), Mac direct download, Android first Play build

**Apple** (replaces 1.1.0 (11) in review)
- `CURRENT_PROJECT_VERSION` 12 in `apple/iOS/project.yml` and `apple/Mac/project.yml`; `scripts/build-core.sh release`; xcodegen.
- Archive: `xcodebuild archive -configuration Release CODE_SIGN_STYLE=Automatic CODE_SIGN_IDENTITY="Apple Development" DEVELOPMENT_TEAM=S44ANBLMF9 -allowProvisioningUpdates` + the ASC API key flags (`-authenticationKeyPath ~/.appstoreconnect/private_keys/AuthKey_64C8LP4848.p8 -authenticationKeyID 64C8LP4848 -authenticationKeyIssuerID 8de17ec0-…`).
- Export with ExportOptions `method app-store-connect, destination upload, teamID S44ANBLMF9, signingStyle automatic` → uploaded LocalPocketiOS and LocalPocketMac-AppStore (both `com.localpocket.ios`). App Store Connect API (`/v1/builds?filter[app]=6839469756&filter[version]=12`): iOS 1.1.0 (12) VALID, macOS 1.1.0 (12) VALID.
- Direct: LocalPocketMac-Direct exported with `method developer-id` → notarytool (API key) Accepted → stapled → `release/downloads/FaveShare-1.1.0.dmg` (UDZO, Developer ID signed, notarized, stapled; `spctl` "Notarized Developer ID").

**Android** (com.localpocket.android 1.1.0, versionCode 12)
- Upload key `~/.faveshare-keys/faveshare-upload.jks` (PKCS12, RSA 4096, alias faveshare-upload, 30 years, CN=FaveShare, O=OPENIM CORPORATION LIMITED, C=HK); password only in the login Keychain (`faveshare-android-upload` / `upload`); certificate `~/.faveshare-keys/upload_certificate.pem` (SHA-256 12:E4:B8:78:…:11:A1).
- Gradle: `signingConfigs.upload` from `LP_UPLOAD_STORE_FILE` / `LP_UPLOAD_STORE_PASSWORD` (env or ~/.gradle/gradle.properties); release keeps `LP_UNLOCKED=false` (Play Billing); **minify off** (no JNA/UniFFI keep rules yet).
- `scripts/build-android-release.sh`: release core (Android + host for bindings), `:android:bundleRelease`, jarsigner check.
- Fix: release lint (`InvalidFragmentVersionForActivityResult`) failed because Play Billing pulls fragment 1.1.0; added `androidx.fragment:fragment:1.8.9`.
- Fix: Devices › teammate header squeezed the name to one letter per line (the full-width LinkButton for "Remove Mei…" in a Row); now a wrap-content button.
- Verified: bundletool 1.18.1 `build-apks --local-testing` → installed on emulator-5554 (wavumi35): versionCode 12, not debuggable, launches to onboarding; after "This is my first device" → Create group → + the paywall opens; "Start Free Month" with no Play account does not crash.
- `:android:testDebugUnitTest` passes.

**Play listing**: `release/google-play/` (26 locales, README with Data safety / rating / audience / app access drafts and the privacy-policy gaps), images in `release/google-play/images/` (icon 512, feature graphic, 4 phone screenshots from `PlayStoreScreenshotTest`).

## 2026-11-28 — Android 1.1.0 (13): Play reviewer code

- Why: Play reviewers can't buy subscriptions or use trials, and must reach all paid features.
- `:shared` `ReviewUnlock` (code + last day UTC, case/space-insensitive, constant-time compare, 5 wrong → 1 min wait, accepted flag in a `Store`); `SubscriptionState(review = …)` adds `State.Review(untilMs)`; `allowsPaidFeatures` re-checks the date every time, `refresh()` prefers a real Play subscription, else Review, else the store state. Android: `ReviewPrefs` (SharedPreferences "review"), wired only when not `LP_UNLOCKED`.
- Build: `BuildConfig.LP_REVIEW_CODE` / `LP_REVIEW_UNTIL` from Gradle properties `lpReviewCode` / `lpReviewUntil` (null = off). Code in Keychain `faveshare-play-review-code` / `review`; `lpReviewUntil=2027-01-31` in `~/.gradle/gradle.properties`; `scripts/build-android-release.sh` passes the code with `-P`.
- UI: "Have a review code?" (paywall, Settings › Subscription) → dialog (Unlock/Cancel); status "Unlocked for review until <date>". 6 strings in `kotlin/android/l10n/Android.xcstrings` (21 languages) + `android-en.tsv`.
- Tests: `ReviewUnlockTest` (shared: valid, wrong, case/space, expired, missing config, lockout, accepted state expires, SubscriptionState fallback) and `ReviewCodeTest` (Robolectric: Settings dialog error then unlock + date row, paywall unlock, hidden without config). `:shared:check :android:testDebugUnitTest` pass.
- versionCode 13; signed bundle built. Verified on emulator-5554 (bundletool local-testing; uninstalled the old v12 first, signer differed): onboarding → + → paywall → Have a review code? → wrong code shows "That code didn't work." → real code (lower case) closes the paywall, a note saves, Settings shows "Unlocked for review until Jan 31, 2027".

## 2026-11-28 — Android 1.1.0 (14): no foreground service

- Why: Play requires a demo video for `FOREGROUND_SERVICE_DATA_SYNC`. Removed the data-sync foreground service: the "finish sync" job after backgrounding is now ordinary (non-expedited) WorkManager work (`BackgroundSync.finishRequest()`); no `getForegroundInfo`, notification channel, `ic_stat_sync` or "Finishing sync…" string. Foreground sync while open unchanged.
- Manifest: dropped `FOREGROUND_SERVICE_DATA_SYNC`; `FOREGROUND_SERVICE` and WorkManager's `SystemForegroundService` removed with `tools:node="remove"`. AAB manifest permissions: INTERNET, ACCESS_NETWORK_STATE, ACCESS_WIFI_STATE, CHANGE_WIFI_MULTICAST_STATE, BILLING, WAKE_LOCK, RECEIVE_BOOT_COMPLETED, DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION; no service with foregroundServiceType.
- Test `BackgroundSyncTest` (finish request not expedited). `:shared:check :android:testDebugUnitTest` pass; l10n `--check` pass.
- versionCode 14. Verified on emulator-5554: launches, review code unlocks, going Home runs FinishSyncWorker + RefreshWorker → SUCCESS, no crash.
- TODO website-1.1: remove the FOREGROUND_SERVICE lines from `website/privacy.html`.

## 2026-11-29 — 1.1.0 Apple (13), Android (15), Mac DMG + Windows MSI/EXE (branch release-1.1.1)

- Code: release-1.1.1 = mac-history-thumbs (History pictures) + android-windows + the Share Extension entitlement fix (from aw-join, uncommitted there) + parity fixes and approved phone wording (docs/parity/README.md).
- Tests (all green): Rust workspace 1,955 (3 ignored); Swift packages Kit 325, Platform 176, RustCore 235; Mac unit 265, Mac UI 17 (+2 opt-in tests skipped: need LP_UITEST_LIBRARY seeded folders); iPhone unit 180 + UI 32 (sim "Parity iPhone 17 Pro"); Kotlin core 23, shared 85, android 68, windows 132; Windows CI run 46269421779 green (core on Windows, Windows app tests, MSI + EXE, installed-app smoke tests).
- Apple: build 13 uploaded (iOS + Mac App Store) and swapped into review via the ASC API (cancel reviewSubmissions → PATCH appStoreVersions/{id}/relationships/build → new reviewSubmission). Mac submitted by API; iPhone draft created by API, then FaveShare Monthly + group added in the web UI and submitted there ("3 Items Submitted"). Both WAITING_FOR_REVIEW; build 13 IN_BETA_TESTING for TestFlight group "FaveShare team".
- Mac direct: LocalPocketMac-Direct universal (arm64 + x86_64) build 13, Developer ID, notarized (Accepted), stapled → release/downloads/FaveShare-1.1.0.dmg, SHA-256 7bd1c4f0d94d1897319004f67561d5dfd871428cb9afc6aa83bbcd5bc566b2b5.
- Android: versionCode 15 signed AAB (scripts/build-android-release.sh, reviewer code on) uploaded to a new production release in Play Console (served from localhost to the page), saved, "Restart review" → 15 replaces 14 in review.
- Windows: MSI c4b864dc7d839bb9d8058fd33d56e7bf91145fcabcff2d0247b3d103da039338, EXE e9f30415f36f52455a099636f7602b43d0050c2b1d3a230a90aa87832880bba2 (unsigned, from the CI run).
- Website (website-1.1 9c82d94, deployed): new files on robot-43 /datat/faveshare/downloads (build 12 files backed up in /datat/faveshare-backup/1.1.0-build12/), download links ?v=13, assets ?v=20261129, DMG hash added, MSI/EXE hashes replaced.
- Not verified: upgrading an installed Windows 1.1.0 (build 12 MSI) with the new MSI of the same version; the taskbar flash on a real Windows PC.

## 2026-11-30 — clip copy fix merged into release-1.1.1 (not yet in any store or website build)

- Merged `clip-copy-name` (fa8ae85): received History clips are handed to the apps as a named hard link `named/clip-<id>/<name>.<ext>` (`Store::clip_file_named`), so Copy pastes a picture, not a nameless file. Next builds: Apple 14, Android 16.
- Android: `ShareOut.shareName` — a blank clip name falls back to the core's file name, a name without an extension gets the source's, so Copy/Share/View hand an image type (test `shareNameKeepsAPictureAPicture`). Windows already adds image data for image clips (HistoryModel.copy), no change.
- Tests: Rust 1,961; Kotlin core 23, shared 85, android 69, windows 132; Swift Platform 176, RustCore 235 (one unidentified failure in the first run after the core rebuild, then 4 clean runs).
