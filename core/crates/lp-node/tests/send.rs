//! "Send to …" end to end (docs/protocol-send.md): real TCP on loopback, real Noise, real
//! SQLite. A phone sends photos, files, text and links straight to one of the same person's
//! computers (or phones), which puts them in History.

mod common;

use common::*;
use lp_model::{CoreEvent, DeviceId, DeviceKind, FavoriteKind, RecordId, SyncStore};
use lp_node::{
    send_with_kit, Node, Profile, SendItem, SendKit, SendOutcome, SendProgress, SendRefusal,
};
use lp_store::{HistoryClip, Settings};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const T: Duration = Duration::from_secs(5);

/// A device of the given kind (phones get the phone profile).
async fn start_kind(name: &str, dir: &Path, kind: DeviceKind) -> Dev {
    let profile = if matches!(kind, DeviceKind::Iphone | DeviceKind::Android) {
        Profile::Phone
    } else {
        Profile::Desktop
    };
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
    let node = Node::start(cfg).await.unwrap();
    node.wait_listening(T).await.expect("listening");
    Dev {
        name: name.into(),
        dir: dir.to_path_buf(),
        secrets,
        events,
        node,
        profile,
        tuning: tuning(),
    }
}

/// A Mac (founder) and the given devices joined to it as the same person, all connected.
async fn my_devices(root: &Path, others: &[(&str, DeviceKind)]) -> (Dev, Vec<Dev>) {
    let mac = start_kind("Mac", &root.join("mac"), DeviceKind::Mac).await;
    mac.node.create_group(PW).await.unwrap();
    let mut devs = Vec::new();
    for (n, k) in others {
        let d = start_kind(n, &root.join(n), *k).await;
        d.join_mine(&mac, PW).await.unwrap();
        devs.push(d);
    }
    let n = devs.len() as u32;
    wait_until(10, "everyone connected to the Mac", || mac.online() == n).await;
    // Devices that joined later reach the earlier ones through the Mac's sync.
    for d in &devs {
        wait_until(10, "every device knows the others", || {
            d.node.send_targets().unwrap().len() == devs.len()
        })
        .await;
    }
    (mac, devs)
}

fn write(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

fn file_item(kind: FavoriteKind, path: &Path, mime: &str) -> SendItem {
    SendItem {
        kind,
        name: path.file_name().map(|n| n.to_string_lossy().into_owned()),
        mime: Some(mime.into()),
        text: None,
        path: Some(path.to_path_buf()),
        thumb: None,
    }
}

fn text_item(kind: FavoriteKind, text: &str) -> SendItem {
    SendItem {
        kind,
        name: None,
        mime: None,
        text: Some(text.into()),
        path: None,
        thumb: None,
    }
}

fn history(d: &Dev) -> Vec<HistoryClip> {
    d.node.store().history().list("", 0, 1000).unwrap()
}

fn sent_clips(d: &Dev) -> Vec<HistoryClip> {
    history(d).into_iter().filter(|c| c.sent).collect()
}

fn arrivals(d: &Dev) -> Vec<(DeviceId, Vec<RecordId>)> {
    d.events
        .events()
        .into_iter()
        .filter_map(|e| match e {
            CoreEvent::SentItemsArrived { from, clips } => Some((from, clips)),
            _ => None,
        })
        .collect()
}

fn file_bytes(d: &Dev, clip: &RecordId) -> Vec<u8> {
    let p = d
        .node
        .store()
        .clip_file(clip)
        .unwrap()
        .expect("the file is here");
    std::fs::read(p).unwrap()
}

#[derive(Default)]
struct Progress(Mutex<Vec<(u64, u64)>>);
impl SendProgress for Progress {
    fn progress(&self, done: u64, total: u64) {
        self.0.lock().unwrap().push((done, total));
    }
}

fn kit(d: &Dev) -> SendKit {
    let bytes = d.node.send_kit().unwrap().expect("in a group");
    SendKit::decode(&bytes).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_sends_a_photo_a_text_and_a_link_to_the_mac() {
    // Case: an iPhone joined to the Mac sends a 1.5 MB photo, a text in Chinese and a link.
    // Expected: Sent { stored: 3, failed: 0 }; the Mac's History has three sent clips from
    // the phone, in order (photo, text, link), with the photo's exact bytes, name and MIME
    // type and a "downloaded" time; one SentItemsArrived event lists the three clips; progress
    // starts at (0, size) and ends at (size, size); the phone's History is unchanged.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    let photo = bytes(1, 1_500_000);
    let path = write(&d.path().join("share"), "IMG_0001.JPG", &photo);
    let items = vec![
        file_item(FavoriteKind::Image, &path, "image/jpeg"),
        text_item(FavoriteKind::Text, "登录按钮没反应"),
        text_item(FavoriteKind::Link, "https://example.com/bug/1024"),
    ];
    let prog = Arc::new(Progress::default());
    let out = phone
        .node
        .send_items(&mac.node.device_id(), items, Some(prog.clone()))
        .await
        .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 3,
            failed: 0
        }
    );
    let sent = sent_clips(&mac);
    assert_eq!(sent.len(), 3);
    // History lists newest first; all three have the same time or later ones first.
    let mut by_kind: Vec<_> = sent.iter().map(|c| c.kind).collect();
    by_kind.sort_by_key(|k| k.as_str());
    assert_eq!(
        by_kind,
        vec![FavoriteKind::Image, FavoriteKind::Link, FavoriteKind::Text]
    );
    let img = sent.iter().find(|c| c.kind == FavoriteKind::Image).unwrap();
    assert_eq!(img.text, "IMG_0001.JPG");
    assert_eq!(img.mime.as_deref(), Some("image/jpeg"));
    assert_eq!(img.byte_size, Some(photo.len() as u64));
    assert_eq!(img.from_device, Some(phone.node.device_id()));
    assert!(img.downloaded_at_ms.is_some());
    assert_eq!(file_bytes(&mac, &img.id), photo);
    let txt = sent.iter().find(|c| c.kind == FavoriteKind::Text).unwrap();
    assert_eq!(txt.text, "登录按钮没反应");
    let link = sent.iter().find(|c| c.kind == FavoriteKind::Link).unwrap();
    assert_eq!(link.text, "https://example.com/bug/1024");
    let arr = arrivals(&mac);
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0].0, phone.node.device_id());
    assert_eq!(arr[0].1, vec![img.id, txt.id, link.id]);
    let p = prog.0.lock().unwrap().clone();
    assert_eq!(p.first(), Some(&(0, photo.len() as u64)));
    assert_eq!(p.last(), Some(&(photo.len() as u64, photo.len() as u64)));
    assert!(sent_clips(phone).is_empty());
    assert!(history(phone).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_phone_and_computer_combination_works() {
    // Case: My devices = Mac (founder), Windows PC, iPhone, Android phone, all the same
    // person. Each phone sends a different file to each computer, each computer sends one to
    // each phone, and the phones send to each other.
    // Expected: every send is Sent { stored: 1, failed: 0 } and the receiver holds the exact
    // bytes, with the sender as from_device.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(
        d.path(),
        &[
            ("PC", DeviceKind::Windows),
            ("iPhone", DeviceKind::Iphone),
            ("Pixel", DeviceKind::Android),
        ],
    )
    .await;
    let all: Vec<&Dev> = std::iter::once(&mac).chain(devs.iter()).collect();
    // Nobody but the Mac knows the others' addresses yet: tell everyone, as Bonjour would.
    browse_all(&all);
    let mut seed = 10;
    for from in &all {
        for to in &all {
            if std::ptr::eq(*from, *to) {
                continue;
            }
            seed += 1;
            let data = bytes(seed, 70_000 + seed as usize);
            let path = write(
                &d.path().join(format!("out-{seed}")),
                &format!("{}-to-{}.bin", from.name, to.name),
                &data,
            );
            let out = from
                .node
                .send_items(
                    &to.node.device_id(),
                    vec![file_item(
                        FavoriteKind::File,
                        &path,
                        "application/octet-stream",
                    )],
                    None,
                )
                .await
                .unwrap_or_else(|e| panic!("{} → {}: {e}", from.name, to.name));
            assert_eq!(
                out,
                SendOutcome::Sent {
                    stored: 1,
                    failed: 0
                },
                "{} → {}",
                from.name,
                to.name
            );
            let got = sent_clips(to)
                .into_iter()
                .find(|c| c.text == format!("{}-to-{}.bin", from.name, to.name))
                .unwrap_or_else(|| panic!("{} → {} not in History", from.name, to.name));
            assert_eq!(got.from_device, Some(from.node.device_id()));
            assert_eq!(file_bytes(to, &got.id), data, "{} → {}", from.name, to.name);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn send_targets_list_my_other_devices_computers_first() {
    // Case: My devices = Mac (founder), PC, iPhone, Android; asked on the iPhone.
    // Expected: three targets, not the iPhone itself; the two computers first (Mac, PC by
    // name), then the Android phone; the Mac is online (session running).
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(
        d.path(),
        &[
            ("PC", DeviceKind::Windows),
            ("iPhone", DeviceKind::Iphone),
            ("Pixel", DeviceKind::Android),
        ],
    )
    .await;
    let phone = &devs[1];
    // The Android phone joined after the iPhone: the iPhone learns about it through sync.
    wait_until(10, "the iPhone knows every device", || {
        phone.node.send_targets().unwrap().len() == 3
    })
    .await;
    let t = phone.node.send_targets().unwrap();
    let names: Vec<_> = t.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, vec!["Mac", "PC", "Pixel"]);
    assert_eq!(t[0].kind, DeviceKind::Mac);
    assert_eq!(t[0].device, mac.node.device_id());
    assert!(t[0].online);
    assert!(
        t[0].last_seen_ms > 0,
        "the phone dialed the Mac: route kept"
    );
    assert_eq!(t[1].kind, DeviceKind::Windows);
    assert_eq!(t[2].kind, DeviceKind::Android);
    // Case: a device without a group.
    // Expected: no targets, and no kit.
    let lone = Dev::start("Lone", &d.path().join("lone")).await;
    assert!(lone.node.send_targets().unwrap().is_empty());
    assert!(lone.node.send_kit().unwrap().is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_share_extension_sends_with_a_kit() {
    // Case: the iPhone app makes a kit; a helper (the Share Extension) sends a photo with it,
    // given only the Mac's address from a Bonjour browse.
    // Expected: the kit lists the Mac (name, kind) and holds the route the phone dialed;
    // Sent { stored: 1, failed: 0 }; the Mac's History has the photo from the iPhone.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    // The phone records the route once its own dial to the Mac has succeeded, which can be a
    // moment after the Mac counts the connection (what my_devices waits for).
    wait_until(10, "the phone kept the route to the Mac", || {
        !kit(phone).targets[0].endpoints.is_empty()
    })
    .await;
    let k = kit(phone);
    assert_eq!(k.device, phone.node.device_id());
    assert_eq!(k.name, "iPhone");
    assert_eq!(k.targets.len(), 1);
    assert_eq!(k.targets[0].name, "Mac");
    assert_eq!(k.targets[0].kind, DeviceKind::Mac);
    assert_eq!(k.targets[0].endpoints, vec![mac.addr().await]);
    let data = bytes(3, 200_000);
    let path = write(&d.path().join("x"), "shot.png", &data);
    let out = send_with_kit(
        &k,
        &mac.node.device_id(),
        &[mac.addr().await],
        vec![file_item(FavoriteKind::Image, &path, "image/png")],
        None,
        T,
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    let c = &sent_clips(&mac)[0];
    assert_eq!(c.from_device, Some(phone.node.device_id()));
    assert_eq!(file_bytes(&mac, &c.id), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fresh_browse_address_beats_stale_kit_addresses() {
    // Case (the 2026-12-03 report): the kit's last-known addresses for the Mac are stale; here
    // two that accept a connection and then never answer (the worst kind: each would hold a
    // send for the whole 60 s step timeout). The Share Extension's browse found the Mac's
    // current address.
    // Expected: the fresh address is dialed first, so the photo arrives within a few seconds
    // (Sent { stored: 1, failed: 0 }) instead of waiting on the stale ones; the Mac has it.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    let mut stale = Vec::new();
    for _ in 0..2 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        stale.push(l.local_addr().unwrap().to_string());
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((s, _)) = l.accept().await {
                held.push(s); // keep it open, say nothing
            }
        });
    }
    let mut k = kit(phone);
    k.targets[0].endpoints = stale.clone();
    let data = bytes(5, 300_000);
    let path = write(&d.path().join("x"), "photo.jpg", &data);
    let started = std::time::Instant::now();
    let out = tokio::time::timeout(
        Duration::from_secs(15),
        send_with_kit(
            &k,
            &mac.node.device_id(),
            &[mac.addr().await],
            vec![file_item(FavoriteKind::Image, &path, "image/jpeg")],
            None,
            T,
        ),
    )
    .await
    .expect("not held up by the stale addresses")
    .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    assert!(started.elapsed() < Duration::from_secs(10));
    let c = &sent_clips(&mac)[0];
    assert_eq!(file_bytes(&mac, &c.id), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_wrong_device_answering_is_skipped() {
    // Case: Mac, PC and iPhone; the iPhone's kit has no address for the PC (it only ever
    // dialed the Mac), so the helper tries the Mac's address first and then the PC's.
    // Expected: the Mac answers with the wrong key and is skipped; the PC gets the file; the
    // Mac's History has nothing sent.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(
        d.path(),
        &[("PC", DeviceKind::Windows), ("iPhone", DeviceKind::Iphone)],
    )
    .await;
    let (pc, phone) = (&devs[0], &devs[1]);
    let k = kit(phone);
    let t = k.targets.iter().find(|t| t.name == "PC").unwrap();
    assert!(t.endpoints.is_empty());
    let path = write(&d.path().join("x"), "a.txt", b"hello pc");
    let out = send_with_kit(
        &k,
        &pc.node.device_id(),
        &[mac.addr().await, pc.addr().await],
        vec![file_item(FavoriteKind::File, &path, "text/plain")],
        None,
        T,
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    assert_eq!(sent_clips(pc).len(), 1);
    assert!(sent_clips(&mac).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn refusals_history_off_and_removed_device() {
    // Case: History is off on the Mac.
    // Expected: Refused(HistoryOff); nothing in the Mac's History; no event.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    let old_kit = kit(phone);
    mac.node
        .store()
        .update_settings(&Settings {
            history_enabled: false,
            ..Settings::default()
        })
        .unwrap();
    let out = phone
        .node
        .send_items(
            &mac.node.device_id(),
            vec![text_item(FavoriteKind::Text, "hi")],
            None,
        )
        .await
        .unwrap();
    assert_eq!(out, SendOutcome::Refused(SendRefusal::HistoryOff));
    assert!(history(&mac).is_empty());
    assert!(arrivals(&mac).is_empty());
    // Case: History back on; the Mac removes the iPhone; the iPhone's old kit is used.
    // Expected: Refused(NotYourDevice); nothing stored.
    mac.node
        .store()
        .update_settings(&Settings::default())
        .unwrap();
    mac.node.remove_member(&phone.node.device_id()).unwrap();
    let out = send_with_kit(
        &old_kit,
        &mac.node.device_id(),
        &[mac.addr().await],
        vec![text_item(FavoriteKind::Text, "still me?")],
        None,
        T,
    )
    .await
    .unwrap();
    assert_eq!(out, SendOutcome::Refused(SendRefusal::NotYourDevice));
    assert!(history(&mac).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_already_there_is_not_sent_again_and_a_partial_one_resumes() {
    // Case: the phone sends the same photo twice.
    // Expected: both sends are Sent { stored: 1 }; the second sends no bytes (progress total
    // 0) and adds a second History entry with the same file.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    let data = bytes(5, 600_000);
    let path = write(&d.path().join("x"), "p.jpg", &data);
    let to = mac.node.device_id();
    let item = || vec![file_item(FavoriteKind::Image, &path, "image/jpeg")];
    let out = phone.node.send_items(&to, item(), None).await.unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    let prog = Arc::new(Progress::default());
    let out = phone
        .node
        .send_items(&to, item(), Some(prog.clone()))
        .await
        .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    assert_eq!(prog.0.lock().unwrap().clone(), vec![(0, 0)]);
    let s = sent_clips(&mac);
    assert_eq!(s.len(), 2);
    assert_eq!(file_bytes(&mac, &s[0].id), data);
    assert_eq!(file_bytes(&mac, &s[1].id), data);
    // Case: the Mac already holds the first 300,000 bytes of another file (a cut transfer).
    // Expected: only the remaining 400,000 bytes are sent (progress total 400,000) and the
    // file arrives whole.
    let other = bytes(6, 700_000);
    let p2 = write(&d.path().join("y"), "v.mov", &other);
    let h = lp_store_hash(&other);
    mac.node.store().write_chunk_for_test(&h, &other[..300_000]);
    let prog = Arc::new(Progress::default());
    let out = phone
        .node
        .send_items(
            &to,
            vec![file_item(FavoriteKind::Video, &p2, "video/quicktime")],
            Some(prog.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    assert_eq!(prog.0.lock().unwrap().first(), Some(&(0, 400_000)));
    let v = sent_clips(&mac)
        .into_iter()
        .find(|c| c.kind == FavoriteKind::Video)
        .unwrap();
    assert_eq!(file_bytes(&mac, &v.id), other);
}

fn lp_store_hash(b: &[u8]) -> lp_model::AssetHash {
    use sha2::{Digest, Sha256};
    lp_model::AssetHash(Sha256::digest(b).into())
}

trait PartialForTest {
    fn write_chunk_for_test(&self, h: &lp_model::AssetHash, data: &[u8]);
}
impl PartialForTest for lp_store::Store {
    fn write_chunk_for_test(&self, h: &lp_model::AssetHash, data: &[u8]) {
        use lp_model::AssetStore;
        self.write_chunk(h, 0, data).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_file_twice_in_one_send_is_sent_once() {
    // Case: one send holds the same photo twice (picked twice in the share sheet).
    // Expected: Sent { stored: 2, failed: 0 }; progress total is one file's size; two
    // History entries with the same bytes.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let data = bytes(7, 333_333);
    let path = write(&d.path().join("x"), "same.jpg", &data);
    let prog = Arc::new(Progress::default());
    let out = devs[0]
        .node
        .send_items(
            &mac.node.device_id(),
            vec![
                file_item(FavoriteKind::Image, &path, "image/jpeg"),
                file_item(FavoriteKind::Image, &path, "image/jpeg"),
            ],
            Some(prog.clone()),
        )
        .await
        .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 2,
            failed: 0
        }
    );
    assert_eq!(prog.0.lock().unwrap().first(), Some(&(0, 333_333)));
    let s = sent_clips(&mac);
    assert_eq!(s.len(), 2);
    for c in &s {
        assert_eq!(file_bytes(&mac, &c.id), data);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sent_items_stay_in_history_and_are_not_passed_on() {
    // Case: the phone sends a photo to the Mac; a PC (also mine) is connected to the Mac with
    // clipboard sharing on; the clipboard window passes (expire_clips two hours later).
    // Expected: the Mac does not offer the sent photo to anyone (clip_offers has no entry for
    // it); expire_clips removes nothing; the photo stays in History with its file.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(
        d.path(),
        &[("PC", DeviceKind::Windows), ("iPhone", DeviceKind::Iphone)],
    )
    .await;
    let data = bytes(8, 50_000);
    let path = write(&d.path().join("x"), "s.png", &data);
    devs[1]
        .node
        .send_items(
            &mac.node.device_id(),
            vec![file_item(FavoriteKind::Image, &path, "image/png")],
            None,
        )
        .await
        .unwrap();
    let clip = sent_clips(&mac)[0].clone();
    use lp_model::ClipSource;
    let offers = mac.node.store().clip_offers().unwrap();
    assert!(offers.iter().all(|o| o.id != clip.id));
    let later = lp_model::wall_ms() + 2 * 3600 * 1000;
    assert_eq!(mac.node.store().expire_clips(later).unwrap(), 0);
    assert_eq!(file_bytes(&mac, &clip.id), data);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert!(sent_clips(&devs[0]).is_empty());
    assert!(history(&devs[0]).iter().all(|c| c.text != "s.png"));
    // Case: the user removes it from History, then maintenance runs.
    // Expected: the file is deleted.
    let file = mac.node.store().clip_file(&clip.id).unwrap().unwrap();
    mac.node.store().history().remove(&[clip.id]).unwrap();
    mac.node.store().gc_assets().unwrap();
    assert!(!file.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_teammate_is_not_a_target_and_cannot_send() {
    // Case: Anna's Mac invites Ben's phone into the shared group (another person).
    // Expected: Ben's phone has no send targets (Anna's Mac isn't one of Ben's devices) and
    // its kit has none; Anna's Mac has no target either.
    let d = tempfile::tempdir().unwrap();
    let anna = start_kind("Anna Mac", &d.path().join("a"), DeviceKind::Mac).await;
    anna.node.create_group(PW).await.unwrap();
    let ben = start_kind("Ben phone", &d.path().join("b"), DeviceKind::Iphone).await;
    browse_all(&[&anna, &ben]);
    let o = invite_and_accept(&anna, &ben, Some("Ben")).await;
    assert_eq!(o, lp_model::InviteOutcome::Joined);
    assert!(ben.node.send_targets().unwrap().is_empty());
    assert!(anna.node.send_targets().unwrap().is_empty());
    // Case: Ben's phone tries to send to Anna's Mac anyway.
    // Expected: NotFound (not one of Ben's devices) before anything is dialed.
    let r = ben
        .node
        .send_items(
            &anna.node.device_id(),
            vec![text_item(FavoriteKind::Text, "hi")],
            None,
        )
        .await;
    assert!(r.is_err(), "{r:?}");
    assert!(history(&anna).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn errors_before_and_without_a_connection() {
    // Case: 101 items; an empty text; a file that does not exist; the network not allowed;
    // the Mac shut down.
    // Expected: Invalid, Invalid, SourceMissing, NetworkNotAllowed, and an error (not a
    // refusal) for the unreachable Mac.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    let to = mac.node.device_id();
    let many: Vec<_> = (0..101)
        .map(|_| text_item(FavoriteKind::Text, "x"))
        .collect();
    assert!(matches!(
        phone.node.send_items(&to, many, None).await,
        Err(lp_model::CoreError::Invalid(_))
    ));
    assert!(matches!(
        phone
            .node
            .send_items(&to, vec![text_item(FavoriteKind::Text, "")], None)
            .await,
        Err(lp_model::CoreError::Invalid(_))
    ));
    let gone = d.path().join("nope.jpg");
    assert!(matches!(
        phone
            .node
            .send_items(
                &to,
                vec![file_item(FavoriteKind::Image, &gone, "image/jpeg")],
                None
            )
            .await,
        Err(lp_model::CoreError::SourceMissing)
    ));
    phone.node.set_network_allowed(false);
    assert!(matches!(
        phone
            .node
            .send_items(&to, vec![text_item(FavoriteKind::Text, "x")], None)
            .await,
        Err(lp_model::CoreError::NetworkNotAllowed)
    ));
    phone.node.set_network_allowed(true);
    mac.node.shutdown().await;
    let r = phone
        .node
        .send_items(&to, vec![text_item(FavoriteKind::Text, "x")], None)
        .await;
    assert!(r.is_err(), "{r:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_phone_in_the_background_can_still_send() {
    // Case: the phone's app is in the background (sessions wound down, nothing listening),
    // as when the share sheet starts it; it sends a text to the Mac.
    // Expected: Sent { stored: 1, failed: 0 }; the Mac's History has the text.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    phone.node.set_foreground(false);
    tokio::time::sleep(Duration::from_millis(900)).await;
    let out = phone
        .node
        .send_items(
            &mac.node.device_id(),
            vec![text_item(FavoriteKind::Code, "fn main() {}")],
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    let s = sent_clips(&mac);
    assert_eq!(s[0].kind, FavoriteKind::Code);
    assert_eq!(s[0].text, "fn main() {}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_route_survives_a_restart() {
    // Case: the phone dialed the Mac (route kept), then restarts, and sends before any
    // Bonjour result arrives.
    // Expected: the route is still there and the send works through it.
    let d = tempfile::tempdir().unwrap();
    let (mac, mut devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &mut devs[0];
    let mac_id = mac.node.device_id();
    // The phone records the route once its own dial to the Mac has succeeded, which can be a
    // moment after the Mac counts the connection (what my_devices waits for; slow on Windows CI).
    wait_until(10, "the phone kept the route to the Mac", || {
        phone
            .node
            .store()
            .sent_routes()
            .unwrap()
            .contains_key(&mac_id)
    })
    .await;
    let routes = phone.node.store().sent_routes().unwrap();
    assert_eq!(routes[&mac_id].endpoints, vec![mac.addr().await]);
    phone.restart(tuning()).await;
    let out = phone
        .node
        .send_items(
            &mac_id,
            vec![text_item(FavoriteKind::Text, "after restart")],
            None,
        )
        .await
        .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    let _ = phone.node.store().membership_log().unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_kit_has_the_macs_bonjour_name() {
    // Case (2026-12-15 report): the phone finds the Mac by Bonjour, under an address and its
    // .local name, and dials it (the address answers).
    // Expected: the kit's first endpoint for the Mac is name:port, then the address; its
    // instance is the Mac's; a kit send with no fresh browse still arrives (the name doesn't
    // resolve in this test, so through the address).
    let d = tempfile::tempdir().unwrap();
    let (mac, mut devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &mut devs[0];
    let mac_addr = mac.addr().await;
    phone.node.remove_static_peer(&mac_addr).unwrap();
    phone.restart(tuning()).await;
    let by_addr = mac.as_peer();
    let mut by_name = by_addr.clone();
    by_name.host = "no-such-mac-faveshare-test.local.".into();
    let port = by_addr.port;
    let instance = by_addr.instance_name.clone();
    phone.node.peers_changed(vec![by_addr, by_name]);
    wait_until(20, "the phone kept the Mac's name", || {
        kit(phone).targets[0].endpoints.len() == 2
    })
    .await;
    let k = kit(phone);
    assert_eq!(
        k.targets[0].endpoints,
        vec![
            format!("no-such-mac-faveshare-test.local:{port}"),
            mac_addr.clone()
        ]
    );
    assert_eq!(k.targets[0].instance, instance);
    let out = send_with_kit(
        &k,
        &mac.node.device_id(),
        &[],
        vec![text_item(FavoriteKind::Text, "by the kit alone")],
        None,
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
}

/// A free loopback port with nothing listening on it (dialing it is refused at once).
async fn closed_port() -> u16 {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    l.local_addr().unwrap().port()
}

/// After `after`, starts forwarding `127.0.0.1:<port>` to `target` (until the test ends).
fn forward_later(port: u16, target: String, after: Duration) {
    tokio::spawn(async move {
        tokio::time::sleep(after).await;
        let l = tokio::net::TcpListener::bind(("127.0.0.1", port))
            .await
            .unwrap();
        loop {
            let Ok((mut inbound, _)) = l.accept().await else {
                return;
            };
            let target = target.clone();
            tokio::spawn(async move {
                if let Ok(mut out) = tokio::net::TcpStream::connect(&target).await {
                    let _ = tokio::io::copy_bidirectional(&mut inbound, &mut out).await;
                }
            });
        }
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_first_dial_that_fails_at_once_is_retried_without_a_second_tap() {
    // Case: the share sheet sends a photo with a kit; the only address it has for the Mac
    //       refuses the first dial (as iOS does with "No route to host" right after the share
    //       extension starts) and starts answering 600 ms later. Connect timeout 2 s.
    // Expected: one send_with_kit call returns Sent { stored: 1, failed: 0 } (no error for the
    //           user to tap again), after at least 600 ms (so it did dial again), well inside
    //           the 5 s dial window; the Mac's History has the photo.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    let mut k = kit(phone);
    k.targets[0].endpoints.clear();
    let port = closed_port().await;
    forward_later(port, mac.addr().await, Duration::from_millis(600));
    let data = bytes(5, 50_000);
    let path = write(&d.path().join("x"), "first.png", &data);
    let started = std::time::Instant::now();
    let out = send_with_kit(
        &k,
        &mac.node.device_id(),
        &[format!("127.0.0.1:{port}")],
        vec![file_item(FavoriteKind::Image, &path, "image/png")],
        None,
        Duration::from_secs(2),
    )
    .await
    .unwrap();
    let took = started.elapsed();
    assert_eq!(
        out,
        SendOutcome::Sent {
            stored: 1,
            failed: 0
        }
    );
    assert!(took >= Duration::from_millis(600), "{took:?}");
    assert!(took < Duration::from_secs(4), "{took:?}");
    let c = &sent_clips(&mac)[0];
    assert_eq!(file_bytes(&mac, &c.id), data);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_address_that_never_answers_gives_up_after_the_dial_window() {
    // Case: a kit send to the Mac whose only address stays closed; connect timeout 400 ms,
    //       so the dial window is 1 s (redials after 250 ms and 500 ms more; the next 1 s
    //       pause would end past the window).
    // Expected: an error (shown as "Couldn't reach"), after at least 700 ms (it redialed)
    //           and under 2 s (it stopped at the window); nothing arrives on the Mac.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(d.path(), &[("iPhone", DeviceKind::Iphone)]).await;
    let phone = &devs[0];
    let mut k = kit(phone);
    k.targets[0].endpoints.clear();
    let port = closed_port().await;
    let started = std::time::Instant::now();
    let r = send_with_kit(
        &k,
        &mac.node.device_id(),
        &[format!("127.0.0.1:{port}")],
        vec![text_item(FavoriteKind::Text, "never")],
        None,
        Duration::from_millis(400),
    )
    .await;
    let took = started.elapsed();
    assert!(r.is_err(), "{r:?}");
    assert!(took >= Duration::from_millis(700), "{took:?}");
    assert!(took < Duration::from_secs(2), "{took:?}");
    assert!(sent_clips(&mac).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_answered_with_the_wrong_key_is_not_dialed_again() {
    // Case: a kit send meant for the PC, given only the Mac's address (it answers, but with
    //       the Mac's key); connect timeout 2 s (dial window 5 s).
    // Expected: an error right after the one handshake (under 1 s: no redial of an address
    //           that answered); nothing arrives on the Mac or the PC.
    let d = tempfile::tempdir().unwrap();
    let (mac, devs) = my_devices(
        d.path(),
        &[("PC", DeviceKind::Windows), ("iPhone", DeviceKind::Iphone)],
    )
    .await;
    let (pc, phone) = (&devs[0], &devs[1]);
    let mut k = kit(phone);
    for t in &mut k.targets {
        t.endpoints.clear();
    }
    let started = std::time::Instant::now();
    let r = send_with_kit(
        &k,
        &pc.node.device_id(),
        &[mac.addr().await],
        vec![text_item(FavoriteKind::Text, "for the pc")],
        None,
        Duration::from_secs(2),
    )
    .await;
    let took = started.elapsed();
    assert!(r.is_err(), "{r:?}");
    assert!(took < Duration::from_secs(1), "{took:?}");
    assert!(sent_clips(&mac).is_empty());
    assert!(sent_clips(pc).is_empty());
}
