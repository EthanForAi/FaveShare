//! Nearby invites (`docs/protocol.md` §3.5): a device invites another device on the same
//! network into its group, and that device's user accepts or declines.
//!
//! Both ends run a Noise `XX` handshake with their own static keys and the prologue
//! [`INVITE_PROLOGUE`], outside any group. Everything after it is encrypted. Both screens
//! show [`InviteChannel::number`], two digits derived from the handshake hash: a device in
//! the middle ends up with a different hash on each side, so the numbers differ (99 times in
//! 100) and the user does not accept.
//!
//! ```text
//! A -> B  Invite { v, name, kind, person_name, people, tag, port }
//! B -> A  Busy | AlreadyMember | Declined | Accepted { info }      (after the user answered)
//! A -> B  Welcome { config, log } | Refused
//! ```
//!
//! `info` is the joiner's keys with a proof of possession over the handshake hash; its X25519
//! key must be the static key B used in the handshake. A adds B as a new person.

use crate::channel::{secure_initiate_hashed, secure_respond_hashed, SecureReceiver, SecureSender};
use crate::group::GroupConfig;
use crate::identity::verify_signature;
use crate::identity::DeviceIdentity;
use crate::join::{checked_add, pop_message, sanitize_name, InviteSecret, JoinAs, JoinerInfo};
use crate::membership;
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::ids::Key32;
use lp_model::{
    CoreError, DeviceId, DeviceKind, FrameReceiver, FrameSender, Hlc, MemberEntry, MemberOp,
    Result, MAX_FRAME_BYTES,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// Noise prologue for invite connections (no group yet, so no group id).
pub const INVITE_PROLOGUE: &[u8] = b"faveshare-invite-v1";
/// Invite protocol version.
pub const INVITE_VERSION: u32 = 1;
/// How long the invited device's user has to answer.
pub const INVITE_ANSWER_TIMEOUT: Duration = Duration::from_secs(120);
/// Step timeout for every other message.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest message accepted before the user answered.
const MAX_OFFER_FRAME: usize = 16 * 1024;
/// Most people names an invite lists.
const MAX_PEOPLE: usize = 32;

/// Inviter → invited device.
#[derive(Serialize, Deserialize, Debug)]
enum InviterMsg {
    Invite {
        v: u32,
        name: String,
        kind: DeviceKind,
        #[serde(default)]
        person_name: Option<String>,
        #[serde(default)]
        people: Vec<String>,
        #[serde(default)]
        tag: Option<String>,
        port: u16,
        /// "Add my device": the invited device becomes another device of the inviter's person
        /// (it then gets that person's Only me favorites); else a new person in the group.
        #[serde(default)]
        mine: bool,
    },
    Welcome {
        config: GroupConfig,
        log: Vec<MemberEntry>,
    },
    Refused,
}

/// Invited device → inviter.
#[derive(Serialize, Deserialize)]
enum InviteeMsg {
    /// Another invite is on screen, or too many arrived lately.
    Busy,
    /// Already a member of the inviter's group.
    AlreadyMember,
    Declined,
    Accepted {
        info: JoinerInfo,
    },
}

/// What the invited device shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteOffer {
    /// The inviting device's name ("Wen's Mac").
    pub name: String,
    pub kind: DeviceKind,
    /// The inviting person's name, if set.
    pub person_name: Option<String>,
    /// Names of the people in the group (the inviter's person first), if named.
    pub people: Vec<String>,
    /// Today's discovery tag of the inviter's group, if it has one (so a member can say
    /// "already in this group").
    pub tag: Option<String>,
    /// The inviter's listening port (to reconnect after joining).
    pub port: u16,
    /// "Add my device": joining makes this another device of the inviter's person.
    pub mine: bool,
}

/// The invited device's answer, as the inviter sees it.
pub enum InviteAnswer {
    Busy,
    AlreadyMember,
    Declined,
    /// Accepted; add it with [`invite_entry`] and send [`InviteChannel::welcome`].
    Accepted(InviteJoiner),
}

/// A device that accepted, with its keys checked against the handshake.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InviteJoiner {
    pub device: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub sign_pub: Key32,
    pub dh_pub: Key32,
    /// Its person when it joins a shared group (its My devices id); `None`: itself.
    pub person: Option<DeviceId>,
}

/// The encrypted invite connection after the handshake.
pub struct InviteChannel<S, R> {
    tx: SecureSender<S>,
    rx: SecureReceiver<R>,
    /// Handshake hash, the transcript for proofs of possession.
    th: [u8; 32],
    /// The other device's static X25519 key.
    pub peer: Key32,
    /// Two digits both devices show (0–99).
    pub number: u8,
    /// The Noise handshake hash (tests).
    #[allow(dead_code)]
    pub(crate) hash: [u8; 32],
}

/// The number shown on both screens for a handshake hash.
pub fn invite_number(handshake_hash: &[u8; 32]) -> u8 {
    let mut h = Sha256::new();
    h.update(b"lp-invite-v1 number");
    h.update(handshake_hash);
    let d = h.finalize();
    (u16::from_be_bytes([d[0], d[1]]) % 100) as u8
}

fn transcript(handshake_hash: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"lp-invite-v1 transcript");
    h.update(handshake_hash);
    h.finalize().into()
}

impl<S: FrameSender, R: FrameReceiver> InviteChannel<S, R> {
    fn from_parts((tx, rx, peer, hash): crate::channel::HashedChannel<S, R>) -> Self {
        InviteChannel {
            tx,
            rx,
            th: transcript(&hash),
            peer,
            number: invite_number(&hash),
            hash,
        }
    }

    /// Inviter: run the handshake over a fresh connection.
    pub async fn initiate(tx: S, rx: R, identity: &DeviceIdentity) -> Result<Self> {
        Ok(Self::from_parts(
            secure_initiate_hashed(tx, rx, identity, INVITE_PROLOGUE).await?,
        ))
    }

    /// Invited device: answer the handshake.
    pub async fn respond(tx: S, rx: R, identity: &DeviceIdentity) -> Result<Self> {
        Ok(Self::from_parts(
            secure_respond_hashed(tx, rx, identity, INVITE_PROLOGUE).await?,
        ))
    }

    async fn send<T: Serialize>(&mut self, m: &T) -> Result<()> {
        self.tx.send(to_cbor(m)?).await
    }

    async fn recv<T: DeserializeOwned>(&mut self, limit: usize, wait: Duration) -> Result<T> {
        let f = tokio::time::timeout(wait, self.rx.recv())
            .await
            .map_err(|_| CoreError::Timeout)??
            .ok_or(CoreError::Closed)?;
        if f.len() > limit {
            return Err(CoreError::Protocol("invite message too large".into()));
        }
        from_cbor(&f).map_err(|_| CoreError::Protocol("malformed invite message".into()))
    }

    // ------------------------------------------------------------ inviter

    /// Send the invitation.
    pub async fn offer(&mut self, offer: &InviteOffer) -> Result<()> {
        let m = InviterMsg::Invite {
            v: INVITE_VERSION,
            name: sanitize_name(&offer.name),
            kind: offer.kind,
            person_name: offer.person_name.as_deref().map(sanitize_name),
            people: offer
                .people
                .iter()
                .take(MAX_PEOPLE)
                .map(|p| sanitize_name(p))
                .collect(),
            tag: offer.tag.clone(),
            port: offer.port,
            mine: offer.mine,
        };
        self.send(&m).await
    }

    /// Wait for the user on the other device (up to `wait`). A closed connection or a timeout
    /// is an error (`Closed` / `Timeout`): nobody answered.
    pub async fn answer(&mut self, wait: Duration) -> Result<InviteAnswer> {
        let m: InviteeMsg = self.recv(MAX_OFFER_FRAME, wait).await?;
        Ok(match m {
            InviteeMsg::Busy => InviteAnswer::Busy,
            InviteeMsg::AlreadyMember => InviteAnswer::AlreadyMember,
            InviteeMsg::Declined => InviteAnswer::Declined,
            InviteeMsg::Accepted { info } => {
                if info.dh_pub != self.peer {
                    return Err(CoreError::Invalid("invited device used another key".into()));
                }
                if !verify_signature(&info.sign_pub, &pop_message(&self.th), &info.pop) {
                    return Err(CoreError::Invalid("invited device key proof failed".into()));
                }
                InviteAnswer::Accepted(InviteJoiner {
                    device: info.device,
                    name: sanitize_name(&info.name),
                    kind: info.kind,
                    sign_pub: info.sign_pub,
                    dh_pub: info.dh_pub,
                    person: info.person,
                })
            }
        })
    }

    /// Hand the configuration and the log (with the joiner's entry) to the joiner.
    pub async fn welcome(&mut self, config: &GroupConfig, log: Vec<MemberEntry>) -> Result<()> {
        // Only the entries that count, as in a password join's welcome: a stored entry can
        // stop counting after it was accepted (protocol.md §8 O1/O2), and the joiner rejects
        // a log with invalid entries.
        let valid = membership::derive(&log).valid;
        let log: Vec<MemberEntry> = log.into_iter().filter(|e| valid.contains(&e.id)).collect();
        let bytes = to_cbor(&InviterMsg::Welcome {
            config: config.clone(),
            log,
        })?;
        if bytes.len() > MAX_FRAME_BYTES - 1024 {
            return Err(CoreError::Invalid("membership log too large".into()));
        }
        self.tx.send(bytes).await
    }

    /// Tell the joiner it could not be added.
    pub async fn refuse(&mut self) {
        let _ = self.send(&InviterMsg::Refused).await;
    }

    // ------------------------------------------------------------ invited device

    /// Read the invitation.
    pub async fn read_offer(&mut self) -> Result<InviteOffer> {
        match self.recv(MAX_OFFER_FRAME, STEP_TIMEOUT).await? {
            InviterMsg::Invite {
                v,
                name,
                kind,
                person_name,
                people,
                tag,
                port,
                mine,
            } if v == INVITE_VERSION => Ok(InviteOffer {
                name: sanitize_name(&name),
                kind,
                // No name (absent, empty or only spaces / control characters) is no name;
                // `sanitize_name` would turn it into "Device".
                person_name: person_name
                    .filter(|n| n.chars().any(|c| !c.is_control() && !c.is_whitespace()))
                    .map(|n| sanitize_name(&n)),
                people: people
                    .into_iter()
                    .take(MAX_PEOPLE)
                    .map(|p| sanitize_name(&p))
                    .collect(),
                tag: tag.filter(|t| t.len() <= 64),
                port,
                mine,
            }),
            InviterMsg::Invite { .. } => Err(CoreError::Protocol(
                "invite protocol version not supported".into(),
            )),
            _ => Err(CoreError::Protocol("unexpected invite message".into())),
        }
    }

    /// Wait until the inviter closes the connection (it gave up). Returns at once with an
    /// error if anything else arrives.
    pub async fn closed(&mut self) -> Result<()> {
        match self.rx.recv().await {
            Ok(None) | Err(_) => Ok(()),
            Ok(Some(_)) => Err(CoreError::Protocol("unexpected invite message".into())),
        }
    }

    /// Say no (`Declined`), or that another invite is showing (`Busy`).
    pub async fn decline(&mut self, busy: bool) {
        let m = if busy {
            InviteeMsg::Busy
        } else {
            InviteeMsg::Declined
        };
        let _ = self.send(&m).await;
    }

    /// Already a member of the inviter's group.
    pub async fn already_member(&mut self) {
        let _ = self.send(&InviteeMsg::AlreadyMember).await;
    }

    /// Accept: send this device's keys, then wait for the welcome. The log is checked: it is
    /// a valid log of the configuration's group, lists this device with its keys as a current
    /// member and the inviter (the device at the other end) as a current member too, and this
    /// device's person is the inviter's (`mine`, "Add my device") or this device itself (a new
    /// person) — exactly what the user accepted.
    pub async fn accept(
        &mut self,
        identity: &DeviceIdentity,
        name: &str,
        kind: DeviceKind,
        mine: bool,
        person: Option<DeviceId>,
    ) -> Result<(GroupConfig, Vec<MemberEntry>)> {
        let info = JoinerInfo {
            device: identity.device(),
            name: sanitize_name(name),
            kind,
            sign_pub: identity.sign_pub(),
            dh_pub: identity.dh_pub(),
            pop: identity.sign(&pop_message(&self.th)).to_vec(),
            join_as: Some(JoinAs::NewPerson),
            person: if mine { None } else { person },
        };
        self.send(&InviteeMsg::Accepted { info }).await?;
        let (config, log) = match self.recv(MAX_FRAME_BYTES, STEP_TIMEOUT).await? {
            InviterMsg::Welcome { config, log } => (config, log),
            InviterMsg::Refused => return Err(CoreError::Protocol("invite refused".into())),
            _ => return Err(CoreError::Protocol("unexpected invite message".into())),
        };
        if !config.kdf.within_max() {
            return Err(CoreError::Protocol("KDF parameters out of range".into()));
        }
        let st = membership::verify_log(&config.group_id, &log)?;
        let me_ok = st.member(&identity.device()).is_some_and(|m| {
            !m.removed && m.sign_pub == identity.sign_pub() && m.dh_pub == identity.dh_pub()
        });
        let inviter = st
            .members
            .iter()
            .find(|m| !m.removed && m.dh_pub == self.peer);
        let person_ok = match (inviter, st.person_of(&identity.device())) {
            (Some(i), Some(p)) => {
                if mine {
                    p == i.person
                } else {
                    p == person.unwrap_or(identity.device())
                }
            }
            _ => false,
        };
        if !me_ok || inviter.is_none() || !person_ok {
            return Err(CoreError::Protocol(
                "welcome log does not admit this device".into(),
            ));
        }
        Ok((config, log))
    }
}

/// The entries that admit an accepted device: [`invite_entry_in`]'s `Add`, preceded by a
/// `Remove` when the device is one of this device's own ("Add my device") that is still listed
/// with other keys. That device lost its keys (a reinstall that kept the library, or before
/// 1.2.1 another FaveShare app on the same Mac overwriting its Keychain item) and can never
/// sync with its old entry: removing and re-adding it under its new keys is the only way back.
/// Plain `Add` on a current member is a no-op (`membership::apply`), so both entries are
/// needed, and older apps derive the same result from them.
pub fn invite_entries_in(
    log: &[MemberEntry],
    identity: &DeviceIdentity,
    joiner: &InviteJoiner,
    now: Hlc,
    mine: bool,
    own_devices: Option<&[MemberEntry]>,
) -> Result<Vec<MemberEntry>> {
    let st = membership::derive(log);
    let stale = st
        .member(&joiner.device)
        .filter(|m| !m.removed && (m.sign_pub != joiner.sign_pub || m.dh_pub != joiner.dh_pub));
    let Some(stale) = stale else {
        return invite_entry_in(log, identity, joiner, now, mine, own_devices).map(|e| vec![e]);
    };
    // Only one of my own devices coming back as my device; never this device itself, never
    // someone else's device (that would let an invite evict another person's device).
    let my_person = st.person_of(&identity.device());
    if !mine || joiner.device == identity.device() || my_person != Some(stale.person) {
        return Err(CoreError::Invalid("device id already in use".into()));
    }
    let remove = membership::sign_entry(
        identity,
        MemberOp::Remove {
            device: joiner.device,
        },
        now,
    );
    let mut with_remove = log.to_vec();
    with_remove.push(remove.clone());
    if membership::accept_members(log, std::slice::from_ref(&remove)) != [remove.clone()] {
        return Err(CoreError::Invalid("the old entry cannot be removed".into()));
    }
    let add = invite_entry_in(
        &with_remove,
        identity,
        joiner,
        Hlc(now.0 + 1),
        mine,
        own_devices,
    )?;
    Ok(vec![remove, add])
}

/// The `Add` entry for an accepted device: another device of this device's person (`mine`,
/// "Add my device") or a new person in the group (or its existing entry if it is already a
/// member with the same keys).
pub fn invite_entry(
    log: &[MemberEntry],
    identity: &DeviceIdentity,
    joiner: &InviteJoiner,
    now: Hlc,
    mine: bool,
) -> Result<MemberEntry> {
    invite_entry_in(log, identity, joiner, now, mine, None)
}

/// [`invite_entry`] for a log that is not the inviter's My devices (the shared group):
/// `own_devices` is the inviter's My devices log, which decides whether a joiner that claims
/// the inviter's own person really is one of the inviter's devices (see `claimed_person`).
pub fn invite_entry_in(
    log: &[MemberEntry],
    identity: &DeviceIdentity,
    joiner: &InviteJoiner,
    now: Hlc,
    mine: bool,
    own_devices: Option<&[MemberEntry]>,
) -> Result<MemberEntry> {
    let info = JoinerInfo {
        device: joiner.device,
        name: joiner.name.clone(),
        kind: joiner.kind,
        sign_pub: joiner.sign_pub,
        dh_pub: joiner.dh_pub,
        pop: Vec::new(),
        join_as: Some(JoinAs::NewPerson),
        person: if mine { None } else { joiner.person },
    };
    let choice = InviteSecret {
        code: String::new(),
        my_device: mine,
    };
    checked_add(log, identity, now, None, &info, Some(&choice), own_devices).map(|(e, _)| e)
}
