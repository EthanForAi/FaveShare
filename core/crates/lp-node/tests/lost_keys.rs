//! A device whose keys were lost or replaced, end to end (real TCP on loopback, real Noise,
//! real SQLite).
//!
//! The field case (2026-12-02): the Mac App Store app and the direct download on one Mac kept
//! their keys under the same Keychain names. Each start of one replaced the other's key, so the
//! iPhone refused the App Store app ("device is not a member of this group") while that app
//! still listed the iPhone. Since 1.2.1 each device keeps its secrets under its own names
//! (`lp_crypto::DeviceSecrets`); a device that already lost its keys counts as removed, and
//! "Add my device" from another of my devices re-adds it under its new keys.

mod common;

use common::*;
use lp_crypto::SECRET_NAMES;
use lp_model::{CoreEvent, InviteOutcome, SyncStore};
use lp_node::Tuning;
use std::sync::Arc;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn fast() -> Tuning {
    let mut t = tuning();
    t.invite_answer_timeout = Duration::from_secs(3);
    t
}

async fn dev(name: &str, root: &std::path::Path) -> Dev {
    let d = Dev::start_with(name, &root.join(name), lp_node::Profile::Desktop, fast()).await;
    d.port().await;
    d
}

/// A device that shares `secrets` with another install (the other FaveShare app on the Mac).
async fn dev_sharing(
    name: &str,
    root: &std::path::Path,
    secrets: Arc<lp_crypto::MemorySecretStore>,
) -> Dev {
    let events = Arc::new(Recorder::default());
    let dir = root.join(name);
    let node = boot(
        name,
        &dir,
        lp_node::Profile::Desktop,
        fast(),
        secrets.clone(),
        events.clone(),
    )
    .await;
    let d = Dev {
        name: name.into(),
        dir,
        secrets,
        events,
        node,
        profile: lp_node::Profile::Desktop,
        tuning: fast(),
    };
    d.port().await;
    d
}

/// Tell every device about every other one, as Bonjour would.
fn browse(devs: &[&Dev]) {
    for d in devs {
        let others: Vec<_> = devs
            .iter()
            .filter(|o| !std::ptr::eq(**o, *d))
            .filter_map(|o| o.node.discovery_info().map(|_| o.as_peer()))
            .collect();
        d.node.peers_changed(others);
    }
}

fn txt(d: &Dev, key: &str) -> Option<String> {
    d.node
        .discovery_info()
        .unwrap()
        .txt
        .into_iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v)
}

fn code(d: &Dev) -> String {
    txt(d, "c").unwrap()
}

fn sees_nearby(of: &Dev, target: &Dev) -> Option<String> {
    let inst = target.node.discovery_info().unwrap().instance_name;
    of.node
        .nearby_devices()
        .into_iter()
        .find(|d| d.id == inst)
        .map(|d| d.id)
}

/// `inviter` adds `joiner` with "Add my device"; the joiner accepts. Returns the outcome the
/// inviter saw.
async fn add_my_device(inviter: &Dev, joiner: &Dev) -> InviteOutcome {
    browse(&[inviter, joiner]);
    let id = sees_nearby(inviter, joiner)
        .unwrap_or_else(|| panic!("{} does not see {} nearby", inviter.name, joiner.name));
    let out = inviter.node.invite_as(&id, true).await.unwrap();
    wait_until(10, "invitation shown", || {
        joiner.node.pending_invite().is_some()
    })
    .await;
    let p = joiner.node.pending_invite().unwrap();
    joiner
        .node
        .answer_invite(p.id, true, None)
        .await
        .unwrap()
        .unwrap();
    wait_until(15, "invitation answered", || {
        inviter
            .events
            .count(|e| matches!(e, CoreEvent::InviteAnswered { id, .. } if *id == out.id))
            > 0
    })
    .await;
    inviter
        .events
        .events()
        .into_iter()
        .find_map(|e| match e {
            CoreEvent::InviteAnswered { id, outcome, .. } if id == out.id => Some(outcome),
            _ => None,
        })
        .unwrap()
}

fn current_members(d: &Dev) -> usize {
    d.node
        .group_state()
        .unwrap()
        .members
        .iter()
        .filter(|m| !m.removed)
        .count()
}

fn removed(d: &Dev) -> bool {
    d.node.group_state().unwrap().removed
}

// Case: an iPhone and a Mac (the App Store app) are My devices; a second FaveShare app on the
// same Mac (the direct download, its own data folder and device id) shares the Mac's secret
// store. They start alternately: App Store app, direct download, App Store app (22:03-22:04 in
// the field logs), then once more each.
// Expected: the App Store app keeps its code (its key) at every start, stays a member (not
// removed), and notes written on the iPhone after the restarts reach it; the direct download
// has a code of its own that also stays the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_apps_sharing_one_keychain_keep_their_own_keys() {
    let root = tmp();
    let phone = dev("iPhone", root.path()).await;
    let shared = Arc::new(lp_crypto::MemorySecretStore::new());
    let mut store_app = dev_sharing("Mac App Store", root.path(), shared.clone()).await;
    assert_eq!(
        add_my_device(&phone, &store_app).await,
        InviteOutcome::Joined
    );
    let first = phone.note("before the restarts");
    wait_until(15, "first note on the Mac", || store_app.has(&first)).await;
    let store_code = code(&store_app);

    let mut direct = dev_sharing("Mac direct", root.path(), shared.clone()).await;
    let direct_code = code(&direct);
    assert_ne!(direct_code, store_code, "two devices, two keys");
    for round in 0..2 {
        store_app.restart(fast()).await;
        assert_eq!(
            code(&store_app),
            store_code,
            "App Store app keeps its key (round {round})"
        );
        direct.restart(fast()).await;
        assert_eq!(
            code(&direct),
            direct_code,
            "direct download keeps its key (round {round})"
        );
    }
    store_app.restart(fast()).await;
    assert_eq!(code(&store_app), store_code);
    assert!(!removed(&store_app));
    assert!(
        txt(&store_app, "g").is_some(),
        "still advertises My devices"
    );

    // The iPhone dials the Mac's new address (Bonjour would tell it) and syncs.
    browse(&[&phone, &store_app]);
    let after = phone.note("after the restarts");
    wait_until(20, "note after the restarts on the Mac", || {
        store_app.has(&after)
    })
    .await;
    let back = store_app.note("from the Mac after the restarts");
    wait_until(20, "note from the Mac on the iPhone", || phone.has(&back)).await;
    for d in [&phone, &store_app, &direct] {
        d.node.shutdown().await;
    }
}

// Case: a Mac whose secrets are under the names used before 1.2.1 (no device part) and that
// is one of my devices; it starts with this version.
// Expected: same code (key) as before, still a member and not removed, syncing both ways; the
// old items stay in the store.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_upgrade_keeps_the_keys_and_the_group() {
    let root = tmp();
    let phone = dev("iPhone", root.path()).await;
    let mut mac = dev("Mac", root.path()).await;
    assert_eq!(add_my_device(&phone, &mac).await, InviteOutcome::Joined);
    let before = code(&mac);
    mac.node.shutdown().await;
    // Put the Mac's secrets back under the old names, as an older build left them.
    let hex = mac.node.device_id().to_hex();
    let mut moved = 0;
    for name in SECRET_NAMES {
        let scoped = format!("{name}.{hex}");
        if let Some(v) = lp_crypto::SecretStore::get(mac.secrets.as_ref(), &scoped).unwrap() {
            lp_crypto::SecretStore::set(mac.secrets.as_ref(), name, &v).unwrap();
            lp_crypto::SecretStore::delete(mac.secrets.as_ref(), &scoped).unwrap();
            moved += 1;
        }
    }
    assert!(moved >= 2, "identity and group configuration");
    mac.restart(fast()).await;
    assert_eq!(code(&mac), before, "same key after the upgrade");
    assert!(!removed(&mac) && mac.in_group());
    assert!(
        lp_crypto::SecretStore::get(mac.secrets.as_ref(), "lp.identity")
            .unwrap()
            .is_some()
    );
    browse(&[&phone, &mac]);
    let n = phone.note("after the upgrade");
    wait_until(20, "note on the Mac", || mac.has(&n)).await;
    let m = mac.note("from the upgraded Mac");
    wait_until(20, "note on the iPhone", || phone.has(&m)).await;
    phone.node.shutdown().await;
    mac.node.shutdown().await;
}

// Case: a Mac in My devices with the iPhone loses its keys (its identity is gone from the
// secret store; data folder kept) and starts again; then the iPhone uses "Add my device" on it;
// then the Mac starts once more.
// Expected:
// - after the loss: the Mac counts as removed (it stops advertising My devices' tag); it still
//   has its favorites; the iPhone lists it nearby and the Mac lists the iPhone;
// - "Add my device": Joined; the Mac is not removed and in the group; both list two current
//   members (the Mac once); the iPhone's log removed and re-added the Mac exactly once;
// - notes sync both ways, the Mac's earlier favorites are still there;
// - after one more restart the Mac is still a member with the same code.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_keys_count_as_removed_and_add_my_device_brings_the_device_back() {
    let root = tmp();
    let phone = dev("iPhone", root.path()).await;
    let mut mac = dev("Mac", root.path()).await;
    assert_eq!(add_my_device(&phone, &mac).await, InviteOutcome::Joined);
    let old = mac.note("written on the Mac before");
    wait_until(15, "Mac note on the iPhone", || phone.has(&old)).await;
    let old_code = code(&mac);
    mac.node.shutdown().await;
    let hex = mac.node.device_id().to_hex();
    lp_crypto::SecretStore::delete(mac.secrets.as_ref(), &format!("lp.identity.{hex}")).unwrap();
    mac.restart(fast()).await;

    assert_ne!(code(&mac), old_code, "a new key");
    assert!(removed(&mac), "lost keys count as removed");
    assert_eq!(txt(&mac, "g"), None, "no My devices tag");
    assert!(mac.has(&old), "favorites kept");
    browse(&[&phone, &mac]);
    assert!(
        sees_nearby(&phone, &mac).is_some(),
        "the iPhone can add it again"
    );
    assert!(
        sees_nearby(&mac, &phone).is_some(),
        "the Mac sees the iPhone"
    );

    assert_eq!(add_my_device(&phone, &mac).await, InviteOutcome::Joined);
    wait_until(10, "Mac in the group again", || {
        !removed(&mac) && mac.in_group()
    })
    .await;
    assert_eq!(current_members(&phone), 2);
    assert_eq!(current_members(&mac), 2);
    let log = phone.node.store().membership_log().unwrap();
    let mac_id = mac.node.device_id();
    let removes = log
        .iter()
        .filter(|e| matches!(e.op, lp_model::MemberOp::Remove { device } if device == mac_id))
        .count();
    let adds = log
        .iter()
        .filter(|e| matches!(e.op, lp_model::MemberOp::Add { device, .. } if device == mac_id))
        .count();
    assert_eq!((removes, adds), (1, 2));

    browse(&[&phone, &mac]);
    let n = phone.note("after re-adding");
    wait_until(20, "note on the Mac", || mac.has(&n)).await;
    let m = mac.note("from the re-added Mac");
    wait_until(20, "note on the iPhone", || phone.has(&m)).await;
    assert!(mac.has(&old));

    let new_code = code(&mac);
    mac.restart(fast()).await;
    assert_eq!(code(&mac), new_code);
    assert!(!removed(&mac) && mac.in_group());
    phone.node.shutdown().await;
    mac.node.shutdown().await;
}
