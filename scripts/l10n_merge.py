#!/usr/bin/env python3
"""Merge per-language translations into the apps' string catalogs and write App Store metadata.

    python3 scripts/l10n_merge.py <dir>            merge <dir> into the catalogs and store metadata
    python3 scripts/l10n_merge.py --extract <dir>  write <dir>/source.json and store-en.json to translate

<dir> holds <lang>.json (catalog key -> text; Info.plist keys as "plist:<mac|ios|share>:<key>") and
store-<lang>.json (name, subtitle, promotional_text, keywords, release_notes, description_ios,
description_mac). Existing translations for other languages are left as they are; a language
present in <dir> replaces that language's values. Bundle names always stay "FaveShare".
"""
import json
import os
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CATALOGS = {
    "apple/Mac/LocalPocketMac/Resources/Localizable.xcstrings": None,
    "apple/iOS/LocalPocketiOS/Resources/Localizable.xcstrings": None,
    "apple/iOS/ShareExtension/Localizable.xcstrings": None,
    "apple/Mac/LocalPocketMac/Resources/InfoPlist.xcstrings": "mac",
    "apple/iOS/LocalPocketiOS/Resources/InfoPlist.xcstrings": "ios",
    "apple/iOS/ShareExtension/InfoPlist.xcstrings": "share",
}
BRAND_KEYS = ("CFBundleName", "CFBundleDisplayName")

# App Store Connect locales -> which translation file feeds them.
STORE_LOCALES = {
    "en-US": "en", "en-GB": "en", "en-AU": "en", "en-CA": "en",
    "zh-Hans": "zh-Hans", "zh-Hant": "zh-Hant",
    "ja": "ja", "ko": "ko",
    "de-DE": "de", "fr-FR": "fr", "fr-CA": "fr", "es-ES": "es", "es-MX": "es",
    "it": "it", "nl-NL": "nl", "pl": "pl", "pt-BR": "pt-BR", "pt-PT": "pt-BR",
    "ru": "ru", "uk": "uk", "tr": "tr", "ar-SA": "ar", "hi": "hi",
    "id": "id", "ms": "ms", "th": "th", "vi": "vi",
}


def load_translations(d):
    out = {}
    for f in sorted(os.listdir(d)):
        if f.endswith(".json") and not f.startswith("store-"):
            out[f[:-5]] = json.load(open(os.path.join(d, f), encoding="utf-8"))
    return out


def merge_catalogs(tr):
    for rel, plat in CATALOGS.items():
        path = os.path.join(ROOT, rel)
        cat = json.load(open(path, encoding="utf-8"))
        missing = 0
        for key, entry in cat["strings"].items():
            if entry.get("shouldTranslate") is False:
                continue
            locs = entry.setdefault("localizations", {})
            for lang, table in tr.items():
                if plat and key in BRAND_KEYS:
                    value = "FaveShare"
                else:
                    value = table.get(f"plist:{plat}:{key}" if plat else key)
                if value is None:
                    missing += 1
                    continue
                locs[lang] = {"stringUnit": {"state": "translated", "value": value}}
            entry["localizations"] = dict(sorted(locs.items()))
        # Same layout the catalogs already use: keys in their existing order, 2-space indent.
        text = json.dumps(cat, ensure_ascii=False, indent=2, separators=(",", ": "))
        open(path, "w", encoding="utf-8").write(text + "\n")
        print(f"{rel}: {len(cat['strings'])} keys, {missing} missing values")


def write_store(d):
    store = {}
    en = os.path.join(d, "store-en.json")
    if os.path.exists(en):
        store["en"] = json.load(open(en, encoding="utf-8"))
    for f in os.listdir(d):
        if f.startswith("store-") and f.endswith(".json") and f != "store-en.json":
            store[f[6:-5]] = json.load(open(os.path.join(d, f), encoding="utf-8"))
    for platform in ("ios", "mac"):
        base = os.path.join(ROOT, "release", "app-store", platform, "metadata")
        for loc, src in STORE_LOCALES.items():
            s = store.get(src)
            if not s:
                print(f"store: no text for {loc} ({src})")
                continue
            ld = os.path.join(base, loc)
            os.makedirs(ld, exist_ok=True)
            files = {
                # App names are unique per account: the iPhone app holds "FaveShare".
                "name.txt": s["name"] if platform == "ios" else "FaveShare for Mac",
                "subtitle.txt": s["subtitle"],
                "promotional_text.txt": s["promotional_text"],
                "keywords.txt": s["keywords"],
                "release_notes.txt": s["release_notes"],
                "description.txt": s["description_" + platform],
            }
            for name, value in files.items():
                open(os.path.join(ld, name), "w", encoding="utf-8").write(value.strip() + "\n")
    print(f"store: {len(STORE_LOCALES)} locales x 2 platforms written to release/app-store/")


def extract(d):
    """source.json: every translatable string (uid -> en, zh_Hans, apps, comment); store-en.json:
    the English store text read back from release/app-store/ios (+ the Mac description)."""
    os.makedirs(d, exist_ok=True)
    src = {}
    for rel, plat in CATALOGS.items():
        app = plat or ("share" if "ShareExtension" in rel else ("mac" if "/Mac/" in rel else "ios"))
        for key, entry in json.load(open(os.path.join(ROOT, rel), encoding="utf-8"))["strings"].items():
            if entry.get("shouldTranslate") is False or (plat and key in BRAND_KEYS):
                continue
            locs = entry.get("localizations", {})
            uid = f"plist:{plat}:{key}" if plat else key
            e = src.setdefault(uid, {
                "en": locs.get("en", {}).get("stringUnit", {}).get("value", key),
                "zh_Hans": locs.get("zh-Hans", {}).get("stringUnit", {}).get("value"),
                "apps": [],
            })
            e["apps"] = sorted(set(e["apps"]) | {app})
            if entry.get("comment"):
                e["comment"] = entry["comment"]
    json.dump(src, open(os.path.join(d, "source.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    meta = lambda plat, f: open(os.path.join(ROOT, "release", "app-store", plat, "metadata", "en-US", f), encoding="utf-8").read().strip()
    store = {k: meta("ios", k + ".txt") for k in ("name", "subtitle", "promotional_text", "keywords", "release_notes")}
    store["description_ios"] = meta("ios", "description.txt")
    store["description_mac"] = meta("mac", "description.txt")
    json.dump(store, open(os.path.join(d, "store-en.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=2)
    print(f"{len(src)} strings to translate -> {d}/source.json, store text -> {d}/store-en.json")


if __name__ == "__main__":
    if sys.argv[1] == "--extract":
        extract(sys.argv[2])
        sys.exit(0)
    d = sys.argv[1]
    merge_catalogs(load_translations(d))
    write_store(d)
