# "Send to …" (v1)

Owner: core (`core/crates/lp-node/src/send.rs`, FFI in `lp-ffi/src/send.rs`). Added 2026-11-30.

A phone's system share sheet sends photos, videos, files, text and links **straight to one of
the same person's devices** (a Mac, a Windows PC, or another phone whose FaveShare is open),
without opening FaveShare on the phone. The items land in that device's **History** and, if
its setting says so, on its **clipboard**, ready to paste (into a chat, a form, or an AI coding
tool).

Nothing goes through a server. Nothing is added to Favorites, nothing syncs to other devices,
and teammates can't send or receive.

## 1. Who can send to whom

| Sender | Receiver | Notes |
|---|---|---|
| iPhone (Share Extension, no app running) | Mac, Windows PC | Kit sender (§4) |
| iPhone app (running) | any of my devices | `send_items` |
| Android (share sheet; the app process starts the core) | Mac, Windows PC | `send_items` |
| any phone | another phone | Only while FaveShare is open there (phones don't listen in the background) |
| Mac, Windows PC | any of my devices | The core supports it; no desktop UI in v1 |

Receiver rules (checked on the receiving device):

- The sender's Noise key belongs to a current (not removed) member of the receiver's
  **My devices** group, and that member is the **same person** as the receiver.
- History is on there (else refused: `history_off`).
- Free space for what is missing plus 10 % (else `no_space` with the bytes needed).
- No sync download of the same file is running (else `busy`).

## 2. Connection

- TCP, preamble kind `D` (`docs/protocol.md` §3: `"LPv1" 'D' 0 0 0` + 8 zero bytes).
- Noise XX (`Noise_XX_25519_ChaChaPoly_BLAKE2s`) with prologue `"localpocket-send-v1"` +
  the My devices group id (16 bytes). It differs from the sync prologue, so a send is never
  taken for a sync session or the other way round.
- The sender checks that the receiver's static key is the target's key (from the membership
  log, or the kit). Any other device that answers (a stale address, another of my devices) is
  closed and the next address is tried.
- An older FaveShare closes a connection kind it doesn't know at once. If that happens at an
  address the target was known to answer on, the send ends as `needs_update`; elsewhere it
  is just "not reachable".

## 3. Messages

CBOR maps, one per frame (≤ 2 MiB), tagged by `t`:

| `t` | Direction | Fields |
|---|---|---|
| `offer` | S → R | `items: [{ kind, name?, mime?, text?, size, hash?, thumb? }]` (1–100) |
| `answer` | R → S | `ok`, `refusal?` (`history_off`, `no_space`, `not_yours`, `busy`), `needed`, `start: [u64]` |
| `chunk` | S → R | `i, offset, data` (≤ 256 KiB) |
| `end` | S → R | `i` |
| `got` | R → S | `i, ok` |
| `done` | R → S | `stored` |

- Text, links and code travel inline (≤ 256 KiB each). Files are announced by SHA-256 and
  size; `thumb` is an optional JPEG preview (≤ 24 KiB) shown in History.
- `start[i]` is the offset to send file `i` from: 0, the length of a partial file left by an
  earlier cut (resume), or `u64::MAX` = don't send (text items, files already here, and the
  second copy of a file that appears twice in one offer).
- Files go in order. After `end`, the receiver verifies the whole file against its hash, adds
  the History entry and answers `got`. A damaged file is deleted and reported `ok: false`.
- An unknown refusal code is read as `needs_update` (the receiver is newer).
- Each side waits at most 60 s for the other's next message.

## 4. The kit (iPhone Share Extension)

The extension is a separate process and must not open the library database (one writer). The
iPhone app makes a **kit** with `LocalPocketNode.send_kit()` and stores it in the Keychain,
shared with the extension only. The kit holds:

- this device's id and name, and its **Noise key only** (no signing key, so nothing the
  extension holds can change group membership);
- the My devices group id (for the prologue; not the group secret or the password);
- my other devices: id, name, kind, Noise public key, last Bonjour instance and addresses.

The extension builds `FfiKitSender(kit)`, browses Bonjour for a moment, and calls `send` with
the target and the addresses it found. Those are tried first, then the kit's own addresses for
the target. A tap browses again (up to 4 s, ending when the target is found) when the card's
browse missed the target or an earlier try already used it, so a tap after joining the right
Wi-Fi works on the same card.

## 5. Routes

Every outgoing sync connection to one of my devices records where it answered (address and
Bonjour instance) in the setting `sent.routes`. A phone whose app was just started by the
share sheet can then dial the computer before any Bonjour result arrives, and the kit carries
the same addresses to the extension. The device's Bonjour host name (`<name>.local:port`) comes
first when it is known: it still works after both moved to another network. A link-local IPv6
address without its interface can't be dialed, so it is not kept.

## 6. On the receiving device

- Each item becomes a History entry with `sent = 1` (History schema 4), `origin_device` = the
  sender, and for files `asset_hash` + `downloaded_at`.
- Sent entries follow the History limits (retention, Clear, remove), **not** the 30-minute
  clipboard window, and are **never offered on** to other devices.
- Their files are kept while the entry exists; maintenance deletes them after removal.
- One event, `SentItemsArrived { from, clips }`, after the send. The app puts the items on
  the clipboard when `Settings.sent_to_clipboard` (default on) is set, and says so.
- Mac app: a file named like an activity-log export (`FaveShare-log-<device>-<YYYY-MM-DD-HHmm>.txt`)
  is moved to `<data dir>/received-logs/<device>/` and removed from History before that (never on
  the clipboard); see `docs/activity-log.md` "Logs sent to the Mac".

## 7. Tests

- `lp-node/tests/send.rs`: every phone/computer combination (Mac, Windows PC, iPhone,
  Android), targets and their order, the kit, a wrong device answering, refusals (History off,
  removed device), resume and "already here", the same file twice, sent items kept and not
  passed on, teammates, errors, background phone, routes after a restart.
- `lp-node/src/send.rs` unit tests: messages, refusal codes, names, addresses, offer checks,
  damaged bytes, an older receiver.
- `lp-ffi/tests/send.rs`: the boundary (targets, send, kit sender, event, setting, errors).

## 8. Apps (same behaviour and words on every platform)

### Phone share sheet (iPhone Share Extension, Android ShareActivity)

One card, two ways out:

1. **Save to Favorites**: today's flow, unchanged (collection chips, "Save to FaveShare").
2. **Send to**: a section listing `send_targets` (iPhone extension: `FfiKitSender.targets()`),
   computers first. Each row: the device's kind icon and name; "Nearby" under it when it is
   online (Android: `online`; iPhone extension: its Bonjour browse found the device's
   instance). Tapping a row sends everything shown on the card to that device.
   - What each shared item is (Save and Send alike): a shared **file** stays a file, with its
     own name and extension, so the receiving clipboard gets the file — text-type files too
     (.txt, .md, .csv, .json, .log, code), although their apps also offer them as plain text.
     The iPhone extension treats an item as a file when it offers its file URL (Files does), its
     first type is a document (a PDF that also offers its text), its suggested name is a text
     file's, or its text type hands over a file. Only shared text (a selection, a note) is
     text, and only a web URL is a link. Android: a stream (`EXTRA_STREAM`) is always a file.
   - While sending: "Sending to %@…" with a progress bar (bytes from the progress callback;
     text-only sends show an indeterminate bar).
   - Done: "Sent to %@" with the check mark, then the card closes after 0.9 s, like Save.
   - The section is hidden when there are no targets (no other device of mine).
   - Sending needs the subscription, like saving: "Sending needs a FaveShare subscription.
     Open FaveShare to start your free month." Personal installs (`LP_UNLOCKED`) and the
     Windows app are always unlocked.
   - Failures (message under the row, the row can be tapped again):
     | Case | Words |
     |---|---|
     | Not reachable / timed out / any thrown error | "Couldn't reach %@. Check that it's on, FaveShare is open there, and you're on the same Wi-Fi." |
     | `HistoryOff` | "Turn on History on %@ to send things there." |
     | `NoSpace` (needed) | "%1$@ needs %2$@ more free space." (size formatted like the app's other sizes) |
     | `NotYourDevice` | "%@ isn't one of your devices any more." |
     | `Busy` | "%@ is busy. Try again in a moment." |
     | `NeedsUpdate` | "Update FaveShare on %@ to send things there." |
     | `Sent` with `failed > 0` | "Sent %1$lld of %2$lld to %3$@. Send the others again." |
     | File gone (`SourceMissing`) | "Couldn't read one of the items. Try sharing it again." |
   - The footnote under Save stays ("It syncs to your other devices the next time FaveShare is
     open on Wi-Fi."); under Send to: "Sends straight to that device. It lands in History there."

### Receiving device (Mac, Windows; iPhone and Android while open)

- On `SentItemsArrived`: refresh History. If `Settings.sent_to_clipboard` is on, put the
  items on the clipboard, then show a toast; otherwise only the toast.
  - Clipboard rule (same everywhere): only text items → their texts joined with a newline
    (a single link stays a link); exactly one picture and nothing else → the picture (image
    data and its file, so it pastes into chats, documents and AI coding tools); otherwise →
    all the files (text items are left out; they are in History).
  - Computers put files on the clipboard as **one batch** (`docs/batch-clipboard.md`): the
    core's `files_for_sent_clipboard(ids)` gives each file under its real name in a folder of
    its own (names unique within the batch, hard links), all of them in one paste (Mac: one
    `NSPasteboardItem` per file URL; Windows: one `CF_HDROP` + `Preferred DropEffect` copy).
    Items sent **one at a time** add up: a send within a minute of the last one, while that
    batch is still on the clipboard, joins it, and the call returns the whole batch to write
    again. Several files carry no image data. The app then calls `clipboard_written(change)`,
    and reports every other clipboard change it sees (FaveShare's own non-batch writes
    included) with `clipboard_changed(change)`; a batch is deleted 15 minutes after the
    clipboard changed (History keeps the files). History's Copy of a received file uses a
    batch of its own (`files_for_clipboard`), which never joins or is joined. The toast
    counts everything now on the clipboard ("2 items from …").
  - Writing the clipboard must not be captured again as a new History clip (use the same
    path History's "Copy" uses).
  - Toast: one item: "%1$@ from %2$@ · copied, ready to paste" where %1$@ is "Photo",
    "Video", "File", "Text" or "Link"; several: "%1$lld items from %2$@ · copied, ready to
    paste"; with the setting off: "%1$@ from %2$@ is in History" / "%1$lld items from %2$@
    are in History".
- History rows of sent items (`sent`): "From %@" like other received items, no expiry line
  (their `received_file.expires_ms` is 0), already downloaded; Copy, Save to Favorites, Show
  in Finder/Explorer, drag and Remove work as for any downloaded item.
- Settings, next to "Share the clipboard with my devices": a switch "Put items sent from your
  other devices on the clipboard" (default on), stored in `Settings.sent_to_clipboard`.

### iPhone app: keeping the kit fresh

The app writes `send_kit()` to the Keychain item `faveshare.send-kit` (service
`com.localpocket.core`, access group = the App Group, `AfterFirstUnlockThisDeviceOnly`) when
the core starts in a group, on `MembersChanged`, on `PeerStatus` online, and deletes it when the
device leaves or is removed. The extension reads it; without one it shows only Save.
