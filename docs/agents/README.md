# Rules for parallel implementation agents (November 2026, no longer in force)

> **History, not instructions.** The first version was built by several agents in one shared checkout, and these were
> their rules. Work now happens in one worktree per task: follow `CLAUDE.md` in the repository root and use
> `scripts/dev`. The other files in this folder are notes from that time; commands and test counts in them may be old.

Several agents work in this repository **at the same time, in the same checkout**. These rules keep them from breaking each other's work.

## Read first

1. `docs/architecture.md` — the design you are implementing. Follow it unless a rule below or your brief says otherwise.
2. `docs/development-plan.md` — task IDs and "done when" conditions.
3. `PRD-Clipboard-Favorites-LAN-Sync-v1.2-EN.docx` — product requirements (extract with `textutil -convert txt -stdout <file>`). Test cases TC01–TC45 are at the end.
4. `prototype/localpocket-prototype.html` — the clickable design reference (screens, wording, colours, flows).
5. Shared contracts you build against (owned by the lead; **read-only for you**):
   - Rust: `core/crates/lp-model` (ids, clock, version vectors, records, `SyncStore`, `AssetStore`, `GroupAuthority`, frame channel traits, events, errors).
   - Swift: `apple/Packages/LocalPocketKit` (`LocalPocketCore` protocol, models, `MockCore`) and `apple/Packages/LocalPocketUI` (design tokens).

## Ownership

Edit **only** the paths your brief gives you. Never edit, format or "fix" files outside them, including `Cargo.lock` by hand, the workspace `core/Cargo.toml`, `lp-model`, `LocalPocketKit` or `LocalPocketUI`.

If you need a change in a shared contract, do not make it. Write the exact change you need (file, signature, reason) under "Contract requests" in your notes file and work around it locally (for example a local trait or adapter) until the lead applies it.

## Environment

- Rust is installed through rustup. Before any cargo command: `source scripts/env.sh` (from the repo root).
- Use **your own target directory** so builds don't block each other: `export CARGO_TARGET_DIR=core/target/<your-agent-name>` (absolute path is fine).
- Build and test only your crates: `cargo test -p <your-crate>` from `core/`. Do not run `cargo build --workspace`: other crates may be mid-edit.
- Dependencies: add crate-specific dependencies to **your own** crate's `Cargo.toml` with explicit versions. Pick versions that were published at least two weeks ago (any version you already know is fine). Prefer well-known crates (RustCrypto, tokio, rusqlite, snow, proptest).
- Xcode 26.4, Swift 6.3, macOS 26 host, iOS simulators available (`xcrun simctl list devices`). Project files are generated with **xcodegen** from `project.yml`; do not hand-edit `.xcodeproj`.
- Disk space is limited (about 20 GB free). Do not create extra simulators or copies of large files. Use `-derivedDataPath apple/<YourDir>/build` for xcodebuild so it can be cleaned.
- No network access beyond crates.io / package registries. Do not add analytics or remote services.

## Git

Do **not** commit, stash, reset, checkout or otherwise run state-changing git commands. The lead commits. `git status` / `git diff` are fine.

## Quality bar

- Real implementations, not stubs. If something genuinely cannot be finished, leave it compiling, clearly marked `TODO(<agent>)`, and list it in your notes.
- Tests for every non-trivial behaviour, mapped to PRD test cases where possible (`// TC12`).
- No `unwrap()` on data from disk or network in Rust; return `CoreError`.
- Never log clipboard text, favorite bodies, file names or passwords.
- Keep public APIs documented with short doc comments.

## When you finish

Write `docs/agents/<your-agent-name>.md` with:
1. What you built (modules, public API summary).
2. How to build and test it (exact commands) and the test results.
3. Deviations from the architecture and why.
4. Contract requests (if any).
5. Known gaps / TODOs, honestly.

Then reply with a short summary (under 300 words) of the same.
