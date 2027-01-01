"""Tests of scripts/try: python3 -m unittest discover -s scripts/tests"""
import argparse
import contextlib
import importlib.machinery
import importlib.util
import io
import json
import plistlib
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
loader = importlib.machinery.SourceFileLoader("try_", str(Path(__file__).resolve().parent.parent / "try"))
t = importlib.util.module_from_spec(importlib.util.spec_from_loader("try_", loader))
loader.exec_module(t)


def quiet(run, *args):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        code = run(*args)
    return code, out.getvalue()


def app(folder, name, version, build, bundle=t.BUNDLE, receipt=True):
    c = Path(folder) / name / "Contents"
    c.mkdir(parents=True)
    (c / "Info.plist").write_bytes(plistlib.dumps(
        {"CFBundleIdentifier": bundle, "CFBundleShortVersionString": version, "CFBundleVersion": build}))
    if receipt:
        (c / "_MASReceipt").mkdir()
        (c / "_MASReceipt/receipt").write_bytes(b"r")


class Private(unittest.TestCase):
    """~/.faveshare is a temporary folder, with one iPhone in it."""

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        (self.tmp / "mine").mkdir()
        (self.tmp / "mine/phones").write_text("SECRET-ID\n")
        p = mock.patch.object(t, "MINE", self.tmp / "mine")
        p.start()
        self.addCleanup(p.stop)


class NumberTests(Private):
    def test_version_is_the_next_one_apple_takes(self):
        # Case: newest live; in review; still being prepared; rejected; the code already ahead; nothing at Apple;
        #       1.2.10 listed after 1.2.9.
        # Expected: one higher for the first two; the same for the next two; the code's for the next two; 1.2.11.
        v = lambda version, state: {"version": version, "state": state}
        live = "READY_FOR_SALE"
        for code, known, want in (
            ("1.2.4", [v("1.2.4", live), v("1.2.3", live)], "1.2.5"),
            ("1.2.3", [v("1.2.3", "WAITING_FOR_REVIEW"), v("1.2.2", live)], "1.2.4"),
            ("1.2.4", [v("1.2.5", "PREPARE_FOR_SUBMISSION"), v("1.2.4", live)], "1.2.5"),
            ("1.2.4", [v("1.2.5", "REJECTED"), v("1.2.4", live)], "1.2.5"),
            ("1.3.0", [v("1.2.4", live)], "1.3.0"),
            ("1.0.0", [], "1.0.0"),
            ("1.2.4", [v("1.2.9", live), v("1.2.10", live)], "1.2.11"),
        ):
            with self.subTest(code=code, known=known):
                self.assertEqual(t.next_version(code, known, []), want)

    def test_a_feature_raises_the_middle_number(self):
        # Case: 1.2.4 is live; then 1.3.0 is being prepared already.
        # Expected: 1.3.0 both times.
        known = [{"version": "1.2.4", "state": "READY_FOR_SALE"}]
        self.assertEqual(t.next_version("1.2.4", known, [], feature=True), "1.3.0")
        known.append({"version": "1.3.0", "state": "PREPARE_FOR_SUBMISSION"})
        self.assertEqual(t.next_version("1.2.4", known, [], feature=True), "1.3.0")

    def test_the_second_round_of_a_feature_keeps_its_version(self):
        # Case: 1.2.4 is live. The iPhone's 1.3.0 (36) was built here, the Mac's is at Apple; the user found a bug, and the
        #       next build is made without --feature, then with it.
        # Expected: 1.3.0 (37) for both each time, not 1.2.5 and not 1.4.0.
        (t.MINE / "test-builds.json").write_text(json.dumps([{"app": "iPhone", "version": "1.3.0", "build": "36", "commit": "abc1234"}]))
        live = [{"version": "1.2.4", "state": "READY_FOR_SALE"}]
        with mock.patch.object(t.apple, "builds", lambda: [{"build": "36", "version": "1.3.0", "platform": "MAC_OS"}]), \
             mock.patch.object(t.apple, "versions", lambda p: live), \
             mock.patch.object(t.release, "code_versions", lambda: {"iPhone": ("1.2.4", "34"), "Mac": ("1.2.4", "34")}):
            for feature in (False, True):
                self.assertEqual(t.next_numbers(feature), {"iPhone": ["1.3.0", "37"], "Mac": ["1.3.0", "37"]})

    def test_build_number_is_above_every_one_used(self):
        # Case: Apple has 9 and 35; a Mac test version 1.2.4 (36) was built here and never sent; the code says 34.
        # Expected: 37 for both apps; the Mac stays at 1.2.4, the version of that test version.
        (t.MINE / "test-builds.json").write_text(json.dumps([{"app": "Mac", "version": "1.2.4", "build": "36", "commit": "abc1234"}]))
        with mock.patch.object(t.apple, "builds", lambda: [{"build": b, "version": "1.2.3", "platform": "IOS"} for b in ("9", "35")]), \
             mock.patch.object(t.apple, "versions", lambda p: []), \
             mock.patch.object(t.release, "code_versions", lambda: {"iPhone": ("1.2.4", "34"), "Mac": ("1.2.3", "34")}):
            self.assertEqual(t.next_numbers(), {"iPhone": ["1.2.4", "37"], "Mac": ["1.2.4", "37"]})


class BuildTests(Private):
    def run_build(self, result=0, why=None):
        numbers = {"iPhone": ["1.2.5", "36"], "Mac": ["1.2.4", "36"]}
        with mock.patch.object(t, "not_main", lambda: why), mock.patch.object(t, "next_numbers", lambda feature: numbers), \
             mock.patch.object(t.release, "git", lambda *a: "abc1234\n"), \
             mock.patch.object(t, "BUILDS", self.tmp), mock.patch.object(t.apple, "make", return_value=result) as make:
            code, out = quiet(t.build, argparse.Namespace(feature=False))
        return code, out, make

    def test_a_finished_build_is_remembered_with_its_commit(self):
        # Case: the build works.
        # Expected: both apps in test-builds.json and build.json, found again by version and number; another number isn't.
        self.assertEqual(self.run_build()[0], 0)
        self.assertEqual(t.commit_of("iPhone", "1.2.5", "36"), "abc1234")
        self.assertEqual(t.commit_of("Mac", "1.2.4", "36"), "abc1234")
        self.assertIsNone(t.commit_of("Mac", "1.2.4", "37"))
        self.assertEqual(json.loads((self.tmp / "build36/build.json").read_text())["Mac"], ["1.2.4", "36"])

    def test_a_failed_build_is_not_remembered(self):
        # Case: the build fails.
        # Expected: exit code 1, nothing in test-builds.json; the same command again works, without leftovers.
        self.assertEqual(self.run_build(result=1)[0], 1)
        self.assertEqual(t.test_builds(), [])
        (self.tmp / "build36/half").write_text("x")
        self.assertEqual(self.run_build()[0], 0)
        self.assertFalse((self.tmp / "build36/half").exists())

    def test_only_what_is_on_main_is_built(self):
        # Case: app code that is not on main.
        # Expected: refused with the reason, nothing built.
        code, out, make = self.run_build(why="the app code here is not that of origin/main")
        self.assertEqual(code, 1)
        self.assertIn("not that of origin/main", out)
        make.assert_not_called()


class PhoneTests(Private):
    def install(self, before, after=("1.2.5", "36"), fail=0):
        """Runs `phone` with build 36 and a phone that has `before`; returns exit code, output and the install attempts."""
        folder = self.tmp / "out/phone/FaveShare.app"
        folder.mkdir(parents=True)
        (folder / "Info.plist").write_bytes(plistlib.dumps({"CFBundleShortVersionString": "1.2.5", "CFBundleVersion": "36"}))
        tries = []

        def devicectl(*args, seconds=60):
            if args[1] == "install":
                tries.append(args)
                if len(tries) <= fail:
                    raise OSError("not reachable")
                return {}
            now = after if len(tries) > fail else before
            return {"apps": [{"version": now[0], "bundleVersion": now[1]}] if now else []}
        with mock.patch.object(t, "devicectl", devicectl):
            code, out = quiet(t.phone, argparse.Namespace(dir=str(self.tmp / "out")))
        self.assertNotIn("SECRET-ID", out)
        return code, out, len(tries)

    def test_installs_over_the_older_one(self):
        # Case: the phone has build 34.
        # Expected: installed once, "1.2.4 34 → 1.2.5 (36)", exit code 0; the device id is not shown.
        code, out, tries = self.install(("1.2.4", "34"))
        self.assertEqual((code, tries), (0, 1))
        self.assertIn("1.2.4 34 → 1.2.5 (36)", out)

    def test_never_over_a_newer_one(self):
        # Case: the phone has build 37, whose library build 36 may not understand.
        # Expected: nothing installed, exit code 1, and why.
        code, out, tries = self.install(("1.2.5", "37"))
        self.assertEqual((code, tries), (1, 0))
        self.assertIn("newer", out)

    def test_a_failed_attempt_is_repeated_once(self):
        # Case: the first attempt fails.
        # Expected: installed with the second.
        self.assertEqual(self.install(("1.2.4", "34"), fail=1)[::2], (0, 2))

    def test_two_failed_attempts_are_an_error(self):
        # Case: both attempts fail.
        # Expected: exit code 1 after exactly two.
        self.assertEqual(self.install(("1.2.4", "34"), fail=2)[::2], (1, 2))

    def test_says_so_when_the_phone_still_has_the_old_one(self):
        # Case: the tool reports success, the phone still has build 34.
        # Expected: exit code 1.
        self.assertEqual(self.install(("1.2.4", "34"), after=("1.2.4", "34"))[0], 1)

    def test_an_error_keeps_its_code_but_not_the_name_of_the_phone(self):
        # Case: Apple's tool fails with code 1002 and a message that names the phone.
        # Expected: the code is passed on, the name is not.
        def run(cmd, **_):
            Path(cmd[-1]).write_text(json.dumps({"error": {"domain": "com.example", "code": 1002, "userInfo": {"d": "Anna's iPhone"}}}))
            return mock.Mock(returncode=1)
        with mock.patch.object(t.subprocess, "run", run), self.assertRaises(OSError) as e:
            t.devicectl("device", "info")
        self.assertIn("com.example 1002", str(e.exception))
        self.assertNotIn("Anna", str(e.exception))

    def test_needs_the_yes(self):
        # Case: without --approved.
        # Expected: wrong usage, no device is asked.
        with mock.patch.object(sys, "argv", ["try", "phone", "x"]), mock.patch.object(t, "devicectl") as d, \
             contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit) as e:
            t.main()
        self.assertEqual(e.exception.code, 2)
        d.assert_not_called()


class StatusTests(Private):
    def test_the_mac_app_is_the_one_from_apple(self):
        # Case: a build made here, one with another id, and the one from TestFlight under the name "FaveShare 2".
        # Expected: the last one's version; none when it is missing.
        self.assertIsNone(t.on_mac(self.tmp))
        app(self.tmp, "FaveShare Dev.app", "9.9.9", "99", receipt=False)
        app(self.tmp, "FaveShare.app", "1.2.1", "26", bundle="com.localpocket.mac")
        app(self.tmp, "FaveShare 2.app", "1.2.3", "35")
        self.assertEqual(t.on_mac(self.tmp), ("1.2.3", "35"))

    def test_says_what_each_device_misses(self):
        # Case: TestFlight has main's build; the Mac one that is two changes older; the iPhone gives an unexpected answer;
        #       GitHub doesn't answer.
        # Expected: "up to date", "2 changes behind", and "?" with the reason; no device id; it says that main may be newer.
        def phone(_):
            raise KeyError("apps")
        with mock.patch.object(t, "on_testflight", lambda a: ("1.2.5", "36")), mock.patch.object(t, "on_mac", lambda: ("1.2.3", "35")), \
             mock.patch.object(t, "on_phone", phone), mock.patch.object(t, "commit_of", lambda a, v, b: b), \
             mock.patch.object(t.release, "git", lambda *a: "main\n"), mock.patch.object(t, "fetch_main", lambda: False), \
             mock.patch.object(t.release, "changes_since", lambda a, c, ref: ["x", "y"] if c == "35" else []):
            code, out = quiet(t.status, None)
        self.assertEqual(code, 0)
        self.assertIn("TestFlight, Mac: 1.2.5 (36), up to date", out)
        self.assertIn("this Mac, Mac: 1.2.3 (35), 2 changes behind", out)
        self.assertIn("my iPhone, iPhone: ? (KeyError: 'apps')", out)
        self.assertNotIn("SECRET-ID", out)
        self.assertIn("GitHub doesn't answer", out)

    def test_an_unknown_build_is_not_called_up_to_date(self):
        # Case: a build whose commit nobody wrote down.
        # Expected: it says so.
        with mock.patch.object(t, "on_testflight", lambda a: None), mock.patch.object(t, "on_mac", lambda: ("1.0.0", "1")), \
             mock.patch.object(t, "on_phone", lambda p: None), mock.patch.object(t, "fetch_main", lambda: True), mock.patch.object(t.release, "git", lambda *a: "main\n"):
            _, out = quiet(t.status, None)
        self.assertIn("this Mac, Mac: 1.0.0 (1), built from an unknown commit", out)
        self.assertNotIn("up to date", out)

    def test_silent_on_other_computers(self):
        # Case: no iPhone noted and no key for App Store Connect, as on GitHub.
        # Expected: no output, exit code 0.
        (t.MINE / "phones").unlink()
        with mock.patch.object(t.apple, "HOME", self.tmp):
            self.assertEqual(quiet(t.status, None), (0, ""))


if __name__ == "__main__":
    unittest.main()
