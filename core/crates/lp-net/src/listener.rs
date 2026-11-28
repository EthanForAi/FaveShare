//! TCP listener, dialer and the gate-aware listener service.

use crate::endpoint::Endpoint;
use crate::framing::{map_io, tcp_halves, TcpFrameReceiver, TcpFrameSender};
use crate::gate::NetworkGate;
use crate::socket::SocketOptions;
use futures_core::Stream;
use lp_model::{CoreError, Result};
use socket2::{Domain, Protocol, Socket, Type};
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

/// An established TCP connection split into independently usable frame halves.
pub struct Connection {
    pub sender: TcpFrameSender,
    pub receiver: TcpFrameReceiver,
    pub peer_addr: SocketAddr,
    pub local_addr: SocketAddr,
}

impl Connection {
    /// Applies `opts` to a connected stream and splits it.
    pub fn from_stream(stream: TcpStream, opts: &SocketOptions) -> Result<Self> {
        opts.apply(&stream).map_err(map_io)?;
        let peer_addr = stream.peer_addr().map_err(map_io)?;
        let local_addr = stream.local_addr().map_err(map_io)?;
        let (r, w) = stream.into_split();
        let (mut sender, mut receiver) = tcp_halves(r, w);
        sender.set_write_timeout(opts.write_timeout);
        receiver.set_idle_timeout(opts.read_idle_timeout);
        Ok(Self {
            sender,
            receiver,
            peer_addr,
            local_addr,
        })
    }

    /// `(sender, receiver, peer_addr)`.
    pub fn into_parts(self) -> (TcpFrameSender, TcpFrameReceiver, SocketAddr) {
        (self.sender, self.receiver, self.peer_addr)
    }
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("peer_addr", &self.peer_addr)
            .field("local_addr", &self.local_addr)
            .finish()
    }
}

/// A bound TCP listener. Also a `Stream` of accepted connections.
pub struct Listener {
    inner: TcpListener,
    local_addr: SocketAddr,
    opts: SocketOptions,
}

impl Listener {
    /// Binds with default socket options. Port 0 lets the OS choose; see [`Listener::port`].
    /// Binding `[::]` accepts both IPv6 and IPv4 connections.
    pub async fn bind(addr: SocketAddr) -> Result<Self> {
        Self::bind_with(addr, SocketOptions::default()).await
    }

    /// Binds with the given options applied to accepted connections.
    pub async fn bind_with(addr: SocketAddr, opts: SocketOptions) -> Result<Self> {
        let sock = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))
            .map_err(map_io)?;
        // Lets the port be bound again while old connections linger in TIME_WAIT. Not on
        // Windows: there SO_REUSEADDR lets a socket bind a port that another socket is listening
        // on, and a rebind is not blocked by TIME_WAIT connections without it (the same choice
        // as Rust's std and tokio).
        #[cfg(not(windows))]
        sock.set_reuse_address(true).map_err(map_io)?;
        if addr.is_ipv6() {
            sock.set_only_v6(false).map_err(map_io)?;
        }
        sock.set_nonblocking(true).map_err(map_io)?;
        sock.bind(&addr.into()).map_err(map_io)?;
        sock.listen(128).map_err(map_io)?;
        let inner = TcpListener::from_std(sock.into()).map_err(map_io)?;
        let local_addr = inner.local_addr().map_err(map_io)?;
        Ok(Self {
            inner,
            local_addr,
            opts,
        })
    }

    /// The bound address (with the OS-chosen port if 0 was requested).
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// The bound port (what to advertise over Bonjour).
    pub fn port(&self) -> u16 {
        self.local_addr.port()
    }

    /// Waits for the next connection.
    pub async fn accept(&self) -> Result<Connection> {
        let (stream, _) = self.inner.accept().await.map_err(map_io)?;
        Connection::from_stream(stream, &self.opts)
    }
}

impl Stream for Listener {
    type Item = Result<Connection>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        match this.inner.poll_accept(cx) {
            Poll::Ready(Ok((stream, _))) => {
                Poll::Ready(Some(Connection::from_stream(stream, &this.opts)))
            }
            Poll::Ready(Err(e)) => Poll::Ready(Some(Err(map_io(e)))),
            Poll::Pending => Poll::Pending,
        }
    }
}

/// Connects to `addr` within `timeout` (default socket options).
pub async fn dial(addr: SocketAddr, timeout: Duration) -> Result<Connection> {
    dial_with(addr, timeout, &SocketOptions::default()).await
}

/// Connects to `addr` within `timeout`.
pub async fn dial_with(
    addr: SocketAddr,
    timeout: Duration,
    opts: &SocketOptions,
) -> Result<Connection> {
    let stream = with_timeout(timeout, connect(addr)).await?;
    Connection::from_stream(stream, opts)
}

#[cfg(not(windows))]
async fn connect(addr: SocketAddr) -> std::io::Result<TcpStream> {
    TcpStream::connect(addr).await
}

/// Windows answers a refused connect (RST) by sending the SYN again after the retransmission
/// timeout, twice, with an initial timeout of 1 s on Wi-Fi: a device that is not listening takes
/// seconds to fail instead of failing at once as on macOS, iOS and Android. Devices on the same
/// network answer within milliseconds, so start retransmitting after 250 ms (2 retries): a
/// refused connect fails after about 0.75 s, and a lost SYN is sent again sooner.
#[cfg(windows)]
async fn connect(addr: SocketAddr) -> std::io::Result<TcpStream> {
    use std::os::windows::io::AsRawSocket;
    use windows_sys::Win32::Networking::WinSock::{
        WSAIoctl, SIO_TCP_INITIAL_RTO, TCP_INITIAL_RTO_PARAMETERS,
    };
    let sock = if addr.is_ipv4() {
        tokio::net::TcpSocket::new_v4()?
    } else {
        tokio::net::TcpSocket::new_v6()?
    };
    let params = TCP_INITIAL_RTO_PARAMETERS {
        Rtt: 250,
        MaxSynRetransmissions: 2,
    };
    let mut returned = 0u32;
    // SAFETY: a valid socket handle owned by `sock`, an input buffer of the documented type and
    // size, no output buffer and no overlapped I/O. Best effort: on failure the OS defaults stay.
    unsafe {
        WSAIoctl(
            sock.as_raw_socket() as usize,
            SIO_TCP_INITIAL_RTO,
            &params as *const TCP_INITIAL_RTO_PARAMETERS as *const core::ffi::c_void,
            std::mem::size_of::<TCP_INITIAL_RTO_PARAMETERS>() as u32,
            std::ptr::null_mut(),
            0,
            &mut returned,
            std::ptr::null_mut(),
            None,
        );
    }
    sock.connect(addr).await
}

/// How long one address may keep connecting before the next one is tried alongside it
/// (Happy Eyeballs, RFC 8305 §5).
const NEXT_ADDRESS_DELAY: Duration = Duration::from_millis(250);

/// Resolves `ep` and connects to one of its addresses; the whole attempt is bounded by `timeout`.
///
/// Addresses are tried in the resolver's order, but an address that has not answered within
/// 250 ms does not hold up the next one: both keep trying and the first connection wins (the
/// others are dropped). A name like "localhost" resolves to ::1 and 127.0.0.1 while a listener
/// is often on only one of them, and an address that never answers (another network's IPv6
/// address, a host that dropped off) must not use up the whole timeout.
pub async fn dial_endpoint(
    ep: &Endpoint,
    timeout: Duration,
    opts: &SocketOptions,
) -> Result<Connection> {
    use tokio::time::{sleep_until, Instant};
    let deadline = Instant::now() + timeout;
    let addrs = tokio::time::timeout_at(deadline, ep.resolve())
        .await
        .map_err(|_| CoreError::Timeout)??;
    let mut waiting = addrs.into_iter();
    let mut running = tokio::task::JoinSet::new();
    let mut last = CoreError::Io("no address".into());
    let mut next_at = Instant::now();
    loop {
        if Instant::now() >= deadline {
            return Err(CoreError::Timeout);
        }
        let more = waiting.len() > 0;
        if more && (running.is_empty() || Instant::now() >= next_at) {
            let addr = waiting.next().expect("more addresses");
            let left = deadline.saturating_duration_since(Instant::now());
            let opts = opts.clone();
            running.spawn(async move { dial_with(addr, left, &opts).await });
            next_at = Instant::now() + NEXT_ADDRESS_DELAY;
            continue;
        }
        if running.is_empty() {
            return Err(last);
        }
        tokio::select! {
            Some(res) = running.join_next() => match res {
                Ok(Ok(conn)) => return Ok(conn),
                Ok(Err(e)) => {
                    last = e;
                    // A failed address hands over to the next one at once.
                    next_at = Instant::now();
                }
                Err(e) => last = CoreError::Io(format!("connect task failed: {e}")),
            },
            _ = sleep_until(if more { next_at.min(deadline) } else { deadline }) => {}
        }
    }
}

async fn with_timeout<T>(
    timeout: Duration,
    fut: impl Future<Output = std::io::Result<T>>,
) -> Result<T> {
    match tokio::time::timeout(timeout, fut).await {
        Ok(r) => r.map_err(map_io),
        Err(_) => Err(CoreError::Timeout),
    }
}

/// A listener that follows the [`NetworkGate`]: it is bound while the gate is open and closed
/// (socket released, nothing accepted) while it is shut. Accepted connections arrive on the
/// channel returned by [`ListenerService::spawn`]. After a re-open it tries to bind the same port
/// again so the advertised address stays stable. Dropping the service stops it.
pub struct ListenerService {
    port: watch::Receiver<Option<u16>>,
    task: JoinHandle<()>,
}

impl ListenerService {
    /// Starts the service. `addr` is the initial bind address (port 0 = OS-chosen).
    pub fn spawn(
        addr: SocketAddr,
        opts: SocketOptions,
        gate: NetworkGate,
    ) -> (Self, mpsc::Receiver<Connection>) {
        let (port_tx, port_rx) = watch::channel(None);
        let (conn_tx, conn_rx) = mpsc::channel(16);
        let task = tokio::spawn(run_listener(addr, opts, gate, port_tx, conn_tx));
        (
            Self {
                port: port_rx,
                task,
            },
            conn_rx,
        )
    }

    /// The port currently bound, or `None` while closed.
    pub fn port(&self) -> Option<u16> {
        *self.port.borrow()
    }

    /// Watch the bound port (to re-advertise over Bonjour when it changes).
    pub fn port_watch(&self) -> watch::Receiver<Option<u16>> {
        self.port.clone()
    }

    /// Stops the service and releases the socket.
    pub async fn shutdown(mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}

impl Drop for ListenerService {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run_listener(
    addr: SocketAddr,
    opts: SocketOptions,
    gate: NetworkGate,
    port_tx: watch::Sender<Option<u16>>,
    conn_tx: mpsc::Sender<Connection>,
) {
    let mut gate_rx = gate.subscribe();
    let mut preferred = addr;
    let mut bind_backoff = crate::Backoff::new(Duration::from_millis(200), Duration::from_secs(10));
    loop {
        // Closed: wait for the gate to open.
        if gate_rx.wait_for(|v| *v).await.is_err() {
            return;
        }
        let listener = match Listener::bind_with(preferred, opts.clone()).await {
            Ok(l) => l,
            Err(_) if preferred != addr => {
                // The previous port is taken; fall back to the configured address.
                preferred = addr;
                continue;
            }
            Err(_) => {
                tokio::time::sleep(bind_backoff.next_delay()).await;
                continue;
            }
        };
        bind_backoff.reset();
        preferred = listener.local_addr();
        port_tx.send_replace(Some(listener.port()));
        loop {
            tokio::select! {
                changed = gate_rx.changed() => {
                    if changed.is_err() { return; }
                    if !*gate_rx.borrow_and_update() { break; }
                }
                res = listener.accept() => match res {
                    Ok(conn) => {
                        // Wait for room in the queue, but keep following the gate: a full
                        // queue must not keep the socket open after the gate has closed.
                        tokio::select! {
                            permit = conn_tx.reserve() => match permit {
                                Ok(p) => p.send(conn),
                                Err(_) => return,
                            },
                            r = async { gate_rx.wait_for(|v| !*v).await.map(|_| ()) } => {
                                if r.is_err() { return; }
                                break;
                            }
                        }
                    }
                    // Transient (e.g. aborted handshake, fd limit): pause briefly.
                    Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
                },
                _ = conn_tx.closed() => return,
            }
        }
        drop(listener);
        port_tx.send_replace(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: with_timeout(5 s) around a future that never completes, and around one that returns Ok(7).
    // Expected: Err(CoreError::Timeout) for the first, Ok(7) for the second.
    #[tokio::test(start_paused = true)]
    async fn dial_times_out() {
        // A connect that never completes (like a SYN into a black hole).
        let never = std::future::pending::<std::io::Result<()>>();
        assert_eq!(
            with_timeout(Duration::from_secs(5), never).await,
            Err(CoreError::Timeout)
        );
        let ok = async { Ok::<_, std::io::Error>(7) };
        assert_eq!(with_timeout(Duration::from_secs(5), ok).await, Ok(7));
    }
}
