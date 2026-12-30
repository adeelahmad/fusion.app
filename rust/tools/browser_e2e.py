"""The browser extension (docs/user/browser.md, ADR-208) in Chromium, against the real binary, on invented pages.

- the folder Fusion makes loads as an extension; its window connects it: Fusion's page shows the same code, Allow lets
  it in, and Remove shuts it out;
- a page is saved as it's seen, without its scripts or what's typed in it, and says where it's from; what's selected and
  a picked part are saved alone; a link and a PDF too; with a note, people, tags and a collection, all in the library;
- saved while Fusion is closed, it waits and is sent when Fusion opens;
- no web page can use the extension's way in, and its key opens nothing else.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/browser_e2e.py

Needs Python Playwright and its Chromium. Its work folder is BROWSER_E2E_WORK, else PARITY_FIXTURES/browser-e2e, removed
at the end unless KEEP=1 (screenshots are in it)."""
import http.server
import json
import os
import shutil
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

base.WORK = Path(os.environ.get("BROWSER_E2E_WORK") or base.FIXTURES / "browser-e2e")
check, until = base.check, base.until

PARA = "The tide turns twice a day, and a boat that leaves the harbour an hour late may wait six for enough water. " * 3
PAGE = f"""<!doctype html><html lang="en"><head><title>Tides | The Harbour Post</title>
<meta property="og:title" content="How to read a tide table"><meta name="author" content="Clara Holm">
<meta property="og:site_name" content="The Harbour Post"></head><body>
<nav><a href="/">Front page</a> <a href="/shop">Shop the sale</a></nav>
<article><h1>How to read a tide table</h1><p id="first">{PARA}</p>
<h2>Low water</h2><p id="low">Low water at <a href="/harbour">Northhaven</a> is at 06:12.</p>
<ul id="list"><li>Check the date</li><li>Add an hour in summer</li></ul><p>{PARA}</p><p>{PARA}</p>
<img src="/chart.png" alt="A chart"></article>
<form><input id="card" value=""><textarea id="t">typed by hand</textarea></form>
<script>document.body.dataset.ran = 'yes'</script></body></html>"""
PNG = bytes.fromhex("89504e470d0a1a0a0000000d4948445200000001000000010802000000907753de0000000c49444154789c63f8cfc0000003010100c9fe92ef0000000049454e44ae426082")


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        kind, body = ("application/pdf", b"%PDF-1.4\n% an invented chart\n%%EOF\n") if self.path.endswith(".pdf") else (
            ("image/png", PNG) if self.path.endswith(".png") else ("text/html; charset=utf-8", PAGE.encode()))
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


def newest(app, n):
    """The nth thing that came from the browser, once it's in the library: what the list says of it, and its words."""
    got = lambda: [s for s in app.api("GET", "/api/sent")[1]["sent"] if s["by"] == "browser"]
    all_ = until(f"thing {n} in the library", got, lambda l: len(l) >= n and l[0]["items"] and l[0]["items"][0]["href"], 60)
    s = all_[0]
    files = sorted((app.home / "added").rglob(s["items"][0]["name"]), key=lambda p: p.stat().st_mtime)
    return s, (files[-1].read_bytes() if files else b"")


def main():
    from playwright.sync_api import sync_playwright

    shutil.rmtree(base.WORK, ignore_errors=True)
    base.WORK.mkdir(parents=True)
    home, env = base.make_home()
    env["FUSION_NO_OPEN"] = "1"
    app = base.App(env, home)
    app.start()
    site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=site.serve_forever, daemon=True).start()
    there = f"http://127.0.0.1:{site.server_port}"
    api = f"http://127.0.0.1:{app.port}"
    ui, ui_port = None, base.free_port()
    try:
        import subprocess
        ui = subprocess.Popen([str(base.RUST), "ui", "--port", str(ui_port), "--api", api], env=env, cwd=str(base.WORK),
                              stdout=open(base.WORK / "ui.log", "w"), stderr=subprocess.STDOUT)
        at = f"http://127.0.0.1:{ui_port}"

        def up():
            try:
                return base.http("GET", at + "/")[0]
            except OSError:
                return 0
        until("the web app", up, lambda s: s == 200, 30)
        st, bad = app.api("POST", "/api/browsers/extension", {"kind": "chrome", "at": "https://fusion.example.org"})
        check(st == 400 and "same computer" in bad["error"], "the extension only reaches Fusion on this computer")
        st, made = app.api("POST", "/api/browsers/extension", {"kind": "chrome", "at": at})
        folder = Path(made["folder"])
        check(st == 200 and (folder / "manifest.json").is_file(), "Fusion makes the extension's folder")

        with sync_playwright() as p:
            ctx = p.chromium.launch_persistent_context(
                str(base.WORK / "profile"), channel="chromium", headless=True, device_scale_factor=2,
                viewport={"width": 1200, "height": 850}, args=[f"--disable-extensions-except={folder}", f"--load-extension={folder}"])
            worker = ctx.service_workers[0] if ctx.service_workers else ctx.wait_for_event("serviceworker", timeout=20000)
            ext = worker.url.split("/")[2]
            ctx.add_cookies([{"name": "pytts_token", "value": app.token, "url": at}])
            page = ctx.new_page()
            page.goto(there + "/tides")

            page.bring_to_front()
            worker.evaluate("chrome.action.openPopup()")
            until("the button's window", lambda: worker.evaluate("chrome.runtime.getContexts({contextTypes: ['POPUP']}).then(c => c.length)"), lambda n: n == 1, 10)
            page.bring_to_front()

            def popup():
                """The button's window, in a tab of its own: Playwright isn't shown the real one. It's told which page is in
                front, which here would be itself."""
                page.bring_to_front()
                front = worker.evaluate("chrome.tabs.query({active: true, currentWindow: true}).then(t => t[0].id)")
                w = ctx.new_page()
                w.set_viewport_size({"width": 380, "height": 600})
                w.add_init_script("{ const q = chrome.tabs.query.bind(chrome.tabs);"
                                  f" chrome.tabs.query = o => o.active ? chrome.tabs.get({front}).then(t => [t]) : q(o); }}")
                w.goto(f"chrome-extension://{ext}/popup.html")
                return w

            w = popup()
            w.locator("#code").wait_for()
            code = w.locator("#code").inner_text()
            w.screenshot(path=str(base.WORK / "connect.png"))
            with ctx.expect_event("page") as e:
                w.locator("#connect").click()
            f = e.value
            f.locator(".fu-askcode").wait_for(timeout=30000)
            check(f.locator(".fu-askcode").inner_text() == code, "both show the same code")
            f.screenshot(path=str(base.WORK / "allow.png"))
            f.get_by_role("button", name="Allow", exact=True).click()
            f.get_by_text("Connected").first.wait_for(timeout=10000)
            check(app.api("GET", "/api/browsers")[1]["browsers"][0]["name"] == "Chrome", "Allow connects it")
            f.get_by_role("button", name="Get the extension").click()
            f.get_by_text("Load unpacked").wait_for()
            f.screenshot(path=str(base.WORK / "browser-page.png"))
            f.close()

            # the page, with everything said about it
            page.fill("#card", "4000 1234")
            w = popup()
            w.locator("form #title").wait_for()
            until("the page's title", lambda: w.locator("#title").input_value(), lambda v: v == "How to read a tide table", 10)
            check(w.locator("#title").input_value() == "How to read a tide table", "the window has the page's own title")
            check(w.locator("input[value=selection]").is_disabled(), "nothing is selected, so it can't be saved")
            w.fill("#note", "For Sunday")
            w.fill("#people", "Clara Holm, Ben Foo")
            w.fill("#tags", "sea")
            w.fill("#collection", "Boats")
            w.screenshot(path=str(base.WORK / "save.png"))
            w.get_by_role("button", name="Save").click()
            s, html = newest(app, 1)
            check((s["note"], s["people"], s["tags"], s["collection"]) == ("For Sunday", ["Clara Holm", "Ben Foo"], ["sea"], "Boats"), "a page is saved with its note, people, tags and collection")
            html = html.decode()
            check("Low water at" in html and f'href="{there}/harbour"' in html and f'src="{there}/chart.png"' in html, "its words, whole links and pictures are there")
            check(not any(x in html for x in ("<script", "Shop the sale", "4000 1234", "typed by hand")), "no scripts, menus or what was typed in it")
            check(f"saved from url=({len(there) + 6:04}){there}/tides" in html, "it says where it's from")
            ref = s["items"][0]["ref"].lstrip("x")
            st, r = app.api("GET", f"/api/resources/{ref}")
            check(st == 200 and f"{there}/tides" in json.dumps(r) and "Clara Holm" in json.dumps(r), "the library knows its address and people")

            # what's selected, at once
            page.bring_to_front()
            page.evaluate("getSelection().selectAllChildren(document.getElementById('list'))")
            tab = "(await chrome.tabs.query({active: true, currentWindow: true}))[0]"
            worker.evaluate(f"(async () => {{ const t = {tab}; await told(t, savePage(t, 'auto')); }})()")
            page.locator("#fusion-said").wait_for()
            check(page.locator("#fusion-said").inner_text() == "Saved to Fusion", "the page says it's saved")
            html = newest(app, 2)[1].decode()
            check("<li>Check the date</li>" in html and "<ul>" in html and "Low water" not in html, "what's selected is saved alone, still a list")

            # a picked part
            worker.evaluate(f"(async () => {{ const t = {tab}; await startPick(t, {{note: 'picked'}}); }})()")
            page.locator("#fusion-pick").wait_for()
            page.locator("#low").hover()
            page.screenshot(path=str(base.WORK / "pick.png"))
            page.locator("#low").click()
            s, html = newest(app, 3)
            check(s["note"] == "picked" and b"06:12" in html and b"Check the date" not in html and page.url.endswith("/tides"), "a picked part is saved, and its link isn't followed")
            worker.evaluate(f"(async () => {{ const t = {tab}; await startPick(t); }})()")
            page.locator("#fusion-pick").wait_for()
            page.keyboard.press("Escape")
            check(page.locator("#fusion-pick").count() == 0, "Esc stops picking")

            # a PDF by its address
            worker.evaluate(f"(async () => {{ const t = {tab}; await saveFile(t, '{there}/Chart one.pdf'); }})()")
            s = until("the PDF", lambda: app.api("GET", "/api/sent")[1]["sent"][0], lambda s: s["name"].endswith(".pdf"), 30)
            check(s["name"].endswith(".pdf"), "a PDF is saved as the file")

            # Fusion closed, then open again
            app.stop()
            said = worker.evaluate("save({title: 'While closed', html: '<!doctype html><title>While closed</title><p>Kept until Fusion opened, by the harbour wall.</p>'})")
            check(said["ok"] and "when it opens" in said["said"], "saved while Fusion is closed, it waits")
            check(worker.evaluate("chrome.action.getBadgeText({})") == "1", "the button shows that one waits")
            port, app.port = app.port, base.free_port()
            app.port = port
            app.start()
            worker.evaluate("flush()")
            s, _ = newest(app, 5)
            check(s["name"].startswith("While closed") and worker.evaluate("chrome.action.getBadgeText({})") == "", "it's sent once Fusion is open")

            # who else could use this way in
            key = worker.evaluate("chrome.storage.local.get('key').then(k => k.key)")
            auth = {"Authorization": f"Bearer {key}", "X-Fusion": "1"}
            check(base.http("GET", api + "/api/sent", None, auth)[0] == 401, "its key doesn't open the library")
            check(base.http("GET", api + "/browser/v1/me")[0] == 401, "without a key nothing is let in")
            check(base.http("POST", api + "/browser/v1/send", {"html": "x"}, {"Authorization": f"Bearer {key}"})[0] == 403, "a page's form can't send, even with the key")
            check(base.http("GET", api + "/browser/v1/me", None, {**auth, "Host": "evil.example"})[0] == 403, "nor can another name for this computer")
            out = page.evaluate("""async ([u, k]) => { try { const r = await fetch(u, {method: 'POST', headers: {'X-Fusion': '1', Authorization: 'Bearer ' + k,
                'Content-Type': 'application/json'}, body: '{"html":"x"}'}); return r.status; } catch { return 'refused'; } }""", [api + "/browser/v1/send", key])
            check(out == "refused", "the browser stops a web page that tries")

            f = ctx.new_page()
            f.goto(at + "/capture/browser")
            f.get_by_role("button", name="Remove Chrome").click()
            until("removed", lambda: app.api("GET", "/api/browsers")[1]["browsers"], lambda b: b == [], 10)
            check(base.http("GET", api + "/browser/v1/me", None, auth)[0] == 401, "Remove shuts it out")
            said = worker.evaluate("save({title: 'After', html: '<p>x</p>'})")
            check(not said["ok"] and "isn’t connected" in said["said"], "and the extension says so")
            ctx.close()
    finally:
        site.shutdown()
        if ui:
            ui.terminate()
            ui.wait(20)
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if not base.FAILS and os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)
    sys.exit(1 if base.FAILS else 0)


if __name__ == "__main__":
    main()
