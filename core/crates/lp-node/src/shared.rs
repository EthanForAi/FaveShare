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

    fn set_shared_hlc(&self, h: u64) -> Result<()> {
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
        let st = SharedState {
            hlc: self.shared_hlc(),
            group: if self.in_shared() { self.bundle(Layer::Shared) } else { None },
        };
        to_cbor(&st).ok()
    }

    /// Another of my devices told what my person's shared group is. The newer change wins
    /// (ties: the larger group id); the same group's logs and configurations merge.
    pub(crate) fn apply_shared_state(self: &Arc<Self>, blob: &[u8], from: &DeviceId) -> Result<bool> {
        let plog = self.store.membership_log()?;
        if *from == self.device || !membership::is_member(&plog, from) {
            return Ok(false);
        }
        let st: SharedState =
            from_cbor(blob).map_err(|_| CoreError::Protocol("malformed shared state".into()))?;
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
                if self.shared.config()?.is_some() {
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

    /// Keep the shared group's view of my person equal to My devices: every current device of
    /// mine is in it, no device that left My devices stays in it. Any of my devices does this
    /// (duplicates are no-ops). Returns whether entries were added.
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
            for m in p.members.iter().filter(|m| !m.removed && m.device != self.device) {
                if !s.is_member(&m.device) {
                    entries.push(sign_entry(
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
                    ));
                    t = Hlc(t.0 + 1);
                }
            }
        }
        for m in s.members.iter().filter(|m| !m.removed && m.person == me && m.device != self.device) {
            if !p.is_member(&m.device) {
                entries.push(sign_entry(&self.identity, MemberOp::Remove { device: m.device }, t));
                t = Hlc(t.0 + 1);
            }
        }
        // My person's name, as my own devices know it, for my teammates too.
        let pname = p.people().name_of(&me).map(str::to_string);
        if let Some(n) = pname {
            if s.people().name_of(&me) != Some(n.as_str()) {
                entries.push(sign_entry(&self.identity, MemberOp::PersonName { person: me, name: n }, t));
            }
        }
        if entries.is_empty() {
            return Ok(false);
        }
        let ok = membership::accept_members(&slog, &entries);
        self.store.append_shared(&ok)?;
        Ok(!ok.is_empty())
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
        // My person's name, if teammates know it, for my own devices too.
        let s = membership::derive(&self.store.shared_log()?);
        if let Some(n) = s.people().name_of(&person) {
            let log = self.store.membership_log()?;
            let e = sign_entry(&self.identity, MemberOp::PersonName { person, name: n.to_string() }, self.store.now_hlc());
            let ok = membership::accept_members(&log, std::slice::from_ref(&e));
            self.store.append_members(&ok)?;
        }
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
        self.sync_person_in_shared()?;
        self.touch_shared()?;
        self.hub.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// Joined a shared group by invitation: store it, add all my devices, tell them.
    pub(crate) fn joined_shared(&self, cfg: &GroupConfig, log: &[MemberEntry]) -> Result<()> {
        if self.shared.config()?.is_some() {
            self.forget_shared()?;
        }
        self.shared.store_config_only(cfg)?;
        self.store.append_shared(log)?;
        self.entered_shared(cfg.group_id)?;
        self.sync_person_in_shared()?;
        self.touch_shared()?;
        self.hub.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// Sign `Remove` in the shared group for `devices` (in order) and let running sessions
    /// push it.
    async fn sign_shared_removals(&self, devices: &[DeviceId]) -> Result<()> {
        let log = self.store.shared_log()?;
        let mut t = self.store.now_hlc();
        let mut entries = Vec::new();
        for d in devices {
            entries.push(sign_entry(&self.identity, MemberOp::Remove { device: *d }, t));
            t = Hlc(t.0 + 1);
        }
        let ok = membership::accept_members(&log, &entries);
        if !ok.is_empty() {
            self.store.append_shared(&ok)?;
            if self.has_sessions(Layer::Shared) {
                tokio::time::sleep(LEAVE_PUSH_GRACE).await;
            }
        }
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
        let me = self.my_person_id();
        let st = membership::derive(&self.store.shared_log()?);
        let mut devices: Vec<DeviceId> = st
            .members
            .iter()
            .filter(|m| !m.removed && m.person == me && m.device != self.device)
            .map(|m| m.device)
            .collect();
        devices.push(self.device); // last: after it nothing signed here would count
        self.sign_shared_removals(&devices).await?;
        self.forget_shared()?;
        self.touch_shared()?;
        self.hub.emit(CoreEvent::MembersChanged);
        Ok(())
    }

    /// This device alone leaves the shared group (it leaves My devices too, or joins another
    /// person): my other devices stay in it.
    pub(crate) async fn leave_shared_device(self: &Arc<Self>) -> Result<()> {
        if self.in_shared() {
            self.sign_shared_removals(&[self.device]).await?;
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

    /// The shared group's log says my person is no longer in it (a teammate removed us).
    pub(crate) fn on_removed_from_shared(&self) {
        if self.shared.config().ok().flatten().is_none() {
            return;
        }
        if let Err(e) = self.forget_shared().and_then(|_| self.touch_shared()) {
            tracing::warn!(error = %e, "cannot forget the shared group");
        }
        self.hub.emit(CoreEvent::MembersChanged);
    }

    pub(crate) fn has_sessions(&self, l: Layer) -> bool {
        lock(&self.state).sessions.values().any(|s| s.layer == l)
    }

    // ------------------------------------------------------------ 1.0 migration

    /// A 1.0 group with more than one person becomes the shared group; My devices are made
    /// from my person's devices in it (by the person's founding device, or its smallest
    /// current device) and handed to them over the shared group.
    pub(crate) fn migrate_mixed_group(&self) -> Result<()> {
        let log = self.store.membership_log()?;
        if log.is_empty() || self.shared.config()?.is_some() {
            return Ok(());
        }
        let st = membership::derive(&log);
        if st.people().count() < 2 {
            return Ok(());
        }
        let Some(cfg) = self.group.config()? else {
            return Ok(());
        };
        tracing::info!("migrating a 1.0 group with teammates: it becomes the shared group");
        self.shared.store_config_only(&cfg)?;
        self.store.append_shared(&log)?;
        self.group.clear_group()?;
        self.store.clear_membership_log()?;
        let gid = lp_model::bytes::to_hex(&cfg.group_id);
        self.store
            .set_setting(SETTING_SHARED_LAST, &serde_json::Value::from(gid))?;
        let statics = self.store.get_setting(crate::node::SETTING_STATIC_PEERS)?;
        if let Some(v) = statics {
            self.store.set_setting(crate::node::SETTING_STATIC_SHARED, &v)?;
        }
        self.store.set_setting(
            crate::node::SETTING_STATIC_PEERS,
            &serde_json::Value::from(Vec::<String>::new()),
        )?;
        self.set_shared_hlc(1)?;
        let Some(person) = st.person_of(&self.device) else {
            return Ok(());
        };
        let mine: Vec<_> = st
            .members
            .iter()
            .filter(|m| !m.removed && m.person == person)
            .cloned()
            .collect();
        let founder_current = mine.iter().any(|m| m.device == person);
        let designated = if founder_current {
            person
        } else {
            mine.iter().map(|m| m.device).min().unwrap_or(self.device)
        };
        if designated != self.device || mine.len() < 2 {
            return Ok(());
        }
        let (pcfg, founder) = self.group.create_group_as(
            &crate::invite::random_password(),
            &self.store.device_name(),
            self.device_kind,
            self.store.now_hlc(),
            self.tuning.kdf,
            true,
            Some(person),
        )?;
        let mut entries = vec![founder];
        let mut t = self.store.now_hlc();
        for m in mine.iter().filter(|m| m.device != self.device) {
            t = Hlc(t.0 + 1);
            entries.push(sign_entry(
                &self.identity,
                MemberOp::Add {
                    device: m.device,
                    name: m.name.clone(),
                    kind: m.kind,
                    sign_pub: m.sign_pub,
                    dh_pub: m.dh_pub,
                    person: Some(person),
                },
                t,
            ));
        }
        self.store.append_members(&entries)?;
        self.store.set_setting(
            SETTING_LAST_GROUP,
            &serde_json::Value::from(lp_model::bytes::to_hex(&pcfg.group_id)),
        )?;
        Ok(())
    }

    /// Over the shared group, to another device of my person that has no My devices yet (after
    /// the migration): My devices' configuration and log.
    pub(crate) fn personal_handoff_blob(&self, peer: &DeviceId) -> Option<Vec<u8>> {
        let plog = self.store.membership_log().ok()?;
        if !membership::is_member(&plog, peer) {
            return None;
        }
        let slog = self.store.shared_log().ok()?;
        let s = membership::derive(&slog);
        if s.person_of(peer)? != self.my_person_id() {
            return None;
        }
        to_cbor(&self.bundle(Layer::Personal)?).ok()
    }

    /// Received My devices from another device of my person over the shared group.
    pub(crate) fn apply_personal_handoff(&self, blob: &[u8], from: &DeviceId) -> Result<bool> {
        if self.group.config()?.is_some() {
            return Ok(false);
        }
        let slog = self.store.shared_log()?;
        let s = membership::derive(&slog);
        let me = s.person_of(&self.device);
        if me.is_none() || s.person_of(from) != me {
            return Ok(false);
        }
        let b: Bundle =
            from_cbor(blob).map_err(|_| CoreError::Protocol("malformed handoff".into()))?;
        let cfg = GroupConfig::from_bytes(&b.config)?;
        let st = membership::verify_log(&cfg.group_id, &b.log)?;
        let ok = st.member(&self.device).is_some_and(|m| {
            !m.removed && m.sign_pub == self.identity.sign_pub() && m.dh_pub == self.identity.dh_pub()
        }) && st.is_member(from);
        if !ok {
            return Ok(false);
        }
        self.group.store_config_only(&cfg)?;
        self.store.append_members(&b.log)?;
        self.store.set_setting(
            SETTING_LAST_GROUP,
            &serde_json::Value::from(lp_model::bytes::to_hex(&cfg.group_id)),
        )?;
        Ok(true)
    }
}
