# FaveShare sync and transfer protocol (v1)

Owner: core-sync (`core/crates/lp-sync`). Implements architecture §6 and §7.

This protocol runs **inside** an already authenticated, encrypted session between two group
members (Noise, `lp-crypto`) over a frame channel (`lp-net`). It never sees passwords, keys or
clipboard History. One frame = one message, at most `MAX_FRAME_BYTES` (2 MiB).

## 1. Framing

Every frame is a CBOR map (the envelope):

| Key | Type | Meaning |
|---|---|---|
| `v` | uint | Protocol version the payload is encoded with (the negotiated version; `proto_max` for `hello`). |
| `t` | text | Message type (table in §3). |
| `m` | bytes | The CBOR-encoded message body. |

Rules:

- A frame larger than 2 MiB or that is not valid CBOR is a protocol error; the session ends.
- An envelope with an **unknown `t` is ignored**. Newer versions may add message types.
- Unknown keys inside a body are ignored. Unknown fields inside **records** are kept (`extra`
  in `lp-model`) and sent back untouched, so an older app never strips data written by a newer one.
- Records use `lp-model`'s serde form: `SyncRecord` = `{ "t": "favorite" | "collection", "r": record }`.
  Ids are 16-byte byte strings, asset hashes 32-byte byte strings, HLCs u64
  (48 bits of milliseconds, 16-bit counter), version vectors maps `device → counter`.

> Architecture §6.6 mentions Protocol Buffers. The core uses CBOR (ciborium, already used by
> `lp-model`), which gives the same forward-compatibility properties with less tooling.

## 2. Session flow

```mermaid
sequenceDiagram
  participant A
  participant B
  A->>B: hello
  B->>A: hello
  Note over A,B: version = max of the overlap; none → version_mismatch
  A->>B: members (whole log)
  B->>A: members
  Note over A,B: append verified new entries; removed? → RemovedFromGroup / NotMember
  A->>B: group_config
  B->>A: group_config
  A->>B: sync_state{need_full}
  B->>A: sync_state{need_full}
  opt either side needs a full reconciliation
    A->>B: index … (more)
    B->>A: index … (more)
    A->>B: record_request
    B->>A: record_reply (done)
  end
  par both directions
    A->>B: records(last_seq, more)
    B->>A: ack(last_seq)
  and
    B->>A: asset_want(hash, offset)
    A->>B: asset_chunk × window
    B->>A: asset_ack(offset) …
    A->>B: asset_done
  end
  Note over A,B: idle ↔ idle; stays open (persistent) or bye (until-idle)
```

The handshake is lock-step: each side sends `hello`, `members`, `group_config`, `sync_state`
in that order and reads the peer's message of the same kind before going on. `ping` and `idle`
are skipped during the handshake; `bye` ends it. Anything else out of order is a protocol error.

### 2.1 Version negotiation (TC41)

`hello.proto_min..=proto_max` of both sides are intersected. If they overlap, the session uses
the highest common version. Otherwise both sides emit `CoreEvent::VersionMismatch{peer, peer_max}`,
send `bye` and end with `CoreError::VersionMismatch`; the apps show
"Update FaveShare on *device*". This build speaks `1..=2` (`lp_model::{MIN_PROTOCOL_VERSION, PROTOCOL_VERSION}`).
Version 2 adds teams (§2.7). A session negotiated below 2 is refused the same way once the
membership log uses teams (any `Add` with `person`, any `PersonName`): an older build could not
verify those entries and would pass private records on to anyone.
`hello.device` must equal the device the transport authenticated, or the session ends.

### 2.2 Membership and group configuration

- `members` carries the sender's whole membership log (it is small). The receiver passes it to
  `GroupAuthority::accept_members` (signature and authorship checks live in `lp-crypto`), appends
  what is returned and emits `MembersChanged`.
- If the merged log says **this device** is no longer a member, it emits `RemovedFromGroup`,
  sends `bye` and ends (`EndReason::RemovedFromGroup`). If it says the **peer** is no longer a
  member, it sends `bye` and fails with `CoreError::NotMember` (TC18, TC26).
- `group_config{blob?}` carries the opaque configuration from `GroupAuthority::group_config`;
  the receiver calls `apply_group_config` (newest password epoch wins) and emits
  `MembersChanged` if it changed (TC33).
- A `members` or `group_config` message received later in the session is processed the same way.

### 2.3 Records stream

For each peer the store keeps a `PeerCursor{sent_acked_seq, last_seen, needs_full_reconcile}`.

- The sender reads `changes_since(sent_upto, batch_size)` and sends
  `records{records, last_seq, more}`: the **current state** of each record changed after the
  cursor (each at most once). The first batch of a session is always sent, even when empty, so
  the peer learns when it is caught up (`more = false`).
- Up to `max_inflight_batches` (4) batches may be unacked. A batch that does not fit in a
  frame is halved; a single record larger than a frame is an error.
- The receiver merges every record (§4), stores changed ones with `put_merged`, advances its
  clock past every HLC it saw, then sends `ack{seq: last_seq}`.
- The sender moves `sent_acked_seq` **only on ack** and persists it, and emits
  `DeliveryChanged{peer}`. A record is *Synced* for a peer when its latest change
  `seq ≤ sent_acked_seq` (`lp_sync::is_delivered`).
- After a local change (`local_changes` notify) the sender waits `batch_delay` (300 ms) and
  sends what changed. Records merged from the peer are relayed the same way; a record identical
  to the version the peer just sent is filtered out (echo suppression), the batch is still sent
  so the ack covers it.
- Invalid records (a field's dot not covered by the record's version vector) are a protocol error.

### 2.4 Full reconciliation (TC16, TC43)

A side sets `sync_state.need_full = true` if its cursor says `needs_full_reconcile` (lost
cursor) or the peer was last seen more than 90 days ago (`STALE_MEMBER_MS`); the flag is
persisted before sending. If either side asks, **both** do:

1. Send `index{entries: [(kind, id, vv)], more}` (8,192 entries per frame).
2. On the complete peer index: request (`record_request{ids}`, ≤ 4,096 per frame) every record
   missing locally or whose local `vv` does not dominate the peer's. The peer answers each
   request with one or more `record_reply{records, done}` frames (`done` on the last). Replies
   are merged like stream records but not acked.
3. Favorites that this side holds, that the peer had **acknowledged** earlier
   (not in `changes_since(sent_acked_seq)`) and that are **missing from the peer's index** were
   collected as tombstones by the peer while this device was away. They are turned into purged
   tombstones locally, so they are not resurrected (`SessionOutcome::purged_by_reconcile`).
   Because the index is sent before any ack and frames are ordered, this happens before the
   peer's `record_request` for the same ids is answered.
4. When both sides are idle (§2.6) the cursor's `needs_full_reconcile` is cleared.

### 2.5 Files (TC11, TC12, TC24, TC25)

A file is served only if some favorite that uses it (as file, thumbnail or conflict side) may
be seen by the peer (§2.7); otherwise the answer is `asset_unavailable`.

Files are requested by hash, one download at a time per session, smallest first
(`AssetStore::wanted()`); a device-wide `DownloadClaims` registry keeps two sessions from
downloading the same file.

| Step | Receiver | Sender |
|---|---|---|
| Start | Checks `free_space ≥ (size − have) + 10 % of size`, else pauses (§ below). Sends `asset_want{hash, offset = have}` (`Partial{have}` resumes). | Unknown or incomplete file, or `offset > size` → `asset_unavailable{hash}`. |
| Stream | Writes each `asset_chunk` at its offset, then `asset_ack{hash, offset = bytes held}`. Chunks for another hash or at the wrong offset are ignored (stale). | Sends `asset_chunk{hash, offset, data}` while `next − acked < chunk_window × chunk_bytes` (8 × 1 MiB). After the last chunk: `asset_done{hash}`. |
| Finish | `finish(hash, size)` hashes the whole file. OK → `TransferFinished{ok: true}`. Mismatch → partial deleted, **retried once from 0**, then `TransferFinished{ok: false}` (TC12). | Done when the final ack arrives → `TransferFinished{incoming: false}`. |
| Restart | A new `asset_want` for the same hash restarts from its offset. | Resets its window. |
| Stop | `asset_cancel{hash}` (no space mid-transfer, write error, bad data). | Drops the transfer. |

- Chunks travel on a lower-priority queue than every other message: a record batch waits at most
  for the chunk currently being written (XFER-01).
- **Free space (TC24):** not enough space before starting, or `NoSpace` from `write_chunk`,
  pauses the download: `asset_cancel` is sent, the partial file (if any) is kept, nothing is
  shown as complete, `TransferFinished{ok: false, incoming: true}` is emitted and the hash is
  listed in `SessionOutcome::assets_paused` with the bytes needed. It is retried on the next
  `asset_requests` notify or session.
- Progress: `TransferProgress` at start, every `chunk_window` chunks and at the end.
- Everything needed to resume is in the stores (partial file length, cursors), so a session can
  be cut at any frame (TC25).

### 2.6 Idle, keep-alive and the end of a session

- A side is **idle** when: no unacked batch, nothing left in its change log beyond the acked
  cursor, the peer's catch-up batch (`more = false`) was received, any full reconciliation it
  takes part in is complete, and no download is running or startable. It then sends `idle`
  once; it sends it again after the peer sends something that could have made it busy
  (`records`, `index`, `index_request`, `record_request`, `asset_want`).
- A side that sends one of those messages forgets the peer's last `idle`.
- `SessionMode::UntilIdle`: once both sides are idle, `bye` and end (`EndReason::Idle`).
- `SessionMode::Persistent`: stay open; `ping` after 20 s without sending; the session fails with
  `Timeout` after 75 s without receiving anything.
- `bye`: the sender is leaving; the receiver ends with `EndReason::PeerBye`. Cancelling sends
  `bye` (`EndReason::Cancelled`). A closed channel ends with `EndReason::ChannelClosed`. None of
  these lose data: unacked work is resent next time.

### 2.7 Teams: what each peer receives

Every favorite and collection has a `visibility` (last writer wins): `Team`, or
`Private(person)`. Absent = private to the creator's person, never shared (a favorite's
`origin_device`, a collection's name writer; a creator from an earlier group counts as the
person of the device looking at it). A device may see a record if it is `Team` or private to
its own person.

Everything a device sends goes through `lp_sync::outgoing(record, people, peer)`:

| Record here | Peer may see it | Sent |
|---|---|---|
| full | yes | the record |
| full | no, and it was ever shared (explicit visibility) | a **withdrawn copy**: content cleared, `hidden = true`; id, dots, `vv`, `deleted`, `purged`, `visibility` kept |
| full | no, never shared | nothing (not even in the index) |
| withdrawn copy | no | the withdrawn copy |
| withdrawn copy | yes | nothing (it gets the full record from its own person) |

This covers the records stream, the full-reconciliation index, `record_reply` and files.
Batches are still acked as a whole, so delivery and tombstone collection work unchanged.

Receiving (`merge_favorite_for`, `merge_collection_for`): after the normal merge, a record
this device may not see is stored only as a withdrawn copy (never listed, edited or collected,
its files released). A withdrawn copy meeting a newer write that shares it again (or makes it
this person's) is replaced by the full record; one meeting an older full copy stays withdrawn
and only learns the version vector, and is relayed so that copy is withdrawn too. Full
reconciliation (§2.4) treats as "collected by the peer" only records the peer may see in full.

Local edits: a favorite created in a Team collection is `Team`; moving one into a Team
collection shares it, moving it out to Unsorted or a private collection makes it private to
the person moving it. The Team switch on a collection applies to its sub-collections and their
favorites; turning it off makes them private to the person who turned it off.

## 3. Messages

| `t` | Body (CBOR map) | Notes |
|---|---|---|
| `hello` | `proto_min: u32, proto_max: u32, device: bytes16, capabilities: [text]` | Capabilities of v1: `records`, `assets`, `reconcile`, `idle` (informational). |
| `members` | `entries: [MemberEntry]` | Whole log. |
| `group_config` | `blob: bytes \| null` | Opaque, from `GroupAuthority`. |
| `sync_state` | `need_full: bool` | |
| `records` | `records: [SyncRecord], last_seq: u64, more: bool` | Ack with `last_seq`. |
| `ack` | `seq: u64` | |
| `index_request` | `{}` | Answer with `index`. |
| `index` | `entries: [[kind, id, vv]], more: bool` | `kind` = `"favorite"`/`"collection"`. |
| `record_request` | `ids: [[kind, id]]` | |
| `record_reply` | `records: [SyncRecord], done: bool` | |
| `asset_want` | `hash: bytes32, offset: u64` | |
| `asset_chunk` | `hash: bytes32, offset: u64, data: bytes` | |
| `asset_ack` | `hash: bytes32, offset: u64` | Flow control. |
| `asset_done` | `hash: bytes32` | Same queue as chunks, so it never overtakes them. |
| `asset_unavailable` | `hash: bytes32` | |
| `asset_cancel` | `hash: bytes32` | Receiver stops a download. |
| `idle` | `{}` | |
| `clips` | `clips: [ClipOffer]` | Clipboard offers; sent only between devices of the same person. |
| `ping` | `{}` | |
| `bye` | `{}` | |

`ClipOffer = { id, kind, text?, file_name?, mime?, size?, hash?, copied_at_ms, origin, thumb? }`.
`text`, `file_name`, `mime`, `size` and `hash` are sent as null when absent; `thumb` (a JPEG
preview of an image, video or document, 1 to 24 KiB) is left out when absent. Text over
256 KiB is not offered. A receiver reads a missing optional field as absent, so older senders
that never send `thumb` (or `size`) still work.
A device offers text it copied in the last 24 h and image/file clips within the file window
(default 30 min, setting `clips.file_minutes`), to peers of its own person only, and never
offers a clip back to the device it came from. Received text lands in History. A file is
fetched with the normal `asset_want` flow: by itself (no wire change; rule in
`lp-store/src/clip_auto.rs`) when the offer's origin is one of this person's devices, it is
inside the file window and its size is at most 200 MB and, on a phone, at most the "Download
automatically" setting (`phone_auto_download_mb`, default -1 = Always); otherwise when the user
taps Download. A phone gets offers, and so downloads, when the app opens and while it stays
open; a half-downloaded file is kept and resumed. The source serves it from its original file,
and only to its own person's devices (a teammate asking for that hash gets
`asset_unavailable`). The downloaded copy is deleted `clips.file_minutes` after it arrived; the
source file is never touched. A received clip removed from History is remembered
(`clips.removed`, newest 1000 ids) so a repeated offer does not bring it back. Turning off
`clips.sync` (or History) stops offers.

**Computer clipboard on the phone (no wire change).** When a phone app (iPhone, Android) comes
to the foreground, and again on every History change while it stays open, it asks the core (`desktop_clip_for_clipboard`, rule in
`lp-store/src/desktop_clip.rs`) for the single newest clip copied on one of this person's
Mac/Windows devices, within the file window, not applied before (`clips.applied`, newest 200
ids), and newer than the phone's own newest copy or a Send-to item. Text goes on the clipboard
at once; an image or file up to 200 MB is downloaded through the same `asset_want` flow as a
Download tap (usually already started by the automatic download: one transfer, never two) and
then put on the clipboard with its type and name; larger files stay a manual Download. The
automatic download itself never touches any clipboard. Setting `clips.to_phone_clipboard` (default on, per device, needs `clips.sync`).
On iPhone this write, like a Send-to item's, is local to the phone (`localOnly`): Universal
Clipboard would otherwise hand it back to the Mac it came from, replace the original copy there and
add a second, nameless entry. A computer also takes image data with exactly the bytes of the file
it recorded last for a repeat of that file (`HistoryStore::record`), for phones without this.

**Phone copies on the computer clipboard (no wire change).** The other direction, Mac/Windows
only. On every History change (and so whenever a phone's copy syncs in) the computer app asks the
core (`take_phone_clip_for_clipboard`, rule in `lp-store/src/phone_clip.rs`) for the single
newest clip copied on one of this person's phones (never a teammate's, an unknown device's or
another computer's). The newest clip from another device decides: if it is not from my phone, or
it is an image/file, nothing is applied (an older phone text never jumps in). Only text, links
and code; copied within `clips.file_minutes` (the asleep/offline rule: older copies that arrive
late are left in History); not applied before (the same `clips.applied` list, marked as it is
taken); strictly newer than this computer's own newest copy or Send-to item, and than the last
clipboard change the app noticed but History did not record (`local_change_ms`: app start,
password managers, excluded apps, a copy not polled yet; the app polls the clipboard first).
The app writes it as its own write (Mac `ownWriteType`, Windows `FaveShare.OwnWrite`), so the
watcher never records it and it never goes back to the phone. Phones capture their clipboard
only when FaveShare opens or comes to the foreground (or Paste); the Share Extension "Send to…"
is the immediate route. Same setting, `clips.to_phone_clipboard`, now read as "my other devices'
copies on this clipboard".

`index_request`, `record_reply`, `asset_ack`, `asset_cancel` and `idle` are additions to the
list in the architecture; `index` gained `more` and `record_reply` replaces "records as reply".

## 4. Merge rules (summary)

Implemented in `lp_sync::merge`, property-tested (TC15, TC28):

- `title`, `body`, `asset`: multi-value registers. Concurrent writes are all kept as siblings;
  the live value is last-writer-wins by `(hlc, device)`; two or more siblings = a conflict
  (`ConflictCopy`, side `a` = live value). Siblings travel inside the record in
  `extra["_lp_siblings"]` (CBOR bytes) so every replica shows the same conflicts. A newer write
  that has seen both sides (e.g. "keep this one") clears the conflict everywhere.
- `collection`, `pinned`, `notes`, `deleted`, and all collection fields: the write the other side
  has already seen loses; concurrent writes: last-writer-wins by `(hlc, device)`.
- Tags: add-wins observed-remove set. `vv` = point-wise max. `purged` dominates (content cleared).
- Delete vs. concurrent edit: the record stays in Recently Deleted with the edit merged in
  (restoring brings the edited version back); it is never resurrected automatically.
- Unknown fields: union; on a clash the strictly newer version vector wins, else the later write.
- Collection parent cycles and parents that are deleted or missing are repaired **when read**
  (`lp_sync::collections::effective_parents`): a missing parent means top level; in each cycle
  the move with the lowest `(hlc, device)` is undone (that collection goes to the top level).
  Every replica with the same records shows the same tree (TC36).

## 5. Limits

| Limit | Value |
|---|---|
| Frame | 2 MiB |
| Records per frame | 50,000 (and the frame limit) |
| Index entries per session | 10,000,000 |
| Ids per `record_request` | 16,384 accepted, 4,096 sent |
| Queued asset requests | 100,000 |
