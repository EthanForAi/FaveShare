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
        let line = if self.json {
            v.to_string()
        } else {
            format!("event: {}", v["event"].as_str().unwrap_or("?"))
        };
        match HELD_EVENTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_mut()
        {
            Some(held) => held.push(line),
            None => println!("{line}"),
        }
    }
}

/// Events that happened before `serve` printed its "listening" line: the node starts dialing
/// the members it knows (the one it joined through) at once, and a peer that answers quickly
/// must not push its events in front of that line (scripts and tests read the port from it).
static HELD_EVENTS: std::sync::Mutex<Option<Vec<String>>> = std::sync::Mutex::new(Some(Vec::new()));

/// Prints the held events and prints later ones as they come.
fn release_events() {
    let mut held = HELD_EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    for line in held.take().unwrap_or_default() {
        println!("{line}");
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
    release_events();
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

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::{AssetHash, DeviceKind, Hlc, PauseReason, RecordId};
    use lp_node::DeviceStatus;

    const PEER: DeviceId = DeviceId([0xab; 16]);

    fn peer_hex() -> String {
        "ab".repeat(16)
    }

    // Case: every core event printed by `lp serve --json`.
    // Expected: the JSON object in the row: an `event` name in snake case plus the ids and
    // numbers of that event; simple events have only the name.
    #[test]
    fn event_json_table() {
        let hash = AssetHash([0x11; 32]);
        let hx = "11".repeat(32);
        let rows: Vec<(CoreEvent, Value)> = vec![
            (
                CoreEvent::LibraryChanged,
                json!({"event": "librarychanged"}),
            ),
            (
                CoreEvent::HistoryChanged,
                json!({"event": "historychanged"}),
            ),
            (
                CoreEvent::MembersChanged,
                json!({"event": "memberschanged"}),
            ),
            (
                CoreEvent::RemovedFromGroup,
                json!({"event": "removedfromgroup"}),
            ),
            (
                CoreEvent::ItemArrived {
                    id: RecordId([0xcd; 16]),
                    title: "a private title".into(),
                    from: PEER,
                },
                json!({"event": "item_arrived", "id": "cd".repeat(16), "from": peer_hex()}),
            ),
            (
                CoreEvent::PeerStatus {
                    peer: PEER,
                    online: true,
                },
                json!({"event": "peer_status", "peer": peer_hex(), "online": true}),
            ),
            (
                CoreEvent::PeerStatus {
                    peer: PEER,
                    online: false,
                },
                json!({"event": "peer_status", "peer": peer_hex(), "online": false}),
            ),
            (
                CoreEvent::TransferProgress {
                    hash,
                    done: 5,
                    total: 10,
                    incoming: true,
                },
                json!({"event": "transfer_progress", "hash": hx, "done": 5, "total": 10, "incoming": true}),
            ),
            (
                CoreEvent::TransferFinished {
                    hash,
                    ok: false,
                    incoming: false,
                },
                json!({"event": "transfer_finished", "hash": hx, "ok": false, "incoming": false}),
            ),
            (
                CoreEvent::TransferPaused {
                    hash,
                    reason: PauseReason::Disconnected,
                },
                json!({"event": "transfer_paused", "hash": hx, "reason": "Disconnected"}),
            ),
            (
                CoreEvent::TransferPaused {
                    hash,
                    reason: PauseReason::NetworkNotAllowed,
                },
                json!({"event": "transfer_paused", "hash": hx, "reason": "NetworkNotAllowed"}),
            ),
            (
                CoreEvent::TransferPaused {
                    hash,
                    reason: PauseReason::NoSpace { needed: 9 },
                },
                json!({"event": "transfer_paused", "hash": hx, "reason": "NoSpace { needed: 9 }"}),
            ),
            (
                CoreEvent::DeliveryChanged { peer: PEER },
                json!({"event": "delivery_changed", "peer": peer_hex()}),
            ),
            (
                CoreEvent::VersionMismatch {
                    peer: PEER,
                    peer_max: 7,
                },
                json!({"event": "version_mismatch", "peer": peer_hex(), "peer_max": 7}),
            ),
            (
                CoreEvent::JoinAttemptFailed { attempts: 3 },
                json!({"event": "join_attempt_failed", "attempts": 3}),
            ),
        ];
        for (e, want) in rows {
            assert_eq!(event_json(&e), want, "{e:?}");
        }
    }

    // Case: an arrived favorite with a title.
    // Expected: the title (user content) is not in the printed event at all.
    #[test]
    fn event_json_never_prints_titles() {
        let v = event_json(&CoreEvent::ItemArrived {
            id: RecordId([1; 16]),
            title: "TOP-SECRET-TITLE".into(),
            from: PEER,
        });
        assert!(!v.to_string().contains("TOP-SECRET-TITLE"));
        assert_eq!(v.as_object().unwrap().len(), 3);
    }

    // Case: a member as printed by `lp members --json`, for this device and for a removed
    // phone with pending changes.
    // Expected: device id in hex, name, kind code, flags, the status code name and the
    // pending count.
    #[test]
    fn member_json_fields() {
        let me = MemberInfo {
            device: PEER,
            name: "Studio Mac".into(),
            kind: DeviceKind::Mac,
            is_self: true,
            online: false,
            removed: false,
            status: DeviceStatus::SavedHere,
            last_seen: Hlc::ZERO,
            pending_changes: 0,
            person: PEER,
            person_name: None,
        };
        assert_eq!(
            member_json(&me),
            json!({
                "device": peer_hex(), "name": "Studio Mac", "kind": "mac", "this_device": true,
                "online": false, "removed": false, "status": "SavedHere", "pending_changes": 0,
            })
        );
        let other = MemberInfo {
            name: "小明的 iPhone".into(),
            kind: DeviceKind::Iphone,
            is_self: false,
            online: true,
            removed: true,
            status: DeviceStatus::Downloading { have: 1, total: 2 },
            pending_changes: 12,
            ..me
        };
        assert_eq!(
            member_json(&other),
            json!({
                "device": peer_hex(), "name": "小明的 iPhone", "kind": "iphone",
                "this_device": false, "online": true, "removed": true,
                "status": "Downloading { have: 1, total: 2 }", "pending_changes": 12,
            })
        );
    }

    // Case: the runtime the sync commands run on.
    // Expected: it builds, and a task with a timer runs on it.
    #[test]
    fn runtime_runs_timers() {
        let rt = runtime().unwrap();
        let v = rt.block_on(async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            7
        });
        assert_eq!(v, 7);
    }
}
