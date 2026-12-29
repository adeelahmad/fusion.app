"""The dictionary and the clipboard history (ADR-138) on the real binary: entries made, found, used, edited, deleted
and synced as the keyboards do; lines and ideas from the archive; clips kept, left out, found and cleared;
pausing them; and what's copied while Fusion is closed.

On a copy of the HTTP fixture (invented people; never real data), with an invented line said in three documents.

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/dictionary_e2e.py

Work folder: DICTIONARY_WORK, else PARITY_FIXTURES/dictionary-e2e; removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import struct
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("DICTIONARY_WORK") or base.FIXTURES / "dictionary-e2e")
check = base.check


def png():
    """A 2x2 picture."""
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    rows = b"\0\xff\0\0\0\xff\0" * 2
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 2, 2, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def copy(on, body, **q):
    """What the desktop app sends when something is copied."""
    url = f"http://127.0.0.1:{on.port}/api/clips?{urllib.parse.urlencode(q)}"
    req = urllib.request.Request(url, data=body, method="POST",
                                 headers={**on.headers(), "Content-Type": "application/octet-stream"})
    try:
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=60) as r:
            return r.status, base.json.loads(r.read())
    except urllib.error.HTTPError as e:
        return e.code, base.json.loads(e.read())


def dictionary(app, home, word):
    st, d = app.api("GET", "/api/dictionary")
    check(st == 200 and d["items"] == [] and not (home / "dictionary.json").exists(), f"empty, no file made ({st} {d})")
    st, a = app.api("POST", "/api/dictionary", {"kind": "snippet", "text": "14 Example Street, Lahore", "shortcut": ";addr"})
    check(st == 200 and a["new"] and a["entry"]["id"], f"a snippet added ({st} {a})")
    st, b = app.api("POST", "/api/dictionary", {"text": "Shehnai"})
    check(st == 200 and b["entry"]["kind"] == "word", f"a word added ({st} {b})")
    st, again = app.api("POST", "/api/dictionary", {"text": "Shehnai"})
    check(st == 200 and not again["new"] and again["entry"]["id"] == b["entry"]["id"], f"not twice ({st} {again})")
    st, bad = app.api("POST", "/api/dictionary", {"text": "  "})
    check(st == 400 and bad["error"], f"nothing isn't an entry ({st} {bad})")
    st, f = app.api("GET", "/api/dictionary?q=example")
    check([e["id"] for e in f["items"]] == [a["entry"]["id"]], f"found by a word in it ({f})")
    st, u = app.api("POST", f"/api/dictionary/{a['entry']['id']}/used", {})
    check(st == 200 and u["uses"] == 1, f"a use counted ({st} {u})")
    st, c = app.api("GET", "/api/dictionary/changes?since=")
    check(st == 200 and len(c["entries"]) == 2, f"a new copy gets both ({st} {c})")
    st, e = app.api("PATCH", f"/api/dictionary/{b['entry']['id']}", {"note": "A wind instrument"})
    check(st == 200 and e["note"] == "A wind instrument", f"edited ({st} {e})")
    st, _ = app.api("DELETE", f"/api/dictionary/{b['entry']['id']}")
    check(st == 200, f"deleted ({st})")
    st, n = app.api("GET", "/api/dictionary/changes?since=" + urllib.parse.quote(str(c["cursor"])))
    check([x.get("deleted") for x in n["entries"]] == [True], f"the copy hears of the delete alone ({n})")
    phone = {**a["entry"], "id": "phone-1", "text": "On my way", "shortcut": ";omw"}
    st, p = app.api("POST", "/api/dictionary/push", {"entries": [phone]})
    st, f = app.api("GET", "/api/dictionary?q=;omw")
    check([x["id"] for x in f["items"]] == ["phone-1"], f"what a phone made arrives ({p} {f})")

    st, r = app.api("GET", "/api/dictionary/archive?q=" + urllib.parse.quote(word))
    check(st == 200 and r["items"] and word.lower() in r["items"][0]["text"].lower() and r["items"][0]["url"].startswith("/"),
          f"lines of the archive with “{word}” ({st} {r['items'][:1]})")
    st, r = app.api("GET", "/api/dictionary/archive?q=" + urllib.parse.quote('") OR *'))
    check(st == 200, f"typed signs are only words ({st})")
    st, i = app.api("GET", "/api/dictionary/ideas")
    texts = [x["text"] for x in i["items"]]
    line = "Thank you for writing to the Example Choir."
    check(st == 200 and line in texts, f"a line reused in three documents is an idea ({st} {texts[:8]})")
    app.api("POST", "/api/dictionary/ideas/skip", {"text": line})
    st, i = app.api("GET", "/api/dictionary/ideas")
    check(line not in [x["text"] for x in i["items"]], "a skipped idea stays away")


def clipboard(app, home):
    st, s = app.api("GET", "/api/clips/settings")
    check(st == 200 and s["settings"]["on"] is False, f"off until turned on ({st} {s})")
    st, k = copy(app, b"while it is off", kind="text", app="com.example.editor", app_name="Editor")
    check(not k.get("kept") and not (home / "clips").exists(), f"nothing kept while off ({st} {k})")
    st, s = app.api("PUT", "/api/clips/settings", {"on": True, "days": 0, "gb": 0,
                                                   "forbidden": [{"id": "com.example.bank", "name": "Bank"}]})
    check(st == 200 and s["settings"]["on"], f"turned on, no limits ({st} {s})")
    st, a = copy(app, "The kettle is on".encode(), kind="text", app="com.example.editor", app_name="Editor")
    check(a.get("kept"), f"a text kept ({st} {a})")
    st, k = copy(app, b"balance 12", kind="text", app="com.example.bank", app_name="Bank")
    check(not k["kept"], f"nothing from a forbidden app ({k})")
    # an invented key of the shape AWS documents
    st, k = copy(app, b"AKIA" + b"IOSFODNN7EXAMPLE", kind="text", app="com.example.editor", app_name="Editor")
    check(not k["kept"], f"a key isn't kept ({k.get('why')})")
    st, k = copy(app, b"https://example.com/tea", kind="text", app="com.example.editor", app_name="Editor")
    check(k["clip"]["kind"] == "link", f"a link is known as one ({k})")
    st, p = copy(app, png(), kind="picture", mime="image/png", app="com.example.paint", app_name="Paint")
    check(p.get("kept"), f"a picture kept ({st} {p})")
    st, k = copy(app, b"<svg/>", kind="picture", mime="image/svg+xml", app="x", app_name="x")
    check(st == 400, f"a picture that could run isn't taken ({st})")
    st, again = copy(app, "The kettle is on".encode(), kind="text", app="com.example.editor", app_name="Editor")
    st, li = app.api("GET", "/api/clips")
    check(again["clip"]["id"] == a["clip"]["id"] and len(li["items"]) == 3 and li["items"][0]["id"] == a["clip"]["id"],
          f"copied again, it moves to the top ({len(li['items'])})")
    st, li = app.api("GET", "/api/clips?q=kett")
    check([c["id"] for c in li["items"]] == [a["clip"]["id"]], f"found by the start of a word ({li})")
    got = app.raw(f"/api/clips/{p['clip']['id']}/content")
    check(got[0] == 200 and got[1] == png(), f"the picture comes back whole ({got[0]})")
    st, _ = app.api("DELETE", f"/api/clips/{p['clip']['id']}")
    st2, _ = app.api("GET", f"/api/clips/{p['clip']['id']}/content")
    check(st == 200 and st2 == 404, f"one deleted ({st} {st2})")
    st, _ = app.api("DELETE", "/api/clips")
    st, li = app.api("GET", "/api/clips")
    check(li["items"] == [], "all cleared")


def ms():
    return int(time.time() * 1000)


def pausing(app):
    def new(text, looked):
        return copy(app, text.encode(), kind="text", app="com.example.editor", app_name="Editor", looked=looked)[1]
    looked = ms()
    check(new("before the pause", looked)["kept"], "kept before a pause")
    st, p = app.api("POST", "/api/clips/pause", {"minutes": 15})
    check(st == 200 and p["paused"] and 14 * 60_000 < p["until"] - ms() <= 15 * 60_000, f"paused for 15 minutes ({st} {p})")
    during = ms()
    k = new("said in confidence", during)
    check(not k["kept"] and "paused" in k["why"], f"nothing is kept meanwhile ({k})")
    st, s = app.api("PUT", "/api/clips/settings", {"pictures": True, "since": 0, "until": 0})
    check(s["paused"], "changing another setting doesn't end the pause")
    st, p = app.api("POST", "/api/clips/pause", {"minutes": 0})
    check(st == 400, f"a pause of nothing is refused ({st} {p})")
    st, p = app.api("POST", "/api/clips/pause", {})
    check(p["paused"] and p["until"] is None, f"or until it's resumed ({p})")
    st, p = app.api("POST", "/api/clips/resume", {})
    check(st == 200 and not p["paused"], f"resumed ({st} {p})")
    k = new("said in confidence", during)
    check(not k["kept"], f"what was copied during the pause isn't kept after it either ({k})")
    time.sleep(0.01)
    check(new("after the pause", ms())["kept"], "what's copied from then on is")
    # off and on again is the same
    app.api("PUT", "/api/clips/settings", {"on": False})
    st, p = app.api("POST", "/api/clips/pause", {})
    check(st == 409, f"there's nothing to pause while it's off ({st} {p})")
    off = ms()
    app.api("PUT", "/api/clips/settings", {"on": True})
    check(not new("copied while it was off", off)["kept"], "what was copied while it was off isn't kept")
    st, li = app.api("GET", "/api/clips")
    texts = [c["text"] for c in li["items"]]
    check(texts == ["after the pause", "before the pause"], f"so the history has just those ({texts})")


def closed(env, home):
    """What Fusion.app's background part does with what's copied while Fusion is closed."""
    def fusion(*words, body=b""):
        t = time.time()
        p = subprocess.run([str(base.RUST), "clips", *words], input=body, env=env, capture_output=True, timeout=60)
        out = p.stdout.decode()
        return p.returncode, (base.json.loads(out) if out.startswith("{") else out + p.stderr.decode()), time.time() - t

    def take(body, kind="text", mime="text/plain", looked=None, app="com.example.editor"):
        return fusion("take", kind, mime, str(looked or ms()), app, "Editor", body=body)

    saved = sorted(p.name for p in (home / "before-updates").glob("*"))
    code, r, took = take(b"copied while Fusion is closed")
    check(code == 0 and r["kept"], f"kept without Fusion running, in {took:.2f} s ({r})")
    check(take(b"balance 13", app="com.example.bank")[1]["kept"] is False, "nothing from a forbidden app")
    check(take(b"AKIA" + b"IOSFODNN7EXAMPLE")[1]["kept"] is False, "nor what looks like a key")
    check(take(png(), "picture", "image/png")[1]["kept"], "a picture too")
    during = ms()
    code, said, _ = fusion("pause", "60")
    check(code == 0 and "paused for" in said, f"paused from the command line ({said.strip()})")
    check(take(b"said in confidence", looked=during)[1]["kept"] is False, "nothing is kept during a pause")
    code, said, _ = fusion("resume")
    check(code == 0 and "is on" in said, f"and resumed ({said.strip()})")
    check(take(b"said in confidence", looked=during)[1]["kept"] is False, "nor what was copied during it")
    # both at once: a writer beside another
    many = [subprocess.Popen([str(base.RUST), "clips", "take", "text", "text/plain", str(ms()), "com.example.editor", "Editor"], env=env,
                             stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL) for _ in range(6)]
    for n, p in enumerate(many):
        p.stdin.write(f"one of many {n}".encode())
        p.stdin.close()
    check([p.wait(60) for p in many] == [0] * 6, "six at the same time all go in")
    check(sorted(p.name for p in (home / "before-updates").glob("*")) == saved, "and no copy of the databases was made for it")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    app = base.App(env, home)
    app.start()
    try:
        st, i = app.api("GET", "/api/dictionary/ideas")
        check(st == 200, f"ideas before there's any document ({st})")
        for n in range(3):
            letter = base.WORK / f"letter-{n}.txt"
            letter.write_text(f"Letter {n}\nThank you for writing to the Example Choir.\nNumber {n}.\n")
            st, r = app.api("POST", "/api/resources/find", {"path": str(letter), "add": True})
            check(st == 200, f"a document added ({st} {r})")
        con = sqlite3.connect(home / "pytts.db", timeout=30)
        with con:
            words = con.execute("SELECT text FROM segments WHERE length(text) > 20 LIMIT 1").fetchone()[0].split()
            # their text as the documents flow keeps it, without waiting for the flow
            con.execute("DELETE FROM resource_text")
            for n, (rid,) in enumerate(con.execute("SELECT id FROM resources WHERE name LIKE 'letter-%'").fetchall()):
                con.execute("INSERT INTO resource_text(resource_id, kind, text) VALUES (?, 'page', ?)",
                            (rid, f"Letter {n}\nThank you for writing to the Example Choir.\nNumber {n}."))
        con.close()
        dictionary(app, home, max((w.strip(".,?!") for w in words), key=len))
        clipboard(app, home)
        pausing(app)
        app.stop()
        closed(env, home)
        app.start()
        st, li = app.api("GET", "/api/clips?limit=100")
        texts = [c["text"] for c in li["items"] if c["kind"] != "picture"]
        check(len(texts) == 9 and len(li["items"]) == 10 and "copied while Fusion is closed" in texts and "said in confidence" not in texts,
              f"Fusion shows all of it once it's open ({sorted(texts)})")
        check(not (home / "clips" / "to-read").exists(), "and takes the pictures copied meanwhile to read their words")
        # not while it's closed, when that's turned off
        app.api("PUT", "/api/clips/settings", {"closed": False})
        app.stop()
        p = subprocess.run([str(base.RUST), "clips", "take", "text", "text/plain", str(ms()), "x", "x"], input=b"not this", env=env,
                           capture_output=True, timeout=60)
        check(base.json.loads(p.stdout)["kept"] is False, "with that switch off, nothing is kept while Fusion is closed")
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
