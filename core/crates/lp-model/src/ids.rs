//! Identifiers.

use crate::bytes::{de_array, from_hex, ser_array, to_hex};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

macro_rules! byte_id {
    ($(#[$m:meta])* $name:ident, $n:expr) => {
        $(#[$m])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(pub [u8; $n]);

        impl $name {
            pub fn to_hex(&self) -> String { to_hex(&self.0) }
            pub fn from_hex(s: &str) -> Option<Self> { from_hex::<$n>(s).map(Self) }
            pub fn as_bytes(&self) -> &[u8; $n] { &self.0 }
        }
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str(&self.to_hex()) }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), &self.to_hex()[..8])
            }
        }
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> { ser_array(&self.0, s) }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> { de_array(d).map(Self) }
        }
    };
}

byte_id!(
    /// A device, chosen at random at first launch.
    DeviceId,
    16
);
byte_id!(
    /// A favorite, collection, member entry or conflict. UUIDv7, so it sorts by creation time.
    RecordId,
    16
);
byte_id!(
    /// SHA-256 of a file's bytes. Files are stored and transferred by this hash.
    AssetHash,
    32
);
byte_id!(
    /// A 32-byte public key.
    Key32,
    32
);

impl DeviceId {
    pub fn random() -> Self {
        DeviceId(*uuid::Uuid::new_v4().as_bytes())
    }
}

impl RecordId {
    /// A new time-ordered id.
    pub fn new() -> Self {
        RecordId(*uuid::Uuid::now_v7().as_bytes())
    }
}
