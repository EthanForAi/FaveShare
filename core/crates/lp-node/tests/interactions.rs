//! Interactions between features: nearby invites × Teams × password and code joins ×
//! removal and leaving; clipboard sharing × Teams × invites × leaving × removal; leaving
//! while transfers and invitations are in flight; long CJK / emoji names through invites and
//! device lists. Real TCP on loopback, Noise, SPAKE2 and SQLite.

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, DeviceId, FavoriteKind, InviteOutcome, RecordId, SyncStore};
use lp_node::{JoinChoice, Profile, Tuning};
use lp_store::NewClip;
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
    let d = Dev::start_with(name, &root.join(name), Profile::Desktop, fast()).await;
    d.port().await;
    d
}

fn copy(d: &Dev, text: &str) {
    d.node
        .store()
        .record_clip(NewClip::text(text))
        .unwrap()
        .expect("recorded");
}

fn has_text(d: &Dev, t: &str) -> bool {
    d.node
        .store()
        .history()
        .list("", 0, 1000)
        .unwrap()
        .iter()
        .any(|c| c.text == t)
}

fn team_note(d: &Dev, body: &str) -> RecordId {
    let s = d.node.store();
    let c = s.create_collection(&format!("Team {body}"), None).unwrap();
    s.set_collection_team(&c, true).unwrap();
    s.create_text(FavoriteKind::Text, None, body, Some(c))
        .unwrap()
}

fn member(d: &Dev, of: &Dev) -> Option<lp_node::MemberInfo> {
    d.node
        .group_state()
        .unwrap()
        .members
        .into_iter()
        .find(|m| m.device == of.node.device_id())
}

// ---------------------------------------------------------------- invites × Teams × clipboard

// Case: my Mac founds a password Team ("Wen") and my iPhone joins with "Add my device"; the Mac
// copies "before the invite", keeps an Only me note and a Team note; my iPhone invites Anna's
// device (nearby) and she accepts as "Anna"; then the Mac copies "after the invite" and makes
// another Team note (barrier).
// Expected: the invitation is Joined; Anna is a new person; she receives both Team notes but
// not the Only me note and neither copied text (before or after the invite); my iPhone has
// both texts from my Mac.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clips_and_only_me_never_reach_a_teammate_invited_a_moment_ago() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let phone = dev("Phone", root.path()).await;
    let anna = dev("Anna", root.path()).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "mine connected", || mac.online() == 1).await;
    copy(&mac, "before the invite");
    let private = mac.note("only mine");
    let shared = team_note(&mac, "team before");
    wait_until(10, "phone up to date", || {
        phone.has(&shared) && has_text(&phone, "before the invite")
    })
    .await;

    browse_all(&[&mac, &phone, &anna]);
    assert_eq!(
        invite_and_accept(&phone, &anna, Some("Anna")).await,
        InviteOutcome::Joined
    );
    let ga = anna.node.group_state().unwrap();
    assert!(ga.is_team && ga.my_person == anna.node.device_id());
    assert_eq!(ga.my_person_name.as_deref(), Some("Anna"));
    copy(&mac, "after the invite");
    let later = team_note(&mac, "team after");
    wait_until(20, "Team notes reach Anna", || {
        anna.has(&shared) && anna.has(&later)
    })
    .await;
    wait_until(10, "texts on my phone", || {
        has_text(&phone, "after the invite")
    })
    .await;
    assert!(!anna.has(&private), "Only me stays mine");
    assert!(!has_text(&anna, "before the invite"));
    assert!(!has_text(&anna, "after the invite"));
}

// Case: my Mac and my iPhone (password join, same person); the iPhone leaves the group; my Mac
// then invites the iPhone through the nearby list as a new person (`invite`, mine = false) and
// it accepts; the Mac copies a text and makes an Only me note and a Team note.
// Expected: a new-person invite makes the iPhone a separate person (its person id is its own,
// is_team true), so it gets the Team note but neither the Only me note nor the copied text.
// (The "Add my device" invitation, mine = true, is the way to link it back: see
// `my_device_invitation_shares_clips_and_only_me_until_it_leaves_or_is_removed`.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_device_invited_nearby_after_leaving_becomes_another_person_without_my_clips() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let phone = dev("Phone", root.path()).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;
    phone.node.leave_group().await.unwrap();
    wait_until(10, "Mac sees it leave", || {
        member(&mac, &phone).is_some_and(|m| m.removed)
    })
    .await;

    browse_all(&[&mac, &phone]);
    assert_eq!(
        invite_and_accept(&mac, &phone, None).await,
        InviteOutcome::Joined
    );
    let gp = phone.node.group_state().unwrap();
    assert_eq!(gp.my_person, phone.node.device_id(), "a new person");
    assert!(gp.is_team);
    copy(&mac, "Wen's clip");
    let private = mac.note("Wen only");
    let shared = team_note(&mac, "for everyone");
    wait_until(20, "Team note arrives", || phone.has(&shared)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!phone.has(&private));
    assert!(!has_text(&phone, "Wen's clip"));
}

// Case: my Mac, iPhone and iPad (all mine); the iPhone leaves; the Mac copies "while out" and
// makes a note (barrier to the iPad); the iPhone joins again with an "Add my device" invite
// code; the Mac copies "after rejoining". Then the Mac removes the iPad and copies "after the
// removal" (barrier: note to the iPhone).
// Expected: while out, the iPhone gets nothing and the iPad gets "while out"; after rejoining
// as my device the iPhone gets "after rejoining" and also "while out" (the new session offers
// the last 24 h again); the removed iPad never gets "after the removal".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clips_stop_for_a_device_that_left_or_was_removed_and_resume_after_a_code_rejoin() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let phone = dev("Phone", root.path()).await;
    let ipad = dev("iPad", root.path()).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    ipad.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 2).await;

    phone.node.leave_group().await.unwrap();
    copy(&mac, "while out");
    let n1 = mac.note("barrier 1");
    wait_until(10, "iPad", || ipad.has(&n1) && has_text(&ipad, "while out")).await;
    assert!(!has_text(&phone, "while out"), "left: nothing arrives");

    let code = mac.node.new_invite(true).unwrap().code;
    phone
        .node
        .join_with_invite(&mac.addr().await, &code, None)
        .await
        .unwrap();
    assert_eq!(
        phone.node.group_state().unwrap().my_person,
        mac.node.group_state().unwrap().my_person
    );
    copy(&mac, "after rejoining");
    wait_until(15, "both texts on the phone", || {
        has_text(&phone, "after rejoining") && has_text(&phone, "while out")
    })
    .await;

    mac.node.remove_member(&ipad.node.device_id()).unwrap();
    wait_until(10, "iPad removed", || {
        ipad.node.group_state().unwrap().removed
    })
    .await;
    copy(&mac, "after the removal");
    let n2 = mac.note("barrier 2");
    wait_until(10, "phone", || {
        phone.has(&n2) && has_text(&phone, "after the removal")
    })
    .await;
    assert!(!has_text(&ipad, "after the removal"));
}

// ---------------------------------------------------------------- invites × joins × removal

// Case: A and B form a group by a nearby invite (random password); C tries to join through A
// with a guessed password, then with an "Add my device" code (password join) and then with an
// invite code alone.
// Expected: the guessed password is WrongPassword; the password join with a code is
// WrongPassword too (nobody knows the password); the invite code alone works: C becomes A's
// device (same person), in A's My devices made for the code with a random password
// (auto_password, password not known); since 1.1 the join itself lists A and C (My devices)
// and the shared group with B reaches C right after over My devices: C is then in it and
// lists exactly A, B and C. (1.0 had one group of 3 at once.) Right after the join C lists
// exactly A and C, or exactly A, B and C if the shared group has already arrived (in_shared).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn code_joins_into_a_group_made_by_a_nearby_invite() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = dev("B", root.path()).await;
    let c = dev("C", root.path()).await;
    browse_all(&[&a, &b]);
    assert_eq!(invite_and_accept(&a, &b, None).await, InviteOutcome::Joined);
    let addr = a.addr().await;
    assert_eq!(c.node.join(&addr, PW).await, Err(CoreError::WrongPassword));
    let code = a.node.new_device_code().unwrap();
    assert_eq!(
        c.node
            .join_as(&addr, PW, JoinChoice::MyDevice { code })
            .await
            .map(|_| ()),
        Err(CoreError::WrongPassword)
    );
    let code = a.node.new_invite(true).unwrap().code;
    c.node.join_with_invite(&addr, &code, None).await.unwrap();
    let gc = c.node.group_state().unwrap();
    assert!(gc.auto_password && !gc.password_known);
    assert_eq!(gc.my_person, a.node.group_state().unwrap().my_person);
    let mut ac = vec![a.node.device_id(), c.node.device_id()];
    ac.sort();
    let ids = |d: &Dev| {
        let mut v: Vec<_> = d
            .node
            .group_state()
            .unwrap()
            .members
            .iter()
            .map(|m| m.device)
            .collect();
        v.sort();
        v
    };
    let mut abc = vec![a.node.device_id(), b.node.device_id(), c.node.device_id()];
    abc.sort();
    // One snapshot: the shared group may already have come over My devices (it follows the
    // join at once; on a loaded machine the join's own reply can be the later of the two).
    let snap = c.node.group_state().unwrap();
    let mut listed: Vec<_> = snap.members.iter().map(|m| m.device).collect();
    listed.sort();
    assert_eq!(listed, if snap.in_shared { abc.clone() } else { ac });
    wait_until(10, "C gets the shared group", || {
        c.node.group_state().unwrap().in_shared
    })
    .await;
    wait_until(10, "C lists B", || ids(&c) == abc).await;
    assert!(c
        .node
        .group_state()
        .unwrap()
        .members
        .iter()
        .all(|m| !m.removed));
}

// Case: B is in a password group with its Mac; A invites B; while the prompt shows B leaves
// its group by itself; then B accepts.
// Expected: B joins A's group (Joined); B's Mac sees B removed exactly once (one removal
// entry, the leave); B lists A, not its Mac.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_while_an_invitation_shows_then_accepting() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b_mac = dev("BMac", root.path()).await;
    let b = dev("B", root.path()).await;
    b_mac.node.create_team(PW, Some("Bob")).await.unwrap();
    b.join_mine(&b_mac, PW).await.unwrap();
    wait_until(10, "connected", || b_mac.online() == 1).await;
    browse_all(&[&a, &b]);
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite(&inst).await.unwrap();
    wait_until(10, "shown", || b.node.pending_invite().is_some()).await;
    b.node.leave_group().await.unwrap();
    let p = b
        .node
        .pending_invite()
        .expect("still showing after leaving");
    b.node.answer_invite(p.id, true, None).await.unwrap();
    assert_eq!(invite_answer(&a, out.id).await.0, InviteOutcome::Joined);
    wait_until(10, "B's Mac sees B leave", || {
        member(&b_mac, &b).is_some_and(|m| m.removed)
    })
    .await;
    let removals = b_mac
        .node
        .store()
        .membership_log()
        .unwrap()
        .iter()
        .filter(|e| matches!(e.op, lp_model::MemberOp::Remove { device } if device == b.node.device_id()))
        .count();
    assert_eq!(removals, 1);
    assert!(member(&b, &a).is_some() && member(&b, &b_mac).is_none());
}

// Case: A is a teammate in X's password Team; A invites B; while B's prompt shows A leaves
// X's group; then B accepts.
// Expected: A, now in no group, makes a new shared group with a random password and B joins
// it (Joined); A and B: in that shared group at shared epoch 1, A listing exactly A and B; X
// lists A as removed and never B. (1.0 checked auto_password, which in 1.1 describes My
// devices: A has none.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_inviter_leaving_its_group_while_its_invitation_shows() {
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
    browse_all(&[&a, &b]);
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite(&inst).await.unwrap();
    wait_until(10, "shown", || b.node.pending_invite().is_some()).await;
    a.node.leave_group().await.unwrap();
    assert!(!a.in_group());
    let p = b.node.pending_invite().unwrap();
    b.node.answer_invite(p.id, true, None).await.unwrap();
    assert_eq!(invite_answer(&a, out.id).await.0, InviteOutcome::Joined);
    let ga = a.node.group_state().unwrap();
    assert!(ga.in_group && ga.in_shared && !ga.auto_password);
    assert_eq!(ga.shared_epoch, Some(1));
    let mut v: Vec<_> = ga.members.iter().map(|m| m.device).collect();
    v.sort();
    let mut ab = vec![a.node.device_id(), b.node.device_id()];
    ab.sort();
    assert_eq!(v, ab);
    assert!(b.node.group_state().unwrap().in_shared);
    wait_until(10, "X sees A leave", || {
        member(&x, &a).is_some_and(|m| m.removed)
    })
    .await;
    assert!(member(&x, &b).is_none());
}

// Case: A invites B; while B's prompt shows, B is removed from its own password group by its
// Mac; then B accepts.
// Expected: B joins A's group (Joined); it is no longer "removed"; it is not a member of its
// old group (the old group shows it removed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_from_its_group_while_an_invitation_shows_then_accepting() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b_mac = dev("BMac", root.path()).await;
    let b = dev("B", root.path()).await;
    b_mac.node.create_team(PW, Some("Bob")).await.unwrap();
    b.join_mine(&b_mac, PW).await.unwrap();
    wait_until(10, "connected", || b_mac.online() == 1).await;
    browse_all(&[&a, &b]);
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite(&inst).await.unwrap();
    wait_until(10, "shown", || b.node.pending_invite().is_some()).await;
    b_mac.node.remove_member(&b.node.device_id()).unwrap();
    wait_until(10, "B removed", || b.node.group_state().unwrap().removed).await;
    let p = b
        .node
        .pending_invite()
        .expect("removal does not close the prompt");
    b.node.answer_invite(p.id, true, None).await.unwrap();
    assert_eq!(invite_answer(&a, out.id).await.0, InviteOutcome::Joined);
    let gb = b.node.group_state().unwrap();
    assert!(gb.in_group && !gb.removed);
    assert!(member(&b, &a).is_some() && member(&b, &b_mac).is_none());
    assert!(member(&b_mac, &b).is_some_and(|m| m.removed));
}

// ---------------------------------------------------------------- leaving × transfers

// Case: my Mac saves a 6 MB file; my iPhone (same person) starts downloading it; as soon as
// the first incoming progress event arrives the iPhone leaves the group.
// Expected: leave_group returns Ok within 5 s; the iPhone is in no group (not removed); the
// Mac sees it removed; the iPhone's library still lists the favorite; no incoming transfer
// progress arrives on the iPhone after leaving (checked for 1 s).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_while_a_file_downloads_ends_cleanly() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let phone = dev("Phone", root.path()).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;
    let file = root.path().join("big.bin");
    std::fs::write(&file, bytes(11, 6 * 1024 * 1024)).unwrap();
    let saved = mac.node.store().import_file(&file, None, None).unwrap();
    let incoming = |d: &Dev| {
        d.events
            .count(|e| matches!(e, CoreEvent::TransferProgress { incoming: true, .. }))
    };
    wait_until(15, "download started", || incoming(&phone) > 0).await;
    let left = tokio::time::timeout(Duration::from_secs(5), phone.node.leave_group()).await;
    assert_eq!(left.expect("within 5 s"), Ok(()));
    let g = phone.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed);
    wait_until(10, "Mac sees it leave", || {
        member(&mac, &phone).is_some_and(|m| m.removed)
    })
    .await;
    assert!(phone.has(&saved.favorite_id), "the library stays");
    tokio::time::sleep(Duration::from_millis(200)).await;
    let n = incoming(&phone);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(incoming(&phone), n, "no transfer after leaving");
}

// ---------------------------------------------------------------- names × invites × lists

// Case: A is renamed to 64 × "家" (192 bytes); B starts with a configured name of 70 × "😀"
// (280 bytes, never renamed); A invites B; B accepts with the person name 40 × "安娜";
// both device lists are read.
// Expected: A's stored name is cut to the 128-byte cap at a character boundary (42 × "家");
// B's own name is cut the same way when it starts (32 × "😀", 128 bytes: this_name); B's
// prompt shows A's name; A's answer names B as 32 × "😀"; both devices list both members with
// exactly those names (B too lists itself under the cut name); B's person name is 42 characters of "安娜…" (128 −
// 2 bytes cut at a boundary: 126 bytes) and A sees the same person name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn long_cjk_and_emoji_names_through_an_invite_and_both_device_lists() {
    let root = tmp();
    let a = dev("A", root.path()).await;
    let b = Dev::start_with(
        &"😀".repeat(70),
        &root.path().join("B"),
        Profile::Desktop,
        fast(),
    )
    .await;
    b.port().await;
    a.node.rename_this_device(&"家".repeat(64)).unwrap();
    let a_name = "家".repeat(42);
    let b_name = "😀".repeat(32);
    let person: String = "安娜".repeat(21);
    assert_eq!((a_name.len(), b_name.len(), person.len()), (126, 128, 126));
    assert_eq!(a.node.group_state().unwrap().this_name, a_name);
    assert_eq!(b.node.group_state().unwrap().this_name, b_name);

    browse_all(&[&a, &b]);
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite(&inst).await.unwrap();
    wait_until(10, "shown", || b.node.pending_invite().is_some()).await;
    let p = b.node.pending_invite().unwrap();
    assert_eq!(p.from_name, a_name);
    b.node
        .answer_invite(p.id, true, Some("安娜".repeat(40)))
        .await
        .unwrap();
    assert_eq!(
        invite_answer(&a, out.id).await,
        (InviteOutcome::Joined, b_name.clone())
    );
    for d in [&a, &b] {
        let mut names: Vec<_> = d
            .node
            .group_state()
            .unwrap()
            .members
            .iter()
            .map(|m| m.name.clone())
            .collect();
        names.sort();
        let mut want = vec![a_name.clone(), b_name.clone()];
        want.sort();
        assert_eq!(names, want, "{}", d.name);
    }
    assert_eq!(
        b.node.group_state().unwrap().my_person_name.as_deref(),
        Some(person.as_str())
    );
    let b_id: DeviceId = b.node.device_id();
    wait_until(10, "A sees B's person name", || {
        a.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == b_id && m.person_name.as_deref() == Some(person.as_str()))
    })
    .await;
}

// Case: the inviter was started with a configured name of 70 × "😀" and never renamed (so
// its stored name was never cut); it invites B.
// Expected: B's prompt shows the name cut like every other device name (32 × "😀", 128 bytes),
// the same name B's device list shows for it after joining.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unrenamed_long_inviter_name_is_cut_like_in_the_device_list() {
    let root = tmp();
    let a = Dev::start_with(
        &"😀".repeat(70),
        &root.path().join("A"),
        Profile::Desktop,
        fast(),
    )
    .await;
    a.port().await;
    let b = dev("B", root.path()).await;
    browse_all(&[&a, &b]);
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite(&inst).await.unwrap();
    wait_until(10, "shown", || b.node.pending_invite().is_some()).await;
    let p = b.node.pending_invite().unwrap();
    b.node.answer_invite(p.id, true, None).await.unwrap();
    assert_eq!(invite_answer(&a, out.id).await.0, InviteOutcome::Joined);
    let listed = member(&b, &a).unwrap().name;
    assert_eq!(listed, "😀".repeat(32));
    assert_eq!(p.from_name, listed, "prompt and device list agree");
}

// ---------------------------------------------------------------- background × invites

// Case: an iPhone (phone profile) in the background after its grace period: a Mac invites it;
// it tries to invite the Mac.
// Expected: the iPhone advertises nothing and cannot be reached (the invite fails); inviting
// from it is NetworkNotAllowed; nothing is pending on it; no group anywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_in_the_background_cannot_be_invited_or_invite() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let phone = Dev::start_with("Phone", &root.path().join("Phone"), Profile::Phone, fast()).await;
    phone.node.set_foreground(true);
    phone.port().await;
    browse_all(&[&mac, &phone]);
    let inst = phone.node.discovery_info().unwrap().instance_name;
    let mac_inst = mac.node.discovery_info().unwrap().instance_name;
    phone.node.set_foreground(false);
    wait_until(10, "advert withdrawn", || {
        phone.node.discovery_info().is_none()
    })
    .await;
    assert!(mac.node.invite(&inst).await.is_err());
    assert_eq!(
        phone.node.invite(&mac_inst).await,
        Err(CoreError::NetworkNotAllowed)
    );
    assert!(phone.node.pending_invite().is_none());
    assert!(!mac.in_group() && !phone.in_group());
}

// ---------------------------------------------------------------- "Add my device" invitations

// Case: my Mac (no group) keeps an Only me note, then invites my iPhone as my device
// (invite_as, mine = true) and the iPhone accepts; the Mac copies "linked clip"; the iPhone
// makes an Only me note; then the iPhone leaves and the Mac copies "after leaving"; the
// iPhone is invited as my device again and the Mac removes it; the Mac copies "after removal".
// Expected: one person, two devices (same person id, not a Team); the Only me note reaches the
// iPhone and the iPhone's reaches the Mac; "linked clip" reaches the iPhone; after leaving
// nothing more arrives; the second my-device invitation links it again (same person); after
// the removal "after removal" never reaches it (barriers: none possible, so checked after a
// 1 s wait with the Mac's sessions at 0).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_device_invitation_shares_clips_and_only_me_until_it_leaves_or_is_removed() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let phone = dev("Phone", root.path()).await;
    let private = mac.note("Wen only, before linking");
    browse_all(&[&mac, &phone]);
    let inst = phone.node.discovery_info().unwrap().instance_name;
    let out = mac.node.invite_as(&inst, true).await.unwrap();
    wait_until(10, "shown", || phone.node.pending_invite().is_some()).await;
    let p = phone.node.pending_invite().unwrap();
    assert!(p.mine);
    phone.node.answer_invite(p.id, true, None).await.unwrap();
    assert_eq!(invite_answer(&mac, out.id).await.0, InviteOutcome::Joined);
    let (gm, gp) = (
        mac.node.group_state().unwrap(),
        phone.node.group_state().unwrap(),
    );
    assert_eq!(gm.my_person, gp.my_person);
    assert!(!gp.is_team && gp.auto_password);
    wait_until(20, "Only me reaches my phone", || phone.has(&private)).await;
    let back = phone.note("from my phone, Only me");
    wait_until(20, "and back", || mac.has(&back)).await;
    copy(&mac, "linked clip");
    wait_until(10, "clip on my phone", || has_text(&phone, "linked clip")).await;

    phone.node.leave_group().await.unwrap();
    wait_until(10, "Mac sees it leave", || {
        member(&mac, &phone).is_some_and(|m| m.removed)
    })
    .await;
    copy(&mac, "after leaving");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!has_text(&phone, "after leaving"));

    browse_all(&[&mac, &phone]);
    assert_eq!(
        {
            let out = mac.node.invite_as(&inst, true).await.unwrap();
            wait_until(10, "shown again", || phone.node.pending_invite().is_some()).await;
            let p = phone.node.pending_invite().unwrap();
            phone.node.answer_invite(p.id, true, None).await.unwrap();
            invite_answer(&mac, out.id).await.0
        },
        InviteOutcome::Joined
    );
    assert_eq!(
        phone.node.group_state().unwrap().my_person,
        mac.node.group_state().unwrap().my_person
    );
    mac.node.remove_member(&phone.node.device_id()).unwrap();
    wait_until(10, "removed", || phone.node.group_state().unwrap().removed).await;
    wait_until(10, "no session", || mac.online() == 0).await;
    copy(&mac, "after removal");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!has_text(&phone, "after removal"));
}

// Case: my Mac invites Anna's device as a new person and she accepts; the Mac then invites the
// same device as "my device" (stale nearby list); a third device's new-person invitation is
// showing on a fourth device when my Mac sends that fourth device an "Add my device" one.
// Expected: since 1.1 she is in my shared group but not in My devices, so the "my device"
// invitation is not AlreadyMember (1.0: one group, AlreadyMember): her device shows it as an
// "Add my device" prompt (mine = true, from "Mac"); she declines it → Declined; nothing
// changes: she stays her own person "Anna", still in my shared group, and still lacks my Only
// me note. One invitation at a time: the my-device invitation to the busy device is Busy and
// its prompt still shows the first (mine = false).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_my_device_invitation_right_after_a_new_person_one() {
    let root = tmp();
    let mac = dev("Mac", root.path()).await;
    let anna = dev("Anna", root.path()).await;
    let other = dev("Other", root.path()).await;
    let busy = dev("Busy", root.path()).await;
    let private = mac.note("Wen only");
    browse_all(&[&mac, &anna, &other, &busy]);
    assert_eq!(
        invite_and_accept(&mac, &anna, Some("Anna")).await,
        InviteOutcome::Joined
    );
    let inst = anna.node.discovery_info().unwrap().instance_name;
    let again = mac.node.invite_as(&inst, true).await.unwrap();
    wait_until(10, "shown", || anna.node.pending_invite().is_some()).await;
    let p = anna.node.pending_invite().unwrap();
    assert!(p.mine && p.from_name == "Mac", "{p:?}");
    anna.node.answer_invite(p.id, false, None).await.unwrap();
    assert_eq!(
        invite_answer(&mac, again.id).await.0,
        InviteOutcome::Declined
    );
    let ga = anna.node.group_state().unwrap();
    assert_eq!(ga.my_person, anna.node.device_id());
    assert_eq!(ga.my_person_name.as_deref(), Some("Anna"));
    assert!(ga.in_shared);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!anna.has(&private));

    let busy_inst = busy.node.discovery_info().unwrap().instance_name;
    other.node.invite(&busy_inst).await.unwrap();
    wait_until(10, "first shown", || busy.node.pending_invite().is_some()).await;
    let mine = mac.node.invite_as(&busy_inst, true).await.unwrap();
    assert_eq!(invite_answer(&mac, mine.id).await.0, InviteOutcome::Busy);
    let p = busy.node.pending_invite().unwrap();
    assert!(!p.mine && p.from_name == "Other");
}

// Case: X founds a password Team ("Xu"); A joins as a new person "Ann" and keeps an Only me
// note; A invites B as its device (mine = true); B accepts with the name "Bob".
// Expected: B's prompt says mine, names Ann's person and lists Ann first; after Joined B is
// Ann's device (same person, name stays "Ann", not "Bob"). Since 1.1 B joins Ann's My devices,
// which A made for this invitation with a random password (auto_password, B does not know it;
// 1.0 put B in X's password Team, not auto), and X's shared group (a team) reaches B over My
// devices; X lists B under Ann's person; B gets Ann's Only me note; X never does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn my_device_invitation_into_a_team_group() {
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
    let private = a.note("Ann only");
    browse_all(&[&a, &b]);
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite_as(&inst, true).await.unwrap();
    wait_until(10, "shown", || b.node.pending_invite().is_some()).await;
    let p = b.node.pending_invite().unwrap();
    assert!(p.mine);
    assert_eq!(p.person_name.as_deref(), Some("Ann"));
    assert_eq!(p.people.first().map(String::as_str), Some("Ann"));
    b.node
        .answer_invite(p.id, true, Some("Bob".into()))
        .await
        .unwrap();
    assert_eq!(invite_answer(&a, out.id).await.0, InviteOutcome::Joined);
    let (ga, gb) = (a.node.group_state().unwrap(), b.node.group_state().unwrap());
    assert_eq!(gb.my_person, ga.my_person);
    assert_eq!(gb.my_person_name.as_deref(), Some("Ann"));
    assert!(gb.auto_password && !gb.password_known);
    wait_until(20, "X's shared group reaches B", || {
        let g = b.node.group_state().unwrap();
        g.in_shared && g.is_team
    })
    .await;
    wait_until(20, "Ann's Only me on her new device", || b.has(&private)).await;
    wait_until(20, "X lists B under Ann", || {
        member(&x, &b).is_some_and(|m| m.person == ga.my_person)
    })
    .await;
    assert!(!x.has(&private));
}

// Case: X removes A (a new person in X's shared group, one device) from X's password Team —
// as a whole person: removing A's device alone is refused (Invalid) since 28 Nov 2026; A then
// invites B as its device.
// Expected: since 1.1 being removed from a shared group is not "this device was removed"
// (that is about My devices; 1.0 showed the start screen: in_group true, removed true, phase
// RemovedFromGroup, one RemovedFromGroup event): A simply forgets the shared group — in no
// group, not removed, not in_shared, phase NoGroup, no RemovedFromGroup event. It can still
// invite, and the prompt names no person and no people: B joins as A's device in a new
// auto-password My devices of 2 (one person), A not removed; X is not involved (it still lists
// A removed and never B).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_invites_its_own_new_device() {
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
    // Teammates are removed as a whole person (A is a person of one device).
    let ann = a.node.group_state().unwrap().my_person;
    assert!(matches!(
        x.node.remove_member(&a.node.device_id()),
        Err(lp_model::CoreError::Invalid(_))
    ));
    assert_eq!(x.node.remove_person(&ann).unwrap(), 1);
    wait_until(10, "A out of X's shared group", || {
        !a.node.group_state().unwrap().in_shared
    })
    .await;
    let g = a.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed && !g.in_shared);
    assert_eq!(
        a.node.sync_status().unwrap().phase,
        lp_node::SyncPhase::NoGroup
    );
    assert_eq!(
        a.events.count(|e| matches!(e, CoreEvent::RemovedFromGroup)),
        0
    );

    browse_all(&[&a, &b]);
    let inst = b.node.discovery_info().unwrap().instance_name;
    let out = a.node.invite_as(&inst, true).await.unwrap();
    wait_until(10, "shown", || b.node.pending_invite().is_some()).await;
    let p = b.node.pending_invite().unwrap();
    assert!(p.mine);
    assert_eq!(
        (p.person_name.clone(), p.people.clone()),
        (None, vec![]),
        "no group: none shown"
    );
    b.node.answer_invite(p.id, true, None).await.unwrap();
    assert_eq!(invite_answer(&a, out.id).await.0, InviteOutcome::Joined);
    let (ga, gb) = (a.node.group_state().unwrap(), b.node.group_state().unwrap());
    assert!(ga.in_group && !ga.removed && ga.auto_password);
    assert_eq!(ga.members.len(), 2);
    assert_eq!(ga.my_person, gb.my_person);
    assert!(member(&x, &a).is_some_and(|m| m.removed));
    assert!(member(&x, &b).is_none());
}
