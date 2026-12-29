"""The first dataset end to end (plan P8, 2026-12-02) with the real app (rust/app/target/release/fusion) on a copy of the
fixture's home, its recordings' paths pointed at copies of the fixture's media, Ali (voice 2) the owner, and Settings › AI
on a stand-in model: the protocol of P7's stand-in (rust/steps/src/tests/fake.rs) answering the dataset prompts, in
Python's standard library, since the release binary needs a live server. Invented PII is put into the copy's transcript.

- before any dataset: the GETs make no table; the built-in flow `dataset-work-tech` is listed, read-only;
- the flow over every recording: the work-and-tech ones (the budget meeting, the call about the renovation, the budget
  review) reach the review and wait; nothing the model is sent holds an original (names, e-mail, phone, card, address);
- the review queue: freezing is refused while rows wait (409); a row dropped, the rest of a recording kept (its run's
  review item approved by itself), the other recordings approved through the flows API's approve route;
- the version steps wait for the freeze (blocked on `dataset:work-tech-qa:v1`); frozen, the run finishes, the JSON
  Lines export is written; the files read back (every row's id its content's SHA-256, the rows' version digest the
  version's), the same bytes through the download route; no recording's rows in two splits; no original in the dataset
  tables or the files; the same name the same pseudonym everywhere;
- frozen again: the same digest; a new version from it, frozen: the same digest, its files the same bytes;
- another install (a home without the first's key): other pseudonyms for the same names.

No browser is started (headless Chrome looks in /tmp as it starts): the pages are checked by the web app's typecheck
and build, and what they show through the same routes here.

Run after `cargo build --release` in rust/app:
    TMPDIR=/home/claude/scratch/tmp python3 -I rust/tools/datasets_e2e.py
Its work is DATASETS_E2E_WORK, else PARITY_FIXTURES/datasets-e2e (PARITY_FIXTURES defaults to
/home/claude/scratch/fixtures), removed at the end unless KEEP=1."""
import hashlib
import http.server as hs
import json
import os
import re
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def built(release):
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust/app/target/release")
FIXTURES = Path(os.environ.get("PARITY_FIXTURES") or "/home/claude/scratch/fixtures")
WORK = Path(os.environ.get("DATASETS_E2E_WORK") or FIXTURES / "datasets-e2e")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS, PASSED = [], []
FLOW, DATASET = "dataset-work-tech", "work-tech-qa"
# invented, put into the copy's transcript: none of it may reach the model, the dataset tables or an export
INJECTED = {
    (2, 3): " — his email is khan.builds@example.com and his mobile 0412 345 678; the site is 12 Queen Street",
    (2, 4): ", it goes on the card 4111 1111 1111 1111",
}
ORIGINALS = ["khan.builds@example.com", "0412 345 678", "0412345678", "12 Queen Street", "4111 1111 1111 1111",
             "4111111111111111"]
NAMES = re.compile(r"\b(Khan|Ali|Sara|Lahore|Hina|Rashid)\b")


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    (PASSED if ok else FAILS).append(what)
    return ok


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http(method, url, body=None, headers=None, raw=False):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method, headers=dict(headers or {}))
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with OPEN.open(req, timeout=60) as r:
            got = r.read()
            return r.status, (got if raw else got.decode())
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
    except (urllib.error.URLError, ConnectionError) as e:
        return 0, str(e)


def jload(text):
    try:
        return json.loads(text)
    except (ValueError, TypeError):
        return {}


def until(what, get, ok, seconds=90, every=0.3):
    end = time.time() + seconds
    v = None
    while time.time() < end:
        v = get()
        if ok(v):
            return v
        time.sleep(every)
    check(False, f"{what} (waited {seconds}s; last: {str(v)[:400]})")
    return None


def canonical(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def row_digest(r):
    row = {k: r.get(k) for k in ("kind", "input", "output", "data", "pii")}
    row["data"] = row["data"] if isinstance(row["data"], dict) else {}
    row["pii"] = row["pii"] if isinstance(row["pii"], list) else []
    for k in ("input", "output"):
        row[k] = row[k] or ""
    return hashlib.sha256(canonical(row).encode()).hexdigest()


def version_digest(kept):
    lines = sorted(f"{d}\t{s}\n" for d, s in kept)
    return hashlib.sha256(("fusion-dataset-version/1\n" + "".join(lines)).encode()).hexdigest()


# --------------------------------------------------------------------------------------------- the stand-in model

class Model(hs.BaseHTTPRequestHandler):
    """P7's stand-in protocol (OpenAI-style streamed chat, an Ollama's /api/show) answering the dataset prompts as
    fake.rs's dataset script does: a pair per `Me:` line, scores (a question about "weak" off topic), topics."""
    seen = []
    lock = threading.Lock()
    protocol_version = "HTTP/1.1"

    def log_message(self, *a):
        pass

    def reply(self, status, body, kind="application/json"):
        data = body.encode() if isinstance(body, str) else body
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path.endswith("/api/show"):
            return self.reply(200, json.dumps({"parameters": "num_ctx 8192"}))
        self.reply(404, "{}")

    def do_POST(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n)
        with Model.lock:
            Model.seen.append(raw.decode("utf-8", "replace"))
        if self.path.endswith("/api/show"):
            return self.reply(200, json.dumps({"parameters": "num_ctx 8192"}))
        body = jload(raw)
        model = body.get("model", "")
        users = [m for m in body.get("messages", []) if m.get("role") == "user"]
        last = users[-1].get("content", "") if users else ""
        last = last if isinstance(last, str) else "".join(p.get("text", "") for p in last)
        if "question-and-answer pairs about" in last:
            m = re.search(r"Write up to (\d+) ", last)
            most = int(m.group(1)) if m else 3
            passage = last.split("Passage:\n", 1)[1] if "Passage:\n" in last else ""
            passage = passage.split("\n\nReply with only", 1)[0]
            pairs = []
            for line in passage.splitlines():
                if line.startswith("Me: ") and len(pairs) < most:
                    said = line[4:]
                    topic = " ".join(said.split()[:5])
                    pairs.append({"question": f"What did you say about {topic}?", "answer": said})
            answer = json.dumps({"pairs": pairs})
        elif "Score each question-and-answer pair" in last:
            qs = [l for l in last.splitlines() if ". Q: " in l]
            answer = json.dumps({"scores": [{"n": i + 1, "grounded": 5, "useful": 4, "on_topic": 0 if "weak" in q else 4}
                                            for i, q in enumerate(qs)]})
        elif "Which of these topics" in last:
            answer = json.dumps({"topics": [{"name": "Work and tech", "fits": True, "confidence": 90}]})
        else:
            answer = "ok"
        if not body.get("stream"):
            return self.reply(200, json.dumps({"model": model, "choices": [{"index": 0, "message": {"role": "assistant", "content": answer},
                                                                          "finish_reason": "stop"}],
                                               "usage": {"prompt_tokens": 50, "completion_tokens": 20, "total_tokens": 70}}))
        chunks = [answer[i:i + 40] for i in range(0, len(answer), 40)] or [""]
        sse = "".join("data: " + json.dumps({"model": model, "choices": [{"index": 0, "delta": {"content": c}}]}) + "\n\n" for c in chunks)
        sse += "data: " + json.dumps({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}) + "\n\n"
        sse += "data: " + json.dumps({"choices": [], "usage": {"prompt_tokens": 50, "completion_tokens": 20, "total_tokens": 70}}) + "\n\n"
        sse += "data: [DONE]\n\n"
        self.reply(200, sse, "text/event-stream")


def start_model():
    srv = hs.ThreadingHTTPServer(("127.0.0.1", free_port()), Model)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    return srv


# --------------------------------------------------------------------------------------------- the app

class App:
    def __init__(self, env, home):
        self.env, self.home, self.port, self.proc, self.token = env, home, free_port(), None, ""

    def start(self):
        log = open(self.home.parent / f"app-{self.home.name}.log", "a")
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(self.home.parent),
                                     stdout=log, stderr=subprocess.STDOUT)
        tok = self.home / "web.token"
        for _ in range(300):
            time.sleep(0.1)
            if tok.is_file():
                self.token = tok.read_text().strip()
                if self.api("GET", "/api/info")[0] == 200:
                    return
        raise SystemExit(f"the app didn't start: see {log.name}")

    def headers(self):
        return {"Authorization": f"Bearer {self.token}", "X-Fusion": "1"}

    def api(self, method, path, body=None):
        status, text = http(method, f"http://127.0.0.1:{self.port}{path}", body, self.headers())
        return status, jload(text)

    def raw(self, path):
        return http("GET", f"http://127.0.0.1:{self.port}{path}", None, self.headers(), raw=True)

    def stop(self):
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGINT)
            try:
                self.proc.wait(timeout=60)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait()


def make_home(name, model_port):
    """A copy of the fixture's home (catalogue, config with Ali the owner and the stand-in model), its media copied, the
    invented PII put into the copy's transcript."""
    home = WORK / name
    shutil.copytree(ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token", "*-wal", "*-shm"))
    media = WORK / f"{name}-media"
    media.mkdir()
    for f in (ROOT / "rust/fixture/media").iterdir():
        if f.suffix in (".wav", ".mp3"):
            shutil.copy(f, media / f.name)
    con = sqlite3.connect(home / "pytts.db")
    with con:
        for mid, path in con.execute("SELECT id, path FROM media").fetchall():
            con.execute("UPDATE media SET path = ?, dir = ? WHERE id = ?", (str(media / Path(path).name), str(media), mid))
        for (mid, idx), more in INJECTED.items():
            con.execute("UPDATE segments SET text = text || ? WHERE media_id = ? AND idx = ?", (more, mid, idx))
    con.close()
    with open(home / "config.yml", "a") as f:
        f.write(f"\ngraph_owner_names: [Ali]\nai_provider: ollama\nai_base_url: http://127.0.0.1:{model_port}/v1\n"
                "ai_model: fake-1\nai_concurrent: 2\nai_timeout: 10\nai_call_timeout: 60\n")
    (home / "flows.json").write_text(json.dumps({"classes": {"remote": {"llm:main": 2}}}) + "\n")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    tmp = os.environ.get("TMPDIR") or "/home/claude/scratch/tmp"
    env.update(PYTTS_HOME=str(home), PYTTS_CACHE=str(WORK / f"{name}-cache"), HOME=str(WORK), TZ="UTC", LANG="C.UTF-8",
               NO_PROXY="127.0.0.1,localhost", TMPDIR=tmp, TMP=tmp, TEMP=tmp)
    return home, env


def tables(home):
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    try:
        return sorted(r[0] for r in con.execute("SELECT name FROM sqlite_master WHERE type IN ('table', 'view')"))
    finally:
        con.close()


def dataset_text(home):
    """Every value of the dataset tables, as text."""
    con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
    out = []
    try:
        for t in ("datasets", "dataset_versions", "dataset_rows", "dataset_provenance", "dataset_members", "dataset_reviews",
                  "dataset_exports", "pii_rules", "onto_topics"):
            for row in con.execute(f"SELECT * FROM {t}"):
                out.extend(str(v) for v in row if v is not None)
    finally:
        con.close()
    return "\n".join(out)


def items(app, run, node=None, state=None):
    q = f"?limit=1000{'&node=' + node if node else ''}{'&state=' + state if state else ''}"
    return app.api("GET", f"/api/flows/runs/{run}/items{q}")[1].get("items") or []


def sahab_tokens(texts):
    return {m.group(1) for t in texts for m in re.finditer(r"(\[PERSON_[0-9a-f]{6}\]) sahab", t)}


# --------------------------------------------------------------------------------------------- the parts

def readers_part(app, home):
    before = tables(home)
    for path in ("/api/datasets", f"/api/datasets/{DATASET}", f"/api/datasets/{DATASET}/review", "/api/ontology/topics", "/api/flows"):
        app.api("GET", path)
    check(tables(home) == before, f"the GETs made no table ({len(before)} tables before and after)")
    status, d = app.api("GET", "/api/datasets")
    check(status == 200 and d.get("datasets") == [] and d["builtin"][0]["slug"] == DATASET, "no datasets yet; the first is offered")
    status, d = app.api("GET", "/api/flows")
    flows = {f["id"]: f for f in d.get("flows", [])}
    ds = flows.get(FLOW, {})
    check(ds.get("builtin") and ds.get("read_only") and ds.get("runs_by") is None and "live" not in ds and not ds.get("problems"),
          f"the dataset flow is built in, read-only, run by hand, without problems ({ds.get('problems')})")
    check(flows.get("transcription", {}).get("runs_by") == "watcher", "the transcription flow is still the watcher's")
    status, steps = app.api("GET", "/api/flows/steps")
    kinds = {s["kind"] for s in steps.get("steps", [])}
    want = {"data.select", "data.topics", "data.window", "data.mask", "data.pairs.llm", "data.judge", "data.filter", "data.split",
            "data.review", "data.version", "data.export.jsonl"}
    check(want <= kinds, f"the eleven dataset steps are there ({len(kinds)} steps)")


def run_part(app):
    status, r = app.api("POST", f"/api/flows/{FLOW}/runs", {"scope": {"by": "all"}})
    run = r.get("run")
    check(status == 200 and run, f"the flow starts over everything ({status} {str(r)[:200]})")
    if not run:
        return None
    waiting = until("three recordings waiting for review", lambda: items(app, run, "review", "waiting"),
                    lambda xs: len(xs) == 3, 120)
    if not waiting:
        return run
    every = items(app, run)
    running = [i for i in every if i["state"] in ("running", "ready", "retry")]
    check(not running, f"nothing else is going on ({running[:3]})")
    failed = [i for i in every if i["state"] == "failed"]
    check(not failed, f"nothing failed ({[(i['node'], i.get('error')) for i in failed][:3]})")
    with Model.lock:
        sent = list(Model.seen)
    leaked = [o for o in ORIGINALS if any(o in s for s in sent)] + sorted({m.group(1) for s in sent for m in NAMES.finditer(s)})
    check(sent and not leaked, f"the model was sent {len(sent)} requests and none held an original ({leaked})")
    return run


def review_part(app, run):
    status, q = app.api("GET", f"/api/datasets/{DATASET}/review?limit=500")
    groups, rows = q.get("groups") or [], q.get("rows") or []
    check(status == 200 and q.get("version") == 1 and q.get("waiting", 0) > 0 and len(groups) >= 2,
          f"the review queue: {q.get('waiting')} rows waiting from {len(groups)} recordings")
    shown = json.dumps(q, ensure_ascii=False)
    check(not any(o in shown for o in ORIGINALS), "the queue holds no original (a recording's own name is shown, as on its page)")
    texts = [r["input"] + "\n" + r["output"] + "\n" + (r["data"].get("context") or "") for r in rows]
    leaked = [o for o in ORIGINALS if any(o in t for t in texts)] + sorted({m.group(1) for t in texts for m in NAMES.finditer(t)})
    check(not leaked, f"no original in the rows waiting ({leaked})")
    check(any("[CARD]" in t for t in texts) and any("[PHONE_" in t for t in texts) and any("[EMAIL_" in t for t in texts)
          and any("[ADDRESS]" in t for t in texts), "the card, phone, e-mail and address are masked where they were")
    status, f = app.api("POST", f"/api/datasets/{DATASET}/versions/1/freeze", {})
    check(status == 409 and f.get("waiting") == q.get("waiting") and "wait for review" in f.get("error", ""),
          f"freezing is refused while rows wait ({status}: {f.get('error')})")
    if not rows or not groups:
        return
    first = rows[0]
    status, d = app.api("POST", f"/api/datasets/{DATASET}/review",
                        {"decisions": [{"row": first["digest"], "keep": False, "note": "not about work"}]})
    check(status == 200 and d.get("changed") == 1, f"a row dropped ({status} {d})")
    g = next((x for x in groups if x["resource"] == first["resource"]), groups[0])
    status, d = app.api("POST", f"/api/datasets/{DATASET}/review", {"rest": {"resource": g["resource"], "keep": True}})
    gate = (g.get("gate") or {}).get("item")
    check(status == 200 and d.get("decided_resources") == [g["resource"]] and (gate is None or d.get("approved") == [gate]),
          f"the rest of {g.get('recording')} kept; its run's review item approved by itself ({d.get('approved')}, gate {gate})")
    left = until("the other review items", lambda: items(app, run, "review", "waiting"), lambda xs: xs is not None and len(xs) <= 2, 30) or []
    for it in left:
        status, a = app.api("POST", f"/api/flows/runs/{run}/items/{it['id']}/approve", {"ok": True})
        check(status == 200 and a.get("approved") is True, f"review item {it['id']} approved through the flows API")


def freeze_part(app, run, home):
    blocked = until("the version steps waiting for the freeze", lambda: items(app, run, "freeze", "blocked"), lambda xs: len(xs) == 3, 60)
    if blocked:
        f = blocked[0].get("failure") or {}
        check(f.get("needs") == f"dataset:{DATASET}:v1" and "Datasets page" in (blocked[0].get("error") or ""),
              f"they wait on the freeze, saying where to do it ({f}, {blocked[0].get('error')})")
    status, q = app.api("GET", f"/api/datasets/{DATASET}/review")
    check(status == 200 and q.get("waiting") == 0, "nothing waits for review now")
    status, fr = app.api("POST", f"/api/datasets/{DATASET}/versions/1/freeze", {})
    digest = fr.get("digest")
    check(status == 200 and digest and fr.get("already") is False and fr["counts"]["review"] == 0 and fr["counts"]["dropped"] >= 1,
          f"version 1 frozen: {fr.get('counts')} {str(digest)[:12]}")
    done = until("the run to finish", lambda: app.api("GET", f"/api/flows/runs/{run}")[1].get("run", {}).get("state"),
                 lambda s: s in ("done", "failed", "cancelled"), 90)
    check(done == "done", f"the run finished ({done})")
    js = items(app, run, "jsonl")
    check(len([i for i in js if i["state"] == "done"]) == 3, f"the export step ran for each recording ({[i['state'] for i in js]})")
    status, v = app.api("GET", f"/api/datasets/{DATASET}/versions/1")
    ex = [e for e in v.get("version", {}).get("exports", []) if e["state"] == "done"]
    check(status == 200 and v["version"].get("checked") is True and len(ex) == 1, f"one export, the digest checked ({len(ex)})")
    if not ex:
        return digest, []
    files = ex[0]["files"]
    folder = home / "datasets" / DATASET / "v1"
    kept, by_recording, all_text, wrong = [], {}, [], []
    for fi in files:
        data = (folder / fi["name"]).read_bytes()
        status, got = app.raw(f"/api/datasets/{DATASET}/versions/1/exports/jsonl/{fi['name']}")
        check(status == 200 and got == data, f"{fi['name']} downloads as written ({len(data)} bytes)")
        check(hashlib.sha256(data).hexdigest() == fi["sha256"], f"{fi['name']}'s SHA-256 is the export's")
        for line in data.decode().splitlines():
            r = json.loads(line)
            if row_digest(r) != r["id"]:
                wrong.append(r["id"][:12])
            kept.append((r["id"], r["split"]))
            for s in r.get("source") or []:
                by_recording.setdefault(s.get("recording"), set()).add(r["split"])
            all_text.append(line)
    check(kept and not wrong, f"every exported row's id is its content's SHA-256, worked out here ({len(kept)} rows; wrong: {wrong})")
    check(version_digest(kept) == digest, f"the files' rows give the version's digest ({len(kept)} rows)")
    check(len(kept) == fr["counts"]["kept"], "every kept row is exported, once")
    check(by_recording and all(len(s) == 1 for s in by_recording.values()), f"no recording's rows in two splits ({by_recording})")
    manifest = json.loads((folder / "manifest.json").read_text())
    check(manifest.get("digest") == digest and manifest.get("version") == 1, "the manifest names the version and its digest")
    joined = "\n".join(all_text)
    leaked = [o for o in ORIGINALS if o in joined] + sorted({m.group(1) for m in NAMES.finditer(joined)})
    check(not leaked, f"no original in the files ({leaked})")
    stored = dataset_text(home)
    leaked = [o for o in ORIGINALS if o in stored] + sorted({m.group(1) for m in NAMES.finditer(stored)})
    check(not leaked, f"no original in the dataset tables ({leaked})")
    key = (home / "datasets.key").read_text().strip()
    check(len(key) == 64 and key not in stored and key not in joined and (home / "datasets.key").stat().st_mode & 0o777 == 0o600,
          "the pseudonyms' key is in the home only, owner-only")
    tokens = sahab_tokens(all_text)
    check(len(tokens) == 1, f"the same name is the same pseudonym everywhere ({tokens})")
    return digest, files


def versions_part(app, digest, files, home):
    status, again = app.api("POST", f"/api/datasets/{DATASET}/versions/1/freeze", {})
    check(status == 200 and again.get("already") is True and again.get("digest") == digest, "frozen again: the same digest")
    status, nv = app.api("POST", f"/api/datasets/{DATASET}/versions", {})
    check(status == 200 and nv.get("version", {}).get("version") == 2 and nv["version"]["state"] == "draft", "a new version from 1, a draft")
    status, dup = app.api("POST", f"/api/datasets/{DATASET}/versions", {})
    check(status == 409, f"one draft at a time ({status})")
    status, f2 = app.api("POST", f"/api/datasets/{DATASET}/versions/2/freeze", {})
    check(status == 200 and f2.get("digest") == digest, "version 2, the same rows frozen: the same digest")
    status, e2 = app.api("POST", f"/api/datasets/{DATASET}/versions/2/export", {"format": "jsonl"})
    same = {f["name"]: f["sha256"] for f in files} == {f["name"]: f["sha256"] for f in e2.get("export", {}).get("files", [])}
    check(status == 200 and same, "its export is the same bytes, file for file")
    status, d = app.api("PATCH", f"/api/datasets/{DATASET}", {"slug": "renamed"})
    check(status == 400 and "never changes" in d.get("error", ""), "a dataset's name in addresses never changes")
    status, rows = app.api("GET", f"/api/datasets/{DATASET}/versions/2/rows?state=kept&limit=500")
    check(status == 200 and len(rows.get("rows", [])) == f2["counts"]["kept"], "version 2's kept rows are listed")
    status, dec = app.api("GET", f"/api/datasets/{DATASET}/decisions")
    bys = {x["by"] for x in dec.get("decisions", [])}
    check(status == 200 and {"owner", "gate"} <= bys, f"the decisions say who decided ({sorted(bys)})")


def other_install_part(first_tokens, model_port):
    home, env = make_home("home2", model_port)
    app = App(env, home)
    app.start()
    try:
        status, r = app.api("POST", f"/api/flows/{FLOW}/runs", {"scope": {"by": "ids", "ids": ["m2"]}})
        run = r.get("run")
        until("the other install's review", lambda: items(app, run, "review", "waiting"), lambda xs: len(xs) == 1, 90)
        status, q = app.api("GET", f"/api/datasets/{DATASET}/review?limit=500")
        tokens = sahab_tokens([(x["data"].get("context") or "") for x in q.get("rows", [])])
        check(len(tokens) == 1 and first_tokens and tokens.isdisjoint(first_tokens),
              f"another install: other pseudonyms for the same name ({tokens} vs {first_tokens})")
        app.api("POST", f"/api/flows/runs/{run}/cancel")
    finally:
        app.stop()


def main():
    if not RUST.is_file():
        raise SystemExit(f"build the app first: {RUST}")
    tmp = os.environ.get("TMPDIR", "")
    if not tmp or tmp.startswith("/tmp"):
        raise SystemExit("set TMPDIR to a folder outside /tmp (/home/claude/scratch/tmp)")
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    model = start_model()
    home, env = make_home("home", model.server_address[1])
    app = App(env, home)
    app.start()
    first_tokens = set()
    try:
        readers_part(app, home)
        run = run_part(app)
        if run:
            review_part(app, run)
            digest, files = freeze_part(app, run, home)
            first_tokens = sahab_tokens([p.read_text() for p in (home / "datasets" / DATASET / "v1").glob("*.jsonl")])
            if digest:
                versions_part(app, digest, files, home)
    finally:
        app.stop()
    other_install_part(first_tokens, model.server_address[1])
    model.shutdown()
    print(f"\n{len(PASSED)} passed, {len(FAILS)} failed")
    for f in FAILS:
        print("  FAIL", f)
    if not FAILS and not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
