//! History → Favorites: "Save to collection…" for one clip or a selection
//! (`save_clips_to_collection`), turning the star off from History (`unfavorite_clip`), and
//! the live star state History shows (`clip_favorite`).

mod common;

use common::*;
use lp_model::{
    wall_ms, ClipOffer, ClipSource, CoreError, CoreEvent, DeviceId, FavoriteKind, People, RecordId,
    Visibility,
};
use lp_store::{ClipContent, ClipSaveOutcome, NewClip, Profile, SaveResult, Store};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

const MIN: u64 = 60_000;
const OTHER: DeviceId = DeviceId([7; 16]);

fn copy(s: &Store, content: ClipContent) -> RecordId {
    s.record_clip(NewClip {
        content,
        source_app: None,
        copied_at_ms: None,
    })
    .unwrap()
    .expect("a new clip")
}

fn copy_file(s: &Store, path: &Path) -> RecordId {
    copy(
        s,
        ClipContent::File {
            path: path.to_path_buf(),
            bookmark: None,
            name_only: false,
            byte_size: None,
        },
    )
}

fn png() -> Vec<u8> {
    let mut b = b"\x89PNG\r\n\x1a\n".to_vec();
    b.extend_from_slice(b"history picture");
    b
}

fn image_offer(id: u8, bytes: &[u8]) -> ClipOffer {
    ClipOffer {
        id: RecordId([id; 16]),
        kind: FavoriteKind::Image,
        text: None,
        file_name: Some("photo.png".into()),
        mime: Some("image/png".into()),
        size: Some(bytes.len() as u64),
        hash: Some(sha(bytes)),
        copied_at_ms: wall_ms() - MIN,
        origin: OTHER,
        thumb: None,
    }
}

/// A store whose device is Anna's, in a team with Ben (so Team collections exist).
fn anna(dir: &Path) -> (Store, DeviceId) {
    let (s, _) = open_with(dir, "Anna's Mac", Profile::Desktop);
    let me = s.device_id();
    let ben = DeviceId([9; 16]);
    s.set_people_source(Arc::new(move |_log, _shared, _me| {
        People::new(BTreeMap::from([(me, me), (ben, ben)]), BTreeMap::new(), me)
    }));
    (s, me)
}

fn vis(s: &Store, id: &RecordId) -> Option<Visibility> {
    s.favorite_record(id)
        .unwrap()
        .unwrap()
        .visibility
        .map(|f| f.value)
}

fn saved_id(o: &ClipSaveOutcome) -> RecordId {
    match o {
        ClipSaveOutcome::Saved(SaveResult { favorite_id, .. }) => *favorite_id,
        other => panic!("expected Saved, got {other:?}"),
    }
}

fn live(s: &Store, clip: &RecordId) -> Option<(RecordId, bool)> {
    let c = s.history().get(clip).unwrap();
    s.clip_favorite(&c).unwrap()
}

fn live_count(s: &Store) -> usize {
    s.library_counts().unwrap().all as usize
}

#[test]
fn text_link_and_code_save_into_the_chosen_collection() {
    // Case: a text, a link and a code clip are selected and saved to the Only me collection
    //       "Recipes" in one call.
    // Expected: three Saved outcomes in the order given; each favorite has the clip's kind and
    //           body, sits in Recipes, is private (no visibility); every clip now reports its
    //           favorite as live and not Team; Favorites holds exactly 3.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let recipes = s.create_collection("Recipes", None).unwrap();
    let t = copy(&s, ClipContent::Text("Soup: leeks, potatoes".into()));
    let l = copy(&s, ClipContent::Link("https://example.com/bread".into()));
    let c = copy(&s, ClipContent::Code("let salt = 2;".into()));
    let out = s
        .save_clips_to_collection(&[t, l, c], &[], Some(recipes))
        .unwrap();
    assert_eq!(out.iter().map(|(id, _)| *id).collect::<Vec<_>>(), vec![t, l, c]);
    for ((clip, o), (kind, body)) in out.iter().zip([
        (FavoriteKind::Text, "Soup: leeks, potatoes"),
        (FavoriteKind::Link, "https://example.com/bread"),
        (FavoriteKind::Code, "let salt = 2;"),
    ]) {
        let fav = saved_id(o);
        let det = s.favorite(&fav).unwrap();
        assert_eq!(det.summary.kind, kind);
        assert_eq!(det.body.as_deref(), Some(body));
        assert_eq!(det.summary.collection, Some(recipes));
        assert_eq!(vis(&s, &fav), None);
        assert_eq!(live(&s, clip), Some((fav, false)));
        assert_eq!(s.history().get(clip).unwrap().favorited_as, Some(fav));
    }
    assert_eq!(live_count(&s), 3);
}

#[test]
fn image_file_and_video_save_with_their_bytes() {
    // Case: a screenshot (cached image), a PDF and an MP4 copied in Finder are saved to
    //       "Trip" in one call.
    // Expected: Saved ×3; kinds Image, File, Video; each favorite's file holds the exact
    //           bytes; all three are in Trip.
    let d = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let trip = s.create_collection("Trip", None).unwrap();
    let img = copy(
        &s,
        ClipContent::Image {
            bytes: png(),
            mime: "image/png".into(),
        },
    );
    let pdf = copy_file(&s, &write_file(src.path(), "tickets.pdf", b"%PDF tickets"));
    let mp4 = copy_file(&s, &write_file(src.path(), "beach.mp4", b"mp4 waves"));
    let out = s
        .save_clips_to_collection(&[img, pdf, mp4], &[], Some(trip))
        .unwrap();
    let expect: [(FavoriteKind, &[u8]); 3] = [
        (FavoriteKind::Image, &png()),
        (FavoriteKind::File, b"%PDF tickets"),
        (FavoriteKind::Video, b"mp4 waves"),
    ];
    for ((_, o), (kind, bytes)) in out.iter().zip(expect) {
        let fav = saved_id(o);
        let det = s.favorite(&fav).unwrap();
        assert_eq!(det.summary.kind, kind);
        assert_eq!(det.summary.collection, Some(trip));
        let path = s.favorite_file_path(&fav).unwrap().unwrap();
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}

#[test]
fn unsorted_is_a_valid_target() {
    // Case: a text clip saved with collection None.
    // Expected: Saved; the favorite has no collection (Unsorted).
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let t = copy(&s, ClipContent::Text("loose note".into()));
    let out = s.save_clips_to_collection(&[t], &[], None).unwrap();
    let fav = saved_id(&out[0].1);
    assert_eq!(s.favorite(&fav).unwrap().summary.collection, None);
}

#[test]
fn a_team_collection_shares_what_is_saved_into_it() {
    // Case: Anna (in a team) saves a text clip and an image clip into the Team collection
    //       "Family".
    // Expected: both favorites are Team; History reports them live with team = true.
    let d = tempfile::tempdir().unwrap();
    let (s, _) = anna(d.path());
    let family = s.create_collection("Family", None).unwrap();
    s.set_collection_team(&family, true).unwrap();
    let t = copy(&s, ClipContent::Text("Grandma's phone 555-0101".into()));
    let i = copy(
        &s,
        ClipContent::Image {
            bytes: png(),
            mime: "image/png".into(),
        },
    );
    let out = s
        .save_clips_to_collection(&[t, i], &[], Some(family))
        .unwrap();
    for (clip, o) in &out {
        let fav = saved_id(o);
        assert_eq!(vis(&s, &fav), Some(Visibility::Team));
        assert_eq!(live(&s, clip), Some((fav, true)));
    }
}

#[test]
fn an_existing_favorite_moves_into_the_chosen_collection() {
    // Case: a clip starred (Unsorted), then saved to "Recipes", again to "Recipes", then to
    //       the Team collection "Family", then back to Unsorted.
    // Expected: Moved(same id) → collection Recipes; AlreadyThere(same id) → unchanged;
    //           Moved → Family and Team; Moved → Unsorted and Private(me). Never a second
    //           favorite (Favorites keeps 1).
    let d = tempfile::tempdir().unwrap();
    let (s, me) = anna(d.path());
    let recipes = s.create_collection("Recipes", None).unwrap();
    let family = s.create_collection("Family", None).unwrap();
    s.set_collection_team(&family, true).unwrap();
    let t = copy(&s, ClipContent::Text("pancakes".into()));
    let fav = s.favorite_from_history(&t, None).unwrap().favorite_id;

    let o = s.save_clips_to_collection(&[t], &[], Some(recipes)).unwrap();
    assert_eq!(o, vec![(t, ClipSaveOutcome::Moved(fav))]);
    assert_eq!(s.favorite(&fav).unwrap().summary.collection, Some(recipes));

    let o = s.save_clips_to_collection(&[t], &[], Some(recipes)).unwrap();
    assert_eq!(o, vec![(t, ClipSaveOutcome::AlreadyThere(fav))]);

    let o = s.save_clips_to_collection(&[t], &[], Some(family)).unwrap();
    assert_eq!(o, vec![(t, ClipSaveOutcome::Moved(fav))]);
    assert_eq!(vis(&s, &fav), Some(Visibility::Team));
    assert_eq!(live(&s, &t), Some((fav, true)));

    let o = s.save_clips_to_collection(&[t], &[], None).unwrap();
    assert_eq!(o, vec![(t, ClipSaveOutcome::Moved(fav))]);
    assert_eq!(s.favorite(&fav).unwrap().summary.collection, None);
    assert_eq!(vis(&s, &fav), Some(Visibility::Private(me)));
    assert_eq!(live_count(&s), 1);
}

#[test]
fn a_batch_mixes_new_moved_and_already_there() {
    // Case: three clips: A is new, B is already a favorite in Unsorted, C already a favorite
    //       in "Work"; all three are saved to "Work".
    // Expected: [Saved(new), Moved(B's favorite), AlreadyThere(C's favorite)]; all three
    //           favorites are in Work; Favorites holds 3.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let work = s.create_collection("Work", None).unwrap();
    let a = copy(&s, ClipContent::Text("A".into()));
    let b = copy(&s, ClipContent::Text("B".into()));
    let c = copy(&s, ClipContent::Text("C".into()));
    let fb = s.favorite_from_history(&b, None).unwrap().favorite_id;
    let fc = saved_id(&s.save_clips_to_collection(&[c], &[], Some(work)).unwrap()[0].1);
    let out = s
        .save_clips_to_collection(&[a, b, c], &[], Some(work))
        .unwrap();
    let fa = saved_id(&out[0].1);
    assert_eq!(
        out,
        vec![
            (
                a,
                ClipSaveOutcome::Saved(SaveResult {
                    favorite_id: fa,
                    already_in: None
                })
            ),
            (b, ClipSaveOutcome::Moved(fb)),
            (c, ClipSaveOutcome::AlreadyThere(fc)),
        ]
    );
    for f in [fa, fb, fc] {
        assert_eq!(s.favorite(&f).unwrap().summary.collection, Some(work));
    }
    assert_eq!(live_count(&s), 3);
}

#[test]
fn a_deleted_favorite_is_saved_again_as_a_new_one() {
    // Case: a clip is starred, its favorite is deleted in Favorites (Recently Deleted), then
    //       the clip is saved to "Ideas".
    // Expected: History shows it not favorited (clip_favorite None) after the delete; the
    //           save is Saved with a new id in Ideas; the old one stays in Recently Deleted.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let ideas = s.create_collection("Ideas", None).unwrap();
    let t = copy(&s, ClipContent::Text("idea".into()));
    let old = s.favorite_from_history(&t, None).unwrap().favorite_id;
    s.delete(&[old]).unwrap();
    assert_eq!(live(&s, &t), None);
    let out = s.save_clips_to_collection(&[t], &[], Some(ideas)).unwrap();
    let new = saved_id(&out[0].1);
    assert_ne!(new, old);
    assert_eq!(s.favorite(&new).unwrap().summary.collection, Some(ideas));
    assert_eq!(live(&s, &t), Some((new, false)));
    assert!(s.favorite_record(&old).unwrap().unwrap().in_trash());
}

#[test]
fn a_clip_not_downloaded_yet_is_skipped_until_it_is_here() {
    // Case: an image copied on another of my devices arrives as an offer (not downloaded);
    //       it and a text clip are saved to "Photos". Then the image is downloaded and saved
    //       again. The single star on the not-downloaded image is also tried.
    // Expected: [NotDownloaded, Saved]; the image clip is NOT marked source missing and has no
    //           favorite; the star returns Invalid and marks nothing. After the download:
    //           Saved, kind Image, exact bytes, in Photos.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let photos = s.create_collection("Photos", None).unwrap();
    let bytes = png();
    s.receive_clips(&OTHER, &[image_offer(1, &bytes)]).unwrap();
    let img = RecordId([1; 16]);
    let t = copy(&s, ClipContent::Text("caption".into()));
    let out = s
        .save_clips_to_collection(&[img, t], &[], Some(photos))
        .unwrap();
    assert_eq!(out[0], (img, ClipSaveOutcome::NotDownloaded));
    saved_id(&out[1].1);
    let c = s.history().get(&img).unwrap();
    assert_eq!((c.source_missing, c.favorited_as), (false, None));
    assert!(matches!(
        s.favorite_from_history(&img, None),
        Err(CoreError::Invalid(_))
    ));
    assert!(!s.history().get(&img).unwrap().source_missing);

    s.download_clip(&img).unwrap();
    download(&s, &bytes);
    let out = s.save_clips_to_collection(&[img], &[], Some(photos)).unwrap();
    let fav = saved_id(&out[0].1);
    let det = s.favorite(&fav).unwrap();
    assert_eq!(
        (det.summary.kind, det.summary.collection),
        (FavoriteKind::Image, Some(photos))
    );
    assert_eq!(
        std::fs::read(s.favorite_file_path(&fav).unwrap().unwrap()).unwrap(),
        bytes
    );
}

#[test]
fn failures_are_per_clip_and_the_rest_is_saved() {
    // Case: a batch of [text, file whose original was deleted, unknown id, text again
    //       (repeated id)] saved to "Docs".
    // Expected: 3 outcomes (the repeat is handled once): Saved, SourceMissing (clip marked
    //           missing, no favorite), NotFound; Favorites holds 1.
    let d = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let docs = s.create_collection("Docs", None).unwrap();
    let t = copy(&s, ClipContent::Text("keep".into()));
    let gone_path = write_file(src.path(), "gone.pdf", b"bye");
    let gone = copy_file(&s, &gone_path);
    std::fs::remove_file(&gone_path).unwrap();
    let unknown = RecordId([0x42; 16]);
    let out = s
        .save_clips_to_collection(&[t, gone, unknown, t], &[], Some(docs))
        .unwrap();
    assert_eq!(out.len(), 3);
    saved_id(&out[0].1);
    assert_eq!(out[1], (gone, ClipSaveOutcome::SourceMissing));
    assert_eq!(out[2], (unknown, ClipSaveOutcome::NotFound));
    let g = s.history().get(&gone).unwrap();
    assert_eq!((g.source_missing, g.favorited_as), (true, None));
    assert_eq!(live_count(&s), 1);
}

#[test]
fn a_resolved_path_is_used_for_its_clip() {
    // Case: a file clip whose recorded path is gone; the app passes the path it resolved from
    //       the bookmark (the file moved).
    // Expected: Saved from the resolved path with its bytes; the clip is not marked missing.
    let d = tempfile::tempdir().unwrap();
    let src = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let old = write_file(src.path(), "plan.txt", b"the plan");
    let f = copy_file(&s, &old);
    let moved = src.path().join("moved-plan.txt");
    std::fs::rename(&old, &moved).unwrap();
    let out = s
        .save_clips_to_collection(&[f], &[(f, moved)], None)
        .unwrap();
    let fav = saved_id(&out[0].1);
    assert_eq!(
        std::fs::read(s.favorite_file_path(&fav).unwrap().unwrap()).unwrap(),
        b"the plan"
    );
    assert!(!s.history().get(&f).unwrap().source_missing);
}

#[test]
fn a_missing_or_deleted_collection_saves_nothing() {
    // Case: saving two clips to a collection that was deleted, and to an id that never
    //       existed.
    // Expected: NotFound("collection …") both times; no favorite is created and no clip is
    //           linked.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let gone = s.create_collection("Old", None).unwrap();
    s.delete_collection(&gone, false).unwrap();
    let a = copy(&s, ClipContent::Text("a".into()));
    let b = copy(&s, ClipContent::Text("b".into()));
    for target in [gone, RecordId([0x77; 16])] {
        assert_eq!(
            s.save_clips_to_collection(&[a, b], &[], Some(target)),
            Err(CoreError::NotFound(format!("collection {target}")))
        );
    }
    assert_eq!(live_count(&s), 0);
    assert_eq!(s.history().get(&a).unwrap().favorited_as, None);
}

#[test]
fn saving_emits_library_and_history_changes() {
    // Case: one text clip saved to a collection; then moved by saving it to Unsorted.
    // Expected: both calls emit LibraryChanged and HistoryChanged (History redraws its star).
    let d = tempfile::tempdir().unwrap();
    let (s, rec) = open_with(d.path(), "Mac", Profile::Desktop);
    let c = s.create_collection("C", None).unwrap();
    let t = copy(&s, ClipContent::Text("x".into()));
    rec.take();
    s.save_clips_to_collection(&[t], &[], Some(c)).unwrap();
    let ev = rec.take();
    assert!(ev.contains(&CoreEvent::LibraryChanged), "{ev:?}");
    assert!(ev.contains(&CoreEvent::HistoryChanged), "{ev:?}");
    s.save_clips_to_collection(&[t], &[], None).unwrap();
    let ev = rec.take();
    assert!(ev.contains(&CoreEvent::LibraryChanged), "{ev:?}");
    assert!(ev.contains(&CoreEvent::HistoryChanged), "{ev:?}");
}

#[test]
fn unfavorite_moves_the_favorite_to_recently_deleted_and_undo_restores_it() {
    // Case: a starred text clip is unstarred from History; then Undo (restore); then
    //       unstarred again and purged; then starred again.
    // Expected: unfavorite returns the favorite's id, emits LibraryChanged + HistoryChanged;
    //           the favorite is in Recently Deleted, History shows no star, the clip keeps its
    //           link. Restore → the star is back (same id). After purge → no star; starring
    //           again makes a new favorite.
    let d = tempfile::tempdir().unwrap();
    let (s, rec) = open_with(d.path(), "Mac", Profile::Desktop);
    let t = copy(&s, ClipContent::Text("to unstar".into()));
    let fav = s.favorite_from_history(&t, None).unwrap().favorite_id;
    rec.take();
    assert_eq!(s.unfavorite_clip(&t).unwrap(), Some(fav));
    let ev = rec.take();
    assert!(ev.contains(&CoreEvent::LibraryChanged), "{ev:?}");
    assert!(ev.contains(&CoreEvent::HistoryChanged), "{ev:?}");
    assert!(s.favorite_record(&fav).unwrap().unwrap().in_trash());
    assert_eq!(live(&s, &t), None);
    assert_eq!(s.history().get(&t).unwrap().favorited_as, Some(fav));
    assert_eq!(
        s.trash(wall_ms()).unwrap().iter().map(|i| i.id).collect::<Vec<_>>(),
        vec![fav]
    );

    s.restore(&[fav]).unwrap();
    assert_eq!(live(&s, &t), Some((fav, false)));

    assert_eq!(s.unfavorite_clip(&t).unwrap(), Some(fav));
    s.purge(&[fav]).unwrap();
    assert_eq!(live(&s, &t), None);
    let again = s.favorite_from_history(&t, None).unwrap().favorite_id;
    assert_ne!(again, fav);
    assert_eq!(live(&s, &t), Some((again, false)));
}

#[test]
fn unfavorite_does_nothing_for_a_clip_that_is_not_a_favorite() {
    // Case: unfavorite on a clip never starred, on one whose favorite is already in Recently
    //       Deleted, and on an unknown id.
    // Expected: None, None (nothing changes, no event), NotFound("clip …").
    let d = tempfile::tempdir().unwrap();
    let (s, rec) = open_with(d.path(), "Mac", Profile::Desktop);
    let a = copy(&s, ClipContent::Text("a".into()));
    let b = copy(&s, ClipContent::Text("b".into()));
    let fb = s.favorite_from_history(&b, None).unwrap().favorite_id;
    s.delete(&[fb]).unwrap();
    rec.take();
    assert_eq!(s.unfavorite_clip(&a).unwrap(), None);
    assert_eq!(s.unfavorite_clip(&b).unwrap(), None);
    assert_eq!(rec.take(), vec![]);
    let unknown = RecordId([0x55; 16]);
    assert_eq!(
        s.unfavorite_clip(&unknown),
        Err(CoreError::NotFound(format!("clip {unknown}")))
    );
}

#[test]
fn unfavorite_a_team_favorite_deletes_it_for_the_team() {
    // Case: Anna saves a clip into the Team collection "Family" and turns the star off.
    // Expected: the Team favorite is in Recently Deleted (its deletion syncs to the team like
    //           Delete in Favorites); it stays Team, so Undo brings it back for everyone.
    let d = tempfile::tempdir().unwrap();
    let (s, _) = anna(d.path());
    let family = s.create_collection("Family", None).unwrap();
    s.set_collection_team(&family, true).unwrap();
    let t = copy(&s, ClipContent::Text("Wi-Fi: sunflower42".into()));
    let fav = saved_id(&s.save_clips_to_collection(&[t], &[], Some(family)).unwrap()[0].1);
    assert_eq!(live(&s, &t), Some((fav, true)));
    assert_eq!(s.unfavorite_clip(&t).unwrap(), Some(fav));
    let r = s.favorite_record(&fav).unwrap().unwrap();
    assert!(r.in_trash());
    assert_eq!(r.visibility.map(|v| v.value), Some(Visibility::Team));
    s.restore(&[fav]).unwrap();
    assert_eq!(live(&s, &t), Some((fav, true)));
}

#[test]
fn a_favorite_edited_or_moved_in_favorites_keeps_its_star() {
    // Case: a starred clip's favorite is renamed and its body edited, pinned, then moved to
    //       another collection in Favorites.
    // Expected: History still shows it favorited with the same id; unfavorite removes that
    //           edited favorite.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let other = s.create_collection("Other", None).unwrap();
    let t = copy(&s, ClipContent::Text("first".into()));
    let fav = s.favorite_from_history(&t, None).unwrap().favorite_id;
    s.update(&fav, Some("Renamed"), Some("first, edited"), None)
        .unwrap();
    s.set_pinned(&fav, true).unwrap();
    s.move_to(&[fav], Some(other)).unwrap();
    assert_eq!(live(&s, &t), Some((fav, false)));
    assert_eq!(s.unfavorite_clip(&t).unwrap(), Some(fav));
    assert!(s.favorite_record(&fav).unwrap().unwrap().in_trash());
}

#[test]
fn a_favorite_outlives_its_history_clip() {
    // Case: a clip is saved to "Keep", then removed from History (and History cleared).
    // Expected: the favorite is still live in Keep; saving or unstarring the removed clip
    //           answers NotFound / NotFound error.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let keep = s.create_collection("Keep", None).unwrap();
    let t = copy(&s, ClipContent::Text("ephemeral".into()));
    let fav = saved_id(&s.save_clips_to_collection(&[t], &[], Some(keep)).unwrap()[0].1);
    s.history().remove(&[t]).unwrap();
    s.history().clear().unwrap();
    let det = s.favorite(&fav).unwrap();
    assert_eq!(
        (det.summary.collection, det.body.as_deref()),
        (Some(keep), Some("ephemeral"))
    );
    assert!(s.favorite_record(&fav).unwrap().unwrap().is_live());
    assert_eq!(
        s.save_clips_to_collection(&[t], &[], Some(keep)).unwrap(),
        vec![(t, ClipSaveOutcome::NotFound)]
    );
    assert!(matches!(s.unfavorite_clip(&t), Err(CoreError::NotFound(_))));
}

#[test]
fn a_received_downloaded_image_is_saved_from_the_shared_file_store() {
    // Case: an image copied on another of my devices is downloaded here and saved to "Pics"
    //       without a resolved path.
    // Expected: Saved; kind Image; named photo.png; exact bytes.
    let d = tempfile::tempdir().unwrap();
    let s = open(d.path());
    let pics = s.create_collection("Pics", None).unwrap();
    let bytes = png();
    s.receive_clips(&OTHER, &[image_offer(3, &bytes)]).unwrap();
    let id = RecordId([3; 16]);
    s.download_clip(&id).unwrap();
    download(&s, &bytes);
    let fav = saved_id(&s.save_clips_to_collection(&[id], &[], Some(pics)).unwrap()[0].1);
    let det = s.favorite(&fav).unwrap();
    assert_eq!(det.summary.kind, FavoriteKind::Image);
    assert_eq!(det.summary.filename.as_deref(), Some("photo.png"));
    assert_eq!(
        std::fs::read(s.favorite_file_path(&fav).unwrap().unwrap()).unwrap(),
        bytes
    );
}
