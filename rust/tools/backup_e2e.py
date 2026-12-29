"""Backups (ADR-164), with the real program on an invented archive.

    RESTIC=<restic> RCLONE=<rclone> python3 -I rust/tools/backup_e2e.py [FUSION]

One press on a place starts them and shows the recovery key; restic itself checks and restores what Fusion made, with
the recovery key alone; a backup killed halfway goes on; a full disk, a damaged file and a dropped connection are said
and got over; the catalogue is written to all the while; and an empty computer with only the drive and the recovery key
gets everything back and starts. RESTIC and RCLONE are the real programs (built from source): the parts that need one
are left out, and say so, without it. The disks are small tmpfs mounts, so those parts need root on Linux. Its work is
rust/app/target/backup-e2e; KEEP=1 keeps it."""
import hashlib
import json
import os
import random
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
fe.WORK = WORK = fe.ROOT / "rust/app/target/backup-e2e"
HOME, MEDIA = WORK / "home", WORK / "media"
DRIVE = Path("/mnt/fusion-e2e-drive")
RESTIC, RCLONE = os.environ.get("RESTIC"), os.environ.get("RCLONE")
check = fe.check


def digest(p):
    return hashlib.sha256(Path(p).read_bytes()).hexdigest()


def invent(files, size, seed):
    """Recordings in the catalogue with contents of their own."""
    r = random.Random(seed)
    out = []
    con = sqlite3.connect(HOME / "pytts.db", timeout=30)
    with con:
        for i in range(files):
            p = MEDIA / f"s{seed}" / f"rec {i:03}.wav"
            p.parent.mkdir(parents=True, exist_ok=True)
            p.write_bytes(r.randbytes(size))
            st = p.stat()
            con.execute("INSERT INTO media(path, name, ext, dir, size, mtime_ns, duration, has_video) VALUES (?, ?, 'wav', ?, ?, ?, 1, 0)",
                        (str(p), p.name, str(p.parent), st.st_size, st.st_mtime_ns))
            out.append(p)
    con.close()
    return out


def job(app, answer, seconds=300):
    status, body = answer
    if status != 202:
        return {"status": "not started", "error": body}
    return fe.until("a job", lambda: app.api("GET", f"/api/jobs/{body['job']}")[1],
                    lambda j: j.get("status") not in ("running", "queued", "pending"), seconds)


def place(app, i=0):
    d = app.api("GET", "/api/backups")[1]
    return dict(d["destinations"][i], running=d["running"])


def back_up(app, did):
    return job(app, app.api("POST", f"/api/backups/places/{did}/now", {}))


def tmpfs(at, size):
    at.mkdir(parents=True, exist_ok=True)
    return subprocess.run(["mount", "-t", "tmpfs", "-o", f"size={size}", "tmpfs", str(at)], capture_output=True).returncode == 0


def umount(at):
    subprocess.run(["umount", "-l", str(at)], capture_output=True)


class Writing:
    """The catalogue written to ten times a second, as it is while Fusion works."""
    def __enter__(self):
        self.stop = threading.Event()

        def go():
            con = sqlite3.connect(HOME / "pytts.db", timeout=30)
            con.execute("CREATE TABLE IF NOT EXISTS e2e_busy(n)")
            n = 0
            while not self.stop.wait(0.1):
                with con:
                    con.execute("INSERT INTO e2e_busy VALUES (?)", (n,))
                n += 1
            con.close()
        self.t = threading.Thread(target=go)
        self.t.start()

    def __exit__(self, *_):
        self.stop.set()
        self.t.join()


def restic(repo, password, *words, **kw):
    env = dict(os.environ, RESTIC_PASSWORD=password, RESTIC_CACHE_DIR=str(WORK / "restic-cache"))
    p = subprocess.run([RESTIC, "-r", str(repo), *words], env=env, capture_output=True, text=True, **kw)
    return p.returncode, p.stdout + p.stderr


def first_part(app, recs):
    """A drive plugged in, one press."""
    mounted = tmpfs(DRIVE, 600 << 20) if os.geteuid() == 0 else False
    if mounted:
        status, d = app.api("GET", "/api/backups/suggested")
        mine = [p for p in d.get("places", []) if p["target"].startswith(str(DRIVE))]
        # (its 600 MB is less than Fusion wants free on a drive)
        check(status == 200 and not mine, "a drive with next to no room isn't suggested")
        umount(DRIVE)
        tmpfs(DRIVE, 6 << 30)
        status, d = app.api("GET", "/api/backups/suggested")
        mine = [p for p in d.get("places", []) if p["target"].startswith(str(DRIVE))]
        check(status == 200 and len(mine) == 1 and mine[0]["fits"] is True, f"a drive plugged in is suggested ({d.get('places')})")
        given = {k: mine[0][k] for k in ("target", "name", "contents")}
    else:
        print("LEFT OUT: a drive plugged in (a small disk can't be mounted here)")
        given = {"target": str(WORK / "drive"), "name": "drive"}
    status, r = app.api("POST", "/api/backups/places", given)
    key = r.get("recovery_key") or ""
    check(status == 201 and len(key) == 39 and r["status"]["key"]["kept"] is False, f"one press adds it and shows a recovery key ({status})")
    did = r["place"]["id"]
    with Writing():
        t = time.time()
        j = back_up(app, did)
        res = j.get("result") or {}
        check(j.get("status") == "done" and res["counts"]["recordings"] >= len(recs), f"backed up while the catalogue is written to: {res.get('bytes', 0) / 1e6:.0f} MB, {res.get('files')} files, {time.time() - t:.1f} s ({j.get('error')})")
        j = back_up(app, did)
        r2 = j.get("result") or {}
        check(j.get("status") == "done" and r2["sent"] < res["sent"] / 20, f"the next sends only what changed: {r2.get('sent', 0) / 1e6:.2f} MB, {r2.get('seconds')} s")
    p = place(app)
    check(p["state"] == "good" and p["last"], f"and it says so: {p['state']}, {p['say']!r}")
    app.api("POST", "/api/backups/recovery", {"kept": True})
    check(app.api("GET", "/api/backups")[1]["key"]["kept"] is True, "the recovery key is noted as kept")
    return given["target"], did, key


def restic_part(target, key, recs):
    if not RESTIC:
        print("LEFT OUT: restic itself (RESTIC isn't set)")
        return
    repo = next(Path(target).glob("*/repository"))
    code, said = restic(repo, key, "check", "--read-data")
    check(code == 0 and "no errors were found" in said, f"restic itself opens it with the recovery key and finds no errors ({said.strip()[-120:]})")
    out = WORK / "by-restic"
    code, said = restic(repo, key, "restore", "latest", "--target", str(out))
    same = sum(digest(p) == digest(out / p.relative_to("/")) for p in recs if (out / p.relative_to("/")).is_file())
    check(code == 0 and same == len(recs), f"and puts {same} of {len(recs)} recordings back as they were")
    pw = subprocess.run([str(fe.RUST), "backup", "password"], env=ENV, capture_output=True, text=True).stdout.strip()
    code, said = restic(repo, pw, "snapshots")
    check(code == 0 and "fusion" in said, f"`fusion backup password` opens it in restic too ({said.strip()[-100:]})")
    shutil.rmtree(out, ignore_errors=True)


def killed_part(app, target, did):
    """Killed (SIGKILL) while it sends, then it goes on."""
    more = invent(60, 8 << 20, 2)
    repo = next(Path(target).glob("*/repository"))
    size = lambda: sum(f.stat().st_size for f in repo.rglob("*") if f.is_file())  # noqa: E731
    before = size()
    last = place(app)["last"]["name"]
    app.api("POST", f"/api/backups/places/{did}/now", {})
    fe.until("some of it sent", size, lambda n: n > before + (100 << 20), 60)
    app.proc.send_signal(signal.SIGKILL)
    app.proc.wait()
    left = size() - before
    app.start()
    p = fe.until("the next backup", lambda: place(app), lambda p: not p["running"] and p["last"]["name"] != last, 120)
    sent = p["last"]["sent"]
    total = sum(p.stat().st_size for p in more)
    check(p["state"] == "good" and p["last"]["name"] != last, f"killed with {left / 1e6:.0f} MB sent, it goes on by itself once Fusion is open again, and finishes ({p['say']!r})")
    print(f"     sent again after it: {sent / 1e6:.0f} of {total / 1e6:.0f} MB")
    if RESTIC:
        code, said = restic(repo, KEY, "check", "--read-data")
        check(code == 0, f"restic finds no errors after the kill ({said.strip()[-120:]})")
    return more


def paused_part(app, did):
    """A backup asked for by hand while Fusion is paused runs to its end, and the pause stays."""
    was = place(app)["last"]["name"]
    app.api("POST", "/api/pause", {"mode": "now"})
    fe.until("the pause", lambda: app.api("GET", "/api/pause")[1]["here"], lambda h: h["paused"].get("paused"), 60)
    more = invent(4, 5 << 20, 7)
    j = back_up(app, did)
    p, res = place(app), j.get("result") or {}
    check(j.get("status") == "done" and p["last"]["name"] != was and res["counts"]["recordings"] >= len(more),
          f"asked for by hand during the pause, it finishes: {res.get('sent', 0) / 1e6:.0f} MB sent, {res.get('seconds')} s ({j.get('error')})")
    check(app.api("GET", "/api/pause")[1]["here"]["paused"].get("paused"), "and Fusion is still paused after it")
    app.api("POST", "/api/pause/resume", {})
    return more


def damage_part(app, target, did):
    repo = next(Path(target).glob("*/repository"))
    # (of the last backup's: the killed one left some that nothing uses)
    began = place(app)["last"]["began"]
    packs = sorted((f for f in (repo / "data").rglob("*") if f.is_file() and f.stat().st_mtime > began), key=lambda f: -f.stat().st_size)
    raw = bytearray(packs[0].read_bytes())
    raw[len(raw) // 2] ^= 255
    packs[0].chmod(0o600)
    packs[0].write_bytes(raw)
    packs[1].unlink()
    j = job(app, app.api("POST", f"/api/backups/places/{did}/check", {"full": True}))
    p = place(app)
    check(j.get("status") != "done" and p["state"] == "waiting" and p["verify"]["ok"] is False,
          f"one file damaged and one gone at the place: the check says so ({p['say']!r})")
    aside = list(repo.parent.glob("damaged/*"))
    check(len(aside) == 1, "the damaged one is moved aside, not deleted")
    j = back_up(app, did)
    check(j.get("status") == "done", f"the next backup sends them again: {(j.get('result') or {}).get('sent', 0) / 1e6:.0f} MB ({j.get('error')})")
    j = job(app, app.api("POST", f"/api/backups/places/{did}/check", {"full": True}))
    p = place(app)
    check(j.get("status") == "done" and p["state"] == "good" and p["verify"]["restored"], f"and it's whole again: {p['say']!r} ({j.get('error')})")


def full_part(app):
    """A disk with too little room: said, and it goes on once there is some."""
    small = WORK / "small"
    if os.geteuid() != 0 or not tmpfs(small, (1 << 30) + (300 << 20)):
        print("LEFT OUT: a full disk (a small disk can't be mounted here)")
        return
    try:
        status, r = app.api("POST", "/api/backups/places", {"target": str(small), "name": "small", "schedule": {"kind": "manual"}})
        did = r["place"]["id"]
        j = back_up(app, did)
        p = place(app, 1)
        check(j.get("status") != "done" and "no room" in ((p["error"] or {}).get("error") or ""), f"a disk that fills up: {p['say']!r}")
        subprocess.run(["mount", "-o", "remount,size=4g", str(small)], check=True)
        j = back_up(app, did)
        check(j.get("status") == "done", f"with room again it finishes ({j.get('error')})")
        umount(small)
        j = back_up(app, did)
        p = place(app, 1)
        check(j.get("status") != "done" and p["state"] == "waiting" and "isn't connected" in p["say"] and not any(small.iterdir()),
              f"unplugged: {p['say']!r}, and nothing is written where it was")
        app.api("DELETE", f"/api/backups/places/{did}")
    finally:
        umount(small)


def remote_part(app, recs):
    """A cloud drive that's slow, takes few files a second, and drops off halfway."""
    if not RCLONE:
        print("LEFT OUT: a cloud drive (RCLONE isn't set)")
        return
    cloud = WORK / "cloud"
    cloud.mkdir()
    port = fe.free_port()

    def serve():
        p = subprocess.Popen([RCLONE, "--config", str(WORK / "none.conf"), "serve", "webdav", str(cloud), "--addr", f"127.0.0.1:{port}", "--bwlimit", "40M"],
                             stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(1.5)
        return p
    web = serve()
    try:
        conf = HOME / "rclone.conf"
        conf.write_text((conf.read_text() if conf.is_file() else "") + f"\n[cloud]\ntype = webdav\nurl = http://127.0.0.1:{port}\n")
        status, r = app.api("POST", "/api/backups/places", {"target": "cloud:Fusion backups", "name": "cloud", "schedule": {"kind": "manual"}})
        check(status == 201, f"a cloud drive added ({status} {r.get('error')})")
        did = r["place"]["id"]
        app.api("POST", f"/api/backups/places/{did}/now", {})
        size = lambda: sum(f.stat().st_size for f in cloud.rglob("*") if f.is_file())  # noqa: E731
        fe.until("some of it sent", size, lambda n: n > (100 << 20), 90)
        web.kill()
        web.wait()
        t = time.time()
        p = fe.until("the dropped connection noticed", lambda: place(app, 1), lambda p: p["error"], 200)
        check(p["state"] == "waiting", f"the connection drops: {p['say']!r}, said after {time.time() - t:.0f} s")
        web = serve()
        t = time.time()
        j = back_up(app, did)
        n = sum(1 for f in cloud.rglob("*") if f.is_file())
        check(j.get("status") == "done", f"back again, it goes on: {(j.get('result') or {}).get('sent', 0) / 1e6:.0f} MB more, {time.time() - t:.0f} s, {n} files in all ({j.get('error')})")
        j = job(app, app.api("POST", f"/api/backups/places/{did}/check", {"full": True}))
        check(j.get("status") == "done", f"and it checks out ({j.get('error')})")
        out = WORK / "from-cloud"
        j = job(app, app.api("POST", "/api/backups/restore", {"target": "cloud:Fusion backups", "what": ["recordings"], "to": str(out)}))
        same = sum(digest(p) == digest(out / p.relative_to("/")) for p in recs if (out / p.relative_to("/")).is_file())
        check(j.get("status") == "done" and same == len(recs), f"{same} of {len(recs)} recordings come back from it")
        shutil.rmtree(out, ignore_errors=True)
        app.api("DELETE", f"/api/backups/places/{did}")
    finally:
        web.kill()
        web.wait()


def new_computer(target, recs, before):
    """The computer is gone, its recordings with it: an empty one, the drive and the recovery key."""
    sums = {p: digest(p) for p in recs}
    shutil.move(MEDIA, WORK / "media-lost")
    shutil.move(HOME, WORK / "home-lost")
    HOME.mkdir()
    app = fe.App(ENV)
    app.start()
    try:
        m = app.api("POST", "/api/backups/browse", {"target": target})[1]
        who = m["machines"][0]["machine"]
        check(len(m["machines"]) == 1 and who != m["this"], f"an empty computer sees the lost one's backups ({m['machines'][0]['count']})")
        b = app.api("POST", "/api/backups/browse", {"target": target, "machine": who, "recovery_key": KEY})[1]
        check(len(b.get("backups", [])) >= 1, f"and opens them with the recovery key ({b.get('error')})")
        j = job(app, app.api("POST", "/api/backups/restore", {"target": target, "machine": who, "recovery_key": KEY,
                                                              "what": ["catalogue", "settings", "transcripts", "recordings"]}))
        res = j.get("result") or {}
        check(j.get("status") == "done" and res.get("failed") == 0 and res.get("pending") is True, f"puts everything back: {res.get('files')} files ({j.get('error')})")
    finally:
        app.stop()
    same = sum(p.is_file() and digest(p) == s for p, s in sums.items())
    check(same == len(sums), f"{same} of {len(sums)} recordings are as they were")
    app = fe.App(ENV)
    app.start()
    try:
        con = sqlite3.connect(HOME / "pytts.db")
        n = con.execute("SELECT COUNT(*) FROM media").fetchone()[0]
        whole = con.execute("PRAGMA integrity_check").fetchone()[0]
        con.close()
        check(n == before and whole == "ok", f"it starts with the catalogue in place: {n} of {before} recordings, {whole}")
        lost = WORK / "home-lost"
        check((HOME / "node.key").read_bytes() == (lost / "node.key").read_bytes() and (HOME / "restored-from.done.json").is_file(),
              "it is the lost computer to the others, and notes that it took its place")
        fe.until("its own backups to end", lambda: place(app), lambda p: not p["running"], 60)
        j = back_up(app, place(app)["id"])
        p = place(app)
        repo = next(Path(target).glob("*/repository"))
        n = len(list(repo.parent.parent.glob("*/repository")))
        check(j.get("status") == "done" and p["state"] == "good" and p["last"]["sent"] < 50e6 and n == 1,
              f"and backs up to the same place, going on from what's there: {p['last']['sent'] / 1e6:.1f} MB sent ({j.get('error')})")
    finally:
        app.stop()


def main():
    global ENV, KEY
    umount(DRIVE)
    ENV = fe.setup()
    if RCLONE:
        (WORK / "shim/rclone").symlink_to(Path(RCLONE).resolve())
    recs = invent(30, 5 << 20, 1)
    app = fe.App(ENV)
    app.start()
    try:
        target, did, KEY = first_part(app, recs)
        restic_part(target, KEY, recs)
        recs += paused_part(app, did)
        recs += killed_part(app, target, did)
        damage_part(app, target, did)
        full_part(app)
        remote_part(app, recs)
        back_up(app, did)
    finally:
        app.stop()
    con = sqlite3.connect(HOME / "pytts.db")
    n = con.execute("SELECT COUNT(*) FROM media").fetchone()[0]
    con.close()
    new_computer(target, recs, n)
    umount(DRIVE)
    if DRIVE.is_dir() and not any(DRIVE.iterdir()):
        DRIVE.rmdir()
    print(f"\n{len(fe.FAILS)} failed" if fe.FAILS else "\nall passed")
    if not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
