//! Files FaveShare puts on a computer's clipboard (`docs/batch-clipboard.md`).
//!
//! Received files are stored by hash without a name, and the clipboard holds *paths*: each time
//! the app puts received files on the clipboard (items sent here, History's Copy) it asks
//! [`Store::files_for_clipboard`] for a **batch**: a folder `named/batch-<id>/` with one hard
//! link per file under its real name (a copy where hard links don't work). The links cost no
//! space; the bytes belong to the History rows, which keep them by the History limits.
//!
//! * The batch stays while it is on the clipboard. The app reports every clipboard change it
//!   sees ([`Store::clipboard_changed`], with the system's change count) and the count right
//!   after its own write ([`Store::clipboard_written`]); a different count means the batch was
//!   replaced. A newer batch replaces the older one at once.
//! * A replaced batch is deleted [`CLIPBOARD_GRACE_MS`] later ([`Store::sweep_clipboard_batches`],
//!   every minute): apps that read pasted files lazily (chat uploads, browsers, AI tools, an
//!   Explorer copy in progress) still find them. A folder that can't be deleted yet (Windows: a
//!   file still open) is retried on the next sweep.
//! * A file whose clip left History (Clear, Remove, retention) leaves its batch at the next
//!   sweep, so a link never keeps removed bytes alive. Folders the bookkeeping doesn't know
//!   (a crash between link and record) go after an hour.
//! * Only `named/batch-*` folders this module made are ever deleted.
//! * Items sent here one at a time (a share sheet that takes one photo per share) add up:
//!   [`Store::files_for_sent_clipboard`] adds them to the batch still on the clipboard when
//!   that batch also came from sends and its last addition was under [`CLIPBOARD_JOIN_MS`] ago,
//!   so one paste gives them all.
//!
//! The bookkeeping is a setting (`clipboard.batches`), so it survives quits and restarts.

use crate::clips::clip_file_name;
use crate::portable::link_or_copy;
use crate::Store;
use lp_model::{CoreError, RecordId, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// How long a batch's files stay after the clipboard changed (15 minutes).
pub const CLIPBOARD_GRACE_MS: u64 = 15 * 60_000;
/// Items sent here within this long of the last send (1 minute) join the batch still on the
/// clipboard instead of replacing it.
pub const CLIPBOARD_JOIN_MS: u64 = 60_000;
/// Setting key of the bookkeeping.
const BATCHES_KEY: &str = "clipboard.batches";
/// Batches remembered at most (the oldest replaced ones are deleted first beyond this).
const MAX_BATCHES: usize = 50;
/// Unknown `batch-*` folders older than this are removed.
const ORPHAN_AGE: std::time::Duration = std::time::Duration::from_secs(3600);
/// Folder name prefix of a batch.
const BATCH_PREFIX: &str = "batch-";

/// One file of a batch: the clip and the path to put on the clipboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClipboardFile {
    pub clip_id: RecordId,
    pub path: PathBuf,
    /// True when the path is a named link or copy in the batch folder; false when only the
    /// stored file (no name) could be given.
    pub named: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct BatchFile {
    /// Clip id (hex).
    clip: String,
    /// File name inside the batch folder.
    name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Batch {
    /// Folder name under `named/` ("batch-…").
    dir: String,
    files: Vec<BatchFile>,
    /// When it was made (Unix ms).
    at: u64,
    /// When files were last added to it by a send (Unix ms); only batches made by sends have it,
    /// and only those take later sends ([`CLIPBOARD_JOIN_MS`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sent_at: Option<u64>,
    /// The clipboard change count right after the app wrote it, once reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    change: Option<i64>,
    /// When it left the clipboard (Unix ms); deleted [`CLIPBOARD_GRACE_MS`] later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replaced: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Batches {
    batches: Vec<Batch>,
}

/// What a sweep did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BatchSweep {
    /// Batch folders deleted (grace over, or unknown and old).
    pub removed: usize,
    /// Files taken out of kept batches because their clip left History.
    pub files_removed: usize,
    /// Batch folders that couldn't be deleted yet (kept for the next sweep).
    pub retry: usize,
}

/// The state of the batches, for tests and the activity log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClipboardBatchInfo {
    /// The folder of the batch still on the clipboard, if any.
    pub current: Option<PathBuf>,
    /// Folders of replaced batches waiting for their grace period, with when each was replaced.
    pub pending: Vec<(PathBuf, u64)>,
}

impl Store {
    fn named_dir(&self) -> PathBuf {
        self.paths.root.join("named")
    }

    fn load_batches(&self) -> Batches {
        self.get_setting(BATCHES_KEY)
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default()
    }

    fn save_batches(&self, b: &Batches) -> Result<()> {
        let v = serde_json::to_value(b).map_err(|e| CoreError::Invalid(e.to_string()))?;
        self.set_setting(BATCHES_KEY, &v)
    }

    /// Makes a batch for putting the received files of `ids` on the clipboard, in that order,
    /// and records it as the one on the clipboard (an older batch counts as replaced now).
    ///
    /// Clips that are text, not received from another device, gone, or whose file isn't here
    /// are skipped. Names are the clips' own (made safe, extension added when missing) and are
    /// unique within the batch ("Photo.jpg", "Photo 2.jpg"; compared ignoring case). Returns an
    /// empty list (and records nothing) when no file qualifies.
    pub fn files_for_clipboard(&self, ids: &[RecordId], now_ms: u64) -> Result<Vec<ClipboardFile>> {
        self.make_batch(ids, now_ms, false)
    }

    /// Like [`Store::files_for_clipboard`], for items that were just sent here: when the batch
    /// on the clipboard also came from sends and its last send was at most
    /// [`CLIPBOARD_JOIN_MS`] ago, the new files join it and the result is the whole batch
    /// (its earlier files first, then the new ones), so the app puts all of them on the
    /// clipboard again. Otherwise a new batch, as [`Store::files_for_clipboard`].
    pub fn files_for_sent_clipboard(
        &self,
        ids: &[RecordId],
        now_ms: u64,
    ) -> Result<Vec<ClipboardFile>> {
        self.make_batch(ids, now_ms, true)
    }

    fn make_batch(&self, ids: &[RecordId], now_ms: u64, sent: bool) -> Result<Vec<ClipboardFile>> {
        let mut state = self.load_batches();
        let named_dir = self.named_dir();
        // The batch these files join, if any: the current one, made by sends, recently.
        let join = if sent {
            state.batches.iter().rposition(|b| {
                b.replaced.is_none()
                    && b.sent_at
                        .is_some_and(|t| now_ms >= t && now_ms - t <= CLIPBOARD_JOIN_MS)
                    && named_dir.join(&b.dir).is_dir()
            })
        } else {
            None
        };
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir_name = match join {
            Some(i) => state.batches[i].dir.clone(),
            None => {
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("{BATCH_PREFIX}{now_ms}-{}-{n}", std::process::id())
            }
        };
        let dir = named_dir.join(&dir_name);

        let mut out = Vec::new();
        let mut files = Vec::new();
        let mut taken: HashSet<String> = HashSet::new();
        // The joined batch's files that are still there come first, under the names they have.
        let mut earlier = Vec::new();
        if let Some(i) = join {
            for f in &state.batches[i].files {
                taken.insert(f.name.to_lowercase());
                let path = dir.join(&f.name);
                if let (Some(id), true) = (RecordId::from_hex(&f.clip), path.is_file()) {
                    earlier.push(ClipboardFile {
                        clip_id: id,
                        path,
                        named: true,
                    });
                }
            }
        }
        for id in ids {
            let clip = match self.history().get(id) {
                Ok(c) => c,
                Err(CoreError::NotFound(_)) => continue,
                Err(e) => return Err(e),
            };
            if clip.kind.is_textual() || clip.from_device.is_none() {
                continue;
            }
            let Some(asset) = self.clip_file(id)? else {
                continue;
            };
            let name = unique_name(
                &clip_file_name(&clip.text, clip.kind, clip.mime.as_deref()),
                &mut taken,
            );
            let target = dir.join(&name);
            let made = std::fs::create_dir_all(&dir).and_then(|_| link_or_copy(&asset, &target));
            match made {
                Ok(_) => {
                    files.push(BatchFile {
                        clip: id.to_hex(),
                        name,
                    });
                    out.push(ClipboardFile {
                        clip_id: *id,
                        path: target,
                        named: true,
                    });
                }
                Err(_) => {
                    // Neither a link nor a copy (no space, permissions): the stored file
                    // itself still pastes its bytes, just without its name (`named: false`,
                    // which the caller logs).
                    out.push(ClipboardFile {
                        clip_id: *id,
                        path: asset,
                        named: false,
                    });
                }
            }
        }
        if out.is_empty() {
            if join.is_none() {
                let _ = std::fs::remove_dir(&dir);
            }
            return Ok(out);
        }
        if let Some(i) = join {
            // The same batch, written again: its change count comes with the new write.
            let b = &mut state.batches[i];
            b.files.extend(files);
            b.sent_at = Some(now_ms);
            b.change = None;
            earlier.extend(out);
            out = earlier;
        } else {
            for b in state.batches.iter_mut() {
                if b.replaced.is_none() {
                    b.replaced = Some(now_ms);
                }
            }
            if !files.is_empty() {
                state.batches.push(Batch {
                    dir: dir_name,
                    files,
                    at: now_ms,
                    sent_at: sent.then_some(now_ms),
                    change: None,
                    replaced: None,
                });
            }
        }
        self.trim_batches(&mut state);
        self.save_batches(&state)?;
        Ok(out)
    }

    /// The app wrote the newest batch to the clipboard; `change` is the clipboard's change
    /// count right after (Mac `changeCount`, Windows `GetClipboardSequenceNumber`).
    pub fn clipboard_written(&self, change: i64) -> Result<()> {
        let mut state = self.load_batches();
        let Some(b) = state
            .batches
            .iter_mut()
            .rev()
            .find(|b| b.replaced.is_none())
        else {
            return Ok(());
        };
        if b.change == Some(change) {
            return Ok(());
        }
        b.change = Some(change);
        self.save_batches(&state)
    }

    /// The app saw the clipboard at `change` (each new change, and once when it starts). If
    /// that isn't the count of the batch's own write, the batch has left the clipboard: its
    /// grace period starts now. Returns true when a batch was marked replaced.
    pub fn clipboard_changed(&self, change: i64, now_ms: u64) -> Result<bool> {
        let mut state = self.load_batches();
        let mut marked = false;
        for b in state.batches.iter_mut() {
            if b.replaced.is_none() && b.change != Some(change) {
                b.replaced = Some(now_ms);
                marked = true;
            }
        }
        if marked {
            self.save_batches(&state)?;
        }
        Ok(marked)
    }

    /// Deletes the batches whose grace period is over, takes files of clips no longer in
    /// History out of the others, and removes unknown old `batch-*` folders.
    pub fn sweep_clipboard_batches(&self, now_ms: u64) -> Result<BatchSweep> {
        let mut state = self.load_batches();
        let before = state.clone();
        let named_dir = self.named_dir();
        let mut report = BatchSweep::default();
        let mut kept = Vec::with_capacity(state.batches.len());
        for mut b in std::mem::take(&mut state.batches) {
            let due = b
                .replaced
                .is_some_and(|r| r.saturating_add(CLIPBOARD_GRACE_MS) <= now_ms);
            if due {
                if remove_batch_dir(&named_dir, &b.dir) {
                    report.removed += 1;
                } else {
                    report.retry += 1;
                    kept.push(b);
                }
                continue;
            }
            let dir = named_dir.join(&b.dir);
            b.files.retain(|f| {
                let gone = match RecordId::from_hex(&f.clip) {
                    Some(id) => matches!(self.history().get(&id), Err(CoreError::NotFound(_))),
                    None => true,
                };
                if !gone {
                    return true;
                }
                match std::fs::remove_file(dir.join(&f.name)) {
                    Ok(()) => {
                        report.files_removed += 1;
                        false
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                    Err(_) => true,
                }
            });
            kept.push(b);
        }
        state.batches = kept;
        // Folders nobody knows about.
        let known: HashSet<&str> = state.batches.iter().map(|b| b.dir.as_str()).collect();
        if let Ok(entries) = std::fs::read_dir(&named_dir) {
            let now = std::time::SystemTime::now();
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if !name.starts_with(BATCH_PREFIX) || known.contains(name.as_str()) {
                    continue;
                }
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .map(|t| now.duration_since(t).unwrap_or_default() > ORPHAN_AGE)
                    .unwrap_or(true);
                if old && remove_batch_dir(&named_dir, &name) {
                    report.removed += 1;
                }
            }
        }
        if state != before {
            self.save_batches(&state)?;
        }
        Ok(report)
    }

    /// The batch on the clipboard and the ones in their grace period.
    pub fn clipboard_batches(&self) -> ClipboardBatchInfo {
        let named_dir = self.named_dir();
        let mut info = ClipboardBatchInfo::default();
        for b in self.load_batches().batches {
            match b.replaced {
                None => info.current = Some(named_dir.join(&b.dir)),
                Some(r) => info.pending.push((named_dir.join(&b.dir), r)),
            }
        }
        info
    }

    /// Keeps at most [`MAX_BATCHES`]: the oldest replaced batches go first.
    fn trim_batches(&self, state: &mut Batches) {
        let named_dir = self.named_dir();
        while state.batches.len() > MAX_BATCHES {
            let Some(i) = state.batches.iter().position(|b| b.replaced.is_some()) else {
                break;
            };
            let b = state.batches.remove(i);
            remove_batch_dir(&named_dir, &b.dir);
        }
    }
}

/// Deletes `named/<dir>` if it is a batch folder; true when it is gone afterwards.
fn remove_batch_dir(named_dir: &Path, dir: &str) -> bool {
    // Only a plain folder name made here: never a path, never anything else under `named/`.
    if !dir.starts_with(BATCH_PREFIX) || dir.contains(['/', '\\']) || dir.contains("..") {
        return true;
    }
    let p = named_dir.join(dir);
    match std::fs::remove_dir_all(&p) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => true,
        Err(_) => !p.exists(),
    }
}

/// `name`, or "stem 2.ext", "stem 3.ext"… when an earlier file of the batch has it (ignoring
/// case, as the Mac's and Windows' usual file systems do). Records the result in `taken`.
pub(crate) fn unique_name(name: &str, taken: &mut HashSet<String>) -> String {
    let mut candidate = name.to_string();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    let mut k = 2;
    while taken.contains(&candidate.to_lowercase()) {
        candidate = format!("{stem} {k}{ext}");
        k += 1;
    }
    taken.insert(candidate.to_lowercase());
    candidate
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_names() {
        // Case: names repeat within one batch, with and without extensions, other case.
        // Expected: the first keeps its name; later ones get " 2", " 3" before the extension.
        let mut t = HashSet::new();
        assert_eq!(unique_name("IMG_0001.HEIC", &mut t), "IMG_0001.HEIC");
        assert_eq!(unique_name("IMG_0001.HEIC", &mut t), "IMG_0001 2.HEIC");
        assert_eq!(unique_name("img_0001.heic", &mut t), "img_0001 3.heic");
        assert_eq!(unique_name("Notes", &mut t), "Notes");
        assert_eq!(unique_name("Notes", &mut t), "Notes 2");
        assert_eq!(unique_name("archive.tar.gz", &mut t), "archive.tar.gz");
        assert_eq!(unique_name("archive.tar.gz", &mut t), "archive.tar 2.gz");
        // Case: "Photo 2.jpg" is itself a real name taken before the duplicate of "Photo.jpg".
        // Expected: the duplicate skips to " 3".
        let mut t = HashSet::new();
        assert_eq!(unique_name("Photo.jpg", &mut t), "Photo.jpg");
        assert_eq!(unique_name("Photo 2.jpg", &mut t), "Photo 2.jpg");
        assert_eq!(unique_name("Photo.jpg", &mut t), "Photo 3.jpg");
    }

    #[test]
    fn removes_only_batch_folders() {
        // Case: names that aren't batch folders, or try to leave `named/`.
        // Expected: nothing is deleted (reported as gone so the record is dropped).
        let d = tempfile::tempdir().unwrap();
        let named = d.path().join("named");
        std::fs::create_dir_all(named.join("clip-ab")).unwrap();
        std::fs::create_dir_all(d.path().join("keep")).unwrap();
        assert!(remove_batch_dir(&named, "clip-ab"));
        assert!(remove_batch_dir(&named, "batch-../../keep"));
        assert!(remove_batch_dir(&named, "../keep"));
        assert!(named.join("clip-ab").is_dir());
        assert!(d.path().join("keep").is_dir());
        // Case: a real batch folder with files. Expected: deleted.
        std::fs::create_dir_all(named.join("batch-1-2-3")).unwrap();
        std::fs::write(named.join("batch-1-2-3").join("a.txt"), b"x").unwrap();
        assert!(remove_batch_dir(&named, "batch-1-2-3"));
        assert!(!named.join("batch-1-2-3").exists());
    }
}
