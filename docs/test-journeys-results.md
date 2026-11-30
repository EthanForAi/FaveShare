# User journey results

Results of running [test-journeys.md](test-journeys.md) by hand-like clicking and tapping (run mode **Agent**).

## Run 1 · 30 November 2026 · branch share-to-mac (uncommitted 1.2.0 work)

Setup: iPhone app Debug build in a new simulator "QA iPhone" (iPhone 17 Pro, iOS 26.4), real core, `-LPSubscription active`, English. Mac app Debug build re-signed as `com.localpocket.mac.e2e` (own settings), `-LPDataDir` in a scratch folder, `-LPPrivatePasteboard YES`, `-LPDeviceName "QA Mac"`.

### J-02 Wen starts on the iPhone

| Step | Expected | Actual | Result |
|---|---|---|---|
| 1 | Welcome with Add my device, Invite to shared group, Ask to join, This is my first device; no Scan a code | As expected | PASS |
| 2 | No password; "Your group is ready"; empty Favorites "No favorites here" | As expected (name "Wen" typed) | PASS |
| 3 | Note saved; toast; chips "All 1", "Unsorted 1" | "Saved to Favorites"; chips update. First try saved "Swim class Tu": Save was tapped while the test tool was still typing (the field binds straight to `@State`, no debounce); at human speed the full text is saved | PASS |
| 4 | Link saved; Links filter shows only it | "example.com/recipe" is saved as `https://example.com/recipe`; filter works | PASS |
| 5 | Search "goggles" finds the note | As expected (case-insensitive) | PASS |
| 6 | Edit title | Title "Swim class" and note "Leo's lesson" saved; toast "Saved on all your devices" (see F1) | PASS |
| 7 | Pin | Pinned from the detail screen; toast "Pinned on all your devices" (see F1) | PASS |
| 8 | Share sheet | The system share sheet opens with the note's text | PASS |
| 9 | Force-quit and reopen keeps everything | Same 2 favorites, no onboarding | PASS |

J-09 on one device (part): delete › confirm › toast with **Undo** › Undo brings it back (PASS); Settings › Recently Deleted › **Restore** (PASS, toast "Restored on all your devices"); swipe › **Delete now** › "Delete … for good? This can't be undone." › **Delete on all devices** → "Nothing deleted in the last 30 days." (PASS).

### J-06 Wen invites Anna; Team vs Only me (two simulators: QA iPhone = Wen, QA Anna iPhone = Anna)

| Step | Expected | Actual | Result |
|---|---|---|---|
| 1 | Wen: Devices › Invite next to Anna's phone; sheet with a number | Anna's phone listed as "iPhone 17 · Code 7873" (Bonjour name is the model, see O9); Invite opens "Waiting for iPhone 17…" with a number | PASS |
| 2 | Anna: prompt with the same number, Team list, name field | "QA iPhone invites you to join their shared group", "Team: Wen", same number, "Your name in the team" | PASS |
| 3 | Accept → both confirm | Anna: "You joined Wen's shared group"; Wen: "… joined your shared group"; Devices on both list each other under Shared group | PASS |
| 4 | Anna sees none of Wen's Only me favorites | Anna: "All 0" while Wen has 4 | PASS |
| 5 | Wen makes "Family recipes", Share with team, adds a recipe → Anna sees it | Long-press chip › Share with team; Anna gets the collection and recipe within seconds | PASS |
| 6 | Anna adds to it → Wen sees it, "by Anna" | Wen's detail: "Today 1:43 PM by Anna", "With your team" | PASS |
| 8 | Wen: Make Only me → Anna loses the collection | Confirmation "Stop sharing … Teammates' devices remove it and its favorites, including ones they added"; Anna "All 0"; Wen keeps both recipes | PASS |
| 9 | Wen sees "Remove Anna…", no per-device Remove | As expected | PASS |
| extra | Anna saves a private (Unsorted) note while in the team | It never reaches Wen (Wen still 4) | PASS (but see F3) |

### J-08 The same note edited on two devices (teammates, Team collection)

| Step | Expected | Actual | Result |
|---|---|---|---|
| 1 | Anna off Wi-Fi | Settings › Developer › "This iPhone on Wi-Fi" off; pill "Off Wi-Fi"; Wen's detail shows Anna "Offline · catches up when it is back" | PASS |
| 2 | Both edit the soup recipe | Anna: "…, 2 onions"; Wen: "…, 3 carrots" | PASS |
| 3 | Back on Wi-Fi: both show the conflict with both versions | Within ~8 s: Anna's row "Pick a version"; Wen's detail "Edited on both devices · Both versions are safe" with both device names and times, Keep this one ×2, Keep both | PASS |
| 4 | Keep Anna's version on Wen → both clean | Toast "Version kept on all your devices"; both show "2 onions", conflict gone on Anna within a second | PASS |

### J-13 Removing a teammate (part)

| Step | Expected | Actual | Result |
|---|---|---|---|
| 5 | Wen: Remove Anna… → her devices leave; she keeps her own favorites | Confirmation "Remove Anna and all their devices? … What they already have stays on their devices."; Wen's list empties within 6 s | PASS on Wen |
| 5b | Anna sees she was removed and still sees her favorites | Anna's phone jumps to the **first-run welcome screen** with no note; her private note is hidden until she taps This is my first device › Create group, then it is back | **FAIL (F2)** |
| 5c | Wen invites Anna again; Anna declines | "iPhone 17 said no this time" on Wen; Anna stays in her own group | PASS |
| 5d | Re-invite after removal works | New number (80), joined again | PASS |

### Not run in this pass

- **Mac journeys (J-01, J-03, J-04, J-05, J-09 on Mac, J-10, J-11, J-12):** computer-use access to the Mac test copy (`com.localpocket.mac.e2e`, `~/Applications/FaveShare QA.app`) was denied three times.
- **J-11 Send to …** (needs a Mac or PC as the target), **J-14 subscription**, **J-15–J-18**.

### Fixes (owner said "fix them", 30 November 2026)

| # | Fix | Where |
|---|---|---|
| F1 | Delete, pin, edit and restore wording count only this person's other devices. None: button **Delete**, body "It is in Recently Deleted for 30 days.", toasts "Moved to Recently Deleted", "Pinned", "Saved", "Restored". One: "Delete on both" / "Deleted on both devices". Two or more: "Delete on all devices" / "Deleted on all your devices". All texts reuse existing translations (the four iPhone toasts copied from the Mac catalog, 20 languages each). | iPhone `AppModel.myOtherDevices`, `onMyDevices`, `delete`, `setPinned`; `PeerWording.deleteMessage`/`deleteButton`; `FavoriteDetailView`, `FavoritesView`, `SettingsView` |
| F2 | A device that was only in someone's shared group and drops out of every group without its user tapping Leave / Stop syncing gets the **removed** start screen ("This iPhone/Mac was removed from its group. Favorites saved here stay on this iPhone/Mac."), also after a relaunch; the note clears once it is in a group again. Leaving on purpose still shows the plain welcome. No core change: leaving a shared group with no own devices still means "no group" (`invites.rs::leaving_changes_the_secret_too`). | iPhone `AppModel.reloadGroup`, `start`, `leaveSharedGroup`, `stopSyncing`, `DevicesView`; Mac `DevicesModel.refresh`/`noteRemovalFromShared`/`leaveSharedGroup`/`leaveGroup`, `DevicesScreen`, `MacWelcome` |
| F3 | "Saved. On its way to your …" names only one of this person's own devices; with only teammates it says "Saved to Favorites". Same rule on the Mac (`SyncStatusModel.myOtherDevices`, `myKindName`, `myDeviceReachable` for the saved and delete wording). | iPhone `AppModel.savedMessage`, `otherDeviceName`; Mac `SyncStatusModel` |

Verification:

- Unit tests: iPhone 212/212 (199 before + 13 new), Mac 280/280 (275 + 5 new). The first iPhone run caught a race in the F2 fix (an overlapping membersChanged reload took the user's own Leave for a removal and saved the note); fixed by comparing with the state right before each reload writes and using up the "leaving on purpose" flag in that reload (both apps), with a relaunch check added to the test.
- Re-run on the simulators (rebuilt app; Anna's phone reinstalled, so team-only again): Anna's private note → "Saved to Favorites" (F3 PASS); Anna's delete sheet → "It is in Recently Deleted for 30 days." with **Delete** (F1 PASS); Wen removes Anna → Anna's start screen shows "This iPhone was removed from its group. Favorites saved here stay on this iPhone.", also after a force-quit and reopen (F2 PASS). The Mac side of F2/F3 is covered by unit tests only (Mac UI access still not granted).

Tests: `apple/iOS/LocalPocketiOSTests/OwnDevicesAndRemovalTests.swift` (13), `apple/Mac/LocalPocketMacTests/TeammateWordingAndRemovalTests.swift` (5), and the updated `AndroidWindowsPeerTests.testDeleteConfirmation` (iPhone).


### Fix F4 (owner said "fix F4", 30 November 2026)

| Where | Change |
|---|---|
| Core `lp-node/src/status.rs` | `delivery` ("Where it lives") and `delivery_states` (row badges) list only the devices that receive the favorite, by the same rule sessions use when sending (`People::may_see`): my own devices get everything, a teammate only Team favorites. A member's `pending_changes` and `sync_status().pending_changes` count only the changes a session would actually send to that member (`lp_sync::merge::outgoing`), so a teammate is never "waiting for" my Only me changes. One change for all four apps. |
| iPhone `DevicesView` | The status card names one of my own devices first; a teammate's device reads "Anna's iPhone is nearby. Team collections sync in a moment, encrypted." (new string, 20 languages) instead of "Your …". |
| Mac `SyncStatusModel.menuTitle`, `HistoryScreen` | With only teammates' devices: "Up to date" / "Syncing with …" / "… away" instead of "Up to date with your iPhone"; History's "send it to your …" names only my own devices. |

Tests: core `tests/delivery_scope.rs` (2; both fail with the fix switched off), iPhone `OwnDevicesAndRemovalTests` +3, Mac `TeammateWordingAndRemovalTests` +1. Suites: Rust 1,986/1,986, iPhone 215/215, Mac 281/281, Kotlin core 30/30 and shared 97/97 (real core rebuilt).

Re-run on the simulators: Anna's private note → badge "Only here", detail "Sync: Only here" with no teammate line; Wen's Only me items → "Only here", Team recipes → "Synced"; Wen's Devices card "QA Anna iPhone is nearby. Team collections sync…", Anna "Nearby · up to date" (no phantom "sending 5 changes"); Anna's card likewise for Wen's phone. PASS.

### Findings

| # | Where | What a person sees | Why | Severity |
|---|---|---|---|---|
| F1 | iPhone delete confirmation and toast, `Shared/Components.swift:410` and `:480`, `App/AppModel.swift:696` | On an iPhone with **no other device**, deleting says "It leaves your iPhone and your Mac", the button reads **Delete on both** and the toast "Deleted on both devices". With 3+ devices the body says "all your devices" but the button still says **Delete on both**. | `deleteMessage` falls back to the Mac text when `hasOthers` is false; the button and toast are fixed strings. | Wording (needs the owner's say on new text) |
| F2 | iPhone, a teammate removed by another person: `App/AppModel.swift:559` (`reloadGroup`), core `status.rs:147` (`in_group`) | Anna joined only a shared group (no My devices of her own). When Wen removes her, the shared group is forgotten, `in_group` becomes false, and the app shows the **first-run welcome screen** with no explanation. Her own favorites are still on the phone but hidden behind onboarding until she taps This is my first device and creates a group. The confirmation Wen saw promised "What they already have stays on their devices"; Anna is never told she was removed. | A device in no group at all is treated like a new install; removal from the shared group is not told apart from "left" (`removedFromGroup` covers My devices only). | Bug (UX; needs the owner's say on what Anna should see) |
| F3 | iPhone saved toast, `App/AppModel.swift:681` (`savedMessage`) | Anna saves a private (Unsorted, Only me) note while in Wen's team: toast "Saved. **On its way to your QA iPhone**", naming Wen's phone. The note correctly never goes there. The same happens for Team items ("your QA iPhone" is a teammate's). | `savedMessage` takes the first other member, teammates included, without looking at who will receive the item. | Wording bug, same family as F1 |
| F4 | Core `lp-node/src/status.rs:214` (`delivery`) and `:253` (`delivery_states`); seen on the iPhone | Found during the fix re-run. An **Only me** favorite's detail lists a teammate's device under "Where it lives" ("QA iPhone · Up to date" on Anna's private note) and its row badge says "Synced" instead of "Only here"; the item never goes there (checked: Wen's list does not have it). Same family on Wen's Devices screen: "Your QA Anna iPhone is nearby" and "sending 5 changes" to Anna. | Delivery lines and badges are built from every other member, without checking whether the favorite is Only me or in a Team collection. | Bug (display) — **fixed**, see below |
| O9 | iPhone Devices, nearby list | A nearby iPhone not in your group shows its model ("iPhone 17"), not its name, so two family phones of the same model look alike; codes tell them apart | By design (Bonjour carries the model only) | Observation |
| O10 | iPhone invite prompt | After being removed and invited again, the "Your name in the team" field is empty (the earlier name is not suggested) | — | Observation |
| O1 | iPhone + sheet | "Write a note" uses a `</>` code icon | Design choice? | Observation |
| O2 | iPhone Favorites | While filtered to Links, chips still read "All 3 / Unsorted 3" | Counts ignore the type filter | Observation |
| O3 | iPhone search | The search field capitalises the first letter ("Goggles") | Autocapitalisation not turned off | Observation |
| O4 | iPhone, hardware keyboard | The floating keyboard **Done** button covers the Settings tab | Toolbar placement | Observation |
| O5 | iPhone Undo toast | Undo stays 4.5 s (`AppModel.swift:772`) | — | Observation |
| O6 | iPhone Recently Deleted | Swipe action **Delete now** is blue, not red | Tint | Observation |
| O7 | iPhone Settings › Storage | Sizes read "Zero KB" | `ByteCountFormatter` default | Observation |
| O8 | iPhone launch | On relaunch the status pill shows "Off Wi-Fi" for a moment before "Synced" | Network state not known yet at launch | Observation |
