//! `lp` — FaveShare command-line tool for local testing, benchmarks and end-to-end tests.
//!
//! Every command works on a data directory (`--dir`, default `./lp-data`). Add new commands
//! by extending [`Command`] and the `match` in [`run`]. Sync commands (`serve`, `group`,
//! `join`, `members`, `remove`, `status`, `passwd`) run an `lp_node::Node`; see `sync.rs`.

mod sync;

use clap::{Args, Parser, Subcommand, ValueEnum};
use lp_model::{wall_ms, CoreError, FavoriteKind, RecordId, SyncStore};
use lp_store::{
    ClipContent, CollectionFilter, FavoriteSummary, KindFilter, ListQuery, LocalState, NewClip,
    Profile, Store, StoreOptions,
};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

#[derive(Parser)]
#[command(
    name = "lp",
    bin_name = "lp",
    about = "FaveShare command-line tool",
    version
)]
struct Cli {
    /// Data directory.
    #[arg(long, global = true, default_value = "lp-data", env = "LP_DIR")]
    dir: PathBuf,
    /// Open with the phone storage profile (on-demand files).
    #[arg(long, global = true)]
    phone: bool,
    /// Print JSON instead of text.
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create (or open) a data directory and name this device.
    Init {
        #[arg(long)]
        name: String,
    },
    /// Device id, name, counts and change-log position.
    Info,
    /// Save a text, link or code favorite.
    AddText {
        body: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_enum, default_value = "text")]
        kind: TextKind,
        /// Collection name or id.
        #[arg(long)]
        collection: Option<String>,
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// Save a file as a favorite (copied into the asset store).
    Import {
        path: PathBuf,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        collection: Option<String>,
    },
    /// List favorites.
    List(ListArgs),
    /// Search favorites.
    Search {
        text: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Show one favorite.
    Show { id: String },
    /// Edit title, body or notes.
    Edit {
        id: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(long)]
        notes: Option<String>,
    },
    /// Replace a favorite's tags.
    Tag { id: String, tags: Vec<String> },
    /// Pin or unpin.
    Pin {
        id: String,
        #[arg(long)]
        off: bool,
    },
    /// Move favorites to a collection (omit --to for Unsorted).
    Move {
        ids: Vec<String>,
        #[arg(long)]
        to: Option<String>,
    },
    /// Move favorites to Recently Deleted.
    Delete { ids: Vec<String> },
    /// Restore favorites from Recently Deleted.
    Restore { ids: Vec<String> },
    /// Permanently delete favorites that are in Recently Deleted.
    Purge { ids: Vec<String> },
    /// List Recently Deleted.
    Trash,
    /// Collections.
    #[command(subcommand)]
    Collection(CollectionCmd),
    /// Clipboard history (local only).
    #[command(subcommand)]
    History(HistoryCmd),
    /// Generate a test library (realistic mix including Chinese text).
    GenLibrary {
        #[arg(long)]
        count: usize,
        /// Also import this many small generated files.
        #[arg(long, default_value_t = 0)]
        files: usize,
        #[arg(long, default_value_t = 42)]
        seed: u64,
    },
    /// Time a set of searches.
    Bench {
        /// Queries to time (default: a built-in English/Chinese set).
        queries: Vec<String>,
    },
    /// Storage usage report.
    Report,
    /// Probable duplicates (suggestions only).
    Duplicates,
    /// Run maintenance (trash purge, history cleanup, asset GC).
    Maintenance,
    /// Run the sync node: listen, dial `--peer`s, sync, print events (until Ctrl-C).
    Serve {
        /// TCP port (0 = any free port; printed at start).
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Address to bind (default: all interfaces).
        #[arg(long)]
        bind: Option<std::net::IpAddr>,
        /// Also dial this member (`host:port`); repeatable.
        #[arg(long = "peer")]
        peers: Vec<String>,
        /// Stop when standard input closes (for scripts and tests) instead of on Ctrl-C.
        #[arg(long, hide = true)]
        until_stdin_closes: bool,
        /// Print an "Add my device" code: a device that joins with it (`join --code`) becomes
        /// another device of this person.
        #[arg(long)]
        issue_device_code: bool,
    },
    /// Sync group of this device.
    #[command(subcommand)]
    Group(GroupCmd),
    /// Join the group of the member at `host:port`: as a new person (optionally `--name`),
    /// or with `--code` (from `serve --issue-device-code`) as that member's person's device.
    Join {
        endpoint: String,
        #[arg(long)]
        password: String,
        /// "Add my device" code shown by the member.
        #[arg(long)]
        code: Option<String>,
        /// Your name in the team (new person only).
        #[arg(long)]
        name: Option<String>,
    },
    /// Devices in the group.
    Members,
    /// Remove one of my devices from the group (id, id prefix or name); a teammate's device
    /// is refused (teammates are removed only as a whole person).
    Remove { device: String },
    /// Sync status and group summary.
    Status,
    /// Change the group password.
    Passwd {
        #[arg(long)]
        password: String,
    },
    /// Records changed after a change-log sequence number (sync debugging).
    Changes {
        #[arg(long, default_value_t = 0)]
        since: u64,
        #[arg(long, default_value_t = 100)]
        limit: usize,
    },
}

#[derive(Args)]
struct ListArgs {
    #[arg(long, short)]
    q: Option<String>,
    #[arg(long, value_enum, default_value = "all")]
    kind: KindArg,
    /// Collection name or id; "unsorted" for favorites in no collection.
    #[arg(long)]
    collection: Option<String>,
    #[arg(long, default_value_t = 50)]
    limit: usize,
    #[arg(long, default_value_t = 0)]
    offset: usize,
}

#[derive(Subcommand)]
enum CollectionCmd {
    List,
    Add {
        name: String,
        #[arg(long)]
        parent: Option<String>,
    },
    Rename {
        id: String,
        name: String,
    },
    Delete {
        id: String,
        /// Move its favorites to Recently Deleted instead of Unsorted.
        #[arg(long)]
        with_contents: bool,
    },
}

#[derive(Subcommand)]
enum HistoryCmd {
    /// Record a clip (text by default).
    Add {
        /// Text, URL or code.
        text: Option<String>,
        #[arg(long)]
        link: bool,
        #[arg(long)]
        code: bool,
        /// Record a file reference instead (0 bytes copied).
        #[arg(long)]
        file: Option<PathBuf>,
        /// Record an image's bytes as a pathless image (cached).
        #[arg(long)]
        image: Option<PathBuf>,
        #[arg(long)]
        app: Option<String>,
    },
    List {
        #[arg(long, short, default_value = "")]
        q: String,
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// Save a clip as a favorite.
    Star {
        id: String,
        /// Resolved file path (for name-only clips).
        #[arg(long)]
        path: Option<PathBuf>,
    },
    Pin {
        id: String,
        #[arg(long)]
        off: bool,
    },
    Remove {
        ids: Vec<String>,
    },
    /// Clear history (pinned clips stay).
    Clear,
}

#[derive(Subcommand)]
enum GroupCmd {
    /// Create a group with this device as its first member.
    Create {
        #[arg(long)]
        password: String,
        /// Weak key derivation, for automated tests only.
        #[arg(long, hide = true)]
        insecure_test_kdf: bool,
    },
    /// Print the group password (only where it was typed).
    ShowPassword,
}

#[derive(Clone, Copy, ValueEnum)]
enum TextKind {
    Text,
    Link,
    Code,
}

#[derive(Clone, Copy, ValueEnum)]
enum KindArg {
    All,
    Text,
    Links,
    Images,
    Files,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(match e {
                CoreError::NotFound(_) => 3,
                CoreError::SourceMissing => 4,
                CoreError::NoSpace { .. } => 5,
                CoreError::Invalid(_) => 2,
                _ => 1,
            })
        }
    }
}

fn open(cli: &Cli, name: Option<&str>) -> lp_model::Result<Store> {
    let host = name
        .map(str::to_string)
        .unwrap_or_else(|| "lp-cli".to_string());
    let mut opts = StoreOptions::desktop(&host);
    if cli.phone {
        opts.profile = Profile::Phone;
        opts.device_kind = lp_model::DeviceKind::Iphone;
    }
    Store::open(&cli.dir, opts)
}

fn node_opts(
    cli: &Cli,
    network: bool,
    port: Option<u16>,
    bind: Option<std::net::IpAddr>,
    events: bool,
) -> sync::NodeOpts<'_> {
    sync::NodeOpts {
        dir: &cli.dir,
        phone: cli.phone,
        json: cli.json,
        network,
        port,
        bind,
        kdf: lp_node::KdfParams::DEFAULT,
        print_events: events,
    }
}

fn parse_id(s: &str) -> lp_model::Result<RecordId> {
    RecordId::from_hex(s.trim()).ok_or_else(|| CoreError::Invalid(format!("not an id: {s}")))
}

fn parse_ids(v: &[String]) -> lp_model::Result<Vec<RecordId>> {
    v.iter().map(|s| parse_id(s)).collect()
}

/// A collection given by id or (case-insensitive) name.
fn resolve_collection(store: &Store, s: &str) -> lp_model::Result<RecordId> {
    if let Some(id) = RecordId::from_hex(s) {
        return Ok(id);
    }
    store
        .collections()?
        .into_iter()
        .find(|c| c.name.eq_ignore_ascii_case(s))
        .map(|c| c.id)
        .ok_or_else(|| CoreError::NotFound(format!("collection {s}")))
}

fn local_state(s: LocalState) -> Value {
    match s {
        LocalState::None => json!("none"),
        LocalState::Local => json!("local"),
        LocalState::Remote => json!("remote"),
        LocalState::Downloading { have } => json!({ "downloading": have }),
    }
}

fn summary_json(f: &FavoriteSummary) -> Value {
    json!({
        "id": f.id.to_hex(),
        "kind": f.kind.as_str(),
        "title": f.title,
        "excerpt": f.excerpt,
        "filename": f.filename,
        "mime": f.mime,
        "collection": f.collection.map(|c| c.to_hex()),
        "pinned": f.pinned,
        "byte_size": f.byte_size,
        "asset": f.asset.map(|a| a.to_hex()),
        "local_state": local_state(f.local_state),
        "has_conflict": f.has_conflict,
        "last_change_seq": f.last_change_seq,
        "created_ms": f.created.millis(),
    })
}

fn print_summaries(cli: &Cli, v: &[FavoriteSummary]) {
    if cli.json {
        println!(
            "{}",
            Value::from(v.iter().map(summary_json).collect::<Vec<_>>())
        );
        return;
    }
    for f in v {
        let pin = if f.pinned { "*" } else { " " };
        let size = f.byte_size.map(|b| format!(" ({b} B)")).unwrap_or_default();
        println!("{} {pin} {:<5} {}{size}", f.id, f.kind.as_str(), f.title);
    }
}

fn out(cli: &Cli, v: Value, text: impl FnOnce() -> String) {
    if cli.json {
        println!("{v}");
    } else {
        println!("{}", text());
    }
}

fn run(cli: Cli) -> lp_model::Result<()> {
    match &cli.command {
        Command::Init { name } => {
            let s = open(&cli, Some(name))?;
            if s.device_name() != *name {
                s.set_device_name(name)?;
            }
            out(
                &cli,
                json!({ "device_id": s.device_id().to_hex(), "name": s.device_name() }),
                || format!("{} {}", s.device_id(), s.device_name()),
            );
        }
        Command::Info => {
            let s = open(&cli, None)?;
            let c = s.library_counts()?;
            let v = json!({
                "device_id": s.device_id().to_hex(),
                "name": s.device_name(),
                "favorites": c.all, "unsorted": c.unsorted, "trash": c.trash,
                "history": s.history().count()?,
                "current_seq": s.current_seq()?,
            });
            out(&cli, v.clone(), || {
                serde_json::to_string_pretty(&v).unwrap_or_default()
            });
        }
        Command::AddText {
            body,
            title,
            kind,
            collection,
            tags,
        } => {
            let s = open(&cli, None)?;
            let coll = collection
                .as_deref()
                .map(|c| resolve_collection(&s, c))
                .transpose()?;
            let kind = match kind {
                TextKind::Text => FavoriteKind::Text,
                TextKind::Link => FavoriteKind::Link,
                TextKind::Code => FavoriteKind::Code,
            };
            let id = s.create_text(kind, title.as_deref(), body, coll)?;
            if !tags.is_empty() {
                s.set_tags(&id, tags)?;
            }
            out(&cli, json!({ "id": id.to_hex() }), || id.to_hex());
        }
        Command::Import {
            path,
            title,
            collection,
        } => {
            let s = open(&cli, None)?;
            let coll = collection
                .as_deref()
                .map(|c| resolve_collection(&s, c))
                .transpose()?;
            let r = s.import_file(path, title.as_deref(), coll)?;
            let hint = r.already_in.as_ref().map(|h| {
                h.collection_name
                    .clone()
                    .unwrap_or_else(|| "Unsorted".into())
            });
            out(
                &cli,
                json!({ "id": r.favorite_id.to_hex(), "already_in": hint }),
                || match &hint {
                    Some(c) => format!("{}  (Already saved in {c})", r.favorite_id),
                    None => r.favorite_id.to_hex(),
                },
            );
        }
        Command::List(a) => {
            let s = open(&cli, None)?;
            let collection = match a.collection.as_deref() {
                None => CollectionFilter::All,
                Some(c) if c.eq_ignore_ascii_case("unsorted") => CollectionFilter::Unsorted,
                Some(c) => CollectionFilter::In(resolve_collection(&s, c)?),
            };
            let kind = match a.kind {
                KindArg::All => KindFilter::All,
                KindArg::Text => KindFilter::Text,
                KindArg::Links => KindFilter::Links,
                KindArg::Images => KindFilter::Images,
                KindArg::Files => KindFilter::Files,
            };
            let q = ListQuery {
                text: a.q.clone().unwrap_or_default(),
                collection,
                kind,
                offset: a.offset,
                limit: a.limit,
            };
            print_summaries(&cli, &s.list(&q)?);
        }
        Command::Search { text, limit } => {
            let s = open(&cli, None)?;
            let t = Instant::now();
            let r = s.search(text, *limit)?;
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            print_summaries(&cli, &r);
            if !cli.json {
                eprintln!("{} results in {ms:.1} ms", r.len());
            }
        }
        Command::Show { id } => {
            let s = open(&cli, None)?;
            let d = s.favorite(&parse_id(id)?)?;
            // A permanently deleted favorite leaves a content-free tombstone behind until every
            // member has acknowledged it; it is not something to show.
            if d.purged {
                return Err(CoreError::NotFound(format!("favorite {}", d.summary.id)));
            }
            let mut v = summary_json(&d.summary);
            v["body"] = json!(d.body);
            v["notes"] = json!(d.notes);
            v["tags"] = json!(d.tags);
            v["file_path"] = json!(d.file_path.map(|p| p.display().to_string()));
            v["keep_offline"] = json!(d.keep_offline);
            v["deleted_ms"] = json!(d.deleted_at.map(|h| h.millis()));
            v["conflicts"] = json!(d.conflicts.len());
            v["origin_device"] = json!(d.summary.origin_device.to_hex());
            out(&cli, v.clone(), || {
                serde_json::to_string_pretty(&v).unwrap_or_default()
            });
        }
        Command::Edit {
            id,
            title,
            body,
            notes,
        } => {
            let s = open(&cli, None)?;
            s.update(
                &parse_id(id)?,
                title.as_deref(),
                body.as_deref(),
                notes.as_deref(),
            )?;
        }
        Command::Tag { id, tags } => open(&cli, None)?.set_tags(&parse_id(id)?, tags)?,
        Command::Pin { id, off } => open(&cli, None)?.set_pinned(&parse_id(id)?, !off)?,
        Command::Move { ids, to } => {
            let s = open(&cli, None)?;
            let coll = to
                .as_deref()
                .map(|c| resolve_collection(&s, c))
                .transpose()?;
            s.move_to(&parse_ids(ids)?, coll)?;
        }
        Command::Delete { ids } => open(&cli, None)?.delete(&parse_ids(ids)?)?,
        Command::Restore { ids } => open(&cli, None)?.restore(&parse_ids(ids)?)?,
        Command::Purge { ids } => open(&cli, None)?.purge(&parse_ids(ids)?)?,
        Command::Trash => {
            let s = open(&cli, None)?;
            let t = s.trash(wall_ms())?;
            let v: Vec<Value> = t
                .iter()
                .map(|i| json!({ "id": i.id.to_hex(), "kind": i.kind.as_str(), "title": i.title, "days_left": i.days_left }))
                .collect();
            out(&cli, Value::from(v), || {
                t.iter()
                    .map(|i| format!("{} {:>2}d  {}", i.id, i.days_left, i.title))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        }
        Command::Collection(c) => {
            let s = open(&cli, None)?;
            match c {
                CollectionCmd::List => {
                    let cs = s.collections()?;
                    let v: Vec<Value> = cs
                        .iter()
                        .map(|c| json!({ "id": c.id.to_hex(), "name": c.name, "parent": c.parent.map(|p| p.to_hex()), "count": c.count }))
                        .collect();
                    out(&cli, Value::from(v), || {
                        cs.iter()
                            .map(|c| format!("{} {:>6}  {}", c.id, c.count, c.name))
                            .collect::<Vec<_>>()
                            .join("\n")
                    });
                }
                CollectionCmd::Add { name, parent } => {
                    let p = parent
                        .as_deref()
                        .map(|p| resolve_collection(&s, p))
                        .transpose()?;
                    let id = s.create_collection(name, p)?;
                    out(&cli, json!({ "id": id.to_hex() }), || id.to_hex());
                }
                CollectionCmd::Rename { id, name } => {
                    s.rename_collection(&resolve_collection(&s, id)?, name)?
                }
                CollectionCmd::Delete { id, with_contents } => {
                    s.delete_collection(&resolve_collection(&s, id)?, *with_contents)?
                }
            }
        }
        Command::History(h) => {
            let s = open(&cli, None)?;
            match h {
                HistoryCmd::Add {
                    text,
                    link,
                    code,
                    file,
                    image,
                    app,
                } => {
                    let content = if let Some(p) = file {
                        ClipContent::File {
                            path: p.clone(),
                            bookmark: None,
                            name_only: false,
                            byte_size: None,
                        }
                    } else if let Some(p) = image {
                        let bytes = std::fs::read(p).map_err(|_| CoreError::SourceMissing)?;
                        let mime = if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")) {
                            "image/png"
                        } else {
                            "image/jpeg"
                        };
                        ClipContent::Image {
                            bytes,
                            mime: mime.into(),
                        }
                    } else {
                        let t = text.clone().ok_or_else(|| {
                            CoreError::Invalid("text, --file or --image required".into())
                        })?;
                        if *link {
                            ClipContent::Link(t)
                        } else if *code {
                            ClipContent::Code(t)
                        } else {
                            ClipContent::Text(t)
                        }
                    };
                    let id = s.record_clip(NewClip {
                        content,
                        source_app: app.clone(),
                        copied_at_ms: None,
                    })?;
                    out(&cli, json!({ "id": id.map(|i| i.to_hex()) }), || {
                        id.map(|i| i.to_hex())
                            .unwrap_or_else(|| "(repeat of the latest clip)".into())
                    });
                }
                HistoryCmd::List { q, limit } => {
                    let clips = s.history().list(q, 0, *limit)?;
                    let v: Vec<Value> = clips
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.id.to_hex(), "kind": c.kind.as_str(), "text": c.text, "pinned": c.pinned,
                                "copied_ms": c.copied_at_ms, "byte_size": c.byte_size, "stored_as": format!("{:?}", c.stored_as),
                                "source_missing": c.source_missing, "favorited_as": c.favorited_as.map(|f| f.to_hex()),
                            })
                        })
                        .collect();
                    out(&cli, Value::from(v), || {
                        clips
                            .iter()
                            .map(|c| {
                                let pin = if c.pinned { "*" } else { " " };
                                let star = if c.favorited_as.is_some() { "★" } else { " " };
                                format!(
                                    "{} {pin}{star} {:<5} {}",
                                    c.id,
                                    c.kind.as_str(),
                                    c.text.lines().next().unwrap_or("")
                                )
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    });
                }
                HistoryCmd::Star { id, path } => {
                    let r = s.favorite_from_history(&parse_id(id)?, path.clone())?;
                    out(&cli, json!({ "id": r.favorite_id.to_hex() }), || {
                        r.favorite_id.to_hex()
                    });
                }
                HistoryCmd::Pin { id, off } => s.history().set_pinned(&parse_id(id)?, !off)?,
                HistoryCmd::Remove { ids } => {
                    s.history().remove(&parse_ids(ids)?)?;
                }
                HistoryCmd::Clear => {
                    let n = s.history().clear()?;
                    out(&cli, json!({ "removed": n }), || format!("removed {n}"));
                }
            }
        }
        Command::GenLibrary { count, files, seed } => {
            let s = open(&cli, None)?;
            let t = Instant::now();
            let items = lp_store::testgen::generate(*count, *seed);
            for chunk in items.chunks(5_000) {
                s.create_texts(chunk)?;
            }
            if *files > 0 {
                let tmp = s.paths().root.join("gen-files");
                std::fs::create_dir_all(&tmp).map_err(|e| CoreError::Io(e.to_string()))?;
                let mut rng = lp_store::testgen::Rng::new(*seed);
                let exts = ["pdf", "png", "jpg", "mov", "zip", "txt"];
                for i in 0..*files {
                    let ext = exts[rng.below(exts.len())];
                    let p = tmp.join(format!("generated-{seed}-{i}.{ext}"));
                    let len = 1024 + rng.below(64 * 1024);
                    let bytes: Vec<u8> = (0..len).map(|_| rng.next_u64() as u8).collect();
                    std::fs::write(&p, bytes).map_err(|e| CoreError::Io(e.to_string()))?;
                    s.import_file(&p, None, None)?;
                    let _ = std::fs::remove_file(&p);
                }
                let _ = std::fs::remove_dir(&tmp);
            }
            let ms = t.elapsed().as_millis();
            out(&cli, json!({ "created": count + files, "ms": ms }), || {
                format!("created {} favorites in {ms} ms", count + files)
            });
        }
        Command::Bench { queries } => {
            let s = open(&cli, None)?;
            let default: Vec<String> = [
                "invoice",
                "report",
                "服务器",
                "销售报告",
                "销售",
                "菜",
                "qu",
                "鲸鱼",
            ]
            .iter()
            .map(|q| q.to_string())
            .collect();
            let qs = if queries.is_empty() {
                &default
            } else {
                queries
            };
            let mut rows = Vec::new();
            for q in qs {
                let _ = s.search(q, 200)?;
                let t = Instant::now();
                let n = s.search(q, 200)?.len();
                let ms = t.elapsed().as_secs_f64() * 1000.0;
                rows.push(json!({ "query": q, "hits": n, "ms": ms }));
                if !cli.json {
                    println!("{q:<12} {n:>4} hits {ms:>8.1} ms");
                }
            }
            if cli.json {
                println!("{}", Value::from(rows));
            }
        }
        Command::Report => {
            let s = open(&cli, None)?;
            let r = s.storage_report()?;
            let v = json!({
                "favorites_bytes": r.favorites_bytes,
                "history_cache_bytes": r.history_cache_bytes,
                "history_cache_limit_bytes": r.history_cache_limit_bytes,
                "trash_bytes": r.trash_bytes,
                "partial_bytes": r.partial_bytes,
                "database_bytes": r.database_bytes,
            });
            out(&cli, v.clone(), || {
                serde_json::to_string_pretty(&v).unwrap_or_default()
            });
        }
        Command::Duplicates => {
            let s = open(&cli, None)?;
            let g = s.duplicate_suggestions()?;
            let v: Vec<Value> = g
                .iter()
                .map(|g| json!({ "key": g.key, "title": g.title, "ids": g.favorite_ids.iter().map(|i| i.to_hex()).collect::<Vec<_>>() }))
                .collect();
            out(&cli, Value::from(v), || {
                g.iter()
                    .map(|g| format!("{} × {}", g.favorite_ids.len(), g.title))
                    .collect::<Vec<_>>()
                    .join("\n")
            });
        }
        Command::Maintenance => {
            let s = open(&cli, None)?;
            let r = s.run_maintenance(None)?;
            out(
                &cli,
                json!({ "trash_purged": r.trash_purged, "clips_removed": r.history.clips_removed, "assets_removed": r.gc.assets_removed }),
                || format!("{r:?}"),
            );
        }
        Command::Serve {
            port,
            bind,
            peers,
            until_stdin_closes,
            issue_device_code,
        } => {
            let o = node_opts(&cli, true, Some(*port), *bind, true);
            sync::runtime()?.block_on(sync::serve(
                &o,
                peers,
                *until_stdin_closes,
                *issue_device_code,
            ))?;
        }
        Command::Group(GroupCmd::Create {
            password,
            insecure_test_kdf,
        }) => {
            let mut o = node_opts(&cli, false, None, None, false);
            if *insecure_test_kdf {
                o.kdf = lp_node::KdfParams::INSECURE_TEST;
            }
            sync::runtime()?.block_on(async {
                let node = sync::start(&o).await?;
                let r = node.create_group(password).await;
                node.shutdown().await;
                r?;
                let st = node.group_state()?;
                out(&cli, json!({"group": true, "device": st.this_device.to_hex(), "code": st.short_code}), || {
                    format!("group created; this device is {}", st.this_device)
                });
                Ok::<_, CoreError>(())
            })?;
        }
        Command::Group(GroupCmd::ShowPassword) => {
            let o = node_opts(&cli, false, None, None, false);
            sync::runtime()?.block_on(async {
                let node = sync::start(&o).await?;
                let pw = node.reveal_password();
                node.shutdown().await;
                let pw = pw?;
                out(&cli, json!({"password": pw}), || {
                    pw.clone()
                        .unwrap_or_else(|| "(not known on this device)".into())
                });
                Ok::<_, CoreError>(())
            })?;
        }
        Command::Join {
            endpoint,
            password,
            code,
            name,
        } => {
            let o = node_opts(&cli, true, None, None, false);
            let choice = match code {
                Some(code) => lp_node::JoinChoice::MyDevice { code: code.clone() },
                None => lp_node::JoinChoice::NewPerson { name: name.clone() },
            };
            sync::runtime()?.block_on(async {
                let node = sync::start(&o).await?;
                let r = node.join_as(endpoint, password, choice).await;
                node.shutdown().await;
                let r = r?;
                out(&cli, json!({"joined": true, "admitter": r.admitter_name, "members": r.members.iter().map(sync::member_json).collect::<Vec<_>>()}), || {
                    format!("joined; {} members", r.members.len())
                });
                Ok::<_, CoreError>(())
            })?;
        }
        Command::Members | Command::Status => {
            let o = node_opts(&cli, false, None, None, false);
            sync::runtime()?.block_on(async {
                let node = sync::start(&o).await?;
                let st = node.group_state();
                let ss = node.sync_status();
                node.shutdown().await;
                let (st, ss) = (st?, ss?);
                let members: Vec<Value> = st.members.iter().map(sync::member_json).collect();
                if matches!(cli.command, Command::Members) {
                    out(&cli, Value::from(members.clone()), || {
                        st.members
                            .iter()
                            .map(|m| format!("{} {}{}{}", &m.device.to_hex()[..8], m.name, if m.is_self { " (this device)" } else { "" }, if m.removed { " (removed)" } else { "" }))
                            .collect::<Vec<_>>()
                            .join("\n")
                    });
                } else {
                    let v = json!({
                        "in_group": st.in_group, "removed": st.removed, "epoch": st.epoch,
                        "phase": format!("{:?}", ss.phase), "pending_changes": ss.pending_changes,
                        "total_peers": ss.total_peers, "password_change_recommended": st.password_change_recommended,
                        "members": members,
                    });
                    out(&cli, v.clone(), || serde_json::to_string_pretty(&v).unwrap_or_default());
                }
                Ok::<_, CoreError>(())
            })?;
        }
        Command::Remove { device } => {
            let o = node_opts(&cli, false, None, None, false);
            sync::runtime()?.block_on(async {
                let node = sync::start(&o).await?;
                // Whether a password change is recommended now (as `status` says): removing one
                // of my devices from My devices (typed password) recommends one; a removal from
                // the shared group (random password) changes its password by itself.
                let r = sync::resolve_device(&node, device)
                    .and_then(|d| node.remove_member(&d).map(|_| d))
                    .and_then(|d| Ok((d, node.group_state()?.password_change_recommended)));
                node.shutdown().await;
                let (d, recommended) = r?;
                out(
                    &cli,
                    json!({"removed": d.to_hex(), "password_change_recommended": recommended}),
                    || {
                        if recommended {
                            format!("removed {d}; change the group password with `lp passwd`")
                        } else {
                            format!("removed {d}")
                        }
                    },
                );
                Ok::<_, CoreError>(())
            })?;
        }
        Command::Passwd { password } => {
            let o = node_opts(&cli, false, None, None, false);
            sync::runtime()?.block_on(async {
                let node = sync::start(&o).await?;
                let r = node.change_password(password).await;
                node.shutdown().await;
                r?;
                let epoch = node.group_state()?.epoch;
                out(&cli, json!({"epoch": epoch}), || "password changed".into());
                Ok::<_, CoreError>(())
            })?;
        }
        Command::Changes { since, limit } => {
            let s = open(&cli, None)?;
            let b = s.changes_since(*since, *limit)?;
            let ids: Vec<Value> = b
                .records
                .iter()
                .map(|r| json!({ "kind": format!("{:?}", r.kind()).to_lowercase(), "id": r.id().to_hex() }))
                .collect();
            let v = json!({ "records": ids, "last_seq": b.last_seq, "more": b.more });
            out(&cli, v.clone(), || {
                serde_json::to_string_pretty(&v).unwrap_or_default()
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use lp_model::{AssetHash, DeviceId, Hlc};

    fn parse(args: &[&str]) -> Result<Cli, clap::Error> {
        Cli::try_parse_from(std::iter::once("lp").chain(args.iter().copied()))
    }

    // Case: ids as typed on the command line: exact, with spaces, upper case, too short,
    // not hex, empty.
    // Expected: the first three parse; the others are Invalid("not an id: <input>").
    #[test]
    fn parse_id_table() {
        let id = RecordId([0x1f; 16]);
        let hex = "1f".repeat(16);
        assert_eq!(parse_id(&hex), Ok(id));
        assert_eq!(parse_id(&format!(" {hex}\n")), Ok(id));
        assert_eq!(parse_id(&hex.to_uppercase()), Ok(id));
        for bad in ["", "1f", "work", &"zz".repeat(16), &format!("{hex}00")] {
            assert_eq!(
                parse_id(bad),
                Err(CoreError::Invalid(format!("not an id: {bad}"))),
                "{bad:?}"
            );
        }
    }

    // Case: lists of ids: empty, valid, and one bad entry among good ones.
    // Expected: empty → empty; valid → in order; a bad entry fails the whole list.
    #[test]
    fn parse_ids_table() {
        let (a, b) = ("0a".repeat(16), "0b".repeat(16));
        assert_eq!(parse_ids(&[]), Ok(vec![]));
        assert_eq!(
            parse_ids(&[b.clone(), a.clone()]),
            Ok(vec![RecordId([0x0b; 16]), RecordId([0x0a; 16])])
        );
        assert_eq!(
            parse_ids(&[a, "x".into(), b]),
            Err(CoreError::Invalid("not an id: x".into()))
        );
    }

    // Case: every local file state as printed in JSON.
    // Expected: "none", "local", "remote", and {"downloading": <bytes>}.
    #[test]
    fn local_state_json_table() {
        assert_eq!(local_state(LocalState::None), json!("none"));
        assert_eq!(local_state(LocalState::Local), json!("local"));
        assert_eq!(local_state(LocalState::Remote), json!("remote"));
        assert_eq!(
            local_state(LocalState::Downloading { have: 0 }),
            json!({"downloading": 0})
        );
        assert_eq!(
            local_state(LocalState::Downloading { have: 123_456 }),
            json!({"downloading": 123_456})
        );
    }

    // Case: a list row with every optional field set, and one with none.
    // Expected: the JSON object has exactly the 14 documented keys with ids in hex, the kind
    // as a lower-case word and the creation time in ms; missing optionals are null.
    #[test]
    fn summary_json_fields() {
        let full = FavoriteSummary {
            id: RecordId([0xa1; 16]),
            kind: FavoriteKind::Video,
            title: "演示 demo".into(),
            excerpt: Some("ex".into()),
            filename: Some("demo.mov".into()),
            mime: Some("video/quicktime".into()),
            info: Some("2:14".into()),
            collection: Some(RecordId([0xb2; 16])),
            pinned: true,
            byte_size: Some(77),
            asset: Some(AssetHash([0x5a; 32])),
            thumb: None,
            thumb_path: None,
            local_state: LocalState::Remote,
            has_conflict: true,
            last_change_seq: 9,
            origin_device: DeviceId([1; 16]),
            created: Hlc::new(1234, 5),
            updated: Hlc::new(5678, 0),
        };
        assert_eq!(
            summary_json(&full),
            json!({
                "id": "a1".repeat(16), "kind": "video", "title": "演示 demo", "excerpt": "ex",
                "filename": "demo.mov", "mime": "video/quicktime", "collection": "b2".repeat(16),
                "pinned": true, "byte_size": 77, "asset": "5a".repeat(32), "local_state": "remote",
                "has_conflict": true, "last_change_seq": 9, "created_ms": 1234,
            })
        );
        let bare = FavoriteSummary {
            kind: FavoriteKind::Text,
            excerpt: None,
            filename: None,
            mime: None,
            collection: None,
            pinned: false,
            byte_size: None,
            asset: None,
            local_state: LocalState::None,
            has_conflict: false,
            ..full
        };
        let v = summary_json(&bare);
        assert_eq!(v.as_object().unwrap().len(), 14);
        for key in [
            "excerpt",
            "filename",
            "mime",
            "collection",
            "byte_size",
            "asset",
        ] {
            assert!(v[key].is_null(), "{key}");
        }
        assert_eq!(v["kind"], "text");
        assert_eq!(v["local_state"], "none");
    }

    // Case: the global options and each command's defaults, parsed without running anything.
    // Expected: data directory "lp-data", no --phone, no --json; list: kind all, limit 50,
    // offset 0; search limit 50; add-text kind text; gen-library: no files, seed 42; changes
    // since 0 limit 100; serve: port 0, no bind, no peers; history list: empty query, limit
    // 50.
    #[test]
    fn defaults_of_every_command() {
        let c = parse(&["info"]).unwrap();
        // `LP_DIR` may be set in the environment of the test run; only check the default
        // when it is not.
        if std::env::var_os("LP_DIR").is_none() {
            assert_eq!(c.dir, PathBuf::from("lp-data"));
        }
        assert!(!c.phone && !c.json);

        match parse(&["list"]).unwrap().command {
            Command::List(a) => {
                assert!(matches!(a.kind, KindArg::All));
                assert_eq!((a.limit, a.offset), (50, 0));
                assert_eq!((a.q, a.collection), (None, None));
            }
            _ => panic!("not list"),
        }
        match parse(&["search", "x"]).unwrap().command {
            Command::Search { text, limit } => assert_eq!((text.as_str(), limit), ("x", 50)),
            _ => panic!("not search"),
        }
        match parse(&["add-text", "body"]).unwrap().command {
            Command::AddText {
                body,
                title,
                kind,
                collection,
                tags,
            } => {
                assert_eq!(body, "body");
                assert!(matches!(kind, TextKind::Text));
                assert_eq!((title, collection, tags.len()), (None, None, 0));
            }
            _ => panic!("not add-text"),
        }
        match parse(&["gen-library", "--count", "5"]).unwrap().command {
            Command::GenLibrary { count, files, seed } => {
                assert_eq!((count, files, seed), (5, 0, 42))
            }
            _ => panic!("not gen-library"),
        }
        match parse(&["changes"]).unwrap().command {
            Command::Changes { since, limit } => assert_eq!((since, limit), (0, 100)),
            _ => panic!("not changes"),
        }
        match parse(&["serve"]).unwrap().command {
            Command::Serve {
                port,
                bind,
                peers,
                until_stdin_closes,
                issue_device_code,
            } => {
                assert_eq!((port, bind, peers.len()), (0, None, 0));
                assert!(!until_stdin_closes && !issue_device_code);
            }
            _ => panic!("not serve"),
        }
        match parse(&["history", "list"]).unwrap().command {
            Command::History(HistoryCmd::List { q, limit }) => {
                assert_eq!((q.as_str(), limit), ("", 50))
            }
            _ => panic!("not history list"),
        }
    }

    // Case: global flags before and after the subcommand; repeated options.
    // Expected: `--dir`, `--json` and `--phone` are accepted in either place; `--tag` and
    // `--peer` collect every occurrence in order; several ids are collected in order.
    #[test]
    fn global_flags_and_repeated_options() {
        let c = parse(&["--dir", "/x", "--json", "--phone", "info"]).unwrap();
        assert_eq!(c.dir, PathBuf::from("/x"));
        assert!(c.json && c.phone);
        let c = parse(&["info", "--dir", "/y", "--json", "--phone"]).unwrap();
        assert_eq!(c.dir, PathBuf::from("/y"));
        assert!(c.json && c.phone);

        match parse(&["add-text", "b", "--tag", "x", "--tag", "y"])
            .unwrap()
            .command
        {
            Command::AddText { tags, .. } => assert_eq!(tags, ["x", "y"]),
            _ => panic!(),
        }
        match parse(&["serve", "--peer", "a:1", "--peer", "b:2", "--port", "65535"])
            .unwrap()
            .command
        {
            Command::Serve { peers, port, .. } => {
                assert_eq!(peers, ["a:1", "b:2"]);
                assert_eq!(port, 65535);
            }
            _ => panic!(),
        }
        match parse(&["delete", "a", "b", "c"]).unwrap().command {
            Command::Delete { ids } => assert_eq!(ids, ["a", "b", "c"]),
            _ => panic!(),
        }
    }

    // Case: command lines clap must refuse.
    // Expected: each fails to parse with the clap error kind in the row.
    #[test]
    fn rejected_command_lines() {
        use clap::error::ErrorKind as K;
        let rows: Vec<(&[&str], K)> = vec![
            (&[], K::DisplayHelpOnMissingArgumentOrSubcommand),
            (&["frobnicate"], K::InvalidSubcommand),
            (&["info", "--nope"], K::UnknownArgument),
            (&["init"], K::MissingRequiredArgument),
            (&["show"], K::MissingRequiredArgument),
            (&["join", "h:1"], K::MissingRequiredArgument),
            (&["passwd"], K::MissingRequiredArgument),
            (&["group", "create"], K::MissingRequiredArgument),
            (&["gen-library"], K::MissingRequiredArgument),
            (&["add-text", "b", "--kind", "image"], K::InvalidValue),
            (&["list", "--kind", "videos"], K::InvalidValue),
            (&["list", "--limit", "many"], K::ValueValidation),
            (&["list", "--limit", "-1"], K::UnknownArgument),
            (&["serve", "--port", "65536"], K::ValueValidation),
            (&["serve", "--bind", "not-an-ip"], K::ValueValidation),
            (&["changes", "--since", "x"], K::ValueValidation),
            (&["collection"], K::DisplayHelpOnMissingArgumentOrSubcommand),
            (&["history", "star"], K::MissingRequiredArgument),
            (&["--help"], K::DisplayHelp),
            (&["--version"], K::DisplayVersion),
            (&["serve", "--help"], K::DisplayHelp),
        ];
        for (args, kind) in rows {
            match parse(args) {
                Ok(_) => panic!("{args:?} should not parse"),
                Err(e) => assert_eq!(e.kind(), kind, "{args:?}"),
            }
        }
    }

    // Case: the text of `lp --help` and `lp serve --help` / `lp group create --help`.
    // Expected: the top-level help names every command; flags meant only for scripts and
    // tests (`--until-stdin-closes`, `--insecure-test-kdf`) are hidden.
    #[test]
    fn help_lists_commands_and_hides_test_flags() {
        use clap::CommandFactory;
        let top = Cli::command().render_long_help().to_string();
        for cmd in [
            "init",
            "info",
            "add-text",
            "import",
            "list",
            "search",
            "show",
            "edit",
            "tag",
            "pin",
            "move",
            "delete",
            "restore",
            "purge",
            "trash",
            "collection",
            "history",
            "gen-library",
            "bench",
            "report",
            "duplicates",
            "maintenance",
            "serve",
            "group",
            "join",
            "members",
            "remove",
            "status",
            "passwd",
            "changes",
        ] {
            assert!(
                top.lines().any(|l| l.trim_start().starts_with(cmd)),
                "`{cmd}` missing from --help"
            );
        }
        for flag in ["--dir", "--phone", "--json"] {
            assert!(top.contains(flag), "{flag}");
        }
        let mut cmd = Cli::command();
        let serve = cmd
            .find_subcommand_mut("serve")
            .unwrap()
            .render_long_help()
            .to_string();
        assert!(serve.contains("--port") && serve.contains("--peer") && serve.contains("--bind"));
        assert!(serve.contains("--issue-device-code"));
        assert!(!serve.contains("--until-stdin-closes"));
        let create = cmd
            .find_subcommand_mut("group")
            .unwrap()
            .find_subcommand_mut("create")
            .unwrap()
            .render_long_help()
            .to_string();
        assert!(create.contains("--password"));
        assert!(!create.contains("--insecure-test-kdf"));
    }
}
