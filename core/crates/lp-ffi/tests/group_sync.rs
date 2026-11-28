//! Group, sync and platform calls through the boundary: every error mapping, the joiner's
//! "attempts left" estimate, events on both sides, conflicts, teams, pause and discovery.

mod common;

use common::*;
use lp_ffi::*;
use std::sync::Arc;

const TOO_SHORT: &str = "password must have at least 10 characters";
const ALREADY: &str = "this device is already in a group";

fn new_person() -> FfiJoinAs {
    FfiJoinAs::NewPerson { name: None }
}

// Case: group calls on a device that is in no group.
// Expected: the state says so (not in a group, not removed, no epoch, no members, password
// unknown, 0 failures, not a team); sync phase NoGroup with 0 peers; "Show password" is
// None; remove_member → NoGroup (or Invalid for this device's own id); change_password,
// set_person_name → NoGroup; a too-short password for create_group or change_password →
// Invalid with the 10-character rule; the device is its own person (my_person_id = its device
// id; 1.0 reported the all-zero id). Last, new_device_code works since 1.1 (it makes My
// devices of one with a random password; 1.0 said NoGroup): a XXXX-XXXX code, and the device
// is then in a group at epoch 1 with auto_password and the password not known.
#[test]
fn group_calls_without_a_group() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let g = n.group_state().await.unwrap();
        assert_eq!(
            g,
            FfiGroupState {
                in_group: false,
                in_shared: false,
                removed: false,
                this_device_id: n.device_id(),
                this_name: "Studio".into(),
                epoch: None,
                members: vec![],
                password_change_recommended: false,
                password_known: false,
                join_failures: 0,
                short_code: n.short_code(),
                my_person_id: n.device_id(),
                my_person_name: None,
                is_team: false,
                auto_password: false,
            }
        );
        assert_eq!(
            n.sync_status().await.unwrap(),
            FfiSyncStatus {
                phase: FfiSyncPhase::NoGroup,
                online_peers: 0,
                total_peers: 0,
                pending_changes: 0,
                transfers_in_flight: 0,
            }
        );
        assert_eq!(n.reveal_password().await, Ok(None));
        assert_eq!(
            n.remove_member("cd".repeat(16)).await,
            Err(FfiError::NoGroup)
        );
        assert_eq!(
            n.remove_member(n.device_id()).await,
            Err(invalid("cannot remove this device"))
        );
        assert_eq!(
            n.change_password("a long enough password".into()).await,
            Err(FfiError::NoGroup)
        );
        assert_eq!(
            n.change_password("short".into()).await,
            Err(invalid(TOO_SHORT))
        );
        assert_eq!(
            n.set_person_name("Wen".into()).await,
            Err(FfiError::NoGroup)
        );
        for pw in ["", "123456789", "九个字符不够长呀"] {
            assert_eq!(
                n.create_group(pw.into(), None).await,
                Err(invalid(TOO_SHORT)),
                "{pw:?}"
            );
        }
        assert!(!n.group_state().await.unwrap().in_group);
        let code = n.new_device_code().unwrap();
        assert_eq!((code.len(), code.as_bytes()[4]), (9, b'-'), "{code}");
        n.cancel_device_code();
        let g = n.group_state().await.unwrap();
        assert_eq!(
            (g.in_group, g.epoch, g.auto_password, g.password_known),
            (true, Some(1), true, false)
        );
        n.shutdown().await;
    });
}

// Case: create a group with a person name, then try to create one again; ask for device
// codes; rename the device (also with an empty name); set the person name; change the
// password.
// Expected: the group has this device as its only member with the person named; a second
// create is Invalid("this device is already in a group"); device codes look like XXXX-XXXX
// and differ; an empty device name is Invalid("empty device name") and a real one is
// reported by `device_name()` and the member list; the password change gives epoch 2 and the
// new password is shown.
#[test]
fn founder_operations() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        n.create_group(PW.into(), Some("  Wen  ".into()))
            .await
            .unwrap();
        let g = n.group_state().await.unwrap();
        assert!(g.in_group && !g.removed && !g.is_team);
        assert_eq!(g.epoch, Some(1));
        assert!(g.password_known && !g.password_change_recommended);
        assert_eq!(g.my_person_id, n.device_id());
        assert_eq!(g.my_person_name.as_deref(), Some("Wen"));
        assert_eq!(
            g.members,
            vec![FfiMember {
                device_id: n.device_id(),
                name: "Studio".into(),
                kind: FfiDeviceKind::Mac,
                is_this_device: true,
                online: false,
                removed: false,
                status: FfiDeviceStatus::SavedHere,
                last_seen_ms: 0,
                pending_changes: 0,
                person_id: n.device_id(),
                person_name: Some("Wen".into()),
            }]
        );
        assert_eq!(n.reveal_password().await, Ok(Some(PW.into())));
        assert_eq!(n.sync_status().await.unwrap().phase, FfiSyncPhase::UpToDate);
        assert_eq!(n.create_group(PW.into(), None).await, Err(invalid(ALREADY)));

        let c1 = n.new_device_code().unwrap();
        let c2 = n.new_device_code().unwrap();
        for c in [&c1, &c2] {
            assert_eq!(c.len(), 9);
            assert_eq!(c.as_bytes()[4], b'-');
            assert!(c
                .chars()
                .all(|ch| ch == '-' || ch.is_ascii_uppercase() || ch.is_ascii_digit()));
        }
        assert_ne!(c1, c2);

        for bad in ["", "   ", "\n"] {
            assert_eq!(
                n.rename_this_device(bad.into()).await,
                Err(invalid("empty device name")),
                "{bad:?}"
            );
        }
        assert_eq!(n.device_name(), "Studio");
        n.rename_this_device("  书房的 Mac 🖥  ".into())
            .await
            .unwrap();
        assert_eq!(n.device_name(), "书房的 Mac 🖥");
        let g = n.group_state().await.unwrap();
        assert_eq!(g.this_name, "书房的 Mac 🖥");
        assert_eq!(g.members[0].name, "书房的 Mac 🖥");

        n.set_person_name("文".into()).await.unwrap();
        assert_eq!(
            n.group_state().await.unwrap().my_person_name.as_deref(),
            Some("文")
        );

        n.change_password("a second long password".into())
            .await
            .unwrap();
        assert_eq!(n.group_state().await.unwrap().epoch, Some(2));
        assert_eq!(
            n.reveal_password().await,
            Ok(Some("a second long password".into()))
        );
        assert_eq!(
            n.remove_member("cd".repeat(16)).await.err(),
            Some(not_found(&format!("member {}", "cd".repeat(16))))
        );
        n.shutdown().await;
    });
}

// Case: `join` failing before or without a password check: the network is not allowed; the
// host is empty or has a space; nothing listens on the port; the device at the address is in
// no group; a founder of its own group (one device) joins that device as a new person.
// Expected: NetworkNotAllowed; Invalid("empty host") / Invalid("host contains invalid
// characters"); Io; Closed; and Closed for the founder too: since 1.1 joining a shared group
// as a new person keeps My devices, so it is not refused up front (1.0: Invalid("this device
// is already in a group"); the refusal for a linked device joining as someone's device is in
// lp-node `join_when_already_in_a_group_is_refused`). None of them leaves the joiner in a
// (new) group or adds a static peer; the founder keeps its group of one.
#[test]
fn join_error_mapping() {
    let (ta, tb, tc) = (
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
        tempfile::tempdir().unwrap(),
    );
    let loner = start(ta.path(), "Loner");
    let b = start(tb.path(), "Laptop");
    let founder = start(tc.path(), "Founder");
    block(async {
        loner.set_network_allowed(true).await;
        let loner_port = loner.discovery_info().unwrap().port;
        let closed_port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let join = |host: &str, port: u16| {
            let b = &b;
            let host = host.to_string();
            async move { b.join(host, port, PW.into(), new_person()).await.err() }
        };
        b.set_network_allowed(false).await;
        assert_eq!(
            join("127.0.0.1", loner_port).await,
            Some(FfiError::NetworkNotAllowed)
        );
        b.set_network_allowed(true).await;
        assert_eq!(join("", loner_port).await, Some(invalid("empty host")));
        assert_eq!(
            join("bad host", loner_port).await,
            Some(invalid("host contains invalid characters"))
        );
        assert_eq!(
            join("127.0.0.1", 0).await,
            Some(invalid("port must be a number from 1 to 65535"))
        );
        let e = join("127.0.0.1", closed_port).await;
        assert!(matches!(e, Some(FfiError::Io { .. })), "{e:?}");
        assert_eq!(join("127.0.0.1", loner_port).await, Some(FfiError::Closed));
        assert!(!b.group_state().await.unwrap().in_group);
        assert_eq!(b.static_peers(), Ok(vec![]));

        founder.create_group(PW.into(), None).await.unwrap();
        assert_eq!(
            founder
                .join("127.0.0.1".into(), loner_port, PW.into(), new_person())
                .await
                .err(),
            Some(FfiError::Closed)
        );
        let g = founder.group_state().await.unwrap();
        assert_eq!((g.in_group, g.in_shared, g.members.len()), (true, false, 1));
        assert_eq!(founder.static_peers(), Ok(vec![]));
        for n in [&loner, &b, &founder] {
            n.shutdown().await;
        }
    });
}

// Case: wrong passwords typed on the joiner, six times against the same host.
// Expected: the joiner's estimate counts down: attempts_left 4, 3, 2, 1, 0; the sixth try
// (even with the right password) is TooManyAttempts with a wait of 1–300 s; the admitter
// reports the failures to its app (JoinAttemptFailed with attempts 1…6) and counts 6.
#[test]
fn wrong_password_counts_down_to_the_lock_out() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = start(ta.path(), "Studio");
    let b = start(tb.path(), "Laptop");
    block(async {
        a.create_group(PW.into(), None).await.unwrap();
        let port = a.discovery_info().unwrap().port;
        for left in [4u32, 3, 2, 1, 0] {
            assert_eq!(
                b.join(
                    "127.0.0.1".into(),
                    port,
                    "a wrong password".into(),
                    new_person()
                )
                .await
                .err(),
                Some(FfiError::WrongPassword {
                    attempts_left: Some(left)
                })
            );
        }
        match b
            .join("127.0.0.1".into(), port, PW.into(), new_person())
            .await
        {
            Err(FfiError::TooManyAttempts { retry_after_secs }) => {
                assert!((1..=300).contains(&retry_after_secs), "{retry_after_secs}")
            }
            other => panic!("expected TooManyAttempts, got {other:?}"),
        }
        wait_for("six failures on the admitter", 5, || async {
            a.group_state().await.unwrap().join_failures == 6
        })
        .await;
        a.events.wait(5, "JoinAttemptFailed 6", |e| {
            *e == FfiEvent::JoinAttemptFailed { attempts: 6 }
        });
        let attempts: Vec<u32> = a
            .events
            .all()
            .iter()
            .filter_map(|e| match e {
                FfiEvent::JoinAttemptFailed { attempts } => Some(*attempts),
                _ => None,
            })
            .collect();
        assert_eq!(attempts, vec![1, 2, 3, 4, 5, 6]);
        assert!(!b.group_state().await.unwrap().in_group);
        a.shutdown().await;
        b.shutdown().await;
    });
}

// Case: the "attempts left" estimate is kept per host name: wrong passwords through
// "localhost", "LOCALHOST" and "localhost." (one counter), then one through "127.0.0.1"
// (another counter); then a successful join, a removal, and one more wrong password.
// Expected: 4, 3, 2 for the three spellings of localhost; 4 for the first try through the
// IP address (a separate estimate, although the admitter counts per address); the success
// lists 2 members; after it (and the removal, which since 1.1 takes B out of A's shared group:
// in_shared false rather than "removed", which is about My devices) the estimate starts again
// at 4.
#[test]
fn attempts_left_is_per_host_and_resets_on_success() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = start(ta.path(), "Studio");
    let b = start(tb.path(), "Laptop");
    block(async {
        a.create_group(PW.into(), None).await.unwrap();
        let port = a.discovery_info().unwrap().port;
        let wrong = |host: &str| {
            let b = &b;
            let host = host.to_string();
            async move {
                b.join(host, port, "a wrong password".into(), new_person())
                    .await
                    .err()
            }
        };
        let left = |n| {
            Some(FfiError::WrongPassword {
                attempts_left: Some(n),
            })
        };
        assert_eq!(wrong("localhost").await, left(4));
        assert_eq!(wrong("LOCALHOST").await, left(3));
        assert_eq!(wrong(" localhost. ").await, left(2));
        assert_eq!(wrong("127.0.0.1").await, left(4));

        // The admitter has now seen four failures from this address; the fifth try is right.
        let j = b
            .join("localhost".into(), port, PW.into(), new_person())
            .await
            .unwrap();
        assert_eq!(j.admitter_name, "Studio");
        assert_eq!(j.members.len(), 2);
        // B is a teammate (a new person): removed as a whole person.
        let bp = b.group_state().await.unwrap().my_person_id;
        assert_eq!(a.remove_person(bp).await.unwrap(), 1);
        wait_for("B out of the shared group", 5, || async {
            !b.group_state().await.unwrap().in_shared
        })
        .await;
        assert_eq!(wrong("localhost").await, left(4), "reset by the success");
        a.shutdown().await;
        b.shutdown().await;
    });
}

// Case: two devices of one person sync a note and a file; then one is removed.
// Expected: (in events) each side sees PeerStatus{peer: the other's id, online: true}; B gets
// ItemArrived with the note's id, title, A's id and A's name; A gets DeliveryChanged{peer: B};
// B's incoming file transfer events carry the favorite's id (not a thumbnail) and end with
// TransferFinished{ok: true, incoming: true}; A's outgoing ones end with
// TransferFinished{ok: true, incoming: false}; B's file is complete with the same bytes;
// after the removal B gets RemovedFromGroup once and PeerStatus{online: false}; B still
// advertises (since 0f0ee15, so it can be invited again) but without the group tag `g`.
#[test]
fn events_on_both_sides_of_a_sync() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = start(ta.path(), "Studio Mac");
    let b = start(tb.path(), "Laptop");
    block(async {
        pair(&a, &b).await;
        let (ia, ib) = (a.device_id(), b.device_id());
        a.events.wait(5, "A: B online", |e| {
            *e == FfiEvent::PeerStatus {
                peer: ib.clone(),
                online: true,
            }
        });
        b.events.wait(5, "B: A online", |e| {
            *e == FfiEvent::PeerStatus {
                peer: ia.clone(),
                online: true,
            }
        });
        a.events
            .wait(5, "A: members changed", |e| *e == FfiEvent::MembersChanged);
        b.events
            .wait(5, "B: members changed", |e| *e == FfiEvent::MembersChanged);

        let id = n_note(&a, "Lunch 午餐 at noon").await;
        b.events.wait(5, "ItemArrived", |e| {
            *e == FfiEvent::ItemArrived {
                id: id.clone(),
                title: "Lunch 午餐 at noon".into(),
                from: ia.clone(),
                from_name: "Studio Mac".into(),
            }
        });
        a.events.wait(5, "DeliveryChanged", |e| {
            *e == FfiEvent::DeliveryChanged { peer: ib.clone() }
        });
        b.events
            .wait(5, "B: library changed", |e| *e == FfiEvent::LibraryChanged);
        assert_eq!(
            b.events
                .count(|e| matches!(e, FfiEvent::ItemArrived { .. })),
            1
        );

        let src = ta.path().join("clip.bin");
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        let fav = a
            .import_file(src.to_string_lossy().into(), None, None)
            .await
            .unwrap()
            .favorite_id;
        let hash = a
            .favorite(fav.clone())
            .await
            .unwrap()
            .summary
            .asset_hash
            .unwrap();
        b.events.wait(10, "B: transfer finished", |e| {
            *e == FfiEvent::TransferFinished {
                hash: hash.clone(),
                favorite_id: Some(fav.clone()),
                is_thumbnail: false,
                ok: true,
                incoming: true,
            }
        });
        a.events.wait(10, "A: upload finished", |e| {
            *e == FfiEvent::TransferFinished {
                hash: hash.clone(),
                favorite_id: Some(fav.clone()),
                is_thumbnail: false,
                ok: true,
                incoming: false,
            }
        });
        for e in b.events.all() {
            if let FfiEvent::TransferProgress {
                hash: h,
                favorite_id,
                is_thumbnail,
                done,
                total,
                incoming,
            } = e
            {
                assert_eq!(h, hash);
                assert_eq!(favorite_id, Some(fav.clone()));
                assert!(!is_thumbnail && incoming);
                assert_eq!(total, 300_000);
                assert!(done <= total);
            }
        }
        let d = b.favorite(fav.clone()).await.unwrap();
        assert_eq!(d.summary.local_state, FfiLocalState::Local);
        assert_eq!(d.origin_name, "Studio Mac");
        assert!(!d.summary.origin_is_this_device);
        assert_eq!(d.summary.origin_device_id, ia);
        assert_eq!(std::fs::read(d.file_path.unwrap()).unwrap(), data);
        assert_eq!(d.added_by, None, "the same person added it");
        assert_eq!(
            b.thumbnail_jobs(10).await.unwrap().len(),
            0,
            "only the device that imported a file makes its thumbnail"
        );
        let e = b
            .set_thumbnail(fav.clone(), vec![0xff, 0xd8, 0xff, 0xd9])
            .await
            .err();
        assert!(matches!(e, Some(FfiError::Invalid { .. })), "{e:?}");

        b.events.clear();
        a.remove_member(ib.clone()).await.unwrap();
        b.events
            .wait(5, "removed", |e| *e == FfiEvent::RemovedFromGroup);
        b.events.wait(5, "A offline", |e| {
            *e == FfiEvent::PeerStatus {
                peer: ia.clone(),
                online: false,
            }
        });
        assert_eq!(b.events.count(|e| *e == FfiEvent::RemovedFromGroup), 1);
        let g = b.group_state().await.unwrap();
        assert!(g.removed);
        assert_eq!(
            b.sync_status().await.unwrap().phase,
            FfiSyncPhase::RemovedFromGroup
        );
        let info = b
            .discovery_info()
            .expect("a removed device stays invitable");
        assert_eq!(info.txt.get("g"), None, "no group tag once removed");
        assert_eq!(info.txt.get("i").map(String::as_str), Some("1"));
        assert_eq!(b.remove_member(ia.clone()).await, Err(FfiError::NotMember));
        assert_eq!(
            b.change_password("another long password".into()).await,
            Err(FfiError::NotMember)
        );
        assert_eq!(
            b.set_person_name("x".into()).await,
            Err(FfiError::NotMember)
        );
        a.shutdown().await;
        b.shutdown().await;
    });
}

async fn n_note(n: &LocalPocketNode, body: &str) -> String {
    note(n, body).await
}

// Case: the app removes its event listener, things happen, then it sets a new listener.
// Expected: nothing is delivered to the old listener after its removal; events from while
// there was no listener are not replayed; the new listener receives what happens next.
#[test]
fn the_event_listener_can_be_removed_and_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        note(&n, "one").await;
        n.events
            .wait(5, "first change", |e| *e == FfiEvent::LibraryChanged);
        n.set_event_listener(None);
        n.events.clear();
        note(&n, "two").await;
        n.record_clip(FfiNewClip {
            content: FfiClipInput::Text {
                text: "clip".into(),
            },
            source_app: None,
        })
        .await
        .unwrap();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        assert_eq!(n.events.all(), vec![]);

        let second = Arc::new(Events::default());
        n.set_event_listener(Some(second.clone()));
        n.create_group(PW.into(), None).await.unwrap();
        second.wait(5, "members changed", |e| *e == FfiEvent::MembersChanged);
        assert!(
            !second.any(|e| *e == FfiEvent::HistoryChanged),
            "the clip recorded earlier is not replayed"
        );
        assert_eq!(n.events.all(), vec![]);
        n.shutdown().await;
    });
}

// Case: both devices edit the title of the same favorite while apart (TC15), then reconnect;
// the conflict is resolved on A with "keep B"; a second favorite gets the same treatment and
// is resolved with "keep both".
// Expected: both report one conflict on field "title" whose two sides carry the two device
// ids, device names and the two titles; the badge is Conflict and `has_conflict` is set;
// resolving returns no copy for A/B choices and clears the conflict on both devices with
// the chosen title everywhere; "keep both" keeps side A's title on the favorite and returns
// the id of a new favorite titled "<side B's title> (<that device's name> version)".
#[test]
fn conflicts_through_the_boundary() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = start(ta.path(), "Studio Mac");
    let b = start(tb.path(), "Laptop");
    block(async {
        pair(&a, &b).await;
        let (ia, ib) = (a.device_id(), b.device_id());
        let mut ids = Vec::new();
        for body in ["shopping list", "packing list"] {
            ids.push(note(&a, body).await);
        }
        wait_for("both on B", 10, || async {
            b.favorite(ids[0].clone()).await.is_ok() && b.favorite(ids[1].clone()).await.is_ok()
        })
        .await;
        a.set_network_allowed(false).await;
        b.set_network_allowed(false).await;
        wait_for("apart", 5, || async {
            a.sync_status().await.unwrap().online_peers == 0
                && b.sync_status().await.unwrap().online_peers == 0
        })
        .await;
        for id in &ids {
            a.update(id.clone(), Some("Title (Mac)".into()), None, None)
                .await
                .unwrap();
            b.update(id.clone(), Some("Title (Laptop)".into()), None, None)
                .await
                .unwrap();
        }
        a.set_network_allowed(true).await;
        b.set_network_allowed(true).await;
        for n in [&a, &b] {
            wait_for("conflicts visible", 15, || async {
                n.favorite(ids[0].clone()).await.unwrap().conflicts.len() == 1
                    && n.favorite(ids[1].clone()).await.unwrap().conflicts.len() == 1
            })
            .await;
        }
        for n in [&a, &b] {
            let d = n.favorite(ids[0].clone()).await.unwrap();
            assert!(d.summary.has_conflict);
            assert_eq!(d.summary.delivery, FfiDeliveryState::Conflict);
            let c = &d.conflicts[0];
            assert_eq!(c.field, "title");
            let mut sides = vec![
                (
                    c.a.device_id.clone(),
                    c.a.device_name.clone(),
                    c.a.text.clone(),
                ),
                (
                    c.b.device_id.clone(),
                    c.b.device_name.clone(),
                    c.b.text.clone(),
                ),
            ];
            sides.sort();
            let mut want = vec![
                (
                    ia.clone(),
                    "Studio Mac".to_string(),
                    "Title (Mac)".to_string(),
                ),
                (
                    ib.clone(),
                    "Laptop".to_string(),
                    "Title (Laptop)".to_string(),
                ),
            ];
            want.sort();
            assert_eq!(sides, want);
            assert_eq!(
                (c.a.asset_hash.clone(), c.b.asset_hash.clone()),
                (None, None)
            );
            assert!(c.a.edited_ms > 1_600_000_000_000 && c.b.edited_ms > 1_600_000_000_000);
            assert!(["Title (Mac)", "Title (Laptop)"].contains(&d.summary.title.as_str()));
        }
        let listed = a.favorites(query()).await.unwrap();
        assert!(listed
            .iter()
            .all(|f| f.has_conflict && f.delivery == FfiDeliveryState::Conflict));

        // Keep side B of the first one.
        let side_b = a.favorite(ids[0].clone()).await.unwrap().conflicts[0]
            .b
            .text
            .clone();
        assert_eq!(
            a.resolve_conflict(ids[0].clone(), FfiConflictChoice::B)
                .await,
            Ok(None)
        );
        for n in [&a, &b] {
            wait_for("resolved everywhere", 10, || async {
                let d = n.favorite(ids[0].clone()).await.unwrap();
                d.conflicts.is_empty() && d.summary.title == side_b
            })
            .await;
            assert!(
                !n.favorite(ids[0].clone())
                    .await
                    .unwrap()
                    .summary
                    .has_conflict
            );
        }

        // Keep both of the second one.
        let before = a.favorite(ids[1].clone()).await.unwrap().conflicts[0].clone();
        let copy = a
            .resolve_conflict(ids[1].clone(), FfiConflictChoice::KeepBoth)
            .await
            .unwrap()
            .expect("keep both makes a copy");
        assert_ne!(copy, ids[1]);
        assert_eq!(
            a.favorite(ids[1].clone()).await.unwrap().summary.title,
            before.a.text
        );
        assert_eq!(
            a.favorite(copy.clone()).await.unwrap().summary.title,
            format!("{} ({} version)", before.b.text, before.b.device_name),
            "the copy is named after the device whose version it holds"
        );
        assert!(a
            .favorite(ids[1].clone())
            .await
            .unwrap()
            .conflicts
            .is_empty());
        wait_for("the copy reaches B", 10, || async {
            b.favorite(copy.clone()).await.is_ok()
                && b.favorite(ids[1].clone())
                    .await
                    .unwrap()
                    .conflicts
                    .is_empty()
        })
        .await;
        assert_eq!(a.counts().await.unwrap().all, 3);
        a.shutdown().await;
        b.shutdown().await;
    });
}

// Case: a team: Wen founds the group, Ben joins as a new person. Wen keeps one private note
// and shares a collection with one note; Ben adds a note to the shared collection.
// Expected: both report a team with two persons and the names; Ben receives the shared
// collection (flagged team) and its note (flagged team, added by "Wen") but never Wen's
// private note; Wen receives Ben's note, added by "Ben"; on its own device a note has no
// "added by".
#[test]
fn teams_through_the_boundary() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let wen = start(ta.path(), "Wen's Mac");
    let ben = start(tb.path(), "Ben's Mac");
    block(async {
        wen.create_group(PW.into(), Some("Wen".into()))
            .await
            .unwrap();
        let port = wen.discovery_info().unwrap().port;
        let private = note(&wen, "Wen's private note").await;
        let j = ben
            .join(
                "127.0.0.1".into(),
                port,
                PW.into(),
                FfiJoinAs::NewPerson {
                    name: Some("Ben".into()),
                },
            )
            .await
            .unwrap();
        assert_eq!(j.admitter_name, "Wen's Mac");
        let menus = wen.create_collection("Menus".into(), None).await.unwrap();
        wen.set_collection_team(menus.clone(), true).await.unwrap();
        let shared = wen
            .create_text(
                FfiFavoriteKind::Text,
                None,
                "Lunch menu".into(),
                Some(menus.clone()),
            )
            .await
            .unwrap();
        wait_for("Ben has the shared note", 10, || async {
            ben.favorite(shared.clone()).await.is_ok()
        })
        .await;

        for n in [&wen, &ben] {
            wait_for("names known", 10, || async {
                let g = n.group_state().await.unwrap();
                g.members.len() == 2 && g.members.iter().all(|m| m.person_name.is_some())
            })
            .await;
            let g = n.group_state().await.unwrap();
            assert!(g.is_team);
            let by_id = |id: String| {
                g.members
                    .iter()
                    .find(|m| m.device_id == id)
                    .unwrap()
                    .clone()
            };
            let (mw, mb) = (by_id(wen.device_id()), by_id(ben.device_id()));
            assert_eq!(mw.person_id, wen.device_id());
            assert_eq!(mb.person_id, ben.device_id());
            assert_eq!(mw.person_name.as_deref(), Some("Wen"));
            assert_eq!(mb.person_name.as_deref(), Some("Ben"));
            assert_eq!(g.my_person_id, n.device_id());
            assert!(g.members[0].is_this_device);
        }
        assert_eq!(
            ben.group_state().await.unwrap().my_person_name.as_deref(),
            Some("Ben")
        );

        let d = ben.favorite(shared.clone()).await.unwrap();
        assert!(d.team);
        assert_eq!(d.added_by.as_deref(), Some("Wen"));
        assert_eq!(d.origin_name, "Wen's Mac");
        let cols = ben.collections().await.unwrap();
        assert_eq!(cols.len(), 1);
        assert!(cols[0].team);
        assert_eq!(cols[0].name, "Menus");
        let on_wen = wen.favorite(shared.clone()).await.unwrap();
        assert!(on_wen.team);
        assert_eq!(on_wen.added_by, None);
        assert!(!wen.favorite(private.clone()).await.unwrap().team);

        let from_ben = ben
            .create_text(
                FfiFavoriteKind::Text,
                None,
                "Dinner menu".into(),
                Some(menus.clone()),
            )
            .await
            .unwrap();
        wait_for("Wen has Ben's note", 10, || async {
            wen.favorite(from_ben.clone()).await.is_ok()
        })
        .await;
        assert_eq!(
            wen.favorite(from_ben).await.unwrap().added_by.as_deref(),
            Some("Ben")
        );
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(
            matches!(ben.favorite(private).await, Err(FfiError::NotFound { .. })),
            "a private note never reaches another person"
        );
        assert_eq!(ben.counts().await.unwrap().all, 2);
        wen.shutdown().await;
        ben.shutdown().await;
    });
}

// Case: sync is paused and resumed through `update_settings` on a connected device; a note
// is saved while paused.
// Expected: paused → nothing advertised, phase Paused, the peer offline, the note's badge
// Waiting and the peer's line Paused; right after the un-pausing call returns there is
// discovery info again (no polling); then the note is delivered and the badge is Synced.
#[test]
fn pausing_through_settings() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = start(ta.path(), "Studio");
    let b = start(tb.path(), "Laptop");
    block(async {
        pair(&a, &b).await;
        let mut st = a.settings().await.unwrap();
        st.sync_paused = true;
        a.update_settings(st.clone()).await.unwrap();
        wait_for("offline", 5, || async {
            b.sync_status().await.unwrap().online_peers == 0
        })
        .await;
        assert_eq!(a.discovery_info(), None);
        let id = note(&a, "saved while paused").await;
        let s = a.sync_status().await.unwrap();
        assert_eq!(
            (s.phase, s.online_peers, s.total_peers, s.pending_changes),
            (FfiSyncPhase::Paused, 0, 1, 1)
        );
        let d = a.favorite(id.clone()).await.unwrap();
        assert_eq!(d.summary.delivery, FfiDeliveryState::Waiting);
        assert_eq!(d.delivery_lines.len(), 2);
        assert_eq!(d.delivery_lines[1].status, FfiDeviceStatus::Paused);
        assert_eq!(d.delivery_lines[1].device_id, b.device_id());
        assert_eq!(d.delivery_lines[1].name, "Laptop");
        assert!(!d.delivery_lines[1].is_this_device);
        let g = a.group_state().await.unwrap();
        assert_eq!(g.members[1].status, FfiDeviceStatus::Paused);
        assert_eq!(g.members[1].pending_changes, 1);

        st.sync_paused = false;
        a.update_settings(st).await.unwrap();
        assert!(
            a.discovery_info().is_some(),
            "advertised right after resuming"
        );
        wait_for("delivered", 10, || async {
            a.favorite(id.clone()).await.unwrap().summary.delivery == FfiDeliveryState::Synced
        })
        .await;
        assert!(b.favorite(id).await.is_ok());
        assert!(a.group_state().await.unwrap().members[1].last_seen_ms > 1_600_000_000_000);
        a.shutdown().await;
        b.shutdown().await;
    });
}

// Case: static peers through the boundary: a host name with a trailing dot, an IPv6
// literal, a duplicate, invalid hosts; removal with a valid, an unknown and a malformed
// endpoint string.
// Expected: the list holds normalized `host:port` strings without duplicates; invalid hosts
// and malformed strings are Invalid and change nothing; removing an unknown address is fine.
#[test]
fn static_peers_through_the_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    assert_eq!(n.static_peers(), Ok(vec![]));
    n.add_static_peer("Studio-Mac.local.".into(), 52011)
        .unwrap();
    n.add_static_peer("::1".into(), 52012).unwrap();
    n.add_static_peer(" studio-mac.local ".into(), 52011)
        .unwrap();
    n.add_static_peer("Studio-Mac.local".into(), 52011).unwrap();
    assert_eq!(
        n.static_peers(),
        Ok(vec![
            "Studio-Mac.local:52011".to_string(),
            "[::1]:52012".to_string(),
            "studio-mac.local:52011".to_string(),
        ])
    );
    assert_eq!(n.add_static_peer("".into(), 1), Err(invalid("empty host")));
    assert_eq!(
        n.add_static_peer("a b".into(), 1),
        Err(invalid("host contains invalid characters"))
    );
    assert_eq!(
        n.add_static_peer("host".into(), 0),
        Err(invalid("port must be a number from 1 to 65535"))
    );
    assert_eq!(
        n.remove_static_peer("not an endpoint".into()),
        Err(invalid("expected host:port"))
    );
    n.remove_static_peer("10.1.1.1:9".into()).unwrap();
    n.remove_static_peer("[::1]:52012".into()).unwrap();
    n.remove_static_peer("Studio-Mac.local:52011".into())
        .unwrap();
    assert_eq!(
        n.static_peers(),
        Ok(vec!["studio-mac.local:52011".to_string()])
    );
    block(n.shutdown());
}

// Case: the peer is known only through Bonjour results passed to `peers_changed` (its static
// address was removed and the connection dropped); results with a wrong group tag come
// first.
// Expected: a wrong tag is not dialed; the result built from the other device's discovery
// info (host with a trailing dot) reconnects the two; `sync_now` does not disturb it.
#[test]
fn bonjour_results_through_the_boundary() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = start(ta.path(), "Studio");
    let b = start(tb.path(), "Laptop");
    block(async {
        let port = pair(&a, &b).await;
        b.remove_static_peer(format!("127.0.0.1:{port}")).unwrap();
        a.set_network_allowed(false).await;
        wait_for("apart", 5, || async {
            b.sync_status().await.unwrap().online_peers == 0
        })
        .await;
        a.set_network_allowed(true).await;
        let info = a.discovery_info().unwrap();
        let peer = |tag: Option<String>| FfiPeer {
            host: "localhost.".into(),
            port: info.port,
            short_code: info.txt.get("c").cloned(),
            group_tag: tag,
            shared_tag: None,
            instance_name: Some(info.instance_name.clone()),
            kind: info.txt.get("k").cloned(),
            model: info.txt.get("n").cloned(),
            invites: info.txt.get("i").map(String::as_str) == Some("1"),
            join_requests: info.txt.get("j").map(String::as_str) == Some("1"),
        };
        b.peers_changed(vec![peer(Some("ffffffffffffffff".into())), peer(None)]);
        tokio::time::sleep(std::time::Duration::from_millis(600)).await;
        assert_eq!(a.sync_status().await.unwrap().online_peers, 0);

        b.peers_changed(vec![peer(info.txt.get("g").cloned())]);
        wait_for("connected via Bonjour", 10, || async {
            a.sync_status().await.unwrap().online_peers == 1
                && b.sync_status().await.unwrap().online_peers == 1
        })
        .await;
        b.sync_now();
        a.sync_now();
        let id = note(&a, "over Bonjour").await;
        wait_for("synced", 10, || async {
            b.favorite(id.clone()).await.is_ok()
        })
        .await;
        assert_eq!(b.static_peers(), Ok(vec![]));
        a.shutdown().await;
        b.shutdown().await;
    });
}

// Case: a phone goes to the background and returns (through `set_foreground`).
// Expected: in the background nothing is advertised; right after `set_foreground(true)`
// returns there is discovery info again, and the phone reconnects and receives what was
// saved meanwhile.
#[test]
fn phone_foreground_and_background_through_the_boundary() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let a = start(ta.path(), "Studio");
    let mut cfg = config(tb.path(), "iPhone");
    cfg.profile = FfiProfile::Phone;
    cfg.device_kind = FfiDeviceKind::Iphone;
    let b = start_with(cfg, Arc::new(MemSecrets::default()));
    block(async {
        pair(&a, &b).await;
        assert_eq!(
            a.group_state().await.unwrap().members[1].kind,
            FfiDeviceKind::Iphone
        );
        b.set_foreground(false).await;
        assert_eq!(b.discovery_info(), None);
        wait_for("closed in the background", 5, || async {
            a.sync_status().await.unwrap().online_peers == 0
        })
        .await;
        // The phase turns to "waiting" once the background grace period (0.5 s in test
        // mode) is over.
        wait_for("waiting after the grace period", 5, || async {
            b.sync_status().await.unwrap().phase == FfiSyncPhase::WaitingForNetwork
        })
        .await;
        let id = note(&a, "while the phone sleeps").await;
        b.set_foreground(true).await;
        assert!(
            b.discovery_info().is_some(),
            "advertised right after returning"
        );
        wait_for("caught up", 10, || async {
            b.favorite(id.clone()).await.is_ok()
        })
        .await;
        a.shutdown().await;
        b.shutdown().await;
    });
}
