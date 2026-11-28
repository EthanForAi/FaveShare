//! Joining a group: SPAKE2 over a plain frame channel, explicit key confirmation, then the
//! joiner's keys and the group configuration travel encrypted under PAKE-derived keys.
//! Message formats are specified in `docs/protocol.md` §3.

use crate::group::GroupConfig;
use crate::identity::{verify_signature, DeviceIdentity};
use crate::kdf::{derive_verifier, KdfParams};
use crate::membership::{self, sign_entry};
use crate::ratelimit::RateLimiter;
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::ChaCha20Poly1305;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use lp_model::bytes::{de_array, from_cbor, ser_array, to_cbor, vec_bytes};
use lp_model::ids::Key32;
use lp_model::{
    CoreError, DeviceId, DeviceKind, FrameReceiver, FrameSender, Hlc, Member, MemberEntry,
    MemberOp, Result, MAX_FRAME_BYTES,
};
use rand::rngs::OsRng;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::net::IpAddr;
use std::time::Duration;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// Join protocol version.
pub const JOIN_VERSION: u32 = 1;
/// How long either side waits for the next join message.
pub const JOIN_STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest message the admitter accepts from an unauthenticated joiner.
const MAX_JOINER_FRAME: usize = 16 * 1024;
/// Longest device name kept (characters).
pub const MAX_DEVICE_NAME_CHARS: usize = 64;

// ---------------------------------------------------------------- wire messages

/// Joiner → admitter.
#[derive(Serialize, Deserialize, Debug)]
pub(crate) enum JoinerMsg {
    Hello {
        v: u32,
        /// Joining with a one-time invite code instead of the group password.
        #[serde(default)]
        invite: bool,
    },
    Pake {
        #[serde(with = "vec_bytes")]
        msg: Vec<u8>,
    },
    Confirm {
        #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
        mac: [u8; 32],
        #[serde(with = "vec_bytes")]
        sealed: Vec<u8>,
    },
    Abort,
}

/// Why an admitter refused.
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RefuseCode {
    TooManyAttempts,
    NoGroup,
    Version,
    WrongPassword,
    Invalid,
    /// "Another of my devices" with a device code the admitter did not issue (or expired).
    WrongDeviceCode,
}

/// Admitter → joiner.
#[derive(Serialize, Deserialize, Debug)]
pub(crate) enum AdmitterMsg {
    Challenge {
        v: u32,
        #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
        group_id: [u8; 16],
        epoch: u32,
        #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
        salt: [u8; 16],
        kdf: KdfParams,
        name: String,
    },
    Refused {
        code: RefuseCode,
        retry_after_secs: u64,
    },
    Pake {
        #[serde(with = "vec_bytes")]
        msg: Vec<u8>,
        #[serde(serialize_with = "ser_array", deserialize_with = "de_array")]
        mac: [u8; 32],
    },
    Welcome {
        #[serde(with = "vec_bytes")]
        sealed: Vec<u8>,
    },
}

/// What proves the joiner may join.
#[derive(Clone, Copy, Debug)]
pub enum JoinSecret<'a> {
    /// The group password.
    Password(&'a str),
    /// A one-time invite code a member device shows (QR code or typed). The admitting device
    /// decides from the invite whether the joiner is one of its person's devices or a new
    /// person; the joiner never learns the group password.
    Invite(&'a str),
}

/// Normalize an invite or device code: upper case letters and digits only.
pub fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// The SPAKE2 input for an invite code. The code is short (8 characters), but SPAKE2 allows
/// no offline guessing; online guesses are rate limited and a code is withdrawn after a few
/// wrong tries, expires after minutes and works once.
pub fn invite_verifier(code: &str) -> Zeroizing<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(b"lp-invite-v1 ");
    h.update(normalize_code(code).as_bytes());
    Zeroizing::new(h.finalize().into())
}

/// An invite the admitting device has issued (see [`AdmitContext::invite`]).
#[derive(Clone, Debug)]
pub struct InviteSecret {
    /// Normalized code.
    pub code: String,
    /// The joiner becomes another device of the admitter's person (else a new person).
    pub my_device: bool,
}

/// Whose device the joiner is (teams, see `lp_model::people`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JoinAs {
    /// A new person in the team.
    NewPerson,
    /// Another device of the admitter's person, proven with the device code that person's
    /// device shows ("Add my device"). The join must go through that same device.
    MyDevice { code: String },
}

/// Sealed by the joiner after key confirmation.
#[derive(Serialize, Deserialize)]
pub(crate) struct JoinerInfo {
    pub(crate) device: DeviceId,
    pub(crate) name: String,
    pub(crate) kind: DeviceKind,
    pub(crate) sign_pub: Key32,
    pub(crate) dh_pub: Key32,
    /// Ed25519 signature over `"lp-join-v1 pop" || th` (proof of possession of `sign_pub`).
    #[serde(with = "vec_bytes")]
    pub(crate) pop: Vec<u8>,
    /// Absent from joiners built before teams: treated as a new person.
    #[serde(default)]
    pub(crate) join_as: Option<JoinAs>,
    /// The joiner's person when it joins a shared group as a new person (its My devices id);
    /// absent: the joiner itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) person: Option<DeviceId>,
}

/// Sealed by the admitter at the end.
#[derive(Serialize, Deserialize)]
struct Welcome {
    config: GroupConfig,
    log: Vec<MemberEntry>,
    /// The joiner became a new person in the admitter's shared group (1.1); absent: the
    /// admitter's own group.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    shared: bool,
}

// ---------------------------------------------------------------- public API

/// Result of a successful join. Store `config` with
/// [`GroupManager::store_joined`](crate::group::GroupManager::store_joined) and append `log`.
#[derive(Debug)]
pub struct JoinOutcome {
    pub config: GroupConfig,
    pub log: Vec<MemberEntry>,
    /// The admitting device's display name.
    pub admitter_name: String,
    /// Joined with an invite: no password is known on this device.
    pub invited: bool,
    /// Joined the admitter's shared group as a new person (store it as the shared group).
    pub shared: bool,
}

/// Persist callback: called with the joiner's new entry *before* the welcome is sent.
pub type PersistFn<'a> = &'a (dyn Fn(&MemberEntry) -> Result<()> + Send + Sync);

/// What the admitting member needs.
pub struct AdmitContext<'a> {
    pub config: &'a GroupConfig,
    /// Current membership log.
    pub log: &'a [MemberEntry],
    pub identity: &'a DeviceIdentity,
    pub rate_limiter: &'a RateLimiter,
    /// The joiner's address (IP only, the port changes per connection).
    pub peer_addr: IpAddr,
    /// Our display name, shown to the joiner.
    pub name: &'a str,
    /// Timestamp for the new `Add` entry.
    pub now: Hlc,
    /// Optional: append the new entry to the local log before the welcome goes out, so a
    /// crash cannot leave the joiner admitted but unknown here.
    pub persist: Option<PersistFn<'a>>,
    /// Checks (and uses up) a device code this device issued for "Add my device". `None`:
    /// no codes are accepted, every joiner becomes a new person.
    pub device_code: Option<DeviceCodeFn<'a>>,
    /// The invite this device currently shows, if any (joins without the password).
    pub invite: Option<&'a InviteSecret>,
    /// Told whether an invite join succeeded (`true`: use the invite up) or used a wrong code.
    pub on_invite: Option<&'a (dyn Fn(bool) + Send + Sync)>,
    /// Where a joiner that becomes a new person goes (the shared group, 1.1): called only
    /// then, it returns the shared group's configuration and log (making the group if there is
    /// none). `None`: new people are refused (`Invalid`) unless `legacy_people` is set.
    pub shared: Option<SharedFn<'a>>,
    /// Stores the new person's entry in the shared group's log before the welcome goes out.
    pub persist_shared: Option<PersistFn<'a>>,
    /// Admit new people into `log` itself (1.0 behaviour, tests).
    pub legacy_people: bool,
}

/// See [`AdmitContext::shared`].
pub type SharedFn<'a> = &'a (dyn Fn() -> Result<(GroupConfig, Vec<MemberEntry>)> + Send + Sync);

/// See [`AdmitContext::device_code`]: `true` if the code is valid; a valid code is used up.
pub type DeviceCodeFn<'a> = &'a (dyn Fn(&str) -> bool + Send + Sync);

/// Result of admitting a device.
#[derive(Debug)]
pub struct AdmitOutcome {
    /// The signed `Add` entry for the joiner (append it to the log). If the device was
    /// already a member with the same keys (a retried join), this is its existing entry.
    pub new_entry: MemberEntry,
    pub member: Member,
}

/// Clean a display name received from another device.
pub fn sanitize_name(name: &str) -> String {
    let mut s: String = name
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DEVICE_NAME_CHARS)
        .collect();
    // 64 characters can be up to 256 bytes (CJK, emoji), but a membership entry with a name
    // over `MAX_NAME_BYTES` is invalid: cut at a character boundary.
    while s.len() > membership::MAX_NAME_BYTES {
        s.pop();
    }
    let s = s.trim();
    if s.is_empty() {
        "Device".to_string()
    } else {
        s.to_string()
    }
}

// ---------------------------------------------------------------- helpers

async fn send_msg<S: FrameSender, T: Serialize>(tx: &mut S, m: &T) -> Result<Vec<u8>> {
    let bytes = to_cbor(m)?;
    tx.send(bytes.clone()).await?;
    Ok(bytes)
}

async fn recv_raw<R: FrameReceiver>(rx: &mut R, limit: usize) -> Result<Vec<u8>> {
    let frame = tokio::time::timeout(JOIN_STEP_TIMEOUT, rx.recv())
        .await
        .map_err(|_| CoreError::Timeout)??
        .ok_or(CoreError::Closed)?;
    if frame.len() > limit {
        return Err(CoreError::Protocol("join message too large".into()));
    }
    Ok(frame)
}

async fn recv_msg<R: FrameReceiver, T: DeserializeOwned>(
    rx: &mut R,
    limit: usize,
) -> Result<(T, Vec<u8>)> {
    let frame = recv_raw(rx, limit).await?;
    let m = from_cbor(&frame).map_err(|_| CoreError::Protocol("malformed join message".into()))?;
    Ok((m, frame))
}

/// Running transcript hash: SHA-256 over length-prefixed items.
pub(crate) struct Transcript(Sha256);

impl Transcript {
    pub(crate) fn new() -> Self {
        let mut t = Transcript(Sha256::new());
        t.add(b"lp-join-v1");
        t
    }
    pub(crate) fn add(&mut self, item: &[u8]) {
        self.0.update((item.len() as u32).to_be_bytes());
        self.0.update(item);
    }
    pub(crate) fn hash(&self) -> [u8; 32] {
        self.0.clone().finalize().into()
    }
}

pub(crate) fn spake_ids(group_id: &[u8; 16], epoch: u32) -> (Identity, Identity) {
    let mk = |role: &[u8]| {
        let mut v = b"lp-join-v1 ".to_vec();
        v.extend_from_slice(role);
        v.extend_from_slice(group_id);
        v.extend_from_slice(&epoch.to_be_bytes());
        Identity::new(&v)
    };
    (mk(b"joiner"), mk(b"admitter"))
}

/// Keys derived from the SPAKE2 output.
pub(crate) struct JoinKeys {
    pub(crate) confirm_admitter: Zeroizing<[u8; 32]>,
    pub(crate) confirm_joiner: Zeroizing<[u8; 32]>,
    pub(crate) seal_joiner: Zeroizing<[u8; 32]>,
    pub(crate) seal_admitter: Zeroizing<[u8; 32]>,
}

pub(crate) fn derive_keys(spake_key: &[u8], th: &[u8; 32]) -> Result<JoinKeys> {
    let hk = Hkdf::<Sha256>::new(Some(th), spake_key);
    let expand = |label: &[u8]| -> Result<Zeroizing<[u8; 32]>> {
        let mut out = Zeroizing::new([0u8; 32]);
        hk.expand(label, out.as_mut())
            .map_err(|_| CoreError::Crypto("hkdf".into()))?;
        Ok(out)
    };
    Ok(JoinKeys {
        confirm_admitter: expand(b"lp-join-v1 confirm admitter")?,
        confirm_joiner: expand(b"lp-join-v1 confirm joiner")?,
        seal_joiner: expand(b"lp-join-v1 seal joiner")?,
        seal_admitter: expand(b"lp-join-v1 seal admitter")?,
    })
}

pub(crate) fn confirm_mac(key: &[u8; 32], th: &[u8; 32]) -> [u8; 32] {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac key");
    mac.update(th);
    mac.finalize().into_bytes().into()
}

fn mac_ok(key: &[u8; 32], th: &[u8; 32], got: &[u8; 32]) -> bool {
    confirm_mac(key, th).ct_eq(got).into()
}

const ZERO_NONCE: [u8; 12] = [0u8; 12];

fn seal(key: &[u8; 32], aad: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    let c = ChaCha20Poly1305::new(key.into());
    c.encrypt((&ZERO_NONCE).into(), Payload { msg: plain, aad })
        .map_err(|_| CoreError::Crypto("seal".into()))
}

fn open(key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let c = ChaCha20Poly1305::new(key.into());
    c.decrypt((&ZERO_NONCE).into(), Payload { msg: sealed, aad })
        .map(Zeroizing::new)
        .map_err(|_| CoreError::Crypto("join message failed authentication".into()))
}

pub(crate) fn pop_message(th: &[u8; 32]) -> Vec<u8> {
    let mut m = b"lp-join-v1 pop".to_vec();
    m.extend_from_slice(th);
    m
}

fn refused_error(code: RefuseCode, retry_after_secs: u64) -> CoreError {
    match code {
        RefuseCode::TooManyAttempts => CoreError::TooManyAttempts { retry_after_secs },
        RefuseCode::NoGroup => CoreError::NoGroup,
        RefuseCode::Version => CoreError::Protocol("join protocol version not supported".into()),
        RefuseCode::WrongPassword => CoreError::WrongPassword,
        RefuseCode::Invalid => CoreError::Protocol("join refused".into()),
        RefuseCode::WrongDeviceCode => CoreError::WrongDeviceCode,
    }
}

// ---------------------------------------------------------------- joiner

/// Join a group through an admitting member reached over `tx`/`rx` (a plain, unencrypted
/// channel). Fails with `WrongPassword` if the password is wrong, `TooManyAttempts` while
/// the admitter is locking this address out. Must run inside a tokio runtime.
#[allow(clippy::too_many_arguments)]
pub async fn join<S: FrameSender, R: FrameReceiver>(
    tx: &mut S,
    rx: &mut R,
    secret: JoinSecret<'_>,
    identity: &DeviceIdentity,
    name: &str,
    kind: DeviceKind,
    join_as: JoinAs,
    person: Option<DeviceId>,
) -> Result<JoinOutcome> {
    let mut tr = Transcript::new();
    let invited = matches!(secret, JoinSecret::Invite(_));
    // A wrong invite code shows up as a failed key confirmation, like a wrong password.
    let wrong = if invited {
        CoreError::WrongDeviceCode
    } else {
        CoreError::WrongPassword
    };
    let hello = send_msg(
        tx,
        &JoinerMsg::Hello {
            v: JOIN_VERSION,
            invite: invited,
        },
    )
    .await?;
    tr.add(&hello);

    let (msg, frame) = recv_msg::<_, AdmitterMsg>(rx, MAX_JOINER_FRAME).await?;
    let (group_id, epoch, salt, kdf, admitter_name) = match msg {
        AdmitterMsg::Challenge {
            v,
            group_id,
            epoch,
            salt,
            kdf,
            name,
        } if v == JOIN_VERSION => (group_id, epoch, salt, kdf, name),
        AdmitterMsg::Challenge { .. } => {
            return Err(CoreError::Protocol(
                "join protocol version not supported".into(),
            ))
        }
        AdmitterMsg::Refused {
            code,
            retry_after_secs,
        } => return Err(refused_error(code, retry_after_secs)),
        _ => return Err(CoreError::Protocol("unexpected join message".into())),
    };
    tr.add(&frame);
    if !kdf.within_max() {
        return Err(CoreError::Protocol("KDF parameters out of range".into()));
    }

    let verifier = match secret {
        JoinSecret::Password(password) => {
            let pw = Zeroizing::new(password.to_string());
            tokio::task::spawn_blocking(move || derive_verifier(&pw, &salt, kdf))
                .await
                .map_err(|_| CoreError::Crypto("key derivation task failed".into()))??
        }
        JoinSecret::Invite(code) => invite_verifier(code),
    };

    let (id_j, id_a) = spake_ids(&group_id, epoch);
    let (spake, pake_j) = Spake2::<Ed25519Group>::start_a_with_rng(
        &Password::new(verifier.as_slice()),
        &id_j,
        &id_a,
        OsRng,
    );
    send_msg(
        tx,
        &JoinerMsg::Pake {
            msg: pake_j.clone(),
        },
    )
    .await?;
    tr.add(&pake_j);

    let (msg, _) = recv_msg::<_, AdmitterMsg>(rx, MAX_JOINER_FRAME).await?;
    let (pake_a, mac_a) = match msg {
        AdmitterMsg::Pake { msg, mac } => (msg, mac),
        AdmitterMsg::Refused {
            code,
            retry_after_secs,
        } => return Err(refused_error(code, retry_after_secs)),
        _ => return Err(CoreError::Protocol("unexpected join message".into())),
    };
    let key = Zeroizing::new(
        spake
            .finish(&pake_a)
            .map_err(|_| CoreError::Protocol("bad PAKE message".into()))?,
    );
    tr.add(&pake_a);
    let th = tr.hash();
    let keys = derive_keys(&key, &th)?;

    if !mac_ok(&keys.confirm_admitter, &th, &mac_a) {
        // Wrong password or code (or someone in the middle). Tell the admitter and stop.
        let _ = send_msg(tx, &JoinerMsg::Abort).await;
        return Err(wrong);
    }

    let info = JoinerInfo {
        device: identity.device(),
        name: sanitize_name(name),
        kind,
        sign_pub: identity.sign_pub(),
        dh_pub: identity.dh_pub(),
        pop: identity.sign(&pop_message(&th)).to_vec(),
        join_as: Some(join_as),
        person,
    };
    let sealed = seal(&keys.seal_joiner, &th, &to_cbor(&info)?)?;
    send_msg(
        tx,
        &JoinerMsg::Confirm {
            mac: confirm_mac(&keys.confirm_joiner, &th),
            sealed,
        },
    )
    .await?;

    let (msg, _) = recv_msg::<_, AdmitterMsg>(rx, MAX_FRAME_BYTES).await?;
    let sealed = match msg {
        AdmitterMsg::Welcome { sealed } => sealed,
        AdmitterMsg::Refused {
            code: RefuseCode::WrongPassword,
            ..
        } => return Err(wrong),
        AdmitterMsg::Refused {
            code,
            retry_after_secs,
        } => return Err(refused_error(code, retry_after_secs)),
        _ => return Err(CoreError::Protocol("unexpected join message".into())),
    };
    let plain = open(&keys.seal_admitter, &th, &sealed)?;
    let welcome: Welcome =
        from_cbor(&plain).map_err(|_| CoreError::Protocol("malformed welcome".into()))?;

    // Sanity checks: the configuration matches the challenge and our password, and the log
    // is a valid log of this group that contains us with our keys.
    let cfg = &welcome.config;
    if !welcome.shared {
        if cfg.group_id != group_id || cfg.epoch != epoch || cfg.salt != salt || cfg.kdf != kdf {
            return Err(CoreError::Protocol(
                "welcome does not match the challenge".into(),
            ));
        }
        if !invited && !bool::from(cfg.password_verifier.ct_eq(&*verifier)) {
            return Err(CoreError::Protocol(
                "welcome has a different verifier".into(),
            ));
        }
    }
    if !cfg.kdf.within_max() {
        return Err(CoreError::Protocol("KDF parameters out of range".into()));
    }
    let st = membership::verify_log(&cfg.group_id, &welcome.log)?;
    match st.member(&identity.device()) {
        Some(m)
            if !m.removed && m.sign_pub == identity.sign_pub() && m.dh_pub == identity.dh_pub() => {
        }
        _ => {
            return Err(CoreError::Protocol(
                "welcome log does not admit this device".into(),
            ))
        }
    }
    Ok(JoinOutcome {
        config: welcome.config,
        log: welcome.log,
        admitter_name: sanitize_name(&admitter_name),
        invited,
        shared: welcome.shared,
    })
}

// ---------------------------------------------------------------- admitter

/// Admit a joining device over `tx`/`rx` (plain channel). Returns the new `Add` entry on
/// success; `WrongPassword` if the joiner's PAKE did not match; `TooManyAttempts` if the
/// address is locked out (the joiner is told the same). Must run inside a tokio runtime.
pub async fn admit<S: FrameSender, R: FrameReceiver>(
    tx: &mut S,
    rx: &mut R,
    ctx: &AdmitContext<'_>,
) -> Result<AdmitOutcome> {
    let mut tr = Transcript::new();
    let (msg, hello) = recv_msg::<_, JoinerMsg>(rx, MAX_JOINER_FRAME).await?;
    let invited = match msg {
        JoinerMsg::Hello { v, invite } if v == JOIN_VERSION => invite,
        JoinerMsg::Hello { .. } => {
            let _ = send_msg(
                tx,
                &AdmitterMsg::Refused {
                    code: RefuseCode::Version,
                    retry_after_secs: 0,
                },
            )
            .await;
            return Err(CoreError::Protocol(
                "join protocol version not supported".into(),
            ));
        }
        _ => return Err(CoreError::Protocol("unexpected join message".into())),
    };
    tr.add(&hello);

    // Counts as a failure until the joiner proves the password.
    if let Err(e) = ctx.rate_limiter.begin(ctx.peer_addr) {
        if let CoreError::TooManyAttempts { retry_after_secs } = e {
            let _ = send_msg(
                tx,
                &AdmitterMsg::Refused {
                    code: RefuseCode::TooManyAttempts,
                    retry_after_secs,
                },
            )
            .await;
        }
        return Err(e);
    }

    // An invite join needs an invite this device shows right now.
    let invite = if invited {
        match ctx.invite {
            Some(i) => Some(i),
            None => {
                let _ = send_msg(
                    tx,
                    &AdmitterMsg::Refused {
                        code: RefuseCode::WrongDeviceCode,
                        retry_after_secs: 0,
                    },
                )
                .await;
                return Err(CoreError::WrongDeviceCode);
            }
        }
    } else {
        None
    };
    let wrong = || {
        if let (Some(_), Some(f)) = (invite, ctx.on_invite) {
            f(false);
        }
        if invite.is_some() {
            CoreError::WrongDeviceCode
        } else {
            CoreError::WrongPassword
        }
    };
    let cfg = ctx.config;
    let secret: Zeroizing<[u8; 32]> = match invite {
        Some(i) => invite_verifier(&i.code),
        None => Zeroizing::new(cfg.password_verifier),
    };
    let challenge = send_msg(
        tx,
        &AdmitterMsg::Challenge {
            v: JOIN_VERSION,
            group_id: cfg.group_id,
            epoch: cfg.epoch,
            salt: cfg.salt,
            kdf: cfg.kdf,
            name: sanitize_name(ctx.name),
        },
    )
    .await?;
    tr.add(&challenge);

    let (msg, _) = recv_msg::<_, JoinerMsg>(rx, MAX_JOINER_FRAME).await?;
    let JoinerMsg::Pake { msg: pake_j } = msg else {
        return Err(CoreError::Protocol("unexpected join message".into()));
    };
    let (id_j, id_a) = spake_ids(&cfg.group_id, cfg.epoch);
    let (spake, pake_a) = Spake2::<Ed25519Group>::start_b_with_rng(
        &Password::new(secret.as_slice()),
        &id_j,
        &id_a,
        OsRng,
    );
    let key = match spake.finish(&pake_j) {
        Ok(k) => Zeroizing::new(k),
        Err(_) => {
            let _ = send_msg(
                tx,
                &AdmitterMsg::Refused {
                    code: RefuseCode::Invalid,
                    retry_after_secs: 0,
                },
            )
            .await;
            return Err(CoreError::Protocol("bad PAKE message".into()));
        }
    };
    tr.add(&pake_j);
    tr.add(&pake_a);
    let th = tr.hash();
    let keys = derive_keys(&key, &th)?;
    send_msg(
        tx,
        &AdmitterMsg::Pake {
            msg: pake_a,
            mac: confirm_mac(&keys.confirm_admitter, &th),
        },
    )
    .await?;

    let (mac_j, sealed) = match recv_msg::<_, JoinerMsg>(rx, MAX_JOINER_FRAME).await {
        Ok((JoinerMsg::Confirm { mac, sealed }, _)) => (mac, sealed),
        // The joiner saw our confirmation fail (wrong password) or went away.
        Ok((JoinerMsg::Abort, _)) | Err(CoreError::Closed) => return Err(wrong()),
        Ok(_) => return Err(CoreError::Protocol("unexpected join message".into())),
        Err(e) => return Err(e),
    };
    if !mac_ok(&keys.confirm_joiner, &th, &mac_j) {
        let _ = send_msg(
            tx,
            &AdmitterMsg::Refused {
                code: RefuseCode::WrongPassword,
                retry_after_secs: 0,
            },
        )
        .await;
        return Err(wrong());
    }
    // The joiner knows the password.
    ctx.rate_limiter.succeeded(ctx.peer_addr)?;

    let plain = open(&keys.seal_joiner, &th, &sealed)?;
    let info: JoinerInfo =
        from_cbor(&plain).map_err(|_| CoreError::Protocol("malformed joiner info".into()))?;
    // A new person goes to the shared group (1.1); "my device" joins stay in this group.
    let new_person = match (invite, &info.join_as) {
        (Some(i), _) => !i.my_device,
        (None, Some(JoinAs::MyDevice { .. })) => false,
        _ => true,
    };
    let target: Option<(GroupConfig, Vec<MemberEntry>)> = if new_person && !ctx.legacy_people {
        match ctx.shared.map(|f| f()) {
            Some(Ok(t)) => Some(t),
            Some(Err(e)) => {
                let _ = send_msg(
                    tx,
                    &AdmitterMsg::Refused {
                        code: RefuseCode::Invalid,
                        retry_after_secs: 0,
                    },
                )
                .await;
                return Err(e);
            }
            None => {
                let _ = send_msg(
                    tx,
                    &AdmitterMsg::Refused {
                        code: RefuseCode::Invalid,
                        retry_after_secs: 0,
                    },
                )
                .await;
                return Err(CoreError::Invalid("no shared group to join as a new person".into()));
            }
        }
    } else {
        None
    };
    let prepared = match &target {
        None => admit_checked(ctx, &info, &th, invite),
        Some((_, slog)) => {
            if !verify_signature(&info.sign_pub, &pop_message(&th), &info.pop) {
                Err(CoreError::Invalid("joiner key proof failed".into()))
            } else {
                let np = InviteSecret {
                    code: String::new(),
                    my_device: false,
                };
                // After everything in the shared log (it may have been made just now).
                let now = slog
                    .iter()
                    .map(|e| Hlc(e.hlc.0 + 1))
                    .max()
                    .map_or(ctx.now, |h| h.max(ctx.now));
                // `ctx.log` is my My devices: only my own devices may join as my person.
                checked_add(slog, ctx.identity, now, None, &info, Some(&np), Some(ctx.log))
            }
        }
    }
    .and_then(|(entry, member)| {
        let (wcfg, base): (&GroupConfig, &[MemberEntry]) = match &target {
            None => (cfg, ctx.log),
            Some((c, l)) => (c, l),
        };
        // Only the entries that count: a stored entry can stop counting after it was
        // accepted (its author's earlier-dated removal arrived later, protocol.md §8 O1/O2),
        // and the joiner rejects a log with invalid entries.
        let valid = membership::derive(base).valid;
        let mut log: Vec<MemberEntry> = base
            .iter()
            .filter(|e| valid.contains(&e.id))
            .cloned()
            .collect();
        if !log.iter().any(|e| e.id == entry.id) {
            log.push(entry.clone());
        }
        let welcome = Zeroizing::new(to_cbor(&Welcome {
            config: wcfg.clone(),
            log,
            shared: target.is_some(),
        })?);
        if welcome.len() > MAX_FRAME_BYTES - 1024 {
            return Err(CoreError::Invalid("membership log too large".into()));
        }
        Ok((entry, member, welcome))
    });
    let (entry, member, welcome) = match prepared {
        Ok(v) => v,
        Err(e) => {
            let code = match e {
                CoreError::WrongDeviceCode => RefuseCode::WrongDeviceCode,
                _ => RefuseCode::Invalid,
            };
            let _ = send_msg(
                tx,
                &AdmitterMsg::Refused {
                    code,
                    retry_after_secs: 0,
                },
            )
            .await;
            return Err(e);
        }
    };
    let persist = match &target {
        None => ctx.persist,
        Some(_) => ctx.persist_shared,
    };
    if let Some(persist) = persist {
        persist(&entry)?;
    }
    let sealed = seal(&keys.seal_admitter, &th, &welcome)?;
    send_msg(tx, &AdmitterMsg::Welcome { sealed }).await?;
    if let (Some(_), Some(f)) = (invite, ctx.on_invite) {
        f(true);
    }
    Ok(AdmitOutcome {
        new_entry: entry,
        member,
    })
}

/// Validate the joiner's info and produce its `Add` entry.
fn admit_checked(
    ctx: &AdmitContext<'_>,
    info: &JoinerInfo,
    th: &[u8; 32],
    invite: Option<&InviteSecret>,
) -> Result<(MemberEntry, Member)> {
    if !verify_signature(&info.sign_pub, &pop_message(th), &info.pop) {
        return Err(CoreError::Invalid("joiner key proof failed".into()));
    }
    checked_add(ctx.log, ctx.identity, ctx.now, ctx.device_code, info, invite, None)
}

/// The person a joiner that becomes "a new person" (shared-group code, password or nearby
/// invitation) is added as. It says which person it is (`JoinerInfo::person`: its own My
/// devices' person, so all of its devices end up as one person); the admitter checks the claim
/// instead of signing it as given, because it signs with its own authority:
/// - the joiner's own device id, or an id no current member uses, as person or as device: a
///   new person (a device whose My devices were founded by another of its devices);
/// - the admitter's own person: only when the joiner really is one of the admitter's devices,
///   a current member of `own_devices` (the admitter's My devices log) with that person there.
///   Anyone else claiming it would show as the admitter's device and could rename them;
/// - anything else (another member's person or device id): refused.
pub(crate) fn claimed_person(
    st: &membership::MembershipState,
    admitter: &DeviceId,
    info: &JoinerInfo,
    own_devices: Option<&[MemberEntry]>,
) -> Result<DeviceId> {
    let Some(claimed) = info.person else {
        return Ok(info.device);
    };
    if claimed == info.device {
        return Ok(claimed);
    }
    let current = || st.members.iter().filter(|m| !m.removed);
    if st.person_of(admitter) == Some(claimed) {
        let verified = own_devices.is_some_and(|log| {
            let p = membership::derive(log);
            p.member(&info.device)
                .is_some_and(|m| !m.removed && p.person_of(admitter) == Some(m.person) && m.person == claimed)
        });
        if verified {
            return Ok(claimed);
        }
        return Err(CoreError::Invalid(
            "joiner claims to be one of this person's devices".into(),
        ));
    }
    if current().any(|m| m.person == claimed || m.device == claimed) {
        return Err(CoreError::Invalid(
            "joiner claims a person that is already in the group".into(),
        ));
    }
    Ok(claimed)
}

/// The `Add` entry for a joiner whose key proof was checked: refuses when this device is not
/// a member or the joiner's id or keys are taken; a retried join gets its existing entry.
pub(crate) fn checked_add(
    log: &[MemberEntry],
    identity: &DeviceIdentity,
    now: Hlc,
    device_code: Option<DeviceCodeFn<'_>>,
    info: &JoinerInfo,
    invite: Option<&InviteSecret>,
    own_devices: Option<&[MemberEntry]>,
) -> Result<(MemberEntry, Member)> {
    let st = membership::derive(log);
    if !st.is_member(&identity.device()) {
        return Err(CoreError::NotMember);
    }
    if let Some(m) = st.member(&info.device) {
        if !m.removed {
            if m.sign_pub == info.sign_pub && m.dh_pub == info.dh_pub {
                // A retried join: hand back the existing entry.
                let existing = log
                    .iter()
                    .filter(|e| st.valid.contains(&e.id))
                    .filter(
                        |e| matches!(&e.op, MemberOp::Add { device, .. } if *device == info.device),
                    )
                    .max_by_key(|e| (e.hlc, e.id))
                    .cloned()
                    .ok_or_else(|| CoreError::Corrupt("member without add entry".into()))?;
                return Ok((existing, m.clone()));
            }
            return Err(CoreError::Invalid("device id already in use".into()));
        }
    }
    // Whose device: only a code this device issued makes the joiner one of our person's
    // devices (and so able to see that person's private records).
    let person = match (invite, &info.join_as) {
        // An invite decides by itself what the joiner becomes.
        (Some(i), _) if i.my_device => st
            .person_of(&identity.device())
            .ok_or(CoreError::NotMember)?,
        (Some(_), _) => claimed_person(&st, &identity.device(), info, own_devices)?,
        (None, Some(JoinAs::MyDevice { code })) => {
            let ok = device_code.is_some_and(|check| check(code.trim()));
            if !ok {
                return Err(CoreError::WrongDeviceCode);
            }
            st.person_of(&identity.device())
                .ok_or(CoreError::NotMember)?
        }
        (None, Some(JoinAs::NewPerson) | None) => info.device,
    };
    let op = MemberOp::Add {
        device: info.device,
        name: sanitize_name(&info.name),
        kind: info.kind,
        sign_pub: info.sign_pub,
        dh_pub: info.dh_pub,
        person: Some(person),
    };
    let entry = sign_entry(identity, op, now);
    if membership::accept_members(log, std::slice::from_ref(&entry)) != [entry.clone()] {
        return Err(CoreError::Invalid("joiner cannot be added".into()));
    }
    let mut log = log.to_vec();
    log.push(entry.clone());
    let member = membership::derive(&log)
        .member(&info.device)
        .cloned()
        .ok_or_else(|| CoreError::Invalid("joiner cannot be added".into()))?;
    Ok((entry, member))
}
