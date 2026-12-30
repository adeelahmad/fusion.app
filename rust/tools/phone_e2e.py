"""The iPhone and iPad app's own code (rust/phone) against the real binary (ADR-139): pair by the QR's link, bring the
dictionaries in step both ways, search the archive, read the clipboard history once it's allowed, and unpair; then the
app's own screens (ADR-142): what each holds while the library is off and on, a recording's lines and sound, small
pictures, a document, files added in pieces, an approval answered, and a device of another space told where it belongs.
The keyboard's pencil (ADR-174): templates in step, a text rewritten by a stand-in model, a slow one waited for.
Also what Siri, Shortcuts, the Watch and links ask (ADR-149): search, ask, a note, what waits, catch up, a decision.

On a copy of the HTTP fixture (invented people; never real data).

    cargo build --release --example try_phone    (in rust/phone, with rust/app/target as CARGO_TARGET_DIR)
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/phone_e2e.py

Work folder: PHONE_WORK, else PARITY_FIXTURES/phone-e2e; removed at the end unless KEEP=1."""
import datetime
import json
import os
import re
import shutil
import socket
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)
import sources_e2e as sources  # noqa: E402

base.WORK = Path(os.environ.get("PHONE_WORK") or base.FIXTURES / "phone-e2e")
check = base.check
PHONE = base.RELEASE / "examples/try_phone"


class Between:
    """Whoever carries the calls (Cloudflare, for one): everything that goes past it, kept."""

    def __init__(self, port):
        self.port, self.asked, self.told, self.held = port, [], [], threading.Lock()
        self.s = socket.create_server(("127.0.0.1", 0))
        threading.Thread(target=self.run, daemon=True).start()

    def run(self):
        while True:
            a, _ = self.s.accept()
            threading.Thread(target=self.carry, args=(a,), daemon=True).start()

    def carry(self, a):
        try:
            b = socket.create_connection(("127.0.0.1", self.port))
        except OSError:  # (the computer is off)
            a.close()
            return
        kept = [bytearray(), bytearray()]

        def one(x, y, into):
            while d := x.recv(65536):
                into += d
                y.sendall(d)
            y.shutdown(socket.SHUT_WR)
        t = threading.Thread(target=one, args=(a, b, kept[0]), daemon=True)
        t.start()
        try:
            one(b, a, kept[1])
        except OSError:
            pass
        with self.held:
            self.asked.append(bytes(kept[0]))
            self.told.append(bytes(kept[1]))


BETWEEN = {}


def between(app):
    if app.port not in BETWEEN:
        BETWEEN[app.port] = Between(app.port)
    return BETWEEN[app.port]


def nothing_read(app, *words):
    """Every call that went past so far was locked, with none of these words in it or its answer."""
    b = between(app)
    with b.held:
        asked, told = list(b.asked), list(b.told)
    lines = {x.split(b" HTTP", 1)[0] for x in asked}
    check(asked and lines == {b"POST /phone/v1/sealed"}, f"{len(asked)} calls went past, each locked ({lines})")
    # (the second lock, ML-KEM, on all but the calls that fetch its key: one for each pairing)
    marks = [x.split(b"\r\n\r\n", 1)[-1][:4] for x in asked]
    back = [x.split(b"\r\n\r\n", 1)[-1] for x in told]
    check(marks.count(b"FSE1") <= 3 and b"FSE2" in marks and set(marks) <= {b"FSE1", b"FSE2"} and sum(b"FSE2" in x[:20] for x in back) >= marks.count(b"FSE2") - 1,
          f"twice over, but for the {marks.count(b'FSE1')} that fetch the second key")
    seen = [w for w in [b"fph_", b'"token"', b"Authorization", *(w.encode() for w in words)]
            for x in [*asked, *told] if w.lower() in x.lower() and w != b""]
    check(not seen, f"nothing in them can be read on the way ({seen})")


def phone(app, what, *words, name="phone", lose=False):
    r = subprocess.run([str(PHONE), str(base.WORK / name), f"127.0.0.1:{between(app).s.getsockname()[1]}", what, *words],
                       capture_output=True, text=True, timeout=120, env={**os.environ, **({"LOSE": "1"} if lose else {})})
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
    nothing_read(app, "Shehnai", "Tabla", "Example Street", "kettle", "Test phone", word)
    # paired before calls were locked: the key comes with its next hello, and what follows is locked
    at = base.WORK / "phone/account.json"
    old = json.loads(at.read_text())
    key, lock = old.pop("key"), old.pop("lock")
    at.write_text(json.dumps(old))
    phone(app, "sync")
    phone(app, "sync")
    now = json.loads(at.read_text())
    check((now.get("key"), now.get("lock")) == (key, lock), "a phone paired before learns the key, then the second one")
    # and one with another key gets nothing, and isn't told it's unpaired
    at.write_text(json.dumps({**old, "key": "B" * 42 + "A"}))
    s = phone(app, "sync")
    check("not the Fusion" in s.get("error", "") and (base.WORK / "phone/token").exists(), f"another key: nothing said, still paired ({s})")
    at.write_text(json.dumps({**old, "key": key}))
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


def tell(app, act):
    """What a tap does, or what's typed after it (`words`)."""
    return phone(app, "tell", json.dumps(act))


def told(tell, into, value):
    """The change `tell` with `value` as its `into`, as the app's own code puts it there."""
    t = json.loads(json.dumps(tell))
    if "All" in t:
        return {"All": [told(x, into, value) for x in t["All"]]}
    call = t["Call"]
    if into.endswith("[]"):
        into = into[:-2]
        value = [*(call["body"] or {}).get(into, []), value]
    if into.startswith("?"):
        call["path"] += f"{'&' if '?' in call['path'] else '?'}{into[1:]}={urllib.parse.quote(value)}"
    elif "/" in into:
        part, k = into.split("/", 1)
        call["body"] = {**(call["body"] or {}), part: {k: value}}
    else:
        call["body"] = {**(call["body"] or {}), into: value}
    return t


def typed(write, words):
    return told(write["tell"], write["into"], words)


def picked(pick, value, new=False):
    """What picking `value` on a Pick tells Fusion."""
    t = told(pick["tell"], pick["into"], value)
    if new and pick["make"]:
        t = {"All": [told(pick["make"], "name", value), t]}
    return t


def chips(page):
    return {c["label"]: c["act"] for line in of(page, "Try") for c in line}


def chosen(buttons, label):
    return next(b["act"] for b in buttons if b["label"] == label)


def recording(app, go):
    """A recording's page: everything the computer's has, and each change made from it."""
    m = go["Item"]["id"][1:]

    def page():
        return screen(app, go)

    def lines():
        return [r for r in of(page(), "Row") if r["said_at"] is not None]

    p = page()
    heads = [h["title"] for h in of(p, "Head")]
    check({"Who speaks", "Notes", "What was said"} <= set(heads), f"who speaks, notes and the text ({heads})")
    first = lines()[0]
    before, text = first["text"][0]["text"], "Kettle first, then the cups"
    r = tell(app, typed(chosen(first["menu"], "Correct the words")["Write"], text))
    check(lines()[0]["text"][0]["text"] == text, f"a line corrected ({r})")
    undo = next(c["act"] for c in of(p, "Try")[0] if c["label"] == "Undo a change")["Sure"]["tell"]
    tell(app, undo)
    check(lines()[0]["text"][0]["text"] == before, "and undone")
    find = {"Find": {"id": go["Item"]["id"], "name": "x", "words": before.split()[0].upper()}}
    found = [r for r in of(screen(app, find), "Row") if any(s["hit"] for s in r["text"])]
    check(found and found[0]["act"]["Hear"]["id"] == go["Item"]["id"], f"found in the text, to hear from there ({len(found)})")
    whole = len(lines())
    tell(app, chosen(first["menu"], "Delete this line")["Sure"]["tell"])
    gone = len(lines())
    tell(app, undo)
    check(gone == whole - 1 and len(lines()) == whole, f"a line deleted, and brought back ({whole}, {gone})")
    other = chosen(first["menu"], "Someone else said this")["Menu"]["choices"][0]
    tell(app, other["act"]["Tell"])
    check(lines()[0]["title"] == other["label"], f"somebody else said it: {other['label']}")
    tell(app, undo)

    tell(app, typed(chosen(first["menu"], "Add a note here")["Write"], "Ask about the cups"))
    note = next((r for r in of(page(), "Row") if r["text"] and r["text"][0]["text"] == "Ask about the cups"), None)
    check(note and "Hear" in (note["act"] or {}), "a note on a line, to hear from there")
    if note:
        tell(app, typed(chosen(note["menu"], "Edit")["Write"], "Ask about the saucers"))
        check("Ask about the saucers" in json.dumps(page()), "the note edited")
        tell(app, chosen(note["menu"], "Delete")["Sure"]["tell"])
        check("Ask about the saucers" not in json.dumps(page()), "and deleted")

    speaker = next(r for r in of(page(), "Row") if r["detail"].startswith("Talks for") and r["menu"])
    tell(app, typed(chosen(speaker["menu"], "Someone else")["Write"], "Nadia"))
    check("Nadia" in rows(page()), f"{speaker['title']} is Nadia now")
    now = next(r for r in of(page(), "Row") if r["title"] == "Nadia" and r["menu"])
    tell(app, typed(chosen(now["menu"], "Someone else")["Write"], speaker["title"]))
    check("Nadia" not in rows(page()), "and named as before again")

    top = chips(p)
    tell(app, typed(top["Rename"]["Write"], "Tea at the station"))
    tell(app, typed(top["Describe"]["Write"], "Who brings what"))
    st, a = app.api("GET", f"/api/files/{m}")
    check((a["media"]["title"], a["media"]["description"]) == ("Tea at the station", "Who brings what"), "a title and what it's about")
    check("Who brings what" in json.dumps(page()), "shown on its page")
    for b in top["Share or save"]["Menu"]["choices"]:
        got = phone(app, "bytes", b["act"]["Send"]["call"])
        check(got.get("size", 0) > 100, f"{b['label']}: {got}, as {b['act']['Send']['name']}")
    w = screen(app, top["Written by AI"]["Open"])
    check("error" not in w and "Summary" in rows(w), f"what the AI wrote, and what it can write ({rows(w)[:4]})")
    write = next((r["act"]["Tell"] for r in of(w, "Row") if "Tell" in (r["act"] or {})), None)
    check("AI isn't set up" in str(tell(app, write)), "with no AI set up, it says so")


def offline(app, home, go):
    """The computer goes away and comes back (ADR-156)."""
    m = go["Item"]["id"][1:]

    def notes():
        return [n["text"] for n in app.api("GET", f"/api/files/{m}/notes")[1]]

    def note(text):
        return json.dumps({"Call": {"method": "POST", "path": f"note?id={m}", "body": {"text": text}}})

    def change(t, **more):
        return phone(app, "change", t if isinstance(t, str) else json.dumps(t), **more)

    had = notes()
    # an answer lost on the way, then the change told again
    a = change(note("Bring the big umbrella"), lose=True)
    check(a == {"waits": True, "waiting": 1} and notes().count("Bring the big umbrella") == 1, f"a change arrives and its answer gets lost ({a})")
    a = phone(app, "changes")
    check(a == {"sent": 1, "refused": [], "waiting": 0} and notes().count("Bring the big umbrella") == 1, f"told again, it counts once ({a})")

    before = screen(app, go)
    check(before["away"] is None, "nothing on top while it's connected")
    app.stop()
    p = screen(app, go)
    check(p.get("blocks") == before["blocks"] and str(p.get("away")).startswith("Your computer isn't connected. Showing what was saved"),
          f"the computer is off: the same page, and it says so ({p.get('away') or p})")
    p = screen(app, {"Results": {"words": "never looked for", "tab": "all", "page": 1}})
    check("error" in p, f"what was never opened can't be shown ({p.get('error')})")
    # (what was opened is searched on the device: ADR-187)
    word = max(re.findall(r"[a-z]{4,}", " ".join(x["text"] for r in of(before, "Row") if r["said_at"] is not None for x in r["text"]).lower()), key=len)
    a = quick(app, "search", words=word)
    check(a["ok"] and a["things"] and "kept on this device" in a["say"], f"a search finds what was opened before, for {word} ({a['say'][:120]})")
    a = change(typed(chips(before)["Rename"]["Write"], "First name"))
    a = change(typed(chips(before)["Rename"]["Write"], "Second name"))
    a = change(note("Written on the train"))
    check(a == {"waits": True, "waiting": 3}, f"three changes wait on the phone ({a})")
    check("3 changes wait" in str(screen(app, go).get("away")), "and the page counts them")
    app.start()
    a = phone(app, "changes", lose=True)
    check("error" in a, "back, and the connection breaks after the first")
    app.stop()
    app.start()
    a = phone(app, "changes")
    check(a["waiting"] == 0 and a["refused"] == [], f"back again: all are sent ({a})")
    st, a = app.api("GET", f"/api/files/{m}")
    check(a["media"]["title"] == "Second name" and sorted(notes()) == sorted([*had, "Bring the big umbrella", "Written on the train"]),
          f"in their order, each once ({a['media']['title']}, {notes()})")
    p = screen(app, go)
    check(p["away"] is None and "Written on the train" in json.dumps(p), "and the page is the computer's again")

    # another computer takes over, then the one before wakes up
    st, a = app.api("POST", "/api/nodes/take-over", {})
    phone(app, "sync")
    turn = json.loads((base.WORK / "phone/account.json").read_text()).get("turn")
    check(st == 200 and turn, f"the phone hears that this computer took over ({turn})")
    app.stop()
    file = home / "coordinator.json"
    now = file.read_text()
    file.unlink()
    app.start()
    st, _ = fetch(app, f"hello?_turn={turn}", Authorization=f"Bearer {(base.WORK / 'phone/token').read_text()}")
    a = change(note("For the new computer"))
    check(st == 421 and a["waits"] and "For the new computer" not in notes(), f"the one before gets no change ({st}, {a})")
    app.stop()
    file.write_text(now)
    app.start()
    a = phone(app, "changes")
    check(a["waiting"] == 0 and notes().count("For the new computer") == 1, f"the one in charge does ({a})")


def folders(app):
    """Files: a folder made, a file starred, renamed, moved, thrown away and put back from the phone (ADR-194)."""
    mine = Path(app.api("GET", "/api/files/places")[1]["places"][0]["path"])
    mine.mkdir(parents=True, exist_ok=True)
    (mine / "tide table.txt").write_text("High water at six.\n")

    def row(p, title):
        return next((r for r in of(p, "Row") if r["title"] == title), {})
    top = screen(app, "Folders")
    check(row(top, "My files").get("act"), f"the folders ({rows(top)}, {top.get('error')})")
    go = row(top, "My files")["act"]["Open"]
    tell(app, typed(chips(screen(app, go))["New folder"]["Write"], "Sailing"))
    check((mine / "Sailing").is_dir(), "a new folder")
    menu = row(screen(app, go), "tide table.txt")["menu"]
    keep = chosen(menu, "Keep on this device")["Keep"]
    phone(app, "keep-file", json.dumps(keep))
    p = screen(app, "Offline")
    check(rows(p) == ["tide table.txt"], f"kept on the device ({rows(p)})")
    check(phone(app, "kept-file", row(p, "tide table.txt")["act"]["Kept"]).get("text") == "High water at six.\n",
          "whole, and opened without asking the computer")
    menu = row(screen(app, go), "tide table.txt")["menu"]
    phone(app, "let-go", chosen(menu, "Remove from this device")["LetGo"])
    check(not rows(screen(app, "Offline")), "and taken off it again")
    tell(app, chosen(menu, "Star")["Do"]["tell"])
    check(rows(screen(app, "Starred")) == ["tide table.txt"], "starred")
    tell(app, typed(chosen(menu, "Rename")["Write"], "Tides"))
    menu = row(screen(app, go), "Tides.txt")["menu"]
    pick = chosen(menu, "Move")["Pick"]
    to = next(c for c in phone(app, "choices", json.dumps(pick["among"]))["choices"] if c["label"] == "Sailing")
    tell(app, picked(pick, to["value"], False))
    check((mine / "Sailing/Tides.txt").is_file(), f"renamed and moved ({to})")
    inside = screen(app, row(screen(app, go), "Sailing")["act"]["Open"])
    bin_it = chosen(row(inside, "Tides.txt")["menu"], "Move to the trash")["Do"]
    tell(app, bin_it["tell"])
    check(not (mine / "Sailing/Tides.txt").exists() and rows(screen(app, "Trash")) == ["Tides.txt"], "in the trash")
    tell(app, bin_it["undo"])
    check((mine / "Sailing/Tides.txt").is_file() and not rows(screen(app, "Trash")), "and Undo puts it back")
    # added on a folder's own screen: it lands there, whatever kind of file, and never over another
    sailing = row(screen(app, go), "Sailing")["act"]["Open"]
    labels = [c["label"] for c in chips(screen(app, sailing))["Add here"]["Menu"]["choices"]]
    check(labels == ["Photos and videos", "Files from this device", "Take a photo", "Scan paper"], f"what can be added in a folder ({labels})")
    phones = base.WORK / "on the phone"
    phones.mkdir(exist_ok=True)
    (phones / "Tides.txt").write_text("Low water at noon.\n")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=frequency=330:duration=2", "-ar", "16000",
                    str(phones / "Harbour.wav")], check=True)
    for f in ("Tides.txt", "Harbour.wav"):
        phone(app, "keep-in", json.dumps({"file": str(phones / f), "screen": sailing}))
    sent = phone(app, "send")
    there = sorted(p.name for p in (mine / "Sailing").iterdir() if not p.name.startswith("."))
    check(there == ["Harbour.wav", "Tides (2).txt", "Tides.txt"], f"added from the phone into the folder ({there}, {sent})")
    check((mine / "Sailing/Tides.txt").read_text() == "High water at six.\n", "the one there stays as it was")
    base.until("the new file is in the library", lambda: row(screen(app, sailing), "Tides (2).txt").get("act"),
          lambda a: "Open" in (a or {}), 60)
    check(set(rows(screen(app, sailing))) == set(there), "and the phone shows them there")
    # the folder is gone by the time it's sent: the file isn't
    phone(app, "keep-in", json.dumps({"file": str(phones / "Tides.txt"), "screen": sailing}))
    (mine / "Sailing").rename(mine / "Boats")
    phone(app, "send")
    left = [p for p in (app.home / "from-devices").rglob("Tides*.txt")]
    check("From your devices" in rows(screen(app, "Folders")), "and that folder is among the others")
    check(len(left) == 1, f"a folder that's gone: the file waits in From your devices ({left})")
    for p in left:
        p.unlink()


def organised(app, go):
    """Homes, collections, tags, kinds, days, topics, people and catching up: each made, opened, changed and undone."""
    def row(page, title):
        return next((r for r in of(page, "Row") if r["title"] == title), {})

    for label, at in chips(screen(app, library())).items():
        if "Open" not in at:
            continue
        p = screen(app, at["Open"])
        check("error" not in p, f"{label} opens ({p.get('error') or kinds(p)[:4]})")
    tell(app, picked(chips(screen(app, go))["Add to a collection"]["Pick"], "Tea trips", True))
    p = screen(app, "Collections")
    check(row(p, "Tea trips").get("detail", "").startswith("1 recording"), f"a new collection with the recording in it ({rows(p)})")
    c = row(p, "Tea trips")["act"]["Open"]
    inside = screen(app, c)
    more = screen(app, next(l["go"] for l in of(inside, "Later") if "Files" in l["go"]))
    check(len(of(more, "Row")) == 1, f"its page lists the file ({rows(more)})")
    tell(app, typed(chips(inside)["Rename"]["Write"], "Tea journeys"))
    check("Tea journeys" in rows(screen(app, "Collections")), "renamed")
    p = screen(app, go)
    check("In Tea journeys" in chips(p), f"the recording says where it is ({list(chips(p))})")
    tell(app, chosen(chips(p)["In Tea journeys"]["Menu"]["choices"], "Take it out")["Tell"])
    check("In Tea journeys" not in chips(screen(app, go)), "taken out")
    tell(app, chips(inside)["Delete"]["Sure"]["tell"])
    check("Tea journeys" not in rows(screen(app, "Collections")), "the collection deleted")

    tell(app, picked(chips(p)["Add a tag"]["Pick"], "tea house", True))
    p = screen(app, go)
    check("#tea house" in chips(p) and "tea house" in rows(screen(app, "Tags")), "tagged")
    found = screen(app, row(screen(app, "Tags"), "tea house")["act"]["Open"])
    check(len([r for r in of(found, "Row") if r["act"]]) == 1, f"everything with the tag ({rows(found)})")
    tell(app, chosen(chips(p)["#tea house"]["Menu"]["choices"], "Remove the tag")["Tell"])
    check("#tea house" not in chips(screen(app, go)), "the tag removed")

    top = chips(screen(app, library()))
    tools = {b["label"]: b["act"] for b in top["Sort and filter"]["Menu"]["choices"]}
    check({"Sort by", "Time", "Person", "Length", "Tag"} <= set(tools) and "Choose" in top.get("Choose files", ""), f"the library's own tools ({list(tools)})")
    newest = rows(screen(app, library()))
    old = chosen(tools["Sort by"]["Menu"]["choices"], "Oldest")["Swap"]
    p = screen(app, old)
    check("Oldest" in chips(p) and rows(p)[0] != newest[0], f"oldest first ({rows(p)[:2]}, not {newest[:2]})")
    who = tools["Person"]["Narrow"]
    names = [x["label"] for x in phone(app, "choices", json.dumps(who["among"]))["choices"]]
    check("Hina" in names, f"whom it can be narrowed to ({names[:5]})")
    theirs = screen(app, {"Library": {**who["go"]["Library"], "with": "person=Hina"}})
    check("Hina" in chips(theirs) and 0 < len(rows(theirs)), f"only hers ({rows(theirs)[:4]})")
    files = [r["act"]["Open"]["Item"]["id"] for r in of(p, "Row")][:3]
    do = {b["label"]: b["act"] for b in phone(app, "several", *files)["Menu"]["choices"]}
    tell(app, picked(do["Add a tag"]["Pick"], "chosen", True))
    tell(app, picked(do["Add to a collection"]["Pick"], "Three at once", True))
    p = screen(app, "Collections")
    check(row(p, "Three at once").get("detail", "").startswith(f"{len(files)} recording"), f"several files into a collection at once ({[r['detail'] for r in of(p, 'Row')]})")
    check(all("#chosen" in chips(screen(app, {"Item": {"id": i, "name": i}})) for i in files), "and a tag on each of them")

    app.api("POST", "/api/fields", {"label": "Where it was", "type": "text"})
    app.api("POST", "/api/fields", {"label": "Mood of the room", "type": "multichoice", "options": {"choices": ["Loud", "Quiet", "Busy"]}})
    mine = {"Fields": {"target": go["Item"]["id"]}}
    p = screen(app, mine)
    check({"Where it was", "Mood of the room"} <= set(rows(p)), f"its owner's own fields ({rows(p)}, {p.get('error')})")
    tell(app, typed(row(p, "Where it was")["act"]["Write"], "On the roof"))
    for word in ("Loud", "Busy"):
        tell(app, chosen(row(screen(app, mine), "Mood of the room")["act"]["Menu"]["choices"], word)["Tell"])
    p = screen(app, mine)
    check(row(p, "Where it was")["detail"] == "On the roof" and row(p, "Mood of the room")["detail"] == "Loud, Busy", f"filled in ({[r['detail'] for r in of(p, 'Row')]})")
    tell(app, chosen(row(p, "Where it was")["menu"], "Clear")["Tell"])
    check(row(screen(app, mine), "Where it was")["detail"] == "Not set", "and one cleared")

    make = chips(screen(app, "Homes"))["New home"]["Menu"]["choices"]
    tell(app, typed(make[0]["act"]["Write"], "New flat"))
    tell(app, typed(make[1]["act"]["Write"], "Family"))
    p = screen(app, "Homes")
    check({"New flat", "Family"} <= set(rows(p)), f"two homes ({rows(p)})")
    flat, family = (row(p, n)["act"]["Open"] for n in ("New flat", "Family"))
    places = screen(app, {"Topics": {"of": "Location", "words": ""}})
    place = of(places, "Row")[0]
    thing = screen(app, place["act"]["Open"])
    check("error" not in thing and any(s["hit"] for r in of(thing, "Row") for s in r["text"]), f"{place['title']}'s page, each time it's said ({kinds(thing)[:6]})")
    tell(app, picked(chips(thing)["Home"]["Pick"], flat["InHome"]["id"]))
    p = screen(app, flat)
    check(place["title"] in rows(p) and "Recordings about it" in [h["title"] for h in of(p, "Head")], f"in its home, with its recordings ({rows(p)[:4]})")
    tell(app, picked(chips(p)["Move"]["Pick"], family["InHome"]["id"]))
    check("New flat" in rows(screen(app, family)), "a home inside another")
    out = chosen(row(p, place["title"])["menu"], "Take it out")["Do"]
    tell(app, out["tell"])
    check(place["title"] not in rows(screen(app, flat)), "taken out of it")
    tell(app, out["undo"])
    check(place["title"] in rows(screen(app, flat)), "and that undone")
    tell(app, chips(p)["It's done"]["Tell"])
    check("Not done yet" in chips(screen(app, flat)), "the project is done")
    tell(app, typed(chips(thing)["Rename"]["Write"], "Old Lahore"))
    check("Old Lahore" in json.dumps(screen(app, {"Topics": {"of": "Location", "words": ""}})), "a place renamed")

    tell(app, of(screen(app, "Kinds"), "Link")[0]["act"]["Tell"])
    check(len(of(screen(app, "Kinds"), "Row")) == 7, "the usual kinds")
    p = screen(app, "Review")
    check("error" not in p and p["waiting"] > 0, f"what waits: {p.get('waiting')}, {rows(p)[:5]}")
    guess = next((r for r in of(p, "Row") if r["title"].startswith("Where does")), None)
    if guess:
        do = guess["buttons"][0]["act"]["Do"]
        tell(app, do["tell"])
        check(guess["title"] not in rows(screen(app, "Review")), f"{guess['title']} {do['said']}")

    who = {"Person": {"name": "Hina"}}
    p = screen(app, who)
    check({"Rename", "Same person as…"} <= set(chips(p)) and "Catch up" in rows(p), f"a person's page ({list(chips(p))[:6]})")
    tell(app, typed(chips(p)["Rename"]["Write"], "Hina Khan"))
    who = {"Person": {"name": "Hina Khan"}}
    p = screen(app, who)
    check("Rename" in chips(p), "renamed, with their page under the new name")
    tell(app, picked(chips(p)["Same person as…"]["Pick"], "Sara"))
    p = screen(app, who)
    check("Sara" in rows(p) and "Sara" not in rows(screen(app, {"People": {"which": "Everyone", "words": ""}})), "two people made one")
    tell(app, chosen(row(p, "Sara")["buttons"], "Take out")["Tell"])
    check("Sara" in rows(screen(app, {"People": {"which": "Everyone", "words": ""}})), "and apart again")

    up = {"CatchUpWith": {"name": "Ali"}}
    p = screen(app, up)
    said = tell(app, typed(chips(p)["I said I would…"]["Write"], "Lend him the tent"))
    p = screen(app, up)
    check("Lend him the tent" in rows(p), f"a promise written down ({said}, {rows(p)})")
    done = chosen(row(p, "Lend him the tent")["buttons"], "Done")["Do"]
    tell(app, done["tell"])
    check("Done" in [h["title"] for h in of(screen(app, up), "Head")], "and kept")
    check("error" not in screen(app, "CatchUp"), "everyone to catch up with")

    p = screen(app, "Ideas")
    r = of(p, "Row")[0]
    did = tell(app, chosen(r["buttons"], "Add")["Do"]["tell"])
    check(r["title"] not in rows(screen(app, "Ideas")), f"{r['title']}, suggested, is in the dictionary ({did})")
    r = of(screen(app, "Ideas"), "Row")[0]
    tell(app, chosen(r["buttons"], "Skip")["Tell"])
    check(r["title"] not in rows(screen(app, "Ideas")), "and one skipped isn't suggested again")
    p = screen(app, {"Clips": {"words": ""}})
    check("turn on Clipboard history" in json.dumps(p), "the clipboard says how to allow it")


def quick(app, do, **more):
    """What Siri, a shortcut or the Watch gets for one question."""
    return phone(app, "quick", json.dumps({"do": do, **more}))


def spoken(app, home, word):
    """Siri, Shortcuts, the Watch and x-callback links (ADR-149)."""
    a = quick(app, "search", words=word)
    check(a["ok"] and a["things"] and word.lower() in a["text"].lower() and a["say"], f"search: {a['say'][:90]}")
    first = next((t for t in a["things"] if t["link"].find("ref=") > 0), None)
    check(first and phone(app, "link", first["link"])["open"]["Item"]["id"] == first["id"], "what's found opens in the app by its link")
    a = quick(app, "ask", words=word)
    check(a["ok"] and a["say"], f"ask: an answer, or what was found when no model is set up ({a['say'][:90]})")
    a = quick(app, "search", words="zzqqxx")
    # (where the model of search by meaning is here, it always has a closest file: said as that, never as found)
    said = "Nothing in your Fusion has those words" if a["things"] else "Nothing found"
    check(a["ok"] and said in a["say"], f"that nothing has the words is said ({a['say'][:200]})")
    a = quick(app, "note", text="Buy cardamom for the chai")
    check(a["ok"] and not a["kept"], f"a note is added at once ({a['say']})")
    got = [f for f in (home / "from-devices").rglob("Buy cardamom*.txt") if ".parts" not in f.parts]
    check([f.read_text() for f in got] == ["Buy cardamom for the chai"], "and is a file in Fusion")
    # to-dos, projects and areas (ADR-163)
    a = quick(app, "home", kind="project", name="New kitchen")
    b = quick(app, "home", kind="project", name="new kitchen")
    st, d = app.api("GET", "/api/homes")
    d_homes = d["homes"]
    check(a["ok"] and b["ok"] and [h["name"] for h in d["homes"]].count("New kitchen") == 1, f"a project is added, once ({a['say']})")
    a = quick(app, "todo", text="Order tiles", home="the new kitchen")
    check(a["ok"] and not a["kept"] and "no project or area called" in a["say"], f"a to-do for a place nobody made ({a['say']})")
    a = quick(app, "todo", text="Measure the wall", home="NEW kitchen")
    check(a["say"] == "Added to New kitchen.", f"a to-do in the project ({a['say']})")
    a = quick(app, "todos")
    check([t["title"] for t in a["things"]] == ["Order tiles", "Measure the wall"], f"what there is to do ({a['say']})")
    a = quick(app, "tick", id=int(a["things"][0]["id"]), yes=True)
    left = quick(app, "todos")
    st, d = app.api("GET", "/api/todos?done=1")
    check(a["ok"] and len(left["things"]) == 1 and [bool(t["done"]) for t in d["todos"]] == [False, True], "one ticked off")
    uid = d["todos"][0]["uid"]
    st, x = app.api("PATCH", f"/api/todos/{uid}", {"due": "2027-01-31"})
    st2, y = app.api("POST", "/api/todos", {"uid": uid, "text": "Sent again"})
    check(x["due"] == "2027-01-31" and y["text"] == "Measure the wall", "found by its own id, and sent twice it's there once")
    a = phone(app, "link", "fusion://x-callback-url/todo?text=Call+the+plumber")
    check("error" not in a, f"a link can add one ({a})")
    # the app's own page, and the project's
    p = screen(app, {"Todos": {"done": False}})
    check(rows(p) == ["Measure the wall"], f"the to-dos' page ({rows(p)}, {p.get('error')})")
    tell(app, typed(chips(p)["Add a to-do"]["Write"], "Buy paint"))
    r = next(r for r in of(screen(app, {"Todos": {"done": False}}), "Row") if r["title"] == "Buy paint")
    kitchen = next(h["id"] for h in d_homes if h["name"] == "New kitchen")
    tell(app, picked(chosen(r["menu"], "Move")["Pick"], kitchen))
    tell(app, chosen(chosen(r["menu"], "Give it a day")["Menu"]["choices"], "Tomorrow")["Tell"])
    p = screen(app, {"InHome": {"id": kitchen, "name": "New kitchen"}})
    r = next((r for r in of(p, "Row") if r["title"] == "Buy paint"), {})
    check(r.get("detail") == "Tomorrow", f"one added there, moved and due tomorrow, on its project's page ({rows(p)}, {r.get('detail')})")
    tell(app, r["lead_act"]["Do"]["tell"])
    check("Buy paint" not in rows(screen(app, {"Todos": {"done": False}})) and "Buy paint" in rows(screen(app, {"Todos": {"done": True}})), "ticked off")
    tell(app, r["lead_act"]["Do"]["undo"])
    check("Buy paint" in rows(screen(app, {"Todos": {"done": False}})), "and that undone")
    # Fusion.app asks for Siri and Shortcuts on this machine, with the owner's token
    def here(token, **headers):
        req = urllib.request.Request(f"http://127.0.0.1:{app.port}/phone/v1/hello", headers={"Authorization": f"Bearer {token}", **headers})
        try:
            return json.load(urllib.request.urlopen(req))
        except urllib.error.HTTPError as e:
            return e.code
    mine = (home / "web.token").read_text().strip()
    a = here(mine)
    check(a != 401 and a["library"] and a["change"] and a["clips"], "the desktop app may ask what the owner may")
    check(here("x" * 32) == 401 and here(mine, **{"X-Fusion-Via": "tunnel"}) == 401 and here(mine, Host="f.example.com") == 401,
          "never with another token, through the tunnel or by another name")
    a = quick(app, "catch_up")
    check("which voice is yours" in a["say"] or a["ok"], f"catch up: {a['say'][:90]}")
    a = quick(app, "copied")
    check(not a["ok"] and "off for this phone" in a["say"], "the clipboard stays off until it's allowed")
    back = "&x-source=Notes&x-success=notesapp%3A%2F%2Fgot&x-error=notesapp%3A%2F%2Fno"
    a = phone(app, "link", f"fusion://x-callback-url/search?q={word}{back}")
    check("notesapp://" in a["who"] and a["goes"].startswith("notesapp://got?text="), f"an app's link gets its answer once allowed ({a['who']})")
    a = phone(app, "link", f"fusion://x-callback-url/search?q={word}&x-success=https%3A%2F%2Fexample.com")
    check("isn't an app" in a.get("error", ""), "a web page never gets an answer")


class Model(BaseHTTPRequestHandler):
    """A stand-in for the owner's model: says SAYS after SLOW seconds, and keeps what it was asked."""
    SAYS, SLOW, ASKED = "", 0, []

    def log_message(self, *_):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("content-length") or 0)) or b"{}")
        Model.ASKED.append(body)
        time.sleep(Model.SLOW)
        self.send_response(200)
        self.send_header("content-type", "text/event-stream" if body.get("stream") else "application/json")
        self.end_headers()
        try:
            if body.get("stream"):
                for w in Model.SAYS.split(" "):
                    self.wfile.write(f"data: {json.dumps({'choices': [{'delta': {'content': w + ' '}}]})}\n\n".encode())
                self.wfile.write(b'data: {"choices":[{"delta":{},"finish_reason":"stop"}]}\n\ndata: [DONE]\n\n')
            else:
                self.wfile.write(json.dumps({"choices": [{"message": {"role": "assistant", "content": Model.SAYS}, "finish_reason": "stop"}]}).encode())
        except OSError:
            pass


def pencil(app, may):
    """The keyboard's pencil (ADR-174): what a tap uses, the person's own template, and a text rewritten."""
    b = between(app)
    with b.held:  # (a device paired before calls were locked made a few open ones, on purpose)
        b.asked.clear()
        b.told.clear()
    fake = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=fake.serve_forever, daemon=True).start()
    st, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": f"http://127.0.0.1:{fake.server_port}/v1",
                                              "ai_model": "stand-in", "ai_api_key": ""})
    check(st == 200, f"a stand-in model is set ({st})")
    phone(app, "sync")
    t = phone(app, "templates")
    names = [x["name"] for x in t["items"]]
    check(t["tap"] == "fix" and len(names) > 10, f"the keyboard has the templates after a sync ({names[:4]}, a tap: {t['tap']})")
    app.api("POST", "/api/dictionary", {"text": "Shehnai"})
    Model.SAYS = "I am going to the Shehnai concert."
    text = "i am goin to the Shehnai concert"
    a = phone(app, "reword", json.dumps({"id": "fix", "text": text}))
    asked = json.dumps(Model.ASKED[-1]) if Model.ASKED else ""
    check(a.get("text") == Model.SAYS and "stand-in" in a.get("by", ""), f"a tap: the text corrected ({a})")
    check("Correct the spelling" in asked and text in asked and "Shehnai" in asked.replace(text, ""), "the model gets the prompt, the text and the dictionary's spellings in it")
    Model.SAYS, Model.SLOW = "Happy birthday, Ali!", 26
    a = phone(app, "reword", json.dumps({"ask": "Wish Ali a happy birthday", "text": ""}))
    check(a.get("text") == Model.SAYS, f"a model slower than a phone's call is waited for ({a})")
    Model.SLOW = 0
    a = phone(app, "reword", json.dumps({"id": "fix", "text": " "}))
    check("Type something first" in a.get("error", ""), f"nothing typed: said so ({a})")

    p = screen(app, "Writing")
    check("Correct it" in rows(p) and "Yours" not in str(of(p, "Head")), f"the app's page lists them ({rows(p)[:3]}, {p.get('error')})")
    new = chips(p)["+ New prompt"]["Write"]
    tell(app, typed(new, "Make it sound like me, short and warm"))
    row = next((r for r in of(screen(app, "Writing"), "Row") if r["detail"].startswith("Make it sound")), None)
    check(row is not None, "a prompt of one's own is added in the app")
    tell(app, chosen(row["act"]["Menu"]["choices"], "Use it for a tap")["Tell"])
    tap = next(r for r in of(screen(app, "Writing"), "Row") if r["title"] == "Formal")
    tell(app, chosen(tap["act"]["Menu"]["choices"], "Hide it from the menu")["Tell"])
    phone(app, "sync")
    t = phone(app, "templates")
    mine = next(x for x in t["items"] if x["group"] == "yours")
    check(t["tap"] == mine["id"] and next(x for x in t["items"] if x["name"] == tap["title"])["hidden"], f"the keyboard's tap uses it, and one is off the menu ({t['tap']})")
    Model.SAYS = "Coming, five min!"
    phone(app, "reword", json.dumps({"id": mine["id"], "text": "I will be there in five minutes"}))
    check("short and warm" in json.dumps(Model.ASKED[-1]), "its own words reach the model")
    st, w = app.api("GET", "/api/writing")
    check(st == 200 and w["tap"] == mine["id"], "the computer's page has the same")
    may(change=False)
    a = phone(app, "tell", json.dumps(chosen(row["act"]["Menu"]["choices"], "Delete")["Sure"]["tell"]))
    check("error" in a and not of(screen(app, "Writing"), "Try"), f"a device that may only look changes no template ({str(a)[:90]})")
    may(change=True)
    app.api("DELETE", f"/api/writing/{mine['id']}")
    phone(app, "sync")
    check(phone(app, "templates")["tap"] == "fix", "deleted: a tap corrects again")
    may(library=False)
    a = phone(app, "reword", json.dumps({"id": "fix", "text": text}))
    check("Library" in a.get("error", ""), f"library off: nothing is rewritten ({a})")
    may(library=True)
    nothing_read(app, "goin to the", "Wish Ali", "short and warm")
    app.api("POST", "/api/settings", {k: "" for k in ("ai_provider", "ai_base_url", "ai_model")})
    fake.shutdown()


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
    lines = [r for r in of(p, "Row") if r["said_at"] is not None]
    check(len(lines) > 0, f"a recording's lines, each played from where it's said ({len(lines)})")
    recording(app, go)
    organised(app, go)
    folders(app)
    pencil(app, may)
    offline(app, home, go)
    may(change=False)
    p = screen(app, go)
    check(not any(r["buttons"] for r in of(p, "Row")) and "Rename" not in json.dumps(p), "a device that may only look is offered no change")
    may(change=True)
    token = (base.WORK / "phone/token").read_text()
    sound = f"sound?id={go['Item']['id'][1:]}"
    st, b = fetch(app, sound, Cookie=f"fusion_phone={token}", Range="bytes=0-99")
    check(st == 206 and len(b) == 100, f"iOS's player gets a part of the sound with its cookie ({st}, {len(b)})")
    check(fetch(app, sound)[0] == 401 and fetch(app, "voices", Cookie=f"fusion_phone={token}")[0] == 401, "no cookie, no sound; and the cookie opens nothing else")
    st, whole = fetch(app, sound, Cookie=f"fusion_phone={token}")
    g = phone(app, "part", "100", "50", sound)
    check(g.get("locks") and g["bytes"] == 50 and g["of"] == len(whole) and g["sum"] == sum(whole[100:150]),
          f"the app fetches a part of the sound for its player, locked ({g})")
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
    (big / "other name.wav").write_bytes((big / "big.wav").read_bytes())
    (big / "not there.txt").write_text("nobody has this")
    for f, has in (("other name.wav", "big"), ("lease.txt", "lease")):
        k = base.until("Fusion to have it", lambda: phone(app, "known", str(big / f)), lambda k: isinstance(k, list), 30)
        check(isinstance(k, list) and k[1].startswith(has), f"{f} is one Fusion has, whatever it's called here ({k})")
    k = phone(app, "known", str(big / "not there.txt"))
    check(k is None, f"and one it doesn't have ({k})")
    p = base.until("the picture in the library", lambda: screen(app, library("pictures")), lambda p: of(p, "Pictures"), 60)
    pic = (of(p, "Pictures") or [[None]])[0][0]
    check(bool(pic), "the photo is in the library")
    if pic:
        small, whole = phone(app, "bytes", pic["path"]), (big / "photo.jpg").stat().st_size
        check(small.get("starts", [])[:2] == [255, 216] and small["size"] < whole / 4, f"its small picture is small ({small} of {whole})")
        p = screen(app, pic["act"]["Open"])
        check("Pictures" in kinds(p) and "Name" in rows(p), f"its page: {kinds(p)}")
        p = base.until("the photos by day", lambda: screen(app, {"Photos": {"with": "", "from": 0, "day": ""}}), lambda p: of(p, "Pictures"), 30)
        by_day = (of(p, "Pictures") or [[None]])[0][0]
        check(bool(by_day) and by_day["act"] == pic["act"] and len(of(p, "Head")) >= 1, f"Photos has it under its day ({kinds(p)})")
        if by_day:
            small = phone(app, "bytes", by_day["path"])
            check(small.get("starts", [])[:2] == [255, 216] and small["size"] < whole / 4, f"with a small copy of its own ({small})")
    p = base.until("the document", lambda: screen(app, library("documents")), rows, 60)
    lease = next((r for r in of(p, "Row") if r["title"].startswith("lease")), None)
    check(bool(lease), f"the document is in the library ({rows(p)})")
    if lease:
        p = base.until("its text", lambda: screen(app, lease["act"]["Open"]), lambda p: "900 pounds" in json.dumps(p), 60)
        check("900 pounds" in json.dumps(p) and "Open the file" in rows(p), f"its page has its text ({kinds(p)})")

    papers_and_family(app, big)
    said_with(app, big)

    st, r = app.api("PUT", "/api/flows/ask-me", {"title": "Ask me", "triggers": ["manual"], "nodes": [
        {"id": "ok", "step": "flow.approve", "params": {"title": "Send the lease?", "telegram": False}}]})
    st, r = app.api("POST", "/api/flows/ask-me/runs", {"scope": {"by": "ids", "ids": ["m1"]}})
    p = base.until("the approval", lambda: screen(app, "Review"), lambda p: "Send the lease?" in rows(p), 30)
    asked = next((r for r in of(p, "Row") if r["title"] == "Send the lease?"), None)
    check(bool(asked), f"an approval waits under To review ({st}, {rows(p)})")
    check(" to review" in json.dumps(screen(app, "Waiting")), "and Home counts it")
    if asked:
        a = quick(app, "waiting")
        check(a["things"] and a["things"][0]["title"] == "Send the lease?" and a["things"][0]["decide"], f"Siri says it waits: {a['say']}")
        st, t = app.api("POST", "/api/todos", {"text": "Pay for the hall"})
        soon = (datetime.date.today() + datetime.timedelta(days=3)).isoformat()
        app.api("PATCH", f"/api/todos/{t['uid']}", {"due": soon})
        o = phone(app, "outside")
        app.api("DELETE", f"/api/todos/{t['uid']}")
        check(o["notice"] and o["notice"][0] == "Send the lease?" and str(o["notice"][2]) == a["things"][0]["id"],
              f"the device can show a notice with Approve on it ({o['notice']})")
        check(phone(app, "outside")["notice"] is None, "and tells of it once")
        check([w["title"] for w in o["glance"]["waiting"]] == ["Send the lease?"] and "Pay for the hall" in [t["title"] for t in o["glance"]["todos"]],
              "the widgets have what waits and what there is to do")
        check(["Pay for the hall", soon] in o["due"], f"a to-do is told of on its day ({o['due']})")
        links = [e[0] for e in o["search"]]
        check(len(links) > 5 and len(set(links)) == len(links) and any(e[2] == "Person" for e in o["search"]),
              f"the device's search gets {len(links)} files and people")
        check("open" in phone(app, "link", links[0]) and "open" in phone(app, "link", links[-1]), "each opens by its link")
        a = quick(app, "decide", id=int(a["things"][0]["id"]), yes=True)
        check(a["say"] == "Approved.", f"approved from the Watch ({a['say']})")
        st, a = app.api("GET", "/api/approvals?state=approved")
        check(len(a["approvals"]) == 1 and "Send the lease?" not in rows(screen(app, "Review")), "approved from the device")

    spoken(app, home, word)

    app.api("POST", "/api/namespaces", {"name": "Work", "switch": True})
    app.proc.wait(timeout=90)  # (`fusion ui` would start it again, in the other space)
    app.home = next((home / "spaces").iterdir())
    app.start()
    said = str(phone(app, "account"))
    check("another space" in said and (base.WORK / "phone/token").exists(), f"another space is open: told so, still paired ({said})")


def passport(path, name, number, days):
    """A made-up passport that runs out in so many days."""
    ends = (datetime.date.today() + datetime.timedelta(days=days)).strftime("%d %b %Y")
    path.write_text(f"PASSPORT\nRepublic of Examples\nPassport No: {number}\nFull name: {name}\nNationality: Example\n"
                    f"Date of birth: 04 Mar 2015\nPlace of birth: Northtown\nDate of issue: 01 Feb 2020\nDate of expiry: {ends}\n")


def birthdays_and_sections(app):
    """Birthdays, and the sections and kinds of document, changed from the phone (ADR-193)."""
    typed = lambda act, what: told(act["Write"]["tell"], act["Write"]["into"], what)  # noqa: E731
    p = screen(app, {"Papers": {"person": "", "section": ""}})
    ways = [t["title"] for b in of(p, "Tiles") for t in b]
    check(ways == ["Scan", "Files", "Photos", "Camera"], f"a document is added any way the phone has ({ways})")
    p = screen(app, "Birthdays")
    add = next((x["act"] for x in of(p, "Link") if x["label"] == "Add a birthday"), None)
    check(bool(add), f"a birthday can be added ({p.get('error')})")
    if add:
        tell(app, typed(add, "Omar Rivers, 3 April 2015"))
        p = screen(app, "Birthdays")
        r = next((r for r in of(p, "Row") if r["title"] == "Omar Rivers"), None)
        check(bool(r) and r["detail"].startswith("3 April 2015, turns "), f"in one line, whose and when ({r and r['detail']})")
        check("Birthday" in rows(screen(app, {"Person": {"name": "Omar Rivers"}})), "and it's on Omar's page")
    p = screen(app, "PaperSetup")
    new = chips(p).get("Add a section")
    check(bool(new), f"sections can be changed ({p.get('error')})")
    if new:
        tell(app, typed(new, "Pets"))
        p = screen(app, "PaperSetup")
        r = next((r for r in of(p, "Row") if r["title"] == "Pets"), None)
        check(bool(r), "a section is added")
        away = next(b["act"]["Menu"]["choices"] for b in r["menu"] if b["label"] == "Take away")
        tell(app, next(c["act"]["Tell"] for c in away if c["label"] == "Other"))
        p = screen(app, "PaperSetup")
        r = next((r for r in of(p, "Row") if r["title"] == "Pets"), None)
        check(not r or r["buttons"], "and taken away again")


def papers_and_family(app, big):
    """A document sent from the phone is filed there with a tap, and family is said there (ADR-148)."""
    passport(big / "scan0001.txt", "Omar Rivers", "EX1112223", 100)
    phone(app, "keep", str(big / "scan0001.txt"))
    phone(app, "send")
    ask = "File this passport?"
    p = base.until("the passport to file", lambda: screen(app, {"ReviewOf": {"part": "papers"}}), lambda p: ask in rows(p), 90)
    waits = next((r for r in of(p, "Row") if r["title"] == ask), None)
    check(bool(waits), f"a scanned passport waits to be filed ({rows(p)}, {p.get('error')})")
    if not waits:
        return
    check("Omar Rivers" in waits["detail"] and "Expires in 3 months" in waits["detail"], f"it says whose and until when: {waits['detail']}")
    r = tell(app, waits["buttons"][0]["act"]["Do"]["tell"])
    p = screen(app, {"ReviewOf": {"part": "papers"}})
    check(ask not in rows(p), f"filed with one tap ({r}, {rows(p)})")
    seen = next((r for r in of(p, "Row") if r["title"] == "Omar Rivers: Passport"), None)
    check(bool(seen), "and it says that it runs out soon")
    p = screen(app, {"Papers": {"person": "Omar Rivers", "section": ""}})
    at = next((r["act"]["Open"]["Item"]["id"] for r in of(p, "Row") if r["act"]), None)
    check(bool(at), f"under Omar's documents ({rows(p)})")
    check("Passport" in rows(p), "called what it is, not scan0001")
    if at:
        whole = screen(app, {"Paper": {"id": at}})
        check("EX1112223" not in json.dumps(whole) and "Hidden" in json.dumps(whole), f"its number stays hidden ({rows(whole)})")
        said = screen(app, {"Item": {"id": at, "name": "scan0001.txt"}})
        check("EX1112223" not in json.dumps(said) and "[hidden]" in json.dumps(said), f"nor is it in what the file says ({rows(said)})")
        if seen:
            tell(app, seen["buttons"][0]["act"]["Do"]["tell"])
            check("Omar Rivers: Passport" not in rows(screen(app, {"ReviewOf": {"part": "papers"}})), "Got it: it isn't said again")
        menu = chips(whole)["Whose it is"]["Menu"]["choices"][0]["act"]["Pick"]
        tell(app, picked(menu, "Sara"))
        p = screen(app, {"Paper": {"id": at}})
        check(sorted(n for n, _ in of(p, "Faces")[0]) == ["Omar Rivers", "Sara"], f"it's Sara's too ({of(p, 'Faces')})")
    birthdays_and_sections(app)
    who = {"Person": {"name": "Omar Rivers"}}
    p = screen(app, who)
    check("Documents" in rows(p), f"Omar has a page, with their documents ({rows(p)})")
    add = next((x["act"]["Menu"]["choices"] for x in of(p, "Link") if x["label"].startswith("Add Omar Rivers")), [])
    mother = next((c["act"]["Pick"] for c in add if c["label"] == "Mother"), None)
    check(bool(mother), "family can be added there")
    if mother:
        tell(app, picked(mother, "Sara"))
        check("Sara" in rows(screen(app, who)), "Sara is Omar's mother")
        p = screen(app, {"Person": {"name": "Sara"}})
        kin = next((r for r in of(p, "Row") if r["title"] == "Omar Rivers"), None)
        check(bool(kin) and kin["detail"] in ("Child", "Son"), f"and Omar is Sara's child ({kin and kin['detail']})")
        p = screen(app, "Family")
        check({"Sara", "Omar Rivers"} <= set(rows(p)), f"Family lists both ({rows(p)})")
        if kin:
            r = tell(app, kin["menu"][0]["act"]["Do"]["tell"])
            check("Omar Rivers" not in rows(screen(app, {"Person": {"name": "Sara"}})), f"and it can be taken back ({r})")


def said_with(app, big):
    """Shared from another app with a note, people, tags and a collection: before it leaves, and after (ADR-152)."""
    for name, how, tag in (("Recipe for dal.txt", "with", "supper"), ("Bus times.txt", "send-then-with", "travel")):
        (big / name).write_text(f"{name}: made up for this test.\n")
        phone(app, "keep", str(big / name))
        r = phone(app, how, json.dumps({"note": f"For {tag}", "people": ["Sara"], "tags": [tag], "collection": "From my phone"}))
        check(r == 1, f"{name}: {how} ({r})")
        phone(app, "send")
        stem = name.removesuffix(".txt")

        def there():
            p = screen(app, library("documents"))
            at = next((r["act"]["Open"] for r in of(p, "Row") if r["title"].startswith(stem)), None)
            return json.dumps(screen(app, at)) if at else ""
        p = base.until(f"what was said with {name}", there, lambda p: f"#{tag}" in p and "In From my phone" in p, 60)
        check(f"#{tag}" in p and "In From my phone" in p, f"{name} has its tag and collection")
        st, r = app.api("GET", "/api/sent")
        mine = next((x for x in r.get("sent", r.get("items", [])) if name in json.dumps(x)), {})
        check(mine.get("note") == f"For {tag}" and mine.get("people") == ["Sara"] and mine.get("by") == "phone", f"its note and person too ({mine})")
    c = phone(app, "to-pick")
    check("Sara" in c["people"] and "supper" in c["tags"] and "From my phone" in c["collections"], f"to pick from: {c}")
    check(phone(app, "send") == 0, "nothing is left to send")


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
