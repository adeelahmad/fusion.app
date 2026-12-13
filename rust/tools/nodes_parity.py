"""Unit 7's proof: rust/nodes against pytts's own nodes code.

1. ensure + publish: the triggers, the changes noted and every document a catalogue publishes (ids,
   revisions, canonical bodies), byte for byte, on the demo catalogue with every kind of document.
2. A sync between a Rust node and a Python node, each way, against the same sync between two Python
   nodes: both catalogues afterwards, every replicated table (times of now aside).
3. The active-active test of tests/test_nodes.py (edits both ways, a conflict settled the same on
   both with the losing words kept, a new recording, a rename, a claim) with one side Rust.

    cd rust/nodes && CARGO_TARGET_DIR=../app/target cargo build --release --example node_probe
    python3.11 -I rust/tools/nodes_parity.py
"""

import asyncio
import hashlib
import json
import os
import shutil
import sqlite3
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
PROBE = ROOT / "rust" / "app" / "target" / "release" / "examples" / "node_probe"
WORK = Path(tempfile.mkdtemp(prefix="nodes-parity-"))
os.environ["PYTTS_HOME"] = str(WORK / "base" / "home")
os.environ.setdefault("PYTTS_BUSY_MS", "60000")
sys.path[:0] = [str(ROOT), str(ROOT / "tests")]
START = time.time()

import demo_catalog  # noqa: E402
import pytts.settings as S  # noqa: E402
from pytts import catalog as C, nodes as N, peer as P, replicate as R  # noqa: E402
from pytts.store import Store  # noqa: E402

PA, PB = 18971, 18972
FAILS = []


def cfg(port, inbox=None):
    flags = {"node_port": port, "node_host": "127.0.0.1", "graph_auto": False, "graph_dbpedia": "off"}
    if inbox:
        flags["node_inbox"] = str(inbox)
    return S.load(flags, None)[0]


def quiet(_m):
    pass


# --------------------------------------------------------------------------- comparing catalogues
TABLES = ["media", "results", "segments", "speakers", "turns", "notes", "highlights", "fields", "field_values",
          "voices", "collections", "collection_items", "watches", "ai_docs", "line_tags", "copies", "node_docs",
          "node_dirty", "node_checkpoints", "node_claims", "node_retry", "peers", "versions", "meta"]


def norm(v):
    if isinstance(v, float) and START - 3600 < v < time.time() + 3600:
        return "NOW"
    if isinstance(v, (list, dict)):
        return [norm(x) for x in v] if isinstance(v, list) else {k: norm(x) for k, x in v.items()}
    if isinstance(v, str) and v[:1] in "[{":
        try:
            return json.dumps(norm(json.loads(v)), sort_keys=True)
        except ValueError:
            return v
    if isinstance(v, bytes):
        return "blob:" + hashlib.sha1(v).hexdigest()
    return v


def swapped(d, subs):
    """Run-specific paths made the same in a dump."""
    text = json.dumps(d)
    for a, b in subs.items():
        text = text.replace(json.dumps(str(a))[1:-1], b)
    return json.loads(text)


def dump(db):
    c = sqlite3.connect(db)
    out = {}
    for t in TABLES:
        cols = [r[1] for r in c.execute(f"PRAGMA table_info({t})")]
        if not cols:
            continue
        out[t] = [dict(zip(cols, map(norm, r))) for r in c.execute(f"SELECT * FROM {t} ORDER BY rowid")]
    out["triggers"] = sorted(c.execute("SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND name LIKE "
                                       "'node\\_%' ESCAPE '\\'").fetchall())
    c.close()
    return out


def same(what, a, b, skip=()):
    bad = []
    for t in sorted(set(a) | set(b)):
        if t in skip:
            continue
        ra, rb = a.get(t), b.get(t)
        if ra != rb:
            n = max(len(ra or []), len(rb or []))
            for i in range(n):
                x = (ra or [])[i] if i < len(ra or []) else None
                y = (rb or [])[i] if i < len(rb or []) else None
                if x != y:
                    keys = sorted(set(x or {}) | set(y or {}))
                    diff = [k for k in keys if (x or {}).get(k) != (y or {}).get(k)]
                    show = lambda r: {k: str((r or {}).get(k))[:300] for k in diff} if r else r
                    bad.append(f"  {t}[{i}] {diff}:\n    python {show(x)}\n    rust   {show(y)}")
                    break
            if len(ra or []) != len(rb or []):
                bad.append(f"  {t}: {len(ra or [])} rows (python) vs {len(rb or [])} (rust)")
    if bad:
        FAILS.append(what)
        print(f"DIFFER {what}:\n" + "\n".join(bad[:12]))
    else:
        print(f"same   {what} ({sum(len(v) for v in a.values())} rows)")


async def probe(*args, ok=True):
    p = await asyncio.create_subprocess_exec(str(PROBE), *map(str, args), stdout=asyncio.subprocess.PIPE,
                                             stderr=asyncio.subprocess.PIPE)
    out, err = await asyncio.wait_for(p.communicate(), 300)
    if ok and p.returncode != 0:
        raise RuntimeError(f"node_probe {args[0]}: {out.decode()} {err.decode()[-800:]}")
    return out.decode().strip()


# --------------------------------------------------------------------------- the catalogue
async def base():
    """The demo catalogue, with a field, notes, a highlight with a note, line tags, a collection with a voice
    rule, a watched folder, a copy in a store, a second copy of one file and one with no content key yet."""
    await demo_catalog.build(WORK / "base")
    db = WORK / "base" / "home" / "pytts.db"
    media = WORK / "base" / "media"
    shutil.copy(media / "2024-03-02 Launch planning.wav", media / "copy.wav")
    c = sqlite3.connect(db)
    q = c.execute
    fid = q("INSERT INTO fields(name, label, type, options, help, position, created) VALUES ('Topic', 'Topic', "
            "'select', '[\"home\", \"work\"]', 'what it is about', 1, 1700000000.5)").lastrowid
    q("INSERT INTO field_values(media_id, field_id, value, updated) VALUES (1, ?, 'home', 1700000001)", (fid,))
    q("INSERT INTO field_values(media_id, field_id, value, updated) VALUES (2, ?, 'work', 1700000001)", (fid,))
    hid = q("INSERT INTO highlights(media_id, idx0, off0, idx1, off1, quote, prefix, suffix, color, t0, t1, created, "
            "updated) VALUES (1, 0, 0, 0, 5, 'Tariq', '', ' sahab', 'yellow', 0.0, 1.25, 1700000002.123456, "
            "1700000002.123456)").lastrowid
    q("INSERT INTO notes(media_id, idx, t, text, created, updated, highlight_id) VALUES (1, 0, 0.0, 'a note on the "
      "mark', 1700000003.5, 1700000003.5, ?)", (hid,))
    q("INSERT INTO notes(media_id, idx, t, text, created, updated) VALUES (1, 2, 5.12345, 'Line note ü', "
      "1700000004.25, 1700000004.25)")
    q("INSERT INTO notes(media_id, idx, t, text, created, updated) VALUES (2, NULL, NULL, 'whole-file note', "
      "1700000005, 1700000005)")
    q("INSERT INTO line_tags(media_id, idx, emotion, events, lang, method) VALUES (1, 0, 'happy', 'laughter', "
      "'ur', 'demo')")
    vids = [r[0] for r in q("SELECT id FROM voices ORDER BY id LIMIT 2")]
    cid = q("INSERT INTO collections(name, description, rules, created, updated, voice_policy) VALUES ('Clients', "
            "'client talks', '{\"q\": \"Hina\"}', 1700000006.0, 1700000006.0, ?)",
            (json.dumps({"action": "transcribe", "scope": "file", "voices": "chosen", "named_only": True,
                         "chosen": vids}),)).lastrowid
    q("INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (?, 1, 'added', 1700000007)", (cid,))
    q("INSERT INTO collection_items(collection_id, media_id, how, at) VALUES (?, 4, 'rule', 1700000007)", (cid,))
    q("INSERT INTO watches(path, enabled, options, added) VALUES (?, 1, '{\"only_known_voices\": true}', "
      "1700000008)", (str(media),))
    q("INSERT INTO copies(media_id, store, path, at) VALUES (2, 'vault:main', 'calls/2.wav', 1700000009)")
    q("UPDATE media SET title = 'Planning, title set', description = 'Hina plans', chapters = '[{\"t\": 0, "
      "\"title\": \"Start\"}]', date_set = 1709000000.123456 WHERE id = 1")
    q("INSERT INTO media(path, name, ext, dir, size, duration, has_video, dated, content_key, first_seen) "
      "SELECT ?, 'copy.wav', 'wav', ?, size, duration, 0, dated, NULL, first_seen FROM media WHERE id = 1",
      (str(media / "copy.wav"), str(media)))
    q("INSERT INTO media(path, name, ext, dir, size, duration, has_video, dated, content_key, first_seen) "
      "SELECT ?, 'again.wav', 'wav', ?, size, duration, 0, dated, content_key, first_seen FROM media WHERE id = 2",
      (str(media / "again.wav"), str(media)))
    c.commit()
    c.close()
    return db


def clone(name, empty=False):
    home = WORK / name
    if empty:
        home.mkdir()
    else:
        shutil.copytree(WORK / "base" / "home", home)
    return home, home / "pytts.db"


def claim_and_gone(db):
    """After replication is set up: a claim, and a recording gone (its document goes too)."""
    c = sqlite3.connect(db)
    c.execute("INSERT INTO node_claims(fp, node, at, until) VALUES ('key-2024-04-15 Budget meeting.wav', 'NODE-X', "
              "1700000010.5, 1700021610.5)")
    c.execute("DELETE FROM media WHERE name = 'again.wav'")
    c.commit()
    c.close()


# --------------------------------------------------------------------------- 1. ensure + publish
async def publishing():
    _, py_db = clone("pub-py")
    _, rs_db = clone("pub-rs")
    st = await Store(str(py_db)).open()
    await R.ensure(st)
    await st.close()
    await probe("ensure", rs_db)
    same("ensure: tables, triggers, changes noted", dump(py_db), dump(rs_db))
    for db in (py_db, rs_db):
        claim_and_gone(db)
    st = await Store(str(py_db)).open()
    made_py = await R.publish(st, "SELF-NODE")
    again_py = await R.publish(st, "SELF-NODE")
    await st.close()
    made_rs = int(await probe("publish", rs_db, "SELF-NODE"))
    again_rs = int(await probe("publish", rs_db, "SELF-NODE"))
    print(f"{'same  ' if (made_py, again_py) == (made_rs, again_rs) else 'DIFFER'} publish counts: python "
          f"{made_py}, {again_py}; rust {made_rs}, {again_rs}")
    if (made_py, again_py) != (made_rs, again_rs):
        FAILS.append("publish counts")
    same("publish: every document, byte for byte", dump(py_db), dump(rs_db))


# --------------------------------------------------------------------------- 2. a sync each way
KA, KB = WORK / "ka", WORK / "kb"


async def pair(name):
    """A: the base catalogue; B: a new node, empty. Both trust each other (the same keys every run)."""
    ia, ib = P.Identity.load(KA), P.Identity.load(KB)
    a_home, a_db = clone(f"{name}-A")
    b_home, b_db = clone(f"{name}-B", empty=True)
    shutil.copy(KA / "node.key", a_home / "node.key")
    shutil.copy(KB / "node.key", b_home / "node.key")
    st = await Store(str(b_db)).open()
    await st.close()
    A, B = await Store(str(a_db)).open(), await Store(str(b_db)).open()
    await N.add_peer(A, ib.pubkey, "pve", [f"127.0.0.1:{PB}"], {})
    await N.add_peer(B, ia.pubkey, "mac", [f"127.0.0.1:{PA}"], {})
    return ia, ib, (a_home, a_db, A), (b_home, b_db, B)


def tidy(res):
    return json.loads(json.dumps(res)) if res is not None else None


async def sync_both(name, a_lang, b_lang):
    ia, ib, (a_home, a_db, A), (b_home, b_db, B) = await pair(name)
    server = sa = None
    if a_lang == "py":
        sa = N.NodeService(cfg(PA), A, log=quiet, ident=ia)
        await sa.listen()
    else:
        await A.close()
        server = await asyncio.create_subprocess_exec(str(PROBE), "serve", a_db, a_home, str(PA),
                                                      stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                                                      stderr=asyncio.subprocess.DEVNULL)
        await asyncio.wait_for(server.stdout.readline(), 30)
    try:
        if b_lang == "py":
            sb = N.NodeService(cfg(PB), B, log=quiet, ident=ib)
            res = await sb.sync_peer((await N.peers(B))[0])
            await sb.stop()
            await B.close()
        else:
            await B.close()
            res = json.loads(await probe("sync", b_db, b_home, ia.id))
    finally:
        if sa is not None:
            await sa.stop()
            await A.close()
        if server is not None:
            server.stdin.close()
            await asyncio.wait_for(server.wait(), 30)
    return tidy(res), dump(a_db), dump(b_db)


async def syncing():
    ref = await sync_both("pp", "py", "py")
    print("python <-> python:", {k: v for k, v in ref[0].items() if k != "address"})
    for a_lang, b_lang, what in (("py", "rs", "a Rust node takes a Python node's catalogue"),
                                 ("rs", "py", "a Python node takes a Rust node's catalogue")):
        got = await sync_both(f"{a_lang}{b_lang}", a_lang, b_lang)
        if got[0] != ref[0]:
            FAILS.append(f"{what}: result")
            print(f"DIFFER {what}: result\n    python {ref[0]}\n    rust   {got[0]}")
        same(f"{what}: the node that gave", ref[1], got[1])
        same(f"{what}: the node that took", ref[2], got[2])


# --------------------------------------------------------------------------- 3. active-active
async def active_active(rust_side):
    """tests/test_nodes.py's test_two_nodes_active_active (A, the demo catalogue, syncs with B, a new node that
    listens), with node `rust_side` Rust: "A" syncing, or "B" listening."""
    ia, ib, (a_home, a_db, A), (b_home, b_db, B) = await pair(f"aa-{rust_side}")
    server = sb = None
    sa = N.NodeService(cfg(PA), A, log=quiet, ident=ia)

    async def start_b():
        nonlocal server, sb
        if rust_side == "B":
            server = await asyncio.create_subprocess_exec(str(PROBE), "serve", b_db, b_home, str(PB),
                                                          stdin=asyncio.subprocess.PIPE,
                                                          stdout=asyncio.subprocess.PIPE,
                                                          stderr=asyncio.subprocess.DEVNULL)
            await asyncio.wait_for(server.stdout.readline(), 30)
        else:
            sb = N.NodeService(cfg(PB), B, log=quiet, ident=ib)
            await sb.listen()

    async def stop_b():
        nonlocal server, sb
        if server is not None:
            server.stdin.close()
            await asyncio.wait_for(server.wait(), 30)
            server = None
        if sb is not None:
            await sb.stop()
            sb = None

    async def sync():
        await start_b()  # (a Rust B is started for each sync: edits on B happen while it's down)
        try:
            if rust_side == "A":
                r = json.loads(await probe("sync", a_db, a_home, ib.id))
            else:
                r = await sa.sync_peer((await N.peers(A))[0])
        finally:
            await stop_b()
        assert "error" not in r, r
        return r

    async def line(store, fp, idx):
        m = await store._one("SELECT id FROM media WHERE content_key = ?", (fp,))
        return (await store._one("SELECT text FROM segments WHERE media_id = ? AND idx = ?", (m["id"], idx)))["text"]

    try:
        r = await sync()
        assert r["gave"]["take"] >= 5, r
        fps = {x["id"]: x["content_key"] for x in await A._all("SELECT id, content_key FROM media")}
        n_a = len({x["content_key"] for x in await A._all("SELECT content_key FROM media")})
        n_b = len({x["content_key"] for x in await B._all("SELECT content_key FROM media")})
        assert n_b == n_a, (n_a, n_b)
        assert (await B._one("SELECT COUNT(*) AS n FROM segments"))["n"] == (await A._one(
            "SELECT COUNT(*) AS n FROM segments WHERE media_id IN (SELECT MIN(id) FROM media GROUP BY content_key)"))["n"]
        assert {v["name"] for v in await B._all("SELECT name FROM voices")} >= {"Hina", "Ali", "Sara"}
        r = await sync()
        assert not r["gave"].get("take") and not r["took"].get("take"), r
        await C.edit_segment(A, 1, 0, "Tariq sahab aaj raat ko khana jaldi khayenge")
        await sync()
        assert await line(B, fps[1], 0) == "Tariq sahab aaj raat ko khana jaldi khayenge"
        mb = (await B._one("SELECT id FROM media WHERE content_key = ?", (fps[2],)))["id"]
        await C.edit_segment(B, mb, 0, "let's go through the budget on Monday")
        await sync()
        assert await line(A, fps[2], 0) == "let's go through the budget on Monday"
        await C.edit_segment(A, 3, 0, "version from A")
        m3 = (await B._one("SELECT id FROM media WHERE content_key = ?", (fps[3],)))["id"]
        await C.edit_segment(B, m3, 0, "version from B")
        await sync()
        await sync()
        ta, tb = await line(A, fps[3], 0), await line(B, fps[3], 0)
        assert ta == tb and ta in ("version from A", "version from B"), (ta, tb)
        lost = "version from B" if ta == "version from A" else "version from A"
        kept = await A._all("SELECT data FROM versions WHERE media_id = 3") + await B._all(
            "SELECT data FROM versions WHERE media_id = ?", (m3,))
        from pytts.versions import _unpack
        assert any(any((x.get("text") or "") == lost for x in _unpack(v["data"])) for v in kept)
        cur = await B.db.execute("INSERT INTO media(path, name, ext, dir, size, content_key) VALUES "
                                 "('/srv/rec/new.m4a', 'new.m4a', 'm4a', '/srv/rec', 10, 'fp-new')")
        await B.db.execute("INSERT INTO results(media_id, kind, status, language, updated) VALUES (?, 'ok', 'ok', "
                           "'english', 1)", (cur.lastrowid,))
        await B.db.execute("INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES (?, 0, 0, 2, 'S1', "
                           "'the zebra crossing on the node')", (cur.lastrowid,))
        await B.db.commit()
        await sync()
        m = await A._one("SELECT id, path FROM media WHERE content_key = 'fp-new'")
        assert m and m["path"].startswith("node:"), m
        res = await C.search(A, C.Query("zebra crossing"))
        assert m["id"] in {x["id"] for x in res["results"]}
        await A.rename_voice("Sara", "Sara Khan")
        await sync()
        assert await B._one("SELECT 1 FROM voices WHERE name = 'Sara Khan'")
        assert await R.claim(A, fps[4], ia.id)
        await sync()
        assert not await R.claim(B, fps[4], ib.id) and await R.claim(B, "fp-other", ib.id)
        print(f"same   active-active with {'the syncing' if rust_side == 'A' else 'the listening'} node in Rust: "
              f"edits both ways, the conflict settled on '{ta}' on both, the losing words kept, a new recording, "
              f"a rename, a claim")
    except AssertionError as e:
        FAILS.append(f"active-active, {rust_side} in Rust")
        import traceback
        traceback.print_exc()
        print(f"DIFFER active-active with {rust_side} in Rust: {e}")
    finally:
        await stop_b()
        await sa.stop()
        await A.close()
        await B.close()


# --------------------------------------------------------------------------- 4. sending recordings
def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


async def send_both(name, send_lang, recv_lang, f, folder):
    from pytts import sends as SD
    ia, ib, (a_home, a_db, A), (b_home, b_db, B) = await pair(name)
    inbox = WORK / f"{name}-inbox"
    st = f.stat()
    item = [(str(f), ib.id, "WATCH-UID", str(folder), (st.st_size, st.st_mtime_ns))]
    await SD.enqueue(A, item)
    server = sb = None
    if recv_lang == "py":
        sb = N.NodeService(cfg(PB, inbox), B, log=quiet, ident=ib)
        await sb.listen()
    else:
        await B.close()
        server = await asyncio.create_subprocess_exec(str(PROBE), "serve", b_db, b_home, str(PB), str(inbox),
                                                      stdin=asyncio.subprocess.PIPE, stdout=asyncio.subprocess.PIPE,
                                                      stderr=asyncio.subprocess.DEVNULL)
        await asyncio.wait_for(server.stdout.readline(), 30)
    try:
        if send_lang == "py":
            sa = N.NodeService(cfg(PA), A, log=quiet, ident=ia)

            class Nodes:
                async def ready(self):
                    return sa
            sender = SD.Sender(cfg(PA), Nodes(), quiet)
            first = await sender.send_all(A, await SD.pending(A))
            await SD.enqueue(A, item, again=True)
            again = await sender.send_all(A, await SD.pending(A))
            await sa.stop()
            await A.close()
        else:
            await A.close()
            first = json.loads(await probe("send", a_db, a_home))
            st2 = await Store(str(a_db)).open()
            await SD.enqueue(st2, item, again=True)
            await st2.close()
            again = json.loads(await probe("send", a_db, a_home))
    finally:
        if sb is not None:
            await sb.stop()
            await B.close()
        if server is not None:
            server.stdin.close()
            await asyncio.wait_for(server.wait(), 30)
    got = sorted((str(p.relative_to(inbox)), sha(p) if p.name != ".pytts-from.json" else p.read_text())
                 for p in inbox.rglob("*") if p.is_file())
    subs = {inbox: "<INBOX>"}
    return [first, again, got], swapped(dump(a_db), subs), swapped(dump(b_db), subs)


async def sending():
    media = WORK / "base" / "media"
    sub = media / "sub dir"
    sub.mkdir(exist_ok=True)
    f = sub / "a b (1)?.wav"
    shutil.copy(media / "2024-04-15 Budget meeting.wav", f)
    os.utime(f, ns=(1700000000123456789, 1700000000123456789))
    ref = await send_both("sendpp", "py", "py", f, media)
    print("python -> python:", ref[0][0], ref[0][1], [g[0] for g in ref[0][2]])
    for s_lang, r_lang, what in (("rs", "py", "a Rust node sends to a Python node's inbox"),
                                 ("py", "rs", "a Python node sends to a Rust node's inbox")):
        got = await send_both(f"send{s_lang}{r_lang}", s_lang, r_lang, f, media)
        if got[0] != ref[0]:
            FAILS.append(f"{what}: what was sent and what arrived")
            print(f"DIFFER {what}:\n    python {ref[0]}\n    rust   {got[0]}")
        else:
            print(f"same   {what}: the file, where it landed, its marker, sent again")
        same(f"{what}: the sender's catalogue", ref[1], got[1])
        same(f"{what}: the receiver's catalogue", ref[2], got[2])


# --------------------------------------------------------------------------- 5. the service files
async def service_files():
    import pytts.service as SV

    class Done:
        returncode, stdout, stderr = 0, "", ""
    tmp = WORK / "svc"
    tmp.mkdir()
    real_run, real_platform, real_unit, real_plist = SV.subprocess.run, sys.platform, SV.unit_path, SV.plist_path
    SV.subprocess.run = lambda *a, **k: Done()
    SV.unit_path = lambda: tmp / "pytts.service"
    SV.plist_path = lambda: tmp / "com.pytts.serve.plist"
    try:
        sys.platform = "linux"
        SV.install_service(True)
        sys.platform = "darwin"
        SV.install_service(True)
    finally:
        sys.platform, SV.subprocess.run, SV.unit_path, SV.plist_path = real_platform, real_run, real_unit, real_plist
    py = [(tmp / "pytts.service").read_text(), (tmp / "com.pytts.serve.plist").read_text()]
    rs = json.loads(await probe("service-files", S.HOME, SV.ROOT))
    for what, a, b in (("the systemd unit", py[0], rs[0]), ("the launchd plist", py[1], rs[1])):
        if a != b:
            FAILS.append(what)
            print(f"DIFFER {what}:\n--- python\n{a}\n--- rust\n{b}")
        else:
            print(f"same   {what}")


async def main():
    if not PROBE.exists():
        sys.exit(f"build the probe first: cd rust/nodes && cargo build --release --example node_probe ({PROBE})")
    P.Identity.load(KA)
    P.Identity.load(KB)
    await base()
    await publishing()
    await syncing()
    await active_active("B")
    await active_active("A")
    await sending()
    await service_files()
    if FAILS:
        sys.exit(f"{len(FAILS)} differ: {', '.join(FAILS)} (the catalogues: {WORK})")
    shutil.rmtree(WORK, ignore_errors=True)
    print("all the same")


if __name__ == "__main__":
    asyncio.run(main())
