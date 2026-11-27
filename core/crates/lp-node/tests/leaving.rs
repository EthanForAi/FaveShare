//! Leaving a group (per device), switching groups without carrying Team sharing along, and
//! removing a teammate with all their devices. Real TCP, Noise, SPAKE2 and SQLite.

mod common;

use common::*;
use lp_model::FavoriteKind;
use lp_node::JoinChoice;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// Tell every device about every other one, as Bonjour would.
fn browse(devs: &[&Dev]) {
    for d in devs {
        let others: Vec<_> = devs
            .iter()
            .filter(|o| !std::ptr::eq(**o, *d))
            .filter_map(|o| o.node.discovery_info().map(|_| o.as_peer()))
            .collect();
        d.node.peers_changed(others);
    }
}

async fn new_person(d: &Dev, admitter: &Dev, name: &str) {
    d.node
        .join_as(
            &admitter.addr().await,
            PW,
            JoinChoice::NewPerson {
                name: Some(name.into()),
            },
        )
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leave_is_per_device_and_a_new_group_never_gets_old_team_content() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    let mate = Dev::start("Old teammate", &root.path().join("mate")).await;
    let wife = Dev::start("Wife's Mac", &root.path().join("wife")).await;

    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    new_person(&mate, &mac, "Mate").await;
    browse(&[&mac, &phone, &mate]);
    let shop = mac
        .node
        .store()
        .create_collection("Old shop", None)
        .unwrap();
    mac.node.store().set_collection_team(&shop, true).unwrap();
    let shared = mac
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "old team price list", Some(shop))
        .unwrap();
    let mine = mac.note("my own note");
    wait_until(15, "everyone has what they should", || {
        phone.has(&shared) && mate.has(&shared) && phone.has(&mine)
    })
    .await;

    // Leave on the Mac only: the phone stays, the teammate sees the Mac removed.
    mac.node.leave_group().await.unwrap();
    let g = mac.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed, "in no group, not 'removed'");
    assert!(mac.has(&mine) && mac.has(&shared), "the library stays");
    wait_until(10, "teammate sees the Mac removed", || {
        mate.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.name == "My Mac" && m.removed)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(phone.in_group(), "the phone did not follow");

    // The Mac joins my wife's group: nothing that was Team in the old group is shared there.
    wife.node.create_team(PW, Some("Lin")).await.unwrap();
    new_person(&mac, &wife, "Wen").await;
    wait_until(10, "connected to my wife's Mac", || mac.online() == 1).await;
    let after = mac.note("after the move");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(
        !wife.has(&shared),
        "old Team content never reaches the new group"
    );
    assert!(!wife.has(&mine) && !wife.has(&after), "Only me stays mine");
    assert!(mac
        .node
        .store()
        .collections()
        .unwrap()
        .iter()
        .all(|c| !c.team));

    // Leaving again and creating a group works too (no "already in a group").
    mac.node.leave_group().await.unwrap();
    mac.node.create_team(PW, None).await.unwrap();
    assert!(mac.in_group());
    for d in [&mac, &phone, &mate, &wife] {
        d.node.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_person_removes_all_their_devices() {
    let root = tmp();
    let me = Dev::start("My Mac", &root.path().join("me")).await;
    let wife = Dev::start("Wife's Mac", &root.path().join("wife")).await;
    let wife_phone = Dev::start("Wife's iPhone", &root.path().join("wphone")).await;
    me.node.create_team(PW, Some("Wen")).await.unwrap();
    new_person(&wife, &me, "Lin").await;
    // 1.1: her My devices are her own; her phone joins them with the "Add my device" code.
    let code = wife.node.new_invite(true).unwrap().code;
    wife_phone
        .node
        .join_with_invite(&wife.addr().await, &code, None)
        .await
        .unwrap();
    browse(&[&me, &wife, &wife_phone]);
    wait_until(10, "all connected", || {
        me.online() == 2 && wife.online() == 2
    })
    .await;

    let person = wife.node.group_state().unwrap().my_person;
    assert!(me
        .node
        .remove_person(&me.node.group_state().unwrap().my_person)
        .is_err());
    assert_eq!(me.node.remove_person(&person).unwrap(), 2);
    wait_until(15, "both of her devices are out of the shared group", || {
        !wife.node.group_state().unwrap().in_shared && !wife_phone.node.group_state().unwrap().in_shared
    })
    .await;
    // 1.1: her own devices stay linked to each other (My devices).
    let wg = wife.node.group_state().unwrap();
    assert!(wg.in_group && !wg.removed);
    assert!(wg.members.iter().any(|m| m.device == wife_phone.node.device_id() && !m.removed));
    assert!(me.in_group());
    for d in [&me, &wife, &wife_phone] {
        d.node.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invites_join_without_the_password_as_my_device_or_as_family() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    let wife = Dev::start("Wife's iPhone", &root.path().join("wife")).await;
    let stranger = Dev::start("Stranger", &root.path().join("x")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    let private = mac.note("only mine");
    let addr = mac.addr().await;

    // A wrong code: refused, nobody added; the real invite still works afterwards.
    let mine = mac.node.new_invite(true).unwrap();
    assert!(mine.my_device);
    let err = stranger
        .node
        .join_with_invite(&addr, "ZZZZ-ZZZZ", None)
        .await
        .unwrap_err();
    assert_eq!(err, lp_model::CoreError::WrongDeviceCode);
    assert!(!stranger.in_group());

    // "Add my device": the phone joins with the code alone and is my device.
    phone
        .node
        .join_with_invite(&addr, &mine.code.to_lowercase(), None)
        .await
        .unwrap();
    let g = phone.node.group_state().unwrap();
    assert!(g.in_group && !g.is_team);
    assert_eq!(g.my_person, mac.node.group_state().unwrap().my_person);
    assert!(!g.password_known, "an invite never reveals the password");
    wait_until(10, "my phone has my private note", || phone.has(&private)).await;

    // The invite is used up.
    let again = wife.node.join_with_invite(&addr, &mine.code, None).await;
    assert_eq!(again.unwrap_err(), lp_model::CoreError::WrongDeviceCode);

    // "Invite family": my wife joins as a new person with her name; she gets no private note.
    let fam = mac.node.new_invite(false).unwrap();
    wife.node
        .join_with_invite(&addr, &fam.code, Some("Lin".into()))
        .await
        .unwrap();
    let w = wife.node.group_state().unwrap();
    assert!(w.is_team);
    assert_eq!(w.my_person_name.as_deref(), Some("Lin"));
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!wife.has(&private));
    for d in [&mac, &phone, &wife, &stranger] {
        d.node.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_stopped_syncing_can_join_again_with_a_new_code() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    let addr = mac.addr().await;

    let code = mac.node.new_invite(true).unwrap().code;
    phone.node.join_with_invite(&addr, &code, None).await.unwrap();
    browse(&[&mac, &phone]);
    wait_until(10, "connected", || mac.online() == 1).await;

    // Stop syncing on the phone: the Mac sees it removed.
    phone.node.leave_group().await.unwrap();
    assert!(!phone.in_group());
    wait_until(10, "mac sees the phone removed", || {
        mac.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .all(|m| m.device != phone.node.device_id() || m.removed)
    })
    .await;

    // Same phone, same keys, new code: admitted again as my device.
    let again = mac.node.new_invite(true).unwrap().code;
    phone
        .node
        .join_with_invite(&addr, &again, None)
        .await
        .expect("rejoin after leaving");
    assert!(phone.in_group());
    let g = phone.node.group_state().unwrap();
    assert_eq!(g.my_person, mac.node.group_state().unwrap().my_person);
    for d in [&mac, &phone] {
        d.node.shutdown().await;
    }
}
