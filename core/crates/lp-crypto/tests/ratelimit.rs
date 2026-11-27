//! Join attempt limits: per-address lockout windows, doubling, forgetting, reset on success,
//! the global sliding window, and their boundaries.

use lp_crypto::{Clock, ManualClock, RateLimitConfig, RateLimiter, SystemClock};
use lp_model::CoreError;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

const SECS: fn(u64) -> Duration = Duration::from_secs;
const MS: fn(u64) -> Duration = Duration::from_millis;

fn ip(n: u8) -> IpAddr {
    IpAddr::from([192, 168, 1, n])
}

fn locked(retry_after_secs: u64) -> Result<(), CoreError> {
    Err(CoreError::TooManyAttempts { retry_after_secs })
}

fn product() -> (Arc<ManualClock>, RateLimiter) {
    let clock = Arc::new(ManualClock::new());
    (
        clock.clone(),
        RateLimiter::new(RateLimitConfig::default(), clock),
    )
}

/// Per-address limits only (the global cap is out of the way): 3 failures per lockout,
/// 10 s base lockout doubling to 80 s, forgotten after 1 000 s.
fn per_address() -> (Arc<ManualClock>, RateLimiter) {
    let clock = Arc::new(ManualClock::new());
    let cfg = RateLimitConfig {
        failures_per_lockout: 3,
        base_lockout: SECS(10),
        max_lockout: SECS(80),
        forget_after: SECS(1000),
        global_failures: 1_000_000,
        global_window: SECS(3600),
    };
    (clock.clone(), RateLimiter::new(cfg, clock))
}

/// Global limit only: 5 failures per 100 s; addresses never lock on their own.
fn global_only() -> (Arc<ManualClock>, RateLimiter) {
    let clock = Arc::new(ManualClock::new());
    let cfg = RateLimitConfig {
        failures_per_lockout: 1_000_000,
        base_lockout: SECS(10),
        max_lockout: SECS(80),
        forget_after: SECS(100_000),
        global_failures: 5,
        global_window: SECS(100),
    };
    (clock.clone(), RateLimiter::new(cfg, clock))
}

fn fail_n(rl: &RateLimiter, addr: IpAddr, n: usize) {
    for i in 0..n {
        assert_eq!(rl.begin(addr), Ok(()), "failure {i} must be allowed");
    }
}

// ------------------------------------------------------------------ clocks and configuration

#[test]
fn product_limits() {
    // Case: RateLimitConfig::default().
    // Expected: 5 failures per lockout; 5 min base; 24 h cap; forgotten after 24 h;
    // 20 failures per hour in total.
    let c = RateLimitConfig::default();
    assert_eq!(c.failures_per_lockout, 5);
    assert_eq!(c.base_lockout, SECS(300));
    assert_eq!(c.max_lockout, SECS(86_400));
    assert_eq!(c.forget_after, SECS(86_400));
    assert_eq!(c.global_failures, 20);
    assert_eq!(c.global_window, SECS(3600));
}

#[test]
fn manual_clock_moves_only_when_advanced() {
    // Case: a new manual clock; advance by 1.5 s, by 0, by 999 µs, by 2 ms.
    // Expected: 0; 1500; 1500; 1500 (sub-millisecond steps are dropped); 1502.
    let c = ManualClock::new();
    assert_eq!(c.now_ms(), 0);
    c.advance(MS(1500));
    assert_eq!(c.now_ms(), 1500);
    c.advance(Duration::ZERO);
    assert_eq!(c.now_ms(), 1500);
    c.advance(Duration::from_micros(999));
    assert_eq!(c.now_ms(), 1500);
    c.advance(MS(2));
    assert_eq!(c.now_ms(), 1502);
}

#[test]
fn system_clock_starts_near_zero_and_never_goes_back() {
    // Case: a new SystemClock read twice around a 5 ms sleep.
    // Expected: the first reading is small (under 1 s); the second is at least 5 ms later.
    let c = SystemClock::default();
    let a = c.now_ms();
    std::thread::sleep(MS(5));
    let b = c.now_ms();
    assert!(a < 1000, "{a}");
    assert!(b >= a + 5, "{a} -> {b}");
}

#[test]
fn with_defaults_allows_a_first_attempt() {
    // Case: RateLimiter::with_defaults() (system clock), one check and one attempt.
    // Expected: both allowed.
    let rl = RateLimiter::with_defaults();
    assert_eq!(rl.check(ip(1)), Ok(()));
    assert_eq!(rl.begin(ip(1)), Ok(()));
}

// ------------------------------------------------------------------ per-address lockout

#[test]
fn the_fifth_failure_locks_the_address_not_the_fourth() {
    // Case: product limits; 4 failed attempts, a check, the 5th attempt, a check.
    // Expected: allowed up to and including the 5th attempt; locked for 300 s right after it.
    let (_clock, rl) = product();
    fail_n(&rl, ip(1), 4);
    assert_eq!(rl.check(ip(1)), Ok(()));
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.check(ip(1)), locked(300));
    assert_eq!(rl.begin(ip(1)), locked(300));
}

#[test]
fn check_alone_never_counts_as_an_attempt() {
    // Case: 1 000 checks, then 4 attempts.
    // Expected: everything allowed (checks are free).
    let (_clock, rl) = product();
    for _ in 0..1000 {
        assert_eq!(rl.check(ip(1)), Ok(()));
    }
    fail_n(&rl, ip(1), 4);
    assert_eq!(rl.check(ip(1)), Ok(()));
}

#[test]
fn lockout_ends_exactly_at_its_deadline() {
    // Case: locked for 10 s; check 1 ms before the deadline and exactly at it.
    // Expected: 1 ms before → still locked (retry after 1 s); at the deadline → allowed.
    let (clock, rl) = per_address();
    fail_n(&rl, ip(1), 3);
    clock.advance(MS(9_999));
    assert_eq!(rl.check(ip(1)), locked(1));
    clock.advance(MS(1));
    assert_eq!(rl.check(ip(1)), Ok(()));
}

#[test]
fn retry_after_is_rounded_up_to_whole_seconds() {
    // Case: a 10 s lockout observed with 10 000, 9 999, 9 001, 9 000, 1 001, 1 000 and 1 ms left.
    // Expected: 10, 10, 10, 9, 2, 1, 1 seconds.
    let (clock, rl) = per_address();
    fail_n(&rl, ip(1), 3);
    let mut elapsed = 0u64;
    for (left_ms, want) in [
        (10_000u64, 10u64),
        (9_999, 10),
        (9_001, 10),
        (9_000, 9),
        (1_001, 2),
        (1_000, 1),
        (1, 1),
    ] {
        let at = 10_000 - left_ms;
        clock.advance(MS(at - elapsed));
        elapsed = at;
        assert_eq!(rl.check(ip(1)), locked(want), "{left_ms} ms left");
    }
}

#[test]
fn attempts_refused_during_a_lockout_are_not_counted() {
    // Case: locked address tries 50 more times during the lockout; after it ends, 2 attempts.
    // Expected: all 50 refused; the lockout is not extended; after it ends 2 attempts are
    // allowed and the address is not locked (the refused ones did not count as failures).
    let (clock, rl) = per_address();
    fail_n(&rl, ip(1), 3);
    for _ in 0..50 {
        assert_eq!(rl.begin(ip(1)), locked(10));
    }
    clock.advance(SECS(10));
    fail_n(&rl, ip(1), 2);
    assert_eq!(rl.check(ip(1)), Ok(()));
}

#[test]
fn each_further_lockout_doubles_up_to_the_cap() {
    // Case: 3 failures per lockout, base 10 s, cap 80 s; six lockouts in a row, each started
    // as soon as the previous one ended.
    // Expected: 10, 20, 40, 80, 80, 80 seconds.
    let (clock, rl) = per_address();
    for (round, want) in [10u64, 20, 40, 80, 80, 80].into_iter().enumerate() {
        fail_n(&rl, ip(1), 3);
        assert_eq!(rl.check(ip(1)), locked(want), "lockout {round}");
        clock.advance(SECS(want));
        assert_eq!(rl.check(ip(1)), Ok(()), "after lockout {round}");
    }
}

#[test]
fn product_lockouts_double_from_5_minutes() {
    // Case: product per-address limits (global cap lifted); four lockouts in a row.
    // Expected: 300, 600, 1 200, 2 400 seconds.
    let clock = Arc::new(ManualClock::new());
    let cfg = RateLimitConfig {
        global_failures: 1_000_000,
        ..Default::default()
    };
    let rl = RateLimiter::new(cfg, clock.clone());
    for want in [300u64, 600, 1200, 2400] {
        fail_n(&rl, ip(1), 5);
        assert_eq!(rl.check(ip(1)), locked(want));
        clock.advance(SECS(want));
    }
}

#[test]
fn many_lockouts_never_overflow_and_stay_at_the_cap() {
    // Case: 1 failure per lockout, base 1 ms, cap 1 h, never forgotten; 100 lockouts in a row.
    // Expected: no panic; every wait is at most 3 600 s; from the 23rd lockout on it is
    // exactly 3 600 s (2^22 ms > 1 h).
    let clock = Arc::new(ManualClock::new());
    let cfg = RateLimitConfig {
        failures_per_lockout: 1,
        base_lockout: MS(1),
        max_lockout: SECS(3600),
        forget_after: SECS(u32::MAX as u64),
        global_failures: 1_000_000,
        global_window: SECS(1),
    };
    let rl = RateLimiter::new(cfg, clock.clone());
    for round in 0..100u32 {
        assert_eq!(rl.begin(ip(1)), Ok(()), "round {round}");
        let Err(CoreError::TooManyAttempts { retry_after_secs }) = rl.check(ip(1)) else {
            panic!("round {round}: must be locked");
        };
        assert!(retry_after_secs <= 3600, "round {round}: {retry_after_secs}");
        if round >= 22 {
            assert_eq!(retry_after_secs, 3600, "round {round}");
        }
        clock.advance(SECS(3600));
    }
}

#[test]
fn failures_below_the_limit_are_forgotten_after_the_quiet_period() {
    // Case: 2 failures (limit 3), then 1 000 s of quiet (the forget period), then 2 more.
    // Expected: no lockout — the old failures were forgotten. Without the quiet period
    // (999.999 s) the third failure locks.
    let (clock, rl) = per_address();
    fail_n(&rl, ip(1), 2);
    clock.advance(SECS(1000));
    fail_n(&rl, ip(1), 2);
    assert_eq!(rl.check(ip(1)), Ok(()));

    let (clock, rl) = per_address();
    fail_n(&rl, ip(2), 2);
    clock.advance(MS(999_999));
    fail_n(&rl, ip(2), 1);
    assert_eq!(rl.check(ip(2)), locked(10));
}

#[test]
fn lockout_history_is_forgotten_after_the_quiet_period() {
    // Case: two lockouts (10 s, 20 s); then 1 000 s without failures; then 3 failures.
    // Expected: the next lockout is 10 s again (not 40 s). Without the quiet period it is 40 s.
    let (clock, rl) = per_address();
    for want in [10u64, 20] {
        fail_n(&rl, ip(1), 3);
        clock.advance(SECS(want));
    }
    clock.advance(SECS(1000));
    fail_n(&rl, ip(1), 3);
    assert_eq!(rl.check(ip(1)), locked(10));

    let (clock, rl) = per_address();
    for want in [10u64, 20] {
        fail_n(&rl, ip(2), 3);
        clock.advance(SECS(want));
    }
    fail_n(&rl, ip(2), 3);
    assert_eq!(rl.check(ip(2)), locked(40));
}

#[test]
fn addresses_are_limited_independently() {
    // Case: one IPv4 address is locked; another IPv4 address and an IPv6 address try.
    // Expected: only the locked address is refused.
    let (_clock, rl) = per_address();
    fail_n(&rl, ip(1), 3);
    assert_eq!(rl.check(ip(1)), locked(10));
    assert_eq!(rl.check(ip(2)), Ok(()));
    let v6: IpAddr = "fe80::1".parse().unwrap();
    assert_eq!(rl.begin(v6), Ok(()));
    fail_n(&rl, ip(2), 2);
    assert_eq!(rl.check(ip(2)), Ok(()));
}

// ------------------------------------------------------------------ success

#[test]
fn success_withdraws_the_attempt_and_clears_earlier_failures() {
    // Case: 2 failures, then an attempt that succeeds, then 2 failures.
    // Expected: not locked (the count restarted at the success); the 3rd failure after the
    // success locks for the base time.
    let (_clock, rl) = per_address();
    fail_n(&rl, ip(1), 2);
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.succeeded(ip(1)), Ok(()));
    fail_n(&rl, ip(1), 2);
    assert_eq!(rl.check(ip(1)), Ok(()));
    fail_n(&rl, ip(1), 1);
    assert_eq!(rl.check(ip(1)), locked(10));
}

#[test]
fn success_resets_the_doubling() {
    // Case: two lockouts (10 s, 20 s), then a successful attempt, then 3 failures.
    // Expected: the next lockout is 10 s again.
    let (clock, rl) = per_address();
    for want in [10u64, 20] {
        fail_n(&rl, ip(1), 3);
        clock.advance(SECS(want));
    }
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.succeeded(ip(1)), Ok(()));
    fail_n(&rl, ip(1), 3);
    assert_eq!(rl.check(ip(1)), locked(10));
}

#[test]
fn success_of_an_address_without_attempts_is_harmless() {
    // Case: succeeded() for an address that never tried, with another address at 2 failures.
    // Expected: Ok; the other address's count is untouched (its 3rd failure still locks).
    let (_clock, rl) = per_address();
    fail_n(&rl, ip(2), 2);
    assert_eq!(rl.succeeded(ip(1)), Ok(()));
    fail_n(&rl, ip(2), 1);
    assert_eq!(rl.check(ip(2)), locked(10));
}

#[test]
fn repeated_successful_joins_never_lock() {
    // Case: 200 attempts that all succeed, product limits (5 per address, 20 in total).
    // Expected: every attempt is allowed and another address is not affected.
    let (_clock, rl) = product();
    for i in 0..200 {
        assert_eq!(rl.begin(ip(1)), Ok(()), "attempt {i}");
        assert_eq!(rl.succeeded(ip(1)), Ok(()));
    }
    assert_eq!(rl.check(ip(2)), Ok(()));
}

// ------------------------------------------------------------------ record_failure

#[test]
fn record_failure_counts_like_a_started_attempt() {
    // Case: 3 failures recorded with record_failure (limit 3).
    // Expected: the address is locked for 10 s.
    let (_clock, rl) = per_address();
    for _ in 0..3 {
        assert_eq!(rl.record_failure(ip(1)), Ok(()));
    }
    assert_eq!(rl.check(ip(1)), locked(10));
}

#[test]
fn record_failure_during_a_lockout_still_counts() {
    // Case: locked for 10 s; 3 more failures are recorded 4 s into the lockout.
    // Expected: (characterization) they count — a second, doubled lockout (20 s) starts at
    // that moment; check is Ok again 20 s later.
    let (clock, rl) = per_address();
    fail_n(&rl, ip(1), 3);
    clock.advance(SECS(4));
    for _ in 0..3 {
        rl.record_failure(ip(1)).unwrap();
    }
    assert_eq!(rl.check(ip(1)), locked(20));
    clock.advance(SECS(20));
    assert_eq!(rl.check(ip(1)), Ok(()));
}

// ------------------------------------------------------------------ global window

#[test]
fn global_limit_blocks_every_address_including_new_ones() {
    // Case: 5 failures from 5 different addresses within the window (limit 5 per 100 s).
    // Expected: the 6th attempt — from a known or a brand-new address — is refused with the
    // time until the oldest failure leaves the window (100 s).
    let (_clock, rl) = global_only();
    for n in 1..=5 {
        fail_n(&rl, ip(n), 1);
    }
    assert_eq!(rl.begin(ip(1)), locked(100));
    assert_eq!(rl.begin(ip(99)), locked(100));
    assert_eq!(rl.check(ip(99)), locked(100));
}

#[test]
fn global_limit_counts_failures_of_a_single_address_too() {
    // Case: 5 failures from one address (per-address lockout disabled).
    // Expected: another address is refused.
    let (_clock, rl) = global_only();
    fail_n(&rl, ip(1), 5);
    assert_eq!(rl.check(ip(2)), locked(100));
}

#[test]
fn global_window_slides_and_frees_one_slot_as_each_failure_ages_out() {
    // Case: failures at t = 0, 10, 20, 30, 40 s (limit 5 per 100 s).
    // Expected: at t = 40 s the wait is 60 s; at t = 99.999 s it is 1 s; at t = 100 s one
    // attempt is allowed (the t = 0 failure left the window) and the next is refused until
    // t = 110 s (wait 10 s).
    let (clock, rl) = global_only();
    for n in 1..=5 {
        fail_n(&rl, ip(n), 1);
        if n < 5 {
            clock.advance(SECS(10));
        }
    }
    assert_eq!(rl.check(ip(9)), locked(60));
    clock.advance(MS(59_999));
    assert_eq!(rl.check(ip(9)), locked(1));
    clock.advance(MS(1));
    assert_eq!(rl.begin(ip(9)), Ok(()));
    assert_eq!(rl.begin(ip(9)), locked(10));
    clock.advance(SECS(10));
    assert_eq!(rl.begin(ip(9)), Ok(()));
}

#[test]
fn global_window_is_empty_again_after_a_full_window_of_quiet() {
    // Case: the global limit is reached; 100 s pass without attempts.
    // Expected: 5 new attempts are allowed, the 6th is refused.
    let (clock, rl) = global_only();
    fail_n(&rl, ip(1), 5);
    clock.advance(SECS(100));
    fail_n(&rl, ip(2), 5);
    assert_eq!(rl.begin(ip(3)), locked(100));
}

#[test]
fn a_successful_attempt_does_not_use_up_the_global_budget() {
    // Case: 4 failures, then 10 attempts that succeed, then one more failure.
    // Expected: all allowed (the successes were withdrawn); the attempt after the 5th failure
    // is refused.
    let (_clock, rl) = global_only();
    fail_n(&rl, ip(1), 4);
    for _ in 0..10 {
        assert_eq!(rl.begin(ip(2)), Ok(()));
        assert_eq!(rl.succeeded(ip(2)), Ok(()));
    }
    assert_eq!(rl.begin(ip(3)), Ok(()));
    assert_eq!(rl.begin(ip(4)), locked(100));
}

#[test]
fn success_withdraws_only_one_global_entry_of_that_address() {
    // Case: address A fails 3 times and then succeeds once; address B has 2 failures.
    // Expected: 4 failures remain counted (A's first two and B's two): one more attempt is
    // allowed, the one after that is refused.
    let (_clock, rl) = global_only();
    fail_n(&rl, ip(1), 2);
    fail_n(&rl, ip(2), 2);
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.succeeded(ip(1)), Ok(()));
    assert_eq!(rl.begin(ip(3)), Ok(()));
    assert_eq!(rl.begin(ip(4)), locked(100));
}

#[test]
fn global_limit_is_reported_before_the_address_lockout() {
    // Case: product limits; 4 addresses fail 5 times each at t = 0 (each is locked for 300 s
    // and the global count is 20).
    // Expected: a locked address is told the global wait (3 600 s), not its own 300 s; after
    // 300 s it is still refused by the global limit (3 300 s left).
    let (clock, rl) = product();
    for n in 1..=4 {
        fail_n(&rl, ip(n), 5);
    }
    assert_eq!(rl.check(ip(1)), locked(3600));
    assert_eq!(rl.check(ip(50)), locked(3600));
    clock.advance(SECS(300));
    assert_eq!(rl.check(ip(1)), locked(3300));
}

#[test]
fn product_global_limit_is_twenty_failures_per_hour() {
    // Case: product limits; 20 addresses fail once each, one per minute starting at t = 0.
    // Expected: at t = 20 min a 21st attempt is refused for 40 min (2 400 s); the 19th failure
    // alone would not have blocked.
    let (clock, rl) = product();
    for n in 0..19 {
        fail_n(&rl, ip(n), 1);
        clock.advance(SECS(60));
    }
    assert_eq!(rl.check(ip(200)), Ok(()));
    fail_n(&rl, ip(19), 1);
    clock.advance(SECS(60));
    assert_eq!(rl.begin(ip(200)), locked(2400));
}

// ------------------------------------------------------------------ odd configurations

#[test]
fn a_limit_of_one_failure_locks_after_every_failure() {
    // Case: failures_per_lockout = 1.
    // Expected: the first failure locks for the base time; after it, the next one for double.
    let clock = Arc::new(ManualClock::new());
    let cfg = RateLimitConfig {
        failures_per_lockout: 1,
        base_lockout: SECS(10),
        max_lockout: SECS(80),
        forget_after: SECS(1000),
        global_failures: 1_000_000,
        global_window: SECS(3600),
    };
    let rl = RateLimiter::new(cfg, clock.clone());
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.begin(ip(1)), locked(10));
    clock.advance(SECS(10));
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.check(ip(1)), locked(20));
}

#[test]
fn a_global_limit_of_zero_refuses_everything() {
    // Case: global_failures = 0 with a 100 s window.
    // Expected: every attempt is refused with a wait of one full window.
    let clock = Arc::new(ManualClock::new());
    let cfg = RateLimitConfig {
        global_failures: 0,
        global_window: SECS(100),
        ..Default::default()
    };
    let rl = RateLimiter::new(cfg, clock);
    assert_eq!(rl.begin(ip(1)), locked(100));
    assert_eq!(rl.check(ip(2)), locked(100));
}

// ------------------------------------------------------------------ concurrency

#[test]
fn concurrent_attempts_respect_the_global_limit_exactly() {
    // Case: 10 threads make 20 attempts each from their own address against a global limit of
    // 50 (per-address lockout disabled).
    // Expected: exactly 50 attempts are allowed and 150 refused.
    let clock = Arc::new(ManualClock::new());
    let cfg = RateLimitConfig {
        failures_per_lockout: 1_000_000,
        global_failures: 50,
        ..Default::default()
    };
    let rl = Arc::new(RateLimiter::new(cfg, clock));
    let handles: Vec<_> = (0..10u8)
        .map(|t| {
            let rl = rl.clone();
            std::thread::spawn(move || (0..20).filter(|_| rl.begin(ip(t)).is_ok()).count())
        })
        .collect();
    let allowed: usize = handles.into_iter().map(|h| h.join().unwrap()).sum();
    assert_eq!(allowed, 50);
}

#[test]
fn the_attempt_that_starts_a_lockout_unlocks_the_address_when_it_succeeds() {
    // Case: per-address limits (3 per lockout, 10 s); 2 failures, then a 3rd attempt starts
    // (which locks the address provisionally) and that attempt proves the password.
    // Expected: while it runs the address is locked (10 s); after `succeeded` the address is
    // free again and the next lockout needs 3 new failures and lasts the base 10 s.
    let (_clock, rl) = per_address();
    fail_n(&rl, ip(1), 2);
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.check(ip(1)), locked(10));
    assert_eq!(rl.succeeded(ip(1)), Ok(()));
    assert_eq!(rl.check(ip(1)), Ok(()));
    fail_n(&rl, ip(1), 3);
    assert_eq!(rl.check(ip(1)), locked(10));
}

#[test]
fn a_second_attempt_running_alongside_counts_until_it_succeeds() {
    // Case: per-address limits (3 per lockout); two attempts from one address are started
    // at once (2 provisional failures); the first succeeds; one more attempt starts.
    // Expected: (characterization: a success clears the whole address state, as documented
    // for `succeeded`) the other running attempt's provisional failure is cleared with it, so the new attempt and one more are allowed
    // without a lockout (2 counted < 3).
    let (_clock, rl) = per_address();
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.begin(ip(1)), Ok(()));
    assert_eq!(rl.succeeded(ip(1)), Ok(()));
    fail_n(&rl, ip(1), 2);
    assert_eq!(rl.check(ip(1)), Ok(()));
}
