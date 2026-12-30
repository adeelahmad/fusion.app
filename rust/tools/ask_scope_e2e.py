"""The collection and recording chats on Ask (2026-12-02), end to end with the real app (rust/app/target/release/fusion)
on a copy of the fixture's home and the stand-in model (tests/fake_llm.py): a question asked within a collection and
one within a recording each make a conversation that is theirs (listed with them, not with Ask's own, its settings
saying whose it is), answered from their recordings; then, when Playwright is there (python3's), the two pages in
headless Chrome: the collection's Ask tab and the recording's Chat tab show Ask's panel (its sources and settings, the
prompt's hint), a question asked there is answered and listed, and nothing goes wrong on the page.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/ask_scope_e2e.py
Its work is rust/app/target/ask-scope-e2e (or ASK_SCOPE_E2E_WORK), removed at the end unless KEEP=1."""
import json
import os
import shutil
import signal
import socket
import sqlite3
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CHROME = os.environ.get("CHROME") or ("/usr/bin/google-chrome" if sys.platform != "darwin" else
                                       "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")


def built(release):
    """The app as built: fusion (ADR-026), else pytts (a build from before the rename)."""
    for name in ("fusion", "pytts"):
        if (release / name).is_file():
            return release / name
    return release / "fusion"


RUST = built(ROOT / "rust/app/target/release")
sys.path.insert(0, str(ROOT / "tests"))
from fake_llm import FakeLLM  # noqa: E402

WORK = Path(os.environ.get("ASK_SCOPE_E2E_WORK") or ROOT / "rust/app/target/ask-scope-e2e")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS = []


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    if not ok:
        FAILS.append(what)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http(method, url, body=None, headers=None):
    data = None if body is None else json.dumps(body).encode()
    req = urllib.request.Request(url, data=data, method=method, headers=dict(headers or {}))
    if data is not None:
        req.add_header("Content-Type", "application/json")
    try:
        with OPEN.open(req, timeout=60) as r:
            return r.status, r.read().decode()
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode()
    except (urllib.error.URLError, ConnectionError) as e:
        return 0, str(e)


def jload(text):
    try:
        return json.loads(text)
    except ValueError:
        return {}


def wait(what, ok, seconds=60):
    end = time.time() + seconds
    while time.time() < end:
        v = ok()
        if v:
            return v
        time.sleep(0.25)
    check(False, f"{what} (waited {seconds}s)")
    return None


class App:
    def __init__(self, env):
        self.env, self.port, self.proc, self.token = env, free_port(), None, ""

    def start(self):
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(WORK),
                                     stdout=open(WORK / "app.log", "a"), stderr=subprocess.STDOUT)
        tok = WORK / "home" / "web.token"
        for _ in range(300):
            time.sleep(0.1)
            if tok.is_file():
                self.token = tok.read_text().strip()
                if self.api("GET", "/api/info")[0] == 200:
                    return
        raise SystemExit("the app didn't start: see app.log")

    def api(self, method, path, body=None):
        status, text = http(method, f"http://127.0.0.1:{self.port}{path}", body,
                            {"Authorization": f"Bearer {self.token}", "X-Pytts": "1"})
        return status, jload(text)

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def asked(app, body):
    """POST /api/ask, followed to the end: (its chat id, the run as it ended)."""
    status, r = app.api("POST", "/api/ask", body)
    if status != 200 or not r.get("run"):
        check(False, f"POST /api/ask {body}: {status} {r}")
        return None, {}
    done = wait("the question answered",
                lambda: (lambda x: x if x.get("status") in ("done", "failed", "stopped") else None)(
                    app.api("GET", f"/api/ask/runs/{r['run']}")[1]), 120)
    return r.get("chat_id"), done or {}


def api_part(app, cid, cname, mid):
    ids = lambda q: [c.get("id") for c in app.api("GET", f"/api/chats{q}")[1] or []]
    chat, run = asked(app, {"question": "What did they say about the budget?", "collection_id": cid})
    check(run.get("status") == "done" and bool((run.get("answer") or run.get("result", {}).get("answer") or "").strip()),
          f"a question within the collection is answered ({run.get('status')})")
    check(chat in ids(f"?collection={cid}"), f"the collection's conversation is listed with it ({chat})")
    check(chat not in ids(""), "... and not with Ask's own")
    s = app.api("GET", f"/api/ask/chats/{chat}/settings")[1]
    check((s.get("scope") or {}).get("collection_id") == cid, f"its settings say it is {cname}'s ({s.get('scope')})")
    # a follow-up in the same conversation stays the collection's, even when it doesn't say so
    chat2, run2 = asked(app, {"question": "And who decided it?", "chat_id": chat})
    check(chat2 == chat and run2.get("status") == "done", "a follow-up stays in the collection's conversation")

    chat, run = asked(app, {"question": "What is this conversation about?", "file_id": mid})
    check(run.get("status") == "done", f"a question within the recording is answered ({run.get('status')})")
    check(chat in ids(f"?file={mid}"), f"the recording's conversation is listed with it ({chat})")
    check(chat not in ids("") and chat not in ids(f"?collection={cid}"), "... and nowhere else")
    s = app.api("GET", f"/api/ask/chats/{chat}/settings")[1]
    check((s.get("scope") or {}).get("file_id") == mid, f"its settings say it is the recording's ({s.get('scope')})")


def page_part(app, env, cid, cname, mid):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("SKIP the pages: no Playwright for this Python")
        return
    port = free_port()
    web = subprocess.Popen([str(RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(WORK), stdout=open(WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    shots = WORK / "shots"
    shots.mkdir(exist_ok=True)
    try:
        wait("the web app answers", lambda: http("GET", f"http://127.0.0.1:{port}/")[0] == 200)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME,
                                  args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1500, "height": 1100})
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"http://127.0.0.1:{port}/?token={app.token}", wait_until="networkidle")

            # the collection's Chats tab: Ask's panel, kept to the collection
            page.goto(f"http://127.0.0.1:{port}/collections/{cid}", wait_until="networkidle")
            page.get_by_role("tab", name="Chats").click()
            page.wait_for_timeout(1500)
            page.screenshot(path=str(shots / "collection-ask-open.png"), full_page=True)
            hint = f"Ask about {cname}"
            # (the prompt is a token field: its hint is in its markup, not an input's placeholder)
            check(wait("the collection's prompt", lambda: hint in page.content(), 30) is not None,
                  f"the prompt says {hint!r}")
            box = page.locator("[contenteditable=true]")
            check(page.get_by_role("button", name="Recordings").count() > 0 and page.get_by_text("steps").count() > 0,
                  "Ask's model, depth, sources and budget pickers are there")
            before = len(app.api("GET", f"/api/chats?collection={cid}")[1] or [])
            box.first.click()
            page.keyboard.type("Who talks about the budget?")
            page.keyboard.press("Enter")
            grew = wait("the page's question answered and listed",
                        lambda: len(app.api("GET", f"/api/chats?collection={cid}")[1] or []) > before, 120)
            check(grew is not None, "asked on the page: a new conversation of the collection's")
            page.wait_for_timeout(1500)
            page.screenshot(path=str(shots / "collection-ask.png"), full_page=True)

            # the recording's Chat tab
            page.goto(f"http://127.0.0.1:{port}/file/{mid}", wait_until="networkidle")
            page.get_by_role("button", name="Ask", exact=True).last.click()  # (the floating Ask: the Chat tab)
            check(wait("the recording's prompt", lambda: "Ask about this recording" in page.content(), 30)
                  is not None, "the recording's Chat is Ask's panel ('Ask about this recording')")
            check(page.get_by_text("History (1)").count() > 0, "its earlier conversation is in its history")
            page.wait_for_timeout(800)
            page.screenshot(path=str(shots / "file-chat.png"), full_page=False)
            check(not errors, f"no errors on the pages ({errors[:3]})")
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        try:
            web.wait(timeout=30)
        except subprocess.TimeoutExpired:
            web.kill()


def main():
    if not RUST.is_file():
        raise SystemExit(f"build the app first: {RUST}")
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    shutil.copytree(ROOT / "rust/fixture/home", WORK / "home", ignore=shutil.ignore_patterns("logs", "web.token"))
    con = sqlite3.connect(WORK / "home/pytts.db")
    mids = [r[0] for r in con.execute("SELECT id FROM media ORDER BY id LIMIT 3")]
    con.close()
    llm = FakeLLM()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(WORK / "home"), TZ="UTC", LANG="C.UTF-8", NO_PROXY="127.0.0.1,localhost")
    app = App(env)
    app.start()
    try:
        status, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url,
                                                      "ai_model": "fake-1", "ai_retries": 0})
        check(status == 200, f"the AI settings saved ({status})")
        cname = "Budget talks"
        status, c = app.api("POST", "/api/collections", {"name": cname, "ids": mids[:2]})
        cid, mid = c.get("id"), mids[1]
        check(status == 200 and isinstance(cid, int), f"a collection of two recordings ({status} {c})")
        api_part(app, cid, cname, mid)
        page_part(app, env, cid, cname, mid)
    finally:
        app.stop()
        llm.close()
        if os.environ.get("KEEP") != "1":
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"\n{'all passed' if not FAILS else f'{len(FAILS)} failed: ' + '; '.join(FAILS)}")
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
