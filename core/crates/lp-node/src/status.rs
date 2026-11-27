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
                if all.iter().any(|o| o.device == m.device) {
                    continue;
                }
                m.person = people.person_of(&m.device);
                all.push(m);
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
                let pending = if c.sent_acked_seq >= current_seq {
                    0
                } else {
                    i.store.count_changes_after(c.sent_acked_seq)?
                };
                let st = lock(&i.state);
                (
                    peer_status(&st, &m.device, pending == 0, Self::network_ok(&st)),
                    c.last_seen,
                    pending,
                )
            };
            let online = !is_self && lock(&i.state).sessions.contains_key(&m.device);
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
            shared_epoch: if in_shared { i.shared.config()?.map(|c| c.epoch) } else { None },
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
        let in_group = (i.group.config()?.is_some() && !i.store.membership_log()?.is_empty())
            || i.in_shared();
        let peers = self.other_members()?;
        let current = i.store.current_seq()?;
        let mut pending = 0u64;
        for (_, c) in self.cursors(&peers)? {
            if c.sent_acked_seq < current {
                pending = pending.max(i.store.count_changes_after(c.sent_acked_seq)?);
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
        {
            let st = lock(&i.state);
            let net = Self::network_ok(&st);
            for (m, c) in &peers {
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
        let mut out = Vec::with_capacity(ids.len());
        for id in ids {
            let Some(seq) = i.store.last_change_seq(id)? else {
                out.push(DeliveryState::OnlyHere);
                continue;
            };
            let conflict = !i.store.conflicts(id)?.is_empty();
            let st = lock(&i.state);
            let net = Self::network_ok(&st);
            let lines: Vec<DeviceLine> = peers
                .iter()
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
