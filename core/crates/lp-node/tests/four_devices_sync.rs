//! Data sync across four devices: two Macs (Profile::Desktop, full copies of files) and two
//! iPhones (Profile::Phone, large files on demand), as one person and as two people (Alice =
//! Mac 1 + iPhone 1, Bob = Mac 2 + iPhone 2). Real TCP on loopback, real crypto, real SQLite.
//!
//! Device order in every `Vec<Dev>` here: [Mac 1, Mac 2, iPhone 1, iPhone 2].

mod common;

use common::*;
use lp_model::{FavoriteKind, RecordId, SyncStore, PHONE_AUTO_DOWNLOAD_BYTES};
use lp_node::Profile;
use lp_store::{ConflictChoice, LocalState, NewClip};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

const M1: usize = 0;
const M2: usize = 1;
const P1: usize = 2;
const P2: usize = 3;

/// Large test file: above the 1 MB phone threshold the file tests set.
const BIG: usize = 2 * 1024 * 1024 + 4096;
/// Small test file: below it.
const SMALL: usize = 100_000;

/// Start Mac 1, Mac 2, iPhone 1, iPhone 2 (not grouped). With `taps`, every device records its
/// plaintext frames.
async fn start_four(root: &Path, taps: bool) -> (Vec<Dev>, Vec<Arc<FrameLog>>) {
    let mut devs = Vec::new();
    let mut logs = Vec::new();
    for (name, profile) in [
        ("Mac 1", Profile::Desktop),
        ("Mac 2", Profile::Desktop),
        ("iPhone 1", Profile::Phone),
        ("iPhone 2", Profile::Phone),
    ] {
        let mut t = tuning();
        if taps {
            let log = Arc::new(FrameLog::default());
            t.frame_tap = Some(log.clone());
            logs.push(log);
        }
        let d = Dev::start_with(name, &root.join(name), profile, t).await;
        d.port().await;
        devs.push(d);
    }
    (devs, logs)
}

/// One person: Mac 1 founds the group, the other three join it as "my devices" through Mac 1
/// (star: each of them is connected to Mac 1 only).
async fn one_person(root: &Path) -> Vec<Dev> {
    let (devs, _) = start_four(root, false).await;
    link_one_person(&devs).await;
    devs
}

async fn link_one_person(devs: &[Dev]) {
    devs[M1].node.create_group(PW).await.unwrap();
    for d in &devs[1..] {
        d.join_mine(&devs[M1], PW).await.unwrap();
    }
    // Both ends count a connection on their own: wait for Mac 1's three and each device's one,
    // or a check right after this can still read 0 on the joiner's side.
    wait_until(15, "all three connected to Mac 1", || {
        devs[M1].online() == 3 && devs[1..].iter().all(|d| d.online() >= 1)
    })
    .await;
}

/// Connect every pair directly (static peers), so any device can reach any other.
async fn mesh(devs: &[Dev]) {
    for i in 1..devs.len() {
        for j in (i + 1)..devs.len() {
            devs[i].node.add_static_peer(&devs[j].addr().await).unwrap();
        }
    }
    wait_until(15, "full mesh", || devs.iter().all(|d| d.online() == 3)).await;
}

/// Two people in one Team: Alice (Mac 1 founds the Team, iPhone 1 is her device) and Bob (Mac 2
/// joins through Mac 1 as a new person, iPhone 2 joins through Mac 2 as Bob's device).
async fn two_people(root: &Path) -> Vec<Dev> {
    let (devs, _) = start_four(root, false).await;
    let (m1, m2, p1, p2) = (&devs[M1], &devs[M2], &devs[P1], &devs[P2]);
    m1.node.create_team(PW, Some("Alice")).await.unwrap();
    p1.join_mine(m1, PW).await.unwrap();
    m2.node
        .join_as(
            &m1.addr().await,
            PW,
            lp_node::JoinChoice::NewPerson {
                name: Some("Bob".into()),
            },
        )
        .await
        .unwrap();
    // Bob's own device: an "Add my device" invite from Bob's Mac.
    let code = m2.node.new_invite(true).unwrap().code;
    p2.node
        .join_with_invite(&m2.addr().await, &code, None)
        .await
        .unwrap();
    wait_until(15, "Mac 1 has Mac 2 and iPhone 1", || m1.online() == 2).await;
    wait_until(15, "Mac 2 has Mac 1 and iPhone 2", || m2.online() == 2).await;
    devs
}

fn set_phone_mb(d: &Dev, mb: i64) {
    let mut s = d.node.store().settings().unwrap();
    s.phone_auto_download_mb = mb;
    d.node.store().update_settings(&s).unwrap();
    d.node.notify_assets_changed();
}

fn person(d: &Dev) -> lp_model::DeviceId {
    d.node.group_state().unwrap().my_person
}

fn note_in(d: &Dev, body: &str, col: Option<RecordId>) -> RecordId {
    d.node
        .store()
        .create_text(FavoriteKind::Text, None, body, col)
        .unwrap()
}

fn import(
    d: &Dev,
    root: &Path,
    name: &str,
    seed: u64,
    len: usize,
    col: Option<RecordId>,
) -> RecordId {
    let p = root.join(name);
    std::fs::write(&p, bytes(seed, len)).unwrap();
    d.node
        .store()
        .import_file(&p, None, col)
        .unwrap()
        .favorite_id
}

fn local(d: &Dev, id: &RecordId) -> LocalState {
    // Not there yet counts as "no file here".
    d.node.store().local_state(id).unwrap_or(LocalState::None)
}

fn file_bytes(d: &Dev, id: &RecordId) -> Option<Vec<u8>> {
    let p = d.node.store().favorite_file_path(id).ok()??;
    std::fs::read(p).ok()
}

fn trash_len(d: &Dev) -> usize {
    d.node.store().trash(lp_model::wall_ms()).unwrap().len()
}

fn pinned(d: &Dev, id: &RecordId) -> Option<bool> {
    d.node.store().favorite(id).ok().map(|f| f.summary.pinned)
}

fn tags(d: &Dev, id: &RecordId) -> Vec<String> {
    let mut t = d.node.store().favorite(id).unwrap().tags;
    t.sort();
    t
}

fn collection_of(d: &Dev, id: &RecordId) -> Option<RecordId> {
    d.node
        .store()
        .favorite(id)
        .ok()
        .and_then(|f| f.summary.collection)
}

/// The collection tree as (id, name, parent, team), sorted by name.
fn tree(d: &Dev) -> Vec<(RecordId, String, Option<RecordId>, bool)> {
    let mut v: Vec<_> = d
        .node
        .store()
        .collections()
        .unwrap()
        .into_iter()
        .map(|c| (c.id, c.name, c.parent, c.team))
        .collect();
    v.sort_by(|a, b| a.1.cmp(&b.1));
    v
}

fn all_live(devs: &[Dev], ids: &[RecordId]) -> bool {
    devs.iter().all(|d| ids.iter().all(|id| d.is_live(id)))
}

fn idle(d: &Dev) -> bool {
    d.node.sync_status().unwrap().pending_changes == 0
}

async fn shutdown(devs: &[Dev]) {
    for d in devs {
        d.node.shutdown().await;
    }
}

// ================================================================== one person: notes

// Case: one person, star topology (Mac 2, iPhone 1, iPhone 2 joined through Mac 1); each of the
// four devices creates 3 notes "<device> note <n>".
// Expected: every device holds exactly 12 live favorites, each of the 12 ids with its exact
// title on all four; all four share the same person.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_device_creates_notes_and_all_four_converge() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let p = person(&devs[M1]);
    for d in &devs {
        assert_eq!(person(d), p, "{} same person", d.name);
    }
    let mut ids = Vec::new();
    for d in &devs {
        for n in 0..3 {
            ids.push((
                d.note(&format!("{} note {n}", d.name)),
                format!("{} note {n}", d.name),
            ));
        }
    }
    let only: Vec<_> = ids.iter().map(|(i, _)| *i).collect();
    wait_until(15, "12 notes everywhere", || all_live(&devs, &only)).await;
    for d in &devs {
        assert_eq!(d.live_count(), 12, "{}", d.name);
        for (id, t) in &ids {
            assert_eq!(d.title(id).as_deref(), Some(t.as_str()), "{}", d.name);
        }
    }
    shutdown(&devs).await;
}

// Case: one person, full mesh. Mac 2, iPhone 1 and iPhone 2 go offline (network off); each of
// the four creates 2 notes while apart; they come back in the order iPhone 2, Mac 2, iPhone 1.
// Expected: while apart each device holds only its own 2 notes, i.e.
// live_count 2 on each; after all are back every device has the same 8 notes with exact titles.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn notes_made_while_partitioned_converge_whatever_the_reconnect_order() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    mesh(&devs).await;
    for i in [M2, P1, P2] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "all apart", || devs.iter().all(|d| d.online() == 0)).await;
    let mut ids = Vec::new();
    for d in &devs {
        for n in 0..2 {
            let t = format!("offline {} {n}", d.name);
            ids.push((d.note(&t), t));
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    for d in &devs {
        assert_eq!(d.live_count(), 2, "{} only its own while apart", d.name);
    }
    for i in [P2, M2, P1] {
        devs[i].node.set_network_allowed(true);
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let only: Vec<_> = ids.iter().map(|(i, _)| *i).collect();
    wait_until(20, "8 notes everywhere", || all_live(&devs, &only)).await;
    for d in &devs {
        assert_eq!(d.live_count(), 8, "{}", d.name);
        for (id, t) in &ids {
            assert_eq!(d.title(id).as_deref(), Some(t.as_str()));
        }
    }
    shutdown(&devs).await;
}

// Case: one person, star. Mac 2 and iPhone 1 shut down (process ends); Mac 1 and iPhone 2 each
// add a note; iPhone 1 restarts first (it reconnects to Mac 1 by its static peer), adds a
// note, then Mac 2 restarts.
// Expected: all three notes on all four devices with exact titles; each live_count is 3.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn devices_shut_down_and_restarted_in_turn_catch_up() {
    let root = tmp();
    let mut devs = one_person(root.path()).await;
    devs[M2].node.shutdown().await;
    devs[P1].node.shutdown().await;
    wait_until(10, "Mac 1 sees only iPhone 2", || devs[M1].online() == 1).await;
    let a = devs[M1].note("while two were off (Mac 1)");
    let b = devs[P2].note("while two were off (iPhone 2)");
    devs[P1].restart(tuning()).await;
    let c = devs[P1].note("iPhone 1 is back");
    devs[M2].restart(tuning()).await;
    wait_until(20, "all three everywhere", || all_live(&devs, &[a, b, c])).await;
    for d in &devs {
        assert_eq!(d.live_count(), 3, "{}", d.name);
    }
    assert_eq!(devs[M2].title(&c).as_deref(), Some("iPhone 1 is back"));
    assert_eq!(
        devs[P1].title(&b).as_deref(),
        Some("while two were off (iPhone 2)")
    );
    shutdown(&devs).await;
}

// Case: one person, star (iPhone 2 is only ever connected to Mac 1). iPhone 1 creates a note,
// edits its title, tags it and pins it.
// Expected: iPhone 2 has exactly 1 online peer (Mac 1) throughout, yet ends with the note
// titled "Relayed (edited)", tags ["school"], pinned.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone2_connected_only_to_mac1_gets_phone1_changes_by_relay() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let (p1, p2) = (&devs[P1], &devs[P2]);
    assert_eq!(p2.online(), 1);
    assert_eq!(p2.node.static_peers().unwrap(), vec![devs[M1].addr().await]);
    let id = p1.note("Relayed");
    wait_until(10, "on iPhone 2", || p2.has(&id)).await;
    p1.node
        .store()
        .update(&id, Some("Relayed (edited)"), None, None)
        .unwrap();
    p1.node.store().set_tags(&id, &["school".into()]).unwrap();
    p1.node.store().set_pinned(&id, true).unwrap();
    wait_until(10, "edits on iPhone 2", || {
        p2.title(&id).as_deref() == Some("Relayed (edited)")
            && pinned(p2, &id) == Some(true)
            && tags(p2, &id) == vec!["school".to_string()]
    })
    .await;
    assert_eq!(p2.online(), 1, "still only Mac 1");
    shutdown(&devs).await;
}

// Case: a chain: Mac 2 joins through Mac 1, iPhone 1 joins through Mac 2, iPhone 2 joins
// through Mac 1 (iPhone 1 — Mac 2 — Mac 1 — iPhone 2). iPhone 1 and iPhone 2 each add a note.
// Expected: each phone gets the other's note over two hops; every device has exactly 2.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_hop_relay_along_a_chain() {
    let root = tmp();
    let (devs, _) = start_four(root.path(), false).await;
    let (m1, m2, p1, p2) = (&devs[M1], &devs[M2], &devs[P1], &devs[P2]);
    m1.node.create_group(PW).await.unwrap();
    m2.join_mine(m1, PW).await.unwrap();
    p1.join_mine(m2, PW).await.unwrap();
    p2.join_mine(m1, PW).await.unwrap();
    wait_until(10, "chain up", || {
        m1.online() == 2 && m2.online() == 2 && p1.online() >= 1 && p2.online() >= 1
    })
    .await;
    assert_eq!(p1.online(), 1);
    assert_eq!(p2.online(), 1);
    let a = p1.note("from the end of the chain");
    let b = p2.note("from the other end");
    wait_until(15, "both everywhere", || all_live(&devs, &[a, b])).await;
    for d in &devs {
        assert_eq!(d.live_count(), 2);
    }
    shutdown(&devs).await;
}

// ================================================================== conflicts and races

// Case: one person, star. A note synced to all; both phones go offline; iPhone 1 sets the title
// "Plan (iPhone 1)", iPhone 2 "Plan (iPhone 2)"; both come back.
// Expected: all four show the identical non-empty conflict list (one title conflict) and the
// identical live title, which is one of the two edits; after Mac 2 resolves with choice A the
// conflict list is empty on all four and all show that same title.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_phone_edits_give_the_same_conflict_on_all_four() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[M1].note("Plan");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "phones apart", || devs[M1].online() == 1).await;
    devs[P1]
        .node
        .store()
        .update(&id, Some("Plan (iPhone 1)"), None, None)
        .unwrap();
    devs[P2]
        .node
        .store()
        .update(&id, Some("Plan (iPhone 2)"), None, None)
        .unwrap();
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(true);
    }
    wait_until(15, "conflict on all four, identical", || {
        let c0 = devs[M1].node.store().conflicts(&id).unwrap();
        !c0.is_empty()
            && devs
                .iter()
                .all(|d| d.node.store().conflicts(&id).unwrap() == c0)
    })
    .await;
    assert_eq!(devs[M1].node.store().conflicts(&id).unwrap().len(), 1);
    let t = devs[M1].title(&id).unwrap();
    assert!(t == "Plan (iPhone 1)" || t == "Plan (iPhone 2)", "{t}");
    for d in &devs {
        assert_eq!(d.title(&id).as_deref(), Some(t.as_str()), "{}", d.name);
    }
    devs[M2]
        .node
        .store()
        .resolve_conflict(&id, ConflictChoice::A)
        .unwrap();
    wait_until(15, "resolved everywhere", || {
        devs.iter()
            .all(|d| d.node.store().conflicts(&id).unwrap().is_empty())
    })
    .await;
    for d in &devs {
        assert_eq!(d.title(&id).as_deref(), Some(t.as_str()), "{}", d.name);
    }
    shutdown(&devs).await;
}

// Case: as above, but the body is edited concurrently on Mac 2 and iPhone 1 (both offline) and
// iPhone 2 resolves with KeepBoth.
// Expected: identical conflict on all four; KeepBoth returns a new favorite id; afterwards no
// conflicts anywhere, every device has 2 live favorites, and the two bodies are exactly
// {"body Mac 2", "body iPhone 1"} across the pair on every device.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keep_both_on_a_phone_makes_the_same_copy_on_all_four() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[P2].note("body original");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    for i in [M2, P1] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "apart", || devs[M1].online() == 1).await;
    devs[M2]
        .node
        .store()
        .update(&id, None, Some("body Mac 2"), None)
        .unwrap();
    devs[P1]
        .node
        .store()
        .update(&id, None, Some("body iPhone 1"), None)
        .unwrap();
    for i in [M2, P1] {
        devs[i].node.set_network_allowed(true);
    }
    wait_until(15, "conflict on all four", || {
        let c0 = devs[P2].node.store().conflicts(&id).unwrap();
        !c0.is_empty()
            && devs
                .iter()
                .all(|d| d.node.store().conflicts(&id).unwrap() == c0)
    })
    .await;
    let copy = devs[P2]
        .node
        .store()
        .resolve_conflict(&id, ConflictChoice::KeepBoth)
        .unwrap()
        .expect("a copy");
    wait_until(15, "copy everywhere, no conflicts", || {
        all_live(&devs, &[id, copy])
            && devs
                .iter()
                .all(|d| d.node.store().conflicts(&id).unwrap().is_empty())
    })
    .await;
    for d in &devs {
        assert_eq!(d.live_count(), 2);
        let mut bodies = vec![
            d.node.store().favorite(&id).unwrap().body.unwrap(),
            d.node.store().favorite(&copy).unwrap().body.unwrap(),
        ];
        bodies.sort();
        assert_eq!(
            bodies,
            vec!["body Mac 2".to_string(), "body iPhone 1".to_string()],
            "{}",
            d.name
        );
    }
    shutdown(&devs).await;
}

// Case: phones offline; iPhone 1 edits the title to "Edited on iPhone 1", iPhone 2 deletes the
// note; both come back; then Mac 2 restores it from Recently Deleted.
// Expected (delete vs concurrent edit: stays deleted with the edit merged in): after reconnect
// the note is not live on any of the four and each trash holds exactly 1 item; after the
// restore it is live on all four titled "Edited on iPhone 1" and every trash is empty.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn edit_on_one_phone_races_delete_on_the_other() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[M1].note("Original");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "phones apart", || devs[M1].online() == 1).await;
    devs[P1]
        .node
        .store()
        .update(&id, Some("Edited on iPhone 1"), None, None)
        .unwrap();
    devs[P2].node.store().delete(&[id]).unwrap();
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(true);
    }
    wait_until(15, "deleted everywhere with the edit merged", || {
        devs.iter()
            .all(|d| !d.is_live(&id) && d.title(&id).as_deref() == Some("Edited on iPhone 1"))
    })
    .await;
    for d in &devs {
        assert_eq!(trash_len(d), 1, "{}", d.name);
    }
    devs[M2].node.store().restore(&[id]).unwrap();
    wait_until(15, "restored everywhere", || all_live(&devs, &[id])).await;
    for d in &devs {
        assert_eq!(d.title(&id).as_deref(), Some("Edited on iPhone 1"));
        assert_eq!(trash_len(d), 0);
    }
    shutdown(&devs).await;
}

// Case: iPhone 1 deletes a note; every device sees it in the trash; iPhone 2 restores it;
// then Mac 2 deletes and Mac 1 purges it.
// Expected: trash 1 on all four after the delete; live with trash 0 on all four after the
// restore; after the purge favorite_record is purged on all four, nothing live, trash 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn delete_restore_purge_across_four() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[M1].note("To trash and back");
    let keep = devs[M1].note("Stays");
    wait_until(10, "synced", || all_live(&devs, &[id, keep])).await;
    devs[P1].node.store().delete(&[id]).unwrap();
    wait_until(10, "in every trash", || {
        devs.iter().all(|d| trash_len(d) == 1)
    })
    .await;
    devs[P2].node.store().restore(&[id]).unwrap();
    wait_until(10, "restored everywhere", || {
        all_live(&devs, &[id]) && devs.iter().all(|d| trash_len(d) == 0)
    })
    .await;
    devs[M2].node.store().delete(&[id]).unwrap();
    wait_until(10, "deleted on Mac 1", || !devs[M1].is_live(&id)).await;
    devs[M1].node.store().purge(&[id]).unwrap();
    wait_until(10, "purged everywhere", || {
        devs.iter().all(|d| {
            d.node
                .store()
                .favorite_record(&id)
                .unwrap()
                .is_some_and(|f| f.purged)
        })
    })
    .await;
    for d in &devs {
        assert_eq!(trash_len(d), 0, "{}", d.name);
        assert_eq!(d.live_count(), 1);
        assert!(d.is_live(&keep));
    }
    shutdown(&devs).await;
}

// Case: iPhone 2 goes offline and edits a note's title; meanwhile Mac 1 deletes and purges
// it; iPhone 2 comes back.
// Expected (purged dominates): the note is purged on all four (record purged, not live),
// the offline edit does not bring it back; live_count 0 everywhere.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn purge_beats_an_offline_edit() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[M2].note("Going away");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    devs[P2].node.set_network_allowed(false);
    wait_until(10, "apart", || devs[M1].online() == 2).await;
    devs[P2]
        .node
        .store()
        .update(&id, Some("Edited offline"), None, None)
        .unwrap();
    devs[M1].node.store().delete(&[id]).unwrap();
    devs[M1].node.store().purge(&[id]).unwrap();
    devs[P2].node.set_network_allowed(true);
    wait_until(15, "purged on all four", || {
        devs.iter().all(|d| {
            d.node
                .store()
                .favorite_record(&id)
                .unwrap()
                .is_some_and(|f| f.purged)
        })
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for d in &devs {
        assert!(!d.is_live(&id));
        assert_eq!(d.live_count(), 0, "{}", d.name);
    }
    shutdown(&devs).await;
}

// Case: phones offline; iPhone 1 adds tag "red", iPhone 2 adds tag "blue" to the same note;
// both come back; then Mac 2 (having seen both) removes "red".
// Expected (add-wins observed-remove set): ["blue", "red"] on all four, then ["blue"] on all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_tags_union_then_remove_on_all_four() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[M1].note("Tagged");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "apart", || devs[M1].online() == 1).await;
    devs[P1]
        .node
        .store()
        .set_tags(&id, &["red".into()])
        .unwrap();
    devs[P2]
        .node
        .store()
        .set_tags(&id, &["blue".into()])
        .unwrap();
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(true);
    }
    let both = vec!["blue".to_string(), "red".to_string()];
    wait_until(15, "union everywhere", || {
        devs.iter().all(|d| tags(d, &id) == both)
    })
    .await;
    devs[M2]
        .node
        .store()
        .set_tags(&id, &["blue".into()])
        .unwrap();
    wait_until(15, "red removed everywhere", || {
        devs.iter()
            .all(|d| tags(d, &id) == vec!["blue".to_string()])
    })
    .await;
    shutdown(&devs).await;
}

// Case: iPhone 1 pins a note; then phones offline: iPhone 2 unpins it, iPhone 1 unpins it, then
// iPhone 2 pins it again (the last write; setting the value it already has writes nothing);
// both come back.
// Expected: pinned on all four after the first pin; after the concurrent writes all four show
// the identical value, which is iPhone 2's later write (pinned = true).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn favorite_pins_sync_and_converge() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[M1].note("Pin me");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    devs[P1].node.store().set_pinned(&id, true).unwrap();
    wait_until(10, "pinned everywhere", || {
        devs.iter().all(|d| pinned(d, &id) == Some(true))
    })
    .await;
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "apart", || devs[M1].online() == 1).await;
    devs[P2].node.store().set_pinned(&id, false).unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    devs[P1].node.store().set_pinned(&id, false).unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    devs[P2].node.store().set_pinned(&id, true).unwrap();
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(true);
    }
    let r = tokio::time::timeout(Duration::from_secs(15), async {
        while !devs.iter().all(|d| pinned(d, &id) == Some(true)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let got: Vec<_> = devs.iter().map(|d| pinned(d, &id)).collect();
    assert!(r.is_ok(), "same pin everywhere: {got:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    for d in &devs {
        assert_eq!(pinned(d, &id), Some(true), "{}", d.name);
    }
    shutdown(&devs).await;
}

// ================================================================== collections, one person

// Case: iPhone 2 creates "Home" and "Kitchen" inside it; Mac 2 moves a note into Kitchen;
// iPhone 1 renames Kitchen to "Cooking"; Mac 1 moves "Cooking" to the top level.
// Expected: the identical tree on all four at each step: [Home (top), Kitchen (in Home)] →
// [Cooking (in Home), Home] → [Cooking (top), Home]; the note is in that collection on all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nested_collections_move_and_rename_converge() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let s = devs[P2].node.store();
    let home = s.create_collection("Home", None).unwrap();
    let kitchen = s.create_collection("Kitchen", Some(home)).unwrap();
    let id = devs[M2].note("Soup recipe");
    wait_until(10, "tree everywhere", || {
        devs.iter().all(|d| {
            tree(d)
                == vec![
                    (home, "Home".into(), None, false),
                    (kitchen, "Kitchen".into(), Some(home), false),
                ]
        }) && all_live(&devs, &[id])
    })
    .await;
    devs[M2].node.store().move_to(&[id], Some(kitchen)).unwrap();
    wait_until(10, "moved everywhere", || {
        devs.iter().all(|d| collection_of(d, &id) == Some(kitchen))
    })
    .await;
    devs[P1]
        .node
        .store()
        .rename_collection(&kitchen, "Cooking")
        .unwrap();
    wait_until(10, "renamed everywhere", || {
        devs.iter().all(|d| {
            tree(d)
                == vec![
                    (kitchen, "Cooking".into(), Some(home), false),
                    (home, "Home".into(), None, false),
                ]
        })
    })
    .await;
    devs[M1]
        .node
        .store()
        .set_collection_parent(&kitchen, None)
        .unwrap();
    wait_until(10, "re-parented everywhere", || {
        devs.iter().all(|d| {
            tree(d)
                == vec![
                    (kitchen, "Cooking".into(), None, false),
                    (home, "Home".into(), None, false),
                ]
        })
    })
    .await;
    for d in &devs {
        assert_eq!(collection_of(d, &id), Some(kitchen));
    }
    shutdown(&devs).await;
}

// Case: collections A and B at top level; phones offline; iPhone 1 moves A into B, iPhone 2
// moves B into A (a cycle once merged); both come back.
// Expected: all four show the identical tree with exactly one of A, B inside the other and the
// other at the top level (the earlier move is undone; here iPhone 2's later move B→A stays).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_collection_moves_that_make_a_cycle_repair_identically() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let s = devs[M1].node.store();
    let a = s.create_collection("A", None).unwrap();
    let b = s.create_collection("B", None).unwrap();
    wait_until(10, "both everywhere", || {
        devs.iter().all(|d| tree(d).len() == 2)
    })
    .await;
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "apart", || devs[M1].online() == 1).await;
    devs[P1]
        .node
        .store()
        .set_collection_parent(&a, Some(b))
        .unwrap();
    tokio::time::sleep(Duration::from_millis(20)).await;
    devs[P2]
        .node
        .store()
        .set_collection_parent(&b, Some(a))
        .unwrap();
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(true);
    }
    let r = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            let t0 = tree(&devs[M1]);
            if devs.iter().all(|d| tree(d) == t0) && t0.iter().any(|c| c.2.is_some()) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await;
    let got: Vec<_> = devs
        .iter()
        .map(|d| (tree(d), d.node.sync_status().unwrap().pending_changes))
        .collect();
    assert!(r.is_ok(), "identical tree with both moves seen: {got:?}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    let t0 = tree(&devs[M1]);
    for d in &devs {
        assert_eq!(tree(d), t0, "{}", d.name);
    }
    assert_eq!(
        t0,
        vec![
            (a, "A".into(), None, false),
            (b, "B".into(), Some(a), false)
        ]
    );
    shutdown(&devs).await;
}

// Case: iPhone 1 deletes a collection with its contents (2 notes inside, created on Mac 2).
// Expected: on all four the collection is gone (tree empty), both notes are in the trash
// (trash 2, not live), live_count 0.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_a_collection_with_contents_reaches_all_four() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let col = devs[M2]
        .node
        .store()
        .create_collection("Old", None)
        .unwrap();
    let a = note_in(&devs[M2], "old 1", Some(col));
    let b = note_in(&devs[M2], "old 2", Some(col));
    wait_until(10, "synced", || all_live(&devs, &[a, b])).await;
    devs[P1].node.store().delete_collection(&col, true).unwrap();
    wait_until(10, "gone everywhere", || {
        devs.iter()
            .all(|d| tree(d).is_empty() && !d.is_live(&a) && !d.is_live(&b))
    })
    .await;
    for d in &devs {
        assert_eq!(trash_len(d), 2, "{}", d.name);
        assert_eq!(d.live_count(), 0);
    }
    shutdown(&devs).await;
}

// ================================================================== two people

// Case: Alice (Mac 1 + iPhone 1) and Bob (Mac 2 + iPhone 2). Alice's iPhone and Bob's Mac each
// create an Only me note (no collection).
// Expected: persons: Mac 1 = iPhone 1, Mac 2 = iPhone 2, Alice ≠ Bob. Alice's note on Mac 1 and
// iPhone 1 only; Bob's on Mac 2 and iPhone 2 only (live_count 1 on each device).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_me_notes_stay_with_their_person() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let (m1, m2, p1, p2) = (&devs[M1], &devs[M2], &devs[P1], &devs[P2]);
    assert_eq!(person(m1), person(p1));
    assert_eq!(person(m2), person(p2));
    assert_ne!(person(m1), person(m2));
    let alice = p1.note("Alice only");
    let bob = m2.note("Bob only");
    wait_until(10, "Alice's on Mac 1", || m1.has(&alice)).await;
    wait_until(10, "Bob's on iPhone 2", || p2.has(&bob)).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(!m2.has(&alice) && !p2.has(&alice));
    assert!(!m1.has(&bob) && !p1.has(&bob));
    for d in &devs {
        assert_eq!(d.live_count(), 1, "{}", d.name);
    }
    shutdown(&devs).await;
}

// Case: Alice's Mac creates Team collection "Family" with a note; Bob's iPhone adds a note to
// it; Alice's iPhone edits Bob's note's title.
// Expected: both notes on all four; the edit "Groceries (Alice)" reaches all four including
// Bob's iPhone (connected only to Bob's Mac); "Family" is team = true on all four.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_collection_reaches_all_four_both_ways() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let s = devs[M1].node.store();
    let fam = s.create_collection("Family", None).unwrap();
    s.set_collection_team(&fam, true).unwrap();
    let a = note_in(&devs[M1], "Holiday plan", Some(fam));
    wait_until(10, "Alice's team note on Bob's phone", || devs[P2].has(&a)).await;
    let b = note_in(&devs[P2], "Groceries", Some(fam));
    wait_until(10, "Bob's note everywhere", || all_live(&devs, &[a, b])).await;
    devs[P1]
        .node
        .store()
        .update(&b, Some("Groceries (Alice)"), None, None)
        .unwrap();
    wait_until(10, "edit everywhere", || {
        devs.iter()
            .all(|d| d.title(&b).as_deref() == Some("Groceries (Alice)"))
    })
    .await;
    for d in &devs {
        assert_eq!(
            tree(d),
            vec![(fam, "Family".into(), None, true)],
            "{}",
            d.name
        );
        assert_eq!(d.live_count(), 2);
    }
    shutdown(&devs).await;
}

// Case: Team collection "Trip" (by Alice's Mac) holds Alice's note and Bob's note (from Bob's
// iPhone); Alice's iPhone switches Trip to Only me.
// Expected (turning Team off makes it private to the person who turned it off): both notes and
// the collection disappear from Mac 2 and iPhone 2 (live_count 0, tree empty); Mac 1 and
// iPhone 1 keep both notes and Trip with team = false.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_to_only_me_withdraws_from_the_other_persons_devices() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let trip = devs[M1]
        .node
        .store()
        .create_collection("Trip", None)
        .unwrap();
    devs[M1]
        .node
        .store()
        .set_collection_team(&trip, true)
        .unwrap();
    let a = note_in(&devs[M1], "Flights", Some(trip));
    wait_until(10, "on Bob's phone", || devs[P2].has(&a)).await;
    let b = note_in(&devs[P2], "Hotel", Some(trip));
    wait_until(10, "everywhere", || all_live(&devs, &[a, b])).await;
    devs[P1]
        .node
        .store()
        .set_collection_team(&trip, false)
        .unwrap();
    wait_until(15, "withdrawn from Bob's devices", || {
        [M2, P2]
            .iter()
            .all(|&i| !devs[i].has(&a) && !devs[i].has(&b) && tree(&devs[i]).is_empty())
    })
    .await;
    for i in [M2, P2] {
        assert_eq!(devs[i].live_count(), 0, "{}", devs[i].name);
    }
    for i in [M1, P1] {
        let d = &devs[i];
        assert!(d.is_live(&a) && d.is_live(&b), "{}", d.name);
        assert_eq!(tree(d), vec![(trip, "Trip".into(), None, false)]);
    }
    shutdown(&devs).await;
}

// Case: Alice's iPhone has Only me collection "Gifts" with 2 notes; Alice's Mac switches it to
// Team; later Bob's Mac switches it back off.
// Expected: before: Bob's devices have nothing. After Team on: both notes and "Gifts"
// (team = true) on all four. After Bob turns it off: private to Bob — gone from Alice's Mac
// and iPhone, kept on Bob's two devices with team = false.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_me_to_team_delivers_and_back_off_by_the_other_person() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let gifts = devs[P1]
        .node
        .store()
        .create_collection("Gifts", None)
        .unwrap();
    let a = note_in(&devs[P1], "Gift idea 1", Some(gifts));
    let b = note_in(&devs[P1], "Gift idea 2", Some(gifts));
    wait_until(10, "on Alice's Mac", || {
        devs[M1].has(&a) && devs[M1].has(&b)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for i in [M2, P2] {
        assert_eq!(devs[i].live_count(), 0);
        assert!(tree(&devs[i]).is_empty());
    }
    devs[M1]
        .node
        .store()
        .set_collection_team(&gifts, true)
        .unwrap();
    wait_until(15, "delivered to Bob's devices", || {
        all_live(&devs, &[a, b])
            && devs
                .iter()
                .all(|d| tree(d) == vec![(gifts, "Gifts".into(), None, true)])
    })
    .await;
    devs[M2]
        .node
        .store()
        .set_collection_team(&gifts, false)
        .unwrap();
    wait_until(15, "withdrawn from Alice", || {
        [M1, P1]
            .iter()
            .all(|&i| !devs[i].has(&a) && !devs[i].has(&b))
    })
    .await;
    for i in [M2, P2] {
        let d = &devs[i];
        assert!(d.is_live(&a) && d.is_live(&b), "{}", d.name);
        assert_eq!(tree(d), vec![(gifts, "Gifts".into(), None, false)]);
    }
    shutdown(&devs).await;
}

// Case: Alice's Mac has Only me collection "Mine" and Team collection "Ours"; a note created in
// Mine on Alice's iPhone is moved to Ours by Alice's Mac, then moved back to Mine by Alice's
// iPhone.
// Expected: while in Mine only Alice's devices have it; in Ours all four have it (in Ours);
// back in Mine it is withdrawn from Mac 2 and iPhone 2 and stays on Alice's two (in Mine).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn favorite_moved_between_only_me_and_team_collections() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let s = devs[M1].node.store();
    let mine = s.create_collection("Mine", None).unwrap();
    let ours = s.create_collection("Ours", None).unwrap();
    s.set_collection_team(&ours, true).unwrap();
    wait_until(10, "Ours on Bob's phone", || tree(&devs[P2]).len() == 1).await;
    wait_until(10, "Mine on Alice's phone", || tree(&devs[P1]).len() == 2).await;
    let id = note_in(&devs[P1], "Moving note", Some(mine));
    wait_until(10, "on Alice's Mac", || devs[M1].has(&id)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!devs[M2].has(&id) && !devs[P2].has(&id));
    devs[M1].node.store().move_to(&[id], Some(ours)).unwrap();
    wait_until(10, "shared to all four", || {
        devs.iter().all(|d| collection_of(d, &id) == Some(ours))
    })
    .await;
    devs[P1].node.store().move_to(&[id], Some(mine)).unwrap();
    wait_until(15, "withdrawn from Bob", || {
        !devs[M2].has(&id) && !devs[P2].has(&id)
    })
    .await;
    for i in [M1, P1] {
        assert_eq!(collection_of(&devs[i], &id), Some(mine), "{}", devs[i].name);
    }
    assert_eq!(tree(&devs[M2]), vec![(ours, "Ours".into(), None, true)]);
    shutdown(&devs).await;
}

// Case: Team collection "Club" with sub-collection "Events" (created by Alice's Mac before
// switching Team on for Club); Bob's iPhone adds a note in Events.
// Expected (the Team switch applies to sub-collections): Events reaches Bob's devices as
// team = true with parent Club; Bob's note in Events reaches Alice's iPhone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn team_switch_covers_sub_collections() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let s = devs[M1].node.store();
    let club = s.create_collection("Club", None).unwrap();
    let events = s.create_collection("Events", Some(club)).unwrap();
    s.set_collection_team(&club, true).unwrap();
    let want = vec![
        (club, "Club".to_string(), None, true),
        (events, "Events".to_string(), Some(club), true),
    ];
    wait_until(10, "tree on all four", || {
        devs.iter().all(|d| tree(d) == want)
    })
    .await;
    let id = note_in(&devs[P2], "Party Friday", Some(events));
    wait_until(10, "on Alice's iPhone", || devs[P1].has(&id)).await;
    assert_eq!(collection_of(&devs[P1], &id), Some(events));
    shutdown(&devs).await;
}

// ================================================================== files

// Case: one person; both phones set the auto-download limit to 1 MB; Mac 1 imports a 2 MiB file
// (above it); then iPhone 2 opens it (ensure_local).
// Expected: Mac 2 gets the full copy (Local, identical bytes); both phones have the record
// with Remote state; ensure_local on iPhone 2 returns Remote and the file then downloads
// (Local, identical bytes); iPhone 1 stays Remote.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn large_mac_file_is_full_on_mac2_and_on_demand_on_phones() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    for i in [P1, P2] {
        set_phone_mb(&devs[i], 1);
    }
    let id = import(&devs[M1], root.path(), "big.pdf", 7, BIG, None);
    wait_until(20, "Mac 2 full copy", || {
        local(&devs[M2], &id) == LocalState::Local
    })
    .await;
    assert_eq!(file_bytes(&devs[M2], &id), Some(bytes(7, BIG)));
    wait_until(10, "records on phones", || {
        devs[P1].has(&id) && devs[P2].has(&id)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for i in [P1, P2] {
        assert_eq!(local(&devs[i], &id), LocalState::Remote, "{}", devs[i].name);
    }
    assert_eq!(devs[P2].node.ensure_local(&id), Ok(LocalState::Remote));
    wait_until(20, "iPhone 2 downloaded", || {
        local(&devs[P2], &id) == LocalState::Local
    })
    .await;
    assert_eq!(file_bytes(&devs[P2], &id), Some(bytes(7, BIG)));
    assert_eq!(local(&devs[P1], &id), LocalState::Remote);
    shutdown(&devs).await;
}

// Case: the default phone setting (no setting change; "Always" since 1.2.1): Mac 1 imports a
// file of PHONE_AUTO_DOWNLOAD_BYTES + 1 bytes (just over the former 20 MiB default) and one of
// 1 MiB.
// Expected: the default is -1 (Always) and PHONE_AUTO_DOWNLOAD_BYTES is the 20 MiB choice; Mac 2
// gets both fully; both phones download both files by themselves (Local, exact bytes).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn default_phone_setting_downloads_every_file() {
    assert_eq!(PHONE_AUTO_DOWNLOAD_BYTES, 20 * 1024 * 1024);
    assert_eq!(lp_model::PHONE_AUTO_DOWNLOAD_DEFAULT_MB, -1);
    let root = tmp();
    let devs = one_person(root.path()).await;
    let big_len = PHONE_AUTO_DOWNLOAD_BYTES as usize + 1;
    let big = import(&devs[M1], root.path(), "huge.mov", 21, big_len, None);
    let small = import(&devs[M1], root.path(), "small.jpg", 22, 1024 * 1024, None);
    wait_until(30, "Mac 2 has both", || {
        local(&devs[M2], &big) == LocalState::Local && local(&devs[M2], &small) == LocalState::Local
    })
    .await;
    wait_until(30, "phones have both", || {
        [P1, P2].iter().all(|&i| {
            local(&devs[i], &small) == LocalState::Local
                && local(&devs[i], &big) == LocalState::Local
        })
    })
    .await;
    for i in [P1, P2] {
        assert_eq!(file_bytes(&devs[i], &big), Some(bytes(21, big_len)));
        assert_eq!(file_bytes(&devs[i], &small), Some(bytes(22, 1024 * 1024)));
    }
    shutdown(&devs).await;
}

// Case: full mesh; phones' limit 1 MB; Mac 1 imports a 2 MiB file; once Mac 2 has the full
// copy Mac 1 shuts down; iPhone 1 then opens the file.
// Expected: iPhone 1 downloads it from Mac 2 (Local, identical bytes) although Mac 1 is off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_downloads_from_mac2_when_the_original_mac_is_off() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    mesh(&devs).await;
    for i in [P1, P2] {
        set_phone_mb(&devs[i], 1);
    }
    let id = import(&devs[M1], root.path(), "scan.pdf", 9, BIG, None);
    wait_until(20, "Mac 2 full copy", || {
        local(&devs[M2], &id) == LocalState::Local
    })
    .await;
    wait_until(10, "record on iPhone 1", || devs[P1].has(&id)).await;
    devs[M1].node.shutdown().await;
    wait_until(10, "Mac 1 gone", || devs[P1].online() == 2).await;
    assert_eq!(local(&devs[P1], &id), LocalState::Remote);
    devs[P1].node.ensure_local(&id).unwrap();
    wait_until(20, "downloaded from Mac 2", || {
        local(&devs[P1], &id) == LocalState::Local
    })
    .await;
    assert_eq!(file_bytes(&devs[P1], &id), Some(bytes(9, BIG)));
    for d in &devs[1..] {
        d.node.shutdown().await;
    }
}

// Case: phones' limit 1 MB; iPhone 1 imports a 2 MiB file and a 100 kB file.
// Expected: both Macs end with full copies of both (Local, identical bytes); iPhone 2 has the
// small file Local by itself and the large one Remote.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_created_files_reach_both_macs_fully() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    for i in [P1, P2] {
        set_phone_mb(&devs[i], 1);
    }
    let big = import(&devs[P1], root.path(), "video.mov", 31, BIG, None);
    let small = import(&devs[P1], root.path(), "photo.jpg", 32, SMALL, None);
    wait_until(20, "both Macs full", || {
        [M1, M2].iter().all(|&i| {
            devs[i].has(&big)
                && local(&devs[i], &big) == LocalState::Local
                && local(&devs[i], &small) == LocalState::Local
        })
    })
    .await;
    for i in [M1, M2] {
        assert_eq!(file_bytes(&devs[i], &big), Some(bytes(31, BIG)));
        assert_eq!(file_bytes(&devs[i], &small), Some(bytes(32, SMALL)));
    }
    wait_until(10, "iPhone 2 small Local", || {
        devs[P2].has(&small) && local(&devs[P2], &small) == LocalState::Local
    })
    .await;
    assert_eq!(local(&devs[P2], &big), LocalState::Remote);
    shutdown(&devs).await;
}

// Case: phones' limit 1 MB; Mac 2 imports a 100 kB file.
// Expected: Mac 1, iPhone 1 and iPhone 2 all end Local with identical bytes, without any
// ensure_local.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn small_files_auto_download_on_both_phones() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    for i in [P1, P2] {
        set_phone_mb(&devs[i], 1);
    }
    let id = import(&devs[M2], root.path(), "receipt.png", 41, SMALL, None);
    wait_until(20, "Local everywhere", || {
        devs.iter()
            .all(|d| d.has(&id) && local(d, &id) == LocalState::Local)
    })
    .await;
    for d in &devs {
        assert_eq!(file_bytes(d, &id), Some(bytes(41, SMALL)), "{}", d.name);
    }
    shutdown(&devs).await;
}

// Case: phones' limit 1 MB; Mac 1 imports two 2 MiB files; iPhone 1 downloads both, keeps the
// second offline, then frees space (evict_for_space with a huge target); then opens the first
// again.
// Expected: eviction frees exactly BIG bytes; the first is Remote again, the kept one stays
// Local; both Macs stay Local; the record stays live on iPhone 1; opening it again downloads
// it (Local, identical bytes).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_eviction_keeps_macs_and_kept_files() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    for i in [P1, P2] {
        set_phone_mb(&devs[i], 1);
    }
    let f1 = import(&devs[M1], root.path(), "one.pdf", 51, BIG, None);
    let f2 = import(&devs[M1], root.path(), "two.pdf", 52, BIG, None);
    wait_until(20, "Mac 2 full", || {
        local(&devs[M2], &f1) == LocalState::Local && local(&devs[M2], &f2) == LocalState::Local
    })
    .await;
    wait_until(10, "records on iPhone 1", || {
        devs[P1].has(&f1) && devs[P1].has(&f2)
    })
    .await;
    let p1 = &devs[P1];
    p1.node.ensure_local(&f1).unwrap();
    p1.node.set_keep_offline(&f2, true).unwrap();
    wait_until(20, "both downloaded", || {
        local(p1, &f1) == LocalState::Local && local(p1, &f2) == LocalState::Local
    })
    .await;
    let freed = p1
        .node
        .store()
        .evict_for_space(u64::MAX, lp_model::wall_ms())
        .unwrap();
    assert_eq!(freed, BIG as u64);
    assert_eq!(local(p1, &f1), LocalState::Remote);
    assert_eq!(local(p1, &f2), LocalState::Local);
    assert!(p1.is_live(&f1));
    for i in [M1, M2] {
        assert_eq!(local(&devs[i], &f1), LocalState::Local);
    }
    p1.node.ensure_local(&f1).unwrap();
    wait_until(20, "downloaded again", || {
        local(p1, &f1) == LocalState::Local
    })
    .await;
    assert_eq!(file_bytes(p1, &f1), Some(bytes(51, BIG)));
    shutdown(&devs).await;
}

// Case: two people; Alice's Mac imports a 100 kB file with no collection (Only me) and one into
// Team collection "Shared"; later Alice's Mac turns "Shared" off; maintenance runs on Bob's Mac.
// Expected: the Only me file reaches Alice's iPhone (Local) and never Bob's devices (no
// record, no file for its hash); the Team file reaches Bob's Mac and iPhone (Local, identical
// bytes); after Team off it is withdrawn from both, and after maintenance Bob's Mac no longer
// has a file for its hash.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn files_follow_only_me_and_team_rules() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let shared = devs[M1]
        .node
        .store()
        .create_collection("Shared", None)
        .unwrap();
    devs[M1]
        .node
        .store()
        .set_collection_team(&shared, true)
        .unwrap();
    let private = import(&devs[M1], root.path(), "private.pdf", 61, SMALL, None);
    let team = import(&devs[M1], root.path(), "team.pdf", 62, SMALL, Some(shared));
    let hp = devs[M1]
        .node
        .store()
        .favorite(&private)
        .unwrap()
        .summary
        .asset
        .unwrap();
    let ht = devs[M1]
        .node
        .store()
        .favorite(&team)
        .unwrap()
        .summary
        .asset
        .unwrap();
    wait_until(20, "Alice's iPhone has the private file", || {
        devs[P1].has(&private) && local(&devs[P1], &private) == LocalState::Local
    })
    .await;
    wait_until(20, "team file on Bob's devices", || {
        [M2, P2]
            .iter()
            .all(|&i| devs[i].has(&team) && local(&devs[i], &team) == LocalState::Local)
    })
    .await;
    for i in [M2, P2] {
        assert_eq!(file_bytes(&devs[i], &team), Some(bytes(62, SMALL)));
        assert!(!devs[i].has(&private), "{}", devs[i].name);
        assert!(
            devs[i].node.store().file_path(&hp).is_none(),
            "{}",
            devs[i].name
        );
    }
    devs[M1]
        .node
        .store()
        .set_collection_team(&shared, false)
        .unwrap();
    wait_until(15, "withdrawn from Bob", || {
        !devs[M2].has(&team) && !devs[P2].has(&team)
    })
    .await;
    devs[M2].node.run_maintenance().await.unwrap();
    assert!(devs[M2].node.store().file_path(&ht).is_none());
    assert_eq!(local(&devs[P1], &team), LocalState::Local);
    shutdown(&devs).await;
}

// ================================================================== history and pins

// Case: all four record frames; clipboard sharing is off on all four; each device copies one
// clip "HIST-<n>-secret" and pins it in History; then they form one group; Mac 1 adds a
// favorite "FAV-MARKER" and pins it.
// Expected: the favorite reaches all four pinned; every device's History holds exactly its 1
// clip (pinned); no device ever sent or received a frame containing any "HIST-" text, while
// "FAV-MARKER" was seen on the wire.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn history_never_crosses_the_wire_but_favorite_pins_do() {
    let root = tmp();
    let (devs, logs) = start_four(root.path(), true).await;
    for (n, d) in devs.iter().enumerate() {
        let mut st = d.node.store().settings().unwrap();
        st.clipboard_sync = false;
        d.node.store().update_settings(&st).unwrap();
        let clip = d
            .node
            .store()
            .record_clip(NewClip::text(&format!("HIST-{n}-secret")))
            .unwrap()
            .unwrap();
        d.node.store().history().set_pinned(&clip, true).unwrap();
    }
    link_one_person(&devs).await;
    let fav = devs[M1].note("FAV-MARKER");
    devs[M1].node.store().set_pinned(&fav, true).unwrap();
    wait_until(10, "pinned favorite everywhere", || {
        devs.iter().all(|d| pinned(d, &fav) == Some(true))
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    for (n, d) in devs.iter().enumerate() {
        let h = d.node.store().history().list("", 0, 10).unwrap();
        assert_eq!(h.len(), 1, "{}", d.name);
        assert_eq!(h[0].text, format!("HIST-{n}-secret"));
        assert!(h[0].pinned);
    }
    assert!(logs[M1].contains(b"FAV-MARKER"));
    for l in &logs {
        assert!(!l.contains(b"HIST-"), "history text on the wire");
    }
    shutdown(&devs).await;
}

// ================================================================== phone lifecycle

// Case: iPhone 1 goes to the background (grace 500 ms, then its sessions close); Mac 2 adds 2
// notes and edits an existing one; iPhone 1 comes back to the foreground.
// Expected: while in the background iPhone 1 has 0 peers and none of the changes; after the
// foreground both notes and the edited title arrive; iPhone 2 had them all along.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_in_background_misses_changes_then_catches_up() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let old = devs[M1].note("Old title");
    wait_until(10, "synced", || all_live(&devs, &[old])).await;
    devs[P1].node.set_foreground(false);
    wait_until(10, "iPhone 1 closed its sessions", || {
        devs[P1].online() == 0
    })
    .await;
    let a = devs[M2].note("While away 1");
    let b = devs[M2].note("While away 2");
    devs[M2]
        .node
        .store()
        .update(&old, Some("New title"), None, None)
        .unwrap();
    wait_until(10, "iPhone 2 has them", || {
        devs[P2].has(&a) && devs[P2].has(&b) && devs[P2].title(&old).as_deref() == Some("New title")
    })
    .await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(!devs[P1].has(&a) && !devs[P1].has(&b));
    assert_eq!(devs[P1].title(&old).as_deref(), Some("Old title"));
    devs[P1].node.set_foreground(true);
    wait_until(15, "caught up", || {
        devs[P1].has(&a) && devs[P1].has(&b) && devs[P1].title(&old).as_deref() == Some("New title")
    })
    .await;
    assert_eq!(devs[P1].live_count(), 3);
    shutdown(&devs).await;
}

// Case: both phones turn Wi-Fi off (network not allowed); the Macs add a note, delete one, pin
// one and create collection "Work" with a note in it; iPhone 2 turns Wi-Fi on first, then
// iPhone 1.
// Expected: while off, neither phone has any change; after each phone is back it holds
// exactly 3 live favorites (pinned note, new note, note in Work),
// the deleted one in the trash, the pin, and the "Work" collection — identical to the Macs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_phones_offline_while_macs_change_things() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let del = devs[M1].note("Delete me");
    let pin = devs[M1].note("Pin me");
    wait_until(10, "synced", || all_live(&devs, &[del, pin])).await;
    for i in [P1, P2] {
        devs[i].node.set_network_allowed(false);
    }
    wait_until(10, "phones off", || devs[M1].online() == 1).await;
    let fresh = devs[M2].note("New on Mac 2");
    devs[M1].node.store().delete(&[del]).unwrap();
    devs[M2].node.store().set_pinned(&pin, true).unwrap();
    let work = devs[M1]
        .node
        .store()
        .create_collection("Work", None)
        .unwrap();
    let inwork = note_in(&devs[M1], "In Work", Some(work));
    wait_until(10, "Macs agree", || {
        devs[M2].has(&inwork)
            && !devs[M1].is_live(&del)
            && devs[M1].has(&fresh)
            && !devs[M2].is_live(&del)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    for i in [P1, P2] {
        let p = &devs[i];
        assert_eq!(p.live_count(), 2);
        assert!(!p.has(&fresh) && p.is_live(&del) && pinned(p, &pin) == Some(false));
    }
    for i in [P2, P1] {
        devs[i].node.set_network_allowed(true);
        let p = &devs[i];
        wait_until(15, "phone caught up", || {
            p.is_live(&fresh)
                && p.is_live(&inwork)
                && !p.is_live(&del)
                && pinned(p, &pin) == Some(true)
        })
        .await;
    }
    for d in &devs {
        assert_eq!(d.live_count(), 3, "{}", d.name);
        assert_eq!(trash_len(d), 1);
        assert_eq!(tree(d), vec![(work, "Work".into(), None, false)]);
        assert_eq!(collection_of(d, &inwork), Some(work));
    }
    shutdown(&devs).await;
}

// Case: iPhone 2 with Wi-Fi off creates 2 notes and edits one of Mac 1's; Wi-Fi back on.
// Expected: nothing from iPhone 2 reaches anyone while off; after it is back all four have the
// 2 notes and the edited title "Edited on iPhone 2 offline".
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn phone_changes_made_offline_are_sent_when_wifi_returns() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let base = devs[M1].note("Base");
    wait_until(10, "synced", || all_live(&devs, &[base])).await;
    devs[P2].node.set_network_allowed(false);
    wait_until(10, "off", || devs[P2].online() == 0).await;
    let a = devs[P2].note("Offline 1");
    let b = devs[P2].note("Offline 2");
    devs[P2]
        .node
        .store()
        .update(&base, Some("Edited on iPhone 2 offline"), None, None)
        .unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    for i in [M1, M2, P1] {
        assert!(!devs[i].has(&a) && !devs[i].has(&b));
        assert_eq!(devs[i].title(&base).as_deref(), Some("Base"));
    }
    devs[P2].node.set_network_allowed(true);
    wait_until(15, "everywhere", || {
        all_live(&devs, &[a, b])
            && devs
                .iter()
                .all(|d| d.title(&base).as_deref() == Some("Edited on iPhone 2 offline"))
    })
    .await;
    for d in &devs {
        assert_eq!(d.live_count(), 3);
    }
    shutdown(&devs).await;
}

// Case: two people; Bob's iPhone is in the background while Alice's iPhone adds a note to a Team
// collection; then Bob's iPhone returns to the foreground.
// Expected: Bob's iPhone does not have it while in the background (Bob's Mac does); it gets it
// after coming back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_persons_phone_catches_up_on_team_changes_after_foreground() {
    let root = tmp();
    let devs = two_people(root.path()).await;
    let t = devs[M1]
        .node
        .store()
        .create_collection("Team stuff", None)
        .unwrap();
    devs[M1].node.store().set_collection_team(&t, true).unwrap();
    wait_until(10, "collection on Bob's iPhone", || {
        tree(&devs[P2]).len() == 1
    })
    .await;
    devs[P2].node.set_foreground(false);
    wait_until(10, "Bob's iPhone closed", || devs[P2].online() == 0).await;
    let id = note_in(&devs[P1], "Team note from Alice's iPhone", Some(t));
    wait_until(10, "Bob's Mac has it", || devs[M2].has(&id)).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!devs[P2].has(&id));
    devs[P2].node.set_foreground(true);
    wait_until(15, "Bob's iPhone has it", || devs[P2].has(&id)).await;
    assert_eq!(collection_of(&devs[P2], &id), Some(t));
    shutdown(&devs).await;
}

// ================================================================== tombstone GC

// Case: one person, star; a note synced to all; iPhone 2 goes offline; Mac 1 deletes and purges
// the note; maintenance on Mac 1; then iPhone 2 comes back, receives the purge and everyone
// acknowledges; maintenance on Mac 1 again.
// Expected: the first maintenance collects 0 tombstones (iPhone 2 has not acknowledged) and the
// record stays (purged); after iPhone 2 has the purge and Mac 1 has nothing pending, the second
// collects exactly 1, was_collected is true and favorite_record is None on Mac 1; the note is
// not live on any device and never comes back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tombstone_gc_waits_for_the_offline_phone() {
    let root = tmp();
    let devs = one_person(root.path()).await;
    let id = devs[M2].note("Short-lived");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    wait_until(10, "Mac 1 acked by all", || idle(&devs[M1])).await;
    devs[P2].node.set_network_allowed(false);
    wait_until(10, "off", || devs[M1].online() == 2).await;
    devs[M1].node.store().delete(&[id]).unwrap();
    devs[M1].node.store().purge(&[id]).unwrap();
    wait_until(10, "purged on the online ones", || {
        [M2, P1].iter().all(|&i| {
            devs[i]
                .node
                .store()
                .favorite_record(&id)
                .unwrap()
                .is_some_and(|f| f.purged)
        })
    })
    .await;
    let rep = devs[M1].node.run_maintenance().await.unwrap();
    assert_eq!(rep.tombstones_collected, 0);
    assert!(devs[M1]
        .node
        .store()
        .favorite_record(&id)
        .unwrap()
        .is_some());
    devs[P2].node.set_network_allowed(true);
    wait_until(15, "iPhone 2 purged", || {
        devs[P2]
            .node
            .store()
            .favorite_record(&id)
            .unwrap()
            .is_some_and(|f| f.purged)
    })
    .await;
    wait_until(10, "Mac 1 acked by all", || idle(&devs[M1])).await;
    let rep = devs[M1].node.run_maintenance().await.unwrap();
    assert_eq!(rep.tombstones_collected, 1);
    assert!(devs[M1].node.store().was_collected(&id).unwrap());
    assert!(devs[M1]
        .node
        .store()
        .favorite_record(&id)
        .unwrap()
        .is_none());
    // Something else syncs; the collected note does not come back anywhere.
    let later = devs[P1].note("After GC");
    wait_until(10, "later everywhere", || all_live(&devs, &[later])).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    for d in &devs {
        assert!(!d.is_live(&id), "{}", d.name);
        assert_eq!(d.live_count(), 1);
    }
    assert!(devs[M1]
        .node
        .store()
        .favorite_record(&id)
        .unwrap()
        .is_none());
    shutdown(&devs).await;
}

// Case: one person, star; Mac 2 shuts down; Mac 1 deletes and purges a note; maintenance on
// Mac 1; Mac 2 restarts; once Mac 1 has nothing pending, maintenance again.
// Expected: 0 tombstones while Mac 2 is off; Mac 2 gets the purge after restarting; then
// exactly 1 is collected on Mac 1.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tombstone_gc_waits_for_a_mac_that_was_shut_down() {
    let root = tmp();
    let mut devs = one_person(root.path()).await;
    let id = devs[P1].note("Old");
    wait_until(10, "synced", || all_live(&devs, &[id])).await;
    wait_until(10, "acked", || idle(&devs[M1])).await;
    devs[M2].node.shutdown().await;
    wait_until(10, "Mac 2 off", || devs[M1].online() == 2).await;
    devs[M1].node.store().delete(&[id]).unwrap();
    devs[M1].node.store().purge(&[id]).unwrap();
    assert_eq!(
        devs[M1]
            .node
            .run_maintenance()
            .await
            .unwrap()
            .tombstones_collected,
        0
    );
    devs[M2].restart(tuning()).await;
    wait_until(15, "Mac 2 purged", || {
        devs[M2]
            .node
            .store()
            .favorite_record(&id)
            .unwrap()
            .is_some_and(|f| f.purged)
    })
    .await;
    wait_until(10, "acked", || idle(&devs[M1])).await;
    assert_eq!(
        devs[M1]
            .node
            .run_maintenance()
            .await
            .unwrap()
            .tombstones_collected,
        1
    );
    shutdown(&devs).await;
}
