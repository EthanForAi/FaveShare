# Android and Windows — progress log

Design: [../architecture-android-windows.md](../architecture-android-windows.md). Branch `android-windows` (worktree `.claude/worktrees/android-windows`), started from `main` 465a516 on 2026-11-28.

Every agent appends to this file when it finishes a step: what was done, what was verified (commands and results), what is left. Anyone resuming (for example after a usage-limit pause) starts here and does not redo steps marked done.

## Plan

| # | Step | Branch / worktree | Status |
|---|---|---|---|
| 1 | Design (architecture-android-windows.md) | android-windows | done 2026-11-28 |
| 2 | Foundation: core portability, cdylib, build-core-kotlin.sh, Gradle project, :core bindings + wrapper, :shared models/state/theme/strings | android-windows | pending |
| 3 | Cross-platform test plan (test-plan-cross-platform.md) + test_catalog.py reads Kotlin | aw-tests | pending |
| 4a | Android app (:android) | aw-android | pending (after 2) |
| 4b | Windows app (:windows) | aw-windows | pending (after 2) |
| 4c | Apple apps show Android/Windows devices | aw-apple | pending |
| 5 | Automated cross-platform tests (emulator ↔ Mac ↔ desktop ↔ simulator) | — | pending |
| 6 | Full test run, bug fixes, regression | — | pending |

## Log
