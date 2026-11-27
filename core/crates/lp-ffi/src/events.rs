//! Core → app events.
//!
//! The core emits `lp_model::CoreEvent`s from many threads (store writers, sync sessions,
//! transfers). [`EventPump`] is the `EventSink` given to the node: it only queues the event.
//! A dedicated thread (`lp-events`) drains the queue, coalesces bursts of identical
//! "something changed" events, resolves ids to what the UI needs (the favorite a transfer
//! belongs to, a device's display name) and calls the app's [`FfiEventListener`]. The app's
//! callback therefore never runs while a core lock is held, and a slow callback never slows
//! the core down.

use lp_model::{AssetHash, CoreEvent, DeviceId, EventSink, PauseReason};
use lp_store::Store;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

/// Why an incoming transfer paused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiPauseReason {
    /// Not enough free space (`needed` bytes are required).
    NoSpace,
    /// The current network does not allow sync.
    NetworkNotAllowed,
    /// The peer went away or this device went to the background.
    Disconnected,
}

/// FFI mirror of `lp_model::CoreEvent`, with ids resolved for the UI. Ids are lowercase hex.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiEvent {
    /// Favorites, collections or trash changed; re-query what is on screen.
    LibraryChanged,
    /// Clipboard history changed.
    HistoryChanged,
    /// Group members changed (added, removed, renamed, password changed).
    MembersChanged,
    /// A favorite created on another device arrived here. `from_name` is that device's name.
    ItemArrived {
        id: String,
        title: String,
        from: String,
        from_name: String,
    },
    /// A peer acknowledged changes (delivery badges changed).
    DeliveryChanged { peer: String },
    /// A peer connected or disconnected.
    PeerStatus { peer: String, online: bool },
    /// File transfer progress (either direction). `favorite_id` is the favorite whose file
    /// (or, with `is_thumbnail`, whose thumbnail) this is, when known.
    TransferProgress {
        hash: String,
        favorite_id: Option<String>,
        is_thumbnail: bool,
        done: u64,
        total: u64,
        incoming: bool,
    },
    /// A file transfer finished; `ok == false` means it failed verification.
    TransferFinished {
        hash: String,
        favorite_id: Option<String>,
        is_thumbnail: bool,
        ok: bool,
        incoming: bool,
    },
    /// An incoming transfer paused; it resumes later by itself.
    TransferPaused {
        hash: String,
        favorite_id: Option<String>,
        reason: FfiPauseReason,
        needed: u64,
    },
    /// Sync with a peer paused because it runs an incompatible protocol version.
    VersionMismatch {
        peer: String,
        peer_name: String,
        peer_max: u32,
    },
    /// This device was removed from the group by another member.
    RemovedFromGroup,
    /// A wrong password was tried against this device while admitting a new device.
    JoinAttemptFailed { attempts: u32 },
    /// The devices that can be invited changed (call `nearby_devices`).
    NearbyChanged,
    /// Another device invites this one; show it and answer with `answer_invite`.
    InviteReceived { invite: crate::types::FfiIncomingInvite },
    /// The invitation `id` on this device is gone (answered, withdrawn or timed out).
    InviteClosed { id: u64 },
    /// An invitation this device sent was answered (`name`: the device's name if it joined).
    InviteAnswered {
        id: u64,
        outcome: crate::types::FfiInviteOutcome,
        name: String,
    },
}

/// Implemented by the app. Called on the core's `lp-events` thread, one event at a time; the
/// implementation should be cheap (e.g. yield into an `AsyncStream`).
#[uniffi::export(foreign)]
pub trait FfiEventListener: Send + Sync {
    fn on_event(&self, event: FfiEvent);
}

/// Looks up what a raw event lacks. Implemented on the store; tests use a stub.
pub(crate) trait Resolve: Send + Sync {
    fn favorite_for_hash(&self, hash: &AssetHash) -> Option<(String, bool)>;
    fn device_name(&self, device: &DeviceId) -> String;
}

impl Resolve for Store {
    fn favorite_for_hash(&self, hash: &AssetHash) -> Option<(String, bool)> {
        Store::favorite_for_hash(self, hash)
            .ok()
            .flatten()
            .map(|(id, thumb)| (id.to_hex(), thumb))
    }
    fn device_name(&self, device: &DeviceId) -> String {
        if *device == self.device_id() {
            self.device_name()
        } else {
            self.device_display_name(device)
        }
    }
}

/// Converts one core event (pure apart from the lookups).
pub(crate) fn convert(e: CoreEvent, r: Option<&dyn Resolve>) -> FfiEvent {
    let fav = |h: &AssetHash| r.and_then(|r| r.favorite_for_hash(h));
    let name = |d: &DeviceId| {
        r.map(|r| r.device_name(d))
            .unwrap_or_else(|| d.to_hex()[..8].to_string())
    };
    match e {
        CoreEvent::LibraryChanged => FfiEvent::LibraryChanged,
        CoreEvent::HistoryChanged => FfiEvent::HistoryChanged,
        CoreEvent::MembersChanged => FfiEvent::MembersChanged,
        CoreEvent::ItemArrived { id, title, from } => FfiEvent::ItemArrived {
            id: id.to_hex(),
            title,
            from: from.to_hex(),
            from_name: name(&from),
        },
        CoreEvent::DeliveryChanged { peer } => FfiEvent::DeliveryChanged {
            peer: peer.to_hex(),
        },
        CoreEvent::PeerStatus { peer, online } => FfiEvent::PeerStatus {
            peer: peer.to_hex(),
            online,
        },
        CoreEvent::TransferProgress {
            hash,
            done,
            total,
            incoming,
        } => {
            let f = fav(&hash);
            FfiEvent::TransferProgress {
                hash: hash.to_hex(),
                is_thumbnail: f.as_ref().is_some_and(|f| f.1),
                favorite_id: f.map(|f| f.0),
                done,
                total,
                incoming,
            }
        }
        CoreEvent::TransferFinished { hash, ok, incoming } => {
            let f = fav(&hash);
            FfiEvent::TransferFinished {
                hash: hash.to_hex(),
                is_thumbnail: f.as_ref().is_some_and(|f| f.1),
                favorite_id: f.map(|f| f.0),
                ok,
                incoming,
            }
        }
        CoreEvent::TransferPaused { hash, reason } => {
            let (reason, needed) = match reason {
                PauseReason::NoSpace { needed } => (FfiPauseReason::NoSpace, needed),
                PauseReason::NetworkNotAllowed => (FfiPauseReason::NetworkNotAllowed, 0),
                PauseReason::Disconnected => (FfiPauseReason::Disconnected, 0),
            };
            FfiEvent::TransferPaused {
                favorite_id: fav(&hash).map(|f| f.0),
                hash: hash.to_hex(),
                reason,
                needed,
            }
        }
        CoreEvent::VersionMismatch { peer, peer_max } => FfiEvent::VersionMismatch {
            peer_name: name(&peer),
            peer: peer.to_hex(),
            peer_max,
        },
        CoreEvent::RemovedFromGroup => FfiEvent::RemovedFromGroup,
        CoreEvent::JoinAttemptFailed { attempts } => FfiEvent::JoinAttemptFailed { attempts },
        CoreEvent::NearbyChanged => FfiEvent::NearbyChanged,
        CoreEvent::InviteReceived {
            id,
            from_name,
            from_kind,
            person_name,
            people,
            number,
            mine,
        } => FfiEvent::InviteReceived {
            invite: crate::types::FfiIncomingInvite {
                id,
                from_name,
                from_kind: from_kind.into(),
                person_name,
                people,
                number,
                mine,
            },
        },
        CoreEvent::InviteClosed { id } => FfiEvent::InviteClosed { id },
        CoreEvent::InviteAnswered { id, outcome, name } => FfiEvent::InviteAnswered {
            id,
            outcome: outcome.into(),
            name,
        },
    }
}

/// Simple "re-query" events that can be merged when several are queued.
fn coalescable(e: &CoreEvent) -> bool {
    matches!(
        e,
        CoreEvent::LibraryChanged
            | CoreEvent::HistoryChanged
            | CoreEvent::MembersChanged
            | CoreEvent::DeliveryChanged { .. }
            | CoreEvent::PeerStatus { .. }
            | CoreEvent::NearbyChanged
    )
}

enum Msg {
    Event(CoreEvent),
    Stop,
}

type Slot = Arc<RwLock<Option<Arc<dyn FfiEventListener>>>>;

/// The node's `EventSink`: queues events for the `lp-events` thread.
#[derive(Clone)]
pub(crate) struct EventPump {
    tx: Arc<Mutex<Sender<Msg>>>,
    listener: Slot,
    resolver: Arc<OnceLock<Arc<dyn Resolve>>>,
}

impl EventPump {
    /// Starts the dispatcher thread.
    pub(crate) fn start(listener: Option<Arc<dyn FfiEventListener>>) -> std::io::Result<Self> {
        let (tx, rx) = channel();
        let pump = EventPump {
            tx: Arc::new(Mutex::new(tx)),
            listener: Arc::new(RwLock::new(listener)),
            resolver: Arc::new(OnceLock::new()),
        };
        let (slot, resolver) = (pump.listener.clone(), pump.resolver.clone());
        std::thread::Builder::new()
            .name("lp-events".into())
            .spawn(move || run(rx, slot, resolver))?;
        Ok(pump)
    }

    /// Gives the pump its lookups once the store is open (events before that are unresolved).
    pub(crate) fn set_resolver(&self, r: Arc<dyn Resolve>) {
        let _ = self.resolver.set(r);
    }

    /// Replaces (or with `None` removes) the app's listener.
    pub(crate) fn set_listener(&self, l: Option<Arc<dyn FfiEventListener>>) {
        *self.listener.write().unwrap_or_else(|p| p.into_inner()) = l;
    }

    /// Ends the dispatcher thread after the queued events.
    pub(crate) fn stop(&self) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(Msg::Stop);
    }
}

impl EventSink for EventPump {
    fn emit(&self, event: CoreEvent) {
        let _ = self
            .tx
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .send(Msg::Event(event));
    }
}

/// Merges repeats of simple events in a drained batch (each keeps its first position).
/// Returns the events to deliver and whether a stop was requested.
fn coalesce(msgs: impl Iterator<Item = Msg>) -> (Vec<CoreEvent>, bool) {
    let mut batch: Vec<CoreEvent> = Vec::new();
    let mut stop = false;
    for m in msgs {
        match m {
            Msg::Stop => stop = true,
            Msg::Event(e) => {
                if !(coalescable(&e) && batch.contains(&e)) {
                    batch.push(e);
                }
            }
        }
    }
    (batch, stop)
}

fn run(rx: Receiver<Msg>, slot: Slot, resolver: Arc<OnceLock<Arc<dyn Resolve>>>) {
    while let Ok(first) = rx.recv() {
        // Drain what is queued and merge repeats of simple events.
        let (batch, stop) = coalesce(std::iter::once(first).chain(rx.try_iter()));
        let listener = slot.read().unwrap_or_else(|p| p.into_inner()).clone();
        if let Some(l) = listener {
            let r = resolver.get().map(|r| r.as_ref());
            for e in batch {
                l.on_event(convert(e, r));
            }
        }
        if stop {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    struct Collect(Mutex<Vec<FfiEvent>>);
    impl FfiEventListener for Collect {
        fn on_event(&self, event: FfiEvent) {
            self.0.lock().unwrap().push(event);
        }
    }

    struct Stub;
    impl Resolve for Stub {
        fn favorite_for_hash(&self, h: &AssetHash) -> Option<(String, bool)> {
            (h.0[0] == 1)
                .then(|| ("f1".to_string(), false))
                .or_else(|| (h.0[0] == 2).then(|| ("f2".into(), true)))
        }
        fn device_name(&self, _: &DeviceId) -> String {
            "Studio Mac".into()
        }
    }

    #[test]
    fn converts_with_lookups() {
        let r: &dyn Resolve = &Stub;
        assert_eq!(
            convert(
                CoreEvent::TransferProgress {
                    hash: AssetHash([1; 32]),
                    done: 1,
                    total: 2,
                    incoming: true
                },
                Some(r)
            ),
            FfiEvent::TransferProgress {
                hash: "01".repeat(32),
                favorite_id: Some("f1".into()),
                is_thumbnail: false,
                done: 1,
                total: 2,
                incoming: true
            }
        );
        assert_eq!(
            convert(
                CoreEvent::TransferFinished {
                    hash: AssetHash([2; 32]),
                    ok: true,
                    incoming: true
                },
                Some(r)
            ),
            FfiEvent::TransferFinished {
                hash: "02".repeat(32),
                favorite_id: Some("f2".into()),
                is_thumbnail: true,
                ok: true,
                incoming: true
            }
        );
        assert_eq!(
            convert(
                CoreEvent::TransferPaused {
                    hash: AssetHash([9; 32]),
                    reason: PauseReason::NoSpace { needed: 7 }
                },
                Some(r)
            ),
            FfiEvent::TransferPaused {
                hash: "09".repeat(32),
                favorite_id: None,
                reason: FfiPauseReason::NoSpace,
                needed: 7
            }
        );
        let from = DeviceId([0xab; 16]);
        let id = lp_model::RecordId([0xcd; 16]);
        assert_eq!(
            convert(
                CoreEvent::ItemArrived {
                    id,
                    title: "t".into(),
                    from
                },
                Some(r)
            ),
            FfiEvent::ItemArrived {
                id: "cd".repeat(16),
                title: "t".into(),
                from: "ab".repeat(16),
                from_name: "Studio Mac".into()
            }
        );
        // Without a resolver: short device id, no favorite.
        assert_eq!(
            convert(
                CoreEvent::VersionMismatch {
                    peer: from,
                    peer_max: 3
                },
                None
            ),
            FfiEvent::VersionMismatch {
                peer: "ab".repeat(16),
                peer_name: "abababab".into(),
                peer_max: 3
            }
        );
    }

    #[test]
    fn coalesces_simple_events_only() {
        let progress = CoreEvent::TransferProgress {
            hash: AssetHash([1; 32]),
            done: 1,
            total: 2,
            incoming: true,
        };
        let msgs = vec![
            Msg::Event(CoreEvent::LibraryChanged),
            Msg::Event(progress.clone()),
            Msg::Event(CoreEvent::LibraryChanged),
            Msg::Event(progress.clone()),
            Msg::Event(CoreEvent::HistoryChanged),
            Msg::Stop,
        ];
        let (batch, stop) = coalesce(msgs.into_iter());
        assert!(stop);
        assert_eq!(
            batch,
            vec![
                CoreEvent::LibraryChanged,
                progress.clone(),
                progress,
                CoreEvent::HistoryChanged
            ]
        );
    }

    #[test]
    fn pump_delivers_in_order_from_its_thread() {
        let c = Arc::new(Collect(Mutex::new(vec![])));
        let pump = EventPump::start(None).unwrap();
        pump.emit(CoreEvent::LibraryChanged); // no listener yet: dropped
        std::thread::sleep(Duration::from_millis(50));
        pump.set_listener(Some(c.clone()));
        pump.set_resolver(Arc::new(Stub));
        for _ in 0..20 {
            pump.emit(CoreEvent::LibraryChanged);
        }
        pump.emit(CoreEvent::RemovedFromGroup);
        pump.emit(CoreEvent::JoinAttemptFailed { attempts: 2 });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !c
            .0
            .lock()
            .unwrap()
            .contains(&FfiEvent::JoinAttemptFailed { attempts: 2 })
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(10));
        }
        pump.stop();
        let got = c.0.lock().unwrap().clone();
        let n = got.len();
        assert!((3..=22).contains(&n), "{got:?}");
        assert!(got[..n - 2].iter().all(|e| *e == FfiEvent::LibraryChanged));
        assert_eq!(
            &got[n - 2..],
            &[
                FfiEvent::RemovedFromGroup,
                FfiEvent::JoinAttemptFailed { attempts: 2 }
            ]
        );
    }
}
