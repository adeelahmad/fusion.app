"""What people have inside other things, end to end (ADR-160), with the real app (rust/app/target/release/fusion) on a
copy of the fixture's home. Every file is invented here:

- `POST /api/added`: a saved web page, a WhatsApp export in a zip with a voice message, years of mail in one .mbox, an
  RTF letter and a CSV of questions. What's inside the zip and the .mbox becomes files of its own;
- the words of each are found by search; the conversation in the .mbox is joined by its ids, not by its subject;
- tags on many files at once, and taken off again;
- the table's rows become examples; the version, finished, leaves as Parquet;
- following a feed: an address on the person's own network is refused; the list (OPML) from another reader comes in.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/documents_in_e2e.py
Its work is DOCUMENTS_E2E_WORK, else PARITY_FIXTURES/documents-in-e2e, removed at the end unless KEEP=1. FUSION_BIN is
another binary."""
import io
import json
import os
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
import uuid
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RUST = Path(os.environ.get("FUSION_BIN") or ROOT / "rust/app/target/release/fusion")
FIXTURES = Path(os.environ.get("PARITY_FIXTURES") or Path.home() / "scratch/fixtures")
WORK = Path(os.environ.get("DOCUMENTS_E2E_WORK") or FIXTURES / "documents-in-e2e")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS, PASSED = [], []


def check(ok, what):
    (PASSED if ok else FAILS).append(what)
    print(("ok   " if ok else "FAIL ") + what, flush=True)
    return ok


def until(what, get, ok, seconds=60, every=0.5):
    end, last = time.time() + seconds, None
    while time.time() < end:
        last = get()
        if ok(last):
            return last
        time.sleep(every)
    print(f"     (waited {seconds}s for {what}; last: {str(last)[:600]})")
    return last


class App:
    def __init__(self, env, home):
        self.env, self.home, self.proc, self.token = env, home, None, ""
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            self.port = s.getsockname()[1]

    def start(self):
        out = open(self.home.parent / "app.log", "a")
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env,
                                     cwd=str(self.home.parent), stdout=out, stderr=subprocess.STDOUT)
        tok = self.home / "web.token"
        for _ in range(300):
            time.sleep(0.1)
            if tok.is_file():
                self.token = tok.read_text().strip()
                if self.api("GET", "/api/info")[0] == 200:
                    return
        raise SystemExit("the app didn't start: see app.log")

    def send(self, method, path, data=None, kind="application/json"):
        h = {"Authorization": f"Bearer {self.token}", "X-Fusion": "1", "Content-Type": kind}
        req = urllib.request.Request(f"http://127.0.0.1:{self.port}{path}", data=data, method=method, headers=h)
        try:
            with OPEN.open(req, timeout=60) as r:
                return r.status, r.read()
        except urllib.error.HTTPError as e:
            return e.code, e.read()
        except (urllib.error.URLError, ConnectionError) as e:
            return 0, str(e).encode()

    def api(self, method, path, body=None):
        st, b = self.send(method, path, None if body is None else json.dumps(body).encode())
        try:
            return st, json.loads(b) if b else None
        except ValueError:
            return st, b.decode("utf-8", "replace")

    def add(self, files):
        mark = uuid.uuid4().hex
        out = b"".join(
            f'--{mark}\r\nContent-Disposition: form-data; name="files"; filename="{n}"\r\n\r\n'.encode() + d + b"\r\n"
            for n, d in files)
        return self.send("POST", "/api/added", out + f"--{mark}--\r\n".encode(), f"multipart/form-data; boundary={mark}")

    def stop(self):
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGINT)
            try:
                self.proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()


def make_home():
    home, media = WORK / "home", WORK / "media"
    shutil.copytree(ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token", "*-wal", "*-shm"))
    media.mkdir()
    for f in (ROOT / "rust/fixture/media").iterdir():
        if f.suffix in (".wav", ".mp3"):
            shutil.copy(f, media / f.name)
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for mid, path in con.execute("SELECT id, path FROM media").fetchall():
            con.execute("UPDATE media SET path = ?, dir = ? WHERE id = ?",
                        (str(media / Path(path).name), str(media), mid))
    con.close()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    tmp = os.environ.get("TMPDIR") or str(Path.home() / "scratch/tmp")
    env.update(PYTTS_HOME=str(home), PYTTS_CACHE=str(WORK / "cache"), HOME=str(WORK), TZ="UTC", LANG="C.UTF-8",
               NO_PROXY="127.0.0.1,localhost", TMPDIR=tmp, TMP=tmp, TEMP=tmp, FUSION_SETTINGS_STORE="file",
               FUSION_SECRET_STORE="file", FUSION_MODEL_DOWNLOAD="0")
    return home, env


def mail(n, who, subject, body, day, refs=()):
    head = [f"From {who}@example.org Mon Mar  {day} 10:00:00 2025", f"From: {who.title()} <{who}@example.org>",
            "To: Mira <mira@example.org>", f"Subject: {subject}", f"Message-ID: <m{n}@example.org>",
            f"Date: Mon, {day:02d} Mar 2025 10:00:00 +0000"]
    if refs:
        head += [f"In-Reply-To: <m{refs[-1]}@example.org>", "References: " + " ".join(f"<m{r}@example.org>" for r in refs)]
    return "\n".join(head + ["Content-Type: text/plain; charset=utf-8", "", body, "", ""])


def files():
    wav = next(p for p in sorted((ROOT / "rust/fixture/media").iterdir()) if p.suffix == ".wav").read_bytes()
    chat = ("12/03/2025, 09:15 - Messages and calls are end-to-end encrypted.\n"
            "12/03/2025, 09:16 - Tomas: Did you water the persimmon tree?\n"
            "12/03/2025, 09:17 - Mira: Yes, twice\n12/03/2025, 09:18 - Tomas: PTT-1.wav (file attached)\n")
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w") as f:
        f.writestr("WhatsApp Chat with Tomas.txt", chat)
        # another sound than the fixture's own, so it isn't the same file again
        f.writestr("PTT-1.wav", wav[:-2] + b"\x01\x00")
        f.writestr("../outside.txt", "this must stay inside")
    box = (mail(1, "ines", "The quince harvest", "We picked forty quinces.", 3)
           + mail(2, "tomas", "Re: The quince harvest", "Save me three.", 4, (1,))
           + mail(3, "ines", "Re: The quince harvest", "They're in the blue crate.", 5, (1, 2))
           + mail(4, "stranger", "The quince harvest", "A different harvest altogether.", 6))
    page = "<html><head><title>Bees in winter</title></head><body><article><h1>Bees in winter</h1>" + \
           "<p>Bees cluster around the queen to keep warm.</p>" * 4 + "</article></body></html>"
    rtf = r"{\rtf1\ansi{\fonttbl{\f0 Arial;}}\f0 Dear Mira,\par the marmalade recipe is enclosed.\par}"
    rows = "Question,Answer,Note\nWhen is the harvest?,In March,\nWho has the crate?,Ines,blue\nWho waters the tree?,,\n"
    return [("WhatsApp Chat with Tomas.zip", z.getvalue()), ("Old mail.mbox", box.encode()), ("Bees in winter.html", page.encode()),
            ("letter.rtf", rtf.encode()), ("questions.csv", rows.encode())]


def found(app, words):
    st, v = app.api("GET", f"/api/resources/search?q={words}")
    return v["hits"] if st == 200 else []


def main():
    if not RUST.is_file():
        raise SystemExit(f"build it first: {RUST}")
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    home, env = make_home()
    app = App(env, home)
    app.start()
    try:
        st, b = app.add(files())
        check(st == 200 and len(json.loads(b).get("added", [])) == 5, f"five files added ({st})")

        def rows(sql, *a):
            con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True, timeout=10)
            try:
                return con.execute(sql, a).fetchall()
            except sqlite3.Error as e:
                return [("error", str(e))]
            finally:
                con.close()

        def inbox():
            v = app.api("GET", "/api/mail/inbox?show=all&q=quince&limit=20")[1]
            return next((x for x in v.values() if isinstance(x, list)), []) if isinstance(v, dict) else []

        # (mail from strangers waits in the Inbox: it isn't a file until somebody keeps it, ADR-122)
        held = until("the old mail", inbox, lambda v: len(v) >= 4, 90)
        check(len(held) == 4, f"the .mbox gave its four messages ({len(held)})")
        check(not list(WORK.glob("**/outside.txt")) or all((home in p.parents) for p in WORK.glob("**/outside.txt")),
              "nothing in the zip got out of its folder")

        for w, what in [("persimmon", "the chat"), ("cluster", "the web page"),
                        ("marmalade", "the RTF letter"), ("crate", "the table")]:
            v = until(w, lambda: found(app, w), bool, 60)
            check(bool(v), f"“{w}” finds {what}")

        ms = inbox()
        first = next((m for m in ms if m.get("subject") == "The quince harvest" and "ines" in json.dumps(m).lower()), None)
        if check(first is not None, "the mail is in the Inbox"):
            st, t = app.api("GET", f"/api/mail/inbox/{first['id']}/thread")
            check(st == 200 and len(t["messages"]) == 3, f"three messages in the conversation ({st}, {len((t or {}).get('messages', []))}), not the stranger's")
            check([("forty" in m["body"], "three" in m["body"], "blue" in m["body"]).index(True) for m in t["messages"]] == [0, 1, 2],
                  "oldest first")

        refs = [f"x{i}" for (i,) in rows("SELECT id FROM resources WHERE kind IN ('document','webpage','archive','mailbox') AND path LIKE '%/added/%' LIMIT 4")]
        st, v = app.api("POST", "/api/tags/files", {"files": refs, "add": ["Harvest"]})
        check(st == 200 and len(v["changed"]) == 4, f"four files tagged at once ({st} {str(v)[:200]})")
        st, v = app.api("POST", "/api/tags/files", {"files": refs[:2], "remove": ["Harvest"]})
        check(st == 200 and len(v["changed"]) == 2, "taken off two")

        table = next((f"x{i}" for i, p in rows("SELECT id, path FROM resources") if (p or "").endswith("questions.csv")), None)
        st, v = app.api("GET", f"/api/resources/{table}/table?rows=2")
        check(st == 200 and v["sheets"][0]["columns"][:2] == ["Question", "Answer"], f"the table's columns ({st} {str(v)[:200]})")
        st, d = app.api("POST", "/api/datasets", {"slug": "harvest", "title": "Harvest questions", "kind": "qa"})
        slug = "harvest" if st == 200 else None
        check(bool(slug), f"a dataset ({st} {str(d)[:200]})")
        st, v = app.api("POST", f"/api/datasets/{slug}/table", {"resource": table, "input": "{Question}", "output": "{Answer}"})
        check(st == 200 and v["added"] == 2 and v["empty"] == 1, f"two rows as examples, one had no answer ({st} {str(v)[:200]})")
        n = v.get("version", 1) if isinstance(v, dict) else 1
        st, v = app.api("POST", f"/api/datasets/{slug}/versions/{n}/freeze", {})
        check(st == 200, f"the version finished ({st} {str(v)[:200]})")
        st, v = app.api("POST", f"/api/datasets/{slug}/versions/{n}/export", {"format": "parquet"})
        got = list(home.glob("**/*.parquet"))
        check(st == 200 and got and all(p.read_bytes()[:4] == b"PAR1" == p.read_bytes()[-4:] for p in got),
              f"Parquet files ({st} {[p.name for p in got]} {str(v)[:200] if st != 200 else ''})")

        st, v = app.api("POST", "/api/feeds", {"url": f"http://127.0.0.1:{app.port}/feed.xml"})
        check(st == 400, f"a feed on this computer is refused ({st} {str(v)[:160]})")
        opml = '<opml><body><outline text="Bees" xmlUrl="https://bees.example.org/feed.xml"/></body></opml>'
        st, v = app.api("POST", "/api/feeds/import", {"opml": opml, "first": 0})
        st2, fs = app.api("GET", "/api/feeds")
        check(st == 200 and [f["title"] for f in fs["feeds"]] == ["Bees"], f"another reader's list ({st} {str(v)[:160]})")
        # (its transcription is started; whether it's written down depends on having the speech model)
        voice = until("the voice message",
                      lambda: [ln for p in home.glob("logs/runs/*.log") for ln in p.read_text(errors="replace").splitlines()
                               if ln.endswith("WhatsApp Chat with Tomas/PTT-1.wav")], bool, 150)
        check(bool(voice), "the zip's voice message is taken in and sent to be transcribed")
        st, runs = app.api("GET", "/api/flows/runs?limit=100")
        bad = [r for r in (runs or {}).get("runs", []) if r.get("state") == "failed"] if isinstance(runs, dict) else []
        check(not bad, f"no run failed ({str(bad)[:400]})")
    finally:
        app.stop()
    if not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    print(f"{len(PASSED)} ok, {len(FAILS)} failed")
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
