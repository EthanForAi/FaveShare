# Translation brief: FaveShare (macOS + iPhone app)

FaveShare saves the things people send again and again (product photos, videos, PDFs, quick replies,
company details for forms) and shares them in two taps from a Mac or iPhone. Favorites sync directly
between the user's own Mac and iPhone over their Wi-Fi, end-to-end encrypted. No account, no cloud.
The Mac app also has Clipboard History and a Quick panel (⌘⇧V).

New strings for one feature: follow the rules below and write one file for `scripts/strings add` (it checks them).
For a whole new language, work in a scratch folder (call it L10N) prepared with `python3 scripts/l10n_merge.py --extract L10N`,
which writes `source.json` (every string to translate) and `store-en.json` (the English App Store text).

## Your two outputs
1. `L10N/<LANG>.json`: one JSON object, `{ "<key>": "<translation>", ... }`, with EVERY key of
   `L10N/source.json` copied exactly (byte for byte) except keys ending in `CFBundleName` or
   `CFBundleDisplayName` (skip those). Each source entry has `en` (the English text to translate),
   `zh_Hans` (the existing Simplified Chinese translation, useful as a second reference for meaning),
   `apps` (mac / ios / share = iPhone Share Extension) and sometimes a `comment`.
   Keys starting `plist:` are system permission prompts / copyright line.
2. `L10N/store-<LANG>.json`: App Store text translated from `L10N/store-en.json`, same fields.
   Write it as native marketing copy, not word-for-word. Limits (characters): name 30 (keep it
   "FaveShare" or "FaveShare" plus a short native tagline only if it fits), subtitle 30,
   promotional_text 170, keywords 100 (comma-separated, NO space after commas, no app name, no
   competitor or third-party brand names, choose the words people in that market would actually
   search for), descriptions 4000. Keep the "•" bullets, section headings in capitals where the
   script has case, and the line breaks.

Write the JSON with a script or carefully by hand; it must be valid UTF-8 JSON.

## Rules
- Use Apple's own terminology for <LANG> in iOS/macOS (Settings, Share, Copy, Paste, Photos, Files,
  Finder, Wi-Fi, Local Network, Keychain, menu bar, App Store, share sheet, Recently Deleted) and
  Apple's usual register and form of address for <LANG>.
- Keep consistent product terms: Favorites (the saved library), History (clipboard history),
  Collections, Devices, sync group, group password, Recently deleted, Quick panel, pin.
- Keep unchanged: FaveShare, Mac, iPhone, macOS, iOS, Bonjour, WeChat, WhatsApp, Telegram, URLs,
  keyboard symbols (⌘ ⇧ ⌥ ⌃), emoji, and text that is clearly code or a file name.
- Placeholders (%@, %lld, %d, %1$@ …) must all stay, same kinds and count. If <LANG> needs a
  different order, use positional forms (%1$@, %2$lld) for ALL placeholders in that string.
- Plurals: strings have no plural variants, so phrase counts so that they read correctly for any
  number (e.g. "Favorites: %lld" style, or the form your language uses with numerals).
- Keep `**bold**` markers (same number of `**`), line breaks (\n) and any leading/trailing space.
  For CJK/Thai text, put punctuation outside the closing `**` (CommonMark does not bold "**…。**x").
- UI strings should be short: buttons and labels about as long as the English where possible.
- Do not invent features; translate what the English says.

## Check
Run `python3 -I scripts/l10n_check.py L10N <LANG>` and fix everything it reports until it prints OK.
Then read through your translations once more for natural wording and consistency.
Report back in 3 lines at most: OK line from the checker, and any strings you were unsure about.

## Merge
`python3 scripts/l10n_merge.py L10N` writes every `<lang>.json` into the five string catalogs and
every `store-<lang>.json` into `release/app-store/{ios,mac}/metadata/<locale>/`. Then regenerate the
Xcode projects (`xcodegen generate` in `apple/Mac` and `apple/iOS`) and build.
