//! People and who may see a record (team sharing).
//!
//! A group is a team of people. Every device belongs to one person; a person is identified by
//! the [`DeviceId`] of their first device (the device whose `Add` entry started that person).
//! Every favorite and collection is either visible to the whole team ([`Visibility::Team`])
//! or only to one person's devices ([`Visibility::Private`]).
//!
//! The person rules (`lp-crypto::membership` applies them while deriving the log):
//! - The founder is its own person.
//! - `Add { person: None }` (every entry written before teams existed): same person as the
//!   author. So a group from before teams is one person with all its devices.
//! - `Add { person: Some(p) }` with `p == device`: a new person.
//! - `Add { person: Some(p) }` otherwise: valid only if `p` is the author's person (a device
//!   can only be added as yours by one of your own devices).
//!
//! A record without an explicit visibility is private to its creator's person: for a
//! favorite the person of `origin_device`, for a collection the person of the device that
//! wrote its name. A creator that is not in the log (the record comes from an earlier group)
//! counts as the person of the device looking at it ([`People::seen_from`]): such a record is
//! private to whoever holds it, so it never crosses to another person unless shared.

use crate::ids::DeviceId;
use crate::records::{CollectionRecord, FavoriteRecord, MemberEntry, MemberOp, SyncRecord};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Who may see a favorite or collection.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Visibility {
    /// Every device of every person in the team.
    Team,
    /// Only the devices of this person.
    Private(DeviceId),
}

/// Whether a membership log uses anything a device built before teams cannot verify or
/// would mishandle (an `Add` naming a person, a person's name). Sync with such old devices
/// is refused ("Update FaveShare on …").
pub fn log_uses_teams(log: &[MemberEntry]) -> bool {
    log.iter().any(|e| {
        matches!(
            e.op,
            MemberOp::Add {
                person: Some(_),
                ..
            } | MemberOp::PersonName { .. }
        )
    })
}

/// Device → person mapping derived from the membership log.
///
/// [`People::default`] is the single-person view used when there is no log information (tools,
/// tests): everyone is the same person, so every record is visible everywhere, exactly the
/// behaviour from before teams.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct People {
    /// Device → person, for every device in the log (removed ones included).
    persons: BTreeMap<DeviceId, DeviceId>,
    /// Person → display name (set by the person's own devices).
    names: BTreeMap<DeviceId, String>,
    /// The founder's person.
    founder: Option<DeviceId>,
    /// The device this view belongs to; devices unknown to the log map to its person.
    local: Option<DeviceId>,
}

impl People {
    /// Build from a derived mapping. `founder` is the group's founding device.
    pub fn new(
        persons: BTreeMap<DeviceId, DeviceId>,
        names: BTreeMap<DeviceId, String>,
        founder: DeviceId,
    ) -> Self {
        People {
            persons,
            names,
            founder: Some(founder),
            local: None,
        }
    }

    /// Treat `device` as a person of its own (a device that claims a person it may not
    /// belong to: it then never counts as that person).
    pub fn detach(&mut self, device: DeviceId) {
        if self.founder.is_some() {
            self.persons.insert(device, device);
        }
    }

    /// The device → person pairs (removed devices included).
    pub fn pairs(&self) -> impl Iterator<Item = (&DeviceId, &DeviceId)> {
        self.persons.iter()
    }

    /// This view as seen from `device`: creators unknown to the log count as its person.
    pub fn seen_from(mut self, device: DeviceId) -> Self {
        self.local = Some(device);
        self
    }

    /// No group information: one person, everything visible.
    pub fn single() -> Self {
        People::default()
    }

    /// Whether this is the single-person view (no team information).
    pub fn is_single(&self) -> bool {
        self.founder.is_none()
    }

    /// The person a device belongs to.
    pub fn person_of(&self, device: &DeviceId) -> DeviceId {
        let Some(founder) = self.founder else {
            return DeviceId::default();
        };
        if let Some(p) = self.persons.get(device) {
            return *p;
        }
        self.local
            .and_then(|l| self.persons.get(&l).copied())
            .unwrap_or(founder)
    }

    /// Display name of a person, if they set one.
    pub fn name_of(&self, person: &DeviceId) -> Option<&str> {
        self.names.get(person).map(String::as_str)
    }

    /// Every person with at least one device in the log, in id order.
    pub fn persons(&self) -> Vec<DeviceId> {
        let set: BTreeSet<DeviceId> = self.persons.values().copied().collect();
        set.into_iter().collect()
    }

    /// Number of people (1 for the single-person view).
    pub fn count(&self) -> usize {
        if self.is_single() {
            1
        } else {
            self.persons().len().max(1)
        }
    }

    /// Whether `device` may see a record with visibility `v`.
    pub fn allows(&self, v: &Visibility, device: &DeviceId) -> bool {
        if self.is_single() {
            return true;
        }
        match v {
            Visibility::Team => true,
            Visibility::Private(p) => *p == self.person_of(device),
        }
    }

    /// Effective visibility of a favorite.
    pub fn favorite_visibility(&self, f: &FavoriteRecord) -> Visibility {
        match &f.visibility {
            Some(v) => v.value,
            None => Visibility::Private(self.person_of(&f.origin_device)),
        }
    }

    /// Effective visibility of a collection.
    pub fn collection_visibility(&self, c: &CollectionRecord) -> Visibility {
        match &c.visibility {
            Some(v) => v.value,
            None => Visibility::Private(self.person_of(&c.name.dot.device)),
        }
    }

    /// Effective visibility of any record.
    pub fn visibility(&self, r: &SyncRecord) -> Visibility {
        match r {
            SyncRecord::Favorite(f) => self.favorite_visibility(f),
            SyncRecord::Collection(c) => self.collection_visibility(c),
        }
    }

    /// Whether `device` may see this record's content.
    pub fn may_see(&self, r: &SyncRecord, device: &DeviceId) -> bool {
        self.allows(&self.visibility(r), device)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Case: People::single() (also People::default() and its seen_from(d) view), several viewers
    // and Team / Private items of several devices.
    // Expected: is_single is true; allows is true for every viewer and every visibility (Team,
    // private to the viewer, private to another device); count is 1; person_of is
    // DeviceId::default() for every device; persons() is empty; name_of is None; a favorite and a
    // collection without explicit visibility are Private(DeviceId::default()) and may_see is true
    // for every viewer.
    #[test]
    fn single_allows_everything() {
        let ids = [
            DeviceId([1; 16]),
            DeviceId([2; 16]),
            DeviceId([9; 16]),
            DeviceId::default(),
        ];
        for p in [
            People::single(),
            People::default(),
            People::single().seen_from(ids[0]),
        ] {
            assert!(p.is_single());
            assert_eq!(p.count(), 1);
            assert!(p.persons().is_empty());
            for viewer in &ids {
                assert_eq!(p.person_of(viewer), DeviceId::default());
                assert_eq!(p.name_of(viewer), None);
                assert!(p.allows(&Visibility::Team, viewer));
                assert!(p.allows(&Visibility::Private(*viewer), viewer));
                for owner in &ids {
                    assert!(p.allows(&Visibility::Private(*owner), viewer));
                }
            }
            let fav = SyncRecord::Favorite(FavoriteRecord::new(
                crate::ids::RecordId::new(),
                crate::records::FavoriteKind::Text,
                ids[2],
                crate::clock::Hlc::new(1, 0),
                "t".into(),
                None,
                None,
                None,
            ));
            let col = SyncRecord::Collection(CollectionRecord::new(
                crate::ids::RecordId::new(),
                ids[1],
                crate::clock::Hlc::new(1, 0),
                "c".into(),
                None,
                0,
            ));
            for r in [&fav, &col] {
                assert_eq!(p.visibility(r), Visibility::Private(DeviceId::default()));
                for viewer in &ids {
                    assert!(p.may_see(r, viewer));
                }
            }
        }
    }

    // Case: persons a (devices a, a2) and b, founder a; an unknown creator x.
    // Expected: count 2; a's private item is visible to a2, not to b; Team items visible to b; x
    // belongs to a, but seen_from(b) puts x in b's person and seen_from(a2) in a's.
    #[test]
    fn private_is_per_person_and_unknown_devices_are_the_founders() {
        let (a, a2, b, x) = (
            DeviceId([1; 16]),
            DeviceId([2; 16]),
            DeviceId([3; 16]),
            DeviceId([7; 16]),
        );
        let persons = BTreeMap::from([(a, a), (a2, a), (b, b)]);
        let p = People::new(persons, BTreeMap::new(), a);
        assert_eq!(p.count(), 2);
        assert!(p.allows(&Visibility::Private(a), &a2));
        assert!(!p.allows(&Visibility::Private(a), &b));
        assert!(p.allows(&Visibility::Team, &b));
        assert_eq!(p.person_of(&x), a);
        // A creator from an earlier group counts as the viewer's person.
        assert_eq!(p.clone().seen_from(b).person_of(&x), b);
        assert_eq!(p.seen_from(a2).person_of(&x), a);
    }
}
