//! Keeps dialing one peer until connected, with back-off, while the network gate is open.

use crate::backoff::Backoff;
use crate::endpoint::Endpoint;
use crate::gate::NetworkGate;
use crate::listener::{dial_endpoint, Connection};
use crate::socket::SocketOptions;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch, Notify};
use tokio::task::JoinHandle;

/// Settings for a [`PeerDialer`].
#[derive(Clone, Debug)]
pub struct DialerConfig {
    /// Time limit for one endpoint (resolution + TCP handshake).
    pub connect_timeout: Duration,
    /// Delay policy between rounds over all endpoints.
    pub backoff: Backoff,
    /// Options applied to the connection.
    pub socket: SocketOptions,
}

impl Default for DialerConfig {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(5),
            backoff: Backoff::default(),
            socket: SocketOptions::default(),
        }
    }
}

/// What a [`PeerDialer`] is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DialerStatus {
    /// The network gate is closed ("Waiting for Wi-Fi") or there are no endpoints.
    Idle,
    /// Trying endpoints; `attempt` rounds failed since the last success.
    Dialing { attempt: u32 },
    /// Waiting before the next round.
    BackingOff { attempt: u32, delay: Duration },
    /// A connection was handed out; waiting for [`PeerDialer::connection_lost`].
    Connected,
}

/// Dials a peer's endpoints in order, round after round with back-off, until one connects.
/// The connection is sent on the channel from [`PeerDialer::spawn`]; the dialer then waits until
/// the owner reports [`connection_lost`](PeerDialer::connection_lost) and starts again.
///
/// While the [`NetworkGate`] is closed it does not dial (TC40). Dropping the dialer stops it.
pub struct PeerDialer {
    endpoints: watch::Sender<Vec<Endpoint>>,
    lost: Arc<Notify>,
    status: watch::Receiver<DialerStatus>,
    task: JoinHandle<()>,
}

impl PeerDialer {
    /// Starts dialing `endpoints` (may be empty; see [`set_endpoints`](Self::set_endpoints)).
    pub fn spawn(
        endpoints: Vec<Endpoint>,
        gate: NetworkGate,
        cfg: DialerConfig,
    ) -> (Self, mpsc::Receiver<Connection>) {
        let (ep_tx, ep_rx) = watch::channel(endpoints);
        let (status_tx, status_rx) = watch::channel(DialerStatus::Idle);
        let (conn_tx, conn_rx) = mpsc::channel(1);
        let lost = Arc::new(Notify::new());
        let task = tokio::spawn(run_dialer(
            ep_rx,
            gate,
            cfg,
            lost.clone(),
            status_tx,
            conn_tx,
        ));
        (
            Self {
                endpoints: ep_tx,
                lost,
                status: status_rx,
                task,
            },
            conn_rx,
        )
    }

    /// Replaces the endpoints (e.g. new Bonjour results). Resets the back-off.
    pub fn set_endpoints(&self, endpoints: Vec<Endpoint>) {
        self.endpoints.send_replace(endpoints);
    }

    /// Tells the dialer the connection it handed out has ended; it starts dialing again.
    pub fn connection_lost(&self) {
        self.lost.notify_one();
    }

    /// Current status.
    pub fn status(&self) -> DialerStatus {
        self.status.borrow().clone()
    }

    /// Watch the status (for "Waiting for Wi-Fi" / "Connecting" UI).
    pub fn status_watch(&self) -> watch::Receiver<DialerStatus> {
        self.status.clone()
    }

    /// Stops dialing.
    pub async fn shutdown(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for PeerDialer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run_dialer(
    mut ep_rx: watch::Receiver<Vec<Endpoint>>,
    gate: NetworkGate,
    cfg: DialerConfig,
    lost: Arc<Notify>,
    status: watch::Sender<DialerStatus>,
    conn_tx: mpsc::Sender<Connection>,
) {
    let mut gate_rx = gate.subscribe();
    let mut backoff = cfg.backoff.clone();
    loop {
        // Wait until dialing makes sense.
        let endpoints = loop {
            let allowed = *gate_rx.borrow_and_update();
            let eps = ep_rx.borrow_and_update().clone();
            if allowed && !eps.is_empty() {
                break eps;
            }
            status.send_replace(DialerStatus::Idle);
            tokio::select! {
                r = gate_rx.changed() => if r.is_err() { return },
                // New endpoints reset the back-off in every state, also while idle.
                r = ep_rx.changed() => { if r.is_err() { return; } backoff.reset(); }
                _ = conn_tx.closed() => return,
            }
        };

        status.send_replace(DialerStatus::Dialing {
            attempt: backoff.attempt(),
        });
        let mut connected = None;
        let mut interrupted = false;
        for ep in &endpoints {
            tokio::select! {
                res = dial_endpoint(ep, cfg.connect_timeout, &cfg.socket) => {
                    if let Ok(c) = res { connected = Some(c); break; }
                }
                r = gate_rx.changed() => { if r.is_err() { return; } interrupted = true; break; }
                r = ep_rx.changed() => { if r.is_err() { return; } backoff.reset(); interrupted = true; break; }
                _ = conn_tx.closed() => return,
            }
        }

        if let Some(conn) = connected {
            backoff.reset();
            status.send_replace(DialerStatus::Connected);
            if conn_tx.send(conn).await.is_err() {
                return;
            }
            tokio::select! {
                _ = lost.notified() => {}
                _ = conn_tx.closed() => return,
            }
            continue;
        }
        if interrupted {
            continue;
        }

        let attempt = backoff.attempt();
        let delay = backoff.next_delay();
        status.send_replace(DialerStatus::BackingOff {
            attempt: attempt + 1,
            delay,
        });
        tokio::select! {
            _ = tokio::time::sleep(delay) => {}
            r = gate_rx.changed() => if r.is_err() { return },
            r = ep_rx.changed() => { if r.is_err() { return; } backoff.reset(); }
            _ = conn_tx.closed() => return,
        }
    }
}
