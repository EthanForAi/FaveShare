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
    let Some(code) = e.raw_os_error() else {
        return false;
    };
    #[cfg(unix)]
    {
        code == libc::ENOSPC || code == libc::EDQUOT
    }
    #[cfg(windows)]
    {
        is_windows_disk_full_code(code)
    }
}

/// Windows `ERROR_HANDLE_DISK_FULL` (39) and `ERROR_DISK_FULL` (112).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_windows_disk_full_code(code: i32) -> bool {
    code == 39 || code == 112
}

/// Free bytes available to this process on the volume holding `path`.
#[cfg(unix)]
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

/// Free bytes available to this process (honouring quotas) on the volume holding `path`.
#[cfg(windows)]
pub(crate) fn free_space(path: &Path) -> Result<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(CoreError::Invalid("path contains NUL".into()));
    }
    if !path.exists() {
        return Err(CoreError::Io(format!("{} does not exist", path.display())));
    }
    wide.push(0);
    let mut avail: u64 = 0;
    // SAFETY: `wide` is NUL-terminated; the out pointers are valid or null.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &mut avail,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(CoreError::Io(io::Error::last_os_error().to_string()));
    }
    Ok(avail)
}

/// fsync a directory so a rename inside it is durable.
#[cfg(not(windows))]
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

/// Windows: `File::open` cannot open a directory ("Access is denied") and NTFS journals
/// renames itself, so there is nothing to flush; only check that the directory exists.
#[cfg(windows)]
pub(crate) fn fsync_dir(dir: &Path) -> Result<()> {
    if dir.is_dir() {
        Ok(())
    } else {
        Err(CoreError::Io(format!(
            "{} is not a directory",
            dir.display()
        )))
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

/// Kind, MIME type and extension found by [`sniff_kind`].
pub(crate) type Sniffed = (FavoriteKind, &'static str, &'static str);

/// Kind, MIME type and extension of a picture, video or PDF recognized from its first bytes.
///
/// For files whose name says nothing: WeChat shares its pictures as "64.pic_hd" / "12.pic" files
/// (PNG or JPEG inside), so the extension alone saved them as an unknown file (2026-12-13).
/// `None` for anything else (WeChat's own "wxgf" format, text, archives…).
pub(crate) fn sniff_kind(head: &[u8]) -> Option<Sniffed> {
    use FavoriteKind::*;
    let starts = |sig: &[u8]| head.starts_with(sig);
    if starts(b"\x89PNG\r\n\x1a\n") {
        return Some((Image, "image/png", "png"));
    }
    if starts(&[0xFF, 0xD8, 0xFF]) {
        return Some((Image, "image/jpeg", "jpg"));
    }
    if starts(b"GIF87a") || starts(b"GIF89a") {
        return Some((Image, "image/gif", "gif"));
    }
    if starts(b"II*\0") || starts(b"MM\0*") {
        return Some((Image, "image/tiff", "tiff"));
    }
    if starts(b"%PDF-") {
        return Some((File, "application/pdf", "pdf"));
    }
    if starts(&[0x1A, 0x45, 0xDF, 0xA3]) {
        // EBML: WebM names its doc type near the start; anything else is Matroska.
        let webm = head.windows(4).take(64).any(|w| w == b"webm");
        return Some(if webm {
            (Video, "video/webm", "webm")
        } else {
            (Video, "video/x-matroska", "mkv")
        });
    }
    if head.len() >= 12 && starts(b"RIFF") {
        return match &head[8..12] {
            b"WEBP" => Some((Image, "image/webp", "webp")),
            b"AVI " => Some((Video, "video/x-msvideo", "avi")),
            _ => None,
        };
    }
    // ISO base media: [size]["ftyp"][major brand].
    if head.len() >= 12 && &head[4..8] == b"ftyp" {
        return match &head[8..12] {
            b"heic" | b"heix" | b"heim" | b"heis" | b"hevc" | b"hevx" => {
                Some((Image, "image/heic", "heic"))
            }
            b"mif1" | b"msf1" => Some((Image, "image/heif", "heif")),
            b"qt  " => Some((Video, "video/quicktime", "mov")),
            b"M4V " | b"M4VH" | b"M4VP" => Some((Video, "video/x-m4v", "m4v")),
            b"isom" | b"iso2" | b"iso4" | b"iso5" | b"iso6" | b"mp41" | b"mp42" | b"avc1"
            | b"dash" | b"MSNV" | b"3gp4" | b"3gp5" | b"3gp6" => Some((Video, "video/mp4", "mp4")),
            _ => None,
        };
    }
    if head.len() >= 14 && starts(b"BM") {
        // BMP: "BM", the file size, 4 reserved zero bytes, then the pixel offset (at least 26).
        let reserved_zero = head[6..10].iter().all(|b| *b == 0);
        let offset = u32::from_le_bytes([head[10], head[11], head[12], head[13]]);
        if reserved_zero && (26..=4096).contains(&offset) {
            return Some((Image, "image/bmp", "bmp"));
        }
    }
    None
}

/// [`sniff_kind`] of a file's first bytes (`None` if it can't be read).
pub(crate) fn sniff_file(path: &Path) -> Option<Sniffed> {
    let mut head = [0u8; 64];
    let mut f = File::open(path).ok()?;
    let mut n = 0;
    while n < head.len() {
        match f.read(&mut head[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return None,
        }
    }
    sniff_kind(&head[..n])
}

/// What follows the last dot of a file name.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Ext {
    /// Nothing, or words after a dot that is part of the name ("Mr. Smith at school", "1.照片").
    None,
    /// An extension that says nothing about the file ("pic_hd", "dat").
    Meaningless,
    /// Any other: a format's own extension, known here or not ("dng", "ai", "001").
    Own,
}

fn ext_of(filename: &str) -> Ext {
    let ext = match filename.rfind('.') {
        Some(i) if i > 0 => filename[i + 1..].to_ascii_lowercase(),
        _ => return Ext::None,
    };
    if ext.is_empty()
        || !ext
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Ext::None;
    }
    // WeChat's names: "pic", "pic_hd", "pic_thd", "video_hd".
    let meaningless = ext.contains('_')
        || matches!(
            ext.as_str(),
            "pic" | "dat" | "data" | "bin" | "tmp" | "temp" | "file" | "unknown"
        );
    if meaningless {
        Ext::Meaningless
    } else {
        Ext::Own
    }
}

/// Whether a file name says nothing about what the file is, so its bytes may decide and name it.
/// A format's own extension is left alone even when it isn't known here: many formats start like
/// another one (RAW photos such as ".dng" are TIFF inside, ".ai" is PDF inside), and renaming
/// them would stop the right app from opening them.
pub(crate) fn name_says_nothing(filename: &str) -> bool {
    ext_of(filename) != Ext::Own
}

/// `filename` with `ext` in place of an extension that says nothing ("64.pic_hd" → "64.png"), or
/// added when there is none ("IMG" → "IMG.png"); a name that is only an extension (".pic") keeps
/// it and gains `ext`.
pub(crate) fn with_extension(filename: &str, ext: &str) -> String {
    let stem = match filename.rfind('.') {
        Some(i) if i > 0 && ext_of(filename) != Ext::None => &filename[..i],
        _ => filename,
    };
    let stem = stem.trim_end_matches('.');
    if stem.is_empty() {
        format!("file.{ext}")
    } else {
        format!("{stem}.{ext}")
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

    // Case: derive_title on a leading blank line, 100 x's, short and long lines, a long Chinese
    // line; prefix_chars, normalize_text and like_escape on one sample each.
    // Expected: "hello world"; 100 x's cut to TITLE_MAX_CHARS + 1 chars; "Studio is open Saturday"
    // (runs collapsed); word-boundary cuts "Studio is open Saturday from 10am to 4pm…" and "The
    // quarterly report for the northern…"; Chinese hard-cut to TITLE_MAX_CHARS + "…".
    // Expected: prefix_chars("销售季度报告", 2) == "销售"; normalize_text → "hello world";
    // like_escape("50%_a\\") == "50\\%\\_a\\\\".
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

    // Case: utc_stamp of 0 ms and 1,764,000,000,000 ms.
    // Expected: "1970-01-01 00.00.00" and "2025-11-24 16.00.00".
    #[test]
    fn stamp() {
        assert_eq!(utc_stamp(0), "1970-01-01 00.00.00");
        assert_eq!(utc_stamp(1_764_000_000_000), "2025-11-24 16.00.00");
    }

    // Case: detect_kind of "A.PNG", "demo.mov", "report.pdf", "noext".
    // Expected: Image, Video, MIME "application/pdf", File.
    #[test]
    fn kinds() {
        assert_eq!(detect_kind("A.PNG").0, FavoriteKind::Image);
        assert_eq!(detect_kind("demo.mov").0, FavoriteKind::Video);
        assert_eq!(detect_kind("report.pdf").1, "application/pdf");
        assert_eq!(detect_kind("noext").0, FavoriteKind::File);
    }
}

/// Edge cases of the text, file-system and error helpers (one behaviour per test).
#[cfg(test)]
mod edge_tests {
    use super::*;

    // ---- derive_title ----

    #[test]
    fn derive_title_table() {
        // Case: bodies of every shape that reaches derive_title (see each row's label).
        // Expected: exactly the title in the second column.
        let a40 = "a".repeat(40);
        let a41 = "a".repeat(41);
        let zh39 = "字".repeat(39);
        let emoji50 = "😀".repeat(50);
        let rows: Vec<(&str, String, String)> = vec![
            ("empty body", String::new(), String::new()),
            ("whitespace only", "   \n\t\n".into(), String::new()),
            (
                "exactly 40 characters stays whole",
                a40.clone(),
                a40.clone(),
            ),
            (
                "41 characters without spaces: hard cut at 40",
                a41,
                format!("{a40}…"),
            ),
            (
                "cut at the last word boundary inside the first 40 characters",
                "The quick brown fox jumps over the lazy dog again and again".into(),
                "The quick brown fox jumps over the lazy…".into(),
            ),
            (
                "cut falls exactly on a space: all 40 characters kept",
                format!("{a40} more"),
                format!("{a40}…"),
            ),
            (
                "only space is before character 20: hard cut instead",
                format!("Hi {}", "x".repeat(60)),
                format!("Hi {}…", "x".repeat(37)),
            ),
            (
                "trailing comma dropped after the word cut",
                "Dear team, please review the attached, and reply soon".into(),
                "Dear team, please review the attached…".into(),
            ),
            (
                "trailing Chinese comma dropped after a hard cut",
                format!("{zh39}，后面还有文字"),
                format!("{zh39}…"),
            ),
            (
                "trailing full stop dropped when the cut is on a boundary",
                format!("{}. tail of the sentence", "x".repeat(39)),
                format!("{}…", "x".repeat(39)),
            ),
            (
                "CRLF line ends",
                "line one\r\nline two".into(),
                "line one".into(),
            ),
            (
                "leading blank lines and indentation skipped",
                "\n\t\n  Title here  \nrest".into(),
                "Title here".into(),
            ),
            (
                "tabs and runs of spaces collapse",
                "a\t\tb   c".into(),
                "a b c".into(),
            ),
            (
                "only the first non-empty line counts",
                format!("short\n{}", "y".repeat(80)),
                "short".into(),
            ),
            (
                "long URL: hard cut, nothing trimmed",
                "https://example.com/a/very/long/path/that/keeps/going/and/going".into(),
                "https://example.com/a/very/long/path/tha…".into(),
            ),
            (
                "emoji are cut on character boundaries",
                emoji50,
                format!("{}…", "😀".repeat(40)),
            ),
            (
                "short Chinese line stays whole",
                "周三下午开会".into(),
                "周三下午开会".into(),
            ),
        ];
        for (label, body, want) in rows {
            assert_eq!(derive_title(&body), want, "{label}");
        }
    }

    #[test]
    fn derive_title_never_exceeds_41_characters() {
        // Case: 200 bodies of growing length made of words, CJK and emoji.
        // Expected: every title has at most TITLE_MAX_CHARS + 1 characters ("…" included).
        for n in 0..200usize {
            let body = "word 文字 😀 ".repeat(n);
            let t = derive_title(&body);
            assert!(
                t.chars().count() <= TITLE_MAX_CHARS + 1,
                "n={n} title={t:?}"
            );
        }
    }

    #[test]
    fn derive_title_of_a_separator_line_is_only_an_ellipsis() {
        // Case: a first line of 50 dashes (a Markdown rule). Characterization: every dash is
        // "trailing punctuation", so nothing is left before the "…". MockCore.defaultTitle in
        // the Swift package applies the same rule, so both layers agree.
        // Expected: "…".
        assert_eq!(derive_title(&"-".repeat(50)), "…");
    }

    // ---- prefix_chars / normalize_text / like_escape ----

    #[test]
    fn prefix_chars_table() {
        // Case: (string, n).
        // Expected: the first n characters, never splitting a code point.
        let rows = [
            ("zero characters", "hello", 0, ""),
            ("fewer than the length", "hello", 2, "he"),
            ("exactly the length", "hello", 5, "hello"),
            ("more than the length", "hello", 99, "hello"),
            ("empty string", "", 3, ""),
            ("multi-byte CJK", "销售季度报告", 3, "销售季"),
            ("emoji", "😀😃😄", 2, "😀😃"),
            ("mixed", "a销😀b", 3, "a销😀"),
        ];
        for (label, s, n, want) in rows {
            assert_eq!(prefix_chars(s, n), want, "{label}");
        }
    }

    #[test]
    fn normalize_text_table() {
        // Case: text with mixed case and whitespace.
        // Expected: lower case, single spaces, trimmed.
        let rows = [
            ("empty", "", ""),
            ("whitespace only", " \n\t ", ""),
            ("ASCII case and runs", "  Hello\n\tWORLD  ", "hello world"),
            ("accented upper case", "ÉCOLE  Été", "école été"),
            ("Chinese is unchanged", "销售  报告", "销售 报告"),
            ("full-width space is whitespace", "a\u{3000}b", "a b"),
            ("no-break space is whitespace", "a\u{a0}b", "a b"),
        ];
        for (label, s, want) in rows {
            assert_eq!(normalize_text(s), want, "{label}");
        }
    }

    #[test]
    fn like_escape_table() {
        // Case: search terms with LIKE metacharacters.
        // Expected: %, _ and \ get a backslash.
        let rows = [
            ("plain", "abc", "abc"),
            ("empty", "", ""),
            ("percent", "%", "\\%"),
            ("underscore", "_", "\\_"),
            ("backslash", "\\", "\\\\"),
            ("all three", "50%_a\\b", "50\\%\\_a\\\\b"),
            ("quote is not special for LIKE", "it's", "it's"),
            ("Chinese", "销售%", "销售\\%"),
        ];
        for (label, s, want) in rows {
            assert_eq!(like_escape(s), want, "{label}");
        }
    }

    // ---- kinds and MIME types ----

    #[test]
    fn detect_kind_covers_every_known_extension() {
        // Case: one file name per extension in the table.
        // Expected: the listed kind and MIME type.
        use FavoriteKind::*;
        let rows = [
            ("a.png", Image, "image/png"),
            ("a.jpg", Image, "image/jpeg"),
            ("a.jpeg", Image, "image/jpeg"),
            ("a.gif", Image, "image/gif"),
            ("a.heic", Image, "image/heic"),
            ("a.heif", Image, "image/heif"),
            ("a.webp", Image, "image/webp"),
            ("a.bmp", Image, "image/bmp"),
            ("a.tif", Image, "image/tiff"),
            ("a.tiff", Image, "image/tiff"),
            ("a.svg", Image, "image/svg+xml"),
            ("a.mp4", Video, "video/mp4"),
            ("a.m4v", Video, "video/x-m4v"),
            ("a.mov", Video, "video/quicktime"),
            ("a.avi", Video, "video/x-msvideo"),
            ("a.mkv", Video, "video/x-matroska"),
            ("a.webm", Video, "video/webm"),
            ("a.pdf", File, "application/pdf"),
            ("a.txt", File, "text/plain"),
            ("a.md", File, "text/markdown"),
            ("a.csv", File, "text/csv"),
            ("a.json", File, "application/json"),
            ("a.zip", File, "application/zip"),
            ("a.doc", File, "application/msword"),
            (
                "a.docx",
                File,
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            ),
            ("a.xls", File, "application/vnd.ms-excel"),
            (
                "a.xlsx",
                File,
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
            ),
            ("a.ppt", File, "application/vnd.ms-powerpoint"),
            (
                "a.pptx",
                File,
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ),
            ("a.key", File, "application/x-iwork-keynote-sffkey"),
            ("a.pages", File, "application/x-iwork-pages-sffpages"),
            ("a.numbers", File, "application/x-iwork-numbers-sffnumbers"),
            ("a.mp3", File, "audio/mpeg"),
            ("a.m4a", File, "audio/mp4"),
            ("a.wav", File, "audio/wav"),
        ];
        for (name, kind, mime) in rows {
            assert_eq!(detect_kind(name), (kind, mime), "{name}");
        }
    }

    #[test]
    fn detect_kind_edge_names() {
        // Case: names without a usable extension, or with unusual shapes.
        // Expected: the listed kind and MIME type (unknown → a generic file).
        use FavoriteKind::*;
        let rows = [
            ("no extension", "README", File, "application/octet-stream"),
            ("empty name", "", File, "application/octet-stream"),
            (
                "unknown extension",
                "a.xyz",
                File,
                "application/octet-stream",
            ),
            ("upper case", "PHOTO.JPG", Image, "image/jpeg"),
            ("mixed case", "Clip.MoV", Video, "video/quicktime"),
            (
                "only the last extension counts",
                "a.tar.gz",
                File,
                "application/octet-stream",
            ),
            (
                "double extension ending in a known one",
                "a.pdf.png",
                Image,
                "image/png",
            ),
            (
                "dot file is a name, not an extension",
                ".png",
                File,
                "application/octet-stream",
            ),
            ("trailing dot", "photo.", File, "application/octet-stream"),
            ("Chinese name", "发票.pdf", File, "application/pdf"),
            (
                "spaces in the name",
                "my holiday photo.heic",
                Image,
                "image/heic",
            ),
            (
                "path components are ignored",
                "dir.png/notes.txt",
                File,
                "text/plain",
            ),
        ];
        for (label, name, kind, mime) in rows {
            assert_eq!(detect_kind(name), (kind, mime), "{label}");
        }
    }

    #[test]
    fn kind_for_mime_table() {
        // Case: MIME types.
        // Expected: image/* → Image, video/* → Video, everything else → File.
        use FavoriteKind::*;
        let rows = [
            ("image/png", Image),
            ("image/svg+xml", Image),
            ("video/mp4", Video),
            ("video/quicktime", Video),
            ("application/pdf", File),
            ("audio/mpeg", File),
            ("text/plain", File),
            ("", File),
            ("IMAGE/PNG", File), // characterization: the prefix test is case-sensitive
        ];
        for (mime, kind) in rows {
            assert_eq!(kind_for_mime(mime), kind, "{mime:?}");
        }
    }

    #[test]
    fn ext_for_mime_table() {
        // Case: MIME types of clipboard images.
        // Expected: the listed extension; unknown → "bin".
        let rows = [
            ("image/png", "png"),
            ("image/jpeg", "jpg"),
            ("image/gif", "gif"),
            ("image/heic", "heic"),
            ("image/webp", "webp"),
            ("image/tiff", "tiff"),
            ("image/bmp", "bmp"),
            ("image/svg+xml", "bin"),
            ("application/pdf", "bin"),
            ("", "bin"),
        ];
        for (mime, ext) in rows {
            assert_eq!(ext_for_mime(mime), ext, "{mime:?}");
        }
    }

    // ---- utc_stamp ----

    #[test]
    fn utc_stamp_table() {
        // Case: milliseconds since the Unix epoch.
        // Expected: the UTC date and time shown.
        let rows = [
            (
                "sub-second part is dropped",
                1_999u64,
                "1970-01-01 00.00.01",
            ),
            (
                "last second of 1999",
                946_684_799_000,
                "1999-12-31 23.59.59",
            ),
            (
                "leap day of a 400-year",
                951_782_400_000,
                "2000-02-29 00.00.00",
            ),
            ("leap day 2024", 1_709_164_800_000, "2024-02-29 00.00.00"),
            (
                "day after leap day 2024",
                1_709_251_200_000,
                "2024-03-01 00.00.00",
            ),
            (
                "2100 is not a leap year",
                4_107_542_400_000,
                "2100-03-01 00.00.00",
            ),
            ("afternoon time", 1_764_079_402_000, "2025-11-25 14.03.22"),
        ];
        for (label, ms, want) in rows {
            assert_eq!(utc_stamp(ms), want, "{label}");
        }
    }

    // ---- hashing and the file system ----

    #[test]
    fn sha256_known_vectors() {
        // Case: the empty input and "abc".
        // Expected: the standard SHA-256 digests.
        assert_eq!(
            sha256(b"").to_hex(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc").to_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn hash_file_matches_sha256_and_counts_bytes() {
        // Case: an empty file, a 3-byte file and a file larger than the 1 MiB read buffer.
        // Expected: the same hash as sha256() of the bytes, and the exact byte count.
        let d = tempfile::tempdir().unwrap();
        let big: Vec<u8> = (0..(1 << 20) + 17).map(|i| (i % 253) as u8).collect();
        for (name, bytes) in [
            ("empty", Vec::new()),
            ("abc", b"abc".to_vec()),
            ("big", big),
        ] {
            let p = d.path().join(name);
            fs::write(&p, &bytes).unwrap();
            assert_eq!(
                hash_file(&p).unwrap(),
                (sha256(&bytes), bytes.len() as u64),
                "{name}"
            );
        }
    }

    #[test]
    fn hash_file_of_a_missing_file_is_an_io_error() {
        // Case: a path that does not exist.
        // Expected: Err(CoreError::Io(_)).
        let d = tempfile::tempdir().unwrap();
        assert!(matches!(
            hash_file(&d.path().join("nope")),
            Err(CoreError::Io(_))
        ));
    }

    #[test]
    fn file_len_only_counts_regular_files() {
        // Case: a 5-byte file, a directory and a missing path.
        // Expected: Some(5), None, None.
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        fs::write(&p, b"12345").unwrap();
        assert_eq!(file_len(&p), Some(5));
        assert_eq!(file_len(d.path()), None);
        assert_eq!(file_len(&d.path().join("missing")), None);
    }

    #[test]
    fn dir_size_sums_nested_files() {
        // Case: files of 3 and 4 bytes at the top and 5 bytes two levels down; a missing dir.
        // Expected: 12 for the tree, 0 for the missing directory and for an empty one.
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join("a"), b"123").unwrap();
        fs::write(d.path().join("b"), b"1234").unwrap();
        fs::create_dir_all(d.path().join("x/y")).unwrap();
        fs::write(d.path().join("x/y/c"), b"12345").unwrap();
        assert_eq!(dir_size(d.path()), 12);
        assert_eq!(dir_size(&d.path().join("missing")), 0);
        assert_eq!(dir_size(&d.path().join("x/y").join("..").join("y")), 5);
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(dir_size(empty.path()), 0);
    }

    #[test]
    fn free_space_reports_bytes_or_an_error() {
        // Case: an existing directory; a missing path; a path containing a NUL byte.
        // Expected: more than 0 bytes; Err(Io); Err(Invalid("path contains NUL")).
        let d = tempfile::tempdir().unwrap();
        assert!(free_space(d.path()).unwrap() > 0);
        assert!(matches!(
            free_space(&d.path().join("missing")),
            Err(CoreError::Io(_))
        ));
        assert_eq!(
            free_space(Path::new("a\0b")),
            Err(CoreError::Invalid("path contains NUL".into()))
        );
    }

    #[test]
    fn fsync_dir_ok_for_a_directory_and_error_for_a_missing_one() {
        // Case: an existing directory, then a missing one.
        // Expected: Ok(()), then Err(Io).
        let d = tempfile::tempdir().unwrap();
        assert_eq!(fsync_dir(d.path()), Ok(()));
        assert!(matches!(
            fsync_dir(&d.path().join("missing")),
            Err(CoreError::Io(_))
        ));
    }

    // ---- error mapping and locking ----

    #[test]
    fn io_errors_map_to_no_space_or_io() {
        // Case: ENOSPC, EDQUOT, ENOENT and an error without an OS code.
        // Expected: NoSpace{needed: 0} for the first two; Io(_) for the others.
        #[cfg(unix)]
        let full = [libc::ENOSPC, libc::EDQUOT];
        #[cfg(windows)]
        let full = [39, 112];
        for code in full {
            let e = io::Error::from_raw_os_error(code);
            assert!(is_no_space(&e), "code {code}");
            assert_eq!(io_err(e), CoreError::NoSpace { needed: 0 }, "code {code}");
        }
        let e = io::Error::from_raw_os_error(2); // ENOENT / ERROR_FILE_NOT_FOUND
        assert!(!is_no_space(&e));
        assert!(matches!(io_err(e), CoreError::Io(_)));
        let e = io::Error::other("boom");
        assert!(!is_no_space(&e));
        assert_eq!(io_err(e), CoreError::Io("boom".into()));
    }

    #[test]
    fn windows_disk_full_codes_are_recognised() {
        // Case: Windows error codes 39 (ERROR_HANDLE_DISK_FULL), 112 (ERROR_DISK_FULL),
        // 2 (ERROR_FILE_NOT_FOUND) and 5 (ERROR_ACCESS_DENIED).
        // Expected: true for 39 and 112 only.
        assert!(is_windows_disk_full_code(39));
        assert!(is_windows_disk_full_code(112));
        assert!(!is_windows_disk_full_code(2));
        assert!(!is_windows_disk_full_code(5));
    }

    #[test]
    fn db_errors_map_to_core_error_db() {
        // Case: a rusqlite error (invalid SQL) passed through DbExt::db.
        // Expected: Err(CoreError::Db(_)) whose text names the syntax error; Ok stays Ok.
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        let err = conn.execute("NOT SQL", []).db().unwrap_err();
        let CoreError::Db(msg) = err else {
            panic!("expected Db, got {err:?}")
        };
        assert!(msg.contains("syntax error"), "{msg}");
        assert_eq!(conn.execute("CREATE TABLE t(x)", []).db(), Ok(0));
    }

    #[test]
    fn lock_recovers_a_poisoned_mutex() {
        // Case: a thread panics while holding the mutex (poisoning it).
        // Expected: lock() still returns the guard with the value written before the panic.
        let m = std::sync::Arc::new(Mutex::new(1));
        let m2 = m.clone();
        let _ = std::thread::spawn(move || {
            let mut g = m2.lock().unwrap();
            *g = 2;
            panic!("poison");
        })
        .join();
        assert!(m.is_poisoned());
        assert_eq!(*lock(&m), 2);
    }

    #[test]
    fn sniff_kind_table() {
        // Case: the first bytes of each recognized format, and of things that must not match.
        // Expected: the (kind, MIME type, extension) in the row; None for the rest.
        use FavoriteKind::*;
        let some = |k, m, e| Some((k, m, e));
        let mut bmp = b"BM\x36\0\x0c\0\0\0\0\0\x36\0\0\0".to_vec();
        let rows: Vec<(&str, Vec<u8>, Option<Sniffed>)> = vec![
            (
                "png",
                b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec(),
                some(Image, "image/png", "png"),
            ),
            (
                "jpeg",
                vec![0xFF, 0xD8, 0xFF, 0xE1, 0, 0],
                some(Image, "image/jpeg", "jpg"),
            ),
            (
                "gif87",
                b"GIF87a..".to_vec(),
                some(Image, "image/gif", "gif"),
            ),
            (
                "gif89",
                b"GIF89a..".to_vec(),
                some(Image, "image/gif", "gif"),
            ),
            (
                "tiff le",
                b"II*\0\x08\0\0\0".to_vec(),
                some(Image, "image/tiff", "tiff"),
            ),
            (
                "tiff be",
                b"MM\0*\0\0\0\x08".to_vec(),
                some(Image, "image/tiff", "tiff"),
            ),
            (
                "webp",
                b"RIFF\x10\0\0\0WEBPVP8 ".to_vec(),
                some(Image, "image/webp", "webp"),
            ),
            (
                "avi",
                b"RIFF\x10\0\0\0AVI LIST".to_vec(),
                some(Video, "video/x-msvideo", "avi"),
            ),
            (
                "wav is not media here",
                b"RIFF\x10\0\0\0WAVEfmt ".to_vec(),
                None,
            ),
            (
                "heic",
                b"\0\0\0\x18ftypheic\0\0\0\0".to_vec(),
                some(Image, "image/heic", "heic"),
            ),
            (
                "heif",
                b"\0\0\0\x18ftypmif1\0\0\0\0".to_vec(),
                some(Image, "image/heif", "heif"),
            ),
            (
                "mp4",
                b"\0\0\0\x20ftypisom\0\0\x02\0".to_vec(),
                some(Video, "video/mp4", "mp4"),
            ),
            (
                "mp42",
                b"\0\0\0\x20ftypmp42\0\0\0\0".to_vec(),
                some(Video, "video/mp4", "mp4"),
            ),
            (
                "mov",
                b"\0\0\0\x14ftypqt  \0\0\x02\0".to_vec(),
                some(Video, "video/quicktime", "mov"),
            ),
            (
                "m4v",
                b"\0\0\0\x1cftypM4V \0\0\0\x01".to_vec(),
                some(Video, "video/x-m4v", "m4v"),
            ),
            (
                "m4a is not media here",
                b"\0\0\0\x20ftypM4A \0\0\0\0".to_vec(),
                None,
            ),
            (
                "mkv",
                b"\x1aE\xdf\xa3\x01\0\0\0matroska".to_vec(),
                some(Video, "video/x-matroska", "mkv"),
            ),
            (
                "webm",
                b"\x1aE\xdf\xa3\x9fB\x86\x81\x01webm".to_vec(),
                some(Video, "video/webm", "webm"),
            ),
            (
                "pdf",
                b"%PDF-1.4\n".to_vec(),
                some(File, "application/pdf", "pdf"),
            ),
            ("bmp", bmp.clone(), some(Image, "image/bmp", "bmp")),
            ("wechat wxgf", b"wxgf\x01\x02\x03\x04".to_vec(), None),
            ("text", b"hello world".to_vec(), None),
            ("empty", vec![], None),
            ("cut-off png", b"\x89PN".to_vec(), None),
            ("cut-off ftyp", b"\0\0\0\x18ftyp".to_vec(), None),
            ("zip", b"PK\x03\x04".to_vec(), None),
        ];
        for (label, head, want) in rows {
            assert_eq!(sniff_kind(&head), want, "{label}");
        }
        // Text that starts with "BM" is not a bitmap: its reserved bytes aren't zero.
        assert_eq!(sniff_kind(b"BMW owners club notes"), None);
        // A "BM" header with a pixel offset below 26 isn't one either.
        bmp[10] = 4;
        assert_eq!(sniff_kind(&bmp), None);
    }

    #[test]
    fn sniff_file_reads_only_the_start() {
        // Case: a 2 MB file starting with a PNG signature; a file that doesn't exist.
        // Expected: Image image/png "png"; None.
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("64.pic_hd");
        let mut bytes = b"\x89PNG\r\n\x1a\n".to_vec();
        bytes.resize(2 * 1024 * 1024, 7);
        fs::write(&p, &bytes).unwrap();
        assert_eq!(
            sniff_file(&p),
            Some((FavoriteKind::Image, "image/png", "png"))
        );
        assert_eq!(sniff_file(&dir.path().join("missing")), None);
    }

    #[test]
    fn with_extension_table() {
        // Case: names and the extension to give them.
        // Expected: an unknown extension replaced, a missing one added.
        let rows = [
            ("64.pic_hd", "png", "64.png"),
            ("12.pic", "jpg", "12.jpg"),
            ("IMG", "heic", "IMG.heic"),
            ("a.b.c", "png", "a.b.png"),
            (".pic", "png", ".pic.png"),
            ("photo.", "png", "photo.png"),
            ("", "png", "file.png"),
            ("微信图片_2026.pic_hd", "jpg", "微信图片_2026.jpg"),
            ("Mr. Smith at school", "png", "Mr. Smith at school.png"),
            ("1.照片", "png", "1.照片.png"),
        ];
        for (name, ext, want) in rows {
            assert_eq!(with_extension(name, ext), want, "{name:?}");
        }
    }

    #[test]
    fn name_says_nothing_table() {
        // Case: file names.
        // Expected: true for no extension, a dot inside a title, WeChat's and other meaningless
        // extensions (any case); false for a format's own extension, known to us or not.
        for name in [
            "64.pic_hd",
            "12.pic",
            "12.PIC",
            "9.pic_thd",
            "v.video_hd",
            "clip.dat",
            "scan.bin",
            "IMG",
            "",
            ".pic",
            "photo.",
            "Mr. Smith at school",
            "1.照片",
        ] {
            assert!(name_says_nothing(name), "{name:?}");
        }
        for name in [
            "a.png",
            "IMG_1.DNG",
            "x.nef",
            "x.cr2",
            "logo.ai",
            "film.mkv.001",
            "song.m4b",
            "a.7z",
        ] {
            assert!(!name_says_nothing(name), "{name:?}");
        }
    }
}
