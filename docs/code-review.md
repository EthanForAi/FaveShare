# Code review

`/feature` and `/fix` have every change reviewed after the tests pass and before the pull request. The one who wrote it
reads past the same gap twice, so the reviewer is a fresh agent.

## How to start it

Commit first: the review reads `origin/main...HEAD`. Start one agent (`Agent`, `general-purpose`, model `opus`) and give it:

- the worktree and the range `origin/main...HEAD`,
- what was agreed with the user, or for a bug the report and the cause, as facts: what must be true now,
- "Read `docs/code-review.md`, then run the `code-review` skill with `<level> origin/main...HEAD`. Change no files, commit
  nothing, post nothing, build no app. For each finding: file and line, what goes wrong with which steps, and how sure you are."

Don't tell it how you built it, what you are proud of or where you have doubts: it would look there and nowhere else.

| Change | Level |
|---|---|
| Only wording, translations, documents, tests or how something looks | `low` |
| Everything else | `medium` |
| Sync, crypto, pairing, Keychain, database, deleting, moving or sharing anything, subscription | `high` |

## What to look for here

Tests rarely find these, and here they hurt most:

- **Data:** can anything be lost, overwritten or deleted that the user didn't mean? Two devices changing the same thing while
  apart, a crash halfway, a full disk, "undo" and Recently deleted.
- **The wrong one:** does an action hit the item, collection, device or person the user pointed at, also when the selection,
  the list or the screen changes in between? Can something from **Only me** reach a Team?
- **Older versions:** what does a device without this change do with what this one now sends or stores, and the reverse?
- **Private:** clipboard text, favorite contents, file names, passwords or keys in a log, an error message or a file others
  can read; new traffic to anything but the user's own devices.
- **Siblings:** iPhone and Android, Mac and Windows: same rule, same limits, same wording?
- **Waiting:** work on the main thread, a second tap while the first still runs, an answer that arrives after the screen is gone.
- **Removed code:** why was it there? `git log -S'<a line of it>' -- <file>` and `git blame origin/main -- <file>`: it may be
  the fix of an earlier bug that now comes back.
- **Tests:** would each new one fail if the feature broke? Was one weakened, skipped or deleted?
- The rules under "Never" and "Ask first" in `CLAUDE.md`.

## What to do with the result

- Check every finding against the code before acting; a reviewer can be wrong. Real: fix it, with a test that failed
  before where one can show it. Not real: one line why.
- A real problem that was there before the change: don't mix it in. Report it to the user.
- Fixes that changed more than a few lines are reviewed once more, only what is new. Then `scripts/dev check` again.
- What stays open or unsure goes to the user in plain words, never only into the pull request.
- Pull request and report: one or two lines: the level, how many findings, what was fixed, what stays open. "Nothing
  found" is a result too. A review that didn't run is reported as not run.
