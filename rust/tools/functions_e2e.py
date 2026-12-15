"""Workflows › Functions end to end against the real app (rust/app/target/release/fusion) on a copy of the fixture's
home: the API makes, lists, edits and removes a function; the page lists it, opens its editor and code, and a test run
answers. Without a sandbox in this build (the cloud), the run must come back as Lambda.ServiceException saying how to
get one; with one (the Mac), it must return the handler's answer. The page must log no console errors.

Layers and the invoke address (ADR-128): a layer made from a .zip, used by a function, refused for removal while used;
invoke keys made and removed; Lambda's Invoke API refused without a key, from a tunnel, with a wrong secret or for a
function the key may not call, and let in when signed by AWS's own SDK (boto3, in BOTO_PYTHON's environment; skipped
when there's none) and by the aws command (AWS_CLI).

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


def zip_of(files):
    import io
    import zipfile
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w") as z:
        for name, text in files.items():
            z.writestr(name, text)
    return buf.getvalue()


def raw(app, method, path, body=b"", headers=None):
    """A request with no sign-in (the invoke address checks its own keys)."""
    import urllib.request
    import urllib.error
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}{path}", data=body, method=method,
                                 headers=headers or {})
    try:
        with urllib.request.urlopen(req, timeout=60) as r:
            return r.status, {k.lower(): v for k, v in r.headers.items()}, r.read()
    except urllib.error.HTTPError as e:
        return e.code, {k.lower(): v for k, v in e.headers.items()}, e.read()


def put_zip(app, path, data):
    import urllib.request
    req = urllib.request.Request(f"http://127.0.0.1:{app.port}{path}", data=data, method="PUT",
                                 headers={"Authorization": f"Bearer {app.token}", "X-Fusion": "1",
                                          "Content-Type": "application/zip"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return r.status, json.loads(r.read())


def layers_part(app):
    s, c = put_zip(app, "/api/function-layers/shared/content", zip_of({"python/shared.py": "GREETING = 'hi'\n"}))
    fe.check(s == 200 and c.get("layer", {}).get("version") == 1 and c.get("unpacked") == 1,
             f"a layer is made from a .zip ({s})")
    s, c = app.api("PUT", "/api/functions/hello", {"runtime": "python3.12", "handler": "app.handler",
                                                   "layers": ["shared"]})
    fe.check(s == 200 and c.get("layers") == ["shared"], f"a function takes the layer ({s})")
    s, c = app.api("PUT", "/api/functions/hello", {"runtime": "python3.12", "handler": "app.handler",
                                                   "layers": ["nowhere"]})
    fe.check(s == 400 and "no layer called that" in json.dumps(c), f"a layer that isn't there is refused ({s})")
    s, c = app.api("GET", "/api/function-layers")
    fe.check(s == 200 and c["layers"][0]["used_by"] == ["hello"], "the layer lists the function that uses it")
    s, c = app.api("DELETE", "/api/function-layers/shared")
    fe.check(s == 400 and "used by hello" in json.dumps(c), f"a layer in use isn't removed ({s})")


def outside_part(app):
    path = "/2015-03-31/functions/hello/invocations"
    s, h, b = raw(app, "POST", path, b"{}")
    fe.check(s == 403 and h.get("x-amzn-errortype") == "AccessDeniedException" and b"is off" in b,
             f"with no keys the invoke address is off ({s})")
    s, c = app.api("POST", "/api/function-keys", {"label": "e2e", "functions": ["hello"]})
    key = c.get("key", {})
    fe.check(s == 200 and key.get("id", "").startswith("FKIA") and len(key.get("secret", "")) == 40 and c.get("on"),
             f"an invoke key is made, its secret shown once ({s})")
    s, c2 = app.api("GET", "/api/function-keys")
    fe.check("secret" not in json.dumps(c2), "lists never show a secret")
    bearer = {"Authorization": f"Bearer {key.get('secret')}", "Host": f"127.0.0.1:{app.port}"}
    s, h, b = raw(app, "POST", path, b'{"name": "Sam"}', bearer)
    fe.check(s in (200, 500) and h.get("x-amz-executed-version", h.get("x-amzn-errortype")) in ("$LATEST", "ServiceException"),
             f"a Bearer secret is let in and the function runs, or says why it can't ({s} {b[:120]!r})")
    s, h, b = raw(app, "POST", path, b"{}", {**bearer, "CF-Connecting-IP": "203.0.113.9"})
    fe.check(s == 403 and b"tunnel" in b, f"a call through a tunnel is refused ({s})")
    s, h, b = raw(app, "POST", path, b"{}", {**bearer, "Host": "fusion.example.com"})
    fe.check(s == 403 and b"private or mesh" in b, f"a public host name is refused ({s})")
    s, h, b = raw(app, "POST", path, b"{}", {"Authorization": "Bearer " + "x" * 40})
    fe.check(s == 403 and h.get("x-amzn-errortype") == "UnrecognizedClientException", f"a wrong secret is refused ({s})")
    s, h, b = raw(app, "POST", "/2015-03-31/functions/nobody/invocations", b"{}", bearer)
    fe.check(s == 404 and h.get("x-amzn-errortype") == "ResourceNotFoundException", f"a missing function is 404 ({s})")
    s, _, _ = raw(app, "POST", path, b"{}", {**bearer, "X-Amz-Invocation-Type": "DryRun"})
    fe.check(s == 204, f"DryRun answers 204 ({s})")
    boto = os.environ.get("BOTO_PYTHON")
    if boto:
        script = r"""
import json, sys, boto3, botocore
port, kid, secret = sys.argv[1:4]
def client(s):
    return boto3.client("lambda", endpoint_url=f"http://127.0.0.1:{port}", region_name="eu-west-1",
                        aws_access_key_id=kid, aws_secret_access_key=s,
                        config=botocore.config.Config(retries={"max_attempts": 1}))
out = {}
for label, s, name in [("good", secret, "hello"), ("arn", secret, "arn:aws:lambda:eu-west-1:123456789012:function:hello"),
                       ("bad", "y" * 40, "hello"), ("other", secret, "payroll")]:
    try:
        r = client(s).invoke(FunctionName=name, Payload=b'{"name": "Sam"}', LogType="Tail")
        out[label] = {"status": r["StatusCode"], "payload": r["Payload"].read().decode()}
    except botocore.exceptions.ClientError as e:
        out[label] = {"error": e.response["Error"]["Code"]}
print(json.dumps(out))
"""
        r = subprocess.run([boto, "-c", script, str(app.port), key["id"], key["secret"]], capture_output=True, text=True,
                           timeout=180)
        got = json.loads(r.stdout or "{}")
        ok = lambda g: g.get("status") == 200 or g.get("error") == "ServiceException"
        fe.check(ok(got.get("good", {})), f"boto3's own signature is let in ({got.get('good')})")
        fe.check(ok(got.get("arn", {})), f"boto3 by function ARN too ({got.get('arn')})")
        fe.check(got.get("bad", {}).get("error") == "InvalidSignatureException", f"boto3 with a wrong secret is refused ({got.get('bad')})")
        fe.check(got.get("other", {}).get("error") in ("AccessDeniedException", "ResourceNotFoundException"),
                 f"a function the key may not call is refused ({got.get('other')})")
    else:
        print("  (BOTO_PYTHON isn't set: the AWS SDK check is skipped)")
    cli = os.environ.get("AWS_CLI")
    if cli:
        out = fe.WORK / "aws-out.json"
        event = fe.WORK / "aws-event.json"
        event.write_text('{"name": "Sam"}')
        # (fileb:// reads the same in the aws command's versions 1 and 2)
        r = subprocess.run([cli, "lambda", "invoke", "--endpoint-url", f"http://127.0.0.1:{app.port}", "--region",
                            "us-east-1", "--function-name", "hello", "--payload", f"fileb://{event}", str(out)], capture_output=True, text=True,
                           timeout=180, env={**os.environ, "AWS_ACCESS_KEY_ID": key["id"],
                                             "AWS_SECRET_ACCESS_KEY": key["secret"], "AWS_MAX_ATTEMPTS": "1"})
        said = r.stdout + r.stderr
        fe.check(r.returncode == 0 or "ServiceException" in said, f"aws lambda invoke is let in ({said.strip()[:160]})")
    s, c = app.api("DELETE", f"/api/function-keys/{key.get('id')}")
    fe.check(s == 200 and not c.get("on"), f"removing the key turns the address off ({s})")
    s, h, b = raw(app, "POST", path, b"{}", bearer)
    fe.check(s == 403, f"its secret no longer works ({s})")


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
    fe.check(page.get_by_role("rowheader", name="shared").count() >= 1, "the page lists the layer")
    fe.check(page.get_by_text("Off: make an invoke key").count() >= 1, "the page says the invoke address is off")
    page.get_by_role("button", name="New invoke key").click()
    page.get_by_role("textbox", name="Who uses it").fill("page test")
    page.get_by_role("button", name="Make it").click()
    page.get_by_text("isn't shown again").wait_for(timeout=20000)
    fe.check(page.get_by_text("AWS_SECRET_ACCESS_KEY=").count() >= 1, "a new key's secret is shown once, with the aws command")
    fe.shot(page, "functions-invoke")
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
        layers_part(app)
        outside_part(app)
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
