//! "Ask to join" (owner's decision, 28 November 2026; `docs/protocol.md` §3.6): a device asks a
//! nearby device that is in a group to let its person join that device's shared group; the
//! member's user accepts or declines.
//!
//! It mirrors nearby invites (`invite.rs`) with the roles of who dials swapped:
//! - only devices that advertise TXT `j=1` (in a group, sync allowed) are asked;
//! - both screens show the same two digits (from the encrypted handshake);
//! - nothing is admitted until the member's user taps Accept, within the invitation timeout;
//! - one prompt on screen at a time: a second request, or one while an invitation is shown,
//!   hears Busy (and an invitation while a request is shown too);
//! - at most [`MAX_JOIN_REQUESTS_PER_WINDOW`] requests per window reach the handshake, at most
//!   [`MAX_REQUESTS_PER_DEVICE`] per window from one device (more: Busy), and a device whose
//!   request was declined hears Declined without a prompt for [`DECLINE_MUTE`];
//! - the asker always becomes a **new person**, never one of the member's own devices, and a
//!   request that claims the member's person or a teammate's is refused before any prompt and
//!   again at admission (`check_new_person`, `claimed_person` without the member's My devices);
//! - accepting admits the asker's whole person: the member signs `Add` for the asking device
//!   (making the shared group first if it has none, like accepting a shared-group invitation),
//!   and the asking device moves its person there (`enter_shared_by_join`) and adds its other
//!   devices, which join when they next sync with it.

use crate::invite::{DECLINE_MUTE, INVITE_WINDOW};
use crate::node::{has_visible_char, lock, Inner, Node};
use crate::types::*;
use crate::wire::Preamble;
use lp_crypto::membership;
use lp_crypto::{check_new_person, JoinRequest, JoinRequestAnswer, JoinRequestChannel};
use lp_model::ids::Key32;
use lp_model::{
    CoreError, CoreEvent, DeviceId, EventSink, FrameReceiver, FrameSender, InviteOutcome, Result,
    SyncStore,
};
use lp_net::{dial_endpoint, Endpoint, SocketOptions};
use lp_sync::CancelToken;
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

/// Requests that reach the handshake per [`INVITE_WINDOW`] (more are closed at once).
pub const MAX_JOIN_REQUESTS_PER_WINDOW: usize = 10;
/// Requests one device (by its key) may make per [`INVITE_WINDOW`]; more hear Busy.
pub const MAX_REQUESTS_PER_DEVICE: usize = 3;

/// The member's answer to the request on screen.
pub(crate) enum JoinDecision {
    Accept { reply: oneshot::Sender<Result<()>> },
    Decline,
}

/// The request waiting on this device.
pub(crate) struct PendingJoin {
    pub info: IncomingJoinRequest,
    pub decide: Option<oneshot::Sender<JoinDecision>>,
}

/// What a member does with a request before showing it.
#[derive(Debug, PartialEq, Eq)]
enum Check {
    Show,
    AlreadyMember,
    Refuse,
}

fn prune(q: &mut VecDeque<Instant>, now: Instant) {
    while q
        .front()
        .is_some_and(|t| now.duration_since(*t) >= INVITE_WINDOW)
    {
        q.pop_front();
    }
}

impl Node {
    /// Ask a nearby device (by [`NearbyDevice::id`], one with `can_ask_to_join`) to let this
    /// person join its shared group as a new person. `name`: what its screen shows and what
    /// teammates will see for this person (else the screen shows this device's model).
    /// Returns once the request is on its way (both screens show the number); the answer
    /// arrives as `CoreEvent::JoinRequestAnswered { id, .. }`. Fails with `NotFound` if the
    /// device is gone, `Invalid` if it takes no requests (not in a group, or an older build),
    /// `Timeout`/`Io`/`Closed` if it cannot be reached or does not understand the request.
    pub async fn ask_to_join(
        &self,
        nearby_id: &str,
        name: Option<String>,
    ) -> Result<OutgoingJoinRequest> {
        let i = self.inner.clone();
        if !i.gate.is_allowed() {
            return Err(CoreError::NetworkNotAllowed);
        }
        let (endpoints, _model, takes) = i
            .nearby_endpoints(nearby_id)
            .ok_or_else(|| CoreError::NotFound(format!("nearby device {nearby_id}")))?;
        if !takes {
            return Err(CoreError::Invalid(
                "that device takes no join requests".into(),
            ));
        }
        let name = name.filter(|n| has_visible_char(n));
        let shown = name.clone().unwrap_or_else(|| i.model_shown());
        let mut last = CoreError::NotFound(format!("nearby device {nearby_id}"));
        let mut conn = None;
        for ep in &endpoints {
            match dial_endpoint(ep, i.tuning.connect_timeout, &SocketOptions::default()).await {
                Ok(c) => {
                    conn = Some((c, ep.clone()));
                    break;
                }
                Err(e) => last = e,
            }
        }
        let (conn, ep) = conn.ok_or(last)?;
        let (mut tx, rx, _) = conn.into_parts();
        tx.send(Preamble::AskJoin.encode()).await?;
        let mut ch = tokio::time::timeout(
            i.tuning.handshake_timeout,
            JoinRequestChannel::initiate(tx, rx, &i.identity),
        )
        .await
        .map_err(|_| CoreError::Timeout)??;
        if ch.peer == i.identity.dh_pub() {
            return Err(CoreError::Invalid("that is this device".into()));
        }
        let person = i.person_for_shared_join();
        ch.ask(&JoinRequest {
            name: shown,
            kind: i.device_kind,
            device: i.device,
            person,
        })
        .await?;
        let id = i.next_invite.fetch_add(1, Ordering::SeqCst);
        let number = ch.number;
        let cancel = CancelToken::new();
        lock(&i.invites).join_outgoing.insert(id, cancel.clone());
        let me = i.clone();
        // Tracked with the connection tasks: shutdown cancels it (and waits for it).
        i.spawn_conn(async move {
            let outcome = tokio::select! {
                _ = cancel.cancelled() => None,
                r = ch.answer(me.tuning.invite_answer_timeout + Duration::from_secs(15)) => Some(match r {
                    Ok(JoinRequestAnswer::Declined) => InviteOutcome::Declined,
                    Ok(JoinRequestAnswer::Busy) => InviteOutcome::Busy,
                    Ok(JoinRequestAnswer::AlreadyMember) => InviteOutcome::AlreadyMember,
                    Ok(JoinRequestAnswer::Refused) => InviteOutcome::Failed,
                    Ok(JoinRequestAnswer::Accepted) => {
                        match me.join_by_request(&mut ch, person, name, ep).await {
                            Ok(()) => InviteOutcome::Joined,
                            Err(e) => {
                                tracing::warn!(error = %e, "joining by request failed");
                                InviteOutcome::Failed
                            }
                        }
                    }
                    Err(_) => InviteOutcome::NoAnswer,
                }),
            };
            lock(&me.invites).join_outgoing.remove(&id);
            if let Some(outcome) = outcome {
                me.hub.emit(CoreEvent::JoinRequestAnswered { id, outcome });
            }
        });
        Ok(OutgoingJoinRequest { id, number })
    }

    /// Withdraw a request this device sent (the other device's prompt goes away).
    pub fn cancel_join_request(&self, id: u64) {
        if let Some(c) = lock(&self.inner.invites).join_outgoing.remove(&id) {
            c.cancel();
        }
    }

    /// The request waiting for an answer on this device, if any.
    pub fn pending_join_request(&self) -> Option<IncomingJoinRequest> {
        lock(&self.inner.invites)
            .join_incoming
            .as_ref()
            .filter(|p| p.decide.is_some())
            .map(|p| p.info.clone())
    }

    /// Answer the request `id`. Accept: the asker's person joins this device's shared group
    /// as a new person (one is made if there is none); returns once it is admitted. `NotFound`
    /// if the request is gone (withdrawn or timed out).
    pub async fn answer_join_request(&self, id: u64, accept: bool) -> Result<()> {
        let decide = {
            let mut st = lock(&self.inner.invites);
            match st.join_incoming.as_mut() {
                Some(p) if p.info.id == id => p.decide.take(),
                _ => None,
            }
        }
        .ok_or_else(|| CoreError::NotFound("join request".into()))?;
        if !accept {
            let _ = decide.send(JoinDecision::Decline);
            return Ok(());
        }
        let (tx, rx) = oneshot::channel();
        decide
            .send(JoinDecision::Accept { reply: tx })
            .map_err(|_| CoreError::NotFound("join request".into()))?;
        rx.await.map_err(|_| CoreError::Closed)?
    }
}

impl Inner {
    /// What a request shows when nobody typed a name: this device's model (TXT `n`).
    pub(crate) fn model_shown(&self) -> String {
        crate::node::advertised_name(self.device_kind, lock(&self.model_name).as_deref())
    }

    /// This device takes requests: it is a current member of a shared group or of My devices
    /// (not removed, not leaving). Sync being allowed is the gate's part.
    pub(crate) fn takes_join_requests(&self) -> bool {
        {
            let st = lock(&self.state);
            if st.removed || st.leaving || st.shut {
                return false;
            }
        }
        if self.in_shared() {
            return true;
        }
        matches!(self.group.config(), Ok(Some(_)))
            && self
                .store
                .membership_log()
                .is_ok_and(|l| membership::is_member(&l, &self.device))
    }

    /// Before showing a request: the asking device (with the key it used) already in my
    /// group → AlreadyMember; a device or person id it cannot have as a new person (mine, a
    /// teammate's, a device id in use) → Refuse.
    fn check_request(&self, req: &JoinRequest, peer: &Key32) -> Result<Check> {
        let plog = self.store.membership_log()?;
        let slog = if self.in_shared() {
            self.store.shared_log()?
        } else {
            Vec::new()
        };
        for log in [&slog, &plog] {
            let st = membership::derive(log);
            if st
                .members
                .iter()
                .any(|m| !m.removed && m.device == req.device && m.dh_pub == *peer)
            {
                return Ok(Check::AlreadyMember);
            }
        }
        let me = self.my_person_id();
        for log in [&slog, &plog] {
            if check_new_person(log, &self.device, &me, req.device, req.person).is_err() {
                return Ok(Check::Refuse);
            }
        }
        Ok(Check::Show)
    }

    /// A request arrived (`Preamble::AskJoin`).
    pub(crate) async fn inbound_join_request<S: FrameSender, R: FrameReceiver>(
        self: Arc<Self>,
        tx: S,
        rx: R,
    ) {
        if !self.gate.is_allowed() {
            return;
        }
        {
            let mut st = lock(&self.invites);
            let now = Instant::now();
            prune(&mut st.join_arrivals, now);
            if st.join_arrivals.len() >= MAX_JOIN_REQUESTS_PER_WINDOW {
                return;
            }
            st.join_arrivals.push_back(now);
        }
        let Ok(Ok(mut ch)) = tokio::time::timeout(
            self.tuning.handshake_timeout,
            JoinRequestChannel::respond(tx, rx, &self.identity),
        )
        .await
        else {
            return;
        };
        if ch.peer == self.identity.dh_pub() {
            return;
        }
        // A request of another version is refused inside `read_request`.
        let Ok(req) = ch.read_request().await else {
            return;
        };
        if !self.takes_join_requests() {
            ch.refuse().await;
            return;
        }
        let (muted, too_many) = {
            let mut st = lock(&self.invites);
            let now = Instant::now();
            st.join_muted.retain(|_, until| *until > now);
            let muted = st.join_muted.contains_key(&ch.peer);
            let q = st.join_from.entry(ch.peer).or_default();
            prune(q, now);
            let too_many = q.len() >= MAX_REQUESTS_PER_DEVICE;
            if !too_many {
                q.push_back(now);
            }
            st.join_from.retain(|_, q| !q.is_empty());
            (muted, too_many)
        };
        if muted {
            ch.decline(false).await;
            return;
        }
        if too_many {
            ch.decline(true).await;
            return;
        }
        match self.check_request(&req, &ch.peer) {
            Ok(Check::Show) => {}
            Ok(Check::AlreadyMember) => {
                ch.already_member().await;
                return;
            }
            Ok(Check::Refuse) | Err(_) => {
                ch.refuse().await;
                return;
            }
        }
        let id = self.next_invite.fetch_add(1, Ordering::SeqCst);
        let (dtx, drx) = oneshot::channel();
        let info = IncomingJoinRequest {
            id,
            from_name: req.name.clone(),
            from_kind: req.kind,
            number: ch.number,
        };
        let busy = {
            let mut st = lock(&self.invites);
            // One prompt at a time: a request or an invitation.
            if st.join_incoming.is_some() || st.incoming.is_some() || lock(&self.state).shut {
                true
            } else {
                st.join_incoming = Some(PendingJoin {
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
        self.hub.emit(CoreEvent::JoinRequestReceived {
            id,
            from_name: info.from_name.clone(),
            from_kind: info.from_kind,
            number: info.number,
        });
        let decision = tokio::select! {
            d = tokio::time::timeout(self.tuning.invite_answer_timeout, drx) => d.ok().and_then(|r| r.ok()),
            _ = ch.closed() => None,
        };
        {
            let mut st = lock(&self.invites);
            if st.join_incoming.as_ref().is_some_and(|p| p.info.id == id) {
                st.join_incoming = None;
            }
        }
        match decision {
            None => {}
            Some(JoinDecision::Decline) => {
                ch.decline(false).await;
                lock(&self.invites)
                    .join_muted
                    .insert(ch.peer, Instant::now() + DECLINE_MUTE);
            }
            Some(JoinDecision::Accept { reply }) => {
                let r = self.admit_requester(&mut ch, &req).await;
                if let Err(e) = &r {
                    tracing::warn!(error = %e, "the asking device could not be added");
                    ch.refuse().await;
                }
                let _ = reply.send(r);
            }
        }
        self.hub.emit(CoreEvent::JoinRequestClosed { id });
    }

    /// The member accepted: get the asker's keys, add it to the shared group as a new person
    /// (made now if there is none) the way an accepted invitation is added, then the welcome.
    async fn admit_requester<S: FrameSender, R: FrameReceiver>(
        self: &Arc<Self>,
        ch: &mut JoinRequestChannel<S, R>,
        req: &JoinRequest,
    ) -> Result<()> {
        if lock(&self.state).shut {
            return Err(CoreError::Closed);
        }
        // Checked again: the group may have changed while the prompt was shown.
        if !self.takes_join_requests() {
            return Err(CoreError::NoGroup);
        }
        if self.check_request(req, &ch.peer)? != Check::Show {
            return Err(CoreError::Invalid(
                "the asking device cannot be added".into(),
            ));
        }
        let joiner = ch.accept().await?;
        // Never one of my devices: the claim is checked without my My devices.
        let (cfg, log) = self.admit_member(&joiner, false, false).await?;
        ch.welcome(&self.store.device_name(), &cfg, log).await
    }

    /// Accepted by the member: send this device's keys, get the welcome and move my whole
    /// person into that shared group (as accepting a shared-group invitation does).
    async fn join_by_request<S: FrameSender, R: FrameReceiver>(
        self: &Arc<Self>,
        ch: &mut JoinRequestChannel<S, R>,
        person: DeviceId,
        name: Option<String>,
        ep: Endpoint,
    ) -> Result<()> {
        {
            let st = lock(&self.state);
            if st.shut {
                return Err(CoreError::Closed);
            }
            if !st.network_allowed {
                return Err(CoreError::NetworkNotAllowed);
            }
        }
        if self.person_for_shared_join() != person {
            return Err(CoreError::Invalid(
                "this device changed person while asking".into(),
            ));
        }
        let (_admitter, cfg, log) = ch
            .join(
                &self.identity,
                &self.store.device_name(),
                self.device_kind,
                person,
            )
            .await?;
        self.enter_shared_by_join(&cfg, &log).await?;
        if let Some(n) = name {
            Node {
                inner: self.clone(),
            }
            .set_person_name(&n)?;
        }
        self.add_static_shared(ep)?;
        Ok(())
    }

    /// Shutdown: requests sent from here are withdrawn and the one on screen goes away (its
    /// asker hears nothing more: no answer).
    pub(crate) fn end_join_requests(&self) {
        let (outgoing, incoming) = {
            let mut st = lock(&self.invites);
            let out: Vec<CancelToken> = st.join_outgoing.drain().map(|(_, c)| c).collect();
            let inc = st.join_incoming.as_mut().and_then(|p| p.decide.take());
            (out, inc)
        };
        for c in outgoing {
            c.cancel();
        }
        drop(incoming);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NodeConfig;
    use lp_crypto::MemorySecretStore;
    use std::net::{IpAddr, Ipv4Addr};

    #[derive(Default)]
    struct Rec(std::sync::Mutex<Vec<CoreEvent>>);
    impl EventSink for Rec {
        fn emit(&self, e: CoreEvent) {
            self.0.lock().unwrap().push(e);
        }
    }

    async fn start(dir: &std::path::Path, name: &str) -> Node {
        let mut cfg = NodeConfig::new(
            dir,
            name,
            Arc::new(MemorySecretStore::new()),
            Arc::new(Rec::default()),
        );
        cfg.listen_addr = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        cfg.tuning.kdf = lp_crypto::KdfParams::INSECURE_TEST;
        cfg.tuning.maintenance_interval = None;
        cfg.tuning.invite_answer_timeout = Duration::from_secs(5);
        let n = Node::start(cfg).await.unwrap();
        n.wait_listening(Duration::from_secs(5)).await.unwrap();
        n
    }

    fn peer_of(n: &Node) -> DiscoveredPeer {
        let info = n.discovery_info().unwrap();
        let has = |k: &str| info.txt.iter().any(|(key, v)| key == k && v == "1");
        DiscoveredPeer {
            host: "127.0.0.1".into(),
            port: info.port,
            instance_name: Some(info.instance_name.clone()),
            invites: has("i"),
            join_requests: has("j"),
            ..Default::default()
        }
    }

    // Case: M's window already holds 10 requests that reached the handshake: first all from
    // now, then all from exactly 10 minutes ago. J asks each time.
    // Expected: with 10 recent ones J's request is closed before the handshake (ask_to_join
    // fails, no prompt, still 10); with 10 old ones they are dropped and J's request is shown
    // (1 left: J's).
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn the_request_window_slides() {
        let Some(old) = Instant::now().checked_sub(INVITE_WINDOW) else {
            return; // machine up for less than 10 minutes: cannot build an old Instant
        };
        let root = tempfile::tempdir().unwrap();
        let m = start(&root.path().join("m"), "M").await;
        let j = start(&root.path().join("j"), "J").await;
        m.create_team("correct horse battery", None).await.unwrap();
        j.peers_changed(vec![peer_of(&m)]);
        let id = j.nearby_devices()[0].id.clone();
        lock(&m.inner.invites).join_arrivals = std::iter::repeat_n(Instant::now(), 10).collect();
        assert!(
            j.ask_to_join(&id, None).await.is_err(),
            "closed before the handshake"
        );
        assert!(m.pending_join_request().is_none());
        assert_eq!(lock(&m.inner.invites).join_arrivals.len(), 10);

        lock(&m.inner.invites).join_arrivals = std::iter::repeat_n(old, 10).collect();
        j.ask_to_join(&id, None).await.unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while m.pending_join_request().is_none() {
            assert!(Instant::now() < deadline, "shown");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(lock(&m.inner.invites).join_arrivals.len(), 1);
        j.shutdown().await;
        m.shutdown().await;
    }

    // Case: the documented limits.
    // Expected: 10 requests per 10 minutes reach the handshake, 3 per device; the window and
    // the decline mute are the invitation's (10 minutes each).
    #[test]
    fn limits() {
        assert_eq!(MAX_JOIN_REQUESTS_PER_WINDOW, 10);
        assert_eq!(MAX_REQUESTS_PER_DEVICE, 3);
        assert_eq!(INVITE_WINDOW, Duration::from_secs(600));
        assert_eq!(DECLINE_MUTE, Duration::from_secs(600));
    }
}
