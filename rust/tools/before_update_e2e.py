"""The copy Fusion saves before an update, and going back to it (ADR-147), with the real program on an invented archive.

    python3 -I rust/tools/before_update_e2e.py OLD NEW

OLD is a fusion program from before NEW (a build of an older commit). OLD makes the archive; then NEW is started on it
with no room on the disk (it must change nothing and say what to do), killed while it saves the copy, let through,
killed again as soon as it runs, and used. Then it goes back through the web app's route, killed halfway, and OLD opens
the result. Every row of every database is compared. The disk is a small tmpfs, so it needs root on Linux (elsewhere
that part is left out, and says so). Its work is rust/app/target/before-update-e2e; KEEP=1 keeps it."""
import json
import os
import shutil
import signal
import sqlite3
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402
import upgrade_e2e as up  # noqa: E402  (OLD and NEW from the command line, and its notes of a database)

fe.WORK = fe.ROOT / "rust/app/target/before-update-e2e"
up.HOME = HOME = fe.WORK / "home"
COPIES = HOME / "before-updates"


def names():
    return sorted(p.name for p in COPIES.iterdir() if p.is_dir()) if COPIES.is_dir() else []


def whole():
    return [n for n in names() if not n.endswith(".part")]


def rows(folder):
    """Every database's rows at the top of a folder, opened on a copy so nothing in it moves."""
    out = {}
    for p in sorted(folder.glob("*.db")):
        look = fe.WORK / "look"
        shutil.rmtree(look, ignore_errors=True)
        look.mkdir()
        for s in ("", "-wal"):
            if Path(f"{p}{s}").exists():
                shutil.copy(f"{p}{s}", f"{look / p.name}{s}")
        out[p.name] = {t: sorted(map(repr, r)) for t, (_, r) in up.note(look / p.name).items()}
    return out


def fusion(env, *words):
    p = subprocess.run([str(up.NEW), *words], env=env, capture_output=True, text=True, timeout=120)
    return p.returncode, p.stdout + p.stderr


def killed_when(env, there, words=("copies-test",)):
    """The program started and killed (SIGKILL) as soon as there() holds; whether it held in time."""
    p = subprocess.Popen([str(up.NEW), *words], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    end = time.time() + 60
    held = False
    while time.time() < end and p.poll() is None and not held:
        held = there()
    p.send_signal(signal.SIGKILL)
    p.wait()
    return held


def full_disk(env):
    small = fe.WORK / "small"
    small.mkdir()
    size = sum(p.stat().st_size for p in HOME.rglob("*") if p.is_file())
    if subprocess.run(["mount", "-t", "tmpfs", "-o", f"size={size + (60 << 20)}", "tmpfs", str(small)], capture_output=True).returncode:
        print("LEFT OUT: a full disk (a small tmpfs can't be mounted here)")
        return
    try:
        home = small / "home"
        shutil.copytree(HOME, home, symlinks=True)
        before = rows(home)
        there = dict(env, PYTTS_HOME=str(home))
        for words in (["serve", "--port", "18791"], ["stats"]):
            code, said = fusion(there, *words)
            fe.check(code == 1 and "nothing was changed" in said and "Free " in said and "fusion copies skip" in said,
                     f"no room: `fusion {words[0]}` stops and says what to do ({said.strip()[:230]})")
        left = [p.name for p in (home / "before-updates").iterdir() if p.name not in ("last.json", "lock")] if (home / "before-updates").is_dir() else []
        fe.check(rows(home) == before and left in ([], ["lock"]), f"and nothing was changed or left behind {left}")
        fe.check(fusion(there, "copies", "skip")[0] == 0 and "nothing was changed" not in fusion(there, "stats")[1],
                 "and it goes on without a copy when told to")
    finally:
        subprocess.run(["umount", str(small)], check=False)


def main():
    env = fe.setup()
    app, _ = up.run(up.OLD, env, 3)
    app.stop()
    for d in COPIES.glob("2*"):  # an OLD that saves copies itself made one of the fixture; `last.json` stays, as on a real home
        shutil.rmtree(d)
    con = sqlite3.connect(HOME / "padding.db")  # large enough to be stopped while it's copied
    with con:
        con.execute("CREATE TABLE t(x BLOB)")
        con.executemany("INSERT INTO t VALUES (?)", [(os.urandom(1 << 20),) for _ in range(20)])
    con.close()
    full_disk(env)
    with sqlite3.connect(HOME / "padding.db") as con:
        con.executemany("INSERT INTO t VALUES (?)", [(os.urandom(1 << 20),) for _ in range(500)])
    con.close()
    before = rows(HOME)
    settings = (HOME / "config.yml").read_text()

    held = killed_when(env, lambda: any(n.endswith(".part") for n in names()), ["stats"])
    fe.check(held and not whole() and rows(HOME) == before, f"killed while it copies: no copy to go back to, nothing changed {names()}")
    code, said = fusion(env, "stats")
    fe.check(len(whole()) == 1 and names() == whole(), f"the next start saves it and clears the half one ({code})")
    first = whole()[0]
    copy = COPIES / first
    fe.check(rows(copy) == before, "every row of every database is in the copy")
    kept = {str(p.relative_to(copy)) for p in copy.rglob("*") if p.is_file()}
    fe.check("config.yml" in kept and not [k for k in kept if any(w in k for w in ("secret", "token", ".key", ".wav", ".mp3"))],
             f"with the settings, and no passwords or recordings ({len(kept)} files)")

    fe.RUST = up.NEW
    app = fe.App(env)
    app.start()
    app.proc.kill() if hasattr(app, "proc") else app.stop()
    app = fe.App(env)
    app.start()
    status, d = app.api("GET", "/api/before-updates")
    fe.check(status == 200 and [c["id"] for c in d["copies"]] == [first], f"killed as it runs, then started: still that one copy ({status} {json.dumps(d)[:160]})")
    with sqlite3.connect(HOME / "pytts.db") as con:
        con.execute("UPDATE voices SET name = name || ' (new)'")
    con.close()
    (HOME / "made-since.json").write_text("{}")
    (HOME / "config.yml").write_text(settings + "\n# new\n")
    status, _ = app.api("POST", "/api/before-updates/nothing/restore", {})
    fe.check(status == 404, f"a copy that isn't there is refused ({status})")
    status, d = app.api("POST", f"/api/before-updates/{first}/restore", {})
    fe.check(status == 200 and d.get("restarting"), f"going back is asked for in the web app ({status})")
    time.sleep(3)
    app.stop()

    halfway = lambda: "saved" in json.loads((COPIES / "go-back.json").read_text() or "{}") if (COPIES / "go-back.json").exists() else False  # noqa: E731
    if halfway() or (COPIES / "go-back.json").exists():
        held = killed_when(env, halfway, ["api", "--port", str(app.port) if hasattr(app, "port") else "18792"])
        print(f"(killed while going back: {held})")
        app = fe.App(env)
        app.start()
        app.stop()
    fe.check(not (COPIES / "go-back.json").exists() and not list(HOME.glob("*.going-back*")), "going back is finished, with nothing left over")
    names_now = sqlite3.connect(HOME / "pytts.db").execute("SELECT group_concat(name) FROM voices").fetchone()[0]
    fe.check("(new)" not in names_now and (HOME / "config.yml").read_text() == settings, "the databases and settings are the copy's")
    fe.check((HOME / "made-since.json").exists() and len(whole()) == 2, f"what was made since stays, and what was there is a copy too {whole()}")
    code, said = fusion(env, "copies")
    fe.check(code == 0 and said.count("before") == 2, f"`fusion copies` lists them\n{said}")
    app, bad = up.run(up.OLD, env, 3)
    app.stop()
    lost = up.compare({HOME / n: up.note(copy / n) for n in ("ask.db", "pytts.db", "padding.db") if (copy / n).exists()})
    fe.check(not bad and not lost, f"and the older program opens it, with every row {bad} {lost}")
    if not os.environ.get("KEEP"):
        shutil.rmtree(fe.WORK, ignore_errors=True)
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed")
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
