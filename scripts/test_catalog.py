#!/usr/bin/env python3
"""Build docs/test-cases.md: one row per automated test case with its expected result.

Reads every Rust, Swift and Kotlin test in the repo (Kotlin: kotlin/**/src/*Test*/**/*.kt). A test documents itself with two comments,
placed just above the test or inside its body:

    // Case: <input / starting state / action>
    // Expected: <the exact outcome>

Optionally merges actual results from test logs (cargo test and xcodebuild / swift test output,
and Gradle's JUnit XML reports, e.g. kotlin/*/build/test-results/*/*.xml):

    scripts/test_catalog.py [--results LOG ...] [--out docs/test-cases.md]
"""
from __future__ import annotations

import argparse
import re
import sys
from collections import OrderedDict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (label, folder) in display order.
AREAS = [
    ("Core: model (ids, clock, version vectors, records)", "core/crates/lp-model"),
    ("Core: store (library, history, files, search)", "core/crates/lp-store"),
    ("Core: security (join, password, membership)", "core/crates/lp-crypto"),
    ("Core: sync (merge, conflicts, sessions, transfer)", "core/crates/lp-sync"),
    ("Core: network transport", "core/crates/lp-net"),
    ("Core: running node (devices syncing end to end)", "core/crates/lp-node"),
    ("Core: app bridge (FFI)", "core/crates/lp-ffi"),
    ("Core: command-line tool", "core/crates/lp-cli"),
    ("Shared Swift: models, demo core, subscription", "apple/Packages/LocalPocketKit"),
    ("Shared Swift: discovery, sync policy, share inbox", "apple/Packages/LocalPocketPlatform"),
    ("Shared Swift: bridge to the Rust core", "apple/Packages/LocalPocketRustCore"),
    ("Shared Swift: generated bindings", "apple/Packages/LocalPocketCoreFFI"),
    ("Mac app: unit tests", "apple/Mac/LocalPocketMacTests"),
    ("Mac app: UI tests", "apple/Mac/LocalPocketMacUITests"),
    ("iPhone app: unit tests", "apple/iOS/LocalPocketiOSTests"),
    ("iPhone app: UI tests", "apple/iOS/LocalPocketiOSUITests"),
    # Kotlin (Android + Windows). Listed after the Apple areas so the existing numbering stays.
    ("Kotlin core: models, bindings, real core on the JVM", "kotlin/core"),
    ("Kotlin shared: state holders, FakeCore, strings", "kotlin/shared"),
    ("Android app: tests", "kotlin/android"),
    ("Windows app: tests", "kotlin/windows"),
]

RUST_ATTR = re.compile(r"^\s*#\[(?:tokio::)?test\b")
RUST_FN = re.compile(r"^\s*(?:pub\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)")
RUST_IGNORE = re.compile(r'^\s*#\[ignore(?:\s*=\s*"(.*)")?\]')
SWIFT_FN = re.compile(r"^\s*(?:@MainActor\s+)?(?:override\s+)?func\s+(test[A-Za-z0-9_]*)\s*\(")
KOTLIN_ANN = re.compile(r"^\s*@(?:kotlin\.test\.|org\.junit\.(?:jupiter\.api\.)?)?Test\b")
# `@Test fun name()` on one line (the annotation and the function together).
KOTLIN_INLINE_FN = re.compile(r"^\s*@Test\b[^/]*?\bfun\s+(`[^`]+`|[A-Za-z0-9_]+)\s*\(")
KOTLIN_FN = re.compile(r"^\s*(?:(?:public|internal|override|suspend|open)\s+)*fun\s+(`[^`]+`|[A-Za-z0-9_]+)\s*\(")
TAG = re.compile(r"^\s*///?\s*(Case|Expected)\s*(\([^)]*\))?\s*:\s*(.*)$", re.I)
COMMENT = re.compile(r"^\s*///?\s?(.*)$")


def is_test_file(p: Path) -> bool:
    s = str(p)
    if "/target/" in s or "/build/" in s or "/.build/" in s:
        return False
    if p.suffix == ".kt":
        # Only test source sets: src/test, src/jvmTest, src/commonTest, src/androidUnitTest, ...
        parts = p.relative_to(ROOT).parts
        return any(a == "src" and "Test" in b or a == "src" and b == "test" for a, b in zip(parts, parts[1:]))
    return True


def read_tags(lines: list[str], start: int, stop: int) -> tuple[str, str, int]:
    """Collect Case/Expected comments in lines[start:stop]. Returns (case, expected, rows)."""
    cases: list[str] = []
    expected: list[str] = []
    cur: list[str] | None = None
    for i in range(start, stop):
        m = TAG.match(lines[i])
        if m:
            cur = cases if m.group(1).lower() == "case" else expected
            note = f" {m.group(2)}" if m.group(2) else ""   # "Expected (why): …" keeps the why
            cur.append((m.group(3).strip() + note).strip())
            continue
        c = COMMENT.match(lines[i])
        if c and cur is not None and c.group(1).strip() and not lines[i].strip().startswith("// MARK"):
            cur[-1] = (cur[-1] + " " + c.group(1).strip()).strip()   # continuation line
        else:
            cur = None
    rows = max(len(cases), len(expected))

    def join(xs: list[str]) -> str:
        if not xs:
            return ""
        if len(xs) == 1:
            return xs[0]
        return xs[0] + f" (+{len(xs) - 1} more in the same test)"

    return join(cases), join(expected), rows


def comment_block_start(lines: list[str], at: int) -> int:
    """First line of the comment/attribute block that ends just above line `at`."""
    i = at
    while i > 0:
        s = lines[i - 1].strip()
        if s.startswith("//") or s.startswith("#[") or s.startswith("@"):
            i -= 1
        else:
            break
    return i


def parse_file(path: Path) -> list[dict]:
    try:
        lines = path.read_text(encoding="utf-8").splitlines()
    except (OSError, UnicodeDecodeError):
        return []
    rust = path.suffix == ".rs"
    kotlin = path.suffix == ".kt"
    starts: list[tuple[int, int, str, str | None]] = []   # (block_start, fn_line, name, ignore)
    i = 0
    while i < len(lines):
        if rust and RUST_ATTR.match(lines[i]):
            ignore = None
            j = i + 1
            k = comment_block_start(lines, i)
            for a in range(k, min(i + 6, len(lines))):
                m = RUST_IGNORE.match(lines[a])
                if m:
                    ignore = m.group(1) or "ignored"
            while j < len(lines) and not RUST_FN.match(lines[j]):
                j += 1
            if j < len(lines):
                starts.append((k, j, RUST_FN.match(lines[j]).group(1), ignore))
            i = j + 1
            continue
        if kotlin:
            if KOTLIN_ANN.match(lines[i]):
                k = comment_block_start(lines, i)
                inline = KOTLIN_INLINE_FN.match(lines[i])
                if inline:
                    starts.append((k, i, inline.group(1).strip("`"), None))
                    i += 1
                    continue
                j = i + 1
                while j < len(lines) and not KOTLIN_FN.match(lines[j]):
                    j += 1
                if j < len(lines):
                    starts.append((k, j, KOTLIN_FN.match(lines[j]).group(1).strip("`"), None))
                i = j + 1
                continue
        elif not rust:
            m = SWIFT_FN.match(lines[i])
            if m:
                starts.append((comment_block_start(lines, i), i, m.group(1), None))
        i += 1
    out = []
    for n, (block, fn_line, name, ignore) in enumerate(starts):
        end = starts[n + 1][0] if n + 1 < len(starts) else len(lines)
        case, expected, rows = read_tags(lines, block, end)
        out.append({
            "file": path.relative_to(ROOT).as_posix(), "line": fn_line + 1, "name": name,
            "case": case, "expected": expected, "rows": rows, "ignore": ignore,
        })
    return out


CARGO_LINE = re.compile(r"^test (\S+) \.\.\. (ok|FAILED|ignored)")
XCT_LINE = re.compile(r"Test Case '-\[\S+ (\w+)\]' (passed|failed|skipped)")
JUNIT_CASE = re.compile(r'<testcase name="([^"]+)"[^>]*?(?:/>|>(.*?)</testcase>)', re.S)
SWIFT_TESTING = re.compile(r"Test (?:\"[^\"]*\"|(\w+)\(\)) (passed|failed|skipped)")


def read_results(paths: list[str]) -> dict[str, str]:
    """Map test function name → pass / FAIL / skipped. A failure anywhere wins."""
    res: dict[str, str] = {}

    def put(name: str, status: str) -> None:
        if res.get(name) == "FAIL":
            return
        res[name] = status

    for p in paths:
        try:
            text = Path(p).read_text(errors="replace")
        except OSError:
            print(f"warning: cannot read {p}", file=sys.stderr)
            continue
        if "<testsuite" in text[:2000]:
            # Gradle / JUnit XML: <testcase name="fooBar()[jvm]">, with <failure>/<skipped/> children.
            for m in JUNIT_CASE.finditer(text):
                name = re.sub(r"\(\).*$", "", m.group(1)).strip("`")
                inner = m.group(2) or ""
                put(name, "FAIL" if "<failure" in inner or "<error" in inner else "skipped" if "<skipped" in inner else "pass")
            continue
        for line in text.splitlines():
            m = CARGO_LINE.match(line)
            if m:
                name = m.group(1).split("::")[-1]
                put(name, {"ok": "pass", "FAILED": "FAIL", "ignored": "skipped"}[m.group(2)])
                continue
            m = XCT_LINE.search(line)
            if m:
                put(m.group(1), {"passed": "pass", "failed": "FAIL", "skipped": "skipped"}[m.group(2)])
    return res


def esc(s: str) -> str:
    return s.replace("|", "\\|").replace("\n", " ").strip()


def words(name: str) -> str:
    """testFooBar_baz / foo_bar → 'foo bar baz' for tests without a Case comment."""
    n = re.sub(r"^test_?", "", name)
    n = re.sub(r"(?<=[a-z0-9])(?=[A-Z])", " ", n).replace("_", " ")
    return n.strip().lower()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--results", nargs="*", default=[])
    ap.add_argument("--out", default="docs/test-cases.md")
    args = ap.parse_args()
    results = read_results(args.results)

    sections: "OrderedDict[str, list[dict]]" = OrderedDict()
    for label, folder in AREAS:
        base = ROOT / folder
        if not base.exists():
            continue
        tests: list[dict] = []
        for p in sorted(list(base.rglob("*.rs")) + list(base.rglob("*.swift")) + list(base.rglob("*.kt"))):
            if is_test_file(p):
                tests.extend(parse_file(p))
        if tests:
            sections[label] = tests

    total = sum(len(v) for v in sections.values())
    documented = sum(1 for v in sections.values() for t in v if t["expected"])
    have_results = bool(results)
    counts = {"pass": 0, "FAIL": 0, "skipped": 0, "not run": 0}

    body: list[str] = []
    n_area = 0
    for label, tests in sections.items():
        n_area += 1
        body.append(f"\n## {n_area}. {label}\n")
        body.append(f"{len(tests)} test cases.\n")
        head = "| ID | Test case | Expected result |"
        sep = "|---|---|---|"
        if have_results:
            head += " Actual |"
            sep += "---|"
        last_file = None
        for n, t in enumerate(tests, 1):
            if t["file"] != last_file:
                last_file = t["file"]
                body.append(f"\n**`{t['file']}`**\n")
                body.append(head)
                body.append(sep)
            case = t["case"] or words(t["name"])
            exp = t["expected"] or "_(not written down in the test yet)_"
            if t["ignore"]:
                exp += f" — _not run by default: {esc(t['ignore'])}_"
            row = f"| {n_area}.{n} | {esc(case)}<br>`{t['name']}` | {esc(exp)} |"
            if have_results:
                st = results.get(t["name"], "not run")
                counts[st] = counts.get(st, 0) + 1
                shown = {"pass": "matches (pass)", "FAIL": "**DIFFERS (fail)**",
                         "skipped": "skipped", "not run": "not run"}[st]
                row += f" {shown} |"
            body.append(row)

    out: list[str] = ["# FaveShare test cases", ""]
    out.append("Generated by `scripts/test_catalog.py` from the test code; do not edit by hand. "
               "Each row is one automated test: what it does, the result it must produce, and "
               "(when a test run was supplied) whether the actual result matched.")
    out.append("")
    out.append(f"- Test cases: **{total}**")
    out.append(f"- With a written expected result: **{documented}** "
               f"({total - documented} older tests state it only in their assertions)")
    if have_results:
        out.append(f"- Last run: **{counts['pass']} match**, **{counts['FAIL']} differ**, "
                   f"{counts['skipped']} skipped, {counts['not run']} not run")
    out.append("")
    out.append("| # | Area | Test cases |")
    out.append("|---|---|---|")
    for i, (label, tests) in enumerate(sections.items(), 1):
        out.append(f"| {i} | {label} | {len(tests)} |")
    out.extend(body)
    out.append("")

    dest = ROOT / args.out
    dest.write_text("\n".join(out), encoding="utf-8")
    shown = dest.relative_to(ROOT) if dest.is_relative_to(ROOT) else dest   # --out may be outside the repo
    print(f"{shown}: {total} test cases, {documented} with a written expected result")
    return 0


if __name__ == "__main__":
    sys.exit(main())
