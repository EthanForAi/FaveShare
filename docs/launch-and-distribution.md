# FaveShare — worldwide launch and distribution

Status as of 26 November 2026. This file covers languages, store listings, the compliance work each
market needs, and the steps that only the Apple Developer account holder can do. First release:
**FaveShare for iPhone** (App Store) and **FaveShare for Mac** (Mac App Store + direct download).

## 0. Where the launch stands (26 Nov 2026)

**Business model (decided 26 Nov 2026):** free for the first month, then $0.99 a month (an
auto-renewable subscription with a one-month free introductory offer). One subscription covers the
iPhone and the Mac: FaveShare is one App Store listing with iOS and macOS platforms ("universal
purchase"). Without a subscription the library stays viewable and shareable; adding favorites
(+, History star, Share Extension, Mac import/new text/clipboard) and syncing (pairing, the sync
coordinator) need it. No server: StoreKit 2 on the device (`LocalPocketKit/Subscription.swift`,
`SubscriptionStoreView` paywall). The Mac is sold through the Mac App Store only for now; the
direct-download build stays unlocked for internal use and is not published.

App Store Connect (team OPENIM CORPORATION LIMITED):
- **FaveShare**, Apple ID 6839469756: iOS and macOS platforms, version 1.0.0 each.
  Mac App Store build bundle ID is `com.localpocket.ios` (same as the iPhone app); the
  direct-download build keeps `com.localpocket.mac`.
- Subscription group "FaveShare" (22622494); subscription "FaveShare Monthly",
  `com.localpocket.faveshare.monthly` (Apple ID 6839480436): 1 month, $0.99 (Apple's equivalents
  elsewhere), 174 regions (not France), free first month for new subscribers, English display
  name and description, review notes and paywall screenshot
  (`release/app-store/ios/subscription-review-paywall.png`). Family Sharing off. The product
  loads from Apple's sandbox (checked by `SubscriptionUITests`).
- "FaveShare for Mac" (6839469918) is left over from before the universal purchase; it can be
  removed in App Information (not undoable, so left for the account holder).
- Account: agreements, tax, bank, EU trader status active. App Group registered on all IDs.
- Both platforms: English page (text, screenshots, URLs to https://faveshare.wiseengage.ai), App Privacy "Data Not Collected", encryption answered (§6), China AIGC: No,
  China Security Assessment: No (account holder's decision, 2026-11-26).
- App price Free (the subscription is the only charge), available in 174 countries or regions:
  everything except France (§6), China mainland included.
- Build 1.0.0 (3) (branch `release-1.0`: subscription, Teams, QR joining, device model names,
  the new design) is uploaded for iOS and macOS (both bundle ID `com.localpocket.ios`) and
  attached to both versions. Builds 1 and 2 must not be used.
- Both versions: App Review contact saved, "Sign-in required" off, review notes explain no
  account, the subscription and how to test sync. "What's New" must stay empty on a first version
  (App Store Connect refuses to save otherwise).
- App Information: subtitle, category Productivity (secondary Utilities), content rights "no
  third-party content", age rating 4+.
- Store text in all 27 locales on both platforms (from `release/app-store/{ios,mac}/metadata`,
  built by `scripts/store_metadata.py`, which appends the subscription paragraph from
  `release/app-store/subscription_paragraph.json` with the Terms of Use and Privacy links).
  Screenshots: en-US, ja, ko, zh-Hans; other locales fall back to en-US.
- **Submitted for review 26 Nov 2026** (Waiting for Review): iOS = app 1.0.0 (3) + FaveShare
  Monthly + subscription group; macOS = app 1.0.0 (3). Release: iOS automatic after approval,
  Mac manual (release it in App Store Connect once approved).
- Store screenshots and description still show the pre-redesign look and don't mention Team
  sharing; update them with the next version.

Waiting on the account holder:
- A test purchase in TestFlight (internal group "FaveShare team"; build 3 is in it; TestFlight
  purchases are free and renew about daily). Builds installed from Xcode ask for a Sandbox Apple
  Account instead; none exists.
- ICP: if App Store Connect asks for a filing number for China mainland at submission (§5).

## 1. Languages (done in the apps)

21 languages, in both apps, the iPhone Share Extension, the permission prompts and the App Store text:

| | | | |
|---|---|---|---|
| English (en) | 简体中文 (zh-Hans) | 繁體中文 (zh-Hant) | 日本語 (ja) |
| 한국어 (ko) | Deutsch (de) | Español (es) | Français (fr) |
| Italiano (it) | Nederlands (nl) | Polski (pl) | Português (Brasil) (pt-BR) |
| Русский (ru) | Українська (uk) | Türkçe (tr) | العربية (ar, right-to-left) |
| हिन्दी (hi) | Bahasa Indonesia (id) | Bahasa Melayu (ms) | ไทย (th) |
| Tiếng Việt (vi) | | | |

**Automatic:** on first launch the app follows the device's preferred languages (iOS/macOS pick the
best match from `CFBundleLocalizations`; e.g. es-MX → Español, pt-PT → Português, fr-CA → Français,
zh-HK → 繁體中文). A language FaveShare doesn't ship falls back to English.
**Manual:** Settings › Language on Mac and iPhone (22 choices: "Follow system" plus the 21 languages,
each in its own name). The system per-app setting (iOS Settings › FaveShare › Language, macOS
Language & Region › Applications) sets the same thing. A change applies after a restart.

Code: `LocalPocketKit/AppLanguage.swift` (choices, matching), `CFBundleLocalizations` in the three
Info.plists and `apple/iOS/project.yml`, the five `.xcstrings` catalogs.

**Updating translations** after strings change:
`python3 scripts/l10n_merge.py --extract <dir>` → translate per `docs/translation-brief.md` →
`python3 scripts/l10n_check.py <dir> <lang>` → `python3 scripts/l10n_merge.py <dir>`.

**Quality:** the 18 new languages are machine translations that passed automatic checks
(placeholders, bold markers, line breaks, brand name, store length limits) and a visual check in
Japanese, German and Arabic. **Before launch, have a native speaker review at least the store text
and the onboarding/Devices screens for each language you market in.** The translators flagged their
uncertain terms (e.g. "Quick panel", "Unsorted", "Login Items"); counts are phrased as
"Label: N" because the catalogs have no plural variants yet.

## 2. Channels

| Channel | Product | Covers | Status |
|---|---|---|---|
| App Store (iOS) | FaveShare for iPhone, `com.localpocket.ios` | All 175 storefronts incl. China mainland, Hong Kong, Macau, Taiwan | Metadata ready; needs listing, screenshots, review |
| Mac App Store | FaveShare (macOS platform of the same listing), bundle ID `com.localpocket.ios` (AppStore scheme, sandboxed) | All storefronts except France | Build 2 with the subscription |
| Direct download | FaveShare for Mac (Direct scheme, `com.localpocket.mac`, full file access) | Not published for now (no in-app purchase outside the App Store) | Notarized build kept for internal use |
| TestFlight | Both | Beta testers, before release | Optional, recommended |

**Android (30 Nov 2026):** FaveShare for Android on Google Play (`com.localpocket.android`) is
completely free, with no in-app purchase (no Play Billing, no BILLING permission, so no
"In-app purchases" label), like FaveShare for Windows. In the Play Console: price Free, no
subscription product needed (an existing "FaveShare Monthly" can be deactivated), the app-access
note for reviewers no longer needs a review code. Release bundle: `scripts/build-android-release.sh`
→ 1.1.0 (17) (versionCode 15 was the last paid build in review, 16 an unpublished sideload APK).
The iPhone and Mac apps keep the App Store subscription.

Not applicable to this release: the China Android stores (Huawei AppGallery, Xiaomi,
OPPO, vivo, Tencent MyApp, Honor), the Microsoft Store and the Mac/Windows stores in China. There is
no Android or Windows app yet (PRD: later). When Android ships, China needs a separate pass: each
store's developer account, a software copyright certificate (软著) and the App filing number.

The iPhone and Mac App Store apps are **one App Store listing** (universal purchase), so one
subscription covers both. Metadata for both is in `release/app-store/{ios,mac}/metadata/<locale>/`, laid out for
`fastlane deliver`; it can also be pasted by hand.

## 3. Store listing text (ready)

27 App Store Connect locales × 2 apps: name, subtitle, promotional text, keywords, description,
release notes. Locales without their own file reuse the nearest language: en-GB/en-AU/en-CA ← en-US,
es-MX ← es, fr-CA ← fr, pt-PT ← pt-BR. Brand names are kept out of keywords (App Review 2.3.7).

Still needed for each listing (not in the repo):
- **Privacy Policy URL** and **Support URL** (required). The pages exist (`website/privacy.html`,
  `website/support.html`, plus zh-hans/zh-hant); they need to be hosted on the final domain.
- **Screenshots**: iPhone 6.9" (required), Mac (required). Localized screenshots per language are
  optional; at minimum do English, Simplified Chinese, Japanese and Korean. `-LPMock YES` and the
  Mac `-LPSnapshotDir` mode render clean demo data in any language.
- Category (Productivity) and copyright line. Both apps already have full icon sets.

## 4. Answers for App Store Connect (both apps)

| Question | Answer | Why |
|---|---|---|
| App Privacy ("nutrition label") | **Data Not Collected** | No account, no server, no analytics; sync is device to device. Privacy manifests (`PrivacyInfo.xcprivacy`) added to the Mac app, iPhone app and Share Extension, declaring no tracking and the required-reason APIs used (UserDefaults CA92.1, file timestamps C617.1/3B52.1, disk space E174.1, Mac uptime 35F9.1). |
| Age rating | Expected **4+**: no objectionable content, no user-to-user public sharing, no web access, no location sharing | Answer the current questionnaire including the descriptors added on 16 Nov 2026. |
| Export compliance (encryption) | **Standard algorithms, not offered in France → no documents; `ITSAppUsesNonExemptEncryption = NO`** — see §6 | Filed in App Store Connect on 26 Nov 2026 for the Mac app; the iPhone app gets the same answers. |
| Content rights | No third-party content | |
| Sign-in for App Review | Not needed; add review notes | Explain that sync needs a second device on the same Wi-Fi, give the group-password flow, attach a short screen recording of Mac ↔ iPhone sync. Reviewers often reject LAN-only features they can't reproduce. |

## 5. Market-specific requirements

**China mainland (one App Store storefront for every province, municipality and autonomous region;
there is no per-province listing):**
- **ICP filing number (App 备案).** Apple's App Store Connect help says MIIT requires it for *some*
  apps, entered under App Information and shown on the product page; in practice Apple has blocked
  China mainland availability for many apps without one since 2024. FaveShare has no servers and no
  internet traffic, which is the strongest argument that it's out of scope, but **submit first and
  see whether App Store Connect lets you select China mainland without the number**. If it doesn't,
  the filing is made through a mainland access provider (e.g. Alibaba Cloud or Tencent Cloud App
  备案) by a **mainland China entity or a mainland individual with a Chinese ID**, and the
  Simplified Chinese name/description must match the filing. A Hong Kong or other non-mainland
  company can't file itself.
- **China mainland compliance declarations** (App Store Connect › Compliance): declare whether the
  app offers regulated features. FaveShare: no AI-generated content, no public information service
  needing a security assessment. Apple's deadline for existing apps is 31 January 2027; new apps
  declare at submission.
- **State Council Decree No. 810** tax reporting applies only if Apple treats the developer as a
  Chinese developer; App Store Connect shows a banner under Business if it wants a Unified Social
  Credit Identifier and DUNS number.
- **PIPL:** the Simplified Chinese privacy policy exists on the website; keep it hosted and linked.
- Use the Simplified Chinese name "FaveShare" consistently (filing, listing, app).

**Hong Kong, Macau, Taiwan:** separate storefronts with no ICP requirement; they get the zh-Hant
listing (Taiwan wording) and the English one.

**European Union (27 countries):** declare **DSA trader status** (App Store Connect › Business). As a
trader, the address, phone and email are shown publicly on the EU product pages; apps without a
verified status are not available in the EU. Verification can take weeks — start now.
GDPR: nothing collected, but the privacy policy must say so and name a contact.

**France:** not offered for now. Offering FaveShare in France needs a French encryption declaration
(ANSSI) uploaded as App Encryption Documentation, `ITSAppUsesNonExemptEncryption = YES` and the
compliance code Apple issues (`ITSEncryptionExportComplianceCode`). Until then, untick France under
Pricing and Availability.

**South Korea, Japan:** no extra filing for a free app. Japan's and Korea's payment rules matter only
with in-app purchases.

**United States:** some states have app age-assurance laws; check App Store Connect for any
age-range declarations Apple asks for at submission.

**Russia:** App Store payments there are suspended (paid apps can't be sold); a free app can be
listed. Whether to list there is a business decision.

**India, Indonesia, Turkey, Brazil, Saudi Arabia and others:** Apple handles sales taxes; nothing
extra for a free app.

## 6. Decisions for the account holder

1. **Encryption — settled 26 Nov 2026.** FaveShare encrypts sync between the user's own devices
   with standard algorithms only (SPAKE2, Noise XX with X25519 and ChaCha20-Poly1305, see
   `docs/protocol.md`). In App Store Connect's App Encryption Documentation the answers are: standard
   algorithms → yes; proprietary → no; available in France → **no**. Apple then requires no documents
   and says to declare `ITSAppUsesNonExemptEncryption = NO`, which both apps now do. (An upload with
   YES and no approved documentation is rejected with error 90592.) To add France later: answer yes,
   upload the French declaration, set the key to YES and add the issued
   `ITSEncryptionExportComplianceCode` to both Info.plists.
2. **Price:** free, paid, or free with in-app purchase. Paid needs the Paid Apps agreement, tax
   forms and banking first.
3. **Storefronts:** all 175, or exclude some (e.g. Russia). China mainland depends on §5.
4. **Domain** for the website, privacy policy, support page and the direct Mac download.

## 7. Launch checklist (account holder)

Accounts and legal
- [ ] Apple Developer Program active for OPENIM CORPORATION LIMITED (team S44ANBLMF9); Account Holder
      has accepted the latest agreements.
- [ ] Paid Apps agreement, tax forms, banking (only for a paid app or in-app purchase).
- [ ] DSA trader status submitted and verified.
- [ ] China: ICP filing if asked at submission (§5). Compliance declarations done (AIGC No, Security Assessment No).
- [ ] Encryption classification decided (§6).

Website
- [ ] Host `website/` on the final domain over HTTPS; privacy and support pages live in English,
      简体 and 繁體.
- [ ] Direct-download Mac build linked from `download.html`.

Builds
- [ ] App Group `group.com.localpocket.shared` enabled for the iPhone app and Share Extension
      (needed so shared items reach the app; see the device-install notes).
- [ ] Version 1.0.0 (both projects are 0.1.0 now) and build numbers set.
- [ ] iPhone: Archive (Release) → upload to App Store Connect.
- [ ] Mac App Store: Archive `LocalPocketMac-AppStore` → upload.
- [ ] Mac direct: Archive `LocalPocketMac-Direct` → Developer ID sign → `xcrun notarytool submit`
      → `xcrun stapler staple` → DMG.
- [ ] Release-QA items still open in `docs/release-status.md` (real-device Wi-Fi sync, WeChat/
      WhatsApp/Telegram share on a phone, external security review).

App Store Connect (each app)
- [ ] Create the app record (bundle ID, SKU, primary language English (U.S.)).
- [ ] Add the 27 localizations and paste/upload `release/app-store/<platform>/metadata/`.
- [ ] Screenshots, icon, privacy/support URLs, category, age rating, privacy label, review notes.
- [ ] Pricing and availability (storefronts).
- [ ] TestFlight round, then Submit for Review; release manually so both apps go live together.
