//! Delivery status and tombstone collection (architecture §6.2, §6.4).

use lp_model::{Hlc, PeerCursor, STALE_MEMBER_MS};

/// What the UI shows for one record and one peer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryState {
    /// The peer has acknowledged the record's latest change.
    Synced,
    /// Not acknowledged yet, but a session with the peer is running.
    Sending,
    /// Not acknowledged and the peer is unreachable.
    Waiting,
}

/// Whether a record whose latest change has sequence number `last_change_seq` has reached a
/// peer that acknowledged everything up to `sent_acked_seq`.
pub fn is_delivered(last_change_seq: u64, sent_acked_seq: u64) -> bool {
    last_change_seq <= sent_acked_seq
}

/// Delivery state of one record for one peer.
pub fn delivery_state(
    last_change_seq: u64,
    sent_acked_seq: u64,
    session_active: bool,
) -> DeliveryState {
    if is_delivered(last_change_seq, sent_acked_seq) {
        DeliveryState::Synced
    } else if session_active {
        DeliveryState::Sending
    } else {
        DeliveryState::Waiting
    }
}

/// Whether a member has not been seen for longer than [`STALE_MEMBER_MS`]. A member never
/// seen (`last_seen == 0`) is not stale.
pub fn is_stale(cursor: &PeerCursor, now: Hlc) -> bool {
    cursor.last_seen != Hlc::ZERO
        && now.millis().saturating_sub(cursor.last_seen.millis()) > STALE_MEMBER_MS
}

/// Highest local change-log sequence number whose tombstones may be collected: every current,
/// non-stale member has acknowledged it. Pass the cursors of current (not removed) members
/// only. Stale members are ignored; they must do a full reconciliation when they return.
/// With no (non-stale) member, everything up to `local_seq` is safe.
pub fn safe_tombstone_seq(member_cursors: &[PeerCursor], now: Hlc, local_seq: u64) -> u64 {
    member_cursors
        .iter()
        .filter(|c| !is_stale(c, now))
        .map(|c| c.sent_acked_seq)
        .min()
        .unwrap_or(local_seq)
        .min(local_seq)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: is_delivered(5,5), (6,5); delivery_state (3,5,false), (6,5,true), (6,5,false).
    // Expected: true, false; Synced, Sending, Waiting.
    #[test]
    fn delivery() {
        assert!(is_delivered(5, 5));
        assert!(!is_delivered(6, 5));
        assert_eq!(delivery_state(3, 5, false), DeliveryState::Synced);
        assert_eq!(delivery_state(6, 5, true), DeliveryState::Sending);
        assert_eq!(delivery_state(6, 5, false), DeliveryState::Waiting);
    }

    // Case: safe_tombstone_seq with fresh acks 40 and 25 plus a stale ack 2; only stale; no members; fresh plus never-seen; local seq 50.
    // Expected: 25, 50, 50 and 0; the stale cursor is_stale is true.
    #[test]
    fn tombstone_seq_ignores_stale_members() {
        let now = Hlc::new(STALE_MEMBER_MS * 3, 0);
        let fresh = PeerCursor {
            sent_acked_seq: 40,
            last_seen: Hlc::new(STALE_MEMBER_MS * 3 - 1000, 0),
            needs_full_reconcile: false,
        };
        let fresh2 = PeerCursor {
            sent_acked_seq: 25,
            last_seen: Hlc::new(STALE_MEMBER_MS * 3 - 5, 0),
            needs_full_reconcile: false,
        };
        let stale = PeerCursor {
            sent_acked_seq: 2,
            last_seen: Hlc::new(STALE_MEMBER_MS, 0),
            needs_full_reconcile: false,
        };
        let never = PeerCursor::default();
        assert_eq!(
            safe_tombstone_seq(&[fresh.clone(), fresh2.clone(), stale.clone()], now, 50),
            25
        );
        assert_eq!(
            safe_tombstone_seq(std::slice::from_ref(&stale), now, 50),
            50
        );
        assert_eq!(safe_tombstone_seq(&[], now, 50), 50);
        assert_eq!(safe_tombstone_seq(&[fresh, never], now, 50), 0);
        assert!(is_stale(&stale, now));
    }
}
