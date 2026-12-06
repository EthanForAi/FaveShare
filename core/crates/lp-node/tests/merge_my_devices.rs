//! "Add my device" links any number of devices: a device that becomes another device's own
//! device brings its other devices along (`merge.rs`, protocol.md §3.7). Real TCP on
//! loopback, real Noise, real SQLite.

mod common;

use common::*;
use lp_model::InviteOutcome;
use lp_node::{JoinChoice, Tuning};
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn fast() -> Tuning {
    let mut t = tuning();
    t.invite_answer_timeout = Duration::from_secs(3);
    t.rotation_check_interval = Duration::from_millis(300);
    t
}

async fn dev(name: &str, root: &std::path::Path) -> Dev {
    let d = Dev::start_with(name, &root.join(name), lp_node::Profile::Desktop, fast()).await;
    d.port().await;
    d
}

/// Tell every device about every other one, as Bonjour would.
fn browse(devs: &[&Dev]) {
    browse_all(devs);
}

/// Turns `d`'s network back on and waits until it listens again (only then can it be browsed).
async fn back_online(d: &Dev) {
    d.node.set_network_allowed(true);
    d.node
        .wait_listening(Duration::from_secs(10))
        .await
        .expect("listening again");
}

/// Like `wait_until`, but keeps browsing `devs` every 250 ms the way Bonjour keeps reporting
/// what it sees, so one browse that came too early can't strand a device.
async fn browse_until(secs: u64, what: &str, devs: &[&Dev], mut cond: impl FnMut() -> bool) {
    let mut last = std::time::Instant::now() - Duration::from_secs(1);
    wait_until(secs, what, || {
        if last.elapsed() >= Duration::from_millis(250) {
            browse_all(devs);
            last = std::time::Instant::now();
        }
        cond()
    })
    .await;
}

/// My devices fingerprint and size from the activity-log summary ("b86989c2 (3 devices)").
fn my_devices(d: &Dev) -> String {
    let s = d.node.net_summary();
    let start = s.find("my_devices=").expect("summary") + "my_devices=".len();
    let end = s[start..]
        .find(')')
        .map(|i| start + i + 1)
        .unwrap_or(s.len());
    s[start..end].to_string()
}

/// Current members (not removed) of `d`'s My devices.
fn current(d: &Dev) -> usize {
    d.node
        .group_state()
        .unwrap()
        .members
        .iter()
        .filter(|m| !m.removed)
        .count()
}

/// Whether `d` still keeps a previous group to tell its devices about.
fn keeps_previous_group(d: &Dev) -> bool {
    use lp_crypto::SecretStore;
    let name = format!("lp.group.moved.{}", d.node.device_id().to_hex());
    d.secrets.get(&name).unwrap().is_some()
}

/// `inviter` invites `invitee` as one of its own devices; the invitee accepts.
async fn add_my_device(inviter: &Dev, invitee: &Dev) -> InviteOutcome {
    let inst = invitee.node.discovery_info().unwrap().instance_name;
    let out = inviter
        .node
        .invite_as(&inst, true)
        .await
        .expect("invitation sent");
    wait_until(10, "invitation shown", || {
        invitee.node.pending_invite().is_some()
    })
    .await;
    let p = invitee.node.pending_invite().unwrap();
    assert!(p.mine);
    invitee
        .node
        .answer_invite(p.id, true, None)
        .await
        .expect("accepted");
    invite_answer(inviter, out.id).await.0
}

/// Two linked devices (`a` founder, `b` joined with an "Add my device" code), connected.
async fn pair(a: &Dev, b: &Dev) {
    a.node.create_group(PW).await.unwrap();
    b.join_mine(a, PW).await.unwrap();
    wait_until(20, "pair connected", || a.online() == 1 && b.online() == 1).await;
}

// Case (the 2026-12-06 report): Mac and iPhone are linked. A new Android with no group invites
// the Mac as one of its own devices ("Add my device" on the Android); the Mac accepts. The
// iPhone is not on the network at that moment; it shows up afterwards.
// Expected: the Mac joins the Android's group with the iPhone listed too (3 current members on
// the Mac and the Android at once); when the iPhone appears, the Mac tells it, the iPhone
// follows (same fingerprint, 3 devices), all three connect, an Only me note from the iPhone
// reaches the Android and one from the Android reaches the iPhone; the Mac then forgets the
// previous group (nobody left to tell). Before the fix the iPhone was left behind: the Mac
// signed itself out and the iPhone's handshakes with it failed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_device_adding_my_mac_brings_my_iphone_too() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let iphone = dev("iPhone", root.path()).await;
    let android = dev("Android", root.path()).await;
    pair(&mac, &iphone).await;
    let before = iphone.note("on the iPhone before the Android came");

    // Only the Mac and the Android see each other.
    browse(&[&mac, &android]);
    assert_eq!(add_my_device(&android, &mac).await, InviteOutcome::Joined);
    assert_eq!(
        current(&mac),
        3,
        "the iPhone came along in the Mac's new group"
    );
    wait_until(20, "the Android lists the iPhone", || {
        current(&android) == 3
    })
    .await;
    assert!(
        keeps_previous_group(&mac),
        "the iPhone still has to be told"
    );
    assert_ne!(my_devices(&iphone), my_devices(&mac), "not told yet");

    browse(&[&mac, &iphone, &android]);
    wait_until(20, "the iPhone follows", || {
        my_devices(&iphone) == my_devices(&mac)
    })
    .await;
    assert!(
        my_devices(&iphone).ends_with("(3 devices)"),
        "{}",
        my_devices(&iphone)
    );
    browse(&[&mac, &iphone, &android]);
    wait_until(20, "all three connected", || {
        mac.online() == 2 && iphone.online() == 2 && android.online() == 2
    })
    .await;
    wait_until(20, "old note reaches the Android", || android.has(&before)).await;
    let from_android = android.note("Only me, from the Android");
    wait_until(20, "and the iPhone", || iphone.has(&from_android)).await;
    wait_until(10, "the Mac forgot the previous group", || {
        !keeps_previous_group(&mac)
    })
    .await;
    assert!(
        !keeps_previous_group(&iphone),
        "the iPhone had nobody else to tell"
    );
}

// Case: two linked pairs, A1+A2 and B1+B2. A1 invites B1 as its own device; B1 accepts.
// Expected: all four end up in A's group (4 current members everywhere, one fingerprint) and
// connected to each other; notes from A2 and B2 reach each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_linked_pairs_become_four_linked_devices() {
    let root = tmp();
    let a1 = dev("A1", root.path()).await;
    let a2 = dev("A2", root.path()).await;
    let b1 = dev("B1", root.path()).await;
    let b2 = dev("B2", root.path()).await;
    pair(&a1, &a2).await;
    pair(&b1, &b2).await;
    browse(&[&a1, &a2, &b1, &b2]);
    assert_eq!(add_my_device(&a1, &b1).await, InviteOutcome::Joined);
    let all = [&a1, &a2, &b1, &b2];
    browse(&all);
    wait_until(30, "one group of four", || {
        all.iter()
            .all(|d| my_devices(d) == my_devices(&a1) && current(d) == 4)
    })
    .await;
    browse(&all);
    wait_until(30, "everyone connected", || {
        all.iter().all(|d| d.online() == 3)
    })
    .await;
    let n1 = a2.note("from A2");
    let n2 = b2.note("from B2");
    wait_until(20, "A2 → B2", || b2.has(&n1)).await;
    wait_until(20, "B2 → A2", || a2.has(&n2)).await;
}

// Case: B1, B2 and B3 are linked. B2 is away. A (no group) invites B1 as its own device; B1
// accepts; B1 tells B3 (both nearby). Then B1 goes away and B2 comes back, seeing only B3.
// Expected: B3 follows B1 and keeps the previous group itself (B2 still to tell); B2 then
// follows through B3 alone; at the end all four share one group of 4 and B3 forgot the
// previous group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_followed_tells_the_ones_still_away() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b1 = dev("B1", root.path()).await;
    let b2 = dev("B2", root.path()).await;
    let b3 = dev("B3", root.path()).await;
    b1.node.create_group(PW).await.unwrap();
    b2.join_mine(&b1, PW).await.unwrap();
    b3.join_mine(&b1, PW).await.unwrap();
    // B2 must know B3 before it goes away: it only follows devices its own log lists.
    wait_until(20, "B group connected", || {
        b1.online() == 2 && current(&b2) == 3 && current(&b3) == 3
    })
    .await;
    b2.node.set_network_allowed(false);
    // Going offline closes B2's sessions in the background: wait, or B1 may still tell B2.
    wait_until(10, "B2 gone", || b1.online() == 1 && b3.online() == 1).await;

    browse(&[&a, &b1, &b3]);
    assert_eq!(add_my_device(&a, &b1).await, InviteOutcome::Joined);
    browse(&[&a, &b1, &b3]);
    wait_until(20, "B3 follows B1", || my_devices(&b3) == my_devices(&a)).await;
    // B3 lists the new group first and saves whom it still has to tell right after.
    wait_until(10, "B3 keeps the previous group: B2 is still to be told", || {
        keeps_previous_group(&b3)
    })
    .await;

    b1.node.set_network_allowed(false);
    // B2 sees only B3; B3 sees B2 and A. Keep reporting that like Bonjour would.
    back_online(&b2).await;
    let mut last = std::time::Instant::now() - Duration::from_secs(1);
    wait_until(20, "B2 follows through B3", || {
        if last.elapsed() >= Duration::from_millis(250) {
            b2.node.peers_changed(vec![b3.as_peer()]);
            b3.node.peers_changed(vec![b2.as_peer(), a.as_peer()]);
            last = std::time::Instant::now();
        }
        my_devices(&b2) == my_devices(&a)
    })
    .await;
    assert!(
        my_devices(&b2).ends_with("(4 devices)"),
        "{}",
        my_devices(&b2)
    );
    wait_until(10, "B3 has nobody left to tell", || {
        !keeps_previous_group(&b3)
    })
    .await;
}

// Case: D and E are linked. D joins A's group with A's "Add my device" code (password join,
// JoinChoice::MyDevice) — before the fix this was refused ("this device is already in a
// group").
// Expected: the join succeeds; E is listed in A's group right away and follows when seen;
// A, D and E share one group of 3.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_add_my_device_code_brings_my_other_devices_too() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let d = dev("D", root.path()).await;
    let e = dev("E", root.path()).await;
    pair(&d, &e).await;
    a.node.create_group(PW).await.unwrap();
    let code = a.node.new_device_code().unwrap();
    d.node
        .join_as(&a.addr().await, PW, JoinChoice::MyDevice { code })
        .await
        .expect("a linked device may join as someone's own device now");
    assert_eq!(current(&d), 3);
    browse(&[&a, &d, &e]);
    wait_until(20, "E follows", || my_devices(&e) == my_devices(&a)).await;
    assert!(
        my_devices(&a).ends_with("(3 devices)"),
        "{}",
        my_devices(&a)
    );
}

// Case: the Mac moved (iPhone still to tell), then the Mac restarts before the iPhone shows up.
// Expected: the previous group survives the restart (secret store) and the iPhone follows after
// it; nothing is lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn telling_my_devices_survives_a_restart() {
    let root = tmp();
    let mut mac = dev("Mac", root.path()).await;
    let iphone = dev("iPhone", root.path()).await;
    let android = dev("Android", root.path()).await;
    pair(&mac, &iphone).await;
    iphone.node.set_network_allowed(false);
    wait_until(10, "iPhone gone", || mac.online() == 0).await;
    browse(&[&mac, &android]);
    assert_eq!(add_my_device(&android, &mac).await, InviteOutcome::Joined);
    mac.restart(fast()).await;
    assert!(keeps_previous_group(&mac));
    back_online(&iphone).await;
    browse_until(
        20,
        "the iPhone follows after the restart",
        &[&mac, &iphone, &android],
        || my_devices(&iphone) == my_devices(&android),
    )
    .await;
}

// Case: the Mac moved and listed the iPhone in the new group; before the iPhone is told, the
// Android removes the iPhone from the new group.
// Expected: the iPhone is not moved (it stays in the old group, its fingerprint differs from
// the Mac's) and the Mac stops trying (previous group forgotten, nobody left to tell).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_removed_before_it_followed_stays_out() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let iphone = dev("iPhone", root.path()).await;
    let android = dev("Android", root.path()).await;
    pair(&mac, &iphone).await;
    iphone.node.set_network_allowed(false);
    wait_until(10, "iPhone gone", || mac.online() == 0).await;
    browse(&[&mac, &android]);
    assert_eq!(add_my_device(&android, &mac).await, InviteOutcome::Joined);
    wait_until(20, "Android lists the iPhone", || current(&android) == 3).await;
    android
        .node
        .remove_member(&iphone.node.device_id())
        .unwrap();
    wait_until(20, "the Mac learns the removal", || current(&mac) == 2).await;
    back_online(&iphone).await;
    browse_until(
        10,
        "the Mac stops telling",
        &[&mac, &iphone, &android],
        || !keeps_previous_group(&mac),
    )
    .await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_ne!(
        my_devices(&iphone),
        my_devices(&mac),
        "the removed iPhone did not move"
    );
}

// Case: B and BPhone are linked, B's person is in a shared group with a teammate (Mate). A new
// device A invites B as its own device; B accepts; BPhone follows.
// Expected (shared groups: one at a time): B and BPhone leave the old shared group (in_shared
// false on both), Mate stays in it without them, and all three of A, B, BPhone share My
// devices. My devices with A are not a shared group (is_team false).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_devices_that_follow_leave_their_old_shared_group() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    let bphone = dev("BPhone", root.path()).await;
    let mate = dev("Mate", root.path()).await;
    b.node.create_team(PW, Some("Bob")).await.unwrap();
    bphone.join_mine(&b, PW).await.unwrap();
    mate.node
        .join_as(
            &b.addr().await,
            PW,
            JoinChoice::NewPerson {
                name: Some("Mate".into()),
            },
        )
        .await
        .unwrap();
    browse(&[&b, &bphone, &mate]);
    wait_until(20, "BPhone in the shared group too", || {
        bphone.node.group_state().unwrap().in_shared
    })
    .await;

    browse(&[&a, &b, &bphone, &mate]);
    assert_eq!(add_my_device(&a, &b).await, InviteOutcome::Joined);
    browse(&[&a, &b, &bphone, &mate]);
    wait_until(20, "BPhone follows", || {
        my_devices(&bphone) == my_devices(&a)
    })
    .await;
    wait_until(20, "B and BPhone left the old shared group", || {
        !b.node.group_state().unwrap().in_shared && !bphone.node.group_state().unwrap().in_shared
    })
    .await;
    assert!(!b.node.group_state().unwrap().is_team);
    let mate_sees = |d: &Dev| {
        mate.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == d.node.device_id() && !m.removed)
    };
    for _ in 0..100 {
        if !mate_sees(&b) && !mate_sees(&bphone) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    assert!(
        !mate_sees(&b) && !mate_sees(&bphone),
        "Mate still lists B: {} BPhone: {}",
        mate_sees(&b),
        mate_sees(&bphone)
    );
}

// Case: a device with no other devices of its own (alone in its group) accepts "Add my device".
// Expected: unchanged behaviour — it joins, keeps no previous group to tell.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lone_device_keeps_nothing_to_tell() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    b.node.create_group(PW).await.unwrap();
    browse(&[&a, &b]);
    assert_eq!(add_my_device(&a, &b).await, InviteOutcome::Joined);
    assert_eq!(current(&b), 2);
    assert!(!keeps_previous_group(&b));
}
