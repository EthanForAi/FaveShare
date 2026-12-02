//! My devices and the shared group as two memberships (docs/design-shared-groups.md), end to
//! end over loopback TCP with real crypto and SQLite. Ids (SG-xx) match the test plan.

mod common;

use common::*;
use lp_model::{CoreEvent, FavoriteKind, InviteOutcome};
use lp_node::Tuning;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn fast() -> Tuning {
    let mut t = tuning();
    t.invite_answer_timeout = Duration::from_secs(5);
    t.rotation_check_interval = Duration::from_millis(300);
    t
}

async fn dev(name: &str, root: &std::path::Path) -> Dev {
    let d = Dev::start_with(name, &root.join(name), lp_node::Profile::Desktop, fast()).await;
    d.port().await;
    d
}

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

/// Link `b` to `a` as one of `a`'s devices ("Add my device" code).
async fn link(a: &Dev, b: &Dev) {
    let code = a.node.new_invite(true).unwrap().code;
    b.node
        .join_with_invite(&a.addr().await, &code, None)
        .await
        .unwrap();
}

/// `a` invites `b` into its shared group (nearby invitation) and `b` accepts.
async fn invite(a: &Dev, b: &Dev, name: &str) {
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite(&inst).await.unwrap();
    wait_until(10, "invitation shown", || b.node.pending_invite().is_some()).await;
    let id = b.node.pending_invite().unwrap().id;
    b.node
        .answer_invite(id, true, Some(name.into()))
        .await
        .unwrap();
    wait_until(15, "answered", || {
        a.events
            .count(|e| matches!(e, CoreEvent::InviteAnswered { id: i, outcome: InviteOutcome::Joined, .. } if *i == out.id))
            > 0
    })
    .await;
}

fn sees(d: &Dev, other: &Dev) -> bool {
    d.node
        .group_state()
        .unwrap()
        .members
        .iter()
        .any(|m| m.device == other.node.device_id() && !m.removed)
}

fn same_person(x: &Dev, y: &Dev) -> bool {
    x.node.group_state().unwrap().my_person == y.node.group_state().unwrap().my_person
}

/// SG-01: A and B are My devices; A invites C. B is in the shared group too, automatically:
/// C's Team favorites reach B; C never gets A's or B's Only me favorites.
// Case: A and B are linked; A invites C ("Cleo"). C then adds the note "Soup" to its Team
// collection "Recipes"; B adds an Only me note "B only me".
// Expected: B joins the shared group by itself and sees C; A and B are one person, B and C are
// not; "Soup" reaches B; "B only me" reaches A but not C.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_other_device_joins_with_me() {
    let root = tmp();
    let (a, b, c) = (
        dev("A", root.path()).await,
        dev("B", root.path()).await,
        dev("C", root.path()).await,
    );
    link(&a, &b).await;
    browse(&[&a, &b, &c]);
    invite(&a, &c, "Cleo").await;
    browse(&[&a, &b, &c]);
    wait_until(20, "B joined the shared group by itself", || {
        b.node.group_state().unwrap().in_shared
    })
    .await;
    browse(&[&a, &b, &c]);
    wait_until(20, "B sees C", || sees(&b, &c)).await;
    assert!(same_person(&a, &b));
    assert!(!same_person(&b, &c));
    let team = c.node.store().create_collection("Recipes", None).unwrap();
    c.node.store().set_collection_team(&team, true).unwrap();
    let shared = c
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Soup", Some(team))
        .unwrap();
    let private_b = b.note("B only me");
    wait_until(20, "C's Team favorite reaches B", || b.has(&shared)).await;
    wait_until(20, "B's Only me reaches A", || a.has(&private_b)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!c.has(&private_b), "Only me never reaches the shared group");
}

/// SG-02 and SG-03: C invites A. A and B both join C's group and stay linked; B was offline
/// when A accepted and joins as soon as it is back.
// Case: A and B are linked; B shuts down; C invites A ("Ann") and A accepts; B restarts.
// Expected: A is in the shared group right after accepting; B joins it after coming back and
// sees C; A and B are still one person; C sees B.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whole_person_joins_even_a_device_that_was_offline() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let mut b = dev("B", root.path()).await;
    let c = dev("C", root.path()).await;
    link(&a, &b).await;
    browse(&[&a, &b]);
    wait_until(20, "A and B connected", || a.online() >= 1).await;
    // B goes away.
    b.node.shutdown().await;
    browse(&[&a, &c]);
    invite(&c, &a, "Ann").await;
    assert!(a.node.group_state().unwrap().in_shared);
    // B comes back: it learns the shared group from A over My devices.
    b.restart(fast()).await;
    b.port().await;
    browse(&[&a, &b, &c]);
    wait_until(20, "B joined C's group after coming back", || {
        b.node.group_state().unwrap().in_shared && sees(&b, &c)
    })
    .await;
    assert!(same_person(&a, &b), "still one person");
    browse(&[&a, &b, &c]);
    wait_until(20, "C sees B", || sees(&c, &b)).await;
}

/// SG-04: B leaves the shared group: A leaves with it; A and B stay linked and keep syncing
/// everything; C sees both go.
// Case: A and B are linked and in a shared group with C; B leaves the shared group; A then adds
// the note "still syncing".
// Expected: A and B are both out of the shared group; C no longer sees A or B; A and B still see
// each other; "still syncing" reaches B.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_takes_all_my_devices_and_keeps_them_linked() {
    let root = tmp();
    let (a, b, c) = (
        dev("A", root.path()).await,
        dev("B", root.path()).await,
        dev("C", root.path()).await,
    );
    link(&a, &b).await;
    browse(&[&a, &b, &c]);
    invite(&a, &c, "Cleo").await;
    browse(&[&a, &b, &c]);
    wait_until(20, "B in the shared group", || {
        b.node.group_state().unwrap().in_shared
    })
    .await;
    browse(&[&a, &b, &c]);
    wait_until(20, "everyone connected", || {
        a.online() >= 2 && b.online() >= 2
    })
    .await;

    b.node.leave_shared().await.unwrap();
    wait_until(20, "A left too", || {
        !a.node.group_state().unwrap().in_shared
    })
    .await;
    assert!(!b.node.group_state().unwrap().in_shared);
    wait_until(20, "C sees both go", || !sees(&c, &a) && !sees(&c, &b)).await;
    assert!(sees(&a, &b) && sees(&b, &a), "still My devices");
    let n = a.note("still syncing");
    browse(&[&a, &b, &c]);
    wait_until(20, "A and B keep syncing", || b.has(&n)).await;
}

/// SG-05: unlinking B (A removes it from My devices) takes it out of the shared group too; A
/// stays in it.
// Case: A and B are linked and in a shared group with C; A removes B from My devices.
// Expected: C no longer sees B; C still sees A; A is still in the shared group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unlinking_a_device_takes_it_out_of_the_shared_group() {
    let root = tmp();
    let (a, b, c) = (
        dev("A", root.path()).await,
        dev("B", root.path()).await,
        dev("C", root.path()).await,
    );
    link(&a, &b).await;
    browse(&[&a, &b, &c]);
    invite(&a, &c, "Cleo").await;
    browse(&[&a, &b, &c]);
    wait_until(20, "B in the shared group", || sees(&c, &b)).await;
    a.node.remove_member(&b.node.device_id()).unwrap();
    wait_until(20, "C sees B go", || !sees(&c, &b)).await;
    assert!(sees(&c, &a), "A stays");
    assert!(a.node.group_state().unwrap().in_shared);
}

/// SG-06: linking is transitive and later devices join the shared group by themselves: A-B
/// linked, A in a shared group with C; then B adds D as its own device. D is one person with A
/// and B and is in the shared group.
// Case: A and B are linked; A invites C; then B links D as its own device.
// Expected: D is the same person as A and as B; A sees D; D joins the shared group by itself;
// C sees D.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn devices_linked_later_are_the_same_person_and_join_too() {
    let root = tmp();
    let (a, b, c, d) = (
        dev("A", root.path()).await,
        dev("B", root.path()).await,
        dev("C", root.path()).await,
        dev("D", root.path()).await,
    );
    link(&a, &b).await;
    browse(&[&a, &b, &c]);
    invite(&a, &c, "Cleo").await;
    link(&b, &d).await;
    assert!(same_person(&a, &d) && same_person(&b, &d), "transitive");
    browse(&[&a, &b, &c, &d]);
    wait_until(20, "A sees D as its device", || sees(&a, &d)).await;
    wait_until(20, "D joined the shared group by itself", || {
        d.node.group_state().unwrap().in_shared
    })
    .await;
    browse(&[&a, &b, &c, &d]);
    wait_until(20, "C sees D", || sees(&c, &d)).await;
}

/// SG-07: equal devices: B (not the device that joined) can invite someone new.
// Case: A and B are linked; A invites C; once B is in the shared group, B invites E ("Eve").
// Expected: B joins the shared group; A and C both see E.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn any_of_my_devices_can_invite() {
    let root = tmp();
    let (a, b, c, e) = (
        dev("A", root.path()).await,
        dev("B", root.path()).await,
        dev("C", root.path()).await,
        dev("E", root.path()).await,
    );
    link(&a, &b).await;
    browse(&[&a, &b, &c, &e]);
    invite(&a, &c, "Cleo").await;
    browse(&[&a, &b, &c, &e]);
    wait_until(20, "B in the shared group", || {
        b.node.group_state().unwrap().in_shared
    })
    .await;
    browse(&[&a, &b, &c, &e]);
    invite(&b, &e, "Eve").await;
    browse(&[&a, &b, &c, &e]);
    wait_until(20, "everyone sees Eve", || sees(&a, &e) && sees(&c, &e)).await;
}
