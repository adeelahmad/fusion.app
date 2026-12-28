"""Fusion's job server on a RunPod pod (the RunPod plugin's proxy mode): the job comes in and the result goes out
through the pod's own HTTPS proxy (https://<pod>-8000.proxy.runpod.net), so a run needs only the RunPod API key.

Python 3 standard library only; it runs on the rented pod, never on the owner's computer. Every request carries
the header X-Fusion-Token, equal to FUSION_TOKEN (a random token Fusion makes for the run); anything else is 403.

- GET /status: {"state": waiting|receiving|training|done|failed, "received", "out_size", "log", "progress"}
- PUT /job?offset=N: the body written at byte N of the job's tar
- POST /start?size=N: the job's tar checked to be N bytes, unpacked into /w, and FUSION_COMMAND run there
  (FUSION_RESULT=/out.tar); done when /out.tar exists after, else failed
- GET /out: the result (Range: bytes=a-b answers 206 with that part)

A watchdog removes the pod (RunPod's API, with the pod's own RUNPOD_API_KEY) FUSION_MAX_SECONDS + 1 hour after
this server started, so a pod Fusion lost track of stops billing.
"""

import hmac
import json
import os
import re
import shutil
import subprocess
import threading
import time
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlparse

ROOT = os.environ.get("FUSION_ROOT", "/")
JOB = os.path.join(ROOT, "job.tar")
OUT = os.path.join(ROOT, "out.tar")
WORK = os.path.join(ROOT, "w")
LOG = os.path.join(ROOT, "fusion.log")
PROGRESS = os.path.join(ROOT, "progress.jsonl")
TOKEN = os.environ.get("FUSION_TOKEN", "")
COMMAND = os.environ.get("FUSION_COMMAND", "") or "sh remote.sh"
MAX_SECONDS = int(float(os.environ.get("FUSION_MAX_SECONDS", "") or 14400))
PORT = int(os.environ.get("FUSION_PORT", "") or 8000)
CHUNK = 1 << 20

LOCK = threading.Lock()
STATE = {"state": "waiting"}


def log(line):
    with open(LOG, "a", encoding="utf-8") as f:
        f.write(line.rstrip("\n") + "\n")


def tail(n=40):
    try:
        with open(LOG, "rb") as f:
            f.seek(0, os.SEEK_END)
            f.seek(max(0, f.tell() - 65536))
            lines = f.read().decode("utf-8", "replace").splitlines()
        return "\n".join(lines[-n:])
    except OSError:
        return ""


def progress():
    try:
        with open(PROGRESS, encoding="utf-8", errors="replace") as f:
            return f.read(16384)
    except OSError:
        return ""


def size_of(path):
    try:
        return os.path.getsize(path)
    except OSError:
        return 0


def run_job():
    try:
        shutil.rmtree(WORK, ignore_errors=True)
        os.makedirs(WORK, exist_ok=True)
        log("fusion: unpacking the job")
        unpack = subprocess.run(["tar", "-xf", JOB, "-C", WORK], capture_output=True, text=True)
        if unpack.returncode != 0:
            log("fusion: the job didn't unpack: " + unpack.stderr.strip())
        else:
            try:
                os.remove(JOB)
            except OSError:
                pass
            env = dict(os.environ, FUSION_RESULT=OUT, FUSION_PROGRESS=PROGRESS, FUSION_MAX_SECONDS=str(MAX_SECONDS))
            env.pop("FUSION_TOKEN", None)
            log("fusion: running " + COMMAND)
            with open(LOG, "ab") as out:
                code = subprocess.run(["sh", "-c", COMMAND], cwd=WORK, env=env, stdout=out, stderr=out).returncode
            log("fusion: the command ended with code %d" % code)
    except Exception as e:  # the state must leave "training" whatever happened
        log("fusion: %s" % e)
    with LOCK:
        STATE["state"] = "done" if os.path.isfile(OUT) else "failed"


def remove_pod():
    pod = os.environ.get("RUNPOD_POD_ID", "")
    key = os.environ.get("RUNPOD_API_KEY", "")
    if not pod or not key:
        return
    req = urllib.request.Request(
        "https://api.runpod.io/v2/pods/" + pod, method="DELETE", headers={"Authorization": "Bearer " + key}
    )
    try:
        urllib.request.urlopen(req, timeout=60).close()
    except Exception as e:
        log("fusion: removing the pod: %s" % e)


def watchdog():
    time.sleep(MAX_SECONDS + 3600)
    log("fusion: past the run's hours: removing the pod")
    while True:
        remove_pod()
        time.sleep(300)


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def answer(self, code, body, kind="application/json"):
        data = (json.dumps(body) if kind == "application/json" else body).encode("utf-8")
        self.send_response(code)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def allowed(self):
        given = self.headers.get("X-Fusion-Token", "")
        if TOKEN and hmac.compare_digest(given.encode("utf-8"), TOKEN.encode("utf-8")):
            return True
        # the body unread: close after answering
        self.close_connection = True
        self.answer(403, {"error": "wrong or missing X-Fusion-Token"})
        return False

    def query(self, name):
        values = parse_qs(urlparse(self.path).query).get(name, [])
        try:
            return int(values[0])
        except (IndexError, ValueError):
            return None

    def do_GET(self):
        if not self.allowed():
            return
        path = urlparse(self.path).path
        if path == "/status":
            with LOCK:
                state = STATE["state"]
            self.answer(200, {"state": state, "received": size_of(JOB), "out_size": size_of(OUT), "log": tail(),
                              "progress": progress()})
        elif path == "/out":
            self.send_out()
        else:
            self.answer(404, {"error": "no such path"})

    def send_out(self):
        with LOCK:
            state = STATE["state"]
        if state != "done":
            self.answer(409, {"error": "no result yet", "state": state})
            return
        total = size_of(OUT)
        start, end = 0, total - 1
        ranged = re.fullmatch(r"bytes=(\d+)-(\d*)", self.headers.get("Range", "").strip())
        if ranged:
            start = int(ranged.group(1))
            if ranged.group(2):
                end = min(int(ranged.group(2)), total - 1)
            if start >= total or start > end:
                self.send_response(416)
                self.send_header("Content-Range", "bytes */%d" % total)
                self.send_header("Content-Length", "0")
                self.end_headers()
                return
        length = end - start + 1 if total else 0
        self.send_response(206 if ranged else 200)
        self.send_header("Content-Type", "application/x-tar")
        self.send_header("Content-Length", str(length))
        if ranged:
            self.send_header("Content-Range", "bytes %d-%d/%d" % (start, end, total))
        self.end_headers()
        with open(OUT, "rb") as f:
            f.seek(start)
            left = length
            while left > 0:
                data = f.read(min(CHUNK, left))
                if not data:
                    break
                self.wfile.write(data)
                left -= len(data)

    def do_PUT(self):
        if not self.allowed():
            return
        if urlparse(self.path).path != "/job":
            self.answer(404, {"error": "no such path"})
            return
        offset = self.query("offset")
        length = int(self.headers.get("Content-Length", "") or -1)
        if offset is None or offset < 0 or length < 0:
            self.close_connection = True
            self.answer(400, {"error": "PUT /job needs ?offset=N and a Content-Length"})
            return
        with LOCK:
            if STATE["state"] not in ("waiting", "receiving"):
                self.close_connection = True
                self.answer(409, {"error": "the job has started", "state": STATE["state"]})
                return
            STATE["state"] = "receiving"
        with open(JOB, "r+b" if os.path.exists(JOB) else "wb") as f:
            f.seek(offset)
            left = length
            while left > 0:
                data = self.rfile.read(min(CHUNK, left))
                if not data:
                    break
                f.write(data)
                left -= len(data)
        if left:
            self.answer(400, {"error": "the body ended %d bytes early" % left})
            return
        self.answer(200, {"received": size_of(JOB)})

    def do_POST(self):
        if not self.allowed():
            return
        if urlparse(self.path).path != "/start":
            self.answer(404, {"error": "no such path"})
            return
        size = self.query("size")
        with LOCK:
            if STATE["state"] not in ("waiting", "receiving"):
                self.answer(409, {"error": "the job has started", "state": STATE["state"]})
                return
            got = size_of(JOB)
            if size is None or got != size:
                self.answer(400, {"error": "the job here is %d bytes, not %s" % (got, size)})
                return
            STATE["state"] = "training"
        threading.Thread(target=run_job, daemon=True).start()
        self.answer(200, {"state": "training"})


def main():
    threading.Thread(target=watchdog, daemon=True).start()
    log("fusion: waiting for the job on port %d" % PORT)
    ThreadingHTTPServer(("0.0.0.0", PORT), Handler).serve_forever()


if __name__ == "__main__":
    main()
