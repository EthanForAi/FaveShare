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
#[command(name = "lp", about = "FaveShare command-line tool", version)]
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
    /// Remove a device from the group (id, id prefix or name).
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
                let r = sync::resolve_device(&node, device)
                    .and_then(|d| node.remove_member(&d).map(|_| d));
                node.shutdown().await;
                let d = r?;
                out(
                    &cli,
                    json!({"removed": d.to_hex(), "password_change_recommended": true}),
                    || format!("removed {d}; change the group password with `lp passwd`"),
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
