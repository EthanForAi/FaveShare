//! Every library, collection, history and tooling subcommand of `lp`: output in JSON and text
//! mode, exit codes, bad arguments and unknown ids. (Sync commands: `sync_commands.rs`.)

mod common;

use common::*;
use serde_json::{json, Value};

fn data() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("data");
    (tmp, d)
}

fn unknown() -> String {
    "ab".repeat(16)
}

// ------------------------------------------------------------------ help, version, usage

// Case: `lp --help`, `lp -h`, `lp --version`, `lp help list` and `lp list --help`.
// Expected: exit code 0; help on standard output naming the tool, the commands and the
// options of `list`; the version line is "lp 0.1.0".
#[test]
fn help_and_version() {
    for args in [&["--help"][..], &["-h"]] {
        let r = lp_raw(args);
        assert_eq!(r.code, Some(0));
        assert!(
            r.stdout.contains("FaveShare command-line tool"),
            "{}",
            r.stdout
        );
        assert!(
            r.stdout.contains("Usage: lp [OPTIONS] <COMMAND>"),
            "{}",
            r.stdout
        );
        for cmd in ["add-text", "gen-library", "serve", "passwd"] {
            assert!(r.stdout.contains(cmd), "{cmd}");
        }
        assert_eq!(r.stderr, "");
    }
    let v = lp_raw(&["--version"]);
    assert_eq!((v.code, v.stdout.trim()), (Some(0), "lp 0.1.0"));
    for args in [&["help", "list"][..], &["list", "--help"]] {
        let r = lp_raw(args);
        assert_eq!(r.code, Some(0));
        for opt in ["--kind", "--collection", "--limit", "--offset", "--q"] {
            assert!(r.stdout.contains(opt), "{opt} in {args:?}");
        }
        assert!(r.stdout.contains("[default: 50]"));
    }
}

// Case: command lines with usage errors: no command, an unknown command, an unknown flag, a
// missing required option, a bad enum value, a bad number, a missing argument.
// Expected: exit code 2, nothing on standard output, a message on standard error (clap's
// "error:" / usage text), and no data directory is created.
#[test]
fn usage_errors_exit_with_2() {
    let (_tmp, d) = data();
    let rows: Vec<&[&str]> = vec![
        &[],
        &["frobnicate"],
        &["info", "--nope"],
        &["init"],
        &["show"],
        &["add-text", "body", "--kind", "image"],
        &["list", "--limit", "many"],
        &["list", "--kind", "videos"],
        &["serve", "--port", "65536"],
        &["serve", "--bind", "localhost"],
        &["join", "127.0.0.1:1"],
        &["passwd"],
        &["group", "create"],
        &["gen-library"],
        &["changes", "--since", "-1"],
    ];
    for args in rows {
        let r = lp_text(&d, args);
        assert_eq!(r.code, Some(2), "{args:?}: {r:?}");
        assert_eq!(r.stdout, "", "{args:?}");
        assert!(
            r.stderr.contains("Usage:") || r.stderr.contains("error:"),
            "{args:?}: {}",
            r.stderr
        );
    }
    assert!(
        !d.exists(),
        "a usage error must not create the data directory"
    );
}

// ------------------------------------------------------------------ init, info, --dir

// Case: `init` on a new directory (JSON and text), again with the same name, again with
// another name (unicode).
// Expected: JSON {device_id: 32 hex, name}; text "<device id> <name>"; the device id never
// changes; a different name renames the device; `info` shows the latest name.
#[test]
fn init_creates_and_renames() {
    let (_tmp, d) = data();
    let first = ok(&d, &["init", "--name", "Test Mac"]);
    let id = first["device_id"].as_str().unwrap().to_string();
    assert!(is_hex(&id, 32), "{id}");
    assert_eq!(first, json!({"device_id": id, "name": "Test Mac"}));
    assert!(d.is_dir());
    assert_eq!(
        ok_text(&d, &["init", "--name", "Test Mac"]),
        format!("{id} Test Mac")
    );
    assert_eq!(
        ok(&d, &["init", "--name", "书房的 Mac 🖥"]),
        json!({"device_id": id, "name": "书房的 Mac 🖥"})
    );
    assert_eq!(ok(&d, &["info"])["name"], "书房的 Mac 🖥");
    assert_eq!(ok(&d, &["info"])["device_id"], id.as_str());
}

// Case: `info` on a directory that does not exist yet (no `init`), in JSON and text mode.
// Expected: (characterization) the directory is created as an empty library named "lp-cli";
// JSON has exactly device_id, name, favorites, unsorted, trash, history, current_seq (all
// counts 0); text mode prints the same object as indented JSON.
#[test]
fn info_on_a_missing_directory_creates_an_empty_library() {
    let (_tmp, d) = data();
    let v = ok(&d, &["info"]);
    assert!(d.is_dir());
    let id = v["device_id"].as_str().unwrap().to_string();
    assert!(is_hex(&id, 32));
    assert_eq!(
        v,
        json!({
            "device_id": id, "name": "lp-cli", "favorites": 0, "unsorted": 0, "trash": 0,
            "history": 0, "current_seq": 0,
        })
    );
    let text = ok_text(&d, &["info"]);
    assert!(text.starts_with("{\n  "), "indented JSON: {text}");
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), v);
}

// Case: the data directory given by `LP_DIR`, by `--dir`, and by both.
// Expected: `LP_DIR` is used when `--dir` is absent; `--dir` wins when both are given;
// without either the default is `./lp-data` in the current directory.
#[test]
fn data_directory_from_env_flag_and_default() {
    let tmp = tempfile::tempdir().unwrap();
    let (env_dir, flag_dir) = (tmp.path().join("env"), tmp.path().join("flag"));
    ok(&env_dir, &["init", "--name", "Env"]);
    ok(&flag_dir, &["init", "--name", "Flag"]);
    let run = |with_flag: bool| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_lp"));
        c.env("LP_DIR", &env_dir).arg("--json");
        if with_flag {
            c.arg("--dir").arg(&flag_dir);
        }
        finish(c.arg("info")).json()["name"].clone()
    };
    assert_eq!(run(false), "Env");
    assert_eq!(run(true), "Flag");

    let cwd = tmp.path().join("cwd");
    std::fs::create_dir_all(&cwd).unwrap();
    let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_lp"));
    c.env_remove("LP_DIR")
        .current_dir(&cwd)
        .args(["--json", "info"]);
    assert_eq!(finish(&mut c).json()["name"], "lp-cli");
    assert!(cwd.join("lp-data").is_dir());
}

// ------------------------------------------------------------------ favorites

// Case: `add-text` with each kind, a title, tags, a collection by name (other case) and by
// id; then `show` in JSON and text mode.
// Expected: JSON {id}; text mode prints only the id; `show` reports kind, title, body, tags
// (sorted), the collection id, not pinned, no file, not deleted, 0 conflicts and this
// device as origin.
#[test]
fn add_text_and_show() {
    let (_tmp, d) = data();
    let device = ok(&d, &["init", "--name", "Mac"])["device_id"].clone();
    let work = id_of(&ok(&d, &["collection", "add", "Work"]));
    let note = id_of(&ok(
        &d,
        &[
            "add-text",
            "季度销售报告 for Q3",
            "--title",
            "Q3 报告",
            "--collection",
            "wORK",
            "--tag",
            "sales",
            "--tag",
            "报告",
        ],
    ));
    assert!(is_hex(&note, 32));
    let link = ok_text(
        &d,
        &[
            "add-text",
            "https://example.com/a",
            "--kind",
            "link",
            "--collection",
            &work,
        ],
    );
    assert!(is_hex(&link, 32), "text mode prints the id only: {link}");
    let code = id_of(&ok(&d, &["add-text", "fn main() {}", "--kind", "code"]));

    let s = ok(&d, &["show", &note]);
    assert_eq!(s["id"], note.as_str());
    assert_eq!(s["kind"], "text");
    assert_eq!(s["title"], "Q3 报告");
    assert_eq!(s["body"], "季度销售报告 for Q3");
    assert_eq!(s["notes"], "");
    assert_eq!(s["tags"], json!(["sales", "报告"]));
    assert_eq!(s["collection"], work.as_str());
    assert_eq!(s["pinned"], false);
    assert_eq!(s["local_state"], "none");
    assert_eq!(s["file_path"], Value::Null);
    assert_eq!(s["keep_offline"], false);
    assert_eq!(s["deleted_ms"], Value::Null);
    assert_eq!(s["conflicts"], 0);
    assert_eq!(s["origin_device"], device);
    assert_eq!(ok(&d, &["show", &link])["kind"], "link");
    assert_eq!(ok(&d, &["show", &link])["collection"], work.as_str());
    assert_eq!(ok(&d, &["show", &code])["kind"], "code");
    assert_eq!(ok(&d, &["show", &code])["collection"], Value::Null);
    let text = ok_text(&d, &["show", &note]);
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), s);
}

// Case: commands that name something that does not exist or is malformed.
// Expected: a malformed id → exit 2 with "error: invalid input: not an id: <x>"; a
// well-formed unknown id → exit 3 with "error: not found: …"; an unknown collection name →
// exit 3 "error: not found: collection <name>"; an empty body → exit 2; nothing printed on
// standard output; the library is unchanged.
#[test]
fn unknown_and_malformed_ids_have_distinct_exit_codes() {
    let (_tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    let u = unknown();
    for args in [
        &["show", "nope"][..],
        &["edit", "nope", "--title", "t"],
        &["tag", "nope", "x"],
        &["pin", "nope"],
        &["move", "nope"],
        &["delete", "nope"],
        &["restore", "nope"],
        &["purge", "nope"],
        &["history", "star", "nope"],
        &["history", "pin", "nope"],
        &["history", "remove", "nope"],
    ] {
        assert_eq!(
            fails(&d, args, 2),
            "error: invalid input: not an id: nope",
            "{args:?}"
        );
    }
    for args in [
        &["show", &u][..],
        &["edit", &u, "--title", "t"],
        &["tag", &u, "x"],
        &["pin", &u],
        &["history", "star", &u],
        &["history", "pin", &u],
    ] {
        let err = fails(&d, args, 3);
        assert!(err.starts_with("error: not found: "), "{args:?}: {err}");
    }
    for args in [
        &["add-text", "b", "--collection", "Nope"][..],
        &["list", "--collection", "Nope"],
        &["move", &u, "--to", "Nope"],
        &["collection", "rename", "Nope", "x"],
        &["collection", "delete", "Nope"],
        &["collection", "add", "Sub", "--parent", "Nope"],
        &["import", "/etc/hosts", "--collection", "Nope"],
    ] {
        assert_eq!(
            fails(&d, args, 3),
            "error: not found: collection Nope",
            "{args:?}"
        );
    }
    let err = fails(&d, &["add-text", "   "], 2);
    assert!(err.starts_with("error: invalid input: "), "{err}");
    let err = fails(&d, &["collection", "add", " "], 2);
    assert!(err.starts_with("error: invalid input: "), "{err}");
    let info = ok(&d, &["info"]);
    assert_eq!(
        (&info["favorites"], &info["current_seq"]),
        (&json!(0), &json!(0))
    );
}

// Case: `list` over a small mixed library with every option: no option, `--kind` of each
// value, `-q` / `--q`, `--collection <name>`, `--collection unsorted`, `--limit`,
// `--offset`; and the text format with a pinned favorite and a file.
// Expected: the row counts in each case; JSON rows carry the 14 summary keys; text rows are
// "<id> <*| > <kind> <title>" with " (<n> B)" appended for files and "*" for pinned ones,
// pinned first.
#[test]
fn list_options_and_formats() {
    let (tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    ok(&d, &["collection", "add", "Work"]);
    let a = id_of(&ok(&d, &["add-text", "alpha note", "--collection", "Work"]));
    let b = id_of(&ok(&d, &["add-text", "beta note"]));
    let l = id_of(&ok(
        &d,
        &["add-text", "https://example.com", "--kind", "link"],
    ));
    let c = id_of(&ok(&d, &["add-text", "let x = 1;", "--kind", "code"]));
    let f = tmp.path().join("photo.png");
    std::fs::write(&f, vec![1u8; 2048]).unwrap();
    let img = id_of(&ok(&d, &["import", f.to_str().unwrap()]));
    let g = tmp.path().join("doc.pdf");
    std::fs::write(&g, vec![2u8; 100]).unwrap();
    let pdf = id_of(&ok(&d, &["import", g.to_str().unwrap()]));

    let n = |args: &[&str]| ok(&d, args).as_array().unwrap().len();
    assert_eq!(n(&["list"]), 6);
    assert_eq!(n(&["list", "--kind", "all"]), 6);
    assert_eq!(n(&["list", "--kind", "text"]), 3, "text and code");
    assert_eq!(n(&["list", "--kind", "links"]), 1);
    assert_eq!(n(&["list", "--kind", "images"]), 1);
    assert_eq!(n(&["list", "--kind", "files"]), 1);
    assert_eq!(n(&["list", "-q", "alpha"]), 1);
    assert_eq!(n(&["list", "--q", "note"]), 2);
    assert_eq!(n(&["list", "--q", "zzz-nothing"]), 0);
    assert_eq!(n(&["list", "--collection", "work"]), 1);
    assert_eq!(n(&["list", "--collection", "UNSORTED"]), 5);
    assert_eq!(n(&["list", "--limit", "4"]), 4);
    assert_eq!(n(&["list", "--limit", "4", "--offset", "4"]), 2);
    assert_eq!(n(&["list", "--offset", "6"]), 0);
    assert_eq!(n(&["list", "--limit", "0"]), 0);

    let rows = ok(&d, &["list", "--kind", "images"]);
    let row = &rows[0];
    assert_eq!(row.as_object().unwrap().len(), 14);
    assert_eq!(row["id"], img.as_str());
    assert_eq!(row["kind"], "image");
    assert_eq!(row["filename"], "photo.png");
    assert_eq!(row["byte_size"], 2048);
    assert_eq!(row["local_state"], "local");
    assert_eq!(row["asset"].as_str().map(str::len), Some(64));

    ok(&d, &["pin", &pdf]);
    let text = ok_text(&d, &["list"]);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines.len(), 6);
    assert_eq!(lines[0], format!("{pdf} * file  doc.pdf (100 B)"));
    assert!(
        lines.contains(&format!("{img}   image photo.png (2048 B)").as_str()),
        "{text}"
    );
    assert!(
        lines.contains(&format!("{a}   text  alpha note").as_str()),
        "{text}"
    );
    assert!(
        lines.contains(&format!("{l}   link  https://example.com").as_str()),
        "{text}"
    );
    assert!(
        lines.contains(&format!("{c}   code  let x = 1;").as_str()),
        "{text}"
    );
    assert!(lines.iter().any(|x| x.starts_with(&b)));
    assert_eq!(ok_text(&d, &["list", "--q", "zzz-nothing"]), "");
}

// Case: `search` in JSON and text mode, with `--limit`.
// Expected: matching rows (Chinese and Latin), at most `--limit`; text mode prints the rows
// to standard output and "<n> results in <t> ms" to standard error; JSON mode prints nothing
// to standard error.
#[test]
fn search_output() {
    let (_tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    for body in ["销售报告 one", "销售报告 two", "something else"] {
        ok(&d, &["add-text", body]);
    }
    assert_eq!(ok(&d, &["search", "销售"]).as_array().unwrap().len(), 2);
    assert_eq!(
        ok(&d, &["search", "销售", "--limit", "1"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(ok(&d, &["search", "nothing-matches"]), json!([]));
    let j = lp_json(&d, &["search", "销售"]);
    assert_eq!(j.stderr, "");
    let t = lp_text(&d, &["search", "something"]);
    assert_eq!(t.code, Some(0));
    assert_eq!(t.stdout.lines().count(), 1);
    assert!(t.stdout.contains("something else"));
    assert!(
        t.stderr.starts_with("1 results in ") && t.stderr.trim_end().ends_with(" ms"),
        "{}",
        t.stderr
    );
}

// Case: `edit` (title, body, notes separately and together), `tag` (replace, clear), `pin`
// and `pin --off`, `move --to` and `move` without `--to`.
// Expected: each prints nothing and exits 0; `show` reflects exactly the change asked for
// and leaves the other fields alone.
#[test]
fn edit_tag_pin_move() {
    let (_tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    let work = id_of(&ok(&d, &["collection", "add", "Work"]));
    let id = id_of(&ok(
        &d,
        &[
            "add-text",
            "body one",
            "--title",
            "Title one",
            "--tag",
            "old",
        ],
    ));
    let other = id_of(&ok(&d, &["add-text", "second"]));
    let show = || ok(&d, &["show", &id]);

    for (args, text) in [
        (vec!["edit", &id, "--title", "Title two"], ""),
        (vec!["edit", &id, "--notes", "备注 📝"], ""),
        (vec!["edit", &id, "--body", "body two"], ""),
    ] {
        assert_eq!(ok_text(&d, &args), text);
    }
    let s = show();
    assert_eq!(
        (&s["title"], &s["body"], &s["notes"]),
        (&json!("Title two"), &json!("body two"), &json!("备注 📝"))
    );
    ok(
        &d,
        &[
            "edit", &id, "--title", "T3", "--body", "B3", "--notes", "N3",
        ],
    );
    let s = show();
    assert_eq!(
        (&s["title"], &s["body"], &s["notes"]),
        (&json!("T3"), &json!("B3"), &json!("N3"))
    );
    assert_eq!(
        ok(&d, &["edit", &id]),
        Value::Null,
        "nothing to change is not an error"
    );
    assert_eq!(show()["title"], "T3");

    assert_eq!(ok(&d, &["tag", &id, "b", "a", "#c"]), Value::Null);
    assert_eq!(show()["tags"], json!(["a", "b", "c"]));
    ok(&d, &["tag", &id]);
    assert_eq!(show()["tags"], json!([]));

    ok(&d, &["pin", &id]);
    assert_eq!(show()["pinned"], true);
    assert_eq!(ok(&d, &["list"])[0]["id"], id.as_str(), "pinned first");
    ok(&d, &["pin", &id, "--off"]);
    assert_eq!(show()["pinned"], false);

    ok(&d, &["move", &id, &other, "--to", "Work"]);
    assert_eq!(show()["collection"], work.as_str());
    assert_eq!(
        ok(&d, &["list", "--collection", &work])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    ok(&d, &["move", &id]);
    assert_eq!(show()["collection"], Value::Null);
    assert_eq!(
        ok(&d, &["list", "--collection", "unsorted"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
}

// Case: `delete`, `trash`, `restore` and `purge` with several ids, in JSON and text mode.
// Expected: deleted favorites leave `list` and appear in `trash` with 30 days left (JSON:
// id, kind, title, days_left; text: "<id> 30d  <title>"); `show` still works and has a
// deletion time; `restore` brings them back; `purge` removes them for good (`show` → exit
// 3); an empty trash prints `[]` / an empty line.
#[test]
fn delete_trash_restore_purge() {
    let (_tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    let a = id_of(&ok(&d, &["add-text", "alpha"]));
    let b = id_of(&ok(&d, &["add-text", "beta"]));
    assert_eq!(ok(&d, &["trash"]), json!([]));
    assert_eq!(ok_text(&d, &["trash"]), "");

    assert_eq!(ok(&d, &["delete", &a, &b]), Value::Null);
    assert_eq!(ok(&d, &["list"]), json!([]));
    let t = ok(&d, &["trash"]);
    let mut rows: Vec<Value> = t.as_array().unwrap().clone();
    rows.sort_by_key(|r| r["title"].as_str().unwrap().to_string());
    assert_eq!(
        rows,
        vec![
            json!({"id": a, "kind": "text", "title": "alpha", "days_left": 30}),
            json!({"id": b, "kind": "text", "title": "beta", "days_left": 30}),
        ]
    );
    let text = ok_text(&d, &["trash"]);
    let mut lines: Vec<&str> = text.lines().collect();
    lines.sort();
    let mut want = vec![format!("{a} 30d  alpha"), format!("{b} 30d  beta")];
    want.sort();
    assert_eq!(lines, want);
    assert!(ok(&d, &["show", &a])["deleted_ms"].as_u64().unwrap() > 1_600_000_000_000);
    let info = ok(&d, &["info"]);
    assert_eq!((&info["favorites"], &info["trash"]), (&json!(0), &json!(2)));

    ok(&d, &["restore", &a]);
    assert_eq!(ok(&d, &["list"]).as_array().unwrap().len(), 1);
    assert_eq!(ok(&d, &["show", &a])["deleted_ms"], Value::Null);
    ok(&d, &["purge", &b]);
    assert_eq!(ok(&d, &["trash"]), json!([]));
    assert_eq!(
        fails(&d, &["show", &b], 3),
        format!("error: not found: favorite {b}")
    );
    // Purging a live favorite succeeds (exit 0, no output) and does not delete it.
    assert_eq!(ok(&d, &["purge", &a]), Value::Null);
    assert_eq!(ok(&d, &["show", &a])["title"], "alpha");
}

// ------------------------------------------------------------------ collections

// Case: `collection add` (top level, with `--parent` by name and by id), `list` (JSON and
// text), `rename` (by name and by id), `delete` and `delete --with-contents`.
// Expected: JSON rows {id, name, parent, count}; text rows "<id> <count right-aligned in 6>
// <name>"; rename changes the name only; deleting without contents moves the favorite to
// Unsorted; with contents it moves it to Recently Deleted.
#[test]
fn collection_commands() {
    let (_tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    assert_eq!(ok(&d, &["collection", "list"]), json!([]));
    let work = id_of(&ok(&d, &["collection", "add", "Work"]));
    let sub = ok_text(&d, &["collection", "add", "子文件夹", "--parent", "work"]);
    assert!(is_hex(&sub, 32));
    let deep = id_of(&ok(&d, &["collection", "add", "Deep", "--parent", &sub]));
    let in_work = id_of(&ok(&d, &["add-text", "in work", "--collection", "Work"]));
    let in_deep = id_of(&ok(&d, &["add-text", "in deep", "--collection", &deep]));

    let list = ok(&d, &["collection", "list"]);
    let by_id = |id: &str| -> Value {
        list.as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()
            .clone()
    };
    assert_eq!(
        by_id(&work),
        json!({"id": work, "name": "Work", "parent": null, "count": 1})
    );
    assert_eq!(
        by_id(&sub),
        json!({"id": sub, "name": "子文件夹", "parent": work, "count": 0})
    );
    assert_eq!(
        by_id(&deep),
        json!({"id": deep, "name": "Deep", "parent": sub, "count": 1})
    );
    let text = ok_text(&d, &["collection", "list"]);
    assert!(
        text.lines().any(|l| l == format!("{work}      1  Work")),
        "{text}"
    );
    assert!(
        text.lines().any(|l| l == format!("{sub}      0  子文件夹")),
        "{text}"
    );

    assert_eq!(
        ok(&d, &["collection", "rename", "WORK", "Office"]),
        Value::Null
    );
    ok(&d, &["collection", "rename", &deep, "Deeper"]);
    let names: Vec<String> = ok(&d, &["collection", "list"])
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["name"].as_str().unwrap().to_string())
        .collect();
    assert!(names.contains(&"Office".to_string()) && names.contains(&"Deeper".to_string()));
    assert!(!names.contains(&"Work".to_string()));

    ok(&d, &["collection", "delete", "Deeper", "--with-contents"]);
    assert!(ok(&d, &["show", &in_deep])["deleted_ms"].is_u64());
    ok(&d, &["collection", "delete", "Office"]);
    let s = ok(&d, &["show", &in_work]);
    assert_eq!(
        (&s["collection"], &s["deleted_ms"]),
        (&Value::Null, &Value::Null)
    );
}

// ------------------------------------------------------------------ import

// Case: `import` of a new file, the same file again (JSON and text), with a title and a
// collection; a missing file, a directory.
// Expected: JSON {id, already_in: null}; a repeat reports the collection of the first copy
// ("Unsorted" when it has none); text mode prints "<id>  (Already saved in <collection>)";
// a missing path or a directory fails with exit code 4 and
// "error: the original file is missing or unreadable"; nothing is created by a failure.
#[test]
fn import_outputs_and_errors() {
    let (tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    ok(&d, &["collection", "add", "Docs"]);
    let f = tmp.path().join("Price list.pdf");
    std::fs::write(&f, b"%PDF price list").unwrap();
    let f_s = f.to_str().unwrap();

    let first = ok(&d, &["import", f_s]);
    let id = id_of(&first);
    assert_eq!(first, json!({"id": id, "already_in": null}));
    let s = ok(&d, &["show", &id]);
    assert_eq!(s["filename"], "Price list.pdf");
    assert_eq!(s["byte_size"], 15);
    assert_eq!(s["local_state"], "local");
    assert_eq!(
        std::fs::read(s["file_path"].as_str().unwrap()).unwrap(),
        b"%PDF price list"
    );

    let again = ok(
        &d,
        &[
            "import",
            f_s,
            "--title",
            "Second copy",
            "--collection",
            "Docs",
        ],
    );
    assert_eq!(again["already_in"], "Unsorted");
    assert_eq!(ok(&d, &["show", &id_of(&again)])["title"], "Second copy");
    let text = ok_text(&d, &["import", f_s]);
    let (new_id, hint) = text.split_once("  ").expect("id and hint");
    assert!(is_hex(new_id, 32), "{text}");
    assert!(
        hint == "(Already saved in Unsorted)" || hint == "(Already saved in Docs)",
        "{text}"
    );
    let g = tmp.path().join("new.bin");
    std::fs::write(&g, b"other bytes").unwrap();
    let plain = ok_text(&d, &["import", g.to_str().unwrap()]);
    assert!(is_hex(&plain, 32), "a new file prints only its id: {plain}");

    let before = ok(&d, &["info"])["favorites"].clone();
    for bad in ["/nonexistent/x.mov", tmp.path().to_str().unwrap()] {
        assert_eq!(
            fails(&d, &["import", bad], 4),
            "error: the original file is missing or unreadable",
            "{bad}"
        );
    }
    assert_eq!(ok(&d, &["info"])["favorites"], before);
}

// ------------------------------------------------------------------ history

// Case: `history add` in every form (text, `--link`, `--code`, `--file`, `--image` png and
// jpg, `--app`), a repeat, no content at all, a missing image; `history list` (JSON, text,
// `-q`, `--limit`).
// Expected: each add prints {id}; an immediate repeat prints {id: null} / "(repeat of the
// latest clip)"; no content → exit 2 "error: invalid input: text, --file or --image
// required"; a missing image → exit 4; the list has kind, text, pinned, copied_ms,
// byte_size, stored_as, source_missing and favorited_as per clip; a file clip is a
// Reference named after the file; an image is a cached copy.
#[test]
fn history_add_and_list() {
    let (tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    let file = tmp.path().join("Report.pdf");
    std::fs::write(&file, b"pdf").unwrap();
    let png = tmp.path().join("shot.PNG");
    std::fs::write(&png, [0x89, b'P', b'N', b'G']).unwrap();
    let jpg = tmp.path().join("photo.jpg");
    std::fs::write(&jpg, [0xff, 0xd8, 0xff]).unwrap();

    let text = id_of(&ok(
        &d,
        &["history", "add", "copied text", "--app", "com.apple.Notes"],
    ));
    assert_eq!(
        ok(&d, &["history", "add", "copied text"]),
        json!({"id": null})
    );
    assert_eq!(
        ok_text(&d, &["history", "add", "copied text"]),
        "(repeat of the latest clip)"
    );
    let link = id_of(&ok(&d, &["history", "add", "https://a.example", "--link"]));
    let code = id_of(&ok(&d, &["history", "add", "x = 1", "--code"]));
    let f = id_of(&ok(
        &d,
        &["history", "add", "--file", file.to_str().unwrap()],
    ));
    let p = id_of(&ok(
        &d,
        &["history", "add", "--image", png.to_str().unwrap()],
    ));
    let j = ok_text(&d, &["history", "add", "--image", jpg.to_str().unwrap()]);
    assert!(is_hex(&j, 32));

    assert_eq!(
        fails(&d, &["history", "add"], 2),
        "error: invalid input: text, --file or --image required"
    );
    assert_eq!(
        fails(&d, &["history", "add", "--image", "/nonexistent.png"], 4),
        "error: the original file is missing or unreadable"
    );

    let list = ok(&d, &["history", "list"]);
    assert_eq!(list.as_array().unwrap().len(), 6);
    let by = |id: &str| -> Value {
        list.as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == id)
            .unwrap()
            .clone()
    };
    let t = by(&text);
    assert_eq!(t.as_object().unwrap().len(), 9);
    assert_eq!(
        (&t["kind"], &t["text"]),
        (&json!("text"), &json!("copied text"))
    );
    assert_eq!(t["stored_as"], "Text { bytes: 11 }");
    assert_eq!(
        (&t["pinned"], &t["source_missing"], &t["favorited_as"]),
        (&json!(false), &json!(false), &Value::Null)
    );
    assert!(t["copied_ms"].as_u64().unwrap() > 1_600_000_000_000);
    assert_eq!(by(&link)["kind"], "link");
    assert_eq!(by(&code)["kind"], "code");
    assert_eq!(
        (&by(&f)["text"], &by(&f)["stored_as"]),
        (&json!("Report.pdf"), &json!("Reference"))
    );
    assert_eq!(by(&p)["kind"], "image");
    assert_eq!(by(&p)["stored_as"], "CachedCopy { bytes: 4 }");
    assert_eq!(by(&j)["stored_as"], "CachedCopy { bytes: 3 }");

    assert_eq!(
        ok(&d, &["history", "list", "-q", "report"])
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        ok(&d, &["history", "list", "--limit", "2"])
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let text_list = ok_text(&d, &["history", "list", "-q", "copied"]);
    assert_eq!(text_list, format!("{text}    text  copied text"));
}

// Case: `history star` (text, a file by its recorded path, a file with `--path`), `history
// pin` / `--off`, `history remove`, `history clear` (JSON and text).
// Expected: star prints the new favorite's id and the clip then shows `favorited_as`;
// starring a file clip whose file is gone fails with exit 4; a pinned clip is listed first,
// marked "*" in text mode, and survives `clear`; `clear` prints {removed: n} / "removed n".
#[test]
fn history_star_pin_remove_clear() {
    let (tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    let file = tmp.path().join("Report.pdf");
    std::fs::write(&file, b"pdf bytes").unwrap();
    let gone = tmp.path().join("gone.pdf");
    std::fs::write(&gone, b"x").unwrap();
    let a = id_of(&ok(&d, &["history", "add", "first clip"]));
    let b = id_of(&ok(&d, &["history", "add", "second clip"]));
    let f = id_of(&ok(
        &d,
        &["history", "add", "--file", file.to_str().unwrap()],
    ));
    let g = id_of(&ok(
        &d,
        &["history", "add", "--file", gone.to_str().unwrap()],
    ));
    std::fs::remove_file(&gone).unwrap();

    let fav = id_of(&ok(&d, &["history", "star", &a]));
    assert_eq!(ok(&d, &["show", &fav])["body"], "first clip");
    let listed = ok(&d, &["history", "list", "-q", "first"]);
    assert_eq!(listed[0]["favorited_as"], fav.as_str());
    let text = ok_text(&d, &["history", "list", "-q", "first"]);
    assert_eq!(text, format!("{a}  ★ text  first clip"));

    let file_fav = ok_text(&d, &["history", "star", &f]);
    assert!(is_hex(&file_fav, 32));
    assert_eq!(ok(&d, &["show", &file_fav])["filename"], "Report.pdf");
    assert_eq!(
        fails(&d, &["history", "star", &g], 4),
        "error: the original file is missing or unreadable"
    );
    let rescued = id_of(&ok(
        &d,
        &["history", "star", &g, "--path", file.to_str().unwrap()],
    ));
    assert_eq!(ok(&d, &["show", &rescued])["byte_size"], 9);

    assert_eq!(ok(&d, &["history", "pin", &b]), Value::Null);
    assert_eq!(ok(&d, &["history", "list"])[0]["id"], b.as_str());
    assert!(ok_text(&d, &["history", "list"])
        .lines()
        .next()
        .unwrap()
        .starts_with(&format!("{b} * ")));
    assert_eq!(ok(&d, &["history", "remove", &f, &g]), Value::Null);
    assert_eq!(ok(&d, &["history", "list"]).as_array().unwrap().len(), 2);
    assert_eq!(ok(&d, &["history", "clear"]), json!({"removed": 1}));
    assert_eq!(
        ok(&d, &["history", "list"]).as_array().unwrap().len(),
        1,
        "the pinned clip stays"
    );
    ok(&d, &["history", "pin", &b, "--off"]);
    assert_eq!(ok_text(&d, &["history", "clear"]), "removed 1");
    assert_eq!(ok_text(&d, &["history", "clear"]), "removed 0");
    assert_eq!(
        ok(&d, &["show", &fav])["body"],
        "first clip",
        "favorites are untouched"
    );
    assert_eq!(ok(&d, &["info"])["history"], 0);
}

// ------------------------------------------------------------------ tooling

// Case: `gen-library` twice with the same seed in two directories, once with another seed,
// with and without `--files`; text output.
// Expected: {created: count + files, ms}; the same seed gives the same titles in the same
// order; another seed gives different ones; `info` counts match; text mode prints "created
// <n> favorites in <t> ms".
#[test]
fn gen_library_is_deterministic_per_seed() {
    let tmp = tempfile::tempdir().unwrap();
    let (a, b, c) = (
        tmp.path().join("a"),
        tmp.path().join("b"),
        tmp.path().join("c"),
    );
    let titles = |d: &std::path::Path| -> Vec<String> {
        let mut v: Vec<String> = ok(d, &["list", "--limit", "500"])
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["title"].as_str().unwrap().to_string())
            .collect();
        v.sort();
        v
    };
    let g = ok(&a, &["gen-library", "--count", "60", "--seed", "7"]);
    assert_eq!(g["created"], 60);
    assert!(g["ms"].is_u64());
    assert_eq!(g.as_object().unwrap().len(), 2);
    ok(&b, &["gen-library", "--count", "60", "--seed", "7"]);
    ok(&c, &["gen-library", "--count", "60", "--seed", "8"]);
    assert_eq!(ok(&a, &["info"])["favorites"], 60);
    assert_eq!(titles(&a), titles(&b));
    assert_ne!(titles(&a), titles(&c));

    let text = ok_text(&a, &["gen-library", "--count", "5", "--files", "2"]);
    assert!(
        text.starts_with("created 7 favorites in ") && text.ends_with(" ms"),
        "{text}"
    );
    assert_eq!(ok(&a, &["info"])["favorites"], 67);
    assert_eq!(
        ok(&a, &["list", "--kind", "text", "--limit", "500"])
            .as_array()
            .unwrap()
            .len()
            + ok(&a, &["list", "--kind", "links", "--limit", "500"])
                .as_array()
                .unwrap()
                .len()
            + ok(&a, &["list", "--kind", "images", "--limit", "500"])
                .as_array()
                .unwrap()
                .len()
            + ok(&a, &["list", "--kind", "files", "--limit", "500"])
                .as_array()
                .unwrap()
                .len(),
        67
    );
    assert_eq!(ok(&a, &["gen-library", "--count", "0"])["created"], 0);
}

// Case: `bench` with explicit queries (JSON and text) and with none.
// Expected: one row per query in the order given: {query, hits, ms}; `hits` is the number of
// matches; text rows are "<query> <hits> hits <t> ms"; with no query the built-in set of 8
// is used.
#[test]
fn bench_output() {
    let (_tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    for body in ["invoice 1", "invoice 2", "报告"] {
        ok(&d, &["add-text", body]);
    }
    let rows = ok(&d, &["bench", "invoice", "报告", "nothing-here"]);
    let rows = rows.as_array().unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| (r["query"].clone(), r["hits"].clone()))
            .collect::<Vec<_>>(),
        vec![
            (json!("invoice"), json!(2)),
            (json!("报告"), json!(1)),
            (json!("nothing-here"), json!(0)),
        ]
    );
    assert!(rows
        .iter()
        .all(|r| r["ms"].is_f64() && r.as_object().unwrap().len() == 3));
    let text = ok_text(&d, &["bench", "invoice"]);
    let parts: Vec<&str> = text.split_whitespace().collect();
    assert_eq!(parts.len(), 5, "{text}");
    assert_eq!(
        (parts[0], parts[1], parts[2], parts[4]),
        ("invoice", "2", "hits", "ms")
    );
    assert_eq!(ok(&d, &["bench"]).as_array().unwrap().len(), 8);
}

// Case: `report`, `duplicates`, `maintenance` and `changes` on a small library.
// Expected: `report` has the six byte counters (the imported file counted under
// favorites_bytes); `duplicates` lists one group for two identical notes (JSON: key, title,
// ids; text: "2 × <title>"); `maintenance` prints its three counters, all 0 here;
// `changes` pages through the change log: with `--limit 2` it reports `more: true` and a
// `last_seq` to continue from, and from the end it is empty with `more: false`.
#[test]
fn report_duplicates_maintenance_changes() {
    let (tmp, d) = data();
    ok(&d, &["init", "--name", "Mac"]);
    let a = id_of(&ok(&d, &["add-text", "Meeting at 10"]));
    let b = id_of(&ok(&d, &["add-text", "meeting at 10 "]));
    ok(&d, &["collection", "add", "Work"]);
    let f = tmp.path().join("data.bin");
    std::fs::write(&f, vec![3u8; 5000]).unwrap();
    ok(&d, &["import", f.to_str().unwrap()]);

    let rep = ok(&d, &["report"]);
    assert_eq!(rep.as_object().unwrap().len(), 6);
    assert_eq!(rep["favorites_bytes"], 5000);
    assert_eq!(
        (
            &rep["trash_bytes"],
            &rep["partial_bytes"],
            &rep["history_cache_bytes"]
        ),
        (&json!(0), &json!(0), &json!(0))
    );
    assert!(rep["database_bytes"].as_u64().unwrap() > 0);
    assert!(rep["history_cache_limit_bytes"].as_u64().unwrap() > 0);
    assert_eq!(
        serde_json::from_str::<Value>(&ok_text(&d, &["report"])).unwrap()["favorites_bytes"],
        5000
    );

    let dups = ok(&d, &["duplicates"]);
    assert_eq!(dups.as_array().unwrap().len(), 1);
    let g = &dups[0];
    assert!(g["key"].as_str().unwrap().starts_with("text:"));
    let mut ids: Vec<String> = g["ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i.as_str().unwrap().to_string())
        .collect();
    ids.sort();
    let mut want = vec![a, b];
    want.sort();
    assert_eq!(ids, want);
    let text = ok_text(&d, &["duplicates"]);
    assert!(text.starts_with("2 × "), "{text}");

    assert_eq!(
        ok(&d, &["maintenance"]),
        json!({"trash_purged": 0, "clips_removed": 0, "assets_removed": 0})
    );
    assert!(ok_text(&d, &["maintenance"]).starts_with("MaintenanceReport {"));

    let seq = ok(&d, &["info"])["current_seq"].as_u64().unwrap();
    assert!(seq >= 4);
    let all = ok(&d, &["changes"]);
    assert_eq!(all["more"], false);
    assert_eq!(all["last_seq"], seq);
    let recs = all["records"].as_array().unwrap();
    assert_eq!(recs.len(), 4, "3 favorites and 1 collection");
    assert_eq!(recs.iter().filter(|r| r["kind"] == "favorite").count(), 3);
    assert_eq!(recs.iter().filter(|r| r["kind"] == "collection").count(), 1);
    assert!(recs.iter().all(|r| is_hex(r["id"].as_str().unwrap(), 32)));
    let page = ok(&d, &["changes", "--since", "0", "--limit", "2"]);
    assert_eq!(page["records"].as_array().unwrap().len(), 2);
    assert_eq!(page["more"], true);
    let next = page["last_seq"].as_u64().unwrap().to_string();
    let rest = ok(&d, &["changes", "--since", &next]);
    assert_eq!(rest["records"].as_array().unwrap().len(), 2);
    assert_eq!(rest["more"], false);
    let end = ok(&d, &["changes", "--since", &seq.to_string()]);
    assert_eq!(end["records"], json!([]));
    assert_eq!(end["more"], false);
}

// Case: the same library opened with `--phone`.
// Expected: the library commands work the same (the flag only selects the phone storage
// profile): favorites added without the flag are listed with it and the other way round.
#[test]
fn phone_flag_opens_the_same_library() {
    let (_tmp, d) = data();
    ok(&d, &["init", "--name", "Phone"]);
    let a = id_of(&ok(&d, &["add-text", "added as desktop"]));
    let b = id_of(&ok(&d, &["--phone", "add-text", "added as phone"]));
    assert_eq!(ok(&d, &["--phone", "list"]).as_array().unwrap().len(), 2);
    assert_eq!(ok(&d, &["show", &b])["body"], "added as phone");
    assert_eq!(ok(&d, &["--phone", "show", &a])["body"], "added as desktop");
    assert_eq!(ok(&d, &["--phone", "info"])["name"], "Phone");
}
