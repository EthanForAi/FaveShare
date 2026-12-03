//! Error type, events, crate constants and the default behaviour of the shared traits
//! (`error`, `events`, `traits`, `lib`).

use lp_model::memory;
use lp_model::{
    AssetHash, AssetPresence, ChangeBatch, ConflictCopy, CoreError, CoreEvent, DeviceId,
    DeviceKind, EventSink, FavoriteKind, FavoriteRecord, FrameReceiver, FrameSender,
    GroupAuthority, Hlc, InviteOutcome, MemberEntry, MergeBase, MergeFn, NullSink, PauseReason,
    PeerCursor, RecordId, RecordKind, SyncRecord, SyncStore, VersionVector, WantedAsset,
};
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}

// ------------------------------------------------------------------ constants

#[test]
fn protocol_and_size_constants() {
    // Case: the crate's public constants.
    // Expected: protocol 2 (teams from 2, oldest supported 1); 2 MiB frames; 1 MiB chunks;
    // 30 days in trash; 90 days until a member is stale; 20 MiB phone auto-download limit.
    assert_eq!(lp_model::PROTOCOL_VERSION, 2);
    assert_eq!(lp_model::TEAM_PROTOCOL_VERSION, 2);
    assert_eq!(lp_model::MIN_PROTOCOL_VERSION, 1);
    assert_eq!(lp_model::MAX_FRAME_BYTES, 2_097_152);
    assert_eq!(lp_model::CHUNK_BYTES, 1_048_576);
    assert_eq!(lp_model::TRASH_RETENTION_MS, 2_592_000_000);
    assert_eq!(lp_model::STALE_MEMBER_MS, 7_776_000_000);
    assert_eq!(lp_model::PHONE_AUTO_DOWNLOAD_BYTES, 20_971_520);
}

#[test]
fn constants_are_consistent_with_each_other() {
    // Case: relations the protocol relies on.
    // Expected: a chunk fits in a frame with room for headers; min <= team <= current version.
    const { assert!(lp_model::CHUNK_BYTES < lp_model::MAX_FRAME_BYTES) };
    const { assert!(lp_model::MIN_PROTOCOL_VERSION <= lp_model::TEAM_PROTOCOL_VERSION) };
    const { assert!(lp_model::TEAM_PROTOCOL_VERSION <= lp_model::PROTOCOL_VERSION) };
}

// ------------------------------------------------------------------ CoreError

#[test]
fn error_display_of_every_variant() {
    // Case: each CoreError variant with sample values.
    // Expected: the exact message in each row.
    let rows: Vec<(CoreError, &str)> = vec![
        (
            CoreError::NoSpace { needed: 1024 },
            "not enough free space: need 1024 bytes",
        ),
        (
            CoreError::SourceMissing,
            "the original file is missing or unreadable",
        ),
        (
            CoreError::NotFound("favorite".into()),
            "not found: favorite",
        ),
        (
            CoreError::Corrupt("hash mismatch".into()),
            "data failed verification: hash mismatch",
        ),
        (CoreError::WrongPassword, "wrong group password"),
        (CoreError::WrongDeviceCode, "wrong or expired device code"),
        (
            CoreError::TooManyAttempts {
                retry_after_secs: 300,
            },
            "too many attempts; retry after 300 s",
        ),
        (
            CoreError::VersionMismatch {
                peer_min: 3,
                peer_max: 4,
                ours_min: 1,
                ours_max: 2,
            },
            "peer speaks protocol 3..=4, we speak 1..=2",
        ),
        (CoreError::NotMember, "device is not a member of this group"),
        (CoreError::NoGroup, "no sync group on this device"),
        (
            CoreError::NetworkNotAllowed,
            "sync is not allowed on the current network",
        ),
        (CoreError::Closed, "connection closed"),
        (CoreError::Timeout, "timed out"),
        (CoreError::Invalid("bad".into()), "invalid input: bad"),
        (CoreError::Io("disk".into()), "i/o error: disk"),
        (CoreError::Db("locked".into()), "database error: locked"),
        (CoreError::Protocol("eof".into()), "protocol error: eof"),
        (CoreError::Crypto("mac".into()), "crypto error: mac"),
    ];
    assert_eq!(rows.len(), 18, "one row per variant");
    for (err, want) in rows {
        assert_eq!(err.to_string(), want);
    }
}

#[test]
fn error_display_with_empty_and_unicode_details() {
    // Case: an empty detail string and one with CJK text.
    // Expected: the prefix stays; the detail is appended as is.
    assert_eq!(
        CoreError::Invalid(String::new()).to_string(),
        "invalid input: "
    );
    assert_eq!(
        CoreError::NotFound("收藏 🎉".into()).to_string(),
        "not found: 收藏 🎉"
    );
    assert_eq!(
        CoreError::TooManyAttempts {
            retry_after_secs: 0
        }
        .to_string(),
        "too many attempts; retry after 0 s"
    );
    assert_eq!(
        CoreError::NoSpace { needed: u64::MAX }.to_string(),
        "not enough free space: need 18446744073709551615 bytes"
    );
}

#[test]
fn errors_compare_by_variant_and_payload() {
    // Case: same variant with equal / different payloads, and different variants.
    // Expected: equal only when both match.
    assert_eq!(CoreError::Closed, CoreError::Closed);
    assert_ne!(CoreError::Closed, CoreError::Timeout);
    assert_eq!(CoreError::Io("a".into()), CoreError::Io("a".into()));
    assert_ne!(CoreError::Io("a".into()), CoreError::Io("b".into()));
    assert_ne!(CoreError::Io("a".into()), CoreError::Db("a".into()));
    assert_ne!(
        CoreError::TooManyAttempts {
            retry_after_secs: 1
        },
        CoreError::TooManyAttempts {
            retry_after_secs: 2
        }
    );
    let e = CoreError::NoSpace { needed: 9 };
    assert_eq!(e.clone(), e);
}

#[test]
fn io_errors_convert_to_the_io_variant_with_their_message() {
    // Case: std::io::Error "disk on fire" converted with From / `?`.
    // Expected: CoreError::Io("disk on fire").
    let io = std::io::Error::other("disk on fire");
    assert_eq!(CoreError::from(io), CoreError::Io("disk on fire".into()));
    fn fails() -> lp_model::Result<()> {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "no such file",
        ))?;
        Ok(())
    }
    assert_eq!(fails(), Err(CoreError::Io("no such file".into())));
}

#[test]
fn core_error_is_a_std_error() {
    // Case: CoreError used as `dyn std::error::Error`.
    // Expected: it has no source and its Display is the message.
    let e: Box<dyn std::error::Error + Send + Sync> = Box::new(CoreError::Timeout);
    assert!(e.source().is_none());
    assert_eq!(e.to_string(), "timed out");
}

// ------------------------------------------------------------------ events

struct Recorder(Mutex<Vec<CoreEvent>>);

impl EventSink for Recorder {
    fn emit(&self, event: CoreEvent) {
        self.0.lock().unwrap().push(event);
    }
}

#[test]
fn null_sink_accepts_every_event() {
    // Case: emit each event variant into NullSink through `dyn EventSink`.
    // Expected: nothing happens (no panic), from any thread (the trait is Send + Sync).
    let sink: Arc<dyn EventSink> = Arc::new(NullSink);
    let events = all_events();
    assert_eq!(events.len(), 21, "one sample per variant");
    let s = sink.clone();
    std::thread::spawn(move || {
        for e in events {
            s.emit(e);
        }
    })
    .join()
    .unwrap();
}

fn all_events() -> Vec<CoreEvent> {
    vec![
        CoreEvent::LibraryChanged,
        CoreEvent::HistoryChanged,
        CoreEvent::MembersChanged,
        CoreEvent::ItemArrived {
            id: RecordId([1; 16]),
            title: "t".into(),
            from: dev(2),
        },
        CoreEvent::DeliveryChanged { peer: dev(2) },
        CoreEvent::PeerStatus {
            peer: dev(2),
            online: true,
        },
        CoreEvent::TransferProgress {
            hash: AssetHash([3; 32]),
            done: 1,
            total: 2,
            incoming: true,
        },
        CoreEvent::TransferFinished {
            hash: AssetHash([3; 32]),
            ok: false,
            incoming: false,
        },
        CoreEvent::TransferPaused {
            hash: AssetHash([3; 32]),
            reason: PauseReason::NoSpace { needed: 5 },
        },
        CoreEvent::VersionMismatch {
            peer: dev(2),
            peer_max: 9,
        },
        CoreEvent::RemovedFromGroup,
        CoreEvent::JoinAttemptFailed { attempts: 3 },
        CoreEvent::NearbyChanged,
        CoreEvent::InviteReceived {
            id: 7,
            from_name: "Wen's Mac".into(),
            from_kind: DeviceKind::Mac,
            person_name: Some("Wen".into()),
            people: vec!["Wen".into(), "Anna".into()],
            number: 42,
            mine: true,
        },
        CoreEvent::InviteClosed { id: 7 },
        CoreEvent::InviteAnswered {
            id: 8,
            outcome: InviteOutcome::Joined,
            name: "Anna's iPhone".into(),
        },
        CoreEvent::JoinRequestReceived {
            id: 9,
            from_name: "Anna".into(),
            from_kind: DeviceKind::Iphone,
            number: 58,
        },
        CoreEvent::JoinRequestClosed { id: 9 },
        CoreEvent::JoinRequestAnswered {
            id: 10,
            outcome: InviteOutcome::Busy,
        },
        CoreEvent::SentItemsArrived {
            from: dev(3),
            clips: vec![RecordId([1; 16]), RecordId([2; 16])],
        },
        CoreEvent::PeerInOtherGroup {
            address: "172.168.21.41:52346".into(),
        },
    ]
}

/// Every variant by name (an exhaustive match: a new variant fails to compile here until
/// it gets a sample in `all_events`).
fn variant(e: &CoreEvent) -> &'static str {
    match e {
        CoreEvent::LibraryChanged => "LibraryChanged",
        CoreEvent::HistoryChanged => "HistoryChanged",
        CoreEvent::MembersChanged => "MembersChanged",
        CoreEvent::ItemArrived { .. } => "ItemArrived",
        CoreEvent::DeliveryChanged { .. } => "DeliveryChanged",
        CoreEvent::PeerStatus { .. } => "PeerStatus",
        CoreEvent::TransferProgress { .. } => "TransferProgress",
        CoreEvent::TransferFinished { .. } => "TransferFinished",
        CoreEvent::TransferPaused { .. } => "TransferPaused",
        CoreEvent::VersionMismatch { .. } => "VersionMismatch",
        CoreEvent::RemovedFromGroup => "RemovedFromGroup",
        CoreEvent::JoinAttemptFailed { .. } => "JoinAttemptFailed",
        CoreEvent::NearbyChanged => "NearbyChanged",
        CoreEvent::InviteReceived { .. } => "InviteReceived",
        CoreEvent::InviteClosed { .. } => "InviteClosed",
        CoreEvent::InviteAnswered { .. } => "InviteAnswered",
        CoreEvent::JoinRequestReceived { .. } => "JoinRequestReceived",
        CoreEvent::JoinRequestClosed { .. } => "JoinRequestClosed",
        CoreEvent::JoinRequestAnswered { .. } => "JoinRequestAnswered",
        CoreEvent::SentItemsArrived { .. } => "SentItemsArrived",
        CoreEvent::PeerInOtherGroup { .. } => "PeerInOtherGroup",
    }
}

#[test]
fn the_samples_cover_every_event_variant_once() {
    // Case: the variant names of all_events().
    // Expected: 21 distinct names (one sample per variant).
    let names: std::collections::BTreeSet<&str> = all_events().iter().map(variant).collect();
    assert_eq!(names.len(), 21);
    assert_eq!(all_events().len(), 21);
}

#[test]
fn invite_events_compare_by_every_field() {
    // Case: InviteReceived samples that differ in exactly one field (id, from_name, from_kind,
    // person_name, people order, number, mine); InviteClosed / InviteAnswered differing in
    // id, outcome or name; a clone of each.
    // Expected: each changed copy differs from the original; clones are equal.
    let base = all_events()[13].clone();
    assert!(matches!(base, CoreEvent::InviteReceived { mine: true, .. }));
    let edit = |f: &dyn Fn(&mut CoreEvent)| {
        let mut e = base.clone();
        f(&mut e);
        e
    };
    macro_rules! field {
        ($e:ident, $body:expr) => {
            |ev: &mut CoreEvent| {
                if let CoreEvent::InviteReceived {
                    id,
                    from_name,
                    from_kind,
                    person_name,
                    people,
                    number,
                    mine,
                } = ev
                {
                    let _ = (
                        &id,
                        &from_name,
                        &from_kind,
                        &person_name,
                        &people,
                        &number,
                        &mine,
                    );
                    let $e = (id, from_name, from_kind, person_name, people, number, mine);
                    $body
                }
            }
        };
    }
    assert_eq!(edit(&|_| {}), base);
    let changed = [
        ("id", edit(&field!(x, *x.0 += 1))),
        ("from_name", edit(&field!(x, *x.1 = "Other".into()))),
        ("from_kind", edit(&field!(x, *x.2 = DeviceKind::Iphone))),
        ("person_name", edit(&field!(x, *x.3 = None))),
        ("people order", edit(&field!(x, x.4.reverse()))),
        ("number", edit(&field!(x, *x.5 = 43))),
        ("mine", edit(&field!(x, *x.6 = false))),
    ];
    for (label, e) in changed {
        assert_ne!(e, base, "{label}");
    }
    assert_ne!(
        CoreEvent::InviteClosed { id: 1 },
        CoreEvent::InviteClosed { id: 2 }
    );
    let answered = |id, outcome, name: &str| CoreEvent::InviteAnswered {
        id,
        outcome,
        name: name.into(),
    };
    let a = answered(1, InviteOutcome::Declined, "B");
    assert_eq!(a.clone(), a);
    assert_ne!(a, answered(2, InviteOutcome::Declined, "B"));
    assert_ne!(a, answered(1, InviteOutcome::Busy, "B"));
    assert_ne!(a, answered(1, InviteOutcome::Declined, "C"));
}

#[test]
fn invite_outcomes_are_distinct_and_copy() {
    // Case: the six invite outcomes.
    // Expected: pairwise different; Copy (usable after being moved into an event); Debug
    // shows the variant name.
    let all = [
        InviteOutcome::Joined,
        InviteOutcome::Declined,
        InviteOutcome::Busy,
        InviteOutcome::AlreadyMember,
        InviteOutcome::NoAnswer,
        InviteOutcome::Failed,
    ];
    for (i, a) in all.iter().enumerate() {
        for (j, b) in all.iter().enumerate() {
            assert_eq!(a == b, i == j, "{a:?} vs {b:?}");
        }
    }
    let o = InviteOutcome::NoAnswer;
    let e = CoreEvent::InviteAnswered {
        id: 1,
        outcome: o,
        name: String::new(),
    };
    assert_eq!(o, InviteOutcome::NoAnswer);
    assert!(format!("{e:?}").contains("NoAnswer"));
    let names: Vec<String> = all.iter().map(|o| format!("{o:?}")).collect();
    assert_eq!(
        names,
        [
            "Joined",
            "Declined",
            "Busy",
            "AlreadyMember",
            "NoAnswer",
            "Failed"
        ]
    );
}

#[test]
fn a_sink_receives_events_in_order_and_unchanged() {
    // Case: emit all 19 sample events into a recording sink.
    // Expected: the sink holds the same 19 events in the same order.
    let rec = Recorder(Mutex::new(Vec::new()));
    for e in all_events() {
        rec.emit(e);
    }
    assert_eq!(*rec.0.lock().unwrap(), all_events());
}

#[test]
fn events_compare_by_variant_and_payload() {
    // Case: pairs of events that differ in one payload field.
    // Expected: not equal; identical ones are equal.
    assert_eq!(CoreEvent::LibraryChanged, CoreEvent::LibraryChanged);
    assert_ne!(CoreEvent::LibraryChanged, CoreEvent::HistoryChanged);
    assert_ne!(
        CoreEvent::PeerStatus {
            peer: dev(1),
            online: true
        },
        CoreEvent::PeerStatus {
            peer: dev(1),
            online: false
        }
    );
    assert_ne!(
        CoreEvent::JoinAttemptFailed { attempts: 1 },
        CoreEvent::JoinAttemptFailed { attempts: 2 }
    );
    assert_ne!(
        CoreEvent::TransferPaused {
            hash: AssetHash([3; 32]),
            reason: PauseReason::NetworkNotAllowed
        },
        CoreEvent::TransferPaused {
            hash: AssetHash([3; 32]),
            reason: PauseReason::Disconnected
        }
    );
}

#[test]
fn pause_reasons_are_distinct() {
    // Case: the three pause reasons, and NoSpace with different amounts.
    // Expected: all different from each other.
    assert_ne!(PauseReason::NetworkNotAllowed, PauseReason::Disconnected);
    assert_ne!(
        PauseReason::NoSpace { needed: 1 },
        PauseReason::NoSpace { needed: 2 }
    );
    assert_ne!(
        PauseReason::NoSpace { needed: 0 },
        PauseReason::NetworkNotAllowed
    );
    assert_eq!(
        PauseReason::NoSpace { needed: 7 },
        PauseReason::NoSpace { needed: 7 }
    );
}

// ------------------------------------------------------------------ plain data types in `traits`

#[test]
fn change_batch_and_peer_cursor_defaults() {
    // Case: Default of ChangeBatch and PeerCursor.
    // Expected: no records, seq 0, no more; nothing acknowledged, never seen, no full
    // reconcile pending.
    let b = ChangeBatch::default();
    assert!(b.records.is_empty());
    assert_eq!(b.last_seq, 0);
    assert!(!b.more);
    let c = PeerCursor::default();
    assert_eq!(c.sent_acked_seq, 0);
    assert_eq!(c.last_seen, Hlc::ZERO);
    assert!(!c.needs_full_reconcile);
    assert_eq!(c, PeerCursor::default());
}

#[test]
fn asset_presence_and_wanted_asset_compare_by_value() {
    // Case: the three presence states and two wanted assets.
    // Expected: equal only with equal payloads.
    assert_eq!(AssetPresence::Missing, AssetPresence::Missing);
    assert_ne!(AssetPresence::Missing, AssetPresence::Partial { have: 0 });
    assert_ne!(
        AssetPresence::Partial { have: 5 },
        AssetPresence::Full { size: 5 }
    );
    assert_eq!(
        AssetPresence::Full { size: 5 },
        AssetPresence::Full { size: 5 }
    );
    let w = WantedAsset {
        hash: AssetHash([1; 32]),
        size: 3,
    };
    assert_eq!(w.clone(), w);
    assert_ne!(
        w,
        WantedAsset {
            hash: AssetHash([1; 32]),
            size: 4
        }
    );
}

// ------------------------------------------------------------------ SyncStore::put_merged (default method)

/// A store that keeps one record slot and lets the test choose how often `merge_put` calls
/// the merge function.
struct OneSlotStore {
    slot: Mutex<Option<SyncRecord>>,
    conflicts: Mutex<Vec<ConflictCopy>>,
    merge_calls: usize,
    writes: Mutex<u32>,
}

impl OneSlotStore {
    fn new(initial: Option<SyncRecord>) -> Self {
        OneSlotStore {
            slot: Mutex::new(initial),
            conflicts: Mutex::new(Vec::new()),
            merge_calls: 1,
            writes: Mutex::new(0),
        }
    }
}

impl SyncStore for OneSlotStore {
    fn local_device(&self) -> DeviceId {
        dev(1)
    }
    fn current_seq(&self) -> lp_model::Result<u64> {
        Ok(0)
    }
    fn changes_since(&self, _after: u64, _limit: usize) -> lp_model::Result<ChangeBatch> {
        Ok(ChangeBatch::default())
    }
    fn get(&self, _kind: RecordKind, _id: &RecordId) -> lp_model::Result<Option<SyncRecord>> {
        Ok(self.slot.lock().unwrap().clone())
    }
    fn merge_put(
        &self,
        _kind: RecordKind,
        _id: &RecordId,
        merge: &mut MergeFn<'_>,
    ) -> lp_model::Result<bool> {
        let mut slot = self.slot.lock().unwrap();
        let mut wrote = false;
        for _ in 0..self.merge_calls {
            let base = MergeBase {
                local: slot.as_ref(),
                conflicts: &[],
                collected: false,
            };
            if let Some((record, conflicts)) = merge(&base)? {
                *slot = Some(record);
                *self.conflicts.lock().unwrap() = conflicts;
                *self.writes.lock().unwrap() += 1;
                wrote = true;
            }
        }
        Ok(wrote)
    }
    fn was_collected(&self, _id: &RecordId) -> lp_model::Result<bool> {
        Ok(false)
    }
    fn record_index(&self) -> lp_model::Result<Vec<(RecordKind, RecordId, VersionVector)>> {
        Ok(Vec::new())
    }
    fn peer_cursor(&self, _peer: &DeviceId) -> lp_model::Result<PeerCursor> {
        Ok(PeerCursor::default())
    }
    fn set_peer_cursor(&self, _peer: &DeviceId, _cursor: &PeerCursor) -> lp_model::Result<()> {
        Ok(())
    }
    fn observe_hlc(&self, _hlc: Hlc) {}
    fn now_hlc(&self) -> Hlc {
        Hlc::ZERO
    }
    fn membership_log(&self) -> lp_model::Result<Vec<MemberEntry>> {
        Ok(Vec::new())
    }
    fn append_members(&self, _entries: &[MemberEntry]) -> lp_model::Result<()> {
        Ok(())
    }
}

fn favorite(title: &str, vv: &[(u8, u64)]) -> SyncRecord {
    let mut f = FavoriteRecord::new(
        RecordId([0xf1; 16]),
        FavoriteKind::Text,
        dev(1),
        Hlc::new(1, 0),
        title.into(),
        None,
        None,
        None,
    );
    f.vv = VersionVector(vv.iter().map(|&(d, c)| (dev(d), c)).collect());
    SyncRecord::Favorite(f)
}

fn title_of(r: &SyncRecord) -> String {
    match r {
        SyncRecord::Favorite(f) => f.title.value.clone(),
        SyncRecord::Collection(c) => c.name.value.clone(),
    }
}

#[test]
fn put_merged_into_an_empty_slot_writes_the_record() {
    // Case: nothing stored; put_merged(record {dev1: 1}).
    // Expected: Ok; the record is stored; exactly one write.
    let store = OneSlotStore::new(None);
    assert_eq!(store.put_merged(favorite("new", &[(1, 1)]), vec![]), Ok(()));
    assert_eq!(
        store.slot.lock().unwrap().as_ref().map(title_of).as_deref(),
        Some("new")
    );
    assert_eq!(*store.writes.lock().unwrap(), 1);
}

#[test]
fn put_merged_table_against_a_stored_record() {
    // Case: a stored record with vv {dev1: 2, dev2: 1}; incoming records with various vectors.
    // Expected: written when the incoming vector covers the stored one (equal or ahead);
    // otherwise CoreError::Invalid("stale merge: record changed locally; merge again") and the
    // stored record is untouched.
    let stale = Err(CoreError::Invalid(
        "stale merge: record changed locally; merge again".into(),
    ));
    type Row<'a> = (&'a str, &'a [(u8, u64)], lp_model::Result<()>);
    let rows: [Row; 6] = [
        ("equal vector", &[(1, 2), (2, 1)], Ok(())),
        ("ahead on one device", &[(1, 3), (2, 1)], Ok(())),
        (
            "ahead with a third device",
            &[(1, 2), (2, 1), (3, 1)],
            Ok(()),
        ),
        ("behind on one device", &[(1, 1), (2, 1)], stale.clone()),
        ("concurrent", &[(1, 3)], stale.clone()),
        ("empty vector", &[], stale),
    ];
    for (label, incoming_vv, want) in rows {
        let store = OneSlotStore::new(Some(favorite("stored", &[(1, 2), (2, 1)])));
        let got = store.put_merged(favorite("incoming", incoming_vv), vec![]);
        assert_eq!(got, want, "{label}");
        let now = store.slot.lock().unwrap().as_ref().map(title_of).unwrap();
        let want_title = if want.is_ok() { "incoming" } else { "stored" };
        assert_eq!(now, want_title, "{label}");
    }
}

#[test]
fn put_merged_refuses_a_store_that_calls_the_merge_function_twice() {
    // Case: a store whose merge_put invokes the merge function twice.
    // Expected: CoreError::Invalid("merge called twice") from the second call.
    let mut store = OneSlotStore::new(None);
    store.merge_calls = 2;
    assert_eq!(
        store.put_merged(favorite("new", &[(1, 1)]), vec![]),
        Err(CoreError::Invalid("merge called twice".into()))
    );
}

#[test]
fn favorites_with_asset_defaults_to_unknown() {
    // Case: a store that does not override favorites_with_asset.
    // Expected: Ok(None) ("unknown": the file is served as before teams).
    let store = OneSlotStore::new(None);
    assert_eq!(
        store
            .favorites_with_asset(&AssetHash([1; 32]))
            .map(|o| o.is_none()),
        Ok(true)
    );
}

// ------------------------------------------------------------------ GroupAuthority::people (default method)

struct BareAuthority;

impl GroupAuthority for BareAuthority {
    fn accept_members(
        &self,
        _local: &[MemberEntry],
        _incoming: &[MemberEntry],
    ) -> Vec<MemberEntry> {
        Vec::new()
    }
    fn is_member(&self, _log: &[MemberEntry], _device: &DeviceId) -> bool {
        false
    }
    fn group_config(&self) -> Option<Vec<u8>> {
        None
    }
    fn apply_group_config(&self, _blob: &[u8]) -> lp_model::Result<bool> {
        Ok(false)
    }
}

#[test]
fn group_authority_people_defaults_to_the_single_person_view() {
    // Case: an authority that does not override people().
    // Expected: the single-person view (everything visible to everyone).
    let p = BareAuthority.people(&[]);
    assert!(p.is_single());
    assert_eq!(p.count(), 1);
}

// ------------------------------------------------------------------ in-memory frame channel

fn noop_waker() -> Waker {
    Waker::noop().clone()
}

/// Minimal executor: the memory channel only needs to be polled again.
fn block_on<F: Future>(f: F) -> F::Output {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    let mut f = pin!(f);
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        std::thread::yield_now();
    }
}

#[test]
fn memory_pair_delivers_frames_in_order_in_both_directions() {
    // Case: A sends three frames (empty, one byte, 100 000 bytes) to B; B sends one to A.
    // Expected: each side receives exactly what the other sent, in order.
    let ((mut a_tx, mut a_rx), (mut b_tx, mut b_rx)) = memory::pair();
    let big: Vec<u8> = (0..100_000u32).map(|i| (i % 251) as u8).collect();
    block_on(async {
        a_tx.send(Vec::new()).await.unwrap();
        a_tx.send(vec![7]).await.unwrap();
        a_tx.send(big.clone()).await.unwrap();
        b_tx.send(b"reply".to_vec()).await.unwrap();
        assert_eq!(b_rx.recv().await, Ok(Some(Vec::new())));
        assert_eq!(b_rx.recv().await, Ok(Some(vec![7])));
        assert_eq!(b_rx.recv().await, Ok(Some(big)));
        assert_eq!(a_rx.recv().await, Ok(Some(b"reply".to_vec())));
    });
}

#[test]
fn memory_receiver_returns_none_after_the_sender_is_dropped_and_the_queue_is_drained() {
    // Case: A sends two frames and is dropped.
    // Expected: B receives both frames, then Ok(None) (clean close), again Ok(None).
    let ((mut a_tx, _a_rx), (_b_tx, mut b_rx)) = memory::pair();
    block_on(async {
        a_tx.send(vec![1]).await.unwrap();
        a_tx.send(vec![2]).await.unwrap();
        drop(a_tx);
        assert_eq!(b_rx.recv().await, Ok(Some(vec![1])));
        assert_eq!(b_rx.recv().await, Ok(Some(vec![2])));
        assert_eq!(b_rx.recv().await, Ok(None));
        assert_eq!(b_rx.recv().await, Ok(None));
    });
}

#[test]
fn memory_sender_fails_with_closed_after_the_receiver_is_dropped() {
    // Case: B's receiver is dropped, then A sends.
    // Expected: CoreError::Closed.
    let ((mut a_tx, _a_rx), (_b_tx, b_rx)) = memory::pair();
    drop(b_rx);
    assert_eq!(block_on(a_tx.send(vec![1])), Err(CoreError::Closed));
}

#[test]
fn memory_receiver_is_pending_while_nothing_was_sent() {
    // Case: poll recv() once on an empty channel whose sender is alive, then send a frame.
    // Expected: Pending first; after the send the same future resolves to the frame.
    let ((mut a_tx, _a_rx), (_b_tx, mut b_rx)) = memory::pair();
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(b_rx.recv());
    assert!(fut.as_mut().poll(&mut cx).is_pending());
    assert!(fut.as_mut().poll(&mut cx).is_pending());
    block_on(a_tx.send(vec![9])).unwrap();
    assert_eq!(block_on(fut), Ok(Some(vec![9])));
}

#[test]
fn memory_pair_directions_are_independent() {
    // Case: A's sender is dropped while B's sender stays.
    // Expected: B's receiver sees the close (None); A still receives what B sends.
    let ((a_tx, mut a_rx), (mut b_tx, mut b_rx)) = memory::pair();
    drop(a_tx);
    block_on(async {
        assert_eq!(b_rx.recv().await, Ok(None));
        b_tx.send(vec![5]).await.unwrap();
        assert_eq!(a_rx.recv().await, Ok(Some(vec![5])));
    });
}

#[test]
fn memory_pair_works_across_threads() {
    // Case: one thread sends 1 000 numbered frames, another receives them.
    // Expected: all 1 000 arrive in order, then None.
    let ((mut a_tx, _a_rx), (_b_tx, mut b_rx)) = memory::pair();
    let sender = std::thread::spawn(move || {
        for i in 0..1000u32 {
            block_on(a_tx.send(i.to_be_bytes().to_vec())).unwrap();
        }
    });
    let mut got = Vec::new();
    while let Some(f) = block_on(b_rx.recv()).unwrap() {
        got.push(u32::from_be_bytes(f.try_into().unwrap()));
    }
    sender.join().unwrap();
    assert_eq!(got, (0..1000).collect::<Vec<u32>>());
}
