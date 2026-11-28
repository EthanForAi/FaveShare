# Cross-platform QA run — progress log

Branch `aw-xp` (worktree `.claude/worktrees/aw-xp`), from android-windows 8b3d648. Plan: [../test-plan-cross-platform.md](../test-plan-cross-platform.md) (273 cases). Overall plan: [android-windows.md](android-windows.md) step 5/6.

## How it runs

`scripts/xp/conductor.py [pair] [g4] [team] [remove]` drives four real apps through debug-only agents that share one file protocol (`cmd-<n>.json` → `res-<n>.json`):

| Device | App | Agent | Safety |
|---|---|---|---|
| M | Mac Debug (`LocalPocketMac-Direct`), `open -g -n … -LPSelfTest <out> -LPSelfTestRole xp -LPXPDir <dir> -LPDeviceName …` | `XPAgent.swift` (LocalPocketKit) via `SelfTestRunner` role `xp` | temp data dir, private named NSPasteboard, no hotkey, no window |
| I | iPhone Debug on simulator "XP iPhone", `-LPFreshData YES -LPXPDir <dir> -LPSubscription active` | `XPAgent.swift` via `AppModel` (LP_DEMO only) | fresh data, own simulator |
| A | Android debug APK on emulator-5580 (AVD `wavumi35xp`, a copy of wavumi35's config — wavumi35 itself is in use by aw-fix without `-read-only`, so a second instance was refused) | `XpAgent.kt` (jvmShared), commands via `adb -s emulator-5580 exec-in run-as` into `files/xp` | `--ez lp.fresh true`, port 47712 (`adb forward`), never emulator-5554 |
| W | Windows app on the Mac JVM, `XpDesktopAgent` (windows test source set; classpath from `./gradlew :windows:xpClasspath`) | `XpAgent.kt` | `Services.fakes()` (MemoryClipboard), scratch data dir, port 47720+ |

Addresses: everything on 127.0.0.1 except Android, which dials the host as 10.0.2.2. Peers are added statically (`addPeer`) both ways after each join (no DNS-SD between simulator, emulator and JVM).

Env for a run: `XP_MAC_APP`, `XP_IOS_APP`, `XP_WORK`, `JAVA_HOME` (see the top of conductor.py). Results: `$XP_WORK/results-<t>.json` and `conductor.log`, one row per case: id, expected, actual, PASS/FAIL/NOT RUN.

## Log

### 2026-11-28 09:00 — agents built, pairing
- WIP 125e08a reviewed: Swift XPAgent, Kotlin XpAgent/MiniJson, XpDesktopAgent, Mac/iOS/Android hooks all compile unchanged (LocalPocketKit `swift build`, `:windows:xpClasspath :android:assembleDebug`, Mac Direct Debug, iOS Debug arm64 simulator).
- Conductor fixes found while bringing devices up (test harness only, not product bugs): `adb exec-in run-as` needs the whole remote command as one quoted string; `run-as cat` of a missing file prints the error on stdout with exit 0; `--es lp.name` with a space needs inner quotes; fresh iPhone/Android need `-LPSubscription active` / `lp.subscription active` or sync stays off (expected: sync is a subscription feature).
- Mac + Windows: 16/16 pairing cases pass (D, PW, X, C for M→M, M→W, W→M, W→W), joins 0.8–1.6 s.

### 2026-11-28 09:45 — pairing, G4 sync/data/files/clips, team
- Pairing (all 16 ordered pairs × D/PW/X/C minus I→I and A→A): **56 pass, 0 fail**, joins 0.8–3.3 s (Android ones slowest, through the emulator NAT). I→I and A→A not run: need a second simulator/emulator (one of each here; a second wavumi35 instance is refused while aw-fix runs it without `-read-only`).
- G4 one person (M+I+A+W): SYNC-R 12/12 (title, body, notes, tags), delete propagation 4/4, SYNC-K 6/6 + delete-vs-edit 6/6, DATA-T01…T10 10/10 (emoji ZWJ, CJK, RTL, NFD, CR/LF, ZW chars, 100 kB, shell chars all byte-identical), DATA-F01…F08 8/8 (bytes identical; local names: Android/Windows replace `<>:"/\|?*` and prefix reserved names `_CON.txt`, iPhone replaces only `:`, Windows strips the trailing dot), DEV-K 4/4 (Android row: SF Symbol `smartphone`, exists on Mac and iPhone; Windows `pc`), DEV-REN 4/4, FILE-S01…S06 24/24 (1 B … 60 MiB, SHA-256 equal; phones Remote for > 20 MiB until `ensureLocal`).
- Clips: CLIP-002 4/4 (a clip reaches each of my other devices exactly once), CLIP-003 pass (never a teammate), test-safety checks pass (Mac private pasteboard `com.localpocket.test.<pid>`, Windows MemoryClipboard).
- Team (Mac creates, I/A/W join as new people): TEAM-001 (Team collection shared, Only-me never leaks), TEAM-002 (teammate's addition reaches all) pass.
- Harness mistakes corrected (not product bugs): first clip check assumed clips never leave a device (wrong for one person, CLIP-002); first file run used identical bytes for every sender, so phones already had the blob (dedup) and showed Local; a 284-byte name exceeds APFS's 255.
- Observation (not changed, for review): removing a **teammate** who created the team leaves them with `hasGroup` true and a group of one (their own My devices), while a removed teammate who joined as a new person gets `hasGroup` false; neither gets `removed` true (shared layer forgets silently, `shared.rs::on_removed_from_shared`). The plan's DEV-RM cases are about one person's own devices (G4), so the suite now tests that.

### 2026-11-28 09:55 — final run (results in `xp-results/`)
- Final conductor, all suites: pairing 56 pass / 8 not run; G4 + team 87/87 pass (incl. the new check that phones hold > 20 MiB files as Remote until opened); removal (G4, own devices) 12/12 pass — victim shows removed, others list 3 ≤ 15 s, only the remover gets the password-change prompt. **155 pass, 0 fail, 8 not run** of 163 automated rows.
- No product code changed: every mismatch was in the harness (above). Nothing for aw-fix's areas.
- **Not automated here** (remaining plan rows, why): PAIR I→I/A→A (second phone instance); PAIR-N nearby invites and NET-* (need DNS-SD/multicast and real network changes; simulator/emulator/JVM are joined by static peers); LIFE-* (backgrounding, WorkManager, tray, sleep); SUB-* (StoreKit/Play Billing); SHARE-* (share sheets, drag, Send to); L10N-* and visual DEV-0xx/DEV-K icon rendering beyond the symbol check (UI screenshots); CLIP-004…015 (real OS clipboards, concealed types, Windows-only APIs — the agents use private/fake clipboards on purpose); FILE resume/interrupt and FILE-0xx limits, DATA-M (migration), SYNC relay shapes (G3-relay needs blocked direct links), other TEAM cases (invites/ask to join UI). These stay Manual / Auto·core as the plan says.
- Devices shut down: emulator-5580 (AVD `wavumi35xp`, kept for reruns), simulator "XP iPhone". Rerun: build the four apps (see top), boot both, `python3 scripts/xp/conductor.py pair g4 team remove`.
