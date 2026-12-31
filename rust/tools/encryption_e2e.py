"""Locking an archive's databases and going back (ADR-150), with the real program on an invented archive.

    python3 -I rust/tools/encryption_e2e.py

The fixture's archive, with a name nobody else has in it, is used, backed up to a folder, checked and locked through the
web app's routes; the program is killed while it locks, and started again. Then every file under the home is looked
through for the name and for readable databases, the program is used on the locked archive, its key is lost and found
again, and everything is made readable. Where gpg is installed, a key of its own opens all of that too. A file Fusion made from a resource
is looked at along the way, and a recording goes into the vault and out. Every row that was there before is compared with what's
there after. Its work is rust/app/target/encryption-e2e; KEEP=1 keeps it."""
import hashlib
import io
import json
import os
import pty
import select
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.argv[1:] = ["-", "-"]  # (upgrade_e2e reads two programs from the command line)
import flows_e2e as fe  # noqa: E402
import mattermost_e2e as mm  # noqa: E402  (its stand-in for a Mattermost server)
import upgrade_e2e as up  # noqa: E402  (its notes of a database, its list of reads)

fe.WORK = fe.ROOT / "rust/app/target/encryption-e2e"
up.HOME = HOME = fe.WORK / "home"
up.WHEN = up.WHEN | {("media", "extra_at")}  # (when the program last looked for a file's own fields: rust/reads/src/metadata.rs)
NAME = "Zoharin Quillfeather"
PASS = "correct horse battery"
VAULT = "seven grey herons at dusk"


def holding(what):
    """The files under the home that hold these bytes."""
    return sorted(str(p.relative_to(HOME)) for p in HOME.rglob("*") if p.is_file() and not p.is_symlink() and what in p.read_bytes())


def typed(env, answers, *words):
    """A command that asks for something the screen doesn't show, answered on a terminal of its own."""
    pid, fd = pty.fork()
    if pid == 0:
        os.execve(str(fe.RUST), [str(fe.RUST), *words], env)
    said, asked, left, end = b"", b"", list(answers), time.time() + 60
    while time.time() < end:
        if select.select([fd], [], [], 0.3)[0]:
            try:
                got = os.read(fd, 4096)
            except OSError:
                break
            if not got:
                break
            said += got
            asked += got
            if left and asked.rstrip().endswith(b":"):
                time.sleep(0.2)  # (the terminal stops showing what's typed just after the question)
                os.write(fd, left.pop(0).encode() + b"\n")
                said, asked = said + b"\n", b""
    return os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]), said.decode(errors="replace")


def fusion(env, *words):
    p = subprocess.run([str(fe.RUST), *words], env=env, capture_output=True, text=True, timeout=120)
    return p.returncode, p.stdout + p.stderr


PAGE = json.dumps([f"{NAME} {n}" for n in range(12000)]).encode()  # (several of the locked format's blocks)
MEMO = "ab" * 32


def a_page():
    """A resource with a file a step made, as the engine leaves them; where its file is, and its address."""
    at = HOME / "derived" / MEMO[:2] / MEMO / "page.json"
    at.parent.mkdir(parents=True)
    at.write_bytes(PAGE)
    con = sqlite3.connect(HOME / "pytts.db")
    with con:
        rid = con.execute("INSERT INTO resources(uid, kind, origin, name, first_seen, updated) VALUES ('ab12', 'document', 'found', 'letter', 1, 1)").lastrowid
        did = con.execute("INSERT INTO derivatives(resource_id, kind, key, producer, mime, file, size, digest, memo, created) "
                          "VALUES (?, 'page_image', 'page=1', 'test@1', 'application/json', ?, ?, ?, ?, 1)",
                          (rid, f"{MEMO[:2]}/{MEMO}/page.json", len(PAGE), hashlib.sha256(PAGE).hexdigest(), MEMO)).lastrowid
    con.close()
    return at, f"/api/resources/x{rid}/derivatives/{did}/file"


def everywhere():
    """A file with the name in it wherever Fusion keeps what it made; where each is, and what's in it."""
    lines = b"".join(json.dumps({"text": f"{NAME} {n} {os.urandom(40).hex()}"}).encode() + b"\n" for n in range(9000))
    zipped = fe.WORK / "letters.zip"
    with zipfile.ZipFile(zipped, "w") as z:  # (not packed smaller: the name can be looked for)
        z.writestr("words/letter.txt", f"{NAME} wrote this.")
    letter = f"From: {NAME} <q@example.com>\r\nSubject: Hello\r\n\r\nA letter.\r\n".encode()
    files = {
        "mail/home/spool/7.eml": letter,
        "shared/Letters.zip": zipped.read_bytes(),
        "datasets/letters/v1/train.jsonl": lines,
        "evals/sets/letters-1.jsonl": lines[:5000],
        "tune/adapters/letters/adapter.safetensors": lines[:200_000],
        "tune/speech/runs/one/job/data/said.txt": lines[:3000],
        "cache/web/media/900001-1.jpg": lines[:70_000],
        "cache/tracks/900001/1.m4a": lines[:66_000],
        "logs/run.log.1": lines[:9000],
        "logs/runs/900001.log": lines[:900],
        f"made/{'cd'}/{'cd' * 32}/song.txt": lines[:1000],
        "labels/letters.json": json.dumps({"format": 1, "dataset": "letters", "labels": [{"label": NAME, "children": []}]}).encode(),
        "hooks/payloads/900001.json": json.dumps({"from": NAME}).encode(),
        "ask-chats/900001/files/letter.txt": f"{NAME} wrote this.\n".encode(),
        "routines/letters.json": json.dumps({"id": "letters", "title": NAME, "steps": []}).encode(),
        "mattermost/chat.example.com/Letters/2026-05-04 Letters.json": json.dumps({"fusion_chat": 1, "app": "Mattermost", "messages": [{"from": NAME, "text": "Hello"}]}).encode(),
        "data/letters.csv": f"name,letters\n{NAME},4\n".encode(),
        "dictionary.json": json.dumps({"version": 1, "store": "s1", "rev": 1, "entries": [
            {"id": "e1", "kind": "word", "text": NAME, "created": 1, "updated": 1, "rev": 1}]}).encode(),
        "feeds.json": json.dumps({"feeds": [{"id": "f1", "url": "http://127.0.0.1:9/feed", "title": NAME, "on": False, "every": 24}]}).encode(),
        "data.json": json.dumps({"queries": [{"id": "q1", "name": NAME, "source": "library", "sql": "SELECT 1", "at": 1}]}).encode(),
        "mail-important.json": json.dumps({"always": [NAME]}).encode(),
    }
    for name, data in files.items():
        at = HOME / name
        at.parent.mkdir(parents=True, exist_ok=True)
        at.write_bytes(data)
        os.utime(at, (time.time() - 3 * 86400,) * 2)
    for name in ("lancedb/folders.db", "sync/theirs.db"):
        (HOME / name).parent.mkdir(parents=True, exist_ok=True)
        con = sqlite3.connect(HOME / name)
        with con:
            con.execute("CREATE TABLE IF NOT EXISTS said(words TEXT)")
            con.execute("INSERT INTO said VALUES (?)", (NAME,))
        con.close()
    # what other programs work on stays as it is
    (HOME / "tune/speech/base").mkdir(parents=True, exist_ok=True)
    (HOME / "tune/speech/base/model.txt").write_bytes(b"a public model")
    return files


def taken_in(app):
    """What comes in from Mattermost, and tables sent to be looked through, are locked as they come, and read as ever."""
    chat = mm.Server()
    now = int(time.time() * 1000)
    chat.say("garden", "mira", "The persimmon has three fruits", now - 120_000,
             [("f1", "plan.txt", b"Mulch the persimmon with straw."), ("f2", "hum.wav", b"RIFF not really a sound")])
    status, r = app.api("POST", "/api/mattermost", {"url": chat.url, "login": "mira", "password": mm.PASSWORD})
    fe.check(status == 200, f"a Mattermost server is connected ({status})")
    app.api("PUT", f"/api/mattermost/{r['server']['id']}/channels", {"channels": [{"id": "garden", "from": "month", "files": True}]})
    def came():
        found = app.api("GET", "/api/resources/search?q=persimmon")
        return json.dumps(found[1]) if found[0] == 200 else ""
    fe.until("its channel", came, lambda t: "Garden" in t and "plan" in t, 120)
    fe.check("Garden" in came() and "plan" in came(), f"what was said there is found by its words ({came()[:300]})")
    kept = [p for p in (HOME / "mattermost").rglob("*") if p.is_file()]
    open_ = [p.name for p in kept if p.read_bytes()[:8] != b"RCLONE\0\0"]
    fe.check(len(kept) >= 4 and [n for n in open_ if not n.endswith(".wav")] == [] and len(open_) == 1,
             f"and lies there locked, but for the recording ({open_} of {len(kept)})")
    # (a step works on a readable copy, gone when it's done)
    fe.until("the steps done", lambda: holding(b"persimmon"), lambda h: not h, 60)
    fe.check(not holding(b"persimmon"), f"nothing readable of it is left ({holding(b'persimmon')})")
    app.api("PATCH", f"/api/mattermost/{r['server']['id']}", {"on": False})
    base = fe.WORK / "tides.db"
    con = sqlite3.connect(base)
    con.execute("PRAGMA journal_mode = wal")
    with con:
        con.execute("CREATE TABLE tides(place TEXT, height REAL)")
        con.execute("INSERT INTO tides VALUES ('Quince Harbour', 4.5)")
    con.execute("PRAGMA wal_checkpoint(TRUNCATE)")
    con.close()
    for name, data in {"tides.db": base.read_bytes(), "heights.csv": b"place,height\nQuince Harbour,4.5\n"}.items():
        req = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/data/upload?name={name}", data=data, method="POST",
                                     headers={"Authorization": f"Bearer {app.token}", "X-Fusion": "1"})
        with urllib.request.urlopen(req, timeout=30) as r:
            sent = json.loads(r.read())
        table = name.split(".")[0]
        status, r = app.api("POST", "/api/data/query", {"source": sent["file"]["id"], "sql": f"SELECT place FROM {table}"})
        fe.check(status == 200 and "Quince Harbour" in json.dumps(r), f"{name} is sent and asked ({status} {json.dumps(r)[:200]})")
    base.unlink()
    fe.check(not holding(b"Quince Harbour"), f"both lie there locked ({holding(b'Quince Harbour')})")


def unlocked(files):
    """The ones that aren't locked."""
    return [n for n in files if (HOME / n).read_bytes()[:8] != b"RCLONE\0\0"]


def package(app, name="Letters.zip"):
    """A package as it's saved from the page."""
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/share/packages/{name}", headers={"Authorization": f"Bearer {app.token}", "X-Fusion": "1"})
    with urllib.request.urlopen(req, timeout=30) as r:
        return r.read()


def shown(app, url):
    """The file whole, and a part of it that crosses two blocks."""
    def get(**more):
        req = urllib.request.Request(f"http://127.0.0.1:{app.port}{url}", headers={"Authorization": f"Bearer {app.token}", "X-Fusion": "1", **more})
        with urllib.request.urlopen(req, timeout=30) as r:
            return r.status, r.read()
    return get() == (200, PAGE) and get(Range="bytes=65000-66999") == (206, PAGE[65000:67000])


def vault(app, way, ref):
    """A file moved in or out of the vault, to the end of the job; what it said."""
    status, r = app.api("POST", f"/api/encryption/vault/{way}", {"id": ref})
    if status != 200:
        return r
    return fe.until(f"the file {way}", lambda: app.api("GET", f"/api/jobs/{r['job']}")[1], lambda j: j["status"] != "running", 60)


def lock_of(app, way, **body):
    """The vault's own lock: what was answered."""
    return app.api("POST", f"/api/encryption/vault/{way}", body)


def silent(app, mid, line):
    """While the vault is locked: what still tells of the recording in it."""
    def plays():
        try:
            return bool(heard(app, mid))
        except urllib.error.HTTPError:
            return False
    v = app.api("GET", "/api/encryption/vault")[1]
    found = app.api("GET", "/api/search/all?q=" + urllib.parse.quote(f'"{line}"'))[1]
    told = {"the list": v["items"], "its words": line in json.dumps(app.api("GET", f"/api/files/{mid}")[1]), "search": line in json.dumps(found.get("results", found)),
            "its sound": plays(), "not counted": v["hidden"] != [f"m{mid}"]}
    return [k for k, x in told.items() if x]


def heard(app, mid):
    """A recording as the browser gets it, and a part of it."""
    def get(**more):
        req = urllib.request.Request(f"http://127.0.0.1:{app.port}/media/{mid}", headers={"Authorization": f"Bearer {app.token}", "X-Fusion": "1", **more})
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.read()
    return get(), get(Range="bytes=70000-70999")


def state(app):
    return app.api("GET", "/api/encryption")[1]


def gpg(*words, text=""):
    """gpg, with a ring of its own."""
    ring = fe.WORK / "ring"
    ring.mkdir(mode=0o700, exist_ok=True)
    p = subprocess.run(["gpg", "--homedir", str(ring), "--batch", "--yes", "--quiet", "--trust-model", "always", "--pinentry-mode", "loopback",
                        "--passphrase", "", *words], input=text, capture_output=True, text=True, timeout=120)
    if p.returncode:
        sys.exit(f"gpg {words}: {p.stderr}")
    return p.stdout


def replaced(env, place, recovery, mid, sound, files):
    """A locked archive's backup on an empty computer, with the recovery key (the GPG key's, where there's one): locked
    there too, and it opens."""
    app = fe.App(env)
    app.start()
    pid = app.api("GET", "/api/backups")[1]["destinations"][0]["id"]
    was = app.api("GET", "/api/backups")[1]["destinations"][0]["last"]["at"]
    app.api("POST", f"/api/backups/places/{pid}/now", {})
    fe.until("a backup of the locked archive", lambda: app.api("GET", "/api/backups")[1]["destinations"][0]["last"], lambda b: b["at"] != was, 60)
    fe.check(not holding(NAME.encode()), "a backup leaves nothing readable behind")
    app.stop()
    away = fe.WORK / "home-lost"
    HOME.rename(away)
    HOME.mkdir()
    try:
        app = fe.App(env)
        app.start()
        there = app.api("POST", "/api/backups/browse", {"target": str(place)})[1]["machines"][0]
        who = there["machine"]
        if there["gpg"]:
            recovery = gpg("--decrypt", text=there["gpg"][0]["message"])
        _, r = app.api("POST", "/api/backups/restore", {"target": str(place), "machine": who, "recovery_key": recovery, "what": ["catalogue", "settings"]})
        fe.check("job" in r, f"the restore begins ({r})")
        j = fe.until("the restore", lambda: app.api("GET", f"/api/jobs/{r['job']}")[1], lambda j: j["status"] != "running", 60)
        fe.check(j["status"] == "done", f"it goes back on an empty computer ({j.get('error')})")
        app.stop()
        fe.check(not holding(NAME.encode()), f"nothing readable there {holding(NAME.encode())}")
        app = fe.App(env)
        app.start()
        fe.check(NAME in json.dumps(app.api("GET", "/api/voices")[1]), "and the next start opens it, with the name there")
        fe.check(lock_of(app, "open", secret=VAULT)[0] == 200 and heard(app, mid)[0] == sound, "and the vault opens there with its passphrase, and plays")
        fe.check(state(app)["databases"]["on"], f"locked as it was {state(app)['databases']}")
        # (the cache and the logs aren't in a backup, nor is the email: this place has the catalogue and the settings)
        back = [n for n in files if n.split("/")[0] in ("shared", "datasets", "evals", "tune", "made") and not n.startswith("made/")]
        fe.check(not unlocked(back), f"and so is what Fusion had made {unlocked(back)}")
        fe.check(package(app) == files["shared/Letters.zip"], "a package made to share is saved readable from there")
        app.stop()
    finally:
        if app.proc.poll() is None:
            app.stop()
        shutil.rmtree(HOME, ignore_errors=True)
        away.rename(HOME)


def copied(env, words):
    """What Fusion.app's background part hands over when something is copied while Fusion is closed."""
    p = subprocess.run([str(fe.RUST), "clips", "take", "text", "text/plain", str(int(time.time() * 1000)), "com.example.editor", "Editor"],
                       input=words, env=env, capture_output=True, timeout=60)
    return p.returncode == 0 and json.loads(p.stdout)["kept"], p.stderr.decode().strip()


def main():
    env = fe.setup()
    app, _ = up.run(fe.RUST, env, 3)
    app.stop()
    con = sqlite3.connect(HOME / "pytts.db")
    with con:
        con.execute("UPDATE voices SET name = ? WHERE rowid = (SELECT min(rowid) FROM voices)", (NAME,))
    con.close()
    page, url = a_page()
    files = everywhere()
    con = sqlite3.connect(HOME / "pytts.db")
    # (one with a line no other recording has, to look for)
    mid, own, line = con.execute("SELECT m.id, m.path, s.text FROM media m JOIN results r ON r.media_id = m.id JOIN segments s ON s.media_id = m.id WHERE r.kind = 'ok' AND m.path LIKE '%.wav' "
                                 "AND NOT EXISTS (SELECT 1 FROM segments o WHERE o.media_id != m.id AND instr(o.text, s.text)) ORDER BY length(s.text) DESC, m.id LIMIT 1").fetchone()
    con.close()
    shutil.copy(HOME / "pytts.db", fe.WORK / "plain.db")
    con = sqlite3.connect(HOME / "ask.db")  # large enough to be stopped while it's locked
    with con:
        con.execute("CREATE TABLE padding(x BLOB)")
        con.executemany("INSERT INTO padding VALUES (?)", [(os.urandom(1 << 20),) for _ in range(150)])
    con.close()
    before = {p: up.note(p) for p in up.dbs() if "before-updates" not in p.parts}

    app = fe.App(env)
    app.start()
    fe.check(shown(app, url), "a file Fusion made is shown")
    app.api("PUT", "/api/clips/settings", {"on": True})
    d = state(app)["databases"]
    fe.check(d["missing"] == ["passphrase", "recovery", "backup"] and not d["on"], f"nothing is locked, and it says what comes first {d}")
    fe.check(d["key_beside"], "with no secret store in use, it says that the key lies beside the databases")
    status, r = app.api("POST", "/api/backups/passphrase", {"passphrase": "elevenchars"})
    fe.check(status == 400 and "12" in str(r), f"a short passphrase is refused ({r})")
    status, r = app.api("POST", "/api/encryption/databases", {"lock": True})
    fe.check(status == 400, f"locking is refused until then ({status} {r})")
    recovery = app.api("POST", "/api/backups/passphrase", {"passphrase": PASS})[1]["recovery_key"]
    fe.check(app.api("POST", "/api/encryption/recovery", {"recovery_key": "AAAA"})[0] == 400, "a wrong recovery key is refused")
    fe.check(app.api("POST", "/api/encryption/recovery", {"recovery_key": recovery})[0] == 200, "the right one is taken")
    place = fe.WORK / "drive"
    place.mkdir()
    if shutil.which("gpg"):
        gpg("--quick-generate-key", "Ada <ada@example.com>", "default", "default", "never")
        fe.check(app.api("POST", "/api/backups/gpg", {"key": gpg("--armor", "--export-secret-keys")})[0] == 400, "a private GPG key is refused")
        status, r = app.api("POST", "/api/backups/gpg", {"key": gpg("--armor", "--export")})
        fe.check(status == 200 and [k["who"] for k in r["key"]["gpg"]] == ["Ada <ada@example.com>"], f"a public one is added ({status})")
    status, r = app.api("POST", "/api/backups/places", {"name": "Drive", "target": str(place), "contents": ["catalogue", "settings"]})
    pid = app.api("GET", "/api/backups")[1]["destinations"][0]["id"]
    app.api("POST", f"/api/backups/places/{pid}/now", {})
    fe.until("a backup", lambda: app.api("GET", "/api/backups")[1]["destinations"][0], lambda p: p["last"], 60)
    app.api("POST", f"/api/backups/places/{pid}/check", {})
    fe.until("its check", lambda: state(app)["databases"]["missing"], lambda m: not m, 60)
    status, r = app.api("POST", "/api/encryption/databases", {"lock": True})
    fe.check(status == 200 and r["restarting"], f"then it restarts to lock them ({status} {r})")
    time.sleep(2)
    app.stop()

    if json.loads((HOME / "databases-asked.json").read_text())["want"] == "lock":
        p = subprocess.Popen([str(fe.RUST), "api", "--port", str(fe.free_port())], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        end = time.time() + 60
        while time.time() < end and p.poll() is None and not list(HOME.rglob("*.changing")):
            pass
        p.send_signal(signal.SIGKILL)
        p.wait()
        mixed = [x.name for x in up.dbs()]
        fe.check(bool(list(HOME.rglob("*.changing"))), f"killed while it locks one; readable then: {mixed}")

    app, bad = up.run(fe.RUST, env, 3)
    st = state(app)
    fe.check(st["databases"]["on"] and not st["databases"]["readable"] and st["databases"]["locked"] >= 5 and not st["databases"]["waiting"],
             f"the next start locks every database {json.dumps(st)[:400]}")
    fe.check(not bad, f"every list answers on the locked archive {bad}")
    fe.check(NAME in json.dumps(app.api("GET", "/api/voices")[1]), "the name is there for the person")
    fe.check(shown(app, url) and page.read_bytes() == PAGE, "so is the file from before, not locked yet")
    status, r = app.api("POST", "/api/encryption/forget-readable", {})
    fe.check(status == 200 and not r["readable_copies"]["count"], f"the readable copies are deleted ({status})")
    fe.until("the files locked", lambda: state(app)["files"], lambda f: f["state"] == "locked", 30)
    fe.check(page.read_bytes()[:8] == b"RCLONE\0\0" and shown(app, url), "then the file is locked, and shown as before")
    fe.check(not unlocked(files), f"and so is everything else Fusion made: {len(files)} kinds {unlocked(files)}")
    fe.check(package(app) == files["shared/Letters.zip"], "a package made to share is saved readable")
    reads = {p: NAME in json.dumps(app.api("GET", p)[1]) for p in ("/api/dictionary", "/api/feeds", "/api/data", "/api/labels/letters", "/api/mail/important")}
    fe.check(all(reads.values()), f"what Fusion keeps in files at its folder's top reads as before {reads}")
    fe.check((HOME / "tune/speech/base/model.txt").read_bytes() == b"a public model", "a model other programs work on isn't touched")
    taken_in(app)
    # one recording into the vault: it plays, nothing readable of it is left, and it's there after everything below
    own = Path(own)
    sound = own.read_bytes()
    # (its sound, away from the start, which other files may share, and not a silence, which is zeros)
    piece = next(p for p in (sound[at:at + 64] for at in range(len(sound) // 2, len(sound), 64)) if len(set(p)) > 30)
    job = vault(app, "in", f"m{mid}")
    fe.check(job.get("status") == "done" and not own.exists(), f"a recording goes into the vault ({job.get('error')})")
    fe.check(heard(app, mid) == (sound, sound[70000:71000]), "it plays there, whole and from the middle")
    fe.check(app.api("GET", f"/api/files/{mid}/peaks?n=100")[0] == 200, "and its waveform is drawn")
    fe.check([i["id"] for i in app.api("GET", "/api/encryption/vault")[1]["items"]] == [f"m{mid}"], "it's on the vault's list")
    if shutil.which("ffmpeg"):  # shared on purpose, it goes in as it sounds, and no copy stays behind
        app.api("POST", "/api/share/label", {"files": [f"m{mid}"], "level": "shareable"})
        status, r = app.api("POST", "/api/share/packages", {"level": "shareable", "title": "One of the vault's", "words": False})
        made = HOME / "shared" / r.get("name", "none")
        with zipfile.ZipFile(io.BytesIO(package(app, urllib.parse.quote(made.name)))) as z:
            inside = [z.read(n) for n in z.namelist() if n.startswith("files/")]
        fe.check(status == 200 and len(inside) == 1 and piece in inside[0], f"a package made to share holds it readable ({r})")
        fe.check(app.api("DELETE", f"/api/share/packages/{urllib.parse.quote(made.name)}")[0] == 200, "and is removed again")
    # its own passphrase: locked at once, and nothing in Fusion tells of it
    fe.check(lock_of(app, "passphrase", passphrase=VAULT, recovery_key="AAAA")[0] == 400, "the vault takes a passphrase only with the recovery key")
    status, r = lock_of(app, "passphrase", passphrase=VAULT, recovery_key=recovery)
    fe.check(status == 200 and r["lock"] == {"on": True, "open": False, "minutes": 10}, f"then it has one, and is locked ({status} {r})")
    fe.check(not silent(app, mid, line), f"locked, nothing tells of the recording {silent(app, mid, line)}")
    # an export can't have what's in it, and says so before and after
    fe.check(app.api("GET", "/api/everything")[1]["vault_locked"] == 1, "the export's page is told that the vault is locked")
    out = fe.WORK / "export"
    out.mkdir()
    _, r = app.api("POST", "/api/everything", {"to": str(out), "readable": True})
    fe.until("the export", lambda: app.api("GET", f"/api/jobs/{r['job']}")[1], lambda j: j["status"] != "running", 120)
    gone = (Path(r["folder"]) / "What's missing.csv").read_text()
    fe.check(sum("vault" in row for row in gone.splitlines()) == 1 and "The vault was locked" in gone, f"and what's missing has it, once ({gone!r})")
    shutil.rmtree(out)
    fe.check(lock_of(app, "open", secret="not the passphrase")[0] == 400, "a wrong passphrase doesn't open it")
    status, r = lock_of(app, "open", secret=VAULT)
    fe.check(status == 200 and [i["id"] for i in r["items"]] == [f"m{mid}"] and heard(app, mid)[0] == sound, f"the right one does, and it plays ({status})")
    fe.check(line in json.dumps(app.api("GET", f"/api/files/{mid}")[1]) or line in json.dumps(app.api("GET", f"/api/files/{mid}/lines")[1]), "with its words")
    time.sleep(2)
    app.stop()
    fe.check(not (HOME / "vault/open.key").exists(), "closing Fusion locks it")
    logs = [p.name for p in (HOME / "logs").rglob("*") if p.is_file() and p.read_bytes()[:8] != b"RCLONE\0\0"]
    fe.check(not logs, f"Fusion closed, its logs are locked too {logs}")
    fe.check(not holding(piece), f"nothing readable of it is left at home {holding(piece)}")
    fe.check(not up.dbs(), f"no readable database is left anywhere {up.dbs()}")
    fe.check(not holding(NAME.encode()), f"and no file holds the name {holding(NAME.encode())}")
    fe.check(not list(HOME.rglob("*.changing*")), "with nothing left over")

    code, said = fusion(env, "stats")
    fe.check(code == 0, f"the command line opens it too ({said.strip()[:120]})")
    short, long = f"{NAME} copied".encode(), f"{NAME} wrote a long letter. ".encode() * 4000  # (the long one is a file of its own)
    fe.check(copied(env, short)[0] and copied(env, long)[0], "what's copied while Fusion is closed goes into the locked history")
    fe.check(not holding(NAME.encode()), f"and lies nowhere readable {holding(NAME.encode())}")
    # one put there readable while Fusion was closed (out of a backup, or by a Fusion that was stopped)
    late = HOME / "datasets/letters/v2/train.jsonl"
    late.parent.mkdir(parents=True)
    late.write_bytes(files["datasets/letters/v1/train.jsonl"][:4000])
    os.utime(late, (time.time() - 9 * 86400,) * 2)
    replaced(env, place, recovery, mid, sound, files)
    key = HOME / "backup-key.json"
    lost = key.read_bytes()
    key.unlink()
    code, said = fusion(env, "stats")
    fe.check(code != 0 and "recovery key" in said, f"without its key nothing opens, and it says what to do ({said.strip()[:200]})")
    kept, said = copied(env, short + b" again")
    fe.check(not kept and "key" in said and not holding(NAME.encode()), f"nor does the clipboard history, and nothing copied is left readable ({said[:160]})")
    fe.check(typed(env, ["wrong wrong"], "encryption", "open")[0] != 0 and not key.exists(), "a wrong passphrase doesn't open it")
    code, said = typed(env, ["", recovery], "encryption", "open")
    fe.check(code == 0 and json.loads(key.read_text())["master"] == json.loads(lost)["master"], f"the recovery key does ({said.strip()[-90:]})")
    if shutil.which("gpg"):
        key.unlink()
        p = subprocess.run([str(fe.RUST), "encryption", "gpg"], env=env, capture_output=True, text=True, timeout=60)
        code, said = typed(env, ["", gpg("--decrypt", text=p.stdout).strip()], "encryption", "open")
        fe.check(code == 0 and json.loads(key.read_text())["master"] == json.loads(lost)["master"], f"and so does the GPG key ({said.strip()[-90:]})")

    app, bad = up.run(fe.RUST, env, 2)
    clips = app.api("GET", "/api/clips")[1]["items"]
    whole = []
    for c in clips:
        req = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/clips/{c['id']}/content", headers={"Authorization": f"Bearer {app.token}", "X-Fusion": "1"})
        with urllib.request.urlopen(req, timeout=30) as r:
            whole.append(r.read())
    fe.until("the late file locked", lambda: late.read_bytes()[:8], lambda b: b == b"RCLONE\0\0", 30)
    fe.check(not silent(app, mid, line), "the vault is still locked")
    fe.check(lock_of(app, "open", secret=recovery)[0] == 200 and heard(app, mid)[0] == sound, "the recovery key opens it too")
    os.kill(app.proc.pid, signal.SIGKILL)
    app.proc.wait()
    app, bad = up.run(fe.RUST, env, 2)
    fe.check(not silent(app, mid, line) and not (HOME / "vault/open.key").exists(), f"Fusion was killed while it was open: the next start locks it {silent(app, mid, line)}")
    fe.check(lock_of(app, "change", secret=VAULT, passphrase=VAULT + " again")[0] == 200 and lock_of(app, "open", secret=VAULT)[0] == 400, "it gets another passphrase")
    status, r = lock_of(app, "plain", secret=VAULT + " again")
    fe.check(status == 200 and not r["lock"]["on"] and heard(app, mid)[0] == sound, f"and loses it again ({status} {r})")
    fe.check(whole == [long, short], f"both are there, whole, when Fusion opens ({len(clips)})")
    status, _ = app.api("POST", "/api/encryption/databases", {"lock": False})
    fe.check(status == 200 and not bad, "going back is asked for")
    time.sleep(2)
    app.stop()
    app, bad = up.run(fe.RUST, env, 2)
    fe.until("the files readable", lambda: state(app)["files"], lambda f: f["state"] == "opened", 30)
    fe.check(page.read_bytes() == PAGE and shown(app, url), "going back, the file is readable again")
    # (copies made to play and show are thrown away when the vault locks: one may be of something in it)
    # (data.json lists the tables sent meanwhile)
    fe.check(holding(b"persimmon") and holding(b"Quince Harbour") and NAME in (HOME / "data.json").read_text(), "so is what came in while it was locked")
    other = [n for n, data in files.items() if n != "data.json" and not (n.startswith("cache/") and not (HOME / n).exists()) and (HOME / n).read_bytes() != data]
    fe.check(not other, f"and so is everything else, byte for byte {other}")
    fe.check(heard(app, mid)[0] == sound, "what's in the vault still plays")
    job = vault(app, "out", f"m{mid}")
    fe.check(job.get("status") == "done" and own.read_bytes() == sound, f"and comes out as it went in ({job.get('error')})")
    app.stop()
    fe.check(not (HOME / "databases-locked.json").exists() and len(up.dbs()) >= 5, f"every database is readable again ({len(up.dbs())})")
    gone = up.compare(before)
    fe.check(not gone, f"with every row that was there before {gone}")
    if (fe.WORK / "ring").is_dir():
        subprocess.run(["gpgconf", "--homedir", str(fe.WORK / "ring"), "--kill", "gpg-agent"], capture_output=True)
    if not os.environ.get("KEEP"):
        shutil.rmtree(fe.WORK, ignore_errors=True)
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed")
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
