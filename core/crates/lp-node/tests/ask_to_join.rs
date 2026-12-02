//! "Ask to join" end to end (owner's decision, 28 November 2026): a new device asks a nearby
//! device that is in a group to let its person join that device's shared group; the member's
//! user accepts or declines. Real TCP on loopback, real Noise, real SQLite.
//!
//! Names: M is the member asked (its person "Wen" unless said otherwise), J the asking device
//! (its person "Jo" / typed name "Anna"), T a teammate of M, K a second asker.

mod common;

use common::*;
use lp_crypto::{DeviceIdentity, JoinRequest, JoinRequestAnswer, JoinRequestChannel};
use lp_model::{CoreError, CoreEvent, DeviceId, DeviceKind, FrameSender, InviteOutcome, SyncStore};
use lp_node::{IncomingJoinRequest, MemberInfo, Profile, Tuning};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn fast() -> Tuning {
    let mut t = tuning();
    t.invite_answer_timeout = Duration::from_secs(5);
    t.rotation_check_interval = Duration::from_millis(300);
    t
}

async fn mac(name: &str, root: &std::path::Path) -> Dev {
    let d = Dev::start_with(name, &root.join(name), Profile::Desktop, fast()).await;
    d.port().await;
    d
}

async fn phone(name: &str, root: &std::path::Path) -> Dev {
    let d = Dev::start_with(name, &root.join(name), Profile::Phone, fast()).await;
    d.port().await;
    d
}

fn inst(d: &Dev) -> String {
    d.node.discovery_info().expect("advertising").instance_name
}

fn txt(d: &Dev, key: &str) -> Option<String> {
    d.node
        .discovery_info()?
        .txt
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Whether `d` advertises `j=1` right now (`None`: it advertises nothing at all).
fn takes(d: &Dev) -> Option<bool> {
    d.node.discovery_info()?;
    Some(txt(d, "j").as_deref() == Some("1"))
}

/// Keep telling every device about the others while waiting for `cond`.
async fn settle(secs: u64, what: &str, devs: &[&Dev], mut cond: impl FnMut() -> bool) {
    let start = Instant::now();
    let mut last = start - Duration::from_secs(1);
    loop {
        if last.elapsed() >= Duration::from_millis(250) {
            browse_all(devs);
            last = Instant::now();
        }
        if cond() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(secs),
            "timed out after {secs} s waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// The request shown on `d` (waits for it).
async fn shown(d: &Dev) -> IncomingJoinRequest {
    wait_until(10, "request shown", || {
        d.node.pending_join_request().is_some()
    })
    .await;
    d.node.pending_join_request().unwrap()
}

fn received(d: &Dev) -> usize {
    d.events
        .count(|e| matches!(e, CoreEvent::JoinRequestReceived { .. }))
}

fn closed(d: &Dev, id: u64) -> usize {
    d.events
        .count(|e| matches!(e, CoreEvent::JoinRequestClosed { id: i } if *i == id))
}

fn answers(d: &Dev, id: u64) -> Vec<InviteOutcome> {
    d.events
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::JoinRequestAnswered { id: i, outcome } if i == id => Some(outcome),
            _ => None,
        })
        .collect()
}

/// The asker's answer for `id` (waits for it; exactly one).
async fn answered(d: &Dev, id: u64) -> InviteOutcome {
    wait_until(20, "request answered", || !answers(d, id).is_empty()).await;
    let a = answers(d, id);
    assert_eq!(a.len(), 1, "one answer per request");
    a[0]
}

fn members(d: &Dev) -> Vec<MemberInfo> {
    d.node.group_state().unwrap().members
}

fn member(d: &Dev, of: &Dev) -> Option<MemberInfo> {
    members(d)
        .into_iter()
        .find(|m| m.device == of.node.device_id())
}

fn ids(devs: &[&Dev]) -> BTreeSet<DeviceId> {
    devs.iter().map(|d| d.node.device_id()).collect()
}

fn person(d: &Dev) -> DeviceId {
    d.node.group_state().unwrap().my_person
}

/// Current members of `d`'s shared-group log.
fn shared_current(d: &Dev) -> BTreeSet<DeviceId> {
    let log = d.node.store().shared_log().unwrap();
    lp_crypto::membership::derive(&log)
        .members
        .into_iter()
        .filter(|m| !m.removed)
        .map(|m| m.device)
        .collect()
}

fn shared_person(d: &Dev, of: &Dev) -> Option<DeviceId> {
    let log = d.node.store().shared_log().unwrap();
    lp_crypto::membership::derive(&log)
        .member(&of.node.device_id())
        .filter(|m| !m.removed)
        .map(|m| m.person)
}

/// Whether `of` is a current member of `d`'s My devices log.
fn in_my_devices(d: &Dev, of: &Dev) -> bool {
    lp_crypto::membership::is_member(
        &d.node.store().membership_log().unwrap(),
        &of.node.device_id(),
    )
}

/// An "Ask to join" preamble.
fn ask_preamble() -> Vec<u8> {
    let mut pre = b"LPv1A\0\0\0".to_vec();
    pre.extend_from_slice(&0u64.to_be_bytes());
    pre
}

type RawChannel = JoinRequestChannel<lp_net::TcpFrameSender, lp_net::TcpFrameReceiver>;

/// A hand-made asker (no node): dial `member`, handshake with `id`, send `req`.
async fn raw_ask(member: &Dev, id: &DeviceIdentity, req: &JoinRequest) -> RawChannel {
    let (mut tx, rx) = raw_dial(member.port().await).await;
    tx.send(ask_preamble()).await.unwrap();
    let mut ch = JoinRequestChannel::initiate(tx, rx, id).await.unwrap();
    ch.ask(req).await.unwrap();
    ch
}

/// M with My devices of one (person "Wen"), J alone; both browse each other.
async fn member_and_asker(root: &std::path::Path) -> (Dev, Dev) {
    let m = mac("M", root).await;
    let j = phone("J", root).await;
    m.node.rename_this_device("Wen's Mac").unwrap();
    j.node.rename_this_device("Anna's iPhone").unwrap();
    m.node.create_team(PW, Some("Wen")).await.unwrap();
    browse_all(&[&m, &j]);
    (m, j)
}

// ---------------------------------------------------------------- accept

// Case: M (My devices of one, person "Wen", no shared group) and J (no group, device named
// "Anna's iPhone") are nearby; J asks M with the typed name "Anna"; M accepts; then M makes a
// Team favorite and an Only me note.
// Expected: J lists M with can_ask_to_join; M's prompt says "Anna" (an iPhone) with the
// number J got; answering returns Ok; J hears Joined once and M's prompt closes once; M now
// has a shared group (made for it) with J as a new person "Anna" (J's person is J itself, not
// M's, and J is not in M's My devices); J is in_shared, is_team, my_person_name "Anna", and
// lists M; J's device name reaches M only now (M lists "Anna's iPhone"; the person name
// "Anna", signed by J right after joining, once J's session has pushed it); the Team favorite
// reaches J, the Only me note never does; neither lists the other as nearby afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accept_admits_a_new_person_into_a_shared_group_made_for_it() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    assert!(
        !m.node.group_state().unwrap().in_shared,
        "no shared group yet"
    );
    let near = j.node.nearby_devices();
    assert_eq!(near.len(), 1);
    assert_eq!(near[0].id, inst(&m));
    assert!(near[0].can_ask_to_join && near[0].in_other_group);

    let out = j
        .node
        .ask_to_join(&inst(&m), Some("Anna".into()))
        .await
        .unwrap();
    let p = shown(&m).await;
    assert_eq!(
        (p.from_name.as_str(), p.from_kind, p.number),
        ("Anna", DeviceKind::Iphone, out.number)
    );
    assert!(out.number < 100);
    m.node.answer_join_request(p.id, true).await.unwrap();
    assert_eq!(answered(&j, out.id).await, InviteOutcome::Joined);
    wait_until(5, "prompt closed", || closed(&m, p.id) == 1).await;
    assert!(m.node.pending_join_request().is_none());

    let (gm, gj) = (m.node.group_state().unwrap(), j.node.group_state().unwrap());
    assert!(
        gm.in_shared && gm.is_team,
        "a shared group was made for the request"
    );
    assert!(gj.in_shared && gj.is_team && gj.in_group);
    assert_eq!(gj.my_person, j.node.device_id(), "a new person: itself");
    assert_ne!(gj.my_person, gm.my_person);
    assert_eq!(gj.my_person_name.as_deref(), Some("Anna"));
    assert!(!in_my_devices(&m, &j), "never one of M's own devices");
    // J signs its person name right after joining; M has it once J's session pushed it.
    wait_until(10, "M knows J's person name", || {
        member(&m, &j).is_some_and(|x| x.person_name.as_deref() == Some("Anna"))
    })
    .await;
    let mj = member(&m, &j).expect("M lists J");
    assert_eq!(
        (
            mj.name.as_str(),
            mj.person,
            mj.person_name.as_deref(),
            mj.removed
        ),
        ("Anna's iPhone", j.node.device_id(), Some("Anna"), false)
    );
    assert!(member(&j, &m).is_some_and(|x| !x.removed && x.person == gm.my_person));

    let team = m.node.store().create_collection("Shop", None).unwrap();
    m.node.store().set_collection_team(&team, true).unwrap();
    let shared = m
        .node
        .store()
        .create_text(lp_model::FavoriteKind::Text, None, "milk", Some(team))
        .unwrap();
    let private = m.note("only mine");
    wait_until(20, "team favorite reaches J", || j.has(&shared)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!j.has(&private), "Only me stays with M's person");
    browse_all(&[&m, &j]);
    assert!(j.node.nearby_devices().is_empty() && m.node.nearby_devices().is_empty());
}

// Case: J has no typed name and its model is "iPhone 17" (device name "Anna's iPhone"); J asks
// M, M accepts; then K (a Mac named "Kim's Mac", no model set) asks M too with an empty name
// of spaces.
// Expected: M's first prompt says "iPhone 17", never the device name; J's person has no name
// afterwards; the second prompt says "Mac" (the generic model), not "Kim's Mac".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_typed_name_the_prompt_shows_the_model_never_the_device_name() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    j.node.set_model_name(Some("iPhone 17".into()));
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    assert_eq!(p.from_name, "iPhone 17");
    m.node.answer_join_request(p.id, true).await.unwrap();
    assert_eq!(answered(&j, out.id).await, InviteOutcome::Joined);
    assert_eq!(j.node.group_state().unwrap().my_person_name, None);

    let k = mac("K", root.path()).await;
    k.node.rename_this_device("Kim's Mac").unwrap();
    browse_all(&[&m, &k]);
    let out = k
        .node
        .ask_to_join(&inst(&m), Some("   ".into()))
        .await
        .unwrap();
    let p = shown(&m).await;
    assert_eq!(p.from_name, "Mac");
    m.node.answer_join_request(p.id, false).await.unwrap();
    assert_eq!(answered(&k, out.id).await, InviteOutcome::Declined);
}

// Case: M and T (two people, a shared group made by T inviting M) are online; J asks M and M
// accepts.
// Expected: J joins as a third person: M and T both list M, T and J as current members of the
// shared group with three different persons; J lists all three; T was never asked anything.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn accept_into_an_existing_shared_group_reaches_teammates() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let t = mac("T", root.path()).await;
    browse_all(&[&m, &t]);
    assert_eq!(invite_and_accept(&t, &m, None).await, InviteOutcome::Joined);
    assert!(m.node.group_state().unwrap().in_shared);
    browse_all(&[&m, &j]);
    let out = j
        .node
        .ask_to_join(&inst(&m), Some("Anna".into()))
        .await
        .unwrap();
    let p = shown(&m).await;
    m.node.answer_join_request(p.id, true).await.unwrap();
    assert_eq!(answered(&j, out.id).await, InviteOutcome::Joined);
    let all = ids(&[&m, &t, &j]);
    settle(20, "all three list all three", &[&m, &t, &j], || {
        [&m, &t, &j].iter().all(|d| shared_current(d) == all)
    })
    .await;
    let persons: BTreeSet<_> = members(&t).iter().map(|x| x.person).collect();
    assert_eq!(persons.len(), 3);
    assert_eq!(shared_person(&t, &j), Some(j.node.device_id()));
    assert_eq!(received(&t), 0);
}

// ---------------------------------------------------------------- decline, cancel, timeout

// Case: J asks M; M declines; J asks again at once.
// Expected: J hears Declined; nothing changes on either device (J in no group, M still without
// a shared group); the second request is declined without a prompt (M got one
// JoinRequestReceived) and J hears Declined again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn decline_changes_nothing_and_mutes_the_asker() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    m.node.answer_join_request(p.id, false).await.unwrap();
    assert_eq!(answered(&j, out.id).await, InviteOutcome::Declined);
    assert!(!j.in_group());
    assert!(!m.node.group_state().unwrap().in_shared);
    let again = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    assert_eq!(answered(&j, again.id).await, InviteOutcome::Declined);
    assert_eq!(received(&m), 1, "muted: no second prompt");
    assert!(m.node.pending_join_request().is_none());
}

// Case: J asks M and withdraws the request while M shows it; M then answers it.
// Expected: M's prompt goes away (JoinRequestClosed for that id, pending none); answering it
// is NotFound; J gets no JoinRequestAnswered for it and stays in no group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_withdraws_the_prompt() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    j.node.cancel_join_request(out.id);
    wait_until(5, "prompt withdrawn", || closed(&m, p.id) == 1).await;
    assert!(m.node.pending_join_request().is_none());
    assert!(matches!(
        m.node.answer_join_request(p.id, true).await,
        Err(CoreError::NotFound(_))
    ));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(answers(&j, out.id).is_empty());
    assert!(!j.in_group() && !m.node.group_state().unwrap().in_shared);
}

// Case: M's answer timeout is 2 s; J asks and nobody answers; M answers after it expired.
// Expected: M's prompt closes by itself after about 2 s; J hears NoAnswer; the late answer is
// NotFound and nobody joined.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn unanswered_request_expires_on_both_sides() {
    let root = tmp();
    let mut t = fast();
    t.invite_answer_timeout = Duration::from_secs(2);
    let m = Dev::start_with("M", &root.path().join("M"), Profile::Desktop, t.clone()).await;
    let j = Dev::start_with("J", &root.path().join("J"), Profile::Desktop, t).await;
    m.node.create_team(PW, None).await.unwrap();
    browse_all(&[&m, &j]);
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    let start = Instant::now();
    wait_until(10, "expired", || closed(&m, p.id) == 1).await;
    assert!(start.elapsed() >= Duration::from_millis(1500));
    assert_eq!(answered(&j, out.id).await, InviteOutcome::NoAnswer);
    assert!(matches!(
        m.node.answer_join_request(p.id, true).await,
        Err(CoreError::NotFound(_))
    ));
    assert!(!j.in_group());
}

// ---------------------------------------------------------------- one prompt at a time

// Case: J's request is on M's screen; K asks M too. Then (J's request declined) X invites M,
// and while that invitation is on M's screen K asks again. Then M declines the invitation;
// with K's next request on screen, X (declined, so muted for invitations) and a fresh Y
// invite M.
// Expected: K hears Busy and M still shows J's request; with the invitation showing, K's
// request is Busy too (no request prompt); with a request showing, Y's invitation hears Busy,
// X's hears Declined (muted) and M shows no invitation, only K's request.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn second_asker_and_an_invitation_prompt_make_it_busy() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let k = mac("K", root.path()).await;
    let x = mac("X", root.path()).await;
    browse_all(&[&m, &j, &k, &x]);
    let first = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    let second = k.node.ask_to_join(&inst(&m), None).await.unwrap();
    assert_eq!(answered(&k, second.id).await, InviteOutcome::Busy);
    assert_eq!(m.node.pending_join_request().map(|r| r.id), Some(p.id));
    assert_eq!(received(&m), 1);
    m.node.answer_join_request(p.id, false).await.unwrap();
    assert_eq!(answered(&j, first.id).await, InviteOutcome::Declined);

    let inv = x.node.invite(&inst(&m)).await.unwrap();
    wait_until(10, "invitation shown", || m.node.pending_invite().is_some()).await;
    let third = k.node.ask_to_join(&inst(&m), None).await.unwrap();
    assert_eq!(answered(&k, third.id).await, InviteOutcome::Busy);
    assert_eq!(received(&m), 1, "no request prompt over the invitation");
    let pi = m.node.pending_invite().unwrap();
    m.node.answer_invite(pi.id, false, None).await.unwrap();
    assert_eq!(invite_answer(&x, inv.id).await.0, InviteOutcome::Declined);

    let fourth = k.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    let inv2 = x.node.invite(&inst(&m)).await.unwrap();
    let y = mac("Y", root.path()).await;
    browse_all(&[&m, &y]);
    let inv3 = y.node.invite(&inst(&m)).await.unwrap();
    assert_eq!(invite_answer(&y, inv3.id).await.0, InviteOutcome::Busy);
    assert_eq!(invite_answer(&x, inv2.id).await.0, InviteOutcome::Declined);
    assert!(m.node.pending_invite().is_none());
    assert_eq!(m.node.pending_join_request().map(|r| r.id), Some(p.id));
    k.node.cancel_join_request(fourth.id);
}

// ---------------------------------------------------------------- whole person

// Case: J1 (Mac, person "Jo") and J2 (phone) are My devices; J2 is off; J1 asks M; M accepts;
// then J2 starts again.
// Expected: J1 joins (Joined); M's shared log lists J1 and J2 under J1's person (J2 added by
// J1 while it was off); once J2 is back it is in the shared group too (in_shared) and lists M;
// J1 and J2 stay linked (same person, both in each other's My devices) and M never became
// their device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asker_with_own_devices_moves_its_whole_person_and_the_offline_device_follows() {
    let root = tmp();
    let m = mac("M", root.path()).await;
    m.node.create_team(PW, Some("Wen")).await.unwrap();
    let j1 = mac("J1", root.path()).await;
    let mut j2 = phone("J2", root.path()).await;
    j1.node.create_team(PW, Some("Jo")).await.unwrap();
    j2.join_mine(&j1, PW).await.unwrap();
    wait_until(10, "linked", || j1.online() == 1).await;
    j2.node.shutdown().await;
    browse_all(&[&m, &j1]);
    let out = j1.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    m.node.answer_join_request(p.id, true).await.unwrap();
    assert_eq!(answered(&j1, out.id).await, InviteOutcome::Joined);
    let jo = person(&j1);
    wait_until(10, "M knows both of Jo's devices", || {
        shared_person(&m, &j1) == Some(jo) && shared_person(&m, &j2) == Some(jo)
    })
    .await;

    j2.restart(fast()).await;
    j2.port().await;
    settle(
        20,
        "J2 follows into the shared group",
        &[&m, &j1, &j2],
        || j2.node.group_state().unwrap().in_shared && member(&j2, &m).is_some_and(|x| !x.removed),
    )
    .await;
    assert_eq!(person(&j2), jo);
    assert!(in_my_devices(&j1, &j2) && in_my_devices(&j2, &j1));
    assert!(!in_my_devices(&j1, &m) && !in_my_devices(&m, &j1));
}

// Case: J and Y are in a shared group (Y invited J as "Jo"); J asks M; M accepts.
// Expected: J joins M's group (Joined) and leaves Y's: Y lists J removed; J's shared group is
// M's (lists M and J, not Y). J has no My devices, so its person name "Jo" lived in Y's group
// only and goes with it (as when it accepts another invitation without a name): no name now.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asker_in_another_shared_group_leaves_it() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let y = mac("Y", root.path()).await;
    browse_all(&[&y, &j]);
    assert_eq!(
        invite_and_accept(&y, &j, Some("Jo")).await,
        InviteOutcome::Joined
    );
    wait_until(10, "connected", || y.online() == 1).await;
    browse_all(&[&m, &j]);
    let near = j.node.nearby_devices();
    assert!(near.iter().any(|d| d.id == inst(&m) && d.can_ask_to_join));
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    m.node.answer_join_request(p.id, true).await.unwrap();
    assert_eq!(answered(&j, out.id).await, InviteOutcome::Joined);
    assert_eq!(shared_current(&j), ids(&[&m, &j]));
    wait_until(10, "Y sees J leave", || {
        member(&y, &j).is_some_and(|x| x.removed)
    })
    .await;
    assert_eq!(j.node.group_state().unwrap().my_person_name, None);
}

// Case: two people with two devices each: Alice (Mac1 + Phone1, My devices, no shared group)
// and Bob (Mac2 + Phone2, My devices). Bob's Phone2 asks Alice's Phone1; Phone1 accepts.
// Expected: Joined; a shared group is made by Phone1 and all four end up in it as two persons
// (Alice's two devices under Alice, Bob's two under Bob) on every device; each person's My
// devices stay as they were (2 devices each, nobody crossed over).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn four_devices_two_people_phone_asks_phone() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    m2.node
        .create_team("another long password", Some("Bob"))
        .await
        .unwrap();
    p2.join_mine(&m2, "another long password").await.unwrap();
    let all = [&m1, &p1, &m2, &p2];
    wait_until(10, "linked", || m1.online() == 1 && m2.online() == 1).await;
    browse_all(&all);
    assert!(p2
        .node
        .nearby_devices()
        .iter()
        .any(|d| d.id == inst(&p1) && d.can_ask_to_join));
    let out = p2.node.ask_to_join(&inst(&p1), None).await.unwrap();
    let p = shown(&p1).await;
    p1.node.answer_join_request(p.id, true).await.unwrap();
    assert_eq!(answered(&p2, out.id).await, InviteOutcome::Joined);
    let (alice, bob) = (person(&m1), person(&m2));
    assert_ne!(alice, bob);
    let want = ids(&all);
    settle(
        30,
        "all four in one shared group, two persons",
        &all,
        || {
            all.iter().all(|d| {
                d.node.group_state().unwrap().in_shared
                    && shared_current(d) == want
                    && shared_person(d, &m1) == Some(alice)
                    && shared_person(d, &p1) == Some(alice)
                    && shared_person(d, &m2) == Some(bob)
                    && shared_person(d, &p2) == Some(bob)
            })
        },
    )
    .await;
    for (d, mine) in [(&m1, &p1), (&m2, &p2)] {
        let plog = d.node.store().membership_log().unwrap();
        let cur: BTreeSet<_> = lp_crypto::membership::derive(&plog)
            .members
            .into_iter()
            .filter(|x| !x.removed)
            .map(|x| x.device)
            .collect();
        assert_eq!(cur, ids(&[d, mine]), "{}'s My devices unchanged", d.name);
    }
}

// ---------------------------------------------------------------- shutdown

// Case: J asks M; while M shows the request, M shuts down.
// Expected: J hears NoAnswer (never a hang: within the test's 20 s) and is in no group; M
// shows no request any more.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn member_shutdown_mid_request_ends_with_no_answer() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    shown(&m).await;
    m.node.shutdown().await;
    assert!(m.node.pending_join_request().is_none());
    assert_eq!(answered(&j, out.id).await, InviteOutcome::NoAnswer);
    assert!(!j.in_group());
}

// Case: J asks M; while M shows the request, J shuts down; M then accepts.
// Expected: M's prompt goes away (JoinRequestClosed); accepting is NotFound; M has no shared
// group and does not list J; J (shut down) got no answer event.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn asker_shutdown_withdraws_the_request() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    j.node.shutdown().await;
    wait_until(10, "prompt withdrawn", || closed(&m, p.id) == 1).await;
    assert!(matches!(
        m.node.answer_join_request(p.id, true).await,
        Err(CoreError::NotFound(_))
    ));
    assert!(!m.node.group_state().unwrap().in_shared);
    assert!(member(&m, &j).is_none());
    assert!(answers(&j, out.id).is_empty());
}

// ---------------------------------------------------------------- limits

// Case: J asks M three times, withdrawing each request once it is shown; then a fourth time.
// Then another device K asks.
// Expected: the first three are shown (three JoinRequestReceived); the fourth hears Busy
// without a prompt; K, a different device, is shown normally (fourth prompt).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repeated_requests_from_one_device_hear_busy() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    for n in 1..=3 {
        let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
        let p = shown(&m).await;
        j.node.cancel_join_request(out.id);
        wait_until(5, "withdrawn", || closed(&m, p.id) == 1).await;
        assert_eq!(received(&m), n);
    }
    let fourth = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    assert_eq!(answered(&j, fourth.id).await, InviteOutcome::Busy);
    assert_eq!(received(&m), 3);
    let k = mac("K", root.path()).await;
    browse_all(&[&m, &k]);
    let _ = k.node.ask_to_join(&inst(&m), None).await.unwrap();
    shown(&m).await;
    assert_eq!(received(&m), 4);
}

// ---------------------------------------------------------------- abuse

// Case: M and T are in a shared group (T invited M); M also has My devices. Hand-made askers
// (fresh keys, no node) ask M claiming (a) M's own person, (b) M's own device id as its person,
// (c) T's person, (d) T's device id as their own device (fresh person), (e) M's device id as
// their own device (fresh person); (f) as a control, a fresh device and a fresh person.
// Expected: (a)–(e) hear Refused at once and M shows no prompt; (f) is shown (one prompt in
// all). Nothing was added to M's logs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_claiming_a_person_they_cannot_be_are_refused() {
    let root = tmp();
    let m = mac("M", root.path()).await;
    m.node.create_team(PW, Some("Wen")).await.unwrap();
    let t = mac("T", root.path()).await;
    browse_all(&[&m, &t]);
    assert_eq!(invite_and_accept(&t, &m, None).await, InviteOutcome::Joined);
    let (mp, tp) = (person(&m), person(&t));
    let (md, td) = (m.node.device_id(), t.node.device_id());
    let before = (
        m.node.store().shared_log().unwrap().len(),
        m.node.store().membership_log().unwrap().len(),
    );
    let fresh = || DeviceId::random();
    let cases: Vec<(&str, DeviceId, DeviceId)> = {
        vec![
            ("(a) M's person", fresh(), mp),
            ("(b) M's device as person", fresh(), md),
            ("(c) T's person", fresh(), tp),
            ("(d) T's device id", td, fresh()),
            ("(e) M's device id", md, fresh()),
        ]
    };
    for (label, device, claimed) in cases {
        let id = DeviceIdentity::generate(device);
        let req = JoinRequest {
            name: "Mallory".into(),
            kind: DeviceKind::Mac,
            device,
            person: claimed,
        };
        let mut ch = raw_ask(&m, &id, &req).await;
        assert_eq!(
            ch.answer(Duration::from_secs(5)).await.unwrap(),
            JoinRequestAnswer::Refused,
            "{label}"
        );
        assert!(m.node.pending_join_request().is_none(), "{label}");
    }
    assert_eq!(received(&m), 0);
    let d = fresh();
    let id = DeviceIdentity::generate(d);
    let req = JoinRequest {
        name: "Fine".into(),
        kind: DeviceKind::Mac,
        device: d,
        person: fresh(),
    };
    let _ch = raw_ask(&m, &id, &req).await;
    assert_eq!(shown(&m).await.from_name, "Fine");
    assert_eq!(received(&m), 1);
    let after = (
        m.node.store().shared_log().unwrap().len(),
        m.node.store().membership_log().unwrap().len(),
    );
    assert_eq!(before, after, "nothing added");
}

// Case: hand-made askers whose request M accepts, but which then send (a) keys of another
// identity than the one of the handshake, (b) a different person than they asked with, (c)
// the same device and person correctly (control).
// Expected: (a) and (b): M's answer_join_request fails, the asker's join gets an error
// (refused), M's shared log is unchanged and lists neither; (c): Ok and M lists it as a new
// person (its claimed person), not as M's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn changing_who_it_is_after_accept_is_refused() {
    let root = tmp();
    let m = mac("M", root.path()).await;
    m.node.create_team(PW, Some("Wen")).await.unwrap();
    for (label, other_keys, other_person) in [
        ("(a) other keys", true, false),
        ("(b) other person", false, true),
    ] {
        let d = DeviceId::random();
        let id = DeviceIdentity::generate(d);
        let asked_person = DeviceId::random();
        let req = JoinRequest {
            name: "Mallory".into(),
            kind: DeviceKind::Mac,
            device: d,
            person: asked_person,
        };
        let mut ch = raw_ask(&m, &id, &req).await;
        let p = shown(&m).await;
        let mm = m.node.clone();
        let answer = tokio::spawn(async move { mm.answer_join_request(p.id, true).await });
        assert_eq!(
            ch.answer(Duration::from_secs(5)).await.unwrap(),
            JoinRequestAnswer::Accepted,
            "{label}"
        );
        // (a) the same device id with keys of another identity than the handshake's.
        let keys = if other_keys {
            DeviceIdentity::generate(d)
        } else {
            id
        };
        let send_person = if other_person {
            DeviceId::random()
        } else {
            asked_person
        };
        assert!(
            ch.join(&keys, "Mallory's Mac", DeviceKind::Mac, send_person)
                .await
                .is_err(),
            "{label}"
        );
        assert!(answer.await.unwrap().is_err(), "{label}");
        let log = m.node.store().shared_log().unwrap();
        assert!(!lp_crypto::membership::is_member(&log, &d), "{label}");
        wait_until(5, "prompt closed", || {
            m.node.pending_join_request().is_none()
        })
        .await;
    }
    let d = DeviceId::random();
    let id = DeviceIdentity::generate(d);
    let claimed = DeviceId::random();
    let req = JoinRequest {
        name: "Fine".into(),
        kind: DeviceKind::Mac,
        device: d,
        person: claimed,
    };
    let mut ch = raw_ask(&m, &id, &req).await;
    let p = shown(&m).await;
    let mm = m.node.clone();
    let answer = tokio::spawn(async move { mm.answer_join_request(p.id, true).await });
    assert_eq!(
        ch.answer(Duration::from_secs(5)).await.unwrap(),
        JoinRequestAnswer::Accepted
    );
    let (admitter, _cfg, log) = ch
        .join(&id, "Fine's Mac", DeviceKind::Mac, claimed)
        .await
        .unwrap();
    assert_eq!(admitter, m.node.group_state().unwrap().this_name);
    answer.await.unwrap().unwrap();
    let st = lp_crypto::membership::derive(&log);
    assert_eq!(st.person_of(&d), Some(claimed));
    assert_eq!(shared_person_id(&m, &d), Some(claimed));
    assert_ne!(Some(person(&m)), shared_person_id(&m, &d));
}

fn shared_person_id(d: &Dev, of: &DeviceId) -> Option<DeviceId> {
    let log = d.node.store().shared_log().unwrap();
    lp_crypto::membership::derive(&log)
        .member(of)
        .filter(|m| !m.removed)
        .map(|m| m.person)
}

// ---------------------------------------------------------------- older builds and the flag

// Case: (a) a nearby device that advertises invites but not `j` (an older build, or one in no
// group); (b) one that advertises `j=1` but closes a connection with an unknown preamble at
// once (what builds before 1.2 do with 'A').
// Expected: (a) listed without can_ask_to_join; asking is refused at once (Invalid) without
// dialing; (b) listed with can_ask_to_join; asking fails with an error within 5 s (no hang, no
// request id) and nothing is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn older_builds_without_the_key_or_the_preamble() {
    let root = tmp();
    let j = mac("J", root.path()).await;
    let old = mac("Old", root.path()).await;
    let mut peer = old.as_peer();
    peer.join_requests = false;
    j.node.peers_changed(vec![peer]);
    let near = j.node.nearby_devices();
    assert_eq!(near.len(), 1);
    assert!(!near[0].can_ask_to_join);
    assert!(matches!(
        j.node.ask_to_join(&near[0].id, None).await,
        Err(CoreError::Invalid(_))
    ));

    // A listener that reads the preamble and closes, as an older build's router does.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                use tokio::io::AsyncReadExt;
                let mut buf = [0u8; 64];
                let _ = s.read(&mut buf).await;
                drop(s);
            });
        }
    });
    j.node.peers_changed(vec![lp_node::DiscoveredPeer {
        host: "127.0.0.1".into(),
        port,
        instance_name: Some("lp-older".into()),
        kind: Some("mac".into()),
        model: Some("Mac".into()),
        invites: true,
        join_requests: true,
        ..Default::default()
    }]);
    let near = j.node.nearby_devices();
    assert!(near.len() == 1 && near[0].can_ask_to_join);
    let start = Instant::now();
    let r = tokio::time::timeout(Duration::from_secs(5), j.node.ask_to_join("lp-older", None))
        .await
        .expect("no hang");
    assert!(r.is_err(), "{r:?}");
    assert!(start.elapsed() < Duration::from_secs(5));
    assert!(!j.in_group());
}

// Case: a phone P and a Mac Q, read after each step: no group; P makes My devices; P's sync
// paused and resumed; P in the background and back; Q joins P as P's device and is removed by
// P; P leaves its group; P joins a shared group only (invited by Q, no My devices).
// Expected: `j=1` only while in a group and advertising at all: no group → no `j`; My devices
// → `j=1`; paused → nothing advertised; resumed → `j=1`; background → nothing; foreground →
// `j=1`; Q as P's device → `j=1` on Q; Q removed → no `j` on Q (still advertised for
// invites); P after leaving → no `j`; P in a shared group only → `j=1`. Asking while paused is
// NetworkNotAllowed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discovery_flag_follows_group_and_gate() {
    let root = tmp();
    let p = phone("P", root.path()).await;
    let q = mac("Q", root.path()).await;
    assert_eq!(takes(&p), Some(false), "no group");
    assert_eq!(txt(&p, "i").as_deref(), Some("1"));
    p.node.create_team(PW, None).await.unwrap();
    assert_eq!(takes(&p), Some(true), "My devices");
    p.node.set_sync_paused(true).unwrap();
    assert_eq!(takes(&p), None, "paused: nothing advertised");
    browse_all(&[&p, &q]);
    assert!(matches!(
        p.node.ask_to_join(&inst(&q), None).await,
        Err(CoreError::NetworkNotAllowed)
    ));
    p.node.set_sync_paused(false).unwrap();
    p.port().await;
    assert_eq!(takes(&p), Some(true), "resumed");
    p.node.set_foreground(false);
    assert_eq!(takes(&p), None, "background");
    p.node.set_foreground(true);
    p.port().await;
    assert_eq!(takes(&p), Some(true), "foreground");

    q.join_mine(&p, PW).await.unwrap();
    // Q takes requests once its own admission is in its copy of the membership log, which
    // arrives with the first sync just after the join returns.
    wait_until(10, "Q advertises j=1", || takes(&q) == Some(true)).await;
    assert_eq!(takes(&q), Some(true), "Q is P's device");
    wait_until(10, "linked", || p.online() == 1).await;
    p.node.remove_member(&q.node.device_id()).unwrap();
    wait_until(10, "Q removed", || q.node.group_state().unwrap().removed).await;
    assert_eq!(takes(&q), Some(false), "removed: no j");
    assert_eq!(txt(&q, "g"), None);

    p.node.leave_group().await.unwrap();
    assert_eq!(takes(&p), Some(false), "left");
    let r = mac("R", root.path()).await;
    browse_all(&[&p, &r]);
    assert_eq!(invite_and_accept(&r, &p, None).await, InviteOutcome::Joined);
    let g = p.node.group_state().unwrap();
    assert!(g.in_shared && g.epoch.is_none(), "a shared group only");
    assert_eq!(takes(&p), Some(true), "shared group only");
}

// Case: J joined M by a request; J asks M again (stale list). Then M2 makes My devices, J
// sees it (j=1), M2 leaves its group and J asks it with that stale result.
// Expected: the second request to M hears AlreadyMember without a prompt; the one to M2 hears
// Failed (it is in no group any more) without a prompt; J stays in M's group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn already_member_and_a_member_that_left_its_group() {
    let root = tmp();
    let (m, j) = member_and_asker(root.path()).await;
    let out = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    let p = shown(&m).await;
    m.node.answer_join_request(p.id, true).await.unwrap();
    assert_eq!(answered(&j, out.id).await, InviteOutcome::Joined);
    j.node.peers_changed(vec![m.as_peer()]);
    let again = j.node.ask_to_join(&inst(&m), None).await.unwrap();
    assert_eq!(answered(&j, again.id).await, InviteOutcome::AlreadyMember);
    assert_eq!(received(&m), 1);

    let m2 = mac("M2", root.path()).await;
    m2.node.create_team(PW, None).await.unwrap();
    let stale = m2.as_peer();
    assert!(stale.join_requests);
    m2.node.leave_group().await.unwrap();
    j.node.peers_changed(vec![stale]);
    let third = j.node.ask_to_join(&inst(&m2), None).await.unwrap();
    assert_eq!(answered(&j, third.id).await, InviteOutcome::Failed);
    assert_eq!(received(&m2), 0);
    assert_eq!(shared_current(&j), ids(&[&m, &j]));
}
