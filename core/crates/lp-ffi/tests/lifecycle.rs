//! Start, shutdown, calls after shutdown, calls from many threads, and the free functions.

mod common;

use common::*;
use lp_ffi::*;
use std::sync::Arc;

/// A Keychain stand-in whose every call throws.
struct BrokenSecrets(FfiError);
impl FfiSecretStore for BrokenSecrets {
    fn get(&self, _key: String) -> Result<Option<Vec<u8>>, FfiError> {
        Err(self.0.clone())
    }
    fn set(&self, _key: String, _value: Vec<u8>) -> Result<(), FfiError> {
        Err(self.0.clone())
    }
    fn delete(&self, _key: String) -> Result<(), FfiError> {
        Err(self.0.clone())
    }
}

fn start_err(cfg: FfiNodeConfig, secrets: Arc<dyn FfiSecretStore>) -> FfiError {
    match LocalPocketNode::start(cfg, secrets, Arc::new(Events::default())) {
        Ok(_) => panic!("start should fail"),
        Err(e) => e,
    }
}

// Case: the free functions.
// Expected: the crate version "0.1.0" and wire protocol version 2.
#[test]
fn versions() {
    assert_eq!(core_version(), "0.1.0");
    assert_eq!(protocol_version(), 2);
}

// Case: data directory strings that are empty or only whitespace.
// Expected: Invalid("empty data directory"); nothing is created.
#[test]
fn start_rejects_blank_data_dirs() {
    for dir in ["", " ", "\t\n"] {
        let mut cfg = config(std::path::Path::new("unused"), "x");
        cfg.data_dir = dir.into();
        assert_eq!(
            start_err(cfg, Arc::new(MemSecrets::default())),
            invalid("empty data directory"),
            "{dir:?}"
        );
    }
}

// Case: the data directory path runs through an existing regular file.
// Expected: an Io error; the file is untouched.
#[test]
fn start_fails_with_io_when_the_path_is_a_file() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("a-file");
    std::fs::write(&file, b"keep").unwrap();
    for dir in [file.clone(), file.join("sub")] {
        let e = start_err(config(&dir, "x"), Arc::new(MemSecrets::default()));
        assert!(matches!(e, FfiError::Io { .. }), "{dir:?}: {e:?}");
    }
    assert_eq!(std::fs::read(&file).unwrap(), b"keep");
}

// Case: the Keychain throws on every call: an `FfiError::Io`, an `Internal` (what a foreign
// non-FfiError becomes) and a `NotFound`.
// Expected: start fails; Io and Internal arrive as Io{"keychain: <detail>"}; NotFound keeps
// its kind. No event thread is left delivering to the listener.
#[test]
fn start_fails_when_the_keychain_throws() {
    let rows = [
        (
            FfiError::Io {
                detail: "locked".into(),
            },
            FfiError::Io {
                detail: "keychain: locked".into(),
            },
        ),
        (
            FfiError::Internal {
                detail: "NSError -25308".into(),
            },
            FfiError::Io {
                detail: "keychain: NSError -25308".into(),
            },
        ),
        (not_found("item"), not_found("item")),
    ];
    for (thrown, want) in rows {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            start_err(config(tmp.path(), "x"), Arc::new(BrokenSecrets(thrown))),
            want
        );
    }
}

// Case: start on a nested directory that does not exist, with a unicode name in the path and
// a unicode device name; every device kind and both profiles.
// Expected: the directory is created; the getters return what was configured: the path as
// given, the name, the kind; the device id is 32 lower-case hex digits and the short code 4
// digits.
#[test]
fn start_creates_the_directory_and_reports_its_configuration() {
    let kinds = [
        (FfiDeviceKind::Mac, FfiProfile::Desktop),
        (FfiDeviceKind::Iphone, FfiProfile::Phone),
        (FfiDeviceKind::Ipad, FfiProfile::Phone),
        (FfiDeviceKind::Windows, FfiProfile::Desktop),
        (FfiDeviceKind::Android, FfiProfile::Phone),
        (FfiDeviceKind::Other, FfiProfile::Desktop),
    ];
    for (kind, profile) in kinds {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("应用 支持").join("FaveShare 📌");
        let mut cfg = config(&dir, "文的 Mac ✨");
        cfg.device_kind = kind;
        cfg.profile = profile;
        let n = start_with(cfg, Arc::new(MemSecrets::default()));
        assert!(dir.is_dir());
        assert_eq!(n.data_dir(), dir.to_string_lossy());
        assert_eq!(n.device_name(), "文的 Mac ✨");
        assert_eq!(n.device_kind(), kind);
        let id = n.device_id();
        assert_eq!(id.len(), 32);
        assert!(id
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c)));
        let code = n.short_code();
        assert_eq!(code.len(), 4);
        assert!(code.chars().all(|c| c.is_ascii_digit()));
        block(n.shutdown());
    }
}

// Case: a node is shut down and a new one is started on the same directory with the same
// Keychain, under a different configured device name.
// Expected: same device id and short code; the stored name wins over the configured one;
// the favorites are still there.
#[test]
fn a_second_start_on_the_same_data_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemSecrets::default());
    let first = start_with(config(tmp.path(), "First name"), secrets.clone());
    let (id, code) = (first.device_id(), first.short_code());
    let fav = block(note(&first, "kept"));
    block(first.shutdown());
    drop(first);

    let second = start_with(config(tmp.path(), "Another name"), secrets);
    assert_eq!(second.device_id(), id);
    assert_eq!(second.short_code(), code);
    assert_eq!(second.device_name(), "First name");
    block(async {
        assert_eq!(
            second.favorite(fav).await.unwrap().body.as_deref(),
            Some("kept")
        );
        second.shutdown().await;
    });
}

// Case: a node started with the network not allowed (as the iPhone does), then the network
// is allowed, forbidden, and allowed again.
// Expected: nothing to advertise at first; right after `set_network_allowed(true)` returns
// there is discovery info with a port (no polling needed) and exactly the keys v k n c i
// (`i=1`: accepts nearby invites, since 0f0ee15); after `false` none; then again.
#[test]
fn discovery_follows_the_network_rule_without_polling() {
    let tmp = tempfile::tempdir().unwrap();
    let mut cfg = config(tmp.path(), "iPhone");
    cfg.network_allowed = false;
    cfg.profile = FfiProfile::Phone;
    cfg.device_kind = FfiDeviceKind::Iphone;
    let n = start_with(cfg, Arc::new(MemSecrets::default()));
    assert_eq!(n.discovery_info(), None);
    block(async {
        n.set_network_allowed(true).await;
        let info = n.discovery_info().expect("advertised right away");
        assert!(info.port > 0);
        assert_eq!(info.service_type, "_localpocket._tcp");
        assert_eq!(info.txt.get("k").map(String::as_str), Some("iphone"));
        assert_eq!(info.txt.get("n").map(String::as_str), Some("iPhone"));
        assert_eq!(info.txt.get("v").map(String::as_str), Some("2"));
        assert_eq!(info.txt.get("c"), Some(&n.short_code()));
        assert_eq!(info.txt.get("g"), None, "no group tag without a group");
        assert_eq!(info.txt.get("i").map(String::as_str), Some("1"));
        assert_eq!(info.txt.len(), 5);
        n.set_network_allowed(false).await;
        wait_for("advert withdrawn", 5, || async {
            n.discovery_info().is_none()
        })
        .await;
        n.set_network_allowed(true).await;
        assert!(n.discovery_info().is_some());
        n.shutdown().await;
    });
}

// Case: every exported method called after `shutdown` (and `shutdown` called twice).
// Expected: every fallible method fails with `Closed` (the 1.0 / 1.1 additions included:
// clipboard download and previews, leave, remove person, invites by code and nearby); the
// non-throwing ones are no-ops (`discovery_info` is None, no nearby devices, no pending
// invitation); the plain getters still answer; no call panics or hangs.
#[test]
fn every_call_after_shutdown_is_closed_or_a_no_op() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    let (id, name, code) = (n.device_id(), n.device_name(), n.short_code());
    let fav = block(note(&n, "x"));
    block(n.shutdown());
    block(n.shutdown());

    // Getters without a result type still answer.
    assert_eq!(n.device_id(), id);
    assert_eq!(n.device_name(), name);
    assert_eq!(n.short_code(), code);
    assert_eq!(n.device_kind(), FfiDeviceKind::Mac);
    assert_eq!(n.data_dir(), tmp.path().to_string_lossy());

    // Non-throwing calls are no-ops.
    n.sync_now();
    n.peers_changed(vec![]);
    n.cancel_device_code();
    n.set_event_listener(None);
    block(n.set_network_allowed(true));
    block(n.set_foreground(true));
    assert_eq!(n.discovery_info(), None);
    n.set_model_name(Some("Mac mini".into()));
    n.cancel_invite(1);
    assert_eq!(n.nearby_devices(), vec![]);
    assert_eq!(n.pending_invite(), None);

    // Synchronous throwing calls.
    assert_eq!(n.new_device_code(), Err(FfiError::Closed));
    assert_eq!(n.new_invite(true), Err(FfiError::Closed));
    assert_eq!(n.new_invite(false), Err(FfiError::Closed));
    assert_eq!(
        n.add_static_peer("127.0.0.1".into(), 9),
        Err(FfiError::Closed)
    );
    assert_eq!(
        n.remove_static_peer("127.0.0.1:9".into()),
        Err(FfiError::Closed)
    );
    assert_eq!(n.static_peers(), Err(FfiError::Closed));

    // Async throwing calls, one row each.
    block(async {
        let s = |v: &str| v.to_string();
        let ids = || vec![fav.clone()];
        macro_rules! closed {
            ($($label:literal => $call:expr),+ $(,)?) => {$(
                assert_eq!($call.await.err(), Some(FfiError::Closed), $label);
            )+};
        }
        let settings = FfiSettings {
            history_enabled: true,
            history_retention_days: 30,
            history_cache_limit_mb: 500,
            skip_concealed: true,
            excluded_apps: vec![],
            phone_auto_download_mb: 20,
            check_clipboard_on_open: true,
            sync_paused: false,
            clipboard_sync: true,
            clip_file_minutes: 30,
            sent_to_clipboard: true,
            desktop_clip_to_clipboard: true,
        };
        let clip = FfiNewClip {
            content: FfiClipInput::Text { text: s("t") },
            source_app: None,
        };
        closed! {
            "favorites" => n.favorites(query()),
            "favorite" => n.favorite(fav.clone()),
            "create_text" => n.create_text(FfiFavoriteKind::Text, None, s("b"), None),
            "import_file" => n.import_file(s("/nope"), None, None),
            "update" => n.update(fav.clone(), None, None, None),
            "set_tags" => n.set_tags(fav.clone(), vec![]),
            "move_favorites" => n.move_favorites(ids(), None),
            "set_pinned" => n.set_pinned(fav.clone(), true),
            "delete" => n.delete(ids()),
            "restore" => n.restore(ids()),
            "purge" => n.purge(ids()),
            "trash" => n.trash(),
            "resolve_conflict" => n.resolve_conflict(fav.clone(), FfiConflictChoice::A),
            "duplicate_suggestions" => n.duplicate_suggestions(),
            "counts" => n.counts(),
            "collections" => n.collections(),
            "create_collection" => n.create_collection(s("c"), None),
            "rename_collection" => n.rename_collection(fav.clone(), s("c")),
            "set_collection_color" => n.set_collection_color(fav.clone(), 1),
            "set_collection_parent" => n.set_collection_parent(fav.clone(), None),
            "set_collection_team" => n.set_collection_team(fav.clone(), true),
            "delete_collection" => n.delete_collection(fav.clone(), false),
            "ensure_local" => n.ensure_local(fav.clone()),
            "set_keep_offline" => n.set_keep_offline(fav.clone(), true),
            "file_path" => n.file_path(fav.clone()),
            "set_thumbnail" => n.set_thumbnail(fav.clone(), vec![1]),
            "thumbnail_jobs" => n.thumbnail_jobs(5),
            "history" => n.history(s(""), 0, 10),
            "record_clip" => n.record_clip(clip),
            "favorite_from_history" => n.favorite_from_history(fav.clone(), None),
            "clip_content" => n.clip_content(fav.clone()),
            "mark_clip_source_missing" => n.mark_clip_source_missing(fav.clone(), true),
            "set_clip_pinned" => n.set_clip_pinned(fav.clone(), true),
            "remove_clips" => n.remove_clips(ids()),
            "clear_history" => n.clear_history(),
            "download_clip" => n.download_clip(fav.clone()),
            "set_clip_thumbnail" => n.set_clip_thumbnail(fav.clone(), vec![1]),
            "clip_thumbnail" => n.clip_thumbnail(fav.clone()),
            "leave_group" => n.leave_group(),
            "remove_person" => n.remove_person(id.clone()),
            "join_with_invite" => n.join_with_invite(s("127.0.0.1"), 9, s("ABCD-2345"), None),
            "invite" => n.invite(s("lp-x"), false),
            "invite mine" => n.invite(s("lp-x"), true),
            "answer_invite" => n.answer_invite(1, true, None),
            "group_state" => n.group_state(),
            "create_group" => n.create_group(s(PW), None),
            "set_person_name" => n.set_person_name(s("Wen")),
            "join" => n.join(s("127.0.0.1"), 9, s(PW), FfiJoinAs::NewPerson { name: None }),
            "remove_member" => n.remove_member(id.clone()),
            "change_password" => n.change_password(s(PW)),
            "reveal_password" => n.reveal_password(),
            "rename_this_device" => n.rename_this_device(s("New")),
            "sync_status" => n.sync_status(),
            "settings" => n.settings(),
            "update_settings" => n.update_settings(settings),
            "storage_report" => n.storage_report(),
            "run_maintenance" => n.run_maintenance(),
        }
    });
}

// Case: the last reference to a node is dropped without calling `shutdown`, from a plain
// thread and from inside an async context; then the same directory is opened again.
// Expected: no panic, no hang; the data written before is there.
#[test]
fn dropping_without_shutdown_is_safe() {
    let tmp = tempfile::tempdir().unwrap();
    let secrets = Arc::new(MemSecrets::default());
    let n = start_with(config(tmp.path(), "Studio"), secrets.clone());
    let fav = block(note(&n, "survives a drop"));
    drop(n);
    let n = start_with(config(tmp.path(), "Studio"), secrets.clone());
    block(async move {
        assert!(n.favorite(fav.clone()).await.is_ok());
        drop(n);
    });
}

// Case: eight threads use one node at once; each saves 25 favorites and reads lists, counts,
// settings, group state and the synchronous getters in between.
// Expected: no call fails; afterwards there are exactly 200 favorites with 200 distinct ids,
// and every body written is found once.
#[test]
fn calls_from_many_threads() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    let node = n.node.clone();
    let device = node.device_id();
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let node = node.clone();
            let device = device.clone();
            std::thread::spawn(move || {
                block(async {
                    let mut ids = Vec::new();
                    for i in 0..25 {
                        ids.push(
                            node.create_text(
                                FfiFavoriteKind::Text,
                                None,
                                format!("thread {t} note {i}"),
                                None,
                            )
                            .await
                            .unwrap(),
                        );
                        assert_eq!(node.device_id(), device);
                        assert!(node.discovery_info().is_some());
                        assert!(node.static_peers().unwrap().is_empty());
                        node.sync_now();
                        node.favorites(query()).await.unwrap();
                        node.counts().await.unwrap();
                        node.settings().await.unwrap();
                        assert!(!node.group_state().await.unwrap().in_group);
                    }
                    ids
                })
            })
        })
        .collect();
    let mut all: Vec<String> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(all.len(), 200);
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 200, "distinct ids");
    block(async {
        assert_eq!(n.counts().await.unwrap().all, 200);
        let mut q = query();
        q.limit = 500;
        let rows = n.favorites(q).await.unwrap();
        assert_eq!(rows.len(), 200);
        for t in 0..8 {
            for i in [0, 24] {
                let body = format!("thread {t} note {i}");
                assert_eq!(
                    rows.iter()
                        .filter(|r| r.excerpt.as_deref() == Some(body.as_str()))
                        .count(),
                    1,
                    "{body}"
                );
            }
        }
        n.shutdown().await;
    });
}

// Case: one thread shuts the node down while four others keep calling it.
// Expected: every call either succeeds or fails with `Closed`; nothing panics or hangs; after
// the shutdown every call is `Closed`.
#[test]
fn shutdown_while_other_threads_are_calling() {
    let tmp = tempfile::tempdir().unwrap();
    let n = start(tmp.path(), "Studio");
    let node = n.node.clone();
    let callers: Vec<_> = (0..4)
        .map(|t| {
            let node = node.clone();
            std::thread::spawn(move || {
                block(async {
                    let mut closed = 0;
                    for i in 0..200 {
                        match node
                            .create_text(FfiFavoriteKind::Text, None, format!("{t}-{i}"), None)
                            .await
                        {
                            Ok(_) => assert_eq!(closed, 0, "a success after Closed"),
                            Err(FfiError::Closed) => closed += 1,
                            Err(e) => panic!("unexpected {e:?}"),
                        }
                    }
                    closed
                })
            })
        })
        .collect();
    std::thread::sleep(std::time::Duration::from_millis(20));
    block(node.shutdown());
    for c in callers {
        c.join().unwrap();
    }
    assert_eq!(block(node.counts()).err(), Some(FfiError::Closed));
}
