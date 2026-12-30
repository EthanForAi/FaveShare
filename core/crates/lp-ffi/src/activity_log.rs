//! Activity log: plain-text log files on this device that record what the user did and what the
//! core did, so an issue can be reproduced from a user's report.
//!
//! - One line per entry: `2026-12-02 16:01:02.123 +08:00 INFO  ui       Tapped Sync now`.
//!   Local time with the offset the app passed, so lines from every process sort by time.
//! - Files: `<dir>/<process>-YYYY-MM-DD.log` (then `-2`, `-3`… past [`MAX_FILE_BYTES`]). Each
//!   process (app, share extension) writes its own file; [`log_export`] merges them by time.
//! - Kept for [`KEEP_DAYS`] days and at most [`MAX_TOTAL_BYTES`] in all (oldest go first).
//! - The core's `tracing` events (`lp_*` crates at debug and up, everything else at warn and up)
//!   land here too, and so do panics.
//! - Never user content: no favorite text, titles, URLs, file names, clipboard, tags, collection
//!   names, passwords or keys. Ids, kinds, counts, sizes, device names and errors only.
//!   Nothing leaves the device unless the user shares an exported file.

use std::fmt::Write as _;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, Once, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::FfiError;

/// A file is closed and the next part started past this size.
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// All log files of the folder together stay under this size.
pub const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;
/// Files whose day is older than this many days are removed.
pub const KEEP_DAYS: i64 = 14;
/// Longest message kept (longer ones are cut, with "…").
const MAX_MESSAGE_CHARS: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiLogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl FfiLogLevel {
    fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO ",
            Self::Warn => "WARN ",
            Self::Error => "ERROR",
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiLogConfig {
    /// Folder for the log files (created if missing), e.g. `<data dir>/logs`.
    pub dir: String,
    /// File prefix for this process: `app`, `share`… (letters, digits and `-` only).
    pub process: String,
    /// The device's offset from UTC now, in minutes (UTC+8 → 480).
    pub utc_offset_minutes: i32,
    /// Written after the start line: app version and build, OS, device model, …
    pub header: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct FfiLogInfo {
    pub dir: String,
    /// Log files, oldest first.
    pub files: Vec<String>,
    pub total_bytes: u64,
}

struct Sink {
    dir: PathBuf,
    process: String,
    offset_min: i32,
    file: Option<File>,
    day: String,
    part: u32,
    size: u64,
}

fn sink() -> &'static Mutex<Option<Sink>> {
    static S: OnceLock<Mutex<Option<Sink>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(None))
}

fn lock() -> std::sync::MutexGuard<'static, Option<Sink>> {
    sink().lock().unwrap_or_else(|p| p.into_inner())
}

static STARTED: AtomicBool = AtomicBool::new(false);
/// Lines written since start (tests and the Settings screen).
static LINES: AtomicU64 = AtomicU64::new(0);

/// Starts logging for this process: opens today's file in `config.dir`, writes a start line and
/// the header, and (once per process) routes the core's `tracing` events and panics here.
/// Calling it again switches folder/process/offset (used by tests and after a time-zone change).
#[uniffi::export]
pub fn log_start(config: FfiLogConfig) -> Result<(), FfiError> {
    let dir = PathBuf::from(&config.dir);
    if config.dir.trim().is_empty() {
        return Err(FfiError::Invalid {
            detail: "empty log directory".into(),
        });
    }
    fs::create_dir_all(&dir)?;
    let process: String = config
        .process
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(24)
        .collect();
    let process = if process.is_empty() {
        "app".to_string()
    } else {
        process
    };
    {
        let mut g = lock();
        *g = Some(Sink {
            dir,
            process,
            offset_min: config.utc_offset_minutes.clamp(-18 * 60, 18 * 60),
            file: None,
            day: String::new(),
            part: 0,
            size: 0,
        });
    }
    STARTED.store(true, Ordering::SeqCst);
    install_hooks();
    write(
        FfiLogLevel::Info,
        "start",
        &format!(
            "──── FaveShare started (core {}, protocol {}, pid {}) ────",
            env!("CARGO_PKG_VERSION"),
            lp_model::PROTOCOL_VERSION,
            std::process::id()
        ),
    );
    for h in &config.header {
        write(FfiLogLevel::Info, "start", h);
    }
    Ok(())
}

/// Records one entry. `area` is a short word (`ui`, `screen`, `net`, `bonjour`, `purchase`…).
/// The caller keeps user content out of `message`. Does nothing before [`log_start`].
#[uniffi::export]
pub fn log_event(level: FfiLogLevel, area: String, message: String) {
    write(level, &area, &message);
}

/// The log folder, its files (oldest first) and their total size.
#[uniffi::export]
pub fn log_info() -> Option<FfiLogInfo> {
    let dir = lock().as_ref()?.dir.clone();
    let files = log_files(&dir);
    let total_bytes = files.iter().map(|(_, s)| s).sum();
    Some(FfiLogInfo {
        dir: dir.to_string_lossy().into_owned(),
        files: files
            .into_iter()
            .map(|(p, _)| p.to_string_lossy().into_owned())
            .collect(),
        total_bytes,
    })
}

/// Writes every log line of the folder (all processes, merged by time) into one text file
/// `dest_dir/file_name`, after `header` lines (device, app version… at export time). Returns the
/// file's path, ready for a share sheet or Save dialog.
#[uniffi::export]
pub fn log_export(
    dest_dir: String,
    file_name: String,
    header: Vec<String>,
) -> Result<String, FfiError> {
    let dir = lock()
        .as_ref()
        .map(|s| s.dir.clone())
        .ok_or_else(|| FfiError::Invalid {
            detail: "logging not started".into(),
        })?;
    write(FfiLogLevel::Info, "log", "Exported the activity log");
    // Flush happens on every write; read what is on disk now.
    let mut entries: Vec<(String, usize, String)> = Vec::new();
    let mut seq = 0usize;
    for (path, _) in log_files(&dir) {
        let Ok(f) = File::open(&path) else { continue };
        for line in BufReader::new(f).lines() {
            let Ok(line) = line else { break };
            if line.is_empty() {
                continue;
            }
            let key = line.get(..30).unwrap_or(&line).to_string();
            let proc_name = process_of(&path);
            entries.push((key, seq, format!("{proc_name:<6} {line}")));
            seq += 1;
        }
    }
    entries.sort_by(|a, b| sort_key(&a.0).cmp(&sort_key(&b.0)).then(a.1.cmp(&b.1)));
    let dest_dir = PathBuf::from(dest_dir);
    fs::create_dir_all(&dest_dir)?;
    let name: String = file_name
        .chars()
        .map(|c| {
            if "/\\:*?\"<>|".contains(c) || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    let name = if name.trim().is_empty() {
        "FaveShare-log.txt".to_string()
    } else {
        name
    };
    let out_path = dest_dir.join(name);
    let mut out = std::io::BufWriter::new(File::create(&out_path)?);
    writeln!(out, "FaveShare activity log")?;
    for h in &header {
        writeln!(out, "{}", one_line(h))?;
    }
    writeln!(out, "Lines: {}", entries.len())?;
    writeln!(out)?;
    for (_, _, line) in &entries {
        writeln!(out, "{line}")?;
    }
    out.flush()?;
    Ok(out_path.to_string_lossy().into_owned())
}

/// Removes every log file of the folder (all processes) and starts a fresh one.
#[uniffi::export]
pub fn log_clear() {
    {
        // Under the lock: a line written meanwhile by another thread must not reopen a file
        // that is then removed (its later lines would go to an unlinked file and be lost).
        let mut g = lock();
        let Some(s) = g.as_mut() else { return };
        s.file = None;
        s.day.clear();
        for (p, _) in log_files(&s.dir) {
            let _ = fs::remove_file(p);
        }
    }
    write(FfiLogLevel::Info, "log", "Cleared the activity log");
}

// MARK: - Writing

pub(crate) fn write(level: FfiLogLevel, area: &str, message: &str) {
    if !STARTED.load(Ordering::Relaxed) {
        return;
    }
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let mut g = lock();
    let Some(s) = g.as_mut() else { return };
    let local_ms = now + i64::from(s.offset_min) * 60_000;
    let (day, time) = civil(local_ms);
    let area: String = one_line(area).chars().take(10).collect();
    let mut msg = one_line(message);
    if msg.chars().count() > MAX_MESSAGE_CHARS {
        msg = msg.chars().take(MAX_MESSAGE_CHARS).collect::<String>() + "…";
    }
    let line = format!(
        "{day} {time} {} {} {area:<8} {msg}\n",
        offset_label(s.offset_min),
        level.label()
    );
    if s.file.is_none() || s.day != day || s.size >= MAX_FILE_BYTES {
        s.open(&day);
    }
    if let Some(f) = s.file.as_mut() {
        if f.write_all(line.as_bytes()).is_ok() {
            s.size += line.len() as u64;
            LINES.fetch_add(1, Ordering::Relaxed);
        }
    }
}

impl Sink {
    /// Opens the next file for `day` (appending to an existing part below the size limit) and
    /// prunes old files.
    fn open(&mut self, day: &str) {
        self.file = None;
        if self.day != day {
            self.day = day.to_string();
            self.part = 1;
        } else if self.size >= MAX_FILE_BYTES {
            self.part += 1;
        }
        let _ = fs::create_dir_all(&self.dir);
        loop {
            let path = self.dir.join(file_name(&self.process, day, self.part));
            let size = fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if size >= MAX_FILE_BYTES && self.part < 999 {
                self.part += 1;
                continue;
            }
            if let Ok(f) = OpenOptions::new().create(true).append(true).open(&path) {
                self.file = Some(f);
                self.size = size;
            }
            break;
        }
        prune(&self.dir, day);
    }
}

fn file_name(process: &str, day: &str, part: u32) -> String {
    if part <= 1 {
        format!("{process}-{day}.log")
    } else {
        format!("{process}-{day}-{part}.log")
    }
}

/// `(process, day, part)` of a log file name, or `None` for other files.
fn parse_name(name: &str) -> Option<(String, String, u32)> {
    let stem = name.strip_suffix(".log")?;
    // <process>-YYYY-MM-DD[-n]
    let bytes = stem.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] != b'-' {
            continue;
        }
        let rest = &stem[i + 1..];
        if rest.len() < 10 || !is_day(&rest[..10]) {
            continue;
        }
        let part = match &rest[10..] {
            "" => 1,
            p => p.strip_prefix('-')?.parse().ok()?,
        };
        return Some((stem[..i].to_string(), rest[..10].to_string(), part));
    }
    None
}

fn is_day(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[7] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| i == 4 || i == 7 || c.is_ascii_digit())
}

fn process_of(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(parse_name)
        .map(|(p, _, _)| p)
        .unwrap_or_default()
}

/// Log files of `dir` with sizes, oldest first (by day, then part, then process).
fn log_files(dir: &Path) -> Vec<(PathBuf, u64)> {
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut v: Vec<((String, u32, String), PathBuf, u64)> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_str()?.to_string();
            let (process, day, part) = parse_name(&name)?;
            let size = e.metadata().ok()?.len();
            Some(((day, part, process), e.path(), size))
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v.into_iter().map(|(_, p, s)| (p, s)).collect()
}

/// Removes files older than [`KEEP_DAYS`] before `today`, then the oldest ones while the folder
/// is over [`MAX_TOTAL_BYTES`] (never a file of `today`).
fn prune(dir: &Path, today: &str) {
    let files = log_files(dir);
    let cutoff = day_number(today).map(|d| d - KEEP_DAYS);
    let mut total: u64 = files.iter().map(|(_, s)| s).sum();
    for (p, size) in &files {
        let day = p
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(parse_name)
            .map(|(_, d, _)| d)
            .unwrap_or_default();
        let too_old = matches!((cutoff, day_number(&day)), (Some(c), Some(d)) if d < c);
        let too_big = total > MAX_TOTAL_BYTES && day != today;
        if (too_old || too_big) && fs::remove_file(p).is_ok() {
            total = total.saturating_sub(*size);
        }
    }
}

/// Days since 1970-01-01 of `YYYY-MM-DD`.
fn day_number(day: &str) -> Option<i64> {
    if !is_day(day) {
        return None;
    }
    let y: i64 = day[..4].parse().ok()?;
    let m: i64 = day[5..7].parse().ok()?;
    let d: i64 = day[8..10].parse().ok()?;
    // Howard Hinnant's days_from_civil.
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// `("YYYY-MM-DD", "HH:MM:SS.mmm")` of milliseconds since 1970 (already shifted to local time).
fn civil(ms: i64) -> (String, String) {
    let days = ms.div_euclid(86_400_000);
    let rem = ms.rem_euclid(86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let (h, mi, s, milli) = (
        rem / 3_600_000,
        rem / 60_000 % 60,
        rem / 1000 % 60,
        rem % 1000,
    );
    (
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{h:02}:{mi:02}:{s:02}.{milli:03}"),
    )
}

fn offset_label(min: i32) -> String {
    let sign = if min < 0 { '-' } else { '+' };
    let a = min.abs();
    format!("{sign}{:02}:{:02}", a / 60, a % 60)
}

/// Sort key of a line's `YYYY-MM-DD HH:MM:SS.mmm ±HH:MM` prefix: the UTC instant, so lines
/// written under different offsets still merge in order. Unparsable prefixes sort as written.
fn sort_key(prefix: &str) -> (i64, String) {
    let parse = || -> Option<i64> {
        let day = day_number(prefix.get(..10)?)?;
        let t = prefix.get(11..23)?;
        let h: i64 = t.get(..2)?.parse().ok()?;
        let mi: i64 = t.get(3..5)?.parse().ok()?;
        let s: i64 = t.get(6..8)?.parse().ok()?;
        let ms: i64 = t.get(9..12)?.parse().ok()?;
        let off = prefix.get(24..30)?;
        let sign = if off.starts_with('-') { -1 } else { 1 };
        let oh: i64 = off.get(1..3)?.parse().ok()?;
        let om: i64 = off.get(4..6)?.parse().ok()?;
        Some(
            day * 86_400_000 + ((h * 60 + mi) * 60 + s) * 1000 + ms
                - sign * (oh * 60 + om) * 60_000,
        )
    };
    (parse().unwrap_or(i64::MAX), prefix.to_string())
}

/// Newlines and other control characters become spaces so one entry is one line.
fn one_line(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim_end()
        .to_string()
}

// MARK: - tracing and panics

fn install_hooks() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = tracing::subscriber::set_global_default(LogSubscriber);
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let place = info
                .location()
                .map(|l| format!(" at {}:{}", l.file(), l.line()))
                .unwrap_or_default();
            let what = info
                .payload()
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| info.payload().downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".into());
            let thread = std::thread::current().name().unwrap_or("?").to_string();
            write(
                FfiLogLevel::Error,
                "panic",
                &format!("Core panic on thread {thread}{place}: {what}"),
            );
            previous(info);
        }));
    });
}

/// Writes `tracing` events into the log: the `lp_*` crates from debug up, others from warn up.
/// Spans are not tracked (the core uses none).
struct LogSubscriber;

fn wanted(meta: &tracing::Metadata<'_>) -> bool {
    let lvl = *meta.level();
    if meta.target().starts_with("lp_") {
        lvl <= tracing::Level::DEBUG
    } else {
        lvl <= tracing::Level::WARN
    }
}

impl tracing::Subscriber for LogSubscriber {
    fn enabled(&self, meta: &tracing::Metadata<'_>) -> bool {
        wanted(meta)
    }
    fn max_level_hint(&self) -> Option<tracing::level_filters::LevelFilter> {
        Some(tracing::level_filters::LevelFilter::DEBUG)
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let meta = event.metadata();
        let level = match *meta.level() {
            tracing::Level::ERROR => FfiLogLevel::Error,
            tracing::Level::WARN => FfiLogLevel::Warn,
            tracing::Level::INFO => FfiLogLevel::Info,
            _ => FfiLogLevel::Debug,
        };
        let mut v = Fields::default();
        event.record(&mut v);
        // lp_node::invite → "invite"; lp_sync → "sync".
        let target = meta.target();
        let area = target.rsplit("::").next().unwrap_or(target);
        let area = area.strip_prefix("lp_").unwrap_or(area);
        let mut msg = v.message;
        if !v.rest.is_empty() {
            if !msg.is_empty() {
                msg.push(' ');
            }
            msg.push_str(v.rest.trim_start());
        }
        write(level, area, &msg);
    }
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[derive(Default)]
struct Fields {
    message: String,
    rest: String,
}

impl tracing::field::Visit for Fields {
    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.message = value.to_string();
        } else {
            let _ = write!(self.rest, " {}={value}", field.name());
        }
    }
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.message = format!("{value:?}");
        } else {
            let _ = write!(self.rest, " {}={value:?}", field.name());
        }
    }
}

// MARK: - Tests

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Logging is process-wide; tests that start it take this lock.
    pub(crate) static SERIAL: Mutex<()> = Mutex::new(());

    /// Stops logging when dropped, so later tests don't write into (and recreate) a removed folder.
    pub(crate) struct Stop;
    impl Drop for Stop {
        fn drop(&mut self) {
            STARTED.store(false, Ordering::SeqCst);
            *lock() = None;
        }
    }

    #[must_use]
    pub(crate) fn start_in(dir: &Path, process: &str, offset: i32) -> Stop {
        log_start(FfiLogConfig {
            dir: dir.to_string_lossy().into_owned(),
            process: process.into(),
            utc_offset_minutes: offset,
            header: vec![
                "App 1.2.3 (45)".into(),
                "iOS 26.1, iPhone 12 Pro Max".into(),
            ],
        })
        .unwrap();
        Stop
    }

    fn read_all(dir: &Path) -> String {
        log_files(dir)
            .into_iter()
            .map(|(p, _)| fs::read_to_string(p).unwrap())
            .collect()
    }

    #[test]
    fn civil_dates_round_trip() {
        // Case: day 0, a leap day, 2026-12-02 16:01:02.123 and a date before 1970.
        // Expected: the calendar date and time, and day_number gives the same day back.
        assert_eq!(civil(0), ("1970-01-01".into(), "00:00:00.000".into()));
        let leap = day_number("2024-02-29").unwrap();
        assert_eq!(civil(leap * 86_400_000).0, "2024-02-29");
        let d = day_number("2026-12-02").unwrap();
        let ms = d * 86_400_000 + ((16 * 60 + 1) * 60 + 2) * 1000 + 123;
        assert_eq!(civil(ms), ("2026-12-02".into(), "16:01:02.123".into()));
        assert_eq!(civil(-1).0, "1969-12-31");
        assert_eq!(day_number("not-a-day"), None);
    }

    #[test]
    fn file_names_parse() {
        // Case: app/share files, a second part, a process with a dash, and unrelated names.
        // Expected: (process, day, part) for log files; None for anything else.
        assert_eq!(
            parse_name("app-2026-12-02.log"),
            Some(("app".into(), "2026-12-02".into(), 1))
        );
        assert_eq!(
            parse_name("share-2026-12-02-3.log"),
            Some(("share".into(), "2026-12-02".into(), 3))
        );
        assert_eq!(
            parse_name("my-app-2026-01-09.log"),
            Some(("my-app".into(), "2026-01-09".into(), 1))
        );
        assert_eq!(parse_name("app-2026-12-02.txt"), None);
        assert_eq!(parse_name("notes.log"), None);
        assert_eq!(parse_name("app-2026-12-02-x.log"), None);
    }

    #[test]
    fn offsets_and_sort_keys() {
        // Case: +08:00, -05:30 and 0; two lines at the same instant written under different offsets.
        // Expected: labels "+08:00", "-05:30", "+00:00"; equal sort keys for the same instant.
        assert_eq!(offset_label(480), "+08:00");
        assert_eq!(offset_label(-330), "-05:30");
        assert_eq!(offset_label(0), "+00:00");
        let a = sort_key("2026-12-02 16:00:00.000 +08:00");
        let b = sort_key("2026-12-02 08:00:00.000 +00:00");
        assert_eq!(a.0, b.0);
        assert_eq!(sort_key("garbage").0, i64::MAX);
    }

    #[test]
    fn writes_lines_with_header_and_core_tracing_and_one_line_messages() {
        // Case: start logging, log a UI event with a newline, emit a tracing event from an lp_
        // target and a debug event from a foreign target.
        // Expected: start line + header, the UI line on one line, the lp_ event with its fields,
        // and no foreign debug line.
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _stop = start_in(dir.path(), "app", 480);
        log_event(
            FfiLogLevel::Info,
            "ui".into(),
            "Tapped Sync now\nsecond".into(),
        );
        tracing::warn!(target: "lp_node::invite", error = %"refused", "joining by invite failed");
        tracing::debug!(target: "hyper::client", "noise");
        let text = read_all(dir.path());
        assert!(text.contains("FaveShare started"), "{text}");
        assert!(text.contains("App 1.2.3 (45)"));
        assert!(
            text.contains("+08:00 INFO  ui       Tapped Sync now second"),
            "{text}"
        );
        assert!(
            text.contains("WARN  invite   joining by invite failed error=refused"),
            "{text}"
        );
        assert!(!text.contains("noise"));
        assert!(
            text.lines().all(|l| l.len() > 30 && is_day(&l[..10])),
            "{text}"
        );
    }

    #[test]
    fn rotates_past_the_size_limit_and_prunes_old_and_oversized_files() {
        // Case: old files from 20 days ago and yesterday exist, plus a full file for today;
        // logging starts. Then files over the total cap.
        // Expected: the 20-day-old file is removed, yesterday's kept, today's full file is not
        // appended to (a "-2" part starts); over the total cap, the oldest non-today files go.
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let today = civil(now_ms).0;
        let day = |n: i64| civil(now_ms - n * 86_400_000).0;
        fs::write(dir.path().join(format!("app-{}.log", day(20))), "old\n").unwrap();
        fs::write(
            dir.path().join(format!("app-{}.log", day(1))),
            "yesterday\n",
        )
        .unwrap();
        fs::write(
            dir.path().join(format!("app-{today}.log")),
            vec![b'x'; MAX_FILE_BYTES as usize],
        )
        .unwrap();
        fs::write(dir.path().join("other.txt"), "not a log").unwrap();
        let _stop = start_in(dir.path(), "app", 0);
        assert!(!dir.path().join(format!("app-{}.log", day(20))).exists());
        assert!(dir.path().join(format!("app-{}.log", day(1))).exists());
        assert!(dir.path().join(format!("app-{today}-2.log")).exists());
        assert!(dir.path().join("other.txt").exists());

        // Over the total cap: yesterday's big files go, today's stay.
        for i in 1..=11 {
            fs::write(
                dir.path().join(format!("share-{}-{i}.log", day(2))),
                vec![b'y'; MAX_FILE_BYTES as usize],
            )
            .unwrap();
        }
        prune(dir.path(), &today);
        let info = log_info().unwrap();
        assert!(info.total_bytes <= MAX_TOTAL_BYTES, "{}", info.total_bytes);
        assert!(dir.path().join(format!("app-{today}.log")).exists());
        assert!(dir.path().join(format!("app-{today}-2.log")).exists());
    }

    #[test]
    fn export_merges_processes_by_time_and_clear_removes_files() {
        // Case: an app file and a share file of yesterday (older than KEEP_DAYS would be pruned at
        // the start, so the date can't be a fixed one) whose lines interleave in time (the share file
        // written under a different offset), then export, then clear.
        // Expected: the export lists lines in time order, each with its process, after the
        // header; clear leaves only the fresh "Cleared" line.
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let day = civil(now_ms - 86_400_000).0;
        fs::write(
            dir.path().join(format!("app-{day}.log")),
            format!("{day} 16:00:00.000 +08:00 INFO  ui       first\n{day} 16:00:02.000 +08:00 INFO  ui       third\n"),
        )
        .unwrap();
        fs::write(
            dir.path().join(format!("share-{day}.log")),
            format!("{day} 08:00:01.000 +00:00 INFO  send     second\n"),
        )
        .unwrap();
        let _stop = start_in(dir.path(), "app", 480);
        let out = tempfile::tempdir().unwrap();
        let path = log_export(
            out.path().to_string_lossy().into_owned(),
            "FaveShare log: test.txt".into(),
            vec!["Device: Mac".into()],
        )
        .unwrap();
        assert!(path.ends_with("FaveShare log- test.txt"), "{path}");
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("FaveShare activity log\nDevice: Mac\n"),
            "{text}"
        );
        let first = text.find("first").unwrap();
        let second = text.find("second").unwrap();
        let third = text.find("third").unwrap();
        assert!(first < second && second < third, "{text}");
        assert!(
            text.contains(&format!(
                "share  {day} 08:00:01.000 +00:00 INFO  send     second"
            )),
            "{text}"
        );

        log_clear();
        let left = read_all(dir.path());
        assert!(!left.contains("first") && !left.contains("second"));
        assert!(
            left.contains("Cleared the activity log"),
            "{left:?} {:?}",
            log_info()
        );
    }

    #[test]
    fn clearing_while_other_threads_log_keeps_later_lines() {
        // Case: four threads log continuously while the log is cleared 20 times; afterwards
        // one more line is written.
        // Expected: that line is in a file on disk (no writer is left on a removed file).
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _stop = start_in(dir.path(), "app", 0);
        let run = std::sync::Arc::new(AtomicBool::new(true));
        let writers: Vec<_> = (0..4)
            .map(|i| {
                let run = run.clone();
                std::thread::spawn(move || {
                    while run.load(Ordering::Relaxed) {
                        write(FfiLogLevel::Debug, "t", &format!("writer {i}"));
                    }
                })
            })
            .collect();
        for _ in 0..20 {
            log_clear();
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        run.store(false, Ordering::Relaxed);
        for w in writers {
            w.join().unwrap();
        }
        write(FfiLogLevel::Info, "t", "after the clears");
        assert!(read_all(dir.path()).contains("after the clears"));
    }

    #[test]
    fn panics_are_logged() {
        // Case: a thread panics after logging started.
        // Expected: an ERROR "panic" line with the message and place.
        let _s = SERIAL.lock().unwrap_or_else(|p| p.into_inner());
        let dir = tempfile::tempdir().unwrap();
        let _stop = start_in(dir.path(), "app", 0);
        let _ = std::thread::Builder::new()
            .name("boom".into())
            .spawn(|| panic!("test panic 42"))
            .unwrap()
            .join();
        let text = read_all(dir.path());
        assert!(
            text.contains("ERROR panic    Core panic on thread boom"),
            "{text}"
        );
        assert!(text.contains("test panic 42"));
    }

    #[test]
    fn nothing_is_written_before_start_or_with_an_empty_folder() {
        // Case: log_start with an empty folder.
        // Expected: an Invalid error.
        assert!(matches!(
            log_start(FfiLogConfig {
                dir: " ".into(),
                process: "app".into(),
                utc_offset_minutes: 0,
                header: vec![]
            }),
            Err(FfiError::Invalid { .. })
        ));
    }
}
