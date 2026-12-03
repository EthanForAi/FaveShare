//! One sync session with an authenticated peer (architecture §6.3, §7.1).
//!
//! [`run_session`] drives the whole conversation over a frame channel:
//!
//! 1. `Hello` both ways, version negotiation (TC41).
//! 2. `Members` both ways: verified entries are appended; if this device was removed the
//!    session ends with [`EndReason::RemovedFromGroup`].
//! 3. `GroupConfig` both ways (newest password epoch wins).
//! 4. If the peer is no longer a member: `Bye` and [`CoreError::NotMember`].
//! 5. `SyncState` both ways. If either side needs a full reconciliation (stale member or
//!    lost cursor, TC43), both send their `Index` and request what they lack.
//! 6. Records stream both ways from the peer cursor, in batches, each acked; the cursor
//!    advances only on ack. Incoming records are merged ([`crate::merge`]) and stored.
//! 7. Files: this device asks for the assets it wants (`AssetWant` with resume offset) and
//!    serves the peer's requests with a sliding window. Records always go before chunks.
//! 8. The session stays open, waking on local changes (sent after `batch_delay`), until
//!    `Bye`, cancellation or channel close. In [`SessionMode::UntilIdle`] it ends by itself
//!    once both sides are idle.
//!
//! Everything needed to resume lives in the stores (cursors, partial files), so a session
//! can be cut at any point and the next one carries on (TC25).

use crate::cancel::CancelToken;
use crate::claims::{Claim, DownloadClaims};
use crate::delivery::is_stale;
use crate::merge::{
    collection_max_hlc, conflicts_of, favorite_max_hlc, merge_collection_for, merge_favorite_for,
    outgoing, purge_favorite, validate_collection, validate_favorite,
};
use crate::protocol::{decode, negotiate, Decoded, Hello, IndexEntry, Message, CAPABILITIES};
use lp_model::bytes::to_cbor;
use lp_model::{
    AssetHash, AssetPresence, AssetStore, ClipOffer, ClipSource, CoreError, CoreEvent, DeviceId,
    EventSink, FrameReceiver, FrameSender, GroupAuthority, MemberEntry, MergeBase, PauseReason,
    PeerCursor, People, RecordId, RecordKind, Result, SyncRecord, SyncStore, CHUNK_BYTES,
    MAX_FRAME_BYTES, MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, TEAM_PROTOCOL_VERSION,
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Notify};
use tokio::time::Instant;

/// How long a session lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionMode {
    /// Stay connected and keep syncing until `Bye`, cancellation or channel close.
    Persistent,
    /// End with `Bye` as soon as both sides are idle (nothing to send, ack, request or
    /// download). For background windows, the CLI and the simulator.
    UntilIdle,
}

/// Tunables. The defaults follow the architecture.
#[derive(Clone, Debug)]
pub struct SessionConfig {
    /// Maximum records per `Records` frame (halved automatically if a frame gets too big).
    pub batch_size: usize,
    /// Delay after a local change before sending, so a burst becomes one batch.
    pub batch_delay: Duration,
    /// Record batches sent but not yet acked.
    pub max_inflight_batches: usize,
    /// File chunks sent but not yet acked (sliding window).
    pub chunk_window: usize,
    /// Bytes per file chunk.
    pub chunk_bytes: usize,
    /// Send a `Ping` after this long without sending anything.
    pub idle_ping: Duration,
    /// End with `CoreError::Timeout` after this long without receiving anything.
    pub idle_timeout: Option<Duration>,
    pub mode: SessionMode,
    /// Protocol range announced in `Hello`.
    pub proto_min: u32,
    pub proto_max: u32,
    /// Run store calls on tokio's blocking pool (`spawn_blocking`). Turn off for in-memory
    /// stores in deterministic tests.
    pub offload_blocking: bool,
    /// Download assets this device wants from the peer.
    pub download_assets: bool,
    /// Serve the peer's asset requests.
    pub serve_assets: bool,
    /// Free-space headroom required before a download, in percent of the file size.
    pub free_space_headroom_pct: u64,
}

impl Default for SessionConfig {
    fn default() -> Self {
        SessionConfig {
            batch_size: 200,
            batch_delay: Duration::from_millis(300),
            max_inflight_batches: 4,
            chunk_window: 8,
            chunk_bytes: CHUNK_BYTES,
            idle_ping: Duration::from_secs(20),
            idle_timeout: Some(Duration::from_secs(75)),
            mode: SessionMode::Persistent,
            proto_min: MIN_PROTOCOL_VERSION,
            proto_max: PROTOCOL_VERSION,
            offload_blocking: true,
            download_assets: true,
            serve_assets: true,
            free_space_headroom_pct: 10,
        }
    }
}

/// Everything a session needs. The peer must already be authenticated by the caller.
#[derive(Clone)]
pub struct SessionCtx {
    pub store: Arc<dyn SyncStore>,
    pub assets: Arc<dyn AssetStore>,
    pub authority: Arc<dyn GroupAuthority>,
    /// The authenticated peer.
    pub peer: DeviceId,
    pub events: Arc<dyn EventSink>,
    /// Notify (`notify_one`) after a local change to the library.
    pub local_changes: Arc<Notify>,
    /// Notify (`notify_one`) when the set of wanted assets changed (e.g. the user opened a file).
    /// Also clears this session's "unavailable / failed / paused" memory.
    pub asset_requests: Arc<Notify>,
    pub cancel: CancelToken,
    /// Downloads in progress on this device. Share one instance between all sessions of a
    /// device so two sessions never download the same file at once.
    pub downloads: DownloadClaims,
    pub config: SessionConfig,
    /// Requests from the owner while the session runs (membership pushes, wind-down).
    pub control: Arc<SessionControl>,
    /// Clipboard sharing with our own devices (`None`: not offered or accepted).
    pub clips: Option<Arc<dyn ClipSource>>,
}

/// Requests to a running session. Share one per session; call `notify_one` on a field.
#[derive(Debug, Default)]
pub struct SessionControl {
    /// The local membership log or group configuration changed (a member was removed or
    /// renamed, the password changed): the session sends `members` and `group_config` again,
    /// and ends with [`CoreError::NotMember`] if the peer is no longer a member.
    pub membership_changed: Notify,
    /// Finish the work in flight and end once both sides are idle, as in
    /// [`SessionMode::UntilIdle`]; no new download starts (phone going to the background).
    pub wind_down: Notify,
    /// The clipboard History changed: offer new clips to the peer if it is one of our devices.
    pub clips_changed: Notify,
}

/// Why a session ended without an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EndReason {
    /// The peer sent `Bye`.
    PeerBye,
    /// The local side cancelled (a `Bye` was sent).
    Cancelled,
    /// [`SessionMode::UntilIdle`] and both sides were idle (a `Bye` was sent).
    Idle,
    /// The channel closed.
    #[default]
    ChannelClosed,
    /// This device was removed from the group (a `RemovedFromGroup` event was emitted).
    RemovedFromGroup,
}

/// What happened in a session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SessionOutcome {
    pub reason: EndReason,
    /// Negotiated protocol version (0 if negotiation did not finish).
    pub version: u32,
    pub records_sent: u64,
    pub records_received: u64,
    /// Incoming records that changed the local store.
    pub records_changed: u64,
    /// A full reconciliation ran in this session.
    pub full_reconcile: bool,
    /// Favorites turned into tombstones because the peer had collected them (TC43).
    pub purged_by_reconcile: u64,
    pub assets_received: Vec<AssetHash>,
    pub assets_sent: Vec<AssetHash>,
    /// Downloads that failed verification twice.
    pub assets_failed: Vec<AssetHash>,
    /// Downloads paused for lack of space, with the bytes needed.
    pub assets_paused: Vec<(AssetHash, u64)>,
    /// Assets the peer did not have.
    pub assets_unavailable: Vec<AssetHash>,
    pub bytes_received: u64,
    pub bytes_sent: u64,
}

/// Run a sync session over a frame channel until it ends. See the module docs.
pub async fn run_session<S: FrameSender, R: FrameReceiver>(
    tx: S,
    rx: R,
    ctx: SessionCtx,
) -> Result<SessionOutcome> {
    let window = ctx.config.chunk_window.max(1);
    let (ctrl_tx, ctrl_rx) = mpsc::unbounded_channel();
    let (bulk_tx, bulk_rx) = mpsc::channel(window + 2);
    let (in_tx, in_rx) = mpsc::channel(256);
    let mut engine = Engine::new(ctx, ctrl_tx, bulk_tx, in_rx);
    let main = async move {
        let r = engine.run().await;
        drop(engine);
        r
    };
    let writer = writer_loop(tx, ctrl_rx, bulk_rx);
    let reader = reader_loop(rx, in_tx);
    tokio::pin!(reader);
    let joined = async { tokio::join!(main, writer) };
    tokio::pin!(joined);
    let mut reader_done = false;
    let (m, w) = tokio::select! {
        biased;
        r = &mut joined => r,
        // The reader ends only once the engine is gone and the peer closed: the writer is
        // finishing.
        _ = &mut reader => {
            reader_done = true;
            joined.await
        }
    };
    if let Err(e) = &w {
        tracing::debug!(error = %e, "sync writer ended with error");
    }
    // This side ended the session (it sent `Bye`; the writer has flushed it and closed its
    // half): keep reading what the peer still sends until it closes too. Closing a socket
    // with unread data resets the connection, and the peer then drops what it had not read
    // yet: the last `Members` (our own leave) and the `Bye` (TCP reset on close, macOS and
    // Linux alike).
    // The same when the peer is no longer a member (`NotMember`, after `Bye`): it must read the
    // log with its removal before the connection goes.
    if !reader_done
        && matches!(
            &m,
            Ok(SessionOutcome {
                reason: EndReason::Cancelled | EndReason::Idle | EndReason::RemovedFromGroup,
                ..
            }) | Err(CoreError::NotMember)
        )
    {
        let _ = tokio::time::timeout(CLOSE_LINGER, &mut reader).await;
    }
    m
}

/// How long a session that ended on this side waits for the peer to close after `Bye`.
pub const CLOSE_LINGER: Duration = Duration::from_secs(2);

/// Sends frames, control frames first. Ends when the engine drops its control sender.
async fn writer_loop<S: FrameSender>(
    mut tx: S,
    mut ctrl: mpsc::UnboundedReceiver<Vec<u8>>,
    mut bulk: mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    loop {
        let frame = tokio::select! {
            biased;
            f = ctrl.recv() => match f {
                Some(f) => f,
                None => return Ok(()),
            },
            Some(f) = bulk.recv() => f,
        };
        tx.send(frame).await?;
    }
}

enum Incoming {
    Msg(Message),
    Closed,
    Err(CoreError),
}

/// Reads and decodes frames. Never completes (parks after the channel ends).
async fn reader_loop<R: FrameReceiver>(mut rx: R, tx: mpsc::Sender<Incoming>) {
    loop {
        let item = match rx.recv().await {
            Ok(Some(f)) => match decode(&f) {
                Ok(Decoded::Msg { msg, .. }) => Incoming::Msg(msg),
                Ok(Decoded::Unknown { type_name, .. }) => {
                    tracing::debug!(%type_name, "ignoring unknown sync message");
                    continue;
                }
                Err(e) => Incoming::Err(e),
            },
            Ok(None) | Err(CoreError::Closed) => Incoming::Closed,
            Err(e) => Incoming::Err(e),
        };
        let terminal = !matches!(item, Incoming::Msg(_));
        if tx.send(item).await.is_err() {
            // The engine is gone (the session ended on this side): read and drop what the
            // peer still sends until it closes, then end (see `CLOSE_LINGER`).
            if !terminal {
                while let Ok(Some(_)) = rx.recv().await {}
            }
            return;
        }
        if terminal {
            break;
        }
    }
    std::future::pending::<()>().await
}

enum Wake {
    Cancel,
    Clips,
    Membership,
    WindDown,
    Local,
    AssetReq,
    ClaimReleased,
    RetryUnavailable,
    Flush,
    Ping,
    Timeout,
    Closed,
    In(Option<Incoming>),
}

#[derive(Clone)]
struct Download {
    hash: AssetHash,
    size: u64,
    have: u64,
    chunks: u64,
    _claim: Arc<Claim>,
}

#[derive(Clone, Debug)]
struct Serve {
    hash: AssetHash,
    size: u64,
    next: u64,
    acked: u64,
    done_sent: bool,
    chunks: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Excl {
    Unavailable,
    Failed,
    Paused,
}

const MAX_RECORDS_PER_FRAME: usize = 50_000;
const MAX_INDEX_ENTRIES: usize = 10_000_000;
const INDEX_ENTRIES_PER_FRAME: usize = 8_192;
const IDS_PER_REQUEST: usize = 4_096;
const FRAME_MARGIN: usize = 4_096;
/// A file the peer said it does not have is asked for again after this long, then after twice
/// as long each time, up to [`UNAVAILABLE_RETRY_MAX`]. Nothing tells us when the peer gets it:
/// a relay (my Mac between a teammate's Mac and my iPhone) says "unavailable" while it is still
/// fetching the file itself and has it a moment later.
const UNAVAILABLE_RETRY_FIRST: Duration = Duration::from_secs(1);
const UNAVAILABLE_RETRY_MAX: Duration = Duration::from_secs(60);

fn fingerprint(r: &SyncRecord) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    let b = to_cbor(r).ok()?;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    Some(h.finish())
}

async fn sleep_until_opt(t: Option<Instant>) {
    match t {
        Some(t) => tokio::time::sleep_until(t).await,
        None => std::future::pending().await,
    }
}

struct Engine {
    ctx: SessionCtx,
    local: DeviceId,
    version: u32,
    /// Who belongs to whom (teams): decides what this peer may receive.
    people: People,
    ctrl: mpsc::UnboundedSender<Vec<u8>>,
    bulk: mpsc::Sender<Vec<u8>>,
    inbox: mpsc::Receiver<Incoming>,
    out: SessionOutcome,
    cursor: PeerCursor,
    // outgoing records
    acked: u64,
    sent_upto: u64,
    seen_updated: bool,
    inflight: usize,
    send_wanted: bool,
    initial_sent: bool,
    flush_at: Option<Instant>,
    /// Fingerprint of the last version of each record the peer sent us (echo suppression).
    peer_known: BTreeMap<RecordId, u64>,
    // incoming records
    peer_caught_up: bool,
    // full reconciliation
    full: bool,
    peer_index: Vec<IndexEntry>,
    index_done: bool,
    outstanding_requests: usize,
    full_cleared: bool,
    // idle detection
    idle_sent: bool,
    peer_idle: bool,
    // downloads
    dl: Option<Download>,
    excluded: BTreeMap<AssetHash, Excl>,
    /// Files the peer said it does not have: when to ask again and the wait before that.
    unavailable: BTreeMap<AssetHash, (Instant, Duration)>,
    retried: BTreeSet<AssetHash>,
    assets_dirty: bool,
    downloads_idle: bool,
    claims_generation: u64,
    // uploads
    serve: Option<Serve>,
    serve_queue: VecDeque<(AssetHash, u64)>,
    // timers
    last_sent: Instant,
    last_recv: Instant,
    /// Current mode (starts as the configured one; wind-down switches to `UntilIdle`).
    mode: SessionMode,
    winding_down: bool,
    // clipboard
    clips_dirty: bool,
    /// Clips sent to this peer, and whether their preview went too.
    clips_sent: BTreeMap<RecordId, bool>,
}

impl Engine {
    fn new(
        ctx: SessionCtx,
        ctrl: mpsc::UnboundedSender<Vec<u8>>,
        bulk: mpsc::Sender<Vec<u8>>,
        inbox: mpsc::Receiver<Incoming>,
    ) -> Self {
        let local = ctx.store.local_device();
        let now = Instant::now();
        let mode = ctx.config.mode;
        Engine {
            version: ctx.config.proto_max,
            people: People::single(),
            ctx,
            local,
            ctrl,
            bulk,
            inbox,
            out: SessionOutcome::default(),
            cursor: PeerCursor::default(),
            acked: 0,
            sent_upto: 0,
            seen_updated: false,
            inflight: 0,
            send_wanted: true,
            initial_sent: false,
            flush_at: None,
            peer_known: BTreeMap::new(),
            peer_caught_up: false,
            full: false,
            peer_index: Vec::new(),
            index_done: false,
            outstanding_requests: 0,
            full_cleared: false,
            idle_sent: false,
            peer_idle: false,
            dl: None,
            excluded: BTreeMap::new(),
            unavailable: BTreeMap::new(),
            retried: BTreeSet::new(),
            assets_dirty: true,
            downloads_idle: false,
            claims_generation: 0,
            serve: None,
            serve_queue: VecDeque::new(),
            last_sent: now,
            last_recv: now,
            mode,
            winding_down: false,
            clips_dirty: true,
            clips_sent: BTreeMap::new(),
        }
    }

    // ---------- plumbing ----------

    fn emit(&self, e: CoreEvent) {
        self.ctx.events.emit(e);
    }

    fn send(&mut self, m: &Message) -> Result<()> {
        let f = m.encode(self.version)?;
        self.ctrl.send(f).map_err(|_| CoreError::Closed)?;
        self.last_sent = Instant::now();
        Ok(())
    }

    fn send_frame(&mut self, f: Vec<u8>) -> Result<()> {
        self.ctrl.send(f).map_err(|_| CoreError::Closed)?;
        self.last_sent = Instant::now();
        Ok(())
    }

    async fn send_bulk(&mut self, m: &Message) -> Result<()> {
        let f = m.encode(self.version)?;
        self.bulk.send(f).await.map_err(|_| CoreError::Closed)?;
        self.last_sent = Instant::now();
        Ok(())
    }

    async fn st<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&dyn SyncStore) -> Result<T> + Send + 'static,
    {
        let s = self.ctx.store.clone();
        if self.ctx.config.offload_blocking {
            tokio::task::spawn_blocking(move || f(s.as_ref()))
                .await
                .map_err(|e| CoreError::Io(format!("blocking task failed: {e}")))?
        } else {
            f(s.as_ref())
        }
    }

    async fn at<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&dyn AssetStore) -> Result<T> + Send + 'static,
    {
        let a = self.ctx.assets.clone();
        if self.ctx.config.offload_blocking {
            tokio::task::spawn_blocking(move || f(a.as_ref()))
                .await
                .map_err(|e| CoreError::Io(format!("blocking task failed: {e}")))?
        } else {
            f(a.as_ref())
        }
    }

    fn schedule_flush(&mut self) {
        if self.flush_at.is_none() {
            self.flush_at = Some(Instant::now() + self.ctx.config.batch_delay);
        }
    }

    // ---------- top level ----------

    async fn run(&mut self) -> Result<SessionOutcome> {
        let r = self.run_inner().await;
        match r {
            Ok(reason) => {
                self.out.reason = reason;
                Ok(self.out.clone())
            }
            Err(CoreError::Closed) => {
                self.out.reason = EndReason::ChannelClosed;
                Ok(self.out.clone())
            }
            Err(e) => Err(e),
        }
    }

    async fn run_inner(&mut self) -> Result<EndReason> {
        if let Some(r) = self.handshake().await? {
            return Ok(r);
        }
        loop {
            if let Some(r) = self.pump().await? {
                return Ok(r);
            }
            let wake = self.wait().await;
            if let Some(r) = self.on_wake(wake).await? {
                return Ok(r);
            }
        }
    }

    async fn wait(&mut self) -> Wake {
        let cancel = self.ctx.cancel.clone();
        let lc = self.ctx.local_changes.clone();
        let ar = self.ctx.asset_requests.clone();
        let claims = self.ctx.downloads.clone();
        let watch_claims =
            self.ctx.config.download_assets && self.peer_caught_up && self.dl.is_none();
        let flush_at = self.flush_at;
        let ping_at = self.last_sent + self.ctx.config.idle_ping;
        let timeout_at = self.ctx.config.idle_timeout.map(|t| self.last_recv + t);
        let retry_at = self.next_unavailable_retry();
        let ctrl = self.ctrl.clone();
        let control = self.ctx.control.clone();
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Wake::Cancel,
            _ = control.membership_changed.notified() => Wake::Membership,
            _ = control.wind_down.notified() => Wake::WindDown,
            _ = control.clips_changed.notified() => Wake::Clips,
            _ = lc.notified() => Wake::Local,
            _ = ar.notified() => Wake::AssetReq,
            _ = claims.released(), if watch_claims => Wake::ClaimReleased,
            _ = sleep_until_opt(flush_at) => Wake::Flush,
            _ = sleep_until_opt(retry_at) => Wake::RetryUnavailable,
            _ = tokio::time::sleep_until(ping_at) => Wake::Ping,
            _ = sleep_until_opt(timeout_at) => Wake::Timeout,
            _ = ctrl.closed() => Wake::Closed,
            m = self.inbox.recv() => Wake::In(m),
        }
    }

    async fn on_wake(&mut self, w: Wake) -> Result<Option<EndReason>> {
        match w {
            Wake::Cancel => {
                let _ = self.send(&Message::Bye);
                Ok(Some(EndReason::Cancelled))
            }
            Wake::Local => {
                self.schedule_flush();
                Ok(None)
            }
            Wake::Clips => {
                self.clips_dirty = true;
                Ok(None)
            }
            Wake::Membership => self.push_membership().await,
            Wake::WindDown => {
                self.mode = SessionMode::UntilIdle;
                self.winding_down = true;
                // Re-announce idleness under the new mode.
                self.idle_sent = false;
                Ok(None)
            }
            Wake::ClaimReleased => {
                self.assets_dirty = true;
                Ok(None)
            }
            Wake::RetryUnavailable => {
                let now = Instant::now();
                for (h, (at, _)) in &self.unavailable {
                    if *at <= now && self.excluded.get(h) == Some(&Excl::Unavailable) {
                        self.excluded.remove(h);
                    }
                }
                self.assets_dirty = true;
                Ok(None)
            }
            Wake::AssetReq => {
                self.excluded.clear();
                self.unavailable.clear();
                self.retried.clear();
                self.assets_dirty = true;
                Ok(None)
            }
            Wake::Flush => {
                self.flush_at = None;
                self.send_wanted = true;
                Ok(None)
            }
            Wake::Ping => {
                self.send(&Message::Ping)?;
                Ok(None)
            }
            Wake::Timeout => Err(CoreError::Timeout),
            Wake::Closed | Wake::In(None) | Wake::In(Some(Incoming::Closed)) => {
                Ok(Some(EndReason::ChannelClosed))
            }
            Wake::In(Some(Incoming::Err(e))) => Err(e),
            Wake::In(Some(Incoming::Msg(m))) => {
                self.last_recv = Instant::now();
                self.handle(m).await
            }
        }
    }

    // ---------- handshake ----------

    /// Next message during the handshake. `Err(reason)` inside `Ok` means the session ends.
    async fn next_handshake_msg(&mut self) -> Result<std::result::Result<Message, EndReason>> {
        loop {
            let cancel = self.ctx.cancel.clone();
            let timeout_at = self.ctx.config.idle_timeout.map(|t| Instant::now() + t);
            let inc = tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    let _ = self.send(&Message::Bye);
                    return Ok(Err(EndReason::Cancelled));
                }
                m = self.inbox.recv() => m,
                _ = sleep_until_opt(timeout_at) => return Err(CoreError::Timeout),
            };
            self.last_recv = Instant::now();
            match inc {
                None | Some(Incoming::Closed) => return Err(CoreError::Closed),
                Some(Incoming::Err(e)) => return Err(e),
                Some(Incoming::Msg(m)) => match m {
                    Message::Ping | Message::Idle => continue,
                    Message::Bye => return Ok(Err(EndReason::PeerBye)),
                    m => return Ok(Ok(m)),
                },
            }
        }
    }

    async fn handshake(&mut self) -> Result<Option<EndReason>> {
        let cfg = self.ctx.config.clone();
        self.send(&Message::Hello(Hello {
            proto_min: cfg.proto_min,
            proto_max: cfg.proto_max,
            device: self.local,
            capabilities: CAPABILITIES.iter().map(|s| s.to_string()).collect(),
        }))?;
        let hello = match self.next_handshake_msg().await? {
            Ok(Message::Hello(h)) => h,
            Ok(other) => {
                return Err(CoreError::Protocol(format!(
                    "expected hello, got {}",
                    other.type_name()
                )))
            }
            Err(r) => return Ok(Some(r)),
        };
        if hello.device != self.ctx.peer {
            return Err(CoreError::Protocol(
                "hello from a different device than authenticated".into(),
            ));
        }
        let Some(v) = negotiate(
            cfg.proto_min,
            cfg.proto_max,
            hello.proto_min,
            hello.proto_max,
        ) else {
            // TC41: pause sync with a clear state; the apps show "Update FaveShare on <device>".
            self.emit(CoreEvent::VersionMismatch {
                peer: self.ctx.peer,
                peer_max: hello.proto_max,
            });
            let _ = self.send(&Message::Bye);
            return Err(CoreError::VersionMismatch {
                peer_min: hello.proto_min,
                peer_max: hello.proto_max,
                ours_min: cfg.proto_min,
                ours_max: cfg.proto_max,
            });
        };
        self.version = v;
        self.out.version = v;

        // Membership first.
        let log = self.st(|s| s.membership_log()).await?;
        self.check_team_version(&log, hello.proto_max)?;
        self.send(&Message::Members {
            entries: log.clone(),
        })?;
        let incoming = match self.next_handshake_msg().await? {
            Ok(Message::Members { entries }) => entries,
            Ok(other) => {
                return Err(CoreError::Protocol(format!(
                    "expected members, got {}",
                    other.type_name()
                )))
            }
            Err(r) => return Ok(Some(r)),
        };
        if let Some(r) = self.process_members(log, incoming).await? {
            return Ok(Some(r));
        }
        self.refresh_people().await?;

        // Group configuration.
        let blob = self.ctx.authority.group_config();
        self.send(&Message::GroupConfig { blob })?;
        match self.next_handshake_msg().await? {
            Ok(Message::GroupConfig { blob }) => self.apply_group_config(blob)?,
            Ok(other) => {
                return Err(CoreError::Protocol(format!(
                    "expected group_config, got {}",
                    other.type_name()
                )))
            }
            Err(r) => return Ok(Some(r)),
        }

        // Cursor and full reconciliation decision.
        let peer = self.ctx.peer;
        let mut cursor = self.st(move |s| s.peer_cursor(&peer)).await?;
        let now = self.ctx.store.now_hlc();
        if is_stale(&cursor, now) && !cursor.needs_full_reconcile {
            cursor.needs_full_reconcile = true;
            let c = cursor.clone();
            self.st(move |s| s.set_peer_cursor(&peer, &c)).await?;
        }
        self.send(&Message::SyncState {
            need_full: cursor.needs_full_reconcile,
        })?;
        let peer_full = match self.next_handshake_msg().await? {
            Ok(Message::SyncState { need_full }) => need_full,
            Ok(other) => {
                return Err(CoreError::Protocol(format!(
                    "expected sync_state, got {}",
                    other.type_name()
                )))
            }
            Err(r) => return Ok(Some(r)),
        };
        // The person's shared group (only between one person's own devices; older peers skip it).
        if let Some(blob) = self.ctx.authority.shared_state(&self.ctx.peer) {
            self.send(&Message::SharedState { blob: Some(blob) })?;
        }
        self.acked = cursor.sent_acked_seq;
        self.sent_upto = cursor.sent_acked_seq;
        self.full = cursor.needs_full_reconcile || peer_full;
        self.cursor = cursor;
        if self.full {
            self.out.full_reconcile = true;
            self.send_index().await?;
        }
        Ok(None)
    }

    /// Merge the peer's membership log. Ends the session if this device was removed, fails
    /// with `NotMember` if the peer was.
    async fn process_members(
        &mut self,
        log: Vec<MemberEntry>,
        incoming: Vec<MemberEntry>,
    ) -> Result<Option<EndReason>> {
        let accepted = self.ctx.authority.accept_members(&log, &incoming);
        let log = if accepted.is_empty() {
            log
        } else {
            let acc = accepted.clone();
            self.st(move |s| s.append_members(&acc)).await?;
            self.emit(CoreEvent::MembersChanged);
            self.st(|s| s.membership_log()).await?
        };
        if !self.ctx.authority.is_member(&log, &self.local) {
            if !left_on_purpose(&log, &self.local) {
                self.emit(CoreEvent::RemovedFromGroup);
            }
            let _ = self.send(&Message::Bye);
            return Ok(Some(EndReason::RemovedFromGroup));
        }
        if !self.ctx.authority.is_member(&log, &self.ctx.peer) {
            let _ = self.send(&Message::Bye);
            return Err(CoreError::NotMember);
        }
        Ok(None)
    }

    /// A device built before teams cannot verify team membership entries and would hand
    /// private records to anyone: once the log uses teams, sessions below
    /// [`TEAM_PROTOCOL_VERSION`] are refused like any version mismatch (TC41).
    fn check_team_version(&mut self, log: &[MemberEntry], peer_max: u32) -> Result<()> {
        if self.version >= TEAM_PROTOCOL_VERSION || !lp_model::log_uses_teams(log) {
            return Ok(());
        }
        self.emit(CoreEvent::VersionMismatch {
            peer: self.ctx.peer,
            peer_max,
        });
        let _ = self.send(&Message::Bye);
        let cfg = &self.ctx.config;
        Err(CoreError::VersionMismatch {
            peer_min: MIN_PROTOCOL_VERSION.min(peer_max),
            peer_max,
            ours_min: TEAM_PROTOCOL_VERSION,
            ours_max: cfg.proto_max,
        })
    }

    /// Re-derive who belongs to whom after the membership log may have changed.
    async fn refresh_people(&mut self) -> Result<()> {
        let log = self.st(|s| s.membership_log()).await?;
        let peer_max = self.version;
        self.check_team_version(&log, peer_max)?;
        let people = self.ctx.authority.people(&log).seen_from(self.local);
        if people != self.people {
            self.people = people;
            self.send_wanted = true;
        }
        Ok(())
    }

    /// Send the local membership log and group configuration again (after a local change).
    /// Ends the session if the peer is no longer a member.
    async fn push_membership(&mut self) -> Result<Option<EndReason>> {
        self.refresh_people().await?;
        let log = self.st(|s| s.membership_log()).await?;
        self.send(&Message::Members {
            entries: log.clone(),
        })?;
        let blob = self.ctx.authority.group_config();
        self.send(&Message::GroupConfig { blob })?;
        if let Some(blob) = self.ctx.authority.shared_state(&self.ctx.peer) {
            self.send(&Message::SharedState { blob: Some(blob) })?;
        }
        if !self.ctx.authority.is_member(&log, &self.local) {
            // Our own leave (we signed our Remove) or a removal that reached us through another
            // session: never keep syncing then. Only a removal by others is reported.
            if !left_on_purpose(&log, &self.local) {
                self.emit(CoreEvent::RemovedFromGroup);
            }
            let _ = self.send(&Message::Bye);
            return Ok(Some(EndReason::RemovedFromGroup));
        }
        if !self.ctx.authority.is_member(&log, &self.ctx.peer) {
            let _ = self.send(&Message::Bye);
            return Err(CoreError::NotMember);
        }
        Ok(None)
    }

    fn apply_group_config(&mut self, blob: Option<Vec<u8>>) -> Result<()> {
        if let Some(b) = blob {
            if self.ctx.authority.apply_group_config(&b)? {
                self.emit(CoreEvent::MembersChanged);
            }
        }
        Ok(())
    }

    // ---------- message handling ----------

    fn peer_activity(&mut self) {
        // The peer sent something that may make us busy: it cleared its view of our idleness,
        // so announce idle again once we are.
        self.peer_idle = false;
        self.idle_sent = false;
    }

    async fn handle(&mut self, m: Message) -> Result<Option<EndReason>> {
        match m {
            Message::Hello(_) | Message::SyncState { .. } => {
                return Err(CoreError::Protocol(format!(
                    "unexpected {} after handshake",
                    m.type_name()
                )))
            }
            Message::Members { entries } => {
                let log = self.st(|s| s.membership_log()).await?;
                if let Some(r) = self.process_members(log, entries).await? {
                    return Ok(Some(r));
                }
                self.refresh_people().await?;
            }
            Message::GroupConfig { blob } => self.apply_group_config(blob)?,
            Message::SharedState { blob } => {
                if let Some(b) = blob {
                    let peer = self.ctx.peer;
                    if self.ctx.authority.apply_shared_state(&b, &peer)? {
                        self.emit(CoreEvent::MembersChanged);
                    }
                }
            }
            Message::Records {
                records,
                last_seq,
                more,
            } => {
                self.peer_activity();
                self.on_records(records, last_seq, more).await?;
            }
            Message::Ack { seq } => self.on_ack(seq).await?,
            Message::IndexRequest => {
                self.peer_activity();
                self.send_index().await?;
            }
            Message::Index { entries, more } => {
                self.peer_activity();
                if self.peer_index.len() + entries.len() > MAX_INDEX_ENTRIES {
                    return Err(CoreError::Protocol("index too large".into()));
                }
                self.peer_index.extend(entries);
                if !more {
                    let idx = std::mem::take(&mut self.peer_index);
                    self.process_index(idx).await?;
                }
            }
            Message::RecordRequest { ids } => {
                self.peer_activity();
                self.on_record_request(ids).await?;
            }
            Message::RecordReply { records, done } => {
                if records.len() > MAX_RECORDS_PER_FRAME {
                    return Err(CoreError::Protocol("too many records in one frame".into()));
                }
                let mut changed = false;
                for r in records {
                    changed |= self.apply_remote(r).await?;
                }
                if changed {
                    self.after_incoming_change();
                }
                if done {
                    self.outstanding_requests = self.outstanding_requests.saturating_sub(1);
                }
            }
            Message::AssetWant { hash, offset } => {
                self.peer_activity();
                self.on_asset_want(hash, offset)?;
            }
            Message::AssetChunk { hash, offset, data } => self.on_chunk(hash, offset, data).await?,
            Message::AssetAck { hash, offset } => self.on_asset_ack(hash, offset),
            Message::AssetDone { hash } => self.on_asset_done(hash).await?,
            Message::AssetUnavailable { hash } => {
                if self.dl.as_ref().is_some_and(|d| d.hash == hash) {
                    self.dl = None;
                    self.excluded.insert(hash, Excl::Unavailable);
                    let wait = self
                        .unavailable
                        .get(&hash)
                        .map_or(UNAVAILABLE_RETRY_FIRST, |(_, w)| (*w * 2).min(UNAVAILABLE_RETRY_MAX));
                    self.unavailable.insert(hash, (Instant::now() + wait, wait));
                    self.out.assets_unavailable.push(hash);
                    self.assets_dirty = true;
                }
            }
            Message::AssetCancel { hash } => {
                if self.serve.as_ref().is_some_and(|s| s.hash == hash) {
                    self.serve = None;
                }
                self.serve_queue.retain(|(h, _)| *h != hash);
            }
            Message::Clips { clips } => self.on_clips(clips).await?,
            Message::Idle => self.peer_idle = true,
            Message::Ping => {}
            Message::Bye => return Ok(Some(EndReason::PeerBye)),
        }
        Ok(None)
    }

    // ---------- records ----------

    fn after_incoming_change(&mut self) {
        // Our change log grew: relay (and let echo suppression drop what the peer has).
        self.schedule_flush();
        // New records may reference new files, and the peer may now have files it lacked.
        self.excluded.retain(|_, e| *e != Excl::Unavailable);
        self.assets_dirty = true;
    }

    async fn on_records(
        &mut self,
        records: Vec<SyncRecord>,
        last_seq: u64,
        more: bool,
    ) -> Result<()> {
        if records.len() > MAX_RECORDS_PER_FRAME {
            return Err(CoreError::Protocol("too many records in one frame".into()));
        }
        let n = records.len() as u64;
        let mut changed = false;
        for r in records {
            changed |= self.apply_remote(r).await?;
        }
        self.out.records_received += n;
        self.send(&Message::Ack { seq: last_seq })?;
        if !more && !self.peer_caught_up {
            self.peer_caught_up = true;
            self.assets_dirty = true;
        }
        if changed {
            self.after_incoming_change();
        }
        Ok(())
    }

    /// Merge one incoming record into the store. Returns whether the store changed.
    async fn apply_remote(&mut self, rec: SyncRecord) -> Result<bool> {
        let fp = fingerprint(&rec);
        let id = rec.id();
        let (changed, arrived) = match rec {
            SyncRecord::Favorite(remote) => {
                if !validate_favorite(&remote) {
                    return Err(CoreError::Protocol("invalid favorite record".into()));
                }
                let people = self.people.clone();
                self.st(move |s| {
                    s.observe_hlc(favorite_max_hlc(&remote));
                    let local_dev = s.local_device();
                    let mut arrived = None;
                    let changed = s.merge_put(
                        RecordKind::Favorite,
                        &remote.id,
                        &mut |base: &MergeBase<'_>| {
                            let local = match base.local {
                                Some(SyncRecord::Favorite(f)) => Some(f),
                                Some(_) => {
                                    return Err(CoreError::Protocol("record kind mismatch".into()))
                                }
                                None => None,
                            };
                            if local.is_none() && base.collected {
                                // We collected this favorite's tombstone; the peer was away and still
                                // holds it (TC16/TC43). Never resurrect it: keep a purged tombstone,
                                // which also purges it on the peer when relayed.
                                if remote.purged {
                                    return Ok(None);
                                }
                                let mut t = remote.clone();
                                purge_favorite(&mut t);
                                return Ok(Some((SyncRecord::Favorite(t), Vec::new())));
                            }
                            let lc = local.map(conflicts_of).unwrap_or_default();
                            let res = merge_favorite_for(local, &remote, &lc, &people, &local_dev);
                            arrived = (local.is_none()
                                && res.record.is_live()
                                && remote.origin_device != local_dev)
                                .then(|| {
                                    (res.record.title.value.clone(), res.record.origin_device)
                                });
                            if !res.changed {
                                return Ok(None);
                            }
                            Ok(Some((SyncRecord::Favorite(res.record), res.conflicts)))
                        },
                    )?;
                    Ok((changed, if changed { arrived } else { None }))
                })
                .await?
            }
            SyncRecord::Collection(remote) => {
                if !validate_collection(&remote) {
                    return Err(CoreError::Protocol("invalid collection record".into()));
                }
                let people = self.people.clone();
                self.st(move |s| {
                    s.observe_hlc(collection_max_hlc(&remote));
                    let local_dev = s.local_device();
                    let changed = s.merge_put(
                        RecordKind::Collection,
                        &remote.id,
                        &mut |base: &MergeBase<'_>| {
                            let local = match base.local {
                                Some(SyncRecord::Collection(c)) => Some(c),
                                Some(_) => {
                                    return Err(CoreError::Protocol("record kind mismatch".into()))
                                }
                                None => None,
                            };
                            let merged = merge_collection_for(local, &remote, &people, &local_dev);
                            if local == Some(&merged) {
                                return Ok(None);
                            }
                            Ok(Some((SyncRecord::Collection(merged), Vec::new())))
                        },
                    )?;
                    Ok((changed, None))
                })
                .await?
            }
        };
        if let Some(fp) = fp {
            self.peer_known.insert(id, fp);
        }
        if changed {
            self.out.records_changed += 1;
        }
        if let Some((title, from)) = arrived {
            self.emit(CoreEvent::ItemArrived { id, title, from });
        }
        Ok(changed)
    }

    fn is_echo(&self, r: &SyncRecord) -> bool {
        match (self.peer_known.get(&r.id()), fingerprint(r)) {
            (Some(a), Some(b)) => *a == b,
            _ => false,
        }
    }

    async fn on_ack(&mut self, seq: u64) -> Result<()> {
        let seq = seq.min(self.sent_upto);
        self.inflight = self.inflight.saturating_sub(1);
        self.send_wanted = true;
        if seq > self.acked || !self.seen_updated {
            self.seen_updated = true;
            self.acked = self.acked.max(seq);
            self.cursor.sent_acked_seq = self.acked;
            self.cursor.last_seen = self.ctx.store.now_hlc();
            let peer = self.ctx.peer;
            let c = self.cursor.clone();
            self.st(move |s| s.set_peer_cursor(&peer, &c)).await?;
            self.emit(CoreEvent::DeliveryChanged { peer });
        }
        Ok(())
    }

    async fn pump_records(&mut self) -> Result<()> {
        let max_inflight = self.ctx.config.max_inflight_batches.max(1);
        let batch_size = self.ctx.config.batch_size.max(1);
        while self.send_wanted && self.inflight < max_inflight {
            let mut limit = batch_size;
            loop {
                let after = self.sent_upto;
                let batch = self.st(move |s| s.changes_since(after, limit)).await?;
                if self.initial_sent && batch.records.is_empty() && batch.last_seq <= self.sent_upto
                {
                    self.send_wanted = false;
                    return Ok(());
                }
                let fetched = batch.records.len();
                let peer = self.ctx.peer;
                let records: Vec<SyncRecord> = batch
                    .records
                    .iter()
                    .filter_map(|r| outgoing(r, &self.people, &peer))
                    .filter(|r| !self.is_echo(r))
                    .collect();
                let last_seq = batch.last_seq.max(self.sent_upto);
                let n = records.len() as u64;
                let msg = Message::Records {
                    records,
                    last_seq,
                    more: batch.more,
                };
                let frame = msg.encode(self.version)?;
                if frame.len() > MAX_FRAME_BYTES - FRAME_MARGIN {
                    if fetched > 1 {
                        limit = (fetched / 2).max(1);
                        continue;
                    }
                    return Err(CoreError::Invalid(
                        "a record is larger than the maximum frame size".into(),
                    ));
                }
                self.send_frame(frame)?;
                self.out.records_sent += n;
                self.sent_upto = last_seq;
                self.inflight += 1;
                self.initial_sent = true;
                self.peer_idle = false;
                if !batch.more {
                    self.send_wanted = false;
                }
                break;
            }
        }
        Ok(())
    }

    // ---------- full reconciliation ----------

    /// The index entries this peer may know about (see [`outgoing`]).
    async fn visible_index(&self) -> Result<Vec<IndexEntry>> {
        let idx = self.st(|s| s.record_index()).await?;
        if self.people.is_single() {
            return Ok(idx);
        }
        let (people, peer) = (self.people.clone(), self.ctx.peer);
        self.st(move |s| {
            let mut out = Vec::with_capacity(idx.len());
            for (k, id, _) in idx {
                if let Some(r) = s.get(k, &id)? {
                    if let Some(o) = outgoing(&r, &people, &peer) {
                        out.push((k, id, o.vv().clone()));
                    }
                }
            }
            Ok(out)
        })
        .await
    }

    async fn send_index(&mut self) -> Result<()> {
        let idx = self.visible_index().await?;
        if idx.is_empty() {
            return self.send(&Message::Index {
                entries: Vec::new(),
                more: false,
            });
        }
        let total = idx.len();
        let mut sent = 0;
        for chunk in idx.chunks(INDEX_ENTRIES_PER_FRAME) {
            sent += chunk.len();
            self.send(&Message::Index {
                entries: chunk.to_vec(),
                more: sent < total,
            })?;
        }
        Ok(())
    }

    /// Compare the peer's index with ours: request what we lack or hold older, and turn into
    /// tombstones the favorites the peer acknowledged earlier but no longer holds (it
    /// collected their tombstones while we were away, TC43).
    async fn process_index(&mut self, entries: Vec<IndexEntry>) -> Result<()> {
        let local = self.st(|s| s.record_index()).await?;
        let local_map: BTreeMap<RecordId, (RecordKind, lp_model::VersionVector)> =
            local.into_iter().map(|(k, id, vv)| (id, (k, vv))).collect();
        let mut peer_ids = BTreeSet::new();
        let mut want: Vec<(RecordKind, RecordId)> = Vec::new();
        for (k, id, vv) in entries {
            peer_ids.insert(id);
            match local_map.get(&id) {
                None => want.push((k, id)),
                Some((_, lvv)) if !lvv.dominates(&vv) => want.push((k, id)),
                _ => {}
            }
        }
        if self.full {
            let missing: Vec<RecordId> = local_map
                .iter()
                .filter(|(id, (k, _))| *k == RecordKind::Favorite && !peer_ids.contains(id))
                .map(|(id, _)| *id)
                .collect();
            if !missing.is_empty() {
                let acked = self.acked;
                let (people, peer) = (self.people.clone(), self.ctx.peer);
                let purged = self
                    .st(move |s| {
                        // Records the peer has not acknowledged yet are new to it, not collected.
                        let mut unacked = BTreeSet::new();
                        let mut after = acked;
                        loop {
                            let b = s.changes_since(after, 1000)?;
                            unacked.extend(b.records.iter().map(|r| r.id()));
                            if !b.more || b.last_seq <= after {
                                break;
                            }
                            after = b.last_seq;
                        }
                        let mut n = 0u64;
                        for id in missing {
                            if unacked.contains(&id) {
                                continue;
                            }
                            // Only records the peer may see in full are in its index; a
                            // private or withdrawn one missing there was never collected.
                            match s.get(RecordKind::Favorite, &id)? {
                                Some(r) if !r.is_hidden() && people.may_see(&r, &peer) => {}
                                _ => continue,
                            }
                            let purged = s.merge_put(
                                RecordKind::Favorite,
                                &id,
                                &mut |base: &MergeBase<'_>| match base.local {
                                    Some(SyncRecord::Favorite(f)) if !f.purged => {
                                        let mut f = f.clone();
                                        purge_favorite(&mut f);
                                        Ok(Some((SyncRecord::Favorite(f), Vec::new())))
                                    }
                                    _ => Ok(None),
                                },
                            )?;
                            if purged {
                                n += 1;
                            }
                        }
                        Ok(n)
                    })
                    .await?;
                if purged > 0 {
                    self.out.purged_by_reconcile += purged;
                    self.schedule_flush();
                }
            }
        }
        for chunk in want.chunks(IDS_PER_REQUEST) {
            self.send(&Message::RecordRequest {
                ids: chunk.to_vec(),
            })?;
            self.outstanding_requests += 1;
            self.peer_idle = false;
        }
        self.index_done = true;
        Ok(())
    }

    async fn on_record_request(&mut self, ids: Vec<(RecordKind, RecordId)>) -> Result<()> {
        if ids.len() > IDS_PER_REQUEST * 4 {
            return Err(CoreError::Protocol("record request too large".into()));
        }
        let (people, peer) = (self.people.clone(), self.ctx.peer);
        let records = self
            .st(move |s| {
                let mut out = Vec::new();
                for (k, id) in ids {
                    if let Some(r) = s.get(k, &id)? {
                        out.extend(outgoing(&r, &people, &peer));
                    }
                }
                Ok(out)
            })
            .await?;
        self.out.records_sent += records.len() as u64;
        // Split into frames that fit.
        let mut rest = records;
        loop {
            let mut take = rest.len().min(self.ctx.config.batch_size.max(1));
            loop {
                let chunk: Vec<SyncRecord> = rest[..take].to_vec();
                let done = take == rest.len();
                let frame = Message::RecordReply {
                    records: chunk,
                    done,
                }
                .encode(self.version)?;
                if frame.len() > MAX_FRAME_BYTES - FRAME_MARGIN {
                    if take > 1 {
                        take /= 2;
                        continue;
                    }
                    return Err(CoreError::Invalid(
                        "a record is larger than the maximum frame size".into(),
                    ));
                }
                self.send_frame(frame)?;
                break;
            }
            rest.drain(..take);
            if rest.is_empty() {
                break;
            }
        }
        Ok(())
    }

    // ---------- downloads ----------

    fn stop_download(&mut self, hash: AssetHash, why: Excl) {
        self.dl = None;
        self.excluded.insert(hash, why);
        self.assets_dirty = true;
    }

    /// When a file the peer did not have is due to be asked for again (`None`: none is).
    fn next_unavailable_retry(&self) -> Option<Instant> {
        if !self.ctx.config.download_assets {
            return None;
        }
        self.unavailable
            .iter()
            .filter(|(h, _)| self.excluded.get(*h) == Some(&Excl::Unavailable))
            .map(|(_, (at, _))| *at)
            .min()
    }

    async fn pump_downloads(&mut self) -> Result<()> {
        if !self.ctx.config.download_assets {
            self.downloads_idle = true;
            return Ok(());
        }
        if !self.peer_caught_up || self.dl.is_some() {
            return Ok(());
        }
        if self.winding_down {
            self.downloads_idle = true;
            return Ok(());
        }
        let generation = self.ctx.downloads.generation();
        if generation != self.claims_generation {
            self.claims_generation = generation;
            self.assets_dirty = true;
        }
        if !self.assets_dirty && self.downloads_idle {
            return Ok(());
        }
        self.assets_dirty = false;
        let wanted = self.at(|a| a.wanted()).await?;
        let headroom_pct = self.ctx.config.free_space_headroom_pct;
        for w in wanted {
            if self.excluded.contains_key(&w.hash) {
                continue;
            }
            let h = w.hash;
            // Claim first, so presence cannot change under us; skip files another session
            // of this device is downloading.
            let Some(claim) = self.ctx.downloads.try_claim(h) else {
                continue;
            };
            let have = match self.at(move |a| a.presence(&h)).await? {
                AssetPresence::Full { .. } => continue,
                AssetPresence::Partial { have } if have <= w.size => have,
                AssetPresence::Partial { .. } => {
                    // Inconsistent partial: start over.
                    self.at(move |a| a.discard_partial(&h)).await?;
                    0
                }
                AssetPresence::Missing => 0,
            };
            // TC24: need the rest of the file plus headroom, or pause.
            let headroom = (w.size as u128 * headroom_pct as u128 / 100) as u64;
            let needed = (w.size - have).saturating_add(headroom);
            let free = self.at(|a| a.free_space()).await?;
            if free < needed {
                self.excluded.insert(h, Excl::Paused);
                self.out.assets_paused.push((h, needed));
                self.emit(CoreEvent::TransferPaused {
                    hash: h,
                    reason: PauseReason::NoSpace { needed },
                });
                continue;
            }
            self.send(&Message::AssetWant {
                hash: h,
                offset: have,
            })?;
            self.peer_idle = false;
            self.dl = Some(Download {
                hash: h,
                size: w.size,
                have,
                chunks: 0,
                _claim: Arc::new(claim),
            });
            self.downloads_idle = false;
            self.emit(CoreEvent::TransferProgress {
                hash: h,
                done: have,
                total: w.size,
                incoming: true,
            });
            return Ok(());
        }
        self.downloads_idle = true;
        Ok(())
    }

    async fn on_chunk(&mut self, hash: AssetHash, offset: u64, data: Vec<u8>) -> Result<()> {
        let Some(dl) = self.dl.clone() else {
            return Ok(());
        };
        if dl.hash != hash || offset != dl.have {
            return Ok(()); // stale chunk from a cancelled or restarted transfer
        }
        let len = data.len() as u64;
        if len == 0 || dl.have + len > dl.size {
            // The peer sends more than the record says: drop the download.
            let _ = self.send(&Message::AssetCancel { hash });
            self.at(move |a| a.discard_partial(&hash)).await?;
            self.stop_download(hash, Excl::Failed);
            self.out.assets_failed.push(hash);
            self.emit(CoreEvent::TransferFinished {
                hash,
                ok: false,
                incoming: true,
            });
            return Ok(());
        }
        let r = self.at(move |a| a.write_chunk(&hash, offset, &data)).await;
        match r {
            Ok(()) => {
                let have = dl.have + len;
                let chunks = dl.chunks + 1;
                self.dl = Some(Download {
                    have,
                    chunks,
                    ..dl.clone()
                });
                self.out.bytes_received += len;
                self.send(&Message::AssetAck { hash, offset: have })?;
                if have == dl.size || chunks % self.ctx.config.chunk_window.max(1) as u64 == 0 {
                    self.emit(CoreEvent::TransferProgress {
                        hash,
                        done: have,
                        total: dl.size,
                        incoming: true,
                    });
                }
            }
            Err(CoreError::NoSpace { needed }) => {
                // TC24: pause; the partial file stays for a later resume; nothing is shown as complete.
                let _ = self.send(&Message::AssetCancel { hash });
                self.stop_download(hash, Excl::Paused);
                self.out.assets_paused.push((hash, needed));
                self.emit(CoreEvent::TransferPaused {
                    hash,
                    reason: PauseReason::NoSpace { needed },
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, "asset write failed");
                let _ = self.send(&Message::AssetCancel { hash });
                self.stop_download(hash, Excl::Failed);
                self.out.assets_failed.push(hash);
                self.emit(CoreEvent::TransferFinished {
                    hash,
                    ok: false,
                    incoming: true,
                });
            }
        }
        Ok(())
    }

    async fn on_asset_done(&mut self, hash: AssetHash) -> Result<()> {
        let Some(dl) = self.dl.clone() else {
            return Ok(());
        };
        if dl.hash != hash {
            return Ok(());
        }
        self.dl = None;
        self.assets_dirty = true;
        let size = dl.size;
        let r = self.at(move |a| a.finish(&hash, size)).await;
        match r {
            Ok(true) => {
                self.unavailable.remove(&hash);
                self.out.assets_received.push(hash);
                self.emit(CoreEvent::TransferFinished {
                    hash,
                    ok: true,
                    incoming: true,
                });
            }
            Ok(false) if self.retried.insert(hash) => {
                // TC12: verification failed, the partial file is gone; retry once from zero.
                tracing::info!("asset failed verification; retrying once");
                self.emit(CoreEvent::TransferProgress {
                    hash,
                    done: 0,
                    total: size,
                    incoming: true,
                });
            }
            Ok(false) => {
                self.excluded.insert(hash, Excl::Failed);
                self.out.assets_failed.push(hash);
                self.emit(CoreEvent::TransferFinished {
                    hash,
                    ok: false,
                    incoming: true,
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, "asset finish failed");
                let _ = self.at(move |a| a.discard_partial(&hash)).await;
                self.excluded.insert(hash, Excl::Failed);
                self.out.assets_failed.push(hash);
                self.emit(CoreEvent::TransferFinished {
                    hash,
                    ok: false,
                    incoming: true,
                });
            }
        }
        Ok(())
    }

    // ---------- uploads ----------

    fn on_asset_want(&mut self, hash: AssetHash, offset: u64) -> Result<()> {
        if !self.ctx.config.serve_assets {
            return self.send(&Message::AssetUnavailable { hash });
        }
        if let Some(s) = self.serve.as_mut() {
            if s.hash == hash {
                // The receiver restarted (e.g. after a failed verification).
                s.next = offset.min(s.size);
                s.acked = s.next;
                s.done_sent = false;
                return Ok(());
            }
        }
        if let Some(q) = self.serve_queue.iter_mut().find(|(h, _)| *h == hash) {
            q.1 = offset;
        } else {
            if self.serve_queue.len() > 100_000 {
                return Err(CoreError::Protocol("too many asset requests".into()));
            }
            self.serve_queue.push_back((hash, offset));
        }
        Ok(())
    }

    fn on_asset_ack(&mut self, hash: AssetHash, offset: u64) {
        let window = self.ctx.config.chunk_window.max(1) as u64;
        let Some(s) = self.serve.as_mut() else { return };
        if s.hash != hash {
            return;
        }
        if offset > s.acked {
            s.acked = offset.min(s.next);
            s.chunks += 1;
        }
        let (done, size, acked, chunks) =
            (s.done_sent && s.acked >= s.size, s.size, s.acked, s.chunks);
        if done {
            self.serve = None;
            self.out.assets_sent.push(hash);
            self.emit(CoreEvent::TransferFinished {
                hash,
                ok: true,
                incoming: false,
            });
        } else if chunks % window == 0 {
            self.emit(CoreEvent::TransferProgress {
                hash,
                done: acked,
                total: size,
                incoming: false,
            });
        }
    }

    async fn pump_serving(&mut self) -> Result<()> {
        let chunk = self
            .ctx
            .config
            .chunk_bytes
            .clamp(1, MAX_FRAME_BYTES - FRAME_MARGIN) as u64;
        let window = self.ctx.config.chunk_window.max(1) as u64;
        loop {
            if self.serve.is_none() {
                let Some((hash, offset)) = self.serve_queue.pop_front() else {
                    return Ok(());
                };
                if !self.may_serve(hash).await? {
                    self.send(&Message::AssetUnavailable { hash })?;
                    continue;
                }
                let pres = self.at(move |a| a.presence(&hash)).await;
                match pres {
                    Ok(AssetPresence::Full { size }) if offset <= size => {
                        self.serve = Some(Serve {
                            hash,
                            size,
                            next: offset,
                            acked: offset,
                            done_sent: false,
                            chunks: 0,
                        });
                    }
                    _ => {
                        self.send(&Message::AssetUnavailable { hash })?;
                        continue;
                    }
                }
            }
            let Some(mut s) = self.serve.clone() else {
                return Ok(());
            };
            while s.next < s.size && s.next - s.acked < window * chunk {
                let len = chunk.min(s.size - s.next) as usize;
                let (h, off) = (s.hash, s.next);
                let data = self.at(move |a| a.read_chunk(&h, off, len)).await;
                match data {
                    Ok(d) if d.len() == len => {
                        self.send_bulk(&Message::AssetChunk {
                            hash: h,
                            offset: off,
                            data: d,
                        })
                        .await?;
                        s.next += len as u64;
                        self.out.bytes_sent += len as u64;
                    }
                    _ => {
                        tracing::warn!("cannot read asset for peer");
                        self.serve = None;
                        self.send(&Message::AssetUnavailable { hash: h })?;
                        return Ok(());
                    }
                }
            }
            if s.next >= s.size && !s.done_sent {
                self.send_bulk(&Message::AssetDone { hash: s.hash }).await?;
                s.done_sent = true;
            }
            if s.done_sent && s.acked >= s.size {
                self.serve = None;
                self.out.assets_sent.push(s.hash);
                self.emit(CoreEvent::TransferFinished {
                    hash: s.hash,
                    ok: true,
                    incoming: false,
                });
                continue;
            }
            self.serve = Some(s);
            return Ok(());
        }
    }

    /// Whether the peer may download this file: some favorite it may see uses it, or it is a
    /// clipboard file and the peer is one of our own devices. Otherwise a file that no favorite
    /// uses (any more) is not served: it may be what is left of a record that became private or
    /// was purged.
    async fn may_serve(&self, hash: AssetHash) -> Result<bool> {
        let is_clip = match &self.ctx.clips {
            Some(c) => {
                let c = c.clone();
                tokio::task::spawn_blocking(move || c.is_clip_file(&hash))
                    .await
                    .map_err(|e| CoreError::Io(format!("blocking task failed: {e}")))??
            }
            None => false,
        };
        if is_clip && self.peer_is_me() {
            return Ok(true);
        }
        if self.people.is_single() {
            return Ok(true);
        }
        let Some(favs) = self.st(move |s| s.favorites_with_asset(&hash)).await? else {
            return Ok(!is_clip);
        };
        let peer = self.ctx.peer;
        Ok(favs.iter().any(|f| {
            !f.hidden
                && self
                    .people
                    .allows(&self.people.favorite_visibility(f), &peer)
        }))
    }

    // ---------- clipboard (own devices only) ----------

    /// Whether the peer is another device of this device's person.
    fn peer_is_me(&self) -> bool {
        self.people.person_of(&self.ctx.peer) == self.people.person_of(&self.local)
    }

    /// Offer clips the peer has not been offered in this session (own devices only).
    async fn pump_clips(&mut self) -> Result<()> {
        if !self.clips_dirty {
            return Ok(());
        }
        self.clips_dirty = false;
        let Some(c) = self.ctx.clips.clone() else {
            return Ok(());
        };
        if !self.peer_is_me() {
            return Ok(());
        }
        // Clipboard sharing is best-effort: a failing clipboard store must not stop favorites
        // from syncing. Skip this round; the next History change offers again.
        let offers = match tokio::task::spawn_blocking(move || c.clip_offers())
            .await
            .map_err(|e| CoreError::Io(format!("blocking task failed: {e}")))
            .and_then(|r| r)
        {
            Ok(o) => o,
            Err(e) => {
                tracing::warn!(error = %e, "clipboard offers failed");
                return Ok(());
            }
        };
        let fresh: Vec<ClipOffer> = offers
            .into_iter()
            .filter(|o| o.origin != self.ctx.peer)
            // New, or sent before its preview was ready.
            .filter(|o| match self.clips_sent.get(&o.id) {
                None => true,
                Some(had_thumb) => !had_thumb && o.thumb.is_some(),
            })
            .filter(|o| {
                o.text
                    .as_ref()
                    .is_none_or(|t| t.len() <= lp_model::clips::CLIP_MAX_TEXT_BYTES)
            })
            .collect();
        let mut batch: Vec<ClipOffer> = Vec::new();
        let mut bytes = 0usize;
        for o in fresh {
            let n = o.text.as_ref().map(|t| t.len()).unwrap_or(0)
                + o.thumb.as_ref().map(|t| t.len()).unwrap_or(0)
                + 512;
            if bytes + n > MAX_FRAME_BYTES / 2 && !batch.is_empty() {
                self.send(&Message::Clips {
                    clips: std::mem::take(&mut batch),
                })?;
                bytes = 0;
            }
            self.clips_sent.insert(o.id, o.thumb.is_some());
            bytes += n;
            batch.push(o);
        }
        if !batch.is_empty() {
            self.send(&Message::Clips { clips: batch })?;
        }
        Ok(())
    }

    /// Clips from the peer: kept only if it is one of our own devices.
    async fn on_clips(&mut self, clips: Vec<ClipOffer>) -> Result<()> {
        if clips.len() > 10_000 {
            return Err(CoreError::Protocol("too many clips in one frame".into()));
        }
        let Some(c) = self.ctx.clips.clone() else {
            return Ok(());
        };
        if !self.peer_is_me() {
            return Ok(());
        }
        for o in &clips {
            // Do not offer these back to the device that sent them.
            self.clips_sent.insert(o.id, o.thumb.is_some());
        }
        let peer = self.ctx.peer;
        // Best-effort, as in `pump_clips`: this batch is dropped, the session goes on.
        if let Err(e) = tokio::task::spawn_blocking(move || c.receive_clips(&peer, &clips))
            .await
            .map_err(|e| CoreError::Io(format!("blocking task failed: {e}")))
            .and_then(|r| r)
        {
            tracing::warn!(error = %e, "storing received clips failed");
        }
        // Received images and files may now be wanted (automatic download): plan downloads.
        self.assets_dirty = true;
        Ok(())
    }

    // ---------- idle ----------

    async fn pump(&mut self) -> Result<Option<EndReason>> {
        self.pump_clips().await?;
        self.pump_records().await?;
        self.pump_downloads().await?;
        self.pump_serving().await?;
        self.check_idle().await
    }

    async fn check_idle(&mut self) -> Result<Option<EndReason>> {
        let mut idle = self.inflight == 0
            && !self.send_wanted
            && self.flush_at.is_none()
            && self.peer_caught_up
            && (!self.full || (self.index_done && self.outstanding_requests == 0))
            && self.dl.is_none()
            && self.downloads_idle;
        if idle {
            let cur = self.st(|s| s.current_seq()).await?;
            if cur > self.acked {
                // Changes we were not told about: send them now.
                idle = false;
                self.send_wanted = true;
                self.pump_records().await?;
            }
        }
        if !idle {
            self.idle_sent = false;
            return Ok(None);
        }
        if !self.idle_sent {
            self.send(&Message::Idle)?;
            self.idle_sent = true;
        }
        if self.peer_idle && self.full && !self.full_cleared {
            // Both sides finished the full reconciliation.
            self.full_cleared = true;
            self.cursor.needs_full_reconcile = false;
            self.cursor.last_seen = self.ctx.store.now_hlc();
            let peer = self.ctx.peer;
            let c = self.cursor.clone();
            self.st(move |s| s.set_peer_cursor(&peer, &c)).await?;
        }
        if self.mode == SessionMode::UntilIdle && self.peer_idle {
            self.send(&Message::Bye)?;
            return Ok(Some(EndReason::Idle));
        }
        Ok(None)
    }
}

/// Whether this device's latest removal in `log` is one it signed itself (`leave_group`):
/// leaving on purpose is not "removed from the group" and is not reported as such.
fn left_on_purpose(log: &[MemberEntry], me: &DeviceId) -> bool {
    log.iter()
        .filter(|e| matches!(&e.op, lp_model::MemberOp::Remove { device } if device == me))
        .max_by_key(|e| (e.hlc, e.id))
        .is_some_and(|e| e.author == *me)
}

#[cfg(test)]
mod private_tests {
    use super::*;
    use lp_model::{FavoriteKind, FavoriteRecord, Hlc};

    fn remove(id: u8, author: u8, device: u8, at: u64) -> MemberEntry {
        MemberEntry {
            id: RecordId([id; 16]),
            op: lp_model::MemberOp::Remove { device: DeviceId([device; 16]) },
            author: DeviceId([author; 16]),
            hlc: Hlc::new(at, 0),
            sig: Vec::new(),
        }
    }

    // Case: `left_on_purpose(log, me = 1)` for logs with no removal of 1, a self-signed removal,
    // a removal by device 2, both orders of a self-leave and a later removal by others (left,
    // rejoined, removed), and two removals at the same time.
    // Expected: true only when the latest removal of device 1 (by HLC, then id) is signed by
    // device 1 itself; a removal of another device never counts.
    #[test]
    fn left_on_purpose_table() {
        let me = DeviceId([1; 16]);
        let rows: Vec<(&str, Vec<MemberEntry>, bool)> = vec![
            ("empty log", vec![], false),
            ("only another device removed", vec![remove(1, 1, 3, 5)], false),
            ("I removed myself", vec![remove(1, 1, 1, 5)], true),
            ("device 2 removed me", vec![remove(1, 2, 1, 5)], false),
            ("left, then removed by 2 later", vec![remove(1, 1, 1, 5), remove(2, 2, 1, 9)], false),
            ("removed by 2, then left later", vec![remove(1, 2, 1, 5), remove(2, 1, 1, 9)], true),
            ("same time, higher id is mine", vec![remove(1, 2, 1, 5), remove(2, 1, 1, 5)], true),
            ("same time, higher id is 2's", vec![remove(2, 2, 1, 5), remove(1, 1, 1, 5)], false),
        ];
        for (label, log, want) in rows {
            assert_eq!(left_on_purpose(&log, &me), want, "{label}");
        }
    }

    fn fav(title: &str) -> SyncRecord {
        SyncRecord::Favorite(FavoriteRecord::new(
            RecordId([9; 16]),
            FavoriteKind::Text,
            DeviceId([1; 16]),
            Hlc::new(10, 0),
            title.into(),
            Some("body".into()),
            None,
            None,
        ))
    }

    #[test]
    fn fingerprint_identifies_a_record_version() {
        // Case: the same record twice, and a record that differs in one character.
        // Expected: equal fingerprints for equal records, different ones otherwise.
        assert_eq!(fingerprint(&fav("a")), fingerprint(&fav("a")));
        assert_ne!(fingerprint(&fav("a")), fingerprint(&fav("b")));
        assert!(fingerprint(&fav("a")).is_some());
    }

    #[tokio::test(start_paused = true)]
    async fn sleep_until_opt_none_never_completes_and_some_completes_on_time() {
        // Case: no deadline.
        // Expected: still pending after a day of virtual time.
        let never = tokio::time::timeout(Duration::from_secs(86_400), sleep_until_opt(None)).await;
        assert!(never.is_err());
        // Case: a deadline 5 s ahead.
        // Expected: completes exactly then.
        let start = Instant::now();
        sleep_until_opt(Some(start + Duration::from_secs(5))).await;
        assert_eq!(start.elapsed(), Duration::from_secs(5));
    }

    #[test]
    fn limits_match_the_protocol_document() {
        // Case: the constants of docs/protocol-sync.md §5.
        // Expected: 50,000 records per frame, 10,000,000 index entries per session, 8,192
        //           index entries per frame, 4,096 ids per request sent (16,384 accepted).
        assert_eq!(MAX_RECORDS_PER_FRAME, 50_000);
        assert_eq!(MAX_INDEX_ENTRIES, 10_000_000);
        assert_eq!(INDEX_ENTRIES_PER_FRAME, 8_192);
        assert_eq!(IDS_PER_REQUEST, 4_096);
        assert_eq!(IDS_PER_REQUEST * 4, 16_384);
        assert_eq!(MAX_FRAME_BYTES, 2 * 1024 * 1024);
    }
}
