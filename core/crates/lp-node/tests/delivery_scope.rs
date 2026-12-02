//! Delivery status counts only the devices that get a favorite (journey finding F4,
//! docs/test-journeys-results.md): an Only me favorite never lists a teammate's device under
//! "Where it lives", its badge is not "Synced" because a teammate is up to date, and a teammate
//! is never "waiting" for my Only me changes. Real TCP, Noise and SQLite.

mod common;

use common::*;
use lp_model::FavoriteKind;
use lp_node::{DeliveryState, DeviceStatus};

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn line_devices(d: &Dev, id: &lp_model::RecordId) -> Vec<lp_model::DeviceId> {
    d.node
        .delivery(id)
        .unwrap()
        .lines
        .into_iter()
        .map(|l| l.device)
        .collect()
}

fn pending_for(d: &Dev, peer: &Dev) -> u64 {
    d.node
        .group_state()
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.device == peer.node.device_id())
        .map(|m| m.pending_changes)
        .unwrap()
}

// Case: Wen (a group of his own) invites Anna's phone to a shared group from nearby (Anna has no
// devices of her own, as in the journey). Wen saves an Only me note and a note in a Team
// collection; both sync. Then Anna goes offline and Wen saves another Only me note, then another
// Team note.
// Expected: the Only me note's delivery lists only Wen's own device (no Anna line) and is
// OnlyHere; the Team note lists Anna and becomes Synced; delivery_states gives [OnlyHere, Synced];
// Anna never has the Only me note. With Anna offline: after the Only me note Anna's
// pending_changes is 0 and sync_status pending is 0; after the Team note Anna's pending_changes
// is 1 and sync_status pending is 1; the new Only me note is still OnlyHere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_me_favorites_never_count_a_teammates_device() {
    let root = tmp();
    let wen = Dev::start("QA iPhone", &root.path().join("wen")).await;
    let anna = Dev::start("QA Anna iPhone", &root.path().join("anna")).await;
    wen.node.create_team(PW, Some("Wen")).await.unwrap();
    browse_all(&[&wen, &anna]);
    assert_eq!(
        invite_and_accept(&wen, &anna, Some("Anna")).await,
        lp_model::InviteOutcome::Joined
    );
    browse_all(&[&wen, &anna]);
    wait_until(15, "connected", || wen.online() == 1 && anna.online() == 1).await;

    let private = wen.note("Swim class Tue 17:30");
    let recipes = wen
        .node
        .store()
        .create_collection("Family recipes", None)
        .unwrap();
    wen.node
        .store()
        .set_collection_team(&recipes, true)
        .unwrap();
    let shared = wen
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Apple cake", Some(recipes))
        .unwrap();
    wait_until(15, "the team note reaches Anna", || anna.has(&shared)).await;
    wait_until(15, "Anna is up to date with the team note", || {
        wen.node.delivery(&shared).unwrap().state == DeliveryState::Synced
    })
    .await;

    assert!(
        !anna.has(&private),
        "an Only me note never reaches a teammate"
    );
    assert_eq!(line_devices(&wen, &private), vec![wen.node.device_id()]);
    assert_eq!(
        wen.node.delivery(&private).unwrap().state,
        DeliveryState::OnlyHere
    );
    let team_lines = wen.node.delivery(&shared).unwrap().lines;
    assert_eq!(team_lines.len(), 2);
    assert!(team_lines
        .iter()
        .any(|l| l.device == anna.node.device_id() && l.status == DeviceStatus::UpToDate));
    assert_eq!(
        wen.node.delivery_states(&[private, shared]).unwrap(),
        vec![DeliveryState::OnlyHere, DeliveryState::Synced]
    );

    // Anna goes away; Wen keeps saving.
    anna.node.shutdown().await;
    wait_until(15, "Anna is offline", || wen.online() == 0).await;
    let private2 = wen.note("Dentist Fri 9:00");
    assert_eq!(
        pending_for(&wen, &anna),
        0,
        "Only me changes never wait for a teammate"
    );
    assert_eq!(wen.node.sync_status().unwrap().pending_changes, 0);
    assert_eq!(
        wen.node.delivery(&private2).unwrap().state,
        DeliveryState::OnlyHere
    );
    let shared2 = wen
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Tomato soup", Some(recipes))
        .unwrap();
    assert_eq!(pending_for(&wen, &anna), 1, "the Team note waits for Anna");
    assert_eq!(wen.node.sync_status().unwrap().pending_changes, 1);
    assert_eq!(
        wen.node.delivery(&shared2).unwrap().state,
        DeliveryState::Waiting
    );
    wen.node.shutdown().await;
}

// Case: Wen has his own second phone (My devices) and Anna as a teammate; Wen saves an Only me
// note; all three are connected.
// Expected: the Only me note lists Wen's two devices (this one and his phone) and not Anna's, and
// becomes Synced once his phone has it; Anna never has it; his phone's pending_changes ends at 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_me_favorites_list_my_own_devices() {
    let root = tmp();
    let wen = Dev::start("QA iPhone", &root.path().join("wen")).await;
    let phone = Dev::start("Wen's second iPhone", &root.path().join("phone")).await;
    let anna = Dev::start("QA Anna iPhone", &root.path().join("anna")).await;
    wen.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&wen, PW).await.unwrap();
    browse_all(&[&wen, &phone, &anna]);
    assert_eq!(
        invite_and_accept(&wen, &anna, Some("Anna")).await,
        lp_model::InviteOutcome::Joined
    );
    browse_all(&[&wen, &phone, &anna]);
    wait_until(20, "all connected", || wen.online() == 2).await;

    let private = wen.note("Swim class Tue 17:30");
    wait_until(15, "my phone has it", || phone.has(&private)).await;
    let mut devices = line_devices(&wen, &private);
    devices.sort();
    let mut mine = vec![wen.node.device_id(), phone.node.device_id()];
    mine.sort();
    assert_eq!(devices, mine, "my two devices, never Anna's");
    wait_until(15, "Synced on my devices", || {
        wen.node.delivery(&private).unwrap().state == DeliveryState::Synced
    })
    .await;
    wait_until(15, "nothing waits for my phone", || {
        pending_for(&wen, &phone) == 0
    })
    .await;
    assert!(!anna.has(&private));
    for d in [&wen, &phone, &anna] {
        d.node.shutdown().await;
    }
}
