//! Automatic download of images, videos and files copied on this person's other devices.
//!
//! A clip offer (name, size, hash) from one of my own devices is downloaded without a tap when:
//! * clipboard sharing and History are on;
//! * it came from one of this person's devices (My devices), never a teammate's, and was not
//!   sent here on purpose ("Send to …" files arrive whole already);
//! * it is still inside the clip window (`clips.file_minutes`, counted from the copy);
//! * its size is known and at most the limit: [`CLIP_AUTO_DOWNLOAD_MAX_BYTES`] (200 MB) on every
//!   device, and on a phone also the "Download automatically" setting (`phone_auto_download_mb`:
//!   5 / 20 / 100 MB, or -1 = Always, the default);
//! * it is not downloaded, already asked for, or removed from History here.
//!
//! "Downloaded automatically" means exactly what a Download tap does: the clip is marked wanted
//! (or, when its bytes are already here, downloaded now), the normal file transfer brings it
//! (resuming a partial file, pausing when space is short), and the copy expires
//! `clips.file_minutes` after it arrived. Nothing here touches the system clipboard.
//!
//! It runs when offers arrive ([`lp_model::ClipSource::receive_clips`]; a phone gets them when
//! the app opens and while it stays open) and when settings change.

use crate::history::HistoryClip;
use crate::Store;
use lp_model::{wall_ms, DeviceId, MemberOp, RecordId, Result, SyncStore};
use serde_json::Value;
use std::collections::HashSet;

/// Largest image, video or file downloaded without a tap (200 MB), on every device. Bigger ones
/// keep their Download button. The phone "computer clipboard on open" feature uses the same cap.
pub const CLIP_AUTO_DOWNLOAD_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// How many removed received clip ids are remembered (newest), so an offer still going round
/// does not bring a removed clip back.
pub const CLIP_REMOVED_KEEP: usize = 1000;
const REMOVED_KEY: &str = "clips.removed";

/// Everything [`pick_auto_downloads`] decides with besides the clips.
#[derive(Clone, Debug)]
pub struct ClipAutoRules<'a> {
    pub now_ms: u64,
    /// The clip file window (`clips.file_minutes`).
    pub window_ms: u64,
    /// Clipboard sharing and History are on.
    pub enabled: bool,
    /// Largest size downloaded automatically here (0 = none).
    pub limit_bytes: u64,
    /// This person's other devices (any kind), never teammates' devices.
    pub my_devices: &'a HashSet<DeviceId>,
}

/// The received file clips to download now (see the module docs), in the order given.
pub fn pick_auto_downloads<'c>(
    clips: &'c [HistoryClip],
    r: &ClipAutoRules<'_>,
) -> Vec<&'c HistoryClip> {
    if !r.enabled || r.limit_bytes == 0 {
        return Vec::new();
    }
    clips
        .iter()
        .filter(|c| !c.kind.is_textual() && !c.sent)
        .filter(|c| c.from_device.is_some_and(|d| r.my_devices.contains(&d)))
        .filter(|c| c.asset_hash.is_some() && !c.want && c.downloaded_at_ms.is_none())
        .filter(|c| c.copied_at_ms.saturating_add(r.window_ms) >= r.now_ms)
        .filter(|c| c.byte_size.is_some_and(|n| n <= r.limit_bytes))
        .collect()
}

impl Store {
    /// This person's devices in My devices other than this one whose kind passes `keep`.
    pub(crate) fn my_other_devices_where(
        &self,
        keep: impl Fn(lp_model::DeviceKind) -> bool,
    ) -> Result<HashSet<DeviceId>> {
        let people = self.people()?;
        let me = people.person_of(&self.device);
        let mut out = HashSet::new();
        for e in self.membership_log()? {
            match e.op {
                MemberOp::Add { device, kind, .. } => {
                    if keep(kind) && device != self.device && people.person_of(&device) == me {
                        out.insert(device);
                    } else {
                        out.remove(&device);
                    }
                }
                MemberOp::Remove { device } => {
                    out.remove(&device);
                }
                _ => {}
            }
        }
        Ok(out)
    }

    /// The largest clip file downloaded here without a tap: the 200 MB cap, and on a phone the
    /// "Download automatically" setting too.
    pub fn clip_auto_download_limit(&self) -> Result<u64> {
        let phone = if self.profile == crate::Profile::Phone {
            self.phone_threshold()?
        } else {
            u64::MAX
        };
        Ok(phone.min(CLIP_AUTO_DOWNLOAD_MAX_BYTES))
    }

    /// Start downloading every received clip file that qualifies (module docs) at `now_ms`.
    /// Returns how many were started (or found already here).
    pub fn auto_download_clips_at(&self, now_ms: u64) -> Result<usize> {
        let s = self.settings()?;
        let enabled = s.clipboard_sync && s.history_enabled;
        if !enabled {
            return Ok(0);
        }
        let window_ms = self.clip_file_ttl_ms();
        let clips = self
            .history()
            .clips_since(now_ms.saturating_sub(window_ms))?;
        let my_devices = self.my_other_devices_where(|_| true)?;
        let rules = ClipAutoRules {
            now_ms,
            window_ms,
            enabled,
            limit_bytes: self.clip_auto_download_limit()?,
            my_devices: &my_devices,
        };
        let picks = pick_auto_downloads(&clips, &rules);
        if picks.is_empty() {
            return Ok(0);
        }
        let mut want = Vec::new();
        for c in &picks {
            let Some(h) = c.asset_hash else { continue };
            if self.paths.asset(&h).is_file() {
                // Already here (a favorite, or another clip with the same bytes).
                self.history().mark_downloaded(&h, now_ms)?;
            } else {
                want.push(c.id);
            }
        }
        self.history().set_want(&want)?;
        for c in &picks {
            // Never the file name: only the clip id, kind and size.
            tracing::info!(
                "op clip.auto_download clip={} kind={} bytes={}",
                &c.id.to_hex()[..8],
                c.kind.as_str(),
                c.byte_size.unwrap_or(0)
            );
        }
        Ok(picks.len())
    }

    /// [`Self::auto_download_clips_at`] now.
    pub fn auto_download_clips(&self) -> Result<usize> {
        self.auto_download_clips_at(wall_ms())
    }

    /// Received clip ids removed from History here (newest last).
    pub fn removed_clip_ids(&self) -> Result<HashSet<RecordId>> {
        Ok(self
            .get_setting(REMOVED_KEY)?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().and_then(RecordId::from_hex))
            .collect())
    }

    fn remember_removed(&self, removed: &[RecordId]) -> Result<()> {
        if removed.is_empty() {
            return Ok(());
        }
        let mut ids: Vec<RecordId> = self
            .get_setting(REMOVED_KEY)?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().and_then(RecordId::from_hex))
            .collect();
        ids.retain(|i| !removed.contains(i));
        ids.extend_from_slice(removed);
        let skip = ids.len().saturating_sub(CLIP_REMOVED_KEEP);
        let v = Value::from(
            ids[skip..]
                .iter()
                .map(|i| Value::from(i.to_hex()))
                .collect::<Vec<_>>(),
        );
        self.set_setting(REMOVED_KEY, &v)
    }

    /// Remove clips from History. Clips received from my other devices are remembered so the
    /// offer, which keeps going round for a while, does not bring them back (or download them
    /// again); their downloaded files are released.
    pub fn remove_clips(&self, ids: &[RecordId]) -> Result<usize> {
        let mut received = Vec::new();
        let mut hashes = Vec::new();
        for id in ids {
            if let Ok(c) = self.history().get(id) {
                if c.from_device.is_some() && !c.sent {
                    received.push(c.id);
                }
                hashes.extend(c.asset_hash);
            }
        }
        self.remember_removed(&received)?;
        let n = self.history().remove(ids)?;
        self.release_clip_files(&hashes)?;
        Ok(n)
    }

    /// Clear History (pinned clips stay), remembering received clips as [`Self::remove_clips`]
    /// does.
    pub fn clear_clips(&self) -> Result<usize> {
        let mut received = Vec::new();
        let mut hashes = Vec::new();
        for c in self.history().clips_since(0)? {
            if c.pinned {
                continue;
            }
            if c.from_device.is_some() && !c.sent {
                received.push(c.id);
            }
            hashes.extend(c.asset_hash);
        }
        self.remember_removed(&received)?;
        let n = self.history().clear()?;
        self.release_clip_files(&hashes)?;
        Ok(n)
    }

    /// Delete the files of removed clips that nothing else needs (a favorite, another clip, an
    /// unfinished download keep them).
    fn release_clip_files(&self, hashes: &[lp_model::AssetHash]) -> Result<()> {
        if hashes.is_empty() {
            return Ok(());
        }
        // Hashes no remaining clip holds; the GC still keeps those a favorite or a download needs.
        let free: Vec<lp_model::AssetHash> = hashes
            .iter()
            .copied()
            .filter(|h| !self.history().holds_hash(h).unwrap_or(true))
            .collect();
        let conn = crate::util::lock(&self.db);
        self.gc_hashes_locked(&conn, &free)?;
        drop(conn);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::StoredAs;
    use lp_model::{AssetHash, FavoriteKind};

    const MIN: u64 = 60_000;
    const MB: u64 = 1024 * 1024;
    const NOW: u64 = 1_000_000_000_000;
    const WINDOW: u64 = 30 * MIN;
    const MAC: DeviceId = DeviceId([1; 16]);
    const PHONE2: DeviceId = DeviceId([3; 16]);
    const TEAMMATE: DeviceId = DeviceId([4; 16]);

    fn file(id: u8, from: Option<DeviceId>, at: u64, size: u64) -> HistoryClip {
        HistoryClip {
            id: RecordId([id; 16]),
            kind: FavoriteKind::Image,
            text: "photo.jpg".into(),
            source_app: None,
            copied_at_ms: at,
            byte_size: Some(size),
            stored_as: StoredAs::Text { bytes: 0 },
            pinned: false,
            source_missing: false,
            favorited_as: None,
            file_path: None,
            bookmark: None,
            mime: Some("image/jpeg".into()),
            cache_path: None,
            from_device: from,
            asset_hash: Some(AssetHash([id; 32])),
            want: false,
            downloaded_at_ms: None,
            sent: false,
        }
    }

    fn pick(clips: &[HistoryClip], limit: u64, enabled: bool) -> Vec<u8> {
        let mine: HashSet<DeviceId> = [MAC, PHONE2].into_iter().collect();
        let r = ClipAutoRules {
            now_ms: NOW,
            window_ms: WINDOW,
            enabled,
            limit_bytes: limit,
            my_devices: &mine,
        };
        pick_auto_downloads(clips, &r)
            .into_iter()
            .map(|c| c.id.0[0])
            .collect()
    }

    #[test]
    fn a_fresh_file_from_my_device_is_picked() {
        // Case: an image copied on my Mac 1 minute ago, 2 MB, limit 200 MB.
        // Expected: picked.
        let c = [file(1, Some(MAC), NOW - MIN, 2 * MB)];
        assert_eq!(pick(&c, 200 * MB, true), vec![1]);
        // Case: the same from my other phone. Expected: picked (every kind of my devices).
        let c = [file(2, Some(PHONE2), NOW - MIN, 2 * MB)];
        assert_eq!(pick(&c, 200 * MB, true), vec![2]);
    }

    #[test]
    fn size_limit_edges() {
        // Case: exactly the limit, one byte over, and an unknown size.
        // Expected: only the one at the limit.
        let c = [
            file(1, Some(MAC), NOW - MIN, 20 * MB),
            file(2, Some(MAC), NOW - MIN, 20 * MB + 1),
            HistoryClip {
                byte_size: None,
                ..file(3, Some(MAC), NOW - MIN, 0)
            },
        ];
        assert_eq!(pick(&c, 20 * MB, true), vec![1]);
        // Case: limit 0 ("never"). Expected: nothing.
        assert_eq!(pick(&c, 0, true), Vec::<u8>::new());
        // Case: an empty file (0 bytes) with a positive limit. Expected: picked.
        assert_eq!(
            pick(&[file(4, Some(MAC), NOW - MIN, 0)], 5 * MB, true),
            vec![4]
        );
    }

    #[test]
    fn window_edges() {
        // Case: copied exactly 30 minutes ago; 30 min + 1 ms ago; 1 minute in the future.
        // Expected: the first and the last.
        let c = [
            file(1, Some(MAC), NOW - WINDOW, MB),
            file(2, Some(MAC), NOW - WINDOW - 1, MB),
            file(3, Some(MAC), NOW + MIN, MB),
        ];
        assert_eq!(pick(&c, 200 * MB, true), vec![1, 3]);
    }

    #[test]
    fn never_teammates_own_copies_sent_items_or_text() {
        // Case: from a teammate's device, copied here, sent here on purpose, and a text clip.
        // Expected: none of them.
        let text = HistoryClip {
            kind: FavoriteKind::Text,
            asset_hash: None,
            ..file(4, Some(MAC), NOW - MIN, 10)
        };
        let sent = HistoryClip {
            sent: true,
            ..file(3, Some(MAC), NOW - MIN, MB)
        };
        let c = [
            file(1, Some(TEAMMATE), NOW - MIN, MB),
            file(2, None, NOW - MIN, MB),
            sent,
            text,
        ];
        assert_eq!(pick(&c, 200 * MB, true), Vec::<u8>::new());
    }

    #[test]
    fn already_wanted_or_downloaded_or_hashless_is_skipped() {
        // Case: one already wanted (tapped or picked before), one downloaded, one without a
        // hash, one fresh. Expected: only the fresh one.
        let wanted = HistoryClip {
            want: true,
            ..file(1, Some(MAC), NOW - MIN, MB)
        };
        let done = HistoryClip {
            downloaded_at_ms: Some(NOW - MIN),
            ..file(2, Some(MAC), NOW - MIN, MB)
        };
        let hashless = HistoryClip {
            asset_hash: None,
            ..file(3, Some(MAC), NOW - MIN, MB)
        };
        let c = [wanted, done, hashless, file(4, Some(MAC), NOW - MIN, MB)];
        assert_eq!(pick(&c, 200 * MB, true), vec![4]);
    }

    #[test]
    fn disabled_means_nothing() {
        // Case: clipboard sharing or History off (enabled = false). Expected: nothing.
        let c = [file(1, Some(MAC), NOW - MIN, MB)];
        assert_eq!(pick(&c, 200 * MB, false), Vec::<u8>::new());
    }

    #[test]
    fn video_and_file_kinds_are_picked_like_images() {
        // Case: a video and a PDF from my Mac. Expected: both, in the order given.
        let v = HistoryClip {
            kind: FavoriteKind::Video,
            ..file(1, Some(MAC), NOW - MIN, 50 * MB)
        };
        let f = HistoryClip {
            kind: FavoriteKind::File,
            ..file(2, Some(MAC), NOW - 2 * MIN, MB)
        };
        assert_eq!(pick(&[v, f], 200 * MB, true), vec![1, 2]);
    }
}
