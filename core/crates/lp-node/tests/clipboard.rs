//! Clipboard sharing between one person's own devices: text automatically, files on tap,
//! received files expire, teammates never get anything. Real TCP, Noise and SQLite.

mod common;

use common::*;
use lp_node::JoinChoice;
use lp_store::{ClipContent, NewClip};

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn clips_from_others(d: &Dev) -> Vec<lp_store::HistoryClip> {
    d.node
        .store()
        .history()
        .list("", 0, 100)
        .unwrap()
        .into_iter()
        .filter(|c| c.from_device.is_some())
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clipboard_reaches_my_devices_only_files_on_tap_and_received_copies_expire() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    let wife = Dev::start("Wife's Mac", &root.path().join("wife")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wife.node
        .join_as(
            &mac.addr().await,
            PW,
            JoinChoice::NewPerson {
                name: Some("Lin".into()),
            },
        )
        .await
        .unwrap();
    wait_until(10, "connected", || mac.online() == 2).await;

    // Text copied on the Mac shows up in the phone's History by itself.
    mac.node
        .store()
        .record_clip(NewClip::text("pickup code 4471"))
        .unwrap();
    wait_until(10, "text on my phone", || {
        clips_from_others(&phone)
            .iter()
            .any(|c| c.text == "pickup code 4471")
    })
    .await;

    // A file copied on the Mac: the phone gets only its name and size until I tap it.
    let file = root.path().join("Contract.pdf");
    let bytes_in = bytes(9, 250_000);
    std::fs::write(&file, &bytes_in).unwrap();
    mac.node
        .store()
        .record_clip(NewClip {
            content: ClipContent::File {
                path: file.clone(),
                bookmark: None,
                name_only: false,
                byte_size: None,
            },
            source_app: None,
            copied_at_ms: None,
        })
        .unwrap();
    let mut remote = None;
    wait_until(10, "file entry on my phone", || {
        remote = clips_from_others(&phone)
            .into_iter()
            .find(|c| c.text == "Contract.pdf");
        remote.is_some()
    })
    .await;
    let remote = remote.unwrap();
    assert_eq!(remote.byte_size, Some(250_000));
    assert!(remote.downloaded_at_ms.is_none());
    assert!(
        phone.node.store().clip_file(&remote.id).unwrap().is_none(),
        "nothing downloaded before the tap"
    );

    // The Mac's app makes a preview a moment later: it follows the offer, before any download.
    let preview = bytes(3, 9_000);
    assert!(
        mac.node
            .store()
            .set_clip_thumbnail(&remote.id, &bytes(1, 30_000))
            .is_err(),
        "previews are small"
    );
    mac.node
        .store()
        .set_clip_thumbnail(&remote.id, &preview)
        .unwrap();
    wait_until(10, "preview on my phone", || {
        phone
            .node
            .store()
            .clip_thumbnail(&remote.id)
            .unwrap()
            .as_ref()
            == Some(&preview)
    })
    .await;
    assert!(phone.node.store().clip_file(&remote.id).unwrap().is_none());

    phone.node.download_clip(&remote.id).unwrap();
    let mut path = None;
    wait_until(15, "file downloaded after the tap", || {
        path = phone.node.store().clip_file(&remote.id).unwrap();
        path.is_some()
    })
    .await;
    assert_eq!(std::fs::read(path.as_ref().unwrap()).unwrap(), bytes_in);

    // My wife's device never sees any of it.
    tokio::time::sleep(std::time::Duration::from_millis(800)).await;
    assert!(clips_from_others(&wife).is_empty());

    // 30 minutes after the download the phone's copy is gone; the Mac's file is untouched.
    let later = lp_model::wall_ms() + 31 * 60 * 1000;
    assert!(phone.node.store().expire_clips(later).unwrap() >= 1);
    assert!(!path.unwrap().exists(), "received copy deleted");
    assert!(clips_from_others(&phone).iter().all(|c| c.id != remote.id));
    assert_eq!(
        std::fs::read(&file).unwrap(),
        bytes_in,
        "original untouched"
    );
    assert!(
        mac.node
            .store()
            .history()
            .list("Contract", 0, 10)
            .unwrap()
            .len()
            == 1,
        "the Mac keeps its own clip"
    );

    for d in [&mac, &phone, &wife] {
        d.node.shutdown().await;
    }
}
