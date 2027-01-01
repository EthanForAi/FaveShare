"""Tests of scripts/release and scripts/release_apple.py: python3 -m unittest discover -s scripts/tests"""
import argparse
import contextlib
import hashlib
import importlib.machinery
import importlib.util
import io
import json
import re
import shutil
import sys
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
SCRIPTS = Path(__file__).resolve().parent.parent
ROOT = SCRIPTS.parent


def load(name, file):
    loader = importlib.machinery.SourceFileLoader(name, str(SCRIPTS / file))
    module = importlib.util.module_from_spec(importlib.util.spec_from_loader(name, loader))
    loader.exec_module(module)
    return module


release = load("release", "release")
apple = load("release_apple", "release_apple.py")


def quiet(run, *args):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        code = run(*args)
    return code, out.getvalue()


class VersionTests(unittest.TestCase):
    def test_every_app_has_a_version_in_the_code(self):
        # Case: this checkout.
        # Expected: x.y.z for the four apps; a build number for all but Windows, which has none.
        v = release.code_versions()
        self.assertEqual(list(v), ["iPhone", "Mac", "Android", "Windows"])
        for app, (version, build) in v.items():
            self.assertRegex(version, r"^\d+\.\d+\.\d+$", app)
            self.assertEqual(bool(build), app != "Windows", app)

    def test_windows_says_the_same_version_in_both_places(self):
        # Case: the version of the installer and the one the app shows are in two files.
        # Expected: the same.
        kt = (ROOT / "kotlin/windows/src/main/kotlin/com/localpocket/windows/Version.kt").read_text()
        self.assertIn(f'"{release.code_versions()["Windows"][0]}"', kt)

    def test_public_versions_are_read_from_the_pages(self):
        # Case: the parts of the real pages that hold the version, each with other versions around it.
        # Expected: the version people get today.
        pages = {
            "apps.apple.com": '<h4>Version 1.2.3</h4><span class="a">Version 1.2.3</span> <span>1.2.2</span>',
            "play.google.com": 'x"140":[1],"141":[[["1.2.5"]],[[[36]]]]',
            "download.html": '<a href="/downloads/FaveShare-1.2.6.apk?v=28"><a href="/downloads/FaveShare-1.2.5.msi?v=126">',
            "api.github.com": json.dumps({"assets": [{"name": "FaveShare-1.2.5.msi"}, {"name": "FaveShare-1.2.6.apk"}]}),
        }
        with mock.patch.object(release, "fetch", lambda url: next(t for k, t in pages.items() if k in url)):
            got = [release.public_version(*c) for c in release.CHANNELS]
        self.assertEqual(got, ["1.2.3", "1.2.3", "1.2.5", "1.2.6", "1.2.6", "1.2.5", "1.2.5"])

    def test_versions_compare_as_numbers(self):
        # Case: 1.2.10 and 1.2.9, which text order gets wrong.
        # Expected: 1.2.9 is the older one.
        self.assertEqual(min(["1.2.10", "1.2.9"], key=release.number), "1.2.9")


class StatusTests(unittest.TestCase):
    def run_status(self, public):
        with mock.patch.object(release, "public_version", public), \
             mock.patch.object(release, "code_versions", lambda: {"Android": ("1.2.6", "28")}), \
             mock.patch.object(release, "CHANNELS", [("Android", "Google Play"), ("Android", "website")]), \
             mock.patch.object(release, "built_from", lambda app, v: {"1.2.5": "aaa"}.get(v)), \
             mock.patch.object(release, "changes_since", lambda app, c: [f"since {c}"]), \
             mock.patch.object(release, "my_devices"):
            return quiet(release.status, None)

    def test_changes_count_from_the_oldest_public_version(self):
        # Case: Google Play still has 1.2.5, the website already 1.2.6.
        # Expected: the changes since the commit of 1.2.5; exit code 0.
        code, out = self.run_status(lambda app, ch: "1.2.5" if ch == "Google Play" else "1.2.6")
        self.assertEqual(code, 0)
        self.assertIn("1 change after 1.2.5:\n        since aaa", out)

    def test_an_unreachable_store_is_named_and_the_rest_still_shown(self):
        # Case: the website does not answer.
        # Expected: "?" with the reason there, Google Play's version still shown; exit code 1.
        def public(app, channel):
            if channel == "website":
                raise OSError("no answer")
            return "1.2.5"
        code, out = self.run_status(public)
        self.assertEqual(code, 1)
        self.assertIn("website: ? (no answer)", out)
        self.assertIn("Google Play: 1.2.5", out)

    def test_a_version_without_a_record_is_not_called_up_to_date(self):
        # Case: 1.2.4 is public but missing in release/releases.json.
        # Expected: it says so, with exit code 1, and not "nothing to release".
        code, out = self.run_status(lambda app, ch: "1.2.4")
        self.assertEqual(code, 1)
        self.assertIn("1.2.4 is not in release/releases.json", out)
        self.assertNotIn("nothing to release", out)

    def test_records_name_known_apps_and_commits(self):
        # Case: release/releases.json.
        # Expected: every line has one of the four apps, x.y.z, a commit and a date; no line twice.
        records = json.loads((ROOT / "release/releases.json").read_text())
        for r in records:
            self.assertIn(r["app"], release.PATHS)
            self.assertRegex(r["version"], r"^\d+\.\d+\.\d+$")
            self.assertRegex(r["commit"], r"^[0-9a-f]{7,40}$")
            self.assertRegex(r["date"], r"^\d{4}-\d\d-\d\d$")
        keys = [(r["app"], r["version"], r["build"]) for r in records]
        self.assertEqual(len(keys), len(set(keys)))


class WindowsTests(unittest.TestCase):
    def fetch(self, folder, delivered, changed=""):
        """Runs `windows` against a release with a.msi and b.exe; returns exit code, output and what was downloaded."""
        want = {"a.msi": b"A", "b.exe": b"B"}
        asked = []

        def run(cmd, **_):
            if cmd[0] == "git":
                return mock.Mock(returncode=0)
            if cmd[2] == "list":
                return mock.Mock(stdout=json.dumps([{"tagName": "v1.0.0"}, {"tagName": "windows-ci-1"}]))
            if cmd[2] == "view":
                return mock.Mock(stdout=json.dumps({"targetCommitish": "c" * 40, "assets": [
                    {"name": n, "digest": "sha256:" + hashlib.sha256(d).hexdigest()} for n, d in want.items()]}))
            asked.extend(cmd[i + 1] for i, x in enumerate(cmd) if x == "--pattern")
            for n in asked:
                (Path(folder) / n).write_bytes(delivered[n])
            return mock.Mock(stdout="")
        with mock.patch.object(release.subprocess, "run", run), mock.patch.object(release, "git", lambda *a: changed), \
             mock.patch.object(release, "check", lambda a: 0):
            code, out = quiet(release.windows, argparse.Namespace(dir=folder))
        return code, out, asked

    def test_only_missing_files_are_downloaded(self):
        # Case: a.msi is there and right, b.exe is missing.
        # Expected: b.exe alone is downloaded; exit code 0.
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "a.msi").write_bytes(b"A")
            code, _, asked = self.fetch(tmp, {"b.exe": b"B"})
        self.assertEqual((code, asked), (0, ["b.exe"]))

    def test_a_damaged_download_is_refused(self):
        # Case: b.exe arrives with other bytes than GitHub lists.
        # Expected: exit code 1 and the file is named.
        with tempfile.TemporaryDirectory() as tmp:
            code, out, _ = self.fetch(tmp, {"a.msi": b"A", "b.exe": b"broken"})
        self.assertEqual(code, 1)
        self.assertIn("not what GitHub has: b.exe", out)

    def test_installers_of_other_code_are_refused(self):
        # Case: a file of the Windows app changed after the installers were built.
        # Expected: exit code 1 and nothing is downloaded.
        with tempfile.TemporaryDirectory() as tmp:
            code, out, asked = self.fetch(tmp, {}, changed="kotlin/windows/src/main/A.kt")
        self.assertEqual((code, asked), (1, []))
        self.assertIn("no installers of exactly this code", out)


class PersonalTests(unittest.TestCase):
    def test_words_are_found_inside_nested_archives_and_utf16(self):
        # Case: a file with the word inside an archive inside an archive; a Windows file with it in UTF-16; a clean one.
        # Expected: the first two are named with their place, the clean one is not.
        with tempfile.TemporaryDirectory() as tmp:
            inner = io.BytesIO()
            with zipfile.ZipFile(inner, "w", zipfile.ZIP_DEFLATED) as z:
                z.writestr("lib/core.so", b"\0/Users/somebody/.cargo\0")
                z.writestr("clean.txt", b"hello")
            with zipfile.ZipFile(Path(tmp) / "a.apk", "w") as z:
                z.writestr("inner.jar", inner.getvalue())
            (Path(tmp) / "b.msi").write_bytes("/Users/somebody".encode("utf-16-le"))
            words = ["/Users/somebody"]
            self.assertEqual(release.leaks(Path(tmp) / "a.apk", words), ["a.apk/inner.jar/lib/core.so"])
            self.assertEqual(release.leaks(Path(tmp) / "b.msi", words), ["b.msi"])
            self.assertEqual(release.leaks(Path(tmp), ["/Users/nobody-else"]), [])

    def test_check_names_the_file_but_never_the_word(self):
        # Case: an installer with a personal word in it.
        # Expected: exit code 1, the file is named, the word itself is not printed.
        version = release.code_versions()["Windows"][0]
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / f"FaveShare-{version}.msi"
            f.write_bytes(b"xx secret-computer-name xx")
            with mock.patch.object(release, "personal_words", lambda: ["secret-computer-name"]):
                code, out = quiet(release.check, argparse.Namespace(files=[f]))
        self.assertEqual(code, 1)
        self.assertIn(f"is in FaveShare-{version}.msi", out)
        self.assertNotIn("secret-computer-name", out)

    def test_check_refuses_another_version_than_the_code(self):
        # Case: a clean installer of version 0.0.1.
        # Expected: exit code 1 and both versions named; the same file named like the code passes.
        version = release.code_versions()["Windows"][0]
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(release, "personal_words", lambda: []):
            old, new = Path(tmp) / "FaveShare-0.0.1.exe", Path(tmp) / f"FaveShare-{version}.exe"
            old.write_bytes(b"x")
            new.write_bytes(b"x")
            code, out = quiet(release.check, argparse.Namespace(files=[old]))
            self.assertEqual(code, 1)
            self.assertIn(f"is 0.0.1 (None), the code says {version}", out)
            self.assertEqual(quiet(release.check, argparse.Namespace(files=[new]))[0], 0)

    def test_a_test_version_is_checked_against_its_own_numbers(self):
        # Case: build.json says 9.9.9 (99), more than the code; next to it a file with these numbers and one of build 98.
        # Expected: the first passes, the second is refused and build.json is named.
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(release, "personal_words", lambda: []):
            (Path(tmp) / "build.json").write_text(json.dumps({"commit": "abc1234", "Mac": ["9.9.9", "99"]}))
            f = Path(tmp) / "Mac.zip"
            f.write_bytes(b"x")
            for build, want in (("99", 0), ("98", 1)):
                with mock.patch.object(release, "look_at", lambda p: ("Mac", "9.9.9", build, [])):
                    code, out = quiet(release.check, argparse.Namespace(files=[f]))
                self.assertEqual(code, want)
            self.assertIn("is 9.9.9 (98), build.json says 9.9.9 (99)", out)


class SiteTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.site = Path(self.tmp.name) / "website"
        shutil.copytree(ROOT / "website", self.site, ignore=lambda d, names: [n for n in names if re.search(r"\.(mp4|jpg|png|webp)$", n)])
        self.old = {f: f.read_text() for f in [*self.site.rglob("*.html"), self.site / "assets/site.js"]}
        page = self.old[self.site / "download.html"]
        self.version = {e: re.search(rf"FaveShare-([\d.]+)\.{e}\?v=(\d+)", page).groups() for e in ("apk", "msi", "exe")}

    def everything(self):
        return "\n".join(f.read_text() for f in self.old)

    def test_new_versions_reach_every_page(self):
        # Case: the real website, new Android and Windows files.
        # Expected: no old link or checksum is left anywhere, the version lines of all three languages are new,
        # the APK link carries the new version code, the Windows links count up by one, site.js is loaded afresh.
        files = {"apk": ("9.8.7", "a" * 64), "msi": ("9.8.6", "b" * 64), "exe": ("9.8.6", "c" * 64)}
        changed = release.update_site(self.site, files, "99", "20991231")
        text = self.everything()
        for ext, (version, stamp) in self.version.items():
            self.assertNotIn(f"FaveShare-{version}.{ext}", text)
        self.assertIn("FaveShare-9.8.7.apk?v=99", text)
        self.assertIn(f"FaveShare-9.8.6.msi?v={int(self.version['msi'][1]) + 1}", text)
        for page in ("download.html", "zh-hans/download.html", "zh-hant/download.html"):
            t = (self.site / page).read_text()
            for x in ("9.8.7 · 64", "9.8.6 · Windows", "a" * 64, "b" * 64, "c" * 64):
                self.assertEqual(t.count(x), 1, (page, x))
        self.assertIn(self.site / "get/index.html", changed)
        self.assertEqual(set(re.findall(r"site\.js\?v=(\w+)", text)), {"20991231"})

    def test_android_alone_leaves_windows_as_it_is(self):
        # Case: only a new APK.
        # Expected: the Windows version, link and checksums stay.
        release.update_site(self.site, {"apk": ("9.8.7", "a" * 64)}, "99", "20991231")
        page = (self.site / "download.html").read_text()
        version, stamp = self.version["msi"]
        self.assertIn(f"FaveShare-{version}.msi?v={stamp}", page)
        self.assertIn(f"{version} · Windows", page)
        self.assertIn("9.8.7 · 64", page)

    def test_the_same_files_again_change_nothing(self):
        # Case: the files the website already has.
        # Expected: no file is written.
        page = self.old[self.site / "download.html"]
        apk = re.search(r"SHA-256 <code>([0-9a-f]{64})", page)[1]
        self.assertEqual(release.update_site(self.site, {"apk": (self.version["apk"][0], apk)}, "28", "20991231"), [])
        self.assertEqual({f: f.read_text() for f in self.old}, self.old)

    def test_second_change_on_one_day_gets_its_own_stamp(self):
        # Case: site.js was changed today already, once and twice; and on another day.
        # Expected: b, then c; today's date.
        self.assertEqual(release.next_stamp("20991231", "20991231"), "20991231b")
        self.assertEqual(release.next_stamp("20991231b", "20991231"), "20991231c")
        self.assertEqual(release.next_stamp("20991230b", "20991231"), "20991231")


class PageTests(unittest.TestCase):
    def test_download_page_offers_files_only_for_android_and_windows(self):
        # Case: the three files and the notes.
        # Expected: links to exactly these files under the tag, their checksums, the notes; for the paid Apple apps
        # only the App Store and no file.
        with tempfile.TemporaryDirectory() as tmp:
            for n in ("FaveShare-1.2.6.apk", "FaveShare-1.2.5.msi", "FaveShare-1.2.5.exe"):
                (Path(tmp) / n).write_bytes(n.encode())
            (Path(tmp) / "notes.md").write_text("## What's new\n- better")
            _, out = quiet(release.page, argparse.Namespace(dir=tmp, notes=f"{tmp}/notes.md", tag="v1.2.6"))
        links = re.findall(r"releases/download/v1\.2\.6/([^)]+)", out)
        self.assertEqual(links, ["FaveShare-1.2.6.apk", "FaveShare-1.2.5.msi", "FaveShare-1.2.5.exe"])
        self.assertEqual(len(re.findall(r"^[0-9a-f]{64}  FaveShare-", out, re.M)), 3)
        self.assertIn("## What's new\n- better", out)
        self.assertNotRegex(out, r"\.(dmg|pkg|ipa|aab|msix)")

    def test_msi_and_exe_belong_together(self):
        # Case: a folder with only the .msi.
        # Expected: refused.
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "FaveShare-1.2.5.msi").write_bytes(b"x")
            with self.assertRaises(SystemExit):
                release.dist_files(tmp)


class PlayListingTests(unittest.TestCase):
    LISTING = ROOT / "release/google-play"

    def test_no_language_offers_a_subscription(self):
        # Case: the description of FaveShare on Google Play in all 26 languages. Android is free; until 31 Dec 2026 the
        #       texts here offered a subscription "cancelled in Google Play", in every language.
        # Expected: 26 texts, none names Google Play, and the English ones say that it is free.
        texts = {f.parent.name: f.read_text() for f in self.LISTING.glob("*/full_description.txt")}
        self.assertEqual(len(texts), 26)
        self.assertEqual([k for k, t in sorted(texts.items()) if "Google Play" in t], [])
        for k in ("en-US", "en-GB", "en-AU"):
            self.assertIn("FaveShare is free on Android: no subscription, no ads, nothing to buy.", texts[k])

    def test_texts_fit_google_play(self):
        # Case: every text of every language.
        # Expected: all four are there and none is longer than Google Play takes.
        most = {"title": 30, "short_description": 80, "full_description": 4000, "release_notes": 500}
        for folder in sorted(f.parent for f in self.LISTING.glob("*/full_description.txt")):
            for name, limit in most.items():
                with self.subTest(language=folder.name, text=name):
                    text = (folder / f"{name}.txt").read_text().strip()
                    self.assertTrue(0 < len(text) <= limit, len(text))


class AppleTests(unittest.TestCase):
    def test_steps_others_can_see_need_the_yes(self):
        # Case: upload, prepare and submit without --approved.
        # Expected: refused as wrong usage before anything is called.
        for args in (["upload", "x"], ["prepare", "36", "n.json"], ["submit"]):
            with mock.patch.object(sys, "argv", ["release_apple.py", *args]), mock.patch.object(apple, "call") as call, \
                 contextlib.redirect_stderr(io.StringIO()) as err, self.assertRaises(SystemExit) as e:
                apple.main()
            self.assertEqual(e.exception.code, 2)
            self.assertIn("--approved", err.getvalue())
            call.assert_not_called()

    def test_the_version_without_subscription_stays_out_of_the_archives(self):
        # Case: a test version with its own numbers, and a normal release.
        # Expected: LP_UNLOCKED only in the build for the owner's iPhone, which has a folder of its own; each app gets its
        # numbers. The release has no such build and takes the numbers from the code.
        def commands(**more):
            ran = {}

            def logged(name, cmd, folder, logs, env=None):
                ran[name] = " ".join(cmd)
                return True
            with tempfile.TemporaryDirectory() as tmp, mock.patch.object(apple, "logged", logged), \
                 mock.patch.object(apple.shutil, "copytree") as copy, mock.patch.object(apple.subprocess, "run") as run:
                run.return_value.returncode = 0
                self.assertEqual(apple.make(Path(tmp), **more), 0)
            return {k: v for k, v in ran.items() if "xcodebuild" in v}, copy.call_count
        test, copied = commands(numbers={"iPhone": ["1.2.5", "36"], "Mac": ["1.2.4", "36"]}, unlocked_phone=True)
        self.assertEqual([k for k, v in test.items() if "LP_UNLOCKED" in v], ["phone"])
        self.assertEqual([k for k, v in test.items() if "build-phone" in v], ["phone"])
        self.assertEqual(copied, 1)
        for name, version in (("phone", "1.2.5"), ("archive-iOS", "1.2.5"), ("archive-Mac", "1.2.4")):
            self.assertIn(f"MARKETING_VERSION={version} CURRENT_PROJECT_VERSION=36", test[name])
        normal, copied = commands()
        self.assertEqual((sorted(normal), copied), (["archive-Mac", "archive-iOS"], 0))
        self.assertNotIn("_VERSION=", " ".join(normal.values()))

    def test_notes_fit_the_store_page(self):
        # Case: one language missing, one too many, one that names Android, one good.
        # Expected: the first three are named, the good one is not.
        got = apple.note_problems({"en-US": "Fixes.", "de-DE": "Neu: Android", "xx": "Good text"}, {"en-US", "de-DE", "fr-FR"})
        self.assertEqual([x.split(":")[0] for x in got], ["fr-FR", "xx", "de-DE"])

    def fake(self, live_state="READY_FOR_SALE", opened=()):
        """App Store Connect with one version per platform; remembers what was written."""
        self.sent = []

        def call(method, path, body=None):
            if method != "GET":
                self.sent.append((method, path.split("?")[0], body))
                return {"data": {"id": "new"}}
            if "/appStoreVersions?" in path:
                return {"data": [{"id": "v1", "attributes": {"versionString": "1.0.0", "appStoreState": live_state, "copyright": "c"},
                                  "relationships": {"build": {"data": {"id": "b1"}}}}],
                        "included": [{"type": "builds", "id": "b1", "attributes": {"version": "7"}}]}
            if "/builds?" in path:
                return {"data": [{"id": f"b-{p}", "attributes": {"version": "8", "processingState": "VALID", "uploadedDate": "2099-01-01T00:00"},
                                  "relationships": {"preReleaseVersion": {"data": {"id": p}}}} for p in apple.PLATFORMS],
                        "included": [{"id": p, "attributes": {"platform": p, "version": "1.1.0"}} for p in apple.PLATFORMS]}
            if "Localizations" in path:
                return {"data": [{"id": "l1", "attributes": {"locale": "en-US"}}]}
            if "reviewSubmissions" in path:
                return {"data": [{"id": "s", "attributes": {"state": s}} for s in opened]}
            raise AssertionError(path)
        return mock.patch.object(apple, "call", call)

    def prepare(self, notes):
        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "n.json"
            f.write_text(json.dumps(notes))
            return quiet(apple.prepare, argparse.Namespace(build="8", notes=str(f)))

    def test_prepare_never_submits(self):
        # Case: 1.0.0 is live, build 8 of 1.1.0 is ready, notes for both platforms.
        # Expected: a new version with its build and text for both; nothing sent to review.
        with self.fake():
            code, _ = self.prepare({"IOS": {"en-US": "Fixes."}, "MAC_OS": {"en-US": "Fixes."}})
        self.assertEqual(code, 0)
        self.assertEqual([p for m, p, _ in self.sent if m == "POST"], ["/v1/appStoreVersions"] * 2)
        self.assertEqual([b["data"]["attributes"]["whatsNew"] for _, p, b in self.sent if "Localizations" in p], ["Fixes."] * 2)
        self.assertFalse([p for _, p, _ in self.sent if "review" in p.lower()])

    def test_prepare_stops_while_a_version_is_in_review(self):
        # Case: 1.0.0 still waits for review.
        # Expected: it stops and names the version; nothing is written.
        with self.fake(live_state="WAITING_FOR_REVIEW"), self.assertRaises(SystemExit) as e:
            self.prepare({"IOS": {"en-US": "Fixes."}, "MAC_OS": {"en-US": "Fixes."}})
        self.assertIn("1.0.0 is still WAITING_FOR_REVIEW", str(e.exception))
        self.assertEqual(self.sent, [])

    def test_submit_sends_only_what_is_prepared(self):
        # Case: a prepared version; a live one; a prepared one with a submission already open.
        # Expected: both platforms sent, one after the other; nothing; stops without writing.
        with self.fake(live_state="PREPARE_FOR_SUBMISSION"):
            quiet(apple.submit, None)
        self.assertEqual([m for m, _, _ in self.sent], ["POST", "POST", "PATCH"] * 2)
        with self.fake():
            quiet(apple.submit, None)
        self.assertEqual(self.sent, [])
        with self.fake(live_state="PREPARE_FOR_SUBMISSION", opened=["WAITING_FOR_REVIEW"]), self.assertRaises(SystemExit):
            quiet(apple.submit, None)
        self.assertEqual(self.sent, [])


if __name__ == "__main__":
    unittest.main()
