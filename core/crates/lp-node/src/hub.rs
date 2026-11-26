//! Event plumbing: the store and every session emit into the [`Hub`], which forwards to the
//! app and wakes running sessions.

use lp_model::{AssetHash, CoreEvent, EventSink, PauseReason};
use lp_sync::SessionControl;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Wake-up handles of one running session.
#[derive(Clone)]
pub(crate) struct SessionWakers {
    pub local_changes: Arc<Notify>,
    pub asset_requests: Arc<Notify>,
    pub control: Arc<SessionControl>,
}

/// The node's event sink.
///
/// * `LibraryChanged` (a local edit, or a merge in any session) wakes every session, so
///   changes are sent and relayed to all connected members within the batch delay.
/// * `MembersChanged` (a removal, rename, password change, or entries learned from a peer)
///   makes every session push the membership log and group configuration again, so a removed
///   member is told at once and the others learn it without reconnecting.
pub(crate) struct Hub {
    user: Arc<dyn EventSink>,
    sessions: Mutex<HashMap<u64, SessionWakers>>,
}

impl Hub {
    pub fn new(user: Arc<dyn EventSink>) -> Arc<Hub> {
        Arc::new(Hub {
            user,
            sessions: Mutex::new(HashMap::new()),
        })
    }

    pub fn register(&self, conn: u64, w: SessionWakers) {
        lock(&self.sessions).insert(conn, w);
    }

    pub fn unregister(&self, conn: u64) {
        lock(&self.sessions).remove(&conn);
    }

    fn all(&self) -> Vec<SessionWakers> {
        lock(&self.sessions).values().cloned().collect()
    }

    /// Wake every session's sender (e.g. external database change, "Sync now").
    pub fn wake_local(&self) {
        for w in self.all() {
            w.local_changes.notify_one();
        }
    }

    /// Re-check wanted assets in every session (on-demand download, keep offline, settings).
    pub fn wake_assets(&self) {
        for w in self.all() {
            w.asset_requests.notify_one();
        }
    }

    /// Wind down every session (phone going to the background).
    pub fn wind_down(&self) {
        for w in self.all() {
            w.control.wind_down.notify_one();
        }
    }
}

impl EventSink for Hub {
    fn emit(&self, event: CoreEvent) {
        match &event {
            CoreEvent::LibraryChanged => self.wake_local(),
            CoreEvent::MembersChanged => {
                for w in self.all() {
                    w.control.membership_changed.notify_one();
                }
            }
            // New copies are offered to this person's other devices.
            CoreEvent::HistoryChanged => {
                for w in self.all() {
                    w.control.clips_changed.notify_one();
                }
            }
            _ => {}
        }
        self.user.emit(event);
    }
}

/// A session's sink: remembers incoming downloads in progress so the node can report them as
/// paused (not failed) when the session ends early.
pub(crate) struct SessionSink {
    hub: Arc<Hub>,
    inflight: Mutex<BTreeSet<AssetHash>>,
}

impl SessionSink {
    pub fn new(hub: Arc<Hub>) -> Arc<Self> {
        Arc::new(SessionSink {
            hub,
            inflight: Mutex::new(BTreeSet::new()),
        })
    }

    pub fn inflight(&self) -> usize {
        lock(&self.inflight).len()
    }

    /// The session ended: every download still in progress is paused.
    pub fn finish(&self, reason: PauseReason) {
        let left: Vec<AssetHash> = std::mem::take(&mut *lock(&self.inflight))
            .into_iter()
            .collect();
        for hash in left {
            self.hub.emit(CoreEvent::TransferPaused { hash, reason });
        }
    }
}

impl EventSink for SessionSink {
    fn emit(&self, event: CoreEvent) {
        match &event {
            CoreEvent::TransferProgress {
                hash,
                done,
                total,
                incoming: true,
            } => {
                let mut g = lock(&self.inflight);
                if done < total {
                    g.insert(*hash);
                } else {
                    g.remove(hash);
                }
            }
            CoreEvent::TransferFinished {
                hash,
                incoming: true,
                ..
            }
            | CoreEvent::TransferPaused { hash, .. } => {
                lock(&self.inflight).remove(hash);
            }
            _ => {}
        }
        self.hub.emit(event);
    }
}
