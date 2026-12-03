//! A device entered by hand ("Not connecting? Enter the device's address") that is in another
//! group, end to end (real TCP on loopback, real Noise, real SQLite).
//!
//! The field case (2026-12-03): an iPhone and a Mac on an office Wi-Fi that blocks Bonjour.
//! Each was in its own "My devices" group. The iPhone reached the Mac by address, every sync
//! handshake failed ("different group or bad key"), and the app said nothing: it only showed
//! "Connecting to …" and kept dialing. Now the core reports `PeerInOtherGroup` once per
//! address, and both devices' logs name their groups by fingerprint.

mod common;

use common::*;
use lp_model::CoreEvent;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn other_group_events(d: &Dev) -> Vec<String> {
    d.events
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::PeerInOtherGroup { address } => Some(address),
            _ => None,
        })
        .collect()
}

/// The `my_devices=` part of a device's summary.
fn my_devices(d: &Dev) -> String {
    let s = d.node.net_summary();
    let start = s.find("my_devices=").expect("my_devices=") + "my_devices=".len();
    let end = s.find(" shared=").expect(" shared=");
    s[start..end].to_string()
}

async fn alone_in_own_group(name: &str, root: &std::path::Path) -> Dev {
    let d = Dev::start(name, &root.join(name)).await;
    d.node.create_group(PW).await.unwrap();
    d.port().await;
    d
}

// Case: the field case. iPhone and Mac each founded their own group; the iPhone enters the
// Mac's address by hand.
// Expected: the iPhone gets exactly one PeerInOtherGroup naming that address, even though it
// keeps redialing (several handshakes fail over 2 s); the Mac gets none (it only answered);
// nothing syncs either way.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn address_of_a_device_in_another_group_is_reported_once() {
    let root = tmp();
    let phone = alone_in_own_group("iPhone", root.path()).await;
    let mac = alone_in_own_group("Mac", root.path()).await;
    let on_phone = phone.note("from the phone");
    let on_mac = mac.note("from the mac");
    let addr = mac.addr().await;

    phone.node.add_static_peer(&addr).unwrap();
    wait_until(10, "the phone reports the other group", || {
        !other_group_events(&phone).is_empty()
    })
    .await;
    tokio::time::sleep(Duration::from_millis(2000)).await;

    assert_eq!(
        other_group_events(&phone),
        vec![addr.clone()],
        "once, with the address"
    );
    assert!(
        other_group_events(&mac).is_empty(),
        "the answering side is not told"
    );
    assert!(!phone.has(&on_mac) && !mac.has(&on_phone), "nothing syncs");
    assert_eq!(phone.online(), 0);
    assert_eq!(mac.online(), 0);
}

// Case: the user enters the same address again (tries once more), then a second, different
// address of a device in another group.
// Expected: each entry reports again — 2 events for the first address, then 1 for the second
// (3 in all, in that order). "Sync now" alone does not repeat the report.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn entering_the_address_again_reports_again() {
    let root = tmp();
    let phone = alone_in_own_group("iPhone", root.path()).await;
    let mac = alone_in_own_group("Mac", root.path()).await;
    let pc = alone_in_own_group("PC", root.path()).await;
    let a = mac.addr().await;
    let b = pc.addr().await;

    phone.node.add_static_peer(&a).unwrap();
    wait_until(10, "first report", || other_group_events(&phone).len() == 1).await;
    phone.node.sync_now();
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(
        other_group_events(&phone).len(),
        1,
        "Sync now does not repeat it"
    );

    phone.node.add_static_peer(&a).unwrap();
    wait_until(10, "second report", || {
        other_group_events(&phone).len() == 2
    })
    .await;
    phone.node.add_static_peer(&b).unwrap();
    wait_until(10, "third report", || other_group_events(&phone).len() == 3).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert_eq!(other_group_events(&phone), vec![a.clone(), a, b]);
}

// Case: the address of one of my own devices (same group), entered by hand.
// Expected: it syncs both ways and no PeerInOtherGroup is reported on either side.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn address_of_my_own_device_is_not_reported() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let (mac, phone) = (&devs[0], &devs[1]);
    phone.node.add_static_peer(&mac.addr().await).unwrap();
    let n = phone.note("hello");
    wait_until(10, "synced", || mac.has(&n)).await;
    tokio::time::sleep(Duration::from_millis(1000)).await;
    assert!(other_group_events(phone).is_empty());
    assert!(other_group_events(mac).is_empty());
}

// Case: the address belongs to a device that is in no group at all (it drops the sync
// connection without answering the handshake).
// Expected: no PeerInOtherGroup — that device is not in another group; the dialer just retries.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn device_without_a_group_is_not_called_another_group() {
    let root = tmp();
    let phone = alone_in_own_group("iPhone", root.path()).await;
    let mac = Dev::start("Mac", &root.path().join("Mac")).await;
    phone.node.add_static_peer(&mac.addr().await).unwrap();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert!(other_group_events(&phone).is_empty());
}

// Case: a device in another group seen over Bonjour (not entered by hand).
// Expected: it is not dialed for sync (its group tag does not match), so nothing is reported;
// it shows in the nearby list as a device in another group instead.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bonjour_peer_in_another_group_is_not_reported() {
    let root = tmp();
    let phone = alone_in_own_group("iPhone", root.path()).await;
    let mac = alone_in_own_group("Mac", root.path()).await;
    browse_all(&[&phone, &mac]);
    tokio::time::sleep(Duration::from_millis(2000)).await;
    assert!(other_group_events(&phone).is_empty());
    assert!(other_group_events(&mac).is_empty());
    let inst = mac.node.discovery_info().unwrap().instance_name;
    let seen = phone.node.nearby_devices();
    let m = seen
        .iter()
        .find(|d| d.id == inst)
        .expect("the Mac is nearby");
    assert!(m.in_other_group);
}

// Case: the reported device later joins my group (Add my device with the code), then leaves
// and founds a group of its own again — all while the address stays entered.
// Expected: 1 report before; it then syncs (here the Mac's own connection to the phone wins, so
// the phone's dialer to that address only completes its handshake and yields); after the Mac is
// in another group again, a second report for the same address.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn report_comes_back_after_the_device_synced_once() {
    let root = tmp();
    let phone = alone_in_own_group("iPhone", root.path()).await;
    let mac = alone_in_own_group("Mac", root.path()).await;
    let addr = mac.addr().await;
    phone.node.add_static_peer(&addr).unwrap();
    wait_until(10, "first report", || other_group_events(&phone).len() == 1).await;

    mac.node.leave_group().await.unwrap();
    mac.join_mine(&phone, PW).await.unwrap();
    let n = phone.note("now mine");
    wait_until(10, "the Mac syncs", || mac.has(&n)).await;
    // Long enough for the phone's dialer to that address to come round again (backoff at most
    // 1 s in tests) and complete a handshake while the Mac is a member.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(other_group_events(&phone).len(), 1);

    mac.node.leave_group().await.unwrap();
    mac.node.create_group(PW).await.unwrap();
    wait_until(15, "second report", || {
        other_group_events(&phone).len() == 2
    })
    .await;
    assert_eq!(other_group_events(&phone), vec![addr.clone(), addr]);
}

// Case: the log summary of devices in one group, in another group, and in none.
// Expected: the two devices of one group show the same fingerprint "(2 devices)"; a device
// founding its own group shows another fingerprint "(1 device)"; a device in no group shows
// "none"; the summary never contains the group id's hex.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn summary_names_groups_by_fingerprint() {
    let root = tmp();
    let devs = group(&["Mac", "iPhone"], root.path()).await;
    let other = alone_in_own_group("PC", root.path()).await;
    let none = Dev::start("Pad", &root.path().join("Pad")).await;

    let (m, p, o) = (
        my_devices(&devs[0]),
        my_devices(&devs[1]),
        my_devices(&other),
    );
    assert_eq!(m, p);
    assert!(m.ends_with(" (2 devices)"), "{m}");
    assert!(o.ends_with(" (1 device)"), "{o}");
    assert_ne!(m[..8], o[..8]);
    assert_eq!(my_devices(&none), "none");
    let s = devs[0].node.net_summary();
    assert!(s.starts_with("address="), "{s}");
    assert!(s.ends_with(" shared=none"), "{s}");
}
