//! My devices moving together (`docs/protocol.md` §3.7): "Add my device" links any number
//! of devices, so a device that becomes another device's own device never leaves its other
//! devices behind.
//!
//! When a device D that already has other devices of its own (group `old`) joins another
//! group `new` as one of the inviter's devices, it
//! 1. adds its other devices from `old` to `new` itself (signed `Add` entries, "my device"),
//! 2. keeps `old`'s configuration and log, and tells each of those devices where it went the
//!    next time it sees one nearby:
//!
//! ```text
//! D -> E  Noise XX, prologue moved_prologue(old.group_id)
//! D -> E  Moved { v, config, log }      (new's configuration and membership log)
//! E -> D  Done | Refused
//! ```
//!
//! E accepts only from a current device of its own person in `old` (checked against its own
//! `old` log after the handshake), and only a log of `new` that lists E with its keys and D
//! as current members of the same person. E then moves to `new` and does the same for its
//! own devices from `old`.

use crate::group::GroupConfig;
use crate::membership::{self, MembershipState};
use lp_model::ids::Key32;
use lp_model::{CoreError, DeviceId, Member, MemberEntry, Result};
use serde::{Deserialize, Serialize};

/// Noise prologue of a "moved" connection (the old group's id, apart from sync sessions).
pub const MOVED_PROLOGUE_PREFIX: &[u8] = b"faveshare-moved-v1";
/// Version of the moved message.
pub const MOVED_VERSION: u32 = 1;

pub fn moved_prologue(old_group_id: &[u8; 16]) -> Vec<u8> {
    let mut p = MOVED_PROLOGUE_PREFIX.to_vec();
    p.extend_from_slice(old_group_id);
    p
}

/// Device that moved → one of its devices still in the old group.
#[derive(Serialize, Deserialize)]
pub enum MovedMsg {
    Moved {
        v: u32,
        config: GroupConfig,
        log: Vec<MemberEntry>,
    },
}

/// The answer.
#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
pub enum MovedReply {
    /// Moved to the new group.
    Done,
    /// Not moved (the log did not admit it, or it is busy).
    Refused,
}

/// The current devices of `me`'s person in `log`, other than `me` itself: the devices that
/// come along when `me` joins another group as someone's own device.
pub fn own_devices(log: &[MemberEntry], me: &DeviceId) -> Vec<Member> {
    let st = membership::derive(log);
    let Some(person) = st.is_member(me).then(|| st.person_of(me)).flatten() else {
        return Vec::new();
    };
    st.members
        .into_iter()
        .filter(|m| !m.removed && m.device != *me && m.person == person)
        .collect()
}

/// The device at the other end of a moved connection (its static key `peer`), if it is one
/// of `me`'s own current devices in `log`.
pub fn own_device_by_key(log: &[MemberEntry], me: &DeviceId, peer: &Key32) -> Result<Member> {
    own_devices(log, me)
        .into_iter()
        .find(|m| m.dh_pub == *peer)
        .ok_or(CoreError::NotMember)
}

/// Only the entries that count (a stored entry can stop counting after it was accepted); the
/// receiving side refuses a log with invalid entries.
pub fn valid_entries(log: &[MemberEntry]) -> Vec<MemberEntry> {
    let valid = membership::derive(log).valid;
    log.iter().filter(|e| valid.contains(&e.id)).cloned().collect()
}

/// Check a moved message: a valid log of another group than `old_group_id` that lists this
/// device (`me`, `my_sign`, `my_dh`) with its keys and the sender (static key `sender`) as
/// current members of the same person.
pub fn check_moved(
    old_group_id: &[u8; 16],
    config: &GroupConfig,
    log: &[MemberEntry],
    me: &DeviceId,
    my_sign: &Key32,
    my_dh: &Key32,
    sender: &Key32,
) -> Result<MembershipState> {
    if config.group_id == *old_group_id {
        return Err(CoreError::Invalid("that is the same group".into()));
    }
    if !config.kdf.within_max() {
        return Err(CoreError::Protocol("KDF parameters out of range".into()));
    }
    let st = membership::verify_log(&config.group_id, log)?;
    let mine = st
        .member(me)
        .filter(|m| !m.removed && m.sign_pub == *my_sign && m.dh_pub == *my_dh)
        .map(|m| m.person);
    let theirs = st
        .members
        .iter()
        .find(|m| !m.removed && m.dh_pub == *sender)
        .map(|m| m.person);
    match (mine, theirs) {
        (Some(a), Some(b)) if a == b => Ok(st),
        _ => Err(CoreError::Protocol(
            "the moved log does not list both devices as one person's".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::group::GroupManager;
    use crate::identity::DeviceIdentity;
    use crate::invite::{invite_entries_in, InviteJoiner};
    use crate::kdf::KdfParams;
    use crate::membership::{accept_members, sign_entry};
    use crate::secret_store::{MemorySecretStore, SecretStore};
    use lp_model::{DeviceKind, Hlc, MemberOp};
    use std::sync::Arc;

    const PW: &str = "correct horse battery";

    fn ident(n: u8) -> Arc<DeviceIdentity> {
        Arc::new(DeviceIdentity::generate(DeviceId([n; 16])))
    }

    fn joiner(d: &DeviceIdentity, name: &str) -> InviteJoiner {
        InviteJoiner {
            device: d.device(),
            name: name.into(),
            kind: DeviceKind::Iphone,
            sign_pub: d.sign_pub(),
            dh_pub: d.dh_pub(),
            person: None,
        }
    }

    /// A group founded by `founder`, with `mine` added as its devices and `others` as new
    /// people. Returns (config, log).
    fn group(
        founder: &Arc<DeviceIdentity>,
        mine: &[&Arc<DeviceIdentity>],
        others: &[&Arc<DeviceIdentity>],
    ) -> (GroupConfig, Vec<MemberEntry>) {
        let store: Arc<dyn SecretStore> = Arc::new(MemorySecretStore::new());
        let m = GroupManager::new(store, founder.clone());
        let (cfg, first) = m
            .create_group_with_params(PW, "F", DeviceKind::Mac, Hlc::new(1, 0), KdfParams::INSECURE_TEST)
            .unwrap();
        let mut log = vec![first];
        let mut t = 2;
        for (list, as_mine) in [(mine, true), (others, false)] {
            for d in list.iter() {
                let mut j = joiner(d, "D");
                if !as_mine {
                    j.person = Some(d.device());
                }
                let e = invite_entries_in(&log, founder, &j, Hlc::new(t, 0), as_mine, None).unwrap();
                t += 2;
                log.extend(accept_members(&log, &e));
            }
        }
        (cfg, log)
    }

    // Case: old group of B (founder), BPhone and BPad (B's own devices) and Mate (a new person);
    // BPad then removed.
    // Expected: own_devices(B) lists BPhone only (not B itself, not Mate, not the removed BPad);
    // own_device_by_key finds BPhone by its key and refuses Mate's key, BPad's key and an unknown
    // key with NotMember; a device that is not a current member has no own devices.
    #[test]
    fn only_my_current_devices_come_along_and_may_tell_me() {
        let (b, bphone, bpad, mate, stranger) = (ident(1), ident(2), ident(3), ident(4), ident(5));
        let (_, mut log) = group(&b, &[&bphone, &bpad], &[&mate]);
        let rm = sign_entry(&b, MemberOp::Remove { device: bpad.device() }, Hlc::new(100, 0));
        log.extend(accept_members(&log, &[rm]));
        let mine: Vec<DeviceId> = own_devices(&log, &b.device()).iter().map(|m| m.device).collect();
        assert_eq!(mine, vec![bphone.device()]);
        assert_eq!(own_device_by_key(&log, &b.device(), &bphone.dh_pub()).unwrap().device, bphone.device());
        for k in [mate.dh_pub(), bpad.dh_pub(), stranger.dh_pub()] {
            assert_eq!(own_device_by_key(&log, &b.device(), &k).unwrap_err(), CoreError::NotMember);
        }
        assert!(own_devices(&log, &bpad.device()).is_empty(), "removed: nobody comes along");
        assert!(own_devices(&log, &stranger.device()).is_empty());
    }

    // Case: new group founded by A with B and BPhone as A's own devices and Mate as a new person;
    // BPhone checks moved messages from various senders and logs.
    // Expected: from B with that log → Ok. Refused: the same group id as the old one; a sender
    // that is another person's device (Mate); a sender not in the log; a log without BPhone; a
    // log listing BPhone with other keys; a log with an invalid (tampered) entry; KDF parameters
    // out of range.
    #[test]
    fn a_moved_message_must_list_both_devices_as_one_person() {
        let (a, b, bphone, mate, stranger) = (ident(1), ident(2), ident(3), ident(4), ident(5));
        let (cfg, log) = group(&a, &[&b, &bphone], &[&mate]);
        let old_id = [9u8; 16];
        let check = |cfg: &GroupConfig, log: &[MemberEntry], sender: &Arc<DeviceIdentity>, me: &Arc<DeviceIdentity>| {
            check_moved(&old_id, cfg, log, &me.device(), &me.sign_pub(), &me.dh_pub(), &sender.dh_pub())
        };
        assert!(check(&cfg, &log, &b, &bphone).is_ok());
        assert!(check_moved(&cfg.group_id, &cfg, &log, &bphone.device(), &bphone.sign_pub(), &bphone.dh_pub(), &b.dh_pub()).is_err(), "same group");
        assert!(check(&cfg, &log, &mate, &bphone).is_err(), "another person's device");
        assert!(check(&cfg, &log, &stranger, &bphone).is_err(), "not in the log");
        let (cfg2, log2) = group(&a, &[&b], &[]);
        assert!(check(&cfg2, &log2, &b, &bphone).is_err(), "log without me");
        let impostor = Arc::new(DeviceIdentity::generate(bphone.device())); // same id, new keys
        assert!(check(&cfg, &log, &b, &impostor).is_err(), "listed with other keys");
        let mut bad = log.clone();
        bad.last_mut().unwrap().sig[0] ^= 1;
        assert!(check(&cfg, &bad, &b, &bphone).is_err(), "tampered entry");
        let mut huge = cfg.clone();
        huge.kdf.m_kib = u32::MAX;
        assert!(check(&huge, &log, &b, &bphone).is_err(), "KDF out of range");
    }

    // Case: the old group's prologue for two group ids.
    // Expected: different from each other and from the sync session prologue of the same id.
    #[test]
    fn moved_prologue_is_its_own() {
        let p1 = moved_prologue(&[1; 16]);
        assert_ne!(p1, moved_prologue(&[2; 16]));
        assert_ne!(p1, crate::channel::session_prologue(&[1; 16]));
    }
}
