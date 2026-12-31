"""#139 end to end with the real app (rust/app/target/release/fusion) on a copy of the fixture's home:
the settings and secrets as the app saves them (mcp.json, secrets.yml beside the AI key), the MCP endpoint
(initialize, tools/list, Ask's tools and the API's on the fixture's recordings), the quick tunnel with the
stand-in cloudflared (rust/mcp/examples/fake_cloudflared.rs) started and stopped from the API and the web app,
only /mcp behind it, Fusion's named actions done by an app with the token and by one that signed in with OAuth
(ADR-223: what can be undone happens, a delete waits for the owner on the Approvals page, the switch in Settings), the API refusing a tunnel's Host, cloudflared ending when the app is killed, and the
settings page in headless Chrome (Playwright, /usr/bin/google-chrome).

Run after `cargo test --release` in rust/mcp (it builds the stand-in) and `cargo build --release` in rust/app:
    python3 rust/tools/mcp_e2e.py
Its work (the home, logs, screenshots) is rust/app/target/mcp-e2e, removed at the end unless KEEP=1."""
import base64
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.parse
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
FAKE = ROOT / "rust/app/target/release/examples/fake_cloudflared"
WORK = ROOT / "rust/app/target/mcp-e2e"
API, MCP, UI = 18950, 18951, 18952
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS = []


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    if not ok:
        FAILS.append(what)


def http(method, url, body=None, headers=None):
    data = None if body is None else (body if isinstance(body, bytes) else json.dumps(body).encode())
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


class App:
    def __init__(self, env):
        self.env = env
        self.proc = None
        self.web = ""

    def start(self):
        log = open(WORK / "app.log", "a")
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(API)], env=self.env, cwd=str(WORK),
                                     stdout=log, stderr=subprocess.STDOUT)
        for _ in range(300):
            time.sleep(0.1)
            tok = WORK / "home" / "web.token"
            if tok.is_file():
                self.web = tok.read_text().strip()
                if http("GET", f"http://127.0.0.1:{API}/api/info", headers=self.auth())[0] == 200:
                    return
        raise SystemExit("the app didn't start: see app.log")

    def auth(self):
        return {"Authorization": f"Bearer {self.web}", "X-Pytts": "1"}

    def api(self, method, path, body=None):
        status, text = http(method, f"http://127.0.0.1:{API}{path}", body, self.auth())
        return status, jload(text)


def mcp(token, msg, host=None, port=MCP, path="/mcp"):
    h = {"Accept": "application/json, text/event-stream", "MCP-Protocol-Version": "2025-06-18"}
    if token:
        h["Authorization"] = f"Bearer {token}"
    if host:
        h["Host"] = host
    status, text = http("POST", f"http://127.0.0.1:{port}{path}", msg, h)
    return status, jload(text)


def call(token, name, args):
    return mcp(token, {"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": name, "arguments": args}})


INIT = {"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "1"}}}


def records():
    path = WORK / "bin" / "record"
    out = []
    for line in (path.read_text().splitlines() if path.is_file() else []):
        fields, _, args = line.partition(" args=")
        d = dict(f.split("=", 1) for f in fields.split())
        d["args"] = args
        out.append(d)
    return out


def alive(pid):
    try:
        os.kill(int(pid), 0)
        return True
    except OSError:
        return False


def wait(what, ok, seconds=30):
    end = time.time() + seconds
    while time.time() < end:
        v = ok()
        if v:
            return v
        time.sleep(0.2)
    check(False, f"{what} (waited {seconds}s)")
    return None


def said(token, name, args):
    """The tool's text, and whether it's an error."""
    r = call(token, name, args)[1].get("result", {})
    return r.get("content", [{}])[0].get("text", ""), r.get("isError") is True


def tools_of(token):
    v = mcp(token, {"jsonrpc": "2.0", "id": 2, "method": "tools/list"})[1]
    return {t["name"]: t for t in v.get("result", {}).get("tools", [])}


def sign_in(app, name):
    """An app that signs in with OAuth and asks for nothing but reading; the owner allows it. Its access token."""
    base, back = f"http://127.0.0.1:{MCP}", "http://127.0.0.1:9/back"
    client = jload(http("POST", f"{base}/oauth/register", {"client_name": name, "redirect_uris": [back],
                                                          "token_endpoint_auth_method": "none"})[1])["client_id"]
    verifier = "invented-verifier-invented-verifier-invented-verifier"
    challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
    q = urllib.parse.urlencode({"response_type": "code", "client_id": client, "redirect_uri": back, "state": "s",
                                "scope": "fusion.read", "code_challenge": challenge, "code_challenge_method": "S256",
                                "resource": f"{base}/mcp"})
    http("GET", f"{base}/oauth/authorize?{q}")
    ask = app.api("GET", "/api/mcp")[1]["oauth"]["requests"][-1]
    app.api("POST", "/api/mcp/oauth/answer", {"request": ask["id"], "allow": True})
    to = jload(http("GET", f"{base}/oauth/authorize/wait?request={ask['id']}")[1])["redirect"]
    code = urllib.parse.parse_qs(urllib.parse.urlparse(to).query)["code"][0]
    form = urllib.parse.urlencode({"grant_type": "authorization_code", "code": code, "client_id": client,
                                   "redirect_uri": back, "code_verifier": verifier}).encode()
    req = urllib.request.Request(f"{base}/oauth/token", data=form,
                                 headers={"Content-Type": "application/x-www-form-urlencoded"})
    with OPEN.open(req, timeout=30) as r:
        return json.loads(r.read())["access_token"]


def collections(app):
    v = app.api("GET", "/api/collections")[1]
    return {c["name"]: c["id"] for c in (v if isinstance(v, list) else v.get("collections", []))}


def waiting(app):
    v = app.api("GET", "/api/approvals?state=pending")[1]
    return [a for a in (v if isinstance(v, list) else v.get("approvals", [])) if a["state"] == "pending"]


def acts(app, token):
    """Fusion's named actions over MCP (ADR-223). Returns the signed-in app's token, able to do things."""
    ts = tools_of(token)
    new = {"find_actions", "look_with_action", "do_action", "action_result", "undo_action"}
    check(new <= set(ts), "actions: the MCP token has the five tools")
    check(ts["look_with_action"]["annotations"]["readOnlyHint"] is True
          and not ts["do_action"]["annotations"].get("readOnlyHint"), "actions: looking is marked as reading, doing isn't")
    t, bad = said(token, "find_actions", {"find": "add a to-do"})
    check(not bad and "todo_add" in t, f"find_actions finds adding a to-do ({t[:120]})")
    t, bad = said(token, "find_actions", {})
    check(not bad and "Email (" in t and "Calendar (" in t, "find_actions with nothing gives the areas")

    # what can be undone happens at once, and is taken back
    t, bad = said(token, "do_action", {"action": "collection_create", "args": {"name": "Made by an app"}})
    check(not bad and "Made by an app" in collections(app), f"do_action makes a collection ({t[:160]})")
    step = re.search(r"done as step (\S+?)[:;]", t)
    t, bad = said(token, "undo_action", {"step": step.group(1) if step else "?"})
    check(not bad and "Made by an app" not in collections(app), f"undo_action takes it back ({t[:120]})")
    t, bad = said(token, "look_with_action", {"action": "collections"})
    check(not bad and t.strip().startswith(("[", "{")), f"look_with_action reads ({t[:80]})")
    t, bad = said(token, "look_with_action", {"action": "collection_create", "args": {"name": "Sly"}})
    check(bad and "Sly" not in collections(app), "look_with_action changes nothing")

    # what it can't do at all
    for name, args in (("fusion_api", {"method": "GET", "path": "/api/settings"}), ("dataset_freeze", {}), ("undo_last", {})):
        t, bad = said(token, "do_action", {"action": name, "args": args})
        check(bad, f"{name} isn't for apps ({t[:90]})")

    # an app that signed in only reads, until the owner turns it on
    theirs = sign_in(app, "Invented Helper")
    check(not new & set(tools_of(theirs)), "signed in to read: the tools that do things aren't listed")
    t, bad = said(theirs, "do_action", {"action": "collection_create", "args": {"name": "No"}})
    check(bad and "Can do things in Fusion" in t and "No" not in collections(app), "and are refused, saying what to turn on")
    mine = app.api("GET", "/api/mcp")[1]["oauth"]["apps"][0]["id"]
    check(app.api("POST", "/api/mcp/oauth/act", {"id": mine, "on": True})[0] == 200 and new <= set(tools_of(theirs)),
          "turned on: it has them, with the same token")

    # a delete waits, in the mode that asks least; the owner's no is kept to, their yes does it
    app.api("PUT", "/api/assistant", {"mode": "everything"})
    for yes in (False, True):
        said(theirs, "do_action", {"action": "collection_create", "args": {"name": "Holiday"}}) if not yes else None
        cid = collections(app)["Holiday"]
        got = []
        t = threading.Thread(target=lambda: got.append(
            said(theirs, "do_action", {"action": "collection_delete", "args": {"id": cid}})))
        t.start()
        a = (wait("the question is on the Approvals page", lambda: waiting(app), 20) or [{}])[0]
        check(a.get("title", "").startswith("Invented Helper asks: "), f"a delete is asked under the app's name ({a.get('title')})")
        check("Holiday" in a.get("title", ""), "and says which one by its name, not only its number")
        check("Holiday" in collections(app), "and nothing is deleted before the answer")
        app.api("POST", f"/api/approvals/{a['id']}/answer", {"approve": yes})
        t.join(60)
        text, bad = got[0]
        check(bad is not yes and ("Holiday" in collections(app)) is not yes,
              f"the owner's {'yes: it is deleted' if yes else 'no: it stays'} ({text[:110]})")
    # its steps are kept under its name; the owner's settings aren't its to change
    app.api("PUT", "/api/assistant", {"mode": "ask"})
    got = []
    t = threading.Thread(target=lambda: got.append(
        said(theirs, "do_action", {"action": "collection_create", "args": {"name": "Asked first"}})))
    t.start()
    a = (wait("a change is asked too", lambda: waiting(app), 20) or [{}])[0]
    check("Asked first" not in collections(app) and bool(a), "Ask for everything: a change waits too")
    app.api("POST", f"/api/approvals/{a.get('id')}/answer", {"approve": False})
    t.join(60)
    app.api("PUT", "/api/assistant", {"mode": "autopilot"})
    log = (WORK / "home" / "assistant-steps.jsonl").read_text()
    check('"app":"Invented Helper"' in log.replace(": ", ":"), "the steps are logged with the app's name")
    # one left waiting for the browser to show
    threading.Thread(target=lambda: said(theirs, "do_action", {"action": "collection_delete", "args": {
        "id": next(iter(collections(app).values()), 1)}}), daemon=True).start()
    wait("one waits for the page", lambda: waiting(app), 20)
    return theirs


def ui_acts(page, app, theirs):
    """The question on the Approvals page, and the app's switch in Settings."""
    page.goto(f"http://127.0.0.1:{UI}/approvals", wait_until="networkidle")
    page.get_by_text("From Invented Helper, an app connected to Fusion").first.wait_for(timeout=15000)
    page.screenshot(path=str(WORK / "4-approval.png"))
    page.get_by_role("button", name=re.compile("Reject|Don.t allow")).first.click()
    check(wait("answered on the page", lambda: not waiting(app), 15) is True, "ui: the app's question is answered on Approvals")
    page.goto(f"http://127.0.0.1:{UI}/settings/all", wait_until="networkidle")
    switch = page.get_by_role("switch", name="Invented Helper can do things in Fusion")
    switch.wait_for(timeout=20000)
    check(switch.is_checked(), "ui: the app's switch is on")
    switch.scroll_into_view_if_needed()
    page.screenshot(path=str(WORK / "5-switch.png"))
    switch.locator("xpath=ancestor::label").click()
    check(wait("off", lambda: "do_action" not in tools_of(theirs), 10) is True, "ui: turned off, it only reads again")


def ui(app, token, theirs):
    from playwright.sync_api import sync_playwright
    with sync_playwright() as p:
        b = p.chromium.launch(executable_path=CHROME,
                              args=["--no-sandbox", "--disable-gpu", "--no-proxy-server"])
        page = b.new_page(viewport={"width": 1400, "height": 1100})
        errors = []
        page.on("console", lambda m: errors.append(f"{m.text} {m.location.get('url')}") if m.type == "error" else None)
        page.on("pageerror", lambda e: errors.append(str(e)))
        web = subprocess.Popen([str(RUST), "ui", "--port", str(UI), "--api", f"http://127.0.0.1:{API}"], env=app.env,
                               cwd=str(WORK), stdout=open(WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
        wait("the web app answers", lambda: http("GET", f"http://127.0.0.1:{UI}/")[0] == 200)
        page.goto(f"http://127.0.0.1:{UI}/?token={app.web}", wait_until="networkidle")  # signs in (a cookie)
        page.goto(f"http://127.0.0.1:{UI}/settings/all", wait_until="networkidle")
        sec = page.locator("#mcp-settings")
        sec.wait_for(timeout=30000)
        sec.get_by_text("Running").first.wait_for(timeout=20000)  # the server's light
        sec.scroll_into_view_if_needed()
        sec.screenshot(path=str(WORK / "1-settings.png"))
        check(sec.get_by_text("On this computer", exact=True).count() >= 1
              and sec.get_by_text(f"http://127.0.0.1:{MCP}/mcp", exact=True).count() >= 1, "ui: the local endpoint is shown")
        # the token, shown on demand
        sec.get_by_role("button", name="Show").click()
        sec.get_by_text(token).first.wait_for(timeout=10000)
        check(True, "ui: Show gives the MCP token")
        sec.get_by_role("button", name="Hide").click()
        # the quick tunnel from the page
        sec.get_by_role("button", name="Start a quick tunnel").click()
        sec.get_by_role("button", name="Stop the quick tunnel").wait_for(timeout=30000)
        sec.get_by_text("trycloudflare.com/mcp").first.wait_for(timeout=30000)
        check(True, "ui: the quick tunnel starts and its endpoint is shown")
        sec.screenshot(path=str(WORK / "2-quick-running.png"))
        run = records()[-1]
        check(alive(run["pid"]), "ui: cloudflared runs")
        sec.get_by_role("button", name="Stop the quick tunnel").click()
        sec.get_by_role("button", name="Start a quick tunnel").wait_for(timeout=30000)
        check(wait("cloudflared ends after the page stops it", lambda: not alive(run["pid"]), 10) is True,
              "ui: Stop ends cloudflared")
        # a setting changed and saved on the page: connected by Fusion itself
        sec.get_by_role("button", name="Connected by").click()
        page.get_by_role("option", name="Fusion itself").click()
        sec.get_by_role("button", name="Save the MCP settings").click()
        page.get_by_text("The MCP settings are saved").first.wait_for(timeout=15000)
        _, v = app.api("GET", "/api/mcp")
        check(v.get("settings", {}).get("connector") == "builtin", f"ui: Save keeps the connector ({v.get('settings')})")
        saved = json.loads((WORK / "home" / "mcp.json").read_text())
        check(saved.get("connector") == "builtin", "ui: mcp.json has it")
        # the named tunnel's form
        domain = sec.get_by_role("radio", name="Your domain")
        (domain if domain.count() else sec.get_by_text("Your domain", exact=True)).first.click()
        sec.get_by_text("Cloudflare API token").first.wait_for(timeout=10000)
        sec.screenshot(path=str(WORK / "3-named-form.png"))
        check(True, "ui: the named tunnel's form shows")
        ui_acts(page, app, theirs)
        errors = [e for e in errors if not (" 401 " in e and e.endswith("/api/info"))]  # (asked before it is signed in)
        check(not errors, f"ui: no console errors {errors[:3]}")
        b.close()
        web.send_signal(signal.SIGTERM)
        web.wait(timeout=30)


def main():
    if WORK.exists():
        shutil.rmtree(WORK)
    (WORK / "bin").mkdir(parents=True)
    shutil.copytree(ROOT / "rust/fixture/home", WORK / "home")
    for n in ("pytts.db-shm", "pytts.db-wal"):
        (WORK / "home" / n).unlink(missing_ok=True)
    os.symlink(FAKE, WORK / "bin" / "cloudflared")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_", "WFT_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(WORK / "home"), LANG="C.UTF-8", TZ="UTC",
               PATH=f"{WORK / 'bin'}:{env.get('PATH', '')}",
               # Cloudflare's API where nothing answers: the named tunnel's set-up must say so
               PYTTS_CLOUDFLARE_API="http://127.0.0.1:1/client/v4")
    app = App(env)
    app.start()
    try:
        status, v = app.api("GET", "/api/mcp")
        check(status == 200 and v["server"]["state"] == "off" and not v["settings"]["enabled"], "off until turned on")
        status, v = app.api("PUT", "/api/mcp/settings", {"settings": {"enabled": True, "port": MCP, "tunnel": "quick",
                                                                      "connector": "cloudflared"}})
        check(status == 200 and v["server"]["state"] == "running", f"turned on: the server runs ({status} {v.get('server')})")
        check(v["cloudflared"] == str(WORK / "bin" / "cloudflared"), f"cloudflared found on PATH: {v['cloudflared']}")
        check(v["quick"]["state"] == "off", "saving the quick mode doesn't start it")
        token = app.api("GET", "/api/mcp/token")[1]["token"]

        # settings and secrets as pytts keeps them
        secrets = (WORK / "home" / "secrets.yml").read_text()
        check(f"mcp_token: {token}" in secrets, "the MCP token is in secrets.yml")
        check(oct((WORK / "home" / "secrets.yml").stat().st_mode & 0o777) == "0o600", "secrets.yml is 0600")
        check("token" not in (WORK / "home" / "mcp.json").read_text(), "mcp.json holds no token")
        check(app.api("POST", "/api/settings/secret", {"ai_api_key": "sk-fake-e2e"})[0] == 200, "the AI key saved")
        secrets = (WORK / "home" / "secrets.yml").read_text()
        check("ai_api_key: sk-fake-e2e" in secrets and f"mcp_token: {token}" in secrets,
              "saving the AI key keeps the MCP token")
        app.api("POST", "/api/settings/secret", {"ai_api_key": ""})
        secrets = (WORK / "home" / "secrets.yml").read_text()
        check("ai_api_key" not in secrets and f"mcp_token: {token}" in secrets, "removing the AI key keeps it too")

        # the named tunnel's Cloudflare token: in secrets.yml, never given back; the set-up says what's wrong
        named = {"enabled": True, "port": MCP, "tunnel": "named", "connector": "cloudflared",
                 "named": {"account_id": "0123456789abcdef0123456789abcdef", "zone": "example.com",
                           "hostname": "mcp.example.com"}}
        status, v = app.api("PUT", "/api/mcp/settings", {"settings": named, "cloudflare_api_token": "fake-cf-e2e"})
        check(status == 200 and v["cloudflare_token"] is True and "fake-cf-e2e" not in json.dumps(v),
              "the Cloudflare token is saved and never shown")
        secrets = (WORK / "home" / "secrets.yml").read_text()
        check("cloudflare_api_token: fake-cf-e2e" in secrets and f"mcp_token: {token}" in secrets,
              "the Cloudflare token is in secrets.yml beside the MCP token")
        check("fake-cf-e2e" not in (WORK / "home" / "mcp.json").read_text(), "and not in mcp.json")
        v = wait("the named tunnel says why it isn't set up", lambda: (lambda x: x if x["named"]["state"] == "error"
                                                                        and x["named"]["reason"] else None)(app.api("GET", "/api/mcp")[1]))
        print("  named:", v and v["named"]["reason"])
        check(bool(v) and "Cloudflare can't be reached" in v["named"]["reason"], "named: Cloudflare unreachable is said")
        status, v = app.api("PUT", "/api/mcp/settings", {"settings": {**named, "tunnel": "quick"}, "cloudflare_api_token": ""})
        check(v["cloudflare_token"] is False and v["named"]["state"] == "off", "the token removed, the named tunnel off")
        secrets = (WORK / "home" / "secrets.yml").read_text()
        check("cloudflare_api_token" not in secrets and f"mcp_token: {token}" in secrets, "removed from secrets.yml")

        # MCP: Ask's tools and the API's, on the fixture's recordings
        status, v = mcp(token, INIT)
        check(status == 200 and v["result"]["serverInfo"]["name"] == "fusion", f"initialize ({status})")
        status, v = mcp(token, {"jsonrpc": "2.0", "id": 2, "method": "tools/list"})
        names = sorted(t["name"] for t in v.get("result", {}).get("tools", []))
        print("  tools:", ", ".join(names))
        want = {"search_words", "read_recording", "recording_info", "list_recordings", "list_speakers",
                "list_collections", "get_person", "graph_ask", "job_status"}
        check(want <= set(names), "tools/list: Ask's tools beside the API's")
        status, v = call(token, "search_words", {"query": "budget"})
        text = v.get("result", {}).get("content", [{}])[0].get("text", "")
        print("  search_words:", text[:300].replace("\n", " | "))
        check(status == 200 and "#5 2023-11-11 Budget review.wav" in text and "**budget**" in text
              and not v["result"].get("isError"), "search_words finds the fixture's lines")
        fid = 5
        status, v = call(token, "read_recording", {"file_id": fid})
        text = v.get("result", {}).get("content", [{}])[0].get("text", "")
        print("  read_recording:", text[:200].replace("\n", " | "))
        check(status == 200 and not v["result"].get("isError") and len(text) > 40, "read_recording reads it")
        status, v = call(token, "recording_info", {"file_id": fid})
        check(status == 200 and not v["result"].get("isError"), "recording_info")
        status, v = call(token, "list_speakers", {})
        print("  list_speakers:", v.get("result", {}).get("content", [{}])[0].get("text", "")[:160].replace("\n", " | "))
        check(status == 200 and not v["result"].get("isError"), "list_speakers")
        status, v = call(token, "list_collections", {})
        check(status == 200 and not v["result"].get("isError"), f"list_collections {str(v)[:160]}")
        status, v = call(token, "read_recording", {"file_id": 99999})
        check(status == 200 and v["result"].get("isError") is True, "an error is the tool's, not a crash")
        check(mcp(None, INIT)[0] == 401, "no token: 401")

        theirs = acts(app, token)

        # the quick tunnel from the API, with the stand-in cloudflared
        status, v = app.api("POST", "/api/mcp/quick/start")
        check(status == 200 and v["quick"]["state"] in ("starting", "running"), "quick/start")
        v = wait("the quick tunnel runs", lambda: (lambda x: x if x["quick"]["state"] == "running" else None)(
            app.api("GET", "/api/mcp")[1]))
        run = records()[-1]
        check(run["args"] == f"tunnel --no-autoupdate --url http://127.0.0.1:{MCP}",
              f"cloudflared's command: a quick tunnel to the MCP port only ({run['args']})")
        host = f"fake-{run['pid']}.trycloudflare.com"
        check(v["quick"]["endpoint"] == f"https://{host}/mcp", f"its endpoint is said: {v['quick']['endpoint']}")
        edge = int(run["edge"])
        check(mcp(token, INIT, host=host, port=edge)[0] == 200, "through the tunnel: /mcp with the token")
        check(mcp(None, INIT, host=host, port=edge)[0] == 401, "through the tunnel: no token, 401")
        for path in ("/", "/api/settings", "/api/mcp/token", "/api/files/1", "/settings", "/iiif/1/info.json"):
            status, _ = http("GET", f"http://127.0.0.1:{edge}{path}", headers={"Host": host,
                                                                                "Authorization": f"Bearer {app.web}"})
            check(status == 404, f"through the tunnel, even with the app's own token: {path} is 404 ({status})")
        status, text = http("GET", f"http://127.0.0.1:{API}/api/settings", headers={**app.auth(), "Host": host})
        check(status == 403 and "only answers to localhost" in text,
              f"the API itself refuses a tunnel's Host ({status} {text[:80]})")
        status, v = app.api("POST", "/api/mcp/quick/stop")
        check(v["quick"]["state"] == "off", "quick/stop")
        check(wait("cloudflared ends", lambda: not alive(run["pid"]), 10) is True, "quick/stop ends cloudflared")
        check(mcp(token, INIT, host=host)[0] == 404, "its hostname is no longer answered")

        ui(app, token, theirs)

        # cloudflared never outlives the app: killed (no chance to stop anything)
        app.api("PUT", "/api/mcp/settings", {"settings": {"enabled": True, "port": MCP, "tunnel": "quick",
                                                          "connector": "cloudflared"}})
        app.api("POST", "/api/mcp/quick/start")
        wait("running again", lambda: app.api("GET", "/api/mcp")[1]["quick"]["state"] == "running")
        run = records()[-1]
        check(alive(run["pid"]), "cloudflared runs before the app is killed")
        app.proc.send_signal(signal.SIGKILL)
        app.proc.wait()
        check(wait("cloudflared ends with the app", lambda: not alive(run["pid"]), 10) is True,
              "the app killed: cloudflared ends by itself (the watchdog)")

        # started again: the settings are kept, the quick tunnel isn't started by itself
        before = len(records())
        app.start()
        status, v = app.api("GET", "/api/mcp")
        check(v["settings"]["enabled"] and v["settings"]["tunnel"] == "quick" and v["server"]["state"] == "running",
              "after a restart: the settings are kept and the server runs")
        time.sleep(2)
        check(v["quick"]["state"] == "off" and len(records()) == before, "the quick tunnel stays off (started by hand only)")
        check(mcp(token, INIT)[0] == 200, "the same token works after a restart")
        app.api("POST", "/api/mcp/quick/start")
        wait("running before a normal stop", lambda: app.api("GET", "/api/mcp")[1]["quick"]["state"] == "running")
        run = records()[-1]
        app.proc.send_signal(signal.SIGTERM)
        app.proc.wait(timeout=60)
        check(not alive(run["pid"]), "the app stopped normally: cloudflared is stopped with it")
        check(mcp(token, INIT)[0] == 0, "nothing listens on the MCP port once the app has stopped")
    finally:
        if app.proc and app.proc.poll() is None:
            app.proc.send_signal(signal.SIGTERM)
            app.proc.wait(timeout=60)
        for r in records():
            if alive(r["pid"]):
                os.kill(int(r["pid"]), signal.SIGKILL)
    print("FAILED:" if FAILS else "all passed", *FAILS, sep="\n  ")
    if not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    return 1 if FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
