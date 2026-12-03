//! Clipboard sharing between one person's own devices: text automatically, files by
//! themselves (automatic download, `lp_store::clip_auto`) or on tap when skipped, received
//! files expire, teammates never get anything. Real TCP, Noise and SQLite.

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

// Case: my Mac and my iPhone (phone profile, "Download automatically" set to 0 so nothing
// downloads by itself and the tap path is what is tested; password join, "Add my device")
// and my wife's Mac (new person); text, then a 250 000-byte file copied on the Mac; the Mac
// adds a 9 000-byte preview (and tries a 30 000-byte one); the phone taps the file; 31
// minutes pass on the phone.
// Expected: the text lands in the phone's History by itself; the file arrives as name and size
// only (no download, no file) until the tap; the 30 000-byte preview is refused and the
// 9 000-byte one follows the offer; after the tap the phone has the exact bytes; the wife's
// Mac gets nothing; after 31 minutes the phone's copy is deleted and its clip removed while
// the Mac's file and clip stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clipboard_reaches_my_devices_only_files_on_tap_and_received_copies_expire() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start_with(
        "My iPhone",
        &root.path().join("phone"),
        lp_store::Profile::Phone,
        tuning(),
    )
    .await;
    let mut s = phone.node.store().settings().unwrap();
    s.phone_auto_download_mb = 0;
    phone.node.store().update_settings(&s).unwrap();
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

// ---------------------------------------------------------------- further cases (test pass)

use lp_model::{DeviceId, FavoriteKind, RecordId};
use std::time::Duration;

/// Texts in `d`'s History with the device each came from (None = copied here), sorted.
fn texts(d: &Dev) -> Vec<(String, Option<DeviceId>)> {
    let mut v: Vec<_> = d
        .node
        .store()
        .history()
        .list("", 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|c| c.kind.is_textual())
        .map(|c| (c.text, c.from_device))
        .collect();
    v.sort();
    v
}

fn copy(d: &Dev, text: &str) {
    d.node
        .store()
        .record_clip(NewClip::text(text))
        .unwrap()
        .expect("recorded");
}

fn copy_at(d: &Dev, text: &str, ms: u64) {
    d.node
        .store()
        .record_clip(NewClip {
            content: ClipContent::Text(text.into()),
            source_app: None,
            copied_at_ms: Some(ms),
        })
        .unwrap()
        .expect("recorded");
}

fn set_sharing(d: &Dev, clipboard_sync: bool, history_enabled: bool) {
    let mut s = d.node.store().settings().unwrap();
    s.clipboard_sync = clipboard_sync;
    s.history_enabled = history_enabled;
    d.node.store().update_settings(&s).unwrap();
}

/// A Team favorite made on `d` (reaches teammates and my devices): a barrier after clips.
fn team_note(d: &Dev, body: &str) -> RecordId {
    let s = d.node.store();
    let c = s.create_collection(&format!("Team {body}"), None).unwrap();
    s.set_collection_team(&c, true).unwrap();
    s.create_text(FavoriteKind::Text, None, body, Some(c))
        .unwrap()
}

fn has_text(d: &Dev, t: &str) -> bool {
    texts(d).iter().any(|(x, _)| x == t)
}

// Case: me: Mac (founder), iPhone and iPad (both "Add my device" through the Mac, connected
// only to the Mac); wife: Mac (new person, through my Mac) and her iPhone (her device, through
// her Mac with her "Add my device" invite code: her Mac only joined my shared group, so its My
// devices has a random password and the 1.0 password join would be refused). Text copied on my Mac, on my iPhone and on her Mac; then a Team favorite from my
// Mac and one from hers (barriers: sessions handle clips before records).
// Expected: my Mac's text reaches my iPhone and iPad (from my Mac); my iPhone's text reaches
// my Mac and, relayed by the Mac, my iPad, still marked as from my iPhone; her Mac's text
// reaches only her iPhone; none of my texts reach her devices and none of hers reach mine;
// every device holds each text exactly once and its own copy with no sender.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn text_reaches_each_of_my_devices_once_relayed_and_never_a_teammate() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    let ipad = Dev::start("My iPad", &root.path().join("ipad")).await;
    let wife = Dev::start("Wife's Mac", &root.path().join("wife")).await;
    let wphone = Dev::start("Wife's iPhone", &root.path().join("wphone")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    ipad.join_mine(&mac, PW).await.unwrap();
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
    let code = wife.node.new_invite(true).unwrap().code;
    wphone
        .node
        .join_with_invite(&wife.addr().await, &code, None)
        .await
        .unwrap();
    wait_until(15, "all connected", || {
        mac.online() == 3 && wife.online() == 2
    })
    .await;
    let (m, p) = (mac.node.device_id(), phone.node.device_id());
    let w = wife.node.device_id();

    copy(&mac, "from my Mac");
    copy(&phone, "from my iPhone");
    copy(&wife, "from her Mac");
    wait_until(15, "my texts on my devices", || {
        has_text(&phone, "from my Mac")
            && has_text(&ipad, "from my Mac")
            && has_text(&mac, "from my iPhone")
            && has_text(&ipad, "from my iPhone")
            && has_text(&wphone, "from her Mac")
    })
    .await;
    let mine = team_note(&mac, "barrier from me");
    let hers = team_note(&wife, "barrier from her");
    wait_until(15, "barriers everywhere", || {
        [&phone, &ipad, &wife, &wphone].iter().all(|d| d.has(&mine))
            && [&mac, &phone, &ipad, &wphone].iter().all(|d| d.has(&hers))
    })
    .await;

    let t = |s: &str, from: Option<DeviceId>| (s.to_string(), from);
    assert_eq!(
        texts(&mac),
        vec![t("from my Mac", None), t("from my iPhone", Some(p))]
    );
    assert_eq!(
        texts(&phone),
        vec![t("from my Mac", Some(m)), t("from my iPhone", None)]
    );
    assert_eq!(
        texts(&ipad),
        vec![t("from my Mac", Some(m)), t("from my iPhone", Some(p))],
        "relayed by the Mac, origin kept"
    );
    assert_eq!(texts(&wife), vec![t("from her Mac", None)]);
    assert_eq!(texts(&wphone), vec![t("from her Mac", Some(w))]);
    for d in [&mac, &phone, &ipad, &wife, &wphone] {
        d.node.shutdown().await;
    }
}

// Case: my Mac and iPhone; each row changes the settings, copies a text on one side, then
// makes a note on the Mac as a barrier: (1) sharing off on the Mac, Mac copies "A"; (2)
// sharing back on on the Mac, off on the phone, Mac copies "B"; (3) sharing on everywhere, Mac
// copies "C"; (4) History off on the Mac, Mac copies "D"; (5) History off on the Mac, phone
// copies "E"; then the phone reconnects (network off and on).
// Expected: (1) nothing reaches the phone; (2) nothing (the phone drops offers); (3) only "C"
// (A and B were already offered in this session); (4) "D" is not even recorded; (5) "E" does
// not reach the Mac (History off there stops receiving too); after the reconnect the new
// session offers what is recent again, so the phone also gets "A" and "B": the phone ends with
// exactly A, B, C (from the Mac) and E (its own).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sharing_and_history_settings_on_either_side() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;
    let barrier = |n: &str| {
        let id = mac.note(n);
        let phone = &phone;
        async move { wait_until(10, "barrier", || phone.has(&id)).await }
    };

    set_sharing(&mac, false, true);
    copy(&mac, "A");
    barrier("b1").await;
    assert!(!has_text(&phone, "A"), "(1) sender off");

    set_sharing(&mac, true, true);
    set_sharing(&phone, false, true);
    copy(&mac, "B");
    barrier("b2").await;
    assert!(
        !has_text(&phone, "A") && !has_text(&phone, "B"),
        "(2) receiver off"
    );

    set_sharing(&phone, true, true);
    copy(&mac, "C");
    wait_until(10, "(3) C arrives", || has_text(&phone, "C")).await;
    assert!(
        !has_text(&phone, "A") && !has_text(&phone, "B"),
        "(3) not offered twice"
    );

    set_sharing(&mac, true, false);
    assert_eq!(
        mac.node.store().record_clip(NewClip::text("D")).unwrap(),
        None,
        "(4) not recorded"
    );
    copy(&phone, "E");
    let id = phone.note("b5");
    wait_until(10, "barrier to the Mac", || mac.has(&id)).await;
    assert!(!has_text(&mac, "E"), "(5) History off stops receiving");
    set_sharing(&mac, true, true);

    phone.node.set_network_allowed(false);
    wait_until(10, "apart", || mac.online() == 0).await;
    phone.node.set_network_allowed(true);
    wait_until(15, "A and B after the reconnect", || {
        has_text(&phone, "A") && has_text(&phone, "B")
    })
    .await;
    let m = Some(mac.node.device_id());
    assert_eq!(
        texts(&phone),
        vec![
            ("A".to_string(), m),
            ("B".to_string(), m),
            ("C".to_string(), m),
            ("E".to_string(), None)
        ]
    );
    for d in [&mac, &phone] {
        d.node.shutdown().await;
    }
}

// Case: my iPhone (phone profile) goes to the background until its grace period ends (offline);
// my Mac copies "while away"; the phone copies "phone while away"; the phone comes back to the
// foreground.
// Expected: nothing moves while the phone is away; once back, each side gets the other's text
// (from the right device).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn clips_copied_while_a_phone_is_in_the_background_arrive_when_it_returns() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start_with(
        "My iPhone",
        &root.path().join("phone"),
        lp_node::Profile::Phone,
        tuning(),
    )
    .await;
    phone.node.set_foreground(true);
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;
    phone.node.set_foreground(false);
    wait_until(10, "phone away", || {
        mac.online() == 0 && phone.online() == 0
    })
    .await;
    copy(&mac, "while away");
    copy(&phone, "phone while away");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!has_text(&phone, "while away"));
    assert!(!has_text(&mac, "phone while away"));
    phone.node.set_foreground(true);
    wait_until(15, "both arrive", || {
        has_text(&phone, "while away") && has_text(&mac, "phone while away")
    })
    .await;
    assert!(texts(&phone).contains(&("while away".into(), Some(mac.node.device_id()))));
    assert!(texts(&mac).contains(&("phone while away".into(), Some(phone.node.device_id()))));
    for d in [&mac, &phone] {
        d.node.shutdown().await;
    }
}

// Case: while my iPhone is offline my Mac records: a text of exactly 256 KiB and one of 256 KiB
// + 1 byte; a text copied 24 h − 1 min ago and one 24 h + 1 min ago; 500 more short texts
// copied in the last minutes (so 504 recent-enough clips, the 256 KiB + 1 one included); then
// the phone comes online.
// Expected: the offer holds the 500 newest clips only (the store's LIMIT 500): all 500 short
// texts arrive; the 256 KiB text, the 256 KiB + 1 text and the 23 h 59 min text are older than
// those 500 and are not offered on this connection; the 24 h + 1 min text is never offered.
// Then, with only those few left as recent, a fresh connection (after deleting the 500) offers
// the 256 KiB text and the 23 h 59 min text, but never the 256 KiB + 1 one (too long) nor the
// one older than 24 h.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn offer_limits_size_age_and_the_500_newest() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;
    phone.node.set_network_allowed(false);
    wait_until(10, "apart", || mac.online() == 0).await;

    let now = lp_model::wall_ms();
    let max = lp_model::clips::CLIP_MAX_TEXT_BYTES;
    let exact = "x".repeat(max);
    let over = "y".repeat(max + 1);
    copy_at(&mac, &exact, now - 30 * 60_000);
    copy_at(&mac, &over, now - 30 * 60_000 + 1);
    copy_at(&mac, "almost a day old", now - (24 * 60 - 1) * 60_000);
    copy_at(&mac, "over a day old", now - (24 * 60 + 1) * 60_000);
    for i in 0..500u64 {
        copy_at(&mac, &format!("short {i:03}"), now - 10 * 60_000 + i * 100);
    }
    phone.node.set_network_allowed(true);
    wait_until(20, "the 500 newest", || {
        texts(&phone)
            .iter()
            .filter(|(t, _)| t.starts_with("short "))
            .count()
            == 500
    })
    .await;
    let id = mac.note("barrier");
    wait_until(10, "barrier", || phone.has(&id)).await;
    for t in [
        &exact,
        &over,
        &"almost a day old".to_string(),
        &"over a day old".to_string(),
    ] {
        assert!(!has_text(&phone, t), "{} bytes offered too", t.len());
    }

    // Make room: the 500 short ones are gone on the Mac; a new connection offers the rest.
    for c in mac.node.store().history().list("short ", 0, 1000).unwrap() {
        mac.node.store().history().remove(&[c.id]).unwrap();
    }
    phone.node.set_network_allowed(false);
    wait_until(10, "apart", || mac.online() == 0).await;
    phone.node.set_network_allowed(true);
    wait_until(20, "the rest", || {
        has_text(&phone, &exact) && has_text(&phone, "almost a day old")
    })
    .await;
    let id = mac.note("barrier 2");
    wait_until(10, "barrier 2", || phone.has(&id)).await;
    assert!(
        !has_text(&phone, &over),
        "longer than 256 KiB stays on the Mac"
    );
    assert!(!has_text(&phone, "over a day old"), "older than 24 h");
    for d in [&mac, &phone] {
        d.node.shutdown().await;
    }
}

// Case: the phone taps an unknown clip id; my Mac records a file copied 31 minutes ago
// (beyond the 30-minute window) and a fresh one; the phone's expiry runs 31 minutes later and
// then the phone taps the fresh entry.
// Expected: tapping an unknown id is NotFound; the 31-minute-old file is never offered (the
// phone never lists it), the fresh one is; after the expiry run the fresh entry is gone and
// tapping it is NotFound.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tapping_unknown_or_expired_clips() {
    let root = tmp();
    let mac = Dev::start("My Mac", &root.path().join("mac")).await;
    let phone = Dev::start("My iPhone", &root.path().join("phone")).await;
    mac.node.create_team(PW, Some("Wen")).await.unwrap();
    phone.join_mine(&mac, PW).await.unwrap();
    wait_until(10, "connected", || mac.online() == 1).await;
    assert!(matches!(
        phone.node.download_clip(&RecordId::new()),
        Err(lp_model::CoreError::NotFound(_))
    ));

    let file = |name: &str, ms: Option<u64>| {
        let path = root.path().join(name);
        std::fs::write(&path, bytes(5, 10_000)).unwrap();
        mac.node
            .store()
            .record_clip(NewClip {
                content: ClipContent::File {
                    path,
                    bookmark: None,
                    name_only: false,
                    byte_size: None,
                },
                source_app: None,
                copied_at_ms: ms,
            })
            .unwrap()
            .unwrap()
    };
    let old = file("Old.pdf", Some(lp_model::wall_ms() - 31 * 60_000));
    let fresh = file("Fresh.pdf", None);
    wait_until(10, "fresh offer", || {
        clips_from_others(&phone).iter().any(|c| c.id == fresh)
    })
    .await;
    assert!(
        clips_from_others(&phone).iter().all(|c| c.id != old),
        "outside the file window"
    );
    // The phone's entry ages past the window before the tap.
    let later = lp_model::wall_ms() + 31 * 60_000;
    let r = phone.node.store().history().get(&fresh).unwrap();
    assert!(r.copied_at_ms + 30 * 60_000 < later);
    phone.node.store().expire_clips(later).unwrap();
    assert!(
        matches!(
            phone.node.download_clip(&fresh),
            Err(lp_model::CoreError::NotFound(_))
        ),
        "expired entries are removed and cannot be tapped"
    );
    for d in [&mac, &phone] {
        d.node.shutdown().await;
    }
}
