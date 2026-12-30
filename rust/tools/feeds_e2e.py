"""Feeds (ADR-206), end to end with the real app and stand-in sites:

- a site followed by its plain address, found through its page; new posts are listed as new, the ones before as read;
- each is kept in the library, or only listed (`leave`) until it's kept or starred; a new post comes in by itself;
- read, starred, marked all, taken back; an episode downloaded only when asked for;
- a post shown as a page nothing runs in; the list out (OPML) and in again; what's new in the briefing;
- the Feeds page, on a computer and a phone, read by everyone (axe).

    python3 -I rust/tools/feeds_e2e.py

SHOTS=<folder> keeps pictures of the pages. Its work is PARITY_FIXTURES/feeds-e2e; KEEP=1 keeps it."""
import math
import os
import shutil
import struct
import subprocess
import sys
import threading
import time
from email.utils import formatdate
from http.server import BaseHTTPRequestHandler, HTTPServer
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import briefing_e2e as brief  # noqa: E402
import flows_e2e as base  # noqa: E402

d = brief.d
d.WORK = d.FIXTURES / "feeds-e2e"
check, until = d.check, d.until
SHOTS = os.environ.get("SHOTS")
BODY = "<p>Cut back the old wood once the frost has gone, and leave three buds on each stem.</p>" * 4


def tone():
    n = 8000
    data = b"".join(struct.pack("<h", int(9000 * math.sin(i / 8))) for i in range(n))
    return b"RIFF" + struct.pack("<I", 36 + len(data)) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 1, 8000, 16000, 2, 16) + b"data" + struct.pack("<I", len(data)) + data


class Sites(BaseHTTPRequestHandler):
    """A garden blog with a feed its page names, a news site whose feed has first lines only, and a podcast."""
    more = False
    asked = []

    def log_message(self, *a):
        pass

    def give(self, kind, body):
        body = body if isinstance(body, bytes) else body.encode()
        self.send_response(200)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        Sites.asked.append(self.path)
        at = f"http://127.0.0.1:{self.server.server_port}"
        item = lambda n, title, ago, body, more="": (f"<item><title>{title}</title><link>{at}/{n}</link><guid>{n}</guid><pubDate>{formatdate(time.time() - ago)}</pubDate>"
                                                     f"<description><![CDATA[{body}]]></description>{more}</item>")
        rss = lambda title, items: f'<?xml version="1.0"?><rss version="2.0"><channel><title>{title}</title><link>{at}/</link>{items}</channel></rss>'
        if self.path == "/garden":
            self.give("text/html", '<html><head><link rel="alternate" type="application/rss+xml" href="/garden.xml"></head><body>The garden</body></html>')
        elif self.path == "/garden.xml":
            items = "".join(item(f"rose-{n}", f"Rose {n}", 86400 * (n + 1), f'{BODY}<script>top.x=1</script><img src="{at}/dot.gif" width="1" height="1">') for n in range(8))
            if Sites.more:
                items = item("tulips", "Tulips for spring", 30, BODY) + items
            self.give("application/rss+xml", rss("The Garden Wall", items))
        elif self.path == "/news.xml":
            self.give("application/rss+xml", rss("Harbour News", "".join(item(f"story-{n}", f"Story {n} from the harbour", 3600 * (n + 1), "The ferry is late.") for n in range(3))))
        elif self.path.startswith("/story-"):
            self.give("text/html", f'<html><body><nav>Sections</nav><article><h1>Story</h1><p>The whole story of the ferry. {"It waited for the tide. " * 30}</p></article><footer>Adverts</footer></body></html>')
        elif self.path == "/show.xml":
            self.give("application/rss+xml", rss("Boat Talk", item("ep1", "Episode one: knots", 7200, "We talk about knots.", f'<enclosure url="{at}/ep1.wav" type="audio/wav" length="16044"/>')))
        elif self.path == "/ep1.wav":
            self.give("audio/wav", tone())
        elif self.path.startswith("/rose-") or self.path == "/tulips":
            self.give("text/html", f"<html><body><article><h1>Rose</h1>{BODY}</article></body></html>")
        else:
            self.send_response(404)
            self.end_headers()


def raw(app, path):
    """An answer that isn't JSON, as text."""
    return base.http("GET", f"http://127.0.0.1:{app.port}{path}", None, {"Authorization": f"Bearer {app.token}"})


def posts(app, more=""):
    return app.api("GET", f"/api/feeds/posts?limit=200{more}")[1]


def by_api(app, site):
    s = app.api("GET", "/api/ask/settings")[1]["settings"]
    s["web"]["allow_hosts"] = ["127.0.0.1"]
    app.api("PUT", "/api/ask/settings", {"settings": s})
    check(posts(app) == {"posts": [], "total": 0, "newest": 0}, "nothing to begin with")

    st, v = app.api("POST", "/api/feeds", {"url": f"{site}/garden", "first": 2, "group": "Outside"})
    check(st == 200 and v["feed"]["title"] == "The Garden Wall" and v["feed"]["episodes"] is False, f"a site is followed by its page ({st} {str(v)[:300]})")
    garden = v["feed"]["id"]
    v = until("its posts are listed", lambda: posts(app), lambda v: v["total"] == 8, 40)
    check([p["title"] for p in v["posts"]] == [f"Rose {n}" for n in range(8)], "the newest first")
    check([p["title"] for p in v["posts"] if not p["read"]] == ["Rose 0", "Rose 1"], f"two are new, as asked ({[(p['title'], p['read']) for p in v['posts']]})")
    check([p["kept"] for p in v["posts"]] == [True, True] + [False] * 6, "the new ones are kept in the library")
    v = until("they're in the library", lambda: posts(app, "&show=unread"), lambda v: all(p["ref"] for p in v["posts"]), 60)
    first = v["posts"][0]
    check(first["snippet"].startswith("Cut back the old wood"), f"their first words ({first['snippet'][:60]!r})")
    st, page = raw(app, f"/api/feeds/posts/{first['id']}/html")
    check(st == 200 and "three buds" in page and "<script" not in page and "dot.gif" not in page, f"a post is shown with nothing that runs or counts ({st})")

    # only listed, until it's kept
    st, v = app.api("POST", "/api/feeds", {"url": f"{site}/news.xml", "first": 3, "leave": True, "group": "News"})
    news = v["feed"]["id"]
    v = until("the news is listed", lambda: posts(app, f"&feed={news}"), lambda v: v["total"] == 3, 40)
    check(not any(p["kept"] or p["read"] for p in v["posts"]), "all new, none kept")
    story = v["posts"][0]
    st, v = app.api("GET", f"/api/feeds/posts/{story['id']}")
    check(st == 200 and v["words"].strip() and "<" not in v["words"] and v["next"] is None and v["post"]["title"] == story["title"], f"an assistant can read one that isn't kept ({v.get('words', v)!r:.80})")
    check(app.api("GET", "/api/feeds/posts/999999")[0] == 404, "one that isn't there says so")
    st, v = app.api("POST", "/api/feeds/posts", {"ids": [story["id"]], "starred": True})
    check(st == 200 and v["marked"] == 1, f"one is starred ({st} {v})")
    v = until("a star keeps it", lambda: posts(app, "&show=starred"), lambda v: v["posts"] and v["posts"][0]["ref"], 60)
    page = raw(app, f"/api/feeds/posts/{story['id']}/html")[1]
    check("whole story of the ferry" in page and "Adverts" not in page and "Sections" not in page, "the whole story, without the site around it")

    # an episode, only when asked for
    st, v = app.api("POST", "/api/feeds", {"url": f"{site}/show.xml", "leave": True})
    show = v["feed"]["id"]
    v = until("the podcast is listed", lambda: posts(app, f"&feed={show}"), lambda v: v["total"] == 1, 40)
    ep = v["posts"][0]
    check(ep["episode"] == "audio" and "/ep1.wav" not in Sites.asked, "an episode isn't downloaded by itself")
    st, v = app.api("POST", f"/api/feeds/posts/{ep['id']}/keep", {"episode": True})
    check(st == 200 and v["post"]["whole"] and "/ep1.wav" in Sites.asked, f"it is when it's asked for ({st} {str(v)[:200]})")

    # a new one comes in; marked, and taken back
    Sites.more = True
    st, v = app.api("POST", "/api/feeds/check", {"id": garden})
    check(st == 200 and v["taken"] == 1, f"a new post is taken in ({st} {v})")
    st, v = app.api("GET", "/api/briefing?when=morning")
    check("Tulips for spring" in str(v), f"the briefing tells of it ({v.get('text')})")
    check("/feeds?post=" in str(v), "and it opens in Feeds")
    before = app.api("GET", "/api/feeds")[1]
    check(before["unread"] == sum(f["unread"] for f in before["feeds"]) and before["starred"] == 1, f"counts ({before['unread']}, {before['starred']})")
    st, v = app.api("POST", "/api/feeds/posts", {"all": True, "read": True, "group": "Outside", "until": posts(app)["newest"]})
    check(v["marked"] == 3 and app.api("GET", "/api/feeds")[1]["unread"] == before["unread"] - 3, f"a group is marked as read ({v})")
    app.api("POST", "/api/feeds/posts", {"all": True, "read": False, "read_at": v["at"]})
    check(app.api("GET", "/api/feeds")[1]["unread"] == before["unread"], "and taken back, those three only")
    check([p["title"] for p in posts(app, "&q=tulips")["posts"]] == ["Tulips for spring"], "words find a post")

    # the list out and in; a site let go
    out = raw(app, "/api/feeds/export")[1]
    check("Outside" in out and "/garden.xml" in out, f"the list as OPML ({out[:200]})")
    app.api("DELETE", f"/api/feeds/{news}")
    v = posts(app)
    check([p["title"] for p in v["posts"] if p["feed"] == news] == [story["title"]], "a site let go leaves only what's starred")
    st, v = app.api("POST", "/api/feeds/import", {"opml": out, "first": 1, "leave": True})
    check(st == 200 and (v["added"], v["already"]) == (1, 2), f"the list comes in again, only what's missing ({v})")
    fs = app.api("GET", "/api/feeds")[1]["feeds"]
    check({f["title"]: f["group"] for f in fs}.get("Harbour News") == "News", "in its group")


def pages(app, env):
    from playwright.sync_api import sync_playwright
    port = base.free_port()
    web = subprocess.Popen([str(d.RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(d.WORK), stdout=open(d.WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    site = f"http://127.0.0.1:{port}"
    chrome = os.environ.get("CHROME") or next((c for c in ("/usr/bin/google-chrome", "/opt/pw-browsers/chromium",
             "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome") if Path(c).exists()), None)

    def answers():
        try:
            return base.http("GET", site + "/")[0]
        except OSError:
            return None

    def shot(page, name):
        if SHOTS:
            Path(SHOTS).mkdir(parents=True, exist_ok=True)
            page.screenshot(path=str(Path(SHOTS) / f"{name}.png"))
    try:
        until("the web app answers", answers, lambda s: s == 200, 30)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1400, "height": 900}, device_scale_factor=2 if SHOTS else 1)
            page.set_default_timeout(15000)
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{site}/feeds", wait_until="networkidle")
            row = page.locator(".fu-maillist li", has_text="Tulips for spring")
            row.wait_for()
            shot(page, "1-new")
            brief.readable(page, "Feeds")
            row.locator("a.fu-mailopen").click()
            page.get_by_role("heading", name="Tulips for spring").wait_for()
            words = page.frame_locator(".fu-feedread iframe").get_by_text("three buds").first
            words.wait_for()
            until("opening it is reading it", lambda: posts(app, "&q=tulips")["posts"][0]["read"], lambda r: r, 10)
            page.wait_for_timeout(500)
            shot(page, "2-post")
            brief.readable(page, "a post")
            page.keyboard.press("s")
            until("s stars it", lambda: posts(app, "&q=tulips")["posts"][0]["starred"], lambda r: r, 10)
            page.keyboard.press("j")
            page.get_by_role("heading", name="Tulips for spring").wait_for(state="detached")
            check("post=" in page.url, "j goes to the next one")
            page.keyboard.press("u")
            row.wait_for(state="detached")
            check(True, "back in the list, what's read has left it")
            page.get_by_role("button", name="All", exact=True).click()
            row.wait_for()
            page.locator(".fu-mailside").get_by_role("link", name="The Garden Wall").click()
            page.wait_for_url("**feed=*")
            page.get_by_role("button", name="Change The Garden Wall").click()
            page.get_by_role("textbox", name="Name").fill("Garden")
            page.wait_for_timeout(500)
            shot(page, "3-change")
            page.get_by_role("button", name="Save", exact=True).click()
            page.locator(".fu-mailside").get_by_role("link", name="Garden").wait_for()
            check(app.api("GET", "/api/feeds")[1]["feeds"][0]["group"] == "Outside", "a site is given another name, and stays in its group")
            page.goto(f"{site}/feeds", wait_until="networkidle")
            page.get_by_role("button", name="Mark all as read").click()
            page.get_by_text("You’ve read it all").wait_for()
            shot(page, "4-read-all")
            page.get_by_role("button", name="Undo").click()
            page.locator(".fu-maillist li").first.wait_for()
            check(True, "marked all, and Undo")
            page.locator(".fu-mailside").get_by_role("button", name="Follow").click()
            page.get_by_role("dialog").wait_for()
            page.wait_for_timeout(500)
            shot(page, "5-follow")
            page.keyboard.press("Escape")
            old = posts(app, "&q=Rose+7")["posts"][0]["id"]
            page.goto(f"{site}/feeds?post={old}", wait_until="networkidle")
            page.get_by_role("heading", name="Rose 7").wait_for()
            check(True, "a link to one post opens it, new or not")

            phone = b.new_page(viewport={"width": 390, "height": 844}, device_scale_factor=3 if SHOTS else 1, has_touch=True, is_mobile=True)
            phone.set_default_timeout(15000)
            phone.on("pageerror", lambda e: errors.append(str(e)))
            phone.goto(f"{site}/?token={app.token}", wait_until="networkidle")
            phone.goto(f"{site}/feeds?show=all", wait_until="networkidle")
            phone.locator(".fu-maillist li").first.wait_for()
            check(phone.evaluate("document.documentElement.scrollWidth <= innerWidth"), "nothing goes off the side of a phone")
            shot(phone, "6-phone")
            phone.get_by_role("button", name="What you follow").click()
            phone.wait_for_timeout(400)
            shot(phone, "7-phone-sites")
            phone.keyboard.press("Escape")
            phone.locator(".fu-mailveil").click(position={"x": 380, "y": 400}) if phone.locator(".fu-mailveil").count() else None
            phone.locator(".fu-maillist a").first.click()
            phone.locator(".fu-feedread iframe").wait_for()
            phone.wait_for_timeout(800)
            shot(phone, "8-phone-post")
            check(phone.evaluate("document.documentElement.scrollWidth <= innerWidth"), "nor in a post")
            check(not errors, f"no errors in the pages ({errors[:3]})")
            b.close()
    finally:
        web.terminate()
        web.wait()


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    server = HTTPServer(("127.0.0.1", 0), Sites)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    app = d.App(env, home)
    app.start()
    try:
        by_api(app, f"http://127.0.0.1:{server.server_port}")
        pages(app, env)
    finally:
        app.stop()
        server.shutdown()
    print(f"\n{len(d.PASSED)} passed, {len(d.FAILS)} failed")
    if d.FAILS:
        print(f"see {d.WORK / 'app.log'}")
        sys.exit(1)
    if os.environ.get("KEEP") != "1":
        shutil.rmtree(d.WORK, ignore_errors=True)


if __name__ == "__main__":
    main()
