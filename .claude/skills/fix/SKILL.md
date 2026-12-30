---
name: fix
description: Fix a FaveShare bug from a one-line report to a reviewable commit - reproduce it with a failing test, fix the root cause, check the other platforms, verify. Use when the user reports that something in FaveShare is broken or wrong, or types /fix.
argument-hint: "what goes wrong, on which device; screenshots or log paths if there are any"
---

# Fix a bug

Report: $ARGUMENTS

The user reports a symptom and wants to come back to a finished, proven fix. Work through the steps
without asking, unless a step below says to ask or a missing fact changes what you would do.

## 1. Start from current code

- `git fetch origin`, then a new worktree on a new branch `fix/<short-name>` from `origin/main`.
  If the session already sits in a clean worktree made for this bug, use that one.
- Check that the bug is not already fixed on an unmerged branch:
  `git log --oneline --all --since='6 weeks ago' -- <file>` for the files you suspect. If it is, say so and stop.
- `scripts/dev doctor`, then `scripts/dev setup` when an Apple app or its core is involved.

## 2. Find the cause

- Logs come first when devices are involved. iPhone development build:
  `scripts/device-logs.sh tail -n 300`. Sent from the phone's Settings: `scripts/device-logs.sh received -n 300`.
  The areas and lines are explained in `docs/activity-log.md`.
- Say which version the bug was seen on. It may differ from `main`.
- State the cause as `file:line` plus the evidence for it. A guess that fits is not a cause: name what would
  show it wrong, and check that.

## 3. Prove it with a failing test

- Put the test at the lowest layer that shows the bug (core before app), with the usual comments:
  `// Case:` start state and action, `// Expected:` the exact outcome.
- Run it and see it fail **for the reason you named**. Keep that output for the report.
- If no automatic test can show it (system share sheet, permission prompts, real Wi-Fi), say why, and write the
  shortest steps to see it on a device. Test the part of the logic that can be tested.

## 4. Fix it

- Fix the cause, with the smallest change that does so. No drive-by refactoring.
- Look for the same mistake on the other platforms: iPhone and Android follow each other, so do Mac and Windows
  (`docs/parity/`). Fix it there too, or say why it can't happen there.
- Existing user data that the bug already damaged: say whether it repairs itself.
- **Ask first** before changing the sync protocol, the database schema or wording users see.

## 5. Verify

- `scripts/dev check` must pass. Never weaken, skip or delete a test to get there. A test that failed before your
  change as well: show that on `origin/main`, and report it.
- Mac screens changed: `scripts/dev shots`, and look at the pictures yourself, light and dark.

## 6. Hand over

- Commit on the branch: the symptom and cause in the message, not just the change.
- Push and open a pull request only when the user asked for one. Never merge.
- Report in the user's language, short: the cause, what changed, the test that failed before and passes now,
  what `check` ran, and **what is not verified** with the exact steps to try on a device.

## 7. Leave the road better

If something cost you time that will cost the next session time too (a trap, a missing command, an outdated
instruction), fix it in `scripts/dev`, `CLAUDE.md` or this file in a separate commit, and mention it in one line.
