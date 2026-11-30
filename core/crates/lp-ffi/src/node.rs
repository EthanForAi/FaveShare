//! [`LocalPocketNode`]: the object the app creates. It owns a Tokio runtime, the running
//! `lp_node::Node` and the event pump, and exposes everything `LocalPocketCore` needs.
//!
//! Threading: every method is safe from any thread. Methods that touch SQLite or the network
//! are `async`; they run on the core's runtime (store calls on its blocking pool) and can be
//! awaited from Swift's executor. Cheap getters are synchronous.

use crate::error::FfiError;
use crate::events::{EventPump, FfiEventListener, Resolve};
use crate::platform::{FfiSecretStore, SecretsAdapter};
use crate::runtime::CoreRuntime;
use crate::types::*;
use lp_model::{wall_ms, DeviceKind, FavoriteKind, RecordId};
use lp_net::Backoff;
use lp_node::{KdfParams, Node, NodeConfig, Tuning};
use lp_store::{CollectionFilter, KindFilter, ListQuery, LocalState};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Largest page any list call returns.
const MAX_PAGE: u32 = 2000;
/// How long `set_network_allowed(true)`, `set_foreground(true)` and un-pausing wait for the
/// listener, so `discovery_info()` right afterwards has a port to advertise. Binding takes
/// milliseconds; the bound only matters when the gate stays closed (paused, removed).
const LISTEN_WAIT: Duration = Duration::from_millis(500);

/// The running FaveShare core. Create one per process (one data directory) and keep it for
/// the app's lifetime; call [`LocalPocketNode::shutdown`] before dropping it.
#[derive(uniffi::Object)]
pub struct LocalPocketNode {
    node: Node,
    events: EventPump,
    data_dir: PathBuf,
    kind: DeviceKind,
    /// Wrong passwords this device tried per host since the last success (estimate of the
    /// admitter's per-address limit).
    join_failures: Mutex<HashMap<String, u32>>,
    shut: AtomicBool,
    // Last: dropped after everything that may still hold runtime resources.
    rt: CoreRuntime,
}

fn test_tuning() -> Tuning {
    Tuning {
        kdf: KdfParams::INSECURE_TEST,
        dial_backoff: Backoff::new(Duration::from_millis(50), Duration::from_millis(500)),
        reconnect_backoff: Backoff::new(Duration::from_millis(100), Duration::from_secs(1)),
        maintenance_interval: None,
        background_grace: Duration::from_millis(500),
        ..Tuning::default()
    }
}

impl Drop for LocalPocketNode {
    fn drop(&mut self) {
        self.events.stop();
    }
}

// Internal helpers (not exported).
impl LocalPocketNode {
    fn check_open(&self) -> Result<(), FfiError> {
        if self.shut.load(Ordering::SeqCst) {
            Err(FfiError::Closed)
        } else {
            Ok(())
        }
    }

    /// Runs a store/node call on the runtime's blocking pool.
    async fn blocking<T, F>(&self, f: F) -> Result<T, FfiError>
    where
        T: Send + 'static,
        F: FnOnce(&Node) -> Result<T, FfiError> + Send + 'static,
    {
        self.check_open()?;
        let node = self.node.clone();
        self.rt
            .run(async move {
                tokio::task::spawn_blocking(move || f(&node))
                    .await
                    .map_err(|_| FfiError::Internal {
                        detail: "blocking task failed".into(),
                    })?
            })
            .await
    }

    /// [`Self::blocking`] for other modules of this crate.
    pub(crate) async fn run_blocking<T, F>(&self, f: F) -> Result<T, FfiError>
    where
        T: Send + 'static,
        F: FnOnce(&Node) -> Result<T, FfiError> + Send + 'static,
    {
        self.blocking(f).await
    }

    /// The running node, if not shut down.
    pub(crate) fn node_handle(&self) -> Result<Node, FfiError> {
        self.check_open()?;
        Ok(self.node.clone())
    }

    pub(crate) fn runtime(&self) -> &CoreRuntime {
        &self.rt
    }

    /// Waits (bounded) until the listener is bound when the gate should be open.
    async fn settle_listener(&self) {
        let node = self.node.clone();
        let _ = self
            .rt
            .run(async move {
                node.wait_listening(LISTEN_WAIT).await;
                Ok(())
            })
            .await;
    }
}

#[uniffi::export]
impl LocalPocketNode {
    /// Opens (creating if needed) the data directory and starts the core: store, listener
    /// (while the network allows), periodic maintenance. Blocks briefly while the databases
    /// open. `secrets` is the Keychain adapter; `listener` receives events on a core thread.
    #[uniffi::constructor]
    pub fn start(
        config: FfiNodeConfig,
        secrets: Arc<dyn FfiSecretStore>,
        listener: Arc<dyn FfiEventListener>,
    ) -> Result<Arc<Self>, FfiError> {
        if config.data_dir.trim().is_empty() {
            return Err(FfiError::Invalid {
                detail: "empty data directory".into(),
            });
        }
        let data_dir = PathBuf::from(&config.data_dir);
        std::fs::create_dir_all(&data_dir)?;
        let rt = CoreRuntime::new()?;
        let events = EventPump::start(Some(listener))?;
        let kind: DeviceKind = config.device_kind.into();
        let mut cfg = NodeConfig::new(
            &data_dir,
            &config.device_name,
            Arc::new(SecretsAdapter(secrets)),
            Arc::new(events.clone()),
        );
        cfg.device_kind = kind;
        cfg.profile = config.profile.into();
        cfg.listen_port = config.listen_port;
        cfg.network_allowed = config.network_allowed;
        if config.test_mode {
            cfg.tuning = test_tuning();
            cfg.listen_addr = Some(IpAddr::V4(Ipv4Addr::LOCALHOST));
        }
        let node = match rt.handle().block_on(Node::start(cfg)) {
            Ok(n) => n,
            Err(e) => {
                events.stop();
                return Err(e.into());
            }
        };
        let resolver: Arc<dyn Resolve> = node.store().clone();
        events.set_resolver(resolver);
        Ok(Arc::new(LocalPocketNode {
            node,
            events,
            data_dir,
            kind,
            join_failures: Mutex::new(HashMap::new()),
            shut: AtomicBool::new(false),
            rt,
        }))
    }

    /// Stops sync (sessions say goodbye), closes the listener and stops the event thread. The
    /// data stays on disk. Every later call fails with `Closed`.
    pub async fn shutdown(&self) {
        if self.shut.swap(true, Ordering::SeqCst) {
            return;
        }
        let node = self.node.clone();
        let _ = self
            .rt
            .run(async move {
                node.shutdown().await;
                Ok(())
            })
            .await;
        self.events.stop();
    }

    /// Replaces (or with `None` removes) the event listener.
    pub fn set_event_listener(&self, listener: Option<Arc<dyn FfiEventListener>>) {
        self.events.set_listener(listener);
    }

    // ------------------------------------------------------------------ identity

    /// This device's id (hex).
    pub fn device_id(&self) -> String {
        self.node.device_id().to_hex()
    }

    /// This device's current name.
    pub fn device_name(&self) -> String {
        self.node.store().device_name()
    }

    pub fn device_kind(&self) -> FfiDeviceKind {
        self.kind.into()
    }

    /// Short code shown during setup (TXT `c`).
    pub fn short_code(&self) -> String {
        self.node.short_code()
    }

    /// The device model nearby devices see before joining ("iPhone 17", TXT `n`) instead of the
    /// generic "iPhone". Never pass the user's device name.
    pub fn set_model_name(&self, model: Option<String>) {
        self.node.set_model_name(model);
    }

    pub fn data_dir(&self) -> String {
        path_str(&self.data_dir)
    }

    // ------------------------------------------------------------------ favorites

    /// One page of live favorites (pinned first, then newest), with delivery badges.
    pub async fn favorites(
        &self,
        query: FfiFavoriteQuery,
    ) -> Result<Vec<FfiFavoriteSummary>, FfiError> {
        self.blocking(move |n| {
            let collection = match opt_rid(&query.collection_id)? {
                Some(c) => CollectionFilter::In(c),
                None if query.unsorted_only => CollectionFilter::Unsorted,
                None => CollectionFilter::All,
            };
            let q = ListQuery {
                text: query.text,
                collection,
                kind: query.kind.into(),
                offset: query.offset as usize,
                limit: query.limit.min(MAX_PAGE) as usize,
            };
            if q.limit == 0 {
                return Ok(Vec::new());
            }
            let rows = n.store().list(&q)?;
            let ids: Vec<RecordId> = rows.iter().map(|r| r.id).collect();
            let states = n.delivery_states(&ids)?;
            let me = n.device_id();
            Ok(rows
                .into_iter()
                .zip(states)
                .map(|(r, d)| summary(r, d, me))
                .collect())
        })
        .await
    }

    /// Detail of a favorite (also for items in Recently Deleted).
    pub async fn favorite(&self, id: String) -> Result<FfiFavoriteDetail, FfiError> {
        self.blocking(move |n| {
            let id = rid(&id)?;
            let d = n.store().favorite(&id)?;
            // The store keeps a content-free tombstone of a permanently deleted favorite
            // (until every member has acknowledged it). For the app it is gone.
            if d.purged {
                return Err(FfiError::NotFound {
                    what: format!("favorite {id}"),
                });
            }
            let del = n.delivery(&id)?;
            let me = n.device_id();
            let people = n.store().people()?;
            let origin_person = people.person_of(&d.summary.origin_device);
            let added_by = (origin_person != people.person_of(&me))
                .then(|| people.name_of(&origin_person).map(str::to_string))
                .flatten();
            let store = n.store().clone();
            let name = move |dev: &lp_model::DeviceId| {
                if *dev == me {
                    store.device_name()
                } else {
                    store.device_display_name(dev)
                }
            };
            Ok(FfiFavoriteDetail {
                body: d.body,
                notes: d.notes,
                tags: d.tags,
                file_path: d.file_path.as_deref().map(path_str),
                keep_offline: d.keep_offline,
                origin_name: name(&d.summary.origin_device),
                team: d.team,
                added_by,
                deleted_ms: d.deleted_at.map(ms),
                delivery_lines: del.lines.into_iter().map(Into::into).collect(),
                conflicts: d
                    .conflicts
                    .into_iter()
                    .map(|c| conflict(c, &name))
                    .collect(),
                summary: summary(d.summary, del.state, me),
            })
        })
        .await
    }

    /// Creates a text, link or code favorite; returns its id.
    pub async fn create_text(
        &self,
        kind: FfiFavoriteKind,
        title: Option<String>,
        body: String,
        collection_id: Option<String>,
    ) -> Result<String, FfiError> {
        self.blocking(move |n| {
            let kind: FavoriteKind = kind.into();
            let title = title.filter(|t| !t.trim().is_empty());
            Ok(n.store()
                .create_text(kind, title.as_deref(), &body, opt_rid(&collection_id)?)?
                .to_hex())
        })
        .await
    }

    /// Copies a file into the asset store (streamed, hashed, de-duplicated) and saves it as a
    /// favorite. Missing source → `SourceMissing`; not enough space → `NoSpace`.
    pub async fn import_file(
        &self,
        path: String,
        title: Option<String>,
        collection_id: Option<String>,
    ) -> Result<FfiSaveResult, FfiError> {
        self.blocking(move |n| {
            let title = title.filter(|t| !t.trim().is_empty());
            Ok(n.store()
                .import_file(
                    PathBuf::from(path).as_path(),
                    title.as_deref(),
                    opt_rid(&collection_id)?,
                )?
                .into())
        })
        .await
    }

    /// Edits title, body and/or notes (`None` = unchanged).
    pub async fn update(
        &self,
        id: String,
        title: Option<String>,
        body: Option<String>,
        notes: Option<String>,
    ) -> Result<(), FfiError> {
        self.blocking(move |n| {
            Ok(n.store().update(
                &rid(&id)?,
                title.as_deref(),
                body.as_deref(),
                notes.as_deref(),
            )?)
        })
        .await
    }

    pub async fn set_tags(&self, id: String, tags: Vec<String>) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().set_tags(&rid(&id)?, &tags)?))
            .await
    }

    /// Moves favorites to a collection (`None` = Unsorted).
    pub async fn move_favorites(
        &self,
        ids: Vec<String>,
        collection_id: Option<String>,
    ) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().move_to(&rids(&ids)?, opt_rid(&collection_id)?)?))
            .await
    }

    pub async fn set_pinned(&self, id: String, pinned: bool) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().set_pinned(&rid(&id)?, pinned)?))
            .await
    }

    /// Moves to Recently Deleted (on every group device).
    pub async fn delete(&self, ids: Vec<String>) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().delete(&rids(&ids)?)?))
            .await
    }

    pub async fn restore(&self, ids: Vec<String>) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().restore(&rids(&ids)?)?))
            .await
    }

    /// Permanently deletes items that are in Recently Deleted.
    pub async fn purge(&self, ids: Vec<String>) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().purge(&rids(&ids)?)?))
            .await
    }

    /// Recently Deleted, newest deletion first.
    pub async fn trash(&self) -> Result<Vec<FfiTrashItem>, FfiError> {
        self.blocking(|n| {
            Ok(n.store()
                .trash(wall_ms())?
                .into_iter()
                .map(Into::into)
                .collect())
        })
        .await
    }

    /// Resolves a favorite's conflicts. Returns the id of the copy made by `KeepBoth`.
    pub async fn resolve_conflict(
        &self,
        id: String,
        choice: FfiConflictChoice,
    ) -> Result<Option<String>, FfiError> {
        self.blocking(move |n| {
            Ok(n.store()
                .resolve_conflict(&rid(&id)?, choice.into())?
                .map(|c| c.to_hex()))
        })
        .await
    }

    /// Probable duplicates (same bytes or same text), never merged automatically.
    pub async fn duplicate_suggestions(&self) -> Result<Vec<FfiDuplicateGroup>, FfiError> {
        self.blocking(|n| {
            Ok(n.store()
                .duplicate_suggestions()?
                .into_iter()
                .map(Into::into)
                .collect())
        })
        .await
    }

    /// Sidebar counts without listing rows.
    pub async fn counts(&self) -> Result<FfiCounts, FfiError> {
        self.blocking(|n| {
            let s = n.store();
            let c = s.library_counts()?;
            let by_collection = s
                .collections()?
                .into_iter()
                .map(|c| (c.id.to_hex(), c.count))
                .collect();
            Ok(FfiCounts {
                all: c.all,
                unsorted: c.unsorted,
                trash: c.trash,
                history: s.history().count()?,
                by_collection,
            })
        })
        .await
    }

    // ------------------------------------------------------------------ collections

    /// Live collections (repaired tree) with counts, by name.
    pub async fn collections(&self) -> Result<Vec<FfiCollection>, FfiError> {
        self.blocking(|n| {
            Ok(n.store()
                .collections()?
                .into_iter()
                .map(Into::into)
                .collect())
        })
        .await
    }

    pub async fn create_collection(
        &self,
        name: String,
        parent_id: Option<String>,
    ) -> Result<String, FfiError> {
        self.blocking(move |n| {
            Ok(n.store()
                .create_collection(&name, opt_rid(&parent_id)?)?
                .to_hex())
        })
        .await
    }

    pub async fn rename_collection(&self, id: String, name: String) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().rename_collection(&rid(&id)?, &name)?))
            .await
    }

    pub async fn set_collection_color(&self, id: String, color: u8) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().set_collection_color(&rid(&id)?, color)?))
            .await
    }

    /// Moves a collection under another (`None` = top level). Refuses cycles.
    pub async fn set_collection_parent(
        &self,
        id: String,
        parent_id: Option<String>,
    ) -> Result<(), FfiError> {
        self.blocking(move |n| {
            Ok(n.store()
                .set_collection_parent(&rid(&id)?, opt_rid(&parent_id)?)?)
        })
        .await
    }

    /// Shares a collection (with its sub-collections and favorites) with the whole team, or
    /// makes it private to this person again, which withdraws it from teammates' devices.
    pub async fn set_collection_team(&self, id: String, team: bool) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().set_collection_team(&rid(&id)?, team)?))
            .await
    }

    /// `delete_contents == false` moves its favorites to Unsorted.
    pub async fn delete_collection(
        &self,
        id: String,
        delete_contents: bool,
    ) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().delete_collection(&rid(&id)?, delete_contents)?))
            .await
    }

    // ------------------------------------------------------------------ files on this device

    /// Starts downloading a favorite's file (on-demand). Returns the current state; progress
    /// arrives as transfer events.
    pub async fn ensure_local(&self, id: String) -> Result<FfiLocalState, FfiError> {
        self.blocking(move |n| Ok(n.ensure_local(&rid(&id)?)?.into()))
            .await
    }

    pub async fn set_keep_offline(&self, id: String, keep: bool) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.set_keep_offline(&rid(&id)?, keep)?))
            .await
    }

    /// Path of the complete local file, or `None` if it is not on this device. Counts as
    /// "opened" for the phone's eviction rules.
    pub async fn file_path(&self, id: String) -> Result<Option<String>, FfiError> {
        self.blocking(move |n| {
            let id = rid(&id)?;
            let p = n.store().favorite_file_path(&id)?;
            if p.is_some() {
                let _ = n.store().mark_opened(&id, wall_ms());
            }
            Ok(p.as_deref().map(path_str))
        })
        .await
    }

    /// Stores a JPEG thumbnail (≤ 512 px) for a favorite this device created. Returns its hash.
    /// Fails with `Invalid` for favorites created elsewhere (architecture §14).
    pub async fn set_thumbnail(&self, id: String, jpeg: Vec<u8>) -> Result<String, FfiError> {
        self.blocking(move |n| Ok(n.store().set_thumbnail(&rid(&id)?, &jpeg)?.to_hex()))
            .await
    }

    /// Favorites created on this device whose file is here but that have no thumbnail yet
    /// (images, videos and files), at most `limit`.
    pub async fn thumbnail_jobs(&self, limit: u32) -> Result<Vec<FfiThumbnailJob>, FfiError> {
        self.blocking(move |n| {
            let s = n.store();
            let me = n.device_id();
            let mut out = Vec::new();
            for kind in [KindFilter::Images, KindFilter::Files] {
                let mut offset = 0;
                loop {
                    let q = ListQuery {
                        kind,
                        offset,
                        limit: 500,
                        ..Default::default()
                    };
                    let page = s.list(&q)?;
                    let len = page.len();
                    for f in page {
                        if out.len() >= limit as usize {
                            return Ok(out);
                        }
                        if f.origin_device != me
                            || f.thumb.is_some()
                            || f.local_state != LocalState::Local
                        {
                            continue;
                        }
                        if let Some(p) = f.asset.and_then(|h| s.file_path(&h)) {
                            out.push(FfiThumbnailJob {
                                favorite_id: f.id.to_hex(),
                                kind: f.kind.into(),
                                file_path: path_str(&p),
                                filename: f.filename,
                                mime: f.mime,
                            });
                        }
                    }
                    if len < 500 {
                        break;
                    }
                    offset += len;
                }
            }
            Ok(out)
        })
        .await
    }

    // ------------------------------------------------------------------ history

    /// Clipboard history (pinned first, then newest), filtered by text / file name.
    pub async fn history(
        &self,
        search: String,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<FfiHistoryClip>, FfiError> {
        self.blocking(move |n| {
            let store = n.store();
            let rows =
                store
                    .history()
                    .list(&search, offset as usize, limit.min(MAX_PAGE * 5) as usize)?;
            let ttl = store.clip_file_ttl_ms();
            let mut out = Vec::with_capacity(rows.len());
            for c in rows {
                let from = c.from_device;
                let received =
                    (from.is_some() && c.asset_hash.is_some()).then(|| FfiReceivedFile {
                        requested: c.want,
                        downloaded: store.clip_file(&c.id).ok().flatten().is_some(),
                        // Sent items don't expire (they follow the History limits).
                        expires_ms: if c.sent {
                            0
                        } else {
                            (c.downloaded_at_ms.unwrap_or(c.copied_at_ms) + ttl) as i64
                        },
                    });
                let mut f: FfiHistoryClip = c.into();
                f.from_device_name = from.map(|d| store.device_display_name(&d));
                f.received_file = received;
                out.push(f);
            }
            Ok(out)
        })
        .await
    }

    /// Records a clip. Returns its id, or `None` for a repeat of the latest clip, when history
    /// is off, or when the source app is excluded.
    pub async fn record_clip(&self, clip: FfiNewClip) -> Result<Option<String>, FfiError> {
        self.blocking(move |n| Ok(n.store().record_clip(clip.into())?.map(|i| i.to_hex())))
            .await
    }

    /// Saves a clip as a favorite. For file clips the app passes the path it resolved from
    /// the bookmark (`None` = use the recorded path). Gone → `SourceMissing` (clip marked).
    pub async fn favorite_from_history(
        &self,
        clip_id: String,
        resolved_path: Option<String>,
    ) -> Result<FfiSaveResult, FfiError> {
        self.blocking(move |n| {
            Ok(n.store()
                .favorite_from_history(&rid(&clip_id)?, resolved_path.map(PathBuf::from))?
                .into())
        })
        .await
    }

    /// A clip's content, for copying it again.
    pub async fn clip_content(&self, id: String) -> Result<FfiClipContent, FfiError> {
        self.blocking(move |n| {
            let id = rid(&id)?;
            let c = n.store().history().get(&id)?;
            if c.from_device.is_some() && !c.kind.is_textual() {
                return Ok(match n.store().clip_file_named(&id)? {
                    Some(p) => FfiClipContent::File { path: path_str(&p) },
                    None => FfiClipContent::Unavailable,
                });
            }
            Ok(clip_content(c))
        })
        .await
    }

    /// Downloads an image or file copied on another of your devices (a tap in History).
    /// Progress arrives as transfer events; the copy is deleted after the clip setting.
    pub async fn download_clip(&self, id: String) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.download_clip(&rid(&id)?)?))
            .await
    }

    /// Stores a small JPEG preview (at most 24 KB) of an image, video or file clip; it goes to
    /// your other devices with the clipboard offer so they show it before downloading.
    pub async fn set_clip_thumbnail(&self, id: String, jpeg: Vec<u8>) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().set_clip_thumbnail(&rid(&id)?, &jpeg)?))
            .await
    }

    /// The preview of a clip (made here or received with the offer), if any.
    pub async fn clip_thumbnail(&self, id: String) -> Result<Option<Vec<u8>>, FfiError> {
        self.blocking(move |n| Ok(n.store().clip_thumbnail(&rid(&id)?)?))
            .await
    }

    /// Marks (or clears) "source missing" on a file clip (e.g. its bookmark no longer resolves).
    pub async fn mark_clip_source_missing(
        &self,
        id: String,
        missing: bool,
    ) -> Result<(), FfiError> {
        self.blocking(move |n| {
            Ok(n.store()
                .history()
                .mark_source_missing(&rid(&id)?, missing)?)
        })
        .await
    }

    pub async fn set_clip_pinned(&self, id: String, pinned: bool) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.store().history().set_pinned(&rid(&id)?, pinned)?))
            .await
    }

    /// Removes clips; returns how many were removed.
    pub async fn remove_clips(&self, ids: Vec<String>) -> Result<u64, FfiError> {
        self.blocking(move |n| Ok(n.store().history().remove(&rids(&ids)?)? as u64))
            .await
    }

    /// Clears history except pinned clips; returns how many were removed.
    pub async fn clear_history(&self) -> Result<u64, FfiError> {
        self.blocking(|n| Ok(n.store().history().clear()? as u64))
            .await
    }

    // ------------------------------------------------------------------ group

    pub async fn group_state(&self) -> Result<FfiGroupState, FfiError> {
        self.blocking(|n| Ok(n.group_state()?.into())).await
    }

    /// Creates a group with this device as founder (password ≥ 10 characters).
    /// `person_name`: what teammates will see for this person, if any.
    pub async fn create_group(
        &self,
        password: String,
        person_name: Option<String>,
    ) -> Result<(), FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        self.rt
            .run(async move { Ok(node.create_team(&password, person_name.as_deref()).await?) })
            .await
    }

    /// Leaves the group on this device only (teammates see it removed; the library stays).
    pub async fn leave_group(&self) -> Result<(), FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        self.rt
            .run(async move { Ok(node.leave_group().await?) })
            .await
    }

    /// Leaves the shared group with all of my devices (any of them can); they stay linked as
    /// My devices and keep syncing everything with each other.
    pub async fn leave_shared(&self) -> Result<(), FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        self.rt
            .run(async move { Ok(node.leave_shared().await?) })
            .await
    }

    /// Removes every device of a teammate (`person_id` from a member). Returns how many.
    pub async fn remove_person(&self, person_id: String) -> Result<u32, FfiError> {
        self.blocking(move |n| Ok(n.remove_person(&did(&person_id)?)? as u32))
            .await
    }

    /// Issues a one-time invite for a QR code: `my_device` = "Add my device" (the joiner
    /// becomes yours), else "Invite family" (a new person). Valid 10 minutes, once; replaces
    /// any earlier invite or device code.
    pub fn new_invite(&self, my_device: bool) -> Result<FfiInvite, FfiError> {
        self.check_open()?;
        let inv = self.node.new_invite(my_device)?;
        Ok(FfiInvite {
            code: inv.code,
            my_device: inv.my_device,
            expires_ms: inv.expires_ms as i64,
            port: self.node.listen_port(),
        })
    }

    /// Joins through the device at `host:port` with the invite code it shows (scanned or
    /// typed), without the password. `name`: yours, if the invite makes you a new person.
    /// A wrong or expired code throws `WrongDeviceCode`.
    pub async fn join_with_invite(
        &self,
        host: String,
        port: u16,
        code: String,
        name: Option<String>,
    ) -> Result<FfiJoinResult, FfiError> {
        self.check_open()?;
        let ep = endpoint(&host, port);
        let node = self.node.clone();
        let j = self
            .rt
            .run(async move { Ok(node.join_with_invite(&ep, &code, name).await?) })
            .await?;
        Ok(FfiJoinResult {
            admitter_name: j.admitter_name,
            members: j.members.into_iter().map(Into::into).collect(),
        })
    }

    /// Sets the name teammates see for this device's person.
    pub async fn set_person_name(&self, name: String) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.set_person_name(&name)?)).await
    }

    /// Issues a one-time "Add my device" code (`XXXX-XXXX`, valid 10 minutes, replaces any
    /// earlier one). A device that joins through this one with it becomes this person's device.
    pub fn new_device_code(&self) -> Result<String, FfiError> {
        self.check_open()?;
        Ok(self.node.new_device_code()?)
    }

    /// Withdraws the "Add my device" code.
    pub fn cancel_device_code(&self) {
        self.node.cancel_device_code();
    }

    /// Joins the group of the member at `host:port`. A wrong password throws
    /// `WrongPassword { attempts_left }`; a locked-out address `TooManyAttempts`.
    /// `join_as`: a new person, or this person's device with the code the other device shows
    /// (a wrong or expired code throws `WrongDeviceCode`).
    pub async fn join(
        &self,
        host: String,
        port: u16,
        password: String,
        join_as: FfiJoinAs,
    ) -> Result<FfiJoinResult, FfiError> {
        self.check_open()?;
        let ep = endpoint(&host, port);
        let key = host.trim().trim_end_matches('.').to_lowercase();
        let node = self.node.clone();
        let choice = match join_as {
            FfiJoinAs::NewPerson { name } => lp_node::JoinChoice::NewPerson { name },
            FfiJoinAs::MyDevice { code } => lp_node::JoinChoice::MyDevice { code },
        };
        let r = self
            .rt
            .run(async move { Ok(node.join_as(&ep, &password, choice).await?) })
            .await;
        let mut failures = self.join_failures.lock().unwrap_or_else(|p| p.into_inner());
        match r {
            Ok(j) => {
                failures.remove(&key);
                Ok(FfiJoinResult {
                    admitter_name: j.admitter_name,
                    members: j.members.into_iter().map(Into::into).collect(),
                })
            }
            Err(FfiError::WrongPassword { .. }) => {
                let n = failures.entry(key).or_insert(0);
                *n += 1;
                let per_lockout = lp_crypto::RateLimitConfig::default().failures_per_lockout;
                Err(FfiError::WrongPassword {
                    attempts_left: Some(per_lockout.saturating_sub(*n)),
                })
            }
            Err(e @ FfiError::TooManyAttempts { .. }) => {
                failures.remove(&key);
                Err(e)
            }
            Err(e) => Err(e),
        }
    }

    // ------------------------------------------------------------------ nearby invites

    /// Devices on this network that can be invited (FaveShare open there, not in this
    /// device's group). Refresh on `FfiEvent::NearbyChanged`.
    pub fn nearby_devices(&self) -> Vec<FfiNearbyDevice> {
        if self.check_open().is_err() {
            return Vec::new();
        }
        self.node.nearby_devices().into_iter().map(Into::into).collect()
    }

    /// Invites a nearby device (it must be online now). Returns once it shows the invitation
    /// with the same number; the answer arrives as `FfiEvent::InviteAnswered`. Without a
    /// group, one is made when it accepts (random password nobody needs).
    /// `mine`: "Add my device" — it becomes another device of this person and gets all
    /// favorites, Only me included (else a new person who sees only Team collections).
    pub async fn invite(&self, nearby_id: String, mine: bool) -> Result<FfiOutgoingInvite, FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        let o = self
            .rt
            .run(async move { Ok(node.invite_as(&nearby_id, mine).await?) })
            .await?;
        Ok(FfiOutgoingInvite {
            id: o.id,
            number: o.number,
        })
    }

    /// Withdraws an invitation this device sent.
    pub fn cancel_invite(&self, id: u64) {
        if self.check_open().is_err() {
            return;
        }
        self.node.cancel_invite(id);
    }

    /// The invitation waiting for an answer here, if any (e.g. after the screen reopened).
    pub fn pending_invite(&self) -> Option<FfiIncomingInvite> {
        if self.check_open().is_err() {
            return None;
        }
        self.node.pending_invite().map(Into::into)
    }

    /// Answers the invitation `id`. Accept: leaves the current group (if any) and joins the
    /// inviter's as a new person (`name`: what teammates see). Returns the join result, or
    /// `None` after a decline. `NotFound` if it was withdrawn or timed out.
    pub async fn answer_invite(
        &self,
        id: u64,
        accept: bool,
        name: Option<String>,
    ) -> Result<Option<FfiJoinResult>, FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        let r = self
            .rt
            .run(async move { Ok(node.answer_invite(id, accept, name).await?) })
            .await?;
        Ok(r.map(|j| FfiJoinResult {
            admitter_name: j.admitter_name,
            members: j.members.into_iter().map(Into::into).collect(),
        }))
    }

    // ------------------------------------------------------------------ ask to join

    /// Asks a nearby device (`can_ask_to_join`) to let this person join its shared group as a
    /// new person; `name`: what its screen shows and teammates see (else this device's model
    /// is shown). Returns once the request is on its way with the number both screens show;
    /// the answer arrives as `FfiEvent::JoinRequestAnswered`. Joining moves all of my devices.
    pub async fn ask_to_join(
        &self,
        nearby_id: String,
        name: Option<String>,
    ) -> Result<FfiOutgoingJoinRequest, FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        let o = self
            .rt
            .run(async move { Ok(node.ask_to_join(&nearby_id, name).await?) })
            .await?;
        Ok(FfiOutgoingJoinRequest {
            id: o.id,
            number: o.number,
        })
    }

    /// Withdraws a request this device sent.
    pub fn cancel_join_request(&self, id: u64) {
        if self.check_open().is_err() {
            return;
        }
        self.node.cancel_join_request(id);
    }

    /// The request waiting for an answer here, if any.
    pub fn pending_join_request(&self) -> Option<FfiIncomingJoinRequest> {
        if self.check_open().is_err() {
            return None;
        }
        self.node.pending_join_request().map(Into::into)
    }

    /// Answers the request `id`. Accept: the asker's person joins this device's shared group
    /// as a new person (one is made if there is none); returns once it is admitted.
    /// `NotFound` if it was withdrawn or timed out.
    pub async fn answer_join_request(&self, id: u64, accept: bool) -> Result<(), FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        self.rt
            .run(async move { Ok(node.answer_join_request(id, accept).await?) })
            .await
    }

    /// Removes another of my devices; it is told at once if connected and keeps its data. A
    /// teammate's device is refused (`Invalid`): remove the whole person (`remove_person`).
    pub async fn remove_member(&self, device_id: String) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.remove_member(&did(&device_id)?)?))
            .await
    }

    pub async fn change_password(&self, new_password: String) -> Result<(), FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        self.rt
            .run(async move { Ok(node.change_password(&new_password).await?) })
            .await
    }

    /// The password as typed on this device, if known.
    pub async fn reveal_password(&self) -> Result<Option<String>, FfiError> {
        self.blocking(|n| Ok(n.reveal_password()?)).await
    }

    pub async fn rename_this_device(&self, name: String) -> Result<(), FfiError> {
        self.blocking(move |n| Ok(n.rename_this_device(&name)?))
            .await
    }

    // ------------------------------------------------------------------ sync and platform

    pub async fn sync_status(&self) -> Result<FfiSyncStatus, FfiError> {
        self.blocking(|n| Ok(n.sync_status()?.into())).await
    }

    /// Sends pending changes, retries downloads and redials unreachable peers now.
    pub fn sync_now(&self) {
        if self.check_open().is_err() {
            return;
        }
        let _g = self.rt.handle().enter();
        self.node.sync_now();
    }

    /// The platform's network rule (iPhone: Wi-Fi; Mac: Wi-Fi or Ethernet). When allowed,
    /// waits (≤ 0.5 s) for the listener so `discovery_info` has a port.
    pub async fn set_network_allowed(&self, allowed: bool) {
        if self.check_open().is_err() {
            return;
        }
        {
            let _g = self.rt.handle().enter();
            self.node.set_network_allowed(allowed);
        }
        if allowed {
            self.settle_listener().await;
        }
    }

    /// App lifecycle (phones wind down in the background, reconnect in the foreground).
    pub async fn set_foreground(&self, foreground: bool) {
        if self.check_open().is_err() {
            return;
        }
        {
            let _g = self.rt.handle().enter();
            self.node.set_foreground(foreground);
        }
        if foreground {
            self.settle_listener().await;
        }
    }

    /// What to advertise over Bonjour; `None` while sync is not allowed.
    pub fn discovery_info(&self) -> Option<FfiDiscoveryInfo> {
        if self.check_open().is_err() {
            return None;
        }
        self.node.discovery_info().map(Into::into)
    }

    /// All current Bonjour results; members of this group (by TXT `g`) are dialed.
    pub fn peers_changed(&self, peers: Vec<FfiPeer>) {
        if self.check_open().is_err() {
            return;
        }
        let _g = self.rt.handle().enter();
        self.node
            .peers_changed(peers.into_iter().map(Into::into).collect());
    }

    /// Dials a fixed `host:port` in addition to Bonjour (remembered).
    pub fn add_static_peer(&self, host: String, port: u16) -> Result<(), FfiError> {
        self.check_open()?;
        let _g = self.rt.handle().enter();
        Ok(self.node.add_static_peer(&endpoint(&host, port))?)
    }

    pub fn remove_static_peer(&self, endpoint_str: String) -> Result<(), FfiError> {
        self.check_open()?;
        let _g = self.rt.handle().enter();
        Ok(self.node.remove_static_peer(&endpoint_str)?)
    }

    /// Fixed addresses this device dials (`host:port`).
    pub fn static_peers(&self) -> Result<Vec<String>, FfiError> {
        self.check_open()?;
        Ok(self.node.static_peers()?)
    }

    // ------------------------------------------------------------------ settings and storage

    pub async fn settings(&self) -> Result<FfiSettings, FfiError> {
        self.blocking(|n| Ok(n.store().settings()?.into())).await
    }

    /// Saves settings; applies "sync paused" and the phone download threshold at once.
    pub async fn update_settings(&self, settings: FfiSettings) -> Result<(), FfiError> {
        let resumed = self
            .blocking(move |n| {
                let new: lp_store::Settings = settings.into();
                let old = n.store().settings()?;
                n.store().update_settings(&new)?;
                if old.sync_paused != new.sync_paused {
                    n.set_sync_paused(new.sync_paused)?;
                }
                if old.phone_auto_download_mb != new.phone_auto_download_mb {
                    n.notify_assets_changed();
                }
                Ok(old.sync_paused && !new.sync_paused)
            })
            .await?;
        if resumed {
            self.settle_listener().await;
        }
        Ok(())
    }

    pub async fn storage_report(&self) -> Result<FfiStorageReport, FfiError> {
        self.blocking(|n| Ok(n.store().storage_report()?.into()))
            .await
    }

    /// Cleanup now: trash expiry, history retention and cache cap, orphaned files, tombstones,
    /// phone eviction.
    pub async fn run_maintenance(&self) -> Result<FfiMaintenanceReport, FfiError> {
        self.check_open()?;
        let node = self.node.clone();
        self.rt
            .run(async move { Ok(node.run_maintenance().await?.into()) })
            .await
    }
}
