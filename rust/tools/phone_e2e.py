"""The iPhone and iPad app's own code (rust/phone) against the real binary (ADR-139): pair by the QR's link, bring the
dictionaries in step both ways, search the archive, read the clipboard history once it's allowed, and unpair; then the
app's own screens (ADR-142): what each holds while the library is off and on, a recording's lines and sound, small
pictures, a document, files added in pieces, an approval answered, and a device of another space told where it belongs.

On a copy of the HTTP fixture (invented people; never real data).

    cargo build --release --example try_phone    (in rust/phone, with rust/app/target as CARGO_TARGET_DIR)
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/phone_e2e.py

Work folder: PHONE_WORK, else PARITY_FIXTURES/phone-e2e; removed at the end unless KEEP=1."""
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import sources_e2e as sources  # noqa: E402

base.WORK = Path(os.environ.get("PHONE_WORK") or base.FIXTURES / "phone-e2e")
check = base.check
PHONE = base.RELEASE / "examples/try_phone"


def phone(app, what, *words, name="phone"):
    r = subprocess.run([str(PHONE), str(base.WORK / name), f"127.0.0.1:{app.port}", what, *words],
                       capture_output=True, text=True, timeout=120)
    return json.loads(r.stdout or "null")


def copied(app, text):
    """What the desktop app sends when something is copied."""
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/clips?kind=text&app=com.example.editor&app_name=Editor",
                                 data=text.encode(), method="POST", headers={**app.headers(), "Content-Type": "application/octet-stream"})
    with base.OPEN.open(req, timeout=60) as r:
        return json.loads(r.read())


def texts(entries):
    return sorted(e["text"] for e in entries)


def run(app, home, word):
    st, a = app.api("POST", "/api/phones/pair", {})
    check(st == 409 and "Mesh" in a["error"], f"no code while a phone can't reach Fusion ({st})")
    st, _ = app.api("PUT", "/api/mesh", {"enabled": True})
    st, a = base.until("the mesh", lambda: app.api("POST", "/api/phones/pair", {}), lambda r: r[0] == 200, 20)
    check(st == 200 and a["pairing"]["state"] == "waiting", f"a code once the mesh is on ({st})")
    link = a["pairing"]["url"]
    p = phone(app, "pair", link)
    check(p.get("name") == "Test phone" and p.get("addresses"), "paired by the link")
    check("error" in phone(app, "pair", link, name="other"), "the code works once")
    st, a = app.api("GET", "/api/phones")
    check([x["name"] for x in a["phones"]] == ["Test phone"] and "token" not in json.dumps(a), "listed, its token not told")

    app.api("POST", "/api/dictionary", {"text": "Shehnai"})
    phone(app, "add", json.dumps({"id": "p-1", "kind": "snippet", "text": "14 Example Street, Lahore", "shortcut": ";addr"}))
    s = phone(app, "sync")
    st, d = app.api("GET", "/api/dictionary")
    both = ["14 Example Street, Lahore", "Shehnai"]
    check(texts(d["items"]) == both and texts(phone(app, "words")) == both, f"both sides have both ({s})")
    phone(app, "add", json.dumps({"id": "p-2", "kind": "word", "text": "Tabla"}))
    phone(app, "delete", "p-1")
    app.api("POST", "/api/dictionary", {"text": "Sitar"})
    phone(app, "sync")
    st, d = app.api("GET", "/api/dictionary")
    both = ["Shehnai", "Sitar", "Tabla"]
    check(texts(d["items"]) == both and texts(phone(app, "words")) == both, f"a delete and new words on each side ({texts(d['items'])})")
    s = phone(app, "sync")
    check(s.get("refused") == [] and texts(phone(app, "words")) == both, f"nothing changes when nothing changed ({s})")

    f = phone(app, "archive", word)
    check(isinstance(f, list) and f and word.lower() in f[0].lower(), "a line of the archive found")

    app.api("PUT", "/api/clips/settings", {"on": True, "days": 0, "gb": 0, "forbidden": []})
    copied(app, "The kettle is on")
    whole = "tea " * 5000
    copied(app, whole)
    check("off for this phone" in str(phone(app, "clips")), "no clips until the owner allows them")
    check(phone(app, "sync").get("clips") == [], "nor in a sync")
    st, a = app.api("GET", "/api/phones")
    pid = a["phones"][0]["id"]
    app.api("PATCH", f"/api/phones/{pid}", {"clips": True})
    c = phone(app, "sync").get("clips") or []
    check(len(c) == 2 and c[1]["text"] == "The kettle is on", f"allowed: the newest are kept on the phone ({len(c)})")
    got = phone(app, "clip", c[0]["id"]) if c else ""
    check(isinstance(got, str) and got.strip() == whole.strip(), f"a long one comes whole (shortened in the list: {bool(c and c[0]['cut'])})")
    app.api("PATCH", f"/api/phones/{pid}", {"clips": False})
    check(phone(app, "sync").get("clips") == [] and "off" in str(phone(app, "clips")), "turned off again: the phone's copies go")

    app.api("DELETE", f"/api/phones/{pid}")
    s = phone(app, "sync")
    check("isn't paired" in s.get("error", "") and not (base.WORK / "phone/token").exists(), f"unpaired: told so, its token gone ({s})")
    check(texts(phone(app, "words")) == both, "its dictionary stays on the phone")
    st, a = app.api("POST", "/api/phones/pair", {})
    phone(app, "pair", a["pairing"]["url"])
    phone(app, "sync")
    st, d = app.api("GET", "/api/dictionary")
    check(texts(d["items"]) == both, f"paired again, nothing doubled ({texts(d['items'])})")
    phone(app, "leave")
    st, a = app.api("GET", "/api/phones")
    check(a["phones"] == [], "the phone can leave by itself")


def screen(app, go):
    """A screen as the app draws it, or {"error"}."""
    return phone(app, "screen", json.dumps(go))


def kinds(page):
    return [b if isinstance(b, str) else next(iter(b)) for b in page.get("blocks", [])]


def of(page, kind):
    return [b[kind] for b in page.get("blocks", []) if isinstance(b, dict) and kind in b]


def rows(page):
    return [r["title"] for r in of(page, "Row")]


def fetch(app, path, **headers):
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}/phone/v1/{path}", headers=headers)
    try:
        with base.OPEN.open(req, timeout=60) as r:
            return r.status, r.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()


def library(tab="all"):
    return {"Library": {"tab": tab, "page": 1, "day": ""}}


def screens(app, home, word, big):
    """The app's own screens (ADR-142)."""
    st, a = app.api("POST", "/api/phones/pair", {})
    phone(app, "pair", a["pairing"]["url"])
    a = phone(app, "account")
    check(a["library"] and a["change"] and not a["clips"], f"a device paired now may open the library and add, not read clips ({a})")
    st, a = app.api("GET", "/api/phones")
    pid = a["phones"][0]["id"]

    def may(**v):
        app.api("PATCH", f"/api/phones/{pid}", v)
        phone(app, "sync")  # (the app asks what it may do each time it opens)

    may(library=False, change=False)
    check("turn on Library" in str(screen(app, library())), "library off: the screen says how to turn it on")
    check("turn on Add and change" in str(phone(app, "tell", json.dumps({"Approve": {"id": 1, "yes": True}}))), "nor a change")
    check(phone(app, "sync").get("refused") == [], "the dictionary still syncs")
    may(library=True)

    for go in ("Home", "Capture", "Review", "Waiting", "Alerts", "More", library(), {"People": {"which": "Everyone", "words": ""}}):
        p = screen(app, go)
        check("error" not in p, f"{json.dumps(go)}: {p.get('error') or kinds(p)}")
    check("Tiles" not in kinds(screen(app, "Capture")), "nothing to record with while it may only look")
    may(change=True)
    check("Tiles" in kinds(screen(app, "Capture")), "allowed: record, photos, files, a link")

    p = screen(app, library("recordings"))
    check(rows(p) and "Head" in kinds(p) and "Sections" in kinds(p), f"recordings by day: {rows(p)[:3]}")
    p = screen(app, {"Results": {"words": word, "tab": "all", "page": 1}})
    found = [r for r in of(p, "Row") if r["text"]]
    check(found and any(s["hit"] for s in found[0]["text"]), f"results, the words marked ({rows(p)[:3]})")
    go = found[0]["act"]["Open"]
    p = screen(app, go)
    lines = [r for r in of(p, "Row") if r["text"] and "Play" in (r["act"] or {})]
    check(len(lines) > 0, f"a recording's lines, each played from where it's said ({len(lines)})")
    token = (base.WORK / "phone/token").read_text()
    sound = f"sound?id={go['Item']['id'][1:]}"
    st, b = fetch(app, sound, Cookie=f"fusion_phone={token}", Range="bytes=0-99")
    check(st == 206 and len(b) == 100, f"iOS's player gets a part of the sound with its cookie ({st}, {len(b)})")
    check(fetch(app, sound)[0] == 401 and fetch(app, "voices", Cookie=f"fusion_phone={token}")[0] == 401, "no cookie, no sound; and the cookie opens nothing else")
    who = screen(app, {"People": {"which": "Everyone", "words": ""}})
    check(rows(who), f"people: {rows(who)[:4]}")
    p = screen(app, {"Person": {"name": rows(who)[0]}})
    check("error" not in p and rows(p), f"{rows(who)[0]}'s page: {kinds(p)[:5]}, {rows(p)[:3]}")

    for f in ("photo.jpg", "lease.txt", "big.wav"):
        phone(app, "keep", str(big / f))
    check(of(screen(app, "Capture"), "Row")[0]["title"] == "photo.jpg", "added files wait on the device first")
    check(phone(app, "send") == 3, "then they're sent")
    kept = {f.name: f for f in (home / "from-devices").rglob("*") if f.is_file() and ".parts" not in f.parts}
    check(sorted(kept) == ["big.wav", "lease.txt", "photo.jpg"], f"kept in from-devices ({sorted(kept)})")
    check(all(kept[n].read_bytes() == (big / n).read_bytes() for n in kept), "each whole, the big one from its pieces")
    p = base.until("the picture in the library", lambda: screen(app, library("pictures")), lambda p: of(p, "Pictures"), 60)
    pic = (of(p, "Pictures") or [[None]])[0][0]
    check(bool(pic), "the photo is in the library")
    if pic:
        small, whole = phone(app, "bytes", pic["path"]), (big / "photo.jpg").stat().st_size
        check(small.get("starts", [])[:2] == [255, 216] and small["size"] < whole / 4, f"its small picture is small ({small} of {whole})")
        p = screen(app, pic["act"]["Open"])
        check("Pictures" in kinds(p) and "Name" in rows(p), f"its page: {kinds(p)}")
    p = base.until("the document", lambda: screen(app, library("documents")), rows, 60)
    lease = next((r for r in of(p, "Row") if r["title"].startswith("lease")), None)
    check(bool(lease), f"the document is in the library ({rows(p)})")
    if lease:
        p = base.until("its text", lambda: screen(app, lease["act"]["Open"]), lambda p: "900 pounds" in json.dumps(p), 60)
        check("900 pounds" in json.dumps(p) and "Open the file" in rows(p), f"its page has its text ({kinds(p)})")

    st, r = app.api("PUT", "/api/flows/ask-me", {"title": "Ask me", "triggers": ["manual"], "nodes": [
        {"id": "ok", "step": "flow.approve", "params": {"title": "Send the lease?", "telegram": False}}]})
    st, r = app.api("POST", "/api/flows/ask-me/runs", {"scope": {"by": "ids", "ids": ["m1"]}})
    p = base.until("the approval", lambda: screen(app, "Review"), lambda p: "Send the lease?" in rows(p), 30)
    asked = next((r for r in of(p, "Row") if r["title"] == "Send the lease?"), None)
    check(bool(asked), f"an approval waits under To review ({st}, {rows(p)})")
    check("1 thing to review" in json.dumps(screen(app, "Waiting")), "and Home counts it")
    if asked:
        phone(app, "tell", json.dumps(asked["buttons"][0]["act"]["Tell"]))
        st, a = app.api("GET", "/api/approvals?state=approved")
        check(len(a["approvals"]) == 1 and "Send the lease?" not in rows(screen(app, "Review")), "approved from the device")

    app.api("POST", "/api/namespaces", {"name": "Work", "switch": True})
    app.proc.wait(timeout=90)  # (`fusion ui` would start it again, in the other space)
    app.home = next((home / "spaces").iterdir())
    app.start()
    said = str(phone(app, "account"))
    check("another space" in said and (base.WORK / "phone/token").exists(), f"another space is open: told so, still paired ({said})")


def main():
    for f in (base.RUST, PHONE):
        if not f.is_file():
            raise SystemExit(f"build it first: {f}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    big = base.WORK / "device"
    big.mkdir()
    (big / "lease.txt").write_text("Lease for the flat at 12 Garden Street\n\nThe rent is 900 pounds a month.\n")
    for made, out in ((["testsrc2=size=3000x2000", "-frames:v", "1", "-q:v", "2"], "photo.jpg"),
                      (["sine=frequency=440:duration=110", "-ar", "48000"], "big.wav")):
        subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", *made, str(big / out)], check=True)
    con = sqlite3.connect(home / "pytts.db")
    words = con.execute("SELECT text FROM segments WHERE length(text) > 20 LIMIT 1").fetchone()[0].split()
    con.close()
    app = base.App(env, home)
    app.start()
    try:
        word = max((w.strip(".,?!") for w in words), key=len)
        run(app, home, word)
        screens(app, home, word, big)
    finally:
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
