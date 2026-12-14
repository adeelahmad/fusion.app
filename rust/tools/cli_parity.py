"""Unit 12's proof: the Rust binary's commands against `python -m pytts`, the same command lines in the same home:
what each prints on stdout and stderr, and its exit status (help, errors, every action of config, node, store, logs,
watch, service and update; the home's files afterwards where a command writes them).

    cd rust/app && CARGO_TARGET_DIR=target cargo build --release
    python3.11 -I rust/tools/cli_parity.py

Its work folder, with the copies of the fixture's catalogue (rust/fixture/home) and recordings
(rust/fixture/media) the catalogue cases run on, is a cli-parity-* folder in PARITY_FIXTURES
(/home/claude/scratch/fixtures when unset), never /tmp; it's removed when everything is the same.
"""

import json
import os
import re
import shutil
import sqlite3
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
RCLONE = ROOT / "tests" / "bin" / "rclone"
FIXTURES = Path(os.environ.get("PARITY_FIXTURES") or "/home/claude/scratch/fixtures")
FIXTURES.mkdir(parents=True, exist_ok=True)
WORK = Path(tempfile.mkdtemp(prefix="cli-parity-", dir=FIXTURES))
HOME = WORK / "home"
FAILS = []


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename). It's run as `pytts`
    (argv[0]), so its help and errors name the program as the original's do."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust" / "app" / "target" / "release")


def env_for():
    e = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    e.update(PYTTS_HOME=str(HOME), PYTTS_RCLONE=str(RCLONE), COLUMNS="80", PYTHONPATH=str(ROOT),
             PYTTS_PYTHON=sys.executable, LANG="C.UTF-8", TZ="UTC", PYTTS_FRONT_DOOR="0", FUSION_BUILTIN_AI="0")
    return e


def run(which, argv, stdin=None):
    cmd = [sys.executable, "-m", "pytts", *argv] if which == "python" else ["pytts", *argv]
    p = subprocess.run(cmd, executable=None if which == "python" else str(RUST), cwd=str(WORK), env=env_for(),
                       capture_output=True, text=True, timeout=120, input=stdin)
    return {"status": p.returncode, "stdout": norm(p.stdout), "stderr": norm(p.stderr)}


def norm(t):
    # the product's name: the original says pytts, Fusion says fusion (ADR-094); compared as one
    t = re.sub(r"\b(?:Fusion|fusion)\b(?![-_./])", "pytts", t)
    t = t.replace(str(WORK), "WORK")
    t = re.sub(r"\d{4}-\d\d-\d\d \d\d:\d\d", "TIME", t)
    t = re.sub(r"\b1[789]\d{8}\.\d+\b", "NOW", t)   # (times of now)
    t = re.sub(r"\d{8}T\d{6}Z", "T", t)            # (a snapshot's name: its second)
    t = re.sub(r'"crash\.log", "size": \d+', '"crash.log", "size": S', t)  # (this process's pid in it)
    t = re.sub(r"' in \d+\.\ds$", "' in Xs", t, flags=re.M)  # (ai test: how long the round trip took)
    t = re.sub(r"127\.0\.0\.1:\d+/v1", "127.0.0.1:P/v1", t)  # (the fake model server's port)
    if t.startswith("Traceback (most recent call last):"):  # (an uncaught error: its last line)
        t = "Traceback ... " + t.rstrip("\n").splitlines()[-1]
    return t


def compare(what, a, b):
    if a == b:
        print(f"same   {what}")
        return
    FAILS.append(what)
    print(f"DIFFER {what}")
    for k in ("status", "stdout", "stderr"):
        if a[k] != b[k]:
            print(f"  {k}:\n    python {json.dumps(a[k])[:1500]}\n    rust   {json.dumps(b[k])[:1500]}")


def case(argv, setup=None, files=None, stdin=None):
    """The command line on each side, from the same home."""
    got = {}
    for which in ("python", "rust"):
        if setup:
            setup()
        got[which] = run(which, argv, stdin)
        if files:
            got[which]["files"] = files()
    compare(" ".join(argv) or "(nothing)", got["python"], got["rust"])
    if files and got["python"]["files"] != got["rust"]["files"]:
        FAILS.append(" ".join(argv) + " (files)")
        print(f"DIFFER {' '.join(argv)} (files):\n  python {got['python']['files']}\n  rust   {got['rust']['files']}")
    return got


def reset_home():
    if HOME.exists():
        shutil.rmtree(HOME)
    HOME.mkdir(parents=True)


FIXTURE = ROOT / "rust" / "fixture" / "home"
# the recordings: the fixture's catalogue has them in /tmp (make_fixture.py); here they're copied into the work
# folder and the copy of the catalogue is pointed at them
RECORDED_MEDIA = "/tmp/pytts-rust-fixture/media"
MEDIA = str(WORK / "media")
PLANNING = f"{MEDIA}/2024-03-02 Launch planning.wav"


def catalogue_cases():
    """search, speakers, name, show, stats and db on a copy of the fixture's catalogue."""
    if not Path(MEDIA).exists():
        shutil.copytree(ROOT / "rust" / "fixture" / "media", MEDIA)

    def fixture(sql=None):
        def setup():
            if HOME.exists():
                shutil.rmtree(HOME)
            shutil.copytree(FIXTURE, HOME, ignore=shutil.ignore_patterns("logs", "*-shm"))
            c = sqlite3.connect(HOME / "pytts.db")
            revision = c.execute("SELECT value FROM meta WHERE key = 'revision'").fetchone()
            c.execute("UPDATE media SET path = ? || substr(path, ?), dir = ? WHERE dir = ?",
                      (MEDIA, len(RECORDED_MEDIA) + 1, MEDIA, RECORDED_MEDIA))
            if revision is not None:
                c.execute("UPDATE meta SET value = ? WHERE key = 'revision'", (revision[0],))
            c.commit()
            if sql:
                c.executescript(sql)
                c.commit()
            c.close()
        return setup

    def state():
        c = sqlite3.connect(HOME / "pytts.db")
        out = {"voices": c.execute("SELECT id, name, auto, hex(centroid), model FROM voices ORDER BY id").fetchall(),
               "speakers": c.execute("SELECT id, voice_id FROM speakers ORDER BY id").fetchall()}
        c.close()
        return out

    def files():
        return sorted(re.sub(r"\d{8}-\d{6}", "T", str(p.relative_to(HOME))) for p in HOME.rglob("*")
                      if p.is_file() and "logs" not in p.parts)

    plain = fixture()
    unnamed = fixture("UPDATE speakers SET voice_id = NULL WHERE id IN (4, 7, 9, 11);")
    rich = fixture("UPDATE results SET quality = '{\"snr_db\": 23.5, \"bandwidth_hz\": 7800, \"clipped_ratio\": 0.00012, "
                   "\"clicks_per_min\": 1.2, \"hum_db\": -60}', timings = 'not json' WHERE media_id = 1;"
                   "UPDATE segments SET translation = 'Son, we eat early tonight' WHERE media_id = 1 AND idx = 0;"
                   "UPDATE media SET created = '2024-03-02T19:00:00' WHERE id = 1;")
    for cmd in ("search", "speakers", "name", "show", "stats", "db"):
        case([cmd, "--help"], plain)
        case([cmd, "--bogus"], plain)
    for argv in (["search", "party"], ["search", "party", "--json"], ["search", "-n", "3", "lahore"],
                 ["search", "budget", "--lang", "en"], ["search", "budget", "--lang", "ur"], ["search", "zzzqqq"],
                 ["search", "--files", "party"], ["search", "party", "speaker:Ali"], ["search", "-party", "card"],
                 ["search", "card", "--speaker", "Ali"], ["search", "card", "--speaker", "Ali", "--files"],
                 ["search", "party", "--path", "Lahore"], ["search", "party", "--path=planning", "--files", "--json"],
                 ["search"], ["search", "--lang", "xx", "a"], ["search", "-n", "x", "a"], ["search", "kitchen OR car"],
                 ["search", "\"twelve lakh\""], ["search", "--files", "zzzqqq"], ["search", "--", "-card"]):
        case(argv, plain)
    for argv in (["speakers"], ["speakers", "--json"], ["speakers", "--unnamed"], ["speakers", PLANNING],
                 ["speakers", "nope.wav"], ["speakers", "--unnamed", "--json"]):
        case(argv, plain)
    case(["speakers", "--unnamed"], unnamed)
    for argv in (["name"], ["name", "--list"], ["name", "--list", "--json"], ["name", "Nobody", "--rename", "X"],
                 ["name", "Nobody", "--remove"], ["name", "Ali", "999"], ["name", "Zed", "--auto"],
                 ["name", "--unassign", "1", "2"], ["name", "--unassign", "1", "--json"], ["name", "Sara", "--rename", "Sarah"],
                 ["name", "Sara", "--rename", "Ali", "--json"], ["name", "Sara", "--remove"], ["name", "Ali", "1"],
                 ["name", "Rafiq", "1", "3", "--json"], ["name", "Ali", f"{PLANNING}:S3"], ["name", "Ali", f"{PLANNING}:S9"],
                 ["name", "--min", "x"]):
        case(argv, plain, state)
    for argv in (["name", "Ali", "--auto", "--dry-run"], ["name", "Ali", "--auto"], ["name", "Ali", "--auto", "--min", "0.1", "--json"],
                 ["name", "Unknown 1", "--auto", "--min", "-1", "--dry-run"], ["name", "Ali", "11", "--auto", "--min", "2"]):
        case(argv, unnamed, state)
    for argv in (["show", PLANNING], ["show", PLANNING, "--translation"], ["show", PLANNING, "--json"],
                 ["show", PLANNING, "--json", "--probe"], ["show", "nope.wav"], ["show", f"{MEDIA}/2024-07-01 Launch jingle.mp3"],
                 ["show", f"{MEDIA}/2024-04-15 Budget meeting.wav", "--translation"]):
        case(argv, plain)
    for argv in (["show", PLANNING, "--translation"], ["show", PLANNING, "--json"]):
        case(argv, rich)
    for argv in (["stats"], ["stats", "--json"], ["stats", "--timings"], ["stats", "--timings", "--json"]):
        case(argv, plain)
    case(["stats", "--timings"], rich)
    for argv in (["db", "check"], ["db", "check", "--json"], ["db", "check", "--thorough"], ["db", "nope"], ["db"],
                 ["db", "repair"], ["db", "repair", "--json"]):
        case(argv, plain, files)
    case(["db", "check"], fixture("DROP TABLE segments_fts;"))
    case(["db", "check", "--db", str(WORK / "none.db")], plain)
    case(["stats", "--db", str(WORK / "none.db")], plain)
    graph_cases(fixture)
    ai_cases(fixture)


def ai_cases(fixture):
    """pytts ai against the fake model server (tests/fake_llm.py): what it prints, the notes, reports and
    chats it keeps in the catalogue, and the files it writes."""
    sys.path[:0] = [str(ROOT / "tests")]
    from fake_llm import FakeLLM
    llm = FakeLLM()
    cfg = WORK / "ai.yml"
    cfg.write_text(f"ai_provider: custom\nai_base_url: {llm.url}\nai_model: fake-1\nai_context_tokens: 32000\n"
                   "ai_max_tokens: 500\nai_retries: 0\nai_output_language: English\n")
    report = WORK / "report.md"
    out = WORK / "summary.md"

    def kept():
        c = sqlite3.connect(HOME / "pytts.db")
        docs = c.execute("SELECT id, media_id, kind, title, workflow, prompt, model, content, meta FROM ai_docs "
                         "ORDER BY id").fetchall()
        chats = c.execute("SELECT id, media_id, title FROM chats ORDER BY id").fetchall()
        msgs = c.execute("SELECT chat_id, role, content, meta FROM chat_messages ORDER BY id").fetchall()
        c.close()
        written = {f.name: f.read_text() for f in (report, out) if f.exists()}
        for f in (report, out):
            if f.exists():
                f.unlink()
        cfgs = {f.name: f.read_text() for f in (HOME / "config.yml", HOME / "secrets.yml") if f.exists()}
        return {"docs": docs, "chats": chats, "messages": msgs, "files": written, "config": cfgs}

    plain = fixture()
    noted = fixture("INSERT INTO ai_docs (media_id, kind, title, workflow, prompt, model, content, meta, created) VALUES "
                    "(1, 'workflow', 'Summary - Launch planning', 'summary', '', 'fake-1', 'The team plans a launch.', "
                    "'{\"calls\": 1}', 1700000000.5), (NULL, 'report', 'Who is Sara?', '', 'Who is Sara?', 'fake-1', "
                    "'# Sara\nSara is in Lahore.', NULL, 1700000100);")
    c = ["--config", str(cfg)]
    for argv in (["ai"], ["ai", "--help"], ["ai", "help"], ["ai", "nope"], ["ai", "status"], ["ai", "status", *c],
                 ["ai", "status", "--bogus"], ["ai", "models", *c], ["ai", "models", "--json", *c], ["ai", "test", *c],
                 ["ai", "test"], ["ai", "workflows"], ["ai", "workflows", "--json"], ["ai", "run", "summary", "#1"],
                 ["ai", "run", "summary", "#1", *c], ["ai", "summary", "#2", "--json", *c],
                 ["ai", "run", "summary", "#1", "--no-save", "--out", str(out), *c],
                 ["ai", "run", "Give the gist of {title} in a line", "1", *c], ["ai", "run", "summary", "/no/such.wav", *c],
                 ["ai", "run", "summary", f"{MEDIA}/2024-04-15 Budget meeting.wav", *c],
                 ["ai", "chat", "#1", "-m", "Who is coming?", "-m", "When is it?", *c], ["ai", "chat", "#1", "-m", "", *c],
                 ["ai", "ask", "Who is Sara?", *c], ["ai", "ask", "Who is Sara?", "--json", *c],
                 ["ai", "ask", "Where is the launch?", "--quiet", "--max-tools", "2", *c],
                 ["ai", "ask", "Who is Khan?", "--deep", "--report", str(report), *c], ["ai", "docs"], ["ai", "doc", "999"],
                 ["ai", "doc", "x"], ["ai", "setup", "--provider", "openai", "--model", "gpt-x", "--base-url", "http://h/v1/"],
                 ["ai", "setup", "--provider", "ollama", "--base-url", "localhost:11434"], ["ai", "setup", "--reasoning", "x"],
                 ["ai", "setup", "--language", "Urdu", "--context-tokens", "9000"]):
        case(argv, plain, kept)
    case(["ai", "chat", "#1", *c], plain, kept, stdin="Who is coming?\nAnd Sara?\n\n")
    case(["ai", "chat", "1", *c], plain, kept, stdin="")
    for argv in (["ai", "docs"], ["ai", "docs", "--json"], ["ai", "docs", "#1"], ["ai", "docs", "#2"], ["ai", "doc", "1"],
                 ["ai", "doc", "2", "--json"], ["ai", "chat", "#1", "-m", "What did we decide?", *c]):
        case(argv, noted, kept)
    llm.close()


def graph_cases(fixture):
    """pytts graph on the fixture's graph: what it prints, and the graph's tables afterwards (times left out)."""
    def graph_state():
        c = sqlite3.connect(HOME / "pytts.db")
        out = {}
        for (t,) in c.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name LIKE 'kg\\_%' ESCAPE '\\' "
                              "ORDER BY name").fetchall():
            rows = c.execute(f"SELECT * FROM {t}").fetchall()
            out[t] = sorted(repr(tuple("T" if isinstance(v, float) and v > 1e9 else
                                       re.sub(r"\b1[789]\d{8}\.\d+\b", "T", v) if isinstance(v, str) else v for v in r))
                            for r in rows)
        c.close()
        out["dbpedia cache"] = (HOME / "pytts.dbpedia.db").exists()
        return out

    plain = fixture()
    dirty = fixture("UPDATE kg_files SET dirty = 1 WHERE media_id IN (1, 3);")
    out = WORK / "graph-out.json"
    for argv in (["graph", "--help"], ["graph", "--bogus"], ["graph"], ["graph", "nope"], ["graph", "status"],
                 ["graph", "status", "--json"], ["graph", "show", "Ali"], ["graph", "show", "nobody at all"],
                 ["graph", "show", "lahore", "--json"], ["graph", "pairs"], ["graph", "export"],
                 ["graph", "export", "--format", "graphml"], ["graph", "export", "--collection", "nope"],
                 ["graph", "refine"], ["graph", "refine", "1"], ["graph", "ask"], ["graph", "ask", "who", "is", "Ali?"],
                 ["graph", "dbpedia-import"], ["graph", "link"]):
        case(argv, plain, graph_state)
    for argv in (["graph", "build"], ["graph", "build", "1", "3"], ["graph", "build", "2", "--force"],
                 ["graph", "build", "--all"], ["graph", "build", "--all", "--force"], ["graph", "groups"],
                 ["graph", "pairs", "--find"], ["graph", "export", "-o", str(out)]):
        case(argv, dirty, graph_state)
    case(["graph", "export", "-o", str(out)], plain, lambda: out.read_text() if out.exists() else None)


def main():
    if not RUST.exists():
        raise SystemExit(f"build it first: {RUST}")
    RCLONE.chmod(RCLONE.stat().st_mode | stat.S_IEXEC)
    reset_home()
    # a catalogue to read (made by the original), and a node key both sides share
    subprocess.run([sys.executable, "-m", "pytts", "node", "id"], cwd=str(WORK), env=env_for(), capture_output=True)
    sys.path[:0] = [str(ROOT)]
    os.environ["PYTTS_HOME"] = str(HOME)
    import asyncio
    from pytts.store import Store
    db = HOME / "pytts.db"

    async def make():
        st = await Store(str(db)).open()
        await st.db.execute("INSERT INTO media(id, path, name, dated, content_key) VALUES (1, '/r/a.m4a', 'a.m4a', 1, 'K')")
        await st.db.execute("INSERT INTO results(media_id, kind) VALUES (1, 'ok')")
        await st.db.commit()
        await st.close()
    asyncio.run(make())
    keep = WORK / "home-seed"
    shutil.copytree(HOME, keep)

    def seeded():
        if HOME.exists():
            shutil.rmtree(HOME)
        shutil.copytree(keep, HOME)

    def home_files():
        return sorted(str(p.relative_to(HOME)) for p in HOME.rglob("*") if p.is_file() and "logs" not in p.parts)

    for cmd in ("config", "node", "store", "logs", "watch", "service", "update"):
        case([cmd, "--help"], seeded)
        case([cmd, "--bogus"], seeded)
    for argv in (["config"], ["config", "--json"], ["config", "--path"], ["config", "--db", "/x/y.db"],
                 ["config", "--config", str(WORK / "nope.yml")]):
        case(argv, seeded)
    case(["config", "--init"], seeded, home_files)
    for argv in (["node"], ["node", "nope"], ["node", "id"], ["node", "id", "--json"], ["node", "peers"],
                 ["node", "peers", "--json"], ["node", "--port", "x", "id"], ["node", "forget", "--peer", "nope"],
                 ["node", "trust", "--trust-pubkey", "ab" * 32, "--trust-name", "box", "--trust-address", "h:8790"],
                 ["node", "trust", "--trust-pubkey", "zz"], ["node", "sync", "--json"]):
        case(argv, seeded)
    for argv in (["store", "status"], ["store", "status", "--json"], ["store", "copy"], ["store", "snapshots"],
                 ["store", "snapshot"], ["store", "restore"], ["store", "nope"]):
        case(argv, seeded)
    cfg = WORK / "with-store.yml"
    cfg.write_text(f"archive_store: 'disk:{WORK / 'vault'}'\nsnapshot_keep: 2\n")

    def with_remote():
        seeded()
        subprocess.run([sys.executable, "-c", "import sys; sys.path.insert(0, sys.argv[1]); import pytts.settings as S; "
                        "from pytts import storage as ST; cfg = S.load({}, None)[0]; ST.create(cfg, 'disk', 'local', {})",
                        str(ROOT)], cwd=str(WORK), env=env_for(), capture_output=True)
        if (WORK / "vault").exists():
            shutil.rmtree(WORK / "vault")
    for argv in (["store", "status", "--config", str(cfg)], ["store", "copy", "--config", str(cfg), "--json"],
                 ["store", "snapshots", "--config", str(cfg)], ["store", "snapshot", "--config", str(cfg)]):
        case(argv, with_remote)
    for argv in (["logs"], ["logs", "--where"], ["logs", "--json"], ["logs", "api"], ["logs", "nope", "-n", "5"],
                 ["logs", "--level", "loud"]):
        case(argv, seeded)
    rec = WORK / "rec"
    rec.mkdir()
    for argv in (["watch", "--list"], ["watch", "--add", str(rec)], ["watch", "--add", str(WORK / "nope")],
                 ["watch", "--add", "nope:Recordings"], ["watch", "--list", "--json"],
                 ["watch", "--remove", str(rec), "--list"], ["watch", "--interval", "x"],
                 ["watch", "--add", str(rec), "--only-known-voices"], ["watch", "--add", str(rec), "--no-only-known-voices"]):
        case(argv, seeded)
    for argv in (["service", "status"], ["service", "nope"], ["service"], ["update", "--check"]):
        case(argv, seeded)
    catalogue_cases()
    print()
    if FAILS:
        print(f"{len(FAILS)} differ: {', '.join(FAILS[:30])}\n(kept: {WORK})")
        sys.exit(1)
    shutil.rmtree(WORK, ignore_errors=True)
    print("all the same")


main()
