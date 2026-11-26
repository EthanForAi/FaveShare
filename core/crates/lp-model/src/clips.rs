//! Clipboard sharing between one person's own devices (never with teammates).
//!
//! A device offers what was copied recently: text, links and code inline (they land in the
//! other devices' History), images and files by name, size and SHA-256 only. A file moves only
//! when the user taps it on the receiving device, through the normal file transfer, and the
//! received copy is deleted a while later (30 minutes by default); the original on the source
//! device is never touched.

use crate::error::Result;
use crate::ids::{AssetHash, DeviceId, RecordId};
use crate::records::FavoriteKind;
use serde::{Deserialize, Serialize};

/// Text clips are offered for this long after they were copied.
pub const CLIP_TEXT_OFFER_MS: u64 = 24 * 60 * 60 * 1000;
/// Default time a received file stays (and a file can be tapped) after copying / downloading.
pub const CLIP_FILE_TTL_MS: u64 = 30 * 60 * 1000;
/// Longest text offered (longer copies stay on the device they were made on).
pub const CLIP_MAX_TEXT_BYTES: usize = 256 * 1024;
/// Largest preview image sent with an image or file offer (a small JPEG made by the app).
pub const CLIP_THUMB_MAX_BYTES: usize = 24 * 1024;

/// One clipboard item another of our devices may take.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipOffer {
    /// The clip's id on the device it was copied on (the same on every device).
    pub id: RecordId,
    pub kind: FavoriteKind,
    /// Text, URL or code (textual kinds).
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    /// SHA-256 of the file or image bytes (files and images): what a tap downloads.
    #[serde(default)]
    pub hash: Option<AssetHash>,
    pub copied_at_ms: u64,
    /// The device it was copied on.
    pub origin: DeviceId,
    /// A small preview (JPEG) of an image, video or document, so it shows before a download.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "crate::bytes::opt_vec_bytes"
    )]
    pub thumb: Option<Vec<u8>>,
}

/// Clipboard storage the sync engine talks to. Implemented by `lp-store`.
pub trait ClipSource: Send + Sync + 'static {
    /// What this device can offer now (its own recent clips and ones it received).
    fn clip_offers(&self) -> Result<Vec<ClipOffer>>;
    /// Store clips offered by `from`, one of our own devices. Returns how many were new.
    fn receive_clips(&self, from: &DeviceId, offers: &[ClipOffer]) -> Result<usize>;
    /// Whether this file is a clipboard file here (served to our own devices only).
    fn is_clip_file(&self, hash: &AssetHash) -> Result<bool>;
}
