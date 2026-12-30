//! Files whose name doesn't say what they are: WeChat shares its pictures as "64.pic_hd" /
//! "12.pic" (PNG or JPEG inside). On 2026-12-13 such a picture shared from WeChat to the iPhone
//! was saved as an unknown file ("64.pic_hd", application/octet-stream) and didn't show as a
//! picture on any device. The import now looks at the first bytes when the name and the caller
//! say nothing.

mod common;

use common::*;
use lp_model::FavoriteKind;
use lp_store::{ImportOptions, Store};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR\0\0\x04b\0\0\x05z\x08\x02\0\0\0";
const JPEG: &[u8] = &[
    0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0, 1, 1, 0,
];
const HEIC: &[u8] = b"\0\0\0\x18ftypheic\0\0\0\0mif1heic";
const MP4: &[u8] = b"\0\0\0\x20ftypisom\0\0\x02\0isomiso2avc1mp41";
const MOV: &[u8] = b"\0\0\0\x14ftypqt  \0\0\x02\0qt  ";
const WXGF: &[u8] = b"wxgf\x01\x02\x03\x04 WeChat's own picture format";

/// (kind, title, filename, mime).
type Row = (FavoriteKind, String, String, String);

/// (kind, title, filename, mime) of a fresh import.
fn imported(s: &Store, path: &std::path::Path, opts: ImportOptions) -> Row {
    let id = s.import_file_with(path, opts).unwrap().favorite_id;
    let d = s.favorite(&id).unwrap();
    (
        d.summary.kind,
        d.summary.title.clone(),
        d.summary.filename.clone().unwrap(),
        d.summary.mime.clone().unwrap(),
    )
}

fn row(kind: FavoriteKind, title: &str, filename: &str, mime: &str) -> Row {
    (kind, title.into(), filename.into(), mime.into())
}

#[test]
fn a_wechat_picture_is_saved_as_a_picture() {
    // Case: the file from the bug: PNG bytes named "64.pic_hd", no title, no MIME type (what the
    // iPhone's share-sheet inbox passes).
    // Expected: kind Image, image/png, file name and title "64.png" (the meaningless ".pic_hd"
    // replaced, so other apps that go by the name open it as a picture too).
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "64.pic_hd", PNG);
    assert_eq!(
        imported(&s, &p, Default::default()),
        row(FavoriteKind::Image, "64.png", "64.png", "image/png")
    );
}

#[test]
fn unknown_names_are_recognized_by_their_bytes() {
    // Case: one import per row: name, bytes.
    // Expected: the kind, title, file name and MIME type in the row.
    use FavoriteKind::*;
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let rows: Vec<(&str, &[u8], Row)> = vec![
        ("12.pic", JPEG, row(Image, "12.jpg", "12.jpg", "image/jpeg")),
        (
            "IMG",
            HEIC,
            row(Image, "IMG.heic", "IMG.heic", "image/heic"),
        ),
        (
            "clip.dat",
            MP4,
            row(Video, "clip.mp4", "clip.mp4", "video/mp4"),
        ),
        (
            "movie.video_hd",
            MOV,
            row(Video, "movie.mov", "movie.mov", "video/quicktime"),
        ),
        (
            "scan.bin",
            b"%PDF-1.7\n%\xe2\xe3",
            row(File, "scan.pdf", "scan.pdf", "application/pdf"),
        ),
        (
            "anim.pic",
            b"GIF89a\x01\0\x01\0",
            row(Image, "anim.gif", "anim.gif", "image/gif"),
        ),
        // A name that is only an extension keeps it and gains the real one.
        (".pic", PNG, row(Image, ".pic.png", ".pic.png", "image/png")),
    ];
    for (name, bytes, want) in rows {
        let p = write_file(src.path(), name, bytes);
        assert_eq!(imported(&s, &p, Default::default()), want, "{name}");
    }
}

#[test]
fn what_is_not_recognized_stays_an_unknown_file() {
    // Case: WeChat's own "wxgf" picture format named "7.pic"; plain text named "notes.pic"; an
    // empty file named "empty.pic_hd"; a 3-byte file "x.pic" holding "\x89PN" (a cut-off PNG
    // signature).
    // Expected: each stays kind File, application/octet-stream, with its own name as file name
    // and title (nothing is renamed on a guess).
    use FavoriteKind::*;
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for (name, bytes) in [
        ("7.pic", WXGF),
        ("notes.pic", b"hello, not a picture".as_slice()),
        ("empty.pic_hd", b"".as_slice()),
        ("x.pic", b"\x89PN".as_slice()),
    ] {
        let p = write_file(src.path(), name, bytes);
        assert_eq!(
            imported(&s, &p, Default::default()),
            row(File, name, name, "application/octet-stream"),
            "{name}"
        );
    }
}

#[test]
fn a_known_name_or_a_given_type_wins_over_the_bytes() {
    // Case: PNG bytes named "readme.txt"; PNG bytes named "photo.jpg"; PNG bytes named "64.pic_hd"
    // with MIME type image/jpeg from the caller; PNG bytes "64.pic_hd" with the caller's
    // application/octet-stream; PNG bytes "64.pic_hd" with an empty MIME type.
    // Expected: text/plain File "readme.txt" and image/jpeg Image "photo.jpg" (the name says what
    // it is, as before); image/jpeg Image "64.pic_hd" (the caller's type is kept, as before);
    // the last two say nothing, so the bytes decide: Image image/png "64.png".
    use FavoriteKind::*;
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let with_mime = |m: &str| ImportOptions {
        mime: Some(m.into()),
        ..Default::default()
    };
    let rows: Vec<(&str, ImportOptions, Row)> = vec![
        (
            "readme.txt",
            Default::default(),
            row(File, "readme.txt", "readme.txt", "text/plain"),
        ),
        (
            "photo.jpg",
            Default::default(),
            row(Image, "photo.jpg", "photo.jpg", "image/jpeg"),
        ),
        (
            "64.pic_hd",
            with_mime("image/jpeg"),
            row(Image, "64.pic_hd", "64.pic_hd", "image/jpeg"),
        ),
        (
            "64.pic_hd",
            with_mime("application/octet-stream"),
            row(Image, "64.png", "64.png", "image/png"),
        ),
        (
            "64.pic_hd",
            with_mime(""),
            row(Image, "64.png", "64.png", "image/png"),
        ),
    ];
    for (name, opts, want) in rows {
        let p = write_file(src.path(), name, PNG);
        assert_eq!(imported(&s, &p, opts), want, "{name}");
    }
}

#[test]
fn a_given_title_and_file_name_are_respected() {
    // Case: PNG bytes "64.pic_hd" imported with title "Receipt"; the same bytes from a temp path
    // "x.tmp" with file name "64.pic_hd" given by the caller.
    // Expected: title "Receipt", file name "64.png"; then title and file name "64.png" (the
    // caller's file name is the one corrected). Both are Image image/png, and the second import
    // reports that the same bytes are already saved.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "64.pic_hd", PNG);
    let first = s
        .import_file_with(
            &p,
            ImportOptions {
                title: Some("Receipt".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let d = s.favorite(&first.favorite_id).unwrap();
    assert_eq!(
        (
            d.summary.kind,
            d.summary.title.as_str(),
            d.summary.filename.as_deref(),
            d.summary.mime.as_deref()
        ),
        (
            FavoriteKind::Image,
            "Receipt",
            Some("64.png"),
            Some("image/png")
        )
    );

    let tmp = write_file(src.path(), "x.tmp", PNG);
    let second = s
        .import_file_with(
            &tmp,
            ImportOptions {
                filename: Some("64.pic_hd".into()),
                ..Default::default()
            },
        )
        .unwrap();
    let d = s.favorite(&second.favorite_id).unwrap();
    assert_eq!(
        (
            d.summary.kind,
            d.summary.title.as_str(),
            d.summary.filename.as_deref(),
            d.summary.mime.as_deref()
        ),
        (
            FavoriteKind::Image,
            "64.png",
            Some("64.png"),
            Some("image/png")
        )
    );
    assert_eq!(
        second.already_in.map(|h| h.favorite_id),
        Some(first.favorite_id)
    );
}

#[test]
fn a_sniffed_picture_lists_as_a_picture() {
    // Case: PNG "64.pic_hd" imported, then the library listing read.
    // Expected: the listing shows it with kind Image (the apps draw picture rows and thumbnails
    // from the kind), and searching "64" finds it under its new name.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let p = write_file(src.path(), "64.pic_hd", PNG);
    let id = s.import_file(&p, None, None).unwrap().favorite_id;
    let found = s.search("64", 10).unwrap();
    let mine = found
        .iter()
        .find(|f| f.id == id)
        .expect("found by its new name");
    assert_eq!(mine.kind, FavoriteKind::Image);
    assert_eq!(mine.filename.as_deref(), Some("64.png"));
}

#[test]
fn a_format_with_its_own_extension_keeps_its_name() {
    // Case: files whose real format starts like another one: RAW photos (TIFF bytes; iPhone
    // ProRAW is ".DNG"), an Illustrator file (PDF bytes), the first part of a split video.
    // Expected: saved under their own name as before the bytes were looked at: renaming
    // "IMG_1.DNG" to "IMG_1.tiff" would stop the right app from opening it.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    let tiff: &[u8] = b"II*\0\x08\0\0\0\x0c\0\0\x01\x03\0";
    for (name, bytes) in [
        ("IMG_1.DNG", tiff),
        ("DSC_2.nef", tiff),
        ("logo.ai", b"%PDF-1.7\n%\xe2\xe3".as_slice()),
        ("film.mkv.001", b"\x1A\x45\xDF\xA3\x01matroska".as_slice()),
    ] {
        let p = write_file(src.path(), name, bytes);
        assert_eq!(
            imported(&s, &p, Default::default()),
            row(FavoriteKind::File, name, name, "application/octet-stream"),
            "{name}"
        );
    }
}

#[test]
fn a_dot_inside_a_title_is_not_an_extension() {
    // Case: PNG bytes named "Mr. Smith at school" and "1.照片" (no extension, but a dot).
    // Expected: the whole name is kept and ".png" added.
    let dir = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(dir.path());
    for (name, want) in [
        ("Mr. Smith at school", "Mr. Smith at school.png"),
        ("1.照片", "1.照片.png"),
    ] {
        let p = write_file(src.path(), name, PNG);
        assert_eq!(
            imported(&s, &p, Default::default()),
            row(FavoriteKind::Image, want, want, "image/png"),
            "{name}"
        );
    }
}
