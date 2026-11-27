//! Version vectors and dots.

use crate::ids::DeviceId;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One write: the `counter`-th write to a record by `device`.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Debug, Serialize, Deserialize)]
pub struct Dot {
    pub device: DeviceId,
    pub counter: u64,
}

/// Per-record version vector: for each device, how many of its writes to this record are included.
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct VersionVector(pub BTreeMap<DeviceId, u64>);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Causality {
    Equal,
    /// `self` happened before `other` (other has seen everything self has, and more).
    Before,
    /// `self` happened after `other`.
    After,
    /// Neither has seen the other's latest writes.
    Concurrent,
}

impl VersionVector {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn get(&self, d: &DeviceId) -> u64 {
        self.0.get(d).copied().unwrap_or(0)
    }
    /// Record a new local write by `device` and return its dot.
    pub fn next_dot(&mut self, device: DeviceId) -> Dot {
        let c = self.0.entry(device).or_insert(0);
        *c += 1;
        Dot {
            device,
            counter: *c,
        }
    }
    /// Whether this vector already includes the write `dot`.
    pub fn covers(&self, dot: &Dot) -> bool {
        self.get(&dot.device) >= dot.counter
    }
    /// Point-wise maximum.
    pub fn merge(&mut self, other: &VersionVector) {
        for (d, c) in &other.0 {
            let e = self.0.entry(*d).or_insert(0);
            if *c > *e {
                *e = *c;
            }
        }
    }
    pub fn merged(&self, other: &VersionVector) -> VersionVector {
        let mut v = self.clone();
        v.merge(other);
        v
    }
    pub fn compare(&self, other: &VersionVector) -> Causality {
        let mut less = false;
        let mut greater = false;
        for d in self.0.keys().chain(other.0.keys()) {
            let a = self.get(d);
            let b = other.get(d);
            if a < b {
                less = true;
            }
            if a > b {
                greater = true;
            }
        }
        match (less, greater) {
            (false, false) => Causality::Equal,
            (true, false) => Causality::Before,
            (false, true) => Causality::After,
            (true, true) => Causality::Concurrent,
        }
    }
    /// True if `self` includes everything in `other`.
    pub fn dominates(&self, other: &VersionVector) -> bool {
        matches!(self.compare(other), Causality::Equal | Causality::After)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: x has a dot from a; y is empty, then gets a dot from b; merge them.
    // Expected: x is After y, then Concurrent; the merge dominates both, covers b's counter 1 but
    // not counter 2.
    #[test]
    fn compare_and_merge() {
        let a = DeviceId([1; 16]);
        let b = DeviceId([2; 16]);
        let mut x = VersionVector::new();
        let mut y = VersionVector::new();
        x.next_dot(a);
        assert_eq!(x.compare(&y), Causality::After);
        y.next_dot(b);
        assert_eq!(x.compare(&y), Causality::Concurrent);
        let m = x.merged(&y);
        assert!(m.dominates(&x) && m.dominates(&y));
        assert!(m.covers(&Dot {
            device: b,
            counter: 1
        }));
        assert!(!m.covers(&Dot {
            device: b,
            counter: 2
        }));
    }
}
