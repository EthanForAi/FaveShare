//! In-memory `SyncStore`.

use crate::edit;
use crate::merge::{conflicts_of, normalize_favorite, purge_favorite};
use lp_model::{
    AssetRef, ChangeBatch, CollectionRecord, ConflictCopy, CoreError, CoreEvent, DeviceId,
    EventSink, FavoriteKind, FavoriteRecord, Hlc, HlcClock, MemberEntry, MergeBase, MergeFn,
    NullSink, PeerCursor, RecordId, RecordKind, Result, SyncRecord, SyncStore, VersionVector,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::Notify;

/// Start of the manual wall clock (2026-01-01, in ms).
pub const MEM_EPOCH_MS: u64 = 1_767_225_600_000;

struct Inner {
    records: BTreeMap<RecordId, (SyncRecord, u64)>,
    log: BTreeMap<u64, RecordId>,
    seq: u64,
    conflicts: BTreeMap<RecordId, Vec<ConflictCopy>>,
    cursors: BTreeMap<DeviceId, PeerCursor>,
    members: Vec<MemberEntry>,
    clock: HlcClock,
    wall_ms: u64,
    skew_ms: i64,
    next_id: u64,
    collected: std::collections::BTreeSet<RecordId>,
}

/// An in-memory [`SyncStore`] with a manual clock and local-edit helpers. Every change
/// (local edit or merge) calls `notify_one` on each subscriber, like the real core does for
/// running sessions.
pub struct MemStore {
    device: DeviceId,
    inner: Mutex<Inner>,
    events: Mutex<Arc<dyn EventSink>>,
    subscribers: Mutex<Vec<Arc<Notify>>>,
}

impl MemStore {
    pub fn new(device: DeviceId) -> Arc<Self> {
        Arc::new(MemStore {
            device,
            inner: Mutex::new(Inner {
                records: BTreeMap::new(),
                log: BTreeMap::new(),
                seq: 0,
                conflicts: BTreeMap::new(),
                cursors: BTreeMap::new(),
                members: Vec::new(),
                clock: HlcClock::new(),
                wall_ms: MEM_EPOCH_MS,
                skew_ms: 0,
                next_id: 1,
                collected: Default::default(),
            }),
            events: Mutex::new(Arc::new(NullSink)),
            subscribers: Mutex::new(Vec::new()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        match self.inner.lock() {
            Ok(g) => g,
            Err(p) => p.into_inner(),
        }
    }

    /// Send `LibraryChanged` and friends to this sink.
    pub fn set_events(&self, sink: Arc<dyn EventSink>) {
        if let Ok(mut e) = self.events.lock() {
            *e = sink;
        }
    }

    /// A notifier that fires after every change (pass as `SessionCtx::local_changes`).
    pub fn subscribe(&self) -> Arc<Notify> {
        let n = Arc::new(Notify::new());
        if let Ok(mut s) = self.subscribers.lock() {
            s.push(n.clone());
        }
        n
    }

    fn changed(&self) {
        let sink = self.events.lock().map(|e| e.clone()).ok();
        if let Some(s) = sink {
            s.emit(CoreEvent::LibraryChanged);
        }
        if let Ok(subs) = self.subscribers.lock() {
            for n in subs.iter() {
                n.notify_one();
            }
        }
    }

    // ----- clock -----

    /// Set the wall clock (ms since epoch) seen by this store.
    pub fn set_wall_ms(&self, ms: u64) {
        self.lock().wall_ms = ms;
    }
    /// Move the wall clock forward.
    pub fn advance_wall_ms(&self, ms: u64) {
        let mut g = self.lock();
        g.wall_ms = g.wall_ms.saturating_add(ms);
    }
    pub fn wall_ms(&self) -> u64 {
        self.lock().wall_ms
    }
    /// Clock skew added to the wall clock (may be negative).
    pub fn set_skew_ms(&self, skew: i64) {
        self.lock().skew_ms = skew;
    }

    fn tick(g: &mut Inner) -> Hlc {
        let wall = (g.wall_ms as i64).saturating_add(g.skew_ms).max(0) as u64;
        g.clock.tick(wall)
    }

    fn new_id(g: &mut Inner, device: &DeviceId) -> RecordId {
        // Deterministic ids for reproducible simulations: device bytes + counter.
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&device.0[..8]);
        b[8..].copy_from_slice(&g.next_id.to_be_bytes());
        g.next_id += 1;
        RecordId(b)
    }

    fn put(g: &mut Inner, rec: SyncRecord) {
        g.seq += 1;
        let seq = g.seq;
        let id = rec.id();
        if let Some((_, old)) = g.records.insert(id, (rec, seq)) {
            g.log.remove(&old);
        }
        g.log.insert(seq, id);
    }

    // ----- inspection -----

    /// Every record (including purged tombstones).
    pub fn all_records(&self) -> BTreeMap<RecordId, SyncRecord> {
        self.lock()
            .records
            .iter()
            .map(|(k, (r, _))| (*k, r.clone()))
            .collect()
    }
    pub fn favorite(&self, id: &RecordId) -> Option<FavoriteRecord> {
        match self.lock().records.get(id) {
            Some((SyncRecord::Favorite(f), _)) => Some(f.clone()),
            _ => None,
        }
    }
    pub fn collection(&self, id: &RecordId) -> Option<CollectionRecord> {
        match self.lock().records.get(id) {
            Some((SyncRecord::Collection(c), _)) => Some(c.clone()),
            _ => None,
        }
    }
    pub fn favorites(&self) -> Vec<FavoriteRecord> {
        self.lock()
            .records
            .values()
            .filter_map(|(r, _)| match r {
                SyncRecord::Favorite(f) => Some(f.clone()),
                _ => None,
            })
            .collect()
    }
    pub fn collections(&self) -> Vec<CollectionRecord> {
        self.lock()
            .records
            .values()
            .filter_map(|(r, _)| match r {
                SyncRecord::Collection(c) => Some(c.clone()),
                _ => None,
            })
            .collect()
    }
    /// Stored conflicts per favorite.
    pub fn all_conflicts(&self) -> BTreeMap<RecordId, Vec<ConflictCopy>> {
        self.lock().conflicts.clone()
    }
    /// Every stored conflict, flattened.
    pub fn conflicts_list(&self) -> Vec<ConflictCopy> {
        self.lock().conflicts.values().flatten().cloned().collect()
    }
    pub fn conflicts(&self, id: &RecordId) -> Vec<ConflictCopy> {
        self.lock().conflicts.get(id).cloned().unwrap_or_default()
    }
    /// Sequence number of a record's latest change.
    pub fn record_seq(&self, id: &RecordId) -> Option<u64> {
        self.lock().records.get(id).map(|(_, s)| *s)
    }
    pub fn cursors(&self) -> BTreeMap<DeviceId, PeerCursor> {
        self.lock().cursors.clone()
    }

    /// Remove purged tombstones whose latest change is at or below `safe_seq`.
    /// Returns the number of tombstones removed.
    pub fn collect_tombstones(&self, safe_seq: u64) -> usize {
        let mut g = self.lock();
        let ids: Vec<(RecordId, u64)> = g
            .records
            .iter()
            .filter(|(_, (r, s))| {
                *s <= safe_seq && matches!(r, SyncRecord::Favorite(f) if f.purged)
            })
            .map(|(id, (_, s))| (*id, *s))
            .collect();
        for (id, s) in &ids {
            g.records.remove(id);
            g.log.remove(s);
            g.conflicts.remove(id);
            g.collected.insert(*id);
        }
        ids.len()
    }

    // ----- local edits -----

    /// Create a text favorite. Returns its id.
    pub fn create_text(&self, title: &str, body: &str) -> RecordId {
        self.create(
            FavoriteKind::Text,
            title,
            Some(body.to_string()),
            None,
            None,
        )
    }

    /// Create a file favorite.
    pub fn create_file(&self, title: &str, asset: AssetRef) -> RecordId {
        self.create(FavoriteKind::File, title, None, Some(asset), None)
    }

    /// Create a favorite of any kind.
    pub fn create(
        &self,
        kind: FavoriteKind,
        title: &str,
        body: Option<String>,
        asset: Option<AssetRef>,
        collection: Option<RecordId>,
    ) -> RecordId {
        let id = {
            let mut g = self.lock();
            let id = Self::new_id(&mut g, &self.device);
            let hlc = Self::tick(&mut g);
            let rec = FavoriteRecord::new(
                id,
                kind,
                self.device,
                hlc,
                title.to_string(),
                body,
                asset,
                collection,
            );
            Self::put(&mut g, SyncRecord::Favorite(rec));
            id
        };
        self.changed();
        id
    }

    /// Apply a local edit to a favorite: `f(record, device, hlc)`. Fails if missing or purged.
    pub fn edit_favorite(
        &self,
        id: &RecordId,
        f: impl FnOnce(&mut FavoriteRecord, DeviceId, Hlc),
    ) -> Result<()> {
        {
            let mut g = self.lock();
            let mut rec = match g.records.get(id) {
                Some((SyncRecord::Favorite(r), _)) => r.clone(),
                _ => return Err(CoreError::NotFound("favorite".into())),
            };
            if rec.purged {
                return Err(CoreError::NotFound("favorite was purged".into()));
            }
            let hlc = Self::tick(&mut g);
            f(&mut rec, self.device, hlc);
            normalize_favorite(&mut rec);
            let c = conflicts_of(&rec);
            if c.is_empty() {
                g.conflicts.remove(id);
            } else {
                g.conflicts.insert(*id, c);
            }
            Self::put(&mut g, SyncRecord::Favorite(rec));
        }
        self.changed();
        Ok(())
    }

    pub fn set_title(&self, id: &RecordId, title: &str) -> Result<()> {
        let t = title.to_string();
        self.edit_favorite(id, move |r, d, h| edit::set_title(r, d, h, t))
    }
    pub fn set_body(&self, id: &RecordId, body: &str) -> Result<()> {
        let b = body.to_string();
        self.edit_favorite(id, move |r, d, h| edit::set_body(r, d, h, Some(b)))
    }
    pub fn set_asset(&self, id: &RecordId, asset: Option<AssetRef>) -> Result<()> {
        self.edit_favorite(id, move |r, d, h| edit::set_asset(r, d, h, asset))
    }
    pub fn set_notes(&self, id: &RecordId, notes: &str) -> Result<()> {
        let n = notes.to_string();
        self.edit_favorite(id, move |r, d, h| edit::set_notes(r, d, h, n))
    }
    pub fn set_pinned(&self, id: &RecordId, pinned: bool) -> Result<()> {
        self.edit_favorite(id, move |r, d, h| edit::set_pinned(r, d, h, pinned))
    }
    pub fn move_to(&self, id: &RecordId, collection: Option<RecordId>) -> Result<()> {
        self.edit_favorite(id, move |r, d, h| edit::set_collection(r, d, h, collection))
    }
    pub fn delete(&self, id: &RecordId) -> Result<()> {
        self.edit_favorite(id, edit::delete)
    }
    pub fn restore(&self, id: &RecordId) -> Result<()> {
        self.edit_favorite(id, edit::restore)
    }
    pub fn add_tag(&self, id: &RecordId, tag: &str) -> Result<()> {
        let t = tag.to_string();
        self.edit_favorite(id, move |r, d, h| edit::add_tag(r, d, h, &t))
    }
    pub fn remove_tag(&self, id: &RecordId, tag: &str) -> Result<()> {
        let t = tag.to_string();
        self.edit_favorite(id, move |r, d, h| edit::remove_tag(r, d, h, &t))
    }
    /// Keep one side of a conflict ("keep this one").
    pub fn resolve_conflict(&self, c: &ConflictCopy, keep_b: bool) -> Result<()> {
        let c2 = c.clone();
        self.edit_favorite(&c.favorite_id, move |r, d, h| {
            edit::resolve_conflict(r, d, h, &c2, keep_b)
        })
    }

    /// Purge a favorite that is in Recently Deleted (content cleared, tombstone kept).
    pub fn purge(&self, id: &RecordId) -> Result<()> {
        {
            let mut g = self.lock();
            let mut rec = match g.records.get(id) {
                Some((SyncRecord::Favorite(r), _)) => r.clone(),
                _ => return Err(CoreError::NotFound("favorite".into())),
            };
            if rec.purged {
                return Ok(());
            }
            purge_favorite(&mut rec);
            g.conflicts.remove(id);
            Self::put(&mut g, SyncRecord::Favorite(rec));
        }
        self.changed();
        Ok(())
    }

    /// Create a collection.
    pub fn create_collection(&self, name: &str, parent: Option<RecordId>) -> RecordId {
        let id = {
            let mut g = self.lock();
            let id = Self::new_id(&mut g, &self.device);
            let hlc = Self::tick(&mut g);
            let rec = CollectionRecord::new(id, self.device, hlc, name.to_string(), parent, 0);
            Self::put(&mut g, SyncRecord::Collection(rec));
            id
        };
        self.changed();
        id
    }

    /// Apply a local edit to a collection.
    pub fn edit_collection(
        &self,
        id: &RecordId,
        f: impl FnOnce(&mut CollectionRecord, DeviceId, Hlc),
    ) -> Result<()> {
        {
            let mut g = self.lock();
            let mut rec = match g.records.get(id) {
                Some((SyncRecord::Collection(r), _)) => r.clone(),
                _ => return Err(CoreError::NotFound("collection".into())),
            };
            let hlc = Self::tick(&mut g);
            f(&mut rec, self.device, hlc);
            Self::put(&mut g, SyncRecord::Collection(rec));
        }
        self.changed();
        Ok(())
    }
    pub fn move_collection(&self, id: &RecordId, parent: Option<RecordId>) -> Result<()> {
        self.edit_collection(id, move |r, d, h| edit::move_collection(r, d, h, parent))
    }
    pub fn rename_collection(&self, id: &RecordId, name: &str) -> Result<()> {
        let n = name.to_string();
        self.edit_collection(id, move |r, d, h| edit::rename_collection(r, d, h, n))
    }
    pub fn delete_collection(&self, id: &RecordId) -> Result<()> {
        self.edit_collection(id, edit::delete_collection)
    }

    pub fn set_visibility(&self, id: &RecordId, v: lp_model::Visibility) -> Result<()> {
        self.edit_favorite(id, move |r, d, h| edit::set_visibility(r, d, h, v))
    }
    pub fn set_collection_visibility(&self, id: &RecordId, v: lp_model::Visibility) -> Result<()> {
        self.edit_collection(id, move |r, d, h| {
            edit::set_collection_visibility(r, d, h, v)
        })
    }

    /// Append a membership entry as if it were created locally.
    pub fn add_member_entry(&self, e: MemberEntry) {
        self.lock().members.push(e);
    }
}

impl SyncStore for MemStore {
    fn local_device(&self) -> DeviceId {
        self.device
    }

    fn current_seq(&self) -> Result<u64> {
        Ok(self.lock().seq)
    }

    fn changes_since(&self, after_seq: u64, limit: usize) -> Result<ChangeBatch> {
        let g = self.lock();
        let mut records = Vec::new();
        let mut last = after_seq;
        let mut more = false;
        for (seq, id) in g.log.range(after_seq.saturating_add(1)..) {
            if records.len() >= limit.max(1) {
                more = true;
                break;
            }
            if let Some((r, _)) = g.records.get(id) {
                records.push(r.clone());
            }
            last = *seq;
        }
        let last_seq = if more { last } else { g.seq.max(after_seq) };
        Ok(ChangeBatch {
            records,
            last_seq,
            more,
        })
    }

    fn get(&self, kind: RecordKind, id: &RecordId) -> Result<Option<SyncRecord>> {
        Ok(self
            .lock()
            .records
            .get(id)
            .filter(|(r, _)| r.kind() == kind)
            .map(|(r, _)| r.clone()))
    }

    fn merge_put(&self, kind: RecordKind, id: &RecordId, merge: &mut MergeFn<'_>) -> Result<bool> {
        {
            let mut g = self.lock();
            let local = g
                .records
                .get(id)
                .filter(|(r, _)| r.kind() == kind)
                .map(|(r, _)| r.clone());
            let stored = g.conflicts.get(id).cloned().unwrap_or_default();
            let collected = local.is_none() && g.collected.contains(id);
            let base = MergeBase {
                local: local.as_ref(),
                conflicts: &stored,
                collected,
            };
            let Some((record, conflicts)) = merge(&base)? else {
                return Ok(false);
            };
            if record.id() != *id || record.kind() != kind {
                return Err(CoreError::Invalid("merge returned another record".into()));
            }
            if local.as_ref() == Some(&record) && stored == conflicts {
                return Ok(false);
            }
            if conflicts.is_empty() {
                g.conflicts.remove(id);
            } else {
                g.conflicts.insert(*id, conflicts);
            }
            Self::put(&mut g, record);
        }
        self.changed();
        Ok(true)
    }

    fn was_collected(&self, id: &RecordId) -> Result<bool> {
        let g = self.lock();
        Ok(!g.records.contains_key(id) && g.collected.contains(id))
    }

    fn favorites_with_asset(
        &self,
        hash: &lp_model::AssetHash,
    ) -> Result<Option<Vec<FavoriteRecord>>> {
        let g = self.lock();
        Ok(Some(
            g.records
                .values()
                .filter_map(|(r, _)| match r {
                    SyncRecord::Favorite(f) if f.asset_hashes().contains(hash) => Some(f.clone()),
                    _ => None,
                })
                .collect(),
        ))
    }

    fn record_index(&self) -> Result<Vec<(RecordKind, RecordId, VersionVector)>> {
        Ok(self
            .lock()
            .records
            .values()
            .map(|(r, _)| (r.kind(), r.id(), r.vv().clone()))
            .collect())
    }

    fn peer_cursor(&self, peer: &DeviceId) -> Result<PeerCursor> {
        Ok(self.lock().cursors.get(peer).cloned().unwrap_or_default())
    }

    fn set_peer_cursor(&self, peer: &DeviceId, cursor: &PeerCursor) -> Result<()> {
        self.lock().cursors.insert(*peer, cursor.clone());
        Ok(())
    }

    fn observe_hlc(&self, hlc: Hlc) {
        self.lock().clock.observe(hlc);
    }

    fn now_hlc(&self) -> Hlc {
        let mut g = self.lock();
        Self::tick(&mut g)
    }

    fn membership_log(&self) -> Result<Vec<MemberEntry>> {
        Ok(self.lock().members.clone())
    }

    fn append_members(&self, entries: &[MemberEntry]) -> Result<()> {
        let mut g = self.lock();
        for e in entries {
            if !g.members.iter().any(|m| m.id == e.id) {
                g.members.push(e.clone());
            }
        }
        Ok(())
    }
}
