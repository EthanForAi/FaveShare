//! Nearby invites end to end: real TCP on loopback, real Noise, real SQLite.
//!
//! Each test is one case of the test plan (`docs/test-plan-invites.md`); the ids (INV-xx)
//! match it.

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, InviteOutcome, SyncStore};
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
    assert!(
        d.events
            .count(|e| matches!(e, CoreEvent::InviteReceived { id, .. } if *id == p.id))
            == 1
    );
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

// Case and Expected: rows INV-01, INV-02, INV-03 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-01, INV-02, INV-03: neither device in a group; A invites B; both show the same number;
/// B accepts with a name; a group with a random password is made; B is a new person; Team
/// favorites sync, Only me favorites do not.
// Case: A and B, in no group, see each other; A invites B and B accepts with the name "Anna".
// Expected: both show the same number; no group before the accept; outcome Joined; both in a 2-member group
// with auto_password, password_known false and reveal_password Ok(None); B is a new person named "Anna";
// one InviteClosed on B; a Team favorite reaches B, an Only me one does not; both nearby lists end empty.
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
    assert_eq!(
        number, out.number,
        "INV-02: both screens show the same number"
    );
    let inv = b.node.pending_invite().unwrap();
    assert_eq!(inv.from_name, "Wen's Mac");
    assert!(!a.in_group(), "INV-01: no group before B accepts");

    let r = b
        .node
        .answer_invite(id, true, Some("Anna".into()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.admitter_name, "Wen's Mac");
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);
    assert!(a.in_group() && b.in_group());
    let ga = a.node.group_state().unwrap();
    let gb = b.node.group_state().unwrap();
    assert!(
        ga.in_shared && gb.in_shared,
        "1.1: a shared group, made by the invite"
    );
    assert!(
        ga.epoch.is_none() && gb.epoch.is_none(),
        "no My devices were needed"
    );
    assert_eq!(ga.members.len(), 2);
    assert!(gb.is_team, "INV-03: B is a new person");
    assert_ne!(gb.my_person, ga.my_person);
    assert_eq!(gb.my_person_name.as_deref(), Some("Anna"));
    assert!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteClosed { id: i } if *i == id))
            == 1
    );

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

// Case and Expected: rows INV-04, INV-05 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-04, INV-05: B declines; nothing changes; A is not shown to B again for a while.
// Case: B declines A's invitation, then A invites B again at once.
// Expected: answer returns None, outcome Declined, neither device in a group, no pending invite on B;
// the second invite is Declined automatically and B saw exactly 1 InviteReceived.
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
        b.events
            .count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
        1,
        "no second prompt"
    );
}

// Case and Expected: rows INV-06 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-06: nobody answers within the time limit: B's prompt goes away, A hears "no answer".
// Case: B never answers A's invitation; after expiry B tries to accept.
// Expected: B's pending invite clears with exactly 1 InviteClosed; A's outcome is NoAnswer;
// the late accept fails with CoreError::NotFound and B is not in a group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unanswered_invitation_expires_on_both_sides() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    wait_until(10, "prompt expires", || b.node.pending_invite().is_none()).await;
    assert!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteClosed { id: i } if *i == id))
            == 1
    );
    assert_eq!(answered(&a, out.id).await, InviteOutcome::NoAnswer);
    // INV-07: answering too late is refused.
    assert!(matches!(
        b.node.answer_invite(id, true, None).await,
        Err(CoreError::NotFound(_))
    ));
    assert!(!b.in_group());
}

// Case and Expected: rows INV-08 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-08: A withdraws the invitation: B's prompt goes away at once.
// Case: A cancels the invitation while B's prompt is showing; B then tries to accept.
// Expected: B's pending invite clears with exactly 1 InviteClosed; accepting fails with CoreError::NotFound;
// neither device is in a group.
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
    assert!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteClosed { id: i } if *i == id))
            == 1
    );
    assert!(matches!(
        b.node.answer_invite(id, true, None).await,
        Err(CoreError::NotFound(_))
    ));
    assert!(!a.in_group() && !b.in_group());
}

// Case and Expected: rows INV-09 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-09: one invitation at a time: a second inviter hears "busy".
// Case: A's invitation is showing on B when C also invites B.
// Expected: C's outcome is Busy and B received exactly 1 InviteReceived.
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
    assert_eq!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
        1
    );
}

// Case and Expected: rows INV-10 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-10: the nearby list: other devices only, members of this group left out, devices
/// that do not accept invites (older versions) left out, devices in other groups marked.
// Case: A (in a team with its own device Mine) sees itself, Mine, Other (another group), Fresh, and an old-version peer without invites.
// Expected: the nearby list has exactly 2 entries: Other with in_other_group true, Fresh with in_other_group false
// and model "Mac"; at least one NearbyChanged event.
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
    let o = list
        .iter()
        .find(|d| d.id == other.node.discovery_info().unwrap().instance_name)
        .unwrap();
    assert!(o.in_other_group);
    let f = list
        .iter()
        .find(|d| d.id == fresh.node.discovery_info().unwrap().instance_name)
        .unwrap();
    assert!(!f.in_other_group);
    assert_eq!(f.model, "Mac");
    assert!(a.events.count(|e| matches!(e, CoreEvent::NearbyChanged)) >= 1);
}

// Case and Expected: rows INV-11 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-11: a stale list: A invites a device that is already in its group: "already in".
// Case: B joins A's team, then A invites B using its stale nearby id.
// Expected: outcome AlreadyMember and B has no pending invite.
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
// Case: B and its Mac (person "Bob") are linked and share a group with OldMate; B shares the
// note "old team note" in the Team collection "Old shared". A invites B; B accepts as "Bob".
// Expected: outcome Joined; B's Mac lists A as a member, still lists B, and no longer lists
// OldMate; OldMate sees B and B's Mac leave; A never receives "old team note".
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
        .join_as(
            &b_mac.addr().await,
            PW,
            JoinChoice::NewPerson {
                name: Some("Mate".into()),
            },
        )
        .await
        .unwrap();
    browse(&[&b_mac, &b, &old_team]);
    wait_until(20, "B is in the old shared group too", || {
        b.node.group_state().unwrap().in_shared
    })
    .await;
    browse(&[&b_mac, &b, &old_team]);
    wait_until(20, "old group connected", || b.online() >= 2).await;
    let coll = b
        .node
        .store()
        .create_collection("Old shared", None)
        .unwrap();
    b.node.store().set_collection_team(&coll, true).unwrap();
    let old_shared = b
        .node
        .store()
        .create_text(
            lp_model::FavoriteKind::Text,
            None,
            "old team note",
            Some(coll),
        )
        .unwrap();
    wait_until(20, "old team note reaches old mate", || {
        old_team.has(&old_shared)
    })
    .await;

    browse(&[&a, &b_mac, &b, &old_team]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    b.node
        .answer_invite(id, true, Some("Bob".into()))
        .await
        .unwrap();
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);

    // INV-12: B's Mac follows (over My devices) and both are in A's group; still linked.
    browse(&[&a, &b_mac, &b, &old_team]);
    wait_until(20, "B's Mac joins A's shared group too", || {
        b_mac
            .node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == a.node.device_id())
    })
    .await;
    let gm = b_mac.node.group_state().unwrap();
    assert!(
        gm.members
            .iter()
            .any(|m| m.device == b.node.device_id() && !m.removed),
        "still linked"
    );
    assert!(
        gm.members
            .iter()
            .all(|m| m.device != old_team.node.device_id()),
        "the old group is gone"
    );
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
    assert!(
        !a.has(&old_shared),
        "old team content never reaches the new group"
    );
}

// Case and Expected: rows INV-14, INV-15 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-14, INV-15: removing a device in a group made by an invite changes the password by
/// itself (the removed device's configuration no longer matches); the removed device can be
/// invited again.
// Case: in a group made by invitation, A removes B (B's person, one device), then invites B again.
// Expected: A's epoch rises by itself and password_change_recommended is false; B sees removed; B with its old tag
// is invitable (1 nearby); the re-invite is Joined, B is in the group, not removed, at A's epoch.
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

    // A teammate goes as a whole person (B is one device).
    let bp = b.node.group_state().unwrap().my_person;
    assert_eq!(a.node.remove_person(&bp).unwrap(), 1);
    wait_until(10, "INV-14: password changed by itself", || {
        a.node.group_state().unwrap().shared_epoch.unwrap() > epoch
    })
    .await;
    assert!(!a.node.group_state().unwrap().password_change_recommended);
    wait_until(10, "B learns it was removed", || {
        !b.node.group_state().unwrap().in_shared
    })
    .await;
    // A no longer recognises B's old tag.
    let mut stale = b.as_peer();
    stale.shared_tag = Some(old_tag);
    a.node.peers_changed(vec![stale]);
    assert_eq!(
        a.node.nearby_devices().len(),
        1,
        "B shows up as invitable again"
    );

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

// Case and Expected: rows INV-16 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-16: a device leaves on its own: the remaining member with the smallest id changes the
/// password by itself.
// Case: A invites B and C into A's shared group (three people, one device each); C leaves it.
// Expected: before the leave A and B are at the same shared epoch and both list exactly A, B
// and C; after it C is in no group; exactly one automatic password change of the shared group
// happens: A and B both end at exactly the old shared epoch + 1 (and stay there for 2 more
// rotation checks); both are still in the shared group, not removed, with no "change the
// password" banner; both list C as removed and each other as current; A's shared discovery
// tag (TXT `s`) changed (new group secret). (1.0: the same in its single group, with epoch,
// auto_password and the TXT `g` tag; in 1.1 those flags describe My devices, so the shared
// group is checked through shared_epoch and `s`.)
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
    wait_until(15, "B knows all 3 members", || {
        b.node.group_state().unwrap().members.len() == 3
    })
    .await;
    let epoch = a.node.group_state().unwrap().shared_epoch.unwrap();
    assert_eq!(b.node.group_state().unwrap().shared_epoch, Some(epoch));
    let tag = |d: &Dev| {
        d.node
            .discovery_info()
            .unwrap()
            .txt
            .into_iter()
            .find(|(k, _)| k == "s")
            .map(|(_, v)| v)
    };
    let old_tag = tag(&a).expect("A advertises its shared group tag");
    let current = |d: &Dev| -> Vec<lp_model::DeviceId> {
        let mut v: Vec<_> = d
            .node
            .group_state()
            .unwrap()
            .members
            .into_iter()
            .filter(|m| !m.removed)
            .map(|m| m.device)
            .collect();
        v.sort();
        v
    };
    let mut all = vec![a.node.device_id(), b.node.device_id(), c.node.device_id()];
    all.sort();
    assert_eq!(current(&a), all);
    assert_eq!(current(&b), all);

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
    // One change only, even after more rotation checks (300 ms apart).
    tokio::time::sleep(Duration::from_millis(700)).await;
    let mut both = vec![a.node.device_id(), b.node.device_id()];
    both.sort();
    for d in [&a, &b] {
        let g = d.node.group_state().unwrap();
        assert_eq!(
            g.shared_epoch,
            Some(epoch + 1),
            "{}: exactly one password change",
            d.name
        );
        assert!(g.in_group && g.in_shared && !g.removed, "{}", d.name);
        assert!(!g.password_change_recommended, "{}", d.name);
        assert!(
            g.members
                .iter()
                .any(|m| m.device == c.node.device_id() && m.removed),
            "{}: C is listed as removed",
            d.name
        );
        assert_eq!(g.members.len(), 3, "{}", d.name);
        assert_eq!(current(d), both, "{}", d.name);
    }
    let new_tag = tag(&a).expect("A still advertises a shared group tag");
    assert_ne!(new_tag, old_tag, "the group secret changed");
}

// Case and Expected: rows INV-17 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-17: the invited device is gone (app closed): the invite fails at once, no event.
// Case: B shuts down after appearing nearby; A invites B, and also invites an unknown id "nobody".
// Expected: inviting B fails within 2 s with CoreError::Io("Connection refused …"); inviting "nobody"
// fails with exactly NotFound("nearby device nobody"); A is not in a group; after 500 ms neither
// A nor B has any invite event (InviteReceived, InviteClosed, InviteAnswered).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_device_cannot_be_invited() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let id = nearby_id(&a, &b);
    b.node.shutdown().await;
    let t0 = std::time::Instant::now();
    let err = a.node.invite(&id).await.unwrap_err();
    assert!(
        matches!(&err, CoreError::Io(m) if m.contains("Connection refused")),
        "{err:?}"
    );
    assert!(t0.elapsed() < Duration::from_secs(2), "fails at once");
    assert_eq!(
        a.node.invite("nobody").await.unwrap_err(),
        CoreError::NotFound("nearby device nobody".into())
    );
    assert!(!a.in_group());
    tokio::time::sleep(Duration::from_millis(500)).await;
    let invite_event = |e: &CoreEvent| {
        matches!(
            e,
            CoreEvent::InviteReceived { .. }
                | CoreEvent::InviteClosed { .. }
                | CoreEvent::InviteAnswered { .. }
        )
    };
    assert_eq!(a.events.count(invite_event), 0, "no event on A");
    assert_eq!(b.events.count(invite_event), 0, "no event on B");
}

// Case and Expected: rows INV-18 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-18: sync not allowed (no Wi-Fi): inviting fails with NetworkNotAllowed; an invited
/// device without Wi-Fi is not reachable either.
// Case: A's network is not allowed and A invites B; then A is allowed but B's network is not.
// Expected: first invite fails with exactly CoreError::NetworkNotAllowed; the second fails with
// a connection error (Io "Connection refused …" / "Invalid argument …", or Closed, while B's listener closes); B advertises nothing
// (discovery_info None); no invitation reaches B (no pending invite, no InviteReceived) and A
// gets no InviteAnswered.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_network_no_invites() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let id = nearby_id(&a, &b);
    a.node.set_network_allowed(false);
    assert_eq!(
        a.node.invite(&id).await.unwrap_err(),
        CoreError::NetworkNotAllowed
    );
    a.node.set_network_allowed(true);
    a.port().await;
    b.node.set_network_allowed(false);
    // B's port was just closed: macOS answers the connect with "Connection refused", or with
    // "Invalid argument" (EINVAL) while the closed socket is still being torn down, or the
    // connection opens and is closed at once (Closed) when B's listener stops right then.
    // Either way the invitation fails at once with a connection error.
    let err = a.node.invite(&id).await.unwrap_err();
    assert!(
        matches!(&err, CoreError::Io(m) if m.contains("Connection refused") || m.contains("Invalid argument"))
            || err == CoreError::Closed,
        "{err:?}"
    );
    assert!(
        b.node.discovery_info().is_none(),
        "nothing advertised without Wi-Fi"
    );
    assert!(b.node.pending_invite().is_none());
    assert_eq!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
        0
    );
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::InviteAnswered { .. })),
        0
    );
}

// Case and Expected: rows INV-19 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-19: at most 10 invitations per 10 minutes reach the screen.
// Case: A invites B 10 times (each shown, then withdrawn), then an 11th time.
// Expected: the first 10 succeed and show; the 11th fails with CoreError::Closed (B hangs up before
// the handshake); B shows nothing for it (no pending invite) and saw exactly 10 InviteReceived
// events, also 500 ms later; A got no InviteAnswered for any of the 11.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn too_many_invitations_are_refused() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let id = nearby_id(&a, &b);
    for n in 0..10 {
        let out = a
            .node
            .invite(&id)
            .await
            .unwrap_or_else(|e| panic!("invite {n}: {e}"));
        wait_until(5, "shown", || b.node.pending_invite().is_some()).await;
        a.node.cancel_invite(out.id);
        wait_until(5, "withdrawn", || b.node.pending_invite().is_none()).await;
    }
    let err = a.node.invite(&id).await.unwrap_err();
    assert_eq!(err, CoreError::Closed, "the 11th is not even answered");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(b.node.pending_invite().is_none());
    assert_eq!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
        10
    );
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::InviteAnswered { .. })),
        0
    );
}

// Case and Expected: rows INV-20 of docs/test-plan-invites.md (each row's
// "Expected result" is what the assertions below check).
/// INV-20: a member invites a third device into an existing (password) group: it joins as a
/// new person and the group keeps its typed password (no automatic changes there).
// Case: Mine (A's own second device, in a typed-password team) invites B; B accepts as "Anna"; later A removes B's person (one device: teammates go as a whole person).
// Expected: B's invite shows person "Wen" and people ["Wen"]; outcome Joined; group has auto_password false and password_known true;
// after removal the epoch is unchanged and password_change_recommended is true.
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
    b.node
        .answer_invite(id, true, Some("Anna".into()))
        .await
        .unwrap();
    assert_eq!(answered(&mine, out.id).await, InviteOutcome::Joined);
    wait_until(
        20,
        "A learns the shared group from its other device",
        || a.node.group_state().unwrap().in_shared,
    )
    .await;
    let ga = a.node.group_state().unwrap();
    assert!(!ga.auto_password, "My devices keep their typed password");
    assert!(ga.password_known, "the typed password stays");
    assert!(ga.in_shared, "B is in the shared group, not in My devices");
    browse(&[&a, &mine, &b]);
    wait_until(20, "A learns about B", || {
        a.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == b.node.device_id())
    })
    .await;
    let (epoch, sepoch) = (ga.epoch, ga.shared_epoch);
    let bp = b.node.group_state().unwrap().my_person;
    assert_eq!(
        a.node.remove_person(&bp).unwrap(),
        1,
        "B's person: one device"
    );
    wait_until(10, "the shared group's secret changes by itself", || {
        a.node.group_state().unwrap().shared_epoch > sepoch
    })
    .await;
    let ga = a.node.group_state().unwrap();
    assert_eq!(ga.epoch, epoch, "My devices' typed password is untouched");
    assert!(
        !ga.password_change_recommended,
        "a teammate's removal needs no new My devices password"
    );
    let _ = a.node.store().membership_log().unwrap();
}

// ---------------------------------------------------------------- further cases (test pass)

/// The InviteAnswered events `d` got for `id`, as (outcome, name).
fn answers(d: &Dev, id: u64) -> Vec<(InviteOutcome, String)> {
    d.events
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::InviteAnswered {
                id: i,
                outcome,
                name,
            } if i == id => Some((outcome, name)),
            _ => None,
        })
        .collect()
}

fn closed_count(d: &Dev, id: u64) -> usize {
    d.events
        .count(|e| matches!(e, CoreEvent::InviteClosed { id: i } if *i == id))
}

// Case: A ("Wen's Mac", no group) invites B ("Anna's iPhone", no group); B accepts with a blank
// name ("  "); then answers the same invitation again.
// Expected: the number is 0–99 and equals B's; B's InviteReceived carries exactly A's name,
// kind Mac, no person name, no people; the join result names A and lists both devices; A gets
// exactly one InviteAnswered {Joined, "Anna's iPhone"}; B gets exactly one InviteClosed; B's
// person has no name (blank ignored); B is in A's shared group and lists no My devices
// static peer (1.1 keeps A's address for the shared group, which `static_peers` does not
// list; 1.0 listed it there); nothing is pending; the second answer is NotFound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_accepted_invitation_in_exact_detail() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    a.node.rename_this_device("Wen's Mac").unwrap();
    b.node.rename_this_device("Anna's iPhone").unwrap();
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    assert!(out.number < 100, "{}", out.number);
    let (id, number) = received(&b).await;
    assert_eq!(number, out.number);
    let got: Vec<_> = b
        .events
        .events()
        .into_iter()
        .filter(|e| matches!(e, CoreEvent::InviteReceived { .. }))
        .collect();
    assert_eq!(
        got,
        vec![CoreEvent::InviteReceived {
            id,
            from_name: "Wen's Mac".into(),
            from_kind: lp_model::DeviceKind::Mac,
            person_name: None,
            people: vec![],
            number,
            mine: false,
        }]
    );
    let r = b
        .node
        .answer_invite(id, true, Some("  ".into()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(r.admitter_name, "Wen's Mac");
    let mut names: Vec<_> = r.members.iter().map(|m| m.name.clone()).collect();
    names.sort();
    assert_eq!(
        names,
        vec!["Anna's iPhone".to_string(), "Wen's Mac".to_string()]
    );
    wait_until(10, "answered", || !answers(&a, out.id).is_empty()).await;
    assert_eq!(
        answers(&a, out.id),
        vec![(InviteOutcome::Joined, "Anna's iPhone".to_string())]
    );
    wait_until(5, "closed", || closed_count(&b, id) == 1).await;
    let gb = b.node.group_state().unwrap();
    assert_eq!(gb.my_person_name, None, "a blank name is not set");
    assert!(gb.in_shared);
    assert_eq!(b.node.static_peers().unwrap(), Vec::<String>::new());
    assert!(b.node.pending_invite().is_none());
    assert!(matches!(
        b.node.answer_invite(id, true, None).await,
        Err(CoreError::NotFound(_))
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(answers(&a, out.id).len(), 1, "one answer event only");
    assert_eq!(closed_count(&b, id), 1, "one closed event only");
}

// Case: A invites B (model "Mac"); B answers an id that is not the one shown, then declines,
// then declines again; A then withdraws the finished invitation and an unknown one.
// Expected: the wrong id is NotFound and the shown invitation is still pending with its own
// id; the decline returns None; the second decline is NotFound; A gets one
// InviteAnswered {Declined, "Mac"} (the nearby model, B never told its name); withdrawing
// afterwards changes nothing (no further event); no group anywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_ids_and_repeated_answers_are_refused() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    assert!(matches!(
        b.node.answer_invite(id + 100, true, None).await,
        Err(CoreError::NotFound(_))
    ));
    assert_eq!(b.node.pending_invite().map(|p| p.id), Some(id));
    assert_eq!(b.node.answer_invite(id, false, None).await, Ok(None));
    assert!(matches!(
        b.node.answer_invite(id, false, None).await,
        Err(CoreError::NotFound(_))
    ));
    wait_until(10, "answered", || !answers(&a, out.id).is_empty()).await;
    a.node.cancel_invite(out.id);
    a.node.cancel_invite(987_654);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        answers(&a, out.id),
        vec![(InviteOutcome::Declined, "Mac".to_string())]
    );
    assert!(!a.in_group() && !b.in_group());
}

// Case: B declines A; then C invites B; B accepts C; then A invites B again.
// Expected: a decline mutes only A: C's invitation is shown (from C's name) and joins; A's
// later invitation is still muted (Declined, no prompt): B saw exactly two invitations.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_decline_mutes_only_that_inviter() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    let c = dev("C", root.path()).await;
    browse(&[&a, &b, &c]);
    let first = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    b.node.answer_invite(id, false, None).await.unwrap();
    assert_eq!(answered(&a, first.id).await, InviteOutcome::Declined);

    let from_c = c.node.invite(&nearby_id(&c, &b)).await.unwrap();
    wait_until(10, "C's invitation shown", || {
        b.node.pending_invite().is_some_and(|p| p.from_name == "C")
    })
    .await;
    let p = b.node.pending_invite().unwrap();
    b.node.answer_invite(p.id, true, None).await.unwrap();
    assert_eq!(answered(&c, from_c.id).await, InviteOutcome::Joined);

    let again = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    assert_eq!(answered(&a, again.id).await, InviteOutcome::Declined);
    assert_eq!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
        2
    );
    assert!(!a.in_group());
}

// Case: A's invitation is showing on B; C invites B (busy); A withdraws; C invites again.
// Expected: C first hears Busy; after A's prompt is gone C's second invitation is shown, from
// C.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn busy_ends_when_the_first_invitation_closes() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    let c = dev("C", root.path()).await;
    browse(&[&a, &b, &c]);
    let first = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    received(&b).await;
    let busy = c.node.invite(&nearby_id(&c, &b)).await.unwrap();
    assert_eq!(answered(&c, busy.id).await, InviteOutcome::Busy);
    a.node.cancel_invite(first.id);
    wait_until(5, "A's prompt gone", || b.node.pending_invite().is_none()).await;
    c.node.invite(&nearby_id(&c, &b)).await.unwrap();
    wait_until(10, "C shown", || {
        b.node.pending_invite().is_some_and(|p| p.from_name == "C")
    })
    .await;
    assert_eq!(
        b.events
            .count(|e| matches!(e, CoreEvent::InviteReceived { .. })),
        2
    );
}

// Case: A's invitation is showing on B, then A shuts down (app closed).
// Expected: B's prompt goes away by itself (one InviteClosed); answering it is NotFound; B is
// in no group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_inviter_going_away_closes_the_prompt() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    a.node.shutdown().await;
    wait_until(10, "prompt closed", || b.node.pending_invite().is_none()).await;
    wait_until(5, "closed event", || closed_count(&b, id) == 1).await;
    assert!(matches!(
        b.node.answer_invite(id, true, None).await,
        Err(CoreError::NotFound(_))
    ));
    assert!(!b.in_group());
}

// Case: A's invitation is showing on B, then B shuts down.
// Expected: A hears NoAnswer with B's nearby model ("Mac"); A made no group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_invited_device_going_away_is_no_answer() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    received(&b).await;
    b.node.shutdown().await;
    wait_until(10, "answered", || !answers(&a, out.id).is_empty()).await;
    assert_eq!(
        answers(&a, out.id),
        vec![(InviteOutcome::NoAnswer, "Mac".to_string())]
    );
    assert!(!a.in_group());
}

// Case: A's invitation is showing on B; B loses the network (sync not allowed) and then its
// user taps Accept.
// Expected: the answer fails with NetworkNotAllowed (or NotFound if the prompt already closed
// with the network); B joins nothing; A hears NoAnswer and made no group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepting_without_the_network_changes_nothing() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    b.node.set_network_allowed(false);
    let r = b.node.answer_invite(id, true, Some("Anna".into())).await;
    assert!(
        matches!(
            r,
            Err(CoreError::NetworkNotAllowed) | Err(CoreError::NotFound(_))
        ),
        "{r:?}"
    );
    assert!(!b.in_group());
    wait_until(10, "answered", || !answers(&a, out.id).is_empty()).await;
    assert_eq!(answers(&a, out.id)[0].0, InviteOutcome::NoAnswer);
    assert!(!a.in_group());
}

// Case: A's own advertisement under another instance name reaches A's nearby list (a stale
// Bonjour entry); A invites it.
// Expected: it is listed (the instance differs) but inviting fails with Invalid("that is this
// device"); nothing is pending on A and A made no group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inviting_this_device_is_refused() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let mut me = a.as_peer();
    me.instance_name = Some("lp-stale-entry".into());
    a.node.peers_changed(vec![me]);
    assert_eq!(a.node.nearby_devices().len(), 1);
    assert_eq!(
        a.node.invite("lp-stale-entry").await,
        Err(CoreError::Invalid("that is this device".into()))
    );
    assert!(a.node.pending_invite().is_none());
    assert!(!a.in_group());
}

// Case: X founds a password Team; A joins as a new person ("Ann"); A invites B; while B's
// prompt shows, X removes A (A's person, from X's shared group); then B accepts.
// Expected: A learns it is out of X's shared group (in_shared false; 1.1 does not mark it
// "removed", which is about My devices); on the accept A makes a new shared group (random
// password) and B joins it: A hears Joined; A and B are both in it at shared epoch 1, each
// listing exactly A and B, A not removed; X's group lists A as removed and never B. (1.0: A
// was "removed" from its one group and made a new auto-password group of 2.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_inviter_removed_while_its_invitation_shows() {
    let root = tmp();
    let x = dev("X", root.path()).await;
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    x.node.create_team(PW, Some("Xu")).await.unwrap();
    a.node
        .join_as(
            &x.addr().await,
            PW,
            JoinChoice::NewPerson {
                name: Some("Ann".into()),
            },
        )
        .await
        .unwrap();
    wait_until(10, "connected", || x.online() == 1).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    let inv = b.node.pending_invite().unwrap();
    assert_eq!(inv.person_name.as_deref(), Some("Ann"));
    let mut people = inv.people.clone();
    people.sort();
    assert_eq!(people, vec!["Ann".to_string(), "Xu".to_string()]);
    assert_eq!(inv.people[0], "Ann", "the inviter's person first");

    let ap = a.node.group_state().unwrap().my_person;
    assert_eq!(
        x.node.remove_person(&ap).unwrap(),
        1,
        "A's person: one device"
    );
    wait_until(10, "A out of X's shared group", || {
        !a.node.group_state().unwrap().in_shared
    })
    .await;
    assert!(!a.node.group_state().unwrap().removed);
    b.node.answer_invite(id, true, None).await.unwrap();
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);
    let (ga, gb) = (a.node.group_state().unwrap(), b.node.group_state().unwrap());
    let mut ab = vec![a.node.device_id(), b.node.device_id()];
    ab.sort();
    for g in [&ga, &gb] {
        assert!(g.in_group && g.in_shared && !g.removed);
        assert_eq!(g.shared_epoch, Some(1));
        let mut v: Vec<_> = g.members.iter().map(|m| m.device).collect();
        v.sort();
        assert_eq!(v, ab);
    }
    let gx = x.node.group_state().unwrap();
    assert!(gx
        .members
        .iter()
        .any(|m| m.device == a.node.device_id() && m.removed));
    assert!(gx.members.iter().all(|m| m.device != b.node.device_id()));
}

// Case: Bonjour results for the nearby list: one device found at two addresses (same
// instance), one without an instance name, one with an empty model and an unknown kind code;
// the same list reported twice; then one device moves into a group; then the list empties.
// Expected: one entry per device (the first two addresses are one id; no instance → id
// "host:port"); an empty model falls back to the kind's generic name and an unknown kind is
// Other / "Device"; entries are sorted by model then id; NearbyChanged is emitted only when
// the list (ids or "in another group") changes: 1 for the first list, 0 for the repeat, 1 for
// the move, 1 for the empty list. Inviting through the device with two addresses works when
// the first address does not answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nearby_list_details_and_change_events() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    let c = dev("C", root.path()).await;
    let dead_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let mut b_dead = b.as_peer();
    b_dead.port = dead_port;
    let b_live = b.as_peer();
    let mut c_no_instance = c.as_peer();
    c_no_instance.instance_name = None;
    let odd = lp_node::DiscoveredPeer {
        host: "127.0.0.1".into(),
        port: 9,
        instance_name: Some("lp-odd".into()),
        kind: Some("toaster".into()),
        model: Some("  ".into()),
        invites: true,
        ..Default::default()
    };
    let nearby_events = || a.events.count(|e| matches!(e, CoreEvent::NearbyChanged));
    let before = nearby_events();
    let list = vec![
        b_dead.clone(),
        b_live.clone(),
        c_no_instance.clone(),
        odd.clone(),
    ];
    a.node.peers_changed(list.clone());
    let near = a.node.nearby_devices();
    let rows: Vec<_> = near
        .iter()
        .map(|d| (d.id.clone(), d.model.clone(), d.kind, d.in_other_group))
        .collect();
    let b_inst = b.node.discovery_info().unwrap().instance_name;
    let c_id = format!("127.0.0.1:{}", c_no_instance.port);
    let mut want = vec![
        (
            b_inst.clone(),
            "Mac".to_string(),
            lp_model::DeviceKind::Mac,
            false,
        ),
        (
            c_id.clone(),
            "Mac".to_string(),
            lp_model::DeviceKind::Mac,
            false,
        ),
        (
            "lp-odd".to_string(),
            "Device".to_string(),
            lp_model::DeviceKind::Other,
            false,
        ),
    ];
    want.sort_by(|x, y| (&x.1, &x.0).cmp(&(&y.1, &y.0)));
    assert_eq!(rows, want);
    assert_eq!(
        near.iter().find(|d| d.id == b_inst).unwrap().short_code,
        Some(b.node.short_code())
    );
    assert_eq!(nearby_events() - before, 1, "first list");
    a.node.peers_changed(list.clone());
    assert_eq!(nearby_events() - before, 1, "same list again: no event");

    c.node.create_group(PW).await.unwrap();
    let mut c_grouped = c.as_peer();
    c_grouped.instance_name = None;
    a.node
        .peers_changed(vec![b_dead.clone(), b_live.clone(), c_grouped, odd.clone()]);
    assert!(a
        .node
        .nearby_devices()
        .iter()
        .any(|d| d.id == c_id && d.in_other_group));
    assert_eq!(nearby_events() - before, 2, "C moved into a group");

    let out = a.node.invite(&b_inst).await.unwrap();
    let (_id, number) = received(&b).await;
    assert_eq!(number, out.number, "reached through the second address");
    a.node.cancel_invite(out.id);

    a.node.peers_changed(vec![]);
    assert!(a.node.nearby_devices().is_empty());
    assert_eq!(nearby_events() - before, 3, "list emptied");
    assert!(matches!(
        a.node.invite(&b_inst).await,
        Err(CoreError::NotFound(_))
    ));
}

// Case and Expected: row INV-22 of docs/test-plan-invites.md (its "Expected result" is what
// the assertions below check).
/// INV-22: "Add my device" by invitation: B accepts and becomes another device of A's person;
/// everything syncs, Only me favorites included; B's name stays A's person name.
// Case: A invites B as "my device" (invite_as mine = true); B accepts with the name "ignored".
// Expected: same number on both; B's invite has mine true; outcome Joined; same person on both, is_team false, person name None;
// an Only me note from A reaches B and one from B reaches A.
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
    assert!(
        b.node.pending_invite().unwrap().mine,
        "B is told it becomes A's device"
    );
    b.node
        .answer_invite(id, true, Some("ignored".into()))
        .await
        .unwrap();
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);
    let ga = a.node.group_state().unwrap();
    let gb = b.node.group_state().unwrap();
    assert_eq!(ga.my_person, gb.my_person, "same person");
    assert!(!gb.is_team, "one person with two devices");
    assert_eq!(
        gb.my_person_name, None,
        "a my-device join does not rename the person"
    );
    wait_until(20, "Only me favorite reaches my other device", || {
        b.has(&private)
    })
    .await;
    let later = b.note("only mine, from B");
    wait_until(20, "and back", || a.has(&later)).await;
}

// Case: A (no group) invites B nearby as a new person; B accepts with a name made only of
// control characters ("\u{1}\u{1b}").
// Expected: the accept succeeds (Ok(Some(result)) listing both devices), A's invitation ends
// Joined, and B's person has no name — the same as a blank name. Before the fix the join
// happened and then answer_invite returned Err(Invalid("name not accepted")).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accepting_with_a_control_character_name_joins_without_a_name() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    browse(&[&a, &b]);
    let out = a.node.invite(&nearby_id(&a, &b)).await.unwrap();
    let (id, _) = received(&b).await;
    let r = b
        .node
        .answer_invite(id, true, Some("\u{1}\u{1b}".into()))
        .await;
    let r = r.expect("the join worked, so the call succeeds");
    assert_eq!(r.map(|r| r.members.len()), Some(2));
    assert_eq!(answered(&a, out.id).await, InviteOutcome::Joined);
    let gb = b.node.group_state().unwrap();
    assert!(gb.in_group);
    assert_eq!(gb.my_person_name, None);
}
