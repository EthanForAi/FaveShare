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
