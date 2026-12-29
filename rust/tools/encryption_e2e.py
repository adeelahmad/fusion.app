"""Locking an archive's databases and going back (ADR-150), with the real program on an invented archive.

    python3 -I rust/tools/encryption_e2e.py

The fixture's archive, with a name nobody else has in it, is used, backed up to a folder, checked and locked through the
web app's routes; the program is killed while it locks, and started again. Then every file under the home is looked
through for the name and for readable databases, the program is used on the locked archive, its key is lost and found
again, and everything is made readable. Where gpg is installed, a key of its own opens all of that too. A file Fusion made from a resource
is looked at along the way, and a recording goes into the vault and out. Every row that was there before is compared with what's
there after. Its work is rust/app/target/encryption-e2e; KEEP=1 keeps it."""
import hashlib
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
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.argv[1:] = ["-", "-"]  # (upgrade_e2e reads two programs from the command line)
import flows_e2e as fe  # noqa: E402
import upgrade_e2e as up  # noqa: E402  (its notes of a database, its list of reads)

fe.WORK = fe.ROOT / "rust/app/target/encryption-e2e"
up.HOME = HOME = fe.WORK / "home"
up.WHEN = up.WHEN | {("media", "extra_at")}  # (when the program last looked for a file's own fields: rust/reads/src/metadata.rs)
NAME = "Zoharin Quillfeather"
PASS = "correct horse battery"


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


def replaced(env, place, recovery, mid, sound):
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
        fe.check(heard(app, mid)[0] == sound, "and what's in the vault plays")
        fe.check(state(app)["databases"]["on"], f"locked as it was {state(app)['databases']}")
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
    con = sqlite3.connect(HOME / "pytts.db")
    mid, own = con.execute("SELECT m.id, m.path FROM media m JOIN results r ON r.media_id = m.id WHERE r.kind = 'ok' AND m.path LIKE '%.wav' LIMIT 1").fetchone()
    con.close()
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
    # one recording into the vault: it plays, nothing readable of it is left, and it's there after everything below
    own = Path(own)
    sound = own.read_bytes()
    # (its sound, away from the start, which other files may share)
    piece = sound[len(sound) // 2:][:64]
    job = vault(app, "in", f"m{mid}")
    fe.check(job.get("status") == "done" and not own.exists(), f"a recording goes into the vault ({job.get('error')})")
    fe.check(heard(app, mid) == (sound, sound[70000:71000]), "it plays there, whole and from the middle")
    fe.check(app.api("GET", f"/api/files/{mid}/peaks?n=100")[0] == 200, "and its waveform is drawn")
    fe.check([i["id"] for i in app.api("GET", "/api/encryption/vault")[1]["items"]] == [f"m{mid}"], "it's on the vault's list")
    if shutil.which("ffmpeg"):  # shared on purpose, it goes in as it sounds, and no copy stays behind
        app.api("POST", "/api/share/label", {"files": [f"m{mid}"], "level": "shareable"})
        status, r = app.api("POST", "/api/share/packages", {"level": "shareable", "title": "One of the vault's", "words": False})
        made = HOME / "shared" / r.get("name", "none")
        with zipfile.ZipFile(made) as z:
            inside = [z.read(n) for n in z.namelist() if n.startswith("files/")]
        fe.check(status == 200 and len(inside) == 1 and piece in inside[0], f"a package made to share holds it readable ({r})")
        fe.check(app.api("DELETE", f"/api/share/packages/{urllib.parse.quote(made.name)}")[0] == 200, "and is removed again")
    time.sleep(2)
    app.stop()
    fe.check(not holding(piece), f"nothing readable of it is left at home {holding(piece)}")
    fe.check(not up.dbs(), f"no readable database is left anywhere {up.dbs()}")
    fe.check(not holding(NAME.encode()), f"and no file holds the name {holding(NAME.encode())}")
    fe.check(not list(HOME.rglob("*.changing*")), "with nothing left over")

    code, said = fusion(env, "stats")
    fe.check(code == 0, f"the command line opens it too ({said.strip()[:120]})")
    short, long = f"{NAME} copied".encode(), f"{NAME} wrote a long letter. ".encode() * 4000  # (the long one is a file of its own)
    fe.check(copied(env, short)[0] and copied(env, long)[0], "what's copied while Fusion is closed goes into the locked history")
    fe.check(not holding(NAME.encode()), f"and lies nowhere readable {holding(NAME.encode())}")
    replaced(env, place, recovery, mid, sound)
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
    fe.check(whole == [long, short], f"both are there, whole, when Fusion opens ({len(clips)})")
    status, _ = app.api("POST", "/api/encryption/databases", {"lock": False})
    fe.check(status == 200 and not bad, "going back is asked for")
    time.sleep(2)
    app.stop()
    app, bad = up.run(fe.RUST, env, 2)
    fe.until("the files readable", lambda: state(app)["files"], lambda f: f["state"] == "opened", 30)
    fe.check(page.read_bytes() == PAGE and shown(app, url), "going back, the file is readable again")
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
