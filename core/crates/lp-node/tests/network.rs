//! Two and three nodes on loopback: relaying, a peer that goes away without a goodbye (cut,
//! unreachable, silent), paused transfers, lifecycle hooks, static peers, Bonjour results and
//! the stale-member rule of maintenance.

mod common;

use common::*;
use lp_model::{
    AssetPresence, AssetStore, CoreError, CoreEvent, Hlc, PauseReason, PeerCursor, SyncStore,
};
use lp_node::{DeliveryState, DeviceStatus, DiscoveredPeer, Profile, SyncPhase};
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// ------------------------------------------------------------------ three nodes

// Case: B and C both joined through A and are connected only to A; B saves a note, then C.
// Expected: each note reaches the other two (A relays it); all three libraries hold the same
// two notes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_nodes_relay_through_the_middle() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2", "Mac 3"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    assert_eq!((a.online(), b.online(), c.online()), (2, 1, 1));
    let from_b = b.note("from B");
    wait_until(10, "B's note everywhere", || {
        a.has(&from_b) && c.has(&from_b)
    })
    .await;
    let from_c = c.note("from C");
    wait_until(10, "C's note everywhere", || {
        a.has(&from_c) && b.has(&from_c)
    })
    .await;
    for d in &devs {
        assert_eq!(d.live_count(), 2, "{}", d.name);
        assert_eq!(d.title(&from_b).as_deref(), Some("from B"));
        assert_eq!(d.title(&from_c).as_deref(), Some("from C"));
    }
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: the middle device (A) goes off the network; B saves a note; then C is given B's
// address directly.
// Expected: without A nothing reaches C; once C dials B the note arrives over the direct
// connection, and when A returns it gets the note too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn members_sync_directly_when_the_middle_is_away() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2", "Mac 3"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    a.node.set_network_allowed(false);
    wait_until(5, "A away", || b.online() == 0 && c.online() == 0).await;
    let id = b.note("while A is away");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!c.has(&id));
    c.node.add_static_peer(&b.addr().await).unwrap();
    wait_until(10, "direct sync", || c.has(&id)).await;
    assert_eq!((b.online(), c.online()), (1, 1));
    a.node.set_network_allowed(true);
    wait_until(10, "A catches up", || a.has(&id)).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: two connected devices each save 40 notes at the same time.
// Expected: both end with the same 80 live favorites and nothing pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_bursts_converge() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let mut ids = Vec::new();
    for i in 0..40 {
        ids.push(a.note(&format!("a {i}")));
        ids.push(b.note(&format!("b {i}")));
    }
    wait_until(15, "80 on both", || {
        a.live_count() == 80 && b.live_count() == 80
    })
    .await;
    assert!(ids.iter().all(|id| a.has(id) && b.has(id)));
    wait_until(10, "nothing pending", || {
        a.node.sync_status().unwrap().pending_changes == 0
            && b.node.sync_status().unwrap().pending_changes == 0
    })
    .await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// ------------------------------------------------------------------ a peer goes away

// Case: the connection between two idle devices is cut without a goodbye (through a proxy);
// the path itself still works.
// Expected: both report the peer offline (PeerStatus false), then reconnect by themselves;
// a note saved during the gap arrives afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_connection_is_noticed_and_redialed() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let proxy = Proxy::start(a.port().await).await;
    b.join_mine_via(&a, &proxy, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;
    let (ia, ib) = (a.node.device_id(), b.node.device_id());
    a.events.clear();
    b.events.clear();

    proxy.cut();
    wait_event(5, "A sees B offline", &a.events, |e| {
        (*e == CoreEvent::PeerStatus {
            peer: ib,
            online: false,
        })
        .then_some(())
    })
    .await;
    wait_event(5, "B sees A offline", &b.events, |e| {
        (*e == CoreEvent::PeerStatus {
            peer: ia,
            online: false,
        })
        .then_some(())
    })
    .await;
    let id = a.note("saved around the cut");
    wait_until(10, "reconnected", || a.online() == 1 && b.online() == 1).await;
    wait_until(10, "note arrives", || b.has(&id)).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: the peer becomes unreachable (connections are refused) while A saves three notes;
// later it is reachable again.
// Expected: while unreachable A shows phase Offline, 3 pending, the peer's line Offline and
// the badge Waiting; afterwards the notes arrive and the badge is Synced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unreachable_peer_queues_changes_until_it_returns() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let proxy = Proxy::start(a.port().await).await;
    b.join_mine_via(&a, &proxy, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;

    proxy.set_mode(ProxyMode::Refuse);
    proxy.cut();
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    let ids: Vec<_> = (0..3).map(|i| a.note(&format!("queued {i}"))).collect();
    let st = a.node.sync_status().unwrap();
    assert_eq!(
        (st.phase, st.online_peers, st.pending_changes),
        (SyncPhase::Offline, 0, 3)
    );
    let d = a.node.delivery(&ids[0]).unwrap();
    assert_eq!(d.state, DeliveryState::Waiting);
    assert_eq!(d.lines[1].status, DeviceStatus::Offline);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!b.has(&ids[0]), "nothing crosses while unreachable");
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::Offline);

    proxy.set_mode(ProxyMode::Forward);
    wait_until(15, "caught up", || ids.iter().all(|id| b.has(id))).await;
    wait_until(5, "synced badge", || {
        a.node.delivery(&ids[2]).unwrap().state == DeliveryState::Synced
    })
    .await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: the peer goes silent: the connection stays open but nothing arrives any more
// (sessions here ping after 200 ms and give up after 1 s without receiving anything).
// Expected: both sides drop the session within a few seconds and show the peer offline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_peer_times_out() {
    let root = tmp();
    let mut t = tuning();
    t.session.idle_ping = Duration::from_millis(200);
    t.session.idle_timeout = Some(Duration::from_secs(1));
    let a = Dev::start_with("Mac", &root.path().join("a"), Profile::Desktop, t.clone()).await;
    let b = Dev::start_with("Mac 2", &root.path().join("b"), Profile::Desktop, t).await;
    a.node.create_group(PW).await.unwrap();
    let proxy = Proxy::start(a.port().await).await;
    b.join_mine_via(&a, &proxy, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;
    // Pings keep an idle session alive: still connected well after the 1 s limit.
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!((a.online(), b.online()), (1, 1), "pings keep it alive");

    proxy.set_mode(ProxyMode::Blackhole);
    wait_until(10, "both gave up", || a.online() == 0 && b.online() == 0).await;
    assert_eq!(a.node.sync_status().unwrap().phase, SyncPhase::Offline);
    proxy.set_mode(ProxyMode::Forward);
    proxy.cut();
    wait_until(15, "reconnected", || a.online() == 1 && b.online() == 1).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

/// Starts A (with a 6 MiB file favorite) and B joined through a slow proxy; waits until B
/// has part of the file. Returns (a, b, proxy, hash, bytes).
async fn mid_transfer(root: &std::path::Path) -> (Dev, Dev, Proxy, lp_model::AssetHash, Vec<u8>) {
    const SIZE: usize = 6 * 1024 * 1024;
    let a = Dev::start("Mac", &root.join("a")).await;
    let b = Dev::start("Mac 2", &root.join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let proxy = Proxy::start(a.port().await).await;
    b.join_mine_via(&a, &proxy, PW).await.unwrap();
    wait_until(5, "connected", || b.online() == 1).await;
    proxy.set_delay_ms(15);
    let data = bytes(11, SIZE);
    let src = root.join("movie.mov");
    std::fs::write(&src, &data).unwrap();
    let fav = a.node.store().import_file(&src, None, None).unwrap();
    let hash = a
        .node
        .store()
        .favorite(&fav.favorite_id)
        .unwrap()
        .summary
        .asset
        .unwrap();
    wait_until(30, "part of the file on B", || {
        matches!(
            b.node.store().presence(&hash),
            Ok(AssetPresence::Partial { have }) if have >= 512 * 1024
        )
    })
    .await;
    (a, b, proxy, hash, data)
}

fn paused_reasons(d: &Dev, hash: lp_model::AssetHash) -> Vec<PauseReason> {
    d.events
        .events()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::TransferPaused { hash: h, reason } if *h == hash => Some(*reason),
            _ => None,
        })
        .collect()
}

async fn finishes_and_verifies(b: &Dev, hash: lp_model::AssetHash, data: &[u8]) {
    wait_until(60, "transfer complete", || {
        matches!(
            b.node.store().presence(&hash),
            Ok(AssetPresence::Full { .. })
        )
    })
    .await;
    assert_eq!(
        std::fs::read(b.node.store().file_path(&hash).unwrap()).unwrap(),
        data
    );
    assert_eq!(
        b.events
            .count(|e| matches!(e, CoreEvent::TransferFinished { ok: false, .. })),
        0,
        "never reported as failed"
    );
    wait_until(5, "finished event", || {
        b.events.events().contains(&CoreEvent::TransferFinished {
            hash,
            ok: true,
            incoming: true,
        })
    })
    .await;
}

// Case: the connection is cut while B is downloading a file from A.
// Expected: B reports TransferPaused{Disconnected} once for that file (no failure), keeps the
// partial file, reconnects, resumes and ends with the complete, verified file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_mid_transfer_pauses_then_resumes() {
    let root = tmp();
    let (a, b, proxy, hash, data) = mid_transfer(root.path()).await;
    proxy.cut();
    wait_until(5, "paused event", || !paused_reasons(&b, hash).is_empty()).await;
    assert_eq!(paused_reasons(&b, hash), vec![PauseReason::Disconnected]);
    assert_eq!(b.node.sync_status().unwrap().transfers_in_flight, 0);
    proxy.set_delay_ms(0);
    finishes_and_verifies(&b, hash, &data).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: the downloading device loses its allowed network (Wi-Fi off) in the middle of a file.
// Expected: TransferPaused{NetworkNotAllowed} for that file, the partial file is kept, and
// after the network returns the download completes and verifies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn network_loss_mid_transfer_pauses_with_the_network_reason() {
    let root = tmp();
    let (a, b, proxy, hash, data) = mid_transfer(root.path()).await;
    b.node.set_network_allowed(false);
    wait_until(5, "paused event", || !paused_reasons(&b, hash).is_empty()).await;
    assert_eq!(
        paused_reasons(&b, hash),
        vec![PauseReason::NetworkNotAllowed]
    );
    assert!(matches!(
        b.node.store().presence(&hash),
        Ok(AssetPresence::Partial { have }) if have > 0
    ));
    proxy.set_delay_ms(0);
    b.node.set_network_allowed(true);
    finishes_and_verifies(&b, hash, &data).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: the user pauses sync on the downloading device in the middle of a file, then resumes.
// Expected: TransferPaused{NetworkNotAllowed} (the reason used for "sync is off here"), and
// after resuming the download completes and verifies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_sync_mid_transfer_pauses_then_resumes() {
    let root = tmp();
    let (a, b, proxy, hash, data) = mid_transfer(root.path()).await;
    b.node.set_sync_paused(true).unwrap();
    wait_until(5, "paused event", || !paused_reasons(&b, hash).is_empty()).await;
    assert_eq!(
        paused_reasons(&b, hash),
        vec![PauseReason::NetworkNotAllowed]
    );
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::Paused);
    proxy.set_delay_ms(0);
    b.node.set_sync_paused(false).unwrap();
    finishes_and_verifies(&b, hash, &data).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// ------------------------------------------------------------------ hooks

// Case: the dial back-off is one minute; B's only address for A refuses connections, then
// works again, and the user taps "Sync now".
// Expected: without "Sync now" B would wait out the back-off (still offline 700 ms later);
// after `sync_now` it reconnects within seconds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sync_now_redials_at_once() {
    let root = tmp();
    let mut slow = tuning();
    slow.dial_backoff =
        lp_net::Backoff::new(Duration::from_secs(60), Duration::from_secs(60)).with_jitter(0.0);
    slow.reconnect_backoff =
        lp_net::Backoff::new(Duration::from_secs(60), Duration::from_secs(60)).with_jitter(0.0);
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start_with("Mac 2", &root.path().join("b"), Profile::Desktop, slow).await;
    a.node.create_group(PW).await.unwrap();
    let proxy = Proxy::start(a.port().await).await;
    b.join_mine_via(&a, &proxy, PW).await.unwrap();
    wait_until(5, "connected", || b.online() == 1).await;
    proxy.set_mode(ProxyMode::Refuse);
    proxy.cut();
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    // Let B run into the refusing address at least once, then make it reachable again.
    b.node.sync_now();
    tokio::time::sleep(Duration::from_millis(300)).await;
    proxy.set_mode(ProxyMode::Forward);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(b.online(), 0, "waiting out the one-minute back-off");
    b.node.sync_now();
    wait_until(10, "reconnected after Sync now", || b.online() == 1).await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: a second handle on the same data directory (as another `lp` process would have)
// saves a note while the node runs, then the node is told with `notify_local_change`.
// Expected: the node's sessions do not notice the foreign write by themselves (nothing on
// the peer after 700 ms); after the notification the note arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notify_local_change_sends_what_another_process_wrote() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    // Settled first: both connected and their first exchange done. A session that is still
    // starting reads the store as it opens, so a write landing then is legitimately sent at
    // once, and the case is about a session that is already running.
    wait_until(10, "connected", || a.online() >= 1 && b.online() >= 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let other = lp_store::Store::open(&a.dir, lp_store::StoreOptions::desktop("Mac")).unwrap();
    let id = other
        .create_text(
            lp_model::FavoriteKind::Text,
            None,
            "from another process",
            None,
        )
        .unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(!b.has(&id));
    a.node.notify_local_change();
    wait_until(10, "arrives after the notification", || b.has(&id)).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: `notify_membership_changed` on a node.
// Expected: the app gets one MembersChanged event.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notify_membership_changed_tells_the_app() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.node.notify_membership_changed();
    assert_eq!(a.events.events(), vec![CoreEvent::MembersChanged]);
    a.node.shutdown().await;
}

// Case: a desktop goes to the "background" (window closed) and stays there longer than the
// background grace period (500 ms here).
// Expected: nothing changes on a desktop: still listening, advertised and connected, and a
// note saved on the peer still arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_desktop_keeps_syncing_in_the_background() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    b.node.set_foreground(false);
    tokio::time::sleep(Duration::from_millis(900)).await;
    assert_eq!((a.online(), b.online()), (1, 1));
    assert!(b.node.listen_port().is_some());
    assert!(b.node.discovery_info().is_some());
    let id = a.note("arrives although B is in the background");
    wait_until(5, "synced", || b.has(&id)).await;
    b.node.set_foreground(true);
    assert_eq!(b.online(), 1);
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: a phone goes to the background.
// Expected: at once: nothing is advertised any more. During the grace period the phase is
// not yet "waiting"; after it (500 ms here): sessions closed, listener closed, phase
// WaitingForNetwork. Back in the foreground: listening and connected again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_in_the_background_stops_advertising_then_closes() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start_with("iPhone", &root.path().join("b"), Profile::Phone, tuning()).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;
    b.node.set_foreground(false);
    assert_eq!(b.node.discovery_info(), None);
    assert_ne!(
        b.node.sync_status().unwrap().phase,
        SyncPhase::WaitingForNetwork,
        "inside the grace period"
    );
    wait_until(5, "closed after the grace period", || {
        b.node.sync_status().unwrap().phase == SyncPhase::WaitingForNetwork
    })
    .await;
    wait_until(5, "sessions and listener closed", || {
        a.online() == 0 && b.online() == 0 && b.node.listen_port().is_none()
    })
    .await;
    b.node.set_foreground(true);
    wait_until(10, "back", || {
        a.online() == 1 && b.online() == 1 && b.node.listen_port().is_some()
    })
    .await;
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::UpToDate);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: a phone goes to the background and returns to the foreground before the grace
// period (500 ms) is over.
// Expected: the old background timer must not close anything later: one second afterwards
// the phone is listening, connected and not "waiting for the network".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn returning_within_the_grace_period_cancels_the_close() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start_with("iPhone", &root.path().join("b"), Profile::Phone, tuning()).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;
    b.node.set_foreground(false);
    b.node.set_foreground(true);
    wait_until(10, "connected again", || a.online() == 1 && b.online() == 1).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(b.node.listen_port().is_some());
    assert_eq!((a.online(), b.online()), (1, 1));
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::UpToDate);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// ------------------------------------------------------------------ static peers

// Case: static peers are added (one twice, one with spaces around it), listed, removed
// (one that was never added too), and the node restarts.
// Expected: the list keeps insertion order without duplicates, in normalized `host:port`
// form; removing an unknown address is not an error; the list survives the restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn static_peers_are_a_persisted_set() {
    let root = tmp();
    let mut a = Dev::start("Mac", root.path()).await;
    a.node.add_static_peer("127.0.0.1:40001").unwrap();
    a.node.add_static_peer("  studio.local:40002 ").unwrap();
    a.node.add_static_peer("127.0.0.1:40001").unwrap();
    a.node.add_static_peer("[::1]:40003").unwrap();
    assert_eq!(
        a.node.static_peers().unwrap(),
        vec!["127.0.0.1:40001", "studio.local:40002", "[::1]:40003"]
    );
    a.node.remove_static_peer("studio.local:40002").unwrap();
    a.node.remove_static_peer("10.9.9.9:1").unwrap();
    assert_eq!(
        a.node.static_peers().unwrap(),
        vec!["127.0.0.1:40001", "[::1]:40003"]
    );
    a.restart(tuning()).await;
    assert_eq!(
        a.node.static_peers().unwrap(),
        vec!["127.0.0.1:40001", "[::1]:40003"]
    );
    a.node.remove_static_peer("127.0.0.1:40001").unwrap();
    a.node.remove_static_peer("[::1]:40003").unwrap();
    assert_eq!(a.node.static_peers().unwrap(), Vec::<String>::new());
    a.node.shutdown().await;
}

// Case: a group member is given its own listening address as a static peer.
// Expected: it never counts itself as a peer (0 online, no PeerStatus event), and a real
// member can still connect and sync.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dialing_itself_is_ignored() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    a.node.create_group(PW).await.unwrap();
    a.node.add_static_peer(&a.addr().await).unwrap();
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(a.online(), 0);
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::PeerStatus { .. })),
        0
    );
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    b.join_mine(&a, PW).await.unwrap();
    let id = a.note("still works");
    wait_until(10, "synced", || b.has(&id)).await;
    assert_eq!(a.online(), 1);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: the static address a member dials is removed while its session runs.
// Expected: the running session is not cut (still connected, notes still arrive); after the
// session ends (peer's network off and on) it is not dialed again from this side.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removing_a_static_peer_keeps_the_running_session() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let addr = a.addr().await;
    b.node.remove_static_peer(&addr).unwrap();
    assert_eq!(b.node.static_peers().unwrap(), Vec::<String>::new());
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!((a.online(), b.online()), (1, 1));
    let id = a.note("over the surviving session");
    wait_until(5, "synced", || b.has(&id)).await;

    a.node.set_network_allowed(false);
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    a.node.set_network_allowed(true);
    a.port().await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!((a.online(), b.online()), (0, 0), "nobody dials any more");
    for d in &devs {
        d.node.shutdown().await;
    }
}

// ------------------------------------------------------------------ Bonjour results

fn txt(info: &lp_node::DiscoveryInfo, key: &str) -> Option<String> {
    info.txt
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

// Case: Bonjour results handed to a device that is in no group (they carry another group's
// valid tag).
// Expected: nothing is dialed: the advertised device sees no connection.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bonjour_results_are_ignored_without_a_group() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let loner = Dev::start("Loner", &root.path().join("l")).await;
    a.node.create_group(PW).await.unwrap();
    let info = a.node.discovery_info().unwrap();
    loner.node.peers_changed(vec![DiscoveredPeer {
        host: "127.0.0.1".into(),
        port: info.port,
        short_code: txt(&info, "c"),
        group_tag: txt(&info, "g"),
        instance_name: Some(info.instance_name.clone()),
        ..Default::default()
    }]);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!((a.online(), loner.online()), (0, 0));
    assert!(!loner.node.group_state().unwrap().in_group);
    a.node.shutdown().await;
    loner.node.shutdown().await;
}

// Case: the peer is found by Bonjour only (no static address); results that cannot be used
// come first: an empty host, a host with a space, port 0. Then the right one, with a
// trailing dot on the host name and no instance name. Then Bonjour loses the peer (empty
// result list) while the session runs, and the session later ends.
// Expected: unusable results are skipped without an error; the right one connects; losing
// the Bonjour result does not cut the running session; once that session ends nobody
// redials.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bonjour_only_peers_connect_and_are_dropped_when_lost() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let mut b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    b.join_mine(&a, PW).await.unwrap();
    b.node.remove_static_peer(&addr).unwrap();
    b.restart(tuning()).await;
    wait_until(5, "no connection without an address", || a.online() == 0).await;

    let info = a.node.discovery_info().unwrap();
    let peer = |host: &str, port: u16, instance: Option<String>| DiscoveredPeer {
        host: host.into(),
        port,
        short_code: None,
        group_tag: txt(&info, "g"),
        instance_name: instance,
        ..Default::default()
    };
    b.node.peers_changed(vec![
        peer("", info.port, Some("x1".into())),
        peer("bad host", info.port, Some("x2".into())),
        peer("localhost", 0, Some("x3".into())),
    ]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(a.online(), 0, "unusable results are not dialed");

    b.node
        .peers_changed(vec![peer("localhost.", info.port, None)]);
    wait_until(10, "connected through Bonjour", || {
        a.online() == 1 && b.online() == 1
    })
    .await;
    // The same result again changes nothing (no reconnect).
    a.events.clear();
    b.node
        .peers_changed(vec![peer("localhost.", info.port, None)]);
    b.node.peers_changed(vec![]);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((a.online(), b.online()), (1, 1), "the session survives");
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::PeerStatus { .. })),
        0
    );
    let id = a.note("over the Bonjour session");
    wait_until(5, "synced", || b.has(&id)).await;

    a.node.set_network_allowed(false);
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    a.node.set_network_allowed(true);
    a.port().await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        (a.online(), b.online()),
        (0, 0),
        "a lost peer is not redialed"
    );
    assert_eq!(b.node.static_peers().unwrap(), Vec::<String>::new());
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// ------------------------------------------------------------------ maintenance

// Case: a member's cursor says it was last seen 100 days ago (the stale limit is 90 days);
// maintenance runs twice.
// Expected: the first run marks that member stale (report: 1) and sets its cursor to "needs
// a full reconciliation"; the second run reports 0. A member seen now is never marked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn maintenance_marks_members_unseen_for_90_days_as_stale() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2", "Mac 3"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    let id = a.note("seen by both");
    wait_until(10, "synced", || b.has(&id) && c.has(&id)).await;
    wait_until(10, "acked", || {
        a.node.sync_status().unwrap().pending_changes == 0
    })
    .await;
    // Take B away so its cursor is not refreshed, then age it.
    b.node.set_network_allowed(false);
    wait_until(5, "B away", || a.online() == 1).await;
    let ib = b.node.device_id();
    let store = a.node.store();
    let old = store.peer_cursor(&ib).unwrap();
    let hundred_days_ago = lp_model::wall_ms() - 100 * 24 * 3600 * 1000;
    store
        .set_peer_cursor(
            &ib,
            &PeerCursor {
                last_seen: Hlc::new(hundred_days_ago, 0),
                needs_full_reconcile: false,
                ..old
            },
        )
        .unwrap();

    let rep = a.node.run_maintenance().await.unwrap();
    assert_eq!(rep.members_marked_stale, 1);
    assert!(store.peer_cursor(&ib).unwrap().needs_full_reconcile);
    assert!(
        !store
            .peer_cursor(&c.node.device_id())
            .unwrap()
            .needs_full_reconcile
    );
    let rep = a.node.run_maintenance().await.unwrap();
    assert_eq!(rep.members_marked_stale, 0);

    // The stale member still syncs when it returns (by full reconciliation).
    let later = a.note("for the stale member");
    b.node.set_network_allowed(true);
    wait_until(15, "stale member catches up", || b.has(&later)).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: maintenance on a device that was removed from its group, and on one without a group.
// Expected: it succeeds and marks nobody stale (there are no members to consider).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn maintenance_outside_a_group_considers_no_members() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    a.node.remove_member(&b.node.device_id()).unwrap();
    wait_until(5, "B told", || b.node.group_state().unwrap().removed).await;
    let rep = b.node.run_maintenance().await.unwrap();
    assert_eq!(rep.members_marked_stale, 0);
    assert_eq!(rep.tombstones_collected, 0);
    assert_eq!(rep.bytes_evicted, 0);
    let loner = Dev::start("Loner", &root.path().join("l")).await;
    assert_eq!(
        loner.node.run_maintenance().await,
        Ok(lp_node::NodeMaintenanceReport::default())
    );
    assert_eq!(
        loner
            .node
            .run_maintenance()
            .await
            .map(|r| r.members_marked_stale),
        Ok::<usize, CoreError>(0)
    );
    for d in devs.iter().chain([&loner]) {
        d.node.shutdown().await;
    }
}

// ------------------------------------------------------------------ peer leaving mid-sync

/// A founds a group holding `n` notes with long bodies; B joins through a slow proxy (every
/// 16 KiB read waits 40 ms) and the test waits until the first records have arrived.
async fn mid_first_merge(root: &std::path::Path, n: usize) -> (Dev, Dev, Proxy) {
    let a = Dev::start("Mac", &root.join("a")).await;
    let b = Dev::start("Mac 2", &root.join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let filler = "x".repeat(2000);
    for i in 0..n {
        a.note(&format!("note {i} {filler}"));
    }
    let proxy = Proxy::start(a.port().await).await;
    proxy.set_delay_ms(40);
    b.join_mine_via(&a, &proxy, PW).await.unwrap();
    wait_until(20, "the first records arrived", || b.live_count() > 0).await;
    (a, b, proxy)
}

// Case: the connection is cut without a goodbye while B is in the middle of receiving A's
// 300 notes (first merge, slow link); then the link is fast again.
// Expected: at the cut B holds some but not all notes (0 < n < 300); afterwards B reconnects
// by itself and both hold exactly 300 notes (no duplicates, none lost), and A's badges are
// Synced.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_in_the_middle_of_the_first_merge_converges_after_the_reconnect() {
    let root = tmp();
    let (a, b, proxy) = mid_first_merge(root.path(), 300).await;
    proxy.cut();
    let at_cut = b.live_count();
    assert!(at_cut > 0 && at_cut < 300, "cut mid-merge: B had {at_cut}");
    proxy.set_delay_ms(0);
    wait_until(20, "all 300 on B", || b.live_count() == 300).await;
    assert_eq!(a.live_count(), 300);
    let ids: Vec<_> = a
        .node
        .store()
        .list(&lp_store::ListQuery {
            limit: 1000,
            ..Default::default()
        })
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(ids.len(), 300);
    wait_until(10, "all delivered", || {
        a.node
            .delivery_states(&ids)
            .unwrap()
            .iter()
            .all(|s| *s == DeliveryState::Synced)
    })
    .await;
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: B is shut down (a clean stop) while it is in the middle of receiving A's 300 notes,
// then started again on the same data.
// Expected: what B had already stored is kept across the restart (at least the count seen
// at shutdown); after the restart B catches up to exactly 300 notes and A still has 300.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_peer_stopped_in_the_middle_of_the_first_merge_catches_up_after_a_restart() {
    let root = tmp();
    let (a, mut b, proxy) = mid_first_merge(root.path(), 300).await;
    b.node.shutdown().await;
    let at_stop = b.live_count();
    assert!(
        at_stop > 0 && at_stop < 300,
        "stopped mid-merge: B had {at_stop}"
    );
    proxy.set_delay_ms(0);
    b.restart(tuning()).await;
    assert!(
        b.live_count() >= at_stop,
        "nothing stored before the stop is lost"
    );
    wait_until(20, "all 300 on B", || b.live_count() == 300).await;
    assert_eq!(a.live_count(), 300);
    a.node.shutdown().await;
    b.node.shutdown().await;
}
