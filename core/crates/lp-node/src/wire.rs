//! The connection preamble and frame-tap wrappers.
//!
//! Every TCP connection starts with one plain lp-net frame of exactly 16 bytes:
//!
//! ```text
//! "LPv1" (4) | kind (1): 'J' join, 'S'/'T' sync, 'I' invite, 'A' ask to join | 3 zero bytes |
//! nonce (8, big-endian)
//! ```
//!
//! * **Join** (`J`, nonce 0): the joiner runs `lp_crypto::join`, the member `lp_crypto::admit`
//!   over plain frames on the same connection, which is closed afterwards.
//! * **Sync** (`S`): Noise XX (`secure_initiate` / `secure_respond`), then membership
//!   authentication, then `lp_sync::run_session`. The random nonce chosen by the dialing side
//!   breaks ties when two connections between the same pair exist (see `conn.rs`).
//! * **Invite** (`I`, nonce 0): a nearby invite (`lp_crypto::InviteChannel`, see `invite.rs`).
//!   Only devices that advertise TXT `i=1` are sent one.
//! * **Ask to join** (`A`, nonce 0): a request to join the member's shared group
//!   (`lp_crypto::JoinRequestChannel`, see `ask.rs`). Only devices that advertise TXT `j=1` are
//!   sent one; an older build closes the connection at once (unknown kind), and the asking
//!   device's `ask_to_join` fails.
//! * **Send** (`D`, nonce 0): one of my devices sends items here on purpose ("Send to …",
//!   `send.rs`, `docs/protocol-send.md`). An older build closes the connection at once
//!   (unknown kind); the sender reports that the receiver needs an update.
//! * **Moved** (`M`, nonce 0): one of my devices joined another group as someone's own device
//!   and tells this device to follow (`lp_crypto::moved`, see `merge.rs`). An older build
//!   closes the connection at once (unknown kind) and stays where it is.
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
    Sync {
        nonce: u64,
    },
    /// A sync session in the shared group (`T`); `Sync` is My devices.
    SyncShared {
        nonce: u64,
    },
    Invite,
    /// "Ask to join" (`A`).
    AskJoin,
    /// "Send to …" (`D`).
    Send,
    /// "My devices moved" (`M`).
    Moved,
}

impl Preamble {
    pub(crate) fn encode(self) -> Vec<u8> {
        let (kind, nonce) = match self {
            Preamble::Join => (b'J', 0),
            Preamble::Sync { nonce } => (b'S', nonce),
            Preamble::SyncShared { nonce } => (b'T', nonce),
            Preamble::Invite => (b'I', 0),
            Preamble::AskJoin => (b'A', 0),
            Preamble::Send => (b'D', 0),
            Preamble::Moved => (b'M', 0),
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
            b'A' => Ok(Preamble::AskJoin),
            b'D' => Ok(Preamble::Send),
            b'M' => Ok(Preamble::Moved),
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

    // Case: encode/decode Join, Sync{nonce 0}, Sync{nonce u64::MAX - 7} and Moved; decode a preamble with
    // byte 4 changed to 'X', the 5 bytes "LPv1S", and an HTTP request line.
    // Expected: each encoding is PREAMBLE_LEN bytes and decodes to the same value; the three bad
    // inputs return errors.
    #[test]
    fn preamble_round_trip() {
        for p in [
            Preamble::Join,
            Preamble::Sync { nonce: 0 },
            Preamble::Sync {
                nonce: u64::MAX - 7,
            },
            Preamble::Moved,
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

/// Additional coverage: exact byte layout, every reject path and the frame-tap wrappers.
#[cfg(test)]
mod layout_tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    // Case: encode a join preamble.
    // Expected: exactly "LPv1" 'J' 0 0 0 followed by eight zero bytes (16 bytes).
    #[test]
    fn join_preamble_has_the_documented_bytes() {
        assert_eq!(
            Preamble::Join.encode(),
            vec![b'L', b'P', b'v', b'1', b'J', 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
        );
    }

    // Case: encode a sync preamble with nonce 0x0102030405060708.
    // Expected: "LPv1" 'S' 0 0 0 then the nonce big-endian.
    #[test]
    fn sync_preamble_carries_the_nonce_big_endian() {
        assert_eq!(
            Preamble::Sync {
                nonce: 0x0102_0304_0506_0708
            }
            .encode(),
            vec![b'L', b'P', b'v', b'1', b'S', 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]
        );
    }

    // Case: decode sync preambles with boundary nonces (0, 1, u64::MAX).
    // Expected: the same nonce comes back.
    #[test]
    fn sync_nonce_boundaries_round_trip() {
        for nonce in [0u64, 1, u64::MAX, 1 << 63] {
            let b = Preamble::Sync { nonce }.encode();
            assert_eq!(
                Preamble::decode(&b),
                Ok(Preamble::Sync { nonce }),
                "nonce {nonce}"
            );
        }
    }

    // Case: a join preamble whose nonce bytes are not zero.
    // Expected: still decodes as Join (the nonce is ignored for joins; characterization).
    #[test]
    fn join_preamble_ignores_the_nonce_bytes() {
        let mut b = Preamble::Join.encode();
        b[15] = 9;
        assert_eq!(Preamble::decode(&b), Ok(Preamble::Join));
    }

    // Case: frames of every wrong length (0..=15, 17, 32).
    // Expected: Protocol("bad connection preamble") for each.
    #[test]
    fn wrong_lengths_are_rejected() {
        let good = Preamble::Sync { nonce: 5 }.encode();
        let mut long = good.clone();
        long.push(0);
        let mut cases: Vec<Vec<u8>> = (0..PREAMBLE_LEN).map(|n| good[..n].to_vec()).collect();
        cases.push(long);
        cases.push([good.clone(), good.clone()].concat());
        for c in cases {
            assert_eq!(
                Preamble::decode(&c),
                Err(CoreError::Protocol("bad connection preamble".into())),
                "length {}",
                c.len()
            );
        }
    }

    // Case: 16-byte frames with a wrong magic (each of the four bytes changed, lower case).
    // Expected: Protocol("bad connection preamble").
    #[test]
    fn wrong_magic_is_rejected() {
        for i in 0..4 {
            let mut b = Preamble::Join.encode();
            b[i] ^= 0x20;
            assert_eq!(
                Preamble::decode(&b),
                Err(CoreError::Protocol("bad connection preamble".into())),
                "magic byte {i}"
            );
        }
    }

    // Case: each of the three padding bytes is non-zero.
    // Expected: Protocol("bad connection preamble").
    #[test]
    fn non_zero_padding_is_rejected() {
        for i in 5..8 {
            let mut b = Preamble::Sync { nonce: 1 }.encode();
            b[i] = 1;
            assert_eq!(
                Preamble::decode(&b),
                Err(CoreError::Protocol("bad connection preamble".into())),
                "padding byte {i}"
            );
        }
    }

    // Case: well-formed frame with an unknown kind byte ('j', 's', 0, 'X', 0xff).
    // Expected: Protocol("unknown connection kind").
    #[test]
    fn unknown_kinds_are_rejected() {
        for k in [b'j', b's', 0u8, b'X', 0xff] {
            let mut b = Preamble::Join.encode();
            b[4] = k;
            assert_eq!(
                Preamble::decode(&b),
                Err(CoreError::Protocol("unknown connection kind".into())),
                "kind {k}"
            );
        }
    }

    /// (peer, outgoing, frame) as the tap saw it.
    type Seen = (Option<DeviceId>, bool, Vec<u8>);

    #[derive(Default)]
    struct Log(Mutex<Vec<Seen>>);
    impl FrameTap for Log {
        fn frame(&self, peer: Option<DeviceId>, outgoing: bool, frame: &[u8]) {
            self.0
                .lock()
                .unwrap()
                .push((peer, outgoing, frame.to_vec()));
        }
    }

    #[derive(Default)]
    struct Chan {
        sent: Vec<Vec<u8>>,
        incoming: VecDeque<Result<Option<Vec<u8>>>>,
        fail_send: bool,
    }
    impl FrameSender for Chan {
        async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
            if self.fail_send {
                return Err(CoreError::Closed);
            }
            self.sent.push(frame);
            Ok(())
        }
    }
    impl FrameReceiver for Chan {
        async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
            self.incoming.pop_front().unwrap_or(Ok(None))
        }
    }

    fn block<F: std::future::Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    // Case: send two frames through TapTx with a tap and a known peer.
    // Expected: the tap sees both, in order, as outgoing with that peer; the inner sender gets
    // the same bytes.
    #[test]
    fn tap_tx_shows_frames_then_forwards_them() {
        let log = Arc::new(Log::default());
        let peer = DeviceId([7; 16]);
        let mut tx = TapTx {
            inner: Chan::default(),
            tap: Some(log.clone() as Arc<dyn FrameTap>),
            peer: Some(peer),
        };
        block(async {
            tx.send(vec![1, 2]).await.unwrap();
            tx.send(vec![]).await.unwrap();
        });
        assert_eq!(tx.inner.sent, vec![vec![1, 2], vec![]]);
        assert_eq!(
            *log.0.lock().unwrap(),
            vec![(Some(peer), true, vec![1, 2]), (Some(peer), true, vec![])]
        );
    }

    // Case: TapTx without a tap.
    // Expected: frames are forwarded unchanged.
    #[test]
    fn tap_tx_without_a_tap_only_forwards() {
        let mut tx = TapTx {
            inner: Chan::default(),
            tap: None,
            peer: None,
        };
        block(async { tx.send(vec![9]).await.unwrap() });
        assert_eq!(tx.inner.sent, vec![vec![9]]);
    }

    // Case: the inner sender fails.
    // Expected: the error (Closed) is returned; the tap still saw the frame first.
    #[test]
    fn tap_tx_returns_the_inner_error() {
        let log = Arc::new(Log::default());
        let mut tx = TapTx {
            inner: Chan {
                fail_send: true,
                ..Default::default()
            },
            tap: Some(log.clone() as Arc<dyn FrameTap>),
            peer: None,
        };
        assert_eq!(block(tx.send(vec![3])), Err(CoreError::Closed));
        assert_eq!(*log.0.lock().unwrap(), vec![(None, true, vec![3])]);
    }

    // Case: TapRx receives a frame, then end of stream, then an error.
    // Expected: the frame is shown as incoming (peer None) and returned; end of stream and the
    // error are returned without calling the tap.
    #[test]
    fn tap_rx_shows_only_real_frames() {
        let log = Arc::new(Log::default());
        let mut rx = TapRx {
            inner: Chan {
                incoming: VecDeque::from([Ok(Some(vec![4, 5])), Ok(None), Err(CoreError::Timeout)]),
                ..Default::default()
            },
            tap: Some(log.clone() as Arc<dyn FrameTap>),
            peer: None,
        };
        block(async {
            assert_eq!(rx.recv().await, Ok(Some(vec![4, 5])));
            assert_eq!(rx.recv().await, Ok(None));
            assert_eq!(rx.recv().await, Err(CoreError::Timeout));
        });
        assert_eq!(*log.0.lock().unwrap(), vec![(None, false, vec![4, 5])]);
    }

    // Case: TapRx without a tap.
    // Expected: frames pass through unchanged.
    #[test]
    fn tap_rx_without_a_tap_only_forwards() {
        let mut rx = TapRx {
            inner: Chan {
                incoming: VecDeque::from([Ok(Some(vec![1]))]),
                ..Default::default()
            },
            tap: None,
            peer: Some(DeviceId([1; 16])),
        };
        assert_eq!(block(rx.recv()), Ok(Some(vec![1])));
    }
}
