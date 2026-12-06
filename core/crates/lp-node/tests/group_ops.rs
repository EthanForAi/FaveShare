//! Group operations in every order and from every wrong state: create, join (as a new person
//! or with a device code), wrong passwords and lock-out, remove, change password, names.

mod common;

use common::*;
use lp_model::{CoreError, CoreEvent, DeviceId, DeviceKind, SyncStore};
use lp_node::{DeviceStatus, JoinChoice, MemberInfo, Profile, SyncPhase};
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

const ALREADY: &str = "this device is already in a group";
const TOO_SHORT: &str = "password must have at least 10 characters";

fn member(members: &[MemberInfo], d: DeviceId) -> &MemberInfo {
    members
        .iter()
        .find(|m| m.device == d)
        .unwrap_or_else(|| panic!("no member {d}"))
}

// ------------------------------------------------------------------ create

// Case: group passwords of 0, 9 and 10 characters, counted in characters not bytes (ASCII,
// Chinese, emoji), with spaces, and a very long one.
// Expected: fewer than 10 characters → Invalid("password must have at least 10 characters")
// and no group; 10 or more → the group exists and "Show password" returns exactly what was
// typed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create_group_password_rules() {
    let long = "x".repeat(300);
    let rows: Vec<(&str, &str, bool)> = vec![
        ("empty", "", false),
        ("9 ASCII", "123456789", false),
        ("9 spaces", "         ", false),
        ("9 Chinese (27 bytes)", "一二三四五六七八九", false),
        ("9 emoji (36 bytes)", "😀😀😀😀😀😀😀😀😀", false),
        ("10 ASCII", "1234567890", true),
        ("10 Chinese", "一二三四五六七八九十", true),
        ("10 emoji", "😀😀😀😀😀😀😀😀😀😀", true),
        ("spaces inside and around", "  pass word 10  ", true),
        ("300 characters", &long, true),
    ];
    let root = tmp();
    for (i, (label, pw, ok)) in rows.into_iter().enumerate() {
        let a = Dev::start("Mac", &root.path().join(i.to_string())).await;
        let r = a.node.create_group(pw).await;
        let g = a.node.group_state().unwrap();
        if ok {
            assert_eq!(r, Ok(()), "{label}");
            assert!(g.in_group, "{label}");
            assert_eq!(
                a.node.reveal_password().unwrap().as_deref(),
                Some(pw),
                "{label}"
            );
        } else {
            assert_eq!(r, Err(CoreError::Invalid(TOO_SHORT.into())), "{label}");
            assert!(!g.in_group, "{label}");
            assert_eq!(a.node.reveal_password().unwrap(), None, "{label}");
        }
        a.node.shutdown().await;
    }
}

// Case: a device founds a group.
// Expected: it is the only member (this device, status SavedHere, not online, nothing
// pending), epoch 1, password known, no password change recommended, not a team, its person
// is its own device id; the sync phase is UpToDate with 0 peers; MembersChanged was emitted;
// the Bonjour TXT now carries a 16-hex group tag `g`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create_group_makes_a_group_of_one() {
    let root = tmp();
    let a = Dev::start("Studio Mac", root.path()).await;
    a.port().await;
    a.node.create_group(PW).await.unwrap();
    let me = a.node.device_id();
    let g = a.node.group_state().unwrap();
    assert!(g.in_group);
    assert!(!g.removed);
    assert_eq!(g.epoch, Some(1));
    assert_eq!(g.this_device, me);
    assert_eq!(g.this_name, "Studio Mac");
    assert!(g.password_known);
    assert!(!g.password_change_recommended);
    assert_eq!(g.join_failures, 0);
    assert_eq!(g.my_person, me);
    assert_eq!(g.my_person_name, None);
    assert!(!g.is_team);
    assert_eq!(
        g.members,
        vec![MemberInfo {
            device: me,
            name: "Studio Mac".into(),
            kind: DeviceKind::Mac,
            is_self: true,
            online: false,
            removed: false,
            status: DeviceStatus::SavedHere,
            last_seen: lp_model::Hlc::ZERO,
            pending_changes: 0,
            person: me,
            person_name: None,
        }]
    );
    let st = a.node.sync_status().unwrap();
    assert_eq!(st.phase, SyncPhase::UpToDate);
    assert_eq!((st.online_peers, st.total_peers), (0, 0));
    assert!(a.events.events().contains(&CoreEvent::MembersChanged));
    let info = a.node.discovery_info().unwrap();
    let tag = &info.txt.iter().find(|(k, _)| k == "g").expect("g").1;
    assert_eq!(tag.len(), 16, "{tag}");
    assert!(tag.chars().all(|c| c.is_ascii_hexdigit()), "{tag}");
    a.node.shutdown().await;
}

// Case: a device that is already in a group creates a group again (same and other password).
// Expected: Invalid("this device is already in a group"); the group, epoch and password are
// unchanged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create_group_twice_is_refused() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.node.create_group(PW).await.unwrap();
    let before = a.node.group_state().unwrap();
    for pw in [PW, "another long password"] {
        assert_eq!(
            a.node.create_group(pw).await,
            Err(CoreError::Invalid(ALREADY.into()))
        );
    }
    assert_eq!(a.node.group_state().unwrap(), before);
    assert_eq!(a.node.reveal_password().unwrap().as_deref(), Some(PW));
    a.node.shutdown().await;
}

// Case: a too-short password on a device that is already in a group.
// Expected: the password rule is reported first (Invalid: at least 10 characters).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create_group_checks_the_password_before_the_state() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.node.create_group(PW).await.unwrap();
    assert_eq!(
        a.node.create_group("short").await,
        Err(CoreError::Invalid(TOO_SHORT.into()))
    );
    a.node.shutdown().await;
}

// Case: `create_team` with different person names.
// Expected: a real name is stored trimmed; no name, an empty name or only spaces leaves the
// person unnamed; a 100-character name is cut to 64 characters; control characters are
// dropped.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn create_team_person_name_table() {
    let long = "n".repeat(100);
    let rows: Vec<(&str, Option<&str>, Option<String>)> = vec![
        ("none", None, None),
        ("empty", Some(""), None),
        ("spaces", Some("   "), None),
        ("plain", Some("Anna"), Some("Anna".into())),
        ("trimmed", Some("  Anna  "), Some("Anna".into())),
        ("Chinese", Some("王小明"), Some("王小明".into())),
        ("emoji", Some("Ben 🚀"), Some("Ben 🚀".into())),
        ("cut to 64", Some(&long), Some("n".repeat(64))),
        (
            "control characters",
            Some("An\u{7}na\n"),
            Some("Anna".into()),
        ),
    ];
    let root = tmp();
    for (i, (label, name, want)) in rows.into_iter().enumerate() {
        let a = Dev::start("Mac", &root.path().join(i.to_string())).await;
        a.node.create_team(PW, name).await.unwrap();
        let g = a.node.group_state().unwrap();
        assert_eq!(g.my_person_name, want, "{label}");
        assert_eq!(g.members[0].person_name, want, "{label}");
        assert!(!g.is_team, "{label}: one person is not a team yet");
        a.node.shutdown().await;
    }
}

// ------------------------------------------------------------------ join: wrong states

// Case: a device that is already linked to another of my devices (the founder, and the
// device that joined it) tries to join as someone's device ("Add my device" code): the group
// it is already in (through the other device, with a fresh code and with a wrong one), and a
// port where nothing listens; and as a new person at the closed port.
// Expected: the group it is already in → Invalid("this device is already in a group"), its
// group unchanged (the admitter hands a member its existing entry back whatever the code). At
// the closed port it is no longer refused up front since 1.3 (my other devices come along when
// joining another group as someone's device, see merge_my_devices.rs): it dials and fails with
// an i/o error, group unchanged; as a new person likewise (1.1).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_when_already_in_a_group_is_refused() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    for (d, admitter) in [(&devs[0], &devs[1]), (&devs[1], &devs[0])] {
        let before = d.node.group_state().unwrap().members.len();
        let fresh = admitter.node.new_device_code().unwrap();
        for code in [fresh, "ABCD-2345".to_string()] {
            assert_eq!(
                d.node
                    .join_as(&admitter.addr().await, PW, JoinChoice::MyDevice { code })
                    .await,
                Err(CoreError::Invalid(ALREADY.into())),
                "{}",
                d.name
            );
        }
        let r = d
            .node
            .join_as(
                "127.0.0.1:1",
                PW,
                JoinChoice::MyDevice {
                    code: "ABCD-2345".into(),
                },
            )
            .await;
        assert!(matches!(&r, Err(CoreError::Io(_))), "{}: {r:?}", d.name);
        let r = d.node.join("127.0.0.1:1", PW).await;
        assert!(matches!(&r, Err(CoreError::Io(_))), "{}: {r:?}", d.name);
        assert_eq!(d.node.group_state().unwrap().members.len(), before);
        assert!(!d.node.group_state().unwrap().in_shared);
    }
    wait_until(10, "still connected", || devs[0].online() == 1).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: a device whose network rule forbids sync tries to join.
// Expected: NetworkNotAllowed; the admitter counts no attempt; after the network is allowed
// the same join succeeds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_without_the_network_is_refused() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("iPhone", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    b.node.set_network_allowed(false);
    assert_eq!(
        b.node.join(&addr, PW).await,
        Err(CoreError::NetworkNotAllowed)
    );
    assert!(!b.node.group_state().unwrap().in_group);
    assert_eq!(a.node.group_state().unwrap().join_failures, 0);
    b.node.set_network_allowed(true);
    assert_eq!(b.node.join(&addr, PW).await.unwrap().members.len(), 2);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: malformed `host:port` strings given to join (and to add/remove static peer).
// Expected: Invalid with the reason in the row; nothing is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bad_endpoints_are_rejected_with_a_reason() {
    let rows = [
        ("", "expected host:port"),
        ("localhost", "expected host:port"),
        (":5000", "empty host"),
        ("host:", "port must be a number from 1 to 65535"),
        ("host:0", "port must be a number from 1 to 65535"),
        ("host:65536", "port must be a number from 1 to 65535"),
        ("host:-1", "port must be a number from 1 to 65535"),
        ("host:http", "port must be a number from 1 to 65535"),
        ("::1:5000", "IPv6 addresses must be written as [addr]:port"),
        ("[::1]", "missing port after IPv6 address"),
        ("[::1:5000", "missing ']' in IPv6 address"),
        ("[not-v6]:5000", "not an IPv6 address"),
        ("ho st:5000", "host contains invalid characters"),
        ("user@host:5000", "host contains invalid characters"),
        ("host/path:5000", "host contains invalid characters"),
        // A URL has a second colon, so it is taken for an unbracketed IPv6 address.
        (
            "http://host:5000",
            "IPv6 addresses must be written as [addr]:port",
        ),
    ];
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    for (input, reason) in rows {
        let want = Err(CoreError::Invalid(reason.into()));
        assert_eq!(
            a.node.join(input, PW).await.map(|_| ()),
            want,
            "join {input:?}"
        );
        assert_eq!(a.node.add_static_peer(input), want, "add {input:?}");
        assert_eq!(a.node.remove_static_peer(input), want, "remove {input:?}");
    }
    let long = format!("{}:5000", "h".repeat(254));
    assert_eq!(
        a.node.add_static_peer(&long),
        Err(CoreError::Invalid("host name too long".into()))
    );
    assert_eq!(a.node.static_peers().unwrap(), Vec::<String>::new());
    assert!(!a.node.group_state().unwrap().in_group);
    a.node.shutdown().await;
}

// Case: join through an address where nothing listens (a port that was just released).
// Expected: an I/O error ("connection refused"), not a hang; the device stays outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_to_a_closed_port_fails_with_an_io_error() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let err = a
        .node
        .join(&format!("127.0.0.1:{port}"), PW)
        .await
        .unwrap_err();
    assert!(matches!(err, CoreError::Io(_)), "{err:?}");
    assert!(!a.node.group_state().unwrap().in_group);
    assert_eq!(a.node.static_peers().unwrap(), Vec::<String>::new());
    a.node.shutdown().await;
}

// Case: join through a device that is itself in no group, and through a device that was
// removed from its group.
// Expected: (characterization) the connection is closed without an answer, so the joiner
// gets `Closed`; nobody counts a failed attempt; the joiner stays outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_through_a_device_that_cannot_admit_is_closed() {
    let root = tmp();
    let loner = Dev::start("Loner", &root.path().join("l")).await;
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let joiner = Dev::start("New", &root.path().join("n")).await;
    assert_eq!(
        joiner.node.join(&loner.addr().await, PW).await,
        Err(CoreError::Closed)
    );
    assert_eq!(loner.node.group_state().unwrap().join_failures, 0);

    // Mac 2 is removed while its listener is still up for a moment: use its address at once.
    let removed_addr = devs[1].addr().await;
    devs[0]
        .node
        .remove_member(&devs[1].node.device_id())
        .unwrap();
    wait_until(5, "Mac 2 knows", || {
        devs[1].node.group_state().unwrap().removed
    })
    .await;
    let r = joiner.node.join(&removed_addr, PW).await;
    assert!(
        matches!(r, Err(CoreError::Closed) | Err(CoreError::Io(_))),
        "a removed device admits nobody: {r:?}"
    );
    assert!(!joiner.node.group_state().unwrap().in_group);
    for d in devs.iter().chain([&loner, &joiner]) {
        d.node.shutdown().await;
    }
}

// Case: the other side accepts the TCP connection but never answers; the join time limit is
// 400 ms.
// Expected: `Timeout` after roughly that long (well under 5 s); the device stays outside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_times_out_when_the_other_side_is_silent() {
    let root = tmp();
    let mut t = tuning();
    t.join_timeout = Duration::from_millis(400);
    let a = Dev::start_with("Mac", root.path(), Profile::Desktop, t).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let hold = tokio::spawn(async move {
        let mut socks = Vec::new();
        while let Ok((s, _)) = listener.accept().await {
            socks.push(s);
        }
    });
    let start = std::time::Instant::now();
    assert_eq!(
        a.node.join(&format!("127.0.0.1:{port}"), PW).await,
        Err(CoreError::Timeout)
    );
    let took = start.elapsed();
    assert!(took >= Duration::from_millis(400), "{took:?}");
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert!(!a.node.group_state().unwrap().in_group);
    hold.abort();
    a.node.shutdown().await;
}

// ------------------------------------------------------------------ join: passwords

// Case: three wrong passwords in a row, then the right one.
// Expected: each wrong one fails with WrongPassword; the admitter counts 1, 2, 3 and emits
// JoinAttemptFailed with those numbers in order; the right password still joins; the count
// stays 3 afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn wrong_passwords_are_counted_in_order() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    for n in 1..=3u32 {
        assert_eq!(
            b.node.join(&addr, "definitely wrong").await,
            Err(CoreError::WrongPassword)
        );
        wait_until(5, "attempt counted", || {
            a.node.group_state().unwrap().join_failures == n
        })
        .await;
    }
    let attempts: Vec<u32> = a
        .events
        .events()
        .iter()
        .filter_map(|e| match e {
            CoreEvent::JoinAttemptFailed { attempts } => Some(*attempts),
            _ => None,
        })
        .collect();
    assert_eq!(attempts, vec![1, 2, 3]);
    assert!(!b.node.group_state().unwrap().in_group);
    assert_eq!(b.node.static_peers().unwrap(), Vec::<String>::new());
    b.node.join(&addr, PW).await.unwrap();
    assert_eq!(a.node.group_state().unwrap().join_failures, 3);
    assert_eq!(a.node.group_state().unwrap().members.len(), 2);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: five wrong passwords from one address, then a sixth try with the RIGHT password.
// Expected: tries 1–5 fail with WrongPassword; the sixth is refused with TooManyAttempts and
// a wait of 1–300 s (the first lock-out is 5 minutes) even though the password is right; the
// admitter counts 6 attempts; nobody was added.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_wrong_passwords_lock_the_address_out() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    for i in 1..=5 {
        assert_eq!(
            b.node.join(&addr, "definitely wrong").await,
            Err(CoreError::WrongPassword),
            "try {i}"
        );
    }
    match b.node.join(&addr, PW).await {
        Err(CoreError::TooManyAttempts { retry_after_secs }) => {
            assert!((1..=300).contains(&retry_after_secs), "{retry_after_secs}");
        }
        other => panic!("expected TooManyAttempts, got {other:?}"),
    }
    wait_until(5, "six attempts counted", || {
        a.node.group_state().unwrap().join_failures == 6
    })
    .await;
    assert!(a
        .events
        .events()
        .contains(&CoreEvent::JoinAttemptFailed { attempts: 6 }));
    assert_eq!(a.node.group_state().unwrap().members.len(), 1);
    assert!(!b.node.group_state().unwrap().in_group);
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: four wrong passwords, then the right one, then (from a third device at the same
// address) four more wrong ones.
// Expected: a success clears the address's failures, so the later four are plain
// WrongPassword and never TooManyAttempts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_successful_join_clears_the_failures_of_its_address() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    let c = Dev::start("Mac 3", &root.path().join("c")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    for _ in 0..4 {
        assert_eq!(
            b.node.join(&addr, "definitely wrong").await,
            Err(CoreError::WrongPassword)
        );
    }
    b.node.join(&addr, PW).await.unwrap();
    for i in 0..4 {
        assert_eq!(
            c.node.join(&addr, "definitely wrong").await,
            Err(CoreError::WrongPassword),
            "try {i} after the success"
        );
    }
    c.node.join(&addr, PW).await.unwrap();
    assert_eq!(a.node.group_state().unwrap().members.len(), 3);
    for d in [&a, &b, &c] {
        d.node.shutdown().await;
    }
}

// ------------------------------------------------------------------ join: results

// Case: B joins A's group as a new person named "Ben"; C joins as a new person without a name.
// Expected: on every device the group has three members with their device names and kinds,
// three different persons (a team), Ben named, C unnamed; `JoinResult` names the admitter
// and lists the members known at that moment. Since 1.1 the new people are in A's shared
// group (shared epoch 1 everywhere, in_shared), not in A's My devices: A keeps My devices at
// epoch 1 with its typed password ("Show password" gives it); the joiners have no My devices
// (epoch None), do not know any password (password_known false, "Show password" None) and
// list no My devices static peer (A's address is kept for the shared group). 1.0 put them in
// A's one group: epoch 1, the password known and A's address as a static peer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn joining_as_new_people_makes_a_team() {
    let root = tmp();
    let a = Dev::start("Anna's Mac", &root.path().join("a")).await;
    let b = Dev::start_with(
        "Ben's iPhone",
        &root.path().join("b"),
        Profile::Phone,
        tuning(),
    )
    .await;
    let c = Dev::start("Cleo's Mac", &root.path().join("c")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    let rb = b
        .node
        .join_as(
            &addr,
            PW,
            JoinChoice::NewPerson {
                name: Some("Ben".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(rb.admitter_name, "Anna's Mac");
    assert_eq!(rb.members.len(), 2);
    let rc = c
        .node
        .join_as(
            &addr,
            PW,
            JoinChoice::NewPerson {
                name: Some("  ".into()),
            },
        )
        .await
        .unwrap();
    assert_eq!(rc.members.len(), 3);
    let (ia, ib, ic) = (a.node.device_id(), b.node.device_id(), c.node.device_id());
    wait_until(10, "everyone knows everyone and Ben's name", || {
        [&a, &b, &c].iter().all(|d| {
            let g = d.node.group_state().unwrap();
            g.members.len() == 3
                && g.members
                    .iter()
                    .any(|m| m.device == ib && m.person_name.is_some())
        })
    })
    .await;
    for d in [&a, &b, &c] {
        let g = d.node.group_state().unwrap();
        assert!(g.in_group && g.in_shared && !g.removed, "{}", d.name);
        assert_eq!(g.shared_epoch, Some(1), "{}", d.name);
        let mine = std::ptr::eq(d, &a);
        assert_eq!(
            (g.epoch, g.password_known, g.auto_password),
            (if mine { Some(1) } else { None }, mine, false),
            "{}",
            d.name
        );
        assert!(g.is_team, "{}", d.name);
        assert!(g.members[0].is_self, "this device first");
        let (ma, mb, mc) = (
            member(&g.members, ia),
            member(&g.members, ib),
            member(&g.members, ic),
        );
        assert_eq!(
            (ma.name.as_str(), ma.kind, ma.person, ma.person_name.clone()),
            ("Anna's Mac", DeviceKind::Mac, ia, None)
        );
        assert_eq!(
            (mb.name.as_str(), mb.kind, mb.person, mb.person_name.clone()),
            ("Ben's iPhone", DeviceKind::Iphone, ib, Some("Ben".into()))
        );
        assert_eq!(
            (mc.name.as_str(), mc.kind, mc.person, mc.person_name.clone()),
            ("Cleo's Mac", DeviceKind::Mac, ic, None)
        );
        assert_eq!(g.my_person, d.node.device_id());
    }
    assert_eq!(
        b.node.group_state().unwrap().my_person_name.as_deref(),
        Some("Ben")
    );
    for j in [&b, &c] {
        assert_eq!(j.node.static_peers().unwrap(), Vec::<String>::new());
        assert_eq!(j.node.reveal_password().unwrap(), None);
    }
    assert_eq!(a.node.static_peers().unwrap(), Vec::<String>::new());
    assert_eq!(a.node.reveal_password().unwrap().as_deref(), Some(PW));
    for d in [&a, &b, &c] {
        d.node.shutdown().await;
    }
}

// Case: B joins with the "Add my device" code A shows.
// Expected: B belongs to A's person (same person id on both, one person: not a team), and
// A's person name ("Anna") is B's person name too.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn joining_with_a_device_code_adds_a_device_of_the_same_person() {
    let root = tmp();
    let a = Dev::start("Anna's Mac", &root.path().join("a")).await;
    let b = Dev::start("Anna's iPhone", &root.path().join("b")).await;
    a.node.create_team(PW, Some("Anna")).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    let ia = a.node.device_id();
    for d in [&a, &b] {
        let g = d.node.group_state().unwrap();
        assert_eq!(g.members.len(), 2);
        assert!(!g.is_team, "{}", d.name);
        assert_eq!(g.my_person, ia, "{}", d.name);
        assert_eq!(g.my_person_name.as_deref(), Some("Anna"), "{}", d.name);
        assert!(g.members.iter().all(|m| m.person == ia));
    }
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: device codes that must not work: one used before, one that was cancelled, one that
// was replaced by a newer code, and the right code after five wrong ones.
// Expected: WrongDeviceCode each time; nobody is added. Since release-1.0 (e24cc6c, conn.rs)
// every refused code counts as a failed join attempt like a wrong password: 9 refusals → the
// admitter's join_failures is 9. The address is not locked out (the password was right), so a
// fresh code works afterwards. A code typed in lower case without the dash works.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn device_codes_that_are_used_cancelled_replaced_or_burned() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    let mine = |code: &str| JoinChoice::MyDevice { code: code.into() };
    let mut n = 0;
    let mut joiner = || {
        n += 1;
        let dir = root.path().join(format!("j{n}"));
        async move { Dev::start("Joiner", &dir).await }
    };

    // Used once already.
    let code = a.node.new_device_code().unwrap();
    let first = joiner().await;
    first
        .node
        .join_as(&addr, PW, mine(&code.to_lowercase().replace('-', "")))
        .await
        .expect("lower case without the dash is accepted");
    let second = joiner().await;
    assert_eq!(
        second.node.join_as(&addr, PW, mine(&code)).await,
        Err(CoreError::WrongDeviceCode),
        "used"
    );

    // Cancelled.
    let code = a.node.new_device_code().unwrap();
    a.node.cancel_device_code();
    assert_eq!(
        second.node.join_as(&addr, PW, mine(&code)).await,
        Err(CoreError::WrongDeviceCode),
        "cancelled"
    );

    // Replaced by a newer one.
    let old = a.node.new_device_code().unwrap();
    let _new = a.node.new_device_code().unwrap();
    assert_eq!(
        second.node.join_as(&addr, PW, mine(&old)).await,
        Err(CoreError::WrongDeviceCode),
        "replaced"
    );

    // Burned by five wrong tries.
    let code = a.node.new_device_code().unwrap();
    for _ in 0..5 {
        assert_eq!(
            second.node.join_as(&addr, PW, mine("2222-2222")).await,
            Err(CoreError::WrongDeviceCode)
        );
    }
    assert_eq!(
        second.node.join_as(&addr, PW, mine(&code)).await,
        Err(CoreError::WrongDeviceCode),
        "burned"
    );

    wait_until(5, "nine refused codes counted", || {
        a.node.group_state().unwrap().join_failures == 9
    })
    .await;
    let g = a.node.group_state().unwrap();
    assert_eq!(g.members.len(), 2, "only the first joiner was added");
    assert_eq!(g.join_failures, 9, "each refused code is a counted attempt");
    assert!(!second.node.group_state().unwrap().in_group);
    // A fresh code still works after all that (the address is not locked out).
    let code = a.node.new_device_code().unwrap();
    second.node.join_as(&addr, PW, mine(&code)).await.unwrap();
    for d in [&a, &first, &second] {
        d.node.shutdown().await;
    }
}

// Case: a wrong password together with a valid device code.
// Expected: WrongPassword (the password is checked first) and the code is not used up: the
// same code works with the right password afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_wrong_password_does_not_use_up_the_device_code() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    let addr = a.addr().await;
    let code = a.node.new_device_code().unwrap();
    let choice = JoinChoice::MyDevice { code };
    assert_eq!(
        b.node
            .join_as(&addr, "definitely wrong", choice.clone())
            .await,
        Err(CoreError::WrongPassword)
    );
    b.node.join_as(&addr, PW, choice).await.unwrap();
    assert_eq!(b.node.group_state().unwrap().my_person, a.node.device_id());
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// ------------------------------------------------------------------ remove

// Case: remove_member from every wrong state.
// Expected: this device → Invalid("cannot remove this device") (with or without a group);
// another id without a group → NoGroup; an id that is not in the group → NotFound("member
// <id>"); a member that is already removed → NotFound; called on a removed device →
// NotMember.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remove_member_error_table() {
    let root = tmp();
    let loner = Dev::start("Loner", &root.path().join("l")).await;
    let stranger = DeviceId::random();
    assert_eq!(
        loner.node.remove_member(&loner.node.device_id()),
        Err(CoreError::Invalid("cannot remove this device".into()))
    );
    assert_eq!(loner.node.remove_member(&stranger), Err(CoreError::NoGroup));

    let devs = group(&["Mac", "Mac 2", "Mac 3"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    let (ib, ic) = (b.node.device_id(), c.node.device_id());
    assert_eq!(
        a.node.remove_member(&a.node.device_id()),
        Err(CoreError::Invalid("cannot remove this device".into()))
    );
    assert_eq!(
        a.node.remove_member(&stranger),
        Err(CoreError::NotFound(format!("member {}", stranger.to_hex())))
    );
    assert!(!a.node.group_state().unwrap().password_change_recommended);

    a.node.remove_member(&ib).unwrap();
    assert_eq!(
        a.node.remove_member(&ib),
        Err(CoreError::NotFound(format!("member {}", ib.to_hex()))),
        "already removed"
    );
    wait_until(5, "B knows it was removed", || {
        b.node.group_state().unwrap().removed
    })
    .await;
    assert_eq!(b.node.remove_member(&ic), Err(CoreError::NotMember));
    assert_eq!(
        b.node.remove_member(&ib),
        Err(CoreError::Invalid("cannot remove this device".into()))
    );
    // C is still a member on A's side.
    let g = a.node.group_state().unwrap();
    assert!(!member(&g.members, ic).removed);
    for d in devs.iter().chain([&loner]) {
        d.node.shutdown().await;
    }
}

// Case: A removes B from a group of three (devices named so that the removed one would sort
// first by name).
// Expected: on A the list is this device, then current members, then removed ones; the
// removed entry has status SavedHere, 0 pending, not online; the peer count drops to 1; a
// password change is recommended on A only; MembersChanged is emitted on A.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removal_updates_the_member_list_and_counts() {
    let root = tmp();
    let devs = group(&["Zed", "Alpha", "Mike"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    let (ib, ic) = (b.node.device_id(), c.node.device_id());
    assert_eq!(a.node.sync_status().unwrap().total_peers, 2);
    let names = |d: &Dev| -> Vec<String> {
        d.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .map(|m| m.name.clone())
            .collect()
    };
    assert_eq!(names(a), ["Zed", "Alpha", "Mike"]);
    a.events.clear();
    a.node.remove_member(&ib).unwrap();
    assert!(a.events.events().contains(&CoreEvent::MembersChanged));
    let g = a.node.group_state().unwrap();
    assert_eq!(names(a), ["Zed", "Mike", "Alpha"]);
    let mb = member(&g.members, ib);
    assert!(mb.removed);
    // Not online from the moment it is removed, while its last session still closes (as the
    // online count; it used to show online until then).
    assert!(!mb.online);
    assert_eq!(mb.status, DeviceStatus::SavedHere);
    assert_eq!(mb.pending_changes, 0);
    assert!(g.password_change_recommended);
    wait_until(5, "B's session ended", || a.online() == 1).await;
    let st = a.node.sync_status().unwrap();
    assert_eq!((st.online_peers, st.total_peers), (1, 1));
    assert!(!member(&a.node.group_state().unwrap().members, ib).online);
    wait_until(5, "C learns it", || {
        member(&c.node.group_state().unwrap().members, ib).removed
    })
    .await;
    assert!(
        !c.node.group_state().unwrap().password_change_recommended,
        "only the device that removed someone prompts for a new password"
    );
    assert!(!member(&c.node.group_state().unwrap().members, ic).removed);
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: B is offline (its network is off) when A removes it; later B's network returns and it
// dials A again.
// Expected: B is told on that reconnect (RemovedFromGroup event exactly once, state removed,
// phase RemovedFromGroup), receives nothing written after the removal, keeps what it had; A
// never shows B online again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_removed_while_offline_learns_it_on_reconnect() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let before = a.note("before");
    wait_until(5, "synced", || b.has(&before)).await;
    b.node.set_network_allowed(false);
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    a.node.remove_member(&b.node.device_id()).unwrap();
    let after = a.note("after the removal");
    assert!(!b.node.group_state().unwrap().removed, "B cannot know yet");
    a.events.clear();

    b.node.set_network_allowed(true);
    wait_until(10, "B told on reconnect", || {
        b.node.group_state().unwrap().removed
    })
    .await;
    assert_eq!(
        b.events.count(|e| matches!(e, CoreEvent::RemovedFromGroup)),
        1
    );
    assert_eq!(
        b.node.sync_status().unwrap().phase,
        SyncPhase::RemovedFromGroup
    );
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(b.has(&before));
    assert!(!b.has(&after));
    assert_eq!(a.online(), 0);
    assert_eq!(
        a.events
            .count(|e| matches!(e, CoreEvent::PeerStatus { online: true, .. })),
        0,
        "a removed device never counts as connected"
    );
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: what a removed device may still do.
// Expected: change_password → NotMember; set_person_name → NotMember; an "Add my device"
// code can still be asked for but admits nobody; renaming the device works locally;
// "Show password" still shows the old password; founding a new group works and clears the
// removed state (group of one, epoch 1, new password).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_removed_device_can_and_cannot_do() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let kept = b.note("B's own note");
    a.node.remove_member(&b.node.device_id()).unwrap();
    wait_until(5, "B told", || b.node.group_state().unwrap().removed).await;

    assert_eq!(
        b.node.change_password("a brand new password").await,
        Err(CoreError::NotMember)
    );
    assert_eq!(b.node.set_person_name("Ben"), Err(CoreError::NotMember));
    assert_eq!(b.node.reveal_password().unwrap().as_deref(), Some(PW));
    b.node.rename_this_device("Renamed while removed").unwrap();
    assert_eq!(
        b.node.group_state().unwrap().this_name,
        "Renamed while removed"
    );

    b.node.create_group("B's own new group").await.unwrap();
    let g = b.node.group_state().unwrap();
    assert!(g.in_group && !g.removed);
    assert_eq!(g.epoch, Some(1));
    assert_eq!(g.members.len(), 1);
    assert_eq!(g.members[0].device, b.node.device_id());
    assert_eq!(
        b.node.reveal_password().unwrap().as_deref(),
        Some("B's own new group")
    );
    assert_eq!(b.node.sync_status().unwrap().phase, SyncPhase::UpToDate);
    assert!(b.has(&kept), "its favorites stay");
    wait_until(5, "listening again", || b.node.listen_port().is_some()).await;
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: B is removed and joins again with the SAME password (nobody changed it), using a
// device code.
// Expected: B is a current member again on both sides (not flagged removed), reconnects and
// receives what was written while it was out; A still recommends a password change.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removed_device_can_rejoin_with_the_unchanged_password() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let ib = b.node.device_id();
    a.node.remove_member(&ib).unwrap();
    wait_until(5, "B told", || b.node.group_state().unwrap().removed).await;
    let missed = a.note("written while B was out");

    b.join_mine(a, PW).await.unwrap();
    for d in [a, b] {
        let g = d.node.group_state().unwrap();
        assert_eq!(g.members.len(), 2, "{}", d.name);
        assert!(!member(&g.members, ib).removed, "{}", d.name);
    }
    assert!(!b.node.group_state().unwrap().removed);
    wait_until(10, "B catches up", || b.has(&missed)).await;
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;
    assert!(a.node.group_state().unwrap().password_change_recommended);
    // And it can be removed a second time.
    a.node.remove_member(&ib).unwrap();
    wait_until(5, "B told again", || b.node.group_state().unwrap().removed).await;
    assert_eq!(
        b.events.count(|e| matches!(e, CoreEvent::RemovedFromGroup)),
        2
    );
    for d in &devs {
        d.node.shutdown().await;
    }
}

// ------------------------------------------------------------------ change password

// Case: change_password from the wrong states and with bad input.
// Expected: no group + valid password → NoGroup; too short (with or without a group) →
// Invalid("password must have at least 10 characters"); nothing changes in either case.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn change_password_error_table() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    assert_eq!(
        a.node.change_password("a brand new password").await,
        Err(CoreError::NoGroup)
    );
    assert_eq!(
        a.node.change_password("short").await,
        Err(CoreError::Invalid(TOO_SHORT.into()))
    );
    assert!(!a.node.group_state().unwrap().in_group);
    a.node.create_group(PW).await.unwrap();
    assert_eq!(
        a.node.change_password("123456789").await,
        Err(CoreError::Invalid(TOO_SHORT.into()))
    );
    let g = a.node.group_state().unwrap();
    assert_eq!(g.epoch, Some(1));
    assert_eq!(a.node.reveal_password().unwrap().as_deref(), Some(PW));
    a.node.shutdown().await;
}

// Case: the founder changes the password twice (the second time back to the original).
// Expected: epoch 2 then 3; "Show password" follows; the Bonjour group tag changes with the
// group secret each time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn change_password_bumps_the_epoch_each_time() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.port().await;
    a.node.create_group(PW).await.unwrap();
    let tag = |d: &Dev| -> String {
        d.node
            .discovery_info()
            .unwrap()
            .txt
            .iter()
            .find(|(k, _)| k == "g")
            .unwrap()
            .1
            .clone()
    };
    let t1 = tag(&a);
    a.node.change_password("second password").await.unwrap();
    assert_eq!(a.node.group_state().unwrap().epoch, Some(2));
    assert_eq!(
        a.node.reveal_password().unwrap().as_deref(),
        Some("second password")
    );
    let t2 = tag(&a);
    assert_ne!(t1, t2);
    a.node.change_password(PW).await.unwrap();
    assert_eq!(a.node.group_state().unwrap().epoch, Some(3));
    assert_eq!(a.node.reveal_password().unwrap().as_deref(), Some(PW));
    assert_ne!(tag(&a), t2);
    a.node.shutdown().await;
}

// Case: a member that did not found the group (B) changes the password while A is connected
// and C is offline; C comes back later; then a new device D joins.
// Expected: A and (after reconnecting) C reach epoch 2 and stay connected; only B, who typed
// it, can show the new password (A and C: not known); D, joining as another of my devices
// with A's "Add my device" code, is refused with the old password (WrongPassword) and
// admitted by A with the new one, at epoch 2. (1.0 used a plain join; since 1.1 a plain join
// makes D a new person in A's shared group, which has no epoch 2.)
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_password_change_by_any_member_reaches_everyone() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2", "Mac 3"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    c.node.set_network_allowed(false);
    wait_until(5, "C offline", || a.online() == 1).await;
    b.node
        .change_password("typed on the second mac")
        .await
        .unwrap();
    wait_until(5, "A has epoch 2", || {
        a.node.group_state().unwrap().epoch == Some(2)
    })
    .await;
    assert_eq!(a.node.reveal_password().unwrap(), None);
    assert!(!a.node.group_state().unwrap().password_known);
    assert_eq!(
        b.node.reveal_password().unwrap().as_deref(),
        Some("typed on the second mac")
    );
    assert_eq!(c.node.group_state().unwrap().epoch, Some(1));

    c.node.set_network_allowed(true);
    wait_until(10, "C has epoch 2", || {
        c.node.group_state().unwrap().epoch == Some(2)
    })
    .await;
    assert_eq!(c.node.reveal_password().unwrap(), None);
    let note = a.note("still syncing after the change");
    wait_until(10, "sync continues", || b.has(&note) && c.has(&note)).await;

    let d = Dev::start("Mac 4", &root.path().join("d")).await;
    assert_eq!(
        d.join_mine(a, PW).await.unwrap_err(),
        CoreError::WrongPassword
    );
    d.join_mine(a, "typed on the second mac")
        .await
        .expect("the new password admits");
    assert_eq!(d.node.group_state().unwrap().epoch, Some(2));
    for x in devs.iter().chain([&d]) {
        x.node.shutdown().await;
    }
}

// ------------------------------------------------------------------ names

// Case: set_person_name from the wrong states, then on a member, twice.
// Expected: without a group → NoGroup; in a group the name is stored (trimmed), the second
// call replaces the first, and the connected member sees the latest name for that person.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_person_name_rules_and_propagation() {
    let root = tmp();
    let loner = Dev::start("Loner", &root.path().join("l")).await;
    assert_eq!(loner.node.set_person_name("Anna"), Err(CoreError::NoGroup));

    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    b.node.join(&a.addr().await, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1).await;
    b.node.set_person_name("  Ben  ").unwrap();
    assert_eq!(
        b.node.group_state().unwrap().my_person_name.as_deref(),
        Some("Ben")
    );
    b.node.set_person_name("Benjamin 王").unwrap();
    let ib = b.node.device_id();
    wait_until(5, "A sees the new name", || {
        member(&a.node.group_state().unwrap().members, ib)
            .person_name
            .as_deref()
            == Some("Benjamin 王")
    })
    .await;
    assert_eq!(a.node.group_state().unwrap().my_person_name, None);
    for d in [&loner, &a, &b] {
        d.node.shutdown().await;
    }
}

// Case: set_person_name on a group member named "Anna" with an empty name, only spaces, only
// tabs and newlines, only control characters, and a no-break space with a control character.
// Expected: Invalid("name not accepted") each time (the error this call already gives a
// refused name; before the test pass the person was named "Device"), nothing is written to the
// membership log, and the person stays "Anna".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn set_person_name_rejects_a_name_without_visible_characters() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    a.node.create_team(PW, Some("Anna")).await.unwrap();
    let entries = a.node.store().membership_log().unwrap().len();
    for bad in ["", "   ", "\t\n", "\u{0}\u{7}", "\u{a0}\u{1b}"] {
        assert_eq!(
            a.node.set_person_name(bad),
            Err(CoreError::Invalid("name not accepted".into())),
            "{bad:?}"
        );
    }
    assert_eq!(a.node.store().membership_log().unwrap().len(), entries);
    assert_eq!(
        a.node.group_state().unwrap().my_person_name.as_deref(),
        Some("Anna")
    );
    a.node.shutdown().await;
}

// Case: rename_this_device with an empty name, only spaces, and only control characters.
// Expected: Invalid("empty device name") each time (the apps show "Give this device a
// name."), and the name stays what it was.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rename_this_device_rejects_an_empty_name() {
    let root = tmp();
    let a = Dev::start("Studio Mac", root.path()).await;
    a.node.create_group(PW).await.unwrap();
    for bad in ["", "   ", "\t\n", "\u{0}\u{7}"] {
        assert_eq!(
            a.node.rename_this_device(bad),
            Err(CoreError::Invalid("empty device name".into())),
            "{bad:?}"
        );
    }
    let g = a.node.group_state().unwrap();
    assert_eq!(g.this_name, "Studio Mac");
    assert_eq!(g.members[0].name, "Studio Mac");
    a.node.shutdown().await;
}

// Case: rename_this_device outside a group, then inside one with a connected member; names
// with surrounding spaces, Chinese, an emoji, control characters and 100 characters.
// Expected: the stored name is trimmed, control characters dropped, cut to 64 characters;
// it survives a restart; in a group the other member sees the new name; MembersChanged is
// emitted on both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rename_this_device_table_and_propagation() {
    let root = tmp();
    let mut a = Dev::start("Mac", &root.path().join("a")).await;
    let long = "d".repeat(100);
    let rows: Vec<(&str, String)> = vec![
        ("  Studio  ", "Studio".into()),
        ("书房的 Mac", "书房的 Mac".into()),
        ("Mac 🖥", "Mac 🖥".into()),
        ("Stu\u{7}dio\n", "Studio".into()),
        (&long, "d".repeat(64)),
    ];
    for (input, want) in &rows {
        a.node.rename_this_device(input).unwrap();
        assert_eq!(&a.node.group_state().unwrap().this_name, want, "{input:?}");
        assert_eq!(&a.node.store().device_name(), want);
    }
    a.restart(tuning()).await;
    assert_eq!(a.node.group_state().unwrap().this_name, "d".repeat(64));

    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1).await;
    let ia = a.node.device_id();
    assert_eq!(
        member(&b.node.group_state().unwrap().members, ia).name,
        "d".repeat(64)
    );
    b.events.clear();
    a.node.rename_this_device("Wen's Studio Mac").unwrap();
    assert_eq!(
        a.node.group_state().unwrap().members[0].name,
        "Wen's Studio Mac"
    );
    wait_until(5, "B sees the new name", || {
        member(&b.node.group_state().unwrap().members, ia).name == "Wen's Studio Mac"
    })
    .await;
    assert!(b.events.events().contains(&CoreEvent::MembersChanged));
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// ------------------------------------------------------------------ orders

// Case: operations in an unusual order on one device: change the password before anyone
// joined, then admit a device with the new password, rename, remove, change again.
// Expected: every step succeeds and the state after each step is as listed (epochs 2 and 3,
// member counts 2, removed flag, recommendation set by the removal and cleared by the change).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn operations_in_an_unusual_order() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    a.node.change_password("second password").await.unwrap();
    assert_eq!(a.node.group_state().unwrap().epoch, Some(2));
    assert_eq!(
        b.node.join(&a.addr().await, PW).await,
        Err(CoreError::WrongPassword)
    );
    b.join_mine(&a, "second password").await.unwrap();
    assert_eq!(b.node.group_state().unwrap().epoch, Some(2));
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;

    a.node.rename_this_device("Renamed Mac").unwrap();
    a.node.remove_member(&b.node.device_id()).unwrap();
    assert!(a.node.group_state().unwrap().password_change_recommended);
    a.node.change_password("third password").await.unwrap();
    let g = a.node.group_state().unwrap();
    assert_eq!(g.epoch, Some(3));
    assert!(!g.password_change_recommended);
    assert_eq!(g.members.len(), 2);
    assert!(g.members[1].removed);
    assert_eq!(g.members[0].name, "Renamed Mac");
    wait_until(5, "B told", || b.node.group_state().unwrap().removed).await;
    assert_eq!(
        b.node.join(&a.addr().await, "second password").await,
        Err(CoreError::WrongPassword),
        "the removed device only knows the old password"
    );
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// Case: two devices each found their own group (My devices, same password); one then tries
// to join the other as its device with a wrong "Add my device" code; then each dials the
// other.
// Expected: the join is refused with WrongDeviceCode (1.0 refused any join locally with
// "already in a group"; since 1.1 a founder alone may join someone's group, and a join as a
// new person would put it in the other's shared group, see
// `joining_as_new_people_makes_a_team`). Nothing merges: dialing each other forms no session
// (the groups differ although the password matches), each group still has one member, neither
// is in a shared group and neither library received the other's note.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_founders_stay_separate() {
    let root = tmp();
    let a = Dev::start("Mac", &root.path().join("a")).await;
    let b = Dev::start("Mac 2", &root.path().join("b")).await;
    a.node.create_group(PW).await.unwrap();
    b.node.create_group(PW).await.unwrap();
    let (na, nb) = (a.note("A's"), b.note("B's"));
    assert_eq!(
        b.node
            .join_as(
                &a.addr().await,
                PW,
                JoinChoice::MyDevice {
                    code: "ABCD-2345".into()
                }
            )
            .await,
        Err(CoreError::WrongDeviceCode)
    );
    // Even dialing each other does nothing: the groups differ although the password matches.
    a.node.add_static_peer(&b.addr().await).unwrap();
    b.node.add_static_peer(&a.addr().await).unwrap();
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!((a.online(), b.online()), (0, 0));
    assert!(!a.has(&nb) && !b.has(&na));
    for d in [&a, &b] {
        let g = d.node.group_state().unwrap();
        assert_eq!((g.members.len(), g.in_shared), (1, false), "{}", d.name);
    }
    a.node.shutdown().await;
    b.node.shutdown().await;
}

// ------------------------------------------------------------------ while a member is away

// Case: B's network is off when A renames itself; later B's network returns.
// Expected: while apart B still shows A's old name "Mac"; after the reconnect B shows exactly
// "Renamed while apart" for A and has received MembersChanged.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rename_made_while_a_member_is_away_reaches_it_on_reconnect() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2"], root.path()).await;
    let (a, b) = (&devs[0], &devs[1]);
    let ia = a.node.device_id();
    b.node.set_network_allowed(false);
    wait_until(5, "apart", || a.online() == 0 && b.online() == 0).await;
    a.node.rename_this_device("Renamed while apart").unwrap();
    assert_eq!(
        member(&b.node.group_state().unwrap().members, ia).name,
        "Mac"
    );
    b.events.clear();

    b.node.set_network_allowed(true);
    wait_until(10, "B sees the new name", || {
        member(&b.node.group_state().unwrap().members, ia).name == "Renamed while apart"
    })
    .await;
    assert!(b.events.events().contains(&CoreEvent::MembersChanged));
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: three devices, B and C also connected directly (static peers). C's network is off
// when A removes B; B (connected to A) learns it at once and then saves a note; C's network
// returns.
// Expected: C learns the removal from A (B listed as removed on C), C never receives B's note
// written after the removal, and C is connected to A only (1 online peer); B stays removed
// with phase RemovedFromGroup.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_removal_reaches_a_member_who_was_away_and_cuts_the_removed_device_off() {
    let root = tmp();
    let devs = group(&["Mac", "Mac 2", "Mac 3"], root.path()).await;
    let (a, b, c) = (&devs[0], &devs[1], &devs[2]);
    let ib = b.node.device_id();
    c.node.add_static_peer(&b.addr().await).unwrap();
    wait_until(10, "B and C connected directly", || {
        b.online() == 2 && c.online() == 2
    })
    .await;

    c.node.set_network_allowed(false);
    wait_until(5, "C apart", || c.online() == 0 && a.online() == 1).await;
    a.node.remove_member(&ib).unwrap();
    wait_until(5, "B told", || b.node.group_state().unwrap().removed).await;
    let after = b.note("written by B after its removal");
    assert!(
        !member(&c.node.group_state().unwrap().members, ib).removed,
        "C cannot know yet"
    );

    c.node.set_network_allowed(true);
    wait_until(10, "C learns the removal", || {
        member(&c.node.group_state().unwrap().members, ib).removed
    })
    .await;
    wait_until(5, "C connected to A", || c.online() == 1).await;
    // Give a wrongly admitted session from B time to deliver (batch delay 300 ms).
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(
        !c.has(&after),
        "a removed device's later note must not reach C"
    );
    assert!(!a.has(&after));
    assert_eq!(c.online(), 1);
    assert_eq!(
        b.node.sync_status().unwrap().phase,
        SyncPhase::RemovedFromGroup
    );
    for d in &devs {
        d.node.shutdown().await;
    }
}

// Case: a person name made only of control characters ("\u{1}", "\u{7}\u{1b}") passed to
// create_team, and to join_as as a new person.
// Expected: both calls succeed (the device is in the group) and the person simply has no name,
// exactly as for a blank name: Ok(..), in_group, my_person_name None. Before the fix the group
// was created or joined and then the call returned Err(Invalid("name not accepted")) from the
// person-name step, so the apps showed an error for a join that had worked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_control_character_name_is_no_name_when_creating_or_joining() {
    let root = tmp();
    let a = Dev::start("Anna's Mac", &root.path().join("a")).await;
    let b = Dev::start("Ben's Mac", &root.path().join("b")).await;
    assert_eq!(a.node.create_team(PW, Some("\u{1}")).await, Ok(()));
    let ga = a.node.group_state().unwrap();
    assert!(ga.in_group, "the team exists");
    assert_eq!(ga.my_person_name, None, "no name, not an error");
    let addr = a.addr().await;
    let rb = b
        .node
        .join_as(
            &addr,
            PW,
            JoinChoice::NewPerson {
                name: Some("\u{7}\u{1b}".into()),
            },
        )
        .await;
    assert!(rb.is_ok(), "the join worked, so the call succeeds: {rb:?}");
    let gb = b.node.group_state().unwrap();
    assert!(gb.in_group && !gb.removed);
    assert_eq!(gb.my_person_name, None);
    a.node.shutdown().await;
    b.node.shutdown().await;
}
