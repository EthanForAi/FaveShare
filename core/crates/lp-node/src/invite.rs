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
    day_number, invite_entries_in, sign_entry, InviteAnswer, InviteChannel, InviteJoiner,
    InviteOffer,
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
    pub reported: Vec<(String, bool, bool)>,
    pub incoming: Option<Pending>,
    /// Invitations this device sent that wait for an answer.
    pub outgoing: HashMap<u64, CancelToken>,
    /// Devices whose invitation was declined here, until when.
    pub muted: HashMap<Key32, Instant>,
    /// When invitations arrived (rate limit).
    pub arrivals: VecDeque<Instant>,
    /// "Ask to join" (`ask.rs`): the request on screen here.
    pub join_incoming: Option<crate::ask::PendingJoin>,
    /// Requests this device sent that wait for an answer.
    pub join_outgoing: HashMap<u64, CancelToken>,
    /// When requests reached the handshake (rate limit).
    pub join_arrivals: VecDeque<Instant>,
    /// When each device (by static key) asked lately (rate limit per device).
    pub join_from: HashMap<Key32, VecDeque<Instant>>,
    /// Devices whose request was declined here, until when.
    pub join_muted: HashMap<Key32, Instant>,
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
        let (endpoints, model, _) = i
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
        // Tracked with the connection tasks: shutdown cancels it (and waits for it), so a
        // device that is shut down never admits the invited device afterwards.
        i.spawn_conn(async move {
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
        let now: Vec<(String, bool, bool)> = self
            .nearby()
            .into_iter()
            .map(|d| (d.id, d.in_other_group, d.can_ask_to_join))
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
            !removed && tag.is_some_and(|t| matches!(self.group.tag_matches(t, today), Ok(true)))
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
                && p.shared_tag
                    .as_deref()
                    .is_some_and(|t| matches!(self.shared.tag_matches(t, today), Ok(true)))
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
            let pid = |q: &DiscoveredPeer| {
                q.instance_name
                    .clone()
                    .unwrap_or_else(|| format!("{}:{}", q.host, q.port))
            };
            // Any of its addresses saying `j=1` (they are one device).
            let can_ask_to_join = peers
                .iter()
                .any(|q| q.invites && q.join_requests && pid(q) == id);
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
                can_ask_to_join,
            });
        }
        by_id.sort_by(|a, b| (&a.model, &a.id).cmp(&(&b.model, &b.id)));
        by_id
    }

    /// The addresses of a nearby device, what it is called and whether it takes join requests.
    pub(crate) fn nearby_endpoints(&self, id: &str) -> Option<(Vec<Endpoint>, String, bool)> {
        let peers = lock(&self.invites).peers.clone();
        let mut eps = Vec::new();
        let mut model = None;
        let mut takes = false;
        for p in &peers {
            let pid = p
                .instance_name
                .clone()
                .unwrap_or_else(|| format!("{}:{}", p.host, p.port));
            if pid != id || !p.invites {
                continue;
            }
            takes |= p.join_requests;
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
            Some((eps, model.unwrap_or_default(), takes))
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
        // Into the shared group: my My devices decide who may join as my person.
        let (cfg, log) = self.admit_member(joiner, mine, !mine).await?;
        ch.welcome(&cfg, log).await?;
        if mine {
            // The new device of mine joins my shared group too (it learns it over My devices).
            self.keep_person_in_shared()?;
        }
        Ok(())
    }

    /// Admit a device that accepted an invitation (or whose "Ask to join" request was accepted,
    /// `ask.rs`): "Add my device" (`mine`) into My devices (made now if there is none) as
    /// another device of mine; otherwise into the shared group (made now if there is none) as
    /// a new person. `own_devices`: a joiner claiming my person is accepted when it is a
    /// current member of my My devices (an invitation); without it never (a request). Signs and
    /// stores its `Add` before it learns it was added; returns the configuration and log for
    /// the welcome.
    pub(crate) async fn admit_member(
        self: &Arc<Self>,
        joiner: &InviteJoiner,
        mine: bool,
        own_devices: bool,
    ) -> Result<(lp_crypto::GroupConfig, Vec<lp_model::MemberEntry>)> {
        use crate::layer::Layer;
        let layer = if mine { Layer::Personal } else { Layer::Shared };
        if lock(&self.state).shut {
            return Err(CoreError::Closed);
        }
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
                // Made for a device already in a shared group: its person's name comes along,
                // so the invited device knows it at once (as `ensure_personal_now` does).
                self.copy_person_name_to_personal()?;
            }
        } else if !self.in_shared() {
            self.create_shared().await?;
        }
        let (me, identity, joiner2) = (self.clone(), self.identity.clone(), joiner.clone());
        let (cfg, log) = blocking_on(move || {
            if lock(&me.state).shut {
                return Err(CoreError::Closed);
            }
            let log = me.log_of(layer)?;
            let own = if own_devices && !mine {
                Some(me.store.membership_log()?)
            } else {
                None
            };
            let entries = invite_entries_in(
                &log,
                &identity,
                &joiner2,
                me.store.now_hlc(),
                mine,
                own.as_deref(),
            )?;
            if entries.len() > 1 {
                tracing::info!(
                    device = %&joiner2.device.to_hex()[..8],
                    "re-adding one of my devices that came back with new keys"
                );
            }
            let ok = membership::accept_members(&log, &entries);
            let readmit = entries.len() > 1;
            if (readmit && ok.len() != entries.len())
                || (ok.is_empty() && !membership::is_member(&log, &joiner2.device))
            {
                return Err(CoreError::Invalid("the device cannot be added".into()));
            }
            if !ok.is_empty() {
                me.append_to(layer, &ok)?;
            }
            let cfg = me.mgr(layer).config()?.ok_or(CoreError::NoGroup)?;
            Ok((cfg, me.log_of(layer)?))
        })
        .await?;
        Ok((cfg, log))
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
                && offer
                    .tag
                    .as_deref()
                    .is_some_and(|t| matches!(self.shared.tag_matches(t, today), Ok(true)))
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
            // One prompt at a time: an invitation or an "Ask to join" request.
            if st.incoming.is_some() || st.join_incoming.is_some() {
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
        let person = if offer.mine {
            None
        } else {
            Some(self.person_for_shared_join())
        };
        let (cfg, log) = ch
            .accept(
                &self.identity,
                &self.store.device_name(),
                self.device_kind,
                offer.mine,
                person,
            )
            .await?;
        let node = Node {
            inner: self.clone(),
        };
        let host = match ip {
            IpAddr::V4(a) => a.to_string(),
            IpAddr::V6(a) => a.to_string(),
        };
        if !offer.mine {
            self.enter_shared_by_join(&cfg, &log).await?;
            if let Some(n) = name.filter(|n| crate::node::has_visible_char(n)) {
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
        // From here on it is leaving (as in `leave_group`): my person's shared group must not
        // come back from my other devices, nor be told "my person left" (`forget_group` ends it).
        let leaving = self.group.config()?.is_some();
        if leaving {
            lock(&self.state).leaving = true;
        }
        if let Err(e) = self.leave_shared_device().await {
            lock(&self.state).leaving = false;
            return Err(e);
        }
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
            // Set before the Remove is stored: from then on a session may end with "removed".
            // `forget_group` clears it; a failed store clears it here.
            lock(&self.state).leaving = true;
            if let Err(err) = self.store.append_members(&ok) {
                lock(&self.state).leaving = false;
                return Err(err);
            }
            // Wake every session: each pushes the Remove (then says Bye). Without this a
            // session only pushes it when something else happens to wake it.
            self.hub.emit(CoreEvent::MembersChanged);
            // Each My devices session pushes the Remove, says Bye and ends; one that comes up now
            // does too (see `conn.rs`). Wait until one has pushed it and none is left open:
            // - my devices are reachable (a My devices session is open, or a dialer is trying
            //   one, e.g. right after connecting or after leaving the shared group): up to
            //   `LEAVE_PUSH_MAX`, which a busy device may need;
            // - nothing to reach (my devices are away): the grace period only.
            let personal = |st: &crate::node::State| {
                st.sessions
                    .values()
                    .any(|s| s.layer == crate::layer::Layer::Personal)
            };
            let (reachable, pushed_before) = {
                let st = lock(&self.state);
                let dialing = st
                    .dialers
                    .values()
                    .any(|d| d.layer == crate::layer::Layer::Personal);
                (personal(&st) || dialing, st.left_pushed)
            };
            let start = tokio::time::Instant::now();
            loop {
                let (open, pushed) = {
                    let st = lock(&self.state);
                    (personal(&st), st.left_pushed > pushed_before)
                };
                let waited = start.elapsed();
                if waited >= crate::node::LEAVE_PUSH_MAX
                    || (pushed && !open)
                    || (!reachable && !open && waited >= LEAVE_PUSH_GRACE)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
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
                me.mgr(layer)
                    .change_password_full(&random_password(), me.store.now_hlc(), true)?;
            let log = me.log_of(layer)?;
            let ok = membership::accept_members(&log, std::slice::from_ref(&entry));
            me.append_to(layer, &ok)?;
            Ok(())
        })
        .await?;
        tracing::info!(
            ?layer,
            "group password changed automatically after a removal"
        );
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NodeConfig;
    use lp_crypto::{DeviceIdentity, MemorySecretStore};
    use lp_model::{DeviceId, MemberEntry, RecordId};
    use std::collections::HashSet;
    use std::net::Ipv4Addr;
    use std::sync::Mutex;

    #[derive(Default)]
    struct Rec(Mutex<Vec<CoreEvent>>);
    impl EventSink for Rec {
        fn emit(&self, e: CoreEvent) {
            self.0.lock().unwrap().push(e);
        }
    }
    impl Rec {
        fn count(&self, f: impl Fn(&CoreEvent) -> bool) -> usize {
            self.0.lock().unwrap().iter().filter(|e| f(e)).count()
        }
    }

    async fn start(dir: &std::path::Path, name: &str) -> (Node, Arc<Rec>) {
        let rec = Arc::new(Rec::default());
        let mut cfg = NodeConfig::new(dir, name, Arc::new(MemorySecretStore::new()), rec.clone());
        cfg.listen_addr = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        cfg.tuning.kdf = lp_crypto::KdfParams::INSECURE_TEST;
        cfg.tuning.maintenance_interval = None;
        cfg.tuning.invite_answer_timeout = Duration::from_secs(5);
        let n = Node::start(cfg).await.unwrap();
        n.wait_listening(Duration::from_secs(5)).await.unwrap();
        (n, rec)
    }

    fn peer_of(n: &Node) -> DiscoveredPeer {
        let info = n.discovery_info().unwrap();
        let txt = |k: &str| {
            info.txt
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.clone())
        };
        DiscoveredPeer {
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

    async fn wait_for(what: &str, mut f: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    // Case: every TXT `k` code, an unknown one, an upper-case one, an empty one and none.
    // Expected: the matching kind; anything else is Other.
    #[test]
    fn kind_from_code_table() {
        let rows = [
            (Some("mac"), DeviceKind::Mac),
            (Some("iphone"), DeviceKind::Iphone),
            (Some("ipad"), DeviceKind::Ipad),
            (Some("windows"), DeviceKind::Windows),
            (Some("android"), DeviceKind::Android),
            (Some("other"), DeviceKind::Other),
            (Some("toaster"), DeviceKind::Other),
            (Some("Mac"), DeviceKind::Other),
            (Some(""), DeviceKind::Other),
            (None, DeviceKind::Other),
        ];
        for (code, want) in rows {
            assert_eq!(kind_from_code(code), want, "{code:?}");
        }
    }

    // Case: 200 random passwords; the documented limits.
    // Expected: each is 24 characters from the alphabet without 0/O/1/I/l/L-like look-alikes
    // (no '0', 'O', '1', 'I', 'l', 'L', 'o'); 200 are all different; limits are 10 per
    // 10 minutes and a 10-minute mute.
    #[test]
    fn random_passwords_and_limits() {
        let mut seen = HashSet::new();
        for _ in 0..200 {
            let p = random_password();
            assert_eq!(p.len(), 24, "{p}");
            assert!(
                p.bytes().all(|b| AUTO_PASSWORD_ALPHABET.contains(&b)),
                "{p}"
            );
            assert!(!p.chars().any(|c| "0O1IlLo".contains(c)), "{p}");
            assert!(seen.insert(p));
        }
        assert_eq!(MAX_INVITES_PER_WINDOW, 10);
        assert_eq!(INVITE_WINDOW, Duration::from_secs(600));
        assert_eq!(DECLINE_MUTE, Duration::from_secs(600));
        assert_eq!(ROTATE_SETTLE_MS, 3_000);
    }

    // Case: membership logs with removals and password changes at given times, checked at a
    // given "now" (removal at 100 000 ms unless the row says otherwise).
    // Expected: a rotation is needed only when a valid removal is newer than the last valid
    // password change and at least 3 000 ms old.
    #[test]
    fn needs_rotation_table() {
        let id = DeviceIdentity::generate(DeviceId::random());
        let other = DeviceId::random();
        let e = |op: MemberOp, ms: u64| -> MemberEntry { sign_entry(&id, op, Hlc::new(ms, 0)) };
        let remove = |ms| e(MemberOp::Remove { device: other }, ms);
        let change = |ms| e(MemberOp::PasswordChanged { epoch: 2 }, ms);
        let rename = |ms| {
            e(
                MemberOp::Rename {
                    device: other,
                    name: "x".into(),
                },
                ms,
            )
        };
        let all = |log: &[MemberEntry]| log.iter().map(|e| e.id).collect::<HashSet<RecordId>>();
        struct Row {
            label: &'static str,
            log: Vec<MemberEntry>,
            invalid: Vec<usize>,
            now: u64,
            want: bool,
        }
        let rows = vec![
            Row {
                label: "empty log",
                log: vec![],
                invalid: vec![],
                now: 1_000_000,
                want: false,
            },
            Row {
                label: "rename only",
                log: vec![rename(100_000)],
                invalid: vec![],
                now: 1_000_000,
                want: false,
            },
            Row {
                label: "removal, settled",
                log: vec![remove(100_000)],
                invalid: vec![],
                now: 103_000,
                want: true,
            },
            Row {
                label: "removal, 1 ms short",
                log: vec![remove(100_000)],
                invalid: vec![],
                now: 102_999,
                want: false,
            },
            Row {
                label: "change after removal",
                log: vec![remove(100_000), change(100_500)],
                invalid: vec![],
                now: 200_000,
                want: false,
            },
            Row {
                label: "change before removal",
                log: vec![change(90_000), remove(100_000)],
                invalid: vec![],
                now: 200_000,
                want: true,
            },
            Row {
                label: "same time",
                log: vec![remove(100_000), change(100_000)],
                invalid: vec![],
                now: 200_000,
                want: false,
            },
            Row {
                label: "removal not valid",
                log: vec![remove(100_000)],
                invalid: vec![0],
                now: 200_000,
                want: false,
            },
            Row {
                label: "later change not valid",
                log: vec![remove(100_000), change(150_000)],
                invalid: vec![1],
                now: 200_000,
                want: true,
            },
            Row {
                label: "newest removal counts",
                log: vec![remove(50_000), change(60_000), remove(100_000)],
                invalid: vec![],
                now: 103_000,
                want: true,
            },
        ];
        for r in rows {
            let mut valid = all(&r.log);
            for i in &r.invalid {
                valid.remove(&r.log[*i].id);
            }
            assert_eq!(needs_rotation(&r.log, &valid, r.now), r.want, "{}", r.label);
        }
    }

    // Case: B declines A's invitation; A invites again; then B's mute for A runs out (its
    // deadline is moved to now) and A invites a third time.
    // Expected: the second invitation is declined without a prompt (one InviteReceived); after
    // the mute ends the third is shown again (two InviteReceived) and the mute entry is gone.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_mute_ends_after_its_time() {
        let root = tempfile::tempdir().unwrap();
        let (a, ra) = start(&root.path().join("a"), "A").await;
        let (b, rb) = start(&root.path().join("b"), "B").await;
        a.peers_changed(vec![peer_of(&b)]);
        let id = a.nearby_devices()[0].id.clone();
        let first = a.invite(&id).await.unwrap();
        wait_for("shown", || b.pending_invite().is_some()).await;
        let p = b.pending_invite().unwrap();
        assert_eq!(b.answer_invite(p.id, false, None).await.unwrap(), None);
        let answered = |rec: &Rec, id: u64, want: InviteOutcome| {
            rec.count(|e| matches!(e, CoreEvent::InviteAnswered { id: i, outcome, .. } if *i == id && *outcome == want))
        };
        wait_for("declined", || {
            answered(&ra, first.id, InviteOutcome::Declined) == 1
        })
        .await;
        let second = a.invite(&id).await.unwrap();
        wait_for("muted decline", || {
            answered(&ra, second.id, InviteOutcome::Declined) == 1
        })
        .await;
        assert_eq!(
            rb.count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
            1
        );
        assert_eq!(lock(&b.inner.invites).muted.len(), 1);

        for until in lock(&b.inner.invites).muted.values_mut() {
            *until = Instant::now();
        }
        let _third = a.invite(&id).await.unwrap();
        wait_for("shown again", || b.pending_invite().is_some()).await;
        assert_eq!(
            rb.count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
            2
        );
        assert!(lock(&b.inner.invites).muted.is_empty());
        a.shutdown().await;
        b.shutdown().await;
    }

    // Case: B's rate window already holds 10 arrivals: first all from now, then all from
    // exactly 10 minutes ago.
    // Expected: with 10 recent arrivals A's invitation is closed before the handshake (invite
    // fails, no prompt, still 10 arrivals); with 10 old ones they are dropped and A's
    // invitation is shown (1 arrival left: A's).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_rate_window_slides() {
        let Some(old) = Instant::now().checked_sub(INVITE_WINDOW) else {
            return; // machine up for less than 10 minutes: cannot build an old Instant
        };
        let root = tempfile::tempdir().unwrap();
        let (a, _ra) = start(&root.path().join("a"), "A").await;
        let (b, rb) = start(&root.path().join("b"), "B").await;
        a.peers_changed(vec![peer_of(&b)]);
        let id = a.nearby_devices()[0].id.clone();

        lock(&b.inner.invites).arrivals = std::iter::repeat_n(Instant::now(), 10).collect();
        assert!(a.invite(&id).await.is_err(), "closed before the handshake");
        assert!(b.pending_invite().is_none());
        assert_eq!(lock(&b.inner.invites).arrivals.len(), 10);
        assert_eq!(
            rb.count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
            0
        );

        lock(&b.inner.invites).arrivals = std::iter::repeat_n(old, 10).collect();
        a.invite(&id).await.unwrap();
        wait_for("shown", || b.pending_invite().is_some()).await;
        assert_eq!(lock(&b.inner.invites).arrivals.len(), 1);
        a.shutdown().await;
        b.shutdown().await;
    }

    // Case: a node with My devices (person "Wen") and no shared group builds the offer for a
    // new-person invitation and for "Add my device"; then the same with its state saying
    // "removed" (from My devices); then with the listener closed (network not allowed).
    // (1.0 had one offer per group; 1.1 builds it for the group the invitation is for.)
    // Expected: new person → names "Wen", people ["Wen"], mine = false and no tag (there is
    // no shared group yet: it is made when the invitee accepts); "Add my device" → names
    // "Wen", people ["Wen"], mine = true and the tag of My devices for today. Removed → the
    // "Add my device" offer still names the device and its person (the name is this person's,
    // from the people view) but carries no group tag and people falls back to ["Wen"]; the
    // new-person offer is unchanged. Without a listener → NetworkNotAllowed for both.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_offer_of_a_removed_device_and_without_a_listener() {
        let root = tempfile::tempdir().unwrap();
        let (a, _ra) = start(&root.path().join("a"), "A's Mac").await;
        a.create_team("correct horse battery", Some("Wen"))
            .await
            .unwrap();
        let tag = a
            .inner
            .group
            .config()
            .unwrap()
            .unwrap()
            .discovery_tag(day_number(wall_ms()));
        let wen = || Some("Wen".to_string());
        let o = a.inner.build_offer(false).unwrap();
        assert_eq!(o.name, "A's Mac");
        assert_eq!(
            (o.person_name, o.people, o.tag, o.mine),
            (wen(), vec!["Wen".to_string()], None, false)
        );
        let o = a.inner.build_offer(true).unwrap();
        assert_eq!(
            (o.person_name, o.people, o.tag, o.mine),
            (wen(), vec!["Wen".to_string()], Some(tag), true)
        );
        lock(&a.inner.state).removed = true;
        let o = a.inner.build_offer(true).unwrap();
        assert_eq!(o.name, "A's Mac");
        assert_eq!(
            (o.person_name, o.people, o.tag, o.mine),
            (wen(), vec!["Wen".to_string()], None, true)
        );
        let o = a.inner.build_offer(false).unwrap();
        assert_eq!(
            (o.person_name, o.people, o.tag, o.mine),
            (wen(), vec!["Wen".to_string()], None, false)
        );
        lock(&a.inner.state).removed = false;
        a.set_network_allowed(false);
        wait_for("listener closed", || a.listen_port().is_none()).await;
        assert!(matches!(
            a.inner.build_offer(false),
            Err(CoreError::NetworkNotAllowed)
        ));
        assert!(matches!(
            a.inner.build_offer(true),
            Err(CoreError::NetworkNotAllowed)
        ));
        a.shutdown().await;
    }
}
