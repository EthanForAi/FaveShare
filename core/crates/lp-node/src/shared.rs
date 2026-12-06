//! The shared group belongs to the person (`docs/design-shared-groups.md`): joining, leaving,
//! keeping all of my devices in it, the register my devices exchange about it, and the
//! migration of 1.0 groups that mixed My devices and teammates.

use crate::layer::Layer;
use crate::node::{blocking_on, lock, Inner, LEAVE_PUSH_GRACE, SETTING_LAST_GROUP};
use lp_crypto::membership;
use lp_crypto::{sign_entry, GroupConfig};
use lp_model::bytes::{from_cbor, to_cbor, vec_bytes};
use lp_model::{
    CoreError, CoreEvent, DeviceId, EventSink, Hlc, MemberEntry, MemberOp, Result, SyncStore,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// When this person's shared group last changed here (`Hlc`), and the id of the shared group
/// this device was last in (to reset Team sharing when it changes).
pub(crate) const SETTING_SHARED_HLC: &str = "shared.hlc";
pub(crate) const SETTING_SHARED_LAST: &str = "shared.last_id";

/// The register my devices exchange over My devices sessions.
#[derive(Serialize, Deserialize)]
struct SharedState {
    hlc: u64,
    #[serde(default)]
    group: Option<Bundle>,
}

/// A group's configuration and log, handed to another device of the same person.
#[derive(Serialize, Deserialize)]
struct Bundle {
    #[serde(with = "vec_bytes")]
    config: Vec<u8>,
    log: Vec<MemberEntry>,
}

impl Inner {
    fn shared_hlc(&self) -> u64 {
        self.store
            .get_setting(SETTING_SHARED_HLC)
            .ok()
            .flatten()
            .and_then(|v| v.as_u64())
            .unwrap_or(0)
    }

    pub(crate) fn set_shared_hlc(&self, h: u64) -> Result<()> {
        self.store
            .set_setting(SETTING_SHARED_HLC, &serde_json::Value::from(h))
    }

    /// Mark the person's shared group as changed here now (my other devices follow).
    fn touch_shared(&self) -> Result<()> {
        let now = self.store.now_hlc().0;
        self.set_shared_hlc(now.max(self.shared_hlc() + 1))
    }

    fn bundle(&self, l: Layer) -> Option<Bundle> {
        let cfg = self.mgr(l).config().ok()??;
        Some(Bundle {
            config: cfg.to_bytes().ok()?.to_vec(),
            log: self.log_of(l).ok()?,
        })
    }

    // ------------------------------------------------------------ register (over My devices)

    /// What a My devices session sends: the person's shared group as this device knows it.
    pub(crate) fn shared_state_blob(&self) -> Option<Vec<u8>> {
        let departing = lock(&self.state).departing_shared;
        let st = SharedState {
            hlc: self.shared_hlc(),
            group: if self.in_shared() && !departing {
                self.bundle(Layer::Shared)
            } else {
                None
            },
        };
        to_cbor(&st).ok()
    }

    /// Another of my devices told what my person's shared group is. The newer change wins
    /// (ties: the larger group id); the same group's logs and configurations merge.
    pub(crate) fn apply_shared_state(
        self: &Arc<Self>,
        blob: &[u8],
        from: &DeviceId,
    ) -> Result<bool> {
        let plog = self.store.membership_log()?;
        // Not while this device is leaving (it would take back what it is leaving), and only
        // from another current member of my My devices.
        if *from == self.device || lock(&self.state).leaving || !membership::is_member(&plog, from)
        {
            return Ok(false);
        }
        let st: SharedState =
            from_cbor(blob).map_err(|_| CoreError::Protocol("malformed shared state".into()))?;
        let _change = lock(&self.shared_change);
        let local = self.shared_hlc();
        let mine = self.shared.config()?.filter(|_| self.in_shared());
        let theirs = match &st.group {
            Some(b) => Some((GroupConfig::from_bytes(&b.config)?, &b.log)),
            None => None,
        };
        // Same group: keep both sides' logs and the newest configuration.
        if let (Some(m), Some((t, log))) = (&mine, &theirs) {
            if m.group_id == t.group_id {
                let changed = self.merge_shared(log, &st.group.as_ref().unwrap().config)?;
                if st.hlc > local {
                    self.set_shared_hlc(st.hlc)?;
                }
                return Ok(changed);
            }
        }
        let newer = st.hlc > local
            || (st.hlc == local
                && theirs.as_ref().map(|(c, _)| c.group_id) > mine.as_ref().map(|c| c.group_id));
        if !newer {
            return Ok(false);
        }
        match theirs {
            None => {
                if self.in_shared() {
                    // Another of my devices left with my whole person: say so in the shared
                    // group too (its own sessions may not reach everyone), then forget it.
                    self.set_shared_hlc(st.hlc)?;
                    // From now on this device says "no group" too: with the same hlc, its
                    // group would otherwise win the tie on a device that already forgot it.
                    lock(&self.state).departing_shared = true;
                    let me = self.clone();
                    tokio::spawn(async move {
                        if let Err(e) = me.depart_shared().await {
                            tracing::warn!(error = %e, "leaving the shared group failed");
                        }
                        lock(&me.state).departing_shared = false;
                    });
                    return Ok(true);
                } else if self.shared.config()?.is_some() {
                    self.forget_shared()?;
                }
            }
            Some((cfg, log)) => {
                membership::verify_log(&cfg.group_id, log)?;
                if self.shared.config()?.is_some() {
                    self.forget_shared()?;
                }
                self.shared.store_config_only(&cfg)?;
                self.store.append_shared(log)?;
                self.entered_shared(cfg.group_id)?;
            }
        }
        self.set_shared_hlc(st.hlc)?;
        self.hub.emit(CoreEvent::MembersChanged);
        self.redial();
        Ok(true)
    }

    fn merge_shared(&self, log: &[MemberEntry], config: &[u8]) -> Result<bool> {
        let local = self.store.shared_log()?;
        let ok = membership::accept_members(&local, log);
        let mut changed = false;
        if !ok.is_empty() {
            self.store.append_shared(&ok)?;
            changed = true;
        }
        if lp_model::GroupAuthority::apply_group_config(&*self.shared, config)? {
            changed = true;
        }
        Ok(changed)
    }

    /// The shared group changed (joined, switched): nothing shared in another group stays
    /// shared here.
    pub(crate) fn entered_shared(&self, group_id: [u8; 16]) -> Result<()> {
        let hex = lp_model::bytes::to_hex(&group_id);
        let prev = self
            .store
            .get_setting(SETTING_SHARED_LAST)?
            .and_then(|v| v.as_str().map(str::to_string));
        if prev.is_some_and(|p| p != hex) {
            let me = self.my_person_id();
            let n = self.store.reset_sharing(me)?;
            tracing::info!(changed = n, "switched shared group: everything is Only me");
        }
        self.store
            .set_setting(SETTING_SHARED_LAST, &serde_json::Value::from(hex))
    }

    // ------------------------------------------------------------ the person in the group

    /// [`Inner::sync_person_in_shared`] under `shared_change`, for callers that do not hold it:
    /// what it reads must not change before it appends (a whole-person leave signing this
    /// person's removals at the same time would miss a device added from the older log).
    pub(crate) fn keep_person_in_shared(&self) -> Result<bool> {
        let _change = lock(&self.shared_change);
        self.sync_person_in_shared()
    }

    /// Keep the shared group's view of my person equal to My devices: every current device of
    /// mine is in it, no device that left My devices stays in it. Any of my devices does this
    /// (duplicates are no-ops). Returns whether entries were added. Call with `shared_change`
    /// held ([`Inner::keep_person_in_shared`] takes it).
    pub(crate) fn sync_person_in_shared(&self) -> Result<bool> {
        if !self.in_shared() {
            return Ok(false);
        }
        let plog = self.store.membership_log()?;
        let slog = self.store.shared_log()?;
        let p = membership::derive(&plog);
        let s = membership::derive(&slog);
        let me = self.my_person_id();
        let mut entries = Vec::new();
        let mut t = self.store.now_hlc();
        if p.founder.is_some() {
            for m in p
                .members
                .iter()
                .filter(|m| !m.removed && m.device != self.device)
            {
                match s.member(&m.device) {
                    Some(sm) if !sm.removed && sm.person == me => {}
                    // In the shared group as another person's device: it became mine after that
                    // ("Add my device" invitation or code), so it moves to my person (Remove,
                    // then Add as mine). Its own leave and its old person's devices may not
                    // reach the group, and an Add of a current member changes nothing. If its
                    // admission there is the newer one, it is my My devices entry that is stale
                    // (it left me, the removal has not reached me): it stays theirs.
                    Some(sm) if !sm.removed => {
                        if admitted_at(&plog, &p, &m.device) > admitted_at(&slog, &s, &m.device) {
                            entries.push(sign_entry(
                                &self.identity,
                                MemberOp::Remove { device: m.device },
                                t,
                            ));
                            t = Hlc(t.0 + 1);
                            entries.push(self.add_as_mine(m, me, t));
                            t = Hlc(t.0 + 1);
                        }
                    }
                    _ => {
                        entries.push(self.add_as_mine(m, me, t));
                        t = Hlc(t.0 + 1);
                    }
                }
            }
        }
        for m in s
            .members
            .iter()
            .filter(|m| !m.removed && m.person == me && m.device != self.device)
        {
            if !p.is_member(&m.device) {
                entries.push(sign_entry(
                    &self.identity,
                    MemberOp::Remove { device: m.device },
                    t,
                ));
                t = Hlc(t.0 + 1);
            }
        }
        // My person's name, as my own devices know it, for my teammates too.
        let pname = p.people().name_of(&me).map(str::to_string);
        if let Some(n) = pname {
            if s.people().name_of(&me) != Some(n.as_str()) {
                entries.push(sign_entry(
                    &self.identity,
                    MemberOp::PersonName {
                        person: me,
                        name: n,
                    },
                    t,
                ));
            }
        }
        if entries.is_empty() {
            return Ok(false);
        }
        let ok = membership::accept_members(&slog, &entries);
        self.store.append_shared(&ok)?;
        Ok(!ok.is_empty())
    }

    /// `Add` of `m` (a device of my My devices) to the shared group as my person's.
    fn add_as_mine(&self, m: &lp_model::Member, me: DeviceId, t: Hlc) -> MemberEntry {
        sign_entry(
            &self.identity,
            MemberOp::Add {
                device: m.device,
                name: m.name.clone(),
                kind: m.kind,
                sign_pub: m.sign_pub,
                dh_pub: m.dh_pub,
                person: Some(me),
            },
            t,
        )
    }

    /// Make My devices for this device if it has none (it is in a shared group, or alone), so
    /// it can add another device of its own. Its person id stays the same. Runs Argon2id.
    pub(crate) fn ensure_personal_now(&self) -> Result<()> {
        if self.group.config()?.is_some() && !lock(&self.state).removed {
            return Ok(());
        }
        let person = self.my_person_id();
        if self.group.config()?.is_some() {
            self.group.clear_group()?;
        }
        self.store.clear_membership_log()?;
        let (cfg, entry) = self.group.create_group_as(
            &crate::invite::random_password(),
            &self.store.device_name(),
            self.device_kind,
            self.store.now_hlc(),
            self.tuning.kdf,
            true,
            Some(person),
        )?;
        self.store.append_members(&[entry])?;
        self.set_removed(false)?;
        self.store.set_setting(
            SETTING_LAST_GROUP,
            &serde_json::Value::from(lp_model::bytes::to_hex(&cfg.group_id)),
        )?;
        self.copy_person_name_to_personal()?;
        Ok(())
    }

    /// My person's name, if teammates know it (shared group), written into My devices too, so a
    /// device linked to them knows it at once instead of only once the shared group reaches it.
    /// Called whenever My devices are made for a device that is already in a shared group.
    pub(crate) fn copy_person_name_to_personal(&self) -> Result<()> {
        let person = self.my_person_id();
        let shared_people = membership::derive(&self.store.shared_log()?).people();
        let Some(n) = shared_people.name_of(&person) else {
            return Ok(());
        };
        let log = self.store.membership_log()?;
        if !membership::is_member(&log, &self.device)
            || membership::people(&log).name_of(&person) == Some(n)
        {
            return Ok(());
        }
        let e = sign_entry(
            &self.identity,
            MemberOp::PersonName {
                person,
                name: n.to_string(),
            },
            self.store.now_hlc(),
        );
        let ok = membership::accept_members(&log, std::slice::from_ref(&e));
        self.store.append_members(&ok)?;
        Ok(())
    }

    /// Make a shared group for my person (random password nobody needs); all my devices join.
    pub(crate) async fn create_shared(self: &Arc<Self>) -> Result<()> {
        let me = self.clone();
        blocking_on(move || me.create_shared_now()).await
    }

    /// [`Inner::create_shared`] on this thread (runs Argon2id: call from a blocking context
    /// or accept the short pause).
    pub(crate) fn create_shared_now(&self) -> Result<()> {
        let _change = lock(&self.shared_change);
        let person = self.my_person_id();
        if self.shared.config()?.is_some() {
            self.shared.clear_group()?;
        }
        self.store.clear_shared_log()?;
        let (cfg, entry) = self.shared.create_group_as(
            &crate::invite::random_password(),
            &self.store.device_name(),
            self.device_kind,
            self.store.now_hlc(),
            self.tuning.kdf,
            true,
            Some(person),
        )?;
        self.store.append_shared(&[entry])?;
        self.entered_shared(cfg.group_id)?;
        // Stamped before my other devices hear of it (sync_person_in_shared pushes the state).
        self.touch_shared()?;
        self.sync_person_in_shared()?;
        self.hub.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// Joined a shared group by invitation: store it, add all my devices, tell them.
    pub(crate) fn joined_shared(
        self: &Arc<Self>,
        cfg: &GroupConfig,
        log: &[MemberEntry],
    ) -> Result<()> {
        let _change = lock(&self.shared_change);
        self.joined_shared_locked(cfg, log)
    }

    /// `joined_shared` with `shared_change` already held.
    fn joined_shared_locked(
        self: &Arc<Self>,
        cfg: &GroupConfig,
        log: &[MemberEntry],
    ) -> Result<()> {
        if self.shared.config()?.is_some() {
            self.forget_shared()?;
        }
        self.shared.store_config_only(cfg)?;
        self.store.append_shared(log)?;
        self.entered_shared(cfg.group_id)?;
        // Stamped before my other devices hear of it (sync_person_in_shared pushes the state).
        self.touch_shared()?;
        self.sync_person_in_shared()?;
        self.hub.emit(CoreEvent::MembersChanged);
        self.redial();
        Ok(())
    }

    /// The person this device joins a shared group as: its My devices person, or itself when
    /// another device removed it from My devices (it is nobody's device any more).
    pub(crate) fn person_for_shared_join(&self) -> lp_model::DeviceId {
        if lock(&self.state).removed {
            self.device
        } else {
            self.my_person_id()
        }
    }

    /// A join (password, code or nearby invitation) admitted my person into the shared group
    /// `cfg`: switch to it, leaving the one my person was in. If my person is already in that
    /// very group (a second invitation or code into it), stay: merge the welcome into what is
    /// stored. Leaving first would sign my whole person's removal there, and that removal
    /// reaches the group and takes my person out right after "joining" it.
    pub(crate) async fn enter_shared_by_join(
        self: &Arc<Self>,
        cfg: &GroupConfig,
        log: &[MemberEntry],
    ) -> Result<()> {
        // Removed from My devices: that group is over for this device (it joined as its own
        // person, see `person_for_shared_join`); forget it as a join as someone's device does.
        if lock(&self.state).removed && self.group.config()?.is_some() {
            self.forget_group()?;
        }
        {
            // Decided and done under `shared_change`: the same group may have just arrived from
            // another of my devices (merge), or nothing is there yet (store it).
            let _change = lock(&self.shared_change);
            let same = self.in_shared()
                && self
                    .shared
                    .config()?
                    .is_some_and(|c| c.group_id == cfg.group_id);
            if same
                || self
                    .shared
                    .config()?
                    .is_some_and(|c| c.group_id == cfg.group_id)
            {
                if self.merge_shared(log, &cfg.to_bytes()?)? {
                    self.hub.emit(CoreEvent::MembersChanged);
                }
                self.sync_person_in_shared()?;
                if self.in_shared() {
                    return Ok(());
                }
            }
            if !self.in_shared() {
                return self.joined_shared_locked(cfg, log);
            }
        }
        // In another shared group: leave it with my whole person (awaits), then join.
        self.leave_shared_person().await?;
        self.joined_shared(cfg, log)
    }

    /// Sign `Remove` in the shared group for this device (`whole_person`: for every current
    /// device of my person first, then this one) and let running sessions push it.
    async fn sign_shared_removals(&self, whole_person: bool) -> Result<()> {
        let ok = {
            // Who is removed is read and signed under `shared_change`: `keep_person_in_shared`
            // adding one of my devices meanwhile would leave it in the group.
            let _change = lock(&self.shared_change);
            let log = self.store.shared_log()?;
            let mut devices: Vec<DeviceId> = Vec::new();
            if whole_person {
                let me = self.my_person_id();
                devices = membership::derive(&log)
                    .members
                    .iter()
                    .filter(|m| !m.removed && m.person == me && m.device != self.device)
                    .map(|m| m.device)
                    .collect();
            }
            devices.push(self.device); // last: after it nothing signed here would count
            let mut t = self.store.now_hlc();
            let mut entries = Vec::new();
            for d in devices {
                entries.push(sign_entry(
                    &self.identity,
                    MemberOp::Remove { device: d },
                    t,
                ));
                t = Hlc(t.0 + 1);
            }
            let ok = membership::accept_members(&log, &entries);
            if !ok.is_empty() {
                self.store.append_shared(&ok)?;
            }
            ok
        };
        if !ok.is_empty() {
            // Wake every session so each pushes the removals now.
            self.hub.emit(CoreEvent::MembersChanged);
            if self.has_sessions(Layer::Shared) {
                tokio::time::sleep(LEAVE_PUSH_GRACE).await;
            }
        }
        Ok(())
    }

    /// Sign my whole person's removal in the shared group, let sessions push it, forget the
    /// group (the register is not touched).
    pub(crate) async fn depart_shared(self: &Arc<Self>) -> Result<()> {
        if self.in_shared() {
            self.sign_shared_removals(true).await?;
        }
        if self.shared.config()?.is_some() {
            self.forget_shared()?;
        }
        self.hub.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// Leave the shared group with all of my devices; they stay linked.
    pub(crate) async fn leave_shared_person(self: &Arc<Self>) -> Result<()> {
        if !self.in_shared() {
            if self.shared.config()?.is_some() {
                self.forget_shared()?;
                self.touch_shared()?;
                return Ok(());
            }
            return Err(CoreError::NoGroup);
        }
        self.sign_shared_removals(true).await?;
        self.forget_shared()?;
        self.touch_shared()?;
        self.hub.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// This device alone leaves the shared group (it leaves My devices too, or joins another
    /// person): my other devices stay in it.
    pub(crate) async fn leave_shared_device(self: &Arc<Self>) -> Result<()> {
        if self.in_shared() {
            self.sign_shared_removals(false).await?;
        }
        if self.shared.config()?.is_some() {
            self.forget_shared()?;
        }
        self.set_shared_hlc(0)?;
        Ok(())
    }

    /// Drop the shared group here: sessions, dialers, configuration and log. My devices stay.
    pub(crate) fn forget_shared(&self) -> Result<()> {
        {
            let mut st = lock(&self.state);
            for s in st.sessions.values().filter(|s| s.layer == Layer::Shared) {
                s.cancel.cancel();
            }
            st.dialers.retain(|_, d| d.layer != Layer::Shared);
        }
        self.shared.clear_group()?;
        self.store.clear_shared_log()?;
        self.store.set_setting(
            crate::node::SETTING_STATIC_SHARED,
            &serde_json::Value::from(Vec::<String>::new()),
        )?;
        Ok(())
    }

    /// The shared group's log says this device is no longer in it: a teammate removed my
    /// person (or this device of it), one of my devices unlinked this one, this device's old
    /// person saw it leave them, or the Remove is our own (we are leaving it).
    pub(crate) fn on_removed_from_shared(&self) {
        let _change = lock(&self.shared_change);
        // Nothing to forget, or this device is a member again (a session ends a little after
        // it learned the removal, and a join may have come in between).
        if self.shared.config().ok().flatten().is_none() || self.in_shared() {
            return;
        }
        // Only a teammate's removal of my person's device tells my other devices "my person
        // left" (they all leave then). Our own Remove: whoever signed it decides what my other
        // devices hear (this device leaving alone must not; a whole-person leave and
        // `depart_shared` set the register themselves). A Remove by one of my own devices is
        // about this device only (unlinked). A Remove that took out this device as another
        // person's, or that a person this device belonged to before signed (it saw this device
        // leave their My devices and had not seen it become mine), is no removal of my person:
        // my devices add this device again.
        let log = self.store.shared_log().unwrap_or_default();
        // While leaving My devices (to be someone else's device) this device speaks for nobody.
        let leaving = lock(&self.state).leaving;
        let tell = !leaving && removed_by_teammate(&log, &self.device, self.my_person_id());
        let r = self
            .forget_shared()
            .and_then(|_| if tell { self.touch_shared() } else { Ok(()) });
        if let Err(e) = r {
            tracing::warn!(error = %e, "cannot forget the shared group");
        }
        self.hub.emit(CoreEvent::MembersChanged);
    }

    pub(crate) fn has_sessions(&self, l: Layer) -> bool {
        lock(&self.state).sessions.values().any(|s| s.layer == l)
    }
}

/// When `device` was admitted into the group of `log` (`st` = its derivation): the `Add` that
/// made it a current member after its latest `Remove`. `None`: not a current member.
fn admitted_at(
    log: &[MemberEntry],
    st: &membership::MembershipState,
    device: &DeviceId,
) -> Option<Hlc> {
    let mut v: Vec<&MemberEntry> = log.iter().filter(|e| st.valid.contains(&e.id)).collect();
    v.sort_by_key(|e| (e.hlc, e.id));
    let mut at = None;
    for e in v {
        match &e.op {
            MemberOp::Add { device: d, .. } if d == device && at.is_none() => at = Some(e.hlc),
            MemberOp::Remove { device: d } if d == device => at = None,
            _ => {}
        }
    }
    at
}

/// Whether the latest Remove of `me` in the shared group's `log` is a teammate removing my
/// person's device: signed by a device of a person other than `my_person`, while `me` was
/// `my_person`'s device there, and not by a person `me` belonged to before (one that only saw
/// `me` leave them for `my_person`).
fn removed_by_teammate(log: &[MemberEntry], me: &DeviceId, my_person: DeviceId) -> bool {
    let st = membership::derive(log);
    let mut removes: Vec<&MemberEntry> = log
        .iter()
        .filter(|e| {
            st.valid.contains(&e.id) && matches!(&e.op, MemberOp::Remove { device } if device == me)
        })
        .collect();
    removes.sort_by_key(|e| (e.hlc, e.id));
    // The group as it was just before `e`.
    let before = |e: &MemberEntry| {
        let prior: Vec<MemberEntry> = log
            .iter()
            .filter(|x| (x.hlc, x.id) < (e.hlc, e.id))
            .cloned()
            .collect();
        membership::derive(&prior)
    };
    let Some((last, earlier)) = removes.split_last() else {
        return false;
    };
    if last.author == *me {
        return false;
    }
    let at = before(last);
    let (Some(target), Some(remover)) = (at.person_of(me), at.person_of(&last.author)) else {
        return false;
    };
    if target != my_person || remover == my_person {
        return false;
    }
    !earlier
        .iter()
        .any(|e| before(e).person_of(me) == Some(remover))
}
