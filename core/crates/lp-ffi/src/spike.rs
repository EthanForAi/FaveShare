//! CORE-00 spike API: proves every kind of FFI interaction the real API needs.
//!
//! - sync method returning a `Vec` of records ([`CoreHandle::list_items`])
//! - errors mapped from `CoreError` ([`CoreHandle::get_item`], [`CoreHandle::add_item`])
//! - async methods on the core's Tokio runtime ([`CoreHandle::echo_after`],
//!   [`CoreHandle::net_loopback_check`], which also exercises lp-net on the device)
//! - events delivered from a Rust background thread ([`CoreHandle::start_ticker`])
//! - a foreign trait called from Rust ([`CoreHandle::device_key`] → `SecretStore`)
//!
//! TODO(integration): delete this module (and `CoreHandle::spike`) when CORE-07 lands.

use crate::core::CoreHandle;
use crate::error::FfiError;
use lp_model::{AssetHash, CoreError, CoreEvent, EventSink, FrameReceiver, FrameSender, RecordId};
use rand::RngCore;
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A row shown by the spike UI.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SpikeItem {
    /// UUIDv7 as hex.
    pub id: String,
    pub title: String,
    /// Unix time in milliseconds.
    pub created_at_ms: u64,
}

/// Secret-store key for the spike's device key.
pub const DEVICE_KEY: &str = "device-key";

pub(crate) struct SpikeState {
    items: Mutex<Vec<SpikeItem>>,
}

impl SpikeState {
    /// Seeds three rows and checks the data directory is writable.
    pub(crate) fn open(dir: &Path) -> Result<Self, FfiError> {
        std::fs::write(dir.join(".lp-ffi-spike"), b"ok")?;
        let items = ["Created in Rust", "Through UniFFI", "Into SwiftUI"].iter().map(|t| new_item(t)).collect();
        Ok(Self { items: Mutex::new(items) })
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn new_item(title: &str) -> SpikeItem {
    SpikeItem { id: RecordId::new().to_hex(), title: title.to_string(), created_at_ms: now_ms() }
}

#[uniffi::export]
impl CoreHandle {
    /// All spike rows, oldest first.
    pub fn list_items(&self) -> Vec<SpikeItem> {
        self.spike.items.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// Adds a row and emits `LibraryChanged`. Throws `Invalid` for a blank title.
    pub fn add_item(&self, title: String) -> Result<SpikeItem, FfiError> {
        if title.trim().is_empty() {
            return Err(CoreError::Invalid("title must not be empty".into()).into());
        }
        let item = new_item(&title);
        self.spike.items.lock().unwrap_or_else(|p| p.into_inner()).push(item.clone());
        self.events.emit(CoreEvent::LibraryChanged);
        Ok(item)
    }

    /// One row by id. Throws `NotFound`.
    pub fn get_item(&self, id: String) -> Result<SpikeItem, FfiError> {
        let items = self.spike.items.lock().unwrap_or_else(|p| p.into_inner());
        items
            .iter()
            .find(|i| i.id == id)
            .cloned()
            .ok_or_else(|| CoreError::NotFound(format!("item {id}")).into())
    }

    /// Returns `text` after `delay_ms` (runs on the core runtime). Throws `Invalid` for delays
    /// over 60 s.
    pub async fn echo_after(&self, text: String, delay_ms: u64) -> Result<String, FfiError> {
        if delay_ms > 60_000 {
            return Err(FfiError::Invalid { detail: "delay too long".into() });
        }
        self.rt
            .run(async move {
                tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                Ok(text)
            })
            .await
    }

    /// Binds an lp-net listener on loopback, dials it, sends a frame of `frame_bytes` and reads
    /// the echo back. Returns the round-trip time in microseconds.
    pub async fn net_loopback_check(&self, frame_bytes: u32) -> Result<u64, FfiError> {
        let len = frame_bytes as usize;
        if len > lp_model::MAX_FRAME_BYTES {
            return Err(FfiError::Invalid { detail: "frame too large".into() });
        }
        self.rt
            .run(async move {
                let addr = "127.0.0.1:0".parse().map_err(|_| FfiError::Internal { detail: "addr".into() })?;
                let listener = lp_net::Listener::bind(addr).await?;
                let target = listener.local_addr();
                let echo = tokio::spawn(async move {
                    let mut conn = listener.accept().await?;
                    while let Some(f) = conn.receiver.recv().await? {
                        conn.sender.send(f).await?;
                    }
                    Ok::<_, CoreError>(())
                });
                let mut conn = lp_net::dial(target, Duration::from_secs(5)).await?;
                let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
                let t0 = std::time::Instant::now();
                conn.sender.send(payload.clone()).await?;
                let back = conn.receiver.recv().await?.ok_or(CoreError::Closed)?;
                let rtt = t0.elapsed().as_micros() as u64;
                if back != payload {
                    return Err(CoreError::Corrupt("echo mismatch".into()).into());
                }
                conn.sender.close().await?;
                echo.await.map_err(|_| FfiError::Internal { detail: "echo task failed".into() })??;
                Ok(rtt)
            })
            .await
    }

    /// Emits `count` `TransferProgress` events then one `TransferFinished`, one every
    /// `interval_ms`, from a plain background thread (not a runtime thread).
    pub fn start_ticker(&self, count: u32, interval_ms: u64) {
        let sink = self.events.clone();
        let interval = Duration::from_millis(interval_ms.min(10_000));
        let hash = AssetHash([0x5a; 32]);
        std::thread::Builder::new()
            .name("lp-spike-ticker".into())
            .spawn(move || {
                for i in 1..=count {
                    std::thread::sleep(interval);
                    sink.emit(CoreEvent::TransferProgress {
                        hash,
                        done: i as u64,
                        total: count as u64,
                        incoming: true,
                    });
                }
                sink.emit(CoreEvent::TransferFinished { hash, ok: true, incoming: true });
            })
            .ok();
    }

    /// Reads the device key from the `SecretStore`, creating and storing a random 32-byte key
    /// on first use.
    pub fn device_key(&self) -> Result<Vec<u8>, FfiError> {
        if let Some(k) = self.secrets.get(DEVICE_KEY.into())? {
            if k.len() == 32 {
                return Ok(k);
            }
            return Err(CoreError::Corrupt("stored device key has the wrong length".into()).into());
        }
        let mut key = vec![0u8; 32];
        rand::thread_rng().fill_bytes(&mut key);
        self.secrets.set(DEVICE_KEY.into(), key.clone())?;
        Ok(key)
    }

    /// Deletes the device key from the `SecretStore`.
    pub fn forget_device_key(&self) -> Result<(), FfiError> {
        self.secrets.delete(DEVICE_KEY.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::{EventListener, FfiEvent};
    use crate::platform::SecretStore;
    use std::collections::HashMap;
    use std::sync::{mpsc, Arc};

    #[derive(Default)]
    struct MemSecrets(Mutex<HashMap<String, Vec<u8>>>);
    impl SecretStore for MemSecrets {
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

    struct Chan(Mutex<mpsc::Sender<(FfiEvent, String)>>);
    impl EventListener for Chan {
        fn on_event(&self, event: FfiEvent) {
            let thread = std::thread::current().name().unwrap_or("").to_string();
            let _ = self.0.lock().unwrap().send((event, thread));
        }
    }

    fn core() -> (Arc<CoreHandle>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("lp-ffi-test-{}", RecordId::new().to_hex()));
        let c = CoreHandle::new(dir.to_string_lossy().into(), Arc::new(MemSecrets::default())).unwrap();
        (c, dir)
    }

    #[test]
    fn items_and_errors() {
        let (c, dir) = core();
        assert_eq!(c.list_items().len(), 3);
        let it = c.add_item("hello".into()).unwrap();
        assert_eq!(c.get_item(it.id.clone()).unwrap(), it);
        assert!(matches!(c.get_item("nope".into()), Err(FfiError::NotFound { .. })));
        assert!(matches!(c.add_item("  ".into()), Err(FfiError::Invalid { .. })));
        assert!(matches!(CoreHandle::new(" ".into(), Arc::new(MemSecrets::default())), Err(FfiError::Invalid { .. })));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn secrets_round_trip() {
        let (c, dir) = core();
        let k1 = c.device_key().unwrap();
        assert_eq!(k1.len(), 32);
        assert_eq!(c.device_key().unwrap(), k1);
        c.forget_device_key().unwrap();
        assert_ne!(c.device_key().unwrap(), k1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ticker_calls_listener_from_background_thread() {
        let (c, dir) = core();
        let (tx, rx) = mpsc::channel();
        c.set_event_listener(Some(Arc::new(Chan(Mutex::new(tx)))));
        c.start_ticker(3, 1);
        let got: Vec<_> = (0..4).map(|_| rx.recv_timeout(Duration::from_secs(2)).unwrap()).collect();
        assert!(got.iter().all(|(_, t)| t == "lp-spike-ticker"));
        assert!(matches!(got[2].0, FfiEvent::TransferProgress { done: 3, total: 3, .. }));
        assert!(matches!(got[3].0, FfiEvent::TransferFinished { ok: true, .. }));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn async_methods_work_from_a_foreign_executor() {
        // Poll from a separate runtime, like Swift's executor would (not the core's runtime).
        let (c, dir) = core();
        let outer = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        outer.block_on(async {
            assert_eq!(c.echo_after("hi".into(), 5).await.unwrap(), "hi");
            assert!(matches!(c.echo_after("x".into(), 70_000).await, Err(FfiError::Invalid { .. })));
            c.net_loopback_check(0).await.unwrap();
            c.net_loopback_check(1 << 20).await.unwrap();
        });
        let _ = std::fs::remove_dir_all(dir);
    }
}
