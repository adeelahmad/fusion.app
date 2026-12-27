"""The lift's last pieces, Python's server against the Rust front door running alone (PYTTS_STANDALONE=1): exports
(the zip and what's in it), forgetting, re-processing (the files next to the recordings, waveforms, voices, AI
summaries, SenseVoice), SenseVoice on one recording, repairing lines (the fake whisper), Desktop downloads, a folder
sent to a node, the logs bundle, the graph's jobs, a recording's class changed (a run of its own), and a collection's
index (built, searched, asked). Each side has its own home and its own copy of the recordings; the fake model server
answers both. SenseVoice is a stand-in (sitecustomize), so the bridge and what's kept are what's compared.

    python3.11 rust/tools/lift_parity.py     (prints same / DIFFER per check; exit 1 on a difference)"""
import io
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import tempfile
import time
import difflib
import urllib.error
import urllib.parse
import urllib.request
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename). It's run as `pytts`
    (argv[0]), so its help and errors name the program as the original's do."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust" / "app" / "target" / "release")
WORK = Path(tempfile.mkdtemp(prefix="lift-parity-"))
PORTS = {"python": 18983, "rust": 18984}
SENSEVOICE = Path(os.environ.get("SENSEVOICE_DIR", "/home/claude/scratch/models/sensevoice"))
FAILS = []
sys.path.insert(0, str(ROOT / "tests"))
from fake_llm import FakeLLM  # noqa: E402

SITE = ''  # (nothing to stand in for: both sides hear with the real SenseVoice model, below)


def make_home(which: str) -> Path:
    home = WORK / which / "home"
    shutil.copytree(ROOT / "rust" / "fixture" / "home", home)
    for name in ("pytts.db-shm", "pytts.db-wal"):
        (home / name).unlink(missing_ok=True)
    media = WORK / which / "media"
    shutil.copytree(ROOT / "rust" / "fixture" / "media", media)
    con = sqlite3.connect(str(home / "pytts.db"))
    con.execute("UPDATE media SET path = replace(path, '/tmp/pytts-rust-fixture/media', ?), dir = ?",
                (str(media), str(media)))
    con.commit()
    con.close()
    sv = home / "models" / "sensevoice"  # the real model on both sides (sherpa-onnx 2.0.3 in each)
    sv.mkdir(parents=True)
    for f in ("model.int8.onnx", "tokens.txt"):
        (sv / f).symlink_to(SENSEVOICE / f)
    return home


def env_for(home: Path, which: str) -> dict:
    e = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))}
    e["PYTTS_WHISPER_ENGINE"] = "program"  # the fake whisper-cli, not the whisper.cpp in Fusion
    e.update(PYTTS_HOME=str(home), PYTTS_RCLONE=str(ROOT / "tests" / "bin" / "rclone"),
             PYTHONPATH=f"{WORK / 'site'}:{ROOT}", PYTTS_PYTHON=sys.executable, LANG="C.UTF-8", TZ="UTC",
             PYTTS_FRONT_DOOR="0", FUSION_BUILTIN_AI="0")
    e["PATH"] = f"{ROOT / 'tests' / 'bin'}:{e.get('PATH', '')}"
    if which == "rust":
        e["PYTTS_STANDALONE"] = "1"
    return e


def start(which: str, home: Path):
    port = PORTS[which]
    cmd = ([sys.executable, "-P", "-m", "pytts", "api", "--port", str(port)] if which == "python"
           else ["pytts", "api", "--port", str(port)])
    log = open(WORK / f"{which}.log", "w")
    p = subprocess.Popen(cmd, executable=None if which == "python" else str(RUST), env=env_for(home, which), cwd=str(WORK),
                         stdout=log, stderr=subprocess.STDOUT)
    for _ in range(600):
        time.sleep(0.1)
        tf = home / "web.token"
        if tf.is_file():
            token = tf.read_text().strip()
            try:
                call(which, "GET", "/api/info", token=token)
                return p, token
            except OSError:
                continue
    raise SystemExit(f"{which} didn't start: {(WORK / f'{which}.log').read_text()[-3000:]}")


def call(which, method, path, body=None, token="", raw=None, headers=None):
    data = raw if raw is not None else (None if body is None else json.dumps(body).encode())
    h = {"Authorization": f"Bearer {token}", "X-Pytts": "1"}
    if body is not None and raw is None:
        h["Content-Type"] = "application/json"
    h.update(headers or {})
    path = urllib.parse.quote(path, safe="/?=&%:@")
    req = urllib.request.Request(f"http://127.0.0.1:{PORTS[which]}{path}", data=data, method=method, headers=h)
    try:
        with urllib.request.urlopen(req, timeout=120) as r:
            return r.status, r.headers.get("content-type"), r.read(), r.headers
    except urllib.error.HTTPError as e:
        return e.code, e.headers.get("content-type"), e.read(), e.headers


def as_json(answer):
    status, _ctype, body, _h = answer
    try:
        return status, json.loads(body)
    except ValueError:
        return status, body


STAMP = [
    (re.compile(r"\b1(7[5-9]|8\d)\d{7}(\.\d+)?\b"), "<now>"),
    (re.compile(r"\d{8}-\d{6}"), "<stamp>"),
    (re.compile(r"\d{4}-\d{2}-\d{2} \d{2}:?\d{2}(:\d{2})?( [+-]\d{4})?"), "<when>"),
    (re.compile(r"127\.0\.0\.1:1898[34]"), "<host>"),
]


def norm(v, which):
    text = json.dumps(v, ensure_ascii=False, sort_keys=False, default=str) if not isinstance(v, str) else v
    text = text.replace(str(WORK / which), "<side>")
    for rx, to in STAMP:
        text = rx.sub(to, text)
    return text


def compare(what, a, b, keep=None):
    """Answers from both sides, as text with their own places and times taken out."""
    na, nb = norm(a, "python"), norm(b, "rust")
    if keep:
        na, nb = keep(na), keep(nb)
    if na == nb:
        print(f"same   {what}" + (f"  {na[:300]}" if os.environ.get("SHOW") else ""))
        return True
    FAILS.append(what)
    at = next((i for i, (x, y) in enumerate(zip(na, nb)) if x != y), min(len(na), len(nb)))
    print(f"DIFFER {what} (from character {at})\n  python {na[max(0, at - 300):at + 1200]}\n"
          f"  rust   {nb[max(0, at - 300):at + 1200]}")
    (WORK / f"diff-{len(FAILS)}.txt").write_text("\n".join(difflib.unified_diff(
        na.split("\\n"), nb.split("\\n"), "python", "rust", lineterm="")))
    return False


def job(which, token, answer, seconds=300):
    status, body = answer
    if status not in (200, 202) or not isinstance(body, dict) or "job" not in body:
        return {"status": "not started", "answer": body, "code": status}
    end = time.time() + seconds
    while time.time() < end:
        _, j = as_json(call(which, "GET", f"/api/jobs/{body['job']}", token=token))
        if isinstance(j, dict) and j.get("status") not in ("running", "queued", "pending", None):
            return {k: j.get(k) for k in ("kind", "title", "status", "error", "result")}
        time.sleep(0.3)
    return {"status": "timed out"}


def both(tokens, method, path, body=None, **kw):
    return {w: as_json(call(w, method, path, body, tokens[w], **kw)) for w in PORTS}


def both_jobs(tokens, method, path, body=None, seconds=300):
    started = both(tokens, method, path, body)
    out = {w: job(w, tokens[w], started[w], seconds) for w in PORTS}
    return started, out


def same_answer(what, got, keep=None):
    a, b = got["python"], got["rust"]
    if isinstance(a[1], dict) and "job" in a[1]:
        a = (a[0], {**a[1], "job": "<job>"})
    if isinstance(b[1], dict) and "job" in b[1]:
        b = (b[0], {**b[1], "job": "<job>"})
    return compare(what, a, b, keep)


# Which tags SenseVoice gives the fixture's synthetic audio (tones and noise) is borderline for the model, and the
# ONNX Runtime build sherpa-onnx is linked with (the wheel's shared library, the release's static one) tips a few of
# them; on real speech the two give the same tags (rust/tools/sensevoice_parity.py). Here: the lines heard and kept.
TAGGED = "SELECT media_id, idx, method, emotion IS NULL OR emotion != '' FROM line_tags"


def rows(which, sql, args=()):
    con = sqlite3.connect(str(WORK / which / "home" / "pytts.db"))
    try:
        return [list(r) for r in con.execute(sql, args).fetchall()]
    finally:
        con.close()


def files_of(which, sub="media", skip_audio=True):
    root = WORK / which / sub
    out = {}
    for p in sorted(root.rglob("*")):
        if p.is_file() and not (skip_audio and p.suffix in (".wav", ".mp3")):
            out[str(p.relative_to(root))] = p.read_bytes().decode("utf-8", "replace")
    return out


# --------------------------------------------------------------------------- the checks

def exports(tokens):
    body = {"ids": [1, 2, 6, 999], "formats": ["txt", "srt", "vtt", "dialog", "md", "json", "notes", "iiif", "pdf",
                                               "nope"], "audio": "wav", "title": "Lift check"}
    started, done = both_jobs(tokens, "POST", "/api/export", body)
    same_answer("export: started", started)
    drop_bytes = {w: {**done[w], "result": {k: v for k, v in (done[w].get("result") or {}).items() if k != "bytes"}}
                  for w in PORTS}
    compare("export: the job", drop_bytes["python"], drop_bytes["rust"])
    zips = {}
    for w in PORTS:
        url = (done[w].get("result") or {}).get("url")
        if not url:
            zips[w] = None
            continue
        status, ctype, data, h = call(w, "GET", url, token=tokens[w])
        zips[w] = (status, ctype, h.get("Content-Disposition"), data)
    if not all(zips.values()):
        FAILS.append("export: download")
        print("DIFFER export: download", {w: bool(z) for w, z in zips.items()})
        return
    compare("export: download headers", zips["python"][:3], zips["rust"][:3])
    entries = {}
    for w in PORTS:
        z = zipfile.ZipFile(io.BytesIO(zips[w][3]))
        entries[w] = {i.filename: z.read(i.filename) for i in z.infolist()}
    compare("export: zip entries", sorted(entries["python"]), sorted(entries["rust"]))
    for name in sorted(set(entries["python"]) & set(entries["rust"])):
        a, b = entries["python"][name], entries["rust"][name]
        if name.endswith(".pdf"):
            pages = [len(re.findall(rb"/Type\s*/Page\b", x)) for x in (a, b)]
            compare(f"export: {norm(name, 'python')} (pages)", [a[:5], pages[0]], [b[:5], pages[1]])
        elif name.endswith(".wav"):
            compare(f"export: {norm(name, 'python')} (bytes)", len(a), len(b))
        else:
            compare(f"export: {norm(name, 'python')}", a.decode("utf-8", "replace"), b.decode("utf-8", "replace"))
    # the original audio, a collection's IIIF collection, a bad audio choice
    cols = both(tokens, "POST", "/api/collections", {"name": "Lift", "description": "for the export"})
    same_answer("collection made", cols)
    for w in PORTS:
        call(w, "POST", f"/api/collections/{cols[w][1]['id']}/items", {"ids": [1, 3], "action": "add"}, tokens[w])
    for label, extra in (("original audio + a collection", {"audio": "original", "formats": ["iiif", "txt"]}),
                         ("bad audio", {"audio": "mp4"})):
        started = {w: as_json(call(w, "POST", "/api/export", {"collection": cols[w][1]["id"], "title": "Col", **extra},
                                   tokens[w])) for w in PORTS}
        same_answer(f"export ({label}): started", started)
        done = {w: job(w, tokens[w], started[w]) for w in PORTS}
        for w in PORTS:
            res = done[w].get("result") or {}
            if res.get("url"):
                _s, _c, data, _h = call(w, "GET", res["url"], token=tokens[w])
                z = zipfile.ZipFile(io.BytesIO(data))
                res["entries"] = sorted(z.namelist())
                res["collection.iiif"] = [z.read(n).decode() for n in z.namelist() if n.endswith("collection.iiif.json")]
                res.pop("bytes", None)
        compare(f"export ({label}): the job", done["python"], done["rust"])
    missing = both(tokens, "GET", "/api/exports/none.zip")
    compare("export: one that isn't there", missing["python"], missing["rust"])


def forgetting(tokens):
    compare("forget: unconfirmed", *both(tokens, "POST", "/api/forget", {"ids": [5]}).values())
    compare("forget: #5", *both(tokens, "POST", "/api/forget", {"confirm": True, "ids": [5, 999]}).values())
    compare("forget: #5 gone", *both(tokens, "GET", "/api/files/5").values())
    compare("forget: the catalogue", rows("python", "SELECT id FROM media ORDER BY id"),
            rows("rust", "SELECT id FROM media ORDER BY id"))


def reprocessing(tokens):
    for body in ({}, {"actions": ["nope"]}, {"actions": ["summary"], "ids": [1]},
                 {"actions": ["files"], "ids": [1], "prep": {"preset": "nope"}}):
        compare(f"reprocess: {json.dumps(body)}", *both(tokens, "POST", "/api/reprocess", body).values())
    for w in PORTS:  # names changed since: one recording's files are out of date
        con = sqlite3.connect(str(WORK / w / "home" / "pytts.db"))
        con.execute("UPDATE results SET names_at = 2000000000, outputs_at = 1 WHERE media_id = 2")
        con.commit()
        con.close()
    for body in ({"actions": ["files", "waveforms", "voices"], "ids": [1, 2, 3]},
                 {"actions": ["files"], "ids": [1, 2, 3], "only_stale": True},
                 {"actions": ["emotions"], "ids": [1, 3, 999]}):
        started, done = both_jobs(tokens, "POST", "/api/reprocess", body)
        same_answer(f"reprocess {body['actions']}: started", started)
        compare(f"reprocess {body['actions']}: the job", done["python"], done["rust"])
    compare("reprocess: the files written", files_of("python"), files_of("rust"))
    compare("reprocess: waveforms kept", rows("python", "SELECT media_id, n, length(data) FROM peaks ORDER BY media_id"),
            rows("rust", "SELECT media_id, n, length(data) FROM peaks ORDER BY media_id"))
    q = TAGGED + " ORDER BY media_id, idx"
    compare("reprocess: SenseVoice's lines kept", rows("python", q), rows("rust", q))


def ai(tokens, fake):
    for w in PORTS:
        call(w, "POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": fake.url, "ai_model": "fake-1",
                                          "embed_model": "fake-embed"}, tokens[w])
    started, done = both_jobs(tokens, "POST", "/api/reprocess", {"actions": ["summary"], "ids": [1, 999]})
    same_answer("reprocess summary: started", started)
    compare("reprocess summary: the job", done["python"], done["rust"])
    q = "SELECT media_id, kind, title, content, workflow, prompt, model FROM ai_docs ORDER BY id"
    compare("reprocess summary: the notes kept", rows("python", q), rows("rust", q))


def listening(tokens):
    compare("listen: not a number", *both(tokens, "POST", "/api/files/x/listen", {}).values())
    started, done = both_jobs(tokens, "POST", "/api/files/4/listen", {})
    same_answer("listen #4: started", started)
    compare("listen #4: the job", done["python"], done["rust"])
    q = TAGGED + " WHERE media_id = 4 ORDER BY idx"
    compare("listen #4: the lines kept", rows("python", q), rows("rust", q))
    started, done = both_jobs(tokens, "POST", "/api/files/999/listen", {})
    compare("listen #999: the job", done["python"], done["rust"])


def repairing(tokens):
    compare("repair: not a number", *both(tokens, "POST", "/api/files/x/repair", {}).values())
    compare("repair tools: no such tool", *both(tokens, "POST", "/api/repair/tools/install", {"tool": "x"}).values())
    compare("repair tools: none named", *both(tokens, "POST", "/api/repair/tools/install", {}).values())
    for body in ({"idxs": [0, 1, 2], "steps": ["denoise", "level", "slow"]}, {"idxs": [3], "steps": ["upscale"]}):
        started, done = both_jobs(tokens, "POST", "/api/files/1/repair", body)
        same_answer(f"repair {body}: started", started)
        compare(f"repair {body}: the job", done["python"], done["rust"])
    q = "SELECT idx, text FROM segments WHERE media_id = 1 ORDER BY idx"
    compare("repair: the lines after", rows("python", q), rows("rust", q))
    started, done = both_jobs(tokens, "POST", "/api/files/999/repair", {})
    compare("repair #999: the job", done["python"], done["rust"])


def downloads(tokens):
    for w in PORTS:
        call(w, "POST", "/api/settings", {"downloads_dir": str(WORK / w / "dl")}, tokens[w])
    compare("info (what a download of /api/info holds)", *both(tokens, "GET", "/api/info").values())
    browser = {"Cookie": "pytts_token=x"}
    compare("downloads: from a browser", *{w: as_json(call(w, "POST", "/api/downloads/save", {"url": "/api/info"},
                                                           tokens[w], headers=browser)) for w in PORTS}.values())
    for body in ({"url": "http://example.com/x"}, {"url": "/api/downloads/save"}, {"url": "/api/nope"},
                 {"url": "/api/collections"}, {"url": "/api/collections", "name": "../../about me.json"},
                 {"url": "/api/files/1/download?format=srt"}):
        compare(f"downloads: {json.dumps(body)}", *both(tokens, "POST", "/api/downloads/save", body).values())
    got = {w: as_json(call(w, "POST", "/api/downloads/save?name=pic%3F.png", None, tokens[w], raw=b"\x89PNG bytes",
                           headers={"Content-Type": "image/png"})) for w in PORTS}
    compare("downloads: bytes the page made", got["python"], got["rust"])
    compare("downloads: what's in the folder", files_of("python", "dl", False), files_of("rust", "dl", False))
    compare("downloads: show one not saved here", *both(tokens, "POST", "/api/downloads/reveal",
                                                       {"path": "/etc/hostname"}).values())


def sending(tokens):
    for w in PORTS:
        con = sqlite3.connect(str(WORK / w / "home" / "pytts.db"))
        con.commit()
        con.close()
    compare("send: no such folder", *both(tokens, "POST", "/api/watch/77/send", {}).values())
    add = {w: as_json(call(w, "POST", "/api/watch", {"path": str(WORK / w / "media")}, tokens[w])) for w in PORTS}
    compare("send: folder added", add["python"], add["rust"])
    wid = {w: add[w][1].get("id") if isinstance(add[w][1], dict) else None for w in PORTS}
    if not all(wid.values()):
        wid = {w: rows(w, "SELECT id FROM watches ORDER BY id DESC LIMIT 1")[0][0] for w in PORTS}
    compare("send: to no node", *{w: as_json(call(w, "POST", f"/api/watch/{wid[w]}/send", {}, tokens[w]))
                                  for w in PORTS}.values())
    compare("send: to a node it doesn't know", *{w: as_json(call(w, "POST", f"/api/watch/{wid[w]}/send",
                                                                  {"to": "nobody"}, tokens[w])) for w in PORTS}.values())
    me = {w: as_json(call(w, "GET", "/api/nodes", token=tokens[w]))[1] for w in PORTS}
    mine = {w: (me[w].get("self") or me[w].get("me") or {}).get("id") if isinstance(me[w], dict) else None
            for w in PORTS}
    got = {w: as_json(call(w, "POST", f"/api/watch/{wid[w]}/send", {"to": mine[w]}, tokens[w])) for w in PORTS}
    compare("send: to itself (its id)", got["python"], got["rust"])
    q = "SELECT replace(path, ?, '<media>'), size, mtime_ns FROM node_sends ORDER BY path"
    compare("send: what's queued", rows("python", q, (str(WORK / "python" / "media"),)),
            rows("rust", q, (str(WORK / "rust" / "media"),)))


def bundle(tokens):
    for w in PORTS:
        status, ctype, data, h = call(w, "GET", "/api/logs/bundle", token=tokens[w])
        z = zipfile.ZipFile(io.BytesIO(data))
        about = json.loads(z.read("about.json"))
        print(f"       logs bundle ({w}): {status} {ctype} {sorted(z.namelist())} about: {sorted(about)[:12]}")
        if status != 200 or "about.json" not in z.namelist() or not any(n.startswith("logs/") for n in z.namelist()):
            FAILS.append(f"logs bundle ({w})")
        if any(v not in ("***", "") and k in ("ai_api_key",) for k, v in about.get("settings", {}).items()):
            FAILS.append(f"logs bundle ({w}): a key shown")


def graph(tokens):
    for body in ({}, {"ids": []}):
        compare(f"graph build {body}", *both(tokens, "POST", "/api/graph/build", body).values())
    started, done = both_jobs(tokens, "POST", "/api/graph/build", {"ids": [1, 2, 3, 999]})
    same_answer("graph build: started", started)
    compare("graph build: the job", done["python"], done["rust"])
    started, done = both_jobs(tokens, "POST", "/api/graph/build", {"all": True, "force": False})
    compare("graph build all: the job", done["python"], done["rust"])
    q = "SELECT name, type FROM kg_entities ORDER BY name, type"
    compare("graph: the names", rows("python", q), rows("rust", q))
    started, done = both_jobs(tokens, "POST", "/api/graph/groups", {"seed": 3, "max_levels": 2})
    compare("graph groups: the job", done["python"], done["rust"])
    compare("graph link (DBpedia off)", *both(tokens, "POST", "/api/graph/link", {}).values())
    for path, body in (("/api/graph/ask", {"question": "Who went to Lahore?"}),
                       ("/api/graph/refine", {"ids": [1]}),
                       ("/api/graph/claims/extract", {"ids": [1, 2]})):
        started, done = both_jobs(tokens, "POST", path, body)
        same_answer(f"{path}: started", started)
        compare(f"{path}: the job", done["python"], done["rust"])
    ent = rows("python", "SELECT id FROM kg_entities ORDER BY id LIMIT 1")
    if ent and rows("rust", "SELECT id FROM kg_entities WHERE id = ?", (ent[0][0],)):
        started, done = both_jobs(tokens, "POST", f"/api/graph/entities/{ent[0][0]}/profile", {})
        compare("graph profile: the job", done["python"], done["rust"])
    grp = rows("python", "SELECT id FROM kg_groups ORDER BY id LIMIT 1")
    if grp:
        started, done = both_jobs(tokens, "POST", f"/api/graph/groups/{grp[0][0]}/summary", {})
        compare("graph group summary: the job", done["python"], done["rust"])


def class_change(tokens):
    compare("class: bad", *both(tokens, "PUT", "/api/files/6/class", {"class": "bogus"}).values())
    started, done = both_jobs(tokens, "PUT", "/api/files/6/class", {"class": "conversation"}, seconds=600)
    same_answer("class: music no more", started)
    compare("class: the run", done["python"], done["rust"])
    q = "SELECT r.kind, (SELECT COUNT(*) FROM segments s WHERE s.media_id = 6) FROM results r WHERE r.media_id = 6"
    compare("class: transcribed", rows("python", q), rows("rust", q))


def index(tokens):
    cols = both(tokens, "POST", "/api/collections", {"name": "Asked", "description": ""})
    cid = {w: cols[w][1]["id"] for w in PORTS}
    for w in PORTS:
        call(w, "POST", f"/api/collections/{cid[w]}/items", {"ids": [1, 2, 3, 4], "action": "add"}, tokens[w])
    st = {w: as_json(call(w, "GET", f"/api/collections/{cid[w]}/rag", token=tokens[w])) for w in PORTS}
    compare("index: before", st["python"], st["rust"])
    compare("index: search before it's built", *{w: as_json(call(w, "POST", f"/api/collections/{cid[w]}/rag/search",
                                                                  {"q": "Lahore"}, tokens[w])) for w in PORTS}.values())
    started = {w: as_json(call(w, "POST", f"/api/collections/{cid[w]}/rag/build", {}, tokens[w])) for w in PORTS}
    done = {w: job(w, tokens[w], started[w]) for w in PORTS}
    compare("index: built", done["python"], done["rust"])
    st = {w: as_json(call(w, "GET", f"/api/collections/{cid[w]}/rag", token=tokens[w])) for w in PORTS}
    compare("index: after", st["python"], st["rust"])
    started = {w: as_json(call(w, "POST", f"/api/collections/{cid[w]}/rag/build", {}, tokens[w])) for w in PORTS}
    done = {w: job(w, tokens[w], started[w]) for w in PORTS}
    compare("index: built again (nothing changed)", done["python"], done["rust"])
    for q in ("Lahore", "budget meeting money", "party"):
        got = {w: as_json(call(w, "POST", f"/api/collections/{cid[w]}/rag/search", {"q": q, "k": 5}, tokens[w]))
               for w in PORTS}
        # (LanceDB's scores are float32 sums: the fourth decimal may differ)
        rounded = {w: [{**p, "score": round(p["score"], 2)} for p in got[w][1]] if isinstance(got[w][1], list)
                   else got[w] for w in PORTS}
        compare(f"index: search {q!r}", rounded["python"], rounded["rust"])
    for w in PORTS:
        call(w, "POST", f"/api/collections/{cid[w]}/rag/search", {"q": ""}, tokens[w])
    compare("index: search for nothing", *{w: as_json(call(w, "POST", f"/api/collections/{cid[w]}/rag/search",
                                                            {"q": " "}, tokens[w])) for w in PORTS}.values())
    started = {w: as_json(call(w, "POST", "/api/ai/ask", {"question": "What about Lahore?", "collection_id": cid[w],
                                                          "rag": True}, tokens[w])) for w in PORTS}
    done = {w: job(w, tokens[w], started[w]) for w in PORTS}
    for w in PORTS:
        res = done[w].get("result") or {}
        for s in res.get("sources") or []:
            s["score"] = round(s.get("score") or 0, 2)
        # (passages that score the same may come in another order: LanceDB sums in float32 SIMD)
        res["sources"] = sorted(res.get("sources") or [], key=lambda s: (-s["score"], s["file_id"], s["t"]))
        res["answer"] = (res.get("answer") or "").split("\n")[0]
    compare("index: asked", done["python"], done["rust"])


def uploads(tokens):
    import random
    rnd = random.Random(5)
    big = bytes(rnd.getrandbits(8) for _ in range(3 * 1024 * 1024)) * 8  # 24 MiB, boundary-free in practice
    for w in PORTS:
        (WORK / w / "up").mkdir(exist_ok=True)
        call(w, "POST", "/api/storage/remotes", {"name": "disk", "type": "local"}, tokens[w])

    def body(b, parts, close=True):
        out = b"preamble\r\n"
        for head, data in parts:
            out += b"--" + b + b"\r\n" + head + b"\r\n\r\n" + data + b"\r\n"
        return out + (b"--" + b + b"--\r\nepilogue" if close else b"")
    b = b"lift-boundary-7"
    cases = {
        "two files, a field, a path in a name": body(b, [
            (b'Content-Disposition: form-data; name="f"; filename="a.txt"', b"hello\r\nworld"),
            (b'Content-Disposition: form-data; name="note"', b"not a file"),
            (b'Content-Disposition: form-data; name="f"; filename="../x/big.bin"\r\nContent-Type: application/octet-stream',
             big),
            (b"Content-Disposition: form-data; name=\"f\"; filename*=UTF-8''r%C3%A9sum%C3%A9.txt", b"\xc3\xa9"),
            (b'Content-Disposition: form-data; name="f"; filename=".."', b"skipped"),
        ]),
        "no closing boundary": body(b, [(b'Content-Disposition: form-data; name="f"; filename="cut.txt"', b"cut")],
                                    close=False)[:-2],
    }
    for label, raw in cases.items():
        got = {w: as_json(call(w, "POST", f"/api/storage/upload?path=disk:{WORK / w / 'up'}", None, tokens[w], raw=raw,
                               headers={"Content-Type": f"multipart/form-data; boundary={b.decode()}"})) for w in PORTS}
        compare(f"upload: {label}", got["python"], got["rust"])
    got = {w: as_json(call(w, "POST", f"/api/storage/upload?path=disk:{WORK / w / 'up'}", None, tokens[w], raw=b"x",
                           headers={"Content-Type": "multipart/form-data"})) for w in PORTS}
    compare("upload: no boundary", got["python"], got["rust"])
    for label, ct in (("not multipart", "application/json"), ("a long boundary", "multipart/form-data; boundary=" + "b" * 71)):
        got = {w: as_json(call(w, "POST", f"/api/storage/upload?path=disk:{WORK / w / 'up'}", None, tokens[w], raw=b"x",
                               headers={"Content-Type": ct})) for w in PORTS}
        compare(f"upload: {label}", got["python"], got["rust"])
    got = {w: as_json(call(w, "POST", "/api/storage/upload?path=nowhere:/x", None, tokens[w], raw=b"x",
                           headers={"Content-Type": f"multipart/form-data; boundary={b.decode()}"})) for w in PORTS}
    compare("upload: not a remote", got["python"], got["rust"])
    sums = {}
    for w in PORTS:
        import hashlib
        # (cut.txt: what a cut-off upload left depends on how soon rclone was stopped, on both sides)
        sums[w] = {str(p.relative_to(WORK / w / "up")): hashlib.sha1(p.read_bytes()).hexdigest()
                   for p in sorted((WORK / w / "up").rglob("*")) if p.is_file() and p.name != "cut.txt"}
    compare("upload: the files", sums["python"], sums["rust"])


def main():
    (WORK / "site").mkdir()
    (WORK / "site" / "sitecustomize.py").write_text(SITE)
    fake = FakeLLM()
    homes = {w: make_home(w) for w in PORTS}
    procs, tokens = [], {}
    try:
        for w in PORTS:
            p, tokens[w] = start(w, homes[w])
            procs.append(p)
        checks = (exports, forgetting, reprocessing, lambda t: ai(t, fake), listening, repairing, downloads,
                  sending, bundle, graph, class_change, index, uploads)
        wanted = sys.argv[1:]
        for check in checks:
            if wanted and getattr(check, "__name__", "ai") not in wanted:
                continue
            name = getattr(check, "__name__", "ai")
            print(f"--- {name}")
            try:
                check(tokens)
            except Exception as e:  # one check's trouble is reported, the rest go on
                FAILS.append(f"{name}: {type(e).__name__}: {e}")
                print(f"ERROR  {name}: {type(e).__name__}: {e}")
    finally:
        for p in procs:
            p.terminate()
        for p in procs:
            try:
                p.wait(10)
            except subprocess.TimeoutExpired:
                p.kill()
        fake.close() if hasattr(fake, "close") else None
    print(f"\n{len(FAILS)} difference(s)" + (": " + ", ".join(FAILS) if FAILS else ""))
    if not FAILS and not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    else:
        print("work:", WORK)
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
