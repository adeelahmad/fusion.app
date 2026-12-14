"""Workflows › Functions end to end against the real app (rust/app/target/release/fusion) on a copy of the fixture's
home: the API makes, lists, edits and removes a function; the page lists it, opens its editor and code, and a test run
answers. Without a sandbox in this build (the cloud), the run must come back as Lambda.ServiceException saying how to
get one; with one (the Mac), it must return the handler's answer. The page must log no console errors.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/functions_e2e.py
Its work is rust/app/target/functions-e2e. CHROME names the browser (default: Playwright's Chromium)."""
import json
import os
import shutil
import signal
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402

fe.WORK = Path(os.environ.get("FUNCTIONS_E2E_WORK") or fe.ROOT / "rust/app/target/functions-e2e")
CHROME = os.environ.get("CHROME") or None

HANDLER = "def handler(event, context):\n    return {'hello': event.get('name', 'world')}\n"


def api_part(app):
    s, c = app.api("GET", "/api/functions")
    fe.check(s == 200 and c.get("functions") == [] and len(c.get("runtimes", [])) == 7,
             f"a fresh home has no functions and seven runtimes ({s})")
    fe.check(all("@" not in r["image"] and r["digest"].startswith("sha256:") for r in c.get("runtimes", [])),
             "every runtime is pinned by digest")
    s, c = app.api("PUT", "/api/functions/hello", {"runtime": "python3.12", "handler": "app.handler",
                                                   "net": ["api.example.com"], "files": {"app.py": HANDLER}})
    fe.check(s == 200 and c.get("files", [{}])[0].get("path") == "app.py" and c.get("net") == ["api.example.com"],
             f"PUT makes a function with its code ({s})")
    s, c = app.api("PUT", "/api/functions/bad", {"runtime": "cobol", "handler": "x"})
    fe.check(s == 400 and "python3.12" in json.dumps(c), f"an unknown runtime is refused, naming the ones there are ({s})")
    s, c = app.api("PUT", "/api/functions/hello", {"runtime": "python3.12", "handler": "app.handler",
                                                   "files": {"../escape.py": "x"}})
    fe.check(s == 400, f"a code file outside the function is refused ({s})")
    s, c = app.api("POST", "/api/functions/nobody/invoke", {})
    fe.check(s == 200 and c.get("error", {}).get("errorType") == "Lambda.ResourceNotFoundException",
             f"a missing function says so, as Lambda does ({s})")
    s, c = app.api("POST", "/api/functions/hello/invoke", {"name": "Sam"})
    if c.get("ok"):
        fe.check(c.get("result") == {"hello": "Sam"}, "the handler answers (this build has the sandbox)")
    else:
        e = c.get("error", {})
        fe.check(e.get("errorType") == "Lambda.ServiceException" and "sandbox" in e.get("errorMessage", ""),
                 f"without a sandbox the run says why ({e.get('errorType')})")
    return c


def page_part(page, base):
    errors = []
    page.on("console", lambda m: m.type == "error" and errors.append(m.text))
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.goto(f"{base}/functions", wait_until="networkidle")
    page.get_by_role("row", name="hello").first.wait_for(timeout=20000)
    fe.check(page.get_by_role("rowheader", name="hello").count() >= 1, "the page lists the function")
    fe.check(page.get_by_label("Handler").first.input_value() == "app.handler", "its editor shows the handler")
    fe.check(page.locator("textarea[aria-label='app.py']").first.input_value().startswith("def handler"), "its code is shown")
    page.get_by_role("button", name="Run", exact=True).click()
    page.get_by_text("Lambda.ServiceException").or_(page.get_by_text("Returned in")).first.wait_for(timeout=60000)
    fe.check(True, "a test run shows its outcome")
    fe.shot(page, "functions")
    page.get_by_role("button", name="New function").click()
    page.get_by_role("textbox", name="Name", exact=True).fill("second_fn")
    page.get_by_role("button", name="Make it").click()
    page.get_by_role("rowheader", name="second_fn").wait_for(timeout=20000)
    fe.check(True, "New function makes one from a starter")
    fe.check(not errors, "no console errors" + (": " + " | ".join(errors[:3]) if errors else ""))


def main():
    if not (fe.ROOT / "web/dist/index.html").is_file():
        raise SystemExit("build the web app first: npm --prefix web run build")
    env = fe.setup()
    app = fe.App(env)
    app.start()
    from playwright.sync_api import sync_playwright
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    try:
        api_part(app)
        if os.environ.get("STEPS_SNAPSHOT"):
            s, c = app.api("GET", "/api/flows/steps")
            Path(os.environ["STEPS_SNAPSHOT"]).write_text(json.dumps(c))
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1500, "height": 950})
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
            page_part(page, base)
            b.close()
        s, c = app.api("DELETE", "/api/functions/hello")
        fe.check(s == 200 and not (fe.WORK / "home/functions/hello").exists(), f"DELETE removes it and its folder ({s})")
    finally:
        web.send_signal(signal.SIGINT)
        web.wait(timeout=30)
        app.stop()
        log = (fe.WORK / "app.log").read_text(errors="replace") if (fe.WORK / "app.log").is_file() else ""
        fe.check("panicked" not in log, "the app didn't panic")
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed" + (": " + "; ".join(fe.FAILS) if fe.FAILS else ""))
    if not fe.FAILS and not os.environ.get("KEEP"):
        shutil.rmtree(fe.WORK, ignore_errors=True)
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
