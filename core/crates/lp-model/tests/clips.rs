//! Clipboard offers (`clips`): limits, the CBOR form of `ClipOffer` (docs/protocol-sync.md),
//! optional fields, the `opt_vec_bytes` helper, and the `ClipSource` trait.

use ciborium::Value;
use lp_model::bytes::{from_cbor, opt_vec_bytes, to_cbor};
use lp_model::clips::{
    CLIP_FILE_TTL_MS, CLIP_MAX_TEXT_BYTES, CLIP_TEXT_OFFER_MS, CLIP_THUMB_MAX_BYTES,
};
use lp_model::records::FavoriteKind;
use lp_model::{AssetHash, ClipOffer, ClipSource, DeviceId, RecordId, Result};
use serde::{Deserialize, Serialize};
use std::sync::Mutex;

fn text_offer() -> ClipOffer {
    ClipOffer {
        id: RecordId([1; 16]),
        kind: FavoriteKind::Link,
        text: Some("https://example.com/a".into()),
        file_name: None,
        mime: None,
        size: None,
        hash: None,
        copied_at_ms: 1_700_000_000_000,
        origin: DeviceId([2; 16]),
        thumb: None,
    }
}

fn file_offer() -> ClipOffer {
    ClipOffer {
        id: RecordId([3; 16]),
        kind: FavoriteKind::Image,
        text: None,
        file_name: Some("photo.jpg".into()),
        mime: Some("image/jpeg".into()),
        size: Some(4_000_000),
        hash: Some(AssetHash([4; 32])),
        copied_at_ms: 1_700_000_000_500,
        origin: DeviceId([5; 16]),
        thumb: Some(vec![0xff, 0xd8, 0xff]),
    }
}

fn map(v: &Value) -> Vec<(String, Value)> {
    v.as_map()
        .expect("a map")
        .iter()
        .map(|(k, v)| (k.as_text().expect("text key").to_string(), v.clone()))
        .collect()
}

fn field<'a>(m: &'a [(String, Value)], k: &str) -> Option<&'a Value> {
    m.iter().find(|(kk, _)| kk == k).map(|(_, v)| v)
}

#[test]
fn clip_limits() {
    // Case: the clipboard constants.
    // Expected: text offered for 24 h; files kept 30 min; text up to 256 KiB; previews up to
    // 24 KiB.
    assert_eq!(CLIP_TEXT_OFFER_MS, 86_400_000);
    assert_eq!(CLIP_FILE_TTL_MS, 1_800_000);
    assert_eq!(CLIP_MAX_TEXT_BYTES, 262_144);
    assert_eq!(CLIP_THUMB_MAX_BYTES, 24_576);
}

#[test]
fn clip_offers_round_trip_through_cbor() {
    // Case: a text offer (no file fields, no preview) and a file offer with every field.
    // Expected: each decodes back to an equal value.
    for offer in [text_offer(), file_offer()] {
        let bytes = to_cbor(&offer).unwrap();
        assert_eq!(
            from_cbor::<ClipOffer>(&bytes).unwrap(),
            offer,
            "{:?}",
            offer.kind
        );
    }
}

#[test]
fn clip_offer_wire_form() {
    // Case: the CBOR map of a file offer and of a text offer.
    // Expected: keys id, kind, text, file_name, mime, size, hash, copied_at_ms, origin
    // (+ thumb when there is one); ids, hash and preview are byte strings; kind is lower case;
    // absent optional values are null except `thumb`, which is left out.
    let v: Value = from_cbor(&to_cbor(&file_offer()).unwrap()).unwrap();
    let m = map(&v);
    let keys: Vec<&str> = m.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        keys,
        [
            "id",
            "kind",
            "text",
            "file_name",
            "mime",
            "size",
            "hash",
            "copied_at_ms",
            "origin",
            "thumb"
        ]
    );
    assert_eq!(field(&m, "id"), Some(&Value::Bytes(vec![3; 16])));
    assert_eq!(field(&m, "kind"), Some(&Value::Text("image".into())));
    assert_eq!(field(&m, "text"), Some(&Value::Null));
    assert_eq!(
        field(&m, "file_name"),
        Some(&Value::Text("photo.jpg".into()))
    );
    assert_eq!(field(&m, "mime"), Some(&Value::Text("image/jpeg".into())));
    assert_eq!(field(&m, "size"), Some(&Value::from(4_000_000u64)));
    assert_eq!(field(&m, "hash"), Some(&Value::Bytes(vec![4; 32])));
    assert_eq!(
        field(&m, "copied_at_ms"),
        Some(&Value::from(1_700_000_000_500u64))
    );
    assert_eq!(field(&m, "origin"), Some(&Value::Bytes(vec![5; 16])));
    assert_eq!(
        field(&m, "thumb"),
        Some(&Value::Bytes(vec![0xff, 0xd8, 0xff]))
    );

    let v: Value = from_cbor(&to_cbor(&text_offer()).unwrap()).unwrap();
    let m = map(&v);
    assert_eq!(m.len(), 9);
    assert_eq!(field(&m, "thumb"), None);
    for k in ["file_name", "mime", "size", "hash"] {
        assert_eq!(field(&m, k), Some(&Value::Null), "{k}");
    }
    assert_eq!(
        field(&m, "text"),
        Some(&Value::Text("https://example.com/a".into()))
    );
}

#[test]
fn a_minimal_offer_from_another_build_decodes_with_defaults() {
    // Case: a CBOR map with only id, kind, copied_at_ms and origin, plus an unknown key.
    // Expected: decodes; text, file_name, mime, size, hash and thumb are None; the unknown key
    // is ignored.
    let v = Value::Map(vec![
        (Value::Text("id".into()), Value::Bytes(vec![7; 16])),
        (Value::Text("kind".into()), Value::Text("code".into())),
        (Value::Text("copied_at_ms".into()), Value::from(42u8)),
        (Value::Text("origin".into()), Value::Bytes(vec![8; 16])),
        (Value::Text("from_the_future".into()), Value::Bool(true)),
    ]);
    let got: ClipOffer = from_cbor(&to_cbor(&v).unwrap()).unwrap();
    assert_eq!(
        got,
        ClipOffer {
            id: RecordId([7; 16]),
            kind: FavoriteKind::Code,
            text: None,
            file_name: None,
            mime: None,
            size: None,
            hash: None,
            copied_at_ms: 42,
            origin: DeviceId([8; 16]),
            thumb: None,
        }
    );
}

#[test]
fn offers_missing_a_required_field_or_with_bad_values_are_rejected() {
    // Case: an offer map (a) without id, (b) without origin, (c) without copied_at_ms,
    // (d) with an unknown kind, (e) with a 15-byte id, (f) with a text thumb, (g) with a
    // 31-byte hash.
    // Expected: every one fails to decode.
    let base = || -> Vec<(Value, Value)> {
        let v: Value = from_cbor(&to_cbor(&file_offer()).unwrap()).unwrap();
        v.as_map().unwrap().clone()
    };
    let without = |k: &str| {
        let mut m = base();
        m.retain(|(kk, _)| kk.as_text() != Some(k));
        m
    };
    let with = |k: &str, val: Value| {
        let mut m = base();
        for (kk, v) in m.iter_mut() {
            if kk.as_text() == Some(k) {
                *v = val.clone();
            }
        }
        m
    };
    let rows = [
        ("no id", without("id")),
        ("no origin", without("origin")),
        ("no copied_at_ms", without("copied_at_ms")),
        ("unknown kind", with("kind", Value::Text("audio".into()))),
        ("short id", with("id", Value::Bytes(vec![1; 15]))),
        ("text thumb", with("thumb", Value::Text("jpeg".into()))),
        ("short hash", with("hash", Value::Bytes(vec![1; 31]))),
    ];
    for (label, m) in rows {
        let bytes = to_cbor(&Value::Map(m)).unwrap();
        assert!(from_cbor::<ClipOffer>(&bytes).is_err(), "{label}");
    }
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
struct Holder {
    #[serde(default, with = "opt_vec_bytes")]
    b: Option<Vec<u8>>,
}

#[test]
fn opt_vec_bytes_table() {
    // Case: Some(bytes), Some(empty), None through the helper.
    // Expected: a byte string, an empty byte string, and null on the wire; each decodes back
    // to the same value.
    let rows: [(Option<Vec<u8>>, Value); 3] = [
        (Some(vec![1, 2, 255]), Value::Bytes(vec![1, 2, 255])),
        (Some(vec![]), Value::Bytes(vec![])),
        (None, Value::Null),
    ];
    for (b, wire) in rows {
        let bytes = to_cbor(&Holder { b: b.clone() }).unwrap();
        let v: Value = from_cbor(&bytes).unwrap();
        assert_eq!(
            v,
            Value::Map(vec![(Value::Text("b".into()), wire.clone())]),
            "{b:?}"
        );
        assert_eq!(
            from_cbor::<Holder>(&bytes).unwrap(),
            Holder { b },
            "{wire:?}"
        );
    }
}

#[test]
fn opt_vec_bytes_reads_arrays_and_missing_fields_and_rejects_other_types() {
    // Case: decode {b: [1, 2, 3]} (an array of small integers), {} (no field), {b: "x"},
    // {b: 7}, {b: [300]}.
    // Expected: Some([1, 2, 3]) and None; the text, the integer and the out-of-range array
    // element are rejected.
    let enc = |m: Vec<(Value, Value)>| to_cbor(&Value::Map(m)).unwrap();
    let b = || Value::Text("b".into());
    let arr = Value::Array(vec![Value::from(1u8), Value::from(2u8), Value::from(3u8)]);
    assert_eq!(
        from_cbor::<Holder>(&enc(vec![(b(), arr)])).unwrap(),
        Holder {
            b: Some(vec![1, 2, 3])
        }
    );
    assert_eq!(
        from_cbor::<Holder>(&enc(vec![])).unwrap(),
        Holder { b: None }
    );
    for (label, bad) in [
        ("text", Value::Text("x".into())),
        ("integer", Value::from(7u8)),
        ("element over 255", Value::Array(vec![Value::from(300u16)])),
    ] {
        assert!(
            from_cbor::<Holder>(&enc(vec![(b(), bad)])).is_err(),
            "{label}"
        );
    }
}

/// A minimal in-memory clip store, as `lp-store` would implement it.
#[derive(Default)]
struct Clips(Mutex<Vec<ClipOffer>>);

impl ClipSource for Clips {
    fn clip_offers(&self) -> Result<Vec<ClipOffer>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn receive_clips(&self, _from: &DeviceId, offers: &[ClipOffer]) -> Result<usize> {
        let mut have = self.0.lock().unwrap();
        let mut new = 0;
        for o in offers {
            if !have.iter().any(|h| h.id == o.id) {
                have.push(o.clone());
                new += 1;
            }
        }
        Ok(new)
    }
    fn is_clip_file(&self, hash: &AssetHash) -> Result<bool> {
        Ok(self.0.lock().unwrap().iter().any(|o| o.hash == Some(*hash)))
    }
}

#[test]
fn clip_source_is_usable_as_a_shared_trait_object() {
    // Case: an implementation behind Arc<dyn ClipSource> sent to another thread; it receives
    // two offers, then the same two again.
    // Expected: 2 new, then 0; both are offered; the file offer's hash is a clip file, another
    // hash is not.
    let src: std::sync::Arc<dyn ClipSource> = std::sync::Arc::new(Clips::default());
    let s2 = src.clone();
    let from = DeviceId([9; 16]);
    let n = std::thread::spawn(move || s2.receive_clips(&from, &[text_offer(), file_offer()]))
        .join()
        .unwrap();
    assert_eq!(n, Ok(2));
    assert_eq!(
        src.receive_clips(&from, &[text_offer(), file_offer()]),
        Ok(0)
    );
    assert_eq!(src.clip_offers(), Ok(vec![text_offer(), file_offer()]));
    assert_eq!(src.is_clip_file(&AssetHash([4; 32])), Ok(true));
    assert_eq!(src.is_clip_file(&AssetHash([6; 32])), Ok(false));
}
