//! End-to-end tests of the `lp` binary.

use serde_json::Value;
use std::path::Path;
use std::process::Command;

fn lp(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_lp"))
        .arg("--dir")
        .arg(dir)
        .arg("--json")
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() {
        // Shown in the failure message of the caller's assert, so a CI log says why.
        eprintln!("lp {args:?} stderr: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    (out.status.success(), stdout)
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

// Case: run the lp CLI through init, collections, add/list/search/show, import, delete/restore, history, info, gen-library and reports.
// Expected: name "Test Mac"; 2 listed, 1 in Work; search finds 1 each for "销售" and "example"; tag "sales"; re-import says
// already_in "Work"; missing source exits with code 4; trash shows days_left 30 then empty after restore; a duplicate clip
// gives null id and history has 1; the starred clip keeps body "copied text" after history clear; info shows 5 favorites,
// then gen-library creates 303 and info shows 308; changes --limit 5 reports more true; the stored PDF's asset is the SHA-256
// of its bytes; bench prints one row per default query in order (invoice, report, 服务器, 销售报告, 销售, 菜, qu, 鲸鱼), each
// with the same hit count as `search <q> --limit 200` (销售报告 at least 1, 鲸鱼 0) and ms >= 0; maintenance reports exactly
// {trash_purged 0, clips_removed 0, assets_removed 0}, twice; duplicates lists exactly one group: key "asset:<pdf hash>",
// title "doc.pdf", ids [first import, second import].
#[test]
fn end_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    let d = tmp.path().join("data");
    let init = ok(&d, &["init", "--name", "Test Mac"]);
    assert_eq!(init["name"], "Test Mac");

    let work = ok(&d, &["collection", "add", "Work"])["id"]
        .as_str()
        .unwrap()
        .to_string();
    let a = ok(
        &d,
        &[
            "add-text",
            "季度销售报告 for Q3",
            "--collection",
            "Work",
            "--tag",
            "sales",
        ],
    )["id"]
        .as_str()
        .unwrap()
        .to_string();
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
    let first = ok(&d, &["import", f_s, "--collection", "Work"]);
    let second = ok(&d, &["import", f_s]);
    assert_eq!(second["already_in"], "Work");
    let pdf_ids: Vec<String> = [&first, &second]
        .iter()
        .map(|v| v["id"].as_str().unwrap().to_string())
        .collect();
    let pdf_asset = ok(&d, &["show", &pdf_ids[0]])["asset"]
        .as_str()
        .unwrap()
        .to_string();
    // SHA-256 of b"%PDF test".
    assert_eq!(
        pdf_asset,
        "bb094c25184067415837d8dc66cfa65366384a80625877252719369a2dc80575"
    );
    // Missing source fails with exit code 4 and creates nothing.
    let out = Command::new(env!("CARGO_BIN_EXE_lp"))
        .arg("--dir")
        .arg(&d)
        .args(["import", "/nonexistent/x.mov"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(4));

    ok(&d, &["delete", &a]);
    assert_eq!(ok(&d, &["trash"]).as_array().unwrap()[0]["days_left"], 30);
    ok(&d, &["restore", &a]);
    assert!(ok(&d, &["trash"]).as_array().unwrap().is_empty());

    // History.
    let clip = ok(&d, &["history", "add", "copied text"])["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        ok(&d, &["history", "add", "copied text"])["id"].is_null(),
        "consecutive duplicate"
    );
    let h = ok(&d, &["history", "list"]);
    assert_eq!(h.as_array().unwrap().len(), 1);
    let fav = ok(&d, &["history", "star", &clip])["id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(ok(&d, &["show", &fav])["body"], "copied text");
    ok(&d, &["history", "clear"]);
    assert_eq!(
        ok(&d, &["show", &fav])["body"],
        "copied text",
        "clearing history keeps favorites"
    );

    let info = ok(&d, &["info"]);
    assert_eq!(info["favorites"], 5);
    assert_eq!(info["name"], "Test Mac");

    let gen = ok(&d, &["gen-library", "--count", "300", "--files", "3"]);
    assert_eq!(gen["created"], 303);
    assert_eq!(ok(&d, &["info"])["favorites"], 308);
    let bench = ok(&d, &["bench"]);
    let rows = bench.as_array().unwrap();
    let queries = [
        "invoice",
        "report",
        "服务器",
        "销售报告",
        "销售",
        "菜",
        "qu",
        "鲸鱼",
    ];
    assert_eq!(rows.len(), queries.len(), "one row per default query");
    for (row, q) in rows.iter().zip(queries) {
        assert_eq!(row["query"], q);
        let hits = ok(&d, &["search", q, "--limit", "200"])
            .as_array()
            .unwrap()
            .len();
        assert_eq!(row["hits"].as_u64(), Some(hits as u64), "hits for {q}");
        let ms = row["ms"].as_f64().unwrap_or(-1.0);
        assert!(ms >= 0.0, "ms for {q}: {}", row["ms"]);
    }
    assert!(
        rows[3]["hits"].as_u64().unwrap() >= 1,
        "销售报告 finds the Q3 report"
    );
    assert_eq!(rows[7]["hits"], 0, "鲸鱼 is in no favorite");
    let rep = ok(&d, &["report"]);
    assert!(rep["favorites_bytes"].as_u64().unwrap() > 0);
    let ch = ok(&d, &["changes", "--since", "0", "--limit", "5"]);
    assert_eq!(ch["more"], true);
    // Nothing is due: the trash is empty, history was cleared, every stored file is in use.
    let maint = serde_json::json!({ "trash_purged": 0, "clips_removed": 0, "assets_removed": 0 });
    assert_eq!(ok(&d, &["maintenance"]), maint);
    // The PDF imported twice is the only probable duplicate.
    assert_eq!(
        ok(&d, &["duplicates"]),
        serde_json::json!([{
            "key": format!("asset:{pdf_asset}"),
            "title": "doc.pdf",
            "ids": pdf_ids,
        }])
    );
    // Maintenance changed nothing: running it again reports the same.
    assert_eq!(ok(&d, &["maintenance"]), maint);
}

/// A running `lp serve` process; stops when dropped (stdin closed, then killed if needed).
struct Serve {
    child: std::process::Child,
    port: u16,
    /// "Add my device" code, with `--issue-device-code`.
    device_code: Option<String>,
}

impl Serve {
    fn start(dir: &Path, extra: &[&str]) -> Serve {
        use std::io::BufRead;
        use std::process::Stdio;
        let mut child = Command::new(env!("CARGO_BIN_EXE_lp"))
            .arg("--dir")
            .arg(dir)
            .arg("--json")
            .args(["serve", "--bind", "127.0.0.1", "--until-stdin-closes"])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let mut lines = std::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let first: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
        let port = first["listening"].as_u64().unwrap() as u16;
        let device_code = first["device_code"].as_str().map(str::to_string);
        // Keep draining the event lines so the child never blocks on a full pipe.
        std::thread::spawn(move || for _ in lines.map_while(Result::ok) {});
        Serve {
            child,
            port,
            device_code,
        }
    }
}

impl Drop for Serve {
    fn drop(&mut self) {
        drop(self.child.stdin.take());
        for _ in 0..50 {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_for(secs: u64, what: &str, mut f: impl FnMut() -> bool) {
    let start = std::time::Instant::now();
    while !f() {
        assert!(
            start.elapsed().as_secs() < secs,
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

// Two real `lp serve` processes sync a note over TCP (NET-02 / core end-to-end in CI).
// Case: two real `lp serve` processes: B joins A's group with a wrong password, then the right one plus A's device code; each adds a note.
// Expected: the wrong password fails; the join returns admitter "Studio Mac"; A's note appears on B and B's reply on A;
// B lists 2 members; A's status has in_group true and epoch 1.
#[test]
fn two_serve_processes_sync_a_note() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a");
    let b = tmp.path().join("b");
    ok(&a, &["init", "--name", "Studio Mac"]);
    ok(&b, &["init", "--name", "Laptop"]);
    ok(
        &a,
        &[
            "group",
            "create",
            "--password",
            "a long group password",
            "--insecure-test-kdf",
        ],
    );
    let sa = Serve::start(&a, &["--issue-device-code"]);
    let code = sa.device_code.clone().expect("device code");

    // Wrong password fails with a clear error; the right one joins.
    let (success, _) = lp(
        &b,
        &[
            "join",
            &format!("127.0.0.1:{}", sa.port),
            "--password",
            "not the password",
        ],
    );
    assert!(!success);
    let joined = ok(
        &b,
        &[
            "join",
            &format!("127.0.0.1:{}", sa.port),
            "--password",
            "a long group password",
            "--code",
            &code,
        ],
    );
    assert_eq!(joined["admitter"], "Studio Mac");
    // B remembers A's address from the join, so `serve` needs no --peer.
    let _sb = Serve::start(&b, &[]);

    let id = ok(&a, &["add-text", "note typed on the Mac"])["id"]
        .as_str()
        .unwrap()
        .to_string();
    wait_for(20, "note on B", || {
        let (s, out) = lp(&b, &["show", &id]);
        s && out.contains("note typed on the Mac")
    });
    let back = ok(&b, &["add-text", "reply from the laptop"])["id"]
        .as_str()
        .unwrap()
        .to_string();
    wait_for(20, "reply on A", || lp(&a, &["show", &back]).0);

    let members = ok(&b, &["members"]);
    assert_eq!(members.as_array().unwrap().len(), 2);
    let status = ok(&a, &["status"]);
    assert_eq!(status["in_group"], true);
    assert_eq!(status["epoch"], 1);
}
