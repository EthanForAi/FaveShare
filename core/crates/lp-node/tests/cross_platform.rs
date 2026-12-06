//! Cross-platform groups at the core level: real nodes over loopback TCP (real Noise/SPAKE2,
//! real SQLite) configured as the four platforms would start them — Mac (desktop profile),
//! iPhone (phone profile), Android (phone profile, `DeviceKind::Android`) and Windows (desktop
//! profile, `DeviceKind::Windows`), per docs/architecture-android-windows.md D10/D11.
//! Ids (XP-…) match docs/test-plan-cross-platform.md.

mod common;

use common::*;
use lp_model::{CoreError, DeviceKind, FavoriteKind, PROTOCOL_VERSION};
use lp_node::{JoinChoice, Profile};
use lp_store::{ImportOptions, LocalState};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

/// Profile each platform's app passes to the core (D11).
fn profile_of(kind: DeviceKind) -> Profile {
    match kind {
        DeviceKind::Iphone | DeviceKind::Ipad | DeviceKind::Android => Profile::Phone,
        _ => Profile::Desktop,
    }
}

/// Start a node as the given platform's app would.
async fn start_kind(name: &str, dir: &Path, kind: DeviceKind) -> Dev {
    let profile = profile_of(kind);
    let secrets = Arc::new(lp_node::MemorySecretStore::new());
    let events = Arc::new(Recorder::default());
    let mut cfg = node_config(
        name,
        dir,
        profile,
        tuning(),
        secrets.clone(),
        events.clone(),
    );
    cfg.device_kind = kind;
    let node = lp_node::Node::start(cfg).await.expect("node starts");
    let d = Dev {
        name: name.into(),
        dir: dir.to_path_buf(),
        secrets,
        events,
        node,
        profile,
        tuning: tuning(),
    };
    d.port().await;
    d
}

/// Same data directory gone, secret store kept (iOS Keychain / Android Keystore files in
/// noBackupFilesDir surviving an "uninstall" that kept app data / Windows DPAPI files).
async fn reinstall_kind(d: &mut Dev, dir: &Path, kind: DeviceKind) {
    d.node.shutdown().await;
    let mut cfg = node_config(
        &d.name,
        dir,
        d.profile,
        tuning(),
        d.secrets.clone(),
        d.events.clone(),
    );
    cfg.device_kind = kind;
    d.dir = dir.to_path_buf();
    d.node = lp_node::Node::start(cfg).await.expect("node restarts");
    d.port().await;
}

fn txt(d: &Dev, key: &str) -> Option<String> {
    d.node
        .discovery_info()?
        .txt
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

/// Kind of `other` as `d`'s membership view reports it.
fn kind_seen(d: &Dev, other: &Dev) -> Option<DeviceKind> {
    d.node
        .group_state()
        .unwrap()
        .members
        .iter()
        .find(|m| m.device == other.node.device_id())
        .map(|m| m.kind)
}

fn body(d: &Dev, id: &lp_model::RecordId) -> Option<String> {
    d.node.store().favorite(id).ok().and_then(|f| f.body)
}

const KINDS: [(DeviceKind, &str); 4] = [
    (DeviceKind::Mac, "mac"),
    (DeviceKind::Iphone, "iphone"),
    (DeviceKind::Android, "android"),
    (DeviceKind::Windows, "windows"),
];

// XP-PAIR-001…016 (core part): "Add my device" invite code for every ordered pair of the four
// platforms (creator × joiner, including same-platform pairs).
// Case: for each of the 16 (creator, joiner) kinds, the creator makes a group, issues an
// "Add my device" invite code, the joiner joins with it; each side then writes a note.
// Expected: join returns admitter_name == creator's name and 2 members; both sides see the other
// with the exact DeviceKind; both share one person; each note reaches the other side within 10 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invite_code_join_every_ordered_platform_pair() {
    for (ck, cn) in KINDS {
        for (jk, jn) in KINDS {
            let root = tmp();
            let c = start_kind(&format!("creator-{cn}"), &root.path().join("c"), ck).await;
            let j = start_kind(&format!("joiner-{jn}"), &root.path().join("j"), jk).await;
            c.node.create_group(PW).await.unwrap();
            let code = c.node.new_invite(true).unwrap().code;
            let res = j
                .node
                .join_with_invite(&c.addr().await, &code, None)
                .await
                .unwrap_or_else(|e| panic!("{cn} → {jn}: join failed: {e:?}"));
            assert_eq!(res.admitter_name, format!("creator-{cn}"), "{cn} → {jn}");
            assert_eq!(res.members.len(), 2, "{cn} → {jn}");
            assert_eq!(kind_seen(&c, &j), Some(jk), "{cn} sees {jn}'s kind");
            assert_eq!(kind_seen(&j, &c), Some(ck), "{jn} sees {cn}'s kind");
            assert_eq!(
                c.node.group_state().unwrap().my_person,
                j.node.group_state().unwrap().my_person,
                "{cn} → {jn}: one person"
            );
            let n1 = c.note(&format!("from {cn}"));
            let n2 = j.note(&format!("from {jn}"));
            wait_until(10, "notes cross", || j.has(&n1) && c.has(&n2)).await;
            c.node.shutdown().await;
            j.node.shutdown().await;
        }
    }
}

// XP-PAIR-020…023: password join ("I'm new to this team") of Android and Windows into a team
// founded on a Mac and on an iPhone; wrong password first.
// Case: founder (Mac, then iPhone) creates a team "Anna"; Android tries a wrong password, then
// joins as new person "Ben"; Windows joins as new person "Cleo".
// Expected: wrong password → CoreError::WrongPassword and the founder's join_failures == 1,
// Android not in a group; then 3 members on every node with kinds {founder, Android, Windows};
// three distinct persons; person names "Ben"/"Cleo" visible on the founder.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn password_join_new_people_android_windows_into_apple_team() {
    for (fk, fname) in [
        (DeviceKind::Mac, "Anna's Mac"),
        (DeviceKind::Iphone, "Anna's iPhone"),
    ] {
        let root = tmp();
        let f = start_kind(fname, &root.path().join("f"), fk).await;
        let and = start_kind("Pixel 9", &root.path().join("a"), DeviceKind::Android).await;
        let win = start_kind("DESKTOP-7Q2", &root.path().join("w"), DeviceKind::Windows).await;
        f.node.create_team(PW, Some("Anna")).await.unwrap();
        let addr = f.addr().await;
        let err = and.node.join(&addr, "not the password").await.unwrap_err();
        assert_eq!(err, CoreError::WrongPassword);
        wait_until(5, "failure counted", || {
            f.node.group_state().unwrap().join_failures == 1
        })
        .await;
        assert!(!and.in_group());
        and.node
            .join_as(
                &addr,
                PW,
                JoinChoice::NewPerson {
                    name: Some("Ben".into()),
                },
            )
            .await
            .unwrap();
        win.node
            .join_as(
                &addr,
                PW,
                JoinChoice::NewPerson {
                    name: Some("Cleo".into()),
                },
            )
            .await
            .unwrap();
        wait_until(10, "everyone sees three devices", || {
            [&f, &and, &win]
                .iter()
                .all(|d| d.node.group_state().unwrap().members.len() == 3)
        })
        .await;
        for d in [&f, &and, &win] {
            assert_eq!(kind_seen(d, &f), Some(fk));
            assert_eq!(kind_seen(d, &and), Some(DeviceKind::Android));
            assert_eq!(kind_seen(d, &win), Some(DeviceKind::Windows));
        }
        let persons: std::collections::HashSet<_> = [&f, &and, &win]
            .iter()
            .map(|d| d.node.group_state().unwrap().my_person)
            .collect();
        assert_eq!(persons.len(), 3);
        // A new person names itself after the join; the name reaches the founder by sync.
        let pn = |dev: &Dev| {
            f.node
                .group_state()
                .unwrap()
                .members
                .iter()
                .find(|m| m.device == dev.node.device_id())
                .unwrap()
                .person_name
                .clone()
        };
        wait_until(10, "names reach the founder", || {
            pn(&and).as_deref() == Some("Ben") && pn(&win).as_deref() == Some("Cleo")
        })
        .await;
        for d in [&f, &and, &win] {
            d.node.shutdown().await;
        }
    }
}

// XP-DISC-001: discovery TXT of Android and Windows nodes (no wire change, D10).
// Case: an Android node (model "Pixel 9" reported) and a Windows node in one group.
// Expected: TXT v == PROTOCOL_VERSION, k == "android"/"windows", n == generic "Android" /
// "Windows PC" (model "Pixel 9" does not start with the kind name, so it is not used, and the
// device name never appears), i == "1", g present on both and equal.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discovery_txt_for_android_and_windows_members() {
    let root = tmp();
    let win = start_kind(
        "Wen's gaming PC",
        &root.path().join("w"),
        DeviceKind::Windows,
    )
    .await;
    let and = start_kind("Wen's Pixel", &root.path().join("a"), DeviceKind::Android).await;
    and.node.set_model_name(Some("Pixel 9".into()));
    win.node.create_group(PW).await.unwrap();
    and.join_mine(&win, PW).await.unwrap();
    assert_eq!(txt(&and, "v"), Some(PROTOCOL_VERSION.to_string()));
    assert_eq!(txt(&win, "v"), Some(PROTOCOL_VERSION.to_string()));
    assert_eq!(txt(&and, "k").as_deref(), Some("android"));
    assert_eq!(txt(&win, "k").as_deref(), Some("windows"));
    assert_eq!(txt(&and, "n").as_deref(), Some("Android"));
    assert_eq!(txt(&win, "n").as_deref(), Some("Windows PC"));
    assert_eq!(txt(&and, "i").as_deref(), Some("1"));
    let all = and.node.discovery_info().unwrap().txt;
    assert!(
        all.iter().all(|(_, v)| !v.contains("Wen")),
        "device name never advertised"
    );
    assert!(txt(&win, "g").is_some());
    assert_eq!(txt(&win, "g"), txt(&and, "g"));
    // As a Bonjour browse on a Mac would report them.
    assert_eq!(and.as_peer().kind.as_deref(), Some("android"));
    assert_eq!(win.as_peer().kind.as_deref(), Some("windows"));
    and.node.shutdown().await;
    win.node.shutdown().await;
}

// XP-PAIR-030: nearby invite from a Windows PC to an Android phone (new person).
// Case: Windows creates a group; both see each other as Bonjour would; Windows invites the
// Android phone, which accepts with name "Mia".
// Expected: InviteOutcome::Joined; Android in_shared; different persons; each sees the other's
// kind; a note in a Team collection made on Windows reaches Android within 10 s, an Only me note
// does not reach it in 800 ms.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nearby_invite_windows_to_android() {
    let root = tmp();
    let win = start_kind("PC", &root.path().join("w"), DeviceKind::Windows).await;
    let and = start_kind("Phone", &root.path().join("a"), DeviceKind::Android).await;
    win.node.create_group(PW).await.unwrap();
    browse_all(&[&win, &and]);
    let out = invite_and_accept(&win, &and, Some("Mia")).await;
    assert_eq!(out, lp_model::InviteOutcome::Joined);
    assert!(and.node.group_state().unwrap().in_shared);
    assert_ne!(
        and.node.group_state().unwrap().my_person,
        win.node.group_state().unwrap().my_person
    );
    browse_all(&[&win, &and]);
    wait_until(15, "kinds known", || {
        kind_seen(&and, &win) == Some(DeviceKind::Windows)
            && kind_seen(&win, &and) == Some(DeviceKind::Android)
    })
    .await;
    let team = win.node.store().create_collection("Family", None).unwrap();
    win.node.store().set_collection_team(&team, true).unwrap();
    let shared = win
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Wi-Fi: garden-5G", Some(team))
        .unwrap();
    let private = win.note("PC only me");
    wait_until(15, "team note reaches Android", || and.has(&shared)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!and.has(&private));
    win.node.shutdown().await;
    and.node.shutdown().await;
}

// XP-FILE-010/011: phone-profile Android gets large files on demand; Windows gets full copies.
// Case: Mac, Windows and Android ("Download automatically: Up to 20 MB"; the default is Always
// since 1.2.1) are one person's devices. The
// Mac saves a 1 MiB file and a 21 MiB file.
// Expected: Windows holds both Local with identical bytes; Android holds the 1 MiB file Local and
// the 21 MiB file Remote; after ensure_local the 21 MiB file becomes Local on Android within 60 s
// with identical bytes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn android_on_demand_windows_full_copies() {
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let win = start_kind("PC", &root.path().join("w"), DeviceKind::Windows).await;
    let and = start_kind("Phone", &root.path().join("a"), DeviceKind::Android).await;
    let mut s = and.node.store().settings().unwrap();
    s.phone_auto_download_mb = 20;
    and.node.store().update_settings(&s).unwrap();
    mac.node.create_group(PW).await.unwrap();
    win.join_mine(&mac, PW).await.unwrap();
    and.join_mine(&mac, PW).await.unwrap();
    let small_bytes = bytes(11, 1024 * 1024);
    let big_bytes = bytes(12, 21 * 1024 * 1024);
    let (sp, bp) = (root.path().join("small.jpg"), root.path().join("big.mov"));
    std::fs::write(&sp, &small_bytes).unwrap();
    std::fs::write(&bp, &big_bytes).unwrap();
    let small = mac
        .node
        .store()
        .import_file(&sp, None, None)
        .unwrap()
        .favorite_id;
    let big = mac
        .node
        .store()
        .import_file(&bp, None, None)
        .unwrap()
        .favorite_id;
    let local = |d: &Dev, id| d.node.store().local_state(id).ok() == Some(LocalState::Local);
    wait_until(60, "Windows has full copies", || {
        local(&win, &small) && local(&win, &big)
    })
    .await;
    wait_until(30, "Android has the small file", || local(&and, &small)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(
        and.node.store().local_state(&big).unwrap(),
        LocalState::Remote
    );
    let read = |d: &Dev, id| {
        std::fs::read(d.node.store().favorite_file_path(id).unwrap().unwrap()).unwrap()
    };
    assert!(read(&win, &big) == big_bytes);
    assert!(read(&and, &small) == small_bytes);
    assert_eq!(and.node.ensure_local(&big), Ok(LocalState::Remote));
    wait_until(60, "Android downloads on demand", || local(&and, &big)).await;
    assert!(read(&and, &big) == big_bytes);
    for d in [&mac, &win, &and] {
        d.node.shutdown().await;
    }
}

// XP-DATA-001…008: text round-trips byte-exact between all four platforms.
// Case: Android writes notes with CRLF, LF, lone CR, emoji (ZWJ family, flags, skin tones), CJK,
// RTL Arabic/Hebrew with bidi marks, a 100 000-character note, NFD text and trailing whitespace;
// Windows writes a CRLF note and a link.
// Expected: every body arrives on Mac, iPhone, Windows/Android exactly equal (same bytes); no
// line ending conversion; the link keeps kind Link.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn text_round_trips_byte_exact_between_platforms() {
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let iph = start_kind("iPhone", &root.path().join("i"), DeviceKind::Iphone).await;
    let and = start_kind("Android", &root.path().join("a"), DeviceKind::Android).await;
    let win = start_kind("Windows", &root.path().join("w"), DeviceKind::Windows).await;
    mac.node.create_group(PW).await.unwrap();
    for d in [&iph, &and, &win] {
        d.join_mine(&mac, PW).await.unwrap();
    }
    let long: String = "长文本🙂 ".repeat(25_000);
    let texts = [
        "line one\r\nline two\r\n".to_string(),
        "unix\nlines\n".to_string(),
        "old mac\rending".to_string(),
        "👨‍👩‍👧‍👦 🇨🇳🇺🇸 👍🏽 ✌️".to_string(),
        "家庭共享 — 晚饭吃什么？ 日本語 한국어".to_string(),
        "\u{200F}مرحبا بالعائلة\u{200E} 123 שלום".to_string(),
        long,
        "Cafe\u{301} nai\u{308}ve".to_string(),
        "  trailing spaces and tab\t ".to_string(),
    ];
    let ids: Vec<_> = texts.iter().map(|t| and.note(t)).collect();
    let crlf = win.note("C:\\Users\\wen\r\nsecond line");
    let link = win
        .node
        .store()
        .create_text(
            FavoriteKind::Link,
            None,
            "https://example.com/路径?q=1&r=é",
            None,
        )
        .unwrap();
    wait_until(20, "everything everywhere", || {
        [&mac, &iph, &win]
            .iter()
            .all(|d| ids.iter().all(|id| d.has(id)))
            && [&mac, &iph, &and]
                .iter()
                .all(|d| d.has(&crlf) && d.has(&link))
    })
    .await;
    for d in [&mac, &iph, &win] {
        for (id, t) in ids.iter().zip(&texts) {
            assert_eq!(body(d, id).as_deref(), Some(t.as_str()), "{} body", d.name);
        }
    }
    for d in [&mac, &iph, &and] {
        assert_eq!(
            body(d, &crlf).as_deref(),
            Some("C:\\Users\\wen\r\nsecond line")
        );
        assert_eq!(
            d.node.store().favorite(&link).unwrap().summary.kind,
            FavoriteKind::Link
        );
        assert_eq!(
            body(d, &link).as_deref(),
            Some("https://example.com/路径?q=1&r=é")
        );
    }
    for d in [&mac, &iph, &and, &win] {
        d.node.shutdown().await;
    }
}

// XP-DATA-020…027: file names recorded on one platform arrive unchanged on the others (the
// Windows-safe names are applied only on export: `received_files_export_with_safe_names`).
// Case: the Mac saves files whose recorded names are NFD "Café.pdf", "CON.txt", "a<b>:c?.txt",
// "trailing dot.", "emoji 🎉.png", "report.PDF" and a 240-character name; Android saves
// "IMG_2026.webp"; Windows saves "Résumé.docx" (NFC).
// Expected: summary.filename on every other device equals the recorded name byte for byte
// (NFD stays NFD; reserved names and characters are kept in the record); MIME types: .webp →
// "image/webp", .png → "image/png", .pdf → "application/pdf"; the file bytes arrive identical
// on Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn file_names_round_trip_unchanged() {
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let and = start_kind("Android", &root.path().join("a"), DeviceKind::Android).await;
    let win = start_kind("Windows", &root.path().join("w"), DeviceKind::Windows).await;
    mac.node.create_group(PW).await.unwrap();
    and.join_mine(&mac, PW).await.unwrap();
    win.join_mine(&mac, PW).await.unwrap();
    let long = format!("{}.txt", "x".repeat(236));
    let mac_names = [
        "Cafe\u{301}.pdf".to_string(),
        "CON.txt".to_string(),
        "a<b>:c?.txt".to_string(),
        "trailing dot.".to_string(),
        "emoji 🎉.png".to_string(),
        "report.PDF".to_string(),
        long,
    ];
    let save = |d: &Dev, name: &str, seed: u64| {
        let src = root.path().join(format!("src-{seed}"));
        std::fs::write(&src, bytes(seed, 4096)).unwrap();
        d.node
            .store()
            .import_file_with(
                &src,
                ImportOptions {
                    filename: Some(name.to_string()),
                    ..Default::default()
                },
            )
            .unwrap()
            .favorite_id
    };
    let mut expect = Vec::new();
    for (i, n) in mac_names.iter().enumerate() {
        expect.push((save(&mac, n, 100 + i as u64), n.clone(), 100 + i as u64));
    }
    expect.push((
        save(&and, "IMG_2026.webp", 200),
        "IMG_2026.webp".into(),
        200,
    ));
    expect.push((save(&win, "Résumé.docx", 201), "Résumé.docx".into(), 201));
    wait_until(20, "all records everywhere", || {
        [&mac, &and, &win]
            .iter()
            .all(|d| expect.iter().all(|(id, _, _)| d.has(id)))
    })
    .await;
    for d in [&mac, &and, &win] {
        for (id, name, _) in &expect {
            let s = d.node.store().favorite(id).unwrap().summary;
            assert_eq!(
                s.filename.as_deref(),
                Some(name.as_str()),
                "{} name",
                d.name
            );
        }
    }
    let mime = |d: &Dev, i: usize| d.node.store().favorite(&expect[i].0).unwrap().summary.mime;
    assert_eq!(mime(&win, 7).as_deref(), Some("image/webp"));
    assert_eq!(mime(&and, 4).as_deref(), Some("image/png"));
    assert_eq!(mime(&and, 0).as_deref(), Some("application/pdf"));
    wait_until(20, "files on Windows", || {
        expect
            .iter()
            .all(|(id, _, _)| win.node.store().local_state(id).unwrap() == LocalState::Local)
    })
    .await;
    for (id, _, seed) in &expect {
        let p = win.node.store().favorite_file_path(id).unwrap().unwrap();
        assert!(std::fs::read(p).unwrap() == bytes(*seed, 4096));
    }
    for d in [&mac, &and, &win] {
        d.node.shutdown().await;
    }
}

// XP-DATA-F01…F08, XP-FILE-017: files saved on a Mac with names Windows cannot use, received on
// Windows and exported the way the Kotlin apps do (`export_file_name` for the name, then
// `link_or_copy` into the target folder, as RustFaveCore.namedFile / Save as).
// Case: the Mac saves NFD "Café.pdf", "CON.txt", "nul", "a<b>:c?.txt", "trailing dot.",
// "notes. ", "emoji 🎉.png", "report.PDF", a 240-character name, 200 × "é" + ".txt" (404 UTF-8
// bytes) and 140 × "🎉" + ".png" (564 bytes, 284 UTF-16 units); Windows receives them all, then
// exports each into one folder (hard links), and again into a second folder whose volume has
// no hard links (FAT/exFAT: the link fails, so a copy is made).
// Expected: exported names "Café.pdf" (NFC), "_CON.txt", "_nul", "a-b--c-.txt", "trailing dot",
// "notes", "emoji 🎉.png", "report.PDF", the 240-character name unchanged, 125 × "é" + ".txt"
// and 62 × "🎉" + ".png" (≤ 255 bytes and units, extension kept); every exported file has the
// sent bytes; the first export is Linked, the second Copied with no temporary files left; the
// favorites' records still carry the original names.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn received_files_export_with_safe_names() {
    use lp_store::portable::{export_file_name, link_or_copy, link_or_copy_with, LinkOutcome};
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let win = start_kind("Windows", &root.path().join("w"), DeviceKind::Windows).await;
    mac.node.create_group(PW).await.unwrap();
    win.join_mine(&mac, PW).await.unwrap();
    let long = format!("{}.txt", "x".repeat(236));
    let cases: Vec<(String, String)> = vec![
        ("Cafe\u{301}.pdf".into(), "Caf\u{e9}.pdf".into()),
        ("CON.txt".into(), "_CON.txt".into()),
        ("nul".into(), "_nul".into()),
        ("a<b>:c?.txt".into(), "a-b--c-.txt".into()),
        ("trailing dot.".into(), "trailing dot".into()),
        ("notes. ".into(), "notes".into()),
        ("emoji 🎉.png".into(), "emoji 🎉.png".into()),
        ("report.PDF".into(), "report.PDF".into()),
        (long.clone(), long),
        (
            format!("{}.txt", "é".repeat(200)),
            format!("{}.txt", "é".repeat(125)),
        ),
        (
            format!("{}.png", "🎉".repeat(140)),
            format!("{}.png", "🎉".repeat(62)),
        ),
    ];
    let mut ids = Vec::new();
    for (i, (name, _)) in cases.iter().enumerate() {
        let src = root.path().join(format!("src-{i}"));
        std::fs::write(&src, bytes(300 + i as u64, 4096)).unwrap();
        let id = mac
            .node
            .store()
            .import_file_with(
                &src,
                ImportOptions {
                    filename: Some(name.clone()),
                    ..Default::default()
                },
            )
            .unwrap()
            .favorite_id;
        ids.push(id);
    }
    wait_until(20, "files on Windows", || {
        ids.iter()
            .all(|id| win.has(id) && win.node.store().local_state(id).unwrap() == LocalState::Local)
    })
    .await;
    let linked = root.path().join("export");
    let fat = root.path().join("export-fat");
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::create_dir_all(&fat).unwrap();
    for (i, ((name, want), id)) in cases.iter().zip(&ids).enumerate() {
        let s = win.node.store().favorite(id).unwrap().summary;
        assert_eq!(
            s.filename.as_deref(),
            Some(name.as_str()),
            "record keeps the name"
        );
        let exported = export_file_name(s.filename.as_deref().unwrap_or(""), &id.to_hex());
        assert_eq!(&exported, want, "export name of {name:?}");
        assert!(exported.len() <= 255 && exported.encode_utf16().count() <= 255);
        let src = win.node.store().favorite_file_path(id).unwrap().unwrap();
        let sent = bytes(300 + i as u64, 4096);
        assert_eq!(
            link_or_copy(&src, &linked.join(&exported)).unwrap(),
            LinkOutcome::Linked
        );
        assert!(
            std::fs::read(linked.join(&exported)).unwrap() == sent,
            "linked bytes {want}"
        );
        let no_links = |_: &Path, _: &Path| -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::Unsupported,
                "no hard links on this volume",
            ))
        };
        assert_eq!(
            link_or_copy_with(&src, &fat.join(&exported), no_links).unwrap(),
            LinkOutcome::Copied
        );
        assert!(
            std::fs::read(fat.join(&exported)).unwrap() == sent,
            "copied bytes {want}"
        );
        assert!(
            std::fs::read(&src).unwrap() == sent,
            "the stored file is untouched"
        );
    }
    for dir in [&linked, &fat] {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        let mut want: Vec<String> = cases.iter().map(|(_, w)| w.clone()).collect();
        want.sort();
        assert_eq!(names, want, "only the exported files in {}", dir.display());
    }
    for d in [&mac, &win] {
        d.node.shutdown().await;
    }
}

// XP-SYNC-040: one device of each kind, concurrent edits while all apart, then reconnect.
// Case: Mac, iPhone, Android, Windows share a note. All go offline; each edits the title
// differently and sets a different tag; Android also edits the body; Windows deletes a second
// note that the iPhone edits at the same time.
// Expected: within 30 s all four show the same title, the same conflicts (non-empty), the same
// tag set {mac, iphone, android, windows} (add-wins) and the Android body; the
// deleted-vs-edited note is in the same state (live or deleted) on all four.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn four_platforms_converge_after_concurrent_edits() {
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let iph = start_kind("iPhone", &root.path().join("i"), DeviceKind::Iphone).await;
    let and = start_kind("Android", &root.path().join("a"), DeviceKind::Android).await;
    let win = start_kind("Windows", &root.path().join("w"), DeviceKind::Windows).await;
    mac.node.create_group(PW).await.unwrap();
    for d in [&iph, &and, &win] {
        d.join_mine(&mac, PW).await.unwrap();
    }
    let all = [&mac, &iph, &and, &win];
    let id = mac.note("shopping list");
    let other = mac.note("to delete or edit");
    wait_until(10, "synced", || {
        all.iter().all(|d| d.has(&id) && d.has(&other))
    })
    .await;
    for d in all {
        d.node.set_network_allowed(false);
    }
    wait_until(10, "apart", || all.iter().all(|d| d.online() == 0)).await;
    for (d, tag) in all.iter().zip(["mac", "iphone", "android", "windows"]) {
        d.node
            .store()
            .update(&id, Some(&format!("Shopping ({tag})")), None, None)
            .unwrap();
        d.node.store().set_tags(&id, &[tag.to_string()]).unwrap();
    }
    and.node
        .store()
        .update(&id, None, Some("milk\r\neggs 🥚"), None)
        .unwrap();
    win.node.store().delete(&[other]).unwrap();
    iph.node
        .store()
        .update(&other, Some("edited on iPhone"), None, None)
        .unwrap();
    for d in all {
        d.node.set_network_allowed(true);
    }
    let snapshot = |d: &Dev| {
        let f = d.node.store().favorite(&id).unwrap();
        let mut tags = f.tags.clone();
        tags.sort();
        (
            f.summary.title,
            tags,
            f.body,
            d.node.store().conflicts(&id).unwrap(),
        )
    };
    let state = |d: &Dev| {
        d.node
            .store()
            .favorite(&other)
            .unwrap()
            .deleted_at
            .is_some()
    };
    wait_until(30, "converged", || {
        let s0 = snapshot(&mac);
        all.iter().all(|d| snapshot(d) == s0) && all.iter().all(|d| state(d) == state(&mac))
    })
    .await;
    let (_, tags, body, conflicts) = snapshot(&win);
    assert_eq!(tags, vec!["android", "iphone", "mac", "windows"]);
    assert_eq!(body.as_deref(), Some("milk\r\neggs 🥚"));
    assert!(
        !conflicts.is_empty(),
        "concurrent titles are kept as a conflict"
    );
    for d in all {
        d.node.shutdown().await;
    }
}

// XP-TEAM-010: Team / Only me between people on Android and Windows.
// Case: Anna's Mac founds a team; Anna's Android joins as her device; Ben's Windows PC joins as a
// new person. Anna's Android makes a Team collection with a note and an Only me note; Ben adds to
// the Team collection from Windows; Anna's Android turns Team off.
// Expected: Ben gets the Team note within 15 s and never the Only me note (800 ms); Ben's note
// reaches Anna's Android and Mac; after Team off Ben's copy of Anna's Team note is withdrawn
// within 15 s while Ben's own note stays on Anna's devices.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_and_only_me_across_android_and_windows_people() {
    let root = tmp();
    let mac = start_kind("Anna's Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let and = start_kind("Anna's Pixel", &root.path().join("a"), DeviceKind::Android).await;
    let ben = start_kind("Ben's PC", &root.path().join("b"), DeviceKind::Windows).await;
    mac.node.create_team(PW, Some("Anna")).await.unwrap();
    and.join_mine(&mac, PW).await.unwrap();
    ben.node
        .join_as(
            &mac.addr().await,
            PW,
            JoinChoice::NewPerson {
                name: Some("Ben".into()),
            },
        )
        .await
        .unwrap();
    let coll = and
        .node
        .store()
        .create_collection("家庭菜单", None)
        .unwrap();
    and.node.store().set_collection_team(&coll, true).unwrap();
    let shared = and
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Sunday soup", Some(coll))
        .unwrap();
    let private = and.note("Anna's phone only me");
    wait_until(15, "Team note reaches Ben", || ben.has(&shared)).await;
    wait_until(15, "Only me reaches Anna's Mac", || mac.has(&private)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!ben.has(&private));
    let from_ben = ben
        .node
        .store()
        .create_text(FavoriteKind::Text, None, "Ben's recipe", Some(coll))
        .unwrap();
    wait_until(15, "Ben's note reaches Anna", || {
        and.has(&from_ben) && mac.has(&from_ben)
    })
    .await;
    and.node.store().set_collection_team(&coll, false).unwrap();
    wait_until(15, "withdrawn from Ben", || !ben.has(&shared)).await;
    assert!(and.has(&from_ben) && mac.has(&from_ben));
    for d in [&mac, &and, &ben] {
        d.node.shutdown().await;
    }
}

// XP-DEV-020: a removal made on Windows reaches an Android phone through the Mac.
// Case: Mac founds; Windows, Android and iPhone join through the Mac. Windows removes the iPhone.
// Expected: within 15 s the Android's member list shows the iPhone removed;
// password_change_recommended is true on Windows (the remover) and false on Android; the iPhone's group_state says removed; a note from Windows still
// reaches Android; a note from the iPhone does not reach Android in 1 s.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removal_on_windows_reaches_android_via_mac() {
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let win = start_kind("Windows", &root.path().join("w"), DeviceKind::Windows).await;
    let and = start_kind("Android", &root.path().join("a"), DeviceKind::Android).await;
    let iph = start_kind("iPhone", &root.path().join("i"), DeviceKind::Iphone).await;
    mac.node.create_group(PW).await.unwrap();
    for d in [&win, &and, &iph] {
        d.join_mine(&mac, PW).await.unwrap();
    }
    wait_until(10, "Windows knows the iPhone", || {
        kind_seen(&win, &iph).is_some()
    })
    .await;
    win.node.remove_member(&iph.node.device_id()).unwrap();
    let removed_on = |d: &Dev| {
        d.node
            .group_state()
            .unwrap()
            .members
            .iter()
            .any(|m| m.device == iph.node.device_id() && m.removed)
    };
    wait_until(15, "Android learns the removal", || removed_on(&and)).await;
    // Only the device that removed someone prompts for a new password (group_ops.rs).
    assert!(win.node.group_state().unwrap().password_change_recommended);
    assert!(!and.node.group_state().unwrap().password_change_recommended);
    wait_until(15, "iPhone knows it was removed", || {
        iph.node.group_state().unwrap().removed
    })
    .await;
    let ok = win.note("still syncing");
    wait_until(10, "Windows → Android", || and.has(&ok)).await;
    let late = iph.note("from the removed phone");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!and.has(&late));
    for d in [&mac, &win, &and, &iph] {
        d.node.shutdown().await;
    }
}

// XP-PAIR-050: Android reinstalled with leftover Keystore secrets joins a Windows group again;
// a Windows node reinstalled with leftover DPAPI secrets can create a new group.
// Case: Android joins Windows; Android's data folder is replaced (secrets kept); it joins again.
// Then the Windows node's data folder is replaced and it creates a group.
// Expected: after reinstall Android is not in a group and not removed; it rejoins (admitter
// "PC") and gets a new note within 10 s; the reinstalled Windows node creates a group (in_group).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reinstall_with_leftover_secrets_android_and_windows() {
    let root = tmp();
    let mut win = start_kind("PC", &root.path().join("w"), DeviceKind::Windows).await;
    let mut and = start_kind("Phone", &root.path().join("a"), DeviceKind::Android).await;
    win.node.create_group(PW).await.unwrap();
    and.join_mine(&win, PW).await.unwrap();
    reinstall_kind(&mut and, &root.path().join("a2"), DeviceKind::Android).await;
    let g = and.node.group_state().unwrap();
    assert!(!g.in_group && !g.removed);
    let res = and.join_mine(&win, PW).await.unwrap();
    assert_eq!(res.admitter_name, "PC");
    let id = win.note("after reinstall");
    wait_until(10, "note arrives", || and.has(&id)).await;
    and.node.shutdown().await;
    reinstall_kind(&mut win, &root.path().join("w2"), DeviceKind::Windows).await;
    win.node.create_group(PW).await.unwrap();
    assert!(win.in_group());
    win.node.shutdown().await;
}

// XP-PAIR-060: already in a group — an Android phone already linked to a Mac joins a Windows
// PC's separate group as one of the PC's devices (code).
// Case: Mac+Android are one group; a Windows PC founds another; Android joins Windows by
// password with the PC's "Add my device" code; then all three see each other.
// Expected (1.3, "Add my device" links any number of devices): the join succeeds and lists
// the Mac too (it comes along); after Bonjour the Mac follows: all three share one group of 3
// (same fingerprint) and a note from the Mac reaches the PC. Before 1.3 the join was refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn already_in_group_android_joins_another_with_its_mac() {
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let and = start_kind("Phone", &root.path().join("a"), DeviceKind::Android).await;
    let win = start_kind("PC", &root.path().join("w"), DeviceKind::Windows).await;
    mac.node.create_group(PW).await.unwrap();
    and.join_mine(&mac, PW).await.unwrap();
    win.node.create_group("another password").await.unwrap();
    let r = and.join_mine(&win, "another password").await.expect("joins");
    assert!(r.members.iter().any(|m| m.device == mac.node.device_id() && !m.removed));
    browse_all(&[&mac, &and, &win]);
    let fp = |d: &Dev| {
        let s = d.node.net_summary();
        let start = s.find("my_devices=").unwrap();
        let end = s[start..].find(')').map_or(s.len(), |i| start + i + 1);
        s[start..end].to_string()
    };
    wait_until(20, "the Mac follows", || fp(&mac) == fp(&win)).await;
    assert!(fp(&mac).contains("(3 devices)"), "{}", fp(&mac));
    browse_all(&[&mac, &and, &win]);
    let id = mac.note("from the Mac");
    wait_until(20, "note reaches the PC", || win.has(&id)).await;
    for d in [&mac, &and, &win] {
        d.node.shutdown().await;
    }
}

// XP-NET-010: emulator / NAT — an Android emulator reaches the Mac only through a forwarded
// port (adb reverse); modelled with a TCP proxy as the static peer.
// Case: Android joins the Mac through a proxy; the proxy is cut and restored.
// Expected: join succeeds; notes cross both ways; after the cut both go offline and a note
// written meanwhile on the Mac arrives within 20 s after forwarding resumes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn android_emulator_via_forwarded_port() {
    let root = tmp();
    let mac = start_kind("Mac", &root.path().join("m"), DeviceKind::Mac).await;
    let and = start_kind("Emulator", &root.path().join("a"), DeviceKind::Android).await;
    mac.node.create_group(PW).await.unwrap();
    let proxy = Proxy::start(mac.port().await).await;
    and.join_mine_via(&mac, &proxy, PW).await.unwrap();
    let a1 = and.note("from emulator");
    wait_until(10, "emulator → Mac", || mac.has(&a1)).await;
    let m1 = mac.note("from Mac");
    wait_until(10, "Mac → emulator", || and.has(&m1)).await;
    proxy.set_mode(ProxyMode::Refuse);
    proxy.cut();
    wait_until(15, "offline", || and.online() == 0).await;
    let m2 = mac.note("while cut");
    proxy.set_mode(ProxyMode::Forward);
    wait_until(20, "catch-up after the cut", || and.has(&m2)).await;
    mac.node.shutdown().await;
    and.node.shutdown().await;
}
