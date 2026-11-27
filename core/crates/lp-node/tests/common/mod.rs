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

async fn boot(
    name: &str,
    dir: &Path,
    profile: Profile,
    tuning: Tuning,
    secrets: Arc<MemorySecretStore>,
    events: Arc<Recorder>,
) -> Node {
    let cfg = NodeConfig {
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
    };
    Node::start(cfg).await.expect("node starts")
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
