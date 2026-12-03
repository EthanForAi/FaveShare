//! "Send to …" through the boundary the apps use: targets, sending from a running node,
//! the Share Extension's kit sender, the arrival event and the clipboard setting.

mod common;

use common::*;
use lp_ffi::*;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Prog(Mutex<Vec<(u64, u64)>>);
impl FfiSendProgress for Prog {
    fn progress(&self, done: u64, total: u64) {
        self.0.lock().unwrap().push((done, total));
    }
}

fn phone(dir: &std::path::Path, name: &str, kind: FfiDeviceKind) -> TestNode {
    let mut c = config(dir, name);
    c.device_kind = kind;
    c.profile = FfiProfile::Phone;
    start_with(c, Arc::new(MemSecrets::default()))
}

fn file(kind: FfiFavoriteKind, path: &std::path::Path, mime: &str) -> FfiSendItem {
    FfiSendItem {
        kind,
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
        mime: Some(mime.into()),
        text: None,
        path: Some(path.to_string_lossy().into_owned()),
        thumb: Some(vec![0xFF, 0xD8, 0xFF, 0xD9]),
    }
}

fn text(kind: FfiFavoriteKind, t: &str) -> FfiSendItem {
    FfiSendItem {
        kind,
        name: None,
        mime: None,
        text: Some(t.into()),
        path: None,
        thumb: None,
    }
}

fn arrived(t: &TestNode) -> Vec<(String, String, Vec<String>)> {
    t.events
        .all()
        .into_iter()
        .filter_map(|e| match e {
            FfiEvent::SentItemsArrived {
                from,
                from_name,
                clip_ids,
            } => Some((from, from_name, clip_ids)),
            _ => None,
        })
        .collect()
}

// Case: a Mac and an Android phone of the same person. The phone lists its targets and sends
// a picture and a link to the Mac; then it sends the same picture again.
// Expected: one target, the Mac (kind Mac, online). First send: Sent { stored: 2, failed: 0 };
// progress ends at (size, size). The Mac gets one SentItemsArrived event naming the phone
// ("Pixel") and the two clips; History shows them as from "Pixel", the picture downloaded
// (received_file with downloaded = true), with the preview that was sent; clip_content of
// the picture is a file with the same bytes under its own name; the link is text. The
// second send of the same picture is Sent { stored: 1 } with no bytes to send (0, 0).
#[test]
fn a_phone_sends_to_the_mac_through_the_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let pixel = phone(&tmp.path().join("pixel"), "Pixel", FfiDeviceKind::Android);
    block(async {
        pair(&mac, &pixel).await;
        let targets = pixel.send_targets().await.unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].name, "Studio Mac");
        assert_eq!(targets[0].kind, FfiDeviceKind::Mac);
        assert_eq!(targets[0].device_id, mac.device_id());
        assert!(targets[0].online);
        let data: Vec<u8> = (0..800_000u32).map(|i| (i % 251) as u8).collect();
        let pic = tmp.path().join("Screenshot_20261130.png");
        std::fs::write(&pic, &data).unwrap();
        let prog = Arc::new(Prog::default());
        let out = pixel
            .send_items(
                mac.device_id(),
                vec![
                    file(FfiFavoriteKind::Image, &pic, "image/png"),
                    text(FfiFavoriteKind::Link, "https://example.com"),
                ],
                Some(prog.clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            FfiSendOutcome::Sent {
                stored: 2,
                failed: 0
            }
        );
        assert_eq!(
            prog.0.lock().unwrap().last(),
            Some(&(data.len() as u64, data.len() as u64))
        );
        mac.events.wait(5, "arrival", |e| {
            matches!(e, FfiEvent::SentItemsArrived { .. })
        });
        let a = arrived(&mac);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].0, pixel.device_id());
        assert_eq!(a[0].1, "Pixel");
        assert_eq!(a[0].2.len(), 2);
        let h = mac.history(String::new(), 0, 50).await.unwrap();
        let img = h.iter().find(|c| c.id == a[0].2[0]).unwrap();
        assert_eq!(img.kind, FfiFavoriteKind::Image);
        assert_eq!(img.text, "Screenshot_20261130.png");
        assert_eq!(img.from_device_name.as_deref(), Some("Pixel"));
        assert!(img.sent);
        assert!(img.received_file.as_ref().unwrap().downloaded);
        assert_eq!(
            img.received_file.as_ref().unwrap().expires_ms,
            0,
            "sent: no expiry"
        );
        assert_eq!(
            mac.clip_thumbnail(img.id.clone()).await.unwrap(),
            Some(vec![0xFF, 0xD8, 0xFF, 0xD9])
        );
        match mac.clip_content(img.id.clone()).await.unwrap() {
            FfiClipContent::File { path } => {
                assert!(path.ends_with("Screenshot_20261130.png"), "{path}");
                assert_eq!(std::fs::read(path).unwrap(), data);
            }
            other => panic!("{other:?}"),
        }
        // Case: Save to Favorites from History, without a path from the app.
        // Expected: a favorite with the picture's name and bytes.
        let saved = mac
            .favorite_from_history(img.id.clone(), None)
            .await
            .unwrap();
        let fav = mac.favorite(saved.favorite_id.clone()).await.unwrap();
        assert_eq!(
            fav.summary.filename.as_deref(),
            Some("Screenshot_20261130.png")
        );
        let fp = mac
            .file_path(saved.favorite_id)
            .await
            .unwrap()
            .expect("file here");
        assert_eq!(std::fs::read(fp).unwrap(), data);
        let link = h.iter().find(|c| c.id == a[0].2[1]).unwrap();
        assert_eq!(link.kind, FfiFavoriteKind::Link);
        assert_eq!(link.text, "https://example.com");
        let prog = Arc::new(Prog::default());
        let out = pixel
            .send_items(
                mac.device_id(),
                vec![file(FfiFavoriteKind::Image, &pic, "image/png")],
                Some(prog.clone()),
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            FfiSendOutcome::Sent {
                stored: 1,
                failed: 0
            }
        );
        assert_eq!(prog.0.lock().unwrap().clone(), vec![(0, 0)]);
        pixel.shutdown().await;
        mac.shutdown().await;
    });
}

// Case: an iPhone of the same person makes a kit (the app hands it to its Share Extension);
// an FfiKitSender built from it sends a text to the Mac given the Mac's address.
// Expected: the kit sender reports the iPhone's id and name and one target (the Mac, kind
// Mac, offline as far as it knows); the send is Sent { stored: 1 }; the Mac's History has the
// text from "iPhone". A corrupt kit is refused with Corrupt.
#[test]
fn the_kit_sender_works_without_a_node() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone", FfiDeviceKind::Iphone);
    block(async {
        let port = pair(&mac, &iphone).await;
        let kit = iphone.send_kit().await.unwrap().expect("in a group");
        let sender = FfiKitSender::new(kit).unwrap();
        assert_eq!(sender.device_id(), iphone.device_id());
        assert_eq!(sender.device_name(), "iPhone");
        let t = sender.targets();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].device_id, mac.device_id());
        assert_eq!(t[0].kind, FfiDeviceKind::Mac);
        assert!(!t[0].online);
        let out = sender
            .send(
                mac.device_id(),
                vec![format!("127.0.0.1:{port}")],
                vec![text(FfiFavoriteKind::Text, "from the share sheet")],
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            FfiSendOutcome::Sent {
                stored: 1,
                failed: 0
            }
        );
        let h = mac.history(String::new(), 0, 50).await.unwrap();
        assert_eq!(h[0].text, "from the share sheet");
        assert_eq!(h[0].from_device_name.as_deref(), Some("iPhone"));
        assert!(matches!(
            FfiKitSender::new(vec![1, 2, 3]),
            Err(FfiError::Corrupt { .. })
        ));
        iphone.shutdown().await;
        mac.shutdown().await;
    });
}

// Case: History is off on the Mac; then on, but the Mac's clipboard setting is turned off.
// Expected: the first send is Refused { HistoryOff, 0 }; the setting reads back false (and is
// true by default); the second send is stored (the setting only tells the app whether to put
// it on the clipboard).
#[test]
fn history_off_refuses_and_the_clipboard_setting_is_kept() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone", FfiDeviceKind::Iphone);
    block(async {
        pair(&mac, &iphone).await;
        let mut s = mac.settings().await.unwrap();
        assert!(s.sent_to_clipboard);
        s.history_enabled = false;
        mac.update_settings(s.clone()).await.unwrap();
        let out = iphone
            .send_items(
                mac.device_id(),
                vec![text(FfiFavoriteKind::Text, "x")],
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            FfiSendOutcome::Refused {
                reason: FfiSendRefusal::HistoryOff,
                needed: 0
            }
        );
        s.history_enabled = true;
        s.sent_to_clipboard = false;
        mac.update_settings(s).await.unwrap();
        assert!(!mac.settings().await.unwrap().sent_to_clipboard);
        let out = iphone
            .send_items(
                mac.device_id(),
                vec![text(FfiFavoriteKind::Text, "y")],
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            FfiSendOutcome::Sent {
                stored: 1,
                failed: 0
            }
        );
        // Case: a target id that is not hex, and one that is not a device of mine.
        // Expected: NotFound for both.
        assert!(matches!(
            iphone
                .send_items("zz".into(), vec![text(FfiFavoriteKind::Text, "x")], None)
                .await,
            Err(FfiError::NotFound { .. })
        ));
        assert!(matches!(
            iphone
                .send_items(
                    "ab".repeat(16),
                    vec![text(FfiFavoriteKind::Text, "x")],
                    None
                )
                .await,
            Err(FfiError::NotFound { .. })
        ));
        iphone.shutdown().await;
        mac.shutdown().await;
    });
}

// Case: the Share Extension's kit sender sends, in one share, four text-type files picked in
// Files ("notes.txt" text/plain, "README.md" text/markdown, "data.json" application/json,
// "main.swift" text/x-swift; each holding UTF-8 text) and one selected text "Milk, eggs".
// (Bug 2026-12-03: a shared .txt arrived on the Mac as its text, so the Mac's clipboard held the
// raw text instead of the file.)
// Expected: Sent { stored: 5 }; one arrival with 5 clip ids in order; the four files are History
// clips of kind File titled with their names, never Text and never their contents; each one's
// clip_content is the file itself (same name, same bytes); the text is a Text clip "Milk, eggs".
#[test]
fn text_type_files_from_the_share_sheet_arrive_as_files() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone", FfiDeviceKind::Iphone);
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let files = [
        ("notes.txt", "text/plain", "Buy milk\nCall Grandma\n"),
        ("README.md", "text/markdown", "# Trip\n- tickets\n"),
        ("data.json", "application/json", "{\"a\": 1}\n"),
        ("main.swift", "text/x-swift", "print(\"hi\")\n"),
    ];
    let mut items = Vec::new();
    for (name, mime, body) in files {
        let p = src.join(name);
        std::fs::write(&p, body).unwrap();
        let mut it = file(FfiFavoriteKind::File, &p, mime);
        it.thumb = None;
        items.push(it);
    }
    items.push(text(FfiFavoriteKind::Text, "Milk, eggs"));
    block(async {
        let port = pair(&mac, &iphone).await;
        let sender = FfiKitSender::new(iphone.send_kit().await.unwrap().unwrap()).unwrap();
        let out = sender
            .send(
                mac.device_id(),
                vec![format!("127.0.0.1:{port}")],
                items,
                None,
            )
            .await
            .unwrap();
        assert_eq!(
            out,
            FfiSendOutcome::Sent {
                stored: 5,
                failed: 0
            }
        );
        mac.events.wait(5, "arrival", |e| {
            matches!(e, FfiEvent::SentItemsArrived { .. })
        });
        let a = arrived(&mac);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].2.len(), 5);
        let h = mac.history(String::new(), 0, 50).await.unwrap();
        let clip = |id: &String| h.iter().find(|c| &c.id == id).unwrap().clone();
        for (i, (name, _, body)) in files.iter().enumerate() {
            let c = clip(&a[0].2[i]);
            assert_eq!(c.kind, FfiFavoriteKind::File, "{name}");
            assert_eq!(c.text, *name);
            assert!(c.sent);
            assert!(c.received_file.as_ref().unwrap().downloaded);
            match mac.clip_content(c.id.clone()).await.unwrap() {
                FfiClipContent::File { path } => {
                    assert!(path.ends_with(name), "{path}");
                    assert_eq!(std::fs::read_to_string(path).unwrap(), *body);
                }
                other => panic!("{name}: {other:?}"),
            }
        }
        let t = clip(&a[0].2[4]);
        assert_eq!(t.kind, FfiFavoriteKind::Text);
        assert_eq!(t.text, "Milk, eggs");
        assert_eq!(
            mac.clip_content(t.id.clone()).await.unwrap(),
            FfiClipContent::Text {
                text: "Milk, eggs".into()
            }
        );
        iphone.shutdown().await;
        mac.shutdown().await;
    });
}
