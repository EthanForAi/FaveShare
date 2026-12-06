//! The signed membership log.
//!
//! Rules (see `docs/protocol.md` §5):
//! - Entries are applied in `(hlc, id)` order; duplicates (same id) count once.
//! - The first entry must be a self-signed `Add` (the founder). Its id is the group id.
//! - Every later entry is valid only if its author is a current (not removed) member at the
//!   point where it is applied and the signature verifies with the author's `sign_pub`.
//! - `Add` of a current member is a no-op; `Add` of a removed device re-admits it (with the
//!   keys in the entry). `Remove` of a removed or unknown device is a no-op.
//! - People (see `lp_model::people`): an `Add` with `person: None` belongs to the author's
//!   person; `Some(p)` is valid only if `p` is the new device itself (a new person) or the
//!   author's person. `PersonName` is valid only from one of that person's devices.
//! - `Rename` changes a device's name only when the device signed it itself; one signed by
//!   another member is valid (kept and forwarded) but a no-op.
//! - When entries arrive from a peer ([`accept_members`]) two extra checks apply: nothing
//!   may sort before the local founder entry, and nothing new is accepted from a device that
//!   is already removed locally (a removed device could otherwise back-date entries).

use crate::identity::{verify_signature, DeviceIdentity};
use lp_model::ids::Key32;
use lp_model::{CoreError, DeviceId, Hlc, Member, MemberEntry, MemberOp, People, RecordId, Result};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Longest device name accepted in a membership entry (bytes).
pub const MAX_NAME_BYTES: usize = 128;

/// Create and sign a new entry authored by `identity`.
pub fn sign_entry(identity: &DeviceIdentity, op: MemberOp, hlc: Hlc) -> MemberEntry {
    sign_entry_with_id(identity, RecordId::new(), op, hlc)
}

/// Like [`sign_entry`] with a chosen id.
pub fn sign_entry_with_id(
    identity: &DeviceIdentity,
    id: RecordId,
    op: MemberOp,
    hlc: Hlc,
) -> MemberEntry {
    let author = identity.device();
    let sig = identity
        .sign(&MemberEntry::signing_bytes(&id, &op, &author, hlc))
        .to_vec();
    MemberEntry {
        id,
        op,
        author,
        hlc,
        sig,
    }
}

/// Whether `entry.sig` is a valid signature by `sign_pub`.
pub fn signature_valid(entry: &MemberEntry, sign_pub: &Key32) -> bool {
    let msg = MemberEntry::signing_bytes(&entry.id, &entry.op, &entry.author, entry.hlc);
    verify_signature(sign_pub, &msg, &entry.sig)
}

fn order_key(e: &MemberEntry) -> (Hlc, RecordId) {
    (e.hlc, e.id)
}

/// Group membership derived from a log.
#[derive(Clone, Debug, Default)]
pub struct MembershipState {
    /// Every device ever added, in order of first admission (removed ones flagged).
    pub members: Vec<Member>,
    /// Highest `PasswordChanged` epoch in the log (1 if none: the founding epoch).
    pub epoch: u32,
    /// The founder entry's id (= group id), if the log is valid.
    pub genesis: Option<(Hlc, RecordId)>,
    /// The founding device.
    pub founder: Option<DeviceId>,
    /// Person → display name (`PersonName` entries).
    pub person_names: BTreeMap<DeviceId, String>,
    /// Ids of entries that are valid under the rules.
    pub valid: HashSet<RecordId>,
    index: HashMap<DeviceId, usize>,
}

impl MembershipState {
    pub fn member(&self, device: &DeviceId) -> Option<&Member> {
        self.index.get(device).map(|&i| &self.members[i])
    }
    /// Whether `device` is a current (not removed) member.
    pub fn is_member(&self, device: &DeviceId) -> bool {
        self.member(device).map(|m| !m.removed).unwrap_or(false)
    }
    /// Whether `device` was a member and has been removed.
    pub fn is_removed(&self, device: &DeviceId) -> bool {
        self.member(device).map(|m| m.removed).unwrap_or(false)
    }
    /// The current member whose Noise static key is `key`.
    pub fn by_dh_key(&self, key: &Key32) -> Option<&Member> {
        self.members.iter().find(|m| !m.removed && m.dh_pub == *key)
    }

    /// The person a device in the log belongs to (`None` if the device is unknown).
    pub fn person_of(&self, device: &DeviceId) -> Option<DeviceId> {
        self.member(device).map(|m| m.person)
    }

    /// Device → person view for visibility decisions (single-person view without a group).
    pub fn people(&self) -> People {
        let Some(founder) = self.founder else {
            return People::single();
        };
        let persons = self.members.iter().map(|m| (m.device, m.person)).collect();
        let founder_person = self.person_of(&founder).unwrap_or(founder);
        People::new(persons, self.person_names.clone(), founder_person)
    }

    fn apply(&mut self, e: &MemberEntry) -> bool {
        match &e.op {
            MemberOp::Add {
                device,
                name,
                kind,
                sign_pub,
                dh_pub,
                person,
            } => {
                if name.len() > MAX_NAME_BYTES {
                    return false;
                }
                // Whose device: the author's person unless it starts a new person. Nobody can
                // add a device to another person (that would hand it their private records).
                let founding = e.author == *device;
                let author_person = if founding {
                    // Only the founder entry is self-authored.
                    *device
                } else {
                    match self.person_of(&e.author) {
                        Some(p) => p,
                        None => return false,
                    }
                };
                // A person id that no current member uses yet starts a new person (a shared group
                // names people by their My devices id, not by the joining device's id). The
                // founder may name any person: nobody else is in the log yet.
                let unused = |p: &DeviceId| !self.members.iter().any(|m| !m.removed && m.person == *p);
                let person = match person {
                    None => author_person,
                    Some(p) if founding || p == device || *p == author_person || unused(p) => *p,
                    Some(_) => return false,
                };
                // A Noise key must identify exactly one current member.
                if self
                    .members
                    .iter()
                    .any(|m| !m.removed && m.dh_pub == *dh_pub && m.device != *device)
                {
                    return false;
                }
                let m = Member {
                    device: *device,
                    name: name.clone(),
                    kind: *kind,
                    sign_pub: *sign_pub,
                    dh_pub: *dh_pub,
                    removed: false,
                    person,
                };
                match self.index.get(device) {
                    Some(&i) if !self.members[i].removed => {} // already a member: no-op
                    Some(&i) => self.members[i] = m,           // re-admission
                    None => {
                        self.index.insert(*device, self.members.len());
                        self.members.push(m);
                    }
                }
            }
            MemberOp::Remove { device } => {
                if let Some(&i) = self.index.get(device) {
                    self.members[i].removed = true;
                }
            }
            MemberOp::Rename { device, name } => {
                if name.len() > MAX_NAME_BYTES {
                    return false;
                }
                // A device name belongs to that device alone: a `Rename` signed by any other
                // member (another of the same person's devices included) stays valid, so logs
                // keep converging with older builds, but changes nothing.
                if e.author != *device {
                    return true;
                }
                if let Some(&i) = self.index.get(device) {
                    if !self.members[i].removed {
                        self.members[i].name = name.clone();
                    }
                }
            }
            MemberOp::PasswordChanged { epoch } => {
                self.epoch = self.epoch.max(*epoch);
            }
            MemberOp::PersonName { person, name } => {
                if name.len() > MAX_NAME_BYTES || self.person_of(&e.author) != Some(*person) {
                    return false;
                }
                self.person_names.insert(*person, name.clone());
            }
        }
        true
    }
}

/// Sort and de-duplicate (first occurrence of an id wins).
fn ordered(entries: &[&MemberEntry]) -> Vec<MemberEntry> {
    let mut seen = HashSet::new();
    let mut v: Vec<MemberEntry> = entries
        .iter()
        .filter(|e| seen.insert(e.id))
        .map(|e| (*e).clone())
        .collect();
    v.sort_by_key(order_key);
    v
}

fn derive_refs(entries: &[&MemberEntry]) -> MembershipState {
    let mut st = MembershipState {
        epoch: 1,
        ..Default::default()
    };
    let sorted = ordered(entries);
    let mut iter = sorted.iter();
    let Some(first) = iter.next() else { return st };
    match &first.op {
        MemberOp::Add {
            device, sign_pub, ..
        } if *device == first.author && signature_valid(first, sign_pub) => {
            if !st.apply(first) {
                return st;
            }
            st.valid.insert(first.id);
            st.genesis = Some(order_key(first));
            st.founder = Some(first.author);
        }
        _ => return st,
    }
    for e in iter {
        let Some(author) = st.member(&e.author) else {
            continue;
        };
        if author.removed || !signature_valid(e, &author.sign_pub) {
            continue;
        }
        if st.apply(e) {
            st.valid.insert(e.id);
        }
    }
    st
}

/// Derive membership from a log (any order).
pub fn derive(log: &[MemberEntry]) -> MembershipState {
    let refs: Vec<&MemberEntry> = log.iter().collect();
    derive_refs(&refs)
}

/// Every device in the log, removed ones flagged.
pub fn members(log: &[MemberEntry]) -> Vec<Member> {
    derive(log).members
}

/// The current member whose Noise static key is `key`.
pub fn member_by_dh_key(log: &[MemberEntry], key: &Key32) -> Option<DeviceId> {
    derive(log).by_dh_key(key).map(|m| m.device)
}

/// Device → person view of a log (see `lp_model::people`).
pub fn people(log: &[MemberEntry]) -> People {
    derive(log).people()
}

/// People as seen from `me`, from the My devices log (`personal`) and the shared group's log
/// (`shared`, design-shared-groups.md). Without a shared group this is [`people`] of the
/// personal log. With one, the shared log names everyone, and a device there that claims my
/// person counts as mine only if it is me or a current member of my own group: nobody can make
/// a device "mine" from inside the shared group.
pub fn people_both(personal: &[MemberEntry], shared: &[MemberEntry], me: DeviceId) -> People {
    if shared.is_empty() {
        return people(personal);
    }
    let s = derive(shared);
    let mut view = s.people();
    let p = derive(personal);
    let my_person = p.person_of(&me).or(s.person_of(&me)).unwrap_or(me);
    let claimed: Vec<DeviceId> = view
        .pairs()
        .filter(|(d, person)| **person == my_person && **d != me && !p.is_member(d))
        .map(|(d, _)| *d)
        .collect();
    for d in claimed {
        view.detach(d);
    }
    view
}

/// Whether `device` is a current member.
pub fn is_member(log: &[MemberEntry], device: &DeviceId) -> bool {
    derive(log).is_member(device)
}

/// After a Noise handshake: the member that owns `peer_static`, or `NotMember` (TC17).
pub fn authenticate_member(log: &[MemberEntry], peer_static: &Key32) -> Result<DeviceId> {
    member_by_dh_key(log, peer_static).ok_or(CoreError::NotMember)
}

/// Check a complete log received from an admitter: the founder entry must have id
/// `group_id` and every entry must be valid.
pub fn verify_log(group_id: &[u8; 16], log: &[MemberEntry]) -> Result<MembershipState> {
    let st = derive(log);
    match st.genesis {
        Some((_, id)) if id.0 == *group_id => {}
        _ => {
            return Err(CoreError::Corrupt(
                "membership log has the wrong founder".into(),
            ))
        }
    }
    if log.iter().any(|e| !st.valid.contains(&e.id)) {
        return Err(CoreError::Corrupt(
            "membership log has invalid entries".into(),
        ));
    }
    Ok(st)
}

/// Verify `incoming` entries against `local_log` and return the valid ones that are not yet
/// in `local_log`, in `(hlc, id)` order (ready to append).
pub fn accept_members(local_log: &[MemberEntry], incoming: &[MemberEntry]) -> Vec<MemberEntry> {
    let local_ids: HashSet<RecordId> = local_log.iter().map(|e| e.id).collect();
    let local_state = derive(local_log);
    let mut seen = HashSet::new();
    let candidates: Vec<&MemberEntry> = incoming
        .iter()
        .filter(|e| !local_ids.contains(&e.id) && seen.insert(e.id))
        .filter(|e| match local_state.genesis {
            // A group exists locally: nothing may precede the founder, and nothing new is
            // taken from a device we already know was removed (back-dating defence).
            Some(g) => order_key(e) > g && !local_state.is_removed(&e.author),
            None => local_log.is_empty(),
        })
        .collect();
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut all: Vec<&MemberEntry> = local_log.iter().collect();
    all.extend(candidates.iter().copied());
    let st = derive_refs(&all);
    let mut out: Vec<MemberEntry> = candidates
        .into_iter()
        .filter(|e| st.valid.contains(&e.id))
        .cloned()
        .collect();
    out.sort_by_key(order_key);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::DeviceKind;

    pub(crate) fn add_op(id: &DeviceIdentity, name: &str) -> MemberOp {
        MemberOp::Add {
            device: id.device(),
            name: name.into(),
            kind: DeviceKind::Mac,
            sign_pub: id.sign_pub(),
            dh_pub: id.dh_pub(),
            person: None,
        }
    }

    fn add_as(id: &DeviceIdentity, name: &str, person: DeviceId) -> MemberOp {
        let mut op = add_op(id, name);
        if let MemberOp::Add { person: p, .. } = &mut op {
            *p = Some(person);
        }
        op
    }

    fn dev(n: u8) -> DeviceIdentity {
        DeviceIdentity::generate(DeviceId([n; 16]))
    }

    fn h(ms: u64) -> Hlc {
        Hlc::new(ms, 0)
    }

    // Case: founder A adds B, then removes B, then removes B again.
    // Expected: B is a member, found by DH key, authenticates as B; log verifies against the genesis id
    // but not a zero id. After removal B is not a member, members() has 2 entries with B removed,
    // authenticate_member gives Err(NotMember); the repeat removal is still accepted.
    #[test]
    fn founder_add_remove() {
        let a = dev(1);
        let b = dev(2);
        let genesis = sign_entry(&a, add_op(&a, "A"), h(1));
        let add_b = sign_entry(&a, add_op(&b, "B"), h(2));
        let log = vec![genesis.clone(), add_b.clone()];
        assert!(is_member(&log, &b.device()));
        assert_eq!(member_by_dh_key(&log, &b.dh_pub()), Some(b.device()));
        assert_eq!(authenticate_member(&log, &b.dh_pub()), Ok(b.device()));
        verify_log(&genesis.id.0, &log).unwrap();
        assert!(verify_log(&[0; 16], &log).is_err());

        let rm_b = sign_entry(&a, MemberOp::Remove { device: b.device() }, h(3));
        let mut log2 = log.clone();
        log2.push(rm_b.clone());
        assert!(!is_member(&log2, &b.device()));
        let ms = members(&log2);
        assert_eq!(ms.len(), 2);
        assert!(ms[1].removed);
        // TC17: a removed device's Noise key no longer authenticates.
        assert_eq!(
            authenticate_member(&log2, &b.dh_pub()),
            Err(CoreError::NotMember)
        );
        // Removing again is a no-op but valid.
        let rm_again = sign_entry(&a, MemberOp::Remove { device: b.device() }, h(4));
        assert_eq!(
            accept_members(&log2, std::slice::from_ref(&rm_again)),
            vec![rm_again]
        );
    }

    // Case: a founder entry signed by another device; a founder entry that is PasswordChanged; a valid genesis into an empty log.
    // Expected: members() is empty for both bad logs; accept_members(&[], [genesis]) returns [genesis].
    #[test]
    fn first_entry_must_be_self_signed_add() {
        let a = dev(1);
        let b = dev(2);
        // Founder entry signed by someone else.
        let bad = sign_entry(&b, add_op(&a, "A"), h(1));
        assert!(members(&[bad]).is_empty());
        // Founder entry that is not an Add.
        let bad = sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(1));
        assert!(members(&[bad]).is_empty());
        // A joiner with an empty log accepts a valid log.
        let g = sign_entry(&a, add_op(&a, "A"), h(1));
        assert_eq!(accept_members(&[], std::slice::from_ref(&g)), vec![g]);
    }

    // TC18 / TC26: a removed device's later entries are rejected everywhere.
    // Case: B, after A removed it at h10, adds C at h11 and a back-dated add at h5; a peer that has not
    // seen the removal receives [late add, removal] together.
    // Expected: both of B's adds are rejected (empty) and C is not a member; the other peer accepts only the removal.
    #[test]
    fn removed_device_entries_rejected() {
        let a = dev(1);
        let b = dev(2);
        let c = dev(3);
        let g = sign_entry(&a, add_op(&a, "A"), h(1));
        let add_b = sign_entry(&a, add_op(&b, "B"), h(2));
        let rm_b = sign_entry(&a, MemberOp::Remove { device: b.device() }, h(10));
        // B, after removal, tries to add C — once normally, once back-dated.
        let late = sign_entry(&b, add_op(&c, "C"), h(11));
        let backdated = sign_entry(&b, add_op(&c, "C2"), h(5));

        let local = vec![g.clone(), add_b.clone(), rm_b.clone()];
        assert!(accept_members(&local, std::slice::from_ref(&late)).is_empty());
        assert!(accept_members(&local, std::slice::from_ref(&backdated)).is_empty());
        assert!(!is_member(
            &[local.clone(), vec![late.clone()]].concat(),
            &c.device()
        ));

        // A member that had not yet seen the removal receives remove + late entry together.
        let other = vec![g.clone(), add_b.clone()];
        let acc = accept_members(&other, &[late.clone(), rm_b.clone()]);
        assert_eq!(acc, vec![rm_b.clone()]);
    }

    // TC18: forged signatures are rejected.
    // Case: entries with a forged author, a body changed after signing, a non-member author, and a back-dated fake genesis.
    // Expected: accept_members returns empty for each.
    #[test]
    fn forged_signature_rejected() {
        let a = dev(1);
        let b = dev(2);
        let mallory = dev(9);
        let g = sign_entry(&a, add_op(&a, "A"), h(1));
        let add_b = sign_entry(&a, add_op(&b, "B"), h(2));
        let local = vec![g.clone(), add_b];

        // Mallory claims A authored "add Mallory" but signs with her own key.
        let mut forged = sign_entry(&mallory, add_op(&mallory, "M"), h(3));
        forged.author = a.device();
        assert!(accept_members(&local, &[forged]).is_empty());

        // A valid entry whose body was changed after signing.
        let mut tampered = sign_entry(
            &a,
            MemberOp::Rename {
                device: b.device(),
                name: "B2".into(),
            },
            h(4),
        );
        tampered.op = MemberOp::Remove { device: b.device() };
        assert!(accept_members(&local, &[tampered]).is_empty());

        // Non-member author.
        let outsider = sign_entry(&mallory, MemberOp::Remove { device: b.device() }, h(5));
        assert!(accept_members(&local, &[outsider]).is_empty());

        // A self-signed back-dated "founder" cannot replace the real one.
        let fake_genesis = sign_entry(&mallory, add_op(&mallory, "M"), Hlc::new(0, 0));
        assert!(accept_members(&local, &[fake_genesis]).is_empty());
    }

    // Case: A adds C while B concurrently adds D, then D renames itself "Dee"; incoming batch is out of order and repeats add_c.
    // Expected: accepted entries are exactly [add_d, ren_d]; C and D are members, D is named "Dee";
    // members() is the same for the reversed log.
    #[test]
    fn concurrent_entries_kept_and_chained() {
        let a = dev(1);
        let b = dev(2);
        let c = dev(3);
        let d = dev(4);
        let g = sign_entry(&a, add_op(&a, "A"), h(1));
        let add_b = sign_entry(&a, add_op(&b, "B"), h(2));
        // Concurrently: A adds C, B adds D; then D renames itself.
        let add_c = sign_entry(&a, add_op(&c, "C"), h(5));
        let add_d = sign_entry(&b, add_op(&d, "D"), h(5));
        let ren_d = sign_entry(
            &d,
            MemberOp::Rename {
                device: d.device(),
                name: "Dee".into(),
            },
            h(6),
        );
        let local = vec![g.clone(), add_b.clone(), add_c.clone()];
        let acc = accept_members(&local, &[ren_d.clone(), add_d.clone(), add_c.clone()]);
        assert_eq!(acc, vec![add_d.clone(), ren_d.clone()]);
        let full = [local, acc].concat();
        let st = derive(&full);
        assert!(st.is_member(&c.device()) && st.is_member(&d.device()));
        assert_eq!(st.member(&d.device()).unwrap().name, "Dee");
        // Order of the log does not matter.
        let mut rev = full.clone();
        rev.reverse();
        assert_eq!(members(&rev), members(&full));
    }

    // Case: A adds B using A's own DH public key.
    // Expected: accept_members returns empty.
    #[test]
    fn duplicate_dh_key_rejected() {
        let a = dev(1);
        let b = dev(2);
        let g = sign_entry(&a, add_op(&a, "A"), h(1));
        let mut op = add_op(&b, "B");
        if let MemberOp::Add { dh_pub, .. } = &mut op {
            *dh_pub = a.dh_pub();
        }
        let e = sign_entry(&a, op, h(2));
        assert!(accept_members(&[g], &[e]).is_empty());
    }

    // Case: legacy add without person, A admits B as a new person, B adds its own device; A tries to add
    // a device as B's person; B2 and A each set B's person name.
    // Expected: A2 belongs to A, B and B2 to B; 2 people; unknown device maps to A's person; A's add-as-B
    // is rejected; only B2's name entry is accepted and B's name is "Ben".
    #[test]
    fn people_rules() {
        let a = dev(1);
        let a2 = dev(2);
        let b = dev(3);
        let b2 = dev(4);
        let c = dev(5);
        let g = sign_entry(&a, add_op(&a, "A"), h(1));
        // Legacy add (no person): the author's person.
        let add_a2 = sign_entry(&a, add_op(&a2, "A2"), h(2));
        // A admits B as a new person.
        let add_b = sign_entry(&a, add_as(&b, "B", b.device()), h(3));
        // B adds its own second device.
        let add_b2 = sign_entry(&b, add_as(&b2, "B2", b.device()), h(4));
        let log = vec![g.clone(), add_a2.clone(), add_b.clone(), add_b2.clone()];
        let st = derive(&log);
        assert_eq!(st.person_of(&a2.device()), Some(a.device()));
        assert_eq!(st.person_of(&b.device()), Some(b.device()));
        assert_eq!(st.person_of(&b2.device()), Some(b.device()));
        let people = st.people();
        assert_eq!(people.count(), 2);
        assert_eq!(people.person_of(&dev(9).device()), a.device());

        // A cannot add a device as B's (it would receive B's private records).
        let steal = sign_entry(&a, add_as(&c, "C", b.device()), h(5));
        assert!(accept_members(&log, std::slice::from_ref(&steal)).is_empty());

        // Names: only the person's own devices may set them.
        let name_b = sign_entry(
            &b2,
            MemberOp::PersonName {
                person: b.device(),
                name: "Ben".into(),
            },
            h(6),
        );
        let forged = sign_entry(
            &a,
            MemberOp::PersonName {
                person: b.device(),
                name: "Bob".into(),
            },
            h(7),
        );
        let acc = accept_members(&log, &[name_b.clone(), forged]);
        assert_eq!(acc, vec![name_b.clone()]);
        let full = [log, acc].concat();
        assert_eq!(derive(&full).people().name_of(&b.device()), Some("Ben"));
    }

    // Case: a founder entry and an Add of B signed the way a device from before teams signed them
    // (their op encoded with a pre-teams Add type that has no `person` field), sent in the
    // pre-teams entry encoding, then decoded with today's types; also today's encoding of a
    // legacy Add op as a generic map, and the decoded Add of B changed to name a person.
    // Expected: today's encoding of the op has no "person" key; the old entries decode with
    // person None; today's signing_bytes are byte-for-byte the old signed bytes;
    // signature_valid is true for both entries; verify_log of [founder, add B] succeeds with A and
    // B members of one person (A's); naming a person in the old Add makes its signature invalid.
    #[test]
    fn legacy_entries_keep_their_signatures() {
        use lp_model::ids::Key32;
        use serde::Serialize;

        // MemberOp::Add and MemberEntry as they were before `person` existed.
        #[derive(Serialize)]
        #[serde(tag = "op", rename_all = "snake_case")]
        enum LegacyOp {
            Add {
                device: DeviceId,
                name: String,
                kind: DeviceKind,
                sign_pub: Key32,
                dh_pub: Key32,
            },
        }
        #[derive(Serialize)]
        struct LegacyEntry {
            id: RecordId,
            op: LegacyOp,
            author: DeviceId,
            hlc: Hlc,
            #[serde(with = "lp_model::bytes::vec_bytes")]
            sig: Vec<u8>,
        }
        fn legacy_signed(
            author: &DeviceIdentity,
            added: &DeviceIdentity,
            name: &str,
            hlc: Hlc,
        ) -> (MemberEntry, Vec<u8>) {
            let id = RecordId::new();
            let op = LegacyOp::Add {
                device: added.device(),
                name: name.into(),
                kind: DeviceKind::Mac,
                sign_pub: added.sign_pub(),
                dh_pub: added.dh_pub(),
            };
            let mut signed = b"localpocket-member-v1".to_vec();
            signed.extend_from_slice(
                &lp_model::bytes::to_cbor(&(&id, &op, &author.device(), hlc)).unwrap(),
            );
            let sig = author.sign(&signed).to_vec();
            let wire = lp_model::bytes::to_cbor(&LegacyEntry {
                id,
                op,
                author: author.device(),
                hlc,
                sig,
            })
            .unwrap();
            (lp_model::bytes::from_cbor(&wire).unwrap(), signed)
        }

        // Today's encoding of a legacy op has no `person` key.
        let a = dev(1);
        let b = dev(2);
        let bytes = lp_model::bytes::to_cbor(&add_op(&a, "A")).unwrap();
        let v: ciborium::Value = lp_model::bytes::from_cbor(&bytes).unwrap();
        let has_person = v
            .as_map()
            .unwrap()
            .iter()
            .any(|(k, _)| k.as_text() == Some("person"));
        assert!(!has_person);

        let (genesis, genesis_signed) = legacy_signed(&a, &a, "A", h(1));
        let (add_b, add_b_signed) = legacy_signed(&a, &b, "B", h(2));
        assert_eq!(genesis.op, add_op(&a, "A"));
        assert_eq!(add_b.op, add_op(&b, "B"));
        for (e, signed) in [(&genesis, &genesis_signed), (&add_b, &add_b_signed)] {
            assert_eq!(
                &MemberEntry::signing_bytes(&e.id, &e.op, &e.author, e.hlc),
                signed
            );
            assert!(signature_valid(e, &a.sign_pub()));
        }
        let log = vec![genesis.clone(), add_b.clone()];
        let st = verify_log(&genesis.id.0, &log).unwrap();
        assert!(st.is_member(&a.device()) && st.is_member(&b.device()));
        assert_eq!(st.person_of(&b.device()), Some(a.device()));
        assert_eq!(st.person_of(&a.device()), Some(a.device()));

        let mut tampered = add_b;
        if let MemberOp::Add { person, .. } = &mut tampered.op {
            *person = Some(b.device());
        }
        assert!(!signature_valid(&tampered, &a.sign_pub()));
    }

    // Case: log with only genesis; log with genesis plus PasswordChanged epoch 3 and epoch 2 (out of order).
    // Expected: epoch is 1 for genesis alone and 3 for the full log.
    #[test]
    fn password_epoch_tracked() {
        let a = dev(1);
        let g = sign_entry(&a, add_op(&a, "A"), h(1));
        let p3 = sign_entry(&a, MemberOp::PasswordChanged { epoch: 3 }, h(3));
        let p2 = sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(2));
        assert_eq!(derive(std::slice::from_ref(&g)).epoch, 1);
        assert_eq!(derive(&[g, p3, p2]).epoch, 3);
    }

    fn rename(by: &DeviceIdentity, device: &DeviceIdentity, name: &str, ms: u64) -> MemberEntry {
        sign_entry(
            by,
            MemberOp::Rename {
                device: device.device(),
                name: name.into(),
            },
            h(ms),
        )
    }

    // Case: founder Mac A adds iPhone B as the same person (Add person None), and teammate C
    // (a new person). Then B renames A, C renames A and A renames B: each entry is signed by a
    // current member about another device.
    // Expected: accept_members accepts all three (valid: the logs keep converging with older
    // builds), but no name changes: A stays "Mac", B stays "iPhone".
    #[test]
    fn rename_of_another_device_is_valid_but_changes_nothing() {
        let a = dev(1);
        let b = dev(2);
        let c = dev(3);
        let g = sign_entry(&a, add_op(&a, "Mac"), h(1));
        let add_b = sign_entry(&a, add_op(&b, "iPhone"), h(2));
        let add_c = sign_entry(&a, add_as(&c, "Anna's Pixel", c.device()), h(3));
        let local = vec![g, add_b, add_c];
        let foreign = vec![
            rename(&b, &a, "WenXu Mac", 4),
            rename(&c, &a, "Not yours", 5),
            rename(&a, &b, "Mac's iPhone", 6),
        ];
        let acc = accept_members(&local, &foreign);
        assert_eq!(acc, foreign);
        let st = derive(&[local, acc].concat());
        assert_eq!(st.member(&a.device()).unwrap().name, "Mac");
        assert_eq!(st.member(&b.device()).unwrap().name, "iPhone");
        assert_eq!(st.member(&c.device()).unwrap().name, "Anna's Pixel");
        assert_eq!(st.valid.len(), 6);
    }

    // Case: A and B (same person) rename themselves at the same time (same HLC ms), each twice,
    // and the entries arrive in every order (forward, reversed, interleaved with a foreign
    // rename of each by the other in between).
    // Expected: A is "Studio Mac", B is "Pocket" in every order: the last own rename wins per
    // device and the other device's renames never apply.
    #[test]
    fn simultaneous_own_renames_stay_per_device() {
        let a = dev(1);
        let b = dev(2);
        let g = sign_entry(&a, add_op(&a, "Mac"), h(1));
        let add_b = sign_entry(&a, add_op(&b, "iPhone"), h(2));
        let entries = vec![
            rename(&a, &a, "Desk Mac", 10),
            rename(&b, &b, "My phone", 10),
            rename(&b, &a, "Hijack", 11),
            rename(&a, &b, "Hijack", 11),
            rename(&a, &a, "Studio Mac", 12),
            rename(&b, &b, "Pocket", 12),
        ];
        let orders = [
            entries.clone(),
            entries.iter().rev().cloned().collect::<Vec<_>>(),
            vec![
                entries[5].clone(),
                entries[2].clone(),
                entries[0].clone(),
                entries[3].clone(),
                entries[4].clone(),
                entries[1].clone(),
            ],
        ];
        for log in orders {
            let full = [vec![g.clone(), add_b.clone()], log].concat();
            let st = derive(&full);
            assert_eq!(st.member(&a.device()).unwrap().name, "Studio Mac");
            assert_eq!(st.member(&b.device()).unwrap().name, "Pocket");
        }
    }

    // Case: B renames itself, then A removes B, then B's later self-rename (back-dated after
    // the removal is impossible: B is removed) and A's re-admission of B with name "iPhone 2".
    // Expected: the rename before removal applies ("Old phone"); after removal B's entry is
    // invalid; re-admission sets the name from the Add ("iPhone 2").
    #[test]
    fn own_rename_around_removal_and_readmission() {
        let a = dev(1);
        let b = dev(2);
        let g = sign_entry(&a, add_op(&a, "Mac"), h(1));
        let add_b = sign_entry(&a, add_op(&b, "iPhone"), h(2));
        let r1 = rename(&b, &b, "Old phone", 3);
        let rm = sign_entry(&a, MemberOp::Remove { device: b.device() }, h(4));
        let st = derive(&[g.clone(), add_b.clone(), r1.clone(), rm.clone()]);
        assert_eq!(st.member(&b.device()).unwrap().name, "Old phone");
        let r2 = rename(&b, &b, "After removal", 5);
        assert!(accept_members(&[g.clone(), add_b.clone(), r1.clone(), rm.clone()], &[r2]).is_empty());
        let readd = sign_entry(&a, add_op(&b, "iPhone 2"), h(6));
        let st = derive(&[g, add_b, r1, rm, readd]);
        assert!(st.is_member(&b.device()));
        assert_eq!(st.member(&b.device()).unwrap().name, "iPhone 2");
    }
}
