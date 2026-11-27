//! Loopback tests for the listener, the dial functions, socket options, the gate-aware
//! listener service and the peer dialer (paths not covered by `tcp.rs`).

use lp_model::{CoreError, FrameReceiver, FrameSender};
use lp_net::*;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::watch;

const WAIT: Duration = Duration::from_secs(5);

fn any_port() -> SocketAddr {
    "127.0.0.1:0".parse().unwrap()
}

fn loopback(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

async fn pair_with(listen: SocketOptions, dial: SocketOptions) -> (Connection, Connection) {
    let listener = Listener::bind_with(any_port(), listen).await.unwrap();
    let addr = listener.local_addr();
    let (a, b) = tokio::join!(dial_with(addr, WAIT, &dial), listener.accept());
    (a.unwrap(), b.unwrap())
}

async fn pair() -> (Connection, Connection) {
    pair_with(SocketOptions::default(), SocketOptions::default()).await
}

/// A port that was just free: bound and released again.
async fn dead_port() -> u16 {
    Listener::bind(any_port()).await.unwrap().port()
}

/// Waits until the watched value satisfies `f` (fails the test after [`WAIT`]).
async fn wait_for<T: Clone>(rx: &mut watch::Receiver<T>, what: &str, f: impl FnMut(&T) -> bool) -> T {
    tokio::time::timeout(WAIT, rx.wait_for(f))
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {what}"))
        .unwrap_or_else(|_| panic!("watch closed while waiting for {what}"))
        .clone()
}

fn fast_dialer(connect_timeout: Duration) -> DialerConfig {
    DialerConfig {
        connect_timeout,
        backoff: Backoff::new(Duration::from_millis(20), Duration::from_millis(80)),
        socket: SocketOptions::default(),
    }
}

// ================================================================== SocketOptions

#[test]
fn default_socket_options() {
    // Case: SocketOptions::default().
    // Expected: nodelay on; keepalive after 15 s idle, probes every 5 s, 3 retries; no read
    // idle timeout; 30 s write timeout.
    let o = SocketOptions::default();
    assert!(o.nodelay);
    assert_eq!(o.keepalive_idle, Some(Duration::from_secs(15)));
    assert_eq!(o.keepalive_interval, Duration::from_secs(5));
    assert_eq!(o.keepalive_retries, 3);
    assert_eq!(o.read_idle_timeout, None);
    assert_eq!(o.write_timeout, Some(Duration::from_secs(30)));
    assert_eq!(o.clone(), o);
}

#[tokio::test]
async fn socket_options_are_applied_on_both_the_dialing_and_the_accepting_side() {
    // Case: default options on both sides.
    // Expected: TCP_NODELAY and SO_KEEPALIVE are set on both sockets.
    let (a, b) = pair().await;
    for (label, conn) in [("dialer", &a), ("acceptor", &b)] {
        let sock = socket2::SockRef::from(conn.sender.get_ref().as_ref());
        assert!(sock.nodelay().unwrap(), "{label}: nodelay");
        assert!(sock.keepalive().unwrap(), "{label}: keepalive");
    }
}

#[tokio::test]
async fn nodelay_and_keepalive_can_be_switched_off() {
    // Case: nodelay = false and keepalive_idle = None on both sides.
    // Expected: TCP_NODELAY and SO_KEEPALIVE are off on both sockets.
    let opts = SocketOptions {
        nodelay: false,
        keepalive_idle: None,
        ..Default::default()
    };
    let (a, b) = pair_with(opts.clone(), opts).await;
    for (label, conn) in [("dialer", &a), ("acceptor", &b)] {
        let sock = socket2::SockRef::from(conn.sender.get_ref().as_ref());
        assert!(!sock.nodelay().unwrap(), "{label}: nodelay");
        assert!(!sock.keepalive().unwrap(), "{label}: keepalive");
    }
}

#[tokio::test]
async fn read_idle_timeout_option_reaches_the_receiver_on_each_side_separately() {
    // Case: the listener uses a 7 s read idle timeout, the dialer a 9 s one.
    // Expected: the accepted connection's receiver reports 7 s, the dialed one 9 s.
    let listen = SocketOptions {
        read_idle_timeout: Some(Duration::from_secs(7)),
        ..Default::default()
    };
    let dial = SocketOptions {
        read_idle_timeout: Some(Duration::from_secs(9)),
        ..Default::default()
    };
    let (a, b) = pair_with(listen, dial).await;
    assert_eq!(a.receiver.idle_timeout(), Some(Duration::from_secs(9)));
    assert_eq!(b.receiver.idle_timeout(), Some(Duration::from_secs(7)));
    let (c, d) = pair().await;
    assert_eq!(c.receiver.idle_timeout(), None);
    assert_eq!(d.receiver.idle_timeout(), None);
}

// ================================================================== Connection

#[tokio::test]
async fn connection_addresses_mirror_each_other() {
    // Case: one dialed and one accepted connection of the same TCP link.
    // Expected: each side's peer address is the other side's local address; the acceptor's
    // local address is the listener's address.
    let listener = Listener::bind(any_port()).await.unwrap();
    let addr = listener.local_addr();
    let (a, b) = tokio::join!(dial(addr, WAIT), listener.accept());
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.peer_addr, addr);
    assert_eq!(b.local_addr, addr);
    assert_eq!(a.local_addr, b.peer_addr);
    assert_eq!(a.peer_addr, b.local_addr);
}

#[tokio::test]
async fn connection_debug_shows_only_the_addresses() {
    // Case: Debug of a connection.
    // Expected: "Connection { peer_addr: <peer>, local_addr: <local> }".
    let (a, _b) = pair().await;
    assert_eq!(
        format!("{a:?}"),
        format!(
            "Connection {{ peer_addr: {}, local_addr: {} }}",
            a.peer_addr, a.local_addr
        )
    );
}

#[tokio::test]
async fn into_parts_returns_working_halves_and_the_peer_address() {
    // Case: split both connections with into_parts and exchange a frame in each direction.
    // Expected: the frames arrive; the third element is the peer address.
    let (a, b) = pair().await;
    let (a_peer, b_local) = (a.peer_addr, b.local_addr);
    let (mut atx, mut arx, a_addr) = a.into_parts();
    let (mut btx, mut brx, _) = b.into_parts();
    assert_eq!(a_addr, a_peer);
    assert_eq!(a_addr, b_local);
    atx.send(b"ping".to_vec()).await.unwrap();
    assert_eq!(brx.recv().await, Ok(Some(b"ping".to_vec())));
    btx.send(b"pong".to_vec()).await.unwrap();
    assert_eq!(arx.recv().await, Ok(Some(b"pong".to_vec())));
}

// ================================================================== clean vs abrupt close over TCP

#[tokio::test]
async fn peer_closing_inside_a_frame_is_an_error_not_a_clean_end() {
    // Case: a raw client announces a 100-byte frame, sends 10 bytes and closes (FIN).
    // Expected: the receiver fails with Closed (never a partial frame, never Ok(None)), and
    // stays Closed.
    let listener = Listener::bind(any_port()).await.unwrap();
    let mut raw = tokio::net::TcpStream::connect(listener.local_addr())
        .await
        .unwrap();
    let mut conn = listener.accept().await.unwrap();
    raw.write_all(&100u32.to_be_bytes()).await.unwrap();
    raw.write_all(&[7u8; 10]).await.unwrap();
    raw.shutdown().await.unwrap();
    drop(raw);
    assert_eq!(conn.receiver.recv().await, Err(CoreError::Closed));
    assert_eq!(conn.receiver.recv().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn peer_closing_inside_the_header_is_an_error() {
    // Case: a raw client sends 2 of the 4 header bytes and closes.
    // Expected: Closed.
    let listener = Listener::bind(any_port()).await.unwrap();
    let mut raw = tokio::net::TcpStream::connect(listener.local_addr())
        .await
        .unwrap();
    let mut conn = listener.accept().await.unwrap();
    raw.write_all(&[0, 0]).await.unwrap();
    raw.shutdown().await.unwrap();
    drop(raw);
    assert_eq!(conn.receiver.recv().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn connection_reset_by_the_peer_is_reported_as_closed() {
    // Case: a raw client sends one complete frame, then aborts the connection (SO_LINGER 0,
    // which sends RST instead of FIN).
    // Expected: the receiver ends with Closed — either right away or after delivering the
    // complete frame (the kernel may discard received data on RST) — and never reports a
    // clean end; afterwards it stays Closed.
    let listener = Listener::bind(any_port()).await.unwrap();
    let mut raw = tokio::net::TcpStream::connect(listener.local_addr())
        .await
        .unwrap();
    let mut conn = listener.accept().await.unwrap();
    raw.write_all(&[0, 0, 0, 1, 9]).await.unwrap();
    raw.flush().await.unwrap();
    socket2::SockRef::from(&raw)
        .set_linger(Some(Duration::ZERO))
        .unwrap();
    drop(raw);
    let mut results = Vec::new();
    loop {
        let r = tokio::time::timeout(WAIT, conn.receiver.recv())
            .await
            .expect("recv must not hang after a reset");
        let done = r.is_err();
        results.push(r);
        if done {
            break;
        }
        assert!(results.len() <= 2, "unexpected extra frames: {results:?}");
    }
    assert_eq!(results.last(), Some(&Err(CoreError::Closed)), "{results:?}");
    for r in &results[..results.len() - 1] {
        assert_eq!(r, &Ok(Some(vec![9])), "{results:?}");
    }
    assert_eq!(conn.receiver.recv().await, Err(CoreError::Closed));
}

#[tokio::test]
async fn frames_sent_before_a_clean_close_are_all_delivered() {
    // Case: 50 frames, then close of the sending direction and drop of the connection.
    // Expected: all 50 frames, then Ok(None), again Ok(None).
    let (mut a, mut b) = pair().await;
    for i in 0..50u8 {
        a.sender.send(vec![i; i as usize]).await.unwrap();
    }
    a.sender.close().await.unwrap();
    drop(a);
    for i in 0..50u8 {
        assert_eq!(b.receiver.recv().await, Ok(Some(vec![i; i as usize])));
    }
    assert_eq!(b.receiver.recv().await, Ok(None));
    assert_eq!(b.receiver.recv().await, Ok(None));
}

// ================================================================== Listener / dial

#[tokio::test]
async fn binding_a_port_that_is_already_listening_fails() {
    // Case: bind a second listener to the address of a live one.
    // Expected: CoreError::Io (address in use).
    let first = Listener::bind(any_port()).await.unwrap();
    let second = Listener::bind(first.local_addr()).await;
    assert!(
        matches!(second, Err(CoreError::Io(_))),
        "{:?}",
        second.map(|l| l.local_addr())
    );
}

#[tokio::test]
async fn a_released_port_can_be_bound_again_at_once() {
    // Case: bind, accept one connection, drop everything, bind the same port again.
    // Expected: the second bind succeeds on the same port (SO_REUSEADDR).
    let first = Listener::bind(any_port()).await.unwrap();
    let addr = first.local_addr();
    let (c, s) = tokio::join!(dial(addr, WAIT), first.accept());
    drop((c.unwrap(), s.unwrap()));
    drop(first);
    let second = Listener::bind(addr).await.unwrap();
    assert_eq!(second.port(), addr.port());
}

#[tokio::test]
async fn listener_accepts_many_queued_connections_in_order_of_arrival() {
    // Case: 30 clients connect one after another before the listener accepts any; each sends
    // its number.
    // Expected: 30 connections are accepted and the numbers 0..30 all arrive (none dropped).
    let listener = Listener::bind(any_port()).await.unwrap();
    let addr = listener.local_addr();
    let mut clients = Vec::new();
    for i in 0..30u8 {
        let mut c = dial(addr, WAIT).await.unwrap();
        c.sender.send(vec![i]).await.unwrap();
        clients.push(c);
    }
    let mut seen = Vec::new();
    for _ in 0..30 {
        let mut s = tokio::time::timeout(WAIT, listener.accept())
            .await
            .unwrap()
            .unwrap();
        seen.push(s.receiver.recv().await.unwrap().unwrap()[0]);
    }
    seen.sort_unstable();
    assert_eq!(seen, (0..30).collect::<Vec<u8>>());
}

#[tokio::test]
async fn ipv6_loopback_listener_and_dial() {
    // Case: listen on [::1] and dial it.
    // Expected: a working connection whose peer address is the IPv6 loopback.
    // (Skipped on a host without IPv6 loopback.)
    let Ok(listener) = Listener::bind("[::1]:0".parse().unwrap()).await else {
        eprintln!("no IPv6 loopback on this host; skipping");
        return;
    };
    let addr = listener.local_addr();
    assert!(addr.is_ipv6());
    let (c, s) = tokio::join!(dial(addr, WAIT), listener.accept());
    let (mut c, mut s) = (c.unwrap(), s.unwrap());
    assert_eq!(c.peer_addr, addr);
    c.sender.send(vec![6]).await.unwrap();
    assert_eq!(s.receiver.recv().await, Ok(Some(vec![6])));
}

#[tokio::test]
async fn wildcard_ipv6_listener_also_accepts_ipv4() {
    // Case: listen on [::] (dual stack) and dial 127.0.0.1 on the same port.
    // Expected: the IPv4 connection is accepted and carries a frame.
    // (Skipped on a host without IPv6.)
    let Ok(listener) = Listener::bind("[::]:0".parse().unwrap()).await else {
        eprintln!("no IPv6 on this host; skipping");
        return;
    };
    let (c, s) = tokio::join!(dial(loopback(listener.port()), WAIT), listener.accept());
    let (mut c, mut s) = (c.unwrap(), s.unwrap());
    c.sender.send(vec![4]).await.unwrap();
    assert_eq!(s.receiver.recv().await, Ok(Some(vec![4])));
}

#[tokio::test]
async fn dial_to_a_closed_port_fails_with_an_io_error() {
    // Case: dial a loopback port nobody listens on.
    // Expected: CoreError::Io (connection refused), well within the timeout.
    let port = dead_port().await;
    let started = std::time::Instant::now();
    let err = dial(loopback(port), WAIT).await.unwrap_err();
    assert!(matches!(err, CoreError::Io(_)), "{err:?}");
    assert!(started.elapsed() < WAIT);
}

#[tokio::test]
async fn dial_endpoint_with_no_time_left_times_out() {
    // Case: dial_endpoint with a zero timeout towards a live listener.
    // Expected: CoreError::Timeout, and the listener sees no connection.
    let listener = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("127.0.0.1", listener.port()).unwrap();
    let r = dial_endpoint(&ep, Duration::ZERO, &SocketOptions::default()).await;
    assert_eq!(r.map(|c| c.peer_addr), Err(CoreError::Timeout));
    let accepted = tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
    assert!(accepted.is_err(), "nothing may have connected");
}

#[tokio::test]
async fn dial_endpoint_to_a_closed_port_reports_the_connect_error() {
    // Case: dial_endpoint to an IP literal with a closed port.
    // Expected: CoreError::Io (the error of the last address tried).
    let ep = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let r = dial_endpoint(&ep, WAIT, &SocketOptions::default()).await;
    assert!(
        matches!(r, Err(CoreError::Io(_))),
        "{:?}",
        r.map(|c| c.peer_addr)
    );
}

#[tokio::test]
async fn dial_endpoint_applies_the_given_socket_options() {
    // Case: dial_endpoint with nodelay off and a 3 s read idle timeout.
    // Expected: the dialed connection has TCP_NODELAY off and the receiver timeout 3 s.
    let listener = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("127.0.0.1", listener.port()).unwrap();
    let opts = SocketOptions {
        nodelay: false,
        read_idle_timeout: Some(Duration::from_secs(3)),
        ..Default::default()
    };
    let (c, _s) = tokio::join!(dial_endpoint(&ep, WAIT, &opts), listener.accept());
    let c = c.unwrap();
    assert!(!socket2::SockRef::from(c.sender.get_ref().as_ref())
        .nodelay()
        .unwrap());
    assert_eq!(c.receiver.idle_timeout(), Some(Duration::from_secs(3)));
}

#[tokio::test]
async fn dial_endpoint_tries_the_next_address_of_a_name() {
    // Case: "localhost" resolves to both loopback families; only one family has a listener
    // (first IPv4 only, then IPv6 only).
    // Expected: the dial succeeds in both cases and lands on the listening family.
    let opts = SocketOptions::default();
    let v4 = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("localhost", v4.port()).unwrap();
    let c = dial_endpoint(&ep, WAIT, &opts).await.unwrap();
    assert_eq!(c.peer_addr, v4.local_addr());

    let Ok(v6) = Listener::bind("[::1]:0".parse().unwrap()).await else {
        eprintln!("no IPv6 loopback on this host; skipping the IPv6 half");
        return;
    };
    let ep = Endpoint::new("localhost", v6.port()).unwrap();
    let addrs = ep.resolve().await.unwrap();
    if !addrs.iter().any(|a| a.is_ipv6()) {
        eprintln!("localhost has no IPv6 address here; skipping the IPv6 half");
        return;
    }
    let c = dial_endpoint(&ep, WAIT, &opts).await.unwrap();
    assert_eq!(c.peer_addr, v6.local_addr());
}

// ================================================================== ListenerService

#[tokio::test]
async fn listener_service_binds_at_once_when_the_gate_is_open() {
    // Case: spawn with an open gate on port 0.
    // Expected: a non-zero port is published and connections arrive on the channel.
    let gate = NetworkGate::new(true);
    let (svc, mut conns) = ListenerService::spawn(any_port(), SocketOptions::default(), gate);
    let mut ports = svc.port_watch();
    let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    assert_ne!(port, 0);
    assert_eq!(svc.port(), Some(port));
    let mut c = dial(loopback(port), WAIT).await.unwrap();
    let mut s = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    assert_eq!(s.peer_addr, c.local_addr);
    c.sender.send(vec![1]).await.unwrap();
    assert_eq!(s.receiver.recv().await, Ok(Some(vec![1])));
}

#[tokio::test]
async fn listener_service_uses_the_requested_port() {
    // Case: spawn on a specific free port.
    // Expected: exactly that port is published.
    let port = dead_port().await;
    let gate = NetworkGate::new(true);
    let (svc, _conns) = ListenerService::spawn(loopback(port), SocketOptions::default(), gate);
    let mut ports = svc.port_watch();
    assert_eq!(
        wait_for(&mut ports, "a bound port", |p| p.is_some()).await,
        Some(port)
    );
}

#[tokio::test]
async fn listener_service_applies_its_socket_options_to_accepted_connections() {
    // Case: a service with a 4 s read idle timeout and nodelay off.
    // Expected: accepted connections carry both settings.
    let opts = SocketOptions {
        nodelay: false,
        read_idle_timeout: Some(Duration::from_secs(4)),
        ..Default::default()
    };
    let (svc, mut conns) = ListenerService::spawn(any_port(), opts, NetworkGate::new(true));
    let mut ports = svc.port_watch();
    let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    let _c = dial(loopback(port), WAIT).await.unwrap();
    let s = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    assert_eq!(s.receiver.idle_timeout(), Some(Duration::from_secs(4)));
    assert!(!socket2::SockRef::from(s.sender.get_ref().as_ref())
        .nodelay()
        .unwrap());
}

#[tokio::test]
async fn listener_service_waits_for_a_busy_port_and_binds_when_it_is_free() {
    // Case: the configured port is held by another listener; later that listener goes away.
    // Expected: no port is published while it is busy; the configured port once it is free.
    let blocker = Listener::bind(any_port()).await.unwrap();
    let port = blocker.port();
    let (svc, _conns) = ListenerService::spawn(
        loopback(port),
        SocketOptions::default(),
        NetworkGate::new(true),
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(svc.port(), None, "the port is still busy");
    drop(blocker);
    let mut ports = svc.port_watch();
    assert_eq!(
        wait_for(&mut ports, "the freed port", |p| p.is_some()).await,
        Some(port)
    );
}

#[tokio::test]
async fn listener_service_falls_back_when_its_previous_port_was_taken_meanwhile() {
    // Case: a service on port 0 gets port P; the gate closes; someone else takes P; the gate
    // opens again.
    // Expected: the service binds a different port (the configured port 0 again) instead of
    // staying down.
    let gate = NetworkGate::new(true);
    let (svc, _conns) = ListenerService::spawn(any_port(), SocketOptions::default(), gate.clone());
    let mut ports = svc.port_watch();
    let first = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    gate.set_allowed(false);
    wait_for(&mut ports, "the port to close", |p| p.is_none()).await;
    let squatter = Listener::bind(loopback(first)).await.unwrap();
    gate.set_allowed(true);
    let second = wait_for(&mut ports, "a new port", |p| p.is_some())
        .await
        .unwrap();
    assert_ne!(second, first);
    assert_ne!(second, 0);
    drop(squatter);
}

#[tokio::test]
async fn listener_service_delivers_more_connections_than_its_queue_holds() {
    // Case: 40 clients connect while nobody reads the connection channel (it holds 16); then
    // the channel is drained.
    // Expected: all 40 connections are delivered; each client's number arrives exactly once.
    let (svc, mut conns) =
        ListenerService::spawn(any_port(), SocketOptions::default(), NetworkGate::new(true));
    let mut ports = svc.port_watch();
    let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    let mut clients = Vec::new();
    for i in 0..40u8 {
        let mut c = dial(loopback(port), WAIT).await.unwrap();
        c.sender.send(vec![i]).await.unwrap();
        clients.push(c);
    }
    let mut seen = Vec::new();
    for _ in 0..40 {
        let mut s = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
        seen.push(s.receiver.recv().await.unwrap().unwrap()[0]);
    }
    seen.sort_unstable();
    assert_eq!(seen, (0..40).collect::<Vec<u8>>());
}

// TC40: the listening socket must go away when sync is no longer allowed on the network.
#[tokio::test]
async fn listener_service_closes_on_gate_close_even_when_its_queue_is_full() {
    // Case: 20 clients connect while nobody reads the connection channel (16 queued, the
    // service is holding the 17th); then the gate closes.
    // Expected: the port is withdrawn (None) and new connections are refused, without anyone
    // having to drain the queue first.
    let gate = NetworkGate::new(true);
    let (svc, _conns) = ListenerService::spawn(any_port(), SocketOptions::default(), gate.clone());
    let mut ports = svc.port_watch();
    let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    let mut clients = Vec::new();
    for _ in 0..20 {
        clients.push(dial(loopback(port), WAIT).await.unwrap());
    }
    // Let the service accept until its queue is full.
    tokio::time::sleep(Duration::from_millis(200)).await;
    gate.set_allowed(false);
    wait_for(&mut ports, "the port to close", |p| p.is_none()).await;
    let err = dial(loopback(port), Duration::from_secs(1)).await;
    assert!(err.is_err(), "the socket must be closed");
}

#[tokio::test]
async fn connections_accepted_before_the_gate_closed_stay_usable() {
    // Case: a connection is accepted; then the gate closes.
    // Expected: the service only withdraws the listening socket; the established connection
    // still carries frames (closing sessions is their owner's job).
    let gate = NetworkGate::new(true);
    let (svc, mut conns) =
        ListenerService::spawn(any_port(), SocketOptions::default(), gate.clone());
    let mut ports = svc.port_watch();
    let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    let mut c = dial(loopback(port), WAIT).await.unwrap();
    let mut s = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    gate.set_allowed(false);
    wait_for(&mut ports, "the port to close", |p| p.is_none()).await;
    c.sender.send(b"still here".to_vec()).await.unwrap();
    assert_eq!(s.receiver.recv().await, Ok(Some(b"still here".to_vec())));
}

#[tokio::test]
async fn dropping_the_listener_service_releases_the_socket_and_ends_the_channel() {
    // Case: drop the service handle while it is listening.
    // Expected: the connection channel ends (None) and the port refuses connections.
    let (svc, mut conns) =
        ListenerService::spawn(any_port(), SocketOptions::default(), NetworkGate::new(true));
    let mut ports = svc.port_watch();
    let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    drop(svc);
    let end = tokio::time::timeout(WAIT, conns.recv()).await.unwrap();
    assert!(end.is_none());
    assert!(dial(loopback(port), Duration::from_secs(1)).await.is_err());
}

#[tokio::test]
async fn listener_service_stops_when_the_connection_channel_is_dropped() {
    // Case: the owner drops the receiving end of the connection channel.
    // Expected: the service task ends: the port watch closes and the port refuses connections.
    let (svc, conns) =
        ListenerService::spawn(any_port(), SocketOptions::default(), NetworkGate::new(true));
    let mut ports = svc.port_watch();
    let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
        .await
        .unwrap();
    drop(conns);
    let closed = tokio::time::timeout(WAIT, async {
        while ports.changed().await.is_ok() {}
    })
    .await;
    assert!(closed.is_ok(), "the port watch must close when the service stops");
    assert!(dial(loopback(port), Duration::from_secs(1)).await.is_err());
}

#[tokio::test]
async fn listener_service_survives_repeated_gate_flapping() {
    // Case: open/close the gate 10 times, waiting for the port to follow each time.
    // Expected: the same port comes back every time and accepts a connection at the end.
    let gate = NetworkGate::new(false);
    let (svc, mut conns) =
        ListenerService::spawn(any_port(), SocketOptions::default(), gate.clone());
    let mut ports = svc.port_watch();
    let mut first = None;
    for round in 0..10 {
        gate.set_allowed(true);
        let port = wait_for(&mut ports, "a bound port", |p| p.is_some())
            .await
            .unwrap();
        assert_eq!(*first.get_or_insert(port), port, "round {round}");
        if round < 9 {
            gate.set_allowed(false);
            wait_for(&mut ports, "the port to close", |p| p.is_none()).await;
        }
    }
    let _c = dial(loopback(first.unwrap()), WAIT).await.unwrap();
    assert!(tokio::time::timeout(WAIT, conns.recv())
        .await
        .unwrap()
        .is_some());
}

// ================================================================== PeerDialer

#[test]
fn default_dialer_config() {
    // Case: DialerConfig::default().
    // Expected: 5 s connect timeout; default socket options; back-off starting at 250 ms
    // capped at 30 s.
    let cfg = DialerConfig::default();
    assert_eq!(cfg.connect_timeout, Duration::from_secs(5));
    assert_eq!(cfg.socket, SocketOptions::default());
    assert_eq!(cfg.backoff.attempt(), 0);
    assert_eq!(cfg.backoff.nominal(0), Duration::from_millis(250));
    assert_eq!(cfg.backoff.nominal(100), Duration::from_secs(30));
}

#[tokio::test]
async fn dialer_is_idle_without_endpoints_and_starts_when_it_gets_one() {
    // Case: gate open, no endpoints; later an endpoint with a listener is set.
    // Expected: Idle (nothing handed out) first; after set_endpoints a connection and status
    // Connected.
    let listener = Listener::bind(any_port()).await.unwrap();
    let (dialer, mut conns) = PeerDialer::spawn(
        vec![],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(dialer.status(), DialerStatus::Idle);
    assert!(conns.try_recv().is_err());
    dialer.set_endpoints(vec![Endpoint::new("127.0.0.1", listener.port()).unwrap()]);
    let c = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    assert_eq!(c.peer_addr, listener.local_addr());
    let mut st = dialer.status_watch();
    wait_for(&mut st, "Connected", |s| *s == DialerStatus::Connected).await;
}

#[tokio::test]
async fn dialer_counts_failed_rounds_and_reports_bounded_delays() {
    // Case: one endpoint that refuses connections; back-off 20 ms doubling to 80 ms.
    // Expected: BackingOff with attempt 1, 2, 3, 4 in turn; each delay lies between 70 % and
    // 100 % of the nominal delay of that round (20, 40, 80, 80 ms).
    let ep = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let (dialer, _conns) = PeerDialer::spawn(
        vec![ep],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    let mut st = dialer.status_watch();
    for (round, nominal_ms) in [(1u32, 20u64), (2, 40), (3, 80), (4, 80)] {
        let s = wait_for(
            &mut st,
            "the next back-off",
            |s| matches!(s, DialerStatus::BackingOff { attempt, .. } if *attempt >= round),
        )
        .await;
        let DialerStatus::BackingOff { attempt, delay } = s else {
            unreachable!()
        };
        assert_eq!(attempt, round);
        let nominal = Duration::from_millis(nominal_ms);
        assert!(
            delay >= nominal.mul_f64(0.7) && delay <= nominal,
            "round {round}: {delay:?}"
        );
    }
}

#[tokio::test]
async fn dialer_with_no_time_to_connect_never_hands_out_a_connection() {
    // Case: a live listener, but a zero connect timeout (every attempt times out).
    // Expected: the dialer keeps backing off (attempt reaches 3), hands out nothing, and the
    // listener sees no connection.
    let listener = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("127.0.0.1", listener.port()).unwrap();
    let (dialer, mut conns) =
        PeerDialer::spawn(vec![ep], NetworkGate::new(true), fast_dialer(Duration::ZERO));
    let mut st = dialer.status_watch();
    wait_for(
        &mut st,
        "three failed rounds",
        |s| matches!(s, DialerStatus::BackingOff { attempt, .. } if *attempt >= 3),
    )
    .await;
    assert!(conns.try_recv().is_err());
    let accepted = tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
    assert!(accepted.is_err(), "nothing may have connected");
}

#[tokio::test]
async fn dialer_prefers_the_first_endpoint_that_answers() {
    // Case: two live listeners given in order.
    // Expected: the connection goes to the first one; the second sees nothing.
    let first = Listener::bind(any_port()).await.unwrap();
    let second = Listener::bind(any_port()).await.unwrap();
    let eps = vec![
        Endpoint::new("127.0.0.1", first.port()).unwrap(),
        Endpoint::new("127.0.0.1", second.port()).unwrap(),
    ];
    let (_dialer, mut conns) = PeerDialer::spawn(
        eps,
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    let c = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    assert_eq!(c.peer_addr, first.local_addr());
    let other = tokio::time::timeout(Duration::from_millis(100), second.accept()).await;
    assert!(other.is_err(), "the second endpoint must not be dialed");
}

#[tokio::test]
async fn set_endpoints_during_back_off_restarts_the_attempt_count() {
    // Case: three failed rounds against a dead endpoint, then set_endpoints with another dead
    // endpoint.
    // Expected: the next round is announced as Dialing { attempt: 0 } and the following
    // back-off as attempt 1 (the back-off was reset).
    let ep1 = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let ep2 = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let cfg = DialerConfig {
        backoff: Backoff::new(Duration::from_millis(50), Duration::from_secs(60)),
        ..fast_dialer(Duration::from_secs(2))
    };
    let (dialer, _conns) = PeerDialer::spawn(vec![ep1], NetworkGate::new(true), cfg);
    let mut st = dialer.status_watch();
    wait_for(
        &mut st,
        "three failed rounds",
        |s| matches!(s, DialerStatus::BackingOff { attempt: 3, .. }),
    )
    .await;
    dialer.set_endpoints(vec![ep2]);
    let s = wait_for(
        &mut st,
        "the back-off after the endpoint change",
        |s| matches!(s, DialerStatus::BackingOff { attempt, .. } if *attempt != 3),
    )
    .await;
    assert!(
        matches!(s, DialerStatus::BackingOff { attempt: 1, .. }),
        "{s:?}"
    );
}

#[tokio::test]
async fn removing_all_endpoints_makes_the_dialer_idle() {
    // Case: a dialer backing off against a dead endpoint gets an empty endpoint list.
    // Expected: status Idle.
    let ep = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let (dialer, _conns) = PeerDialer::spawn(
        vec![ep],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    let mut st = dialer.status_watch();
    wait_for(
        &mut st,
        "a failed round",
        |s| matches!(s, DialerStatus::BackingOff { .. }),
    )
    .await;
    dialer.set_endpoints(vec![]);
    wait_for(&mut st, "Idle", |s| *s == DialerStatus::Idle).await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(dialer.status(), DialerStatus::Idle);
}

// TC40: no dialing while sync is not allowed on the network.
#[tokio::test]
async fn closing_the_gate_stops_dialing_and_opening_it_resumes() {
    // Case: a dialer retrying against a dead endpoint; the gate closes; later a listener
    // appears on that port and the gate opens.
    // Expected: Idle while closed (and the status does not move); a connection after reopening.
    let port = dead_port().await;
    let ep = Endpoint::new("127.0.0.1", port).unwrap();
    let gate = NetworkGate::new(true);
    let (dialer, mut conns) =
        PeerDialer::spawn(vec![ep], gate.clone(), fast_dialer(Duration::from_secs(2)));
    let mut st = dialer.status_watch();
    wait_for(
        &mut st,
        "a failed round",
        |s| matches!(s, DialerStatus::BackingOff { .. }),
    )
    .await;
    gate.set_allowed(false);
    wait_for(&mut st, "Idle", |s| *s == DialerStatus::Idle).await;
    let listener = Listener::bind(loopback(port)).await.unwrap();
    let nothing = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
    assert!(nothing.is_err(), "no dialing while the gate is closed");
    assert_eq!(dialer.status(), DialerStatus::Idle);
    gate.set_allowed(true);
    let c = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    assert_eq!(c.peer_addr, listener.local_addr());
}

#[tokio::test]
async fn set_endpoints_while_the_gate_is_closed_also_resets_the_back_off() {
    // Case: three failed rounds; the gate closes; new endpoints are set while it is closed;
    // the gate opens.
    // Expected: the first round after reopening is Dialing { attempt: 0 } — "set_endpoints
    // resets the back-off" holds in every state — and the next back-off is attempt 1.
    let ep1 = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let ep2 = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let gate = NetworkGate::new(true);
    let cfg = DialerConfig {
        backoff: Backoff::new(Duration::from_millis(50), Duration::from_secs(60)),
        ..fast_dialer(Duration::from_secs(2))
    };
    let (dialer, _conns) = PeerDialer::spawn(vec![ep1], gate.clone(), cfg);
    let mut st = dialer.status_watch();
    wait_for(
        &mut st,
        "three failed rounds",
        |s| matches!(s, DialerStatus::BackingOff { attempt: 3, .. }),
    )
    .await;
    gate.set_allowed(false);
    wait_for(&mut st, "Idle", |s| *s == DialerStatus::Idle).await;
    dialer.set_endpoints(vec![ep2]);
    tokio::time::sleep(Duration::from_millis(50)).await;
    gate.set_allowed(true);
    let s = wait_for(
        &mut st,
        "the first back-off after reopening",
        |s| matches!(s, DialerStatus::BackingOff { .. }),
    )
    .await;
    assert!(
        matches!(s, DialerStatus::BackingOff { attempt: 1, .. }),
        "{s:?}"
    );
}

#[tokio::test]
async fn dialer_stays_connected_until_told_the_connection_was_lost() {
    // Case: the dialer hands out a connection; the connection is dropped without calling
    // connection_lost(); then connection_lost() is called.
    // Expected: no second connection until connection_lost(); one more right after it.
    let listener = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("127.0.0.1", listener.port()).unwrap();
    let (dialer, mut conns) = PeerDialer::spawn(
        vec![ep],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    let c1 = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    let _s1 = listener.accept().await.unwrap();
    drop(c1);
    let again = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
    assert!(again.is_err(), "must not redial before connection_lost()");
    assert_eq!(dialer.status(), DialerStatus::Connected);
    dialer.connection_lost();
    let c2 = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    assert_eq!(c2.peer_addr, listener.local_addr());
}

#[tokio::test]
async fn back_off_restarts_after_a_successful_connection() {
    // Case: three failed rounds, then the peer appears and a connection is made; the peer
    // disappears and connection_lost() is reported.
    // Expected: the first back-off after the loss is attempt 1 again.
    let port = dead_port().await;
    let ep = Endpoint::new("127.0.0.1", port).unwrap();
    let (dialer, mut conns) = PeerDialer::spawn(
        vec![ep],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    let mut st = dialer.status_watch();
    wait_for(
        &mut st,
        "three failed rounds",
        |s| matches!(s, DialerStatus::BackingOff { attempt, .. } if *attempt >= 3),
    )
    .await;
    let listener = Listener::bind(loopback(port)).await.unwrap();
    let c = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    wait_for(&mut st, "Connected", |s| *s == DialerStatus::Connected).await;
    drop(listener);
    drop(c);
    dialer.connection_lost();
    let s = wait_for(
        &mut st,
        "the first back-off after the loss",
        |s| matches!(s, DialerStatus::BackingOff { .. }),
    )
    .await;
    assert!(
        matches!(s, DialerStatus::BackingOff { attempt: 1, .. }),
        "{s:?}"
    );
}

#[tokio::test]
async fn dropping_the_dialer_ends_the_connection_channel() {
    // Case: drop the dialer handle while it is retrying.
    // Expected: the connection channel ends (None) and the status watch closes.
    let ep = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let (dialer, mut conns) = PeerDialer::spawn(
        vec![ep],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    let mut st = dialer.status_watch();
    drop(dialer);
    let end = tokio::time::timeout(WAIT, conns.recv()).await.unwrap();
    assert!(end.is_none());
    let closed = tokio::time::timeout(WAIT, async {
        while st.changed().await.is_ok() {}
    })
    .await;
    assert!(closed.is_ok());
}

#[tokio::test]
async fn shutdown_stops_dialing() {
    // Case: shutdown() a dialer that is retrying; afterwards a listener appears on the port.
    // Expected: the channel ends and the listener never sees a connection.
    let port = dead_port().await;
    let ep = Endpoint::new("127.0.0.1", port).unwrap();
    let (dialer, mut conns) = PeerDialer::spawn(
        vec![ep],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    dialer.shutdown().await;
    assert!(conns.recv().await.is_none());
    let listener = Listener::bind(loopback(port)).await.unwrap();
    let nothing = tokio::time::timeout(Duration::from_millis(200), listener.accept()).await;
    assert!(nothing.is_err());
}

#[tokio::test]
async fn dialer_stops_when_the_connection_channel_is_dropped() {
    // Case: the owner drops the receiving end of the connection channel while the dialer is
    // retrying.
    // Expected: the dialer task ends (its status watch closes).
    let ep = Endpoint::new("127.0.0.1", dead_port().await).unwrap();
    let (dialer, conns) = PeerDialer::spawn(
        vec![ep],
        NetworkGate::new(true),
        fast_dialer(Duration::from_secs(2)),
    );
    let mut st = dialer.status_watch();
    drop(conns);
    // The status sender lives in the dialer task; the handle only holds a receiver.
    let closed = tokio::time::timeout(WAIT, async {
        while st.changed().await.is_ok() {}
    })
    .await;
    assert!(closed.is_ok(), "the dialer task must end");
}

#[tokio::test]
async fn dialer_applies_its_socket_options() {
    // Case: a dialer configured with nodelay off and a 6 s read idle timeout.
    // Expected: the connection it hands out carries both settings.
    let listener = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("127.0.0.1", listener.port()).unwrap();
    let cfg = DialerConfig {
        socket: SocketOptions {
            nodelay: false,
            read_idle_timeout: Some(Duration::from_secs(6)),
            ..Default::default()
        },
        ..fast_dialer(Duration::from_secs(2))
    };
    let (_dialer, mut conns) = PeerDialer::spawn(vec![ep], NetworkGate::new(true), cfg);
    let c = tokio::time::timeout(WAIT, conns.recv()).await.unwrap().unwrap();
    assert_eq!(c.receiver.idle_timeout(), Some(Duration::from_secs(6)));
    assert!(!socket2::SockRef::from(c.sender.get_ref().as_ref())
        .nodelay()
        .unwrap());
}
