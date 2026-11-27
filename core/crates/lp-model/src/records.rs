//! Synced records.
//!
//! Every synced record carries a [`VersionVector`] and every mutable field carries the
//! [`Dot`] and [`Hlc`] of the write that set it. Merge rules live in `lp-sync::merge`.
//! Unknown fields from newer app versions are kept in `extra` and written back untouched.

use crate::clock::Hlc;
use crate::ids::{AssetHash, DeviceId, Key32, RecordId};
use crate::people::Visibility;
use crate::vv::{Dot, VersionVector};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Fields this build does not know, preserved for forward compatibility.
pub type Extra = BTreeMap<String, ciborium::Value>;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FavoriteKind {
    Text,
    Link,
    Image,
    Video,
    File,
    Code,
}

impl FavoriteKind {
    pub fn as_str(self) -> &'static str {
        match self {
            FavoriteKind::Text => "text",
            FavoriteKind::Link => "link",
            FavoriteKind::Image => "image",
            FavoriteKind::Video => "video",
            FavoriteKind::File => "file",
            FavoriteKind::Code => "code",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "text" => FavoriteKind::Text,
            "link" => FavoriteKind::Link,
            "image" => FavoriteKind::Image,
            "video" => FavoriteKind::Video,
            "file" => FavoriteKind::File,
            "code" => FavoriteKind::Code,
            _ => return None,
        })
    }
    /// Whether the content lives in `body` rather than a file.
    pub fn is_textual(self) -> bool {
        matches!(
            self,
            FavoriteKind::Text | FavoriteKind::Link | FavoriteKind::Code
        )
    }
}

/// A field value together with the write that set it.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Field<T> {
    pub value: T,
    pub dot: Dot,
    pub hlc: Hlc,
}

impl<T> Field<T> {
    pub fn new(value: T, dot: Dot, hlc: Hlc) -> Self {
        Field { value, dot, hlc }
    }
    /// Last-writer-wins order: later HLC wins, device id breaks ties.
    pub fn lww_newer_than(&self, other: &Field<T>) -> bool {
        (self.hlc, self.dot.device) > (other.hlc, other.dot.device)
    }
}

/// A reference to a stored file.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct AssetRef {
    pub hash: AssetHash,
    pub size: u64,
    pub mime: String,
    /// Original file name, shown to the user and used for drag-out and sharing.
    pub filename: String,
    /// Small JPEG preview (also an asset), if one was made. Only the device that imported the
    /// file makes its thumbnail, so two devices never write the `asset` field concurrently
    /// just for a preview.
    pub thumb: Option<AssetHash>,
    /// Extra display info such as "2:14" or "2400×1200".
    #[serde(default)]
    pub info: Option<String>,
    /// Size in bytes of `thumb`. `None` for records written before this field existed; such
    /// thumbnails are not downloaded (the size is needed to bound the transfer).
    #[serde(default)]
    pub thumb_size: Option<u64>,
}

/// Observed-remove set of tags: a tag is present if any of its add-dots is not removed.
/// A concurrent add and remove therefore keeps the tag ("add wins").
#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
#[serde(transparent)]
pub struct TagSet(pub BTreeMap<String, TagState>);

#[derive(Clone, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub struct TagState {
    pub adds: BTreeSet<Dot>,
    pub removes: BTreeSet<Dot>,
}

impl TagSet {
    pub fn contains(&self, tag: &str) -> bool {
        self.0
            .get(tag)
            .map(|s| s.adds.iter().any(|d| !s.removes.contains(d)))
            .unwrap_or(false)
    }
    pub fn tags(&self) -> Vec<String> {
        self.0
            .keys()
            .filter(|t| self.contains(t))
            .cloned()
            .collect()
    }
    pub fn add(&mut self, tag: &str, dot: Dot) {
        self.0.entry(tag.to_string()).or_default().adds.insert(dot);
    }
    /// Remove every add of `tag` this replica has seen.
    pub fn remove(&mut self, tag: &str) {
        if let Some(s) = self.0.get_mut(tag) {
            let adds: Vec<Dot> = s.adds.iter().copied().collect();
            s.removes.extend(adds);
        }
    }
    pub fn merge(&mut self, other: &TagSet) {
        for (t, s) in &other.0 {
            let e = self.0.entry(t.clone()).or_default();
            e.adds.extend(s.adds.iter().copied());
            e.removes.extend(s.removes.iter().copied());
        }
    }
}

/// A favorite. Lives in `library.sqlite` and syncs to every group member.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct FavoriteRecord {
    pub id: RecordId,
    pub kind: FavoriteKind,
    pub origin_device: DeviceId,
    pub created: Hlc,
    pub title: Field<String>,
    /// Text, URL or code for textual kinds; `None` for files.
    pub body: Field<Option<String>>,
    /// The file for non-textual kinds.
    pub asset: Field<Option<AssetRef>>,
    pub collection: Field<Option<RecordId>>,
    pub pinned: Field<bool>,
    pub notes: Field<String>,
    /// `Some(t)`: moved to Recently Deleted at `t`; purge after `t + TRASH_RETENTION_MS`.
    pub deleted: Field<Option<Hlc>>,
    /// Purged: content fields are cleared and only this tombstone remains.
    #[serde(default)]
    pub purged: bool,
    pub tags: TagSet,
    pub vv: VersionVector,
    /// Who may see it. `None`: private to the creator's person and never shared (see
    /// [`crate::people`]). Last writer wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Field<Visibility>>,
    /// A withdrawn copy: the record became private to another person, so only its id,
    /// version vector, dots and visibility are kept (content cleared, never shown).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

impl FavoriteRecord {
    /// A new favorite written by `device` at `hlc`. Every field gets the same first dot.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: RecordId,
        kind: FavoriteKind,
        device: DeviceId,
        hlc: Hlc,
        title: String,
        body: Option<String>,
        asset: Option<AssetRef>,
        collection: Option<RecordId>,
    ) -> Self {
        let mut vv = VersionVector::new();
        let dot = vv.next_dot(device);
        FavoriteRecord {
            id,
            kind,
            origin_device: device,
            created: hlc,
            title: Field::new(title, dot, hlc),
            body: Field::new(body, dot, hlc),
            asset: Field::new(asset, dot, hlc),
            collection: Field::new(collection, dot, hlc),
            pinned: Field::new(false, dot, hlc),
            notes: Field::new(String::new(), dot, hlc),
            deleted: Field::new(None, dot, hlc),
            purged: false,
            tags: TagSet::default(),
            vv,
            visibility: None,
            hidden: false,
            extra: Extra::new(),
        }
    }

    /// Start a local edit: returns the dot and hlc to stamp on the changed field(s).
    pub fn begin_edit(&mut self, device: DeviceId, hlc: Hlc) -> (Dot, Hlc) {
        (self.vv.next_dot(device), hlc)
    }

    pub fn is_live(&self) -> bool {
        self.deleted.value.is_none() && !self.purged && !self.hidden
    }
    pub fn in_trash(&self) -> bool {
        self.deleted.value.is_some() && !self.purged && !self.hidden
    }
    /// Assets this record keeps alive (file and thumbnail).
    pub fn asset_hashes(&self) -> Vec<AssetHash> {
        let mut v = Vec::new();
        if let Some(a) = &self.asset.value {
            v.push(a.hash);
            if let Some(t) = a.thumb {
                v.push(t);
            }
        }
        v
    }
}

/// A collection (folder). Collections nest through `parent`.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct CollectionRecord {
    pub id: RecordId,
    pub name: Field<String>,
    pub parent: Field<Option<RecordId>>,
    pub sort_key: Field<String>,
    /// Index into the app's palette of collection colours.
    pub color: Field<u8>,
    pub deleted: Field<Option<Hlc>>,
    pub vv: VersionVector,
    /// Who may see it (see [`FavoriteRecord::visibility`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visibility: Option<Field<Visibility>>,
    /// A withdrawn copy (see [`FavoriteRecord::hidden`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    #[serde(flatten)]
    pub extra: Extra,
}

impl CollectionRecord {
    pub fn new(
        id: RecordId,
        device: DeviceId,
        hlc: Hlc,
        name: String,
        parent: Option<RecordId>,
        color: u8,
    ) -> Self {
        let mut vv = VersionVector::new();
        let dot = vv.next_dot(device);
        CollectionRecord {
            id,
            name: Field::new(name, dot, hlc),
            parent: Field::new(parent, dot, hlc),
            sort_key: Field::new(String::new(), dot, hlc),
            color: Field::new(color, dot, hlc),
            deleted: Field::new(None, dot, hlc),
            vv,
            visibility: None,
            hidden: false,
            extra: Extra::new(),
        }
    }
    pub fn begin_edit(&mut self, device: DeviceId, hlc: Hlc) -> (Dot, Hlc) {
        (self.vv.next_dot(device), hlc)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RecordKind {
    Favorite,
    Collection,
}

/// Anything the sync engine exchanges as record state.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(tag = "t", content = "r", rename_all = "lowercase")]
#[allow(clippy::large_enum_variant)] // records are moved, not stored in bulk; boxing would churn every crate
pub enum SyncRecord {
    Favorite(FavoriteRecord),
    Collection(CollectionRecord),
}

impl SyncRecord {
    pub fn kind(&self) -> RecordKind {
        match self {
            SyncRecord::Favorite(_) => RecordKind::Favorite,
            SyncRecord::Collection(_) => RecordKind::Collection,
        }
    }
    pub fn id(&self) -> RecordId {
        match self {
            SyncRecord::Favorite(f) => f.id,
            SyncRecord::Collection(c) => c.id,
        }
    }
    pub fn vv(&self) -> &VersionVector {
        match self {
            SyncRecord::Favorite(f) => &f.vv,
            SyncRecord::Collection(c) => &c.vv,
        }
    }
    /// The explicit visibility field, if set.
    pub fn visibility_field(&self) -> Option<&Field<Visibility>> {
        match self {
            SyncRecord::Favorite(f) => f.visibility.as_ref(),
            SyncRecord::Collection(c) => c.visibility.as_ref(),
        }
    }
    /// Whether this is a withdrawn copy without content.
    pub fn is_hidden(&self) -> bool {
        match self {
            SyncRecord::Favorite(f) => f.hidden,
            SyncRecord::Collection(c) => c.hidden,
        }
    }
}

/// Which field two devices edited at the same time.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConflictField {
    Title,
    Body,
    Asset,
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ConflictValue {
    Text(Option<String>),
    Asset(Option<AssetRef>),
}

#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ConflictSide {
    pub value: ConflictValue,
    pub dot: Dot,
    pub hlc: Hlc,
}

/// Two concurrent versions of one field of a favorite. The record's live value is the
/// last-writer-wins side (so every device shows the same thing); both sides are kept
/// until the user chooses. Conflicts are derived locally on every device that merges the
/// concurrent writes, and disappear once a newer write covers both dots.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct ConflictCopy {
    pub favorite_id: RecordId,
    pub field: ConflictField,
    pub a: ConflictSide,
    pub b: ConflictSide,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceKind {
    Mac,
    Iphone,
    Ipad,
    Windows,
    Android,
    Other,
}

/// One operation in the group's membership log.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MemberOp {
    /// `device` joined. `sign_pub` is its Ed25519 identity key, `dh_pub` its X25519 static key.
    /// `person`: whose device it is (see [`crate::people`]); `None` = the author's person.
    Add {
        device: DeviceId,
        name: String,
        kind: DeviceKind,
        sign_pub: Key32,
        dh_pub: Key32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        person: Option<DeviceId>,
    },
    Remove {
        device: DeviceId,
    },
    Rename {
        device: DeviceId,
        name: String,
    },
    /// The group password changed; joining now requires `epoch`'s password.
    PasswordChanged {
        epoch: u32,
    },
    /// A person's display name. Valid only when written by one of that person's devices.
    PersonName {
        person: DeviceId,
        name: String,
    },
}

/// A signed membership log entry. `sig` is the author's Ed25519 signature over
/// `MemberEntry::signing_bytes`. Verification lives in `lp-crypto`.
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct MemberEntry {
    pub id: RecordId,
    pub op: MemberOp,
    pub author: DeviceId,
    pub hlc: Hlc,
    #[serde(with = "crate::bytes::vec_bytes")]
    pub sig: Vec<u8>,
}

impl MemberEntry {
    /// Canonical bytes covered by the signature.
    pub fn signing_bytes(id: &RecordId, op: &MemberOp, author: &DeviceId, hlc: Hlc) -> Vec<u8> {
        let mut out = b"localpocket-member-v1".to_vec();
        out.extend_from_slice(&crate::bytes::to_cbor(&(id, op, author, hlc)).expect("cbor"));
        out
    }
}

/// A group member as the apps see it, derived from the membership log.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Member {
    pub device: DeviceId,
    pub name: String,
    pub kind: DeviceKind,
    pub sign_pub: Key32,
    pub dh_pub: Key32,
    pub removed: bool,
    /// The person this device belongs to (see [`crate::people`]).
    pub person: DeviceId,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytes::{from_cbor, to_cbor};

    // Case: a favorite with an extra "future_field" = 42 is CBOR-encoded and decoded as a SyncRecord.
    // Expected: the decoded record equals the original, extra field included.
    #[test]
    fn favorite_round_trip_keeps_unknown_fields() {
        let d = DeviceId([7; 16]);
        let mut f = FavoriteRecord::new(
            RecordId::new(),
            FavoriteKind::Text,
            d,
            Hlc::new(1, 0),
            "t".into(),
            Some("b".into()),
            None,
            None,
        );
        f.extra
            .insert("future_field".into(), ciborium::Value::Integer(42.into()));
        let bytes = to_cbor(&SyncRecord::Favorite(f.clone())).unwrap();
        let back: SyncRecord = from_cbor(&bytes).unwrap();
        assert_eq!(back, SyncRecord::Favorite(f));
    }

    // Case: tag "sales" is removed on one copy while the other concurrently re-adds it with a new dot; merge.
    // Expected: the merged set still contains "sales".
    #[test]
    fn tags_add_wins() {
        let a = Dot {
            device: DeviceId([1; 16]),
            counter: 1,
        };
        let b = Dot {
            device: DeviceId([2; 16]),
            counter: 1,
        };
        let mut x = TagSet::default();
        x.add("sales", a);
        let mut y = x.clone();
        y.remove("sales");
        x.add("sales", b); // concurrent re-add
        y.merge(&x);
        assert!(y.contains("sales"));
    }
}
