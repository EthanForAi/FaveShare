#!/usr/bin/env python3
"""Validate one language's translations: python3 scripts/l10n_check.py <dir> <lang>
<dir> holds source.json (from `l10n_merge.py --extract`), <lang>.json and store-<lang>.json."""
import json, os, re, sys

HERE = sys.argv[1]
lang = sys.argv[2]
src = json.load(open(os.path.join(HERE, "source.json")))
errors = []

SPEC = re.compile(r"%(?:(\d+)\$)?(?:lld|ld|llu|lu|d|i|u|@|f|\.\d+f|s|%)")


def specs(s):
    out = []
    for m in SPEC.finditer(s):
        tok = m.group(0)
        if tok == "%%":
            continue
        kind = re.sub(r"^%(\d+\$)?", "%", tok)
        out.append((m.group(1), kind))
    return out


p = os.path.join(HERE, f"{lang}.json")
if os.path.exists(p):
    tr = json.load(open(p))
    missing = [k for k in src if k not in tr and not k.endswith(("CFBundleName", "CFBundleDisplayName"))]
    extra = [k for k in tr if k not in src]
    for k in missing:
        errors.append(f"missing: {k!r}")
    for k in extra:
        errors.append(f"unknown key (copy keys exactly): {k!r}")
    for k, t in tr.items():
        if k not in src:
            continue
        if not isinstance(t, str) or not t.strip():
            errors.append(f"empty: {k!r}")
            continue
        en = src[k]["en"]
        a, b = specs(en), specs(t)
        if sorted(x[1] for x in a) != sorted(x[1] for x in b):
            errors.append(f"placeholders differ: {k!r}: {[x[1] for x in a]} vs {[x[1] for x in b]}")
        elif [x[1] for x in a] != [x[1] for x in b] and not all(x[0] for x in b):
            errors.append(f"placeholders reordered without positions (use %1$@ / %2$lld): {k!r}")
        if en.count("**") != t.count("**"):
            errors.append(f"markdown ** count differs: {k!r}")
        if "FaveShare" in en and "FaveShare" not in t:
            errors.append(f"brand 'FaveShare' must stay in Latin letters: {k!r}")
        if en.count("\n") != t.count("\n"):
            errors.append(f"line breaks differ: {k!r}")
        for sym in ("⌘", "⇧", "⌥", "⌃"):
            if en.count(sym) != t.count(sym):
                errors.append(f"key symbol {sym} count differs: {k!r}")
        if en.startswith(" ") and not t.startswith(" "):
            errors.append(f"leading space lost: {k!r}")
        if en.endswith(" ") and not t.endswith(" "):
            errors.append(f"trailing space lost: {k!r}")
else:
    errors.append(f"no file {p}")

sp = os.path.join(HERE, f"store-{lang}.json")
if os.path.exists(sp):
    st = json.load(open(sp))
    limits = {"name": 30, "subtitle": 30, "promotional_text": 170, "keywords": 100,
              "release_notes": 4000, "description_ios": 4000, "description_mac": 4000}
    for f, n in limits.items():
        v = st.get(f)
        if not isinstance(v, str) or not v.strip():
            errors.append(f"store: missing {f}")
        elif len(v) > n:
            errors.append(f"store: {f} is {len(v)} characters, limit {n}")
    kw = st.get("keywords", "")
    if ", " in kw:
        errors.append("store: keywords must be comma-separated with no space after commas")
    if "FaveShare" not in st.get("name", ""):
        errors.append("store: name must contain FaveShare")
    if "FaveShare" in kw:
        errors.append("store: keywords must not repeat the app name")
else:
    errors.append(f"no file {sp}")

if errors:
    print(f"{len(errors)} problem(s):")
    print("\n".join(errors[:200]))
    sys.exit(1)
print(f"OK {lang}: {len(tr)} strings + store text")
