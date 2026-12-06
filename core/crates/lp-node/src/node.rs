//! [`Node`]: lifecycle, platform hooks and group operations.

use crate::config::{NodeConfig, Tuning};
use crate::conn::{DialerSlot, SessionSlot};
use crate::hub::Hub;
use crate::types::*;
use crate::wire::{Preamble, TapRx, TapTx};
use lp_crypto::membership;
use lp_crypto::{
    day_number, sign_entry, DeviceIdentity, GroupManager, JoinAs, RateLimiter, SecretStore,
};
use lp_model::{
    wall_ms, CoreError, DeviceId, DeviceKind, EventSink, FrameSender, MemberOp, RecordId, Result,
    SyncStore, PROTOCOL_VERSION,
};
use lp_net::{dial_endpoint, Endpoint, ListenerService, NetworkGate, SocketOptions};
use lp_store::{LocalState, Profile, Store, StoreOptions};
use lp_sync::DownloadClaims;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

pub(crate) const SETTING_INSTANCE: &str = "node.instance";
pub(crate) const SETTING_REMOVED: &str = "node.removed";
pub(crate) const SETTING_PW_RECOMMENDED: &str = "group.password_change_recommended";
pub(crate) const SETTING_STATIC_PEERS: &str = "node.static_peers";
/// Fixed addresses dialed in the shared group (the device an invitation came from).
pub(crate) const SETTING_STATIC_SHARED: &str = "node.static_peers_shared";
/// Hex id of the group this device was last in (to detect a move to a different group).
pub(crate) const SETTING_LAST_GROUP: &str = "group.last_id";
/// Give running sessions this long to push a self-removal before the group is forgotten.
pub(crate) const LEAVE_PUSH_GRACE: Duration = Duration::from_millis(800);
/// Longest a leave waits for its sessions to push the Remove and end (a session streaming a
/// file reaches the push later than an idle one).
pub(crate) const LEAVE_PUSH_MAX: Duration = Duration::from_secs(3);

/// Constant-time byte comparison.
fn subtle_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Mutable node state. Never held across an `.await`.
pub(crate) struct State {
    pub network_allowed: bool,
    pub foreground: bool,
    /// Phone: the background grace period ran out (sessions closed).
    pub background_closed: bool,
    pub background_epoch: u64,
    pub paused: bool,
    pub removed: bool,
    /// Between `sign_out` and `forget_group` (leaving on purpose): a session that ends with
    /// "removed" in that window reports our own leave, not a removal.
    pub leaving: bool,
    /// Another of my devices said my person left the shared group, and this device is still
    /// signing that leave there (`depart_shared`): what it tells my devices is "no group" from
    /// now on (else a device that already forgot the group could take it back from here).
    pub departing_shared: bool,
    /// Sessions that ended after pushing our own Remove while leaving (`sign_out` waits for one).
    pub left_pushed: u32,
    pub shut: bool,
    /// One running session per peer.
    pub sessions: HashMap<DeviceId, SessionSlot>,
    /// Dialers by key: `static:<host:port>` or `mdns:<instance>`.
    pub dialers: HashMap<String, DialerSlot>,
    /// Peers that speak an incompatible protocol (their highest version).
    pub version_mismatch: HashMap<DeviceId, u32>,
    /// Dialer keys of addresses entered by hand whose device turned out to be in another group,
    /// already reported (`PeerInOtherGroup`); cleared when the address is entered again or syncs.
    pub other_group: std::collections::HashSet<String>,
}

pub(crate) struct Inner {
    pub store: Arc<Store>,
    pub identity: Arc<DeviceIdentity>,
    /// My devices (the person's own group).
    pub group: Arc<GroupManager>,
    /// The shared group (docs/design-shared-groups.md).
    pub shared: Arc<GroupManager>,
    /// This node, for session authorities that call back into it.
    pub self_ref: std::sync::Weak<Inner>,
    pub hub: Arc<Hub>,
    /// "May accept and dial now" (network rule, pause, removal, app in the foreground on
    /// phones). Drives the listener and the dialers; new sessions need it.
    pub gate: NetworkGate,
    /// "Running sessions may continue": like `gate`, but on phones it stays open for the
    /// background grace period so sessions can wind down.
    pub session_gate: NetworkGate,
    pub claims: DownloadClaims,
    pub limiter: RateLimiter,
    pub tuning: Tuning,
    pub profile: Profile,
    pub device_kind: DeviceKind,
    pub device: DeviceId,
    pub instance: String,
    pub short_code: String,
    /// Model shown to nearby devices instead of the generic kind name ("iPhone 17"); never
    /// the user's device name. Set by the platform with [`Node::set_model_name`].
    pub model_name: Mutex<Option<String>>,
    pub state: Mutex<State>,
    /// Bumped whenever the set of peers with a session changes.
    pub sessions_gen: watch::Sender<u64>,
    /// Bumped to cut reconnect delays short (gate opened, "Sync now").
    pub kick: watch::Sender<u64>,
    /// Inbound connection tasks.
    pub conns: Mutex<JoinSet<()>>,
    /// Long-running tasks (listener router, maintenance, timers).
    pub background: Mutex<Vec<JoinHandle<()>>>,
    pub listener: Mutex<Option<ListenerService>>,
    pub port: watch::Receiver<Option<u16>>,
    pub next_conn: AtomicU64,
    pub join_failures: AtomicU32,
    /// The "Add my device" code this device shows, if any (one at a time).
    pub device_code: Mutex<Option<DeviceCode>>,
    /// Held while the shared group is switched, adopted, merged or forgotten, so a join and the
    /// shared-group state arriving from another of my devices can't interleave (one would
    /// clear what the other just stored). Never held across an `.await`.
    pub shared_change: Mutex<()>,
    /// Nearby invites: Bonjour results, the invitation on screen, invitations sent.
    pub invites: Mutex<crate::invite::InviteState>,
    pub next_invite: AtomicU64,
    /// The last network and group summary written to the activity log (`diag.rs`).
    pub last_net_summary: Mutex<String>,
    /// My devices following one of them to another group (`merge.rs`).
    pub merge: Mutex<crate::merge::MergeState>,
}

/// A one-time code this device shows to let another device join: as one of this person's
/// devices ("Add my device") or as a new person ("Invite family"). Shown as a QR code and as
/// text; used either alone (invite join, no password) or with the password ("Another of my
/// devices" + code).
pub(crate) struct DeviceCode {
    /// Normalized (upper case, no separators).
    pub code: String,
    /// The joiner becomes this person's device (else a new person).
    pub my_device: bool,
    pub expires: std::time::Instant,
    pub wrong_tries: u32,
    /// An invite join with this code is running (see [`Inner::claim_invite`]): a one-time
    /// code admits one device, so other joins with it are refused meanwhile.
    pub claimed: bool,
}

/// A one-time invite as the apps show it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    /// `XXXX-XXXX`.
    pub code: String,
    /// The joiner becomes another device of this person (else a new person).
    pub my_device: bool,
    /// Unix ms when it stops working.
    pub expires_ms: u64,
}

/// How long an "Add my device" code stays valid.
pub const DEVICE_CODE_TTL: Duration = Duration::from_secs(10 * 60);
/// Wrong codes tried against one issued code before it is withdrawn.
const DEVICE_CODE_MAX_TRIES: u32 = 5;
/// No 0/O, 1/I/L: easy to read out and type.
const DEVICE_CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZ";

fn normalize_code(c: &str) -> String {
    c.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// What a joining device asks to become (see [`Node::join`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JoinChoice {
    /// A new person in the team, with their name.
    NewPerson { name: Option<String> },
    /// Another device of the person whose device we join through, with the code it shows.
    MyDevice { code: String },
}

/// The running FaveShare core on one device: the store, group membership, the listener,
/// dialers and one sync session per connected member, and periodic maintenance.
///
/// `Node` is a cheap handle (`Clone`, `Send`, `Sync`). It runs on the Tokio runtime it was
/// started on (multi-thread); the FFI layer starts it on its own runtime. Call
/// [`Node::shutdown`] before dropping the last handle. Library, history and settings
/// operations are on [`Node::store`] (synchronous, thread-safe; use [`Node::blocking`] from
/// async code). Every local edit wakes the sync sessions automatically (via the store's
/// `LibraryChanged` event), so callers never need to "kick" sync after editing.
#[derive(Clone)]
pub struct Node {
    pub(crate) inner: Arc<Inner>,
}

fn short_code_for(identity: &DeviceIdentity) -> String {
    short_code_of(&identity.dh_pub())
}

/// The four-digit device code (TXT `c`) of a device's Noise key.
pub(crate) fn short_code_of(dh_pub: &lp_model::ids::Key32) -> String {
    let d = Sha256::digest(dh_pub.0);
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % 10_000;
    format!("{n:04}")
}

/// Lowercase kind as used in TXT `k` and the apps' `DeviceKind` raw values.
pub fn kind_code(k: DeviceKind) -> &'static str {
    match k {
        DeviceKind::Mac => "mac",
        DeviceKind::Iphone => "iphone",
        DeviceKind::Ipad => "ipad",
        DeviceKind::Windows => "windows",
        DeviceKind::Android => "android",
        DeviceKind::Other => "other",
    }
}

/// Generic display name for TXT `n` (never the user's device name, §8.5).
/// TXT `n`: the model the platform reported ("iPhone 17") if it looks like one, else the
/// generic kind name. A model is not personal; the user's device name never goes on the network.
pub(crate) fn advertised_name(k: DeviceKind, model: Option<&str>) -> String {
    let generic = generic_name(k);
    match model.map(str::trim) {
        // "iMac" is the one Mac model that doesn't start with "Mac".
        Some(m)
            if !m.is_empty()
                && m.len() <= 40
                && (m.starts_with(generic) || (k == DeviceKind::Mac && m.starts_with("iMac")))
                && m.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') =>
        {
            m.to_string()
        }
        _ => generic.to_string(),
    }
}

pub(crate) fn generic_name(k: DeviceKind) -> &'static str {
    match k {
        DeviceKind::Mac => "Mac",
        DeviceKind::Iphone => "iPhone",
        DeviceKind::Ipad => "iPad",
        DeviceKind::Windows => "Windows PC",
        DeviceKind::Android => "Android",
        DeviceKind::Other => "Device",
    }
}

fn default_listen_addr() -> IpAddr {
    // Dual-stack wildcard when IPv6 is available, else IPv4.
    match std::net::TcpListener::bind((Ipv6Addr::UNSPECIFIED, 0)) {
        Ok(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        Err(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
    }
}

pub(crate) async fn blocking_on<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CoreError::Io(format!("blocking task failed: {e}")))?
}

impl Node {
    /// Open the data directory and start the node: listener (while the network gate is
    /// open), inbound router and periodic maintenance. Dialing starts with
    /// [`Node::peers_changed`] or [`Node::add_static_peer`].
    pub async fn start(cfg: NodeConfig) -> Result<Node> {
        let hub = Hub::new(cfg.events.clone());
        let opts = StoreOptions {
            // The name every other device sees is cut to the membership limits; keep the same
            // here so this device does not list itself under a longer name.
            device_name: lp_crypto::join::sanitize_name(&cfg.device_name),
            device_kind: cfg.device_kind,
            profile: cfg.profile,
            events: hub.clone(),
        };
        let dir = cfg.data_dir.clone();
        let store = Arc::new(blocking_on(move || Store::open(dir, opts)).await?);
        // A shared group this device is no current member of names nobody here: between the
        // `Remove` arriving (a session stores it) and the group being forgotten when that
        // session ends, its people (my own person name there too) must not show up as mine
        // (`in_shared` is already false then).
        store.set_people_source(Arc::new(|personal, shared, me| {
            if !shared.is_empty() && !membership::is_member(shared, &me) {
                return membership::people_both(personal, &[], me);
            }
            membership::people_both(personal, shared, me)
        }));
        let device = store.device_id();
        // Per-device secret names: another install sharing this secret store (the other
        // FaveShare app on the same Mac) can no longer overwrite this device's keys.
        let (scoped, origin) = lp_crypto::DeviceSecrets::open(cfg.secrets.clone(), device)?;
        match origin {
            lp_crypto::SecretsOrigin::Own | lp_crypto::SecretsOrigin::New => {}
            lp_crypto::SecretsOrigin::Moved => {
                tracing::info!("secrets moved to this device's own names");
            }
            lp_crypto::SecretsOrigin::OtherDevice(other) => tracing::warn!(
                other = %&other.to_hex()[..8],
                "the stored device key belongs to another install; this device's own keys are gone"
            ),
        }
        let secrets: Arc<dyn SecretStore> = Arc::new(scoped);
        let identity = Arc::new(DeviceIdentity::load_or_create(secrets.as_ref(), device)?);
        let group = Arc::new(GroupManager::new(secrets.clone(), identity.clone()));
        let shared = Arc::new(GroupManager::shared(secrets, identity.clone()));

        let instance = match store
            .get_setting(SETTING_INSTANCE)?
            .and_then(|v| v.as_str().map(str::to_string))
        {
            Some(s) => s,
            None => {
                let s = format!("lp-{:012x}", rand::random::<u64>() & 0xffff_ffff_ffff);
                store.set_setting(SETTING_INSTANCE, &serde_json::Value::from(s.clone()))?;
                s
            }
        };
        let settings = store.settings()?;
        let log = store.membership_log()?;
        // Secrets can outlive the library (iOS keeps Keychain items when the app is deleted, a
        // reset data folder keeps them on the Mac). A group configuration without any membership
        // entry belongs to an earlier install: forget it, or `create_group` / `join` would refuse
        // with "already in a group" while the app shows onboarding.
        if log.is_empty() && group.config()?.is_some() {
            group.clear_group()?;
        }
        let removed_flag = store
            .get_setting(SETTING_REMOVED)?
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        // Listed in My devices with keys this device no longer has (they were lost or replaced):
        // nobody accepts it under that entry, so it counts as removed until one of my devices
        // adds it again ("Add my device" re-adds it under its new keys).
        let keys_lost = membership::derive(&log).member(&device).is_some_and(|m| {
            !m.removed && (m.dh_pub != identity.dh_pub() || m.sign_pub != identity.sign_pub())
        });
        if keys_lost && group.config()?.is_some() {
            tracing::warn!(
                "this device's keys no longer match its entry in My devices; \
                 it has to be added again from another of my devices"
            );
            store.set_setting(SETTING_REMOVED, &serde_json::Value::from(true))?;
        }
        let removed = group.config()?.is_some()
            && (removed_flag
                || keys_lost
                || (!log.is_empty() && !membership::is_member(&log, &device)));
        hub.set_removed(removed);

        let listen = SocketAddr::new(
            cfg.listen_addr.unwrap_or_else(default_listen_addr),
            cfg.listen_port.unwrap_or(0),
        );
        let gate = NetworkGate::new(false);
        let session_gate = NetworkGate::new(false);
        let (listener, mut incoming) =
            ListenerService::spawn(listen, SocketOptions::default(), gate.clone());
        let port = listener.port_watch();

        let mut tuning = cfg.tuning.clone();
        tuning.session.mode = lp_sync::SessionMode::Persistent;
        let inner = Arc::new_cyclic(|me| Inner {
            shared,
            self_ref: me.clone(),
            short_code: short_code_for(&identity),
            model_name: Mutex::new(None),
            store,
            identity,
            group,
            hub,
            gate,
            session_gate,
            claims: DownloadClaims::new(),
            limiter: RateLimiter::with_defaults(),
            tuning,
            profile: cfg.profile,
            device_kind: cfg.device_kind,
            device,
            instance,
            state: Mutex::new(State {
                network_allowed: cfg.network_allowed,
                foreground: true,
                background_closed: false,
                background_epoch: 0,
                paused: settings.sync_paused,
                removed,
                leaving: false,
                departing_shared: false,
                left_pushed: 0,
                shut: false,
                sessions: HashMap::new(),
                dialers: HashMap::new(),
                version_mismatch: HashMap::new(),
                other_group: Default::default(),
            }),
            sessions_gen: watch::Sender::new(0),
            kick: watch::Sender::new(0),
            conns: Mutex::new(JoinSet::new()),
            background: Mutex::new(Vec::new()),
            listener: Mutex::new(Some(listener)),
            port,
            next_conn: AtomicU64::new(1),
            join_failures: AtomicU32::new(0),
            device_code: Mutex::new(None),
            shared_change: Mutex::new(()),
            invites: Mutex::new(Default::default()),
            next_invite: AtomicU64::new(1),
            last_net_summary: Mutex::new(String::new()),
            merge: Mutex::new(Default::default()),
        });
        inner.log_net_summary();
        // Remember which group we are in (devices from before group switches were tracked).
        if let Some(cfg) = inner.group.config()? {
            if inner.store.get_setting(SETTING_LAST_GROUP)?.is_none() {
                inner.store.set_setting(
                    SETTING_LAST_GROUP,
                    &serde_json::Value::from(lp_model::bytes::to_hex(&cfg.group_id)),
                )?;
            }
        }

        // The group summary in the activity log follows membership changes (a join, a new
        // group, a removal), a moment later so a burst of changes logs once.
        let weak = Arc::downgrade(&inner);
        let changed = inner.hub.groups_changed.clone();
        let summary = tokio::spawn(async move {
            loop {
                changed.notified().await;
                tokio::time::sleep(Duration::from_millis(200)).await;
                let Some(inner) = weak.upgrade() else { return };
                inner.log_net_summary();
            }
        });
        lock(&inner.background).push(summary);

        // Inbound connections.
        let weak = Arc::downgrade(&inner);
        let router = tokio::spawn(async move {
            while let Some(conn) = incoming.recv().await {
                let Some(inner) = weak.upgrade() else { return };
                let i2 = inner.clone();
                inner.spawn_conn(async move { i2.inbound(conn).await });
            }
        });
        lock(&inner.background).push(router);

        // Received clipboard files expire, and clipboard batches are swept (every minute).
        {
            let weak = Arc::downgrade(&inner);
            let task = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    let Some(inner) = weak.upgrade() else { return };
                    let store = inner.store.clone();
                    drop(inner);
                    let r = tokio::task::spawn_blocking(move || {
                        let expired = store.expire_clips(wall_ms());
                        // Batches of files put on the clipboard: their grace period after the
                        // clipboard changed (docs/batch-clipboard.md).
                        if let Err(e) = store.sweep_clipboard_batches(wall_ms()) {
                            tracing::warn!(error = %e, "clipboard batch sweep failed");
                        }
                        expired
                    })
                    .await;
                    if let Ok(Err(e)) = r {
                        tracing::warn!(error = %e, "clipboard expiry failed");
                    }
                }
            });
            lock(&inner.background).push(task);
        }

        // Periodic maintenance.
        if let Some(every) = inner.tuning.maintenance_interval {
            let weak = Arc::downgrade(&inner);
            let first = inner.tuning.maintenance_first_delay;
            let task = tokio::spawn(async move {
                tokio::time::sleep(first).await;
                loop {
                    let Some(inner) = weak.upgrade() else { return };
                    let node = Node { inner };
                    if let Err(e) = node.run_maintenance().await {
                        tracing::warn!(error = %e, "maintenance failed");
                    }
                    tokio::time::sleep(every).await;
                }
            });
            lock(&inner.background).push(task);
        }

        // Groups made by an invite change their password by themselves after a removal.
        {
            let weak = Arc::downgrade(&inner);
            let every = inner.tuning.rotation_check_interval;
            let task = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(every).await;
                    let Some(inner) = weak.upgrade() else { return };
                    if let Err(e) = inner.keep_person_in_shared() {
                        tracing::warn!(error = %e, "keeping my devices in the shared group failed");
                    }
                    if let Err(e) = inner.keep_own_name() {
                        tracing::warn!(error = %e, "cannot sign this device's name");
                    }
                    for layer in [crate::layer::Layer::Personal, crate::layer::Layer::Shared] {
                        if let Err(e) = inner.maybe_rotate(layer).await {
                            tracing::warn!(error = %e, "automatic password change failed");
                        }
                    }
                }
            });
            lock(&inner.background).push(task);
        }

        inner.recompute_gate();
        let removed_now = lock(&inner.state).removed;
        for s in inner.static_peers()?.into_iter().filter(|_| !removed_now) {
            if let Ok(ep) = s.parse::<Endpoint>() {
                inner.set_dialer(
                    format!("static:{ep}"),
                    vec![ep],
                    crate::layer::Layer::Personal,
                );
            }
        }
        if inner.in_shared() {
            for s in inner.static_shared()? {
                if let Ok(ep) = s.parse::<Endpoint>() {
                    inner.set_dialer(
                        format!("sstatic:{ep}"),
                        vec![ep],
                        crate::layer::Layer::Shared,
                    );
                }
            }
        }
        // A log that lists this device under an older name (another of my devices added it to a
        // group, or a build before per-device names applied someone else's rename) gets this
        // device's own name again.
        if let Err(e) = inner.keep_own_name() {
            tracing::warn!(error = %e, "cannot sign this device's name");
        }
        Ok(Node { inner })
    }

    /// Stop everything: sessions end with `Bye`, the listener closes, dialers stop. The data
    /// stays on disk; a new `Node::start` on the same directory resumes (TC11/TC25).
    pub async fn shutdown(&self) {
        let i = &self.inner;
        lock(&i.state).shut = true;
        // Invitations sent from here are withdrawn: nobody is admitted once this device is off.
        let outgoing: Vec<_> = lock(&i.invites).outgoing.drain().map(|(_, c)| c).collect();
        for c in outgoing {
            c.cancel();
        }
        // "Ask to join" requests too, both ways: nothing is admitted once this device is off.
        i.end_join_requests();
        i.recompute_gate();
        // Sessions end on the closed gate; wait for them (bounded).
        let mut gen = i.sessions_gen.subscribe();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while !lock(&i.state).sessions.is_empty() {
            if tokio::time::timeout_at(deadline, gen.changed())
                .await
                .is_err()
            {
                break;
            }
        }
        let dialers: Vec<DialerSlot> = lock(&i.state).dialers.drain().map(|(_, d)| d).collect();
        drop(dialers);
        let listener = lock(&i.listener).take();
        if let Some(l) = listener {
            l.shutdown().await;
        }
        for t in lock(&i.background).drain(..) {
            t.abort();
        }
        let mut conns = std::mem::take(&mut *lock(&i.conns));
        conns.abort_all();
        while conns.join_next().await.is_some() {}
    }

    /// The store: favorites, collections, history, settings, reports (synchronous).
    pub fn store(&self) -> &Arc<Store> {
        &self.inner.store
    }

    /// Run a store operation on the blocking pool.
    pub async fn blocking<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Store) -> Result<T> + Send + 'static,
    {
        let s = self.inner.store.clone();
        blocking_on(move || f(&s)).await
    }

    pub fn device_id(&self) -> DeviceId {
        self.inner.device
    }

    /// Short code shown during setup on this device (TXT `c`).
    pub fn short_code(&self) -> String {
        self.inner.short_code.clone()
    }

    /// Port the listener is bound to now (`None` while the gate is closed).
    pub fn listen_port(&self) -> Option<u16> {
        // After `shutdown` the listener task is gone and can no longer clear the port it last
        // published.
        if lock(&self.inner.state).shut {
            return None;
        }
        *self.inner.port.borrow()
    }

    /// Wait until the listener is bound (or `timeout`); returns the port.
    pub async fn wait_listening(&self, timeout: Duration) -> Option<u16> {
        if lock(&self.inner.state).shut {
            return None;
        }
        let mut rx = self.inner.port.clone();
        let r = tokio::time::timeout(timeout, rx.wait_for(|p| p.is_some()))
            .await
            .ok()?
            .ok()
            .and_then(|p| *p);
        r
    }

    /// What to advertise over Bonjour; `None` while the gate is closed (no Wi-Fi, paused,
    /// removed, background) so nothing is advertised then.
    pub fn discovery_info(&self) -> Option<DiscoveryInfo> {
        let i = &self.inner;
        if !i.gate.is_allowed() {
            return None;
        }
        let port = (*i.port.borrow())?;
        let mut txt = vec![
            ("v".to_string(), PROTOCOL_VERSION.to_string()),
            ("k".to_string(), kind_code(i.device_kind).to_string()),
            (
                "n".to_string(),
                advertised_name(i.device_kind, lock(&i.model_name).as_deref()),
            ),
            ("c".to_string(), i.short_code.clone()),
            // Accepts nearby invites (`Preamble::Invite`).
            ("i".to_string(), "1".to_string()),
        ];
        // Takes "Ask to join" requests (`Preamble::AskJoin`): only while in a group.
        if i.takes_join_requests() {
            txt.push(("j".to_string(), "1".to_string()));
        }
        if !lock(&i.state).removed {
            if let Ok(Some(tag)) = i.group.discovery_tag(day_number(wall_ms())) {
                txt.push(("g".to_string(), tag));
            }
        }
        if i.in_shared() {
            if let Ok(Some(tag)) = i.shared.discovery_tag(day_number(wall_ms())) {
                txt.push(("s".to_string(), tag));
            }
        }
        Some(DiscoveryInfo {
            service_type: SERVICE_TYPE.to_string(),
            instance_name: i.instance.clone(),
            port,
            txt,
        })
    }

    // ------------------------------------------------------------------ platform hooks

    /// The platform's network rule (iPhone: Wi-Fi; Mac: Wi-Fi or Ethernet). While `false` the
    /// listener is closed, nothing is dialed, sessions end cleanly and changes queue (TC40).
    /// The device model for the Bonjour advertisement ("iPhone 17"). Ignored unless it starts
    /// with the generic kind name and is short plain text. Takes effect on the next
    /// `discovery_info`.
    pub fn set_model_name(&self, model: Option<String>) {
        *lock(&self.inner.model_name) = model;
    }

    pub fn set_network_allowed(&self, allowed: bool) {
        lock(&self.inner.state).network_allowed = allowed;
        self.inner.recompute_gate();
    }

    /// App lifecycle. Phones: going to the background lets sessions finish the work in
    /// flight (no new downloads), then closes them after `background_grace`; coming back
    /// reconnects and syncs. Desktop: only "Sync now" on foreground.
    pub fn set_foreground(&self, foreground: bool) {
        let i = self.inner.clone();
        if i.profile == Profile::Desktop {
            lock(&i.state).foreground = foreground;
            if foreground {
                self.sync_now();
            }
            return;
        }
        if foreground {
            {
                let mut st = lock(&i.state);
                st.foreground = true;
                st.background_closed = false;
                st.background_epoch += 1;
            }
            i.recompute_gate();
            self.sync_now();
            return;
        }
        let epoch = {
            let mut st = lock(&i.state);
            st.foreground = false;
            st.background_epoch += 1;
            st.background_epoch
        };
        // No new connections from now on; running sessions finish their work.
        i.recompute_gate();
        i.hub.wind_down();
        let grace = i.tuning.background_grace;
        let weak = Arc::downgrade(&i);
        let t = tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let Some(i) = weak.upgrade() else { return };
            {
                let mut st = lock(&i.state);
                if st.foreground || st.background_epoch != epoch {
                    return;
                }
                st.background_closed = true;
            }
            i.recompute_gate();
        });
        lock(&i.background).push(t);
    }

    /// Pause or resume sync (setting `sync_paused`, persisted).
    pub fn set_sync_paused(&self, paused: bool) -> Result<()> {
        let mut s = self.inner.store.settings()?;
        s.sync_paused = paused;
        self.inner.store.update_settings(&s)?;
        lock(&self.inner.state).paused = paused;
        self.inner.recompute_gate();
        Ok(())
    }

    /// Bonjour results (all of them, each time they change). Devices whose group tag matches
    /// ours (today ± 1 day) are dialed; others are ignored. Our own advertisement is skipped.
    pub fn peers_changed(&self, peers: Vec<DiscoveredPeer>) {
        self.inner.update_nearby(&peers);
        self.inner.dial_peers(peers);
    }
}

impl Inner {
    /// Choose whom to dial among the latest Bonjour results (again after a membership changed:
    /// a device that just joined the shared group dials its teammates at once).
    pub(crate) fn redial(self: &Arc<Self>) {
        let peers = lock(&self.invites).peers.clone();
        self.dial_peers(peers);
    }

    pub(crate) fn dial_peers(self: &Arc<Self>, peers: Vec<DiscoveredPeer>) {
        let all = peers.clone();
        use crate::layer::Layer;
        let i = self;
        let removed = lock(&i.state).removed;
        let in_group = matches!(i.group.config(), Ok(Some(_))) && !removed;
        let in_shared = i.in_shared();
        let today = day_number(wall_ms());
        let mut wanted: HashMap<String, (Vec<Endpoint>, Layer)> = HashMap::new();
        for p in peers {
            if p.instance_name.as_deref() == Some(i.instance.as_str()) {
                continue;
            }
            let mine = in_group
                && p.group_tag
                    .as_deref()
                    .is_some_and(|t| matches!(i.group.tag_matches(t, today), Ok(true)));
            // One of my devices syncs over My devices only; a teammate over the shared group.
            let teammate = !mine
                && in_shared
                && p.shared_tag
                    .as_deref()
                    .is_some_and(|t| matches!(i.shared.tag_matches(t, today), Ok(true)));
            let layer = match (mine, teammate) {
                (true, _) => Layer::Personal,
                (false, true) => Layer::Shared,
                _ => continue,
            };
            let Ok(ep) = Endpoint::new(p.host.trim_end_matches('.'), p.port) else {
                continue;
            };
            let inst = p.instance_name.clone().unwrap_or_else(|| ep.to_string());
            let key = match layer {
                Layer::Personal => format!("mdns:{inst}"),
                Layer::Shared => format!("smdns:{inst}"),
            };
            let entry = wanted.entry(key).or_insert_with(|| (Vec::new(), layer));
            if !entry.0.contains(&ep) {
                entry.0.push(ep);
            }
        }
        let stale: Vec<String> = lock(&i.state)
            .dialers
            .keys()
            .filter(|k| {
                (k.starts_with("mdns:") || k.starts_with("smdns:")) && !wanted.contains_key(*k)
            })
            .cloned()
            .collect();
        for k in stale {
            i.remove_dialer(&k);
        }
        for (k, (eps, layer)) in wanted {
            i.set_dialer(k, eps, layer);
        }
        i.move_peers(&all, today);
    }
}

impl Node {
    /// Dial a fixed address (manual entry, CLI `--peer`, tests) in addition to Bonjour.
    pub fn add_static_peer(&self, endpoint: &str) -> Result<()> {
        let ep: Endpoint = endpoint.parse()?;
        self.inner.add_static(ep)
    }

    /// Stop dialing a fixed address.
    pub fn remove_static_peer(&self, endpoint: &str) -> Result<()> {
        let ep: Endpoint = endpoint.parse()?;
        let mut list = self.inner.static_peers()?;
        list.retain(|e| *e != ep.to_string());
        self.inner
            .store
            .set_setting(SETTING_STATIC_PEERS, &serde_json::Value::from(list))?;
        self.inner.remove_dialer(&format!("static:{ep}"));
        Ok(())
    }

    /// What the activity log says about this device's network and groups:
    /// "address=<IPv4|unknown> my_devices=<none|fingerprint (n devices[, removed])> shared=…".
    /// Two devices of one group show the same fingerprint; it is not the group id.
    pub fn net_summary(&self) -> String {
        self.inner.net_summary()
    }

    /// Fixed addresses this node dials (persisted; includes the member it joined through).
    pub fn static_peers(&self) -> Result<Vec<String>> {
        self.inner.static_peers()
    }

    /// "Sync now": send pending changes, retry downloads, redial unreachable peers at once.
    pub fn sync_now(&self) {
        let i = &self.inner;
        i.hub.wake_local();
        i.hub.wake_assets();
        i.kick.send_modify(|k| *k += 1);
        for d in lock(&i.state).dialers.values() {
            d.dialer.set_endpoints(d.endpoints.clone());
        }
    }

    /// Another process changed the library (CLI): wake the sessions.
    pub fn notify_local_change(&self) {
        self.inner.hub.wake_local();
    }

    /// Another process changed the membership log (CLI `lp remove` while `lp serve` runs):
    /// push it into the running sessions.
    pub fn notify_membership_changed(&self) {
        use lp_model::EventSink;
        self.inner.hub.emit(lp_model::CoreEvent::MembersChanged);
    }

    /// Download policy inputs changed (auto-download threshold setting): re-check wanted files.
    pub fn notify_assets_changed(&self) {
        self.inner.hub.wake_assets();
    }

    // ------------------------------------------------------------------ files

    /// Make a favorite's file available here (open on a phone, "Download"): requests it and
    /// wakes the sessions. Returns the current local state; watch `TransferProgress` /
    /// `TransferFinished` for completion.
    pub fn ensure_local(&self, favorite: &RecordId) -> Result<LocalState> {
        let st = self.inner.store.local_state(favorite)?;
        if matches!(st, LocalState::Local | LocalState::None) {
            return Ok(st);
        }
        self.inner.store.request_download(favorite)?;
        self.inner.hub.wake_assets();
        Ok(st)
    }

    /// Keep a favorite's file on this device (and download it now).
    pub fn set_keep_offline(&self, favorite: &RecordId, keep: bool) -> Result<()> {
        self.inner.store.set_keep_offline(favorite, keep)?;
        if keep {
            self.inner.hub.wake_assets();
        }
        Ok(())
    }

    // ------------------------------------------------------------------ group

    /// Create a group with this device as founder. Argon2id runs on the blocking pool.
    pub async fn create_group(&self, password: &str) -> Result<()> {
        self.create_team(password, None).await
    }

    /// [`Node::create_group`] with the name teammates will see for this person ("Anna").
    pub async fn create_team(&self, password: &str, person_name: Option<&str>) -> Result<()> {
        self.create_inner(password, person_name, false).await
    }

    pub(crate) async fn create_inner(
        &self,
        password: &str,
        person_name: Option<&str>,
        auto: bool,
    ) -> Result<()> {
        let i = self.inner.clone();
        let pw = password.to_string();
        let removed = lock(&i.state).removed;
        let (store, group, kind, kdf) = (
            i.store.clone(),
            i.group.clone(),
            i.device_kind,
            i.tuning.kdf,
        );
        let created = blocking_on(move || {
            lp_crypto::check_password_rules(&pw)?;
            if group.config()?.is_some() {
                if !removed {
                    return Err(CoreError::Invalid(
                        "this device is already in a group".into(),
                    ));
                }
                group.clear_group()?;
            }
            if !store.membership_log()?.is_empty() {
                store.clear_membership_log()?;
            }
            let (cfg, entry) = group.create_group_full(
                &pw,
                &store.device_name(),
                kind,
                store.now_hlc(),
                kdf,
                auto,
            )?;
            store.append_members(&[entry])?;
            store.set_setting(SETTING_PW_RECOMMENDED, &serde_json::Value::from(false))?;
            Ok(cfg.group_id)
        })
        .await?;
        i.set_removed(false)?;
        i.entered_group(created)?;
        if let Some(n) = person_name {
            if has_visible_char(n) {
                self.set_person_name(n)?;
            }
        }
        Ok(())
    }

    /// Join the group of the member at `endpoint` (`host:port`) with the group password.
    /// On success the configuration, membership log and password are stored and syncing with
    /// that member starts at once (it is added as a static peer; Bonjour finds the others).
    pub async fn join(&self, endpoint: &str, password: &str) -> Result<JoinResult> {
        self.join_as(endpoint, password, JoinChoice::NewPerson { name: None })
            .await
    }

    /// [`Node::join`] as a new person or as another device of the admitter's person (with
    /// the code that device shows under "Add my device"). Fails with `WrongDeviceCode` if
    /// the code is wrong or expired.
    pub async fn join_as(
        &self,
        endpoint: &str,
        password: &str,
        choice: JoinChoice,
    ) -> Result<JoinResult> {
        self.join_inner(endpoint, Some(password), None, choice)
            .await
    }

    /// Join through the member at `endpoint` with the one-time invite it shows (QR code or
    /// typed): no password. The invite decides whether this device becomes that person's
    /// device or a new person; `name` is used for a new person. Fails with `WrongDeviceCode`
    /// if the code is wrong or expired.
    pub async fn join_with_invite(
        &self,
        endpoint: &str,
        code: &str,
        name: Option<String>,
    ) -> Result<JoinResult> {
        self.join_inner(endpoint, None, Some(code), JoinChoice::NewPerson { name })
            .await
    }

    async fn join_inner(
        &self,
        endpoint: &str,
        password: Option<&str>,
        invite: Option<&str>,
        choice: JoinChoice,
    ) -> Result<JoinResult> {
        let i = self.inner.clone();
        let removed = lock(&i.state).removed;
        // Becoming another person's device takes this one out of its own My devices; as one of
        // that person's devices, my other devices come along (`merge.rs`). Joining a shared
        // group as a new person keeps them (1.1).
        if !lock(&i.state).network_allowed {
            return Err(CoreError::NetworkNotAllowed);
        }
        let ep: Endpoint = endpoint.parse()?;
        let conn = dial_endpoint(&ep, i.tuning.connect_timeout, &SocketOptions::default()).await?;
        let (tx, rx, _) = conn.into_parts();
        let tap = i.tuning.frame_tap.clone();
        let mut tx = TapTx {
            inner: tx,
            tap: tap.clone(),
            peer: None,
        };
        let mut rx = TapRx {
            inner: rx,
            tap,
            peer: None,
        };
        tx.send(Preamble::Join.encode()).await?;
        let name = i.store.device_name();
        let out = tokio::time::timeout(
            i.tuning.join_timeout,
            lp_crypto::join(
                &mut tx,
                &mut rx,
                match (password, invite) {
                    (_, Some(code)) => lp_crypto::JoinSecret::Invite(code),
                    (Some(pw), None) => lp_crypto::JoinSecret::Password(pw),
                    (None, None) => return Err(CoreError::Invalid("no password or code".into())),
                },
                &i.identity,
                &name,
                i.device_kind,
                match &choice {
                    JoinChoice::NewPerson { .. } => JoinAs::NewPerson,
                    JoinChoice::MyDevice { code } => JoinAs::MyDevice { code: code.clone() },
                },
                Some(i.person_for_shared_join()),
            ),
        )
        .await
        .map_err(|_| CoreError::Timeout)??;
        drop((tx, rx));
        if out.shared {
            // A new person in the admitter's shared group: my whole person moves there; My
            // devices stay as they are.
            i.enter_shared_by_join(&out.config, &out.log).await?;
            if let JoinChoice::NewPerson { name: Some(n) } = &choice {
                // A name with nothing visible is no name (set_person_name would refuse it
                // after the join already worked).
                if has_visible_char(n) {
                    self.set_person_name(n)?;
                }
            }
            i.add_static_shared(ep)?;
            return Ok(JoinResult {
                admitter_name: out.admitter_name.clone(),
                members: self.group_state()?.members,
            });
        }
        // Joined the group this device is already in (an admitter hands a current member its
        // existing entry back, whatever code it gave): nothing to do, as before 1.3.
        if !removed
            && i
                .group
                .config()?
                .is_some_and(|c| c.group_id == out.config.group_id)
        {
            return Err(CoreError::Invalid(
                "this device is already in a group".into(),
            ));
        }
        // Someone's device now (or 1.0 admitter): leave my own groups first. As that person's
        // own device, my other devices come along (`merge.rs`) instead of being left: no sign
        // out then. As a new person (a 1.0 family join) they stay behind.
        let as_my_device = membership::derive(&out.log)
            .person_of(&i.device)
            .is_some_and(|p| p != i.device);
        let carry = if as_my_device { i.merge_source()? } else { None };
        if i.group.config()?.is_some() && !removed {
            // From here on this device is leaving (as in `leave_group`): my person's shared
            // group must not come back from my other devices, nor be told "my person left".
            lock(&i.state).leaving = true;
            if let Err(e) = i.leave_shared_moving(carry.is_some()).await {
                lock(&i.state).leaving = false;
                return Err(e);
            }
            if carry.is_none() {
                i.sign_out().await?;
            }
            i.forget_group()?;
        }
        let (store, group, pw) = (
            i.store.clone(),
            i.group.clone(),
            password.map(str::to_string),
        );
        let admitter_name = out.admitter_name.clone();
        let joined_id = blocking_on(move || {
            if group.config()?.is_some() {
                group.clear_group()?;
            }
            if !store.membership_log()?.is_empty() {
                store.clear_membership_log()?;
            }
            match pw.filter(|_| !out.invited) {
                Some(pw) => group.store_joined(&out.config, &pw)?,
                None => group.store_config_only(&out.config)?,
            }
            store.append_members(&out.log)?;
            Ok(out.config.group_id)
        })
        .await?;
        i.set_removed(false)?;
        i.entered_group(joined_id)?;
        if let JoinChoice::NewPerson { name: Some(n) } = &choice {
            // Only a new person names itself (an invite may have made us someone's device).
            let log = i.store.membership_log()?;
            let new_person = membership::derive(&log).person_of(&i.device) == Some(i.device);
            if new_person && has_visible_char(n) {
                self.set_person_name(n)?;
            }
        }
        // Remembered, so the device reconnects after a restart even without Bonjour.
        i.add_static(ep)?;
        if let Some(carry) = carry {
            i.finish_merge(carry, None);
        }
        let members = self.group_state()?.members;
        Ok(JoinResult {
            admitter_name,
            members,
        })
    }

    /// Remove another of my devices (signed `Remove` entry in My devices and the shared group).
    /// Connected members learn it at once (the running sessions push the log); the removed
    /// device is told and stops syncing; it keeps its data. Afterwards a password change is
    /// recommended (TC18, TC26, TC33). A teammate's device is refused (`Invalid`): teammates
    /// are removed only as a whole person ([`Node::remove_person`]).
    pub fn remove_member(&self, device: &DeviceId) -> Result<()> {
        use crate::layer::Layer;
        let i = &self.inner;
        if *device == i.device {
            return Err(CoreError::Invalid("cannot remove this device".into()));
        }
        let in_p = i.group.config()?.is_some()
            && !lock(&i.state).removed
            && membership::is_member(&i.store.membership_log()?, device);
        let in_s = i.in_shared() && membership::is_member(&i.store.shared_log()?, device);
        if !in_p && !in_s {
            if i.group.config()?.is_none() && i.shared.config()?.is_none() {
                return Err(CoreError::NoGroup);
            }
            // Removed from My devices and in no shared group: this device is no member of
            // anything it could remove from (as `change_password` says).
            if lock(&i.state).removed && !i.in_shared() {
                return Err(CoreError::NotMember);
            }
            return Err(CoreError::NotFound(format!("member {device}")));
        }
        // Teammates are removed only as a whole person (`remove_person`, owner 28 Nov 2026):
        // a device of another person in the shared group is never removed on its own.
        if in_s && !in_p {
            let st = membership::derive(&i.store.shared_log()?);
            if st.person_of(device).is_some_and(|p| p != i.my_person_id()) {
                return Err(CoreError::Invalid(
                    "a teammate's device: remove the whole person".into(),
                ));
            }
        }
        // One of my devices leaves My devices, and with it the shared group.
        if in_p {
            i.remove_in(Layer::Personal, device)?;
        }
        if in_s {
            i.remove_in(Layer::Shared, device)?;
        }
        Ok(())
    }

    /// Change the group password: new salt, verifier and group secret, epoch + 1. Members get
    /// the new configuration through their sessions; a removed device, knowing only the old
    /// password, can no longer join (TC33).
    pub async fn change_password(&self, new_password: &str) -> Result<()> {
        let i = self.inner.clone();
        if lock(&i.state).removed {
            return Err(CoreError::NotMember);
        }
        let (store, group, pw) = (i.store.clone(), i.group.clone(), new_password.to_string());
        blocking_on(move || {
            let (_cfg, entry) = group.change_password(&pw, store.now_hlc())?;
            store.set_setting(SETTING_PW_RECOMMENDED, &serde_json::Value::from(false))?;
            let log = store.membership_log()?;
            let ok = membership::accept_members(&log, std::slice::from_ref(&entry));
            store.append_members(&ok)?;
            Ok(())
        })
        .await
    }

    /// The password as typed on this device ("Show password"), if known for the current epoch.
    pub fn reveal_password(&self) -> Result<Option<String>> {
        // A group made by a nearby invite has a random password nobody is shown (§3.5), as
        // `GroupState::password_known` already says.
        if self.inner.group.config()?.is_some_and(|c| c.auto) {
            return Ok(None);
        }
        Ok(self.inner.group.stored_password()?.map(|p| p.to_string()))
    }

    /// Download a file that was copied on another of this person's devices (a tap in
    /// History). Progress arrives as transfer events; the copy expires after the setting.
    pub fn download_clip(&self, id: &RecordId) -> Result<()> {
        self.inner.store.download_clip(id)?;
        self.inner.hub.wake_assets();
        Ok(())
    }

    /// On a phone opening: the clip just copied on one of this person's computers to put on
    /// the clipboard (`lp_store::desktop_clip`). A file that must be downloaded first is
    /// requested and the transfers are woken, as for a Download tap.
    pub fn desktop_clip_for_clipboard(&self) -> Result<Option<lp_store::DesktopClipPick>> {
        let p = self.inner.store.desktop_clip_for_clipboard()?;
        if matches!(
            p.as_ref().map(|p| &p.action),
            Some(lp_store::DesktopClipAction::Downloading)
        ) {
            self.inner.hub.wake_assets();
        }
        Ok(p)
    }

    /// On a computer, when History changes: the text just copied on one of this person's
    /// phones to put on the clipboard (`lp_store::phone_clip`), already remembered as applied.
    pub fn take_phone_clip_for_clipboard(
        &self,
        local_change_ms: Option<u64>,
    ) -> Result<Option<lp_store::HistoryClip>> {
        Ok(self
            .inner
            .store
            .take_phone_clip_for_clipboard(local_change_ms)?)
    }

    /// Leave the group on this device only: a signed self-removal (pushed to connected
    /// members, so teammates see this device removed), then the group is forgotten and the
    /// library kept. This device can then create or join a group again. Members that were not
    /// connected keep showing it as away until they remove it.
    pub async fn leave_group(&self) -> Result<()> {
        let i = self.inner.clone();
        if i.group.config()?.is_none() {
            if i.shared.config()?.is_some() {
                // No other device of mine: leaving is leaving the shared group.
                return i.leave_shared_device().await;
            }
            return Err(CoreError::NoGroup);
        }
        // From here on this device is leaving: shared-group state from my other devices is not
        // adopted any more (it could bring back the group it is leaving).
        lock(&i.state).leaving = true;
        // This device alone leaves the shared group too; my other devices stay in it.
        if let Err(e) = i.leave_shared_device().await {
            lock(&i.state).leaving = false;
            return Err(e);
        }
        // Emits MembersChanged: every running session pushes the removal.
        i.sign_out().await?;
        i.forget_group()?;
        Ok(())
    }

    /// Leave the shared group with all of my devices (any of them can); they stay linked as
    /// My devices and keep syncing everything with each other.
    pub async fn leave_shared(&self) -> Result<()> {
        self.inner.leave_shared_person().await
    }

    /// Remove every device of a teammate (person id from [`MemberInfo::person`]); the only way
    /// to remove a teammate. To take this device out, use [`Node::leave_group`]; another of
    /// your own devices can be removed one by one with [`Node::remove_member`].
    pub fn remove_person(&self, person: &DeviceId) -> Result<usize> {
        let i = &self.inner;
        if *person == i.my_person_id() {
            return Err(CoreError::Invalid(
                "that is you: remove your devices one by one or leave".into(),
            ));
        }
        let log = i.store.shared_log()?;
        let st = membership::derive(&log);
        let devices: Vec<DeviceId> = st
            .members
            .iter()
            .filter(|m| !m.removed && m.person == *person)
            .map(|m| m.device)
            .collect();
        if devices.is_empty() || !i.in_shared() {
            return Err(CoreError::NotFound(format!("person {person}")));
        }
        // All of the person's removals in one append: signed one by one, a device of theirs
        // that hears only the first ones while still a member puts its removed devices back
        // (it keeps every device of its person in the group), and they stay in.
        i.remove_all_in(crate::layer::Layer::Shared, &devices)?;
        Ok(devices.len())
    }

    /// Set the name teammates see for this device's person (signed `PersonName`).
    pub fn set_person_name(&self, name: &str) -> Result<()> {
        use crate::layer::Layer;
        // Checked before `sanitize_name`, which turns an empty name into "Device" (as in
        // `rename_this_device`); the error is the one this call already gives a refused name.
        if !has_visible_char(name) {
            return Err(CoreError::Invalid("name not accepted".into()));
        }
        let name = lp_crypto::join::sanitize_name(name);
        let i = &self.inner;
        let removed = lock(&i.state).removed;
        let in_p = i.group.config()?.is_some() && !removed;
        let in_s = i.in_shared();
        if !in_p && !in_s {
            // A removed device keeps its group (data kept) but may not sign in it.
            if removed && i.group.config()?.is_some() {
                return Err(CoreError::NotMember);
            }
            return Err(CoreError::NoGroup);
        }
        let person = i.my_person_id();
        let mut any = false;
        // Written in both: my devices and my teammates see the name.
        for layer in [Layer::Personal, Layer::Shared] {
            if (layer == Layer::Personal && !in_p) || (layer == Layer::Shared && !in_s) {
                continue;
            }
            let log = i.log_of(layer)?;
            if !membership::is_member(&log, &i.device) {
                continue;
            }
            let e = sign_entry(
                &i.identity,
                MemberOp::PersonName {
                    person,
                    name: name.clone(),
                },
                i.store.now_hlc(),
            );
            let ok = membership::accept_members(&log, std::slice::from_ref(&e));
            if !ok.is_empty() {
                i.append_to(layer, &ok)?;
                any = true;
            }
        }
        if !any {
            return Err(CoreError::Invalid("name not accepted".into()));
        }
        Ok(())
    }

    /// Issue a one-time "Add my device" code (valid [`DEVICE_CODE_TTL`], replaces any earlier
    /// one). A device that joins through this device with the code becomes one of this
    /// person's devices and receives their private favorites. Formatted `XXXX-XXXX`.
    pub fn new_device_code(&self) -> Result<String> {
        Ok(self.new_invite(true)?.code)
    }

    /// Issue a one-time invite (valid [`DEVICE_CODE_TTL`], single use, replaces any earlier
    /// one). `my_device`: the joiner becomes another device of this person ("Add my device");
    /// otherwise a new person ("Invite family"). The joiner needs only the code (QR or typed)
    /// and must join through this device.
    pub fn new_invite(&self, my_device: bool) -> Result<Invite> {
        let i = &self.inner;
        if my_device {
            // Adding a device of mine needs My devices (a device that only joined a shared
            // group gets them now; its person stays the same).
            i.ensure_personal_now()?;
        } else if i.group.config()?.is_none() && !i.in_shared() {
            return Err(CoreError::NoGroup);
        }
        let raw: String = (0..8)
            .map(|_| {
                let n = rand::random::<u32>() as usize % DEVICE_CODE_ALPHABET.len();
                DEVICE_CODE_ALPHABET[n] as char
            })
            .collect();
        *lock(&i.device_code) = Some(DeviceCode {
            code: raw.clone(),
            my_device,
            expires: std::time::Instant::now() + DEVICE_CODE_TTL,
            wrong_tries: 0,
            claimed: false,
        });
        Ok(Invite {
            code: format!("{}-{}", &raw[..4], &raw[4..]),
            my_device,
            expires_ms: wall_ms() + DEVICE_CODE_TTL.as_millis() as u64,
        })
    }

    /// Withdraw the "Add my device" code.
    pub fn cancel_device_code(&self) {
        *lock(&self.inner.device_code) = None;
    }

    /// Rename this device. The name is this device's alone: it is stored here and signed
    /// (`Rename`) in each group this device is a member of, so every other device shows it.
    /// No other device can change it (`docs/protocol.md` §5, rule 4).
    pub fn rename_this_device(&self, name: &str) -> Result<()> {
        // Checked before `sanitize_name`, which turns an empty name into "Device".
        let visible: String = name
            .chars()
            .filter(|c| !c.is_control())
            .take(lp_crypto::join::MAX_DEVICE_NAME_CHARS)
            .collect();
        if visible.trim().is_empty() {
            return Err(CoreError::Invalid("empty device name".into()));
        }
        let name = lp_crypto::join::sanitize_name(name);
        let i = &self.inner;
        i.store.set_device_name(&name)?;
        i.keep_own_name()?;
        Ok(())
    }
}

impl Inner {
    /// Sign a removal of `device` in one membership. In groups with a random password the
    /// password and group secret change at once (the removed device cannot come back with
    /// what it kept); otherwise My devices recommend changing it.
    pub(crate) fn remove_in(
        self: &Arc<Self>,
        layer: crate::layer::Layer,
        device: &DeviceId,
    ) -> Result<()> {
        self.remove_all_in(layer, std::slice::from_ref(device))
    }

    /// Sign `Remove` for each of `devices` that is a current member of `layer` and append them
    /// together (one change: sessions push them in the same log).
    pub(crate) fn remove_all_in(
        self: &Arc<Self>,
        layer: crate::layer::Layer,
        devices: &[DeviceId],
    ) -> Result<()> {
        let log = self.log_of(layer)?;
        let mut t = self.store.now_hlc();
        let mut entries = Vec::new();
        for d in devices.iter().filter(|d| membership::is_member(&log, d)) {
            entries.push(sign_entry(
                &self.identity,
                MemberOp::Remove { device: *d },
                t,
            ));
            t = lp_model::Hlc(t.0 + 1);
        }
        if entries.is_empty() {
            return Ok(());
        }
        let ok = membership::accept_members(&log, &entries);
        if ok.len() != entries.len() {
            return Err(CoreError::Invalid("removal not accepted".into()));
        }
        let auto = self.mgr(layer).config()?.is_some_and(|c| c.auto);
        if !auto && layer == crate::layer::Layer::Personal {
            self.store
                .set_setting(SETTING_PW_RECOMMENDED, &serde_json::Value::from(true))?;
        }
        // Emits MembersChanged: every running session pushes the new log.
        self.append_to(layer, &ok)?;
        if auto {
            let me = self.clone();
            if let Ok(h) = tokio::runtime::Handle::try_current() {
                h.spawn(async move {
                    if let Err(e) = me.rotate_now(layer).await {
                        tracing::warn!(error = %e, "automatic password change failed");
                    }
                });
            }
        }
        Ok(())
    }

    /// Sign this device's own name (`Rename`, from the store) in every group whose log lists
    /// it as a current member under another name. Returns whether anything was signed.
    /// Idempotent: nothing is written while the logs already show the name.
    pub(crate) fn keep_own_name(&self) -> Result<bool> {
        use crate::layer::Layer;
        let name = self.store.device_name();
        let mut any = false;
        for layer in [Layer::Personal, Layer::Shared] {
            if self.mgr(layer).config()?.is_none()
                || (layer == Layer::Personal && lock(&self.state).removed)
            {
                continue;
            }
            let log = self.log_of(layer)?;
            match membership::derive(&log).member(&self.device) {
                Some(m) if !m.removed && m.name != name => {}
                _ => continue,
            }
            let e = sign_entry(
                &self.identity,
                MemberOp::Rename {
                    device: self.device,
                    name: name.clone(),
                },
                self.store.now_hlc(),
            );
            let ok = membership::accept_members(&log, std::slice::from_ref(&e));
            if !ok.is_empty() {
                self.append_to(layer, &ok)?;
                any = true;
            }
        }
        Ok(any)
    }

    /// This device is now in group `group_id` (created or joined here). If it was in a
    /// different group before, nothing it holds stays shared: Team collections from the old
    /// group must never reach the new one.
    pub(crate) fn entered_group(&self, group_id: [u8; 16]) -> Result<()> {
        let new_hex = lp_model::bytes::to_hex(&group_id);
        let previous = self
            .store
            .get_setting(SETTING_LAST_GROUP)?
            .and_then(|v| v.as_str().map(str::to_string));
        if previous.is_some_and(|p| p != new_hex) {
            let me = self.store.my_person()?;
            let n = self.store.reset_sharing(me)?;
            tracing::info!(changed = n, "joined another group: everything is Only me");
        }
        self.store
            .set_setting(SETTING_LAST_GROUP, &serde_json::Value::from(new_hex))?;
        Ok(())
    }

    /// Drop the group configuration, log, connections and remembered addresses; the library
    /// stays. Afterwards the device is in no group (not "removed").
    pub(crate) fn forget_group(&self) -> Result<()> {
        let dialers = {
            let mut st = lock(&self.state);
            st.leaving = false;
            for s in st.sessions.values() {
                s.cancel.cancel();
            }
            std::mem::take(&mut st.dialers)
        };
        drop(dialers);
        self.group.clear_group()?;
        self.store.clear_membership_log()?;
        // Whom to tell where my devices went no longer matters: this device left that group.
        self.clear_moved();
        self.store.set_setting(
            SETTING_STATIC_PEERS,
            &serde_json::Value::from(Vec::<String>::new()),
        )?;
        self.set_removed(false)?;
        self.hub.emit(lp_model::CoreEvent::MembersChanged);
        Ok(())
    }

    /// Check a code a joiner presented: valid, unexpired codes are used up; wrong ones count
    /// towards withdrawing the code.
    pub(crate) fn check_device_code(&self, presented: &str) -> bool {
        let mut g = lock(&self.device_code);
        let Some(dc) = g.as_mut() else { return false };
        if !dc.my_device {
            return false;
        }
        if std::time::Instant::now() >= dc.expires {
            *g = None;
            return false;
        }
        // An invite join with this code is running: it is that join's (not a wrong try).
        if dc.claimed {
            return false;
        }
        let ok: bool = subtle_eq(normalize_code(presented).as_bytes(), dc.code.as_bytes());
        if ok {
            *g = None;
            return true;
        }
        dc.wrong_tries += 1;
        if dc.wrong_tries >= DEVICE_CODE_MAX_TRIES {
            *g = None;
        }
        false
    }

    /// The invite this device shows right now (claimed or not).
    #[cfg(test)]
    pub(crate) fn current_invite(&self) -> Option<lp_crypto::InviteSecret> {
        self.shown_invite(false)
    }

    /// The invite this device shows right now, claimed for one invite join: until that join
    /// ends ([`Inner::invite_result`], [`Inner::release_invite`]) every other join with the
    /// code is refused, so a one-time code admits one device even when two try it at once.
    pub(crate) fn claim_invite(&self) -> Option<lp_crypto::InviteSecret> {
        self.shown_invite(true)
    }

    fn shown_invite(&self, claim: bool) -> Option<lp_crypto::InviteSecret> {
        let mut g = lock(&self.device_code);
        let dc = g.as_mut()?;
        if std::time::Instant::now() >= dc.expires {
            *g = None;
            return None;
        }
        if claim {
            if dc.claimed {
                return None;
            }
            dc.claimed = true;
        }
        Some(lp_crypto::InviteSecret {
            code: dc.code.clone(),
            my_device: dc.my_device,
        })
    }

    /// An invite join finished: used up on success, counted (and withdrawn) on a wrong code.
    pub(crate) fn invite_result(&self, ok: bool) {
        let mut g = lock(&self.device_code);
        if ok {
            *g = None;
        } else if let Some(dc) = g.as_mut() {
            dc.claimed = false;
            dc.wrong_tries += 1;
            if dc.wrong_tries >= DEVICE_CODE_MAX_TRIES {
                *g = None;
            }
        }
    }

    /// An invite join that claimed `code` ended without using it up (it went away, timed out,
    /// failed): the code works again, unless a new one replaced it.
    pub(crate) fn release_invite(&self, code: &str) {
        if let Some(dc) = lock(&self.device_code).as_mut() {
            if dc.code == code {
                dc.claimed = false;
            }
        }
    }

    /// Recompute the effective gate from the network rule, pause, removal and lifecycle.
    pub(crate) fn recompute_gate(&self) {
        let (allowed, sessions) = {
            let st = lock(&self.state);
            // A removed device keeps listening and advertising (without a group tag) so it
            // can be invited again; it neither dials nor accepts sync connections.
            let base = st.network_allowed && !st.paused && !st.shut;
            let desktop = self.profile == Profile::Desktop;
            (
                base && (desktop || st.foreground),
                base && (desktop || st.foreground || !st.background_closed),
            )
        };
        let was = self.gate.is_allowed();
        self.gate.set_allowed(allowed);
        self.session_gate.set_allowed(sessions);
        if allowed && !was {
            self.log_net_summary();
            self.kick.send_modify(|k| *k += 1);
        }
    }

    pub(crate) fn static_peers(&self) -> Result<Vec<String>> {
        Ok(self
            .store
            .get_setting(SETTING_STATIC_PEERS)?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect())
    }

    pub(crate) fn add_static(self: &Arc<Self>, ep: Endpoint) -> Result<()> {
        // Entered again: if that device is still in another group, say so again.
        lock(&self.state)
            .other_group
            .remove(&format!("static:{ep}"));
        let mut list = self.static_peers()?;
        if !list.contains(&ep.to_string()) {
            list.push(ep.to_string());
            self.store
                .set_setting(SETTING_STATIC_PEERS, &serde_json::Value::from(list))?;
        }
        self.set_dialer(
            format!("static:{ep}"),
            vec![ep],
            crate::layer::Layer::Personal,
        );
        Ok(())
    }

    pub(crate) fn static_shared(&self) -> Result<Vec<String>> {
        Ok(self
            .store
            .get_setting(SETTING_STATIC_SHARED)?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect())
    }

    /// Remember and dial a device of the shared group (the one an invitation came from).
    pub(crate) fn add_static_shared(self: &Arc<Self>, ep: Endpoint) -> Result<()> {
        let mut list = self.static_shared()?;
        if !list.contains(&ep.to_string()) {
            list.push(ep.to_string());
            self.store
                .set_setting(SETTING_STATIC_SHARED, &serde_json::Value::from(list))?;
        }
        self.set_dialer(
            format!("sstatic:{ep}"),
            vec![ep],
            crate::layer::Layer::Shared,
        );
        Ok(())
    }

    pub(crate) fn set_removed(&self, removed: bool) -> Result<()> {
        lock(&self.state).removed = removed;
        // In a group again: its next removal is reported. Not on `true`: a session may learn
        // the removal (and mark it here) before the one that stored it reports it.
        if !removed {
            self.hub.set_removed(false);
        }
        self.store
            .set_setting(SETTING_REMOVED, &serde_json::Value::from(removed))?;
        self.recompute_gate();
        Ok(())
    }

    /// This device was removed from the group by another member: stop syncing, keep data.
    pub(crate) fn on_removed(&self) {
        // After leaving, the last session may still report the removal: we are in no group.
        if !matches!(self.group.config(), Ok(Some(_))) {
            return;
        }
        // While leaving on purpose, the sessions that push our own Remove end with "removed".
        if lock(&self.state).leaving {
            return;
        }
        // A session ends a little after it learned the removal (it waits for the peer to
        // close, see `lp_sync::CLOSE_LINGER`): this device may have joined again meanwhile.
        if self
            .store
            .membership_log()
            .is_ok_and(|l| membership::is_member(&l, &self.device))
        {
            return;
        }
        if let Err(e) = self.set_removed(true) {
            tracing::warn!(error = %e, "cannot persist the removed state");
        }
        // A join may have stored this device's new admission between the check above and
        // `set_removed(true)` (it stores the log, then clears "removed", then adds its dialer):
        // look again, so a device that just joined again is never left marked removed.
        if self
            .store
            .membership_log()
            .is_ok_and(|l| membership::is_member(&l, &self.device))
        {
            if let Err(e) = self.set_removed(false) {
                tracing::warn!(error = %e, "cannot persist the removed state");
            }
            return;
        }
        // Removed from the group my devices were told to follow: stop telling them.
        self.clear_moved();
        // Nothing to dial any more (the device stays reachable for invites).
        let dialers = std::mem::take(&mut lock(&self.state).dialers);
        drop(dialers);
    }

    pub(crate) fn spawn_conn<F>(&self, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let mut set = lock(&self.conns);
        while set.try_join_next().is_some() {}
        set.spawn(fut);
    }
}

/// Whether a name has something to show: a join or create with a name made only of spaces or
/// control characters names no one, and `set_person_name` refuses such a name.
pub(crate) fn has_visible_char(name: &str) -> bool {
    name.chars().any(|c| !c.is_control() && !c.is_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_crypto::MemorySecretStore;
    use std::time::Instant;

    const PW: &str = "correct horse battery";

    async fn start(dir: &std::path::Path, profile: Profile) -> Node {
        let mut cfg = NodeConfig::new(
            dir,
            "Unit",
            Arc::new(MemorySecretStore::new()),
            Arc::new(lp_model::NullSink),
        );
        cfg.profile = profile;
        cfg.listen_addr = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        cfg.tuning.kdf = lp_crypto::KdfParams::INSECURE_TEST;
        cfg.tuning.maintenance_interval = None;
        Node::start(cfg).await.unwrap()
    }

    async fn founder(dir: &std::path::Path) -> Node {
        let n = start(dir, Profile::Desktop).await;
        n.create_group(PW).await.unwrap();
        n
    }

    // Case: byte strings of equal and different content and length.
    // Expected: equal only when length and every byte match.
    #[test]
    fn subtle_eq_table() {
        let rows: [(&[u8], &[u8], bool); 8] = [
            (b"", b"", true),
            (b"A", b"A", true),
            (b"ABCD2345", b"ABCD2345", true),
            (b"ABCD2345", b"ABCD2346", false),
            (b"XBCD2345", b"ABCD2345", false),
            (b"ABCD", b"ABCD2345", false),
            (b"ABCD2345", b"ABCD", false),
            (b"", b"A", false),
        ];
        for (a, b, want) in rows {
            assert_eq!(subtle_eq(a, b), want, "{a:?} vs {b:?}");
        }
    }

    // Case: device codes as people type them.
    // Expected: upper case, ASCII letters and digits only; everything else is dropped.
    #[test]
    fn normalize_code_table() {
        let rows = [
            ("ABCD-2345", "ABCD2345"),
            ("abcd-2345", "ABCD2345"),
            ("  ab cd 23 45 ", "ABCD2345"),
            ("ab_cd.23/45", "ABCD2345"),
            ("", ""),
            ("----", ""),
            ("ÀBCD", "BCD"),
            ("ＡＢ12", "12"),
            ("ab\tcd\n", "ABCD"),
        ];
        for (input, want) in rows {
            assert_eq!(normalize_code(input), want, "{input:?}");
        }
    }

    // Case: every device kind.
    // Expected: the TXT `k` code and the generic TXT `n` name in the row.
    #[test]
    fn kind_codes_and_generic_names() {
        let rows = [
            (DeviceKind::Mac, "mac", "Mac"),
            (DeviceKind::Iphone, "iphone", "iPhone"),
            (DeviceKind::Ipad, "ipad", "iPad"),
            (DeviceKind::Windows, "windows", "Windows PC"),
            (DeviceKind::Android, "android", "Android"),
            (DeviceKind::Other, "other", "Device"),
        ];
        for (k, code, name) in rows {
            assert_eq!(kind_code(k), code, "{k:?}");
            assert_eq!(generic_name(k), name, "{k:?}");
        }
    }

    // Case: short codes of 20 fresh identities, and the same identity asked twice.
    // Expected: always four ASCII digits; the same identity always gives the same code.
    #[test]
    fn short_code_is_four_digits_and_stable() {
        for _ in 0..20 {
            let id = DeviceIdentity::generate(DeviceId::random());
            let c = short_code_for(&id);
            assert_eq!(c.len(), 4, "{c}");
            assert!(c.chars().all(|ch| ch.is_ascii_digit()), "{c}");
            assert_eq!(short_code_for(&id), c);
        }
    }

    // Case: the default listen address on this machine.
    // Expected: a wildcard address (`::` when IPv6 is available, else `0.0.0.0`).
    #[test]
    fn default_listen_addr_is_a_wildcard() {
        assert!(default_listen_addr().is_unspecified());
    }

    // Case: a node started on an empty directory.
    // Expected: the Bonjour instance name is "lp-" plus 12 lowercase hex digits and is stored
    // as setting `node.instance`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn instance_name_format() {
        let dir = tempfile::tempdir().unwrap();
        let n = start(dir.path(), Profile::Desktop).await;
        let inst = n.inner.instance.clone();
        assert_eq!(inst.len(), 15, "{inst}");
        assert_eq!(&inst[..3], "lp-");
        assert!(
            inst[3..]
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)),
            "{inst}"
        );
        assert_eq!(
            n.store().get_setting(SETTING_INSTANCE).unwrap(),
            Some(serde_json::Value::from(inst))
        );
        n.shutdown().await;
    }

    // Case: 50 "Add my device" codes issued in a group.
    // Expected: each is `XXXX-XXXX` (9 characters) from the alphabet without 0/O/1/I/L, and
    // the stored code is the same without the dash, unexpired, with no wrong tries.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn device_code_format() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        for _ in 0..50 {
            let before = Instant::now();
            let code = n.new_device_code().unwrap();
            assert_eq!(code.len(), 9, "{code}");
            assert_eq!(code.as_bytes()[4], b'-', "{code}");
            let raw: String = code.chars().filter(|c| *c != '-').collect();
            assert_eq!(raw.len(), 8, "{code}");
            assert!(
                raw.bytes().all(|b| DEVICE_CODE_ALPHABET.contains(&b)),
                "{code}"
            );
            assert!(
                !raw.chars().any(|c| "01OIL".contains(c)),
                "ambiguous character in {code}"
            );
            let g = lock(&n.inner.device_code);
            let dc = g.as_ref().unwrap();
            assert_eq!(dc.code, raw);
            assert_eq!(dc.wrong_tries, 0);
            assert!(dc.expires >= before + DEVICE_CODE_TTL);
            assert!(dc.expires <= Instant::now() + DEVICE_CODE_TTL);
        }
        assert_eq!(DEVICE_CODE_TTL, Duration::from_secs(600));
        n.shutdown().await;
    }

    // Case: a device asks for an "Add my device" code without being in a group.
    // Expected: since 1.1 every device has My devices, made on demand (1.0 said NoGroup): a
    // code XXXX-XXXX is issued and stored; My devices now exists with a random password nobody
    // knows (epoch 1, auto_password, password not known) and a log of one Add of this device
    // as its own person; a made-up code is refused and the issued one accepted once.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn device_code_makes_my_devices_on_demand() {
        let dir = tempfile::tempdir().unwrap();
        let n = start(dir.path(), Profile::Desktop).await;
        let code = n.new_device_code().unwrap();
        assert_eq!((code.len(), code.as_bytes()[4]), (9, b'-'), "{code}");
        assert!(lock(&n.inner.device_code).is_some());
        let g = n.group_state().unwrap();
        assert_eq!(
            (
                g.in_group,
                g.in_shared,
                g.epoch,
                g.auto_password,
                g.password_known
            ),
            (true, false, Some(1), true, false)
        );
        let st = membership::derive(&n.inner.store.membership_log().unwrap());
        assert_eq!(
            st.members
                .iter()
                .map(|m| (m.device, m.person, m.removed))
                .collect::<Vec<_>>(),
            vec![(n.device_id(), n.device_id(), false)]
        );
        assert!(!n.inner.check_device_code("ABCD-2345"));
        assert!(n.inner.check_device_code(&code));
        assert!(!n.inner.check_device_code(&code));
        n.shutdown().await;
    }

    // Case: the issued code is presented exactly as shown, then presented again.
    // Expected: accepted once; the second time it is refused (one-time code).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn device_code_is_used_up_by_one_success() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let code = n.new_device_code().unwrap();
        assert!(n.inner.check_device_code(&code));
        assert!(!n.inner.check_device_code(&code));
        assert!(lock(&n.inner.device_code).is_none());
        n.shutdown().await;
    }

    // Case: the code typed in lower case, without the dash, with spaces.
    // Expected: accepted in each spelling (a fresh code per spelling).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn device_code_spelling_is_forgiving() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let spellings: [fn(&str) -> String; 4] = [
            |c| c.to_lowercase(),
            |c| c.replace('-', ""),
            |c| format!("  {}  ", c.replace('-', " ")),
            |c| c.chars().flat_map(|ch| [ch, ' ']).collect(),
        ];
        for (i, f) in spellings.iter().enumerate() {
            let code = n.new_device_code().unwrap();
            assert!(n.inner.check_device_code(&f(&code)), "spelling {i}");
        }
        n.shutdown().await;
    }

    // Case: four wrong codes, then the right one.
    // Expected: the four are refused (and counted), the right one is still accepted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn four_wrong_codes_leave_the_code_valid() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let code = n.new_device_code().unwrap();
        for i in 1..=4u32 {
            assert!(!n.inner.check_device_code("0000-0000"));
            assert_eq!(lock(&n.inner.device_code).as_ref().unwrap().wrong_tries, i);
        }
        assert!(n.inner.check_device_code(&code));
        n.shutdown().await;
    }

    // Case: five wrong codes, then the right one.
    // Expected: the code is withdrawn after the fifth wrong try, so the right one is refused.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn five_wrong_codes_withdraw_the_code() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let code = n.new_device_code().unwrap();
        for _ in 0..5 {
            assert!(!n.inner.check_device_code("0000-0000"));
        }
        assert!(lock(&n.inner.device_code).is_none());
        assert!(!n.inner.check_device_code(&code));
        n.shutdown().await;
    }

    // Case: wrong codes of other lengths (empty, a prefix, the code plus one character).
    // Expected: refused; each counts as one wrong try.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn codes_of_the_wrong_length_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let code = n.new_device_code().unwrap();
        assert!(!n.inner.check_device_code(""));
        assert!(!n.inner.check_device_code(&code[..4]));
        assert!(!n.inner.check_device_code(&format!("{code}2")));
        assert_eq!(lock(&n.inner.device_code).as_ref().unwrap().wrong_tries, 3);
        assert!(n.inner.check_device_code(&code));
        n.shutdown().await;
    }

    // Case: the code's time is up when it is presented.
    // Expected: refused, and the code is forgotten.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_expired_code_is_refused_and_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let code = n.new_device_code().unwrap();
        lock(&n.inner.device_code).as_mut().unwrap().expires = Instant::now();
        assert!(!n.inner.check_device_code(&code));
        assert!(lock(&n.inner.device_code).is_none());
        n.shutdown().await;
    }

    // Case: a second code is issued, then the first one is presented, then the second.
    // Expected: the first is refused (replaced), the second is accepted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_new_code_replaces_the_earlier_one() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let first = n.new_device_code().unwrap();
        let second = n.new_device_code().unwrap();
        assert_ne!(first, second);
        assert!(!n.inner.check_device_code(&first));
        assert!(n.inner.check_device_code(&second));
        n.shutdown().await;
    }

    // Case: the code is withdrawn with cancel_device_code (twice), then presented.
    // Expected: refused; cancelling with no code is harmless.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_cancelled_code_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let code = n.new_device_code().unwrap();
        n.cancel_device_code();
        n.cancel_device_code();
        assert!(!n.inner.check_device_code(&code));
        n.shutdown().await;
    }

    /// Sets the lifecycle flags and returns (accept/dial gate, running-sessions gate).
    fn gates(
        n: &Node,
        (network, paused, removed, shut, foreground, background_closed): (
            bool,
            bool,
            bool,
            bool,
            bool,
            bool,
        ),
    ) -> (bool, bool) {
        {
            let mut st = lock(&n.inner.state);
            st.network_allowed = network;
            st.paused = paused;
            st.removed = removed;
            st.shut = shut;
            st.foreground = foreground;
            st.background_closed = background_closed;
        }
        n.inner.recompute_gate();
        (n.inner.gate.is_allowed(), n.inner.session_gate.is_allowed())
    }

    // Case: every combination of network / paused / removed / shut down / foreground /
    // background-grace-over, on a desktop and on a phone.
    // Expected: with the network off, or paused or shut down, both gates are closed. Removal
    // alone does not close them (since 0f0ee15 a removed device keeps listening so it can be
    // invited again; conn.rs refuses its sync and join connections instead), so with only
    // `removed` set the gates are as if nothing blocked. Otherwise a desktop has both open
    // whatever the lifecycle; a phone has both open in the foreground, only the session gate
    // open in the background grace period, and both closed once the grace period ran out.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn gate_table() {
        for profile in [Profile::Desktop, Profile::Phone] {
            let dir = tempfile::tempdir().unwrap();
            let n = start(dir.path(), profile).await;
            // (foreground, background_closed) → (gate, session gate), nothing blocking.
            let open_rows = match profile {
                Profile::Desktop => [
                    ((true, false), (true, true)),
                    ((true, true), (true, true)),
                    ((false, false), (true, true)),
                    ((false, true), (true, true)),
                ],
                Profile::Phone => [
                    ((true, false), (true, true)),
                    ((true, true), (true, true)),
                    ((false, false), (false, true)),
                    ((false, true), (false, false)),
                ],
            };
            for ((fg, closed), want) in open_rows {
                for removed in [false, true] {
                    assert_eq!(
                        gates(&n, (true, false, removed, false, fg, closed)),
                        want,
                        "{profile:?} foreground={fg} background_closed={closed} removed={removed}"
                    );
                }
            }
            // Any blocker closes both gates, whatever the lifecycle and removal.
            for bits in 1u8..16 {
                let (no_net, paused, removed, shut) =
                    (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
                if !no_net && !paused && !shut {
                    continue; // only `removed`: covered above
                }
                for (fg, closed) in [(true, false), (true, true), (false, false), (false, true)] {
                    assert_eq!(
                        gates(&n, (!no_net, paused, removed, shut, fg, closed)),
                        (false, false),
                        "{profile:?} no_net={no_net} paused={paused} removed={removed} \
                         shut={shut} foreground={fg} background_closed={closed}"
                    );
                }
            }
            lock(&n.inner.state).shut = false;
            n.shutdown().await;
        }
    }

    // Case: the gate goes from closed to open, then is recomputed again while open.
    // Expected: the "kick" counter (which cuts reconnect delays short) goes up by exactly one
    // on the opening and not on the second recompute.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn opening_the_gate_kicks_the_dialers_once() {
        let dir = tempfile::tempdir().unwrap();
        let n = start(dir.path(), Profile::Desktop).await;
        n.set_network_allowed(false);
        let k0 = *n.inner.kick.borrow();
        n.set_network_allowed(true);
        assert_eq!(*n.inner.kick.borrow(), k0 + 1);
        n.set_network_allowed(true);
        assert_eq!(*n.inner.kick.borrow(), k0 + 1);
        n.sync_now();
        assert_eq!(*n.inner.kick.borrow(), k0 + 2, "Sync now also kicks");
        n.shutdown().await;
    }

    // ---------------------------------------------------------------- model names (TXT `n`)

    // Case: each device kind with the model the platform reported: real models, the iMac
    // exception, models of another kind, surrounding spaces, empty/blank, punctuation (a
    // possessive, a dash), non-ASCII, control characters, exactly 40 and 41 characters, wrong
    // case, and no model.
    // Expected: the row's TXT `n` value: the trimmed model when it starts with the kind's
    // generic name (or "iMac" on a Mac), is at most 40 characters and only ASCII letters,
    // digits and spaces; otherwise the generic kind name.
    #[test]
    fn advertised_name_table() {
        let forty = format!("Mac{}", "a".repeat(37));
        let forty_one = format!("Mac{}", "a".repeat(38));
        let rows: Vec<(&str, DeviceKind, Option<&str>, &str)> = vec![
            ("Mac mini", DeviceKind::Mac, Some("Mac mini"), "Mac mini"),
            (
                "MacBook Pro",
                DeviceKind::Mac,
                Some("MacBook Pro"),
                "MacBook Pro",
            ),
            ("bare kind", DeviceKind::Mac, Some("Mac"), "Mac"),
            ("iMac on a Mac", DeviceKind::Mac, Some("iMac"), "iMac"),
            ("iMac Pro", DeviceKind::Mac, Some("iMac Pro"), "iMac Pro"),
            (
                "trimmed",
                DeviceKind::Mac,
                Some("  Mac Studio \t"),
                "Mac Studio",
            ),
            ("empty", DeviceKind::Mac, Some(""), "Mac"),
            ("blank", DeviceKind::Mac, Some("   "), "Mac"),
            ("possessive", DeviceKind::Mac, Some("Mac of Wen's"), "Mac"),
            ("user name first", DeviceKind::Mac, Some("Wen's Mac"), "Mac"),
            ("dash", DeviceKind::Mac, Some("Mac-mini"), "Mac"),
            ("non-ASCII", DeviceKind::Mac, Some("Mac mini é"), "Mac"),
            ("control char", DeviceKind::Mac, Some("Mac\u{0}mini"), "Mac"),
            ("newline inside", DeviceKind::Mac, Some("Mac\nmini"), "Mac"),
            ("40 characters", DeviceKind::Mac, Some(&forty), &forty),
            ("41 characters", DeviceKind::Mac, Some(&forty_one), "Mac"),
            ("lower case", DeviceKind::Mac, Some("mac mini"), "Mac"),
            (
                "iPhone model on a Mac",
                DeviceKind::Mac,
                Some("iPhone 17"),
                "Mac",
            ),
            ("none", DeviceKind::Mac, None, "Mac"),
            (
                "iPhone 17 Pro Max",
                DeviceKind::Iphone,
                Some("iPhone 17 Pro Max"),
                "iPhone 17 Pro Max",
            ),
            (
                "iMac on an iPhone",
                DeviceKind::Iphone,
                Some("iMac"),
                "iPhone",
            ),
            (
                "iphone lower",
                DeviceKind::Iphone,
                Some("iphone 15"),
                "iPhone",
            ),
            (
                "iPad model on an iPhone",
                DeviceKind::Iphone,
                Some("iPad Air"),
                "iPhone",
            ),
            ("iPhone none", DeviceKind::Iphone, None, "iPhone"),
            (
                "iPad Air",
                DeviceKind::Ipad,
                Some("iPad Air 13"),
                "iPad Air 13",
            ),
            ("iMac on an iPad", DeviceKind::Ipad, Some("iMac"), "iPad"),
            (
                "Windows",
                DeviceKind::Windows,
                Some("Windows PC 11"),
                "Windows PC 11",
            ),
            (
                "Windows no PC",
                DeviceKind::Windows,
                Some("Windows 11"),
                "Windows PC",
            ),
            (
                "Android",
                DeviceKind::Android,
                Some("Android 15"),
                "Android 15",
            ),
            ("Other", DeviceKind::Other, Some("Device X"), "Device X"),
            ("Other none", DeviceKind::Other, None, "Device"),
        ];
        for (label, kind, model, want) in rows {
            assert_eq!(advertised_name(kind, model), want, "{label}");
        }
    }

    // Case: a node in a group sets a model, changes it, sets an invalid one, then clears it.
    // Expected: discovery_info's TXT `n` follows each call at once ("Mac mini", "MacBook Air",
    // "Mac", "Mac"); TXT `c` stays the short code.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn model_name_takes_effect_on_the_next_discovery_info() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        n.wait_listening(Duration::from_secs(5)).await.unwrap();
        let txt = |k: &str| {
            let i = n.discovery_info().expect("advertising");
            i.txt
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
        };
        for (label, model, want) in [
            ("set", Some("Mac mini"), "Mac mini"),
            ("changed", Some("MacBook Air"), "MacBook Air"),
            ("invalid", Some("Wen's MacBook"), "Mac"),
            ("cleared", None, "Mac"),
        ] {
            n.set_model_name(model.map(str::to_string));
            assert_eq!(txt("n").as_deref(), Some(want), "{label}");
            assert_eq!(txt("c"), Some(n.short_code()), "{label}");
        }
        n.shutdown().await;
    }

    // ---------------------------------------------------------------- invites

    // Case: an "Invite family" and an "Add my device" invite issued in a group.
    // Expected: each `XXXX-XXXX` from the code alphabet, with the requested my_device;
    // expires_ms is 600 000 ms after issuing (between the wall clock before and after + TTL);
    // the stored code is the same without the dash, with that my_device and no wrong tries.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn new_invite_format_and_kind() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        for my_device in [false, true] {
            let before = wall_ms();
            let inv = n.new_invite(my_device).unwrap();
            let after = wall_ms();
            assert_eq!(inv.my_device, my_device);
            assert_eq!(inv.code.len(), 9, "{inv:?}");
            assert_eq!(inv.code.as_bytes()[4], b'-');
            let raw: String = inv.code.chars().filter(|c| *c != '-').collect();
            assert!(
                raw.bytes().all(|b| DEVICE_CODE_ALPHABET.contains(&b)),
                "{inv:?}"
            );
            assert!(inv.expires_ms >= before + 600_000, "{inv:?}");
            assert!(inv.expires_ms <= after + 600_000, "{inv:?}");
            let g = lock(&n.inner.device_code);
            let dc = g.as_ref().unwrap();
            assert_eq!(
                (dc.code.as_str(), dc.my_device, dc.wrong_tries),
                (raw.as_str(), my_device, 0)
            );
        }
        n.shutdown().await;
    }

    // Case: new_invite for a new person, then for "Add my device", on a node in no group;
    // then for a new person again.
    // Expected: the new-person invite → NoGroup and nothing is stored (no group is made).
    // "Add my device" → Ok with my_device = true since 1.1 (My devices is made on demand, 1.0
    // said NoGroup), and it is the current invite; now that My devices exists the new-person
    // invite is issued too (my_device = false) and replaces it as the current invite.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn invites_need_a_group() {
        let dir = tempfile::tempdir().unwrap();
        let n = start(dir.path(), Profile::Desktop).await;
        assert_eq!(n.new_invite(false), Err(CoreError::NoGroup));
        assert!(lock(&n.inner.device_code).is_none());
        assert!(n.inner.current_invite().is_none());
        assert!(n.inner.group.config().unwrap().is_none());
        let mine = n.new_invite(true).unwrap();
        assert!(mine.my_device);
        let cur = n.inner.current_invite().unwrap();
        assert_eq!(
            (cur.code, cur.my_device),
            (mine.code.replace('-', ""), true)
        );
        assert!(n.inner.group.config().unwrap().is_some());
        let other = n.new_invite(false).unwrap();
        assert!(!other.my_device);
        let cur = n.inner.current_invite().unwrap();
        assert_eq!(
            (cur.code, cur.my_device),
            (other.code.replace('-', ""), false)
        );
        n.shutdown().await;
    }

    // Case: new_device_code, i.e. the "Add my device" code of the password join.
    // Expected: the stored invite is a my_device one; current_invite reports that code
    // normalized with my_device = true.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn new_device_code_is_a_my_device_invite() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let code = n.new_device_code().unwrap();
        let cur = n.inner.current_invite().unwrap();
        assert_eq!(cur.code, code.replace('-', ""));
        assert!(cur.my_device);
        n.shutdown().await;
    }

    // Case: an "Invite family" code presented as the code of a password join ("Another of my
    // devices"), spelled exactly as shown.
    // Expected: refused (a family invite never makes the joiner my device); the invite stays
    // issued with 0 wrong tries, so it still works as an invite.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_family_invite_is_not_a_device_code() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let inv = n.new_invite(false).unwrap();
        assert!(!n.inner.check_device_code(&inv.code));
        {
            let g = lock(&n.inner.device_code);
            let dc = g.as_ref().expect("still issued");
            assert_eq!((dc.my_device, dc.wrong_tries), (false, 0));
        }
        let cur = n.inner.current_invite().unwrap();
        assert_eq!(
            (cur.code, cur.my_device),
            (inv.code.replace('-', ""), false)
        );
        n.shutdown().await;
    }

    // Case: current_invite with no invite, with a valid one, and with one whose time is up.
    // Expected: None; Some(the normalized code, kind); None and the expired invite forgotten.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn current_invite_drops_an_expired_invite() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        assert!(n.inner.current_invite().is_none());
        let inv = n.new_invite(false).unwrap();
        let cur = n.inner.current_invite().unwrap();
        assert_eq!(
            (cur.code, cur.my_device),
            (inv.code.replace('-', ""), false)
        );
        lock(&n.inner.device_code).as_mut().unwrap().expires = Instant::now();
        assert!(n.inner.current_invite().is_none());
        assert!(lock(&n.inner.device_code).is_none());
        n.shutdown().await;
    }

    // Case: invite_result: one success; four failures then a success; five failures; a result
    // with no invite issued.
    // Expected: a success uses the invite up (gone); failures count wrong tries (4 → still
    // issued with wrong_tries 4); the fifth failure withdraws it; with none issued nothing
    // happens (still none, no panic).
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn invite_results_use_up_count_and_withdraw() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        n.new_invite(false).unwrap();
        n.inner.invite_result(true);
        assert!(lock(&n.inner.device_code).is_none(), "used up");

        n.new_invite(true).unwrap();
        for _ in 0..4 {
            n.inner.invite_result(false);
        }
        assert_eq!(lock(&n.inner.device_code).as_ref().unwrap().wrong_tries, 4);
        n.inner.invite_result(true);
        assert!(
            lock(&n.inner.device_code).is_none(),
            "used up after 4 wrong"
        );

        n.new_invite(false).unwrap();
        for _ in 0..5 {
            n.inner.invite_result(false);
        }
        assert!(
            lock(&n.inner.device_code).is_none(),
            "withdrawn after 5 wrong"
        );

        n.inner.invite_result(false);
        n.inner.invite_result(true);
        assert!(lock(&n.inner.device_code).is_none(), "nothing issued");
        n.shutdown().await;
    }

    // Case: claims on one "Add my device" invite: claim it; claim again; the password path
    // presents the code; the join ends with a wrong code; claim again and release it; claim,
    // a new invite replaces it, release the old one.
    // Expected: the first claim gives the code, a second one None (one join at a time); the
    // password path is refused without a wrong try; a wrong code unclaims it and counts 1
    // wrong try; after a release it can be claimed again; releasing a replaced code leaves the
    // new one unclaimed and claimable, and the new one is not counted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_invite_is_claimed_by_one_join_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let n = founder(dir.path()).await;
        let inv = n.new_invite(true).unwrap();
        let raw = inv.code.replace('-', "");
        let c = n.inner.claim_invite().expect("claimed");
        assert_eq!((c.code.as_str(), c.my_device), (raw.as_str(), true));
        assert!(
            n.inner.claim_invite().is_none(),
            "claimed by the first join"
        );
        assert!(
            !n.inner.check_device_code(&inv.code),
            "the claiming join's code"
        );
        assert_eq!(lock(&n.inner.device_code).as_ref().unwrap().wrong_tries, 0);
        n.inner.invite_result(false);
        {
            let g = lock(&n.inner.device_code);
            let dc = g.as_ref().unwrap();
            assert_eq!((dc.claimed, dc.wrong_tries), (false, 1));
        }
        assert!(n.inner.claim_invite().is_some());
        n.inner.release_invite(&raw);
        assert!(n.inner.claim_invite().is_some(), "released");
        let newer = n.new_invite(false).unwrap();
        n.inner.release_invite(&raw);
        {
            let g = lock(&n.inner.device_code);
            let dc = g.as_ref().unwrap();
            assert_eq!(
                (dc.code.as_str(), dc.claimed, dc.wrong_tries),
                (newer.code.replace('-', "").as_str(), false, 0)
            );
        }
        assert!(n.inner.claim_invite().is_some());
        n.shutdown().await;
    }

    // ---------------------------------------------------------------- removal after leaving

    // Case: on_removed (a session reports this device removed) on a node in no group (e.g.
    // after leave_group, a late session end); on a node in a group whose log still lists it as
    // a current member (a late session end after it joined again); then after its `Remove` is
    // in the log.
    // Expected: no group → nothing changes (removed stays false, so the device can create or
    // join again); still listed → nothing changes either; removed in the log → removed = true.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn on_removed_is_ignored_outside_a_group() {
        let dir = tempfile::tempdir().unwrap();
        let loner = start(&dir.path().join("loner"), Profile::Desktop).await;
        loner.inner.on_removed();
        assert!(!lock(&loner.inner.state).removed);
        assert_eq!(loner.store().get_setting(SETTING_REMOVED).unwrap(), None);
        loner.shutdown().await;

        let member = founder(&dir.path().join("member")).await;
        member.inner.on_removed();
        assert!(!lock(&member.inner.state).removed, "still a current member");
        let i = &member.inner;
        let e = lp_crypto::sign_entry(
            &i.identity,
            lp_model::MemberOp::Remove { device: i.device },
            i.store.now_hlc(),
        );
        i.store.append_members(&[e]).unwrap();
        member.inner.on_removed();
        assert!(lock(&member.inner.state).removed);
        member.shutdown().await;
    }
}
