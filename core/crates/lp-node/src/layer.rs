//! The two memberships of a device (`docs/design-shared-groups.md`): the personal group **P**
//! ("My devices": this person's devices, everything syncs) and the shared group **S** (other
//! people too, Team collections only). Each has its own group configuration and signed
//! membership log; a sync session runs in one of them.

use crate::node::Inner;
use lp_crypto::membership;
use lp_crypto::GroupManager;
use lp_model::{
    AssetHash, ChangeBatch, DeviceId, FavoriteRecord, GroupAuthority, Hlc, MemberEntry, MergeFn,
    PeerCursor, People, RecordId, RecordKind, Result, SyncRecord, SyncStore, VersionVector,
};
use lp_store::Store;
use std::sync::{Arc, Weak};

/// Which membership a session, dialer or operation belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Layer {
    /// My devices (the person's own group; `member_log`, `lp.group.*`).
    Personal,
    /// The shared group (`shared_member_log`, `lp.shared.*`).
    Shared,
}

impl Inner {
    pub(crate) fn mgr(&self, l: Layer) -> &Arc<GroupManager> {
        match l {
            Layer::Personal => &self.group,
            Layer::Shared => &self.shared,
        }
    }

    pub(crate) fn log_of(&self, l: Layer) -> Result<Vec<MemberEntry>> {
        match l {
            Layer::Personal => self.store.membership_log(),
            Layer::Shared => self.store.shared_log(),
        }
    }

    pub(crate) fn append_to(&self, l: Layer, entries: &[MemberEntry]) -> Result<()> {
        match l {
            Layer::Personal => self.store.append_members(entries),
            Layer::Shared => self.store.append_shared(entries),
        }
    }

    /// This device's person: the founder of its My devices group (or itself without one).
    pub(crate) fn my_person_id(&self) -> DeviceId {
        let log = self.store.membership_log().unwrap_or_default();
        let st = membership::derive(&log);
        st.person_of(&self.device)
            .or_else(|| {
                let s = self.store.shared_log().unwrap_or_default();
                membership::derive(&s).person_of(&self.device)
            })
            .unwrap_or(self.device)
    }

    /// Whether this device is a current member of the shared group.
    pub(crate) fn in_shared(&self) -> bool {
        matches!(self.shared.config(), Ok(Some(_)))
            && self
                .store
                .shared_log()
                .map(|l| membership::is_member(&l, &self.device))
                .unwrap_or(false)
    }
}

/// The store as a shared-group session sees it: the shared group's membership log instead of
/// My devices'; records, cursors and clock are the same.
pub(crate) struct SharedView(pub Arc<Store>);

impl SyncStore for SharedView {
    fn local_device(&self) -> DeviceId {
        self.0.local_device()
    }
    fn current_seq(&self) -> Result<u64> {
        self.0.current_seq()
    }
    fn changes_since(&self, after_seq: u64, limit: usize) -> Result<ChangeBatch> {
        self.0.changes_since(after_seq, limit)
    }
    fn get(&self, kind: RecordKind, id: &RecordId) -> Result<Option<SyncRecord>> {
        SyncStore::get(&*self.0, kind, id)
    }
    fn merge_put(&self, kind: RecordKind, id: &RecordId, merge: &mut MergeFn<'_>) -> Result<bool> {
        self.0.merge_put(kind, id, merge)
    }
    fn was_collected(&self, id: &RecordId) -> Result<bool> {
        self.0.was_collected(id)
    }
    fn record_index(&self) -> Result<Vec<(RecordKind, RecordId, VersionVector)>> {
        self.0.record_index()
    }
    fn favorites_with_asset(&self, hash: &AssetHash) -> Result<Option<Vec<FavoriteRecord>>> {
        self.0.favorites_with_asset(hash)
    }
    fn peer_cursor(&self, peer: &DeviceId) -> Result<PeerCursor> {
        self.0.peer_cursor(peer)
    }
    fn set_peer_cursor(&self, peer: &DeviceId, cursor: &PeerCursor) -> Result<()> {
        self.0.set_peer_cursor(peer, cursor)
    }
    fn observe_hlc(&self, hlc: Hlc) {
        self.0.observe_hlc(hlc)
    }
    fn now_hlc(&self) -> Hlc {
        self.0.now_hlc()
    }
    fn membership_log(&self) -> Result<Vec<MemberEntry>> {
        self.0.shared_log()
    }
    fn append_members(&self, entries: &[MemberEntry]) -> Result<()> {
        self.0.append_shared(entries)
    }
}

/// A session's group authority: the layer's group manager, plus
/// - in P: the person's shared group state, carried between my own devices;
/// - in S: people as seen with My devices (a device in S counts as mine only if it is in P).
pub(crate) struct LayerAuthority {
    pub inner: Weak<Inner>,
    pub layer: Layer,
}

impl LayerAuthority {
    fn mgr(&self) -> Option<Arc<GroupManager>> {
        self.inner.upgrade().map(|i| i.mgr(self.layer).clone())
    }
}

impl GroupAuthority for LayerAuthority {
    fn accept_members(
        &self,
        local_log: &[MemberEntry],
        incoming: &[MemberEntry],
    ) -> Vec<MemberEntry> {
        membership::accept_members(local_log, incoming)
    }
    fn is_member(&self, log: &[MemberEntry], device: &DeviceId) -> bool {
        membership::is_member(log, device)
    }
    fn people(&self, log: &[MemberEntry]) -> People {
        match (self.layer, self.inner.upgrade()) {
            (Layer::Shared, Some(i)) => {
                let personal = i.store.membership_log().unwrap_or_default();
                membership::people_both(&personal, log, i.device)
            }
            _ => membership::people(log),
        }
    }
    fn group_config(&self) -> Option<Vec<u8>> {
        self.mgr()?.group_config()
    }
    fn apply_group_config(&self, blob: &[u8]) -> Result<bool> {
        match self.mgr() {
            Some(m) => m.apply_group_config(blob),
            None => Ok(false),
        }
    }
    fn shared_state(&self, peer: &DeviceId) -> Option<Vec<u8>> {
        let i = self.inner.upgrade()?;
        let _ = peer;
        match self.layer {
            Layer::Personal => i.shared_state_blob(),
            Layer::Shared => None,
        }
    }
    fn apply_shared_state(&self, blob: &[u8], from: &DeviceId) -> Result<bool> {
        let Some(i) = self.inner.upgrade() else {
            return Ok(false);
        };
        match self.layer {
            Layer::Personal => i.apply_shared_state(blob, from),
            Layer::Shared => Ok(false),
        }
    }
}

/// Events of a shared-group session: being removed from the shared group is not "this device
/// was removed" (that is My devices); it only changes the members.
pub(crate) struct SharedEvents(pub Arc<dyn lp_model::EventSink>);

impl lp_model::EventSink for SharedEvents {
    fn emit(&self, event: lp_model::CoreEvent) {
        match event {
            lp_model::CoreEvent::RemovedFromGroup => {
                self.0.emit(lp_model::CoreEvent::MembersChanged)
            }
            e => self.0.emit(e),
        }
    }
}
