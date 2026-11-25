//! End-to-end tests of the `lp` binary.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn lp(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lp")).arg("--dir").arg(dir).arg("--json").args(args).output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn ok(dir: &Path, args: &[&str]) -> Value {
    let (success, out) = lp(dir, args);
    assert!(success, "lp {args:?} failed: {out}");
    if out.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&out).unwrap_or_else(|_| panic!("not json: {out}"))
    }
}

#[test]
fn end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("data");
    let init = ok(&d, &["init", "--name", "Test Mac"]);
    assert_eq!(init["name"], "Test Mac");

    let work = ok(&d, &["collection", "add", "Work"])["id"].as_str().unwrap().to_string();
    let a = ok(&d, &["add-text", "季度销售报告 for Q3", "--collection", "Work", "--tag", "sales"])["id"].as_str().unwrap().to_string();
    ok(&d, &["add-text", "https://example.com", "--kind", "link"]);

    let list = ok(&d, &["list"]);
    assert_eq!(list.as_array().unwrap().len(), 2);
    let in_work = ok(&d, &["list", "--collection", &work]);
    assert_eq!(in_work.as_array().unwrap().len(), 1);
    assert_eq!(ok(&d, &["search", "销售"]).as_array().unwrap().len(), 1);
    assert_eq!(ok(&d, &["search", "example"]).as_array().unwrap().len(), 1);
    let show = ok(&d, &["show", &a]);
    assert_eq!(show["tags"][0], "sales");

    // Import twice: stored once, hint names the collection.
    let f = tmp.path().join("doc.pdf");
    std::fs::write(&f, b"%PDF test").unwrap();
    let f_s = f.to_str().unwrap();
    ok(&d, &["import", f_s, "--collection", "Work"]);
    let second = ok(&d, &["import", f_s]);
    assert_eq!(second["already_in"], "Work");
    // Missing source fails with exit code 4 and creates nothing.
    let out = Command::new(env!("CARGO_BIN_EXE_lp")).arg("--dir").arg(&d).args(["import", "/nonexistent/x.mov"]).output().unwrap();
    assert_eq!(out.status.code(), Some(4));

    ok(&d, &["delete", &a]);
    assert_eq!(ok(&d, &["trash"]).as_array().unwrap()[0]["days_left"], 30);
    ok(&d, &["restore", &a]);
    assert!(ok(&d, &["trash"]).as_array().unwrap().is_empty());

    // History.
    let clip = ok(&d, &["history", "add", "copied text"])["id"].as_str().unwrap().to_string();
    assert!(ok(&d, &["history", "add", "copied text"])["id"].is_null(), "consecutive duplicate");
    let h = ok(&d, &["history", "list"]);
    assert_eq!(h.as_array().unwrap().len(), 1);
    let fav = ok(&d, &["history", "star", &clip])["id"].as_str().unwrap().to_string();
    assert_eq!(ok(&d, &["show", &fav])["body"], "copied text");
    ok(&d, &["history", "clear"]);
    assert_eq!(ok(&d, &["show", &fav])["body"], "copied text", "clearing history keeps favorites");

    let info = ok(&d, &["info"]);
    assert_eq!(info["favorites"], 5);
    assert_eq!(info["name"], "Test Mac");

    let gen = ok(&d, &["gen-library", "--count", "300", "--files", "3"]);
    assert_eq!(gen["created"], 303);
    assert_eq!(ok(&d, &["info"])["favorites"], 308);
    let bench = ok(&d, &["bench"]);
    assert!(!bench.as_array().unwrap().is_empty());
    let rep = ok(&d, &["report"]);
    assert!(rep["favorites_bytes"].as_u64().unwrap() > 0);
    let ch = ok(&d, &["changes", "--since", "0", "--limit", "5"]);
    assert_eq!(ch["more"], true);
    ok(&d, &["maintenance"]);
    ok(&d, &["duplicates"]);
}
