---
name: try
description: Put a test version of what is on main onto the user's own Mac and iPhone, before anything becomes public - build it, TestFlight, install, and say what to try. Use after a merge that changed the Mac or iPhone app, when the user asks whether their phone or computer has the latest version, wants to try a change on a real device, or types /try.
argument-hint: "'status' only looks"
---

# A test version on the user's devices

Request: $ARGUMENTS

Merging puts nothing on any device. This step does, and it comes before `/release`: what only real devices can show is
found here, not by users.

## 1. What is there, what is missing

- `scripts/try status`: TestFlight, this Mac, the user's iPhone, and how many changes each misses.
- "Is it on my phone?" is a question: answer it, offer the rest, and stop.
- Pull requests that belong to it and are not merged: say which. Merging needs the user's word.
- `main`'s checks are green: `gh run list --branch main --limit 6`.

## 2. Build

- In a worktree whose app code is that of `origin/main`, nothing else of this project building: `scripts/try build` in the
  background, about 10 to 15 minutes; with `--feature` when something new is in it, not only fixes. It takes the next free
  numbers and its folder, `release/build<number>`, by itself: no commit, no pull request. After a failure, the same command
  again. Ask for step 3 meanwhile.

## 3. Install: ask first

One question may name all of it: TestFlight (the internal testers get it too), this Mac, the iPhone. Not App Store review.

- **TestFlight:** `scripts/release_apple.py upload release/build<number> --approved`. Apple needs some minutes:
  `scripts/release_apple.py status` until both are VALID.
- **Mac:** only through the TestFlight app → FaveShare → Update. Never copy a build made here over it: another signature
  loses access to the keys in the Keychain. The app restarts: unsaved text in it must be saved first.
- **iPhone:** `scripts/try phone release/build<number> --approved`, unlocked and near this Mac. It is the version without the
  subscription; the one from TestFlight would stop syncing without one. The library stays.
- `scripts/try status` again: both "up to date".

## 4. Say what to try

- At most five things, each: what to do on which device, and what must happen. First what no test could show: two
  devices, Wi-Fi, share sheet, permissions. Take them from the pull requests ("not verified").
- Ask how it went: installed is not tried. Something is wrong: use the `fix` skill. All fine: the next step is `/release`, if
  the user wants it. It submits this very build, so keep the folder.
- Write into the memory note: the build number, and what the user said about it.
