"""Topics to a generated dataset, end to end, in headless Chromium against the real app on a copy of the fixture's home.

Datasets › Topics shows every topic of the open namespace as a word cloud with a grid under it; two are ticked and
"Generate dataset" opens step 1, the grounded passages, where one is left out. A model is added on the page (a stand-in
OpenAI-compatible server on 127.0.0.1 that answers with numbered question/answer pairs), the number of samples set,
and the samples made; the made dataset then shows on both topics' pages and in the Datasets list, and its page has
"Open in OpenRefine" and "Open in Label Studio". OpenRefine and Label Studio themselves run in VMs, so their round trip
is checked by the refine crate's tests, not here.

Run after `npm --prefix web run build` and `cargo build --release` in rust/app:
    python3 rust/tools/topics_e2e.py
Its work is rust/app/target/topics-e2e (or TOPICS_E2E_WORK); KEEP=1 keeps it. Screenshots go to TOPICS_E2E_SHOTS
(else the work's shots/)."""
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402

fe.WORK = Path(os.environ.get("TOPICS_E2E_WORK") or fe.ROOT / "rust/app/target/topics-e2e")
SHOTS = Path(os.environ.get("TOPICS_E2E_SHOTS") or fe.WORK / "shots")
CHROME = os.environ.get("CHROME") or next(
    (str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), "/usr/bin/google-chrome" if sys.platform != "darwin" else
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome")
ASKED = []


class Model(BaseHTTPRequestHandler):
    """A stand-in chat model: 'Write N' in the prompt gets N new pairs, citing passage [1] when there are passages."""

    def log_message(self, *a):
        pass

    def do_GET(self):
        self.answer({"data": [{"id": "stand-in"}]})

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers.get("Content-Length") or 0)) or b"{}")
        text = "\n".join(str(m.get("content", "")) for m in body.get("messages", []))
        ASKED.append(text)
        n = int((re.search(r"Write (\d+)", text) or [0, 3])[1])
        k = len(ASKED) * 100
        cite = " [1]" if "[1]" in text else ""
        pairs = [{"question": f"Question {k + i} about it?", "answer": f"Answer {k + i}{cite}."} for i in range(n)]
        self.answer({"id": "x", "object": "chat.completion", "model": body.get("model", "stand-in"),
                     "choices": [{"index": 0, "finish_reason": "stop",
                                  "message": {"role": "assistant", "content": "```json\n" + json.dumps(pairs) + "\n```"}}],
                     "usage": {"prompt_tokens": 10, "completion_tokens": 10}})

    def answer(self, d):
        b = json.dumps(d).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)


def shot(page, name):
    SHOTS.mkdir(parents=True, exist_ok=True)
    page.screenshot(path=str(SHOTS / f"{name}.png"), full_page=True)


def flow(page, base, app, model_port):
    errors = []
    page.on("pageerror", lambda e: errors.append(str(e)))
    page.on("console", lambda m: m.type == "error" and not m.text.startswith("Failed to load resource")
            and errors.append("console: " + m.text))
    page.goto(f"{base}/?token={app.token}", wait_until="networkidle")

    # the cloud and the grid
    page.goto(f"{base}/datasets/topics", wait_until="networkidle")
    page.wait_for_timeout(800)
    topics = (app.api("GET", "/api/topic-data/topics")[1] or {}).get("topics", [])
    fe.check(len(topics) >= 2, f"the fixture's namespace has topics ({len(topics)})")
    if len(topics) < 2:
        return errors
    fe.check(page.locator(".fu-topicgrid").count() == 1, "a grid of topics sits under the cloud")
    fe.check(page.locator("svg text").count() >= 2, "the word cloud shows the topics")
    shot(page, "1-topics")
    # clicking a word opens its topic page
    first = page.locator("svg a, svg text").first
    first.click()
    page.wait_for_load_state("networkidle")
    fe.check("/datasets/topic/" in page.url, f"a word opens its topic's page ({page.url})")
    page.go_back()
    page.wait_for_load_state("networkidle")
    page.wait_for_timeout(500)

    # tick two in the grid, then Generate dataset
    picks = [t for t in topics if t.get("passages", 1)][:2] or topics[:2]
    for t in picks:
        box = page.locator(".fu-topicgrid").get_by_role("checkbox", name=f"Pick {t['name']}", exact=True).first
        label = page.locator(f".fu-topicgrid label:has(input[aria-label={json.dumps('Pick ' + t['name'])}])").first
        label.evaluate("e => e.scrollIntoView({block: 'center'})")  # not under the grid's sticky header
        label.click()
        page.wait_for_timeout(200)
        fe.check(box.is_checked(), f"ticking {t['name']!r} in the grid picks it")
    gen = page.get_by_role("button", name=re.compile(r"Generate dataset"))
    fe.check("(2)" in gen.inner_text(), f"the button counts the picks ({gen.inner_text()!r})")
    gen.click()
    page.wait_for_url(re.compile(r"/datasets/make/\d+"), timeout=60000)
    fe.check(True, "Generate dataset opens step 1, the data to look over")
    page.wait_for_load_state("networkidle")
    page.wait_for_timeout(800)
    run_id = page.url.rstrip("/").split("/")[-1]
    run = (app.api("GET", f"/api/topic-data/runs/{run_id}")[1] or {}).get("run", {})
    fe.check(len(run.get("topics", [])) == 2, "the run holds both topics")
    for label in ("Open in OpenRefine", "Open in Label Studio"):
        fe.check(page.get_by_role("button", name=label).count() >= 1, f"step 1 has {label}")
    shot(page, "2-review")
    before = sum(len(v) for v in (app.api("GET", f"/api/topic-data/runs/{run_id}")[1] or {}).get("run", {}).get("grounding", {}).values())
    out = page.get_by_role("button", name="Leave out")
    if out.count():
        out.first.click()
        page.wait_for_timeout(1200)
        after = sum(len(v) for v in (app.api("GET", f"/api/topic-data/runs/{run_id}")[1] or {}).get("run", {}).get("grounding", {}).values())
        fe.check(after == before - 1, f"a passage left out is gone from the grounding ({before} -> {after})")

    # add a model on the page, set samples, generate
    page.get_by_role("button", name=re.compile(r"Add a model")).click()
    dlg = page.get_by_role("dialog")
    dlg.get_by_role("button", name=re.compile("Provider|ollama")).first.click()
    page.get_by_role("option", name="lmstudio").click()
    dlg.get_by_label("Name").fill("Stand-in")
    dlg.get_by_label("Model").fill("stand-in")
    dlg.get_by_label("Server address").fill(f"http://127.0.0.1:{model_port}")
    dlg.get_by_role("button", name="Add it").click()
    page.wait_for_timeout(1200)
    box = page.get_by_role("checkbox", name=re.compile("Stand-in"))
    fe.check(box.count() == 1 and box.is_checked(), "the added model is picked")
    for b in page.get_by_role("group", name="Models").get_by_role("checkbox").all():
        if b.is_checked() and "Stand-in" not in b.evaluate("e => e.closest('label')?.innerText || ''"):
            b.uncheck(force=True)
    samples = page.get_by_role("textbox", name="Samples about each topic, from each model")
    samples.fill("3")
    samples.press("Tab")
    shot(page, "3-generate")
    page.get_by_role("button", name=re.compile(r"^Generate")).last.click()
    fe.until("the samples are made", lambda: (app.api("GET", f"/api/topic-data/runs/{run_id}")[1] or {}).get("run", {}).get("state"),
             lambda s: s in ("made", "failed"), 60)
    r = (app.api("GET", f"/api/topic-data/runs/{run_id}")[1] or {}).get("run", {})
    fe.check(r.get("state") == "made", f"the run is made ({r.get('state')}: {r.get('error')})")
    fe.check(r.get("made") == 6, f"3 samples for each of 2 topics ({r.get('made')})")
    fe.check(any("Stand-in" in a or "[1]" in a for a in ASKED), "the model was asked with the passages")
    page.wait_for_timeout(1500)
    shot(page, "4-made")

    # the dataset shows on both topic pages and in the list, and opens
    slug = (r.get("dataset") or {}).get("slug") or f"topic-data-{run_id}"
    for t in picks:
        page.goto(f"{base}/datasets/topic/{t['ref']}", wait_until="networkidle")
        page.wait_for_timeout(600)
        fe.check(page.locator(f"a[href='/datasets/{slug}']").count() >= 1, f"{t['name']!r}'s page lists {slug}")
    shot(page, "5-topic-page")
    page.goto(f"{base}/datasets", wait_until="networkidle")
    page.wait_for_timeout(600)
    fe.check(page.get_by_role("tab", name="Refine").count() == 0, "there is no Refine tab")
    fe.check(page.locator(f"a[href='/datasets/{slug}']").count() >= 1, "the Datasets list shows it by name")
    page.goto(f"{base}/datasets/{slug}", wait_until="networkidle")
    page.wait_for_timeout(800)
    # Label Studio opens on the review screen straight away; the other screens are in the menu beside it (ADR-110)
    fe.check(page.get_by_role("button", name="Open in Label Studio", exact=True).count() >= 1,
             "the dataset's page has Open in Label Studio")
    page.get_by_role("button", name="More ways to open it in Label Studio").click()
    page.get_by_role("menuitem", name=re.compile("Another labelling screen")).click()
    page.wait_for_timeout(800)
    d = page.get_by_role("dialog")
    fe.check(d.count() == 1 and d.get_by_text(re.compile("template", re.I)).count() >= 1, "its other screens are picked by template")
    shot(page, "6-label-studio")
    page.keyboard.press("Escape")
    return errors


def main():
    if not (fe.ROOT / "pytts/webapp/dist/index.html").is_file():
        raise SystemExit("build the web app first: npm --prefix web run build")
    env = fe.setup()
    srv = ThreadingHTTPServer(("127.0.0.1", 0), Model)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    app = fe.App(env)
    app.start()
    from playwright.sync_api import sync_playwright
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    try:
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1400, "height": 950})
            errors = flow(page, base, app, srv.server_address[1])
            fe.check(not errors, f"no errors on the pages ({errors[:4]})")
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        web.wait(timeout=30)
        app.stop()
        srv.shutdown()
    failed = len(fe.FAILS)
    print(f"\n{len(fe.PASSED)} passed, {failed} failed")
    if not os.environ.get("KEEP") and not failed:
        shutil.rmtree(fe.WORK, ignore_errors=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
