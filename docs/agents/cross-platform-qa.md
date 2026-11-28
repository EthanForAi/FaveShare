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
