//! Nearby invites: the devices on this network that can be invited, sending an invitation,
//! answering one, and the automatic password change in groups made this way.
//!
//! Rules (see `docs/protocol.md` §3.5):
//! - both devices are online: the inviter connects to the invited device directly; nothing is
//!   stored for later;
//! - the invited device joins only after its user accepts, within two minutes;
//! - a device belongs to one group: accepting leaves the current group first;
//! - both screens show the same two digits (from the encrypted handshake);
//! - an invited device shows one invitation at a time, at most [`MAX_INVITES_PER_WINDOW`]
//!   per [`INVITE_WINDOW`], and ignores a device it declined for [`DECLINE_MUTE`].

use crate::node::{blocking_on, lock, Inner, Node, LEAVE_PUSH_GRACE, SETTING_PW_RECOMMENDED};
use crate::types::*;
use crate::wire::Preamble;
use lp_crypto::membership;
use lp_crypto::{
    day_number, invite_entry, sign_entry, InviteAnswer, InviteChannel, InviteJoiner, InviteOffer,
};
use lp_model::ids::Key32;
use lp_model::{
    wall_ms, CoreError, CoreEvent, DeviceKind, EventSink, FrameReceiver, FrameSender, Hlc,
    InviteOutcome, MemberOp, Result, SyncStore,
};
use lp_net::{dial_endpoint, Endpoint, SocketOptions};
use lp_sync::CancelToken;
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Invitations one device accepts on screen per window.
pub const MAX_INVITES_PER_WINDOW: usize = 10;
pub const INVITE_WINDOW: Duration = Duration::from_secs(10 * 60);
/// A device whose invitation was declined is not shown again for this long.
pub const DECLINE_MUTE: Duration = Duration::from_secs(10 * 60);
/// After a removal, wait this long before the automatic password change (lets the remover's
/// own change arrive first).
const ROTATE_SETTLE_MS: u64 = 3_000;
/// Random passwords of groups made by an invite.
const AUTO_PASSWORD_LEN: usize = 24;
const AUTO_PASSWORD_ALPHABET: &[u8] = b"23456789ABCDEFGHJKMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz";

/// The user's answer to the invitation on screen.
pub(crate) enum Decision {
    Accept {
        name: Option<String>,
        reply: oneshot::Sender<Result<JoinResult>>,
    },
    Decline,
}

/// The invitation waiting on this device.
pub(crate) struct Pending {
    pub info: IncomingInvite,
    pub decide: Option<oneshot::Sender<Decision>>,
}

/// Invite state kept by the node.
#[derive(Default)]
pub(crate) struct InviteState {
    /// The latest Bonjour results (to compute the nearby list).
    pub peers: Vec<DiscoveredPeer>,
    /// The nearby list last reported (ids), to emit `NearbyChanged` only on change.
    pub reported: Vec<(String, bool)>,
    pub incoming: Option<Pending>,
    /// Invitations this device sent that wait for an answer.
    pub outgoing: HashMap<u64, CancelToken>,
    /// Devices whose invitation was declined here, until when.
    pub muted: HashMap<Key32, Instant>,
    /// When invitations arrived (rate limit).
    pub arrivals: VecDeque<Instant>,
}

fn kind_from_code(c: Option<&str>) -> DeviceKind {
    match c {
        Some("mac") => DeviceKind::Mac,
        Some("iphone") => DeviceKind::Iphone,
        Some("ipad") => DeviceKind::Ipad,
        Some("windows") => DeviceKind::Windows,
        Some("android") => DeviceKind::Android,
        _ => DeviceKind::Other,
    }
}

pub(crate) fn random_password() -> String {
    (0..AUTO_PASSWORD_LEN)
        .map(|_| {
            let n = rand::random::<u32>() as usize % AUTO_PASSWORD_ALPHABET.len();
            AUTO_PASSWORD_ALPHABET[n] as char
        })
        .collect()
}

impl Node {
    /// Devices on this network that can be invited: they run a FaveShare that accepts invites
    /// and are not in this device's group. Sorted by model.
    pub fn nearby_devices(&self) -> Vec<NearbyDevice> {
        self.inner.nearby()
    }

    /// Invite a nearby device (by [`NearbyDevice::id`]) into this device's group; without a
    /// group, one is made when the other device accepts (with a random password nobody needs).
    /// Returns once the other device shows the invitation; the answer arrives as
    /// `CoreEvent::InviteAnswered { id, .. }`. Fails with `NotFound` if the device is gone,
    /// `Timeout`/`Io` if it cannot be reached (it must be online now).
    pub async fn invite(&self, nearby_id: &str) -> Result<OutgoingInvite> {
        self.invite_as(nearby_id, false).await
    }

    /// [`Node::invite`]; `mine`: "Add my device" — the invited device becomes another device of
    /// this person and gets its Only me favorites too (else a new person in the group).
    pub async fn invite_as(&self, nearby_id: &str, mine: bool) -> Result<OutgoingInvite> {
        let i = self.inner.clone();
        if !i.gate.is_allowed() {
            return Err(CoreError::NetworkNotAllowed);
        }
        let (endpoints, model) = i
            .nearby_endpoints(nearby_id)
            .ok_or_else(|| CoreError::NotFound(format!("nearby device {nearby_id}")))?;
        let offer = i.build_offer(mine)?;
        let mut last = CoreError::NotFound(format!("nearby device {nearby_id}"));
        let mut conn = None;
        for ep in &endpoints {
            match dial_endpoint(ep, i.tuning.connect_timeout, &SocketOptions::default()).await {
                Ok(c) => {
                    conn = Some(c);
                    break;
                }
                Err(e) => last = e,
            }
        }
        let conn = conn.ok_or(last)?;
        let (mut tx, rx, _) = conn.into_parts();
        tx.send(Preamble::Invite.encode()).await?;
        let mut ch = tokio::time::timeout(
            i.tuning.handshake_timeout,
            InviteChannel::initiate(tx, rx, &i.identity),
        )
        .await
        .map_err(|_| CoreError::Timeout)??;
        if ch.peer == i.identity.dh_pub() {
            return Err(CoreError::Invalid("that is this device".into()));
        }
        ch.offer(&offer).await?;
        let id = i.next_invite.fetch_add(1, Ordering::SeqCst);
        let number = ch.number;
        let cancel = CancelToken::new();
        lock(&i.invites).outgoing.insert(id, cancel.clone());
        let me = i.clone();
        tokio::spawn(async move {
            let (outcome, name) = tokio::select! {
                _ = cancel.cancelled() => (None, model.clone()),
                r = ch.answer(me.tuning.invite_answer_timeout + Duration::from_secs(15)) => match r {
                    Ok(InviteAnswer::Declined) => (Some(InviteOutcome::Declined), model.clone()),
                    Ok(InviteAnswer::Busy) => (Some(InviteOutcome::Busy), model.clone()),
                    Ok(InviteAnswer::AlreadyMember) => (Some(InviteOutcome::AlreadyMember), model.clone()),
                    Ok(InviteAnswer::Accepted(j)) => {
                        let name = j.name.clone();
                        match me.admit_invited(&j, &mut ch, mine).await {
                            Ok(()) => (Some(InviteOutcome::Joined), name),
                            Err(e) => {
                                tracing::warn!(error = %e, "invited device could not be added");
                                ch.refuse().await;
                                (Some(InviteOutcome::Failed), name)
                            }
                        }
                    }
                    Err(_) => (Some(InviteOutcome::NoAnswer), model.clone()),
                },
            };
            lock(&me.invites).outgoing.remove(&id);
            if let Some(outcome) = outcome {
                me.hub.emit(CoreEvent::InviteAnswered { id, outcome, name });
            }
        });
        Ok(OutgoingInvite { id, number })
    }

    /// Withdraw an invitation this device sent (the other device's prompt goes away).
    pub fn cancel_invite(&self, id: u64) {
        if let Some(c) = lock(&self.inner.invites).outgoing.remove(&id) {
            c.cancel();
        }
    }

    /// The invitation waiting for an answer on this device, if any.
    pub fn pending_invite(&self) -> Option<IncomingInvite> {
        lock(&self.inner.invites)
            .incoming
            .as_ref()
            .filter(|p| p.decide.is_some())
            .map(|p| p.info.clone())
    }

    /// Answer the invitation `id`. Accept: this device leaves its current group (if any) and
    /// joins the inviter's as a new person; `name` is the name teammates see for this person.
    /// Returns the join result (accept) or `None` (decline). `NotFound` if the invitation is
    /// gone (withdrawn or timed out).
    pub async fn answer_invite(
        &self,
        id: u64,
        accept: bool,
        name: Option<String>,
    ) -> Result<Option<JoinResult>> {
        let decide = {
            let mut st = lock(&self.inner.invites);
            match st.incoming.as_mut() {
                Some(p) if p.info.id == id => p.decide.take(),
                _ => None,
            }
        }
        .ok_or_else(|| CoreError::NotFound("invitation".into()))?;
        if !accept {
            let _ = decide.send(Decision::Decline);
            return Ok(None);
        }
        let (tx, rx) = oneshot::channel();
        decide
            .send(Decision::Accept { name, reply: tx })
            .map_err(|_| CoreError::NotFound("invitation".into()))?;
        rx.await.map_err(|_| CoreError::Closed)?.map(Some)
    }
}

impl Inner {
    // ------------------------------------------------------------ nearby list

    /// New Bonjour results: remember them and report a changed nearby list.
    pub(crate) fn update_nearby(&self, peers: &[DiscoveredPeer]) {
        lock(&self.invites).peers = peers.to_vec();
        let now: Vec<(String, bool)> = self
            .nearby()
            .into_iter()
            .map(|d| (d.id, d.in_other_group))
            .collect();
        let changed = {
            let mut st = lock(&self.invites);
            if st.reported != now {
                st.reported = now;
                true
            } else {
                false
            }
        };
        if changed {
            self.hub.emit(CoreEvent::NearbyChanged);
        }
    }

    fn member_tag_check(&self) -> impl Fn(Option<&str>) -> bool + '_ {
        let removed = lock(&self.state).removed;
        let today = day_number(wall_ms());
        move |tag: Option<&str>| {
            !removed
                && tag.is_some_and(|t| matches!(self.group.tag_matches(t, today), Ok(true)))
        }
    }

    pub(crate) fn nearby(&self) -> Vec<NearbyDevice> {
        let peers = lock(&self.invites).peers.clone();
        let is_member = self.member_tag_check();
        let mut by_id: Vec<NearbyDevice> = Vec::new();
        for p in &peers {
            if !p.invites || p.instance_name.as_deref() == Some(self.instance.as_str()) {
                continue;
            }
            if is_member(p.group_tag.as_deref()) {
                continue;
            }
            // Already with me in the shared group.
            let today = day_number(wall_ms());
            if self.in_shared()
                && p.shared_tag.as_deref().is_some_and(|t| matches!(self.shared.tag_matches(t, today), Ok(true)))
            {
                continue;
            }
            let id = p
                .instance_name
                .clone()
                .unwrap_or_else(|| format!("{}:{}", p.host, p.port));
            if by_id.iter().any(|d| d.id == id) {
                continue;
            }
            let kind = kind_from_code(p.kind.as_deref());
            by_id.push(NearbyDevice {
                id,
                model: p
                    .model
                    .clone()
                    .filter(|m| !m.trim().is_empty())
                    .unwrap_or_else(|| crate::node::generic_name(kind).to_string()),
                kind,
                short_code: p.short_code.clone(),
                in_other_group: p.group_tag.is_some(),
            });
        }
        by_id.sort_by(|a, b| (&a.model, &a.id).cmp(&(&b.model, &b.id)));
        by_id
    }

    fn nearby_endpoints(&self, id: &str) -> Option<(Vec<Endpoint>, String)> {
        let peers = lock(&self.invites).peers.clone();
        let mut eps = Vec::new();
        let mut model = None;
        for p in &peers {
            let pid = p
                .instance_name
                .clone()
                .unwrap_or_else(|| format!("{}:{}", p.host, p.port));
            if pid != id || !p.invites {
                continue;
            }
            if let Ok(ep) = Endpoint::new(p.host.trim_end_matches('.'), p.port) {
                if !eps.contains(&ep) {
                    eps.push(ep);
                }
            }
            if model.is_none() {
                let kind = kind_from_code(p.kind.as_deref());
                model = Some(
                    p.model
                        .clone()
                        .filter(|m| !m.trim().is_empty())
                        .unwrap_or_else(|| crate::node::generic_name(kind).to_string()),
                );
            }
        }
        if eps.is_empty() {
            None
        } else {
            Some((eps, model.unwrap_or_default()))
        }
    }

    // ------------------------------------------------------------ inviter

    /// What the invited device will see: this device, its person and the people of the group
    /// it is invited to (My devices for "Add my device", else the shared group).
    fn build_offer(&self, mine: bool) -> Result<InviteOffer> {
        use crate::layer::Layer;
        let port = (*self.port.borrow()).ok_or(CoreError::NetworkNotAllowed)?;
        let mut offer = InviteOffer {
            name: self.store.device_name(),
            kind: self.device_kind,
            person_name: None,
            people: Vec::new(),
            tag: None,
            port,
            mine,
        };
        let people = self.store.people()?;
        let me = self.my_person_id();
        offer.person_name = people.name_of(&me).map(str::to_string);
        let layer = if mine { Layer::Personal } else { Layer::Shared };
        let removed = mine && lock(&self.state).removed;
        if let (Some(cfg), false) = (self.mgr(layer).config()?, removed) {
            let log = self.log_of(layer)?;
            let st = membership::derive(&log);
            if st.is_member(&self.device) {
                let mut persons: Vec<lp_model::DeviceId> = vec![me];
                for m in st.members.iter().filter(|m| !m.removed) {
                    if !persons.contains(&m.person) {
                        persons.push(m.person);
                    }
                }
                offer.people = persons
                    .iter()
                    .filter_map(|p| people.name_of(p).map(str::to_string))
                    .collect();
                offer.tag = Some(cfg.discovery_tag(day_number(wall_ms())));
            }
        }
        if offer.people.is_empty() {
            offer.people = offer.person_name.iter().cloned().collect();
        }
        Ok(offer)
    }

    /// The invited device accepted. "Add my device": it joins My devices (made now if there is
    /// none) as another device of mine. Otherwise it joins the shared group (made now if there
    /// is none) as a new person. Stored before it learns it was added; then the welcome.
    async fn admit_invited<S: FrameSender, R: FrameReceiver>(
        self: &Arc<Self>,
        joiner: &InviteJoiner,
        ch: &mut InviteChannel<S, R>,
        mine: bool,
    ) -> Result<()> {
        use crate::layer::Layer;
        let layer = if mine { Layer::Personal } else { Layer::Shared };
        if mine {
            let removed = lock(&self.state).removed;
            let in_group = self.group.config()?.is_some()
                && !removed
                && membership::is_member(&self.store.membership_log()?, &self.device);
            if !in_group {
                Node {
                    inner: self.clone(),
                }
                .create_auto_group()
                .await?;
            }
        } else if !self.in_shared() {
            self.create_shared().await?;
        }
        let (me, identity, joiner2) = (self.clone(), self.identity.clone(), joiner.clone());
        let (cfg, log) = blocking_on(move || {
            let log = me.log_of(layer)?;
            let entry = invite_entry(&log, &identity, &joiner2, me.store.now_hlc(), mine)?;
            let ok = membership::accept_members(&log, std::slice::from_ref(&entry));
            if ok.is_empty() && !membership::is_member(&log, &joiner2.device) {
                return Err(CoreError::Invalid("the device cannot be added".into()));
            }
            if !ok.is_empty() {
                me.append_to(layer, &ok)?;
            }
            let cfg = me.mgr(layer).config()?.ok_or(CoreError::NoGroup)?;
            Ok((cfg, me.log_of(layer)?))
        })
        .await?;
        ch.welcome(&cfg, log).await?;
        if mine {
            // The new device of mine joins my shared group too (it learns it over My devices).
            self.sync_person_in_shared()?;
        }
        Ok(())
    }

    // ------------------------------------------------------------ invited device

    /// An invitation arrived (`Preamble::Invite`).
    pub(crate) async fn inbound_invite<S: FrameSender, R: FrameReceiver>(
        self: Arc<Self>,
        tx: S,
        rx: R,
        ip: IpAddr,
    ) {
        if !self.gate.is_allowed() {
            return;
        }
        {
            let mut st = lock(&self.invites);
            let now = Instant::now();
            while st
                .arrivals
                .front()
                .is_some_and(|t| now.duration_since(*t) >= INVITE_WINDOW)
            {
                st.arrivals.pop_front();
            }
            if st.arrivals.len() >= MAX_INVITES_PER_WINDOW {
                return;
            }
            st.arrivals.push_back(now);
        }
        let Ok(Ok(mut ch)) = tokio::time::timeout(
            self.tuning.handshake_timeout,
            InviteChannel::respond(tx, rx, &self.identity),
        )
        .await
        else {
            return;
        };
        if ch.peer == self.identity.dh_pub() {
            return;
        }
        let muted = {
            let mut st = lock(&self.invites);
            let now = Instant::now();
            st.muted.retain(|_, until| *until > now);
            st.muted.contains_key(&ch.peer)
        };
        let Ok(offer) = ch.read_offer().await else {
            return;
        };
        if muted {
            ch.decline(false).await;
            return;
        }
        let already = if offer.mine {
            (self.member_tag_check())(offer.tag.as_deref())
        } else {
            let today = day_number(wall_ms());
            self.in_shared()
                && offer.tag.as_deref().is_some_and(|t| matches!(self.shared.tag_matches(t, today), Ok(true)))
        };
        if already {
            ch.already_member().await;
            return;
        }
        let id = self.next_invite.fetch_add(1, Ordering::SeqCst);
        let (dtx, drx) = oneshot::channel();
        let info = IncomingInvite {
            id,
            from_name: offer.name.clone(),
            from_kind: offer.kind,
            person_name: offer.person_name.clone(),
            people: offer.people.clone(),
            number: ch.number,
            mine: offer.mine,
        };
        let busy = {
            let mut st = lock(&self.invites);
            if st.incoming.is_some() {
                true
            } else {
                st.incoming = Some(Pending {
                    info: info.clone(),
                    decide: Some(dtx),
                });
                false
            }
        };
        if busy {
            ch.decline(true).await;
            return;
        }
        self.hub.emit(CoreEvent::InviteReceived {
            id,
            from_name: info.from_name.clone(),
            from_kind: info.from_kind,
            person_name: info.person_name.clone(),
            people: info.people.clone(),
            number: info.number,
            mine: info.mine,
        });
        let decision = tokio::select! {
            d = tokio::time::timeout(self.tuning.invite_answer_timeout, drx) => d.ok().and_then(|r| r.ok()),
            _ = ch.closed() => None,
        };
        {
            let mut st = lock(&self.invites);
            if st.incoming.as_ref().is_some_and(|p| p.info.id == id) {
                st.incoming = None;
            }
        }
        match decision {
            None => {}
            Some(Decision::Decline) => {
                ch.decline(false).await;
                lock(&self.invites)
                    .muted
                    .insert(ch.peer, Instant::now() + DECLINE_MUTE);
            }
            Some(Decision::Accept { name, reply }) => {
                let r = self.join_by_invite(&mut ch, &offer, ip, name).await;
                if let Err(e) = &r {
                    tracing::warn!(error = %e, "joining by invite failed");
                }
                let _ = reply.send(r);
            }
        }
        self.hub.emit(CoreEvent::InviteClosed { id });
    }

    /// Accepted: get the welcome and enter the group. "Add my device": this device leaves its
    /// own My devices (and so its shared group) and becomes the inviter's device; it then gets
    /// the inviter's shared group from its new devices. Otherwise my whole person moves to the
    /// inviter's shared group (leaving the one it was in); My devices stay as they are.
    async fn join_by_invite<S: FrameSender, R: FrameReceiver>(
        self: &Arc<Self>,
        ch: &mut InviteChannel<S, R>,
        offer: &InviteOffer,
        ip: IpAddr,
        name: Option<String>,
    ) -> Result<JoinResult> {
        if !lock(&self.state).network_allowed {
            return Err(CoreError::NetworkNotAllowed);
        }
        let person = if offer.mine { None } else { Some(self.my_person_id()) };
        let (cfg, log) = ch
            .accept(&self.identity, &self.store.device_name(), self.device_kind, offer.mine, person)
            .await?;
        let node = Node {
            inner: self.clone(),
        };
        let host = match ip {
            IpAddr::V4(a) => a.to_string(),
            IpAddr::V6(a) => a.to_string(),
        };
        if !offer.mine {
            if self.in_shared() {
                self.leave_shared_person().await?;
            }
            self.joined_shared(&cfg, &log)?;
            if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
                node.set_person_name(&n)?;
            }
            if let Ok(ep) = Endpoint::new(&host, offer.port) {
                self.add_static_shared(ep)?;
            }
            return Ok(JoinResult {
                admitter_name: offer.name.clone(),
                members: node.group_state()?.members,
            });
        }
        // Another person's device now: this device alone leaves its shared group and My devices.
        self.leave_shared_device().await?;
        if self.group.config()?.is_some() {
            self.sign_out().await?;
            self.forget_group()?;
        }
        let (store, group) = (self.store.clone(), self.group.clone());
        let joined = blocking_on(move || {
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
        .await?;
        self.set_removed(false)?;
        self.entered_group(joined)?;
        if let Ok(ep) = Endpoint::new(&host, offer.port) {
            self.add_static(ep)?;
        }
        Ok(JoinResult {
            admitter_name: offer.name.clone(),
            members: node.group_state()?.members,
        })
    }

    /// Sign this device's own removal and give running sessions a moment to push it.
    pub(crate) async fn sign_out(&self) -> Result<()> {
        let log = self.store.membership_log()?;
        if membership::is_member(&log, &self.device) && !lock(&self.state).removed {
            let e = sign_entry(
                &self.identity,
                MemberOp::Remove {
                    device: self.device,
                },
                self.store.now_hlc(),
            );
            let ok = membership::accept_members(&log, std::slice::from_ref(&e));
            self.store.append_members(&ok)?;
            if !lock(&self.state).sessions.is_empty() {
                tokio::time::sleep(LEAVE_PUSH_GRACE).await;
            }
        }
        Ok(())
    }

    // ------------------------------------------------------------ automatic password change

    /// In a group with a random password (made by an invite): after a device left or was
    /// removed, the current member with the smallest device id changes the password (and so
    /// the group secret) to a new random one, so the removed device can no longer join with
    /// what it kept. Concurrent changes converge (`apply_group_config`).
    pub(crate) async fn maybe_rotate(self: &Arc<Self>, layer: crate::layer::Layer) -> Result<bool> {
        let Some(cfg) = self.mgr(layer).config()? else {
            return Ok(false);
        };
        if !cfg.auto || (layer == crate::layer::Layer::Personal && lock(&self.state).removed) {
            return Ok(false);
        }
        let log = self.log_of(layer)?;
        let st = membership::derive(&log);
        if !st.is_member(&self.device) {
            return Ok(false);
        }
        let designated = st
            .members
            .iter()
            .filter(|m| !m.removed)
            .map(|m| m.device)
            .min();
        if designated != Some(self.device) {
            return Ok(false);
        }
        if !needs_rotation(&log, &st.valid, wall_ms()) {
            return Ok(false);
        }
        self.rotate_now(layer).await?;
        Ok(true)
    }

    /// Change a random password now (after this device removed someone).
    pub(crate) async fn rotate_now(self: &Arc<Self>, layer: crate::layer::Layer) -> Result<()> {
        let me = self.clone();
        blocking_on(move || {
            let (_cfg, entry) =
                me.mgr(layer).change_password_full(&random_password(), me.store.now_hlc(), true)?;
            let log = me.log_of(layer)?;
            let ok = membership::accept_members(&log, std::slice::from_ref(&entry));
            me.append_to(layer, &ok)?;
            Ok(())
        })
        .await?;
        tracing::info!(?layer, "group password changed automatically after a removal");
        Ok(())
    }
}

/// A valid removal is newer than the last password change and old enough.
fn needs_rotation(
    log: &[lp_model::MemberEntry],
    valid: &std::collections::HashSet<lp_model::RecordId>,
    now_ms: u64,
) -> bool {
    let mut last_remove = None::<Hlc>;
    let mut last_change = Hlc::ZERO;
    for e in log.iter().filter(|e| valid.contains(&e.id)) {
        match e.op {
            MemberOp::Remove { .. } => last_remove = last_remove.max(Some(e.hlc)),
            MemberOp::PasswordChanged { .. } => last_change = last_change.max(e.hlc),
            _ => {}
        }
    }
    last_remove.is_some_and(|r| r > last_change && now_ms >= r.millis() + ROTATE_SETTLE_MS)
}

impl Node {
    /// Make a group with a random password for this device (no group, or removed from one).
    pub(crate) async fn create_auto_group(&self) -> Result<()> {
        self.create_inner(&random_password(), None, true).await
    }
}
