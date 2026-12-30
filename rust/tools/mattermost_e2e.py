"""Mattermost end to end (ADR-207), with the real app (rust/app/target/release/fusion) on a copy of the fixture's home,
against this script's stand-in for a Mattermost server and the stand-in model (tests/fake_llm.py). All of it is invented:

- the routes are behind the app's guard; a wrong password and an address that isn't Mattermost say so;
- a server is connected by signing in, with a bot; no token is ever given back, or in a log;
- a channel's past comes in: a document a day, found by its words, with who wrote what; a file sent there is a file of
  its own; who wrote is on the page of the person with that name; what's said later joins its day;
- the bot answers its owner in a direct message, and nobody else, until they're added; a search from the chat;
- in words: the assistant's action reads one more channel;
- off, nothing is read or answered; disconnected, what came in stays;
- with Playwright there (python3's), the settings page: connect, choose a channel, the state, disconnect.

Run after `cargo build --release` in rust/app (and `npm --prefix web run build` for the page):
    TMPDIR=$HOME/scratch/tmp python3 rust/tools/mattermost_e2e.py
Its work is MATTERMOST_E2E_WORK, else PARITY_FIXTURES/mattermost-e2e, removed at the end unless KEEP=1. The pictures of
the page stay in SHOTS when that's set."""
import json
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlparse

sys.path.insert(0, str(Path(__file__).resolve().parent))
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "tests"))
os.environ.setdefault("DOCUMENTS_E2E_WORK", os.environ.get("MATTERMOST_E2E_WORK") or str(
    Path(os.environ.get("PARITY_FIXTURES") or Path.home() / "scratch/fixtures") / "mattermost-e2e"))
import documents_in_e2e as base  # noqa: E402
from documents_in_e2e import App, FAILS, PASSED, RUST, WORK, check, until  # noqa: E402
from fake_llm import FakeLLM  # noqa: E402

DAY = 86_400_000
PASSWORD, SESSION, BOT = "right-invented-password", "invented-session-token-1", "invented-bot-token-2"
USERS = [
    {"id": "mira", "username": "mira", "first_name": "Mira", "last_name": "Quill", "nickname": "", "email": "mira@example.org"},
    {"id": "tomas", "username": "tomas", "first_name": "Tomas", "last_name": "Reed", "nickname": "", "email": "tomas@example.org"},
    {"id": "bot", "username": "fusion", "first_name": "", "last_name": "", "nickname": "", "email": "", "is_bot": True},
]


class Server:
    """A Mattermost server's API, as much of it as Fusion asks. It has no WebSocket, so the bot asks every few seconds."""

    def __init__(self):
        self.lock, self.posts, self.n, self.files = threading.Lock(), [], 0, {}
        self.channels = [self.channel("garden", "O", "Garden", ["mira", "tomas"]), self.channel("shed", "P", "Shed", ["mira"]),
                         self.channel("dm-mira", "D", "", ["mira", "bot"], "bot__mira"),
                         self.channel("dm-tomas", "D", "", ["tomas", "bot"], "bot__tomas")]
        me = self

        class H(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *a):
                pass

            def do_GET(self):
                me.answer(self, "GET")

            def do_POST(self):
                me.answer(self, "POST")

        self.http = ThreadingHTTPServer(("127.0.0.1", 0), H)
        self.url = f"http://127.0.0.1:{self.http.server_address[1]}"
        threading.Thread(target=self.http.serve_forever, daemon=True).start()

    @staticmethod
    def channel(cid, kind, title, members, name=None):
        return {"id": cid, "type": kind, "display_name": title, "name": name or cid, "team_id": "" if kind == "D" else "t1",
                "members": members, "last_post_at": 0, "delete_at": 0}

    def say(self, channel, who, text, at=None, files=()):
        with self.lock:
            self.n += 1
            at = at or int(time.time() * 1000)
            p = {"id": f"p{self.n:05}", "create_at": at, "update_at": at, "delete_at": 0, "user_id": who, "channel_id": channel,
                 "root_id": "", "message": text, "type": "", "file_ids": [f[0] for f in files],
                 "metadata": {"files": [{"id": i, "name": n, "size": len(d)} for i, n, d in files]}}
            self.files.update({i: d for i, _, d in files})
            self.posts.append(p)
            for c in self.channels:
                if c["id"] == channel:
                    c["last_post_at"] = max(c["last_post_at"], at)
            return p["id"]

    def said(self, channel):
        with self.lock:
            return [p["message"] for p in self.posts if p["channel_id"] == channel and p["user_id"] == "bot"]

    def answer(self, h, method):
        n = int(h.headers.get("Content-Length") or 0)
        raw = h.rfile.read(n) if n else b""
        body = json.loads(raw) if raw else None
        u = urlparse(h.path)
        status, out, more = self.route(method, u.path.removeprefix("/api/v4/"), {k: v[0] for k, v in parse_qs(u.query).items()},
                                       body, (h.headers.get("Authorization") or "").removeprefix("Bearer "))
        data = out if isinstance(out, bytes) else json.dumps(out).encode()
        h.send_response(status)
        h.send_header("Content-Type", "application/octet-stream" if isinstance(out, bytes) else "application/json")
        h.send_header("Content-Length", str(len(data)))
        for k, v in more.items():
            h.send_header(k, v)
        h.end_headers()
        h.wfile.write(data)

    def route(self, method, path, q, body, token):
        def no(status, code):
            return status, {"id": code, "message": "no", "status_code": status}, {}
        if path == "system/ping":
            return 200, {"status": "OK"}, {}
        if path == "users/login":
            ok = body["login_id"] == "mira" and body["password"] == PASSWORD
            return (200, USERS[0], {"Token": SESSION}) if ok else no(401, "api.user.login.invalid_credentials_email_username")
        me = {SESSION: "mira", BOT: "bot"}.get(token)
        if not me:
            return no(401, "api.context.session_expired.app_error")
        parts = path.split("/")
        mine = [c for c in self.channels if me in c["members"]]
        if path == "users/me":
            return 200, next(u for u in USERS if u["id"] == me), {}
        if path == "users/logout":
            return 200, {"status": "OK"}, {}
        if path == "users/me/teams":
            return 200, [{"id": "t1", "display_name": "Home"}], {}
        if path == "users/me/channels":
            return 200, mine, {}
        if path == "users/ids":
            return 200, [u for u in USERS if u["id"] in body], {}
        if path.startswith("users/username/"):
            got = [u for u in USERS if u["username"] == parts[2]]
            return (200, got[0], {}) if got else no(404, "store.sql_user.get_by_username.app_error")
        if path.endswith("/typing"):
            return 200, {"status": "OK"}, {}
        if parts[0] == "files":
            return (200, self.files[parts[1]], {}) if parts[1] in self.files else no(404, "app.file_info.get.app_error")
        if method == "POST" and path == "posts":
            return 201, {"id": self.say(body["channel_id"], me, body["message"])}, {}
        if parts[0] == "channels" and parts[-1] == "posts":
            if not any(c["id"] == parts[1] for c in mine):
                return no(403, "api.context.permissions.app_error")
            with self.lock:
                all_ = sorted((p for p in self.posts if p["channel_id"] == parts[1]), key=lambda p: (-p["create_at"], p["id"]))
            if "since" in q:
                some = [p for p in all_ if p["update_at"] > int(q["since"])][:1000]
            else:
                ids = [p["id"] for p in all_]
                at = ids.index(q["before"]) + 1 if q.get("before") in ids else 0
                some = all_[at:at + int(q.get("per_page", 60))]
            return 200, {"order": [p["id"] for p in some], "posts": {p["id"]: p for p in some}}, {}
        print(f"     (the stand-in has no {method} {path})")
        return no(404, "none")


def page(app, env, server, shots):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("     (no Playwright: the page isn't looked at)")
        return
    from pages_sweep import CHROME
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    web = subprocess.Popen([str(RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(WORK), stdout=open(WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    try:
        until("the web app", lambda: answers(port), lambda ok: ok, 30)
        look(app, port, server, shots, sync_playwright, CHROME)
    finally:
        web.terminate()
        web.wait()


def answers(port):
    try:
        return base.OPEN.open(f"http://127.0.0.1:{port}/", timeout=5).status == 200
    except OSError:
        return False


def look(app, port, server, shots, sync_playwright, chrome):
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=chrome, args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        pg = b.new_page(device_scale_factor=2, viewport={"width": 1280, "height": 1000})
        pg.set_default_timeout(15000)
        errors = []
        pg.on("pageerror", lambda e: errors.append(str(e)))

        def shot(name):
            if shots:
                pg.screenshot(path=str(Path(shots) / f"{name}.png"), full_page=True)
        pg.goto(f"http://127.0.0.1:{port}/?token={app.token}", wait_until="networkidle")
        pg.goto(f"http://127.0.0.1:{port}/settings/connected", wait_until="networkidle")
        pg.get_by_role("button", name="Connect Mattermost").click()
        d = pg.get_by_role("dialog")
        d.get_by_label("Server address").fill(server.url)
        d.get_by_label("Email or username").fill("mira")
        d.get_by_label("Password").fill("wrong")
        d.get_by_role("button", name="Connect", exact=True).click()
        d.get_by_text("That didn’t work").wait_for()
        shot("1-wrong")
        d.get_by_label("Password").fill(PASSWORD)
        d.get_by_label("Bot’s token").fill(BOT)
        d.get_by_role("button", name="Connect", exact=True).click()
        d.wait_for(state="detached")
        check(pg.get_by_text("Bot: @fusion").is_visible(), "the page: connected by signing in, with the bot")
        shot("2-connected")
        pg.get_by_role("button", name="Choose channels").click()
        d = pg.get_by_role("dialog")
        d.get_by_text("Garden · Home").click()
        shot("3-choose")
        d.get_by_role("button", name="Read it").click()
        d.wait_for(state="detached")
        pg.get_by_text("message").first.wait_for(timeout=20000)
        shot("4-reading")
        pg.get_by_role("textbox", name="Someone else it answers").fill("tomas")
        pg.get_by_role("button", name="Add", exact=True).click()
        warn = pg.locator("section[role=alertdialog]")
        check("everything in your library" in warn.inner_text(), "the page: adding someone says what they can ask about")
        shot("5-add")
        warn.get_by_role("button", name="Answer them").click()
        pg.get_by_role("button", name="Stop answering tomas").wait_for()
        pg.get_by_role("button", name="Disconnect").click()
        pg.locator("section[role=alertdialog]").get_by_role("button", name="Disconnect").click()
        pg.get_by_role("button", name="Connect Mattermost").wait_for()
        check(not errors, f"the page: channel chosen, person added, disconnected, no errors {errors[:2]}")
        b.close()


def main():
    if not RUST.is_file():
        raise SystemExit(f"build it first: {RUST}")
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    home, env = base.make_home()
    app, mm, llm = App(env, home), Server(), FakeLLM()
    then = int(time.time() * 1000) // DAY * DAY - 3 * DAY + 10 * 3_600_000
    mm.say("garden", "tomas", "The persimmon tree has three fruits", then)
    mm.say("garden", "mira", "Water it twice, here's the plan", then + 60_000,
           [("f1", "plan.txt", b"Mulch the persimmon with straw in autumn.")])
    mm.say("shed", "mira", "The ladder is behind the wheelbarrow", then)
    try:
        app.start()
        app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url, "ai_model": "fake-1", "ai_retries": 0})
        token, app.token = app.token, "wrong"
        check(app.api("GET", "/api/mattermost")[0] == 401, "signed out: 401")
        app.token = token
        st, v = app.api("GET", "/api/mattermost")
        check(st == 200 and v["servers"] == [], "nothing is connected at first")
        st, v = app.api("POST", "/api/mattermost", {"url": f"http://127.0.0.1:{app.port}", "token": "x"})
        check(st == 400, f"an address that isn't Mattermost: {v}")
        st, v = app.api("POST", "/api/mattermost", {"url": mm.url, "login": "mira", "password": "wrong"})
        check(st == 400 and "wrong" not in json.dumps(v).lower().replace("is wrong", ""), f"a wrong password: {v}")
        # somebody Fusion knows by that name
        app.add([("letter.txt", b"Dear Tomas, the kettle is mended.")])
        hits = until("a letter", lambda: base.found(app, "kettle"), lambda h: h, 60)
        st, v = app.api("PUT", f"/api/resources/{hits[0]['resource_id']}/people", {"people": ["Tomas Reed"]})
        check(st == 200, f"a letter is about Tomas Reed: {st} {v}")
        page(app, env, mm, os.environ.get("SHOTS"))
        st, v = app.api("POST", "/api/mattermost", {"url": mm.url, "login": "mira", "password": PASSWORD, "bot_token": BOT})
        check(st == 200, f"connected: {st} {'' if st == 200 else v}")
        sid = v["server"]["id"]
        st, v = app.api("GET", f"/api/mattermost/{sid}/channels")
        check(st == 200 and {c["name"] for c in v["channels"]} >= {"Garden", "Shed"}, "its channels are listed")
        app.api("PUT", f"/api/mattermost/{sid}/channels", {"channels": [{"id": "garden", "from": "month", "files": True}]})
        hits = until("the channel's day", lambda: base.found(app, "persimmon"), lambda h: len(h) >= 2, 90)
        names = [h.get("name") or h.get("title") or "" for h in hits]
        check(any("Garden" in n for n in names), f"the channel's day is a document found by its words: {names}")
        check(any("plan" in n for n in names), "the file sent there is a file of its own")
        chat = next((h for h in hits if "Garden" in (h.get("name") or h.get("title") or "")), {})
        rid = chat.get("resource_id") or chat.get("id")
        text = json.dumps(app.api("GET", f"/api/resources/{rid}/reader")[1]) if rid else ""
        check("Tomas Reed" in text and "three fruits" in text, "with who wrote what")
        got = until("the person", lambda: json.dumps(app.api("GET", "/api/people/Tomas%20Reed/resources")[1]),
                    lambda t: "in the chat" in t, 30)
        check("in the chat" in got, "who wrote is linked to the person known by that name")
        # more on the same day: the same document, read again
        mm.say("garden", "mira", "A quince arrived as well", then + 120_000)
        with mm.lock:
            mm.posts[-1]["update_at"] = int(time.time() * 1000)
        app.api("POST", f"/api/mattermost/{sid}/check")
        hits = until("what was said later", lambda: base.found(app, "quince"), lambda h: h, 150)
        check({h.get("resource_id") or h.get("id") for h in hits} == {rid}, "what's said later joins its day, not a second document")
        text = json.dumps(app.api("GET", f"/api/resources/{rid}/reader")[1])
        check(text.count("three fruits") == 1 and "quince" in text, "the day is read again whole, nothing twice")

        # talking
        asked = len(llm.requests)
        mm.say("dm-mira", "mira", "When do we mulch the persimmon?")
        said = until("the bot's answer", lambda: mm.said("dm-mira"), lambda s: s, 60)
        check(bool(said) and len(llm.requests) > asked, f"the bot answers its owner: {said[-1:]}")
        mm.say("dm-mira", "mira", "!search persimmon")
        n = len(said)
        said = until("a search", lambda: mm.said("dm-mira"), lambda s: len(s) > n, 40)
        check("Garden, " in said[-1], f"!search: {said[-1][:120]}")
        asked = len(llm.requests)
        mm.say("dm-tomas", "tomas", "What does Mira write about me?")
        said = until("the reply to a stranger", lambda: mm.said("dm-tomas"), lambda s: s, 40)
        check(len(said) == 1 and len(llm.requests) == asked, f"somebody else gets one short reply and no answer: {said}")
        app.api("PATCH", f"/api/mattermost/{sid}", {"allow": "tomas"})
        mm.say("dm-tomas", "tomas", "How many fruits has the tree?")
        said = until("the added person's answer", lambda: mm.said("dm-tomas"), lambda s: len(s) > 1, 60)
        check(len(said) > 1 and len(llm.requests) > asked, "once added, they're answered")

        # one more channel, by its id alone (what the assistant's action sends)
        app.api("PUT", f"/api/mattermost/{sid}/channels", {"add": "shed", "from": "all"})
        check(bool(until("the other channel", lambda: base.found(app, "wheelbarrow"), lambda h: h, 60)), "one more channel, by its id alone")

        app.api("PATCH", f"/api/mattermost/{sid}", {"on": False})
        n = len(mm.said("dm-mira"))
        mm.say("dm-mira", "mira", "Are you there?")
        time.sleep(12)
        check(len(mm.said("dm-mira")) == n, "turned off, it answers nobody")
        st, v = app.api("GET", "/api/mattermost")
        shown = json.dumps(v)
        check(app.api("DELETE", f"/api/mattermost/{sid}")[0] == 200 and app.api("GET", "/api/mattermost")[1]["servers"] == [], "disconnected")
        check(bool(base.found(app, "persimmon")), "what it brought stays")
        app.stop()
        logs = "".join(p.read_text(errors="replace") for p in [WORK / "app.log", *home.glob("logs/*")] if p.is_file())
        kept = "".join(p.read_text(errors="replace") for p in home.glob("*.json"))
        check(not any(s in shown + logs + kept for s in (SESSION, BOT, PASSWORD)), "no token or password in an answer, a log or a settings file")
        check(SESSION not in (home / "secrets.yml").read_text() if (home / "secrets.yml").is_file() else True, "its tokens are forgotten")
        check(not re.search(r"panicked", logs), "no crash in the log")
    finally:
        app.stop()
        llm.close()
        mm.http.shutdown()
        if not os.environ.get("KEEP"):
            shutil.rmtree(WORK, ignore_errors=True)
    print(f"{len(PASSED)} passed, {len(FAILS)} failed")
    raise SystemExit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
