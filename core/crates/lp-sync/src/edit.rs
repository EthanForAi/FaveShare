//! Local edits on records, stamped with a new dot so they merge correctly.
//!
//! Used by the tests and the testkit store; `lp-store` can use them too so that local edits
//! and merges agree on the record format. Every edit bumps the record's version vector.

use crate::merge::{normalize_favorite, side_of};
use lp_model::{
    AssetRef, CollectionRecord, ConflictCopy, ConflictField, ConflictValue, DeviceId,
    FavoriteRecord, Field, Hlc, RecordId,
};

/// Set the title.
pub fn set_title(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc, title: String) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.title = Field::new(title, dot, hlc);
    normalize_favorite(rec);
}

/// Set the body (text, URL or code).
pub fn set_body(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc, body: Option<String>) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.body = Field::new(body, dot, hlc);
    normalize_favorite(rec);
}

/// Replace the file.
pub fn set_asset(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc, asset: Option<AssetRef>) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.asset = Field::new(asset, dot, hlc);
    normalize_favorite(rec);
}

/// Set the notes.
pub fn set_notes(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc, notes: String) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.notes = Field::new(notes, dot, hlc);
}

/// Pin or unpin.
pub fn set_pinned(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc, pinned: bool) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.pinned = Field::new(pinned, dot, hlc);
}

/// Move to a collection (`None` = Unsorted).
pub fn set_collection(
    rec: &mut FavoriteRecord,
    device: DeviceId,
    hlc: Hlc,
    collection: Option<RecordId>,
) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.collection = Field::new(collection, dot, hlc);
}

/// Move to Recently Deleted.
pub fn delete(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.deleted = Field::new(Some(hlc), dot, hlc);
}

/// Restore from Recently Deleted.
pub fn restore(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.deleted = Field::new(None, dot, hlc);
}

/// Add a tag.
pub fn add_tag(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc, tag: &str) {
    let (dot, _) = rec.begin_edit(device, hlc);
    rec.tags.add(tag, dot);
}

/// Remove a tag (every add this replica has seen). Bumps the version vector so the change
/// is visible to the sync engine.
pub fn remove_tag(rec: &mut FavoriteRecord, device: DeviceId, hlc: Hlc, tag: &str) {
    let _ = rec.begin_edit(device, hlc);
    rec.tags.remove(tag);
}

/// Resolve a conflict by writing the chosen side as a new value (a write that has seen both
/// sides, so the conflict disappears on every device). `keep_b == false` keeps side `a`.
pub fn resolve_conflict(
    rec: &mut FavoriteRecord,
    device: DeviceId,
    hlc: Hlc,
    c: &ConflictCopy,
    keep_b: bool,
) {
    let side = if keep_b { &c.b } else { &c.a };
    match (c.field, &side.value) {
        (ConflictField::Title, ConflictValue::Text(t)) => {
            set_title(rec, device, hlc, t.clone().unwrap_or_default())
        }
        (ConflictField::Body, ConflictValue::Text(t)) => set_body(rec, device, hlc, t.clone()),
        (ConflictField::Asset, ConflictValue::Asset(a)) => set_asset(rec, device, hlc, a.clone()),
        // Mismatched value kind: rewrite the current value, which also clears the conflict.
        (f, _) => {
            let cur = side_of(rec, f);
            match (f, cur.value) {
                (ConflictField::Title, ConflictValue::Text(t)) => {
                    set_title(rec, device, hlc, t.unwrap_or_default())
                }
                (ConflictField::Body, ConflictValue::Text(t)) => set_body(rec, device, hlc, t),
                (_, ConflictValue::Asset(a)) => set_asset(rec, device, hlc, a),
                (_, ConflictValue::Text(t)) => set_body(rec, device, hlc, t),
            }
        }
    }
}

/// Share with the whole team or make private to one person (teams).
pub fn set_visibility(
    rec: &mut FavoriteRecord,
    device: DeviceId,
    hlc: Hlc,
    visibility: lp_model::Visibility,
) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.visibility = Some(Field::new(visibility, dot, hlc));
}

/// Collection counterpart of [`set_visibility`].
pub fn set_collection_visibility(
    rec: &mut CollectionRecord,
    device: DeviceId,
    hlc: Hlc,
    visibility: lp_model::Visibility,
) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.visibility = Some(Field::new(visibility, dot, hlc));
}

/// Rename a collection.
pub fn rename_collection(rec: &mut CollectionRecord, device: DeviceId, hlc: Hlc, name: String) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.name = Field::new(name, dot, hlc);
}

/// Move a collection under another one (`None` = top level).
pub fn move_collection(
    rec: &mut CollectionRecord,
    device: DeviceId,
    hlc: Hlc,
    parent: Option<RecordId>,
) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.parent = Field::new(parent, dot, hlc);
}

/// Delete a collection.
pub fn delete_collection(rec: &mut CollectionRecord, device: DeviceId, hlc: Hlc) {
    let (dot, hlc) = rec.begin_edit(device, hlc);
    rec.deleted = Field::new(Some(hlc), dot, hlc);
}
