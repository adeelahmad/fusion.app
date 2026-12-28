"""Actions on screen end to end (unit SC.5, ADR-054) with the real app (rust/app/target/release/fusion) on a copy of the
fixture's home: an invented screen recording (one window, its text changing half way) put in a watched folder gets its
keyframes and their text; then the built-in flow `video-actions`, run by hand, asks a stand-in vision model (an
OpenAI-style server here, as Settings › AI's local model) about each pair of keyframes, with both pictures. Checks:
the model got two pictures and the text read on them; each pair's actions are kept under the later keyframe; and
"cmd+s" is found by search, at that frame's time.

Run after `cargo build --release` in rust/app, with the OCR models and a whisper file (see video_import_e2e.py):
    TMPDIR=$HOME/scratch/tmp FUSION_TEST_OCRS_DIR=... FUSION_TEST_WHISPER=... python3 -I rust/tools/video_actions_e2e.py
Its work is VIDEO_ACTIONS_E2E_WORK, else PARITY_FIXTURES/video-actions-e2e, removed at the end unless KEEP=1."""
import http.server
import json
import os
import shutil
import sqlite3
import subprocess
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402

base.WORK = Path(os.environ.get("VIDEO_ACTIONS_E2E_WORK") or base.FIXTURES / "video-actions-e2e")
check, until = base.check, base.until
ASKED = []


class Model(http.server.BaseHTTPRequestHandler):
    """A vision model stand-in: OpenAI's streamed chat completions; with two pictures it says the file was saved."""

    def log_message(self, *a):
        pass

    def do_GET(self):
        body = json.dumps({"data": [{"id": "vl-1"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        ASKED.append(req)
        parts = [p for m in req.get("messages", []) if isinstance(m.get("content"), list) for p in m["content"]]
        pictures = sum(1 for p in parts if p.get("type") == "image_url")
        answer = {"changed": "The invoice number was typed and the file saved", "app": "Numbers",
                  "actions": [{"type": "type", "text": "4721", "target": "Invoice"}, {"type": "key", "keys": "cmd+s"}]}
        if pictures != 2:
            answer = {"changed": f"saw {pictures} pictures", "actions": []}
        text = json.dumps(answer)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for i in range(0, len(text), 16):
            chunk = {"model": "vl-1", "choices": [{"index": 0, "delta": {"content": text[i:i + 16]}}]}
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b'data: {"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}\n\n')
        self.wfile.write(b"data: [DONE]\n\n")


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    whisper, ocrs = os.environ.get("FUSION_TEST_WHISPER"), os.environ.get("FUSION_TEST_OCRS_DIR")
    if not (whisper and ocrs and base.FONT.is_file()):
        raise SystemExit("needs FUSION_TEST_WHISPER, FUSION_TEST_OCRS_DIR and the Carlito font")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", base.free_port()), Model)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    home, env = base.make_home()
    with open(home / "config.yml", "a") as f:
        f.write(f"model: {whisper}\nai_provider: ollama\nai_base_url: http://127.0.0.1:{server.server_port}/v1\n"
                "ai_model: vl-1\n")
    folder = base.WORK / "recordings"
    folder.mkdir()
    font = base.FONT
    draw = ("drawbox=x=0:y=160:w=640:h=200:color=navy:t=fill:enable='gte(t,4)',"
            f"drawtext=fontfile={font}:text='Invoice draft':fontsize=40:x=40:y=60:enable='lt(t,4)',"
            f"drawtext=fontfile={font}:text='Invoice 4721 saved':fontsize=40:x=40:y=60:enable='gte(t,4)'")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "color=c=white:size=640x360:rate=2:duration=8",
                    "-vf", draw, "-c:v", "libx264", "-pix_fmt", "yuv420p", str(folder / "filing.mp4")], check=True)
    app = base.App(env, home)
    app.start()
    try:
        app.api("POST", "/api/watch", {"path": str(folder)})
        app.api("POST", "/api/watch/scan", {})

        def video():
            con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
            try:
                return con.execute("SELECT r.id FROM resources r JOIN media m ON m.id = r.media_id "
                                   "WHERE m.path LIKE '%filing.mp4'").fetchone()
            except sqlite3.OperationalError:
                return None
            finally:
                con.close()
        row = until("the video catalogued", video, lambda r: r is not None, 300)
        check(row is not None, "the recording is catalogued")
        if row is None:
            return
        rid = row[0]

        def frames():
            st, v = app.api("GET", f"/api/resources/x{rid}/frames")
            return v.get("frames", []) if st == 200 and isinstance(v, dict) else []
        fr = until("two keyframes with text", frames, lambda f: len(f) >= 2 and all(x.get("text") for x in f), 240)
        check(len(fr) >= 2, f"two keyframes, with the text read on them ({len(fr)})")
        st, f = app.api("GET", "/api/flows/video-actions")
        check(st == 200 and f["flow"]["triggers"] == ["manual"], "the built-in flow video-actions is there, run by hand")
        st, run = app.api("POST", "/api/flows/video-actions/runs", {"scope": {"by": "ids", "ids": [f"x{rid}"]}})
        check(st == 200 and run.get("run"), f"started ({st}: {str(run)[:200]})")
        rs = until("the run done", lambda: app.api("GET", f"/api/flows/runs/{run.get('run')}")[1],
                   lambda r: isinstance(r, dict) and (r.get("run") or r).get("state") in ("done", "failed", "partial"), 240)
        state = (rs.get("run") or rs).get("state") if isinstance(rs, dict) else None
        check(state == "done", f"the run is done ({state})")
        pics = [sum(1 for m in a.get("messages", []) if isinstance(m.get("content"), list)
                    for p in m["content"] if p.get("type") == "image_url") for a in ASKED]
        pics = [n for n in pics if n]  # other steps ask the same server about words only
        check(len(pics) >= 1 and all(n == 2 for n in pics), f"the model was shown both pictures of each pair ({pics})")
        said = json.dumps(ASKED)
        check("Invoice draft" in said and "4721" in said, "and the text read on them")
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        n = con.execute("SELECT COUNT(*) FROM derivatives a JOIN derivatives k ON k.id = a.parent_id "
                        "WHERE a.kind = 'actions' AND k.kind = 'keyframe' AND a.resource_id = ?", (rid,)).fetchone()[0]
        con.close()
        check(n >= 1, f"each pair's actions are kept under its later keyframe ({n})")
        st, v = app.api("GET", "/api/resources/search?q=cmd")
        hits = [h for h in (v.get("hits", v.get("results", [])) if st == 200 else []) if h.get("text_kind") == "actions"]
        check(len(hits) >= 1 and hits[0].get("t0") is not None, f"'cmd+s' is found by search at its time ({len(hits)})")

        # SC.6: the person labels the task, checks a step (correcting it), and the reviewed steps become rows
        st, t = app.api("PUT", f"/api/resources/x{rid}/task", {"task": "File invoice 4721"})
        check(st == 200 and t.get("task") == "File invoice 4721", f"the session's task is labelled ({st})")
        st, page = app.api("GET", f"/api/resources/x{rid}/actions")
        pairs = page.get("pairs", []) if st == 200 else []
        check(len(pairs) >= 1 and pairs[0]["reviewed"] is None and pairs[0]["from"]["url"], "the steps are listed with both frames, unchecked")
        if pairs:
            key = pairs[0]["key"]
            st, _ = app.api("PUT", f"/api/resources/x{rid}/actions/{key}",
                            {"changed": "Typed the number and saved", "actions": [{"type": "type", "text": "4721", "target": "Invoice"},
                                                                                   {"type": "key", "keys": "cmd+enter"}]})
            st2, page = app.api("GET", f"/api/resources/x{rid}/actions")
            p = page["pairs"][0]
            check(st == 200 and page.get("reviewed") == 1 and p["final"]["items"][1]["keys"] == "cmd+enter"
                  and p["inferred"]["items"][1]["keys"] == "cmd+s", "a step corrected: the person's version kept beside the guess")
            st, run = app.api("POST", "/api/flows/dataset-screen-actions/runs", {"scope": {"by": "ids", "ids": [f"x{rid}"]}})
            check(st == 200 and run.get("run"), f"the actions dataset flow started ({st})")
            q = until("rows waiting for review", lambda: app.api("GET", "/api/datasets/screen-actions/review")[1],
                      lambda v: isinstance(v, dict) and v.get("waiting", 0) >= 1, 120)
            rows = q.get("rows", []) if isinstance(q, dict) else []
            text = json.dumps(rows)
            check(len(rows) == 1 and "computer.action" in text and "File invoice 4721" in text and "cmd+enter" in text
                  and "images/" in text, f"one row per checked step: task, screen and corrected actions ({len(rows)})")
    finally:
        app.stop()
        server.shutdown()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
