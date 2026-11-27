#![allow(dead_code)]
//! Helpers for the `LocalPocketNode` integration tests: an in-memory Keychain, a recording
//! event listener, and nodes on temporary directories (test mode: loopback, fast KDF).
//! The node is created outside any runtime, as Swift does; async methods are driven by
//! `block` on a throw-away current-thread runtime.

use lp_ffi::*;
use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PW: &str = "correct horse battery";

#[derive(Default)]
pub struct MemSecrets(pub Mutex<HashMap<String, Vec<u8>>>);
impl FfiSecretStore for MemSecrets {
    fn get(&self, key: String) -> Result<Option<Vec<u8>>, FfiError> {
        Ok(self.0.lock().unwrap().get(&key).cloned())
    }
    fn set(&self, key: String, value: Vec<u8>) -> Result<(), FfiError> {
        self.0.lock().unwrap().insert(key, value);
        Ok(())
    }
    fn delete(&self, key: String) -> Result<(), FfiError> {
        self.0.lock().unwrap().remove(&key);
        Ok(())
    }
}

#[derive(Default)]
pub struct Events(pub Mutex<Vec<FfiEvent>>);
impl FfiEventListener for Events {
    fn on_event(&self, event: FfiEvent) {
        self.0.lock().unwrap().push(event);
    }
}
impl Events {
    pub fn all(&self) -> Vec<FfiEvent> {
        self.0.lock().unwrap().clone()
    }
    pub fn any(&self, f: impl Fn(&FfiEvent) -> bool) -> bool {
        self.0.lock().unwrap().iter().any(f)
    }
    pub fn count(&self, f: impl Fn(&FfiEvent) -> bool) -> usize {
        self.0.lock().unwrap().iter().filter(|e| f(e)).count()
    }
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }
    /// Blocks (at most `secs`) until an event matches.
    pub fn wait(&self, secs: u64, what: &str, f: impl Fn(&FfiEvent) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(secs);
        while !self.any(&f) {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for event: {what}; got {:?}",
                self.all()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

pub fn block<F: Future>(f: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(f)
}

pub fn config(dir: &Path, name: &str) -> FfiNodeConfig {
    FfiNodeConfig {
        data_dir: dir.to_string_lossy().into_owned(),
        device_name: name.into(),
        device_kind: FfiDeviceKind::Mac,
        profile: FfiProfile::Desktop,
        listen_port: None,
        network_allowed: true,
        test_mode: true,
    }
}

pub struct TestNode {
    pub node: Arc<LocalPocketNode>,
    pub events: Arc<Events>,
    pub secrets: Arc<MemSecrets>,
}

impl std::ops::Deref for TestNode {
    type Target = LocalPocketNode;
    fn deref(&self) -> &LocalPocketNode {
        &self.node
    }
}

pub fn start_with(cfg: FfiNodeConfig, secrets: Arc<MemSecrets>) -> TestNode {
    let events = Arc::new(Events::default());
    let node = LocalPocketNode::start(cfg, secrets.clone(), events.clone()).expect("node starts");
    TestNode {
        node,
        events,
        secrets,
    }
}

pub fn start(dir: &Path, name: &str) -> TestNode {
    start_with(config(dir, name), Arc::new(MemSecrets::default()))
}

pub fn query() -> FfiFavoriteQuery {
    FfiFavoriteQuery {
        text: String::new(),
        collection_id: None,
        unsorted_only: false,
        kind: FfiKindFilter::All,
        offset: 0,
        limit: 200,
    }
}

/// Polls `f` every 20 ms until it is true or `secs` passed.
pub async fn wait_for<F, Fut>(what: &str, secs: u64, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !f().await {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// A saves a text favorite; returns its id.
pub async fn note(n: &LocalPocketNode, body: &str) -> String {
    n.create_text(FfiFavoriteKind::Text, None, body.into(), None)
        .await
        .unwrap()
}

/// `a` founds a group and `b` joins it as another device of the same person (with the code
/// `a` shows); waits until both see each other online. Returns `a`'s port.
pub async fn pair(a: &TestNode, b: &TestNode) -> u16 {
    a.create_group(PW.into(), None).await.unwrap();
    a.set_network_allowed(true).await;
    let port = a.discovery_info().expect("advertised").port;
    let code = a.new_device_code().unwrap();
    b.join(
        "127.0.0.1".into(),
        port,
        PW.into(),
        FfiJoinAs::MyDevice { code },
    )
    .await
    .unwrap();
    wait_for("both online", 10, || async {
        a.sync_status().await.unwrap().online_peers == 1
            && b.sync_status().await.unwrap().online_peers == 1
    })
    .await;
    port
}

pub fn not_found(what: &str) -> FfiError {
    FfiError::NotFound { what: what.into() }
}

pub fn invalid(detail: &str) -> FfiError {
    FfiError::Invalid {
        detail: detail.into(),
    }
}
