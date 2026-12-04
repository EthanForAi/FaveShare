//! "Copied on my phone, ready to paste on my computer": when text copied on one of this
//! person's phones reaches a computer (a clip offer landing in History), the computer app asks
//! which clip (if any) to put on its system clipboard. The mirror of [`crate::desktop_clip`].
//!
//! The rule (one implementation for Mac and Windows):
//! * only on a computer (Mac, Windows), with clipboard sharing, History and the
//!   "my other devices' copies on this clipboard" setting on (`Settings::desktop_clip_to_clipboard`,
//!   one per-device setting: on a phone it brings computer copies, on a computer phone copies);
//! * only the newest clip that reached this computer from another device: it must come from one
//!   of this person's phones (iPhone, Android) — a newer copy from another of my computers, an
//!   unknown or a teammate's device means nothing is applied (never an older phone copy);
//! * text, links and code only (images and files stay in History, downloaded as before);
//! * copied within the clip file window (`clips.file_minutes`, default 30 min), so a computer
//!   that was asleep or offline applies it on reconnect only while it is recent;
//! * not applied before (the ids are remembered with the computer → phone ones, `clips.applied`);
//! * newer than the newest clip copied on this computer or sent here ("Send to …"), and newer
//!   than the last clipboard change the app noticed here that History did not record (a password
//!   manager's copy, an excluded app): a copy made on the computer after it is never overwritten.
//!
//! [`Store::take_phone_clip_for_clipboard`] picks and remembers the clip in one step, so two
//! History changes in a row never write it twice. The app writes it with its own-write marker,
//! so the clipboard monitor does not record it again (no loop back to the phone).

use crate::history::HistoryClip;
use crate::Store;
use lp_model::{wall_ms, DeviceId, DeviceKind, RecordId, Result};
use std::collections::HashSet;

/// Everything [`pick_phone_clip`] decides with besides the clips.
#[derive(Clone, Debug)]
pub struct PhoneClipRules<'a> {
    pub now_ms: u64,
    /// The clip file window.
    pub window_ms: u64,
    /// This device is a computer and the settings allow it.
    pub enabled: bool,
    /// This person's phones (iPhone, Android), never teammates' devices.
    pub phones: &'a HashSet<DeviceId>,
    /// Clips already put on the clipboard.
    pub applied: &'a HashSet<RecordId>,
    /// When the app last noticed the clipboard change on this computer (other than its own
    /// writes), Unix ms; `None` when it has not noticed any since it started.
    pub local_change_ms: Option<u64>,
}

/// The clip to put on the computer's clipboard, if any (see the module docs). `clips` in any
/// order.
pub fn pick_phone_clip<'c>(
    clips: &'c [HistoryClip],
    r: &PhoneClipRules<'_>,
) -> Option<&'c HistoryClip> {
    if !r.enabled {
        return None;
    }
    // The computer's own newest copy, or the newest item sent here on purpose.
    let own_newest = clips
        .iter()
        .filter(|c| c.from_device.is_none() || c.sent)
        .map(|c| c.copied_at_ms)
        .max();
    // The newest copy that arrived from another device. Ties: the larger id, so the choice
    // never depends on list order.
    let c = clips
        .iter()
        .filter(|c| !c.sent && c.from_device.is_some())
        .max_by_key(|c| (c.copied_at_ms, c.id.0))?;
    if !c.from_device.is_some_and(|d| r.phones.contains(&d)) {
        return None;
    }
    if !c.kind.is_textual() {
        return None;
    }
    if c.copied_at_ms.saturating_add(r.window_ms) < r.now_ms {
        return None;
    }
    if r.applied.contains(&c.id) {
        return None;
    }
    if own_newest.is_some_and(|t| t >= c.copied_at_ms) {
        return None;
    }
    if r.local_change_ms.is_some_and(|t| t >= c.copied_at_ms) {
        return None;
    }
    Some(c)
}

impl Store {
    /// This person's phones (iPhone, Android) in My devices, other than this one.
    pub fn my_phone_devices(&self) -> Result<HashSet<DeviceId>> {
        self.my_other_devices_where(|kind| matches!(kind, DeviceKind::Iphone | DeviceKind::Android))
    }

    /// Whether this device is a computer the feature runs on.
    fn is_computer(&self) -> bool {
        matches!(self.device_kind, DeviceKind::Mac | DeviceKind::Windows)
    }

    /// The text copied on one of my phones to put on this computer's clipboard now (see the
    /// module docs), at `now_ms`; it is remembered as applied before it is returned, so the
    /// app writes it once. `local_change_ms`: when the app last noticed a clipboard change here
    /// that was not its own write.
    pub fn take_phone_clip_for_clipboard_at(
        &self,
        now_ms: u64,
        local_change_ms: Option<u64>,
    ) -> Result<Option<HistoryClip>> {
        let s = self.settings()?;
        let enabled = self.is_computer()
            && s.clipboard_sync
            && s.history_enabled
            && s.desktop_clip_to_clipboard;
        if !enabled {
            return Ok(None);
        }
        let window_ms = self.clip_file_ttl_ms();
        let clips = self
            .history()
            .clips_since(now_ms.saturating_sub(window_ms))?;
        let phones = self.my_phone_devices()?;
        let applied: HashSet<RecordId> = self.desktop_clips_applied()?.into_iter().collect();
        let rules = PhoneClipRules {
            now_ms,
            window_ms,
            enabled,
            phones: &phones,
            applied: &applied,
            local_change_ms,
        };
        let Some(clip) = pick_phone_clip(&clips, &rules).cloned() else {
            return Ok(None);
        };
        self.mark_desktop_clip_applied(&clip.id)?;
        Ok(Some(clip))
    }

    /// [`Self::take_phone_clip_for_clipboard_at`] now.
    pub fn take_phone_clip_for_clipboard(
        &self,
        local_change_ms: Option<u64>,
    ) -> Result<Option<HistoryClip>> {
        self.take_phone_clip_for_clipboard_at(wall_ms(), local_change_ms)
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
    const IPHONE: DeviceId = DeviceId([1; 16]);
    const ANDROID: DeviceId = DeviceId([2; 16]);
    const OTHER_MAC: DeviceId = DeviceId([3; 16]);
    const TEAMMATE_PHONE: DeviceId = DeviceId([4; 16]);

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

    fn of_kind(kind: FavoriteKind, c: HistoryClip) -> HistoryClip {
        HistoryClip { kind, ..c }
    }

    fn sent(id: u8, from: DeviceId, at: u64) -> HistoryClip {
        HistoryClip {
            sent: true,
            ..clip(id, Some(from), at)
        }
    }

    fn pick_with(
        clips: &[HistoryClip],
        applied: &[u8],
        enabled: bool,
        local_change_ms: Option<u64>,
    ) -> Option<u8> {
        let phones: HashSet<DeviceId> = [IPHONE, ANDROID].into_iter().collect();
        let applied: HashSet<RecordId> = applied.iter().map(|n| RecordId([*n; 16])).collect();
        let r = PhoneClipRules {
            now_ms: NOW,
            window_ms: WINDOW,
            enabled,
            phones: &phones,
            applied: &applied,
            local_change_ms,
        };
        pick_phone_clip(clips, &r).map(|c| c.id.0[0])
    }

    fn pick(clips: &[HistoryClip]) -> Option<u8> {
        pick_with(clips, &[], true, None)
    }

    #[test]
    fn newest_phone_text_within_the_window_is_chosen() {
        // Case: one iPhone text copied 1 minute ago, nothing else.
        // Expected: it is chosen.
        assert_eq!(pick(&[clip(1, Some(IPHONE), NOW - MIN)]), Some(1));
        // Case: the same from an Android phone. Expected: chosen.
        assert_eq!(pick(&[clip(1, Some(ANDROID), NOW - MIN)]), Some(1));
        // Case: no clips at all. Expected: nothing.
        assert_eq!(pick(&[]), None);
    }

    #[test]
    fn text_link_and_code_apply_images_and_files_never() {
        for (kind, want) in [
            (FavoriteKind::Text, Some(1)),
            (FavoriteKind::Link, Some(1)),
            (FavoriteKind::Code, Some(1)),
            (FavoriteKind::Image, None),
            (FavoriteKind::Video, None),
            (FavoriteKind::File, None),
        ] {
            // Case: the newest phone clip is of `kind`.
            // Expected: text, link and code chosen; image, video and file not.
            let c = of_kind(kind, clip(1, Some(IPHONE), NOW - MIN));
            assert_eq!(pick(&[c]), want, "{kind:?}");
        }
        // Case: phone text 2 min ago, then a phone image 1 min ago.
        // Expected: nothing (the newest is the image; never the older text).
        let clips = [
            clip(1, Some(IPHONE), NOW - 2 * MIN),
            of_kind(FavoriteKind::Image, clip(2, Some(IPHONE), NOW - MIN)),
        ];
        assert_eq!(pick(&clips), None);
    }

    #[test]
    fn window_edges_cover_a_computer_that_was_asleep() {
        // Case: copied exactly 30 minutes ago (asleep, then reconnected). Expected: chosen.
        assert_eq!(pick(&[clip(1, Some(IPHONE), NOW - WINDOW)]), Some(1));
        // Case: copied 30 minutes and 1 ms ago. Expected: too old, nothing.
        assert_eq!(pick(&[clip(1, Some(IPHONE), NOW - WINDOW - 1)]), None);
        // Case: copied "in the future" (clock skew between devices). Expected: chosen.
        assert_eq!(pick(&[clip(1, Some(IPHONE), NOW + MIN)]), Some(1));
    }

    #[test]
    fn an_applied_clip_is_never_applied_again_and_an_older_one_does_not_take_its_place() {
        let clips = [
            clip(1, Some(IPHONE), NOW - 2 * MIN),
            clip(2, Some(IPHONE), NOW - MIN),
        ];
        // Case: the newest (2) was applied. Expected: nothing (not the older 1).
        assert_eq!(pick_with(&clips, &[2], true, None), None);
        // Case: only the older (1) was applied. Expected: the newest, 2.
        assert_eq!(pick_with(&clips, &[1], true, None), Some(2));
    }

    #[test]
    fn a_copy_made_on_this_computer_after_the_phone_copy_wins() {
        // Case: copied on this computer after the phone copy. Expected: nothing.
        let clips = [clip(1, Some(IPHONE), NOW - 2 * MIN), clip(9, None, NOW - MIN)];
        assert_eq!(pick(&clips), None);
        // Case: same millisecond. Expected: the computer's copy wins, nothing.
        let clips = [clip(1, Some(IPHONE), NOW - MIN), clip(9, None, NOW - MIN)];
        assert_eq!(pick(&clips), None);
        // Case: computer copy 1 ms older than the phone copy. Expected: the phone copy.
        let clips = [clip(1, Some(IPHONE), NOW - MIN), clip(9, None, NOW - MIN - 1)];
        assert_eq!(pick(&clips), Some(1));
    }

    #[test]
    fn a_clipboard_change_history_did_not_record_also_wins() {
        let clips = [clip(1, Some(IPHONE), NOW - 2 * MIN)];
        // Case: a password manager's copy (not recorded) 1 min ago, after the phone copy.
        // Expected: nothing.
        assert_eq!(pick_with(&clips, &[], true, Some(NOW - MIN)), None);
        // Case: that change at the same millisecond as the phone copy. Expected: nothing.
        assert_eq!(pick_with(&clips, &[], true, Some(NOW - 2 * MIN)), None);
        // Case: that change 1 ms before the phone copy. Expected: the phone copy.
        assert_eq!(
            pick_with(&clips, &[], true, Some(NOW - 2 * MIN - 1)),
            Some(1)
        );
        // Case: no change noticed since the app started (None). Expected: the phone copy.
        assert_eq!(pick_with(&clips, &[], true, None), Some(1));
    }

    #[test]
    fn send_to_items_block_and_are_never_chosen() {
        // Case: an item sent here ("Send to …") after the phone copy. Expected: nothing.
        let clips = [clip(1, Some(IPHONE), NOW - 2 * MIN), sent(5, IPHONE, NOW - MIN)];
        assert_eq!(pick(&clips), None);
        // Case: only a sent text from the phone. Expected: nothing (Send to handled it).
        assert_eq!(pick(&[sent(5, IPHONE, NOW - MIN)]), None);
        // Case: a sent item older than the phone copy. Expected: the phone copy.
        let clips = [sent(5, IPHONE, NOW - 3 * MIN), clip(1, Some(IPHONE), NOW - MIN)];
        assert_eq!(pick(&clips), Some(1));
    }

    #[test]
    fn teammates_other_computers_and_unknown_devices_never_apply() {
        // Case: newest from a teammate's phone. Expected: nothing.
        assert_eq!(pick(&[clip(1, Some(TEAMMATE_PHONE), NOW - MIN)]), None);
        // Case: newest from my other Mac. Expected: nothing (computers don't mirror computers).
        assert_eq!(pick(&[clip(1, Some(OTHER_MAC), NOW - MIN)]), None);
        // Case: copied on this computer only. Expected: nothing.
        assert_eq!(pick(&[clip(1, None, NOW - MIN)]), None);
        // Case: phone copy 2 min ago, my other Mac's copy 1 min ago.
        // Expected: nothing (my newest copy is the Mac's; never the older phone copy).
        let clips = [
            clip(1, Some(IPHONE), NOW - 2 * MIN),
            clip(2, Some(OTHER_MAC), NOW - MIN),
        ];
        assert_eq!(pick(&clips), None);
        // Case: phone copy 1 min ago, a teammate-phone clip 2 min ago. Expected: the phone copy.
        let clips = [
            clip(1, Some(IPHONE), NOW - MIN),
            clip(2, Some(TEAMMATE_PHONE), NOW - 2 * MIN),
        ];
        assert_eq!(pick(&clips), Some(1));
    }

    #[test]
    fn several_phones_newest_wins() {
        // Case: iPhone 3 min ago, Android 1 min ago, either order. Expected: the Android clip.
        let a = [
            clip(1, Some(IPHONE), NOW - 3 * MIN),
            clip(2, Some(ANDROID), NOW - MIN),
        ];
        let b = [a[1].clone(), a[0].clone()];
        assert_eq!(pick(&a), Some(2));
        assert_eq!(pick(&b), Some(2));
        // Case: same millisecond. Expected: the larger id (2), in either order.
        let a = [clip(1, Some(IPHONE), NOW - MIN), clip(2, Some(ANDROID), NOW - MIN)];
        let b = [a[1].clone(), a[0].clone()];
        assert_eq!(pick(&a), Some(2));
        assert_eq!(pick(&b), Some(2));
    }

    #[test]
    fn disabled_means_nothing() {
        // Case: setting off / sharing off / History off / not a computer (enabled = false).
        // Expected: nothing.
        assert_eq!(
            pick_with(&[clip(1, Some(IPHONE), NOW - MIN)], &[], false, None),
            None
        );
    }
}
