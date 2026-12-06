//! "Add my device" links any number of devices: a device that becomes another device's own
//! device brings its other devices along (`lp_crypto::moved`, `docs/protocol.md` §3.7).
//!
//! - Joining (invite accepted, or an "Add my device" code): before this device leaves its
//!   My devices, [`Inner::merge_source`] remembers them; afterwards [`Inner::finish_merge`]
//!   adds them to the new group (signed by this device, as its own devices) and keeps the old
//!   group's configuration (secret `lp.group.moved`) with the devices still to tell.
//! - Telling: a device of the old group seen nearby (its old discovery tag or device code) is
//!   dialed with the `M` preamble and sent the new group ([`Inner::move_peer`]). It answers
//!   `Done` once it moved ([`Inner::inbound_moved`]) and then tells its own devices the same.
//! - A device counts as told when it answers `Done` or syncs in the new group; once all are,
//!   the old configuration is forgotten. Leaving or being removed forgets it too.

use crate::layer::Layer;
use crate::node::{blocking_on, lock, Inner, SETTING_PW_RECOMMENDED};
use crate::types::DiscoveredPeer;
use crate::wire::Preamble;
use lp_crypto::{
    check_moved, invite_entries_in, membership, moved_prologue, own_device_by_key, own_devices,
    secure_initiate, secure_respond, valid_entries, GroupConfig, InviteJoiner, MovedMsg,
    MovedReply, MOVED_VERSION,
};
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::ids::Key32;
use lp_model::{
    CoreError, CoreEvent, DeviceId, EventSink, FrameReceiver, FrameSender, MemberEntry, Result,
    SyncStore, MAX_FRAME_BYTES,
};
use lp_net::{dial_endpoint, Endpoint, SocketOptions};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Secret-store name of the old group a device moved away from ([`MovedFrom`]).
pub(crate) const MOVED_SECRET: &str = "lp.group.moved";
/// Least time between two attempts to tell the same nearby device.
pub(crate) const MOVE_RETRY: Duration = Duration::from_secs(20);
/// Step timeout of a moved connection after the handshake.
const MOVE_STEP: Duration = Duration::from_secs(30);

/// The old group, kept after moving, and the devices of it not yet told.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct MovedFrom {
    pub config: GroupConfig,
    pub log: Vec<MemberEntry>,
    pub pending: Vec<DeviceId>,
}

impl MovedFrom {
    /// The devices still to tell, with their device codes (TXT `c`).
    fn pending_members(&self, me: &DeviceId) -> Vec<lp_model::Member> {
        own_devices(&self.log, me)
            .into_iter()
            .filter(|m| self.pending.contains(&m.device))
            .collect()
    }
}

/// What this device leaves behind when it joins another group as someone's own device.
pub(crate) struct Carry {
    config: GroupConfig,
    log: Vec<MemberEntry>,
}

#[derive(Default)]
pub(crate) struct MergeState {
    /// `None` until read from the secret store; then the stored value.
    from: Option<Option<MovedFrom>>,
    /// When each nearby device (by Bonjour instance) was last dialed to be told.
    attempts: HashMap<String, Instant>,
    /// Moved connections running now (by Bonjour instance).
    running: HashSet<String>,
    /// A moved message is being applied here (one at a time).
    switching: bool,
}

impl Inner {
    // ------------------------------------------------------------ stored state

    fn moved_from(&self) -> Option<MovedFrom> {
        let mut st = lock(&self.merge);
        if st.from.is_none() {
            let stored = self
                .group
                .secret_store()
                .get(MOVED_SECRET)
                .ok()
                .flatten()
                .and_then(|b| from_cbor::<MovedFrom>(&b).ok());
            st.from = Some(stored);
        }
        st.from.clone().flatten()
    }

    fn save_moved_from(&self, m: Option<MovedFrom>) -> Result<()> {
        match &m {
            Some(v) if !v.pending.is_empty() => {
                self.group.secret_store().set(MOVED_SECRET, &to_cbor(v)?)?;
            }
            _ => self.group.secret_store().delete(MOVED_SECRET)?,
        }
        lock(&self.merge).from = Some(m.filter(|v| !v.pending.is_empty()));
        Ok(())
    }

    /// Forget the old group (left My devices, removed, or everybody told).
    pub(crate) fn clear_moved(&self) {
        if self.moved_from().is_some() {
            if let Err(e) = self.save_moved_from(None) {
                tracing::warn!(error = %e, "cannot forget the previous group");
            }
        }
    }

    /// `device` is in the new group now (it said `Done`, or a My devices session with it began).
    pub(crate) fn moved_device_arrived(&self, device: &DeviceId) {
        let Some(mut m) = self.moved_from() else {
            return;
        };
        if !m.pending.contains(device) {
            return;
        }
        m.pending.retain(|d| d != device);
        let left = m.pending.len();
        if let Err(e) = self.save_moved_from(Some(m)) {
            tracing::warn!(error = %e, "cannot update the previous group");
        }
        tracing::info!(
            device = %crate::conn::short_hex(&device.to_hex()),
            left,
            "one of my devices followed to the new group"
        );
    }

    // ------------------------------------------------------------ joining

    /// Before joining another group as someone's own device: my other devices here, if any.
    pub(crate) fn merge_source(&self) -> Result<Option<Carry>> {
        if lock(&self.state).removed {
            return Ok(None);
        }
        let Some(config) = self.group.config()? else {
            return Ok(None);
        };
        let log = self.store.membership_log()?;
        if own_devices(&log, &self.device).is_empty() {
            return Ok(None);
        }
        Ok(Some(Carry { config, log }))
    }

    /// After joining: add my devices from the old group to the new one (as my own devices)
    /// and remember whom to tell. `told`: the device that brought this one here (it moved
    /// already). Returns how many devices came along.
    pub(crate) fn finish_merge(self: &Arc<Self>, carry: Carry, told: Option<DeviceId>) -> usize {
        match self.carry_devices(&carry, told) {
            Ok(n) => {
                if n > 0 {
                    tracing::info!(devices = n, "my other devices come along to the new group");
                }
                self.redial();
                n
            }
            Err(e) => {
                tracing::warn!(error = %e, "my other devices could not come along");
                0
            }
        }
    }

    fn carry_devices(self: &Arc<Self>, carry: &Carry, told: Option<DeviceId>) -> Result<usize> {
        let others = own_devices(&carry.log, &self.device);
        let mut log = self.store.membership_log()?;
        let mut added = Vec::new();
        let mut arrived = Vec::new();
        for m in &others {
            let st = membership::derive(&log);
            let listed = st
                .member(&m.device)
                .is_some_and(|x| !x.removed && x.sign_pub == m.sign_pub && x.dh_pub == m.dh_pub);
            if !listed {
                let joiner = InviteJoiner {
                    device: m.device,
                    name: m.name.clone(),
                    kind: m.kind,
                    sign_pub: m.sign_pub,
                    dh_pub: m.dh_pub,
                    person: None,
                };
                let now = self.store.now_hlc();
                let entries =
                    match invite_entries_in(&log, &self.identity, &joiner, now, true, None) {
                        Ok(e) => e,
                        Err(e) => {
                            tracing::warn!(error = %e, "one of my devices cannot come along");
                            continue;
                        }
                    };
                let ok = membership::accept_members(&log, &entries);
                if ok.len() != entries.len() {
                    tracing::warn!("one of my devices cannot come along");
                    continue;
                }
                log.extend(ok.iter().cloned());
                added.extend(ok);
            }
            arrived.push(m.device);
        }
        if !added.is_empty() {
            // Emits MembersChanged: running sessions push the new entries.
            self.append_to(Layer::Personal, &added)?;
        }
        let pending: Vec<DeviceId> = arrived.iter().copied().filter(|d| Some(*d) != told).collect();
        self.save_moved_from(Some(MovedFrom {
            config: carry.config.clone(),
            log: carry.log.clone(),
            pending,
        }))?;
        Ok(arrived.len())
    }

    /// Store a group joined as someone's own device (configuration and log), replacing any.
    pub(crate) async fn store_personal_group(
        &self,
        cfg: &GroupConfig,
        log: &[MemberEntry],
    ) -> Result<[u8; 16]> {
        let (store, group, cfg, log) = (
            self.store.clone(),
            self.group.clone(),
            cfg.clone(),
            log.to_vec(),
        );
        blocking_on(move || {
            if group.config()?.is_some() {
                group.clear_group()?;
            }
            if !store.membership_log()?.is_empty() {
                store.clear_membership_log()?;
            }
            group.store_config_only(&cfg)?;
            store.append_members(&log)?;
            store.set_setting(SETTING_PW_RECOMMENDED, &serde_json::Value::from(false))?;
            Ok(cfg.group_id)
        })
        .await
    }

    /// Leave the shared group before joining another group as someone's own device. My
    /// devices come along (`moving`): my whole old person leaves it at once — a device of mine
    /// still there would otherwise add this one back (it still lists it as its own device,
    /// `sync_person_in_shared`). Alone: this device only.
    pub(crate) async fn leave_shared_moving(self: &Arc<Self>, moving: bool) -> Result<()> {
        if moving {
            self.depart_shared().await?;
            self.set_shared_hlc(0)
        } else {
            self.leave_shared_device().await
        }
    }

    // ------------------------------------------------------------ telling my devices

    /// Bonjour results: dial devices of the old group that are still there (not in my group
    /// now), at most once per [`MOVE_RETRY`] each.
    pub(crate) fn move_peers(self: &Arc<Self>, peers: &[DiscoveredPeer], today: u64) {
        let Some(mut m) = self.moved_from() else {
            return;
        };
        if !self.gate.is_allowed() || lock(&self.state).removed {
            return;
        }
        // A device removed from my group since (before it followed) is not told any more.
        let now_in = membership::derive(&self.store.membership_log().unwrap_or_default());
        let before = m.pending.len();
        m.pending.retain(|d| now_in.is_member(d));
        if m.pending.len() != before {
            if let Err(e) = self.save_moved_from(Some(m.clone())) {
                tracing::warn!(error = %e, "cannot update the previous group");
            }
        }
        let codes: HashSet<String> = m
            .pending_members(&self.device)
            .iter()
            .map(|p| crate::node::short_code_of(&p.dh_pub))
            .collect();
        if codes.is_empty() {
            return;
        }
        let mut targets: HashMap<String, Vec<Endpoint>> = HashMap::new();
        for p in peers {
            if p.instance_name.as_deref() == Some(self.instance.as_str()) {
                continue;
            }
            // Already in my group: nothing to tell.
            if p
                .group_tag
                .as_deref()
                .is_some_and(|t| matches!(self.group.tag_matches(t, today), Ok(true)))
            {
                continue;
            }
            let old_tag = p
                .group_tag
                .as_deref()
                .is_some_and(|t| m.config.tag_matches(t, today));
            let known_code = p.short_code.as_ref().is_some_and(|c| codes.contains(c));
            if !old_tag && !known_code {
                continue;
            }
            let Ok(ep) = Endpoint::new(p.host.trim_end_matches('.'), p.port) else {
                continue;
            };
            let inst = p.instance_name.clone().unwrap_or_else(|| ep.to_string());
            let e = targets.entry(inst).or_default();
            if !e.contains(&ep) {
                e.push(ep);
            }
        }
        for (inst, eps) in targets {
            {
                let mut st = lock(&self.merge);
                let now = Instant::now();
                if st.running.contains(&inst)
                    || st
                        .attempts
                        .get(&inst)
                        .is_some_and(|t| now.duration_since(*t) < MOVE_RETRY)
                {
                    continue;
                }
                st.attempts.insert(inst.clone(), now);
                st.running.insert(inst.clone());
            }
            let me = self.clone();
            self.spawn_conn(async move {
                if let Err(e) = me.move_peer(&eps).await {
                    tracing::info!(error = %e, "could not tell one of my devices where my devices are now");
                }
                lock(&me.merge).running.remove(&inst);
            });
        }
    }

    /// Tell the device at `eps` (one of my devices still in the old group) to follow.
    async fn move_peer(self: &Arc<Self>, eps: &[Endpoint]) -> Result<()> {
        let m = self.moved_from().ok_or(CoreError::NoGroup)?;
        let mut last = CoreError::NotFound("device".into());
        let mut conn = None;
        for ep in eps {
            match dial_endpoint(ep, self.tuning.connect_timeout, &SocketOptions::default()).await {
                Ok(c) => {
                    conn = Some(c);
                    break;
                }
                Err(e) => last = e,
            }
        }
        let (mut tx, rx, _) = conn.ok_or(last)?.into_parts();
        tx.send(Preamble::Moved.encode()).await?;
        let (mut stx, mut srx, key) = tokio::time::timeout(
            self.tuning.handshake_timeout,
            secure_initiate(tx, rx, &self.identity, &moved_prologue(&m.config.group_id)),
        )
        .await
        .map_err(|_| CoreError::Timeout)??;
        let peer = own_device_by_key(&m.log, &self.device, &key)?;
        if !m.pending.contains(&peer.device) {
            return Ok(());
        }
        let config = self.group.config()?.ok_or(CoreError::NoGroup)?;
        let log = valid_entries(&self.store.membership_log()?);
        if !membership::is_member(&log, &self.device) {
            return Err(CoreError::NotMember);
        }
        let bytes = to_cbor(&MovedMsg::Moved {
            v: MOVED_VERSION,
            config,
            log,
        })?;
        if bytes.len() > MAX_FRAME_BYTES - 1024 {
            return Err(CoreError::Invalid("membership log too large".into()));
        }
        stx.send(bytes).await?;
        let reply = tokio::time::timeout(MOVE_STEP, srx.recv())
            .await
            .map_err(|_| CoreError::Timeout)??
            .ok_or(CoreError::Closed)?;
        match from_cbor::<MovedReply>(&reply) {
            Ok(MovedReply::Done) => {
                self.moved_device_arrived(&peer.device);
                Ok(())
            }
            _ => Err(CoreError::Protocol("the device did not follow".into())),
        }
    }

    /// One of my devices moved to another group and tells this one to follow (`M`).
    pub(crate) async fn inbound_moved<S: FrameSender, R: FrameReceiver>(
        self: Arc<Self>,
        tx: S,
        rx: R,
        ip: IpAddr,
    ) {
        if !self.gate.is_allowed() || lock(&self.state).removed {
            return;
        }
        let Ok(Some(cfg)) = self.group.config() else {
            return;
        };
        let hs = tokio::time::timeout(
            self.tuning.handshake_timeout,
            secure_respond(tx, rx, &self.identity, &moved_prologue(&cfg.group_id)),
        )
        .await;
        let Ok(Ok((mut stx, mut srx, key))) = hs else {
            tracing::info!(from = %ip, "moved message refused: the other device is not in my group");
            return;
        };
        if let Err(e) = self.follow(&cfg, &mut srx, &key).await {
            tracing::info!(from = %ip, error = %e, "did not follow my devices to another group");
            let _ = stx.send(to_cbor(&MovedReply::Refused).unwrap_or_default()).await;
            return;
        }
        let _ = stx.send(to_cbor(&MovedReply::Done).unwrap_or_default()).await;
    }

    async fn follow<R: FrameReceiver>(
        self: &Arc<Self>,
        cfg: &GroupConfig,
        rx: &mut lp_crypto::SecureReceiver<R>,
        key: &Key32,
    ) -> Result<()> {
        let old_log = self.store.membership_log()?;
        let sender = own_device_by_key(&old_log, &self.device, key)?;
        let frame = tokio::time::timeout(MOVE_STEP, rx.recv())
            .await
            .map_err(|_| CoreError::Timeout)??
            .ok_or(CoreError::Closed)?;
        let MovedMsg::Moved { v, config, log } =
            from_cbor(&frame).map_err(|_| CoreError::Protocol("malformed moved message".into()))?;
        if v != MOVED_VERSION {
            return Err(CoreError::Protocol("moved message version not supported".into()));
        }
        check_moved(
            &cfg.group_id,
            &config,
            &log,
            &self.device,
            &self.identity.sign_pub(),
            &self.identity.dh_pub(),
            key,
        )?;
        {
            let mut st = lock(&self.merge);
            if st.switching {
                return Err(CoreError::Invalid("already following".into()));
            }
            st.switching = true;
        }
        let r = self.switch_to(cfg, old_log, &config, &log, sender.device).await;
        lock(&self.merge).switching = false;
        r
    }

    /// Leave the old group (it stays known for telling my other devices) and enter the new one.
    async fn switch_to(
        self: &Arc<Self>,
        old_cfg: &GroupConfig,
        old_log: Vec<MemberEntry>,
        config: &GroupConfig,
        log: &[MemberEntry],
        sender: DeviceId,
    ) -> Result<()> {
        // The group may have changed while the message came in.
        if self.group.config()?.map(|c| c.group_id) != Some(old_cfg.group_id) {
            return Err(CoreError::Invalid("the group changed meanwhile".into()));
        }
        let carry = Carry {
            config: old_cfg.clone(),
            log: old_log,
        };
        // As when joining by invite: my person's shared group in the old group must not come
        // back. My whole old person leaves it (see `leave_shared_moving`).
        lock(&self.state).leaving = true;
        if let Err(e) = self.leave_shared_moving(true).await {
            lock(&self.state).leaving = false;
            return Err(e);
        }
        self.forget_group()?;
        let joined = self.store_personal_group(config, log).await?;
        self.set_removed(false)?;
        self.entered_group(joined)?;
        tracing::info!(
            from = %crate::conn::short_hex(&sender.to_hex()),
            "followed my devices to their new group"
        );
        self.finish_merge(carry, Some(sender));
        self.hub.emit(CoreEvent::MembersChanged);
        Ok(())
    }
}
