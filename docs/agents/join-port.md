# Join/removal port to Android and Windows (aw-join)

Goal: bring the 2026-11-28 decisions (invitations and Ask to join only; no password, QR or
change-password; teammates removed only as a whole person) to the Kotlin apps, matching the
Apple implementation in the four-device-tests worktree (read only).

## Log

- Step 1 (l10n): applied the Apple catalogs' changes (base four-device HEAD -> its working
  tree) to this branch's iOS and Mac catalogs at JSON level (keeps this branch's Android/PC
  keys); regenerated Compose strings. Android.xcstrings: dropped overrides of removed iPhone
  strings and the QR camera strings; added the "This phone stops syncing ... ask to join."
  override in all 21 languages (first two sentences from the old Android wording, last from
  the new iPhone translation).
