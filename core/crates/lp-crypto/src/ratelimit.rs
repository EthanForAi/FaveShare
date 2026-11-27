//! Join attempt limits: per joining address and global.
//!
//! - Per address: after 5 failures the address is locked for 5 minutes; every further
//!   lockout doubles (10, 20, … minutes, capped at 24 h). A successful join resets it.
//! - Global: at most 20 failures per sliding hour across all addresses.
//!
//! An attempt is counted as a failure as soon as it starts ([`RateLimiter::begin`]) and the
//! count is withdrawn only when it succeeds. A joiner that disconnects after seeing the
//! admitter's key confirmation therefore still pays for its guess.

use lp_model::{CoreError, Result};
use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A monotonic clock in milliseconds. Injectable for tests.
pub trait Clock: Send + Sync + 'static {
    fn now_ms(&self) -> u64;
}

/// The real monotonic clock.
pub struct SystemClock(Instant);

impl Default for SystemClock {
    fn default() -> Self {
        SystemClock(Instant::now())
    }
}

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        self.0.elapsed().as_millis() as u64
    }
}

/// A clock that only moves when told to.
#[derive(Default)]
pub struct ManualClock(AtomicU64);

impl ManualClock {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn advance(&self, d: Duration) {
        self.0.fetch_add(d.as_millis() as u64, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Limits. [`Default`] gives the product values.
#[derive(Clone, Debug)]
pub struct RateLimitConfig {
    pub failures_per_lockout: u32,
    pub base_lockout: Duration,
    pub max_lockout: Duration,
    /// After this long without a failure an address starts over at the base lockout.
    pub forget_after: Duration,
    pub global_failures: usize,
    pub global_window: Duration,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        RateLimitConfig {
            failures_per_lockout: 5,
            base_lockout: Duration::from_secs(5 * 60),
            max_lockout: Duration::from_secs(24 * 3600),
            forget_after: Duration::from_secs(24 * 3600),
            global_failures: 20,
            global_window: Duration::from_secs(3600),
        }
    }
}

#[derive(Default, Debug)]
struct AddrState {
    failures: u32,
    lockouts: u32,
    locked_until: u64,
    last_failure: u64,
}

#[derive(Default)]
struct Inner {
    addrs: HashMap<IpAddr, AddrState>,
    global: VecDeque<(u64, IpAddr)>,
}

/// Shared by every concurrent join on the admitting device.
pub struct RateLimiter {
    cfg: RateLimitConfig,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
}

fn ceil_secs(ms: u64) -> u64 {
    ms.div_ceil(1000).max(1)
}

impl RateLimiter {
    pub fn new(cfg: RateLimitConfig, clock: Arc<dyn Clock>) -> Self {
        RateLimiter {
            cfg,
            clock,
            inner: Mutex::new(Inner::default()),
        }
    }

    /// Product limits on the system clock.
    pub fn with_defaults() -> Self {
        Self::new(RateLimitConfig::default(), Arc::new(SystemClock::default()))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>> {
        self.inner
            .lock()
            .map_err(|_| CoreError::Io("rate limiter lock poisoned".into()))
    }

    fn check_locked(&self, inner: &mut Inner, addr: IpAddr, now: u64) -> Result<()> {
        let window = self.cfg.global_window.as_millis() as u64;
        while let Some(&(t, _)) = inner.global.front() {
            if t + window <= now {
                inner.global.pop_front();
            } else {
                break;
            }
        }
        if inner.global.len() >= self.cfg.global_failures {
            let oldest = inner.global.front().map(|&(t, _)| t).unwrap_or(now);
            return Err(CoreError::TooManyAttempts {
                retry_after_secs: ceil_secs(oldest + window - now),
            });
        }
        if let Some(st) = inner.addrs.get_mut(&addr) {
            if st.locked_until > now {
                return Err(CoreError::TooManyAttempts {
                    retry_after_secs: ceil_secs(st.locked_until - now),
                });
            }
            if now.saturating_sub(st.last_failure) >= self.cfg.forget_after.as_millis() as u64 {
                *st = AddrState::default();
            }
        }
        Ok(())
    }

    /// Whether `addr` may try now.
    pub fn check(&self, addr: IpAddr) -> Result<()> {
        let now = self.clock.now_ms();
        let mut inner = self.lock()?;
        self.check_locked(&mut inner, addr, now)
    }

    /// Start an attempt: refuses with `TooManyAttempts` when locked out, otherwise records a
    /// provisional failure that [`succeeded`](Self::succeeded) withdraws.
    pub fn begin(&self, addr: IpAddr) -> Result<()> {
        let now = self.clock.now_ms();
        let mut inner = self.lock()?;
        self.check_locked(&mut inner, addr, now)?;
        self.record_failure_locked(&mut inner, addr, now);
        Ok(())
    }

    /// Record a failed attempt that was not started with [`begin`](Self::begin).
    pub fn record_failure(&self, addr: IpAddr) -> Result<()> {
        let now = self.clock.now_ms();
        let mut inner = self.lock()?;
        self.record_failure_locked(&mut inner, addr, now);
        Ok(())
    }

    fn record_failure_locked(&self, inner: &mut Inner, addr: IpAddr, now: u64) {
        inner.global.push_back((now, addr));
        let st = inner.addrs.entry(addr).or_default();
        st.failures += 1;
        st.last_failure = now;
        if st.failures >= self.cfg.failures_per_lockout {
            let factor = 1u64.checked_shl(st.lockouts.min(32)).unwrap_or(u64::MAX);
            let dur = (self.cfg.base_lockout.as_millis() as u64)
                .saturating_mul(factor)
                .min(self.cfg.max_lockout.as_millis() as u64);
            st.locked_until = now + dur;
            st.lockouts += 1;
            st.failures = 0;
        }
    }

    /// The attempt started with [`begin`](Self::begin) succeeded: withdraw its provisional
    /// failure and reset the address.
    pub fn succeeded(&self, addr: IpAddr) -> Result<()> {
        let mut inner = self.lock()?;
        if let Some(pos) = inner.global.iter().rposition(|&(_, a)| a == addr) {
            inner.global.remove(pos);
        }
        inner.addrs.remove(&addr);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u8) -> IpAddr {
        IpAddr::from([192, 168, 1, n])
    }

    // TC31: five failures lock the address for 5 minutes, then the wait doubles.
    // Case: 5 failed attempts from one address, then waiting, 5 more, then a success followed by 5 fresh failures.
    // Expected: TooManyAttempts{300} after 5 (other addresses unaffected); {1} at 299 s; after 5 more {600}; clear after 600 s;
    // after a success 4 failures still pass and the 5th gives {300} again (not doubled).
    #[test]
    fn per_address_lockout_doubles_and_expires() {
        let clock = Arc::new(ManualClock::new());
        let rl = RateLimiter::new(RateLimitConfig::default(), clock.clone());
        for _ in 0..5 {
            rl.begin(ip(1)).unwrap();
        }
        assert_eq!(
            rl.begin(ip(1)),
            Err(CoreError::TooManyAttempts {
                retry_after_secs: 300
            })
        );
        // Other addresses are unaffected.
        rl.check(ip(2)).unwrap();
        clock.advance(Duration::from_secs(299));
        assert_eq!(
            rl.check(ip(1)),
            Err(CoreError::TooManyAttempts {
                retry_after_secs: 1
            })
        );
        clock.advance(Duration::from_secs(1));
        for _ in 0..5 {
            rl.begin(ip(1)).unwrap();
        }
        assert_eq!(
            rl.check(ip(1)),
            Err(CoreError::TooManyAttempts {
                retry_after_secs: 600
            })
        );
        clock.advance(Duration::from_secs(600));
        rl.check(ip(1)).unwrap();
        // A success resets the address.
        rl.begin(ip(1)).unwrap();
        rl.succeeded(ip(1)).unwrap();
        for _ in 0..4 {
            rl.begin(ip(1)).unwrap();
        }
        rl.check(ip(1)).unwrap();
        rl.begin(ip(1)).unwrap();
        assert_eq!(
            rl.check(ip(1)),
            Err(CoreError::TooManyAttempts {
                retry_after_secs: 300
            })
        );
    }

    // Case: 20 failures from 20 different addresses, one per minute, then a 21st address tries.
    // Expected: Err(TooManyAttempts{2400}); any address is still refused 1 s before that; allowed again at 2400 s.
    #[test]
    fn global_cap() {
        let clock = Arc::new(ManualClock::new());
        let rl = RateLimiter::new(RateLimitConfig::default(), clock.clone());
        for i in 0..20u8 {
            rl.begin(ip(i)).unwrap();
            clock.advance(Duration::from_secs(60));
        }
        // 20 failures within the hour: everyone waits until the oldest one ages out.
        let err = rl.begin(ip(200)).unwrap_err();
        assert_eq!(
            err,
            CoreError::TooManyAttempts {
                retry_after_secs: 2400
            }
        );
        clock.advance(Duration::from_secs(2399));
        assert!(rl.check(ip(201)).is_err());
        clock.advance(Duration::from_secs(1));
        rl.begin(ip(200)).unwrap();
    }

    // Case: 100 begin/succeeded pairs from one address; then 19 failures from 19 other addresses,
    // another begin/succeeded pair from the first address, and one more failure.
    // Expected: every begin is Ok; after the 100 pairs no failure is recorded at all (global list
    // and address table empty) and check(ip 9) is Ok; after the 19 failures and the pair, exactly
    // the 19 other addresses' failures remain (the pair withdrew only its own) and check(ip 9) is
    // Ok; the 20th failure then reaches the global cap: check(ip 9) is
    // TooManyAttempts{retry_after_secs: 3600}.
    #[test]
    fn success_withdraws_provisional_failure() {
        let clock = Arc::new(ManualClock::new());
        let rl = RateLimiter::new(RateLimitConfig::default(), clock);
        for _ in 0..100 {
            rl.begin(ip(1)).unwrap();
            rl.succeeded(ip(1)).unwrap();
        }
        {
            let inner = rl.inner.lock().unwrap();
            assert!(inner.global.is_empty());
            assert!(inner.addrs.is_empty());
        }
        rl.check(ip(9)).unwrap();

        for i in 10..29u8 {
            rl.begin(ip(i)).unwrap();
        }
        rl.begin(ip(1)).unwrap();
        rl.succeeded(ip(1)).unwrap();
        {
            let inner = rl.inner.lock().unwrap();
            let left: Vec<IpAddr> = inner.global.iter().map(|&(_, a)| a).collect();
            assert_eq!(left, (10..29u8).map(ip).collect::<Vec<_>>());
            assert!(!inner.addrs.contains_key(&ip(1)));
        }
        rl.check(ip(9)).unwrap();
        rl.begin(ip(29)).unwrap();
        assert_eq!(
            rl.check(ip(9)),
            Err(CoreError::TooManyAttempts {
                retry_after_secs: 3600
            })
        );
    }
}
