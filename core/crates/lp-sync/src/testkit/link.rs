//! In-memory frame channels built on tokio, so they work with paused time.

use lp_model::{CoreError, FrameReceiver, FrameSender, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, Notify};

/// Link behaviour.
#[derive(Clone, Debug, Default)]
pub struct LinkOptions {
    /// Cut the link after this many frames (both directions together).
    pub frame_budget: Option<u64>,
    /// Delay added before each frame is delivered (blocks the sender, like a slow socket).
    pub latency: Duration,
    /// Simulated bandwidth in bytes per millisecond (`None` = unlimited).
    pub bytes_per_ms: Option<u64>,
}

struct Shared {
    closed: AtomicBool,
    sent: AtomicU64,
    budget: Option<u64>,
    notify: Notify,
}

impl Shared {
    fn cut(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.notify.notify_waiters();
    }
}

/// Handle to cut a link from the outside.
#[derive(Clone)]
pub struct LinkCut(Arc<Shared>);

impl LinkCut {
    /// Close the link in both directions now.
    pub fn cut(&self) {
        self.0.cut();
    }
    /// Frames delivered so far.
    pub fn frames(&self) -> u64 {
        self.0.sent.load(Ordering::SeqCst)
    }
    pub fn is_cut(&self) -> bool {
        self.0.closed.load(Ordering::SeqCst)
    }
}

pub struct LinkTx {
    tx: mpsc::UnboundedSender<Vec<u8>>,
    shared: Arc<Shared>,
    opts: LinkOptions,
}

pub struct LinkRx {
    rx: mpsc::UnboundedReceiver<Vec<u8>>,
    shared: Arc<Shared>,
}

impl FrameSender for LinkTx {
    async fn send(&mut self, frame: Vec<u8>) -> Result<()> {
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(CoreError::Closed);
        }
        let mut delay = self.opts.latency;
        if let Some(bpm) = self.opts.bytes_per_ms {
            delay += Duration::from_micros(frame.len() as u64 * 1000 / bpm.max(1));
        }
        if !delay.is_zero() {
            tokio::time::sleep(delay).await;
        }
        if self.shared.closed.load(Ordering::SeqCst) {
            return Err(CoreError::Closed);
        }
        let n = self.shared.sent.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(b) = self.shared.budget {
            if n > b {
                self.shared.cut();
                return Err(CoreError::Closed);
            }
        }
        self.tx.send(frame).map_err(|_| CoreError::Closed)
    }
}

impl FrameReceiver for LinkRx {
    async fn recv(&mut self) -> Result<Option<Vec<u8>>> {
        loop {
            let notified = self.shared.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.shared.closed.load(Ordering::SeqCst) {
                return Ok(None);
            }
            tokio::select! {
                biased;
                f = self.rx.recv() => return Ok(f),
                _ = &mut notified => continue,
            }
        }
    }
}

/// A connected pair: `(a_tx, a_rx)` talks to `(b_tx, b_rx)`.
pub fn link() -> ((LinkTx, LinkRx), (LinkTx, LinkRx)) {
    let (a, b, _) = link_with(LinkOptions::default());
    (a, b)
}

/// A connected pair with options, plus a handle to cut it.
pub fn link_with(opts: LinkOptions) -> ((LinkTx, LinkRx), (LinkTx, LinkRx), LinkCut) {
    let shared = Arc::new(Shared {
        closed: AtomicBool::new(false),
        sent: AtomicU64::new(0),
        budget: opts.frame_budget,
        notify: Notify::new(),
    });
    let (atx, brx) = mpsc::unbounded_channel();
    let (btx, arx) = mpsc::unbounded_channel();
    (
        (
            LinkTx {
                tx: atx,
                shared: shared.clone(),
                opts: opts.clone(),
            },
            LinkRx {
                rx: arx,
                shared: shared.clone(),
            },
        ),
        (
            LinkTx {
                tx: btx,
                shared: shared.clone(),
                opts,
            },
            LinkRx {
                rx: brx,
                shared: shared.clone(),
            },
        ),
        LinkCut(shared),
    )
}
