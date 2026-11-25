//! The object the app creates: owns the runtime, the event sink and the platform adapters.

use crate::error::FfiError;
use crate::events::{EventListener, ListenerSink};
use crate::platform::SecretStore;
use crate::runtime::CoreRuntime;
use crate::spike::SpikeState;
use std::path::PathBuf;
use std::sync::Arc;

/// Handle to the LocalPocket core. Create one per process (per app group container) and keep
/// it for the app's lifetime. All methods are safe to call from any thread.
#[derive(uniffi::Object)]
pub struct CoreHandle {
    pub(crate) data_dir: PathBuf,
    pub(crate) rt: CoreRuntime,
    pub(crate) events: ListenerSink,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) spike: SpikeState,
}

#[uniffi::export]
impl CoreHandle {
    /// Opens (creating if needed) the core's data directory, e.g. the App Group container's
    /// `LocalPocket/` folder. `secrets` is the Keychain adapter.
    #[uniffi::constructor]
    pub fn new(data_dir: String, secrets: Arc<dyn SecretStore>) -> Result<Arc<Self>, FfiError> {
        if data_dir.trim().is_empty() {
            return Err(FfiError::Invalid { detail: "empty data directory".into() });
        }
        let data_dir = PathBuf::from(data_dir);
        std::fs::create_dir_all(&data_dir)?;
        let rt = CoreRuntime::new()?;
        Ok(Arc::new(Self {
            spike: SpikeState::open(&data_dir)?,
            data_dir,
            rt,
            events: ListenerSink::default(),
            secrets,
        }))
    }

    /// Registers the app's event listener (replacing any previous one); `None` removes it.
    pub fn set_event_listener(&self, listener: Option<Arc<dyn EventListener>>) {
        self.events.set(listener);
    }

    /// The data directory this core was opened with.
    pub fn data_dir(&self) -> String {
        self.data_dir.to_string_lossy().into_owned()
    }
}
