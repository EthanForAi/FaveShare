//! Connections: inbound router (join or sync), dialers, and one sync session per peer.
//!
//! **One session per peer.** Both devices may dial each other at the same time. Every sync
//! connection gets a key `(initiated by the lower device id, nonce)` where the nonce is the
//! random number the dialing side put in the preamble. Both ends compute the same key for the
//! same connection, and each end keeps the connection with the larger key and closes the
//! other. So the connection initiated by the lower `DeviceId` wins, deterministically, and
//! two connections from the same side are settled by the nonce.

use crate::hub::{SessionSink, SessionWakers};
use crate::layer::{Layer, LayerAuthority, SharedView};
use crate::node::{lock, Inner};
use crate::wire::{Preamble, TapRx, TapTx};
use lp_crypto::membership;
use lp_crypto::{admit, secure_initiate, secure_respond, session_prologue, AdmitContext};
use lp_model::{
    AssetStore, CoreError, CoreEvent, DeviceId, EventSink, FrameReceiver, FrameSender,
    GroupAuthority, MemberEntry, PauseReason, Result, SyncStore,
};
use lp_net::{Connection, DialerConfig, Endpoint, PeerDialer, SocketOptions};
use lp_sync::{run_session, CancelToken, SessionControl, SessionCtx, SessionMode, SessionOutcome};
use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Notify};
use tokio::task::JoinHandle;
use tokio::time::Instant;

/// A running session, by peer.
pub(crate) struct SessionSlot {
    pub conn_id: u64,
    /// De-duplication key; the larger key wins.
    pub key: (bool, u64),
    pub cancel: CancelToken,
    pub sink: Arc<SessionSink>,
    /// My devices or the shared group.
    pub layer: Layer,
}

/// A dialer and the task that runs its connections.
pub(crate) struct DialerSlot {
    pub dialer: Arc<PeerDialer>,
    pub endpoints: Vec<Endpoint>,
    pub task: JoinHandle<()>,
    pub layer: Layer,
}

impl Drop for DialerSlot {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// How a sync connection ended.
pub(crate) enum SessionEnd {
    Ran {
        lasted: Duration,
        result: Result<SessionOutcome>,
    },
    /// Another connection to the same peer won the de-duplication.
    DuplicateLost(DeviceId),
    /// We dialed ourselves (own Bonjour advertisement, a static address of this device).
    SelfConnection,
    /// A removed member connected; it was told and the session ended.
    Evicted,
    /// Handshake or authentication failed, no group, or sync not allowed.
    Rejected(CoreError),
}

impl Inner {
    // ------------------------------------------------------------------ inbound

    pub(crate) async fn inbound(self: Arc<Self>, conn: Connection) {
        let (tx, mut rx, addr) = conn.into_parts();
        let first = tokio::time::timeout(self.tuning.handshake_timeout, rx.recv()).await;
        let Ok(Ok(Some(frame))) = first else { return };
        let ip = addr.ip().to_canonical();
        let Ok(pre) = Preamble::decode(&frame) else {
            tracing::info!(from = %ip, "incoming connection refused: unknown first message");
            return;
        };
        match pre {
            Preamble::Join => self.clone().admit_conn(tx, rx, ip).await,
            Preamble::Invite => self.inbound_invite(tx, rx, ip).await,
            Preamble::AskJoin => self.inbound_join_request(tx, rx).await,
            Preamble::Send => self.inbound_send(tx, rx).await,
            Preamble::Moved => self.inbound_moved(tx, rx, ip).await,
            Preamble::Sync { nonce } | Preamble::SyncShared { nonce } => {
                let layer = if matches!(pre, Preamble::SyncShared { .. }) {
                    Layer::Shared
                } else {
                    Layer::Personal
                };
                let Ok(Some(cfg)) = self.mgr(layer).config() else {
                    tracing::info!(from = %ip, layer = ?layer, "incoming sync refused: not in a group here");
                    return;
                };
                if layer == Layer::Personal && lock(&self.state).removed {
                    tracing::info!(from = %ip, "incoming sync refused: this device was removed from My devices");
                    return;
                }
                let hs = tokio::time::timeout(
                    self.tuning.handshake_timeout,
                    secure_respond(tx, rx, &self.identity, &session_prologue(&cfg.group_id)),
                )
                .await;
                let (stx, srx, key) = match hs {
                    Ok(Ok(c)) => c,
                    // Noise XX: the dialing side finds a group mismatch first and hangs up, so
                    // here it shows as the connection closing mid-handshake.
                    Ok(Err(CoreError::Closed)) => {
                        tracing::info!(
                            from = %ip,
                            layer = ?layer,
                            "incoming sync refused: the other device ended the handshake \
                             (it is likely in another group)"
                        );
                        return;
                    }
                    Ok(Err(e)) => {
                        tracing::info!(from = %ip, layer = ?layer, error = %e, "incoming sync refused");
                        return;
                    }
                    Err(_) => {
                        tracing::info!(from = %ip, layer = ?layer, "incoming sync refused: handshake timed out");
                        return;
                    }
                };
                let _ = self.serve_session(stx, srx, key, false, nonce, layer).await;
            }
        }
    }

    /// Admit a joining device (plain frames). Wrong passwords are counted and reported.
    async fn admit_conn<S: FrameSender, R: FrameReceiver>(
        self: Arc<Self>,
        tx: S,
        mut rx: R,
        ip: IpAddr,
    ) {
        let deadline = Instant::now() + self.tuning.join_timeout;
        // The challenge comes from My devices, or from the shared group on a device without them.
        let personal = self
            .group
            .config()
            .ok()
            .flatten()
            .filter(|_| !lock(&self.state).removed);
        let (cfg, log) = match personal {
            Some(c) => (c, self.store.membership_log().unwrap_or_default()),
            None => match self.shared.config() {
                Ok(Some(c)) if self.in_shared() => (c, self.store.shared_log().unwrap_or_default()),
                _ => return,
            },
        };
        if !membership::is_member(&log, &self.device) {
            return;
        }
        // The joiner's first message says whether it joins with an invite code. Such a join
        // claims the invite now, before anything else: a one-time code admits one device, and
        // a second device joining with it at the same moment is refused (WrongDeviceCode).
        let Ok(Ok(Some(hello))) = tokio::time::timeout_at(deadline, rx.recv()).await else {
            return;
        };
        let invite = if hello_is_invite(&hello) {
            self.claim_invite()
        } else {
            None
        };
        let rx = Replay {
            first: Some(hello),
            inner: rx,
        };
        let code = invite.as_ref().map(|i| i.code.clone());
        self.clone()
            .admit_claimed(tx, rx, ip, (cfg, log), invite, deadline)
            .await;
        // Not used up and not a wrong code (the joiner went away, a timeout, a failure after
        // the code was right): it works again.
        if let Some(c) = code {
            self.release_invite(&c);
        }
    }

    async fn admit_claimed<S: FrameSender, R: FrameReceiver>(
        self: Arc<Self>,
        tx: S,
        rx: R,
        ip: IpAddr,
        (cfg, log): (lp_crypto::GroupConfig, Vec<MemberEntry>),
        invite: Option<lp_crypto::InviteSecret>,
        deadline: Instant,
    ) {
        // A joiner that becomes a new person goes to the shared group (1.1), made if needed.
        let me = self.clone();
        let shared_fn = move || -> lp_model::Result<(lp_crypto::GroupConfig, Vec<MemberEntry>)> {
            if !me.in_shared() {
                me.create_shared_now()?;
            }
            let cfg = me.shared.config()?.ok_or(CoreError::NoGroup)?;
            Ok((cfg, me.store.shared_log()?))
        };
        let sstore = self.store.clone();
        let spersist = move |e: &MemberEntry| sstore.append_shared(std::slice::from_ref(e));
        let tap = self.tuning.frame_tap.clone();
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
        let name = self.store.device_name();
        let store = self.store.clone();
        let persist = move |e: &MemberEntry| store.append_members(std::slice::from_ref(e));
        let device_code = |c: &str| self.check_device_code(c);
        let on_invite = |ok: bool| self.invite_result(ok);
        let ctx = AdmitContext {
            shared: Some(&shared_fn),
            persist_shared: Some(&spersist),
            legacy_people: false,
            config: &cfg,
            log: &log,
            identity: &self.identity,
            rate_limiter: &self.limiter,
            peer_addr: ip,
            name: &name,
            now: self.store.now_hlc(),
            persist: Some(&persist),
            device_code: Some(&device_code),
            invite: invite.as_ref(),
            on_invite: Some(&on_invite),
        };
        match tokio::time::timeout_at(deadline, admit(&mut tx, &mut rx, &ctx)).await {
            Ok(Ok(_)) => {
                // A new device of mine joins my shared group too.
                if let Err(e) = self.keep_person_in_shared() {
                    tracing::warn!(error = %e, "cannot add the new device to the shared group");
                }
            }
            Ok(Err(CoreError::WrongPassword))
            | Ok(Err(CoreError::WrongDeviceCode))
            | Ok(Err(CoreError::TooManyAttempts { .. })) => {
                let attempts = self.join_failures.fetch_add(1, Ordering::SeqCst) + 1;
                self.hub.emit(CoreEvent::JoinAttemptFailed { attempts });
            }
            Ok(Err(e)) => tracing::debug!(error = %e, "join attempt ended"),
            Err(_) => tracing::debug!("join attempt timed out"),
        }
    }

    // ------------------------------------------------------------------ outbound

    pub(crate) fn set_dialer(
        self: &Arc<Self>,
        key: String,
        endpoints: Vec<Endpoint>,
        layer: Layer,
    ) {
        let mut st = lock(&self.state);
        if st.shut {
            return;
        }
        if let Some(d) = st.dialers.get_mut(&key) {
            if d.endpoints != endpoints {
                d.dialer.set_endpoints(endpoints.clone());
                d.endpoints = endpoints;
            }
            return;
        }
        let cfg = DialerConfig {
            connect_timeout: self.tuning.connect_timeout,
            backoff: self.tuning.dial_backoff.clone(),
            socket: SocketOptions::default(),
        };
        tracing::info!(key = %key, layer = ?layer, endpoints = ?endpoints, "dialing a group device");
        let (dialer, rx) = PeerDialer::spawn(endpoints.clone(), self.gate.clone(), cfg);
        let dialer = Arc::new(dialer);
        // The Bonjour instance, for remembering where this device answered (`send.rs`).
        let instance = key.strip_prefix("mdns:").map(str::to_string);
        let task =
            tokio::spawn(
                self.clone()
                    .dial_loop(dialer.clone(), rx, layer, instance, key.clone()),
            );
        st.dialers.insert(
            key,
            DialerSlot {
                dialer,
                endpoints,
                task,
                layer,
            },
        );
    }

    pub(crate) fn remove_dialer(&self, key: &str) {
        let slot = lock(&self.state).dialers.remove(key);
        if slot.is_some() {
            tracing::info!(key = %key, "stopped dialing (gone from Bonjour)");
        }
        drop(slot);
    }

    /// Runs the connections one dialer hands out, then decides when it may dial again.
    async fn dial_loop(
        self: Arc<Self>,
        dialer: Arc<PeerDialer>,
        mut rx: mpsc::Receiver<Connection>,
        layer: Layer,
        instance: Option<String>,
        key: String,
    ) {
        let mut backoff = self.tuning.reconnect_backoff.clone();
        while let Some(conn) = rx.recv().await {
            // The session runs in its own task: removing the dialer (Bonjour lost the peer)
            // must not cut a running session.
            let me = self.clone();
            let inst = instance.clone();
            let end = match tokio::spawn(async move { me.outbound(conn, layer, inst).await }).await
            {
                Ok(e) => e,
                Err(_) => SessionEnd::Rejected(CoreError::Closed),
            };
            // The handshake passed (a session ran, or lost to another connection with the same
            // device, or the device is in my group but not listed): it is in my group now, so
            // if it is ever in another group again, say so again.
            let same_group = match &end {
                SessionEnd::Rejected(e) => matches!(e, CoreError::NotMember),
                _ => true,
            };
            if same_group {
                lock(&self.state).other_group.remove(&key);
            }
            let delay = match end {
                SessionEnd::Ran { lasted, result } => match result {
                    Ok(_) if lasted >= Duration::from_secs(10) => {
                        backoff.reset();
                        Some(Duration::from_millis(200))
                    }
                    Err(CoreError::VersionMismatch { .. }) => Some(Duration::from_secs(300)),
                    _ => Some(backoff.next_delay()),
                },
                SessionEnd::DuplicateLost(peer) => {
                    // Another connection to this peer is running: dial again only after it ends.
                    self.wait_no_session(peer).await;
                    Some(Duration::from_millis(100))
                }
                SessionEnd::SelfConnection => None,
                SessionEnd::Evicted => Some(backoff.next_delay()),
                SessionEnd::Rejected(e) => {
                    tracing::info!(error = %e, "outgoing sync connection refused");
                    if lp_crypto::is_handshake_mismatch(&e) {
                        self.other_group_at(&key, layer);
                    }
                    Some(backoff.next_delay())
                }
            };
            match delay {
                Some(d) => self.sleep_or_kick(d).await,
                None => std::future::pending::<()>().await,
            }
            dialer.connection_lost();
        }
    }

    /// The device a dialer reached is in another group (its handshake failed). An address
    /// entered by hand is reported to the app once ([`CoreEvent::PeerInOtherGroup`]): the user
    /// expects it to connect, and nothing else would tell them why it never does.
    fn other_group_at(&self, key: &str, layer: Layer) {
        let Some(address) = key.strip_prefix("static:") else {
            return;
        };
        if layer != Layer::Personal {
            return;
        }
        let first = lock(&self.state).other_group.insert(key.to_string());
        if first {
            tracing::warn!(at = %address, "the device at this address is in another group");
            self.hub.emit(CoreEvent::PeerInOtherGroup {
                address: address.to_string(),
            });
        }
    }

    async fn wait_no_session(&self, peer: DeviceId) {
        let mut gen = self.sessions_gen.subscribe();
        loop {
            if !lock(&self.state).sessions.contains_key(&peer) {
                return;
            }
            if gen.changed().await.is_err() {
                return;
            }
        }
    }

    async fn sleep_or_kick(&self, d: Duration) {
        let mut k = self.kick.subscribe();
        k.borrow_and_update();
        tokio::select! {
            _ = tokio::time::sleep(d) => {}
            _ = k.changed() => {}
        }
    }

    async fn outbound(
        self: Arc<Self>,
        conn: Connection,
        layer: Layer,
        instance: Option<String>,
    ) -> SessionEnd {
        let (mut tx, rx, addr) = conn.into_parts();
        let cfg = match self.mgr(layer).config() {
            Ok(Some(c)) => c,
            Ok(None) => return SessionEnd::Rejected(CoreError::NoGroup),
            Err(e) => return SessionEnd::Rejected(e),
        };
        if layer == Layer::Personal && lock(&self.state).removed {
            return SessionEnd::Rejected(CoreError::NotMember);
        }
        let nonce = rand::random::<u64>();
        let pre = match layer {
            Layer::Personal => Preamble::Sync { nonce },
            Layer::Shared => Preamble::SyncShared { nonce },
        };
        if let Err(e) = tx.send(pre.encode()).await {
            return SessionEnd::Rejected(e);
        }
        let hs = tokio::time::timeout(
            self.tuning.handshake_timeout,
            secure_initiate(tx, rx, &self.identity, &session_prologue(&cfg.group_id)),
        )
        .await;
        match hs {
            Ok(Ok((stx, srx, key))) => {
                if layer == Layer::Personal {
                    self.note_route(key, instance, addr).await;
                }
                self.serve_session(stx, srx, key, true, nonce, layer).await
            }
            Ok(Err(e)) => SessionEnd::Rejected(e),
            Err(_) => SessionEnd::Rejected(CoreError::Timeout),
        }
    }

    // ------------------------------------------------------------------ sessions

    /// After the Noise handshake: authenticate the peer, apply the one-session rule and run the
    /// sync session until it ends.
    async fn serve_session<S: FrameSender, R: FrameReceiver>(
        self: &Arc<Self>,
        tx: S,
        rx: R,
        peer_key: lp_model::ids::Key32,
        initiated_here: bool,
        nonce: u64,
        layer: Layer,
    ) -> SessionEnd {
        let log = match self.log_of(layer) {
            Ok(l) => l,
            Err(e) => return SessionEnd::Rejected(e),
        };
        let st = membership::derive(&log);
        // TC17: an unknown key is refused right after the handshake.
        let Some(member) = st.members.iter().find(|m| m.dh_pub == peer_key).cloned() else {
            return SessionEnd::Rejected(CoreError::NotMember);
        };
        let peer = member.device;
        if peer == self.device {
            return SessionEnd::SelfConnection;
        }
        // Not a member any more. Leaving My devices on purpose: still run the session, so it
        // pushes our own Remove and says Bye (a session that comes up after the Remove was
        // stored, e.g. one reconnecting, would otherwise never deliver it). Otherwise we were
        // removed.
        if !st.is_member(&self.device) && !(layer == Layer::Personal && lock(&self.state).leaving) {
            match layer {
                Layer::Personal => self.on_removed(),
                Layer::Shared => self.on_removed_from_shared(),
            }
            return SessionEnd::Rejected(CoreError::NotMember);
        }
        // One of my own devices may meet me in the shared group only until it has My devices
        // (after the 1.0 migration it gets them there); a My devices session always wins.
        let tap = self.tuning.frame_tap.clone();
        let tx = TapTx {
            inner: tx,
            tap: tap.clone(),
            peer: Some(peer),
        };
        let rx = TapRx {
            inner: rx,
            tap,
            peer: Some(peer),
        };

        if member.removed {
            // A removed member (TC18/TC26): run the session handshake only, so it receives the
            // membership log with its removal (RemovedFromGroup there); our side ends with
            // NotMember before any record or configuration is sent.
            let mut config = self.tuning.session.clone();
            config.mode = SessionMode::UntilIdle;
            config.idle_timeout = Some(self.tuning.handshake_timeout);
            let ctx = self.session_ctx(
                peer,
                config,
                CancelToken::new(),
                Arc::new(lp_model::NullSink),
                None,
                layer,
            );
            let _ = tokio::time::timeout(
                self.tuning.handshake_timeout * 2,
                run_session(tx, rx, ctx.0),
            )
            .await;
            return SessionEnd::Evicted;
        }

        // One session per peer.
        let initiator = if initiated_here { self.device } else { peer };
        let key = (initiator == self.device.min(peer), nonce);
        let conn_id = self.next_conn.fetch_add(1, Ordering::SeqCst);
        let cancel = CancelToken::new();
        let sink = SessionSink::new(self.hub.clone());
        let was_online;
        {
            let mut stt = lock(&self.state);
            if !self.gate.is_allowed() {
                return SessionEnd::Rejected(CoreError::NetworkNotAllowed);
            }
            if let Some(existing) = stt.sessions.get(&peer) {
                let preferred = layer == Layer::Personal && existing.layer == Layer::Shared;
                let worse = layer == Layer::Shared && existing.layer == Layer::Personal;
                if worse || (!preferred && existing.key >= key) {
                    return SessionEnd::DuplicateLost(peer);
                }
                existing.cancel.cancel();
                was_online = true;
            } else {
                was_online = false;
            }
            stt.sessions.insert(
                peer,
                SessionSlot {
                    conn_id,
                    key,
                    cancel: cancel.clone(),
                    sink: sink.clone(),
                    layer,
                },
            );
        }
        let (ctx, wakers) = self.session_ctx(
            peer,
            self.tuning.session.clone(),
            cancel.clone(),
            sink.clone(),
            Some(conn_id),
            layer,
        );
        if !was_online {
            self.sessions_gen.send_modify(|g| *g += 1);
            self.hub.emit(CoreEvent::PeerStatus { peer, online: true });
        }
        if layer == Layer::Personal {
            // One of my devices from a group I moved away from is here now: it followed.
            self.moved_device_arrived(&peer);
        }
        drop(wakers);

        let started = Instant::now();
        tracing::info!(
            peer = %short_hex(&peer.to_hex()),
            layer = ?layer,
            initiated_here,
            "sync session started"
        );
        let gate = self.session_gate.clone();
        let (c_watch, c_run) = (cancel.clone(), cancel.clone());
        let watcher = async move {
            tokio::select! {
                _ = gate.closed() => c_watch.cancel(),
                _ = c_watch.cancelled() => {}
            }
        };
        let run = async move {
            let r = run_session(tx, rx, ctx).await;
            c_run.cancel();
            r
        };
        let (result, ()) = tokio::join!(run, watcher);

        self.hub.unregister(conn_id);
        let offline = {
            let mut stt = lock(&self.state);
            let mine = stt
                .sessions
                .get(&peer)
                .is_some_and(|s| s.conn_id == conn_id);
            if mine {
                stt.sessions.remove(&peer);
            }
            match &result {
                Err(CoreError::VersionMismatch { peer_max, .. }) => {
                    stt.version_mismatch.insert(peer, *peer_max);
                }
                Ok(_) => {
                    stt.version_mismatch.remove(&peer);
                }
                _ => {}
            }
            mine
        };
        if offline {
            self.sessions_gen.send_modify(|g| *g += 1);
            self.hub.emit(CoreEvent::PeerStatus {
                peer,
                online: false,
            });
        }
        let reason = {
            let st = lock(&self.state);
            if st.network_allowed && !st.paused {
                PauseReason::Disconnected
            } else {
                PauseReason::NetworkNotAllowed
            }
        };
        sink.finish(reason);
        if let Ok(o) = &result {
            if o.reason == lp_sync::EndReason::RemovedFromGroup {
                if layer == Layer::Personal {
                    let mut st = lock(&self.state);
                    if st.leaving {
                        st.left_pushed += 1;
                    }
                }
                match layer {
                    Layer::Personal => self.on_removed(),
                    Layer::Shared => self.on_removed_from_shared(),
                }
            }
        }
        match &result {
            Ok(o) => tracing::info!(
                peer = %short_hex(&peer.to_hex()),
                layer = ?layer,
                lasted_ms = started.elapsed().as_millis() as u64,
                reason = ?o.reason,
                "sync session ended"
            ),
            Err(e) => tracing::info!(
                peer = %short_hex(&peer.to_hex()),
                layer = ?layer,
                lasted_ms = started.elapsed().as_millis() as u64,
                error = %e,
                "sync session ended with an error"
            ),
        }
        SessionEnd::Ran {
            lasted: started.elapsed(),
            result,
        }
    }

    /// One of my devices answered a sync dial at `addr`: remember it for "Send to …" (a phone
    /// whose app was just started by the share sheet dials it before Bonjour answers).
    async fn note_route(
        &self,
        key: lp_model::ids::Key32,
        instance: Option<String>,
        addr: std::net::SocketAddr,
    ) {
        let Ok(log) = self.store.membership_log() else {
            return;
        };
        let Some(dev) = membership::derive(&log)
            .members
            .iter()
            .find(|m| m.dh_pub == key && !m.removed && m.device != self.device)
            .map(|m| m.device)
        else {
            return;
        };
        let store = self.store.clone();
        let ep = crate::send::format_endpoint(&addr.ip().to_canonical().to_string(), addr.port());
        // Its Bonjour host name first: it follows the device to another network, where the
        // address does not, and it works when the address is a link-local one.
        let name = instance.as_ref().and_then(|i| {
            lock(&self.invites)
                .peers
                .iter()
                .filter(|p| p.instance_name.as_ref() == Some(i))
                .find_map(|p| crate::send::local_name_endpoint(&p.host, addr.port()))
        });
        let eps: Vec<String> = name.into_iter().chain([ep]).collect();
        let _ = tokio::task::spawn_blocking(move || {
            store.note_sent_route_at(&dev, instance.as_deref(), &eps)
        })
        .await;
    }

    /// Build a session context; registers the wake-up handles with the hub when `conn_id` is set.
    fn session_ctx(
        &self,
        peer: DeviceId,
        config: lp_sync::SessionConfig,
        cancel: CancelToken,
        events: Arc<dyn EventSink>,
        conn_id: Option<u64>,
        layer: Layer,
    ) -> (SessionCtx, SessionWakers) {
        let wakers = SessionWakers {
            local_changes: Arc::new(Notify::new()),
            asset_requests: Arc::new(Notify::new()),
            control: Arc::new(SessionControl::default()),
        };
        if let Some(id) = conn_id {
            self.hub.register(id, wakers.clone());
        }
        let store: Arc<dyn SyncStore> = match layer {
            Layer::Personal => self.store.clone(),
            Layer::Shared => Arc::new(SharedView(self.store.clone())),
        };
        let assets: Arc<dyn AssetStore> = self.store.clone();
        let events: Arc<dyn EventSink> = match layer {
            Layer::Personal => events,
            Layer::Shared => Arc::new(crate::layer::SharedEvents(events)),
        };
        let events: Arc<dyn EventSink> = Arc::new(RemovalEvents {
            inner: self.self_ref.clone(),
            layer,
            next: events,
        });
        let authority: Arc<dyn GroupAuthority> = Arc::new(LayerAuthority {
            inner: self.self_ref.clone(),
            layer,
        });
        let ctx = SessionCtx {
            store,
            assets,
            authority,
            peer,
            events,
            local_changes: wakers.local_changes.clone(),
            asset_requests: wakers.asset_requests.clone(),
            cancel,
            downloads: self.claims.clone(),
            config,
            control: wakers.control.clone(),
            clips: Some(self.store.clone()),
        };
        (ctx, wakers)
    }
}

/// Whether a joiner's first message (`lp_crypto` join `Hello`) asks to join with an invite
/// code. Anything else is not an invite join here (`admit` then refuses what it cannot read).
fn hello_is_invite(frame: &[u8]) -> bool {
    #[derive(serde::Deserialize)]
    enum Hello {
        Hello {
            #[serde(default)]
            invite: bool,
        },
    }
    matches!(
        lp_model::bytes::from_cbor::<Hello>(frame),
        Ok(Hello::Hello { invite: true })
    )
}

/// A receiver that hands out a frame already read first.
struct Replay<R> {
    first: Option<Vec<u8>>,
    inner: R,
}

impl<R: FrameReceiver> FrameReceiver for Replay<R> {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        match self.first.take() {
            Some(f) => Ok(Some(f)),
            None => self.inner.recv().await,
        }
    }
}

/// A session's events: the moment it learns this device was removed, the node acts on it
/// (removed state, or the shared group forgotten) before the app hears of it. The session
/// itself ends a little later (it waits for the peer to close, `lp_sync::CLOSE_LINGER`); its
/// end calls the same handlers again, which then do nothing.
struct RemovalEvents {
    inner: std::sync::Weak<Inner>,
    layer: Layer,
    next: Arc<dyn EventSink>,
}

impl EventSink for RemovalEvents {
    fn emit(&self, event: CoreEvent) {
        if matches!(event, CoreEvent::RemovedFromGroup) {
            if let Some(i) = self.inner.upgrade() {
                match self.layer {
                    Layer::Personal => i.on_removed(),
                    Layer::Shared => i.on_removed_from_shared(),
                }
            }
        }
        self.next.emit(event);
    }
}

/// The first 8 characters of a hex id (activity log).
pub(crate) fn short_hex(h: &str) -> &str {
    h.get(..8).unwrap_or(h)
}
