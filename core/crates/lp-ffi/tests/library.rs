//! Library, collections, files and history through the boundary: bad ids, empty strings,
//! unicode, paging and every documented error.

mod common;

use common::*;
use lp_ffi::*;

fn unknown_id() -> String {
    "ab".repeat(16)
}

// Case: every method that takes an id, called with strings that are not ids (empty, a word,
// 31 hex digits, a hash-length string, unicode).
// Expected: NotFound{"id <string>"} for record ids and NotFound{"device <string>"} for
// device ids, echoing the string; nothing is created or changed.
#[test]
fn malformed_ids_are_not_found_everywhere() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        for bad in ["", "nope", &"a".repeat(31), &"ab".repeat(32), "收藏 😀"] {
            let b = || bad.to_string();
            let want = Some(not_found(&format!("id {bad}")));
            macro_rules! bad_id {
                ($($label:literal => $call:expr),+ $(,)?) => {$(
                    assert_eq!($call.await.err(), want, "{} with {bad:?}", $label);
                )+};
            }
            bad_id! {
                "favorite" => n.favorite(b()),
                "update" => n.update(b(), Some("t".into()), None, None),
                "set_tags" => n.set_tags(b(), vec!["x".into()]),
                "move_favorites" => n.move_favorites(vec![b()], None),
                "set_pinned" => n.set_pinned(b(), true),
                "delete" => n.delete(vec![b()]),
                "restore" => n.restore(vec![b()]),
                "purge" => n.purge(vec![b()]),
                "resolve_conflict" => n.resolve_conflict(b(), FfiConflictChoice::A),
                "rename_collection" => n.rename_collection(b(), "x".into()),
                "set_collection_color" => n.set_collection_color(b(), 1),
                "set_collection_parent" => n.set_collection_parent(b(), None),
                "set_collection_team" => n.set_collection_team(b(), true),
                "delete_collection" => n.delete_collection(b(), true),
                "ensure_local" => n.ensure_local(b()),
                "set_keep_offline" => n.set_keep_offline(b(), true),
                "file_path" => n.file_path(b()),
                "set_thumbnail" => n.set_thumbnail(b(), vec![0xff, 0xd8]),
                "favorite_from_history" => n.favorite_from_history(b(), None),
                "clip_content" => n.clip_content(b()),
                "mark_clip_source_missing" => n.mark_clip_source_missing(b(), true),
                "set_clip_pinned" => n.set_clip_pinned(b(), true),
                "remove_clips" => n.remove_clips(vec![b()]),
            }
            assert_eq!(
                n.remove_member(b()).await.err(),
                Some(not_found(&format!("device {bad}")))
            );
        }
        // Optional ids: a non-empty malformed one fails; an empty or blank one means "none".
        assert_eq!(
            n.create_text(FfiFavoriteKind::Text, None, "b".into(), Some("zz".into()))
                .await
                .err(),
            Some(not_found("id zz"))
        );
        assert_eq!(
            n.create_collection("c".into(), Some("zz".into()))
                .await
                .err(),
            Some(not_found("id zz"))
        );
        assert_eq!(
            n.favorites(FfiFavoriteQuery {
                collection_id: Some("zz".into()),
                ..query()
            })
            .await
            .err(),
            Some(not_found("id zz"))
        );
        assert_eq!(
            n.move_favorites(vec![], Some("zz".into())).await.err(),
            Some(not_found("id zz"))
        );
        let c = n.counts().await.unwrap();
        assert_eq!((c.all, c.unsorted, c.trash, c.history), (0, 0, 0, 0));
        assert!(n.collections().await.unwrap().is_empty());
        n.shutdown().await;
    });
}

// Case: well-formed ids that do not exist, through the methods that look one record up.
// Expected: NotFound (any detail) from each; removing unknown clips removes 0;
// `resolve_conflict` without a conflict returns None and makes no copy.
#[test]
fn unknown_ids_are_not_found() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let u = unknown_id;
        macro_rules! nf {
            ($($label:literal => $call:expr),+ $(,)?) => {$(
                let e = $call.await.err();
                assert!(matches!(e, Some(FfiError::NotFound { .. })), "{}: {e:?}", $label);
            )+};
        }
        nf! {
            "favorite" => n.favorite(u()),
            "update" => n.update(u(), Some("t".into()), None, None),
            "set_tags" => n.set_tags(u(), vec![]),
            "set_pinned" => n.set_pinned(u(), true),
            "rename_collection" => n.rename_collection(u(), "x".into()),
            "set_collection_color" => n.set_collection_color(u(), 1),
            "set_collection_parent" => n.set_collection_parent(u(), None),
            "set_collection_team" => n.set_collection_team(u(), true),
            "delete_collection" => n.delete_collection(u(), false),
            "ensure_local" => n.ensure_local(u()),
            "set_keep_offline" => n.set_keep_offline(u(), true),
            "file_path" => n.file_path(u()),
            "set_thumbnail" => n.set_thumbnail(u(), vec![0xff, 0xd8, 0xff, 0xd9]),
            "favorite_from_history" => n.favorite_from_history(u(), None),
            "clip_content" => n.clip_content(u()),
            "set_clip_pinned" => n.set_clip_pinned(u(), true),
            "create_text in an unknown collection" =>
                n.create_text(FfiFavoriteKind::Text, None, "b".into(), Some(u())),
            "create_collection under an unknown parent" => n.create_collection("c".into(), Some(u())),
        }
        assert_eq!(n.remove_clips(vec![u()]).await, Ok(0));
        // Characterization: flagging an unknown clip is silently accepted by the history
        // store (unlike pinning one, which is NotFound). Reported to the lead.
        assert_eq!(n.mark_clip_source_missing(u(), true).await, Ok(()));
        // Resolving is a no-op when there is no conflict to resolve, also for an unknown id
        // (the store's rule: "nothing to resolve" is not an error).
        assert_eq!(
            n.resolve_conflict(u(), FfiConflictChoice::B).await,
            Ok(None)
        );
        let plain = note(&n, "no conflict").await;
        for choice in [
            FfiConflictChoice::A,
            FfiConflictChoice::B,
            FfiConflictChoice::KeepBoth,
        ] {
            assert_eq!(n.resolve_conflict(plain.clone(), choice).await, Ok(None));
        }
        assert_eq!(n.counts().await.unwrap().all, 1);
        n.shutdown().await;
    });
}

// Case: text favorites of every textual kind with titles and bodies in Chinese, emoji,
// right-to-left text, combining marks, a 100,000-character body, and blank titles.
// Expected: body, title, notes and tags come back byte for byte; a blank or missing title is
// derived from the body (not empty); searching for a Chinese word, an emoji and an Arabic
// word finds exactly the matching favorite; the kind is kept.
#[test]
fn unicode_survives_the_boundary() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let long = "长".repeat(100_000);
        let rows: Vec<(FfiFavoriteKind, Option<&str>, &str)> = vec![
            (
                FfiFavoriteKind::Text,
                Some("季度销售报告"),
                "第三季度的销售额增长了百分之二十",
            ),
            (
                FfiFavoriteKind::Text,
                Some("🎉 party 🎈"),
                "bring 🍰 and 🥤",
            ),
            (FfiFavoriteKind::Text, Some("ملاحظة"), "مرحبا بالعالم"),
            (
                FfiFavoriteKind::Code,
                Some("e\u{301}cole"),
                "let café = \"cafe\u{301}\";",
            ),
            (
                FfiFavoriteKind::Link,
                None,
                "https://例子.example/路径?q=搜索",
            ),
            (FfiFavoriteKind::Text, Some("   "), "title comes from here"),
            (FfiFavoriteKind::Text, Some("long"), &long),
        ];
        let mut ids = Vec::new();
        for (kind, title, body) in &rows {
            let id = n
                .create_text(*kind, title.map(str::to_string), body.to_string(), None)
                .await
                .unwrap();
            let d = n.favorite(id.clone()).await.unwrap();
            assert_eq!(d.body.as_deref(), Some(*body), "{title:?}");
            assert_eq!(d.summary.kind, *kind);
            match title.map(str::trim).filter(|t| !t.is_empty()) {
                Some(t) => assert_eq!(d.summary.title, t),
                None => assert!(!d.summary.title.trim().is_empty(), "derived title"),
            }
            ids.push(id);
        }
        n.update(ids[0].clone(), None, None, Some("备注：先问财务 💬".into()))
            .await
            .unwrap();
        n.set_tags(
            ids[0].clone(),
            vec!["销售".into(), "报告".into(), "🎯".into()],
        )
        .await
        .unwrap();
        let d = n.favorite(ids[0].clone()).await.unwrap();
        assert_eq!(d.notes, "备注：先问财务 💬");
        let mut tags = d.tags.clone();
        tags.sort();
        let mut want = vec!["销售".to_string(), "报告".to_string(), "🎯".to_string()];
        want.sort();
        assert_eq!(tags, want);
        assert_eq!(d.summary.title, "季度销售报告", "untouched by the edit");

        for (text, want) in [("销售额", &ids[0]), ("مرحبا", &ids[2])] {
            let found = n
                .favorites(FfiFavoriteQuery {
                    text: text.into(),
                    ..query()
                })
                .await
                .unwrap();
            assert_eq!(
                found.iter().map(|f| &f.id).collect::<Vec<_>>(),
                vec![want],
                "search {text:?}"
            );
        }
        n.shutdown().await;
    });
}

// Case: bodies that are empty or only whitespace, for each textual kind; and a collection
// with an empty or blank name.
// Expected: Invalid each time; nothing is created.
#[test]
fn empty_text_is_invalid() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        for kind in [
            FfiFavoriteKind::Text,
            FfiFavoriteKind::Link,
            FfiFavoriteKind::Code,
        ] {
            for body in ["", "   ", "\n\t"] {
                let e = n
                    .create_text(kind, Some("title".into()), body.into(), None)
                    .await
                    .err();
                assert!(
                    matches!(e, Some(FfiError::Invalid { .. })),
                    "{kind:?} {body:?}: {e:?}"
                );
            }
        }
        for name in ["", "  "] {
            let e = n.create_collection(name.into(), None).await.err();
            assert!(
                matches!(e, Some(FfiError::Invalid { .. })),
                "{name:?}: {e:?}"
            );
        }
        assert_eq!(n.counts().await.unwrap().all, 0);
        assert!(n.collections().await.unwrap().is_empty());
        n.shutdown().await;
    });
}

// Case: a file kind passed to `create_text` (image, video, file).
// Expected: Invalid (those kinds need a file); nothing is created.
#[test]
fn create_text_refuses_file_kinds() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        for kind in [
            FfiFavoriteKind::Image,
            FfiFavoriteKind::Video,
            FfiFavoriteKind::File,
        ] {
            let e = n.create_text(kind, None, "body".into(), None).await.err();
            assert!(
                matches!(e, Some(FfiError::Invalid { .. })),
                "{kind:?}: {e:?}"
            );
        }
        assert_eq!(n.counts().await.unwrap().all, 0);
        n.shutdown().await;
    });
}

// Case: 25 favorites listed in pages: limit 10 at offsets 0, 10, 20, 30; limit 0; a limit far
// above the page cap; and each kind filter over a mixed library.
// Expected: pages of 10, 10, 5 and 0 rows that together are the 25 ids without repeats;
// limit 0 → empty; a huge limit → all 25; filters: Text counts text and code, Links only
// links, Images and Files none here.
#[test]
fn favorites_paging_and_filters() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let mut all = Vec::new();
        for i in 0..25 {
            let kind = match i % 5 {
                0 => FfiFavoriteKind::Link,
                1 => FfiFavoriteKind::Code,
                _ => FfiFavoriteKind::Text,
            };
            let body = if kind == FfiFavoriteKind::Link {
                format!("https://example.com/{i}")
            } else {
                format!("item {i}")
            };
            all.push(n.create_text(kind, None, body, None).await.unwrap());
        }
        let page = |offset, limit| {
            let n = &n;
            async move {
                n.favorites(FfiFavoriteQuery {
                    offset,
                    limit,
                    ..query()
                })
                .await
                .unwrap()
                .into_iter()
                .map(|f| f.id)
                .collect::<Vec<_>>()
            }
        };
        let (p0, p1, p2, p3) = (
            page(0, 10).await,
            page(10, 10).await,
            page(20, 10).await,
            page(30, 10).await,
        );
        assert_eq!((p0.len(), p1.len(), p2.len(), p3.len()), (10, 10, 5, 0));
        let mut seen: Vec<String> = [p0, p1, p2].concat();
        seen.sort();
        let mut want = all.clone();
        want.sort();
        assert_eq!(seen, want);
        assert_eq!(page(0, 0).await.len(), 0);
        assert_eq!(page(0, u32::MAX).await.len(), 25);
        assert_eq!(page(u32::MAX, 10).await.len(), 0);

        let count = |kind| {
            let n = &n;
            async move {
                n.favorites(FfiFavoriteQuery { kind, ..query() })
                    .await
                    .unwrap()
                    .len()
            }
        };
        assert_eq!(count(FfiKindFilter::All).await, 25);
        assert_eq!(count(FfiKindFilter::Links).await, 5);
        assert_eq!(count(FfiKindFilter::Text).await, 20, "text and code");
        assert_eq!(count(FfiKindFilter::Images).await, 0);
        assert_eq!(count(FfiKindFilter::Files).await, 0);
        n.shutdown().await;
    });
}

// Case: collection filters: a collection id, a blank collection id, "unsorted only", and
// both a collection id and "unsorted only".
// Expected: the id selects that collection's favorites; a blank id means all; unsorted-only
// selects the ones without a collection; with both set the collection id wins.
#[test]
fn collection_filters() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let work = n.create_collection("Work".into(), None).await.unwrap();
        let in_work = n
            .create_text(
                FfiFavoriteKind::Text,
                None,
                "in work".into(),
                Some(work.clone()),
            )
            .await
            .unwrap();
        let loose = n
            .create_text(
                FfiFavoriteKind::Text,
                None,
                "loose".into(),
                Some("  ".into()),
            )
            .await
            .unwrap();
        let ids = |q: FfiFavoriteQuery| {
            let n = &n;
            async move {
                let mut v: Vec<String> = n
                    .favorites(q)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|f| f.id)
                    .collect();
                v.sort();
                v
            }
        };
        let mut both = vec![in_work.clone(), loose.clone()];
        both.sort();
        assert_eq!(ids(query()).await, both);
        assert_eq!(
            ids(FfiFavoriteQuery {
                collection_id: Some(" ".into()),
                ..query()
            })
            .await,
            both
        );
        assert_eq!(
            ids(FfiFavoriteQuery {
                collection_id: Some(work.clone()),
                ..query()
            })
            .await,
            vec![in_work.clone()]
        );
        assert_eq!(
            ids(FfiFavoriteQuery {
                unsorted_only: true,
                ..query()
            })
            .await,
            vec![loose.clone()]
        );
        assert_eq!(
            ids(FfiFavoriteQuery {
                collection_id: Some(work.clone()),
                unsorted_only: true,
                ..query()
            })
            .await,
            vec![in_work.clone()]
        );
        let row = &n
            .favorites(FfiFavoriteQuery {
                collection_id: Some(work.clone()),
                ..query()
            })
            .await
            .unwrap()[0];
        assert_eq!(row.collection_id.as_deref(), Some(work.as_str()));
        assert_eq!(row.origin_device_id, n.device_id());
        assert!(row.origin_is_this_device);
        assert_eq!(row.delivery, FfiDeliveryState::OnlyHere);
        assert_eq!(row.local_state, FfiLocalState::None);
        assert!(!row.pinned && !row.has_conflict && !row.has_thumbnail);
        assert_eq!(row.excerpt.as_deref(), Some("in work"));
        assert!(row.created_ms > 1_600_000_000_000);
        assert_eq!(row.created_ms, row.updated_ms);
        n.shutdown().await;
    });
}

// Case: a tree of collections is built, renamed, recoloured, moved (including a move that
// would make a cycle and a move under itself), shared with the team, and deleted with and
// without its contents.
// Expected: parents and colours as set; a cycle is refused with Invalid and the tree is
// unchanged; the team flag is reported; deleting without contents moves the favorite to
// Unsorted; deleting with contents moves it to Recently Deleted.
#[test]
fn collection_tree_operations() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let a = n.create_collection("A".into(), None).await.unwrap();
        let b = n
            .create_collection("B 文件夹".into(), Some(a.clone()))
            .await
            .unwrap();
        let c = n
            .create_collection("C".into(), Some(b.clone()))
            .await
            .unwrap();
        let get = |id: String| {
            let n = &n;
            async move {
                n.collections()
                    .await
                    .unwrap()
                    .into_iter()
                    .find(|x| x.id == id)
                    .unwrap()
            }
        };
        assert_eq!(get(b.clone()).await.parent_id, Some(a.clone()));
        assert_eq!(get(c.clone()).await.parent_id, Some(b.clone()));
        assert_eq!(get(a.clone()).await.parent_id, None);
        assert_eq!(get(b.clone()).await.name, "B 文件夹");

        for (child, parent) in [(a.clone(), c.clone()), (a.clone(), a.clone())] {
            let e = n.set_collection_parent(child, Some(parent)).await.err();
            assert!(matches!(e, Some(FfiError::Invalid { .. })), "{e:?}");
        }
        assert_eq!(get(a.clone()).await.parent_id, None, "tree unchanged");

        n.set_collection_parent(c.clone(), None).await.unwrap();
        assert_eq!(get(c.clone()).await.parent_id, None);
        n.set_collection_parent(c.clone(), Some(a.clone()))
            .await
            .unwrap();
        assert_eq!(get(c.clone()).await.parent_id, Some(a.clone()));
        n.rename_collection(c.clone(), "Renamed".into())
            .await
            .unwrap();
        for color in [0u8, 7, 255] {
            n.set_collection_color(c.clone(), color).await.unwrap();
            assert_eq!(get(c.clone()).await.color, color);
        }
        assert_eq!(get(c.clone()).await.name, "Renamed");
        let e = n.rename_collection(c.clone(), "  ".into()).await.err();
        assert!(matches!(e, Some(FfiError::Invalid { .. })), "{e:?}");

        assert!(!get(c.clone()).await.team);
        n.set_collection_team(c.clone(), true).await.unwrap();
        assert!(get(c.clone()).await.team);
        n.set_collection_team(c.clone(), false).await.unwrap();
        assert!(!get(c.clone()).await.team);

        let in_b = n
            .create_text(FfiFavoriteKind::Text, None, "in b".into(), Some(b.clone()))
            .await
            .unwrap();
        let in_c = n
            .create_text(FfiFavoriteKind::Text, None, "in c".into(), Some(c.clone()))
            .await
            .unwrap();
        assert_eq!(get(b.clone()).await.count, 1);
        assert_eq!(n.counts().await.unwrap().by_collection.get(&c), Some(&1));

        n.delete_collection(b.clone(), false).await.unwrap();
        let d = n.favorite(in_b.clone()).await.unwrap();
        assert_eq!(d.summary.collection_id, None, "moved to Unsorted");
        assert_eq!(d.deleted_ms, None);
        n.delete_collection(c.clone(), true).await.unwrap();
        assert!(n.favorite(in_c.clone()).await.unwrap().deleted_ms.is_some());
        let counts = n.counts().await.unwrap();
        assert_eq!((counts.all, counts.unsorted, counts.trash), (1, 1, 1));
        let left: Vec<String> = n
            .collections()
            .await
            .unwrap()
            .into_iter()
            .map(|x| x.id)
            .collect();
        assert_eq!(left, vec![a]);
        n.shutdown().await;
    });
}

// Case: move, pin, delete, restore and purge with lists: empty lists, several ids, the same
// id twice, restoring something that is not deleted, purging something that is not in the
// trash.
// Expected: empty lists are fine and change nothing; several ids are all affected; the trash
// lists the deleted ones (30 days left, kind and title kept, newest deletion first); purging
// a live favorite does not delete it; a purged favorite is NotFound afterwards.
#[test]
fn bulk_operations_and_trash() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let work = n.create_collection("Work".into(), None).await.unwrap();
        let a = note(&n, "alpha").await;
        let b = note(&n, "beta").await;
        let c = note(&n, "gamma").await;
        for call in 0..4 {
            let r = match call {
                0 => n.move_favorites(vec![], Some(work.clone())).await,
                1 => n.delete(vec![]).await,
                2 => n.restore(vec![]).await,
                _ => n.purge(vec![]).await,
            };
            assert_eq!(r, Ok(()), "empty list, call {call}");
        }
        assert_eq!(n.counts().await.unwrap().all, 3);

        n.move_favorites(vec![a.clone(), b.clone(), a.clone()], Some(work.clone()))
            .await
            .unwrap();
        assert_eq!(n.counts().await.unwrap().by_collection.get(&work), Some(&2));
        assert_eq!(n.counts().await.unwrap().unsorted, 1);
        n.set_pinned(c.clone(), true).await.unwrap();
        assert_eq!(n.favorites(query()).await.unwrap()[0].id, c);
        assert!(n.favorites(query()).await.unwrap()[0].pinned);
        n.set_pinned(c.clone(), false).await.unwrap();
        assert!(!n.favorite(c.clone()).await.unwrap().summary.pinned);

        n.restore(vec![a.clone()]).await.unwrap();
        assert_eq!(
            n.counts().await.unwrap().all,
            3,
            "restoring a live one changes nothing"
        );
        assert_eq!(n.purge(vec![a.clone()]).await, Ok(()), "purging a live one");
        assert!(
            n.favorite(a.clone()).await.unwrap().deleted_ms.is_none(),
            "purge only applies to Recently Deleted"
        );

        n.delete(vec![a.clone()]).await.unwrap();
        n.delete(vec![b.clone(), b.clone()]).await.unwrap();
        let t = n.trash().await.unwrap();
        assert_eq!(t.len(), 2);
        for item in &t {
            assert_eq!(item.days_left, 30);
            assert_eq!(item.kind, FfiFavoriteKind::Text);
            assert_eq!(item.byte_size, None);
            assert!(item.deleted_ms > 1_600_000_000_000);
        }
        let titles: Vec<&str> = t.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles, ["beta", "alpha"], "newest deletion first");
        let counts = n.counts().await.unwrap();
        assert_eq!((counts.all, counts.trash), (1, 2));
        assert_eq!(
            n.favorites(query()).await.unwrap().len(),
            1,
            "deleted ones are not listed"
        );

        n.restore(vec![a.clone(), b.clone()]).await.unwrap();
        assert!(n.trash().await.unwrap().is_empty());
        n.delete(vec![a.clone(), b.clone()]).await.unwrap();
        n.purge(vec![a.clone(), b.clone()]).await.unwrap();
        assert!(n.trash().await.unwrap().is_empty());
        assert_eq!(n.counts().await.unwrap().all, 1);
        // Permanently deleted means gone for the app: asking for it is NotFound (as in
        // MockCore), not an empty favorite.
        for id in [&a, &b] {
            assert_eq!(
                n.favorite(id.clone()).await,
                Err(FfiError::NotFound {
                    what: format!("favorite {id}")
                }),
                "a purged favorite must not be returned"
            );
        }
        n.shutdown().await;
    });
}

// Case: file imports: a file with a unicode name into a collection, with an explicit title,
// with a blank title, the same bytes again, an empty file, a directory, a missing path and an
// empty path; then the file calls on a text favorite.
// Expected: the favorite has the file name, size, kind and a local complete file with the
// same bytes; a blank title falls back to the file name; identical bytes give the "already
// saved" hint naming the collection; a directory, a missing path and an empty path are
// SourceMissing and create nothing; an unknown collection is NotFound; a text favorite has
// no file (`ensure_local` → None, `file_path` → None) but can still be flagged "keep
// offline".
#[test]
fn import_file_table() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    let pdf = src.join("价目表 2026.pdf");
    std::fs::write(&pdf, vec![7u8; 4321]).unwrap();
    let empty = src.join("empty.txt");
    std::fs::write(&empty, b"").unwrap();
    let p = |x: &std::path::Path| x.to_string_lossy().into_owned();
    block(async {
        let menus = n.create_collection("菜单".into(), None).await.unwrap();
        let r1 = n
            .import_file(p(&pdf), None, Some(menus.clone()))
            .await
            .unwrap();
        assert_eq!(r1.already_in, None);
        let d = n.favorite(r1.favorite_id.clone()).await.unwrap();
        assert_eq!(d.summary.filename.as_deref(), Some("价目表 2026.pdf"));
        assert_eq!(d.summary.byte_size, Some(4321));
        assert_eq!(d.summary.kind, FfiFavoriteKind::File);
        assert_eq!(d.summary.local_state, FfiLocalState::Local);
        assert_eq!(d.summary.collection_id.as_deref(), Some(menus.as_str()));
        assert_eq!(d.summary.asset_hash.as_ref().map(String::len), Some(64));
        assert_eq!(d.body, None);
        let path = d.file_path.expect("local file");
        assert_eq!(std::fs::read(&path).unwrap(), vec![7u8; 4321]);
        assert_eq!(
            n.file_path(r1.favorite_id.clone()).await.unwrap(),
            Some(path)
        );
        assert_eq!(
            n.ensure_local(r1.favorite_id.clone()).await,
            Ok(FfiLocalState::Local)
        );

        let r2 = n
            .import_file(p(&pdf), Some("My title".into()), None)
            .await
            .unwrap();
        assert_eq!(
            r2.already_in,
            Some(FfiDedupeHint {
                favorite_id: r1.favorite_id.clone(),
                collection_id: Some(menus.clone()),
                collection_name: Some("菜单".into()),
            })
        );
        assert_eq!(
            n.favorite(r2.favorite_id.clone())
                .await
                .unwrap()
                .summary
                .title,
            "My title"
        );
        let r3 = n
            .import_file(p(&pdf), Some("  ".into()), None)
            .await
            .unwrap();
        let t3 = n.favorite(r3.favorite_id).await.unwrap().summary.title;
        assert!(
            t3.contains("价目表 2026"),
            "blank title falls back to the file name: {t3}"
        );

        let r4 = n.import_file(p(&empty), None, None).await.unwrap();
        let d4 = n.favorite(r4.favorite_id).await.unwrap();
        assert_eq!(d4.summary.byte_size, Some(0));
        assert_eq!(d4.summary.local_state, FfiLocalState::Local);

        let before = n.counts().await.unwrap().all;
        for bad in [p(&src), p(&src.join("missing.mov")), String::new()] {
            assert_eq!(
                n.import_file(bad.clone(), None, None).await.err(),
                Some(FfiError::SourceMissing),
                "{bad:?}"
            );
        }
        assert_eq!(n.counts().await.unwrap().all, before);
        let e = n.import_file(p(&pdf), None, Some(unknown_id())).await.err();
        assert!(matches!(e, Some(FfiError::NotFound { .. })), "{e:?}");

        let text = note(&n, "no file here").await;
        assert_eq!(n.ensure_local(text.clone()).await, Ok(FfiLocalState::None));
        assert_eq!(n.file_path(text.clone()).await, Ok(None));
        n.set_keep_offline(text.clone(), true).await.unwrap();
        assert!(n.favorite(text).await.unwrap().keep_offline);
        n.shutdown().await;
    });
}

// Case: thumbnail jobs and thumbnails: three imported files (two images, one PDF), limits 0,
// 1, 2 and 10; a thumbnail is set on one; an empty thumbnail; a thumbnail on a text
// favorite.
// Expected: jobs list own files without a thumbnail, at most `limit`, each with its id,
// kind, an existing file path and the file name; after `set_thumbnail` (which returns a
// 64-hex hash) that favorite is no longer a job and reports the thumbnail with a local path
// holding exactly the bytes given.
#[test]
fn thumbnail_jobs_and_thumbnails() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    let src = tmp.path().join("src");
    std::fs::create_dir_all(&src).unwrap();
    block(async {
        let mut ids = Vec::new();
        for (name, seed) in [("a.png", 1u8), ("b.jpg", 2), ("c.pdf", 3)] {
            let f = src.join(name);
            std::fs::write(&f, vec![seed; 1000]).unwrap();
            ids.push(
                n.import_file(f.to_string_lossy().into(), None, None)
                    .await
                    .unwrap()
                    .favorite_id,
            );
        }
        note(&n, "text favorites never need thumbnails").await;
        assert_eq!(n.thumbnail_jobs(0).await.unwrap().len(), 0);
        assert_eq!(n.thumbnail_jobs(1).await.unwrap().len(), 1);
        assert_eq!(n.thumbnail_jobs(2).await.unwrap().len(), 2);
        let jobs = n.thumbnail_jobs(10).await.unwrap();
        assert_eq!(jobs.len(), 3);
        let mut job_ids: Vec<String> = jobs.iter().map(|j| j.favorite_id.clone()).collect();
        job_ids.sort();
        let mut want = ids.clone();
        want.sort();
        assert_eq!(job_ids, want);
        for j in &jobs {
            assert!(std::path::Path::new(&j.file_path).is_file(), "{j:?}");
            let name = j.filename.as_deref().unwrap();
            assert!(["a.png", "b.jpg", "c.pdf"].contains(&name));
            let want_kind = if name == "c.pdf" {
                FfiFavoriteKind::File
            } else {
                FfiFavoriteKind::Image
            };
            assert_eq!(j.kind, want_kind, "{name}");
        }

        let jpeg = vec![0xff, 0xd8, 0xff, 0xe0, 1, 2, 3, 0xff, 0xd9];
        let hash = n.set_thumbnail(ids[0].clone(), jpeg.clone()).await.unwrap();
        assert_eq!(hash.len(), 64);
        let s = n.favorite(ids[0].clone()).await.unwrap().summary;
        assert!(s.has_thumbnail);
        assert_eq!(
            std::fs::read(s.thumbnail_path.expect("local thumbnail")).unwrap(),
            jpeg
        );
        let left: Vec<String> = n
            .thumbnail_jobs(10)
            .await
            .unwrap()
            .into_iter()
            .map(|j| j.favorite_id)
            .collect();
        assert_eq!(left.len(), 2);
        assert!(!left.contains(&ids[0]));
        n.shutdown().await;
    });
}

// Case: history paging and search: 12 text clips; pages of 5 at offsets 0, 5, 10, 15; limit
// 0; a search word that matches two; an excluded source app given in the settings; history
// switched off.
// Expected: pages of 5, 5, 2, 0 without repeats, newest first; limit 0 → empty; the search
// returns the two matching clips; clips from the excluded app and clips while history is off
// are not recorded (None) and the count does not change.
#[test]
fn history_paging_search_and_policy() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let text = |t: &str, app: Option<&str>| FfiNewClip {
            content: FfiClipInput::Text { text: t.into() },
            source_app: app.map(str::to_string),
        };
        let mut ids = Vec::new();
        for i in 0..12 {
            let body = if i == 3 || i == 7 {
                format!("发票 invoice {i}")
            } else {
                format!("clip {i}")
            };
            ids.push(
                n.record_clip(text(&body, Some("com.apple.Notes")))
                    .await
                    .unwrap()
                    .expect("recorded"),
            );
            // Clips are ordered by copy time in milliseconds: keep the times distinct.
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        let page = |offset, limit| {
            let n = &n;
            async move {
                n.history(String::new(), offset, limit)
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|c| c.id)
                    .collect::<Vec<_>>()
            }
        };
        let (p0, p1, p2, p3) = (
            page(0, 5).await,
            page(5, 5).await,
            page(10, 5).await,
            page(15, 5).await,
        );
        assert_eq!((p0.len(), p1.len(), p2.len(), p3.len()), (5, 5, 2, 0));
        let listed: Vec<String> = [p0, p1, p2].concat();
        let newest_first: Vec<String> = ids.iter().rev().cloned().collect();
        assert_eq!(listed, newest_first);
        assert_eq!(page(0, 0).await.len(), 0);
        assert_eq!(page(0, u32::MAX).await.len(), 12);

        let found = n.history("发票".into(), 0, 50).await.unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|c| c.text.contains("发票")));
        let clip = &found[0];
        assert_eq!(clip.kind, FfiFavoriteKind::Text);
        assert_eq!(clip.source_app.as_deref(), Some("com.apple.Notes"));
        assert!(!clip.pinned && !clip.source_missing);
        assert_eq!(clip.favorited_as, None);
        assert!(clip.copied_ms > 1_600_000_000_000);

        // An empty source app is "no app"; it is recorded.
        let no_app = n
            .record_clip(text("no app", Some("")))
            .await
            .unwrap()
            .unwrap();
        let listed = n.history("no app".into(), 0, 5).await.unwrap();
        assert_eq!(listed[0].id, no_app);
        assert_eq!(listed[0].source_app, None);

        let mut st = n.settings().await.unwrap();
        st.excluded_apps = vec!["com.example.passwords".into()];
        n.update_settings(st.clone()).await.unwrap();
        assert_eq!(
            n.record_clip(text("secret", Some("com.example.passwords")))
                .await,
            Ok(None)
        );
        st.history_enabled = false;
        n.update_settings(st.clone()).await.unwrap();
        assert_eq!(n.record_clip(text("while off", None)).await, Ok(None));
        assert_eq!(n.counts().await.unwrap().history, 13);
        st.history_enabled = true;
        n.update_settings(st).await.unwrap();
        assert!(n
            .record_clip(text("on again", None))
            .await
            .unwrap()
            .is_some());
        assert_eq!(n.counts().await.unwrap().history, 14);

        assert_eq!(n.remove_clips(vec![]).await, Ok(0));
        assert_eq!(
            n.remove_clips(vec![ids[0].clone(), ids[1].clone(), ids[0].clone()])
                .await,
            Ok(2)
        );
        n.set_clip_pinned(ids[2].clone(), true).await.unwrap();
        assert_eq!(n.clear_history().await, Ok(11));
        let left = n.history(String::new(), 0, 50).await.unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].id, ids[2]);
        assert!(left[0].pinned);
        n.set_clip_pinned(ids[2].clone(), false).await.unwrap();
        assert_eq!(n.clear_history().await, Ok(1));
        assert_eq!(n.clear_history().await, Ok(0));
        n.shutdown().await;
    });
}

// Case: settings: read the defaults, write every field with unusual values (0 = forever, 100 MB,
// many excluded apps with unicode, clipboard sharing off, 1-minute and 1440-minute
// clip files), read back; then clip-file minutes out of range (0, 1441, u32::MAX); storage
// report and maintenance on a small library.
// Expected: defaults are history on / 1 day / 500 MB / skip concealed / no excluded apps /
// Always (-1) / check clipboard / not paused / clipboard sharing on / 30 minutes (1 day and
// Always since 1.2.1); what is written is
// read back exactly; clip-file minutes are clamped to 1..=1440 (0 → 1, 1441 and u32::MAX →
// 1440) with the other fields unchanged; the storage
// report counts the imported file's bytes under favorites; maintenance with nothing to clean
// reports all zeros.
#[test]
fn settings_storage_and_maintenance() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        assert_eq!(
            n.settings().await.unwrap(),
            FfiSettings {
                history_enabled: true,
                history_retention_days: 1,
                history_cache_limit_mb: 500,
                skip_concealed: true,
                excluded_apps: vec![],
                phone_auto_download_mb: -1,
                check_clipboard_on_open: true,
                sync_paused: false,
                clipboard_sync: true,
                clip_file_minutes: 30,
                sent_to_clipboard: true,
                desktop_clip_to_clipboard: true,
            }
        );
        let custom = FfiSettings {
            history_enabled: false,
            history_retention_days: 0,
            history_cache_limit_mb: 2048,
            skip_concealed: false,
            excluded_apps: vec!["com.a".into(), "com.例子.密码".into(), "com.c".into()],
            phone_auto_download_mb: 100,
            check_clipboard_on_open: false,
            sync_paused: false,
            clipboard_sync: false,
            clip_file_minutes: 1,
            sent_to_clipboard: false,
            desktop_clip_to_clipboard: false,
        };
        n.update_settings(custom.clone()).await.unwrap();
        assert_eq!(n.settings().await.unwrap(), custom);
        n.update_settings(custom.clone()).await.unwrap();
        assert_eq!(
            n.settings().await.unwrap(),
            custom,
            "writing the same again"
        );
        for (label, minutes, expected) in [
            ("most allowed", 1440, 1440),
            ("zero", 0, 1),
            ("one over", 1441, 1440),
            ("u32::MAX", u32::MAX, 1440),
        ] {
            let mut s = custom.clone();
            s.clip_file_minutes = minutes;
            n.update_settings(s.clone()).await.unwrap();
            s.clip_file_minutes = expected;
            assert_eq!(n.settings().await.unwrap(), s, "{label}");
        }
        n.update_settings(custom.clone()).await.unwrap();

        let f = tmp.path().join("data.bin");
        std::fs::write(&f, vec![1u8; 50_000]).unwrap();
        n.import_file(f.to_string_lossy().into(), None, None)
            .await
            .unwrap();
        let rep = n.storage_report().await.unwrap();
        assert_eq!(rep.favorites_bytes, 50_000);
        assert_eq!(rep.trash_bytes, 0);
        assert_eq!(rep.partial_bytes, 0);
        assert_eq!(rep.history_cache_bytes, 0);
        assert_eq!(rep.history_cache_limit_bytes, 2048 * 1024 * 1024);
        assert!(rep.database_bytes > 0);

        assert_eq!(
            n.run_maintenance().await.unwrap(),
            FfiMaintenanceReport {
                trash_purged: 0,
                clips_removed: 0,
                cache_bytes_freed: 0,
                assets_removed: 0,
                asset_bytes_freed: 0,
                tombstones_collected: 0,
                members_marked_stale: 0,
                bytes_evicted: 0,
            }
        );
        n.shutdown().await;
    });
}

// Case: duplicate suggestions for two notes with the same text (different case and trailing
// space) plus one different note.
// Expected: one group with key "text:…", the two matching ids, and nothing for the third.
#[test]
fn duplicate_text_suggestions() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    block(async {
        let a = note(&n, "Meeting at 10:00 in room 4").await;
        let b = note(&n, "meeting at 10:00 in room 4 ").await;
        note(&n, "something else").await;
        let groups = n.duplicate_suggestions().await.unwrap();
        assert_eq!(groups.len(), 1);
        assert!(groups[0].key.starts_with("text:"), "{}", groups[0].key);
        let mut ids = groups[0].favorite_ids.clone();
        ids.sort();
        let mut want = vec![a, b];
        want.sort();
        assert_eq!(ids, want);
        n.shutdown().await;
    });
}
