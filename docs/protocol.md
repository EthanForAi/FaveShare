# FaveShare wire protocol — security layer (v1, draft for external review)

Status: implemented in `core/crates/lp-crypto` (plan tasks SEC-01…SEC-05). The sync
messages that run *inside* the secure channel are specified separately in
`docs/protocol-sync.md`. This document covers: keys and secrets, the join handshake,
the member-to-member secure channel, the membership log, discovery tags, and the threat model.

All structured messages are **CBOR** (RFC 8949) produced by `serde` + `ciborium`:
structs are maps with text keys; enums are externally tagged (`{"Variant": {...}}`, unit
variants as a text string); fixed-size byte arrays and `bytes` fields are CBOR byte strings;
`DeviceId`/`RecordId` are 16-byte strings, `Key32` 32-byte strings, `Hlc` an unsigned integer.
In the join handshake an unknown, unexpected or malformed message aborts the attempt.

## 1. Primitives

| Purpose | Primitive | Crate |
|---|---|---|
| Password stretching | Argon2id v1.3, 32-byte output | `argon2` 0.5 |
| PAKE | SPAKE2 over Ed25519 (`spake2::Ed25519Group`) | `spake2` 0.4 |
| Join key schedule | HKDF-SHA-256, HMAC-SHA-256 | `hkdf` 0.12, `hmac` 0.12 |
| Join payload encryption | ChaCha20-Poly1305 (IETF, 96-bit nonce) | `chacha20poly1305` 0.10 |
| Member sessions | Noise `Noise_XX_25519_ChaChaPoly_BLAKE2s` | `snow` 0.9 |
| Device signatures | Ed25519 (strict verification) | `ed25519-dalek` 2 |
| Noise static key | X25519 | `x25519-dalek` 2 |
| Discovery tag | HMAC-SHA-256 | `hmac` |
| Randomness | OS CSPRNG (`OsRng`) | `rand` 0.8 |

## 2. Keys and secrets

| Secret | Size | Created | Stored as (SecretStore name) |
|---|---|---|---|
| Ed25519 signing seed | 32 B | first launch, per device id | `lp.identity` (CBOR `{device, sign_seed, dh_secret}`) |
| X25519 static secret | 32 B | first launch | same blob |
| Group configuration | — | create group / join / password change | `lp.group.config` (CBOR `GroupConfig`) |
| Plain password | — | only on the device where it was typed | `lp.group.password` (UTF-8) |

**Per-device names (1.2.1).** Every name above is stored with the device id appended:
`lp.identity.<device id hex>`, `lp.group.config.<device id hex>`, and so on (also
`lp.shared.config` / `lp.shared.password`), by `lp_crypto::DeviceSecrets`, which `Node::start`
wraps around the app's store. Before 1.2.1 the names had no device part, and two installs that
share one secret store (on a Mac, the Mac App Store app and the direct download share the login
Keychain under service `com.localpocket.core`) each found the other's identity, made a new one
over it, and the one that started last had a key its group did not know: its devices refused it
with `NotMember`. At the first start with per-device names, an install whose identity is under
the old name moves its secrets to its own names (the old items stay for older builds); an old
identity of another device is left alone, and an unreadable one fails the start
(`Corrupt("stored identity")`).

**Lost keys.** A device whose own entry in My devices has other keys than its identity (they
were lost or replaced) counts as removed at start: it stops advertising the group tag, so my
other devices list it nearby, and "Add my device" from one of them signs `Remove` then `Add`
for the same device id with its new keys (`invite_entries_in`; only for a device of the
inviter's own person, never the inviter itself). A plain `Add` for a current member is a no-op,
so both entries are needed, and older apps derive the same membership from them.

`GroupConfig` = `{ group_id: bytes16, epoch: u32, salt: bytes16, kdf: {m_kib, t, p},
password_verifier: bytes32, group_secret: bytes32 }`.

- `group_id` is the id of the founder's membership entry (binds the configuration to the log).
- `epoch` starts at 1 and increases with each password change.
- `password_verifier = Argon2id(password, salt, kdf)`; it is the PAKE input. **It is
  password-equivalent for joining** (SPAKE2 is a balanced PAKE); Argon2id only protects the
  plain password if a member's Keychain is extracted.
- `group_secret` is 32 random bytes, rotated on every password change.
- The plain password is deleted when a newer epoch arrives from another member.

On Apple platforms the `SecretStore` is the Keychain with
`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly` and `kSecAttrSynchronizable = false`
(apps implement this via FFI). `FileSecretStore` (0700 directory, 0600 files, atomic
rename) is for the CLI and tests only.

### 2.1 Argon2id parameters

| Set | m (KiB) | t | p | Measured (release, Apple M4 Pro) |
|---|---|---|---|---|
| `DEFAULT` | 65 536 (64 MiB) | 8 | 1 | ~170 ms |
| `MIN` (floor for new configs) | 19 456 | 2 | 1 | ~11 ms |
| `MAX` (ceiling a joiner accepts) | 524 288 | 16 | 8 | — |

64 MiB keeps memory acceptable on iPhone (the Share Extension never runs the KDF).
Older M-series Macs and iPhones should land between 170 and 300 ms; confirm on devices
(open item O7). Parameters travel in `GroupConfig.kdf` and in the join challenge, so they
can be raised later; a password change keeps the group's parameters (or upgrades below-floor
ones to `DEFAULT`). Salt: 16 random bytes, new on every password change.

Password rule: at least 10 Unicode scalar values (`CoreError::Invalid` otherwise).

## 3. Join handshake

Runs over a plain (unencrypted) frame channel — one CBOR message per frame — before any
Noise session. Roles: **J** = joining device, **A** = admitting member.

```
J -> A  JoinerMsg::Hello    { v: 1 }
A -> J  AdmitterMsg::Challenge { v: 1, group_id, epoch, salt, kdf, name }
          | AdmitterMsg::Refused { code, retry_after_secs }
J       w = Argon2id(password, salt, kdf)
J -> A  JoinerMsg::Pake     { msg: X }                 X = SPAKE2 A-side message (33 B)
A -> J  AdmitterMsg::Pake   { msg: Y, mac: MAC_A }     Y = SPAKE2 B-side message (33 B)
J       verify MAC_A — on mismatch: J -> A JoinerMsg::Abort, J fails with WrongPassword
J -> A  JoinerMsg::Confirm  { mac: MAC_J, sealed: AEAD(k_seal_j, JoinerInfo) }
A       verify MAC_J — on mismatch: Refused{WrongPassword}, A fails with WrongPassword
A -> J  AdmitterMsg::Welcome { sealed: AEAD(k_seal_a, Welcome) }
          | AdmitterMsg::Refused { code: Invalid }
```

`RefuseCode` ∈ `TooManyAttempts | NoGroup | Version | WrongPassword | Invalid`.
`TooManyAttempts` maps to `CoreError::TooManyAttempts { retry_after_secs }` on the joiner.

### 3.1 SPAKE2

- Group: Ed25519 (`spake2::Ed25519Group`, the crate's standard M/N constants).
- Password input: the 32-byte `password_verifier` `w`.
- Identities: `idA = "lp-join-v1 joiner" || group_id || epoch_be32`,
  `idB = "lp-join-v1 admitter" || group_id || epoch_be32`. A different group or epoch therefore
  yields a different key.
- Output `K` (32 B) = SHA-256(SHA-256(w) ‖ SHA-256(idA) ‖ SHA-256(idB) ‖ X ‖ Y ‖ Z) per the crate.

### 3.2 Transcript and key schedule

`th = SHA-256( lp(“lp-join-v1”) ‖ lp(Hello frame) ‖ lp(Challenge frame) ‖ lp(X) ‖ lp(Y) )`,
where `lp(x) = u32_be(len(x)) ‖ x` and frames are hashed as the exact bytes received.

`HKDF-SHA-256(salt = th, ikm = K)`, 32-byte outputs with these `info` labels:

| Key | info |
|---|---|
| `k_conf_a` | `lp-join-v1 confirm admitter` |
| `k_conf_j` | `lp-join-v1 confirm joiner` |
| `k_seal_j` | `lp-join-v1 seal joiner` |
| `k_seal_a` | `lp-join-v1 seal admitter` |

`MAC_A = HMAC-SHA-256(k_conf_a, th)`, `MAC_J = HMAC-SHA-256(k_conf_j, th)`; compared in
constant time. AEAD: ChaCha20-Poly1305, nonce = 12 zero bytes (each key encrypts exactly one
message), AAD = `th`.

### 3.3 Sealed payloads

`JoinerInfo = { device, name, kind, sign_pub, dh_pub, pop, join_as? }` where
`pop = Ed25519_sign(sign_key, "lp-join-v1 pop" || th)` proves possession of `sign_pub`.
A sanitises `name` (control characters removed, at most 64 characters).

`join_as` (teams, §5.1) is `"new_person"` or `{"my_device": {code}}`; absent (joiners built
before teams) counts as a new person. For `my_device`, A checks `code` against the one-time
"Add my device" code it issued itself (8 characters from `23456789ABCDEFGHJKMNPQRSTUVWXYZ`,
shown as `XXXX-XXXX`, valid 10 minutes, used up on success, withdrawn after 5 wrong tries,
compared in constant time). A wrong or expired code is refused with `WrongDeviceCode` and
nothing is added. The code travels only inside the PAKE-sealed payload, after the password
was proven. A then signs `Add{…, person: A's person}`; for a new person `Add{…, person: J}`.

#### Joining with a one-time code (no password)

A device can also join with only the one-time code another member shows (typed, or scanned
from the QR code `faveshare://join?h=<host>&p=<port>&c=<code>&k=<mine|family>`). J sends
`Hello { v, invite: true }`. Both sides then run the same SPAKE2 exchange, but with the
secret `invite_verifier(code) = SHA-256("lp-invite-v1 " || normalized code)` (normalized =
upper case, `-` and spaces removed) instead of the password verifier, so J never learns the
group password. A uses the code it issued itself (same alphabet, 10 minutes, single use,
withdrawn after 5 wrong tries); without one it refuses with `WrongDeviceCode`. J skips the
`config.password_verifier == w` check and stores only the group config; A decides the
person from the code: an **Add my device** code adds J to A's person, an **Invite family**
code makes J a new person. A failed confirmation counts as a wrong code try and as an attempt
(§3.4). Joining is always one device at a time: no device is added because another device of
the same person joined.

`Welcome = { config: GroupConfig, log: [MemberEntry] }` — the full log including the new
`Add` entry for J, signed by A. J checks that `config` matches the challenge (`group_id`,
`epoch`, `salt`, `kdf`), that `config.password_verifier == w`, that the log is valid with
founder id = `group_id` (§5), and that the log lists J as a current member with J's keys.

A refuses (`Invalid`) when: the proof of possession fails; A is not itself a current member;
J's device id is a current member with different keys; J's `dh_pub` is already used by
another member. If J's device id is already a member with the same keys (a retried join), A
returns the existing `Add` entry instead of making a second one. Before sending `Welcome`, A
calls the optional `persist` hook so the new entry is stored before J learns it was admitted.

### 3.5 Nearby invites (1.1)

A member (or a device in no group) invites a device on the same network; that device's user
accepts. Only devices that advertise TXT `i=1` are invited. Both devices are online; nothing is
stored for later. Implemented in `lp-crypto::invite` and `lp-node::invite`.

```
A -> B  preamble 'I'
A <-> B Noise_XX_25519_ChaChaPoly_BLAKE2s, prologue "faveshare-invite-v1", each side's own static key
A -> B  Invite { v: 1, name, kind, person_name?, people[], tag?, port }
B       shows the invitation and number N; waits ≤ 120 s for the user
B -> A  Busy | AlreadyMember | Declined | Accepted { info: JoinerInfo }
A -> B  Welcome { config, log } | Refused
```

- **Number.** `N = u16_be(SHA-256("lp-invite-v1 number" ‖ h)[0..2]) mod 100`, `h` the Noise
  handshake hash, shown as two digits on both screens. A device in the middle runs two
  handshakes with different hashes, so the numbers differ unless by a 1-in-100 accident; the
  user accepts only if they match. Attempts are bounded (below).
- **Proof of possession.** `th = SHA-256("lp-invite-v1 transcript" ‖ h)`; `info.pop` signs
  `"lp-join-v1 pop" ‖ th` with B's Ed25519 key; `info.dh_pub` must equal B's Noise static key.
- **Admission.** A (making a group first if it has none, with a random 24-character password
  and `GroupConfig.auto = true`) adds B as a **new person** (`Add{…, person: B}`) with the same
  checks as §3.3 (`checked_add`), stores it, then sends the configuration and the full log.
  B verifies the log (§5) with founder id = `group_id`, that it lists B with B's keys and the
  device at the other end of the channel as current members.
- **One group at a time.** Before storing the new group B signs its own `Remove` in its current
  group (pushed to connected members, as "leave") and forgets it; its Team collections become
  Only me (`reset_sharing`). Exception, "Add my device" (`mine`) when B has other devices of its
  own: they come along instead of being left (§3.7), so B does not sign its `Remove`.
- **Limits on the invited device.** One invitation on screen at a time (others: `Busy`); at most
  10 accepted connections per 10 minutes (more are closed before the handshake); a device whose
  invitation was declined (by static key) gets `Declined` without a prompt for 10 minutes. The
  `Invite` message is ≤ 16 KiB, every step but the user's answer times out after 30 s.
- **Disclosure.** Before the user answers, B learns A's device name, A's person name and the
  people's names, and A's group's current discovery tag (to answer `AlreadyMember`). A learns
  nothing about B until B accepts (then B's device name and keys).
- A removed device keeps listening and advertising (without `g`) so it can be invited again; it
  neither dials nor accepts sync or join connections.

### 3.6 Ask to join (1.2)

The reverse of §3.5: a device (J) asks a nearby member (M) to admit J's person into M's shared
group; M's user accepts. Only devices that advertise TXT `j=1` are asked. Implemented in
`lp-crypto::ask` and `lp-node::ask`.

```
J -> M  preamble 'A'
J <-> M Noise_XX_25519_ChaChaPoly_BLAKE2s, prologue "faveshare-askjoin-v1", each side's own static key
J -> M  Ask { v: 1, name, kind, device, person }
M       checks; shows the request and number N; waits ≤ 120 s for the user
M -> J  Busy | AlreadyMember | Declined | Refused | Accepted
J -> M  Info { info: JoinerInfo }                                     (after Accepted)
M -> J  Welcome { name, config, log } | Refused
```

- **Number.** `N = u16_be(SHA-256("lp-askjoin-v1 number" ‖ h)[0..2]) mod 100`.
- **Proof of possession.** `th = SHA-256("lp-askjoin-v1 transcript" ‖ h)`; `info.pop` signs
  `"lp-join-v1 pop" ‖ th`; `info.dh_pub` must be J's Noise static key, and `info.device` /
  `info.person` must be what `Ask` said (else `Invalid`, `Refused`).
- **Before the prompt** M answers `Refused` when it is in no group, for another `v`, or when
  `(device, person)` could not be a new person (`check_new_person`: M's person or device id, a
  current member's person or device id); `AlreadyMember` when J's device with that key is a
  current member; `Busy` when a request or an invitation is on screen or J's key asked 3 times in
  10 minutes; `Declined` without a prompt for 10 minutes after M declined J. At most 10 requests
  per 10 minutes reach the handshake (more are closed at once).
- **Admission** as §3.5 with `mine = false` and no own-devices log: M (making its shared group
  first if it has none) signs `Add{…, person: info.person}` after `claimed_person`, stores it,
  then sends the configuration, the valid log and M's device name. J verifies the log (§5), that
  it lists J with its keys as a current member of the person it asked as, and the device at the
  other end as a current member of another person; then J's whole person moves there (§3.5 "one
  group at a time").
- **Disclosure.** Before M's user answers, M learns what J's screen shows as J's name (typed, or
  the model), its kind and two random ids; J learns nothing about M beyond the answer. J's device
  name and keys travel after Accept; M's device name in the welcome.
- **Older builds** close an `A` connection without an answer (unknown connection kind, `lp-node/src/wire.rs`): J's
  `ask_to_join` fails with the handshake error.

#### Automatic password change (groups with `auto = true`)

Nobody knows the random password, so it is never typed or shown and the "change the password"
prompt is not used. Instead, after a valid `Remove` that is newer than the last
`PasswordChanged`, the password and group secret change by themselves (`change_password` with a
new random password, `auto` kept): at once on the device that removed someone, and otherwise
(a device left on its own) on the current member with the smallest device id, 3 s after the
removal. Two changes of the same epoch converge: `apply_group_config` also accepts a
configuration of the **same** epoch whose `SHA-256(group_secret)` is larger. `GroupConfig.auto`
is omitted from the CBOR when false, so configurations written before 1.1 are unchanged; 1.0
devices ignore the field and never change the password by themselves.

### 3.7 My devices move together (1.3)

"Add my device" links any number of devices. When a device B that has other devices of its own
in its My devices (group `old`) joins another group `new` as one of the inviter's devices (a §3.5
invitation with `mine`, or a "my device" code join), its other devices come along. Implemented in
`lp-crypto::moved` and `lp-node::merge`.

1. B does not sign its own `Remove` in `old`. Its whole old person leaves `old`'s shared group,
   if any (signed `Remove` of each of that person's devices there; one group at a time).
2. After storing `new`, B signs, for each current device E of its person in `old`, the entries
   an "Add my device" invitation would (`invite_entries_in`, `mine`): `Add{E's id, name, kind,
   keys}` as B's person (with a `Remove` first if `new` lists E with other keys). B stores
   `old`'s configuration and log and the devices still to tell (secret `lp.group.moved`).
3. B dials each of them it sees in Bonjour (TXT `g` matching `old`'s tag, or TXT `c` one of
   their device codes), at most every 20 s each:

```
B -> E  preamble 'M'
B <-> E Noise_XX_25519_ChaChaPoly_BLAKE2s, prologue "faveshare-moved-v1" ‖ old.group_id
B -> E  Moved { v: 1, config, log }        (new's configuration and its valid log)
E -> B  Done | Refused
```

- **E accepts** only when the device at the other end is a current device of E's own person in
  E's `old` log (by static key), and the log verifies (§5) for `config.group_id ≠ old.group_id`,
  lists E with E's keys and the sender as current members, both of the same person. E then
  moves as in step 1 (no own `Remove` in `old`, whole old person out of the shared group), stores
  `new`, adds any devices of its own from `old` that `new` does not list yet, keeps `old` to tell
  the rest, and answers `Done`.
- **Done.** A device counts as told when it answers `Done` or a My devices session with it starts
  in `new`; one removed from `new` meanwhile is dropped. When nobody is left, `old` is forgotten;
  leaving `new` or being removed from it forgets it too.
- **Security.** Only a device that E itself lists as its own current device can move E, and only
  into a group whose log already lists E under that device's person — the same trust an "Add my
  device" invitation accepted on E's own device gives. A removed or foreign device fails the
  key check (or the handshake, without `old.group_id`).
- **Older builds** close an `M` connection without an answer (unknown kind) and stay in `old`
  until updated; their device keeps being dialed when seen.

### 3.4 Attempt limits

Kept by A, keyed by J's IP address (not port):

- 5 failures → address locked 5 min; each further lockout doubles (10, 20, … min, cap 24 h);
  state is forgotten after 24 h without failures; a successful join resets the address.
- Global: at most 20 failures in any sliding 60 min across all addresses.
- An attempt is **counted as a failure when A accepts the Hello**, and withdrawn only when
  `MAC_J` verifies. A joiner that disconnects after reading `MAC_A` (which would tell it
  whether its one guess was right) has still paid for the guess.
- While locked, A answers `Hello` with `Refused { TooManyAttempts, retry_after_secs }`.

Every step has a 30 s receive timeout; pre-authentication messages from J are limited to
16 KiB, the `Welcome` to `MAX_FRAME_BYTES`.

## 4. Secure channel between members

- Pattern: `Noise_XX_25519_ChaChaPoly_BLAKE2s` with the device's X25519 static key. Handshake
  payloads are empty. Each handshake message is one frame (≤ 65 535 B); 15 s per step.
- Prologue: `"localpocket-v1" || group_id` — devices of different groups fail at message 2.
- After the handshake each side maps the peer's static key to a member with
  `authenticate_member(log, peer_static)`: it must be the `dh_pub` of a current (not removed)
  member, else `CoreError::NotMember` and the connection is closed (TC17).
- Transport: `snow::StatelessTransportState` shared by an independent sender and receiver,
  each with its own explicit 64-bit nonce counter starting at 0 (TCP gives in-order delivery).
  A failed decryption permanently fails the receiver.
- Fragmentation: an application frame (≤ `MAX_FRAME_BYTES` = 2 MiB) is split into chunks of at
  most 65 518 bytes. Each Noise plaintext is `flag ‖ chunk`, `flag = 0x01` (more follows) or
  `0x00` (last). An empty frame is one message with flag `0x00`. Receivers reject other flags,
  reassembled frames over 2 MiB, and EOF inside a frame. Senders reject frames over 2 MiB.
- `send` is not cancellation-safe (a frame cancelled midway desynchronises the stream); callers
  should not race `send` inside `select!` without dropping the connection.
- No rekeying in v1 (2^64 messages per direction per session; sessions are short-lived).

## 5. Membership log

`MemberEntry = { id: RecordId(UUIDv7), op, author: DeviceId, hlc: Hlc, sig: bytes64 }`,
`op ∈ Add{device, name, kind, sign_pub, dh_pub, person?} | Remove{device} | Rename{device, name} |
PasswordChanged{epoch} | PersonName{person, name}`. `person` is omitted from the CBOR when
absent, so entries written before teams keep their signatures. `sig = Ed25519(author_sign_key, "localpocket-member-v1" ||
CBOR([id, op, author, hlc]))` (`MemberEntry::signing_bytes` in `lp-model`).

Deriving membership (`membership::derive`): de-duplicate by id, sort by `(hlc, id)`, then

1. The first entry must be a self-signed `Add` (author = device, verified with the `sign_pub`
   in the entry). Its id is the `group_id`. Otherwise the log is invalid (no members).
2. Each later entry is valid only if its author is a current member at that point and the
   signature verifies with the author's `sign_pub`. Invalid entries are skipped.
3. `Add` of a current member: no-op. `Add` of a removed device: re-admits it with the entry's
   keys. `Add` whose `dh_pub` belongs to another current member: invalid. Names > 128 bytes:
   invalid.
4. `Remove` of a removed or unknown device: no-op (still valid). `Rename` of a removed device:
   no-op. `Rename{device}` signed by any author other than `device` itself: valid (kept and
   forwarded, so logs converge with older builds) but a no-op: a device name belongs to
   that device alone, and not even another device of the same person can change it.
   `PasswordChanged{epoch}`: the log's epoch is the maximum seen.

   Device names: a device signs `Rename` only for itself
   (`Node::rename_this_device`). A device that finds itself listed under another name than
   its own (another of its person's devices added it to a group with the name it knew, or an
   older build applied someone else's `Rename`) signs its current name again, at start and
   every `rotation_check_interval` (`Inner::keep_own_name`). The person's name
   (`PersonName`, rule 6) is the one name shared by all of a person's devices.

### 5.1 People (teams)

Every device belongs to one person, identified by the device id of that person's first device.

5. The founder is its own person. `Add{person: None}` (every entry written before teams):
   the author's person, so an older group is one person with all its devices.
   `Add{person: Some(p)}` is valid only if `p` is the added device itself (a new person) or the
   author's person: nobody can add a device to someone else, which would hand it that
   person's private records.
6. `PersonName{person, name}` is valid only from one of that person's devices (≤ 128 bytes).

`membership::people(log)` returns this mapping (`lp_model::People`). Who may see a record is
decided from it (`docs/protocol-sync.md` §2.7).

Accepting entries from a peer (`accept_members`, the `GroupAuthority` method), additionally:

- entries already present (same id) are skipped;
- with a non-empty local log, entries sorting before the local founder entry are rejected
  (no replacement founder);
- entries authored by a device that is **already removed locally** are rejected, whatever
  their timestamp (a removed device still holds its signing key and could back-date entries);
- the rest is derived together with the local log; only valid entries are returned, in
  `(hlc, id)` order.

Group configuration exchange (`GroupAuthority::group_config` / `apply_group_config`): the
CBOR `GroupConfig` is sent only inside an authenticated Noise session; the receiver accepts it
only for the same `group_id` and only if its epoch is strictly newer (newest epoch wins).

## 6. Discovery tag

TXT keys: `v` protocol version, `k` kind, `n` model ("iPhone 17", never the device name), `c`
short code, `i=1` accepts nearby invites (1.1), `j=1` takes "Ask to join" requests (1.2; only
while a current member of a group), `g` the tag below (members only).


`tag(day) = hex(HMAC-SHA-256(group_secret, "tag" || u64_be(day))[0..8])` (16 hex chars),
`day = floor(unix_ms / 86 400 000)` (UTC). A browser accepts `day − 1`, `day`, `day + 1`
(clock skew), comparing in constant time. Rotating `group_secret` on password change means a
removed device can no longer recognise the group.

## 7. Threat model (summary)

Assets: favorites and files; the group password; membership (who may sync).

| Adversary | Can | Cannot (by design) |
|---|---|---|
| Passive LAN observer | see Bonjour adverts, join traffic, Noise ciphertext, sizes and timing | learn the password or verifier, test password guesses offline (SPAKE2), read or link sessions to a group across days (tag rotates daily) |
| Active LAN attacker without the password | connect to a member and try passwords online; MITM a join | make more than 5 guesses per address per lockout window or 20/hour in total; complete a join or a Noise session as a member; learn anything from a failed MITM beyond one guess per session |
| Device of another group | find our devices | complete the Noise handshake (prologue binds group id) |
| Removed member | keep the data it already had; keep the old password, verifier and its keys | re-join after a password change (TC33); recognise new discovery tags; be accepted by members that have seen its removal (including back-dated entries); open sessions with members (NotMember) |
| Current member (malicious) | everything a member can do: add/remove devices, change the password, edit or delete Team favorites | add a device as another person's (§5.1); receive another person's private records from an honest member (`protocol-sync.md` §2.7). Otherwise members are trusted |
| Stolen unlocked device / extracted Keychain | obtain the verifier (password-equivalent for joining) and keys | recover the plain password cheaply (Argon2id) unless it was stored for "Show password" on that device |

## 8. Open items for the external review

- **O1 Back-dated entries vs. un-informed members.** A removed device can sign entries with an
  `hlc` before its removal. Members that already know the removal reject them; a member that
  learns the removal and the back-dated entry in the same batch accepts the entry (it is valid
  in `(hlc, id)` order). Fixing this fully needs causal links in `MemberEntry` (e.g. the ids of
  the author's latest known entries); proposed as a contract change for v2.
- **O2 Divergence from the "already removed" rule.** A legitimate entry by X that reaches a
  member only after that member saw X's removal is rejected there but accepted elsewhere. Safe
  (conservative) but the logs differ; the same fix as O1 resolves it.
- **O3 Balanced PAKE.** The verifier is password-equivalent; an augmented PAKE (OPAQUE) or
  CPace with a separate member credential could reduce the impact of a stolen Keychain.
- **O4 Pre-auth disclosure.** The `Challenge` reveals `group_id`, `epoch`, `salt`, KDF
  parameters and the admitter's display name to anyone who connects while the member accepts
  joins. Consider sending only a hash of the group id and showing the name after confirmation;
  accept joins only while the user has "Add device" open.
- **O5 spake2 crate.** `spake2` 0.4 is not formally audited; review its constant handling and
  the `Ed25519Group` hash-to-scalar of the password.
- **O6 Rate limiting by IP.** On a LAN an attacker can change addresses; the global cap bounds
  the total at 20 guesses per hour per admitting device. Consider persisting limiter state
  across restarts and showing the "repeated failures" notice from the counter.
- **O7 Argon2id cost on devices.** Measure `DEFAULT` on the oldest supported iPhone and Mac.
- **O8 No Noise rekey and no session lifetime limit** in v1.
- **O9 Join channel is unencrypted until confirmation**; a network observer sees which device
  joins when (not who it is: `JoinerInfo` is encrypted).
