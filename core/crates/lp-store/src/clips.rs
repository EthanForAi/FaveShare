//! Clipboard sharing between this person's own devices ([`lp_model::ClipSource`]).
//!
//! * Offers: clips copied here (and ones received, so a third device can get them through a
//!   second) from the last 24 hours for text and the last `clip_file_minutes` for images and
//!   files. A file is hashed the first time it is offered; the file itself stays where it is.
//! * Receiving: text goes into History like a local copy; a file arrives only as name, size
//!   and hash. [`Store::download_clip`] (a tap) makes it wanted; the normal file transfer
//!   brings it, from whichever of our devices has it, into the asset store.
//! * Expiry ([`Store::expire_clips`]): a received file is deleted `clip_file_minutes` after it
//!   arrived (or after it was copied, if never downloaded). The source is never touched.
//! * Never to teammates: the sync engine offers clips, and serves clipboard files, only to
//!   devices of the same person.

use crate::util::{file_len, hash_file, lock};
use crate::Store;
use lp_model::clips::CLIP_TEXT_OFFER_MS;
use lp_model::{wall_ms, AssetHash, ClipOffer, ClipSource, CoreError, DeviceId, RecordId, Result};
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
        Ok(hashes.len())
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
                            let Ok((h, n)) = hash_file(&path) else { continue };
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
        let mut n = 0;
        for o in offers {
            if o.origin == self.device {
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
        Ok(n)
    }

    fn is_clip_file(&self, hash: &AssetHash) -> Result<bool> {
        self.history().holds_hash(hash)
    }
}
