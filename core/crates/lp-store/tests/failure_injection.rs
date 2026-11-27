//! Failure injection: unreadable sources, read-only store folders, a panic inside a write
//! transaction. Every failure must leave the library exactly as it was.
//! Unix only: the cases use POSIX permission bits (chmod) to make files unreadable.
#![cfg(unix)]

mod common;

use common::*;
use lp_model::{AssetPresence, AssetStore, CoreError, FavoriteKind, RecordKind, SyncStore};
use lp_store::{ClipContent, HistoryPolicy, NewClip, StoredAs};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// Makes a path read-only (or unreadable) and restores its mode when dropped, so the
/// temporary directory can always be removed.
struct Mode {
    path: PathBuf,
    original: u32,
}

impl Mode {
    fn set(path: &Path, mode: u32) -> Mode {
        let original = std::fs::metadata(path).unwrap().permissions().mode();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        Mode {
            path: path.to_path_buf(),
            original,
        }
    }
}

impl Drop for Mode {
    fn drop(&mut self) {
        let _ =
            std::fs::set_permissions(&self.path, std::fs::Permissions::from_mode(self.original));
    }
}

/// File permissions do not restrict the superuser; these tests cannot inject the failure then.
fn is_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

#[test]
fn an_unreadable_source_file_is_source_missing_and_creates_nothing() {
    // Case: import a file the process may not read (mode 000).
    // Expected: Err(SourceMissing); no favorite, no change-log entry, nothing in assets/ or
    // import-tmp/. Once the file is readable again the import succeeds.
    if is_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "locked.pdf", b"cannot read me");
    {
        let _locked = Mode::set(&p, 0o000);
        assert_eq!(s.import_file(&p, None, None), Err(CoreError::SourceMissing));
        assert_eq!(s.library_counts().unwrap().all, 0);
        assert_eq!(seq(&s), 0);
        assert_eq!(count_files(&s.paths().assets), 0);
        assert_eq!(count_files(&s.paths().import_tmp), 0);
    }
    assert!(s.import_file(&p, None, None).is_ok());
}

#[test]
fn import_fails_cleanly_when_the_staging_folder_is_not_writable() {
    // Case: import-tmp/ is read-only (the copy cannot even start).
    // Expected: Err(Io); no favorite, no change-log entry, nothing in assets/.
    if is_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "a.bin", b"bytes");
    let _ro = Mode::set(&s.paths().import_tmp, 0o555);
    assert!(matches!(
        s.import_file(&p, None, None),
        Err(CoreError::Io(_))
    ));
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(seq(&s), 0);
    assert_eq!(count_files(&s.paths().assets), 0);
}

#[test]
fn import_rolls_back_when_the_file_cannot_be_moved_into_the_store() {
    // Case: assets/ is read-only, so the staged copy cannot be moved into place (the
    // failure happens inside the database transaction, after hashing).
    // Expected: Err(Io); the transaction is rolled back: no favorite, no change-log entry;
    // the staged temp file is removed; a thumbnail for an existing favorite fails the same
    // way and leaves that favorite unchanged. After the folder is writable again the import
    // works.
    if is_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let existing = s
        .import_file(&write_file(src.path(), "first.png", b"first"), None, None)
        .unwrap()
        .favorite_id;
    let before = s.favorite_record(&existing).unwrap();
    let n = seq(&s);
    let p = write_file(src.path(), "second.bin", b"second file");
    {
        let _ro = Mode::set(&s.paths().assets, 0o555);
        assert!(matches!(
            s.import_file(&p, None, None),
            Err(CoreError::Io(_))
        ));
        assert!(matches!(
            s.set_thumbnail(&existing, b"thumb"),
            Err(CoreError::Io(_))
        ));
        assert_eq!(s.library_counts().unwrap().all, 1);
        assert_eq!(seq(&s), n);
        assert_eq!(change_log_rows(&s), n as i64);
        assert_eq!(count_files(&s.paths().import_tmp), 0);
        assert_eq!(s.favorite_record(&existing).unwrap(), before);
    }
    let r = s.import_file(&p, None, None).unwrap();
    assert_eq!(
        std::fs::read(s.favorite_file_path(&r.favorite_id).unwrap().unwrap()).unwrap(),
        b"second file"
    );
}

#[test]
fn a_chunk_that_cannot_be_written_is_an_io_error_and_the_download_can_restart() {
    // Case: partial/ is read-only when the first chunk arrives.
    // Expected: Err(Io); presence stays Missing. With the folder writable again the same
    // chunk is accepted at offset 0 and the download verifies.
    if is_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let data = b"chunk data";
    let h = sha(data);
    {
        let _ro = Mode::set(&s.paths().partial, 0o555);
        assert!(matches!(s.write_chunk(&h, 0, data), Err(CoreError::Io(_))));
        assert_eq!(s.presence(&h), Ok(AssetPresence::Missing));
    }
    assert_eq!(s.write_chunk(&h, 0, data), Ok(()));
    assert_eq!(s.finish(&h, data.len() as u64), Ok(true));
}

#[test]
fn an_image_clip_that_cannot_be_cached_is_recorded_as_unavailable() {
    // Case: history-cache/ is read-only when an image is copied.
    // Expected: the clip is still recorded (kind Image, its size and type), but with no
    // cached copy: stored_as Expired and marked source-missing; starring it fails with
    // SourceMissing and creates nothing.
    if is_root() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let _ro = Mode::set(&s.paths().history_cache, 0o555);
    let id = s
        .history()
        .record(
            NewClip {
                content: ClipContent::Image {
                    bytes: vec![7; 100],
                    mime: "image/png".into(),
                },
                source_app: None,
                copied_at_ms: Some(1_764_079_402_000),
            },
            &HistoryPolicy::default(),
        )
        .unwrap()
        .unwrap();
    let c = s.history().get(&id).unwrap();
    assert_eq!(
        (
            c.kind,
            c.byte_size,
            c.stored_as,
            c.source_missing,
            c.cache_path
        ),
        (
            FavoriteKind::Image,
            Some(100),
            StoredAs::Expired,
            true,
            None
        )
    );
    assert_eq!(
        s.favorite_from_history(&id, None),
        Err(CoreError::SourceMissing)
    );
    assert_eq!(s.library_counts().unwrap().all, 0);
}

#[test]
fn a_panic_inside_a_write_transaction_rolls_back_and_the_store_keeps_working() {
    // Case: the merge function of merge_put panics after the store opened its transaction
    // (the store's writer lock is poisoned by the panic).
    // Expected: the panic propagates to the caller; nothing was written (record, sequence
    // number unchanged); the next calls on the same store work normally: a read, an edit
    // (seq + 1) and a new favorite (seq + 2).
    let dir = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let id = s
        .create_text(FavoriteKind::Text, Some("before"), "body", None)
        .unwrap();
    let before = s.favorite_record(&id).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = s.merge_put(RecordKind::Favorite, &id, &mut |_| panic!("merge blew up"));
    }));
    assert!(result.is_err(), "the panic reaches the caller");
    assert_eq!(s.favorite_record(&id).unwrap(), before);
    assert_eq!(seq(&s), 1);
    s.update(&id, Some("after"), None, None).unwrap();
    assert_eq!(s.favorite(&id).unwrap().summary.title, "after");
    assert_eq!(seq(&s), 2);
    s.create_text(FavoriteKind::Text, None, "still works", None)
        .unwrap();
    assert_eq!(seq(&s), 3);
    assert_eq!(s.library_counts().unwrap().all, 2);
}

#[test]
fn a_source_that_is_a_directory_or_missing_is_source_missing_for_every_entry_point() {
    // Case: import_file, import_file_with and favorite_from_history (resolved path) are
    // given a directory and a path that does not exist.
    // Expected: Err(SourceMissing) from each; nothing is created anywhere.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let clip = s
        .history()
        .record(
            NewClip {
                content: ClipContent::File {
                    path: src.path().join("gone.txt"),
                    bookmark: None,
                    name_only: false,
                    byte_size: None,
                },
                source_app: None,
                copied_at_ms: Some(1),
            },
            &HistoryPolicy {
                retention_days: 0,
                ..HistoryPolicy::default()
            },
        )
        .unwrap()
        .unwrap();
    for bad in [src.path().to_path_buf(), src.path().join("nope.bin")] {
        assert_eq!(
            s.import_file(&bad, None, None),
            Err(CoreError::SourceMissing)
        );
        assert_eq!(
            s.import_file_with(&bad, Default::default()),
            Err(CoreError::SourceMissing)
        );
        assert_eq!(
            s.favorite_from_history(&clip, Some(bad)),
            Err(CoreError::SourceMissing)
        );
    }
    assert_eq!(s.library_counts().unwrap().all, 0);
    assert_eq!(seq(&s), 0);
    assert_eq!(count_files(&s.paths().assets), 0);
    assert_eq!(count_files(&s.paths().import_tmp), 0);
}
