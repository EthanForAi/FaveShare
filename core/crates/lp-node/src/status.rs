//! Group state, sync status, per-favorite delivery and maintenance.

use crate::node::{lock, Node, State, SETTING_PW_RECOMMENDED};
use crate::types::*;
use lp_crypto::membership;
use lp_model::{wall_ms, AssetStore, DeviceId, Member, PeerCursor, RecordId, Result, SyncStore};
use lp_store::{LocalState, Profile};
use lp_sync::delivery::{is_stale, safe_tombstone_seq};

/// Status of one peer for this device's changes.
fn peer_status(st: &State, peer: &DeviceId, delivered: bool, network_ok: bool) -> DeviceStatus {
    if delivered {
        DeviceStatus::UpToDate
    } else if st.paused {
        DeviceStatus::Paused
    } else if !network_ok {
        DeviceStatus::WaitingForNetwork
    } else if st.version_mismatch.contains_key(peer) {
        DeviceStatus::UpdateRequired
    } else if st.sessions.contains_key(peer) {
        DeviceStatus::Sending
    } else {
        DeviceStatus::Offline
    }
}

impl Node {
    /// Current members other than this device (none without a group or after removal).
    fn other_members(&self) -> Result<Vec<Member>> {
        let i = &self.inner;
        Ok(self
            .all_members()?
            .into_iter()
            .filter(|m| !m.removed && m.device != i.device)
            .collect())
    }

    /// Every device of both memberships (removed ones flagged): My devices first, then the
    /// shared group's devices of other people. Persons as seen from here.
    fn all_members(&self) -> Result<Vec<Member>> {
        let i = &self.inner;
        let mut out: Vec<Member> = Vec::new();
        if i.group.config()?.is_some() && !lock(&i.state).removed {
            out.extend(membership::members(&i.store.membership_log()?));
        }
        if i.in_shared() {
            let people = i.store.people()?;
            for mut m in membership::members(&i.store.shared_log()?) {
                if out.iter().any(|o| o.device == m.device) {
                    continue;
                }
                m.person = people.person_of(&m.device);
                out.push(m);
            }
        }
        Ok(out)
    }

    fn network_ok(st: &State) -> bool {
        st.network_allowed && (st.foreground || !st.background_closed)
    }

    fn cursors(&self, members: &[Member]) -> Result<Vec<(Member, PeerCursor)>> {
        members
            .iter()
            .map(|m| Ok((m.clone(), self.inner.store.peer_cursor(&m.device)?)))
            .collect()
    }

    /// Whether `peer` receives this favorite at all, by the rule sessions use when they send
    /// (`lp_sync::merge::outgoing` → `People::may_see`): my own devices get everything; a
    /// teammate only Team favorites. A favorite that is not stored (or no team information)
    /// counts as going everywhere, as before.
    fn receives(
        people: &lp_model::People,
        rec: Option<&lp_model::SyncRecord>,
        peer: &DeviceId,
    ) -> bool {
        match rec {
            Some(r) if !people.is_single() => people.may_see(r, peer),
            _ => true,
        }
    }

    /// Changes after `after` that a session would actually send to `peer`: every changed record
    /// for one of my own devices; for a teammate only the ones `outgoing` lets through (Team
    /// records, and withdrawn copies of ones that stopped being shared), never Only me ones.
    fn pending_for(&self, people: &lp_model::People, peer: &Member, after: u64) -> Result<u64> {
        let i = &self.inner;
        if people.is_single() || people.person_of(&peer.device) == people.person_of(&i.device) {
            return i.store.count_changes_after(after);
        }
        let mut n = 0u64;
        let mut from = after;
        loop {
            let batch = SyncStore::changes_since(&*i.store, from, 500)?;
            n += batch
                .records
                .iter()
                .filter(|r| lp_sync::merge::outgoing(r, people, &peer.device).is_some())
                .count() as u64;
            if !batch.more || batch.last_seq <= from {
                return Ok(n);
            }
            from = batch.last_seq;
        }
    }

    /// Members, online state and per-member delivery status for the Devices screen.
    pub fn group_state(&self) -> Result<GroupState> {
        let i = &self.inner;
        let cfg = i.group.config()?;
        let log = i.store.membership_log()?;
        let people = i.store.people()?;
        let in_shared = i.in_shared();
        // My devices (with removed ones), then the shared group's devices of other people.
        let mut all = membership::derive(&log).members;
        if in_shared {
            for mut m in membership::members(&i.store.shared_log()?) {
                // A device that is one of mine is listed once, from My devices. One that was
                // mine (a removed entry there) and is now in the shared group as someone else
                // is listed from the shared group: the removed entry gives way to it.
                let existing = all.iter().position(|o| o.device == m.device);
                if existing.is_some_and(|k| !all[k].removed || m.removed) {
                    continue;
                }
                m.person = people.person_of(&m.device);
                match existing {
                    Some(k) => all[k] = m,
                    None => all.push(m),
                }
            }
        }
        let removed = lock(&i.state).removed;
        let current_seq = i.store.current_seq()?;
        let mut members = Vec::new();
        for m in &all {
            let is_self = m.device == i.device;
            let (status, last_seen, pending) = if is_self || m.removed {
                (DeviceStatus::SavedHere, lp_model::Hlc::ZERO, 0)
            } else {
                let c = i.store.peer_cursor(&m.device)?;
                // Only what this member actually receives: a teammate is never "waiting" for
                // my Only me changes.
                let pending = if c.sent_acked_seq >= current_seq {
                    0
                } else {
                    self.pending_for(&people, m, c.sent_acked_seq)?
                };
                let st = lock(&i.state);
                (
                    peer_status(&st, &m.device, pending == 0, Self::network_ok(&st)),
                    c.last_seen,
                    pending,
                )
            };
            // A removed member is never shown online (as `sync_status` does not count it),
            // even while its last session is still winding down.
            let online = !is_self && !m.removed && lock(&i.state).sessions.contains_key(&m.device);
            members.push(MemberInfo {
                device: m.device,
                name: if is_self {
                    i.store.device_name()
                } else {
                    m.name.clone()
                },
                kind: m.kind,
                is_self,
                online,
                removed: m.removed,
                status,
                last_seen,
                pending_changes: pending,
                person: m.person,
                person_name: people.name_of(&m.person).map(str::to_string),
            });
        }
        members.sort_by_key(|m| (!m.is_self, m.removed, m.name.clone()));
        let auto = cfg.as_ref().is_some_and(|c| c.auto);
        let recommended = i
            .store
            .get_setting(SETTING_PW_RECOMMENDED)?
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
            && !removed;
        let me = i.my_person_id();
        Ok(GroupState {
            in_group: (cfg.is_some() && !log.is_empty()) || in_shared,
            in_shared,
            removed,
            this_device: i.device,
            this_name: i.store.device_name(),
            epoch: cfg.as_ref().map(|c| c.epoch),
            shared_epoch: if in_shared {
                i.shared.config()?.map(|c| c.epoch)
            } else {
                None
            },
            members,
            password_change_recommended: recommended && !auto,
            password_known: !auto && i.group.stored_password()?.is_some(),
            auto_password: auto,
            join_failures: i.join_failures.load(std::sync::atomic::Ordering::SeqCst),
            short_code: i.short_code.clone(),
            my_person: me,
            my_person_name: people.name_of(&me).map(str::to_string),
            is_team: in_shared && people.count() > 1,
        })
    }

    /// Overall sync status.
    pub fn sync_status(&self) -> Result<SyncStatus> {
        let i = &self.inner;
        let in_group =
            (i.group.config()?.is_some() && !i.store.membership_log()?.is_empty()) || i.in_shared();
        let peers = self.other_members()?;
        let current = i.store.current_seq()?;
        let people = i.store.people()?;
        let mut pending = 0u64;
        for (m, c) in self.cursors(&peers)? {
            if c.sent_acked_seq < current {
                pending = pending.max(self.pending_for(&people, &m, c.sent_acked_seq)?);
            }
        }
        let st = lock(&i.state);
        let online = peers
            .iter()
            .filter(|m| st.sessions.contains_key(&m.device))
            .count() as u32;
        let transfers: usize = st.sessions.values().map(|s| s.sink.inflight()).sum();
        let phase = if !in_group {
            SyncPhase::NoGroup
        } else if st.removed {
            SyncPhase::RemovedFromGroup
        } else if st.paused {
            SyncPhase::Paused
        } else if !Self::network_ok(&st) {
            SyncPhase::WaitingForNetwork
        } else if !peers.is_empty() && online == 0 {
            SyncPhase::Offline
        } else if pending > 0 || transfers > 0 {
            SyncPhase::Syncing
        } else {
            SyncPhase::UpToDate
        };
        Ok(SyncStatus {
            phase,
            online_peers: online,
            total_peers: peers.len() as u32,
            pending_changes: pending,
            transfers_in_flight: transfers as u32,
        })
    }

    /// Delivery of one favorite with a line per device (this device first).
    pub fn delivery(&self, favorite: &RecordId) -> Result<FavoriteDelivery> {
        let i = &self.inner;
        let d = i.store.favorite(favorite)?;
        let seq = d.summary.last_change_seq;
        let here = match d.summary.local_state {
            LocalState::None | LocalState::Local => DeviceStatus::SavedHere,
            LocalState::Remote => DeviceStatus::DownloadsWhenOpened,
            LocalState::Downloading { have } => DeviceStatus::Downloading {
                have,
                total: d.summary.byte_size.unwrap_or(0),
            },
        };
        let mut lines = vec![DeviceLine {
            device: i.device,
            name: i.store.device_name(),
            kind: i.device_kind,
            is_self: true,
            status: here,
        }];
        let peers = self.cursors(&self.other_members()?)?;
        let people = i.store.people()?;
        let rec = SyncStore::get(&*i.store, lp_model::RecordKind::Favorite, favorite)?;
        {
            let st = lock(&i.state);
            let net = Self::network_ok(&st);
            // "Where it lives": only devices that get this favorite (an Only me one never lists
            // a teammate's device).
            for (m, c) in peers
                .iter()
                .filter(|(m, _)| Self::receives(&people, rec.as_ref(), &m.device))
            {
                let delivered = lp_sync::is_delivered(seq, c.sent_acked_seq);
                lines.push(DeviceLine {
                    device: m.device,
                    name: m.name.clone(),
                    kind: m.kind,
                    is_self: false,
                    status: peer_status(&st, &m.device, delivered, net),
                });
            }
        }
        let state = summarize(d.summary.has_conflict, &lines[1..]);
        Ok(FavoriteDelivery { state, lines })
    }

    /// Delivery badges for a page of favorites (same order as `ids`; unknown ids → `OnlyHere`).
    pub fn delivery_states(&self, ids: &[RecordId]) -> Result<Vec<DeliveryState>> {
        let i = &self.inner;
        let peers = self.cursors(&self.other_members()?)?;
        let people = i.store.people()?;
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(seq) = i.store.last_change_seq(id)? else {
                out.push(DeliveryState::OnlyHere);
                continue;
            };
            let conflict = !i.store.conflicts(id)?.is_empty();
            // Only devices that get this favorite: an Only me one with only teammates around
            // is "Only here", not "Synced".
            let rec = if people.is_single() {
                None
            } else {
                SyncStore::get(&*i.store, lp_model::RecordKind::Favorite, id)?
            };
            let st = lock(&i.state);
            let net = Self::network_ok(&st);
            let lines: Vec<DeviceLine> = peers
                .iter()
                .filter(|(m, _)| Self::receives(&people, rec.as_ref(), &m.device))
                .map(|(m, c)| DeviceLine {
                    device: m.device,
                    name: String::new(),
                    kind: m.kind,
                    is_self: false,
                    status: peer_status(
                        &st,
                        &m.device,
                        lp_sync::is_delivered(seq, c.sent_acked_seq),
                        net,
                    ),
                })
                .collect();
            out.push(summarize(conflict, &lines));
        }
        Ok(out)
    }

    /// Maintenance: trash expiry (30 days), history cleanup, orphan files, change-log
    /// compaction, tombstone collection over current members (removed members do not count;
    /// members unseen for 90 days are marked stale and must do a full reconciliation), and
    /// phone eviction under space pressure. Runs periodically and on demand.
    pub async fn run_maintenance(&self) -> Result<NodeMaintenanceReport> {
        let me = self.clone();
        self.blocking(move |store| {
            let i = &me.inner;
            let now = wall_ms();
            let mut rep = NodeMaintenanceReport {
                store: store.run_maintenance(Some(now))?,
                ..Default::default()
            };
            let in_group = i.group.config()?.is_some() && !lock(&i.state).removed;
            let members = if in_group {
                me.other_members()?
            } else {
                Vec::new()
            };
            let hlc_now = store.now_hlc();
            let mut cursors = Vec::new();
            for m in &members {
                let mut c = store.peer_cursor(&m.device)?;
                if is_stale(&c, hlc_now) && !c.needs_full_reconcile {
                    c.needs_full_reconcile = true;
                    store.set_peer_cursor(&m.device, &c)?;
                    rep.members_marked_stale += 1;
                }
                cursors.push(c);
            }
            let safe = safe_tombstone_seq(&cursors, hlc_now, store.current_seq()?);
            let ids = store.collectable_tombstones(safe)?;
            if !ids.is_empty() {
                rep.tombstones_collected = store.drop_tombstones(&ids)?;
            }
            if i.profile == Profile::Phone {
                let free = store.free_space()?;
                let min = i.tuning.phone_min_free_bytes;
                if free < min {
                    rep.bytes_evicted = store.evict_for_space(min - free, now)?;
                }
            }
            Ok(rep)
        })
        .await
    }
}

fn summarize(conflict: bool, peers: &[DeviceLine]) -> DeliveryState {
    if conflict {
        DeliveryState::Conflict
    } else if peers.is_empty() {
        DeliveryState::OnlyHere
    } else if peers.iter().all(|l| l.status == DeviceStatus::UpToDate) {
        DeliveryState::Synced
    } else if peers.iter().any(|l| l.status == DeviceStatus::Sending) {
        DeliveryState::Sending
    } else {
        DeliveryState::Waiting
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conn::SessionSlot;
    use crate::hub::{Hub, SessionSink};
    use lp_model::DeviceKind;
    use lp_sync::CancelToken;
    use std::collections::HashMap;
    use std::sync::Arc;

    const PEER: DeviceId = DeviceId([9; 16]);

    fn slot() -> SessionSlot {
        SessionSlot {
            conn_id: 1,
            key: (true, 1),
            cancel: CancelToken::new(),
            sink: SessionSink::new(Hub::new(Arc::new(lp_model::NullSink))),
            layer: crate::layer::Layer::Personal,
        }
    }

    /// A state with the given flags; `PEER` has a session and/or a version mismatch if asked.
    fn state(paused: bool, mismatch: bool, session: bool) -> State {
        let mut st = State {
            network_allowed: true,
            foreground: true,
            background_closed: false,
            background_epoch: 0,
            paused,
            removed: false,
            leaving: false,
            departing_shared: false,
            left_pushed: 0,
            shut: false,
            sessions: HashMap::new(),
            dialers: HashMap::new(),
            version_mismatch: HashMap::new(),
            other_group: Default::default(),
        };
        if mismatch {
            st.version_mismatch.insert(PEER, 99);
        }
        if session {
            st.sessions.insert(PEER, slot());
        }
        st
    }

    // Case: every combination of (delivered, paused, network ok, version mismatch, session
    // running) for one peer.
    // Expected: the status in the row. Priority: delivered → UpToDate; then paused → Paused;
    // then no network → WaitingForNetwork; then mismatch → UpdateRequired; then a running
    // session → Sending; otherwise Offline.
    #[test]
    fn peer_status_table() {
        use DeviceStatus::*;
        // (paused, network_ok, mismatch, session) → status when NOT delivered
        let undelivered = [
            ((false, true, false, false), Offline),
            ((false, true, false, true), Sending),
            ((false, true, true, false), UpdateRequired),
            ((false, true, true, true), UpdateRequired),
            ((false, false, false, false), WaitingForNetwork),
            ((false, false, false, true), WaitingForNetwork),
            ((false, false, true, false), WaitingForNetwork),
            ((false, false, true, true), WaitingForNetwork),
            ((true, true, false, false), Paused),
            ((true, true, false, true), Paused),
            ((true, true, true, false), Paused),
            ((true, true, true, true), Paused),
            ((true, false, false, false), Paused),
            ((true, false, false, true), Paused),
            ((true, false, true, false), Paused),
            ((true, false, true, true), Paused),
        ];
        for ((paused, net, mismatch, session), want) in undelivered {
            let st = state(paused, mismatch, session);
            assert_eq!(
                peer_status(&st, &PEER, false, net),
                want,
                "undelivered: paused={paused} net={net} mismatch={mismatch} session={session}"
            );
            assert_eq!(
                peer_status(&st, &PEER, true, net),
                UpToDate,
                "delivered: paused={paused} net={net} mismatch={mismatch} session={session}"
            );
        }
    }

    // Case: another peer has the session and the version mismatch, not the one asked about.
    // Expected: Offline (sessions and mismatches are looked up per peer).
    #[test]
    fn peer_status_looks_only_at_that_peer() {
        let st = state(false, true, true);
        let other = DeviceId([1; 16]);
        assert_eq!(peer_status(&st, &other, false, true), DeviceStatus::Offline);
    }

    // Case: every combination of (network allowed, foreground, background grace ran out).
    // Expected: the network counts as usable when it is allowed and the app is in the
    // foreground or still inside the background grace period.
    #[test]
    fn network_ok_table() {
        let rows = [
            ((true, true, false), true),
            ((true, true, true), true),
            ((true, false, false), true),
            ((true, false, true), false),
            ((false, true, false), false),
            ((false, true, true), false),
            ((false, false, false), false),
            ((false, false, true), false),
        ];
        for ((allowed, fg, closed), want) in rows {
            let mut st = state(false, false, false);
            st.network_allowed = allowed;
            st.foreground = fg;
            st.background_closed = closed;
            assert_eq!(
                Node::network_ok(&st),
                want,
                "allowed={allowed} foreground={fg} background_closed={closed}"
            );
        }
    }

    fn lines(statuses: &[DeviceStatus]) -> Vec<DeviceLine> {
        statuses
            .iter()
            .enumerate()
            .map(|(i, s)| DeviceLine {
                device: DeviceId([i as u8 + 1; 16]),
                name: String::new(),
                kind: DeviceKind::Mac,
                is_self: false,
                status: *s,
            })
            .collect()
    }

    // Case: the badge for a favorite, from the conflict flag and the other devices' lines.
    // Expected: per row. Conflict wins; no other device → OnlyHere; all UpToDate → Synced;
    // otherwise any Sending → Sending; otherwise Waiting.
    #[test]
    fn summarize_table() {
        use DeliveryState as S;
        use DeviceStatus as D;
        let rows: Vec<(&str, bool, Vec<D>, S)> = vec![
            ("no peers", false, vec![], S::OnlyHere),
            ("no peers, conflict", true, vec![], S::Conflict),
            ("one up to date", false, vec![D::UpToDate], S::Synced),
            ("all up to date", false, vec![D::UpToDate; 3], S::Synced),
            (
                "conflict beats synced",
                true,
                vec![D::UpToDate],
                S::Conflict,
            ),
            (
                "conflict beats sending",
                true,
                vec![D::Sending],
                S::Conflict,
            ),
            (
                "conflict beats waiting",
                true,
                vec![D::Offline],
                S::Conflict,
            ),
            ("one sending", false, vec![D::Sending], S::Sending),
            (
                "sending and up to date",
                false,
                vec![D::UpToDate, D::Sending],
                S::Sending,
            ),
            (
                "sending beats offline",
                false,
                vec![D::Offline, D::Sending],
                S::Sending,
            ),
            (
                "sending beats update required",
                false,
                vec![D::UpdateRequired, D::Sending, D::UpToDate],
                S::Sending,
            ),
            ("one offline", false, vec![D::Offline], S::Waiting),
            (
                "offline and up to date",
                false,
                vec![D::UpToDate, D::Offline],
                S::Waiting,
            ),
            ("paused", false, vec![D::Paused, D::Paused], S::Waiting),
            (
                "waiting for network",
                false,
                vec![D::WaitingForNetwork],
                S::Waiting,
            ),
            (
                "update required",
                false,
                vec![D::UpdateRequired],
                S::Waiting,
            ),
            (
                "update required and up to date",
                false,
                vec![D::UpToDate, D::UpdateRequired],
                S::Waiting,
            ),
        ];
        for (label, conflict, statuses, want) in rows {
            assert_eq!(summarize(conflict, &lines(&statuses)), want, "{label}");
        }
    }
}
