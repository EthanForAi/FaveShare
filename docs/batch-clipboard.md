# Batch clipboard for "Send to …" (evaluation and design)

Request (2026-12-03): on the phone, pick several photos, videos and files in the share sheet and
send them to a Mac or Windows PC. There, put **all of them on the clipboard as one batch**, so one
Cmd+V / Ctrl+V pastes them all (2 photos + 3 documents + 1 video = 6 files). When the user copies
something new on the computer, FaveShare cleans up the temporary files of the previous batch,
never the phone's originals and never anything already pasted or saved elsewhere.

**Verdict: feasible, no blocker.** Most of the path already exists (the spec's clipboard rule says
"several items → all the files"). What was missing or risky, and what this change adds:

1. A batch on the clipboard could break by itself: its files are links in FaveShare's `named/`
   folder that any later History thumbnail or Copy removed once they were an hour old, while they
   were still on the clipboard. Now the batch owns its folder until the clipboard has changed.
2. Cleanup on the next copy, with a **15-minute grace period** (below: deleting at once can break
   a paste still in progress).
3. On the Mac, every picture in a mixed batch also carried its image data (and a TIFF copy):
   20 photos meant hundreds of MB in memory, and apps that take "an image" pasted only the first
   one. A batch is now files only, like Windows already did.
4. Duplicate names in one batch (two `IMG_0001.HEIC`) are made unique ("IMG_0001 2.HEIC") so a
   paste into one folder doesn't stop at a "Replace?" question.
5. Android lost each item's type in a mixed share (the intent's type is `*/*`), so photos and
   videos arrived as "File". Each item's own type is now used.
6. The iPhone share sheet accepted at most 20 items (10 videos). Raised to 50 (20 videos).
7. **Items shared one at a time add up** (added 2026-12-03 after the first device test: some
   share sheets, such as WeChat's or a single photo's, take one item per share, and each send
   replaced the last on the clipboard). A send that arrives within **1 minute** of the last one,
   while that batch is still on the clipboard, joins it: the clipboard then holds all of them.
   See §4a.

## 1. What already worked (checked in code)

| Piece | State before this change |
|---|---|
| iPhone Share Extension | Accepts mixed images, movies, files, text, one web URL (`NSExtensionActivationRule`: 20 images, 10 movies, 20 files, 20 attachments). Each file is streamed to a temp folder with `loadFileRepresentation` (hard link, else copy), never read into memory, so many large videos stay within the extension's ~120 MB memory limit. All items go in one `send`. |
| Android share target | `ACTION_SEND_MULTIPLE` with `*/*`; every stream is copied to the cache and sent in one `send_items`. **Bug:** each item took the intent's overall type, so a mixed share (`*/*`) or `image/*` lost the per-item type. |
| Protocol | 1–100 items per send, files in order, each verified by SHA-256; resume; "already here". |
| Receiver (core) | One History row per item (`sent = 1`), the file in the asset store (stored by hash, no name). One `SentItemsArrived` event with all ids. |
| Mac | `SentClipboardPlan` → `.files(ids)` → one `NSPasteboardItem` per file (`fileURL`) via `writeObjects`, marked as FaveShare's own write. Each file is `core.clipContent(id)` = a hard link `named/clip-<id>/<real name>` to the asset (the earlier race that leaked hash-named files is fixed there). **But:** pictures in a batch also got image + TIFF data. |
| Windows | `SentItems.plan` → `Files` → Win32 `CF_HDROP` with every path + `Preferred DropEffect` = copy + FaveShare's own-write format, written in one `OpenClipboard` session (raw Win32 via JNA, not AWT). Image data only for a single picture. |

## 2. How apps paste a batch of files

**Mac (`NSPasteboard`, one item per file URL):**

| App | Paste of N file URLs |
|---|---|
| Finder | Copies all N (an independent copy, APFS clone or full copy). Cmd+Option+V *moves* them: it moves our link out of FaveShare's folder, which is fine (the moved file is the user's now; History keeps its own). |
| Mail, Messages, Notes | Attach all N. |
| Slack, Teams, WeChat, Discord | Attach / upload all N (Electron/Chromium reads the files when the message is sent, see §4). |
| Chrome, Safari, Firefox (web pages) | `clipboardData.files` gets the files; sites that accept pasted files take all (Gmail, ChatGPT, Claude.ai). Some sites take only images. |
| VS Code editor | Inserts paths / Markdown links (its "paste as" setting); the Explorer view copies files. |
| Terminal, iTerm (Claude Code, other AI CLIs) | Pastes the N paths (quoted); the tool reads them later (§4). |
| Image-only apps (Preview "New from Clipboard", Photoshop) | Need image data; a batch has none, so they take nothing. Deliberate (§3). |

**Windows (`CF_HDROP` + `Preferred DropEffect` = copy):**

| App | Paste |
|---|---|
| Explorer / desktop | Copies all N (copy, not move, thanks to the drop effect). |
| Outlook (classic and new) | Attaches all N. |
| Teams, Slack, WeChat, Discord | Attach all N. |
| Chrome, Edge, Firefox | `clipboardData.files` gets the files (Chromium reads `CF_HDROP`). |
| Office documents (Word, PowerPoint) | Insert the files as icons/objects; pictures are not inlined from `CF_HDROP`. |
| Terminals | Windows Terminal pastes nothing for `CF_HDROP` (text only). Known limitation. |

AWT `DataFlavor.javaFileListFlavor` was not used: the app writes Win32 formats itself (it needs
the own-write marker and the drop effect in the same clipboard session, which AWT can't do).

## 3. Images in a batch: the rule

Kept from the spec, applied the same on both computers:

- only text items → their texts, joined with a newline;
- **exactly one picture and nothing else → the picture's image data + its file** (pastes into
  chats, documents, image editors and AI tools);
- **anything else → all the files, no image data** (text items are left out; they're in History).

Why no image data in a batch: an `NSPasteboardItem`/`CF_DIB` image is "the" image of the
clipboard. Apps that prefer image data take the first picture and drop the rest, which is exactly
the "only some of my files pasted" surprise. Files paste everywhere that accepts several things.
It also avoids loading every picture (and a TIFF of each) into memory.

## 4. Cleanup: what "temporary" means, and when it is safe

**Where the bytes are.** A sent file lives once, in FaveShare's asset store, owned by its History
row (kept by the History limits: 30 days by default, Clear, Remove). History's Copy, Show in
Finder/Explorer, Open and drag need it. Deleting it on the next copy would break those rows, so it
is **not** temporary.

**What is temporary.** What goes on the clipboard is a *named copy* of each file: the asset has no
name or extension, so each batch gets its own folder `named/batch-<id>/` with one **hard link**
per file under its real name. A hard link costs no extra disk space (same bytes); it only gives
the file its name. If a hard link can't be made (a data folder on FAT/exFAT or a network drive), a
real copy is made instead, and then cleanup also frees that space. The hash-named asset is only
handed out if neither works.

**Pasted by reference.** On both systems the clipboard holds *paths*. Some apps read the files
at once (Finder/Explorer copy, Mail, Outlook), others only later:

- Slack, Teams, browsers: when the user presses Send, which can be minutes after the paste;
- AI tools in a terminal (Claude Code etc.): when the tool decides to read the pasted path;
- Explorer copying a 4 GB video: still reading when the user copies something else.

So "delete on the next copy" would break a paste that is still in progress. **Rule chosen:**
when the clipboard changes to something that isn't FaveShare's own write, the batch is marked
"replaced"; its folder is deleted **15 minutes later**. Being hard links, keeping them a while
costs nothing. If something still holds a file open at that moment: on the Mac it keeps reading
(an unlinked file lives until closed); on Windows the delete fails and is retried every minute.
After the folder is gone, History still has every item (Copy puts it back on the clipboard).

**Never touched:** anything outside `<data folder>/named/batch-*` (the sweep only deletes folders
it created there), the phone's originals (never on the computer), copies the user pasted (Finder
and Explorer make independent copies; a Finder *move* takes our link out of the folder first),
History files and Favorites.

**Also cleaned:** a batch folder whose clip was removed from History (Clear, Remove, retention)
loses that file within a minute, so a link never keeps removed bytes alive; batch folders the
bookkeeping doesn't know (a crash between link and record) are removed after an hour.

## 4a. Sends one at a time join the batch on the clipboard

The receiving app asks `files_for_sent_clipboard(ids)` for items just sent here. The new files
join the batch on the clipboard, and the call returns the whole batch (earlier files first) for
the app to write again, when all of these hold:

- that batch also came from sends (History's Copy makes batches that never join or are joined);
- it is still on the clipboard (no change since its write: another app's copy, or FaveShare's
  own text or favorite copy, ends it);
- its last send was at most `CLIPBOARD_JOIN_MS` = 60 s ago (counted from the last send, so a
  steady stream of one-photo shares keeps adding up).

Otherwise the files make a new batch, as before. Names stay unique across the joined sends
("IMG_0001 2.JPG"); a joined batch with several files is files only (no image data); the toast
counts everything on the clipboard ("2 items from iPhone 17 · copied, ready to paste", an existing
string). The join state is in the bookkeeping, so it survives a restart.

**Trade-off:** sending one photo, pasting it, and sending another within the minute pastes both
the second time. The minute keeps that rare, and "Copy" in History puts a single item back.

## 5. Detecting the change

| | Mac | Windows |
|---|---|---|
| Change signal | `NSPasteboard.changeCount`, polled every 500 ms (existing monitor) | `GetClipboardSequenceNumber`, polled every 500 ms (existing monitor) |
| Our own write | The count right after our write (`PasteboardWriter`), now also kept across restarts | Our private format `IsClipboardFormatAvailable` (no clipboard open needed) |
| Reads content? | No. The cleanup signal needs no read, so it works with History paused and never raises macOS 15.4's paste prompt | No |
| App restart | On start, if the clipboard isn't our last write → "changed" (grace starts then) | Same, by the marker |
| Reported to the core | Every change except our own *batch* writes, so the poll can never race the app's own "written" report for the same count. FaveShare's other writes (a text sent here, a favorite copied) are reported and end the batch | Same, by a second private format `FaveShare.Batch` on batch writes |

The bookkeeping (which batch is on the clipboard, which are in their grace period) is in the
core's settings table, so it survives quits, crashes and restarts; the sweep runs in the core's
existing one-minute timer. The core functions are shared by both computers:
`files_for_clipboard(ids)` (makes the batch folder, records it as on the clipboard; the previous
batch is "replaced" now), `files_for_sent_clipboard(ids)` (the same, or joins the batch of a
send a moment ago: §4a) and `clipboard_changed()`.

## 6. Other limits and risks

- **`sent.clipboard` off:** nothing is written and no batch is recorded; items are only in History.
- **Disk space for large videos:** the receiver already refuses with `no_space` before the
  transfer (needs size + 10 %). The clipboard costs no extra space (hard links). The files stay
  as long as their History rows.
- **iPhone extension:** memory stays flat (streamed); each item is hard-linked or copied to the
  extension's temp folder first, which needs free space on the phone for videos Photos must export
  (HEVC → its own file). 50 items / 20 videos is the new cap (`NSExtensionActivationRule`); the
  protocol allows 100.
- **Hashing time:** the sender hashes every file before the offer (one read of each); 10 large
  videos take seconds before the progress bar moves.
- **Teams:** sends only go between one person's own devices; teammates never receive, and sent
  items are never offered on.
- **The across-devices "latest clip to the phone" feature** picks only non-sent clips; a batch
  sent to the PC never bounces back to the phone.
- **Pasting the same batch twice in one folder** gets the OS's own "keep both / replace" question
  (the names inside one batch are unique).
- **Windows Terminal and some image-only apps** take nothing from a file batch (§2).

## 7. Tests

New cases (each with `// Case:` / `// Expected:`); the second number is the cases added for
§4a (sends one at a time):

| Suite | File | New cases |
|---|---|---|
| Rust store | `core/crates/lp-store/tests/clipboard_batch.rs` + 2 unit tests in `src/clipboard_batch.rs` | 17 + 2, then 9 |
| Rust bridge (FFI) | `core/crates/lp-ffi/tests/clipboard_batch.rs` | 2, then 1 |
| Swift bridge | `LocalPocketRustCoreTests/ClipboardBatchBridgeTests.swift` | 1, then 1 |
| Mac app | `LocalPocketMacTests/BatchClipboardMacTests.swift` | 10, then 7 |
| iPhone | `LocalPocketiOSTests/ShareBatchTests.swift` (+ the share-sheet limits case updated) | 3 |
| Windows | `windows/src/test/.../BatchClipboardTest.kt` (+ `SentToTest` expects the batch marker) | 10, then 7 |
| Kotlin core (real Rust core) | `RealCoreSendTest` | 1, then 1 |
| Android | `android/src/test/.../ShareBatchTest.kt` | 5 |

Full suites on the branch after §4a (all pass): Rust workspace 2060; Mac app 319; LocalPocketKit
362; Swift bridge 258 (1 opt-in Keychain test skipped); Kotlin core 44, shared 97, Windows 180,
Android 111. iPhone 246 before §4a (§4a changes no iPhone code).
