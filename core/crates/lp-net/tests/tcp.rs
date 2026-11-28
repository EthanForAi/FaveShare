//! Loopback tests for the TCP transport.

use lp_model::{CoreError, FrameReceiver, FrameSender, MAX_FRAME_BYTES};
use lp_net::*;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

const LOOPBACK: &str = "127.0.0.1:0";

fn any_port() -> SocketAddr {
    LOOPBACK.parse().unwrap()
}

async fn pair() -> (Connection, Connection) {
    let listener = Listener::bind(any_port()).await.unwrap();
    let addr = listener.local_addr();
    let (a, b) = tokio::join!(dial(addr, Duration::from_secs(2)), listener.accept());
    (a.unwrap(), b.unwrap())
}

// Case: bind a Listener to 127.0.0.1:0.
// Expected: port() is not 0 and equals local_addr().port().
#[tokio::test]
async fn bind_port_zero_exposes_port() {
    let l = Listener::bind(any_port()).await.unwrap();
    assert_ne!(l.port(), 0);
    assert_eq!(l.local_addr().port(), l.port());
}

// Case: send frames of 0 bytes, 1 byte and MAX_FRAME_BYTES over a loopback pair.
// Expected: the dialer's peer_addr equals the acceptor's local_addr; each frame arrives in order
// with the same length and bytes.
#[tokio::test]
async fn frames_of_0_1_and_2mib_round_trip() {
    let (mut a, mut b) = pair().await;
    assert_eq!(a.peer_addr, b.local_addr);
    let big: Vec<u8> = (0..MAX_FRAME_BYTES).map(|i| (i * 31 % 256) as u8).collect();
    let frames = vec![Vec::new(), vec![0x42], big.clone()];
    let to_send = frames.clone();
    let sender = tokio::spawn(async move {
        for f in to_send {
            a.sender.send(f).await.unwrap();
        }
        a
    });
    for f in &frames {
        let got = b.receiver.recv().await.unwrap().unwrap();
        assert_eq!(got.len(), f.len());
        assert!(got == *f);
    }
    sender.await.unwrap();
}

// Case: send a frame of exactly MAX_WIRE_FRAME_BYTES, then one of MAX_WIRE_FRAME_BYTES + 1.
// Expected: the first arrives with length MAX_WIRE_FRAME_BYTES; the second send fails with
// CoreError::Invalid.
#[tokio::test]
async fn max_wire_frame_is_accepted_and_one_more_byte_is_not() {
    let (mut a, mut b) = pair().await;
    let max = vec![1u8; MAX_WIRE_FRAME_BYTES];
    let t = tokio::spawn(async move {
        a.sender.send(max).await.unwrap();
        let err = a
            .sender
            .send(vec![0u8; MAX_WIRE_FRAME_BYTES + 1])
            .await
            .unwrap_err();
        assert!(matches!(err, CoreError::Invalid(_)));
        a
    });
    assert_eq!(
        b.receiver.recv().await.unwrap().unwrap().len(),
        MAX_WIRE_FRAME_BYTES
    );
    t.await.unwrap();
}

// Case: a raw TCP peer writes a length prefix of MAX_WIRE_FRAME_BYTES + 1.
// Expected: recv returns Err(CoreError::Protocol); the next recv returns Err(CoreError::Closed).
#[tokio::test]
async fn oversize_announcement_from_peer_is_rejected() {
    use tokio::io::AsyncWriteExt;
    let listener = Listener::bind(any_port()).await.unwrap();
    let addr = listener.local_addr();
    let mut raw = tokio::net::TcpStream::connect(addr).await.unwrap();
    let mut conn = listener.accept().await.unwrap();
    raw.write_all(&((MAX_WIRE_FRAME_BYTES + 1) as u32).to_be_bytes())
        .await
        .unwrap();
    assert!(matches!(
        conn.receiver.recv().await,
        Err(CoreError::Protocol(_))
    ));
    // A failed reader stays failed.
    assert_eq!(conn.receiver.recv().await, Err(CoreError::Closed));
}

// Case: both ends send 500 frames of varying size (up to ~40 KB) while receiving at the same time.
// Expected: each side receives frame numbers 0..500 in order.
#[tokio::test]
async fn concurrent_send_and_recv_in_both_directions() {
    let (a, b) = pair().await;
    const N: u32 = 500;
    async fn run(c: Connection) -> Vec<u32> {
        let (mut tx, mut rx, _) = c.into_parts();
        let send = tokio::spawn(async move {
            for i in 0..N {
                let mut f = i.to_be_bytes().to_vec();
                f.resize(4 + (i as usize * 97) % 40_000, 0xAB);
                tx.send(f).await.unwrap();
            }
            tx
        });
        let recv = tokio::spawn(async move {
            let mut got = Vec::new();
            for _ in 0..N {
                let f = rx.recv().await.unwrap().unwrap();
                got.push(u32::from_be_bytes(f[..4].try_into().unwrap()));
            }
            got
        });
        let _tx = send.await.unwrap();
        recv.await.unwrap()
    }
    let (ga, gb) = tokio::join!(run(a), run(b));
    let expected: Vec<u32> = (0..N).collect();
    assert_eq!(ga, expected);
    assert_eq!(gb, expected);
}

// Case: the peer drops the connection; then, on a new pair, the peer sends "bye" and half-closes.
// Expected: recv gives Ok(None) after a drop; after half-close it gives Some("bye") then None,
// and the half-closed side still receives "ack" sent back.
#[tokio::test]
async fn peer_close_yields_none() {
    let (a, mut b) = pair().await;
    drop(a);
    assert_eq!(b.receiver.recv().await.unwrap(), None);

    // Half-close: the closing side can still receive.
    let (mut a, mut b) = pair().await;
    a.sender.send(b"bye".to_vec()).await.unwrap();
    a.sender.close().await.unwrap();
    assert_eq!(b.receiver.recv().await.unwrap(), Some(b"bye".to_vec()));
    assert_eq!(b.receiver.recv().await.unwrap(), None);
    b.sender.send(b"ack".to_vec()).await.unwrap();
    assert_eq!(a.receiver.recv().await.unwrap(), Some(b"ack".to_vec()));
}

// Case: drop the peer, then send 64 KB frames up to 50 times, 10 ms apart.
// Expected: a send fails within those 50 tries, and its error is exactly CoreError::Closed (the
// peer reset or broke the connection), not Io or Timeout.
#[tokio::test]
async fn send_after_peer_closed_fails() {
    let (mut a, b) = pair().await;
    drop(b);
    // The first writes may still succeed (kernel buffer); within a few tries we must see an error.
    let mut failed = None;
    for _ in 0..50 {
        if let Err(e) = a.sender.send(vec![0; 64 * 1024]).await {
            failed = Some(e);
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(failed, Some(CoreError::Closed));
}

// Case: dial an address whose listener was just dropped.
// Expected: dial returns Err(CoreError::Io) or Err(CoreError::Closed).
#[tokio::test]
async fn dial_refused_is_an_error_not_a_hang() {
    let l = Listener::bind(any_port()).await.unwrap();
    let addr = l.local_addr();
    drop(l);
    let t0 = Instant::now();
    let err = dial(addr, Duration::from_secs(2)).await.unwrap_err();
    assert!(
        matches!(err, CoreError::Io(_) | CoreError::Closed),
        "{err:?} after {:?}",
        t0.elapsed()
    );
}

// Case: dial the unroutable 192.0.2.1:9 with a 300 ms timeout.
// Expected: the call ends in under 2 s; if it took 290 ms or more, the error is CoreError::Timeout.
#[tokio::test]
async fn dial_timeout_is_bounded() {
    // 192.0.2.1 (TEST-NET-1) is never routed. Depending on the host the connect hangs (our
    // timeout fires), fails at once, or — behind a VPN/proxy that intercepts TCP — even succeeds.
    // In every case it must end within the timeout. The exact `Timeout` mapping is covered
    // deterministically by the unit test `listener::tests::dial_times_out`.
    let t0 = Instant::now();
    let res = dial("192.0.2.1:9".parse().unwrap(), Duration::from_millis(300)).await;
    assert!(
        t0.elapsed() < Duration::from_secs(2),
        "took {:?}",
        t0.elapsed()
    );
    if t0.elapsed() >= Duration::from_millis(290) {
        assert_eq!(res.unwrap_err(), CoreError::Timeout);
    }
}

// Case: dial Endpoint "localhost:<port>" (the listener is on 127.0.0.1 only; "localhost" may
// resolve to ::1 first, which nobody answers) with dial_endpoint and send [1, 2, 3].
// Expected: connected within the 2 s timeout; the accepted connection receives Some([1, 2, 3]).
#[tokio::test]
async fn dial_endpoint_by_name() {
    let l = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("localhost", l.port()).unwrap();
    let opts = SocketOptions::default();
    let t0 = Instant::now();
    let c = dial_endpoint(&ep, Duration::from_secs(2), &opts).await;
    let elapsed = t0.elapsed();
    let mut c = c.unwrap_or_else(|e| panic!("{e:?} after {elapsed:?}"));
    let s = tokio::time::timeout(Duration::from_secs(2), l.accept()).await;
    let mut s = s.expect("the listener accepts the connection").unwrap();
    c.sender.send(vec![1, 2, 3]).await.unwrap();
    assert_eq!(s.receiver.recv().await.unwrap(), Some(vec![1, 2, 3]));
}

// Case: open a loopback pair with default SocketOptions.
// Expected: the dialer's socket has TCP_NODELAY and SO_KEEPALIVE both on.
#[tokio::test]
async fn socket_options_are_applied() {
    let (a, _b) = pair().await;
    let fd = a.sender.get_ref().as_ref();
    let sock = socket2::SockRef::from(fd);
    assert!(sock.nodelay().unwrap());
    assert!(sock.keepalive().unwrap());
}

// Case: listener with read_idle_timeout 100 ms; the client sends nothing, then sends [5].
// Expected: the first recv returns Err(CoreError::Timeout); the next recv returns Some([5]).
#[tokio::test]
async fn read_idle_timeout() {
    let opts = SocketOptions {
        read_idle_timeout: Some(Duration::from_millis(100)),
        ..Default::default()
    };
    let l = Listener::bind_with(any_port(), opts).await.unwrap();
    let (c, s) = tokio::join!(dial(l.local_addr(), Duration::from_secs(2)), l.accept());
    let mut c = c.unwrap();
    let mut s = s.unwrap();
    assert_eq!(s.receiver.recv().await, Err(CoreError::Timeout));
    c.sender.send(vec![5]).await.unwrap();
    assert_eq!(s.receiver.recv().await.unwrap(), Some(vec![5]));
}

// Case: poll the Listener as a futures Stream while a client dials it.
// Expected: the stream yields a connection whose peer address equals the client's local_addr.
#[tokio::test]
async fn listener_is_a_stream() {
    use std::future::poll_fn;
    use std::pin::Pin;
    let mut l = Listener::bind(any_port()).await.unwrap();
    let addr = l.local_addr();
    let dialer = tokio::spawn(async move { dial(addr, Duration::from_secs(2)).await.unwrap() });
    let next = poll_fn(|cx| futures_core::Stream::poll_next(Pin::new(&mut l), cx)).await;
    let (_tx, _rx, peer) = next.unwrap().unwrap().into_parts();
    let c = dialer.await.unwrap();
    assert_eq!(peer, c.local_addr);
}

// TC40: nothing listens while the network gate is closed.
// Case: ListenerService with the gate closed, then opened, closed and opened again, then shut down.
// Expected: port() is None while closed; when open a dial connects and "hi" arrives; when closed
// again dial fails; reopening rebinds the same port; after shutdown dial fails.
#[tokio::test]
async fn listener_service_follows_the_gate() {
    let gate = NetworkGate::new(false);
    let (svc, mut conns) =
        ListenerService::spawn(any_port(), SocketOptions::default(), gate.clone());
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(svc.port(), None);

    gate.set_allowed(true);
    let mut ports = svc.port_watch();
    let port = ports.wait_for(|p| p.is_some()).await.unwrap().unwrap();
    let addr: SocketAddr = format!("127.0.0.1:{port}").parse().unwrap();
    let mut c = dial(addr, Duration::from_secs(2)).await.unwrap();
    let mut s = conns.recv().await.unwrap();
    c.sender.send(b"hi".to_vec()).await.unwrap();
    assert_eq!(s.receiver.recv().await.unwrap(), Some(b"hi".to_vec()));

    gate.set_allowed(false);
    ports.wait_for(|p| p.is_none()).await.unwrap();
    assert!(
        dial(addr, Duration::from_secs(1)).await.is_err(),
        "socket must be closed"
    );

    // Re-opening rebinds the same port so the advertised address stays valid.
    gate.set_allowed(true);
    let port2 = ports.wait_for(|p| p.is_some()).await.unwrap().unwrap();
    assert_eq!(port2, port);
    svc.shutdown().await;
    assert!(dial(addr, Duration::from_secs(1)).await.is_err());
}

// Case: PeerDialer points at a closed port; after 2+ backoff attempts a listener appears; later
// the owner calls connection_lost().
// Expected: status reaches BackingOff (attempt >= 2), then a connection arrives within 3 s and status
// is Connected; [9] gets through; no second connection while connected; after connection_lost a new
// connection arrives within 3 s.
#[tokio::test]
async fn peer_dialer_retries_until_peer_appears_then_reconnects() {
    let gate = NetworkGate::new(true);
    // Reserve a port, then close it so the first attempts are refused.
    let port = Listener::bind(any_port()).await.unwrap().port();
    let ep = Endpoint::new("127.0.0.1", port).unwrap();
    let cfg = DialerConfig {
        connect_timeout: Duration::from_millis(500),
        backoff: Backoff::new(Duration::from_millis(20), Duration::from_millis(80)),
        ..Default::default()
    };
    let (dialer, mut conns) = PeerDialer::spawn(vec![ep], gate.clone(), cfg);
    let mut st = dialer.status_watch();
    st.wait_for(|s| matches!(s, DialerStatus::BackingOff { attempt, .. } if *attempt >= 2))
        .await
        .unwrap();

    let l = Listener::bind(format!("127.0.0.1:{port}").parse().unwrap())
        .await
        .unwrap();
    let mut c = tokio::time::timeout(Duration::from_secs(3), conns.recv())
        .await
        .unwrap()
        .unwrap();
    let mut s = l.accept().await.unwrap();
    assert_eq!(dialer.status(), DialerStatus::Connected);
    c.sender.send(vec![9]).await.unwrap();
    assert_eq!(s.receiver.recv().await.unwrap(), Some(vec![9]));

    // While connected it does not dial again.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(conns.try_recv().is_err());

    // After the owner reports the loss it reconnects.
    drop(c);
    dialer.connection_lost();
    let _c2 = tokio::time::timeout(Duration::from_secs(3), conns.recv())
        .await
        .unwrap()
        .unwrap();
    let _s2 = l.accept().await.unwrap();
    dialer.shutdown().await;
}

// TC40: the dialer does nothing while sync is not allowed, and starts when it is.
// Case: PeerDialer with the gate closed is given an endpoint via set_endpoints; then the gate opens.
// Expected: while closed status is Idle, no connection is produced and the listener accepts nothing in
// 100 ms; once open a connection arrives within 3 s and is accepted.
#[tokio::test]
async fn peer_dialer_obeys_the_gate_and_endpoint_updates() {
    let gate = NetworkGate::new(false);
    let l = Listener::bind(any_port()).await.unwrap();
    let ep = Endpoint::new("127.0.0.1", l.port()).unwrap();
    let (dialer, mut conns) = PeerDialer::spawn(vec![], gate.clone(), DialerConfig::default());

    dialer.set_endpoints(vec![ep]);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(dialer.status(), DialerStatus::Idle);
    assert!(conns.try_recv().is_err());
    let accept = tokio::time::timeout(Duration::from_millis(100), l.accept()).await;
    assert!(
        accept.is_err(),
        "nothing may connect while the gate is closed"
    );

    gate.set_allowed(true);
    let _c = tokio::time::timeout(Duration::from_secs(3), conns.recv())
        .await
        .unwrap()
        .unwrap();
    let _s = l.accept().await.unwrap();
}

// Case: PeerDialer gets a dead endpoint first and a live listener second.
// Expected: a connection arrives within 3 s and its peer port is the live listener's port.
#[tokio::test]
async fn peer_dialer_tries_each_endpoint() {
    let gate = NetworkGate::new(true);
    let dead = Listener::bind(any_port()).await.unwrap().port();
    let l = Listener::bind(any_port()).await.unwrap();
    let eps = vec![
        Endpoint::new("127.0.0.1", dead).unwrap(),
        Endpoint::new("127.0.0.1", l.port()).unwrap(),
    ];
    let (_dialer, mut conns) = PeerDialer::spawn(eps, gate, DialerConfig::default());
    let c = tokio::time::timeout(Duration::from_secs(3), conns.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(c.peer_addr.port(), l.port());
}

// Bonjour hands over mDNS host names (`Studio-Mac.local`), not IPs: the dialer resolves names
// through the OS resolver. `localhost` stands in for a `.local` name here; a listener on the
// dual-stack wildcard accepts whichever address family the name resolves to first.
// Case: PeerDialer is given "localhost:<port>" (a host name, not an IP).
// Expected: the endpoint host is "localhost" with no socket_addr; a connection arrives within 3 s
// and [4, 2] reaches the listener.
#[tokio::test]
async fn peer_dialer_resolves_host_names() {
    let gate = NetworkGate::new(true);
    let l = match Listener::bind("[::]:0".parse().unwrap()).await {
        Ok(l) => l,
        Err(_) => Listener::bind(any_port()).await.unwrap(),
    };
    let ep: Endpoint = format!("localhost:{}", l.port()).parse().unwrap();
    assert_eq!(ep.host, "localhost");
    assert!(ep.socket_addr().is_none(), "a name, not an IP literal");
    let (_dialer, mut conns) = PeerDialer::spawn(vec![ep], gate, DialerConfig::default());
    let mut c = tokio::time::timeout(Duration::from_secs(3), conns.recv())
        .await
        .unwrap()
        .unwrap();
    let mut s = l.accept().await.unwrap();
    c.sender.send(vec![4, 2]).await.unwrap();
    assert_eq!(s.receiver.recv().await.unwrap(), Some(vec![4, 2]));
}
