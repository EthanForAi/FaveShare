//! [`Node`]: lifecycle, platform hooks and group operations.

use crate::config::{NodeConfig, Tuning};
use crate::conn::{DialerSlot, SessionSlot};
use crate::hub::Hub;
use crate::types::*;
use crate::wire::{Preamble, TapRx, TapTx};
use lp_crypto::membership;
use lp_crypto::{day_number, sign_entry, DeviceIdentity, GroupManager, JoinAs, RateLimiter};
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
    pub shut: bool,
    /// One running session per peer.
    pub sessions: HashMap<DeviceId, SessionSlot>,
    /// Dialers by key: `static:<host:port>` or `mdns:<instance>`.
    pub dialers: HashMap<String, DialerSlot>,
    /// Peers that speak an incompatible protocol (their highest version).
    pub version_mismatch: HashMap<DeviceId, u32>,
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
    /// Nearby invites: Bonjour results, the invitation on screen, invitations sent.
    pub invites: Mutex<crate::invite::InviteState>,
    pub next_invite: AtomicU64,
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
    let d = Sha256::digest(identity.dh_pub().0);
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
fn advertised_name(k: DeviceKind, model: Option<&str>) -> String {
    let generic = generic_name(k);
    match model.map(str::trim) {
        // "iMac" is the one Mac model that doesn't start with "Mac".
        Some(m) if !m.is_empty() && m.len() <= 40
            && (m.starts_with(generic) || (k == DeviceKind::Mac && m.starts_with("iMac")))
            && m.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ') => m.to_string(),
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
            device_name: cfg.device_name.clone(),
            device_kind: cfg.device_kind,
            profile: cfg.profile,
            events: hub.clone(),
        };
        let dir = cfg.data_dir.clone();
        let store = Arc::new(blocking_on(move || Store::open(dir, opts)).await?);
        store.set_people_source(Arc::new(membership::people_both));
        let device = store.device_id();
        let secrets = cfg.secrets.clone();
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
        let removed = group.config()?.is_some()
            && (removed_flag || (!log.is_empty() && !membership::is_member(&log, &device)));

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
                shut: false,
                sessions: HashMap::new(),
                dialers: HashMap::new(),
                version_mismatch: HashMap::new(),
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
            invites: Mutex::new(Default::default()),
            next_invite: AtomicU64::new(1),
        });
        // Remember which group we are in (devices from before group switches were tracked).
        if let Some(cfg) = inner.group.config()? {
            if inner.store.get_setting(SETTING_LAST_GROUP)?.is_none() {
                inner.store.set_setting(
                    SETTING_LAST_GROUP,
                    &serde_json::Value::from(lp_model::bytes::to_hex(&cfg.group_id)),
                )?;
            }
        }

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

        // Received clipboard files expire (every minute, they only live for minutes).
        {
            let weak = Arc::downgrade(&inner);
            let task = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    let Some(inner) = weak.upgrade() else { return };
                    let store = inner.store.clone();
                    drop(inner);
                    let r =
                        tokio::task::spawn_blocking(move || store.expire_clips(wall_ms())).await;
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
                    if let Err(e) = inner.sync_person_in_shared() {
                        tracing::warn!(error = %e, "keeping my devices in the shared group failed");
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
                inner.set_dialer(format!("static:{ep}"), vec![ep], crate::layer::Layer::Personal);
            }
        }
        if inner.in_shared() {
            for s in inner.static_shared()? {
                if let Ok(ep) = s.parse::<Endpoint>() {
                    inner.set_dialer(format!("sstatic:{ep}"), vec![ep], crate::layer::Layer::Shared);
                }
            }
        }
        Ok(Node { inner })
    }

    /// Stop everything: sessions end with `Bye`, the listener closes, dialers stop. The data
    /// stays on disk; a new `Node::start` on the same directory resumes (TC11/TC25).
    pub async fn shutdown(&self) {
        let i = &self.inner;
        lock(&i.state).shut = true;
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
        *self.inner.port.borrow()
    }

    /// Wait until the listener is bound (or `timeout`); returns the port.
    pub async fn wait_listening(&self, timeout: Duration) -> Option<u16> {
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
            ("n".to_string(), advertised_name(i.device_kind, lock(&i.model_name).as_deref())),
            ("c".to_string(), i.short_code.clone()),
            // Accepts nearby invites (`Preamble::Invite`).
            ("i".to_string(), "1".to_string()),
        ];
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
                && p.group_tag.as_deref().is_some_and(|t| matches!(i.group.tag_matches(t, today), Ok(true)));
            // One of my devices syncs over My devices only; a teammate over the shared group.
            let teammate = !mine
                && in_shared
                && p.shared_tag.as_deref().is_some_and(|t| matches!(i.shared.tag_matches(t, today), Ok(true)));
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
            .filter(|k| (k.starts_with("mdns:") || k.starts_with("smdns:")) && !wanted.contains_key(*k))
            .cloned()
            .collect();
        for k in stale {
            i.remove_dialer(&k);
        }
        for (k, (eps, layer)) in wanted {
            i.set_dialer(k, eps, layer);
        }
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
            if !n.trim().is_empty() {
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
        // Becoming another person's device needs this one out of its own My devices first;
        // joining a shared group as a new person keeps them (1.1).
        let linked = !removed
            && i.group.config()?.is_some()
            && membership::derive(&i.store.membership_log()?)
                .members
                .iter()
                .any(|m| !m.removed && m.device != i.device);
        if linked && matches!(choice, JoinChoice::MyDevice { .. }) {
            return Err(CoreError::Invalid(
                "this device is already in a group".into(),
            ));
        }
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
                Some(i.my_person_id()),
            ),
        )
        .await
        .map_err(|_| CoreError::Timeout)??;
        drop((tx, rx));
        if out.shared {
            // A new person in the admitter's shared group: my whole person moves there; My
            // devices stay as they are.
            if i.in_shared() {
                i.leave_shared_person().await?;
            }
            i.joined_shared(&out.config, &out.log)?;
            if let JoinChoice::NewPerson { name: Some(n) } = &choice {
                if !n.trim().is_empty() {
                    self.set_person_name(n)?;
                }
            }
            i.add_static_shared(ep)?;
            return Ok(JoinResult {
                admitter_name: out.admitter_name.clone(),
                members: self.group_state()?.members,
            });
        }
        // Someone's device now (or 1.0 admitter): leave my own groups first.
        if i.group.config()?.is_some() && !removed {
            i.leave_shared_device().await?;
            i.sign_out().await?;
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
            if new_person && !n.trim().is_empty() {
                self.set_person_name(n)?;
            }
        }
        // Remembered, so the device reconnects after a restart even without Bonjour.
        i.add_static(ep)?;
        let members = self.group_state()?.members;
        Ok(JoinResult {
            admitter_name,
            members,
        })
    }

    /// Remove another member (signed `Remove` entry). Connected members learn it at once
    /// (the running sessions push the log); the removed device is told and stops syncing; it
    /// keeps its data. Afterwards a password change is recommended (TC18, TC26, TC33).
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
            return Err(CoreError::NotFound(format!("member {device}")));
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
        Ok(self.inner.group.stored_password()?.map(|p| p.to_string()))
    }

    /// Download a file that was copied on another of this person's devices (a tap in
    /// History). Progress arrives as transfer events; the copy expires after the setting.
    pub fn download_clip(&self, id: &RecordId) -> Result<()> {
        self.inner.store.download_clip(id)?;
        self.inner.hub.wake_assets();
        Ok(())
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
        // This device alone leaves the shared group too; my other devices stay in it.
        i.leave_shared_device().await?;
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

    /// Remove every device of a teammate (person id from [`MemberInfo::person`]). To take
    /// this device out, use [`Node::leave_group`]; another of your own devices can be removed
    /// one by one with [`Node::remove_member`].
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
        for d in &devices {
            i.remove_in(crate::layer::Layer::Shared, d)?;
        }
        Ok(devices.len())
    }

    /// Set the name teammates see for this device's person (signed `PersonName`).
    pub fn set_person_name(&self, name: &str) -> Result<()> {
        use crate::layer::Layer;
        let name = lp_crypto::join::sanitize_name(name);
        let i = &self.inner;
        let in_p = i.group.config()?.is_some() && !lock(&i.state).removed;
        let in_s = i.in_shared();
        if !in_p && !in_s {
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
                MemberOp::PersonName { person, name: name.clone() },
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

    /// Rename this device here and, in a group, for every member (signed `Rename`).
    pub fn rename_this_device(&self, name: &str) -> Result<()> {
        use crate::layer::Layer;
        let name = lp_crypto::join::sanitize_name(name);
        if name.trim().is_empty() {
            return Err(CoreError::Invalid("empty device name".into()));
        }
        let i = &self.inner;
        i.store.set_device_name(&name)?;
        for layer in [Layer::Personal, Layer::Shared] {
            if i.mgr(layer).config()?.is_none() || (layer == Layer::Personal && lock(&i.state).removed) {
                continue;
            }
            let log = i.log_of(layer)?;
            if membership::is_member(&log, &i.device) {
                let e = sign_entry(
                    &i.identity,
                    MemberOp::Rename { device: i.device, name: name.clone() },
                    i.store.now_hlc(),
                );
                let ok = membership::accept_members(&log, std::slice::from_ref(&e));
                i.append_to(layer, &ok)?;
            }
        }
        Ok(())
    }
}

impl Inner {
    /// Sign a removal of `device` in one membership. In groups with a random password the
    /// password and group secret change at once (the removed device cannot come back with
    /// what it kept); otherwise My devices recommend changing it.
    pub(crate) fn remove_in(self: &Arc<Self>, layer: crate::layer::Layer, device: &DeviceId) -> Result<()> {
        let log = self.log_of(layer)?;
        if !membership::is_member(&log, device) {
            return Ok(());
        }
        let entry = sign_entry(&self.identity, MemberOp::Remove { device: *device }, self.store.now_hlc());
        let ok = membership::accept_members(&log, std::slice::from_ref(&entry));
        if ok.is_empty() {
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
            for s in st.sessions.values() {
                s.cancel.cancel();
            }
            std::mem::take(&mut st.dialers)
        };
        drop(dialers);
        self.group.clear_group()?;
        self.store.clear_membership_log()?;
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

    /// The invite this device shows right now, for an admission.
    pub(crate) fn current_invite(&self) -> Option<lp_crypto::InviteSecret> {
        let mut g = lock(&self.device_code);
        let dc = g.as_ref()?;
        if std::time::Instant::now() >= dc.expires {
            *g = None;
            return None;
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
            dc.wrong_tries += 1;
            if dc.wrong_tries >= DEVICE_CODE_MAX_TRIES {
                *g = None;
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
        let mut list = self.static_peers()?;
        if !list.contains(&ep.to_string()) {
            list.push(ep.to_string());
            self.store
                .set_setting(SETTING_STATIC_PEERS, &serde_json::Value::from(list))?;
        }
        self.set_dialer(format!("static:{ep}"), vec![ep], crate::layer::Layer::Personal);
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
        self.set_dialer(format!("sstatic:{ep}"), vec![ep], crate::layer::Layer::Shared);
        Ok(())
    }

    pub(crate) fn set_removed(&self, removed: bool) -> Result<()> {
        lock(&self.state).removed = removed;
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
        if let Err(e) = self.set_removed(true) {
            tracing::warn!(error = %e, "cannot persist the removed state");
        }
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
