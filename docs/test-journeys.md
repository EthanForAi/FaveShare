# FaveShare user journeys (end to end, like a real person)

Version 0.1 · 30 November 2026 · Draft

A user journey is one person doing one real job from start to finish (setting up, saving, sharing, fixing a mistake), on the real core with fresh data, by clicking and tapping only. Each step is something a person does, and each check is something a person can see on the screen.

This file adds to the existing test documents:

- [test-cases.md](test-cases.md) is generated from the test code (`scripts/test_catalog.py`). Each row in it is one automated test, and most test one screen.
- [test-plan-cross-platform.md](test-plan-cross-platform.md) covers the protocol, pair by pair across platforms. Most of it is run on the core, without the screens.
- This file is the order a person goes through the screens in. A journey passes only when every check passes on the screen.

## 0. How to read and run

- **ID** `J-nn`. In the step tables, **Does** is the person's action with the exact English button text, and **Check** is what must show on screen at that point. A check like "≤ 5 s" is the longest wait allowed on a quiet LAN.
- **Run modes**
  - **UI-1**: one app, driven by a script (XCUITest on the Mac or iPhone simulator; Compose UI tests on Android/Windows), on the real core with fresh data. Any other device is left out or played by the demo core.
  - **UI-2**: this app is driven by a script; the other device is a real app run by its debug agent (`E2EAgent` on iPhone, the Mac self-test `-LPSelfTestRole e2e`, `scripts/xp/conductor.py`), which reports what it shows.
  - **Agent**: Claude plays the person. It clicks through the Mac test app with computer use and taps through the iPhone simulator, follows the steps, and takes a screenshot at every check. Used for two-device journeys and for anything a script reaches badly.
  - **Device**: the owner's real Mac and iPhones on one Wi-Fi. Only for what needs real hardware: the local network permission, a real App Store purchase, real other apps (WeChat, Photos on a phone).
- **Default starting state**
  - **iPhone:** debug build in the simulator, `-LPFreshData YES` (empty library, secrets in memory).
  - **Mac:** debug test copy with its own app ID (`com.localpocket.mac.e2e`, so it never shares settings with the installed FaveShare), `-LPDataDir <scratch>` (secrets in a file, no Keychain) and `-LPPrivatePasteboard YES` (never touches the real clipboard).
  - Subscription unlocked (a debug build) unless the journey says otherwise; English.
- **Safety:** test copies see the owner's real devices nearby over Bonjour. A journey only ever invites, accepts or removes devices whose names start with **QA** (the test copies get `-LPDeviceName "QA …"`). It never touches the owner's real devices.
- **Results:** every run writes one row per check (journey, step, expected, actual, PASS/FAIL, screenshot path) to `docs/test-journeys-results.md`.

## 1. People, devices and test data

| Person | Devices (test name) | Role |
|---|---|---|
| Wen | QA Mac (Mac test copy), QA iPhone (simulator "QA iPhone") | Sets up FaveShare, owns the group |
| Anna | QA Anna iPhone (second simulator) | Wen's partner, joins as a teammate |
| Leo | QA Leo iPhone (third simulator) | Wen's son, asks to join |

Test files (to add as `testdata/journeys/`): `pickup-note.txt` (short text), `wifi.txt` (Chinese + emoji text, "奶奶家 Wi-Fi 🌻 sunflower2024"), `recipe.pdf` (1 MB), `beach.jpg` (3 MB), `screenshot.png`, `IMG_0042.heic`, `school-play.mov` (30 MB, larger than the phone's 20 MB auto-download), `long-note.txt` (50 KB), and `library-2000/` (a library seeded with 2,000 favorites for J-17).

## 2. Journey list

P1 = run before every release. "Covered today" lists the existing tests (IDs from test-cases.md) that check pieces of the journey one screen at a time.

| ID | Journey | Devices | Run | Pri | Covered today |
|---|---|---|---|---|---|
| J-01 | Wen starts on the Mac | QA Mac | UI-1, Agent | P1 | 14.13 (Create group only) |
| J-02 | Wen starts on the iPhone | QA iPhone | UI-1, Agent | P1 | 16.31, 16.27 |
| J-03 | Wen adds his iPhone to his Mac | QA Mac + QA iPhone | UI-2, Agent | P1 | 14.2, 16.2 (demo core) |
| J-04 | Saving and finding things on the Mac | QA Mac | UI-1, Agent | P1 | 14.16, 14.19 (selection only) |
| J-05 | Everyday use on the iPhone with the Mac nearby | QA iPhone + QA Mac | UI-2, Agent | P1 | 16.25, 16.26 |
| J-06 | Wen invites Anna; Team vs Only me | QA iPhone + QA Anna iPhone + QA Mac | Agent | P1 | 14.1, 16.1, 16.6 (demo core) |
| J-07 | Leo asks to join; Anna adds her second device | QA Leo iPhone, QA Mac | Agent | P2 | 14.9, 14.10, 16.22, 16.30 |
| J-08 | The same note edited on two devices | QA Mac + QA iPhone | UI-2, Agent | P1 | core only |
| J-09 | Delete, undo, restore, delete for good | QA Mac + QA iPhone | UI-2, Agent | P1 | none in UI |
| J-10 | Clipboard History | QA Mac + QA iPhone | Agent, Device | P2 | 16.29, 14.19 |
| J-11 | Send to … from the iPhone share sheet | QA iPhone + QA Mac | Agent, Device | P1 | none in UI |
| J-12 | Import from Apple Notes and Reminders | QA Mac, QA iPhone | Agent, Device | P2 | 16.28 |
| J-13 | Renaming, removing and leaving | QA Mac + QA iPhone (+ Anna) | Agent | P1 | 14.8, 14.15, 16.15–16.17, 16.24 |
| J-14 | Subscription: free month, lapse, back | QA iPhone, QA Mac | UI-1 (StoreKit test), Device | P1 | 14.14, 16.5, 16.9, 16.18–16.20, 16.32 |
| J-15 | Offline, background and restart | QA Mac + QA iPhone | UI-2, Agent | P2 | core only |
| J-16 | Language and settings | QA iPhone, QA Mac | Agent | P2 | 14.18 (Chinese clicks) |
| J-17 | Big library, quick hands | QA Mac, QA iPhone | UI-1 | P2 | 14.16–14.18 |
| J-18 | Mistakes and changing your mind | QA iPhone, QA Mac | UI-1, Agent | P1 | 16.4, 16.8, 16.11, 16.13, 14.4, 14.7 |
| J-19 | Android phone and Windows PC join Wen's group | QA Mac, Android emulator, Windows (JVM) | Agent, conductor | P2 | test-plan-cross-platform.md |

## 3. Journeys

### J-01 Wen starts on the Mac

QA Mac, fresh install.

| # | Does | Check |
|---|---|---|
| 1 | Opens FaveShare | The welcome screen "Your favorites on your Mac and iPhone" with **This is my first device** and **Ask to join** |
| 2 | Clicks **This is my first device** | The Create group step, with "Your name (optional, for a team)" and no password field |
| 3 | Clicks **Create group** | The main window: sidebar with Favorites, Favorites list empty |
| 4 | Presses ⌘N (File › New Favorite…), types the pickup note, clicks **Save to Favorites** | The "New favorite" sheet closes; the note is the first row and is selected; the detail panel shows its Title |
| 5 | ⌘O (Save Files to Favorites…), picks `beach.jpg` and `recipe.pdf` | Two rows with those file names; selecting beach.jpg shows the image preview |
| 6 | Drags `school-play.mov` from Finder onto the window | "Drop to save to Favorites" while dragging; a video row with its size; **Play video** in the detail |
| 7 | Clicks the note, then **Pin to top** | The note sits under Pinned at the top |
| 8 | Quits (⌘Q) and opens FaveShare again | No welcome screen; the same 4 favorites in the same order; the note still pinned |

### J-02 Wen starts on the iPhone

QA iPhone, fresh install.

| # | Does | Check |
|---|---|---|
| 1 | Opens FaveShare | The welcome screen with **Add my device**, **Invite to shared group**, **Ask to join**, **This is my first device**; no "Scan a code" |
| 2 | Taps **This is my first device**, then **Create group** | No password field; "Your group is ready"; then the Favorites tab with "No favorites here" |
| 3 | Taps **+**, writes "Swim class Tue 17:30, bring goggles", taps **Save** | A toast, the note's row; chips "All, 1" and "Unsorted, 1" |
| 4 | Taps **+**, adds the link `https://example.com/recipe`, saves | A link row; **Filter by type › Links** shows only the link; "All types" shows both again |
| 5 | Types "goggles" in Search | Only the swim note is listed; clearing the search shows both |
| 6 | Opens the note, taps **Edit**, changes the title to "Swim class", taps **Save** | The detail screen and the list show "Swim class" |
| 7 | Long-presses the link row › **Pin** | The link moves under Pinned |
| 8 | Opens the note › **Share** | The system share sheet, showing the note's text |
| 9 | Force-quits and reopens | The same two favorites; the link still pinned; no onboarding |

### J-03 Wen adds his iPhone to his Mac

QA Mac after J-01; QA iPhone fresh and on its welcome screen.

| # | Does | Check |
|---|---|---|
| 1 | Mac: ⌘4 Devices | Under My devices: QA Mac; nearby: "QA iPhone" with **Add** |
| 2 | Mac: clicks **Add** next to QA iPhone | A waiting sheet with a two-digit number and "Waiting for …" |
| 3 | iPhone: the prompt appears by itself | "QA Mac wants to add this iPhone as one of its own devices", the same number as the Mac, no name field |
| 4 | iPhone: taps **Accept** | iPhone toast "This iPhone is now linked with QA Mac"; Mac: "My … is now one of your devices"; Done closes it |
| 5 | iPhone: Favorites tab | The Mac's 4 favorites within 10 s; the pinned note first; beach.jpg shows its image; the 30 MB video shows "Not on this iPhone yet" |
| 6 | iPhone: adds the note "Dentist Fri 9:00" | It appears on the Mac within 5 s; the Mac's detail says it was made on QA iPhone |
| 7 | Mac: edits that note's title to "Dentist Friday 9:00" | The iPhone list shows the new title within 5 s |
| 8 | Both: Devices | Each lists both devices under My devices with the right kind icons, this device first |

### J-04 Saving and finding things on the Mac

QA Mac after J-01.

| # | Does | Check |
|---|---|---|
| 1 | ⇧⌘N New Collection…, types "Kids' school", confirms | "Kids' school" in the sidebar with count 0 |
| 2 | ⌘-clicks the note and recipe.pdf | "2 favorites selected", with **Move to**, **Share**, **Delete…** |
| 3 | **Move to › Kids' school** | The sidebar count reads 2; the collection lists exactly those two |
| 4 | Selects the note; adds tag "school" and a note "Bring water" in the detail | "#school" under the title; the note text is kept after clicking another row and coming back |
| 5 | Searches "school" in "Search titles, text, tags" | Only the tagged favorite; "Clear search" shows all again |
| 6 | Selects the note and presses Copy (⇧⌘C) | The toast; the (private) pasteboard holds exactly the note text |
| 7 | Opens the Quick panel (Go › Quick Panel), types "beach", ↓, Enter | The panel lists beach.jpg first; Enter copies it and closes the panel; Esc closes without copying |
| 8 | Sidebar: Kids' school › **Rename…** to "School" | The new name everywhere; the items stay in it |
| 9 | Sidebar: School › **Delete…** › **Move them to Unsorted** | The collection is gone; its two favorites are in Unsorted; nothing deleted |
| 10 | Selects the note, **Edit text**, types a line, **Expand**, types another, Esc; clicks another row and comes back; **Save** | The editor fills the panel, then the window; both lines are there after Esc and after coming back; "Saved" and the text on the other devices only after Save |

### J-05 Everyday use on the iPhone with the Mac nearby

QA Mac and QA iPhone linked (after J-03).

| # | Does | Check |
|---|---|---|
| 1 | iPhone: in Safari, shares a page › FaveShare › **Save to** a collection › **Save** | The card closes; the link shows in FaveShare on the iPhone and on the Mac (≤ 5 s), in that collection |
| 2 | iPhone: Photos › shares 3 photos › FaveShare › **Save** | Three image rows on the iPhone and the Mac; the card said "and … more" when 4+ |
| 3 | iPhone: opens school-play.mov › taps **Download** | A progress bar; then **Play** works; the size matches the Mac's |
| 4 | iPhone: turns on **Keep offline** for it | "Stays on this iPhone even when space runs low." stays on after reopening |
| 5 | iPhone: Filter by type › Images | Only the 4 images |
| 6 | iPhone: opens beach.jpg › **Share** › Save to Files | Files gets `beach.jpg` with the original name and size |
| 7 | iPhone: opens the note › **Copy** | The pasteboard holds the exact text |

### J-06 Wen invites Anna; Team vs Only me

QA Mac and QA iPhone linked; QA Anna iPhone fresh, on its welcome screen.

| # | Does | Check |
|---|---|---|
| 1 | Wen's iPhone: Devices › **Invite** next to "QA Anna iPhone" | The inviting sheet with a number, "Waiting for …" |
| 2 | Anna: the prompt | "QA iPhone invites you to join their shared group", Team list, the same number, a "Your name" field |
| 3 | Anna: types "Anna", taps **Accept** | Anna's toast "You joined …'s shared group"; Wen's sheet "… joined your shared group" |
| 4 | Anna: Favorites | Empty: none of Wen's Only me favorites show |
| 5 | Wen's Mac: makes a collection "Family recipes", **Share with team**, saves recipe.pdf in it | The Mac shows "Shared with your team"; Anna sees "Family recipes" with recipe.pdf within 10 s; Wen's iPhone sees it too |
| 6 | Anna: saves beach.jpg into Family recipes | Wen's Mac and iPhone show it within 10 s, made by Anna |
| 7 | Anna: tries to see Wen's "Unsorted" | Never listed for Anna |
| 8 | Wen's Mac: Family recipes › **Make Only me** › confirms | Anna no longer has the collection; Wen keeps everything in it |
| 9 | Both Devices screens | Wen sees Anna as a person with "Remove Anna…"; her device has no own Remove |

### J-07 Leo asks to join; Anna adds her second device

QA Mac in Wen's shared group; QA Leo iPhone fresh.

| # | Does | Check |
|---|---|---|
| 1 | Leo: **Ask to join**, types "Leo", **Ask to join** next to QA Mac | No "Type a code"; a waiting sheet with a number |
| 2 | Wen's Mac: "Leo wants to join your shared group" › **Decline** | Leo sees "QA Mac said no this time"; Leo stays on the start screen |
| 3 | Leo asks again; Wen's Mac › **Accept** | Leo: "You joined the shared group on QA Mac"; Wen: "Leo joined your shared group"; Leo sees Team collections only |
| 4 | Anna's iPhone: Devices › **Add my device** › **Add** next to a second fresh simulator | That device becomes Anna's: Wen's Mac lists both under Anna, with one "Remove Anna…" |

### J-08 The same note edited on two devices

QA Mac and QA iPhone linked; the note "Dentist Friday 9:00" on both.

| # | Does | Check |
|---|---|---|
| 1 | iPhone: Settings › Developer › "This iPhone on Wi-Fi" off | Devices shows the Mac not reachable |
| 2 | iPhone edits the body to "…bring X-rays"; Mac edits it to "…bring insurance card" | Each shows its own text |
| 3 | iPhone: Wi-Fi back on | Within 10 s both show "Edited on both devices" / "Both versions are safe. Choose the one to keep." with both device names |
| 4 | iPhone: **Keep this one** on the Mac version | Both devices show the insurance card text; the conflict notice is gone on both |
| 5 | Repeat 1–3, then on the Mac: **Keep both as separate favorites** | Two favorites on both devices, one with each text |
| 6 | Offline again: the iPhone deletes the note, the Mac edits it; reconnect | Per protocol-sync.md: the note is in Recently Deleted with the Mac's edit merged in, on both |

### J-09 Delete, undo, restore, delete for good

QA Mac and QA iPhone linked.

| # | Does | Check |
|---|---|---|
| 1 | iPhone: deletes a favorite, taps **Undo** in the toast | It's back; it never disappeared on the Mac |
| 2 | iPhone: deletes it again | Gone from the Mac within 5 s |
| 3 | Mac: ⌘3 Recently Deleted › **Restore** | Back on both, in its old collection |
| 4 | Mac: deletes it, then Recently Deleted › **Delete Now…** › confirms | Gone from Recently Deleted on both; iPhone Settings › Recently Deleted no longer lists it |
| 5 | Mac: deletes two more, then **Empty** › confirms | Recently Deleted is empty on both; "Nothing deleted in the last 30 days." on the iPhone |

### J-10 Clipboard History

QA Mac (private pasteboard) and QA iPhone linked. Copies from other apps (TextEdit, a password manager) run only on Device, because the test copy never reads the real clipboard.

| # | Does | Check |
|---|---|---|
| 1 | Mac: copies a favorite (⇧⌘C), then ⌘2 History | The copy is listed with the time |
| 2 | Mac: stars that clip | "Saved…"; starring again: "Already in Favorites" |
| 3 | Mac: History › **Clear** › confirms | The list is empty except pinned clips; Favorites untouched |
| 4 | Mac Settings: turns off "Record clipboard History" | "History is paused." with **Resume** in History |
| 5 | iPhone: History tab | "Only on this iPhone. Star to keep and sync."; the Paste button |
| 6 | Device: Mac "Share the clipboard with my devices" on; copy in TextEdit; open the iPhone app | The clip arrives on the iPhone once; never on Anna's devices |
| 7 | Device: copy a password in a password manager on the Mac | Not in History; not sent |

### J-11 Send to … from the iPhone share sheet

QA Mac and QA iPhone linked; Anna in the shared group; FaveShare not running on the iPhone.

| # | Does | Check |
|---|---|---|
| 1 | iPhone: Photos › shares 2 photos › FaveShare | The card shows **Save to** and **Send to**; Send to lists QA Mac (computers first) and never Anna's devices |
| 2 | Taps QA Mac | The card says it was sent and closes |
| 3 | Mac: History | Both photos with thumbnails within 5 s; Favorites unchanged on both devices |
| 4 | Mac Settings: "Put items sent from your other devices on the clipboard" on; send a text | The (private) pasteboard holds exactly the text |
| 5 | Mac: History off; send again | The iPhone card says History is off on the Mac; nothing arrives |
| 6 | Mac: quits FaveShare; send again | The card says the Mac can't be reached; nothing is saved halfway |
| 7 | Device: send a 200 MB video, close the Wi-Fi halfway, send again | The second send resumes and the Mac's copy matches the original |

### J-12 Import from Apple Notes and Reminders

| # | Does | Check |
|---|---|---|
| 1 | Mac: File › Import from Apple Notes… › **Continue** | Device: the macOS permission prompt; then the folders with note counts |
| 2 | Keeps "Keep Notes folders as collections" on › **Import** | "Importing n of m notes…", then **Show Favorites**: collections named like the folders, with the counts shown |
| 3 | Imports again | No duplicate favorites |
| 4 | **Stop** halfway on a big import | "Stopped before the end. Import again to bring in the rest."; a second import brings exactly the rest |
| 5 | iPhone: Import from Reminders, "Include completed reminders" off | Only open reminders; lists as collections; they appear on the Mac |

### J-13 Renaming, removing and leaving

QA Mac and QA iPhone linked; Anna in the shared group.

| # | Does | Check |
|---|---|---|
| 1 | iPhone: Devices › **Rename this iPhone** "Wen 的 iPhone 🍎" | The Mac lists the new name within 5 s; an empty name is refused |
| 2 | Mac: Devices › the iPhone › **Remove** › confirms | The iPhone shows the start screen with "This iPhone was removed from its group…"; its favorites stay on it |
| 3 | Mac: **Add** the iPhone again (J-03 steps 2–4) | Linked again; no duplicate favorites on either |
| 4 | iPhone: **Stop syncing this iPhone** › **Stop syncing** | The welcome screen without the removed note; toast "This iPhone stopped syncing. Its favorites stay here." |
| 5 | Wen's Mac: **Remove Anna…** › confirms | All of Anna's devices are gone from Wen's lists; Anna keeps her own favorites; Team items from Wen are withdrawn on hers |
| 6 | Anna (rejoined): **Leave shared group** | She leaves; Wen sees her as left, not "removed" |

### J-14 Subscription: free month, lapse, back

QA iPhone with the StoreKit test configuration (`apple/StoreKit/FaveShare.storekit`), not subscribed. Purchases happen only in the StoreKit test environment.

| # | Does | Check |
|---|---|---|
| 1 | Browses Favorites and opens a favorite | Allowed |
| 2 | Taps **+** | The paywall "Save once. Share anywhere." with **Start Free Month**; no add sheet |
| 3 | **Start Free Month** › confirms the StoreKit test sheet | The paywall closes; + now opens the add sheet; Settings: "Free month", "… days left", Manage Subscription |
| 4 | Expires the subscription in the StoreKit test session | Devices: the "Sync is paused" banner with **Subscribe**; all favorites still there; + opens the paywall |
| 5 | Mac (App Store flavour): same 1–4 | Same; the Direct build never shows a paywall |

### J-15 Offline, background and restart

| # | Does | Check |
|---|---|---|
| 1 | iPhone off Wi-Fi (Developer switch); adds a note | Toast "Saved. It will reach your QA Mac on Wi-Fi."; back on: on the Mac within 10 s |
| 2 | iPhone: starts the video download, goes to the Home screen for 30 s, comes back | The download goes on or resumes; never starts again from zero |
| 3 | Mac: Settings › **Pause sync**; iPhone adds a note | "Changes wait on this Mac until you resume."; nothing arrives; after resuming it arrives |
| 4 | Mac: closes the main window; iPhone adds a note | The menu bar item shows the status; reopening the window shows the note |
| 5 | Mac: quits during a transfer; reopens | The transfer completes; no duplicate |

### J-16 Language and settings

| # | Does | Check |
|---|---|---|
| 1 | iPhone: Settings › Language › 中文; closes and reopens | Every tab, sheet and toast in Chinese (screenshot each); no English left except FaveShare |
| 2 | Mac: Settings › Language › 中文 › **Restart now** | The same on every Mac screen, the menu bar menu and the Quick panel |
| 3 | iPhone: Download automatically "Up to 5 MB"; the Mac saves `beach.jpg` (3 MB) and a 10 MB photo | beach.jpg downloads by itself; the 10 MB photo shows "Not on this iPhone yet" |
| 4 | Mac: changes the Quick panel shortcut, then **Reset** | The new keys show; Reset brings back ⇧⌘V |
| 5 | Both: dark mode | Every screen readable (screenshot each) |

### J-17 Big library, quick hands

Mac and iPhone seeded with `library-2000`.

| # | Does | Check |
|---|---|---|
| 1 | Opens the app | The first rows show within 2 s |
| 2 | Scrolls to the end and back | No blank rows, no jumps |
| 3 | Searches a word that appears in 3 favorites | Exactly 3 rows within 1 s |
| 4 | Clicks/taps 20 rows quickly | The detail always shows the last row clicked |
| 5 | Double-taps **Save** in the add sheet | Exactly one new favorite |

### J-18 Mistakes and changing your mind

Each row starts from a fresh install.

| # | Does | Check |
|---|---|---|
| 1 | Onboarding: each step, then **Back** | Returns to the welcome screen every time; nothing created |
| 2 | Invites a device, then **Cancel invitation** before the answer | The sheet closes; the other device's prompt closes; nobody joined |
| 3 | Gets an invitation, taps **Decline**, then gets it again and accepts | Declining changes nothing; accepting works the second time |
| 4 | Renames this device to an empty name | Refused with a message; the old name stays |
| 5 | "Not connecting? Enter the device's address": "my mac", then "127.0.0.1:47700" | "Check the address and port."; then "Connecting to 127.0.0.1:47700…" |
| 6 | Quits the app while waiting for an answer to an invitation | The other device's prompt goes away or the answer fails cleanly; reopening shows no half-joined group |
| 7 | Opens the app with Wi-Fi off on the first start | "Connect to Wi-Fi to see devices nearby."; This is my first device still works |

### J-19 Android phone and Windows PC join Wen's group

QA Mac with Wen's group; the Android emulator and the Windows app on the Mac JVM (see test-plan-cross-platform.md §0).

| # | Does | Check |
|---|---|---|
| 1 | Mac: **Add** next to the Android phone; Android: **Accept** | The same number on both; Android shows the Mac's favorites; the Android device kind and icon are right on the Mac |
| 2 | Windows: **Ask to join** QA Mac; Mac: **Accept** | Windows joins as a new person in the shared group; sees Team collections only |
| 3 | Android: share a photo › Send to › QA Mac | It lands in the Mac's History |

## 4. What has to be built to run these

1. **Test data.** The files in §1 under `testdata/journeys/`, and a way to start the Mac with a seeded library (iPhone already has `-LPFreshData`).
2. **Element names (accessibility identifiers)** where scripts and agents can't find things by name today:
   - **Mac:** the Favorites list and its rows, the sidebar, the detail panel, the New favorite sheet, the Quick panel, Recently Deleted and History rows have none; Settings has one.
   - **iPhone:** the Share extension has one and the paywall has one.
3. **A peer driver for UI-2.** E2EAgent's `state`/`ui` commands, plus a read of what the screen shows (prompt visible, toast text, rows), and the same on the Mac self-test, so a script on one device can rely on a real other device.
4. **Agent runbook** (`docs/agents/journeys.md`): tools, test names (QA …), data folders, screenshots to `apple/screenshots-journeys/<date>/`, and the results table format.
5. **StoreKit test session** setup for J-14 (the configuration file exists).
6. **Results.** `docs/test-journeys-results.md`, one table per run.
