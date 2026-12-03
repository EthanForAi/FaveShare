//! Clipboard batches (`lp_store::clipboard_batch`, docs/batch-clipboard.md): the received files
//! a computer puts on its clipboard as one batch, their names, the bookkeeping across clipboard
//! changes and restarts, the 15-minute grace period, and that cleanup never touches History's
//! files, other folders or anything outside `named/batch-*`.

mod common;

use common::*;
#[cfg(unix)]
use lp_model::AssetHash;
use lp_model::{wall_ms, DeviceId, FavoriteKind, RecordId};
use lp_store::{ClipContent, NewClip, Store, CLIPBOARD_GRACE_MS, CLIPBOARD_JOIN_MS};
use std::path::{Path, PathBuf};

const OTHER: DeviceId = DeviceId([7; 16]);
const MIN: u64 = 60_000;

/// A file sent here from the phone: its bytes in the asset store, a `sent` History row.
fn sent(s: &Store, kind: FavoriteKind, name: &str, mime: Option<&str>, bytes: &[u8]) -> RecordId {
    // The same bytes sent twice are stored once.
    let h = if s.paths().asset(&sha(bytes)).is_file() {
        sha(bytes)
    } else {
        download(s, bytes)
    };
    s.add_sent_file(&OTHER, kind, name, mime, bytes.len() as u64, &h, None)
        .unwrap()
        .unwrap()
}

fn sent_text(s: &Store, text: &str) -> RecordId {
    s.add_sent_text(&OTHER, FavoriteKind::Text, text)
        .unwrap()
        .unwrap()
}

fn names(files: &[lp_store::ClipboardFile]) -> Vec<String> {
    files
        .iter()
        .map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned())
        .collect()
}

fn batch_dirs(root: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(root.join("named"))
        .map(|rd| {
            rd.flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .unwrap()
                        .to_string_lossy()
                        .starts_with("batch-")
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[cfg(unix)]
fn same_inode(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let (x, y) = (std::fs::metadata(a).unwrap(), std::fs::metadata(b).unwrap());
    x.dev() == y.dev() && x.ino() == y.ino()
}

#[cfg(unix)]
fn age_dir(p: &Path, secs: u64) {
    let f = std::fs::File::open(p).unwrap();
    f.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(secs))
        .unwrap();
}

/// 2 photos + 3 documents + 1 video, sent in that order.
fn six(s: &Store) -> Vec<RecordId> {
    vec![
        sent(
            s,
            FavoriteKind::Image,
            "Beach.jpg",
            Some("image/jpeg"),
            b"jpeg beach",
        ),
        sent(
            s,
            FavoriteKind::Image,
            "Kids.HEIC",
            Some("image/heic"),
            b"heic kids",
        ),
        sent(
            s,
            FavoriteKind::File,
            "Report.pdf",
            Some("application/pdf"),
            b"%PDF report",
        ),
        sent(s, FavoriteKind::File, "Budget.xlsx", None, b"xlsx budget"),
        sent(
            s,
            FavoriteKind::File,
            "Notes.txt",
            Some("text/plain"),
            b"notes",
        ),
        sent(
            s,
            FavoriteKind::Video,
            "Party.mov",
            Some("video/quicktime"),
            b"mov party",
        ),
    ]
}

#[test]
fn a_mixed_batch_is_one_folder_with_every_file_under_its_real_name() {
    // Case: 2 photos + 3 documents + 1 video arrive; the Mac asks for the batch.
    // Expected: 6 paths in the order sent, all in one `named/batch-*` folder, real names and
    //           extensions, the same bytes as sent, hard links to History's files (no extra
    //           space), recorded as the batch on the clipboard; History's files untouched.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let files = s.files_for_clipboard(&ids, wall_ms()).unwrap();
    assert_eq!(
        names(&files),
        [
            "Beach.jpg",
            "Kids.HEIC",
            "Report.pdf",
            "Budget.xlsx",
            "Notes.txt",
            "Party.mov"
        ]
    );
    assert_eq!(files.iter().map(|f| f.clip_id).collect::<Vec<_>>(), ids);
    assert!(files.iter().all(|f| f.named));
    let dirs = batch_dirs(d.path());
    assert_eq!(dirs.len(), 1);
    assert!(files.iter().all(|f| f.path.parent().unwrap() == dirs[0]));
    let want: [&[u8]; 6] = [
        b"jpeg beach",
        b"heic kids",
        b"%PDF report",
        b"xlsx budget",
        b"notes",
        b"mov party",
    ];
    for (f, w) in files.iter().zip(want) {
        assert_eq!(std::fs::read(&f.path).unwrap(), w);
        let asset = s.clip_file(&f.clip_id).unwrap().unwrap();
        assert_eq!(std::fs::read(&asset).unwrap(), w);
        #[cfg(unix)]
        assert!(same_inode(&f.path, &asset));
    }
    let info = s.clipboard_batches();
    assert_eq!(info.current.as_deref(), Some(dirs[0].as_path()));
    assert!(info.pending.is_empty());
}

#[test]
fn one_file_and_fifty_files() {
    // Case: a batch of one PDF; then a batch of 50 files named "File 1.bin" … "File 50.bin".
    // Expected: one path for the first; 50 distinct existing paths in order for the second,
    //           and the first batch is now waiting for its grace period.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let one = sent(
        &s,
        FavoriteKind::File,
        "Ticket.pdf",
        Some("application/pdf"),
        b"ticket",
    );
    let t0 = wall_ms();
    let f1 = s.files_for_clipboard(&[one], t0).unwrap();
    assert_eq!(names(&f1), ["Ticket.pdf"]);
    let many: Vec<RecordId> = (1..=50)
        .map(|i| {
            sent(
                &s,
                FavoriteKind::File,
                &format!("File {i}.bin"),
                None,
                format!("bytes {i}").as_bytes(),
            )
        })
        .collect();
    let f50 = s.files_for_clipboard(&many, t0 + 1).unwrap();
    assert_eq!(f50.len(), 50);
    assert_eq!(
        names(&f50),
        (1..=50)
            .map(|i| format!("File {i}.bin"))
            .collect::<Vec<_>>()
    );
    for (i, f) in f50.iter().enumerate() {
        assert_eq!(
            std::fs::read(&f.path).unwrap(),
            format!("bytes {}", i + 1).as_bytes()
        );
    }
    let info = s.clipboard_batches();
    assert_eq!(
        info.current,
        Some(f50[0].path.parent().unwrap().to_path_buf())
    );
    assert_eq!(
        info.pending,
        vec![(f1[0].path.parent().unwrap().to_path_buf(), t0 + 1)]
    );
}

#[test]
fn duplicate_names_in_one_batch_are_made_unique() {
    // Case: two different photos both named "IMG_0001.HEIC", the same bytes sent twice under
    //       "Scan.pdf", and "img_0001.heic" in other case.
    // Expected: "IMG_0001.HEIC", "IMG_0001 2.HEIC", "Scan.pdf", "Scan 2.pdf",
    //           "img_0001 3.heic", each with its own bytes.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = vec![
        sent(
            &s,
            FavoriteKind::Image,
            "IMG_0001.HEIC",
            Some("image/heic"),
            b"first",
        ),
        sent(
            &s,
            FavoriteKind::Image,
            "IMG_0001.HEIC",
            Some("image/heic"),
            b"second",
        ),
        sent(&s, FavoriteKind::File, "Scan.pdf", None, b"same scan"),
        sent(&s, FavoriteKind::File, "Scan.pdf", None, b"same scan"),
        sent(
            &s,
            FavoriteKind::Image,
            "img_0001.heic",
            Some("image/heic"),
            b"third",
        ),
    ];
    let files = s.files_for_clipboard(&ids, wall_ms()).unwrap();
    assert_eq!(
        names(&files),
        [
            "IMG_0001.HEIC",
            "IMG_0001 2.HEIC",
            "Scan.pdf",
            "Scan 2.pdf",
            "img_0001 3.heic"
        ]
    );
    let bytes: Vec<Vec<u8>> = files
        .iter()
        .map(|f| std::fs::read(&f.path).unwrap())
        .collect();
    assert_eq!(
        bytes,
        [
            &b"first"[..],
            b"second",
            b"same scan",
            b"same scan",
            b"third"
        ]
    );
}

#[test]
fn unicode_spaces_unsafe_characters_and_missing_extensions() {
    // Case: names with Chinese characters and spaces, accents, "/" and ":" and a leading dot,
    //       and a video with no name or extension (video/mp4).
    // Expected: the names kept as written (only "/", ":" replaced, leading dot dropped);
    //           "Video.mp4" for the unnamed one.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = vec![
        sent(
            &s,
            FavoriteKind::Image,
            "家庭 照片 2026.jpg",
            Some("image/jpeg"),
            b"a",
        ),
        sent(&s, FavoriteKind::File, "Résumé final  v2.pdf", None, b"b"),
        sent(&s, FavoriteKind::File, "a/b:c.txt", None, b"c"),
        sent(&s, FavoriteKind::File, ".hidden notes.md", None, b"d"),
        sent(&s, FavoriteKind::Video, "", Some("video/mp4"), b"e"),
    ];
    let files = s.files_for_clipboard(&ids, wall_ms()).unwrap();
    assert_eq!(
        names(&files),
        [
            "家庭 照片 2026.jpg",
            "Résumé final  v2.pdf",
            "a-b-c.txt",
            "hidden notes.md",
            "Video.mp4"
        ]
    );
    for f in &files {
        assert!(f.path.is_file(), "{}", f.path.display());
    }
}

#[cfg(unix)]
#[test]
fn a_very_large_video_costs_no_extra_space() {
    // Case: a 6 GB video (sparse file standing in for the stored bytes) is in a batch.
    // Expected: its clipboard path is a hard link to the stored file (same inode), 6 GB long;
    //           the disk use of the data folder does not double.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let h = AssetHash([9; 32]);
    let asset = s.paths().asset(&h);
    std::fs::create_dir_all(asset.parent().unwrap()).unwrap();
    let f = std::fs::File::create(&asset).unwrap();
    f.set_len(6 << 30).unwrap();
    let id = s
        .add_sent_file(
            &OTHER,
            FavoriteKind::Video,
            "Wedding.mov",
            Some("video/quicktime"),
            6 << 30,
            &h,
            None,
        )
        .unwrap()
        .unwrap();
    let files = s.files_for_clipboard(&[id], wall_ms()).unwrap();
    assert_eq!(names(&files), ["Wedding.mov"]);
    assert_eq!(std::fs::metadata(&files[0].path).unwrap().len(), 6 << 30);
    assert!(same_inode(&files[0].path, &asset));
}

#[test]
fn text_local_and_missing_clips_are_left_out() {
    // Case: a batch asked for a sent text, a clip copied on this computer, a sent photo, an
    //       id that isn't in History and a sent file whose stored bytes are gone.
    // Expected: only the photo; a batch of only text records nothing and leaves the current
    //           batch on the clipboard.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let text = sent_text(&s, "Dinner at 7");
    let src = write_file(d.path(), "local.txt", b"local");
    let local = s
        .record_clip(NewClip {
            content: ClipContent::File {
                path: src,
                bookmark: None,
                name_only: false,
                byte_size: None,
            },
            source_app: None,
            copied_at_ms: None,
        })
        .unwrap()
        .unwrap();
    let photo = sent(
        &s,
        FavoriteKind::Image,
        "Cat.png",
        Some("image/png"),
        b"png cat",
    );
    let gone = sent(&s, FavoriteKind::File, "Gone.zip", None, b"zip gone");
    std::fs::remove_file(s.clip_file(&gone).unwrap().unwrap()).unwrap();
    let files = s
        .files_for_clipboard(&[text, local, photo, RecordId([3; 16]), gone], wall_ms())
        .unwrap();
    assert_eq!(names(&files), ["Cat.png"]);
    let current = s.clipboard_batches().current.unwrap();
    assert!(s
        .files_for_clipboard(&[text], wall_ms())
        .unwrap()
        .is_empty());
    assert_eq!(s.clipboard_batches().current, Some(current));
    assert_eq!(batch_dirs(d.path()).len(), 1);
}

#[test]
fn our_own_write_is_not_a_change_and_the_batch_stays_on_the_clipboard() {
    // Case: the batch is written; the app reports the count right after (41), then sees 41
    //       again (its own write), and a sweep runs a day later.
    // Expected: not replaced, nothing deleted, the files are still there.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    let files = s.files_for_clipboard(&ids, t).unwrap();
    s.clipboard_written(41).unwrap();
    assert!(!s.clipboard_changed(41, t + MIN).unwrap());
    let r = s.sweep_clipboard_batches(t + 24 * 60 * MIN).unwrap();
    assert_eq!(r.removed, 0);
    assert!(files.iter().all(|f| f.path.is_file()));
    assert!(s.clipboard_batches().current.is_some());
}

#[test]
fn the_next_copy_starts_a_15_minute_grace_then_only_the_batch_folder_goes() {
    // Case: batch written at count 41; the user copies something (count 42) at t; sweeps at
    //       t + 15 min − 1 ms and at t + 15 min.
    // Expected: marked replaced at t; still there before 15 min; deleted at 15 min (folder
    //           gone). History keeps all 6 rows with their stored files, Copy of a row still
    //           gives a named file, and nothing outside the batch folder changed.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t0 = wall_ms();
    let files = s.files_for_clipboard(&ids, t0).unwrap();
    s.clipboard_written(41).unwrap();
    let t = t0 + 2 * MIN;
    assert!(s.clipboard_changed(42, t).unwrap());
    // A second report of the same change does nothing more.
    assert!(!s.clipboard_changed(43, t + 1).unwrap());
    let dir = files[0].path.parent().unwrap().to_path_buf();
    assert_eq!(s.clipboard_batches().pending, vec![(dir.clone(), t)]);
    let assets_before = count_files(&s.paths().assets);
    let r = s
        .sweep_clipboard_batches(t + CLIPBOARD_GRACE_MS - 1)
        .unwrap();
    assert_eq!(r.removed, 0);
    assert!(files.iter().all(|f| f.path.is_file()));
    let r = s.sweep_clipboard_batches(t + CLIPBOARD_GRACE_MS).unwrap();
    assert_eq!(r.removed, 1);
    assert!(!dir.exists());
    assert!(s.clipboard_batches().current.is_none());
    assert!(s.clipboard_batches().pending.is_empty());
    assert_eq!(count_files(&s.paths().assets), assets_before);
    for id in &ids {
        let c = s.history().get(id).unwrap();
        assert!(c.sent);
        assert!(s.clip_file(id).unwrap().unwrap().is_file());
        let named = s.clip_file_named(id).unwrap().unwrap();
        assert!(named.is_file());
        assert!(named.starts_with(d.path().join("named")));
    }
    // Copy from History again: a new batch with the same name.
    let again = s.files_for_clipboard(&[ids[2]], wall_ms()).unwrap();
    assert_eq!(names(&again), ["Report.pdf"]);
}

#[test]
fn a_write_that_was_never_confirmed_is_replaced_by_any_change() {
    // Case: the batch is made but the app's write failed (no `clipboard_written`); the
    //       monitor then reports count 7.
    // Expected: replaced at that moment.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    s.files_for_clipboard(&ids, 1_000).unwrap();
    assert!(s.clipboard_changed(7, 2_000).unwrap());
    assert_eq!(s.clipboard_batches().pending.len(), 1);
    assert_eq!(s.clipboard_batches().pending[0].1, 2_000);
}

#[test]
fn a_new_batch_replaces_the_old_one_at_once() {
    // Case: batch A at t; batch B (a later send, or History's Copy) at t + 1 min.
    // Expected: A pending since t + 1 min, B current; at t + 1 min + 15 min A is deleted and B
    //           stays.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    let a = s.files_for_clipboard(&ids[..3], t).unwrap();
    s.clipboard_written(10).unwrap();
    let b = s.files_for_clipboard(&ids[3..], t + MIN).unwrap();
    s.clipboard_written(11).unwrap();
    let info = s.clipboard_batches();
    assert_eq!(
        info.current,
        Some(b[0].path.parent().unwrap().to_path_buf())
    );
    assert_eq!(
        info.pending,
        vec![(a[0].path.parent().unwrap().to_path_buf(), t + MIN)]
    );
    // The monitor then sees B's own write: nothing changes.
    assert!(!s.clipboard_changed(11, t + MIN + 1).unwrap());
    let r = s
        .sweep_clipboard_batches(t + MIN + CLIPBOARD_GRACE_MS)
        .unwrap();
    assert_eq!(r.removed, 1);
    assert!(!a[0].path.exists());
    assert!(b.iter().all(|f| f.path.is_file()));
}

#[test]
fn the_bookkeeping_survives_a_restart() {
    // Case: batch A replaced by batch B, then the app quits; it starts again and sees a
    //       clipboard count other than B's.
    // Expected: after reopening, A is still pending (same time), B current; the change marks
    //           B replaced; a sweep after both grace periods deletes both folders.
    let d = tempfile::tempdir().unwrap();
    let t = wall_ms();
    let (a_dir, b_dir) = {
        let s = open(d.path());
        let ids = six(&s);
        let a = s.files_for_clipboard(&ids[..2], t).unwrap();
        let b = s.files_for_clipboard(&ids[2..], t + MIN).unwrap();
        s.clipboard_written(99).unwrap();
        (
            a[0].path.parent().unwrap().to_path_buf(),
            b[0].path.parent().unwrap().to_path_buf(),
        )
    };
    let s = open(d.path());
    let info = s.clipboard_batches();
    assert_eq!(info.current, Some(b_dir.clone()));
    assert_eq!(info.pending, vec![(a_dir.clone(), t + MIN)]);
    // Same count as B's write: B is still on the clipboard (no reboot in between).
    assert!(!s.clipboard_changed(99, t + 2 * MIN).unwrap());
    assert!(s.clipboard_changed(3, t + 3 * MIN).unwrap());
    let r = s
        .sweep_clipboard_batches(t + 3 * MIN + CLIPBOARD_GRACE_MS)
        .unwrap();
    assert_eq!(r.removed, 2);
    assert!(!a_dir.exists() && !b_dir.exists());
}

#[test]
fn no_batch_means_a_change_writes_nothing() {
    // Case: a fresh store sees clipboard changes and sweeps.
    // Expected: nothing marked, no setting written, nothing removed.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    assert!(!s.clipboard_changed(5, wall_ms()).unwrap());
    assert_eq!(s.get_setting("clipboard.batches").unwrap(), None);
    assert_eq!(
        s.sweep_clipboard_batches(wall_ms()).unwrap(),
        Default::default()
    );
    assert_eq!(s.get_setting("clipboard.batches").unwrap(), None);
}

#[test]
fn removing_history_rows_takes_their_files_out_of_the_batch() {
    // Case: the batch is on the clipboard; the user removes the PDF from History, then clears
    //       History; sweeps run after each.
    // Expected: after Remove, the PDF's link is gone and the other 5 stay; after Clear, all
    //           links are gone (no link keeps removed bytes alive); the folder itself stays
    //           until the clipboard changes; the stored bytes are collected.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let files = s.files_for_clipboard(&ids, wall_ms()).unwrap();
    s.history().remove(&[ids[2]]).unwrap();
    let r = s.sweep_clipboard_batches(wall_ms()).unwrap();
    assert_eq!(r.files_removed, 1);
    assert!(!files[2].path.exists());
    assert_eq!(files.iter().filter(|f| f.path.exists()).count(), 5);
    s.history().clear().unwrap();
    let r = s.sweep_clipboard_batches(wall_ms()).unwrap();
    assert_eq!(r.files_removed, 5);
    assert!(files.iter().all(|f| !f.path.exists()));
    assert!(files[0].path.parent().unwrap().is_dir());
    s.run_maintenance(Some(wall_ms())).unwrap();
    assert_eq!(count_files(&s.paths().assets), 0);
}

#[cfg(unix)]
#[test]
fn unknown_old_batch_folders_go_and_young_ones_and_other_folders_stay() {
    // Case: under named/: an unknown batch folder 2 h old, an unknown one just made, a
    //       History copy folder `clip-*` 2 h old, and a user file next to them.
    // Expected: only the old unknown batch folder is removed.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let named = d.path().join("named");
    for n in ["batch-1-1-1", "batch-2-2-2", "clip-abcd"] {
        std::fs::create_dir_all(named.join(n)).unwrap();
        std::fs::write(named.join(n).join("x.jpg"), b"x").unwrap();
    }
    std::fs::write(named.join("keep.txt"), b"keep").unwrap();
    age_dir(&named.join("batch-1-1-1"), 7200);
    age_dir(&named.join("clip-abcd"), 7200);
    let r = s.sweep_clipboard_batches(wall_ms()).unwrap();
    assert_eq!(r.removed, 1);
    assert!(!named.join("batch-1-1-1").exists());
    assert!(named.join("batch-2-2-2").is_dir());
    assert!(named.join("clip-abcd").is_dir());
    assert!(named.join("keep.txt").is_file());
}

#[cfg(unix)]
#[test]
fn history_copy_links_never_remove_a_batch_still_on_the_clipboard() {
    // Case: a batch was put on the clipboard 2 h ago and is still there; History draws a
    //       thumbnail of another clip (`clip_file_named`, which removes hour-old `clip-*`
    //       folders).
    // Expected: the batch folder and its files are untouched.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let files = s.files_for_clipboard(&ids[..5], wall_ms()).unwrap();
    age_dir(files[0].path.parent().unwrap(), 7200);
    s.clip_file_named(&ids[5]).unwrap().unwrap();
    assert!(files.iter().all(|f| f.path.is_file()));
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_deleted_yet_is_retried() {
    // Case: the grace period is over but the folder can't be emptied (no write permission,
    //       like a file still open on Windows); later it can.
    // Expected: first sweep: retry 1, folder kept and still pending; second sweep removes it.
    use std::os::unix::fs::PermissionsExt;
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let files = s.files_for_clipboard(&ids, 0).unwrap();
    s.clipboard_changed(1, 0).unwrap();
    let dir = files[0].path.parent().unwrap().to_path_buf();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    let r = s.sweep_clipboard_batches(CLIPBOARD_GRACE_MS).unwrap();
    assert_eq!((r.removed, r.retry), (0, 1));
    assert!(dir.is_dir());
    assert_eq!(s.clipboard_batches().pending.len(), 1);
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let r = s.sweep_clipboard_batches(CLIPBOARD_GRACE_MS + MIN).unwrap();
    assert_eq!((r.removed, r.retry), (1, 0));
    assert!(!dir.exists());
}

#[test]
fn at_most_fifty_batches_are_remembered() {
    // Case: 60 batches in a row (each replaces the one before), no sweep in between.
    // Expected: 50 remembered (the 10 oldest replaced ones deleted at once), the newest is
    //           current, and exactly 50 batch folders exist.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let id = sent(&s, FavoriteKind::File, "A.txt", None, b"a");
    for i in 0..60u64 {
        s.files_for_clipboard(&[id], 1_000 + i).unwrap();
    }
    let info = s.clipboard_batches();
    assert_eq!(info.pending.len(), 49);
    assert!(info.current.is_some());
    assert_eq!(batch_dirs(d.path()).len(), 50);
}

// Sent one at a time: sends within a minute of the last one join the batch on the clipboard.

fn dir_of(f: &lp_store::ClipboardFile) -> PathBuf {
    f.path.parent().unwrap().to_path_buf()
}

#[test]
fn two_photos_sent_one_at_a_time_join_one_batch() {
    // Case: one photo is sent and written (count 5); a second photo is sent 7 s later.
    // Expected: the second call returns both files, the first one first, under their names, in
    //           the first batch's folder; it is the only batch (current, nothing pending); the
    //           new write (count 6) is ours, so seeing 6 replaces nothing; seeing 7 (another
    //           copy) replaces it.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    let a = s.files_for_sent_clipboard(&ids[..1], t).unwrap();
    assert_eq!(names(&a), ["Beach.jpg"]);
    s.clipboard_written(5).unwrap();
    let b = s.files_for_sent_clipboard(&ids[1..2], t + 7_000).unwrap();
    assert_eq!(names(&b), ["Beach.jpg", "Kids.HEIC"]);
    assert_eq!(b[0].clip_id, ids[0]);
    assert_eq!(b[1].clip_id, ids[1]);
    assert_eq!(dir_of(&b[0]), dir_of(&a[0]));
    assert_eq!(dir_of(&b[1]), dir_of(&a[0]));
    assert!(b.iter().all(|f| f.named && f.path.is_file()));
    assert_eq!(batch_dirs(d.path()).len(), 1);
    let info = s.clipboard_batches();
    assert_eq!(info.current, Some(dir_of(&a[0])));
    assert!(info.pending.is_empty());
    s.clipboard_written(6).unwrap();
    assert!(!s.clipboard_changed(6, t + 8_000).unwrap());
    assert!(s.clipboard_changed(7, t + 9_000).unwrap());
}

#[test]
fn the_minute_counts_from_the_last_send_and_ends_exactly_after_it() {
    // Case: sends at t, t + 50 s, t + 100 s (each under a minute after the one before), then one
    //       at exactly 60 s after that, then one 60.001 s after the last.
    // Expected: the first four make one growing batch (1, 2, 3, 4 files); the fifth starts a new
    //           batch with only its file, and the four-file batch is pending since then.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    let mut at = t;
    let mut last = Vec::new();
    for (i, gap) in [0, 50_000, 50_000, CLIPBOARD_JOIN_MS]
        .into_iter()
        .enumerate()
    {
        at += gap;
        last = s.files_for_sent_clipboard(&ids[i..i + 1], at).unwrap();
        s.clipboard_written(10 + i as i64).unwrap();
        assert_eq!(last.len(), i + 1, "send {i}");
    }
    let first_dir = dir_of(&last[0]);
    let e = s
        .files_for_sent_clipboard(&ids[4..5], at + CLIPBOARD_JOIN_MS + 1)
        .unwrap();
    assert_eq!(names(&e), ["Notes.txt"]);
    assert_ne!(dir_of(&e[0]), first_dir);
    let info = s.clipboard_batches();
    assert_eq!(info.current, Some(dir_of(&e[0])));
    assert_eq!(info.pending, vec![(first_dir, at + CLIPBOARD_JOIN_MS + 1)]);
}

#[test]
fn a_change_in_between_starts_a_new_batch() {
    // Case: one photo sent and written (5); the clipboard changes (another app, or FaveShare
    //       writing a text: 6); a second photo arrives 5 s later.
    // Expected: the second call returns only the new photo, in a new folder; the first batch is
    //           pending since the change.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    let a = s.files_for_sent_clipboard(&ids[..1], t).unwrap();
    s.clipboard_written(5).unwrap();
    assert!(s.clipboard_changed(6, t + 2_000).unwrap());
    let b = s.files_for_sent_clipboard(&ids[1..2], t + 5_000).unwrap();
    assert_eq!(names(&b), ["Kids.HEIC"]);
    assert_ne!(dir_of(&b[0]), dir_of(&a[0]));
    assert_eq!(
        s.clipboard_batches().pending,
        vec![(dir_of(&a[0]), t + 2_000)]
    );
}

#[test]
fn history_copies_never_join_and_are_never_joined() {
    // Case: (1) a sent photo, then History's Copy of a file 5 s later; (2) History's Copy, then
    //       a sent photo 5 s later.
    // Expected: (1) the copy is its own one-file batch and the sent one is pending; (2) the
    //           send is its own one-file batch too (a History copy takes no sends).
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    let a = s.files_for_sent_clipboard(&ids[..1], t).unwrap();
    s.clipboard_written(5).unwrap();
    let c = s.files_for_clipboard(&ids[2..3], t + 5_000).unwrap();
    assert_eq!(names(&c), ["Report.pdf"]);
    assert_ne!(dir_of(&c[0]), dir_of(&a[0]));
    s.clipboard_written(6).unwrap();
    let b = s.files_for_sent_clipboard(&ids[1..2], t + 10_000).unwrap();
    assert_eq!(names(&b), ["Kids.HEIC"]);
    assert_ne!(dir_of(&b[0]), dir_of(&c[0]));
    assert_eq!(s.clipboard_batches().pending.len(), 2);
}

#[test]
fn same_names_across_sends_get_a_number() {
    // Case: two different photos both named "IMG_0001.JPG" (different bytes) sent one at a time,
    //       then a third "img_0001.jpg".
    // Expected: "IMG_0001.JPG", "IMG_0001 2.JPG", "img_0001 3.jpg", each with its own bytes.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let p1 = sent(&s, FavoriteKind::Image, "IMG_0001.JPG", None, b"one");
    let p2 = sent(&s, FavoriteKind::Image, "IMG_0001.JPG", None, b"two");
    let p3 = sent(&s, FavoriteKind::Image, "img_0001.jpg", None, b"three");
    let t = wall_ms();
    s.files_for_sent_clipboard(&[p1], t).unwrap();
    s.files_for_sent_clipboard(&[p2], t + 1_000).unwrap();
    let all = s.files_for_sent_clipboard(&[p3], t + 2_000).unwrap();
    assert_eq!(
        names(&all),
        ["IMG_0001.JPG", "IMG_0001 2.JPG", "img_0001 3.jpg"]
    );
    assert_eq!(std::fs::read(&all[1].path).unwrap(), b"two");
    assert_eq!(std::fs::read(&all[2].path).unwrap(), b"three");
}

#[test]
fn a_send_with_no_file_leaves_the_batch_alone() {
    // Case: a photo batch is on the clipboard; then only a text is sent (no file qualifies).
    // Expected: an empty list; the photo batch is untouched (still current, same files, no new
    //           folder).
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let note = sent_text(&s, "Dinner at 7");
    let t = wall_ms();
    let a = s.files_for_sent_clipboard(&ids[..1], t).unwrap();
    assert!(s
        .files_for_sent_clipboard(&[note], t + 1_000)
        .unwrap()
        .is_empty());
    assert_eq!(s.clipboard_batches().current, Some(dir_of(&a[0])));
    assert!(a[0].path.is_file());
    assert_eq!(batch_dirs(d.path()).len(), 1);
}

#[test]
fn a_file_removed_from_history_is_left_out_when_the_next_one_joins() {
    // Case: two photos sent one at a time; the user removes the first from History and a sweep
    //       runs; a third file is sent within the minute.
    // Expected: the result is the second photo and the new file only.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    s.files_for_sent_clipboard(&ids[..1], t).unwrap();
    s.files_for_sent_clipboard(&ids[1..2], t + 1_000).unwrap();
    s.history().remove(&[ids[0]]).unwrap();
    s.sweep_clipboard_batches(t + 2_000).unwrap();
    let all = s.files_for_sent_clipboard(&ids[2..3], t + 3_000).unwrap();
    assert_eq!(names(&all), ["Kids.HEIC", "Report.pdf"]);
}

#[test]
fn joining_survives_a_restart() {
    // Case: a photo is sent and written (5); the app quits and starts again, sees count 5 (still
    //       ours) and a second photo arrives 20 s after the first.
    // Expected: it joins: both files in the first folder.
    let d = tempfile::tempdir().unwrap();
    let t = wall_ms();
    let (ids, first) = {
        let s = open(d.path());
        let ids = six(&s);
        let a = s.files_for_sent_clipboard(&ids[..1], t).unwrap();
        s.clipboard_written(5).unwrap();
        (ids, dir_of(&a[0]))
    };
    let s = open(d.path());
    assert!(!s.clipboard_changed(5, t + 10_000).unwrap());
    let b = s.files_for_sent_clipboard(&ids[1..2], t + 20_000).unwrap();
    assert_eq!(names(&b), ["Beach.jpg", "Kids.HEIC"]);
    assert_eq!(dir_of(&b[1]), first);
}

#[test]
fn the_joined_batch_is_swept_whole_after_its_grace() {
    // Case: three files sent one at a time, then another app copies; sweeps at the grace edge.
    // Expected: one folder; kept 1 ms before the 15 minutes are over, deleted with all three
    //           files at 15 minutes; History's files untouched.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ids = six(&s);
    let t = wall_ms();
    s.files_for_sent_clipboard(&ids[..1], t).unwrap();
    s.files_for_sent_clipboard(&ids[1..2], t + 1_000).unwrap();
    let all = s.files_for_sent_clipboard(&ids[2..3], t + 2_000).unwrap();
    s.clipboard_written(5).unwrap();
    assert!(s.clipboard_changed(6, t + 3_000).unwrap());
    let r = s
        .sweep_clipboard_batches(t + 3_000 + CLIPBOARD_GRACE_MS - 1)
        .unwrap();
    assert_eq!(r.removed, 0);
    assert!(all.iter().all(|f| f.path.is_file()));
    let r = s
        .sweep_clipboard_batches(t + 3_000 + CLIPBOARD_GRACE_MS)
        .unwrap();
    assert_eq!(r.removed, 1);
    assert!(all.iter().all(|f| !f.path.exists()));
    assert!(batch_dirs(d.path()).is_empty());
    for id in &ids[..3] {
        assert!(s.clip_file(id).unwrap().unwrap().is_file());
    }
}
