//! Configuration of a [`crate::Node`].

use lp_crypto::{KdfParams, SecretStore};
use lp_model::{DeviceId, DeviceKind, EventSink};
use lp_net::Backoff;
use lp_store::Profile;
use lp_sync::SessionConfig;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Everything [`crate::Node::start`] needs.
#[derive(Clone)]
pub struct NodeConfig {
    /// Data directory (databases, assets). Created if missing.
    pub data_dir: PathBuf,
    /// Name used when the data directory is created (later the stored name wins).
    pub device_name: String,
    pub device_kind: DeviceKind,
    /// Mac: full copies; iPhone: on-demand files, background wind-down.
    pub profile: Profile,
    /// Keychain (apps), `FileSecretStore` (CLI) or `MemorySecretStore` (tests).
    pub secrets: Arc<dyn SecretStore>,
    /// Where core events go (the app's listener).
    pub events: Arc<dyn EventSink>,
    /// TCP port to listen on; `None` = any free port (see [`crate::Node::discovery_info`]).
    pub listen_port: Option<u16>,
    /// Address to bind; `None` = the dual-stack wildcard `[::]` (falls back to `0.0.0.0`).
    pub listen_addr: Option<IpAddr>,
    /// Whether the current network allows sync (Wi-Fi/Ethernet rule decided by the platform).
    /// Update it with [`crate::Node::set_network_allowed`].
    pub network_allowed: bool,
    pub tuning: Tuning,
}

impl NodeConfig {
    /// A desktop node with default tuning, network allowed.
    pub fn new(
        data_dir: impl Into<PathBuf>,
        device_name: &str,
        secrets: Arc<dyn SecretStore>,
        events: Arc<dyn EventSink>,
    ) -> Self {
        NodeConfig {
            data_dir: data_dir.into(),
            device_name: device_name.to_string(),
            device_kind: DeviceKind::Mac,
            profile: Profile::Desktop,
            secrets,
            events,
            listen_port: None,
            listen_addr: None,
            network_allowed: true,
            tuning: Tuning::default(),
        }
    }
}

/// Inspects plaintext sync and join frames (tests: "history never crosses the wire", TC27).
/// `peer` is `None` for join frames and before the peer is known.
pub trait FrameTap: Send + Sync {
    fn frame(&self, peer: Option<DeviceId>, outgoing: bool, frame: &[u8]);
}

/// Knobs with production defaults; tests shorten them.
#[derive(Clone)]
pub struct Tuning {
    /// Sync session settings (mode is always persistent; batching, windows, timeouts).
    pub session: SessionConfig,
    /// Argon2id parameters for a new group (`KdfParams::INSECURE_TEST` in tests only).
    pub kdf: KdfParams,
    /// Time limit for one TCP connect (resolution included).
    pub connect_timeout: Duration,
    /// Back-off between dial rounds when a peer is unreachable.
    pub dial_backoff: Backoff,
    /// Back-off before redialing after a failed handshake or a short-lived session.
    pub reconnect_backoff: Backoff,
    /// Time limit for the connection preamble and the Noise handshake.
    pub handshake_timeout: Duration,
    /// Time limit for a whole join (PAKE + welcome), both sides.
    pub join_timeout: Duration,
    /// Periodic maintenance (trash expiry, tombstone GC, …); `None` = only on demand.
    pub maintenance_interval: Option<Duration>,
    /// Delay before the first periodic maintenance run.
    pub maintenance_first_delay: Duration,
    /// How often a member checks whether a group made by an invite needs its automatic
    /// password change (after a removal).
    pub rotation_check_interval: Duration,
    /// How long an invited device's user has to answer (two minutes).
    pub invite_answer_timeout: Duration,
    /// Phone going to the background: sessions finish their work for at most this long, then
    /// close.
    pub background_grace: Duration,
    /// Phone: evict downloaded files when free space drops below this (maintenance).
    pub phone_min_free_bytes: u64,
    /// Plaintext frame inspection (tests).
    pub frame_tap: Option<Arc<dyn FrameTap>>,
}

impl Default for Tuning {
    fn default() -> Self {
        Tuning {
            session: SessionConfig::default(),
            kdf: KdfParams::DEFAULT,
            connect_timeout: Duration::from_secs(5),
            dial_backoff: Backoff::default(),
            reconnect_backoff: Backoff::new(Duration::from_millis(500), Duration::from_secs(30)),
            handshake_timeout: Duration::from_secs(15),
            join_timeout: Duration::from_secs(60),
            maintenance_interval: Some(Duration::from_secs(6 * 3600)),
            maintenance_first_delay: Duration::from_secs(60),
            rotation_check_interval: Duration::from_secs(20),
            invite_answer_timeout: lp_crypto::INVITE_ANSWER_TIMEOUT,
            background_grace: Duration::from_secs(25),
            phone_min_free_bytes: 1024 * 1024 * 1024,
            frame_tap: None,
        }
    }
}
