//! Probable duplicates after a first merge (architecture §6.5, SYNC-08, TC42).
//!
//! Records merge by id, so two libraries that both hold "the same" item end up with two
//! favorites. This module only lists them for the user; it never merges anything.

use lp_model::{AssetHash, FavoriteKind, FavoriteRecord, RecordId};
use std::collections::BTreeMap;

/// Why favorites look like duplicates.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DuplicateReason {
    /// Same file content.
    SameFile(AssetHash),
    /// Same text, link or code after normalization.
    SameText,
}

/// A set of favorites that are probably the same item, oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DuplicateGroup {
    pub reason: DuplicateReason,
    pub ids: Vec<RecordId>,
}

/// Normalize text for comparison: trim, collapse whitespace, lower-case; links also lose a
/// trailing `/`.
pub fn normalize_text(kind: FavoriteKind, s: &str) -> String {
    let mut out = s
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    if kind == FavoriteKind::Link {
        while out.ends_with('/') {
            out.pop();
        }
    }
    out
}

/// Groups of live favorites that share a file or (normalized) text. Deterministic order.
pub fn find_duplicates(favorites: &[FavoriteRecord]) -> Vec<DuplicateGroup> {
    let mut by_file: BTreeMap<AssetHash, Vec<&FavoriteRecord>> = BTreeMap::new();
    let mut by_text: BTreeMap<(&'static str, String), Vec<&FavoriteRecord>> = BTreeMap::new();
    for f in favorites.iter().filter(|f| f.is_live()) {
        if let Some(a) = &f.asset.value {
            by_file.entry(a.hash).or_default().push(f);
        } else if let Some(b) = &f.body.value {
            let n = normalize_text(f.kind, b);
            if !n.is_empty() {
                by_text.entry((f.kind.as_str(), n)).or_default().push(f);
            }
        }
    }
    let ids = |mut v: Vec<&FavoriteRecord>| {
        v.sort_by_key(|f| (f.created, f.id));
        v.into_iter().map(|f| f.id).collect::<Vec<_>>()
    };
    let mut out: Vec<DuplicateGroup> = Vec::new();
    for (h, v) in by_file {
        if v.len() > 1 {
            out.push(DuplicateGroup {
                reason: DuplicateReason::SameFile(h),
                ids: ids(v),
            });
        }
    }
    for (_, v) in by_text {
        if v.len() > 1 {
            out.push(DuplicateGroup {
                reason: DuplicateReason::SameText,
                ids: ids(v),
            });
        }
    }
    out.sort_by(|a, b| (a.ids.first(), &a.reason).cmp(&(b.ids.first(), &b.reason)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::{AssetRef, DeviceId, Hlc};

    fn fav(
        n: u8,
        kind: FavoriteKind,
        body: Option<&str>,
        asset: Option<AssetHash>,
    ) -> FavoriteRecord {
        FavoriteRecord::new(
            RecordId([n; 16]),
            kind,
            DeviceId([n; 16]),
            Hlc::new(n as u64, 0),
            format!("t{n}"),
            body.map(str::to_string),
            asset.map(|hash| AssetRef {
                hash,
                size: 1,
                mime: "x".into(),
                filename: "f".into(),
                thumb: None,
                info: None,
                thumb_size: None,
            }),
            None,
        )
    }

    // Case: texts differing only in case/whitespace, links differing by a trailing slash, a File and an
    // Image with the same hash, and a Code item with the same text as the notes.
    // Expected: exactly these 3 groups, in this order: SameText [1, 2], SameText [3, 4],
    // SameFile(hash) [5, 6]; the Code item 7 is in no group.
    #[test]
    fn finds_same_text_and_same_file() {
        let h = AssetHash([7; 32]);
        let favs = vec![
            fav(1, FavoriteKind::Text, Some("Meeting  notes\n"), None),
            fav(2, FavoriteKind::Text, Some("meeting notes"), None),
            fav(3, FavoriteKind::Link, Some("https://a.example/x/"), None),
            fav(4, FavoriteKind::Link, Some("https://a.example/x"), None),
            fav(5, FavoriteKind::File, None, Some(h)),
            fav(6, FavoriteKind::Image, None, Some(h)),
            fav(7, FavoriteKind::Code, Some("meeting notes"), None), // different kind
        ];
        let g = find_duplicates(&favs);
        let r = |n: u8| RecordId([n; 16]);
        assert_eq!(
            g,
            vec![
                DuplicateGroup {
                    reason: DuplicateReason::SameText,
                    ids: vec![r(1), r(2)],
                },
                DuplicateGroup {
                    reason: DuplicateReason::SameText,
                    ids: vec![r(3), r(4)],
                },
                DuplicateGroup {
                    reason: DuplicateReason::SameFile(h),
                    ids: vec![r(5), r(6)],
                },
            ]
        );
        assert!(g.iter().all(|grp| !grp.ids.contains(&r(7))));
    }
}
