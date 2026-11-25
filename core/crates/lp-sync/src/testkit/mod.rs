//! In-memory implementations of the `lp-model` traits for tests (feature `testkit`).
//!
//! * [`MemStore`]: a [`lp_model::SyncStore`] with a change log, cursors, a membership log,
//!   a manual clock (for clock skew and "90 days later") and local-edit helpers.
//! * [`MemAssets`]: an [`lp_model::AssetStore`] with SHA-256 verification, configurable free
//!   space and fault injection (corrupt or failing chunk writes).
//! * [`TestAuthority`]: a permissive [`lp_model::GroupAuthority`].
//! * [`link`]: tokio-based frame channels with optional latency, bandwidth and a frame budget
//!   after which the link is cut.
//! * [`RecordingSink`]: an event sink that keeps every event.

mod assets;
mod authority;
mod link;
mod store;

pub use assets::{hash_bytes, MemAssets};
pub use authority::TestAuthority;
pub use link::{link, link_with, LinkCut, LinkOptions, LinkRx, LinkTx};
pub use store::MemStore;

use lp_model::{CoreEvent, EventSink};
use std::sync::Mutex;

/// Keeps every emitted event, in order.
#[derive(Default)]
pub struct RecordingSink {
    events: Mutex<Vec<CoreEvent>>,
}

impl RecordingSink {
    pub fn new() -> Self {
        Self::default()
    }
    /// A copy of all events so far.
    pub fn events(&self) -> Vec<CoreEvent> {
        self.events.lock().map(|e| e.clone()).unwrap_or_default()
    }
    pub fn clear(&self) {
        if let Ok(mut e) = self.events.lock() {
            e.clear();
        }
    }
}

impl EventSink for RecordingSink {
    fn emit(&self, event: CoreEvent) {
        if let Ok(mut e) = self.events.lock() {
            e.push(event);
        }
    }
}
