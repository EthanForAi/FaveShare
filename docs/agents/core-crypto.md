# core-crypto agent notes

Owner of `core/crates/lp-crypto`, `docs/protocol.md` (security sections) and this file.
Plan tasks: SEC-01 (spec), SEC-02 (keys + secret store), SEC-03 (group + PAKE join + limits),
SEC-04 (Noise sessions + membership check), SEC-05 (membership log, password change,
group-secret rotation), security part of NET-01 (rotating discovery tag).

## 1. What was built

| Module | Public API |
|---|---|
| `secret_store` | `trait SecretStore { get, set, delete }` (Send + Sync), `FileSecretStore::open(dir)` (0700 dir, 0600 files, atomic rename), `MemorySecretStore`, `validate_name` |
| `identity` | `DeviceIdentity::{generate(device), load_or_create(&dyn SecretStore, device), device(), sign_pub() -> Key32, dh_pub() -> Key32, sign(msg)}`, `verify_signature` |
| `kdf` | `KdfParams { m_kib, t, p }` with `DEFAULT` (64 MiB, t=8, p=1), `MIN`, `MAX`, `INSECURE_TEST`; `derive_verifier`, `check_password_rules` (≥ 10 chars) |
| `group` | `GroupConfig { group_id, epoch, salt, kdf, password_verifier, group_secret }` (zeroized on drop, redacted Debug, CBOR `to_bytes`/`from_bytes`); `GroupManager::new(Arc<dyn SecretStore>, Arc<DeviceIdentity>)` with `create_group(password, name, kind, hlc)`, `create_group_with_params`, `change_password(new, hlc)`, `store_joined(config, password)`, `config()`, `stored_password()`, `clear_group()`, `discovery_tag(day)`, `tag_matches(tag, today)`; `impl GroupAuthority for GroupManager`; free fns `discovery_tag`, `tag_matches` (±1 day), `day_number(unix_ms)` |
| `membership` | `sign_entry(identity, op, hlc)`, `signature_valid`, `derive(log) -> MembershipState`, `members(log) -> Vec<Member>`, `member_by_dh_key(log, key)`, `is_member`, `authenticate_member(log, peer_static) -> Result<DeviceId>` (NotMember), `verify_log(group_id, log)`, `accept_members(local, incoming)` |
| `ratelimit` | `RateLimiter::{new(cfg, clock), with_defaults(), check, begin, succeeded, record_failure}`, `RateLimitConfig` (5 failures → 5 min doubling, cap 24 h; global 20/h), `trait Clock`, `SystemClock`, `ManualClock` |
| `join` | `join(&mut tx, &mut rx, password, &identity, name, kind) -> JoinOutcome { config, log, admitter_name }`; `admit(&mut tx, &mut rx, &AdmitContext { config, log, identity, rate_limiter, peer_addr: IpAddr, name, now: Hlc, persist }) -> AdmitOutcome { new_entry, member }`; `sanitize_name` |
| `channel` | `secure_initiate(tx, rx, &identity, prologue)` / `secure_respond(...)` → `(SecureSender<S>, SecureReceiver<R>, Key32)`; both halves implement `FrameSender`/`FrameReceiver` and run independently in separate tasks; `session_prologue(group_id)` |

Typical use:
- Create: `mgr.create_group(pw, name, kind, store.now_hlc())` → append the entry to the log.
- Join (joiner): `join(...)` → `mgr.store_joined(&out.config, pw)`, `store.append_members(&out.log)`, observe the log's HLCs.
- Admit: `admit(...)` with `persist: Some(&|e| store.append_members(&[e.clone()]))`.
- Session: `secure_initiate/respond(tx, rx, &id, &session_prologue(&cfg.group_id))` → `authenticate_member(&log, &peer)?`.
- Discovery: `cfg.discovery_tag(day_number(wall_ms()))` in TXT; `cfg.tag_matches(tag, today)`.
- Argon2id is blocking (~170 ms): `create_group`/`change_password` should run in `spawn_blocking`; `join` already does.

## 2. Build and test

```
source scripts/env.sh
export CARGO_TARGET_DIR=$PWD/core/target/crypto
cd core && cargo test -p lp-crypto
# KDF cost: cargo test -p lp-crypto --release -- --ignored kdf_timing --nocapture
```

Result: 30 passed, 1 ignored (the timing benchmark). `cargo clippy -p lp-crypto --tests`: clean.
(The final run was done in an isolated copy of the workspace containing only lp-model and
lp-crypto with the same Cargo.lock, because `crates/lp-sync/Cargo.toml` was mid-edit by another
agent and declared test files that did not exist yet, which stops every cargo command in the
real workspace. Earlier runs in the real workspace also passed.)
Argon2id `DEFAULT` measured at ~170 ms per hash on an Apple M4 Pro (release).

Test → PRD mapping: TC17 `non_member_static_key_is_refused`, `founder_add_remove`;
TC18/TC26 `removed_device_entries_rejected`, `forged_signature_rejected`,
`removal_propagates_through_accept_members`; TC31 `wrong_password_fails_both_sides`,
`rate_limit_after_five_failures_and_expiry`, `per_address_lockout_doubles_and_expires`,
`global_cap`; TC32 `transcript_does_not_contain_secrets`, `mitm_with_own_spake_fails_confirmation`;
TC33 `removed_device_cannot_rejoin_after_password_change`, `change_password_and_apply_newest_epoch`.
Also: 2 MiB fragmented Noise round trip with concurrent send/recv, tamper detection,
cross-group handshake failure, retried-join idempotency, secret store permissions.

## 3. Deviations from the brief / architecture

- `GroupConfig` has an extra `kdf: KdfParams` field (the joiner must know the Argon2id
  parameters; lets us raise them later).
- `group_id` = the founder `Add` entry's id, so a log and a configuration are bound together
  and a joiner can check the log's founder.
- `join`/`admit` take `&mut tx, &mut rx` (the connection can be reused afterwards).
  `AdmitContext` adds `name` (shown to the joiner), `now` (HLC for the new entry) and an
  optional `persist` hook (store the entry before the welcome is sent). `peer_addr` is an
  `IpAddr` (ports change per connection). `JoinOutcome` adds `admitter_name`; `AdmitOutcome`
  adds `member`.
- `DeviceIdentity::load_or_create` takes the `DeviceId` (owned by lp-store); if the store holds
  keys for another device id, new keys are generated.
- Membership: `Add` of a removed device re-admits it (needed so a device can rejoin with the
  new password); `accept_members` also rejects anything new authored by a locally removed
  device (back-dating defence) and anything sorting before the local founder.
- A join attempt is counted as a failure from the Hello and withdrawn on success (otherwise a
  joiner could check the admitter's confirmation and disconnect for free).
- The plain password secret is deleted when `apply_group_config` installs a newer epoch.

## 4. Contract requests

- (v2, not blocking) `lp-model::MemberEntry`: add `prev: Vec<RecordId>` (ids of the author's
  latest known entries / log heads, covered by `signing_bytes`). Needed to fully close open
  items O1/O2 in `docs/protocol.md` (back-dated entries from a removed device; divergence).
  Until then the conservative rule in `accept_members` applies.

## 5. Known gaps / TODOs

- Apple Keychain `SecretStore` is not implemented here (apps, via FFI).
- Rate-limiter state is in memory only (resets on restart); no "repeated failures" event is
  emitted yet — the app can poll `RateLimiter::check` or we add an `EventSink` hook later.
- No Noise rekey; `SecureSender::send` is not cancellation-safe (documented).
- The join `Challenge` reveals group id, salt, epoch and admitter name to any connector
  (requested by the brief; listed as review item O4).
- Argon2id cost still to be measured on the oldest supported iPhone/Mac (O7).
- External review of the join protocol and `spake2` crate pending (see `docs/protocol.md` §8).
