//! Pictures, videos and PDFs saved as unknown files before imports looked at the bytes
//! (2026-12-13: WeChat's "64.pic_hd"). They stayed "File" on every device after the update, so
//! tapping one showed a file card instead of the picture (2026-12-15). The device that saved
//! them corrects them when it opens its library.

mod common;

use common::*;
use lp_model::{
    AssetRef, DeviceId, FavoriteKind, FavoriteRecord, Hlc, RecordId, SyncRecord, SyncStore,
};
use lp_store::{KindFilter, ListQuery, Store};
use lp_sync::merge::merge_favorite;
use std::path::Path;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x04b\0\0\x05z\x08\x02\0\0\0";
const MP4: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41";
const PDF: &[u8] = b"%PDF-1.7\n%\xe2\xe3";
const TIFF: &[u8] = b"II*\0\x08\0\0\0\x0c\0\0\x01\x03\0";
const UNKNOWN: &str = "application/octet-stream";

/// (kind, title, file name, MIME type) as the apps see it.
type Row = (FavoriteKind, String, String, String);

fn row(kind: FavoriteKind, title: &str, filename: &str, mime: &str) -> Row {
    (kind, title.into(), filename.into(), mime.into())
}

fn seen(s: &Store, id: &RecordId) -> Row {
    let f = s.favorite(id).unwrap().summary;
    (f.kind, f.title, f.filename.unwrap(), f.mime.unwrap())
}

/// A file favorite exactly as a version before the fix stored it: kind File, unknown type.
fn old_record(origin: DeviceId, title: &str, filename: &str, bytes: &[u8]) -> FavoriteRecord {
    FavoriteRecord::new(
        RecordId::new(),
        FavoriteKind::File,
        origin,
        Hlc::new(1_000, 0),
        title.into(),
        None,
        Some(AssetRef {
            hash: sha(bytes),
            size: bytes.len() as u64,
            mime: UNKNOWN.into(),
            filename: filename.into(),
            thumb: None,
            info: None,
            thumb_size: None,
        }),
        None,
    )
}

/// Store such a favorite with its file present. `origin`: `None` = saved on this device.
fn old(s: &Store, origin: Option<DeviceId>, title: &str, name: &str, bytes: &[u8]) -> RecordId {
    let rec = old_record(origin.unwrap_or(s.device_id()), title, name, bytes);
    put(s, &rec);
    if s.file_path(&sha(bytes)).is_none() {
        download(s, bytes);
    }
    rec.id
}

fn record(s: &Store, id: &RecordId) -> FavoriteRecord {
    s.favorite_record(id).unwrap().unwrap()
}

/// Close and open the library again, as an app start does.
fn reopen(s: Store, dir: &Path) -> Store {
    drop(s);
    open(dir)
}

fn listed(s: &Store, kind: KindFilter) -> Vec<RecordId> {
    ids_of(
        &s.list(&ListQuery {
            kind,
            limit: 100,
            ..Default::default()
        })
        .unwrap(),
    )
}

/// Merge `from`'s copy into `to`, as a sync does.
fn sync(from: &Store, to: &Store, id: &RecordId) {
    let remote = record(from, id);
    to.merge_put(lp_model::RecordKind::Favorite, id, &mut |base| {
        let local = match base.local {
            Some(SyncRecord::Favorite(f)) => Some(f),
            _ => None,
        };
        let m = merge_favorite(local, &remote, base.conflicts);
        Ok(Some((SyncRecord::Favorite(m.record), m.conflicts)))
    })
    .unwrap();
}

#[test]
fn an_old_wechat_picture_becomes_a_picture() {
    // Case: the user's library: "64.pic_hd" (PNG) saved twice by the old version, one of them
    // with a thumbnail, pinned, with notes and a tag; the app starts again.
    // Expected: both are Image "64.png" image/png; they list under Images and no longer under
    // Files; thumbnail, pin, notes, tag, file and creation time are unchanged; no conflict.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = old(&s, None, "64.pic_hd", "64.pic_hd", PNG);
    let b = old(&s, None, "64.pic_hd", "64.pic_hd", PNG);
    let thumb = s.set_thumbnail(&a, b"thumb").unwrap();
    s.set_pinned(&a, true).unwrap();
    s.update(&a, None, None, Some("poster")).unwrap();
    s.set_tags(&a, &["school".into()]).unwrap();
    assert_eq!(
        seen(&s, &a),
        row(FavoriteKind::File, "64.pic_hd", "64.pic_hd", UNKNOWN)
    );
    let s = reopen(s, dir.path());
    for id in [&a, &b] {
        assert_eq!(
            seen(&s, id),
            row(FavoriteKind::Image, "64.png", "64.png", "image/png")
        );
    }
    let mut images = listed(&s, KindFilter::Images);
    images.sort();
    let mut want = vec![a, b];
    want.sort();
    assert_eq!(images, want);
    assert_eq!(listed(&s, KindFilter::Files), vec![]);
    let d = s.favorite(&a).unwrap();
    assert_eq!(d.summary.thumb, Some(thumb));
    assert!(d.summary.pinned);
    assert_eq!(
        (d.notes.as_str(), d.tags.as_slice()),
        ("poster", &["school".to_string()][..])
    );
    assert_eq!(std::fs::read(d.file_path.unwrap()).unwrap(), PNG);
    assert_eq!(d.summary.created, Hlc::new(1_000, 0));
    assert!(d.conflicts.is_empty());
    assert_eq!(record(&s, &a).asset.value.unwrap().thumb_size, Some(5));
}

#[test]
fn the_new_name_is_found_by_search() {
    // Case: "64.pic_hd" repaired at start, then searched as "64.png" and as "pic_hd".
    // Expected: found by the new name; the old name finds nothing.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = old(&s, None, "64.pic_hd", "64.pic_hd", PNG);
    let s = reopen(s, dir.path());
    let find = |t: &str| {
        ids_of(
            &s.list(&ListQuery {
                text: t.into(),
                limit: 10,
                ..Default::default()
            })
            .unwrap(),
        )
    };
    assert_eq!(find("64.png"), vec![id]);
    assert_eq!(find("pic_hd"), vec![]);
}

#[test]
fn each_kind_of_old_file() {
    // Case: one old favorite per row: title, file name, bytes.
    // Expected: what it is after a start. A title the user typed is kept; formats with their
    // own extension (RAW photos hold TIFF bytes, Illustrator files PDF bytes) and unreadable
    // bytes stay exactly as they were.
    use FavoriteKind::*;
    let rows: Vec<(&str, &str, &[u8], Row)> = vec![
        (
            "Receipt",
            "12.pic",
            PNG,
            row(Image, "Receipt", "12.png", "image/png"),
        ),
        (
            "v.video_hd",
            "v.video_hd",
            MP4,
            row(Video, "v.mp4", "v.mp4", "video/mp4"),
        ),
        (
            "scan",
            "scan",
            PDF,
            row(File, "scan.pdf", "scan.pdf", "application/pdf"),
        ),
        (
            "IMG_1.DNG",
            "IMG_1.DNG",
            TIFF,
            row(File, "IMG_1.DNG", "IMG_1.DNG", UNKNOWN),
        ),
        (
            "logo.ai",
            "logo.ai",
            PDF,
            row(File, "logo.ai", "logo.ai", UNKNOWN),
        ),
        (
            "7.pic",
            "7.pic",
            b"wxgf\x01\x02",
            row(File, "7.pic", "7.pic", UNKNOWN),
        ),
    ];
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let ids: Vec<RecordId> = rows
        .iter()
        .map(|(title, name, bytes, _)| old(&s, None, title, name, bytes))
        .collect();
    let s = reopen(s, dir.path());
    for (id, (title, _, _, want)) in ids.iter().zip(&rows) {
        assert_eq!(&seen(&s, id), want, "{title}");
    }
}

#[test]
fn it_happens_once() {
    // Case: an old picture and an old unrecognizable file; three starts.
    // Expected: the first start writes one change (the picture); later starts write nothing, so
    // nothing is sent to the other devices again.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = old(&s, None, "64.pic_hd", "64.pic_hd", PNG);
    old(&s, None, "7.pic", "7.pic", b"wxgf\x01\x02");
    let before = seq(&s);
    let s = reopen(s, dir.path());
    assert_eq!(seq(&s), before + 1);
    let rec = record(&s, &id);
    let s = reopen(s, dir.path());
    let s = reopen(s, dir.path());
    assert_eq!(seq(&s), before + 1);
    assert_eq!(record(&s, &id), rec);
}

#[test]
fn left_alone() {
    // Case: old "64.pic_hd" pictures (a) saved on another device, (b) whose file is not on this
    // device, (c) purged, (d) with an unresolved conflict on the file.
    // Expected: no record is written at start: the device that saved it corrects (a), so two
    // devices never edit the same file entry (here it is only shown as a picture); (b) can't be read; (c) is gone; (d) is for the user to
    // resolve, and its conflict is still there.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let me = s.device_id();
    let theirs = old(&s, Some(REMOTE), "64.pic_hd", "64.pic_hd", PNG);
    let away = old_record(me, "65.pic_hd", "65.pic_hd", b"\x89PNG\r\n\x1a\n not here");
    put(&s, &away);
    let purged = old(&s, None, "66.pic_hd", "66.pic_hd", PNG);
    s.delete(&[purged]).unwrap();
    s.purge(&[purged]).unwrap();
    // Two devices replaced the file entry without seeing each other's write.
    let base = old_record(me, "67.pic_hd", "67.pic_hd", PNG);
    let mut versions = [base.clone(), base.clone()];
    for (i, v) in versions.iter_mut().enumerate() {
        let (dot, hlc) = v.begin_edit(DeviceId([20 + i as u8; 16]), Hlc::new(2_000 + i as u64, 0));
        let mut a = v.asset.value.clone().unwrap();
        a.info = Some(format!("version {i}"));
        v.asset = lp_model::Field::new(Some(a), dot, hlc);
    }
    let m = merge_favorite(Some(&versions[0]), &versions[1], &[]);
    assert_eq!(m.conflicts.len(), 1);
    s.put_merged(SyncRecord::Favorite(m.record), m.conflicts)
        .unwrap();
    let before = seq(&s);
    let their_record = record(&s, &theirs);
    let s = reopen(s, dir.path());
    assert_eq!(seq(&s), before);
    assert_eq!(record(&s, &theirs), their_record);
    assert_eq!(
        their_record.asset.value.unwrap().filename,
        "64.pic_hd".to_string()
    );
    assert_eq!(seen(&s, &away.id).0, FavoriteKind::File);
    assert_eq!(s.conflicts(&base.id).unwrap().len(), 1);
}

#[test]
fn a_file_that_comes_back_is_corrected_at_the_next_start() {
    // Case: an old picture whose file was not on this device at the first start (freed for
    // space) and is downloaded again before the second.
    // Expected: File after the first start, Image "64.png" after the second.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rec = old_record(s.device_id(), "64.pic_hd", "64.pic_hd", PNG);
    put(&s, &rec);
    let s = reopen(s, dir.path());
    assert_eq!(seen(&s, &rec.id).0, FavoriteKind::File);
    download(&s, PNG);
    let s = reopen(s, dir.path());
    assert_eq!(
        seen(&s, &rec.id),
        row(FavoriteKind::Image, "64.png", "64.png", "image/png")
    );
}

#[test]
fn one_in_recently_deleted_is_corrected_and_stays_there() {
    // Case: an old picture in Recently Deleted; a start; then Restore.
    // Expected: still in Recently Deleted after the start, as an Image; restored as "64.png".
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = old(&s, None, "64.pic_hd", "64.pic_hd", PNG);
    s.delete(&[id]).unwrap();
    let s = reopen(s, dir.path());
    let t = s.trash(lp_model::wall_ms()).unwrap();
    assert_eq!(t.len(), 1);
    assert_eq!(
        (t[0].kind, t[0].title.as_str()),
        (FavoriteKind::Image, "64.png")
    );
    assert_eq!(listed(&s, KindFilter::All), vec![]);
    s.restore(&[id]).unwrap();
    assert_eq!(listed(&s, KindFilter::Images), vec![id]);
}

#[test]
fn it_reaches_the_other_device_and_stays_a_picture() {
    // Case: the iPhone's old picture is also on the Mac. The iPhone starts and syncs; the Mac
    // pins the picture and syncs back; the iPhone syncs to the Mac again.
    // Expected: Image "64.png" on the Mac after the first sync and on both at the end (the
    // merge rule for the stored kind, where "file" beats "image", must not undo it); both hold
    // the same record; no conflicts.
    let (pd, md) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (phone, mac) = (open(pd.path()), open(md.path()));
    let id = old(&phone, None, "64.pic_hd", "64.pic_hd", PNG);
    sync(&phone, &mac, &id);
    assert_eq!(seen(&mac, &id).0, FavoriteKind::File);
    let phone = reopen(phone, pd.path());
    sync(&phone, &mac, &id);
    let want = row(FavoriteKind::Image, "64.png", "64.png", "image/png");
    assert_eq!(seen(&mac, &id), want);
    mac.set_pinned(&id, true).unwrap();
    sync(&mac, &phone, &id);
    sync(&phone, &mac, &id);
    assert_eq!(seen(&phone, &id), want);
    assert_eq!(seen(&mac, &id), want);
    assert_eq!(record(&phone, &id), record(&mac, &id));
    assert!(phone.conflicts(&id).unwrap().is_empty());
    assert!(phone.favorite(&id).unwrap().summary.pinned);
}

#[test]
fn an_edit_made_meanwhile_on_the_other_device_is_kept() {
    // Case: before syncing, the Mac adds notes and a pin to the old picture while the iPhone
    // corrects it at start; then both sync.
    // Expected: a picture with the Mac's notes and pin on both devices, no conflict.
    let (pd, md) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (phone, mac) = (open(pd.path()), open(md.path()));
    let id = old(&phone, None, "64.pic_hd", "64.pic_hd", PNG);
    sync(&phone, &mac, &id);
    mac.update(&id, None, None, Some("for the parents"))
        .unwrap();
    mac.set_pinned(&id, true).unwrap();
    let phone = reopen(phone, pd.path());
    sync(&mac, &phone, &id);
    sync(&phone, &mac, &id);
    for s in [&phone, &mac] {
        let d = s.favorite(&id).unwrap();
        assert_eq!(d.summary.kind, FavoriteKind::Image);
        assert_eq!(d.notes, "for the parents");
        assert!(d.summary.pinned);
        assert!(d.conflicts.is_empty());
    }
    assert_eq!(record(&phone, &id), record(&mac, &id));
}

#[test]
fn a_device_updated_later_shows_it_as_a_picture_too() {
    // Case: a Mac still on the old version stored the corrected record with kind File in its
    // list (the old version copies the record's kind); then the Mac is updated and starts.
    // Expected: it lists as an Image, without a change to send.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let mut rec = old_record(REMOTE, "64.png", "64.png", PNG);
    let a = rec.asset.value.as_mut().unwrap();
    a.mime = "image/png".into();
    put(&s, &rec);
    raw_library(&s)
        .execute("UPDATE favorite SET kind = 'file'", [])
        .unwrap();
    assert_eq!(seen(&s, &rec.id).0, FavoriteKind::File);
    let before = seq(&s);
    let s = reopen(s, dir.path());
    assert_eq!(seen(&s, &rec.id).0, FavoriteKind::Image);
    assert_eq!(listed(&s, KindFilter::Images), vec![rec.id]);
    assert_eq!(seq(&s), before);
}

#[test]
fn a_team_picture_stays_shared() {
    // Case: an old picture in a Team collection; a start.
    // Expected: an Image, still in that collection and still shared with the team.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let c = s.create_collection("Posters", None).unwrap();
    s.set_collection_team(&c, true).unwrap();
    let id = old(&s, None, "64.pic_hd", "64.pic_hd", PNG);
    s.move_to(&[id], Some(c)).unwrap();
    assert!(s.favorite(&id).unwrap().team);
    let s = reopen(s, dir.path());
    let d = s.favorite(&id).unwrap();
    assert_eq!(d.summary.kind, FavoriteKind::Image);
    assert_eq!(d.summary.collection, Some(c));
    assert!(d.team);
}

// ---- Saved on another device (2026-12-25: the Mac showed the iPhone's "64.pic_hd" as a "?") ----

fn png_row(title: &str) -> Row {
    row(FavoriteKind::Image, title, "64.png", "image/png")
}

fn find(s: &Store, text: &str) -> Vec<RecordId> {
    ids_of(
        &s.list(&ListQuery {
            text: text.into(),
            limit: 10,
            ..Default::default()
        })
        .unwrap(),
    )
}

/// Make the stored row what a version before this fix wrote.
fn as_an_older_version_listed_it(s: &Store) {
    raw_library(s)
        .execute(
            "UPDATE favorite SET kind = 'file', title = '64.pic_hd', filename = '64.pic_hd',
               mime = 'application/octet-stream'",
            [],
        )
        .unwrap();
}

#[test]
fn another_devices_picture_is_a_picture_after_the_update() {
    // Case: the Mac's library as an older version left it: the iPhone's "64.pic_hd" (PNG) listed
    // as an unknown file, its file here. The updated Mac starts; the iPhone is never updated.
    // Expected: Image "64.png", under Images and not Files, found as "64.png" and not "pic_hd",
    // its file unchanged. The record and the change log are untouched: nothing to sync.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = old(&s, Some(REMOTE), "64.pic_hd", "64.pic_hd", PNG);
    as_an_older_version_listed_it(&s);
    assert_eq!(seen(&s, &id).0, FavoriteKind::File);
    let (before, log, rec) = (seq(&s), change_log_rows(&s), record(&s, &id));
    let s = reopen(s, dir.path());
    assert_eq!(seen(&s, &id), png_row("64.png"));
    assert_eq!(listed(&s, KindFilter::Images), vec![id]);
    assert_eq!(listed(&s, KindFilter::Files), vec![]);
    assert_eq!(find(&s, "64.png"), vec![id]);
    assert_eq!(find(&s, "pic_hd"), vec![]);
    let d = s.favorite(&id).unwrap();
    assert_eq!(std::fs::read(d.file_path.unwrap()).unwrap(), PNG);
    assert_eq!((seq(&s), change_log_rows(&s)), (before, log));
    assert_eq!(record(&s, &id), rec);
}

#[test]
fn it_becomes_a_picture_when_its_file_arrives() {
    // Case: two favorites with the same file arrive from the iPhone; then the file downloads.
    // Expected: File while the bytes are not here; both Image right after the download, without
    // a restart; the change log is unchanged.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let a = old_record(REMOTE, "64.pic_hd", "64.pic_hd", PNG);
    let b = old_record(REMOTE, "Poster", "64.pic_hd", PNG);
    put(&s, &a);
    put(&s, &b);
    assert_eq!(seen(&s, &a.id).0, FavoriteKind::File);
    let before = seq(&s);
    download(&s, PNG);
    assert_eq!(seen(&s, &a.id), png_row("64.png"));
    assert_eq!(seen(&s, &b.id), png_row("Poster"));
    assert_eq!(seq(&s), before);
}

#[test]
fn edits_here_keep_it_a_picture_and_do_not_touch_the_file_entry() {
    // Case: the iPhone's picture on the Mac is pinned, tagged, annotated, renamed, deleted and
    // restored on the Mac.
    // Expected: an Image throughout, with the new title; the record's file entry is exactly the
    // iPhone's.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = old(&s, Some(REMOTE), "64.pic_hd", "64.pic_hd", PNG);
    let file = record(&s, &id).asset;
    s.set_pinned(&id, true).unwrap();
    s.set_tags(&id, &["school".into()]).unwrap();
    s.update(&id, None, None, Some("poster")).unwrap();
    assert_eq!(seen(&s, &id), png_row("64.png"));
    s.update(&id, Some("Open day"), None, None).unwrap();
    assert_eq!(seen(&s, &id), png_row("Open day"));
    s.delete(&[id]).unwrap();
    assert_eq!(
        s.trash(lp_model::wall_ms()).unwrap()[0].kind,
        FavoriteKind::Image
    );
    s.restore(&[id]).unwrap();
    assert_eq!(listed(&s, KindFilter::Images), vec![id]);
    assert_eq!(record(&s, &id).asset, file);
}

#[test]
fn it_stays_a_picture_when_its_file_is_freed() {
    // Case: the picture was recognized, its file is then removed to free space, and it is
    // edited and the app restarted.
    // Expected: still Image "64.png" each time.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = old(&s, Some(REMOTE), "64.pic_hd", "64.pic_hd", PNG);
    std::fs::remove_file(s.file_path(&sha(PNG)).unwrap()).unwrap();
    s.set_pinned(&id, true).unwrap();
    assert_eq!(seen(&s, &id), png_row("64.png"));
    let s = reopen(s, dir.path());
    assert_eq!(seen(&s, &id), png_row("64.png"));
}

#[test]
fn the_iphones_own_correction_still_wins_without_a_conflict() {
    // Case: the Mac shows the picture by its bytes and pins it; the iPhone is updated later,
    // corrects its record, and both sync.
    // Expected: same Image on both, same record, pinned, no conflict.
    let (pd, md) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (phone, mac) = (open(pd.path()), open(md.path()));
    let id = old(&phone, None, "64.pic_hd", "64.pic_hd", PNG);
    sync(&phone, &mac, &id);
    download(&mac, PNG);
    assert_eq!(seen(&mac, &id), png_row("64.png"));
    mac.set_pinned(&id, true).unwrap();
    let phone = reopen(phone, pd.path());
    sync(&phone, &mac, &id);
    sync(&mac, &phone, &id);
    for s in [&phone, &mac] {
        assert_eq!(seen(s, &id), png_row("64.png"));
        assert!(s.conflicts(&id).unwrap().is_empty());
        assert!(s.favorite(&id).unwrap().summary.pinned);
    }
    assert_eq!(record(&phone, &id), record(&mac, &id));
}

#[test]
fn other_devices_files_that_stay_as_they_are() {
    // Case: files another device saved: a RAW photo and an Illustrator file (their own
    // extensions), and WeChat's unreadable format; a start.
    // Expected: unchanged: File, own name, unknown type.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rows: [(&str, &[u8]); 3] = [
        ("IMG_1.DNG", TIFF),
        ("logo.ai", PDF),
        ("7.pic", b"wxgf\x01\x02"),
    ];
    let ids = rows.map(|(name, bytes)| old(&s, Some(REMOTE), name, name, bytes));
    let s = reopen(s, dir.path());
    for (id, (name, _)) in ids.iter().zip(rows) {
        assert_eq!(seen(&s, id), row(FavoriteKind::File, name, name, UNKNOWN));
    }
}

#[test]
fn renaming_a_picture_shown_under_a_better_name_is_no_conflict() {
    // Case: "64.pic_hd" from another device, shown here as "64.png"; an edit that began with
    // "64.png" on screen saves the title "Holiday".
    // Expected: title "Holiday", no conflict: nobody else renamed it.
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = old(&s, Some(DeviceId([9; 16])), "64.pic_hd", "64.pic_hd", PNG);
    let shown = s.favorite(&id).unwrap().summary.title;
    assert_eq!(shown, "64.png");
    s.save_edit(&id, Some("Holiday"), None, None, &[shown], &[])
        .unwrap();
    let f = s.favorite(&id).unwrap();
    assert_eq!(f.summary.title, "Holiday");
    assert!(f.conflicts.is_empty());
}
