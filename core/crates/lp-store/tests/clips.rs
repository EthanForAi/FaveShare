//! Clipboard sharing between one person's devices (`lp_store::clips`): what is offered, what
//! is accepted, tap-to-download, serving a copied file from where it is, expiry of received
//! files, and that expiry never deletes a file a favorite uses or the original source file.
//!
//! The store compares clip times with the wall clock, so every time here is relative to
//! `wall_ms()` with margins of minutes (never exact wall-clock instants).

mod common;

use common::*;
use lp_model::clips::{CLIP_TEXT_OFFER_MS, CLIP_THUMB_MAX_BYTES};
use lp_model::{
    wall_ms, AssetPresence, AssetStore, ClipOffer, ClipSource, CoreError, CoreEvent, DeviceId,
    FavoriteKind, RecordId, WantedAsset,
};
use lp_store::{ClipContent, NewClip, Settings, Store};
use std::path::Path;

const MIN: u64 = 60_000;
const OTHER: DeviceId = DeviceId([7; 16]);

fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}

fn copy(s: &Store, content: ClipContent, at: u64) -> RecordId {
    s.record_clip(NewClip {
        content,
        source_app: None,
        copied_at_ms: Some(at),
    })
    .unwrap()
    .unwrap()
}

fn copy_file(s: &Store, path: &Path, at: u64) -> RecordId {
    copy(
        s,
        ClipContent::File {
            path: path.to_path_buf(),
            bookmark: None,
            name_only: false,
            byte_size: None,
        },
        at,
    )
}

fn text_offer(id: u8, origin: DeviceId, text: &str, at: u64) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::Text,
        text: Some(text.into()),
        file_name: None,
        mime: None,
        size: Some(text.len() as u64),
        hash: None,
        copied_at_ms: at,
        origin,
        thumb: None,
    }
}

fn file_offer(id: u8, bytes: &[u8], at: u64) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::File,
        text: None,
        file_name: Some("report.pdf".into()),
        mime: Some("application/pdf".into()),
        size: Some(bytes.len() as u64),
        hash: Some(sha(bytes)),
        copied_at_ms: at,
        origin: OTHER,
        thumb: None,
    }
}

fn set(s: &Store, f: impl FnOnce(&mut Settings)) {
    let mut st = s.settings().unwrap();
    f(&mut st);
    s.update_settings(&st).unwrap();
}

/// Opens a folder so its times can be changed. Windows opens a folder only with
/// FILE_FLAG_BACKUP_SEMANTICS and needs write access to set its times (`File::open` is refused).
fn open_dir_for_times(dir: &Path) -> std::fs::File {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
        std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
            .unwrap()
    }
    #[cfg(not(windows))]
    {
        std::fs::File::open(dir).unwrap()
    }
}

fn ids(offers: &[ClipOffer]) -> Vec<RecordId> {
    offers.iter().map(|o| o.id).collect()
}

// =====================================================================================
// offers
// =====================================================================================

#[test]
fn text_link_and_code_clips_are_offered_with_their_text() {
    // Case: Text, Link and Code clips copied here 2, 3 and 4 minutes ago.
    // Expected: three offers, newest first, each with exactly: the clip id, kind, text, size
    //           = UTF-8 length, no file name / MIME / hash / preview, the copy time and origin
    //           = this device.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let t = copy(&s, ClipContent::Text("héllo".into()), now - 4 * MIN);
    let l = copy(&s, ClipContent::Link("https://e.com".into()), now - 3 * MIN);
    let c = copy(&s, ClipContent::Code("x = 1".into()), now - 2 * MIN);
    let want = |id, kind, text: &str, at| ClipOffer {
        id,
        kind,
        text: Some(text.into()),
        file_name: None,
        mime: None,
        size: Some(text.len() as u64),
        hash: None,
        copied_at_ms: at,
        origin: s.device_id(),
        thumb: None,
    };
    assert_eq!(
        s.clip_offers().unwrap(),
        vec![
            want(c, FavoriteKind::Code, "x = 1", now - 2 * MIN),
            want(l, FavoriteKind::Link, "https://e.com", now - 3 * MIN),
            want(t, FavoriteKind::Text, "héllo", now - 4 * MIN),
        ]
    );
}

#[test]
fn text_is_offered_for_24_hours_and_files_for_the_file_window() {
    // Case: texts copied 24 h − 1 min and 24 h + 1 min ago; files copied 29 and 31 minutes
    //       ago (default window 30 minutes); then the window is set to 60 minutes.
    // Expected: offered: the 24 h − 1 min text and the 29-minute file; after the change also
    //           the 31-minute file.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let old_text = copy(
        &s,
        ClipContent::Text("old".into()),
        now - CLIP_TEXT_OFFER_MS - MIN,
    );
    let f31 = copy_file(&s, &write_file(src.path(), "a.pdf", b"aaa"), now - 31 * MIN);
    let f29 = copy_file(&s, &write_file(src.path(), "b.pdf", b"bbb"), now - 29 * MIN);
    let text = copy(
        &s,
        ClipContent::Text("new".into()),
        now - CLIP_TEXT_OFFER_MS + MIN,
    );
    let _ = old_text;
    // `text` was recorded last but copied earliest: offers are newest-copied first.
    assert_eq!(ids(&s.clip_offers().unwrap()), vec![f29, text]);
    set(&s, |st| st.clip_file_minutes = 60);
    assert_eq!(ids(&s.clip_offers().unwrap()), vec![f29, f31, text]);
}

#[test]
fn nothing_is_offered_or_accepted_with_sharing_or_history_off() {
    // Case: one text clip copied here; (a) clipboard_sync off; (b) History off (sharing on).
    // Expected: in both, clip_offers() is empty and receive_clips() returns 0 and stores
    //           nothing. With both on again the clip is offered.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let id = copy(&s, ClipContent::Text("mine".into()), now - MIN);
    for (label, sync, history) in [("sharing off", false, true), ("history off", true, false)] {
        set(&s, |st| {
            st.clipboard_sync = sync;
            st.history_enabled = history;
        });
        assert_eq!(s.clip_offers().unwrap(), vec![], "{label}");
        assert_eq!(
            s.receive_clips(&OTHER, &[text_offer(1, OTHER, "theirs", now)])
                .unwrap(),
            0,
            "{label}"
        );
        assert_eq!(s.history().count().unwrap(), 1, "{label}");
    }
    set(&s, |st| {
        st.clipboard_sync = true;
        st.history_enabled = true;
    });
    assert_eq!(ids(&s.clip_offers().unwrap()), vec![id]);
}

#[test]
fn a_copied_file_is_hashed_once_and_rehashed_when_its_size_changes() {
    // Case: a file "r.pdf" (3 bytes) copied here; offered; offered again; the file grows to
    //       5 bytes; offered again.
    // Expected: offer 1 and 2: kind from the extension (File), file_name "r.pdf", MIME
    //           application/pdf, size 3, hash = SHA-256 of the 3 bytes, no text; the clip now
    //           stores that hash. Offer 3: size 5 and the hash of the 5 bytes. The source file
    //           is never modified.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "r.pdf", b"abc");
    let id = copy_file(&s, &p, wall_ms() - MIN);
    assert_eq!(s.history().get(&id).unwrap().asset_hash, None);
    for _ in 0..2 {
        let o = s.clip_offers().unwrap();
        assert_eq!(o.len(), 1);
        let o = &o[0];
        assert_eq!(
            (
                o.kind,
                o.file_name.as_deref(),
                o.mime.as_deref(),
                o.size,
                o.hash,
                o.text.clone()
            ),
            (
                FavoriteKind::File,
                Some("r.pdf"),
                Some("application/pdf"),
                Some(3),
                Some(sha(b"abc")),
                None
            )
        );
        assert_eq!(s.history().get(&id).unwrap().asset_hash, Some(sha(b"abc")));
    }
    std::fs::write(&p, b"abcde").unwrap();
    let o = &s.clip_offers().unwrap()[0];
    assert_eq!((o.size, o.hash), (Some(5), Some(sha(b"abcde"))));
    assert_eq!(std::fs::read(&p).unwrap(), b"abcde");
}

#[test]
fn files_that_cannot_be_offered_are_skipped() {
    // Case: file clips copied here whose file is gone, that are a directory, that were
    //       recorded by name only (App Store build), and one readable file.
    // Expected: only the readable file is offered.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let gone = write_file(src.path(), "gone.pdf", b"x");
    copy_file(&s, &gone, now - 5 * MIN);
    std::fs::remove_file(&gone).unwrap();
    let folder = src.path().join("folder");
    std::fs::create_dir(&folder).unwrap();
    copy_file(&s, &folder, now - 4 * MIN);
    copy(
        &s,
        ClipContent::File {
            path: src.path().join("name-only.pdf"),
            bookmark: None,
            name_only: true,
            byte_size: Some(10),
        },
        now - 3 * MIN,
    );
    let ok = copy_file(&s, &write_file(src.path(), "ok.pdf", b"ok"), now - 2 * MIN);
    assert_eq!(ids(&s.clip_offers().unwrap()), vec![ok]);
}

#[cfg(unix)]
#[test]
fn an_unreadable_copied_file_is_skipped_not_an_error() {
    // Case: a copied file that exists but cannot be read (mode 000), plus a text clip.
    // Expected: clip_offers() succeeds and offers only the text (an error here would
    //           withhold every clip from this person's other devices while the file is in
    //           the window).
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let p = write_file(src.path(), "locked.pdf", b"secret");
    copy_file(&s, &p, now - 2 * MIN);
    let t = copy(&s, ClipContent::Text("hi".into()), now - MIN);
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::File::open(&p).is_ok() {
        // Running as root: permissions are not enforced, nothing to test.
        return;
    }
    let r = s.clip_offers();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(ids(&r.unwrap()), vec![t]);
}

#[test]
fn an_image_is_offered_from_its_cached_copy_with_its_preview() {
    // Case: an image (100 bytes PNG) copied here; the app stores a 3-byte preview.
    // Expected: offer: kind Image, no file name (images have none), MIME image/png, size 100,
    //           hash of the bytes, preview = the 3 bytes. clip_thumbnail returns them.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = vec![5u8; 100];
    let id = copy(
        &s,
        ClipContent::Image {
            bytes: bytes.clone(),
            mime: "image/png".into(),
        },
        wall_ms() - MIN,
    );
    s.set_clip_thumbnail(&id, &[1, 2, 3]).unwrap();
    let o = &s.clip_offers().unwrap()[0];
    assert_eq!(
        (
            o.kind,
            o.file_name.clone(),
            o.mime.as_deref(),
            o.size,
            o.hash,
            o.thumb.clone()
        ),
        (
            FavoriteKind::Image,
            None,
            Some("image/png"),
            Some(100),
            Some(sha(&bytes)),
            Some(vec![1, 2, 3])
        )
    );
    assert_eq!(s.clip_thumbnail(&id).unwrap(), Some(vec![1, 2, 3]));
}

#[test]
fn previews_must_be_non_empty_and_at_most_the_limit() {
    // Case: set_clip_thumbnail with CLIP_THUMB_MAX_BYTES bytes, then with one byte more, then
    //       with 0 bytes.
    // Expected: the first is stored; the others fail with Invalid("preview too large") and
    //           leave the stored preview as it was.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = copy(&s, ClipContent::Text("t".into()), wall_ms());
    let max = vec![9u8; CLIP_THUMB_MAX_BYTES];
    s.set_clip_thumbnail(&id, &max).unwrap();
    for bad in [vec![9u8; CLIP_THUMB_MAX_BYTES + 1], vec![]] {
        assert_eq!(
            s.set_clip_thumbnail(&id, &bad),
            Err(CoreError::Invalid("preview too large".into())),
            "{} bytes",
            bad.len()
        );
    }
    assert_eq!(s.clip_thumbnail(&id).unwrap(), Some(max));
    assert_eq!(s.clip_thumbnail(&rid(0xee)).unwrap(), None);
}

#[test]
fn at_most_500_clips_are_offered() {
    // Case: 501 distinct text clips copied in the last hour.
    // Expected: exactly the 500 newest are offered.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let mut all = Vec::new();
    for i in 0..501u64 {
        all.push(copy(
            &s,
            ClipContent::Text(format!("clip {i}")),
            now - 3_600_000 + i * 1000,
        ));
    }
    let offered = ids(&s.clip_offers().unwrap());
    all.reverse();
    assert_eq!(offered, all[..500].to_vec());
}

// =====================================================================================
// receiving
// =====================================================================================

#[test]
fn received_text_lands_in_history_once_and_is_relayed_with_its_origin() {
    // Case: OTHER offers a text copied 1 minute ago; the same offer arrives again.
    // Expected: first call returns 1 and emits HistoryChanged; History lists it with its
    //           text and from_device = OTHER; the repeat returns 0 and emits nothing. This
    //           device then offers it on (to a third device) with origin OTHER.
    let dir = tempfile::tempdir().unwrap();
    let (s, events) = open_with(dir.path(), "Mac", lp_store::Profile::Desktop);
    let now = wall_ms();
    let o = text_offer(1, OTHER, "from my phone", now - MIN);
    events.take();
    assert_eq!(
        s.receive_clips(&OTHER, std::slice::from_ref(&o)).unwrap(),
        1
    );
    assert_eq!(events.take(), vec![CoreEvent::HistoryChanged]);
    let c = s.history().get(&rid(1)).unwrap();
    assert_eq!(
        (c.text.as_str(), c.kind, c.from_device, c.copied_at_ms),
        ("from my phone", FavoriteKind::Text, Some(OTHER), now - MIN)
    );
    assert_eq!(
        s.receive_clips(&OTHER, std::slice::from_ref(&o)).unwrap(),
        0
    );
    assert_eq!(events.take(), vec![]);
    assert_eq!(s.clip_offers().unwrap(), vec![o]);
}

#[test]
fn offers_that_are_stale_own_or_incomplete_are_not_stored() {
    // Each row: an offer, and whether it is stored.
    let now = wall_ms();
    let mine = DeviceId([0; 16]); // replaced by the store's own id below
    let rows: Vec<(&str, ClipOffer, bool)> = vec![
        ("text 1 min old", text_offer(1, OTHER, "a", now - MIN), true),
        (
            "text just under 24 h old",
            text_offer(2, OTHER, "b", now - CLIP_TEXT_OFFER_MS + MIN),
            true,
        ),
        (
            "text over 24 h old",
            text_offer(3, OTHER, "c", now - CLIP_TEXT_OFFER_MS - MIN),
            false,
        ),
        (
            "text kind without text",
            ClipOffer {
                text: None,
                ..text_offer(4, OTHER, "", now)
            },
            false,
        ),
        (
            "copied on this device",
            text_offer(5, mine, "d", now),
            false,
        ),
        ("file 29 min old", file_offer(6, b"f", now - 29 * MIN), true),
        (
            "file 31 min old",
            file_offer(7, b"g", now - 31 * MIN),
            false,
        ),
        (
            "file without hash",
            ClipOffer {
                hash: None,
                ..file_offer(8, b"h", now)
            },
            false,
        ),
    ];
    for (label, mut offer, stored) in rows {
        // Expected: stored rows return 1 and the clip is in History; the others return 0.
        let dir = tempfile::tempdir().unwrap();
        let s = open(dir.path());
        if offer.origin == mine {
            offer.origin = s.device_id();
        }
        let n = s.receive_clips(&OTHER, &[offer.clone()]).unwrap();
        assert_eq!(n, stored as usize, "{label}");
        assert_eq!(s.history().get(&offer.id).is_ok(), stored, "{label}");
    }
}

#[test]
fn a_received_offer_keeps_only_the_fields_of_its_kind() {
    // Case: a text offer that also carries a file name, and a file offer that also carries
    //       text, each with a preview over the limit.
    // Expected: the text clip shows its text; the file clip shows its file name (not the
    //           text) and its hash; neither keeps the oversized preview.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let big = Some(vec![1u8; CLIP_THUMB_MAX_BYTES + 1]);
    let t = ClipOffer {
        file_name: Some("x.pdf".into()),
        thumb: big.clone(),
        ..text_offer(1, OTHER, "the text", now)
    };
    let f = ClipOffer {
        text: Some("hidden".into()),
        thumb: big,
        ..file_offer(2, b"file", now)
    };
    assert_eq!(s.receive_clips(&OTHER, &[t, f]).unwrap(), 2);
    assert_eq!(s.history().get(&rid(1)).unwrap().text, "the text");
    let c = s.history().get(&rid(2)).unwrap();
    assert_eq!(
        (c.text.as_str(), c.asset_hash),
        ("report.pdf", Some(sha(b"file")))
    );
    assert_eq!(s.clip_thumbnail(&rid(1)).unwrap(), None);
    assert_eq!(s.clip_thumbnail(&rid(2)).unwrap(), None);
}

#[test]
fn a_preview_that_arrives_later_is_added_once() {
    // Case: a file offer without preview, then the same offer with a 4-byte preview, then
    //       again with another preview.
    // Expected: 1, 1 (the preview is added), 0 (a stored preview is not replaced).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let o = file_offer(1, b"img", now);
    assert_eq!(
        s.receive_clips(&OTHER, std::slice::from_ref(&o)).unwrap(),
        1
    );
    let with = ClipOffer {
        thumb: Some(vec![1, 2, 3, 4]),
        ..o.clone()
    };
    assert_eq!(s.receive_clips(&OTHER, &[with]).unwrap(), 1);
    let other = ClipOffer {
        thumb: Some(vec![9]),
        ..o
    };
    assert_eq!(s.receive_clips(&OTHER, &[other]).unwrap(), 0);
    assert_eq!(s.clip_thumbnail(&rid(1)).unwrap(), Some(vec![1, 2, 3, 4]));
}

#[test]
fn a_received_file_is_relayed_only_once_it_is_here() {
    // Case: a file offer received (not downloaded); then the file is downloaded.
    // Expected: not offered on before the download; afterwards offered with origin OTHER,
    //           the hash and the size of the file here.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let bytes = b"relay me";
    s.receive_clips(&OTHER, &[file_offer(1, bytes, now - MIN)])
        .unwrap();
    assert_eq!(s.clip_offers().unwrap(), vec![]);
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    let o = s.clip_offers().unwrap();
    assert_eq!(ids(&o), vec![rid(1)]);
    assert_eq!(
        (o[0].origin, o[0].hash, o[0].size),
        (OTHER, Some(sha(bytes)), Some(bytes.len() as u64))
    );
}

// =====================================================================================
// tap to download, serving
// =====================================================================================

#[test]
fn tapping_a_received_file_makes_it_wanted_until_it_arrives() {
    // Case: a received 8-byte file offer; download_clip; the transfer delivers the bytes.
    // Expected: before the tap: not wanted, no file. After the tap: want = true and
    //           wanted() lists {hash, 8}. After the download: downloaded_at is set, wanted()
    //           is empty, clip_file() is the file in the asset store with the bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"8 bytes!";
    s.receive_clips(&OTHER, &[file_offer(1, bytes, wall_ms() - MIN)])
        .unwrap();
    assert_eq!(s.wanted().unwrap(), vec![]);
    assert_eq!(s.clip_file(&rid(1)).unwrap(), None);
    s.download_clip(&rid(1)).unwrap();
    assert!(s.history().get(&rid(1)).unwrap().want);
    assert_eq!(
        s.wanted().unwrap(),
        vec![WantedAsset {
            hash: sha(bytes),
            size: 8
        }]
    );
    let before = wall_ms();
    download(&s, bytes);
    let c = s.history().get(&rid(1)).unwrap();
    assert!(c.downloaded_at_ms.is_some_and(|t| t >= before));
    assert_eq!(s.wanted().unwrap(), vec![]);
    let p = s.clip_file(&rid(1)).unwrap().unwrap();
    assert_eq!(std::fs::read(p).unwrap(), bytes);
}

#[test]
fn download_clip_refuses_what_it_cannot_download() {
    // Case: download_clip on (a) a text clip copied here now, (b) a file clip copied here,
    //       (c) a received text clip, (d) a received file copied 2 minutes ago after the
    //       window was shortened to 1 minute, (e) an unknown id. (A file offer 31 minutes old
    //       is not even stored.)
    // Expected: (a)-(c) Invalid("not a file from another device"); (d) NotFound("this copy
    //           has expired"); (e) NotFound (no such clip); nothing becomes wanted.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let t = copy(&s, ClipContent::Text("x".into()), now);
    let f = copy_file(&s, &write_file(src.path(), "f.pdf", b"f"), now);
    s.receive_clips(
        &OTHER,
        &[
            text_offer(1, OTHER, "t", now),
            ClipOffer {
                copied_at_ms: now - 31 * MIN,
                ..file_offer(2, b"old", now)
            },
        ],
    )
    .unwrap();
    assert!(s.history().get(&rid(2)).is_err());
    s.receive_clips(&OTHER, &[file_offer(3, b"aging", now - 2 * MIN)])
        .unwrap();
    let not_file = Err(CoreError::Invalid("not a file from another device".into()));
    assert_eq!(s.download_clip(&t), not_file);
    assert_eq!(s.download_clip(&f), not_file);
    assert_eq!(s.download_clip(&rid(1)), not_file);
    set(&s, |st| st.clip_file_minutes = 1);
    assert_eq!(
        s.download_clip(&rid(3)),
        Err(CoreError::NotFound("this copy has expired".into()))
    );
    assert!(matches!(
        s.download_clip(&rid(0xee)),
        Err(CoreError::NotFound(_))
    ));
    assert_eq!(s.wanted().unwrap(), vec![]);
}

#[test]
fn tapping_a_file_that_is_already_here_marks_it_downloaded_without_a_transfer() {
    // Case: a favorite already holds the file's bytes; a received offer of the same file is
    //       tapped.
    // Expected: Ok; downloaded_at is set right away; want stays false; nothing is wanted.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"already here";
    s.import_file(&write_file(src.path(), "x.pdf", bytes), None, None)
        .unwrap();
    s.receive_clips(&OTHER, &[file_offer(1, bytes, wall_ms())])
        .unwrap();
    s.download_clip(&rid(1)).unwrap();
    let c = s.history().get(&rid(1)).unwrap();
    assert!(c.downloaded_at_ms.is_some());
    assert!(!c.want);
    assert_eq!(s.wanted().unwrap(), vec![]);
}

#[test]
fn a_file_copied_here_is_served_from_its_original_location() {
    // Case: a file copied here (not in the asset store) is offered (which records its hash);
    //       the sync engine asks for its presence and reads chunks.
    // Expected: presence Full{size}; read_chunk returns the requested ranges of the original
    //           file; is_clip_file is true for its hash and false for another. Before it was
    //           offered (no hash yet) the store does not know it: presence Missing.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"0123456789";
    let p = write_file(src.path(), "orig.bin", bytes);
    copy_file(&s, &p, wall_ms());
    let h = sha(bytes);
    assert_eq!(s.presence(&h).unwrap(), AssetPresence::Missing);
    assert!(!s.is_clip_file(&h).unwrap());
    s.clip_offers().unwrap();
    assert_eq!(s.presence(&h).unwrap(), AssetPresence::Full { size: 10 });
    assert_eq!(s.read_chunk(&h, 0, 4).unwrap(), b"0123");
    assert_eq!(s.read_chunk(&h, 8, 100).unwrap(), b"89");
    assert!(s.is_clip_file(&h).unwrap());
    assert!(!s.is_clip_file(&sha(b"other")).unwrap());
    // Case: the original file is deleted. Expected: Missing, read_chunk NotFound.
    std::fs::remove_file(&p).unwrap();
    assert_eq!(s.presence(&h).unwrap(), AssetPresence::Missing);
    assert!(matches!(
        s.read_chunk(&h, 0, 4),
        Err(CoreError::NotFound(_))
    ));
}

// =====================================================================================
// expiry
// =====================================================================================

#[test]
fn received_files_expire_counted_from_download_or_from_copy() {
    // Case: three received file offers: (1) downloaded, (2) tapped but not arrived,
    //       (3) never tapped; a received text; default window 30 minutes. expire_clips runs
    //       at the exact boundaries.
    // Expected: (1) stays while now − 30 min ≤ downloaded_at and goes one ms later, and its
    //           file is deleted; (2) and (3) go once 30 minutes passed since they were
    //           copied; the text is never removed by expire_clips. Return values count the
    //           removed clips.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let copied = wall_ms() - MIN;
    let b1 = b"downloaded";
    s.receive_clips(
        &OTHER,
        &[
            file_offer(1, b1, copied),
            file_offer(2, b"tapped", copied),
            file_offer(3, b"ignored", copied),
            text_offer(4, OTHER, "text", copied),
        ],
    )
    .unwrap();
    s.download_clip(&rid(1)).unwrap();
    s.download_clip(&rid(2)).unwrap();
    download(&s, b1);
    let dl = s.history().get(&rid(1)).unwrap().downloaded_at_ms.unwrap();
    let ttl = 30 * MIN;
    let path = s.clip_file(&rid(1)).unwrap().unwrap();
    // At copy + ttl: nothing (cutoff is strict).
    assert_eq!(s.expire_clips(copied + ttl).unwrap(), 0);
    assert_eq!(s.expire_clips(copied + ttl + 1).unwrap(), 2);
    assert!(s.history().get(&rid(2)).is_err() && s.history().get(&rid(3)).is_err());
    assert_eq!(s.expire_clips(dl + ttl).unwrap(), 0);
    assert!(path.is_file());
    assert_eq!(s.expire_clips(dl + ttl + 1).unwrap(), 1);
    assert!(s.history().get(&rid(1)).is_err());
    assert!(!path.exists());
    assert_eq!(s.presence(&sha(b1)).unwrap(), AssetPresence::Missing);
    assert_eq!(s.history().get(&rid(4)).unwrap().text, "text");
}

#[test]
fn a_pinned_received_file_does_not_expire() {
    // Case: a received, downloaded file whose clip is pinned; expire_clips a day later.
    // Expected: 0 removed; the clip and its file stay.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"pinned";
    s.receive_clips(&OTHER, &[file_offer(1, bytes, wall_ms())])
        .unwrap();
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    s.history().set_pinned(&rid(1), true).unwrap();
    assert_eq!(s.expire_clips(wall_ms() + 24 * 60 * MIN).unwrap(), 0);
    assert!(s.clip_file(&rid(1)).unwrap().is_some());
}

#[test]
fn expiry_never_deletes_a_file_a_favorite_uses() {
    // Case: a received file is downloaded and starred (the app passes the downloaded file as
    //       the resolved path); then the clip expires.
    // Expected: the favorite holds the exact bytes; after expire_clips (1 removed) the
    //           favorite's file is still there with the same bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"keep me, I am a favorite";
    s.receive_clips(&OTHER, &[file_offer(1, bytes, wall_ms())])
        .unwrap();
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    let file = s.clip_file(&rid(1)).unwrap();
    let saved = s.favorite_from_history(&rid(1), file).unwrap();
    let fav_path = s.favorite_file_path(&saved.favorite_id).unwrap().unwrap();
    assert_eq!(std::fs::read(&fav_path).unwrap(), bytes);
    assert_eq!(s.expire_clips(wall_ms() + 31 * MIN).unwrap(), 1);
    assert_eq!(std::fs::read(&fav_path).unwrap(), bytes);
    assert_eq!(
        s.presence(&sha(bytes)).unwrap(),
        AssetPresence::Full {
            size: bytes.len() as u64
        }
    );
}

#[test]
fn expiry_keeps_a_file_another_received_clip_still_needs() {
    // Case: the same file arrives as two clips (copied twice on the other device). Clip 1 is
    //       tapped and downloads the file; clip 2 arrives later and is tapped (the file is
    //       already here). Clip 1's download is dated 10 minutes before clip 2's.
    // Expected: expiring past clip 1's window only removes clip 1 (1) and keeps the file,
    //           which clip 2 still needs; expiring past clip 2's window removes it (1) and
    //           only then deletes the file.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms();
    let bytes = b"twice";
    s.receive_clips(&OTHER, &[file_offer(1, bytes, now - 5 * MIN)])
        .unwrap();
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    s.receive_clips(&OTHER, &[file_offer(2, bytes, now)])
        .unwrap();
    s.download_clip(&rid(2)).unwrap();
    let dl2 = s.history().get(&rid(2)).unwrap().downloaded_at_ms.unwrap();
    let dl1 = dl2 - 10 * MIN;
    raw_history(&s)
        .execute(
            "UPDATE clip SET downloaded_at = ?1 WHERE id = ?2",
            rusqlite::params![dl1 as i64, &rid(1).0[..]],
        )
        .unwrap();
    let path = s.clip_file(&rid(1)).unwrap().unwrap();
    assert_eq!(s.expire_clips(dl1 + 30 * MIN + 1).unwrap(), 1);
    assert!(s.history().get(&rid(1)).is_err());
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    assert_eq!(s.expire_clips(dl2 + 30 * MIN + 1).unwrap(), 1);
    assert!(!path.exists());
}

#[test]
fn expiry_never_touches_clips_or_files_copied_here() {
    // Case: a file and a text copied here, the file offered (hash recorded); expire_clips a
    //       day later.
    // Expected: 0 removed; both clips stay; the original file is untouched.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "mine.pdf", b"original");
    let f = copy_file(&s, &p, wall_ms());
    let t = copy(&s, ClipContent::Text("t".into()), wall_ms());
    s.clip_offers().unwrap();
    assert_eq!(s.expire_clips(wall_ms() + 24 * 60 * MIN).unwrap(), 0);
    assert!(s.history().get(&f).is_ok() && s.history().get(&t).is_ok());
    assert_eq!(std::fs::read(&p).unwrap(), b"original");
}

#[test]
fn a_downloaded_clip_file_survives_garbage_collection_until_its_clip_is_gone() {
    // Case: a received file is downloaded; full garbage collection runs; then the clip is
    //       removed from History by hand and garbage collection runs again.
    // Expected: the first GC keeps the file (a received clip needs it); after the removal
    //           the file is unreferenced and the second GC deletes it (1 asset removed).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"gc me later";
    s.receive_clips(&OTHER, &[file_offer(1, bytes, wall_ms())])
        .unwrap();
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    let path = s.clip_file(&rid(1)).unwrap().unwrap();
    assert_eq!(s.gc_assets().unwrap().assets_removed, 0);
    assert!(path.is_file());
    s.history().remove(&[rid(1)]).unwrap();
    assert_eq!(s.gc_assets().unwrap().assets_removed, 1);
    assert!(!path.exists());
}

#[test]
fn clip_file_ttl_follows_the_setting() {
    // Case: default settings, then clip_file_minutes = 5.
    // Expected: 30 minutes, then 5 minutes, in ms.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    assert_eq!(s.clip_file_ttl_ms(), 30 * MIN);
    set(&s, |st| st.clip_file_minutes = 5);
    assert_eq!(s.clip_file_ttl_ms(), 5 * MIN);
}

// =====================================================================================
// interactions: clipboard × History limits × Teams / leaving × withdrawn favorites
// =====================================================================================

/// A received file clip, tapped and downloaded. Returns its asset path.
fn received_downloaded(s: &Store, id: u8, bytes: &[u8]) -> std::path::PathBuf {
    s.receive_clips(&OTHER, &[file_offer(id, bytes, wall_ms() - MIN)])
        .unwrap();
    s.download_clip(&rid(id)).unwrap();
    download(s, bytes);
    s.clip_file(&rid(id)).unwrap().unwrap()
}

#[test]
fn received_file_evicted_by_the_history_entry_limit_is_reclaimed_by_gc_not_before() {
    // Case: History limit 2 entries; a received file is downloaded; then two clips are copied
    //       here (the received one is the oldest and is evicted); then full GC runs.
    // Expected: after the eviction the received clip is gone from History but its file is
    //           still on disk (eviction only touches History); GC then removes exactly that
    //           one file. No favorite is affected.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.set_setting("history.max_entries", &serde_json::json!(2))
        .unwrap();
    let keep = s
        .create_text(FavoriteKind::Text, None, "a favorite", None)
        .unwrap();
    let path = received_downloaded(&s, 1, b"evict me");
    copy(&s, ClipContent::Text("one".into()), wall_ms());
    copy(&s, ClipContent::Text("two".into()), wall_ms() + 1);
    assert!(s.history().get(&rid(1)).is_err());
    assert_eq!(s.history().count().unwrap(), 2);
    assert!(path.is_file());
    assert_eq!(s.gc_assets().unwrap().assets_removed, 1);
    assert!(!path.exists());
    assert!(s.favorite(&keep).is_ok());
}

#[test]
fn clearing_history_keeps_a_pinned_received_file_and_releases_the_others() {
    // Case: two received, downloaded files; one clip is pinned; History is cleared; GC runs.
    // Expected: clear removes 1 clip (the pinned one stays); GC removes 1 file (the unpinned
    //           one's); the pinned clip's file is still there.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let pinned = received_downloaded(&s, 1, b"pinned file");
    let loose = received_downloaded(&s, 2, b"loose file");
    s.history().set_pinned(&rid(1), true).unwrap();
    assert_eq!(s.history().clear().unwrap(), 1);
    assert_eq!(s.gc_assets().unwrap().assets_removed, 1);
    assert!(pinned.is_file());
    assert!(!loose.exists());
}

#[test]
fn turning_clipboard_sharing_off_keeps_a_tapped_download_and_still_expires_it() {
    // Case: a received file is tapped (not arrived yet); clipboard sharing is turned off;
    //       the file then arrives; later the window passes.
    // Expected: while off nothing is offered, the tapped file stays wanted (the user asked
    //           for it) and arrives; expire_clips still removes it after the window (1) and
    //           deletes the file.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"tapped before off";
    s.receive_clips(&OTHER, &[file_offer(1, bytes, wall_ms() - MIN)])
        .unwrap();
    s.download_clip(&rid(1)).unwrap();
    set(&s, |st| st.clipboard_sync = false);
    assert_eq!(s.clip_offers().unwrap(), vec![]);
    assert_eq!(
        s.wanted().unwrap(),
        vec![WantedAsset {
            hash: sha(bytes),
            size: bytes.len() as u64
        }]
    );
    download(&s, bytes);
    let path = s.clip_file(&rid(1)).unwrap().unwrap();
    assert_eq!(s.expire_clips(wall_ms() + 31 * MIN).unwrap(), 1);
    assert!(!path.exists());
}

#[test]
fn moving_to_another_group_keeps_history_and_received_clips() {
    // Case: this device holds a clip copied here, a received text and a received downloaded
    //       file; it then joins a different group (reset_sharing with its new person).
    // Expected: reset_sharing touches only the library: History still has the 3 clips, the
    //           received file is still here, and the clips are still offered to my devices
    //           (3 offers).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    copy(&s, ClipContent::Text("mine".into()), wall_ms() - 2 * MIN);
    s.receive_clips(&OTHER, &[text_offer(2, OTHER, "theirs", wall_ms() - MIN)])
        .unwrap();
    let path = received_downloaded(&s, 3, b"received file");
    s.reset_sharing(s.device_id()).unwrap();
    assert_eq!(s.history().count().unwrap(), 3);
    assert!(path.is_file());
    assert_eq!(s.clip_offers().unwrap().len(), 3);
}

#[test]
fn a_received_clip_file_that_matches_a_withdrawn_favorite_is_deleted_at_expiry() {
    // Case: a teammate's Team favorite with a file was withdrawn here (made private again:
    //       only a withdrawn copy without content is kept); the same bytes arrive as a
    //       clipboard file from my other device, are downloaded, and the window passes.
    // Expected: the withdrawn copy does not hold the file, so expiry deletes it (1 removed,
    //           file gone); the withdrawn copy itself is still stored, still hidden.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"same bytes as the withdrawn favorite";
    let mut rec = remote_file_record(bytes, "plan.pdf", None);
    lp_sync::merge::hide_favorite(&mut rec);
    put(&s, &rec);
    let path = received_downloaded(&s, 1, bytes);
    assert_eq!(s.expire_clips(wall_ms() + 31 * MIN).unwrap(), 1);
    assert!(!path.exists());
    assert!(s.favorite_record(&rec.id).unwrap().unwrap().hidden);
}

#[test]
fn a_received_clip_file_that_a_reshared_favorite_uses_survives_expiry() {
    // Case: as above, but the favorite is then shared again (the full record with its file
    //       arrives) before the clip's window passes.
    // Expected: expiry removes the clip (1) but keeps the file, which the live favorite uses.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"bytes of a favorite shared again";
    let full = remote_file_record(bytes, "plan.pdf", None);
    let mut hidden = full.clone();
    lp_sync::merge::hide_favorite(&mut hidden);
    put(&s, &hidden);
    let path = received_downloaded(&s, 1, bytes);
    let mut again = full;
    again.vv = hidden.vv.clone();
    again.vv.next_dot(REMOTE);
    put(&s, &again);
    assert!(!s.favorite_record(&again.id).unwrap().unwrap().hidden);
    assert_eq!(s.expire_clips(wall_ms() + 31 * MIN).unwrap(), 1);
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
}

// =====================================================================================
// copying a received file again (clip_file_named)
// =====================================================================================

fn image_offer(id: u8, bytes: &[u8], name: Option<&str>, mime: &str, at: u64) -> ClipOffer {
    ClipOffer {
        id: rid(id),
        kind: FavoriteKind::Image,
        text: None,
        file_name: name.map(str::to_string),
        mime: Some(mime.into()),
        size: Some(bytes.len() as u64),
        hash: Some(sha(bytes)),
        copied_at_ms: at,
        origin: OTHER,
        thumb: None,
    }
}

#[test]
fn a_received_picture_without_a_name_is_copied_as_image_png() {
    // Case: an iPhone screenshot arrives in History (image/png, no file name) and is
    //       downloaded; the Mac asks for the file to copy it, twice.
    // Expected: a file named "Image.png" in named/clip-<id>/ with the same bytes, not the
    //           asset itself (which has no extension); the asset is still there; the second
    //           call returns the same path.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"\x89PNG fake screenshot";
    s.receive_clips(
        &OTHER,
        &[image_offer(1, bytes, None, "image/png", wall_ms() - MIN)],
    )
    .unwrap();
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    let asset = s.clip_file(&rid(1)).unwrap().unwrap();
    let p = s.clip_file_named(&rid(1)).unwrap().unwrap();
    assert_eq!(p.file_name().unwrap(), "Image.png");
    assert_eq!(
        p.parent().unwrap(),
        dir.path()
            .join("named")
            .join(format!("clip-{}", rid(1).to_hex()))
    );
    assert_ne!(p, asset);
    assert_eq!(std::fs::read(&p).unwrap(), bytes);
    assert_eq!(std::fs::read(&asset).unwrap(), bytes);
    assert_eq!(s.clip_file_named(&rid(1)).unwrap().unwrap(), p);
}

#[test]
fn a_received_file_keeps_its_own_name_and_gets_an_extension_only_when_missing() {
    // Case: three received files: "report.pdf" (application/pdf), "photo" (image/jpeg) and
    //       "a/b:c" (image/png), all downloaded.
    // Expected: copied as "report.pdf", "photo.jpg" and "a-b-c.png".
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let now = wall_ms() - MIN;
    let (b1, b2, b3) = (
        b"pdf bytes".as_slice(),
        b"jpeg bytes".as_slice(),
        b"png bytes".as_slice(),
    );
    s.receive_clips(
        &OTHER,
        &[
            file_offer(1, b1, now),
            image_offer(2, b2, Some("photo"), "image/jpeg", now),
            image_offer(3, b3, Some("a/b:c"), "image/png", now),
        ],
    )
    .unwrap();
    for (id, b) in [(1, b1), (2, b2), (3, b3)] {
        s.download_clip(&rid(id)).unwrap();
        download(&s, b);
    }
    let name = |id| {
        s.clip_file_named(&rid(id))
            .unwrap()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned()
    };
    assert_eq!(name(1), "report.pdf");
    assert_eq!(name(2), "photo.jpg");
    assert_eq!(name(3), "a-b-c.png");
}

#[test]
fn a_received_file_that_is_not_here_has_no_named_copy() {
    // Case: a received picture that was never downloaded.
    // Expected: clip_file_named is None and no named/clip-<id> folder is created.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    s.receive_clips(
        &OTHER,
        &[image_offer(1, b"later", None, "image/png", wall_ms() - MIN)],
    )
    .unwrap();
    assert_eq!(s.clip_file_named(&rid(1)).unwrap(), None);
    assert!(!dir
        .path()
        .join("named")
        .join(format!("clip-{}", rid(1).to_hex()))
        .exists());
}

#[test]
fn an_expired_received_file_leaves_no_named_copy_behind() {
    // Case: a received picture is downloaded and copied (named link made), then expires
    //       (expire_clips past the 30-minute window).
    // Expected: the clip leaves History, its asset is deleted and its named folder is
    //           removed with it, so no link keeps the bytes.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let bytes = b"short-lived picture";
    s.receive_clips(
        &OTHER,
        &[image_offer(1, bytes, None, "image/png", wall_ms() - MIN)],
    )
    .unwrap();
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    let p = s.clip_file_named(&rid(1)).unwrap().unwrap();
    assert!(p.is_file());
    let dl = s.history().get(&rid(1)).unwrap().downloaded_at_ms.unwrap();
    let asset = s.clip_file(&rid(1)).unwrap().unwrap();
    assert_eq!(s.expire_clips(dl + 30 * MIN + 1).unwrap(), 1);
    assert!(matches!(
        s.history().get(&rid(1)),
        Err(CoreError::NotFound(_))
    ));
    assert!(!asset.exists());
    assert!(!p.parent().unwrap().exists());
}

#[test]
fn old_named_copies_of_other_clips_are_removed_when_a_clip_is_copied() {
    // Case: named/ holds clip-old (changed two hours ago), clip-new (just now) and a
    //       favorite's folder "fav1" (two hours old); then a received picture is copied.
    // Expected: clip-old is removed; clip-new, fav1 (not ours to clean) and the copied
    //           clip's folder remain.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let named = dir.path().join("named");
    let two_hours_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    for d in ["clip-old", "clip-new", "fav1"] {
        std::fs::create_dir_all(named.join(d)).unwrap();
    }
    for d in ["clip-old", "fav1"] {
        open_dir_for_times(&named.join(d))
            .set_modified(two_hours_ago)
            .unwrap();
    }
    let bytes = b"copy me";
    s.receive_clips(
        &OTHER,
        &[image_offer(1, bytes, None, "image/png", wall_ms() - MIN)],
    )
    .unwrap();
    s.download_clip(&rid(1)).unwrap();
    download(&s, bytes);
    let p = s.clip_file_named(&rid(1)).unwrap().unwrap();
    assert!(!named.join("clip-old").exists());
    assert!(named.join("clip-new").exists());
    assert!(named.join("fav1").exists());
    assert!(p.is_file());
}

#[test]
fn copying_and_drawing_a_received_picture_at_the_same_time_both_get_the_named_file() {
    // Case: a picture sent from the iPhone arrives; the Mac puts it on the clipboard while the
    //       new History row draws its thumbnail, so several callers ask for the named file at
    //       the same moment (16 threads at once, for 20 pictures).
    // Expected: every caller gets named/clip-<id>/View recent photos.png with the picture's
    //           bytes, never the hash-named asset (which has no extension: pasted, it is not a
    //           picture); afterwards the folder holds only that one file.
    let dir = tempfile::tempdir().unwrap();
    let s = std::sync::Arc::new(open(dir.path()));
    for id in 1..=20u8 {
        let bytes = format!("\u{89}PNG picture {id}").into_bytes();
        s.receive_clips(
            &OTHER,
            &[image_offer(
                id,
                &bytes,
                Some("View recent photos.png"),
                "image/png",
                wall_ms() - MIN,
            )],
        )
        .unwrap();
        s.download_clip(&rid(id)).unwrap();
        download(&s, &bytes);
        let asset = s.clip_file(&rid(id)).unwrap().unwrap();
        let start = std::sync::Arc::new(std::sync::Barrier::new(16));
        let callers: Vec<_> = (0..16)
            .map(|_| {
                let (s, start) = (s.clone(), start.clone());
                std::thread::spawn(move || {
                    start.wait();
                    s.clip_file_named(&rid(id)).unwrap().unwrap()
                })
            })
            .collect();
        let folder = dir
            .path()
            .join("named")
            .join(format!("clip-{}", rid(id).to_hex()));
        let expected = folder.join("View recent photos.png");
        for c in callers {
            let p = c.join().unwrap();
            assert_ne!(p, asset, "picture {id}: a caller got the raw asset");
            assert_eq!(p, expected, "picture {id}");
        }
        assert_eq!(std::fs::read(&expected).unwrap(), bytes);
        let names: Vec<_> = std::fs::read_dir(&folder)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            names,
            vec![std::ffi::OsString::from("View recent photos.png")]
        );
    }
}
