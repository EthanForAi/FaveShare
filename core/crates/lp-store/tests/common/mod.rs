#![allow(dead_code)]

use lp_model::{CoreEvent, DeviceKind, EventSink};
use lp_store::{Profile, Store, StoreOptions};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Records every event for assertions.
#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<CoreEvent>>);

impl EventSink for Recorder {
    fn emit(&self, event: CoreEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Recorder {
    pub fn take(&self) -> Vec<CoreEvent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

pub fn open_with(dir: &Path, name: &str, profile: Profile) -> (Store, Arc<Recorder>) {
    let rec = Arc::new(Recorder::default());
    let store = Store::open(
        dir,
        StoreOptions {
            device_name: name.to_string(),
            device_kind: if profile == Profile::Phone {
                DeviceKind::Iphone
            } else {
                DeviceKind::Mac
            },
            profile,
            events: rec.clone(),
        },
    )
    .unwrap();
    (store, rec)
}

pub fn open(dir: &Path) -> Store {
    open_with(dir, "MacBook", Profile::Desktop).0
}

pub fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// Count regular files below a directory.
pub fn count_files(dir: &Path) -> usize {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                n += count_files(&p);
            } else {
                n += 1;
            }
        }
    }
    n
}
