# FaveShare

Send, save and share between your own devices, with no account and no server. One Rust core, four apps.

| Path | What |
|---|---|
| `core/crates/` | Rust core: `lp-model` → `lp-store`, `lp-crypto`, `lp-sync`, `lp-net` → `lp-node` → `lp-ffi` (bindings), `lp-cli` |
| `apple/Packages/`, `apple/Mac`, `apple/iOS` | Shared Swift, Mac app, iPhone app with Share Extension |
| `kotlin/` | `core`, `shared`, `android`, `windows` (Compose; Windows also runs on this Mac) |
| `website/` | Static site in English, `zh-hans`, `zh-hant` |
| `docs/` | `architecture.md`, `protocol*.md`, `activity-log.md`, `parity/`. `docs/agents/` holds old work notes: history, not instructions |

## Commands

```sh
scripts/dev doctor           # is this checkout current and able to build
scripts/dev setup            # once in a new worktree
scripts/dev check            # tests for what you changed; --dry-run shows which
scripts/dev shots            # pictures of every Mac screen
scripts/dev worktrees        # which worktrees are finished, which hold unsaved work; only reads
scripts/strings check        # all wording in all 21 languages; `find` and `add` too
scripts/release status       # what is public, what users don't have yet, and what is on the owner's devices
scripts/device-logs.sh tail  # activity log of a connected iPhone (development build)
```

For a single command, first `source scripts/env.sh` (cargo is not on the default PATH) and
`export CARGO_TARGET_DIR=$PWD/core/target/ffi` (shares the build with the apps). More in `docs/development.md`.

## Working here

- Start from `origin/main` in your own worktree. Other sessions work in the other worktrees: don't edit, clean or
  remove them. At most two or three worktrees should build at once; each needs 15 to 20 GB.
- Bugs: use the `fix` skill. Reproduce with a failing test first.
- After a merge that changes the Mac or iPhone app: offer to put it on the user's own devices (`try` skill). They try it
  before anything becomes public.
- Releases: use the `release` skill. It stops for the user before every public step.
- Features: use the `feature` skill. Agree on what it does before writing code. Test every path and how the feature
  interacts with existing ones (Only me / Team, History, Send to …, offline, subscription). Each test says `// Case:`
  and `// Expected:` with exact outcomes. Never weaken a test to pass.
- A change in one app usually belongs in its sibling too: iPhone ↔ Android, Mac ↔ Windows.
- Done means `scripts/dev check` passes. Say plainly what was not verified, above all on real devices.

## Never

- Add a server, account, relay, analytics or other remote service. Devices talk only to each other.
- Rename `com.localpocket.*` ids, the `LocalPocket` data folder, the Keychain service or `_localpocket._tcp`. Users'
  data and pairings hang on them. Only the name people see is **FaveShare**.
- Run a development build against the real library. Give it `-LPMock YES` or `-LPDataDir <temporary folder>`.
- Log clipboard text, favorite contents, file names or passwords.
- Commit anything personal: the repository is public (AGPL-3.0). No real names, screenshots or logs of a real library,
  device ids or keys. New dependencies need a license that fits AGPL-3.0.
- Hand-edit generated files: `.xcodeproj` (xcodegen), the UniFFI bindings, Kotlin strings (`scripts/l10n_export_*.py`).

## Ask first

Sync protocol, database schema, public wording, app store submissions, deploying the website, deleting branches,
worktrees or user data.

## Words

Say **Team** and **Only me**, not Family or Private. A Team has no roles; everyone is trusted equally. Text exists in
English, Simplified and Traditional Chinese: add all three. The apps have 21 languages: add new text to all of them with
`scripts/strings add`.
