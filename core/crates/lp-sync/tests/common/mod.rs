#![allow(dead_code)]
//! Shared helpers for the integration tests.

use lp_model::{DeviceId, SyncRecord};
use lp_sync::testkit::{
    link_with, LinkCut, LinkOptions, MemAssets, MemStore, RecordingSink, TestAuthority,
};
use lp_sync::{run_session, CancelToken, SessionConfig, SessionCtx, SessionMode, SessionOutcome};
use std::collections::BTreeMap;
use std::sync::Arc;
use tokio::sync::Notify;

pub struct Node {
    pub dev: DeviceId,
    pub store: Arc<MemStore>,
    pub assets: Arc<MemAssets>,
    pub auth: Arc<TestAuthority>,
    pub sink: Arc<RecordingSink>,
    pub asset_req: Arc<Notify>,
    pub claims: lp_sync::DownloadClaims,
    pub clips: Option<Arc<dyn lp_model::ClipSource>>,
}

impl Node {
    pub fn new(n: u8) -> Node {
        let dev = DeviceId([n; 16]);
        let store = MemStore::new(dev);
        let assets = MemAssets::with_store(store.clone());
        Node {
            dev,
            store,
            assets,
            auth: Arc::new(TestAuthority::new()),
            sink: Arc::new(RecordingSink::new()),
            asset_req: Arc::new(Notify::new()),
            claims: lp_sync::DownloadClaims::new(),
            clips: None,
        }
    }

    pub fn ctx(&self, peer: &Node, config: SessionConfig, cancel: CancelToken) -> SessionCtx {
        SessionCtx {
            store: self.store.clone(),
            assets: self.assets.clone(),
            authority: self.auth.clone(),
            peer: peer.dev,
            events: self.sink.clone(),
            local_changes: self.store.subscribe(),
            asset_requests: self.asset_req.clone(),
            downloads: self.claims.clone(),
            cancel,
            config,
            control: Default::default(),
            clips: self.clips.clone(),
        }
    }

    /// Records that are not purged tombstones.
    pub fn live_records(&self) -> BTreeMap<lp_model::RecordId, SyncRecord> {
        self.store
            .all_records()
            .into_iter()
            .filter(|(_, r)| !matches!(r, SyncRecord::Favorite(f) if f.purged))
            .collect()
    }
}

/// Deterministic, in-memory test configuration.
pub fn test_config(mode: SessionMode) -> SessionConfig {
    SessionConfig {
        mode,
        offload_blocking: false,
        chunk_bytes: 64 * 1024,
        ..SessionConfig::default()
    }
}

/// Run one session between `a` and `b` over a link with options.
pub async fn sync_with(
    a: &Node,
    b: &Node,
    cfg_a: SessionConfig,
    cfg_b: SessionConfig,
    opts: LinkOptions,
) -> (
    lp_model::Result<SessionOutcome>,
    lp_model::Result<SessionOutcome>,
    LinkCut,
) {
    let ((atx, arx), (btx, brx), cut) = link_with(opts);
    let ca = a.ctx(b, cfg_a, CancelToken::new());
    let cb = b.ctx(a, cfg_b, CancelToken::new());
    let (ra, rb) = tokio::join!(run_session(atx, arx, ca), run_session(btx, brx, cb));
    (ra, rb, cut)
}

/// One session in `UntilIdle` mode that must finish cleanly on both sides.
pub async fn sync(a: &Node, b: &Node) -> (SessionOutcome, SessionOutcome) {
    let (ra, rb, _) = sync_with(
        a,
        b,
        test_config(SessionMode::UntilIdle),
        test_config(SessionMode::UntilIdle),
        LinkOptions::default(),
    )
    .await;
    (ra.expect("session a"), rb.expect("session b"))
}

/// Deterministic pseudo-random bytes.
pub fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..len)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

// ---------- raw peer: drive one side of a session by hand ----------

use lp_model::{FrameReceiver, FrameSender};
use lp_sync::protocol::{decode, Decoded, Hello};
use lp_sync::testkit::{LinkRx, LinkTx};
use lp_sync::{Message, SessionControl};
use tokio::task::JoinHandle;

impl Node {
    /// Like [`Node::ctx`] for a peer that is not a [`Node`] (a hand-driven peer).
    pub fn ctx_for(&self, peer: DeviceId, config: SessionConfig, cancel: CancelToken) -> SessionCtx {
        SessionCtx {
            store: self.store.clone(),
            assets: self.assets.clone(),
            authority: self.auth.clone(),
            peer,
            events: self.sink.clone(),
            local_changes: self.store.subscribe(),
            asset_requests: self.asset_req.clone(),
            downloads: self.claims.clone(),
            cancel,
            config,
            control: Default::default(),
            clips: self.clips.clone(),
        }
    }
}

/// The hand-driven end of a link: sends and receives protocol messages one by one.
pub struct RawPeer {
    pub dev: DeviceId,
    pub tx: LinkTx,
    pub rx: LinkRx,
    pub cut: LinkCut,
    /// Envelope version used for sent frames.
    pub version: u32,
}

/// A session of `node` running in the background against a [`RawPeer`].
pub struct Driven {
    pub session: JoinHandle<lp_model::Result<SessionOutcome>>,
    pub peer: RawPeer,
    pub cancel: CancelToken,
    pub control: Arc<SessionControl>,
}

/// Start `node`'s session against a hand-driven peer with device id `[peer; 16]`.
pub fn drive(node: &Node, peer: u8, config: SessionConfig) -> Driven {
    let ((atx, arx), (ptx, prx), cut) = link_with(LinkOptions::default());
    let cancel = CancelToken::new();
    let dev = DeviceId([peer; 16]);
    let ctx = node.ctx_for(dev, config, cancel.clone());
    let control = ctx.control.clone();
    let session = tokio::spawn(run_session(atx, arx, ctx));
    Driven {
        session,
        peer: RawPeer {
            dev,
            tx: ptx,
            rx: prx,
            cut,
            version: 2,
        },
        cancel,
        control,
    }
}

impl RawPeer {
    pub async fn send(&mut self, m: Message) {
        let f = m.encode(self.version).expect("encode");
        self.tx.send(f).await.expect("link open");
    }

    /// Send, ignoring a closed link (the session may already have ended).
    pub async fn send_lossy(&mut self, m: Message) {
        let f = m.encode(self.version).expect("encode");
        let _ = self.tx.send(f).await;
    }

    pub async fn send_frame(&mut self, frame: Vec<u8>) {
        self.tx.send(frame).await.expect("link open");
    }

    /// Next known message with its envelope version; `None` once the link is closed.
    pub async fn recv_versioned(&mut self) -> Option<(u32, Message)> {
        loop {
            let f = self.rx.recv().await.expect("link error")?;
            if let Decoded::Msg { version, msg } = decode(&f).expect("valid frame from session") {
                return Some((version, msg));
            }
        }
    }

    /// Next message; `None` once the session's end of the link is closed.
    pub async fn recv(&mut self) -> Option<Message> {
        self.recv_versioned().await.map(|(_, m)| m)
    }

    /// Read until `pick` returns a value; panics if the link closes first. Returns the value
    /// and the messages skipped on the way.
    pub async fn until<T>(&mut self, mut pick: impl FnMut(&Message) -> Option<T>) -> (T, Vec<Message>) {
        let mut skipped = Vec::new();
        loop {
            let m = self
                .recv()
                .await
                .unwrap_or_else(|| panic!("link closed while waiting; got {skipped:?}"));
            if let Some(v) = pick(&m) {
                return (v, skipped);
            }
            skipped.push(m);
        }
    }

    /// Everything the session sends until it goes quiet: the messages before its next `ping`
    /// (sent after `idle_ping` without sending) or before the link closes.
    pub async fn until_quiet(&mut self) -> Vec<Message> {
        let mut out = Vec::new();
        while let Some(m) = self.recv().await {
            if m == Message::Ping {
                break;
            }
            out.push(m);
        }
        out
    }

    pub fn hello(&self, proto_min: u32, proto_max: u32) -> Message {
        Message::Hello(Hello {
            proto_min,
            proto_max,
            device: self.dev,
            capabilities: vec![],
        })
    }

    /// The four handshake messages of this peer, in order.
    pub fn handshake_messages(&self, need_full: bool) -> [Message; 4] {
        [
            self.hello(1, self.version),
            Message::Members { entries: vec![] },
            Message::GroupConfig { blob: None },
            Message::SyncState { need_full },
        ]
    }

    /// Complete the handshake (empty membership log, no group configuration). Returns the
    /// session's `need_full` flag.
    pub async fn handshake(&mut self, need_full: bool) -> bool {
        for m in self.handshake_messages(need_full) {
            self.send(m).await;
        }
        self.until(|m| match m {
            Message::SyncState { need_full } => Some(*need_full),
            _ => None,
        })
        .await
        .0
    }

    /// Handshake, then play a peer with nothing to send: ack the session's first batch, send
    /// an empty catch-up batch and read the session's ack for it. Returns the session's first
    /// `records` message. The next thing an otherwise idle session sends is `idle`.
    pub async fn handshake_and_catch_up(&mut self) -> Message {
        self.handshake(false).await;
        let (first, _) = self
            .until(|m| matches!(m, Message::Records { .. }).then(|| m.clone()))
            .await;
        if let Message::Records { last_seq, .. } = &first {
            self.send(Message::Ack { seq: *last_seq }).await;
        }
        self.send(Message::Records {
            records: vec![],
            last_seq: 0,
            more: false,
        })
        .await;
        self.until(|m| (*m == Message::Ack { seq: 0 }).then_some(()))
            .await;
        first
    }
}

// ---------- fixtures shared by the session tests ----------

use lp_model::ids::Key32;
use lp_model::{AssetHash, DeviceKind, Hlc, MemberEntry, MemberOp, RecordId, RecordKind};

/// One instance of every message variant (20), in the order of `docs/protocol-sync.md` §3.
pub fn sample_messages(from: DeviceId) -> Vec<Message> {
    let hash = AssetHash([0xaa; 32]);
    vec![
        Message::Hello(Hello {
            proto_min: 1,
            proto_max: 2,
            device: from,
            capabilities: vec![],
        }),
        Message::Members { entries: vec![] },
        Message::GroupConfig { blob: None },
        Message::SyncState { need_full: false },
        Message::Records {
            records: vec![],
            last_seq: 0,
            more: false,
        },
        Message::Ack { seq: 0 },
        Message::IndexRequest,
        Message::Index {
            entries: vec![],
            more: false,
        },
        Message::RecordRequest {
            ids: vec![(RecordKind::Favorite, RecordId([0xbb; 16]))],
        },
        Message::RecordReply {
            records: vec![],
            done: true,
        },
        Message::AssetWant { hash, offset: 0 },
        Message::AssetChunk {
            hash,
            offset: 0,
            data: vec![1, 2, 3],
        },
        Message::AssetAck { hash, offset: 3 },
        Message::AssetDone { hash },
        Message::AssetUnavailable { hash },
        Message::AssetCancel { hash },
        Message::Idle,
        Message::Clips { clips: vec![] },
        Message::Ping,
        Message::Bye,
    ]
}

/// A membership entry with id `[n; 16]`.
pub fn member_entry(n: u8, op: MemberOp, author: DeviceId) -> MemberEntry {
    MemberEntry {
        id: RecordId([n; 16]),
        op,
        author,
        hlc: Hlc::new(n as u64, 0),
        sig: vec![],
    }
}

/// An `Add` entry for `device` (optionally naming its person, which makes the log use teams).
pub fn member_add(n: u8, device: DeviceId, person: Option<DeviceId>) -> MemberEntry {
    member_entry(
        n,
        MemberOp::Add {
            device,
            name: format!("dev{n}"),
            kind: DeviceKind::Mac,
            sign_pub: Key32([n; 32]),
            dh_pub: Key32([n; 32]),
            person,
        },
        device,
    )
}

/// How many recorded events satisfy `pred`.
pub fn count_events(node: &Node, pred: impl Fn(&lp_model::CoreEvent) -> bool) -> usize {
    node.sink.events().iter().filter(|e| pred(e)).count()
}
