//! The Tokio runtime owned by the core object (architecture §11.1).
//!
//! Async FFI methods are polled by the foreign side's executor (Swift concurrency), which is not
//! a Tokio thread. So every async method spawns its work onto this runtime with [`CoreRuntime::run`]
//! and awaits the `JoinHandle`, which can be polled from any executor.

use crate::error::FfiError;
use std::future::Future;
use tokio::runtime::{Builder, Handle, Runtime};

pub struct CoreRuntime {
    rt: Option<Runtime>,
}

impl CoreRuntime {
    /// A small multi-thread runtime (2 workers) with I/O and timers.
    pub fn new() -> Result<Self, FfiError> {
        let rt = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("lp-core")
            .enable_all()
            .build()
            .map_err(|e| FfiError::Internal {
                detail: format!("cannot start runtime: {e}"),
            })?;
        Ok(Self { rt: Some(rt) })
    }

    /// Handle for spawning background tasks.
    pub fn handle(&self) -> &Handle {
        // `rt` is only taken in `drop`.
        self.rt
            .as_ref()
            .map(Runtime::handle)
            .expect("runtime is alive until drop")
    }

    /// Runs `fut` on the runtime and waits for its result from any executor.
    pub async fn run<T, F>(&self, fut: F) -> Result<T, FfiError>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, FfiError>> + Send + 'static,
    {
        match self.handle().spawn(fut).await {
            Ok(r) => r,
            Err(e) if e.is_cancelled() => Err(FfiError::Closed),
            Err(_) => Err(FfiError::Internal {
                detail: "core task panicked".into(),
            }),
        }
    }
}

impl Drop for CoreRuntime {
    fn drop(&mut self) {
        // The last reference may be released on a runtime thread or inside an async context,
        // where a blocking shutdown would panic.
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}
