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

// Case: my Mac and iPhone (mine) and an old teammate; the Mac shares a Team collection and
// keeps an Only me note; the Mac leaves; it joins my wife's new group as a new person and
// makes a note; then it leaves again and creates a group.
// Expected: leaving is per device: the Mac is in no group (not "removed") and keeps its
// library, the teammate sees it removed, the iPhone stays in the group; in the wife's group
// nothing that was Team before nor anything Only me reaches her and no collection is Team any
// more; leaving again and creating a group works.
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

// Case: me plus my wife's Mac (new person) and her iPhone (her device); I remove my own
// person, then hers.
// Expected: removing my own person is refused; removing hers removes 2 devices and both of
// her devices learn they were removed; I stay in the group.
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
    wait_until(
        15,
        "both of her devices are out of the shared group",
        || {
            !wife.node.group_state().unwrap().in_shared
                && !wife_phone.node.group_state().unwrap().in_shared
        },
    )
    .await;
    // 1.1: her own devices stay linked to each other (My devices).
    let wg = wife.node.group_state().unwrap();
    assert!(wg.in_group && !wg.removed);
    assert!(wg
        .members
        .iter()
        .any(|m| m.device == wife_phone.node.device_id() && !m.removed));
    assert!(me.in_group());
    for d in [&me, &wife, &wife_phone] {
        d.node.shutdown().await;
    }
}

// Case: invite codes on my Mac: a stranger tries "ZZZZ-ZZZZ"; my iPhone joins with the "Add my
// device" code typed in lower case; my wife tries the same (used) code; she joins with an
// "Invite family" code and the name "Lin".
// Expected: the wrong code is WrongDeviceCode and adds nobody; the iPhone becomes my device
// (same person, not a Team, password not known) and gets my Only me note; the used code is
// WrongDeviceCode; my wife is a new person named "Lin" and never gets the Only me note.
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

// Case: my iPhone joins with an "Add my device" code, leaves, then joins again with a new code.
// Expected: after leaving it is in no group and the Mac sees it removed; the new code admits
// it again as my device (same keys, same person).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_stopped_syncing_can_join_again_with_a_new_code() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    let addr = mac.addr().await;

    let code = mac.node.new_invite(true).unwrap().code;
    phone
        .node
        .join_with_invite(&addr, &code, None)
        .await
        .unwrap();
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

// ---------------------------------------------------------------- further cases (test pass)

// Case: leave_group on a device in no group; then a device in a group whose peers are all
// offline (no session) leaves; its teammate comes back online later.
// Expected: NoGroup without a group. Leaving offline works: no group, not removed, static peers
// emptied, MembersChanged emitted; the teammate that was offline still lists the device as a
// current member (it never got the removal) and no session forms between them again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_without_a_group_and_while_nobody_is_online() {
    let root = tmp();
    let loner = Dev::start("Loner", &root.path().join("loner")).await;
    assert_eq!(
        loner.node.leave_group().await,
        Err(lp_model::CoreError::NoGroup)
    );

    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let mate = Dev::start("Mate", &root.path().join("mate")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    new_person(&mate, &mac, "Mate").await;
    wait_until(10, "connected", || mac.online() == 1).await;
    mate.node.set_network_allowed(false);
    wait_until(10, "apart", || mac.online() == 0).await;
    mac.events.clear();
    mac.node.leave_group().await.unwrap();
    let g = mac.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed && g.members.is_empty());
    assert_eq!(mac.node.static_peers().unwrap(), Vec::<String>::new());
    assert!(
        mac.events
            .count(|e| matches!(e, lp_model::CoreEvent::MembersChanged))
            >= 1
    );

    mate.node.set_network_allowed(true);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let m = mate
        .node
        .group_state()
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.device == mac.node.device_id())
        .unwrap();
    assert!(!m.removed, "never told: still listed until removed by hand");
    assert_eq!((mac.online(), mate.online()), (0, 0));
}

// Case: remove_person with my own person id, an id nobody has, and a teammate who has only
// removed devices left.
// Expected: Invalid("that is you: remove your devices one by one or leave"); NotFound for the
// unknown id; NotFound again once all of that person's devices are already removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_person_refusals() {
    let root = tmp();
    let me = Dev::start("My Mac", &root.path().join("me")).await;
    let mate = Dev::start("Mate", &root.path().join("mate")).await;
    me.node.create_team(PW, Some("Wen")).await.unwrap();
    new_person(&mate, &me, "Mate").await;
    let mine = me.node.group_state().unwrap().my_person;
    assert_eq!(
        me.node.remove_person(&mine),
        Err(lp_model::CoreError::Invalid(
            "that is you: remove your devices one by one or leave".into()
        ))
    );
    let nobody = lp_model::DeviceId::random();
    assert!(matches!(
        me.node.remove_person(&nobody),
        Err(lp_model::CoreError::NotFound(_))
    ));
    let theirs = mate.node.group_state().unwrap().my_person;
    assert_eq!(me.node.remove_person(&theirs), Ok(1));
    assert!(matches!(
        me.node.remove_person(&theirs),
        Err(lp_model::CoreError::NotFound(_))
    ));
}

// Case: invite codes that must not work through join_with_invite: a cancelled one, an
// "Invite family" code used in a password join as "Another of my devices", and (on a second
// admitter) the right code after five wrong ones from the same address; then an "Add my device" invite used with a name; then a device
// already in a group uses a fresh "Invite family" invite; and an invite to a device in no group.
// Expected: WrongDeviceCode for the cancelled code, for the family code in the password join
// and for each of the five wrong codes; the right code after them is TooManyAttempts (1–300 s)
// and adds nobody; the my-device join ignores the name (my person keeps "Wen" and the
// joiner names nobody); my iPhone, already one of my devices, using a fresh "Invite family"
// code is not refused since 1.1 (joining a shared group as a new person keeps My devices;
// 1.0 said Invalid("this device is already in a group") and kept the invite): it joins my
// shared group (made by the Mac now) as my device, still my person "Wen", and the code is
// used up, so another device gets WrongDeviceCode with it and joins with a fresh one as
// "Olga"; a device in no group never admits: the joiner's attempt fails (no group made
// anywhere).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invite_codes_that_must_not_work_and_names_with_my_device_invites() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let j = |n: &str| root.path().join(n);
    let phone = Dev::start("My iPhone", &j("phone")).await;
    let other = Dev::start("Other", &j("other")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    let addr = mac.addr().await;
    let wrong = lp_model::CoreError::WrongDeviceCode;

    let code = mac.node.new_invite(false).unwrap().code;
    mac.node.cancel_device_code();
    assert_eq!(
        phone
            .node
            .join_with_invite(&addr, &code, None)
            .await
            .unwrap_err(),
        wrong,
        "cancelled"
    );

    let fam = mac.node.new_invite(false).unwrap().code;
    assert_eq!(
        phone
            .node
            .join_as(&addr, PW, JoinChoice::MyDevice { code: fam.clone() })
            .await
            .unwrap_err(),
        wrong,
        "a family code is not a device code"
    );

    // Five wrong invite codes from one address, on a second admitter: each is
    // WrongDeviceCode; then the right code from that address is refused with TooManyAttempts
    // (a failed confirmation also counts as an attempt, §3.4; the code itself is withdrawn
    // too, see node.rs `invite_results_use_up_count_and_withdraw`).
    let mac2 = Dev::start("My Mac 2", &j("mac2")).await;
    mac2.node.create_team(PW, Some("Wen")).await.unwrap();
    let addr2 = mac2.addr().await;
    let code = mac2.node.new_invite(true).unwrap().code;
    let burner = Dev::start("Burner", &j("burner")).await;
    for _ in 0..5 {
        assert_eq!(
            burner
                .node
                .join_with_invite(&addr2, "2222-2222", None)
                .await
                .unwrap_err(),
            wrong
        );
    }
    match burner.node.join_with_invite(&addr2, &code, None).await {
        Err(lp_model::CoreError::TooManyAttempts { retry_after_secs }) => {
            assert!((1..=300).contains(&retry_after_secs), "{retry_after_secs}")
        }
        other => panic!("expected TooManyAttempts, got {other:?}"),
    }
    assert!(!burner.in_group());
    assert!(mac2.node.group_state().unwrap().members.len() == 1);

    let code = mac.node.new_invite(true).unwrap().code;
    phone
        .node
        .join_with_invite(&addr, &code, Some("Not a person".into()))
        .await
        .unwrap();
    let g = phone.node.group_state().unwrap();
    assert_eq!(g.my_person, mac.node.group_state().unwrap().my_person);
    assert_eq!(g.my_person_name.as_deref(), Some("Wen"));

    let code = mac.node.new_invite(false).unwrap().code;
    phone
        .node
        .join_with_invite(&addr, &code, None)
        .await
        .unwrap();
    let wen = mac.node.group_state().unwrap().my_person;
    let g = phone.node.group_state().unwrap();
    assert_eq!(
        (g.in_shared, g.my_person, g.my_person_name.as_deref()),
        (true, wen, Some("Wen"))
    );
    assert!(mac.node.group_state().unwrap().in_shared);
    assert_eq!(
        other
            .node
            .join_with_invite(&addr, &code, Some("Olga".into()))
            .await
            .unwrap_err(),
        wrong,
        "the family code was used"
    );
    let code = mac.node.new_invite(false).unwrap().code;
    other
        .node
        .join_with_invite(&addr, &code, Some("Olga".into()))
        .await
        .unwrap();
    assert_eq!(
        other.node.group_state().unwrap().my_person_name.as_deref(),
        Some("Olga")
    );

    let loner = Dev::start("Loner", &j("loner")).await;
    let late = Dev::start("Late", &j("late")).await;
    assert!(late
        .node
        .join_with_invite(&loner.addr().await, "ABCD-2345", None)
        .await
        .is_err());
    assert!(!loner.in_group() && !late.in_group());
}

// Case: my Mac and my iPhone are synced and connected; the iPhone leaves the group
// (leave_group) while its session with the Mac is running.
// Expected: leaving is not a removal: the iPhone gets no RemovedFromGroup event at any point
// (0 events, also during the push grace), ends in no group and not removed; the Mac sees the
// iPhone as removed (it keeps listing it, marked removed, as after any leave). Before the fix the running session ended with
// RemovedFromGroup during the grace, `on_removed` marked the device removed and emitted the
// event, and the apps briefly showed "This iPhone was removed from its group".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_is_never_reported_as_being_removed() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    mac.node.create_group(PW).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    browse(&[&mac, &phone]);
    let note = mac.note("before leaving");
    wait_until(15, "synced", || phone.has(&note)).await;
    let removed_events = |d: &Dev| {
        d.events
            .count(|e| matches!(e, lp_model::CoreEvent::RemovedFromGroup))
    };
    assert_eq!(removed_events(&phone), 0);

    phone.node.leave_group().await.unwrap();
    // Give a late session end the time to arrive (it ends within the push grace).
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(
        removed_events(&phone),
        0,
        "a voluntary leave is not a removal"
    );
    let g = phone.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed);
    let me = phone.node.device_id();
    wait_until(15, "the Mac sees the iPhone removed", || {
        mac.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == me && m.removed)
    })
    .await;
    assert_eq!(
        removed_events(&mac),
        0,
        "the Mac itself was not removed either"
    );
}

// Case: Ben joins Anna's shared group with her "Invite family" code and syncs with her; Anna
// shows a second "Invite family" code and Ben enters it too (the group he is already in).
// Expected: the second join succeeds and changes nothing: 2 s later Ben is still in the
// shared group and both list exactly Anna and Ben, nobody removed, and Ben is still his own
// person named "Ben". Before the fix Ben's device left the group first (signing his whole
// person's removal), so right after the "successful" join Anna listed Ben as removed and Ben
// was in no group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_code_into_the_same_shared_group_keeps_me_in_it() {
    let root = tmp();
    let a = Dev::start("Anna's Mac", &root.path().join("a")).await;
    let b = Dev::start("Ben's Mac", &root.path().join("b")).await;
    a.node.create_team(PW, Some("Anna")).await.unwrap();
    let addr = a.addr().await;
    let code = a.node.new_invite(false).unwrap().code;
    b.node
        .join_with_invite(&addr, &code, Some("Ben".into()))
        .await
        .unwrap();
    browse(&[&a, &b]);
    wait_until(10, "connected", || a.online() == 1).await;
    let shared_epoch = a.node.group_state().unwrap().shared_epoch;

    let code = a.node.new_invite(false).unwrap().code;
    b.node.join_with_invite(&addr, &code, None).await.unwrap();
    tokio::time::sleep(Duration::from_millis(2000)).await;
    let list = |d: &Dev| {
        let mut v: Vec<(String, bool)> = d
            .node
            .group_state()
            .unwrap()
            .members
            .into_iter()
            .map(|m| (m.name, m.removed))
            .collect();
        v.sort();
        v
    };
    let want = vec![
        ("Anna's Mac".to_string(), false),
        ("Ben's Mac".to_string(), false),
    ];
    assert_eq!(list(&a), want);
    assert_eq!(list(&b), want);
    let gb = b.node.group_state().unwrap();
    assert!(gb.in_shared && !gb.removed);
    assert_eq!(gb.shared_epoch, shared_epoch);
    assert_eq!(gb.my_person, b.node.device_id());
    assert_eq!(gb.my_person_name.as_deref(), Some("Ben"));
    assert!(a.node.group_state().unwrap().in_shared);
}

// Case: my MacBook joins my Mac as my device, syncs, and leaves (the Mac keeps it as a removed
// entry of My devices); the Mac then gives it an "Invite family" code and it joins as a new
// person named "Lin".
// Expected: on the Mac the MacBook is listed exactly once, as a current member (not removed)
// of the shared group, with its own person id and the person name "Lin", and the Mac is in a
// team; on the MacBook the Mac is listed, not removed. Before the fix the Mac's device list
// kept only the removed My devices entry and never showed the MacBook again (the shared-group
// entry was skipped because the device id was already listed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_former_device_of_mine_rejoining_as_a_new_person_is_listed() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let book = Dev::start("MacBook", &root.path().join("book")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    book.join_mine(&mac, PW).await.unwrap();
    browse(&[&mac, &book]);
    wait_until(10, "connected", || mac.online() == 1).await;
    let ib = book.node.device_id();
    book.node.leave_group().await.unwrap();
    wait_until(10, "the Mac sees the MacBook removed", || {
        mac.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == ib && m.removed)
    })
    .await;

    let code = mac.node.new_invite(false).unwrap().code;
    book.node
        .join_with_invite(&mac.addr().await, &code, Some("Lin".into()))
        .await
        .unwrap();
    wait_until(10, "the Mac knows Lin's name", || {
        mac.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == ib && m.person_name.as_deref() == Some("Lin"))
    })
    .await;
    let g = mac.node.group_state().unwrap();
    let rows: Vec<_> = g
        .members
        .iter()
        .filter(|m| m.device == ib)
        .map(|m| (m.removed, m.person, m.person_name.clone()))
        .collect();
    assert_eq!(rows, vec![(false, ib, Some("Lin".to_string()))]);
    assert!(g.in_shared && g.is_team);
    let gb = book.node.group_state().unwrap();
    assert!(gb
        .members
        .iter()
        .any(|m| m.device == mac.node.device_id() && !m.removed));
    assert_eq!(gb.my_person, ib);
}

// Case: two of my devices, My devices only (no shared group, so nothing else wakes their
// sessions), connected and idle; the MacBook leaves.
// Expected: leave_group returns within 2 s (its session pushed the Remove and ended, no
// waiting for the 3 s limit), and the Mac lists the MacBook as removed within 1 s after that.
// Before the fix the Remove was stored but no session was told to push it, so it went out
// only if something else happened to wake a session after it was stored (usually, but not
// on a busy device). This test guards the timing; it can't force that scheduling.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_leave_is_pushed_at_once() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let book = Dev::start("MacBook", &root.path().join("book")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    book.join_mine(&mac, PW).await.unwrap();
    browse(&[&mac, &book]);
    wait_until(10, "connected", || mac.online() == 1 && book.online() == 1).await;
    tokio::time::sleep(Duration::from_millis(500)).await; // idle
    assert!(!mac.node.group_state().unwrap().in_shared);
    let ib = book.node.device_id();
    let t0 = std::time::Instant::now();
    book.node.leave_group().await.unwrap();
    let took = t0.elapsed();
    assert!(took < Duration::from_secs(2), "leave took {took:?}");
    wait_until(1, "the Mac sees the MacBook removed", || {
        mac.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == ib && m.removed)
    })
    .await;
}
