#!/usr/bin/env python3
"""iPhone and Mac releases: build, and App Store Connect. The procedure: .claude/skills/release/SKILL.md

  scripts/release_apple.py status                                 versions, builds and their state (only reads)
  scripts/release_apple.py archive DIR                            build and check DIR/iOS.xcarchive and DIR/Mac.xcarchive
  scripts/release_apple.py upload DIR --approved                  send both to App Store Connect (TestFlight)
  scripts/release_apple.py prepare BUILD NOTES.json --approved    create the store versions with their What's New
  scripts/release_apple.py submit --approved                      send the prepared versions to review

--approved means: the user said yes to exactly this step, in this conversation.
NOTES.json: {"IOS": {"en-US": "…", …}, "MAC_OS": {…}}, in every locale of the store page.

Needs, on this Mac only: ~/.appstoreconnect/private_keys/AuthKey_<key id>.p8, the issuer id in
~/.appstoreconnect/issuer_id, and `pip install pyjwt cryptography`.
"""
from __future__ import annotations

import argparse
import json
import os
import plistlib
import re
import shutil
import subprocess
import sys
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
APP = "6839469756"
TEAM = "S44ANBLMF9"
HOME = Path.home() / ".appstoreconnect"
PLATFORMS = {"IOS": ("iPhone", "iOS"), "MAC_OS": ("Mac", "Mac")}
# States in which Apple still has something to do or we do; anything else is live or history.
OPEN = {"PREPARE_FOR_SUBMISSION", "WAITING_FOR_REVIEW", "IN_REVIEW", "PENDING_DEVELOPER_RELEASE", "PENDING_APPLE_RELEASE",
        "PROCESSING_FOR_APP_STORE", "REJECTED", "METADATA_REJECTED", "DEVELOPER_REJECTED", "INVALID_BINARY"}


def key() -> tuple[Path, str, str]:
    keys = sorted((HOME / "private_keys").glob("AuthKey_*.p8"))
    issuer = HOME / "issuer_id"
    if len(keys) != 1 or not issuer.exists():
        sys.exit(f"needs one AuthKey_<key id>.p8 in {HOME}/private_keys and the issuer id in {issuer}")
    return keys[0], keys[0].stem.removeprefix("AuthKey_"), issuer.read_text().strip()


def call(method: str, path: str, body: dict | None = None) -> dict:
    import jwt
    file, key_id, issuer = key()
    now = int(time.time())
    token = jwt.encode({"iss": issuer, "iat": now, "exp": now + 600, "aud": "appstoreconnect-v1"},
                       file.read_text(), algorithm="ES256", headers={"kid": key_id})
    # The token goes in on stdin: arguments are visible to every process.
    config = f'header = "Authorization: Bearer {token}"\nheader = "Content-Type: application/json"\n'
    cmd = ["curl", "-sg", "-m", "40", "-X", method, "-w", "\n%{http_code}", "-K", "-"]
    if body is not None:
        cmd += ["--data-binary", json.dumps(body)]
    r = subprocess.run([*cmd, "https://api.appstoreconnect.apple.com" + path], input=config, capture_output=True, text=True)
    text, code = r.stdout.rsplit("\n", 1)
    if not code.startswith("2"):
        sys.exit(f"{method} {path}: {code} {text[:900] or r.stderr}")
    return json.loads(text) if text.strip() else {}


def versions(platform: str) -> list[dict]:
    """Newest first: {id, version, state, build}."""
    d = call("GET", f"/v1/apps/{APP}/appStoreVersions?filter[platform]={platform}&limit=5&include=build")
    builds = {x["id"]: x["attributes"]["version"] for x in d.get("included", []) if x["type"] == "builds"}
    out = []
    for x in d["data"]:
        b = ((x["relationships"].get("build") or {}).get("data") or {}).get("id")
        out.append({"id": x["id"], "version": x["attributes"]["versionString"], "state": x["attributes"]["appStoreState"],
                    "build": builds.get(b), "copyright": x["attributes"].get("copyright")})
    return out


def builds(number: str | None = None) -> list[dict]:
    d = call("GET", f"/v1/builds?filter[app]={APP}&sort=-uploadedDate&limit=6&include=preReleaseVersion"
             + (f"&filter[version]={number}" if number else ""))
    pre = {x["id"]: x["attributes"] for x in d.get("included", [])}
    out = []
    for x in d["data"]:
        p = pre.get(((x["relationships"].get("preReleaseVersion") or {}).get("data") or {}).get("id"), {})
        out.append({"id": x["id"], "build": x["attributes"]["version"], "platform": p.get("platform"), "version": p.get("version"),
                    "state": x["attributes"]["processingState"], "uploaded": x["attributes"]["uploadedDate"][:10]})
    return out


def status(_: argparse.Namespace) -> int:
    for platform, (app, _folder) in PLATFORMS.items():
        print(app)
        for v in versions(platform)[:3]:
            print(f"    {v['version']} ({v['build']}): {v['state']}")
    print("Builds sent to Apple")
    for b in builds():
        print(f"    {PLATFORMS.get(b['platform'], ('?',))[0]} {b['version']} ({b['build']}): {b['state']}, sent {b['uploaded']}")
    return 0


# ---------------------------------------------------------------- build and upload


def logged(name: str, cmd: list[str], folder: Path, logs: Path, env: dict | None = None) -> bool:
    log = logs / f"{name}.log"
    with open(log, "wb") as f:
        ok = subprocess.run(cmd, cwd=folder, stdout=f, stderr=subprocess.STDOUT, env=env).returncode == 0
    print(f"{'✓' if ok else '✗'} {name}" + ("" if ok else f": {log}"), flush=True)
    if not ok:
        lines = log.read_text(errors="replace").splitlines()
        print("\n".join("    " + x for x in ([x for x in lines if re.search(r"(^|: )error:", x)] or lines)[-12:]))
    return ok


def archive(a: argparse.Namespace) -> int:
    return make(Path(a.dir).resolve())


def make(out: Path, numbers: dict[str, list[str]] | None = None, unlocked_phone: bool = False) -> int:
    """Builds and checks both archives. `numbers`, app -> (version, build number), replaces those in the code.
    `unlocked_phone`: also DIR/phone/FaveShare.app without the subscription, for the owner's own iPhone; never uploaded."""
    logs = out / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    core = [str(ROOT / "scripts/build-core.sh")]
    targets = "aarch64-apple-darwin x86_64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim"   # Intel Macs too
    if not logged("core", [*core, "release"], ROOT, logs, dict(os.environ, LP_TARGETS=targets)):
        return 1
    try:
        if not all(logged(f"xcodegen-{f}", ["xcodegen", "generate"], ROOT / "apple" / f, logs) for f in ("iOS", "Mac")):
            return 1
        common = ["-configuration", "Release", "-allowProvisioningUpdates", f"DEVELOPMENT_TEAM={TEAM}",
                  "CODE_SIGN_STYLE=Automatic", "CODE_SIGN_IDENTITY=Apple Development"]
        said = lambda app: [f"MARKETING_VERSION={numbers[app][0]}", f"CURRENT_PROJECT_VERSION={numbers[app][1]}"] if numbers else []
        iphone = ["-project", "LocalPocketiOS.xcodeproj", "-scheme", "LocalPocketiOS", "-destination", "generic/platform=iOS",
                  *said("iPhone"), *common]
        jobs = {   # name -> folder, command
            "archive-iOS": ("iOS", ["xcodebuild", "archive", *iphone, "-derivedDataPath", "build-device",
                                    "-archivePath", str(out / "iOS.xcarchive")]),
            "archive-Mac": ("Mac", ["xcodebuild", "archive", "-project", "LocalPocketMac.xcodeproj", "-scheme", "LocalPocketMac-AppStore",
                                    "-destination", "generic/platform=macOS", "-derivedDataPath", "build-store", "ARCHS=arm64 x86_64",
                                    "ONLY_ACTIVE_ARCH=NO", "-archivePath", str(out / "Mac.xcarchive"), *said("Mac"), *common]),
        }
        if unlocked_phone:   # build files of its own: nothing of it can get into the archive
            jobs["phone"] = ("iOS", ["xcodebuild", "build", *iphone, "-derivedDataPath", "build-phone",
                                     "SWIFT_ACTIVE_COMPILATION_CONDITIONS=LP_UNLOCKED"])
        with ThreadPoolExecutor(2) as pool:
            ok = list(pool.map(lambda n: logged(n, jobs[n][1], ROOT / "apple" / jobs[n][0], logs), jobs))
    finally:
        logged("core-debug", [*core, "debug"], ROOT, logs)   # everyday tests use the debug core
    if not all(ok):
        return 1
    if unlocked_phone:
        shutil.rmtree(out / "phone", ignore_errors=True)
        shutil.copytree(ROOT / "apple/iOS/build-phone/Build/Products/Release-iphoneos/LocalPocketiOS.app",
                        out / "phone/FaveShare.app", symlinks=True)
    return subprocess.run([str(ROOT / "scripts/release"), "check", *(str(out / f"{f}.xcarchive") for f in ("iOS", "Mac"))]).returncode


def upload(a: argparse.Namespace) -> int:
    out = Path(a.dir).resolve()
    archives = [out / "iOS.xcarchive", out / "Mac.xcarchive"]
    if subprocess.run([str(ROOT / "scripts/release"), "check", *map(str, archives)]).returncode:
        return 1
    file, key_id, issuer = key()
    with tempfile.TemporaryDirectory() as tmp:
        options = Path(tmp) / "ExportOptions.plist"
        options.write_bytes(plistlib.dumps({
            "method": "app-store-connect", "destination": "upload", "teamID": TEAM, "signingStyle": "automatic",
            "manageAppVersionAndBuildNumber": False, "uploadSymbols": True}))
        ok = [logged(f"upload-{x.stem}", ["xcodebuild", "-exportArchive", "-archivePath", str(x), "-exportOptionsPlist", str(options),
                     "-exportPath", f"{tmp}/{x.stem}", "-allowProvisioningUpdates", "-authenticationKeyPath", str(file),
                     "-authenticationKeyID", key_id, "-authenticationKeyIssuerID", issuer], ROOT, out / "logs") for x in archives]
    print("Apple needs some minutes to process them: scripts/release_apple.py status")
    return 0 if all(ok) else 1


# ---------------------------------------------------------------- the store page


def note_problems(notes: dict[str, str], locales: set[str]) -> list[str]:
    out = [f"{k}: no text" for k in sorted(locales - set(notes))] + [f"{k}: not on the store page" for k in sorted(set(notes) - locales)]
    for k, text in sorted(notes.items()):
        if not 4 <= len(text) <= 4000:
            out.append(f"{k}: {len(text)} characters")
        if re.search(r"android|windows", text, re.I):
            out.append(f"{k}: names Android or Windows (Apple rejects that)")
    return out


def prepare(a: argparse.Namespace) -> int:
    notes = json.loads(Path(a.notes).read_text())
    sent = {b["platform"]: b for b in builds(a.build)}
    for platform, (app, _folder) in PLATFORMS.items():
        b = sent.get(platform)
        if not b or b["state"] != "VALID":
            sys.exit(f"{app}: build {a.build} is {b['state'] if b else 'not there'}")
    for platform, (app, _folder) in PLATFORMS.items():
        b, have = sent[platform], versions(platform)
        v = next((x for x in have if x["version"] == b["version"]), None)
        other = next((x for x in have if x["state"] in OPEN and x is not v), None)
        if other:
            sys.exit(f"{app}: {other['version']} is still {other['state']}")
        if v and v["state"] != "PREPARE_FOR_SUBMISSION":
            sys.exit(f"{app}: {v['version']} is already {v['state']}")
        if not v:
            v = call("POST", "/v1/appStoreVersions", {"data": {
                "type": "appStoreVersions",
                "attributes": {"platform": platform, "versionString": b["version"], "releaseType": "AFTER_APPROVAL",
                               "copyright": have[0]["copyright"]},
                "relationships": {"app": {"data": {"type": "apps", "id": APP}}}}})["data"]
        call("PATCH", f"/v1/appStoreVersions/{v['id']}/relationships/build", {"data": {"type": "builds", "id": b["id"]}})
        # Apple copies the languages of the last version, a moment after it made the new one.
        for _ in range(10):
            loc = {x["attributes"]["locale"]: x["id"] for x in
                   call("GET", f"/v1/appStoreVersions/{v['id']}/appStoreVersionLocalizations?limit=50")["data"]}
            if len(loc) >= len(notes[platform]):
                break
            time.sleep(2)
        problems = note_problems(notes[platform], set(loc))
        if problems:
            sys.exit(f"{app}: " + "; ".join(problems))
        for locale, text in notes[platform].items():
            call("PATCH", f"/v1/appStoreVersionLocalizations/{loc[locale]}", {"data": {
                "type": "appStoreVersionLocalizations", "id": loc[locale], "attributes": {"whatsNew": text}}})
        print(f"✓ {app} {b['version']} ({a.build}) prepared, What's New in {len(loc)} languages; not submitted")
    return 0


def submit(_: argparse.Namespace) -> int:
    # One platform after the other: Apple answers 409 to two at the same moment.
    for platform, (app, _folder) in PLATFORMS.items():
        v = next((x for x in versions(platform) if x["state"] == "PREPARE_FOR_SUBMISSION"), None)
        if not v:
            print(f"{app}: nothing prepared")
            continue
        if not v["build"]:
            sys.exit(f"{app} {v['version']} has no build")
        opened = [x for x in call("GET", f"/v1/reviewSubmissions?filter[app]={APP}&filter[platform]={platform}&limit=20")["data"]
                  if x["attributes"]["state"] != "COMPLETE"]
        if opened:
            sys.exit(f"{app}: an open submission is there already ({opened[0]['attributes']['state']}); look in App Store Connect")
        s = call("POST", "/v1/reviewSubmissions", {"data": {
            "type": "reviewSubmissions", "attributes": {"platform": platform},
            "relationships": {"app": {"data": {"type": "apps", "id": APP}}}}})["data"]["id"]
        call("POST", "/v1/reviewSubmissionItems", {"data": {"type": "reviewSubmissionItems", "relationships": {
            "reviewSubmission": {"data": {"type": "reviewSubmissions", "id": s}},
            "appStoreVersion": {"data": {"type": "appStoreVersions", "id": v["id"]}}}}})
        call("PATCH", f"/v1/reviewSubmissions/{s}", {"data": {"type": "reviewSubmissions", "id": s, "attributes": {"submitted": True}}})
        print(f"✓ {app} {v['version']} ({v['build']}) sent to review; it goes live by itself once approved")
    return 0


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = ap.add_subparsers(dest="cmd", required=True)
    for name, run, args, asks in (("status", status, [], False), ("archive", archive, ["dir"], False),
                                  ("upload", upload, ["dir"], True), ("prepare", prepare, ["build", "notes"], True),
                                  ("submit", submit, [], True)):
        p = sub.add_parser(name)
        for x in args:
            p.add_argument(x)
        if asks:
            p.add_argument("--approved", action="store_true", required=True, help="the user said yes to exactly this step")
        p.set_defaults(run=run)
    a = ap.parse_args()
    return a.run(a)


if __name__ == "__main__":
    sys.exit(main())
