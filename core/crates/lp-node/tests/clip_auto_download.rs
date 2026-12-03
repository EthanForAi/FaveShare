//! Images, videos and files copied on one of my devices download by themselves on my other
//! devices (`lp_store::clip_auto`): on a phone when the app opens and while it stays open, on a
//! computer whenever the offer comes; never on a teammate's device; following the phone's
//! "Download automatically" setting; resuming a half-downloaded file. Real TCP, Noise, SQLite.

mod common;

use common::*;
use lp_model::{AssetStore, CoreEvent};
use lp_node::JoinChoice;
use lp_store::{ClipContent, NewClip};
use std::path::Path;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// Records a file copied on `d` (as the clipboard watcher would) and returns its clip id.
fn copy_file(d: &Dev, path: &Path) -> lp_model::RecordId {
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
        .unwrap()
}

fn listed(d: &Dev, id: &lp_model::RecordId) -> bool {
    d.node.store().history().get(id).is_ok()
}

/// The clip's downloaded bytes here (None while it is not listed or not downloaded).
fn file_here(d: &Dev, id: &lp_model::RecordId) -> Option<Vec<u8>> {
    d.node
        .store()
        .clip_file(id)
        .ok()
        .flatten()
        .map(|p| std::fs::read(p).unwrap())
}

async fn phone(name: &str, dir: &Path) -> Dev {
    let d = Dev::start_with(name, dir, lp_node::Profile::Phone, tuning()).await;
    d.node.set_foreground(true);
    d
}

// Case: my Mac, my iPhone (phone profile, default settings) and my wife's Mac (a new person).
// The phone is in the background (offline) while the Mac copies a 300 000-byte PDF; then the
// phone opens; then, while it is open, the Mac copies a 200 000-byte video; then the phone
// copies a 100 000-byte picture.
// Expected: nothing reaches the phone while it is away; after it opens, the PDF is listed and
// its exact bytes are here without any tap (want set by the core, never by download_clip);
// the video, copied while the phone is open, also arrives whole by itself; the Mac gets the
// phone's picture by itself; the wife's Mac never lists any of them; no clipboard is touched
// (the core has none: only History rows and files change).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_download_by_themselves_on_open_and_while_open_never_for_a_teammate() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let iphone = phone("My iPhone", &root.path().join("phone")).await;
    let wife = Dev::start("Wife's Mac", &root.path().join("wife")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    iphone.join_mine(&mac, PW).await.unwrap();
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

    iphone.node.set_foreground(false);
    wait_until(10, "phone away", || iphone.online() == 0).await;
    let pdf_bytes = bytes(1, 300_000);
    let pdf = root.path().join("Boarding pass.pdf");
    std::fs::write(&pdf, &pdf_bytes).unwrap();
    let pdf_id = copy_file(&mac, &pdf);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!listed(&iphone, &pdf_id), "nothing while the app is closed");

    iphone.node.set_foreground(true);
    // The file lands a moment before its download time is stored: wait for both.
    wait_until(20, "PDF downloaded on open", || {
        file_here(&iphone, &pdf_id).is_some()
            && iphone
                .node
                .store()
                .history()
                .get(&pdf_id)
                .is_ok_and(|c| c.downloaded_at_ms.is_some())
    })
    .await;
    assert_eq!(file_here(&iphone, &pdf_id), Some(pdf_bytes));
    let row = iphone.node.store().history().get(&pdf_id).unwrap();
    assert!(row.want && row.downloaded_at_ms.is_some());

    let video_bytes = bytes(2, 200_000);
    let video = root.path().join("Lake.mov");
    std::fs::write(&video, &video_bytes).unwrap();
    let video_id = copy_file(&mac, &video);
    wait_until(20, "video downloaded while open", || {
        file_here(&iphone, &video_id).is_some()
    })
    .await;
    assert_eq!(file_here(&iphone, &video_id), Some(video_bytes));

    let pic_bytes = bytes(3, 100_000);
    let pic = root.path().join("IMG_0001.jpg");
    std::fs::write(&pic, &pic_bytes).unwrap();
    let pic_id = copy_file(&iphone, &pic);
    wait_until(20, "the Mac gets the phone's picture", || {
        file_here(&mac, &pic_id).is_some()
    })
    .await;
    assert_eq!(file_here(&mac, &pic_id), Some(pic_bytes));

    tokio::time::sleep(Duration::from_millis(800)).await;
    for id in [&pdf_id, &video_id, &pic_id] {
        assert!(!listed(&wife, id), "teammates never get my clips");
        assert_eq!(file_here(&wife, id), None);
    }
    for d in [&mac, &iphone, &wife] {
        d.node.shutdown().await;
    }
}

// Case: my Mac and my iPhone with "Download automatically" set to 1 MB; the Mac copies a
// 2 000 000-byte file; then the phone picks "Always" (update_settings + the policy wake the
// app's settings call does).
// Expected: the entry is listed but not wanted and not downloaded 1.5 s later; right after the
// change it downloads by itself with the exact bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_phone_setting_holds_back_big_files_until_it_is_raised() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let iphone = phone("My iPhone", &root.path().join("phone")).await;
    let mut s = iphone.node.store().settings().unwrap();
    s.phone_auto_download_mb = 1;
    iphone.node.store().update_settings(&s).unwrap();
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    iphone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;

    let data = bytes(4, 2_000_000);
    let f = root.path().join("Slides.key");
    std::fs::write(&f, &data).unwrap();
    let id = copy_file(&mac, &f);
    wait_until(10, "listed", || listed(&iphone, &id)).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let row = iphone.node.store().history().get(&id).unwrap();
    assert!(!row.want);
    assert_eq!(file_here(&iphone, &id), None);

    s.phone_auto_download_mb = -1;
    iphone.node.store().update_settings(&s).unwrap();
    iphone.node.notify_assets_changed();
    wait_until(20, "downloaded after raising", || {
        file_here(&iphone, &id).is_some()
    })
    .await;
    assert_eq!(file_here(&iphone, &id), Some(data));
    for d in [&mac, &iphone] {
        d.node.shutdown().await;
    }
}

// Case: my iPhone already holds the first 500 000 of 1 000 000 bytes of a video (a download cut
// off by a lost connection, kept across restarts); the phone is away; my Mac copies that video;
// the phone opens again.
// Expected: the video downloads by itself; the transfer starts at byte 500 000 (its first
// progress event says done = 500 000), and the file has exactly the Mac's bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_half_downloaded_file_resumes_when_the_phone_opens_again() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let iphone = phone("My iPhone", &root.path().join("phone")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    iphone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;
    iphone.node.set_foreground(false);
    wait_until(10, "phone away", || iphone.online() == 0).await;

    let data = bytes(5, 1_000_000);
    let hash = lp_model::AssetHash(lp_store_sha(&data));
    iphone
        .node
        .store()
        .write_chunk(&hash, 0, &data[..500_000])
        .unwrap();
    let f = root.path().join("Clip.mp4");
    std::fs::write(&f, &data).unwrap();
    let id = copy_file(&mac, &f);
    iphone.events.clear();
    iphone.node.set_foreground(true);
    wait_until(20, "resumed and finished", || {
        file_here(&iphone, &id).is_some()
    })
    .await;
    assert_eq!(file_here(&iphone, &id), Some(data));
    let first = iphone.events.events().into_iter().find_map(|e| match e {
        CoreEvent::TransferProgress {
            hash: h,
            done,
            incoming: true,
            ..
        } if h == hash => Some(done),
        _ => None,
    });
    assert_eq!(first, Some(500_000));
    for d in [&mac, &iphone] {
        d.node.shutdown().await;
    }
}

fn lp_store_sha(data: &[u8]) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(data).into()
}
