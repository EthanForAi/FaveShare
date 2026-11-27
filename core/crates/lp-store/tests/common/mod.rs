#![allow(dead_code)]

use lp_model::{CoreEvent, DeviceKind, EventSink};
use lp_store::{Profile, Store, StoreOptions};
use std::path::Path;
use std::sync::{Arc, Mutex};

/// Records every event for assertions.
#[derive(Default)]
pub struct Recorder(pub Mutex<Vec<CoreEvent>>);

impl EventSink for Recorder {
    fn emit(&self, event: CoreEvent) {
        self.0.lock().unwrap().push(event);
    }
}

impl Recorder {
    pub fn take(&self) -> Vec<CoreEvent> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

pub fn open_with(dir: &Path, name: &str, profile: Profile) -> (Store, Arc<Recorder>) {
    let rec = Arc::new(Recorder::default());
    let store = Store::open(
        dir,
        StoreOptions {
            device_name: name.to_string(),
            device_kind: if profile == Profile::Phone {
                DeviceKind::Iphone
            } else {
                DeviceKind::Mac
            },
            profile,
            events: rec.clone(),
        },
    )
    .unwrap();
    (store, rec)
}

pub fn open(dir: &Path) -> Store {
    open_with(dir, "MacBook", Profile::Desktop).0
}

pub fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, bytes).unwrap();
    p
}

/// Count regular files below a directory.
pub fn count_files(dir: &Path) -> usize {
    let mut n = 0;
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                n += count_files(&p);
            } else {
                n += 1;
            }
        }
    }
    n
}

// ---- helpers added for the edge-case suites ----

use lp_model::{
    AssetHash, AssetRef, DeviceId, FavoriteKind, FavoriteRecord, Hlc, RecordId, SyncStore,
};

/// SHA-256 of `bytes` as an asset hash.
pub fn sha(bytes: &[u8]) -> AssetHash {
    use sha2::{Digest, Sha256};
    AssetHash(Sha256::digest(bytes).into())
}

/// A device id that is never the local one.
pub const REMOTE: DeviceId = DeviceId([9; 16]);

/// A file favorite as another device would have created it (the file itself is not here).
pub fn remote_file_record(
    bytes: &[u8],
    filename: &str,
    thumb: Option<(&[u8], Option<u64>)>,
) -> FavoriteRecord {
    FavoriteRecord::new(
        RecordId::new(),
        FavoriteKind::File,
        REMOTE,
        Hlc::new(1_000, 0),
        filename.to_string(),
        None,
        Some(AssetRef {
            hash: sha(bytes),
            size: bytes.len() as u64,
            mime: "application/octet-stream".into(),
            filename: filename.to_string(),
            thumb: thumb.map(|(t, _)| sha(t)),
            info: None,
            thumb_size: thumb.and_then(|(_, s)| s),
        }),
        None,
    )
}

/// A text favorite as another device would have created it.
pub fn remote_text_record(title: &str, body: &str) -> FavoriteRecord {
    FavoriteRecord::new(
        RecordId::new(),
        FavoriteKind::Text,
        REMOTE,
        Hlc::new(1_000, 0),
        title.to_string(),
        Some(body.to_string()),
        None,
        None,
    )
}

/// Store a record exactly as a sync merge would.
pub fn put(store: &Store, rec: &FavoriteRecord) {
    store
        .put_merged(lp_model::SyncRecord::Favorite(rec.clone()), vec![])
        .unwrap();
}

/// Download `bytes` into the store through the chunk API (as a transfer would).
pub fn download(store: &Store, bytes: &[u8]) -> AssetHash {
    use lp_model::AssetStore;
    let h = sha(bytes);
    if !bytes.is_empty() {
        store.write_chunk(&h, 0, bytes).unwrap();
    }
    assert!(store.finish(&h, bytes.len() as u64).unwrap());
    h
}

/// A second, raw connection to `library.sqlite` for checking stored columns.
pub fn raw_library(store: &Store) -> rusqlite::Connection {
    rusqlite::Connection::open(&store.paths().library_db).unwrap()
}

/// A second, raw connection to `history.sqlite`.
pub fn raw_history(store: &Store) -> rusqlite::Connection {
    rusqlite::Connection::open(&store.paths().history_db).unwrap()
}

/// Ids of a list result, in order.
pub fn ids_of(v: &[lp_store::FavoriteSummary]) -> Vec<RecordId> {
    v.iter().map(|f| f.id).collect()
}

/// Titles of a list result, in order.
pub fn titles_of(v: &[lp_store::FavoriteSummary]) -> Vec<String> {
    v.iter().map(|f| f.title.clone()).collect()
}

/// Highest change-log sequence number.
pub fn seq(store: &Store) -> u64 {
    store.current_seq().unwrap()
}

/// Number of rows in the change log.
pub fn change_log_rows(store: &Store) -> i64 {
    raw_library(store)
        .query_row("SELECT COUNT(*) FROM change_log", [], |r| r.get(0))
        .unwrap()
}

pub const ALL_KINDS: [FavoriteKind; 6] = [
    FavoriteKind::Text,
    FavoriteKind::Link,
    FavoriteKind::Code,
    FavoriteKind::Image,
    FavoriteKind::Video,
    FavoriteKind::File,
];

/// What `make_favorite` created, for exact assertions.
pub struct Made {
    pub id: RecordId,
    pub title: &'static str,
    pub body: Option<&'static str>,
    pub filename: Option<&'static str>,
    pub mime: Option<&'static str>,
    pub bytes: Option<&'static [u8]>,
}

/// Create one favorite of `kind` in `store`: textual kinds through `create_text`, file kinds by
/// importing a small file written to `src_dir`.
pub fn make_favorite(store: &Store, src_dir: &Path, kind: FavoriteKind) -> Made {
    let text = |title: &'static str, body: &'static str| -> Made {
        let id = store.create_text(kind, None, body, None).unwrap();
        Made {
            id,
            title,
            body: Some(body),
            filename: None,
            mime: None,
            bytes: None,
        }
    };
    let file = |name: &'static str, mime: &'static str, bytes: &'static [u8]| -> Made {
        let p = write_file(src_dir, name, bytes);
        let id = store.import_file(&p, None, None).unwrap().favorite_id;
        Made {
            id,
            title: name,
            body: None,
            filename: Some(name),
            mime: Some(mime),
            bytes: Some(bytes),
        }
    };
    match kind {
        FavoriteKind::Text => text("Shopping list", "Shopping list\nmilk and eggs"),
        FavoriteKind::Link => text("https://example.com/recipes", "https://example.com/recipes"),
        FavoriteKind::Code => text("let total = 1 + 2;", "let total = 1 + 2;"),
        FavoriteKind::Image => file("photo.png", "image/png", b"png-bytes-123"),
        FavoriteKind::Video => file("clip.mov", "video/quicktime", b"mov-bytes-12345"),
        FavoriteKind::File => file("report.pdf", "application/pdf", b"pdf-bytes-1234567"),
    }
}
