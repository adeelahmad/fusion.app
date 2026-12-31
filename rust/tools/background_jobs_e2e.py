"""Long actions run in the background (Jobs in the header), on the real binary and the web app, with screenshots.

On a copy of the HTTP fixture (invented recordings, never real data) gathered in a collection, Re-process with
"Write AI summaries" runs against a slow stand-in chat model on 127.0.0.1. Checked:
- Start closes the dialog at once (the work goes on as a job) and says so (screenshot 1-started);
- the header's Jobs button says 1 running; its list shows the job, what it's doing, its progress and Stop (2-jobs);
- GET /api/jobs gives the job's `progress` and `now`;
- the page can be used meanwhile: another page opens while it runs;
- Stop in the Jobs list stops it (status cancelled);
- a second run (waveforms only) ends with a message saying what it did (3-done);
- System's background work list shows both (4-system).

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/background_jobs_e2e.py

Needs Python Playwright and Chromium (/opt/pw-browsers/chromium). Screenshots in its work folder (BACKGROUND_JOBS_WORK,
else PARITY_FIXTURES/background-jobs-e2e), removed at the end unless KEEP=1."""
import json
import os
import re
import shutil
import sqlite3
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("BACKGROUND_JOBS_WORK") or base.FIXTURES / "background-jobs-e2e")
check, until = base.check, base.until
SLOW = 4.0  # seconds the stand-in model takes over each answer


class Model(BaseHTTPRequestHandler):
    """A slow stand-in chat model: a short summary after SLOW seconds."""

    def log_message(self, *a):
        pass

    def do_GET(self):
        self.answer({"data": [{"id": "stand-in"}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        time.sleep(SLOW)
        self.answer({"id": "x", "object": "chat.completion", "model": body.get("model", "stand-in"),
                     "choices": [{"index": 0, "finish_reason": "stop",
                                  "message": {"role": "assistant", "content": "A short talk about the weekend plans."}}],
                     "usage": {"prompt_tokens": 100, "completion_tokens": 20}})

    def answer(self, d):
        b = json.dumps(d).encode()
        try:
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(b)))
            self.end_headers()
            self.wfile.write(b)
        except OSError:
            pass  # (a stopped job's call went away)


def jobs(app):
    st, rows = app.api("GET", "/api/jobs")
    return rows if st == 200 and isinstance(rows, list) else []


def browser(app, env, work, cid):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
                               "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)
    shots = work / "shots"
    shots.mkdir(exist_ok=True)
    try:
        def answers():
            try:
                return base.http("GET", site + "/")[0]
            except OSError:
                return None
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{site}/collections/{cid}")
            page.get_by_role("tab", name="Recordings").click()
            try:
                page.locator("table.fu-rtable").first.wait_for(timeout=30000)
            except Exception:
                page.screenshot(path=str(shots / "0-fail.png"))
                raise
            page.wait_for_timeout(800)
            check(page.get_by_role("button", name=re.compile(r"^Jobs, \d+ running")).count() == 0, "Jobs says nothing is running")
            page.get_by_role("checkbox", name="Select every recording on this page").first.click(force=True)
            page.get_by_role("region", name="Selected recordings").get_by_role("button", name="Re-process").click()
            dialog = page.get_by_role("dialog")
            dialog.wait_for(timeout=10000)
            dialog.get_by_text("It runs in the background").wait_for(timeout=5000)
            # just AI summaries (slow) this time
            for label in ("Rewrite the files next to them", "Match voices again"):
                dialog.get_by_role("checkbox", name=re.compile(label)).uncheck(force=True)
            dialog.get_by_role("checkbox", name=re.compile("Write AI summaries")).check(force=True)
            started = time.time()
            dialog.get_by_role("button", name="Start").click()
            dialog.wait_for(state="detached", timeout=5000)
            check(time.time() - started < 5, f"Start closes the dialog at once ({time.time() - started:.1f} s)")
            page.get_by_text(re.compile(r"Re-processing \d+ recordings: running in the background")).wait_for(timeout=5000)
            jobs_btn = page.get_by_role("button", name=re.compile(r"^Jobs, 1 running"))
            jobs_btn.wait_for(timeout=10000)
            check(True, "the header's Jobs button says 1 running")
            page.wait_for_timeout(500)
            page.screenshot(path=str(shots / "1-started.png"))

            # the API: progress and now
            row = until("the job has progress", lambda: next((j for j in jobs(app) if j["kind"] == "reprocess"
                                                               or j["title"].startswith("Re-process")), None),
                        lambda j: j and j.get("progress"), 40)
            check(bool(row and row.get("progress") and row["progress"]["total"] >= 5),
                  f"GET /api/jobs gives the job's progress ({row and row.get('progress')})")
            check(bool(row and row.get("now")), f"and what it's doing now ({row and row.get('now')!r})")
            check(row and row["status"] == "running", "it is still running")

            jobs_btn.click()
            pop = page.get_by_role("region", name="Jobs")
            pop.wait_for(timeout=5000)
            item = pop.get_by_role("listitem").first
            item.get_by_text(re.compile(r"\d+ of \d+")).wait_for(timeout=15000)
            check(item.get_by_role("button", name="Stop").count() == 1, "the job in the list has Stop")
            page.wait_for_timeout(500)
            page.screenshot(path=str(shots / "2-jobs.png"))
            page.keyboard.press("Escape")

            # keep working meanwhile
            page.goto(f"{site}/people?view=table")
            page.wait_for_load_state("networkidle")
            check(page.get_by_role("button", name=re.compile(r"^Jobs, 1 running")).count() == 1,
                  "another page opens and the job still shows under Jobs")
            page.get_by_role("button", name=re.compile(r"^Jobs")).click()
            page.get_by_role("region", name="Jobs").get_by_role("button", name="Stop").first.click()
            st = until("Stop stops it", lambda: (row and app.api("GET", f"/api/jobs/{row['id']}")[1] or {}).get("status"),
                       lambda s: s != "running", 30)
            check(st == "cancelled", f"Stop in the Jobs list stops it ({st})")
            page.keyboard.press("Escape")

            # a quick one: ends with what it did
            page.goto(f"{site}/collections/{cid}")
            page.get_by_role("tab", name="Recordings").click()
            page.locator("table.fu-rtable").first.wait_for(timeout=30000)
            page.get_by_role("checkbox", name="Select every recording on this page").first.click(force=True)
            page.get_by_role("region", name="Selected recordings").get_by_role("button", name="Re-process").click()
            dialog = page.get_by_role("dialog")
            dialog.wait_for(timeout=10000)
            for label in ("Rewrite the files next to them", "Match voices again"):
                dialog.get_by_role("checkbox", name=re.compile(label)).uncheck(force=True)
            dialog.get_by_role("checkbox", name=re.compile("Make waveforms")).check(force=True)
            dialog.get_by_role("button", name="Start").click()
            dialog.wait_for(state="detached", timeout=5000)
            page.get_by_text(re.compile(r"Re-processed: .*waveform")).wait_for(timeout=60000)
            check(True, "a message says when it ends and what it did")
            page.get_by_role("button", name=re.compile(r"^Jobs")).click()
            page.get_by_role("region", name="Jobs").get_by_text("Done").first.wait_for(timeout=5000)
            page.wait_for_timeout(400)
            page.screenshot(path=str(shots / "3-done.png"))
            page.keyboard.press("Escape")

            page.goto(f"{site}/system")
            page.get_by_text(re.compile(r"^Re-process \d+ recordings$")).first.wait_for(timeout=20000)
            page.get_by_text(re.compile(r"^Re-process \d+ recordings$")).first.scroll_into_view_if_needed()
            page.wait_for_timeout(400)
            page.screenshot(path=str(shots / "4-system.png"))
            check(not errors, f"no errors on the page ({errors[:4]})")
            b.close()
    finally:
        web.terminate()
        web.wait(timeout=30)


def main():
    if not base.RUST.is_file():
        raise SystemExit(f"build the app first: {base.RUST}")
    if base.WORK.exists():
        shutil.rmtree(base.WORK)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    srv = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    app = base.App(env, home)
    app.start()
    try:
        st, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_model": "stand-in", "ai_retries": 0,
                                                  "ai_base_url": f"http://127.0.0.1:{srv.server_address[1]}/v1"})
        check(st == 200, f"the AI settings saved ({st})")
        ids = [r[0] for r in sqlite3.connect(home / "pytts.db").execute("SELECT id FROM media ORDER BY id")]
        st, col = app.api("POST", "/api/collections", {"ids": ids, "name": "Interviews"})
        check(st == 200 and col.get("id"), f"a collection of the fixture's recordings ({st})")
        browser(app, env, base.WORK, col["id"])
    finally:
        app.stop()
        srv.shutdown()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
