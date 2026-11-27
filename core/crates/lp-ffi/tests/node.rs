//! `LocalPocketNode` calls against temporary data directories (real SQLite, real TCP on
//! loopback, insecure test KDF). The node is created outside any runtime, as Swift does; async
//! methods are driven from a separate test runtime.

use lp_ffi::*;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct MemSecrets(Mutex<HashMap<String, Vec<u8>>>);
impl FfiSecretStore for MemSecrets {
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, FfiError> {
        Ok(self.0.lock().unwrap().get(&key).cloned())
    }
    fn set(&self, key: String, value: Vec<u8>) -> Result<(), FfiError> {
        self.0.lock().unwrap().insert(key, value);
        Ok(())
    }
    fn delete(&self, key: String) -> Result<(), FfiError> {
        self.0.lock().unwrap().remove(&key);
        Ok(())
    }
}

#[derive(Default)]
struct Events(Mutex<Vec<FfiEvent>>);
impl FfiEventListener for Events {
    fn on_event(&self, event: FfiEvent) {
        self.0.lock().unwrap().push(event);
    }
}
impl Events {
    fn any(&self, f: impl Fn(&FfiEvent) -> bool) -> bool {
        self.0.lock().unwrap().iter().any(f)
    }
}

fn block<F: Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

fn start(dir: &std::path::Path, name: &str) -> (Arc<LocalPocketNode>, Arc<Events>) {
    let events = Arc::new(Events::default());
    let cfg = FfiNodeConfig {
        data_dir: dir.to_string_lossy().into_owned(),
        device_name: name.into(),
        device_kind: FfiDeviceKind::Mac,
        profile: FfiProfile::Desktop,
        listen_port: None,
        network_allowed: true,
        test_mode: true,
    };
    let node =
        LocalPocketNode::start(cfg, Arc::new(MemSecrets::default()), events.clone()).unwrap();
    (node, events)
}

fn query() -> FfiFavoriteQuery {
    FfiFavoriteQuery {
        text: String::new(),
        collection_id: None,
        unsorted_only: false,
        kind: FfiKindFilter::All,
        offset: 0,
        limit: 200,
    }
}

async fn wait_for<F, Fut>(what: &str, timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + timeout;
    while !f().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

// Case: start a node with data_dir " " (blank).
// Expected: Err(FfiError::Invalid).
#[test]
fn rejects_an_empty_data_dir() {
    let cfg = FfiNodeConfig {
        data_dir: " ".into(),
        device_name: "x".into(),
        device_kind: FfiDeviceKind::Mac,
        profile: FfiProfile::Desktop,
        listen_port: None,
        network_allowed: false,
        test_mode: true,
    };
    let r = LocalPocketNode::start(
        cfg,
        Arc::new(MemSecrets::default()),
        Arc::new(Events::default()),
    );
    assert!(matches!(r, Err(FfiError::Invalid { .. })));
}

// Case: one node runs the whole library API: create, query filters, edit, tags, pin, counts, move,
// delete/restore/purge, collections, file import and thumbnails, settings, then shutdown.
// Expected: name "Studio", 32-char id; blank text Invalid, unknown ids NotFound; 2 favorites
// OnlyHere; filters return the link (unsorted), the note (collection, "ship"), 1 link, none at
// limit 0; tags normalized to ["faq", "support"], pinned first; counts (2, 1, 0); trash shows 30
// days left; purge leaves 1; second import gives a dedupe hint, missing file SourceMissing, 2
// thumbnail jobs then 1; settings read back equal, phase NoGroup; LibraryChanged emitted; calls
// after shutdown fail with FfiError::Closed.
#[test]
fn library_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (n, events) = start(dir.path(), "Studio");
    assert_eq!(n.device_name(), "Studio");
    assert_eq!(n.device_id().len(), 32);
    block(async {
        let work = n.create_collection("Work".into(), None).await.unwrap();
        let note = n
            .create_text(
                FfiFavoriteKind::Text,
                None,
                "Orders ship in 2 days".into(),
                Some(work.clone()),
            )
            .await
            .unwrap();
        let link = n
            .create_text(
                FfiFavoriteKind::Link,
                Some("Pricing".into()),
                "https://x.example".into(),
                None,
            )
            .await
            .unwrap();
        assert!(matches!(
            n.create_text(FfiFavoriteKind::Text, None, "  ".into(), None)
                .await,
            Err(FfiError::Invalid { .. })
        ));
        assert!(matches!(
            n.favorite("00".repeat(16)).await,
            Err(FfiError::NotFound { .. })
        ));
        assert!(matches!(
            n.favorite("nope".into()).await,
            Err(FfiError::NotFound { .. })
        ));

        let all = n.favorites(query()).await.unwrap();
        assert_eq!(all.len(), 2);
        assert!(all
            .iter()
            .all(|f| f.delivery == FfiDeliveryState::OnlyHere && f.origin_is_this_device));
        let unsorted = n
            .favorites(FfiFavoriteQuery {
                unsorted_only: true,
                ..query()
            })
            .await
            .unwrap();
        assert_eq!(
            unsorted.iter().map(|f| f.id.clone()).collect::<Vec<_>>(),
            vec![link.clone()]
        );
        let in_work = n
            .favorites(FfiFavoriteQuery {
                collection_id: Some(work.clone()),
                ..query()
            })
            .await
            .unwrap();
        assert_eq!(in_work[0].id, note);
        let links = n
            .favorites(FfiFavoriteQuery {
                kind: FfiKindFilter::Links,
                ..query()
            })
            .await
            .unwrap();
        assert_eq!(links.len(), 1);
        let found = n
            .favorites(FfiFavoriteQuery {
                text: "ship".into(),
                ..query()
            })
            .await
            .unwrap();
        assert_eq!(found[0].id, note);
        assert!(n
            .favorites(FfiFavoriteQuery {
                limit: 0,
                ..query()
            })
            .await
            .unwrap()
            .is_empty());

        n.update(
            note.clone(),
            Some("Shipping".into()),
            None,
            Some("ask first".into()),
        )
        .await
        .unwrap();
        n.set_tags(note.clone(), vec!["support".into(), "#faq".into()])
            .await
            .unwrap();
        n.set_pinned(link.clone(), true).await.unwrap();
        let d = n.favorite(note.clone()).await.unwrap();
        assert_eq!(d.summary.title, "Shipping");
        assert_eq!(d.notes, "ask first");
        assert_eq!(d.tags, vec!["faq".to_string(), "support".to_string()]);
        assert_eq!(d.body.as_deref(), Some("Orders ship in 2 days"));
        assert_eq!(d.origin_name, "Studio");
        assert_eq!(d.delivery_lines.len(), 1);
        assert_eq!(d.delivery_lines[0].status, FfiDeviceStatus::SavedHere);
        assert!(d.delivery_lines[0].is_this_device);
        assert_eq!(
            n.favorites(query()).await.unwrap()[0].id,
            link,
            "pinned first"
        );

        // Counts
        let c = n.counts().await.unwrap();
        assert_eq!((c.all, c.unsorted, c.trash), (2, 1, 0));
        assert_eq!(c.by_collection.get(&work), Some(&1));

        // Move, delete, trash, restore, purge
        n.move_favorites(vec![note.clone()], None).await.unwrap();
        assert_eq!(n.counts().await.unwrap().unsorted, 2);
        n.delete(vec![note.clone()]).await.unwrap();
        let t = n.trash().await.unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].days_left, 30);
        assert!(n.favorite(note.clone()).await.unwrap().deleted_ms.is_some());
        n.restore(vec![note.clone()]).await.unwrap();
        assert!(n.trash().await.unwrap().is_empty());
        n.delete(vec![note.clone()]).await.unwrap();
        n.purge(vec![note.clone()]).await.unwrap();
        assert!(n.trash().await.unwrap().is_empty());
        assert_eq!(n.counts().await.unwrap().all, 1);

        // Collections
        n.rename_collection(work.clone(), "Office".into())
            .await
            .unwrap();
        let sub = n
            .create_collection("Sub".into(), Some(work.clone()))
            .await
            .unwrap();
        n.set_collection_color(sub.clone(), 3).await.unwrap();
        let cols = n.collections().await.unwrap();
        assert_eq!(
            cols.iter()
                .find(|c| c.id == sub)
                .unwrap()
                .parent_id
                .as_deref(),
            Some(work.as_str())
        );
        assert_eq!(cols.iter().find(|c| c.id == sub).unwrap().color, 3);
        n.delete_collection(work.clone(), false).await.unwrap();
        assert!(n.collections().await.unwrap().is_empty());

        // Files: import, dedupe, thumbnail jobs, thumbnail, file path
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        let pdf = src.join("Price list.pdf");
        std::fs::write(&pdf, vec![7u8; 100_000]).unwrap();
        let r1 = n
            .import_file(pdf.to_string_lossy().into(), None, None)
            .await
            .unwrap();
        assert!(r1.already_in.is_none());
        let r2 = n
            .import_file(pdf.to_string_lossy().into(), Some("Copy".into()), None)
            .await
            .unwrap();
        let hint = r2.already_in.expect("dedupe hint");
        assert_eq!(hint.favorite_id, r1.favorite_id);
        assert_eq!(hint.collection_name, None);
        assert!(matches!(
            n.import_file(src.join("missing.pdf").to_string_lossy().into(), None, None)
                .await,
            Err(FfiError::SourceMissing)
        ));
        let dups = n.duplicate_suggestions().await.unwrap();
        assert_eq!(dups.len(), 1);
        assert!(dups[0].key.starts_with("asset:"));
        let jobs = n.thumbnail_jobs(10).await.unwrap();
        assert_eq!(jobs.len(), 2);
        assert!(jobs
            .iter()
            .all(|j| std::path::Path::new(&j.file_path).is_file()));
        let path = n.file_path(r1.favorite_id.clone()).await.unwrap().unwrap();
        assert_eq!(std::fs::read(&path).unwrap().len(), 100_000);
        assert_eq!(
            n.ensure_local(r1.favorite_id.clone()).await.unwrap(),
            FfiLocalState::Local
        );
        n.set_thumbnail(r1.favorite_id.clone(), vec![0xff, 0xd8, 0xff, 0xd9])
            .await
            .unwrap();
        let s = n.favorite(r1.favorite_id.clone()).await.unwrap().summary;
        assert!(s.has_thumbnail);
        assert!(std::path::Path::new(s.thumbnail_path.as_deref().unwrap()).is_file());
        assert_eq!(s.local_state, FfiLocalState::Local);
        assert_eq!(s.byte_size, Some(100_000));
        assert_eq!(n.thumbnail_jobs(10).await.unwrap().len(), 1);
        n.set_keep_offline(r1.favorite_id.clone(), true)
            .await
            .unwrap();
        assert!(
            n.favorite(r1.favorite_id.clone())
                .await
                .unwrap()
                .keep_offline
        );

        // Settings, storage, maintenance
        let mut st = n.settings().await.unwrap();
        st.history_retention_days = 7;
        st.excluded_apps = vec!["com.example.pw".into()];
        st.sync_paused = true;
        n.update_settings(st.clone()).await.unwrap();
        assert_eq!(n.settings().await.unwrap(), st);
        assert_eq!(n.sync_status().await.unwrap().phase, FfiSyncPhase::NoGroup);
        let rep = n.storage_report().await.unwrap();
        assert!(rep.favorites_bytes >= 100_000);
        assert!(rep.database_bytes > 0);
        n.run_maintenance().await.unwrap();
    });
    assert!(events.any(|e| *e == FfiEvent::LibraryChanged));
    block(n.shutdown());
    assert!(matches!(block(n.counts()), Err(FfiError::Closed)));
}

// Case: record text, repeat text, link, file, name-only file and image clips; read, star, pin,
// remove, clear; then record from an excluded app.
// Expected: the repeat returns None; 5 clips stored as Text{5}, Reference ("Report.pdf"),
// NameOnly, CachedCopy{4}; search "report" finds 1; contents Text, Reference with bookmark,
// Unavailable, File; starring gives a Link and a "Report.pdf" favorite, name-only gives
// SourceMissing; after marking missing the file is Unavailable; pinned clip first, remove 1,
// history 4, clear removes 3 leaving the pinned one; excluded app returns None; HistoryChanged emitted.
#[test]
fn history_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (n, events) = start(dir.path(), "Studio");
    let src = dir.path().join("Report.pdf");
    std::fs::write(&src, b"pdf bytes").unwrap();
    block(async {
        let clip = |content| FfiNewClip {
            content,
            source_app: Some("com.apple.Safari".into()),
        };
        let t = n
            .record_clip(clip(FfiClipInput::Text {
                text: "hello".into(),
            }))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            n.record_clip(clip(FfiClipInput::Text {
                text: "hello".into()
            }))
            .await
            .unwrap(),
            None,
            "repeat"
        );
        let l = n
            .record_clip(clip(FfiClipInput::Link {
                text: "https://a.example".into(),
            }))
            .await
            .unwrap()
            .unwrap();
        let f = n
            .record_clip(clip(FfiClipInput::File {
                path: src.to_string_lossy().into(),
                bookmark: Some(vec![1, 2, 3]),
                name_only: false,
                byte_size: None,
            }))
            .await
            .unwrap()
            .unwrap();
        let no = n
            .record_clip(clip(FfiClipInput::File {
                path: "/nowhere/Secret plan.key".into(),
                bookmark: None,
                name_only: true,
                byte_size: None,
            }))
            .await
            .unwrap()
            .unwrap();
        let img = n
            .record_clip(clip(FfiClipInput::Image {
                bytes: vec![0x89, b'P', b'N', b'G'],
                mime: "image/png".into(),
            }))
            .await
            .unwrap()
            .unwrap();

        let h = n.history(String::new(), 0, 100).await.unwrap();
        assert_eq!(h.len(), 5);
        let by = |id: &str| h.iter().find(|c| c.id == id).unwrap().clone();
        assert_eq!(by(&t).stored_as, FfiStoredAs::Text { bytes: 5 });
        assert_eq!(by(&f).stored_as, FfiStoredAs::Reference);
        assert_eq!(by(&f).text, "Report.pdf");
        assert_eq!(by(&no).stored_as, FfiStoredAs::NameOnly);
        assert!(matches!(
            by(&img).stored_as,
            FfiStoredAs::CachedCopy { bytes: 4 }
        ));
        assert_eq!(n.history("report".into(), 0, 100).await.unwrap().len(), 1);

        assert_eq!(
            n.clip_content(t.clone()).await.unwrap(),
            FfiClipContent::Text {
                text: "hello".into()
            }
        );
        assert_eq!(
            n.clip_content(f.clone()).await.unwrap(),
            FfiClipContent::Reference {
                path: src.to_string_lossy().into(),
                bookmark: Some(vec![1, 2, 3])
            }
        );
        assert_eq!(
            n.clip_content(no.clone()).await.unwrap(),
            FfiClipContent::Unavailable
        );
        assert!(matches!(
            n.clip_content(img.clone()).await.unwrap(),
            FfiClipContent::File { .. }
        ));

        // Star: text, file via a resolved path, image from the cache, missing file.
        let s1 = n.favorite_from_history(l.clone(), None).await.unwrap();
        assert_eq!(
            n.favorite(s1.favorite_id.clone())
                .await
                .unwrap()
                .summary
                .kind,
            FfiFavoriteKind::Link
        );
        let s2 = n
            .favorite_from_history(f.clone(), Some(src.to_string_lossy().into()))
            .await
            .unwrap();
        assert_eq!(
            n.favorite(s2.favorite_id)
                .await
                .unwrap()
                .summary
                .filename
                .as_deref(),
            Some("Report.pdf")
        );
        n.favorite_from_history(img.clone(), None).await.unwrap();
        assert!(matches!(
            n.favorite_from_history(no.clone(), None).await,
            Err(FfiError::SourceMissing)
        ));
        assert!(n
            .history(String::new(), 0, 100)
            .await
            .unwrap()
            .iter()
            .find(|c| c.id == l)
            .unwrap()
            .favorited_as
            .is_some());

        n.mark_clip_source_missing(f.clone(), true).await.unwrap();
        assert_eq!(
            n.clip_content(f.clone()).await.unwrap(),
            FfiClipContent::Unavailable
        );

        n.set_clip_pinned(t.clone(), true).await.unwrap();
        assert_eq!(n.history(String::new(), 0, 100).await.unwrap()[0].id, t);
        assert_eq!(n.remove_clips(vec![l.clone()]).await.unwrap(), 1);
        assert_eq!(n.counts().await.unwrap().history, 4);
        assert_eq!(n.clear_history().await.unwrap(), 3);
        assert_eq!(
            n.history(String::new(), 0, 100).await.unwrap().len(),
            1,
            "pinned clip stays"
        );

        // Excluded app / history off
        let mut st = n.settings().await.unwrap();
        st.excluded_apps = vec!["com.example.pw".into()];
        n.update_settings(st.clone()).await.unwrap();
        let excluded = FfiNewClip {
            content: FfiClipInput::Text { text: "pw".into() },
            source_app: Some("com.example.pw".into()),
        };
        assert_eq!(n.record_clip(excluded).await.unwrap(), None);
        n.shutdown().await;
    });
    assert!(events.any(|e| *e == FfiEvent::HistoryChanged));
}

// Case: A creates a group and advertises; B tries wrong passwords, a wrong device code, then joins
// as A's device; A writes a note; A removes B and changes the password.
// Expected: short password Invalid; TXT has v, k, n, c, g with k "mac"; wrong passwords give
// attempts_left 4 then 3 and A gets JoinAttemptFailed; bad code WrongDeviceCode; 9-char code
// joins B as person "Wen", not a team, admitter "Studio Mac", static peer 127.0.0.1:port; the note
// arrives with ItemArrived from "Studio Mac" and A shows Synced, B UpToDate as "Laptop"; 2 members,
// 1 online peer; B gets RemovedFromGroup and removed = true; a password change is recommended
// until it is changed.
#[test]
fn two_nodes_join_sync_and_remove() {
    let (da, db) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (a, ea) = start(da.path(), "Studio Mac");
    let (b, eb) = start(db.path(), "Laptop");
    block(async {
        assert!(matches!(
            a.create_group("short".into(), None).await,
            Err(FfiError::Invalid { .. })
        ));
        a.create_group("correct horse battery".into(), Some("Wen".into()))
            .await
            .unwrap();
        a.set_network_allowed(true).await;
        let info = a.discovery_info().expect("advertised");
        assert_eq!(info.service_type, "_localpocket._tcp");
        for k in ["v", "k", "n", "c", "g"] {
            assert!(info.txt.contains_key(k), "TXT {k}");
        }
        assert_eq!(info.txt["k"], "mac");

        let wrong = b
            .join(
                "127.0.0.1".into(),
                info.port,
                "wrong password!!".into(),
                FfiJoinAs::NewPerson { name: None },
            )
            .await;
        assert_eq!(
            wrong.unwrap_err(),
            FfiError::WrongPassword {
                attempts_left: Some(4)
            }
        );
        let wrong = b
            .join(
                "127.0.0.1".into(),
                info.port,
                "wrong password!!".into(),
                FfiJoinAs::NewPerson { name: None },
            )
            .await;
        assert_eq!(
            wrong.unwrap_err(),
            FfiError::WrongPassword {
                attempts_left: Some(3)
            }
        );
        wait_for("join failure event", Duration::from_secs(5), || async {
            ea.any(|e| matches!(e, FfiEvent::JoinAttemptFailed { .. }))
        })
        .await;
        // A code the Mac did not issue is refused; the one it shows makes B the same person.
        let bad = b
            .join(
                "127.0.0.1".into(),
                info.port,
                "correct horse battery".into(),
                FfiJoinAs::MyDevice {
                    code: "ZZZZ-ZZZZ".into(),
                },
            )
            .await;
        assert_eq!(bad.unwrap_err(), FfiError::WrongDeviceCode);
        let code = a.new_device_code().unwrap();
        assert_eq!(code.len(), 9);
        let j = b
            .join(
                "127.0.0.1".into(),
                info.port,
                "correct horse battery".into(),
                FfiJoinAs::MyDevice { code },
            )
            .await
            .unwrap();
        let g = b.group_state().await.unwrap();
        assert_eq!(g.my_person_name.as_deref(), Some("Wen"));
        assert!(!g.is_team);
        assert_eq!(j.admitter_name, "Studio Mac");
        assert_eq!(
            b.static_peers().unwrap(),
            vec![format!("127.0.0.1:{}", info.port)]
        );

        let id = a
            .create_text(FfiFavoriteKind::Text, None, "Hello from A".into(), None)
            .await
            .unwrap();
        wait_for("note on B", Duration::from_secs(5), || async {
            b.favorite(id.clone()).await.is_ok()
        })
        .await;
        wait_for("ItemArrived on B", Duration::from_secs(5), || async {
            eb.any(|e| matches!(e, FfiEvent::ItemArrived { from_name, .. } if from_name == "Studio Mac"))
        })
        .await;
        wait_for("delivered", Duration::from_secs(5), || async {
            a.favorites(query()).await.unwrap()[0].delivery == FfiDeliveryState::Synced
        })
        .await;
        let d = a.favorite(id.clone()).await.unwrap();
        assert_eq!(d.delivery_lines.len(), 2);
        assert_eq!(d.delivery_lines[1].status, FfiDeviceStatus::UpToDate);
        assert_eq!(d.delivery_lines[1].name, "Laptop");

        let g = a.group_state().await.unwrap();
        assert!(g.in_group);
        assert_eq!(g.members.len(), 2);
        assert!(a.reveal_password().await.unwrap().is_some());
        assert_eq!(a.sync_status().await.unwrap().online_peers, 1);

        let b_id = b.device_id();
        a.remove_member(b_id).await.unwrap();
        wait_for("RemovedFromGroup on B", Duration::from_secs(5), || async {
            eb.any(|e| *e == FfiEvent::RemovedFromGroup)
        })
        .await;
        assert!(b.group_state().await.unwrap().removed);
        assert!(a.group_state().await.unwrap().password_change_recommended);
        a.change_password("another long password".into())
            .await
            .unwrap();
        assert!(!a.group_state().await.unwrap().password_change_recommended);
        a.shutdown().await;
        b.shutdown().await;
    });
}
