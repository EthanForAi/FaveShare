//! Small helpers: error mapping, locking, file-system utilities, text helpers.

use lp_model::{AssetHash, CoreError, FavoriteKind, Result};
use sha2::{Digest, Sha256};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::Path;
use std::sync::{Mutex, MutexGuard};

/// Converts `rusqlite` results into [`CoreError::Db`].
pub(crate) trait DbExt<T> {
    fn db(self) -> Result<T>;
}

impl<T> DbExt<T> for rusqlite::Result<T> {
    fn db(self) -> Result<T> {
        self.map_err(|e| CoreError::Db(e.to_string()))
    }
}

/// Lock a mutex, recovering from poisoning (a panicking writer rolls its transaction back).
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn io_err(e: io::Error) -> CoreError {
    if is_no_space(&e) {
        CoreError::NoSpace { needed: 0 }
    } else {
        CoreError::Io(e.to_string())
    }
}

/// Whether an I/O error means the disk (or quota) is full.
pub(crate) fn is_no_space(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(code) if code == libc::ENOSPC || code == libc::EDQUOT)
}

/// Free bytes available to this process on the volume holding `path`.
pub(crate) fn free_space(path: &Path) -> Result<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let c = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| CoreError::Invalid("path contains NUL".into()))?;
    // SAFETY: `statvfs` only writes into the zeroed struct we pass; `c` is a valid C string.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(c.as_ptr(), &mut s) != 0 {
            return Err(CoreError::Io(io::Error::last_os_error().to_string()));
        }
        #[allow(clippy::unnecessary_cast)]
        Ok((s.f_bavail as u64).saturating_mul(s.f_frsize as u64))
    }
}

/// fsync a directory so a rename inside it is durable.
pub(crate) fn fsync_dir(dir: &Path) -> Result<()> {
    match File::open(dir) {
        Ok(f) => {
            // Some file systems refuse fsync on directories; that is not fatal.
            let _ = f.sync_all();
            Ok(())
        }
        Err(e) => Err(io_err(e)),
    }
}

/// Total size of regular files below `dir` (0 if it does not exist).
pub(crate) fn dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(rd) = fs::read_dir(dir) else { return 0 };
    for e in rd.flatten() {
        let Ok(md) = e.metadata() else { continue };
        if md.is_dir() {
            total += dir_size(&e.path());
        } else {
            total += md.len();
        }
    }
    total
}

pub(crate) fn file_len(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.len())
}

pub(crate) fn sha256(bytes: &[u8]) -> AssetHash {
    AssetHash(Sha256::digest(bytes).into())
}

/// Stream a file through SHA-256. Returns the hash and the byte count.
pub(crate) fn hash_file(path: &Path) -> Result<(AssetHash, u64)> {
    let mut f = File::open(path).map_err(io_err)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut n_total = 0u64;
    loop {
        let n = f.read(&mut buf).map_err(io_err)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        n_total += n as u64;
    }
    Ok((AssetHash(h.finalize().into()), n_total))
}

/// Kind and MIME type from a file name's extension.
pub(crate) fn detect_kind(filename: &str) -> (FavoriteKind, &'static str) {
    let ext = Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    use FavoriteKind::*;
    match ext.as_str() {
        "png" => (Image, "image/png"),
        "jpg" | "jpeg" => (Image, "image/jpeg"),
        "gif" => (Image, "image/gif"),
        "heic" => (Image, "image/heic"),
        "heif" => (Image, "image/heif"),
        "webp" => (Image, "image/webp"),
        "bmp" => (Image, "image/bmp"),
        "tif" | "tiff" => (Image, "image/tiff"),
        "svg" => (Image, "image/svg+xml"),
        "mp4" => (Video, "video/mp4"),
        "m4v" => (Video, "video/x-m4v"),
        "mov" => (Video, "video/quicktime"),
        "avi" => (Video, "video/x-msvideo"),
        "mkv" => (Video, "video/x-matroska"),
        "webm" => (Video, "video/webm"),
        "pdf" => (File, "application/pdf"),
        "txt" => (File, "text/plain"),
        "md" => (File, "text/markdown"),
        "csv" => (File, "text/csv"),
        "json" => (File, "application/json"),
        "zip" => (File, "application/zip"),
        "doc" => (File, "application/msword"),
        "docx" => (
            File,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
        "xls" => (File, "application/vnd.ms-excel"),
        "xlsx" => (
            File,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        "ppt" => (File, "application/vnd.ms-powerpoint"),
        "pptx" => (
            File,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
        "key" => (File, "application/x-iwork-keynote-sffkey"),
        "pages" => (File, "application/x-iwork-pages-sffpages"),
        "numbers" => (File, "application/x-iwork-numbers-sffnumbers"),
        "mp3" => (File, "audio/mpeg"),
        "m4a" => (File, "audio/mp4"),
        "wav" => (File, "audio/wav"),
        _ => (File, "application/octet-stream"),
    }
}

/// Kind for a MIME type (used when no file name is known).
pub(crate) fn kind_for_mime(mime: &str) -> FavoriteKind {
    if mime.starts_with("image/") {
        FavoriteKind::Image
    } else if mime.starts_with("video/") {
        FavoriteKind::Video
    } else {
        FavoriteKind::File
    }
}

pub(crate) fn ext_for_mime(mime: &str) -> &'static str {
    match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/heic" => "heic",
        "image/webp" => "webp",
        "image/tiff" => "tiff",
        "image/bmp" => "bmp",
        _ => "bin",
    }
}

/// First `n` characters of `s`.
pub(crate) fn prefix_chars(s: &str, n: usize) -> &str {
    match s.char_indices().nth(n) {
        Some((i, _)) => &s[..i],
        None => s,
    }
}

/// Longest default title, in characters (before the "…").
pub(crate) const TITLE_MAX_CHARS: usize = 40;

/// Title derived from a body: its first non-empty line. A line longer than
/// [`TITLE_MAX_CHARS`] is cut at the last word boundary that keeps at least half of that length
/// (a hard cut for text without spaces, such as Chinese or a URL), trailing punctuation and spaces
/// are dropped and "…" is appended.
pub(crate) fn derive_title(body: &str) -> String {
    let line = body
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= TITLE_MAX_CHARS {
        return line;
    }
    let hard = prefix_chars(&line, TITLE_MAX_CHARS);
    // The character right after the cut: a space or punctuation means the cut is on a boundary.
    let on_boundary = line[hard.len()..]
        .chars()
        .next()
        .is_some_and(|c| !c.is_alphanumeric());
    let cut = if on_boundary {
        hard
    } else {
        match hard.rfind(' ') {
            Some(i) if hard[..i].chars().count() >= TITLE_MAX_CHARS / 2 => &hard[..i],
            _ => hard,
        }
    };
    let cut = cut.trim_end_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                ',' | ';' | ':' | '-' | '–' | '—' | '.' | '，' | '、' | '；' | '：'
            )
    });
    format!("{cut}…")
}

/// Lower-cased text with whitespace runs collapsed, for duplicate detection.
pub(crate) fn normalize_text(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Escape `%`, `_` and `\` for `LIKE … ESCAPE '\'`.
pub(crate) fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        if matches!(c, '%' | '_' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// A UTC date-time stamp like `2026-11-25 14.03.22` (used for generated file names).
pub(crate) fn utc_stamp(ms: u64) -> String {
    let secs = ms / 1000;
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil-from-days (Howard Hinnant).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02} {:02}.{:02}.{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titles_and_prefixes() {
        assert_eq!(derive_title("\n  hello world \nsecond"), "hello world");
        assert_eq!(prefix_chars("销售季度报告", 2), "销售");
        let long = "x".repeat(100);
        assert_eq!(derive_title(&long).chars().count(), TITLE_MAX_CHARS + 1);
        // Short lines are kept whole (whitespace runs collapsed).
        assert_eq!(
            derive_title("Studio is open   Saturday"),
            "Studio is open Saturday"
        );
        // Long lines end at a word boundary with "…".
        let t = derive_title(
            "Studio is open Saturday from 10am to 4pm, closed on Sunday and holidays.",
        );
        assert_eq!(t, "Studio is open Saturday from 10am to 4pm…");
        assert!(t.chars().count() <= TITLE_MAX_CHARS + 1);
        let t = derive_title("The quarterly report for the northern region is attached here");
        assert_eq!(t, "The quarterly report for the northern…");
        // No spaces (Chinese, URLs): a hard cut.
        let zh = "周三下午两点和客户开会讨论春季目录的设计方案以及下一季度的推广计划还有预算和人员安排的问题需要确认";
        assert_eq!(
            derive_title(zh),
            format!("{}…", prefix_chars(zh, TITLE_MAX_CHARS))
        );
        assert_eq!(normalize_text("  Hello\n\tWORLD  "), "hello world");
        assert_eq!(like_escape("50%_a\\"), "50\\%\\_a\\\\");
    }

    #[test]
    fn stamp() {
        assert_eq!(utc_stamp(0), "1970-01-01 00.00.00");
        assert_eq!(utc_stamp(1_764_000_000_000), "2025-11-24 16.00.00");
    }

    #[test]
    fn kinds() {
        assert_eq!(detect_kind("A.PNG").0, FavoriteKind::Image);
        assert_eq!(detect_kind("demo.mov").0, FavoriteKind::Video);
        assert_eq!(detect_kind("report.pdf").1, "application/pdf");
        assert_eq!(detect_kind("noext").0, FavoriteKind::File);
    }
}
