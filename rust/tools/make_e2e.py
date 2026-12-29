"""Making things, end to end (ADR-167), with the real app (rust/app/target/release/fusion) on a copy of the fixture's
home, a stand-in for Settings › AI, one for ComfyUI (127.0.0.1:8188) and one for the outgoing mail server:

- `make-text` from two of the person's files: the model is shown their words, what it writes is a file of Fusion's own
  with the two as its sources; `make-translation` of a pasted text; `make-picture` through ComfyUI's calls;
- the Make page's list; the feed is off until asked for, answers only at its key, not at the old one after a new one,
  and not at all once off; a text is never in it;
- removing one takes its file; nothing that Fusion didn't make can go that way; emailing without an account says so.

- spoken summaries and episodes, with FUSION_VOICES (a folder the voices are kept in; they download the first time): one to four hosts, each with
  a voice of their own, from a collection and from a search; the words with their times; the feed holds them.

Run after `cargo build --release` in rust/app:
    TMPDIR=$HOME/scratch/tmp python3 -I rust/tools/make_e2e.py
FUSION_BIN is another binary. FUSION_MUSIC_DIR: a models folder with the music model's files, to make real music too. Its work is MAKE_E2E_WORK, else PARITY_FIXTURES/make-e2e; KEEP=1 keeps it."""
import http.server as hs
import json
import os
import re
import shutil
import sqlite3
import struct
import subprocess
import sys
import threading
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import documents_in_e2e as d  # noqa: E402  (its App, make_home, check and until)

d.WORK = Path(os.environ.get("MAKE_E2E_WORK") or d.FIXTURES / "make-e2e")
check, until = d.check, d.until


def png():
    def part(k, b):
        return struct.pack(">I", len(b)) + k + b + struct.pack(">I", zlib.crc32(k + b))
    return (b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", 8, 8, 8, 2, 0, 0, 0))
            + part(b"IDAT", zlib.compress((b"\0" + b"\x20\x90\x40" * 8) * 8)) + part(b"IEND", b""))


class Stand(hs.BaseHTTPRequestHandler):
    seen, jobs = [], []

    def log_message(self, *a):
        pass

    def reply(self, body, kind="application/json"):
        b = body if isinstance(body, bytes) else body.encode()
        self.send_response(200)
        for k, v in (("Content-Type", kind), ("Content-Length", str(len(b))), ("Connection", "close")):
            self.send_header(k, v)
        self.end_headers()
        self.wfile.write(b)

    def do_GET(self):
        if self.path.startswith("/history/"):
            return self.reply(json.dumps({"j1": {"status": {"completed": True, "status_str": "success"}, "outputs": {
                "9": {"images": [{"filename": "a.png", "subfolder": "", "type": "output"}]}}}}))
        if self.path.startswith("/view"):
            return self.reply(png(), "image/png")
        self.reply(json.dumps({"CheckpointLoaderSimple": {"input": {"required": {"ckpt_name": [["one.safetensors"], {}]}}},
                               "models": [], "data": []}))

    def do_POST(self):
        raw = self.rfile.read(int(self.headers.get("Content-Length") or 0)).decode("utf-8", "replace")
        if self.path == "/prompt":
            Stand.jobs.append(raw)
            return self.reply(json.dumps({"prompt_id": "j1"}))
        if self.path.endswith("/api/show"):
            return self.reply(json.dumps({"parameters": "num_ctx 8192"}))
        Stand.seen.append(raw)
        hosts = [n for n in ("Hina", "Sam", "Alex", "Maya", "Leo") if f"{n}:" in raw]
        said = "Bonjour tout le monde." if "French" in raw else (
            "\n".join(f"{n}: {s}" for n, s in zip(hosts, ("The budget was agreed on Monday. Everyone was glad about it.",
                      "Who has to sign it?", "Two of them, and they did it on the spot.", "That was quick, then."))) if hosts else "# The budget\n\nThe budget was agreed. (written by the stand-in)")
        body = json.loads(raw)
        if not body.get("stream"):
            return self.reply(json.dumps({"model": "fake-1", "choices": [{"index": 0, "finish_reason": "stop",
                                          "message": {"role": "assistant", "content": said}}],
                                          "usage": {"prompt_tokens": 9, "completion_tokens": 9, "total_tokens": 18}}))
        self.reply("data: " + json.dumps({"choices": [{"index": 0, "delta": {"content": said}}]}) + "\n\ndata: "
                   + json.dumps({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}) + "\n\ndata: [DONE]\n\n",
                   "text/event-stream")


def serve(port=0):
    s = hs.ThreadingHTTPServer(("127.0.0.1", port), Stand)
    threading.Thread(target=s.serve_forever, daemon=True).start()
    return s.server_address[1]


FFMPEG = shutil.which("ffmpeg") or "ffmpeg"


def ref_in(v):
    """The first file's reference in an answer."""
    m = re.search(r'"(?:ref|resource|id)": ?"([mx][0-9]+)"', json.dumps(v))
    return m and m.group(1)


def make(app, flow, ask, wait=60):
    st, r = app.api("POST", f"/api/flows/{flow}/runs", {"scope": {"by": "none"}, "input": ask})
    if not check(st == 200 and r.get("run"), f"{flow} started ({st} {str(r)[:200]})"):
        return
    end = until(flow, lambda: app.api("GET", f"/api/flows/runs/{r['run']}")[1]["run"],
                lambda v: v["state"] in ("done", "failed", "canceled"), wait)
    why = ""
    if end["state"] != "done" or end.get("error"):
        why = str(app.api("GET", f"/api/flows/runs/{r['run']}/items?state=failed")[1])[:600]
    check(end["state"] == "done" and not end.get("error"), f"{flow} finished ({end['state']} {why})")


def main():
    shutil.rmtree(d.WORK, ignore_errors=True)
    d.WORK.mkdir(parents=True)
    home, env = d.make_home()
    models = os.environ.get("FUSION_MUSIC_DIR")
    if models:
        (home / "models").mkdir(exist_ok=True)
        for f in Path(models).glob("music-*"):
            (home / "models" / f.name).symlink_to(f)
    voices = os.environ.get("FUSION_VOICES")
    if voices:
        Path(voices).mkdir(parents=True, exist_ok=True)
        env["PYTTS_CACHE"] = voices
        env["FUSION_MODEL_DOWNLOAD"] = "1"
    llm = serve()
    serve(8188)
    with open(home / "config.yml", "a") as f:
        f.write(f"\nai_provider: ollama\nai_base_url: http://127.0.0.1:{llm}/v1\nai_model: fake-1\nai_timeout: 10\nai_call_timeout: 60\n")
    app = d.App(env, home)
    app.start()

    def made():
        return app.api("GET", "/api/made")[1]["made"]

    def feed(path):
        return app.send("GET", path)
    try:
        st, v = app.api("GET", "/api/made")
        check(st == 200 and v["made"] == [] and v["styles"] and v["voices"], f"nothing made yet; styles and voices ({st})")
        st, h = app.api("GET", "/api/search/all?q=budget")
        found = h["results"][:2]
        refs = [x["ref"] for x in found]
        check(len(refs) == 2, f"two of the person's recordings to write from ({refs})")
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        said = [con.execute("SELECT text FROM segments WHERE media_id = ? AND length(text) > 20 LIMIT 1", (int(r[1:]),)).fetchone()[0].strip()
                for r in refs]
        con.close()
        make(app, "make-text", {"style": "summary", "about": "the budget", "files": refs})
        check(any(all(json.dumps(w)[1:-1] in s or w in s for w in said) for s in Stand.seen), "the model was shown what was said in both")
        t = next(iter(made()), {})
        check(t.get("kind") == "document" and [x["ref"] for x in (t.get("how") or {}).get("sources", [])] == refs, f"a text with its sources ({str(t)[:300]})")
        make(app, "make-translation", {"to": "French", "text": "Hello, everyone."})
        check(len(made()) == 2, "the translation is in the list")
        make(app, "make-picture", {"prompt": "a green field", "avoid": "people"})
        check(len(Stand.jobs) == 1 and "a green field" in Stand.jobs[0], "ComfyUI was asked for it")
        check(sorted(x["kind"] for x in made()) == ["document", "document", "image"], f"the picture is in the list ({[x['kind'] for x in made()]})")

        # a video of a picture and a moment of a video, and one with a mistake in it
        green, clip = d.WORK / "green.png", d.WORK / "clip.mp4"
        green.write_bytes(png())
        subprocess.run([FFMPEG, "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc=s=320x240:r=25:d=6", "-f", "lavfi", "-i",
                        "sine=440:d=6", "-shortest", "-pix_fmt", "yuv420p", str(clip)], check=True)
        got = []
        for f in (green, clip):
            st, v = app.api("POST", "/api/resources/find", {"path": str(f), "add": True})
            got.append(ref_in(v))
        check(all(got), f"a picture and a video of the person's ({got})")
        make(app, "make-clip", {"items": [{"ref": got[0], "seconds": 2}, {"ref": got[1], "start": 1, "end": 4}], "title": "By the sea", "shape": "tall"})
        v = next((x for x in made() if x["kind"] == "video"), {})
        check(v.get("title") == "By the sea" and [x["ref"] for x in (v.get("how") or {}).get("sources", [])] == got, f"the video, with what it's made of ({str(v)[:300]})")
        st, body = feed(v.get("file", "/"))
        out = d.WORK / "out.mp4"
        out.write_bytes(body)
        said = subprocess.run([FFMPEG, "-hide_banner", "-i", str(out)], capture_output=True, text=True).stderr
        check("720x1280" in said and "Audio:" in said and "Duration: 00:00:05" in said, f"tall, with sound, five seconds ({[x for x in said.splitlines() if 'Duration' in x or 'Video:' in x]})")
        st, r = app.api("POST", "/api/flows/make-clip/runs", {"scope": {"by": "none"}, "input": {"items": [{"ref": got[1], "start": 5, "end": 2}]}})
        until("the mistaken one ends", lambda: app.api("GET", f"/api/flows/runs/{r['run']}/items?state=failed")[1], lambda v: "after the start" in str(v), 30)
        check(len([x for x in made() if x["kind"] == "video"]) == 1, "a mistake is said, and makes nothing")

        # music: an artist's name is sent back; with FUSION_MUSIC_DIR (a models folder with its files), the real thing
        st, r = app.api("POST", "/api/flows/make-music/runs", {"scope": {"by": "none"}, "input": {"prompt": "a song in the style of Some Singer"}})
        until("a named artist is refused", lambda: app.api("GET", f"/api/flows/runs/{r['run']}/items?state=failed")[1], lambda v: "own sound" in str(v), 30)
        if models:
            def loud(url, *cut):
                """How loud a part of a made file is, in dB."""
                f = d.WORK / "heard"
                f.write_bytes(feed(url)[1])
                err = subprocess.run([FFMPEG, "-hide_banner", *cut, "-i", str(f), "-af", "volumedetect", "-f", "null", "-"], capture_output=True, text=True).stderr
                return float(re.search(r"mean_volume: (-?[0-9.]+)", err).group(1)), err
            ask = {"prompt": "calm piano", "seconds": 5, "seed": 7}
            make(app, "make-music", ask, 180)
            v = next((x for x in made() if x["by"] == "make.music"), {})
            check(v.get("kind") == "audio" and v.get("title") == "Calm piano" and v.get("prompt") == "calm piano" and v["how"]["seed"] == 7, f"the track, with how it was made ({str(v)[:300]})")
            db, err = loud(v["file"])
            check(-40 < db < -10 and "stereo" in err and "00:00:05" in err, f"five seconds in stereo, neither silent nor too loud ({db} dB)")
            make(app, "make-clip", {"items": [{"ref": got[0], "seconds": 6}], "title": "With music", "music": "calm piano"}, 180)
            v = next((x for x in made() if x["title"] == "With music"), {})
            db, _ = loud(v["file"])
            check(-45 < db < -10 and v["how"]["music"]["prompt"] == "calm piano", f"a video of a picture with music under it ({db} dB)")

        # episodes and spoken summaries, in the real voices
        if voices:
            st, c = app.api("POST", "/api/collections", {"name": "Money"})
            st2, _ = app.api("POST", f"/api/collections/{c.get('id')}/things", {"refs": refs, "action": "add"})
            check(st == 200 and st2 == 200, f"a collection to make from ({st} {str(c)[:200]}, {st2} {str(_)[:200]})")
            for asked, from_ in ((["Hina", "Sam", "Maya", "Leo"], {"files": [f"c{c.get('id')}"]}), (["Hina", "Leo"], {"find": True})):
                make(app, "make-episode", {"style": "conversation", "episode": True, "about": "the budget", "minutes": 1,
                                           "hosts": [{"name": n} for n in asked], **from_}, 600)
                v = next((x for x in made() if x["kind"] == "audio"), {})
                how = v.get("how") or {}
                check(v.get("words") is True and how.get("sources"), f"an episode with words and sources ({str(v)[:300]})")
                st, s = app.api("GET", f"/api/made/{v.get('id')}/script")
                lines = s.get("script") or []
                check(st == 200 and {x["who"] for x in lines} == set(asked), f"{len(asked)} hosts speak ({ {x['who'] for x in lines} })")
                check(all(a["t0"] < a["t1"] <= b["t0"] + 0.01 for a, b in zip(lines, lines[1:])), "each sentence has its time, in order")
                used = how.get("voices") or []
                check(len(set(used)) == len(asked), f"a voice for each ({used})")
            make(app, "make-episode", {"style": "spoken", "episode": True, "files": refs, "minutes": 1}, 600)
            v = next((x for x in made() if x["kind"] == "audio"), {})
            check((v.get("how") or {}).get("style") == "spoken" and v.get("words"), f"a spoken summary ({str(v)[:300]})")

        check(app.api("GET", "/api/made/podcast")[1]["on"] is False, "the podcast is off until asked for")
        a = app.api("POST", "/api/made/podcast", {"on": True, "title": "Our week"})[1]["path"]
        st, b = feed(a)
        check(st == 200 and b"<title>Our week</title>" in b and b"The budget was agreed" not in b, f"the feed, with no text in it ({st})")
        check(feed("/public/podcast/" + "0" * 64 + "/feed.xml")[0] == 404, "another key finds nothing")
        b2 = app.api("POST", "/api/made/podcast", {"renew": True})[1]["path"]
        check(b2 != a and feed(a)[0] == 404 and feed(b2)[0] == 200, "a new address ends the old one")
        app.api("POST", "/api/made/podcast", {"on": False})
        check(feed(b2)[0] == 404, "off is off")

        st, v = app.api("POST", f"/api/made/{t['id']}/email", {})
        check(st == 400 and "email" in str(v).lower(), f"no account to send from: it says so ({str(v)[:200]})")
        con = sqlite3.connect(f"file:{home / 'pytts.db'}?mode=ro", uri=True)
        path = Path(con.execute("SELECT path FROM resources WHERE id = ?", (t["id"],)).fetchone()[0])
        other = con.execute("SELECT id FROM resources WHERE origin != 'made' OR origin IS NULL LIMIT 1").fetchone()
        con.close()
        check(path.is_file() and app.api("DELETE", f"/api/made/{t['id']}")[0] == 200 and not path.exists(), "removed, with its file")
        check(other is None or app.api("DELETE", f"/api/made/{other[0]}")[0] == 400, "what Fusion didn't make can't go that way")
    finally:
        app.stop()
    if not os.environ.get("KEEP"):
        shutil.rmtree(d.WORK, ignore_errors=True)
    print(f"{len(d.PASSED)} ok, {len(d.FAILS)} failed")
    sys.exit(1 if d.FAILS else 0)


if __name__ == "__main__":
    main()
