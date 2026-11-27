//! Status as the apps see it, on real nodes: `group_state` member statuses and pending
//! counts, `sync_status` phases, `delivery` lines and `delivery_states` badges.
//! (The pure decision tables are unit tests in `src/status.rs`.)

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, DeviceKind, Hlc, RecordId, PROTOCOL_VERSION};
use lp_node::{
    DeliveryState, DeviceLine, DeviceStatus, FavoriteDelivery, Profile, SyncPhase, SyncStatus,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn status(phase: SyncPhase, online: u32, total: u32, pending: u64) -> SyncStatus {
    SyncStatus {
        phase,
        online_peers: online,
        total_peers: total,
        pending_changes: pending,
        transfers_in_flight: 0,
    }
}

// Case: a favorite on a device without a group, then after founding a group of one; an id
// that does not exist; an empty id list.
// Expected: the delivery is OnlyHere with exactly one line (this device, SavedHere);
// `delivery` of an unknown id is NotFound("favorite <id>"); `delivery_states` gives OnlyHere
// for known and unknown ids alike, in the order asked, and an empty list for no ids.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delivery_alone_is_only_here() {
    let root = tmp();
    let a = Dev::start("Studio Mac", root.path()).await;
    let id = a.note("just here");
    let unknown = RecordId::new();
    let alone = FavoriteDelivery {
        state: DeliveryState::OnlyHere,
        lines: vec![DeviceLine {
            device: a.node.device_id(),
            name: "Studio Mac".into(),
            kind: DeviceKind::Mac,
            is_self: true,
            status: DeviceStatus::SavedHere,
        }],
    };
    assert_eq!(a.node.delivery(&id).unwrap(), alone);
    assert_eq!(
        a.node.delivery(&unknown),
        Err(CoreError::NotFound(format!(
            "favorite {}",
            unknown.to_hex()
        )))
    );
    assert_eq!(
        a.node.delivery_states(&[unknown, id, unknown]).unwrap(),
        vec![DeliveryState::OnlyHere; 3]
    );
    assert_eq!(a.node.delivery_states(&[]).unwrap(), vec![]);

    a.node.create_group(PW).await.unwrap();
    assert_eq!(a.node.delivery(&id).unwrap(), alone, "a group of one");
    assert_eq!(
        a.node.delivery_states(&[id]).unwrap(),
        vec![DeliveryState::OnlyHere]
    );
    a.node.shutdown().await;
}

// Case: a group of three, all connected; A saves two notes and both others acknowledge them.
// Expected: delivery is Synced with three lines: this device first (SavedHere), then the
// others in the order they joined, each UpToDate with its name and kind; the badges for
// [note 2, unknown, note 1] are [Synced, OnlyHere, Synced]; the group state shows both
// members online, UpToDate, 0 pending, seen at some time; the phase is UpToDate (2 of 2).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delivery_synced_to_two_members() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start_with("iPhone", &root.path().join("b"), Profile::Phone, tuning()).await;
    let c = Dev::start("Mac 3", &root.path().join("c")).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    c.join_mine(&a, PW).await.unwrap();
    let (n1, n2) = (a.note("one"), a.note("two"));
    // 30 s: normally ≈ 0.4 s; the margin covers a machine saturated by parallel builds (one
    // earlier timeout at 10 s happened only then; 40 runs under 24 CPU burners all passed).
    wait_until(30, "both delivered everywhere", || {
        a.node.delivery_states(&[n1, n2]).unwrap() == vec![DeliveryState::Synced; 2]
    })
    .await;
    assert_eq!(
        a.node.delivery(&n1).unwrap(),
        FavoriteDelivery {
            state: DeliveryState::Synced,
            lines: vec![
                DeviceLine {
                    device: a.node.device_id(),
                    name: "Mac".into(),
                    kind: DeviceKind::Mac,
                    is_self: true,
                    status: DeviceStatus::SavedHere,
                },
                DeviceLine {
                    device: b.node.device_id(),
                    name: "iPhone".into(),
                    kind: DeviceKind::Iphone,
                    is_self: false,
                    status: DeviceStatus::UpToDate,
                },
                DeviceLine {
                    device: c.node.device_id(),
                    name: "Mac 3".into(),
                    kind: DeviceKind::Mac,
                    is_self: false,
                    status: DeviceStatus::UpToDate,
                },
            ],
        }
    );
    assert_eq!(
        a.node.delivery_states(&[n2, RecordId::new(), n1]).unwrap(),
        vec![
            DeliveryState::Synced,
            DeliveryState::OnlyHere,
            DeliveryState::Synced
        ]
    );
    let g = a.node.group_state().unwrap();
    assert_eq!(g.members.len(), 3);
    for m in &g.members[1..] {
        assert!(m.online, "{}", m.name);
        assert_eq!(m.status, DeviceStatus::UpToDate, "{}", m.name);
        assert_eq!(m.pending_changes, 0, "{}", m.name);
        assert!(m.last_seen > Hlc::ZERO, "{}", m.name);
    }
    assert_eq!(
        g.members[0].last_seen,
        Hlc::ZERO,
        "this device has no 'last seen'"
    );
    assert!(
        !g.members[0].online,
        "this device is not listed as a connected peer"
    );
    assert_eq!(
        a.node.sync_status().unwrap(),
        status(SyncPhase::UpToDate, 2, 2, 0)
    );
    // B and C both joined through A and have no connection to each other (no Bonjour in this
    // test), so from B's side C is unreachable: the note is on A (UpToDate) but "Waiting"
    // overall, with C's line Offline.
    wait_until(10, "B's view of A", || {
        b.node.delivery(&n1).unwrap().lines[1].status == DeviceStatus::UpToDate
    })
    .await;
    let db = b.node.delivery(&n1).unwrap();
    assert_eq!(db.lines[0].status, DeviceStatus::SavedHere);
    assert_eq!(db.lines[2].device, c.node.device_id());
    assert_eq!(db.lines[2].status, DeviceStatus::Offline);
    assert_eq!(db.state, DeliveryState::Waiting);
    for d in [&a, &b, &c] {
        d.node.shutdown().await;
    }
}

// Case: two connected devices; A saves a note and B receives it.
// Expected: the receiving side also ends up with the badge Synced and A's line UpToDate
// (nothing of B's is waiting for A).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_receiving_side_shows_synced_too() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let id = a.note("from A");
    wait_until(5, "arrived", || b.has(&id)).await;
    wait_until(10, "B shows it as synced", || {
        b.node.delivery(&id).unwrap().state == DeliveryState::Synced
    })
    .await;
    let d = b.node.delivery(&id).unwrap();
    assert_eq!(d.lines.len(), 2);
    assert_eq!(d.lines[0].status, DeviceStatus::SavedHere);
    assert_eq!(d.lines[1].device, a.node.device_id());
    assert_eq!(d.lines[1].status, DeviceStatus::UpToDate);
    wait_until(5, "B up to date", || {
        b.node.sync_status().unwrap() == status(SyncPhase::UpToDate, 1, 1, 0)
    })
    .await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: a group of three; B and C are off the network; A saves two notes; then only B
// returns.
// Expected: while both are away: phase Offline (0 of 2), 2 pending (the maximum over
// members, not the sum 4), both lines Offline, badge Waiting, each member 2 pending. After B
// returns and acknowledges: B UpToDate/0 pending, C still Offline/2 pending, badge still
// Waiting, 1 of 2 online, 2 pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pending_counts_per_member_and_overall() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2", "Mac 3"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    b.node.set_network_allowed(false);
    c.node.set_network_allowed(false);
    wait_until(5, "both away", || a.online() == 0).await;
    let (n1, _n2) = (a.note("one"), a.note("two"));

    assert_eq!(
        a.node.sync_status().unwrap(),
        status(SyncPhase::Offline, 0, 2, 2)
    );
    let d = a.node.delivery(&n1).unwrap();
    assert_eq!(d.state, DeliveryState::Waiting);
    assert_eq!(
        d.lines.iter().map(|l| l.status).collect::<Vec<_>>(),
        vec![
            DeviceStatus::SavedHere,
            DeviceStatus::Offline,
            DeviceStatus::Offline
        ]
    );
    let g = a.node.group_state().unwrap();
    for m in &g.members[1..] {
        assert_eq!(
            (m.status, m.pending_changes, m.online),
            (DeviceStatus::Offline, 2, false),
            "{}",
            m.name
        );
    }

    b.node.set_network_allowed(true);
    let ib = b.node.device_id();
    wait_until(10, "B acknowledged", || {
        a.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == ib && m.pending_changes == 0 && m.online)
    })
    .await;
    let g = a.node.group_state().unwrap();
    let (mb, mc) = (
        g.members.iter().find(|m| m.device == ib).unwrap(),
        g.members
            .iter()
            .find(|m| m.device == c.node.device_id())
            .unwrap(),
    );
    assert_eq!(mb.status, DeviceStatus::UpToDate);
    assert_eq!(
        (mc.status, mc.pending_changes, mc.online),
        (DeviceStatus::Offline, 2, false)
    );
    let d = a.node.delivery(&n1).unwrap();
    assert_eq!(d.state, DeliveryState::Waiting);
    assert_eq!(
        d.lines.iter().map(|l| l.status).collect::<Vec<_>>(),
        vec![
            DeviceStatus::SavedHere,
            DeviceStatus::UpToDate,
            DeviceStatus::Offline
        ]
    );
    let st = a.node.sync_status().unwrap();
    assert_eq!(
        (st.online_peers, st.total_peers, st.pending_changes),
        (1, 2, 2)
    );
    // Characterization: with one member connected and another away with changes pending, the
    // overall phase is Syncing ("connected and changes are pending"), although nothing can
    // move until the absent member returns. Reported to the lead as a question.
    assert_eq!(st.phase, SyncPhase::Syncing);
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: A pauses sync, then saves a note; later it resumes.
// Expected: while paused: phase Paused (0 of 1 online, 1 pending), B's line and member
// status Paused, badge Waiting. A note that B had already acknowledged stays UpToDate/Synced
// even while paused. After resuming: delivered, badge Synced, phase UpToDate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_status_everywhere() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let old = a.note("delivered before the pause");
    wait_until(5, "delivered", || {
        a.node.delivery(&old).unwrap().state == DeliveryState::Synced
    })
    .await;
    a.node.set_sync_paused(true).unwrap();
    wait_until(5, "session closed", || a.online() == 0 && b.online() == 0).await;
    let new = a.note("saved while paused");

    assert_eq!(
        a.node.sync_status().unwrap(),
        status(SyncPhase::Paused, 0, 1, 1)
    );
    let d = a.node.delivery(&new).unwrap();
    assert_eq!(d.state, DeliveryState::Waiting);
    assert_eq!(d.lines[1].status, DeviceStatus::Paused);
    let g = a.node.group_state().unwrap();
    assert_eq!(
        (g.members[1].status, g.members[1].pending_changes),
        (DeviceStatus::Paused, 1)
    );
    let d_old = a.node.delivery(&old).unwrap();
    assert_eq!(d_old.state, DeliveryState::Synced);
    assert_eq!(d_old.lines[1].status, DeviceStatus::UpToDate);
    assert_eq!(
        a.node.delivery_states(&[old, new]).unwrap(),
        vec![DeliveryState::Synced, DeliveryState::Waiting]
    );
    // The other device is not paused: it just sees its peer gone.
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::Offline);

    a.node.set_sync_paused(false).unwrap();
    wait_until(10, "delivered after resuming", || {
        a.node.delivery(&new).unwrap().state == DeliveryState::Synced
    })
    .await;
    assert!(b.has(&new));
    wait_until(5, "up to date", || {
        a.node.sync_status().unwrap() == status(SyncPhase::UpToDate, 1, 1, 0)
    })
    .await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: A's network rule forbids sync and A is also paused; then the pause is lifted while
// the network is still off.
// Expected: "paused" wins while both apply (phase Paused, line Paused); with only the
// network off: phase WaitingForNetwork, line and member status WaitingForNetwork, 1 pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_beats_waiting_for_network() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    a.node.set_network_allowed(false);
    a.node.set_sync_paused(true).unwrap();
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    let id = a.note("queued");
    assert_eq!(a.node.sync_status().unwrap().phase, SyncPhase::Paused);
    assert_eq!(
        a.node.delivery(&id).unwrap().lines[1].status,
        DeviceStatus::Paused
    );

    a.node.set_sync_paused(false).unwrap();
    assert_eq!(
        a.node.sync_status().unwrap(),
        status(SyncPhase::WaitingForNetwork, 0, 1, 1)
    );
    assert_eq!(
        a.node.delivery(&id).unwrap().lines[1].status,
        DeviceStatus::WaitingForNetwork
    );
    let g = a.node.group_state().unwrap();
    assert_eq!(
        (g.members[1].status, g.members[1].pending_changes),
        (DeviceStatus::WaitingForNetwork, 1)
    );
    assert_eq!(
        a.node.listen_port(),
        None,
        "still no listener without the network"
    );
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: B is connected but stops reading (its incoming frames are held), and A saves a note.
// Expected: on A the note is "Sending": badge Sending, B's line Sending, member status
// Sending with 1 pending and online, phase Syncing (1 of 1, 1 pending). When B reads again:
// Synced / UpToDate / phase UpToDate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sending_while_the_peer_has_not_acknowledged() {
    let root = tmp();
    let tap = Arc::new(HoldTap::default());
    let mut tb = tuning();
    tb.frame_tap = Some(tap.clone());
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start_with("Mac 2", &root.path().join("b"), Profile::Desktop, tb).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    let warm = a.note("warm up");
    wait_until(5, "connected and in sync", || {
        a.node.delivery(&warm).unwrap().state == DeliveryState::Synced
    })
    .await;

    tap.hold.store(true, Ordering::SeqCst);
    let id = a.note("held back");
    wait_until(5, "shown as sending", || {
        a.node.delivery(&id).unwrap().state == DeliveryState::Sending
    })
    .await;
    assert_eq!(
        a.node.delivery(&id).unwrap().lines[1].status,
        DeviceStatus::Sending
    );
    assert_eq!(
        a.node.delivery_states(&[warm, id]).unwrap(),
        vec![DeliveryState::Synced, DeliveryState::Sending]
    );
    let g = a.node.group_state().unwrap();
    assert_eq!(
        (
            g.members[1].status,
            g.members[1].pending_changes,
            g.members[1].online
        ),
        (DeviceStatus::Sending, 1, true)
    );
    assert_eq!(
        a.node.sync_status().unwrap(),
        status(SyncPhase::Syncing, 1, 1, 1)
    );

    tap.hold.store(false, Ordering::SeqCst);
    wait_until(10, "delivered", || {
        a.node.delivery(&id).unwrap().state == DeliveryState::Synced
    })
    .await;
    assert!(b.has(&id));
    wait_until(5, "up to date", || {
        a.node.sync_status().unwrap() == status(SyncPhase::UpToDate, 1, 1, 0)
    })
    .await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: B speaks only protocol version 99 (TC41); A speaks the current version. B joins and
// both try to sync; A saves a note.
// Expected: no session forms; each side emits VersionMismatch for the other with the other's
// highest version (99 on A, the current version on B); on A the note's line for B and B's
// member status are UpdateRequired (1 pending, not online), the badge is Waiting and the
// phase Offline. After B restarts speaking the current version the note arrives and B is
// UpToDate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_incompatible_peer_is_update_required() {
    let root = tmp();
    let mut old = tuning();
    old.session.proto_min = 99;
    old.session.proto_max = 99;
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let mut b = Dev::start_with("Old Mac", &root.path().join("b"), Profile::Desktop, old).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    let (ia, ib) = (a.node.device_id(), b.node.device_id());
    wait_until(10, "both noticed the mismatch", || {
        a.events.events().contains(&CoreEvent::VersionMismatch {
            peer: ib,
            peer_max: 99,
        }) && b.events.events().contains(&CoreEvent::VersionMismatch {
            peer: ia,
            peer_max: PROTOCOL_VERSION,
        })
    })
    .await;
    wait_until(5, "no session", || a.online() == 0 && b.online() == 0).await;
    let id = a.note("for a device that needs an update");
    let d = a.node.delivery(&id).unwrap();
    assert_eq!(d.state, DeliveryState::Waiting);
    assert_eq!(d.lines[1].status, DeviceStatus::UpdateRequired);
    let g = a.node.group_state().unwrap();
    assert_eq!(
        (
            g.members[1].status,
            g.members[1].pending_changes,
            g.members[1].online
        ),
        (DeviceStatus::UpdateRequired, 1, false)
    );
    assert_eq!(
        a.node.sync_status().unwrap(),
        status(SyncPhase::Offline, 0, 1, 1)
    );
    assert!(!b.has(&id));

    b.restart(tuning()).await;
    wait_until(10, "syncs after the update", || b.has(&id)).await;
    wait_until(5, "up to date", || {
        a.node.group_state().unwrap().members[1].status == DeviceStatus::UpToDate
    })
    .await;
    assert_eq!(a.node.delivery(&id).unwrap().state, DeliveryState::Synced);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: a removed device looks at its own status; the remaining member looks at a note.
// Expected: the removed device has no peers (delivery OnlyHere, one line; 0 of 0 peers,
// phase RemovedFromGroup); the remaining member no longer lists the removed device in the
// delivery lines (OnlyHere again, one line) and is UpToDate with 0 peers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_members_do_not_count_for_delivery() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let id = a.note("before");
    wait_until(5, "synced", || b.has(&id)).await;
    a.node.remove_member(&b.node.device_id()).unwrap();
    wait_until(5, "B told", || b.node.group_state().unwrap().removed).await;
    let later = a.note("after");

    let da = a.node.delivery(&later).unwrap();
    assert_eq!(da.state, DeliveryState::OnlyHere);
    assert_eq!(da.lines.len(), 1);
    assert_eq!(
        a.node.sync_status().unwrap(),
        status(SyncPhase::UpToDate, 0, 0, 0)
    );
    let mine = b.note("written after being removed");
    let db = b.node.delivery(&mine).unwrap();
    assert_eq!(db.state, DeliveryState::OnlyHere);
    assert_eq!(db.lines.len(), 1);
    assert_eq!(
        b.node.delivery_states(&[mine, id]).unwrap(),
        vec![DeliveryState::OnlyHere; 2]
    );
    assert_eq!(
        b.node.sync_status().unwrap(),
        status(SyncPhase::RemovedFromGroup, 0, 0, 0)
    );
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: B downloads a 4 MiB file from A over a slowed-down connection.
// Expected: while it downloads, B reports one transfer in flight with phase Syncing and its
// own delivery line as Downloading{have, total = 4 MiB} with 0 < have < total; when it is
// done: 0 transfers in flight, the line is SavedHere and the file verifies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_download_in_progress_is_reported() {
    const SIZE: usize = 4 * 1024 * 1024;
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let proxy = Proxy::start(a.port().await).await;
    b.join_mine_via(&a, &proxy, PW).await.unwrap();
    wait_until(5, "connected", || b.online() == 1).await;
    proxy.set_delay_ms(15);
    let src = root.path().join("clip.mov");
    std::fs::write(&src, bytes(5, SIZE)).unwrap();
    let fav = a
        .node
        .store()
        .import_file(&src, None, None)
        .unwrap()
        .favorite_id;

    let mut seen = None;
    wait_until(30, "download seen in progress", || {
        let st = b.node.sync_status().unwrap();
        if st.transfers_in_flight == 1 {
            if let Ok(d) = b.node.delivery(&fav) {
                if let DeviceStatus::Downloading { have, total } = d.lines[0].status {
                    if have > 0 {
                        seen = Some((st.phase, have, total));
                    }
                }
            }
        }
        seen.is_some()
    })
    .await;
    let (phase, have, total) = seen.unwrap();
    assert_eq!(phase, SyncPhase::Syncing);
    assert_eq!(total, SIZE as u64);
    assert!(have < total, "{have} of {total}");

    proxy.set_delay_ms(0);
    wait_until(30, "download finished", || {
        b.node.delivery(&fav).unwrap().lines[0].status == DeviceStatus::SavedHere
    })
    .await;
    wait_until(5, "no transfer in flight", || {
        b.node.sync_status().unwrap().transfers_in_flight == 0
    })
    .await;
    let path = b.node.store().favorite_file_path(&fav).unwrap().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes(5, SIZE));
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: a phone whose auto-download limit is 0 MB receives a file favorite from the Mac; the
// user then opens it (`ensure_local`), and later asks to keep another one offline.
// Expected: the record arrives without the file (the phone's own line says
// DownloadsWhenOpened); `ensure_local` returns Remote at once and the file then downloads
// (line SavedHere, bytes identical); `ensure_local` on it afterwards returns Local;
// `set_keep_offline(true)` on a second file downloads that one too; a text favorite has no
// file (None); an unknown id is NotFound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_files_download_when_asked_for() {
    use lp_store::LocalState;
    let root = tmp();
    let mac = Dev::start("Mac", &root.path().join("mac")).await;
    let phone = Dev::start_with(
        "iPhone",
        &root.path().join("phone"),
        Profile::Phone,
        tuning(),
    )
    .await;
    let mut s = phone.node.store().settings().unwrap();
    s.phone_auto_download_mb = 0;
    phone.node.store().update_settings(&s).unwrap();
    mac.node.create_group(PW).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();

    let import = |name: &str, seed: u64| {
        let p = root.path().join(name);
        std::fs::write(&p, bytes(seed, 200_000)).unwrap();
        mac.node
            .store()
            .import_file(&p, None, None)
            .unwrap()
            .favorite_id
    };
    let (f1, f2) = (import("one.pdf", 1), import("two.pdf", 2));
    let text = mac.note("no file");
    wait_until(10, "records on the phone", || {
        phone.has(&f1) && phone.has(&f2) && phone.has(&text)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        phone.node.store().local_state(&f1).unwrap(),
        LocalState::Remote
    );
    assert_eq!(
        phone.node.delivery(&f1).unwrap().lines[0].status,
        DeviceStatus::DownloadsWhenOpened
    );

    assert_eq!(phone.node.ensure_local(&f1), Ok(LocalState::Remote));
    wait_until(10, "f1 downloaded", || {
        phone.node.store().local_state(&f1).unwrap() == LocalState::Local
    })
    .await;
    assert_eq!(phone.node.ensure_local(&f1), Ok(LocalState::Local));
    assert_eq!(
        phone.node.delivery(&f1).unwrap().lines[0].status,
        DeviceStatus::SavedHere
    );
    let path = phone.node.store().favorite_file_path(&f1).unwrap().unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes(1, 200_000));
    assert_eq!(
        phone.node.store().local_state(&f2).unwrap(),
        LocalState::Remote,
        "only the one that was asked for"
    );

    phone.node.set_keep_offline(&f2, true).unwrap();
    wait_until(10, "f2 downloaded", || {
        phone.node.store().local_state(&f2).unwrap() == LocalState::Local
    })
    .await;
    assert!(phone.node.store().favorite(&f2).unwrap().keep_offline);
    phone.node.set_keep_offline(&f2, false).unwrap();
    assert!(!phone.node.store().favorite(&f2).unwrap().keep_offline);
    assert_eq!(
        phone.node.store().local_state(&f2).unwrap(),
        LocalState::Local,
        "turning it off does not delete the file"
    );

    assert_eq!(phone.node.ensure_local(&text), Ok(LocalState::None));
    let unknown = RecordId::new();
    let not_found = Err(CoreError::NotFound(format!(
        "favorite {}",
        unknown.to_hex()
    )));
    assert_eq!(phone.node.ensure_local(&unknown), not_found);
    assert_eq!(
        phone.node.set_keep_offline(&unknown, true),
        not_found.clone().map(|_| ())
    );
    mac.node.shutdown().await;
    phone.node.shutdown().await;
}

// Case: the phone's auto-download limit is raised from 0 to "always" (-1) and the node is
// told that the download policy changed.
// Expected: a file that was only a record before is downloaded without being opened.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn raising_the_auto_download_limit_fetches_waiting_files() {
    use lp_store::LocalState;
    let root = tmp();
    let mac = Dev::start("Mac", &root.path().join("mac")).await;
    let phone = Dev::start_with(
        "iPhone",
        &root.path().join("phone"),
        Profile::Phone,
        tuning(),
    )
    .await;
    let mut s = phone.node.store().settings().unwrap();
    s.phone_auto_download_mb = 0;
    phone.node.store().update_settings(&s).unwrap();
    mac.node.create_group(PW).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    let p = root.path().join("doc.pdf");
    std::fs::write(&p, bytes(3, 150_000)).unwrap();
    let f = mac
        .node
        .store()
        .import_file(&p, None, None)
        .unwrap()
        .favorite_id;
    wait_until(10, "record on the phone", || phone.has(&f)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        phone.node.store().local_state(&f).unwrap(),
        LocalState::Remote
    );

    s.phone_auto_download_mb = -1;
    phone.node.store().update_settings(&s).unwrap();
    phone.node.notify_assets_changed();
    wait_until(10, "downloaded after the policy change", || {
        phone.node.store().local_state(&f).unwrap() == LocalState::Local
    })
    .await;
    mac.node.shutdown().await;
    phone.node.shutdown().await;
}
