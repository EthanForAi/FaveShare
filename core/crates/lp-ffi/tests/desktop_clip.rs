//! "Copied on my computer → ready to paste on my phone" through the FFI as the phone apps
//! call it: `desktop_clip_for_clipboard` and `mark_desktop_clip_applied` on a real Mac and
//! iPhone node syncing over loopback.

mod common;

use common::*;
use lp_ffi::*;
use std::sync::Arc;

fn phone(dir: &std::path::Path, name: &str) -> TestNode {
    let mut c = config(dir, name);
    c.device_kind = FfiDeviceKind::Iphone;
    c.profile = FfiProfile::Phone;
    start_with(c, Arc::new(MemSecrets::default()))
}

async fn has_clip(n: &LocalPocketNode, id: &str) -> bool {
    n.history(String::new(), 0, 100)
        .await
        .unwrap()
        .iter()
        .any(|c| c.id == id)
}

// Case: a Mac ("Studio Mac") and an iPhone of the same person. The Mac copies a text; the
//       phone asks; marks it applied; asks again. The Mac then copies a 50 000-byte PNG file;
//       the phone downloads it by itself (automatic download, nobody asked yet); the phone
//       asks, waits for it to be Ready, asks again. The Mac asks too.
// Expected: 1st answer: the text clip, action Text, kind Text, from "Studio Mac", text exact.
//           After marking: None. File: wanted (or already here) before the phone asks; 1st
//           answer for the file's id is Downloading or Ready (the same transfer); later Ready
//           with a path ending "shot.png" holding the exact bytes; after marking: None.
//           The Mac always gets None (not a phone). Unknown id → NotFound on marking.
#[test]
fn a_mac_copy_reaches_the_phone_clipboard_decision() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone");
    block(async {
        pair(&mac, &iphone).await;
        assert_eq!(iphone.desktop_clip_for_clipboard().await, Ok(None));
        let copied = std::time::Instant::now();
        let id = mac
            .record_clip(FfiNewClip {
                content: FfiClipInput::Text {
                    text: "door code 4471".into(),
                },
                source_app: None,
            })
            .await
            .unwrap()
            .unwrap();
        wait_for("text on the phone", 10, || async {
            has_clip(&iphone, &id).await
        })
        .await;
        let d = iphone.desktop_clip_for_clipboard().await.unwrap().unwrap();
        // A copy on the Mac reaches the open phone's answer quickly (clips are offered the moment
        // History changes; measured ~20 ms on loopback). Generous bound for slow CI machines.
        let took = copied.elapsed();
        eprintln!("mac copy → phone pick: {took:?}");
        assert!(took < std::time::Duration::from_secs(2), "{took:?}");
        assert_eq!(d.action, FfiDesktopClipAction::Text);
        assert_eq!(d.clip.id, id);
        assert_eq!(d.clip.kind, FfiFavoriteKind::Text);
        assert_eq!(d.clip.text, "door code 4471");
        assert_eq!(d.clip.from_device_name.as_deref(), Some("Studio Mac"));
        iphone.mark_desktop_clip_applied(id.clone()).await.unwrap();
        assert_eq!(iphone.desktop_clip_for_clipboard().await, Ok(None));
        assert_eq!(mac.desktop_clip_for_clipboard().await, Ok(None));

        let bytes: Vec<u8> = (0..50_000u32).map(|i| (i % 249) as u8).collect();
        let path = tmp.path().join("shot.png");
        std::fs::write(&path, &bytes).unwrap();
        let fid = mac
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
        wait_for("file offer on the phone", 10, || async {
            has_clip(&iphone, &fid).await
        })
        .await;
        // Wanted without a tap and without asking for the computer's clip (automatic download).
        let row = iphone
            .history(String::new(), 0, 100)
            .await
            .unwrap()
            .into_iter()
            .find(|c| c.id == fid)
            .unwrap();
        let r = row.received_file.expect("a received file");
        assert!(r.requested || r.downloaded, "{r:?}");
        // One download: the pick is that same transfer (on its way, or already here).
        let d = iphone.desktop_clip_for_clipboard().await.unwrap().unwrap();
        assert_eq!(d.clip.id, fid);
        assert!(
            matches!(
                d.action,
                FfiDesktopClipAction::Downloading | FfiDesktopClipAction::Ready { .. }
            ),
            "{:?}",
            d.action
        );
        wait_for("downloaded", 15, || async {
            matches!(
                iphone.desktop_clip_for_clipboard().await,
                Ok(Some(FfiDesktopClip {
                    action: FfiDesktopClipAction::Ready { .. },
                    ..
                }))
            )
        })
        .await;
        let d = iphone.desktop_clip_for_clipboard().await.unwrap().unwrap();
        let FfiDesktopClipAction::Ready { path } = d.action else {
            panic!("expected Ready")
        };
        assert!(path.ends_with("shot.png"), "{path}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        iphone.mark_desktop_clip_applied(fid).await.unwrap();
        assert_eq!(iphone.desktop_clip_for_clipboard().await, Ok(None));
        assert_eq!(mac.desktop_clip_for_clipboard().await, Ok(None));
        assert!(matches!(
            iphone.mark_desktop_clip_applied("not hex".into()).await,
            Err(FfiError::NotFound { .. })
        ));
        mac.shutdown().await;
        iphone.shutdown().await;
    });
}

// Case: the phone's setting is turned off and on through update_settings.
// Expected: default on; off → a fresh Mac copy gives None; on again → that copy.
#[test]
fn the_phone_setting_switches_it() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone");
    block(async {
        pair(&mac, &iphone).await;
        let mut s = iphone.settings().await.unwrap();
        assert!(s.desktop_clip_to_clipboard);
        s.desktop_clip_to_clipboard = false;
        iphone.update_settings(s.clone()).await.unwrap();
        let id = mac
            .record_clip(FfiNewClip {
                content: FfiClipInput::Link {
                    text: "https://example.com/a".into(),
                },
                source_app: None,
            })
            .await
            .unwrap()
            .unwrap();
        wait_for("link on the phone", 10, || async {
            has_clip(&iphone, &id).await
        })
        .await;
        assert_eq!(iphone.desktop_clip_for_clipboard().await, Ok(None));
        s.desktop_clip_to_clipboard = true;
        iphone.update_settings(s).await.unwrap();
        let d = iphone.desktop_clip_for_clipboard().await.unwrap().unwrap();
        assert_eq!(d.clip.id, id);
        assert_eq!(d.clip.kind, FfiFavoriteKind::Link);
        assert_eq!(d.action, FfiDesktopClipAction::Text);
        mac.shutdown().await;
        iphone.shutdown().await;
    });
}
