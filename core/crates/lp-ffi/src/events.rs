//! Core → app events.

use lp_model::{CoreEvent, EventSink};
use std::sync::{Arc, RwLock};

/// FFI mirror of `lp_model::CoreEvent`. Ids are lowercase hex strings.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiEvent {
    /// Favorites, collections or trash changed; re-query what is on screen.
    LibraryChanged,
    /// Clipboard history changed.
    HistoryChanged,
    /// Group members changed.
    MembersChanged,
    /// A favorite created on another device arrived here.
    ItemArrived { id: String, title: String, from: String },
    /// Delivery status of local changes to a peer changed.
    DeliveryChanged { peer: String },
    /// A peer connected or disconnected.
    PeerStatus { peer: String, online: bool },
    /// File transfer progress (either direction).
    TransferProgress { hash: String, done: u64, total: u64, incoming: bool },
    /// A file transfer finished; `ok == false` means it failed verification or was cancelled.
    TransferFinished { hash: String, ok: bool, incoming: bool },
    /// An incoming transfer paused (resumes later). `reason`: `no_space` (then `needed` bytes
    /// are required), `network_not_allowed` or `disconnected`.
    TransferPaused { hash: String, reason: String, needed: u64 },
    /// Sync paused because a peer runs an incompatible protocol version.
    VersionMismatch { peer: String, peer_max: u32 },
    /// This device was removed from the group by another member.
    RemovedFromGroup,
    /// A wrong password was tried against this device while admitting a new device.
    JoinAttemptFailed { attempts: u32 },
}

impl From<CoreEvent> for FfiEvent {
    fn from(e: CoreEvent) -> Self {
        match e {
            CoreEvent::LibraryChanged => Self::LibraryChanged,
            CoreEvent::HistoryChanged => Self::HistoryChanged,
            CoreEvent::MembersChanged => Self::MembersChanged,
            CoreEvent::ItemArrived { id, title, from } => {
                Self::ItemArrived { id: id.to_hex(), title, from: from.to_hex() }
            }
            CoreEvent::DeliveryChanged { peer } => Self::DeliveryChanged { peer: peer.to_hex() },
            CoreEvent::PeerStatus { peer, online } => Self::PeerStatus { peer: peer.to_hex(), online },
            CoreEvent::TransferProgress { hash, done, total, incoming } => {
                Self::TransferProgress { hash: hash.to_hex(), done, total, incoming }
            }
            CoreEvent::TransferFinished { hash, ok, incoming } => {
                Self::TransferFinished { hash: hash.to_hex(), ok, incoming }
            }
            CoreEvent::TransferPaused { hash, reason } => {
                let (reason, needed) = match reason {
                    lp_model::PauseReason::NoSpace { needed } => ("no_space", needed),
                    lp_model::PauseReason::NetworkNotAllowed => ("network_not_allowed", 0),
                    lp_model::PauseReason::Disconnected => ("disconnected", 0),
                };
                Self::TransferPaused { hash: hash.to_hex(), reason: reason.to_string(), needed }
            }
            CoreEvent::VersionMismatch { peer, peer_max } => Self::VersionMismatch { peer: peer.to_hex(), peer_max },
            CoreEvent::RemovedFromGroup => Self::RemovedFromGroup,
            CoreEvent::JoinAttemptFailed { attempts } => Self::JoinAttemptFailed { attempts },
        }
    }
}

/// Implemented by the app. Called from core background threads, possibly concurrently; the
/// implementation must be cheap and hop to its own executor (e.g. yield into an `AsyncStream`).
#[uniffi::export(foreign)]
pub trait EventListener: Send + Sync {
    fn on_event(&self, event: FfiEvent);
}

/// An `lp_model::EventSink` that forwards to the currently registered [`EventListener`].
/// Give a clone of this to the core crates; the app can swap the listener at any time.
#[derive(Clone, Default)]
pub struct ListenerSink {
    listener: Arc<RwLock<Option<Arc<dyn EventListener>>>>,
}

impl ListenerSink {
    /// Replaces (or with `None` removes) the listener.
    pub fn set(&self, listener: Option<Arc<dyn EventListener>>) {
        // A poisoned lock only means another thread panicked mid-swap; the slot is still usable.
        let mut slot = self.listener.write().unwrap_or_else(|p| p.into_inner());
        *slot = listener;
    }

    /// Whether a listener is registered.
    pub fn is_set(&self) -> bool {
        self.listener.read().unwrap_or_else(|p| p.into_inner()).is_some()
    }
}

impl EventSink for ListenerSink {
    fn emit(&self, event: CoreEvent) {
        // Clone the Arc and release the lock before calling into the app.
        let listener = self.listener.read().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(l) = listener {
            l.on_event(event.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::{AssetHash, DeviceId};
    use std::sync::Mutex;

    struct Collect(Mutex<Vec<FfiEvent>>);
    impl EventListener for Collect {
        fn on_event(&self, event: FfiEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    #[test]
    fn sink_forwards_and_maps() {
        let sink = ListenerSink::default();
        sink.emit(CoreEvent::LibraryChanged); // no listener: dropped
        let c = Arc::new(Collect(Mutex::new(vec![])));
        sink.set(Some(c.clone()));
        assert!(sink.is_set());
        sink.emit(CoreEvent::PeerStatus { peer: DeviceId([0xab; 16]), online: true });
        sink.emit(CoreEvent::TransferFinished { hash: AssetHash([1; 32]), ok: true, incoming: false });
        sink.set(None);
        sink.emit(CoreEvent::HistoryChanged);
        let got = c.0.lock().unwrap().clone();
        assert_eq!(
            got,
            vec![
                FfiEvent::PeerStatus { peer: "ab".repeat(16), online: true },
                FfiEvent::TransferFinished { hash: "01".repeat(32), ok: true, incoming: false },
            ]
        );
    }
}
