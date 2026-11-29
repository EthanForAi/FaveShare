# Windows CI (`.github/workflows/windows.yml`) — progress log

Goal: the Windows workflow passes completely on GitHub's `windows-latest` (every core crate's
tests, the Kotlin `:core` / `:shared` / `:windows` JVM tests) and still uploads the MSI and the
setup EXE. Branch `aw-windows` (worktree `.claude/worktrees/aw-win`), from `android-windows`
6bce9e2. Failures are real Windows bugs or Windows-unaware tests; fixed at the root cause, not
skipped.

## How to iterate

- Push to `aw-windows` (paths filter: `core/**`, `kotlin/**`, the workflow); `gh run list --branch aw-windows`,
  `gh run view <id> --log-failed`. A run takes 30–45 min.
- On the Mac: `cd core && cargo test --workspace && cargo test -p lp-sync --features testkit`;
  `cargo check --target x86_64-pc-windows-gnu -p lp-net --tests` for Windows-only code;
  Kotlin: `scripts/build-core-kotlin.sh debug --targets aarch64-apple-darwin`, then
  `cd kotlin && ./gradlew :core:check :shared:check :windows:test` (JAVA_HOME = Android Studio's jbr).

## Failures and fixes

Earlier, on `android-windows`: lp-store `fsync_dir` (opening a folder is "Access is denied") 36e543a;
lp-store `finish()` flushing a partial through a read-only handle 6bce9e2 (most transfer timeouts in
lp-node / lp-ffi).

### Batch 1 (run 46117166214 = before 6bce9e2)

| Failure | Root cause | Fix |
|---|---|---|
| lp-net `dial_endpoint_by_name` hangs the crate (the 47 `transport.rs` tests never got to run before the 15-min limit) | "localhost" resolves `::1` first; Windows retries a refused SYN for ~2 s, which used the whole 2 s budget; the test then waited in `accept()` forever | `dial_endpoint` dials Happy-Eyeballs style: the next address starts after 250 ms (or at once when one fails), first connection wins. Test bounded with timeouts so a failure can't hang the binary |
| lp-net `dial_refused_is_an_error_not_a_hang` (Timeout instead of Io) | Windows answers RST by re-sending the SYN after the retransmission timeout | Windows only: `SIO_TCP_INITIAL_RTO` {Rtt 250 ms, 2 SYN retries} before connect (LAN peers answer in ms) |
| (expected) lp-net `binding_a_port_that_is_already_listening_fails` | Windows `SO_REUSEADDR` lets a second socket bind a listening port | `SO_REUSEADDR` only off Windows (as Rust std / tokio) |
| lp-node `offline_device_cannot_be_invited` | Windows words WSAECONNREFUSED "No connection could be made…" | `map_io`: on Windows, refused / host unreachable / network unreachable OS errors get the Unix wording ("Connection refused (os error 10061)"); unit test for all three on every platform |
| lp-cli `help_and_version` ("Usage: lp.exe") | clap takes the binary name from argv[0] | `bin_name = "lp"` |
| Kotlin `importFileKeepsTheNameAndFindsDuplicates` | test compared with `/` separators | compare `Path.endsWith(Paths.get("named", id, name))` |
| Kotlin `askToJoinAsANewPersonSharesATeamCollectionThenRemoveThePerson` (lateinit `again`) | the muted request is declined at once; the answer event can arrive before `askToJoin` returns (race, not Windows-specific) | the event filter awaits a `CompletableDeferred` with the request |
| workflow: `:shared` / `:windows` tests never ran after a `:core` failure | Gradle stops at the first failing task | `--continue` |

### Batch 2 (run 46122339118 = batch 1: every core crate green on Windows, lp-net in 22 s; `:core` / `:shared` green)

| Failure | Root cause | Fix |
|---|---|---|
| lp-node `members_sync_directly_when_the_middle_is_away` (failed in both earlier runs) | not reproduced after batch 1 — passed with the dial / SO_REUSEADDR fixes | — |
| `:windows` `PlatformTest.dataDirRules` (expected `/x/y`, was `\\x\\y`) | test compared with a Unix path string | compare with `File("/x/y").path` |
| `:windows` `RealCoreIntegrationTest.crossDeviceWithLpCliPeer` (NPE reading the port) | `lp serve` dialed `--peer` before printing its `listening` line; the app core answered at once and an event line came first | first try (dial `--peer` after the line) was not enough — run 46128665158 showed `{"event":"peer_status",…}` first: the node also dials the member it joined through at start. Now `lp serve` holds its event lines until the listening line is printed, then flushes them in order; the test names the line it got if it is not the listening line |

### Batch 3 (run 46125815977 = batch 2: the JVM tests all green on Windows, MSI + EXE uploaded; one lp-node failure)

| Failure | Root cause | Fix |
|---|---|---|
| lp-node `lost_secrets_with_a_surviving_library_start_outside_the_group` (`discovery_info()` None right after a restart; passed in the run before) | the listener binds in the background after `Node::start`; on Windows the bind landed after the assertion (test race) | the lp-node test harness's `boot` waits for `wait_listening` — a started test device is reachable |
| (Mac, 1 in 7 local runs) lp-node `password_join_new_people_android_windows_into_apple_team` | a new person names itself after the join and the name reaches the founder by sync; the test checked right after the member count | waits until the founder has both names |

## Runs

- 46117166214 (android-windows, before 6bce9e2) — baseline failures above.
- 46121118643 (android-windows, 6bce9e2) — lp-store and lp-ffi now green (the finish() fix); still lp-net (timeout), lp-cli, lp-node (`offline_device_cannot_be_invited`, `members_sync_directly_when_the_middle_is_away`), Kotlin `importFile…`.
- 46122339118 (aw-windows, batch 1) — all core crates and `:core` / `:shared` green; 2 `:windows` failures (batch 2); MSI + EXE packaged.
- 46125815977 (aw-windows, batch 2) — `:core` / `:shared` / `:windows` JVM tests green (113 Windows tests), MSI + EXE uploaded; lp-node 1 failure (batch 3).
- 46128322958 — cancelled by the next push (harness fix for paused nodes: a node restarted with sync paused does not listen, so `boot` only waits when the phase is not Paused).
- 46128665158 (aw-windows) — every core crate green, MSI + EXE uploaded; `crossDeviceWithLpCliPeer` still saw an event before the listening line (fixed above).
- **46132400744 (aw-windows, c3594fd) — green**: all 8 core crates + lp-sync testkit, `:core` / `:shared` / `:windows` JVM tests, MSI (FaveShare-msi) and setup EXE (FaveShare-exe) uploaded. https://github.com/EthanForAi/FaveShare/actions/runs/46132400744

## Status

2026-11-28: Windows workflow green on `aw-windows`. No test marked Windows-only. macOS `cargo test --workspace`, `cargo test -p lp-sync --features testkit` and the Kotlin `:core` / `:shared` / `:windows` JVM tests green on the Mac. Not root-caused: `members_sync_directly_when_the_middle_is_away` failed in the two runs before batch 1 and has passed in every run since (the dial / refused-connect / SO_REUSEADDR changes); keep an eye on it.

## Installed-app smoke test (2026-11-28)

After packaging, `scripts/ci/windows-installed-smoke.ps1` runs twice: for the MSI (`msiexec /i … /qn /l*v`) and for the setup EXE
(`/quiet` works; its `/uninstall` waits on UI, so the EXE run uninstalls with `msiexec /x <product code>` from the Uninstall registry key).
Each run: install (exit 0) → `%LOCALAPPDATA%\FaveShare\FaveShare.exe` and the Start-menu `FaveShare\FaveShare.lnk` exist →
the INSTALLED exe with `--smoke-test <out> --smoke-lp core/target/debug/lp.exe` → `smoke-result.json` pass + exit 0 → uninstall
(exit 0) → exe and shortcut gone. Logs (install/uninstall logs, result JSON, `smoke-app.log`) in the `windows-installed-smoke` artifact.

Smoke mode (`kotlin/windows/.../SmokeTest.kt`, unit tests `SmokeTestTest`; `./gradlew :windows:smokeRun` runs it from the build on the Mac):
fresh temp data folder, `Services.fakes()` (memory clipboard, no hotkey/Run entry/tray), real core with DPAPI secrets, real main window
(must be showing), create group, `lp` peer joins with the internal password + "Add my device" code (`lp` has no invitation commands),
`lp serve`, a favorite each way. Not covered: SmartScreen / firewall prompts (runner has neither), tray, real clipboard, hotkey,
start at login, single-instance hand-off, mDNS discovery (peer added by address).

- 46144956197: MSI smoke green (11 steps, Windows Server 2025, Java 21.0.13); EXE install + run green, `/uninstall` hung (fixed above).
