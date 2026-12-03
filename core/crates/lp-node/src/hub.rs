//! Event plumbing: the store and every session emit into the [`Hub`], which forwards to the
//! app and wakes running sessions.

use lp_model::{AssetHash, CoreEvent, EventSink, PauseReason};
use lp_sync::SessionControl;
use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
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
/// * `RemovedFromGroup` reaches the app once per removal: every session to a member that
///   knows the removal reports it (three peers, three reports), the app shows it once.
pub(crate) struct Hub {
    user: Arc<dyn EventSink>,
    sessions: Mutex<HashMap<u64, SessionWakers>>,
    /// `RemovedFromGroup` was passed on and this device has not been in a group since.
    removed_told: AtomicBool,
    /// Signalled when the groups may have changed (members, removal): the node then writes
    /// its group summary to the activity log again (`diag.rs`), off this thread.
    pub groups_changed: Arc<tokio::sync::Notify>,
}

impl Hub {
    pub fn new(user: Arc<dyn EventSink>) -> Arc<Hub> {
        Arc::new(Hub {
            user,
            sessions: Mutex::new(HashMap::new()),
            removed_told: AtomicBool::new(false),
            groups_changed: Arc::new(tokio::sync::Notify::new()),
        })
    }

    /// `false`: this device is in a group again (`Inner::set_removed(false)`), its next removal
    /// is reported. `true` (at start, a device that already knows it is removed): not told
    /// again.
    pub fn set_removed(&self, removed: bool) {
        self.removed_told.store(removed, Ordering::SeqCst);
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
                self.groups_changed.notify_one();
            }
            // New copies are offered to this person's other devices.
            CoreEvent::HistoryChanged => {
                for w in self.all() {
                    w.control.clips_changed.notify_one();
                }
            }
            CoreEvent::RemovedFromGroup => {
                self.groups_changed.notify_one();
                if self.removed_told.swap(true, Ordering::SeqCst) {
                    return;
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

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::{DeviceId, RecordId};
    use std::time::Duration;

    #[derive(Default)]
    struct Rec(Mutex<Vec<CoreEvent>>);
    impl EventSink for Rec {
        fn emit(&self, e: CoreEvent) {
            self.0.lock().unwrap().push(e);
        }
    }
    impl Rec {
        fn take(&self) -> Vec<CoreEvent> {
            std::mem::take(&mut *self.0.lock().unwrap())
        }
    }

    fn wakers() -> SessionWakers {
        SessionWakers {
            local_changes: Arc::new(Notify::new()),
            asset_requests: Arc::new(Notify::new()),
            control: Arc::new(SessionControl::default()),
        }
    }

    /// Whether `n` holds a wake-up (consumes it).
    fn woken(n: &Notify) -> bool {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                tokio::time::timeout(Duration::from_millis(5), n.notified())
                    .await
                    .is_ok()
            })
    }

    /// Which of a session's five signals are set: (local, assets, membership, wind_down,
    /// clips).
    fn signals(w: &SessionWakers) -> (bool, bool, bool, bool, bool) {
        (
            woken(&w.local_changes),
            woken(&w.asset_requests),
            woken(&w.control.membership_changed),
            woken(&w.control.wind_down),
            woken(&w.control.clips_changed),
        )
    }

    fn hash(b: u8) -> AssetHash {
        AssetHash([b; 32])
    }

    fn every_event() -> Vec<CoreEvent> {
        let d = DeviceId([3; 16]);
        vec![
            CoreEvent::LibraryChanged,
            CoreEvent::HistoryChanged,
            CoreEvent::MembersChanged,
            CoreEvent::ItemArrived {
                id: RecordId([4; 16]),
                title: "t".into(),
                from: d,
            },
            CoreEvent::DeliveryChanged { peer: d },
            CoreEvent::PeerStatus {
                peer: d,
                online: true,
            },
            CoreEvent::TransferProgress {
                hash: hash(1),
                done: 1,
                total: 2,
                incoming: true,
            },
            CoreEvent::TransferFinished {
                hash: hash(1),
                ok: true,
                incoming: true,
            },
            CoreEvent::TransferPaused {
                hash: hash(1),
                reason: PauseReason::NoSpace { needed: 7 },
            },
            CoreEvent::VersionMismatch {
                peer: d,
                peer_max: 9,
            },
            CoreEvent::RemovedFromGroup,
            CoreEvent::JoinAttemptFailed { attempts: 2 },
        ]
    }

    // Case: every CoreEvent variant emitted into a hub with no sessions.
    // Expected: the app's sink receives exactly the same events in the same order.
    #[test]
    fn forwards_every_event_unchanged_and_in_order() {
        let user = Arc::new(Rec::default());
        let hub = Hub::new(user.clone());
        for e in every_event() {
            hub.emit(e);
        }
        assert_eq!(user.take(), every_event());
    }

    // Case: two registered sessions; each event variant is emitted in turn.
    // Expected: LibraryChanged sets only `local_changes` on both; MembersChanged sets only
    // `membership_changed` on both; HistoryChanged sets only `clips_changed` on both (new
    // copies are offered to my other devices); every other event sets nothing.
    #[test]
    fn only_library_and_member_events_wake_sessions() {
        let hub = Hub::new(Arc::new(Rec::default()));
        let (a, b) = (wakers(), wakers());
        hub.register(1, a.clone());
        hub.register(2, b.clone());
        for e in every_event() {
            let expected = match &e {
                CoreEvent::LibraryChanged => (true, false, false, false, false),
                CoreEvent::MembersChanged => (false, false, true, false, false),
                CoreEvent::HistoryChanged => (false, false, false, false, true),
                _ => (false, false, false, false, false),
            };
            hub.emit(e.clone());
            assert_eq!(signals(&a), expected, "session 1 after {e:?}");
            assert_eq!(signals(&b), expected, "session 2 after {e:?}");
        }
    }

    // Case: wake_local, wake_assets and wind_down called on a hub with two sessions.
    // Expected: each sets exactly its own signal on both sessions and sends nothing to the app.
    #[test]
    fn direct_wake_calls_set_one_signal_each() {
        let user = Arc::new(Rec::default());
        let hub = Hub::new(user.clone());
        let (a, b) = (wakers(), wakers());
        hub.register(10, a.clone());
        hub.register(11, b.clone());
        hub.wake_local();
        assert_eq!(signals(&a), (true, false, false, false, false));
        assert_eq!(signals(&b), (true, false, false, false, false));
        hub.wake_assets();
        assert_eq!(signals(&a), (false, true, false, false, false));
        assert_eq!(signals(&b), (false, true, false, false, false));
        hub.wind_down();
        assert_eq!(signals(&a), (false, false, false, true, false));
        assert_eq!(signals(&b), (false, false, false, true, false));
        assert_eq!(user.take(), vec![]);
    }

    // Case: several LibraryChanged events before the session looks.
    // Expected: one stored wake-up (Notify keeps a single permit), not one per event.
    #[test]
    fn repeated_wakes_collapse_into_one() {
        let hub = Hub::new(Arc::new(Rec::default()));
        let a = wakers();
        hub.register(1, a.clone());
        for _ in 0..5 {
            hub.emit(CoreEvent::LibraryChanged);
        }
        assert!(woken(&a.local_changes), "first look sees the wake-up");
        assert!(!woken(&a.local_changes), "no second wake-up is stored");
    }

    // Case: session 1 is unregistered, session 2 stays; then LibraryChanged, wake_assets,
    // wind_down, MembersChanged and HistoryChanged.
    // Expected: only session 2 is woken, on all five signals; unregistering an unknown id
    // changes nothing.
    #[test]
    fn unregistered_sessions_are_not_woken() {
        let hub = Hub::new(Arc::new(Rec::default()));
        let (a, b) = (wakers(), wakers());
        hub.register(1, a.clone());
        hub.register(2, b.clone());
        hub.unregister(1);
        hub.unregister(99);
        hub.emit(CoreEvent::LibraryChanged);
        hub.wake_assets();
        hub.wind_down();
        hub.emit(CoreEvent::MembersChanged);
        hub.emit(CoreEvent::HistoryChanged);
        assert_eq!(signals(&a), (false, false, false, false, false));
        assert_eq!(signals(&b), (true, true, true, true, true));
    }

    // Case: the same connection id is registered twice with different handles.
    // Expected: the second registration replaces the first (only the new handles are woken).
    #[test]
    fn registering_an_id_again_replaces_the_handles() {
        let hub = Hub::new(Arc::new(Rec::default()));
        let (old, new) = (wakers(), wakers());
        hub.register(7, old.clone());
        hub.register(7, new.clone());
        hub.wake_local();
        assert_eq!(signals(&old), (false, false, false, false, false));
        assert_eq!(signals(&new), (true, false, false, false, false));
        hub.unregister(7);
        hub.wake_local();
        assert_eq!(signals(&new), (false, false, false, false, false));
    }

    // Case: the app's sink is slow (blocks inside `emit`) while LibraryChanged is emitted.
    // Expected: the session is already woken while the app's callback is still running, and
    // the emitter returns once the callback returns.
    #[test]
    fn a_slow_app_sink_does_not_delay_the_session_wake_up() {
        struct Slow {
            entered: std::sync::mpsc::Sender<()>,
            release: Mutex<std::sync::mpsc::Receiver<()>>,
        }
        impl EventSink for Slow {
            fn emit(&self, _e: CoreEvent) {
                self.entered.send(()).unwrap();
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
            }
        }
        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let hub = Hub::new(Arc::new(Slow {
            entered: entered_tx,
            release: Mutex::new(release_rx),
        }));
        let a = wakers();
        hub.register(1, a.clone());
        let h2 = hub.clone();
        let t = std::thread::spawn(move || h2.emit(CoreEvent::LibraryChanged));
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(woken(&a.local_changes), "woken before the app returned");
        assert!(!t.is_finished(), "emit waits for the app's callback");
        release_tx.send(()).unwrap();
        t.join().unwrap();
    }

    // Case: RemovedFromGroup three times (three sessions report one removal), with other
    // events between; then the device is in a group again (set_removed(false)) and is removed
    // again (twice); then a hub that starts knowing it is removed (set_removed(true)) gets it.
    // Expected: the app gets RemovedFromGroup once for the first removal, once for the second,
    // never on the hub that already knew; every other event passes unchanged.
    #[test]
    fn removed_from_group_reaches_the_app_once_per_removal() {
        let user = Arc::new(Rec::default());
        let hub = Hub::new(user.clone());
        hub.emit(CoreEvent::RemovedFromGroup);
        hub.emit(CoreEvent::MembersChanged);
        hub.emit(CoreEvent::RemovedFromGroup);
        hub.emit(CoreEvent::RemovedFromGroup);
        hub.set_removed(true);
        hub.emit(CoreEvent::RemovedFromGroup);
        assert_eq!(
            user.take(),
            vec![CoreEvent::RemovedFromGroup, CoreEvent::MembersChanged]
        );
        hub.set_removed(false);
        hub.emit(CoreEvent::RemovedFromGroup);
        hub.emit(CoreEvent::RemovedFromGroup);
        assert_eq!(user.take(), vec![CoreEvent::RemovedFromGroup]);

        let user = Arc::new(Rec::default());
        let hub = Hub::new(user.clone());
        hub.set_removed(true);
        hub.emit(CoreEvent::RemovedFromGroup);
        hub.emit(CoreEvent::LibraryChanged);
        assert_eq!(user.take(), vec![CoreEvent::LibraryChanged]);
    }

    // Case: events from four threads at once, 250 each.
    // Expected: the app receives all 1000 (none lost, none duplicated).
    #[test]
    fn concurrent_emitters_lose_nothing() {
        let user = Arc::new(Rec::default());
        let hub = Hub::new(user.clone());
        let threads: Vec<_> = (0..4u32)
            .map(|t| {
                let hub = hub.clone();
                std::thread::spawn(move || {
                    for i in 0..250u32 {
                        hub.emit(CoreEvent::JoinAttemptFailed {
                            attempts: t * 1000 + i,
                        });
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let mut got: Vec<u32> = user
            .take()
            .into_iter()
            .map(|e| match e {
                CoreEvent::JoinAttemptFailed { attempts } => attempts,
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        got.sort_unstable();
        let want: Vec<u32> = (0..4u32)
            .flat_map(|t| (0..250u32).map(move |i| t * 1000 + i))
            .collect();
        assert_eq!(got, want);
    }

    fn progress(h: u8, done: u64, total: u64, incoming: bool) -> CoreEvent {
        CoreEvent::TransferProgress {
            hash: hash(h),
            done,
            total,
            incoming,
        }
    }

    // Case: a table of transfer events sent through a SessionSink, one sequence per row.
    // Expected: the number of incoming downloads in flight after each sequence is the row's
    // value, and every event reaches the app unchanged.
    #[test]
    fn session_sink_tracks_incoming_downloads() {
        let finished = |h: u8, ok: bool, incoming: bool| CoreEvent::TransferFinished {
            hash: hash(h),
            ok,
            incoming,
        };
        let paused = |h: u8| CoreEvent::TransferPaused {
            hash: hash(h),
            reason: PauseReason::NoSpace { needed: 1 },
        };
        let rows: Vec<(&str, Vec<CoreEvent>, usize)> = vec![
            ("nothing", vec![], 0),
            ("incoming, part done", vec![progress(1, 1, 10, true)], 1),
            ("incoming, 0 of 10", vec![progress(1, 0, 10, true)], 1),
            ("incoming, complete", vec![progress(1, 10, 10, true)], 0),
            ("incoming, empty file", vec![progress(1, 0, 0, true)], 0),
            (
                "outgoing is not tracked",
                vec![progress(1, 1, 10, false)],
                0,
            ),
            (
                "same file twice counts once",
                vec![progress(1, 1, 10, true), progress(1, 2, 10, true)],
                1,
            ),
            (
                "two files",
                vec![progress(1, 1, 10, true), progress(2, 1, 10, true)],
                2,
            ),
            (
                "progress reaches the end",
                vec![progress(1, 1, 10, true), progress(1, 10, 10, true)],
                0,
            ),
            (
                "finished ok",
                vec![progress(1, 1, 10, true), finished(1, true, true)],
                0,
            ),
            (
                "finished with a failure",
                vec![progress(1, 1, 10, true), finished(1, false, true)],
                0,
            ),
            (
                "an outgoing finish of the same hash does not end the download",
                vec![progress(1, 1, 10, true), finished(1, true, false)],
                1,
            ),
            (
                "paused (no space)",
                vec![progress(1, 1, 10, true), paused(1)],
                0,
            ),
            (
                "another file finishing leaves this one",
                vec![progress(1, 1, 10, true), finished(2, true, true)],
                1,
            ),
            (
                "unrelated events",
                vec![
                    progress(1, 1, 10, true),
                    CoreEvent::LibraryChanged,
                    CoreEvent::PeerStatus {
                        peer: DeviceId([1; 16]),
                        online: false,
                    },
                ],
                1,
            ),
        ];
        for (label, events, want) in rows {
            let user = Arc::new(Rec::default());
            let sink = SessionSink::new(Hub::new(user.clone()));
            for e in &events {
                sink.emit(e.clone());
            }
            assert_eq!(sink.inflight(), want, "{label}");
            assert_eq!(user.take(), events, "{label}: forwarded unchanged");
        }
    }

    // Case: three downloads in flight (hashes 3, 1, 2) when the session ends with
    // `Disconnected`; then `finish` is called a second time.
    // Expected: exactly three TransferPaused{Disconnected} events in hash order 1, 2, 3; the
    // in-flight count drops to 0; the second call emits nothing.
    #[test]
    fn finish_reports_every_download_in_flight_as_paused_once() {
        let user = Arc::new(Rec::default());
        let sink = SessionSink::new(Hub::new(user.clone()));
        for h in [3u8, 1, 2] {
            sink.emit(progress(h, 1, 10, true));
        }
        user.take();
        sink.finish(PauseReason::Disconnected);
        assert_eq!(
            user.take(),
            vec![
                CoreEvent::TransferPaused {
                    hash: hash(1),
                    reason: PauseReason::Disconnected
                },
                CoreEvent::TransferPaused {
                    hash: hash(2),
                    reason: PauseReason::Disconnected
                },
                CoreEvent::TransferPaused {
                    hash: hash(3),
                    reason: PauseReason::Disconnected
                },
            ]
        );
        assert_eq!(sink.inflight(), 0);
        sink.finish(PauseReason::NetworkNotAllowed);
        assert_eq!(user.take(), vec![]);
    }

    // Case: a session ends with nothing in flight (reason NetworkNotAllowed).
    // Expected: no event at all.
    #[test]
    fn finish_with_nothing_in_flight_is_silent() {
        let user = Arc::new(Rec::default());
        let sink = SessionSink::new(Hub::new(user.clone()));
        sink.emit(progress(1, 10, 10, true));
        user.take();
        sink.finish(PauseReason::NetworkNotAllowed);
        assert_eq!(user.take(), vec![]);
    }

    // Case: a LibraryChanged emitted through a SessionSink (a merge in one session).
    // Expected: it goes through the hub, so every registered session is woken.
    #[test]
    fn session_sink_events_go_through_the_hub() {
        let hub = Hub::new(Arc::new(Rec::default()));
        let other = wakers();
        hub.register(5, other.clone());
        let sink = SessionSink::new(hub);
        sink.emit(CoreEvent::LibraryChanged);
        assert_eq!(signals(&other), (true, false, false, false, false));
    }
}
