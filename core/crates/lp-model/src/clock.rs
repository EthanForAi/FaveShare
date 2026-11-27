//! Hybrid logical clock.

use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

/// A hybrid logical clock value: 48 bits of wall-clock milliseconds and a 16-bit counter.
/// Ordering is total. Ties between devices are broken with the device id where needed.
#[derive(
    Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Hlc(pub u64);

/// Largest wall-clock value that fits the 48-bit millisecond field.
const MAX_MILLIS: u64 = (1 << 48) - 1;

impl Hlc {
    pub const ZERO: Hlc = Hlc(0);

    pub fn new(millis: u64, counter: u16) -> Self {
        // A time that does not fit the 48-bit field saturates; shifting it as is would drop the
        // high bits and turn a far-future time into a small one.
        Hlc((millis.min(MAX_MILLIS) << 16) | counter as u64)
    }
    pub fn millis(self) -> u64 {
        self.0 >> 16
    }
    pub fn counter(self) -> u16 {
        (self.0 & 0xffff) as u16
    }
    /// This time plus a number of milliseconds (counter reset).
    pub fn plus_ms(self, ms: u64) -> Hlc {
        Hlc::new(self.millis().saturating_add(ms), 0)
    }
}

/// Wall-clock milliseconds since the Unix epoch.
pub fn wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Issues monotonically increasing [`Hlc`] values, even if the wall clock goes backwards
/// or a peer's clock is ahead.
#[derive(Debug, Default, Clone)]
pub struct HlcClock {
    last: Hlc,
}

impl HlcClock {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_last(last: Hlc) -> Self {
        Self { last }
    }
    pub fn last(&self) -> Hlc {
        self.last
    }
    /// Next timestamp, given the current wall clock.
    pub fn tick(&mut self, wall_ms: u64) -> Hlc {
        let l = self.last;
        let wall_ms = wall_ms.min(MAX_MILLIS);
        let next = if wall_ms > l.millis() {
            Hlc::new(wall_ms, 0)
        } else if l.counter() < u16::MAX {
            Hlc::new(l.millis(), l.counter() + 1)
        } else if l.millis() < MAX_MILLIS {
            Hlc::new(l.millis() + 1, 0)
        } else {
            // Already the largest value there is: stay there rather than wrap around to zero.
            l
        };
        self.last = next;
        next
    }
    /// Next timestamp using the system clock.
    pub fn now(&mut self) -> Hlc {
        self.tick(wall_ms())
    }
    /// Remember a timestamp seen from a peer so later local timestamps are larger.
    pub fn observe(&mut self, remote: Hlc) {
        if remote > self.last {
            self.last = remote;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: tick at wall time 1000, then twice at 900 (clock went back).
    // Expected: each stamp is strictly greater than the previous, and the second keeps millis 1000.
    #[test]
    fn monotonic_when_wall_clock_goes_back() {
        let mut c = HlcClock::new();
        let a = c.tick(1000);
        let b = c.tick(900);
        let d = c.tick(900);
        assert!(a < b && b < d);
        assert_eq!(b.millis(), 1000);
    }

    // Case: observe a remote stamp (5000, 3), tick at wall time 1000, then observe an older
    // remote (4000, 9) and tick at 1000 again, then tick at wall time 6000.
    // Expected: last() is (5000, 3) after the first observe; the ticks give exactly (5000, 4),
    // then (5000, 5) (the older remote does not move the clock back), then (6000, 0).
    #[test]
    fn observe_remote_ahead() {
        let mut c = HlcClock::new();
        c.observe(Hlc::new(5000, 3));
        assert_eq!(c.last(), Hlc::new(5000, 3));
        assert_eq!(c.tick(1000), Hlc::new(5000, 4));
        c.observe(Hlc::new(4000, 9));
        assert_eq!(c.last(), Hlc::new(5000, 4));
        assert_eq!(c.tick(1000), Hlc::new(5000, 5));
        assert_eq!(c.tick(6000), Hlc::new(6000, 0));
    }
}
