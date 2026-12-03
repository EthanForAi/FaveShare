//! "Copied on my computer → on my phone's clipboard when I open FaveShare"
//! (`lp_store::desktop_clip`) through a real store: desktops come from My devices, settings
//! switch it off, files download through the Download path, the 200 MB cap, applied ids are
//! remembered across a restart.

mod common;

use common::*;
use lp_model::ids::Key32;
use lp_model::{
    wall_ms, ClipOffer, ClipSource, DeviceId, DeviceKind, FavoriteKind, Hlc, MemberEntry, MemberOp,
    RecordId, SyncStore,
};
use lp_store::{
    ClipContent, DesktopClipAction, NewClip, Profile, Settings, Store, DESKTOP_CLIP_APPLIED_KEEP,
    DESKTOP_CLIP_AUTO_MAX_BYTES,
};

const MIN: u64 = 60_000;
const MAC: DeviceId = DeviceId([7; 16]);
const PC: DeviceId = DeviceId([8; 16]);
const ANDROID: DeviceId = DeviceId([9; 16]);

fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}

fn add(s: &Store, device: DeviceId, kind: DeviceKind, name: &str) {
    s.append_members(&[MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Add {
            device,
            name: name.into(),
            kind,
            sign_pub: Key32([1; 32]),
            dh_pub: Key32([2; 32]),
            person: None,
        },
        author: s.device_id(),
        hlc: Hlc::new(1000, 0),
        sig: vec![0; 64],
    }])
    .unwrap();
}

/// A phone store with a Mac, a Windows PC and an Android phone in My devices.
fn phone(dir: &std::path::Path) -> Store {
    let (s, _) = open_with(dir, "iPhone", Profile::Phone);
    add(&s, MAC, DeviceKind::Mac, "MacBook");
    add(&s, PC, DeviceKind::Windows, "PC");
    add(&s, ANDROID, DeviceKind::Android, "Pixel");
    s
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

fn file(id: u8, origin: DeviceId, kind: FavoriteKind, bytes: &[u8], at: u64) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind,
        text: None,
        file_name: Some("movie".into()),
        mime: Some("video/mp4".into()),
        size: Some(bytes.len() as u64),
        hash: Some(sha(bytes)),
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

fn pick_id(s: &Store) -> Option<RecordId> {
    s.desktop_clip_for_clipboard().unwrap().map(|p| p.clip.id)
}

#[test]
fn desktops_are_my_macs_and_pcs_only() {
    // Case: My devices holds a Mac, a PC, an Android phone; then the PC is removed.
    // Expected: {MAC, PC}, then {MAC}.
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    let d = s.my_desktop_devices().unwrap();
    assert_eq!(d, [MAC, PC].into_iter().collect());
    s.append_members(&[MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Remove { device: PC },
        author: s.device_id(),
        hlc: Hlc::new(2000, 0),
        sig: vec![0; 64],
    }])
    .unwrap();
    assert_eq!(s.my_desktop_devices().unwrap(), [MAC].into_iter().collect());
}

#[test]
fn text_from_the_mac_is_picked_as_text_with_the_device_name_and_only_once() {
    // Case: the Mac offered text 1 minute ago; pick; mark applied; pick again.
    // Expected: first pick = clip 1, action Text, from MAC; after marking: None.
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    s.receive_clips(&MAC, &[text(1, MAC, wall_ms() - MIN)])
        .unwrap();
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.clip.id, rid(1));
    assert_eq!(p.clip.text, "text 1");
    assert_eq!(p.clip.from_device, Some(MAC));
    assert_eq!(p.action, DesktopClipAction::Text);
    assert_eq!(s.device_display_name(&MAC), "MacBook");
    s.mark_desktop_clip_applied(&rid(1)).unwrap();
    assert_eq!(pick_id(&s), None);
}

#[test]
fn applied_ids_survive_a_restart_and_are_capped() {
    // Case: mark clip 1 applied, reopen the store; then mark 205 more ids.
    // Expected: after reopening clip 1 is still not picked; the list keeps the newest 200,
    //           in order, so the first 6 marked fall out and the last one is last.
    let dir = tempfile::tempdir().unwrap();
    {
        let s = phone(dir.path());
        s.receive_clips(&MAC, &[text(1, MAC, wall_ms() - MIN)])
            .unwrap();
        s.mark_desktop_clip_applied(&rid(1)).unwrap();
    }
    let (s, _) = open_with(dir.path(), "iPhone", Profile::Phone);
    assert_eq!(pick_id(&s), None);
    for n in 0..205u32 {
        let mut b = [0u8; 16];
        b[..4].copy_from_slice(&n.to_be_bytes());
        s.mark_desktop_clip_applied(&RecordId(b)).unwrap();
    }
    let ids = s.desktop_clips_applied().unwrap();
    assert_eq!(ids.len(), DESKTOP_CLIP_APPLIED_KEEP);
    assert_eq!(&ids[0].0[..4], &5u32.to_be_bytes());
    assert_eq!(&ids[199].0[..4], &204u32.to_be_bytes());
    // Marking an id again moves it to the end without a duplicate.
    s.mark_desktop_clip_applied(&ids[0]).unwrap();
    let again = s.desktop_clips_applied().unwrap();
    assert_eq!(again.len(), 200);
    assert_eq!(again[199], ids[0]);
}

#[test]
fn settings_switch_it_off() {
    // Case: a fresh Mac text clip with (a) the new setting off, (b) clipboard sharing off,
    //       (c) History off, (d) all back on.
    // Expected: (a) None, (b) None, (c) None, (d) clip 1. Default of the setting: on.
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    assert!(Settings::default().desktop_clip_to_clipboard);
    s.receive_clips(&MAC, &[text(1, MAC, wall_ms() - MIN)])
        .unwrap();
    set(&s, |x| x.desktop_clip_to_clipboard = false);
    assert_eq!(pick_id(&s), None);
    set(&s, |x| {
        x.desktop_clip_to_clipboard = true;
        x.clipboard_sync = false;
    });
    assert_eq!(pick_id(&s), None);
    set(&s, |x| {
        x.clipboard_sync = true;
        x.history_enabled = false;
    });
    assert_eq!(pick_id(&s), None);
    set(&s, |x| x.history_enabled = true);
    assert_eq!(pick_id(&s), Some(rid(1)));
}

#[test]
fn a_desktop_device_never_picks() {
    // Case: the same Mac text clip received on a Mac store (with the Mac's PC in My devices).
    // Expected: None (the feature runs on phones only).
    let dir = tempfile::tempdir().unwrap();
    let (s, _) = open_with(dir.path(), "Mac", Profile::Desktop);
    add(&s, PC, DeviceKind::Windows, "PC");
    s.receive_clips(&PC, &[text(1, PC, wall_ms() - MIN)])
        .unwrap();
    assert_eq!(pick_id(&s), None);
}

#[test]
fn origin_rules_through_the_store() {
    // Case: text from the Android phone only. Expected: None.
    // Case: then a Mac clip older than a phone copy. Expected: None (phone's copy wins).
    // Case: then a PC clip newer than everything. Expected: the PC clip.
    // Case: then a device not in My devices (never a desktop of mine). Expected: still PC.
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    let now = wall_ms();
    s.receive_clips(&ANDROID, &[text(1, ANDROID, now - MIN)])
        .unwrap();
    assert_eq!(pick_id(&s), None);
    s.receive_clips(&MAC, &[text(2, MAC, now - 5 * MIN)])
        .unwrap();
    s.record_clip(NewClip {
        content: ClipContent::Text("on the phone".into()),
        source_app: None,
        copied_at_ms: Some(now - 3 * MIN),
    })
    .unwrap();
    assert_eq!(pick_id(&s), None);
    s.receive_clips(&PC, &[text(3, PC, now - 2 * MIN)]).unwrap();
    assert_eq!(pick_id(&s), Some(rid(3)));
    let stranger = DeviceId([0x55; 16]);
    s.receive_clips(&stranger, &[text(4, stranger, now - MIN)])
        .unwrap();
    assert_eq!(pick_id(&s), Some(rid(3)));
}

#[test]
fn the_window_follows_the_setting() {
    // Case: a Mac clip copied 6 minutes ago; window 5 minutes, then 10 minutes.
    // Expected: None, then the clip. (Text stays in History 24 h; only the window decides.)
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    s.receive_clips(&MAC, &[text(1, MAC, wall_ms() - 6 * MIN)])
        .unwrap();
    set(&s, |x| x.clip_file_minutes = 5);
    assert_eq!(pick_id(&s), None);
    set(&s, |x| x.clip_file_minutes = 10);
    assert_eq!(pick_id(&s), Some(rid(1)));
}

#[test]
fn a_file_downloads_through_the_download_path_then_is_ready_under_its_name() {
    // Case: a 9-byte video offered by the PC; pick; pick again; the bytes arrive; pick.
    // Expected: 1st Downloading and the clip is now wanted (want = true, in wanted());
    //           2nd Downloading again (no error, still one wanted entry);
    //           3rd Ready(path) whose file name is "movie.mp4" holding the bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    let bytes = b"mp4 bytes";
    s.receive_clips(
        &PC,
        &[file(1, PC, FavoriteKind::Video, bytes, wall_ms() - MIN)],
    )
    .unwrap();
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.action, DesktopClipAction::Downloading);
    assert!(s.history().get(&rid(1)).unwrap().want);
    assert_eq!(lp_model::AssetStore::wanted(&s).unwrap().len(), 1);
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.action, DesktopClipAction::Downloading);
    assert_eq!(lp_model::AssetStore::wanted(&s).unwrap().len(), 1);
    download(&s, bytes);
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    let DesktopClipAction::Ready(path) = p.action else {
        panic!("expected Ready, got {:?}", p.action)
    };
    assert_eq!(path.file_name().unwrap(), "movie.mp4");
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

#[test]
fn files_over_200_mb_are_not_downloaded_automatically() {
    // Case: an image offer claiming DESKTOP_CLIP_AUTO_MAX_BYTES + 1 bytes; then one of exactly
    //       DESKTOP_CLIP_AUTO_MAX_BYTES.
    // Expected: the first is TooBig and nothing becomes wanted; the second (newer) is
    //           Downloading (the limit itself is allowed).
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    let now = wall_ms();
    let big = ClipOffer {
        size: Some(DESKTOP_CLIP_AUTO_MAX_BYTES + 1),
        ..file(1, MAC, FavoriteKind::Image, b"big", now - 2 * MIN)
    };
    s.receive_clips(&MAC, &[big]).unwrap();
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.action, DesktopClipAction::TooBig);
    assert!(!s.history().get(&rid(1)).unwrap().want);
    assert!(lp_model::AssetStore::wanted(&s).unwrap().is_empty());
    let edge = ClipOffer {
        size: Some(DESKTOP_CLIP_AUTO_MAX_BYTES),
        ..file(2, MAC, FavoriteKind::Image, b"edge", now - MIN)
    };
    s.receive_clips(&MAC, &[edge]).unwrap();
    let p = s.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.clip.id, rid(2));
    assert_eq!(p.action, DesktopClipAction::Downloading);
}

#[test]
fn a_send_to_item_after_the_copy_wins() {
    // Case: a Mac text clip 2 minutes old, then the Mac sends a note here ("Send to …").
    // Expected: None (the sent note is already on the clipboard and is newer).
    let dir = tempfile::tempdir().unwrap();
    let s = phone(dir.path());
    s.receive_clips(&MAC, &[text(1, MAC, wall_ms() - 2 * MIN)])
        .unwrap();
    assert_eq!(pick_id(&s), Some(rid(1)));
    s.add_sent_text(&MAC, FavoriteKind::Text, "sent note")
        .unwrap()
        .unwrap();
    assert_eq!(pick_id(&s), None);
}
