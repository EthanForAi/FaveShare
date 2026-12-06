//! FaveShare security layer.
//!
//! - [`secret_store`]: where keys and group secrets live ([`SecretStore`]; Keychain in the apps).
//! - [`identity`]: the device's Ed25519 signing key and X25519 Noise key.
//! - [`group`]: group configuration, creation, password change, discovery tags, and the
//!   [`GroupAuthority`](lp_model::GroupAuthority) implementation ([`GroupManager`]).
//! - [`membership`]: signing, verifying and deriving the membership log.
//! - [`join`]: SPAKE2-based join protocol ([`join()`](join::join) / [`admit`]) with attempt limits ([`ratelimit`]).
//! - [`invite`]: nearby invites (a device invites another on the same network; its user accepts).
//! - [`ask`]: "Ask to join" (a device asks a nearby member to admit its person; the member's user accepts).
//! - [`moved`]: my devices following one of them that joined another group as someone's own device.
//! - [`channel`]: Noise XX sessions between members ([`secure_initiate`] / [`secure_respond`]).
//!
//! The wire formats are specified in `docs/protocol.md`.

pub mod ask;
pub mod channel;
pub mod group;
pub mod identity;
pub mod invite;
pub mod join;
pub mod kdf;
pub mod membership;
pub mod moved;
pub mod ratelimit;
pub mod secret_store;

pub use ask::{
    check_new_person, join_request_number, JoinRequest, JoinRequestAnswer, JoinRequestChannel,
    JOIN_REQUEST_PROLOGUE, JOIN_REQUEST_VERSION,
};
pub use channel::{
    is_handshake_mismatch, secure_initiate, secure_respond, session_prologue, SecureReceiver,
    SecureSender, HANDSHAKE_MISMATCH,
};
pub use group::{day_number, discovery_tag, tag_matches, GroupConfig, GroupManager};
pub use identity::DeviceIdentity;
pub use invite::{
    invite_entries_in, invite_entry, invite_entry_in, invite_number, InviteAnswer, InviteChannel,
    InviteJoiner, InviteOffer, INVITE_ANSWER_TIMEOUT,
};
pub use join::{
    admit, invite_verifier, join, normalize_code, AdmitContext, AdmitOutcome, InviteSecret, JoinAs,
    JoinOutcome, JoinSecret, SharedFn,
};
pub use kdf::{check_password_rules, KdfParams};
pub use membership::{
    accept_members, authenticate_member, is_member, member_by_dh_key, members, people, people_both,
    sign_entry, verify_log,
};
pub use moved::{
    check_moved, moved_prologue, own_device_by_key, own_devices, valid_entries, MovedMsg, MovedReply,
    MOVED_VERSION,
};
pub use ratelimit::{Clock, ManualClock, RateLimitConfig, RateLimiter, SystemClock};
pub use secret_store::{
    DeviceSecrets, FileSecretStore, MemorySecretStore, SecretStore, SecretsOrigin, SECRET_NAMES,
};

#[cfg(test)]
mod tests;
