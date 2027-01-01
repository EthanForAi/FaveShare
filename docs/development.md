# Developing FaveShare

How the repository is laid out, and how to build, test and run the apps. What FaveShare is: [README](../README.md).
All paths and commands here start at the root of the repository.

The first product requirements are in `PRD-Clipboard-Favorites-LAN-Sync-v1.2-EN.docx`
(`textutil -convert txt -stdout PRD-…docx`).

## Repository layout

| Path | What it is |
|---|---|
| `core/` | Rust workspace — the shared core |
| `core/crates/lp-model` | Ids, hybrid clock, version vectors, records, traits, events, errors |
| `core/crates/lp-store` | SQLite library + history databases, asset store (SHA-256, dedupe), search (FTS5 trigram + short-query fallback), Recently deleted |
| `core/crates/lp-crypto` | Device keys, group password (SPAKE2 + Argon2id), Noise XX sessions, signed membership log, rate limits |
| `core/crates/lp-sync` | Sync protocol, merge rules, conflicts, collection cycles, file transfer, deterministic multi-peer simulator |
| `core/crates/lp-net` | TCP transport, framing, dialers with back-off, network gate |
| `core/crates/lp-node` | The running core: store + group + listener + one session per member |
| `core/crates/lp-ffi` | UniFFI bindings (Swift and Kotlin) around `lp-node` |
| `core/crates/lp-cli` | `lp` command-line tool (library, history, `serve`, `join`, …) |
| `apple/Packages/LocalPocketKit` | Swift contract (`LocalPocketCore` protocol, models) and the in-memory `MockCore` |
| `apple/Packages/LocalPocketUI` | Design tokens and shared SwiftUI components |
| `apple/Packages/LocalPocketCoreFFI` | Generated UniFFI Swift + `LocalPocketCoreFFI.xcframework` (build products of `scripts/build-core.sh`, not checked in) |
| `apple/Packages/LocalPocketRustCore` | `RustCore`: `LocalPocketCore` on the Rust core; Keychain secret store, bookmarks, thumbnails |
| `apple/Packages/LocalPocketPlatform` | Bonjour advertiser/browser, network monitor, `SyncCoordinator`; `LocalPocketInbox` (Share Extension hand-over) |
| `apple/Mac` | Mac app (`project.yml` → xcodegen). Targets `LocalPocketMac` (Direct) and `LocalPocketMacAppStore` (sandboxed) |
| `apple/iOS` | iPhone app + Share Extension (`project.yml` → xcodegen) |
| `kotlin/core`, `kotlin/shared` | Kotlin side of the core (generated UniFFI bindings) and the code Android and Windows share |
| `kotlin/android` | Android app (Compose) |
| `kotlin/windows` | Windows app (Compose for desktop; also runs on a Mac) |
| `website/` | The static website in English, Simplified and Traditional Chinese |
| `scripts/` | `dev` (setup, tests, pictures), `env.sh` (Rust toolchain on `PATH`), `build-core.sh` (XCFramework + Swift bindings) |
| `docs/` | Architecture, development plan, protocols, release status, agent notes |
| `prototype/` | Clickable HTML design reference |

## Prerequisites

- macOS 26 on Apple silicon, **Xcode 26** (Swift 6.3), iOS 26 simulator runtime.
- **Rust** through rustup (stable) with the Apple targets:
  `rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim`
- **xcodegen** (`brew install xcodegen`). The `.xcodeproj` files are generated; do not edit them by hand.
- For Android and Windows: Android Studio (its bundled JDK is used), Android SDK 36 with NDK 28.2, and `brew install mingw-w64` to
  cross-compile the Windows library.
- 15 to 20 GB free disk for `core/target` and the derived-data folders.

Before any cargo command: `source scripts/env.sh` (puts the rustup toolchain on `PATH`).

## Build and test

Everyday work needs one script, for people and AI agents alike (rules for agents: `CLAUDE.md`):

```sh
scripts/dev doctor    # is this checkout current and able to build
scripts/dev setup     # once in a new worktree: Rust core and Xcode projects
scripts/dev check     # the tests your changes need (--dry-run shows them, --all runs everything)
scripts/dev shots     # pictures of every Mac screen, light and dark
scripts/dev worktrees # which worktrees are finished and which hold work found nowhere else
```

On GitHub, a pull request that touches `core/` or `kotlin/` runs the Windows checks (`windows.yml`), one that
touches `apple/` or `core/` runs `scripts/dev check --apple` (`apple.yml`), and one that touches `core/` or
`kotlin/` also runs `scripts/dev check --android` on Linux and builds the release APK, unsigned (`android.yml`).

Every night `nightly.yml` runs all of that on `main`, plus what no pull request waits for: 20,000 random sync
situations (other ones each night), the UI tests of the iPhone, Mac and Android apps, and a search for known security
holes in the Rust libraries. GitHub sends an email when something fails, and `scripts/dev doctor` shows the last
result. A pushed change of the UI tests runs them too. To run a part here: `scripts/dev nightly core`, `iphone`, `android` (needs an emulator) or `mac` (takes over
mouse and keyboard). A failed simulation names its seed: `LP_SIM_FROM=<seed> LP_SIM_SEEDS=1` repeats it.

### Worktrees

`scripts/dev worktrees` only reads and never deletes. "Finished" means that every commit and every file in it is in
`origin/main`, build output aside. The owner decides what is removed. `git worktree remove <folder>` keeps the branch;
it refuses when files are not committed, and then look again instead of adding `--force`.

### Wording

`scripts/strings check` finds strings that lack a language, `find` searches the existing wording, and `add` puts new
strings into the Apple catalogs and the Kotlin files in one go. `scripts/dev check` runs it after the app tests.

### Test versions

`scripts/try status` says what TestFlight, the owner's Mac and iPhone have and how many changes each misses; `scripts/try
build` makes a test version of `main`. The procedure is `.claude/skills/try/SKILL.md`.

### Releases

`scripts/release status` lists the public version of every app and the changes since. `scripts/release --help` and
`scripts/release_apple.py --help` show the rest: build, check and publish-ready pages. The whole procedure is
`.claude/skills/release/SKILL.md`; `release/releases.json` records which commit each released build came from.

The single commands behind the everyday ones:

### Rust core

```sh
source scripts/env.sh
export CARGO_TARGET_DIR=$PWD/core/target/ffi        # one target dir shared with build-core.sh
cd core
cargo test --workspace --features lp-sync/testkit     # all crates
cargo clippy --workspace --all-targets --features lp-sync/testkit
# Long sync simulation (release criterion: ≥ 1,000,000 random steps; 20,000 seeds ≈ 1.09 M steps, ~2.5 min)
LP_SIM_SEEDS=20000 cargo test -p lp-sync --features testkit --test sim -- --ignored --nocapture
# Replay one failing seed exactly
LP_SIM_SEED=1234 cargo test -p lp-sync --features testkit --test sim -- sim_replay --nocapture
```

### Core for the apps (XCFramework + Swift bindings)

```sh
scripts/build-core.sh release          # or debug; ~45 s after a core change, seconds otherwise
scripts/build-core.sh auto --if-needed # no-op (< 1 s) when nothing in core/ changed
```

You rarely need to run it yourself: `xcodegen generate` runs `build-core.sh auto --if-needed` first (preGenCommand), and every app scheme runs it as a **build pre-action** (log: `core/target/build-core-xcode.log`). So a clean checkout builds with just `xcodegen generate` + `xcodebuild`, and core changes are picked up on the next build. `auto` re-uses the profile of the last build (release when there is none).

### Swift packages

```sh
for p in LocalPocketKit LocalPocketCoreFFI LocalPocketRustCore LocalPocketPlatform; do
  (cd apple/Packages/$p && swift test)
done
```

### Mac app

```sh
cd apple/Mac && xcodegen generate
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct   -configuration Debug -derivedDataPath build build
xcodebuild -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-AppStore -configuration Debug -derivedDataPath build build
xcodebuild test -project LocalPocketMac.xcodeproj -scheme LocalPocketMac-Direct -configuration Debug -derivedDataPath build
open build/Build/Products/Debug/LocalPocketMac.app          # Direct build (real library in ~/Library/Application Support/LocalPocket)
```

`LocalPocketMac-Direct`: no sandbox, full file access for History (security-scoped bookmarks). `LocalPocketMac-AppStore`: App Sandbox; a file copied in Finder is recorded by name only (TC44). Release signing needs the team's certificates and, for the App Store build, the App Group profile.

### iPhone app

```sh
cd apple/iOS && xcodegen generate
xcodebuild -project LocalPocketiOS.xcodeproj -scheme LocalPocketiOS \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' -derivedDataPath build build
xcodebuild test -project LocalPocketiOS.xcodeproj -scheme LocalPocketiOS \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' -derivedDataPath build      # unit + UI tests
xcrun simctl install booted build/Build/Products/Debug-iphonesimulator/LocalPocketiOS.app
xcrun simctl launch booted com.localpocket.ios
```

Simulator builds are signed ad hoc ("Sign to Run Locally"); the App Group and Keychain work there. For a device build set `DEVELOPMENT_TEAM` and `CODE_SIGN_STYLE: Automatic` in `apple/iOS/project.yml` (see `docs/agents/ios-app.md`).

### Android and Windows apps

```sh
source scripts/env.sh && source scripts/env-kotlin.sh
export CARGO_TARGET_DIR=$PWD/core/target/ffi
scripts/build-core-kotlin.sh debug --if-needed        # Rust core and Kotlin bindings for both apps
cd kotlin
./gradlew :android:assembleDebug                      # APK in android/build/outputs/apk/debug
./gradlew :core:jvmTest :shared:jvmTest :android:testDebugUnitTest :windows:test
./gradlew :windows:snapshots                          # the Windows screens as pictures, with sample data
```

The Windows installers are built on a real Windows machine by `.github/workflows/windows.yml`. Design notes:
`docs/architecture-android-windows.md`.

## Launch arguments for testing

Mac (`LocalPocketMac.app/Contents/MacOS/LocalPocketMac <args>`):

| Argument | Effect |
|---|---|
| `-LPDataDir <path>` | Real core in that folder; secrets in files there (never touches your library or Keychain) |
| `-LPDeviceName <name>` | Device name instead of the computer name |
| `-LPMock YES` | In-memory `MockCore` with sample data and Debug ▸ Simulate iPhone |
| `-LPSnapshotDir <path>` | (Debug) render every screen light/dark, then quit |
| `-LPSelfTest <path>` | (Debug) scripted run on the real core → `<path>/selftest.log` + PNGs, then quit (`-LPStayOpen YES` keeps it open) |
| `-LPSelfTestRole solo\|reopen\|host\|join\|e2e` | Which script (default `solo`); `-LPTestPassword`, `-LPJoinInfo <host-out>/host.json` for host/join |
| `-LPE2EDir <path>` / `-LPSimulator <udid>` | (`e2e` role) folder shared with the iPhone app's test agent; simulator for screenshots |

iPhone (`xcrun simctl launch booted com.localpocket.ios <args>`):

| Argument | Effect |
|---|---|
| `-LPMock YES` | `MockCore` with a simulated Mac (Settings › Developer: add notes, Wi-Fi off, remove the iPhone) |
| `-LPFreshData YES` | (Debug) real core on an empty temporary library, in-memory secrets |
| `-LPOnboarding YES` | Show onboarding even when already in a group |
| `-LPNoClipboardCheck YES` | Don't read the clipboard on open (no paste prompt) |
| `-LPScreen history\|devices\|settings\|add\|detail:<id>` | Open on a screen |
| `-LPOffWiFi YES` | Behave as if off Wi-Fi |
| `-LPE2EDir <path>` | (Debug) cross-device test agent: runs commands written by the Mac's `e2e` self-test |

## Trying two devices

**Mac + iPhone simulator (same machine)** — the simulator shares the Mac's network, so Bonjour works:

1. `LocalPocketMac -LPDataDir /tmp/lp-mac -LPDeviceName "Test Mac"` → Devices → *Create your sync group*.
2. Install and launch the iPhone app in the simulator → *Find my Mac* → pick the Mac whose code matches the one on the Mac's Devices screen → type the password.
3. Save a note on either side; it appears on the other within a second.

The scripted version of the whole scenario (join, notes both ways, files and on-demand download, delete/restore, conflict, History isolation, removal):

```sh
E=/tmp/lp-e2e; mkdir -p $E/chan
LocalPocketMac -LPDataDir $E/mac -LPSelfTest $E/out -LPSelfTestRole e2e -LPE2EDir $E/chan \
  -LPDeviceName "QA Mac" -LPTestPassword violet-comet-2741-test -LPSimulator <udid> &
xcrun simctl launch <udid> com.localpocket.ios -LPE2EDir $E/chan -LPNoClipboardCheck YES
# then join in the iPhone UI (Find my Mac → password → Open FaveShare); results in $E/out/selftest.log
```

**Two Macs on one machine**: run two instances with different `-LPDataDir` (see `docs/agents/mac-wiring.md`, roles `host`/`join`).

**Command line**: `lp` can stand in for a device:

```sh
LP=core/target/ffi/debug/lp      # cargo build -p lp-cli
$LP --dir /tmp/lp-a init --name "CLI Mac"
$LP --dir /tmp/lp-a group create --password harbor-maple-71
$LP --dir /tmp/lp-a serve --port 47700        # then join it from an app (address 127.0.0.1:47700)
```

**Real iPhone**: build with your team (above), install, keep both devices on the same Wi-Fi; allow *Local Network* on the iPhone when asked.

## Documentation

| File | Contents |
|---|---|
| `docs/architecture.md` | Design, decisions (§14 integration decisions) |
| `docs/development-plan.md` | Milestones, tasks, release criteria (§5), test-case coverage (§6) |
| `docs/architecture-android-windows.md` | The same for the Android and Windows apps |
| `docs/protocol.md`, `docs/protocol-sync.md`, `docs/protocol-send.md` | Join/Noise/membership, sync and "Send to …" wire protocols |
| `docs/activity-log.md` | The on-device activity log: what it records and how to read it |
| `docs/release-status.md` | PRD test-case matrix (TC01–TC45), release criteria status, known gaps and risks |
| `docs/agents/*.md` | Per-component implementation notes, test results and gaps |
