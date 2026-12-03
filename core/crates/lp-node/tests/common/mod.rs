#![allow(dead_code)]
//! Helpers for the end-to-end tests: real TCP on loopback, real crypto, real SQLite.

use lp_model::{CoreEvent, DeviceKind, EventSink, FavoriteKind, RecordId};
use lp_net::Backoff;
use lp_node::{FrameTap, KdfParams, MemorySecretStore, Node, NodeConfig, Profile, Tuning};
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PW: &str = "correct horse battery";

/// Records every event.
#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<CoreEvent>>);

impl EventSink for Recorder {
    fn emit(&self, event: CoreEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Recorder {
    pub fn events(&self) -> Vec<CoreEvent> {
        self.0.lock().unwrap().clone()
    }
    pub fn count(&self, f: impl Fn(&CoreEvent) -> bool) -> usize {
        self.0.lock().unwrap().iter().filter(|e| f(e)).count()
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// Fast settings for tests (insecure KDF, short back-offs, no periodic maintenance).
pub fn tuning() -> Tuning {
    let mut t = Tuning {
        kdf: KdfParams::INSECURE_TEST,
        dial_backoff: Backoff::new(Duration::from_millis(50), Duration::from_millis(500)),
        reconnect_backoff: Backoff::new(Duration::from_millis(100), Duration::from_millis(1000)),
        maintenance_interval: None,
        background_grace: Duration::from_millis(500),
        ..Tuning::default()
    };
    t.session.batch_delay = Duration::from_millis(300);
    t
}

/// One device under test.
pub struct Dev {
    pub name: String,
    pub dir: PathBuf,
    pub secrets: Arc<MemorySecretStore>,
    pub events: Arc<Recorder>,
    pub node: Node,
    pub profile: Profile,
    pub tuning: Tuning,
}

impl Dev {
    pub async fn start(name: &str, dir: &Path) -> Dev {
        Dev::start_with(name, dir, Profile::Desktop, tuning()).await
    }

    pub async fn start_with(name: &str, dir: &Path, profile: Profile, tuning: Tuning) -> Dev {
        let secrets = Arc::new(MemorySecretStore::new());
        let events = Arc::new(Recorder::default());
        let node = boot(
            name,
            dir,
            profile,
            tuning.clone(),
            secrets.clone(),
            events.clone(),
        )
        .await;
        Dev {
            name: name.into(),
            dir: dir.to_path_buf(),
            secrets,
            events,
            node,
            profile,
            tuning,
        }
    }

    /// Like an app deleted and installed again on iOS: a new, empty data directory, but the
    /// keychain (secrets) survives.
    pub async fn reinstall(&mut self, dir: &Path) {
        self.node.shutdown().await;
        self.dir = dir.to_path_buf();
        self.node = boot(
            &self.name,
            &self.dir,
            self.profile,
            self.tuning.clone(),
            self.secrets.clone(),
            self.events.clone(),
        )
        .await;
    }

    /// Shut down and start again on the same data directory and keychain.
    pub async fn restart(&mut self, tuning: Tuning) {
        self.node.shutdown().await;
        self.tuning = tuning.clone();
        self.node = boot(
            &self.name,
            &self.dir,
            self.profile,
            tuning,
            self.secrets.clone(),
            self.events.clone(),
        )
        .await;
    }

    pub async fn port(&self) -> u16 {
        self.node
            .wait_listening(Duration::from_secs(5))
            .await
            .expect("listening")
    }

    pub async fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.port().await)
    }

    /// Join `admitter`'s group as another device of the admitter's person (with the code
    /// the admitter issues for "Add my device").
    pub async fn join_mine(
        &self,
        admitter: &Dev,
        password: &str,
    ) -> lp_model::Result<lp_node::JoinResult> {
        let code = admitter.node.new_device_code().unwrap();
        self.node
            .join_as(
                &admitter.addr().await,
                password,
                lp_node::JoinChoice::MyDevice { code },
            )
            .await
    }

    /// How this device would appear in a Bonjour browse (for tests without Bonjour).
    pub fn as_peer(&self) -> lp_node::DiscoveredPeer {
        let info = self.node.discovery_info().expect("advertising");
        let txt = |k: &str| {
            info.txt
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
        };
        lp_node::DiscoveredPeer {
            host: "127.0.0.1".into(),
            port: info.port,
            short_code: txt("c"),
            group_tag: txt("g"),
            shared_tag: txt("s"),
            instance_name: Some(info.instance_name.clone()),
            kind: txt("k"),
            model: txt("n"),
            invites: txt("i").as_deref() == Some("1"),
            join_requests: txt("j").as_deref() == Some("1"),
        }
    }

    pub fn in_group(&self) -> bool {
        self.node.group_state().map(|g| g.in_group).unwrap_or(false)
    }

    pub fn note(&self, body: &str) -> RecordId {
        self.node
            .store()
            .create_text(FavoriteKind::Text, None, body, None)
            .unwrap()
    }

    pub fn has(&self, id: &RecordId) -> bool {
        self.node.store().favorite(id).is_ok()
    }

    pub fn is_live(&self, id: &RecordId) -> bool {
        self.node
            .store()
            .favorite(id)
            .map(|d| d.deleted_at.is_none() && !d.purged)
            .unwrap_or(false)
    }

    pub fn title(&self, id: &RecordId) -> Option<String> {
        self.node.store().favorite(id).ok().map(|d| d.summary.title)
    }

    pub fn live_count(&self) -> u64 {
        self.node.store().library_counts().unwrap().all
    }

    pub fn online(&self) -> u32 {
        self.node.sync_status().unwrap().online_peers
    }
}

pub async fn boot(
    name: &str,
    dir: &Path,
    profile: Profile,
    tuning: Tuning,
    secrets: Arc<MemorySecretStore>,
    events: Arc<Recorder>,
) -> Node {
    let cfg = node_config(name, dir, profile, tuning, secrets, events);
    let node = Node::start(cfg).await.expect("node starts");
    // The listener binds in the background; a started test device is one that can be reached
    // and advertised (on Windows the bind regularly lands after the first assertions) — unless
    // its sync was paused before the restart.
    if node.sync_status().unwrap().phase != lp_node::SyncPhase::Paused {
        node.wait_listening(Duration::from_secs(5))
            .await
            .expect("listening");
    }
    node
}

/// The configuration every test node starts with (loopback, any free port, network allowed).
/// Tests that need something else change the returned value before `Node::start`.
pub fn node_config(
    name: &str,
    dir: &Path,
    profile: Profile,
    tuning: Tuning,
    secrets: Arc<MemorySecretStore>,
    events: Arc<Recorder>,
) -> NodeConfig {
    NodeConfig {
        data_dir: dir.to_path_buf(),
        device_name: name.to_string(),
        device_kind: if profile == Profile::Phone {
            DeviceKind::Iphone
        } else {
            DeviceKind::Mac
        },
        profile,
        secrets,
        events,
        listen_port: None,
        listen_addr: Some(IpAddr::V4(Ipv4Addr::LOCALHOST)),
        network_allowed: true,
        tuning,
    }
}

/// Poll `cond` every 20 ms until it holds or `secs` pass. Returns the time it took.
pub async fn wait_until(secs: u64, what: &str, mut cond: impl FnMut() -> bool) -> Duration {
    let start = Instant::now();
    loop {
        if cond() {
            return start.elapsed();
        }
        assert!(
            start.elapsed() < Duration::from_secs(secs),
            "timed out after {secs} s waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A group of A (founder) and the others joined through A, all connected.
pub async fn group(names: &[&str], root: &Path) -> Vec<Dev> {
    let mut devs = Vec::new();
    for n in names {
        devs.push(Dev::start(n, &root.join(n)).await);
    }
    devs[0].node.create_group(PW).await.unwrap();
    for d in &devs[1..] {
        d.join_mine(&devs[0], PW).await.unwrap();
    }
    let n = devs.len() as u32 - 1;
    wait_until(10, "everyone connected to the founder", || {
        devs[0].online() == n
    })
    .await;
    devs
}

/// Records every plaintext frame (sync and join) seen by a node.
#[derive(Default)]
pub struct FrameLog {
    pub frames: Mutex<Vec<Vec<u8>>>,
    /// Sleep this long for each incoming frame bigger than 64 KiB (slows transfers down).
    pub throttle_ms: Mutex<u64>,
}

impl FrameTap for FrameLog {
    fn frame(&self, _peer: Option<lp_model::DeviceId>, outgoing: bool, frame: &[u8]) {
        let t = *self.throttle_ms.lock().unwrap();
        if !outgoing && t > 0 && frame.len() > 64 * 1024 {
            std::thread::sleep(Duration::from_millis(t));
        }
        if frame.len() < 64 * 1024 {
            self.frames.lock().unwrap().push(frame.to_vec());
        }
    }
}

impl FrameLog {
    pub fn contains(&self, needle: &[u8]) -> bool {
        self.frames
            .lock()
            .unwrap()
            .iter()
            .any(|f| f.windows(needle.len()).any(|w| w == needle))
    }
    pub fn len(&self) -> usize {
        self.frames.lock().unwrap().len()
    }
}

/// Deterministic pseudo-random bytes.
pub fn bytes(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut v = Vec::with_capacity(len);
    while v.len() < len {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.extend_from_slice(&x.to_le_bytes());
    }
    v.truncate(len);
    v
}

/// Wait (polling every 20 ms, at most `secs`) for the first event `pick` accepts.
pub async fn wait_event<T>(
    secs: u64,
    what: &str,
    rec: &Recorder,
    pick: impl Fn(&CoreEvent) -> Option<T>,
) -> T {
    let start = Instant::now();
    loop {
        if let Some(v) = rec.events().iter().find_map(&pick) {
            return v;
        }
        assert!(
            start.elapsed() < Duration::from_secs(secs),
            "timed out after {secs} s waiting for event: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A frame tap that can stop a node from reading: while `hold` is set, every incoming frame
/// blocks in the tap (at most 30 s), so the node neither merges nor acknowledges anything.
#[derive(Default)]
pub struct HoldTap {
    pub hold: std::sync::atomic::AtomicBool,
}

impl FrameTap for HoldTap {
    fn frame(&self, _peer: Option<lp_model::DeviceId>, outgoing: bool, _frame: &[u8]) {
        if outgoing {
            return;
        }
        let start = Instant::now();
        while self.hold.load(std::sync::atomic::Ordering::SeqCst)
            && start.elapsed() < Duration::from_secs(30)
        {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// What a [`Proxy`] does with the bytes of its connections.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ProxyMode {
    /// Forward both ways.
    Forward,
    /// Accept and close new connections at once (the peer is unreachable).
    Refuse,
    /// Keep connections open but forward nothing (the peer went silent).
    Blackhole,
}

/// A TCP forwarder on loopback that stands between two nodes, so a test can cut the
/// connection without either node saying goodbye (Wi-Fi dropped, peer crashed).
pub struct Proxy {
    pub port: u16,
    /// Milliseconds to wait before forwarding each read (at most 16 KiB): slows transfers
    /// down without blocking any thread.
    delay_ms: Arc<std::sync::atomic::AtomicU64>,
    mode: Arc<Mutex<ProxyMode>>,
    conns: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>>,
    accept: tokio::task::JoinHandle<()>,
}

async fn proxy_pump(
    mut r: tokio::net::tcp::OwnedReadHalf,
    mut w: tokio::net::tcp::OwnedWriteHalf,
    mode: Arc<Mutex<ProxyMode>>,
    delay_ms: Arc<std::sync::atomic::AtomicU64>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = vec![0u8; 16 * 1024];
    loop {
        let n = match r.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        if *mode.lock().unwrap() == ProxyMode::Blackhole {
            continue;
        }
        let d = delay_ms.load(std::sync::atomic::Ordering::SeqCst);
        if d > 0 {
            tokio::time::sleep(Duration::from_millis(d)).await;
        }
        if w.write_all(&buf[..n]).await.is_err() {
            break;
        }
    }
    let _ = w.shutdown().await;
}

impl Proxy {
    /// Forward `127.0.0.1:<port>` to `127.0.0.1:<target_port>`.
    pub async fn start(target_port: u16) -> Proxy {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mode = Arc::new(Mutex::new(ProxyMode::Forward));
        let conns: Arc<Mutex<Vec<tokio::task::JoinHandle<()>>>> = Arc::default();
        let (m2, c2) = (mode.clone(), conns.clone());
        let delay_ms = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let d2 = delay_ms.clone();
        let accept = tokio::spawn(async move {
            loop {
                let Ok((inbound, _)) = listener.accept().await else {
                    return;
                };
                if *m2.lock().unwrap() == ProxyMode::Refuse {
                    drop(inbound);
                    continue;
                }
                let mode = m2.clone();
                let delay = d2.clone();
                let task = tokio::spawn(async move {
                    let Ok(outbound) =
                        tokio::net::TcpStream::connect(("127.0.0.1", target_port)).await
                    else {
                        return;
                    };
                    let (ir, iw) = inbound.into_split();
                    let (or, ow) = outbound.into_split();
                    // When one direction ends, the other is dropped too (both sockets close).
                    tokio::select! {
                        _ = proxy_pump(ir, ow, mode.clone(), delay.clone()) => {}
                        _ = proxy_pump(or, iw, mode, delay) => {}
                    }
                });
                c2.lock().unwrap().push(task);
            }
        });
        Proxy {
            port,
            delay_ms,
            mode,
            conns,
            accept,
        }
    }

    pub fn addr(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// Wait this long before forwarding each read of at most 16 KiB (0 = full speed).
    pub fn set_delay_ms(&self, ms: u64) {
        self.delay_ms.store(ms, std::sync::atomic::Ordering::SeqCst);
    }

    pub fn set_mode(&self, mode: ProxyMode) {
        *self.mode.lock().unwrap() = mode;
    }

    /// Close every connection now, without a goodbye from either node.
    pub fn cut(&self) {
        for t in self.conns.lock().unwrap().drain(..) {
            t.abort();
        }
    }
}

impl Drop for Proxy {
    fn drop(&mut self) {
        self.accept.abort();
        self.cut();
    }
}

/// A plain lp-net connection to a node's listener (for handshake tests).
pub async fn raw_dial(port: u16) -> (lp_net::TcpFrameSender, lp_net::TcpFrameReceiver) {
    let conn = lp_net::dial(
        format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_secs(2),
    )
    .await
    .expect("connects");
    let (tx, rx, _) = conn.into_parts();
    (tx, rx)
}

/// A sync preamble as a dialing node sends it.
pub fn sync_preamble(nonce: u64) -> Vec<u8> {
    let mut pre = b"LPv1S\0\0\0".to_vec();
    pre.extend_from_slice(&nonce.to_be_bytes());
    pre
}

/// A join preamble.
pub fn join_preamble() -> Vec<u8> {
    let mut pre = b"LPv1J\0\0\0".to_vec();
    pre.extend_from_slice(&0u64.to_be_bytes());
    pre
}

impl Dev {
    /// Join `admitter`'s group as another of its person's devices, but through `proxy` (which
    /// must forward to the admitter): the proxy's address becomes this device's static peer.
    pub async fn join_mine_via(
        &self,
        admitter: &Dev,
        proxy: &Proxy,
        password: &str,
    ) -> lp_model::Result<lp_node::JoinResult> {
        let code = admitter.node.new_device_code().unwrap();
        self.node
            .join_as(
                &proxy.addr(),
                password,
                lp_node::JoinChoice::MyDevice { code },
            )
            .await
    }
}

// ---------------------------------------------------------------- nearby invites

/// Tell every device about every other one, as Bonjour would (only those advertising).
pub fn browse_all(devs: &[&Dev]) {
    for d in devs {
        let others: Vec<_> = devs
            .iter()
            .filter(|o| !std::ptr::eq(**o, *d))
            .filter_map(|o| o.node.discovery_info().map(|_| o.as_peer()))
            .collect();
        d.node.peers_changed(others);
    }
}

/// `inviter` invites `invitee` (both must be in each other's Bonjour results), the invitee
/// accepts with `name`; waits for the inviter's answer and returns it.
pub async fn invite_and_accept(
    inviter: &Dev,
    invitee: &Dev,
    name: Option<&str>,
) -> lp_model::InviteOutcome {
    let inst = invitee
        .node
        .discovery_info()
        .expect("advertised")
        .instance_name;
    let out = inviter.node.invite(&inst).await.expect("invitation sent");
    wait_until(10, "invitation shown", || {
        invitee.node.pending_invite().is_some()
    })
    .await;
    let p = invitee.node.pending_invite().unwrap();
    assert_eq!(p.number, out.number);
    let _ = invitee
        .node
        .answer_invite(p.id, true, name.map(str::to_string))
        .await;
    invite_answer(inviter, out.id).await.0
}

/// Waits for the inviter's `InviteAnswered` for `id` and returns (outcome, name).
pub async fn invite_answer(d: &Dev, id: u64) -> (lp_model::InviteOutcome, String) {
    let find = || {
        d.events.events().into_iter().find_map(|e| match e {
            CoreEvent::InviteAnswered {
                id: i,
                outcome,
                name,
            } if i == id => Some((outcome, name)),
            _ => None,
        })
    };
    wait_until(15, "invitation answered", || find().is_some()).await;
    find().unwrap()
}
