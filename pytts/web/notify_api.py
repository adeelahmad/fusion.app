"""The API for notifications (pytts/notify.py): the bell's list, marking read and clearing, the settings (kinds,
collections, watched folders, quiet hours, grouping, voices to follow, low space), pop-ups for the desktop app and
the browser, and a test one."""

from typing import Any

from aiohttp import web

from .. import notify as N


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class NotifyAPI:
    def __init__(self, server):
        self.s = server

    @property
    def n(self) -> N.Notifier:
        if getattr(self.s, "notifier", None) is None:
            raise web.HTTPServiceUnavailable(text="notifications are starting")
        return self.s.notifier

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/notifications", self.listing), ("POST", "/api/notifications/read", self.read),
                ("POST", "/api/notifications/dismiss", self.dismiss),
                ("GET", "/api/notifications/settings", self.get_settings),
                ("PUT", "/api/notifications/settings", self.put_settings),
                ("GET", "/api/notifications/popups", self.popups), ("POST", "/api/notifications/test", self.test)):
            r.add_route(method, path, fn)

    async def listing(self, request: web.Request) -> web.Response:
        """?limit=50&before=<id>&unread=1: the newest first."""
        q = request.query
        try:
            limit = int(q.get("limit") or 50)
            before = int(q["before"]) if q.get("before") else None
        except ValueError:
            return _ok({"error": "limit and before are numbers"}, 400)
        return _ok(self.n.listing(limit, before, q.get("unread") in ("1", "true", "yes")))

    async def _ids(self, request: web.Request):
        data = await self.s.body(request)
        ids = data.get("ids") or []
        if not isinstance(ids, list) or not all(isinstance(i, int) and not isinstance(i, bool) for i in ids):
            raise web.HTTPBadRequest(text='{"error": "ids: a list of numbers"}', content_type="application/json")
        return data, ids

    async def read(self, request: web.Request) -> web.Response:
        """{ids: [...]} or {all: true}: read."""
        data, ids = await self._ids(request)
        n = self.n.mark_read(ids, everything=bool(data.get("all")))
        return _ok({"read": n, "unread": self.n.unread()})

    async def dismiss(self, request: web.Request) -> web.Response:
        """{ids: [...]} or {read: true} (every one already read): gone from the bell."""
        data, ids = await self._ids(request)
        n = self.n.dismiss(ids, read=bool(data.get("read")))
        return _ok({"dismissed": n, "unread": self.n.unread()})

    def _settings_view(self) -> dict:
        return {**self.n.settings(), "kinds_info": [{"kind": k, "label": v[0], "help": v[1], "default": v[2]}
                                                    for k, v in N.KINDS.items()],
                "levels": list(N.LEVELS), "folder_kinds": list(N.FOLDER_KINDS),
                "collection_kinds": list(N.COLLECTION_KINDS), "quiet_now": N.quiet_now(self.n.settings())}

    async def get_settings(self, request: web.Request) -> web.Response:
        return _ok(self._settings_view())

    async def put_settings(self, request: web.Request) -> web.Response:
        """The whole settings, or a part: {kinds: {...}} changes those kinds and leaves the rest; {collections:
        {id: level|null}} and {folders: {path: level|null}} set or (null, "default") drop one."""
        data = await self.s.body(request)
        now = self.n.settings()
        merged = {**now}
        if isinstance(data.get("kinds"), dict):
            merged["kinds"] = {**now["kinds"], **data["kinds"]}
        if isinstance(data.get("quiet"), dict):
            merged["quiet"] = {**now["quiet"], **data["quiet"]}
        for scope in ("collections", "folders"):
            given = data.get(scope)
            if isinstance(given, dict):
                d = dict(now[scope])
                for k, v in given.items():
                    if v in (None, "default"):
                        d.pop(str(k), None)
                    else:
                        d[str(k)] = v
                merged[scope] = d
        for k in ("group_minutes", "voices", "low_disk_gb"):
            if k in data:
                merged[k] = data[k]
        bad = [f"{k}: {v!r}" for k, v in (data.get("kinds") or {}).items()
               if k not in N.KINDS or v not in N.LEVELS] if isinstance(data.get("kinds"), dict) else []
        for scope in ("collections", "folders"):
            if isinstance(data.get(scope), dict):
                bad += [f"{scope} {k}: {v!r}" for k, v in data[scope].items() if v not in (None, "default") + N.LEVELS]
        if bad:
            return _ok({"error": "not a kind or level: " + ", ".join(bad[:5]), "levels": list(N.LEVELS)}, 400)
        self.n.save(merged)
        return _ok(self._settings_view())

    async def popups(self, request: web.Request) -> web.Response:
        """?after=<seq>&desktop=1: pop-ups since then (the desktop app asks every few seconds and shows them; while
        it does, the browser leaves them to it)."""
        try:
            after = int(request.query.get("after") or 0)
        except ValueError:
            return _ok({"error": "after is a number"}, 400)
        return _ok(self.n.popups(after, desktop=request.query.get("desktop") in ("1", "true", "yes")))

    async def test(self, request: web.Request) -> web.Response:
        return _ok({"note": self.n.test()})
