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
