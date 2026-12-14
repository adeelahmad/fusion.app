"""Unit 6's default store and snapshots, proved: rust/stores against pytts/copies.py and pytts/offsite.py.

1. archive_layout: every layout field, folders-only layouts, bad layouts (an unknown field, a positional one, a
   bad spec), over recordings with and without names and dates: the same paths, the same errors.
2. The copier: what's pending (failed lately, copies of a file already there), a round of copies to a remote over
   the fake rclone (a name taken by another recording, a recording gone, transcripts only), the status, the
   background copier: the same answers, the same remote, the same copies rows.
3. Snapshots: where, this machine, the parts, a snapshot taken, not taken again unchanged, one change sent as only
   the chunks it touched, the listings, the manifest, keeping snapshot_keep, the status; then each side's snapshots
   restored by the other: the catalogue and its indexes back as they were. A snapshot's copy of a database is made
   by SQLite's backup API, which writes its own library's version into the header (offset 96): the Rust app's
   SQLite is newer (ADR-015), so those four bytes are the one difference allowed between the two sides' chunks.

    cd rust/stores && CARGO_TARGET_DIR=../app/target cargo build --release --example stores_probe
    python3.11 -I rust/tools/stores_parity.py
"""

import asyncio
import dataclasses
import hashlib
import json
import os
import re
import shutil
import sqlite3
import stat
import sys
import tempfile
import time
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PROBE = ROOT / "rust" / "app" / "target" / "release" / "examples" / "stores_probe"
RCLONE = ROOT / "tests" / "bin" / "rclone"
WORK = Path(tempfile.mkdtemp(prefix="stores-parity-"))
HOME = WORK / "home"
os.environ["PYTTS_HOME"] = str(HOME)
os.environ["PYTTS_RCLONE"] = str(RCLONE)
os.environ.pop("PYTTS_CACHE", None)
RCLONE.chmod(RCLONE.stat().st_mode | stat.S_IEXEC)
sys.path[:0] = [str(ROOT), str(ROOT / "tests")]
START = time.time()
T0 = 1700000000.25

import pytts.settings as S  # noqa: E402
from pytts import copies as CP, offsite as O, storage as ST  # noqa: E402
from pytts.store import Store  # noqa: E402

FAILS = []


# --------------------------------------------------------------------------- the two sides
class PySide:
    name = "python"

    async def start(self, conf):
        self.cfg = S.load(conf["flags"], None)[0]
        self.logs, self.copier, self.snaps = [], None, None

    async def step(self, st):
        try:
            return {"ok": json.loads(json.dumps(await self._step(st), default=str))}
        except Exception as e:
            return {"error": f"{type(e).__name__}: {e}"}

    async def _with_store(self, fn):
        store = await Store(self.cfg.db).open()
        try:
            return await fn(store)
        finally:
            await store.close()

    async def _step(self, st):
        cfg, do = self.cfg, st["do"]
        if do == "store_of":
            return CP.store_of(cfg)
        if do == "relative":
            out = []
            for layout in st["layouts"]:
                c = dataclasses.replace(cfg, archive_layout=layout)
                for row in st["rows"]:
                    try:
                        out.append(CP.relative(c, row))
                    except Exception as e:
                        out.append(f"error {type(e).__name__}: {e}")
            return out
        if do == "pending":
            return await self._with_store(lambda s: CP.pending(s, cfg, st.get("limit", 100)))
        if do == "status":
            return await self._with_store(lambda s: CP.status(s, cfg))
        if do == "run":
            seen = []

            async def go(s):
                return await CP.run(s, cfg, self.logs.append, limit=st.get("limit", 100),
                                    progress=lambda a, b: seen.append([a, b]), doing=seen.append)
            return [await self._with_store(go), seen]
        if do == "copier_poke":
            if self.copier is None:
                self.copier = CP.Copier(cfg, self.logs.append, every=st.get("every", 300))
            return self.copier.poke()
        if do == "copier_wait":
            for _ in range(600):
                if self.copier.last and self.copier.copying is None:
                    break
                await asyncio.sleep(0.05)
            return None
        if do == "copier_pause":
            return self.copier.pause(st.get("now", False))
        if do == "copier_resume":
            return self.copier.resume()
        if do == "copier_stop":
            await self.copier.stop()
            self.copier = None
            return None
        if do == "copier_status":
            c = self.copier
            return {"last": c.last, "copying": c.copying, "paused": c.paused} if c else None
        if do == "place":
            return O.place(cfg)
        if do == "machine":
            return O.machine()
        if do == "mine":
            return O.mine(cfg)
        if do == "parts":
            return [[n, str(p)] for n, p in O.parts(cfg)]
        if do == "signature":
            return O.signature(cfg)
        if do == "take":
            return await asyncio.to_thread(O.take, cfg, self.logs.append, None, None, st.get("force", False))
        if do == "listing":
            return O.listing(cfg, st.get("where"))
        if do == "everywhere":
            return O.everywhere(cfg)
        if do == "manifest":
            return O.manifest(cfg, st["name"], st.get("where"))
        if do == "offsite_status":
            return O.status(cfg)
        if do == "due":
            return O.due(cfg)
        if do == "restore":
            return O.restore(cfg, st.get("name") or "", st.get("source") or "", st.get("force", False), self.logs.append)
        if do == "in_use":
            return O.in_use(Path(st["db"]))
        if do == "snap_now":
            if self.snaps is None:
                self.snaps = O.Snapshotter(cfg, self.logs.append)
            return await self.snaps.now(force=st.get("force", True))
        if do == "logs":
            out, self.logs[:] = list(self.logs), []
            return out
        raise ValueError(f"unknown step {do}")

    async def close(self):
        if self.copier is not None:
            await self.copier.stop()


class RustSide:
    name = "rust"

    async def start(self, conf):
        self.proc = await asyncio.create_subprocess_exec(str(PROBE), stdin=asyncio.subprocess.PIPE,
                                                         stdout=asyncio.subprocess.PIPE, limit=1 << 24)
        self.proc.stdin.write((json.dumps({**conf, "home": str(HOME)}) + "\n").encode())
        await self.proc.stdin.drain()

    async def step(self, st):
        self.proc.stdin.write((json.dumps(st) + "\n").encode())
        await self.proc.stdin.drain()
        line = await asyncio.wait_for(self.proc.stdout.readline(), 300)
        return json.loads(line) if line else {"error": "probe: no answer (it ended)"}

    async def close(self):
        self.proc.stdin.close()
        await self.proc.wait()


# --------------------------------------------------------------------------- what's compared
def norm(v, key=None):
    if key in ("seconds",) and isinstance(v, (int, float)) and not isinstance(v, bool):
        return "N"
    if isinstance(v, float) and START - 3 * 86400 < v < START - 7200:  # (the scenario's own times of the past)
        return f"START{round(v - START):+d}"
    if isinstance(v, float) and START - 7200 < v < time.time() + 3 * 86400:
        return "NOW"
    if isinstance(v, list):
        return [norm(x) for x in v]
    if isinstance(v, dict):
        return {k: norm(x, k) for k, x in v.items()}
    if isinstance(v, str):
        v = re.sub(r"\d{8}T\d{6}Z\.json", "T.json", v)
        v = re.sub(r"before-restore-\d{8}-\d{6}", "before-restore-T", v)
        return v
    return v


def tree(root):
    """The files under root and their sizes. Fusion's metadata (ADR-120) is left out: the Rust side writes it into the
    copies of the formats it knows (other sizes) or beside them as <copy>.xmp; the Python reference has none."""
    if not root.exists():
        return []
    return sorted(f"{p.relative_to(root).as_posix()} {p.stat().st_size if not META.get(p.suffix.lower()) else 'meta'}"
                  for p in root.rglob("*") if p.is_file() and p.suffix.lower() != ".xmp")


# the formats whose copies carry Fusion's metadata inside (ADR-120): their sizes differ by design
META = {s: True for s in (".jpg", ".jpeg", ".png", ".mp4", ".mov", ".m4a", ".m4v", ".wav", ".mp3", ".pdf")}


def rows(db, table, cols="*"):
    c = sqlite3.connect(db)
    try:
        cur = c.execute(f"SELECT {cols} FROM {table} ORDER BY rowid")
        names = [x[0] for x in cur.description]
        return [norm(dict(zip(names, r))) for r in cur]
    except sqlite3.OperationalError as e:
        return str(e)
    finally:
        c.close()


def show_diff(a, b, path, shown):
    if shown[0] > 12:
        return
    if isinstance(a, dict) and isinstance(b, dict):
        for k in list(dict.fromkeys(list(a) + list(b))):
            if a.get(k, "<absent>") != b.get(k, "<absent>"):
                show_diff(a.get(k, "<absent>"), b.get(k, "<absent>"), f"{path}.{k}", shown)
        if list(a) != list(b) and set(a) == set(b):
            print(f"  {path}: key order\n    python {list(a)}\n    rust   {list(b)}")
            shown[0] += 1
        return
    if isinstance(a, list) and isinstance(b, list) and len(a) == len(b):
        for i, (x, y) in enumerate(zip(a, b)):
            if x != y:
                show_diff(x, y, f"{path}[{i}]", shown)
        return
    shown[0] += 1
    print(f"  {path}:\n    python {json.dumps(a, ensure_ascii=False)[:700]}\n    rust   {json.dumps(b, ensure_ascii=False)[:700]}")


def compare(what, a, b):
    if a == b:
        print(f"same   {what}")
        return
    FAILS.append(what)
    print(f"DIFFER {what}")
    show_diff(a, b, what, [0])


async def play(conf, steps, setup, after):
    got = {}
    for side in (PySide(), RustSide()):
        await setup()
        await side.start(conf)
        answers = []
        for st in steps:
            if callable(st):
                await st()
                continue
            answers.append({"step": st, **(await side.step(st))})
        answers.append({"step": "logs", **(await side.step({"do": "logs"}))})
        await side.close()
        got[side.name] = {"answers": [norm(a) for a in answers], "after": await after(side.name)}
    return got


def report(name, got):
    py, rs = got["python"], got["rust"]
    (WORK / f"answers-{name}.json").write_text(json.dumps(got, indent=1, ensure_ascii=False))
    for a in py["answers"]:
        if "error" in a:
            print(f"  note: {a['step'] if isinstance(a['step'], str) else a['step']['do']} answered {a['error']!r}")
    for i, (a, b) in enumerate(zip(py["answers"], rs["answers"])):
        step = a["step"] if isinstance(a["step"], str) else a["step"]["do"]
        compare(f"{name} {i:02d} {step}", a, b)
    for k in py["after"]:
        compare(f"{name} after: {k}", py["after"][k], rs["after"].get(k))


def fresh(*paths):
    for p in paths:
        p = Path(p)
        if p.is_dir():
            shutil.rmtree(p)
        elif p.exists():
            p.unlink()


def write(p, n, t=T0, byte=b"\0"):
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(byte * n)
    os.utime(p, (t, t))


# --------------------------------------------------------------------------- 1. layouts
async def layouts():
    rows_ = [{"id": 1, "path": "/rec/Calls/Ayesha call.m4a", "name": "Ayesha call.m4a", "dated": T0,
              "content_key": "0123456789abcdefXYZ"},
             {"id": 2, "path": "/rec/x.tar.gz", "name": None, "dated": None, "content_key": None},
             {"id": 3, "path": "plain", "name": "", "dated": 0, "content_key": "k"},
             {"id": 4, "path": "/Ünïcode/földer/ñame.wav", "name": "ñame.wav", "dated": 1.5e9, "content_key": "é" * 20},
             {"id": 5, "path": "/a/.hidden", "name": ".hidden", "dated": T0, "content_key": "x"}]
    lay = ["", "{year}/{month}/{name}", "{year}-{month}-{day}/{folder}/{stem}.{ext}", "{key}/{name}", "{folder}",
           "by year/{year}", "{year}/../{name}", "./{stem}", "{year:>6}/{name!r}", "{stem:.3}{{x}}.{ext}",
           "{nope}/{name}", "{}/{name}", "{0}", "{year:q}", "{name", "}{name}", "{year.real}", "{name[0]}",
           "{month}\\{day}\\{name}", "{stem}.", "/{name}/"]
    conf = {"flags": {"graph_auto": False, "archive_store": "disk:/x"}}
    got = {}
    for side in (PySide(), RustSide()):
        await side.start(conf)
        got[side.name] = await side.step({"do": "relative", "layouts": lay, "rows": rows_})
        await side.close()
    compare("layouts (21 layouts x 5 recordings)", got["python"], got["rust"])
    (WORK / "answers-layouts.json").write_text(json.dumps(got, indent=1, ensure_ascii=False))


# --------------------------------------------------------------------------- 2. the copier
async def copier():
    rec, vault, db = WORK / "rec", WORK / "vault", WORK / "cat.db"
    store = f"disk:{vault}"

    async def setup():
        fresh(rec, vault, db)
        for rel, n in (("Calls/a.m4a", 4000), ("Calls/b.m4a", 5000), ("Other/a.m4a", 3000), ("dup.m4a", 4000),
                       ("lately.m4a", 1000), ("old fail.m4a", 1000), ("only/t.m4a", 2000)):
            write(rec / rel, n)
        (rec / "Calls" / "a.m4a.transcription.txt").write_text("a words\n")
        (rec / "Calls" / "a.m4a.transcription.srt").write_text("1\n")
        (rec / "Calls" / "a.m4a.transcription.partial").write_text("half")
        (rec / "Calls" / "b.m4a.transcription.txt").write_text("b words\n")
        (rec / "only" / "t.m4a.transcription.txt").write_text("t words, changed\n")
        st = await Store(str(db)).open()
        try:
            ex = st.db.execute
            media = (
                (1, rec / "Calls/a.m4a", "a.m4a", T0, "KA", None, json.dumps([str(rec / "Calls/a.m4a.transcription.txt")]), 10.0),
                (2, rec / "Calls/b.m4a", "b.m4a", T0 + 60, "KB", None, None, 11.0),
                (3, rec / "Other/a.m4a", "a.m4a", T0 + 120, "KC", None, json.dumps({"txt": [str(rec / "x")]}), 12.0),
                (4, rec / "dup.m4a", "dup.m4a", T0 + 180, "KA", None, None, 13.0),       # a copy of a.m4a: not again
                (5, rec / "gone.m4a", "gone.m4a", T0 + 240, "KG", None, None, 14.0),     # not here any more
                (6, rec / "lately.m4a", "lately.m4a", T0 + 300, "KL", None, None, 15.0),  # failed a minute ago
                (7, rec / "old fail.m4a", "old fail.m4a", T0 + 360, "KO", None, None, 16.0),  # failed long ago
                (8, rec / "only/t.m4a", "t.m4a", T0 + 420, "KT", None, None, 50.0),       # copied; transcript newer
                (9, rec / "remote.m4a", "remote.m4a", T0 + 480, "KR", f"disk:{rec}/Calls/b.m4a", None, 17.0),
            )
            for mid, path, name, dated, key, remote, outs, outs_at in media:
                await ex("INSERT INTO media(id, path, name, dated, content_key, size, remote) VALUES (?, ?, ?, ?, ?, ?, ?)",
                         (mid, str(path), name, dated, key, 4000, remote))
                await ex("INSERT INTO results(media_id, kind, outputs, outputs_at) VALUES (?, 'ok', ?, ?)",
                         (mid, outs, outs_at))
            await ex("INSERT INTO copies(media_id, store, path, size, outputs_at, at, error, tries) VALUES "
                     "(6, ?, NULL, NULL, NULL, ?, 'rclone copyto: boom', 1), (7, ?, NULL, NULL, NULL, ?, 'old', 2), "
                     "(8, ?, ?, 2000, 20.0, ?, NULL, 0)",
                     (store, START - 60, store, START - 86400 * 2, store, f"{store}/2023/11/t.m4a", START - 600))
            await st.db.commit()
        finally:
            await st.close()
        # (another recording already copied to a.m4a's place: the Other/a.m4a goes beside it, renamed)

    month = time.strftime("%Y/%m", time.localtime(T0))
    conf = {"flags": {"graph_auto": False, "graph_dbpedia": "off", "db": str(db), "archive_store": store,
                      "archive_layout": "{year}/{month}/{name}"}}
    steps = [{"do": "store_of"}, {"do": "status"}, {"do": "pending"}, {"do": "pending", "limit": 2},
             {"do": "run", "limit": 2}, {"do": "status"}, {"do": "run"}, {"do": "status"}, {"do": "pending"},
             {"do": "copier_poke", "every": 0.3}, {"do": "copier_wait"}, {"do": "copier_status"},
             {"do": "copier_pause", "now": False}, {"do": "copier_status"}, {"do": "copier_stop"}]

    async def after(side):
        return {"vault": tree(vault), "copies": rows(db, "copies", "media_id, store, path, size, outputs_at, error, tries")}
    got = await play(conf, steps, setup, after)
    report("copier", got)
    print(f"       (the month folder: {month})")


# --------------------------------------------------------------------------- 3. snapshots
def blob(n, seed):
    out, h = bytearray(), hashlib.sha256(seed.encode()).digest()
    while len(out) < n:
        h = hashlib.sha256(h).digest()
        out += h
    return bytes(out[:n])


async def make_catalogue(db):
    st = await Store(str(db)).open()
    try:
        await st.db.execute("CREATE TABLE IF NOT EXISTS ballast (id INTEGER PRIMARY KEY, data BLOB)")
        for i in range(12):
            await st.db.execute("INSERT INTO ballast(data) VALUES (?)", (blob(250_000, f"b{i}"),))
        await st.db.execute("INSERT INTO media(id, path, name) VALUES (1, '/r/a.m4a', 'a.m4a')")
        await st.db.commit()
    finally:
        await st.close()
    prints = db.with_name(db.stem + ".prints")
    (prints / "runs" / "r1").mkdir(parents=True)
    c = sqlite3.connect(prints / "index.db")
    c.execute("CREATE TABLE runs (name TEXT PRIMARY KEY)")
    c.execute("INSERT INTO runs VALUES ('r1')")
    c.commit()
    c.close()
    for f, n in (("keys.u32", 1_500_000), ("posts.u64", 4000), ("bloom.u64", 64)):
        (prints / "runs" / "r1" / f).write_bytes(blob(n, f))
    (prints / "runs" / "r2").mkdir()
    (prints / "runs" / "r2" / "keys.u32").write_bytes(b"not listed")  # (a run the index doesn't name: left out)
    (prints / "log.bin").write_bytes(blob(5000, "log"))
    (prints / "write.lock").write_text("")
    rag = HOME / "lancedb"
    (rag / "t.lance" / "data").mkdir(parents=True)
    (rag / "t.lance" / "data" / "p.lance").write_bytes(blob(2_200_000, "rag"))
    (rag / "t.lance" / "_versions.manifest").write_text("v1")


def dump_db(path):
    c = sqlite3.connect(path)
    try:
        return hashlib.sha256("\n".join(c.iterdump()).encode()).hexdigest()
    finally:
        c.close()


def restored_state(db):
    """What a restore put back: the catalogue's rows (not its file: SQLite writes its own header), the indexes'
    files byte for byte."""
    out = {"catalogue": dump_db(db) if db.exists() else None}
    prints = db.with_name(db.stem + ".prints")
    out["prints index"] = dump_db(prints / "index.db") if (prints / "index.db").exists() else None
    out["prints"] = {p.relative_to(prints).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
                     for p in sorted(prints.rglob("*")) if p.is_file() and p.name != "index.db"} if prints.exists() else {}
    rag = HOME / "lancedb"
    out["rag"] = {p.relative_to(rag).as_posix(): hashlib.sha256(p.read_bytes()).hexdigest()
                  for p in sorted(rag.rglob("*")) if p.is_file()} if rag.exists() else {}
    return out


def vault_state(vault):
    """The snapshots in a place: their manifests (times aside) and every chunk, unpacked; a database's first chunk
    with the SQLite library's version (bytes 96-99) left out. (Those four bytes change what the chunk packs to, so
    its file's size, the manifests' "sent" and the manifests' own sizes aren't compared.)"""
    out = {"files": [], "manifests": [], "chunks": {}}
    first = set()
    for mf in sorted(vault.rglob("snapshots/*.json")):
        m = json.loads(mf.read_text())
        for f in m["files"]:
            if f["name"].endswith(".db") and f["chunks"]:
                first.add(f["chunks"][0])
        m["chunks_of"] = {f["name"]: len(f["chunks"]) for f in m["files"]}
        out["manifests"].append(norm({k: v for k, v in m.items() if k not in ("made", "sent")}))
    for ch in sorted(vault.rglob("chunks/*/*")):
        raw = zlib.decompress(ch.read_bytes())
        if ch.name in first:
            raw = raw[:96] + b"????" + raw[100:]
            out["chunks"][f"db first chunk {len(raw)}"] = hashlib.sha256(raw).hexdigest()
        else:
            out["chunks"][ch.name] = len(raw)
    out["chunks"] = dict(sorted(out["chunks"].items()))
    out["files"] = [f for f in tree(vault) if not any(h in f for h in first) and "/snapshots/" not in f]
    DB_FIRST.update(first)
    return out


DB_FIRST = set()  # the databases' first chunks, named by a hash that takes in SQLite's version


async def snapshots():
    db, vault = WORK / "snap" / "cat.db", WORK / "vault2"
    store = f"disk:{vault}"
    saved = {}

    async def setup():
        fresh(WORK / "snap", vault, HOME / "lancedb", HOME / "offsite.db", HOME / "cache")
        db.parent.mkdir(parents=True)
        await make_catalogue(db)

    async def change():
        c = sqlite3.connect(db)
        c.execute("UPDATE ballast SET data = ? WHERE id = 6", (blob(250_000, "changed"),))
        c.commit()
        c.close()

    async def later():
        await asyncio.sleep(1.1)  # (a snapshot's name is its second)

    conf = {"flags": {"graph_auto": False, "graph_dbpedia": "off", "db": str(db), "archive_store": store,
                      "snapshot_keep": 2, "snapshot_minutes": 60}}
    steps = [{"do": "place"}, {"do": "machine"}, {"do": "mine"}, {"do": "parts"}, {"do": "offsite_status"},
             {"do": "due"}, {"do": "listing"}, {"do": "take"}, {"do": "take"}, {"do": "due"}, change, later,
             {"do": "take"}, {"do": "listing"}, {"do": "everywhere"}, {"do": "offsite_status"}, later,
             {"do": "snap_now", "force": True}, later, {"do": "take", "force": True}, {"do": "listing"},
             {"do": "offsite_status"}, {"do": "in_use", "db": str(db)}]

    async def after(side):
        saved[side] = WORK / f"vault-{side}"
        fresh(saved[side])
        shutil.copytree(vault, saved[side])
        return {"vault": vault_state(vault), "source": restored_state(db)}
    got = await play(conf, steps, setup, after)
    report("snapshots", scrub(got))
    return saved


def scrub(got):
    """The databases' first chunks, whose bytes differ only in SQLite's version: one name on both sides; what they
    pack to (sent, and the manifests' sizes) not compared."""
    def clean(v, key=None):
        if isinstance(v, dict):
            if str(v.get("name", "")).endswith(".json") and "size" in v:
                v = {**v, "size": "SIZE"}
            return {k: ("SENT" if k == "sent" else clean(x, k)) for k, x in v.items()}
        if isinstance(v, list):
            return [clean(x) for x in v]
        return v
    for side in got.values():
        text = json.dumps(side)
        for h in DB_FIRST:
            text = text.replace(h, "DB-FIRST-CHUNK")
        side.update(clean(json.loads(text)))
    return got


async def restores(saved):
    """Each side's snapshots restored by each side: the catalogue and its indexes back as they were."""
    db = WORK / "restored" / "cat.db"
    src_db = WORK / "snap" / "cat.db"
    original = restored_state(src_db)  # (the last side's catalogue: the same rows as each side's)
    # (a snapshot leaves out the index's lock files and the runs its index doesn't name)
    original["prints"] = {k: v for k, v in original["prints"].items() if not k.endswith(".lock") and "/r2/" not in k}
    for maker in ("python", "rust"):
        place = f"disk:{WORK / 'vault-restore'}"

        async def setup(maker=maker):
            fresh(WORK / "vault-restore", WORK / "restored", HOME / "cache", *HOME.glob("lancedb*"))
            shutil.copytree(saved[maker], WORK / "vault-restore")
            db.parent.mkdir(parents=True)

        conf = {"flags": {"graph_auto": False, "graph_dbpedia": "off", "db": str(db), "archive_store": place}}
        steps = [{"do": "everywhere"}, {"do": "restore"}, {"do": "restore"}, {"do": "restore", "force": True},
                 {"do": "restore", "name": "nope", "force": True}]

        async def after(side):
            st = restored_state(db)
            return {"restored": st, "as the original": st == original,
                    "aside": sorted(norm(p.name) for p in db.parent.iterdir())}
        got = scrub(await play(conf, steps, setup, after))
        report(f"restore of {maker}'s", got)
        for side in ("python", "rust"):
            if not got[side]["after"]["as the original"]:
                FAILS.append(f"restore of {maker}'s by {side}")
                print(f"DIFFER restore of {maker}'s snapshots by {side}: not as the original")


async def main():
    if not PROBE.exists():
        raise SystemExit(f"build the probe first: {PROBE}")
    cfg = S.load({"graph_auto": False}, None)[0]
    assert ST.create(cfg, "disk", "local", {})["done"]
    print("--- layouts")
    await layouts()
    print("--- copier")
    await copier()
    print("--- snapshots")
    saved = await snapshots()
    print("--- restores")
    await restores(saved)
    print()
    if FAILS:
        print(f"{len(FAILS)} differ: {', '.join(FAILS[:20])}\n(kept: {WORK})")
        sys.exit(1)
    if os.environ.get("STORES_PARITY_KEEP"):
        print(f"(kept: {WORK})")
    else:
        shutil.rmtree(WORK, ignore_errors=True)
    print("all the same")


if __name__ == "__main__":
    asyncio.run(main())
