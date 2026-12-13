"""Commands for the app around the transcriber: pytts serve (api + ui), ai, watch, service, update."""

import argparse
import asyncio
import json
import os
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional

from . import __version__
from . import settings as S


def _parser(cmd: str, help_: str) -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(prog=f"pytts {cmd}", description=help_)
    p.add_argument("--db", default=None, help="catalogue (default ~/.config/pytts/pytts.db)")
    p.add_argument("--config", default=None)
    p.add_argument("--json", action="store_true", help="JSON on stdout")
    return p


def _settings(args, **flags) -> S.Settings:
    cfg, _ = S.load({"db": getattr(args, "db", None), **flags}, getattr(args, "config", None))
    from . import logs
    logs.apply(cfg)
    return cfg


class _Progress:
    """'writing... 120 words' on one line of a terminal while a reply nobody reads live arrives."""

    def __init__(self):
        self.shown = False

    def writing(self, words: int) -> None:
        if sys.stderr.isatty():
            print(f"\rpytts: the model is writing... {words} words ", end="", file=sys.stderr, flush=True)
            self.shown = True

    def clear(self) -> None:
        if self.shown:
            print("\r\033[K", end="", file=sys.stderr, flush=True)
            self.shown = False


_PROGRESS = _Progress()


def _say(msg: str) -> None:
    _PROGRESS.clear()
    print(f"pytts: {msg}", file=sys.stderr, flush=True)


# --------------------------------------------------------------------------- #
# serve (both services), api, ui
# --------------------------------------------------------------------------- #
def _need_web(cfg: S.Settings) -> None:
    from . import bootstrap
    why = bootstrap.ensure(["web"], cfg.device, cfg.auto_install, _say)["web"]
    if why:
        raise SystemExit(f"the web app and API need aiohttp: {why}")


def _shown(host: str) -> str:
    return "127.0.0.1" if host in ("0.0.0.0", "::", "") else host


def api(argv: List[str]) -> int:
    p = _parser("api", "The API service on its own: JSON, event streams and media for the web app (pytts ui), "
                       "scripts and other clients. Needs the access token (Bearer header or the sign-in cookie).")
    p.add_argument("--host", default=None, help="address to listen on (default 127.0.0.1)")
    p.add_argument("--port", type=int, default=None, help="default 8767 (api_port)")
    p.add_argument("--watch", action="store_true", help="also watch folders and transcribe new recordings")
    p.add_argument("--new-token", action="store_true", help="make a new access token (signs every browser out)")
    args = p.parse_args(argv)
    cfg = _settings(args)
    _need_web(cfg)
    from . import ports
    from .web.server import serve_api
    ports.claim(args.host or cfg.api_host, args.port or cfg.api_port, "the API", "--port" if not
                os.environ.get("PYTTS_SUPERVISOR") else "--api-port")
    serve_api(cfg, args.config, args.host or "", args.port or 0, args.watch, args.new_token)
    return 0


def ui(argv: List[str]) -> int:
    p = _parser("ui", "The web app service on its own: serves the app and forwards /api and /media to pytts api. "
                      "--build rebuilds the app from web/ (a source checkout; needs Node.js 20+).")
    p.add_argument("--host", default=None, help="address to listen on (default 127.0.0.1; 0.0.0.0 = other machines "
                                                "too, still token-protected by the API)")
    p.add_argument("--port", type=int, default=None, help="default 8765 (web_port)")
    p.add_argument("--api", default=None, metavar="URL", help="where pytts api is (default http://127.0.0.1:8767)")
    p.add_argument("--build", action="store_true", help="build the web app (npm ci && npm run build in web/), then exit")
    args = p.parse_args(argv)
    cfg = _settings(args)
    if args.build:
        from .webapp import build_app
        try:
            print(f"pytts: built {build_app(_say)}")
        except RuntimeError as e:
            raise SystemExit(str(e)) from None
        return 0
    _need_web(cfg)
    from . import ports
    from .webapp import serve_ui
    ports.claim(args.host or cfg.web_host, args.port or cfg.web_port, "the web app", "--port")
    from .web.server import socket_url
    serve_ui(args.api or socket_url(cfg) or f"http://{_shown(cfg.api_host)}:{cfg.api_port}", args.host or cfg.web_host,
             args.port or cfg.web_port)
    return 0


class _Child:
    """One service run as `python -m pytts api|ui ...`, restarted if it stops unexpectedly."""

    def __init__(self, name: str, args: List[str], env: Dict[str, str]):
        self.name, self.args, self.env = name, args, env
        self.proc = None
        self.starts: List[float] = []

    def start(self, counted: bool = True) -> None:
        import subprocess
        import time
        self.starts = [t for t in self.starts if time.time() - t < 60] + ([time.time()] if counted else [])
        self.proc = subprocess.Popen([sys.executable, "-m", "pytts", self.name] + self.args, env=self.env)

    def check(self) -> Optional[str]:
        """None while it runs; otherwise restart it (or say why not)."""
        if self.proc is None or self.proc.poll() is None:
            return None
        from .ports import IN_USE, RESTART
        if self.proc.returncode == RESTART:  # asked to (System > Restart)
            _say(f"{self.name} restarting")
            self.start(counted=False)
            return None
        if self.proc.returncode == 0:
            return f"pytts {self.name} stopped"
        if self.proc.returncode == IN_USE:
            return f"pytts {self.name} couldn't start: its port is taken (above)"
        if len(self.starts) >= 5:
            return f"pytts {self.name} keeps stopping (exit {self.proc.returncode}); giving up"
        _say(f"{self.name} stopped (exit {self.proc.returncode}); starting it again")
        self.start()
        return None

    def stop(self) -> None:
        import subprocess
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(30)
            except subprocess.TimeoutExpired:
                self.proc.kill()


def _open(url: str) -> None:
    try:
        import webbrowser
        webbrowser.open(url)
    except Exception:
        pass


def _running_version(host: str, port: int, tok: str) -> Optional[str]:
    """The version of the pytts API answering there (None when it doesn't)."""
    import json
    import urllib.request
    req = urllib.request.Request(f"http://{_shown(host)}:{port}/api/info",
                                 headers={"Authorization": f"Bearer {tok}", "X-Pytts": "1"})
    try:
        with urllib.request.urlopen(req, timeout=3) as r:
            return str(json.loads(r.read().decode()).get("version") or "") or None
    except Exception:
        return None


def serve(argv: List[str]) -> int:
    p = _parser("serve", "The web app and its API, as two services started (and kept running) together: "
                         "pytts api (JSON, media, jobs) and pytts ui (the app, forwarding to the API). "
                         "Private: localhost and an access token by default.")
    p.add_argument("--host", default=None, help="the web app's address (default 127.0.0.1; 0.0.0.0 = other machines "
                                                "too, still token-protected)")
    p.add_argument("--port", type=int, default=None, help="the web app's port (default 8765)")
    p.add_argument("--api-port", type=int, default=None, help="the API's port (default 8767; it stays on 127.0.0.1)")
    p.add_argument("--watch", action="store_true", help="also watch folders and transcribe new recordings")
    p.add_argument("--open", action="store_true", help="open it in the browser")
    p.add_argument("--new-token", action="store_true", help="make a new access token (signs every browser out)")
    g = p.add_mutually_exclusive_group()
    g.add_argument("--api-only", action="store_true", help="just the API (= pytts api)")
    g.add_argument("--ui-only", action="store_true", help="just the web app (= pytts ui)")
    args = p.parse_args(argv)
    cfg = _settings(args)
    _need_web(cfg)
    common = (["--config", args.config] if args.config else []) + (["--db", args.db] if args.db else [])
    api_port = args.api_port or cfg.api_port
    if args.api_only:
        return api(common + (["--port", str(api_port)]) + (["--watch"] if args.watch else [])
                   + (["--new-token"] if args.new_token else []))
    from .web.server import socket_url
    api_url = socket_url(cfg) or f"http://{_shown(cfg.api_host)}:{api_port}"  # (its file socket, when it has one)
    if args.ui_only:
        return ui(common + (["--host", args.host] if args.host else []) + (["--port", str(args.port)] if args.port else [])
                  + ["--api", api_url])
    import signal
    import time
    from . import ports
    from .web.server import token
    tok = token(args.new_token)
    host, port = args.host or cfg.web_host, args.port or cfg.web_port
    url = f"http://{_shown(host)}:{port}/?token={tok}"
    if not ports.free(cfg.api_host, api_port):  # pytts already running here? (this version: just open it)
        h = ports.holder(api_port)
        running = _running_version(cfg.api_host, api_port, tok) if h and h["pytts"] in ("api", "serve") else None
        if running == __version__ and not ports.free(host, port) and (ports.holder(port) or {}).get("pytts") == "ui":
            print(f"pytts {__version__} is already running (pid {h['pid']}): {url}", flush=True)
            if args.open:
                _open(url)
            return 0
        if running:
            raise SystemExit(f"pytts {running} is still running (pid {h['pid']}: pytts {h['pytts']}): stop it first - "
                             f"Ctrl-C where it runs, or kill {h['pid']}; if it's the background service: pytts "
                             f"service uninstall")
    ports.claim(cfg.api_host, api_port, "the API", "--api-port")
    ports.claim(host, port, "the web app", "--port")
    root = str(Path(__file__).resolve().parent.parent)
    env = {**os.environ, "PYTHONPATH": os.pathsep.join(filter(None, [root, os.environ.get("PYTHONPATH")])),
           "PYTTS_SUPERVISOR": str(os.getpid())}  # the services stop if this does (killed, crashed)
    children = [
        _Child("api", common + ["--port", str(api_port)] + (["--watch"] if args.watch else []), env),
        _Child("ui", common + ["--host", host, "--port", str(port), "--api", api_url], env)]
    stopping = {"now": False}

    def stop(*_):
        stopping["now"] = True
    ports.leave_with_parent(stop)  # started by the desktop app (PYTTS_SUPERVISOR): stop with it, however it ends
    old = {sig: signal.signal(sig, stop) for sig in (signal.SIGINT, signal.SIGTERM)}
    try:
        for c in children:
            c.start()
        print(f"pytts {__version__}: {url}" + (" (also reachable from other machines)" if host in ("0.0.0.0", "::")
                                                else ""), flush=True)
        _say(f"two services: the web app on {host}:{port}, the API on {_shown(cfg.api_host)}:{api_port}"
             + (f" and {api_url[5:]}" if not api_url.startswith("http") else "")
             + ("; watching folders" if args.watch else "") + ". Ctrl-C stops both")
        if args.open:
            _open(url)
        while not stopping["now"]:
            time.sleep(0.5)
            for c in children:
                why = c.check()
                if why:
                    _say(why)
                    stopping["now"] = True
                    break
    finally:
        for c in reversed(children):
            c.stop()
        for sig, h in old.items():
            signal.signal(sig, h)
    return 0


# --------------------------------------------------------------------------- #
# watch
# --------------------------------------------------------------------------- #
def watch(argv: List[str]) -> int:
    p = _parser("watch", "Transcribe new recordings in folders as they arrive (polling; works on network shares). "
                         "With no folders: the ones in config (watch_dirs) and those added with --add.")
    p.add_argument("dirs", nargs="*", help="watch just these (not saved)")
    p.add_argument("--add", action="append", metavar="DIR", help="remember a folder to watch")
    p.add_argument("--remove", action="append", metavar="DIR", help="stop watching a folder")
    p.add_argument("--list", action="store_true", help="the folders being watched")
    p.add_argument("--once", action="store_true", help="one pass: transcribe what's ready, then exit")
    p.add_argument("--interval", type=float, default=None, help="seconds between scans (default 60)")
    p.add_argument("--settle", type=float, default=None, help="a file must be unchanged this long (default 120 s)")
    p.add_argument("--only-known-voices", action=argparse.BooleanOptionalAction, default=None,
                   help="with --add: transcribe only recordings where a named voice speaks; just index the voices "
                        "of the others (default: watch_only_known_voices in config, off)")
    args = p.parse_args(argv)
    cfg = _settings(args, watch_interval=args.interval, watch_settle=args.settle)

    async def manage() -> List[Dict[str, Any]]:
        from . import catalog as C
        from .store import Store
        store = await Store(cfg.db).open()
        try:
            for d in args.add or []:
                if not Path(d).expanduser().is_dir():
                    from . import storage as ST  # a folder on a remote (remote:path), set up with pytts storage
                    names = [r["name"] for r in ST.remotes(cfg)] if ":" in d and ST.exe(cfg) else []
                    if not ST.is_remote(d, names):
                        raise SystemExit(f"not a folder here, nor on a remote set up in Storage (remote:path): {d}")
                    t = ST.test(cfg, d)
                    if not t["ok"]:
                        raise SystemExit(f"{d}: {t['error']}")
                opts = {} if args.only_known_voices is None else {"only_known_voices": args.only_known_voices}
                await C.add_watch(store, d, opts)
            for d in args.remove or []:
                target = str(Path(d).expanduser().resolve())
                for w in await C.watches(store):
                    if w["path"] == target or str(w["id"]) == d:
                        await C.remove_watch(store, w["id"])
            return await C.watches(store)
        finally:
            await store.close()
    if args.add or args.remove or args.list:
        if not cfg.db:
            raise SystemExit("watching needs the catalogue (db is off)")
        rows = asyncio.run(manage())
        cfg_dirs = [str(Path(d).expanduser().resolve()) for d in cfg.watch_dirs]
        if args.json:
            print(json.dumps({"folders": rows, "config": cfg_dirs}, default=str))
        else:
            for w in rows:
                known = (w.get("options") or {}).get("only_known_voices")
                if known is None:
                    known = cfg.watch_only_known_voices or cfg.only_known_voices
                print(f"{w['id']:3d} {'on ' if w['enabled'] else 'off'} {w['path']}"
                      + ("  [known voices only]" if known else "")
                      + (f"  ({w['files']} files)" if w.get("files") is not None else "")
                      + (f"  {w['note']}" if w.get("note") else ""))
            for d in cfg_dirs:
                print(f"  - on  {d}  (config)")
            if not rows and not cfg_dirs:
                print("no folders watched (pytts watch --add DIR)")
        if not (args.once or args.dirs) or args.list:
            return 0
    from .watch import Watcher

    def event(ev: Dict[str, Any]) -> None:
        if args.json:
            print(json.dumps(ev, default=str), flush=True)
        elif ev.get("type") == "watch.file":
            print(f"{ev.get('status', '')[:70]:70s} {ev.get('file')}", flush=True)
    w = Watcher(cfg, args.dirs or None, log=_say, on_event=event)

    async def go():
        folders = await w.folders()
        if not folders:
            raise SystemExit("no folders to watch: pytts watch DIR, pytts watch --add DIR, or watch_dirs in config")
        _say(f"watching {len(folders)} folder{'s' * (len(folders) != 1)} every {cfg.watch_interval:.0f}s "
             f"(files are taken once unchanged for {cfg.watch_settle:.0f}s); Ctrl-C stops")
        await w.run_forever(once=args.once)
    try:
        asyncio.run(go())
    except KeyboardInterrupt:
        return 130
    return 0


# --------------------------------------------------------------------------- #
# service / update
# --------------------------------------------------------------------------- #
def service(argv: List[str]) -> int:
    p = argparse.ArgumentParser(prog="pytts service", description="Run `pytts serve --watch` at login "
                                "(launchd on macOS, systemd --user on Linux).")
    p.add_argument("action", choices=("install", "uninstall", "status"))
    p.add_argument("--no-watch", action="store_true", help="web UI only")
    p.add_argument("--port", type=int, default=None)
    args = p.parse_args(argv)
    from . import service as svc
    try:
        if args.action == "install":
            print(svc.install_service(not args.no_watch, ["--port", str(args.port)] if args.port else None))
        elif args.action == "uninstall":
            print(svc.uninstall_service())
        else:
            print(svc.service_status())
    except RuntimeError as e:
        raise SystemExit(str(e)) from None
    return 0


def update(argv: List[str]) -> int:
    p = argparse.ArgumentParser(prog="pytts update", description="Update this copy of pytts in place (the old one "
                                "is kept in ~/.config/pytts/backups), then top up its packages.")
    p.add_argument("--from", dest="source", default="", help="a pytts.zip, a folder, or an https:// URL of a zip "
                                                              "(default: git pull, in a git checkout)")
    p.add_argument("--check", action="store_true", help="just show this copy's version and where it lives")
    args = p.parse_args(argv)
    from . import service as svc
    if args.check:
        kind = " (git checkout)" if (svc.ROOT / ".git").exists() else "" if svc.checkout() else " (installed package)"
        print(f"pytts {__version__} in {svc.ROOT}{kind}")
        return 0
    try:
        print(svc.update(args.source, _say))
    except RuntimeError as e:
        raise SystemExit(str(e)) from None
    return 0


# --------------------------------------------------------------------------- #
# ai
# --------------------------------------------------------------------------- #
AI_HELP = """pytts ai COMMAND ...
  status                         is it set up, and with what
  setup [--provider P] [--model M] [--base-url U] [--key]   configure (the key is asked for, kept in secrets.yml)
  models                         the models the provider offers
  test                           a one-word round trip
  workflows                      built-in and your prompt workflows (~/.config/pytts/prompts/*.yml)
  summary FILE                   = run summary FILE
  run WORKFLOW|"prompt" FILE     run a workflow or your own prompt on a recording (FILE: path or #id)
  chat FILE [-m MESSAGE]         ask about one recording (interactive without -m)
  ask "question" [--deep] [--max-tools N] [--report out.md]   ask the whole archive (AI searches it)
  docs [FILE]                    AI notes and reports saved in the catalogue;  doc ID  prints one
Settings: ai_provider, ai_model, ai_base_url, ai_context_tokens, ai_output_language (pytts config)."""


def ai(argv: List[str]) -> int:
    if not argv or argv[0] in ("-h", "--help", "help"):
        print(AI_HELP)
        return 0
    sub, rest = argv[0], argv[1:]
    handlers = {"status": _ai_status, "setup": _ai_setup, "models": _ai_models, "test": _ai_test,
                "workflows": _ai_workflows, "summary": lambda a: _ai_run(["summary", *a]), "run": _ai_run,
                "chat": _ai_chat, "ask": _ai_ask, "docs": _ai_docs, "doc": _ai_doc}
    if sub not in handlers:
        raise SystemExit(f"unknown: pytts ai {sub}\n{AI_HELP}")
    from .llmgate import CALLER, Caller

    def tell(ev: Dict[str, Any]) -> None:  # waits and tries again, said on stderr (the answer is on stdout)
        if ev.get("type") == "ai.retry":
            of = f" of {ev['of']}" if ev.get("of") else ""
            print(f"\npytts: the AI server didn't answer properly ({ev.get('why')}): trying again in {ev.get('in')} s "
                  f"(try {ev.get('try')}{of})", file=sys.stderr)
        elif ev.get("type") == "restart":
            print("\npytts: writing the answer again from the start\n", file=sys.stderr)
    CALLER.set(Caller(what=f"pytts ai {sub}", priority="interactive" if sub in ("chat", "ask") else "normal", note=tell))
    return handlers[sub](rest)


def _client(cfg):
    from .llm import Client
    c = Client.from_settings(cfg)
    if c.problem():
        raise SystemExit(f"AI isn't set up: {c.problem()}\n  pytts ai setup --provider openai --model <model> --key")
    return c


def _ai_status(argv: List[str]) -> int:
    p = _parser("ai status", "Is AI set up?")
    cfg = _settings(p.parse_args(argv))
    from .llm import Client
    c = Client.from_settings(cfg)
    print(c.describe())
    if c.problem():
        print(f"not ready: {c.problem()}")
        return 1
    server = c.server_context()
    used = c.context_tokens(cfg.ai_context_tokens)
    print(f"context: {used} tokens" + (f" (the server runs it with {server}; ai_context_tokens is {cfg.ai_context_tokens})"
                                       if server and server < cfg.ai_context_tokens else
                                       f" (server: {server})" if server else ""))
    if c.provider == "ollama" and not server:
        print("  the server didn't say its context size for this model: Ollama cuts longer prompts silently. Set "
              "OLLAMA_CONTEXT_LENGTH on the server (or PARAMETER num_ctx in the model's Modelfile), or lower "
              "ai_context_tokens to match.")
    print(f"thinking: {c.effort() or 'model default'}")
    print("ready")
    return 0


def _ai_setup(argv: List[str]) -> int:
    from .llm import PRESETS
    p = _parser("ai setup", "Configure the AI provider (written to config.yml; the key to secrets.yml, 0600).")
    p.add_argument("--provider", choices=list(PRESETS))
    p.add_argument("--model")
    p.add_argument("--base-url")
    p.add_argument("--key", action="store_true", help="ask for the API key (input hidden)")
    p.add_argument("--context-tokens", type=int)
    p.add_argument("--reasoning", choices=["auto", "none", "low", "medium", "high"],
                   help="thinking models: how hard to think (auto: none on ollama / lmstudio)")
    p.add_argument("--language", help="language AI writes in (default English)")
    args = p.parse_args(argv)
    if args.base_url:
        from .llm import normalize_url
        args.base_url = normalize_url(args.provider or _settings(args).ai_provider, args.base_url)
    values = {k: v for k, v in (("ai_provider", args.provider), ("ai_model", args.model), ("ai_base_url", args.base_url),
                                ("ai_context_tokens", args.context_tokens), ("ai_reasoning", args.reasoning),
                                ("ai_output_language", args.language)) if v is not None}
    if values:
        print(f"wrote {S.set_config_values(values)}: {', '.join(values)}")
    if args.key:
        import getpass
        key = getpass.getpass("API key (input hidden): ").strip()
        S.write_secret("ai_api_key", key)
        print(f"{'saved' if key else 'removed'} the key in {S.SECRETS_FILE} (readable by you only)")
    return _ai_status([*(["--config", args.config] if args.config else [])])


def _ai_models(argv: List[str]) -> int:
    args = _parser("ai models", "Models the provider offers.").parse_args(argv)
    cfg = _settings(args)
    from .llm import Client, LLMError
    try:
        models = Client.from_settings(cfg).models()
    except LLMError as e:
        raise SystemExit(str(e)) from None
    print(json.dumps(models) if args.json else "\n".join(models) or "(none listed)")
    return 0


def _ai_test(argv: List[str]) -> int:
    args = _parser("ai test", "A one-word round trip.").parse_args(argv)
    c = _client(_settings(args))
    import time
    t = time.time()
    from .llm import LLMError
    from .llmgate import CALLER, Caller
    CALLER.set(Caller(what="a test of the connection", priority="interactive", retries=0))  # an answer now, or why not
    try:
        r = c.chat([{"role": "user", "content": "Reply with the single word: ready"}], max_tokens=20)
    except LLMError as e:
        raise SystemExit(str(e)) from None
    print(f"{c.describe()}: {r.content.strip()!r} in {time.time() - t:.1f}s")
    return 0


def _ai_workflows(argv: List[str]) -> int:
    args = _parser("ai workflows", "Prompt workflows.").parse_args(argv)
    from .ai import USER_DIR, workflows
    wfs = workflows()
    if args.json:
        print(json.dumps([w.summary() for w in wfs.values()]))
        return 0
    for w in wfs.values():
        print(f"{w.name:14s} {w.title} - {w.description} [{w.source}; {' > '.join(s['kind'] for s in w.steps)}]")
    print(f"\nyours go in {USER_DIR}/<name>.yml (same layout as pytts/prompts/*.yml)")
    return 0


async def _resolve(store, ref: str) -> int:
    ref = ref.strip()
    if ref.lstrip("#").isdigit():
        return int(ref.lstrip("#"))
    mid = await store.media_id(str(Path(ref).expanduser().resolve()))
    if mid is None:
        raise SystemExit(f"{ref}: not in the catalogue (transcribe it first)")
    return mid


def _ai_run(argv: List[str]) -> int:
    p = _parser("ai run", "Run a workflow (or your own prompt in quotes) on a recording.")
    p.add_argument("workflow")
    p.add_argument("file", help="path or #id")
    p.add_argument("--out", help="also write the result to this Markdown file")
    p.add_argument("--no-save", action="store_true", help="don't keep it in the catalogue")
    args = p.parse_args(argv)
    cfg = _settings(args)
    client = _client(cfg)
    from . import catalog as C
    from .ai import Recording, Runner, get_workflow
    from .store import Store
    try:
        wf = get_workflow(args.workflow)
    except ValueError as e:
        raise SystemExit(str(e)) from None
    streamed = {"any": False}

    def event(ev: Dict[str, Any]) -> None:
        if ev["type"] == "text" and not args.json:
            _PROGRESS.clear()
            streamed["any"] = True
            print(ev["text"], end="", flush=True)
        elif ev["type"] == "call":
            _say(f"model call {ev['n']}: {ev['label']}")
        elif ev["type"] == "writing" and not args.json:
            _PROGRESS.writing(ev["words"])

    async def go():
        store = await Store(cfg.db).open()
        try:
            mid = await _resolve(store, args.file)
            rec = await Recording.load(store, mid)
            res = await asyncio.to_thread(Runner(client, cfg, event).run, wf, rec)
            if not args.no_save:
                res["doc_id"] = await C.save_doc(store, mid, "workflow", f"{wf.title} - {rec.title}", res["content"],
                                                 wf.name, args.workflow if wf.name == "custom" else "", client.model,
                                                 {"calls": res["calls"], "chunks": res["chunks"]})
            return res
        finally:
            await store.close()
    from .llm import LLMError
    try:
        res = asyncio.run(go())
    except LLMError as e:
        raise SystemExit(str(e)) from None
    if args.json:
        print(json.dumps(res, ensure_ascii=False, default=str))
    elif not streamed["any"]:
        print(res["content"])
    else:
        print()
    if args.out:
        Path(args.out).write_text(res["content"] + "\n", encoding="utf-8")
        _say(f"wrote {args.out}")
    return 0


def _ai_chat(argv: List[str]) -> int:
    p = _parser("ai chat", "Ask about one recording; follow-ups keep the conversation.")
    p.add_argument("file", help="path or #id")
    p.add_argument("-m", "--message", action="append", help="ask this (repeat for follow-ups); none = interactive")
    args = p.parse_args(argv)
    cfg = _settings(args)
    client = _client(cfg)
    from . import catalog as C
    from .ai import Recording, Runner, chat_answer
    from .llm import LLMError
    from .store import Store

    def event(ev):
        if ev["type"] == "text":
            print(ev["text"], end="", flush=True)

    async def go():
        store = await Store(cfg.db).open()
        try:
            mid = await _resolve(store, args.file)
            rec = await Recording.load(store, mid)
            summary = await store._one("SELECT content FROM ai_docs WHERE media_id = ? AND workflow = 'summary' "
                                       "ORDER BY created DESC LIMIT 1", (mid,))
            runner = Runner(client, cfg, event)
            history: List[Dict[str, str]] = []
            chat_id = None
            questions = iter(args.message or [])
            if not args.message:
                _say(f"#{mid} {rec.title} ({rec.duration}); empty line or Ctrl-D ends")
            while True:
                try:
                    q = next(questions) if args.message else input("\n? ").strip()
                except (StopIteration, EOFError):
                    break
                if not q:
                    break
                if chat_id is None:
                    chat_id = await C.new_chat(store, mid, q)
                await C.add_message(store, chat_id, "user", q)
                answer = await asyncio.to_thread(chat_answer, runner, rec, history, q, (summary or {}).get("content", ""))
                print()
                history += [{"role": "user", "content": q}, {"role": "assistant", "content": answer}]
                await C.add_message(store, chat_id, "assistant", answer, {"model": client.model})
        finally:
            await store.close()
    try:
        asyncio.run(go())
    except (LLMError, KeyboardInterrupt) as e:
        if isinstance(e, LLMError):
            raise SystemExit(str(e)) from None
        return 130
    return 0


def _ai_ask(argv: List[str]) -> int:
    p = _parser("ai ask", "Ask the whole archive: the AI searches, counts and reads transcripts with tools "
                          "(up to a limit), then answers with citations [#file @ hh:mm:ss].")
    p.add_argument("question")
    p.add_argument("--deep", action="store_true", help="search broadly and keep digging (more tool calls)")
    p.add_argument("--max-tools", type=int, default=None, help="tool calls before it must answer "
                                                               "(default ai_tool_calls / ai_deep_tool_calls)")
    p.add_argument("--report", metavar="FILE.md", help="also write a report (kept in the catalogue too)")
    p.add_argument("--quiet", action="store_true", help="don't show the tool calls")
    args = p.parse_args(argv)
    cfg = _settings(args)
    client = _client(cfg)
    from . import catalog as C
    from .ai import Agent
    from .llm import LLMError
    from .store import Store
    limit = args.max_tools or (cfg.ai_deep_tool_calls if args.deep else cfg.ai_tool_calls)

    def event(ev):
        if args.quiet or args.json:
            return
        if ev["type"] == "tool":
            _say(f"[{ev['n']}/{ev['of']}] {ev['name']} {json.dumps(ev['args'], ensure_ascii=False)}")
        elif ev["type"] == "note":
            _say(ev["text"])
        elif ev["type"] == "writing":
            _PROGRESS.writing(ev["words"])
        elif ev["type"] == "call" and ev.get("label") == "report":
            _say("writing the report")

    async def go():
        store = await Store(cfg.db).open()
        try:
            agent = Agent(store, client, cfg, event, limit, args.deep)
            res = await agent.run(args.question)
            if args.report:
                md = await agent.report(args.question, res)
                Path(args.report).write_text(md + "\n", encoding="utf-8")
                res["report_id"] = await C.save_doc(store, None, "report", args.question[:200], md, "", args.question,
                                                    client.model, {"question": args.question,
                                                                   "tool_calls": res["tool_calls"],
                                                                   "sources": res["sources"], "deep": args.deep})
                res["report_file"] = args.report
            return res
        finally:
            await store.close()
    try:
        res = asyncio.run(go())
    except LLMError as e:
        raise SystemExit(str(e)) from None
    if args.json:
        print(json.dumps(res, ensure_ascii=False, default=str))
    else:
        print(res["answer"])
        if res.get("sources"):
            print("\nsources: " + ", ".join(f"#{s['id']} {s['name']}" for s in res["sources"]))
        if res.get("report_file"):
            _say(f"report written to {res['report_file']}")
        _say(f"{res['tool_calls']} tool call{'s' * (res['tool_calls'] != 1)}")
    return 0


def _ai_docs(argv: List[str]) -> int:
    p = _parser("ai docs", "AI notes and reports kept in the catalogue.")
    p.add_argument("file", nargs="?")
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import catalog as C
    from .store import Store

    async def go():
        store = await Store(cfg.db).open()
        try:
            mid = await _resolve(store, args.file) if args.file else None
            return await C.docs(store, mid)
        finally:
            await store.close()
    rows = asyncio.run(go())
    if args.json:
        print(json.dumps(rows, default=str))
    else:
        import datetime
        for r in rows:
            when = datetime.datetime.fromtimestamp(r["created"]).strftime("%Y-%m-%d %H:%M")
            print(f"{r['id']:4d} {when} {r['kind']:8s} {r['title']}" + (f"  (#{r['media_id']})" if r["media_id"] else ""))
    return 0


def _ai_doc(argv: List[str]) -> int:
    p = _parser("ai doc", "Print one saved AI note or report.")
    p.add_argument("id", type=int)
    args = p.parse_args(argv)
    cfg = _settings(args)
    from . import catalog as C
    from .store import Store

    async def go():
        store = await Store(cfg.db).open()
        try:
            return await C.doc(store, args.id)
        finally:
            await store.close()
    d = asyncio.run(go())
    if not d:
        raise SystemExit(f"no document {args.id}")
    print(json.dumps(d, default=str, ensure_ascii=False) if args.json else d["content"])
    return 0


HANDLERS = {"serve": serve, "api": api, "ui": ui, "watch": watch, "service": service, "update": update, "ai": ai}
