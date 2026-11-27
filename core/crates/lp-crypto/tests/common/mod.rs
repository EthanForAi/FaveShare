//! Helpers shared by the lp-crypto integration tests.
#![allow(dead_code)]

use lp_crypto::membership::sign_entry;
use lp_crypto::DeviceIdentity;
use lp_model::{
    CoreError, DeviceId, DeviceKind, FrameReceiver, FrameSender, Hlc, MemberEntry, MemberOp,
    RecordId, Result,
};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

/// A unique temporary directory that is removed when dropped (also when the test panics).
pub struct TempDir(PathBuf);

impl TempDir {
    /// The directory path is reserved but not created.
    pub fn new(label: &str) -> Self {
        TempDir(std::env::temp_dir().join(format!("lp-crypto-it-{label}-{}", RecordId::new())))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            // Restore permissions a test may have taken away, so removal works.
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
            if let Ok(rd) = std::fs::read_dir(&self.0) {
                for e in rd.flatten() {
                    let _ =
                        std::fs::set_permissions(e.path(), std::fs::Permissions::from_mode(0o700));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn dev_id(n: u8) -> DeviceId {
    DeviceId([n; 16])
}

/// Fresh random keys for device `n`.
pub fn dev(n: u8) -> DeviceIdentity {
    DeviceIdentity::generate(dev_id(n))
}

pub fn h(ms: u64) -> Hlc {
    Hlc::new(ms, 0)
}

/// `Add` of `id`'s device with its keys; `person` as given.
pub fn add_op(id: &DeviceIdentity, name: &str, person: Option<DeviceId>) -> MemberOp {
    MemberOp::Add {
        device: id.device(),
        name: name.into(),
        kind: DeviceKind::Mac,
        sign_pub: id.sign_pub(),
        dh_pub: id.dh_pub(),
        person,
    }
}

/// The founder's self-signed entry.
pub fn genesis(founder: &DeviceIdentity, ms: u64) -> MemberEntry {
    sign_entry(founder, add_op(founder, "Founder", None), h(ms))
}

pub fn remove_op(id: &DeviceIdentity) -> MemberOp {
    MemberOp::Remove {
        device: id.device(),
    }
}

pub fn rename_op(id: &DeviceIdentity, name: &str) -> MemberOp {
    MemberOp::Rename {
        device: id.device(),
        name: name.into(),
    }
}

// ------------------------------------------------------------------ frame channels

/// Sending half of an in-memory frame channel. Every frame is also copied to `tap`.
pub struct TSender {
    pub tx: mpsc::UnboundedSender<Vec<u8>>,
    pub tap: Option<Arc<Mutex<Vec<Vec<u8>>>>>,
}

/// Receiving half of an in-memory frame channel.
pub struct TReceiver(pub mpsc::UnboundedReceiver<Vec<u8>>);

impl FrameSender for TSender {
    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        if let Some(tap) = &self.tap {
            tap.lock().unwrap().push(frame.clone());
        }
        self.tx.send(frame).map_err(|_| CoreError::Closed)
    }
}

impl FrameReceiver for TReceiver {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.recv().await)
    }
}

/// One direction: a sender and the receiver it feeds.
pub fn link() -> (TSender, TReceiver) {
    let (tx, rx) = mpsc::unbounded_channel();
    (TSender { tx, tap: None }, TReceiver(rx))
}

/// Two connected endpoints: `(a_tx, a_rx)` talks to `(b_tx, b_rx)`.
pub fn pair() -> ((TSender, TReceiver), (TSender, TReceiver)) {
    let (atx, brx) = link();
    let (btx, arx) = link();
    ((atx, arx), (btx, brx))
}
