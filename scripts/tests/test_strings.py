"""Tests of scripts/strings: python3 -m unittest discover -s scripts/tests"""
import copy
import importlib.machinery
import importlib.util
import json
import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
FILE = Path(__file__).resolve().parent.parent / "strings"
loader = importlib.machinery.SourceFileLoader("strings_tool", str(FILE))
strings = importlib.util.module_from_spec(importlib.util.spec_from_loader("strings_tool", loader))
loader.exec_module(strings)


def texts(english, **other):
    """A string for FILE.json: the English text as every translation, except the ones given."""
    return {"in": ["iphone"], **{lang: english for lang in strings.LANGUAGES}, **other}


def empty():
    return {name: {"strings": {}} for name in strings.CATALOGS}


class PlaceholderTests(unittest.TestCase):
    def test_what_a_translation_must_keep(self):
        # Case: translations of "%@ sent %lld files **now**": good, reordered with and without positions,
        # one placeholder lost, bold lost, empty.
        # Expected: only the good one and the one with positions pass.
        en = "%@ sent %lld files **now**"
        self.assertIsNone(strings.problem(en, "%@ a envoyé %lld **ok**"))
        self.assertIsNone(strings.problem(en, "%2$lld de %1$@ **ok**"))
        for bad in ("%lld de %@ **ok**", "%@ **ok**", "%@ sent %lld", "", None):
            self.assertIsNotNone(strings.problem(en, bad), bad)

    def test_percent_sign_is_no_placeholder(self):
        # Case: "100%% of %@". Expected: "%@ : 100 %%" passes.
        self.assertIsNone(strings.problem("100%% of %@", "%@ : 100 %%"))


class AddTests(unittest.TestCase):
    def test_a_missing_language_is_refused_by_name(self):
        # Case: a new string without Thai.
        # Expected: refused, "th" is named.
        new = {"Hello": texts("Hello")}
        del new["Hello"]["th"]
        self.assertEqual(strings.merge(new, empty(), False), ["'Hello': missing in th"])

    def test_wrong_places_and_languages_are_refused(self):
        # Case: "in" names no catalog; a language the apps don't have.
        # Expected: both refused.
        self.assertIn("must name some of", strings.merge({"A": texts("A") | {"in": ["ipad"]}}, empty(), False)[0])
        self.assertIn("unknown xx", strings.merge({"A": texts("A", xx="A")}, empty(), False)[0])

    def test_existing_text_changes_only_on_purpose(self):
        # Case: "Hello" is there; the same again, then with another German text, then that with --replace.
        # Expected: fine; refused; written, and the comment of the old entry stays.
        c = empty()
        self.assertEqual(strings.merge({"Hello": texts("Hello") | {"comment": "Greeting"}}, c, False), [])
        self.assertEqual(strings.merge({"Hello": texts("Hello")}, c, False), [])
        self.assertIn("already in iphone", strings.merge({"Hello": texts("Hello", de="Hallo")}, c, False)[0])
        self.assertEqual(strings.merge({"Hello": texts("Hello", de="Hallo")}, c, True), [])
        entry = c["iphone"]["strings"]["Hello"]
        self.assertEqual((strings.values(entry)["de"], entry["comment"]), ("Hallo", "Greeting"))

    def test_new_strings_go_to_their_place_and_leave_the_rest(self):
        # Case: "B" into a catalog with C, A, D (not sorted).
        # Expected: right behind A; the others keep their order.
        self.assertEqual(list(strings.insert({"C": 1, "A": 2, "D": 3}, "B", 0)), ["C", "A", "B", "D"])
        self.assertEqual(list(strings.insert({"C": 1}, "B", 0)), ["B", "C"])

    def test_the_real_catalogs_survive_reading_and_writing(self):
        # Case: every catalog of the apps, written the way `add` writes it.
        # Expected: byte for byte the same file, so a change shows only the new strings.
        for path in strings.CATALOGS.values():
            text = (strings.ROOT / path).read_text(encoding="utf-8")
            self.assertEqual(json.dumps(json.loads(text), ensure_ascii=False, indent=2) + "\n", text, path)


class CatalogTests(unittest.TestCase):
    def test_a_lost_translation_is_found_in_the_real_catalog(self):
        # Case: the iPhone catalog as it is; then without the Japanese text of one string.
        # Expected: no problem; exactly that string and language.
        catalog = strings.read("iphone")
        self.assertEqual(strings.catalog_problems(catalog), [])
        broken = copy.deepcopy(catalog)
        del broken["strings"]["Send link"]["localizations"]["ja"]
        self.assertEqual(strings.catalog_problems(broken), ["'Send link': missing in ja"])


class FindTests(unittest.TestCase):
    def test_words_match_from_their_start(self):
        # Case: "move" in "Moved to" and in "Removed"; "移到" inside a Chinese sentence; no text at all.
        # Expected: yes, no, yes, no.
        self.assertTrue(strings.matches("move", "Moved to %@"))
        self.assertFalse(strings.matches("move", "Removed"))
        self.assertTrue(strings.matches("移到", "已移到“%@”"))
        self.assertFalse(strings.matches("move", None))

    def test_android_and_windows_are_named_too(self):
        # Case: a string of the iPhone and Mac catalogs, which Android and Windows read; one for the share sheet.
        # Expected: all four apps; the share sheet alone.
        self.assertEqual(strings.seen_in(["iphone", "mac"]), ["iphone", "android", "mac", "windows"])
        self.assertEqual(strings.seen_in(["share"]), ["share"])


class BuildTests(unittest.TestCase):
    def test_strings_come_from_the_newest_list_of_files_that_still_exist(self):
        # Case: two builds list A.swift (old: "Old", new: "New"); B.swift was deleted; C.swift changed after the build;
        # a test target lists "Test".
        # Expected: only "New", with its place.
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for n in ("A", "C"):
                (root / f"{n}.swift").write_text("")
                os.utime(root / f"{n}.swift", (100, 100) if n == "A" else (900, 900))

            def built(folder, target, source, key, when):
                f = root / f"apple/iOS/{folder}/Build/Intermediates.noindex/x/{target}.build/Objects-normal/arm64/{source}.stringsdata"
                f.parent.mkdir(parents=True, exist_ok=True)
                f.write_text(json.dumps({"source": str(root / f"{source}.swift"), "tables": {
                    "Localizable": [{"key": key, "location": {"startingLine": 7}}]}}))
                os.utime(f, (when, when))
            built("build-device", "LocalPocketiOS", "A", "Old", 200)
            built("build", "LocalPocketiOS", "A", "New", 300)
            built("build", "LocalPocketiOS", "B", "Deleted", 300)
            built("build", "LocalPocketiOS", "C", "Changed", 300)
            built("build", "LocalPocketiOSTests", "A", "Test", 400)
            self.assertEqual(strings.used_in_builds(root), {"iphone": {"New": "A.swift:7"}})


if __name__ == "__main__":
    unittest.main()
