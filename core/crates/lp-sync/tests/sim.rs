//! Deterministic multi-replica sync simulator (SYNC-07; TC13, TC14, TC15, TC16, TC28, TC36).
//!
//! Each seed builds 2–4 replicas (MemStore + MemAssets) and runs a random script: local edits
//! (text, files, tags, moves, deletes, purges, conflict resolution, collection moves that may
//! form cycles), pairwise sessions over in-memory links (some cut after a random number of
//! frames, some persistent and cancelled at a random time, several at once), network
//! partitions, clock skew and big clock jumps (stale members → full reconciliation),
//! occasional corrupted chunks and tombstone collection. Then the network heals, every pair
//! syncs until quiet, and the replicas must hold identical records and conflicts, every file,
//! an acyclic collection tree, and no purged favorite may be alive anywhere.
//!
//! Everything runs on a single-threaded tokio runtime with paused time, so a seed always
//! replays the same way:
//!
//! ```text
//! LP_SIM_SEED=1234 cargo test -p lp-sync --features testkit --test sim -- sim_replay --nocapture
//! ```
//!
//! `LP_SIM_SEEDS=n` changes the number of seeds of `sim_many_seeds` (default 200); the ignored
//! test `sim_long_run` runs 10,000 seeds.

use lp_model::{
    AssetPresence, AssetStore, DeviceId, FavoriteKind, RecordId, SyncRecord, SyncStore,
    STALE_MEMBER_MS,
};
use lp_sync::collections::effective_parents;
use lp_sync::testkit::{link_with, LinkOptions, MemAssets, MemStore, TestAuthority};
use lp_sync::{
    run_session, safe_tombstone_seq, CancelToken, SessionConfig, SessionCtx, SessionMode,
};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
    fn pick<T: Clone>(&mut self, v: &[T]) -> Option<T> {
        if v.is_empty() {
            None
        } else {
            Some(v[self.below(v.len() as u64) as usize].clone())
        }
    }
    fn bytes(&mut self, len: usize) -> Vec<u8> {
        (0..len).map(|_| self.next() as u8).collect()
    }
}

#[derive(Clone)]
struct Rep {
    dev: DeviceId,
    store: Arc<MemStore>,
    assets: Arc<MemAssets>,
    auth: Arc<TestAuthority>,
    req: Arc<Notify>,
    claims: lp_sync::DownloadClaims,
}

impl Rep {
    fn ctx(&self, peer: DeviceId, config: SessionConfig, cancel: CancelToken) -> SessionCtx {
        SessionCtx {
            store: self.store.clone(),
            assets: self.assets.clone(),
            authority: self.auth.clone(),
            peer,
            events: Arc::new(lp_model::NullSink),
            local_changes: self.store.subscribe(),
            asset_requests: self.req.clone(),
            downloads: self.claims.clone(),
            cancel,
            config,
            control: Default::default(),
            clips: None,
        }
    }
}

#[derive(Default, Debug, Clone, PartialEq)]
struct Stats {
    /// Random steps run (local edits, sessions, partitions, clock changes, collections).
    steps: u64,
    sessions: u64,
    cut: u64,
    records_changed: u64,
    assets_received: u64,
    assets_failed_once: u64,
    full_reconciles: u64,
    purged_by_reconcile: u64,
    tombstones_collected: u64,
    end_conflicts: u64,
    cycle_fixes: u64,
}

impl Stats {
    fn add(&mut self, o: &lp_sync::SessionOutcome) {
        self.sessions += 1;
        if o.reason == lp_sync::EndReason::ChannelClosed {
            self.cut += 1;
        }
        self.records_changed += o.records_changed;
        self.assets_received += o.assets_received.len() as u64;
        self.assets_failed_once += o.assets_failed.len() as u64;
        self.full_reconciles += o.full_reconcile as u64;
        self.purged_by_reconcile += o.purged_by_reconcile;
    }
    fn merge(&mut self, o: &Stats) {
        self.steps += o.steps;
        self.sessions += o.sessions;
        self.cut += o.cut;
        self.records_changed += o.records_changed;
        self.assets_received += o.assets_received;
        self.assets_failed_once += o.assets_failed_once;
        self.full_reconciles += o.full_reconciles;
        self.purged_by_reconcile += o.purged_by_reconcile;
        self.tombstones_collected += o.tombstones_collected;
        self.end_conflicts += o.end_conflicts;
        self.cycle_fixes += o.cycle_fixes;
    }
}

struct World {
    stats: Stats,
    reps: Vec<Rep>,
    rng: Rng,
    group: Vec<u8>,
    purged: BTreeSet<RecordId>,
    trace: Vec<String>,
}

fn sim_config(mode: SessionMode, rng: &mut Rng) -> SessionConfig {
    SessionConfig {
        mode,
        offload_blocking: false,
        batch_size: 1 + rng.below(8) as usize,
        max_inflight_batches: 1 + rng.below(3) as usize,
        chunk_bytes: 4096,
        chunk_window: 1 + rng.below(8) as usize,
        ..SessionConfig::default()
    }
}

impl World {
    fn new(seed: u64) -> World {
        let mut rng = Rng(seed);
        let n = 2 + rng.below(3) as usize;
        let reps = (0..n)
            .map(|i| {
                let dev = DeviceId([i as u8 + 1; 16]);
                let store = MemStore::new(dev);
                store.set_skew_ms(rng.below(10_000) as i64 - 5_000);
                Rep {
                    dev,
                    assets: MemAssets::with_store(store.clone()),
                    store,
                    auth: Arc::new(TestAuthority::new()),
                    req: Arc::new(Notify::new()),
                    claims: lp_sync::DownloadClaims::new(),
                }
            })
            .collect();
        World {
            stats: Stats::default(),
            reps,
            rng,
            group: vec![0; n],
            purged: BTreeSet::new(),
            trace: Vec::new(),
        }
    }

    fn log(&mut self, s: String) {
        self.trace.push(s);
    }

    fn advance(&mut self, ms: u64) {
        for r in &self.reps {
            r.store.advance_wall_ms(ms);
        }
    }

    fn local_op(&mut self) {
        let i = self.rng.below(self.reps.len() as u64) as usize;
        let r = self.reps[i].clone();
        let favs: Vec<RecordId> = r
            .store
            .favorites()
            .iter()
            .filter(|f| !f.purged)
            .map(|f| f.id)
            .collect();
        let cols: Vec<RecordId> = r.store.collections().iter().map(|c| c.id).collect();
        let pick_fav = |rng: &mut Rng| rng.pick(&favs);
        let op = self.rng.below(22);
        let rng = &mut self.rng;
        let desc = match op {
            0 | 1 => {
                let id = r
                    .store
                    .create_text(&format!("t{}", rng.below(5)), &format!("b{}", rng.below(5)));
                format!("r{i} create text {id:?}")
            }
            2 => {
                let len = 1 + rng.below(60_000) as usize;
                let a = r.assets.add_file(rng.bytes(len), "f");
                let col = if rng.chance(30) {
                    rng.pick(&cols)
                } else {
                    None
                };
                let id = r
                    .store
                    .create(FavoriteKind::File, "file", None, Some(a), col);
                format!("r{i} create file {id:?} ({len} B)")
            }
            3 | 4 => match pick_fav(rng) {
                Some(id) => {
                    let _ = r.store.set_title(&id, &format!("t{}", rng.below(5)));
                    format!("r{i} title {id:?}")
                }
                None => String::new(),
            },
            5 | 6 => match pick_fav(rng) {
                Some(id) => {
                    let _ = r.store.set_body(&id, &format!("b{}", rng.below(5)));
                    format!("r{i} body {id:?}")
                }
                None => String::new(),
            },
            7 => match pick_fav(rng) {
                Some(id) => {
                    let len = 1 + rng.below(20_000) as usize;
                    let a = r.assets.add_file(rng.bytes(len), "g");
                    let _ = r.store.set_asset(&id, Some(a));
                    format!("r{i} asset {id:?}")
                }
                None => String::new(),
            },
            8 => match pick_fav(rng) {
                Some(id) => {
                    let _ = r.store.set_notes(&id, &format!("n{}", rng.below(3)));
                    let _ = r.store.set_pinned(&id, rng.chance(50));
                    format!("r{i} notes+pin {id:?}")
                }
                None => String::new(),
            },
            9 => match pick_fav(rng) {
                Some(id) => {
                    let t = format!("tag{}", rng.below(3));
                    if rng.chance(60) {
                        let _ = r.store.add_tag(&id, &t);
                    } else {
                        let _ = r.store.remove_tag(&id, &t);
                    }
                    format!("r{i} tag {id:?}")
                }
                None => String::new(),
            },
            10 | 11 => match pick_fav(rng) {
                Some(id) => {
                    let _ = r.store.delete(&id);
                    format!("r{i} delete {id:?}")
                }
                None => String::new(),
            },
            12 => match pick_fav(rng) {
                Some(id) => {
                    let _ = r.store.restore(&id);
                    format!("r{i} restore {id:?}")
                }
                None => String::new(),
            },
            13 => {
                let trash: Vec<RecordId> = r
                    .store
                    .favorites()
                    .iter()
                    .filter(|f| f.in_trash())
                    .map(|f| f.id)
                    .collect();
                match rng.pick(&trash) {
                    Some(id) => {
                        let _ = r.store.purge(&id);
                        self.purged.insert(id);
                        format!("r{i} purge {id:?}")
                    }
                    None => String::new(),
                }
            }
            14 => match pick_fav(rng) {
                Some(id) => {
                    let c = if rng.chance(70) {
                        rng.pick(&cols)
                    } else {
                        None
                    };
                    let _ = r.store.move_to(&id, c);
                    format!("r{i} move fav {id:?}")
                }
                None => String::new(),
            },
            15 => {
                let c = r.store.conflicts_list();
                match rng.pick(&c) {
                    Some(c) => {
                        let _ = r.store.resolve_conflict(&c, rng.chance(50));
                        format!("r{i} resolve {:?}", c.favorite_id)
                    }
                    None => String::new(),
                }
            }
            16 | 17 => {
                let parent = if rng.chance(50) {
                    rng.pick(&cols)
                } else {
                    None
                };
                let id = r
                    .store
                    .create_collection(&format!("c{}", rng.below(4)), parent);
                format!("r{i} create collection {id:?}")
            }
            18 | 19 => match rng.pick(&cols) {
                Some(id) => {
                    let parent = if rng.chance(80) {
                        rng.pick(&cols)
                    } else {
                        None
                    };
                    let _ = r.store.move_collection(&id, parent);
                    format!("r{i} move collection {id:?} -> {parent:?}")
                }
                None => String::new(),
            },
            20 => match rng.pick(&cols) {
                Some(id) => {
                    let _ = r
                        .store
                        .rename_collection(&id, &format!("c{}", rng.below(4)));
                    format!("r{i} rename collection {id:?}")
                }
                None => String::new(),
            },
            _ => match rng.pick(&cols) {
                Some(id) => {
                    let _ = r.store.delete_collection(&id);
                    format!("r{i} delete collection {id:?}")
                }
                None => String::new(),
            },
        };
        if !desc.is_empty() {
            self.log(desc);
        }
    }

    fn collect_tombstones(&mut self) {
        let i = self.rng.below(self.reps.len() as u64) as usize;
        let r = &self.reps[i];
        let now = r.store.now_hlc();
        // Every other replica is a current member. Stale members are not skipped here: the
        // known gap (an edit made by a stale member to a collected favorite) is covered by
        // the targeted test in tests/session.rs instead.
        let cursors: Vec<_> = self
            .reps
            .iter()
            .filter(|o| o.dev != r.dev)
            .map(|o| r.store.peer_cursor(&o.dev).unwrap_or_default())
            .map(|mut c| {
                c.last_seen = now; // treat everyone as fresh for collection
                c
            })
            .collect();
        let seq = r.store.current_seq().unwrap_or(0);
        let safe = safe_tombstone_seq(&cursors, now, seq);
        let n = r.store.collect_tombstones(safe);
        self.stats.tombstones_collected += n as u64;
        self.log(format!("r{i} collect tombstones <= {safe}: {n}"));
    }

    async fn sessions(&mut self) -> Result<(), String> {
        let n = self.reps.len();
        let k = 1 + self.rng.below(3);
        let mut pairs: Vec<(usize, usize)> = Vec::new();
        for _ in 0..k {
            let i = self.rng.below(n as u64) as usize;
            let j = self.rng.below(n as u64) as usize;
            if i == j || self.group[i] != self.group[j] {
                continue;
            }
            let key = (i.min(j), i.max(j));
            if pairs.iter().any(|(a, b)| (*a.min(b), *a.max(b)) == key) {
                continue;
            }
            pairs.push((i, j));
        }
        let mut set = tokio::task::JoinSet::new();
        for (i, j) in pairs {
            let budget = if self.rng.chance(40) {
                Some(1 + self.rng.below(300))
            } else {
                None
            };
            let persistent = self.rng.chance(20);
            let mode = if persistent {
                SessionMode::Persistent
            } else {
                SessionMode::UntilIdle
            };
            let cfg_a = sim_config(mode, &mut self.rng);
            let cfg_b = sim_config(mode, &mut self.rng);
            let stop_after = Duration::from_millis(self.rng.below(5_000));
            if self.rng.chance(5) {
                // Corrupt the next chunk of something j wants.
                if let Some(w) = self.reps[j]
                    .assets
                    .wanted()
                    .ok()
                    .and_then(|w| w.first().cloned())
                {
                    self.reps[j].assets.corrupt_next_writes(w.hash, 1);
                    self.log(format!("r{j} will corrupt next chunk of {:?}", w.hash));
                }
            }
            self.log(format!(
                "session r{i}<->r{j} budget={budget:?} persistent={persistent}"
            ));
            let (a, b) = (self.reps[i].clone(), self.reps[j].clone());
            set.spawn(async move {
                let ((atx, arx), (btx, brx), _cut) = link_with(LinkOptions {
                    frame_budget: budget,
                    ..Default::default()
                });
                let cancel = CancelToken::new();
                let ca = a.ctx(b.dev, cfg_a, cancel.clone());
                let cb = b.ctx(a.dev, cfg_b, CancelToken::new());
                let stopper = async {
                    if persistent {
                        tokio::time::sleep(stop_after).await;
                        cancel.cancel();
                    }
                };
                let run = async {
                    tokio::join!(
                        run_session(atx, arx, ca),
                        run_session(btx, brx, cb),
                        stopper
                    )
                };
                match tokio::time::timeout(Duration::from_secs(24 * 3600), run).await {
                    Ok((ra, rb, ())) => match (ra, rb) {
                        (Ok(x), Ok(y)) => Ok((x, y)),
                        (ra, rb) => Err(format!(
                            "session r{i}<->r{j} failed: {:?} / {:?}",
                            ra.err(),
                            rb.err()
                        )),
                    },
                    Err(_) => Err(format!("session r{i}<->r{j} hung")),
                }
            });
        }
        while let Some(r) = set.join_next().await {
            let (x, y) = r.map_err(|e| format!("task panicked: {e}"))??;
            self.stats.add(&x);
            self.stats.add(&y);
        }
        Ok(())
    }

    async fn sync_pair_clean(&mut self, i: usize, j: usize) -> Result<(), String> {
        let (a, b) = (self.reps[i].clone(), self.reps[j].clone());
        let ((atx, arx), (btx, brx), _) = link_with(LinkOptions::default());
        let mut rng = Rng(self.rng.next());
        let ca = a.ctx(
            b.dev,
            sim_config(SessionMode::UntilIdle, &mut rng),
            CancelToken::new(),
        );
        let cb = b.ctx(
            a.dev,
            sim_config(SessionMode::UntilIdle, &mut rng),
            CancelToken::new(),
        );
        let run = async { tokio::join!(run_session(atx, arx, ca), run_session(btx, brx, cb)) };
        match tokio::time::timeout(Duration::from_secs(24 * 3600), run).await {
            Ok((Ok(x), Ok(y))) => {
                self.stats.add(&x);
                self.stats.add(&y);
                Ok(())
            }
            Ok((ra, rb)) => Err(format!(
                "final session r{i}<->r{j} failed: {:?} / {:?}",
                ra.err(),
                rb.err()
            )),
            Err(_) => Err(format!("final session r{i}<->r{j} hung")),
        }
    }

    fn state(
        r: &Rep,
    ) -> (
        BTreeMap<RecordId, SyncRecord>,
        BTreeMap<RecordId, Vec<lp_model::ConflictCopy>>,
    ) {
        let recs: BTreeMap<_, _> = r
            .store
            .all_records()
            .into_iter()
            .filter(|(_, r)| !matches!(r, SyncRecord::Favorite(f) if f.purged))
            .collect();
        let conf = r
            .store
            .all_conflicts()
            .into_iter()
            .filter(|(id, _)| recs.contains_key(id))
            .collect();
        (recs, conf)
    }

    fn converged(&self) -> Result<(), String> {
        let (r0, c0) = Self::state(&self.reps[0]);
        for (k, r) in self.reps.iter().enumerate().skip(1) {
            let (rk, ck) = Self::state(r);
            if rk != r0 {
                let diff: Vec<_> = r0
                    .keys()
                    .chain(rk.keys())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .filter(|id| r0.get(id) != rk.get(id))
                    .take(3)
                    .map(|id| format!("{id:?}: r0={:?}\n  r{k}={:?}", r0.get(id), rk.get(id)))
                    .collect();
                return Err(format!(
                    "records differ between r0 and r{k}:\n{}",
                    diff.join("\n")
                ));
            }
            if ck != c0 {
                return Err(format!("conflicts differ between r0 and r{k}"));
            }
        }
        Ok(())
    }

    fn check_invariants(&self) -> Result<(), String> {
        self.converged()?;
        for (k, r) in self.reps.iter().enumerate() {
            // TC16/TC38: a purged favorite never comes back.
            for id in &self.purged {
                if let Some(f) = r.store.favorite(id) {
                    if !f.purged {
                        return Err(format!("purged favorite {id:?} resurrected on r{k}"));
                    }
                }
            }
            // Every file of every non-purged favorite is complete and verified everywhere.
            for f in r.store.favorites() {
                if f.purged {
                    continue;
                }
                if let Some(a) = &f.asset.value {
                    match r.assets.presence(&a.hash) {
                        Ok(AssetPresence::Full { size }) if size == a.size => {}
                        other => return Err(format!("r{k} lacks asset of {:?}: {other:?}", f.id)),
                    }
                }
            }
            // Conflicts stored match the records.
            for f in r.store.favorites() {
                if lp_sync::conflicts_of(&f) != r.store.conflicts(&f.id) {
                    return Err(format!(
                        "r{k} stored conflicts of {:?} disagree with the record",
                        f.id
                    ));
                }
            }
            // TC36: the effective collection tree has no cycle and no orphan.
            let p = effective_parents(&r.store.collections());
            for start in p.keys() {
                let mut seen = BTreeSet::new();
                let mut cur = Some(*start);
                while let Some(n) = cur {
                    if !seen.insert(n) {
                        return Err(format!("r{k}: collection cycle through {n:?}"));
                    }
                    cur = p.get(&n).copied().flatten();
                    if let Some(x) = cur {
                        if !p.contains_key(&x) {
                            return Err(format!("r{k}: orphan collection parent {x:?}"));
                        }
                    }
                }
            }
        }
        // Same tree everywhere.
        let t0 = effective_parents(&self.reps[0].store.collections());
        for r in &self.reps[1..] {
            if effective_parents(&r.store.collections()) != t0 {
                return Err("effective collection trees differ".into());
            }
        }
        Ok(())
    }
}

async fn simulate(seed: u64) -> Result<World, Box<(World, String)>> {
    let mut w = World::new(seed);
    let steps = 30 + w.rng.below(50);
    for r in &w.reps {
        r.store.create_text("seed", "x");
    }
    for _ in 0..steps {
        w.stats.steps += 1;
        let ms = 1 + w.rng.below(2000);
        w.advance(ms);
        let roll = w.rng.below(100);
        let r = match roll {
            0..=54 => {
                w.local_op();
                Ok(())
            }
            55..=84 => w.sessions().await,
            85..=89 => {
                let n = w.reps.len();
                if w.rng.chance(40) {
                    w.group = vec![0; n];
                    w.log("heal partition".into());
                } else {
                    w.group = (0..n).map(|_| w.rng.below(2) as u8).collect();
                    let g = w.group.clone();
                    w.log(format!("partition {g:?}"));
                }
                Ok(())
            }
            90..=94 => {
                if w.rng.chance(15) {
                    // Some replicas jump far ahead: their peers become stale (full reconciliation).
                    let jump = STALE_MEMBER_MS + 1 + w.rng.below(10 * 24 * 3600 * 1000);
                    w.advance(jump);
                    w.log("clock jump past the stale threshold".into());
                } else {
                    let i = w.rng.below(w.reps.len() as u64) as usize;
                    let skew = w.rng.below(120_000) as i64 - 60_000;
                    w.reps[i].store.set_skew_ms(skew);
                    w.log(format!("r{i} skew {skew} ms"));
                }
                Ok(())
            }
            _ => {
                w.collect_tombstones();
                Ok(())
            }
        };
        if let Err(e) = r {
            return Err(Box::new((w, e)));
        }
    }
    // Heal and sync every pair until quiet.
    w.group = vec![0; w.reps.len()];
    w.log("final full mesh".into());
    let n = w.reps.len();
    for _round in 0..4 {
        for i in 0..n {
            for j in (i + 1)..n {
                if let Err(e) = w.sync_pair_clean(i, j).await {
                    return Err(Box::new((w, e)));
                }
            }
        }
        if w.converged().is_ok() {
            // One more round so assets and conflict tables settle everywhere.
            for i in 0..n {
                for j in (i + 1)..n {
                    if let Err(e) = w.sync_pair_clean(i, j).await {
                        return Err(Box::new((w, e)));
                    }
                }
            }
            break;
        }
    }
    w.stats.end_conflicts = w.reps[0].store.conflicts_list().len() as u64;
    w.stats.cycle_fixes = lp_sync::resolve_cycles(&w.reps[0].store.collections()).len() as u64;
    match w.check_invariants() {
        Ok(()) => Ok(w),
        Err(e) => Err(Box::new((w, e))),
    }
}

fn run_seed(seed: u64) -> Result<Stats, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .map_err(|e| e.to_string())?;
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.block_on(simulate(seed))));
    match r {
        Ok(Ok(w)) => Ok(w.stats),
        Ok(Err(b)) => {
            let (w, e) = *b;
            let tail: Vec<_> = w.trace.iter().rev().take(40).rev().cloned().collect();
            Err(format!("{e}\n--- last steps ---\n{}", tail.join("\n")))
        }
        Err(p) => {
            let msg = p
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            Err(format!("panic: {msg}"))
        }
    }
}

fn run_many(start: u64, count: u64) {
    let mut failures = Vec::new();
    let mut total = Stats::default();
    for seed in start..start + count {
        match run_seed(seed) {
            Ok(st) => total.merge(&st),
            Err(e) => {
                eprintln!(
                "SIM FAILED seed={seed}\n{e}\nreplay: LP_SIM_SEED={seed} cargo test -p lp-sync --features testkit --test sim -- sim_replay --nocapture"
            );
                failures.push(seed);
                if failures.len() >= 3 {
                    break;
                }
            }
        }
    }
    eprintln!("sim: {count} seeds, {total:?}");
    assert!(failures.is_empty(), "failing seeds: {failures:?}");
}

// Case: run the random multi-replica simulation for seeds 0..200 (or LP_SIM_SEEDS).
// Expected: no seed fails: after healing, all replicas hold identical records and conflicts, every
// file, an acyclic collection tree and no live purged favorite (stops after 3 failing seeds).
#[test]
fn sim_many_seeds() {
    let n = std::env::var("LP_SIM_SEEDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(200);
    run_many(0, n);
}

// Case: LP_SIM_SEED is set: replay that one seed twice. Without LP_SIM_SEED the test does nothing.
// Expected: both runs of the seed succeed (no panic, all convergence checks pass).
#[test]
fn sim_replay() {
    let Some(seed) = std::env::var("LP_SIM_SEED")
        .ok()
        .and_then(|s| s.parse::<u64>().ok())
    else {
        return;
    };
    if let Err(e) = run_seed(seed) {
        panic!("seed {seed} failed:\n{e}");
    }
    // Replays are deterministic: a second run of the same seed gives the same result.
    assert!(run_seed(seed).is_ok());
}

// Case: simulate seeds 3, 17 and 42 twice each on fresh paused-time runtimes.
// Expected: for each seed the two full results are identical: Ok or Err alike, and the step trace,
// the stats, the state (records and conflicts) of every replica and, for a failing run, the error
// text; and each seed's run is Ok.
#[test]
fn sim_is_deterministic() {
    type Snapshot = (
        Vec<String>,
        Stats,
        Vec<(
            BTreeMap<RecordId, SyncRecord>,
            BTreeMap<RecordId, Vec<lp_model::ConflictCopy>>,
        )>,
    );
    let rt = || {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .start_paused(true)
            .build()
            .unwrap()
    };
    let snapshot = |w: &World| -> Snapshot {
        (
            w.trace.clone(),
            w.stats.clone(),
            w.reps.iter().map(World::state).collect(),
        )
    };
    let run = |seed: u64| -> Result<Snapshot, Box<(Snapshot, String)>> {
        match rt().block_on(simulate(seed)) {
            Ok(w) => Ok(snapshot(&w)),
            Err(b) => Err(Box::new((snapshot(&b.0), b.1.clone()))),
        }
    };
    for seed in [3u64, 17, 42] {
        let a = run(seed);
        let b = run(seed);
        assert_eq!(a, b, "seed {seed} replays identically");
        if let Err(b) = &a {
            panic!("seed {seed} failed: {}", b.1);
        }
    }
}

// Case: (ignored by default) run 10,000 seeds (or LP_SIM_SEEDS) starting at seed 1,000,000 (or LP_SIM_FROM;
// the nightly run starts somewhere else every day, so that it keeps meeting new situations).
// Expected: no seed fails the convergence checks.
#[test]
#[ignore]
fn sim_long_run() {
    let number = |name: &str| std::env::var(name).ok().and_then(|s| s.parse().ok());
    let n = number("LP_SIM_SEEDS").unwrap_or(10_000);
    let from = number("LP_SIM_FROM").unwrap_or(1_000_000);
    println!("seeds {from} to {}", from + n - 1);
    run_many(from, n);
}
