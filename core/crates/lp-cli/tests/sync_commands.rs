//! The sync subcommands of `lp`: `group create`, `group show-password`, `members`, `status`,
//! `passwd`, `remove`, `join` and `serve`, with real `lp serve` processes on loopback.

mod common;

use common::*;
use serde_json::{json, Value};

fn dirs(n: usize) -> (tempfile::TempDir, Vec<std::path::PathBuf>) {
    let tmp = tempfile::tempdir().unwrap();
    let v = (0..n).map(|i| tmp.path().join(format!("d{i}"))).collect();
    (tmp, v)
}

fn create_args(pw: &str) -> Vec<&str> {
    vec!["group", "create", "--password", pw, "--insecure-test-kdf"]
}

// Case: `group create` with a too-short password, then a valid one (JSON), then again; and in
// text mode on another directory.
// Expected: too short → exit 2 "error: invalid input: password must have at least 10
// characters" and no group; success → {group: true, device: <this device id>, code: 4
// digits}; a second create → exit 2 "error: invalid input: this device is already in a
// group"; text mode prints "group created; this device is <id>".
#[test]
fn group_create() {
    let (_tmp, d) = dirs(2);
    let device = ok(&d[0], &["init", "--name", "Mac"])["device_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        fails(&d[0], &create_args("short"), 2),
        "error: invalid input: password must have at least 10 characters"
    );
    assert_eq!(ok(&d[0], &["status"])["in_group"], false);

    let created = ok(&d[0], &create_args(PW));
    assert_eq!(created["group"], true);
    assert_eq!(created["device"], device.as_str());
    let code = created["code"].as_str().unwrap();
    assert!(
        code.len() == 4 && code.chars().all(|c| c.is_ascii_digit()),
        "{code}"
    );
    assert_eq!(created.as_object().unwrap().len(), 3);
    assert_eq!(
        fails(&d[0], &create_args(PW), 2),
        "error: invalid input: this device is already in a group"
    );

    let other = ok(&d[1], &["init", "--name", "Other"])["device_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(
        ok_text(&d[1], &create_args("一二三四五六七八九十")),
        format!("group created; this device is {other}")
    );
}

// Case: `group show-password` without a group, and after creating one (JSON and text).
// Expected: without a group {password: null} / "(not known on this device)"; with one, the
// password exactly as typed.
#[test]
fn group_show_password() {
    let (_tmp, d) = dirs(1);
    ok(&d[0], &["init", "--name", "Mac"]);
    assert_eq!(
        ok(&d[0], &["group", "show-password"]),
        json!({"password": null})
    );
    assert_eq!(
        ok_text(&d[0], &["group", "show-password"]),
        "(not known on this device)"
    );
    ok(&d[0], &create_args("pass word 🔑 with spaces"));
    assert_eq!(
        ok(&d[0], &["group", "show-password"]),
        json!({"password": "pass word 🔑 with spaces"})
    );
    assert_eq!(
        ok_text(&d[0], &["group", "show-password"]),
        "pass word 🔑 with spaces"
    );
}

// Case: `members` and `status` without a group and in a group of one (JSON and text), also
// with `--phone`.
// Expected: without a group: no members; status {in_group: false, removed: false, epoch:
// null, phase "NoGroup", pending_changes 0, total_peers 0, password_change_recommended
// false, members: []}. In a group: one member {device, name, kind "mac", this_device true,
// online false, removed false, status "SavedHere", pending_changes 0}; text
// "<first 8 hex> <name> (this device)"; status has in_group true and epoch 1. The one-shot
// commands run with the network off, so the phase they report for a group is
// "WaitingForNetwork" (characterization).
#[test]
fn members_and_status() {
    let (_tmp, d) = dirs(2);
    let device = ok(&d[0], &["init", "--name", "Studio Mac"])["device_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(ok(&d[0], &["members"]), json!([]));
    assert_eq!(ok_text(&d[0], &["members"]), "");
    assert_eq!(
        ok(&d[0], &["status"]),
        json!({
            "in_group": false, "removed": false, "epoch": null, "phase": "NoGroup",
            "pending_changes": 0, "total_peers": 0, "password_change_recommended": false,
            "members": [],
        })
    );

    ok(&d[0], &create_args(PW));
    let me = json!({
        "device": device, "name": "Studio Mac", "kind": "mac", "this_device": true,
        "online": false, "removed": false, "status": "SavedHere", "pending_changes": 0,
    });
    assert_eq!(ok(&d[0], &["members"]), json!([me]));
    assert_eq!(
        ok_text(&d[0], &["members"]),
        format!("{} Studio Mac (this device)", &device[..8])
    );
    let st = ok(&d[0], &["status"]);
    assert_eq!(
        st,
        json!({
            "in_group": true, "removed": false, "epoch": 1, "phase": "WaitingForNetwork",
            "pending_changes": 0, "total_peers": 0, "password_change_recommended": false,
            "members": [me],
        })
    );
    let text = ok_text(&d[0], &["status"]);
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), st);

    // A phone: the kind recorded in the group is "iphone".
    ok(&d[1], &["--phone", "init", "--name", "iPhone"]);
    ok(
        &d[1],
        &[
            "--phone",
            "group",
            "create",
            "--password",
            PW,
            "--insecure-test-kdf",
        ],
    );
    assert_eq!(ok(&d[1], &["--phone", "members"])[0]["kind"], "iphone");
}

// Case: `passwd` without a group, with a too-short password, and twice with valid ones (JSON
// and text).
// Expected: no group → exit 1 "error: no sync group on this device"; too short → exit 2;
// success → {epoch: 2} then "password changed" (epoch 3); `group show-password` and `status`
// follow.
#[test]
fn passwd() {
    let (_tmp, d) = dirs(1);
    ok(&d[0], &["init", "--name", "Mac"]);
    assert_eq!(
        fails(&d[0], &["passwd", "--password", "a brand new password"], 1),
        "error: no sync group on this device"
    );
    assert_eq!(
        fails(&d[0], &["passwd", "--password", "short"], 2),
        "error: invalid input: password must have at least 10 characters"
    );
    ok(&d[0], &create_args(PW));
    assert_eq!(
        fails(&d[0], &["passwd", "--password", "123456789"], 2),
        "error: invalid input: password must have at least 10 characters"
    );
    assert_eq!(ok(&d[0], &["status"])["epoch"], 1);
    assert_eq!(
        ok(&d[0], &["passwd", "--password", "a brand new password"]),
        json!({"epoch": 2})
    );
    assert_eq!(
        ok(&d[0], &["group", "show-password"])["password"],
        "a brand new password"
    );
    assert_eq!(
        ok_text(&d[0], &["passwd", "--password", "and a third password"]),
        "password changed"
    );
    assert_eq!(ok(&d[0], &["status"])["epoch"], 3);
}

// Case: `remove` in the wrong states: without a group (by name and by id), this device (by
// name, by id, by prefix), an unknown name, an unknown id.
// Expected: an unknown name → exit 3 "error: not found: device <name>"; a full id without a
// group → exit 1 "error: no sync group on this device"; this device → exit 2 "error: invalid
// input: cannot remove this device"; an unknown full id in a group → exit 3 "error: not
// found: member <id>". Nothing changes.
#[test]
fn remove_error_cases() {
    let (_tmp, d) = dirs(1);
    let device = ok(&d[0], &["init", "--name", "Mac"])["device_id"]
        .as_str()
        .unwrap()
        .to_string();
    let stranger = "cd".repeat(16);
    assert_eq!(
        fails(&d[0], &["remove", "Laptop"], 3),
        "error: not found: device Laptop"
    );
    assert_eq!(
        fails(&d[0], &["remove", &stranger], 1),
        "error: no sync group on this device"
    );
    ok(&d[0], &create_args(PW));
    for me in ["Mac", device.as_str(), &device[..8]] {
        assert_eq!(
            fails(&d[0], &["remove", me], 2),
            "error: invalid input: cannot remove this device",
            "{me}"
        );
    }
    assert_eq!(
        fails(&d[0], &["remove", "Laptop"], 3),
        "error: not found: device Laptop"
    );
    assert_eq!(
        fails(&d[0], &["remove", &stranger], 3),
        format!("error: not found: member {stranger}")
    );
    assert_eq!(ok(&d[0], &["members"]).as_array().unwrap().len(), 1);
    assert_eq!(ok(&d[0], &["status"])["password_change_recommended"], false);
}

// Case: `join` failing in every way that needs no running member: a malformed endpoint, a
// port where nothing listens, and a founder of its own group (one device) joining as a new
// person.
// Expected: malformed → exit 2 "error: invalid input: expected host:port"; nothing listening
// → exit 1 with an i/o error; the founder is not refused up front since 1.1 (joining a shared
// group as a new person keeps My devices; 1.0 said "already in a group"), so it too dials and
// fails with exit 1 and an i/o error, and stays in its group at epoch 1. (The refusal for a
// linked device joining as someone's device is in `join_through_a_serving_member`.)
#[test]
fn join_error_cases_without_a_member() {
    let (_tmp, d) = dirs(2);
    ok(&d[0], &["init", "--name", "Mac"]);
    assert_eq!(
        fails(&d[0], &["join", "no-port", "--password", PW], 2),
        "error: invalid input: expected host:port"
    );
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let err = fails(
        &d[0],
        &["join", &format!("127.0.0.1:{port}"), "--password", PW],
        1,
    );
    assert!(err.starts_with("error: i/o error: "), "{err}");
    assert_eq!(ok(&d[0], &["status"])["in_group"], false);

    founder(&d[1], "Founder");
    let err = fails(
        &d[1],
        &["join", &format!("127.0.0.1:{port}"), "--password", PW],
        1,
    );
    assert!(err.starts_with("error: i/o error: "), "{err}");
    let st = ok(&d[1], &["status"]);
    assert_eq!((&st["in_group"], &st["epoch"]), (&json!(true), &json!(1)));
}

// Case: `serve` in text mode with `--issue-device-code`, and in JSON mode on a chosen port;
// then standard input is closed.
// Expected: text: the first line is "listening on port <p> (device <id>, code <4 digits>)"
// and the second "add-my-device code: XXXX-XXXX (valid 10 minutes)"; JSON: one object
// {listening: <the chosen port>, device, code, device_code: null}; closing standard input
// ends the process with exit code 0.
#[test]
fn serve_first_lines_and_clean_stop() {
    let (_tmp, d) = dirs(2);
    founder(&d[0], "Studio Mac");
    let device = ok(&d[0], &["info"])["device_id"]
        .as_str()
        .unwrap()
        .to_string();
    let s = Serve::start(&d[0], false, &["--issue-device-code"]);
    let first = s.all()[0].clone();
    let rest = first
        .strip_prefix("listening on port ")
        .unwrap_or_else(|| panic!("unexpected first line: {first}"));
    let (port, tail) = rest.split_once(' ').unwrap();
    assert!(port.parse::<u16>().unwrap() > 0);
    let code = tail
        .strip_prefix(&format!("(device {device}, code "))
        .and_then(|t| t.strip_suffix(')'))
        .unwrap_or_else(|| panic!("unexpected first line: {first}"));
    assert!(code.len() == 4 && code.chars().all(|c| c.is_ascii_digit()));
    let second = s.wait_line(5, "the device code line", |l| {
        l.starts_with("add-my-device code: ")
    });
    let dc = second
        .strip_prefix("add-my-device code: ")
        .and_then(|t| t.strip_suffix(" (valid 10 minutes)"))
        .unwrap_or_else(|| panic!("unexpected line: {second}"));
    assert_eq!(dc.len(), 9);
    assert_eq!(dc.as_bytes()[4], b'-');
    assert_eq!(s.stop(), Some(0));

    // JSON mode, on a port that was free a moment ago, without a group.
    ok(&d[1], &["init", "--name", "Loner"]);
    let port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let s = Serve::start(&d[1], true, &["--port", &port.to_string()]);
    let hello = s.hello();
    assert_eq!(hello["listening"], port);
    assert!(is_hex(hello["device"].as_str().unwrap(), 32));
    assert_eq!(hello["code"].as_str().map(str::len), Some(4));
    assert_eq!(hello["device_code"], Value::Null);
    assert_eq!(hello.as_object().unwrap().len(), 4);
    assert_eq!(s.stop(), Some(0));
}

// Case: `serve` with `--issue-device-code` on a device without a group, and `serve` with a
// malformed `--peer`.
// Expected: since 1.1 every device has My devices, made on demand for "Add my device", so
// the first serves (exit 0 after standard input closes) and its hello carries a device code
// XXXX-XXXX, and `status` then says in_group true at epoch 1 (the My devices group of one
// made for the code); 1.0 refused it with "no sync group". The malformed peer → exit 2 "error: invalid input:
// expected host:port" without a "listening" line.
#[test]
fn serve_start_errors() {
    let (_tmp, d) = dirs(1);
    ok(&d[0], &["init", "--name", "Loner"]);
    let serve = |extra: &[&str]| {
        let mut args = vec!["serve", "--bind", "127.0.0.1", "--until-stdin-closes"];
        args.extend_from_slice(extra);
        lp_json(&d[0], &args)
    };
    let r = serve(&["--issue-device-code"]);
    assert_eq!(r.code, Some(0), "{r:?}");
    let hello: Value = r
        .stdout
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|v| v.get("listening").is_some())
        .unwrap_or_else(|| panic!("no hello in {}", r.stdout));
    let dc = hello["device_code"].as_str().unwrap();
    assert_eq!((dc.len(), dc.as_bytes()[4]), (9, b'-'), "{dc}");
    assert_eq!(r.stderr, "");
    let st = ok(&d[0], &["status"]);
    assert_eq!((&st["in_group"], &st["epoch"]), (&json!(true), &json!(1)));
    let r = serve(&["--peer", "not-an-endpoint"]);
    assert_eq!(r.code, Some(2), "{r:?}");
    assert_eq!(
        r.stderr.trim_end(),
        "error: invalid input: expected host:port"
    );
    assert!(!r.stdout.contains("listening"), "{}", r.stdout);
}

// Case: a member serves; another device joins with a wrong password, with a wrong device
// code, then as a new person with `--name` (text mode), and a third with the device code
// (JSON). The device that is now one of the member's devices then tries to join again as
// someone's device (with a code).
// Expected: wrong password → exit 1 "error: wrong group password"; wrong code → exit 1
// "error: wrong or expired device code"; the named join prints "joined; 2 members" (Ben is
// a new person in Studio Mac's shared group); the coded join prints {joined: true, admitter:
// "Studio Mac", members: [Wen's Laptop (this device), Studio Mac]} — 1.1 joins it to My
// devices only, the shared group (with Ben) reaches it afterwards over My devices, so Ben is
// not in the join result (1.0 had one group of 3); joining again as someone's device → exit
// 2 (already in a group). Ben's status: in a group, epoch null (Ben has no My devices
// group, only the shared group; 1.0 said 1), 1 peer. The serving process prints a
// join_attempt_failed event for the wrong password.
#[test]
fn join_through_a_serving_member() {
    let (_tmp, d) = dirs(3);
    founder(&d[0], "Studio Mac");
    ok(&d[1], &["init", "--name", "Ben's Mac"]);
    ok(&d[2], &["init", "--name", "Wen's Laptop"]);
    let s = Serve::start(&d[0], true, &["--issue-device-code"]);
    let addr = format!("127.0.0.1:{}", s.port());
    let code = s.hello()["device_code"].as_str().unwrap().to_string();

    assert_eq!(
        fails(&d[1], &["join", &addr, "--password", "not the password"], 1),
        "error: wrong group password"
    );
    let line = s.wait_line(10, "join_attempt_failed", |l| {
        l.contains("join_attempt_failed")
    });
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"event": "join_attempt_failed", "attempts": 1})
    );
    assert_eq!(
        fails(
            &d[1],
            &["join", &addr, "--password", PW, "--code", "2222-2222"],
            1
        ),
        "error: wrong or expired device code"
    );
    assert_eq!(ok(&d[1], &["status"])["in_group"], false);

    assert_eq!(
        ok_text(&d[1], &["join", &addr, "--password", PW, "--name", "Ben"]),
        "joined; 2 members"
    );
    let joined = ok(&d[2], &["join", &addr, "--password", PW, "--code", &code]);
    assert_eq!(joined["joined"], true);
    assert_eq!(joined["admitter"], "Studio Mac");
    let members = joined["members"].as_array().unwrap();
    assert_eq!(members.len(), 2);
    assert_eq!(members[0]["this_device"], true);
    assert_eq!(members[0]["name"], "Wen's Laptop");
    assert_eq!(members[1]["name"], "Studio Mac");
    assert_eq!(
        fails(
            &d[2],
            &["join", &addr, "--password", PW, "--code", "2222-2222"],
            2
        ),
        "error: invalid input: this device is already in a group"
    );
    let st = ok(&d[1], &["status"]);
    assert_eq!(
        (&st["in_group"], &st["epoch"], &st["total_peers"]),
        (&json!(true), &json!(null), &json!(1))
    );
    drop(s);
}

// Case: three other devices: "Laptop" joins with the device code (one of my devices, My
// devices has a typed password), two "Twin"s join with the password (new people in my
// shared group, random password). Removal by the shared name "Twin" is tried; the first
// Twin's removal by its full id is tried (a teammate: since 28 Nov 2026 teammates are removed
// only as a whole person), then Laptop is removed by an 8-character id prefix (JSON).
// Expected: 4 members before; the shared name is refused with exit 2 "error: invalid input:
// ambiguous device Twin"; the Twin by id is refused with exit 2 "error: invalid input: a
// teammate's device: remove the whole person" and nothing is recommended; Laptop →
// {removed: <full id>, password_change_recommended: true} (a My devices removal recommends a
// new password); `members` then flags only Laptop removed (text: "… (removed)") and `status`
// recommends a password change (for My devices) with 2 peers left (the Twins); after `passwd` the
// recommendation is gone.
#[test]
fn remove_by_prefix_name_and_ambiguity() {
    let (_tmp, d) = dirs(4);
    founder(&d[0], "Studio Mac");
    ok(&d[1], &["init", "--name", "Laptop"]);
    ok(&d[2], &["init", "--name", "Twin"]);
    ok(&d[3], &["init", "--name", "Twin"]);
    let id_of_dir = |i: usize| {
        ok(&d[i], &["info"])["device_id"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let (laptop, twin1) = (id_of_dir(1), id_of_dir(2));
    {
        let s = Serve::start(&d[0], true, &["--issue-device-code"]);
        let addr = format!("127.0.0.1:{}", s.port());
        let code = s.hello()["device_code"].as_str().unwrap().to_string();
        ok(&d[1], &["join", &addr, "--password", PW, "--code", &code]);
        for joiner in &d[2..=3] {
            ok(joiner, &["join", &addr, "--password", PW]);
        }
    }
    assert_eq!(ok(&d[0], &["members"]).as_array().unwrap().len(), 4);

    assert_eq!(
        fails(&d[0], &["remove", "Twin"], 2),
        "error: invalid input: ambiguous device Twin"
    );
    assert_eq!(
        fails(&d[0], &["remove", &twin1], 2),
        "error: invalid input: a teammate's device: remove the whole person"
    );
    assert_eq!(ok(&d[0], &["status"])["password_change_recommended"], false);
    assert_eq!(
        ok(&d[0], &["remove", &laptop[..8]]),
        json!({"removed": laptop, "password_change_recommended": true})
    );
    let members = ok(&d[0], &["members"]);
    let removed: Vec<&str> = members
        .as_array()
        .unwrap()
        .iter()
        .filter(|m| m["removed"] == true)
        .map(|m| m["device"].as_str().unwrap())
        .collect();
    assert_eq!(removed, vec![laptop.as_str()], "the Twin stays");
    let text = ok_text(&d[0], &["members"]);
    assert!(
        text.lines()
            .any(|l| l == format!("{} Laptop (removed)", &laptop[..8])),
        "{text}"
    );
    assert!(text.lines().next().unwrap().ends_with("(this device)"));
    let st = ok(&d[0], &["status"]);
    assert_eq!(st["password_change_recommended"], true);
    assert_eq!(st["total_peers"], 2, "the two Twins stay");
    // A second removal of the same device: it is no longer a member.
    assert_eq!(
        fails(&d[0], &["remove", &laptop], 3),
        format!("error: not found: member {laptop}")
    );
    ok(&d[0], &["passwd", "--password", "the next group password"]);
    assert_eq!(ok(&d[0], &["status"])["password_change_recommended"], false);
}

// Case: two serving members (one in text mode); a note is added on one by a separate `lp`
// process, the other is removed while both serve.
// Expected: the text-mode server prints "event: peer_status" when they connect and "event:
// item_arrived" when the note arrives, and never the noisy "librarychanged" or
// "delivery_changed" lines; the JSON server prints {"event":"peer_status",…,"online":true}
// and, once the other side acknowledged the note, {"event":"delivery_changed","peer":…};
// after `lp remove` (run next to the
// serving process) the removed device's server prints "event: removedfromgroup" and its
// `status` says removed.
#[test]
fn serve_prints_events_and_picks_up_other_processes() {
    let (_tmp, d) = dirs(2);
    founder(&d[0], "Studio Mac");
    ok(&d[1], &["init", "--name", "Laptop"]);
    let a = Serve::start(&d[0], true, &["--issue-device-code"]);
    let addr = format!("127.0.0.1:{}", a.port());
    let code = a.hello()["device_code"].as_str().unwrap().to_string();
    ok(&d[1], &["join", &addr, "--password", PW, "--code", &code]);
    let laptop = ok(&d[1], &["info"])["device_id"]
        .as_str()
        .unwrap()
        .to_string();
    let b = Serve::start(&d[1], false, &[]);

    b.wait_line(20, "peer_status on B", |l| l == "event: peer_status");
    let line = a.wait_line(20, "peer_status on A", |l| {
        l.contains("\"peer_status\"") && l.contains("\"online\":true")
    });
    let v: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        v,
        json!({"event": "peer_status", "peer": laptop, "online": true})
    );

    let id = id_of(&ok(&d[0], &["add-text", "typed while both serve"]));
    b.wait_line(20, "item_arrived on B", |l| l == "event: item_arrived");
    assert_eq!(ok(&d[1], &["show", &id])["body"], "typed while both serve");
    assert!(
        b.all()
            .iter()
            .all(|l| !l.contains("librarychanged") && !l.contains("delivery_changed")),
        "noisy events are not printed in text mode: {:?}",
        b.all()
    );
    // JSON mode prints every event, also the ones text mode leaves out.
    let line = a.wait_line(20, "delivery_changed on A", |l| {
        l.contains("\"delivery_changed\"")
    });
    assert_eq!(
        serde_json::from_str::<Value>(&line).unwrap(),
        json!({"event": "delivery_changed", "peer": laptop})
    );
    assert!(
        !a.all()
            .iter()
            .chain(b.all().iter())
            .any(|l| l.contains("typed while both serve")),
        "user content is never printed"
    );

    ok(&d[0], &["remove", "Laptop"]);
    b.wait_line(20, "removed event on B", |l| l == "event: removedfromgroup");
    wait_for(10, "B's status says removed", || {
        ok(&d[1], &["status"])["removed"] == true
    });
    assert_eq!(b.stop(), Some(0));
    assert_eq!(a.stop(), Some(0));
}

// Case: `serve --peer <address>`: B joined through A but A has no address for B; A is
// started with B's address on the command line while B's remembered address for A is stale
// (A now listens on another port).
// Expected: A dials B, the two connect, and a note saved on B reaches A.
#[test]
fn serve_with_an_explicit_peer() {
    let (_tmp, d) = dirs(2);
    founder(&d[0], "Studio Mac");
    ok(&d[1], &["init", "--name", "Laptop"]);
    {
        let a = Serve::start(&d[0], true, &["--issue-device-code"]);
        let code = a.hello()["device_code"].as_str().unwrap().to_string();
        ok(
            &d[1],
            &[
                "join",
                &format!("127.0.0.1:{}", a.port()),
                "--password",
                PW,
                "--code",
                &code,
            ],
        );
        assert_eq!(a.stop(), Some(0));
    }
    let b = Serve::start(&d[1], true, &[]);
    let a = Serve::start(&d[0], true, &["--peer", &format!("127.0.0.1:{}", b.port())]);
    a.wait_line(20, "connected", |l| {
        l.contains("\"peer_status\"") && l.contains("\"online\":true")
    });
    let id = id_of(&ok(&d[1], &["add-text", "from the laptop"]));
    wait_for(20, "note on A", || {
        lp_json(&d[0], &["show", &id]).code == Some(0)
    });
    assert_eq!(ok(&d[0], &["show", &id])["body"], "from the laptop");
    drop((a, b));
}

// Case: `serve --port P` where another process already listens on P.
// Expected: `serve` fails without a "listening" line, and the error names the busy port
// instead of blaming the network ("sync is not allowed on the current network" is what the
// apps show for a Wi-Fi rule, which has nothing to do with this).
// Actual today: after 10 s, exit 1 "error: sync is not allowed on the current network".
#[test]
#[ignore = "BUG: serve on a busy port reports 'sync is not allowed on the current network' (lp-cli/src/sync.rs:142)"]
fn serve_on_a_busy_port_names_the_port() {
    let (_tmp, d) = dirs(1);
    ok(&d[0], &["init", "--name", "Loner"]);
    let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = busy.local_addr().unwrap().port().to_string();
    let r = lp_text(
        &d[0],
        &[
            "serve",
            "--bind",
            "127.0.0.1",
            "--port",
            &port,
            "--until-stdin-closes",
        ],
    );
    assert_ne!(r.code, Some(0), "{r:?}");
    assert!(!r.stdout.contains("listening"), "{}", r.stdout);
    assert!(
        r.stderr.contains(&port) && !r.stderr.contains("not allowed on the current network"),
        "{}",
        r.stderr
    );
}
