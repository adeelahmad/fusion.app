"""Notifications: what happened that you'd want to know - a recording transcribed or failed, new recordings in a
collection, a voice you follow speaking, a transcription run ending, AI work done or failed, a node gone quiet or
back, a remote that can't be reached or is back, space running low, a backup done or failed, duplicates found.

They're kept in the bell (in the app) and, as you set it, shown as pop-ups: in the browser while pytts is open
there, and by the desktop app. What becomes one is yours to set, in notify.json beside the catalogue: each kind off,
in the app, pop-ups or both; collections and watched folders their own way; quiet hours (no pop-ups then); like
ones within a few minutes grouped into one ("12 recordings transcribed in Calls").

Where they come from: a look every 15 seconds at what changed in the catalogue (and Ask's runs) since the last
look, so it doesn't matter which part of pytts wrote it; and an inbox (a table in notifications.db) any part of
pytts can post to: the Rust front door's AI work, backups, duplicates. The server's own AI work is posted directly.
"""

import json
import os
import re
import shutil
import sqlite3
import threading
import time
import unicodedata
from datetime import datetime
from pathlib import Path
from typing import Any, Callable, Dict, Iterable, List, Optional, Sequence, Tuple

FILE = "notifications.db"
SETTINGS = "notify.json"
LEVELS = ("off", "app", "popup", "both")
# kind: what it is (for Settings), what more it says, and its level unless you set one
KINDS: Dict[str, Tuple[str, str, str]] = {
    "transcribed": ("A recording is transcribed", "Grouped by folder.", "app"),
    "failed": ("A recording fails to transcribe", "Why, and the way to retry it.", "both"),
    "run_done": ("A transcription run ends", "How many were transcribed, failed or left.", "off"),
    "collection_new": ("New recordings in a collection", "Brought in by its rules, not ones you add yourself.",
                       "app"),
    "voice": ("A voice you follow speaks", "In a newly transcribed recording: choose the voices.", "app"),
    "ai_done": ("AI work is done", "Summaries, workflows, fixes, graph work and Ask's research.", "app"),
    "ai_failed": ("AI work fails", "With why.", "both"),
    "node": ("A node goes quiet or comes back", "After five minutes without an answer.", "app"),
    "remote": ("A remote can't be reached, or is back", "A watched folder on a remote (rclone), after ten minutes.",
               "app"),
    "low_disk": ("Space runs low", "Where the catalogue and cache are, and on each watched folder's disk.", "both"),
    "backup_done": ("A backup is made", "", "off"),
    "backup_failed": ("A backup fails", "With why.", "both"),
    "duplicates": ("Duplicates are found", "Recordings that are the same, or transcripts alike.", "app"),
}
# the kinds a watched folder can set its own way, and a collection
FOLDER_KINDS = ("transcribed", "failed", "voice")
COLLECTION_KINDS = ("collection_new",)
# the jobs that are AI work
AI_JOBS = {"workflow", "ai_fix", "graph", "profile", "ask", "research"}
DEFAULTS: Dict[str, Any] = {"kinds": {k: v[2] for k, v in KINDS.items()},
                            "quiet": {"on": False, "from": "22:00", "to": "07:00"},
                            "group_minutes": 10, "collections": {}, "folders": {}, "voices": [], "low_disk_gb": 10}
SCHEMA = """
CREATE TABLE IF NOT EXISTS notes (
  id INTEGER PRIMARY KEY, kind TEXT NOT NULL, key TEXT NOT NULL, title TEXT NOT NULL, body TEXT, link TEXT,
  created REAL NOT NULL, updated REAL NOT NULL, count INTEGER NOT NULL DEFAULT 1, read_at REAL,
  listed INTEGER NOT NULL DEFAULT 1, popup INTEGER NOT NULL DEFAULT 0, seq INTEGER NOT NULL DEFAULT 0, data TEXT);
CREATE INDEX IF NOT EXISTS notes_key ON notes(key, updated);
CREATE INDEX IF NOT EXISTS notes_seq ON notes(seq);
CREATE TABLE IF NOT EXISTS inbox (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, data TEXT NOT NULL, at REAL NOT NULL);
CREATE TABLE IF NOT EXISTS state (k TEXT PRIMARY KEY, v TEXT);
"""
KEEP = 1000          # notifications kept (the oldest read ones go first)
NODE_QUIET = 300     # a node offline this long is told
REMOTE_QUIET = 600   # a remote failing this long is told
DESKTOP_FRESH = 20   # the desktop app took pop-ups this recently: the browser leaves them to it


def channel(name: str) -> str:
    """A collection's name as a channel: lower case, words joined by hyphens (as the side bar shows it)."""
    s = unicodedata.normalize("NFKC", name or "").lower().strip()
    s = re.sub(r"[\s_/]+", "-", s)
    s = "".join(ch for ch in s if ch == "-" or unicodedata.category(ch)[0] in "LN")
    s = re.sub(r"-{2,}", "-", s).strip("-")
    return s or "collection"


def stem(name: str) -> str:
    return os.path.splitext(name or "")[0] or (name or "")


def plural(n: int, word: str) -> str:
    return f"{n} {word}" if n == 1 else f"{n} {word}s"


def names_text(names: Sequence[str], count: int) -> str:
    shown = [n for n in names if n][:3]
    more = count - len(shown)
    if not shown:
        return ""
    if more > 0:
        return ", ".join(shown) + f" and {more} more"
    return shown[0] if len(shown) == 1 else ", ".join(shown[:-1]) + " and " + shown[-1]


# --------------------------------------------------------------------------- settings
def clean(raw: Any) -> Dict[str, Any]:
    """Settings as given, made safe: unknown kinds and levels dropped, times checked, numbers bounded."""
    out = json.loads(json.dumps(DEFAULTS))
    if not isinstance(raw, dict):
        return out
    for k, v in (raw.get("kinds") or {}).items() if isinstance(raw.get("kinds"), dict) else ():
        if k in KINDS and v in LEVELS:
            out["kinds"][k] = v
    q = raw.get("quiet")
    if isinstance(q, dict):
        out["quiet"]["on"] = bool(q.get("on"))
        for end in ("from", "to"):
            v = str(q.get(end) or "")
            if re.fullmatch(r"([01]?\d|2[0-3]):[0-5]\d", v):
                h, m = v.split(":")
                out["quiet"][end] = f"{int(h):02d}:{m}"
    try:
        out["group_minutes"] = max(0, min(240, int(raw.get("group_minutes", out["group_minutes"]))))
    except (TypeError, ValueError):
        pass
    try:
        out["low_disk_gb"] = max(0.0, min(100000.0, float(raw.get("low_disk_gb", out["low_disk_gb"]))))
        if out["low_disk_gb"] == int(out["low_disk_gb"]):
            out["low_disk_gb"] = int(out["low_disk_gb"])
    except (TypeError, ValueError):
        pass
    for scope in ("collections", "folders"):
        given = raw.get(scope)
        if isinstance(given, dict):
            out[scope] = {str(k): v for k, v in given.items() if v in LEVELS and str(k).strip()}
    voices = raw.get("voices")
    if isinstance(voices, list):
        out["voices"] = sorted({str(v).strip() for v in voices if str(v).strip()})[:200]
    return out


def settings_path(home: Path) -> Path:
    return Path(home) / SETTINGS


def load_settings(home: Path) -> Dict[str, Any]:
    try:
        return clean(json.loads(settings_path(home).read_text()))
    except (OSError, ValueError):
        return clean({})


def save_settings(home: Path, raw: Any) -> Dict[str, Any]:
    data = clean(raw)
    p = settings_path(home)
    p.parent.mkdir(parents=True, exist_ok=True)
    tmp = p.with_suffix(".tmp")
    tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False))
    os.replace(tmp, p)
    return data


def quiet_now(settings: Dict[str, Any], when: Optional[datetime] = None) -> bool:
    q = settings.get("quiet") or {}
    if not q.get("on"):
        return False
    t = (when or datetime.now()).strftime("%H:%M")
    start, end = q.get("from", "22:00"), q.get("to", "07:00")
    if start == end:
        return True
    return start <= t < end if start < end else (t >= start or t < end)


def folder_of(settings: Dict[str, Any], *places: Optional[str]) -> Optional[str]:
    """The watched folder (with its own setting) a recording is in: the longest that holds one of its places."""
    best = None
    for folder in settings.get("folders") or {}:
        f = folder.rstrip("/")
        for place in places:
            if place and (place == f or place.startswith(f + "/") or (f.endswith(":") and place.startswith(f))):
                if best is None or len(f) > len(best.rstrip("/")):
                    best = folder
    return best


def level_of(settings: Dict[str, Any], kind: str, collection: Optional[int] = None,
             places: Sequence[Optional[str]] = ()) -> str:
    level = (settings.get("kinds") or {}).get(kind) or KINDS[kind][2]
    if collection is not None and kind in COLLECTION_KINDS:
        own = (settings.get("collections") or {}).get(str(collection))
        if own in LEVELS:
            level = own
    if places and kind in FOLDER_KINDS:
        folder = folder_of(settings, *places)
        if folder is not None:
            level = settings["folders"][folder]
    return level


# --------------------------------------------------------------------------- the inbox (any process)
def post(home: Path, kind: str, data: Dict[str, Any]) -> None:
    """Something happened that may be worth a notification: left in the inbox for the server's next look."""
    try:
        con = sqlite3.connect(str(Path(home) / FILE), timeout=5)
        try:
            con.executescript(SCHEMA)
            con.execute("INSERT INTO inbox(kind, data, at) VALUES (?, ?, ?)",
                        (kind, json.dumps(data, ensure_ascii=False, default=str), time.time()))
            con.commit()
        finally:
            con.close()
    except sqlite3.Error:
        pass  # a notification isn't worth failing the work for


# --------------------------------------------------------------------------- the server's part
class Notifier:
    def __init__(self, home: Path, publish: Callable[[Dict[str, Any]], None] = lambda ev: None):
        self.home = Path(home)
        self.home.mkdir(parents=True, exist_ok=True)
        self.publish = publish
        self.lock = threading.Lock()
        self.con = sqlite3.connect(str(self.home / FILE), timeout=10, check_same_thread=False)
        self.con.row_factory = sqlite3.Row
        try:
            self.con.execute("PRAGMA journal_mode=WAL")
        except sqlite3.Error:
            pass
        self.con.executescript(SCHEMA)
        self.con.commit()
        self.desktop_at = 0.0
        self._settings: Tuple[float, Dict[str, Any]] = (-1.0, clean({}))

    def close(self) -> None:
        with self.lock:
            self.con.close()

    # ------------------------------------------------------------------ settings and state
    def settings(self) -> Dict[str, Any]:
        try:
            stamp = settings_path(self.home).stat().st_mtime
        except OSError:
            stamp = 0.0
        if stamp != self._settings[0]:
            self._settings = (stamp, load_settings(self.home))
        return self._settings[1]

    def save(self, raw: Any) -> Dict[str, Any]:
        data = save_settings(self.home, raw)
        self._settings = (-1.0, data)
        return data

    def state(self, k: str, default: Any = None) -> Any:
        with self.lock:
            row = self.con.execute("SELECT v FROM state WHERE k = ?", (k,)).fetchone()
        if row is None:
            return default
        try:
            return json.loads(row[0])
        except ValueError:
            return default

    def set_state(self, k: str, v: Any) -> None:
        with self.lock:
            self.con.execute("INSERT INTO state(k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                             (k, json.dumps(v, ensure_ascii=False)))
            self.con.commit()

    def _next_seq(self) -> int:
        row = self.con.execute("SELECT v FROM state WHERE k = 'seq'").fetchone()
        seq = (int(json.loads(row[0])) if row else 0) + 1
        self.con.execute("INSERT INTO state(k, v) VALUES ('seq', ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
                         (str(seq),))
        return seq

    @property
    def desktop(self) -> bool:
        """The desktop app is taking pop-ups (it asked lately)."""
        return time.time() - self.desktop_at < DESKTOP_FRESH

    # ------------------------------------------------------------------ making them
    def add(self, kind: str, key: str, render: Callable[[int, Dict[str, Any]], Tuple[str, str, Optional[str]]],
            data: Optional[Dict[str, Any]] = None, n: int = 1, collection: Optional[int] = None,
            places: Sequence[Optional[str]] = (), level: Optional[str] = None, at: Optional[float] = None,
            loud: bool = False) -> Optional[Dict[str, Any]]:
        """One more of something: a new notification, or added to the like one of the last few minutes. `render`
        gives the title, body and link for a count and the data (its `names` grow as like ones are added)."""
        settings = self.settings()
        level = level or level_of(settings, kind, collection, places)
        if level == "off":
            return None
        now = at or time.time()
        data = dict(data or {})
        listed = level in ("app", "both")
        popup = level in ("popup", "both") and (loud or not quiet_now(settings))
        window = float(settings.get("group_minutes") or 0) * 60
        with self.lock:
            row = None
            if window > 0:
                row = self.con.execute(
                    "SELECT * FROM notes WHERE key = ? AND updated > ? AND (read_at IS NULL OR listed = 0) AND listed = ? "
                    "ORDER BY id DESC LIMIT 1", (key, now - window, int(listed))).fetchone()
            if row is not None:
                old = json.loads(row["data"] or "{}")
                names = (old.get("names") or []) + [x for x in data.get("names") or [] if x not in (old.get("names") or [])]
                merged = {**old, **data, "names": names[:50]}
                count = int(row["count"]) + n
                title, body, link = render(count, merged)
                self.con.execute("UPDATE notes SET title = ?, body = ?, link = ?, updated = ?, count = ?, data = ? "
                                 "WHERE id = ?", (title, body, link, now, count, json.dumps(merged, ensure_ascii=False),
                                                 row["id"]))
                self.con.commit()
                nid, fresh = row["id"], False
            else:
                title, body, link = render(n, data)
                seq = self._next_seq() if popup else 0
                cur = self.con.execute(
                    "INSERT INTO notes(kind, key, title, body, link, created, updated, count, read_at, listed, popup, "
                    "seq, data) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    (kind, key, title, body, link, now, now, n, None if listed else now, int(listed), int(popup),
                     seq, json.dumps(data, ensure_ascii=False)))
                self.con.commit()
                nid, fresh = cur.lastrowid, True
                self._trim()
            note = self._view(self.con.execute("SELECT * FROM notes WHERE id = ?", (nid,)).fetchone())
        self.publish({"type": "notify", "note": note, "popup": bool(fresh and popup), "desktop": self.desktop,
                      "unread": self.unread()})
        return note

    def _trim(self) -> None:
        n = self.con.execute("SELECT COUNT(*) FROM notes").fetchone()[0]
        if n > KEEP:
            self.con.execute("DELETE FROM notes WHERE id IN (SELECT id FROM notes ORDER BY read_at IS NULL, id "
                             "LIMIT ?)", (n - KEEP,))
            self.con.commit()

    @staticmethod
    def _view(r: sqlite3.Row) -> Dict[str, Any]:
        return {"id": r["id"], "kind": r["kind"], "title": r["title"], "body": r["body"] or "", "link": r["link"],
                "created": r["created"], "updated": r["updated"], "count": r["count"], "read": r["read_at"] is not None,
                "listed": bool(r["listed"]), "popup": bool(r["popup"]), "seq": r["seq"]}

    # ------------------------------------------------------------------ reading them
    def unread(self) -> int:
        with self.lock:
            return self.con.execute("SELECT COUNT(*) FROM notes WHERE listed = 1 AND read_at IS NULL").fetchone()[0]

    def listing(self, limit: int = 50, before: Optional[int] = None, unread_only: bool = False) -> Dict[str, Any]:
        conds, args = ["listed = 1"], []
        if before:
            conds.append("id < ?")
            args.append(int(before))
        if unread_only:
            conds.append("read_at IS NULL")
        with self.lock:
            rows = self.con.execute(f"SELECT * FROM notes WHERE {' AND '.join(conds)} ORDER BY updated DESC, id DESC "
                                    "LIMIT ?", args + [max(1, min(200, int(limit)))]).fetchall()
        return {"items": [self._view(r) for r in rows], "unread": self.unread(), "desktop": self.desktop,
                "quiet": quiet_now(self.settings())}

    def mark_read(self, ids: Iterable[int] = (), everything: bool = False) -> int:
        now = time.time()
        with self.lock:
            if everything:
                cur = self.con.execute("UPDATE notes SET read_at = ? WHERE read_at IS NULL", (now,))
            else:
                ids = [int(i) for i in ids]
                if not ids:
                    return 0
                cur = self.con.execute(f"UPDATE notes SET read_at = ? WHERE read_at IS NULL AND id IN "
                                       f"({', '.join('?' * len(ids))})", [now] + ids)
            self.con.commit()
            changed = cur.rowcount
        self.publish({"type": "notify", "read": True, "unread": self.unread()})
        return changed

    def dismiss(self, ids: Iterable[int] = (), read: bool = False) -> int:
        """Gone from the bell: these, or every one already read."""
        with self.lock:
            if read:
                cur = self.con.execute("DELETE FROM notes WHERE read_at IS NOT NULL AND listed = 1")
            else:
                ids = [int(i) for i in ids]
                if not ids:
                    return 0
                cur = self.con.execute(f"DELETE FROM notes WHERE id IN ({', '.join('?' * len(ids))})", ids)
            self.con.commit()
            gone = cur.rowcount
        self.publish({"type": "notify", "read": True, "unread": self.unread()})
        return gone

    def popups(self, after: int, desktop: bool = False) -> Dict[str, Any]:
        """Pop-ups since `after` (a seq), for the desktop app (which then takes them) or a browser."""
        if desktop:
            self.desktop_at = time.time()
        with self.lock:
            rows = self.con.execute("SELECT * FROM notes WHERE popup = 1 AND seq > ? ORDER BY seq LIMIT 20",
                                    (int(after),)).fetchall()
            top = self.con.execute("SELECT v FROM state WHERE k = 'seq'").fetchone()
        return {"items": [self._view(r) for r in rows], "seq": int(json.loads(top[0])) if top else 0}

    # ------------------------------------------------------------------ the kinds
    def job(self, kind: str, title: str, status: str, error: str = "", link: Optional[str] = None) -> None:
        """AI work ended (a job of the server's, or posted by the front door)."""
        if kind not in AI_JOBS or status not in ("done", "failed"):
            return
        what = "ai_done" if status == "done" else "ai_failed"

        def render(n, d):
            if what == "ai_done":
                return ((f"{d['title']}: done" if n == 1 else f"{n} pieces of AI work done"),
                        "" if n == 1 else names_text(d.get("names") or [], n), d.get("link") if n == 1 else None)
            return ((f"{d['title']}: failed" if n == 1 else f"{n} pieces of AI work failed"),
                    d.get("error", "") if n == 1 else names_text(d.get("names") or [], n), d.get("link") if n == 1 else None)
        self.add(what, what, render, {"title": title or kind, "error": (error or "")[:400], "link": link,
                                      "names": [title or kind]})

    def from_inbox(self) -> int:
        with self.lock:
            rows = self.con.execute("SELECT id, kind, data, at FROM inbox ORDER BY id LIMIT 500").fetchall()
            if rows:
                self.con.execute(f"DELETE FROM inbox WHERE id IN ({', '.join('?' * len(rows))})", [r[0] for r in rows])
                self.con.commit()
        for _id, kind, raw, at in rows:
            try:
                d = json.loads(raw)
            except ValueError:
                continue
            if kind == "job":
                self.job(str(d.get("kind") or ""), str(d.get("title") or ""), str(d.get("status") or ""),
                         str(d.get("error") or ""), d.get("link"))
            elif kind in KINDS:
                title, body, link = str(d.get("title") or KINDS[kind][0]), str(d.get("body") or ""), d.get("link")
                self.add(kind, str(d.get("key") or kind),
                         lambda n, dd, t=title, b=body, lk=link: (t if n == 1 else f"{t} (and {n - 1} more)", b, lk),
                         {"names": [title]}, collection=d.get("collection"), at=at)
        return len(rows)

    # ------------------------------------------------------------------ looking at what changed
    async def look(self, store, cfg=None) -> None:
        """Turn what changed since the last look into notifications (each source on its own: one failing doesn't
        stop the others)."""
        from . import logs as L
        now = time.time()
        for name, step in (("inbox", lambda: self._inbox_step()), ("results", lambda: self._results(store, now)),
                           ("runs", lambda: self._runs(store, now)), ("collections", lambda: self._members(store, now)),
                           ("nodes", lambda: self._nodes(store, now)), ("remotes", lambda: self._remotes(store, now)),
                           ("disk", lambda: self._disk(store, cfg, now)), ("ask", lambda: self._ask(now))):
            try:
                await step()
            except Exception as e:  # noqa: BLE001  (a look that fails is tried again next time)
                L.log.debug("notifications: %s: %s", name, e)

    async def _inbox_step(self) -> None:
        self.from_inbox()

    def _cursor(self, k: str, now: float) -> float:
        v = self.state(k)
        if v is None:  # the first look: only what comes from now on
            self.set_state(k, now)
            return now
        return float(v)

    async def _results(self, store, now: float) -> None:
        since = self._cursor("results_t", now)
        rows = await store._all(
            "SELECT r.media_id, r.kind, r.status, r.updated, r.run_id, m.name, m.title, m.dir, m.path, m.remote, "
            "ru.started AS run_started, ru.finished AS run_finished FROM results r JOIN media m ON m.id = r.media_id "
            "LEFT JOIN runs ru ON ru.id = r.run_id WHERE r.updated > ? ORDER BY r.updated LIMIT 1000", (since,))
        if not rows:
            return
        settings = self.settings()
        done: List[Dict[str, Any]] = []
        for r in rows:
            if r["kind"] not in ("ok", "failed"):
                continue
            # a transcription, not a later change to it (an edit, a translation): written while its run went on
            if r["run_started"] is not None and not (r["run_started"] - 5 <= r["updated"] <= (
                    r["run_finished"] if r["run_finished"] is not None else now) + 120):
                continue
            name = r["title"] or stem(r["name"])
            places = (r["path"], r["remote"])
            folder = r["dir"] or ""
            where = os.path.basename(folder.rstrip("/")) or folder
            if r["kind"] == "ok":
                done.append(r)

                def render(n, d, mid=r["media_id"]):
                    if n == 1:
                        return f"{d['names'][0]} is transcribed", d.get("folder", ""), f"/file/{mid}"
                    return (f"{n} recordings transcribed in {d.get('where') or 'a folder'}",
                            names_text(d.get("names") or [], n), "/search?" + _qs({"f.folder": d.get("folder", ""),
                                                                                   "sort": "updated"}))
                self.add("transcribed", f"transcribed:{folder}", render,
                         {"names": [name], "folder": folder, "where": where}, places=places, at=r["updated"])
            else:
                def render(n, d, mid=r["media_id"]):
                    if n == 1:
                        return f"{d['names'][0]} failed to transcribe", d.get("why", ""), f"/file/{mid}"
                    return (f"{n} recordings failed in {d.get('where') or 'a folder'}",
                            names_text(d.get("names") or [], n), "/watch")
                self.add("failed", f"failed:{folder}", render,
                         {"names": [name], "folder": folder, "where": where, "why": (r["status"] or "")[:300]},
                         places=places, at=r["updated"])
        self.set_state("results_t", max(r["updated"] for r in rows))
        followed = set(settings.get("voices") or [])
        if followed and done:
            ids = [r["media_id"] for r in done]
            heard = await store._all(
                f"SELECT DISTINCT sp.media_id, v.name FROM speakers sp JOIN voices v ON v.id = sp.voice_id "
                f"WHERE sp.media_id IN ({', '.join('?' * len(ids))})", ids)
            by_id = {r["media_id"]: r for r in done}
            for h in heard:
                if h["name"] not in followed:
                    continue
                r = by_id[h["media_id"]]

                def render(n, d, mid=r["media_id"], voice=h["name"]):
                    if n == 1:
                        return f"{voice} speaks in {d['names'][0]}", "", f"/file/{mid}"
                    return (f"{voice} speaks in {n} new recordings", names_text(d.get("names") or [], n),
                            "/search?" + _qs({"f.voice": voice, "sort": "updated"}))
                self.add("voice", f"voice:{h['name']}", render, {"names": [r["title"] or stem(r["name"])]},
                         places=(r["path"], r["remote"]), at=r["updated"])

    async def _runs(self, store, now: float) -> None:
        since = self._cursor("runs_t", now)
        rows = await store._all("SELECT id, started, finished, summary FROM runs WHERE finished > ? ORDER BY finished "
                                "LIMIT 50", (since,))
        for r in rows:
            try:
                s = json.loads(r["summary"] or "{}")
            except ValueError:
                s = {}
            if not s.get("files"):
                continue
            parts = [f"{s.get('ok', 0)} transcribed"]
            for k, label in (("failed", "failed"), ("no speech", "no speech"), ("voices", "voices only"),
                             ("not_run", "not got to")):
                if s.get(k):
                    parts.append(f"{s[k]} {label}")
            mins = round((s.get("seconds") or 0) / 60)
            body = ", ".join(parts) + (f" in {mins} min" if mins else "")
            self.add("run_done", f"run:{r['id']}", lambda n, d, b=body: ("A transcription run ended", b, "/"),
                     {}, at=r["finished"])
        if rows:
            self.set_state("runs_t", max(r["finished"] for r in rows))

    async def _members(self, store, now: float) -> None:
        since = self._cursor("members_t", now)
        rows = await store._all(
            "SELECT cm.collection_id, cm.media_id, cm.at, c.name AS cname, c.created AS ccreated, c.updated AS cupdated, "
            "m.name, m.title FROM collection_members cm JOIN collections c ON c.id = cm.collection_id "
            "JOIN media m ON m.id = cm.media_id WHERE cm.at > ? AND NOT EXISTS (SELECT 1 FROM collection_items i WHERE "
            "i.collection_id = cm.collection_id AND i.media_id = cm.media_id AND i.how = 'added') "
            "ORDER BY cm.at LIMIT 2000", (since,))
        for r in rows:
            # what it started with, or what a change of its rules brought in at once: you made that happen
            if r["at"] <= (r["ccreated"] or 0) + 10 or abs(r["at"] - (r["cupdated"] or 0)) <= 10:
                continue
            chan = channel(r["cname"])

            def render(n, d, cid=r["collection_id"], mid=r["media_id"], chan=chan):
                if n == 1:
                    return f"{d['names'][0]} is new in #{chan}", "", f"/collections/{cid}"
                return f"{n} new in #{chan}", names_text(d.get("names") or [], n), f"/collections/{cid}"
            self.add("collection_new", f"collection:{r['collection_id']}", render,
                     {"names": [r["title"] or stem(r["name"])]}, collection=r["collection_id"], at=r["at"])
        if rows:
            self.set_state("members_t", max(r["at"] for r in rows))

    async def _nodes(self, store, now: float) -> None:
        try:
            rows = await store._all("SELECT id, name, status, last_seen, error FROM peers")
        except Exception:  # no peers table: no nodes
            return
        told = self.state("nodes") or {}
        first = not told
        for r in rows:
            pid, name = r["id"], r["name"] or r["id"][:8]
            was = (told.get(pid) or {}).get("told")
            quiet = r["status"] == "offline" and now - (r["last_seen"] or 0) > NODE_QUIET
            if first or was is None:
                told[pid] = {"told": "offline" if quiet else "online"}
                continue
            if quiet and was != "offline":
                told[pid] = {"told": "offline"}
                seen = datetime.fromtimestamp(r["last_seen"]).strftime("%H:%M") if r["last_seen"] else "a while"
                self.add("node", f"node:{pid}:offline",
                         lambda n, d, name=name, seen=seen, err=r["error"]: (
                             f"{name} has gone quiet", f"No answer since {seen}" + (f": {err}" if err else ""), "/nodes"),
                         {})
            elif r["status"] == "online" and was == "offline":
                told[pid] = {"told": "online"}
                self.add("node", f"node:{pid}:back", lambda n, d, name=name: (f"{name} is back", "", "/nodes"), {})
        self.set_state("nodes", told)

    async def _remotes(self, store, now: float) -> None:
        rows = await store._all("SELECT path, note FROM watches WHERE enabled = 1")
        told = self.state("remotes") or {}
        for r in rows:
            path = r["path"] or ""
            if path.startswith("/") or ":" not in path:
                continue  # a folder here, not a remote
            failing = (r["note"] or "").startswith("can't be listed")
            t = told.get(path) or {"told": "ok", "since": None}
            if failing:
                t["since"] = t.get("since") or now
                if t["told"] != "failing" and now - t["since"] >= REMOTE_QUIET:
                    t["told"] = "failing"
                    why = (r["note"] or "")[len("can't be listed: "):]
                    self.add("remote", f"remote:{path}:failing",
                             lambda n, d, p=path, why=why: (f"{p} can't be reached", why, "/watch"), {})
            else:
                if t["told"] == "failing":
                    self.add("remote", f"remote:{path}:back",
                             lambda n, d, p=path: (f"{p} can be reached again", "", "/watch"), {})
                t = {"told": "ok", "since": None}
            told[path] = t
        self.set_state("remotes", told)

    async def _disk(self, store, cfg, now: float) -> None:
        last = float(self.state("disk_t") or 0)
        if now - last < 600:  # every ten minutes is plenty
            return
        self.set_state("disk_t", now)
        limit = float(self.settings().get("low_disk_gb") or 0) * 1e9
        if limit <= 0:
            return
        places: List[Tuple[str, str]] = [("the catalogue", str(self.home))]
        db = getattr(cfg, "db", None)
        if db:
            places.append(("the catalogue", str(Path(db).expanduser().parent)))
        for r in await store._all("SELECT path FROM watches WHERE enabled = 1"):
            if (r["path"] or "").startswith("/"):
                places.append((os.path.basename(r["path"].rstrip("/")) or r["path"], r["path"]))
        told = self.state("disks") or {}
        seen = set()
        for label, path in places:
            try:
                dev = str(os.stat(path).st_dev)
                usage = shutil.disk_usage(path)
            except OSError:
                continue
            if dev in seen:
                continue
            seen.add(dev)
            low = usage.free < limit
            if low and not told.get(dev):
                told[dev] = True
                free = f"{usage.free / 1e9:.1f} GB"
                self.add("low_disk", f"disk:{dev}",
                         lambda n, d, label=label, free=free, path=path: (
                             f"Space is low where {label} is: {free} left", path, "/system"), {})
            elif not low and told.get(dev) and usage.free > limit * 1.2:
                told[dev] = False
        self.set_state("disks", told)

    async def _ask(self, now: float) -> None:
        db = self.home / "ask.db"
        if not db.is_file():
            return
        since = self._cursor("ask_t", now)
        con = sqlite3.connect(f"file:{db}?mode=ro", uri=True, timeout=2)
        try:
            con.row_factory = sqlite3.Row
            rows = con.execute("SELECT id, question, status, finished, error FROM runs WHERE finished > ? "
                               "ORDER BY finished LIMIT 50", (since,)).fetchall()
        finally:
            con.close()
        for r in rows:
            status = "done" if r["status"] == "done" else "failed" if r["status"] == "failed" else ""
            if status:
                q = (r["question"] or "").strip()
                self.job("research", f"Ask: {q[:80]}" + ("…" if len(q) > 80 else ""), status, r["error"] or "",
                         "/ask")
        if rows:
            self.set_state("ask_t", max(r["finished"] for r in rows))

    def test(self) -> Optional[Dict[str, Any]]:
        """A notification to see that they work (as a pop-up too, quiet hours or not)."""
        return self.add("ai_done", f"test:{time.time()}", lambda n, d: (
            "Notifications work", "This is how pytts tells you things.", "/settings/notifications"), {},
            level="both", loud=True)


def _qs(params: Dict[str, Any]) -> str:
    from urllib.parse import urlencode
    return urlencode({k: v for k, v in params.items() if v not in (None, "")})
