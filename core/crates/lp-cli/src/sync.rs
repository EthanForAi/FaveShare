//! Sync commands: `serve`, `group create`, `join`, `members`, `remove`, `status`, `passwd`.
//!
//! Keys and the group configuration live in `<dir>/secrets` (`FileSecretStore`, 0600 files) —
//! the CLI stand-in for the Keychain.

use lp_model::{CoreError, CoreEvent, DeviceId, EventSink, Result, SyncStore};
use lp_node::{FileSecretStore, KdfParams, MemberInfo, Node, NodeConfig, Profile, Tuning};
use serde_json::{json, Value};
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Prints events, one line each.
struct PrintSink {
    json: bool,
}

fn event_json(e: &CoreEvent) -> Value {
    match e {
        CoreEvent::ItemArrived { id, from, .. } => {
            json!({"event": "item_arrived", "id": id.to_hex(), "from": from.to_hex()})
        }
        CoreEvent::PeerStatus { peer, online } => {
            json!({"event": "peer_status", "peer": peer.to_hex(), "online": online})
        }
        CoreEvent::TransferProgress {
            hash,
            done,
            total,
            incoming,
        } => {
            json!({"event": "transfer_progress", "hash": hash.to_hex(), "done": done, "total": total, "incoming": incoming})
        }
        CoreEvent::TransferFinished { hash, ok, incoming } => {
            json!({"event": "transfer_finished", "hash": hash.to_hex(), "ok": ok, "incoming": incoming})
        }
        CoreEvent::TransferPaused { hash, reason } => {
            json!({"event": "transfer_paused", "hash": hash.to_hex(), "reason": format!("{reason:?}")})
        }
        CoreEvent::DeliveryChanged { peer } => {
            json!({"event": "delivery_changed", "peer": peer.to_hex()})
        }
        CoreEvent::VersionMismatch { peer, peer_max } => {
            json!({"event": "version_mismatch", "peer": peer.to_hex(), "peer_max": peer_max})
        }
        CoreEvent::JoinAttemptFailed { attempts } => {
            json!({"event": "join_attempt_failed", "attempts": attempts})
        }
        // Titles are user content: never printed.
        other => json!({"event": format!("{other:?}").to_lowercase()}),
    }
}

impl EventSink for PrintSink {
    fn emit(&self, e: CoreEvent) {
        if matches!(
            e,
            CoreEvent::LibraryChanged | CoreEvent::DeliveryChanged { .. }
        ) && !self.json
        {
            return; // noisy in text mode
        }
        let v = event_json(&e);
        if self.json {
            println!("{v}");
        } else {
            println!("event: {}", v["event"].as_str().unwrap_or("?"));
        }
    }
}

pub struct NodeOpts<'a> {
    pub dir: &'a Path,
    pub phone: bool,
    pub json: bool,
    pub network: bool,
    pub port: Option<u16>,
    pub bind: Option<IpAddr>,
    pub kdf: KdfParams,
    pub print_events: bool,
}

pub fn runtime() -> Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| CoreError::Io(e.to_string()))
}

pub async fn start(o: &NodeOpts<'_>) -> Result<Node> {
    std::fs::create_dir_all(o.dir)?;
    let secrets = Arc::new(FileSecretStore::open(o.dir.join("secrets"))?);
    let events: Arc<dyn EventSink> = if o.print_events {
        Arc::new(PrintSink { json: o.json })
    } else {
        Arc::new(lp_model::NullSink)
    };
    let mut tuning = Tuning {
        kdf: o.kdf,
        ..Tuning::default()
    };
    if !o.network {
        tuning.maintenance_interval = None;
    }
    let cfg = NodeConfig {
        data_dir: o.dir.to_path_buf(),
        device_name: "lp-cli".to_string(),
        device_kind: if o.phone {
            lp_model::DeviceKind::Iphone
        } else {
            lp_model::DeviceKind::Mac
        },
        profile: if o.phone {
            Profile::Phone
        } else {
            Profile::Desktop
        },
        secrets,
        events,
        listen_port: o.port,
        listen_addr: o.bind,
        network_allowed: o.network,
        tuning,
    };
    Node::start(cfg).await
}

/// `lp serve`: run until Ctrl-C (or stdin closes with `--until-stdin-closes`), printing events.
/// Changes made by other `lp` processes on the same directory are picked up by polling.
pub async fn serve(
    o: &NodeOpts<'_>,
    peers: &[String],
    until_stdin_closes: bool,
    issue_device_code: bool,
) -> Result<()> {
    let node = start(o).await?;
    for p in peers {
        node.add_static_peer(p)?;
    }
    let port = node
        .wait_listening(Duration::from_secs(10))
        .await
        .ok_or(CoreError::NetworkNotAllowed)?;
    let id = node.device_id().to_hex();
    // "Add my device": a joiner with this code becomes one of this person's devices.
    let device_code = if issue_device_code {
        Some(node.new_device_code()?)
    } else {
        None
    };
    if o.json {
        println!(
            "{}",
            json!({"listening": port, "device": id, "code": node.short_code(), "device_code": device_code})
        );
    } else {
        println!(
            "listening on port {port} (device {id}, code {})",
            node.short_code()
        );
        if let Some(c) = &device_code {
            println!("add-my-device code: {c} (valid 10 minutes)");
        }
    }
    let poll = {
        let node = node.clone();
        async move {
            let store = node.store().clone();
            let mut seq = store.current_seq().unwrap_or(0);
            let mut members = store.membership_log().map(|l| l.len()).unwrap_or(0);
            loop {
                tokio::time::sleep(Duration::from_millis(250)).await;
                let s = store.current_seq().unwrap_or(seq);
                if s != seq {
                    seq = s;
                    node.notify_local_change();
                }
                let m = store.membership_log().map(|l| l.len()).unwrap_or(members);
                if m != members {
                    members = m;
                    node.notify_membership_changed();
                }
            }
        }
    };
    let stop = async move {
        if until_stdin_closes {
            let _ = tokio::task::spawn_blocking(|| {
                let mut sink = Vec::new();
                let _ = std::io::Read::read_to_end(&mut std::io::stdin(), &mut sink);
            })
            .await;
        } else {
            let _ = tokio::signal::ctrl_c().await;
        }
    };
    tokio::select! {
        _ = poll => {}
        _ = stop => {}
    }
    node.shutdown().await;
    Ok(())
}

pub fn member_json(m: &MemberInfo) -> Value {
    json!({
        "device": m.device.to_hex(),
        "name": m.name,
        "kind": lp_node::kind_code(m.kind),
        "this_device": m.is_self,
        "online": m.online,
        "removed": m.removed,
        "status": format!("{:?}", m.status),
        "pending_changes": m.pending_changes,
    })
}

/// A device by full hex id, unique hex prefix, or exact name.
pub fn resolve_device(node: &Node, s: &str) -> Result<DeviceId> {
    let st = node.group_state()?;
    if let Some(d) = DeviceId::from_hex(s) {
        return Ok(d);
    }
    let lower = s.to_lowercase();
    let hits: Vec<&MemberInfo> = st
        .members
        .iter()
        .filter(|m| m.device.to_hex().starts_with(&lower) || m.name == s)
        .collect();
    match hits.as_slice() {
        [one] => Ok(one.device),
        [] => Err(CoreError::NotFound(format!("device {s}"))),
        _ => Err(CoreError::Invalid(format!("ambiguous device {s}"))),
    }
}
