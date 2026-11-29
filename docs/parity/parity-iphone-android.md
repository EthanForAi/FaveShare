# FaveShare parity audit: iPhone vs Android (release-1.1.1, worktree `parity`)

Read-only. Paths are relative to the worktree root. `A/` means `kotlin/android/src/main/kotlin/com/localpocket/android/`, `I/` means `apple/iOS/LocalPocketiOS/`.

Overall: the Android app is a close port of the iPhone app. Its screens line up nearly one to one with the iPhone screens (same English source keys, same layout and order). Most differences are platform plumbing. The real gaps are a few spots where Android wording still assumes the other device is a Mac.

## Feature table

| Area | iPhone | Android | Gap? | Evidence |
|---|---|---|---|---|
| Tabs | Favorites / History / Devices / Settings | same 4 tabs | No | `A/ui/Root.kt:108-111` |
| Onboarding | welcome, create group, Add my device, Ask to join, name, "You are in" | same steps and strings | No | `I/Features/Onboarding/OnboardingFlow.swift`, `A/ui/Onboarding.kt` |
| Manual address (Bonjour blocked) | Devices › "Not connecting? Enter the Mac's address" | same | No (wording says "Mac" on both) | `I/Features/Devices/DevicesView.swift:88`, `A/ui/Devices.kt:100,264` |
| Favorites list: search, type filter, collection chips, Unsorted, pull to sync, pin/delete swipes | yes | yes, same query and 150 ms debounce | No | `I/Features/Favorites/FavoritesView.swift:25-80`, `A/ui/Favorites.kt:63-140` |
| Sort | pinned first (core order), no sort control | same | No (neither side has one) | same files |
| Sync pill: "everyone away" label | names the device kind (`PeerWording.awayLabel`: "Mac away", "Devices away", "%@ away") | always "Mac away" | **Yes** | `I/Features/Favorites/FavoritesView.swift:293`, `I/Shared/Components.swift:400-406` vs `A/ui/Favorites.kt:226` |
| Add: paste | PasteButton (image, url, text, file URL) | reads clipboard (text, image, file URI) | No | `I/Features/Add/AddSheet.swift:25`, `A/ui/Add.kt:40-44`, `A/platform/Clipboard.kt:17-94` |
| Add: photos/videos, files, note, link | PhotosPicker (20), fileImporter, composer | photo picker, file picker, composer | No | `AddSheet.swift:34-51`, `A/ui/Add.kt:45-53` |
| Add: camera | none | none | No (neither) | n/a |
| Add: Reminders import | "Reminders, import lists" | none | Platform-specific | `AddSheet.swift:55-70`, `I/Features/Add/RemindersImportView.swift` |
| Add-sheet hint | "In WeChat, Photos or Files you can also tap Share…" | same text; "Photos"/"Files" are iPhone app names | **Wording** | `A/ui/Add.kt:54` (no Android override in AndroidStrings) |
| Detail: preview, open/play, download, keep offline, collection, Only me/Team, where it lives, notes and tags shown, conflict picker, copy, share | yes | yes (plus "Open in another app" for documents) | No | `I/Features/Favorites/FavoriteDetailView.swift`, `A/ui/Detail.kt` |
| Edit: title, body (text kinds), notes | yes | identical | No (tags shown but not editable on either side) | `FavoriteDetailView.swift:428-475`, `A/ui/Detail.kt:378-406` |
| Delete confirmation body | kind-aware (`PeerWording.deleteMessage`) | generic Android override ("this phone and your other devices") | Minor | `I/Shared/Components.swift:477`, `A/ui/Components.kt:428` |
| Collections: new (starts Only me), long-press to share with team or make Only me | yes | yes | No (rename and delete exist on neither side) | `FavoritesView.swift:91-150`, `A/ui/Favorites.kt:100-149` |
| Recently Deleted: restore, delete now | yes | yes | No | `I/Features/Settings/SettingsView.swift:150-185`, `A/ui/Settings.kt:287-314` |
| History: clips, pin, star to Favorites, search, clear, paste, pictures from other devices (download, late preview) | yes | yes (ClipPictures state holder) | No | `I/Features/History/HistoryView.swift`, `A/ui/History.kt`, `kotlin/shared/.../state/ClipPictures.kt` |
| Check clipboard on open | yes | yes (Android override text) | No | `SettingsView.swift:23`, `A/ui/Settings.kt:58` |
| Devices: status card, rename this device, generic-name nudge, remove device, remove person (whole person), leave shared group, stop syncing | yes | yes | No | `DevicesView.swift:26-307`, `A/ui/Devices.kt:64-216` |
| Invites: Add my device, Invite to shared group, Ask to join, number check, leave warning | yes | yes (`leaveWarning` ported) | No | `I/Features/Devices/NearbyInvite.swift`, `A/ui/Devices.kt:380-481` |
| Local Network denied banner | yes | n/a (NSD needs no permission) | Platform-specific | `DevicesView.swift:38-39` |
| Sync gate: Wi-Fi only, paused when not subscribed | yes | yes (UNMETERED, `syncEntitled`) | No | `A/platform/Background.kt`, `A/FaveApp.kt:92` |
| Background | beginBackgroundTask + BGAppRefresh | WorkManager finish job + 15-min periodic job, no foreground service | No (equivalent) | `I/App/AppModel.swift:231,262`, `A/platform/Background.kt` |
| Settings: language (21 languages, follow system), clipboard, keep downloaded files, auto-download size, storage report, clean up, Recently Deleted, version, privacy note | yes | yes | No | `SettingsView.swift`, `A/ui/Settings.kt:37-95` |
| Appearance setting | follows system | follows system | No (neither side has a picker) | `A/ui/Root.kt:53` |
| Export | none | none | No (neither) | n/a |
| Subscription: status, start free month, manage, restore, paywall, terms and privacy links | StoreKit (SubscriptionStoreView) | Play Billing, same rows | No | `I/Features/Subscription/PaywallView.swift:38-39`, `A/ui/Settings.kt:156-255` |
| Reviewer code | none | "Have a review code?" | Platform-specific (Play review) | `A/ui/Settings.kt:178-208` |
| Paid gates (add, sync, invites) | `requirePaid` on add, devices, onboarding, history | same places, plus a check on composer save | No | grep `requirePaid` |
| Share-in: accepted types | text, URL (1), images (20), movies (10), files (20) | SEND / SEND_MULTIPLE of any MIME type | No (Android accepts more) | `apple/iOS/ShareExtension/Info.plist:51-65`, `kotlin/android/src/main/AndroidManifest.xml` |
| Share-in: subscription check | StoreKit refresh, then App Group entitlement fallback | `allowsPaidFeatures` (Checking counts as allowed) | No | `ShareViewController.swift:156,184-192`, `A/ShareActivity.kt:122`, `kotlin/shared/.../state/AppStates.kt:379` |
| Share-in: text that also contains a link | Safari's separate URL item wins and page text is dropped; link title = host | EXTRA_TEXT saved as a Link only when the whole text is one URL; "Title https://…" is saved as Text; title = EXTRA_SUBJECT | **Minor** | `ShareViewController.swift:86,101-104`, `A/ShareActivity.kt:64`, `A/model/Helpers.kt:18-28` |
| Share-in footer | "It syncs to your Mac the next time…" | same text, Android English override is unchanged | **Wording** | `A/ShareActivity.kt:165`, AndroidStrings en line 21 |
| Share-out: copy, share, "you press send" note | yes | yes (FileProvider) | No | `FavoriteDetailView.swift:298-411`, `A/ui/Detail.kt:340-372` |
| Fallback name for the other device | `otherDeviceName()` | falls back to "Mac" | Minor | `A/model/AppModel.kt:422` |
| Notifications | none | none (no POST_NOTIFICATIONS) | No | Manifest |
| Widgets | none | none | No | n/a |
| Deep links / URL schemes | none | none | No | Manifest; no `onOpenURL` |
| Localisation | 21 languages | same 21 (`locales_config.xml`), Android overrides for "iPhone" wording | No, apart from the wording rows above | `kotlin/android/src/main/res/xml/locales_config.xml`, `A/l10n/AndroidStrings.kt` |
| Accessibility basics | labels on icon buttons (about 25) | contentDescription on icon buttons (about 14); text rows need none | No obvious gap | grep counts |

## Prioritized gaps

1. **[fix-code] Android: the sync pill always says "Mac away".** `A/ui/Favorites.kt:226`. iPhone names the device kind (`I/Shared/Components.swift:400-406`). An Android user whose other device is a Windows PC or another phone sees "Mac away". Fix: port `PeerWording.awayLabel` to Kotlin, ideally in shared code. It should use `groupState.members`: one shared kind gives "%@ away" with the kind's display name, mixed kinds give "Devices away", Mac gives "Mac away". The keys are already in the iPhone catalog (`Localizable.xcstrings`, "Devices away"), so check that the Kotlin export includes them.
2. **[needs-user] "Mac" wording that Android inherits:**
   - Share card: "It syncs to your Mac the next time FaveShare is open on Wi-Fi." (`A/ShareActivity.kt:165`; the English override is identical)
   - Devices: "Not connecting? Enter the Mac's address" and the "Enter the Mac's address" sheet (`A/ui/Devices.kt:100,264`)
   - Fallback device name "Mac" (`A/model/AppModel.kt:422`)

   Each needs new neutral wording ("your other devices", "the other device's address"), translated into 21 languages.
3. **[needs-user] Android Add-sheet hint names iPhone apps:** "In WeChat, Photos or Files you can also tap Share, then FaveShare." (`A/ui/Add.kt:54`). An Android-specific line is needed, for example "Gallery or Files".
4. **[fix-code] Android share-in: text with an embedded link becomes a Text favorite.** `A/ShareActivity.kt:64` together with `TextClassifier.link` (`A/model/Helpers.kt:18-28`). Many Android apps share "Title https://…" in EXTRA_TEXT. iPhone keeps the link (`ShareViewController.swift:86`). Fix: when EXTRA_TEXT holds exactly one http(s) URL plus short surrounding text, save it as a Link with the remaining text as the title. Low priority: it is a choice, not breakage.
5. **[fix-code, minor] Android delete confirmation is generic, not kind-aware.** `A/ui/Components.kt:428` vs `PeerWording.deleteMessage`. Port it together with item 1.
6. **[platform-specific]** Reminders import (iPhone only). An Android equivalent would be Google Keep or Tasks, but neither has a public import API. Android users can already share from Keep into FaveShare, so no action.
7. **[platform-specific]** iPhone Local Network permission banner; Android reviewer code; StoreKit vs Play Billing paywall and links; BGAppRefresh vs WorkManager. All equivalent, no action.
8. **Missing on both sides (not parity gaps; product decisions):** camera capture, export, appearance picker, renaming or deleting collections, editing tags, widgets, notifications, deep links.
