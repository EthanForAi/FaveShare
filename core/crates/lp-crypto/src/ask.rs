//! "Ask to join" (`docs/protocol.md` §3.6): a device asks a nearby member to let its person
//! join the member's shared group, and the member's user accepts or declines. It mirrors a
//! nearby invite ([`crate::invite`]) with the roles of who dials swapped: the asking device
//! dials, the member answers.
//!
//! Both ends run a Noise `XX` handshake with their own static keys and the prologue
//! [`JOIN_REQUEST_PROLOGUE`], outside any group. Both screens show
//! [`JoinRequestChannel::number`], two digits derived from the handshake hash (a device in the
//! middle ends up with a different number on each side).
//!
//! ```text
//! J -> M  Ask { v, name, kind, device, person }
//! M -> J  Busy | AlreadyMember | Declined | Refused | Accepted      (after the user answered)
//! J -> M  Info { info }                                             (after Accepted)
//! M -> J  Welcome { name, config, log } | Refused
//! ```
//!
//! Before the member's user answers, the member learns only what the asker shows on its
//! screen (`name`: the name its user typed, else the device model) and two random ids (its
//! device and person), so the member can say "already in your group" or refuse a request that
//! could never be admitted. The device name and keys travel only after Accept.
//! An asker always becomes a **new person**: there is no "my device" choice, and the member
//! refuses a request that claims the member's own person or an existing teammate's
//! ([`check_new_person`]).

use crate::channel::{secure_initiate_hashed, secure_respond_hashed, SecureReceiver, SecureSender};
use crate::group::GroupConfig;
use crate::identity::{verify_signature, DeviceIdentity};
use crate::invite::InviteJoiner;
use crate::join::{claimed_person, pop_message, sanitize_name, JoinAs, JoinerInfo};
use crate::membership;
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::ids::Key32;
use lp_model::{
    CoreError, DeviceId, DeviceKind, FrameReceiver, FrameSender, MemberEntry, Result,
    MAX_FRAME_BYTES,
};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::time::Duration;

/// Noise prologue for "Ask to join" connections.
pub const JOIN_REQUEST_PROLOGUE: &[u8] = b"faveshare-askjoin-v1";
/// "Ask to join" protocol version.
pub const JOIN_REQUEST_VERSION: u32 = 1;
/// Step timeout for every message but the user's answer.
const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest message accepted before the user answered.
const MAX_REQUEST_FRAME: usize = 16 * 1024;

/// Asking device → member.
#[derive(Serialize, Deserialize)]
enum AskerMsg {
    Ask {
        v: u32,
        /// What the member's screen shows: the name the asker's user typed, else its model.
        name: String,
        kind: DeviceKind,
        device: DeviceId,
        /// The person the asker joins as (its My devices person, or itself).
        person: DeviceId,
    },
    Info {
        info: JoinerInfo,
    },
}

/// Member → asking device.
#[derive(Serialize, Deserialize, Debug)]
enum MemberMsg {
    /// Another request or an invitation is on screen, or too many requests lately.
    Busy,
    /// The asking device (or its person) is already in the member's shared group.
    AlreadyMember,
    Declined,
    /// The request cannot be admitted (claims a person it cannot be, the member is in no
    /// group any more, an unknown version).
    Refused,
    /// The user accepted: send `Info`.
    Accepted,
    Welcome {
        /// The member's device name (shown as "joined through …").
        name: String,
        config: GroupConfig,
        log: Vec<MemberEntry>,
    },
}

/// A request as the member reads it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JoinRequest {
    /// The name to show ("Anna" or "iPhone 17").
    pub name: String,
    pub kind: DeviceKind,
    pub device: DeviceId,
    pub person: DeviceId,
}

/// The member's answer, as the asking device sees it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JoinRequestAnswer {
    Busy,
    AlreadyMember,
    Declined,
    Refused,
    /// Accepted: continue with [`JoinRequestChannel::join`].
    Accepted,
}

/// The encrypted "Ask to join" connection after the handshake.
pub struct JoinRequestChannel<S, R> {
    tx: SecureSender<S>,
    rx: SecureReceiver<R>,
    th: [u8; 32],
    /// The other device's static X25519 key.
    pub peer: Key32,
    /// Two digits both devices show (0–99).
    pub number: u8,
    /// What the asker sent (member side), to check `Info` against.
    asked: Option<JoinRequest>,
}

/// The number shown on both screens for a handshake hash.
pub fn join_request_number(handshake_hash: &[u8; 32]) -> u8 {
    let mut h = Sha256::new();
    h.update(b"lp-askjoin-v1 number");
    h.update(handshake_hash);
    let d = h.finalize();
    (u16::from_be_bytes([d[0], d[1]]) % 100) as u8
}

fn transcript(handshake_hash: &[u8; 32]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"lp-askjoin-v1 transcript");
    h.update(handshake_hash);
    h.finalize().into()
}

/// Whether `device` may join the group of `log` (the member's shared group, or for a member
/// without one the log it would start from: its My devices) as the **new** person `person`:
/// never the admitter's own person and never a person or device id a current member uses
/// (`claimed_person` without the admitter's My devices: an asker is never one of its devices).
/// Returns the person it would be added as.
pub fn check_new_person(
    log: &[MemberEntry],
    admitter: &DeviceId,
    my_person: &DeviceId,
    device: DeviceId,
    person: DeviceId,
) -> Result<DeviceId> {
    if person == *my_person || device == *admitter || device == *my_person {
        return Err(CoreError::Invalid(
            "joiner claims to be one of this person's devices".into(),
        ));
    }
    let st = membership::derive(log);
    if st.members.iter().any(|m| !m.removed && m.device == device) {
        return Err(CoreError::Invalid("device id already in use".into()));
    }
    let info = JoinerInfo {
        device,
        name: String::new(),
        kind: DeviceKind::Other,
        sign_pub: Key32::default(),
        dh_pub: Key32::default(),
        pop: Vec::new(),
        join_as: Some(JoinAs::NewPerson),
        person: Some(person),
    };
    claimed_person(&st, admitter, &info, None)
}

impl<S: FrameSender, R: FrameReceiver> JoinRequestChannel<S, R> {
    fn from_parts((tx, rx, peer, hash): crate::channel::HashedChannel<S, R>) -> Self {
        JoinRequestChannel {
            tx,
            rx,
            th: transcript(&hash),
            peer,
            number: join_request_number(&hash),
            asked: None,
        }
    }

    /// Asking device: run the handshake over a fresh connection.
    pub async fn initiate(tx: S, rx: R, identity: &DeviceIdentity) -> Result<Self> {
        Ok(Self::from_parts(
            secure_initiate_hashed(tx, rx, identity, JOIN_REQUEST_PROLOGUE).await?,
        ))
    }

    /// Member: answer the handshake.
    pub async fn respond(tx: S, rx: R, identity: &DeviceIdentity) -> Result<Self> {
        Ok(Self::from_parts(
            secure_respond_hashed(tx, rx, identity, JOIN_REQUEST_PROLOGUE).await?,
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
            return Err(CoreError::Protocol("join request message too large".into()));
        }
        from_cbor(&f).map_err(|_| CoreError::Protocol("malformed join request message".into()))
    }

    // ------------------------------------------------------------ asking device

    /// Send the request: `name` is what the member's screen shows.
    pub async fn ask(&mut self, request: &JoinRequest) -> Result<()> {
        let m = AskerMsg::Ask {
            v: JOIN_REQUEST_VERSION,
            name: sanitize_name(&request.name),
            kind: request.kind,
            device: request.device,
            person: request.person,
        };
        self.send(&m).await
    }

    /// [`JoinRequestChannel::ask`] with another protocol version (tests of older/newer peers).
    #[cfg(test)]
    pub(crate) async fn ask_version(&mut self, v: u32, request: &JoinRequest) -> Result<()> {
        let m = AskerMsg::Ask {
            v,
            name: request.name.clone(),
            kind: request.kind,
            device: request.device,
            person: request.person,
        };
        self.send(&m).await
    }

    /// Wait for the member's user (up to `wait`). A closed connection or a timeout is an
    /// error (`Closed` / `Timeout`): nobody answered.
    pub async fn answer(&mut self, wait: Duration) -> Result<JoinRequestAnswer> {
        Ok(match self.recv::<MemberMsg>(MAX_REQUEST_FRAME, wait).await? {
            MemberMsg::Busy => JoinRequestAnswer::Busy,
            MemberMsg::AlreadyMember => JoinRequestAnswer::AlreadyMember,
            MemberMsg::Declined => JoinRequestAnswer::Declined,
            MemberMsg::Refused => JoinRequestAnswer::Refused,
            MemberMsg::Accepted => JoinRequestAnswer::Accepted,
            MemberMsg::Welcome { .. } => {
                return Err(CoreError::Protocol("unexpected join request message".into()))
            }
        })
    }

    /// Accepted: send this device's keys (with a proof of possession over the handshake),
    /// then wait for the welcome. The log is checked: a valid log of the configuration's group
    /// that lists this device with its keys as a current member of `person`, and the member at
    /// the other end as a current member of another person. Returns the member's device name,
    /// the configuration and the log.
    pub async fn join(
        &mut self,
        identity: &DeviceIdentity,
        device_name: &str,
        kind: DeviceKind,
        person: DeviceId,
    ) -> Result<(String, GroupConfig, Vec<MemberEntry>)> {
        let info = JoinerInfo {
            device: identity.device(),
            name: sanitize_name(device_name),
            kind,
            sign_pub: identity.sign_pub(),
            dh_pub: identity.dh_pub(),
            pop: identity.sign(&pop_message(&self.th)).to_vec(),
            join_as: Some(JoinAs::NewPerson),
            person: Some(person),
        };
        self.send(&AskerMsg::Info { info }).await?;
        let (name, config, log) = match self.recv(MAX_FRAME_BYTES, STEP_TIMEOUT).await? {
            MemberMsg::Welcome { name, config, log } => (name, config, log),
            MemberMsg::Refused => return Err(CoreError::Protocol("join request refused".into())),
            _ => return Err(CoreError::Protocol("unexpected join request message".into())),
        };
        if !config.kdf.within_max() {
            return Err(CoreError::Protocol("KDF parameters out of range".into()));
        }
        let st = membership::verify_log(&config.group_id, &log)?;
        let me_ok = st.member(&identity.device()).is_some_and(|m| {
            !m.removed
                && m.sign_pub == identity.sign_pub()
                && m.dh_pub == identity.dh_pub()
                && m.person == person
        });
        let member = st
            .members
            .iter()
            .find(|m| !m.removed && m.dh_pub == self.peer);
        if !me_ok || !member.is_some_and(|m| m.person != person) {
            return Err(CoreError::Protocol(
                "welcome log does not admit this device".into(),
            ));
        }
        Ok((sanitize_name(&name), config, log))
    }

    // ------------------------------------------------------------ member

    /// Read the request. A request of another protocol version is refused here (the asker
    /// hears `Refused`).
    pub async fn read_request(&mut self) -> Result<JoinRequest> {
        // Decoded loosely first: a newer asker may add fields; only `v` decides.
        let f = tokio::time::timeout(STEP_TIMEOUT, self.rx.recv())
            .await
            .map_err(|_| CoreError::Timeout)??
            .ok_or(CoreError::Closed)?;
        if f.len() > MAX_REQUEST_FRAME {
            return Err(CoreError::Protocol("join request message too large".into()));
        }
        match from_cbor::<AskerMsg>(&f) {
            Ok(AskerMsg::Ask {
                v,
                name,
                kind,
                device,
                person,
            }) if v == JOIN_REQUEST_VERSION => {
                let r = JoinRequest {
                    name: sanitize_name(&name),
                    kind,
                    device,
                    person,
                };
                self.asked = Some(r.clone());
                Ok(r)
            }
            Ok(AskerMsg::Ask { .. }) => {
                self.refuse().await;
                Err(CoreError::Protocol(
                    "join request protocol version not supported".into(),
                ))
            }
            _ => {
                self.refuse().await;
                Err(CoreError::Protocol("unexpected join request message".into()))
            }
        }
    }

    /// Wait until the asking device closes the connection (it gave up). Returns at once with
    /// an error if anything else arrives.
    pub async fn closed(&mut self) -> Result<()> {
        match self.rx.recv().await {
            Ok(None) | Err(_) => Ok(()),
            Ok(Some(_)) => Err(CoreError::Protocol("unexpected join request message".into())),
        }
    }

    /// Say no (`Declined`), or that another prompt is showing (`Busy`).
    pub async fn decline(&mut self, busy: bool) {
        let m = if busy {
            MemberMsg::Busy
        } else {
            MemberMsg::Declined
        };
        let _ = self.send(&m).await;
    }

    /// The asking device is already in this group.
    pub async fn already_member(&mut self) {
        let _ = self.send(&MemberMsg::AlreadyMember).await;
    }

    /// The request cannot be admitted.
    pub async fn refuse(&mut self) {
        let _ = self.send(&MemberMsg::Refused).await;
    }

    /// The user accepted: ask for the device's keys and check them against the handshake and
    /// the request. Returns the joiner to add as a new person (`person` = the one it asked
    /// as).
    pub async fn accept(&mut self) -> Result<InviteJoiner> {
        let asked = self
            .asked
            .clone()
            .ok_or_else(|| CoreError::Protocol("no join request read".into()))?;
        self.send(&MemberMsg::Accepted).await?;
        let info = match self.recv::<AskerMsg>(MAX_REQUEST_FRAME, STEP_TIMEOUT).await? {
            AskerMsg::Info { info } => info,
            _ => return Err(CoreError::Protocol("unexpected join request message".into())),
        };
        if info.dh_pub != self.peer {
            return Err(CoreError::Invalid("asking device used another key".into()));
        }
        if !verify_signature(&info.sign_pub, &pop_message(&self.th), &info.pop) {
            return Err(CoreError::Invalid("asking device key proof failed".into()));
        }
        if info.device != asked.device || info.person != Some(asked.person) {
            return Err(CoreError::Invalid(
                "asking device changed who it is after the request".into(),
            ));
        }
        Ok(InviteJoiner {
            device: info.device,
            name: sanitize_name(&info.name),
            kind: info.kind,
            sign_pub: info.sign_pub,
            dh_pub: info.dh_pub,
            person: info.person,
        })
    }

    /// Hand the configuration and the log (with the joiner's entry) to the joiner. Only the
    /// entries that count are sent (as in an invitation's welcome).
    pub async fn welcome(
        &mut self,
        name: &str,
        config: &GroupConfig,
        log: Vec<MemberEntry>,
    ) -> Result<()> {
        let valid = membership::derive(&log).valid;
        let log: Vec<MemberEntry> = log.into_iter().filter(|e| valid.contains(&e.id)).collect();
        let bytes = to_cbor(&MemberMsg::Welcome {
            name: sanitize_name(name),
            config: config.clone(),
            log,
        })?;
        if bytes.len() > MAX_FRAME_BYTES - 1024 {
            return Err(CoreError::Invalid("membership log too large".into()));
        }
        self.tx.send(bytes).await
    }
}
