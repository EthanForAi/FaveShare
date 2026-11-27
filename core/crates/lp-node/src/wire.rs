//! The connection preamble and frame-tap wrappers.
//!
//! Every TCP connection starts with one plain lp-net frame of exactly 16 bytes:
//!
//! ```text
//! "LPv1" (4) | kind (1): 'J' join, 'S' sync, 'I' invite | 3 zero bytes | nonce (8, big-endian)
//! ```
//!
//! * **Join** (`J`, nonce 0): the joiner runs `lp_crypto::join`, the member `lp_crypto::admit`
//!   over plain frames on the same connection, which is closed afterwards.
//! * **Sync** (`S`): Noise XX (`secure_initiate` / `secure_respond`), then membership
//!   authentication, then `lp_sync::run_session`. The random nonce chosen by the dialing side
//!   breaks ties when two connections between the same pair exist (see `conn.rs`).
//! * **Invite** (`I`, nonce 0): a nearby invite (`lp_crypto::InviteChannel`, see `invite.rs`).
//!   Only devices that advertise TXT `i=1` are sent one.
//!
//! Anything else is closed without an answer.

use crate::config::FrameTap;
use lp_model::{CoreError, DeviceId, FrameReceiver, FrameSender, Result};
use std::sync::Arc;

const MAGIC: &[u8; 4] = b"LPv1";
pub(crate) const PREAMBLE_LEN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Preamble {
    Join,
    Sync { nonce: u64 },
    /// A sync session in the shared group (`T`); `Sync` is My devices.
    SyncShared { nonce: u64 },
    Invite,
}

impl Preamble {
    pub(crate) fn encode(self) -> Vec<u8> {
        let (kind, nonce) = match self {
            Preamble::Join => (b'J', 0),
            Preamble::Sync { nonce } => (b'S', nonce),
            Preamble::SyncShared { nonce } => (b'T', nonce),
            Preamble::Invite => (b'I', 0),
        };
        let mut v = Vec::with_capacity(PREAMBLE_LEN);
        v.extend_from_slice(MAGIC);
        v.push(kind);
        v.extend_from_slice(&[0, 0, 0]);
        v.extend_from_slice(&nonce.to_be_bytes());
        v
    }

    pub(crate) fn decode(f: &[u8]) -> Result<Preamble> {
        if f.len() != PREAMBLE_LEN || &f[..4] != MAGIC || f[5..8] != [0, 0, 0] {
            return Err(CoreError::Protocol("bad connection preamble".into()));
        }
        let nonce = u64::from_be_bytes(
            f[8..16]
                .try_into()
                .map_err(|_| CoreError::Protocol("bad preamble".into()))?,
        );
        match f[4] {
            b'J' => Ok(Preamble::Join),
            b'S' => Ok(Preamble::Sync { nonce }),
            b'T' => Ok(Preamble::SyncShared { nonce }),
            b'I' => Ok(Preamble::Invite),
            _ => Err(CoreError::Protocol("unknown connection kind".into())),
        }
    }
}

/// Sender that shows every frame to a [`FrameTap`] first.
pub(crate) struct TapTx<S> {
    pub inner: S,
    pub tap: Option<Arc<dyn FrameTap>>,
    pub peer: Option<DeviceId>,
}

impl<S: FrameSender> FrameSender for TapTx<S> {
    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        if let Some(t) = &self.tap {
            t.frame(self.peer, true, &frame);
        }
        self.inner.send(frame).await
    }
}

/// Receiver that shows every frame to a [`FrameTap`].
pub(crate) struct TapRx<R> {
    pub inner: R,
    pub tap: Option<Arc<dyn FrameTap>>,
    pub peer: Option<DeviceId>,
}

impl<R: FrameReceiver> FrameReceiver for TapRx<R> {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        let f = self.inner.recv().await?;
        if let (Some(t), Some(f)) = (&self.tap, &f) {
            t.frame(self.peer, false, f);
        }
        Ok(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preamble_round_trip() {
        for p in [
            Preamble::Join,
            Preamble::Sync { nonce: 0 },
            Preamble::Sync {
                nonce: u64::MAX - 7,
            },
        ] {
            let b = p.encode();
            assert_eq!(b.len(), PREAMBLE_LEN);
            assert_eq!(Preamble::decode(&b).unwrap(), p);
        }
        let mut bad = Preamble::Join.encode();
        bad[4] = b'X';
        assert!(Preamble::decode(&bad).is_err());
        assert!(Preamble::decode(b"LPv1S").is_err());
        assert!(Preamble::decode(b"GET / HTTP/1.1\r\n").is_err());
    }
}
