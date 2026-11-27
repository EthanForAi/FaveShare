//! Message codec case matrix for `lp_sync::protocol` (`docs/protocol-sync.md` §1, §3, §5).
//!
//! Pins the wire names, the envelope shape, the round trip of every message with boundary
//! values, and what happens with unknown, truncated, oversized or malformed input.

use ciborium::Value;
use lp_model::bytes::{from_cbor, to_cbor};
use lp_model::ids::Key32;
use lp_model::{
    AssetHash, ClipOffer, CollectionRecord, CoreError, DeviceId, DeviceKind, FavoriteKind, FavoriteRecord,
    Hlc, MemberEntry, MemberOp, RecordId, RecordKind, SyncRecord, VersionVector, Visibility,
    MAX_FRAME_BYTES,
};
use lp_sync::protocol::{decode, encoded_len, Decoded, Envelope, Hello, CAPABILITIES};
use lp_sync::{edit, negotiate, Message};

fn dev(n: u8) -> DeviceId {
    DeviceId([n; 16])
}
fn rid(n: u8) -> RecordId {
    RecordId([n; 16])
}
fn hash(n: u8) -> AssetHash {
    AssetHash([n; 32])
}

fn favorite() -> FavoriteRecord {
    let mut f = FavoriteRecord::new(
        rid(3),
        FavoriteKind::Link,
        dev(1),
        Hlc::new(1_767_225_600_000, 7),
        "标题 🎉 title".into(),
        Some("https://example.com/a?b=c".into()),
        None,
        Some(rid(4)),
    );
    edit::add_tag(&mut f, dev(2), Hlc::new(1_767_225_600_001, 0), "work");
    edit::set_visibility(&mut f, dev(2), Hlc::new(1_767_225_600_002, 0), Visibility::Team);
    f.extra
        .insert("from_the_future".into(), Value::Text("kept".into()));
    f
}

fn collection() -> CollectionRecord {
    let mut c = CollectionRecord::new(rid(5), dev(1), Hlc::new(9, 0), "Work".into(), Some(rid(6)), 3);
    c.extra.insert("future".into(), Value::Integer(7.into()));
    c
}

fn member(n: u8, op: MemberOp) -> MemberEntry {
    MemberEntry {
        id: rid(n),
        op,
        author: dev(1),
        hlc: Hlc::new(n as u64, 0),
        sig: vec![n; 64],
    }
}

fn all_member_ops() -> Vec<MemberEntry> {
    vec![
        member(
            1,
            MemberOp::Add {
                device: dev(1),
                name: "Mac".into(),
                kind: DeviceKind::Mac,
                sign_pub: Key32([1; 32]),
                dh_pub: Key32([2; 32]),
                person: None,
            },
        ),
        member(
            2,
            MemberOp::Add {
                device: dev(2),
                name: "iPhone".into(),
                kind: DeviceKind::Iphone,
                sign_pub: Key32([3; 32]),
                dh_pub: Key32([4; 32]),
                person: Some(dev(2)),
            },
        ),
        member(3, MemberOp::Remove { device: dev(2) }),
        member(
            4,
            MemberOp::Rename {
                device: dev(1),
                name: "Büro-Mac".into(),
            },
        ),
        member(5, MemberOp::PasswordChanged { epoch: u32::MAX }),
        member(
            6,
            MemberOp::PersonName {
                person: dev(1),
                name: "Anna".into(),
            },
        ),
    ]
}

fn text_offer() -> ClipOffer {
    ClipOffer {
        id: rid(7),
        kind: FavoriteKind::Text,
        text: Some("复制 copied 🎉".into()),
        file_name: None,
        mime: None,
        size: Some(17),
        hash: None,
        copied_at_ms: 1_767_225_600_000,
        origin: dev(1),
        thumb: None,
    }
}

fn file_offer() -> ClipOffer {
    ClipOffer {
        id: rid(8),
        kind: FavoriteKind::Image,
        text: None,
        file_name: Some("photo.png".into()),
        mime: Some("image/png".into()),
        size: Some(u64::MAX),
        hash: Some(hash(9)),
        copied_at_ms: u64::MAX,
        origin: dev(2),
        thumb: Some(vec![0xff, 0xd8, 0xff]),
    }
}

/// One instance of every message variant, with its wire name.
fn every_message() -> Vec<(&'static str, Message)> {
    let mut vv = VersionVector::new();
    vv.next_dot(dev(1));
    vv.next_dot(dev(2));
    vec![
        (
            "hello",
            Message::Hello(Hello {
                proto_min: 1,
                proto_max: 2,
                device: dev(1),
                capabilities: CAPABILITIES.iter().map(|s| s.to_string()).collect(),
            }),
        ),
        (
            "members",
            Message::Members {
                entries: all_member_ops(),
            },
        ),
        (
            "group_config",
            Message::GroupConfig {
                blob: Some(vec![0, 1, 2, 255]),
            },
        ),
        ("sync_state", Message::SyncState { need_full: true }),
        (
            "records",
            Message::Records {
                records: vec![
                    SyncRecord::Favorite(favorite()),
                    SyncRecord::Collection(collection()),
                ],
                last_seq: u64::MAX,
                more: true,
            },
        ),
        ("ack", Message::Ack { seq: u64::MAX }),
        ("index_request", Message::IndexRequest),
        (
            "index",
            Message::Index {
                entries: vec![
                    (RecordKind::Favorite, rid(4), vv.clone()),
                    (RecordKind::Collection, rid(5), VersionVector::new()),
                ],
                more: true,
            },
        ),
        (
            "record_request",
            Message::RecordRequest {
                ids: vec![
                    (RecordKind::Collection, rid(5)),
                    (RecordKind::Favorite, rid(6)),
                ],
            },
        ),
        (
            "record_reply",
            Message::RecordReply {
                records: vec![SyncRecord::Favorite(favorite())],
                done: false,
            },
        ),
        (
            "asset_want",
            Message::AssetWant {
                hash: hash(2),
                offset: u64::MAX,
            },
        ),
        (
            "asset_chunk",
            Message::AssetChunk {
                hash: hash(2),
                offset: 10,
                data: vec![9; 100],
            },
        ),
        (
            "asset_ack",
            Message::AssetAck {
                hash: hash(2),
                offset: 110,
            },
        ),
        ("asset_done", Message::AssetDone { hash: hash(2) }),
        ("asset_unavailable", Message::AssetUnavailable { hash: hash(2) }),
        ("asset_cancel", Message::AssetCancel { hash: hash(2) }),
        ("idle", Message::Idle),
        (
            "clips",
            Message::Clips {
                clips: vec![text_offer(), file_offer()],
            },
        ),
        ("ping", Message::Ping),
        ("bye", Message::Bye),
    ]
}

fn map_get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    v.as_map()?
        .iter()
        .find(|(k, _)| k.as_text() == Some(key))
        .map(|(_, v)| v)
}

fn envelope(t: &str, v: u32, body: &impl serde::Serialize) -> Vec<u8> {
    to_cbor(&Envelope {
        v,
        t: t.into(),
        m: to_cbor(body).unwrap(),
    })
    .unwrap()
}

fn is_protocol_error<T: std::fmt::Debug>(r: &lp_model::Result<T>) -> bool {
    matches!(r, Err(CoreError::Protocol(_)))
}

// ---------- round trips ----------

#[test]
fn there_are_twenty_message_types_with_the_documented_names() {
    // Case: one instance of every Message variant.
    // Expected: 20 variants (release-1.0 added `clips`); `type_name()` is exactly the wire
    //           name of docs/protocol-sync.md §3.
    let all = every_message();
    assert_eq!(all.len(), 20);
    for (name, msg) in &all {
        assert_eq!(msg.type_name(), *name);
    }
    let mut names: Vec<_> = all.iter().map(|(n, _)| *n).collect();
    names.sort();
    names.dedup();
    assert_eq!(names.len(), 20, "wire names are unique");
}

#[test]
fn every_message_round_trips_at_every_version() {
    for (name, msg) in every_message() {
        for version in [0u32, 1, 2, 3, u32::MAX] {
            // Case: encode the message at `version`, decode the frame.
            // Expected: exactly the same message and the same version come back.
            let frame = msg.encode(version).unwrap();
            assert_eq!(
                decode(&frame).unwrap(),
                Decoded::Msg {
                    version,
                    msg: msg.clone()
                },
                "{name} v{version}"
            );
        }
    }
}

#[test]
fn boundary_values_round_trip() {
    let rows: Vec<(&str, Message)> = vec![
        // Case: hello with an empty capability list and the widest version range.
        (
            "hello, no capabilities",
            Message::Hello(Hello {
                proto_min: 0,
                proto_max: u32::MAX,
                device: DeviceId([0; 16]),
                capabilities: vec![],
            }),
        ),
        // Case: empty membership log.
        ("members, empty", Message::Members { entries: vec![] }),
        // Case: group configuration absent, empty, and 64 KiB.
        ("group_config, none", Message::GroupConfig { blob: None }),
        ("group_config, empty blob", Message::GroupConfig { blob: Some(vec![]) }),
        (
            "group_config, 64 KiB",
            Message::GroupConfig {
                blob: Some(vec![0xab; 65_536]),
            },
        ),
        ("sync_state false", Message::SyncState { need_full: false }),
        // Case: an empty catch-up batch (first batch of a session with nothing to send).
        (
            "records, empty",
            Message::Records {
                records: vec![],
                last_seq: 0,
                more: false,
            },
        ),
        ("ack 0", Message::Ack { seq: 0 }),
        // Case: empty index (empty library) and empty request / reply.
        (
            "index, empty",
            Message::Index {
                entries: vec![],
                more: false,
            },
        ),
        ("record_request, empty", Message::RecordRequest { ids: vec![] }),
        // Case: an empty clips batch, and an offer with every optional field absent.
        ("clips, empty", Message::Clips { clips: vec![] }),
        (
            "clips, bare offer",
            Message::Clips {
                clips: vec![ClipOffer {
                    id: RecordId([0; 16]),
                    kind: FavoriteKind::File,
                    text: None,
                    file_name: None,
                    mime: None,
                    size: None,
                    hash: None,
                    copied_at_ms: 0,
                    origin: DeviceId([0; 16]),
                    thumb: None,
                }],
            },
        ),
        // Case: an offer with an empty text and an empty (but present) preview.
        (
            "clips, empty text and preview",
            Message::Clips {
                clips: vec![ClipOffer {
                    text: Some(String::new()),
                    thumb: Some(vec![]),
                    ..text_offer()
                }],
            },
        ),
        (
            "record_reply, empty done",
            Message::RecordReply {
                records: vec![],
                done: true,
            },
        ),
        // Case: file messages at offset 0 and with an empty chunk.
        (
            "asset_want 0",
            Message::AssetWant {
                hash: AssetHash([0; 32]),
                offset: 0,
            },
        ),
        (
            "asset_chunk, empty data",
            Message::AssetChunk {
                hash: hash(1),
                offset: 0,
                data: vec![],
            },
        ),
        (
            "asset_ack max",
            Message::AssetAck {
                hash: AssetHash([0xff; 32]),
                offset: u64::MAX,
            },
        ),
    ];
    for (label, msg) in rows {
        // Expected: every one decodes back to exactly the same message.
        let frame = msg.encode(2).unwrap();
        assert_eq!(
            decode(&frame).unwrap(),
            Decoded::Msg {
                version: 2,
                msg: msg.clone()
            },
            "{label}"
        );
    }
}

#[test]
fn encoded_len_is_the_frame_length() {
    for (name, msg) in every_message() {
        // Case: encoded_len vs. the actual frame.
        // Expected: equal.
        assert_eq!(
            encoded_len(&msg, 2).unwrap(),
            msg.encode(2).unwrap().len(),
            "{name}"
        );
    }
}

// ---------- wire shape ----------

#[test]
fn envelope_is_a_map_with_v_t_and_m_bytes() {
    for (name, msg) in every_message() {
        // Case: the raw CBOR of an encoded frame.
        // Expected: a map with exactly the keys v (uint 2), t (the wire name) and m (a byte
        //           string holding a CBOR map).
        let frame = msg.encode(2).unwrap();
        let v: Value = from_cbor(&frame).unwrap();
        assert_eq!(v.as_map().map(Vec::len), Some(3), "{name}");
        assert_eq!(map_get(&v, "v"), Some(&Value::Integer(2.into())), "{name}");
        assert_eq!(map_get(&v, "t"), Some(&Value::Text(name.into())), "{name}");
        let m = map_get(&v, "m")
            .and_then(Value::as_bytes)
            .unwrap_or_else(|| panic!("{name}: m is not a byte string"));
        let body: Value = from_cbor(m).unwrap();
        assert!(body.is_map(), "{name}: body is a map");
    }
}

#[test]
fn bodies_use_the_documented_field_names_and_types() {
    let body = |msg: &Message| -> Value {
        let v: Value = from_cbor(&msg.encode(2).unwrap()).unwrap();
        from_cbor(map_get(&v, "m").and_then(Value::as_bytes).unwrap()).unwrap()
    };
    // Case: hello.
    // Expected: proto_min, proto_max uints; device a 16-byte string; capabilities
    //       an array of text.
    let b = body(&every_message()[0].1);
    assert_eq!(map_get(&b, "proto_min"), Some(&Value::Integer(1.into())));
    assert_eq!(map_get(&b, "proto_max"), Some(&Value::Integer(2.into())));
    assert_eq!(map_get(&b, "device"), Some(&Value::Bytes(vec![1; 16])));
    assert_eq!(
        map_get(&b, "capabilities"),
        Some(&Value::Array(
            ["records", "assets", "reconcile", "idle"]
                .iter()
                .map(|s| Value::Text(s.to_string()))
                .collect()
        ))
    );

    // Case: group_config without a blob.
    // Expected: blob = null.
    let b = body(&Message::GroupConfig { blob: None });
    assert_eq!(map_get(&b, "blob"), Some(&Value::Null));
    // Case: group_config with a blob.
    // Expected: a byte string.
    let b = body(&Message::GroupConfig {
        blob: Some(vec![1, 2]),
    });
    assert_eq!(map_get(&b, "blob"), Some(&Value::Bytes(vec![1, 2])));

    // Case: records.
    // Expected: each record is {"t": "favorite"|"collection", "r": {...}}.
    let b = body(&Message::Records {
        records: vec![
            SyncRecord::Favorite(favorite()),
            SyncRecord::Collection(collection()),
        ],
        last_seq: 7,
        more: false,
    });
    let recs = map_get(&b, "records").and_then(Value::as_array).unwrap();
    assert_eq!(map_get(&recs[0], "t"), Some(&Value::Text("favorite".into())));
    assert_eq!(map_get(&recs[1], "t"), Some(&Value::Text("collection".into())));
    let r0 = map_get(&recs[0], "r").unwrap();
    assert_eq!(map_get(r0, "id"), Some(&Value::Bytes(vec![3; 16])));
    assert_eq!(
        map_get(r0, "from_the_future"),
        Some(&Value::Text("kept".into())),
        "unknown record fields are flattened back into the record"
    );
    assert_eq!(map_get(&b, "last_seq"), Some(&Value::Integer(7.into())));
    assert_eq!(map_get(&b, "more"), Some(&Value::Bool(false)));

    // Case: index.
    // Expected: entries are arrays [kind text, id bytes16, vv map device→counter].
    let b = body(&Message::Index {
        entries: vec![(RecordKind::Favorite, rid(4), {
            let mut vv = VersionVector::new();
            vv.next_dot(dev(1));
            vv
        })],
        more: false,
    });
    let e = &map_get(&b, "entries").and_then(Value::as_array).unwrap()[0];
    assert_eq!(
        e,
        &Value::Array(vec![
            Value::Text("favorite".into()),
            Value::Bytes(vec![4; 16]),
            Value::Map(vec![(Value::Bytes(vec![1; 16]), Value::Integer(1.into()))]),
        ])
    );

    // Case: record_request.
    // Expected: ids are arrays [kind, id].
    let b = body(&Message::RecordRequest {
        ids: vec![(RecordKind::Collection, rid(5))],
    });
    assert_eq!(
        map_get(&b, "ids"),
        Some(&Value::Array(vec![Value::Array(vec![
            Value::Text("collection".into()),
            Value::Bytes(vec![5; 16]),
        ])]))
    );

    // Case: asset_chunk.
    // Expected: hash a 32-byte string, offset uint, data a byte string.
    let b = body(&Message::AssetChunk {
        hash: hash(2),
        offset: 10,
        data: vec![9, 9],
    });
    assert_eq!(map_get(&b, "hash"), Some(&Value::Bytes(vec![2; 32])));
    assert_eq!(map_get(&b, "offset"), Some(&Value::Integer(10.into())));
    assert_eq!(map_get(&b, "data"), Some(&Value::Bytes(vec![9, 9])));

    // Case: idle, ping, bye, index_request.
    // Expected: an empty map body.
    for m in [
        Message::Idle,
        Message::Ping,
        Message::Bye,
        Message::IndexRequest,
    ] {
        assert_eq!(body(&m), Value::Map(vec![]), "{}", m.type_name());
    }
}

#[test]
fn capabilities_of_this_build() {
    // Case: the capability list announced in hello.
    // Expected: exactly records, assets, reconcile, idle (docs/protocol-sync.md §3).
    assert_eq!(CAPABILITIES, &["records", "assets", "reconcile", "idle"]);
}

// ---------- forward compatibility ----------

#[test]
fn unknown_message_types_are_reported_as_unknown() {
    let rows: [(&str, &str, Vec<u8>); 6] = [
        // Case: a type from a newer version with a map payload.
        ("new type", "hologram", vec![0xa0]),
        // Case: a new type whose payload is not even CBOR.
        // Expected: still just unknown.
        ("new type, garbage payload", "hologram", vec![0xff, 0xff]),
        // Case: empty payload.
        ("new type, empty payload", "x", vec![]),
        // Case: the empty type name.
        ("empty name", "", vec![0xa0]),
        // Case: a known name in another case: names are case-sensitive.
        ("wrong case", "Hello", vec![0xa0]),
        // Case: a known name with a trailing space.
        ("trailing space", "ack ", vec![0xa0]),
    ];
    for (label, t, m) in rows {
        // Expected: Decoded::Unknown with the version and the type name as sent; no error.
        let frame = to_cbor(&Envelope {
            v: 7,
            t: t.into(),
            m,
        })
        .unwrap();
        assert_eq!(
            decode(&frame).unwrap(),
            Decoded::Unknown {
                version: 7,
                type_name: t.into()
            },
            "{label}"
        );
    }
}

#[test]
fn unknown_envelope_keys_and_body_fields_are_ignored() {
    #[derive(serde::Serialize)]
    struct FutureEnvelope {
        v: u32,
        t: String,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        m: Vec<u8>,
        trace: String,
    }
    #[derive(serde::Serialize)]
    struct FutureHello {
        proto_min: u32,
        proto_max: u32,
        device: DeviceId,
        capabilities: Vec<String>,
        region: String,
    }
    #[derive(serde::Serialize)]
    struct FutureWant {
        hash: AssetHash,
        offset: u64,
        priority: u8,
    }
    // Case: an envelope with an extra key "trace" around a hello with an extra field "region".
    // Expected: decoded as the plain hello.
    let frame = to_cbor(&FutureEnvelope {
        v: 3,
        t: "hello".into(),
        m: to_cbor(&FutureHello {
            proto_min: 1,
            proto_max: 3,
            device: dev(1),
            capabilities: vec!["records".into(), "teleport".into()],
            region: "eu".into(),
        })
        .unwrap(),
        trace: "abc".into(),
    })
    .unwrap();
    assert_eq!(
        decode(&frame).unwrap(),
        Decoded::Msg {
            version: 3,
            msg: Message::Hello(Hello {
                proto_min: 1,
                proto_max: 3,
                device: dev(1),
                capabilities: vec!["records".into(), "teleport".into()],
            })
        }
    );
    // Case: asset_want with an extra field "priority".
    // Expected: decoded without it.
    let frame = envelope(
        "asset_want",
        2,
        &FutureWant {
            hash: hash(1),
            offset: 5,
            priority: 9,
        },
    );
    assert_eq!(
        decode(&frame).unwrap(),
        Decoded::Msg {
            version: 2,
            msg: Message::AssetWant {
                hash: hash(1),
                offset: 5
            }
        }
    );
}

#[test]
fn optional_body_fields_have_defaults() {
    #[derive(serde::Serialize)]
    struct OldHello {
        proto_min: u32,
        proto_max: u32,
        device: DeviceId,
    }
    #[derive(serde::Serialize)]
    struct Nothing {}
    // Case: hello without `capabilities`.
    // Expected: an empty capability list.
    let frame = envelope(
        "hello",
        1,
        &OldHello {
            proto_min: 1,
            proto_max: 1,
            device: dev(4),
        },
    );
    assert_eq!(
        decode(&frame).unwrap(),
        Decoded::Msg {
            version: 1,
            msg: Message::Hello(Hello {
                proto_min: 1,
                proto_max: 1,
                device: dev(4),
                capabilities: vec![],
            })
        }
    );
    // Case: group_config whose body has no `blob` key at all.
    // Expected: blob = None.
    let frame = envelope("group_config", 1, &Nothing {});
    assert_eq!(
        decode(&frame).unwrap(),
        Decoded::Msg {
            version: 1,
            msg: Message::GroupConfig { blob: None }
        }
    );
}

#[test]
fn bodyless_messages_ignore_their_payload() {
    for t in ["idle", "ping", "bye", "index_request"] {
        // Case: a message without body fields whose payload is not valid CBOR.
        // Expected: (characterization) decoded normally; the payload is not read.
        let frame = to_cbor(&Envelope {
            v: 2,
            t: t.into(),
            m: vec![0xff, 0x01],
        })
        .unwrap();
        match decode(&frame).unwrap() {
            Decoded::Msg { version: 2, msg } => assert_eq!(msg.type_name(), t),
            other => panic!("{t}: {other:?}"),
        }
    }
}

#[test]
fn version_field_is_reported_not_judged() {
    // Case: a known message type inside an envelope that claims version 0 or 4,000,000,000.
    // Expected: decode returns the message with that version (the session, not the codec,
    //           negotiates versions).
    for v in [0u32, 4_000_000_000] {
        let frame = Message::Ack { seq: 4 }.encode(v).unwrap();
        assert_eq!(
            decode(&frame).unwrap(),
            Decoded::Msg {
                version: v,
                msg: Message::Ack { seq: 4 }
            }
        );
    }
}

// ---------- malformed input ----------

#[test]
fn every_truncation_of_every_message_is_a_protocol_error() {
    for (name, msg) in every_message() {
        let frame = msg.encode(2).unwrap();
        for cut in 0..frame.len() {
            // Case: the first `cut` bytes of a valid frame (0 = empty frame).
            // Expected: CoreError::Protocol, never a panic or a wrong message.
            let r = decode(&frame[..cut]);
            assert!(
                is_protocol_error(&r),
                "{name} cut at {cut}/{}: {r:?}",
                frame.len()
            );
        }
    }
}

#[test]
fn garbage_frames_are_protocol_errors() {
    #[derive(serde::Serialize)]
    struct NoType {
        v: u32,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        m: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct NoBody {
        v: u32,
        t: String,
    }
    #[derive(serde::Serialize)]
    struct NoVersion {
        t: String,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        m: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct TextVersion {
        v: String,
        t: String,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        m: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct IntType {
        v: u32,
        t: u32,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        m: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct BigVersion {
        v: u64,
        t: String,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        m: Vec<u8>,
    }
    let rows: Vec<(&str, Vec<u8>)> = vec![
        // Case: an empty frame.
        ("empty", vec![]),
        // Case: bytes that are not CBOR (a lone "break" code).
        ("break code", vec![0xff, 0x00, 0x13]),
        // Case: valid CBOR that is not a map: an integer, text, an array, null.
        ("integer", to_cbor(&7u32).unwrap()),
        ("text", to_cbor(&"hello").unwrap()),
        ("array", to_cbor(&vec![1u8, 2, 3]).unwrap()),
        ("null", to_cbor(&Option::<u8>::None).unwrap()),
        // Case: an empty map (no v, t, m).
        ("empty map", vec![0xa0]),
        // Case: a map without one of the three keys.
        ("no t", to_cbor(&NoType { v: 1, m: vec![0xa0] }).unwrap()),
        ("no m", to_cbor(&NoBody { v: 1, t: "ack".into() }).unwrap()),
        ("no v", to_cbor(&NoVersion { t: "ack".into(), m: vec![0xa0] }).unwrap()),
        // Case: keys of the wrong type.
        (
            "v is text",
            to_cbor(&TextVersion { v: "1".into(), t: "ack".into(), m: vec![0xa0] }).unwrap(),
        ),
        ("t is a number", to_cbor(&IntType { v: 1, t: 5, m: vec![0xa0] }).unwrap()),
        // Case: a version that does not fit in u32.
        (
            "v overflows u32",
            to_cbor(&BigVersion { v: u32::MAX as u64 + 1, t: "ack".into(), m: vec![0xa0] }).unwrap(),
        ),
        // Case: 64 bytes of 0x00 … 0x3f.
        ("counting bytes", (0u8..64).collect()),
    ];
    for (label, frame) in rows {
        // Expected: CoreError::Protocol for every one.
        let r = decode(&frame);
        assert!(is_protocol_error(&r), "{label}: {r:?}");
    }
}

#[test]
fn known_type_with_malformed_body_is_a_protocol_error() {
    #[derive(serde::Serialize)]
    struct Nothing {}
    #[derive(serde::Serialize)]
    struct TextSeq {
        seq: String,
    }
    #[derive(serde::Serialize)]
    struct NegativeSeq {
        seq: i64,
    }
    #[derive(serde::Serialize)]
    struct ShortHash {
        #[serde(with = "lp_model::bytes::vec_bytes")]
        hash: Vec<u8>,
        offset: u64,
    }
    #[derive(serde::Serialize)]
    struct ShortDevice {
        proto_min: u32,
        proto_max: u32,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        device: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct BadKind {
        ids: Vec<(String, RecordId)>,
    }
    #[derive(serde::Serialize)]
    struct BadRecords {
        records: Vec<u32>,
        last_seq: u64,
        more: bool,
    }
    let rows: Vec<(&str, Vec<u8>)> = vec![
        // Case: required fields missing.
        ("hello {}", envelope("hello", 1, &Nothing {})),
        ("members {}", envelope("members", 1, &Nothing {})),
        ("sync_state {}", envelope("sync_state", 1, &Nothing {})),
        ("records {}", envelope("records", 1, &Nothing {})),
        ("ack {}", envelope("ack", 1, &Nothing {})),
        ("index {}", envelope("index", 1, &Nothing {})),
        ("record_request {}", envelope("record_request", 1, &Nothing {})),
        ("record_reply {}", envelope("record_reply", 1, &Nothing {})),
        ("asset_want {}", envelope("asset_want", 1, &Nothing {})),
        ("asset_chunk {}", envelope("asset_chunk", 1, &Nothing {})),
        ("asset_ack {}", envelope("asset_ack", 1, &Nothing {})),
        ("asset_done {}", envelope("asset_done", 1, &Nothing {})),
        ("asset_unavailable {}", envelope("asset_unavailable", 1, &Nothing {})),
        ("asset_cancel {}", envelope("asset_cancel", 1, &Nothing {})),
        // Case: fields of the wrong type or size.
        ("ack seq text", envelope("ack", 1, &TextSeq { seq: "4".into() })),
        ("ack seq negative", envelope("ack", 1, &NegativeSeq { seq: -1 })),
        (
            "asset_want 31-byte hash",
            envelope("asset_want", 1, &ShortHash { hash: vec![1; 31], offset: 0 }),
        ),
        (
            "asset_want 33-byte hash",
            envelope("asset_want", 1, &ShortHash { hash: vec![1; 33], offset: 0 }),
        ),
        (
            "hello 15-byte device",
            envelope("hello", 1, &ShortDevice { proto_min: 1, proto_max: 1, device: vec![1; 15] }),
        ),
        (
            "record_request unknown kind",
            envelope("record_request", 1, &BadKind { ids: vec![("note".into(), rid(1))] }),
        ),
        (
            "records of numbers",
            envelope("records", 1, &BadRecords { records: vec![1, 2], last_seq: 1, more: false }),
        ),
        // Case: the body is not CBOR at all.
        (
            "ack garbage body",
            to_cbor(&Envelope { v: 1, t: "ack".into(), m: vec![0xff] }).unwrap(),
        ),
        ("ack empty body", to_cbor(&Envelope { v: 1, t: "ack".into(), m: vec![] }).unwrap()),
    ];
    for (label, frame) in rows {
        // Expected: CoreError::Protocol for every one.
        let r = decode(&frame);
        assert!(is_protocol_error(&r), "{label}: {r:?}");
    }
}

#[test]
fn record_with_unknown_kind_tag_is_a_protocol_error() {
    // Case: a `records` batch whose record says {"t": "note", "r": {...}} (a record type this
    //       build does not know).
    // Expected: CoreError::Protocol (there is no "unknown record" variant to skip to).
    #[derive(serde::Serialize)]
    struct Rec {
        t: String,
        r: FavoriteRecord,
    }
    #[derive(serde::Serialize)]
    struct Body {
        records: Vec<Rec>,
        last_seq: u64,
        more: bool,
    }
    let frame = envelope(
        "records",
        2,
        &Body {
            records: vec![Rec {
                t: "note".into(),
                r: favorite(),
            }],
            last_seq: 1,
            more: false,
        },
    );
    assert!(is_protocol_error(&decode(&frame)));
}

#[test]
fn bytes_after_a_complete_frame_are_ignored() {
    // Case: (characterization) a valid ack frame followed by 3 stray bytes.
    // Expected: the ack decodes; the stray bytes are not read (one frame = one CBOR item).
    let mut frame = Message::Ack { seq: 4 }.encode(2).unwrap();
    frame.extend_from_slice(&[0xde, 0xad, 0xff]);
    assert_eq!(
        decode(&frame).unwrap(),
        Decoded::Msg {
            version: 2,
            msg: Message::Ack { seq: 4 }
        }
    );
}

// ---------- limits ----------

fn chunk_frame_of(len: usize) -> Vec<u8> {
    Message::AssetChunk {
        hash: hash(1),
        offset: 0,
        data: vec![0x5a; len],
    }
    .encode(2)
    .unwrap()
}

#[test]
fn frame_size_limit_is_inclusive() {
    // Case: an asset_chunk frame of exactly MAX_FRAME_BYTES (2 MiB).
    // Expected: decodes; the chunk data is intact.
    let overhead = chunk_frame_of(1_500_000).len() - 1_500_000;
    let data_len = MAX_FRAME_BYTES - overhead;
    let frame = chunk_frame_of(data_len);
    assert_eq!(frame.len(), MAX_FRAME_BYTES);
    match decode(&frame).unwrap() {
        Decoded::Msg {
            msg: Message::AssetChunk { data, .. },
            ..
        } => assert_eq!(data.len(), data_len),
        other => panic!("{other:?}"),
    }

    // Case: the same frame with one more data byte (2 MiB + 1).
    // Expected: Protocol("frame too large: 2097153 bytes").
    let frame = chunk_frame_of(data_len + 1);
    assert_eq!(frame.len(), MAX_FRAME_BYTES + 1);
    assert_eq!(
        decode(&frame),
        Err(CoreError::Protocol("frame too large: 2097153 bytes".into()))
    );
}

#[test]
fn oversized_frame_is_rejected_before_parsing() {
    // Case: 2 MiB + 1 zero bytes (would otherwise parse as the CBOR integer 0).
    // Expected: Protocol("frame too large: 2097153 bytes").
    assert_eq!(
        decode(&vec![0u8; MAX_FRAME_BYTES + 1]),
        Err(CoreError::Protocol("frame too large: 2097153 bytes".into()))
    );
}

#[test]
fn documented_batch_sizes_fit_in_one_frame() {
    // Case: a full index frame (8,192 entries, each with a 3-device version vector).
    // Expected: it encodes to less than 2 MiB and round-trips.
    let mut vv = VersionVector::new();
    for d in 1..=3 {
        vv.next_dot(dev(d));
    }
    let index = Message::Index {
        entries: (0..8_192u32)
            .map(|i| {
                let mut id = [0u8; 16];
                id[..4].copy_from_slice(&i.to_be_bytes());
                (RecordKind::Favorite, RecordId(id), vv.clone())
            })
            .collect(),
        more: true,
    };
    let frame = index.encode(2).unwrap();
    assert!(frame.len() < MAX_FRAME_BYTES, "index frame {} bytes", frame.len());
    assert_eq!(decode(&frame).unwrap(), Decoded::Msg { version: 2, msg: index });

    // Case: the largest record_request a peer may send (16,384 ids).
    // Expected: it encodes to less than 2 MiB and round-trips.
    let req = Message::RecordRequest {
        ids: (0..16_384u32)
            .map(|i| {
                let mut id = [0u8; 16];
                id[..4].copy_from_slice(&i.to_be_bytes());
                (RecordKind::Collection, RecordId(id))
            })
            .collect(),
    };
    let frame = req.encode(2).unwrap();
    assert!(frame.len() < MAX_FRAME_BYTES, "request frame {} bytes", frame.len());
    assert_eq!(decode(&frame).unwrap(), Decoded::Msg { version: 2, msg: req });

    // Case: one default file chunk (1 MiB of data).
    // Expected: the frame is 1 MiB plus less than 100 bytes of overhead.
    let frame = chunk_frame_of(lp_model::CHUNK_BYTES);
    assert!(frame.len() < lp_model::CHUNK_BYTES + 100);
}

// ---------- version negotiation ----------

#[test]
fn negotiate_matrix() {
    // (our_min, our_max, peer_min, peer_max, expected)
    let rows: [(u32, u32, u32, u32, Option<u32>); 16] = [
        // Case: identical single versions.
        // Expected: that version.
        (1, 1, 1, 1, Some(1)),
        (2, 2, 2, 2, Some(2)),
        // Case: this build (1..=2) with an old peer (1..=1).
        // Expected: 1.
        (1, 2, 1, 1, Some(1)),
        // Case: this build with a newer peer (1..=3 or 2..=5).
        // Expected: 2.
        (1, 2, 1, 3, Some(2)),
        (1, 2, 2, 5, Some(2)),
        // Case: ranges touching in one point.
        // Expected: that point.
        (1, 2, 2, 9, Some(2)),
        (3, 9, 1, 3, Some(3)),
        // Case: one range inside the other.
        // Expected: the inner maximum.
        (1, 10, 4, 6, Some(6)),
        (4, 6, 1, 10, Some(6)),
        // Case: disjoint ranges (peer older, peer newer).
        // Expected: None.
        (2, 3, 1, 1, None),
        (1, 2, 3, 4, None),
        // Case: an inverted range on either side.
        // Expected: None.
        (3, 1, 1, 3, None),
        (1, 3, 3, 1, None),
        (2, 1, 2, 1, None),
        // Case: version 0 and the maximum u32.
        // Expected: handled like any other number.
        (0, 0, 0, 5, Some(0)),
        (1, u32::MAX, u32::MAX, u32::MAX, Some(u32::MAX)),
    ];
    for (a, b, c, d, expected) in rows {
        assert_eq!(negotiate(a, b, c, d), expected, "ours {a}..={b}, peer {c}..={d}");
        assert_eq!(negotiate(c, d, a, b), expected, "symmetric: ours {c}..={d}, peer {a}..={b}");
    }
}

#[test]
fn this_build_speaks_versions_one_and_two() {
    // Case: the build's own range against itself and against a version-1-only device.
    // Expected: 2 with itself, 1 with the old device (docs/protocol-sync.md §2.1).
    let (min, max) = (lp_model::MIN_PROTOCOL_VERSION, lp_model::PROTOCOL_VERSION);
    assert_eq!((min, max), (1, 2));
    assert_eq!(negotiate(min, max, min, max), Some(2));
    assert_eq!(negotiate(min, max, 1, 1), Some(1));
    assert_eq!(lp_model::TEAM_PROTOCOL_VERSION, 2);
}

// ---------- clips (release-1.0) ----------

#[test]
fn clips_body_uses_the_documented_field_names_and_types() {
    let body = |msg: &Message| -> Value {
        let v: Value = from_cbor(&msg.encode(2).unwrap()).unwrap();
        from_cbor(map_get(&v, "m").and_then(Value::as_bytes).unwrap()).unwrap()
    };
    // Case: clips with one text offer (no preview) and one image offer (with preview).
    // Expected: body {clips: [..]}; the text offer is a map with id (16 bytes), kind "text",
    //           text, file_name null, mime null, size 17, hash null, copied_at_ms, origin
    //           (16 bytes) and NO thumb key; the image offer has hash (32 bytes) and thumb as
    //           a byte string.
    let b = body(&Message::Clips {
        clips: vec![text_offer(), file_offer()],
    });
    assert_eq!(b.as_map().map(Vec::len), Some(1));
    let clips = map_get(&b, "clips").and_then(Value::as_array).unwrap();
    assert_eq!(clips.len(), 2);
    let t = &clips[0];
    assert_eq!(map_get(t, "id"), Some(&Value::Bytes(vec![7; 16])));
    assert_eq!(map_get(t, "kind"), Some(&Value::Text("text".into())));
    assert_eq!(map_get(t, "text"), Some(&Value::Text("复制 copied 🎉".into())));
    assert_eq!(map_get(t, "file_name"), Some(&Value::Null));
    assert_eq!(map_get(t, "mime"), Some(&Value::Null));
    assert_eq!(map_get(t, "size"), Some(&Value::Integer(17.into())));
    assert_eq!(map_get(t, "hash"), Some(&Value::Null));
    assert_eq!(
        map_get(t, "copied_at_ms"),
        Some(&Value::Integer(1_767_225_600_000u64.into()))
    );
    assert_eq!(map_get(t, "origin"), Some(&Value::Bytes(vec![1; 16])));
    assert_eq!(map_get(t, "thumb"), None, "absent preview is not written");
    let f = &clips[1];
    assert_eq!(map_get(f, "kind"), Some(&Value::Text("image".into())));
    assert_eq!(map_get(f, "hash"), Some(&Value::Bytes(vec![9; 32])));
    assert_eq!(map_get(f, "file_name"), Some(&Value::Text("photo.png".into())));
    assert_eq!(map_get(f, "thumb"), Some(&Value::Bytes(vec![0xff, 0xd8, 0xff])));
}

#[test]
fn clip_offers_from_an_older_build_decode_with_defaults_and_extra_fields_are_ignored() {
    #[derive(serde::Serialize)]
    struct MinimalOffer {
        id: RecordId,
        kind: String,
        copied_at_ms: u64,
        origin: DeviceId,
        future: String,
    }
    #[derive(serde::Serialize)]
    struct Body {
        clips: Vec<MinimalOffer>,
        later: u8,
    }
    // Case: a clips body with an extra key, holding an offer with only id, kind,
    //       copied_at_ms and origin plus an unknown field.
    // Expected: decoded; text, file_name, mime, size, hash and thumb are None.
    let frame = envelope(
        "clips",
        2,
        &Body {
            clips: vec![MinimalOffer {
                id: rid(1),
                kind: "link".into(),
                copied_at_ms: 5,
                origin: dev(3),
                future: "x".into(),
            }],
            later: 1,
        },
    );
    assert_eq!(
        decode(&frame).unwrap(),
        Decoded::Msg {
            version: 2,
            msg: Message::Clips {
                clips: vec![ClipOffer {
                    id: rid(1),
                    kind: FavoriteKind::Link,
                    text: None,
                    file_name: None,
                    mime: None,
                    size: None,
                    hash: None,
                    copied_at_ms: 5,
                    origin: dev(3),
                    thumb: None,
                }]
            }
        }
    );
}

#[test]
fn malformed_clips_bodies_are_protocol_errors() {
    #[derive(serde::Serialize)]
    struct Nothing {}
    #[derive(serde::Serialize)]
    struct NotAList {
        clips: u32,
    }
    #[derive(serde::Serialize)]
    struct NoOrigin {
        id: RecordId,
        kind: String,
        copied_at_ms: u64,
    }
    #[derive(serde::Serialize)]
    struct NoTime {
        id: RecordId,
        kind: String,
        origin: DeviceId,
    }
    #[derive(serde::Serialize)]
    struct Offer {
        id: RecordId,
        kind: String,
        copied_at_ms: i64,
        origin: DeviceId,
    }
    #[derive(serde::Serialize)]
    struct ShortHashOffer {
        id: RecordId,
        kind: String,
        copied_at_ms: u64,
        origin: DeviceId,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        hash: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct ShortOrigin {
        id: RecordId,
        kind: String,
        copied_at_ms: u64,
        #[serde(with = "lp_model::bytes::vec_bytes")]
        origin: Vec<u8>,
    }
    #[derive(serde::Serialize)]
    struct Body<T> {
        clips: Vec<T>,
    }
    let ok = |kind: &str, t: i64| Offer {
        id: rid(1),
        kind: kind.into(),
        copied_at_ms: t,
        origin: dev(1),
    };
    let rows: Vec<(&str, Vec<u8>)> = vec![
        // Case: no `clips` key.
        ("clips {}", envelope("clips", 2, &Nothing {})),
        // Case: `clips` is not an array.
        ("clips: 5", envelope("clips", 2, &NotAList { clips: 5 })),
        // Case: an offer without origin / without copied_at_ms.
        (
            "no origin",
            envelope("clips", 2, &Body { clips: vec![NoOrigin { id: rid(1), kind: "text".into(), copied_at_ms: 1 }] }),
        ),
        (
            "no copied_at_ms",
            envelope("clips", 2, &Body { clips: vec![NoTime { id: rid(1), kind: "text".into(), origin: dev(1) }] }),
        ),
        // Case: an unknown kind, a negative time.
        ("kind note", envelope("clips", 2, &Body { clips: vec![ok("note", 1)] })),
        ("negative time", envelope("clips", 2, &Body { clips: vec![ok("text", -1)] })),
        // Case: a 31-byte hash, a 15-byte origin.
        (
            "31-byte hash",
            envelope(
                "clips",
                2,
                &Body {
                    clips: vec![ShortHashOffer {
                        id: rid(1),
                        kind: "image".into(),
                        copied_at_ms: 1,
                        origin: dev(1),
                        hash: vec![1; 31],
                    }],
                },
            ),
        ),
        (
            "15-byte origin",
            envelope(
                "clips",
                2,
                &Body { clips: vec![ShortOrigin { id: rid(1), kind: "text".into(), copied_at_ms: 1, origin: vec![1; 15] }] },
            ),
        ),
        // Case: the body is not CBOR.
        ("garbage", to_cbor(&Envelope { v: 2, t: "clips".into(), m: vec![0xff] }).unwrap()),
    ];
    for (label, frame) in rows {
        // Expected: CoreError::Protocol for every one.
        let r = decode(&frame);
        assert!(is_protocol_error(&r), "{label}: {r:?}");
    }
}
