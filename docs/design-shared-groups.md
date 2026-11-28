# My devices and Shared group as two memberships (FaveShare 1.1)

Product rules (owner, 27 November 2026):

1. Devices linked as My devices are **one person**: linking is transitive and all of them are
   equal (any one can invite, accept, add a device, leave).
2. The Shared group belongs to the **person**: when one of my devices joins, all of them join;
   when one leaves, all leave and they stay linked; a device linked later joins too.
3. My devices sync everything (Only me included); the Shared group syncs Team collections only.
4. Unlinking a device takes it out of My devices and so out of the Shared group. Removing a
   person from the Shared group removes all of their devices from it, never their own link.

## Model

Every device has two memberships, each a group as in `protocol.md` (its own configuration,
secrets, signed membership log, discovery tag, Noise prologue):

| | Personal group **P** ("My devices") | Shared group **S** |
|---|---|---|
| Members | this person's devices only | the devices of every member person |
| Always present | yes (a device alone has P of one) | zero or one |
| Secrets | `lp.group.config` (unchanged name) | `lp.shared.config` |
| Log table | `member_log` (unchanged) | `shared_member_log` |
| Discovery TXT | `g` | `s` |
| Session preamble / prologue | `S` / `"localpocket-v1" ‖ P.group_id` | `T` / `"localpocket-v1" ‖ S.group_id` |
| Records sent | everything (one person) | per `protocol-sync.md` §2.7 (Team, own person's) |
| Join | "Add my device" invite (or QR code) | "Invite to shared group" |

**Person id** = the device id of P's founder (as `membership::derive` already defines a
person). In S, every `Add` names that person id. S accepts `Add{person: p}` when `p` is the
author's person, or when no current member of S has person `p` yet (a new person admitted by
an invitation). Nobody can add a device to another existing person.

The admitter checks the person a joiner claims (`JoinerInfo::person` / `InviteJoiner::person`)
before signing its `Add`, because the membership rules accept anything the author signs for
its own person: the joiner's own device id, or an id no current member uses as a person or a
device, is a new person; the admitter's own person only if the joiner is a current member of
the admitter's My devices with that person (the admitter checks its own log); anything else is
refused (`claimed_person` in `lp-crypto/src/join.rs`). Without this, anyone with a family code,
the password or an invitation could show up as one of the admitter's devices and rename them.

Between two of my own devices only the P session runs (it carries everything). Between a device
of mine and a teammate's device only the S session runs.

## Person-wide Shared group (handoff over P)

P sessions carry the person's **Shared group state**, a last-writer-wins register replicated
among my devices:

```
shared_state { hlc, group: Option<{ config: GroupConfig, log: [MemberEntry] }> }
```

- Joining S (accepting an invitation) on device A: A joins S as a new person, adds every other
  current device of P to S (`Add{…, person: me}`), stores S, and sets the register (hlc = now,
  group = S). My other devices receive it over P — at once, or when they next sync — store S
  and start syncing with it.
- A device linked to P later: any of my devices that is in S adds it to S and it receives the
  register over P.
- Leaving S on any of my devices: it signs `Remove` in S for every device of my person, pushes
  that to S, clears S here and sets the register (group = none). The others forget S when the
  register arrives (or when the S log they still sync says my person is gone).
- Removed by a teammate (my person removed from S): every device of mine learns it from the S
  log and forgets S; P is untouched.
- Two of my devices joining different groups at once: the later register wins; the device on
  the losing group leaves it (signs its person's `Remove` there).
- Same group: logs merge (`accept_members`), configurations by epoch.

Unlinking a device from P: `Remove` in P, and the remover also signs `Remove` for it in S.

A device that becomes another person's device (an "Add my device" invitation or code from a
teammate) while it is in S changes person there: its new person's devices sign `Remove` and
then `Add{person: theirs}` for it (an `Add` of a current member changes nothing), when its
admission to their P is newer than its current admission in S (otherwise their P entry is the
stale one and it stays as it is). Its own `Remove` and its old person's `Remove` (signed when it
left their P) may land after that; its new person's devices then add it again. Such a `Remove`
signed for its old admission, or by its old person's device, is not "my person was removed":
a removed device tells my other devices (register) that my person left only when a teammate's
device (another person, not one it belonged to before) removed it while it was my person's.
A Remove by one of my own devices (unlinking) is about that device only.

## Removing teammates (owner, 28 November 2026)

Teammates are removed only as a **whole person** (`remove_person`: a `Remove` in S for every
current device of that person). `remove_member` takes out one of **my own** devices (P and S);
for a device of another person in S it is refused (`Invalid`). The apps no longer offer it.

A device acts on its own removal as soon as a session learns it (removed state for P, S
forgotten), not when that session has ended: since 1.2 a session that ends on this side (Bye
sent: cancelled, idle, removed, or the peer is no longer a member) waits up to
`lp_sync::CLOSE_LINGER` (2 s) for the peer to close, so its last `Members` and `Bye` are not
lost to a TCP reset. A late session end does nothing once the device is a member again (it may
have rejoined meanwhile; "removed" is checked again right after it is set). While a device signs its person's leave because another of my devices
said so (`depart_shared`), its register says "no group" (else a device that already forgot S
could take it back on the hlc tie).

## Ask to join (1.2, owner, 28 November 2026)

Joining happens only through invitations and "Ask to join" (no password or QR joining in the
apps). A new device sees nearby devices that are in a group and taps **Ask to join**; the
member's device shows "<name> wants to join your shared group · Number NN · Accept / Decline".

- **Discovery.** A device advertises TXT `j=1` only while it is a current member of a group (S,
  or P not removed) and is advertising at all (sync allowed: not paused, network allowed, phone
  in the foreground). `NearbyDevice::can_ask_to_join` = some address of it says `j=1`. Older
  builds ignore `j`; a device without it is never asked (`ask_to_join` → `Invalid`).
- **Protocol** (`protocol.md` §3.6, `lp-crypto::ask`, `lp-node::ask`): the asking device dials
  with preamble `A`, Noise XX with prologue `faveshare-askjoin-v1`; both screens show the number
  from the handshake hash. The asker sends `Ask { v, name, kind, device, person }` (name = what
  its user typed, else its model; never its device name). Its device name and keys travel only
  after the member's user accepts.
- **Admission.** Accept admits the asker's **whole person as a new person** in the member's S —
  made first if the member has none, exactly as accepting a shared-group invitation makes one —
  through the invitation path (`admit_member`: `invite_entry_in` signs `Add{person}`, stored
  before the welcome). The asker moves its whole person there (`enter_shared_by_join`: leaves
  the S it was in, adds its other devices, which join when they next sync with it). Becoming one
  of the member's own devices is not possible this way ("Add my device" stays invitation only):
  the claimed person is checked without the member's P log (`check_new_person` before the prompt,
  `claimed_person` at admission), so the member's person, a teammate's person, a member device id
  are all refused.
- **One prompt at a time**: a second request, or a request while an invitation is shown, hears
  `Busy` (an invitation while a request is shown too). Requests expire with the invitation
  timeout (2 min). Limits: 10 requests per 10 minutes reach the handshake, 3 per device (by key),
  a declined device hears `Declined` without a prompt for 10 minutes.
- **Outcomes** reuse `InviteOutcome`: `Joined`, `Declined`, `Busy`, `AlreadyMember` (the asking
  device with that key is already in the member's group), `NoAnswer` (timeout, the member went
  away or shut down), `Failed` (refused: a claim it cannot have, the member is in no group any
  more, another version).
- **Shutdown** withdraws requests both ways: sent ones are cancelled (no answer event), the one
  on screen goes away (its asker hears `NoAnswer`), and nothing is admitted once `shut` is set.
- Node API: `ask_to_join(nearby_id, name)`, `cancel_join_request(id)`, `pending_join_request()`,
  `answer_join_request(id, accept)`; events `JoinRequestReceived`, `JoinRequestClosed{id}`,
  `JoinRequestAnswered{id, outcome}` (FFI and `RustCore` the same).

## No migration

There are no users of 1.0 yet (owner, 27 November 2026), so 1.0 groups are not converted. A
group made by 1.0 that already mixes people stays as it is (treat as test data; reset it).

## Protocol versions

New message `shared_state` (older peers skip unknown types; protocol version unchanged); TXT `s`; preamble `T`.
1.2: TXT `j` and preamble `A` ("Ask to join"); a build without them closes an `A` connection at
once (unknown kind) and the asking device's `ask_to_join` fails cleanly.
Devices on 1.0 (protocol 2) keep syncing in P as before (a 1.0 device of mine sees no S).
