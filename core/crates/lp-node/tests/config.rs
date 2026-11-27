//! `NodeConfig` and `Tuning`: the documented defaults and how the node treats the values.

mod common;

use common::*;
use lp_model::{DeviceKind, NullSink, PROTOCOL_VERSION};
use lp_node::{
    KdfParams, MemorySecretStore, Node, NodeConfig, Profile, Tuning, DEVICE_CODE_TTL, SERVICE_TYPE,
};
use lp_sync::SessionMode;
use std::net::{IpAddr, Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

fn tmp() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

// Case: `Tuning::default()`.
// Expected: the production values documented on the struct: 5 s connect, 15 s handshake,
// 60 s join, maintenance every 6 h starting after 60 s, 25 s background grace, 1 GiB phone
// free-space floor, production KDF (64 MiB, 8 passes, 1 lane), no frame tap, dial back-off
// 250 ms → 30 s, reconnect back-off 500 ms → 30 s, persistent sessions with a 300 ms batch
// delay speaking the current protocol version.
#[test]
fn tuning_defaults_are_the_production_values() {
    let t = Tuning::default();
    assert_eq!(t.connect_timeout, Duration::from_secs(5));
    assert_eq!(t.handshake_timeout, Duration::from_secs(15));
    assert_eq!(t.join_timeout, Duration::from_secs(60));
    assert_eq!(t.maintenance_interval, Some(Duration::from_secs(6 * 3600)));
    assert_eq!(t.maintenance_first_delay, Duration::from_secs(60));
    assert_eq!(t.background_grace, Duration::from_secs(25));
    assert_eq!(t.phone_min_free_bytes, 1024 * 1024 * 1024);
    assert_eq!(
        t.kdf,
        KdfParams {
            m_kib: 65536,
            t: 8,
            p: 1
        }
    );
    assert!(t.frame_tap.is_none());
    assert_eq!(t.dial_backoff.nominal(0), Duration::from_millis(250));
    assert_eq!(t.dial_backoff.nominal(1), Duration::from_millis(500));
    assert_eq!(t.dial_backoff.nominal(60), Duration::from_secs(30));
    assert_eq!(t.reconnect_backoff.nominal(0), Duration::from_millis(500));
    assert_eq!(t.reconnect_backoff.nominal(1), Duration::from_secs(1));
    assert_eq!(t.reconnect_backoff.nominal(60), Duration::from_secs(30));
    assert_eq!(t.session.batch_delay, Duration::from_millis(300));
    assert_eq!(t.session.mode, SessionMode::Persistent);
    assert_eq!(t.session.proto_max, PROTOCOL_VERSION);
}

// Case: `NodeConfig::new(dir, name, secrets, events)`.
// Expected: a desktop Mac, any free port on the wildcard address, network allowed, default
// tuning (checked through two of its values).
#[test]
fn node_config_new_is_a_desktop_node_with_the_network_allowed() {
    let c = NodeConfig::new(
        "/some/dir",
        "Studio Mac",
        Arc::new(MemorySecretStore::new()),
        Arc::new(NullSink),
    );
    assert_eq!(c.data_dir, PathBuf::from("/some/dir"));
    assert_eq!(c.device_name, "Studio Mac");
    assert_eq!(c.device_kind, DeviceKind::Mac);
    assert_eq!(c.profile, Profile::Desktop);
    assert_eq!(c.listen_port, None);
    assert_eq!(c.listen_addr, None);
    assert!(c.network_allowed);
    assert_eq!(c.tuning.join_timeout, Duration::from_secs(60));
    assert_eq!(c.tuning.kdf, KdfParams::DEFAULT);
}

// Case: the public constants the apps rely on.
// Expected: Bonjour service `_localpocket._tcp`; "Add my device" codes last 10 minutes.
#[test]
fn public_constants() {
    assert_eq!(SERVICE_TYPE, "_localpocket._tcp");
    assert_eq!(DEVICE_CODE_TTL, Duration::from_secs(600));
}

// Case: every device kind, through `kind_code`.
// Expected: the lower-case code the apps use as TXT `k`.
#[test]
fn kind_code_table() {
    let rows = [
        (DeviceKind::Mac, "mac"),
        (DeviceKind::Iphone, "iphone"),
        (DeviceKind::Ipad, "ipad"),
        (DeviceKind::Windows, "windows"),
        (DeviceKind::Android, "android"),
        (DeviceKind::Other, "other"),
    ];
    for (k, want) in rows {
        assert_eq!(lp_node::kind_code(k), want, "{k:?}");
    }
}

// Case: a node configured with a fixed listen port (a port that was free a moment ago).
// Expected: it listens on exactly that port, advertises it, and uses the same port again
// after the network gate closes and reopens.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_configured_listen_port_is_used_and_kept() {
    let root = tmp();
    let port = {
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        l.local_addr().unwrap().port()
    };
    let mut cfg = node_config(
        "Mac",
        root.path(),
        Profile::Desktop,
        tuning(),
        Arc::new(MemorySecretStore::new()),
        Arc::new(Recorder::default()),
    );
    cfg.listen_port = Some(port);
    let node = Node::start(cfg).await.unwrap();
    assert_eq!(
        node.wait_listening(Duration::from_secs(5)).await,
        Some(port)
    );
    assert_eq!(node.discovery_info().unwrap().port, port);
    node.set_network_allowed(false);
    wait_until(5, "listener closed", || node.listen_port().is_none()).await;
    node.set_network_allowed(true);
    assert_eq!(
        node.wait_listening(Duration::from_secs(5)).await,
        Some(port)
    );
    node.shutdown().await;
}

// Case: a node bound to 127.0.0.1 (as every test node is).
// Expected: a TCP connection to 127.0.0.1:<port> is accepted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_listener_binds_the_configured_address() {
    let root = tmp();
    let a = Dev::start("Mac", root.path()).await;
    let port = a.port().await;
    let s = tokio::net::TcpStream::connect((IpAddr::V4(Ipv4Addr::LOCALHOST), port)).await;
    assert!(s.is_ok(), "{s:?}");
    a.node.shutdown().await;
}

// Case: every device kind and both profiles configured on a fresh node.
// Expected: TXT `k` and `n` follow the kind (`n` is the generic name, never the device name),
// TXT `v` is the protocol version, `i` is "1" (nearby invites, since 0f0ee15), and there is
// no `g` without a group.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn discovery_txt_follows_the_configured_kind() {
    let rows = [
        (DeviceKind::Mac, Profile::Desktop, "mac", "Mac"),
        (DeviceKind::Iphone, Profile::Phone, "iphone", "iPhone"),
        (DeviceKind::Ipad, Profile::Phone, "ipad", "iPad"),
        (
            DeviceKind::Windows,
            Profile::Desktop,
            "windows",
            "Windows PC",
        ),
        (DeviceKind::Android, Profile::Phone, "android", "Android"),
        (DeviceKind::Other, Profile::Desktop, "other", "Device"),
    ];
    for (kind, profile, k, n) in rows {
        let root = tmp();
        let mut cfg = node_config(
            "Wen's very personal device name",
            root.path(),
            profile,
            tuning(),
            Arc::new(MemorySecretStore::new()),
            Arc::new(Recorder::default()),
        );
        cfg.device_kind = kind;
        let node = Node::start(cfg).await.unwrap();
        let port = node.wait_listening(Duration::from_secs(5)).await.unwrap();
        let info = node.discovery_info().unwrap();
        assert_eq!(info.service_type, "_localpocket._tcp");
        assert_eq!(info.port, port);
        assert_eq!(
            info.txt,
            vec![
                ("v".to_string(), PROTOCOL_VERSION.to_string()),
                ("k".to_string(), k.to_string()),
                ("n".to_string(), n.to_string()),
                ("c".to_string(), node.short_code()),
                ("i".to_string(), "1".to_string()),
            ],
            "{kind:?}"
        );
        node.shutdown().await;
    }
}

// Case: the tuning asks for `UntilIdle` sessions (which end as soon as both sides are idle).
// Expected: the node overrides it: sessions are always persistent, so two idle nodes are
// still connected one second after they became idle, with no disconnect event.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn session_mode_is_always_persistent() {
    let root = tmp();
    let mut t = tuning();
    t.session.mode = SessionMode::UntilIdle;
    let a = Dev::start_with("Mac", &root.path().join("a"), Profile::Desktop, t.clone()).await;
    let b = Dev::start_with("Mac 2", &root.path().join("b"), Profile::Desktop, t).await;
    a.node.create_group(PW).await.unwrap();
    b.join_mine(&a, PW).await.unwrap();
    wait_until(5, "connected", || a.online() == 1 && b.online() == 1).await;
    let id = a.note("idle afterwards");
    wait_until(5, "synced", || b.has(&id)).await;
    wait_until(5, "acked", || {
        a.node.sync_status().unwrap().pending_changes == 0
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!((a.online(), b.online()), (1, 1));
    assert_eq!(
        a.events
            .count(|e| matches!(e, lp_model::CoreEvent::PeerStatus { online: false, .. })),
        0
    );
    a.node.shutdown().await;
    b.node.shutdown().await;
}
