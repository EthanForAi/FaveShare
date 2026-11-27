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

## Migration from 1.0 (one group G with people inside)

- G has only my person: G becomes P. No S.
- G has more people: G becomes S (secrets and log move to the S names). P is made by the
  device of my person whose id is my person id (the founder of my person), or, if that device
  is gone, by my person's current device with the smallest id (and records private to the old
  person id are re-labelled). It adds my other devices to P and hands P to them over S
  (`personal_handoff`, accepted only from a device of the same person in S).

## Protocol versions

Sync protocol 3: `shared_state` and `personal_handoff` messages; TXT `s`; preamble `T`.
Devices on 1.0 (protocol 2) keep syncing in P as before (a 1.0 device of mine sees no S).
