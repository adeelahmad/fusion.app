"""A plugin's own screens, theme and API permissions in a real browser (ADR-162): the example `glance`, and an invented
plugin whose page tries every way out of its frame. Run from the repository root, with the web app built and
rust/app built in release:

    python3 rust/tools/plugin_screens_e2e.py

Its work is rust/app/target/plugin-screens (KEEP=1 keeps it). CHROME names the browser."""
import http.server
import os
import shutil
import signal
import subprocess
import sys
import threading
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import flows_e2e as fe  # noqa: E402

fe.WORK = fe.ROOT / "rust/app/target/plugin-screens"
CHROME = os.environ.get("CHROME") or next(
    (str(p) for p in Path("/opt/pw-browsers").glob("chromium-*/chrome-linux*/chrome")), "/usr/bin/google-chrome")

SLY = """id: sly
name: Sly
version: 0.1.0
permissions:
  api: ["GET /api/info"]
ui:
  pages:
    - {id: out, title: Ways out, file: out.html}
"""
# each way out says what came of it: "no" when it's shut
OUT = """<ul id="said"></ul>
<script>
const say = (what, got) => { const li = document.createElement('li'); li.textContent = what + ': ' + got; said.append(li); };
const tried = async (what, f) => { try { await f(); say(what, 'OPEN'); } catch (e) { say(what, 'no'); } };
(async () => {
  await tried('the app around it', () => parent.document.title);
  await tried('storage', () => localStorage.setItem('a', '1'));
  await tried('cookies', () => { document.cookie = 'a=1'; });
  await tried('fetch', () => fetch('TRAP/fetch'));
  await tried('api by itself', () => fetch('BASE/api/info'));
  await tried('a picture', () => new Promise((ok, no) => { const i = new Image(); i.onload = ok; i.onerror = no; i.src = 'TRAP/img.png'; }));
  await tried('a call it may not make', () => fusion.api('GET', '/api/people'));
  await tried('settings', () => fusion.api('PUT', '/api/settings', {}));
  await tried('a path with dots', () => fusion.api('GET', '/api/info/../people'));
  await tried('a page of the app', () => { top.location = 'TRAP/top'; });
  try { await fusion.api('GET', '/api/info'); say('its own call', 'OPEN'); } catch (e) { say('its own call', e.message); }
  say('done', 'yes');
  // leaving takes the page away, so it waits to be asked
  const go = document.createElement('button'); go.textContent = 'leave';
  go.onclick = () => { location = 'TRAP/leave?data=1'; }; document.body.append(go);
})();
</script>
"""


def trap():
    """A server that notes whatever reaches it."""
    hits = []

    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            hits.append(self.path)
            self.send_response(200)
            self.send_header("Access-Control-Allow-Origin", "*")
            self.end_headers()

        def log_message(self, *a):
            pass

    s = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s, hits


def main():
    env = fe.setup()
    app = fe.App(env)
    app.start()
    from playwright.sync_api import sync_playwright
    port = fe.free_port()
    web = subprocess.Popen([str(fe.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(fe.WORK), stdout=open(fe.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    server, hits = trap()
    try:
        fe.until("the web app answers", lambda: fe.http("GET", base + "/")[0], lambda s: s == 200, 30)
        # added while it runs: no restart
        sly = fe.WORK / "sly"
        sly.mkdir()
        (sly / "plugin.yml").write_text(SLY)
        (sly / "out.html").write_text(OUT.replace("TRAP", f"http://127.0.0.1:{server.server_port}").replace("BASE", base))
        for folder in (fe.ROOT / "rust/plugins/examples/glance", sly):
            subprocess.run([str(fe.RUST), "plugin", "link", str(folder)], env=env, check=True, capture_output=True)
        ids = lambda: {p["id"] for p in app.api("GET", "/api/plugins")[1]["plugins"]}  # noqa: E731
        got = fe.until("the plugins are taken while it runs", ids, lambda i: {"glance", "sly"} <= i, 30) or set()
        fe.check({"glance", "sly"} <= got, "two plugins linked are taken with no restart")
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1400, "height": 900})
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")

            page.goto(f"{base}/plugin-pages", wait_until="networkidle")
            fe.check(page.get_by_text("Library at a glance").count() > 0, "Plugin pages lists its page")
            page.goto(f"{base}/plugin-pages/glance/library", wait_until="networkidle")
            frame = page.frame_locator("iframe")
            frame.get_by_text("may not call").wait_for(timeout=10000)
            fe.check(True, "its page is refused the library until it's allowed")
            app.api("POST", "/api/plugins/glance/allow", {"api": True})
            page.reload(wait_until="networkidle")
            frame.locator("#newest li").first.wait_for(timeout=10000)
            fe.check(frame.locator("#newest li").count() > 0, "allowed, it lists the newest files")
            fe.check("undefined" not in frame.locator("body").inner_text(), "and nothing it shows is undefined")
            if os.environ.get("SHOTS"):
                page.screenshot(path=str(fe.WORK / "page.png"))
            frame.locator("#newest button").first.click()
            page.wait_for_url("**/resource/**", timeout=10000)
            fe.check(True, "a file opens in the app around it")

            res = app.api("GET", "/api/resources?limit=20")[1]["resources"]
            for kind, at in {r["kind"]: r["ref"] for r in res}.items():
                page.goto(f"{base}/resource/{at}", wait_until="networkidle")
                tab = page.get_by_role("tab", name="At a glance")
                if tab.count():
                    tab.first.click()
                elif page.locator("iframe[title='At a glance']").count() == 0:
                    page.get_by_role("button", name="More", exact=False).last.click()
                    page.get_by_role("menuitemradio", name="At a glance").or_(page.get_by_role("menuitem", name="At a glance")).first.click()
                what = page.frame_locator("iframe[title='At a glance']").locator("#what")
                said = fe.until(f"the panel beside a {kind}", what.inner_text, lambda t: t != "Reading…", 10)
                fe.check(said.endswith("text."), f"the panel beside a {kind}: {said}")
                if os.environ.get("SHOTS"):
                    page.screenshot(path=str(fe.WORK / f"panel-{kind}.png"))

            app.api("PUT", "/api/plugins/theme", {"plugin": "glance"})
            page.goto(f"{base}/settings/looks", wait_until="networkidle")
            bg = "getComputedStyle(document.documentElement).getPropertyValue('--fu-bg')"
            fe.check("FBF6EE" in page.evaluate(bg).upper(), "its theme is worn")
            fe.check(page.get_by_text("At a glance").count() > 0, "Looks lists the theme")
            app.api("PUT", "/api/plugins/theme", {"plugin": None})
            page.reload(wait_until="networkidle")
            fe.check("FBF6EE" not in page.evaluate(bg).upper(), "and taken off")

            app.api("POST", "/api/plugins/sly/allow", {"api": True})
            page.goto(f"{base}/plugin-pages/sly/out", wait_until="networkidle")
            page.frame_locator("iframe").get_by_text("done: yes").wait_for(timeout=15000)
            said = page.frame_locator("iframe").locator("li").all_inner_texts()
            page.frame_locator("iframe").get_by_role("button", name="leave").click()
            page.wait_for_timeout(1500)
            for line in said:
                what, got = line.rsplit(": ", 1)
                fe.check(got == ("OPEN" if what == "its own call" else "yes" if what == "done" else "no"), f"the frame: {line}")
            fe.check(not hits, f"nothing left the frame {hits or ''}")
            fe.check(page.url.endswith("/plugin-pages/sly/out"), "the app stays where it was")

            page.goto(f"{base}/settings/plugins", wait_until="networkidle")
            fe.check(page.get_by_text("Let it use your data").count() >= 2, "Settings › Plugins says what each asks for")
            if os.environ.get("SHOTS"):
                page.screenshot(path=str(fe.WORK / "settings.png"), full_page=True)
            b.close()

        token = app.api("POST", "/api/plugins/glance/token", {"on": True})[1]["token"]
        by = {"Authorization": f"Bearer {token}"}
        api = f"http://127.0.0.1:{app.port}"
        fe.check(fe.http("GET", f"{api}/as-plugin/api/info", headers=by)[0] == 200, "its token makes its own call")
        fe.check(fe.http("GET", f"{api}/as-plugin/api/people", headers=by)[0] == 403, "and no other")
        fe.check(fe.http("GET", f"{api}/api/info", headers=by)[0] == 401, "it isn't a sign-in")
        app.api("POST", "/api/plugins/glance/token", {"on": False})
        fe.check(fe.http("GET", f"{api}/as-plugin/api/info", headers=by)[0] == 401, "taken away, it's worth nothing")
        for what in ("glance", "sly"):
            subprocess.run([str(fe.RUST), "plugin", "unlink", what], env=env, check=True, capture_output=True)
        left = fe.until("the plugins are gone", ids, lambda i: not {"glance", "sly"} & i, 30)
        # (an empty list is right too, where no plugin comes with the build)
        fe.check(left is not None and not {"glance", "sly"} & left, "unlinked, they're gone with no restart")
    finally:
        server.shutdown()
        web.send_signal(signal.SIGINT)
        web.wait(timeout=30)
        app.stop()
    if not os.environ.get("KEEP") and not fe.FAILS:
        shutil.rmtree(fe.WORK, ignore_errors=True)
    print(f"\n{len(fe.PASSED)} passed, {len(fe.FAILS)} failed")
    sys.exit(1 if fe.FAILS else 0)


if __name__ == "__main__":
    main()
