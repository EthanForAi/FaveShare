//! Encrypted channel between members: Noise `XX` (25519, ChaChaPoly, BLAKE2s) over a frame
//! channel, with application frames up to [`MAX_FRAME_BYTES`] fragmented across Noise
//! messages. See `docs/protocol.md` §4.

use crate::identity::DeviceIdentity;
use lp_model::ids::Key32;
use lp_model::{CoreError, FrameReceiver, FrameSender, Result, MAX_FRAME_BYTES};
use snow::{HandshakeState, StatelessTransportState};
use std::sync::Arc;
use std::time::Duration;

/// The Noise protocol name.
pub const NOISE_PARAMS: &str = "Noise_XX_25519_ChaChaPoly_BLAKE2s";
/// Prologue prefix; the group id follows.
pub const PROLOGUE_PREFIX: &[u8] = b"localpocket-v1";
/// Largest Noise message (spec limit).
pub const NOISE_MAX_MSG: usize = 65535;
const TAG_LEN: usize = 16;
/// Largest application payload carried by one Noise message (1 byte is the flag).
pub const MAX_FRAGMENT: usize = NOISE_MAX_MSG - TAG_LEN - 1;
/// How long each handshake step may take.
pub const HANDSHAKE_STEP_TIMEOUT: Duration = Duration::from_secs(15);

/// The error text of a handshake whose other side is in another group (its prologue differs)
/// or answered with a bad key. Noise `XX` exchanges the static keys inside the handshake, so
/// in practice it means the two devices are in different groups.
pub const HANDSHAKE_MISMATCH: &str = "noise handshake failed (different group or bad key)";

/// True when `e` is the handshake failure [`HANDSHAKE_MISMATCH`] describes.
pub fn is_handshake_mismatch(e: &CoreError) -> bool {
    matches!(e, CoreError::Crypto(m) if m == HANDSHAKE_MISMATCH)
}

const FLAG_FINAL: u8 = 0x00;
const FLAG_MORE: u8 = 0x01;

/// The prologue for sessions inside `group_id`: devices of different groups cannot
/// complete the handshake.
pub fn session_prologue(group_id: &[u8; 16]) -> Vec<u8> {
    let mut p = PROLOGUE_PREFIX.to_vec();
    p.extend_from_slice(group_id);
    p
}

fn noise_err(e: snow::Error) -> CoreError {
    CoreError::Crypto(format!("noise: {e}"))
}

fn builder<'a>(identity: &'a DeviceIdentity, prologue: &'a [u8]) -> Result<snow::Builder<'a>> {
    let params = NOISE_PARAMS.parse().map_err(noise_err)?;
    Ok(snow::Builder::new(params)
        .local_private_key(identity.dh_secret())
        .prologue(prologue))
}

async fn hs_recv<R: FrameReceiver>(rx: &mut R) -> Result<Vec<u8>> {
    let f = tokio::time::timeout(HANDSHAKE_STEP_TIMEOUT, rx.recv())
        .await
        .map_err(|_| CoreError::Timeout)??
        .ok_or(CoreError::Closed)?;
    if f.len() > NOISE_MAX_MSG {
        return Err(CoreError::Protocol("handshake message too large".into()));
    }
    Ok(f)
}

async fn hs_write<S: FrameSender>(hs: &mut HandshakeState, tx: &mut S) -> Result<()> {
    let mut buf = vec![0u8; NOISE_MAX_MSG];
    let n = hs.write_message(&[], &mut buf).map_err(noise_err)?;
    buf.truncate(n);
    tx.send(buf).await
}

fn hs_read(hs: &mut HandshakeState, msg: &[u8]) -> Result<()> {
    let mut buf = vec![0u8; NOISE_MAX_MSG];
    hs.read_message(msg, &mut buf)
        .map(|_| ())
        .map_err(|_| CoreError::Crypto(HANDSHAKE_MISMATCH.into()))
}

fn finish<S: FrameSender, R: FrameReceiver>(
    hs: HandshakeState,
    tx: S,
    rx: R,
) -> Result<(SecureSender<S>, SecureReceiver<R>, Key32)> {
    finish_hashed(hs, tx, rx).map(|(s, r, k, _)| (s, r, k))
}

/// The handshake halves, the peer's static key and the Noise handshake hash.
pub type HashedChannel<S, R> = (SecureSender<S>, SecureReceiver<R>, Key32, [u8; 32]);

fn finish_hashed<S: FrameSender, R: FrameReceiver>(
    hs: HandshakeState,
    tx: S,
    rx: R,
) -> Result<HashedChannel<S, R>> {
    let hash: [u8; 32] = hs
        .get_handshake_hash()
        .try_into()
        .map_err(|_| CoreError::Crypto("bad handshake hash".into()))?;
    let remote = hs
        .get_remote_static()
        .ok_or_else(|| CoreError::Crypto("no remote static key".into()))?;
    let peer: [u8; 32] = remote
        .try_into()
        .map_err(|_| CoreError::Crypto("bad remote static key".into()))?;
    let state = Arc::new(hs.into_stateless_transport_mode().map_err(noise_err)?);
    Ok((
        SecureSender {
            inner: tx,
            state: state.clone(),
            nonce: 0,
            broken: false,
        },
        SecureReceiver {
            inner: rx,
            state,
            nonce: 0,
            broken: false,
        },
        Key32(peer),
        hash,
    ))
}

/// Run the initiator side of the handshake. Returns the encrypted halves and the peer's
/// static key; check it with [`authenticate_member`](crate::membership::authenticate_member).
pub async fn secure_initiate<S: FrameSender, R: FrameReceiver>(
    mut tx: S,
    mut rx: R,
    identity: &DeviceIdentity,
    prologue: &[u8],
) -> Result<(SecureSender<S>, SecureReceiver<R>, Key32)> {
    let mut hs = builder(identity, prologue)?
        .build_initiator()
        .map_err(noise_err)?;
    hs_write(&mut hs, &mut tx).await?; // -> e
    let m2 = hs_recv(&mut rx).await?; // <- e, ee, s, es
    hs_read(&mut hs, &m2)?;
    hs_write(&mut hs, &mut tx).await?; // -> s, se
    finish(hs, tx, rx)
}

/// Run the responder side of the handshake.
pub async fn secure_respond<S: FrameSender, R: FrameReceiver>(
    mut tx: S,
    mut rx: R,
    identity: &DeviceIdentity,
    prologue: &[u8],
) -> Result<(SecureSender<S>, SecureReceiver<R>, Key32)> {
    let mut hs = builder(identity, prologue)?
        .build_responder()
        .map_err(noise_err)?;
    let m1 = hs_recv(&mut rx).await?;
    hs_read(&mut hs, &m1)?;
    hs_write(&mut hs, &mut tx).await?;
    let m3 = hs_recv(&mut rx).await?;
    hs_read(&mut hs, &m3)?;
    finish(hs, tx, rx)
}

/// [`secure_initiate`] that also returns the handshake hash (both ends compute the same
/// hash only if nobody sat in the middle; nearby invites show a number derived from it).
pub async fn secure_initiate_hashed<S: FrameSender, R: FrameReceiver>(
    mut tx: S,
    mut rx: R,
    identity: &DeviceIdentity,
    prologue: &[u8],
) -> Result<HashedChannel<S, R>> {
    let mut hs = builder(identity, prologue)?
        .build_initiator()
        .map_err(noise_err)?;
    hs_write(&mut hs, &mut tx).await?;
    let m2 = hs_recv(&mut rx).await?;
    hs_read(&mut hs, &m2)?;
    hs_write(&mut hs, &mut tx).await?;
    finish_hashed(hs, tx, rx)
}

/// [`secure_respond`] that also returns the handshake hash.
pub async fn secure_respond_hashed<S: FrameSender, R: FrameReceiver>(
    mut tx: S,
    mut rx: R,
    identity: &DeviceIdentity,
    prologue: &[u8],
) -> Result<HashedChannel<S, R>> {
    let mut hs = builder(identity, prologue)?
        .build_responder()
        .map_err(noise_err)?;
    let m1 = hs_recv(&mut rx).await?;
    hs_read(&mut hs, &m1)?;
    hs_write(&mut hs, &mut tx).await?;
    let m3 = hs_recv(&mut rx).await?;
    hs_read(&mut hs, &m3)?;
    finish_hashed(hs, tx, rx)
}

/// Encrypting half. Independent of [`SecureReceiver`], so both can run in separate tasks.
pub struct SecureSender<S> {
    inner: S,
    state: Arc<StatelessTransportState>,
    nonce: u64,
    broken: bool,
}

/// Decrypting half.
pub struct SecureReceiver<R> {
    inner: R,
    state: Arc<StatelessTransportState>,
    nonce: u64,
    broken: bool,
}

impl<S: FrameSender> SecureSender<S> {
    async fn send_inner(&mut self, frame: Vec<u8>) -> Result<()> {
        if self.broken {
            return Err(CoreError::Closed);
        }
        if frame.len() > MAX_FRAME_BYTES {
            return Err(CoreError::Invalid(format!(
                "frame of {} bytes exceeds the limit",
                frame.len()
            )));
        }
        let mut chunks: Vec<&[u8]> = frame.chunks(MAX_FRAGMENT).collect();
        if chunks.is_empty() {
            chunks.push(&[]);
        }
        let last = chunks.len() - 1;
        let mut plain = Vec::with_capacity(MAX_FRAGMENT + 1);
        for (i, chunk) in chunks.into_iter().enumerate() {
            plain.clear();
            plain.push(if i == last { FLAG_FINAL } else { FLAG_MORE });
            plain.extend_from_slice(chunk);
            let mut out = vec![0u8; plain.len() + TAG_LEN];
            if self.nonce == u64::MAX {
                self.broken = true;
                return Err(CoreError::Crypto("nonce exhausted".into()));
            }
            let n = self
                .state
                .write_message(self.nonce, &plain, &mut out)
                .map_err(|e| {
                    self.broken = true;
                    noise_err(e)
                })?;
            self.nonce += 1;
            out.truncate(n);
            if let Err(e) = self.inner.send(out).await {
                self.broken = true;
                return Err(e);
            }
        }
        Ok(())
    }
}

impl<S: FrameSender> FrameSender for SecureSender<S> {
    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        self.send_inner(frame).await
    }
}

impl<R: FrameReceiver> SecureReceiver<R> {
    async fn recv_inner(&mut self) -> Result<Option<Vec<u8>>> {
        if self.broken {
            return Err(CoreError::Closed);
        }
        let mut acc: Vec<u8> = Vec::new();
        let mut started = false;
        let mut buf = vec![0u8; NOISE_MAX_MSG];
        loop {
            let Some(msg) = self.inner.recv().await? else {
                if started {
                    self.broken = true;
                    return Err(CoreError::Protocol(
                        "connection closed inside a frame".into(),
                    ));
                }
                return Ok(None);
            };
            started = true;
            if msg.len() > NOISE_MAX_MSG || msg.len() < TAG_LEN + 1 {
                self.broken = true;
                return Err(CoreError::Protocol("bad encrypted message size".into()));
            }
            let n = match self.state.read_message(self.nonce, &msg, &mut buf) {
                Ok(n) => n,
                Err(_) => {
                    self.broken = true;
                    return Err(CoreError::Crypto("message failed authentication".into()));
                }
            };
            self.nonce += 1;
            let (flag, data) = (buf[0], &buf[1..n]);
            if acc.len() + data.len() > MAX_FRAME_BYTES {
                self.broken = true;
                return Err(CoreError::Protocol("frame exceeds the limit".into()));
            }
            acc.extend_from_slice(data);
            match flag {
                FLAG_FINAL => return Ok(Some(acc)),
                FLAG_MORE => {}
                _ => {
                    self.broken = true;
                    return Err(CoreError::Protocol("bad fragment flag".into()));
                }
            }
        }
    }
}

impl<R: FrameReceiver> FrameReceiver for SecureReceiver<R> {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        self.recv_inner().await
    }
}
