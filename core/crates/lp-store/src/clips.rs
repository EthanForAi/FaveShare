//! Clipboard sharing between this person's own devices ([`lp_model::ClipSource`]).
//!
//! * Offers: clips copied here (and ones received, so a third device can get them through a
//!   second) from the last 24 hours for text and the last `clip_file_minutes` for images and
//!   files. A file is hashed the first time it is offered; the file itself stays where it is.
//! * Receiving: text goes into History like a local copy; a file arrives as name, size and
//!   hash and downloads by itself when it qualifies (`crate::clip_auto`: my devices, inside
//!   the window, at most 200 MB and the phone's "Download automatically" size); otherwise
//!   [`Store::download_clip`] (a tap) makes it wanted. Either way the normal file transfer
//!   brings it, from whichever of our devices has it, into the asset store.
//! * Expiry ([`Store::expire_clips`]): a received file is deleted `clip_file_minutes` after it
//!   arrived (or after it was copied, if never downloaded). The source is never touched.
//! * Never to teammates: the sync engine offers clips, and serves clipboard files, only to
//!   devices of the same person.

use crate::util::{ext_for_mime, file_len, hash_file, lock};
use crate::Store;
use lp_model::clips::CLIP_TEXT_OFFER_MS;
use lp_model::{
    wall_ms, AssetHash, ClipOffer, ClipSource, CoreError, DeviceId, FavoriteKind, RecordId, Result,
};
use std::path::PathBuf;

impl Store {
    /// How long received clipboard files stay, from the settings.
    pub fn clip_file_ttl_ms(&self) -> u64 {
        self.settings()
            .map(|s| s.clip_file_minutes as u64)
            .unwrap_or(30)
            .max(1)
            * 60_000
    }

    fn clipboard_sharing_on(&self) -> bool {
        self.settings()
            .map(|s| s.clipboard_sync && s.history_enabled)
            .unwrap_or(false)
    }

    /// The user tapped a file that came from another of their devices: download it.
    pub fn download_clip(&self, id: &RecordId) -> Result<()> {
        let clip = self.history().get(id)?;
        if let Some(h) = clip.asset_hash {
            if self.paths.asset(&h).is_file() {
                self.history().mark_downloaded(&h, wall_ms())?;
                return Ok(());
            }
        }
        let ttl = self.clip_file_ttl_ms();
        if clip.copied_at_ms + ttl < wall_ms() {
            return Err(CoreError::NotFound("this copy has expired".into()));
        }
        self.history().request_download(id)?;
        Ok(())
    }

    /// Store the preview the app made for an image or file clip; it goes out with the offer.
    pub fn set_clip_thumbnail(&self, id: &RecordId, jpeg: &[u8]) -> Result<()> {
        self.history().set_thumb(id, jpeg)
    }

    /// The preview of a clip (made here, or received with the offer).
    pub fn clip_thumbnail(&self, id: &RecordId) -> Result<Option<Vec<u8>>> {
        self.history().thumb(id)
    }

    /// The downloaded file of a received clip, if it is here.
    pub fn clip_file(&self, id: &RecordId) -> Result<Option<PathBuf>> {
        let clip = self.history().get(id)?;
        Ok(match (clip.from_device, clip.asset_hash) {
            (Some(_), Some(h)) => Some(self.paths.asset(&h)).filter(|p| p.is_file()),
            _ => None,
        })
    }

    /// The downloaded file of a received clip under a real file name, for copying it again or
    /// opening it in another app: assets are stored by hash without a name or extension, so
    /// pasting the asset itself gives other apps an unknown file instead of a picture.
    ///
    /// Returns a hard link `named/clip-<id>/<name>` to the asset (same volume, no copy), where
    /// `<name>` is the clip's file name (sanitized) or "Image" / "Video" / "File", with the
    /// extension of its type added when the name has none. Falls back to the asset path if the
    /// link can't be made. `None` while the file isn't here.
    ///
    /// Other clips' links older than an hour are removed first, so a link never keeps an
    /// expired file's bytes for long (the apps paste within seconds of asking).
    pub fn clip_file_named(&self, id: &RecordId) -> Result<Option<PathBuf>> {
        let named = self.paths.root.join("named");
        let dir = named.join(format!("clip-{}", id.to_hex()));
        remove_old_clip_links(&named, &dir, std::time::Duration::from_secs(3600));
        let Some(asset) = self.clip_file(id)? else {
            let _ = std::fs::remove_dir_all(&dir);
            return Ok(None);
        };
        let clip = self.history().get(id)?;
        let name = clip_file_name(&clip.text, clip.kind, clip.mime.as_deref());
        let target = dir.join(&name);
        if same_file(&asset, &target) {
            return Ok(Some(target));
        }
        // Several callers ask at the same moment when a picture arrives (the Mac puts it on the
        // clipboard while its History row draws the thumbnail). Each makes its link under a
        // name of its own and renames it into place, which replaces atomically: no caller
        // deletes another's folder half-way, so none fails and hands out the raw asset, which
        // pasted as a hash-named file without an extension instead of a picture.
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!(".{}-{n}.tmp", std::process::id()));
        let linked = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(&dir)?;
            std::fs::hard_link(&asset, &tmp)?;
            std::fs::rename(&tmp, &target)
        })();
        // A rename onto another link of the same file does nothing and leaves `tmp` behind.
        let _ = std::fs::remove_file(&tmp);
        if linked.is_ok() || same_file(&asset, &target) {
            remove_other_names(&dir, &name);
            return Ok(Some(target));
        }
        Ok(Some(asset))
    }

    /// Delete expired received files. Returns how many clips were removed.
    pub fn expire_clips(&self, now_ms: u64) -> Result<usize> {
        let hashes = self
            .history()
            .expire_received(now_ms, self.clip_file_ttl_ms())?;
        if hashes.is_empty() {
            return Ok(0);
        }
        let conn = lock(&self.db);
        self.gc_hashes_locked(&conn, &hashes)?;
        drop(conn);
        self.remove_named_links_of_gone_clips();
        Ok(hashes.len())
    }

    /// Removes `named/clip-<id>` folders whose clip is no longer in History, so a named copy
    /// never keeps an expired or removed file's bytes.
    fn remove_named_links_of_gone_clips(&self) {
        let Ok(entries) = std::fs::read_dir(self.paths.root.join("named")) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(hex) = name.strip_prefix("clip-") else {
                continue;
            };
            let gone = match RecordId::from_hex(hex) {
                Some(id) => matches!(self.history().get(&id), Err(CoreError::NotFound(_))),
                None => true,
            };
            if gone {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

/// The file name a received clip is copied under: its own name made safe for a file system
/// ("/", ":", "\" and control characters replaced, leading dots and spaces dropped, at most
/// 200 characters), or "Image" / "Video" / "File" when it has none; the extension of its type
/// is added when the name has no extension.
pub(crate) fn clip_file_name(name: &str, kind: FavoriteKind, mime: Option<&str>) -> String {
    let mut n: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect();
    n = n.trim().trim_start_matches('.').trim().to_string();
    if n.chars().count() > 200 {
        n = n
            .chars()
            .take(200)
            .collect::<String>()
            .trim_end()
            .to_string();
    }
    if n.is_empty() {
        n = match kind {
            FavoriteKind::Image => "Image",
            FavoriteKind::Video => "Video",
            _ => "File",
        }
        .to_string();
    }
    let has_ext = std::path::Path::new(&n)
        .extension()
        .is_some_and(|e| !e.is_empty());
    match mime.and_then(ext_for_type) {
        Some(ext) if !has_ext => format!("{n}.{ext}"),
        _ => n,
    }
}

/// The usual extension for a MIME type, or `None` if unknown.
fn ext_for_type(mime: &str) -> Option<&'static str> {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match ext_for_mime(&mime) {
        "bin" => match mime.as_str() {
            "video/mp4" => Some("mp4"),
            "video/quicktime" => Some("mov"),
            "application/pdf" => Some("pdf"),
            "text/plain" => Some("txt"),
            "application/zip" => Some("zip"),
            _ => None,
        },
        ext => Some(ext),
    }
}

/// Removes `named/clip-*` folders last changed more than `age` ago, except `keep`.
fn remove_old_clip_links(
    named: &std::path::Path,
    keep: &std::path::Path,
    age: std::time::Duration,
) {
    let Ok(entries) = std::fs::read_dir(named) else {
        return;
    };
    let now = std::time::SystemTime::now();
    for e in entries.flatten() {
        let p = e.path();
        if p == keep || !e.file_name().to_string_lossy().starts_with("clip-") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| now.duration_since(t).unwrap_or_default() > age)
            .unwrap_or(true);
        if old {
            let _ = std::fs::remove_dir_all(&p);
        }
    }
}

/// Removes the files in a clip's `named/` folder other than `keep` (a link under an older
/// name), leaving other callers' temporary links (".…tmp") alone.
fn remove_other_names(dir: &std::path::Path, keep: &str) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let n = e.file_name();
        let n = n.to_string_lossy();
        if n != keep && !n.starts_with('.') {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// True when both paths exist and are the same file (a hard link to it).
fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        // No inode numbers here: a link of the same length is taken as current; the asset
        // never changes (it is stored by hash), and a stale link is replaced on a mismatch.
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.len() == y.len(),
            _ => false,
        }
    }
}

impl ClipSource for Store {
    fn clip_offers(&self) -> Result<Vec<ClipOffer>> {
        if !self.clipboard_sharing_on() {
            return Ok(Vec::new());
        }
        let now = wall_ms();
        let ttl = self.clip_file_ttl_ms();
        let mut out = Vec::new();
        for c in self
            .history()
            .clips_since(now.saturating_sub(CLIP_TEXT_OFFER_MS))?
        {
            // Sent to this device on purpose: it stays here, it is not passed on.
            if c.sent {
                continue;
            }
            let origin = c.from_device.unwrap_or(self.device);
            if c.kind.is_textual() {
                out.push(ClipOffer {
                    id: c.id,
                    kind: c.kind,
                    text: Some(c.text),
                    file_name: None,
                    mime: None,
                    size: c.byte_size,
                    hash: None,
                    copied_at_ms: c.copied_at_ms,
                    origin,
                    thumb: None,
                });
                continue;
            }
            if c.copied_at_ms + ttl < now {
                continue;
            }
            let (hash, size) = match (c.from_device, c.asset_hash) {
                // Received: only if the file is here to pass on.
                (Some(_), Some(h)) => match file_len(&self.paths.asset(&h)) {
                    Some(n) => (h, n),
                    None => continue,
                },
                (Some(_), None) => continue,
                (None, known) => {
                    let Some(path) = c.file_path.clone().or(c.cache_path.clone()) else {
                        continue;
                    };
                    let Some(len) = file_len(&path) else { continue };
                    match known {
                        Some(h) if c.byte_size == Some(len) => (h, len),
                        _ => {
                            // Unreadable (permissions, removed meanwhile): not offered. An
                            // error here would withhold every other clip as well.
                            let Ok((h, n)) = hash_file(&path) else {
                                continue;
                            };
                            self.history().set_hash(&c.id, &h, n)?;
                            (h, n)
                        }
                    }
                }
            };
            out.push(ClipOffer {
                id: c.id,
                kind: c.kind,
                text: None,
                file_name: Some(c.text).filter(|t| !t.is_empty()),
                mime: c.mime,
                size: Some(size),
                hash: Some(hash),
                copied_at_ms: c.copied_at_ms,
                origin,
                thumb: self.history().thumb(&c.id)?,
            });
        }
        Ok(out)
    }

    fn receive_clips(&self, _from: &DeviceId, offers: &[ClipOffer]) -> Result<usize> {
        if !self.clipboard_sharing_on() {
            return Ok(0);
        }
        let now = wall_ms();
        let ttl = self.clip_file_ttl_ms();
        let removed = self.removed_clip_ids()?;
        let mut n = 0;
        for o in offers {
            // Removed from History here: the offer still going round must not bring it back.
            if o.origin == self.device || removed.contains(&o.id) {
                continue;
            }
            let fresh = if o.kind.is_textual() {
                o.text.is_some() && o.copied_at_ms + CLIP_TEXT_OFFER_MS >= now
            } else {
                o.hash.is_some() && o.copied_at_ms + ttl >= now
            };
            if fresh && self.history().insert_received(o)? {
                n += 1;
            }
        }
        if n > 0 {
            self.history().notify_changed();
        }
        // Images and files from my devices download by themselves (`crate::clip_auto`). Also
        // for offers that were here already: a phone gets them again each time it opens.
        self.auto_download_clips_at(now)?;
        Ok(n)
    }

    fn is_clip_file(&self, hash: &AssetHash) -> Result<bool> {
        self.history().holds_hash(hash)
    }
}

#[cfg(test)]
mod tests {
    use super::clip_file_name;
    use lp_model::FavoriteKind::{File, Image, Video};

    #[test]
    fn clip_file_name_table() {
        // Case → expected name for copying a received clip.
        let cases = [
            ("", Image, Some("image/png"), "Image.png"),
            ("", Image, Some("image/jpeg"), "Image.jpg"),
            ("", Image, Some("image/heic"), "Image.heic"),
            ("", Video, Some("video/quicktime"), "Video.mov"),
            ("", Video, Some("video/mp4"), "Video.mp4"),
            ("", File, Some("application/pdf"), "File.pdf"),
            ("", File, Some("application/x-unknown"), "File"),
            ("", Image, None, "Image"),
            ("report.pdf", File, Some("application/pdf"), "report.pdf"),
            ("photo", Image, Some("image/jpeg"), "photo.jpg"),
            ("photo.JPG", Image, Some("image/jpeg"), "photo.JPG"),
            ("a/b:c\\d", Image, Some("image/png"), "a-b-c-d.png"),
            ("  .hidden ", File, Some("text/plain"), "hidden.txt"),
            ("...", Image, Some("image/png"), "Image.png"),
            ("line\nbreak.txt", File, None, "line break.txt"),
            ("截图", Image, Some("image/PNG; charset=x"), "截图.png"),
        ];
        for (name, kind, mime, want) in cases {
            assert_eq!(clip_file_name(name, kind, mime), want, "{name:?} {mime:?}");
        }
        // Longer than 200 characters: cut to 200, then the extension added.
        let long = "长".repeat(250);
        let got = clip_file_name(&long, Image, Some("image/png"));
        assert_eq!(got.chars().count(), 204);
        assert!(got.ends_with(".png"));
    }
}
