//! People and visibility (`people`): who may see a favorite or collection in a team.

use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::ids::Key32;
use lp_model::{
    log_uses_teams, CollectionRecord, CoreError, DeviceId, DeviceKind, Dot, FavoriteKind,
    FavoriteRecord, Field, Hlc, MemberEntry, MemberOp, People, RecordId, SyncRecord, Visibility,
};
use std::collections::BTreeMap;

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}

// Devices used throughout: Anna has A1 and A2, Ben has B1, X is in no log.
const A1: u8 = 1;
const A2: u8 = 2;
const B1: u8 = 3;
const X: u8 = 9;

/// Anna (founder, devices A1 + A2) and Ben (device B1).
fn team() -> People {
    let persons = BTreeMap::from([(dev(A1), dev(A1)), (dev(A2), dev(A1)), (dev(B1), dev(B1))]);
    let names = BTreeMap::from([(dev(A1), "Anna".to_string())]);
    People::new(persons, names, dev(A1))
}

fn favorite_by(origin: u8, visibility: Option<Visibility>) -> FavoriteRecord {
    let mut f = FavoriteRecord::new(
        RecordId([0xf0; 16]),
        FavoriteKind::Text,
        dev(origin),
        Hlc::new(1, 0),
        "t".into(),
        Some("b".into()),
        None,
        None,
    );
    f.visibility = visibility.map(|v| {
        Field::new(
            v,
            Dot {
                device: dev(origin),
                counter: 2,
            },
            Hlc::new(2, 0),
        )
    });
    f
}

fn collection_by(creator: u8, visibility: Option<Visibility>) -> CollectionRecord {
    let mut c = CollectionRecord::new(
        RecordId([0xc0; 16]),
        dev(creator),
        Hlc::new(1, 0),
        "c".into(),
        None,
        0,
    );
    c.visibility = visibility.map(|v| {
        Field::new(
            v,
            Dot {
                device: dev(creator),
                counter: 2,
            },
            Hlc::new(2, 0),
        )
    });
    c
}

fn entry(op: MemberOp) -> MemberEntry {
    MemberEntry {
        id: RecordId([1; 16]),
        op,
        author: dev(A1),
        hlc: Hlc::new(1, 0),
        sig: vec![],
    }
}

fn add(person: Option<DeviceId>) -> MemberOp {
    MemberOp::Add {
        device: dev(B1),
        name: "B".into(),
        kind: DeviceKind::Mac,
        sign_pub: Key32([1; 32]),
        dh_pub: Key32([2; 32]),
        person,
    }
}

// ------------------------------------------------------------------ Visibility

#[test]
fn visibility_wire_form() {
    // Case: Visibility::Team and Visibility::Private(03×16).
    // Expected: the text "team" (64 74 65 61 6d); the map {"private": h'03…'}; both round trip.
    assert_eq!(
        to_cbor(&Visibility::Team).unwrap(),
        vec![0x64, b't', b'e', b'a', b'm']
    );
    let mut want = vec![0xa1, 0x67];
    want.extend_from_slice(b"private");
    want.push(0x50);
    want.extend_from_slice(&[3; 16]);
    let private = Visibility::Private(dev(3));
    assert_eq!(to_cbor(&private).unwrap(), want);
    assert_eq!(from_cbor::<Visibility>(&want), Ok(private));
    assert_eq!(
        from_cbor::<Visibility>(&to_cbor(&Visibility::Team).unwrap()),
        Ok(Visibility::Team)
    );
}

#[test]
fn visibility_decoding_rejects_unknown_variants() {
    // Case: "public", "Team" (capitalised), {"private": 15 bytes}.
    // Expected: CoreError::Protocol for each.
    let rows = [
        ciborium::Value::Text("public".into()),
        ciborium::Value::Text("Team".into()),
        ciborium::Value::Map(vec![(
            ciborium::Value::Text("private".into()),
            ciborium::Value::Bytes(vec![3; 15]),
        )]),
    ];
    for v in rows {
        assert!(
            matches!(
                from_cbor::<Visibility>(&to_cbor(&v).unwrap()),
                Err(CoreError::Protocol(_))
            ),
            "{v:?}"
        );
    }
}

#[test]
fn visibility_orders_team_before_private_and_private_by_person() {
    // Case: Team, Private(1), Private(2).
    // Expected: Team < Private(1) < Private(2).
    assert!(Visibility::Team < Visibility::Private(dev(1)));
    assert!(Visibility::Private(dev(1)) < Visibility::Private(dev(2)));
    assert_eq!(Visibility::Private(dev(1)), Visibility::Private(dev(1)));
}

// ------------------------------------------------------------------ log_uses_teams

#[test]
fn log_uses_teams_table() {
    // Case: logs made of one entry of each kind, the empty log, and a mixed log.
    // Expected: true only when an Add names a person or a PersonName entry is present.
    let rows: Vec<(&str, Vec<MemberEntry>, bool)> = vec![
        ("empty log", vec![], false),
        ("add without person", vec![entry(add(None))], false),
        ("add with person", vec![entry(add(Some(dev(B1))))], true),
        (
            "remove",
            vec![entry(MemberOp::Remove { device: dev(B1) })],
            false,
        ),
        (
            "rename",
            vec![entry(MemberOp::Rename {
                device: dev(B1),
                name: "n".into(),
            })],
            false,
        ),
        (
            "password change",
            vec![entry(MemberOp::PasswordChanged { epoch: 2 })],
            false,
        ),
        (
            "person name",
            vec![entry(MemberOp::PersonName {
                person: dev(A1),
                name: "Anna".into(),
            })],
            true,
        ),
        (
            "old entries followed by one team entry",
            vec![
                entry(add(None)),
                entry(MemberOp::Remove { device: dev(B1) }),
                entry(add(Some(dev(A1)))),
            ],
            true,
        ),
    ];
    for (label, log, want) in rows {
        assert_eq!(log_uses_teams(&log), want, "{label}");
    }
}

// ------------------------------------------------------------------ single-person view

#[test]
fn single_view_is_the_default_and_has_one_person() {
    // Case: People::single() and People::default().
    // Expected: equal; is_single; count 1; no persons listed; no names.
    let p = People::single();
    assert_eq!(p, People::default());
    assert!(p.is_single());
    assert_eq!(p.count(), 1);
    assert_eq!(p.persons(), Vec::<DeviceId>::new());
    assert_eq!(p.name_of(&dev(A1)), None);
}

#[test]
fn single_view_maps_every_device_to_the_zero_person_and_shows_everything() {
    // Case: single view; records that are private to somebody, team, or without visibility.
    // Expected: person_of is the all-zero id for any device; every record is visible to any
    // device.
    let p = People::single();
    assert_eq!(p.person_of(&dev(A1)), DeviceId::default());
    assert_eq!(p.person_of(&dev(X)), DeviceId::default());
    for vis in [
        None,
        Some(Visibility::Team),
        Some(Visibility::Private(dev(B1))),
    ] {
        let r = SyncRecord::Favorite(favorite_by(A1, vis));
        assert!(p.may_see(&r, &dev(X)), "{vis:?}");
        let c = SyncRecord::Collection(collection_by(A1, vis));
        assert!(p.may_see(&c, &dev(X)), "{vis:?}");
    }
    assert!(p.allows(&Visibility::Private(dev(B1)), &dev(A1)));
}

#[test]
fn seen_from_on_the_single_view_stays_single() {
    // Case: People::single().seen_from(device).
    // Expected: still single, still one person, still everything visible.
    let p = People::single().seen_from(dev(A1));
    assert!(p.is_single());
    assert_eq!(p.count(), 1);
    assert!(p.allows(&Visibility::Private(dev(B1)), &dev(A1)));
}

// ------------------------------------------------------------------ team view

#[test]
fn team_view_maps_devices_to_persons() {
    // Case: Anna (A1, A2) and Ben (B1).
    // Expected: not single; 2 people listed in id order; A2 belongs to Anna.
    let p = team();
    assert!(!p.is_single());
    assert_eq!(p.count(), 2);
    assert_eq!(p.persons(), vec![dev(A1), dev(B1)]);
    assert_eq!(p.person_of(&dev(A1)), dev(A1));
    assert_eq!(p.person_of(&dev(A2)), dev(A1));
    assert_eq!(p.person_of(&dev(B1)), dev(B1));
}

#[test]
fn names_are_per_person_and_absent_until_set() {
    // Case: only Anna set a name.
    // Expected: "Anna" for Anna's person id; None for Ben, for Anna's second device id (not a
    // person id) and for an unknown id.
    let p = team();
    assert_eq!(p.name_of(&dev(A1)), Some("Anna"));
    assert_eq!(p.name_of(&dev(B1)), None);
    assert_eq!(p.name_of(&dev(A2)), None);
    assert_eq!(p.name_of(&dev(X)), None);
}

#[test]
fn unknown_device_counts_as_the_founder_without_a_viewpoint() {
    // Case: a device that is not in the log, no seen_from.
    // Expected: the founder's person (Anna).
    assert_eq!(team().person_of(&dev(X)), dev(A1));
}

#[test]
fn unknown_device_counts_as_the_viewers_person() {
    // Case: the same unknown device, seen from Ben's device, from Anna's second device, and
    // from a viewer that is itself unknown.
    // Expected: Ben; Anna; the founder (Anna).
    assert_eq!(team().seen_from(dev(B1)).person_of(&dev(X)), dev(B1));
    assert_eq!(team().seen_from(dev(A2)).person_of(&dev(X)), dev(A1));
    assert_eq!(team().seen_from(dev(X)).person_of(&dev(8)), dev(A1));
}

#[test]
fn seen_from_does_not_change_known_devices() {
    // Case: person_of for devices in the log, seen from Ben.
    // Expected: same as without a viewpoint.
    let p = team().seen_from(dev(B1));
    assert_eq!(p.person_of(&dev(A1)), dev(A1));
    assert_eq!(p.person_of(&dev(A2)), dev(A1));
    assert_eq!(p.person_of(&dev(B1)), dev(B1));
    assert_eq!(p.count(), 2);
}

#[test]
fn team_view_with_no_devices_still_counts_one_person() {
    // Case: People::new with empty maps and a founder.
    // Expected: not single; count 1; no persons listed; any device maps to the founder.
    let p = People::new(BTreeMap::new(), BTreeMap::new(), dev(A1));
    assert!(!p.is_single());
    assert_eq!(p.count(), 1);
    assert!(p.persons().is_empty());
    assert_eq!(p.person_of(&dev(X)), dev(A1));
}

#[test]
fn allows_table() {
    // Case: Team and Private visibilities against each device of the team and a stranger.
    // Expected: Team is visible to all; Private(p) only to p's devices; a stranger counts as
    // the founder's person (Anna) without a viewpoint.
    let p = team();
    let rows = [
        ("team / Anna 1", Visibility::Team, A1, true),
        ("team / Ben", Visibility::Team, B1, true),
        ("team / stranger", Visibility::Team, X, true),
        ("Anna's / Anna 1", Visibility::Private(dev(A1)), A1, true),
        ("Anna's / Anna 2", Visibility::Private(dev(A1)), A2, true),
        ("Anna's / Ben", Visibility::Private(dev(A1)), B1, false),
        ("Ben's / Ben", Visibility::Private(dev(B1)), B1, true),
        ("Ben's / Anna 1", Visibility::Private(dev(B1)), A1, false),
        ("Ben's / Anna 2", Visibility::Private(dev(B1)), A2, false),
        ("Anna's / stranger", Visibility::Private(dev(A1)), X, true),
        ("Ben's / stranger", Visibility::Private(dev(B1)), X, false),
        // Private to a device id that is not a person id (Anna's second device): nobody.
        ("device-id / Anna 2", Visibility::Private(dev(A2)), A2, false),
        ("unknown person / Anna 1", Visibility::Private(dev(X)), A1, false),
    ];
    for (label, vis, device, want) in rows {
        assert_eq!(p.allows(&vis, &dev(device)), want, "{label}");
    }
}

// ------------------------------------------------------------------ effective visibility

#[test]
fn favorite_without_visibility_is_private_to_its_creators_person() {
    // Case: favorites created on A1, A2 and B1 with no explicit visibility.
    // Expected: Private(Anna), Private(Anna), Private(Ben).
    let p = team();
    assert_eq!(
        p.favorite_visibility(&favorite_by(A1, None)),
        Visibility::Private(dev(A1))
    );
    assert_eq!(
        p.favorite_visibility(&favorite_by(A2, None)),
        Visibility::Private(dev(A1))
    );
    assert_eq!(
        p.favorite_visibility(&favorite_by(B1, None)),
        Visibility::Private(dev(B1))
    );
}

#[test]
fn explicit_visibility_overrides_the_creator_rule() {
    // Case: a favorite created by Anna but explicitly Team, and one explicitly private to Ben.
    // Expected: Team; Private(Ben).
    let p = team();
    assert_eq!(
        p.favorite_visibility(&favorite_by(A1, Some(Visibility::Team))),
        Visibility::Team
    );
    assert_eq!(
        p.favorite_visibility(&favorite_by(A1, Some(Visibility::Private(dev(B1))))),
        Visibility::Private(dev(B1))
    );
}

#[test]
fn favorite_from_an_earlier_group_is_private_to_whoever_holds_it() {
    // Case: a favorite whose creator is not in the log, looked at from Ben's device, from
    // Anna's device and without a viewpoint.
    // Expected: Private(Ben); Private(Anna); Private(founder = Anna).
    let f = favorite_by(X, None);
    assert_eq!(
        team().seen_from(dev(B1)).favorite_visibility(&f),
        Visibility::Private(dev(B1))
    );
    assert_eq!(
        team().seen_from(dev(A2)).favorite_visibility(&f),
        Visibility::Private(dev(A1))
    );
    assert_eq!(team().favorite_visibility(&f), Visibility::Private(dev(A1)));
}

#[test]
fn collection_without_visibility_is_private_to_the_person_who_named_it() {
    // Case: a collection created (named) on B1; then renamed on A2 (the name's dot changes).
    // Expected: Private(Ben) at first; Private(Anna) after Anna's device wrote the name.
    let p = team();
    let mut c = collection_by(B1, None);
    assert_eq!(p.collection_visibility(&c), Visibility::Private(dev(B1)));
    let (d, t) = c.begin_edit(dev(A2), Hlc::new(5, 0));
    c.name = Field::new("renamed".into(), d, t);
    assert_eq!(p.collection_visibility(&c), Visibility::Private(dev(A1)));
}

#[test]
fn collection_explicit_visibility_wins() {
    // Case: a collection named by Ben with explicit Team visibility.
    // Expected: Team.
    assert_eq!(
        team().collection_visibility(&collection_by(B1, Some(Visibility::Team))),
        Visibility::Team
    );
}

#[test]
fn visibility_dispatches_on_the_record_type() {
    // Case: SyncRecord::Favorite by Anna and SyncRecord::Collection by Ben, no explicit visibility.
    // Expected: Private(Anna) and Private(Ben).
    let p = team();
    assert_eq!(
        p.visibility(&SyncRecord::Favorite(favorite_by(A2, None))),
        Visibility::Private(dev(A1))
    );
    assert_eq!(
        p.visibility(&SyncRecord::Collection(collection_by(B1, None))),
        Visibility::Private(dev(B1))
    );
}

#[test]
fn may_see_matrix() {
    // Case: records by Anna / Ben with no, Team or Private visibility, checked for each device.
    // Expected: a device sees a record when it is Team or private to its own person.
    let p = team();
    let rows = [
        ("Anna's default / Anna 2", A1, None, A2, true),
        ("Anna's default / Ben", A1, None, B1, false),
        ("Ben's default / Anna 1", B1, None, A1, false),
        ("Ben's default / Ben", B1, None, B1, true),
        ("Anna's team / Ben", A1, Some(Visibility::Team), B1, true),
        ("Ben's team / Anna 2", B1, Some(Visibility::Team), A2, true),
        (
            "Anna's, made private to Ben / Anna 1",
            A1,
            Some(Visibility::Private(dev(B1))),
            A1,
            false,
        ),
        (
            "Anna's, made private to Ben / Ben",
            A1,
            Some(Visibility::Private(dev(B1))),
            B1,
            true,
        ),
    ];
    for (label, origin, vis, viewer, want) in rows {
        let f = SyncRecord::Favorite(favorite_by(origin, vis));
        assert_eq!(p.may_see(&f, &dev(viewer)), want, "favorite: {label}");
        let c = SyncRecord::Collection(collection_by(origin, vis));
        assert_eq!(p.may_see(&c, &dev(viewer)), want, "collection: {label}");
    }
}

#[test]
fn record_from_an_earlier_group_never_crosses_to_another_person() {
    // Case: Ben's device holds a favorite from an earlier group (creator unknown). Ben's view
    // decides whether Anna's device may get it.
    // Expected: visible to Ben's device, not to Anna's devices.
    let p = team().seen_from(dev(B1));
    let r = SyncRecord::Favorite(favorite_by(X, None));
    assert!(p.may_see(&r, &dev(B1)));
    assert!(!p.may_see(&r, &dev(A1)));
    assert!(!p.may_see(&r, &dev(A2)));
}

#[test]
fn people_views_compare_by_content_and_viewpoint() {
    // Case: two identical team views; the same view with a viewpoint.
    // Expected: equal; not equal once the viewpoint differs.
    assert_eq!(team(), team());
    assert_ne!(team(), team().seen_from(dev(B1)));
    assert_eq!(team().seen_from(dev(B1)), team().seen_from(dev(B1)));
    assert_ne!(team(), People::single());
}
