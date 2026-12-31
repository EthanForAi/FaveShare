"""Tests of scripts/dev: python3 -m unittest discover -s scripts/tests"""
import contextlib
import importlib.machinery
import importlib.util
import io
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
        # Case: the release script, its record of builds, or a page of the website changed.
        # Expected: the script tests; the page is also named as not covered, because nothing checks how it looks.
        for f in ("scripts/release", "scripts/release_apple.py", "release/releases.json"):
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


class CountTests(unittest.TestCase):
    def test_counts(self):
        # Case: output of each runner. Expected: cargo adds up, XCTest totals are not added twice.
        self.assertEqual(dev.count_tests("test result: ok. 3 passed; 0 failed;\ntest result: FAILED. 4 passed; 1 failed;"), 8)
        self.assertEqual(dev.count_tests("Executed 5 tests, with 0\nExecuted 9 tests, with 0\n"), 9)
        self.assertEqual(dev.count_tests("Test run with 12 tests in 3 suites passed"), 12)
        self.assertEqual(dev.count_tests("nothing"), 0)


if __name__ == "__main__":
    unittest.main()
