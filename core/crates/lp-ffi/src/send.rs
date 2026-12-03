//! "Send to …" for the apps (`docs/protocol-send.md`).
//!
//! * A running app: [`LocalPocketNode::send_targets`], [`LocalPocketNode::send_items`] and,
//!   on iPhone, [`LocalPocketNode::send_kit`] to hand the Share Extension what it needs.
//! * The iPhone Share Extension: [`FfiKitSender`], made from that kit, sends without a node.
//!
//! Receiving needs nothing from the app but the [`crate::FfiEvent::SentItemsArrived`] event.

use crate::error::FfiError;
use crate::node::LocalPocketNode;
use crate::runtime::CoreRuntime;
use crate::types::{did, FfiDeviceKind, FfiFavoriteKind};
use lp_node::{SendItem, SendKit, SendOutcome, SendProgress, SendRefusal, SendTarget};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// How long one connection attempt may take from the Share Extension.
const KIT_CONNECT_TIMEOUT: Duration = Duration::from_secs(4);

/// One thing to send: `text` for text, links and code; `path` for a file on this device.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSendItem {
    pub kind: FfiFavoriteKind,
    /// File name the other device shows (files).
    pub name: Option<String>,
    pub mime: Option<String>,
    pub text: Option<String>,
    pub path: Option<String>,
    /// Small JPEG preview (≤ 24 KB), optional.
    pub thumb: Option<Vec<u8>>,
}

impl From<FfiSendItem> for SendItem {
    fn from(i: FfiSendItem) -> Self {
        SendItem {
            kind: i.kind.into(),
            name: i.name,
            mime: i.mime,
            text: i.text,
            path: i.path.map(PathBuf::from),
            thumb: i.thumb,
        }
    }
}

/// One of my other devices.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSendTarget {
    pub device_id: String,
    pub name: String,
    pub kind: FfiDeviceKind,
    /// Connected now.
    pub online: bool,
    /// Last reached at a known address (Unix ms), 0 if never.
    pub last_seen_ms: i64,
    /// Bonjour instance it was last found under (kit targets; the app's own list leaves it
    /// empty).
    pub instance: Option<String>,
}

impl From<SendTarget> for FfiSendTarget {
    fn from(t: SendTarget) -> Self {
        FfiSendTarget {
            device_id: t.device.to_hex(),
            name: t.name,
            kind: t.kind.into(),
            online: t.online,
            last_seen_ms: t.last_seen_ms as i64,
            instance: None,
        }
    }
}

/// Why the other device said no.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSendRefusal {
    /// History is off there: "Turn on History on <device>."
    HistoryOff,
    /// Not enough space there (`needed` bytes in [`FfiSendOutcome::Refused`]).
    NoSpace,
    /// Not one of your devices any more.
    NotYourDevice,
    /// It is getting the same file another way right now: try again.
    Busy,
    /// It needs a newer FaveShare.
    NeedsUpdate,
}

/// How a send ended. Errors (not reachable, timed out, file gone) are thrown instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiSendOutcome {
    /// `stored` items are in the other device's History; `failed` arrived damaged.
    Sent {
        stored: u32,
        failed: u32,
    },
    Refused {
        reason: FfiSendRefusal,
        needed: u64,
    },
}

impl From<SendOutcome> for FfiSendOutcome {
    fn from(o: SendOutcome) -> Self {
        match o {
            SendOutcome::Sent { stored, failed } => FfiSendOutcome::Sent { stored, failed },
            SendOutcome::Refused(r) => {
                let (reason, needed) = match r {
                    SendRefusal::HistoryOff => (FfiSendRefusal::HistoryOff, 0),
                    SendRefusal::NoSpace { needed } => (FfiSendRefusal::NoSpace, needed),
                    SendRefusal::NotYourDevice => (FfiSendRefusal::NotYourDevice, 0),
                    SendRefusal::Busy => (FfiSendRefusal::Busy, 0),
                    SendRefusal::NeedsUpdate => (FfiSendRefusal::NeedsUpdate, 0),
                };
                FfiSendOutcome::Refused { reason, needed }
            }
        }
    }
}

/// Progress of a send, called from a core thread: bytes sent of the bytes that have to go.
#[uniffi::export(foreign)]
pub trait FfiSendProgress: Send + Sync {
    fn progress(&self, done: u64, total: u64);
}

struct ProgressAdapter(Arc<dyn FfiSendProgress>);
impl SendProgress for ProgressAdapter {
    fn progress(&self, done: u64, total: u64) {
        self.0.progress(done, total);
    }
}

fn adapt(p: Option<Arc<dyn FfiSendProgress>>) -> Option<Arc<dyn SendProgress>> {
    p.map(|p| Arc::new(ProgressAdapter(p)) as Arc<dyn SendProgress>)
}

#[uniffi::export]
impl LocalPocketNode {
    /// Your other devices you can send to, computers first.
    pub async fn send_targets(&self) -> Result<Vec<FfiSendTarget>, FfiError> {
        self.run_blocking(|n| Ok(n.send_targets()?.into_iter().map(Into::into).collect()))
            .await
    }

    /// Sends `items` (at most 100) to one of [`LocalPocketNode::send_targets`]. Works while
    /// the network is allowed, in the background too. Throws when the device can't be
    /// reached; a "no" from it is [`FfiSendOutcome::Refused`].
    pub async fn send_items(
        &self,
        target_device_id: String,
        items: Vec<FfiSendItem>,
        progress: Option<Arc<dyn FfiSendProgress>>,
    ) -> Result<FfiSendOutcome, FfiError> {
        let detail = format!(
            "to={} {}",
            crate::node::short(&target_device_id),
            items_summary(&items)
        );
        let started = std::time::Instant::now();
        let r: Result<FfiSendOutcome, FfiError> = async {
            let target = did(&target_device_id)?;
            let items: Vec<SendItem> = items.into_iter().map(Into::into).collect();
            let node = self.node_handle()?;
            let p = adapt(progress);
            let out = self
                .runtime()
                .run(async move { Ok(node.send_items(&target, items, p).await?) })
                .await?;
            Ok(out.into())
        }
        .await;
        log_send("send.items", &detail, started, &r);
        r
    }

    /// What the iPhone Share Extension needs to send as this device ([`FfiKitSender`]):
    /// this device's Noise key (secret: keep it in the Keychain, shared with the extension
    /// only), the group id and your other devices with their last addresses. `None` without
    /// a group. Make it again when devices or addresses change.
    pub async fn send_kit(&self) -> Result<Option<Vec<u8>>, FfiError> {
        self.run_blocking(|n| Ok(n.send_kit()?.map(|k| k.to_vec())))
            .await
    }
}

/// Sends without a running core, from a kit made by [`LocalPocketNode::send_kit`] (the
/// iPhone Share Extension). Owns a small runtime of its own.
#[derive(uniffi::Object)]
pub struct FfiKitSender {
    kit: SendKit,
    // Last: dropped after the kit's work is done.
    rt: CoreRuntime,
}

#[uniffi::export]
impl FfiKitSender {
    /// Reads the kit. Throws `Corrupt` for anything else.
    #[uniffi::constructor]
    pub fn new(kit: Vec<u8>) -> Result<Arc<Self>, FfiError> {
        let kit = SendKit::decode(&kit)?;
        Ok(Arc::new(FfiKitSender {
            kit,
            rt: CoreRuntime::new()?,
        }))
    }

    /// This device's id and name, as in the kit.
    pub fn device_id(&self) -> String {
        self.kit.device.to_hex()
    }

    pub fn device_name(&self) -> String {
        self.kit.name.clone()
    }

    /// The devices this kit can send to, computers first (as when it was made). `online`
    /// is always false here: browse Bonjour to see which answer.
    pub fn targets(&self) -> Vec<FfiSendTarget> {
        self.kit
            .targets
            .iter()
            .map(|t| FfiSendTarget {
                device_id: t.device.to_hex(),
                name: t.name.clone(),
                kind: t.kind.into(),
                online: false,
                last_seen_ms: t.last_seen_ms as i64,
                instance: t.instance.clone(),
            })
            .collect()
    }

    /// Sends `items` to `target_device_id`. `extra_endpoints` ("host:port"): what a Bonjour
    /// browse found just now; the kit's own addresses for the target are tried first.
    pub async fn send(
        &self,
        target_device_id: String,
        extra_endpoints: Vec<String>,
        items: Vec<FfiSendItem>,
        progress: Option<Arc<dyn FfiSendProgress>>,
    ) -> Result<FfiSendOutcome, FfiError> {
        // The kit's last-known addresses too (tried after the browse's): a send that times out
        // shows which ones it waited on.
        let kit_endpoints = did(&target_device_id)
            .ok()
            .and_then(|d| self.kit.targets.iter().find(|t| t.device == d))
            .map(|t| t.endpoints.join(","))
            .unwrap_or_default();
        let detail = format!(
            "to={} {} extra_endpoints={} kit_endpoints={}",
            crate::node::short(&target_device_id),
            items_summary(&items),
            extra_endpoints.join(","),
            kit_endpoints
        );
        let started = std::time::Instant::now();
        let r = self
            .send_inner(target_device_id, extra_endpoints, items, progress)
            .await;
        log_send("send.kit", &detail, started, &r);
        r
    }
}

impl FfiKitSender {
    async fn send_inner(
        &self,
        target_device_id: String,
        extra_endpoints: Vec<String>,
        items: Vec<FfiSendItem>,
        progress: Option<Arc<dyn FfiSendProgress>>,
    ) -> Result<FfiSendOutcome, FfiError> {
        let target = did(&target_device_id)?;
        let items: Vec<SendItem> = items.into_iter().map(Into::into).collect();
        let p = adapt(progress);
        // The kit stays with the object; the runtime task gets its own copy of the bytes.
        let kit_bytes = self.kit.encode()?;
        let out = self
            .rt
            .run(async move {
                let kit = SendKit::decode(&kit_bytes)?;
                Ok(lp_node::send_with_kit(
                    &kit,
                    &target,
                    &extra_endpoints,
                    items,
                    p,
                    KIT_CONNECT_TIMEOUT,
                )
                .await?)
            })
            .await?;
        Ok(out.into())
    }
}

/// `items=2 (text 120 B, image 3.4 MB)`: kinds and sizes only, never names or text.
fn items_summary(items: &[FfiSendItem]) -> String {
    let parts: Vec<String> = items
        .iter()
        .take(10)
        .map(|i| {
            let size = match (&i.text, &i.path) {
                (Some(t), _) => t.len() as u64,
                (None, Some(p)) => std::fs::metadata(p).map(|m| m.len()).unwrap_or(0),
                _ => 0,
            };
            format!("{} {size} B", crate::node::variant(&i.kind).to_lowercase())
        })
        .collect();
    let more = if items.len() > 10 { ", …" } else { "" };
    format!("items={} ({}{more})", items.len(), parts.join(", "))
}

fn log_send(
    label: &str,
    detail: &str,
    started: std::time::Instant,
    r: &Result<FfiSendOutcome, FfiError>,
) {
    use crate::activity_log::{write, FfiLogLevel};
    let ms = started.elapsed().as_millis();
    match r {
        Ok(o) => write(
            FfiLogLevel::Info,
            "op",
            &format!("{label} {detail} → {o:?} in {ms} ms"),
        ),
        Err(e) => write(
            FfiLogLevel::Warn,
            "op",
            &format!(
                "{label} {detail} → failed in {ms} ms: {}",
                crate::node::error_summary(e)
            ),
        ),
    }
}
