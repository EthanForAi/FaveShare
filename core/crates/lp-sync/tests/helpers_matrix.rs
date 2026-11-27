//! Case matrix for the small modules of `lp-sync`: `duplicates`, `delivery`, `claims`,
//! `cancel` and `edit`.

use lp_model::{
    AssetHash, AssetRef, CollectionRecord, ConflictCopy, ConflictField, ConflictSide,
    ConflictValue, DeviceId, Dot, FavoriteKind, FavoriteRecord, Field, Hlc, PeerCursor, RecordId,
    VersionVector, Visibility, STALE_MEMBER_MS,
};
use lp_sync::delivery::is_stale;
use lp_sync::duplicates::normalize_text;
use lp_sync::merge::{hide_favorite, purge_favorite, CONFLICTS_KEY};
use lp_sync::{
    conflicts_of, delivery_state, edit, find_duplicates, is_delivered, merge_favorite,
    safe_tombstone_seq, CancelToken, DeliveryState, DownloadClaims, DuplicateGroup,
    DuplicateReason,
};
use std::time::Duration;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}
fn h(ms: u64) -> Hlc {
    Hlc::new(ms, 0)
}
fn dot(d: u8, counter: u64) -> Dot {
    Dot {
        device: dev(d),
        counter,
    }
}
fn vv(entries: &[(u8, u64)]) -> VersionVector {
    VersionVector(entries.iter().map(|(d, c)| (dev(*d), *c)).collect())
}
fn asset_ref(hash: u8) -> AssetRef {
    AssetRef {
        hash: AssetHash([hash; 32]),
        size: 10,
        mime: "application/pdf".into(),
        filename: "f.pdf".into(),
        thumb: None,
        info: None,
        thumb_size: None,
    }
}

// =====================================================================================
// duplicates
// =====================================================================================

// Case: 17 rows of (kind, input) for normalize_text: case, whitespace, Unicode spaces, accents, CJK,
// emoji, trailing slashes on text/code/link, file kind.
// Expected: each row equals its listed output, e.g. lower-cased and whitespace-collapsed text, links
// lose every trailing "/" ("///" gives ""), text/code keep the slash.
#[test]
fn normalize_text_matrix() {
    use FavoriteKind::*;
    // (label, kind, input, expected)
    let rows: [(&str, FavoriteKind, &str, &str); 17] = [
        // Case: plain text. Expected: lower-cased.
        ("lower-case", Text, "Hello World", "hello world"),
        // Case: leading/trailing blanks, tabs and newlines. Expected: trimmed and collapsed.
        ("trim and collapse", Text, "  Meeting \t notes\n\n", "meeting notes"),
        // Case: empty and whitespace-only input. Expected: "".
        ("empty", Text, "", ""),
        ("whitespace only", Text, " \t\r\n ", ""),
        // Case: no-break and ideographic spaces count as whitespace.
        ("unicode spaces", Text, "a\u{00a0}b\u{3000}c", "a b c"),
        // Case: accented and CJK text. Expected: Unicode lower-casing; CJK unchanged.
        ("accents", Text, "ÀÉÎ Straße", "àéî straße"),
        ("cjk", Text, "会议  记录", "会议 记录"),
        ("emoji", Text, "Party 🎉 TIME", "party 🎉 time"),
        // Case: text ending in "/" that is not a link. Expected: the slash stays.
        ("text keeps slash", Text, "either/or/", "either/or/"),
        ("code keeps slash", Code, "cd /usr/", "cd /usr/"),
        // Case: links lose every trailing "/" and are lower-cased.
        ("link one slash", Link, "https://A.example/x/", "https://a.example/x"),
        ("link many slashes", Link, "https://a.example///", "https://a.example"),
        ("link without slash", Link, "https://a.example/x", "https://a.example/x"),
        ("link with spaces", Link, "  https://a.example/ ", "https://a.example"),
        // Case: a link that is only slashes. Expected: "".
        ("link only slashes", Link, "///", ""),
        // Case: a slash in the middle of a link stays.
        ("link inner slash", Link, "https://a.example/x/y", "https://a.example/x/y"),
        // Case: kinds that normally carry files normalize like text.
        ("file kind", File, " A  B ", "a b"),
    ];
    for (label, kind, input, expected) in rows {
        assert_eq!(normalize_text(kind, input), expected, "{label}");
    }
}

fn fav(n: u8, kind: FavoriteKind, body: Option<&str>, asset: Option<u8>) -> FavoriteRecord {
    FavoriteRecord::new(
        rid(n),
        kind,
        dev(1),
        h(n as u64),
        format!("t{n}"),
        body.map(str::to_string),
        asset.map(asset_ref),
        None,
    )
}

fn same_text(ids: &[u8]) -> DuplicateGroup {
    DuplicateGroup {
        reason: DuplicateReason::SameText,
        ids: ids.iter().map(|n| rid(*n)).collect(),
    }
}
fn same_file(hash: u8, ids: &[u8]) -> DuplicateGroup {
    DuplicateGroup {
        reason: DuplicateReason::SameFile(AssetHash([hash; 32])),
        ids: ids.iter().map(|n| rid(*n)).collect(),
    }
}

// Case: find_duplicates on no favorites, one favorite, and two distinct texts plus two distinct files.
// Expected: an empty group list in all three.
#[test]
fn duplicates_none_for_empty_single_and_distinct() {
    use FavoriteKind::*;
    // Case: no favorites. Expected: no groups.
    assert_eq!(find_duplicates(&[]), vec![]);
    // Case: one favorite. Expected: no groups.
    assert_eq!(find_duplicates(&[fav(1, Text, Some("a"), None)]), vec![]);
    // Case: different texts, different files. Expected: no groups.
    assert_eq!(
        find_duplicates(&[
            fav(1, Text, Some("a"), None),
            fav(2, Text, Some("b"), None),
            fav(3, File, None, Some(7)),
            fav(4, File, None, Some(8)),
        ]),
        vec![]
    );
}

#[test]
fn duplicates_same_text_needs_the_same_kind() {
    use FavoriteKind::*;
    // Case: "hello" as Text (1), as Text with other spacing/case (2), as Code (3), as Link (4).
    // Expected: one SameText group [1, 2]; the Code and Link ones are not grouped.
    let favs = vec![
        fav(1, Text, Some("hello"), None),
        fav(2, Text, Some("  HELLO "), None),
        fav(3, Code, Some("hello"), None),
        fav(4, Link, Some("hello"), None),
    ];
    assert_eq!(find_duplicates(&favs), vec![same_text(&[1, 2])]);
}

#[test]
fn duplicates_same_file_groups_across_kinds_and_ignores_text() {
    use FavoriteKind::*;
    // Case: favorites 1 (File) and 2 (Image) reference file hash 7; 3 references hash 8;
    //       1 and 3 also carry the same body text; 4 and 5 are texts equal to that body.
    // Expected: SameFile(7) [1, 2]; SameText [4, 5]. A favorite with a file is compared by
    //           file only, so 1 and 3 are not a text group and not grouped with 4 and 5.
    let favs = vec![
        fav(1, File, Some("caption"), Some(7)),
        fav(2, Image, None, Some(7)),
        fav(3, File, Some("caption"), Some(8)),
        fav(4, File, Some("caption"), None),
        fav(5, File, Some("Caption"), None),
    ];
    assert_eq!(
        find_duplicates(&favs),
        vec![same_file(7, &[1, 2]), same_text(&[4, 5])]
    );
}

#[test]
fn duplicates_ignore_trashed_purged_and_withdrawn_favorites() {
    use FavoriteKind::*;
    // Case: five favorites with the same text: 1 live, 2 in Recently Deleted, 3 purged,
    //       4 a withdrawn copy, 5 live.
    // Expected: one group with only the live ones: [1, 5].
    let mut trashed = fav(2, Text, Some("same"), None);
    edit::delete(&mut trashed, dev(1), h(50));
    let mut purged = fav(3, Text, Some("same"), None);
    purged.purged = true;
    let mut hidden = fav(4, Text, Some("same"), None);
    hidden.hidden = true;
    let favs = vec![
        fav(1, Text, Some("same"), None),
        trashed,
        purged,
        hidden,
        fav(5, Text, Some("same"), None),
    ];
    assert_eq!(find_duplicates(&favs), vec![same_text(&[1, 5])]);

    // Case: only one of the equal favorites is live. Expected: no group.
    assert_eq!(find_duplicates(&favs[..4]), vec![]);
}

#[test]
fn duplicates_ignore_empty_bodies() {
    use FavoriteKind::*;
    // Case: two favorites without body, two with whitespace-only bodies, two links that are
    //       only "/".
    // Expected: no groups (nothing to compare).
    let favs = vec![
        fav(1, Text, None, None),
        fav(2, Text, None, None),
        fav(3, Text, Some("  "), None),
        fav(4, Text, Some("\n"), None),
        fav(5, Link, Some("/"), None),
        fav(6, Link, Some("//"), None),
    ];
    assert_eq!(find_duplicates(&favs), vec![]);
}

#[test]
fn duplicates_are_ordered_oldest_first_whatever_the_input_order() {
    use FavoriteKind::*;
    // Case: three equal links created at t=3, t=1, t=2 (ids 3, 1, 2) and two equal files
    //       (ids 9 and 8, created at t=9 and t=8), given in two different input orders.
    // Expected: groups sorted by their oldest member: SameText [1, 2, 3] first, then
    //           SameFile(5) [8, 9]; inside a group oldest first; same result for both orders.
    let favs = vec![
        fav(3, Link, Some("https://x.example/"), None),
        fav(9, File, None, Some(5)),
        fav(1, Link, Some("https://x.example"), None),
        fav(8, Image, None, Some(5)),
        fav(2, Link, Some("HTTPS://X.EXAMPLE//"), None),
    ];
    let expected = vec![same_text(&[1, 2, 3]), same_file(5, &[8, 9])];
    assert_eq!(find_duplicates(&favs), expected);
    let mut reversed = favs.clone();
    reversed.reverse();
    assert_eq!(find_duplicates(&reversed), expected);
}

#[test]
fn duplicates_with_equal_creation_time_are_ordered_by_id() {
    use FavoriteKind::*;
    // Case: two equal texts with the same `created` (t=5), ids 7 and 4.
    // Expected: [4, 7].
    let mut a = fav(7, Text, Some("x"), None);
    let mut b = fav(4, Text, Some("x"), None);
    a.created = h(5);
    b.created = h(5);
    assert_eq!(find_duplicates(&[a, b]), vec![same_text(&[4, 7])]);
}

#[test]
fn duplicates_thumbnail_hash_is_not_compared() {
    use FavoriteKind::*;
    // Case: two image favorites with different files but the same thumbnail hash.
    // Expected: no group (only the file itself counts).
    let mut a = fav(1, Image, None, Some(7));
    let mut b = fav(2, Image, None, Some(8));
    for f in [&mut a, &mut b] {
        if let Some(r) = f.asset.value.as_mut() {
            r.thumb = Some(AssetHash([9; 32]));
        }
    }
    assert_eq!(find_duplicates(&[a, b]), vec![]);
}

// =====================================================================================
// delivery
// =====================================================================================

// Case: is_delivered(seq, acked) for 7 rows incl. equal, behind, ahead, zero and u64::MAX values.
// Expected: true exactly when seq <= acked ((5,5),(5,9),(0,0),(MAX,MAX)); false for (6,5),(1,0),(MAX,MAX-1).
#[test]
fn is_delivered_matrix() {
    // (last change seq of the record, peer's acked seq, expected)
    let rows = [
        // Case: the peer acked exactly this change. Expected: delivered.
        (5, 5, true),
        // Case: the peer acked a later change. Expected: delivered.
        (5, 9, true),
        // Case: the change is one past the ack. Expected: not delivered.
        (6, 5, false),
        // Case: nothing acked yet. Expected: not delivered.
        (1, 0, false),
        // Case: extremes.
        (0, 0, true),
        (u64::MAX, u64::MAX, true),
        (u64::MAX, u64::MAX - 1, false),
    ];
    for (seq, acked, expected) in rows {
        assert_eq!(is_delivered(seq, acked), expected, "seq {seq}, acked {acked}");
    }
}

// Case: delivery_state(seq, acked, session running) for 6 rows.
// Expected: Synced when seq <= acked (either session state); Sending when unacked with a session;
// Waiting when unacked without one.
#[test]
fn delivery_state_matrix() {
    // (last change seq, acked seq, session running, expected)
    let rows = [
        // Case: acknowledged, with or without a session. Expected: Synced.
        (3, 5, false, DeliveryState::Synced),
        (3, 5, true, DeliveryState::Synced),
        (5, 5, true, DeliveryState::Synced),
        // Case: not acknowledged, session running. Expected: Sending.
        (6, 5, true, DeliveryState::Sending),
        // Case: not acknowledged, peer unreachable. Expected: Waiting.
        (6, 5, false, DeliveryState::Waiting),
        (1, 0, false, DeliveryState::Waiting),
    ];
    for (seq, acked, active, expected) in rows {
        assert_eq!(
            delivery_state(seq, acked, active),
            expected,
            "seq {seq}, acked {acked}, active {active}"
        );
    }
}

fn cursor(acked: u64, last_seen_ms: u64) -> PeerCursor {
    PeerCursor {
        sent_acked_seq: acked,
        last_seen: Hlc::new(last_seen_ms, 0),
        needs_full_reconcile: false,
    }
}

#[test]
fn is_stale_boundaries() {
    let seen = 1_000_000u64;
    // (label, last seen ms, now, expected)
    let rows = [
        // Case: seen just now. Expected: fresh.
        ("same instant", seen, Hlc::new(seen, 0), false),
        // Case: exactly 90 days ago. Expected: still fresh (the limit is "longer than").
        ("exactly 90 days", seen, Hlc::new(seen + STALE_MEMBER_MS, 0), false),
        // Case: 90 days and 1 ms ago. Expected: stale.
        ("90 days + 1 ms", seen, Hlc::new(seen + STALE_MEMBER_MS + 1, 0), true),
        // Case: exactly 90 days in milliseconds but a higher HLC counter. Expected: fresh
        //       (only the millisecond part counts).
        ("counter ignored", seen, Hlc::new(seen + STALE_MEMBER_MS, 9), false),
        // Case: the local clock is behind the last-seen time. Expected: fresh.
        ("clock went back", seen, Hlc::new(seen - 500, 0), false),
        // Case: never seen (last_seen = 0), even at a huge `now`. Expected: not stale.
        ("never seen", 0, Hlc::new(STALE_MEMBER_MS * 10, 0), false),
    ];
    for (label, last_seen, now, expected) in rows {
        assert_eq!(is_stale(&cursor(1, last_seen), now), expected, "{label}");
    }
    // Case: last_seen has millisecond 0 but a non-zero counter: it was seen (at the epoch).
    // Expected: stale once 90 days have passed.
    let odd = PeerCursor {
        sent_acked_seq: 1,
        last_seen: Hlc::new(0, 1),
        needs_full_reconcile: false,
    };
    assert!(is_stale(&odd, Hlc::new(STALE_MEMBER_MS + 1, 0)));
}

// Case: safe_tombstone_seq over 11 cursor sets (none, fresh, stale, exactly-90-days, never seen,
// ack beyond local seq, needs_full_reconcile) with local seq 50 or 0.
// Expected: the minimum ack of non-stale members, local seq when none count, 0 when a member was
// never seen, clamped to local seq (99 -> 50); exact values per row (e.g. 25, 40, 7, 0, 12).
#[test]
fn safe_tombstone_seq_matrix() {
    let now_ms = STALE_MEMBER_MS * 3;
    let now = Hlc::new(now_ms, 0);
    let fresh = |acked| cursor(acked, now_ms - 1_000);
    let stale = |acked| cursor(acked, now_ms - STALE_MEMBER_MS - 1);
    let edge = |acked| cursor(acked, now_ms - STALE_MEMBER_MS);
    // (label, member cursors, local seq, expected)
    let rows: Vec<(&str, Vec<PeerCursor>, u64, u64)> = vec![
        // Case: no other member. Expected: everything local is safe.
        ("no members", vec![], 50, 50),
        ("no members, empty log", vec![], 0, 0),
        // Case: one fresh member that acked 40 of 50. Expected: 40.
        ("one fresh", vec![fresh(40)], 50, 40),
        // Case: several fresh members. Expected: the minimum ack.
        ("minimum of fresh", vec![fresh(40), fresh(25), fresh(31)], 50, 25),
        // Case: a stale member that acked little. Expected: ignored.
        ("stale ignored", vec![fresh(40), stale(2)], 50, 40),
        // Case: only stale members. Expected: everything local is safe.
        ("only stale", vec![stale(2), stale(3)], 50, 50),
        // Case: a member exactly 90 days away is still counted.
        ("exactly 90 days is fresh", vec![fresh(40), edge(7)], 50, 7),
        // Case: a member never synced with (default cursor). Expected: nothing is safe.
        ("never seen blocks", vec![fresh(40), PeerCursor::default()], 50, 0),
        // Case: a cursor ahead of the local log (e.g. the log was reset). Expected: clamped.
        ("ack beyond local seq", vec![fresh(99)], 50, 50),
        // Case: a fresh member that acked everything. Expected: the local seq.
        ("all acked", vec![fresh(50), fresh(50)], 50, 50),
        // Case: a fresh member that still needs a full reconciliation is counted by its ack.
        (
            "needs_full_reconcile but fresh",
            vec![PeerCursor {
                needs_full_reconcile: true,
                ..fresh(12)
            }],
            50,
            12,
        ),
    ];
    for (label, cursors, local_seq, expected) in rows {
        assert_eq!(
            safe_tombstone_seq(&cursors, now, local_seq),
            expected,
            "{label}"
        );
    }
}

// =====================================================================================
// claims
// =====================================================================================

#[test]
fn claims_are_exclusive_per_hash_and_shared_between_clones() {
    // Case: one registry cloned for two sessions; session 1 claims hash 1.
    // Expected: session 2 cannot claim hash 1 but can claim hash 2; both see hash 1 claimed;
    //           an unclaimed hash 3 reads as not claimed; generation is 0 (nothing released).
    let s1 = DownloadClaims::new();
    let s2 = s1.clone();
    let (h1, h2, h3) = (AssetHash([1; 32]), AssetHash([2; 32]), AssetHash([3; 32]));
    let c1 = s1.try_claim(h1);
    assert!(c1.is_some());
    assert!(s2.try_claim(h1).is_none());
    assert!(s1.try_claim(h1).is_none(), "not re-entrant either");
    let c2 = s2.try_claim(h2);
    assert!(c2.is_some());
    assert!(s1.is_claimed(&h1) && s2.is_claimed(&h1));
    assert!(s1.is_claimed(&h2));
    assert!(!s1.is_claimed(&h3));
    assert_eq!(s1.generation(), 0);

    // Case: session 1 releases hash 1.
    // Expected: generation 1 on both handles; hash 1 is free and can be claimed by session 2;
    //           hash 2 is still held.
    drop(c1);
    assert_eq!(s1.generation(), 1);
    assert_eq!(s2.generation(), 1);
    assert!(!s1.is_claimed(&h1));
    assert!(s1.is_claimed(&h2));
    let again = s2.try_claim(h1);
    assert!(again.is_some());

    // Case: both remaining claims are released.
    // Expected: generation 3; nothing claimed.
    drop(again);
    drop(c2);
    assert_eq!(s1.generation(), 3);
    assert!(!s1.is_claimed(&h1) && !s1.is_claimed(&h2));
}

#[test]
fn failed_claim_does_not_release_anything() {
    // Case: a second, refused claim attempt on a held hash.
    // Expected: the hash stays claimed and the generation stays 0.
    let c = DownloadClaims::default();
    let hsh = AssetHash([1; 32]);
    let held = c.try_claim(hsh);
    assert!(c.try_claim(hsh).is_none());
    assert!(c.is_claimed(&hsh));
    assert_eq!(c.generation(), 0);
    drop(held);
}

#[test]
fn separate_registries_do_not_share_claims() {
    // Case: two devices (two registries) claim the same hash.
    // Expected: both succeed.
    let (a, b) = (DownloadClaims::new(), DownloadClaims::new());
    let hsh = AssetHash([1; 32]);
    let ca = a.try_claim(hsh);
    let cb = b.try_claim(hsh);
    assert!(ca.is_some() && cb.is_some());
}

#[tokio::test(start_paused = true)]
async fn released_wakes_waiters_when_a_claim_is_dropped() {
    // Case: a task waits on `released()`; then a claim held elsewhere is dropped.
    // Expected: the waiter completes.
    let claims = DownloadClaims::new();
    let claim = claims.try_claim(AssetHash([1; 32]));
    let waiter = {
        let c = claims.clone();
        tokio::spawn(async move { c.released().await })
    };
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished(), "nothing released yet");
    drop(claim);
    tokio::time::timeout(Duration::from_secs(1), waiter)
        .await
        .expect("waiter woke up")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn released_does_not_fire_for_a_new_claim_or_a_past_release() {
    // Case: a claim was released before anyone waited; afterwards a new claim is taken.
    // Expected: `released()` stays pending for an hour of virtual time (it reports releases
    //           that happen while waiting; sessions also compare `generation()`).
    let claims = DownloadClaims::new();
    drop(claims.try_claim(AssetHash([1; 32])));
    assert_eq!(claims.generation(), 1);
    let _held = claims.try_claim(AssetHash([2; 32]));
    let r = tokio::time::timeout(Duration::from_secs(3600), claims.released()).await;
    assert!(r.is_err(), "no release happened while waiting");
}

// =====================================================================================
// cancel
// =====================================================================================

// Case: new/default tokens, cancel through a clone, cancel twice, clone after cancel, an unrelated token.
// Expected: false for new tokens; true on every clone after cancel (no panic on repeat, later clones
// too); the unrelated token stays false.
#[test]
fn cancel_token_flag() {
    // Case: a new token (via new and via default). Expected: not cancelled.
    let t = CancelToken::new();
    assert!(!t.is_cancelled());
    assert!(!CancelToken::default().is_cancelled());
    // Case: cancel through a clone. Expected: every clone reports cancelled.
    let c = t.clone();
    c.cancel();
    assert!(t.is_cancelled() && c.is_cancelled());
    // Case: cancel again. Expected: still cancelled, no panic.
    t.cancel();
    assert!(t.is_cancelled());
    // Case: a clone made after cancellation. Expected: already cancelled.
    assert!(t.clone().is_cancelled());
    // Case: an unrelated token. Expected: unaffected.
    assert!(!CancelToken::new().is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn cancelled_stays_pending_until_cancel() {
    // Case: wait for cancellation on a token nobody cancels.
    // Expected: still pending after an hour of virtual time.
    let t = CancelToken::new();
    let r = tokio::time::timeout(Duration::from_secs(3600), t.cancelled()).await;
    assert!(r.is_err());
    assert!(!t.is_cancelled());
}

#[tokio::test(start_paused = true)]
async fn cancel_wakes_every_waiter_and_later_waits_return_at_once() {
    // Case: three tasks wait on clones of one token; the token is cancelled once.
    // Expected: all three complete; a wait started after the cancel completes immediately.
    let t = CancelToken::new();
    let waiters: Vec<_> = (0..3)
        .map(|_| {
            let c = t.clone();
            tokio::spawn(async move { c.cancelled().await })
        })
        .collect();
    tokio::task::yield_now().await;
    assert!(waiters.iter().all(|w| !w.is_finished()));
    t.cancel();
    for w in waiters {
        tokio::time::timeout(Duration::from_secs(1), w)
            .await
            .expect("waiter woke up")
            .unwrap();
    }
    tokio::time::timeout(Duration::from_millis(1), t.cancelled())
        .await
        .expect("already cancelled: returns immediately");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_from_another_thread_wakes_the_waiter() {
    // Case: the token is cancelled from a plain OS thread while a task waits.
    // Expected: the waiting task completes.
    let t = CancelToken::new();
    let c = t.clone();
    let waiter = tokio::spawn(async move { c.cancelled().await });
    let t2 = t.clone();
    std::thread::spawn(move || t2.cancel()).join().unwrap();
    tokio::time::timeout(Duration::from_secs(10), waiter)
        .await
        .expect("waiter woke up")
        .unwrap();
}

// =====================================================================================
// edit
// =====================================================================================

fn base() -> FavoriteRecord {
    FavoriteRecord::new(
        rid(9),
        FavoriteKind::Text,
        dev(1),
        h(10),
        "title".into(),
        Some("body".into()),
        None,
        None,
    )
}

/// The dots of the seven registers, in a fixed order.
fn dots(r: &FavoriteRecord) -> [Dot; 7] {
    [
        r.title.dot,
        r.body.dot,
        r.asset.dot,
        r.collection.dot,
        r.pinned.dot,
        r.notes.dot,
        r.deleted.dot,
    ]
}

#[test]
fn every_favorite_edit_stamps_exactly_its_own_field() {
    type EditFn = fn(&mut FavoriteRecord);
    // (label, edit by device 2 at t=20, index of the register it writes in `dots`)
    let rows: [(&str, EditFn, usize); 8] = [
        ("set_title", |r| edit::set_title(r, dev(2), h(20), "new".into()), 0),
        ("set_body", |r| edit::set_body(r, dev(2), h(20), Some("new".into())), 1),
        ("set_asset", |r| edit::set_asset(r, dev(2), h(20), Some(asset_ref(3))), 2),
        ("set_collection", |r| edit::set_collection(r, dev(2), h(20), Some(rid(4))), 3),
        ("set_pinned", |r| edit::set_pinned(r, dev(2), h(20), true), 4),
        ("set_notes", |r| edit::set_notes(r, dev(2), h(20), "n".into()), 5),
        ("delete", |r| edit::delete(r, dev(2), h(20)), 6),
        ("restore", |r| edit::restore(r, dev(2), h(20)), 6),
    ];
    for (label, edit_fn, idx) in rows {
        // Case: one edit by device 2 (its first write to this record) at t=20.
        // Expected: vv becomes {1:1, 2:1}; the edited register gets dot (2,1); the other six
        //           registers keep dot (1,1); tags and visibility are untouched.
        let mut r = base();
        edit_fn(&mut r);
        assert_eq!(r.vv, vv(&[(1, 1), (2, 1)]), "{label}");
        for (i, d) in dots(&r).iter().enumerate() {
            let expected = if i == idx { dot(2, 1) } else { dot(1, 1) };
            assert_eq!(*d, expected, "{label}: register {i}");
        }
        assert!(r.tags.0.is_empty(), "{label}");
        assert_eq!(r.visibility, None, "{label}");
    }
}

#[test]
fn favorite_edit_values_and_timestamps() {
    // Case: each edit applied in turn by device 1 at t=20..27.
    // Expected: each field holds exactly the written value with the edit's HLC, and the
    //           version counter of device 1 goes 2, 3, … 9.
    let mut r = base();
    edit::set_title(&mut r, dev(1), h(20), "T".into());
    assert_eq!(r.title, Field::new("T".to_string(), dot(1, 2), h(20)));
    edit::set_body(&mut r, dev(1), h(21), None);
    assert_eq!(r.body, Field::new(None, dot(1, 3), h(21)));
    edit::set_asset(&mut r, dev(1), h(22), Some(asset_ref(3)));
    assert_eq!(r.asset, Field::new(Some(asset_ref(3)), dot(1, 4), h(22)));
    edit::set_notes(&mut r, dev(1), h(23), "note".into());
    assert_eq!(r.notes, Field::new("note".to_string(), dot(1, 5), h(23)));
    edit::set_pinned(&mut r, dev(1), h(24), true);
    assert_eq!(r.pinned, Field::new(true, dot(1, 6), h(24)));
    edit::set_collection(&mut r, dev(1), h(25), Some(rid(4)));
    assert_eq!(r.collection, Field::new(Some(rid(4)), dot(1, 7), h(25)));
    edit::delete(&mut r, dev(1), h(26));
    assert_eq!(r.deleted, Field::new(Some(h(26)), dot(1, 8), h(26)));
    assert!(r.in_trash());
    edit::restore(&mut r, dev(1), h(27));
    assert_eq!(r.deleted, Field::new(None, dot(1, 9), h(27)));
    assert!(r.is_live());
    assert_eq!(r.vv, vv(&[(1, 9)]));
    // Case: moving back to Unsorted and unpinning.
    // Expected: collection None and pinned false with new dots.
    edit::set_collection(&mut r, dev(1), h(28), None);
    edit::set_pinned(&mut r, dev(1), h(29), false);
    assert_eq!(r.collection, Field::new(None, dot(1, 10), h(28)));
    assert_eq!(r.pinned, Field::new(false, dot(1, 11), h(29)));
}

#[test]
fn tag_edits_bump_the_version_vector() {
    // Case: device 2 adds tag "a" (its first write).
    // Expected: vv {1:1, 2:1}; the tag's add-dot is (2,1); no register dot changes.
    let mut r = base();
    edit::add_tag(&mut r, dev(2), h(20), "a");
    assert_eq!(r.vv, vv(&[(1, 1), (2, 1)]));
    assert_eq!(
        r.tags.0["a"].adds.iter().copied().collect::<Vec<_>>(),
        vec![dot(2, 1)]
    );
    assert_eq!(dots(&r), [dot(1, 1); 7]);
    assert_eq!(r.tags.tags(), vec!["a".to_string()]);

    // Case: device 1 removes "a".
    // Expected: vv {1:2, 2:1}; the remove set holds the add-dot (2,1); the tag is gone.
    edit::remove_tag(&mut r, dev(1), h(21), "a");
    assert_eq!(r.vv, vv(&[(1, 2), (2, 1)]));
    assert_eq!(
        r.tags.0["a"].removes.iter().copied().collect::<Vec<_>>(),
        vec![dot(2, 1)]
    );
    assert_eq!(r.tags.tags(), Vec::<String>::new());

    // Case: removing a tag that was never added.
    // Expected: the version vector is still bumped ({1:3, 2:1}); no entry is created.
    edit::remove_tag(&mut r, dev(1), h(22), "ghost");
    assert_eq!(r.vv, vv(&[(1, 3), (2, 1)]));
    assert!(!r.tags.0.contains_key("ghost"));

    // Case: adding "a" again after the remove.
    // Expected: present again with a second add-dot (1,4).
    edit::add_tag(&mut r, dev(1), h(23), "a");
    assert!(r.tags.contains("a"));
    assert_eq!(r.tags.0["a"].adds.len(), 2);
    assert!(r.tags.0["a"].adds.contains(&dot(1, 4)));
}

#[test]
fn visibility_edits() {
    // Case: device 1 shares the favorite at t=20, then makes it private to person 3 at t=21.
    // Expected: Team (1,2)@20, then Private(3) (1,3)@21; vv {1:3}; no other dot changes.
    let mut r = base();
    edit::set_visibility(&mut r, dev(1), h(20), Visibility::Team);
    assert_eq!(
        r.visibility,
        Some(Field::new(Visibility::Team, dot(1, 2), h(20)))
    );
    edit::set_visibility(&mut r, dev(1), h(21), Visibility::Private(dev(3)));
    assert_eq!(
        r.visibility,
        Some(Field::new(Visibility::Private(dev(3)), dot(1, 3), h(21)))
    );
    assert_eq!(r.vv, vv(&[(1, 3)]));
    assert_eq!(dots(&r), [dot(1, 1); 7]);
}

#[test]
fn collection_edits_stamp_exactly_their_own_field() {
    let new = || CollectionRecord::new(rid(7), dev(1), h(10), "Work".into(), None, 2);
    let cdots = |c: &CollectionRecord| {
        [
            c.name.dot,
            c.parent.dot,
            c.sort_key.dot,
            c.color.dot,
            c.deleted.dot,
        ]
    };
    // Case: device 2 renames the collection at t=20.
    // Expected: name "Sales" (2,1)@20; vv {1:1, 2:1}; other fields keep dot (1,1).
    let mut c = new();
    edit::rename_collection(&mut c, dev(2), h(20), "Sales".into());
    assert_eq!(c.name, Field::new("Sales".to_string(), dot(2, 1), h(20)));
    assert_eq!(c.vv, vv(&[(1, 1), (2, 1)]));
    assert_eq!(
        cdots(&c),
        [dot(2, 1), dot(1, 1), dot(1, 1), dot(1, 1), dot(1, 1)]
    );

    // Case: device 2 moves it under collection 3, then back to the top level.
    // Expected: parent Some(3) (2,1)@20, then None (2,2)@21.
    let mut c = new();
    edit::move_collection(&mut c, dev(2), h(20), Some(rid(3)));
    assert_eq!(c.parent, Field::new(Some(rid(3)), dot(2, 1), h(20)));
    edit::move_collection(&mut c, dev(2), h(21), None);
    assert_eq!(c.parent, Field::new(None, dot(2, 2), h(21)));
    assert_eq!(
        cdots(&c),
        [dot(1, 1), dot(2, 2), dot(1, 1), dot(1, 1), dot(1, 1)]
    );

    // Case: device 2 deletes it at t=20.
    // Expected: deleted = Some(t=20) (2,1)@20; name and colour untouched.
    let mut c = new();
    edit::delete_collection(&mut c, dev(2), h(20));
    assert_eq!(c.deleted, Field::new(Some(h(20)), dot(2, 1), h(20)));
    assert_eq!(c.name.value, "Work");
    assert_eq!(c.color.value, 2);

    // Case: device 2 shares it with the team at t=20.
    // Expected: visibility Team (2,1)@20; vv {1:1, 2:1}; no field dot changes.
    let mut c = new();
    edit::set_collection_visibility(&mut c, dev(2), h(20), Visibility::Team);
    assert_eq!(
        c.visibility,
        Some(Field::new(Visibility::Team, dot(2, 1), h(20)))
    );
    assert_eq!(c.vv, vv(&[(1, 1), (2, 1)]));
    assert_eq!(cdots(&c), [dot(1, 1); 5]);
}

/// A record with a title conflict: live "t2" (2,1)@30, losing "t1" (1,2)@20.
fn conflicted() -> (FavoriteRecord, Vec<ConflictCopy>) {
    let mut x = base();
    let mut y = base();
    edit::set_title(&mut x, dev(1), h(20), "t1".into());
    edit::set_title(&mut y, dev(2), h(30), "t2".into());
    let m = merge_favorite(Some(&x), &y, &[]);
    (m.record, m.conflicts)
}

#[test]
fn content_edit_on_a_conflicted_field_clears_the_conflict() {
    // Case: a record with a title conflict gets a plain set_title by device 1 at t=40.
    // Expected: title "fresh" (1,3)@40, no conflicts, siblings key removed.
    let (mut r, conflicts) = conflicted();
    assert_eq!(conflicts.len(), 1);
    edit::set_title(&mut r, dev(1), h(40), "fresh".into());
    assert_eq!(r.title, Field::new("fresh".to_string(), dot(1, 3), h(40)));
    assert_eq!(conflicts_of(&r), vec![]);
    assert!(!r.extra.contains_key(CONFLICTS_KEY));
}

#[test]
fn edit_of_another_field_keeps_the_conflict() {
    type EditFn = fn(&mut FavoriteRecord);
    let rows: [(&str, EditFn); 7] = [
        ("set_body", |r| edit::set_body(r, dev(1), h(40), Some("b".into()))),
        ("set_asset", |r| edit::set_asset(r, dev(1), h(40), None)),
        ("set_notes", |r| edit::set_notes(r, dev(1), h(40), "n".into())),
        ("set_pinned", |r| edit::set_pinned(r, dev(1), h(40), true)),
        ("set_collection", |r| edit::set_collection(r, dev(1), h(40), Some(rid(4)))),
        ("delete", |r| edit::delete(r, dev(1), h(40))),
        ("add_tag", |r| edit::add_tag(r, dev(1), h(40), "x")),
    ];
    for (label, edit_fn) in rows {
        // Case: a record with a title conflict gets an edit of another field.
        // Expected: the title conflict (a = "t2", b = "t1") is still there.
        let (mut r, conflicts) = conflicted();
        edit_fn(&mut r);
        assert_eq!(conflicts_of(&r), conflicts, "{label}");
        assert_eq!(r.title.value, "t2", "{label}");
    }
}

#[test]
fn resolve_conflict_keeps_the_chosen_side_for_each_field() {
    type Setup = fn(&mut FavoriteRecord, u8, u64, u8);
    let rows: [(&str, ConflictField, Setup); 3] = [
        ("title", ConflictField::Title, |r, d, at, n| {
            edit::set_title(r, dev(d), h(at), format!("t{n}"))
        }),
        ("body", ConflictField::Body, |r, d, at, n| {
            edit::set_body(r, dev(d), h(at), Some(format!("b{n}")))
        }),
        ("asset", ConflictField::Asset, |r, d, at, n| {
            edit::set_asset(r, dev(d), h(at), Some(asset_ref(n)))
        }),
    ];
    for (label, field, setup) in rows {
        for keep_b in [false, true] {
            // Case: value 1 by device 1 at t=20 against value 2 by device 3 at t=30 (live);
            //       device 2 resolves at t=40 keeping side a (live) or side b (the other).
            // Expected: the field holds the kept side's value with a new dot (2,1)@40; no
            //           conflict remains; vv {1:2, 2:1, 3:1}.
            let mut x = base();
            let mut y = base();
            setup(&mut x, 1, 20, 1);
            setup(&mut y, 3, 30, 2);
            let m = merge_favorite(Some(&x), &y, &[]);
            let c = m.conflicts[0].clone();
            assert_eq!(c.field, field, "{label}");
            let mut r = m.record.clone();
            edit::resolve_conflict(&mut r, dev(2), h(40), &c, keep_b);
            let kept = if keep_b { &c.b } else { &c.a };
            let now = lp_sync::merge::side_of(&r, field);
            assert_eq!(now.value, kept.value, "{label} keep_b={keep_b}");
            assert_eq!(now.dot, dot(2, 1), "{label} keep_b={keep_b}");
            assert_eq!(now.hlc, h(40), "{label} keep_b={keep_b}");
            assert_eq!(conflicts_of(&r), vec![], "{label} keep_b={keep_b}");
            assert_eq!(r.vv, vv(&[(1, 2), (2, 1), (3, 1)]), "{label} keep_b={keep_b}");
        }
    }
}

#[test]
fn resolving_one_field_leaves_the_other_fields_conflict() {
    // Case: title and body both conflict; the title conflict is resolved (keep b).
    // Expected: exactly the body conflict remains.
    let mut x = base();
    let mut y = base();
    edit::set_title(&mut x, dev(1), h(20), "t1".into());
    edit::set_body(&mut x, dev(1), h(21), Some("b1".into()));
    edit::set_title(&mut y, dev(2), h(30), "t2".into());
    edit::set_body(&mut y, dev(2), h(31), Some("b2".into()));
    let m = merge_favorite(Some(&x), &y, &[]);
    assert_eq!(m.conflicts.len(), 2);
    let mut r = m.record.clone();
    edit::resolve_conflict(&mut r, dev(1), h(40), &m.conflicts[0], true);
    assert_eq!(r.title.value, "t1");
    let left = conflicts_of(&r);
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].field, ConflictField::Body);
    assert_eq!(left[0].a.value, ConflictValue::Text(Some("b2".into())));
    assert_eq!(left[0].b.value, ConflictValue::Text(Some("b1".into())));
}

#[test]
fn resolving_a_three_way_conflict_clears_all_of_that_fields_copies() {
    // Case: three concurrent titles (two conflict copies); the user keeps the b side of the
    //       second copy ("t1").
    // Expected: title "t1" and no conflict left (the new write has seen all three).
    let mut x = base();
    let mut y = base();
    let mut z = base();
    edit::set_title(&mut x, dev(1), h(20), "t1".into());
    edit::set_title(&mut y, dev(2), h(30), "t2".into());
    edit::set_title(&mut z, dev(3), h(25), "t3".into());
    let xy = merge_favorite(Some(&x), &y, &[]);
    let m = merge_favorite(Some(&xy.record), &z, &xy.conflicts);
    assert_eq!(m.conflicts.len(), 2);
    let mut r = m.record.clone();
    edit::resolve_conflict(&mut r, dev(1), h(40), &m.conflicts[1], true);
    assert_eq!(r.title.value, "t1");
    assert_eq!(conflicts_of(&r), vec![]);
}

#[test]
fn resolve_conflict_with_a_missing_title_writes_an_empty_title() {
    // Case: a (hand-made) title conflict whose kept side has no text (Text(None)).
    // Expected: the title becomes "" with a new dot.
    let mut r = base();
    let c = ConflictCopy {
        favorite_id: rid(9),
        field: ConflictField::Title,
        a: ConflictSide {
            value: ConflictValue::Text(None),
            dot: dot(1, 1),
            hlc: h(10),
        },
        b: ConflictSide {
            value: ConflictValue::Text(Some("other".into())),
            dot: dot(2, 1),
            hlc: h(11),
        },
    };
    edit::resolve_conflict(&mut r, dev(1), h(40), &c, false);
    assert_eq!(r.title, Field::new(String::new(), dot(1, 2), h(40)));
}

#[test]
fn resolve_conflict_with_a_mismatched_value_kind_rewrites_the_current_value() {
    let text = |s: &str| ConflictSide {
        value: ConflictValue::Text(Some(s.into())),
        dot: dot(2, 1),
        hlc: h(11),
    };
    let file = |n: u8| ConflictSide {
        value: ConflictValue::Asset(Some(asset_ref(n))),
        dot: dot(2, 1),
        hlc: h(11),
    };
    let mut with_asset = base();
    edit::set_asset(&mut with_asset, dev(1), h(15), Some(asset_ref(5)));

    // Case: a conflict labelled Title whose sides hold files (corrupt conflict row).
    // Expected: the current title "title" is rewritten with a new dot (1,3)@40; body and
    //           asset are untouched.
    let mut r = with_asset.clone();
    let c = ConflictCopy {
        favorite_id: rid(9),
        field: ConflictField::Title,
        a: file(1),
        b: file(2),
    };
    edit::resolve_conflict(&mut r, dev(1), h(40), &c, true);
    assert_eq!(r.title, Field::new("title".to_string(), dot(1, 3), h(40)));
    assert_eq!(r.body, with_asset.body);
    assert_eq!(r.asset, with_asset.asset);

    // Case: a conflict labelled Body whose sides hold files.
    // Expected: the current body "body" is rewritten with a new dot; title and asset untouched.
    let mut r = with_asset.clone();
    let c = ConflictCopy {
        favorite_id: rid(9),
        field: ConflictField::Body,
        a: file(1),
        b: file(2),
    };
    edit::resolve_conflict(&mut r, dev(1), h(40), &c, false);
    assert_eq!(r.body, Field::new(Some("body".to_string()), dot(1, 3), h(40)));
    assert_eq!(r.title, with_asset.title);
    assert_eq!(r.asset, with_asset.asset);

    // Case: a conflict labelled Asset whose sides hold text.
    // Expected: the current file (hash 5) is rewritten with a new dot; title and body untouched.
    let mut r = with_asset.clone();
    let c = ConflictCopy {
        favorite_id: rid(9),
        field: ConflictField::Asset,
        a: text("x"),
        b: text("y"),
    };
    edit::resolve_conflict(&mut r, dev(1), h(40), &c, true);
    assert_eq!(r.asset, Field::new(Some(asset_ref(5)), dot(1, 3), h(40)));
    assert_eq!(r.title, with_asset.title);
    assert_eq!(r.body, with_asset.body);
}

#[test]
fn content_edits_cannot_revive_a_purged_or_withdrawn_record() {
    // Case: set_title / set_body / set_asset on a purged tombstone.
    // Expected: the content stays cleared (title "", body None, asset None) and `purged`
    //           stays true; only the version vector advances.
    let mut p = base();
    edit::delete(&mut p, dev(1), h(20));
    purge_favorite(&mut p);
    edit::set_title(&mut p, dev(1), h(30), "back".into());
    edit::set_body(&mut p, dev(1), h(31), Some("back".into()));
    edit::set_asset(&mut p, dev(1), h(32), Some(asset_ref(1)));
    assert!(p.purged);
    assert_eq!(p.title.value, "");
    assert_eq!(p.body.value, None);
    assert_eq!(p.asset.value, None);
    assert_eq!(p.vv, vv(&[(1, 5)]));

    // Case: the same edits on a withdrawn copy.
    // Expected: still hidden with no content.
    let mut w = base();
    hide_favorite(&mut w);
    edit::set_title(&mut w, dev(3), h(30), "back".into());
    edit::set_body(&mut w, dev(3), h(31), Some("back".into()));
    assert!(w.hidden);
    assert_eq!(w.title.value, "");
    assert_eq!(w.body.value, None);
}
