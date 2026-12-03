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
    InviteReceived {
        invite: crate::types::FfiIncomingInvite,
    },
    /// The invitation `id` on this device is gone (answered, withdrawn or timed out).
    InviteClosed { id: u64 },
    /// An invitation this device sent was answered (`name`: the device's name if it joined).
    InviteAnswered {
        id: u64,
        outcome: crate::types::FfiInviteOutcome,
        name: String,
    },
    /// Someone nearby asks to join this device's shared group; answer with
    /// `answer_join_request`.
    JoinRequestReceived {
        request: crate::types::FfiIncomingJoinRequest,
    },
    /// The request `id` shown here is gone (answered, withdrawn or timed out).
    JoinRequestClosed { id: u64 },
    /// How an "Ask to join" request this device sent ended.
    JoinRequestAnswered {
        id: u64,
        outcome: crate::types::FfiInviteOutcome,
    },
    /// Another of your devices sent items here on purpose ("Send to …"). They are in History
    /// as `clip_ids` (oldest first). When `Settings.sent_to_clipboard` is on, put them on the
    /// clipboard (`clip_content` of each) and say so.
    SentItemsArrived {
        from: String,
        from_name: String,
        clip_ids: Vec<String>,
    },
    /// The device at `address` ("host:port", entered by hand with `add_static_peer`) answered
    /// but is in another group, so it cannot sync from there. Say so, and point to "Add my
    /// device". Reported once per address (again after the address is entered again).
    PeerInOtherGroup { address: String },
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
        CoreEvent::JoinRequestReceived {
            id,
            from_name,
            from_kind,
            number,
        } => FfiEvent::JoinRequestReceived {
            request: crate::types::FfiIncomingJoinRequest {
                id,
                from_name,
                from_kind: from_kind.into(),
                number,
            },
        },
        CoreEvent::JoinRequestClosed { id } => FfiEvent::JoinRequestClosed { id },
        CoreEvent::JoinRequestAnswered { id, outcome } => FfiEvent::JoinRequestAnswered {
            id,
            outcome: outcome.into(),
        },
        CoreEvent::SentItemsArrived { from, clips } => FfiEvent::SentItemsArrived {
            from: from.to_hex(),
            from_name: name(&from),
            clip_ids: clips.iter().map(|c| c.to_hex()).collect(),
        },
        CoreEvent::PeerInOtherGroup { address } => FfiEvent::PeerInOtherGroup { address },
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
                let ev = convert(e, r);
                log_event_summary(&ev);
                l.on_event(ev);
            }
        }
        if stop {
            return;
        }
    }
}

/// One activity-log line per event delivered to the app (no titles or other content).
fn log_event_summary(e: &FfiEvent) {
    use crate::activity_log::{write, FfiLogLevel::*};
    use crate::node::{short, variant};
    let (level, text) = match e {
        FfiEvent::LibraryChanged | FfiEvent::HistoryChanged | FfiEvent::DeliveryChanged { .. }
        | FfiEvent::TransferProgress { .. } => (Debug, variant(e)),
        FfiEvent::MembersChanged | FfiEvent::NearbyChanged | FfiEvent::RemovedFromGroup => (Info, variant(e)),
        FfiEvent::ItemArrived { id, from, from_name, .. } => {
            (Info, format!("ItemArrived id={} from={} {from_name:?}", short(id), short(from)))
        }
        FfiEvent::PeerStatus { peer, online } => (Info, format!("PeerStatus peer={} online={online}", short(peer))),
        FfiEvent::TransferFinished { hash, favorite_id, is_thumbnail, ok, incoming } => (
            if *ok { Debug } else { Warn },
            format!(
                "TransferFinished hash={} favorite={} thumbnail={is_thumbnail} ok={ok} incoming={incoming}",
                short(hash),
                favorite_id.as_deref().map(short).unwrap_or_default()
            ),
        ),
        FfiEvent::TransferPaused { hash, reason, needed, .. } => (
            Warn,
            format!("TransferPaused hash={} reason={reason:?} needed={needed}", short(hash)),
        ),
        FfiEvent::VersionMismatch { peer, peer_name, peer_max } => (
            Warn,
            format!("VersionMismatch peer={} {peer_name:?} peer_max={peer_max}", short(peer)),
        ),
        FfiEvent::JoinAttemptFailed { attempts } => (Warn, format!("JoinAttemptFailed attempts={attempts}")),
        FfiEvent::InviteReceived { invite } => (Info, format!("InviteReceived {invite:?}")),
        FfiEvent::InviteClosed { id } => (Info, format!("InviteClosed id={id}")),
        FfiEvent::InviteAnswered { id, outcome, name } => {
            (Info, format!("InviteAnswered id={id} outcome={outcome:?} name={name:?}"))
        }
        FfiEvent::JoinRequestReceived { request } => (Info, format!("JoinRequestReceived {request:?}")),
        FfiEvent::JoinRequestClosed { id } => (Info, format!("JoinRequestClosed id={id}")),
        FfiEvent::JoinRequestAnswered { id, outcome } => {
            (Info, format!("JoinRequestAnswered id={id} outcome={outcome:?}"))
        }
        FfiEvent::SentItemsArrived { from, from_name, clip_ids } => (
            Info,
            format!("SentItemsArrived from={} {from_name:?} items={}", short(from), clip_ids.len()),
        ),
        FfiEvent::PeerInOtherGroup { address } => {
            (Warn, format!("PeerInOtherGroup at={address}"))
        }
    };
    write(level, "event", &text);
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

    // Case: convert TransferProgress, TransferFinished, TransferPaused, ItemArrived with a stub resolver, and VersionMismatch without one.
    // Expected: hex hashes/ids; favorite ids "f1" (not thumbnail) and "f2" (thumbnail), None for an unknown hash; NoSpace with needed 7;
    // from_name "Studio Mac"; without a resolver peer_name is the short id "abababab".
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

    // Case: a queue of LibraryChanged, progress, LibraryChanged, progress, HistoryChanged, Stop is coalesced.
    // Expected: stop is true and the batch is [LibraryChanged, progress, progress, HistoryChanged] (duplicate LibraryChanged merged, progress kept).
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

    // Case: one event is emitted before a listener is set, then 20 LibraryChanged, RemovedFromGroup and JoinAttemptFailed{2}.
    // Expected: the listener gets 3 to 22 events: only LibraryChanged first, ending with RemovedFromGroup then JoinAttemptFailed{attempts: 2}.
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

/// Every event variant, the coalescing rules and the pump's delivery guarantees.
#[cfg(test)]
mod more_tests {
    use super::*;
    use lp_model::{DeviceKind, RecordId};
    use std::time::{Duration, Instant};

    #[derive(Default)]
    struct Collect(Mutex<Vec<FfiEvent>>);
    impl FfiEventListener for Collect {
        fn on_event(&self, event: FfiEvent) {
            self.0.lock().unwrap().push(event);
        }
    }
    impl Collect {
        fn got(&self) -> Vec<FfiEvent> {
            self.0.lock().unwrap().clone()
        }
        /// Waits (at most 5 s) until `n` events arrived.
        fn wait_for(&self, n: usize) -> Vec<FfiEvent> {
            let deadline = Instant::now() + Duration::from_secs(5);
            while self.got().len() < n {
                assert!(
                    Instant::now() < deadline,
                    "timed out waiting for {n} events, got {:?}",
                    self.got()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            self.got()
        }
    }

    /// Knows hash 1 as the file of favorite "f1" and hash 2 as the thumbnail of "f2".
    struct Stub;
    impl Resolve for Stub {
        fn favorite_for_hash(&self, h: &AssetHash) -> Option<(String, bool)> {
            match h.0[0] {
                1 => Some(("f1".into(), false)),
                2 => Some(("f2".into(), true)),
                _ => None,
            }
        }
        fn device_name(&self, d: &DeviceId) -> String {
            format!("Device {:02x}", d.0[0])
        }
    }

    const PEER: DeviceId = DeviceId([0xab; 16]);
    fn peer_hex() -> String {
        "ab".repeat(16)
    }
    fn h(b: u8) -> AssetHash {
        AssetHash([b; 32])
    }
    fn hx(b: &str) -> String {
        b.repeat(32)
    }

    // Case: every `CoreEvent` variant converted with a resolver that knows the device name
    // and which favorite a hash belongs to (file, thumbnail, unknown).
    // Expected: the FFI event of the same name; ids as lower-case hex; transfers carry the
    // favorite id and the thumbnail flag when the hash is known and None/false when not;
    // pause reasons map to (reason, needed) with needed 0 unless NoSpace; the invite events
    // (NearbyChanged, InviteReceived with all and with no optional fields, InviteClosed,
    // InviteAnswered with each of the six outcomes) copy every field.
    #[test]
    fn every_event_converts_with_a_resolver() {
        let rows: Vec<(CoreEvent, FfiEvent)> = vec![
            (CoreEvent::LibraryChanged, FfiEvent::LibraryChanged),
            (CoreEvent::HistoryChanged, FfiEvent::HistoryChanged),
            (CoreEvent::MembersChanged, FfiEvent::MembersChanged),
            (
                CoreEvent::ItemArrived {
                    id: RecordId([0xcd; 16]),
                    title: "午餐菜单 🍜".into(),
                    from: PEER,
                },
                FfiEvent::ItemArrived {
                    id: "cd".repeat(16),
                    title: "午餐菜单 🍜".into(),
                    from: peer_hex(),
                    from_name: "Device ab".into(),
                },
            ),
            (
                CoreEvent::DeliveryChanged { peer: PEER },
                FfiEvent::DeliveryChanged { peer: peer_hex() },
            ),
            (
                CoreEvent::PeerStatus {
                    peer: PEER,
                    online: true,
                },
                FfiEvent::PeerStatus {
                    peer: peer_hex(),
                    online: true,
                },
            ),
            (
                CoreEvent::PeerStatus {
                    peer: PEER,
                    online: false,
                },
                FfiEvent::PeerStatus {
                    peer: peer_hex(),
                    online: false,
                },
            ),
            (
                CoreEvent::TransferProgress {
                    hash: h(1),
                    done: 0,
                    total: u64::MAX,
                    incoming: false,
                },
                FfiEvent::TransferProgress {
                    hash: hx("01"),
                    favorite_id: Some("f1".into()),
                    is_thumbnail: false,
                    done: 0,
                    total: u64::MAX,
                    incoming: false,
                },
            ),
            (
                CoreEvent::TransferProgress {
                    hash: h(2),
                    done: 5,
                    total: 5,
                    incoming: true,
                },
                FfiEvent::TransferProgress {
                    hash: hx("02"),
                    favorite_id: Some("f2".into()),
                    is_thumbnail: true,
                    done: 5,
                    total: 5,
                    incoming: true,
                },
            ),
            (
                CoreEvent::TransferProgress {
                    hash: h(9),
                    done: 1,
                    total: 2,
                    incoming: true,
                },
                FfiEvent::TransferProgress {
                    hash: hx("09"),
                    favorite_id: None,
                    is_thumbnail: false,
                    done: 1,
                    total: 2,
                    incoming: true,
                },
            ),
            (
                CoreEvent::TransferFinished {
                    hash: h(1),
                    ok: false,
                    incoming: true,
                },
                FfiEvent::TransferFinished {
                    hash: hx("01"),
                    favorite_id: Some("f1".into()),
                    is_thumbnail: false,
                    ok: false,
                    incoming: true,
                },
            ),
            (
                CoreEvent::TransferFinished {
                    hash: h(9),
                    ok: true,
                    incoming: false,
                },
                FfiEvent::TransferFinished {
                    hash: hx("09"),
                    favorite_id: None,
                    is_thumbnail: false,
                    ok: true,
                    incoming: false,
                },
            ),
            (
                CoreEvent::TransferPaused {
                    hash: h(1),
                    reason: PauseReason::NoSpace { needed: 123 },
                },
                FfiEvent::TransferPaused {
                    hash: hx("01"),
                    favorite_id: Some("f1".into()),
                    reason: FfiPauseReason::NoSpace,
                    needed: 123,
                },
            ),
            (
                CoreEvent::TransferPaused {
                    hash: h(2),
                    reason: PauseReason::NetworkNotAllowed,
                },
                FfiEvent::TransferPaused {
                    hash: hx("02"),
                    favorite_id: Some("f2".into()),
                    reason: FfiPauseReason::NetworkNotAllowed,
                    needed: 0,
                },
            ),
            (
                CoreEvent::TransferPaused {
                    hash: h(9),
                    reason: PauseReason::Disconnected,
                },
                FfiEvent::TransferPaused {
                    hash: hx("09"),
                    favorite_id: None,
                    reason: FfiPauseReason::Disconnected,
                    needed: 0,
                },
            ),
            (
                CoreEvent::VersionMismatch {
                    peer: PEER,
                    peer_max: 7,
                },
                FfiEvent::VersionMismatch {
                    peer: peer_hex(),
                    peer_name: "Device ab".into(),
                    peer_max: 7,
                },
            ),
            (CoreEvent::RemovedFromGroup, FfiEvent::RemovedFromGroup),
            (
                CoreEvent::JoinAttemptFailed { attempts: 0 },
                FfiEvent::JoinAttemptFailed { attempts: 0 },
            ),
            (
                CoreEvent::JoinAttemptFailed { attempts: u32::MAX },
                FfiEvent::JoinAttemptFailed { attempts: u32::MAX },
            ),
            // Nearby invites (0f0ee15): every field copied, every outcome mapped.
            (CoreEvent::NearbyChanged, FfiEvent::NearbyChanged),
            (
                CoreEvent::InviteReceived {
                    id: u64::MAX,
                    from_name: "Wen's Mac".into(),
                    from_kind: DeviceKind::Mac,
                    person_name: Some("Wen".into()),
                    people: vec!["Wen".into(), "Anna".into()],
                    number: 7,
                    mine: true,
                },
                FfiEvent::InviteReceived {
                    invite: crate::types::FfiIncomingInvite {
                        id: u64::MAX,
                        from_name: "Wen's Mac".into(),
                        from_kind: crate::types::FfiDeviceKind::Mac,
                        person_name: Some("Wen".into()),
                        people: vec!["Wen".into(), "Anna".into()],
                        number: 7,
                        mine: true,
                    },
                },
            ),
            (
                CoreEvent::InviteReceived {
                    id: 0,
                    from_name: String::new(),
                    from_kind: DeviceKind::Other,
                    person_name: None,
                    people: vec![],
                    number: 0,
                    mine: false,
                },
                FfiEvent::InviteReceived {
                    invite: crate::types::FfiIncomingInvite {
                        id: 0,
                        from_name: String::new(),
                        from_kind: crate::types::FfiDeviceKind::Other,
                        person_name: None,
                        people: vec![],
                        number: 0,
                        mine: false,
                    },
                },
            ),
            (
                CoreEvent::InviteClosed { id: 3 },
                FfiEvent::InviteClosed { id: 3 },
            ),
        ];
        let mut rows = rows;
        use crate::types::FfiInviteOutcome as F;
        use lp_model::InviteOutcome as O;
        for (o, f) in [
            (O::Joined, F::Joined),
            (O::Declined, F::Declined),
            (O::Busy, F::Busy),
            (O::AlreadyMember, F::AlreadyMember),
            (O::NoAnswer, F::NoAnswer),
            (O::Failed, F::Failed),
        ] {
            rows.push((
                CoreEvent::InviteAnswered {
                    id: 9,
                    outcome: o,
                    name: "iPhone 17".into(),
                },
                FfiEvent::InviteAnswered {
                    id: 9,
                    outcome: f,
                    name: "iPhone 17".into(),
                },
            ));
            // "Ask to join" answers reuse the invitation outcomes.
            rows.push((
                CoreEvent::JoinRequestAnswered { id: 11, outcome: o },
                FfiEvent::JoinRequestAnswered { id: 11, outcome: f },
            ));
        }
        // "Ask to join" (1.2): every field copied.
        rows.push((
            CoreEvent::JoinRequestReceived {
                id: u64::MAX,
                from_name: "Anna".into(),
                from_kind: DeviceKind::Iphone,
                number: 58,
            },
            FfiEvent::JoinRequestReceived {
                request: crate::types::FfiIncomingJoinRequest {
                    id: u64::MAX,
                    from_name: "Anna".into(),
                    from_kind: crate::types::FfiDeviceKind::Iphone,
                    number: 58,
                },
            },
        ));
        // "Send to …": the sender's id and name, the clips in order.
        rows.push((
            CoreEvent::SentItemsArrived {
                from: DeviceId([0xab; 16]),
                clips: vec![lp_model::RecordId([1; 16]), lp_model::RecordId([2; 16])],
            },
            FfiEvent::SentItemsArrived {
                from: "ab".repeat(16),
                from_name: "Device ab".into(),
                clip_ids: vec!["01".repeat(16), "02".repeat(16)],
            },
        ));
        rows.push((
            CoreEvent::JoinRequestClosed { id: 12 },
            FfiEvent::JoinRequestClosed { id: 12 },
        ));
        // A device entered by hand is in another group: the address is copied as given
        // (IPv4 and bracketed IPv6).
        for a in ["172.168.21.41:52346", "[fe80::1]:7"] {
            rows.push((
                CoreEvent::PeerInOtherGroup { address: a.into() },
                FfiEvent::PeerInOtherGroup { address: a.into() },
            ));
        }
        let r: &dyn Resolve = &Stub;
        for (core, want) in rows {
            let label = format!("{core:?}");
            assert_eq!(convert(core, Some(r)), want, "{label}");
        }
    }

    // Case: events that need a lookup, converted before the store is open (no resolver).
    // Expected: device names fall back to the first 8 hex digits of the id; transfers have no
    // favorite id and are not thumbnails.
    #[test]
    fn events_without_a_resolver_use_fallbacks() {
        assert_eq!(
            convert(
                CoreEvent::ItemArrived {
                    id: RecordId([1; 16]),
                    title: "t".into(),
                    from: PEER
                },
                None
            ),
            FfiEvent::ItemArrived {
                id: "01".repeat(16),
                title: "t".into(),
                from: peer_hex(),
                from_name: "abababab".into(),
            }
        );
        assert_eq!(
            convert(
                CoreEvent::TransferProgress {
                    hash: h(1),
                    done: 1,
                    total: 2,
                    incoming: true
                },
                None
            ),
            FfiEvent::TransferProgress {
                hash: hx("01"),
                favorite_id: None,
                is_thumbnail: false,
                done: 1,
                total: 2,
                incoming: true,
            }
        );
        assert_eq!(
            convert(
                CoreEvent::TransferFinished {
                    hash: h(2),
                    ok: true,
                    incoming: true
                },
                None
            ),
            FfiEvent::TransferFinished {
                hash: hx("02"),
                favorite_id: None,
                is_thumbnail: false,
                ok: true,
                incoming: true,
            }
        );
        assert_eq!(
            convert(
                CoreEvent::TransferPaused {
                    hash: h(1),
                    reason: PauseReason::Disconnected
                },
                None
            ),
            FfiEvent::TransferPaused {
                hash: hx("01"),
                favorite_id: None,
                reason: FfiPauseReason::Disconnected,
                needed: 0,
            }
        );
    }

    // Case: every event variant asked "may repeats of you be merged?".
    // Expected: yes for the six "re-query" events (library, history, members, delivery, peer
    // status, nearby changed); no for everything that carries information the app must see
    // each time (the invitation events included).
    #[test]
    fn coalescable_table() {
        let rows: Vec<(CoreEvent, bool)> = vec![
            (CoreEvent::LibraryChanged, true),
            (CoreEvent::HistoryChanged, true),
            (CoreEvent::MembersChanged, true),
            (CoreEvent::DeliveryChanged { peer: PEER }, true),
            (
                CoreEvent::PeerStatus {
                    peer: PEER,
                    online: true,
                },
                true,
            ),
            (
                CoreEvent::ItemArrived {
                    id: RecordId([1; 16]),
                    title: String::new(),
                    from: PEER,
                },
                false,
            ),
            (
                CoreEvent::TransferProgress {
                    hash: h(1),
                    done: 1,
                    total: 2,
                    incoming: true,
                },
                false,
            ),
            (
                CoreEvent::TransferFinished {
                    hash: h(1),
                    ok: true,
                    incoming: true,
                },
                false,
            ),
            (
                CoreEvent::TransferPaused {
                    hash: h(1),
                    reason: PauseReason::Disconnected,
                },
                false,
            ),
            (
                CoreEvent::VersionMismatch {
                    peer: PEER,
                    peer_max: 1,
                },
                false,
            ),
            (CoreEvent::RemovedFromGroup, false),
            (CoreEvent::JoinAttemptFailed { attempts: 1 }, false),
            (CoreEvent::NearbyChanged, true),
            (CoreEvent::InviteClosed { id: 1 }, false),
            (
                CoreEvent::InviteAnswered {
                    id: 1,
                    outcome: lp_model::InviteOutcome::Busy,
                    name: String::new(),
                },
                false,
            ),
            (
                CoreEvent::InviteReceived {
                    id: 1,
                    from_name: String::new(),
                    from_kind: DeviceKind::Mac,
                    person_name: None,
                    people: vec![],
                    number: 1,
                    mine: false,
                },
                false,
            ),
            // "Ask to join" events carry what the app must show: never merged.
            (
                CoreEvent::JoinRequestReceived {
                    id: 1,
                    from_name: String::new(),
                    from_kind: DeviceKind::Iphone,
                    number: 1,
                },
                false,
            ),
            (CoreEvent::JoinRequestClosed { id: 1 }, false),
            (
                CoreEvent::JoinRequestAnswered {
                    id: 1,
                    outcome: lp_model::InviteOutcome::Joined,
                },
                false,
            ),
            // Each arrival names its own clips: never merged.
            (
                CoreEvent::SentItemsArrived {
                    from: DeviceId([1; 16]),
                    clips: vec![],
                },
                false,
            ),
        ];
        for (e, want) in rows {
            assert_eq!(coalescable(&e), want, "{e:?}");
        }
    }

    fn ev(v: Vec<CoreEvent>) -> impl Iterator<Item = Msg> {
        v.into_iter().map(Msg::Event)
    }

    // Case: batches handed to `coalesce`.
    // Expected: an empty batch stays empty; identical simple events merge into their first
    // position; simple events that differ (another peer, online vs offline) do not merge;
    // repeated non-simple events are all kept; the order of what remains is the order of
    // first appearance; no stop was requested.
    #[test]
    fn coalesce_table() {
        let other = DeviceId([0x11; 16]);
        let up = |p| CoreEvent::PeerStatus {
            peer: p,
            online: true,
        };
        let down = |p| CoreEvent::PeerStatus {
            peer: p,
            online: false,
        };
        let fail = |n| CoreEvent::JoinAttemptFailed { attempts: n };
        let rows: Vec<(&str, Vec<CoreEvent>, Vec<CoreEvent>)> = vec![
            ("empty", vec![], vec![]),
            (
                "one",
                vec![CoreEvent::LibraryChanged],
                vec![CoreEvent::LibraryChanged],
            ),
            (
                "five identical",
                vec![CoreEvent::MembersChanged; 5],
                vec![CoreEvent::MembersChanged],
            ),
            (
                "nearby changes merge, invitation events never do",
                vec![
                    CoreEvent::NearbyChanged,
                    CoreEvent::InviteClosed { id: 1 },
                    CoreEvent::NearbyChanged,
                    CoreEvent::InviteClosed { id: 1 },
                ],
                vec![
                    CoreEvent::NearbyChanged,
                    CoreEvent::InviteClosed { id: 1 },
                    CoreEvent::InviteClosed { id: 1 },
                ],
            ),
            (
                "interleaved simple events keep their first positions",
                vec![
                    CoreEvent::HistoryChanged,
                    CoreEvent::LibraryChanged,
                    CoreEvent::HistoryChanged,
                    CoreEvent::LibraryChanged,
                    CoreEvent::MembersChanged,
                ],
                vec![
                    CoreEvent::HistoryChanged,
                    CoreEvent::LibraryChanged,
                    CoreEvent::MembersChanged,
                ],
            ),
            (
                "same peer online twice merges; another peer does not",
                vec![up(PEER), up(other), up(PEER)],
                vec![up(PEER), up(other)],
            ),
            (
                "online then offline are different events",
                vec![up(PEER), down(PEER), up(PEER)],
                vec![up(PEER), down(PEER)],
            ),
            (
                "delivery changes per peer",
                vec![
                    CoreEvent::DeliveryChanged { peer: PEER },
                    CoreEvent::DeliveryChanged { peer: other },
                    CoreEvent::DeliveryChanged { peer: PEER },
                ],
                vec![
                    CoreEvent::DeliveryChanged { peer: PEER },
                    CoreEvent::DeliveryChanged { peer: other },
                ],
            ),
            (
                "identical non-simple events are all delivered",
                vec![
                    fail(1),
                    fail(1),
                    CoreEvent::RemovedFromGroup,
                    CoreEvent::RemovedFromGroup,
                ],
                vec![
                    fail(1),
                    fail(1),
                    CoreEvent::RemovedFromGroup,
                    CoreEvent::RemovedFromGroup,
                ],
            ),
        ];
        for (label, input, want) in rows {
            let (batch, stop) = coalesce(ev(input));
            assert_eq!(batch, want, "{label}");
            assert!(!stop, "{label}");
        }
    }

    // Case: a stop request first, in the middle, last, and alone.
    // Expected: stop is reported, and every event of the drained batch is still delivered
    // (also those queued behind the stop).
    #[test]
    fn coalesce_keeps_events_around_a_stop() {
        let a = || Msg::Event(CoreEvent::LibraryChanged);
        let b = || Msg::Event(CoreEvent::RemovedFromGroup);
        let rows: Vec<(&str, Vec<Msg>, usize)> = vec![
            ("alone", vec![Msg::Stop], 0),
            ("first", vec![Msg::Stop, a(), b()], 2),
            ("middle", vec![a(), Msg::Stop, b()], 2),
            ("last", vec![a(), b(), Msg::Stop], 2),
            ("twice", vec![Msg::Stop, a(), Msg::Stop], 1),
        ];
        for (label, msgs, want_len) in rows {
            let (batch, stop) = coalesce(msgs.into_iter());
            assert!(stop, "{label}");
            assert_eq!(batch.len(), want_len, "{label}");
        }
    }

    // Case: six different non-mergeable events emitted in a row.
    // Expected: the listener receives exactly those six, converted, in the order emitted, on
    // a thread named "lp-events" (never on the emitting thread).
    #[test]
    fn pump_keeps_order_and_calls_from_the_lp_events_thread() {
        struct Named(Mutex<Vec<(FfiEvent, Option<String>)>>);
        impl FfiEventListener for Named {
            fn on_event(&self, event: FfiEvent) {
                let name = std::thread::current().name().map(str::to_string);
                self.0.lock().unwrap().push((event, name));
            }
        }
        let l = Arc::new(Named(Mutex::new(vec![])));
        let pump = EventPump::start(Some(l.clone())).unwrap();
        for n in 1..=6u32 {
            pump.emit(CoreEvent::JoinAttemptFailed { attempts: n });
        }
        let deadline = Instant::now() + Duration::from_secs(5);
        while l.0.lock().unwrap().len() < 6 {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
        pump.stop();
        let got = l.0.lock().unwrap().clone();
        assert_eq!(
            got.iter().map(|(e, _)| e.clone()).collect::<Vec<_>>(),
            (1..=6u32)
                .map(|n| FfiEvent::JoinAttemptFailed { attempts: n })
                .collect::<Vec<_>>()
        );
        assert!(
            got.iter().all(|(_, t)| t.as_deref() == Some("lp-events")),
            "{got:?}"
        );
    }

    // Case: the listener is removed (set to None), events are emitted, then a new listener is
    // set and one more event is emitted.
    // Expected: the first listener gets only what was emitted while it was set; events
    // emitted with no listener are dropped (not replayed); the second listener gets only the
    // last event.
    #[test]
    fn removing_and_replacing_the_listener() {
        let first = Arc::new(Collect::default());
        let second = Arc::new(Collect::default());
        let pump = EventPump::start(Some(first.clone())).unwrap();
        pump.emit(CoreEvent::JoinAttemptFailed { attempts: 1 });
        first.wait_for(1);

        pump.set_listener(None);
        pump.emit(CoreEvent::JoinAttemptFailed { attempts: 2 });
        // A marker through a temporary listener proves event 2 was already handled (dropped).
        let marker = Arc::new(Collect::default());
        std::thread::sleep(Duration::from_millis(300));
        pump.set_listener(Some(marker.clone()));
        pump.emit(CoreEvent::RemovedFromGroup);
        assert_eq!(marker.wait_for(1), vec![FfiEvent::RemovedFromGroup]);

        pump.set_listener(Some(second.clone()));
        pump.emit(CoreEvent::JoinAttemptFailed { attempts: 3 });
        assert_eq!(
            second.wait_for(1),
            vec![FfiEvent::JoinAttemptFailed { attempts: 3 }]
        );
        pump.stop();
        assert_eq!(
            first.got(),
            vec![FfiEvent::JoinAttemptFailed { attempts: 1 }]
        );
    }

    // Case: events are queued, then the pump is stopped, then more events are emitted.
    // Expected: what was queued before the stop is still delivered; nothing emitted after
    // the stop arrives; emitting and stopping again never panics.
    #[test]
    fn stop_delivers_the_queue_and_nothing_afterwards() {
        let c = Arc::new(Collect::default());
        let pump = EventPump::start(Some(c.clone())).unwrap();
        pump.emit(CoreEvent::JoinAttemptFailed { attempts: 1 });
        pump.emit(CoreEvent::JoinAttemptFailed { attempts: 2 });
        pump.stop();
        assert_eq!(
            c.wait_for(2),
            vec![
                FfiEvent::JoinAttemptFailed { attempts: 1 },
                FfiEvent::JoinAttemptFailed { attempts: 2 }
            ]
        );
        pump.emit(CoreEvent::JoinAttemptFailed { attempts: 3 });
        pump.stop();
        pump.set_listener(None);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(c.got().len(), 2);
    }

    // Case: an event is emitted before the resolver is set and another after.
    // Expected: the first has the fallback device name (8 hex digits), the second the
    // resolved name; a second `set_resolver` is ignored (the first one stays).
    #[test]
    fn the_resolver_applies_from_when_it_is_set() {
        struct Other;
        impl Resolve for Other {
            fn favorite_for_hash(&self, _: &AssetHash) -> Option<(String, bool)> {
                None
            }
            fn device_name(&self, _: &DeviceId) -> String {
                "WRONG".into()
            }
        }
        let c = Arc::new(Collect::default());
        let pump = EventPump::start(Some(c.clone())).unwrap();
        let mismatch = |n| CoreEvent::VersionMismatch {
            peer: PEER,
            peer_max: n,
        };
        pump.emit(mismatch(1));
        c.wait_for(1);
        pump.set_resolver(Arc::new(Stub));
        pump.set_resolver(Arc::new(Other));
        pump.emit(mismatch(2));
        let got = c.wait_for(2);
        pump.stop();
        assert_eq!(
            got,
            vec![
                FfiEvent::VersionMismatch {
                    peer: peer_hex(),
                    peer_name: "abababab".into(),
                    peer_max: 1
                },
                FfiEvent::VersionMismatch {
                    peer: peer_hex(),
                    peer_name: "Device ab".into(),
                    peer_max: 2
                },
            ]
        );
    }

    // Case: the app's callback is slow (blocks until released) while the core emits 1,000
    // events from four threads.
    // Expected: `emit` never waits for the callback (all 1,000 calls return while the
    // callback is still blocked); after the release every one of the 1,000 distinct events
    // is delivered exactly once.
    #[test]
    fn a_slow_listener_never_blocks_the_core() {
        struct Slow {
            gate: Mutex<bool>,
            cv: std::sync::Condvar,
            got: Mutex<Vec<u32>>,
        }
        impl FfiEventListener for Slow {
            fn on_event(&self, event: FfiEvent) {
                let mut open = self.gate.lock().unwrap();
                while !*open {
                    open = self.cv.wait(open).unwrap();
                }
                if let FfiEvent::JoinAttemptFailed { attempts } = event {
                    self.got.lock().unwrap().push(attempts);
                }
            }
        }
        let l = Arc::new(Slow {
            gate: Mutex::new(false),
            cv: std::sync::Condvar::new(),
            got: Mutex::new(vec![]),
        });
        let pump = EventPump::start(Some(l.clone())).unwrap();
        let threads: Vec<_> = (0..4u32)
            .map(|t| {
                let pump = pump.clone();
                std::thread::spawn(move || {
                    for i in 0..250u32 {
                        pump.emit(CoreEvent::JoinAttemptFailed {
                            attempts: t * 250 + i,
                        });
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap(); // returns although the listener is blocked
        }
        assert!(
            l.got.lock().unwrap().is_empty(),
            "the callback is still held"
        );
        *l.gate.lock().unwrap() = true;
        l.cv.notify_all();
        let deadline = Instant::now() + Duration::from_secs(10);
        while l.got.lock().unwrap().len() < 1000 {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(5));
        }
        pump.stop();
        let mut got = l.got.lock().unwrap().clone();
        got.sort_unstable();
        assert_eq!(got, (0..1000).collect::<Vec<u32>>());
    }

    // Case: a burst of 500 LibraryChanged while the listener is busy with the first one.
    // Expected: the burst is merged: far fewer than 500 callbacks (at most 3: the first, the
    // merged rest, and possibly one straggler batch), and at least 1.
    #[test]
    fn a_burst_of_simple_events_is_merged_while_the_listener_is_busy() {
        struct Gate {
            entered: std::sync::mpsc::Sender<()>,
            release: Mutex<std::sync::mpsc::Receiver<()>>,
            first: std::sync::atomic::AtomicBool,
            count: std::sync::atomic::AtomicUsize,
        }
        impl FfiEventListener for Gate {
            fn on_event(&self, _event: FfiEvent) {
                use std::sync::atomic::Ordering::SeqCst;
                self.count.fetch_add(1, SeqCst);
                if !self.first.swap(true, SeqCst) {
                    self.entered.send(()).unwrap();
                    self.release
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(10))
                        .unwrap();
                }
            }
        }
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let l = Arc::new(Gate {
            entered: entered_tx,
            release: Mutex::new(release_rx),
            first: Default::default(),
            count: Default::default(),
        });
        let pump = EventPump::start(Some(l.clone())).unwrap();
        pump.emit(CoreEvent::LibraryChanged);
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        for _ in 0..500 {
            pump.emit(CoreEvent::LibraryChanged);
        }
        pump.emit(CoreEvent::RemovedFromGroup);
        release_tx.send(()).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let count = || l.count.load(std::sync::atomic::Ordering::SeqCst);
        while count() < 3 {
            assert!(Instant::now() < deadline, "timed out at {}", count());
            std::thread::sleep(Duration::from_millis(5));
        }
        pump.stop();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(
            count(),
            3,
            "first LibraryChanged + one merged LibraryChanged + RemovedFromGroup"
        );
    }
}
