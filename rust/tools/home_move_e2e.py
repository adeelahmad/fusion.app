"""Moving the folder Fusion lives in, a drive that isn't there, and the limit on all of it (ADR-188), with the real
program on an invented archive.

    RESTIC=<restic> python3 -I rust/tools/home_move_e2e.py [FUSION]

The folder is moved to another disk while Fusion runs and is written to; every file and row is compared. A backup made
before the move is gone on from after it (only what changed is sent) and restored whole; again from a locked archive. The
drive is taken away while Fusion runs and before it starts, and comes back under another name. A move is killed (SIGKILL)
at each stage and gone on with. Then back again, and the old folders deleted. The disks are small tmpfs mounts, so this
needs root on Linux. RESTIC, the real program built from source, also checks the backup; without it that's left out. Its
work is rust/app/target/home-move-e2e; KEEP=1 keeps it."""
import hashlib
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import threading
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402

fe.RUST = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else fe.ROOT / "rust/app/target/release/fusion"
fe.WORK = WORK = fe.ROOT / "rust/app/target/home-move-e2e"
HOME = WORK / "home"
DISK = WORK / "disk"  # the drive's own mount; what the program sees is DRIVE, which can be taken away and come back
DRIVE, RENAMED = Path("/mnt/fusion-e2e-home"), Path("/mnt/fusion-e2e-home 1")
RESTIC = os.environ.get("RESTIC")
check = fe.check
# what a running Fusion writes by itself, so it's never the same twice
OWN = ("logs/", "monitor.db", "running.json", "state.json", "cache/", "backup.db", "place.json", "moving.json", "old-homes.json",
       "moved-to.json", ".moving.jsonl", "web.token", "before-updates/", "usage", "databases-", "sync")


def digest(p):
    h = hashlib.sha256()
    with open(p, "rb") as f:
        while b := f.read(1 << 20):
            h.update(b)
    return h.hexdigest()


def files(home):
    root = Path(os.path.realpath(home))
    out = {}
    for p in root.rglob("*"):
        rel = str(p.relative_to(root))
        if p.is_file() and not p.is_symlink() and not rel.startswith(OWN) and ".db" not in p.name and not p.name.endswith((".lock", ".pid", ".sock", ".tmp")):
            # (a locked file is never the same twice: its length here, its contents once it's readable again)
            out[rel] = f"locked, {p.stat().st_size}" if p.read_bytes()[:8] == b"RCLONE\0\0" else digest(p)
    return out


def rows(home):
    con = sqlite3.connect(home / "pytts.db", timeout=30)
    try:
        return {t: con.execute(f"SELECT COUNT(*) FROM {t}").fetchone()[0] for t in ("media", "segments", "voices", "e2e_busy")}, \
            con.execute("PRAGMA integrity_check").fetchone()[0]
    finally:
        con.close()


def mount(*words):
    return subprocess.run(["mount", *map(str, words)], capture_output=True).returncode == 0


def plug(at=DRIVE):
    at.mkdir(parents=True, exist_ok=True)
    if not mount("--bind", DISK, at):
        raise SystemExit(f"{at} can't be mounted: this needs root on Linux")


def unplug(at=DRIVE):
    subprocess.run(["umount", "-l", str(at)], capture_output=True)
    if at.is_dir():
        at.rmdir()  # (a mount folder goes with its drive, as on a Mac)


class Serve(fe.App):
    """`fusion serve`, as the app and the service run it: it starts its API again when that asks for it."""
    def __init__(self, env):
        super().__init__(env)
        self.web = fe.free_port()

    def start(self, wait=True):
        self.proc = subprocess.Popen([str(fe.RUST), "serve", "--port", str(self.web), "--api-port", str(self.port)], env=self.env, cwd=str(WORK),
                                     stdout=open(WORK / "app.log", "a"), stderr=subprocess.STDOUT, start_new_session=True)
        if wait:
            self.up()

    def up(self, seconds=90):
        def look():
            tok = HOME / "web.token"
            self.token = tok.read_text().strip() if tok.is_file() else ""
            return self.api("GET", "/api/info")[0]
        fe.until("Fusion", look, lambda s: s == 200, seconds)

    def api(self, method, path, body=None):
        try:
            return super().api(method, path, body)
        except (OSError, ConnectionError) as e:
            return 0, {"error": str(e)}

    def kill(self):
        os.killpg(self.proc.pid, signal.SIGKILL)
        self.proc.wait()

    def stop(self):
        super().stop()
        try:
            os.killpg(self.proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


class Writing:
    """The catalogue written to ten times a second, by name each time, as it is while Fusion works."""
    def __enter__(self):
        self.stop, self.n = threading.Event(), 0

        def go():
            while not self.stop.wait(0.1):
                # (Fusion's own programs look at this too: `home_place::gate`)
                if (WORK / "home.move-lock").exists() or (HOME / "place.json").exists() and not (HOME / "pytts.db").exists():
                    continue
                try:
                    con = sqlite3.connect(f"file:{HOME / 'pytts.db'}?mode=rw", uri=True, timeout=30)
                    with con:
                        con.execute("CREATE TABLE IF NOT EXISTS e2e_busy(n)")
                        con.execute("INSERT INTO e2e_busy VALUES (?)", (self.n,))
                    con.close()
                    self.n += 1
                except sqlite3.Error:
                    pass
        self.t = threading.Thread(target=go)
        self.t.start()
        return self

    def __exit__(self, *_):
        self.stop.set()
        self.t.join()


def fusion(*words, stdin=None):
    p = subprocess.run([str(fe.RUST), *map(str, words)], env=ENV, capture_output=True, text=True, timeout=300, input=stdin)
    return p.returncode, (p.stdout + p.stderr).strip()


def job(app, answer, seconds=300):
    status, body = answer
    if status != 202:
        return {"status": "not started", "error": body}
    return fe.until("a job", lambda: app.api("GET", f"/api/jobs/{body['job']}")[1],
                    lambda j: j.get("status") not in (None, "running", "queued", "pending"), seconds)


def backed_up(app, did, say):
    j = job(app, app.api("POST", f"/api/backups/places/{did}/now", {}))
    r = j.get("result") or {}
    check(j.get("status") == "done", f"{say}: {r.get('sent', 0) / 1e6:.2f} MB sent of {r.get('bytes', 0) / 1e6:.1f} ({j.get('error')})")
    return r


def home_of(app):
    return app.api("GET", "/api/home")[1]


def moved(app, to, seconds=180):
    """The move asked for and waited for, through its restart."""
    status, d = app.api("POST", "/api/home/move", {"folder": str(to)})
    check(status == 200, f"a move is asked for ({status} {d.get('error', '')})")
    d = fe.until("the move", lambda: home_of(app), lambda d: d.get("folder") == str(to) and not d.get("moving"), seconds)
    app.up()
    return d


def invent():
    for i in range(40):
        p = HOME / "made" / f"{i:02}" / f"thing {i}.bin"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(os.urandom(2 << 20))
    (HOME / "made" / "name with é.txt").write_text("An invented letter.\n")
    os.symlink("00", HOME / "made" / "first")
    os.chmod(HOME / "node.key", 0o600)


def limits(app):
    status, d = app.api("GET", "/api/storage/local")
    t = d["total"]
    check(status == 200 and t["used"] > 80 << 20 and {"made", "databases"} <= {g["name"] for g in t["groups"]},
          f"what Fusion uses: {t['used'] / 1e6:.0f} MB, {[g['name'] for g in t['groups']]}")
    app.api("PUT", "/api/storage/local", {"total_gb": 0.05})
    before = files(HOME)
    status2, d2 = app.api("POST", "/api/storage/local/free")
    check(status2 == 507 and "nothing of yours was deleted" in d2["error"].replace("  ", " "), f"at its limit it says so: {d2['error'][:260]!r}")
    gone = [k for k in before if k not in files(HOME) and k != "storage.json"]
    check(not gone, f"and deletes nothing of the person's {gone[:3]}")
    app.api("PUT", "/api/storage/local", {"total_gb": 0})
    check(app.api("POST", "/api/storage/local/free")[0] == 200, "with the limit raised it goes on")


def refused(app):
    inside, full = HOME / "made" / "x", WORK / "has things"
    full.mkdir()
    (full / "mine.txt").write_text("mine")
    status, d = app.api("POST", "/api/home/check", {"folder": str(inside)})
    check(status == 400 and "inside" in d.get("error", ""), f"it can't go inside itself: {d.get('error')!r}")
    status, d = app.api("POST", "/api/home/check", {"folder": str(full)})
    check(status == 200 and d["to"] == str(full / "Fusion") and [p.name for p in full.iterdir()] == ["mine.txt"], "beside other things it gets a folder of its own")
    small = WORK / "small"
    small.mkdir()
    if mount("-t", "tmpfs", "-o", "size=20m", "tmpfs", small):
        status, d = app.api("POST", "/api/home/check", {"folder": str(small / "Fusion")})
        check(status == 400 and not any(small.iterdir()), f"nor where it doesn't fit: {d.get('error')!r}")
        subprocess.run(["umount", str(small)], check=False)


def while_it_runs(app):
    to = DRIVE / "Fusion"
    before = files(HOME)
    status, d = app.api("POST", "/api/home/check", {"folder": str(to)})
    check(status == 200 and not d["rename"] and not to.exists(), f"looked at first: {d.get('bytes', 0) / 1e6:.0f} MB to copy, nothing made")
    with Writing() as w:
        time.sleep(1)
        t = time.time()
        d = moved(app, to)
        time.sleep(1)
    n, whole = rows(HOME)
    check(HOME.is_symlink() and d["moved"] and d["address"] == str(HOME), f"moved in {time.time() - t:.0f} s; its address still leads there")
    now = files(HOME)
    changed = [k for k in before if now.get(k) != before[k]]
    check(not changed, f"all {len(before)} files are as they were {changed[:5]}")
    check(whole == "ok" and n["e2e_busy"] == w.n, f"and nothing written meanwhile is lost: {n['e2e_busy']} of {w.n} rows, {whole}")
    check(os.readlink(HOME / "made/first") == "00" and (HOME / "node.key").stat().st_mode & 0o777 == 0o600, "links and permissions too")
    check(len(d["old"]) == 1 and Path(d["old"][0]["path"], "made/00/thing 0.bin").is_file(), f"the old folder is kept: {d['old']}")
    return d["old"][0]["path"]


def taken_away(app):
    unplug()
    d = fe.until("Fusion to see it", lambda: app.api("GET", "/api/home")[1], lambda d: d.get("home") == "missing", 60)
    check("isn't there" in d["error"], f"the drive is pulled out while it runs: {d['error'][:150]!r}")
    status, page = fe.http("GET", f"http://127.0.0.1:{app.web}/", None, {})
    print(f"     the web app answers {status}")
    check(HOME.is_symlink() and not HOME.exists() and not DRIVE.exists(), "no new folder is made in its place")
    plug()
    app.up()
    check(home_of(app).get("folder") == str(DRIVE / "Fusion"), "it goes on by itself when the drive is back")
    app.stop()
    unplug()
    code, said = fusion("stats")
    check(code == 1 and "isn't there" in said and not HOME.exists(), f"a command without the drive stops: {said[:120]!r}")
    app.start(wait=False)
    d = fe.until("it to wait", lambda: app.api("GET", "/api/home")[1] if app.port else {}, lambda d: True, 5)
    status, text = fe.until("its page", lambda: fe.http("GET", f"http://127.0.0.1:{app.web}/", None, {}) if open_port(app.web) else (0, ""), lambda r: r[0] == 503, 30)
    check("waiting for its drive" in text, "started without the drive, its page says what it's waiting for")
    plug(RENAMED)
    app.up()
    d = home_of(app)
    check(d.get("folder") == str(RENAMED / "Fusion"), f"the drive came back under another name and is found: {d.get('folder')}")
    app.stop()
    unplug(RENAMED)
    plug()
    app.start()
    check(home_of(app).get("folder") == str(DRIVE / "Fusion"), "and under its own again")


def open_port(port):
    import socket
    with socket.socket() as s:
        s.settimeout(0.3)
        return s.connect_ex(("127.0.0.1", port)) == 0


def killed(app):
    """Killed (SIGKILL) again and again, at a time further on each time, and gone on with: it's always whole somewhere."""
    app.stop()
    want, (n, _) = files(HOME), rows(HOME)
    to, at, times, ended = HOME, 0.02, 0, False
    for turn in range(60):
        words = ["home", "back"] if turn == 0 else ["home", "go-on"]
        if turn and not (HOME / "moving.json").exists():
            words = ["home", "back"]
        p = subprocess.Popen([str(fe.RUST), *words], env=ENV, stdout=subprocess.DEVNULL, stderr=open(WORK / "app.log", "a"), start_new_session=True)
        try:
            p.wait(at)
            pass
        except subprocess.TimeoutExpired:
            os.killpg(p.pid, signal.SIGKILL)
            p.wait()
            times += 1
        ended = not HOME.is_symlink() and not (HOME / "moving.json").exists()
        if ended:
            break
        at *= 1.12
    code, said = fusion("home")
    now = files(HOME)
    lost = [k for k in want if now.get(k) != want[k]]
    check(ended and code == 0 and not HOME.is_symlink() and to.is_dir(), f"moved back though it was killed {times} times ({said[:200]!r})")
    check(not lost and rows(HOME)[0] == n and rows(HOME)[1] == "ok", f"and every file and row is there {lost[:5]}")


def restored(app, target, key, say):
    out = WORK / "restored"
    shutil.rmtree(out, ignore_errors=True)
    j = job(app, app.api("POST", "/api/backups/restore", {"target": target, "what": ["recordings"], "to": str(out)}))
    media = [Path(p) for p, in sqlite3.connect(HOME / "pytts.db").execute("SELECT path FROM media")] if key is None else MEDIA
    here = [p for p in media if p.is_file()]
    same = sum(digest(p) == digest(out / p.relative_to("/")) for p in here if (out / p.relative_to("/")).is_file())
    check(j.get("status") == "done" and same == len(here) > 0, f"{say}: {same} of {len(here)} recordings come back as they were ({j.get('error')})")
    shutil.rmtree(out, ignore_errors=True)


def whole_restore(target, key, want, n, say, plain=None):
    """An empty computer with only the backup and the recovery key."""
    aside = WORK / "aside"
    if HOME.is_symlink():
        HOME.unlink()
        shutil.move(WORK / "home.place.json", WORK / "place-aside")
    else:
        shutil.move(HOME, aside)
    HOME.mkdir()
    app = fe.App(ENV)
    app.start()
    m = app.api("POST", "/api/backups/browse", {"target": target})[1]
    who = m["machines"][0]["machine"]
    j = job(app, app.api("POST", "/api/backups/restore", {"target": target, "machine": who, "recovery_key": key, "what": ["catalogue", "settings"]}))
    app.stop()
    app.start()
    status, info = app.api("GET", "/api/info")
    now = files(HOME)
    left = ("place.json",)
    lost = [k for k in want if now.get(k) != want[k] and k not in left and not k.startswith(("storage.json", "backup-key.json", "phones", "running"))]
    check(j.get("status") == "done" and status == 200 and not lost, f"{say}: an empty computer gets everything back ({len(want)} files, {lost[:5]}, {j.get('error')})")
    check(not HOME.is_symlink() and not (HOME / "place.json").exists(), "and it lives in its own place there, not on the old computer's drive")
    if plain:
        app.api("POST", "/api/encryption/databases", {"lock": False})
        time.sleep(1)
        app.stop()  # (done at the next start)
        app.start()
        fe.until("everything readable again", lambda: [k for k, v in files(HOME).items() if k.startswith("made/") and v.startswith("locked")], lambda l: not l, 90)
        now = files(HOME)
        lost = [k for k in plain if now.get(k) != plain[k]]
        check(plain and not lost, f"{say}: made readable again, all {len(plain)} are as they were {lost[:5]}")
    app.stop()
    shutil.rmtree(HOME)
    if aside.exists():
        shutil.move(aside, HOME)
    else:
        shutil.move(WORK / "place-aside", WORK / "home.place.json")
        HOME.symlink_to(DRIVE / "Fusion")


def locked(app, did):
    """The archive locked (ADR-150), as the person does it in Settings."""
    recovery = app.api("POST", "/api/backups/passphrase", {"passphrase": "an invented passphrase"})[1].get("recovery_key") or KEY
    status, r = app.api("POST", "/api/encryption/recovery", {"recovery_key": recovery})
    check(status == 200, f"the recovery key is kept ({status} {r.get('error')})")
    app.api("POST", f"/api/backups/places/{did}/check", {})
    fe.until("the backup's check", lambda: app.api("GET", "/api/encryption")[1].get("databases", {}).get("missing"), lambda m: m == [], 60)
    status, r = app.api("POST", "/api/encryption/databases", {"lock": True})
    check(status == 200, f"locking is asked for ({status} {r.get('error')})")
    fe.until("the databases locked", lambda: app.api("GET", "/api/encryption")[1].get("databases", {}), lambda d: d.get("on") and not d.get("waiting"), 90)
    app.up()
    app.api("POST", "/api/encryption/forget-readable", {})
    fe.until("the files locked", lambda: app.api("GET", "/api/encryption")[1].get("files", {}), lambda f: f.get("state") == "locked", 60)
    return recovery


def checked_by_restic(target, key):
    if not RESTIC:
        print("LEFT OUT: restic itself (RESTIC isn't set)")
        return
    repo = next(Path(target).glob("*/repository"))
    env = dict(os.environ, RESTIC_PASSWORD=key, RESTIC_CACHE_DIR=str(WORK / "restic-cache"))
    p = subprocess.run([RESTIC, "-r", str(repo), "check", "--read-data"], env=env, capture_output=True, text=True)
    check(p.returncode == 0, f"restic itself finds no errors ({p.stdout.strip()[-60:]!r})")
    p = subprocess.run([RESTIC, "-r", str(repo), "snapshots", "--json"], env=env, capture_output=True, text=True)
    snaps = json.loads(p.stdout)
    check(all(s.get("parent") for s in snaps[1:]), f"each of the {len(snaps)} backups goes on from the one before")


def main():
    global ENV, MEDIA, KEY
    for d in (DRIVE, RENAMED):
        unplug(d)
    subprocess.run(["umount", "-l", str(DISK)], capture_output=True)
    ENV = fe.setup()
    invent()
    MEDIA = sorted((WORK / "media").iterdir())
    DISK.mkdir()
    if not mount("-t", "tmpfs", "-o", "size=1500m", "tmpfs", DISK):
        raise SystemExit("a small disk can't be mounted: this needs root on Linux")
    plug()
    app = Serve(ENV)
    try:
        app.start()
        limits(app)
        refused(app)
        target = str(WORK / "backups")
        status, r = app.api("POST", "/api/backups/places", {"target": target, "name": "backups", "schedule": {"kind": "manual"}})
        key, did = r["recovery_key"], r["place"]["id"]
        first = backed_up(app, did, "backed up before the move")
        old = while_it_runs(app)
        after = backed_up(app, did, "and after it")
        check(after["sent"] < first["sent"] / 10, f"which goes on from the one before: {after['sent'] / 1e6:.2f} MB sent, not {first['sent'] / 1e6:.1f}")
        restored(app, target, key, "restored after the move")
        taken_away(app)
        app.stop()
        want, n = files(HOME), rows(HOME)[0]
        whole_restore(target, key, {k: v for k, v in want.items()}, n, "restored whole after the move")
        checked_by_restic(target, key)
        app.start()
        status, d = app.api("POST", "/api/home/forget-old", {"path": str(WORK / "media")})
        check(status == 400 and (WORK / "media").is_dir(), f"only a folder a move left can be deleted ({d.get('error')!r})")
        status, d = app.api("POST", "/api/home/forget-old", {"path": old})
        check(status == 200 and not Path(old).exists() and not d["old"], "the old folder goes when it's told to")
        killed(app)
        app.start()
        d = home_of(app)
        check(not d["moved"], f"at home again: {d['folder']}")
        j = WORK / "beside"
        status, r = app.api("POST", "/api/home/check", {"folder": str(DRIVE / "Fusion")})
        check(status == 400 and "old Fusion folder" in r["error"], f"it can't go into an old folder: {r.get('error')!r}")
        check(app.api("POST", "/api/home/forget-old", {"path": d["old"][0]["path"]})[0] == 200, "which is deleted first")
        d = moved(app, j)
        check(j.is_dir() and not d["old"] and files(HOME), "on the same disk it's only renamed: nothing copied, no old folder")
        last = backed_up(app, did, "a backup after all that")
        check(last["sent"] < first["sent"] / 10, "still sends only what changed")
        KEY = key
        plain = {k: v for k, v in files(HOME).items() if k.startswith("made/")}
        key = locked(app, did)
        was = backed_up(app, did, "backed up locked")
        moved(app, DRIVE / "Fusion")
        check(not (HOME / "pytts.db").read_bytes().startswith(b"SQLite format 3"), "a locked archive moves, and stays locked")
        after = backed_up(app, did, "and after the move")
        check(after["sent"] < max(first["sent"] / 10, 1 << 20), f"it sends only what changed: {after['sent'] / 1e6:.2f} MB, {was['sent'] / 1e6:.2f} before it")
        restored(app, target, key, "restored from a locked archive")
        app.stop()
        whole_restore(target, key, files(HOME), None, "restored whole from a locked archive", plain)
        checked_by_restic(target, key)
    finally:
        try:
            app.stop()
        except (OSError, AttributeError):
            pass
        for d in (DRIVE, RENAMED, DISK):
            subprocess.run(["umount", "-l", str(d)], capture_output=True)
        for d in (DRIVE, RENAMED):
            if d.is_dir() and not any(d.iterdir()):
                d.rmdir()
    if not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    print(f"{len(fe.PASSED)} passed, {len(fe.FAILS)} failed")
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
