//! "Copied on my phone → on my computer's clipboard" (`lp_store::phone_clip`) through a real
//! store: phones come from My devices (never a teammate's), settings switch it off, it is taken
//! once (remembered across a restart, shared with the computer → phone list), the window covers
//! a computer that was asleep, a later computer copy or Send to wins, removal from History, and
//! how it sits with automatic downloads and the computer → phone feature.

mod common;

use common::*;
use lp_model::ids::Key32;
use lp_model::People;
use lp_model::{
    wall_ms, ClipOffer, ClipSource, DeviceId, DeviceKind, FavoriteKind, Hlc, MemberEntry, MemberOp, RecordId,
    SyncStore,
};
use lp_store::{ClipContent, NewClip, Profile, Settings, Store, StoreOptions};
use std::collections::BTreeMap;
use std::sync::Arc;

const MIN: u64 = 60_000;
const IPHONE: DeviceId = DeviceId([7; 16]);
const PIXEL: DeviceId = DeviceId([8; 16]);
const PC: DeviceId = DeviceId([9; 16]);
const TEAMMATE_PHONE: DeviceId = DeviceId([10; 16]);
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

fn people(s: &Store) {
    let me = s.device_id();
    s.set_people_source(Arc::new(move |_log, _shared, _me| {
        People::new(
            BTreeMap::from([
                (me, me),
                (IPHONE, me),
                (PIXEL, me),
                (PC, me),
                (TEAMMATE_PHONE, TEAMMATE_PHONE),
            ]),
            BTreeMap::new(),
            me,
        )
    }));
}

/// A store of `kind` with my iPhone, Android phone and Windows PC in My devices, and a
/// teammate's phone (another person).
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
    member(&s, s.device_id(), kind, Some(s.device_id()));
    for (d, k) in [
        (IPHONE, DeviceKind::Iphone),
        (PIXEL, DeviceKind::Android),
        (PC, DeviceKind::Windows),
    ] {
        if d != s.device_id() {
            member(&s, d, k, None);
        }
    }
    member(&s, TEAMMATE_PHONE, DeviceKind::Iphone, Some(TEAMMATE_PHONE));
    people(&s);
    s
}

fn mac(dir: &std::path::Path) -> Store {
    device(dir, DeviceKind::Mac)
}

fn offer(id: u8, kind: FavoriteKind, origin: DeviceId, at: u64) -> ClipOffer {
    let textual = kind.is_textual();
    ClipOffer {
        id: rid(id),
        kind,
        text: textual.then(|| format!("text {id}")),
        file_name: (!textual).then(|| "photo.png".to_string()),
        mime: (!textual).then(|| "image/png".to_string()),
        size: Some(if textual { 6 } else { 3 }),
        hash: (!textual).then(|| sha(b"png")),
        copied_at_ms: at,
        origin,
        thumb: None,
    }
}

fn text(id: u8, origin: DeviceId, at: u64) -> ClipOffer {
    offer(id, FavoriteKind::Text, origin, at)
}

fn set(s: &Store, f: impl FnOnce(&mut Settings)) {
    let mut st = s.settings().unwrap();
    f(&mut st);
    s.update_settings(&st).unwrap();
}

fn take(s: &Store) -> Option<RecordId> {
    s.take_phone_clip_for_clipboard(None).unwrap().map(|c| c.id)
}

fn copy_here(s: &Store, what: &str, at: u64) {
    s.record_clip(NewClip {
        content: ClipContent::Text(what.into()),
        source_app: None,
        copied_at_ms: Some(at),
    })
    .unwrap();
}

#[test]
fn phones_are_my_iphones_and_androids_only() {
    // Case: a Mac with my iPhone, my Android phone, my PC and a teammate's phone.
    // Expected: {IPHONE, PIXEL}; the PC and the teammate's phone are not phones of mine.
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    assert_eq!(
        s.my_phone_devices().unwrap(),
        [IPHONE, PIXEL].into_iter().collect()
    );
}

#[test]
fn phone_text_link_and_code_are_taken_once_with_the_text_and_origin() {
    for (n, kind) in [
        (1u8, FavoriteKind::Text),
        (2, FavoriteKind::Link),
        (3, FavoriteKind::Code),
    ] {
        // Case: a Mac receives a `kind` clip copied on my iPhone 1 minute ago; take; take again.
        // Expected: first take = that clip with text "text n", kind and origin IPHONE;
        //           second take = None (remembered as applied).
        let dir = tempfile::tempdir().unwrap();
        let s = mac(dir.path());
        s.receive_clips(&IPHONE, &[offer(n, kind, IPHONE, wall_ms() - MIN)])
            .unwrap();
        let c = s.take_phone_clip_for_clipboard(None).unwrap().unwrap();
        assert_eq!(c.id, rid(n));
        assert_eq!(c.kind, kind);
        assert_eq!(c.text, format!("text {n}"));
        assert_eq!(c.from_device, Some(IPHONE));
        assert_eq!(s.desktop_clips_applied().unwrap(), vec![rid(n)]);
        assert_eq!(take(&s), None);
    }
}

#[test]
fn windows_takes_android_text_too() {
    // Case: a Windows PC receives text copied on my Android phone.
    // Expected: taken.
    let dir = tempfile::tempdir().unwrap();
    let s = device(dir.path(), DeviceKind::Windows);
    s.receive_clips(&PIXEL, &[text(1, PIXEL, wall_ms() - MIN)])
        .unwrap();
    assert_eq!(take(&s), Some(rid(1)));
}

#[test]
fn a_phone_image_is_not_taken_and_blocks_older_text() {
    // Case: iPhone text 2 min ago, then an iPhone image 1 min ago.
    // Expected: None (images stay in History; never the older text). The image is still
    //           downloaded automatically (wanted), as before this feature.
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    let now = wall_ms();
    s.receive_clips(
        &IPHONE,
        &[
            text(1, IPHONE, now - 2 * MIN),
            offer(2, FavoriteKind::Image, IPHONE, now - MIN),
        ],
    )
    .unwrap();
    assert_eq!(take(&s), None);
    assert!(s.history().get(&rid(2)).unwrap().want);
    assert!(s.desktop_clips_applied().unwrap().is_empty());
}

#[test]
fn phones_and_computers_never_take_on_a_phone() {
    // Case: an iPhone store receives text copied on my Android phone.
    // Expected: None (phones run the computer → phone feature, not this one).
    let dir = tempfile::tempdir().unwrap();
    let s = device(dir.path(), DeviceKind::Iphone);
    s.receive_clips(&PIXEL, &[text(1, PIXEL, wall_ms() - MIN)])
        .unwrap();
    assert_eq!(take(&s), None);
}

#[test]
fn settings_switch_it_off() {
    // Case: a fresh iPhone text with (a) the setting off, (b) clipboard sharing off,
    //       (c) History off, (d) all back on.
    // Expected: (a)(b)(c) None and nothing remembered; (d) clip 1. The setting defaults on.
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    assert!(Settings::default().desktop_clip_to_clipboard);
    assert!(s.settings().unwrap().desktop_clip_to_clipboard);
    s.receive_clips(&IPHONE, &[text(1, IPHONE, wall_ms() - MIN)])
        .unwrap();
    set(&s, |x| x.desktop_clip_to_clipboard = false);
    assert_eq!(take(&s), None);
    set(&s, |x| {
        x.desktop_clip_to_clipboard = true;
        x.clipboard_sync = false;
    });
    assert_eq!(take(&s), None);
    set(&s, |x| {
        x.clipboard_sync = true;
        x.history_enabled = false;
    });
    assert_eq!(take(&s), None);
    assert!(s.desktop_clips_applied().unwrap().is_empty());
    set(&s, |x| x.history_enabled = true);
    assert_eq!(take(&s), Some(rid(1)));
}

#[test]
fn teammates_strangers_and_my_other_computer_never() {
    // Case: text from a teammate's phone. Expected: None.
    // Case: text from a device not in the group. Expected: None.
    // Case: text from my PC (a computer). Expected: None.
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    let now = wall_ms();
    s.receive_clips(&IPHONE, &[text(1, TEAMMATE_PHONE, now - 3 * MIN)])
        .unwrap();
    assert_eq!(take(&s), None);
    s.receive_clips(&IPHONE, &[text(2, STRANGER, now - 2 * MIN)])
        .unwrap();
    assert_eq!(take(&s), None);
    s.receive_clips(&PC, &[text(3, PC, now - MIN)]).unwrap();
    assert_eq!(take(&s), None);
    assert!(s.desktop_clips_applied().unwrap().is_empty());
}

#[test]
fn a_removed_phone_no_longer_counts() {
    // Case: my Android phone is removed from the group, then text that started on it arrives.
    // Expected: None.
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    s.append_members(&[MemberEntry {
        id: RecordId::new(),
        op: MemberOp::Remove { device: PIXEL },
        author: s.device_id(),
        hlc: Hlc::new(2000, 0),
        sig: vec![0; 64],
    }])
    .unwrap();
    s.receive_clips(&IPHONE, &[text(1, PIXEL, wall_ms() - MIN)])
        .unwrap();
    assert_eq!(take(&s), None);
}

#[test]
fn newest_wins_between_phones_and_a_later_computer_copy_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    let now = wall_ms();
    // Case: iPhone text 5 min ago, Android text 4 min ago arrive together.
    // Expected: the Android text (2); the iPhone one is never applied afterwards.
    s.receive_clips(&IPHONE, &[text(1, IPHONE, now - 5 * MIN)])
        .unwrap();
    s.receive_clips(&PIXEL, &[text(2, PIXEL, now - 4 * MIN)])
        .unwrap();
    assert_eq!(take(&s), Some(rid(2)));
    assert_eq!(take(&s), None);
    // Case: then copied on this Mac (3 min ago), then an iPhone copy made before it arrives
    // late (offline phone, copied 3.5 min ago). Expected: None (the Mac copy is newer).
    copy_here(&s, "on the mac", now - 3 * MIN);
    s.receive_clips(&IPHONE, &[text(3, IPHONE, now - 3 * MIN - MIN / 2)])
        .unwrap();
    assert_eq!(take(&s), None);
    // Case: then an iPhone copy made after the Mac copy (2 min ago). Expected: taken.
    s.receive_clips(&IPHONE, &[text(4, IPHONE, now - 2 * MIN)])
        .unwrap();
    assert_eq!(take(&s), Some(rid(4)));
    // Case: the clipboard changed here 30 s ago without History recording it (a password
    // manager), then an iPhone copy from 1 min ago arrives. Expected: None.
    s.receive_clips(&IPHONE, &[text(5, IPHONE, now - MIN)])
        .unwrap();
    assert_eq!(
        s.take_phone_clip_for_clipboard(Some(now - MIN / 2))
            .unwrap()
            .map(|c| c.id),
        None
    );
    // Case: the same clip, with that change noticed before the copy instead. Expected: taken.
    assert_eq!(
        s.take_phone_clip_for_clipboard(Some(now - 2 * MIN))
            .unwrap()
            .map(|c| c.id),
        Some(rid(5))
    );
}

#[test]
fn asleep_or_offline_then_reconnect_within_and_after_the_window() {
    // Case: an iPhone copy made at T arrives at a Mac that was asleep; the Mac asks at
    //       T + 29 min (window 30 min). Expected: taken.
    // Case: another made at T arrives, the Mac asks at T + 31 min. Expected: None, and it is
    //       not remembered (nothing was applied).
    // Case: the window set to 60 minutes, asked at T + 31 min. Expected: taken.
    let now = wall_ms();
    let t = now - 20 * MIN;
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    s.receive_clips(&IPHONE, &[text(1, IPHONE, t)]).unwrap();
    assert_eq!(
        s.take_phone_clip_for_clipboard_at(t + 29 * MIN, None)
            .unwrap()
            .map(|c| c.id),
        Some(rid(1))
    );
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    s.receive_clips(&IPHONE, &[text(2, IPHONE, t)]).unwrap();
    assert_eq!(
        s.take_phone_clip_for_clipboard_at(t + 31 * MIN, None)
            .unwrap(),
        None
    );
    assert!(s.desktop_clips_applied().unwrap().is_empty());
    set(&s, |x| x.clip_file_minutes = 60);
    assert_eq!(
        s.take_phone_clip_for_clipboard_at(t + 31 * MIN, None)
            .unwrap()
            .map(|c| c.id),
        Some(rid(2))
    );
}

#[test]
fn send_to_after_the_copy_wins_and_sent_text_is_never_taken() {
    // Case: iPhone copy 2 min ago, then the iPhone sends a note here ("Send to …").
    // Expected: None (Send to already put the note on the clipboard; it is newer).
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    s.receive_clips(&IPHONE, &[text(1, IPHONE, wall_ms() - 2 * MIN)])
        .unwrap();
    s.add_sent_text(&IPHONE, FavoriteKind::Text, "sent note")
        .unwrap()
        .unwrap();
    assert_eq!(take(&s), None);
    // Case: after that, a new iPhone copy. Expected: taken (Send to doesn't block later copies).
    s.receive_clips(&IPHONE, &[text(2, IPHONE, wall_ms() + 1)])
        .unwrap();
    assert_eq!(take(&s), Some(rid(2)));
}

#[test]
fn removed_from_history_before_it_lands_is_never_taken_or_brought_back() {
    // Case: an iPhone text arrives, the user removes it from History, then the same offer is
    //       relayed again (through another device). Expected: None both times.
    let dir = tempfile::tempdir().unwrap();
    let s = mac(dir.path());
    let c = text(1, IPHONE, wall_ms() - MIN);
    s.receive_clips(&IPHONE, std::slice::from_ref(&c)).unwrap();
    s.remove_clips(&[rid(1)]).unwrap();
    assert_eq!(take(&s), None);
    s.receive_clips(&PC, &[c]).unwrap();
    assert_eq!(take(&s), None);
}

#[test]
fn taken_ids_survive_a_restart() {
    // Case: take the iPhone text, reopen the store (app restart), take again.
    // Expected: None after the restart.
    let dir = tempfile::tempdir().unwrap();
    {
        let s = mac(dir.path());
        s.receive_clips(&IPHONE, &[text(1, IPHONE, wall_ms() - MIN)])
            .unwrap();
        assert_eq!(take(&s), Some(rid(1)));
    }
    let (s, _) = open_with(dir.path(), "Mac", Profile::Desktop);
    people(&s);
    assert_eq!(take(&s), None);
}

#[test]
fn no_ping_pong_with_the_computer_to_phone_feature() {
    // The Mac writes the iPhone's text with its own-write marker, so History does not record
    // it and nothing goes back to the phone. On the iPhone, the computer → phone feature then
    // finds no new computer copy.
    // Case: iPhone store: text copied here (clip 1), offered to the Mac. Mac: takes it.
    //       Nothing new is recorded on the Mac, so the iPhone receives nothing back.
    // Expected: the Mac takes clip 1; the Mac's History holds only clip 1 (from the iPhone);
    //           the iPhone's desktop_clip_for_clipboard is None.
    let pd = tempfile::tempdir().unwrap();
    let phone = device(pd.path(), DeviceKind::Iphone);
    let md = tempfile::tempdir().unwrap();
    let mac = mac(md.path());
    let now = wall_ms();
    copy_here(&phone, "from my phone", now - MIN);
    let mine = phone.history().list("", 0, 10).unwrap();
    assert_eq!(mine.len(), 1);
    let o = ClipOffer {
        id: mine[0].id,
        kind: FavoriteKind::Text,
        text: Some("from my phone".into()),
        file_name: None,
        mime: None,
        size: Some(13),
        hash: None,
        copied_at_ms: mine[0].copied_at_ms,
        origin: IPHONE,
        thumb: None,
    };
    mac.receive_clips(&IPHONE, &[o]).unwrap();
    let taken = mac.take_phone_clip_for_clipboard(None).unwrap().unwrap();
    assert_eq!(taken.text, "from my phone");
    let mac_history = mac.history().list("", 0, 10).unwrap();
    assert_eq!(mac_history.len(), 1);
    assert_eq!(mac_history[0].from_device, Some(IPHONE));
    assert_eq!(phone.desktop_clip_for_clipboard().unwrap(), None);
    // Case: a later Mac copy (recorded) reaches the phone; the phone applies it; then the
    //       Mac is asked again. Expected: the phone picks the Mac copy; the Mac takes nothing
    //       (its own copy is the newest; the phone's write is not a new phone copy).
    copy_here(&mac, "from my mac", now);
    let m = mac
        .history()
        .list("", 0, 10)
        .unwrap()
        .into_iter()
        .find(|c| c.from_device.is_none())
        .unwrap();
    let mac_id = mac.device_id();
    member(&phone, mac_id, DeviceKind::Mac, None);
    let me = phone.device_id();
    phone.set_people_source(Arc::new(move |_log, _shared, _me| {
        People::new(
            BTreeMap::from([(me, me), (mac_id, me)]),
            BTreeMap::new(),
            me,
        )
    }));
    phone
        .receive_clips(
            &mac_id,
            &[ClipOffer {
                id: m.id,
                kind: FavoriteKind::Text,
                text: Some("from my mac".into()),
                file_name: None,
                mime: None,
                size: Some(11),
                hash: None,
                copied_at_ms: m.copied_at_ms,
                origin: mac_id,
                thumb: None,
            }],
        )
        .unwrap();
    let p = phone.desktop_clip_for_clipboard().unwrap().unwrap();
    assert_eq!(p.clip.text, "from my mac");
    assert_eq!(take(&mac), None);
}
