"""Pages of notes with Fusion's files in them, and @ for anything (docs/user/notes.md), on the real binary and the web app.

On a copy of the HTTP fixture (invented people and recordings) with a picture and a page of text of its own:
- / › From Fusion puts a recording in the page: it plays there, in the app's own player; a picture and a document too;
- what's kept is BlockSuite's own bookmark block with the file's address, still there after a reload, and on the canvas;
- @ finds a person, and picking one links to them; their page says where they're mentioned, and so does the API;
- the address of a highlight on a PDF, pasted, shows the highlight and its comments;
- @ in a comment on a line is kept as a link and shown by name; @ in Ask makes a token and the question names its id;
- a picture in words pasted from a web page is fetched by Fusion and kept with the page; one on a private address is refused and
  said so, and the browser asks neither site itself;
- nothing outside this computer is asked for any of it.

    TMPDIR=$HOME/scratch/tmp ~/scratch/venv/bin/python -I rust/tools/notes_e2e.py

Needs Python Playwright and Chromium (/opt/pw-browsers/chromium). Screenshots in its work folder (NOTES_E2E_WORK, else
PARITY_FIXTURES/notes-e2e), removed at the end unless KEEP=1."""
import os
import re
import shutil
import struct
import subprocess
import sys
import threading
import zlib
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import capture_e2e as base  # noqa: E402  (the app, http and fixture helpers)

from pdf_highlights_e2e import pdf  # noqa: E402

base.WORK = Path(os.environ.get("NOTES_E2E_WORK") or base.FIXTURES / "notes-e2e")
check, until = base.check, base.until


def png(w, h):
    rows = b"".join(b"\0" + b"".join(bytes((40 + x * 200 // w, 120, 60 + y * 180 // h)) for x in range(w)) for y in range(h))
    part = lambda k, d: struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
    return b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0)) + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b"")


def add(app, name, data):
    mark = "notese2e"
    body = (f'--{mark}\r\nContent-Disposition: form-data; name="files"; filename="{name}"\r\nContent-Type: application/octet-stream\r\n\r\n'
            .encode() + data + f"\r\n--{mark}--\r\n".encode())
    import urllib.request
    q = urllib.request.Request(f"http://127.0.0.1:{app.port}/api/added", body, {**app.headers(), "Content-Type": f"multipart/form-data; boundary={mark}"})
    with urllib.request.urlopen(q, timeout=60) as r:
        return r.status


def a_site():
    """A web site with one picture: its port, and who asked for what."""
    asked = []

    class Site(BaseHTTPRequestHandler):
        def do_GET(self):
            asked.append((self.path, self.headers.get("user-agent", ""), self.headers.get("cookie")))
            body = png(64, 40)
            self.send_response(200)
            self.send_header("Content-Type", "image/png")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass
    s = HTTPServer(("127.0.0.1", 0), Site)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s, asked


def pasted_page(page, app, site, outside, work):
    server, asked = a_site()
    port = server.server_port
    try:
        # (the one address on this computer that pages may be read from: "localhost" stays refused)
        s = app.api("GET", "/api/ask/settings")[1]["settings"]
        s["web"]["allow_hosts"] = ["127.0.0.1"]
        st, v = app.api("PUT", "/api/ask/settings", {"settings": s})
        check(st == 200, f"the test site is allowed ({st})")
        page.goto(f"{site}/notes/m4")
        editor(page)
        page.evaluate("""html => { let d = new DataTransfer(); d.setData('text/html', html); d.setData('text/plain', 'Harbour walk');
            let at = getSelection().anchorNode; (at.nodeType === 1 ? at : at.parentElement).dispatchEvent(
              new ClipboardEvent('paste', {clipboardData: d, bubbles: true, cancelable: true, composed: true})); }""",
                      f'<p>Harbour walk</p><img src="http://127.0.0.1:{port}/boat.png"><p>Then home</p>'
                      f'<img src="http://localhost:{port}/private.png">')
        page.locator(".fusion-notes affine-image img").first.wait_for(timeout=30000)
        page.get_by_text("A picture was left out").first.wait_for(timeout=15000)
        check(page.locator(".fusion-notes affine-image").count() == 1, "the pasted page's picture is in the page, and the private one isn't")
        check([a[0] for a in asked] == ["/boat.png"], f"only the allowed address was asked, once ({asked})")
        check(asked and "Chrome" not in asked[0][1] and not asked[0][2], f"by Fusion, not the browser, and without cookies ({asked})")
        check(not [u for u in outside if "toeverything" in u or "localhost" in u], f"no service in between was asked ({outside})")
        page.get_by_text("Saved").first.wait_for(timeout=15000)
        server.shutdown()
        server.server_close()
        page.reload()
        page.locator(".fusion-notes affine-image img").first.wait_for(timeout=30000)
        check(page.locator(".fusion-notes affine-image img").first.evaluate("i => i.decode().then(() => i.naturalWidth)") == 64,
              "the site is gone and the picture is still there")
        page.screenshot(path=str(work / "4c-pasted.png"))
    finally:
        server.server_close()


def editor(page):
    page.locator(".fusion-notes affine-paragraph").first.wait_for(timeout=60000)
    last(page)


def last(page):
    """The caret in the last paragraph (BlockSuite takes a frame or two to follow a click)."""
    page.locator(".fusion-notes affine-paragraph").last.click()
    page.wait_for_timeout(250)


def put(page, words, name):
    """/ › From Fusion, some letters, and the file with that name."""
    page.keyboard.type("/")
    page.locator("affine-slash-menu").wait_for(timeout=10000, state="attached")
    page.keyboard.type("from", delay=60)
    page.get_by_text("From Fusion").first.click()
    page.locator("affine-linked-doc-popover").wait_for(timeout=10000, state="attached")
    page.keyboard.type(words, delay=40)
    menu = page.locator("affine-linked-doc-popover")
    menu.get_by_text(name).first.wait_for(timeout=15000)
    page.wait_for_timeout(400)
    menu.get_by_text(name).first.click()


def browser(app, env, work, pic, doc, plan):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(base.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(work), stdout=open(work / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    try:
        def answers():
            try:
                return base.http("GET", site + "/")[0]
            except OSError:
                return None
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path="/opt/pw-browsers/chromium" if Path("/opt/pw-browsers/chromium").exists() else None,
                                  args=["--no-sandbox", "--disable-gpu", "--no-proxy-server", "--autoplay-policy=no-user-gesture-required"])
            page = b.new_page(viewport={"width": 1440, "height": 1000}, device_scale_factor=2)
            errors, outside = [], []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("request", lambda r: outside.append(r.url) 
                    if r.url.startswith("http") and "127.0.0.1" not in r.url and "typekit.net" not in r.url else None)  # (React Spectrum's font)
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")

            # files put in a page
            page.goto(f"{site}/notes/m1")
            editor(page)
            page.keyboard.type("Before the launch we agreed on the budget:")
            page.keyboard.press("Enter")
            put(page, "budget rev", "Budget review")
            card = page.locator(".fu-embed").first
            card.wait_for(timeout=15000)
            check(card.get_by_role("link", name=re.compile("Budget review")).count() == 1, "a recording is shown in the page")
            card.get_by_role("button", name=re.compile("^Play")).click()
            card.get_by_role("button", name=re.compile("^Pause")).wait_for(timeout=15000)
            t = until("it plays", lambda: int(card.get_by_role("slider").input_value()), lambda v: v >= 1, 15)
            check(t >= 1, f"and plays there ({t}s in)")
            card.get_by_role("button", name=re.compile("^Pause")).click()
            for words, name in (("sunset", "sunset"), ("allot", "allotment")):
                last(page)
                put(page, words, name)
            page.locator(".fu-embed img[alt]").first.wait_for(timeout=15000)
            page.locator(".fu-embed").nth(2).wait_for(timeout=15000)
            check(page.locator(".fu-embed").count() == 3, f"a picture and a document too ({page.locator('.fu-embed').count()})")
            page.get_by_text("slugs").first.wait_for(timeout=15000)
            check(True, "the document shows how it starts")

            # @ and a person
            last(page)
            page.keyboard.type("Ask @ali", delay=60)
            menu = page.locator("affine-linked-doc-popover")
            menu.get_by_text(re.compile("Person, in")).first.wait_for(timeout=15000)
            page.wait_for_timeout(500)
            page.screenshot(path=str(work / "1-at.png"))
            menu.get_by_text(re.compile("Person, in")).first.click()
            page.keyboard.type(" about it.")
            check(page.locator(".fusion-notes affine-link", has_text="Ali").count() == 1, "@ali links to Ali")
            until("the page is kept", lambda: page.get_by_text("✓ Saved").count(), lambda n: n > 0, 20)
            page.wait_for_timeout(600)
            page.screenshot(path=str(work / "2-page.png"), full_page=True)

            page.reload()
            page.locator(".fu-embed").nth(2).wait_for(timeout=60000)
            check(page.locator(".fu-embed").count() == 3, "all three are there after a reload")
            check(page.locator(".fusion-notes affine-link", has_text="Ali").count() == 1, "and the link to Ali")
            page.get_by_text("Canvas", exact=True).first.click()
            page.wait_for_timeout(2500)
            check(page.locator(".fu-embed").count() == 3, f"and on the canvas ({page.locator('.fu-embed').count()})")
            page.screenshot(path=str(work / "3-canvas.png"))
            page.get_by_text("Page", exact=True).first.click()

            for ref in ("v2", "m5", pic, doc):
                st, v = app.api("GET", f"/api/refs?to={ref}")
                check(st == 200 and [r["ref"] for r in v["refs"]] == ["m1"], f"{ref} is mentioned in the page ({v})")
            page.goto(f"{site}/people/Ali")
            page.get_by_role("region", name="Mentioned in").first.wait_for(timeout=30000)
            check(page.get_by_role("region", name="Mentioned in").get_by_role("link").count() >= 1, "Ali's page says where Ali is mentioned")
            page.screenshot(path=str(work / "4-person.png"))

            # a highlight on a PDF, by its copied address
            st, h = app.api("POST", f"/api/resources/{plan}/highlights", {"page": 1, "rects": [[72, 657, 480, 672]], "quote": "open the shop",
                                                                          "color": "green", "comment": "ask [@Ali](/graph/node/v2) first"})
            check(st in (200, 201), f"a highlight is made ({st})")
            page.goto(f"{site}/notes/m3")
            editor(page)
            page.wait_for_timeout(400)
            page.evaluate("""url => { let d = new DataTransfer(); d.setData('text/plain', url);
                let at = getSelection().anchorNode; (at.nodeType === 1 ? at : at.parentElement).dispatchEvent(
                  new ClipboardEvent('paste', {clipboardData: d, bubbles: true, cancelable: true, composed: true})); }""",
                          f"{site}/resource/{plan}?highlight={h['id']}#ref={plan}")
            card = page.locator(".fu-embed").first
            card.get_by_text("open the shop").wait_for(timeout=15000)
            check("ask @Ali first" in card.inner_text(), "a highlight's address pasted shows its words and its comment")
            page.screenshot(path=str(work / "4b-highlight.png"))
            st, v = app.api("GET", "/api/refs?to=v2")
            check([r["what"] for r in v["refs"]] == ["note", "comment"], f"the comment on the PDF mentions Ali too ({v})")

            # a collection: all it holds, not only its files, in its own order
            st, c = app.api("POST", "/api/collections", {"name": "Shop opening"})
            app.api("POST", f"/api/collections/{c['id']}/things", {"action": "add", "refs": [doc, "m1", "v2"]})
            app.api("PUT", f"/api/collections/{c['id']}/order", {"refs": ["v2"], "first": True})
            page.goto(f"{site}/notes/m6")
            editor(page)
            page.wait_for_timeout(400)
            put(page, "shop op", "Shop opening")
            card = page.locator(".fu-embed").first
            card.locator("li").nth(2).wait_for(timeout=15000)
            held = card.locator("li").all_inner_texts()
            check(len(held) == 3 and "Ali" in held[0] and "Person" in held[0], f"a collection shows what's in it, a person first ({held})")
            page.screenshot(path=str(work / "4c-collection.png"))

            pasted_page(page, app, site, outside, work)

            # a comment
            page.goto(f"{site}/file/2", wait_until="networkidle")  # (its tabs are laid out as it loads)
            page.get_by_role("tab", name="Notes", exact=True).first.click()
            box = page.get_by_label("Notes on the recording")
            box.first.click()
            page.keyboard.type("Check with @sar", delay=60)
            page.get_by_role("option", name=re.compile("^Sara")).first.wait_for(timeout=15000)
            page.screenshot(path=str(work / "5-comment.png"))
            page.keyboard.press("Enter")
            page.keyboard.type("first")
            check(box.first.input_value() == "Check with @Sara first", f"the box shows the name ({box.first.input_value()!r})")
            page.get_by_role("button", name="Save", exact=True).first.click()
            v = until("it's saved", lambda: app.api("GET", "/api/refs?to=v3")[1]["refs"], lambda v: len(v) == 1, 10)
            check(v and v[0]["what"] == "comment" and v[0]["page_title"] == "Check with @Sara first", f"Sara is mentioned in it ({v})")

            # Ask
            page.goto(f"{site}/ask")
            field = page.locator("[contenteditable=true]").last
            field.click()
            page.keyboard.type("What did @ali", delay=60)
            page.get_by_role("menuitem", name=re.compile("^Ali")).first.wait_for(timeout=15000)
            page.screenshot(path=str(work / "6-ask.png"))
            page.keyboard.press("ArrowDown")
            page.keyboard.press("Enter")
            page.wait_for_timeout(500)
            page.keyboard.type("say?")
            asked = []
            page.on("request", lambda r: asked.append(r.post_data_json) if r.method == "POST" and r.url.endswith("/api/ask") else None)
            page.keyboard.press("Enter")
            until("it's asked", lambda: page.wait_for_timeout(100) or len(asked), lambda n: n == 1, 10)
            check(asked and asked[0]["question"] == "What did “Ali” [v2] say?", f"the question names what was tagged ({asked})")
            page.locator(".fu-mention", has_text="@Ali").first.wait_for(timeout=10000)
            check(page.locator(".fu-mention", has_text="@Ali").count() >= 1, "and shows it as a link")

            check(not errors, f"no errors on the pages ({errors[:4]})")
            check(not outside, f"nothing outside was asked ({outside[:4]})")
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
    app = base.App(env, home)
    app.start()
    try:
        # (an AI that isn't there: Ask takes the question, and that's all that's looked at)
        app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": "http://127.0.0.1:9/v1", "ai_model": "none", "ai_retries": 0})
        check(add(app, "sunset over the bay.png", png(640, 360)) == 200, "a picture added")
        check(add(app, "allotment.txt", b"What to plant at the allotment.\n\nThe slugs ate the lettuces again, so beans this year.\n") == 200, "a document added")
        check(add(app, "launch plan.pdf", pdf([("Launch plan", [(20, 72, 700, "Launch plan"), (12, 72, 660, "Goal: open the shop on 12 July.")], "")])) == 200, "a PDF added")
        got = until("both files are in", lambda: {r["name"]: r["ref"] for r in (app.api("GET", "/api/resources?limit=50")[1] or {}).get("resources", [])},
                    lambda v: any("sunset" in n for n in v) and {"allotment.txt", "launch plan.pdf"} <= set(v), 60)
        pic, doc = next(r for n, r in got.items() if "sunset" in n), got["allotment.txt"]
        browser(app, env, base.WORK, pic, doc, got["launch plan.pdf"])
    finally:
        app.stop()
    print(f"\n{len(base.PASSED)} passed, {len(base.FAILS)} failed")
    if base.FAILS:
        print(f"see {app.log}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(base.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
