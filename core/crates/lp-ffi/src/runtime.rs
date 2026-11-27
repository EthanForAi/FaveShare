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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// Drives a future on a plain thread without any Tokio context, as Swift's executor does.
    fn foreign_block_on<F: Future>(f: F) -> F::Output {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(f)
    }

    // Case: `run` with a future that returns a value, and one that returns an error.
    // Expected: the value and the error come back unchanged.
    #[test]
    fn run_returns_the_futures_result() {
        let rt = CoreRuntime::new().unwrap();
        assert_eq!(foreign_block_on(rt.run(async { Ok(41 + 1) })), Ok(42));
        assert_eq!(
            foreign_block_on(rt.run(async { Err::<(), _>(FfiError::NoGroup) })),
            Err(FfiError::NoGroup)
        );
    }

    // Case: the work runs on the core's runtime, not on the caller's thread.
    // Expected: the thread it runs on is named "lp-core", and Tokio timers work there even
    // though the calling executor has none.
    #[test]
    fn run_executes_on_an_lp_core_thread_with_timers() {
        let rt = CoreRuntime::new().unwrap();
        let name = foreign_block_on(rt.run(async {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            Ok(std::thread::current().name().map(str::to_string))
        }));
        assert_eq!(name, Ok(Some("lp-core".to_string())));
    }

    // Case: the future panics.
    // Expected: `Internal { detail: "core task panicked" }`, and the runtime keeps working
    // for the next call.
    #[test]
    fn a_panicking_task_becomes_internal_and_the_runtime_survives() {
        let rt = CoreRuntime::new().unwrap();
        let r: Result<(), FfiError> = foreign_block_on(rt.run(async { panic!("boom") }));
        assert_eq!(
            r,
            Err(FfiError::Internal {
                detail: "core task panicked".into()
            })
        );
        assert_eq!(foreign_block_on(rt.run(async { Ok(7) })), Ok(7));
    }

    // Case: sixteen threads call `run` at the same time, 50 times each.
    // Expected: all 800 calls return their own value.
    #[test]
    fn run_from_many_threads() {
        let rt = Arc::new(CoreRuntime::new().unwrap());
        let threads: Vec<_> = (0..16u64)
            .map(|t| {
                let rt = rt.clone();
                std::thread::spawn(move || {
                    for i in 0..50u64 {
                        let v = t * 1000 + i;
                        assert_eq!(foreign_block_on(rt.run(async move { Ok(v) })), Ok(v));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
    }

    // Case: the runtime is dropped from inside an async context (the last reference to the
    // node released on an executor thread).
    // Expected: no panic (a blocking shutdown there would panic).
    #[test]
    fn dropping_inside_an_async_context_does_not_panic() {
        let rt = CoreRuntime::new().unwrap();
        foreign_block_on(async move {
            drop(rt);
        });
    }
}
