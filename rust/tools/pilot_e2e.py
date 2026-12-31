"""Using the Mac's apps (ADR-218) end to end, with the real app (rust/app/target/release/fusion) on a copy of the
fixture's home. The apps are the invented Mac (FUSION_INVENTED_DESKTOP), so no app of this computer is touched, and a
stand-in chat model says each step, so what's tried is Fusion's part, not a model's skill:

- off until it's turned on; through the tunnel nothing can be turned on or asked for, but it can be watched and stopped;
- in a browser: Automate > Use my apps, turned on, a task typed and done, each step on the page;
- an email isn't sent before a yes: no ends it, yes sends it; the question is on the page and under Waiting for you;
- Stop ends a task at once; a second one can't start beside the first;
- one task at a time through Ask's action too, which always asks first.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/pilot_e2e.py [--shots FOLDER]
Its work is PARITY_FIXTURES/pilot-e2e, removed at the end unless KEEP=1."""
import importlib.util
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("capture_e2e", HERE / "capture_e2e.py")
C = importlib.util.module_from_spec(spec)
spec.loader.exec_module(C)
C.WORK = C.FIXTURES / "pilot-e2e"
check, until = C.check, C.until
CHROME = os.environ.get("CHROME") or next((str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), None)
SHOTS = Path(sys.argv[sys.argv.index("--shots") + 1]) if "--shots" in sys.argv else None

MAIL = "Send Anna Berg an email with the subject Friday saying Yes, noon works"
AGAIN = "Send the email that's open"  # (after a no it's still there, on the one invented Mac)
STEPS = {
    "Turn on dark mode": ["open System Settings", 'press "Appearance"', 'press "Dark"', "done"],
    MAIL: ["open Mail", 'press "New Message"', 'type "Anna Berg" in "To"', 'type "Friday" in "Subject"',
           'type "Yes, noon works" in "Message"', 'press "Send"', "done"],
    AGAIN: ["open Mail", 'press "Send"', "done"],
    "When is the dentist?": ["open Calendar", "done 5 January at 14:00"],
}
ASKED = []


class Model(BaseHTTPRequestHandler):
    """Says the next step of a task by how many are done. A task it doesn't know scrolls on, slowly, for ever."""

    def log_message(self, *a):
        pass

    def do_GET(self):
        self.answer({"data": [{"id": "stand-in"}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        text = str(body.get("messages", [{}])[-1].get("content", ""))
        ASKED.append(text)
        task = (re.search(r"^Task: (.*)$", text, re.M) or [None, ""])[1]
        done = len(re.findall(r"^- ", text.split("What the last step changed", 1)[0], re.M))
        steps = STEPS.get(task)
        if not steps:
            time.sleep(1)
        line = steps[min(done, len(steps) - 1)] if steps else "scroll down"
        self.answer({"id": "x", "object": "chat.completion", "model": "stand-in",
                     "choices": [{"index": 0, "finish_reason": "stop", "message": {"role": "assistant", "content": f"Left: the rest\nNext: {line}"}}],
                     "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}})

    def answer(self, x):
        b = json.dumps(x).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)


def answers(url):
    try:
        return C.http("GET", url + "/")[0] == 200
    except OSError:
        return False


def main():
    if not C.RUST.is_file():
        raise SystemExit(f"build the app first: {C.RUST}")
    if C.WORK.exists():
        shutil.rmtree(C.WORK)
    C.WORK.mkdir(parents=True)
    model = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=model.serve_forever, daemon=True).start()
    home, env = C.make_home()
    env["FUSION_INVENTED_DESKTOP"] = "1"
    app = C.App(env, home)
    app.start()
    base = f"http://127.0.0.1:{app.port}"
    try:
        st, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_model": "stand-in", "ai_retries": 0,
                                                  "ai_base_url": f"http://127.0.0.1:{model.server_address[1]}/v1"})
        check(st == 200, "the stand-in model is set")
        st, s = app.api("GET", "/api/pilot")
        check(st == 200 and s["on"] is False and s["jobs"] == [], "off until it's turned on")
        st, e = app.api("POST", "/api/pilot/do", {"task": "Turn on dark mode"})
        check(st == 400 and "off" in str(e), "nothing is done while it's off")
        away = {**app.headers(), "X-Fusion-Via": "tunnel"}
        for m, path, body in (("PUT", "/api/pilot/settings", {"on": True}), ("POST", "/api/pilot/do", {"task": "Turn on dark mode"})):
            st, _ = C.http(m, base + path, body, away)
            check(st in (400, 401, 403), f"{path} through the tunnel is refused ({st})")
        check(app.api("GET", "/api/pilot")[1]["on"] is False, "it's still off")
        port = C.free_port()
        web = subprocess.Popen([str(C.RUST), "ui", "--port", str(port), "--api", base], env=env, cwd=str(C.WORK),
                               stdout=open(C.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
        try:
            page = f"http://127.0.0.1:{port}"
            until("the web app answers", lambda: answers(page), bool, 30)
            browse(app, page)
        finally:
            web.send_signal(signal.SIGINT)
            web.wait(timeout=30)
        kept = json.loads((home / "pilot.json").read_text())
        check(kept == {"on": True, "picks": "connected", "mcp": False}, f"only the choices are kept ({kept})")
        texts = [p for p in home.rglob("*") if p.is_file() and p.suffix in (".json", ".log", ".txt")]
        check(not any("blue pot" in p.read_text("utf-8", "replace") for p in texts), "what was on the screen isn't written down")
    finally:
        app.stop()
        model.shutdown()
    print(f"{len(C.PASSED)} ok, {len(C.FAILS)} failed")
    for f in C.FAILS:
        print("  FAIL", f)
    if not os.environ.get("KEEP") and not C.FAILS:
        shutil.rmtree(C.WORK)
    return 1 if C.FAILS else 0


def browse(app, base):
    from playwright.sync_api import sync_playwright
    errors = []

    def jobs():
        return app.api("GET", "/api/pilot")[1]["jobs"]

    def shot(page, name):
        if SHOTS:
            SHOTS.mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(SHOTS / f"{name}.png"))
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--no-proxy-server"])
        ctx = b.new_context(viewport={"width": 1440, "height": 1000}, device_scale_factor=2 if SHOTS else 1)
        page = ctx.new_page()
        page.set_default_timeout(15000)
        page.on("pageerror", lambda e: errors.append(str(e)))
        page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
        page.goto(f"{base}/apps")
        page.get_by_role("heading", name="Use my apps", exact=True).wait_for()
        check(page.get_by_label("What should Fusion do?").count() == 0, "no box while it's off")
        shot(page, "off")
        page.get_by_role("switch", name="Let Fusion use my apps").locator("xpath=ancestor-or-self::label").click()
        box = page.get_by_label("What should Fusion do?")
        box.wait_for()
        page.get_by_role("button", name="What decides each step").click()
        page.get_by_role("option", name="The AI in Settings").click()
        until("the model picked", lambda: app.api("GET", "/api/pilot")[1]["picks"], lambda x: x == "connected", 10)
        page.get_by_role("button", name="Turn on dark mode").click()
        check(box.input_value() == "Turn on dark mode", "one of the examples fills the box")
        shot(page, "ready")
        box.press("Enter")
        j = until("dark mode", jobs, lambda js: js and js[0]["state"] == "done", 30)[0]
        check(j["state"] == "done" and j["lines"][0]["said"] == "Open System Settings" and "Dark" in j["lines"][-1]["said"],
              f"it finds the page itself, and it's done ({[x['said'] for x in j['lines']]})")
        page.get_by_text("Done before").wait_for()
        check(page.get_by_text(j["lines"][-1]["said"]).count() >= 1, "the steps are on the page")

        for answer, task in (("No", MAIL), ("Yes, do it", AGAIN)):
            box = page.get_by_label("What should Fusion do?")
            box.fill(task)
            box.press("Enter")
            until("the question", jobs, lambda js: js[0]["state"] == "asking", 20)
            page.get_by_role("button", name=answer, exact=True).wait_for()
            j = jobs()[0]
            check(j["state"] == "asking" and "Send" in j["question"][1], f"it asks before it sends: {j['question'][1]}")
            waiting = app.api("GET", "/api/approvals")[1]
            check(j["question"][1] in json.dumps(waiting, ensure_ascii=False), "the question is under Waiting for you too")
            shot(page, "asks")
            page.get_by_role("button", name=answer, exact=True).click()
            want = "refused" if answer == "No" else "done"
            j = until(want, jobs, lambda js: js[0]["state"] == want, 20)[0]
            check(j["state"] == want, f"“{answer}”: {j['state']}")
        check(sum("Send" in x["said"] for x in jobs()[1]["lines"]) == 0, "after a no it isn't pressed")

        st, e = app.api("POST", "/api/pilot/do", {"task": "Turn on dark mode", "from": "mcp"})
        check(st == 400 and "connected AI apps" in str(e), "an app over MCP is refused until it's let in")
        check(app.api("GET", "/api/pilot?from=mcp")[0] == 400, "and can't read what was done")
        for on in (True, False):
            page.get_by_role("switch", name="Let connected AI apps ask too").locator("xpath=ancestor-or-self::label").click()
            until("the MCP switch", lambda: app.api("GET", "/api/pilot")[1]["mcp"], lambda x: x is on, 10)
            if not on:
                break
            for answer, want in (("No", "refused"), ("Yes, do it", "done")):
                st, _ = app.api("POST", "/api/pilot/do", {"task": "Turn on dark mode", "from": "mcp"})
                page.get_by_role("button", name=answer, exact=True).wait_for()
                j = jobs()[0]
                check(st == 200 and j["state"] == "asking" and "MCP" in j["question"][1] and not j["lines"],
                      f"it asks before anything is touched: {j['question'][1]}")
                shot(page, "mcp")
                page.get_by_role("button", name=answer, exact=True).click()
                j = until(want, jobs, lambda js: js[0]["state"] == want, 20)[0]
                check(j["state"] == want and bool(j["lines"]) == (want == "done"), f"“{answer}” to an app over MCP: {j['state']}")

        box = page.get_by_label("What should Fusion do?")
        box.fill("Look around")
        box.press("Enter")
        page.get_by_role("button", name="Stop", exact=True).wait_for()
        time.sleep(2)
        st, e = app.api("POST", "/api/pilot/do", {"task": "Turn on dark mode"})
        check(st == 400 and "already" in str(e), "a second task doesn't start beside it")
        shot(page, "working")
        at = time.time()
        page.get_by_role("button", name="Stop", exact=True).click()
        j = until("stopped", jobs, lambda js: js[0]["state"] == "stopped", 10, )[0]
        check(j["state"] == "stopped" and time.time() - at < 3, f"Stop ends it ({time.time() - at:.1f} s)")

        box = page.get_by_label("What should Fusion do?")
        box.fill("When is the dentist?")
        page.get_by_role("button", name="Do it").click()
        page.get_by_text("5 January at 14:00").wait_for()
        check(True, "an answer is shown")
        shot(page, "done")
        page.set_viewport_size({"width": 390, "height": 844})
        time.sleep(0.5)
        wide = page.evaluate("document.documentElement.scrollWidth")
        check(wide <= 390, f"nothing sticks out on a phone ({wide})")
        shot(page, "phone")
        check(not errors, f"no errors in the page {errors[:2]}")
        b.close()


if __name__ == "__main__":
    sys.exit(main())
