# LocalPocket — Development Plan (macOS + iPhone)

Version 0.1 · 25 November 2026 · Implements [architecture.md](architecture.md) for PRD v1.2

---

## 1. Summary

| Milestone | What exists at the end | Effort (developer-days) |
|---|---|---|
| **M0** Foundations and spikes | Repo, CI, core↔Swift bridge proven on a real iPhone, protocol draft, design tokens | 14 |
| **M1** Core library | Favorites, files, search, History and Recently Deleted work from the command line | 18 |
| **M2** Mac app, local | A usable Mac clipboard + favorites app with no sync | 21.5 |
| **M3** iPhone app, local | A usable iPhone favorites app with Share Extension, no sync | 15.5 |
| **M4** Pairing and secure transport | The iPhone joins the Mac's group with the password; devices can be removed | 19.5 |
| **M5** Sync engine | Records sync both ways, conflicts and deletes behave, offline catch-up works | 23.5 |
| **M6** File transfer | Large files transfer, resume and verify; on-demand download on iPhone | 15 |
| **M7** Hardening and release | PRD acceptance passed, localized, reviewed, in TestFlight and notarized | 24 |
| | **Total** | **151** |

**Calendar estimate**

- One developer: about **30 weeks**.
- Two developers (one on the Rust core, one on the Swift apps): about **18–20 weeks**, because M2/M3 run in parallel with M1/M4/M5.

These are planning estimates for experienced developers, with roughly ±30% uncertainty. The three spikes in M0 exist to shrink that uncertainty in the first two weeks. Estimates exclude Apple review waiting time and the external security review's elapsed time.

**Before work starts, these are needed from you**

1. Apple Developer Program account, bundle IDs and an App Group ID.
2. Test hardware: an Apple-silicon Mac, an iPhone on iOS 17 and one on the latest iOS, and a Wi-Fi network you control (plus one with client isolation for negative tests).
3. Team size and target date, so the schedule in §4 can be fixed.

Decided: the Rust core with native SwiftUI apps (architecture decision D1), confirmed 25 Nov 2026.

---

## 2. Order of work and dependencies

```mermaid
flowchart LR
  M0["M0 Foundations<br/>and spikes"] --> M1["M1 Core library"]
  M0 --> UI1["UI-01 Design tokens"]
  M1 --> M2["M2 Mac app (local)"]
  M1 --> M3["M3 iPhone app (local)"]
  UI1 --> M2
  UI1 --> M3
  M1 --> M4["M4 Pairing and<br/>secure transport"]
  M4 --> M5["M5 Sync engine"]
  M5 --> M6["M6 File transfer"]
  M2 --> M7["M7 Hardening<br/>and release"]
  M3 --> M7
  M6 --> M7
```

With two developers: **Track A (core)** runs M0 → M1 → M4 → M5 → M6. **Track B (apps)** runs UI-01 → M2 → M3, then builds the UI tasks of M4–M6 (UI-02, UI-03, UI-04, the conflict and duplicate screens) as the core pieces land. Both join for M7.

**Demo checkpoints** (each is something you can try yourself)

| Checkpoint | When | You can… |
|---|---|---|
| A | End of M0 | See a list rendered on a real iPhone from data created by the Rust core |
| B | End of M2 | Use the Mac app daily for clipboard history and favorites |
| C | End of M3 | Save from WeChat/Photos into the iPhone app with the share sheet |
| D | End of M4 | Join the iPhone to the Mac with the group password; remove it again |
| E | Middle of M5 | Write a note on the iPhone and watch it appear on the Mac |
| F | End of M6 | Interrupt a 1 GB video transfer and see it resume and verify |
| G | During M7 | Install the beta from TestFlight and the notarized Mac build |

---

## 3. Task breakdown

Each task lists its effort in developer-days, what it depends on, and the condition for calling it done. "TC" numbers refer to the PRD v1.2 acceptance scenarios.

### M0 — Foundations and spikes (14 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| OPS-01 | Repository, Rust workspace, Xcode project with Mac / iPhone / Share Extension targets, CI running `cargo test` and `xcodebuild`, formatting and lint | 2 | — | A pull request runs all checks automatically |
| CORE-00 | **Spike:** Rust → UniFFI → Swift round trip with an async call, an event stream and a callback interface; XCFramework for Mac, iPhone and simulator | 3 | OPS-01 | A SwiftUI list on a real iPhone shows rows created by Rust; rebuild takes under 1 minute |
| MAC-00 | **Spike:** pasteboard-privacy behaviour on the current macOS; whether a sandboxed app can read copied Finder files; floating panel + global hotkey | 2 | OPS-01 | Written findings; risks R1 and R2 in the architecture are resolved or re-planned |
| IOS-00 | **Spike:** Bonjour browse/advertise and the local-network prompt on a real iPhone; `UIPasteControl`; Share Extension writing into the App Group | 2 | OPS-01 | Two devices find each other on Wi-Fi; a shared 500 MB video lands in the inbox without the extension being killed |
| SEC-01 | **Spike + spec:** choose the PAKE and its parameters; write the join handshake, Noise pattern, membership-log format and message schema into `docs/protocol.md` | 3 | — | Protocol draft reviewed; external reviewer contacted and booked for M7 |
| UI-01 | Design tokens and shared SwiftUI components from the prototype: colours (light/dark), type, tiles, pills, buttons, rows, toast, sheets | 2 | OPS-01 | A component gallery screen renders on Mac and iPhone and matches the prototype |

### M1 — Core library (18 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| CORE-01 | Model crate: UUIDv7 IDs, hybrid logical clock, version vectors, field dots, record types | 2 | CORE-00 | Unit tests cover clock skew and vector comparison |
| CORE-02 | `library.sqlite`: schema, migrations, favorites create/read/update, collections (nested), tags, pin | 3 | CORE-01 | CRUD tests pass; every write appends to the change log in the same transaction |
| CORE-03 | Asset store: streamed import, SHA-256, atomic commit, dedupe, reference tracking, startup recovery of orphaned temp files | 3 | CORE-02 | Importing the same file twice stores it once (TC10); killing the process mid-import leaves no broken favorite (TC05, TC24) |
| CORE-04 | Recently Deleted: soft delete, restore, 30-day purge, tombstones | 1.5 | CORE-02 | Purged items leave only a tombstone; restore brings back the full item |
| CORE-05 | Search: FTS5 trigram index, short-query fallback, type/collection/date filters, paging; benchmark at 100,000 favorites | 2.5 | CORE-02 | English and Chinese queries (including 2-character) return in ≤ 500 ms at 100,000 items, or the fallback index is added |
| CORE-06 | `history.sqlite`: record, list, pin, de-dupe, cleanup policy (30 days / 10,000 / 500 MB / 7 days), favorite-from-history | 2 | CORE-03 | Clearing history never changes the library (TC04); a missing source refuses to save |
| CORE-07 | FFI API v1, event stream, Swift wrappers in `LocalPocketKit` | 2.5 | CORE-02…06 | The apps can do everything in M2/M3 through the Swift package only |
| CORE-08 | `lp-cli` (create, list, search, import, delete) and a test-library generator | 1.5 | CORE-07 | One command builds a 100,000-item test library |

### M2 — Mac app, local (21.5 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| MAC-01 | App shell: menu-bar app, main window with sidebar / list / detail, settings window | 2 | UI-01, CORE-07 | Window and menu-bar item work; closing the window keeps the app running |
| MAC-02 | Favorites list with filters, search and paging; detail panel with previews for text, link, image, video and files | 3 | MAC-01 | Scrolling 100,000 items stays smooth; previews open for each type |
| MAC-03 | Create, edit, move, tag, pin, delete, restore; "New favorite"; drop files on the window; file picker | 2.5 | MAC-02 | All actions in the prototype's detail panel work against the core |
| MAC-04 | Clipboard monitor: type priority, de-dupe, ignore own writes, password-manager markers, app exclusion list, pause | 3 | MAC-00, CORE-06 | Copying a 500 MB video adds a History row and 0 bytes of storage (TC01); a pathless screenshot is cached and previewable (TC03) |
| MAC-05 | History screen, star flow, missing-source handling; file bookmarks (Direct build) and name-only mode (App Store build) | 2.5 | MAC-04 | Starring then deleting the original keeps the favorite playable (TC02); App Store build behaves as TC44 |
| MAC-06 | Quick panel: floating panel, global hotkey (configurable), search, arrow keys, Enter copies and closes | 2.5 | MAC-02 | Opens in ≤ 300 ms; works over a full-screen app |
| MAC-07 | Copy to pasteboard (text, image, file), drag-out with the original file name, share picker | 2 | MAC-02 | A favorite file drags into WeChat, Slack and Mail with the right name (TC23); copying does not create a History loop |
| MAC-08 | Thumbnail service (QuickLook) and cache | 1 | CORE-07 | Images, video and PDFs show thumbnails; missing ones regenerate |
| MAC-09 | Start at login, basic storage report, cleanup and retention settings | 1.5 | MAC-01 | Report shows favorites, history cache, trash and temp usage |
| MAC-10 | Two build configurations (App Store sandbox, Direct), entitlements, signing | 1.5 | MAC-05 | Both builds launch from a clean machine |

### M3 — iPhone app, local (15.5 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| IOS-01 | App shell: tabs, navigation, App Group container, core start-up | 1.5 | UI-01, CORE-07 | App launches to Favorites with the test library |
| IOS-02 | Favorites list, collection chips, search, detail screen with previews | 3 | IOS-01 | Matches the prototype's Favorites and detail screens |
| IOS-03 | Add sheet: Paste control, photo picker (original quality), file importer, note and link composer | 2.5 | IOS-02 | Each entry creates a favorite; a 1 GB video imports without a memory spike |
| IOS-04 | History tab: read on app open, Paste button, star | 1.5 | IOS-01 | Behaves as TC45 |
| IOS-05 | Share out through the system share sheet (text, link, file); Copy | 1 | IOS-02 | Text, image and PDF reach WeChat, WhatsApp, Telegram and Mail (TC21, TC22, TC29, TC30) |
| IOS-06 | Share Extension: copy into the inbox, collection picker, manifest; main-app ingest on launch and foreground | 3 | IOS-00, CORE-03 | Sharing from Photos, Files, Safari and WeChat lands in Favorites; a 500 MB share succeeds |
| IOS-07 | Edit, move, pin, delete, restore; Recently Deleted screen; settings | 2 | IOS-02 | All prototype actions work |
| IOS-08 | Thumbnail service and QuickLook previews | 1 | IOS-02 | Thumbnails appear for images, video and PDFs |

### M4 — Pairing and secure transport (19.5 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| SEC-02 | Device identity keys and the Keychain-backed secret store on both platforms | 1.5 | SEC-01, CORE-07 | Keys survive relaunch, are device-only and not in iCloud Keychain |
| NET-01 | Bonjour discovery adapter: advertise, browse, rotating group tag, manual address entry | 2.5 | IOS-00, SEC-02 | Members recognize each other; a stranger's device cannot link the tag across days |
| NET-02 | TCP transport: listener, dialer, framing, reconnect with back-off, Wi-Fi/Ethernet gating from the network monitor | 2.5 | CORE-01 | Two `lp-cli` peers hold a connection through network drops; nothing connects on mobile data (TC40) |
| SEC-03 | Group creation and PAKE join: handshake, key confirmation, attempt limits, password rules | 3.5 | SEC-01, NET-02 | Wrong password fails without leaking; 5 failures trigger the wait (TC31, TC32) |
| SEC-04 | Noise sessions between members and the membership check | 2 | SEC-03 | A non-member key is refused (TC17) |
| SEC-05 | Membership log: signed add/remove entries, sync-first rule, remove device, password change, group-secret rotation | 3.5 | SEC-04 | Removal applies on every member that sees it (TC18, TC26); a removed device cannot rejoin after the password change (TC33) |
| UI-02 | iPhone onboarding (network explanation, find Mac, password, joined) and Mac screens (create group, Devices, add device, remove, change password) | 4 | SEC-03, MAC-01, IOS-01 | A new user joins without help, in ≤ 10 s after entering the password |

### M5 — Sync engine (23.5 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| SYNC-01 | Protobuf schema, Hello and version negotiation, change-log cursors | 2.5 | SEC-04, CORE-02 | Unknown fields survive a round trip; incompatible versions pause with a clear state (TC41) |
| SYNC-02 | Merge rules: field dots, last-writer-wins fields, add-wins tags, delete vs. edit | 3.5 | SYNC-01 | Property tests: any order of merges converges |
| SYNC-03 | Conflict records, resolve API ("keep this one"), conflict UI on Mac and iPhone | 2.5 | SYNC-02 | Concurrent edits to the same text show both versions and resolve everywhere (TC15) |
| SYNC-04 | Collection merge, cycle resolution, folder-delete behaviour | 1.5 | SYNC-02 | Concurrent moves never create a cycle or orphan (TC36) |
| SYNC-05 | Session loop: record batches, acks, 300 ms batching, triggers, per-record delivery status events | 3 | SYNC-02, NET-02 | A text favorite reaches the other device in ≤ 5 s; saving offline catches up on reconnect (TC13) |
| SYNC-06 | Tombstone lifecycle, acknowledgement-based cleanup, 90-day stale member and full reconciliation | 2.5 | SYNC-05, CORE-04 | A device offline for weeks never resurrects deleted items (TC16, TC38, TC43); delete/restore syncs (TC37) |
| SYNC-07 | `lp-sim`: deterministic multi-peer simulator; scenarios for partitions, clock skew and crashes at every step | 4 | SYNC-05 | Simulator runs in CI; a failing seed can be replayed exactly |
| SYNC-08 | First-merge duplicate suggestions: detection in the core, simple review screen | 2 | SYNC-05 | Two pre-filled libraries merge without loss and list duplicates (TC42) |
| UI-03 | Sync status in the apps: per-item badges, menu-bar status, iPhone pill, "Waiting for Wi-Fi", arrival highlight | 2 | SYNC-05 | Status wording never claims delivery before the peer's ack |

### M6 — File transfer and on-demand download (15 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| XFER-01 | Chunked send and receive, sliding-window flow control, records prioritized over chunks | 3 | SYNC-05 | A text note syncs in ≤ 5 s while a 1 GB video is transferring |
| XFER-02 | Resume after disconnect or restart, full-file verification, retry, corrupt-chunk handling | 2.5 | XFER-01 | Interrupted 1 GB transfer resumes and verifies (TC11, TC12, TC25) |
| XFER-03 | Free-space checks, pause / resume / cancel API, progress events | 1.5 | XFER-01 | A full disk pauses the transfer with no broken favorite (TC24) |
| XFER-04 | Mac policy: download everything, smallest first; thumbnail sync | 1 | XFER-01 | New favorites show thumbnails on the other device within seconds |
| XFER-05 | iPhone on-demand: threshold setting, download on open, Keep offline, eviction rules | 3 | XFER-02 | Behaves as TC39; a file is never evicted while it is the only copy |
| XFER-06 | iPhone lifecycle: background task to finish batches, background refresh, clean pause on suspend | 2 | XFER-02 | Force-quit and reopen resumes cleanly (TC20) |
| UI-04 | Transfer UI: progress, pause/resume, "Not on this iPhone yet", share blocked until downloaded | 2 | XFER-03, XFER-05 | Matches the prototype's video flow on both devices |

### M7 — Hardening and release (24 days)

| ID | Task | Days | Depends on | Done when |
|---|---|---|---|---|
| REL-01 | Acceptance pass: run every applicable PRD test case on real devices, record evidence, fix failures | 5 | M2–M6 | All in-scope TCs pass with recorded results |
| REL-02 | Performance and scale: 100,000 favorites / 200 GB on the Mac; quick panel, search, save and sync timings | 3 | M6 | PRD §13.1 targets met (TC35) |
| REL-03 | Localization (English, Simplified Chinese, Traditional Chinese) and accessibility (VoiceOver, Dynamic Type, full keyboard use on Mac) | 3 | M2, M3 | No untranslated strings; main flows usable with VoiceOver |
| REL-04 | Security: fuzz the protocol parser, threat-model review, external review of join and membership, fix findings | 3 | M5 | No open high-severity findings |
| REL-05 | Error wording per PRD §14, empty states, diagnostics export (redacted logs) | 2 | M6 | Every error category has a tested message and recovery step |
| REL-06 | Distribution: notarized Direct build with updates, Mac App Store and iOS App Store records, privacy labels, TestFlight | 3 | MAC-10 | A tester installs both apps from outside the team |
| REL-07 | Beta period: triage and fixes | 5 | REL-06 | Exit criteria in §5 met |

---

## 4. Suggested schedule (two developers)

| Weeks | Track A — core (Rust) | Track B — apps (Swift) |
|---|---|---|
| 1–2 | OPS-01, CORE-00, SEC-01 → **Checkpoint A** | MAC-00, IOS-00, UI-01 |
| 3–6 | M1 (CORE-01…08) | MAC-01…06, first on a stub core, then the real one |
| 7–9 | M4 core (SEC-02…05, NET-01, NET-02) | MAC-07…10 → **Checkpoint B**; IOS-01…05 |
| 10–11 | SYNC-01, 02, 04, 05 | IOS-06…08 → **Checkpoint C**; UI-02 → **Checkpoint D** |
| 12–13 | SYNC-06, SYNC-07 | Conflict and duplicate screens (SYNC-03, SYNC-08), UI-03 → **Checkpoint E** |
| 14–16 | M6 core (XFER-01…06) | UI-04, REL-03, REL-05 → **Checkpoint F** |
| 17–19 | REL-02, REL-04, fixes | REL-01, REL-06, REL-07 → **Checkpoint G**, beta |

With one developer, do the milestones in order M0 → M1 → M2 → M4 → M5 → M3 → M6 → M7, so sync is proven between two Macs (or Mac + `lp-cli`) before the iPhone UI is built.

---

## 5. Release criteria

The first release ships when all of these are true:

1. Every in-scope PRD test case passes on real devices: all 45 except TC06 (Windows) and TC34 (Android); TC08 and TC09 are run for Mac and iPhone only.
2. The sync simulator has run 1,000,000 random steps without a divergence or a lost record.
3. Zero known data-loss or corruption bugs; all transferred files verify.
4. PRD §13.1 performance targets are met on the reference Mac and iPhone.
5. The external security review has no open high-severity findings.
6. Both Mac builds and the iPhone app are installable by an outside tester, in all three languages.

---

## 6. Test-case coverage

| PRD test case | Covered by |
|---|---|
| TC01–05 History, storage, sources | CORE-03, CORE-06, MAC-04, MAC-05 |
| TC07, 08 Mac image → iPhone; iPhone PDF → Mac | IOS-03, SYNC-05, XFER-01 |
| TC09, 27 History stays local and never syncs | Architecture D2 (separate database); verified in REL-04 by inspecting traffic |
| TC10 Dedupe | CORE-03 |
| TC11, 12, 24, 25 Transfer resume, verify, disk full, crash | XFER-02, XFER-03 |
| TC13, 14 Offline catch-up; no primary device | SYNC-05 |
| TC15, 28 Conflicts and convergence | SYNC-02, SYNC-03, SYNC-07 |
| TC16, 37, 38, 43 Deletes, trash, stale devices | CORE-04, SYNC-06 |
| TC17, 18, 26, 31–33 Group security | SEC-03, SEC-04, SEC-05, REL-04 |
| TC19 No-internet LAN, isolation reporting | NET-01, NET-02, UI-03 |
| TC20 iPhone force-quit | XFER-06 |
| TC21, 22, 29, 30 Share to WeChat, WhatsApp, Telegram, email | IOS-05, MAC-07 |
| TC23 Mac drag-out | MAC-07 |
| TC35 Performance and scale | CORE-05, REL-02 |
| TC36 Folder cycles | SYNC-04 |
| TC39 On-demand download | XFER-05 |
| TC40 Wi-Fi only | NET-02 |
| TC41 Protocol versions | SYNC-01 |
| TC42 First-merge duplicates | SYNC-08 |
| TC44 App Store file History | MAC-05, MAC-10 |
| TC45 iPhone History capture | IOS-04 |
| TC06, 34 | Deferred: need Windows or Android |
