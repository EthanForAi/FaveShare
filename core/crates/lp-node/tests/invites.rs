//! Nearby invites end to end: real TCP on loopback, real Noise, real SQLite.
//!
//! Each test is one case of the test plan (`docs/test-plan-invites.md`); the ids (INV-xx)
//! match it.

mod common;

use common::*;
use lp_model::{CoreEvent, CoreError, InviteOutcome, SyncStore};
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
    for d in devs {
        let others: Vec<_> = devs
            .iter()
            .filter(|o| !std::ptr::eq(**o, *d))
            .filter_map(|o| o.node.discovery_info().map(|_| o.as_peer()))
            .collect();
        d.node.peers_changed(others);
    }
}

/// The nearby id under which `of` sees `target`.
fn nearby_id(of: &Dev, target: &Dev) -> String {
    let inst = target.node.discovery_info().unwrap().instance_name;
    of.node
        .nearby_devices()
        .into_iter()
        .find(|d| d.id == inst)
        .unwrap_or_else(|| panic!("{} does not see {} nearby", of.name, target.name))
        .id
}

/// Wait for the invitation on `d` and return (id, number).
async fn received(d: &Dev) -> (u64, u8) {
    wait_until(10, "invitation shown", || d.node.pending_invite().is_some()).await;
    let p = d.node.pending_invite().unwrap();
    assert!(d.events.count(|e| matches!(e, CoreEvent::InviteReceived { id, .. } if *id == p.id)) == 1);
    (p.id, p.number)
}

/// Wait for the inviter's answer event for `id`.
async fn answered(d: &Dev, id: u64) -> InviteOutcome {
    wait_until(15, "invitation answered", || {
        d.events
            .count(|e| matches!(e, CoreEvent::InviteAnswered { id: i, .. } if *i == id))
            > 0
    })
    .await;
    d.events
        .events()
        .into_iter()
        .find_map(|e| match e {
            CoreEvent::InviteAnswered { id: i, outcome, .. } if i == id => Some(outcome),
            _ => None,
        })
        .unwrap()
}

/// INV-01, INV-02, INV-03: neither device in a group; A invites B; both show the same number;
/// B accepts with a name; a group with a random password is made; B is a new person; Team
/// favorites sync, Only me favorites do not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invite_without_groups_makes_one_and_shares_team_only() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    a.node.rename_this_device("Wen's Mac").unwrap();
    b.node.rename_this_device("Anna's iPhone").unwrap();
    browse(&[&a, &b]);
    assert_eq!(a.node.nearby_devices().len(), 1, "A sees B");
    assert!(!a.node.nearby_devices()[0].in_other_group);

    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, number) = received(&b).await;
    assert_eq!(number, out.number, "INV-02: both screens show the same number");
    let inv = b.node.pending_invite().unwrap();
    assert_eq!(inv.from_name, "Wen's Mac");
    assert!(!a.in_group(), "INV-01: no group before B accepts");

    let r = b.node.answer_invite(id, true, Some("Anna".into())).await.unwrap().unwrap();
    assert_eq!(r.admitter_name, "Wen's Mac");
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);
    assert!(a.in_group() && b.in_group());
    let ga = a.node.group_state().unwrap();
    let gb = b.node.group_state().unwrap();
    assert!(ga.in_shared && gb.in_shared, "1.1: a shared group, made by the invite");
    assert!(ga.epoch.is_none() && gb.epoch.is_none(), "no My devices were needed");
    assert_eq!(ga.members.len(), 2);
    assert!(gb.is_team, "INV-03: B is a new person");
    assert_ne!(gb.my_person, ga.my_person);
    assert_eq!(gb.my_person_name.as_deref(), Some("Anna"));
    assert!(b.events.count(|e| matches!(e, CoreEvent::InviteClosed { id: i } if *i == id)) == 1);

    // Sync: B reconnects to A by itself (static peer); Team content flows, Only me does not.
    let team = a.node.store().create_collection("Shop", None).unwrap();
    a.node.store().set_collection_team(&team, true).unwrap();
    let shared = a
        .node
        .store()
        .create_text(lp_model::FavoriteKind::Text, None, "milk", Some(team))
        .unwrap();
    let private = a.note("only mine");
    wait_until(20, "team favorite arrives", || b.has(&shared)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!b.has(&private), "Only me stays on A's person");
    // Neither device appears in the other's nearby list any more (same group).
    browse(&[&a, &b]);
    assert!(a.node.nearby_devices().is_empty());
    assert!(b.node.nearby_devices().is_empty());
}

/// INV-04, INV-05: B declines; nothing changes; A is not shown to B again for a while.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn decline_changes_nothing_and_mutes_the_inviter() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    assert_eq!(b.node.answer_invite(id, false, None).await.unwrap(), None);
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Declined);
    assert!(!a.in_group() && !b.in_group(), "INV-04: no group anywhere");
    assert!(b.node.pending_invite().is_none());

    // INV-05: A asks again at once: declined without a prompt.
    let again = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    assert_eq!(answered(&a, again.id).await, InviteOutcome::Declined);
    assert_eq!(
        b.events.count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
        1,
        "no second prompt"
    );
}

/// INV-06: nobody answers within the time limit: B's prompt goes away, A hears "no answer".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unanswered_invitation_expires_on_both_sides() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    wait_until(10, "prompt expires", || b.node.pending_invite().is_none()).await;
    assert!(b.events.count(|e| matches!(e, CoreEvent::InviteClosed { id: i } if *i == id)) == 1);
    assert_eq!(answered(&a, out.id).await, InviteOutcome::NoAnswer);
    // INV-07: answering too late is refused.
    assert!(matches!(
        b.node.answer_invite(id, true, None).await,
        Err(CoreError::NotFound(_))
    ));
    assert!(!b.in_group());
}

/// INV-08: A withdraws the invitation: B's prompt goes away at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn withdrawn_invitation_disappears() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    a.node.cancel_invite(out.id);
    wait_until(5, "prompt withdrawn", || b.node.pending_invite().is_none()).await;
    assert!(b.events.count(|e| matches!(e, CoreEvent::InviteClosed { id: i } if *i == id)) == 1);
    assert!(matches!(
        b.node.answer_invite(id, true, None).await,
        Err(CoreError::NotFound(_))
    ));
    assert!(!a.in_group() && !b.in_group());
}

/// INV-09: one invitation at a time: a second inviter hears "busy".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_invitation_while_one_is_showing_is_busy() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    let c = dev("C", root.path()).await;
    browse(&[&a, &b, &c]);
    let _first = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    received(&b).await;
    let second = c.node.invite(&nearby_id(&c, &b)).await.unwrap();
    assert_eq!(answered(&c, second.id).await, InviteOutcome::Busy);
    assert_eq!(b.events.count(|e| matches!(e, CoreEvent::InviteReceived { .. })), 1);
}

/// INV-10: the nearby list: other devices only, members of this group left out, devices
/// that do not accept invites (older versions) left out, devices in other groups marked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nearby_list_shows_only_invitable_devices() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let mine = dev("Mine", root.path()).await;
    let other = dev("Other", root.path()).await;
    let fresh = dev("Fresh", root.path()).await;
    a.node.create_team(PW, Some("Wen")).await.unwrap();
    mine.join_mine(&a, PW).await.unwrap();
    other.node.create_team(PW, None).await.unwrap();
    let mut old = fresh.as_peer();
    old.instance_name = Some("old-version".into());
    old.invites = false;
    let peers = vec![
        a.as_peer(),
        mine.as_peer(),
        other.as_peer(),
        fresh.as_peer(),
        old,
    ];
    a.node.peers_changed(peers);
    let list = a.node.nearby_devices();
    let ids: Vec<_> = list.iter().map(|d| d.id.clone()).collect();
    assert_eq!(list.len(), 2, "{ids:?}");
    let o = list.iter().find(|d| d.id == other.node.discovery_info().unwrap().instance_name).unwrap();
    assert!(o.in_other_group);
    let f = list.iter().find(|d| d.id == fresh.node.discovery_info().unwrap().instance_name).unwrap();
    assert!(!f.in_other_group);
    assert_eq!(f.model, "Mac");
    assert!(a.events.count(|e| matches!(e, CoreEvent::NearbyChanged)) >= 1);
}

/// INV-11: a stale list: A invites a device that is already in its group: "already in".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inviting_a_member_says_already_member() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let id_b = nearby_id(&a, &b);
    a.node.create_team(PW, None).await.unwrap();
    b.node
        .join_as(&a.addr().await, PW, JoinChoice::NewPerson { name: None })
        .await
        .unwrap();
    // A's nearby list is stale (Bonjour has not updated yet).
    let out = a.node.invite(&id_b).await.unwrap();
    assert_eq!(answered(&a, out.id).await, InviteOutcome::AlreadyMember);
    assert!(b.node.pending_invite().is_none());
}

/// INV-12, INV-13 (1.1): B is linked with its Mac and both are in a shared group with an old
/// teammate. B accepts A's invitation: B **and its Mac** leave the old shared group and join
/// A's; B and its Mac stay linked; nothing B shared before reaches A's group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepting_moves_my_whole_person_to_the_new_group() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b_mac = dev("BMac", root.path()).await;
    let b = dev("B", root.path()).await;
    b_mac.node.create_team(PW, Some("Bob")).await.unwrap();
    b.join_mine(&b_mac, PW).await.unwrap();
    let old_team = dev("OldMate", root.path()).await;
    old_team
        .node
        .join_as(&b_mac.addr().await, PW, JoinChoice::NewPerson { name: Some("Mate".into()) })
        .await
        .unwrap();
    browse(&[&b_mac, &b, &old_team]);
    wait_until(20, "B is in the old shared group too", || b.node.group_state().unwrap().in_shared).await;
    browse(&[&b_mac, &b, &old_team]);
    wait_until(20, "old group connected", || b.online() >= 2).await;
    let coll = b.node.store().create_collection("Old shared", None).unwrap();
    b.node.store().set_collection_team(&coll, true).unwrap();
    let old_shared = b
        .node
        .store()
        .create_text(lp_model::FavoriteKind::Text, None, "old team note", Some(coll))
        .unwrap();
    wait_until(20, "old team note reaches old mate", || old_team.has(&old_shared)).await;

    browse(&[&a, &b_mac, &b, &old_team]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    b.node.answer_invite(id, true, Some("Bob".into())).await.unwrap();
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);

    // INV-12: B's Mac follows (over My devices) and both are in A's group; still linked.
    browse(&[&a, &b_mac, &b, &old_team]);
    wait_until(20, "B's Mac joins A's shared group too", || {
        b_mac.node.group_state().unwrap().members.iter().any(|m| m.device == a.node.device_id())
    })
    .await;
    let gm = b_mac.node.group_state().unwrap();
    assert!(gm.members.iter().any(|m| m.device == b.node.device_id() && !m.removed), "still linked");
    assert!(gm.members.iter().all(|m| m.device != old_team.node.device_id()), "the old group is gone");
    wait_until(10, "the old mate sees both leave", || {
        let g = old_team.node.group_state().unwrap();
        [b.node.device_id(), b_mac.node.device_id()]
            .iter()
            .all(|d| g.members.iter().all(|m| m.device != *d || m.removed))
    })
    .await;

    // INV-13: B's old Team collection is Only me now: A never receives it.
    wait_until(20, "A and B connected", || a.online() >= 1).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert!(!a.has(&old_shared), "old team content never reaches the new group");
}

/// INV-14, INV-15: removing a device in a group made by an invite changes the password by
/// itself (the removed device's configuration no longer matches); the removed device can be
/// invited again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removal_changes_the_secret_and_the_removed_device_can_be_invited_again() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    b.node.answer_invite(id, true, None).await.unwrap();
    answered(&a, out.id).await;
    wait_until(20, "connected", || a.online() >= 1).await;
    let epoch = a.node.group_state().unwrap().shared_epoch.unwrap();
    let old_tag = b
        .node
        .discovery_info()
        .unwrap()
        .txt
        .into_iter()
        .find(|(k, _)| k == "s")
        .unwrap()
        .1;

    a.node.remove_member(&b.node.device_id()).unwrap();
    wait_until(10, "INV-14: password changed by itself", || {
        a.node.group_state().unwrap().shared_epoch.unwrap() > epoch
    })
    .await;
    assert!(!a.node.group_state().unwrap().password_change_recommended);
    wait_until(10, "B learns it was removed", || !b.node.group_state().unwrap().in_shared).await;
    // A no longer recognises B's old tag.
    let mut stale = b.as_peer();
    stale.shared_tag = Some(old_tag);
    a.node.peers_changed(vec![stale]);
    assert_eq!(a.node.nearby_devices().len(), 1, "B shows up as invitable again");

    // INV-15: the removed device still listens and can be invited back.
    browse(&[&a, &b]);
    let again = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id2, _) = received(&b).await;
    b.node.answer_invite(id2, true, None).await.unwrap();
    assert_eq!(answered(&a, again.id).await, InviteOutcome::Joined);
    let gb = b.node.group_state().unwrap();
    assert!(gb.in_shared && gb.in_group);
    assert_eq!(gb.shared_epoch, a.node.group_state().unwrap().shared_epoch);
}

/// INV-16: a device leaves on its own: the remaining member with the smallest id changes the
/// password by itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_changes_the_secret_too() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    let c = dev("C", root.path()).await;
    browse(&[&a, &b, &c]);
    for d in [&b, &c] {
        let out = a.node.invite(&nearby_id(&a, d)).await.unwrap();
        let (id, _) = received(d).await;
        d.node.answer_invite(id, true, None).await.unwrap();
        answered(&a, out.id).await;
    }
    browse(&[&a, &b, &c]);
    wait_until(20, "all connected", || a.online() >= 2 && b.online() >= 1).await;
    let epoch = a.node.group_state().unwrap().shared_epoch.unwrap();
    c.node.leave_shared().await.unwrap();
    assert!(!c.in_group());
    wait_until(15, "password changed after the leave", || {
        a.node.group_state().unwrap().shared_epoch.unwrap() > epoch
    })
    .await;
    wait_until(15, "the others agree", || {
        a.node.group_state().unwrap().shared_epoch == b.node.group_state().unwrap().shared_epoch
    })
    .await;
}

/// INV-17: the invited device is gone (app closed): the invite fails at once, no event.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_device_cannot_be_invited() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let id = nearby_id(&a, &b);
    b.node.shutdown().await;
    assert!(a.node.invite(&id).await.is_err());
    assert!(a.node.invite("nobody").await.is_err());
    assert!(!a.in_group());
}

/// INV-18: sync not allowed (no Wi-Fi): inviting fails with NetworkNotAllowed; an invited
/// device without Wi-Fi is not reachable either.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_network_no_invites() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let id = nearby_id(&a, &b);
    a.node.set_network_allowed(false);
    assert!(matches!(a.node.invite(&id).await, Err(CoreError::NetworkNotAllowed)));
    a.node.set_network_allowed(true);
    a.port().await;
    b.node.set_network_allowed(false);
    assert!(a.node.invite(&id).await.is_err());
    assert!(b.node.discovery_info().is_none(), "nothing advertised without Wi-Fi");
}

/// INV-19: at most 10 invitations per 10 minutes reach the screen.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_many_invitations_are_refused() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let id = nearby_id(&a, &b);
    for n in 0..10 {
        let out = a.node.invite(&id).await.unwrap_or_else(|e| panic!("invite {n}: {e}"));
        wait_until(5, "shown", || b.node.pending_invite().is_some()).await;
        a.node.cancel_invite(out.id);
        wait_until(5, "withdrawn", || b.node.pending_invite().is_none()).await;
    }
    assert!(a.node.invite(&id).await.is_err(), "the 11th is not even answered");
    assert_eq!(b.events.count(|e| matches!(e, CoreEvent::InviteReceived { .. })), 10);
}

/// INV-20: a member invites a third device into an existing (password) group: it joins as a
/// new person and the group keeps its typed password (no automatic changes there).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invite_into_a_password_group() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let mine = dev("Mine", root.path()).await;
    let b = dev("B", root.path()).await;
    a.node.create_team(PW, Some("Wen")).await.unwrap();
    mine.join_mine(&a, PW).await.unwrap();
    browse(&[&a, &mine, &b]);
    // Any member can invite: the second device of the person does it.
    let out = mine.node.invite(&nearby_id(&mine, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    let inv = b.node.pending_invite().unwrap();
    assert_eq!(inv.person_name.as_deref(), Some("Wen"));
    assert_eq!(inv.people, vec!["Wen".to_string()]);
    b.node.answer_invite(id, true, Some("Anna".into())).await.unwrap();
    assert_eq!(answered(&mine, out.id).await, InviteOutcome::Joined);
    wait_until(20, "A learns the shared group from its other device", || {
        a.node.group_state().unwrap().in_shared
    })
    .await;
    let ga = a.node.group_state().unwrap();
    assert!(!ga.auto_password, "My devices keep their typed password");
    assert!(ga.password_known, "the typed password stays");
    assert!(ga.in_shared, "B is in the shared group, not in My devices");
    browse(&[&a, &mine, &b]);
    wait_until(20, "A learns about B", || {
        a.node.group_state().unwrap().members.iter().any(|m| m.device == b.node.device_id())
    })
    .await;
    let (epoch, sepoch) = (ga.epoch, ga.shared_epoch);
    a.node.remove_member(&b.node.device_id()).unwrap();
    wait_until(10, "the shared group's secret changes by itself", || {
        a.node.group_state().unwrap().shared_epoch > sepoch
    })
    .await;
    let ga = a.node.group_state().unwrap();
    assert_eq!(ga.epoch, epoch, "My devices' typed password is untouched");
    assert!(!ga.password_change_recommended, "a teammate's removal needs no new My devices password");
    let _ = a.node.store().membership_log().unwrap();
}

/// INV-22: "Add my device" by invitation: B accepts and becomes another device of A's person;
/// everything syncs, Only me favorites included; B's name stays A's person name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_device_invitation_links_and_syncs_everything() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    a.node.rename_this_device("Wen's Mac").unwrap();
    browse(&[&a, &b]);
    let private = a.note("only mine, before linking");
    let out = a.node.invite_as(&nearby_id(&a, &b), true).await.unwrap();
    let (id, number) = received(&b).await;
    assert_eq!(number, out.number);
    assert!(b.node.pending_invite().unwrap().mine, "B is told it becomes A's device");
    b.node.answer_invite(id, true, Some("ignored".into())).await.unwrap();
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);
    let ga = a.node.group_state().unwrap();
    let gb = b.node.group_state().unwrap();
    assert_eq!(ga.my_person, gb.my_person, "same person");
    assert!(!gb.is_team, "one person with two devices");
    assert_eq!(gb.my_person_name, None, "a my-device join does not rename the person");
    wait_until(20, "Only me favorite reaches my other device", || b.has(&private)).await;
    let later = b.note("only mine, from B");
    wait_until(20, "and back", || a.has(&later)).await;
}
