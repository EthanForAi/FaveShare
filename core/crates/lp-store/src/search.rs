//! Listing and search.
//!
//! Terms of 3+ characters use the FTS5 trigram index (title, body, file name, tags, notes).
//! Shorter terms — common in Chinese, where most words are 2 characters — fall back to a
//! `LIKE` scan over a narrow side table holding title, tags, file name and the first 200
//! characters of the body. Filters and ordering (pinned first, then newest) are plain SQL.

use crate::library::{FavoriteSummary, SUMMARY_COLS};
use crate::util::{like_escape, DbExt};
use crate::Store;
use lp_model::{RecordId, Result};
use rusqlite::types::Value;

/// Type filter chips (same groups as the apps).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum KindFilter {
    #[default]
    All,
    /// Text and code.
    Text,
    Links,
    Images,
    /// Files and videos.
    Files,
}

impl KindFilter {
    fn kinds(self) -> &'static [&'static str] {
        match self {
            KindFilter::All => &[],
            KindFilter::Text => &["text", "code"],
            KindFilter::Links => &["link"],
            KindFilter::Images => &["image"],
            KindFilter::Files => &["file", "video"],
        }
    }
    /// Parse the app's chip names ("all", "text", "links", "images", "files").
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "all" => KindFilter::All,
            "text" => KindFilter::Text,
            "links" | "link" => KindFilter::Links,
            "images" | "image" => KindFilter::Images,
            "files" | "file" => KindFilter::Files,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum CollectionFilter {
    #[default]
    All,
    /// Favorites in no collection.
    Unsorted,
    In(RecordId),
}

/// A page of the favorites list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListQuery {
    pub text: String,
    pub collection: CollectionFilter,
    pub kind: KindFilter,
    pub offset: usize,
    pub limit: usize,
}

impl Default for ListQuery {
    fn default() -> Self {
        ListQuery {
            text: String::new(),
            collection: CollectionFilter::All,
            kind: KindFilter::All,
            offset: 0,
            limit: 200,
        }
    }
}

impl ListQuery {
    pub fn search(text: &str) -> Self {
        ListQuery {
            text: text.to_string(),
            ..Default::default()
        }
    }
}

/// Quote a term for an FTS5 query: a phrase with `"` doubled.
fn fts_phrase(term: &str) -> String {
    format!("\"{}\"", term.replace('"', "\"\""))
}

impl Store {
    /// Live favorites matching `q`, pinned first then newest first.
    pub fn list(&self, q: &ListQuery) -> Result<Vec<FavoriteSummary>> {
        let mut sql = format!(
            "SELECT {SUMMARY_COLS} FROM favorite f WHERE f.deleted_hlc IS NULL AND f.purged = 0"
        );
        let mut args: Vec<Value> = Vec::new();
        match q.collection {
            CollectionFilter::All => {}
            CollectionFilter::Unsorted => sql.push_str(" AND f.collection_id IS NULL"),
            CollectionFilter::In(id) => {
                args.push(Value::Blob(id.0.to_vec()));
                sql.push_str(&format!(" AND f.collection_id = ?{}", args.len()));
            }
        }
        let kinds = q.kind.kinds();
        if !kinds.is_empty() {
            let list: Vec<String> = kinds.iter().map(|k| format!("'{k}'")).collect();
            sql.push_str(&format!(" AND f.kind IN ({})", list.join(",")));
        }
        let mut long_terms = Vec::new();
        for term in q.text.split_whitespace() {
            if term.chars().count() >= 3 {
                long_terms.push(fts_phrase(term));
            } else {
                args.push(Value::Text(format!("%{}%", like_escape(term))));
                sql.push_str(&format!(
                    " AND f.rid IN (SELECT rid FROM fav_short WHERE txt LIKE ?{} ESCAPE '\\')",
                    args.len()
                ));
            }
        }
        if !long_terms.is_empty() {
            args.push(Value::Text(long_terms.join(" ")));
            sql.push_str(&format!(
                " AND f.rid IN (SELECT rowid FROM favorite_fts WHERE favorite_fts MATCH ?{})",
                args.len()
            ));
        }
        sql.push_str(" ORDER BY f.pinned DESC, f.created_hlc DESC");
        args.push(Value::Integer(q.limit.min(10_000) as i64));
        sql.push_str(&format!(" LIMIT ?{}", args.len()));
        args.push(Value::Integer(q.offset as i64));
        sql.push_str(&format!(" OFFSET ?{}", args.len()));

        self.read(|c| {
            let mut st = c.prepare_cached(&sql).db()?;
            let rows = st
                .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                    self.summary_from_row(r)
                })
                .db()?;
            rows.collect::<rusqlite::Result<Vec<_>>>().db()
        })
    }

    /// Shorthand for a text search over all live favorites.
    pub fn search(&self, text: &str, limit: usize) -> Result<Vec<FavoriteSummary>> {
        self.list(&ListQuery {
            text: text.to_string(),
            limit,
            ..Default::default()
        })
    }
}
