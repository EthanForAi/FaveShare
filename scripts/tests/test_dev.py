"""Tests of scripts/dev: python3 -m unittest discover -s scripts/tests"""
import contextlib
import importlib.machinery
import importlib.util
import io
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True   # no scripts/devc next to the script
DEV = Path(__file__).resolve().parent.parent / "dev"
loader = importlib.machinery.SourceFileLoader("dev", str(DEV))
dev = importlib.util.module_from_spec(importlib.util.spec_from_loader("dev", loader))
loader.exec_module(dev)

CRATES = dev.crate_deps()
PACKAGES = dev.package_deps()


def plan(*files):
    return dev.plan_for(list(files), CRATES, PACKAGES)


class PlanTests(unittest.TestCase):
    def test_core_source_tests_dependents_and_both_bridges(self):
        # Case: product code of lp-crypto changed.
        # Expected: lp-crypto and all crates built on it, the Swift and Kotlin bridges; no app tests.
        p = plan("core/crates/lp-crypto/src/join.rs")
        self.assertEqual(p.crates, {"lp-crypto", "lp-node", "lp-ffi", "lp-cli"})
        self.assertEqual(p.swift, {"LocalPocketRustCore"})
        self.assertEqual(p.gradle, {"core"})
        self.assertFalse(p.mac or p.ios)

    def test_core_test_file_tests_only_its_crate(self):
        # Case: only test files of lp-model changed, the crate everything depends on.
        # Expected: lp-model alone.
        for f in ("core/crates/lp-model/tests/a.rs", "core/crates/lp-model/src/tests/a.rs",
                  "core/crates/lp-model/src/tests.rs"):
            p = plan(f)
            self.assertEqual((p.crates, p.swift, p.gradle), ({"lp-model"}, set(), set()), f)

    def test_bridge_source_reaches_every_app(self):
        # Case: lp-ffi changed, so the generated bindings may change.
        # Expected: both Apple apps and all Kotlin modules.
        p = plan("core/crates/lp-ffi/src/types.rs")
        self.assertTrue(p.mac and p.ios)
        self.assertEqual(p.gradle, {"core", "shared", "android", "windows"})

    def test_lock_file_tests_every_crate(self):
        # Case: a dependency version changed. Expected: every crate.
        self.assertEqual(plan("core/Cargo.lock").crates, set(CRATES))

    def test_shared_swift_reaches_dependents_and_apps(self):
        # Case: LocalPocketKit source changed. Expected: the packages on top of it and both apps.
        p = plan("apple/Packages/LocalPocketKit/Sources/LocalPocketKit/MockCore.swift")
        self.assertEqual(p.swift, {"LocalPocketKit", "LocalPocketRustCore", "LocalPocketPlatform"})
        self.assertTrue(p.mac and p.ios)

    def test_one_app_stays_one_app(self):
        # Case: only iPhone code changed. Expected: only the iPhone tests.
        p = plan("apple/iOS/ShareExtension/ShareViewController.swift")
        self.assertTrue(p.ios)
        self.assertFalse(p.mac or p.crates or p.swift or p.gradle)

    def test_shared_kotlin_reaches_both_apps(self):
        # Case: kotlin/shared changed. Expected: shared, Android and Windows, not the core module.
        self.assertEqual(plan("kotlin/shared/src/a.kt").gradle, {"shared", "android", "windows"})

    def test_release_files_run_the_script_tests(self):
        # Case: the release script, its record of builds, a text on Google Play, or a page of the website changed.
        # Expected: the script tests; the page is also named as not covered, because nothing checks how it looks.
        for f in ("scripts/release", "scripts/release_apple.py", "release/releases.json", "release/google-play/de-DE/full_description.txt"):
            self.assertTrue(plan(f).scripts, f)
            self.assertEqual(plan(f).uncovered, [], f)
        p = plan("website/download.html")
        self.assertTrue(p.scripts)
        self.assertEqual(p.uncovered, ["website/download.html"])

    def test_strings_are_checked_after_the_apps_that_use_them(self):
        # Case: only a translation for Android changed; iPhone code changed.
        # Expected: the strings check without building an Apple app; the check as the last step after the iPhone app.
        names = lambda p: [[s.name for s in lane] for lane in dev.lanes_for(p)]
        self.assertEqual(names(plan("kotlin/android/l10n/Android.xcstrings")), [["strings"], [], ["kotlin android"], []])
        self.assertEqual(names(plan("apple/iOS/LocalPocketiOS/App/A.swift"))[3], ["iOS project", "iOS app tests", "strings"])

    def test_untested_files_are_named(self):
        # Case: files without automatic tests, and documents.
        # Expected: the first are reported, documents are silently fine.
        p = plan("website/index.html", "apple/iOS/LocalPocketiOSUITests/A.swift", "docs/a.md")
        self.assertEqual(p.uncovered, ["website/index.html", "apple/iOS/LocalPocketiOSUITests/A.swift"])
        self.assertFalse(any(dev.lanes_for(p)))

    def test_apple_only_drops_rust_and_kotlin(self):
        # Case: the bridge changed (it reaches everything), with --apple as in CI.
        # Expected: the same Swift packages, both apps and then their strings, no Rust, Kotlin or script tests.
        full = plan("core/crates/lp-ffi/src/types.rs", "scripts/dev")
        names = [s.name for lane in dev.lanes_for(dev.only_apple(full)) for s in lane]
        self.assertEqual(names, ["swift LocalPocketRustCore", "Mac project", "Mac app tests", "iOS project", "iOS app tests", "strings"])

    def test_android_only_drops_everything_but_android_and_its_kotlin(self):
        # Case: the bridge changed (it reaches everything), with --android as in CI; then Windows code alone.
        # Expected: the core, shared and Android modules, no Rust, Swift, Windows or script tests; then nothing.
        full = plan("core/crates/lp-ffi/src/types.rs", "scripts/dev")
        names = [s.name for lane in dev.lanes_for(dev.only_android(full)) for s in lane]
        self.assertEqual(names, ["kotlin core", "kotlin shared", "kotlin android"])
        self.assertFalse(any(dev.lanes_for(dev.only_android(plan("kotlin/windows/src/a.kt")))))

    def test_testkit_only_with_lp_sync(self):
        # Case: only lp-model's tests run. Expected: no lp-sync feature (cargo would refuse it).
        rust = dev.lanes_for(plan("core/crates/lp-model/tests/a.rs"))[0]
        self.assertNotIn("lp-sync/testkit", rust[0].cmd)

    def test_windows_gets_a_fresh_test_peer_first(self):
        # Case: the Windows tests run. Expected: the lp program they start is built before them.
        names = [s.name for s in dev.lanes_for(plan("kotlin/windows/src/a.kt"))[2]]
        self.assertEqual(names, ["lp test peer", "kotlin windows"])


class RunTests(unittest.TestCase):
    def step(self, name, script, **kw):
        return dev.Step(name, ["bash", "-c", script], **kw)

    def test_failures_are_reported_and_do_not_stop_other_steps(self):
        # Case: a lane with a failing step, a passing one and one that runs no tests.
        # Expected: the failing and the empty step are named, in order.
        with tempfile.TemporaryDirectory(dir=dev.ROOT / "core") as d, contextlib.redirect_stdout(io.StringIO()):
            with mock.patch.object(dev, "LOGS", Path(d)):
                failed = dev.run_lanes([[self.step("bad", "exit 3", tests=False),
                                         self.step("good", "echo 'Ran 2 tests in 1s'"),
                                         self.step("empty", "true")], [], []])
        self.assertEqual(failed, ["bad", "empty"])


class NightlyTests(unittest.TestCase):
    def test_simulation_takes_other_numbers_every_day(self):
        # Case: the core part on two days in a row.
        # Expected: 20,000 seeds each time, and the two ranges don't overlap.
        first, second = (dev.nightly_steps("core", day)[0].cmd for day in (20_000, 20_001))
        self.assertIn("LP_SIM_SEEDS=20000", first)
        self.assertIn("LP_SIM_FROM=2000000000", first)
        self.assertIn("LP_SIM_FROM=2000100000", second)

    def test_ui_tests_not_unit_tests(self):
        # Case: the iPhone and the Mac part.
        # Expected: only the UI test target runs; the Mac uses its own scheme.
        for part, target in (("iphone", "LocalPocketiOSUITests"), ("mac", "LocalPocketMacUITests")):
            cmd = dev.nightly_steps(part, 1)[-1].cmd
            self.assertEqual([x for x in cmd if x.startswith("-only-testing")], [f"-only-testing:{target}"])
        self.assertIn("LocalPocketMac-UITests", cmd)

    def nightly(self, *args, env=None, emulator=None):
        ran = []
        with mock.patch.dict(dev.os.environ, env or {}), mock.patch.object(dev, "running_emulator", lambda: emulator), \
                mock.patch.object(dev, "app_lock", contextlib.nullcontext), \
                mock.patch.object(dev, "run", lambda s: ran.append(s.name) or True), contextlib.redirect_stdout(io.StringIO()):
            if env is None:
                dev.os.environ.pop("CI", None)
            code = dev.nightly(dev.argparse.Namespace(part=args[0], take_mouse="--take-mouse" in args))
            return code, ran, dev.os.environ.get("ANDROID_SERIAL")

    def test_mac_part_asks_before_it_takes_the_mouse(self):
        # Case: the Mac part on a developer's Mac without and with --take-mouse, and on GitHub.
        # Expected: refused with code 2 and nothing run; then run; run.
        self.assertEqual(self.nightly("mac")[:2], (2, []))
        self.assertEqual(self.nightly("mac", "--take-mouse")[0], 0)
        self.assertEqual(self.nightly("mac", env={"CI": "true"})[0], 0)

    def test_android_part_never_uses_a_phone(self):
        # Case: no emulator runs; then one does.
        # Expected: refused with code 2 and nothing run; then the tests are bound to that emulator.
        self.assertEqual(self.nightly("android")[:2], (2, []))
        self.assertEqual(self.nightly("android", emulator="emulator-5554"), (0, ["Android UI tests"], "emulator-5554"))


class WorktreesTests(unittest.TestCase):
    """A small repository of its own: main with one file, and worktrees next to it."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.top = Path(self.tmp.name).resolve()
        self.main = self.top / "main"
        self.main.mkdir()
        self.git(self.main, "init", "-q", "-b", "main")
        self.commit(self.main, "a.txt", "one")
        patch = mock.patch.object(dev, "ROOT", self.main)
        patch.start()
        self.addCleanup(patch.stop)

    def git(self, folder, *args):
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@example.com", *args], cwd=folder, check=True,
                       capture_output=True)

    def commit(self, folder, name, text):
        (folder / name).write_text(text)
        self.git(folder, "add", name)
        self.git(folder, "commit", "-qm", f"{name} {text}")

    def worktree(self, name):
        self.git(self.main, "worktree", "add", "-q", "-b", name, str(self.top / name))
        return self.top / name

    def verdicts(self, used=()):
        out = io.StringIO()
        with mock.patch.object(dev, "used_folders", lambda: {str(u) for u in used}), contextlib.redirect_stdout(out):
            self.assertEqual(dev.worktrees(None), 0)
        found, title, name = {}, "", ""
        for line in out.getvalue().splitlines():
            if not line.startswith(" "):
                title = line.split(":")[0].split(" (")[0]
            elif not line.startswith("      "):
                name = line.split()[0]
                found[name] = (title, [])
            else:
                found[name][1].append(line.strip())
        return found

    def test_finished_with_only_build_output(self):
        # Case: a worktree at main's commit with build folders, a generated Xcode project and a deleted file.
        # Expected: finished, no reasons; the main checkout is left alone.
        w = self.worktree("done")
        for f in ("core/target/x.o", "apple/Mac/App.xcodeproj/project.pbxproj", "kotlin/local.properties"):
            (w / f).parent.mkdir(parents=True, exist_ok=True)
            (w / f).write_text("built")
        (w / "a.txt").unlink()
        self.assertEqual(self.verdicts(), {"main": ("Leave alone", ["the main checkout"]), "done": ("Finished", [])})

    def test_unsaved_work_is_named(self):
        # Case: one worktree with a changed file, one with a new file that git ignores, one with a commit main lacks.
        # Expected: all three must be looked at, each with its own reason.
        (self.worktree("changed") / "a.txt").write_text("mine")
        new = self.worktree("new")
        (self.main / ".git/info/exclude").write_text("*.apk\n")
        (new / "App.apk").write_text("x")
        self.commit(self.worktree("ahead"), "b.txt", "two")
        found = self.verdicts()
        self.assertEqual(found["changed"], ("Look first", ["1 changed, not committed: a.txt"]))
        self.assertEqual(found["new"], ("Look first", ["1 new, not committed: App.apk"]))
        self.assertEqual(found["ahead"][0], "Look first")
        self.assertRegex(found["ahead"][1][0], r"^commit not in main: [0-9a-f]{7} b\.txt two$")

    def test_content_that_main_has_is_not_lost(self):
        # Case: a file changed to what main has today, a new file main once had, and a commit main took over as its own.
        # Expected: finished.
        w, picked = self.worktree("same"), self.worktree("picked")
        self.commit(picked, "c.txt", "three")
        self.commit(self.main, "a.txt", "two")
        self.git(self.main, "cherry-pick", "picked")
        (w / "a.txt").write_text("two")
        (w / "copy.txt").write_text("one")
        found = self.verdicts()
        self.assertEqual((found["same"], found["picked"]), (("Finished", []), ("Finished", [])))

    def test_used_worktree_is_left_alone(self):
        # Case: a program works in a folder of one worktree; another has a name that only begins the same.
        # Expected: the first is left alone, the second is finished.
        w = self.worktree("work")
        self.worktree("work-2")
        found = self.verdicts(used=[w / "core"])
        self.assertEqual(found["work"], ("Leave alone", ["a program is running in it"]))
        self.assertEqual(found["work-2"], ("Finished", []))

    def test_a_folder_that_is_gone(self):
        # Case: someone deleted the folder by hand; git still lists it.
        # Expected: the list still works and calls it finished.
        w = self.worktree("gone")
        dev.shutil.rmtree(w)
        self.assertEqual(self.verdicts()["gone"], ("Finished", []))


class SecondTryTests(unittest.TestCase):
    def test_only_tests_that_passed_later_are_named(self):
        # Case: one test passes, one fails and then passes, one fails twice.
        # Expected: only the second is named; a test that failed twice fails the run anyway.
        line = "Test Case '-[AppUITests.{}]' {} (1.0 seconds).\n"
        log = "".join(line.format(*x) for x in (("A testOne", "passed"), ("A testTwo", "failed"), ("A testTwo", "passed"),
                                                ("B testThree", "failed"), ("B testThree", "failed")))
        self.assertEqual(dev.second_tries(log), ["A testTwo"])


class CountTests(unittest.TestCase):
    def test_counts(self):
        # Case: output of each runner. Expected: cargo adds up, XCTest totals are not added twice.
        self.assertEqual(dev.count_tests("test result: ok. 3 passed; 0 failed;\ntest result: FAILED. 4 passed; 1 failed;"), 8)
        self.assertEqual(dev.count_tests("Executed 5 tests, with 0\nExecuted 9 tests, with 0\n"), 9)
        self.assertEqual(dev.count_tests("Test run with 12 tests in 3 suites passed"), 12)
        self.assertEqual(dev.count_tests("nothing"), 0)


if __name__ == "__main__":
    unittest.main()
