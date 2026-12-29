"""Voice chat (ADR-131) end to end with the real app (rust/app/target/release/fusion) on a copy of the fixture's home:

- GET /api/voice says whether a speech model is set, and the settings round-trip through PUT /api/voice/settings
  (a pace out of range is brought into range);
- POST /api/voice/transcribe hears a fixture recording (its first 12 s, 16 kHz mono WAV) with a whisper.cpp model, and
  a silent clip gives no words;
- POST /api/voice/speak: audio/wav on macOS, 501 elsewhere (the page uses the browser's voices);
- POST /api/voice/hear: the same recording in pieces, as the page sends it, gives words while it's still coming and the
  whole at the end; a turn Fusion doesn't know (it restarted) is said so, and one can be dropped;
- the iPhone app's own conversation (when rust/phone's try_phone is built): refused while the library is off for it,
  then the recording said to it is heard by the computer, asked, answered and read;
- in headless Chrome with a fake microphone playing the same clip: Ask's Talk button records it (a click, a wait, a
  click), "Microphone on" shows with the words as they're heard, they're sent as the question, the answer is read before it's
  all written and Turn off lets the microphone go; Settings › Voice shows its picker; no errors on the pages.

Needs a recording of speech (VOICE_E2E_SPEECH, else whisper.cpp's 11 s sample is fetched) and a whisper.cpp model: VOICE_E2E_MODEL=<ggml .bin> (ggml-tiny.en is enough:
https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en.bin). Run after `npm --prefix web run build`
and `cargo build --release` in rust/app:
    VOICE_E2E_MODEL=~/models/ggml-tiny.en.bin python3 -I rust/tools/voice_e2e.py
Its work is rust/app/target/voice-e2e (or VOICE_E2E_WORK), removed at the end unless KEEP=1."""
import io
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import time
import urllib.error
import urllib.request
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tests"))
from fake_llm import FakeLLM  # noqa: E402
RELEASE = ROOT / "rust/app/target/release"
RUST = RELEASE / "fusion" if (RELEASE / "fusion").is_file() else RELEASE / "pytts"
WORK = Path(os.environ.get("VOICE_E2E_WORK") or ROOT / "rust/app/target/voice-e2e")
MODEL = os.environ.get("VOICE_E2E_MODEL", "")
SPEECH = os.environ.get("VOICE_E2E_SPEECH", "")
# whisper.cpp's sample (11 s of a public-domain speech), fetched when VOICE_E2E_SPEECH names no recording of speech
JFK = "https://raw.githubusercontent.com/ggml-org/whisper.cpp/master/samples/jfk.wav"
CHROME = os.environ.get("CHROME") or shutil.which("google-chrome") or (
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" if sys.platform == "darwin"
    else "/opt/pw-browsers/chromium")
OPEN = urllib.request.build_opener(urllib.request.ProxyHandler({}))
FAILS = []


def check(ok, what):
    print(("PASS " if ok else "FAIL ") + what, flush=True)
    if not ok:
        FAILS.append(what)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http(method, url, body=None, headers=None, raw=False):
    data = body if isinstance(body, bytes) else (json.dumps(body).encode() if body is not None else None)
    req = urllib.request.Request(url, data=data, method=method, headers=headers or {})
    if body is not None and not isinstance(body, bytes):
        req.add_header("Content-Type", "application/json")
    try:
        with OPEN.open(req, timeout=300) as r:
            b = r.read()
            return r.status, (b if raw else b.decode("utf-8", "replace")), r.headers.get("content-type", "")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8", "replace"), e.headers.get("content-type", "")
    except OSError as e:
        return 0, str(e), ""


def jload(t):
    try:
        return json.loads(t)
    except (ValueError, TypeError):
        return {}


class App:
    def __init__(self, env):
        self.env, self.port, self.proc, self.token = env, free_port(), None, ""

    def start(self):
        self.proc = subprocess.Popen([str(RUST), "api", "--port", str(self.port)], env=self.env, cwd=str(WORK),
                                     stdout=open(WORK / "app.log", "a"), stderr=subprocess.STDOUT)
        tok = WORK / "home" / "web.token"
        for _ in range(300):
            time.sleep(0.1)
            if tok.is_file():
                self.token = tok.read_text().strip()
                if self.api("GET", "/api/info")[0] == 200:
                    return
        raise SystemExit("the app didn't start: see app.log")

    def api(self, method, path, body=None, headers=None, raw=False):
        h = {"Authorization": f"Bearer {self.token}", "X-Fusion": "1"}
        h.update(headers or {})
        status, text, ctype = http(method, f"http://127.0.0.1:{self.port}{path}", body, h, raw)
        return status, (text if raw else jload(text)), ctype

    def stop(self):
        self.proc.send_signal(signal.SIGINT)
        try:
            self.proc.wait(timeout=60)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()


def clip(src, dst, seconds=12):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", str(src), "-t", str(seconds), "-ac", "1", "-ar", "16000",
                    "-sample_fmt", "s16", str(dst)], check=True)


def setup():
    shutil.rmtree(WORK, ignore_errors=True)
    WORK.mkdir(parents=True)
    home = WORK / "home"
    shutil.copytree(ROOT / "rust/fixture/home", home, ignore=shutil.ignore_patterns("logs", "web.token"))
    # the fixture's recordings are made-up tones, not words: a real voice, given or whisper.cpp's own sample
    speech = Path(SPEECH) if SPEECH else WORK / "jfk.wav"
    if not SPEECH:
        with urllib.request.urlopen(JFK, timeout=60) as r:
            speech.write_bytes(r.read())
    clip(speech, WORK / "said.wav")
    env = {k: v for k, v in os.environ.items() if not k.startswith(("PYTTS_", "FUSION_"))} | {"FUSION_EASE": "off"}
    env.update(PYTTS_HOME=str(home), PYTTS_MODEL=MODEL, PYTTS_LANGUAGE="en", TZ="UTC", LANG="C.UTF-8",
               NO_PROXY="127.0.0.1,localhost")
    return env


def api_part(app):
    status, v, _ = app.api("GET", "/api/voice")
    check(status == 200 and v.get("hearing") is True, f"a speech model is ready ({status} {v.get('hearing_problem')})")
    check(v.get("settings", {}).get("mode") == "push-to-talk", "push to talk is the default")
    status, v, _ = app.api("PUT", "/api/voice/settings", {"rate": 9, "mode": "hands-free"})
    s = v.get("settings", {})
    check(status == 200 and s.get("rate") == 2 and s.get("mode") == "hands-free", f"settings saved, pace capped ({s})")
    status, v, _ = app.api("PUT", "/api/voice/settings", {"mode": "loud"})
    check(status == 400, f"a mode that doesn't exist is refused ({status})")
    app.api("PUT", "/api/voice/settings", {"rate": 1, "mode": "push-to-talk"})
    status, _, _ = app.api("POST", "/api/voice/warm")
    check(status == 200, f"the model loads ahead ({status})")
    wav = (WORK / "said.wav").read_bytes()
    t0 = time.time()
    status, h, _ = app.api("POST", "/api/voice/transcribe", wav, {"Content-Type": "audio/wav"})
    words = h.get("text", "")
    check(status == 200 and len(words.split()) >= 5, f"a recording is heard in {time.time() - t0:.1f}s: {words[:120]!r}")
    silent = (WORK / "silent.wav")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", "2",
                    "-sample_fmt", "s16", str(silent)], check=True)
    status, h, _ = app.api("POST", "/api/voice/transcribe", silent.read_bytes(), {"Content-Type": "audio/wav"})
    check(status == 200 and h.get("text") == "", f"silence gives no words ({h.get('text')!r})")
    status, _, _ = app.api("POST", "/api/voice/transcribe", b"nope", {"Content-Type": "audio/wav"})
    check(status == 400, f"something that isn't WAV is refused ({status})")
    hear_part(app, wav, words)
    status, body, ctype = app.api("POST", "/api/voice/speak", {"text": "Hello **there** [#1 @ 00:00:01]."}, raw=True)
    if sys.platform == "darwin":
        check(status == 200 and ctype.startswith("audio/wav") and len(body) > 1000, f"spoken by the system ({status})")
    else:
        check(status == 501, f"no system voice here: the browser speaks ({status})")
    return words


def pieces(wav, ms=500):
    """The recording cut into WAVs of `ms`, as the page sends them while you speak."""
    with wave.open(io.BytesIO(wav)) as w:
        rate, step = w.getframerate(), int(w.getframerate() * ms / 1000)
        while frames := w.readframes(step):
            out = io.BytesIO()
            with wave.open(out, "wb") as o:
                o.setnchannels(1)
                o.setsampwidth(2)
                o.setframerate(rate)
                o.writeframes(frames)
            yield out.getvalue()


def hear_part(app, wav, whole):
    kind = {"Content-Type": "audio/wav"}
    seen, all_pieces = [], list(pieces(wav))
    for i, piece in enumerate(all_pieces):
        q = "id=turn1" + ("&next=1" if i else "&system=en-AU")
        status, h, _ = app.api("POST", f"/api/voice/hear?{q}", piece, kind)
        if status != 200:
            break
        if h.get("text") and (not seen or seen[-1] != h["text"]):
            seen.append(h["text"])
        time.sleep(0.3)
    check(status == 200 and len(seen) >= 2, f"words come while the recording is still coming ({status}): {seen[:3]}")
    t0 = time.time()
    status, h, _ = app.api("POST", "/api/voice/hear?id=turn1&next=1&last=1", b"", kind)
    said = h.get("text", "").lower().split()
    check(status == 200 and h.get("last") and len(set(said) & set(whole.lower().split())) >= 0.7 * len(set(said)) > 0,
          f"the end gives all of it in {time.time() - t0:.1f}s, by {h.get('by')}: {h.get('text', '')[:120]!r}")
    status, _, _ = app.api("POST", "/api/voice/hear?id=turn1&next=1", all_pieces[0], kind)
    check(status == 410, f"the middle of a turn Fusion doesn't know is said so ({status})")
    app.api("POST", "/api/voice/hear?id=turn2", all_pieces[0], kind)
    status, _, _ = app.api("POST", "/api/voice/hear?id=turn2&next=1&drop=1", b"", kind)
    check(status == 200 and app.api("POST", "/api/voice/hear?id=turn2&next=1", all_pieces[0], kind)[0] == 410,
          "a turn can be dropped")
    status, _, _ = app.api("POST", "/api/voice/hear", all_pieces[0], kind)
    check(status == 400, f"sound without its turn is refused ({status})")


def phone_part(app, words, llm):
    """The iPhone app's conversation, by its own code (rust/phone/examples/try_phone), but for the microphone and voice."""
    phone = RELEASE / "examples/try_phone"
    if not phone.is_file():
        print("SKIP the phone: cargo build --release --example try_phone in rust/phone")
        return

    def run(*what):
        r = subprocess.run([str(phone), str(WORK / "phone"), f"127.0.0.1:{app.port}", *what], capture_output=True, text=True, timeout=180)
        return jload(r.stdout) or {"error": r.stderr}
    app.api("PUT", "/api/mesh", {"enabled": True})
    for _ in range(100):
        status, a, _ = app.api("POST", "/api/phones/pair", {})
        if status == 200:
            break
        time.sleep(0.2)
    check("error" not in run("pair", a["pairing"]["url"]), "a phone is paired")
    id_ = app.api("GET", "/api/phones")[1]["phones"][0]["id"]
    app.api("PATCH", f"/api/phones/{id_}", {"library": False})
    off = run("talk", str(WORK / "said.wav"))
    check(not off.get("read") and "Trouble" in [w for w, _ in off.get("lines", [])], f"it says why it can't while the library is off for it ({off.get('lines')})")
    app.api("PATCH", f"/api/phones/{id_}", {"library": True, "change": False})
    llm.slow = 0.1
    t = run("talk", str(WORK / "said.wav"))
    lines = t.get("lines", [])
    check(len(t.get("live", [])) >= 2, f"the phone shows words while you speak ({t.get('live', [])[:3]}, {t.get('error')})")
    # the recording has long pauses, so it may be heard as more than one question
    asked = " ".join(text for who, text in lines if who == "You")
    answers = [text for who, text in lines if who == "Fusion"]
    check(len(set(asked.lower().split()) & set(words.lower().split())) >= 5, f"asked what was said ({asked!r})")
    check(answers and answers[-1].startswith("It came up in"), f"and answered, from its first word ({answers})")
    check(any(r.startswith("It came up in") for r in t.get("read", [])), f"read aloud ({t.get('read')})")


def ui_part(app, env, words, llm):
    try:
        from playwright.sync_api import sync_playwright
    except ImportError:
        check(False, "Playwright for this Python (pip install playwright)")
        return
    port = free_port()
    web = subprocess.Popen([str(RUST), "ui", "--port", str(port), "--api", f"http://127.0.0.1:{app.port}"], env=env,
                           cwd=str(WORK), stdout=open(WORK / "ui.log", "a"), stderr=subprocess.STDOUT)
    base = f"http://127.0.0.1:{port}"
    try:
        for _ in range(300):
            if http("GET", base + "/")[0] == 200:
                break
            time.sleep(0.1)
        with sync_playwright() as p:
            b = p.chromium.launch(executable_path=CHROME, args=[
                "--no-sandbox", "--disable-gpu", "--no-proxy-server", "--use-fake-ui-for-media-stream",
                "--use-fake-device-for-media-stream", f"--use-file-for-fake-audio-capture={WORK / 'said.wav'}%noloop",
                "--autoplay-policy=no-user-gesture-required"])
            ctx = b.new_context(viewport={"width": 1400, "height": 950})
            ctx.grant_permissions(["microphone"], origin=base)
            # no voices in a headless Chrome: what would be read, and when, is noted instead
            ctx.add_init_script("""
                window.__read = [];
                const synth = {speaking: false, pending: false, paused: false, getVoices: () => [], cancel() {}, pause() {}, resume() {},
                    addEventListener() {}, removeEventListener() {},
                    speak(u) { window.__read.push([performance.now(), u.text]); setTimeout(() => { u.onstart && u.onstart(); u.onend && u.onend(); }, 50); }};
                Object.defineProperty(window, 'speechSynthesis', {value: synth, configurable: true});
            """)
            page = ctx.new_page()
            errors = []
            page.on("pageerror", lambda e: errors.append(str(e)))
            page.on("console", lambda m: m.type == "error" and "/api/ask" not in m.text and errors.append("console: " + m.text))
            asked = []
            page.on("request", lambda r: r.method == "POST" and r.url.endswith("/api/ask") and asked.append(r.post_data or ""))
            # where the system has a voice (a Mac, Windows), the page asks Fusion for the sound instead of the browser
            spoken = []
            page.on("response", lambda r: r.url.endswith("/api/voice/speak") and r.ok
                    and spoken.append(jload(r.request.post_data or "{}").get("text", "")))
            page.goto(f"{base}/?token={app.token}", wait_until="networkidle")
            page.goto(f"{base}/ask", wait_until="networkidle")
            talk = page.get_by_role("button", name="Hold to talk (or hold Space)")
            talk.wait_for(timeout=20000)
            check(talk.is_visible(), "Ask has a Talk button")
            check(not page.get_by_text("Microphone on.").count(), "nothing says the microphone is on while it's off")
            llm.slow = 0.25  # the answer comes slowly, so it can be read before it's all there
            talk.click()  # a quick click starts listening
            page.get_by_role("button", name="Send what you said").wait_for(timeout=10000)
            page.get_by_text("Microphone on.").wait_for(timeout=5000)
            check(True, "the page says the microphone is on")
            live = page.locator(".fu-mic-words")
            live.wait_for(timeout=15000)
            page.wait_for_timeout(4000)
            check(len(live.inner_text().split()) >= 2, f"the words show while you speak: {live.inner_text()[:80]!r}")
            WORK.joinpath("talking.png").write_bytes(page.screenshot())
            page.get_by_role("button", name="Send what you said").click()
            for _ in range(240):
                if asked:
                    break
                page.wait_for_timeout(250)
            q = jload(asked[0]).get("question", "") if asked else ""
            check(len(q.split()) >= 3 and q.split()[0].lower().strip(",.") in words.lower(), f"what was said was sent as the question: {q[:100]!r}")
            for _ in range(240):
                read = [t for _, t in page.evaluate("window.__read")] + spoken
                if read and not page.get_by_role("button", name="Stop", exact=True).count():
                    break
                page.wait_for_timeout(250)
            page.wait_for_timeout(1000)
            read = [t for _, t in page.evaluate("window.__read")] + spoken
            check(any("It came up in" in t for t in read), f"the answer is read aloud: {read[:3]}")
            if page.get_by_role("button", name="Turn off").count():
                page.get_by_role("button", name="Turn off").click()
            page.wait_for_timeout(300)
            check(not page.get_by_text("Microphone on.").count(), "Turn off lets the microphone go")
            WORK.joinpath("ask.png").write_bytes(page.screenshot())
            page.goto(f"{base}/settings/all", wait_until="networkidle")
            sec = page.locator("#voice")
            sec.wait_for(timeout=15000)
            check(sec.get_by_text("How you talk").is_visible(), "Settings › Voice is there")
            check(sec.get_by_text("Hearing you with").is_visible(), "Settings › Voice names the speech model")
            sec.scroll_into_view_if_needed()
            WORK.joinpath("settings.png").write_bytes(sec.screenshot())
            check(not errors, f"no errors on the pages ({errors[:4]})")
            b.close()
    finally:
        web.send_signal(signal.SIGINT)
        try:
            web.wait(timeout=30)
        except subprocess.TimeoutExpired:
            web.kill()


def main():
    if not MODEL or not Path(MODEL).is_file():
        raise SystemExit("set VOICE_E2E_MODEL to a whisper.cpp model file (ggml-tiny.en.bin is enough)")
    if not RUST.is_file():
        raise SystemExit(f"build the app first: {RUST}")
    env = setup()
    app = App(env)
    app.start()
    llm = FakeLLM()
    try:
        # Ask needs an AI model to take a question: a stand-in
        status, _, _ = app.api("POST", "/api/settings", {"ai_provider": "custom", "ai_base_url": llm.url,
                                                         "ai_model": "fake-1", "ai_retries": 0})
        check(status == 200, f"the stand-in AI is set ({status})")
        words = api_part(app)
        phone_part(app, words, llm)
        llm.slow = 0
        if not os.environ.get("NO_UI"):
            ui_part(app, env, words, llm)
    finally:
        app.stop()
        llm.close()
    print(f"\n{'FAILED: ' + str(len(FAILS)) if FAILS else 'all passed'}")
    if not FAILS and not os.environ.get("KEEP"):
        shutil.rmtree(WORK, ignore_errors=True)
    sys.exit(1 if FAILS else 0)


if __name__ == "__main__":
    main()
