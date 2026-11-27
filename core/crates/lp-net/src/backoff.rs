//! Exponential back-off with jitter for reconnect attempts.

use rand::Rng;
use std::time::Duration;

/// Exponential back-off: the n-th delay (0-based) is `min(cap, base * factor^n)`, then reduced
/// by a random fraction of up to `jitter` so that two devices do not retry in lock-step.
/// A delay never exceeds `cap`.
#[derive(Clone, Debug)]
pub struct Backoff {
    base: Duration,
    cap: Duration,
    factor: f64,
    jitter: f64,
    attempt: u32,
}

impl Default for Backoff {
    /// 250 ms doubling to 30 s, with 30 % jitter.
    fn default() -> Self {
        Self::new(Duration::from_millis(250), Duration::from_secs(30))
    }
}

impl Backoff {
    /// Doubling back-off from `base` up to `cap`, 30 % jitter.
    pub fn new(base: Duration, cap: Duration) -> Self {
        Self {
            base,
            cap: cap.max(base),
            factor: 2.0,
            jitter: 0.3,
            attempt: 0,
        }
    }

    /// Sets the growth factor (clamped to at least 1).
    pub fn with_factor(mut self, factor: f64) -> Self {
        self.factor = if factor.is_finite() {
            factor.max(1.0)
        } else {
            2.0
        };
        self
    }

    /// Sets the jitter fraction (clamped to 0..=1). 0 makes delays deterministic.
    pub fn with_jitter(mut self, jitter: f64) -> Self {
        self.jitter = if jitter.is_finite() {
            jitter.clamp(0.0, 1.0)
        } else {
            0.0
        };
        self
    }

    /// Number of delays handed out since the last reset.
    pub fn attempt(&self) -> u32 {
        self.attempt
    }

    /// Forget past failures (call after a successful connection).
    pub fn reset(&mut self) {
        self.attempt = 0;
    }

    /// The un-jittered delay for a given attempt number.
    pub fn nominal(&self, attempt: u32) -> Duration {
        let exp = self.factor.powi(attempt.min(1024) as i32);
        let secs = self.base.as_secs_f64() * exp;
        let cap = self.cap.as_secs_f64();
        if !secs.is_finite() || secs >= cap {
            self.cap
        } else {
            Duration::from_secs_f64(secs)
        }
    }

    /// Next delay, using `r` in `[0, 1)` as the random draw (deterministic; for tests).
    pub fn next_delay_with(&mut self, r: f64) -> Duration {
        let nominal = self.nominal(self.attempt);
        self.attempt = self.attempt.saturating_add(1);
        let r = if r.is_finite() {
            r.clamp(0.0, 1.0)
        } else {
            0.0
        };
        nominal.mul_f64(1.0 - self.jitter * r)
    }

    /// Next delay with a random jitter.
    pub fn next_delay(&mut self) -> Duration {
        let r: f64 = rand::thread_rng().gen();
        self.next_delay_with(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    // Case: base 100 ms, cap 1000 ms, no jitter, 7 delays.
    // Expected: 100, 200, 400, 800, 1000, 1000, 1000 ms and attempt() = 7.
    #[test]
    fn doubles_until_cap() {
        let mut b = Backoff::new(MS(100), MS(1000)).with_jitter(0.0);
        let got: Vec<_> = (0..7).map(|_| b.next_delay()).collect();
        assert_eq!(
            got,
            vec![
                MS(100),
                MS(200),
                MS(400),
                MS(800),
                MS(1000),
                MS(1000),
                MS(1000)
            ]
        );
        assert_eq!(b.attempt(), 7);
    }

    // Case: two delays, then reset().
    // Expected: attempt() = 0 and the next delay is 100 ms.
    #[test]
    fn reset_starts_over() {
        let mut b = Backoff::new(MS(100), MS(1000)).with_jitter(0.0);
        b.next_delay();
        b.next_delay();
        b.reset();
        assert_eq!(b.attempt(), 0);
        assert_eq!(b.next_delay(), MS(100));
    }

    // Case: 1000 ms with jitter 0.5; fixed draws 0.0, 1.0, 0.5; then 1000 random delays.
    // Expected: 1000, 500, 750 ms for the fixed draws; every random delay is within 500..=1000 ms.
    #[test]
    fn jitter_stays_in_range() {
        let mut b = Backoff::new(MS(1000), MS(1000)).with_jitter(0.5);
        assert_eq!(b.next_delay_with(0.0), MS(1000));
        assert_eq!(b.next_delay_with(1.0), MS(500));
        assert_eq!(b.next_delay_with(0.5), MS(750));
        for _ in 0..1000 {
            let d = b.next_delay();
            assert!(d >= MS(500) && d <= MS(1000), "{d:?}");
        }
    }

    // Case: 5000 delays at base 250 ms / cap 30 s; nominal(u32::MAX); cap below base; factor 3.
    // Expected: every delay <= 30 s and nominal(u32::MAX) = 30 s; cap 10 ms under base 500 ms gives
    // 500 ms; base 100 ms with factor 3 gives 900 ms at attempt 2.
    #[test]
    fn huge_attempts_do_not_overflow() {
        let mut b = Backoff::new(MS(250), Duration::from_secs(30)).with_jitter(0.0);
        for _ in 0..5000 {
            assert!(b.next_delay() <= Duration::from_secs(30));
        }
        assert_eq!(b.nominal(u32::MAX), Duration::from_secs(30));
        // cap below base is raised to base
        let b = Backoff::new(MS(500), MS(10));
        assert_eq!(b.nominal(3), MS(500));
        // custom factor
        let b = Backoff::new(MS(100), MS(10_000)).with_factor(3.0);
        assert_eq!(b.nominal(2), MS(900));
    }
}
