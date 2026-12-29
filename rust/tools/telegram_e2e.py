"""Telegram (2026-12-02) end to end with the real app (rust/app/target/release/fusion) on a copy of the fixture's
home, against this script's stand-in for Telegram's Bot API (PYTTS_TELEGRAM_API points the app at it) and the
stand-in model (tests/fake_llm.py): the routes behind the app's guard (401 signed out, 405 with Allow, 403 without
X-Pytts), a token checked with Telegram before it's saved (secrets.yml, never shown), the pairing link and /start
with its code (a wrong code, a group, then the owner), a test message, a notification (POST
/api/notifications/test) arriving as an alert, questions to Ask (without an AI provider: the error in one sentence;
with the stand-in model: the answer, "typing...", the conversation kept, /new), /search and /status on the
fixture's recordings, strangers ignored, a revoked token stopping the polling, unlink and remove, what was read
confirmed to Telegram as the bot stops, and the token in no log. Then, when Playwright is there (python3's), the
settings page in headless Chrome: the token pasted, the link, linked, a test, what to send, the bot removed.

Run after `cargo build --release` in rust/app (and `npm --prefix web run build` for the page):
    python3 rust/tools/telegram_e2e.py
Its work (the home, logs, screenshots) is rust/app/target/telegram-e2e (or TELEGRAM_E2E_WORK), removed at the end
unless KEEP=1. Nothing here reaches Telegram itself."""
import html
import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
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

WORK = Path(os.environ.get("TELEGRAM_E2E_WORK") or ROOT / "rust/app/target/telegram-e2e")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS = []
# made up: the stand-in takes them, Telegram never would
TOKEN = "424242424:AAE2eFakeTokenNotRealAtAll_0123456789"
OTHER = "424242424:AAE2eAnotherFakeTokenNotReal_99999"
SECRET = "AAE2eFakeTokenNotRealAtAll"
OWNER, STRANGER_CHAT, GROUP = 4242, 777, -100123
STRANGER = "This is a private Fusion bot."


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
            return r.status, r.read().decode(), {k.lower(): v for k, v in r.headers.items()}
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode(), {k.lower(): v for k, v in e.headers.items()}
    except (urllib.error.URLError, ConnectionError) as e:
        return 0, str(e), {}


def jload(text):
    try:
        return json.loads(text)
    except ValueError:
        return {}


def wait(what, ok, seconds=30):
    end = time.time() + seconds
    while time.time() < end:
        v = ok()
        if v:
            return v
        time.sleep(0.2)
    check(False, f"{what} (waited {seconds}s)")
    return None


# ------------------------------------------------------------------------------------------- the Bot API

TAGS = {"b", "strong", "i", "em", "u", "ins", "s", "strike", "del", "a", "code", "pre", "tg-spoiler", "blockquote", "span"}
STYLE = {"b", "strong", "i", "em", "u", "ins", "s", "strike", "del", "tg-spoiler", "span"}


def nests(outer, inner):
    """Whether a tag may open inside another, as Telegram nests its entities: bold, italic and the like with anything
    but code and pre; of the rest only code inside pre, and anything but a quote inside a quote."""
    fixed = ("code", "pre")
    if outer in STYLE and inner in STYLE:
        return True
    if outer in STYLE or inner in STYLE:
        return outer not in fixed and inner not in fixed
    return (outer == "pre" and inner == "code") or (outer == "blockquote" and inner != "blockquote")


def html_problem(text):
    """What Telegram would refuse in this HTML (None: nothing)."""
    stack = []
    for m in re.finditer(r"<(/?)([a-zA-Z-]+)[^>]*>|&([^;\s]{0,8});?|[<>&]", text):
        if m.group(2):
            name = m.group(2)
            if name not in TAGS:
                return f"unsupported tag {name}"
            if m.group(1):
                if not stack or stack.pop() != name:
                    return f"unexpected end tag {name}"
            else:
                outer = next((o for o in stack if not nests(o, name)), None)
                if outer:
                    return f"{name} can't be inside {outer}"
                stack.append(name)
        elif m.group(0).startswith("&") and m.group(0).endswith(";"):
            ent = m.group(3)
            if ent not in ("lt", "gt", "amp", "quot") and not re.fullmatch(r"#x?[0-9a-fA-F]+", ent or ""):
                return f"unknown entity {ent}"
        else:
            return f"a lone {m.group(0)[:1]}"
    return f"unclosed {stack}" if stack else None


def visible(text, mode):
    return html.unescape(re.sub(r"<[^>]+>", "", text)) if mode == "HTML" else text


class FakeBot:
    """Telegram's Bot API as far as the bot uses it: getMe, getUpdates (a long poll that honours its offset),
    sendMessage, editMessageText, sendChatAction, setMyCommands. It refuses what Telegram would (bad HTML,
    more than 4096 characters) and, with `refuse`, every call (a revoked token)."""

    def __init__(self):
        self.bots = {TOKEN: {"id": 424242424, "is_bot": True, "first_name": "pytts e2e", "username": "pytts_e2e_bot"}}
        self.refuse = False
        self.cond = threading.Condition()
        self.updates, self.calls = [], []
        self.next_update, self.next_message = 9000, 1
        self.server = ThreadingHTTPServer(("127.0.0.1", 0), self.handler())
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def close(self):
        self.server.shutdown()

    def push(self, chat, kind, frm, name, text):
        with self.cond:
            uid = self.next_update
            self.next_update += 1
            self.updates.append({"update_id": uid, "message": {
                "message_id": uid, "date": int(time.time()), "text": text, "chat": {"id": chat, "type": kind},
                "from": {"id": frm, "is_bot": False, "first_name": name, "username": name.lower()}}})
            self.cond.notify_all()
        return uid

    def of(self, method):
        with self.cond:
            return [c for c in self.calls if c["method"] == method]

    def sent_to(self, chat):
        return [(c["body"].get("text", ""), c["body"].get("parse_mode")) for c in self.of("sendMessage")
                if c["body"].get("chat_id") == chat]

    def answer(self, token, method, body):
        with self.cond:
            self.calls.append({"method": method, "body": body, "at": time.time(), "token_ok": token in self.bots})
        me = self.bots.get(token)
        no = lambda code, d: (code, {"ok": False, "error_code": code, "description": d})  # noqa: E731
        if me is None or self.refuse:
            return no(401, "Unauthorized")
        if method == "getMe":
            return 200, {"ok": True, "result": me}
        if method == "getUpdates":
            offset, deadline = body.get("offset", 0), time.time() + body.get("timeout", 0)
            with self.cond:
                while True:
                    if self.refuse:
                        return no(401, "Unauthorized")
                    self.updates = [u for u in self.updates if u["update_id"] >= offset]
                    if self.updates or time.time() >= deadline:
                        return 200, {"ok": True, "result": list(self.updates)}
                    self.cond.wait(min(0.2, max(0.0, deadline - time.time())))
        if method in ("sendMessage", "editMessageText"):
            text, mode = body.get("text", ""), body.get("parse_mode")
            if mode == "HTML" and html_problem(text):
                return no(400, f"Bad Request: can't parse entities: {html_problem(text)}")
            if not visible(text, mode).strip():
                return no(400, "Bad Request: message text is empty")
            if len(visible(text, mode).encode("utf-16-le")) // 2 > 4096:
                return no(400, "Bad Request: message is too long")
            with self.cond:
                mid = self.next_message if method == "sendMessage" else body.get("message_id")
                self.next_message += method == "sendMessage"
            return 200, {"ok": True, "result": {"message_id": mid, "chat": {"id": body.get("chat_id")}, "text": text}}
        if method in ("sendChatAction", "setMyCommands"):
            return 200, {"ok": True, "result": True}
        return no(404, "Not Found")

    def handler(self):
        bot = self

        class H(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *a):
                pass

            def do_POST(self):
                n = int(self.headers.get("Content-Length") or 0)
                try:
                    body = json.loads(self.rfile.read(n) or b"{}")
                except ValueError:
                    body = {}
                first, _, method = self.path.strip("/").partition("/")
                status, answer = bot.answer(first[3:] if first.startswith("bot") else "", method, body)
                data = json.dumps(answer).encode()
                try:
                    self.send_response(status)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(data)))
                    self.end_headers()
                    self.wfile.write(data)
                except (BrokenPipeError, ConnectionResetError):
                    pass  # a long poll the bot gave up on (it stopped, or started again with a new token)
        return H


# ------------------------------------------------------------------------------------------- the app

class App:
    def __init__(self, env, port):
        self.env, self.port, self.proc, self.web = env, port, None, ""

    def start(self):
        log = open(WORK / "app.log", "a")
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(WORK),
                                     stdout=log, stderr=subprocess.STDOUT)
        for _ in range(300):
            time.sleep(0.1)
            tok = WORK / "home" / "web.token"
            if tok.is_file():
                self.web = tok.read_text().strip()
                if http("GET", f"http://127.0.0.1:{self.port}/api/info", headers=self.auth())[0] == 200:
                    return
        raise SystemExit("the app didn't start: see app.log")

    def auth(self, signed_in=True):
        h = {"X-Pytts": "1"}
        if signed_in:
            h["Authorization"] = f"Bearer {self.web}"
        return h

    def api(self, method, path, body=None, headers=None):
        status, text, _ = http(method, f"http://127.0.0.1:{self.port}{path}", body, headers or self.auth())
        return status, jload(text)

    def view(self):
        return self.api("GET", "/api/telegram")[1]

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def guard(app):
    base = f"http://127.0.0.1:{app.port}"
    status, _, _ = http("GET", f"{base}/api/telegram")
    check(status == 401, f"GET /api/telegram signed out: 401 ({status})")
    status, _, h = http("PUT", f"{base}/api/telegram", {}, app.auth())
    allow = h.get("allow", "")
    check(status == 405 and allow == "GET,HEAD,POST", f"PUT /api/telegram: 405, Allow {allow!r} ({status})")
    status, _, _ = http("PUT", f"{base}/api/telegram", {}, app.auth(signed_in=False))
    check(status == 401, f"a wrong method signed out: 401 ({status})")
    status, _, h = http("GET", f"{base}/api/telegram/token", None, app.auth())
    check(status == 405 and h.get("allow") == "DELETE", f"GET /api/telegram/token: 405, Allow DELETE ({status} {h.get('allow')})")
    status, _, h = http("DELETE", f"{base}/api/telegram/pair", None, app.auth())
    check(status == 405 and h.get("allow") == "POST", f"DELETE /api/telegram/pair: 405, Allow POST ({status})")
    status, text, _ = http("POST", f"{base}/api/telegram/pair", {}, {"Authorization": f"Bearer {app.web}"})
    check(status == 403 and "X-Pytts" in text, f"a change without X-Pytts: 403 ({status})")


def api_part(app, bot, llm, host):
    v = app.view()
    check(v.get("token") is False and v["polling"]["state"] == "off" and v["owner"] is None and v["send"] == "popups",
          f"no token at first: off, nothing linked, pop-ups ({v.get('polling')})")
    guard(app)

    # the token: checked with Telegram first, kept in secrets.yml, never given back
    status, v = app.api("POST", "/api/telegram", {"token": "not a token"})
    check(status == 400 and v.get("error", "").startswith("That isn't a bot token"), f"not a token: {v.get('error')}")
    status, v = app.api("POST", "/api/telegram", {"token": OTHER})
    check(status == 400 and v.get("error", "").startswith("Telegram didn't take that token"),
          f"a token Telegram refuses isn't saved: {v.get('error')}")
    check(not (WORK / "home" / "secrets.yml").exists() or "telegram" not in (WORK / "home" / "secrets.yml").read_text(),
          "nothing in secrets.yml for it")
    status, v = app.api("POST", "/api/telegram", {"token": TOKEN})
    check(status == 200 and v.get("token") is True and v.get("bot", {}).get("username") == "pytts_e2e_bot",
          f"the token saved, the bot named ({status} {v.get('bot')})")
    check(SECRET not in json.dumps(v), "the answer doesn't carry the token")
    secrets = WORK / "home" / "secrets.yml"
    check(f"telegram_bot_token: {TOKEN}" in secrets.read_text() or f"telegram_bot_token: '{TOKEN}'" in secrets.read_text(),
          "the token is in secrets.yml")
    check(oct(secrets.stat().st_mode & 0o777) == "0o600", "secrets.yml is 0600")
    v = wait("polling", lambda: (lambda x: x if x["polling"]["state"] == "polling" else None)(app.view()))
    commands = bot.of("setMyCommands")
    check(bool(commands) and [c["command"] for c in commands[-1]["body"]["commands"]] == ["start", "help", "search", "status", "new"],
          "the commands are set as the bot starts")
    polls = bot.of("getUpdates")
    check(bool(polls) and polls[0]["body"].get("timeout") == 50 and polls[0]["body"].get("allowed_updates") == ["message", "callback_query"],
          "getUpdates: a 50-second long poll for messages and button presses")

    # pairing: the link, a wrong code, a group, then the owner
    status, v = app.api("POST", "/api/telegram/pair")
    link = (v.get("pairing") or {}).get("link", "")
    code = link.rpartition("start=")[2]
    check(status == 200 and link.startswith("https://t.me/pytts_e2e_bot?start=") and len(code) == 8,
          f"the pairing link: {link}")
    check(v["pairing"]["until"] - time.time() > 590, "valid 10 minutes")
    tjson = WORK / "home" / "telegram.json"
    check(oct(tjson.stat().st_mode & 0o777) == "0o600" and SECRET not in tjson.read_text(), "telegram.json: 0600, no token")
    bot.push(STRANGER_CHAT, "private", STRANGER_CHAT, "Mallory", "/start WRONGCOD")
    r = wait("a reply to a wrong code", lambda: bot.sent_to(STRANGER_CHAT))
    check(r == [(STRANGER, None)], f"a wrong code: '{STRANGER}' ({r})")
    bot.push(GROUP, "group", 555, "Grouped", f"/start {code}")
    r = wait("a reply in the group", lambda: bot.sent_to(GROUP))
    check(r == [(STRANGER, None)] and app.view()["owner"] is None, "the right code in a group links no one")
    bot.push(OWNER, "private", OWNER, "Adeel", f"/start {code}")
    r = wait("the link's message", lambda: bot.sent_to(OWNER))
    hello = f"Linked to Fusion on {host}. You'll get alerts here; send a question to ask Fusion."
    check(bool(r) and r[0][0] == hello, f"linked: {r and r[0][0]!r}")
    v = app.view()
    saved = json.loads(tjson.read_text())
    check(v["owner"] and v["owner"]["id"] == OWNER and v["owner"]["first_name"] == "Adeel" and v["pairing"] is None,
          f"the owner is shown, the code used up ({v.get('owner')})")
    check(saved["chat"]["id"] == OWNER and saved["pairing"] is None, "telegram.json has the owner, no code")

    # a test message; a notification as an alert
    status, v = app.api("POST", "/api/telegram/test")
    r = wait("the test message", lambda: [t for t in bot.sent_to(OWNER) if t[0] == "Fusion is connected."])
    check(status == 200 and bool(r), "Send a test: 'Fusion is connected.'")
    status, _ = app.api("POST", "/api/notifications/test")
    alert = "<b>Notifications work</b>\nThis is how Fusion tells you things."
    r = wait("the notification as an alert", lambda: [t for t in bot.sent_to(OWNER) if t[0] == alert])
    check(status == 200 and bool(r) and r[0][1] == "HTML", "a notification reaches the chat (HTML, its title bold)")

    # a question without an AI provider: one sentence, pointing at /search
    n = len(bot.sent_to(OWNER))
    bot.push(OWNER, "private", OWNER, "Adeel", "What was said about the budget?")
    r = wait("the error", lambda: bot.sent_to(OWNER)[n:])
    said = r[0][0] if r else ""
    print("  no AI:", said)
    check(said.startswith("Fusion couldn't answer that: AI isn't set up") and said.endswith("Try /search with a few words instead."),
          "no AI provider: said in one sentence with /search")

    # with the stand-in model: the answer, typing... meanwhile, the conversation kept
    status, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url, "ai_model": "fake-1",
                                                   "ai_retries": 0})
    check(status == 200, f"the AI settings saved ({status})")
    before_typing = len(bot.of("sendChatAction"))
    n = len(bot.sent_to(OWNER))
    bot.push(OWNER, "private", OWNER, "Adeel", "What was said about the budget?")
    r = wait("the answer", lambda: bot.sent_to(OWNER)[n:], 90)
    answer = r[0] if r else ("", None)
    print("  answer:", visible(*answer)[:300].replace("\n", " | "))
    check(answer[1] == "HTML" and len(visible(*answer)) > 20 and not visible(*answer).startswith("Fusion couldn't"),
          "Ask answered through the app's own API")
    check(len(bot.of("sendChatAction")) > before_typing, "typing... while the job ran")
    first_chat = wait("the conversation kept", lambda: json.loads(tjson.read_text()).get("ask_chat"))
    check(isinstance(first_chat, int), f"ask_chat saved: {first_chat}")
    asked = len(llm.requests)
    n = len(bot.sent_to(OWNER))
    bot.push(OWNER, "private", OWNER, "Adeel", "And who said it?")
    r = wait("the follow-up's answer", lambda: bot.sent_to(OWNER)[n:], 90)
    history = json.dumps(llm.requests[asked:]) if len(llm.requests) > asked else ""
    check(bool(r) and "What was said about the budget?" in history, "the follow-up carries the conversation to the model")
    check(json.loads(tjson.read_text()).get("ask_chat") == first_chat, "the follow-up continued the same conversation")
    n = len(bot.sent_to(OWNER))
    bot.push(OWNER, "private", OWNER, "Adeel", "/new")
    r = wait("/new's reply", lambda: bot.sent_to(OWNER)[n:])
    check(bool(r) and r[0][0] == "A new conversation: your next question starts it."
          and json.loads(tjson.read_text()).get("ask_chat") is None, "/new forgets the conversation")

    # /search and /status on the fixture's recordings
    n = len(bot.sent_to(OWNER))
    bot.push(OWNER, "private", OWNER, "Adeel", "/search budget")
    r = wait("/search's answer", lambda: bot.sent_to(OWNER)[n:])
    found = r[0][0] if r else ""
    print("  /search:", found[:300].replace("\n", " | "))
    check("recording" in found and "match “budget”" in found and "Budget review" in found and "<b>budget</b>" in found.lower(),
          "/search: the recordings, the time and the line, the word in bold")
    n = len(bot.sent_to(OWNER))
    bot.push(OWNER, "private", OWNER, "Adeel", "/status")
    r = wait("/status's answer", lambda: bot.sent_to(OWNER)[n:])
    status_text = r[0][0] if r else ""
    print("  /status:", status_text.replace("\n", " | "))
    check(("transcrib" in status_text.lower() or "watching folders" in status_text.lower()) and "jobs" in status_text.lower(),
          "/status: the transcription and the jobs")

    # strangers: never acted on, one reply an hour
    asked = len(llm.requests)
    bot.push(STRANGER_CHAT, "private", STRANGER_CHAT, "Mallory", "What's in the recordings?")
    n = len(bot.sent_to(OWNER))
    bot.push(OWNER, "private", OWNER, "Adeel", "/help")
    wait("help after the stranger's message", lambda: bot.sent_to(OWNER)[n:])
    check(len(bot.sent_to(STRANGER_CHAT)) == 1 and len(llm.requests) == asked, "a stranger's question: no reply, no Ask")

    # a revoked token: polling stops, the page says why; a working token starts it again
    bot.refuse = True
    with bot.cond:
        bot.cond.notify_all()
    v = wait("refused", lambda: (lambda x: x if x["polling"]["state"] == "refused" else None)(app.view()))
    check(bool(v) and "revoked" in v["polling"]["error"], f"a refused token stops the polling: {v and v['polling']['error']}")
    polls = len(bot.of("getUpdates"))
    time.sleep(2)
    check(len(bot.of("getUpdates")) == polls, "and nothing more is polled")
    bot.refuse = False
    status, v = app.api("POST", "/api/telegram", {"token": TOKEN})
    wait("polling again", lambda: app.view()["polling"]["state"] == "polling")
    check(app.view()["owner"]["id"] == OWNER, "the same bot's token keeps the owner")
    n = len(bot.sent_to(OWNER))
    last = bot.push(OWNER, "private", OWNER, "Adeel", "/help")
    wait("help again", lambda: bot.sent_to(OWNER)[n:])

    # unlink: the owner is a stranger then; remove: the token gone, and what was read confirmed as it stops
    status, v = app.api("POST", "/api/telegram/unlink")
    check(status == 200 and v["owner"] is None, "unlinked")
    bot.push(OWNER, "private", OWNER, "Adeel", "/status")
    r = wait("the old owner's reply", lambda: [t for t in bot.sent_to(OWNER) if t[0] == STRANGER])
    check(bool(r), "unlinked, the old owner gets the stranger's reply")
    gone_at = time.time()
    status, v = app.api("DELETE", "/api/telegram/token")
    check(status == 200 and v["token"] is False and v["polling"]["state"] == "off" and v["owner"] is None,
          "Remove the bot: no token, off")
    check("telegram_bot_token" not in secrets.read_text(), "the token is gone from secrets.yml")
    acks = [c for c in bot.of("getUpdates") if c["at"] >= gone_at and c["body"].get("timeout") == 0]
    check(bool(acks) and acks[-1]["body"].get("offset", 0) > last, f"what was read is confirmed to Telegram as it stops ({acks[-1:]})")


def ui_part(app, bot, env):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        print("SKIP the page: no Playwright for this Python")
        return
    port = free_port()
    web = subprocess.Popen([str(RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(WORK), stdout=open(WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    try:
        wait("the web app answers", lambda: http("GET", f"http://127.0.0.1:{port}/")[0] == 200)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME,
                                  args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
            page = b.new_page(viewport={"width": 1400, "height": 1200})
            errors = []
            page.on("console", lambda m: errors.append(m.text) if m.type == "error" else None)
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.goto(f"http://127.0.0.1:{port}/?token={app.web}", wait_until="networkidle")
            page.goto(f"http://127.0.0.1:{port}/settings?q=telegram", wait_until="networkidle")
            sec = page.locator("#telegram-settings")
            sec.wait_for(timeout=30000)
            sec.scroll_into_view_if_needed()
            check(sec.get_by_text("1. Make a bot").count() == 1 and sec.get_by_role("link", name="@BotFather").count() == 1,
                  "page: step 1 links to @BotFather")
            check(sec.get_by_text("pass through Telegram’s servers").count() == 1, "page: says what passes through Telegram")
            sec.screenshot(path=str(WORK / "1-empty.png"))
            sec.get_by_label("Bot token").fill(TOKEN)
            sec.get_by_role("button", name="Save the token").click()
            sec.get_by_text("@pytts_e2e_bot").first.wait_for(timeout=20000)
            check(True, "page: the token saved shows @pytts_e2e_bot")
            check(SECRET not in page.content(), "page: the token isn't in the page")
            sec.get_by_text("Listening for messages").first.wait_for(timeout=20000)
            sec.get_by_role("button", name="Make a link").click()
            open_bot = sec.get_by_role("link", name="Open your bot and press Start")
            open_bot.wait_for(timeout=15000)
            href = open_bot.get_attribute("href") or ""
            check(href.startswith("https://t.me/pytts_e2e_bot?start="), f"page: the deep link ({href})")
            sec.screenshot(path=str(WORK / "2-link.png"))
            bot.push(OWNER, "private", OWNER, "Adeel", f"/start {href.rpartition('=')[2]}")
            sec.get_by_text("Linked to Adeel (@adeel)").wait_for(timeout=20000)
            check(True, "page: it notices the account linked")
            sec.screenshot(path=str(WORK / "3-linked.png"))
            n = len(bot.sent_to(OWNER))
            sec.get_by_role("button", name="Send a test").click()
            r = wait("the page's test", lambda: [t for t in bot.sent_to(OWNER)[n:] if t[0] == "Fusion is connected."])
            check(bool(r), "page: Send a test reaches the chat")
            everything = sec.get_by_role("radio", name="Everything in the bell")
            (everything if everything.count() else sec.get_by_text("Everything in the bell", exact=True)).first.click()
            wait("send: all saved", lambda: json.loads((WORK / "home" / "telegram.json").read_text()).get("send") == "all")
            check(json.loads((WORK / "home" / "telegram.json").read_text()).get("send") == "all", "page: what to send is saved")
            sec.get_by_role("button", name="Remove the bot").click()
            sec.get_by_role("button", name="Remove", exact=True).click()
            sec.get_by_text("1. Make a bot").wait_for(timeout=10000)
            wait("removed", lambda: app.view().get("token") is False)
            check(app.view().get("token") is False, "page: Remove the bot forgets the token")
            sec.screenshot(path=str(WORK / "4-removed.png"))
            check(not errors, f"page: no console errors {errors[:3]}")
            b.close()
    finally:
        web.send_signal(signal.SIGTERM)
        web.wait(timeout=30)


def main():
    if not RUST.is_file():
        raise SystemExit(f"build it first: {RUST}")
    if WORK.exists():
        shutil.rmtree(WORK)
    (WORK / "tmp").mkdir(parents=True)
    shutil.copytree(ROOT / "rust/fixture/home", WORK / "home")
    for n in ("pytts.db-shm", "pytts.db-wal"):
        (WORK / "home" / n).unlink(missing_ok=True)
    bot, llm = FakeBot(), FakeLLM()
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(WORK / "home"), LANG="C.UTF-8", TZ="UTC", TMPDIR=str(WORK / "tmp"),
               FUSION_BUILTIN_AI="0",  # "no AI" below means none at all, not Fusion's own model getting ready
               PYTTS_TELEGRAM_API=bot.url)
    app = App(env, free_port())
    app.start()
    try:
        api_part(app, bot, llm, socket.gethostname())
        ui_part(app, bot, env)
    finally:
        app.stop()
        llm.close()
        bot.close()
    logs = "\n".join(p.read_text(errors="replace") for p in [WORK / "app.log", *sorted((WORK / "home" / "logs").glob("*.log*"))]
                     if p.is_file())
    check(SECRET not in logs and "AAE2eAnother" not in logs, "no log has the token")
    check("Telegram: linked to Adeel" in logs, "the log says who was linked")
    print(f"\n{'ALL PASSED' if not FAILS else f'{len(FAILS)} FAILED: ' + '; '.join(FAILS)}")
    if not os.environ.get("KEEP") and not FAILS:
        shutil.rmtree(WORK, ignore_errors=True)
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
