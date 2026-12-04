//! "Copied on my phone → ready to paste on my computer" through the FFI as the Mac and Windows
//! apps call it: `take_phone_clip_for_clipboard` on a real Mac and iPhone node syncing over
//! loopback.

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

async fn copy(n: &LocalPocketNode, input: FfiClipInput) -> String {
    n.record_clip(FfiNewClip {
        content: input,
        source_app: None,
    })
    .await
    .unwrap()
    .unwrap()
}

// Case: an iPhone ("Wen's iPhone") and a Mac of the same person. The phone copies a text, a
//       link and code in turn; after each arrives the Mac takes, then takes again. The phone
//       also asks. Then the phone copies a text and, before the Mac asks, the Mac copies
//       something itself.
// Expected: each take returns that clip with the exact text, kind and from "Wen's iPhone";
//           the second take is None; the phone's take is always None (not a computer). A Mac
//           copy made after a phone copy that has not been taken yet makes the take None.
#[test]
fn a_phone_copy_reaches_the_mac_clipboard_decision() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "Wen's iPhone");
    block(async {
        pair(&mac, &iphone).await;
        assert_eq!(mac.take_phone_clip_for_clipboard(0).await, Ok(None));
        for (input, kind, text) in [
            (
                FfiClipInput::Text {
                    text: "door code 4471".into(),
                },
                FfiFavoriteKind::Text,
                "door code 4471",
            ),
            (
                FfiClipInput::Link {
                    text: "https://example.com/menu".into(),
                },
                FfiFavoriteKind::Link,
                "https://example.com/menu",
            ),
            (
                FfiClipInput::Code {
                    text: "git pull --rebase".into(),
                },
                FfiFavoriteKind::Code,
                "git pull --rebase",
            ),
        ] {
            let copied = std::time::Instant::now();
            let id = copy(&iphone, input).await;
            wait_for("clip on the Mac", 10, || async { has_clip(&mac, &id).await }).await;
            let c = mac.take_phone_clip_for_clipboard(0).await.unwrap().unwrap();
            eprintln!("phone copy → mac take: {:?}", copied.elapsed());
            assert_eq!(c.id, id);
            assert_eq!(c.kind, kind);
            assert_eq!(c.text, text);
            assert_eq!(c.from_device_name.as_deref(), Some("Wen's iPhone"));
            assert_eq!(mac.take_phone_clip_for_clipboard(0).await, Ok(None));
            assert_eq!(iphone.take_phone_clip_for_clipboard(0).await, Ok(None));
        }

        // A phone copy, then (before the Mac asks) a newer copy on the Mac: never overwritten.
        let id = copy(
            &iphone,
            FfiClipInput::Text {
                text: "older phone text".into(),
            },
        )
        .await;
        wait_for("clip on the Mac", 10, || async { has_clip(&mac, &id).await }).await;
        // Strictly later than the phone copy on the shared wall clock.
        std::thread::sleep(std::time::Duration::from_millis(5));
        copy(
            &mac,
            FfiClipInput::Text {
                text: "typed on the mac".into(),
            },
        )
        .await;
        assert_eq!(mac.take_phone_clip_for_clipboard(0).await, Ok(None));
        mac.shutdown().await;
        iphone.shutdown().await;
    });
}

// Case: the Mac's setting off, then on; and a clipboard change the Mac app noticed after the
//       phone copy (`local_change_ms`).
// Expected: off → None; a local change noticed after the copy → None; on with no such change
//           → the clip.
#[test]
fn the_mac_setting_and_unrecorded_local_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone");
    block(async {
        pair(&mac, &iphone).await;
        let mut s = mac.settings().await.unwrap();
        assert!(s.desktop_clip_to_clipboard);
        s.desktop_clip_to_clipboard = false;
        mac.update_settings(s.clone()).await.unwrap();
        let id = copy(
            &iphone,
            FfiClipInput::Text {
                text: "pick up milk".into(),
            },
        )
        .await;
        wait_for("clip on the Mac", 10, || async { has_clip(&mac, &id).await }).await;
        assert_eq!(mac.take_phone_clip_for_clipboard(0).await, Ok(None));
        s.desktop_clip_to_clipboard = true;
        mac.update_settings(s).await.unwrap();
        let later = lp_model::wall_ms() + 60_000;
        assert_eq!(mac.take_phone_clip_for_clipboard(later).await, Ok(None));
        let c = mac.take_phone_clip_for_clipboard(0).await.unwrap().unwrap();
        assert_eq!(c.id, id);
        assert_eq!(c.text, "pick up milk");
        mac.shutdown().await;
        iphone.shutdown().await;
    });
}
