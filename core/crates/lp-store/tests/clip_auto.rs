//! Automatic download of images, videos and files copied on my other devices
//! (`lp_store::clip_auto`), the 1-day History default and the settings upgrade, through a real
//! store: every setting value, every device kind, the 200 MB cap, the clip window, teammates,
//! resume after a disconnect, expiry, removal, favorites, "Send to …" and the "computer clip on
//! the phone's clipboard" feature.

mod common;

use common::*;
use lp_model::ids::Key32;
use lp_model::People;
use lp_model::{
    wall_ms, AssetHash, AssetPresence, AssetStore, ClipOffer, ClipSource, DeviceId, DeviceKind,
    FavoriteKind, Hlc, MemberEntry, MemberOp, RecordId, SyncStore,
};
use lp_store::{
    ClipContent, DesktopClipAction, HistoryPolicy, NewClip, Profile, Settings, Store, StoreOptions,
    CLIP_AUTO_DOWNLOAD_MAX_BYTES, CLIP_REMOVED_KEEP,
};
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;

const MIN: u64 = 60_000;
const HOUR: u64 = 60 * MIN;
const MB: u64 = 1024 * 1024;
const MAC: DeviceId = DeviceId([7; 16]);
const PC: DeviceId = DeviceId([8; 16]);
const PIXEL: DeviceId = DeviceId([9; 16]);
const TEAMMATE: DeviceId = DeviceId([10; 16]);
const STRANGER: DeviceId = DeviceId([11; 16]);

fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}

fn member(s: &Store, device: DeviceId, kind: DeviceKind, person: Option<DeviceId>) {
    s.append_members(&[MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Add {
            device,
            name: format!("{kind:?}"),
            kind,
            sign_pub: Key32([1; 32]),
            dh_pub: Key32([2; 32]),
            person,
        },
        author: s.device_id(),
        hlc: Hlc::new(1000, 0),
        sig: vec![0; 64],
    }])
    .unwrap();
}

/// A store of the given kind with my Mac, PC and Android phone in My devices, and a
/// teammate's device (another person).
fn device(dir: &std::path::Path, kind: DeviceKind) -> Store {
    let profile = match kind {
        DeviceKind::Iphone | DeviceKind::Android => Profile::Phone,
        _ => Profile::Desktop,
    };
    let s = Store::open(
        dir,
        StoreOptions {
            device_name: format!("{kind:?}"),
            device_kind: kind,
            profile,
            events: Arc::new(lp_model::NullSink),
        },
    )
    .unwrap();
    // This device founds the group, so it is its own person.
    member(&s, s.device_id(), kind, Some(s.device_id()));
    for (d, k) in [
        (MAC, DeviceKind::Mac),
        (PC, DeviceKind::Windows),
        (PIXEL, DeviceKind::Android),
    ] {
        if d != s.device_id() {
            member(&s, d, k, None);
        }
    }
    member(&s, TEAMMATE, DeviceKind::Mac, Some(TEAMMATE));
    // Who is whom, as lp-crypto derives it in the app: me and my devices are one person, the
    // teammate another.
    let me = s.device_id();
    s.set_people_source(Arc::new(move |_log, _shared, _me| {
        People::new(
            BTreeMap::from([
                (me, me),
                (MAC, me),
                (PC, me),
                (PIXEL, me),
                (TEAMMATE, TEAMMATE),
            ]),
            BTreeMap::new(),
            me,
        )
    }));
    s
}

/// Opens an iPhone store made by [`iphone`] again (an app restart).
fn reopen_iphone(dir: &std::path::Path) -> Store {
    let (s, _) = open_with(dir, "iPhone", Profile::Phone);
    let me = s.device_id();
    s.set_people_source(Arc::new(move |_log, _shared, _me| {
        People::new(
            BTreeMap::from([
                (me, me),
                (MAC, me),
                (PC, me),
                (PIXEL, me),
                (TEAMMATE, TEAMMATE),
            ]),
            BTreeMap::new(),
            me,
        )
    }));
    s
}

fn iphone(dir: &std::path::Path) -> Store {
    device(dir, DeviceKind::Iphone)
}

/// An image offer whose real bytes are `bytes`.
fn image(id: u8, origin: DeviceId, bytes: &[u8], at: u64) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::Image,
        text: None,
        file_name: Some("photo.jpg".into()),
        mime: Some("image/jpeg".into()),
        size: Some(bytes.len() as u64),
        hash: Some(sha(bytes)),
        copied_at_ms: at,
        origin,
        thumb: None,
    }
}

/// A file offer of `size` bytes (claimed; for decisions that only look at the size).
fn sized(id: u8, origin: DeviceId, kind: FavoriteKind, size: u64, at: u64) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind,
        text: None,
        file_name: Some(format!("file {id}")),
        mime: None,
        size: Some(size),
        hash: Some(AssetHash([id; 32])),
        copied_at_ms: at,
        origin,
        thumb: None,
    }
}

fn text(id: u8, origin: DeviceId, at: u64) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::Text,
        text: Some(format!("text {id}")),
        file_name: None,
        mime: None,
        size: Some(6),
        hash: None,
        copied_at_ms: at,
        origin,
        thumb: None,
    }
}

fn set(s: &Store, f: impl FnOnce(&mut Settings)) {
    let mut st = s.settings().unwrap();
    f(&mut st);
    s.update_settings(&st).unwrap();
}

/// Ids (first byte) of the received clips that are wanted and not downloaded, sorted.
fn wanted_clips(s: &Store) -> Vec<u8> {
    let mut v: Vec<u8> = s
        .history()
        .list("", 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|c| c.want && c.downloaded_at_ms.is_none())
        .map(|c| c.id.0[0])
        .collect();
    v.sort();
    v
}

fn wanted_hashes(s: &Store) -> Vec<AssetHash> {
    s.wanted().unwrap().into_iter().map(|w| w.hash).collect()
}

// ------------------------------------------------------------------ every device kind

#[test]
fn every_device_kind_downloads_an_image_from_my_devices_by_itself() {
    // Case: on an iPhone, an Android phone, a Mac and a Windows PC (defaults), a 3-byte image
    // copied 1 minute ago on another of my devices arrives as an offer.
    // Expected: right after receive_clips the clip is wanted (no tap), its hash is in wanted(),
    // the History row is not yet downloaded; after the bytes arrive it is downloaded and the
    // file is here; nothing else is wanted.
    for kind in [
        DeviceKind::Iphone,
        DeviceKind::Android,
        DeviceKind::Mac,
        DeviceKind::Windows,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let s = device(dir.path(), kind);
        let from = if kind == DeviceKind::Mac { PC } else { MAC };
        let bytes = b"jpg";
        assert_eq!(
            s.receive_clips(&from, &[image(1, from, bytes, wall_ms() - MIN)])
                .unwrap(),
            1,
            "{kind:?}"
        );
        let c = s.history().get(&rid(1)).unwrap();
        assert!(c.want, "{kind:?} wanted without a tap");
        assert_eq!(c.downloaded_at_ms, None, "{kind:?}");
        assert_eq!(wanted_hashes(&s), vec![sha(bytes)], "{kind:?}");
        download(&s, bytes);
        let c = s.history().get(&rid(1)).unwrap();
        assert!(c.downloaded_at_ms.is_some(), "{kind:?} downloaded");
        assert!(
            s.clip_file(&rid(1)).unwrap().is_some(),
            "{kind:?} file here"
        );
        assert_eq!(wanted_hashes(&s), Vec::<AssetHash>::new(), "{kind:?}");
    }
}

#[test]
fn videos_and_files_download_like_images_and_text_needs_no_download() {
    // Case: an iPhone receives a video, a PDF and a text clip from my Mac.
    // Expected: the video and the PDF are wanted; the text is in History, never wanted.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    s.receive_clips(
        &MAC,
        &[
            sized(1, MAC, FavoriteKind::Video, 50 * MB, now - MIN),
            sized(2, MAC, FavoriteKind::File, MB, now - MIN),
            text(3, MAC, now - MIN),
        ],
    )
    .unwrap();
    assert_eq!(wanted_clips(&s), vec![1, 2]);
    let t = s.history().get(&rid(3)).unwrap();
    assert_eq!(t.text, "text 3");
    assert!(!t.want);
}

// ------------------------------------------------------------------ the setting, the cap

#[test]
fn phone_setting_table() {
    // Case (iPhone and Android): offers of 0 B, 5 MB, 5 MB + 1, 20 MB, 20 MB + 1, 100 MB,
    // 200 MB (the cap), 200 MB + 1, with "Download automatically" unset (default Always),
    // 5, 20, 100, -1 (Always) and 0.
    // Expected (ids 1–8 in that order): unset/-1 → 1–7 (the 200 MB cap still holds);
    // 5 → 1–2; 20 → 1–4; 100 → 1–6; 0 → none.
    let sizes = [
        0,
        5 * MB,
        5 * MB + 1,
        20 * MB,
        20 * MB + 1,
        100 * MB,
        200 * MB,
        200 * MB + 1,
    ];
    let rows: [(Option<i64>, Vec<u8>); 6] = [
        (None, vec![1, 2, 3, 4, 5, 6, 7]),
        (Some(-1), vec![1, 2, 3, 4, 5, 6, 7]),
        (Some(5), vec![1, 2]),
        (Some(20), vec![1, 2, 3, 4]),
        (Some(100), vec![1, 2, 3, 4, 5, 6]),
        (Some(0), vec![]),
    ];
    assert_eq!(CLIP_AUTO_DOWNLOAD_MAX_BYTES, 200 * MB);
    for kind in [DeviceKind::Iphone, DeviceKind::Android] {
        for (setting, want) in &rows {
            let dir = tempfile::tempdir().unwrap();
            let s = device(dir.path(), kind);
            if let Some(v) = setting {
                set(&s, |st| st.phone_auto_download_mb = *v);
            }
            let now = wall_ms();
            let offers: Vec<ClipOffer> = sizes
                .iter()
                .enumerate()
                .map(|(i, n)| sized(i as u8 + 1, MAC, FavoriteKind::Image, *n, now - MIN))
                .collect();
            s.receive_clips(&MAC, &offers).unwrap();
            assert_eq!(&wanted_clips(&s), want, "{kind:?} setting {setting:?}");
        }
    }
}

#[test]
fn desktops_ignore_the_phone_setting_and_keep_the_200_mb_cap() {
    // Case: a Mac and a Windows PC with phone_auto_download_mb stored as 5 receive offers of
    // 100 MB, 200 MB and 200 MB + 1.
    // Expected: the first two are wanted, the one over 200 MB is not (it keeps its Download
    // button: a tap still downloads it).
    for kind in [DeviceKind::Mac, DeviceKind::Windows] {
        let dir = tempfile::tempdir().unwrap();
        let s = device(dir.path(), kind);
        set(&s, |st| st.phone_auto_download_mb = 5);
        let from = if kind == DeviceKind::Mac { PC } else { MAC };
        let now = wall_ms();
        s.receive_clips(
            &from,
            &[
                sized(1, from, FavoriteKind::Video, 100 * MB, now - MIN),
                sized(2, from, FavoriteKind::Video, 200 * MB, now - MIN),
                sized(3, from, FavoriteKind::Video, 200 * MB + 1, now - MIN),
            ],
        )
        .unwrap();
        assert_eq!(wanted_clips(&s), vec![1, 2], "{kind:?}");
        s.download_clip(&rid(3)).unwrap();
        assert_eq!(wanted_clips(&s), vec![1, 2, 3], "{kind:?} after a tap");
    }
}

#[test]
fn raising_the_setting_downloads_what_was_skipped_and_lowering_keeps_what_started() {
    // Case: iPhone set to 5 MB receives a 50 MB image; then the setting goes to Always; then
    // back to 5 MB.
    // Expected: not wanted at first; wanted right after the change to Always (no new offer
    // needed); still wanted after lowering again (a started download is not cancelled).
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    set(&s, |st| st.phone_auto_download_mb = 5);
    s.receive_clips(
        &MAC,
        &[sized(1, MAC, FavoriteKind::Image, 50 * MB, wall_ms() - MIN)],
    )
    .unwrap();
    assert_eq!(wanted_clips(&s), Vec::<u8>::new());
    set(&s, |st| st.phone_auto_download_mb = -1);
    assert_eq!(wanted_clips(&s), vec![1]);
    set(&s, |st| st.phone_auto_download_mb = 5);
    assert_eq!(wanted_clips(&s), vec![1]);
}

#[test]
fn switching_sharing_or_history_off_and_on() {
    // Case: clipboard sharing off, then an offer arrives; History off, then an offer arrives;
    // sharing back on and the offer comes again (the phone opens again).
    // Expected: nothing is stored or wanted while either is off; once both are on the
    // re-sent offer is stored and wanted.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let o = image(1, MAC, b"abc", wall_ms() - MIN);
    set(&s, |st| st.clipboard_sync = false);
    assert_eq!(s.receive_clips(&MAC, std::slice::from_ref(&o)).unwrap(), 0);
    set(&s, |st| {
        st.clipboard_sync = true;
        st.history_enabled = false;
    });
    assert_eq!(s.receive_clips(&MAC, std::slice::from_ref(&o)).unwrap(), 0);
    assert_eq!(s.history().count().unwrap(), 0);
    set(&s, |st| st.history_enabled = true);
    assert_eq!(s.receive_clips(&MAC, &[o]).unwrap(), 1);
    assert_eq!(wanted_clips(&s), vec![1]);
}

// ------------------------------------------------------------------ window, teammates

#[test]
fn the_clip_window_decides() {
    // Case: window 30 min; offers copied 29 min and 31 min ago; then the window is set to
    // 10 minutes and a 15-minute-old offer comes.
    // Expected: the 29-minute one is stored and wanted; the 31-minute one is not stored;
    // with a 10-minute window the 15-minute one is not stored either.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    s.receive_clips(
        &MAC,
        &[
            image(1, MAC, b"one", now - 29 * MIN),
            image(2, MAC, b"two", now - 31 * MIN),
        ],
    )
    .unwrap();
    assert_eq!(wanted_clips(&s), vec![1]);
    assert!(s.history().get(&rid(2)).is_err());
    set(&s, |st| st.clip_file_minutes = 10);
    s.receive_clips(&MAC, &[image(3, MAC, b"three", now - 15 * MIN)])
        .unwrap();
    assert!(s.history().get(&rid(3)).is_err());
}

#[test]
fn a_stored_offer_that_left_the_window_is_not_started_later() {
    // Case: an iPhone set to 5 MB stores a 50 MB offer copied 25 minutes ago; 10 minutes
    // later (simulated with auto_download_clips_at) the setting would allow it.
    // Expected: at now it would be picked; at now + 10 min it is outside the 30-minute window
    // and stays not wanted.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    set(&s, |st| st.phone_auto_download_mb = 5);
    let now = wall_ms();
    s.receive_clips(
        &MAC,
        &[sized(1, MAC, FavoriteKind::Image, 50 * MB, now - 25 * MIN)],
    )
    .unwrap();
    s.set_setting("phone_auto_download_mb", &json!(-1)).unwrap();
    assert_eq!(s.auto_download_clips_at(now + 10 * MIN).unwrap(), 0);
    assert_eq!(wanted_clips(&s), Vec::<u8>::new());
    assert_eq!(s.auto_download_clips_at(now).unwrap(), 1);
    assert_eq!(wanted_clips(&s), vec![1]);
}

#[test]
fn teammates_and_unknown_devices_never_download() {
    // Case: an iPhone gets image offers whose origin is a teammate's Mac and a device not in
    // the group (the sync engine never sends these; the store must not act on them either).
    // Expected: they may be listed in History, but neither is wanted, and nothing is in
    // wanted().
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    s.receive_clips(
        &MAC,
        &[
            image(1, TEAMMATE, b"team", now - MIN),
            image(2, STRANGER, b"who", now - MIN),
        ],
    )
    .unwrap();
    assert_eq!(wanted_clips(&s), Vec::<u8>::new());
    assert_eq!(wanted_hashes(&s), Vec::<AssetHash>::new());
}

#[test]
fn a_removed_device_no_longer_counts_as_mine() {
    // Case: my PC is removed from the group, then an offer that started on it arrives
    // through my Mac.
    // Expected: not wanted.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    s.append_members(&[MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Remove { device: PC },
        author: s.device_id(),
        hlc: Hlc::new(2000, 0),
        sig: vec![0; 64],
    }])
    .unwrap();
    s.receive_clips(&MAC, &[image(1, PC, b"pc", wall_ms() - MIN)])
        .unwrap();
    assert_eq!(wanted_clips(&s), Vec::<u8>::new());
}

// ------------------------------------------------------------------ disconnect, resume, expiry

#[test]
fn a_download_cut_off_half_way_resumes_after_reopening() {
    // Case: an auto-download gets the first 4 of 8 bytes, the connection drops and the app is
    // closed (store reopened); the offer comes again on the next open; the rest arrives.
    // Expected: after reopening the clip is still wanted, presence is Partial { have: 4 }, the
    // repeated offer adds no second row and starts nothing twice (one wanted hash); finishing
    // from byte 4 marks it downloaded.
    let dir = tempfile::tempdir().unwrap();
    let bytes = b"12345678";
    let h = sha(bytes);
    let offer = image(1, MAC, bytes, wall_ms() - MIN);
    {
        let s = iphone(dir.path());
        s.receive_clips(&MAC, std::slice::from_ref(&offer)).unwrap();
        s.write_chunk(&h, 0, &bytes[..4]).unwrap();
    }
    let s = reopen_iphone(dir.path());
    assert_eq!(wanted_clips(&s), vec![1]);
    assert_eq!(s.presence(&h).unwrap(), AssetPresence::Partial { have: 4 });
    assert_eq!(s.receive_clips(&MAC, &[offer]).unwrap(), 0);
    assert_eq!(s.history().count().unwrap(), 1);
    assert_eq!(wanted_hashes(&s), vec![h]);
    s.write_chunk(&h, 4, &bytes[4..]).unwrap();
    assert!(s.finish(&h, 8).unwrap());
    assert!(s.history().get(&rid(1)).unwrap().downloaded_at_ms.is_some());
    assert_eq!(wanted_hashes(&s), Vec::<AssetHash>::new());
}

#[test]
fn a_downloaded_copy_expires_after_the_setting_and_is_not_fetched_again() {
    // Case: an auto-downloaded image (window 30 min), expiry checked 1 ms before and 1 ms after
    // 30 minutes from the download; then the same offer arrives again.
    // Expected: kept just before, removed (row and file) just after; the old offer is outside
    // its window by then and is not stored again.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let bytes = b"expiring";
    let offer = image(1, MAC, bytes, wall_ms() - MIN);
    s.receive_clips(&MAC, std::slice::from_ref(&offer)).unwrap();
    download(&s, bytes);
    let at = s.history().get(&rid(1)).unwrap().downloaded_at_ms.unwrap();
    assert_eq!(s.expire_clips(at + 30 * MIN - 1).unwrap(), 0);
    assert!(s.paths().asset(&sha(bytes)).is_file());
    assert_eq!(s.expire_clips(at + 30 * MIN + 1).unwrap(), 1);
    assert!(s.history().get(&rid(1)).is_err());
    assert!(!s.paths().asset(&sha(bytes)).is_file());
    // The offer was copied 1 minute before the download began, so it is 31 minutes old now:
    // receive_clips (which checks against the real clock) is simulated by moving the offer.
    let old = ClipOffer {
        copied_at_ms: wall_ms() - 31 * MIN,
        ..offer
    };
    assert_eq!(s.receive_clips(&MAC, &[old]).unwrap(), 0);
}

#[test]
fn bytes_already_here_count_as_downloaded_at_once() {
    // Case: the phone already holds the bytes (another clip with the same picture expired
    // meanwhile but a favorite keeps them); the same picture is copied again on the Mac.
    // Expected: no transfer is wanted; the clip is downloaded right away.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let bytes = b"same picture";
    let src = tempfile::tempdir().unwrap();
    let p = write_file(src.path(), "p.jpg", bytes);
    s.import_file_with(&p, Default::default()).unwrap();
    s.receive_clips(&MAC, &[image(1, MAC, bytes, wall_ms() - MIN)])
        .unwrap();
    let c = s.history().get(&rid(1)).unwrap();
    assert!(c.downloaded_at_ms.is_some());
    assert_eq!(wanted_hashes(&s), Vec::<AssetHash>::new());
}

// ------------------------------------------------------------------ removal, favorites

#[test]
fn removing_a_clip_stops_its_download_and_it_does_not_come_back() {
    // Case: two auto-wanted images; one is removed from History; the offers arrive again
    // (next open), also after a restart.
    // Expected: the removed one is gone from History and from wanted(); the repeated offer
    // does not bring it back, before or after the restart; the other one stays wanted.
    let dir = tempfile::tempdir().unwrap();
    let now = wall_ms();
    let offers = [
        image(1, MAC, b"one", now - MIN),
        image(2, MAC, b"two", now - MIN),
    ];
    {
        let s = iphone(dir.path());
        s.receive_clips(&MAC, &offers).unwrap();
        assert_eq!(s.remove_clips(&[rid(1)]).unwrap(), 1);
        assert!(s.history().get(&rid(1)).is_err());
        assert_eq!(wanted_hashes(&s), vec![sha(b"two")]);
        s.receive_clips(&MAC, &offers).unwrap();
        assert!(s.history().get(&rid(1)).is_err());
        assert_eq!(wanted_clips(&s), vec![2]);
    }
    let s = reopen_iphone(dir.path());
    s.receive_clips(&MAC, &offers).unwrap();
    assert!(s.history().get(&rid(1)).is_err());
    assert_eq!(wanted_clips(&s), vec![2]);
}

#[test]
fn removing_a_downloaded_clip_frees_its_file_unless_a_favorite_keeps_it() {
    // Case: two downloaded images; one was saved as a favorite; both are removed.
    // Expected: the favorite's file stays (and the favorite is live); the other file is
    // deleted at once.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    s.receive_clips(
        &MAC,
        &[
            image(1, MAC, b"keep me", now - MIN),
            image(2, MAC, b"drop me", now - MIN),
        ],
    )
    .unwrap();
    download(&s, b"keep me");
    download(&s, b"drop me");
    let fav = s.favorite_from_history(&rid(1), None).unwrap().favorite_id;
    assert_eq!(s.remove_clips(&[rid(1), rid(2)]).unwrap(), 2);
    assert!(s.paths().asset(&sha(b"keep me")).is_file());
    assert!(!s.paths().asset(&sha(b"drop me")).is_file());
    assert!(s.favorite_record(&fav).unwrap().unwrap().is_live());
}

#[test]
fn clearing_history_remembers_received_clips_and_keeps_pinned_ones() {
    // Case: a received image (pinned), a received image, a received text and a clip copied
    // here; Clear History; the offers come again.
    // Expected: only the pinned clip is left; the cleared received clips do not come back;
    // the pinned one stays wanted.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    let offers = [
        image(1, MAC, b"pinned", now - MIN),
        image(2, MAC, b"plain", now - MIN),
        text(3, MAC, now - MIN),
    ];
    s.receive_clips(&MAC, &offers).unwrap();
    s.record_clip(NewClip::text("mine")).unwrap();
    s.history().set_pinned(&rid(1), true).unwrap();
    assert_eq!(s.clear_clips().unwrap(), 3);
    s.receive_clips(&MAC, &offers).unwrap();
    let left: Vec<RecordId> = s
        .history()
        .list("", 0, 100)
        .unwrap()
        .into_iter()
        .map(|c| c.id)
        .collect();
    assert_eq!(left, vec![rid(1)]);
    assert_eq!(wanted_clips(&s), vec![1]);
}

#[test]
fn the_removed_list_keeps_the_newest_1000() {
    // Case: 1,005 received text clips are removed one call each (oldest first).
    // Expected: the list holds 1,000 ids: the first 5 removed have dropped out, the last is
    // still remembered.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    let ids: Vec<RecordId> = (0..1005u32)
        .map(|i| {
            let mut b = [0u8; 16];
            b[..4].copy_from_slice(&i.to_be_bytes());
            b[15] = 0xAB;
            RecordId(b)
        })
        .collect();
    for id in &ids {
        let o = ClipOffer {
            id: *id,
            ..text(0, MAC, now - MIN)
        };
        s.receive_clips(&MAC, &[o]).unwrap();
        s.remove_clips(&[*id]).unwrap();
    }
    let kept = s.removed_clip_ids().unwrap();
    assert_eq!(CLIP_REMOVED_KEEP, 1000);
    assert_eq!(kept.len(), 1000);
    for id in &ids[..5] {
        assert!(!kept.contains(id));
    }
    assert!(kept.contains(&ids[1004]));
    assert!(kept.contains(&ids[5]));
}

#[test]
fn a_favorite_made_from_a_downloaded_clip_outlives_the_clip() {
    // Case: an auto-downloaded image is saved as a favorite; the clip then expires.
    // Expected: the favorite is live and its file is still here after the clip and its
    // 30 minutes are gone.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let bytes = b"favorite picture";
    s.receive_clips(&MAC, &[image(1, MAC, bytes, wall_ms() - MIN)])
        .unwrap();
    download(&s, bytes);
    let fav = s.favorite_from_history(&rid(1), None).unwrap().favorite_id;
    let at = s.history().get(&rid(1)).unwrap().downloaded_at_ms.unwrap();
    assert_eq!(s.expire_clips(at + 31 * MIN).unwrap(), 1);
    assert!(s.history().get(&rid(1)).is_err());
    assert!(s.favorite_record(&fav).unwrap().unwrap().is_live());
    assert!(s.paths().asset(&sha(bytes)).is_file());
}

// ------------------------------------------------------------------ Send to, newest clip

#[test]
fn send_to_items_are_never_downloaded_again() {
    // Case: the Mac sends a file here ("Send to …"; bytes already in the store); then
    // auto-download runs.
    // Expected: the sent clip is downloaded at once (it arrived whole), never wanted, and
    // wanted() is empty.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let bytes = b"sent file";
    let h = download(&s, bytes);
    let id = s
        .add_sent_file(&MAC, FavoriteKind::File, "a.pdf", None, 9, &h, None)
        .unwrap()
        .unwrap();
    assert_eq!(s.auto_download_clips().unwrap(), 0);
    let c = s.history().get(&id).unwrap();
    assert!(c.sent && !c.want && c.downloaded_at_ms.is_some());
    assert_eq!(wanted_hashes(&s), Vec::<AssetHash>::new());
}

#[test]
fn the_newest_computer_clip_and_auto_download_share_one_download() {
    // Case: an iPhone receives a 9-byte image copied on the Mac 1 minute ago; it opens and asks
    // for the computer's newest clip twice; the bytes arrive; it asks again.
    // Expected: the clip is wanted as soon as it arrives (auto-download); the pick says
    // Downloading both times, wanted() holds the hash once (no second download); after the
    // bytes arrive the pick is Ready with the named file. The pick changes nothing else.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let bytes = b"mac image";
    s.receive_clips(&MAC, &[image(1, MAC, bytes, wall_ms() - MIN)])
        .unwrap();
    assert_eq!(wanted_clips(&s), vec![1]);
    for _ in 0..2 {
        let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
        assert_eq!(p.clip.id, rid(1));
        assert_eq!(p.action, DesktopClipAction::Downloading);
        assert_eq!(wanted_hashes(&s), vec![sha(bytes)]);
    }
    download(&s, bytes);
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    match p.action {
        DesktopClipAction::Ready(path) => {
            assert_eq!(path.file_name().unwrap(), "photo.jpg");
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
        other => panic!("expected Ready, got {other:?}"),
    }
}

#[test]
fn a_clip_over_the_cap_is_too_big_for_both_features() {
    // Case: an iPhone receives a 200 MB + 1 image from the Mac.
    // Expected: not auto-downloaded; the newest-clip pick says TooBig and wants nothing.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    s.receive_clips(
        &MAC,
        &[sized(
            1,
            MAC,
            FavoriteKind::Image,
            CLIP_AUTO_DOWNLOAD_MAX_BYTES + 1,
            wall_ms() - MIN,
        )],
    )
    .unwrap();
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.action, DesktopClipAction::TooBig);
    assert_eq!(wanted_clips(&s), Vec::<u8>::new());
}

#[test]
fn a_phone_set_below_the_size_still_gets_the_computers_newest_clip() {
    // Case: an iPhone set to 5 MB receives a 50 MB image from the Mac (newest computer clip)
    // and a 50 MB image from my Android phone.
    // Expected: auto-download skips both; the newest-clip feature (its own rule, up to
    // 200 MB) then wants the Mac one only.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    set(&s, |st| st.phone_auto_download_mb = 5);
    let now = wall_ms();
    s.receive_clips(
        &MAC,
        &[
            sized(1, MAC, FavoriteKind::Image, 50 * MB, now - MIN),
            sized(2, PIXEL, FavoriteKind::Image, 50 * MB, now - 2 * MIN),
        ],
    )
    .unwrap();
    assert_eq!(wanted_clips(&s), Vec::<u8>::new());
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.action, DesktopClipAction::Downloading);
    assert_eq!(wanted_clips(&s), vec![1]);
}

// ------------------------------------------------------------------ History retention

fn clip_at(s: &Store, text: &str, at: u64) -> RecordId {
    s.record_clip(NewClip {
        content: ClipContent::Text(text.into()),
        source_app: None,
        copied_at_ms: Some(at),
    })
    .unwrap()
    .unwrap()
}

#[test]
fn history_keeps_one_day_by_default() {
    // Case: default settings; clips copied 23 h 59 min and 24 h 1 min before `now`, a pinned
    // one 3 days old, and one 2 days old that was saved as a favorite; maintenance at `now`.
    // Expected: retention is 1 day; the 23:59 clip and the pinned one stay; the 24:01 clip and
    // the favorited clip's History row are purged; the favorite is untouched (live, same text).
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    assert_eq!(s.settings().unwrap().history_retention_days, 1);
    assert_eq!(s.history_policy().unwrap().retention_days, 1);
    let now = wall_ms();
    let kept = clip_at(&s, "kept", now - 23 * HOUR - 59 * MIN);
    let gone = clip_at(&s, "gone", now - 24 * HOUR - MIN);
    let pinned = clip_at(&s, "pinned", now - 72 * HOUR);
    s.history().set_pinned(&pinned, true).unwrap();
    let saved = clip_at(&s, "saved as favorite", now - 48 * HOUR);
    let fav = s.favorite_from_history(&saved, None).unwrap().favorite_id;
    let rep = s.run_maintenance(Some(now)).unwrap();
    assert_eq!(rep.history.clips_removed, 2);
    assert!(s.history().get(&kept).is_ok());
    assert!(s.history().get(&pinned).is_ok());
    assert!(s.history().get(&gone).is_err());
    assert!(s.history().get(&saved).is_err());
    let f = s.favorite(&fav).unwrap();
    assert_eq!(f.body.as_deref(), Some("saved as favorite"));
    assert!(s.favorite_record(&fav).unwrap().unwrap().is_live());
}

#[test]
fn one_day_purge_leaves_favorite_files_alone() {
    // Case: a screenshot (image with no file) copied 2 days ago is saved as a favorite, then
    // maintenance runs with the 1-day default.
    // Expected: the clip and its History cache copy are removed; the favorite's own file is
    // still here and the favorite is live.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    let png = b"\x89PNG fake screenshot".to_vec();
    let id = s
        .record_clip(NewClip {
            content: ClipContent::Image {
                bytes: png.clone(),
                mime: "image/png".into(),
            },
            source_app: None,
            copied_at_ms: Some(now - 48 * HOUR),
        })
        .unwrap()
        .unwrap();
    let fav = s.favorite_from_history(&id, None).unwrap().favorite_id;
    s.run_maintenance(Some(now)).unwrap();
    assert!(s.history().get(&id).is_err());
    assert!(s.paths().asset(&sha(&png)).is_file());
    assert!(s.favorite_record(&fav).unwrap().unwrap().is_live());
}

#[test]
fn retention_edges_through_the_policy() {
    // Case: HistoryPolicy with 1 day applied at `now` to clips exactly 24 h old, 24 h + 1 ms
    // and 24 h − 1 ms old.
    // Expected: exactly-24 h and 24 h − 1 ms stay (purge is "older than"), 24 h + 1 ms goes.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    let now = wall_ms();
    let day = 24 * HOUR;
    let exact = clip_at(&s, "exact", now - day);
    let over = clip_at(&s, "over", now - day - 1);
    let under = clip_at(&s, "under", now - day + 1);
    let p = HistoryPolicy {
        retention_days: 1,
        ..HistoryPolicy::default()
    };
    assert_eq!(s.history().cleanup(&p, now).unwrap().clips_removed, 1);
    assert!(s.history().get(&exact).is_ok());
    assert!(s.history().get(&under).is_ok());
    assert!(s.history().get(&over).is_err());
}

// ------------------------------------------------------------------ settings upgrade

#[test]
fn an_install_that_stored_old_values_keeps_them() {
    // Case: an install from before 1.2.1 saved its settings once, so every key is stored,
    // including retention 30 and auto-download 20 (indistinguishable from a choice); then the
    // user changes only "Keep downloaded files".
    // Expected: retention stays 30 and auto-download stays 20 (stored values win over the new
    // defaults), before and after the change; clip offers follow the stored 20 MB.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    s.set_setting("history.retention_days", &json!(30)).unwrap();
    s.set_setting("phone_auto_download_mb", &json!(20)).unwrap();
    assert_eq!(s.settings().unwrap().history_retention_days, 30);
    assert_eq!(s.settings().unwrap().phone_auto_download_mb, 20);
    set(&s, |st| st.clip_file_minutes = 60);
    let st = s.settings().unwrap();
    assert_eq!(
        (
            st.history_retention_days,
            st.phone_auto_download_mb,
            st.clip_file_minutes
        ),
        (30, 20, 60)
    );
    let now = wall_ms();
    s.receive_clips(
        &MAC,
        &[
            sized(1, MAC, FavoriteKind::Image, 20 * MB, now - MIN),
            sized(2, MAC, FavoriteKind::Image, 20 * MB + 1, now - MIN),
        ],
    )
    .unwrap();
    assert_eq!(wanted_clips(&s), vec![1]);
}

#[test]
fn an_install_that_never_stored_them_gets_the_new_defaults() {
    // Case: an install whose settings table has no retention or auto-download key (the user
    // never saved settings, or saved them only with this release).
    // Expected: retention 1 day and auto-download Always.
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    s.set_setting("history.enabled", &json!(true)).unwrap();
    let st = s.settings().unwrap();
    assert_eq!(st.history_retention_days, 1);
    assert_eq!(st.phone_auto_download_mb, -1);
}

#[test]
fn saving_settings_stores_only_what_changed() {
    // Case: on a new install the app saves the settings it shows with one toggle changed;
    // then saves the defaults back; then the user picks 30 days explicitly; then 1 day again.
    // Expected: only the changed key is stored (retention and auto-download stay unstored, so
    // they keep following the defaults); saving the defaults back writes the toggle's value;
    // an explicit 30 is stored and kept; picking 1 again stores 1 (a choice now).
    let dir = tempfile::tempdir().unwrap();
    let s = iphone(dir.path());
    set(&s, |st| st.sent_to_clipboard = false);
    assert_eq!(s.get_setting("sent.clipboard").unwrap(), Some(json!(false)));
    for key in [
        "history.retention_days",
        "phone_auto_download_mb",
        "history.enabled",
        "clips.sync",
        "clips.file_minutes",
    ] {
        assert_eq!(s.get_setting(key).unwrap(), None, "{key}");
    }
    s.update_settings(&Settings::default()).unwrap();
    assert_eq!(s.get_setting("sent.clipboard").unwrap(), Some(json!(true)));
    assert_eq!(s.get_setting("history.retention_days").unwrap(), None);
    set(&s, |st| st.history_retention_days = 30);
    assert_eq!(
        s.get_setting("history.retention_days").unwrap(),
        Some(json!(30))
    );
    assert_eq!(s.settings().unwrap().history_retention_days, 30);
    set(&s, |st| st.history_retention_days = 1);
    assert_eq!(
        s.get_setting("history.retention_days").unwrap(),
        Some(json!(1))
    );
    // Saving unchanged settings writes nothing new.
    let before = s.get_setting("phone_auto_download_mb").unwrap();
    s.update_settings(&s.settings().unwrap()).unwrap();
    assert_eq!(s.get_setting("phone_auto_download_mb").unwrap(), before);
}
