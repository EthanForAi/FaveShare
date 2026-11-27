//! Start, shut down and restart; what survives a restart; starting with secrets that do not
//! match the library; periodic maintenance.

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, PROTOCOL_VERSION};
use lp_node::{
    DeviceStatus, GroupState, MemorySecretStore, Node, NodeMaintenanceReport, Profile, SecretStore,
    SyncPhase, SyncStatus,
};
use lp_store::NewClip;
use std::sync::Arc;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// Case: a node started on a data directory that does not exist yet (three levels deep).
// Expected: the directory is created; the node is outside any group with every status field
// at its "nothing yet" value; it listens and advertises `v k n c i` (no group tag; `i=1`
// since 0f0ee15: it accepts nearby invites).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fresh_node_is_outside_any_group() {
    let root = tmp();
    let dir = root.path().join("x").join("y").join("z");
    let a = Dev::start("Studio Mac", &dir).await;
    assert!(dir.is_dir());
    let g = a.node.group_state().unwrap();
    assert_eq!(
        g,
        GroupState {
            in_group: false,
            in_shared: false,
            removed: false,
            this_device: a.node.device_id(),
            this_name: "Studio Mac".into(),
            epoch: None,
            shared_epoch: None,
            members: vec![],
            password_change_recommended: false,
            password_known: false,
            join_failures: 0,
            short_code: a.node.short_code(),
            // Without a group this device is its own person (1.1: person id = the founder of
            // My devices, and a device alone is My devices of one); 1.0 reported the all-zero
            // id of `People::single()`.
            my_person: a.node.device_id(),
            my_person_name: None,
            is_team: false,
            auto_password: false,
        }
    );
    assert_eq!(
        a.node.sync_status().unwrap(),
        SyncStatus {
            phase: SyncPhase::NoGroup,
            online_peers: 0,
            total_peers: 0,
            pending_changes: 0,
            transfers_in_flight: 0,
        }
    );
    assert_eq!(a.node.reveal_password().unwrap(), None);
    assert_eq!(a.node.static_peers().unwrap(), Vec::<String>::new());
    let port = a.port().await;
    assert_eq!(a.node.listen_port(), Some(port));
    let info = a.node.discovery_info().unwrap();
    assert_eq!(info.port, port);
    assert_eq!(
        info.txt.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        ["v", "k", "n", "c", "i"]
    );
    assert_eq!(info.txt[4].1, "1");
    assert_eq!(info.txt[0].1, PROTOCOL_VERSION.to_string());
    assert_eq!(
        a.events.events(),
        vec![],
        "no event before anything happened"
    );
    a.node.shutdown().await;
}

// Case: a node started with `network_allowed: false`, then the network is allowed.
// Expected: at first no listener, no port within 300 ms and nothing to advertise; after
// allowing the network it listens and advertises that port.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn starting_without_the_network_listens_only_once_allowed() {
    let root = tmp();
    let mut cfg = node_config(
        "iPhone",
        root.path(),
        Profile::Phone,
        tuning(),
        Arc::new(MemorySecretStore::new()),
        Arc::new(Recorder::default()),
    );
    cfg.network_allowed = false;
    let node = Node::start(cfg).await.unwrap();
    assert_eq!(node.wait_listening(Duration::from_millis(300)).await, None);
    assert_eq!(node.listen_port(), None);
    assert_eq!(node.discovery_info(), None);
    node.set_network_allowed(true);
    let port = node.wait_listening(Duration::from_secs(5)).await;
    assert!(port.is_some());
    assert_eq!(node.discovery_info().unwrap().port, port.unwrap());
    node.shutdown().await;
}

// Case: shutdown, then shutdown again, then the platform hooks are called on the dead node.
// Expected: the listener is closed and stays closed (allowing the network or "Sync now" does
// not reopen it): listen_port and wait_listening (300 ms) are None, nothing is advertised, the second shutdown returns, and the store can still
// be read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_is_final_and_idempotent() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.node.create_group(PW).await.unwrap();
    let id = a.note("kept on disk");
    a.port().await;
    a.node.shutdown().await;
    assert_eq!(
        a.node.wait_listening(Duration::from_millis(300)).await,
        None,
        "wait_listening does not report the last port after shutdown"
    );
    assert_eq!(a.node.listen_port(), None);
    assert_eq!(a.node.discovery_info(), None);
    a.node.shutdown().await;
    a.node.set_network_allowed(false);
    a.node.set_network_allowed(true);
    a.node.set_foreground(true);
    a.node.sync_now();
    a.node.peers_changed(vec![]);
    assert_eq!(
        a.node.wait_listening(Duration::from_millis(300)).await,
        None
    );
    assert_eq!(a.node.discovery_info(), None);
    assert_eq!(a.title(&id).as_deref(), Some("kept on disk"));
    assert!(a.node.group_state().unwrap().in_group);
}

// Case: a static peer is added after shutdown.
// Expected: the address is remembered (it is dialed after the next start) but nothing is
// dialed now: the peer sees no connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_static_peer_added_after_shutdown_is_only_remembered() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let b_addr = b.addr().await;
    a.node.shutdown().await;
    wait_until(5, "B sees A leave", || b.online() == 0).await;
    a.node.add_static_peer(&b_addr).unwrap();
    assert_eq!(a.node.static_peers().unwrap(), vec![b_addr]);
    b.node.shutdown().await;
}

// Case: a group member with favorites, a static peer and a typed password is shut down and
// started again on the same directory and secrets.
// Expected: same device id, Bonjour instance name and short code; still in the group at the
// same epoch with the same members; favorites, static peers and the password are still there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_keeps_identity_group_and_data() {
    let root = tmp();
    let mut devs = group(&["Mac", "Mac 2"], root.path()).await;
    let a_addr = devs[0].addr().await;
    let b = &mut devs[1];
    let id = b.note("written before the restart");
    let before = b.node.group_state().unwrap();
    let (device, code) = (b.node.device_id(), b.node.short_code());
    let instance = b.node.discovery_info().unwrap().instance_name;

    b.restart(tuning()).await;
    b.port().await;
    assert_eq!(b.node.device_id(), device);
    assert_eq!(b.node.short_code(), code);
    assert_eq!(b.node.discovery_info().unwrap().instance_name, instance);
    let after = b.node.group_state().unwrap();
    assert!(after.in_group);
    assert_eq!(after.epoch, Some(1));
    assert_eq!(after.this_name, "Mac 2");
    assert_eq!(
        after.members.iter().map(|m| m.device).collect::<Vec<_>>(),
        before.members.iter().map(|m| m.device).collect::<Vec<_>>()
    );
    assert_eq!(b.title(&id).as_deref(), Some("written before the restart"));
    assert_eq!(b.node.static_peers().unwrap(), vec![a_addr]);
    assert_eq!(b.node.reveal_password().unwrap().as_deref(), Some(PW));
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: B is shut down; A writes three notes; B starts again (same data, no Bonjour).
// Expected: B reconnects to the address it joined through and receives the three notes; A
// sees B offline in between (status Offline, 3 pending) and up to date afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restarted_member_reconnects_and_catches_up() {
    let root = tmp();
    let mut devs = group(&["Mac", "Mac 2"], root.path()).await;
    let b_id = devs[1].node.device_id();
    devs[1].node.shutdown().await;
    wait_until(5, "A sees B offline", || devs[0].online() == 0).await;
    assert!(devs[0].events.events().contains(&CoreEvent::PeerStatus {
        peer: b_id,
        online: false
    }));
    let ids: Vec<_> = (0..3)
        .map(|i| devs[0].note(&format!("while away {i}")))
        .collect();
    let st = devs[0].node.sync_status().unwrap();
    assert_eq!(
        st,
        SyncStatus {
            phase: SyncPhase::Offline,
            online_peers: 0,
            total_peers: 1,
            pending_changes: 3,
            transfers_in_flight: 0,
        }
    );
    let g = devs[0].node.group_state().unwrap();
    assert_eq!(g.members[1].device, b_id);
    assert_eq!(g.members[1].status, DeviceStatus::Offline);
    assert_eq!(g.members[1].pending_changes, 3);
    assert!(!g.members[1].online);

    devs[1].restart(tuning()).await;
    wait_until(10, "B catches up", || ids.iter().all(|id| devs[1].has(id))).await;
    wait_until(5, "A up to date", || {
        devs[0].node.sync_status().unwrap().phase == SyncPhase::UpToDate
    })
    .await;
    let g = devs[0].node.group_state().unwrap();
    assert_eq!(g.members[1].status, DeviceStatus::UpToDate);
    assert_eq!(g.members[1].pending_changes, 0);
    assert!(g.members[1].online);
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: sync is paused on a group member, the node restarts, then sync is resumed.
// Expected: paused → listener closed, nothing advertised, phase Paused, peers offline; the
// pause survives the restart; resuming reopens the listener and reconnects.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pause_survives_a_restart_and_resume_reconnects() {
    let root = tmp();
    let mut devs = group(&["Mac", "Mac 2"], root.path()).await;
    devs[1].node.set_sync_paused(true).unwrap();
    wait_until(5, "sessions closed", || {
        devs[0].online() == 0 && devs[1].online() == 0
    })
    .await;
    assert!(devs[1].node.store().settings().unwrap().sync_paused);
    assert_eq!(devs[1].node.listen_port(), None);
    assert_eq!(devs[1].node.discovery_info(), None);
    assert_eq!(devs[1].node.sync_status().unwrap().phase, SyncPhase::Paused);

    devs[1].restart(tuning()).await;
    assert_eq!(
        devs[1]
            .node
            .wait_listening(Duration::from_millis(300))
            .await,
        None,
        "still paused after the restart"
    );
    assert_eq!(devs[1].node.sync_status().unwrap().phase, SyncPhase::Paused);
    let id = devs[0].note("written while B is paused");
    let g = devs[1].node.group_state().unwrap();
    assert_eq!(
        g.members[1].status,
        DeviceStatus::UpToDate,
        "nothing of B's is pending"
    );

    devs[1].node.set_sync_paused(false).unwrap();
    assert!(!devs[1].node.store().settings().unwrap().sync_paused);
    wait_until(10, "reconnected and caught up", || devs[1].has(&id)).await;
    assert!(devs[1].node.listen_port().is_some());
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: a device that was removed from its group restarts; then a sync preamble and a join
// preamble are sent to it.
// Expected: it still reports removed (phase RemovedFromGroup) and keeps its favorites. Since
// 0f0ee15 a removed device keeps listening and advertising so it can be invited again: it has
// a port and advertises `v k n c i` without a group tag `g`; it does not dial its old group
// (the remover sees 0 peers) and closes sync and join connections without an answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removal_survives_a_restart() {
    let root = tmp();
    let mut devs = group(&["Mac", "Mac 2"], root.path()).await;
    let id = devs[0].note("shared before the removal");
    wait_until(5, "synced", || devs[1].has(&id)).await;
    let b_id = devs[1].node.device_id();
    devs[0].node.remove_member(&b_id).unwrap();
    wait_until(5, "B told", || devs[1].node.group_state().unwrap().removed).await;
    devs[1].restart(tuning()).await;
    let g = devs[1].node.group_state().unwrap();
    assert!(g.removed);
    assert!(g.in_group, "the old group is still on record");
    assert!(!g.password_change_recommended);
    assert_eq!(
        devs[1].node.sync_status().unwrap(),
        SyncStatus {
            phase: SyncPhase::RemovedFromGroup,
            online_peers: 0,
            total_peers: 0,
            pending_changes: 0,
            transfers_in_flight: 0,
        }
    );
    let port = devs[1]
        .node
        .wait_listening(Duration::from_secs(5))
        .await
        .expect("a removed device listens for invites");
    let info = devs[1].node.discovery_info().expect("advertised");
    assert_eq!(info.port, port);
    assert_eq!(
        info.txt.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(),
        ["v", "k", "n", "c", "i"],
        "no group tag"
    );
    for (label, pre) in [("sync", sync_preamble(7)), ("join", join_preamble())] {
        use lp_model::{FrameReceiver, FrameSender};
        let (mut tx, mut rx) = raw_dial(port).await;
        tx.send(pre).await.unwrap();
        let got = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap_or_else(|_| panic!("{label}: not closed within 5 s"));
        assert!(
            matches!(got, Ok(None) | Err(CoreError::Closed)),
            "{label}: expected closed without an answer, got {got:?}"
        );
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        devs[0].online(),
        0,
        "the removed device does not dial its old group"
    );
    assert!(devs[1].has(&id));
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: the library survives but the secrets are gone (Keychain wiped, or the data restored
// from a backup onto a device without the old Keychain): the membership log is still in the
// database, the group configuration and the keys are not.
// Expected: the device reports "no group" (not removed), keeps its favorites and its device
// id, and can found a new group; that group has exactly this device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_secrets_with_a_surviving_library_start_outside_the_group() {
    let root = tmp();
    let mut devs = group(&["Mac", "Mac 2"], root.path()).await;
    let b = &mut devs[1];
    let id = b.note("still here");
    let device = b.node.device_id();
    b.secrets = Arc::new(MemorySecretStore::new());
    b.restart(tuning()).await;
    assert_eq!(b.node.device_id(), device);
    let g = b.node.group_state().unwrap();
    assert!(!g.in_group);
    assert!(!g.removed);
    assert_eq!(g.epoch, None);
    assert!(!g.password_known);
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::NoGroup);
    assert!(b.has(&id));
    assert!(
        b.node
            .discovery_info()
            .unwrap()
            .txt
            .iter()
            .all(|(k, _)| k != "g"),
        "no group tag without the group configuration"
    );

    b.node.create_group("a whole new group").await.unwrap();
    let g = b.node.group_state().unwrap();
    assert!(g.in_group);
    assert_eq!(g.epoch, Some(1));
    assert_eq!(g.members.len(), 1);
    assert_eq!(g.members[0].device, device);
    assert!(b.has(&id));
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: as above (library kept, secrets lost), and the device tries to join its old group
// again with the right password.
// Expected: (characterization of the current rule) the old member refuses, because the log
// still lists this device id with other keys ("device id already in use"); the joiner sees
// `Protocol("join refused")` and stays outside, and the admitter counts 0 join failures. Once a
// member removes the stale entry, joining as the same person succeeds (admitter "Mac", in the
// group, not removed) and a new note from the Mac syncs to it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_secrets_can_rejoin_only_after_the_stale_entry_is_removed() {
    let root = tmp();
    let mut devs = group(&["Mac", "Mac 2"], root.path()).await;
    let device = devs[1].node.device_id();
    devs[1].secrets = Arc::new(MemorySecretStore::new());
    devs[1].restart(tuning()).await;
    let addr = devs[0].addr().await;
    let err = devs[1].node.join(&addr, PW).await.unwrap_err();
    assert_eq!(err, CoreError::Protocol("join refused".into()));
    assert!(!devs[1].node.group_state().unwrap().in_group);
    assert_eq!(
        devs[0].node.group_state().unwrap().join_failures,
        0,
        "the password was right: not a failed attempt"
    );

    devs[0].node.remove_member(&device).unwrap();
    // As the same person again (with the code A shows), so A's own notes reach it.
    let res = devs[1].join_mine(&devs[0], PW).await.unwrap();
    assert_eq!(res.admitter_name, "Mac");
    let g = devs[1].node.group_state().unwrap();
    assert!(g.in_group && !g.removed);
    let id = devs[0].note("after rejoining");
    wait_until(10, "syncs again", || devs[1].has(&id)).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: the secret store holds bytes that are not an identity under `lp.identity`.
// Expected: `Node::start` fails with `Corrupt("stored identity")` instead of silently
// replacing the keys.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_corrupt_stored_identity_fails_the_start() {
    let root = tmp();
    let secrets = Arc::new(MemorySecretStore::new());
    secrets.set("lp.identity", b"not cbor at all").unwrap();
    let cfg = node_config(
        "Mac",
        root.path(),
        Profile::Desktop,
        tuning(),
        secrets,
        Arc::new(Recorder::default()),
    );
    let err = Node::start(cfg).await.err().expect("start fails");
    assert_eq!(err, CoreError::Corrupt("stored identity".into()));
}

// Case: the data directory path is an existing regular file.
// Expected: `Node::start` fails with an I/O error (nothing is created or overwritten).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_data_dir_that_is_a_file_fails_the_start() {
    let root = tmp();
    let file = root.path().join("not-a-dir");
    std::fs::write(&file, b"keep me").unwrap();
    let cfg = node_config(
        "Mac",
        &file,
        Profile::Desktop,
        tuning(),
        Arc::new(MemorySecretStore::new()),
        Arc::new(Recorder::default()),
    );
    let err = Node::start(cfg).await.err().expect("start fails");
    assert!(matches!(err, CoreError::Io(_)), "{err:?}");
    assert_eq!(std::fs::read(&file).unwrap(), b"keep me");
}

// Case: maintenance on demand on a fresh node with nothing to clean.
// Expected: an all-zero report.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn maintenance_with_nothing_to_do_reports_zeros() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.note("a live favorite is not touched");
    assert_eq!(
        a.node.run_maintenance().await.unwrap(),
        NodeMaintenanceReport::default()
    );
    assert_eq!(a.live_count(), 1);
    a.node.shutdown().await;
}

// Case: periodic maintenance is configured (first run after 50 ms, then every 100 ms); the
// history holds one clip copied 40 days ago and one copied now (retention is 30 days).
// Expected: without any call from the test the old clip is removed and the new one stays.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn periodic_maintenance_runs_by_itself() {
    let root = tmp();
    let mut t = tuning();
    t.maintenance_first_delay = Duration::from_millis(50);
    t.maintenance_interval = Some(Duration::from_millis(100));
    let a = Dev::start_with("Mac", root.path(), Profile::Desktop, t).await;
    let old = NewClip {
        copied_at_ms: Some(lp_model::wall_ms() - 40 * 24 * 3600 * 1000),
        ..NewClip::text("copied long ago")
    };
    a.node.store().record_clip(old).unwrap();
    a.node
        .store()
        .record_clip(NewClip::text("copied just now"))
        .unwrap();
    wait_until(10, "old clip cleaned up", || {
        a.node.store().history().count().unwrap() == 1
    })
    .await;
    let left = a.node.store().history().list("", 0, 10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].text, "copied just now");
    a.node.shutdown().await;
}

// Case: periodic maintenance is off (`maintenance_interval: None`, the test default) with
// the same 40-day-old clip.
// Expected: the clip is still there after 500 ms; an explicit run removes it and reports one
// clip removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_an_interval_maintenance_runs_only_on_demand() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    let old = NewClip {
        copied_at_ms: Some(lp_model::wall_ms() - 40 * 24 * 3600 * 1000),
        ..NewClip::text("copied long ago")
    };
    a.node.store().record_clip(old).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(a.node.store().history().count().unwrap(), 1);
    let rep = a.node.run_maintenance().await.unwrap();
    assert_eq!(rep.store.history.clips_removed, 1);
    assert_eq!(a.node.store().history().count().unwrap(), 0);
    a.node.shutdown().await;
}

// Case: `Node::blocking` runs a store call that succeeds and one that fails.
// Expected: the value, and the store's error unchanged (NotFound for an unknown favorite).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocking_returns_values_and_errors() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    let id = a.note("via the blocking pool");
    let title = a
        .node
        .blocking(move |s| Ok(s.favorite(&id)?.summary.title))
        .await
        .unwrap();
    assert_eq!(title, "via the blocking pool");
    let missing = lp_model::RecordId::new();
    let err = a
        .node
        .blocking(move |s| s.favorite(&missing).map(|_| ()))
        .await
        .unwrap_err();
    assert_eq!(err, CoreError::NotFound(format!("favorite {missing}")));
    a.node.shutdown().await;
}
