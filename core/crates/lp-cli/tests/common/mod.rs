#![allow(dead_code)]
//! Helpers for tests that run the built `lp` binary against temporary data directories.

use serde_json::Value;
use std::io::BufRead;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PW: &str = "a long group password";

/// What one run of `lp` produced.
#[derive(Debug)]
pub struct Run {
    pub code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Run {
    /// The standard output as JSON (panics with the output if it is not).
    pub fn json(&self) -> Value {
        serde_json::from_str(self.stdout.trim())
            .unwrap_or_else(|_| panic!("not json: {:?} (stderr {:?})", self.stdout, self.stderr))
    }
}

fn command() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_lp"));
    // The environment of the test run must not pick the data directory.
    c.env_remove("LP_DIR");
    c
}

/// `lp <args>` exactly as given (no `--dir`).
pub fn lp_raw(args: &[&str]) -> Run {
    finish(command().args(args))
}

/// `lp --dir <dir> <args>` in text mode.
pub fn lp_text(dir: &Path, args: &[&str]) -> Run {
    finish(command().arg("--dir").arg(dir).args(args))
}

/// `lp --dir <dir> --json <args>`.
pub fn lp_json(dir: &Path, args: &[&str]) -> Run {
    finish(command().arg("--dir").arg(dir).arg("--json").args(args))
}

pub fn finish(c: &mut Command) -> Run {
    let out = c.stdin(Stdio::null()).output().expect("lp runs");
    Run {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

/// `lp --json` that must succeed; returns its JSON (Null when it prints nothing).
pub fn ok(dir: &Path, args: &[&str]) -> Value {
    let r = lp_json(dir, args);
    assert_eq!(r.code, Some(0), "lp {args:?} failed: {r:?}");
    if r.stdout.trim().is_empty() {
        Value::Null
    } else {
        r.json()
    }
}

/// Text-mode run that must succeed; returns the trimmed standard output.
pub fn ok_text(dir: &Path, args: &[&str]) -> String {
    let r = lp_text(dir, args);
    assert_eq!(r.code, Some(0), "lp {args:?} failed: {r:?}");
    r.stdout.trim_end().to_string()
}

/// A run that must fail with `code`; returns the standard error text. Nothing may be printed
/// to standard output.
pub fn fails(dir: &Path, args: &[&str], code: i32) -> String {
    let r = lp_json(dir, args);
    assert_eq!(r.code, Some(code), "lp {args:?}: {r:?}");
    assert_eq!(
        r.stdout, "",
        "lp {args:?} printed to stdout although it failed"
    );
    r.stderr.trim_end().to_string()
}

/// The `id` field of a JSON result, as a string.
pub fn id_of(v: &Value) -> String {
    v["id"].as_str().expect("id").to_string()
}

pub fn is_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// A data directory with a named device and a group (fast test KDF).
pub fn founder(dir: &Path, name: &str) {
    ok(dir, &["init", "--name", name]);
    ok(
        dir,
        &["group", "create", "--password", PW, "--insecure-test-kdf"],
    );
}

/// A running `lp serve`; stops when dropped (stdin closed, then killed if needed).
pub struct Serve {
    pub child: std::process::Child,
    /// Every line printed so far.
    pub lines: Arc<Mutex<Vec<String>>>,
}

impl Serve {
    /// Starts `lp --dir <dir> [--json] serve --bind 127.0.0.1 --until-stdin-closes <extra>` and
    /// waits for its first line.
    pub fn start(dir: &Path, json: bool, extra: &[&str]) -> Serve {
        let mut c = command();
        c.arg("--dir").arg(dir);
        if json {
            c.arg("--json");
        }
        let mut child = c
            .args(["serve", "--bind", "127.0.0.1", "--until-stdin-closes"])
            .args(extra)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let lines: Arc<Mutex<Vec<String>>> = Arc::default();
        let l2 = lines.clone();
        let out = child.stdout.take().unwrap();
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                l2.lock().unwrap().push(line);
            }
        });
        let s = Serve { child, lines };
        s.wait_line(20, "the first line", |_| true);
        s
    }

    pub fn all(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }

    /// Waits (at most `secs`) for a line `f` accepts and returns it.
    pub fn wait_line(&self, secs: u64, what: &str, f: impl Fn(&str) -> bool) -> String {
        let start = Instant::now();
        loop {
            if let Some(l) = self.all().into_iter().find(|l| f(l)) {
                return l;
            }
            assert!(
                start.elapsed() < Duration::from_secs(secs),
                "timed out waiting for {what}; lines so far: {:?}",
                self.all()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// The first line as JSON (`--json` mode).
    pub fn hello(&self) -> Value {
        serde_json::from_str(&self.all()[0]).expect("first line is json")
    }

    pub fn port(&self) -> u16 {
        self.hello()["listening"].as_u64().unwrap() as u16
    }

    /// Closes stdin and waits for the process to end; returns its exit code.
    pub fn stop(mut self) -> Option<i32> {
        drop(self.child.stdin.take());
        let start = Instant::now();
        loop {
            if let Ok(Some(status)) = self.child.try_wait() {
                return status.code();
            }
            assert!(
                start.elapsed() < Duration::from_secs(15),
                "lp serve did not stop after stdin closed"
            );
            std::thread::sleep(Duration::from_millis(50));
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
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Polls `f` every 100 ms until it is true or `secs` passed.
pub fn wait_for(secs: u64, what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(secs),
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}
