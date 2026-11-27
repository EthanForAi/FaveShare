//! Hybrid logical clock (`clock`) and version vectors / dots (`vv`).

use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::{wall_ms, Causality, CoreError, DeviceId, Dot, Hlc, HlcClock, VersionVector};
use std::collections::BTreeMap;

/// Largest millisecond value that fits the 48-bit field.
const MAX_MS: u64 = (1 << 48) - 1;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}

fn vv(entries: &[(u8, u64)]) -> VersionVector {
    VersionVector(entries.iter().map(|&(d, c)| (dev(d), c)).collect())
}

// ------------------------------------------------------------------ Hlc

#[test]
fn hlc_packs_millis_in_the_high_48_bits_and_counter_in_the_low_16() {
    // Case: Hlc::new(1, 0), Hlc::new(0, 1), Hlc::new(0x1234, 0xabcd).
    // Expected: raw values 0x10000, 1 and 0x1234abcd; millis()/counter() return the parts.
    assert_eq!(Hlc::new(1, 0).0, 0x1_0000);
    assert_eq!(Hlc::new(0, 1).0, 1);
    let h = Hlc::new(0x1234, 0xabcd);
    assert_eq!(h.0, 0x1234_abcd);
    assert_eq!(h.millis(), 0x1234);
    assert_eq!(h.counter(), 0xabcd);
}

#[test]
fn hlc_zero_and_default_are_the_smallest_value() {
    // Case: Hlc::ZERO, Hlc::default(), Hlc::new(0, 0).
    // Expected: all equal to raw 0 and not larger than any other value.
    assert_eq!(Hlc::ZERO.0, 0);
    assert_eq!(Hlc::default(), Hlc::ZERO);
    assert_eq!(Hlc::new(0, 0), Hlc::ZERO);
    assert!(Hlc::ZERO < Hlc::new(0, 1));
}

#[test]
fn hlc_orders_by_millis_first_then_counter() {
    // Case: pairs (millis, counter) in increasing order.
    // Expected: each value is strictly less than the next.
    let seq = [
        Hlc::new(0, 0),
        Hlc::new(0, 1),
        Hlc::new(0, u16::MAX),
        Hlc::new(1, 0),
        Hlc::new(1, 1),
        Hlc::new(2, 0),
        Hlc::new(MAX_MS, 0),
        Hlc::new(MAX_MS, u16::MAX),
    ];
    for w in seq.windows(2) {
        assert!(w[0] < w[1], "{:?} < {:?}", w[0], w[1]);
    }
    assert_eq!(Hlc::new(5, 7), Hlc::new(5, 7));
}

#[test]
fn hlc_holds_the_largest_48_bit_time_and_counter() {
    // Case: Hlc::new(2^48 - 1, 65535).
    // Expected: raw u64::MAX; parts read back unchanged.
    let h = Hlc::new(MAX_MS, u16::MAX);
    assert_eq!(h.0, u64::MAX);
    assert_eq!(h.millis(), MAX_MS);
    assert_eq!(h.counter(), u16::MAX);
}

#[test]
fn hlc_new_saturates_a_time_beyond_48_bits() {
    // Case: millisecond values that do not fit 48 bits (2^48, 2^48 + 5, u64::MAX).
    // Expected: the time is clamped to 2^48 - 1 (it must never wrap around to a small value);
    // the counter is kept.
    for ms in [MAX_MS + 1, MAX_MS + 6, u64::MAX] {
        let h = Hlc::new(ms, 3);
        assert_eq!(h.millis(), MAX_MS, "millis for input {ms}");
        assert_eq!(h.counter(), 3, "counter for input {ms}");
    }
}

#[test]
fn hlc_plus_ms_adds_time_and_resets_the_counter() {
    // Case: Hlc::new(1000, 7).plus_ms(500); plus_ms(0).
    // Expected: (1500, counter 0); (1000, counter 0).
    assert_eq!(Hlc::new(1000, 7).plus_ms(500), Hlc::new(1500, 0));
    assert_eq!(Hlc::new(1000, 7).plus_ms(0), Hlc::new(1000, 0));
}

#[test]
fn hlc_plus_ms_with_the_trash_retention_period() {
    // Case: an item deleted at 1 700 000 000 000 ms plus 30 days.
    // Expected: 1 702 592 000 000 ms, and the result is later than the deletion time.
    let deleted = Hlc::new(1_700_000_000_000, 9);
    let purge_at = deleted.plus_ms(lp_model::TRASH_RETENTION_MS);
    assert_eq!(purge_at.millis(), 1_702_592_000_000);
    assert!(purge_at > deleted);
}

#[test]
fn hlc_plus_ms_saturates_instead_of_wrapping() {
    // Case: adding past the largest representable time (max + 1, max + u64::MAX, small + u64::MAX).
    // Expected: the largest time (2^48 - 1 ms, counter 0) — never an earlier time.
    let top = Hlc::new(MAX_MS, 0);
    assert_eq!(Hlc::new(MAX_MS, 0).plus_ms(1), top);
    assert_eq!(Hlc::new(MAX_MS, 5).plus_ms(u64::MAX), top);
    assert_eq!(Hlc::new(1, 0).plus_ms(u64::MAX), top);
    assert_eq!(Hlc::new(MAX_MS - 1, 0).plus_ms(1), top);
    assert_eq!(Hlc::new(MAX_MS - 10, 0).plus_ms(11), top);
}

#[test]
fn hlc_serialises_as_a_bare_unsigned_integer() {
    // Case: Hlc(5), Hlc::new(1, 0) and Hlc(u64::MAX) as CBOR.
    // Expected: 0x05; 1a 00 01 00 00; 1b ff×8 — and they decode back.
    let rows: [(Hlc, Vec<u8>); 3] = [
        (Hlc(5), vec![0x05]),
        (Hlc::new(1, 0), vec![0x1a, 0x00, 0x01, 0x00, 0x00]),
        (
            Hlc(u64::MAX),
            vec![0x1b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff],
        ),
    ];
    for (h, bytes) in rows {
        assert_eq!(to_cbor(&h).unwrap(), bytes, "{h:?}");
        assert_eq!(from_cbor::<Hlc>(&bytes), Ok(h), "{h:?}");
    }
}

#[test]
fn hlc_decoding_rejects_negative_text_and_float() {
    // Case: -1, "5" and 1.5 decoded as Hlc.
    // Expected: CoreError::Protocol.
    let rows = [
        ("negative", ciborium::Value::from(-1i64)),
        ("text", ciborium::Value::Text("5".into())),
        ("float", ciborium::Value::Float(1.5)),
    ];
    for (label, v) in rows {
        assert!(
            matches!(
                from_cbor::<Hlc>(&to_cbor(&v).unwrap()),
                Err(CoreError::Protocol(_))
            ),
            "{label}"
        );
    }
}

#[test]
fn wall_ms_is_a_plausible_current_time_and_does_not_go_backwards() {
    // Case: two consecutive readings.
    // Expected: after 2023-11-14 (1.7e12 ms), before year 2100 (4.1e12 ms), second >= first.
    let a = wall_ms();
    let b = wall_ms();
    assert!(a > 1_700_000_000_000 && a < 4_102_444_800_000, "{a}");
    assert!(b >= a);
}

// ------------------------------------------------------------------ HlcClock

#[test]
fn new_clock_starts_at_zero() {
    // Case: HlcClock::new() and HlcClock::default().
    // Expected: last() == Hlc::ZERO.
    assert_eq!(HlcClock::new().last(), Hlc::ZERO);
    assert_eq!(HlcClock::default().last(), Hlc::ZERO);
}

#[test]
fn with_last_restores_a_saved_value() {
    // Case: a clock restored with last = (5000, 2), ticking at wall time 4000.
    // Expected: last() is the saved value; the tick returns (5000, 3).
    let mut c = HlcClock::with_last(Hlc::new(5000, 2));
    assert_eq!(c.last(), Hlc::new(5000, 2));
    assert_eq!(c.tick(4000), Hlc::new(5000, 3));
}

#[test]
fn tick_with_a_newer_wall_clock_uses_it_with_counter_zero() {
    // Case: fresh clock, tick(1000); then tick(1001) after two same-millisecond ticks.
    // Expected: (1000, 0); then the counter resets: (1001, 0).
    let mut c = HlcClock::new();
    assert_eq!(c.tick(1000), Hlc::new(1000, 0));
    assert_eq!(c.tick(1000), Hlc::new(1000, 1));
    assert_eq!(c.tick(1000), Hlc::new(1000, 2));
    assert_eq!(c.tick(1001), Hlc::new(1001, 0));
    assert_eq!(c.last(), Hlc::new(1001, 0));
}

#[test]
fn tick_at_wall_time_zero_on_a_fresh_clock_counts_up() {
    // Case: wall clock reads 0 (clock not set) on a fresh clock, twice.
    // Expected: (0, 1) then (0, 2) — never Hlc::ZERO again, always increasing.
    let mut c = HlcClock::new();
    assert_eq!(c.tick(0), Hlc::new(0, 1));
    assert_eq!(c.tick(0), Hlc::new(0, 2));
}

#[test]
fn tick_when_the_wall_clock_goes_backwards_keeps_the_time_and_counts() {
    // Case: tick(1000), then the wall clock jumps back to 10 for three ticks, then recovers
    // to 1000 (equal) and 1001.
    // Expected: (1000,0) (1000,1) (1000,2) (1000,3) (1000,4) (1001,0).
    let mut c = HlcClock::new();
    let got = [
        c.tick(1000),
        c.tick(10),
        c.tick(10),
        c.tick(10),
        c.tick(1000),
        c.tick(1001),
    ];
    assert_eq!(
        got,
        [
            Hlc::new(1000, 0),
            Hlc::new(1000, 1),
            Hlc::new(1000, 2),
            Hlc::new(1000, 3),
            Hlc::new(1000, 4),
            Hlc::new(1001, 0),
        ]
    );
}

#[test]
fn tick_rolls_the_counter_over_into_the_next_millisecond() {
    // Case: last = (1000, 65535) and the wall clock still reads 1000.
    // Expected: (1001, 0), then (1001, 1) while the wall clock stays behind.
    let mut c = HlcClock::with_last(Hlc::new(1000, u16::MAX));
    assert_eq!(c.tick(1000), Hlc::new(1001, 0));
    assert_eq!(c.tick(1000), Hlc::new(1001, 1));
}

#[test]
fn many_ticks_in_one_millisecond_stay_strictly_increasing() {
    // Case: 70 000 ticks at the same wall time (more than the 65 536 counter values).
    // Expected: every value is larger than the one before; the last is (501, 4463):
    // (500,0)…(500,65535) are 65 536 values, the remaining 4 464 are (501,0)…(501,4463).
    let mut c = HlcClock::new();
    let mut prev = c.tick(500);
    assert_eq!(prev, Hlc::new(500, 0));
    for _ in 1..70_000 {
        let next = c.tick(500);
        assert!(next > prev);
        prev = next;
    }
    assert_eq!(prev, Hlc::new(501, 4463));
}

#[test]
fn observe_moves_the_clock_forward_only() {
    // Case: observe a later value, then an earlier one, then an equal one.
    // Expected: last() follows only the later value.
    let mut c = HlcClock::with_last(Hlc::new(100, 5));
    c.observe(Hlc::new(200, 1));
    assert_eq!(c.last(), Hlc::new(200, 1));
    c.observe(Hlc::new(150, 9));
    assert_eq!(c.last(), Hlc::new(200, 1));
    c.observe(Hlc::new(200, 1));
    assert_eq!(c.last(), Hlc::new(200, 1));
    c.observe(Hlc::ZERO);
    assert_eq!(c.last(), Hlc::new(200, 1));
}

#[test]
fn tick_after_observing_a_peer_ahead_continues_from_the_peer_time() {
    // Case: a peer's clock is 4 s ahead: observe (5000, 3), tick at local wall time 1000.
    // Expected: (5000, 4); once the local wall clock passes 5000 it takes over: (5001, 0).
    let mut c = HlcClock::new();
    c.observe(Hlc::new(5000, 3));
    assert_eq!(c.tick(1000), Hlc::new(5000, 4));
    assert_eq!(c.tick(5000), Hlc::new(5000, 5));
    assert_eq!(c.tick(5001), Hlc::new(5001, 0));
}

#[test]
fn tick_after_observing_a_peer_behind_uses_the_wall_clock() {
    // Case: observe (500, 9) on a fresh clock, tick at wall time 1000.
    // Expected: (1000, 0).
    let mut c = HlcClock::new();
    c.observe(Hlc::new(500, 9));
    assert_eq!(c.tick(1000), Hlc::new(1000, 0));
}

#[test]
fn tick_after_observing_a_full_counter_from_a_peer_moves_to_the_next_millisecond() {
    // Case: observe (5000, 65535) from a peer, tick at wall time 1000.
    // Expected: (5001, 0).
    let mut c = HlcClock::new();
    c.observe(Hlc::new(5000, u16::MAX));
    assert_eq!(c.tick(1000), Hlc::new(5001, 0));
}

#[test]
fn tick_never_goes_backwards_at_the_top_of_the_range() {
    // Case: the clock has seen the largest possible timestamp (u64::MAX, e.g. from a broken
    // peer) and ticks at a normal wall time, twice.
    // Expected: the clock stays at the largest value; it must not wrap around to a small one
    // (later local writes would otherwise lose against everything already stored).
    let top = Hlc(u64::MAX);
    let mut c = HlcClock::new();
    c.observe(top);
    assert_eq!(c.tick(1_700_000_000_000), top);
    assert_eq!(c.last(), top);
    assert_eq!(c.tick(1_700_000_000_001), top);
}

#[test]
fn tick_in_the_last_millisecond_uses_the_remaining_counter_values() {
    // Case: last = (2^48 - 1, 65534), two ticks at a normal wall time.
    // Expected: (2^48 - 1, 65535), then it stays there.
    let mut c = HlcClock::with_last(Hlc::new(MAX_MS, u16::MAX - 1));
    assert_eq!(c.tick(1000), Hlc::new(MAX_MS, u16::MAX));
    assert_eq!(c.tick(1000), Hlc::new(MAX_MS, u16::MAX));
}

#[test]
fn tick_with_a_wall_clock_beyond_48_bits_does_not_go_backwards() {
    // Case: last = (1000, 0) and a wall-clock reading that does not fit 48 bits (2^48 + 7).
    // Expected: the largest representable time (2^48 - 1, 0), which is later than before.
    let mut c = HlcClock::with_last(Hlc::new(1000, 0));
    let t = c.tick(MAX_MS + 8);
    assert_eq!(t, Hlc::new(MAX_MS, 0));
    assert!(t > Hlc::new(1000, 0));
}

#[test]
fn now_is_monotonic_and_close_to_the_wall_clock() {
    // Case: 1 000 calls of now() on a fresh clock.
    // Expected: strictly increasing; the first value's time lies between two wall readings.
    let mut c = HlcClock::new();
    let before = wall_ms();
    let first = c.now();
    let after = wall_ms();
    assert!(before <= first.millis() && first.millis() <= after);
    let mut prev = first;
    for _ in 0..1000 {
        let n = c.now();
        assert!(n > prev);
        prev = n;
    }
    assert_eq!(c.last(), prev);
}

#[test]
fn cloned_clock_is_independent() {
    // Case: clone a clock, tick only the clone.
    // Expected: the original's last() is unchanged.
    let mut a = HlcClock::with_last(Hlc::new(10, 0));
    let mut b = a.clone();
    assert_eq!(b.tick(5), Hlc::new(10, 1));
    assert_eq!(a.last(), Hlc::new(10, 0));
    assert_eq!(a.tick(5), Hlc::new(10, 1));
}

// ------------------------------------------------------------------ Dot

#[test]
fn dots_order_by_device_then_counter() {
    // Case: dots of two devices with counters 1 and 2.
    // Expected: (dev1,1) < (dev1,2) < (dev2,1); equal dots are equal.
    let d = |n, c| Dot {
        device: dev(n),
        counter: c,
    };
    assert!(d(1, 1) < d(1, 2));
    assert!(d(1, 2) < d(2, 1));
    assert_eq!(d(3, 4), d(3, 4));
    assert_ne!(d(3, 4), d(3, 5));
}

#[test]
fn dot_serialises_as_a_map_with_device_and_counter() {
    // Case: Dot { device: 0x01×16, counter: 7 }.
    // Expected: a2 "device" h'01…' "counter" 07, and it decodes back.
    let d = Dot {
        device: dev(1),
        counter: 7,
    };
    let mut want = vec![0xa2, 0x66];
    want.extend_from_slice(b"device");
    want.push(0x50);
    want.extend_from_slice(&[1; 16]);
    want.push(0x67);
    want.extend_from_slice(b"counter");
    want.push(0x07);
    assert_eq!(to_cbor(&d).unwrap(), want);
    assert_eq!(from_cbor::<Dot>(&want), Ok(d));
}

#[test]
fn dot_decoding_requires_both_fields() {
    // Case: a map with only "device", and one with only "counter".
    // Expected: CoreError::Protocol.
    let only_device = ciborium::Value::Map(vec![(
        ciborium::Value::Text("device".into()),
        ciborium::Value::Bytes(vec![1; 16]),
    )]);
    let only_counter = ciborium::Value::Map(vec![(
        ciborium::Value::Text("counter".into()),
        ciborium::Value::from(1u8),
    )]);
    for v in [only_device, only_counter] {
        assert!(matches!(
            from_cbor::<Dot>(&to_cbor(&v).unwrap()),
            Err(CoreError::Protocol(_))
        ));
    }
}

// ------------------------------------------------------------------ VersionVector: get / next_dot / covers

#[test]
fn empty_vector_reads_zero_for_every_device() {
    // Case: VersionVector::new().
    // Expected: get() == 0, no entries, equal to Default.
    let v = VersionVector::new();
    assert_eq!(v.get(&dev(1)), 0);
    assert!(v.0.is_empty());
    assert_eq!(v, VersionVector::default());
}

#[test]
fn next_dot_counts_per_device_from_one() {
    // Case: three writes by device 1 and one by device 2.
    // Expected: dots (1,1) (1,2) (1,3) (2,1); get() returns 3 and 1; device 3 stays 0.
    let mut v = VersionVector::new();
    let d = |n, c| Dot {
        device: dev(n),
        counter: c,
    };
    assert_eq!(v.next_dot(dev(1)), d(1, 1));
    assert_eq!(v.next_dot(dev(1)), d(1, 2));
    assert_eq!(v.next_dot(dev(2)), d(2, 1));
    assert_eq!(v.next_dot(dev(1)), d(1, 3));
    assert_eq!(v.get(&dev(1)), 3);
    assert_eq!(v.get(&dev(2)), 1);
    assert_eq!(v.get(&dev(3)), 0);
}

#[test]
fn covers_is_true_up_to_the_stored_counter() {
    // Case: vector {dev1: 3}.
    // Expected: covers (dev1, 1..=3); not (dev1, 4); not (dev2, 1); a dot with counter 0 is
    // always covered (even for an unknown device).
    let v = vv(&[(1, 3)]);
    let d = |n, c| Dot {
        device: dev(n),
        counter: c,
    };
    assert!(v.covers(&d(1, 1)));
    assert!(v.covers(&d(1, 3)));
    assert!(!v.covers(&d(1, 4)));
    assert!(!v.covers(&d(2, 1)));
    assert!(v.covers(&d(2, 0)));
    assert!(!VersionVector::new().covers(&d(1, 1)));
}

// ------------------------------------------------------------------ VersionVector: compare / dominates

#[test]
fn compare_table() {
    // Case: every combination of empty / equal / ahead / behind / concurrent / disjoint vectors.
    // Expected: the Causality in each row (self relative to other), and dominates() is true
    // exactly for Equal and After.
    use Causality::*;
    type Row<'a> = (&'a str, &'a [(u8, u64)], &'a [(u8, u64)], Causality);
    let rows: &[Row] = &[
        ("both empty", &[], &[], Equal),
        ("same single entry", &[(1, 2)], &[(1, 2)], Equal),
        ("same two entries", &[(1, 2), (2, 5)], &[(1, 2), (2, 5)], Equal),
        ("empty vs non-empty", &[], &[(1, 1)], Before),
        ("non-empty vs empty", &[(1, 1)], &[], After),
        ("behind on one device", &[(1, 1)], &[(1, 2)], Before),
        ("ahead on one device", &[(1, 3)], &[(1, 2)], After),
        ("subset of devices", &[(1, 2)], &[(1, 2), (2, 1)], Before),
        ("superset of devices", &[(1, 2), (2, 1)], &[(1, 2)], After),
        ("behind on one, equal on other", &[(1, 1), (2, 4)], &[(1, 2), (2, 4)], Before),
        ("ahead on both", &[(1, 3), (2, 5)], &[(1, 2), (2, 4)], After),
        ("ahead on one, behind on other", &[(1, 3), (2, 1)], &[(1, 2), (2, 4)], Concurrent),
        ("disjoint devices", &[(1, 1)], &[(2, 1)], Concurrent),
        ("disjoint, three devices", &[(1, 1), (3, 9)], &[(2, 7)], Concurrent),
        ("explicit zero equals missing", &[(1, 0)], &[], Equal),
        ("explicit zero on other side", &[(1, 2)], &[(1, 2), (2, 0)], Equal),
        ("max counter ahead", &[(1, u64::MAX)], &[(1, u64::MAX - 1)], After),
    ];
    for (label, a, b, want) in rows {
        let (a, b) = (vv(a), vv(b));
        assert_eq!(a.compare(&b), *want, "{label}");
        assert_eq!(
            a.dominates(&b),
            matches!(want, Equal | After),
            "dominates: {label}"
        );
    }
}

#[test]
fn compare_is_antisymmetric() {
    // Case: swap the operands of Before / After / Concurrent / Equal pairs.
    // Expected: Before <-> After; Concurrent and Equal stay.
    let a = vv(&[(1, 1)]);
    let b = vv(&[(1, 2)]);
    let c = vv(&[(2, 1)]);
    assert_eq!(a.compare(&b), Causality::Before);
    assert_eq!(b.compare(&a), Causality::After);
    assert_eq!(a.compare(&c), Causality::Concurrent);
    assert_eq!(c.compare(&a), Causality::Concurrent);
    assert_eq!(a.compare(&a.clone()), Causality::Equal);
}

#[test]
fn vector_with_an_explicit_zero_entry_is_causally_equal_but_not_structurally_equal() {
    // Case: {dev1: 0} against {}.
    // Expected: (characterization) compare() says Equal and both dominate each other, while
    // `==` (which compares the stored maps) says they differ.
    let zero = vv(&[(1, 0)]);
    let empty = VersionVector::new();
    assert_eq!(zero.compare(&empty), Causality::Equal);
    assert!(zero.dominates(&empty) && empty.dominates(&zero));
    assert_ne!(zero, empty);
}

// ------------------------------------------------------------------ VersionVector: merge

#[test]
fn merge_takes_the_pointwise_maximum() {
    // Case: {1:3, 2:1} merged with {1:2, 2:4, 3:7}.
    // Expected: {1:3, 2:4, 3:7}.
    let mut a = vv(&[(1, 3), (2, 1)]);
    a.merge(&vv(&[(1, 2), (2, 4), (3, 7)]));
    assert_eq!(a, vv(&[(1, 3), (2, 4), (3, 7)]));
}

#[test]
fn merge_with_empty_changes_nothing_and_empty_takes_everything() {
    // Case: x.merge(empty) and empty.merge(x).
    // Expected: both equal x.
    let x = vv(&[(1, 3), (2, 1)]);
    let mut a = x.clone();
    a.merge(&VersionVector::new());
    assert_eq!(a, x);
    let mut b = VersionVector::new();
    b.merge(&x);
    assert_eq!(b, x);
}

#[test]
fn merge_is_idempotent_commutative_and_associative() {
    // Case: three vectors with overlapping devices.
    // Expected: a⊔a = a; a⊔b = b⊔a; (a⊔b)⊔c = a⊔(b⊔c) = {1:5, 2:4, 3:7, 4:1}.
    let a = vv(&[(1, 5), (2, 1)]);
    let b = vv(&[(1, 2), (2, 4), (3, 7)]);
    let c = vv(&[(3, 6), (4, 1)]);
    assert_eq!(a.merged(&a), a);
    assert_eq!(a.merged(&b), b.merged(&a));
    let left = a.merged(&b).merged(&c);
    let right = a.merged(&b.merged(&c));
    assert_eq!(left, right);
    assert_eq!(left, vv(&[(1, 5), (2, 4), (3, 7), (4, 1)]));
}

#[test]
fn merged_leaves_both_inputs_untouched_and_dominates_both() {
    // Case: two concurrent vectors.
    // Expected: inputs unchanged; the result dominates both; each input is Before the result.
    let a = vv(&[(1, 2)]);
    let b = vv(&[(2, 3)]);
    let m = a.merged(&b);
    assert_eq!(a, vv(&[(1, 2)]));
    assert_eq!(b, vv(&[(2, 3)]));
    assert!(m.dominates(&a) && m.dominates(&b));
    assert_eq!(a.compare(&m), Causality::Before);
    assert_eq!(b.compare(&m), Causality::Before);
}

#[test]
fn merge_of_disjoint_devices_is_the_union() {
    // Case: {1:1} merged with {2:1}.
    // Expected: {1:1, 2:1}.
    let mut a = vv(&[(1, 1)]);
    a.merge(&vv(&[(2, 1)]));
    assert_eq!(a, vv(&[(1, 1), (2, 1)]));
}

#[test]
fn next_dot_after_merge_continues_from_the_merged_counter() {
    // Case: local {1:2} merges a remote {1:5} (this device's own later writes seen elsewhere),
    // then writes.
    // Expected: the new dot is (dev1, 6).
    let mut a = vv(&[(1, 2)]);
    a.merge(&vv(&[(1, 5)]));
    assert_eq!(
        a.next_dot(dev(1)),
        Dot {
            device: dev(1),
            counter: 6
        }
    );
}

#[test]
fn write_after_merge_is_after_both_parents() {
    // Case: two concurrent replicas merge and one writes again.
    // Expected: the result compares After against both parents.
    let mut a = VersionVector::new();
    a.next_dot(dev(1));
    let mut b = VersionVector::new();
    b.next_dot(dev(2));
    let mut m = a.merged(&b);
    m.next_dot(dev(1));
    assert_eq!(m.compare(&a), Causality::After);
    assert_eq!(m.compare(&b), Causality::After);
    assert_eq!(m, vv(&[(1, 2), (2, 1)]));
}

// ------------------------------------------------------------------ VersionVector: serialisation

#[test]
fn vector_serialises_as_a_map_from_device_bytes_to_counter() {
    // Case: {dev1: 3}.
    // Expected: a1 50 01×16 03, and it decodes back.
    let v = vv(&[(1, 3)]);
    let mut want = vec![0xa1, 0x50];
    want.extend_from_slice(&[1; 16]);
    want.push(0x03);
    assert_eq!(to_cbor(&v).unwrap(), want);
    assert_eq!(from_cbor::<VersionVector>(&want), Ok(v));
}

#[test]
fn empty_and_large_vectors_round_trip() {
    // Case: the empty vector (a0) and one with 200 devices and large counters.
    // Expected: decode(encode(x)) == x.
    assert_eq!(to_cbor(&VersionVector::new()).unwrap(), vec![0xa0]);
    assert_eq!(
        from_cbor::<VersionVector>(&[0xa0]),
        Ok(VersionVector::new())
    );
    let big = VersionVector(
        (0..200u8)
            .map(|i| (dev(i), u64::MAX - i as u64))
            .collect::<BTreeMap<_, _>>(),
    );
    assert_eq!(
        from_cbor::<VersionVector>(&to_cbor(&big).unwrap()),
        Ok(big)
    );
}

#[test]
fn vector_decoding_rejects_bad_keys_and_values() {
    // Case: a map with a 15-byte key; a map with a text value; an array instead of a map.
    // Expected: CoreError::Protocol.
    let bad_key = ciborium::Value::Map(vec![(
        ciborium::Value::Bytes(vec![1; 15]),
        ciborium::Value::from(1u8),
    )]);
    let bad_value = ciborium::Value::Map(vec![(
        ciborium::Value::Bytes(vec![1; 16]),
        ciborium::Value::Text("1".into()),
    )]);
    let negative = ciborium::Value::Map(vec![(
        ciborium::Value::Bytes(vec![1; 16]),
        ciborium::Value::from(-1i8),
    )]);
    let array = ciborium::Value::Array(vec![]);
    for (label, v) in [
        ("15-byte key", bad_key),
        ("text value", bad_value),
        ("negative counter", negative),
        ("array", array),
    ] {
        assert!(
            matches!(
                from_cbor::<VersionVector>(&to_cbor(&v).unwrap()),
                Err(CoreError::Protocol(_))
            ),
            "{label}"
        );
    }
}
