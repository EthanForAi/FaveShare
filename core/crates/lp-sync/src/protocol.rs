//! Sync and transfer messages (see `docs/protocol-sync.md`).
//!
//! Every frame is one CBOR-encoded [`Envelope`]: `{ "v": version, "t": type, "m": payload }`
//! where `payload` is the CBOR encoding of the message body. Receivers ignore envelopes with
//! an unknown `t`, so newer peers can add message types without breaking older ones.
//! Unknown fields inside records survive because `lp-model` keeps them in `extra`.

use lp_model::bytes::{from_cbor, to_cbor, vec_bytes};
use lp_model::{
    AssetHash, ClipOffer, CoreError, DeviceId, MemberEntry, RecordId, RecordKind, Result,
    SyncRecord, VersionVector, MAX_FRAME_BYTES,
};
use serde::{de::DeserializeOwned, Deserialize, Serialize};

/// Capability flags this build announces in [`Hello`].
pub const CAPABILITIES: &[&str] = &["records", "assets", "reconcile", "idle"];

/// The outer frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// Protocol version the payload is encoded with.
    pub v: u32,
    /// Message type.
    pub t: String,
    /// CBOR payload.
    #[serde(with = "vec_bytes")]
    pub m: Vec<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    pub proto_min: u32,
    pub proto_max: u32,
    pub device: DeviceId,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

/// An entry of a full-reconciliation index.
pub type IndexEntry = (RecordKind, RecordId, VersionVector);

/// Every message of the sync protocol.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// First message in each direction: supported version range and capabilities.
    Hello(Hello),
    /// The sender's whole membership log.
    Members { entries: Vec<MemberEntry> },
    /// The sender's opaque group configuration, if it has one.
    GroupConfig { blob: Option<Vec<u8>> },
    /// Between one person's own devices: the person's shared group state (opaque to sync,
    /// design-shared-groups.md). Older peers skip it (unknown type).
    SharedState { blob: Option<Vec<u8>> },
    /// Whether the sender wants a full reconciliation (stale peer or lost cursor).
    SyncState { need_full: bool },
    /// Current state of records changed after the receiver's last ack. Ack with `last_seq`.
    Records {
        records: Vec<SyncRecord>,
        last_seq: u64,
        more: bool,
    },
    /// The receiver stored every record up to `seq` of the sender's change log.
    Ack { seq: u64 },
    /// Ask for the sender's [`Message::Index`].
    IndexRequest,
    /// All record ids with version vectors, split into frames (`more` on all but the last).
    Index {
        entries: Vec<IndexEntry>,
        more: bool,
    },
    /// Ask for the current state of these records (full reconciliation).
    RecordRequest { ids: Vec<(RecordKind, RecordId)> },
    /// Answer to a [`Message::RecordRequest`]; `done` on the last frame of the answer.
    RecordReply {
        records: Vec<SyncRecord>,
        done: bool,
    },
    /// Ask for a file from byte `offset`.
    AssetWant { hash: AssetHash, offset: u64 },
    /// File bytes at `offset`.
    AssetChunk {
        hash: AssetHash,
        offset: u64,
        data: Vec<u8>,
    },
    /// Flow control: the receiver has written everything before `offset`.
    AssetAck { hash: AssetHash, offset: u64 },
    /// All bytes of the file were sent.
    AssetDone { hash: AssetHash },
    /// The sender cannot provide this file.
    AssetUnavailable { hash: AssetHash },
    /// The receiver stopped this download (paused, no space, cancelled).
    AssetCancel { hash: AssetHash },
    /// The sender has nothing left to send or to ask for right now.
    Idle,
    /// Keep-alive.
    Ping,
    /// The sender is ending the session.
    Bye,
    /// Recent clipboard items (only between devices of the same person).
    Clips { clips: Vec<ClipOffer> },
}

#[derive(Serialize, Deserialize)]
struct ClipsP {
    clips: Vec<ClipOffer>,
}
#[derive(Serialize, Deserialize)]
struct MembersP {
    entries: Vec<MemberEntry>,
}
#[derive(Serialize, Deserialize)]
struct GroupConfigP {
    #[serde(default, with = "opt_bytes")]
    blob: Option<Vec<u8>>,
}
#[derive(Serialize, Deserialize)]
struct SyncStateP {
    need_full: bool,
}
#[derive(Serialize, Deserialize)]
struct RecordsP {
    records: Vec<SyncRecord>,
    last_seq: u64,
    more: bool,
}
#[derive(Serialize, Deserialize)]
struct AckP {
    seq: u64,
}
#[derive(Serialize, Deserialize)]
struct Empty {}
#[derive(Serialize, Deserialize)]
struct IndexP {
    entries: Vec<IndexEntry>,
    more: bool,
}
#[derive(Serialize, Deserialize)]
struct RecordRequestP {
    ids: Vec<(RecordKind, RecordId)>,
}
#[derive(Serialize, Deserialize)]
struct RecordReplyP {
    records: Vec<SyncRecord>,
    done: bool,
}
#[derive(Serialize, Deserialize)]
struct AssetOffsetP {
    hash: AssetHash,
    offset: u64,
}
#[derive(Serialize, Deserialize)]
struct AssetChunkP {
    hash: AssetHash,
    offset: u64,
    #[serde(with = "vec_bytes")]
    data: Vec<u8>,
}
#[derive(Serialize, Deserialize)]
struct AssetP {
    hash: AssetHash,
}

mod opt_bytes {
    use serde::{Deserialize, Deserializer, Serializer};
    pub fn serialize<S: Serializer>(v: &Option<Vec<u8>>, s: S) -> Result<S::Ok, S::Error> {
        match v {
            Some(b) => s.serialize_some(&Wrap(b)),
            None => s.serialize_none(),
        }
    }
    struct Wrap<'a>(&'a [u8]);
    impl serde::Serialize for Wrap<'_> {
        fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
            s.serialize_bytes(self.0)
        }
    }
    #[derive(Deserialize)]
    struct Owned(#[serde(with = "lp_model::bytes::vec_bytes")] Vec<u8>);
    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Vec<u8>>, D::Error> {
        Ok(Option::<Owned>::deserialize(d)?.map(|o| o.0))
    }
}

impl Message {
    /// Wire name of the message type.
    pub fn type_name(&self) -> &'static str {
        match self {
            Message::Hello(_) => "hello",
            Message::Members { .. } => "members",
            Message::GroupConfig { .. } => "group_config",
            Message::SharedState { .. } => "shared_state",
            Message::SyncState { .. } => "sync_state",
            Message::Records { .. } => "records",
            Message::Ack { .. } => "ack",
            Message::IndexRequest => "index_request",
            Message::Index { .. } => "index",
            Message::RecordRequest { .. } => "record_request",
            Message::RecordReply { .. } => "record_reply",
            Message::AssetWant { .. } => "asset_want",
            Message::AssetChunk { .. } => "asset_chunk",
            Message::AssetAck { .. } => "asset_ack",
            Message::AssetDone { .. } => "asset_done",
            Message::AssetUnavailable { .. } => "asset_unavailable",
            Message::AssetCancel { .. } => "asset_cancel",
            Message::Idle => "idle",
            Message::Ping => "ping",
            Message::Bye => "bye",
            Message::Clips { .. } => "clips",
        }
    }

    fn payload(&self) -> Result<Vec<u8>> {
        match self {
            Message::Hello(h) => to_cbor(h),
            Message::Members { entries } => to_cbor(&MembersP {
                entries: entries.clone(),
            }),
            Message::GroupConfig { blob } => to_cbor(&GroupConfigP { blob: blob.clone() }),
            Message::SharedState { blob } => to_cbor(&GroupConfigP { blob: blob.clone() }),
            Message::SyncState { need_full } => to_cbor(&SyncStateP {
                need_full: *need_full,
            }),
            Message::Records {
                records,
                last_seq,
                more,
            } => to_cbor(&RecordsP {
                records: records.clone(),
                last_seq: *last_seq,
                more: *more,
            }),
            Message::Ack { seq } => to_cbor(&AckP { seq: *seq }),
            Message::IndexRequest | Message::Idle | Message::Ping | Message::Bye => {
                to_cbor(&Empty {})
            }
            Message::Index { entries, more } => to_cbor(&IndexP {
                entries: entries.clone(),
                more: *more,
            }),
            Message::RecordRequest { ids } => to_cbor(&RecordRequestP { ids: ids.clone() }),
            Message::RecordReply { records, done } => to_cbor(&RecordReplyP {
                records: records.clone(),
                done: *done,
            }),
            Message::AssetWant { hash, offset } | Message::AssetAck { hash, offset } => {
                to_cbor(&AssetOffsetP {
                    hash: *hash,
                    offset: *offset,
                })
            }
            Message::AssetChunk { hash, offset, data } => to_cbor(&AssetChunkP {
                hash: *hash,
                offset: *offset,
                data: data.clone(),
            }),
            Message::AssetDone { hash }
            | Message::AssetUnavailable { hash }
            | Message::AssetCancel { hash } => to_cbor(&AssetP { hash: *hash }),
            Message::Clips { clips } => to_cbor(&ClipsP {
                clips: clips.clone(),
            }),
        }
    }

    /// Encode as one frame.
    pub fn encode(&self, version: u32) -> Result<Vec<u8>> {
        to_cbor(&Envelope {
            v: version,
            t: self.type_name().to_string(),
            m: self.payload()?,
        })
    }
}

fn p<T: DeserializeOwned>(b: &[u8]) -> Result<T> {
    from_cbor(b)
}

/// A decoded frame.
#[derive(Clone, Debug, PartialEq)]
pub enum Decoded {
    Msg {
        version: u32,
        msg: Message,
    },
    /// A message type this build does not know; ignore it.
    Unknown {
        version: u32,
        type_name: String,
    },
}

/// Decode one frame. Fails on frames larger than [`MAX_FRAME_BYTES`] or malformed CBOR.
pub fn decode(frame: &[u8]) -> Result<Decoded> {
    if frame.len() > MAX_FRAME_BYTES {
        return Err(CoreError::Protocol(format!(
            "frame too large: {} bytes",
            frame.len()
        )));
    }
    let env: Envelope = from_cbor(frame)?;
    let b = &env.m;
    let msg = match env.t.as_str() {
        "hello" => Message::Hello(p(b)?),
        "members" => Message::Members {
            entries: p::<MembersP>(b)?.entries,
        },
        "group_config" => Message::GroupConfig {
            blob: p::<GroupConfigP>(b)?.blob,
        },
        "shared_state" => Message::SharedState {
            blob: p::<GroupConfigP>(b)?.blob,
        },
        "sync_state" => Message::SyncState {
            need_full: p::<SyncStateP>(b)?.need_full,
        },
        "records" => {
            let r: RecordsP = p(b)?;
            Message::Records {
                records: r.records,
                last_seq: r.last_seq,
                more: r.more,
            }
        }
        "ack" => Message::Ack {
            seq: p::<AckP>(b)?.seq,
        },
        "index_request" => Message::IndexRequest,
        "index" => {
            let r: IndexP = p(b)?;
            Message::Index {
                entries: r.entries,
                more: r.more,
            }
        }
        "record_request" => Message::RecordRequest {
            ids: p::<RecordRequestP>(b)?.ids,
        },
        "record_reply" => {
            let r: RecordReplyP = p(b)?;
            Message::RecordReply {
                records: r.records,
                done: r.done,
            }
        }
        "asset_want" => {
            let r: AssetOffsetP = p(b)?;
            Message::AssetWant {
                hash: r.hash,
                offset: r.offset,
            }
        }
        "asset_ack" => {
            let r: AssetOffsetP = p(b)?;
            Message::AssetAck {
                hash: r.hash,
                offset: r.offset,
            }
        }
        "asset_chunk" => {
            let r: AssetChunkP = p(b)?;
            Message::AssetChunk {
                hash: r.hash,
                offset: r.offset,
                data: r.data,
            }
        }
        "asset_done" => Message::AssetDone {
            hash: p::<AssetP>(b)?.hash,
        },
        "asset_unavailable" => Message::AssetUnavailable {
            hash: p::<AssetP>(b)?.hash,
        },
        "asset_cancel" => Message::AssetCancel {
            hash: p::<AssetP>(b)?.hash,
        },
        "idle" => Message::Idle,
        "ping" => Message::Ping,
        "bye" => Message::Bye,
        "clips" => Message::Clips {
            clips: p::<ClipsP>(b)?.clips,
        },
        other => {
            return Ok(Decoded::Unknown {
                version: env.v,
                type_name: other.to_string(),
            })
        }
    };
    Ok(Decoded::Msg {
        version: env.v,
        msg,
    })
}

/// Pick the protocol version both sides speak: the highest version in the overlap of the
/// two ranges, or `None` if they do not overlap (TC41).
pub fn negotiate(our_min: u32, our_max: u32, peer_min: u32, peer_max: u32) -> Option<u32> {
    let lo = our_min.max(peer_min);
    let hi = our_max.min(peer_max);
    if lo <= hi && our_min <= our_max && peer_min <= peer_max {
        Some(hi)
    } else {
        None
    }
}

/// Encoded size of a message, for frame budgeting.
pub fn encoded_len(msg: &Message, version: u32) -> Result<usize> {
    Ok(msg.encode(version)?.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::{FavoriteKind, FavoriteRecord, Hlc};

    fn rt(m: Message) {
        let f = m.encode(1).unwrap();
        assert_eq!(decode(&f).unwrap(), Decoded::Msg { version: 1, msg: m });
    }

    // Case: every Message variant (Hello, Members, GroupConfig with/without blob, Records with an unknown extra field, ..., Bye) is encoded at version 1 and decoded.
    // Expected: each decodes to Decoded::Msg { version: 1, msg } equal to the original, including the favorite's unknown "from_the_future" field.
    #[test]
    fn every_message_round_trips() {
        let d = DeviceId([1; 16]);
        let h = AssetHash([2; 32]);
        let mut f = FavoriteRecord::new(
            RecordId([3; 16]),
            FavoriteKind::Text,
            d,
            Hlc::new(1, 0),
            "t".into(),
            Some("b".into()),
            None,
            None,
        );
        f.extra.insert(
            "from_the_future".into(),
            ciborium::Value::Text("kept".into()),
        );
        rt(Message::Hello(Hello {
            proto_min: 1,
            proto_max: 3,
            device: d,
            capabilities: vec!["records".into()],
        }));
        rt(Message::Members { entries: vec![] });
        rt(Message::GroupConfig {
            blob: Some(vec![1, 2, 3]),
        });
        rt(Message::GroupConfig { blob: None });
        rt(Message::SyncState { need_full: true });
        rt(Message::Records {
            records: vec![SyncRecord::Favorite(f)],
            last_seq: 7,
            more: true,
        });
        rt(Message::Ack { seq: 9 });
        rt(Message::IndexRequest);
        rt(Message::Index {
            entries: vec![(
                RecordKind::Favorite,
                RecordId([4; 16]),
                VersionVector::new(),
            )],
            more: false,
        });
        rt(Message::RecordRequest {
            ids: vec![(RecordKind::Collection, RecordId([5; 16]))],
        });
        rt(Message::RecordReply {
            records: vec![],
            done: true,
        });
        rt(Message::AssetWant {
            hash: h,
            offset: 10,
        });
        rt(Message::AssetChunk {
            hash: h,
            offset: 10,
            data: vec![9; 100],
        });
        rt(Message::AssetAck {
            hash: h,
            offset: 110,
        });
        rt(Message::AssetDone { hash: h });
        rt(Message::AssetUnavailable { hash: h });
        rt(Message::AssetCancel { hash: h });
        rt(Message::Idle);
        rt(Message::Ping);
        rt(Message::Bye);
    }

    // TC41: unknown message types are skipped, not errors.
    // Case: an envelope with version 2 and unknown type "hologram" is decoded.
    // Expected: Decoded::Unknown { version: 2, type_name: "hologram" }, not an error.
    #[test]
    fn unknown_type_is_ignored() {
        let env = Envelope {
            v: 2,
            t: "hologram".into(),
            m: vec![0xa0],
        };
        let f = to_cbor(&env).unwrap();
        assert_eq!(
            decode(&f).unwrap(),
            Decoded::Unknown {
                version: 2,
                type_name: "hologram".into()
            }
        );
    }

    // Case: an "ack" envelope whose payload has seq 4 plus an unknown field "shiny".
    // Expected: decodes to Decoded::Msg { version: 1, msg: Message::Ack { seq: 4 } }.
    #[test]
    fn unknown_payload_fields_are_tolerated() {
        #[derive(Serialize)]
        struct FutureAck {
            seq: u64,
            shiny: String,
        }
        let env = Envelope {
            v: 1,
            t: "ack".into(),
            m: to_cbor(&FutureAck {
                seq: 4,
                shiny: "x".into(),
            })
            .unwrap(),
        };
        let f = to_cbor(&env).unwrap();
        assert_eq!(
            decode(&f).unwrap(),
            Decoded::Msg {
                version: 1,
                msg: Message::Ack { seq: 4 }
            }
        );
    }

    // Case: decode bytes [ff 00 13] (not CBOR), a frame of exactly MAX_FRAME_BYTES zero bytes
    // (CBOR, but not an envelope) and one of MAX_FRAME_BYTES + 1 zero bytes.
    // Expected: the garbage and the at-limit frame give CoreError::Protocol with a decoder message
    // (not the size message); the oversize frame gives exactly
    // Protocol("frame too large: <MAX_FRAME_BYTES + 1> bytes").
    #[test]
    fn garbage_and_oversize_are_errors() {
        for frame in [vec![0xff, 0x00, 0x13], vec![0u8; MAX_FRAME_BYTES]] {
            match decode(&frame) {
                Err(CoreError::Protocol(m)) => {
                    assert!(!m.is_empty() && !m.starts_with("frame too large"), "{m}")
                }
                other => panic!("expected Protocol, got {other:?}"),
            }
        }
        assert_eq!(
            decode(&vec![0u8; MAX_FRAME_BYTES + 1]).unwrap_err(),
            CoreError::Protocol(format!("frame too large: {} bytes", MAX_FRAME_BYTES + 1))
        );
    }

    // Case: negotiate with ranges 1-1/1-1, 1-3/2-5, 2-5/1-3, 1-1/2-2, 3-4/1-2.
    // Expected: Some(1), Some(3), Some(3), None, None (highest common version, or None when ranges do not overlap).
    #[test]
    fn negotiation() {
        assert_eq!(negotiate(1, 1, 1, 1), Some(1));
        assert_eq!(negotiate(1, 3, 2, 5), Some(3));
        assert_eq!(negotiate(2, 5, 1, 3), Some(3));
        assert_eq!(negotiate(1, 1, 2, 2), None);
        assert_eq!(negotiate(3, 4, 1, 2), None);
    }
}
