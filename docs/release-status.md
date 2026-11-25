# LocalPocket — release status (macOS + iPhone, first release)

Status as of 25 November 2026, after the release-QA pass (`docs/agents/release-qa.md`). Build: Xcode 26.4, Swift 6.3, macOS 26 host (Apple silicon), iPhone 17 Pro simulator (iOS 26.4), Rust stable, core built in release mode for the apps.

**Bottom line:** every automated suite passes, and the full cross-device scenario passes with the real Mac app and the real iPhone app (in the simulator, real core, fresh install, real Keychain). The release criteria that need **real hardware, signing and an external review** are not met yet (§2).

## 1. PRD acceptance matrix (TC01–TC45)

Status legend:

- **Pass** — verified in this pass through the real apps (Mac app on the real core; iPhone app in the simulator on the real core, both driven through their own models/UI) *and* covered by automated tests. Still to be repeated on a physical iPhone on real Wi-Fi for release criterion 1.
- **Pass (simulated)** — verified by automated tests on the real core (in-process nodes over loopback TCP with real crypto and SQLite, the deterministic multi-peer simulator, package/unit tests, app self-tests), not end to end on devices, or not at the PRD's full size.
- **Not verified** — no evidence yet; needs real devices, third-party apps or measurements on reference hardware.
- **Deferred** — needs Windows or Android (not in the first release).

"e2e N" refers to step N of the cross-device run (`-LPSelfTestRole e2e`, §3); test names are Rust (`crate::file::test`) or Swift (`Target.Class.test`).

| TC | Scenario (short) | Status | Evidence |
|---|---|---|---|
| TC01 | 500 MB video copied, not favorited: no permanent copy | Pass (simulated) | Mac app self-test (Direct): a Finder file copy is recorded as "Reference only · 0 bytes copied" (size-independent: only a bookmark is stored); `lp-store::history::record_dedupe_list_pin_search`; `LocalPocketMacTests.ClipboardReaderTests` (TC01). Not run with an actual 500 MB video. |
| TC02 | Delete source after saving; favorite still plays | Pass (simulated) | Mac self-test: starred file clip opens with identical bytes after the original is deleted; `lp-store::assets` (TC02). Video playback after deletion not driven. |
| TC03 | Pathless screenshot: preview and save in full | Pass (simulated) | `lp-store::history::image_cache_caps_and_cleanup_never_touch_library`, `favorite_from_history_flows`; `ClipboardReaderTests` (TC03); `LocalPocketRustCoreTests.LocalTests.testHistoryClipsContentAndStarring` (cached image → favorite). |
| TC04 | Clearing history/cache leaves favorites | Pass (simulated) | `lp-store::history::image_cache_caps_and_cleanup_never_touch_library`; `lp-store` history unit tests (TC04). |
| TC05 | Invalid source creates no favorite | Pass (simulated) | `lp-store::assets::missing_source_creates_nothing`, `crash_mid_import_leaves_no_broken_favorite`; `LocalTests` (missing source creates nothing, marks the clip); `LocalPocketMacTests.ModelTests` (TC05). |
| TC06 | Windows → Mac text | Deferred | Windows not in the first release. |
| TC07 | Mac image → iPhone, full image | **Pass** | e2e 4: a 1.2 MB PNG saved on the Mac arrives on the iPhone with the Mac's thumbnail and downloads automatically; a 26.9 MB TIFF arrives as on-demand, downloads, SHA-256 identical. `lp-node::e2e::join_then_first_merge_then_live_sync`. |
| TC08 | iPhone PDF → desktop/Android opens it | **Pass** (Mac part) | e2e 5: a photo (PNG) and a document imported on the iPhone arrive on the Mac byte-identical with their names, plus the iPhone-made thumbnail. Android part deferred. PDF type itself not used (same code path as any file). |
| TC09 | History stays separate | **Pass** | e2e 8: a clip copied on the Mac and one pasted on the iPhone never appear in the other device's History or Favorites after a sync round. `lp-node::e2e::history_never_crosses_the_wire`. Android/Windows part deferred. |
| TC10 | Identical files stored once | **Pass** | Mac self-test: same bytes again → "already saved in Unsorted" hint, one asset; `lp-store::assets::import_streams_hashes_and_dedupes`. |
| TC11 | Interrupt a 1 GB transfer; resume | Pass (simulated) | `lp-node::e2e::large_file_resumes_after_restart` (32 MiB, node shut down mid-transfer, resumes from 9–11 MiB, verifies); `lp-sync::transfer::interrupted_transfer_resumes_from_offset`. Not run with 1 GB between devices. |
| TC12 | Completed file SHA-256 matches | **Pass** | e2e 4 and 5 compare SHA-256 of every transferred file (Mac → iPhone 26.9 MB, iPhone → Mac photo and document); `lp-sync::transfer::corrupt_chunk_is_retried`, `repeated_corruption_reports_failure`. |
| TC13 | Save offline; catch up on reconnect | **Pass** | e2e 7: both sides edit while the iPhone is off the network (network gate), the change catches up as soon as it is back (conflict within 0.2 s). `lp-node::e2e::network_gate_queues_and_catches_up`; `lp-sync::session::two_way_sync_and_delivery`; simulator. |
| TC14 | Any two devices sync without a primary | Pass (simulated) | `lp-sync::session::offline_catch_up_through_a_relay`; simulator (2–4 replicas, random pairs, 1.09 M steps). Only two devices in the e2e run. |
| TC15 | Concurrent edits keep both versions | **Pass** | e2e 7: conflict card on both devices with both texts ("Edited on both devices", screenshots 5, 6), 0.11–0.19 s after the iPhone is back online; resolved on the Mac → cleared on both with the chosen text. `LoopbackTests.testConcurrentEditsMakeAConflictThatResolvesEverywhere`; `lp-node::e2e::delete_restore_and_conflicts`. |
| TC16 | Long-offline peer doesn't resurrect deletions | Pass (simulated) | `lp-sync::session::stale_member_full_reconciliation_does_not_resurrect`, `stale_member_edit_of_collected_favorite_is_not_resurrected`; `lp-node::e2e::maintenance_collects_acknowledged_tombstones`; simulator (90-day jumps). |
| TC17 | Outsiders can't access favorites | Pass (simulated) | `lp-node::e2e::non_members_are_refused`; `lp-crypto` `non_member_static_key_is_refused`, `handshake_fails_across_groups`. |
| TC18 | Every member rejects a removed device | **Pass** | e2e 9: the Mac removes the iPhone; the iPhone shows "This iPhone was removed" within 0.2 s and keeps its favorites. `lp-node::e2e::remove_member_then_change_password` (3 devices: the third learns the removal; the removed device can't sync even when it dials). |
| TC19 | Sync without internet; report isolation | Not verified | Sync never uses the internet (LAN only, by design), but no run on a network without internet or with client isolation; the "can't see each other" wording was not exercised. Needs real Wi-Fi. |
| TC20 | iOS force-quit and reopen: catch-up resumes | Pass (simulated) | `lp-node::e2e::large_file_resumes_after_restart` (process restart mid-transfer), `phone_background_and_foreground`; ios-wiring manual run (background → foreground delivers pending changes). Force-quit of the app not repeated in this pass. |
| TC21 | Share to WeChat | Not verified | `LocalPocketiOSUITests.MainFlowUITests.testOpenFavoriteAndShare` presents the system share sheet; WeChat is not installable in the simulator. Needs a device. |
| TC22 | Share to WhatsApp | Not verified | As TC21. |
| TC23 | Mac drag-out into chat apps | Pass (simulated) | `ModelTests` (drag provider carries the original file name, TC23). Not dragged into WeChat/Slack/Mail here. |
| TC24 | Disk full: no corrupt favorite, no false completion | Pass (simulated) | `lp-store::assets::no_space_refuses_import`; `lp-sync::transfer::low_free_space_pauses_download`, `disk_full_mid_transfer_keeps_partial_and_resumes` (paused, not failed). Not on a real full disk. |
| TC25 | Recover incomplete sync after abrupt exit | Pass (simulated) | `lp-sync::session::cut_session_resumes_from_cursor`; `lp-node::e2e::large_file_resumes_after_restart`. |
| TC26 | Removal applies group-wide, also for offline members | Pass (simulated) | `lp-node::e2e::remove_member_then_change_password`; `lp-crypto` `removal_propagates_through_accept_members`; `lp-sync::session::removed_device_is_told_and_rejected`. e2e covers the two-device case. |
| TC27 | History never in sync payloads | **Pass** | `lp-node::e2e::history_never_crosses_the_wire` inspects every plaintext frame; e2e 8 at app level. |
| TC28 | Collections/tags/edits/deletes converge or conflict | Pass (simulated) | Simulator: 20,000 seeds, 1,089,233 random steps, 832,872 sessions, 0 divergence; `lp-sync` merge property tests. |
| TC29 | Share to Telegram | Not verified | As TC21. |
| TC30 | Share by email | Not verified | As TC21 (Mail is not set up in the simulator); Mac share picker not driven. |
| TC31 | Fake device / MITM can't join or read | Pass (simulated) | e2e 2: wrong password refused in the iPhone UI ("4 tries left"), right password joins. `lp-crypto` `wrong_password_fails_both_sides`, `mitm_with_own_spake_fails_confirmation`. External review pending (criterion 5). |
| TC32 | No offline guessing; rate limiting | Pass (simulated) | `lp-crypto` `transcript_does_not_contain_secrets`, `rate_limit_after_five_failures_and_expiry`. External review pending. |
| TC33 | Password-change prompt; removed device can't rejoin with the new password | **Pass** | e2e 9: the Mac shows "A device was removed. Change the password so it cannot rejoin." (screenshot 8). `lp-node::e2e::remove_member_then_change_password` (old password → WrongPassword, new password needed); `lp-crypto` `removed_device_cannot_rejoin_after_password_change`. |
| TC34 | Android Doze | Deferred | Android not in the first release. |
| TC35 | Performance targets, 100,000 favorites / 200 GB | Not verified | Partial: search at 100,000 favorites 1–39 ms (≤ 500 ms target; `lp-store::search::search_bench_100k`, docs/agents/core-store.md); sync latency in e2e 3b 0.13–0.31 s. No 200 GB library, no measurements on reference Mac/iPhone hardware. |
| TC36 | Folder cycles resolve | Pass (simulated) | `lp-node::e2e::collection_move_cycle_is_repaired_identically`; simulator (random collection moves that form cycles; 11,133 cycle repairs counted in the 20,000-seed run). |
| TC37 | Delete → Recently deleted everywhere; restore anywhere | **Pass** | e2e 6: deleted on the iPhone → in Recently deleted on the Mac in 0.4 s and on the iPhone; restored on the Mac → back on the iPhone. `lp-node::e2e::delete_restore_and_conflicts`. |
| TC38 | 30-day purge, never resurrect | Pass (simulated) | `lp-store::library::trash_restore_purge_and_expiry`; `lp-node::e2e::maintenance_collects_acknowledged_tombstones`. |
| TC39 | Phone: > 20 MB on demand, verify; Keep offline | **Pass** | e2e 4: 26.9 MB file shows "Not on this iPhone yet · stored on your QA Mac" with the Mac's thumbnail (screenshot 3), Download → verified, bytes identical. Keep offline/eviction: `lp-store::assets::phone_eviction_rules`, `RustCoreAppTests`. Keep offline with the Mac switched off not driven. |
| TC40 | Phone on mobile data doesn't sync; resumes on Wi-Fi | Pass (simulated) | e2e 7 uses the iPhone app's network gate (the same path `NWPathMonitor` drives): offline → no sync, back → catch-up. `LocalPocketPlatform` `SyncCoordinatorTests`; `lp-node::e2e::network_gate_queues_and_catches_up`. No real cellular path change. |
| TC41 | Protocol versions: unknown fields kept; incompatible pause | Pass (simulated) | `lp-sync::session::version_mismatch`, `overlapping_versions_pick_highest_common`, `unknown_messages_and_fields_survive`. The apps' "update LocalPocket" banner not driven end to end. |
| TC42 | First merge suggests duplicates, merges nothing | Pass (simulated) | `lp-node::e2e::join_then_first_merge_then_live_sync` (12 + 12 → 24, duplicates suggested); `lp-sync::session::first_merge_keeps_everything_and_lists_duplicates`. |
| TC43 | 90+ days inactive: full reconciliation | Pass (simulated) | `lp-sync::session::stale_member_full_reconciliation_does_not_resurrect`, `lost_cursor_full_reconciliation_fills_gaps`; simulator. |
| TC44 | Mac App Store build: Finder file → name only; drag/picker save in full | Pass (simulated) | App Store build self-test 41/41: Finder copy stored as "File name only · drag it in to save", can't be re-copied, star asks for the file. `ClipboardReaderTests`, `ModelTests`, `RealCoreWiringTests` (TC44). Drag-in and file picker not driven in the sandboxed build. |
| TC45 | iPhone History: capture on open and Paste button | Pass (simulated) | `MainFlowUITests.testHistoryHasPasteButton`; e2e 8 records a pasted clip; ios-wiring manual run (clipboard read on open recorded a clip). The real paste-permission prompt on a device not verified. Android part deferred. |

Counts: **Pass 12**, **Pass (simulated) 25**, **Not verified 6** (TC19, TC21, TC22, TC29, TC30, TC35), **Deferred 2** (TC06, TC34).

## 2. Release criteria (development-plan §5)

| # | Criterion | Status |
|---|---|---|
| 1 | Every in-scope TC passes on real devices | **Not met.** Mac app verified on this Mac; iPhone verified only in the simulator. Six TCs need devices or reference hardware (§1). |
| 2 | Sync simulator: 1,000,000 random steps, no divergence or lost record | **Met.** `LP_SIM_SEEDS=20000 cargo test -p lp-sync --features testkit --test sim -- --ignored`: 20,000 seeds, **1,089,233 steps**, 832,872 sessions (24,178 cut), 103,522 file transfers, 39,615 full reconciliations, 0 failures, 153 s. |
| 3 | Zero known data-loss or corruption bugs; all transferred files verify | **Met as far as known.** One data-safety bug found and fixed in this pass (iPhone reinstall with a surviving Keychain could not join or create a group, §4). Every file transferred in e2e verified by SHA-256. |
| 4 | PRD §13.1 performance targets on the reference Mac and iPhone | **Not verified.** Indications: search ≤ 39 ms at 100k favorites; note sync 0.04–0.35 s each way in steady state; the first Mac → iPhone note right after onboarding took 2.4 s and 3.8 s in 2 of 4 runs (still ≤ 5 s); 26.9 MB on-demand download 0.2–1.3 s on loopback. |
| 5 | External security review: no open high-severity findings | **Not started.** Join (SPAKE2 + Argon2id), Noise XX, membership log need the review (protocol.md O1–O4). |
| 6 | Both Mac builds and the iPhone app installable by an outside tester, in 3 languages | **Not met.** Needs Developer ID signing + notarization (Direct), App Store/TestFlight records, App Group provisioning. Strings exist in English, Simplified and Traditional Chinese, but some core-generated wording is still English (§4). |

## 3. Cross-device run (Mac app + iPhone app)

Setup: Mac app (Direct, Debug) with `-LPDataDir <scratch> -LPDeviceName "QA Mac" -LPSelfTest … -LPSelfTestRole e2e -LPE2EDir <chan>`; iPhone app freshly installed in the iPhone 17 Pro simulator (real core, real Keychain, App Group), launched with `-LPE2EDir <chan> -LPNoClipboardCheck YES`. Onboarding was done by hand in the simulator UI; everything after that was driven through each app's own models (the iPhone side by the debug-only `E2EAgent`). Four full runs from a fresh iPhone install, all passing (35/35, 37/37, 38/38, 38/38 checks; later runs added checks). The last run was made after the final code changes; the screenshots come from it.

| Step | Result | Timing (run 3) |
|---|---|---|
| 1 Group created on the Mac; Devices shows code + addresses | Pass | — |
| 2 iPhone onboarding finds the Mac over Bonjour, same code on both; wrong password → "4 tries left"; right password → "You are in" | Pass | join ≈ 1 s after tapping Join |
| 3 Note iPhone → Mac and Mac → iPhone; default title cut at a word boundary | Pass | 204 ms / 315 ms (first Mac → iPhone note right after onboarding: 0.24, 3.8, 0.32, 2.4 s in runs 1–4) |
| 3b 5 notes each way, measured from the receiver's `itemArrived` | Pass | iPhone → Mac 134–306 ms, Mac → iPhone 154–192 ms |
| 4 Image from the Mac with the Mac's thumbnail; 26.9 MB file "Not on this iPhone yet" → Download → SHA-256 equal; badge Synced | Pass | download 219 ms (loopback) |
| 5 Photo and document from the iPhone → Mac byte-identical, iPhone-made thumbnail on the Mac | Pass | ≈ 0.5–0.9 s |
| 6 Delete on the iPhone → Recently deleted on both → restore on the Mac → back on both | Pass | 0.42 s (all runs) |
| 7 Concurrent edit while the iPhone is offline → conflict on both → resolve on the Mac → cleared on both | Pass | conflict 0.11–0.19 s after reconnect |
| 8 History clip on each side never reaches the other | Pass | — |
| 9 Mac removes the iPhone → iPhone "This iPhone was removed", keeps favorites; Mac recommends a password change | Pass | 0.12–0.19 s (all runs) |

Screenshots: `apple/screenshots-e2e/` (1 Mac code, 2 iPhone finds the Mac, 3 not on this iPhone yet, 4 Mac with the iPhone's photo, 5–6 conflict on both, 7 iPhone removed, 8 Mac password nudge).

## 4. Known gaps and risks

**Fixed in this pass** (details in `docs/agents/release-qa.md`): iPhone reinstall with a surviving Keychain (could not join/create a group — data-safety/blocker); default titles; clipped cover title on remote images (iPhone and Mac); member status lines localized; clean-checkout builds; `ensureLocal` returns the state.

**Open — product/engineering**

- **Joins are accepted whenever a member is in a group**, not only while "Add a device" is open (protocol.md O4). Rate limits apply (5 tries, then a wait), but the attack surface is larger than designed. Small change (`accept_joins(bool)` on the node + Mac/iPhone UI); recommended before the security review.
- **First note after onboarding can be slow**: the first Mac → iPhone note right after the iPhone finishes onboarding took 2.4–3.8 s in 2 of 4 runs (steady state 0.04–0.35 s). Probable cause: the iPhone then also finds the Mac over Bonjour and opens a second connection next to the static-peer one; the "one session per peer" rule replaces the running session. Within the 5 s target but worth a look before the performance sign-off (TC35).
- Rate-limiter state is in memory; restarting the admitting device resets the counter. The joiner's "tries left" is its own estimate.
- `MemberEntry.prev` (causal links in the membership log) deferred to v2; needs the review.
- Core-generated English text still shown in a few places: `HistoryClip.storedAs` (Mac maps known prefixes), `FavoriteSummary.subtitle` type words ("Image · 30.7 MB"), `CoreError.other`/`invalid` messages. Member lines now use codes.
- No UI to rename a device; iPhones show the generic model name ("iPhone 17 Pro" in the simulator, "iPhone" on iOS 16+ devices without the entitlement).
- `history(search:)` returns at most 5,000 clips (no paging in the contract); `importFile` cannot pass display info (duration, dimensions), so file subtitles show type and size only.
- Thumbnail backfill handles 200 favorites per launch; large imported libraries catch up over several launches.
- The Rust code is not `rustfmt`-clean (formatting only; `cargo fmt --check` lists most files). Clippy is clean.

**Needs real hardware or accounts**

- Physical iPhone on real Wi-Fi: Bonjour across devices, the Local Network permission prompt and denial path, Wi-Fi ↔ cellular changes (TC40), client-isolated networks (TC19), background refresh (`BGAppRefreshTask` doesn't run in the simulator), device Keychain/data protection with a locked phone, Share Extension memory limits with large files, the paste-permission prompt.
- Sharing into WeChat, WhatsApp, Telegram and Mail (TC21, TC22, TC29, TC30) and Mac drag-out into chat apps (TC23).
- Performance on the reference Mac/iPhone with 100,000 favorites / 200 GB (TC35), including the quick panel (≤ 300 ms) and a 1 GB transfer (TC11).
- Signing: Developer ID + notarization for the Direct build; Mac App Store and iOS App Store records, App Group provisioning, TestFlight. The Mac Keychain path in a signed build (data-protection keychain vs the login-keychain fallback used by ad-hoc builds) is unverified; on the iPhone simulator the Keychain items were checked: access group `…com.localpocket.ios`, `AfterFirstUnlockThisDeviceOnly`, not synchronizable.
- External security review of join, Noise sessions and membership (criterion 5).
