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

## Runs

- 46117166214 (android-windows, before 6bce9e2) — baseline failures above.
- 46121118643 (android-windows, 6bce9e2) — pending.
