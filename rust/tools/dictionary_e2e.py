"""The dictionary and the clipboard history (ADR-138) on the real binary: entries made, found, used, edited, deleted
and synced as the keyboards do; lines and ideas from the archive; clips kept, left out, found and cleared.

On a copy of the HTTP fixture (invented people; never real data), with an invented line said in three documents.

    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/dictionary_e2e.py

Work folder: DICTIONARY_WORK, else PARITY_FIXTURES/dictionary-e2e; removed at the end unless KEEP=1."""
import os
import shutil
import sqlite3
import struct
import sys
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
