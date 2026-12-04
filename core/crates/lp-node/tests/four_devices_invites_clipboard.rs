//! Two Macs and two iPhones end to end (real TCP on loopback, real crypto, real SQLite):
//! nearby invites, the shared group, discovery, clipboard sharing and the phone lifecycle.
//!
//! "Wen" owns Mac1 and Phone1, "Lin" owns Mac2 and Phone2 unless a test says otherwise.

mod common;

use common::*;
use lp_model::{CoreError, DeviceId, FavoriteKind, InviteOutcome, RecordId};
use lp_node::{Profile, Tuning};
use lp_store::{ClipContent, NewClip};
use std::path::Path;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn fast() -> Tuning {
    let mut t = tuning();
    t.invite_answer_timeout = Duration::from_secs(4);
    t.rotation_check_interval = Duration::from_millis(300);
    t
}

async fn mac(name: &str, root: &Path) -> Dev {
    let d = Dev::start_with(name, &root.join(name), Profile::Desktop, fast()).await;
    d.port().await;
    d
}

async fn phone(name: &str, root: &Path) -> Dev {
    let d = Dev::start_with(name, &root.join(name), Profile::Phone, fast()).await;
    d.port().await;
    d
}

/// Poll `cond`, re-feeding everyone's Bonjour results each round (tags change on joins).
async fn settle(secs: u64, what: &str, devs: &[&Dev], mut cond: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    let mut n = 0u32;
    loop {
        if n % 10 == 0 {
            browse_all(devs);
        }
        n += 1;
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

/// Link `b` to `a` as another device of `a`'s person ("Add my device" invite code).
async fn link(a: &Dev, b: &Dev) {
    let code = a.node.new_invite(true).unwrap().code;
    b.node
        .join_with_invite(&a.addr().await, &code, None)
        .await
        .unwrap();
}

fn inst(d: &Dev) -> String {
    d.node.discovery_info().expect("advertising").instance_name
}

/// `a` sends a nearby invitation to `b`; `b` answers; returns the inviter's outcome.
async fn nearby(a: &Dev, b: &Dev, accept: bool, name: &str) -> InviteOutcome {
    let out = a.node.invite(&inst(b)).await.unwrap();
    wait_until(10, "invitation shown", || b.node.pending_invite().is_some()).await;
    let p = b.node.pending_invite().unwrap();
    assert_eq!(p.number, out.number, "same two digits on both screens");
    let _ = b.node.answer_invite(p.id, accept, Some(name.into())).await;
    invite_answer(a, out.id).await.0
}

fn active_members(d: &Dev) -> Vec<DeviceId> {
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
}

fn ids(devs: &[&Dev]) -> Vec<DeviceId> {
    let mut v: Vec<_> = devs.iter().map(|d| d.node.device_id()).collect();
    v.sort();
    v
}

fn person(d: &Dev) -> DeviceId {
    d.node.group_state().unwrap().my_person
}

fn in_shared(d: &Dev) -> bool {
    d.node.group_state().unwrap().in_shared
}

fn team_note(d: &Dev, body: &str) -> RecordId {
    let s = d.node.store();
    let c = s.create_collection(&format!("Team {body}"), None).unwrap();
    s.set_collection_team(&c, true).unwrap();
    s.create_text(FavoriteKind::Text, None, body, Some(c))
        .unwrap()
}

/// Wen (Mac1 + Phone1) and Lin (Mac2 + Phone2), each linked; Mac1 invites Mac2 into a shared
/// group; waits until all four list all four and every device is connected to the 3 others.
async fn family(root: &Path) -> (Dev, Dev, Dev, Dev) {
    let m1 = mac("Mac1", root).await;
    let p1 = phone("Phone1", root).await;
    let m2 = mac("Mac2", root).await;
    let p2 = phone("Phone2", root).await;
    m1.node.create_team(PW, Some("Wen")).await.unwrap();
    m2.node
        .create_team("another horse battery", Some("Lin"))
        .await
        .unwrap();
    link(&m1, &p1).await;
    link(&m2, &p2).await;
    browse_all(&[&m1, &p1, &m2, &p2]);
    assert_eq!(nearby(&m1, &m2, true, "Lin").await, InviteOutcome::Joined);
    let all = [&m1, &p1, &m2, &p2];
    settle(20, "all four list all four and are connected", &all, || {
        all.iter()
            .all(|d| active_members(d) == ids(&all) && d.online() == 3)
    })
    .await;
    (m1, p1, m2, p2)
}

/// Mac1 makes a group; Mac2, Phone1, Phone2 are all its person's devices.
async fn one_person(root: &Path) -> (Dev, Dev, Dev, Dev) {
    let m1 = mac("Mac1", root).await;
    let p1 = phone("Phone1", root).await;
    let m2 = mac("Mac2", root).await;
    let p2 = phone("Phone2", root).await;
    m1.node.create_team(PW, Some("Wen")).await.unwrap();
    link(&m1, &m2).await;
    link(&m1, &p1).await;
    link(&m1, &p2).await;
    let all = [&m1, &p1, &m2, &p2];
    settle(20, "all connected", &all, || {
        all.iter().all(|d| d.online() == 3)
    })
    .await;
    (m1, p1, m2, p2)
}

async fn down(devs: &[&Dev]) {
    for d in devs {
        d.node.shutdown().await;
    }
}

fn copy(d: &Dev, text: &str) {
    d.node
        .store()
        .record_clip(NewClip::text(text))
        .unwrap()
        .expect("recorded");
}

fn copy_file(d: &Dev, path: &Path) -> RecordId {
    d.node
        .store()
        .record_clip(NewClip {
            content: ClipContent::File {
                path: path.to_path_buf(),
                bookmark: None,
                name_only: false,
                byte_size: None,
            },
            source_app: None,
            copied_at_ms: None,
        })
        .unwrap()
        .expect("recorded")
}

/// Texts in History received from another device (text, origin), sorted.
fn received(d: &Dev) -> Vec<(String, DeviceId)> {
    let mut v: Vec<_> = d
        .node
        .store()
        .history()
        .list("", 0, 1000)
        .unwrap()
        .into_iter()
        .filter_map(|c| c.from_device.map(|f| (c.text, f)))
        .collect();
    v.sort();
    v
}

fn has_clip(d: &Dev, t: &str) -> bool {
    received(d).iter().any(|(x, _)| x == t)
}

/// A phone's "Download automatically" size in MB (0: nothing downloads by itself).
fn set_auto_mb(d: &Dev, mb: i64) {
    let mut s = d.node.store().settings().unwrap();
    s.phone_auto_download_mb = mb;
    d.node.store().update_settings(&s).unwrap();
}

fn set_sharing(d: &Dev, on: bool) {
    let mut s = d.node.store().settings().unwrap();
    s.clipboard_sync = on;
    d.node.store().update_settings(&s).unwrap();
}

// ================================================================ nearby invites

// Case: Mac1 and Phone1, in no group, see each other; Mac1 invites Phone1; Phone1 accepts as "Ann".
// Expected: outcome Joined; both in_shared; 2 active members on each; different persons; Phone1's
// person name is "Ann"; nearby lists of both are empty afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mac_invites_phone_without_groups() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    browse_all(&[&m1, &p1]);
    assert_eq!(nearby(&m1, &p1, true, "Ann").await, InviteOutcome::Joined);
    assert!(in_shared(&m1) && in_shared(&p1));
    assert_eq!(active_members(&m1), ids(&[&m1, &p1]));
    assert_eq!(active_members(&p1), ids(&[&m1, &p1]));
    assert_ne!(person(&m1), person(&p1));
    assert_eq!(
        p1.node.group_state().unwrap().my_person_name.as_deref(),
        Some("Ann")
    );
    settle(10, "nearby lists empty", &[&m1, &p1], || {
        m1.node.nearby_devices().is_empty() && p1.node.nearby_devices().is_empty()
    })
    .await;
    down(&[&m1, &p1]).await;
}

// Case: Phone1 (no group) invites Mac2 (no group); Mac2 accepts; Phone1 then makes a Team favorite.
// Expected: Joined; both in_shared with exactly the two of them; the Team favorite reaches Mac2.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_invites_mac() {
    let root = tmp();
    let p1 = phone("Phone1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    browse_all(&[&p1, &m2]);
    assert_eq!(nearby(&p1, &m2, true, "Lin").await, InviteOutcome::Joined);
    assert_eq!(active_members(&m2), ids(&[&p1, &m2]));
    let n = team_note(&p1, "from the phone");
    settle(15, "Team favorite on Mac2", &[&p1, &m2], || m2.has(&n)).await;
    down(&[&p1, &m2]).await;
}

// Case: Phone1 invites Phone2 (both phones, no groups); Phone2 accepts; then Phone2 makes a Team
// favorite and an Only me favorite.
// Expected: Joined; Phone1 gets the Team favorite; the Only me one never reaches Phone1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_invites_phone() {
    let root = tmp();
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    browse_all(&[&p1, &p2]);
    assert_eq!(nearby(&p1, &p2, true, "Lin").await, InviteOutcome::Joined);
    assert_eq!(active_members(&p1), ids(&[&p1, &p2]));
    let t = team_note(&p2, "team from phone2");
    let private = p2.note("only me on phone2");
    settle(15, "Team favorite on Phone1", &[&p1, &p2], || p1.has(&t)).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!p1.has(&private));
    down(&[&p1, &p2]).await;
}

// Case: Mac1 (in its own group) sends Phone1 an "Add my device" nearby invitation (invite_as mine);
// Phone1 accepts; Mac1 makes an Only me note.
// Expected: Joined; Phone1 is the same person as Mac1; the incoming invite was flagged mine; the
// Only me note reaches Phone1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mac_adds_its_phone_with_a_nearby_invitation() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    m1.node.create_team(PW, Some("Wen")).await.unwrap();
    browse_all(&[&m1, &p1]);
    let out = m1.node.invite_as(&inst(&p1), true).await.unwrap();
    wait_until(10, "shown", || p1.node.pending_invite().is_some()).await;
    let p = p1.node.pending_invite().unwrap();
    assert!(p.mine);
    p1.node
        .answer_invite(p.id, true, None)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(invite_answer(&m1, out.id).await.0, InviteOutcome::Joined);
    assert_eq!(person(&p1), person(&m1));
    let n = m1.note("only me");
    settle(15, "Only me on my phone", &[&m1, &p1], || p1.has(&n)).await;
    down(&[&m1, &p1]).await;
}

// Case: Mac1 issues one "Add my device" code; Phone1 joins with it; Phone2 then tries the same code.
// Expected: Phone1 Ok; Phone2 Err(WrongDeviceCode) and not in a group; Mac1 lists exactly Mac1+Phone1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invite_code_used_twice() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, None).await.unwrap();
    let code = m1.node.new_invite(true).unwrap().code;
    p1.node
        .join_with_invite(&m1.addr().await, &code, None)
        .await
        .unwrap();
    let r = p2
        .node
        .join_with_invite(&m1.addr().await, &code, None)
        .await;
    assert!(matches!(r, Err(CoreError::WrongDeviceCode)), "{r:?}");
    assert!(!p2.in_group());
    assert_eq!(active_members(&m1), ids(&[&m1, &p1]));
    down(&[&m1, &p1, &p2]).await;
}

// Case: Mac1 issues a code and cancels it; Phone1 tries it. Then Mac1 issues code A, then code B
// (replacing A); Phone2 tries A, then B.
// Expected: cancelled code Err(WrongDeviceCode); code A Err(WrongDeviceCode); code B Ok; Mac1 lists
// Mac1+Phone2 only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelled_and_replaced_codes() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, None).await.unwrap();
    let c = m1.node.new_invite(true).unwrap().code;
    m1.node.cancel_device_code();
    let r = p1.node.join_with_invite(&m1.addr().await, &c, None).await;
    assert!(matches!(r, Err(CoreError::WrongDeviceCode)), "{r:?}");
    let a = m1.node.new_invite(true).unwrap().code;
    let b = m1.node.new_invite(true).unwrap().code;
    let r = p2.node.join_with_invite(&m1.addr().await, &a, None).await;
    assert!(matches!(r, Err(CoreError::WrongDeviceCode)), "{r:?}");
    p2.node
        .join_with_invite(&m1.addr().await, &b, None)
        .await
        .unwrap();
    assert!(!p1.in_group());
    assert_eq!(active_members(&m1), ids(&[&m1, &p2]));
    down(&[&m1, &p1, &p2]).await;
}

// Case: Mac1 issues one code; Phone1 and Phone2 join with it at the same moment.
// Expected: exactly one Ok and one Err(WrongDeviceCode); Mac1 lists itself and exactly the winner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_devices_race_for_one_code() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, None).await.unwrap();
    let code = m1.node.new_invite(true).unwrap().code;
    let addr = m1.addr().await;
    let (r1, r2) = tokio::join!(
        p1.node.join_with_invite(&addr, &code, None),
        p2.node.join_with_invite(&addr, &code, None)
    );
    assert_eq!(r1.is_ok() as u8 + r2.is_ok() as u8, 1, "{r1:?} {r2:?}");
    let (winner, loser, lr) = if r1.is_ok() {
        (&p1, &p2, r2)
    } else {
        (&p2, &p1, r1)
    };
    assert!(matches!(lr, Err(CoreError::WrongDeviceCode)), "{lr:?}");
    assert!(!loser.in_group());
    assert_eq!(active_members(&m1), ids(&[&m1, winner]));
    down(&[&m1, &p1, &p2]).await;
}

// Case: Mac1 (in a team) issues one "Invite family" code (new person); Phone1 and Phone2 join
// with it at the same moment.
// Expected: exactly one Ok and one Err(WrongDeviceCode); the winner is in the shared group, the
// loser in no group and not in the shared group; Mac1 lists itself and exactly the winner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_devices_race_for_one_family_code() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, Some("Wen")).await.unwrap();
    let code = m1.node.new_invite(false).unwrap().code;
    let addr = m1.addr().await;
    let (r1, r2) = tokio::join!(
        p1.node.join_with_invite(&addr, &code, Some("Ann".into())),
        p2.node.join_with_invite(&addr, &code, Some("Bea".into()))
    );
    assert_eq!(r1.is_ok() as u8 + r2.is_ok() as u8, 1, "{r1:?} {r2:?}");
    let (winner, loser, lr) = if r1.is_ok() {
        (&p1, &p2, r2)
    } else {
        (&p2, &p1, r1)
    };
    assert!(matches!(lr, Err(CoreError::WrongDeviceCode)), "{lr:?}");
    assert!(in_shared(winner));
    assert!(!loser.in_group() && !in_shared(loser));
    assert_eq!(active_members(&m1), ids(&[&m1, winner]));
    down(&[&m1, &p1, &p2]).await;
}

// Case: Mac1 issues one "Add my device" code; Phone1 and Phone2 join at the same moment with the
// password and that code ("Another of my devices" + code, the password path).
// Expected: exactly one Ok and one Err(WrongDeviceCode); the loser is in no group; Mac1 lists
// itself and exactly the winner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_devices_race_for_one_device_code_with_the_password() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, None).await.unwrap();
    let code = m1.node.new_device_code().unwrap();
    let addr = m1.addr().await;
    let mine = || lp_node::JoinChoice::MyDevice { code: code.clone() };
    let (r1, r2) = tokio::join!(
        p1.node.join_as(&addr, PW, mine()),
        p2.node.join_as(&addr, PW, mine())
    );
    assert_eq!(r1.is_ok() as u8 + r2.is_ok() as u8, 1, "{r1:?} {r2:?}");
    let (winner, loser, lr) = if r1.is_ok() {
        (&p1, &p2, r2)
    } else {
        (&p2, &p1, r1)
    };
    assert!(matches!(lr, Err(CoreError::WrongDeviceCode)), "{lr:?}");
    assert!(!loser.in_group());
    assert_eq!(active_members(&m1), ids(&[&m1, winner]));
    down(&[&m1, &p1, &p2]).await;
}

// Case: Mac1 issues one "Add my device" code; at the same moment Phone1 joins with the code
// alone (invite join) and Phone2 with the password and the same code.
// Expected: exactly one Ok and one Err(WrongDeviceCode); the loser is in no group; Mac1 lists
// itself and exactly the winner.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invite_join_and_password_join_race_for_one_code() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, None).await.unwrap();
    let code = m1.node.new_invite(true).unwrap().code;
    let addr = m1.addr().await;
    let (r1, r2) = tokio::join!(
        p1.node.join_with_invite(&addr, &code, None),
        p2.node.join_as(
            &addr,
            PW,
            lp_node::JoinChoice::MyDevice { code: code.clone() }
        )
    );
    assert_eq!(r1.is_ok() as u8 + r2.is_ok() as u8, 1, "{r1:?} {r2:?}");
    let (winner, loser, lr) = if r1.is_ok() {
        (&p1, &p2, r2)
    } else {
        (&p2, &p1, r1)
    };
    assert!(matches!(lr, Err(CoreError::WrongDeviceCode)), "{lr:?}");
    assert!(!loser.in_group());
    assert_eq!(active_members(&m1), ids(&[&m1, winner]));
    down(&[&m1, &p1, &p2]).await;
}

// Case: Mac1 issues one "Add my device" code; a device opens a join, says it joins with an
// invite code (which claims the code) and goes away; then Phone2 tries a wrong code; then
// Phone1 joins with the right code.
// Expected: the code is not used up by the device that went away nor by the wrong try: Phone2
// Err(WrongDeviceCode), Phone1 Ok; Mac1 lists exactly Mac1 + Phone1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_abandoned_or_wrong_invite_join_leaves_the_code_usable() {
    #[derive(serde::Serialize)]
    enum Hello {
        Hello { v: u32, invite: bool },
    }
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, None).await.unwrap();
    let code = m1.node.new_invite(true).unwrap().code;
    {
        use lp_model::{FrameReceiver, FrameSender};
        let (mut tx, mut rx) = raw_dial(m1.port().await).await;
        tx.send(join_preamble()).await.unwrap();
        let hello = lp_model::bytes::to_cbor(&Hello::Hello { v: 1, invite: true }).unwrap();
        tx.send(hello).await.unwrap();
        // The challenge arrives: the code is claimed for this join; then it goes away.
        let challenge = tokio::time::timeout(Duration::from_secs(5), rx.recv()).await;
        assert!(matches!(challenge, Ok(Ok(Some(_)))), "{challenge:?}");
    }
    // The admitter sees the close at once and ends that join (loopback).
    tokio::time::sleep(Duration::from_secs(1)).await;
    let addr = m1.addr().await;
    let r = p2.node.join_with_invite(&addr, "ABCD-EFGH", None).await;
    assert!(matches!(r, Err(CoreError::WrongDeviceCode)), "{r:?}");
    p1.node.join_with_invite(&addr, &code, None).await.unwrap();
    assert!(!p2.in_group());
    assert_eq!(active_members(&m1), ids(&[&m1, &p1]));
    down(&[&m1, &p1, &p2]).await;
}

// Case: Mac1 invites Phone1 nearby; the invitation shows on Phone1; Mac1 shuts down; Phone1 accepts.
// Expected: answer_invite returns an error; Phone1 is in no group and has no pending invitation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn inviter_goes_offline_before_the_accept() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    browse_all(&[&m1, &p1]);
    m1.node.invite(&inst(&p1)).await.unwrap();
    wait_until(10, "shown", || p1.node.pending_invite().is_some()).await;
    let id = p1.node.pending_invite().unwrap().id;
    m1.node.shutdown().await;
    let r = p1.node.answer_invite(id, true, Some("Ann".into())).await;
    assert!(r.is_err(), "accepting a dead invitation is an error: {r:?}");
    assert!(!p1.in_group());
    assert!(p1.node.pending_invite().is_none());
    p1.node.shutdown().await;
}

// Case: Mac1 (in a team) invites Phone1 nearby; the invitation shows on Phone1; Mac1 shuts down
// and Phone1 does not answer; then Mac1 starts again on the same data.
// Expected: Phone1's invitation goes away by itself (no pending invitation, InviteClosed, within
// 5 s), answering it is Err(NotFound); Phone1 is in no group; Mac1 emitted no InviteAnswered and,
// started again, lists only itself.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shutdown_withdraws_the_invitations_sent() {
    let root = tmp();
    let mut m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    m1.node.create_team(PW, Some("Wen")).await.unwrap();
    browse_all(&[&m1, &p1]);
    m1.node.invite(&inst(&p1)).await.unwrap();
    wait_until(10, "shown", || p1.node.pending_invite().is_some()).await;
    let id = p1.node.pending_invite().unwrap().id;
    m1.node.shutdown().await;
    wait_until(5, "the invitation goes away", || {
        p1.node.pending_invite().is_none()
            && p1
                .events
                .count(|e| matches!(e, lp_model::CoreEvent::InviteClosed { .. }))
                == 1
    })
    .await;
    let r = p1.node.answer_invite(id, true, Some("Ann".into())).await;
    assert!(matches!(r, Err(CoreError::NotFound(_))), "{r:?}");
    assert!(!p1.in_group());
    assert_eq!(
        m1.events
            .count(|e| matches!(e, lp_model::CoreEvent::InviteAnswered { .. })),
        0
    );
    m1.restart(fast()).await;
    assert_eq!(active_members(&m1), ids(&[&m1]));
    down(&[&m1, &p1]).await;
}

// Case: Mac1 invites Phone2 nearby, then cancels the invitation before Phone2 answers.
// Expected: Phone2's pending invitation goes away; answering it is Err(NotFound); nobody is in a group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelled_nearby_invitation() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p2 = phone("Phone2", root.path()).await;
    browse_all(&[&m1, &p2]);
    let out = m1.node.invite(&inst(&p2)).await.unwrap();
    wait_until(10, "shown", || p2.node.pending_invite().is_some()).await;
    let id = p2.node.pending_invite().unwrap().id;
    m1.node.cancel_invite(out.id);
    wait_until(10, "prompt gone", || p2.node.pending_invite().is_none()).await;
    let r = p2.node.answer_invite(id, true, None).await;
    assert!(matches!(r, Err(CoreError::NotFound(_))), "{r:?}");
    assert!(!m1.in_group() && !p2.in_group());
    down(&[&m1, &p2]).await;
}

// Case: Phone1 invites Mac2 nearby; Mac2 declines.
// Expected: outcome Declined; neither in a group; Phone1 still sees Mac2 nearby.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn declined_invitation() {
    let root = tmp();
    let p1 = phone("Phone1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    browse_all(&[&p1, &m2]);
    assert_eq!(nearby(&p1, &m2, false, "x").await, InviteOutcome::Declined);
    assert!(!p1.in_group() && !m2.in_group());
    assert_eq!(p1.node.nearby_devices().len(), 1);
    down(&[&p1, &m2]).await;
}

// Case: the family setup: Mac1 (Wen, with Phone1) invites Mac2 (Lin, with Phone2) nearby.
// Expected: Phone2 joins by itself; all four list exactly the four devices; two persons: Mac1 and
// Phone1 share one, Mac2 and Phone2 the other; all four in_shared and is_team; nearby lists empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invite_brings_the_other_persons_two_devices() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    assert_eq!(person(&m1), person(&p1));
    assert_eq!(person(&m2), person(&p2));
    assert_ne!(person(&m1), person(&m2));
    for d in all {
        let g = d.node.group_state().unwrap();
        assert!(g.in_shared && g.is_team, "{}", d.name);
    }
    settle(10, "nearby lists empty", &all, || {
        all.iter().all(|d| d.node.nearby_devices().is_empty())
    })
    .await;
    down(&all).await;
}

// Case: family; an outsider phone (no group) appears in everyone's browse; Phone1 invites it.
// Expected: every family device lists exactly the outsider nearby (in_other_group false); Joined;
// all five then list five active members.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_invites_a_third_person_into_the_family() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let x = phone("Outsider", root.path()).await;
    let all = [&m1, &p1, &m2, &p2, &x];
    browse_all(&all);
    for d in &all[..4] {
        let n = d.node.nearby_devices();
        assert_eq!(n.len(), 1, "{}", d.name);
        assert_eq!(n[0].id, inst(&x));
        assert!(!n[0].in_other_group);
    }
    assert_eq!(nearby(&p1, &x, true, "Xi").await, InviteOutcome::Joined);
    settle(20, "five members everywhere", &all, || {
        all.iter().all(|d| active_members(d) == ids(&all))
    })
    .await;
    down(&all).await;
}

// ================================================================ shared group

// Case: family; Phone2 makes a Team favorite; Phone1 makes an Only me favorite; Mac2 makes an Only me one.
// Expected: the Team favorite reaches Mac1, Phone1, Mac2; Phone1's Only me reaches Mac1 only;
// Mac2's Only me reaches Phone2 only.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_and_only_me_in_the_family() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    let t = team_note(&p2, "family soup");
    let w = p1.note("wen private");
    let l = m2.note("lin private");
    settle(20, "spread", &all, || {
        m1.has(&t) && p1.has(&t) && m2.has(&t) && m1.has(&w) && p2.has(&l)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!m2.has(&w) && !p2.has(&w));
    assert!(!m1.has(&l) && !p1.has(&l));
    down(&all).await;
}

// Case: Lin's Phone2 is shut down when Mac1 invites Mac2; Mac1 makes a Team favorite; Phone2 restarts.
// Expected: before the restart the three online list all four (Mac2 adds every device of its person
// to the shared group, design-shared-groups.md) and Phone2 is still not in_shared on disk; after it
// Phone2 is in_shared, all four list four, and Phone2 has the Team favorite.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offline_phone_joins_the_shared_group_later() {
    let root = tmp();
    let m1 = mac("Mac1", root.path()).await;
    let p1 = phone("Phone1", root.path()).await;
    let m2 = mac("Mac2", root.path()).await;
    let mut p2 = phone("Phone2", root.path()).await;
    m1.node.create_team(PW, Some("Wen")).await.unwrap();
    m2.node.create_team(PW, Some("Lin")).await.unwrap();
    link(&m1, &p1).await;
    link(&m2, &p2).await;
    p2.node.shutdown().await;
    browse_all(&[&m1, &p1, &m2]);
    assert_eq!(nearby(&m1, &m2, true, "Lin").await, InviteOutcome::Joined);
    let three = [&m1, &p1, &m2];
    let four = ids(&[&m1, &p1, &m2, &p2]);
    settle(20, "three list four", &three, || {
        three.iter().all(|d| active_members(d) == four)
    })
    .await;
    assert!(!in_shared(&p2));
    let t = team_note(&m1, "while phone2 was off");
    p2.restart(fast()).await;
    p2.port().await;
    let all = [&m1, &p1, &m2, &p2];
    settle(20, "Phone2 joined", &all, || {
        in_shared(&p2) && all.iter().all(|d| active_members(d) == ids(&all)) && p2.has(&t)
    })
    .await;
    down(&all).await;
}

// Case: family; Mac1 makes Team favorite T1; all have it; Lin leaves the shared group from Phone2;
// then Mac1 makes Team favorite T2 and Mac2 makes Only me L.
// Expected: Mac2 leaves too (in_shared false on both); Mac1 and Phone1 list only themselves, Mac2
// and Phone2 list only themselves; T1 stays live on all four; T2 reaches Phone1 but neither Mac2 nor
// Phone2; L reaches Phone2 (they stay linked) but not Mac1/Phone1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn leaving_from_the_phone_takes_both_of_lins_devices() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    let t1 = team_note(&m1, "T1");
    settle(20, "T1 everywhere", &all, || all.iter().all(|d| d.has(&t1))).await;
    p2.node.leave_shared().await.unwrap();
    settle(20, "Lin's devices gone", &all, || {
        !in_shared(&m2)
            && !in_shared(&p2)
            && active_members(&m1) == ids(&[&m1, &p1])
            && active_members(&p1) == ids(&[&m1, &p1])
            && active_members(&m2) == ids(&[&m2, &p2])
            && active_members(&p2) == ids(&[&m2, &p2])
    })
    .await;
    assert!(all.iter().all(|d| d.is_live(&t1)), "data kept everywhere");
    let t2 = team_note(&m1, "T2");
    let l = m2.note("L");
    settle(20, "T2 on Phone1, L on Phone2", &all, || {
        p1.has(&t2) && p2.has(&l)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!m2.has(&t2) && !p2.has(&t2));
    assert!(!m1.has(&l) && !p1.has(&l));
    down(&all).await;
}

// Case: family; Phone2 leaves the shared group; everyone browses again.
// Expected: Mac1 and Phone1 see Mac2 and Phone2 nearby again, both in_other_group true; Mac2 and
// Phone2 see Mac1 and Phone1 nearby; Mac1 online count drops to 1 (Phone1 only).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn after_leaving_the_other_person_is_nearby_again() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    p2.node.leave_shared().await.unwrap();
    settle(20, "nearby again", &all, || {
        let ok = |d: &Dev, a: &Dev, b: &Dev| {
            let mut n: Vec<_> = d
                .node
                .nearby_devices()
                .into_iter()
                .map(|x| (x.id, x.in_other_group))
                .collect();
            n.sort();
            let mut want = vec![(inst(a), true), (inst(b), true)];
            want.sort();
            n == want
        };
        ok(&m1, &m2, &p2)
            && ok(&p1, &m2, &p2)
            && ok(&m2, &m1, &p1)
            && ok(&p2, &m1, &p1)
            && m1.online() == 1
            && m2.online() == 1
    })
    .await;
    down(&all).await;
}

// Case: family; Mac1 edits a Team favorite after Lin left (from Phone2); Mac2 edits its copy too.
// Expected: Phone1 shows Mac1's title; Mac2 and Phone2 show Mac2's title; neither edit crosses over.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edits_after_leaving_stay_on_each_side() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    let t = team_note(&m1, "shopping");
    settle(20, "everywhere", &all, || all.iter().all(|d| d.has(&t))).await;
    p2.node.leave_shared().await.unwrap();
    settle(20, "left", &all, || {
        !in_shared(&m2) && active_members(&m1) == ids(&[&m1, &p1])
    })
    .await;
    m1.node
        .store()
        .update(&t, Some("Wen list"), None, None)
        .unwrap();
    m2.node
        .store()
        .update(&t, Some("Lin list"), None, None)
        .unwrap();
    settle(20, "each side", &all, || {
        p1.title(&t).as_deref() == Some("Wen list") && p2.title(&t).as_deref() == Some("Lin list")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(m1.title(&t).as_deref(), Some("Wen list"));
    assert_eq!(m2.title(&t).as_deref(), Some("Lin list"));
    down(&all).await;
}

// ================================================================ discovery

// Case: family; read all four advertisements.
// Expected: all advertise with i=1 and the right kind (mac / iphone); the shared tag is identical on
// all four; the group tag is identical within a person and differs between Wen and Lin.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn all_four_advertise_with_their_tags() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    let peers: Vec<_> = all.iter().map(|d| d.as_peer()).collect();
    for (p, kind) in peers.iter().zip(["mac", "iphone", "mac", "iphone"]) {
        assert!(p.invites);
        assert_eq!(p.kind.as_deref(), Some(kind));
        assert!(p.group_tag.is_some() && p.shared_tag.is_some());
    }
    assert!(peers.iter().all(|p| p.shared_tag == peers[0].shared_tag));
    assert_eq!(peers[0].group_tag, peers[1].group_tag);
    assert_eq!(peers[2].group_tag, peers[3].group_tag);
    assert_ne!(peers[0].group_tag, peers[2].group_tag);
    down(&all).await;
}

// Case: one person with four devices plus a fifth Mac in its own group; all five in every browse.
// Expected: each of the four stays at exactly 3 online peers; the stranger at 0; the four list the
// stranger nearby with in_other_group true.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_of_another_group_is_not_dialed() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    let s = mac("Stranger", root.path()).await;
    s.node.create_team(PW, None).await.unwrap();
    let all = [&m1, &p1, &m2, &p2, &s];
    browse_all(&all);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    browse_all(&all);
    tokio::time::sleep(Duration::from_millis(500)).await;
    for d in &all[..4] {
        assert_eq!(d.online(), 3, "{}", d.name);
        let n = d.node.nearby_devices();
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].id, inst(&s));
        assert!(n[0].in_other_group);
    }
    assert_eq!(s.online(), 0);
    down(&all).await;
}

// Case: family; Phone1 goes to the background, then back; Phone2 loses Wi-Fi, then gets it back.
// Expected: a backgrounded phone and a phone without Wi-Fi do not advertise (discovery_info None);
// once back (listener reopened) they advertise again with the same shared tag as Mac1; then all four reconnect (3 online each).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phones_stop_advertising_in_background_and_without_wifi() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    p1.node.set_foreground(false);
    p2.node.set_network_allowed(false);
    assert!(p1.node.discovery_info().is_none());
    assert!(p2.node.discovery_info().is_none());
    settle(10, "macs see only each other", &[&m1, &m2], || {
        m1.online() == 1 && m2.online() == 1
    })
    .await;
    p1.node.set_foreground(true);
    p2.node.set_network_allowed(true);
    p1.port().await;
    p2.port().await;
    assert_eq!(p1.as_peer().shared_tag, m1.as_peer().shared_tag);
    assert_eq!(p2.as_peer().shared_tag, m1.as_peer().shared_tag);
    settle(20, "all reconnected", &all, || {
        all.iter().all(|d| d.online() == 3)
    })
    .await;
    down(&all).await;
}

// Case: a phone with sync paused.
// Expected: it does not advertise while paused and advertises again (on its reopened port) once
// the listener is back after resuming.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn paused_phone_does_not_advertise() {
    let root = tmp();
    let p1 = phone("Phone1", root.path()).await;
    p1.node.set_sync_paused(true).unwrap();
    assert!(p1.node.discovery_info().is_none());
    p1.node.set_sync_paused(false).unwrap();
    let port = p1
        .node
        .wait_listening(Duration::from_secs(5))
        .await
        .unwrap();
    assert_eq!(p1.node.discovery_info().unwrap().port, port);
    p1.node.shutdown().await;
}

// ================================================================ clipboard

// Case: family; Mac1 copies a text, then makes a Team favorite as a barrier.
// Expected: (code: clips go to my own devices only) Phone1 gets the text from Mac1; Mac2 and Phone2
// receive no clips at all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn family_clipboard_stays_with_the_person() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    copy(&m1, "wen's code 1234");
    let b = team_note(&m1, "barrier");
    settle(15, "text on Phone1 and barrier everywhere", &all, || {
        has_clip(&p1, "wen's code 1234") && m2.has(&b) && p2.has(&b)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        received(&p1),
        vec![("wen's code 1234".into(), m1.node.device_id())]
    );
    assert!(received(&m2).is_empty() && received(&p2).is_empty());
    down(&all).await;
}

// Case: one person, four devices; Mac1 copies "hello four".
// Expected: Mac2, Phone1 and Phone2 each hold exactly one received clip "hello four" from Mac1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn text_copied_on_mac1_reaches_the_three_others_once() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    copy(&m1, "hello four");
    let all = [&m1, &p1, &m2, &p2];
    settle(15, "on the three", &all, || {
        [&p1, &m2, &p2].iter().all(|d| has_clip(d, "hello four"))
    })
    .await;
    let n = m1.note("barrier");
    settle(15, "barrier", &all, || {
        [&p1, &m2, &p2].iter().all(|d| d.has(&n))
    })
    .await;
    for d in [&p1, &m2, &p2] {
        assert_eq!(
            received(d),
            vec![("hello four".into(), m1.node.device_id())],
            "{}",
            d.name
        );
    }
    assert!(received(&m1).is_empty());
    down(&all).await;
}

// Case: one person; both phones' "Download automatically" at 0 (Never); Mac1 copies a 40 000-byte
// file; Phone1 taps it and gets it; both Macs shut down for good; Phone2 taps it.
// Expected: everyone lists the file entry (name, size 40 000); the phones hold no bytes until a tap;
// Mac2 downloads it by itself (own device, under 200 MB); Phone1 gets the exact bytes from Mac1;
// with both Macs gone, Phone2 still gets the exact bytes (relayed by Phone1, which holds the file).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_clip_downloaded_by_a_phone_after_the_mac_is_gone() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    set_auto_mb(&p1, 0);
    set_auto_mb(&p2, 0);
    let f = root.path().join("Plan.pdf");
    let data = bytes(7, 40_000);
    std::fs::write(&f, &data).unwrap();
    let id = copy_file(&m1, &f);
    let all = [&m1, &p1, &m2, &p2];
    settle(15, "entry on the three", &all, || {
        [&p1, &m2, &p2].iter().all(|d| has_clip(d, "Plan.pdf"))
    })
    .await;
    for d in [&p1, &m2, &p2] {
        let c = d.node.store().history().get(&id).unwrap();
        assert_eq!(c.byte_size, Some(40_000));
    }
    for d in [&p1, &p2] {
        assert!(d.node.store().clip_file(&id).unwrap().is_none(), "{}", d.name);
    }
    wait_until(15, "Mac2 downloads it by itself", || {
        m2.node.store().clip_file(&id).unwrap().is_some()
    })
    .await;
    p1.node.download_clip(&id).unwrap();
    let mut path = None;
    wait_until(15, "Phone1 has it", || {
        path = p1.node.store().clip_file(&id).unwrap();
        path.is_some()
    })
    .await;
    assert_eq!(std::fs::read(path.unwrap()).unwrap(), data);
    m1.node.shutdown().await;
    m2.node.shutdown().await;
    let rest = [&p1, &p2];
    settle(10, "both Macs gone", &rest, || {
        rest.iter().all(|d| d.online() == 1)
    })
    .await;
    p2.node.download_clip(&id).unwrap();
    let mut path = None;
    settle(15, "Phone2 has it from Phone1", &rest, || {
        path = p2.node.store().clip_file(&id).unwrap();
        path.is_some()
    })
    .await;
    assert_eq!(std::fs::read(path.unwrap()).unwrap(), data);
    down(&rest).await;
}

// Case: one person; nothing downloads by itself (both phones' "Download automatically" at 0,
// Mac2's clipboard sharing off); Mac1 copies a file; nobody downloads it; Mac1 shuts down;
// Phone2 taps it.
// Expected: download_clip is accepted (Ok) but no file arrives within 2 s (nobody holds it);
// the entry stays listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_clip_nobody_holds_cannot_arrive() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    set_auto_mb(&p1, 0);
    set_auto_mb(&p2, 0);
    set_sharing(&m2, false);
    let f = root.path().join("Lost.pdf");
    std::fs::write(&f, bytes(8, 20_000)).unwrap();
    let id = copy_file(&m1, &f);
    let all = [&m1, &p1, &m2, &p2];
    settle(15, "entry on Phone2", &all, || has_clip(&p2, "Lost.pdf")).await;
    m1.node.shutdown().await;
    let rest = [&p1, &m2, &p2];
    settle(10, "Mac1 gone", &rest, || p2.online() == 2).await;
    p2.node.download_clip(&id).unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(p2.node.store().clip_file(&id).unwrap().is_none());
    assert!(has_clip(&p2, "Lost.pdf"));
    down(&rest).await;
}

// Case: one person; both phones go to the background until closed; Mac1 copies "away text" and Mac2
// copies "mac2 text"; both phones come back.
// Expected: nothing reaches the phones while away; after the foreground each phone holds exactly the
// two texts, each from the Mac that copied it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backgrounded_phones_get_clips_on_foreground() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    p1.node.set_foreground(false);
    p2.node.set_foreground(false);
    settle(10, "phones closed", &all, || {
        p1.online() == 0 && p2.online() == 0 && m1.online() == 1
    })
    .await;
    copy(&m1, "away text");
    copy(&m2, "mac2 text");
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(received(&p1).is_empty() && received(&p2).is_empty());
    p1.node.set_foreground(true);
    p2.node.set_foreground(true);
    let mut want = vec![
        ("away text".to_string(), m1.node.device_id()),
        ("mac2 text".to_string(), m2.node.device_id()),
    ];
    want.sort();
    settle(15, "both texts on both phones", &all, || {
        received(&p1) == want && received(&p2) == want
    })
    .await;
    down(&all).await;
}

// Case: one person; Mac1 copies a text and a 10 000-byte file; every other device downloads the
// file by itself (no tap); Phone1's expiry runs 31 minutes later.
// Expected: Phone1, Phone2 and Mac2 all hold the exact bytes without a tap; after 31 min Phone1's
// received file entry is removed and its bytes deleted, the received text stays (also a moment
// later: offers already passed on are not sent again); Mac1 keeps both of its own clips.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn received_clips_expire_on_the_phone() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    let f = root.path().join("Ticket.pdf");
    std::fs::write(&f, bytes(9, 10_000)).unwrap();
    copy(&m1, "gate B12");
    let id = copy_file(&m1, &f);
    settle(15, "both on Phone1", &all, || {
        has_clip(&p1, "gate B12") && has_clip(&p1, "Ticket.pdf")
    })
    .await;
    let mut path = None;
    settle(15, "downloaded everywhere without a tap", &all, || {
        path = p1.node.store().clip_file(&id).unwrap();
        path.is_some()
            && p2.node.store().clip_file(&id).unwrap().is_some()
            && m2.node.store().clip_file(&id).unwrap().is_some()
    })
    .await;
    for d in [&p1, &p2, &m2] {
        let p = d.node.store().clip_file(&id).unwrap().unwrap();
        assert_eq!(std::fs::read(p).unwrap(), bytes(9, 10_000));
    }
    // Let the copies Phone2 and Mac2 pass on reach Phone1 first (as they do within seconds,
    // long before 30 minutes pass).
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        p1.node
            .store()
            .expire_clips(lp_model::wall_ms() + 31 * 60_000)
            .unwrap()
            >= 1
    );
    assert!(!path.unwrap().exists());
    assert_eq!(
        received(&p1),
        vec![("gate B12".into(), m1.node.device_id())]
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(
        received(&p1),
        vec![("gate B12".into(), m1.node.device_id())]
    );
    assert_eq!(m1.node.store().history().list("", 0, 10).unwrap().len(), 2);
    down(&all).await;
}

// Case: one person; Mac2 turns clipboard sharing off; Phone2 pauses sync; Mac1 copies "only some".
// Then Phone2 resumes sync.
// Expected: Phone1 gets it; Mac2 never does (barrier note arrives, clip does not); Phone2 gets it only
// after resuming.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clipboard_off_on_one_device_and_sync_paused_on_another() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    set_sharing(&m2, false);
    p2.node.set_sync_paused(true).unwrap();
    settle(10, "phone2 offline", &all, || p2.online() == 0).await;
    copy(&m1, "only some");
    let b = m1.note("barrier");
    settle(15, "Phone1 clip, Mac2 barrier", &all, || {
        has_clip(&p1, "only some") && m2.has(&b)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!has_clip(&m2, "only some"));
    assert!(!has_clip(&p2, "only some") && !p2.has(&b));
    p2.node.set_sync_paused(false).unwrap();
    settle(15, "Phone2 after resume", &all, || {
        has_clip(&p2, "only some") && p2.has(&b)
    })
    .await;
    assert!(!has_clip(&m2, "only some"));
    down(&all).await;
}

// Case: one person; Phone2 copies "from phone2".
// Expected: Mac1, Mac2 and Phone1 each hold exactly that one received clip, from Phone2.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_copy_reaches_both_macs_and_the_other_phone() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    copy(&p2, "from phone2");
    settle(15, "everywhere", &all, || {
        [&m1, &m2, &p1].iter().all(|d| has_clip(d, "from phone2"))
    })
    .await;
    for d in [&m1, &m2, &p1] {
        assert_eq!(
            received(d),
            vec![("from phone2".into(), p2.node.device_id())]
        );
    }
    down(&all).await;
}

// ================================================================ phone lifecycle

// Case: family; three rounds: both phones go to the background (closed), each Mac makes a Team note,
// the phones come back.
// Expected: after each round every device holds all notes so far (6 at the end), every device is
// back at 3 online.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn background_foreground_cycles_on_both_phones() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    let mut notes = Vec::new();
    for round in 0..3 {
        p1.node.set_foreground(false);
        p2.node.set_foreground(false);
        settle(10, "phones closed", &all, || {
            p1.online() == 0 && p2.online() == 0
        })
        .await;
        notes.push(team_note(&m1, &format!("m1 round {round}")));
        notes.push(team_note(&m2, &format!("m2 round {round}")));
        p1.node.set_foreground(true);
        p2.node.set_foreground(true);
        settle(20, "round synced", &all, || {
            all.iter()
                .all(|d| notes.iter().all(|n| d.has(n)) && d.online() == 3)
        })
        .await;
    }
    assert_eq!(notes.len(), 6);
    down(&all).await;
}

// Case: family; Phone1 loses Wi-Fi; Mac2 makes Team note A, Phone1 makes Team note B offline;
// Phone1 gets Wi-Fi back.
// Expected: while off, Phone1 lacks A and nobody has B; after, all four hold A and B.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_wifi_off_and_on() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    p1.node.set_network_allowed(false);
    settle(10, "Phone1 off", &all, || {
        p1.online() == 0 && m1.online() == 2
    })
    .await;
    let a = team_note(&m2, "A");
    let b = team_note(&p1, "B");
    settle(10, "A on the others", &all, || m1.has(&a) && p2.has(&a)).await;
    assert!(!p1.has(&a));
    assert!(!m1.has(&b) && !m2.has(&b) && !p2.has(&b));
    p1.node.set_network_allowed(true);
    settle(20, "all hold A and B", &all, || {
        all.iter().all(|d| d.has(&a) && d.has(&b))
    })
    .await;
    down(&all).await;
}

// Case: family; Mac1 pauses sync; Phone2 makes a Team note; Mac1 resumes.
// Expected: while paused Mac1 has 0 online and lacks the note (Phone1 and Mac2 have it); after
// resuming Mac1 gets it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mac_sync_paused_and_resumed() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    let all = [&m1, &p1, &m2, &p2];
    m1.node.set_sync_paused(true).unwrap();
    settle(10, "Mac1 apart", &all, || m1.online() == 0).await;
    let n = team_note(&p2, "while paused");
    settle(15, "others", &all, || p1.has(&n) && m2.has(&n)).await;
    assert!(!m1.has(&n));
    m1.node.set_sync_paused(false).unwrap();
    settle(15, "Mac1 after resume", &all, || m1.has(&n)).await;
    down(&all).await;
}

// Case: family; Mac2 and Phone1 restart (same data dir and keychain); while they are down Mac1 and
// Phone2 make Team notes.
// Expected: after the restart both are still in_shared with the same four members and the same
// persons, and all four hold both notes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restart_a_mac_and_a_phone() {
    let root = tmp();
    let (m1, mut p1, mut m2, p2) = family(root.path()).await;
    let (pp1, pm2) = (person(&p1), person(&m2));
    m2.node.shutdown().await;
    p1.node.shutdown().await;
    let a = team_note(&m1, "during restart 1");
    let b = team_note(&p2, "during restart 2");
    m2.restart(fast()).await;
    p1.restart(fast()).await;
    m2.port().await;
    p1.port().await;
    let all = [&m1, &p1, &m2, &p2];
    settle(20, "back and synced", &all, || {
        all.iter()
            .all(|d| d.has(&a) && d.has(&b) && active_members(d) == ids(&all))
    })
    .await;
    assert!(in_shared(&m2) && in_shared(&p1));
    assert_eq!((person(&p1), person(&m2)), (pp1, pm2));
    down(&all).await;
}

// Case: family; Mac1 shuts down for good; Phone1 makes a Team note and an Only me note; Phone2 makes
// a Team note.
// Expected: the other three stay connected to each other (2 online each); Phone1's Team note reaches
// Mac2 and Phone2; Phone2's reaches Phone1; Phone1's Only me note reaches nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_mac_gone_for_good_the_other_three_keep_syncing() {
    let root = tmp();
    let (m1, p1, m2, p2) = family(root.path()).await;
    m1.node.shutdown().await;
    let rest = [&p1, &m2, &p2];
    settle(10, "three connected", &rest, || {
        rest.iter().all(|d| d.online() == 2)
    })
    .await;
    let a = team_note(&p1, "phone1 team");
    let w = p1.note("phone1 only me");
    let b = team_note(&p2, "phone2 team");
    settle(15, "spread", &rest, || {
        m2.has(&a) && p2.has(&a) && p1.has(&b)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(!m2.has(&w) && !p2.has(&w));
    down(&rest).await;
}

// Case: one person; Mac2 shuts down for good; Phone1 copies "after mac2"; both phones cycle
// background/foreground once.
// Expected: Mac1 and Phone2 each hold the clip from Phone1; the three end at 2 online each.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clipboard_keeps_working_with_a_mac_gone() {
    let root = tmp();
    let (m1, p1, m2, p2) = one_person(root.path()).await;
    m2.node.shutdown().await;
    let rest = [&m1, &p1, &p2];
    settle(10, "three", &rest, || rest.iter().all(|d| d.online() == 2)).await;
    p1.node.set_foreground(false);
    p2.node.set_foreground(false);
    settle(10, "closed", &rest, || m1.online() == 0).await;
    copy(&p1, "after mac2");
    p1.node.set_foreground(true);
    p2.node.set_foreground(true);
    settle(15, "clip arrives", &rest, || {
        has_clip(&m1, "after mac2")
            && has_clip(&p2, "after mac2")
            && rest.iter().all(|d| d.online() == 2)
    })
    .await;
    assert_eq!(
        received(&m1),
        vec![("after mac2".into(), p1.node.device_id())]
    );
    down(&rest).await;
}
