#!/usr/bin/env python3
"""Export the Apple String Catalogs to Compose Multiplatform string resources (design §5.3).

Sources (the Apple catalogs stay the source of truth):
    apple/iOS/LocalPocketiOS/Resources/Localizable.xcstrings   (Android follows the iPhone app)
    apple/Mac/LocalPocketMac/Resources/Localizable.xcstrings   (Windows follows the Mac app)

Output (generated, checked in so Gradle builds need no Python):
    kotlin/shared/src/commonMain/composeResources/values[-<qualifier>]/strings.xml
    kotlin/shared/src/commonMain/kotlin/com/localpocket/shared/StringKeys.kt

Usage:
    scripts/l10n_export_kotlin.py            write the files
    scripts/l10n_export_kotlin.py --check    exit 1 if the files are out of date

Key naming (stable, so both platform UIs can reference strings as Res.string.<key>):
    - The key is the English source string in snake_case: lower case, every run of characters
      other than a-z/0-9 becomes "_", placeholders (%@, %lld, %1$@ ...) become "x".
      "Up to date" -> up_to_date, "Free up %@ and try again." -> free_up_x_and_try_again.
    - A key longer than 40 characters is cut at a word boundary and gets "_" + the first 6 hex
      digits of the SHA-1 of the source string; so do keys that would start with a digit
      (prefixed "s_") and keys whose slug two different source strings share. A key therefore
      only changes when its English source string changes.
    - When the iPhone and Mac catalogs translate the same source string differently, the iPhone
      wording keeps the key and the Mac wording is exported as <key>_mac (Windows uses it).
    - StringKeys.byEnglish maps every English source string to its key; CoreText (core module)
      uses it to translate the lines the core adapters word.

Placeholders: Apple %@ / %lld / %d / %ld and positional %1$@ become Compose's positional
%1$s / %1$d; "%%" becomes "%". Plural variations (if a catalog ever has them) become
<plurals>. Languages: the 21 app languages; zh-Hans -> values-zh-rCN (+ values-zh), zh-Hant ->
values-zh-rTW (+ values-zh-rHK), pt-BR -> values-pt-rBR, English is the default values/.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import re
import sys
from pathlib import Path
from xml.sax.saxutils import escape

ROOT = Path(__file__).resolve().parent.parent
IOS = ROOT / "apple/iOS/LocalPocketiOS/Resources/Localizable.xcstrings"
MAC = ROOT / "apple/Mac/LocalPocketMac/Resources/Localizable.xcstrings"
RES = ROOT / "kotlin/shared/src/commonMain/composeResources"
KEYS_KT = ROOT / "kotlin/shared/src/commonMain/kotlin/com/localpocket/shared/StringKeys.kt"

LANGS = ["en", "ar", "de", "es", "fr", "hi", "id", "it", "ja", "ko", "ms", "nl", "pl", "pt-BR", "ru",
         "th", "tr", "uk", "vi", "zh-Hans", "zh-Hant"]
QUALIFIERS = {
    "en": ["values"],
    "pt-BR": ["values-pt-rBR"],
    "zh-Hans": ["values-zh-rCN", "values-zh"],
    "zh-Hant": ["values-zh-rTW", "values-zh-rHK"],
}
MAX_KEY = 40
PLACEHOLDER = re.compile(r"%(?:(\d+)\$)?(?:ll|l|h|q|z)?([@dius])")


def qualifiers(lang: str) -> list[str]:
    return QUALIFIERS.get(lang, [f"values-{lang}"])


def h6(s: str) -> str:
    return hashlib.sha1(s.encode("utf-8")).hexdigest()[:6]


def slug(source: str) -> tuple[str, bool]:
    """(slug, needs_hash)."""
    s = PLACEHOLDER.sub(" x ", source).lower()
    s = re.sub(r"[^a-z0-9]+", "_", s).strip("_")
    needs = False
    if not s:
        return "s", True
    if s[0].isdigit():
        s, needs = "s_" + s, True
    if len(s) > MAX_KEY:
        cut = s[:MAX_KEY]
        if "_" in cut and s[MAX_KEY] != "_":
            cut = cut[: cut.rfind("_")]
        s, needs = cut.strip("_"), True
    return s, needs


def to_compose(fmt: str) -> str:
    """Apple format string -> Compose resource text (positional %N$s / %N$d)."""
    out, i, n = [], 0, 0
    while i < len(fmt):
        if fmt.startswith("%%", i):
            out.append("%")
            i += 2
            continue
        m = PLACEHOLDER.match(fmt, i)
        if m:
            if m.group(1):
                pos = int(m.group(1))
            else:
                n += 1
                pos = n
            out.append(f"%{pos}${'s' if m.group(2) == '@' else 'd'}")
            i = m.end()
            continue
        out.append(fmt[i])
        i += 1
    return "".join(out)


def xml_text(s: str) -> str:
    s = escape(s).replace("\\", "\\\\").replace("\n", "\\n").replace("\t", "\\t")
    return s


def load(path: Path) -> dict[str, dict[str, object]]:
    """source -> {lang: str | {"plural": {quantity: str}}}; English falls back to the source."""
    data = json.loads(path.read_text(encoding="utf-8"))
    out: dict[str, dict[str, object]] = {}
    for source, entry in data["strings"].items():
        if not source.strip():
            continue
        locs = entry.get("localizations", {})
        values: dict[str, object] = {}
        for lang in LANGS:
            loc = locs.get(lang)
            if loc is None:
                continue
            if "stringUnit" in loc:
                values[lang] = loc["stringUnit"]["value"]
            elif "plural" in loc.get("variations", {}):
                values[lang] = {"plural": {q: v["stringUnit"]["value"] for q, v in loc["variations"]["plural"].items()}}
            elif "variations" in loc:
                # Device variations (iphone/mac/...): take "other", else the first.
                var = next(iter(loc["variations"].values()))
                pick = var.get("other") or next(iter(var.values()))
                if "stringUnit" in pick:
                    values[lang] = pick["stringUnit"]["value"]
        if "en" not in values:
            values["en"] = source
        out[source] = values
    return out


def build() -> dict[Path, str]:
    ios, mac = load(IOS), load(MAC)
    sources = sorted(set(ios) | set(mac))
    entries: list[tuple[str, str, dict[str, object]]] = []   # (source, variant, values)
    for s in sources:
        if s in ios:
            entries.append((s, "", ios[s]))
            if s in mac and mac[s] != ios[s] and any(mac[s].get(l) not in (None, ios[s].get(l)) for l in LANGS):
                merged = dict(ios[s])
                merged.update(mac[s])
                entries.append((s, "_mac", merged))
        else:
            entries.append((s, "", mac[s]))

    slugs: dict[str, list[str]] = {}
    for s in sources:
        slugs.setdefault(slug(s)[0], []).append(s)
    key_of: dict[str, str] = {}
    for s in sources:
        base, needs = slug(s)
        if needs or len(slugs[base]) > 1:
            base = f"{base}_{h6(s)}"
        key_of[s] = base
    assert len(set(key_of.values())) == len(key_of), "duplicate keys"

    files: dict[Path, str] = {}
    for lang in LANGS:
        lines = ['<?xml version="1.0" encoding="utf-8"?>',
                 "<!-- Generated by scripts/l10n_export_kotlin.py from the Apple String Catalogs. Do not edit. -->",
                 "<resources>"]
        for source, variant, values in entries:
            v = values.get(lang)
            if v is None:
                continue
            key = key_of[source] + variant
            if isinstance(v, dict):
                lines.append(f'    <plurals name="{key}">')
                for q, text in v["plural"].items():
                    lines.append(f'        <item quantity="{q}">{xml_text(to_compose(text))}</item>')
                lines.append("    </plurals>")
            else:
                lines.append(f'    <string name="{key}">{xml_text(to_compose(v))}</string>')
        lines.append("</resources>")
        body = "\n".join(lines) + "\n"
        for q in qualifiers(lang):
            files[RES / q / "strings.xml"] = body

    kt = ["// Generated by scripts/l10n_export_kotlin.py from the Apple String Catalogs. Do not edit.",
          "package com.localpocket.shared", "",
          "/** English source string (Apple catalog key) → Compose string resource key (Res.string.<key>). */",
          "object StringKeys {",
          "    /** Keys whose Mac wording differs from the iPhone wording also exist as <key>_mac. */",
          "    val macVariants: Set<String> = setOf(",
          *[f"        {json.dumps(key_of[s])}," for s, v, _ in entries if v == "_mac"],
          "    )", "",
          "    val byEnglish: Map<String, String> = mapOf(",
          *[f"        {kotlin_str(s)} to {json.dumps(key_of[s])}," for s in sources],
          "    )",
          "}", ""]
    files[KEYS_KT] = "\n".join(kt)
    return files


def kotlin_str(s: str) -> str:
    out = json.dumps(s, ensure_ascii=False)
    return out.replace("$", "\\$")


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--check", action="store_true", help="fail if the generated files are out of date")
    args = ap.parse_args()
    files = build()
    stale = [p for p, text in files.items() if not p.is_file() or p.read_text(encoding="utf-8") != text]
    if args.check:
        for p in stale:
            print(f"out of date: {p.relative_to(ROOT)}")
        return 1 if stale else 0
    for p in stale:
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(files[p], encoding="utf-8")
    n = sum(1 for _ in re.finditer("<string ", files[RES / "values" / "strings.xml"]))
    print(f"l10n_export_kotlin: {n} strings, {len(LANGS)} languages, {len(stale)} files written")
    return 0


if __name__ == "__main__":
    sys.exit(main())
