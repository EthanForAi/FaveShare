//! Identifiers (`ids`) and byte helpers (`bytes`): hex, CBOR byte strings, round trips, rejects.

use lp_model::bytes::{from_cbor, from_hex, to_cbor, to_hex};
use lp_model::ids::Key32;
use lp_model::{AssetHash, CoreError, DeviceId, RecordId};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

// ------------------------------------------------------------------ to_hex / from_hex

#[test]
fn to_hex_of_empty_slice_is_empty_string() {
    // Case: to_hex on zero bytes.
    // Expected: "".
    assert_eq!(to_hex(&[]), "");
}

#[test]
fn to_hex_is_lowercase_two_digits_per_byte() {
    // Case: bytes covering both nibbles, including a leading-zero byte.
    // Expected: "00010a7fabff" (lowercase, zero padded).
    assert_eq!(to_hex(&[0x00, 0x01, 0x0a, 0x7f, 0xab, 0xff]), "00010a7fabff");
}

#[test]
fn from_hex_accepts_lower_upper_and_mixed_case() {
    // Case: the same 4 bytes written in three letter cases.
    // Expected: each parses to [0xde, 0xad, 0xbe, 0xef].
    for s in ["deadbeef", "DEADBEEF", "DeAdBeEf"] {
        assert_eq!(from_hex::<4>(s), Some([0xde, 0xad, 0xbe, 0xef]), "{s}");
    }
}

#[test]
fn from_hex_of_empty_string_for_zero_length_array() {
    // Case: N = 0 and an empty string.
    // Expected: Some([]) (the only valid zero-length encoding).
    assert_eq!(from_hex::<0>(""), Some([]));
}

#[test]
fn from_hex_rejects_wrong_lengths_and_bad_characters() {
    // Case: inputs that are not exactly 2*N hex digits.
    // Expected: None for every row.
    let rows: &[(&str, &str)] = &[
        ("empty", ""),
        ("one digit short", "deadbee"),
        ("one digit long", "deadbeef0"),
        ("one byte long", "deadbeef00"),
        ("non-hex letter", "deadbeeg"),
        ("0x prefix", "0xadbeef"),
        ("inner space", "dead bee"),
        ("leading plus sign", "+eadbeef"),
        ("leading minus sign", "-eadbeef"),
        ("non-ASCII with the right byte length", "déadbee"),
        ("full-width digits", "１２３"),
        ("trailing newline", "deadbee\n"),
    ];
    for (label, s) in rows {
        assert_eq!(from_hex::<4>(s), None, "{label}: {s:?}");
    }
}

#[test]
fn hex_round_trips_every_byte_value() {
    // Case: 32 bytes 0x00, 0x08, 0x10 … and the 32 bytes 0xff, 0xf7 …
    // Expected: from_hex(to_hex(x)) == x.
    let a: [u8; 32] = std::array::from_fn(|i| (i * 8) as u8);
    let b: [u8; 32] = std::array::from_fn(|i| 0xff - (i * 8) as u8);
    for x in [a, b] {
        assert_eq!(from_hex::<32>(&to_hex(&x)), Some(x));
    }
}

// ------------------------------------------------------------------ id types

#[test]
fn device_id_hex_display_debug_and_bytes() {
    // Case: DeviceId with bytes 0x00..=0x0f.
    // Expected: to_hex/Display = "000102030405060708090a0b0c0d0e0f"; Debug shows the type name
    // and only the first 8 hex digits; as_bytes returns the same array.
    let d = DeviceId(std::array::from_fn(|i| i as u8));
    assert_eq!(d.to_hex(), "000102030405060708090a0b0c0d0e0f");
    assert_eq!(d.to_string(), "000102030405060708090a0b0c0d0e0f");
    assert_eq!(format!("{d:?}"), "DeviceId(00010203)");
    assert_eq!(d.as_bytes(), &std::array::from_fn::<u8, 16, _>(|i| i as u8));
}

#[test]
fn debug_names_each_id_type() {
    // Case: Debug of the four id types filled with 0xab.
    // Expected: "<TypeName>(abababab)".
    assert_eq!(format!("{:?}", DeviceId([0xab; 16])), "DeviceId(abababab)");
    assert_eq!(format!("{:?}", RecordId([0xab; 16])), "RecordId(abababab)");
    assert_eq!(
        format!("{:?}", AssetHash([0xab; 32])),
        "AssetHash(abababab)"
    );
    assert_eq!(format!("{:?}", Key32([0xab; 32])), "Key32(abababab)");
}

#[test]
fn id_from_hex_round_trips_and_checks_length_per_type() {
    // Case: 32 hex digits (16 bytes) and 64 hex digits (32 bytes).
    // Expected: 16-byte ids accept 32 digits only; 32-byte ids accept 64 digits only.
    let h16 = "00112233445566778899aabbccddeeff";
    let h32 = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";
    assert_eq!(DeviceId::from_hex(h16).map(|d| d.to_hex()).as_deref(), Some(h16));
    assert_eq!(RecordId::from_hex(h16).map(|d| d.to_hex()).as_deref(), Some(h16));
    assert_eq!(AssetHash::from_hex(h32).map(|d| d.to_hex()).as_deref(), Some(h32));
    assert_eq!(Key32::from_hex(h32).map(|d| d.to_hex()).as_deref(), Some(h32));
    assert_eq!(DeviceId::from_hex(h32), None);
    assert_eq!(RecordId::from_hex(h32), None);
    assert_eq!(AssetHash::from_hex(h16), None);
    assert_eq!(Key32::from_hex(h16), None);
}

#[test]
fn id_from_hex_rejects_garbage() {
    // Case: empty, UUID with dashes, non-hex, one digit short.
    // Expected: None for each.
    for s in [
        "",
        "00112233-4455-6677-8899-aabbccddeeff",
        "zz112233445566778899aabbccddeeff",
        "0112233445566778899aabbccddeeff",
        " 0112233445566778899aabbccddeeff",
    ] {
        assert_eq!(DeviceId::from_hex(s), None, "{s:?}");
    }
}

#[test]
fn id_from_hex_accepts_uppercase_and_normalises_to_lowercase() {
    // Case: an uppercase hex id.
    // Expected: parses; to_hex prints it in lowercase.
    let d = DeviceId::from_hex("AABBCCDDEEFF00112233445566778899").unwrap();
    assert_eq!(d.to_hex(), "aabbccddeeff00112233445566778899");
}

#[test]
fn default_ids_are_all_zero() {
    // Case: Default::default() of each id type.
    // Expected: all-zero bytes.
    assert_eq!(DeviceId::default(), DeviceId([0; 16]));
    assert_eq!(RecordId::default(), RecordId([0; 16]));
    assert_eq!(AssetHash::default(), AssetHash([0; 32]));
    assert_eq!(Key32::default(), Key32([0; 32]));
}

#[test]
fn ids_order_bytewise_like_their_hex() {
    // Case: three ids differing in the first and last byte.
    // Expected: ordering is lexicographic on the bytes (same as on the hex string).
    let mut lo = [0u8; 16];
    lo[15] = 1;
    let mut mid = [0u8; 16];
    mid[15] = 2;
    let mut hi = [0u8; 16];
    hi[0] = 1;
    let (lo, mid, hi) = (DeviceId(lo), DeviceId(mid), DeviceId(hi));
    assert!(lo < mid && mid < hi);
    let set: BTreeSet<DeviceId> = [hi, lo, mid].into_iter().collect();
    assert_eq!(set.into_iter().collect::<Vec<_>>(), vec![lo, mid, hi]);
    assert!(lo.to_hex() < mid.to_hex() && mid.to_hex() < hi.to_hex());
}

#[test]
fn ids_hash_and_compare_by_value() {
    // Case: two equal ids and one different in a HashSet.
    // Expected: the set holds 2 elements.
    let set: HashSet<RecordId> = [RecordId([1; 16]), RecordId([1; 16]), RecordId([2; 16])]
        .into_iter()
        .collect();
    assert_eq!(set.len(), 2);
}

#[test]
fn device_id_random_is_a_uuid_v4_and_unique() {
    // Case: 200 random device ids.
    // Expected: all distinct; version nibble 4 and RFC 4122 variant bits (10xx).
    let ids: Vec<DeviceId> = (0..200).map(|_| DeviceId::random()).collect();
    let set: HashSet<DeviceId> = ids.iter().copied().collect();
    assert_eq!(set.len(), 200);
    for d in &ids {
        assert_eq!(d.0[6] >> 4, 4, "version nibble of {d}");
        assert_eq!(d.0[8] >> 6, 0b10, "variant bits of {d}");
    }
}

#[test]
fn record_id_new_is_a_uuid_v7_with_the_current_time() {
    // Case: RecordId::new() taken between two wall-clock readings.
    // Expected: version nibble 7, variant 10xx, and the 48-bit big-endian millisecond prefix lies
    // between the two readings.
    let before = lp_model::wall_ms();
    let id = RecordId::new();
    let after = lp_model::wall_ms();
    assert_eq!(id.0[6] >> 4, 7);
    assert_eq!(id.0[8] >> 6, 0b10);
    let mut ms = [0u8; 8];
    ms[2..].copy_from_slice(&id.0[..6]);
    let ms = u64::from_be_bytes(ms);
    assert!(before <= ms && ms <= after, "{before} <= {ms} <= {after}");
}

#[test]
fn record_ids_are_unique_and_sort_by_creation_time() {
    // Case: an id, a 3 ms pause, another id; plus 500 ids in a burst.
    // Expected: the later id sorts after the earlier one; the 500 are all distinct.
    let a = RecordId::new();
    std::thread::sleep(std::time::Duration::from_millis(3));
    let b = RecordId::new();
    assert!(a < b, "{a} < {b}");
    let set: HashSet<RecordId> = (0..500).map(|_| RecordId::new()).collect();
    assert_eq!(set.len(), 500);
}

// ------------------------------------------------------------------ CBOR encoding of ids

#[test]
fn ids_encode_as_cbor_byte_strings() {
    // Case: DeviceId([0xab; 16]) and AssetHash([0xcd; 32]).
    // Expected: major type 2 (byte string): 0x50 + 16 bytes; 0x58 0x20 + 32 bytes.
    let mut want = vec![0x50];
    want.extend_from_slice(&[0xab; 16]);
    assert_eq!(to_cbor(&DeviceId([0xab; 16])).unwrap(), want);
    assert_eq!(to_cbor(&RecordId([0xab; 16])).unwrap(), want);
    let mut want = vec![0x58, 0x20];
    want.extend_from_slice(&[0xcd; 32]);
    assert_eq!(to_cbor(&AssetHash([0xcd; 32])).unwrap(), want);
    assert_eq!(to_cbor(&Key32([0xcd; 32])).unwrap(), want);
}

#[test]
fn ids_round_trip_through_cbor() {
    // Case: each id type with distinct bytes.
    // Expected: decode(encode(x)) == x.
    let d = DeviceId(std::array::from_fn(|i| i as u8));
    let r = RecordId(std::array::from_fn(|i| 0xf0 | i as u8));
    let a = AssetHash(std::array::from_fn(|i| (i * 7) as u8));
    let k = Key32(std::array::from_fn(|i| 255 - i as u8));
    assert_eq!(from_cbor::<DeviceId>(&to_cbor(&d).unwrap()), Ok(d));
    assert_eq!(from_cbor::<RecordId>(&to_cbor(&r).unwrap()), Ok(r));
    assert_eq!(from_cbor::<AssetHash>(&to_cbor(&a).unwrap()), Ok(a));
    assert_eq!(from_cbor::<Key32>(&to_cbor(&k).unwrap()), Ok(k));
}

#[test]
fn id_decoding_rejects_wrong_byte_string_lengths() {
    // Case: byte strings of 0, 15, 17 and 32 bytes decoded as a 16-byte DeviceId.
    // Expected: CoreError::Protocol for each.
    for n in [0usize, 15, 17, 32] {
        let bytes = to_cbor(&ciborium::Value::Bytes(vec![7; n])).unwrap();
        assert!(
            matches!(from_cbor::<DeviceId>(&bytes), Err(CoreError::Protocol(_))),
            "{n} bytes"
        );
    }
    // Case: 31 and 33 bytes decoded as a 32-byte AssetHash.
    for n in [31usize, 33] {
        let bytes = to_cbor(&ciborium::Value::Bytes(vec![7; n])).unwrap();
        assert!(
            matches!(from_cbor::<AssetHash>(&bytes), Err(CoreError::Protocol(_))),
            "{n} bytes"
        );
    }
}

#[test]
fn id_decoding_accepts_an_array_of_integers_of_the_right_length() {
    // Case: a CBOR array of 16 small integers (how a generic encoder writes [u8; 16]).
    // Expected: decodes to the same 16 bytes.
    let arr = ciborium::Value::Array((0..16u8).map(ciborium::Value::from).collect());
    let bytes = to_cbor(&arr).unwrap();
    assert_eq!(
        from_cbor::<DeviceId>(&bytes),
        Ok(DeviceId(std::array::from_fn(|i| i as u8)))
    );
}

#[test]
fn id_decoding_rejects_a_short_array_and_wrong_types() {
    // Case: an array of 15 integers; a text string; an integer; null; an array with a value
    // that does not fit a byte.
    // Expected: CoreError::Protocol for each.
    let short = ciborium::Value::Array((0..15u8).map(ciborium::Value::from).collect());
    let mut too_big: Vec<ciborium::Value> = (0..16u8).map(ciborium::Value::from).collect();
    too_big[3] = ciborium::Value::from(256u32);
    let rows = [
        ("15-element array", short),
        (
            "text",
            ciborium::Value::Text("000102030405060708090a0b0c0d0e0f".into()),
        ),
        ("integer", ciborium::Value::from(5u8)),
        ("null", ciborium::Value::Null),
        ("element 256", ciborium::Value::Array(too_big)),
    ];
    for (label, v) in rows {
        let bytes = to_cbor(&v).unwrap();
        assert!(
            matches!(from_cbor::<DeviceId>(&bytes), Err(CoreError::Protocol(_))),
            "{label}"
        );
    }
}

// ------------------------------------------------------------------ vec_bytes

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Blob {
    #[serde(with = "lp_model::bytes::vec_bytes")]
    b: Vec<u8>,
}

#[test]
fn vec_bytes_encodes_as_a_byte_string() {
    // Case: Blob { b: [1, 2, 3] }.
    // Expected: map(1) { "b": h'010203' } = a1 61 62 43 01 02 03.
    assert_eq!(
        to_cbor(&Blob { b: vec![1, 2, 3] }).unwrap(),
        vec![0xa1, 0x61, 0x62, 0x43, 1, 2, 3]
    );
}

#[test]
fn vec_bytes_round_trips_empty_small_and_large() {
    // Case: 0 bytes, 1 byte, 23/24 bytes (CBOR length-encoding boundary), 5 000 and 70 000
    // bytes (larger than the decoder's scratch buffer and than a u16 length).
    // Expected: decode(encode(x)) == x for each.
    for n in [0usize, 1, 23, 24, 255, 256, 5_000, 70_000] {
        let blob = Blob {
            b: (0..n).map(|i| (i % 251) as u8).collect(),
        };
        let back: Blob = from_cbor(&to_cbor(&blob).unwrap()).unwrap();
        assert_eq!(back, blob, "{n} bytes");
    }
}

#[test]
fn vec_bytes_accepts_an_array_of_integers() {
    // Case: { "b": [1, 2, 255] } with an array instead of a byte string.
    // Expected: Blob { b: [1, 2, 255] }.
    let v = ciborium::Value::Map(vec![(
        ciborium::Value::Text("b".into()),
        ciborium::Value::Array(vec![1u8.into(), 2u8.into(), 255u8.into()]),
    )]);
    assert_eq!(
        from_cbor::<Blob>(&to_cbor(&v).unwrap()),
        Ok(Blob {
            b: vec![1, 2, 255]
        })
    );
}

#[test]
fn vec_bytes_rejects_text_and_out_of_range_elements() {
    // Case: { "b": "abc" } (text) and { "b": [1, 300] }.
    // Expected: CoreError::Protocol for both.
    let text = ciborium::Value::Map(vec![(
        ciborium::Value::Text("b".into()),
        ciborium::Value::Text("abc".into()),
    )]);
    let big = ciborium::Value::Map(vec![(
        ciborium::Value::Text("b".into()),
        ciborium::Value::Array(vec![1u8.into(), 300u32.into()]),
    )]);
    for (label, v) in [("text", text), ("element 300", big)] {
        assert!(
            matches!(
                from_cbor::<Blob>(&to_cbor(&v).unwrap()),
                Err(CoreError::Protocol(_))
            ),
            "{label}"
        );
    }
}

// ------------------------------------------------------------------ to_cbor / from_cbor

#[test]
fn from_cbor_of_empty_input_is_a_protocol_error() {
    // Case: zero bytes.
    // Expected: CoreError::Protocol.
    assert!(matches!(
        from_cbor::<DeviceId>(&[]),
        Err(CoreError::Protocol(_))
    ));
}

#[test]
fn from_cbor_of_truncated_input_is_a_protocol_error() {
    // Case: a 16-byte id whose encoding is cut at every possible length 1..17.
    // Expected: CoreError::Protocol at each cut.
    let full = to_cbor(&DeviceId([9; 16])).unwrap();
    assert_eq!(full.len(), 17);
    for cut in 1..full.len() {
        assert!(
            matches!(
                from_cbor::<DeviceId>(&full[..cut]),
                Err(CoreError::Protocol(_))
            ),
            "cut at {cut}"
        );
    }
}

#[test]
fn from_cbor_of_garbage_is_a_protocol_error() {
    // Case: 0xff (a lone "break"), and a reserved additional-information byte 0x1c.
    // Expected: CoreError::Protocol.
    for bytes in [&[0xffu8][..], &[0x1c][..]] {
        assert!(
            matches!(from_cbor::<u64>(bytes), Err(CoreError::Protocol(_))),
            "{bytes:?}"
        );
    }
}

#[test]
fn cbor_round_trips_plain_values() {
    // Case: an integer, a string with CJK and emoji, a nested tuple.
    // Expected: decode(encode(x)) == x; the integer 5 is the single byte 0x05.
    assert_eq!(to_cbor(&5u64).unwrap(), vec![0x05]);
    assert_eq!(from_cbor::<u64>(&[0x05]), Ok(5));
    let s = "收藏 🎉 مرحبا".to_string();
    assert_eq!(from_cbor::<String>(&to_cbor(&s).unwrap()), Ok(s));
    let t = (1u8, "x".to_string(), vec![true, false]);
    assert_eq!(
        from_cbor::<(u8, String, Vec<bool>)>(&to_cbor(&t).unwrap()),
        Ok(t)
    );
}
