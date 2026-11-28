#!/usr/bin/env python3
"""Cross-platform test conductor (docs/test-plan-cross-platform.md, docs/agents/cross-platform-qa.md).

Drives four real apps through their debug-only XP agents (XPAgent.swift / XpAgent.kt):
  M  Mac app        open -g -n ... -LPSelfTest <out> -LPSelfTestRole xp  (temp data, private pasteboard)
  I  iPhone app     simulator "XP iPhone", -LPFreshData YES -LPXPDir <dir>
  A  Android app    emulator-5580 only, --ez lp.fresh true --ez lp.xp true --ei lp.port 47712
  W  Windows app    Mac JVM, XpDesktopAgent (Services.fakes(), MemoryClipboard)
Commands are cmd-<n>.json files, answers res-<n>.json. Every result row: id, expected, actual, PASS/FAIL/NOT RUN.

Usage: conductor.py [suite ...]   (suites: pair, sync, conflict, data, file, dev, team, clip; default all)
"""
import json, os, subprocess, sys, time, uuid, shutil, hashlib

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
WORK = os.environ.get("XP_WORK", "/tmp/lp-xp")
MAC_APP = os.environ["XP_MAC_APP"]
IOS_APP = os.environ["XP_IOS_APP"]
SIM = os.environ.get("XP_SIM", "XP iPhone")
ADB = os.path.expanduser("~/Library/Android/sdk/platform-tools/adb")
EMU = "emulator-5580"
PKG = "com.localpocket.android"
NAMES = {"M": "QA Mac", "I": "QA iPhone", "A": "QA Android", "W": "QA PC"}
PLAT = {"M": "mac", "I": "iphone", "A": "android", "W": "windows"}
RESULTS = []
LOG = None


def log(*a):
    s = " ".join(str(x) for x in a)
    print(s, flush=True)
    if LOG:
        LOG.write(s + "\n"); LOG.flush()


class AgentError(Exception):
    pass


class Dev:
    """One app instance with an XP agent."""
    seq = 0

    def __init__(self, key, slot=0):
        self.key, self.slot = key, slot
        self.name = NAMES[key] + (f" {slot + 1}" if slot else "")
        self.dir = os.path.join(WORK, f"{key}{slot}")
        self.proc = None
        self.port = 0

    # transport ------------------------------------------------------------
    def put(self, name, text):
        p = os.path.join(self.dir, name)
        with open(p + ".tmp", "w") as f:
            f.write(text)
        os.rename(p + ".tmp", p)

    def get(self, name):
        try:
            with open(os.path.join(self.dir, name)) as f:
                return f.read()
        except OSError:
            return None

    def cmd(self, op, timeout=30, **args):
        Dev.seq += 1
        n = Dev.seq
        self.put(f"cmd-{n}.json", json.dumps({"id": n, "op": op, "args": args}))
        end = time.time() + timeout
        while time.time() < end:
            t = self.get(f"res-{n}.json")
            if t:
                try:
                    r = json.loads(t)
                except ValueError:
                    time.sleep(0.05); continue
                self.rm(f"cmd-{n}.json"); self.rm(f"res-{n}.json")
                if not r.get("ok"):
                    raise AgentError(f"{self.name} {op}: {r.get('error')}")
                return r.get("data")
            time.sleep(0.1)
        raise AgentError(f"{self.name} {op}: no answer in {timeout}s")

    def rm(self, name):
        try:
            os.remove(os.path.join(self.dir, name))
        except OSError:
            pass

    def wait_ready(self, timeout=60):
        end = time.time() + timeout
        while time.time() < end:
            if self.get("ready.json"):
                st = self.cmd("state")
                self.port = st["port"]
                return st
            time.sleep(0.3)
        raise AgentError(f"{self.name}: agent not ready in {timeout}s")

    def fresh_dir(self):
        shutil.rmtree(self.dir, ignore_errors=True)
        os.makedirs(self.dir)

    # how others reach this device / how this device reaches others
    def addr_for(self, other):
        """Endpoint (host, port) at which `other` dials self."""
        if not self.port:
            # The iPhone core listens only once the network is allowed and (in the simulator) a group exists.
            st = wait_for(lambda: (lambda s: s if s["port"] else None)(self.cmd("state")), 15)
            if not st:
                raise AgentError(f"{self.name}: not listening (port 0)")
            self.port = st["port"]
        if other.key == "A":
            return ("10.0.2.2", self.port)
        return ("127.0.0.1", self.port)

    def stop(self):
        try:
            self.cmd("quit", timeout=5)
        except AgentError:
            pass
        time.sleep(1)


class MacDev(Dev):
    def start(self):
        self.fresh_dir()
        out = self.dir + "-out"
        shutil.rmtree(out, ignore_errors=True); os.makedirs(out)
        subprocess.run(["open", "-g", "-n", MAC_APP, "--args", "-LPSelfTest", out, "-LPSelfTestRole", "xp",
                        "-LPXPDir", self.dir, "-LPDeviceName", self.name, "-AppleLanguages", "(en)"], check=True)
        return self.wait_ready()


class WinDev(Dev):
    def start(self):
        self.fresh_dir()
        cp = open(os.path.join(ROOT, "kotlin/windows/build/xp-classpath.txt")).read().strip()
        java = os.path.join(os.environ["JAVA_HOME"], "bin/java")
        port = 47720 + self.slot
        self.proc = subprocess.Popen([java, "-cp", cp, "com.localpocket.windows.XpDesktopAgentKt",
                                      self.dir + "-data", self.dir, self.name, str(port)],
                                     stdout=open(self.dir + ".log", "w"), stderr=subprocess.STDOUT)
        return self.wait_ready()

    def stop(self):
        super().stop()
        if self.proc:
            try:
                self.proc.wait(5)
            except subprocess.TimeoutExpired:
                self.proc.kill()


class IosDev(Dev):
    def start(self):
        self.fresh_dir()
        subprocess.run(["xcrun", "simctl", "terminate", SIM, "com.localpocket.ios"], capture_output=True)
        subprocess.run(["xcrun", "simctl", "launch", SIM, "com.localpocket.ios", "-LPFreshData", "YES",
                        "-LPXPDir", self.dir, "-LPNoClipboardCheck", "YES", "-LPSubscription", "active", "-AppleLanguages", "(en)"],
                       check=True, capture_output=True)
        return self.wait_ready()

    def stop(self):
        super().stop()
        subprocess.run(["xcrun", "simctl", "terminate", SIM, "com.localpocket.ios"], capture_output=True)


class AndroidDev(Dev):
    """Commands go through `adb -s emulator-5580 exec-out run-as` into files/xp."""
    PORT = 47712

    def adb(self, *a, inp=None):
        return subprocess.run([ADB, "-s", EMU, *a], input=inp, capture_output=True, text=True)

    def put(self, name, text):
        self.adb("exec-in", f"run-as {PKG} sh -c 'cat > files/xp/{name}'", inp=text)

    def get(self, name):
        r = self.adb("exec-out", "run-as", PKG, "cat", f"files/xp/{name}")
        out = r.stdout
        return out if r.returncode == 0 and out.strip().startswith("{") else None

    def rm(self, name):
        self.adb("exec-out", "run-as", PKG, "rm", "-f", f"files/xp/{name}")

    def start(self):
        self.adb("shell", "am", "force-stop", PKG)
        self.adb("exec-out", "run-as", PKG, "rm", "-rf", "files/xp")
        self.adb("forward", f"tcp:{self.PORT}", f"tcp:{self.PORT}")
        self.adb("shell", "am", "start", "-n", f"{PKG}/.MainActivity", "--ez", "lp.fresh", "true", "--ez", "lp.xp", "true",
                 "--ez", "lp.noClipboard", "true", "--es", "lp.subscription", "active", "--ei", "lp.port", str(self.PORT), "--es", "lp.name", f"'{self.name}'")
        st = self.wait_ready(90)
        self.port = self.PORT
        return st

    def addr_for(self, other):
        return ("127.0.0.1", self.PORT)  # adb forward; Android itself never dials itself

    def stop(self):
        super().stop()
        self.adb("shell", "am", "force-stop", PKG)


KINDS = {"M": MacDev, "I": IosDev, "A": AndroidDev, "W": WinDev}


def make(key, slot=0):
    return KINDS[key](key, slot)


# results --------------------------------------------------------------------
def record(cid, expected, actual, ok, note=""):
    status = "PASS" if ok is True else ("FAIL" if ok is False else "NOT RUN")
    RESULTS.append({"id": cid, "expected": expected, "actual": actual, "status": status, "note": note})
    log(f"[{status}] {cid}: {actual}" + (f" ({note})" if note else ""))


def wait_for(fn, timeout=20, step=0.3):
    end = time.time() + timeout
    last = None
    while time.time() < end:
        try:
            last = fn()
            if last:
                return last
        except AgentError as e:
            last = None
        time.sleep(step)
    return last


def link(a, b):
    """Static peer both ways (no DNS-SD between simulator/emulator/JVM)."""
    h, p = b.addr_for(a); a.cmd("addPeer", host=h, port=p)
    h, p = a.addr_for(b); b.cmd("addPeer", host=h, port=p)


def members_ok(dev, n):
    st = dev.cmd("state")
    return st if len(st["members"]) == n else None


def find_title(dev, title):
    for it in dev.cmd("find", text=title):
        if it["title"] == title:
            return it
    return None


# suites ---------------------------------------------------------------------
def show(viewer, target, flag=None):
    """`viewer` "discovers" `target` (static DNS-SD record: no multicast between simulator/emulator/JVM).
    `flag`: wait until the record says so ("i" takes invitations, "j" takes join requests) — a just
    launched app advertises before it is ready."""
    info = wait_for(lambda: (lambda i: i if i and (flag is None or i["txt"].get(flag) == "1") else None)(target.cmd("info")), 20)
    if not info:
        raise AgentError(f"{target.name}: not advertising")
    h, p = target.addr_for(viewer)
    viewer.cmd("see", host=h, port=p, instance=info["instance"], txt=info["txt"])
    return info["instance"]


def retry_seen(see, viewer, target, act, ask=False, tries=4):
    """The Mac and iPhone apps also run real Bonjour, whose results replace the static record
    (peersChanged is the whole list), so a device seen a moment ago can be gone when the
    invitation or request is sent. Show it again and retry; the last error is raised."""
    last = None
    for _ in range(tries):
        inst = see()
        if not wait_for(lambda: any(d["id"] == inst and (d["canAskToJoin"] or not ask) for d in viewer.cmd("nearby")), 10):
            last = AgentError(f"{viewer.name} does not see {target.name} nearby"); continue
        try:
            return act(inst)
        except AgentError as e:
            last = e
            time.sleep(1)
    raise last


def admit(c, j, how, name=None):
    """Join `j` to `c`'s group (decision of 28 Nov 2026: invitations and Ask to join only).
    D: c invites j as "Add my device"; N: c invites j to the shared group; J: j asks c to join. Returns (number on c, number on j)."""
    if how in "DN":
        out = retry_seen(lambda: show(c, j, "i"), c, j, lambda inst: c.cmd("inviteNearby", id=inst, mine=(how == "D"), timeout=40))
        inv = wait_for(lambda: j.cmd("pendingInvite"), 20)
        if not inv:
            raise AgentError(f"{j.name}: no invitation shown")
        j.cmd("answerInvite", id=inv["id"], accept=True, name=None if how == "D" else name, timeout=40)
        o = wait_for(lambda: c.cmd("inviteOutcome", id=out["id"])["outcome"], 20)
        if o != "joined":
            raise AgentError(f"invitation outcome {o}")
        return out["number"], inv["number"]
    out = retry_seen(lambda: show(j, c, "j"), j, c, lambda inst: j.cmd("askToJoin", id=inst, name=name, timeout=40), ask=True)
    req = wait_for(lambda: c.cmd("pendingJoin"), 20)
    if not req:
        raise AgentError(f"{c.name}: no join request shown")
    c.cmd("answerJoin", id=req["id"], accept=True, timeout=40)
    o = wait_for(lambda: j.cmd("joinOutcome", id=out["id"])["outcome"], 25)
    if o != "joined":
        raise AgentError(f"ask-to-join outcome {o}")
    return req["number"], out["number"]


def join_pair(c, j, how, cid):
    """Creator c makes a group; j joins by `how`: D "Add my device", N "Invite to shared group", J "Ask to join"."""
    t0 = time.time()
    c.cmd("createGroup", person="Anna")
    nc, nj = admit(c, j, how, name="Ben")
    took = time.time() - t0
    link(c, j)
    sc = wait_for(lambda: members_ok(c, 2), 20)
    sj = wait_for(lambda: members_ok(j, 2), 20)
    ok = bool(sc and sj) and nc == nj
    detail = f"join {took:.1f}s; numbers {nc}/{nj}; creator sees {len(c.cmd('state')['members'])}, joiner sees {len(j.cmd('state')['members'])}"
    if ok:
        kinds_c = sorted(m["kind"] for m in sc["members"])
        same_person = (sj["personId"] == sc["personId"])
        if how == "D" and not same_person:
            ok, detail = False, detail + "; joined as another person"
        if how in "NJ" and same_person:
            ok, detail = False, detail + "; joined as the same person (expected new person)"
        if how in "NJ" and not (sc["isTeam"] and sj["isTeam"]):
            ok, detail = False, detail + "; not a team on both"
        if how in "NJ" and sj["personName"] != "Ben":
            ok, detail = False, detail + f"; joiner person name {sj['personName']!r}"
        detail += f"; kinds {kinds_c}"
        t1, t2 = f"x {cid} 1 {uuid.uuid4().hex[:6]}", f"x {cid} 2 {uuid.uuid4().hex[:6]}"
        if how == "D":
            c.cmd("createText", body=t1, title=t1); j.cmd("createText", body=t2, title=t2)
            got = wait_for(lambda: find_title(j, t1) and find_title(c, t2), 20)
            if not got:
                ok, detail = False, detail + "; texts did not sync both ways"
            else:
                detail += "; texts synced both ways"
    if took > 10:
        detail += " (join slower than 10 s)"
    exp = {"D": "Add my device: same number on both, both see 2 devices of one person, texts sync both ways",
           "N": "Invite to shared group: same number, joiner is a new person \"Ben\", team of 2",
           "J": "Ask to join: same number, joiner is a new person \"Ben\", team of 2"}[how]
    record(cid, exp, detail, ok)


def suite_pair(keys):
    for how in "DNJ":
        for c in keys:
            for j in keys:
                cid = f"XP-PAIR-{how}-{c}→{j}"
                if c == j and c in "IA":
                    record(cid, "", "", None, "needs a second simulator/emulator"); continue
                a, b = make(c), make(j, 1 if c == j else 0)
                try:
                    a.start(); b.start()
                    join_pair(a, b, how, cid)
                except Exception as e:
                    record(cid, "join", f"error: {e}", False)
                finally:
                    a.stop(); b.stop()


def group4(team=False):
    """M + I + A + W, one person (M invites the others as "Add my device"), or a team (each asks M to join as a new person)."""
    devs = {k: make(k) for k in "MIAW"}
    for d in devs.values():
        d.start()
    m = devs["M"]
    m.cmd("createGroup", person="Anna")
    for k in "IAW":
        if team:
            admit(m, devs[k], "J", name={"I": "Ben", "A": "Cleo", "W": "Dan"}[k])
        else:
            admit(m, devs[k], "D")
    for x in "MIAW":
        for y in "MIAW":
            if x < y:
                link(devs[x], devs[y])
    for d in devs.values():
        if not wait_for(lambda: members_ok(d, 4), 30):
            raise AgentError(f"{d.name} does not see 4 devices")
    return devs


def stop_all(devs):
    for d in devs.values():
        d.stop()


TEXTS = {
    "T01": "Plain ASCII grocery list: milk, eggs, bread",
    "T02": "Emoji 👨‍👩‍👧‍👦 family 🎉🏳️‍🌈 flags",
    "T03": "中文 简体 繁體 日本語 한국어",
    "T04": "RTL مرحبا שלום mixed",
    "T05": "Combining é (e+́) vs é and NFC/NFD",
    "T06": "Line\r\nendings\rmixed\nhere",
    "T07": "Tabs\tand  double  spaces   kept",
    "T08": "Zero​width‍joiner﻿bom",
    "T09": "x" * 100_000,
    "T10": "Quotes \"'`<>&;|$ \\ backslash",
}


def suite_sync(devs):
    keys = "MIAW"
    # XP-SYNC-R: every sender → others; title/body/notes/tags/edit/delete
    for s in keys:
        title = f"sync from {s} {uuid.uuid4().hex[:6]}"
        sid = devs[s].cmd("createText", title=title, body="body " + title)["id"]
        devs[s].cmd("update", id=sid, notes="note " + s)
        devs[s].cmd("tags", id=sid, tags=["family", "zz-" + s])
        for r in keys:
            if r == s:
                continue
            cid = f"XP-SYNC-R-{s}→{r}"
            def got():
                it = find_title(devs[r], title)
                if not it:
                    return None
                d = devs[r].cmd("detail", id=it["id"])
                return d if d["notes"] == "note " + s and sorted(d["tags"]) == sorted(["family", "zz-" + s]) and d["body"] == "body " + title else None
            d = wait_for(got, 25)
            record(cid, "title, body, notes and tags arrive", "arrived intact" if d else f"missing/incomplete: {find_title(devs[r], title)}", bool(d))
        # delete propagates
        devs[s].cmd("delete", id=sid)
        gone = all(wait_for(lambda r=r: find_title(devs[r], title) is None, 20) for r in keys if r != s)
        record(f"XP-SYNC-DEL-{s}", "delete reaches all three others (item in their Trash)", "gone everywhere" if gone else "still present somewhere", gone)


def suite_conflict(devs):
    for x, y in (("M", "I"), ("M", "W"), ("A", "M"), ("A", "I"), ("A", "W"), ("W", "I")):
        cid = f"XP-SYNC-K-{x}↔{y}"
        a, b = devs[x], devs[y]
        title = f"conflict {x}{y} {uuid.uuid4().hex[:5]}"
        aid = a.cmd("createText", title=title, body="original")["id"]
        it = wait_for(lambda: find_title(b, title), 20)
        if not it:
            record(cid, "concurrent edits → conflict with both texts", "item never arrived", False); continue
        a.cmd("network", allowed=False); b.cmd("network", allowed=False)
        a.cmd("update", id=aid, body=f"edit on {x}"); b.cmd("update", id=it["id"], body=f"edit on {y}")
        a.cmd("network", allowed=True); b.cmd("network", allowed=True)
        link(a, b)
        def conflict():
            da, db = a.cmd("detail", id=aid), b.cmd("detail", id=it["id"])
            if da.get("conflict") and db.get("conflict"):
                return da, db
            return None
        r = wait_for(conflict, 30)
        if r:
            texts = sorted([r[0]["conflict"]["a"]["text"], r[0]["conflict"]["b"]["text"]])
            ok = texts == sorted([f"edit on {x}", f"edit on {y}"])
            b.cmd("resolve", id=it["id"], choice="a")
            same = wait_for(lambda: (lambda p, q: p["body"] == q["body"] and not p.get("conflict") and not q.get("conflict") and p)(a.cmd("detail", id=aid), b.cmd("detail", id=it["id"])), 20)
            ok = ok and bool(same)
            record(cid, "both devices show the conflict with both texts; resolving on one clears it on both", f"texts {texts}; resolved same body: {bool(same)}", ok)
        else:
            da = a.cmd("detail", id=aid); db = b.cmd("detail", id=it["id"])
            record(cid, "conflict on both", f"no conflict; bodies {da['body']!r} / {db['body']!r}", False)
        # delete vs edit
        title2 = title + " dv"
        did = a.cmd("createText", title=title2, body="v1")["id"]
        it2 = wait_for(lambda: find_title(b, title2), 20)
        if it2:
            a.cmd("network", allowed=False); b.cmd("network", allowed=False)
            a.cmd("delete", id=did); b.cmd("update", id=it2["id"], body="edited while deleted")
            a.cmd("network", allowed=True); b.cmd("network", allowed=True); link(a, b)
            time.sleep(6)
            fa, fb = find_title(a, title2), find_title(b, title2)
            same = (fa is None) == (fb is None)
            record(cid + "-delete-vs-edit", "both devices end in the same state (edit wins or both deleted)", f"on {x}: {'present' if fa else 'deleted'}, on {y}: {'present' if fb else 'deleted'}", same)


def suite_data(devs):
    keys = "MIAW"
    for tid, text in TEXTS.items():
        s = keys[int(tid[1:]) % 4]
        title = f"{tid} {uuid.uuid4().hex[:5]}"
        sid = devs[s].cmd("createText", title=title, body=text)["id"]
        bad = []
        for r in keys:
            if r == s:
                continue
            it = wait_for(lambda: find_title(devs[r], title), 25)
            if not it:
                bad.append(f"{r}: missing"); continue
            body = devs[r].cmd("detail", id=it["id"])["body"]
            if body != text:
                bad.append(f"{r}: body differs (len {len(body or '')} vs {len(text)})")
        record(f"XP-DATA-{tid}", f"text from {s} arrives byte-identical on the other three", "identical everywhere" if not bad else "; ".join(bad), not bad)
    names = {"F01": "plain.txt", "F02": "Résumé été.pdf", "F03": "照片 2026.jpg", "F04": "a:b*c?d.txt",
             "F05": "CON.txt", "F06": "trailing dot.", "F07": ("long" * 61) + ".txt", "F08": "emoji 🎉.png"}
    for fid, name in names.items():
        s = keys[int(fid[1:]) % 4]
        try:
            w = devs[s].cmd("writeFile", name=name, size=3000, seed=int(fid[1:]))
        except AgentError as e:
            record(f"XP-DATA-{fid}", f"file '{name[:40]}' from {s}", f"could not create source file: {e}", None, "source OS refuses the name"); continue
        title = f"{fid} {uuid.uuid4().hex[:5]}"
        devs[s].cmd("importFile", path=w["path"], title=title)
        bad, seen = [], []
        for r in keys:
            if r == s:
                continue
            it = wait_for(lambda: find_title(devs[r], title), 25)
            if not it:
                bad.append(f"{r}: missing"); continue
            f = wait_for(lambda: (lambda x: x if x.get("present") else None)(devs[r].cmd("file", id=it["id"])), 25) or {}
            if f.get("sha256") != w["sha256"]:
                bad.append(f"{r}: bytes differ/missing")
            else:
                seen.append(f"{r}:{f['name']}")
        record(f"XP-DATA-{fid}", f"file '{name[:40]}' from {s}: same bytes everywhere, a valid local name", "; ".join(seen + bad), not bad)


def suite_file(devs):
    keys = "MIAW"
    sizes = {"S01": 1, "S02": 64 * 1024, "S03": 1 << 20, "S04": 8 << 20, "S05": 21 << 20, "S06": 60 << 20}
    for sid_, size in sizes.items():
        for s in keys:
            cid = f"XP-FILE-{sid_}-{s}"
            w = devs[s].cmd("writeFile", name=f"{sid_}-{s}.bin", size=size, seed=int(sid_[1:]) * 10 + "MIAW".index(s), timeout=120)
            title = f"{cid} {uuid.uuid4().hex[:5]}"
            devs[s].cmd("importFile", path=w["path"], title=title, timeout=120)
            res = []
            ok = True
            for r in keys:
                if r == s:
                    continue
                it = wait_for(lambda: find_title(devs[r], title), 30)
                if not it:
                    ok = False; res.append(f"{r}: no record"); continue
                phone = r in "IA"
                if size > (20 << 20) and phone:
                    st = it["localState"]
                    devs[r].cmd("ensureLocal", id=it["id"], timeout=60)
                f = wait_for(lambda: (lambda x: x if x.get("present") else None)(devs[r].cmd("file", id=it["id"])), 120, 1) or {}
                if size > (20 << 20) and phone and st != "remote":
                    ok = False; res.append(f"{r}: was {st} before it was opened (expected remote)")
                elif f.get("sha256") == w["sha256"]:
                    res.append(f"{r}: ok" + (f" (on demand, was {st})" if size > (20 << 20) and phone else ""))
                else:
                    ok = False; res.append(f"{r}: bytes missing/differ")
            record(cid, f"{size} B from {s}: same SHA-256 on the others (phones fetch > 20 MB on demand)", "; ".join(res), ok)


def suite_dev_kinds(devs):
    for k in "MIW":
        try:
            rows = devs[k].cmd("kinds")
            rec = {r["kind"]: r for r in rows}
            a = rec.get("android", {})
            if k == "W":
                ok = set(rec) == {"mac", "iphone", "android", "windows"}
                record(f"XP-DEV-K-{k}", "Windows Devices lists all four kinds", f"kinds {sorted(rec)}", ok)
            else:
                want = "candybarphone" if k == "M" else "smartphone"
                ok = a.get("symbol") in (want, "smartphone") and a.get("symbolExists") and rec.get("windows", {}).get("symbol") == "pc"
                record(f"XP-DEV-K-{k}", "Android row uses a phone symbol that exists; Windows row uses pc",
                       f"android {a.get('symbol')} exists={a.get('symbolExists')}; windows {rec.get('windows', {}).get('symbol')}", ok)
        except AgentError as e:
            record(f"XP-DEV-K-{k}", "kinds", str(e), False)
    st = devs["A"].cmd("state")
    record("XP-DEV-K-A", "Android sees all four kinds", f"kinds {sorted(m['kind'] for m in st['members'])}", len(st["members"]) == 4)


def suite_dev_rename(devs):
    for k in "MIAW":
        new = f"Renamed {k} {uuid.uuid4().hex[:4]}"
        try:
            devs[k].cmd("setPersonName", name=new)
            ok = all(wait_for(lambda o=o: any(m["personName"] == new for m in devs[o].cmd("state")["members"]), 20) for o in "MIAW" if o != k)
            record(f"XP-DEV-REN-{k}", "new person name shows on the other three", "seen everywhere" if ok else "not seen everywhere", ok)
        except AgentError as e:
            record(f"XP-DEV-REN-{k}", "rename", str(e), False)


def suite_remove():
    # one person (G4): removing one of my own devices; no password prompt anywhere any more
    order = [("M", "A"), ("A", "W"), ("W", "I"), ("I", "M"), ("M", "I"), ("I", "A"), ("A", "M"), ("W", "M"),
             ("M", "W"), ("I", "W"), ("A", "I"), ("W", "A")]
    for remover, victim in order:
        cid = f"XP-DEV-RM-{remover}-{victim}"
        devs = None
        try:
            devs = group4(team=False)
            vid = devs[victim].cmd("state")["deviceId"]
            devs[remover].cmd("removeMember", deviceId=vid)
            told = wait_for(lambda: devs[victim].cmd("state")["removed"], 30)
            others = all(wait_for(lambda o=o: members_ok(devs[o], 3), 15) for o in "MIAW" if o != victim)
            record(cid, "victim shows removed; the other three list 3 devices ≤ 15 s",
                   f"victim removed: {bool(told)}; others 3: {others}", bool(told) and others)
        except Exception as e:
            record(cid, "remove", f"error: {e}", False)
        finally:
            if devs:
                stop_all(devs)
    # a team (T, one device per person): a teammate's device goes only with the whole person
    for remover, victim in (("M", "A"), ("A", "W"), ("W", "I")):
        cid = f"XP-DEV-RM-T-{remover}-{victim}"
        devs = None
        try:
            devs = group4(team=True)
            st = devs[victim].cmd("state")
            try:
                devs[remover].cmd("removeMember", deviceId=st["deviceId"])
                refused = False
            except AgentError:
                refused = True
            devs[remover].cmd("removePerson", personId=st["personId"])
            # The removed person leaves the shared group (and keeps My devices, here just itself).
            told = wait_for(lambda: (lambda v: v["removed"] or len(v["members"]) == 1)(devs[victim].cmd("state")), 30)
            others = all(wait_for(lambda o=o: members_ok(devs[o], 3), 20) for o in "MIAW" if o != victim)
            record(cid, "removeMember of a teammate's device refused; Remove <person> removes them everywhere",
                   f"single device refused: {refused}; victim out of the shared group: {bool(told)}; others 3: {others}", refused and bool(told) and others)
        except Exception as e:
            record(cid, "remove person", f"error: {e}", False)
        finally:
            if devs:
                stop_all(devs)


def suite_team(devs):
    # T: Team collection visible to teammates, Only-me collection not
    m, others = devs["M"], [devs[k] for k in "IAW"]
    team_c = m.cmd("createCollection", name="Family trip", team=True)["id"]
    mine_c = m.cmd("createCollection", name="Only mine", team=False)["id"]
    t1, t2 = f"team item {uuid.uuid4().hex[:5]}", f"private item {uuid.uuid4().hex[:5]}"
    m.cmd("createText", title=t1, body="x", collection=team_c)
    m.cmd("createText", title=t2, body="y", collection=mine_c)
    ok1 = all(wait_for(lambda o=o: find_title(o, t1), 25) for o in others)
    time.sleep(3)
    leak = [o.key for o in others if find_title(o, t2)]
    record("XP-TEAM-001", "teammates see the Team collection's item, not the Only-me one", f"team item everywhere: {bool(ok1)}; private leaked to: {leak}", bool(ok1) and not leak)
    # XP-CLIP-003 / XP-CLIP-001: in a team (one device per person) a clip never reaches a teammate
    text = f"team clip {uuid.uuid4().hex[:6]}"
    m.cmd("recordClip", text=text)
    time.sleep(6)
    leak = [o.key for o in others if any(x["text"] == text for x in o.cmd("history", text=text))]
    record("XP-CLIP-003", "a clip copied on Anna's Mac never arrives on teammates' devices", f"leaked to {leak}", not leak)
    # teammate adds to the Team collection
    a = devs["A"]
    cols = a.cmd("collections")
    tc = next((c for c in cols if c["name"] == "Family trip"), None)
    if tc:
        t3 = f"from android {uuid.uuid4().hex[:5]}"
        a.cmd("createText", title=t3, body="z", collection=tc["id"])
        ok = all(wait_for(lambda o=o: find_title(o, t3), 25) for o in (devs["M"], devs["I"], devs["W"]))
        record("XP-TEAM-002", "teammate's addition to a Team collection reaches everyone", "reached all" if ok else "missing somewhere", bool(ok))
    else:
        record("XP-TEAM-002", "Team collection on Android", f"not found in {[c['name'] for c in cols]}", False)


def suite_clip(devs):
    # XP-CLIP-002: one person — a copied text reaches each of my other devices once (clipboard sharing).
    for k in "MIAW":
        text = f"clip {k} {uuid.uuid4().hex[:6]}"
        try:
            devs[k].cmd("recordClip", text=text)
            ok = any(x["text"] == text for x in devs[k].cmd("history", text=text))
            counts = {}
            for o in "MIAW":
                if o != k:
                    wait_for(lambda o=o: any(x["text"] == text for x in devs[o].cmd("history", text=text)), 10)
            time.sleep(2)
            for o in "MIAW":
                if o != k:
                    counts[o] = sum(1 for x in devs[o].cmd("history", text=text) if x["text"] == text)
            good = ok and all(v == 1 for v in counts.values())
            record(f"XP-CLIP-002-{k}", "clip in this device's History and arrives once on each of my other devices", f"local: {ok}; copies elsewhere {counts}", good)
        except AgentError as e:
            record(f"XP-CLIP-002-{k}", "clip sharing", str(e), False)
    try:
        pb = devs["M"].cmd("pasteboard")
        record("XP-CLIP-SAFE-M", "test Mac uses a private pasteboard", str(pb), not pb["general"])
        cb = devs["W"].cmd("clipboard")
        record("XP-CLIP-SAFE-W", "desktop agent uses MemoryClipboard", str(cb), cb["fake"])
    except AgentError as e:
        record("XP-CLIP-SAFE", "", str(e), False)


def main():
    global LOG
    suites = sys.argv[1:] or ["pair", "g4", "remove"]
    os.makedirs(WORK, exist_ok=True)
    LOG = open(os.path.join(WORK, "conductor.log"), "a")
    log(f"=== run {time.strftime('%F %T')} suites {suites}")
    try:
        if "pair" in suites:
            suite_pair(os.environ.get("XP_PAIR_KEYS", "MIAW"))
        if "g4" in suites:
            devs = group4(team=False)
            try:
                fns = {"sync": suite_sync, "conflict": suite_conflict, "data": suite_data, "kinds": suite_dev_kinds,
                       "rename": suite_dev_rename, "clip": suite_clip, "file": suite_file}
                for name in os.environ.get("XP_G4", "sync,conflict,data,kinds,rename,clip,file").split(","):
                    try:
                        fns[name](devs)
                    except Exception as e:
                        record(f"suite {name}", "", f"aborted: {e}", False)
            finally:
                stop_all(devs)
        if "team" in suites:
            devs = group4(team=True)
            try:
                suite_team(devs)
            finally:
                stop_all(devs)
        if "remove" in suites:
            suite_remove()
    finally:
        out = os.path.join(WORK, f"results-{int(time.time())}.json")
        json.dump(RESULTS, open(out, "w"), indent=1, ensure_ascii=False)
        c = {s: sum(1 for r in RESULTS if r["status"] == s) for s in ("PASS", "FAIL", "NOT RUN")}
        log(f"=== {c} → {out}")


if __name__ == "__main__":
    main()
