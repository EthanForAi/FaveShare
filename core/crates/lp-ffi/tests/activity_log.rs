//! The activity log as the apps use it: `log_start` before the node, then real core calls.
//! Logging is process-wide, so these tests run one at a time (SERIAL) and each reads only the
//! lines written after it started.

mod common;

use common::*;
use lp_ffi::*;
use std::path::Path;
use std::sync::{Arc, Mutex};

static SERIAL: Mutex<()> = Mutex::new(());

/// Starts logging into `dir/logs` and returns that folder.
fn start_log(dir: &Path) -> std::path::PathBuf {
    let logs = dir.join("logs");
    log_start(FfiLogConfig {
        dir: logs.to_string_lossy().into_owned(),
        process: "app".into(),
        utc_offset_minutes: 480,
        header: vec!["App 9.9 (99) test".into()],
    })
    .unwrap();
    logs
}

fn read(logs: &Path) -> String {
    log_info()
        .unwrap()
        .files
        .iter()
        .filter(|f| Path::new(f).starts_with(logs))
        .map(|f| std::fs::read_to_string(f).unwrap())
        .collect()
}

fn lines_with(text: &str, needle: &str) -> Vec<String> {
    text.lines()
        .filter(|l| l.contains(needle))
        .map(str::to_string)
        .collect()
}

fn peer(instance: &str, kind: &str, code: &str, group: bool, invites: bool) -> FfiPeer {
    FfiPeer {
        host: "192.168.3.9".into(),
        port: 61070,
        short_code: Some(code.into()),
        group_tag: group.then(|| "c4191c8626288188".into()),
        shared_tag: None,
        instance_name: Some(instance.into()),
        kind: Some(kind.into()),
        model: Some("MacBook Pro".into()),
        invites,
        join_requests: group,
    }
}

#[test]
fn library_operations_are_logged_with_results_and_no_content() {
    // Case: logging starts, a node starts, then: a text favorite with distinctive title/body,
    // tags, a collection with a distinctive name, a move, a delete of a bad id, a clipboard clip
    // with distinctive text, and a device rename.
    // Expected: "node.start … → ok", one `op` line per call with ids/kinds/sizes and "→ ok",
    // the bad delete as WARN "→ failed: NotFound", the clip as "kind=text bytes=17", the new
    // device name shown, and none of the distinctive texts anywhere in the log.
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let logs = start_log(dir.path());
    let n = start(&dir.path().join("data"), "Log Mac");
    block(async {
        let id = n
            .create_text(
                FfiFavoriteKind::Text,
                Some("SECRET-TITLE-1".into()),
                "SECRET-BODY-12345".into(),
                None,
            )
            .await
            .unwrap();
        n.set_tags(id.clone(), vec!["SECRET-TAG".into(), "two".into()])
            .await
            .unwrap();
        let col = n
            .create_collection("SECRET-COLLECTION".into(), None)
            .await
            .unwrap();
        n.move_favorites(vec![id.clone()], Some(col.clone()))
            .await
            .unwrap();
        assert!(n.delete(vec!["not-an-id".into()]).await.is_err());
        n.record_clip(FfiNewClip {
            content: FfiClipInput::Text {
                text: "SECRET-CLIP-TEXT!".into(),
            },
            source_app: Some("com.apple.Safari".into()),
        })
        .await
        .unwrap();
        n.rename_this_device("Kitchen Mac".into()).await.unwrap();
        let text = read(&logs);
        assert!(text.contains("FaveShare started"), "{text}");
        assert!(text.contains("App 9.9 (99) test"));
        assert_eq!(
            lines_with(&text, "node.start kind=Mac profile=Desktop").len(),
            1,
            "{text}"
        );
        assert!(text.contains("name=\"Log Mac\""), "{text}");
        let create = lines_with(&text, "favorite.create");
        assert_eq!(create.len(), 1, "{text}");
        assert!(
            create[0]
                .contains("INFO  op       favorite.create kind=Text bytes=17 collection=none → ok"),
            "{}",
            create[0]
        );
        assert!(
            text.contains(&format!("favorite.tags id={} tags=2 → ok", &id[..8])),
            "{text}"
        );
        assert!(
            text.contains("collection.create parent=none → ok"),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "favorite.move count=1 ids={} to={} → ok",
                &id[..8],
                &col[..8]
            )),
            "{text}"
        );
        let del = lines_with(&text, "favorite.delete");
        assert_eq!(del.len(), 1);
        assert!(
            del[0].contains("WARN  op       favorite.delete count=1 ids=not-an-"),
            "{}",
            del[0]
        );
        assert!(del[0].contains("→ failed: NotFound"), "{}", del[0]);
        assert!(
            text.contains("clip.record kind=text bytes=17 app=com.apple.Safari → ok"),
            "{text}"
        );
        assert!(
            text.contains("device.rename name=\"Kitchen Mac\" → ok"),
            "{text}"
        );
        for secret in [
            "SECRET-TITLE",
            "SECRET-BODY",
            "SECRET-TAG",
            "SECRET-COLLECTION",
            "SECRET-CLIP",
        ] {
            assert!(!text.contains(secret), "{secret} leaked:\n{text}");
        }
    });
}

#[test]
fn bonjour_and_nearby_lists_are_logged_once_per_change() {
    // Case: the same Bonjour list arrives twice, then a different one, then none; the nearby
    // list is read twice while one device offering invites is around.
    // Expected: one "bonjour peers=1" line for the two identical lists, then a "peers=2" line
    // with kind, code, g/i/j flags and address per peer, then "peers=0"; one "nearby=1" line
    // naming the inviting device.
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let logs = start_log(dir.path());
    let n = start(&dir.path().join("data"), "Log Phone");
    let mac = peer("lp-a19e2966d8e6", "mac", "0647", true, true);
    let phone = peer("lp-4838d1b289eb", "iphone", "6075", false, true);
    n.peers_changed(vec![mac.clone()]);
    n.peers_changed(vec![mac.clone()]);
    let nearby = n.nearby_devices();
    let _ = n.nearby_devices();
    n.peers_changed(vec![phone.clone(), mac.clone()]);
    n.peers_changed(vec![]);
    let text = read(&logs);
    let b = lines_with(&text, " bonjour ");
    assert_eq!(b.len(), 3, "{text}");
    assert!(
        b[0].ends_with("peers=1: lp-a19e2966d8e6 mac code=0647 g i j @192.168.3.9:61070"),
        "{}",
        b[0]
    );
    assert!(
        b[1].ends_with("peers=2: lp-4838d1b289eb iphone code=6075 i @192.168.3.9:61070; lp-a19e2966d8e6 mac code=0647 g i j @192.168.3.9:61070"),
        "{}",
        b[1]
    );
    assert!(b[2].ends_with("peers=0"), "{}", b[2]);
    assert_eq!(nearby.len(), 1);
    let nb = lines_with(&text, " nearby ");
    assert_eq!(nb.len(), 1, "{text}");
    assert!(
        nb[0].contains("nearby=1: lp-a19e2966d8e6 Mac \"MacBook Pro\" code=0647"),
        "{}",
        nb[0]
    );
}

#[test]
fn settings_changes_are_logged_as_a_diff() {
    // Case: History is turned off, then an app is excluded, then settings are saved unchanged.
    // Expected: "settings.update history_enabled: true → false", then a line with the
    // excluded_apps list folded onto one line, and no line for the unchanged save.
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let logs = start_log(dir.path());
    let n = start(&dir.path().join("data"), "Log Mac");
    block(async {
        let mut st = n.settings().await.unwrap();
        assert!(st.history_enabled);
        st.history_enabled = false;
        n.update_settings(st.clone()).await.unwrap();
        st.excluded_apps = vec!["com.agilebits.onepassword".into()];
        n.update_settings(st.clone()).await.unwrap();
        n.update_settings(st.clone()).await.unwrap();
    });
    let text = read(&logs);
    let lines = lines_with(&text, "settings.update");
    assert_eq!(lines.len(), 2, "{text}");
    assert!(
        lines[0].ends_with("settings.update history_enabled: true → false"),
        "{}",
        lines[0]
    );
    assert!(
        lines[1].contains("excluded_apps: [] → [\"com.agilebits.onepassword\"]"),
        "{}",
        lines[1]
    );
}

#[test]
fn pairing_sync_and_sending_are_logged_without_passwords_or_content() {
    // Case: two nodes in one process pair (group password PW, device code), sync, then B (which
    // dialed A, so it knows A's address) sends a text item with distinctive content to A, and
    // to an unknown device.
    // Expected: group.create / group.new_device_code / group.join lines "→ ok", "sync session
    // started" and PeerStatus online=true events, a "send.items … items=1 (text 16 B) → Sent"
    // line, the unknown target as WARN "→ failed", and neither the password, the device code
    // nor the sent text in the log.
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let logs = start_log(dir.path());
    let a = start(&dir.path().join("a"), "Mac A");
    let b = start(&dir.path().join("b"), "Phone B");
    let code = Arc::new(Mutex::new(String::new()));
    block(async {
        pair(&a, &b).await;
        let targets = b.send_targets().await.unwrap();
        let to = targets
            .iter()
            .find(|t| t.device_id == a.device_id())
            .expect("A is a target");
        let item = FfiSendItem {
            kind: FfiFavoriteKind::Text,
            name: None,
            mime: None,
            text: Some("SECRET-SENT-TEXT".into()),
            path: None,
            thumb: None,
        };
        let out = b
            .send_items(to.device_id.clone(), vec![item.clone()], None)
            .await
            .unwrap();
        assert!(
            matches!(out, FfiSendOutcome::Sent { stored: 1, .. }),
            "{out:?}"
        );
        assert!(b
            .send_items("00".repeat(16), vec![item], None)
            .await
            .is_err());
        *code.lock().unwrap() = a.new_device_code().unwrap();
    });
    let text = read(&logs);
    assert!(
        text.contains("group.create person_name=false → ok"),
        "{text}"
    );
    assert!(text.contains("group.new_device_code → ok"), "{text}");
    assert!(text.contains("group.join at=127.0.0.1:"), "{text}");
    assert!(
        lines_with(&text, "group.join at=")
            .iter()
            .any(|l| l.contains("as=MyDevice → ok")),
        "{text}"
    );
    assert!(text.contains("sync session started"), "{text}");
    assert!(text.contains("online=true"), "{text}");
    let sent = lines_with(&text, "send.items");
    assert_eq!(sent.len(), 2, "{text}");
    assert!(
        sent[0].contains("items=1 (text 16 B) → Sent { stored: 1, failed: 0 }"),
        "{}",
        sent[0]
    );
    assert!(
        sent[1].contains("WARN") && sent[1].contains("→ failed"),
        "{}",
        sent[1]
    );
    assert!(!text.contains("SECRET-SENT-TEXT"), "sent text leaked");
    assert!(!text.contains(PW), "password leaked");
    let c = code.lock().unwrap().clone();
    assert!(!c.is_empty() && !text.contains(&c), "device code leaked");
}

#[test]
fn export_after_real_use_is_one_time_ordered_file() {
    // Case: a node runs and writes lines; the share extension's file has a line in between.
    // Then export with a header, then clear.
    // Expected: the exported file starts with the header, holds app and share lines in time
    // order with their process names; after clear, log_info lists one fresh file.
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let logs = start_log(dir.path());
    log_event(
        FfiLogLevel::Info,
        "ui".into(),
        "Tapped Add my device".into(),
    );
    let first = read(&logs);
    let stamp = first.lines().last().unwrap()[..30].to_string();
    // The extension wrote one line at the same instant (same offset), in its own file.
    let day = &stamp[..10];
    std::fs::write(
        logs.join(format!("share-{day}.log")),
        format!("{stamp} INFO  send     Share sheet opened\n"),
    )
    .unwrap();
    // Later than the extension's line (lines in the same millisecond keep file order).
    std::thread::sleep(std::time::Duration::from_millis(5));
    log_event(
        FfiLogLevel::Warn,
        "ui".into(),
        "Showed error: Couldn't reach".into(),
    );
    let out = tempfile::tempdir().unwrap();
    let path = log_export(
        out.path().to_string_lossy().into_owned(),
        "FaveShare-log-Mac-2026-12-02-1600.txt".into(),
        vec!["Device: Mac".into(), "App 9.9 (99)".into()],
    )
    .unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(
        text.starts_with("FaveShare activity log\nDevice: Mac\nApp 9.9 (99)\nLines: "),
        "{text}"
    );
    let tapped = text
        .find("app    ")
        .and_then(|_| text.find("Tapped Add my device"))
        .unwrap();
    let sheet = text.find("share  ").unwrap();
    let err = text.find("Showed error").unwrap();
    assert!(tapped < err && sheet < err, "{text}");
    assert!(text.contains("Exported the activity log"));
    log_clear();
    let info = log_info().unwrap();
    assert_eq!(info.files.len(), 1, "{:?}", info.files);
    assert!(read(&logs).contains("Cleared the activity log"));
}

#[test]
fn device_in_another_group_is_reported_and_both_logs_say_why() {
    // Case: the field case of 2026-12-03 through the FFI. "Phone" and "Mac" each found their own
    // group; the phone enters the Mac's address by hand (Bonjour blocked).
    // Expected:
    // - the phone gets exactly one FfiEvent::PeerInOtherGroup with "127.0.0.1:<port>", logged
    //   as a WARN "PeerInOtherGroup at=127.0.0.1:<port>" event line;
    // - the phone's log says "outgoing sync connection refused" and "the device at this address
    //   is in another group";
    // - the Mac's log says "incoming sync refused" with the phone's address: the phone ended the
    //   handshake, "likely in another group" (before this, the answering side logged nothing);
    // - both logs carry a "my_devices=<8 hex> (1 device)" summary, with two different
    //   fingerprints, and an "address=" part.
    let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
    let dir = tempfile::tempdir().unwrap();
    let logs = start_log(dir.path());
    let mac = start(&dir.path().join("mac"), "Mac");
    let phone = start(&dir.path().join("phone"), "Phone");
    let port = block(async {
        mac.create_group(PW.into(), None).await.unwrap();
        phone.create_group(PW.into(), None).await.unwrap();
        mac.set_network_allowed(true).await;
        phone.set_network_allowed(true).await;
        let port = mac.discovery_info().expect("advertised").port;
        phone.add_static_peer("127.0.0.1".into(), port).unwrap();
        port
    });
    let address = format!("127.0.0.1:{port}");
    phone.events.wait(10, "PeerInOtherGroup", |e| {
        matches!(e, FfiEvent::PeerInOtherGroup { .. })
    });
    std::thread::sleep(std::time::Duration::from_millis(1500));
    assert_eq!(
        phone
            .events
            .count(|e| matches!(e, FfiEvent::PeerInOtherGroup { address: a } if *a == address)),
        1
    );
    assert_eq!(
        mac.events
            .count(|e| matches!(e, FfiEvent::PeerInOtherGroup { .. })),
        0
    );
    let text = read(&logs);
    let ev = lines_with(&text, "PeerInOtherGroup at=");
    assert_eq!(ev.len(), 1, "{text}");
    assert!(
        ev[0].contains("WARN") && ev[0].contains(&address),
        "{}",
        ev[0]
    );
    assert!(text.contains("outgoing sync connection refused"), "{text}");
    assert!(
        text.contains("the device at this address is in another group"),
        "{text}"
    );
    let refused = lines_with(&text, "incoming sync refused");
    assert!(!refused.is_empty(), "{text}");
    assert!(
        refused[0].contains("from=127.0.0.1") && refused[0].contains("likely in another group"),
        "{}",
        refused[0]
    );
    let fps: std::collections::BTreeSet<String> = lines_with(&text, "my_devices=")
        .iter()
        .filter_map(|l| {
            let s = &l[l.find("my_devices=")? + "my_devices=".len()..];
            s.ends_with("shared=none")
                .then(|| s[..8].to_string())
                .filter(|_| s.contains(" (1 device)"))
        })
        .collect();
    assert_eq!(fps.len(), 2, "two groups, two fingerprints: {text}");
    assert!(fps.iter().all(|f| f.chars().all(|c| c.is_ascii_hexdigit())));
    assert!(text.contains("address="), "{text}");
}
