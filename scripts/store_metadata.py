#!/usr/bin/env python3
"""Build the App Store Connect text for every store locale as one JSON file.

    python3 scripts/store_metadata.py OUT.json

Reads release/app-store/{ios,mac}/metadata/<locale>/ and appends the subscription paragraph
(release/app-store/subscription_paragraph.json) to each description. One app record serves iPhone
and Mac (universal purchase), so the name and subtitle come from the iOS folder. "What's New" is
left out: App Store Connect rejects it on a first version.
"""
import json
import pathlib
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent / "release" / "app-store"
SITE = "https://faveshare.wiseengage.ai/"
TERMS = "https://www.apple.com/legal/internet-services/itunes/dev/stdeula/"
SITE_DIR = {"zh-Hans": "zh-hans/", "zh-Hant": "zh-hant/"}
LIMITS = {"name": 30, "subtitle": 30, "keywords": 100, "promotionalText": 170, "description": 4000}


def paragraph_key(locale, paragraphs):
    if locale in paragraphs:
        return locale
    if locale in ("en-GB", "en-AU"):
        return "en-GB"
    return locale.split("-")[0]


def read(platform, locale, name):
    return (ROOT / platform / "metadata" / locale / f"{name}.txt").read_text(encoding="utf-8").strip()


def main(out):
    paragraphs = json.loads((ROOT / "subscription_paragraph.json").read_text(encoding="utf-8"))
    devices = {"ios": ("iPhone", "Mac"), "mac": ("Mac", "iPhone")}
    result, problems = {}, []
    for loc_dir in sorted((ROOT / "ios" / "metadata").iterdir()):
        locale = loc_dir.name
        base = SITE + SITE_DIR.get(locale, "")
        para = paragraphs[paragraph_key(locale, paragraphs)]
        entry = {"appInfo": {"name": read("ios", locale, "name"),
                             "subtitle": read("ios", locale, "subtitle"),
                             "privacyPolicyUrl": base + "privacy.html"}}
        for platform, (a, b) in devices.items():
            sub = (para.replace("{A}", a).replace("{B}", b)
                       .replace("{TERMS}", TERMS).replace("{PRIVACY}", base + "privacy.html"))
            entry[platform] = {
                "description": read(platform, locale, "description") + "\n\n" + sub,
                "keywords": read(platform, locale, "keywords"),
                "promotionalText": read(platform, locale, "promotional_text"),
                "supportUrl": base + "support.html",
                "marketingUrl": base,
            }
        for scope in ("appInfo", "ios", "mac"):
            for field, limit in LIMITS.items():
                value = entry[scope].get(field)
                if value is not None and len(value) > limit:
                    problems.append(f"{locale} {scope}.{field}: {len(value)} > {limit}")
        result[locale] = entry
    if problems:
        sys.exit("\n".join(problems))
    pathlib.Path(out).write_text(json.dumps(result, ensure_ascii=False, indent=1), encoding="utf-8")
    print(f"{len(result)} locales -> {out}")


if __name__ == "__main__":
    main(sys.argv[1])
