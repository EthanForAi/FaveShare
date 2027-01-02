---
name: feature
description: Build a FaveShare feature from a one-line wish to a reviewable pull request - look at what exists, propose it and settle the open decisions once, then build it on every platform with tests, translations and pictures. Use when the user wants something new in FaveShare or wants something to work differently, or types /feature. Not for something that is broken (use fix).
argument-hint: "what you want to be able to do, in your own words"
---

# Build a feature

Wish: $ARGUMENTS

The user decides **what** it does and how it reads; you decide how it is built. They are asked once, in step 2,
and come back to a finished feature. Don't write product code before that answer.

## 0. One feature, one session

The user has a permanent session "features" under FaveShare in the sidebar. Every feature is a session of its own, folded
under it and named after what they typed. Only in the desktop app: without the `ccd_*` tools (terminal, cloud), or when
the brief says this session is already the feature's own, go to step 1.

- **This is the session "features", or one that already worked on something else:** start a new session for it without
  asking (`start_session`, `user_asked`, `fresh`, own worktree), one per feature when the message names several. It nests
  under the session that starts it. Tell the user with a link and stop here: the work happens there. Its brief: the
  user's words unchanged, what this session knows about it (screenshots and logs by path), and "Run `git fetch origin`
  and `git switch -c feature/<short-name> origin/main`, then follow `.claude/skills/feature/SKILL.md` from step 1. This
  session is already the feature's own". The branch the app starts from can be too old to have this file. If the user says
  to do it here, do it here. If the start is refused, say so, and that the same command in a new session works too.
- **A new session that has done nothing else:** it is the one. Name it (`set_session_title`, `self`), then step 1. It can't
  be folded under "features" from here; the user can, with "Nest under" in its menu.
- **Name:** the user's own words after `/feature`, without the command. Over 60 characters: shorten, keep their language
  and what tells it apart. No words after the command: ask what it is about first, then name it.

## 1. Look before proposing (`git fetch origin` is fine, change nothing else)

- What the user wants to get done, in one sentence. The wish may name a solution; keep the need behind it in mind.
- What does each app do today, for this and for the closest thing it already has (the same action for one item, the
  same gesture on another screen)? This finds the most. The code decides; `docs/parity/` is an older snapshot. Screens:
  `apple/iOS/LocalPocketiOS/Features/`, `apple/Mac/LocalPocketMac/Views/`, and `ui/` in `kotlin/android/src/main` and
  `kotlin/windows/src/main`. Often one app has it and its sibling doesn't: then copy how it looks and reads there.
- Is someone on it already? `git branch -a --no-merged origin/main`, and `git log --all --oneline -i --grep=<English word>`.
- Earlier decisions in your memory notes and `docs/architecture.md`. Don't propose what was turned down before
  without saying so.
- Where it touches what exists. Go through this list and note the rows that matter, usually two to four; step 3 needs
  them again:

| Existing part | Ask |
|---|---|
| Only me / Team | Who sees it? What happens when a collection changes sides, or a person is removed? |
| Two devices | What shows on the other device, and when? Changed on both while apart? |
| Older versions | What does a device without this feature do with it? |
| Offline, app in the background | Does it wait, fail, or say so? |
| History ↔ Favorites | Does it apply to both? History never syncs. |
| Send to … and the share sheet | Can it start there? The iPhone's share sheet can't open the library. |
| Large files, files not downloaded yet | What if only the thumbnail is here? |
| Subscription (iPhone, Mac) | Free or paid? What happens when it ends? |
| Recently deleted | Can it be undone? |
| Several items selected | Does it work for many at once? |

## 2. Propose, then wait

One message in the user's language, no code words, readable in a minute. Leave out a part that has nothing to say.

- **What you will be able to do:** two or three sentences, as a person uses it.
- **How it looks:** only when a screen changes: one sketch with the real words in it. Plain text will do for a button or
  a menu; draw it when the layout is the question. The sibling app needs a sentence, not a second sketch.
- **Where:** iPhone, Android, Mac, Windows: new, already there, or not, and why.
- **New wording** in English, 简体中文 and 繁體中文, as people will read it ("3 moved to “Recipes”", not "%lld moved…").
  First `scripts/strings find <word>`: use words the apps already use.
- **Not included**, so that nobody is surprised.
- **Noticed on the way:** something that is wrong today and stays as it is. One line, not a part of this feature.
- **Decisions**, last, because they are what the user answers: at most three, each with your recommendation, and only
  what changes what the user gets. A change of the sync protocol or the database schema is always one of them, with what
  it means for devices that aren't updated.

Then stop. No answer, no code. When the wish needs a server, an account or a remote service: say that FaveShare has
none, and propose what works between the devices.

## 3. Write the cases first

- New worktree and branch `feature/<short-name>` from `origin/main`; `scripts/dev doctor`, `scripts/dev setup`.
- List the cases before the code: the normal way, every branch, limits (nothing, one, many, very long, very large), errors,
  and each row noted from the table in step 1. One line each: start and action → exact outcome.
- They become the tests, with `// Case:` and `// Expected:`.

## 4. Build from the inside out

Core → bridge (`lp-ffi`, Swift and Kotlin) → shared code → apps. Each layer with its tests before the next, one commit per
layer that works on its own.

- Rules live in the core or in shared code, once. Screens only show them.
- iPhone and Android do and say the same, so do Mac and Windows; use the control each platform is used to.
- Errors say what to do next. Nothing fails silently.
- New text in the code is its English wording. Then all languages at once: `scripts/strings add <file>.json`, translated by
  `docs/translation-brief.md`.
- Log what was tapped and the outcome (`docs/activity-log.md`), never content, names of files or people.
- Something turns out different from what was agreed: small and in the spirit of it, decide and report it.
  Otherwise ask.

## 5. Verify

- `scripts/dev check` passes. Read each new test once more: would it fail if the feature were broken?
  Break the feature once on purpose for the most important one.
- Look at every changed screen yourself, with sample data, light and dark, in English and one Chinese:

| App | How |
|---|---|
| Mac | `scripts/dev shots`, `--lang zh-Hans` |
| Windows | in `kotlin/`: `./gradlew :windows:snapshots` |
| iPhone | simulator, launched with `-LPMock YES`, `-LPScreen …` to open a screen |
| Android | emulator: `:android:connectedDebugAndroidTest` (`ScreensUiTest`), or the debug app |

- Cut-off text, the longest language (German), large text on the phones.
- Two devices are involved: run the core test with two real nodes, and list what only real devices can show.

## 6. Have it reviewed

Commit, then follow `docs/code-review.md`: a fresh agent reviews the whole branch, you check and fix what it finds. Give it
the proposal as the user agreed to it. A finding that would change what was agreed is the user's to decide.

## 7. Hand over

- Update what describes it: `docs/protocol*.md`, `docs/parity/`, `docs/test-journeys.md`.
- Push the branch and open a pull request: what it does, pictures with sample data only (public repository: add
  `-LPDeviceName "MacBook Pro"`, the Mac pictures otherwise show this Mac's name), what was tested. Never merge.
- Report in the user's language, short: what they can do now and where, pictures, what differs from the proposal, what the review found, what no
  one tried on a real device with the exact steps to try it. Merged is not
  installed: once the user had it merged, offer the `try` skill. It reaches users with the next `/release`.

## 8. Leave the road better

What cost time and will again (a trap, a missing command, a wrong instruction): fix it in `scripts/`, `CLAUDE.md` or this
file, in a commit of its own.
