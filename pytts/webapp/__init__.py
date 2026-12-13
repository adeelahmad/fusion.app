"""pytts ui: the web app service. Serves the built React Spectrum app (./dist) and forwards /api and /media
to the API service (pytts api), streaming both ways (server-sent events, ranged audio, cookies).

It holds no data and no token: signing in, permissions and every check stay in the API. When this one is
bound to localhost it only answers to localhost names (no DNS rebinding through the forwarding).

The app's source is web/ in a source checkout; `pytts ui --build` rebuilds dist/ there (Node.js 20+)."""

import asyncio
import sys
import mimetypes
import os
import shutil
import subprocess
from pathlib import Path
from typing import Optional

from aiohttp import ClientConnectionError, ClientPayloadError, ClientSession, ClientTimeout, TCPConnector, web

from .. import __version__

DIST = Path(__file__).resolve().parent / "dist"
SOURCE = Path(__file__).resolve().parent.parent.parent / "web"     # only in a source checkout
LOCAL_HOSTS = {"127.0.0.1", "localhost", "::1", "[::1]"}
# what goes to the API, and what comes back
FORWARD = {"accept", "accept-encoding", "accept-language", "authorization", "cookie", "content-type", "if-range",
           "if-modified-since",
           "if-none-match", "last-event-id", "range", "x-pytts", "user-agent"}
BACK = {"content-type", "content-length", "content-range", "accept-ranges", "content-disposition", "content-encoding",
        "cache-control", "etag", "last-modified", "set-cookie", "x-accel-buffering", "access-control-allow-origin"}
MISSING = """<!doctype html><meta charset=utf-8><title>pytts</title>
<body style="font:16px system-ui,sans-serif;max-width:40em;margin:4em auto;padding:0 1em;line-height:1.5">
<h1>The pytts web app isn't built here</h1>
<p>This copy of pytts has the API but not the web app's files ({dist}).</p>
<p>From a source checkout: <code>pytts ui --build</code> (needs Node.js 20 or newer), then start pytts again.
Releases and <code>pip install pytts-whisper</code> come with it built.</p>
<p>The API itself is running: <code>pytts search</code>, <code>pytts ai</code> and the other commands work.</p>"""


def built() -> bool:
    return (DIST / "index.html").is_file()


class UI:
    def __init__(self, api_url: str, host: str = "127.0.0.1"):
        # http://host:port, or the API's file socket (unix:/path/api.sock) or named pipe (pipe:\\.\pipe\name)
        self.via = ""
        if api_url.startswith(("unix:", "pipe:")):
            self.via = api_url
            api_url = "http://localhost"
        self.api = api_url.rstrip("/")
        self.host = host
        self.session: Optional[ClientSession] = None
        self.app = self.build()

    def build(self) -> web.Application:
        app = web.Application(middlewares=[self.guard], client_max_size=80 * 1024 * 1024)  # attachments on pages
        app.router.add_route("*", "/api/{tail:.*}", self.forward)
        app.router.add_route("*", "/media/{tail:.*}", self.forward)
        app.router.add_route("*", "/iiif/{tail:.*}", self.forward)      # published manifests (no sign-in)
        app.router.add_route("*", "/public/{tail:.*}", self.forward)    # and their media
        app.router.add_get("/{tail:.*}", self.page)
        app.on_startup.append(self.startup)
        app.on_cleanup.append(self.cleanup)
        return app

    async def startup(self, app) -> None:
        # no total timeout: event streams and long downloads stay open
        if self.via.startswith("unix:"):
            from aiohttp import UnixConnector
            connector = UnixConnector(path=self.via[5:], limit=200)
        elif self.via.startswith("pipe:"):
            from aiohttp import NamedPipeConnector
            connector = NamedPipeConnector(path=self.via[5:], limit=200)
        else:
            connector = TCPConnector(limit=200)
        self.session = ClientSession(auto_decompress=False, connector=connector,
                                     timeout=ClientTimeout(total=None, connect=10, sock_read=None))

    async def cleanup(self, app) -> None:
        if self.session is not None:
            await self.session.close()

    @web.middleware
    async def guard(self, request: web.Request, handler):
        raw = request.host or ""
        host = raw.split("]")[0] + "]" if raw.startswith("[") else raw.rsplit(":", 1)[0]
        if self.host in LOCAL_HOSTS and host not in LOCAL_HOSTS:
            return web.Response(status=403, text="pytts: this server only answers to localhost")
        resp = await handler(request)
        if isinstance(resp, web.Response):
            resp.headers.setdefault("X-Content-Type-Options", "nosniff")
            resp.headers.setdefault("Referrer-Policy", "same-origin")
        return resp

    async def forward(self, request: web.Request) -> web.StreamResponse:
        headers = {k: v for k, v in request.headers.items() if k.lower() in FORWARD}
        headers["X-Forwarded-Host"] = request.host
        headers["X-Forwarded-Proto"] = request.scheme
        body = await request.read() if request.body_exists else None
        try:
            async with self.session.request(request.method, self.api + request.rel_url.path_qs, headers=headers,
                                            data=body, allow_redirects=False) as up:
                resp = web.StreamResponse(status=up.status, reason=up.reason)
                for k, v in up.headers.items():
                    if k.lower() in BACK:
                        resp.headers.add(k, v)
                if up.headers.get("Content-Type", "").startswith("text/event-stream"):
                    resp.headers["X-Accel-Buffering"] = "no"
                await resp.prepare(request)
                try:
                    async for chunk in up.content.iter_any():
                        await resp.write(chunk)
                    await resp.write_eof()
                except (ConnectionError, ClientPayloadError, ClientConnectionError, asyncio.CancelledError):
                    # the browser went away (a closed tab, a stopped stream, the player seeking: it drops the
                    # old range request) or the API ended the stream: nothing is wrong, nothing to log
                    pass
                return resp
        except ClientConnectionError:
            return web.json_response({"error": f"the pytts API isn't answering at {self.via or self.api}: start it "
                                               f"with `pytts serve` (or `pytts api`)"}, status=502)

    async def page(self, request: web.Request) -> web.StreamResponse:
        if not built():
            return web.Response(text=MISSING.format(dist=DIST), content_type="text/html", status=503)
        tail = request.match_info.get("tail", "")
        if tail:
            path = (DIST / tail).resolve()
            if path.is_file() and DIST.resolve() in path.parents:
                cache = "public, max-age=31536000, immutable" if tail.startswith("assets/") else "no-cache"
                ctype = mimetypes.guess_type(path.name)[0] or "application/octet-stream"
                return web.FileResponse(path, headers={"Cache-Control": cache, "Content-Type": ctype})
            if tail.startswith("assets/"):
                raise web.HTTPNotFound()
        # every app route (/, /file/12, /people/Ali, ...) is the app's page
        return web.FileResponse(DIST / "index.html", headers={"Cache-Control": "no-store",
                                                              "Content-Type": "text/html; charset=utf-8"})


def serve_ui(api_url: str, host: str = "127.0.0.1", port: int = 8765, quiet: bool = False) -> None:
    ui = UI(api_url, host)
    if not quiet:
        print(f"pytts ui {__version__}: http://{host}:{port}/ (the API: {api_url})"
              + ("" if built() else " - the web app isn't built: pytts ui --build"), flush=True)
    from .. import ports
    ports.leave_with_parent()
    again = {"restart": False}

    async def restartable(app) -> None:
        """System > Web app > Restart: the API sends SIGUSR2; this service stops and starts again."""
        import signal
        if not hasattr(signal, "SIGUSR2"):
            return
        from aiohttp.web_runner import GracefulExit

        def restart() -> None:
            again["restart"] = True
            raise GracefulExit()
        try:
            asyncio.get_running_loop().add_signal_handler(signal.SIGUSR2, restart)
        except (NotImplementedError, RuntimeError, ValueError):
            pass
    ui.app.on_startup.append(restartable)
    try:
        web.run_app(ui.app, host=host, port=port, print=None, handle_signals=True, shutdown_timeout=10)
    except OSError as e:
        if not ports.in_use(e):
            raise
        print(f"pytts ui: port {port} on {host} is taken (pytts ui --port N for another)", file=sys.stderr, flush=True)
        raise SystemExit(ports.IN_USE) from None
    if again["restart"]:
        ports.restart_self("ui")


def build_app(log=print) -> str:
    """npm install + build in web/ (a source checkout), writing dist/ here."""
    if not (SOURCE / "package.json").is_file():
        raise RuntimeError("the web app's source (web/) isn't here: this is an installed copy, which comes with the "
                           "app built. Rebuilding needs a source checkout.")
    npm = shutil.which("npm") or shutil.which("npm.cmd")
    if not npm:
        raise RuntimeError("building the web app needs Node.js 20+ (npm): https://nodejs.org or your package manager")
    env = {**os.environ, "npm_config_fund": "false", "npm_config_audit": "false"}
    for args in ([npm, "ci"] if (SOURCE / "package-lock.json").is_file() else [npm, "install"], [npm, "run", "build"]):
        log(f"pytts: {' '.join(Path(args[0]).name if i == 0 else a for i, a in enumerate(args))} (in {SOURCE})")
        r = subprocess.run(args, cwd=SOURCE, env=env)
        if r.returncode != 0:
            raise RuntimeError(f"`{' '.join(args[1:])}` failed (exit {r.returncode})")
    if not built():
        raise RuntimeError(f"the build finished but {DIST / 'index.html'} isn't there")
    return str(DIST)
