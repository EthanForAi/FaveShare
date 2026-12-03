//! History → Favorites through the boundary the apps use: `save_clips_to_collection`
//! ("Save to collection…", one clip or a selection), `unfavorite_clip` (the star turned off
//! in History), the live star in `history()`, and how those changes reach my other devices
//! and teammates.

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

async fn copy_text(n: &LocalPocketNode, t: &str) -> String {
    n.record_clip(FfiNewClip {
        content: FfiClipInput::Text { text: t.into() },
        source_app: None,
    })
    .await
    .unwrap()
    .unwrap()
}

async fn clip(n: &LocalPocketNode, id: &str) -> FfiHistoryClip {
    n.history(String::new(), 0, 200)
        .await
        .unwrap()
        .into_iter()
        .find(|c| c.id == id)
        .expect("clip in History")
}

fn to_save(ids: &[&String]) -> Vec<FfiClipToSave> {
    ids.iter()
        .map(|id| FfiClipToSave {
            clip_id: (*id).clone(),
            resolved_path: None,
        })
        .collect()
}

fn saved(o: &FfiClipSave) -> String {
    match &o.outcome {
        FfiClipSaveOutcome::Saved { result } => result.favorite_id.clone(),
        other => panic!("expected Saved, got {other:?}"),
    }
}

async fn in_trash(n: &LocalPocketNode, fav: &str) -> bool {
    n.trash().await.unwrap().iter().any(|t| t.id == fav)
}

// Case: one person's Mac and iPhone. On the Mac a text and a link are copied, selected and
//       saved to "Recipes"; the star is turned off on the text; Undo (restore); then the
//       iPhone deletes the link's favorite in Favorites.
// Expected: before saving, History shows no star (favorited_as None, favorite_team false).
//           Saved ×2 in order; History shows each clip's favorite; the iPhone gets both, in
//           Recipes. Unfavorite returns the text's favorite id, History shows no star at
//           once, and the iPhone has it in Recently Deleted. Restore → star back on the Mac,
//           live again on the iPhone. The iPhone's delete reaches the Mac and the link's star
//           goes off there (History follows Favorites).
#[test]
fn save_and_unstar_reach_my_other_device() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone");
    block(async {
        pair(&mac, &iphone).await;
        let recipes = mac
            .create_collection("Recipes".into(), None)
            .await
            .unwrap();
        let t = copy_text(&mac, "Soup: leeks, potatoes").await;
        let l = mac
            .record_clip(FfiNewClip {
                content: FfiClipInput::Link {
                    text: "https://example.com/bread".into(),
                },
                source_app: None,
            })
            .await
            .unwrap()
            .unwrap();
        let before = clip(&mac, &t).await;
        assert_eq!((before.favorited_as, before.favorite_team), (None, false));

        let out = mac
            .save_clips_to_collection(to_save(&[&t, &l]), Some(recipes.clone()))
            .await
            .unwrap();
        assert_eq!(
            out.iter().map(|o| o.clip_id.clone()).collect::<Vec<_>>(),
            vec![t.clone(), l.clone()]
        );
        let (ft, fl) = (saved(&out[0]), saved(&out[1]));
        assert_eq!(clip(&mac, &t).await.favorited_as, Some(ft.clone()));
        assert_eq!(clip(&mac, &l).await.favorited_as, Some(fl.clone()));
        assert!(!clip(&mac, &t).await.favorite_team);
        wait_for("both on the iPhone", 10, || async {
            iphone.favorite(ft.clone()).await.is_ok() && iphone.favorite(fl.clone()).await.is_ok()
        })
        .await;
        for f in [&ft, &fl] {
            assert_eq!(
                iphone.favorite(f.clone()).await.unwrap().summary.collection_id,
                Some(recipes.clone())
            );
        }
        assert_eq!(
            iphone.favorite(fl.clone()).await.unwrap().body.as_deref(),
            Some("https://example.com/bread")
        );

        assert_eq!(mac.unfavorite_clip(t.clone()).await, Ok(Some(ft.clone())));
        assert_eq!(clip(&mac, &t).await.favorited_as, None);
        assert!(in_trash(&mac, &ft).await);
        wait_for("deleted on the iPhone", 10, || async {
            in_trash(&iphone, &ft).await
        })
        .await;

        mac.restore(vec![ft.clone()]).await.unwrap();
        assert_eq!(clip(&mac, &t).await.favorited_as, Some(ft.clone()));
        wait_for("restored on the iPhone", 10, || async {
            !in_trash(&iphone, &ft).await
        })
        .await;

        iphone.delete(vec![fl.clone()]).await.unwrap();
        wait_for("the Mac's star goes off", 10, || async {
            clip(&mac, &l).await.favorited_as.is_none()
        })
        .await;
        assert!(in_trash(&mac, &fl).await);
        mac.shutdown().await;
        iphone.shutdown().await;
    });
}

// Case: a team: Wen and Ben. Wen copies a text and saves it to the Team collection "Family";
//       then turns the star off in History.
// Expected: Saved; Wen's History reports favorite_team = true; Ben gets the favorite (team);
//           after unfavorite Wen's star is off and Ben has it in Recently Deleted (removed for
//           the team, like Delete in Favorites).
#[test]
fn a_team_favorite_from_history_reaches_and_leaves_teammates() {
    let (ta, tb) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let wen = start(ta.path(), "Wen's Mac");
    let ben = start(tb.path(), "Ben's Mac");
    block(async {
        wen.create_group(PW.into(), Some("Wen".into()))
            .await
            .unwrap();
        let port = wen.discovery_info().unwrap().port;
        ben.join(
            "127.0.0.1".into(),
            port,
            PW.into(),
            FfiJoinAs::NewPerson {
                name: Some("Ben".into()),
            },
        )
        .await
        .unwrap();
        let family = wen.create_collection("Family".into(), None).await.unwrap();
        wen.set_collection_team(family.clone(), true).await.unwrap();
        let t = copy_text(&wen, "Wi-Fi: sunflower42").await;
        let out = wen
            .save_clips_to_collection(to_save(&[&t]), Some(family.clone()))
            .await
            .unwrap();
        let fav = saved(&out[0]);
        let c = clip(&wen, &t).await;
        assert_eq!((c.favorited_as, c.favorite_team), (Some(fav.clone()), true));
        wait_for("Ben has it", 10, || async { ben.favorite(fav.clone()).await.is_ok() }).await;
        assert!(ben.favorite(fav.clone()).await.unwrap().team);

        assert_eq!(wen.unfavorite_clip(t.clone()).await, Ok(Some(fav.clone())));
        let c = clip(&wen, &t).await;
        assert_eq!((c.favorited_as, c.favorite_team), (None, false));
        wait_for("deleted for Ben", 10, || async { in_trash(&ben, &fav).await }).await;
        wen.shutdown().await;
        ben.shutdown().await;
    });
}

// Case: the iPhone's "Download automatically" is Never; the Mac copies a 40 000-byte PNG
//       file; on the iPhone it is a clip offer (not here).
//       The phone saves it to "Photos"; then opens (desktop_clip_for_clipboard starts the
//       download, as when the computer's clip goes on the phone clipboard); once it is here
//       the phone copies a text and saves both to Photos.
// Expected: [NotDownloaded]; the clip is not marked missing and has no star. Opening answers
//           Downloading. After the download: [Saved, Saved]; the image is kind Image with the
//           exact bytes, in Photos; its star is on.
#[test]
fn a_clip_still_on_the_computer_is_saved_once_it_is_downloaded() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone");
    block(async {
        pair(&mac, &iphone).await;
        // "Download automatically" set to never (0 MB) on the phone, so the picture stays on
        // the computer until something asks for it (with the default, Always, it would arrive
        // by itself; clip_auto_download.rs covers that).
        let mut s = iphone.settings().await.unwrap();
        s.phone_auto_download_mb = 0;
        iphone.update_settings(s).await.unwrap();
        let bytes: Vec<u8> = (0..40_000u32).map(|i| (i % 241) as u8).collect();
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
        wait_for("offer on the phone", 10, || async {
            iphone
                .history(String::new(), 0, 50)
                .await
                .unwrap()
                .iter()
                .any(|c| c.id == fid)
        })
        .await;
        let photos = iphone
            .create_collection("Photos".into(), None)
            .await
            .unwrap();
        let out = iphone
            .save_clips_to_collection(to_save(&[&fid]), Some(photos.clone()))
            .await
            .unwrap();
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].outcome, FfiClipSaveOutcome::NotDownloaded);
        let c = clip(&iphone, &fid).await;
        assert_eq!((c.source_missing, c.favorited_as), (false, None));

        let d = iphone.desktop_clip_for_clipboard().await.unwrap().unwrap();
        assert_eq!(
            (d.clip.id.as_str(), d.action),
            (fid.as_str(), FfiDesktopClipAction::Downloading)
        );
        wait_for("downloaded", 15, || async {
            clip(&iphone, &fid)
                .await
                .received_file
                .is_some_and(|r| r.downloaded)
        })
        .await;
        let t = copy_text(&iphone, "caption").await;
        let out = iphone
            .save_clips_to_collection(to_save(&[&fid, &t]), Some(photos.clone()))
            .await
            .unwrap();
        let fav = saved(&out[0]);
        saved(&out[1]);
        let d = iphone.favorite(fav.clone()).await.unwrap();
        assert_eq!(d.summary.kind, FfiFavoriteKind::Image);
        assert_eq!(d.summary.collection_id, Some(photos));
        let p = iphone.file_path(fav.clone()).await.unwrap().unwrap();
        assert_eq!(std::fs::read(p).unwrap(), bytes);
        assert_eq!(clip(&iphone, &fid).await.favorited_as, Some(fav));
        mac.shutdown().await;
        iphone.shutdown().await;
    });
}

// Case: items sent to the Mac with "Send to …" (a picture and a code snippet) are selected in
//       History and saved to "Inbox".
// Expected: Saved ×2; the picture keeps its name and exact bytes; the code is a Code favorite.
#[test]
fn items_sent_here_save_to_a_collection() {
    let tmp = tempfile::tempdir().unwrap();
    let mac = start(&tmp.path().join("mac"), "Studio Mac");
    let iphone = phone(&tmp.path().join("iphone"), "iPhone");
    block(async {
        pair(&mac, &iphone).await;
        let data: Vec<u8> = (0..30_000u32).map(|i| (i % 239) as u8).collect();
        let pic = tmp.path().join("IMG_0042.png");
        std::fs::write(&pic, &data).unwrap();
        iphone
            .send_items(
                mac.device_id(),
                vec![
                    FfiSendItem {
                        kind: FfiFavoriteKind::Image,
                        name: Some("IMG_0042.png".into()),
                        mime: Some("image/png".into()),
                        text: None,
                        path: Some(pic.to_string_lossy().into()),
                        thumb: None,
                    },
                    FfiSendItem {
                        kind: FfiFavoriteKind::Code,
                        name: None,
                        mime: None,
                        text: Some("fn main() {}".into()),
                        path: None,
                        thumb: None,
                    },
                ],
                None,
            )
            .await
            .unwrap();
        mac.events.wait(5, "arrival", |e| {
            matches!(e, FfiEvent::SentItemsArrived { .. })
        });
        let ids = mac
            .events
            .all()
            .into_iter()
            .find_map(|e| match e {
                FfiEvent::SentItemsArrived { clip_ids, .. } => Some(clip_ids),
                _ => None,
            })
            .unwrap();
        let inbox = mac.create_collection("Inbox".into(), None).await.unwrap();
        let out = mac
            .save_clips_to_collection(to_save(&[&ids[0], &ids[1]]), Some(inbox.clone()))
            .await
            .unwrap();
        let (fp, fc) = (saved(&out[0]), saved(&out[1]));
        let dp = mac.favorite(fp.clone()).await.unwrap();
        assert_eq!(
            (dp.summary.kind, dp.summary.filename.as_deref()),
            (FfiFavoriteKind::Image, Some("IMG_0042.png"))
        );
        assert_eq!(
            std::fs::read(mac.file_path(fp).await.unwrap().unwrap()).unwrap(),
            data
        );
        let dc = mac.favorite(fc).await.unwrap();
        assert_eq!(
            (dc.summary.kind, dc.body.as_deref(), dc.summary.collection_id),
            (FfiFavoriteKind::Code, Some("fn main() {}"), Some(inbox))
        );
        mac.shutdown().await;
        iphone.shutdown().await;
    });
}

// Case: bad input: a malformed clip id, a collection that doesn't exist, unfavorite of a
//       malformed id and of an unknown clip; a resolved path given for a text clip.
// Expected: malformed ids → NotFound("id …") (the boundary's rule for every id); a missing
//           collection → NotFound("collection …") (nothing saved); unknown clip →
//           NotFound("clip …"); a resolved path on a text clip is ignored (Saved, body exact).
#[test]
fn bad_input_is_refused_clearly() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Mac");
    block(async {
        let t = copy_text(&n, "hello").await;
        assert_eq!(
            n.save_clips_to_collection(to_save(&[&"zz".to_string()]), None)
                .await,
            Err(not_found("id zz"))
        );
        let ghost = "00112233445566778899aabbccddeeff".to_string();
        assert_eq!(
            n.save_clips_to_collection(to_save(&[&t]), Some(ghost.clone()))
                .await,
            Err(not_found(&format!("collection {ghost}")))
        );
        assert_eq!(clip(&n, &t).await.favorited_as, None);
        assert_eq!(
            n.unfavorite_clip("nope".into()).await,
            Err(not_found("id nope"))
        );
        assert_eq!(
            n.unfavorite_clip(ghost.clone()).await,
            Err(not_found(&format!("clip {ghost}")))
        );
        let out = n
            .save_clips_to_collection(
                vec![FfiClipToSave {
                    clip_id: t.clone(),
                    resolved_path: Some("/nonexistent/file".into()),
                }],
                None,
            )
            .await
            .unwrap();
        let fav = saved(&out[0]);
        assert_eq!(
            n.favorite(fav).await.unwrap().body.as_deref(),
            Some("hello")
        );
        n.shutdown().await;
    });
}
