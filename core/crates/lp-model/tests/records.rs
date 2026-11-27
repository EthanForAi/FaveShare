//! Synced records (`records`): kinds, fields, tags, favorites, collections, conflicts, member
//! entries — constructors, helpers and CBOR round trips including unknown and missing fields.

use ciborium::Value;
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::ids::Key32;
use lp_model::{
    AssetHash, AssetRef, CollectionRecord, ConflictCopy, ConflictField, ConflictSide,
    ConflictValue, CoreError, DeviceId, DeviceKind, Dot, FavoriteKind, FavoriteRecord, Field, Hlc,
    Member, MemberEntry, MemberOp, RecordId, RecordKind, SyncRecord, TagSet, TagState,
    VersionVector, Visibility,
};
use serde::de::DeserializeOwned;
use serde::Serialize;

// ------------------------------------------------------------------ helpers

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}

fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}

fn dot(n: u8, c: u64) -> Dot {
    Dot {
        device: dev(n),
        counter: c,
    }
}

fn h(ms: u64) -> Hlc {
    Hlc::new(ms, 0)
}

fn text_favorite() -> FavoriteRecord {
    FavoriteRecord::new(
        rid(0xa1),
        FavoriteKind::Text,
        dev(1),
        h(1000),
        "Shopping list".into(),
        Some("milk, eggs".into()),
        None,
        None,
    )
}

fn asset(thumb: Option<AssetHash>) -> AssetRef {
    AssetRef {
        hash: AssetHash([0x11; 32]),
        size: 4_096,
        mime: "image/png".into(),
        filename: "photo.png".into(),
        thumb,
        info: Some("2400×1200".into()),
        thumb_size: thumb.map(|_| 512),
    }
}

fn image_favorite() -> FavoriteRecord {
    FavoriteRecord::new(
        rid(0xa2),
        FavoriteKind::Image,
        dev(2),
        h(2000),
        "photo.png".into(),
        None,
        Some(asset(Some(AssetHash([0x22; 32])))),
        Some(rid(0xc1)),
    )
}

fn collection() -> CollectionRecord {
    CollectionRecord::new(rid(0xc1), dev(1), h(500), "Recipes".into(), None, 3)
}

/// Encode to a generic CBOR value (to inspect or edit the wire form).
fn value_of<T: Serialize>(v: &T) -> Value {
    from_cbor(&to_cbor(v).unwrap()).unwrap()
}

/// Decode from a generic CBOR value.
fn decode<T: DeserializeOwned>(v: &Value) -> Result<T, CoreError> {
    from_cbor(&to_cbor(v).unwrap())
}

fn key(k: &str) -> Value {
    Value::Text(k.into())
}

fn get<'a>(map: &'a Value, k: &str) -> Option<&'a Value> {
    map.as_map()
        .unwrap()
        .iter()
        .find(|(kk, _)| kk.as_text() == Some(k))
        .map(|(_, v)| v)
}

fn keys(map: &Value) -> Vec<String> {
    let mut v: Vec<String> = map
        .as_map()
        .unwrap()
        .iter()
        .map(|(k, _)| k.as_text().unwrap().to_string())
        .collect();
    v.sort();
    v
}

fn without(map: &Value, k: &str) -> Value {
    Value::Map(
        map.as_map()
            .unwrap()
            .iter()
            .filter(|(kk, _)| kk.as_text() != Some(k))
            .cloned()
            .collect(),
    )
}

fn with(map: &Value, k: &str, v: Value) -> Value {
    let mut m: Vec<(Value, Value)> = without(map, k).as_map().unwrap().clone();
    m.push((key(k), v));
    Value::Map(m)
}

fn round_trip<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(v: &T) {
    let back: T = from_cbor(&to_cbor(v).unwrap()).unwrap();
    assert_eq!(&back, v);
}

// ------------------------------------------------------------------ FavoriteKind

#[test]
fn favorite_kind_names_parse_and_textual_table() {
    // Case: every kind.
    // Expected: as_str/parse are inverse; text, link and code live in `body` (textual), image,
    // video and file do not; the CBOR form is the same lowercase text.
    let rows = [
        (FavoriteKind::Text, "text", true),
        (FavoriteKind::Link, "link", true),
        (FavoriteKind::Image, "image", false),
        (FavoriteKind::Video, "video", false),
        (FavoriteKind::File, "file", false),
        (FavoriteKind::Code, "code", true),
    ];
    for (kind, name, textual) in rows {
        assert_eq!(kind.as_str(), name);
        assert_eq!(FavoriteKind::parse(name), Some(kind));
        assert_eq!(kind.is_textual(), textual, "{name}");
        assert_eq!(value_of(&kind), key(name));
        assert_eq!(decode::<FavoriteKind>(&key(name)), Ok(kind));
    }
}

#[test]
fn favorite_kind_parse_rejects_unknown_names() {
    // Case: empty, wrong case, surrounding space, plural, an unknown kind.
    // Expected: None for each; decoding an unknown name from CBOR is a Protocol error.
    for s in ["", "Text", "TEXT", " text", "text ", "texts", "audio", "文本"] {
        assert_eq!(FavoriteKind::parse(s), None, "{s:?}");
    }
    assert!(matches!(
        decode::<FavoriteKind>(&key("audio")),
        Err(CoreError::Protocol(_))
    ));
    assert!(matches!(
        decode::<FavoriteKind>(&key("Text")),
        Err(CoreError::Protocol(_))
    ));
}

// ------------------------------------------------------------------ Field

#[test]
fn field_new_stores_value_dot_and_hlc() {
    // Case: Field::new("v", (dev1, 2), 30 ms).
    // Expected: the three parts are stored as given.
    let f = Field::new("v".to_string(), dot(1, 2), h(30));
    assert_eq!(f.value, "v");
    assert_eq!(f.dot, dot(1, 2));
    assert_eq!(f.hlc, h(30));
}

#[test]
fn lww_newer_than_table() {
    // Case: pairs of fields differing in hlc, device or only in dot counter / value.
    // Expected: the later hlc wins; on equal hlc the larger device id wins; a field is not
    // newer than itself; counter and value play no part.
    let f = |ms: u64, d: u8, c: u64| Field::new(0u8, dot(d, c), h(ms));
    let rows = [
        ("later hlc wins", f(2, 1, 1), f(1, 9, 9), true),
        ("earlier hlc loses", f(1, 9, 9), f(2, 1, 1), false),
        ("same hlc, larger device wins", f(5, 2, 1), f(5, 1, 1), true),
        ("same hlc, smaller device loses", f(5, 1, 1), f(5, 2, 1), false),
        ("identical is not newer", f(5, 1, 1), f(5, 1, 1), false),
        ("same hlc and device, counter ignored", f(5, 1, 9), f(5, 1, 1), false),
    ];
    for (label, a, b, want) in rows {
        assert_eq!(a.lww_newer_than(&b), want, "{label}");
    }
    // Hlc counter (low 16 bits) takes part in the order.
    let a = Field::new(0u8, dot(1, 1), Hlc::new(5, 1));
    let b = Field::new(0u8, dot(9, 1), Hlc::new(5, 0));
    assert!(a.lww_newer_than(&b));
    assert!(!b.lww_newer_than(&a));
}

#[test]
fn lww_order_is_total_for_distinct_writers() {
    // Case: two fields with the same hlc written by different devices.
    // Expected: exactly one of them is newer (every device picks the same winner).
    let a = Field::new("a", dot(1, 1), h(7));
    let b = Field::new("b", dot(2, 1), h(7));
    assert!(a.lww_newer_than(&b) ^ b.lww_newer_than(&a));
}

#[test]
fn field_serialises_as_value_dot_hlc_map() {
    // Case: Field { value: true, dot: (dev1, 1), hlc: 5 }.
    // Expected: keys {dot, hlc, value}; value true; hlc 5; round trip.
    let f = Field::new(true, dot(1, 1), Hlc(5));
    let v = value_of(&f);
    assert_eq!(keys(&v), ["dot", "hlc", "value"]);
    assert_eq!(get(&v, "value"), Some(&Value::Bool(true)));
    assert_eq!(get(&v, "hlc"), Some(&Value::from(5u8)));
    round_trip(&f);
}

#[test]
fn field_decoding_requires_value_dot_and_hlc() {
    // Case: a Field<bool> map with one of its three keys removed.
    // Expected: CoreError::Protocol for each.
    let v = value_of(&Field::new(true, dot(1, 1), Hlc(5)));
    for k in ["value", "dot", "hlc"] {
        assert!(
            matches!(
                decode::<Field<bool>>(&without(&v, k)),
                Err(CoreError::Protocol(_))
            ),
            "missing {k}"
        );
    }
}

#[test]
fn field_of_option_distinguishes_null_from_missing() {
    // Case: Field<Option<String>> with value null; the same map without "value".
    // Expected: null decodes to None; a missing "value" also reads as None (serde treats an
    // absent optional as None) — both mean "no value".
    let f: Field<Option<String>> = Field::new(None, dot(1, 1), Hlc(5));
    let v = value_of(&f);
    assert_eq!(get(&v, "value"), Some(&Value::Null));
    assert_eq!(decode::<Field<Option<String>>>(&v), Ok(f.clone()));
    assert_eq!(decode::<Field<Option<String>>>(&without(&v, "value")), Ok(f));
}

// ------------------------------------------------------------------ AssetRef

#[test]
fn asset_ref_round_trips_with_and_without_thumbnail() {
    // Case: an asset with thumbnail, info and thumb size; one with none of them.
    // Expected: both round trip unchanged.
    round_trip(&asset(Some(AssetHash([0x22; 32]))));
    let mut plain = asset(None);
    plain.info = None;
    round_trip(&plain);
}

#[test]
fn asset_ref_written_before_info_and_thumb_size_existed_still_decodes() {
    // Case: an AssetRef map without "info" and "thumb_size" (older app version).
    // Expected: decodes with info = None and thumb_size = None; other fields kept.
    let a = asset(Some(AssetHash([0x22; 32])));
    let old = without(&without(&value_of(&a), "info"), "thumb_size");
    let back: AssetRef = decode(&old).unwrap();
    assert_eq!(back.info, None);
    assert_eq!(back.thumb_size, None);
    assert_eq!(back.hash, a.hash);
    assert_eq!(back.size, 4_096);
    assert_eq!(back.mime, "image/png");
    assert_eq!(back.filename, "photo.png");
    assert_eq!(back.thumb, Some(AssetHash([0x22; 32])));
}

#[test]
fn asset_ref_decoding_requires_hash_size_mime_and_filename() {
    // Case: an AssetRef map with one required key removed.
    // Expected: CoreError::Protocol for each.
    let v = value_of(&asset(None));
    for k in ["hash", "size", "mime", "filename"] {
        assert!(
            matches!(
                decode::<AssetRef>(&without(&v, k)),
                Err(CoreError::Protocol(_))
            ),
            "missing {k}"
        );
    }
}

#[test]
fn asset_ref_keeps_unicode_names_and_extreme_sizes() {
    // Case: a file name with CJK, emoji, RTL text and a path separator; size 0 and u64::MAX.
    // Expected: round trips byte for byte.
    for size in [0u64, u64::MAX] {
        let a = AssetRef {
            hash: AssetHash([0; 32]),
            size,
            mime: String::new(),
            filename: "报告 📎 تقرير/v2 .pdf".into(),
            thumb: None,
            info: Some(String::new()),
            thumb_size: Some(0),
        };
        round_trip(&a);
    }
}

// ------------------------------------------------------------------ TagSet

#[test]
fn empty_tag_set_has_no_tags() {
    // Case: TagSet::default().
    // Expected: contains() false, tags() empty, CBOR is the empty map a0.
    let t = TagSet::default();
    assert!(!t.contains("x"));
    assert_eq!(t.tags(), Vec::<String>::new());
    assert_eq!(to_cbor(&t).unwrap(), vec![0xa0]);
}

#[test]
fn add_makes_a_tag_present_and_tags_are_listed_sorted() {
    // Case: add "work", "art", "收藏" with different dots.
    // Expected: each is contained; tags() lists them in byte order: art, work, 收藏.
    let mut t = TagSet::default();
    t.add("work", dot(1, 1));
    t.add("art", dot(1, 2));
    t.add("收藏", dot(1, 3));
    assert!(t.contains("work") && t.contains("art") && t.contains("收藏"));
    assert_eq!(t.tags(), ["art", "work", "收藏"]);
}

#[test]
fn tags_are_case_and_whitespace_sensitive() {
    // Case: add "Work".
    // Expected: "Work" is present; "work" and "Work " are not (no normalisation here).
    let mut t = TagSet::default();
    t.add("Work", dot(1, 1));
    assert!(t.contains("Work"));
    assert!(!t.contains("work"));
    assert!(!t.contains("Work "));
}

#[test]
fn remove_hides_the_tag_but_keeps_its_history() {
    // Case: add then remove "a".
    // Expected: not contained, tags() empty; the add dot is recorded as removed.
    let mut t = TagSet::default();
    t.add("a", dot(1, 1));
    t.remove("a");
    assert!(!t.contains("a"));
    assert!(t.tags().is_empty());
    let st = &t.0["a"];
    assert_eq!(st.adds.len(), 1);
    assert_eq!(st.removes, st.adds);
}

#[test]
fn remove_of_an_unknown_tag_does_nothing() {
    // Case: remove "missing" from an empty set and from a set with another tag.
    // Expected: no entry is created; the other tag stays.
    let mut t = TagSet::default();
    t.remove("missing");
    assert!(t.0.is_empty());
    t.add("a", dot(1, 1));
    t.remove("missing");
    assert_eq!(t.tags(), ["a"]);
    assert_eq!(t.0.len(), 1);
}

#[test]
fn remove_twice_is_the_same_as_once() {
    // Case: add, remove, remove.
    // Expected: same state as after the first remove.
    let mut t = TagSet::default();
    t.add("a", dot(1, 1));
    t.remove("a");
    let once = t.clone();
    t.remove("a");
    assert_eq!(t, once);
}

#[test]
fn re_adding_after_remove_with_a_new_dot_brings_the_tag_back() {
    // Case: add (dot 1), remove, add (dot 2).
    // Expected: contained again.
    let mut t = TagSet::default();
    t.add("a", dot(1, 1));
    t.remove("a");
    t.add("a", dot(1, 2));
    assert!(t.contains("a"));
    assert_eq!(t.tags(), ["a"]);
}

#[test]
fn re_adding_with_an_already_removed_dot_does_not_bring_it_back() {
    // Case: add (dot 1), remove, add again with the same dot 1.
    // Expected: still absent (that write was already observed and removed).
    let mut t = TagSet::default();
    t.add("a", dot(1, 1));
    t.remove("a");
    t.add("a", dot(1, 1));
    assert!(!t.contains("a"));
}

#[test]
fn adding_the_same_dot_twice_is_idempotent() {
    // Case: add "a" twice with the same dot.
    // Expected: one add dot recorded.
    let mut t = TagSet::default();
    t.add("a", dot(1, 1));
    t.add("a", dot(1, 1));
    assert_eq!(t.0["a"].adds.len(), 1);
}

#[test]
fn remove_only_covers_adds_seen_by_this_replica() {
    // Case: replica X adds (dot 1); replica Y adds the same tag (dot 2) without seeing X;
    // X removes, then merges Y.
    // Expected: the tag is present (Y's add was not observed by the remove).
    let mut x = TagSet::default();
    x.add("a", dot(1, 1));
    let mut y = TagSet::default();
    y.add("a", dot(2, 1));
    x.remove("a");
    x.merge(&y);
    assert!(x.contains("a"));
}

#[test]
fn remove_seen_by_both_replicas_wins_after_merge() {
    // Case: X adds, Y copies X, X removes, both merge each other.
    // Expected: absent on both.
    let mut x = TagSet::default();
    x.add("a", dot(1, 1));
    let mut y = x.clone();
    x.remove("a");
    y.merge(&x);
    x.merge(&y);
    assert!(!x.contains("a") && !y.contains("a"));
    assert_eq!(x, y);
}

#[test]
fn tag_merge_is_idempotent_commutative_and_associative() {
    // Case: three replicas with overlapping adds and removes.
    // Expected: a⊔a = a; a⊔b = b⊔a; (a⊔b)⊔c = a⊔(b⊔c); final tags are ["p", "q"]
    // ("r" was added once and removed; "p" has an unremoved concurrent add).
    let mut a = TagSet::default();
    a.add("p", dot(1, 1));
    a.add("r", dot(1, 2));
    let mut b = a.clone();
    b.remove("p");
    b.remove("r");
    b.add("q", dot(2, 1));
    let mut c = TagSet::default();
    c.add("p", dot(3, 1));
    let m = |x: &TagSet, y: &TagSet| {
        let mut z = x.clone();
        z.merge(y);
        z
    };
    assert_eq!(m(&a, &a), a);
    assert_eq!(m(&a, &b), m(&b, &a));
    let left = m(&m(&a, &b), &c);
    let right = m(&a, &m(&b, &c));
    assert_eq!(left, right);
    assert_eq!(left.tags(), ["p", "q"]);
}

#[test]
fn merge_with_empty_changes_nothing() {
    // Case: merge an empty set into a set and the reverse.
    // Expected: both equal the non-empty set.
    let mut a = TagSet::default();
    a.add("p", dot(1, 1));
    let mut x = a.clone();
    x.merge(&TagSet::default());
    assert_eq!(x, a);
    let mut y = TagSet::default();
    y.merge(&a);
    assert_eq!(y, a);
}

#[test]
fn tag_set_round_trips_including_removed_tags_and_odd_names() {
    // Case: tags "", " ", an emoji tag and a 1 000-character tag; one of them removed.
    // Expected: round trips unchanged; the wire form of a tag is {"adds": [...], "removes": [...]}.
    let mut t = TagSet::default();
    t.add("", dot(1, 1));
    t.add(" ", dot(1, 2));
    t.add("🎉", dot(1, 3));
    t.add(&"x".repeat(1000), dot(2, 1));
    t.remove("🎉");
    round_trip(&t);
    let v = value_of(&t);
    assert_eq!(keys(get(&v, "🎉").unwrap()), ["adds", "removes"]);
    assert_eq!(t.tags(), ["".to_string(), " ".to_string(), "x".repeat(1000)]);
}

#[test]
fn tag_state_with_only_removes_is_not_present() {
    // Case: a TagState that holds a remove dot but no add (seen through a merge of removes).
    // Expected: the tag is absent.
    let mut st = TagState::default();
    st.removes.insert(dot(1, 1));
    let t = TagSet([("a".to_string(), st)].into_iter().collect());
    assert!(!t.contains("a"));
    assert!(t.tags().is_empty());
}

// ------------------------------------------------------------------ FavoriteRecord

#[test]
fn new_favorite_stamps_every_field_with_the_first_dot() {
    // Case: FavoriteRecord::new for a text favorite by dev1 at 1000 ms.
    // Expected: every field carries dot (dev1, 1) and hlc 1000; vv = {dev1: 1}; defaults:
    // not pinned, empty notes, not deleted, not purged, no tags, no visibility, not hidden,
    // no extra fields.
    let f = text_favorite();
    let (d, t) = (dot(1, 1), h(1000));
    assert_eq!(f.id, rid(0xa1));
    assert_eq!(f.kind, FavoriteKind::Text);
    assert_eq!(f.origin_device, dev(1));
    assert_eq!(f.created, t);
    assert_eq!(f.title, Field::new("Shopping list".to_string(), d, t));
    assert_eq!(f.body, Field::new(Some("milk, eggs".to_string()), d, t));
    assert_eq!(f.asset, Field::new(None, d, t));
    assert_eq!(f.collection, Field::new(None, d, t));
    assert_eq!(f.pinned, Field::new(false, d, t));
    assert_eq!(f.notes, Field::new(String::new(), d, t));
    assert_eq!(f.deleted, Field::new(None, d, t));
    assert!(!f.purged);
    assert_eq!(f.tags, TagSet::default());
    assert_eq!(f.vv, VersionVector([(dev(1), 1)].into_iter().collect()));
    assert_eq!(f.visibility, None);
    assert!(!f.hidden);
    assert!(f.extra.is_empty());
}

#[test]
fn new_file_favorite_keeps_asset_and_collection() {
    // Case: FavoriteRecord::new for an image with an asset in a collection.
    // Expected: body None, asset and collection stored.
    let f = image_favorite();
    assert_eq!(f.body.value, None);
    assert_eq!(f.asset.value, Some(asset(Some(AssetHash([0x22; 32])))));
    assert_eq!(f.collection.value, Some(rid(0xc1)));
}

#[test]
fn begin_edit_returns_the_next_dot_and_the_given_hlc() {
    // Case: the creator edits twice, then another device edits.
    // Expected: dots (dev1,2), (dev1,3), (dev2,1); the hlc passed in is returned unchanged;
    // vv = {dev1: 3, dev2: 1}.
    let mut f = text_favorite();
    assert_eq!(f.begin_edit(dev(1), h(1100)), (dot(1, 2), h(1100)));
    assert_eq!(f.begin_edit(dev(1), h(1200)), (dot(1, 3), h(1200)));
    assert_eq!(f.begin_edit(dev(2), h(900)), (dot(2, 1), h(900)));
    assert_eq!(
        f.vv,
        VersionVector([(dev(1), 3), (dev(2), 1)].into_iter().collect())
    );
}

#[test]
fn live_and_trash_state_table() {
    // Case: every combination of deleted / purged / hidden.
    // Expected: live only when none is set; in trash only when deleted and neither purged
    // nor hidden; never both.
    for deleted in [false, true] {
        for purged in [false, true] {
            for hidden in [false, true] {
                let mut f = text_favorite();
                f.deleted.value = deleted.then(|| h(1500));
                f.purged = purged;
                f.hidden = hidden;
                let label = format!("deleted={deleted} purged={purged} hidden={hidden}");
                assert_eq!(f.is_live(), !deleted && !purged && !hidden, "live: {label}");
                assert_eq!(f.in_trash(), deleted && !purged && !hidden, "trash: {label}");
                assert!(!(f.is_live() && f.in_trash()), "{label}");
            }
        }
    }
}

#[test]
fn asset_hashes_lists_file_then_thumbnail() {
    // Case: no asset; asset without thumbnail; asset with thumbnail.
    // Expected: []; [file]; [file, thumb].
    assert_eq!(text_favorite().asset_hashes(), vec![]);
    let mut f = image_favorite();
    assert_eq!(
        f.asset_hashes(),
        vec![AssetHash([0x11; 32]), AssetHash([0x22; 32])]
    );
    f.asset.value = Some(asset(None));
    assert_eq!(f.asset_hashes(), vec![AssetHash([0x11; 32])]);
}

#[test]
fn favorite_wire_form_has_exactly_the_documented_keys() {
    // Case: a new favorite without visibility, not hidden, no extras.
    // Expected: 14 keys; "visibility" and "hidden" are left out; kind is "text"; id is a
    // 16-byte string.
    let v = value_of(&text_favorite());
    assert_eq!(
        keys(&v),
        [
            "asset",
            "body",
            "collection",
            "created",
            "deleted",
            "id",
            "kind",
            "notes",
            "origin_device",
            "pinned",
            "purged",
            "tags",
            "title",
            "vv"
        ]
    );
    assert_eq!(get(&v, "kind"), Some(&key("text")));
    assert_eq!(get(&v, "id"), Some(&Value::Bytes(vec![0xa1; 16])));
    assert_eq!(get(&v, "purged"), Some(&Value::Bool(false)));
}

#[test]
fn favorite_wire_form_adds_visibility_and_hidden_only_when_set() {
    // Case: a favorite shared with the team and marked hidden.
    // Expected: keys "visibility" (value "team") and "hidden" (true) appear.
    let mut f = text_favorite();
    f.visibility = Some(Field::new(Visibility::Team, dot(1, 2), h(1100)));
    f.hidden = true;
    let v = value_of(&f);
    assert_eq!(get(get(&v, "visibility").unwrap(), "value"), Some(&key("team")));
    assert_eq!(get(&v, "hidden"), Some(&Value::Bool(true)));
    round_trip(&f);
}

#[test]
fn favorite_round_trips_in_every_state() {
    // Case: text and image favorites; edited, pinned, tagged, in trash, purged, private,
    // hidden, with unicode content.
    // Expected: decode(encode(x)) == x for each.
    let mut edited = text_favorite();
    let (d, t) = edited.begin_edit(dev(2), h(3000));
    edited.title = Field::new("标题 🎉 عنوان".into(), d, t);
    edited.pinned = Field::new(true, d, t);
    edited.notes = Field::new("line1\nline2\t\u{0}end".into(), d, t);
    edited.tags.add("work", d);
    edited.tags.add("gone", d);
    edited.tags.remove("gone");

    let mut trashed = image_favorite();
    trashed.deleted.value = Some(h(5000));

    let mut purged = text_favorite();
    purged.purged = true;
    purged.body.value = None;
    purged.title.value = String::new();

    let mut private = text_favorite();
    private.visibility = Some(Field::new(Visibility::Private(dev(1)), dot(1, 2), h(1100)));

    let mut hidden = text_favorite();
    hidden.hidden = true;
    hidden.visibility = Some(Field::new(Visibility::Private(dev(9)), dot(9, 1), h(1100)));

    for f in [
        text_favorite(),
        image_favorite(),
        edited,
        trashed,
        purged,
        private,
        hidden,
    ] {
        round_trip(&f);
    }
}

#[test]
fn favorite_round_trips_a_very_long_body() {
    // Case: a 1 MiB body.
    // Expected: round trips unchanged.
    let mut f = text_favorite();
    f.body.value = Some("é".repeat(512 * 1024));
    round_trip(&f);
}

#[test]
fn favorite_keeps_unknown_fields_of_every_cbor_type() {
    // Case: a favorite map with five unknown top-level keys (integer, text, bytes, array,
    // nested map) as a newer app version might write.
    // Expected: they land in `extra` with their values, and encoding again writes them back
    // unchanged.
    let nested = Value::Map(vec![(key("k"), Value::Array(vec![Value::Null]))]);
    let extras = [
        ("z_int", Value::from(42u8)),
        ("z_text", key("hello")),
        ("z_bytes", Value::Bytes(vec![1, 2, 3])),
        ("z_array", Value::Array(vec![Value::Bool(true), Value::from(-1i8)])),
        ("z_map", nested),
    ];
    let mut v = value_of(&text_favorite());
    for (k, val) in &extras {
        v = with(&v, k, val.clone());
    }
    let f: FavoriteRecord = decode(&v).unwrap();
    assert_eq!(f.extra.len(), 5);
    for (k, val) in &extras {
        assert_eq!(f.extra.get(*k), Some(val), "{k}");
    }
    assert_eq!(f.title.value, "Shopping list");
    let again = value_of(&f);
    for (k, val) in &extras {
        assert_eq!(get(&again, k), Some(val), "written back: {k}");
    }
    assert_eq!(keys(&again).len(), 14 + 5);
}

#[test]
fn favorite_without_optional_fields_decodes_with_defaults() {
    // Case: a favorite map without "purged" (and without visibility / hidden).
    // Expected: purged = false, visibility = None, hidden = false.
    let v = without(&value_of(&text_favorite()), "purged");
    let f: FavoriteRecord = decode(&v).unwrap();
    assert!(!f.purged);
    assert_eq!(f.visibility, None);
    assert!(!f.hidden);
    assert_eq!(f, text_favorite());
}

#[test]
fn favorite_decoding_requires_every_core_field() {
    // Case: a favorite map with one required key removed.
    // Expected: CoreError::Protocol for each of the 13 keys.
    let v = value_of(&text_favorite());
    for k in [
        "id",
        "kind",
        "origin_device",
        "created",
        "title",
        "body",
        "asset",
        "collection",
        "pinned",
        "notes",
        "deleted",
        "tags",
        "vv",
    ] {
        assert!(
            matches!(
                decode::<FavoriteRecord>(&without(&v, k)),
                Err(CoreError::Protocol(_))
            ),
            "missing {k}"
        );
    }
}

#[test]
fn favorite_decoding_rejects_wrong_types_and_unknown_kinds() {
    // Case: kind "audio" (unknown), kind 3, id as text, pinned as a bare bool, vv as an array,
    // hidden as text.
    // Expected: CoreError::Protocol for each.
    let v = value_of(&text_favorite());
    let rows = [
        ("unknown kind", with(&v, "kind", key("audio"))),
        ("integer kind", with(&v, "kind", Value::from(3u8))),
        ("text id", with(&v, "id", key("a1a1"))),
        ("bare bool pinned", with(&v, "pinned", Value::Bool(true))),
        ("array vv", with(&v, "vv", Value::Array(vec![]))),
        ("text hidden", with(&v, "hidden", key("yes"))),
        ("short id", with(&v, "id", Value::Bytes(vec![1; 15]))),
    ];
    for (label, bad) in rows {
        assert!(
            matches!(
                decode::<FavoriteRecord>(&bad),
                Err(CoreError::Protocol(_))
            ),
            "{label}"
        );
    }
}

#[test]
fn favorite_decoding_rejects_non_map_input() {
    // Case: an array, a text string and null where a favorite is expected.
    // Expected: CoreError::Protocol.
    for v in [Value::Array(vec![]), key("favorite"), Value::Null] {
        assert!(matches!(
            decode::<FavoriteRecord>(&v),
            Err(CoreError::Protocol(_))
        ));
    }
}

// ------------------------------------------------------------------ CollectionRecord

#[test]
fn new_collection_stamps_every_field_with_the_first_dot() {
    // Case: CollectionRecord::new("Recipes", colour 3) by dev1 at 500 ms.
    // Expected: all fields carry (dev1, 1) / 500; empty sort key; not deleted; vv {dev1: 1};
    // no visibility; not hidden.
    let c = collection();
    let (d, t) = (dot(1, 1), h(500));
    assert_eq!(c.id, rid(0xc1));
    assert_eq!(c.name, Field::new("Recipes".to_string(), d, t));
    assert_eq!(c.parent, Field::new(None, d, t));
    assert_eq!(c.sort_key, Field::new(String::new(), d, t));
    assert_eq!(c.color, Field::new(3u8, d, t));
    assert_eq!(c.deleted, Field::new(None, d, t));
    assert_eq!(c.vv, VersionVector([(dev(1), 1)].into_iter().collect()));
    assert_eq!(c.visibility, None);
    assert!(!c.hidden);
    assert!(c.extra.is_empty());
}

#[test]
fn nested_collection_keeps_its_parent_and_colour_bounds() {
    // Case: a child collection with a parent, colours 0 and 255.
    // Expected: stored as given.
    for color in [0u8, 255] {
        let c = CollectionRecord::new(rid(2), dev(1), h(1), "子收藏夹".into(), Some(rid(1)), color);
        assert_eq!(c.parent.value, Some(rid(1)));
        assert_eq!(c.color.value, color);
        round_trip(&c);
    }
}

#[test]
fn collection_begin_edit_advances_the_version_vector() {
    // Case: two edits by dev1 and one by dev3.
    // Expected: dots (dev1,2), (dev1,3), (dev3,1).
    let mut c = collection();
    assert_eq!(c.begin_edit(dev(1), h(600)), (dot(1, 2), h(600)));
    assert_eq!(c.begin_edit(dev(1), h(700)), (dot(1, 3), h(700)));
    assert_eq!(c.begin_edit(dev(3), h(650)), (dot(3, 1), h(650)));
}

#[test]
fn collection_wire_form_and_round_trips() {
    // Case: a plain collection; a deleted, team-visible one; a hidden private one with an
    // unknown field.
    // Expected: 7 keys for the plain one; all round trip; the unknown field is kept.
    let plain = collection();
    assert_eq!(
        keys(&value_of(&plain)),
        ["color", "deleted", "id", "name", "parent", "sort_key", "vv"]
    );
    round_trip(&plain);

    let mut shared = collection();
    shared.deleted.value = Some(h(900));
    shared.visibility = Some(Field::new(Visibility::Team, dot(1, 2), h(800)));
    round_trip(&shared);

    let mut hidden = collection();
    hidden.hidden = true;
    hidden.visibility = Some(Field::new(Visibility::Private(dev(4)), dot(4, 1), h(800)));
    hidden.extra.insert("future".into(), Value::from(7u8));
    round_trip(&hidden);
    assert_eq!(get(&value_of(&hidden), "future"), Some(&Value::from(7u8)));
}

#[test]
fn collection_decoding_requires_every_core_field() {
    // Case: a collection map with one required key removed.
    // Expected: CoreError::Protocol for each.
    let v = value_of(&collection());
    for k in ["id", "name", "parent", "sort_key", "color", "deleted", "vv"] {
        assert!(
            matches!(
                decode::<CollectionRecord>(&without(&v, k)),
                Err(CoreError::Protocol(_))
            ),
            "missing {k}"
        );
    }
}

#[test]
fn collection_colour_must_fit_a_byte() {
    // Case: colour value 256 on the wire.
    // Expected: CoreError::Protocol.
    let v = value_of(&collection());
    let color = with(get(&v, "color").unwrap(), "value", Value::from(256u32));
    assert!(matches!(
        decode::<CollectionRecord>(&with(&v, "color", color)),
        Err(CoreError::Protocol(_))
    ));
}

// ------------------------------------------------------------------ SyncRecord / RecordKind

#[test]
fn sync_record_accessors_for_a_favorite() {
    // Case: SyncRecord::Favorite.
    // Expected: kind Favorite, the favorite's id and vv, no visibility field, not hidden.
    let f = text_favorite();
    let r = SyncRecord::Favorite(f.clone());
    assert_eq!(r.kind(), RecordKind::Favorite);
    assert_eq!(r.id(), rid(0xa1));
    assert_eq!(r.vv(), &f.vv);
    assert_eq!(r.visibility_field(), None);
    assert!(!r.is_hidden());
}

#[test]
fn sync_record_accessors_for_a_collection() {
    // Case: SyncRecord::Collection that is hidden and private.
    // Expected: kind Collection, its id and vv, the visibility field, hidden.
    let mut c = collection();
    c.hidden = true;
    let vis = Field::new(Visibility::Private(dev(2)), dot(2, 1), h(1));
    c.visibility = Some(vis.clone());
    let r = SyncRecord::Collection(c.clone());
    assert_eq!(r.kind(), RecordKind::Collection);
    assert_eq!(r.id(), rid(0xc1));
    assert_eq!(r.vv(), &c.vv);
    assert_eq!(r.visibility_field(), Some(&vis));
    assert!(r.is_hidden());
}

#[test]
fn sync_record_visibility_and_hidden_for_a_favorite_when_set() {
    // Case: a hidden favorite with Team visibility.
    // Expected: visibility_field returns it; is_hidden true.
    let mut f = text_favorite();
    let vis = Field::new(Visibility::Team, dot(1, 2), h(2));
    f.visibility = Some(vis.clone());
    f.hidden = true;
    let r = SyncRecord::Favorite(f);
    assert_eq!(r.visibility_field(), Some(&vis));
    assert!(r.is_hidden());
}

#[test]
fn sync_record_is_tagged_with_t_and_r() {
    // Case: a favorite and a collection as SyncRecord.
    // Expected: {"t": "favorite", "r": {...}} and {"t": "collection", "r": {...}}; both round trip.
    let f = SyncRecord::Favorite(text_favorite());
    let c = SyncRecord::Collection(collection());
    let vf = value_of(&f);
    let vc = value_of(&c);
    assert_eq!(keys(&vf), ["r", "t"]);
    assert_eq!(get(&vf, "t"), Some(&key("favorite")));
    assert_eq!(get(&vc, "t"), Some(&key("collection")));
    assert_eq!(get(&vf, "r"), Some(&value_of(&text_favorite())));
    round_trip(&f);
    round_trip(&c);
}

#[test]
fn sync_record_decoding_rejects_unknown_tags_and_mismatched_content() {
    // Case: tag "bookmark"; tag "collection" with a favorite body; missing "r"; missing "t".
    // Expected: CoreError::Protocol for each.
    let v = value_of(&SyncRecord::Favorite(text_favorite()));
    let rows = [
        ("unknown tag", with(&v, "t", key("bookmark"))),
        ("capitalised tag", with(&v, "t", key("Favorite"))),
        ("wrong body for tag", with(&v, "t", key("collection"))),
        ("missing r", without(&v, "r")),
        ("missing t", without(&v, "t")),
    ];
    for (label, bad) in rows {
        assert!(
            matches!(decode::<SyncRecord>(&bad), Err(CoreError::Protocol(_))),
            "{label}"
        );
    }
}

#[test]
fn record_kind_wire_names() {
    // Case: RecordKind::Favorite and ::Collection.
    // Expected: "favorite" and "collection"; anything else is rejected.
    assert_eq!(value_of(&RecordKind::Favorite), key("favorite"));
    assert_eq!(value_of(&RecordKind::Collection), key("collection"));
    assert_eq!(decode::<RecordKind>(&key("collection")), Ok(RecordKind::Collection));
    assert!(matches!(
        decode::<RecordKind>(&key("tag")),
        Err(CoreError::Protocol(_))
    ));
}

// ------------------------------------------------------------------ conflicts

#[test]
fn conflict_field_wire_names() {
    // Case: the three conflict fields.
    // Expected: "title", "body", "asset"; unknown names are rejected.
    let rows = [
        (ConflictField::Title, "title"),
        (ConflictField::Body, "body"),
        (ConflictField::Asset, "asset"),
    ];
    for (f, name) in rows {
        assert_eq!(value_of(&f), key(name));
        assert_eq!(decode::<ConflictField>(&key(name)), Ok(f));
    }
    assert!(matches!(
        decode::<ConflictField>(&key("notes")),
        Err(CoreError::Protocol(_))
    ));
}

#[test]
fn conflict_value_variants_round_trip() {
    // Case: Text(Some), Text(None), Asset(Some), Asset(None).
    // Expected: each round trips; the wire form is {"Text": …} / {"Asset": …}.
    let values = [
        ConflictValue::Text(Some("mine".into())),
        ConflictValue::Text(None),
        ConflictValue::Asset(Some(asset(None))),
        ConflictValue::Asset(None),
    ];
    for v in &values {
        round_trip(v);
    }
    assert_eq!(
        value_of(&values[0]),
        Value::Map(vec![(key("Text"), key("mine"))])
    );
    assert_eq!(
        value_of(&values[3]),
        Value::Map(vec![(key("Asset"), Value::Null)])
    );
    assert!(matches!(
        decode::<ConflictValue>(&Value::Map(vec![(key("Link"), key("x"))])),
        Err(CoreError::Protocol(_))
    ));
}

#[test]
fn conflict_copy_round_trips_for_each_field() {
    // Case: a title conflict, a body conflict with one empty side, an asset conflict.
    // Expected: each round trips; the two sides stay in their slots.
    let side = |v: ConflictValue, d: u8, ms: u64| ConflictSide {
        value: v,
        dot: dot(d, 2),
        hlc: h(ms),
    };
    let copies = [
        ConflictCopy {
            favorite_id: rid(1),
            field: ConflictField::Title,
            a: side(ConflictValue::Text(Some("A".into())), 1, 10),
            b: side(ConflictValue::Text(Some("B".into())), 2, 11),
        },
        ConflictCopy {
            favorite_id: rid(1),
            field: ConflictField::Body,
            a: side(ConflictValue::Text(None), 1, 10),
            b: side(ConflictValue::Text(Some("正文".into())), 2, 10),
        },
        ConflictCopy {
            favorite_id: rid(2),
            field: ConflictField::Asset,
            a: side(ConflictValue::Asset(Some(asset(None))), 1, 10),
            b: side(ConflictValue::Asset(None), 2, 9),
        },
    ];
    for c in &copies {
        round_trip(c);
    }
    let v = value_of(&copies[0]);
    assert_eq!(keys(&v), ["a", "b", "favorite_id", "field"]);
    for k in ["a", "b", "favorite_id", "field"] {
        assert!(
            matches!(
                decode::<ConflictCopy>(&without(&v, k)),
                Err(CoreError::Protocol(_))
            ),
            "missing {k}"
        );
    }
}

// ------------------------------------------------------------------ DeviceKind / MemberOp / MemberEntry

#[test]
fn device_kind_wire_names() {
    // Case: every device kind.
    // Expected: lowercase names; unknown or capitalised names are rejected.
    let rows = [
        (DeviceKind::Mac, "mac"),
        (DeviceKind::Iphone, "iphone"),
        (DeviceKind::Ipad, "ipad"),
        (DeviceKind::Windows, "windows"),
        (DeviceKind::Android, "android"),
        (DeviceKind::Other, "other"),
    ];
    for (k, name) in rows {
        assert_eq!(value_of(&k), key(name));
        assert_eq!(decode::<DeviceKind>(&key(name)), Ok(k));
    }
    for bad in ["Mac", "iPhone", "linux", ""] {
        assert!(
            matches!(
                decode::<DeviceKind>(&key(bad)),
                Err(CoreError::Protocol(_))
            ),
            "{bad:?}"
        );
    }
}

fn add_op(person: Option<DeviceId>) -> MemberOp {
    MemberOp::Add {
        device: dev(2),
        name: "Wen's iPhone".into(),
        kind: DeviceKind::Iphone,
        sign_pub: Key32([0x51; 32]),
        dh_pub: Key32([0x52; 32]),
        person,
    }
}

#[test]
fn member_op_wire_form_of_each_variant() {
    // Case: Add (without person), Remove, Rename, PasswordChanged, PersonName.
    // Expected: an "op" tag with the snake_case name plus exactly the variant's fields.
    let rows: [(MemberOp, &str, &[&str]); 5] = [
        (
            add_op(None),
            "add",
            &["device", "dh_pub", "kind", "name", "op", "sign_pub"],
        ),
        (MemberOp::Remove { device: dev(2) }, "remove", &["device", "op"]),
        (
            MemberOp::Rename {
                device: dev(2),
                name: "N".into(),
            },
            "rename",
            &["device", "name", "op"],
        ),
        (
            MemberOp::PasswordChanged { epoch: 2 },
            "password_changed",
            &["epoch", "op"],
        ),
        (
            MemberOp::PersonName {
                person: dev(1),
                name: "Anna".into(),
            },
            "person_name",
            &["name", "op", "person"],
        ),
    ];
    for (op, tag, want_keys) in rows {
        let v = value_of(&op);
        assert_eq!(get(&v, "op"), Some(&key(tag)), "{tag}");
        assert_eq!(keys(&v), *want_keys, "{tag}");
        round_trip(&op);
    }
}

#[test]
fn member_add_writes_person_only_when_present() {
    // Case: Add with person = None and with person = Some(dev 2).
    // Expected: no "person" key for None (entries from before teams keep their signatures);
    // a 16-byte "person" for Some; both round trip.
    let none = value_of(&add_op(None));
    assert_eq!(get(&none, "person"), None);
    let some = value_of(&add_op(Some(dev(2))));
    assert_eq!(get(&some, "person"), Some(&Value::Bytes(vec![2; 16])));
    round_trip(&add_op(None));
    round_trip(&add_op(Some(dev(2))));
}

#[test]
fn member_op_decoding_rejects_unknown_ops_and_missing_fields() {
    // Case: op "promote"; an Add without sign_pub; a Remove without device; a map without
    // "op"; a PasswordChanged with a negative epoch.
    // Expected: CoreError::Protocol for each.
    let add = value_of(&add_op(None));
    let remove = value_of(&MemberOp::Remove { device: dev(2) });
    let pw = value_of(&MemberOp::PasswordChanged { epoch: 2 });
    let rows = [
        ("unknown op", with(&add, "op", key("promote"))),
        ("capitalised op", with(&remove, "op", key("Remove"))),
        ("add without sign_pub", without(&add, "sign_pub")),
        ("add without dh_pub", without(&add, "dh_pub")),
        ("add without name", without(&add, "name")),
        ("add without kind", without(&add, "kind")),
        ("remove without device", without(&remove, "device")),
        ("no op tag", without(&remove, "op")),
        ("negative epoch", with(&pw, "epoch", Value::from(-1i8))),
        ("epoch beyond u32", with(&pw, "epoch", Value::from(1u64 << 32))),
        ("31-byte key", with(&add, "sign_pub", Value::Bytes(vec![1; 31]))),
    ];
    for (label, bad) in rows {
        assert!(
            matches!(decode::<MemberOp>(&bad), Err(CoreError::Protocol(_))),
            "{label}"
        );
    }
}

#[test]
fn member_op_decoding_drops_fields_it_does_not_know() {
    // Case: a Remove with an extra "reason" field from a newer version.
    // Expected: (characterization) it decodes as a plain Remove; the extra field is not kept
    // (unlike favorites and collections, member operations have no `extra`).
    let v = with(
        &value_of(&MemberOp::Remove { device: dev(2) }),
        "reason",
        key("lost"),
    );
    assert_eq!(
        decode::<MemberOp>(&v),
        Ok(MemberOp::Remove { device: dev(2) })
    );
}

fn entry() -> MemberEntry {
    MemberEntry {
        id: rid(1),
        op: MemberOp::Remove { device: dev(2) },
        author: dev(3),
        hlc: Hlc::new(1, 0),
        sig: vec![0x77; 64],
    }
}

#[test]
fn member_entry_round_trips_and_writes_the_signature_as_bytes() {
    // Case: an entry with a 64-byte signature, and one with an empty signature.
    // Expected: keys {author, hlc, id, op, sig}; sig is a CBOR byte string; both round trip.
    let e = entry();
    let v = value_of(&e);
    assert_eq!(keys(&v), ["author", "hlc", "id", "op", "sig"]);
    assert_eq!(get(&v, "sig"), Some(&Value::Bytes(vec![0x77; 64])));
    round_trip(&e);
    let mut empty = entry();
    empty.sig = Vec::new();
    round_trip(&empty);
}

#[test]
fn member_entry_decoding_requires_every_field() {
    // Case: an entry map with one key removed.
    // Expected: CoreError::Protocol for each.
    let v = value_of(&entry());
    for k in ["author", "hlc", "id", "op", "sig"] {
        assert!(
            matches!(
                decode::<MemberEntry>(&without(&v, k)),
                Err(CoreError::Protocol(_))
            ),
            "missing {k}"
        );
    }
}

#[test]
fn signing_bytes_are_the_domain_prefix_plus_the_cbor_tuple() {
    // Case: id = 01×16, op = Remove{device: 02×16}, author = 03×16, hlc = (1 ms, 0).
    // Expected: "localpocket-member-v1" followed by the CBOR array
    // [h'01…', {"op": "remove", "device": h'02…'}, h'03…', 65536], byte for byte.
    let got = MemberEntry::signing_bytes(
        &rid(1),
        &MemberOp::Remove { device: dev(2) },
        &dev(3),
        Hlc::new(1, 0),
    );
    let mut want = b"localpocket-member-v1".to_vec();
    want.push(0x84); // array of 4
    want.push(0x50);
    want.extend_from_slice(&[1; 16]);
    want.push(0xa2); // map of 2
    want.push(0x62);
    want.extend_from_slice(b"op");
    want.push(0x66);
    want.extend_from_slice(b"remove");
    want.push(0x66);
    want.extend_from_slice(b"device");
    want.push(0x50);
    want.extend_from_slice(&[2; 16]);
    want.push(0x50);
    want.extend_from_slice(&[3; 16]);
    want.extend_from_slice(&[0x1a, 0x00, 0x01, 0x00, 0x00]); // 65536
    assert_eq!(got, want);
}

#[test]
fn signing_bytes_change_with_every_input_and_ignore_the_signature() {
    // Case: change id, op, author or hlc one at a time.
    // Expected: the signing bytes differ each time; the same inputs give the same bytes.
    let base = |id: RecordId, op: &MemberOp, author: DeviceId, hlc: Hlc| {
        MemberEntry::signing_bytes(&id, op, &author, hlc)
    };
    let op = MemberOp::Remove { device: dev(2) };
    let b = base(rid(1), &op, dev(3), h(1));
    assert_eq!(b, base(rid(1), &op, dev(3), h(1)));
    assert_ne!(b, base(rid(9), &op, dev(3), h(1)));
    assert_ne!(b, base(rid(1), &MemberOp::Remove { device: dev(4) }, dev(3), h(1)));
    assert_ne!(b, base(rid(1), &op, dev(4), h(1)));
    assert_ne!(b, base(rid(1), &op, dev(3), h(2)));
    assert_ne!(b, base(rid(1), &op, dev(3), Hlc::new(1, 1)));
}

#[test]
fn signing_bytes_of_an_add_differ_with_and_without_person() {
    // Case: the same Add with person None and Some.
    // Expected: different bytes; the None form does not contain the text "person".
    let none = MemberEntry::signing_bytes(&rid(1), &add_op(None), &dev(1), h(1));
    let some = MemberEntry::signing_bytes(&rid(1), &add_op(Some(dev(2))), &dev(1), h(1));
    assert_ne!(none, some);
    let has = |hay: &[u8]| hay.windows(6).any(|w| w == b"person");
    assert!(!has(&none));
    assert!(has(&some));
}

#[test]
fn member_struct_compares_by_all_fields() {
    // Case: two Members equal except for `removed`, and except for `person`.
    // Expected: not equal in both cases; a clone is equal.
    let m = Member {
        device: dev(2),
        name: "N".into(),
        kind: DeviceKind::Mac,
        sign_pub: Key32([1; 32]),
        dh_pub: Key32([2; 32]),
        removed: false,
        person: dev(2),
    };
    assert_eq!(m.clone(), m);
    let mut removed = m.clone();
    removed.removed = true;
    assert_ne!(removed, m);
    let mut other_person = m.clone();
    other_person.person = dev(1);
    assert_ne!(other_person, m);
}
