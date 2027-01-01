---
name: release
description: Release FaveShare - find what users don't have yet, raise versions, write notes, build and check the packages, then publish to GitHub, the website and the stores, stopping for the user before every public step. Use when the user wants to release, ship, publish or submit a new version of any FaveShare app, asks what is unreleased, or types /release.
argument-hint: "which apps (default: all that have changes); 'status' only looks"
---

# Release

Request: $ARGUMENTS

Steps 1 to 5 are preparation: do them without asking, except the `try` skill, which asks before it merges, uploads or
installs. Nothing else in them is visible to anyone, except the pull request. **Step 6 is public: ask before each part of it.** A yes counts for the part it names, not for the next one,
unless the user names several ("publish everything").

The scripts: `scripts/release` (all apps) and `scripts/release_apple.py` (iPhone, Mac). `--help` shows the commands.
Server address, Play Console account and other private details are in your memory notes (`website-deployment`,
`app-store-launch-state`, `microsoft-store-windows`), never in this public repository.

## 1. What is out, what is not

- `scripts/release status`: public version per store, and the changes since. `scripts/release_apple.py status`: what waits
  for review. Trust these, not version numbers in the code or in notes: a build can exist and never have been released.
- Read the changes, per app. A fix in the core or in `kotlin/shared` may matter to one app only. Say what a user notices.
- An app with nothing a user notices: say so and leave it out.
- An iPhone or Mac version still in review: a new one can't be submitted until it is through or withdrawn. Withdrawing
  is the user's decision. A TestFlight build is always possible. One that is rejected or still being prepared under a lower
  number than the tried build stops `prepare` in step 6: settle it with the user now.
- "status" was the whole request: report and stop here.
- **iPhone and Mac are released as the build the user has tried**, never as one built afterwards. `scripts/try status` shows
  what is installed; whether it worked only the user can say: ask. Changes missing, an unknown commit, or not tried: do the
  `try` skill first.

## 2. Versions and notes

- New worktree or branch `release-<version>` from `origin/main`. `main`'s checks must be green:
  `gh run list --branch main --limit 6`.
- Raise the version (x.y.z, last number for fixes, middle one for features) and always the build number:

| App | File |
|---|---|
| iPhone, Mac | nothing: the test version has its numbers already (`~/.faveshare/test-builds.json`). Those in `project.yml` are for builds on this Mac only |
| Android | `kotlin/android/build.gradle.kts`: `versionName`, `versionCode` |
| Windows | `kotlin/windows/build.gradle.kts`: `packageVersion`, and `Version.kt` (a test compares them) |

- Notes: what changed for the user, in plain words, one line per change, nothing internal.
  - Google Play: `release/google-play/<locale>/release_notes.txt`, every locale, at most 500 characters.
  - App Store: `release/app-store/whatsnew.json`, every locale. Never name Android or Windows there: Apple rejects it.
  - GitHub: `release/v<version>/notes.md` in English, Simplified and Traditional Chinese, with how to install
    (last one: `gh release view --json body`).
- **Show the user the notes in their language and in English, and wait for the OK.** Build in the meantime.

## 3. Build

Files go to `release/v<version>/` (ignored by git). Commit the version change first, so that the build has a commit.

- Android: `scripts/release android release/v<version>` (a few minutes; the key comes from the Keychain).
- iPhone and Mac: built already, by the `try` skill.
- Windows is built by GitHub from `main`: merge the version change first (its own small pull request, with the user's OK),
  wait for the Windows run, then `scripts/release windows release/v<version>`. It refuses installers of other code.

## 4. Check

- The build commands end with `scripts/release check`: version, signature, 16 KB alignment, and that no user name,
  computer name or email of this Mac is inside. **A ✗ is never published**; fix the cause and build again.
- Android: `scripts/release upgrade <live>.apk <new>.apk --shots <folder>`. The live APK is on the website. Look at the
  pictures. When the release changes how data is stored or repaired, run it with `--pause` in the background and put such
  data in first.
- `scripts/dev check --base <commit of the last release>`.
- iPhone: the user's own phone runs the version without the subscription. Has anyone opened the TestFlight one (an internal
  tester, another phone) and looked at Settings › Subscription? If not, say so plainly.
- Android and Windows have no test version: say what nobody tried on a real device. The user decides whether to publish anyway.

## 5. Get the pages ready

- `scripts/release site release/v<version>`: links, versions and checksums in all pages. Commit.
- `scripts/release page release/v<version> release/v<version>/notes.md --tag v<version>` into a file, then
  `gh release create v<version> --draft --target <commit> --title "Android x · Windows y" --notes-file <file>` with the
  .apk, .msi and .exe. **Never the .aab or .msix, and never an iPhone or Mac file**: those apps are paid.
- Add the new builds to `release/releases.json` with the commit they were built from (iPhone, Mac: in `~/.faveshare/test-builds.json`).
- Open the pull request. Don't merge it: `main` must not link to files that are not there yet.

## 6. Publish: stop and ask before each part

Report first: versions, notes, what was checked, what was not. Then, in this order, each after a yes:

1. **GitHub:** `gh release edit v<version> --draft=false --latest`, then download each file once without signing in and
   compare the checksum.
2. **Website:** installers first, pages second. Let the server fetch the installers from the GitHub release and compare the
   checksums there. Back up the pages that change, upload only those (`rsync --files-from`), keep old installer names as
   links to the new files. Then compare every changed page with the commit, and open the download page once.
3. **Merge** the pull request, once its checks are green.
4. **Google Play:** Chrome with the user's own sign-in, Production → new release → the .aab → notes → review. Files over
   10 MB don't fit the upload tool: serve the folder on 127.0.0.1 for `play.google.com` only and attach it with page
   script, compare the checksum, and stop that server afterwards. Tell the user the rollout share and the warnings shown before the last click.
5. **iPhone and Mac:** the build is in TestFlight since the `try` skill. `prepare`, look at the store page, then `submit`. Each
   needs its own yes; `--approved` states that you have it.
6. **Microsoft Store:** Partner Center in Chrome, the .msix. Look at the state of the last submission first.

Never enter passwords or codes: the user signs in.

## 7. Close

- `scripts/release status` again. Google Play, Apple and Microsoft take hours to days: say what is live and what waits.
- Update the memory notes: versions, states, next build numbers. No keys.
- Something was slow, wrong or done by hand: put it into the scripts or this file, in its own commit.
