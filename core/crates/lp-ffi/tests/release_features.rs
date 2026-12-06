//! The 1.0 / 1.1 additions through the FFI as Swift calls them: clipboard between my devices,
//! invites by code, leaving, removing a person, model names, nearby invites and their events.

mod common;

use common::*;
use lp_ffi::*;
use std::time::Duration;

fn peer_of(n: &LocalPocketNode) -> FfiPeer {
    let info = n.discovery_info().expect("advertised");
    FfiPeer {
        host: "127.0.0.1".into(),
        port: info.port,
        short_code: info.txt.get("c").cloned(),
        group_tag: info.txt.get("g").cloned(),
        shared_tag: info.txt.get("s").cloned(),
        instance_name: Some(info.instance_name.clone()),
        kind: info.txt.get("k").cloned(),
        model: info.txt.get("n").cloned(),
        invites: info.txt.get("i").map(String::as_str) == Some("1"),
        join_requests: info.txt.get("j").map(String::as_str) == Some("1"),
    }
}

async fn clip_of(n: &LocalPocketNode, text: &str) -> Option<FfiHistoryClip> {
    n.history(String::new(), 0, 100)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.text == text)
}

// Case: two of my devices (A "Studio", B "Laptop"); A records a text and a 20 000-byte file;
// A adds a 9 000-byte preview (and tries 30 000 bytes); B downloads the file by itself
// (automatic download, no tap); B taps Download anyway; unknown ids are used.
// Expected: on B the text is listed from "Studio" with no received_file; the file is listed
// from "Studio" with its size and the same id, already requested (or downloaded) when it shows
// up; the 30 000-byte preview is Invalid and the 9 000-byte one reaches B; without any tap
// received_file becomes {requested: true, downloaded: true} with expires_ms 30 min after the
// download, and clip_content is a File with the exact bytes; a tap afterwards is Ok and changes
// nothing; unknown ids are NotFound for download_clip and clip_thumbnail.
#[test]
fn clipboard_between_my_devices_through_the_ffi() {
    let ta = tempfile::tempdir().unwrap();
    let tb = tempfile::tempdir().unwrap();
    let a = start(ta.path(), "Studio");
    let b = start(tb.path(), "Laptop");
    block(async {
        pair(&a, &b).await;
        a.record_clip(FfiNewClip {
            content: FfiClipInput::Text {
                text: "pickup 4471".into(),
            },
            source_app: None,
        })
        .await
        .unwrap()
        .unwrap();
        wait_for("text on B", 10, || async {
            clip_of(&b, "pickup 4471").await.is_some()
        })
        .await;
        let t = clip_of(&b, "pickup 4471").await.unwrap();
        assert_eq!(t.from_device_name.as_deref(), Some("Studio"));
        assert_eq!(t.received_file, None);
        assert_eq!(t.kind, FfiFavoriteKind::Text);

        // The download starts once the offer arrives, so after this moment.
        let before = lp_model::wall_ms() as i64;
        let path = ta.path().join("Report.pdf");
        let content: Vec<u8> = (0..20_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&path, &content).unwrap();
        let id = a
            .record_clip(FfiNewClip {
                content: FfiClipInput::File {
                    path: path.to_string_lossy().into(),
                    bookmark: None,
                    name_only: false,
                    byte_size: None,
                },
                source_app: None,
            })
            .await
            .unwrap()
            .unwrap();
        wait_for("file offer on B", 10, || async {
            clip_of(&b, "Report.pdf").await.is_some()
        })
        .await;
        let f = clip_of(&b, "Report.pdf").await.unwrap();
        assert_eq!(f.id, id, "same id on every device");
        assert_eq!(f.from_device_name.as_deref(), Some("Studio"));
        assert_eq!(f.byte_size, Some(20_000));
        let r = f.received_file.unwrap();
        assert!(r.requested, "wanted as soon as it is listed: {r:?}");
        if !r.downloaded {
            assert_eq!(
                r,
                FfiReceivedFile {
                    requested: true,
                    downloaded: false,
                    expires_ms: f.copied_ms + 30 * 60_000,
                }
            );
        }

        assert!(matches!(
            a.set_clip_thumbnail(id.clone(), vec![1; 30_000]).await,
            Err(FfiError::Invalid { .. })
        ));
        a.set_clip_thumbnail(id.clone(), vec![7; 9_000])
            .await
            .unwrap();
        assert_eq!(a.clip_thumbnail(id.clone()).await, Ok(Some(vec![7; 9_000])));
        wait_for("preview on B", 10, || async {
            b.clip_thumbnail(id.clone()).await.unwrap() == Some(vec![7; 9_000])
        })
        .await;

        wait_for("downloaded without a tap", 15, || async {
            clip_of(&b, "Report.pdf")
                .await
                .and_then(|c| c.received_file)
                .is_some_and(|r| r.downloaded)
        })
        .await;
        let after_download = clip_of(&b, "Report.pdf").await.unwrap().received_file;
        // A tap on a file that is already here changes nothing.
        b.download_clip(id.clone()).await.unwrap();
        assert_eq!(
            clip_of(&b, "Report.pdf").await.unwrap().received_file,
            after_download
        );
        let r = clip_of(&b, "Report.pdf")
            .await
            .unwrap()
            .received_file
            .unwrap();
        assert!(r.requested);
        assert!(r.expires_ms >= before + 30 * 60_000, "{r:?}");
        assert!(
            r.expires_ms <= lp_model::wall_ms() as i64 + 30 * 60_000,
            "{r:?}"
        );
        match b.clip_content(id.clone()).await.unwrap() {
            FfiClipContent::File { path } => assert_eq!(std::fs::read(path).unwrap(), content),
            other => panic!("expected a file, got {other:?}"),
        }
        let unknown = "ab".repeat(16);
        assert!(matches!(
            b.download_clip(unknown.clone()).await,
            Err(FfiError::NotFound { .. })
        ));
        assert!(matches!(
            b.download_clip("not hex".into()).await,
            Err(FfiError::NotFound { .. })
        ));
        assert!(matches!(
            b.clip_thumbnail("not hex".into()).await,
            Err(FfiError::NotFound { .. })
        ));
        a.shutdown().await;
        b.shutdown().await;
    });
}

// Case: A founds a Team ("Wen"); without a group a node asks for an "Invite family" invite; A issues an "Add
// my device" invite; B tries a wrong code then the right one; A issues an "Invite family"
// invite and C joins with it as "Lin"; A tries to remove its own person, an unknown person and
// a malformed id, then C's person; B leaves twice.
// Expected: no group → NoGroup for "Invite family" (1.1: "Add my device" would make My devices
// on demand, 1.0 refused it too); the invite is `XXXX-XXXX`, my_device true, expires 600 000 ms
// after issuing, port = A's listening port; the wrong code is WrongDeviceCode; B joins as A's
// person (admitter "Studio"); C is its own person named "Lin"; removing A's own person is
// Invalid, an unknown or malformed id NotFound, C's person removes 1 device; C setting a
// blank person name gets Invalid("name not accepted") and stays "Lin"; B's first leave is
// Ok (in no group, not removed), the second NoGroup.
#[test]
fn code_invites_leaving_and_removing_a_person_through_the_ffi() {
    let root = tempfile::tempdir().unwrap();
    let a = start(&root.path().join("a"), "Studio");
    let b = start(&root.path().join("b"), "Laptop");
    let c = start(&root.path().join("c"), "Lin's iPad");
    block(async {
        assert_eq!(a.new_invite(false), Err(FfiError::NoGroup));
        a.create_group(PW.into(), Some("Wen".into())).await.unwrap();
        let port = a.discovery_info().unwrap().port;
        let before = lp_model::wall_ms() as i64;
        let inv = a.new_invite(true).unwrap();
        let after = lp_model::wall_ms() as i64;
        assert_eq!(inv.code.len(), 9);
        assert_eq!(inv.code.as_bytes()[4], b'-');
        assert!(inv.my_device);
        assert!(
            (before + 600_000..=after + 600_000).contains(&inv.expires_ms),
            "{inv:?}"
        );
        assert_eq!(inv.port, Some(port));
        assert_eq!(
            b.join_with_invite("127.0.0.1".into(), port, "ZZZZ-ZZZZ".into(), None)
                .await,
            Err(FfiError::WrongDeviceCode)
        );
        let j = b
            .join_with_invite("127.0.0.1".into(), port, inv.code.clone(), None)
            .await
            .unwrap();
        assert_eq!(j.admitter_name, "Studio");
        let ga = a.group_state().await.unwrap();
        let gb = b.group_state().await.unwrap();
        assert_eq!(gb.my_person_id, ga.my_person_id);
        assert!(!gb.password_known, "an invite never reveals the password");

        let fam = a.new_invite(false).unwrap();
        assert!(!fam.my_device);
        c.join_with_invite("127.0.0.1".into(), port, fam.code, Some("Lin".into()))
            .await
            .unwrap();
        let gc = c.group_state().await.unwrap();
        assert_eq!(gc.my_person_id, c.device_id());
        assert_eq!(gc.my_person_name.as_deref(), Some("Lin"));
        assert!(gc.is_team);
        // A name with nothing visible is refused (not stored as "Device").
        assert_eq!(
            c.set_person_name(" \t ".into()).await,
            Err(invalid("name not accepted"))
        );
        assert_eq!(
            c.group_state().await.unwrap().my_person_name.as_deref(),
            Some("Lin")
        );

        assert!(matches!(
            a.remove_person(ga.my_person_id.clone()).await,
            Err(FfiError::Invalid { .. })
        ));
        assert!(matches!(
            a.remove_person("cd".repeat(16)).await,
            Err(FfiError::NotFound { .. })
        ));
        assert!(matches!(
            a.remove_person("xyz".into()).await,
            Err(FfiError::NotFound { .. })
        ));
        wait_for("A knows C", 5, || async {
            a.group_state().await.unwrap().members.len() == 3
        })
        .await;
        assert_eq!(a.remove_person(gc.my_person_id.clone()).await, Ok(1));

        assert_eq!(b.leave_group().await, Ok(()));
        let gb = b.group_state().await.unwrap();
        assert!(!gb.in_group && !gb.removed);
        assert_eq!(b.leave_group().await, Err(FfiError::NoGroup));
        for n in [&a, &b, &c] {
            n.shutdown().await;
        }
    });
}

// Case: a Mac node sets its model to "Mac mini", then to a personal-looking "Wen's Mac", then
// clears it.
// Expected: TXT `n` is "Mac mini", then "Mac", then "Mac".
#[test]
fn model_name_through_the_ffi() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(n.set_network_allowed(true)); // returns once the listener is bound
    for (model, want) in [
        (Some("Mac mini"), "Mac mini"),
        (Some("Wen's Mac"), "Mac"),
        (None, "Mac"),
    ] {
        n.set_model_name(model.map(str::to_string));
        let info = n.discovery_info().unwrap();
        assert_eq!(
            info.txt.get("n").map(String::as_str),
            Some(want),
            "{model:?}"
        );
    }
    block(n.shutdown());
}

// Case: A ("Studio") and B ("Anna's iPhone") in no group; A gets B's Bonjour result; A
// invites B; B answers a wrong id, then accepts as "Anna"; then C invites B (now in A's
// group) as its own device ("Add my device") and withdraws it before B answers.
// Expected: A gets NearbyChanged and lists B as {id: B's instance, model "Mac", kind Mac,
// short_code B's, in_other_group false}; B gets InviteReceived with {from "Studio", kind Mac,
// no person, no people, A's number, mine false} and pending_invite returns the same; the wrong id is
// NotFound; the accept returns the join result (admitter "Studio", 2 members); A gets
// InviteAnswered {Joined, "Anna's iPhone"}; B gets InviteClosed for that id; both are in A's
// shared group (1.1; 1.0: both groups auto-password) with a random password nobody knows, nothing
// to reveal, auto_password false (it describes My devices); C's invitation shows mine = true; once
// withdrawn it closes on B (InviteClosed) and C gets no answer event.
#[test]
fn nearby_invites_and_their_events_through_the_ffi() {
    let root = tempfile::tempdir().unwrap();
    let a = start(&root.path().join("a"), "Studio");
    let b = start(&root.path().join("b"), "Anna's iPhone");
    let c = start(&root.path().join("c"), "Other");
    block(async {
        let pb = peer_of(&b);
        a.peers_changed(vec![pb.clone()]);
        a.events
            .wait(5, "NearbyChanged", |e| *e == FfiEvent::NearbyChanged);
        let inst = pb.instance_name.clone().unwrap();
        assert_eq!(
            a.nearby_devices(),
            vec![FfiNearbyDevice {
                id: inst.clone(),
                model: "Mac".into(),
                kind: FfiDeviceKind::Mac,
                short_code: Some(b.short_code()),
                in_other_group: false,
                can_ask_to_join: false,
            }]
        );
        let out = a.invite(inst.clone(), false).await.unwrap();
        assert!(out.number < 100);
        b.events.wait(10, "InviteReceived", |e| {
            matches!(e, FfiEvent::InviteReceived { .. })
        });
        let shown = b.pending_invite().unwrap();
        assert_eq!(
            shown,
            FfiIncomingInvite {
                id: shown.id,
                from_name: "Studio".into(),
                from_kind: FfiDeviceKind::Mac,
                person_name: None,
                people: vec![],
                number: out.number,
                mine: false,
            }
        );
        assert!(b.events.any(|e| *e
            == FfiEvent::InviteReceived {
                invite: shown.clone()
            }));
        assert!(matches!(
            b.answer_invite(shown.id + 50, true, None).await,
            Err(FfiError::NotFound { .. })
        ));
        let j = b
            .answer_invite(shown.id, true, Some("Anna".into()))
            .await
            .unwrap()
            .expect("joined");
        assert_eq!(j.admitter_name, "Studio");
        assert_eq!(j.members.len(), 2);
        a.events.wait(10, "answered", |e| {
            *e == FfiEvent::InviteAnswered {
                id: out.id,
                outcome: FfiInviteOutcome::Joined,
                name: "Anna's iPhone".into(),
            }
        });
        b.events.wait(5, "closed", |e| {
            *e == FfiEvent::InviteClosed { id: shown.id }
        });
        for n in [&a, &b] {
            let g = n.group_state().await.unwrap();
            // 1.1: both are in A's shared group (random password, nobody knows it); auto_password
            // describes My devices, which neither has (1.0: both groups were auto-password).
            assert!(g.in_group && g.in_shared && !g.password_known);
            assert!(!g.auto_password);
            assert_eq!(n.reveal_password().await, Ok(None));
        }

        c.peers_changed(vec![peer_of(&b)]);
        let ci = c.invite(inst.clone(), true).await.unwrap();
        wait_for("C's invitation shown", 10, || async {
            b.pending_invite().is_some_and(|p| p.from_name == "Other")
        })
        .await;
        let second = b.pending_invite().unwrap();
        assert!(second.mine, "C's \"Add my device\" invitation says so");
        c.cancel_invite(ci.id);
        b.events.wait(5, "withdrawn", |e| {
            *e == FfiEvent::InviteClosed { id: second.id }
        });
        assert_eq!(b.pending_invite(), None);
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            c.events
                .count(|e| matches!(e, FfiEvent::InviteAnswered { .. })),
            0,
            "a withdrawn invitation has no answer event"
        );
        for n in [&a, &b, &c] {
            n.shutdown().await;
        }
    });
}

// Case: A ("Studio", My devices of one, person "Wen") and B ("Anna's iPhone", no group) see
// each other; B asks A to join as "Anna"; A declines; B's next request (muted) is declined
// without a prompt; C asks A, withdraws it, then asks again and A accepts; A then tries to
// remove C's device alone, and finally C's person.
// Expected: B lists A with can_ask_to_join; A gets JoinRequestReceived {from "Anna", kind
// Mac (the FFI test nodes are Macs), B's number} and pending_join_request is the same; declining gives B
// JoinRequestAnswered {Declined}, twice, and A had one prompt; C's withdrawn request closes on
// A (JoinRequestClosed) and answering it is NotFound; the accepted one returns Ok, C gets
// JoinRequestAnswered {Joined}, A gets JoinRequestClosed, both are in A's shared group and C is
// a new person; remove_member(C) is Invalid; remove_person(C's person) returns 1.
#[test]
fn ask_to_join_and_its_events_through_the_ffi() {
    let root = tempfile::tempdir().unwrap();
    let a = start(&root.path().join("a"), "Studio");
    let b = start(&root.path().join("b"), "Anna's iPhone");
    let c = start(&root.path().join("c"), "Other");
    block(async {
        a.create_group("correct horse battery".into(), Some("Wen".into()))
            .await
            .unwrap();
        let pa = peer_of(&a);
        assert!(pa.join_requests, "A advertises j=1");
        b.peers_changed(vec![pa.clone()]);
        c.peers_changed(vec![pa.clone()]);
        let inst = pa.instance_name.clone().unwrap();
        let near = b.nearby_devices();
        assert_eq!(near.len(), 1);
        assert!(near[0].can_ask_to_join && near[0].in_other_group);

        let out = b
            .ask_to_join(inst.clone(), Some("Anna".into()))
            .await
            .unwrap();
        a.events.wait(10, "JoinRequestReceived", |e| {
            matches!(e, FfiEvent::JoinRequestReceived { .. })
        });
        let shown = a.pending_join_request().unwrap();
        assert_eq!(
            shown,
            FfiIncomingJoinRequest {
                id: shown.id,
                from_name: "Anna".into(),
                from_kind: FfiDeviceKind::Mac,
                number: out.number,
            }
        );
        assert!(a.events.any(|e| *e
            == FfiEvent::JoinRequestReceived {
                request: shown.clone()
            }));
        a.answer_join_request(shown.id, false).await.unwrap();
        let declined = |id: u64| {
            move |e: &FfiEvent| {
                *e == FfiEvent::JoinRequestAnswered {
                    id,
                    outcome: FfiInviteOutcome::Declined,
                }
            }
        };
        b.events.wait(10, "declined", declined(out.id));
        let again = b.ask_to_join(inst.clone(), None).await.unwrap();
        b.events.wait(10, "declined again", declined(again.id));
        assert_eq!(
            a.events
                .count(|e| matches!(e, FfiEvent::JoinRequestReceived { .. })),
            1
        );

        let first = c.ask_to_join(inst.clone(), None).await.unwrap();
        a.events.wait(10, "C's request", |e| {
            matches!(e, FfiEvent::JoinRequestReceived { .. }) && a.pending_join_request().is_some()
        });
        let p = a.pending_join_request().unwrap();
        c.cancel_join_request(first.id);
        a.events.wait(10, "withdrawn", |e| {
            *e == FfiEvent::JoinRequestClosed { id: p.id }
        });
        assert_eq!(
            a.answer_join_request(p.id, true).await,
            Err(not_found("join request"))
        );
        let second = c.ask_to_join(inst.clone(), None).await.unwrap();
        // The withdrawn request had the same number and its event is still recorded: wait for
        // the new request itself (another id), not just a matching event.
        let withdrawn = p.id;
        a.events.wait(10, "C asks again", |e| {
            matches!(e, FfiEvent::JoinRequestReceived { request }
                if request.number == second.number && request.id != withdrawn)
                && a.pending_join_request().is_some_and(|q| q.id != withdrawn)
        });
        let p = a.pending_join_request().unwrap();
        a.answer_join_request(p.id, true).await.unwrap();
        c.events.wait(10, "joined", |e| {
            *e == FfiEvent::JoinRequestAnswered {
                id: second.id,
                outcome: FfiInviteOutcome::Joined,
            }
        });
        a.events.wait(10, "closed after accept", |e| {
            *e == FfiEvent::JoinRequestClosed { id: p.id }
        });
        let (ga, gc) = (
            a.group_state().await.unwrap(),
            c.group_state().await.unwrap(),
        );
        assert!(ga.in_shared && gc.in_shared && gc.is_team);
        assert_ne!(ga.my_person_id, gc.my_person_id);
        assert!(matches!(
            a.remove_member(gc.this_device_id.clone()).await,
            Err(FfiError::Invalid { .. })
        ));
        assert_eq!(a.remove_person(gc.my_person_id.clone()).await.unwrap(), 1);
        for n in [&a, &b, &c] {
            n.shutdown().await;
        }
    });
}
