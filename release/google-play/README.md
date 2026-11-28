# FaveShare on Google Play: listing kit

Package `com.localpocket.android`, version 1.1.0 (versionCode 12). Built with
`scripts/build-android-release.sh` → `kotlin/android/build/outputs/bundle/release/android-release.aab`,
signed with the upload key (`~/.faveshare-keys/faveshare-upload.jks`, password in the login Keychain
item `faveshare-android-upload`; certificate `~/.faveshare-keys/upload_certificate.pem`). Enrol in
Play App Signing (Google holds the app signing key).

## Store listing

- Text per locale: `<locale>/title.txt` (≤30), `short_description.txt` (≤80), `full_description.txt`
  (≤4000), `release_notes.txt` (≤500). Locales: en-US (default), en-GB, en-AU, ar, de-DE, es-ES,
  es-419, fr-FR, fr-CA, hi-IN, id, it-IT, ja-JP, ko-KR, ms, nl-NL, pl-PL, pt-BR, pt-PT, ru-RU, th,
  tr-TR, uk, vi, zh-CN, zh-TW. es-419, fr-CA, pt-PT, en-GB, en-AU are copies (Spain / France /
  Brazil wording).
- Graphics: `images/icon-512.png` (512×512, full-bleed square; Play applies the mask),
  `images/feature-graphic-1024x500.png`, phone screenshots `images/phone/1-favorites.png`,
  `2-devices-team.png`, `3-detail.png`, `4-team-collection.png` (1080×2400, en-US; sample data from
  `PlayStoreScreenshotTest`; reproduce with
  `./gradlew :android:connectedDebugAndroidTest -Pandroid.injected.androidTest.leaveApksInstalledAfterRun=true -Pandroid.testInstrumentationRunnerArguments.class=com.localpocket.android.PlayStoreScreenshotTest`
  then `adb pull /sdcard/Android/data/com.localpocket.android/files/play-screenshots`).
- App category: **Productivity**. Tags: productivity, file management, sharing.
- Contact: website https://faveshare.wiseengage.ai, email: the support address used in App Store
  Connect, privacy policy https://faveshare.wiseengage.ai/privacy.html.

## Privacy policy gap (fix before submitting)

`website/privacy.html` (draft of 28 Nov 2026) says it covers "FaveShare 1.1 for Mac and iPhone" only:
- It does not name the Android app (or Windows) in "Who we are".
- "Payments" names Apple only: add Google Play Billing (Google handles payment; the app asks Google
  Play on the device whether the subscription is active; cancel in Google Play).
- The permissions table lists Apple permissions; add Android: network / Wi-Fi state / multicast
  (find devices with NSD on the local network), foreground service (finish a sync on Android 8–11),
  photo picker and file picker (no storage permission), receiving shares from other apps.
- It still mentions the group password and QR-code scanning (Camera), which the apps no longer offer.
- Discovery is "Bonjour" on Apple; Android uses NSD (same DNS-SD adverts).
The "collects nothing" substance is right for Android too.

## Data safety (draft answers)

Read from the code: no server, no analytics/crash/ads SDKs (dependencies: Compose, AndroidX,
WorkManager, JNA, Play Billing). Sync is device to device on the local network, end-to-end
encrypted (Noise XX / ChaCha20-Poly1305). Backups and device transfer are excluded in the manifest.

- Does your app collect or share any of the required user data types? **No.** Data that moves only
  between the user's own devices / their shared group, directly and end-to-end encrypted, never
  reaches the developer, so it is not "collected" under Play's definition (data transmitted off
  device to the developer or a third party). Play Billing purchases are handled by Google Play
  (Google's own disclosure covers them).
- Is all user data encrypted in transit? **Yes** (sync traffic).
- Can users request that data be deleted? There is no developer-held data; answer "No data
  collected" (if a method is required: delete favorites in the app or uninstall).
- Account creation: **none**.

## Content rating questionnaire (IARC)

Category: Utility, Productivity, Communication or Other → "Utility/Productivity". Violence, sex,
language, drugs, gambling, horror: **No**. User-generated content shared with other users: favorites
are shared only with people the user invites into a private team on the same Wi-Fi; no public
sharing, no chat, no user discovery outside the local network → answer **No** to interaction with
strangers; "Users can interact / share content": **Yes, but only with invited people** if the form
asks (expected rating: Everyone / PEGI 3). Location sharing: **No**. Digital purchases: **Yes**
(subscription).

## Target audience and content

- Target age: **18 and over** (adults). Not designed for children; no ads.
- Ads: **No ads**.
- Government app, financial features, health: **No**. News app: **No**.

## App access (for review)

No login or account. The full app opens after onboarding ("This is my first device" → Create group).
Adding favorites and sync ask for the subscription (free first month via Play Billing); a license
tester account in Play Console gets test purchases.
Android has **no demo / "simulate a device" mode**; sync needs a second device with FaveShare on the
same Wi-Fi (another Android phone, an emulator on the same network, or the Mac/iPhone/Windows app).
Suggested reviewer note: "No account needed. FaveShare syncs directly between devices on the same
Wi-Fi with no server. To see sync, install FaveShare on two devices on the same network; on the
second choose Add my device and accept the invitation on the first. Without a second device every
other feature (saving, collections, sharing to other apps) works on one device."
Consider attaching a short screen recording of two-device sync.

**Review code** (Play reviewers can't buy or start trials). Play builds from
`scripts/build-android-release.sh` carry a reviewer code that unlocks the paid features until the
end of a fixed day (UTC), then the app falls back to Play Billing. The code is in the login
Keychain (`security find-generic-password -s faveshare-play-review-code -a review -w`); the last
day is `lpReviewUntil` in `~/.gradle/gradle.properties` (currently 2027-01-31). Neither is in the
repo; without either the button is hidden. Put the code in Play Console › App content › App
access ("All or some functionality is restricted" → instructions), e.g.: "Tap + (or Settings ›
Subscription) → Have a review code? → enter <code> → Unlock. Settings › Subscription then shows
Unlocked for review until <date>." Case and spaces don't matter; 5 wrong tries lock it for a
minute. To change the code or extend the date: update the Keychain item / property, bump
versionCode, rebuild.

## Subscription product (Play Console › Monetize › Subscriptions)

- Product ID **`com.localpocket.faveshare.monthly`** (`SubscriptionState.MONTHLY_ID`; same ID as Apple).
- One auto-renewing base plan, billing period 1 month, $0.99 (Play's local equivalents).
- One offer on it: free trial 1 month, eligibility "new customer acquisition".
- Code note: `PlayBilling.kt` buys with `subscriptionOfferDetails.firstOrNull()`; Play normally lists
  the eligible trial offer first, but this is not checked against a live product yet.
- Add a license tester (Play Console › Settings › License testing) to test purchases.
