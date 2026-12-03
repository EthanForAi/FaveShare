//! "Copied on my computer, ready to paste on my phone": when a phone app comes to the
//! foreground it asks which clip (if any) to put on the phone's system clipboard.
//!
//! The rule (one implementation for iPhone and Android):
//! * only on a phone (iPhone, Android), with clipboard sharing, History and the
//!   "computer clipboard to this phone" setting on;
//! * only the single newest clip copied on one of this person's desktop devices (Mac,
//!   Windows) — never one copied here, on another phone, on a teammate's device, or sent on
//!   purpose ("Send to …" puts those on the clipboard itself);
//! * copied within the clip file window (`clips.file_minutes`, default 30 min);
//! * not applied before (the ids are remembered, setting `clips.applied`);
//! * newer than the newest clip copied on this phone or sent here (the phone's own copy wins).
//!
//! The app writes the clipboard and then calls [`Store::mark_desktop_clip_applied`]. A file
//! larger than [`DESKTOP_CLIP_AUTO_MAX_BYTES`] is not downloaded automatically: the app shows a
//! hint once and marks it applied.

use crate::history::HistoryClip;
use crate::Store;
use lp_model::{wall_ms, DeviceId, DeviceKind, MemberOp, RecordId, Result, SyncStore};
use serde_json::Value;
use std::collections::HashSet;
use std::path::PathBuf;

/// Largest image, video or file put on the phone's clipboard automatically (200 MB).
pub const DESKTOP_CLIP_AUTO_MAX_BYTES: u64 = 200 * 1024 * 1024;
/// How many applied clip ids are remembered (the newest).
pub const DESKTOP_CLIP_APPLIED_KEEP: usize = 200;
const APPLIED_KEY: &str = "clips.applied";

/// What the phone app should do with the chosen clip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DesktopClipAction {
    /// Text, link or code: write `clip.text` now.
    Text,
    /// The file is here under a real name: put it on the clipboard.
    Ready(PathBuf),
    /// Downloading (started by this call or earlier); ask again when it arrives.
    Downloading,
    /// Larger than [`DESKTOP_CLIP_AUTO_MAX_BYTES`]: not downloaded automatically.
    TooBig,
}

/// The clip to put on the phone's clipboard, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DesktopClipPick {
    pub clip: HistoryClip,
    pub action: DesktopClipAction,
}

/// Everything [`pick_desktop_clip`] decides with besides the clips.
#[derive(Clone, Debug)]
pub struct DesktopClipRules<'a> {
    pub now_ms: u64,
    /// The clip file window.
    pub window_ms: u64,
    /// This device is a phone and the settings allow it (clipboard sharing, History, the
    /// "computer clipboard to this phone" setting).
    pub enabled: bool,
    /// This person's desktop devices (Mac, Windows), never teammates' devices.
    pub desktops: &'a HashSet<DeviceId>,
    /// Clips already put on the clipboard (or hinted as too big).
    pub applied: &'a HashSet<RecordId>,
}

/// The clip to put on the phone's clipboard, if any (see the module docs). `clips` in any
/// order; the newest qualifying desktop clip is chosen.
pub fn pick_desktop_clip<'c>(
    clips: &'c [HistoryClip],
    r: &DesktopClipRules<'_>,
) -> Option<&'c HistoryClip> {
    if !r.enabled {
        return None;
    }
    // The phone's own newest copy, or the newest item sent here on purpose.
    let own_newest = clips
        .iter()
        .filter(|c| c.from_device.is_none() || c.sent)
        .map(|c| c.copied_at_ms)
        .max();
    let newest_desktop = clips
        .iter()
        .filter(|c| !c.sent)
        .filter(|c| c.from_device.is_some_and(|d| r.desktops.contains(&d)))
        // Ties between desktops: the larger id, so the choice never depends on list order.
        .max_by_key(|c| (c.copied_at_ms, c.id.0))?;
    let c = newest_desktop;
    if c.copied_at_ms.saturating_add(r.window_ms) < r.now_ms {
        return None;
    }
    if r.applied.contains(&c.id) {
        return None;
    }
    if own_newest.is_some_and(|t| t >= c.copied_at_ms) {
        return None;
    }
    Some(c)
}

impl Store {
    /// This person's desktop devices (Mac, Windows) in My devices, other than this one.
    pub fn my_desktop_devices(&self) -> Result<HashSet<DeviceId>> {
        let people = self.people()?;
        let me = people.person_of(&self.device);
        let mut out = HashSet::new();
        for e in self.membership_log()? {
            match e.op {
                MemberOp::Add { device, kind, .. } => {
                    if matches!(kind, DeviceKind::Mac | DeviceKind::Windows)
                        && device != self.device
                        && people.person_of(&device) == me
                    {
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

    /// Clip ids already put on this phone's clipboard (newest last).
    pub fn desktop_clips_applied(&self) -> Result<Vec<RecordId>> {
        Ok(self
            .get_setting(APPLIED_KEY)?
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|v| v.as_str().and_then(RecordId::from_hex))
            .collect())
    }

    /// Remember that this clip was put on the clipboard (or its "too big" hint shown), so it
    /// is never applied again. Keeps the newest [`DESKTOP_CLIP_APPLIED_KEEP`] ids.
    pub fn mark_desktop_clip_applied(&self, id: &RecordId) -> Result<()> {
        let mut ids = self.desktop_clips_applied()?;
        ids.retain(|i| i != id);
        ids.push(*id);
        let skip = ids.len().saturating_sub(DESKTOP_CLIP_APPLIED_KEEP);
        let v = Value::from(
            ids[skip..]
                .iter()
                .map(|i| Value::from(i.to_hex()))
                .collect::<Vec<_>>(),
        );
        self.set_setting(APPLIED_KEY, &v)
    }

    /// Whether this device is a phone the feature runs on.
    fn is_phone(&self) -> bool {
        matches!(self.device_kind, DeviceKind::Iphone | DeviceKind::Android)
    }

    /// The clip a phone should put on its clipboard now (see the module docs), at `now_ms`.
    /// For an image or file that is not here yet this starts its download (the same path a
    /// Download tap takes) and answers [`DesktopClipAction::Downloading`].
    pub fn desktop_clip_for_clipboard_at(&self, now_ms: u64) -> Result<Option<DesktopClipPick>> {
        let s = self.settings()?;
        let enabled =
            self.is_phone() && s.clipboard_sync && s.history_enabled && s.desktop_clip_to_clipboard;
        if !enabled {
            return Ok(None);
        }
        let window_ms = self.clip_file_ttl_ms();
        let clips = self
            .history()
            .clips_since(now_ms.saturating_sub(window_ms))?;
        let desktops = self.my_desktop_devices()?;
        let applied: HashSet<RecordId> = self.desktop_clips_applied()?.into_iter().collect();
        let rules = DesktopClipRules {
            now_ms,
            window_ms,
            enabled,
            desktops: &desktops,
            applied: &applied,
        };
        let Some(clip) = pick_desktop_clip(&clips, &rules).cloned() else {
            return Ok(None);
        };
        let action = if clip.kind.is_textual() {
            DesktopClipAction::Text
        } else if let Some(p) = self.clip_file_named(&clip.id)? {
            DesktopClipAction::Ready(p)
        } else if clip.byte_size.unwrap_or(0) > DESKTOP_CLIP_AUTO_MAX_BYTES {
            DesktopClipAction::TooBig
        } else {
            if !clip.want {
                self.download_clip(&clip.id)?;
            }
            DesktopClipAction::Downloading
        };
        Ok(Some(DesktopClipPick { clip, action }))
    }

    /// [`Self::desktop_clip_for_clipboard_at`] now.
    pub fn desktop_clip_for_clipboard(&self) -> Result<Option<DesktopClipPick>> {
        self.desktop_clip_for_clipboard_at(wall_ms())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::StoredAs;
    use lp_model::FavoriteKind;

    const MIN: u64 = 60_000;
    const NOW: u64 = 1_000_000_000_000;
    const WINDOW: u64 = 30 * MIN;
    const MAC: DeviceId = DeviceId([1; 16]);
    const PC: DeviceId = DeviceId([2; 16]);
    const PHONE2: DeviceId = DeviceId([3; 16]);
    const TEAMMATE_MAC: DeviceId = DeviceId([4; 16]);

    fn clip(id: u8, from: Option<DeviceId>, at: u64) -> HistoryClip {
        HistoryClip {
            id: RecordId([id; 16]),
            kind: FavoriteKind::Text,
            text: format!("clip {id}"),
            source_app: None,
            copied_at_ms: at,
            byte_size: Some(6),
            stored_as: StoredAs::Text { bytes: 6 },
            pinned: false,
            source_missing: false,
            favorited_as: None,
            file_path: None,
            bookmark: None,
            mime: None,
            cache_path: None,
            from_device: from,
            asset_hash: None,
            want: false,
            downloaded_at_ms: None,
            sent: false,
        }
    }

    fn sent(id: u8, from: DeviceId, at: u64) -> HistoryClip {
        HistoryClip {
            sent: true,
            ..clip(id, Some(from), at)
        }
    }

    fn pick(clips: &[HistoryClip], applied: &[u8], enabled: bool) -> Option<u8> {
        let desktops: HashSet<DeviceId> = [MAC, PC].into_iter().collect();
        let applied: HashSet<RecordId> = applied.iter().map(|n| RecordId([*n; 16])).collect();
        let r = DesktopClipRules {
            now_ms: NOW,
            window_ms: WINDOW,
            enabled,
            desktops: &desktops,
            applied: &applied,
        };
        pick_desktop_clip(clips, &r).map(|c| c.id.0[0])
    }

    #[test]
    fn newest_desktop_clip_within_the_window_is_chosen() {
        // Case: one Mac clip copied 1 minute ago, nothing else.
        // Expected: it is chosen.
        assert_eq!(pick(&[clip(1, Some(MAC), NOW - MIN)], &[], true), Some(1));
        // Case: no clips at all. Expected: nothing.
        assert_eq!(pick(&[], &[], true), None);
    }

    #[test]
    fn window_edges() {
        // Case: copied exactly 30 minutes ago (on the edge). Expected: still chosen.
        assert_eq!(
            pick(&[clip(1, Some(MAC), NOW - WINDOW)], &[], true),
            Some(1)
        );
        // Case: copied 30 minutes and 1 ms ago. Expected: too old, nothing.
        assert_eq!(
            pick(&[clip(1, Some(MAC), NOW - WINDOW - 1)], &[], true),
            None
        );
        // Case: copied "in the future" (clock skew between devices). Expected: chosen.
        assert_eq!(pick(&[clip(1, Some(MAC), NOW + MIN)], &[], true), Some(1));
        // Case: the newest desktop clip is too old though an older one... cannot be newer:
        // newest is 31 min old, another 40 min old. Expected: nothing (never an older one).
        assert_eq!(
            pick(
                &[
                    clip(1, Some(MAC), NOW - 31 * MIN),
                    clip(2, Some(PC), NOW - 40 * MIN)
                ],
                &[],
                true
            ),
            None
        );
    }

    #[test]
    fn an_applied_clip_is_never_applied_again_and_an_older_one_does_not_take_its_place() {
        let clips = [
            clip(1, Some(MAC), NOW - 2 * MIN),
            clip(2, Some(MAC), NOW - MIN),
        ];
        // Case: the newest (2) was applied. Expected: nothing (not the older 1).
        assert_eq!(pick(&clips, &[2], true), None);
        // Case: only the older (1) was applied. Expected: the newest, 2.
        assert_eq!(pick(&clips, &[1], true), Some(2));
    }

    #[test]
    fn the_phones_own_newer_copy_wins() {
        // Case: copied on this phone after the Mac copy. Expected: nothing.
        let clips = [clip(1, Some(MAC), NOW - 2 * MIN), clip(9, None, NOW - MIN)];
        assert_eq!(pick(&clips, &[], true), None);
        // Case: phone copy at the same millisecond as the Mac copy. Expected: the phone's wins.
        let clips = [clip(1, Some(MAC), NOW - MIN), clip(9, None, NOW - MIN)];
        assert_eq!(pick(&clips, &[], true), None);
        // Case: phone copy 1 ms older than the Mac copy. Expected: the Mac clip.
        let clips = [clip(1, Some(MAC), NOW - MIN), clip(9, None, NOW - MIN - 1)];
        assert_eq!(pick(&clips, &[], true), Some(1));
    }

    #[test]
    fn a_newer_send_to_item_wins_and_sent_items_are_never_chosen() {
        // Case: something was sent here ("Send to …") after the Mac copy. Expected: nothing.
        let clips = [clip(1, Some(MAC), NOW - 2 * MIN), sent(5, MAC, NOW - MIN)];
        assert_eq!(pick(&clips, &[], true), None);
        // Case: only a sent item from the Mac, newest of all. Expected: nothing (Send to
        // already put it on the clipboard).
        assert_eq!(pick(&[sent(5, PC, NOW - MIN)], &[], true), None);
        // Case: a sent item older than the Mac copy. Expected: the Mac copy.
        let clips = [sent(5, MAC, NOW - 3 * MIN), clip(1, Some(MAC), NOW - MIN)];
        assert_eq!(pick(&clips, &[], true), Some(1));
    }

    #[test]
    fn phone_teammate_and_unknown_origins_never_apply() {
        // Case: newest clip from another phone. Expected: nothing.
        assert_eq!(pick(&[clip(1, Some(PHONE2), NOW - MIN)], &[], true), None);
        // Case: from a device not among my desktops (a teammate's Mac). Expected: nothing.
        assert_eq!(
            pick(&[clip(1, Some(TEAMMATE_MAC), NOW - MIN)], &[], true),
            None
        );
        // Case: copied on this phone only. Expected: nothing.
        assert_eq!(pick(&[clip(1, None, NOW - MIN)], &[], true), None);
        // Case: another phone's copy is newer than the Mac copy. Expected: the Mac copy (only
        // this phone's own copies and sent items block it).
        let clips = [
            clip(1, Some(MAC), NOW - 2 * MIN),
            clip(2, Some(PHONE2), NOW - MIN),
        ];
        assert_eq!(pick(&clips, &[], true), Some(1));
    }

    #[test]
    fn several_desktops_newest_wins() {
        // Case: Mac 3 min ago, PC 1 min ago. Expected: the PC clip.
        let clips = [
            clip(1, Some(MAC), NOW - 3 * MIN),
            clip(2, Some(PC), NOW - MIN),
        ];
        assert_eq!(pick(&clips, &[], true), Some(2));
        // Case: the same, listed the other way round. Expected: the PC clip.
        let clips = [
            clip(2, Some(PC), NOW - MIN),
            clip(1, Some(MAC), NOW - 3 * MIN),
        ];
        assert_eq!(pick(&clips, &[], true), Some(2));
        // Case: both at the same millisecond. Expected: the larger id (2), in either order.
        let a = [clip(1, Some(MAC), NOW - MIN), clip(2, Some(PC), NOW - MIN)];
        let b = [clip(2, Some(PC), NOW - MIN), clip(1, Some(MAC), NOW - MIN)];
        assert_eq!(pick(&a, &[], true), Some(2));
        assert_eq!(pick(&b, &[], true), Some(2));
    }

    #[test]
    fn disabled_means_nothing() {
        // Case: setting off / sharing off / not a phone (enabled = false). Expected: nothing.
        assert_eq!(pick(&[clip(1, Some(MAC), NOW - MIN)], &[], false), None);
    }
}
