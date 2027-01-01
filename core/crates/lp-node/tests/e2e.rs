//! End-to-end tests: in-process Nodes on loopback TCP with real Noise/SPAKE2 crypto and real
//! SQLite stores. Each test maps to PRD test cases (TCxx).

mod common;

use common::*;
use lp_model::{
    AssetPresence, AssetStore, CoreError, CoreEvent, FavoriteKind, PauseReason, SyncStore,
};
use lp_node::{DeliveryState, DeviceStatus, Profile, SyncPhase};
use lp_store::{ConflictChoice, NewClip};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// TC31 (wrong password, attempts counted), join, TC42 (first merge of two filled libraries:
// nothing lost, duplicates suggested), TC07/TC13 (a note reaches the other device in ≤ 5 s,
// both directions), delivery status.
// Case: Mac and iPhone each hold 12 favorites (incl. a near-identical note and the same file); the
// phone joins first with a wrong password, then with the right one; then each side adds a note.
// Expected: wrong password gives CoreError::WrongPassword, join_failures == 1, JoinAttemptFailed
// {attempts: 1}, phone not in group; right password: admitter "MacBook", 2 members; both reach
// 24 favorites with "asset:" and "text:" duplicate suggestions of 2; all files Local; each note
// arrives within 5 s with ItemArrived; delivery Synced (SavedHere / UpToDate); phase UpToDate.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_then_first_merge_then_live_sync() {
    let root = tmp();
    let a = Dev::start("MacBook", &root.path().join("a")).await;
    let b = Dev::start("iPhone", &root.path().join("b")).await;
    // Both libraries already hold favorites, including a shared note and the same file.
    for i in 0..10 {
        a.note(&format!("mac note {i}"));
        b.note(&format!("phone note {i}"));
    }
    a.note("Meeting at 10:00 in room 4");
    b.note("meeting at 10:00 in room 4 ");
    let file = root.path().join("report.pdf");
    std::fs::write(&file, bytes(7, 300_000)).unwrap();
    a.node.store().import_file(&file, None, None).unwrap();
    b.node
        .store()
        .import_file(&file, Some("Report (phone)"), None)
        .unwrap();
    assert_eq!(a.live_count(), 12);

    a.node.create_group(PW).await.unwrap();
    assert!(a.node.reveal_password().unwrap().is_some());
    let addr = a.addr().await;

    // Wrong password: the joiner fails, the member counts the attempt and tells the app.
    let t = Instant::now();
    let err = b.node.join(&addr, "wrong password!!").await.unwrap_err();
    assert_eq!(err, CoreError::WrongPassword);
    wait_until(5, "join failure counted", || {
        a.node.group_state().unwrap().join_failures == 1
    })
    .await;
    assert!(a
        .events
        .events()
        .contains(&CoreEvent::JoinAttemptFailed { attempts: 1 }));
    assert!(!b.node.group_state().unwrap().in_group);

    // Right password.
    let res = b.join_mine(&a, PW).await.unwrap();
    let join_time = t.elapsed();
    assert_eq!(res.admitter_name, "MacBook");
    assert_eq!(res.members.len(), 2);
    assert!(b.node.group_state().unwrap().in_group);
    assert!(
        b.node.reveal_password().unwrap().is_some(),
        "typed here, so it can be shown"
    );

    // First merge: 12 + 12 favorites, nothing overwritten, duplicates only suggested.
    let merge = wait_until(15, "first merge", || {
        a.live_count() == 24 && b.live_count() == 24
    })
    .await;
    for d in [&a, &b] {
        let dups = d.node.store().duplicate_suggestions().unwrap();
        assert!(
            dups.iter()
                .any(|g| g.key.starts_with("asset:") && g.favorite_ids.len() == 2),
            "same file"
        );
        assert!(
            dups.iter()
                .any(|g| g.key.starts_with("text:") && g.favorite_ids.len() == 2),
            "same note"
        );
    }
    // The file of the other side's favorite arrives and verifies.
    wait_until(10, "files present", || {
        a.node
            .store()
            .list(&Default::default())
            .unwrap()
            .iter()
            .all(|f| f.asset.is_none() || f.local_state == lp_store::LocalState::Local)
    })
    .await;

    // Live sync both ways within 5 s.
    let id = a.note("hello from the mac");
    let ab = wait_until(5, "A→B note", || b.has(&id)).await;
    let id2 = b.note("hello from the phone");
    let ba = wait_until(5, "B→A note", || a.has(&id2)).await;
    assert!(b
        .events
        .events()
        .iter()
        .any(|e| matches!(e, CoreEvent::ItemArrived { id: x, .. } if *x == id)));
    wait_until(5, "delivered", || {
        a.node.delivery(&id).unwrap().state == DeliveryState::Synced
    })
    .await;
    let d = a.node.delivery(&id).unwrap();
    assert_eq!(d.lines[0].status, DeviceStatus::SavedHere);
    assert_eq!(d.lines[1].status, DeviceStatus::UpToDate);
    wait_until(5, "up to date", || {
        a.node.sync_status().unwrap().phase == SyncPhase::UpToDate
    })
    .await;
    eprintln!("timings: join {join_time:?}, first merge {merge:?}, A→B {ab:?}, B→A {ba:?}");
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// TC12 (large file transfers and verifies), TC11/TC25 (shut down mid-transfer, restart,
// resume from the partial file), TransferPaused instead of a failure.
// Case: a 32 MiB file transfers over a throttled link; B shuts down after >= 4 MiB arrived, then
// restarts at full speed.
// Expected: after shutdown B holds a Partial file (0 < have < size), a TransferPaused (Disconnected
// or NetworkNotAllowed) and no TransferFinished{ok:false}; after restart the file becomes Full
// within 60 s, the first progress is >= the partial size, TransferFinished{ok:true} is sent and
// the bytes match the source.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn large_file_resumes_after_restart() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let tap = Arc::new(FrameLog::default());
    *tap.throttle_ms.lock().unwrap() = 15;
    let mut slow = tuning();
    slow.session.chunk_bytes = 256 * 1024;
    slow.frame_tap = Some(tap.clone());
    let mut b = Dev::start_with("Mac 2", &root.path().join("b"), Profile::Desktop, slow).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();

    const SIZE: usize = 32 * 1024 * 1024;
    let data = bytes(42, SIZE);
    let src = root.path().join("video.mov");
    std::fs::write(&src, &data).unwrap();
    let saved = a.node.store().import_file(&src, None, None).unwrap();
    let hash = a
        .node
        .store()
        .favorite(&saved.favorite_id)
        .unwrap()
        .summary
        .asset
        .unwrap();

    // Wait for some progress, then stop B in the middle of the transfer.
    wait_until(30, "transfer under way", || {
        b.events.events().iter().any(|e| matches!(e, CoreEvent::TransferProgress { hash: h, done, incoming: true, .. } if *h == hash && *done >= 4 * 1024 * 1024))
    })
    .await;
    b.node.shutdown().await;
    let have = match b.node.store().presence(&hash).unwrap() {
        AssetPresence::Partial { have } => have,
        other => panic!("expected a partial file, got {other:?}"),
    };
    assert!(have > 0 && have < SIZE as u64);
    assert!(
        b.events.events().iter().any(|e| matches!(e, CoreEvent::TransferPaused { hash: h, reason: PauseReason::Disconnected | PauseReason::NetworkNotAllowed } if *h == hash)),
        "reported as paused, not failed"
    );
    assert_eq!(
        b.events
            .count(|e| matches!(e, CoreEvent::TransferFinished { ok: false, .. })),
        0
    );

    // Restart at full speed: the download resumes from the partial file and verifies.
    b.events.clear();
    let t = Instant::now();
    b.restart(tuning()).await;
    wait_until(60, "transfer complete", || {
        matches!(
            b.node.store().presence(&hash),
            Ok(AssetPresence::Full { .. })
        )
    })
    .await;
    let resume_time = t.elapsed();
    let first = b
        .events
        .events()
        .into_iter()
        .find_map(|e| match e {
            CoreEvent::TransferProgress {
                hash: h,
                done,
                incoming: true,
                ..
            } if h == hash => Some(done),
            _ => None,
        })
        .unwrap();
    assert!(first >= have, "resumed at {first}, partial held {have}");
    wait_until(5, "finished event", || {
        b.events.events().contains(&CoreEvent::TransferFinished {
            hash,
            ok: true,
            incoming: true,
        })
    })
    .await;
    let path = b.node.store().file_path(&hash).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), data, "verified bytes");
    eprintln!("timings: 32 MiB resume after restart {resume_time:?} (resumed at {have} bytes)");
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// TC13, TC40: no network → nothing is sent, changes queue, status says so; network back →
// both sides catch up.
// Case: a two-device group turns network off on A; both add notes (5 on A, 3 on B); then network
// is turned back on.
// Expected: offline: no sessions, phase WaitingForNetwork, no discovery_info, no listen port,
// nothing crosses in 1.5 s, delivery Waiting / WaitingForNetwork, pending_changes == 5; online: all
// notes cross within 10 s and TXT is "_localpocket._tcp" with keys v,k,n,c,i,g in that order.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn network_gate_queues_and_catches_up() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    a.node.set_network_allowed(false);
    wait_until(5, "sessions closed", || a.online() == 0 && b.online() == 0).await;
    assert_eq!(
        a.node.sync_status().unwrap().phase,
        SyncPhase::WaitingForNetwork
    );
    assert!(
        a.node.discovery_info().is_none(),
        "nothing advertised without Wi-Fi"
    );
    assert!(a.node.listen_port().is_none(), "listener closed");
    let from_a: Vec<_> = (0..5).map(|i| a.note(&format!("offline a {i}"))).collect();
    let from_b: Vec<_> = (0..3).map(|i| b.note(&format!("offline b {i}"))).collect();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!b.has(&from_a[0]) && !a.has(&from_b[0]), "nothing crossed");
    let d = a.node.delivery(&from_a[0]).unwrap();
    assert_eq!(d.state, DeliveryState::Waiting);
    assert_eq!(d.lines[1].status, DeviceStatus::WaitingForNetwork);
    assert_eq!(a.node.sync_status().unwrap().pending_changes, 5);

    a.node.set_network_allowed(true);
    let t = wait_until(10, "catch up", || {
        from_a.iter().all(|id| b.has(id)) && from_b.iter().all(|id| a.has(id))
    })
    .await;
    let info = a.node.discovery_info().unwrap();
    assert_eq!(info.service_type, "_localpocket._tcp");
    let keys: Vec<&str> = info.txt.iter().map(|(k, _)| k.as_str()).collect();
    // `j`: in a group, takes "Ask to join" requests (1.2).
    assert_eq!(keys, ["v", "k", "n", "c", "i", "j", "g"]);
    eprintln!("timings: catch-up after the network returned {t:?}");
    for d in &devs {
        d.node.shutdown().await;
    }
}

// TC37 (delete → both in Recently Deleted; restore on the other → restored everywhere) and
// TC15 (concurrent edits → the same conflict on both; resolving clears it on both).
// Case: A deletes a synced note, B restores it; then both edit its title while apart and A
// resolves the conflict with choice B.
// Expected: both trashes hold 1 item after delete; A's trash is empty after B restores; after
// reconnecting both show the same non-empty conflict and the same title, delivery Conflict;
// after resolving, conflicts are empty on both and titles match.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_restore_and_conflicts() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let id = a.note("shopping list");
    wait_until(5, "note synced", || b.has(&id)).await;

    a.node.store().delete(&[id]).unwrap();
    wait_until(5, "deleted on B", || !b.is_live(&id)).await;
    for d in [a, b] {
        assert_eq!(
            d.node.store().trash(lp_model::wall_ms()).unwrap().len(),
            1,
            "{} trash",
            d.name
        );
    }
    b.node.store().restore(&[id]).unwrap();
    wait_until(5, "restored on A", || a.is_live(&id)).await;
    assert!(a
        .node
        .store()
        .trash(lp_model::wall_ms())
        .unwrap()
        .is_empty());

    // Concurrent edits while apart.
    a.node.set_network_allowed(false);
    b.node.set_network_allowed(false);
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    a.node
        .store()
        .update(&id, Some("Shopping (Mac)"), None, None)
        .unwrap();
    b.node
        .store()
        .update(&id, Some("Shopping (iPhone)"), None, None)
        .unwrap();
    a.node.set_network_allowed(true);
    b.node.set_network_allowed(true);
    wait_until(10, "conflict on both", || {
        !a.node.store().conflicts(&id).unwrap().is_empty()
            && !b.node.store().conflicts(&id).unwrap().is_empty()
    })
    .await;
    wait_until(5, "same conflict", || {
        a.node.store().conflicts(&id).unwrap() == b.node.store().conflicts(&id).unwrap()
    })
    .await;
    assert_eq!(a.title(&id), b.title(&id), "same live value everywhere");
    assert_eq!(a.node.delivery(&id).unwrap().state, DeliveryState::Conflict);

    a.node
        .store()
        .resolve_conflict(&id, ConflictChoice::B)
        .unwrap();
    wait_until(5, "resolved on both", || {
        a.node.store().conflicts(&id).unwrap().is_empty()
            && b.node.store().conflicts(&id).unwrap().is_empty()
    })
    .await;
    wait_until(5, "same title", || a.title(&id) == b.title(&id)).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: a synced note "Bake at 180". Someone starts editing it on A. B changes it to "Bake at 170",
// which arrives on A. Then A saves its text "Bake at 175".
// Expected: no text is lost: both devices show "Bake at 175" and a conflict with "Bake at 170".
// After the iPhone keeps its own, both show "Bake at 170" and no conflict.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_started_before_another_devices_change_arrived_keeps_both() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let id = a.note("Bake at 180");
    wait_until(5, "note synced", || b.has(&id)).await;
    let body = |d: &Dev| d.node.store().favorite(&id).unwrap().body;
    b.node
        .store()
        .update(&id, None, Some("Bake at 170"), None)
        .unwrap();
    wait_until(5, "B's text on A", || {
        body(a).as_deref() == Some("Bake at 170")
    })
    .await;
    a.node
        .store()
        .save_edit(
            &id,
            None,
            Some("Bake at 175"),
            None,
            &[],
            &["Bake at 180".into()],
        )
        .unwrap();
    wait_until(5, "A's text on B", || {
        body(b).as_deref() == Some("Bake at 175")
    })
    .await;
    for d in [a, b] {
        let c = d.node.store().conflicts(&id).unwrap();
        assert_eq!(c.len(), 1, "{}: the other text is gone", d.name);
        let text = |t: &str| lp_model::ConflictValue::Text(Some(t.into()));
        assert_eq!(c[0].a.value, text("Bake at 175"), "{}", d.name);
        assert_eq!(c[0].b.value, text("Bake at 170"), "{}", d.name);
    }
    // The iPhone keeps its own text: the conflict is gone on both.
    b.node
        .store()
        .resolve_conflict(&id, ConflictChoice::B)
        .unwrap();
    wait_until(5, "resolved on both", || {
        [a, b].iter().all(|d| {
            d.node.store().conflicts(&id).unwrap().is_empty()
                && body(d).as_deref() == Some("Bake at 170")
        })
    })
    .await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// TC36: two devices move collections into each other while apart; both show the same tree,
// without a cycle.
// Case: while apart, A moves Work under Home and B moves Home under Work.
// Expected: within 10 s both devices show the same (id, parent) tree with exactly one collection
// having a parent (no cycle).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn collection_move_cycle_is_repaired_identically() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let x = a.node.store().create_collection("Work", None).unwrap();
    let y = a.node.store().create_collection("Home", None).unwrap();
    wait_until(5, "collections synced", || {
        b.node.store().collections().unwrap().len() == 2
    })
    .await;
    a.node.set_network_allowed(false);
    b.node.set_network_allowed(false);
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    a.node.store().set_collection_parent(&x, Some(y)).unwrap();
    b.node.store().set_collection_parent(&y, Some(x)).unwrap();
    a.node.set_network_allowed(true);
    b.node.set_network_allowed(true);
    let tree = |d: &Dev| -> Vec<_> {
        d.node
            .store()
            .collections()
            .unwrap()
            .into_iter()
            .map(|c| (c.id, c.parent))
            .collect()
    };
    wait_until(10, "same tree", || {
        let (ta, tb) = (tree(a), tree(b));
        ta == tb && ta.iter().filter(|(_, p)| p.is_some()).count() == 1
    })
    .await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// TC18/TC26 (removal reaches the removed device and the others; it stops syncing and keeps
// its data), TC33 (after a password change the removed device cannot rejoin with the old
// password), plus rejoin with the new password.
// Case: A removes B from a 3-device group, then changes the password; B tries the old one, then
// joins with the new one.
// Expected: B gets RemovedFromGroup, removed = true, phase RemovedFromGroup, TXT without "g", keeps
// its data; C sees B removed; A recommends a password change; new notes reach C but not B; after
// the change C has epoch 2, A no longer recommends a change, C reveals no password; old password
// gives WrongPassword; new password rejoins (removed = false) and B catches up.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_member_then_change_password() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone", "iPad"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    let before = a.note("everyone has this");
    wait_until(5, "synced to all", || b.has(&before) && c.has(&before)).await;
    let b_id = b.node.device_id();

    let t = Instant::now();
    a.node.remove_member(&b_id).unwrap();
    wait_until(5, "B told", || {
        b.events.events().contains(&CoreEvent::RemovedFromGroup)
    })
    .await;
    let told = t.elapsed();
    assert!(b.node.group_state().unwrap().removed);
    assert_eq!(
        b.node.sync_status().unwrap().phase,
        SyncPhase::RemovedFromGroup
    );
    // Still advertised so it can be invited again, but without a group tag (nobody dials it).
    let txt = b
        .node
        .discovery_info()
        .expect("still reachable for invites")
        .txt;
    assert!(txt.iter().all(|(k, _)| k != "g"));
    assert!(b.has(&before), "the removed device keeps its data");
    wait_until(5, "C learns the removal", || {
        c.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == b_id && m.removed)
    })
    .await;
    let st = a.node.group_state().unwrap();
    assert!(st.password_change_recommended);
    assert!(st.members.iter().any(|m| m.device == b_id && m.removed));

    // B can no longer sync: new work does not reach it, even if it tries to connect.
    let after = a.note("after the removal");
    wait_until(5, "C still syncs", || c.has(&after)).await;
    b.node.add_static_peer(&a.addr().await).unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!b.has(&after), "nothing reaches a removed device");

    // Password change reaches C; B cannot rejoin with the old password.
    a.node
        .change_password("a brand new password")
        .await
        .unwrap();
    wait_until(5, "C has the new epoch", || {
        c.node.group_state().unwrap().epoch == Some(2)
    })
    .await;
    assert!(!a.node.group_state().unwrap().password_change_recommended);
    assert!(
        c.node.reveal_password().unwrap().is_none(),
        "C never typed the new password"
    );
    let err = b.node.join(&a.addr().await, PW).await.unwrap_err();
    assert_eq!(err, CoreError::WrongPassword);

    // With the new password B is a member again and catches up.
    b.join_mine(a, "a brand new password").await.unwrap();
    assert!(!b.node.group_state().unwrap().removed);
    wait_until(10, "B catches up", || b.has(&after)).await;
    eprintln!("timings: removal reached the removed device in {told:?}");
    for d in &devs {
        d.node.shutdown().await;
    }
}

// TC17: a device that is not a member is refused right after the handshake; a device of
// another group cannot even complete it.
// Case: a stranger who knows the group id completes a Noise handshake; a device of another group
// adds A as a static peer.
// Expected: the stranger gets no frame (Ok(None) or Err) within 5 s; the other group's device
// never connects (A online 0), does not get A's note, and A still has 1 member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn non_members_are_refused() {
    use lp_model::{FrameReceiver, FrameSender};
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    a.node.create_group(PW).await.unwrap();
    let secret = a.note("members only");
    let port = a.port().await;

    // A stranger who even knows the group id (so the Noise prologue matches).
    let (a_secrets, _) =
        lp_crypto::DeviceSecrets::open(a.secrets.clone(), a.node.device_id()).unwrap();
    let mgr = lp_crypto::GroupManager::new(
        Arc::new(a_secrets),
        Arc::new(lp_crypto::DeviceIdentity::generate(
            lp_model::DeviceId::random(),
        )),
    );
    let cfg = mgr.config().unwrap().unwrap();
    let stranger = lp_crypto::DeviceIdentity::generate(lp_model::DeviceId::random());
    let conn = lp_net::dial(
        format!("127.0.0.1:{port}").parse().unwrap(),
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    let (mut tx, rx, _) = conn.into_parts();
    let mut pre = b"LPv1S\0\0\0".to_vec();
    pre.extend_from_slice(&7u64.to_be_bytes());
    tx.send(pre).await.unwrap();
    let (_stx, mut srx, _) = lp_crypto::secure_initiate(
        tx,
        rx,
        &stranger,
        &lp_crypto::session_prologue(&cfg.group_id),
    )
    .await
    .unwrap();
    let got = tokio::time::timeout(Duration::from_secs(5), srx.recv())
        .await
        .expect("closed promptly");
    assert!(
        matches!(got, Ok(None) | Err(_)),
        "no frame for a non-member: {got:?}"
    );

    // A device of another group: the handshake fails, nothing syncs.
    let d = Dev::start("Other", &root.path().join("d")).await;
    d.node.create_group("another password").await.unwrap();
    d.node.add_static_peer(&a.addr().await).unwrap();
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(a.online(), 0);
    assert!(!d.has(&secret));
    assert_eq!(a.node.group_state().unwrap().members.len(), 1);
    a.node.shutdown().await;
    d.node.shutdown().await;
}

// TC27: with clipboard sharing off, history never crosses the wire, while favorites do (every
// plaintext frame both nodes send and receive, joins included).
// Case: clipboard sharing off on both; both record clips (one with a secret marker); A makes a
// favorite and stars one clip; B joins.
// Expected: the favorite and the starred clip text appear in tapped plaintext frames and sync; the
// secret history text never appears in either tap; B's history count is 1, A's is 2; A's tap
// logged more than 10 frames.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_never_crosses_the_wire() {
    let root = tmp();
    let tap_a = Arc::new(FrameLog::default());
    let tap_b = Arc::new(FrameLog::default());
    let mut ta = tuning();
    ta.frame_tap = Some(tap_a.clone());
    let mut tb = tuning();
    tb.frame_tap = Some(tap_b.clone());
    let a = Dev::start_with("Mac", &root.path().join("a"), Profile::Desktop, ta).await;
    let b = Dev::start_with("iPhone", &root.path().join("b"), Profile::Phone, tb).await;
    let secret = "HISTORY-ONLY-7f3a9c";
    // TC27 with clipboard sharing off (teammates never get clips at all; see clipboard.rs).
    for d in [&a, &b] {
        let mut st = d.node.store().settings().unwrap();
        st.clipboard_sync = false;
        d.node.store().update_settings(&st).unwrap();
    }
    a.node
        .store()
        .record_clip(NewClip::text(&format!("copied {secret} once")))
        .unwrap();
    a.node
        .store()
        .record_clip(NewClip::text("star this clip STARRED-5d1e"))
        .unwrap();
    b.node
        .store()
        .record_clip(NewClip::text(&format!("phone {secret} clip")))
        .unwrap();
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    let fav = a
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "FAVORITE-MARKER-1b2c", None)
        .unwrap();
    // Starring a clip makes a favorite; the history entry itself stays local.
    let clips = a.node.store().history().list("", 0, 10).unwrap();
    let clip = clips
        .iter()
        .find(|c| c.text.contains("STARRED-5d1e"))
        .unwrap();
    let starred = a
        .node
        .store()
        .favorite_from_history(&clip.id, None)
        .unwrap()
        .favorite_id;
    wait_until(5, "favorites synced", || b.has(&fav) && b.has(&starred)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    assert!(
        tap_a.contains(b"FAVORITE-MARKER-1b2c") && tap_b.contains(b"FAVORITE-MARKER-1b2c"),
        "the tap sees plaintext"
    );
    // A starred clip becomes a favorite (and syncs as one); the history itself never does.
    assert!(tap_a.contains(b"STARRED-5d1e"));
    assert!(
        !tap_a.contains(secret.as_bytes()) && !tap_b.contains(secret.as_bytes()),
        "history text on the wire"
    );
    assert_eq!(
        b.node.store().history().count().unwrap(),
        1,
        "B's history is only its own"
    );
    assert_eq!(a.node.store().history().count().unwrap(), 2);
    assert!(tap_a.len() > 10);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Phone lifecycle: background winds the session down and closes it; foreground reconnects.
// Case: the phone writes a note, goes to background, the Mac adds a note, the phone returns.
// Expected: the phone's note reaches the Mac before the session closes; both go offline; the Mac's
// note does not reach the phone in 800 ms; after foreground it arrives within 10 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_background_and_foreground() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start_with("iPhone", &root.path().join("b"), Profile::Phone, tuning()).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1).await;
    let id = b.note("written just before switching apps");
    b.node.set_foreground(false);
    wait_until(5, "delivered before closing", || a.has(&id)).await;
    wait_until(5, "closed in background", || {
        a.online() == 0 && b.online() == 0
    })
    .await;
    let later = a.note("arrives when the phone is opened");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!b.has(&later));
    b.node.set_foreground(true);
    wait_until(10, "synced on foreground", || b.has(&later)).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// TC16/TC38 node side: maintenance collects tombstones every current member acknowledged and
// remembers them, and a removed member does not hold collection back.
// Case: A deletes and purges a synced note; B acknowledges; both run maintenance.
// Expected: B shows the record purged; A's maintenance collects 1 tombstone and was_collected is
// true; B's maintenance also collects 1; A's favorite_record is then None.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn maintenance_collects_acknowledged_tombstones() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let id = a.note("to be purged");
    wait_until(5, "synced", || b.has(&id)).await;
    a.node.store().delete(&[id]).unwrap();
    a.node.store().purge(&[id]).unwrap();
    wait_until(5, "purged on B", || {
        b.node
            .store()
            .favorite_record(&id)
            .unwrap()
            .is_some_and(|f| f.purged)
    })
    .await;
    wait_until(5, "acked", || {
        a.node.sync_status().unwrap().pending_changes == 0
    })
    .await;
    let rep = a.node.run_maintenance().await.unwrap();
    assert_eq!(rep.tombstones_collected, 1);
    assert!(a.node.store().was_collected(&id).unwrap());
    // B relays nothing back (it never resurrects); B collects too once A acked.
    wait_until(5, "B acked", || {
        b.node.sync_status().unwrap().pending_changes == 0
    })
    .await;
    assert_eq!(
        b.node.run_maintenance().await.unwrap().tombstones_collected,
        1
    );
    assert!(a.node.store().favorite_record(&id).unwrap().is_none());
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Both devices dial each other (as with Bonjour): exactly one session per pair survives,
// deterministically, without reconnect churn, and sync works over it.
// Case: both devices of a group dial each other.
// Expected: after 2 s each has 1 session online; no further offline PeerStatus events in the next
// 2 s, at most 1 per side overall; a note syncs over the surviving session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mutual_dialing_keeps_one_session() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    a.node.add_static_peer(&b.addr().await).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!((a.online(), b.online()), (1, 1));
    let flaps = |d: &Dev| {
        d.events
            .count(|e| matches!(e, CoreEvent::PeerStatus { online: false, .. }))
    };
    let (fa, fb) = (flaps(a), flaps(b));
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!((flaps(a), flaps(b)), (fa, fb), "no reconnect churn");
    assert!(fa <= 1 && fb <= 1, "at most one swap: {fa} {fb}");
    let id = a.note("over the surviving session");
    wait_until(5, "synced", || b.has(&id)).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Bonjour path: a result is dialed only when its TXT group tag (`g`) matches ours; our own
// advertisement is skipped. Host names (not only IPs) are accepted.
// Case: B (no static peers) gets Bonjour results with a wrong tag, no tag and its own
// advertisement, then one with A's correct "g" tag; A's TXT is read under several model names.
// Expected: TXT k="mac", n="Mac", c = short code; n becomes "Mac mini"/"iMac" but stays "Mac"
// for "Wen's Mac", "iPhone 17" or None; wrong/missing tag is not dialed (A online 0); the correct
// tag connects both within 5 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bonjour_results_are_dialed_by_group_tag() {
    use lp_node::DiscoveredPeer;
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let mut b = Dev::start("iPhone", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    b.join_mine(&a, PW).await.unwrap();
    b.node.remove_static_peer(&addr).unwrap();
    b.restart(tuning()).await;
    assert!(b.node.static_peers().unwrap().is_empty());

    let info = a.node.discovery_info().unwrap();
    let txt = |k: &str| {
        info.txt
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
    };
    assert_eq!(txt("k").as_deref(), Some("mac"));
    assert_eq!(
        txt("n").as_deref(),
        Some("Mac"),
        "generic name, not the device name"
    );
    // A model name replaces the generic one; anything that looks like a personal name doesn't.
    let n_with = |model: Option<&str>| {
        a.node.set_model_name(model.map(str::to_string));
        let i = a.node.discovery_info().unwrap();
        i.txt.iter().find(|(k, _)| k == "n").map(|(_, v)| v.clone())
    };
    assert_eq!(n_with(Some("Mac mini")).as_deref(), Some("Mac mini"));
    assert_eq!(n_with(Some("iMac")).as_deref(), Some("iMac"));
    assert_eq!(n_with(Some("Wen's Mac")).as_deref(), Some("Mac"));
    assert_eq!(
        n_with(Some("iPhone 17")).as_deref(),
        Some("Mac"),
        "must match the kind"
    );
    assert_eq!(n_with(None).as_deref(), Some("Mac"));
    assert_eq!(txt("c"), Some(a.node.short_code()));
    let peer = |tag: Option<String>| DiscoveredPeer {
        host: "localhost".into(),
        port: info.port,
        short_code: txt("c"),
        group_tag: tag,
        instance_name: Some(info.instance_name.clone()),
        ..Default::default()
    };
    b.port().await; // listening (and so advertising)
    let own = b.node.discovery_info().unwrap();
    let me = DiscoveredPeer {
        host: "127.0.0.1".into(),
        port: own.port,
        short_code: None,
        group_tag: own
            .txt
            .iter()
            .find(|(k, _)| k == "g")
            .map(|(_, v)| v.clone()),
        instance_name: Some(own.instance_name.clone()),
        ..Default::default()
    };
    b.node.peers_changed(vec![
        peer(Some("0000000000000000".into())),
        peer(None),
        me.clone(),
    ]);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(a.online(), 0, "wrong or missing tag: not dialed");
    b.node.peers_changed(vec![peer(txt("g")), me]);
    wait_until(5, "connected through the Bonjour result", || {
        a.online() == 1 && b.online() == 1
    })
    .await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Reinstall on iOS: the Keychain keeps the old group configuration while the library starts empty.
// The fresh install must show "no group" and be able to join (or create a group) again.
// Case: a joined phone reinstalls with the old Keychain kept; a Mac that created a group reinstalls.
// Expected: the phone is not in a group and not removed, phase NoGroup; it rejoins (admitter
// "MacBook", in_group) and receives a new note within 10 s; the Mac can create a group again
// (in_group true).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reinstall_with_stale_keychain_can_join_again() {
    let root = tmp();
    let a = Dev::start("MacBook", &root.path().join("a")).await;
    let mut b = Dev::start_with("iPhone", &root.path().join("b"), Profile::Phone, tuning()).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    assert!(b.node.group_state().unwrap().in_group);

    b.reinstall(&root.path().join("b-reinstalled")).await;
    let g = b.node.group_state().unwrap();
    assert!(
        !g.in_group && !g.removed,
        "fresh install starts outside any group"
    );
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::NoGroup);
    let res = b
        .join_mine(&a, PW)
        .await
        .expect("joins again after reinstall");
    assert_eq!(res.admitter_name, "MacBook");
    assert!(b.node.group_state().unwrap().in_group);
    let id = a.note("after the reinstall");
    wait_until(10, "note reaches the reinstalled phone", || b.has(&id)).await;

    // The same for "This is my first device" after a reinstall.
    let mut c = Dev::start("Mac mini", &root.path().join("c")).await;
    c.node.create_group(PW).await.unwrap();
    c.reinstall(&root.path().join("c-reinstalled")).await;
    c.node
        .create_group(PW)
        .await
        .expect("creates a new group after reinstall");
    assert!(c.node.group_state().unwrap().in_group);
}

// Teams: Anna's Mac founds the group, Anna's phone joins as her device (with the code her Mac
// shows), Ben joins as a new person. Ben gets only what is in Team collections; Anna's phone
// gets everything of Anna's. A wrong code adds nobody.
// Case: Anna's Mac creates a team; Eve tries MyDevice with a made-up code; Anna's phone joins as
// her device, Ben as a new person; Anna shares "Menus" as Team, Ben adds to it; Anna turns Team off.
// Expected: Eve gets WrongDeviceCode and is not in a group; the phone gets the private and shared
// notes; Ben gets only the shared one; Ben sees is_team, his name "Ben", Anna's Mac with person
// "Anna"; the phone has Anna's person id; Ben's favorite reaches the Mac; after Team off Ben's copy
// of the shared note is withdrawn while Ben's favorite stays on the Mac.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_members_see_shared_collections_only() {
    let root = tmp();
    let mac = Dev::start("Anna's Mac", &root.path().join("mac")).await;
    let phone = Dev::start("Anna's iPhone", &root.path().join("phone")).await;
    let ben = Dev::start("Ben's Mac", &root.path().join("ben")).await;
    let eve = Dev::start("Unknown", &root.path().join("eve")).await;
    let private = mac.note("Anna's own note");
    mac.node.create_team(PW, Some("Anna")).await.unwrap();
    let addr = mac.addr().await;

    // A made-up code: refused, nobody added.
    let err = eve
        .node
        .join_as(
            &addr,
            PW,
            lp_node::JoinChoice::MyDevice {
                code: "AAAA-BBBB".into(),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(err, CoreError::WrongDeviceCode);
    assert!(!eve.node.group_state().unwrap().in_group);

    phone.join_mine(&mac, PW).await.unwrap();
    ben.node
        .join_as(
            &addr,
            PW,
            lp_node::JoinChoice::NewPerson {
                name: Some("Ben".into()),
            },
        )
        .await
        .unwrap();

    let menus = mac.node.store().create_collection("Menus", None).unwrap();
    mac.node.store().set_collection_team(&menus, true).unwrap();
    let shared = mac
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Lunch menu", Some(menus))
        .unwrap();

    wait_until(10, "phone has everything of Anna's", || {
        phone.has(&private) && phone.has(&shared)
    })
    .await;
    wait_until(10, "Ben has the shared favorite", || ben.has(&shared)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!ben.has(&private), "Anna's own note never reaches Ben");

    let g = ben.node.group_state().unwrap();
    assert!(g.is_team);
    assert_eq!(g.my_person_name.as_deref(), Some("Ben"));
    let anna_mac = g.members.iter().find(|m| m.name == "Anna's Mac").unwrap();
    assert_eq!(anna_mac.person_name.as_deref(), Some("Anna"));
    let pg = phone.node.group_state().unwrap();
    assert_eq!(pg.my_person, mac.node.group_state().unwrap().my_person);

    // Ben adds to the shared collection; Anna's devices get it.
    let from_ben = ben
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Dinner menu", Some(menus))
        .unwrap();
    wait_until(10, "Ben's favorite reaches Anna", || mac.has(&from_ben)).await;

    // Anna turns Team off: Ben's copies are withdrawn.
    mac.node.store().set_collection_team(&menus, false).unwrap();
    wait_until(10, "withdrawn from Ben", || !ben.has(&shared)).await;
    assert!(mac.has(&from_ben), "what Ben added stays with Anna");
    for d in [&mac, &phone, &ben, &eve] {
        d.node.shutdown().await;
    }
}
