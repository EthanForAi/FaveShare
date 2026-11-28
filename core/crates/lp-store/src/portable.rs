//! File-system rules that differ between macOS/iOS, Android and Windows
//! (architecture-android-windows.md §3): file names valid on every platform, hard links that
//! fall back to copies, and renames that retry while another process holds the target open.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;
use unicode_normalization::UnicodeNormalization;

/// Longest exported name in UTF-16 code units (NTFS limit 255) and in UTF-8 bytes (APFS/ext4
/// limit 255). The stricter of the two applies.
const MAX_UNITS: usize = 255;

/// Device names Windows reserves (with or without an extension, any case).
const RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// A file name for `name` that is valid on Windows, macOS, iOS, Android and Linux:
/// NFC-normalised; `< > : " / \ | ? *` and control characters replaced by `-`; leading dots and
/// leading/trailing spaces and trailing dots removed; Windows reserved device names prefixed
/// with `_`; at most 255 UTF-8 bytes and 255 UTF-16 units, keeping a short extension. An empty
/// result becomes `fallback` (sanitised the same way, or `"file"` when that is empty too).
pub fn export_file_name(name: &str, fallback: &str) -> String {
    let n = clean(name);
    if !n.is_empty() {
        return n;
    }
    let f = clean(fallback);
    if f.is_empty() {
        "file".to_string()
    } else {
        f
    }
}

fn clean(name: &str) -> String {
    let nfc: String = name.nfc().collect();
    let mut s: String = nfc
        .chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '-',
            c if c.is_control() => '-',
            c => c,
        })
        .collect();
    s = s.trim_matches(' ').trim_start_matches('.').to_string();
    s = s.trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        return s;
    }
    let stem = s.split('.').next().unwrap_or("").trim_end_matches(' ');
    if RESERVED.iter().any(|r| r.eq_ignore_ascii_case(stem)) {
        s.insert(0, '_');
    }
    shorten(&s)
}

fn fits(s: &str) -> bool {
    s.len() <= MAX_UNITS && s.encode_utf16().count() <= MAX_UNITS
}

/// Cuts `s` to fit, keeping an extension of at most 16 characters.
fn shorten(s: &str) -> String {
    if fits(s) {
        return s.to_string();
    }
    let ext = match s.rfind('.') {
        Some(i) if i > 0 && s.len() - i <= 17 => &s[i..],
        _ => "",
    };
    let base = &s[..s.len() - ext.len()];
    let mut out = String::new();
    for c in base.chars() {
        let mut t = out.clone();
        t.push(c);
        t.push_str(ext);
        if !fits(&t) {
            break;
        }
        out.push(c);
    }
    let out = out.trim_end_matches(['.', ' ']).to_string();
    format!("{out}{ext}")
}

/// How [`link_or_copy`] produced the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkOutcome {
    /// A hard link (no extra space used).
    Linked,
    /// A full copy (the volume has no hard links, e.g. FAT/exFAT or some network drives).
    Copied,
}

/// Makes `dst` refer to the bytes of `src`: a hard link when the file system allows it,
/// otherwise a copy (written to a temporary name and renamed, so `dst` is never half written).
/// An existing `dst` is replaced.
pub fn link_or_copy(src: &Path, dst: &Path) -> io::Result<LinkOutcome> {
    link_or_copy_with(src, dst, |a, b| fs::hard_link(a, b))
}

/// [`link_or_copy`] with the hard-link step supplied by the caller (tests simulate volumes
/// without hard links with it).
#[doc(hidden)]
pub fn link_or_copy_with(
    src: &Path,
    dst: &Path,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<LinkOutcome> {
    if !src.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is not a file", src.display()),
        ));
    }
    match fs::remove_file(dst) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    match link(src, dst) {
        Ok(()) => return Ok(LinkOutcome::Linked),
        Err(e) if crate::util::is_no_space(&e) => return Err(e),
        Err(_) => {}
    }
    let tmp = dst.with_file_name(format!(
        ".{}.lpcopy",
        dst.file_name().and_then(|n| n.to_str()).unwrap_or("file")
    ));
    if let Err(e) = fs::copy(src, &tmp) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = rename_with_retry(&tmp, dst) {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(LinkOutcome::Copied)
}

/// Attempts and pause for [`rename_with_retry`]: about one second in all.
const RENAME_ATTEMPTS: u32 = 10;
const RENAME_PAUSE: Duration = Duration::from_millis(100);

/// `fs::rename`, retried briefly when the error is one Windows returns while another process
/// (an antivirus scanner, the indexer, a viewer) has the target open: access denied (5),
/// sharing violation (32) or lock violation (33). Other errors are returned at once. The
/// source is left in place on failure, so the caller never sees a half-written target.
pub fn rename_with_retry(from: &Path, to: &Path) -> io::Result<()> {
    rename_with_retry_using(from, to, RENAME_ATTEMPTS, RENAME_PAUSE, |a, b| {
        fs::rename(a, b)
    })
}

pub(crate) fn rename_with_retry_using(
    from: &Path,
    to: &Path,
    attempts: u32,
    pause: Duration,
    rename: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let mut n = 0;
    loop {
        match rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) if is_transient_rename_error(&e) && n + 1 < attempts => {
                n += 1;
                std::thread::sleep(pause);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Whether a rename error is the transient "target in use" kind (Windows codes 5, 32, 33).
pub(crate) fn is_transient_rename_error(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33))
        || e.kind() == io::ErrorKind::Interrupted
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    // ---- export_file_name ----

    #[test]
    fn plain_names_are_kept() {
        // Case: ordinary names with spaces, dots inside, Unicode and emoji.
        // Expected: each returned unchanged.
        for n in [
            "Holiday photo.jpg",
            "a.b.c.txt",
            "报告 2026.pdf",
            "🎉 party.png",
        ] {
            assert_eq!(export_file_name(n, "x"), n);
        }
    }

    #[test]
    fn windows_forbidden_characters_are_replaced() {
        // Case: a name containing each of < > : " / \ | ? * plus a tab and a NUL.
        // Expected: every one becomes "-": exactly "a-b-c-d-e-f-g-h-i-j-k-.txt".
        assert_eq!(
            export_file_name("a<b>c:d\"e/f\\g|h?i*j\tk\0.txt", "x"),
            "a-b-c-d-e-f-g-h-i-j-k-.txt"
        );
    }

    #[test]
    fn reserved_device_names_get_a_prefix() {
        // Case: CON, con.txt, Nul.tar.gz, COM1, lpt9.doc, and the near misses CONSOLE.txt, COM10.
        // Expected: the reserved ones are prefixed with "_"; the near misses are unchanged.
        assert_eq!(export_file_name("CON", "x"), "_CON");
        assert_eq!(export_file_name("con.txt", "x"), "_con.txt");
        assert_eq!(export_file_name("Nul.tar.gz", "x"), "_Nul.tar.gz");
        assert_eq!(export_file_name("COM1", "x"), "_COM1");
        assert_eq!(export_file_name("lpt9.doc", "x"), "_lpt9.doc");
        assert_eq!(export_file_name("CONSOLE.txt", "x"), "CONSOLE.txt");
        assert_eq!(export_file_name("COM10", "x"), "COM10");
    }

    #[test]
    fn trailing_dots_and_spaces_and_leading_dots_are_removed() {
        // Case: "  report. . ", ".hidden", "...", "name.txt.".
        // Expected: "report", "hidden", the fallback "fb", "name.txt".
        assert_eq!(export_file_name("  report. . ", "fb"), "report");
        assert_eq!(export_file_name(".hidden", "fb"), "hidden");
        assert_eq!(export_file_name("...", "fb"), "fb");
        assert_eq!(export_file_name("name.txt.", "fb"), "name.txt");
    }

    #[test]
    fn empty_names_use_the_fallback_or_file() {
        // Case: an empty name with fallback "01ABC"; an empty name with fallback "  "; a name of
        // only spaces with fallback "CON".
        // Expected: "01ABC", "file", "_CON".
        assert_eq!(export_file_name("", "01ABC"), "01ABC");
        assert_eq!(export_file_name("", "  "), "file");
        assert_eq!(export_file_name("   ", "CON"), "_CON");
    }

    #[test]
    fn macos_nfd_names_become_nfc() {
        // Case: "Cafe\u{301}.txt" (decomposed é as macOS stores it).
        // Expected: "Caf\u{e9}.txt" (precomposed), 8 characters.
        let out = export_file_name("Cafe\u{301}.txt", "x");
        assert_eq!(out, "Caf\u{e9}.txt");
        assert_eq!(out.chars().count(), 8);
    }

    #[test]
    fn long_names_are_cut_keeping_the_extension() {
        // Case: 300 ASCII letters + ".pdf"; 200 CJK characters (3 UTF-8 bytes each) + ".txt";
        // 200 emoji (2 UTF-16 units, 4 bytes each) + ".png".
        // Expected: each ends with its extension and fits 255 UTF-8 bytes and 255 UTF-16 units;
        // exactly 255, 253 and 252 bytes long.
        let a = export_file_name(&format!("{}.pdf", "a".repeat(300)), "x");
        assert!(a.ends_with(".pdf"));
        assert_eq!(a.len(), 255);
        let c = export_file_name(&format!("{}.txt", "报".repeat(200)), "x");
        assert!(c.ends_with(".txt"));
        assert!(c.len() <= 255 && c.encode_utf16().count() <= 255);
        assert_eq!(c.len(), 83 * 3 + 4); // 83 CJK characters fit beside ".txt"
        let e = export_file_name(&format!("{}.png", "🎉".repeat(200)), "x");
        assert!(e.ends_with(".png"));
        assert_eq!(e.len(), 62 * 4 + 4); // 62 emoji fit beside ".png"
    }

    // ---- link_or_copy ----

    #[test]
    fn link_or_copy_links_on_a_normal_volume() {
        // Case: a source file and a destination in the same temp directory.
        // Expected: Linked; the destination has the same bytes; writing through the source is
        // visible at the destination (same inode).
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("asset");
        fs::write(&src, b"hello").unwrap();
        let dst = d.path().join("Hello.txt");
        assert_eq!(link_or_copy(&src, &dst).unwrap(), LinkOutcome::Linked);
        assert_eq!(fs::read(&dst).unwrap(), b"hello");
        fs::write(&src, b"world").unwrap();
        assert_eq!(fs::read(&dst).unwrap(), b"world");
    }

    #[test]
    fn link_or_copy_falls_back_to_a_copy_when_links_fail() {
        // Case: the link step fails with "unsupported" (as on FAT/exFAT); an old destination
        // file exists.
        // Expected: Copied; the destination holds the source bytes; no temporary file is left.
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("asset");
        fs::write(&src, b"bytes").unwrap();
        let dst = d.path().join("Name.bin");
        fs::write(&dst, b"old").unwrap();
        let out = link_or_copy_with(&src, &dst, |_, _| {
            Err(io::Error::new(io::ErrorKind::Unsupported, "no links"))
        })
        .unwrap();
        assert_eq!(out, LinkOutcome::Copied);
        assert_eq!(fs::read(&dst).unwrap(), b"bytes");
        let names: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }

    #[test]
    fn link_or_copy_reports_a_missing_source() {
        // Case: the source does not exist.
        // Expected: Err with kind NotFound; no destination is created.
        let d = tempfile::tempdir().unwrap();
        let dst = d.path().join("x");
        let e = link_or_copy(&d.path().join("missing"), &dst).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(!dst.exists());
    }

    // ---- rename_with_retry ----

    #[test]
    fn rename_retries_interrupted_then_succeeds() {
        // Case: the rename fails twice with Interrupted, then succeeds.
        // Expected: Ok after exactly 3 attempts.
        let calls = Cell::new(0);
        let r = rename_with_retry_using(
            Path::new("a"),
            Path::new("b"),
            10,
            Duration::ZERO,
            |_, _| {
                calls.set(calls.get() + 1);
                if calls.get() < 3 {
                    Err(io::Error::from(io::ErrorKind::Interrupted))
                } else {
                    Ok(())
                }
            },
        );
        assert!(r.is_ok());
        assert_eq!(calls.get(), 3);
    }

    #[test]
    fn rename_gives_up_after_the_attempts() {
        // Case: the rename always fails with Interrupted; 4 attempts allowed.
        // Expected: Err(Interrupted) after exactly 4 attempts.
        let calls = Cell::new(0);
        let r =
            rename_with_retry_using(Path::new("a"), Path::new("b"), 4, Duration::ZERO, |_, _| {
                calls.set(calls.get() + 1);
                Err(io::Error::from(io::ErrorKind::Interrupted))
            });
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::Interrupted);
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn rename_does_not_retry_other_errors() {
        // Case: the rename fails with NotFound.
        // Expected: Err(NotFound) after exactly 1 attempt.
        let calls = Cell::new(0);
        let r = rename_with_retry_using(
            Path::new("a"),
            Path::new("b"),
            10,
            Duration::ZERO,
            |_, _| {
                calls.set(calls.get() + 1);
                Err(io::Error::from(io::ErrorKind::NotFound))
            },
        );
        assert_eq!(r.unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn windows_in_use_codes_are_transient_only_on_windows() {
        // Case: raw OS errors 5, 32, 33 and 2.
        // Expected: 5/32/33 transient on Windows builds, not elsewhere (on Unix 5 is EIO);
        // 2 is never transient.
        for c in [5, 32, 33] {
            assert_eq!(
                is_transient_rename_error(&io::Error::from_raw_os_error(c)),
                cfg!(windows),
                "code {c}"
            );
        }
        assert!(!is_transient_rename_error(&io::Error::from_raw_os_error(2)));
    }

    #[test]
    fn rename_with_retry_moves_a_real_file() {
        // Case: a real file renamed over an existing target.
        // Expected: Ok; the target holds the new bytes; the source is gone.
        let d = tempfile::tempdir().unwrap();
        let a = d.path().join("a");
        let b = d.path().join("b");
        fs::write(&a, b"new").unwrap();
        fs::write(&b, b"old").unwrap();
        rename_with_retry(&a, &b).unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"new");
        assert!(!a.exists());
    }
}
