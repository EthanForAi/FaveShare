//! Back-off sequences and jitter, the network gate, and `host:port` endpoint parsing.

use lp_model::CoreError;
use lp_net::{Backoff, Endpoint, NetworkGate};
use std::collections::HashSet;
use std::net::SocketAddr;
use std::time::Duration;

const MS: fn(u64) -> Duration = Duration::from_millis;

// ================================================================== Backoff

#[test]
fn default_backoff_is_250_ms_doubling_to_30_s() {
    // Case: Backoff::default() with jitter switched off, 10 delays.
    // Expected: 250, 500, 1000, 2000, 4000, 8000, 16000 ms, then 30 s (cap) three times.
    let mut b = Backoff::default().with_jitter(0.0);
    let got: Vec<Duration> = (0..10).map(|_| b.next_delay()).collect();
    let want: Vec<Duration> = [250, 500, 1000, 2000, 4000, 8000, 16_000, 30_000, 30_000, 30_000]
        .into_iter()
        .map(MS)
        .collect();
    assert_eq!(got, want);
}

#[test]
fn default_backoff_has_30_percent_jitter() {
    // Case: Backoff::default(), random draws 0.0, 1.0 and 0.5 on the first three attempts.
    // Expected: 250 ms (no reduction); 500 ms × 0.7 = 350 ms; 1000 ms × 0.85 = 850 ms.
    let mut b = Backoff::default();
    assert_eq!(b.next_delay_with(0.0), MS(250));
    assert_eq!(b.next_delay_with(1.0), MS(350));
    assert_eq!(b.next_delay_with(0.5), MS(850));
}

#[test]
fn nominal_delay_table() {
    // Case: base 100 ms, cap 1 s, factor 2; attempts 0..=5 and very large attempt numbers.
    // Expected: 100, 200, 400, 800 ms, then the cap.
    let b = Backoff::new(MS(100), MS(1000));
    let rows = [
        (0u32, 100u64),
        (1, 200),
        (2, 400),
        (3, 800),
        (4, 1000),
        (5, 1000),
        (64, 1000),
        (1024, 1000),
        (1025, 1000),
        (u32::MAX, 1000),
    ];
    for (attempt, want_ms) in rows {
        assert_eq!(b.nominal(attempt), MS(want_ms), "attempt {attempt}");
    }
}

#[test]
fn nominal_does_not_depend_on_or_change_the_attempt_counter() {
    // Case: call nominal(3) before and after handing out delays.
    // Expected: 800 ms both times; attempt() only counts next_delay calls.
    let mut b = Backoff::new(MS(100), MS(10_000)).with_jitter(0.0);
    assert_eq!(b.nominal(3), MS(800));
    assert_eq!(b.attempt(), 0);
    b.next_delay();
    b.next_delay();
    assert_eq!(b.nominal(3), MS(800));
    assert_eq!(b.attempt(), 2);
}

#[test]
fn delay_exactly_at_the_cap_and_just_below() {
    // Case: base 100 ms with cap 400 ms (reached exactly at attempt 2) and cap 399 ms.
    // Expected: 100, 200, 400, 400 and 100, 200, 399, 399.
    let mut at = Backoff::new(MS(100), MS(400)).with_jitter(0.0);
    let got: Vec<_> = (0..4).map(|_| at.next_delay()).collect();
    assert_eq!(got, [MS(100), MS(200), MS(400), MS(400)]);
    let mut below = Backoff::new(MS(100), MS(399)).with_jitter(0.0);
    let got: Vec<_> = (0..4).map(|_| below.next_delay()).collect();
    assert_eq!(got, [MS(100), MS(200), MS(399), MS(399)]);
}

#[test]
fn cap_below_base_is_raised_to_the_base() {
    // Case: base 500 ms, cap 10 ms.
    // Expected: every delay is 500 ms.
    let mut b = Backoff::new(MS(500), MS(10)).with_jitter(0.0);
    for i in 0..5 {
        assert_eq!(b.next_delay(), MS(500), "attempt {i}");
    }
}

#[test]
fn base_equal_to_cap_gives_a_constant_delay() {
    // Case: base = cap = 1 s.
    // Expected: 1 s every time.
    let mut b = Backoff::new(MS(1000), MS(1000)).with_jitter(0.0);
    for _ in 0..5 {
        assert_eq!(b.next_delay(), MS(1000));
    }
}

#[test]
fn zero_base_gives_zero_delays() {
    // Case: base 0 with cap 0, and base 0 with cap 1 s.
    // Expected: every delay is zero (0 × 2^n stays 0).
    for cap in [Duration::ZERO, MS(1000)] {
        let mut b = Backoff::new(Duration::ZERO, cap).with_jitter(0.0);
        for _ in 0..5 {
            assert_eq!(b.next_delay(), Duration::ZERO, "cap {cap:?}");
        }
    }
}

#[test]
fn growth_factor_table() {
    // Case: base 100 ms, cap 100 s, different factors; nominal delay at attempts 0..=3.
    // Expected: factor 3 → 100, 300, 900, 2700; factor 1.5 → 100, 150, 225, 337.5;
    // factor 1 → constant; factors below 1 are raised to 1; NaN and infinity fall back to 2.
    let rows: [(&str, f64, [f64; 4]); 7] = [
        ("3", 3.0, [100.0, 300.0, 900.0, 2700.0]),
        ("1.5", 1.5, [100.0, 150.0, 225.0, 337.5]),
        ("1", 1.0, [100.0, 100.0, 100.0, 100.0]),
        ("0.5 -> 1", 0.5, [100.0, 100.0, 100.0, 100.0]),
        ("-2 -> 1", -2.0, [100.0, 100.0, 100.0, 100.0]),
        ("NaN -> 2", f64::NAN, [100.0, 200.0, 400.0, 800.0]),
        ("inf -> 2", f64::INFINITY, [100.0, 200.0, 400.0, 800.0]),
    ];
    for (label, factor, want) in rows {
        let b = Backoff::new(MS(100), MS(100_000)).with_factor(factor);
        for (attempt, want_ms) in want.iter().enumerate() {
            let got = b.nominal(attempt as u32).as_secs_f64() * 1000.0;
            assert!(
                (got - want_ms).abs() < 1e-6,
                "factor {label}, attempt {attempt}: got {got} ms, want {want_ms} ms"
            );
        }
    }
}

#[test]
fn a_huge_factor_reaches_the_cap_at_once_and_never_exceeds_it() {
    // Case: base 1 ms, cap 30 s, factor 1e300; 50 delays without jitter.
    // Expected: 1 ms first, then exactly 30 s every time.
    let mut b = Backoff::new(MS(1), MS(30_000))
        .with_factor(1e300)
        .with_jitter(0.0);
    assert_eq!(b.next_delay(), MS(1));
    for i in 1..50 {
        assert_eq!(b.next_delay(), MS(30_000), "attempt {i}");
    }
}

#[test]
fn jitter_fraction_table() {
    // Case: constant nominal 1 s (base = cap), different jitter settings, random draw 1.0
    // (the largest reduction) and 0.0 (none).
    // Expected: draw 0 always gives 1 s; draw 1 gives 1 s × (1 − jitter), with jitter clamped
    // to 0..=1 and NaN / infinity treated as 0.
    let rows: [(&str, f64, u64); 8] = [
        ("0", 0.0, 1000),
        ("0.1", 0.1, 900),
        ("0.3", 0.3, 700),
        ("1", 1.0, 0),
        ("2 -> 1", 2.0, 0),
        ("-0.5 -> 0", -0.5, 1000),
        ("NaN -> 0", f64::NAN, 1000),
        ("inf -> 0", f64::INFINITY, 1000),
    ];
    for (label, jitter, want_at_one) in rows {
        let mut b = Backoff::new(MS(1000), MS(1000)).with_jitter(jitter);
        assert_eq!(b.next_delay_with(0.0), MS(1000), "jitter {label}, draw 0");
        assert_eq!(b.next_delay_with(1.0), MS(want_at_one), "jitter {label}, draw 1");
    }
}

#[test]
fn random_draw_outside_zero_to_one_is_clamped() {
    // Case: jitter 0.5 on a constant 1 s delay; draws 5.0, −3.0, NaN, +∞, −∞.
    // Expected: 5.0 counts as 1 (500 ms); −3.0 as 0 (1 s); non-finite draws as 0 (1 s).
    let mut b = Backoff::new(MS(1000), MS(1000)).with_jitter(0.5);
    assert_eq!(b.next_delay_with(5.0), MS(500));
    assert_eq!(b.next_delay_with(-3.0), MS(1000));
    assert_eq!(b.next_delay_with(f64::NAN), MS(1000));
    assert_eq!(b.next_delay_with(f64::INFINITY), MS(1000));
    assert_eq!(b.next_delay_with(f64::NEG_INFINITY), MS(1000));
    assert_eq!(b.attempt(), 5);
}

#[test]
fn random_jitter_stays_between_70_and_100_percent_of_each_nominal_delay() {
    // Case: default jitter (30 %), base 100 ms, cap 1 s; 300 sequences of 6 random delays.
    // Expected: the n-th delay lies in [0.7 × nominal(n), nominal(n)] and never above the cap.
    for _ in 0..300 {
        let mut b = Backoff::new(MS(100), MS(1000));
        for attempt in 0..6u32 {
            let nominal = b.nominal(attempt);
            let d = b.next_delay();
            assert!(
                d >= nominal.mul_f64(0.7) && d <= nominal && d <= MS(1000),
                "attempt {attempt}: {d:?} not in [{:?}, {nominal:?}]",
                nominal.mul_f64(0.7)
            );
        }
    }
}

#[test]
fn random_jitter_actually_varies() {
    // Case: 200 first delays from fresh default back-offs.
    // Expected: more than one distinct value (two devices do not retry in lock-step).
    let distinct: HashSet<Duration> = (0..200).map(|_| Backoff::default().next_delay()).collect();
    assert!(distinct.len() > 1);
}

#[test]
fn attempt_counts_delays_and_reset_starts_the_sequence_again() {
    // Case: three delays, reset, two delays; reset on a fresh back-off.
    // Expected: attempt() goes 0,1,2,3 → 0 → 1,2; the sequence after reset restarts at base;
    // resetting twice or before any delay is harmless.
    let mut b = Backoff::new(MS(100), MS(10_000)).with_jitter(0.0);
    b.reset();
    assert_eq!(b.attempt(), 0);
    assert_eq!(
        [b.next_delay(), b.next_delay(), b.next_delay()],
        [MS(100), MS(200), MS(400)]
    );
    assert_eq!(b.attempt(), 3);
    b.reset();
    b.reset();
    assert_eq!(b.attempt(), 0);
    assert_eq!([b.next_delay(), b.next_delay()], [MS(100), MS(200)]);
    assert_eq!(b.attempt(), 2);
}

#[test]
fn reset_after_reaching_the_cap_returns_to_the_base() {
    // Case: 10 delays (well past the cap), reset.
    // Expected: the next delay is the base again, not the cap.
    let mut b = Backoff::new(MS(100), MS(1000)).with_jitter(0.0);
    for _ in 0..10 {
        b.next_delay();
    }
    assert_eq!(b.next_delay(), MS(1000));
    b.reset();
    assert_eq!(b.next_delay(), MS(100));
}

#[test]
fn a_cloned_backoff_keeps_its_position_and_then_runs_independently() {
    // Case: two delays, clone, then advance only the clone.
    // Expected: the clone continues at attempt 2 (400 ms); the original is still at attempt 2.
    let mut a = Backoff::new(MS(100), MS(10_000)).with_jitter(0.0);
    a.next_delay();
    a.next_delay();
    let mut b = a.clone();
    assert_eq!(b.next_delay(), MS(400));
    assert_eq!(b.attempt(), 3);
    assert_eq!(a.attempt(), 2);
    assert_eq!(a.next_delay(), MS(400));
}

// ================================================================== NetworkGate

/// Polls `fut` exactly once and reports whether it is still pending.
async fn is_pending<F: std::future::Future>(fut: F) -> bool {
    tokio::select! {
        biased;
        _ = fut => false,
        _ = std::future::ready(()) => true,
    }
}

#[tokio::test]
async fn gate_starts_in_the_given_state() {
    // Case: NetworkGate::new(true) and ::new(false).
    // Expected: is_allowed() returns the initial value.
    assert!(NetworkGate::new(true).is_allowed());
    assert!(!NetworkGate::new(false).is_allowed());
}

#[tokio::test]
async fn set_allowed_changes_the_value_for_every_clone() {
    // Case: clone a closed gate, open it through the clone, close through the original.
    // Expected: both handles always read the same value.
    let a = NetworkGate::new(false);
    let b = a.clone();
    b.set_allowed(true);
    assert!(a.is_allowed() && b.is_allowed());
    a.set_allowed(false);
    assert!(!a.is_allowed() && !b.is_allowed());
}

#[tokio::test]
async fn subscribers_are_notified_only_on_a_real_change() {
    // Case: subscribe to an open gate; set true again (no change); set false; set false again.
    // Expected: no notification for the repeated values; exactly one for the change.
    let gate = NetworkGate::new(true);
    let mut rx = gate.subscribe();
    assert!(*rx.borrow());
    gate.set_allowed(true);
    assert!(!rx.has_changed().unwrap());
    gate.set_allowed(false);
    assert!(rx.has_changed().unwrap());
    assert!(!*rx.borrow_and_update());
    gate.set_allowed(false);
    assert!(!rx.has_changed().unwrap());
}

#[tokio::test]
async fn a_new_subscriber_sees_the_current_value_without_a_pending_change() {
    // Case: toggle the gate, then subscribe.
    // Expected: the receiver reads the current value (false) and has no unseen change.
    let gate = NetworkGate::new(true);
    gate.set_allowed(false);
    let rx = gate.subscribe();
    assert!(!*rx.borrow());
    assert!(!rx.has_changed().unwrap());
}

#[tokio::test]
async fn closed_and_opened_resolve_at_once_when_already_in_that_state() {
    // Case: closed() on a closed gate; opened() on an open gate.
    // Expected: both resolve on the first poll.
    assert!(!is_pending(NetworkGate::new(false).closed()).await);
    assert!(!is_pending(NetworkGate::new(true).opened()).await);
}

#[tokio::test]
async fn closed_and_opened_wait_while_in_the_other_state() {
    // Case: closed() on an open gate; opened() on a closed gate.
    // Expected: pending.
    assert!(is_pending(NetworkGate::new(true).closed()).await);
    assert!(is_pending(NetworkGate::new(false).opened()).await);
}

#[tokio::test]
async fn closed_resolves_when_the_gate_closes() {
    // Case: a task waits on closed() of an open gate; setting true again does not wake it;
    // setting false does.
    // Expected: the waiter finishes only after set_allowed(false).
    let gate = NetworkGate::new(true);
    let g = gate.clone();
    let (started_tx, started_rx) = tokio::sync::oneshot::channel();
    let waiter = tokio::spawn(async move {
        let fut = g.closed();
        tokio::pin!(fut);
        assert!(is_pending(&mut fut).await);
        started_tx.send(()).unwrap();
        fut.await;
    });
    started_rx.await.unwrap();
    gate.set_allowed(true);
    tokio::task::yield_now().await;
    assert!(!waiter.is_finished());
    gate.set_allowed(false);
    tokio::time::timeout(Duration::from_secs(5), waiter)
        .await
        .expect("closed() must resolve after the gate closes")
        .unwrap();
}

#[tokio::test]
async fn every_waiter_wakes_on_a_transition() {
    // Case: 20 tasks wait on opened() of a closed gate (through clones); the gate opens once.
    // Expected: all 20 finish.
    let gate = NetworkGate::new(false);
    let waiters: Vec<_> = (0..20)
        .map(|_| {
            let g = gate.clone();
            tokio::spawn(async move { g.opened().await })
        })
        .collect();
    tokio::task::yield_now().await;
    gate.set_allowed(true);
    for w in waiters {
        tokio::time::timeout(Duration::from_secs(5), w)
            .await
            .expect("waiter must wake")
            .unwrap();
    }
}

#[tokio::test]
async fn gate_can_cycle_open_closed_open() {
    // Case: closed → open → closed → open, awaiting each transition from a waiter.
    // Expected: opened(), closed(), opened() each resolve after the matching set_allowed.
    let gate = NetworkGate::new(false);
    for (i, target) in [true, false, true].into_iter().enumerate() {
        let g = gate.clone();
        let waiter = tokio::spawn(async move {
            if target {
                g.opened().await
            } else {
                g.closed().await
            }
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished(), "step {i}: must wait for the change");
        gate.set_allowed(target);
        tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .unwrap_or_else(|_| panic!("step {i}: waiter must wake"))
            .unwrap();
        assert_eq!(gate.is_allowed(), target);
    }
}

#[tokio::test]
async fn a_subscriber_outlives_other_clones_of_the_gate() {
    // Case: subscribe, drop one clone of the gate, change through the remaining clone.
    // Expected: the subscriber still sees the change.
    let gate = NetworkGate::new(true);
    let other = gate.clone();
    let mut rx = gate.subscribe();
    drop(gate);
    other.set_allowed(false);
    rx.changed().await.unwrap();
    assert!(!*rx.borrow());
}

// ================================================================== Endpoint: parsing

fn ep(host: &str, port: u16) -> Endpoint {
    Endpoint {
        host: host.into(),
        port,
    }
}

#[test]
fn parse_valid_endpoints() {
    // Case: every accepted text form.
    // Expected: the host and port in each row.
    let rows: [(&str, &str, u16); 16] = [
        ("192.168.1.20:52011", "192.168.1.20", 52011),
        ("0.0.0.0:1", "0.0.0.0", 1),
        ("255.255.255.255:65535", "255.255.255.255", 65535),
        ("localhost:8080", "localhost", 8080),
        ("Wens-Mac.local:7000", "Wens-Mac.local", 7000),
        ("my_host-01.lan:1", "my_host-01.lan", 1),
        ("a:1", "a", 1),
        ("[::1]:80", "::1", 80),
        ("[::]:80", "::", 80),
        ("[2001:db8::1]:443", "2001:db8::1", 443),
        ("[2001:0db8:0000:0000:0000:0000:0000:0001]:443", "2001:0db8:0000:0000:0000:0000:0000:0001", 443),
        ("[::ffff:192.168.1.1]:80", "::ffff:192.168.1.1", 80),
        ("[fe80::1%en0]:5000", "fe80::1%en0", 5000),
        ("[fe80::1%12]:5000", "fe80::1%12", 5000),
        // Surrounding whitespace is trimmed.
        ("  10.0.0.1:80\t\n", "10.0.0.1", 80),
        // The port may have leading zeros.
        ("host:00080", "host", 80),
    ];
    for (text, host, port) in rows {
        assert_eq!(text.parse::<Endpoint>(), Ok(ep(host, port)), "{text:?}");
    }
}

#[test]
fn parse_keeps_host_case_and_non_ascii_names() {
    // Case: an upper-case name and an internationalised name.
    // Expected: stored exactly as typed.
    assert_eq!(
        "STUDIO.Local:80".parse::<Endpoint>(),
        Ok(ep("STUDIO.Local", 80))
    );
    assert_eq!(
        "书房的Mac.local:80".parse::<Endpoint>(),
        Ok(ep("书房的Mac.local", 80))
    );
}

#[test]
fn parse_port_boundaries() {
    // Case: ports 0, 1, 65535, 65536 and other non-ports, on a name and on an IPv6 literal.
    // Expected: 1 and 65535 parse; everything else fails with
    // Invalid("port must be a number from 1 to 65535").
    let bad_port = Err(CoreError::Invalid(
        "port must be a number from 1 to 65535".into(),
    ));
    assert_eq!("h:1".parse::<Endpoint>(), Ok(ep("h", 1)));
    assert_eq!("h:65535".parse::<Endpoint>(), Ok(ep("h", 65535)));
    assert_eq!("[::1]:1".parse::<Endpoint>(), Ok(ep("::1", 1)));
    assert_eq!("[::1]:65535".parse::<Endpoint>(), Ok(ep("::1", 65535)));
    for port in [
        "", "0", "00", "65536", "99999", "4294967297", "-1", "80a", "a80", " 80", "8 0", "0x50",
        "8.0", "http", "٨٠",
    ] {
        assert_eq!(
            format!("h:{port}").parse::<Endpoint>(),
            bad_port,
            "name with port {port:?}"
        );
        assert_eq!(
            format!("[::1]:{port}").parse::<Endpoint>(),
            bad_port,
            "IPv6 with port {port:?}"
        );
    }
}

#[test]
fn parse_rejects_malformed_input_with_a_specific_message() {
    // Case: every malformed shape.
    // Expected: CoreError::Invalid with the message in each row.
    let rows: [(&str, &str); 22] = [
        ("", "expected host:port"),
        ("   ", "expected host:port"),
        ("host", "expected host:port"),
        ("192.168.1.1", "expected host:port"),
        (":80", "empty host"),
        ("::1:80", "IPv6 addresses must be written as [addr]:port"),
        ("2001:db8::1:443", "IPv6 addresses must be written as [addr]:port"),
        ("1.2.3.4:80:90", "IPv6 addresses must be written as [addr]:port"),
        ("http://host:80", "IPv6 addresses must be written as [addr]:port"),
        ("[::1]", "missing port after IPv6 address"),
        ("[::1]80", "missing port after IPv6 address"),
        ("[::1] :80", "missing port after IPv6 address"),
        ("[::1", "missing ']' in IPv6 address"),
        ("[::1:80", "missing ']' in IPv6 address"),
        ("[nope]:80", "not an IPv6 address"),
        ("[1.2.3.4]:80", "not an IPv6 address"),
        ("[]:80", "not an IPv6 address"),
        ("[%en0]:80", "not an IPv6 address"),
        ("a b:80", "host contains invalid characters"),
        ("a/b:80", "host contains invalid characters"),
        ("user@host:80", "host contains invalid characters"),
        ("[fe80::1%en 0]:80", "host contains invalid characters"),
    ];
    for (text, msg) in rows {
        assert_eq!(
            text.parse::<Endpoint>(),
            Err(CoreError::Invalid(msg.into())),
            "{text:?}"
        );
    }
}

#[test]
fn parse_rejects_control_characters_and_brackets_inside_the_host() {
    // Case: a tab, a NUL, a newline and stray brackets inside the host part.
    // Expected: Invalid("host contains invalid characters").
    for text in ["a\tb:80", "a\u{0}b:80", "a\nb:80", "ho]st:80", "ho[st:80", "a\u{a0}b:80"] {
        assert_eq!(
            text.parse::<Endpoint>(),
            Err(CoreError::Invalid(
                "host contains invalid characters".into()
            )),
            "{text:?}"
        );
    }
}

#[test]
fn host_length_boundary_is_253_bytes() {
    // Case: hosts of 253 and 254 characters, through new() and through parsing.
    // Expected: 253 accepted; 254 fails with Invalid("host name too long").
    let ok = "x".repeat(253);
    let long = "x".repeat(254);
    assert_eq!(Endpoint::new(ok.clone(), 1), Ok(ep(&ok, 1)));
    assert_eq!(format!("{ok}:1").parse::<Endpoint>(), Ok(ep(&ok, 1)));
    let too_long = Err(CoreError::Invalid("host name too long".into()));
    assert_eq!(Endpoint::new(long.clone(), 1), too_long);
    assert_eq!(format!("{long}:1").parse::<Endpoint>(), too_long);
}

#[test]
fn new_validates_host_and_port() {
    // Case: Endpoint::new with an empty host, port 0, an invalid character, and valid input
    // given as &str and String.
    // Expected: Invalid("empty host"); Invalid("port must not be 0");
    // Invalid("host contains invalid characters"); Ok for valid input.
    assert_eq!(
        Endpoint::new("", 80),
        Err(CoreError::Invalid("empty host".into()))
    );
    assert_eq!(
        Endpoint::new("host", 0),
        Err(CoreError::Invalid("port must not be 0".into()))
    );
    assert_eq!(
        Endpoint::new("ho st", 80),
        Err(CoreError::Invalid(
            "host contains invalid characters".into()
        ))
    );
    assert_eq!(Endpoint::new("host", 80), Ok(ep("host", 80)));
    assert_eq!(Endpoint::new(String::from("::1"), 80), Ok(ep("::1", 80)));
    assert_eq!(Endpoint::new("h", 65535), Ok(ep("h", 65535)));
}

#[test]
fn a_plus_sign_before_the_port_is_tolerated() {
    // Case: "host:+80".
    // Expected: (characterization) parses as port 80 — Rust's integer parser accepts a leading
    // '+'. Harmless leniency for hand-typed addresses.
    assert_eq!("host:+80".parse::<Endpoint>(), Ok(ep("host", 80)));
}

// ================================================================== Endpoint: display, addresses

#[test]
fn display_brackets_only_ipv6_hosts() {
    // Case: an IPv4 literal, a name, an IPv6 literal, a scoped IPv6 literal.
    // Expected: "host:port" or "[v6]:port".
    assert_eq!(ep("10.0.0.1", 1).to_string(), "10.0.0.1:1");
    assert_eq!(ep("mac.local", 65535).to_string(), "mac.local:65535");
    assert_eq!(ep("::1", 80).to_string(), "[::1]:80");
    assert_eq!(ep("fe80::1%en0", 5000).to_string(), "[fe80::1%en0]:5000");
}

#[test]
fn display_and_parse_are_inverse() {
    // Case: canonical texts of every form.
    // Expected: parse(text).to_string() == text and parse(to_string(e)) == e.
    for text in [
        "10.0.0.1:1",
        "mac.local:65535",
        "[::1]:9",
        "[2001:db8::1]:443",
        "[fe80::1%en0]:5000",
        "书房的Mac.local:80",
    ] {
        let e: Endpoint = text.parse().unwrap();
        assert_eq!(e.to_string(), text);
        assert_eq!(e.to_string().parse::<Endpoint>(), Ok(e));
    }
}

#[test]
fn from_socket_addr_keeps_address_and_port() {
    // Case: an IPv4 and an IPv6 socket address.
    // Expected: host is the bare IP text, port kept; Display adds brackets for IPv6; and
    // socket_addr() gives the original address back.
    let v4: SocketAddr = "192.168.7.9:4000".parse().unwrap();
    let v6: SocketAddr = "[2001:db8::7]:4001".parse().unwrap();
    assert_eq!(Endpoint::from(v4), ep("192.168.7.9", 4000));
    assert_eq!(Endpoint::from(v6), ep("2001:db8::7", 4001));
    assert_eq!(Endpoint::from(v6).to_string(), "[2001:db8::7]:4001");
    assert_eq!(Endpoint::from(v4).socket_addr(), Some(v4));
    assert_eq!(Endpoint::from(v6).socket_addr(), Some(v6));
}

#[test]
fn socket_addr_is_some_only_for_unscoped_ip_literals() {
    // Case: IPv4 literal, IPv6 literal, scoped IPv6 literal, host name, a number-like name.
    // Expected: Some for the first two; None for the rest.
    assert_eq!(
        ep("127.0.0.1", 9).socket_addr(),
        Some("127.0.0.1:9".parse().unwrap())
    );
    assert_eq!(ep("::1", 9).socket_addr(), Some("[::1]:9".parse().unwrap()));
    assert_eq!(ep("fe80::1%en0", 9).socket_addr(), None);
    assert_eq!(ep("mac.local", 9).socket_addr(), None);
    assert_eq!(ep("1.2.3", 9).socket_addr(), None);
    assert_eq!(ep("256.1.1.1", 9).socket_addr(), None);
}

#[test]
fn endpoints_compare_and_hash_by_exact_host_text_and_port() {
    // Case: equal endpoints; same host different port; same name in different case.
    // Expected: a set of the four holds three (host text is compared as typed).
    let set: HashSet<Endpoint> = [
        ep("mac.local", 1),
        ep("mac.local", 1),
        ep("mac.local", 2),
        ep("Mac.local", 1),
    ]
    .into_iter()
    .collect();
    assert_eq!(set.len(), 3);
    assert_ne!(ep("mac.local", 1), ep("Mac.local", 1));
}

// ================================================================== Endpoint: resolve

#[tokio::test]
async fn resolve_returns_ip_literals_without_a_lookup() {
    // Case: IPv4 and IPv6 literals.
    // Expected: exactly that one address with the port.
    assert_eq!(
        ep("127.0.0.1", 9).resolve().await,
        Ok(vec!["127.0.0.1:9".parse::<SocketAddr>().unwrap()])
    );
    assert_eq!(
        ep("::1", 65535).resolve().await,
        Ok(vec!["[::1]:65535".parse::<SocketAddr>().unwrap()])
    );
    assert_eq!(
        ep("192.0.2.200", 1).resolve().await,
        Ok(vec!["192.0.2.200:1".parse::<SocketAddr>().unwrap()])
    );
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn resolve_handles_a_scoped_ipv6_literal_through_the_os_resolver() {
    // Case: "::1%lo0" (a zone id, as Bonjour gives for link-local addresses) on macOS.
    // Expected: one or more IPv6 loopback addresses with the requested port.
    let addrs = ep("::1%lo0", 4242).resolve().await.unwrap();
    assert!(!addrs.is_empty());
    for a in &addrs {
        assert!(a.is_ipv6() && a.ip().is_loopback(), "{a}");
        assert_eq!(a.port(), 4242);
    }
}
