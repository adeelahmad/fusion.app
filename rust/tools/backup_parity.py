"""Encrypted backups: the front door's (rust/stores backup.rs and backup_api.rs) and the original's
(pytts/backup.py) open each other's.

Part 1, what each decides, over generated cases in three time zones: which backups are kept, when the next is
due (daylight-saving changes included), a place as given made safe, a backup's name, a recovery key read back.

Part 2, the real thing: the front door sets the passphrase and backs up to a folder (twice: the second sends
what changed); the original checks that backup in full and puts its files back; the original backs up to a
second place with the key the front door made, and the front door checks that one and puts it back with the
recovery key; a third place, made by the original on another computer with a key of its own, is opened by the
front door with that computer's passphrase; the places keep what they're told to (old backups and the pieces
only they used go) and still check out; a restored catalogue and settings go in place as the front door starts.

    cd rust/app && cargo build --release
    CARGO_TARGET_DIR=rust/app/target cargo build --release --example backupcalc --manifest-path rust/stores/Cargo.toml
    python3.11 -I rust/tools/backup_parity.py
"""

import json
import os
import random
import shutil
import sqlite3
import subprocess
import sys
import time
from datetime import datetime, timedelta
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import copies_parity as CP  # noqa: E402

ROOT = CP.ROOT
CALC = ROOT / "rust" / "app" / "target" / "release" / "examples" / "backupcalc"
WORK = CP.WORK
FAILS = []
PP, PP_B = "correct horse battery", "another computer's words"
CONTENTS = ["catalogue", "settings", "transcripts", "recordings"]


def check(what, ok, detail=""):
    print(("same   " if ok else "DIFFER ") + what + (f"  [{str(detail)[:600]}]" if detail and not ok else ""))
    if not ok:
        FAILS.append(what)


# ----------------------------------------------------------------------------- part 1: what each decides
PY_CALC = r"""
import json, sys, time
sys.path.insert(0, sys.argv[1])
from pytts import backup as BK
for line in sys.stdin:
    c = json.loads(line)
    f = c["fn"]
    try:
        if f == "kept":
            out = sorted(BK.kept(c["names"], c["keep"]))
        elif f == "next_at":
            out = BK.next_at(c["dest"], c["last"], c["now"])
        elif f == "clean":
            out = BK.clean_destination(c["dest"])
        elif f == "stamp":
            out = time.strftime("%Y%m%dT%H%M%SZ", time.gmtime(c["t"]))
        elif f == "recovery":
            out = BK.recovery_bytes(c["text"]).hex()
    except BK.BackupError as e:
        out = {"error": str(e)}
    except Exception as e:
        out = {"crash": type(e).__name__}
    print(json.dumps(out))
"""


def names_around(rnd, n):
    base = datetime(2026, 12, 20) + timedelta(days=rnd.randint(-400, 30))
    out = set()
    for _ in range(n):
        d = base + timedelta(days=rnd.randint(-60, 14), hours=rnd.randint(0, 23), minutes=rnd.randint(0, 59))
        out.add(d.strftime("%Y%m%dT%H%M%SZ"))
    return sorted(out)


def schedule(rnd):
    kind = rnd.choice(["hours", "daily", "daily", "weekly", "weekly", "manual"])
    return {"kind": kind, "hours": rnd.randint(1, 48), "at": f"{rnd.choice([0, 1, 2, 3, 12, 23])}:{rnd.choice([0, 5, 30, 59])}",
            "day": rnd.randint(0, 6)}


# daylight-saving changes in 2026: New York (Mar 8, Nov 1), Melbourne (Apr 5, Oct 4)
DST = [datetime(2026, 3, 8, 2, 30), datetime(2026, 11, 1, 1, 30), datetime(2026, 4, 5, 2, 30), datetime(2026, 10, 4, 2, 30)]


def calc_cases(rnd):
    cases = []
    for _ in range(300):
        keep = {k: rnd.choice([0, 0, 1, 2, 3, 5]) for k in ("last", "daily", "weekly", "monthly")}
        cases.append({"fn": "kept", "names": names_around(rnd, rnd.randint(0, 40)), "keep": keep})
    for _ in range(500):
        d = {"id": "p1", "target": "/b", "schedule": schedule(rnd), "enabled": rnd.random() > 0.1}
        dest = json.loads(json.dumps(d))
        near = rnd.choice(DST) + timedelta(hours=rnd.randint(-30, 30), minutes=rnd.randint(0, 59))
        now = near.timestamp() + rnd.choice([0, 0.25, 3600 * 24 * 3])
        last = rnd.choice([None, {}, {"at": 0}, {"at": now - rnd.randint(0, 3 * 86400) + 0.5},
                           {"at": now - 30 * 86400}, {"at": now + 7200}])
        cases.append({"fn": "next_at", "dest": dest, "last": last, "now": now, "_clean": True})
    odd = [None, "", " ", 0, 1, 3.7, -2, True, False, "7", " 12 ", "x", [], {}, [1], "٣", "1_0", 10 ** 6]
    for i in range(400):
        d = {}
        for k in ("target", "name", "contents", "schedule", "keep", "verify_days", "enabled", "id"):
            if rnd.random() < 0.8:
                d[k] = rnd.choice(odd)
        if rnd.random() < 0.7:
            d["target"] = rnd.choice(["/x/y/", "~/b", "gd:pytts", "remote:", "  /spaced/ ", "a:b/c", "/", "C:\\b", "./rel//p/"])
        if rnd.random() < 0.6:
            d["contents"] = rnd.choice([["recordings", "nope", 3], {"settings": 1, "catalogue": 0}, "catalogue", ["catalogue", "catalogue"]])
        if rnd.random() < 0.6:
            d["schedule"] = {k: rnd.choice(odd + ["02:30", "2:5", "25:00", "1:60", "daily", "hours", "weekly", "manual"])
                             for k in rnd.sample(["kind", "hours", "at", "day", "extra"], rnd.randint(0, 5))}
        if rnd.random() < 0.5:
            d["keep"] = {k: rnd.choice(odd) for k in rnd.sample(["last", "daily", "weekly", "monthly", "other"], rnd.randint(0, 5))}
        d["id"] = f"id{i}"
        cases.append({"fn": "clean", "dest": d})
    for _ in range(200):
        cases.append({"fn": "stamp", "t": rnd.choice([0, 1.5, 59.999, 86399.9, 951782400.0]) + rnd.random() * rnd.choice([1, 1e9, 2e9])})
    import base64
    for _ in range(100):
        raw = bytes(rnd.getrandbits(8) for _ in range(20))
        text = base64.b32encode(raw).decode()
        groups = "-".join(text[i:i + 4] for i in range(0, 32, 4))
        cases.append({"fn": "recovery", "text": rnd.choice([groups, groups.lower(), groups.replace("O", "0").replace("I", "1"),
                                                             text, groups[:-1], groups + "Z", " " + groups.replace("-", " ")])})
    for t in ["", "AAAA", "8" * 32, "A" * 31 + "!", "ÄBCD" * 8, "a1b2" * 8]:
        cases.append({"fn": "recovery", "text": t})
    return cases


def part1():
    rnd = random.Random(20261201)
    cases = calc_cases(rnd)
    # next_at gets a place as clean_destination makes it (as the status does)
    py = subprocess.run([sys.executable, "-I", "-c", "import json,sys\nsys.path.insert(0, sys.argv[1])\nfrom pytts import backup as BK\n"
                         "for l in sys.stdin:\n    print(json.dumps(BK.clean_destination(json.loads(l))))", str(ROOT)],
                        input="\n".join(json.dumps(c["dest"]) for c in cases if c.get("_clean")) + "\n",
                        capture_output=True, text=True, check=True, env=env_for_calc("UTC"))
    cleaned = iter(py.stdout.splitlines())
    for c in cases:
        if c.pop("_clean", False):
            c["dest"] = json.loads(next(cleaned))
    text = "\n".join(json.dumps(c) for c in cases) + "\n"
    for tz in ("UTC", "America/New_York", "Australia/Melbourne"):
        env = env_for_calc(tz)
        a = subprocess.run([sys.executable, "-I", "-c", PY_CALC, str(ROOT)], input=text, capture_output=True, text=True,
                           env=env, check=True).stdout.splitlines()
        b = subprocess.run([str(CALC)], input=text, capture_output=True, text=True, env=env, check=True).stdout.splitlines()
        by_fn = {}
        for c, x, y in zip(cases, a, b):
            xa, ya = json.loads(x), json.loads(y)
            if isinstance(xa, dict) and "crash" in xa:
                continue  # (the original fails outright on that: nothing to match)
            ok = xa == ya
            n = by_fn.setdefault(c["fn"], [0, 0])
            n[0] += ok
            n[1] += 1
            if not ok and n[1] - n[0] <= 3:
                print(f"  {tz} {c['fn']}: {json.dumps(c)[:300]}\n    python {x[:300]}\n    rust   {y[:300]}")
        for f, (good, total) in by_fn.items():
            check(f"{tz}: {f} {good}/{total}", good == total)


def env_for_calc(tz):
    e = {k: v for k, v in os.environ.items() if not k.startswith("PYTTS_")}
    e.update(TZ=tz, PYTTS_HOME=str(WORK / "calc-home"), LANG="C.UTF-8")
    return e


# ----------------------------------------------------------------------------- part 2: the real thing
PY_OPS = r"""
import json, sys
sys.path.insert(0, sys.argv[1])
from pytts import backup as BK
from pytts import settings as S
cfg, _ = S.load({}, None)
op = json.loads(sys.argv[2])
try:
    k = op["op"]
    if k == "verify":
        out = BK.verify(cfg, BK.destination(op["id"]), None)
    elif k == "take":
        out = BK.take(cfg, BK.destination(op["id"]))
    elif k == "restore":
        keys = BK.open_place(cfg, op["target"], op.get("machine", ""), op.get("passphrase", ""), op.get("recovery", ""))
        out = BK.restore(cfg, op["target"], keys, "", op.get("machine", ""), op["what"], op.get("to", ""), False)
    elif k == "manifests":
        keys = BK.open_place(cfg, op["target"], op["machine"], op.get("passphrase", ""), "")
        out = [{"name": n, **{f: BK.manifest(cfg, op["target"], n, keys, op["machine"]).get(f)
                               for f in ("made", "host", "bytes", "counts", "contents", "pytts")}}
               for n in BK.snapshots(cfg, op["target"], op["machine"])]
    elif k == "new_computer":
        r = BK.set_passphrase(op["passphrase"])
        d = BK.clean_destination({"target": op["target"], "contents": ["recordings", "transcripts", "settings"]}, keep_id=False)
        BK.save_destinations([d])
        t = BK.take(cfg, d)
        out = {"recovery_key": r["recovery_key"], "machine": BK.machine(), "taken": t}
    elif k == "machine":
        out = BK.machine()
except BK.BackupError as e:
    out = {"error": str(e)}
print(json.dumps(out))
"""


def py(home, **op):
    env = CP.env_for(home)
    r = subprocess.run([sys.executable, "-I", "-c", PY_OPS, str(ROOT), json.dumps(op)], capture_output=True, text=True,
                       env=env, timeout=600)
    if r.returncode != 0:
        raise SystemExit(f"python {op['op']} failed:\n{r.stderr[-3000:]}")
    return json.loads(r.stdout.strip().splitlines()[-1])


def call(method, path, body=None, token=""):
    status, _ctype, raw = CP.call("rust", method, path, body, token)
    try:
        return status, json.loads(raw)
    except ValueError:
        return status, raw


def job(token, answer, seconds=300):
    status, body = answer
    if status != 202:
        return {"status": "not started", "answer": body}
    end = time.time() + seconds
    while time.time() < end:
        _, j = call("GET", f"/api/jobs/{body['job']}", token=token)
        if j.get("status") not in ("running", "queued", "pending"):
            return j
        time.sleep(0.3)
    return {"status": "timed out"}


def add_files(home: Path, media: Path):
    """A recording over 1 MiB with a copy of itself (its pieces are kept once), and transcript files."""
    rnd = random.Random(7)
    big = media / "big.bin"
    big.write_bytes(bytes(rnd.getrandbits(8) for _ in range(3 * 1024 * 1024 + 12345)))
    shutil.copy2(big, media / "big copy.bin")
    con = sqlite3.connect(str(home / "pytts.db"))
    for name in ("big.bin", "big copy.bin"):
        p = media / name
        con.execute("INSERT INTO media(path, name, ext, dir, size, mtime_ns, duration, has_video) VALUES (?, ?, 'bin', ?, ?, ?, 1, 0)",
                    (str(p), name, str(media), p.stat().st_size, p.stat().st_mtime_ns))
    outs = []
    for name in ("heavy.wav.transcription.txt", "heavy.wav.transcription.srt"):
        p = media / name
        p.write_text(f"{name}: what was said\n" * 50)
        outs.append(str(p))
    mid = con.execute("SELECT id FROM media WHERE name = 'heavy.wav'").fetchone()[0]
    row = con.execute("SELECT media_id FROM results WHERE media_id = ?", (mid,)).fetchone()
    if row:
        con.execute("UPDATE results SET outputs = ? WHERE media_id = ?", (json.dumps(outs), mid))
    else:
        con.execute("UPDATE results SET outputs = ? WHERE media_id = (SELECT MIN(media_id) FROM results)", (json.dumps(outs),))
    con.commit()
    con.close()
    (home / "prompts").mkdir(exist_ok=True)
    (home / "prompts" / "mine.md").write_text("a prompt of mine\n")


def same_files(what, restored_root: Path, paths):
    bad = []
    for p in paths:
        r = restored_root / Path(p).relative_to("/")
        if not r.is_file() or r.read_bytes() != Path(p).read_bytes():
            bad.append(p)
    check(f"{what}: {len(paths) - len(bad)}/{len(paths)} files back as they were", not bad, bad[:3])


def part2():
    home = CP.make_home("backup")
    media = WORK / "backup" / "media"
    add_files(home, media)
    places = {k: WORK / f"place-{k}" for k in ("one", "two", "three")}
    proc, token = CP.start("rust", home)
    try:
        status, r = call("POST", "/api/backups/passphrase", {"passphrase": PP}, token)
        rk = r.get("recovery_key", "")
        check("front door: passphrase set, recovery key shown", status == 200 and r.get("new") is True and len(rk) == 39, r)
        status, r = call("POST", "/api/backups/places", {"name": "One", "target": str(places["one"]), "contents": CONTENTS,
                                                         "schedule": {"kind": "manual"}}, token)
        check("front door: a place added", status == 201, r)
        one = r["place"]["id"]
        j1 = job(token, call("POST", f"/api/backups/places/{one}/now", None, token))
        res1 = j1.get("result") or {}
        check("front door: backed up", j1.get("status") == "done" and res1.get("taken") is True, j1)
        counts = res1.get("counts") or {}
        check("  with every part", all(counts.get(k) for k in CONTENTS), counts)
        j2 = job(token, call("POST", f"/api/backups/places/{one}/now", None, token))
        res2 = j2.get("result") or {}
        check("front door: the second sends only what changed", j2.get("status") == "done" and res2.get("name") != res1.get("name")
              and res2.get("new", 1 << 40) < res1.get("new", 0) / 2, {k: (res1.get(k), res2.get(k)) for k in ("name", "new", "sent")})
        machine = py(home, op="machine")
        files = [str(p) for p in sorted(media.iterdir()) if p.is_file()]
        con = sqlite3.connect(str(home / "pytts.db"))
        recorded = {r[0] for r in con.execute("SELECT path FROM media")}
        con.close()
        files = [f for f in files if f in recorded or f.endswith((".txt", ".srt"))]

        # the original opens what the front door made
        v = py(home, op="verify", id=one)
        check("original: checks the front door's backup in full", v.get("ok") is True and v.get("full") is True, v)
        out_py = WORK / "restored-by-python"
        r = py(home, op="restore", target=str(places["one"]), recovery=rk, what=["recordings", "transcripts"], to=str(out_py))
        check("original: puts it back with the recovery key", r.get("files", 0) >= len(files), r)
        same_files("  original's restore", out_py, files)

        # the front door opens what the original made with the front door's key
        status, r = call("POST", "/api/backups/places", {"name": "Two", "target": str(places["two"]), "schedule": {"kind": "manual"}}, token)
        two = r["place"]["id"]
        t = py(home, op="take", id=two)
        check("original: backs up with the front door's key", t.get("taken") is True, t)
        c = job(token, call("POST", f"/api/backups/places/{two}/check", {"full": True}, token))
        check("front door: checks the original's backup in full", c.get("status") == "done" and (c.get("result") or {}).get("ok") is True, c)
        out_rs = WORK / "restored-by-rust"
        rj = job(token, call("POST", "/api/backups/restore", {"target": str(places["two"]), "what": ["recordings", "transcripts"],
                                                               "to": str(out_rs), "recovery_key": rk}, token))
        check("front door: puts it back with the recovery key", rj.get("status") == "done", rj)
        same_files("  front door's restore", out_rs, files)
        status, b = call("POST", "/api/backups/browse", {"target": str(places["two"]), "machine": machine, "passphrase": PP}, token)
        want = py(home, op="manifests", target=str(places["two"]), machine=machine, passphrase=PP)
        check("front door: lists the original's backups as the original reads them", status == 200 and b.get("backups") == want,
              {"rust": b, "python": want})

        # another computer's place, its own key
        other = CP.make_home("other")
        (other / "node.key").unlink(missing_ok=True)
        add_files(other, WORK / "other" / "media")
        nc = py(other, op="new_computer", passphrase=PP_B, target=str(places["three"]))
        check("original (another computer): its own key, a backup", nc.get("taken", {}).get("taken") is True and nc["machine"] != machine, nc)
        status, m = call("POST", "/api/backups/browse", {"target": str(places["three"])}, token)
        check("front door: sees the other computer there", status == 200 and [x["machine"] for x in m.get("machines", [])] == [nc["machine"]], m)
        status, bad = call("POST", "/api/backups/browse", {"target": str(places["three"]), "machine": nc["machine"], "passphrase": "not it at all"}, token)
        check("front door: a wrong passphrase is refused", status == 400 and bad.get("error") == "that passphrase doesn't open these backups", bad)
        status, b = call("POST", "/api/backups/browse", {"target": str(places["three"]), "machine": nc["machine"], "passphrase": PP_B}, token)
        check("front door: opens it with that computer's passphrase", status == 200 and len(b.get("backups", [])) == 1, b)
        out3 = WORK / "restored-other"
        rj = job(token, call("POST", "/api/backups/restore", {"target": str(places["three"]), "machine": nc["machine"],
                                                               "what": ["recordings"], "to": str(out3), "recovery_key": nc["recovery_key"]}, token))
        other_files = [str(p) for p in sorted((WORK / "other" / "media").iterdir()) if p.suffix in (".bin", ".wav", ".aiff")]
        check("front door: puts the other computer's recordings back with its recovery key", rj.get("status") == "done", rj)
        same_files("  the other computer's", out3, other_files)

        # what a place keeps
        status, r = call("PATCH", f"/api/backups/places/{one}", {"keep": {"last": 2, "daily": 0, "weekly": 0, "monthly": 0}}, token)
        check("front door: a place changed", status == 200 and r["place"]["keep"]["last"] == 2, r)
        before = set(p.name for p in (places["one"] / machine / "chunks").rglob("*") if p.is_file())
        (media / "big copy.bin").write_bytes(os.urandom(2 * 1024 * 1024))  # (a recording changed: new pieces)
        j3 = job(token, call("POST", f"/api/backups/places/{one}/now", None, token))
        snaps = sorted(p.name for p in (places["one"] / machine / "snapshots").iterdir())
        check("front door: two backups kept", j3.get("status") == "done" and len(snaps) == 2 and (j3.get("result") or {}).get("pruned") == 1,
              {"snaps": snaps, "job": j3})
        v = py(home, op="verify", id=one)
        check("original: what's kept still checks out", v.get("ok") is True, v)
        after = set(p.name for p in (places["one"] / machine / "chunks").rglob("*") if p.is_file())
        check("  pieces of the new recording sent", len(after - before) >= 2, len(after - before))

        # a restored catalogue and settings go in place as the front door starts
        notify_before = (home / "notify.json").read_text()
        rj = job(token, call("POST", "/api/backups/restore", {"target": str(places["one"]), "what": ["catalogue", "settings"]}, token))
        check("front door: catalogue and settings restored, waiting", rj.get("status") == "done" and (rj.get("result") or {}).get("pending") is True, rj)
        _, st = call("GET", "/api/backups", token=token)
        check("  the overview says so", isinstance(st.get("pending"), dict) and st["pending"].get("files"), st.get("pending"))
        (home / "notify.json").write_text('{"changed": "after the backup"}')
    finally:
        proc.terminate()
        proc.wait(60)
    proc, token = CP.start("rust", home)
    try:
        _, st = call("GET", "/api/backups", token=token)
        aside = sorted(p.name for p in home.iterdir() if ".before-restore-" in p.name)
        check("front door, started again: put in place", st.get("pending") is None and (home / "notify.json").read_text() == notify_before
              and any(n.startswith("pytts.db.before-restore-") for n in aside) and any(n.startswith("notify.json.before-restore-") for n in aside),
              {"pending": st.get("pending"), "aside": aside})
        status, _ = call("GET", "/api/search?f.kind=any", token=token)
        check("  and the catalogue opens", status == 200, status)
    finally:
        proc.terminate()
        proc.wait(60)


def main():
    if not CALC.is_file():
        raise SystemExit(f"build it first: {CALC}")
    part1()
    part2()
    print(f"\n{len(FAILS)} differences" + (": " + ", ".join(FAILS) if FAILS else ""))
    shutil.rmtree(WORK, ignore_errors=True)
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
