//! The signed membership log: deriving members, accepting entries from peers, signatures,
//! ordering, removal, re-admission, people and password epochs.

mod common;

use common::{add_op, dev, dev_id, genesis, h, remove_op, rename_op};
use lp_crypto::membership::{
    accept_members, authenticate_member, derive, is_member, member_by_dh_key, members, people,
    sign_entry, sign_entry_with_id, signature_valid, verify_log, MAX_NAME_BYTES,
};
use lp_crypto::DeviceIdentity;
use lp_model::ids::Key32;
use lp_model::{CoreError, DeviceId, DeviceKind, Hlc, MemberEntry, MemberOp, RecordId, Visibility};

fn one(e: &MemberEntry) -> &[MemberEntry] {
    std::slice::from_ref(e)
}

/// Founder A (t=1) who added B (t=2). Returns (a, b, log).
fn two_members() -> (DeviceIdentity, DeviceIdentity, Vec<MemberEntry>) {
    let a = dev(1);
    let b = dev(2);
    let log = vec![genesis(&a, 1), sign_entry(&a, add_op(&b, "B", None), h(2))];
    (a, b, log)
}

fn wrong_founder() -> CoreError {
    CoreError::Corrupt("membership log has the wrong founder".into())
}

fn invalid_entries() -> CoreError {
    CoreError::Corrupt("membership log has invalid entries".into())
}

// ================================================================== signing

#[test]
fn sign_entry_fills_author_and_a_valid_64_byte_signature() {
    // Case: sign a Remove as device 1 at t = 5.
    // Expected: author = device 1, the given op and hlc, a fresh id, a 64-byte signature that
    // verifies with the author's key and not with another key.
    let a = dev(1);
    let other = dev(2);
    let e = sign_entry(&a, remove_op(&other), h(5));
    assert_eq!(e.author, a.device());
    assert_eq!(e.op, remove_op(&other));
    assert_eq!(e.hlc, h(5));
    assert_eq!(e.sig.len(), 64);
    assert_ne!(e.id, RecordId::default());
    assert!(signature_valid(&e, &a.sign_pub()));
    assert!(!signature_valid(&e, &other.sign_pub()));
}

#[test]
fn sign_entry_gives_every_entry_its_own_id() {
    // Case: the same op signed twice.
    // Expected: different ids (and therefore different signatures).
    let a = dev(1);
    let e1 = sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(5));
    let e2 = sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(5));
    assert_ne!(e1.id, e2.id);
    assert_ne!(e1.sig, e2.sig);
}

#[test]
fn sign_entry_with_id_uses_the_given_id_and_is_deterministic() {
    // Case: sign the same content with the same chosen id twice.
    // Expected: the id is the chosen one; both entries are identical (Ed25519 is deterministic).
    let a = dev(1);
    let id = RecordId([0x42; 16]);
    let e1 = sign_entry_with_id(&a, id, MemberOp::PasswordChanged { epoch: 2 }, h(5));
    let e2 = sign_entry_with_id(&a, id, MemberOp::PasswordChanged { epoch: 2 }, h(5));
    assert_eq!(e1.id, id);
    assert_eq!(e1, e2);
}

#[test]
fn signature_covers_id_op_author_and_hlc() {
    // Case: change one field of a signed entry at a time (id, op, author, hlc), flip one
    // signature bit, truncate the signature, empty it.
    // Expected: signature_valid is false for every change and true for the untouched entry.
    let a = dev(1);
    let b = dev(2);
    let good = sign_entry(&a, rename_op(&b, "Name"), h(5));
    assert!(signature_valid(&good, &a.sign_pub()));
    let mut cases: Vec<(&str, MemberEntry)> = Vec::new();
    let mut e = good.clone();
    e.id = RecordId([9; 16]);
    cases.push(("id", e));
    let mut e = good.clone();
    e.op = rename_op(&b, "Name2");
    cases.push(("op", e));
    let mut e = good.clone();
    e.author = b.device();
    cases.push(("author", e));
    let mut e = good.clone();
    e.hlc = Hlc::new(5, 1);
    cases.push(("hlc", e));
    let mut e = good.clone();
    e.sig[10] ^= 0x01;
    cases.push(("signature bit", e));
    let mut e = good.clone();
    e.sig.truncate(63);
    cases.push(("63-byte signature", e));
    let mut e = good.clone();
    e.sig.clear();
    cases.push(("empty signature", e));
    for (label, e) in cases {
        assert!(!signature_valid(&e, &a.sign_pub()), "{label}");
    }
}

// ================================================================== empty and invalid logs

#[test]
fn empty_log_has_no_members() {
    // Case: derive and the helper functions on an empty log.
    // Expected: no members, epoch 1, no genesis, no founder; nobody is a member; no key
    // authenticates; the people view is the single-person view; verify_log fails with
    // "wrong founder".
    let st = derive(&[]);
    assert!(st.members.is_empty());
    assert_eq!(st.epoch, 1);
    assert_eq!(st.genesis, None);
    assert_eq!(st.founder, None);
    assert!(st.valid.is_empty());
    assert!(members(&[]).is_empty());
    assert!(!is_member(&[], &dev_id(1)));
    assert_eq!(member_by_dh_key(&[], &Key32([1; 32])), None);
    assert_eq!(
        authenticate_member(&[], &Key32([1; 32])),
        Err(CoreError::NotMember)
    );
    assert!(people(&[]).is_single());
    assert_eq!(verify_log(&[0; 16], &[]).unwrap_err(), wrong_founder());
}

#[test]
fn founder_only_log() {
    // Case: a log with just the founder's self-signed Add at t = 1.
    // Expected: one current member with the founder's name, kind and keys, its own person;
    // genesis = (t=1, entry id); verify_log passes for the entry's id.
    let a = dev(1);
    let g = genesis(&a, 1);
    let st = derive(one(&g));
    assert_eq!(st.members.len(), 1);
    let m = &st.members[0];
    assert_eq!(m.device, a.device());
    assert_eq!(m.name, "Founder");
    assert_eq!(m.kind, DeviceKind::Mac);
    assert_eq!(m.sign_pub, a.sign_pub());
    assert_eq!(m.dh_pub, a.dh_pub());
    assert!(!m.removed);
    assert_eq!(m.person, a.device());
    assert_eq!(st.genesis, Some((h(1), g.id)));
    assert_eq!(st.founder, Some(a.device()));
    assert_eq!(st.epoch, 1);
    assert!(st.valid.contains(&g.id));
    assert!(st.is_member(&a.device()));
    assert!(!st.is_removed(&a.device()));
    assert_eq!(verify_log(&g.id.0, one(&g)).map(|s| s.members.len()), Ok(1));
}

#[test]
fn invalid_first_entry_table() {
    // Case: logs whose earliest entry is not a valid self-signed Add; and a founder whose
    // self-signed Add names another person (1.0 refused it; in 1.1 the founder of a shared
    // group names its My devices person, which may be another device's id).
    // Expected: no members and no genesis for each invalid row; verify_log reports the wrong
    // founder. The founder naming B's id as its person is valid: one member, A, whose person
    // is B's id; genesis is that entry.
    let a = dev(1);
    let b = dev(2);
    let mut bad_sig = genesis(&a, 1);
    bad_sig.sig[0] ^= 1;
    let mut wrong_key = genesis(&a, 1);
    if let MemberOp::Add { sign_pub, .. } = &mut wrong_key.op {
        *sign_pub = b.sign_pub();
    }
    let mut long_name = add_op(&a, &"n".repeat(MAX_NAME_BYTES + 1), None);
    let long_name = sign_entry(&a, std::mem::replace(&mut long_name, remove_op(&a)), h(1));
    let rows: Vec<(&str, MemberEntry)> = vec![
        (
            "added by someone else",
            sign_entry(&b, add_op(&a, "A", None), h(1)),
        ),
        (
            "not an Add",
            sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(1)),
        ),
        ("a Remove", sign_entry(&a, remove_op(&a), h(1))),
        ("broken signature", bad_sig),
        (
            "signed with a key other than the one in the entry",
            wrong_key,
        ),
        ("name longer than 128 bytes", long_name),
    ];
    for (label, e) in rows {
        let st = derive(one(&e));
        assert!(st.members.is_empty(), "{label}");
        assert_eq!(st.genesis, None, "{label}");
        assert!(st.valid.is_empty(), "{label}");
        assert_eq!(
            verify_log(&e.id.0, one(&e)).unwrap_err(),
            wrong_founder(),
            "{label}"
        );
    }
    let other = sign_entry(&a, add_op(&a, "A", Some(b.device())), h(1));
    let st = derive(one(&other));
    assert_eq!(
        st.members
            .iter()
            .map(|m| (m.device, m.person))
            .collect::<Vec<_>>(),
        vec![(a.device(), b.device())]
    );
    assert_eq!(st.genesis, Some((h(1), other.id)));
    assert_eq!(
        verify_log(&other.id.0, one(&other)).map(|s| s.members.len()),
        Ok(1)
    );
}

#[test]
fn an_invalid_earliest_entry_invalidates_the_whole_log() {
    // Case: a valid founder entry at t = 5 preceded by a non-member's entry at t = 1.
    // Expected: no members at all (the earliest entry must be the founder's).
    let a = dev(1);
    let stranger = dev(9);
    let log = vec![genesis(&a, 5), sign_entry(&stranger, remove_op(&a), h(1))];
    assert!(members(&log).is_empty());
    assert!(!is_member(&log, &a.device()));
}

#[test]
fn founder_may_declare_itself_as_its_own_person() {
    // Case: a founder entry with person = Some(founder).
    // Expected: valid; the founder is its own person.
    let a = dev(1);
    let g = sign_entry(&a, add_op(&a, "A", Some(a.device())), h(1));
    let st = derive(one(&g));
    assert_eq!(st.person_of(&a.device()), Some(a.device()));
    assert!(st.is_member(&a.device()));
}

// ================================================================== add / remove / re-add / rename

#[test]
fn members_are_listed_in_order_of_first_admission() {
    // Case: founder A, then B (t=2), then C (t=3), given to derive in reverse order.
    // Expected: [A, B, C] with their names; all current.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&b, add_op(&c, "C", None), h(3)));
    log.reverse();
    let ms = members(&log);
    assert_eq!(
        ms.iter().map(|m| m.device).collect::<Vec<_>>(),
        vec![a.device(), b.device(), c.device()]
    );
    assert_eq!(
        ms.iter().map(|m| m.name.as_str()).collect::<Vec<_>>(),
        ["Founder", "B", "C"]
    );
    assert!(ms.iter().all(|m| !m.removed));
}

#[test]
fn derive_does_not_depend_on_the_order_of_the_log() {
    // Case: a 6-entry log (adds, rename, remove, password change) in 6 rotations and reversed.
    // Expected: the same members, epoch and valid set every time.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&b, add_op(&c, "C", None), h(3)));
    log.push(sign_entry(&c, rename_op(&b, "Bee"), h(4)));
    log.push(sign_entry(&a, remove_op(&c), h(5)));
    log.push(sign_entry(&b, MemberOp::PasswordChanged { epoch: 2 }, h(6)));
    let base = derive(&log);
    assert_eq!(base.members.len(), 3);
    assert_eq!(base.valid.len(), 6);
    let mut variants: Vec<Vec<MemberEntry>> = (1..log.len())
        .map(|k| {
            let mut v = log.clone();
            v.rotate_left(k);
            v
        })
        .collect();
    let mut rev = log.clone();
    rev.reverse();
    variants.push(rev);
    for (i, v) in variants.iter().enumerate() {
        let st = derive(v);
        assert_eq!(st.members, base.members, "variant {i}");
        assert_eq!(st.epoch, 2, "variant {i}");
        assert_eq!(st.valid, base.valid, "variant {i}");
    }
}

#[test]
fn duplicate_entries_count_once() {
    // Case: every entry of a 3-entry log appears three times.
    // Expected: the same members as the plain log; verify_log passes.
    let (a, b, mut log) = two_members();
    log.push(sign_entry(&a, rename_op(&b, "Bee"), h(3)));
    let tripled: Vec<MemberEntry> = log
        .iter()
        .flat_map(|e| [e.clone(), e.clone(), e.clone()])
        .collect();
    assert_eq!(members(&tripled), members(&log));
    assert_eq!(members(&tripled).len(), 2);
    assert_eq!(
        verify_log(&log[0].id.0, &tripled).map(|s| s.members.len()),
        Ok(2)
    );
}

#[test]
fn remove_flags_the_member_and_keeps_it_in_the_list() {
    // Case: A removes B.
    // Expected: B is listed as removed (name and keys kept), is not a member, and its Noise
    // key no longer authenticates; A is unaffected.
    let (a, b, mut log) = two_members();
    log.push(sign_entry(&a, remove_op(&b), h(3)));
    let st = derive(&log);
    assert_eq!(st.members.len(), 2);
    let mb = st.member(&b.device()).unwrap();
    assert!(mb.removed);
    assert_eq!(mb.name, "B");
    assert_eq!(mb.dh_pub, b.dh_pub());
    assert!(st.is_removed(&b.device()) && !st.is_member(&b.device()));
    assert_eq!(st.by_dh_key(&b.dh_pub()), None);
    assert_eq!(
        authenticate_member(&log, &b.dh_pub()),
        Err(CoreError::NotMember)
    );
    assert_eq!(authenticate_member(&log, &a.dh_pub()), Ok(a.device()));
}

#[test]
fn any_member_can_remove_any_other_member_including_the_founder() {
    // Case: B (added by A) removes the founder A.
    // Expected: A is removed; B stays; A stays recorded as the founder; A's later entry is
    // invalid.
    let (a, b, mut log) = two_members();
    log.push(sign_entry(&b, remove_op(&a), h(3)));
    let late = sign_entry(&a, remove_op(&b), h(4));
    log.push(late.clone());
    let st = derive(&log);
    assert!(st.is_removed(&a.device()));
    assert!(st.is_member(&b.device()));
    assert_eq!(st.founder, Some(a.device()));
    assert!(!st.valid.contains(&late.id));
}

#[test]
fn a_member_can_remove_itself_and_cannot_act_afterwards() {
    // Case: B removes itself (leaves) at t = 3 and then signs a rename at t = 4.
    // Expected: B is removed; the leave entry is valid; the later rename is not.
    let (a, b, mut log) = two_members();
    let leave = sign_entry(&b, remove_op(&b), h(3));
    let after = sign_entry(&b, rename_op(&a, "hacked"), h(4));
    log.extend([leave.clone(), after.clone()]);
    let st = derive(&log);
    assert!(st.is_removed(&b.device()));
    assert!(st.valid.contains(&leave.id));
    assert!(!st.valid.contains(&after.id));
    assert_eq!(st.member(&a.device()).unwrap().name, "Founder");
}

#[test]
fn removing_twice_or_removing_an_unknown_device_is_a_valid_no_op() {
    // Case: A removes B twice and removes a device that was never added.
    // Expected: all three entries are valid; the members are A (current) and B (removed).
    let (a, b, mut log) = two_members();
    let stranger = dev(9);
    let r1 = sign_entry(&a, remove_op(&b), h(3));
    let r2 = sign_entry(&a, remove_op(&b), h(4));
    let r3 = sign_entry(&a, remove_op(&stranger), h(5));
    log.extend([r1.clone(), r2.clone(), r3.clone()]);
    let st = derive(&log);
    for e in [&r1, &r2, &r3] {
        assert!(st.valid.contains(&e.id));
    }
    assert_eq!(st.members.len(), 2);
    assert_eq!(st.member(&stranger.device()), None);
    assert_eq!(
        verify_log(&log[0].id.0, &log).map(|s| s.members.len()),
        Ok(2)
    );
}

#[test]
fn re_adding_a_removed_device_admits_it_again_with_the_new_keys() {
    // Case: B is removed, then added again with freshly generated keys and a new name.
    // Expected: B is a current member with the new name and keys, at its old position in the
    // list; the new Noise key authenticates and the old one does not.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&a, add_op(&c, "C", None), h(3)));
    log.push(sign_entry(&a, remove_op(&b), h(4)));
    let b_new = dev(2);
    log.push(sign_entry(&a, add_op(&b_new, "B again", None), h(5)));
    let st = derive(&log);
    let mb = st.member(&b.device()).unwrap();
    assert!(!mb.removed);
    assert_eq!(mb.name, "B again");
    assert_eq!(mb.sign_pub, b_new.sign_pub());
    assert_eq!(mb.dh_pub, b_new.dh_pub());
    assert_eq!(
        st.members.iter().map(|m| m.device).collect::<Vec<_>>(),
        vec![a.device(), b.device(), c.device()]
    );
    assert_eq!(authenticate_member(&log, &b_new.dh_pub()), Ok(b.device()));
    assert_eq!(
        authenticate_member(&log, &b.dh_pub()),
        Err(CoreError::NotMember)
    );
}

#[test]
fn a_re_admitted_device_signs_with_its_new_key_only() {
    // Case: B is removed and re-added with new keys; then a self-rename signed with B's old
    // key and one signed with the new key arrive.
    // Expected: only the entry signed with the new key is valid; B is named "new key".
    let (a, b_old, mut log) = two_members();
    log.push(sign_entry(&a, remove_op(&b_old), h(3)));
    let b_new = dev(2);
    log.push(sign_entry(&a, add_op(&b_new, "B", None), h(4)));
    let with_old = sign_entry(&b_old, rename_op(&b_old, "old key"), h(5));
    let with_new = sign_entry(&b_new, rename_op(&b_new, "new key"), h(6));
    assert!(accept_members(&log, one(&with_old)).is_empty());
    assert_eq!(accept_members(&log, one(&with_new)), vec![with_new.clone()]);
    log.extend([with_old, with_new]);
    assert_eq!(derive(&log).member(&b_new.device()).unwrap().name, "new key");
}

#[test]
fn adding_a_current_member_again_changes_nothing() {
    // Case: A "adds" the current member B again with a different name and different keys.
    // Expected: the entry is valid but B keeps its name and keys.
    let (a, b, mut log) = two_members();
    let other_keys = dev(2);
    let again = sign_entry(&a, add_op(&other_keys, "Impostor", None), h(3));
    log.push(again.clone());
    let st = derive(&log);
    assert!(st.valid.contains(&again.id));
    let mb = st.member(&b.device()).unwrap();
    assert_eq!(mb.name, "B");
    assert_eq!(mb.sign_pub, b.sign_pub());
    assert_eq!(mb.dh_pub, b.dh_pub());
    assert_eq!(
        authenticate_member(&log, &other_keys.dh_pub()),
        Err(CoreError::NotMember)
    );
}

#[test]
fn rename_changes_the_name_of_a_current_member_only() {
    // Case: A renames itself (t = 5); B, another current member, renames A later (t = 8);
    // A renames a removed device and an unknown device.
    // Expected: A's name is its own rename ("Studio Mac"): a device name changes only by the
    // device itself; the removed device keeps its name; all four entries are valid.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    let stranger = dev(9);
    log.push(sign_entry(&a, add_op(&c, "C", None), h(3)));
    log.push(sign_entry(&a, remove_op(&c), h(4)));
    let r1 = sign_entry(&a, rename_op(&a, "Studio Mac"), h(5));
    let r2 = sign_entry(&a, rename_op(&c, "Ghost"), h(6));
    let r3 = sign_entry(&a, rename_op(&stranger, "Nobody"), h(7));
    let r4 = sign_entry(&b, rename_op(&a, "Renamed by B"), h(8));
    log.extend([r1.clone(), r2.clone(), r3.clone(), r4.clone()]);
    let st = derive(&log);
    assert_eq!(st.member(&a.device()).unwrap().name, "Studio Mac");
    assert_eq!(st.member(&c.device()).unwrap().name, "C");
    assert_eq!(st.member(&stranger.device()), None);
    for e in [&r1, &r2, &r3, &r4] {
        assert!(st.valid.contains(&e.id));
    }
}

#[test]
fn the_latest_rename_wins_by_timestamp_not_by_arrival() {
    // Case: two self-renames of B at t = 5 and t = 6, stored in the log in the opposite order.
    // Expected: the name of the t = 6 rename.
    let (_a, b, mut log) = two_members();
    log.push(sign_entry(&b, rename_op(&b, "later"), h(6)));
    log.push(sign_entry(&b, rename_op(&b, "earlier"), h(5)));
    assert_eq!(derive(&log).member(&b.device()).unwrap().name, "later");
}

#[test]
fn name_length_boundary_is_128_bytes() {
    // Case: Add, Rename and PersonName with names of exactly 128 bytes and of 129 bytes
    // (ASCII), and a 43-character CJK name (129 bytes).
    // Expected: 128 bytes valid; 129 bytes invalid for all three operations.
    assert_eq!(MAX_NAME_BYTES, 128);
    let (a, b, log) = two_members();
    let c = dev(3);
    let ok = "n".repeat(128);
    let long = "n".repeat(129);
    let cjk = "名".repeat(43);
    assert_eq!(cjk.len(), 129);
    for (name, valid) in [
        (ok.as_str(), true),
        (long.as_str(), false),
        (cjk.as_str(), false),
    ] {
        let entries = [
            ("add", sign_entry(&a, add_op(&c, name, None), h(3))),
            ("rename", sign_entry(&a, rename_op(&b, name), h(3))),
            (
                "person name",
                sign_entry(
                    &a,
                    MemberOp::PersonName {
                        person: a.device(),
                        name: name.into(),
                    },
                    h(3),
                ),
            ),
        ];
        for (label, e) in entries {
            let accepted = accept_members(&log, one(&e));
            assert_eq!(
                accepted.len(),
                usize::from(valid),
                "{label} with a {}-byte name",
                name.len()
            );
        }
    }
}

#[test]
fn empty_and_unicode_names_are_kept_as_written() {
    // Case: B renames itself to an emoji / RTL name and C is added with an empty name.
    // Expected: both names are stored exactly.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&b, rename_op(&b, "📱 هاتف"), h(3)));
    log.push(sign_entry(&a, add_op(&c, "", None), h(4)));
    let st = derive(&log);
    assert_eq!(st.member(&b.device()).unwrap().name, "📱 هاتف");
    assert_eq!(st.member(&c.device()).unwrap().name, "");
}

// ================================================================== signatures and authors in a log

#[test]
fn entries_with_a_bad_signature_or_wrong_signer_are_skipped() {
    // Case: against the log [A founder, A adds B]: an entry by A with one signature bit
    // flipped; an entry claiming author A but signed by B; an entry by a device that is not
    // in the log; an entry with an empty signature; an entry whose op was changed after
    // signing; one whose hlc was changed after signing.
    // Expected: none is accepted; B stays a member and keeps its name.
    let (a, b, log) = two_members();
    let outsider = dev(9);
    let mut flipped = sign_entry(&a, remove_op(&b), h(3));
    flipped.sig[63] ^= 0x80;
    let mut wrong_signer = sign_entry(&b, remove_op(&a), h(3));
    wrong_signer.author = a.device();
    let by_outsider = sign_entry(&outsider, remove_op(&b), h(3));
    let mut unsigned = sign_entry(&a, remove_op(&b), h(3));
    unsigned.sig.clear();
    let mut op_changed = sign_entry(&a, rename_op(&b, "x"), h(3));
    op_changed.op = remove_op(&b);
    let mut hlc_changed = sign_entry(&a, remove_op(&b), h(3));
    hlc_changed.hlc = h(4);
    let rows = [
        ("flipped signature bit", flipped),
        ("signed by another member", wrong_signer),
        ("author not in the log", by_outsider),
        ("empty signature", unsigned),
        ("op changed after signing", op_changed),
        ("hlc changed after signing", hlc_changed),
    ];
    for (label, e) in rows {
        assert!(accept_members(&log, one(&e)).is_empty(), "{label}");
        let with = [log.clone(), vec![e.clone()]].concat();
        let st = derive(&with);
        assert!(st.is_member(&b.device()), "{label}");
        assert!(!st.valid.contains(&e.id), "{label}");
        assert_eq!(
            verify_log(&log[0].id.0, &with).unwrap_err(),
            invalid_entries(),
            "{label}"
        );
    }
}

#[test]
fn verify_log_checks_the_founder_id_and_every_entry() {
    // Case: a valid log checked against its founder id, against another id, and with one
    // invalid entry appended.
    // Expected: Ok with 2 members; Corrupt("…wrong founder"); Corrupt("…invalid entries").
    let (a, b, log) = two_members();
    let st = verify_log(&log[0].id.0, &log).unwrap();
    assert_eq!(st.members.len(), 2);
    assert!(st.is_member(&a.device()) && st.is_member(&b.device()));
    assert_eq!(verify_log(&[0; 16], &log).unwrap_err(), wrong_founder());
    assert_eq!(verify_log(&log[1].id.0, &log).unwrap_err(), wrong_founder());
    let mut bad = log.clone();
    bad.push(sign_entry(&dev(9), remove_op(&a), h(3)));
    assert_eq!(
        verify_log(&log[0].id.0, &bad).unwrap_err(),
        invalid_entries()
    );
}

// ================================================================== removed members acting

#[test]
fn entries_of_a_removed_member_dated_after_the_removal_are_invalid() {
    // Case: B is removed at t = 10; B then signs an Add, a Remove, a Rename, a password
    // change and a PersonName at t = 11.
    // Expected: none is valid, whether derived with the whole log or offered by a peer.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&a, remove_op(&b), h(10)));
    let late = [
        sign_entry(&b, add_op(&c, "C", None), h(11)),
        sign_entry(&b, remove_op(&a), h(11)),
        sign_entry(&b, rename_op(&a, "x"), h(11)),
        sign_entry(&b, MemberOp::PasswordChanged { epoch: 9 }, h(11)),
        sign_entry(
            &b,
            MemberOp::PersonName {
                person: a.device(),
                name: "x".into(),
            },
            h(11),
        ),
    ];
    assert!(accept_members(&log, &late).is_empty());
    let all = [log.clone(), late.to_vec()].concat();
    let st = derive(&all);
    assert_eq!(st.valid.len(), 3);
    assert!(st.is_member(&a.device()));
    assert!(!st.is_member(&c.device()));
    assert_eq!(st.epoch, 1);
    assert_eq!(st.member(&a.device()).unwrap().name, "Founder");
}

#[test]
fn a_device_that_knows_the_removal_refuses_back_dated_entries_of_the_removed_member() {
    // Case: B is removed at t = 10 (known locally); B offers an entry dated t = 5.
    // Expected: accept_members returns nothing (a removed device could otherwise back-date).
    let (a, b, mut log) = two_members();
    log.push(sign_entry(&a, remove_op(&b), h(10)));
    let backdated = sign_entry(&b, add_op(&dev(3), "C", None), h(5));
    assert!(accept_members(&log, one(&backdated)).is_empty());
}

#[test]
fn entries_signed_before_the_removal_stay_valid_when_they_are_already_in_the_log() {
    // Case: B added C at t = 5 (already in the log); B is removed at t = 10.
    // Expected: C stays a member — a removal does not undo what the member did before it.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&b, add_op(&c, "C", None), h(5)));
    log.push(sign_entry(&a, remove_op(&b), h(10)));
    let st = derive(&log);
    assert!(st.is_member(&c.device()));
    assert!(st.is_removed(&b.device()));
    assert_eq!(st.valid.len(), 4);
    assert_eq!(
        verify_log(&log[0].id.0, &log).map(|s| s.members.len()),
        Ok(3)
    );
}

#[test]
fn removal_and_a_later_entry_of_the_removed_member_in_one_batch() {
    // Case: a member that has not seen B's removal receives, in one batch, the removal
    // (t = 10) and B's later entry (t = 11), in either order.
    // Expected: only the removal is accepted.
    let (a, b, log) = two_members();
    let rm = sign_entry(&a, remove_op(&b), h(10));
    let late = sign_entry(&b, rename_op(&a, "x"), h(11));
    assert_eq!(
        accept_members(&log, &[rm.clone(), late.clone()]),
        vec![rm.clone()]
    );
    assert_eq!(accept_members(&log, &[late, rm.clone()]), vec![rm]);
}

#[test]
fn an_entry_that_was_valid_can_become_invalid_when_an_earlier_removal_arrives() {
    // Case: a device accepts B's self-rename (t = 11) while B is still a member there;
    // afterwards it learns that B was removed at t = 10.
    // Expected: both are accepted in turn; in the resulting log the rename no longer counts
    // (the name falls back) and verify_log reports invalid entries for that log.
    let (a, b, log) = two_members();
    let rename = sign_entry(&b, rename_op(&b, "by B"), h(11));
    let acc1 = accept_members(&log, one(&rename));
    assert_eq!(acc1, vec![rename.clone()]);
    let log = [log, acc1].concat();
    assert_eq!(derive(&log).member(&b.device()).unwrap().name, "by B");
    let rm = sign_entry(&a, remove_op(&b), h(10));
    let acc2 = accept_members(&log, one(&rm));
    assert_eq!(acc2, vec![rm]);
    let log = [log, acc2].concat();
    let st = derive(&log);
    assert_eq!(st.member(&b.device()).unwrap().name, "B");
    assert!(!st.valid.contains(&rename.id));
    assert_eq!(
        verify_log(&log[0].id.0, &log).unwrap_err(),
        invalid_entries()
    );
}

// ================================================================== accept_members

#[test]
fn accept_members_with_nothing_new_returns_nothing() {
    // Case: an empty incoming list; an incoming list that only repeats local entries.
    // Expected: an empty result in both cases.
    let (_a, _b, log) = two_members();
    assert!(accept_members(&log, &[]).is_empty());
    assert!(accept_members(&log, &log).is_empty());
    assert!(accept_members(&[], &[]).is_empty());
}

#[test]
fn a_device_without_a_log_accepts_a_complete_valid_log_in_order() {
    // Case: an empty local log receives a 4-entry log in scrambled order with a duplicate.
    // Expected: the 4 entries in (hlc, id) order.
    let (a, b, mut log) = two_members();
    log.push(sign_entry(&b, rename_op(&a, "A2"), h(3)));
    log.push(sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(4)));
    let scrambled = vec![
        log[3].clone(),
        log[1].clone(),
        log[0].clone(),
        log[1].clone(),
        log[2].clone(),
    ];
    assert_eq!(accept_members(&[], &scrambled), log);
}

#[test]
fn a_device_without_a_log_accepts_nothing_from_a_log_without_a_valid_founder() {
    // Case: an empty local log receives entries whose earliest is not a self-signed Add.
    // Expected: nothing is accepted.
    let (a, b, log) = two_members();
    assert!(accept_members(&[], &log[1..]).is_empty());
    let orphan = sign_entry(&b, rename_op(&a, "x"), h(3));
    assert!(accept_members(&[], one(&orphan)).is_empty());
}

#[test]
fn a_device_with_an_unusable_local_log_accepts_nothing() {
    // Case: the local log is not empty but has no valid founder; a complete valid log arrives.
    // Expected: nothing is accepted (the local group cannot be replaced by a peer).
    let (_a, _b, log) = two_members();
    let junk = vec![sign_entry(&dev(9), remove_op(&dev(8)), h(1))];
    assert!(accept_members(&junk, &log).is_empty());
}

#[test]
fn incoming_entries_are_returned_in_timestamp_order_ties_broken_by_id() {
    // Case: three self-renames of B arrive in reverse order: t = 7, and two at t = 5 with ids
    // 0x02… and 0x01….
    // Expected: [t=5 id 01, t=5 id 02, t=7].
    let (_a, b, log) = two_members();
    let low = sign_entry_with_id(&b, RecordId([0x01; 16]), rename_op(&b, "low"), h(5));
    let high = sign_entry_with_id(&b, RecordId([0x02; 16]), rename_op(&b, "high"), h(5));
    let last = sign_entry(&b, rename_op(&b, "last"), h(7));
    assert_eq!(
        accept_members(&log, &[last.clone(), high.clone(), low.clone()]),
        vec![low.clone(), high.clone(), last]
    );
    // With equal timestamps the larger id is applied last, so its name wins.
    let both = [log, vec![high, low]].concat();
    assert_eq!(derive(&both).member(&b.device()).unwrap().name, "high");
}

#[test]
fn an_entry_whose_author_is_added_in_the_same_batch_is_accepted() {
    // Case: one batch holds "C renames itself" (t = 4) before "A adds C" (t = 3).
    // Expected: both accepted, the Add first.
    let (a, _b, log) = two_members();
    let c = dev(3);
    let add_c = sign_entry(&a, add_op(&c, "C", None), h(3));
    let ren_c = sign_entry(&c, rename_op(&c, "Sea"), h(4));
    assert_eq!(
        accept_members(&log, &[ren_c.clone(), add_c.clone()]),
        vec![add_c, ren_c]
    );
}

#[test]
fn an_entry_arriving_before_its_authors_add_is_refused_and_accepted_later() {
    // Case: "C renames itself" arrives alone (C unknown); later it arrives again together with
    // "A adds C".
    // Expected: refused the first time; both accepted the second time.
    let (a, _b, log) = two_members();
    let c = dev(3);
    let add_c = sign_entry(&a, add_op(&c, "C", None), h(3));
    let ren_c = sign_entry(&c, rename_op(&c, "Sea"), h(4));
    assert!(accept_members(&log, one(&ren_c)).is_empty());
    assert_eq!(
        accept_members(&log, &[add_c.clone(), ren_c.clone()]),
        vec![add_c, ren_c]
    );
}

#[test]
fn an_entry_dated_before_its_authors_add_is_invalid() {
    // Case: C is added at t = 5; an entry signed by C carries t = 4.
    // Expected: refused (C was not a member at that point of the log).
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&a, add_op(&c, "C", None), h(5)));
    let early = sign_entry(&c, rename_op(&b, "x"), h(4));
    assert!(accept_members(&log, one(&early)).is_empty());
}

#[test]
fn nothing_may_sort_before_the_local_founder_entry() {
    // Case: with founder entry (t = 5, id G): a self-signed "founder" dated t = 1; an entry by
    // the real founder dated t = 4; an entry by the founder with the same timestamp and a
    // smaller id; one with the same timestamp and a larger id.
    // Expected: only the last one is accepted.
    let a = dev(1);
    let mallory = dev(9);
    let g = sign_entry_with_id(&a, RecordId([0x80; 16]), add_op(&a, "A", None), h(5));
    let log = vec![g];
    let fake_founder = sign_entry(&mallory, add_op(&mallory, "M", None), h(1));
    let earlier = sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(4));
    let same_time_smaller_id = sign_entry_with_id(
        &a,
        RecordId([0x7f; 16]),
        MemberOp::PasswordChanged { epoch: 2 },
        h(5),
    );
    let same_time_larger_id = sign_entry_with_id(
        &a,
        RecordId([0x81; 16]),
        MemberOp::PasswordChanged { epoch: 2 },
        h(5),
    );
    assert!(accept_members(&log, one(&fake_founder)).is_empty());
    assert!(accept_members(&log, one(&earlier)).is_empty());
    assert!(accept_members(&log, one(&same_time_smaller_id)).is_empty());
    assert_eq!(
        accept_members(&log, one(&same_time_larger_id)),
        vec![same_time_larger_id]
    );
}

#[test]
fn a_second_self_signed_add_cannot_found_the_group_again() {
    // Case: a stranger offers its own self-signed Add dated after the local founder entry.
    // Expected: refused (its author is not a member), and the stranger is not a member.
    let (_a, _b, log) = two_members();
    let mallory = dev(9);
    let e = sign_entry(&mallory, add_op(&mallory, "M", None), h(50));
    assert!(accept_members(&log, one(&e)).is_empty());
    assert!(!is_member(&[log, vec![e]].concat(), &mallory.device()));
}

#[test]
fn accept_members_ignores_duplicates_inside_the_incoming_batch() {
    // Case: the same new entry three times in one batch.
    // Expected: it is returned once.
    let (a, b, log) = two_members();
    let e = sign_entry(&a, rename_op(&b, "Bee"), h(3));
    assert_eq!(
        accept_members(&log, &[e.clone(), e.clone(), e.clone()]),
        vec![e]
    );
}

#[test]
fn accepting_is_idempotent() {
    // Case: accept a batch, append it, offer the same batch again.
    // Expected: the second time nothing is returned.
    let (a, b, log) = two_members();
    let batch = vec![
        sign_entry(&a, rename_op(&b, "Bee"), h(3)),
        sign_entry(&b, MemberOp::PasswordChanged { epoch: 2 }, h(4)),
    ];
    let acc = accept_members(&log, &batch);
    assert_eq!(acc, batch);
    let log = [log, acc].concat();
    assert!(accept_members(&log, &batch).is_empty());
}

#[test]
fn valid_and_invalid_entries_in_one_batch_are_separated() {
    // Case: a batch with a valid rename, a forged entry and a valid password change.
    // Expected: the two valid entries, in order; the forged one is dropped.
    let (a, b, log) = two_members();
    let good1 = sign_entry(&a, rename_op(&b, "Bee"), h(3));
    let mut forged = sign_entry(&b, remove_op(&a), h(4));
    forged.sig[5] ^= 1;
    let good2 = sign_entry(&b, MemberOp::PasswordChanged { epoch: 2 }, h(5));
    assert_eq!(
        accept_members(&log, &[good2.clone(), forged, good1.clone()]),
        vec![good1, good2]
    );
}

// ================================================================== forks and concurrent entries

#[test]
fn two_members_adding_the_same_device_concurrently_the_earlier_add_wins() {
    // Case: A adds device C with one key pair at t = 5; B adds device C with other keys at t = 6.
    // Expected: C is a member with the keys of the t = 5 entry; both entries are valid (the
    // second is a no-op); every arrival order gives the same result.
    let (a, b, log) = two_members();
    let c1 = dev(3);
    let c2 = dev(3);
    let by_a = sign_entry(&a, add_op(&c1, "C from A", None), h(5));
    let by_b = sign_entry(&b, add_op(&c2, "C from B", None), h(6));
    for batch in [[by_a.clone(), by_b.clone()], [by_b.clone(), by_a.clone()]] {
        let st = derive(&[log.clone(), batch.to_vec()].concat());
        let m = st.member(&c1.device()).unwrap();
        assert_eq!(m.name, "C from A");
        assert_eq!(m.dh_pub, c1.dh_pub());
        assert!(st.valid.contains(&by_a.id) && st.valid.contains(&by_b.id));
    }
}

#[test]
fn concurrent_removal_of_each_other_keeps_only_the_earlier_one() {
    // Case: A removes B at t = 5; B removes A at t = 6 (each without knowing the other's entry).
    // Expected: B is removed; B's removal of A is invalid; A stays.
    let (a, b, mut log) = two_members();
    let a_removes_b = sign_entry(&a, remove_op(&b), h(5));
    let b_removes_a = sign_entry(&b, remove_op(&a), h(6));
    log.extend([b_removes_a.clone(), a_removes_b]);
    let st = derive(&log);
    assert!(st.is_member(&a.device()));
    assert!(st.is_removed(&b.device()));
    assert!(!st.valid.contains(&b_removes_a.id));
}

#[test]
fn two_branches_of_the_log_merge_to_the_same_state_on_both_sides() {
    // Case: after [A, B] the log forks: A's side adds C and renames A; B's side adds D and
    // changes the password. Each side then accepts the other's entries.
    // Expected: both sides accept everything and derive identical members and epoch 2.
    let (a, b, base) = two_members();
    let c = dev(3);
    let d = dev(4);
    let side_a = vec![
        sign_entry(&a, add_op(&c, "C", None), h(5)),
        sign_entry(&a, rename_op(&a, "Ay"), h(7)),
    ];
    let side_b = vec![
        sign_entry(&b, add_op(&d, "D", None), h(6)),
        sign_entry(&b, MemberOp::PasswordChanged { epoch: 2 }, h(8)),
    ];
    let log_a = [base.clone(), side_a.clone()].concat();
    let log_b = [base, side_b.clone()].concat();
    let into_a = accept_members(&log_a, &log_b);
    let into_b = accept_members(&log_b, &log_a);
    assert_eq!(into_a, side_b);
    assert_eq!(into_b, side_a);
    let st_a = derive(&[log_a, into_a].concat());
    let st_b = derive(&[log_b, into_b].concat());
    assert_eq!(st_a.members, st_b.members);
    assert_eq!(st_a.members.len(), 4);
    assert_eq!(st_a.epoch, 2);
    assert_eq!(st_b.epoch, 2);
    assert_eq!(st_a.member(&a.device()).unwrap().name, "Ay");
}

// ================================================================== Noise keys

#[test]
fn a_noise_key_identifies_exactly_one_current_member() {
    // Case: an Add for a new device that reuses B's Noise key; the same after B was removed.
    // Expected: refused while B is a member; accepted once B is removed, and the key then
    // authenticates as the new device.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    let mut op = add_op(&c, "C", None);
    if let MemberOp::Add { dh_pub, .. } = &mut op {
        *dh_pub = b.dh_pub();
    }
    let clash = sign_entry(&a, op.clone(), h(3));
    assert!(accept_members(&log, one(&clash)).is_empty());
    log.push(sign_entry(&a, remove_op(&b), h(4)));
    let after = sign_entry(&a, op, h(5));
    assert_eq!(accept_members(&log, one(&after)), vec![after.clone()]);
    log.push(after);
    assert_eq!(authenticate_member(&log, &b.dh_pub()), Ok(c.device()));
    assert_eq!(member_by_dh_key(&log, &b.dh_pub()), Some(c.device()));
}

#[test]
fn authenticate_member_maps_each_current_key_to_its_device() {
    // Case: three current members and an unknown key.
    // Expected: each member's Noise key gives its device id; the unknown key and the members'
    // signing keys give NotMember.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&b, add_op(&c, "C", None), h(3)));
    for id in [&a, &b, &c] {
        assert_eq!(authenticate_member(&log, &id.dh_pub()), Ok(id.device()));
    }
    assert_eq!(
        authenticate_member(&log, &dev(9).dh_pub()),
        Err(CoreError::NotMember)
    );
    assert_eq!(
        authenticate_member(&log, &a.sign_pub()),
        Err(CoreError::NotMember)
    );
    assert_eq!(member_by_dh_key(&log, &Key32([0; 32])), None);
}

// ================================================================== password epoch

#[test]
fn epoch_is_the_highest_valid_password_change() {
    // Case: password changes with epochs 2, 5, 3 (in that time order), one with epoch 0, and
    // one with epoch 9 signed by a non-member.
    // Expected: epoch 5 (never lowered; the outsider's entry does not count).
    let (a, b, mut log) = two_members();
    assert_eq!(derive(&log).epoch, 1);
    log.push(sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(3)));
    assert_eq!(derive(&log).epoch, 2);
    log.push(sign_entry(&b, MemberOp::PasswordChanged { epoch: 5 }, h(4)));
    log.push(sign_entry(&a, MemberOp::PasswordChanged { epoch: 3 }, h(5)));
    log.push(sign_entry(&a, MemberOp::PasswordChanged { epoch: 0 }, h(6)));
    log.push(sign_entry(
        &dev(9),
        MemberOp::PasswordChanged { epoch: 9 },
        h(7),
    ));
    assert_eq!(derive(&log).epoch, 5);
}

#[test]
fn password_change_by_a_removed_member_does_not_raise_the_epoch() {
    // Case: B is removed at t = 3 and signs a password change (epoch 7) at t = 4.
    // Expected: the epoch stays 1.
    let (a, b, mut log) = two_members();
    log.push(sign_entry(&a, remove_op(&b), h(3)));
    log.push(sign_entry(&b, MemberOp::PasswordChanged { epoch: 7 }, h(4)));
    assert_eq!(derive(&log).epoch, 1);
}

#[test]
fn epoch_handles_the_largest_value() {
    // Case: a password change with epoch u32::MAX followed by one with epoch 2.
    // Expected: u32::MAX.
    let (a, _b, mut log) = two_members();
    log.push(sign_entry(
        &a,
        MemberOp::PasswordChanged { epoch: u32::MAX },
        h(3),
    ));
    log.push(sign_entry(&a, MemberOp::PasswordChanged { epoch: 2 }, h(4)));
    assert_eq!(derive(&log).epoch, u32::MAX);
}

// ================================================================== people (teams)

/// Anna (founder a1 with second device a2) and Ben (b1 with second device b2).
fn team() -> ([DeviceIdentity; 4], Vec<MemberEntry>) {
    let (a1, a2, b1, b2) = (dev(1), dev(2), dev(3), dev(4));
    let log = vec![
        genesis(&a1, 1),
        sign_entry(&a1, add_op(&a2, "A2", None), h(2)),
        sign_entry(&a1, add_op(&b1, "B1", Some(b1.device())), h(3)),
        sign_entry(&b1, add_op(&b2, "B2", Some(b1.device())), h(4)),
    ];
    ([a1, a2, b1, b2], log)
}

#[test]
fn person_assignment_table() {
    // Case: Anna's and Ben's devices as built by `team()`.
    // Expected: a1, a2 → Anna (a1); b1, b2 → Ben (b1); an unknown device has no person.
    let ([a1, a2, b1, b2], log) = team();
    let st = derive(&log);
    assert_eq!(st.person_of(&a1.device()), Some(a1.device()));
    assert_eq!(st.person_of(&a2.device()), Some(a1.device()));
    assert_eq!(st.person_of(&b1.device()), Some(b1.device()));
    assert_eq!(st.person_of(&b2.device()), Some(b1.device()));
    assert_eq!(st.person_of(&dev_id(9)), None);
    assert_eq!(
        st.members.iter().map(|m| m.person).collect::<Vec<_>>(),
        vec![a1.device(), a1.device(), b1.device(), b1.device()]
    );
}

#[test]
fn people_view_of_a_team_log() {
    // Case: membership::people(log) for Anna and Ben.
    // Expected: 2 people [Anna, Ben]; Anna's private records are visible to a2 and not to b2;
    // Team records to everyone; an unknown device counts as the founder's person.
    let ([a1, a2, b1, b2], log) = team();
    let p = people(&log);
    assert!(!p.is_single());
    assert_eq!(p.count(), 2);
    assert_eq!(p.persons(), vec![a1.device(), b1.device()]);
    assert!(p.allows(&Visibility::Private(a1.device()), &a2.device()));
    assert!(!p.allows(&Visibility::Private(a1.device()), &b2.device()));
    assert!(p.allows(&Visibility::Private(b1.device()), &b2.device()));
    assert!(p.allows(&Visibility::Team, &b2.device()));
    assert_eq!(p.person_of(&dev_id(9)), a1.device());
}

#[test]
fn a_legacy_log_without_persons_is_one_person() {
    // Case: three devices all added with person = None (a group from before teams), each
    // added by the previous one.
    // Expected: everyone belongs to the founder's person; the people view counts 1 person.
    let (a, b, mut log) = two_members();
    let c = dev(3);
    log.push(sign_entry(&b, add_op(&c, "C", None), h(3)));
    let st = derive(&log);
    for d in [&a, &b, &c] {
        assert_eq!(st.person_of(&d.device()), Some(a.device()));
    }
    assert_eq!(people(&log).count(), 1);
    assert!(!people(&log).is_single());
}

#[test]
fn nobody_can_add_a_device_to_another_person() {
    // Case: Anna's device adds a new device as Ben's; Ben's device adds one as Anna's; a
    // device is added for a person id that no member uses.
    // Expected: the first two are refused and the device is not a member. The third is
    // accepted since 1.1 (an invitation admits a new person into a shared group under the
    // person id of its My devices, which nobody in the shared group uses yet): C becomes a
    // member whose person is that id (1.0 refused it).
    let ([a1, _a2, b1, b2], log) = team();
    let c = dev(5);
    let rows = [
        (
            "Anna adds for Ben",
            sign_entry(&a1, add_op(&c, "C", Some(b1.device())), h(5)),
        ),
        (
            "Ben adds for Anna",
            sign_entry(&b2, add_op(&c, "C", Some(a1.device())), h(5)),
        ),
    ];
    for (label, e) in rows {
        assert!(accept_members(&log, one(&e)).is_empty(), "{label}");
        assert!(
            !is_member(&[log.clone(), vec![e]].concat(), &c.device()),
            "{label}"
        );
    }
    let new_person = sign_entry(&a1, add_op(&c, "C", Some(dev_id(77))), h(5));
    assert_eq!(
        accept_members(&log, one(&new_person))
            .iter()
            .map(|e| e.id)
            .collect::<Vec<_>>(),
        vec![new_person.id]
    );
    let st = derive(&[log.clone(), vec![new_person]].concat());
    assert_eq!(st.person_of(&c.device()), Some(dev_id(77)));
}

#[test]
fn any_member_can_admit_a_new_person_and_own_devices() {
    // Case: Ben's second device admits Cara as a new person; Cara adds her second device
    // with person = Cara and a third with person = None.
    // Expected: all accepted; three people; Cara's devices map to Cara.
    let ([a1, _a2, b1, b2], mut log) = team();
    let (c1, c2, c3) = (dev(5), dev(6), dev(7));
    let batch = vec![
        sign_entry(&b2, add_op(&c1, "C1", Some(c1.device())), h(5)),
        sign_entry(&c1, add_op(&c2, "C2", Some(c1.device())), h(6)),
        sign_entry(&c2, add_op(&c3, "C3", None), h(7)),
    ];
    assert_eq!(accept_members(&log, &batch), batch);
    log.extend(batch);
    let st = derive(&log);
    for d in [&c1, &c2, &c3] {
        assert_eq!(st.person_of(&d.device()), Some(c1.device()));
    }
    assert_eq!(
        people(&log).persons(),
        vec![a1.device(), b1.device(), c1.device()]
    );
}

#[test]
fn person_names_can_only_be_set_by_that_persons_devices() {
    // Case: Ben's second device names Ben; Anna's device tries to name Ben; a device tries to
    // name a person id that does not exist; Anna's second device names Anna twice.
    // Expected: Ben = "Ben"; the foreign and unknown-person entries are refused; Anna's name
    // is the later one.
    let ([a1, a2, b1, b2], log) = team();
    let name = |who: &DeviceIdentity, person: DeviceId, n: &str, ms: u64| {
        sign_entry(
            who,
            MemberOp::PersonName {
                person,
                name: n.into(),
            },
            h(ms),
        )
    };
    let ben = name(&b2, b1.device(), "Ben", 5);
    let forged = name(&a1, b1.device(), "Bob", 6);
    let ghost = name(&a1, dev_id(77), "Ghost", 6);
    let anna1 = name(&a2, a1.device(), "Ann", 7);
    let anna2 = name(&a1, a1.device(), "Anna", 8);
    let acc = accept_members(
        &log,
        &[forged, anna2.clone(), ghost, ben.clone(), anna1.clone()],
    );
    assert_eq!(acc, vec![ben, anna1, anna2]);
    let st = derive(&[log, acc].concat());
    assert_eq!(
        st.person_names.get(&b1.device()).map(String::as_str),
        Some("Ben")
    );
    assert_eq!(
        st.person_names.get(&a1.device()).map(String::as_str),
        Some("Anna")
    );
    assert_eq!(st.person_names.len(), 2);
    assert_eq!(st.people().name_of(&b1.device()), Some("Ben"));
    assert_eq!(st.people().name_of(&a2.device()), None);
}

#[test]
fn re_admitting_a_device_under_another_person_moves_it() {
    // Case: Ben's second device is removed; Anna re-adds that device id as her own
    // (person = None, new keys).
    // Expected: the device now belongs to Anna's person.
    let ([a1, _a2, b1, b2], mut log) = team();
    log.push(sign_entry(&b1, remove_op(&b2), h(5)));
    let b2_new = dev(4);
    log.push(sign_entry(&a1, add_op(&b2_new, "was Ben's", None), h(6)));
    let st = derive(&log);
    assert_eq!(st.person_of(&b2.device()), Some(a1.device()));
    assert!(st.is_member(&b2.device()));
}

#[test]
fn removed_devices_keep_their_person_in_the_people_view() {
    // Case: Ben's only two devices are both removed.
    // Expected: the people view still lists Ben (records he created stay private to him).
    let ([a1, _a2, b1, b2], mut log) = team();
    log.push(sign_entry(&a1, remove_op(&b1), h(5)));
    log.push(sign_entry(&a1, remove_op(&b2), h(6)));
    let p = people(&log);
    assert_eq!(p.persons(), vec![a1.device(), b1.device()]);
    assert_eq!(p.person_of(&b2.device()), b1.device());
}
