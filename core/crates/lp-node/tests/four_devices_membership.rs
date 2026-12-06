//! Groups of two Macs and two iPhones, end to end over loopback TCP with real crypto and
//! SQLite: pairing through different admitters, people, "Add my device" codes, passwords,
//! removal, leaving, restarts and reinstalls.
//!
//! Names: Mac1, Mac2 (Profile::Desktop, kind Mac) and Phone1, Phone2 (Profile::Phone, kind
//! Iphone). "One person" = all four are the same person's devices (My devices). "Two people" =
//! Alice (Mac1 + Phone1, founder Mac1) and Bob (Mac2 + Phone2, a new person joined through
//! Mac1; his phone linked to Mac2 with Mac2's "Add my device" code).

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, DeviceId, DeviceKind, SyncStore};
use lp_node::{JoinChoice, MemberInfo, Profile, SyncPhase, Tuning};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

const ALREADY: &str = "this device is already in a group";
const NEW_PW: &str = "a brand new team password";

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

/// Wait until `cond` holds, telling every device about the others (as Bonjour would) every
/// 250 ms meanwhile.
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

/// Keep browsing for `ms` and then check nothing changed (used for "stays so" checks).
async fn hold(ms: u64, devs: &[&Dev]) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(ms) {
        browse_all(devs);
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn members(d: &Dev) -> Vec<MemberInfo> {
    d.node.group_state().unwrap().members
}

/// Current (not removed) device ids this device lists.
fn current(d: &Dev) -> BTreeSet<DeviceId> {
    members(d)
        .into_iter()
        .filter(|m| !m.removed)
        .map(|m| m.device)
        .collect()
}

fn ids(devs: &[&Dev]) -> BTreeSet<DeviceId> {
    devs.iter().map(|d| d.node.device_id()).collect()
}

/// Distinct persons among current members.
fn persons(d: &Dev) -> BTreeSet<DeviceId> {
    members(d)
        .into_iter()
        .filter(|m| !m.removed)
        .map(|m| m.person)
        .collect()
}

fn member(d: &Dev, of: &Dev) -> Option<MemberInfo> {
    members(d)
        .into_iter()
        .find(|m| m.device == of.node.device_id())
}

fn sees(d: &Dev, of: &Dev) -> bool {
    member(d, of).is_some_and(|m| !m.removed)
}

fn removed_on(d: &Dev, of: &Dev) -> bool {
    member(d, of).is_some_and(|m| m.removed)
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

/// The person `of` is a current member as in `d`'s shared-group log.
fn shared_person(d: &Dev, of: &Dev) -> Option<DeviceId> {
    let log = d.node.store().shared_log().unwrap();
    let st = lp_crypto::membership::derive(&log);
    st.member(&of.node.device_id())
        .filter(|m| !m.removed)
        .map(|m| m.person)
}

/// Every device lists exactly `want` as current members.
fn all_list(devs: &[&Dev], want: &BTreeSet<DeviceId>) -> bool {
    devs.iter().all(|d| current(d) == *want)
}

/// Sorted entries of the My devices log (identical bytes on every device = same log).
fn plog(d: &Dev) -> Vec<String> {
    let mut v: Vec<String> = d
        .node
        .store()
        .membership_log()
        .unwrap()
        .iter()
        .map(|e| format!("{e:?}"))
        .collect();
    v.sort();
    v
}

fn removed_events(d: &Dev) -> usize {
    d.events.count(|e| matches!(e, CoreEvent::RemovedFromGroup))
}

/// `joiner` becomes another device of `admitter`'s person with the "Add my device" code (no
/// password: works on every admitter, also one whose My devices password is random).
async fn link(admitter: &Dev, joiner: &Dev) {
    let code = admitter.node.new_invite(true).unwrap().code;
    joiner
        .node
        .join_with_invite(&admitter.addr().await, &code, None)
        .await
        .unwrap();
}

/// `joiner` joins through `admitter` as a new person with the team password.
async fn new_person(
    admitter: &Dev,
    joiner: &Dev,
    name: &str,
) -> lp_model::Result<lp_node::JoinResult> {
    joiner
        .node
        .join_as(
            &admitter.addr().await,
            PW,
            JoinChoice::NewPerson {
                name: Some(name.into()),
            },
        )
        .await
}

/// One person, four devices: Mac1 founds ("Alice"); Mac2 via Mac1, Phone1 via Mac2, Phone2 via
/// Phone1 (each with the password and its admitter's code). Returns [mac1, mac2, phone1, phone2]
/// all connected to each other.
async fn one_person(root: &std::path::Path) -> [Dev; 4] {
    let m1 = mac("Mac1", root).await;
    let m2 = mac("Mac2", root).await;
    let p1 = phone("Phone1", root).await;
    let p2 = phone("Phone2", root).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m2, PW).await.unwrap();
    p2.join_mine(&p1, PW).await.unwrap();
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(20, "four devices listed and connected", &all, || {
        all_list(&all, &want) && all.iter().all(|d| d.online() == 3)
    })
    .await;
    [m1, m2, p1, p2]
}

/// Two people: Alice = Mac1 (founder, named "Alice") + Phone1; Bob = Mac2 (new person "Bob"
/// via Mac1) + Phone2 (linked to Mac2). Returns [mac1, mac2, phone1, phone2] all connected.
async fn two_people(root: &std::path::Path) -> [Dev; 4] {
    let m1 = mac("Mac1", root).await;
    let m2 = mac("Mac2", root).await;
    let p1 = phone("Phone1", root).await;
    let p2 = phone("Phone2", root).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    new_person(&m1, &m2, "Bob").await.unwrap();
    link(&m2, &p2).await;
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(
        30,
        "two people, four devices listed and connected",
        &all,
        || all_list(&all, &want) && all.iter().all(|d| d.online() == 3),
    )
    .await;
    [m1, m2, p1, p2]
}

async fn shut(devs: &[&Dev]) {
    for d in devs {
        d.node.shutdown().await;
    }
}

// ================================================================== pairing

// Case: one person; Mac1 founds with person name "Alice"; Mac2 joins through Mac1, Phone1
// through Mac2, Phone2 through Phone1 (a phone admitting), each with the password and the
// admitter's "Add my device" code.
// Expected: on every device 4 members, none removed, names Mac1/Mac2/Phone1/Phone2 with kinds
// Mac/Mac/Iphone/Iphone, every member's person = Mac1's device id, person name "Alice", 1
// person, not a team, not in a shared group, epoch Some(1); this device listed first; 3 online.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_person_joins_through_three_different_admitters() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    let founder = m1.node.device_id();
    for d in all {
        let g = d.node.group_state().unwrap();
        assert_eq!(g.members.len(), 4, "{}", d.name);
        assert!(g.members[0].is_self, "{}", d.name);
        assert!(
            g.in_group && !g.in_shared && !g.removed && !g.is_team,
            "{}",
            d.name
        );
        assert_eq!(g.epoch, Some(1), "{}", d.name);
        assert_eq!(g.my_person, founder, "{}", d.name);
        assert_eq!(g.my_person_name.as_deref(), Some("Alice"), "{}", d.name);
        for (o, kind) in [
            (&m1, DeviceKind::Mac),
            (&m2, DeviceKind::Mac),
            (&p1, DeviceKind::Iphone),
            (&p2, DeviceKind::Iphone),
        ] {
            let m = member(d, o).unwrap();
            assert_eq!(
                (m.name.as_str(), m.kind, m.person, m.removed),
                (o.name.as_str(), kind, founder, false),
                "{} lists {}",
                d.name,
                o.name
            );
        }
        assert_eq!(persons(d).len(), 1);
        assert_eq!(d.online(), 3);
    }
    shut(&all).await;
}

// Case: one person, founder is a phone: Phone1 founds; Mac1 joins through Phone1, Phone2
// through Mac1, Mac2 through Phone2.
// Expected: on every device 4 current members, all of person = Phone1's id, kinds right
// (Phone1/Phone2 Iphone, Mac1/Mac2 Mac), epoch Some(1), each device online with 3.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn founder_phone_one_person_four_devices() {
    let root = tmp();
    let p1 = phone("Phone1", root.path()).await;
    let m1 = mac("Mac1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    p1.node.create_group(PW).await.unwrap();
    m1.join_mine(&p1, PW).await.unwrap();
    p2.join_mine(&m1, PW).await.unwrap();
    m2.join_mine(&p2, PW).await.unwrap();
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(20, "converged", &all, || {
        all_list(&all, &want) && all.iter().all(|d| d.online() == 3)
    })
    .await;
    for d in all {
        let g = d.node.group_state().unwrap();
        assert_eq!(g.epoch, Some(1));
        assert_eq!(g.my_person, p1.node.device_id(), "{}", d.name);
        for (o, kind) in [
            (&m1, DeviceKind::Mac),
            (&m2, DeviceKind::Mac),
            (&p1, DeviceKind::Iphone),
            (&p2, DeviceKind::Iphone),
        ] {
            let m = member(d, o).unwrap();
            assert_eq!((m.kind, m.person), (kind, p1.node.device_id()));
        }
    }
    shut(&all).await;
}

// Case: two people: Alice = Mac1 (founder "Alice") + Phone1 (join_mine via Mac1); Bob = Mac2
// (new person "Bob" via Mac1) + Phone2 (Mac2's "Add my device" code).
// Expected: on every device 4 current members, 2 persons, in_shared and is_team; Mac1 and
// Phone1 have person = Mac1's id and person name "Alice"; Mac2 and Phone2 have person = Mac2's
// id and "Bob"; kinds right; every device 3 online; shared epoch Some(1) everywhere;
// "Show password" = PW on Mac1 and Phone1 (they typed it into Alice's My devices), None on Mac2
// and Phone2 (Bob's own My devices have a random password).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_people_two_devices_each() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    let (alice, bob) = (m1.node.device_id(), m2.node.device_id());
    settle(15, "person names known everywhere", &all, || {
        all.iter()
            .all(|d| members(d).iter().all(|m| m.person_name.is_some()))
    })
    .await;
    for d in all {
        let g = d.node.group_state().unwrap();
        assert!(
            g.in_group && g.in_shared && g.is_team && !g.removed,
            "{}",
            d.name
        );
        assert_eq!(g.shared_epoch, Some(1), "{}", d.name);
        assert_eq!(persons(d), BTreeSet::from([alice, bob]), "{}", d.name);
        for (o, kind, p, pn) in [
            (&m1, DeviceKind::Mac, alice, "Alice"),
            (&p1, DeviceKind::Iphone, alice, "Alice"),
            (&m2, DeviceKind::Mac, bob, "Bob"),
            (&p2, DeviceKind::Iphone, bob, "Bob"),
        ] {
            let m = member(d, o).unwrap();
            assert_eq!(
                (m.name.as_str(), m.kind, m.person, m.person_name.as_deref()),
                (o.name.as_str(), kind, p, Some(pn)),
                "{} lists {}",
                d.name,
                o.name
            );
        }
    }
    assert_eq!(m1.node.reveal_password().unwrap().as_deref(), Some(PW));
    assert_eq!(p1.node.reveal_password().unwrap().as_deref(), Some(PW));
    assert_eq!(m2.node.reveal_password().unwrap(), None);
    assert_eq!(p2.node.reveal_password().unwrap(), None);
    shut(&all).await;
}

// Case: one person with three devices (Mac1 founder "Alice", Mac2 and Phone1 via Mac1) and Bob
// with one: Phone2 joins through Phone1 (a phone admits a new person) with the password and
// the name "Bob".
// Expected: the join succeeds with admitter name "Phone1"; every device lists 4 current
// members, 2 persons: Mac1/Mac2/Phone1 → Alice's person (Mac1's id), Phone2 → its own id named
// "Bob"; Phone2's my_person_name is "Bob".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_plus_one_new_person_admitted_by_a_phone() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    let r = new_person(&p1, &p2, "Bob").await.unwrap();
    assert_eq!(r.admitter_name, "Phone1");
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    let alice = m1.node.device_id();
    let bob = p2.node.device_id();
    settle(30, "everyone lists the 4 with Bob named", &all, || {
        all_list(&all, &want)
            && all
                .iter()
                .all(|d| member(d, &p2).and_then(|m| m.person_name) == Some("Bob".into()))
    })
    .await;
    for d in all {
        assert_eq!(persons(d), BTreeSet::from([alice, bob]), "{}", d.name);
        for o in [&m1, &m2, &p1] {
            assert_eq!(member(d, o).unwrap().person, alice, "{}", d.name);
        }
        assert_eq!(member(d, &p2).unwrap().person, bob, "{}", d.name);
    }
    assert_eq!(
        p2.node.group_state().unwrap().my_person_name.as_deref(),
        Some("Bob")
    );
    shut(&all).await;
}

// Case: two people; Phone2 (Bob) sets the person name "Robert"; then Phone1 (Alice) sets "Ally".
// Expected: every device shows "Robert" for Mac2 and Phone2 and "Ally" for Mac1 and Phone1;
// my_person_name is "Robert" on Mac2/Phone2 and "Ally" on Mac1/Phone1; still 2 persons on all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_person_name_reaches_all_four() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    p2.node.set_person_name("Robert").unwrap();
    p1.node.set_person_name("Ally").unwrap();
    let name = |d: &Dev, o: &Dev| member(d, o).and_then(|m| m.person_name);
    settle(20, "names everywhere", &all, || {
        all.iter().all(|d| {
            name(d, &m1).as_deref() == Some("Ally")
                && name(d, &p1).as_deref() == Some("Ally")
                && name(d, &m2).as_deref() == Some("Robert")
                && name(d, &p2).as_deref() == Some("Robert")
        })
    })
    .await;
    for (d, n) in [
        (&m1, "Ally"),
        (&p1, "Ally"),
        (&m2, "Robert"),
        (&p2, "Robert"),
    ] {
        assert_eq!(
            d.node.group_state().unwrap().my_person_name.as_deref(),
            Some(n)
        );
        assert_eq!(persons(d).len(), 2);
    }
    shut(&all).await;
}

// Case: one person, four devices; Phone2 renames itself "Kid's iPhone", then Mac1 renames
// itself "Studio Mac".
// Expected: all 4 devices list Phone2 as "Kid's iPhone" and Mac1 as "Studio Mac"; this_name on
// the renamed devices is the new name.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rename_reaches_all_four_one_person() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    p2.node.rename_this_device("Kid's iPhone").unwrap();
    m1.node.rename_this_device("Studio Mac").unwrap();
    settle(15, "renames everywhere", &all, || {
        all.iter().all(|d| {
            member(d, &p2).unwrap().name == "Kid's iPhone"
                && member(d, &m1).unwrap().name == "Studio Mac"
        })
    })
    .await;
    assert_eq!(p2.node.group_state().unwrap().this_name, "Kid's iPhone");
    assert_eq!(m1.node.group_state().unwrap().this_name, "Studio Mac");
    shut(&all).await;
}

// Case: two people; Phone2 (Bob) renames itself "Bob's new iPhone"; Phone1 (Alice) renames to
// "Alice's iPhone".
// Expected: across people too, all 4 devices list the new names.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rename_reaches_all_four_two_people() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    p2.node.rename_this_device("Bob's new iPhone").unwrap();
    p1.node.rename_this_device("Alice's iPhone").unwrap();
    settle(20, "renames everywhere", &all, || {
        all.iter().all(|d| {
            member(d, &p2).unwrap().name == "Bob's new iPhone"
                && member(d, &p1).unwrap().name == "Alice's iPhone"
        })
    })
    .await;
    shut(&all).await;
}

// ================================================================== per-device names

/// `of`'s keys, read from its keychain (to sign entries as it, as an older build would).
fn identity_of(of: &Dev) -> lp_crypto::DeviceIdentity {
    let device = of.node.device_id();
    let (secrets, _) = lp_crypto::DeviceSecrets::open(of.secrets.clone(), device).unwrap();
    lp_crypto::DeviceIdentity::load_or_create(&secrets, device).unwrap()
}

fn names_on(d: &Dev) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = members(d)
        .into_iter()
        .filter(|m| !m.removed)
        .map(|m| (m.device.to_hex(), m.name))
        .collect();
    v.sort();
    v
}

// Case: one person, four devices; Mac1 and Phone1 rename themselves at the same moment ("Desk
// Mac", "Wen's phone"), each twice in a row (the second name wins on each).
// Expected: every device lists Mac1 "Desk Mac 2", Phone1 "Wen's phone 2", Mac2 "Mac2", Phone2
// "Phone2"; this_name on each device is its own name only (Mac2 still "Mac2", Phone2 still
// "Phone2"); the person name "Alice" is unchanged everywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn simultaneous_renames_on_two_of_my_devices_stay_per_device() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    let (a, b) = (m1.node.clone(), p1.node.clone());
    let ta = tokio::task::spawn_blocking(move || {
        a.rename_this_device("Desk Mac").unwrap();
        a.rename_this_device("Desk Mac 2").unwrap();
    });
    let tb = tokio::task::spawn_blocking(move || {
        b.rename_this_device("Wen's phone").unwrap();
        b.rename_this_device("Wen's phone 2").unwrap();
    });
    ta.await.unwrap();
    tb.await.unwrap();
    settle(20, "both renames everywhere", &all, || {
        all.iter().all(|d| {
            member(d, &m1).unwrap().name == "Desk Mac 2"
                && member(d, &p1).unwrap().name == "Wen's phone 2"
        })
    })
    .await;
    hold(1_000, &all).await;
    for d in all {
        assert_eq!(member(d, &m1).unwrap().name, "Desk Mac 2", "{}", d.name);
        assert_eq!(member(d, &p1).unwrap().name, "Wen's phone 2", "{}", d.name);
        assert_eq!(member(d, &m2).unwrap().name, "Mac2", "{}", d.name);
        assert_eq!(member(d, &p2).unwrap().name, "Phone2", "{}", d.name);
        let g = d.node.group_state().unwrap();
        assert_eq!(g.my_person_name.as_deref(), Some("Alice"), "{}", d.name);
    }
    for (d, n) in [
        (&m1, "Desk Mac 2"),
        (&m2, "Mac2"),
        (&p1, "Wen's phone 2"),
        (&p2, "Phone2"),
    ] {
        assert_eq!(d.node.group_state().unwrap().this_name, n);
        assert_eq!(d.node.store().device_name(), n);
    }
    shut(&all).await;
}

// Case: two people (Alice = Mac1 + Phone1, Bob = Mac2 + Phone2); Mac1 sets Alice's team name to
// a device-like "WenXu Mac", then to "Wen".
// Expected: the team name is per person: every device shows "Wen" for Mac1 and Phone1 and "Bob"
// for Mac2 and Phone2; my_person_name is "Wen" on Phone1. No device name changes anywhere: the
// four lists are exactly Mac1, Mac2, Phone1, Phone2 before and after, and this_name on Phone1 is
// still "Phone1".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_name_changes_leave_every_device_name_alone() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    let before: Vec<_> = all.iter().map(|d| names_on(d)).collect();
    for d in all {
        assert_eq!(names_on(d), before[0], "{}", d.name);
    }
    m1.node.set_person_name("WenXu Mac").unwrap();
    m1.node.set_person_name("Wen").unwrap();
    let pname = |d: &Dev, o: &Dev| member(d, o).and_then(|m| m.person_name);
    settle(20, "team name everywhere", &all, || {
        all.iter().all(|d| {
            pname(d, &m1).as_deref() == Some("Wen") && pname(d, &p1).as_deref() == Some("Wen")
        })
    })
    .await;
    hold(1_000, &all).await;
    for d in all {
        assert_eq!(names_on(d), before[0], "{}", d.name);
        assert_eq!(pname(d, &m2).as_deref(), Some("Bob"), "{}", d.name);
        assert_eq!(pname(d, &p2).as_deref(), Some("Bob"), "{}", d.name);
    }
    let g = p1.node.group_state().unwrap();
    assert_eq!(g.my_person_name.as_deref(), Some("Wen"));
    assert_eq!(g.this_name, "Phone1");
    shut(&all).await;
}

// Case (old/new mix): two people; acting as an older build would, Mac1 signs a Rename of its own
// Phone1 ("Renamed by Mac1") into both logs, and Bob's Mac2 signs a Rename of Mac1 ("Renamed by
// Bob") into the shared log.
// Expected: the entries reach every device (each log holds them), but no name changes: every
// device still lists Phone1 "Phone1" and Mac1 "Mac1"; Phone1's this_name is "Phone1".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rename_signed_by_another_device_changes_nothing() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    let id_m1 = identity_of(&m1);
    let id_m2 = identity_of(&m2);
    let now = m1.node.store().now_hlc();
    let of_phone = lp_crypto::membership::sign_entry(
        &id_m1,
        lp_model::MemberOp::Rename {
            device: p1.node.device_id(),
            name: "Renamed by Mac1".into(),
        },
        now,
    );
    let of_mac = lp_crypto::membership::sign_entry(
        &id_m2,
        lp_model::MemberOp::Rename {
            device: m1.node.device_id(),
            name: "Renamed by Bob".into(),
        },
        now,
    );
    m1.node
        .store()
        .append_members(std::slice::from_ref(&of_phone))
        .unwrap();
    m1.node
        .store()
        .append_shared(std::slice::from_ref(&of_phone))
        .unwrap();
    m2.node
        .store()
        .append_shared(std::slice::from_ref(&of_mac))
        .unwrap();
    let has = |d: &Dev, id| d.node.store().shared_log().unwrap().iter().any(|e| e.id == id);
    settle(20, "the foreign renames reach every log", &all, || {
        all.iter()
            .all(|d| has(d, of_phone.id) && has(d, of_mac.id))
            && [&m1, &p1].iter().all(|d| {
                d.node
                    .store()
                    .membership_log()
                    .unwrap()
                    .iter()
                    .any(|e| e.id == of_phone.id)
            })
    })
    .await;
    hold(1_000, &all).await;
    for d in all {
        assert_eq!(member(d, &p1).unwrap().name, "Phone1", "{}", d.name);
        assert_eq!(member(d, &m1).unwrap().name, "Mac1", "{}", d.name);
    }
    assert_eq!(p1.node.group_state().unwrap().this_name, "Phone1");
    assert_eq!(m1.node.group_state().unwrap().this_name, "Mac1");
    shut(&all).await;
}

// Case: Mac1 + Phone1 are one person (no shared group). Mac1 is shut down; Phone1 renames itself
// "Phone One" (only My devices hear of it) and shuts down. Mac1 starts again and admits Bob's
// Mac2 as a new person: Mac1 adds Phone1 to the new shared group under the name it knows
// ("Phone1"). Then Phone1 starts again.
// Expected: Phone1 corrects its own entry in the shared group: Mac2 lists Phone1 as "Phone One"
// (as do Mac1 and Phone1), and every device's shared log derives "Phone One".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stale_name_in_a_log_is_corrected_by_the_device_itself() {
    let root = tmp();
    let mut m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let mut p1 = phone("Phone1", root.path()).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    settle(20, "Mac1 and Phone1 connected", &[&m1, &p1], || {
        m1.online() == 1 && p1.online() == 1
    })
    .await;
    m1.node.shutdown().await;
    p1.node.rename_this_device("Phone One").unwrap();
    p1.node.shutdown().await;
    m1.restart(fast()).await;
    new_person(&m1, &m2, "Bob").await.unwrap();
    let p1_id = p1.node.device_id();
    let shared_name = move |d: &Dev| {
        lp_crypto::membership::derive(&d.node.store().shared_log().unwrap())
            .member(&p1_id)
            .map(|m| m.name.clone())
    };
    settle(20, "Mac2 knows Phone1", &[&m1, &m2], || shared_name(&m2).is_some()).await;
    assert_eq!(shared_name(&m2).as_deref(), Some("Phone1"));
    p1.restart(fast()).await;
    let all = [&m1, &m2, &p1];
    settle(30, "Phone One everywhere", &all, || {
        all.iter().all(|d| {
            member(d, &p1).is_some_and(|m| m.name == "Phone One")
                && shared_name(d).as_deref() == Some("Phone One")
        })
    })
    .await;
    shut(&all).await;
}

// Case: a new device renamed to "Kitchen iPad" before it joins Mac1's My devices with "Add my
// device" (invite); later it leaves and joins again with the password and Mac1's code; Mac1 has
// the team name "Alice" and renamed itself "Studio Mac" before.
// Expected: after each join every device lists "Kitchen iPad" and "Studio Mac"; the joiner's
// this_name stays "Kitchen iPad"; it shares the person name "Alice" (my_person_name "Alice").
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn add_my_device_leave_and_rejoin_keep_each_device_name() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let ipad = phone("iPad", root.path()).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    m1.node.rename_this_device("Studio Mac").unwrap();
    ipad.node.rename_this_device("Kitchen iPad").unwrap();
    link(&m1, &ipad).await;
    let all = [&m1, &ipad];
    let ok = || {
        all.iter().all(|d| {
            member(d, &ipad).is_some_and(|m| !m.removed && m.name == "Kitchen iPad")
                && member(d, &m1).is_some_and(|m| m.name == "Studio Mac")
        })
    };
    settle(20, "names after Add my device", &all, ok).await;
    let g = ipad.node.group_state().unwrap();
    assert_eq!(g.this_name, "Kitchen iPad");
    assert_eq!(g.my_person_name.as_deref(), Some("Alice"));
    ipad.node.leave_group().await.unwrap();
    settle(20, "iPad left", &all, || {
        !ipad.in_group() && member(&m1, &ipad).is_some_and(|m| m.removed)
    })
    .await;
    assert_eq!(ipad.node.store().device_name(), "Kitchen iPad");
    ipad.join_mine(&m1, PW).await.unwrap();
    settle(20, "names after joining again", &all, ok).await;
    let g = ipad.node.group_state().unwrap();
    assert_eq!(g.this_name, "Kitchen iPad");
    assert_eq!(g.my_person_name.as_deref(), Some("Alice"));
    shut(&all).await;
}

// ================================================================== device codes

// Case: Mac1, Mac2 and Phone1 are one person; Phone2 tries to join through Phone1 with a code
// nobody issued ("ZZZZ-ZZZZ") and the right password, then with Phone1's real code.
// Expected: first WrongDeviceCode, Phone2 in no group, the 3 still list 3, Phone1 counts
// join_failures 1; then the real code works and all 4 list 4.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_device_code_then_the_right_one() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    let real = p1.node.new_device_code().unwrap();
    let addr = p1.addr().await;
    assert_eq!(
        p2.node
            .join_as(
                &addr,
                PW,
                JoinChoice::MyDevice {
                    code: "ZZZZ-ZZZZ".into()
                }
            )
            .await,
        Err(CoreError::WrongDeviceCode)
    );
    assert!(!p2.in_group());
    wait_until(5, "failure counted", || {
        p1.node.group_state().unwrap().join_failures == 1
    })
    .await;
    let three = ids(&[&m1, &m2, &p1]);
    assert_eq!(current(&p1), three);
    p2.node
        .join_as(&addr, PW, JoinChoice::MyDevice { code: real })
        .await
        .unwrap();
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(20, "four", &all, || all_list(&all, &want)).await;
    shut(&all).await;
}

// Case: Mac1 founds; Mac1 issues one code; Mac2 joins with it; then Phone1 tries the same code
// at Mac1.
// Expected: the reused code → WrongDeviceCode; Phone1 in no group; Mac1 and Mac2 list exactly 2.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reused_device_code_is_refused() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    let code = m1.node.new_device_code().unwrap();
    let addr = m1.addr().await;
    m2.node
        .join_as(&addr, PW, JoinChoice::MyDevice { code: code.clone() })
        .await
        .unwrap();
    assert_eq!(
        p1.node
            .join_as(&addr, PW, JoinChoice::MyDevice { code })
            .await,
        Err(CoreError::WrongDeviceCode)
    );
    assert!(!p1.in_group());
    let two = ids(&[&m1, &m2]);
    wait_until(10, "both list 2", || {
        current(&m1) == two && current(&m2) == two
    })
    .await;
    shut(&[&m1, &m2, &p1]).await;
}

// Case: Mac2 (already Mac1's device) issues a code and cancels it; Phone1 tries it at Mac2.
// Expected: WrongDeviceCode; Phone1 not in a group; Mac2 still lists 2.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelled_device_code_is_refused() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    let code = m2.node.new_device_code().unwrap();
    m2.node.cancel_device_code();
    assert_eq!(
        p1.node
            .join_as(&m2.addr().await, PW, JoinChoice::MyDevice { code })
            .await,
        Err(CoreError::WrongDeviceCode)
    );
    assert!(!p1.in_group());
    assert_eq!(current(&m2).len(), 2);
    shut(&[&m1, &m2, &p1]).await;
}

// Case: one person (Mac1, Mac2); Mac1 issues a code; Phone1 uses that code at Mac2 (the same
// person's other device). Then Phone1 uses it at Mac1.
// Expected: at Mac2 → WrongDeviceCode (a code works only on the device that shows it); at
// Mac1 the same code still works (not used up), Phone1 becomes Mac1's person's device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn device_code_only_works_on_the_device_that_issued_it() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    let code = m1.node.new_device_code().unwrap();
    assert_eq!(
        p1.node
            .join_as(
                &m2.addr().await,
                PW,
                JoinChoice::MyDevice { code: code.clone() }
            )
            .await,
        Err(CoreError::WrongDeviceCode)
    );
    assert!(!p1.in_group());
    p1.node
        .join_as(&m1.addr().await, PW, JoinChoice::MyDevice { code })
        .await
        .unwrap();
    assert_eq!(person(&p1), m1.node.device_id());
    shut(&[&m1, &m2, &p1]).await;
}

// Case: Alice (Mac1, founder) and Bob (Mac2, new person via Mac1). Bob's Mac2 issues an "Add my
// device" invite; Phone2 tries it at Mac1 (Alice's device, with the team password); then at
// Mac2 (join_with_invite).
// Expected: at Mac1 → WrongDeviceCode, Phone2 in no group, Mac1 lists 2; at Mac2 it works and
// Phone2 is Bob's device (person = Mac2's id), never Alice's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_persons_code_does_not_work_at_my_device() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    new_person(&m1, &m2, "Bob").await.unwrap();
    let code = m2.node.new_invite(true).unwrap().code;
    assert_eq!(
        p2.node
            .join_as(
                &m1.addr().await,
                PW,
                JoinChoice::MyDevice { code: code.clone() }
            )
            .await,
        Err(CoreError::WrongDeviceCode)
    );
    assert!(!p2.in_group());
    assert_eq!(current(&m1).len(), 2);
    p2.node
        .join_with_invite(&m2.addr().await, &code, None)
        .await
        .unwrap();
    assert_eq!(person(&p2), m2.node.device_id());
    let all = [&m1, &m2, &p2];
    let want = ids(&all);
    settle(20, "three listed", &all, || all_list(&all, &want)).await;
    assert_eq!(member(&m1, &p2).unwrap().person, m2.node.device_id());
    shut(&all).await;
}

// ================================================================== passwords

// Case: Mac1, Mac2, Phone1 one person; Phone2 tries to join through Mac2 with a wrong password
// (and a valid code), then the right one with the same code.
// Expected: WrongPassword; Mac2 counts join_failures 1 and emits JoinAttemptFailed{attempts:1};
// the code is not used up: the right password with it works; all 4 list 4.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_password_then_right_with_four_devices() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    let code = m2.node.new_device_code().unwrap();
    let addr = m2.addr().await;
    assert_eq!(
        p2.node
            .join_as(
                &addr,
                "not the password!",
                JoinChoice::MyDevice { code: code.clone() }
            )
            .await,
        Err(CoreError::WrongPassword)
    );
    wait_event(5, "attempt reported", &m2.events, |e| match e {
        CoreEvent::JoinAttemptFailed { attempts } => Some(*attempts),
        _ => None,
    })
    .await;
    assert_eq!(m2.node.group_state().unwrap().join_failures, 1);
    assert!(!p2.in_group());
    p2.node
        .join_as(&addr, PW, JoinChoice::MyDevice { code })
        .await
        .unwrap();
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(20, "four", &all, || all_list(&all, &want)).await;
    shut(&all).await;
}

// Case: one person, every device joined with the typed password.
// Expected: "Show password" gives PW on all 4; password_known true on all 4.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reveal_password_on_each_of_four() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    for d in all {
        assert_eq!(
            d.node.reveal_password().unwrap().as_deref(),
            Some(PW),
            "{}",
            d.name
        );
        assert!(d.node.group_state().unwrap().password_known, "{}", d.name);
    }
    shut(&all).await;
}

// Case: Mac1, Mac2, Phone1 one person, connected; Phone1 (a phone) changes the password; then
// Phone2 joins through Mac2: first with the old password, then the new one.
// Expected: Mac1, Mac2, Phone1 reach epoch Some(2); "Show password": Phone1 = NEW_PW, Mac1 and
// Mac2 None (not typed there); old password → WrongPassword; new → admitted at epoch 2 and its
// "Show password" is NEW_PW; all 4 list 4.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_change_then_fourth_device_old_vs_new() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    let three = [&m1, &m2, &p1];
    settle(20, "three connected", &three, || {
        three.iter().all(|d| d.online() == 2)
    })
    .await;
    p1.node.change_password(NEW_PW).await.unwrap();
    settle(15, "epoch 2 on the three", &three, || {
        three
            .iter()
            .all(|d| d.node.group_state().unwrap().epoch == Some(2))
    })
    .await;
    assert_eq!(p1.node.reveal_password().unwrap().as_deref(), Some(NEW_PW));
    assert_eq!(m1.node.reveal_password().unwrap(), None);
    assert_eq!(m2.node.reveal_password().unwrap(), None);
    assert_eq!(
        p2.join_mine(&m2, PW).await.unwrap_err(),
        CoreError::WrongPassword
    );
    p2.join_mine(&m2, NEW_PW).await.unwrap();
    assert_eq!(p2.node.group_state().unwrap().epoch, Some(2));
    assert_eq!(p2.node.reveal_password().unwrap().as_deref(), Some(NEW_PW));
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(20, "four", &all, || {
        all_list(&all, &want) && all.iter().all(|d| d.online() == 3)
    })
    .await;
    shut(&all).await;
}

// Case: two people; Alice's Mac1 changes the team password; then a fifth device (Mac3) tries to
// join through Mac1 as a new person with the old and then the new password.
// Expected: Phone1 (Alice's) reaches epoch Some(2); Bob's devices are unaffected: shared epoch
// stays Some(1) on all 4 and they stay connected (3 online each); old password →
// WrongPassword; new → Mac3 joins, and every device lists 5 current members, 3 persons.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_change_in_a_team_then_a_new_person_joins() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    m1.node.change_password(NEW_PW).await.unwrap();
    let all = [&m1, &m2, &p1, &p2];
    settle(15, "Phone1 epoch 2", &all, || {
        p1.node.group_state().unwrap().epoch == Some(2)
    })
    .await;
    for d in all {
        assert_eq!(
            d.node.group_state().unwrap().shared_epoch,
            Some(1),
            "{}",
            d.name
        );
    }
    settle(10, "still connected", &all, || {
        all.iter().all(|d| d.online() == 3)
    })
    .await;
    let m3 = mac("Mac3", root.path()).await;
    assert_eq!(
        new_person(&m1, &m3, "Cleo").await.unwrap_err(),
        CoreError::WrongPassword
    );
    m3.node
        .join_as(
            &m1.addr().await,
            NEW_PW,
            JoinChoice::NewPerson {
                name: Some("Cleo".into()),
            },
        )
        .await
        .unwrap();
    let five = [&m1, &m2, &p1, &p2, &m3];
    let want = ids(&five);
    settle(30, "five listed", &five, || all_list(&five, &want)).await;
    for d in five {
        assert_eq!(persons(d).len(), 3, "{}", d.name);
    }
    shut(&five).await;
}

// ================================================================== concurrency

// Case: Mac1 + Mac2 one person; at the same time Phone1 joins through Mac1 and Phone2 through
// Mac2.
// Expected: both joins succeed; every device lists the same 4 current members, all of Mac1's
// person; the My devices membership logs on all 4 are identical (same entries).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_joins_through_two_admitters_converge() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    settle(10, "macs connected", &[&m1, &m2], || m1.online() == 1).await;
    let (a, b) = tokio::join!(p1.join_mine(&m1, PW), p2.join_mine(&m2, PW));
    a.unwrap();
    b.unwrap();
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(20, "converged", &all, || {
        all_list(&all, &want) && all.iter().all(|d| plog(d) == plog(&m1))
    })
    .await;
    for d in all {
        assert_eq!(persons(d), BTreeSet::from([m1.node.device_id()]));
    }
    shut(&all).await;
}

// Case: Mac1 founds ("Alice"); at the same moment Phone1 joins through Mac1 as Alice's device
// and Mac2 joins through Mac1 as new person "Bob"; then Phone2 links to Mac2.
// Expected: both concurrent joins succeed; all 4 list 4 current members and 2 persons
// (Mac1+Phone1 Alice, Mac2+Phone2 Bob).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_my_device_and_new_person_through_one_admitter() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    let (a, b) = tokio::join!(p1.join_mine(&m1, PW), new_person(&m1, &m2, "Bob"));
    a.unwrap();
    b.unwrap();
    link(&m2, &p2).await;
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(30, "converged", &all, || all_list(&all, &want)).await;
    for d in all {
        assert_eq!(
            member(d, &p1).unwrap().person,
            m1.node.device_id(),
            "{}",
            d.name
        );
        assert_eq!(
            member(d, &p2).unwrap().person,
            m2.node.device_id(),
            "{}",
            d.name
        );
        assert_eq!(persons(d).len(), 2, "{}", d.name);
    }
    shut(&all).await;
}

// ================================================================== removal

// Case: one person, four devices; Phone2 (a phone, not the founder) removes Mac1 (the founder).
// Expected: equal trust: the removal works; Mac1 learns it (group_state.removed, exactly 1
// RemovedFromGroup, phase RemovedFromGroup); Mac2, Phone1, Phone2 list exactly the 3 of them
// as current and Mac1 as removed; they stay connected (2 online each); password change
// recommended on Phone2 only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_removes_the_founder_mac() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    p2.node.remove_member(&m1.node.device_id()).unwrap();
    let rest = [&m2, &p1, &p2];
    let want = ids(&rest);
    settle(15, "Mac1 told, others converge", &all, || {
        m1.node.group_state().unwrap().removed
            && all_list(&rest, &want)
            && rest.iter().all(|d| removed_on(d, &m1))
    })
    .await;
    assert_eq!(removed_events(&m1), 1);
    assert_eq!(
        m1.node.sync_status().unwrap().phase,
        SyncPhase::RemovedFromGroup
    );
    settle(10, "remaining connected", &rest, || {
        rest.iter().all(|d| d.online() == 2)
    })
    .await;
    assert_eq!(m1.online(), 0);
    assert!(p2.node.group_state().unwrap().password_change_recommended);
    assert!(!m2.node.group_state().unwrap().password_change_recommended);
    assert!(!p1.node.group_state().unwrap().password_change_recommended);
    shut(&all).await;
}

// Case: two people; Bob's Mac2 tries to remove Alice's Phone1 alone (since 28 Nov 2026
// teammates are removed only as a whole person); then Mac2 removes Alice (remove_person).
// Expected: the single-device removal is refused (Invalid) and changes nothing: all four stay
// current members of the shared group on every device (checked for 2 s). Removing Alice
// returns 2: Mac1 and Phone1 leave the shared group (in_shared false) and stay out (checked for
// 2 s), stay linked to each other (each lists the other, not removed); Bob's devices list
// neither as current and Alice's list no Bob device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_persons_mac_cannot_remove_my_phone_alone() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    let r = m2.node.remove_member(&p1.node.device_id());
    assert!(matches!(r, Err(CoreError::Invalid(_))), "{r:?}");
    let want = ids(&all);
    hold(2000, &all).await;
    for d in all {
        assert!(d.node.group_state().unwrap().in_shared, "{}", d.name);
        assert_eq!(shared_current(d), want, "{}", d.name);
    }
    assert_eq!(m2.node.remove_person(&person(&m1)).unwrap(), 2);
    settle(15, "Alice out of the team", &all, || {
        !p1.node.group_state().unwrap().in_shared
            && !m1.node.group_state().unwrap().in_shared
            && !sees(&m2, &p1)
            && !sees(&p2, &p1)
            && !sees(&m2, &m1)
            && !sees(&p1, &m2)
            && !sees(&p1, &p2)
    })
    .await;
    hold(2000, &all).await;
    assert!(!p1.node.group_state().unwrap().in_shared, "stays out");
    assert!(!m1.node.group_state().unwrap().in_shared, "stays out");
    assert!(
        !sees(&m2, &p1) && !sees(&p2, &p1),
        "Bob's devices never list it again"
    );
    assert!(!sees(&p1, &m2) && !sees(&p1, &p2));
    assert!(
        sees(&m1, &p1) && sees(&p1, &m1),
        "Alice's devices stay linked"
    );
    for d in [&m1, &p1] {
        let g = d.node.group_state().unwrap();
        assert!(g.in_group && !g.removed, "{}", d.name);
    }
    shut(&all).await;
}

// Case: one person; Phone2's network goes off; Mac1 removes Phone2; Mac1 writes a note; Phone2's
// network returns.
// Expected: Mac2, Phone1 learn the removal while Phone2 is away (3 current members on Mac1,
// Mac2, Phone1); Phone2 learns it on reconnect: removed, exactly 1 RemovedFromGroup event, phase
// RemovedFromGroup; Phone2 never gets the note written after; the remaining 3 stay connected
// (2 online each) and Phone2 has 0 online.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removal_while_offline_then_back() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    p2.node.set_network_allowed(false);
    settle(10, "Phone2 away", &all, || {
        p2.online() == 0 && m1.online() == 2
    })
    .await;
    m1.node.remove_member(&p2.node.device_id()).unwrap();
    let after = m1.note("after removing Phone2");
    let rest = [&m1, &m2, &p1];
    let want = ids(&rest);
    settle(15, "the three converge", &all, || all_list(&rest, &want)).await;
    assert!(!p2.node.group_state().unwrap().removed, "cannot know yet");
    p2.node.set_network_allowed(true);
    settle(15, "Phone2 told", &all, || {
        p2.node.group_state().unwrap().removed
    })
    .await;
    hold(1000, &all).await;
    assert_eq!(removed_events(&p2), 1);
    assert_eq!(
        p2.node.sync_status().unwrap().phase,
        SyncPhase::RemovedFromGroup
    );
    assert!(!p2.has(&after));
    assert!(rest.iter().all(|d| d.online() == 2));
    assert_eq!(p2.online(), 0);
    wait_until(10, "Mac2 and Phone1 have the note", || {
        m2.has(&after) && p1.has(&after)
    })
    .await;
    shut(&all).await;
}

// Case: one person; Phone2 is shut down; Mac2 removes it; Phone2 starts again (restart, same
// data and keychain).
// Expected: after the restart Phone2 learns it was removed (removed true, phase
// RemovedFromGroup); the other 3 list exactly 3 current members.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_while_shut_down_learns_it_after_restart() {
    let root = tmp();
    let [m1, m2, p1, mut p2] = one_person(root.path()).await;
    p2.node.shutdown().await;
    m2.node.remove_member(&p2.node.device_id()).unwrap();
    let rest = [&m1, &m2, &p1];
    let want = ids(&rest);
    settle(15, "three converge", &rest, || all_list(&rest, &want)).await;
    p2.restart(fast()).await;
    p2.port().await;
    let all = [&m1, &m2, &p1, &p2];
    settle(15, "Phone2 told after restart", &all, || {
        p2.node.group_state().unwrap().removed
    })
    .await;
    assert_eq!(
        p2.node.sync_status().unwrap().phase,
        SyncPhase::RemovedFromGroup
    );
    assert!(all_list(&rest, &want));
    shut(&all).await;
}

// Case: one person; Mac1 removes Phone2; Phone2 learns it; Phone2 joins again through Phone1
// with the unchanged password and Phone1's code.
// Expected: Phone2 is a current member again on all 4 (4 current, none removed), not removed
// itself, same device id (no duplicate: 4 members in total on every device), connected to 3,
// and gets a note written while it was out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_phone_rejoins_through_the_other_phone() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    m1.node.remove_member(&p2.node.device_id()).unwrap();
    settle(10, "Phone2 told", &all, || {
        p2.node.group_state().unwrap().removed
    })
    .await;
    let missed = m2.note("written while Phone2 was out");
    p2.join_mine(&p1, PW).await.unwrap();
    let want = ids(&all);
    settle(20, "four again", &all, || {
        all_list(&all, &want) && all.iter().all(|d| d.online() == 3)
    })
    .await;
    for d in all {
        assert_eq!(members(d).len(), 4, "{}", d.name);
    }
    assert!(!p2.node.group_state().unwrap().removed);
    wait_until(10, "catches up", || p2.has(&missed)).await;
    shut(&all).await;
}

// Case: two people; Alice's Mac1 removes Bob's person (remove_person with Mac2's person id).
// Expected: returns 2; Mac2 and Phone2 leave the shared group (in_shared false) and stay linked
// to each other (each lists the other as current, in_group true, not removed); Mac1 and Phone1
// list only Mac1 and Phone1 as current, 1 person; Mac2 and Phone2 list only each other.
// Both removals are signed together (consecutive times in Mac1's shared log): signed apart,
// Phone2 could hear only Mac2's and put it back as its person's device before its own arrives.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_person_takes_both_of_bobs_devices() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    assert_eq!(m1.node.remove_person(&person(&m2)).unwrap(), 2);
    let mut removals: Vec<(u64, DeviceId)> = m1
        .node
        .store()
        .shared_log()
        .unwrap()
        .iter()
        .filter_map(|e| match e.op {
            lp_model::MemberOp::Remove { device } => Some((e.hlc.0, device)),
            _ => None,
        })
        .collect();
    removals.sort();
    assert_eq!(removals.len(), 2);
    assert_eq!(removals[1].0, removals[0].0 + 1, "signed together");
    assert_eq!(
        removals.iter().map(|r| r.1).collect::<BTreeSet<_>>(),
        ids(&[&m2, &p2])
    );
    let alice = ids(&[&m1, &p1]);
    let bob = ids(&[&m2, &p2]);
    settle(20, "split in two", &all, || {
        !m2.node.group_state().unwrap().in_shared
            && !p2.node.group_state().unwrap().in_shared
            && current(&m1) == alice
            && current(&p1) == alice
            && current(&m2) == bob
            && current(&p2) == bob
    })
    .await;
    for d in [&m2, &p2] {
        let g = d.node.group_state().unwrap();
        assert!(g.in_group && !g.removed, "{}", d.name);
    }
    assert_eq!(persons(&m1).len(), 1);
    assert_eq!(persons(&p1).len(), 1);
    shut(&all).await;
}

// Case: two people; Bob's Phone2 (a phone) removes Alice's person.
// Expected: returns 2; Mac1 and Phone1 are out of the shared group and still linked (list each
// other); Bob's two list only each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_person_from_a_phone() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    assert_eq!(p2.node.remove_person(&person(&m1)).unwrap(), 2);
    let alice = ids(&[&m1, &p1]);
    let bob = ids(&[&m2, &p2]);
    settle(20, "split in two", &all, || {
        !m1.node.group_state().unwrap().in_shared
            && !p1.node.group_state().unwrap().in_shared
            && current(&m1) == alice
            && current(&p1) == alice
            && current(&m2) == bob
            && current(&p2) == bob
    })
    .await;
    assert!(m1.in_group() && p1.in_group());
    shut(&all).await;
}

// ================================================================== leaving

// Case: one person; Mac2 leaves (leave_group).
// Expected: Mac2: in no group, not removed, 0 RemovedFromGroup events, phase NoGroup; Mac1,
// Phone1, Phone2 list exactly the 3 of them as current and Mac2 as removed, 2 online each.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_leaves_one_person_group() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    m2.node.leave_group().await.unwrap();
    let rest = [&m1, &p1, &p2];
    let want = ids(&rest);
    settle(15, "the rest converge", &all, || {
        all_list(&rest, &want) && rest.iter().all(|d| removed_on(d, &m2) && d.online() == 2)
    })
    .await;
    let g = m2.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed);
    assert_eq!(removed_events(&m2), 0);
    assert_eq!(m2.node.sync_status().unwrap().phase, SyncPhase::NoGroup);
    shut(&all).await;
}

// Case: two people; Bob's Phone2 leaves (leave_group).
// Expected: Phone2 in no group, not removed; Mac2 lists Phone2 as removed; Mac1, Phone1, Mac2
// list exactly Mac1, Phone1, Mac2 as current; Mac2 stays in the team (in_shared), 2 persons on
// the three.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_leaves_a_two_person_team() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    p2.node.leave_group().await.unwrap();
    let rest = [&m1, &m2, &p1];
    let want = ids(&rest);
    settle(20, "the rest converge", &all, || all_list(&rest, &want)).await;
    let g = p2.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed && !g.in_shared);
    assert!(removed_on(&m2, &p2));
    assert!(m2.node.group_state().unwrap().in_shared);
    for d in rest {
        assert_eq!(persons(d).len(), 2, "{}", d.name);
    }
    shut(&all).await;
}

// Case: two people; Alice's Mac1 sends Bob's Phone2 an "Add my device" nearby invitation and
// Phone2 accepts: it becomes Alice's device, so it alone leaves Bob's My devices and the shared
// group (and comes back into it as Alice's). Bob's Mac2 sees Phone2 leave his My devices and may
// sign its removal from the shared group before it sees Phone2 there as Alice's.
// Expected: Mac1 sees Joined; Phone2's person becomes Alice's; in every device's shared-group
// log Phone2 is a current member with person Alice and all four are current members; all four
// are in the team; Mac2 lists Phone2 as Alice's. That stays so for 2 s (checked every 250 ms):
// Mac1, Phone1, Mac2 and Phone2 in the team, Phone2 Alice's in every log; Mac2 lists 2 persons.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_teammates_phone_becomes_my_device_by_invitation() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    let alice = m1.node.device_id();
    browse_all(&all);
    let inst = p2.node.discovery_info().expect("advertised").instance_name;
    let out = m1.node.invite_as(&inst, true).await.unwrap();
    wait_until(10, "invitation shown", || {
        p2.node.pending_invite().is_some()
    })
    .await;
    let id = p2.node.pending_invite().unwrap().id;
    p2.node.answer_invite(id, true, None).await.unwrap();
    assert_eq!(
        invite_answer(&m1, out.id).await.0,
        lp_model::InviteOutcome::Joined
    );
    let want = ids(&all);
    let moved = || {
        person(&p2) == alice
            && all.iter().all(|d| {
                d.node.group_state().unwrap().in_shared
                    && shared_current(d) == want
                    && shared_person(d, &p2) == Some(alice)
            })
            && member(&m2, &p2).is_some_and(|m| !m.removed && m.person == alice)
    };
    settle(20, "Phone2 is Alice's in the team on all four", &all, moved).await;
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(2000) {
        browse_all(&all);
        for d in all {
            assert!(
                d.node.group_state().unwrap().in_shared,
                "{} stays in the team",
                d.name
            );
            assert_eq!(
                shared_person(d, &p2),
                Some(alice),
                "Phone2 stays Alice's on {}",
                d.name
            );
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    assert!(moved());
    assert_eq!(persons(&m2).len(), 2);
    shut(&all).await;
}

// Case: one person; Phone2, then Phone1, then Mac2 leave, one after another, until Mac1 is the
// last one; then a new phone (Phone3) joins Mac1.
// Expected: after each leave the leaver is in no group and the remaining devices list exactly
// the remaining ones; Mac1 ends with 1 current member (itself), still in_group, epoch Some(1);
// Phone3 joins with PW and Mac1's code and both list 2 current members.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everyone_but_the_last_leaves() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    p2.node.leave_group().await.unwrap();
    let r = [&m1, &m2, &p1];
    let w = ids(&r);
    settle(15, "3 left", &all, || all_list(&r, &w)).await;
    p1.node.leave_group().await.unwrap();
    let r = [&m1, &m2];
    let w = ids(&r);
    settle(15, "2 left", &all, || all_list(&r, &w)).await;
    m2.node.leave_group().await.unwrap();
    let w = ids(&[&m1]);
    settle(15, "Mac1 alone", &all, || current(&m1) == w).await;
    for d in [&m2, &p1, &p2] {
        assert!(!d.in_group(), "{}", d.name);
    }
    let g = m1.node.group_state().unwrap();
    assert!(g.in_group && !g.removed);
    assert_eq!(g.epoch, Some(1));
    let p3 = phone("Phone3", root.path()).await;
    p3.join_mine(&m1, PW).await.unwrap();
    let two = ids(&[&m1, &p3]);
    settle(10, "Phone3 in", &[&m1, &p3], || {
        current(&m1) == two && current(&p3) == two
    })
    .await;
    shut(&[&m1, &m2, &p1, &p2, &p3]).await;
}

// Case: one person; Mac2 leaves; Mac2 then joins again through Phone2 with PW and Phone2's code.
// Expected: Mac2 is a current member again on all 4 (4 current everywhere), 3 online each.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_mac_that_left_joins_again_through_a_phone() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    m2.node.leave_group().await.unwrap();
    settle(15, "others see it gone", &all, || {
        !sees(&m1, &m2) && !sees(&p2, &m2)
    })
    .await;
    m2.join_mine(&p2, PW).await.unwrap();
    let want = ids(&all);
    settle(20, "four again", &all, || {
        all_list(&all, &want) && all.iter().all(|d| d.online() == 3)
    })
    .await;
    shut(&all).await;
}

// ================================================================== edge cases

// Case: one person, four devices; Phone2 tries to join through Mac1 again (another of my
// devices, with a fresh code); Mac2 tries a new-person join through Phone1.
// Expected: Phone2's join → Invalid("this device is already in a group"); Mac2's new-person
// join (into a shared group of its own group) is refused or changes nothing: in both cases
// every device still lists exactly the same 4 current members, 1 person, no shared group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn joining_a_group_you_are_already_in() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    assert_eq!(
        p2.join_mine(&m1, PW).await.unwrap_err(),
        CoreError::Invalid(ALREADY.into())
    );
    let _ = new_person(&p1, &m2, "Second me").await;
    hold(1500, &all).await;
    let want = ids(&all);
    for d in all {
        assert_eq!(current(d), want, "{}", d.name);
        assert_eq!(
            persons(d),
            BTreeSet::from([m1.node.device_id()]),
            "{}",
            d.name
        );
    }
    shut(&all).await;
}

// Case: Mac1, Mac2, Phone1 one person (all three list each other); Mac1 shuts down; Phone2 tries
// to join through Mac1's (now closed) address; then through Phone1.
// Expected: the first join fails with an Io error, Phone2 in no group; through Phone1 it works
// and Mac2, Phone1, Phone2 list 4 current members (Mac1 still a member, offline).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_through_an_unreachable_admitter_then_another() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    // Mac2 must have heard of Phone1 from Mac1 before Mac1 goes: it refuses a device it does not
    // know as a member (TC17), and with Mac1 gone nobody it accepts could tell it.
    let three = [&m1, &m2, &p1];
    let want3 = ids(&three);
    settle(15, "the three list each other", &three, || {
        all_list(&three, &want3)
    })
    .await;
    let code = m1.node.new_device_code().unwrap();
    let addr = m1.addr().await;
    m1.node.shutdown().await;
    let r = p2
        .node
        .join_as(&addr, PW, JoinChoice::MyDevice { code })
        .await;
    assert!(matches!(r, Err(CoreError::Io(_))), "{r:?}");
    assert!(!p2.in_group());
    p2.join_mine(&p1, PW).await.unwrap();
    let up = [&m2, &p1, &p2];
    let want = ids(&[&m1, &m2, &p1, &p2]);
    settle(20, "four listed on the three", &up, || all_list(&up, &want)).await;
    shut(&up).await;
}

// Case: Mac1, Mac2, Phone1 one person; Phone2 starts joining through a proxy to Mac1 that
// forwards nothing (the join hangs); Mac1 shuts down and the proxy closes the connection.
// Expected: the join ends with an error (not Ok) well before the 60 s join limit; Phone2 is in
// no group; Mac2 and Phone1 still list exactly 3 current members; Phone2 then joins through Mac2.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn admitter_shut_down_mid_join() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m1, PW).await.unwrap();
    let proxy = Proxy::start(m1.port().await).await;
    proxy.set_mode(ProxyMode::Blackhole);
    let code = m1.node.new_device_code().unwrap();
    let node = p2.node.clone();
    let paddr = proxy.addr();
    let start = Instant::now();
    let h = tokio::spawn(async move {
        node.join_as(&paddr, PW, JoinChoice::MyDevice { code })
            .await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    m1.node.shutdown().await;
    proxy.cut();
    let r = tokio::time::timeout(Duration::from_secs(20), h)
        .await
        .expect("join ends")
        .unwrap();
    assert!(r.is_err(), "{r:?}");
    assert!(start.elapsed() < Duration::from_secs(20));
    assert!(!p2.in_group());
    let three = ids(&[&m1, &m2, &p1]);
    assert_eq!(current(&m2), three);
    assert_eq!(current(&p1), three);
    p2.join_mine(&m2, PW).await.unwrap();
    let up = [&m2, &p1, &p2];
    let want = ids(&[&m1, &m2, &p1, &p2]);
    settle(20, "four listed", &up, || all_list(&up, &want)).await;
    shut(&up).await;
}

// Case: Mac1, Mac2, Phone1 one person; Phone1 restarts (same data, keychain); then Phone2
// joins through the restarted Phone1; then Mac2 restarts.
// Expected: Phone1 comes back in the group with 3 members; Phone2's join through it works; all
// 4 list 4 and after Mac2's restart all 4 are connected again (3 online each).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restarts_midway_through_pairing() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let mut m2 = mac("Mac2", root.path()).await;
    let mut p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(&m1, PW).await.unwrap();
    p1.join_mine(&m2, PW).await.unwrap();
    p1.restart(fast()).await;
    p1.port().await;
    assert!(p1.in_group());
    let three = [&m1, &m2, &p1];
    let w3 = ids(&three);
    settle(20, "three after restart", &three, || all_list(&three, &w3)).await;
    p2.join_mine(&p1, PW).await.unwrap();
    m2.restart(fast()).await;
    m2.port().await;
    let all = [&m1, &m2, &p1, &p2];
    let want = ids(&all);
    settle(20, "four connected", &all, || {
        all_list(&all, &want) && all.iter().all(|d| d.online() == 3)
    })
    .await;
    shut(&all).await;
}

// Case: one person, four devices; Phone2 is deleted and installed again (empty data directory,
// keychain kept), then joins again through Mac2 with PW and Mac2's code; then Mac1 removes the
// old Phone2 entry.
// Expected: right after the reinstall Phone2 is in no group and not removed (phase NoGroup).
// The device id lives in the data directory (Store::open), so the reinstalled phone is a new
// device: after the join every device lists 5 current entries (the old Phone2 id, never
// online again, plus the new one), and each live device has 3 online; after Mac1 removes the
// old entry all 4 list exactly the 4 live ids.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reinstall_with_surviving_keychain_rejoins_as_a_new_device() {
    let root = tmp();
    let [m1, m2, p1, mut p2] = one_person(root.path()).await;
    let old_id = p2.node.device_id();
    p2.reinstall(&root.path().join("Phone2-reinstalled")).await;
    p2.port().await;
    let g = p2.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed);
    assert_eq!(p2.node.sync_status().unwrap().phase, SyncPhase::NoGroup);
    assert_ne!(p2.node.device_id(), old_id);
    p2.join_mine(&m2, PW).await.unwrap();
    let all = [&m1, &m2, &p1, &p2];
    let mut five = ids(&all);
    five.insert(old_id);
    settle(20, "five entries, live ones connected", &all, || {
        all_list(&all, &five) && all.iter().all(|d| d.online() == 3)
    })
    .await;
    for d in [&m1, &m2, &p1] {
        let old = members(d).into_iter().find(|m| m.device == old_id).unwrap();
        assert!(!old.online, "{}", d.name);
    }
    m1.node.remove_member(&old_id).unwrap();
    let want = ids(&all);
    settle(15, "old entry removed everywhere", &all, || {
        all_list(&all, &want)
    })
    .await;
    shut(&all).await;
}

// Case: one person, four devices, all connected; Mac2 removes Phone1 while Phone1 has sessions
// with Mac1, Mac2 and Phone2 (each of them pushes the removal).
// Expected: Phone1 is told exactly once: 1 RemovedFromGroup event (counted 1.5 s after it
// knows), state removed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_event_is_emitted_once_with_three_peers() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    m2.node.remove_member(&p1.node.device_id()).unwrap();
    settle(10, "told", &all, || p1.node.group_state().unwrap().removed).await;
    hold(1500, &all).await;
    assert_eq!(removed_events(&p1), 1);
    shut(&all).await;
}

// Case: one person, four devices; Mac2 removes Phone1 (3 peers tell it); Phone1 joins again
// through Mac1 and is connected to the 3 others; then Phone2 removes Phone1 again; then Phone1
// is shut down and started again (it knows it is removed).
// Expected: exactly 1 RemovedFromGroup after the first removal (counted 1.5 s after it knows),
// exactly 2 in all after the second; none more after the restart (state still removed).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removed_event_once_per_removal_after_rejoining() {
    let root = tmp();
    let [m1, m2, mut p1, p2] = one_person(root.path()).await;
    m2.node.remove_member(&p1.node.device_id()).unwrap();
    {
        let all = [&m1, &m2, &p1, &p2];
        settle(10, "told", &all, || p1.node.group_state().unwrap().removed).await;
        hold(1500, &all).await;
    }
    assert_eq!(removed_events(&p1), 1);
    p1.join_mine(&m1, PW).await.unwrap();
    {
        let all = [&m1, &m2, &p1, &p2];
        let want = ids(&all);
        settle(20, "four again", &all, || {
            all_list(&all, &want) && all.iter().all(|d| d.online() == 3)
        })
        .await;
        p2.node.remove_member(&p1.node.device_id()).unwrap();
        settle(10, "told again", &all, || {
            p1.node.group_state().unwrap().removed
        })
        .await;
        hold(1500, &all).await;
    }
    assert_eq!(removed_events(&p1), 2);
    p1.restart(fast()).await;
    p1.port().await;
    let all = [&m1, &m2, &p1, &p2];
    hold(1500, &all).await;
    assert!(p1.node.group_state().unwrap().removed);
    assert_eq!(removed_events(&p1), 2);
    shut(&all).await;
}

// Case: a removed device tries membership operations: one person, Mac1 removes Phone2; Phone2
// then tries change_password, set_person_name, remove_member(Mac1).
// Expected: NotMember for each; nothing changes on the other 3 (3 current, epoch Some(1)).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_phone_cannot_change_the_group() {
    let root = tmp();
    let [m1, m2, p1, p2] = one_person(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    m1.node.remove_member(&p2.node.device_id()).unwrap();
    settle(10, "told", &all, || p2.node.group_state().unwrap().removed).await;
    assert_eq!(
        p2.node.change_password(NEW_PW).await,
        Err(CoreError::NotMember)
    );
    assert_eq!(
        p2.node.set_person_name("Mallory"),
        Err(CoreError::NotMember)
    );
    assert_eq!(
        p2.node.remove_member(&m1.node.device_id()),
        Err(CoreError::NotMember)
    );
    hold(800, &all).await;
    let rest = [&m1, &m2, &p1];
    let want = ids(&rest);
    for d in rest {
        assert_eq!(current(d), want);
        assert_eq!(d.node.group_state().unwrap().epoch, Some(1));
        assert_eq!(
            d.node.group_state().unwrap().my_person_name.as_deref(),
            Some("Alice")
        );
    }
    shut(&all).await;
}

// Case: two people; Bob's Mac2 is offline (network off) while Alice's Mac1 removes Bob's person;
// then Mac2's network returns.
// Expected: Phone2 (online) leaves the shared group at once; Mac2 learns it after coming back
// (in_shared false) and still lists Phone2 as current (Bob's My devices untouched); Alice's
// two list only each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_person_while_one_of_their_devices_is_offline() {
    let root = tmp();
    let [m1, m2, p1, p2] = two_people(root.path()).await;
    let all = [&m1, &m2, &p1, &p2];
    m2.node.set_network_allowed(false);
    settle(10, "Mac2 away", &all, || m2.online() == 0).await;
    assert_eq!(m1.node.remove_person(&person(&m2)).unwrap(), 2);
    settle(15, "Phone2 out", &all, || {
        !p2.node.group_state().unwrap().in_shared
    })
    .await;
    m2.node.set_network_allowed(true);
    let alice = ids(&[&m1, &p1]);
    let bob = ids(&[&m2, &p2]);
    settle(20, "Mac2 out too", &all, || {
        !m2.node.group_state().unwrap().in_shared
            && current(&m2) == bob
            && current(&p2) == bob
            && current(&m1) == alice
            && current(&p1) == alice
    })
    .await;
    shut(&all).await;
}
