//! Clipboard batches through the boundary the Mac and Windows apps use
//! (docs/batch-clipboard.md): a phone sends a mixed batch, the computer asks for the files to
//! put on its clipboard, reports its write and the next clipboard change, and the batch is
//! swept after the grace period while History keeps every item.

mod common;

use common::*;
use lp_ffi::*;
use std::sync::Arc;

const GRACE_MS: i64 = 15 * 60_000;

fn phone(dir: &std::path::Path, name: &str) -> TestNode {
    let mut c = config(dir, name);
    c.device_kind = FfiDeviceKind::Iphone;
    c.profile = FfiProfile::Phone;
    start_with(c, Arc::new(MemSecrets::default()))
}

fn item(
    dir: &std::path::Path,
    kind: FfiFavoriteKind,
    name: &str,
    mime: &str,
    bytes: &[u8],
) -> FfiSendItem {
    let p = dir.join(format!("{}-{}", bytes.len(), name.replace('/', "_")));
    std::fs::write(&p, bytes).unwrap();
    FfiSendItem {
        kind,
        name: Some(name.into()),
        mime: Some(mime.into()),
        text: None,
        path: Some(p.to_string_lossy().into_owned()),
        thumb: None,
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn file_names(files: &[FfiClipboardFile]) -> Vec<String> {
    files
        .iter()
        .map(|f| {
            std::path::Path::new(&f.path)
                .file_name()
                .unwrap()
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

// Case: an iPhone sends 2 photos + 3 documents + 1 video + 1 text to a Windows PC; the PC asks
//       for the files of the arrived clips, writes them (count 41), sees its own write (41),
//       then the user copies something else (42).
// Expected: 6 files (the text left out) in the order sent, real names and the sent bytes, all
//           in one batch folder; the own write changes nothing; after the change the files stay
//           until the 15 minutes are over, then the folder is deleted (1); every History row is
//           still there, downloaded, and Copy (clip_content) still gives the file.
#[test]
fn a_mixed_batch_from_the_phone_goes_on_the_clipboard_and_is_swept_after_the_grace() {
    let tmp = tempfile::tempdir().unwrap();
    let mut pc_cfg = config(&tmp.path().join("pc"), "Office PC");
    pc_cfg.device_kind = FfiDeviceKind::Windows;
    let pc = start_with(pc_cfg, Arc::new(MemSecrets::default()));
    let iphone = phone(&tmp.path().join("iphone"), "Ann's iPhone");
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    block(async {
        pair(&pc, &iphone).await;
        let video: Vec<u8> = (0..3_000_000u32).map(|i| (i % 253) as u8).collect();
        let items = vec![
            item(
                &src,
                FfiFavoriteKind::Image,
                "IMG_0001.HEIC",
                "image/heic",
                b"heic one",
            ),
            item(
                &src,
                FfiFavoriteKind::Image,
                "IMG_0002.JPG",
                "image/jpeg",
                b"jpeg two",
            ),
            item(
                &src,
                FfiFavoriteKind::File,
                "Lease 2026.pdf",
                "application/pdf",
                b"%PDF lease",
            ),
            item(
                &src,
                FfiFavoriteKind::File,
                "预算 表.xlsx",
                "application/vnd.ms-excel",
                b"xlsx",
            ),
            item(
                &src,
                FfiFavoriteKind::File,
                "Notes.txt",
                "text/plain",
                b"notes text",
            ),
            item(
                &src,
                FfiFavoriteKind::Video,
                "Birthday.mov",
                "video/quicktime",
                &video,
            ),
            FfiSendItem {
                kind: FfiFavoriteKind::Text,
                name: None,
                mime: None,
                text: Some("Dinner at 7".into()),
                path: None,
                thumb: None,
            },
        ];
        let out = iphone
            .send_items(pc.device_id(), items, None)
            .await
            .unwrap();
        assert_eq!(
            out,
            FfiSendOutcome::Sent {
                stored: 7,
                failed: 0
            }
        );
        pc.events.wait(5, "arrival", |e| {
            matches!(e, FfiEvent::SentItemsArrived { .. })
        });
        let ids = pc
            .events
            .all()
            .into_iter()
            .find_map(|e| match e {
                FfiEvent::SentItemsArrived { clip_ids, .. } => Some(clip_ids),
                _ => None,
            })
            .unwrap();
        assert_eq!(ids.len(), 7);

        let files = pc.files_for_clipboard(ids.clone()).await.unwrap();
        assert_eq!(
            file_names(&files),
            [
                "IMG_0001.HEIC",
                "IMG_0002.JPG",
                "Lease 2026.pdf",
                "预算 表.xlsx",
                "Notes.txt",
                "Birthday.mov"
            ]
        );
        assert_eq!(
            files.iter().map(|f| f.clip_id.clone()).collect::<Vec<_>>(),
            ids[..6].to_vec()
        );
        assert!(files.iter().all(|f| f.named));
        let dir = std::path::Path::new(&files[0].path)
            .parent()
            .unwrap()
            .to_path_buf();
        assert!(dir
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("batch-"));
        assert!(files
            .iter()
            .all(|f| std::path::Path::new(&f.path).parent().unwrap() == dir));
        assert_eq!(std::fs::read(&files[5].path).unwrap(), video);
        assert_eq!(std::fs::read(&files[2].path).unwrap(), b"%PDF lease");

        pc.clipboard_written(41).await.unwrap();
        pc.clipboard_changed(41).await.unwrap();
        assert_eq!(
            pc.sweep_clipboard_batches(Some(now_ms() + 365 * 24 * 3_600_000))
                .await
                .unwrap(),
            0
        );
        assert!(files
            .iter()
            .all(|f| std::path::Path::new(&f.path).is_file()));

        let changed_at = now_ms();
        pc.clipboard_changed(42).await.unwrap();
        assert_eq!(
            pc.sweep_clipboard_batches(Some(changed_at + GRACE_MS - 60_000))
                .await
                .unwrap(),
            0
        );
        assert!(dir.is_dir());
        assert_eq!(
            pc.sweep_clipboard_batches(Some(changed_at + GRACE_MS + 60_000))
                .await
                .unwrap(),
            1
        );
        assert!(!dir.exists());

        let h = pc.history(String::new(), 0, 50).await.unwrap();
        for id in &ids[..6] {
            let c = h.iter().find(|c| &c.id == id).unwrap();
            assert!(c.sent);
            assert!(c.received_file.as_ref().unwrap().downloaded);
            match pc.clip_content(id.clone()).await.unwrap() {
                FfiClipContent::File { path } => assert!(std::path::Path::new(&path).is_file()),
                other => panic!("{other:?}"),
            }
        }
        // History's Copy of one sent file afterwards: a new one-file batch with its name.
        let again = pc.files_for_clipboard(vec![ids[3].clone()]).await.unwrap();
        assert_eq!(file_names(&again), ["预算 表.xlsx"]);
        assert_eq!(std::fs::read(&again[0].path).unwrap(), b"xlsx");
    });
}

// Case: ids that are not clips, a text clip only, and malformed ids.
// Expected: an unknown id or a text clip gives an empty list (nothing recorded, so a change
//           marks nothing); a malformed id is NotFound, like every other call taking an id.
#[test]
fn nothing_to_put_on_the_clipboard() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Mac");
    block(async {
        let unknown = "00".repeat(16);
        assert!(mac
            .files_for_clipboard(vec![unknown])
            .await
            .unwrap()
            .is_empty());
        let r = mac.files_for_clipboard(vec!["zz".into()]).await;
        assert_eq!(r, Err(not_found("id zz")));
        mac.clipboard_changed(1).await.unwrap();
        assert_eq!(mac.sweep_clipboard_batches(None).await.unwrap(), 0);
    });
}

// Case: an iPhone shares one photo, the Mac puts it on the clipboard (count 5); a few seconds
//       later the iPhone shares a second photo (another share, its own send).
// Expected: two arrivals of one clip each; `files_for_sent_clipboard` for the second returns
//           both photos, the first one first, in the first one's folder, with the sent bytes;
//           History's Copy (`files_for_clipboard`) of the first afterwards is a one-file batch
//           of its own.
#[test]
fn photos_shared_one_at_a_time_paste_together() {
    let tmp = tempfile::tempdir().unwrap();
    let mut mac_cfg = config(&tmp.path().join("mac"), "Studio Mac");
    mac_cfg.device_kind = FfiDeviceKind::Mac;
    let mac = start_with(mac_cfg, Arc::new(MemSecrets::default()));
    let iphone = phone(&tmp.path().join("iphone"), "Ann's iPhone");
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    block(async {
        pair(&mac, &iphone).await;
        // The clip ids of the n-th arrival (waits up to 5 s for it).
        let arrivals = |n: usize| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                let all: Vec<Vec<String>> = mac
                    .events
                    .all()
                    .into_iter()
                    .filter_map(|e| match e {
                        FfiEvent::SentItemsArrived { clip_ids, .. } => Some(clip_ids),
                        _ => None,
                    })
                    .collect();
                if all.len() >= n {
                    return all[n - 1].clone();
                }
                assert!(std::time::Instant::now() < deadline, "arrival {n}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let one = item(
            &src,
            FfiFavoriteKind::Image,
            "IMG_0001.HEIC",
            "image/heic",
            b"heic one",
        );
        iphone
            .send_items(mac.device_id(), vec![one], None)
            .await
            .unwrap();
        let first = arrivals(1);
        assert_eq!(first.len(), 1);
        let a = mac.files_for_sent_clipboard(first.clone()).await.unwrap();
        assert_eq!(file_names(&a), ["IMG_0001.HEIC"]);
        mac.clipboard_written(5).await.unwrap();

        let two = item(
            &src,
            FfiFavoriteKind::Image,
            "IMG_0002.JPG",
            "image/jpeg",
            b"jpeg two",
        );
        iphone
            .send_items(mac.device_id(), vec![two], None)
            .await
            .unwrap();
        let second = arrivals(2);
        assert_eq!(second.len(), 1);
        let b = mac.files_for_sent_clipboard(second.clone()).await.unwrap();
        assert_eq!(file_names(&b), ["IMG_0001.HEIC", "IMG_0002.JPG"]);
        assert_eq!(b[0].clip_id, first[0]);
        assert_eq!(b[1].clip_id, second[0]);
        let dir = |f: &FfiClipboardFile| {
            std::path::Path::new(&f.path)
                .parent()
                .unwrap()
                .to_path_buf()
        };
        assert_eq!(dir(&b[0]), dir(&a[0]));
        assert_eq!(dir(&b[1]), dir(&a[0]));
        assert_eq!(std::fs::read(&b[1].path).unwrap(), b"jpeg two");
        mac.clipboard_written(6).await.unwrap();

        let copy = mac.files_for_clipboard(first.clone()).await.unwrap();
        assert_eq!(file_names(&copy), ["IMG_0001.HEIC"]);
        assert_ne!(dir(&copy[0]), dir(&a[0]));
    });
}
