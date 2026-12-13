"""Writes rust/http-inputs.jsonl: the requests `rust-anything app record --http` sends to the original API.

    python3.11 rust/tools/http_inputs.py

The requests run in name order against one fresh copy of rust/fixture (make_fixture.py), so every name
starts with its number: first what reads, then what changes things (each change followed by the reads that
show it), then the error paths. Every route of
the API's router is covered by a request or listed in SKIP with the reason; the script says which routes
are neither, so a new route can't go unrecorded.
"""

import json
import os
import sys
from pathlib import Path
from typing import Any, Dict, List, Optional
from urllib.parse import quote

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "rust" / "http-inputs.jsonl"
TOKEN = "tok"
READ = {"Authorization": f"Bearer {TOKEN}"}
WRITE = {**READ, "X-Pytts": "1", "Content-Type": "application/json"}

# Routes with no recorded request, and why. They are covered by unit-level recordings instead.
SKIP = {
    "GET /api/events": "a server-sent event stream that never ends",
    "GET /api/jobs/{id}/events": "a server-sent event stream that follows a job",
    "GET /api/logs/bundle": "a zip of the logs: timestamps and process ids in every line",
    "GET /api/logs/{name}": "a log file: timestamps and process ids in every line",
    "GET /api/logs/{name}/download": "a log file: timestamps and process ids in every line",
    "GET /api/logs/runs/{name}": "a run's log: there are no runs in the fixture's logs folder",
    "GET /api/logs/runs/{name}/download": "a run's log: there are no runs in the fixture's logs folder",
    "POST /api/nodes/install": "downloads and installs pytts on another machine",
    "POST /api/repair/tools/install": "downloads tools",
    "POST /api/storage/rclone/install": "downloads rclone",
    "POST /api/sonic/{action}": "installs or starts Sonic (the fixture searches with SQLite)",
    "POST /api/tools/find": "searches the machine for ffmpeg and whisper.cpp",
    "POST /api/system/{worker}/{action}": "stops and starts the API's own workers",
    "POST /api/forget": "deletes recordings and their files",
    "POST /api/reprocess": "starts transcription work in the background",
    "POST /api/catalogue/repair": "rewrites the catalogue in the background",
    "POST /api/graph/build": "builds the graph in the background",
    "POST /api/graph/claims/extract": "asks the AI in the background",
    "POST /api/graph/refine": "asks the AI in the background",
    "POST /api/graph/ask": "asks the AI (none is set up: covered by /api/ai/ask)",
    "POST /api/graph/entities/{id}/profile": "asks the AI in the background",
    "POST /api/graph/groups/{id}/summary": "asks the AI in the background",
    "POST /api/people/{name}/profile": "asks the AI in the background",
    "POST /api/files/{id}/ai-fix": "asks the AI in the background",
    "POST /api/files/{id}/retranscribe": "starts transcription work in the background",
    "GET /api/files/{id}/fs": "the file's inode, device and times: new for every copy (rust/tools/fsmeta_parity.py)",
    "POST /api/files/{id}/fs": "the file's inode, device and times: new for every copy (rust/tools/fsmeta_parity.py)",
    # (PUT /api/files/{id}/class is recorded; moving a song skipped as music back transcribes it: a job)
    "POST /api/files/{id}/repair": "starts repair work in the background",
    "POST /api/files/{id}/listen": "plays audio through the machine's speakers",
    "POST /api/collections/{id}/rag/build": "embeds the collection in the background (downloads a model)",
    "POST /api/collections/{id}/rag/search": "needs the collection's embeddings (downloads a model)",
    "POST /api/export": "writes an export in the background",
    "GET /api/exports/{name}": "an export made in the background",
    "POST /api/storage/upload": "uploads to a remote",
    "POST /api/storage/copy": "copies to a remote in the background",
    "POST /api/storage/copies/run": "copies to the archive store in the background",
    "POST /api/storage/snapshots/now": "snapshots the catalogue to a remote in the background",
    "POST /api/storage/remotes": "creates an rclone remote (rclone config)",
    "PATCH /api/storage/remotes/{name}": "changes an rclone remote",
    "DELETE /api/storage/remotes/{name}": "deletes an rclone remote",
    "POST /api/storage/remotes/{name}/continue": "finishes an rclone sign-in",
    "POST /api/storage/remotes/{name}/share": "shares an rclone remote with the nodes",
    "POST /api/storage/remotes/{name}/test": "tests an rclone remote",
    "POST /api/storage/stores": "creates an archive store on a remote",
    "GET /api/storage/stores/{name}/keys": "an archive store's keys on a remote",
    "POST /api/storage/cache/evict": "evicts the remote cache in the background",
    "POST /api/nodes": "sets up another machine as a node",
    "POST /api/nodes/trust": "trusts another node",
    "POST /api/nodes/sync": "syncs with the nodes",
    "PATCH /api/nodes/{id}": "changes a node (there is none)",
    "DELETE /api/nodes/{id}": "removes a node (there is none)",
    "POST /api/nodes/{id}/sync": "syncs with a node (there is none)",
    "POST /api/nodes/{id}/update": "updates pytts on another machine",
    "POST /api/watch": "adds a watched folder and starts watching",
    "POST /api/watch/add": "adds files to the queue",
    "POST /api/watch/queue": "queues files for transcription",
    "POST /api/watch/scan": "scans the watched folders",
    "POST /api/watch/stop": "stops the watcher's run",
    "POST /api/watch/retry": "queues failed files again",
    "POST /api/watch/{id}/send": "sends a folder's files to a node",
    "PATCH /api/watch/{id}": "changes a watched folder (there is none)",
    "DELETE /api/watch/{id}": "removes a watched folder (there is none)",
    "POST /api/failed/retry": "queues failed files again",
    "POST /api/voices/regroup": "regroups every voice in the background",
    "POST /api/downloads/save": "the desktop app's downloads (writes to the user's Downloads)",
    "POST /api/downloads/reveal": "the desktop app's downloads (opens a file manager)",
    "POST /api/settings/secret": "writes the AI key to secrets.yml",
    "POST /api/workers": "changes the worker limit the running pipeline follows",
    "POST /api/graph/duplicates/compute": "computes duplicates in the background",
    "POST /api/graph/pairs/find": "finds pairs in the background",
    "POST /api/jobs/{id}/cancel": "a job (none runs in the recording)",
    "POST /api/jobs/{id}/retry": "a job (none runs in the recording)",
    "POST /api/collections/{id}/items": "covered below with the collection's id",
}

cases: List[Dict[str, Any]] = []
names: List[str] = []
covered = set()


def add(name: str, method: str, path: str, route: str, body: Optional[Any] = None,
        headers: Optional[Dict[str, str]] = None) -> None:
    h = dict(headers if headers is not None else (READ if method in ("GET", "HEAD") else WRITE))
    names.append(name)
    case: Dict[str, Any] = {"name": f"{len(names):04d}-{name}", "method": method, "path": path, "headers": h}
    if body is not None:
        case["body"] = body if isinstance(body, str) else json.dumps(body, ensure_ascii=False)
    elif method not in ("GET", "HEAD", "DELETE"):
        case["body"] = "{}"
    cases.append(case)
    covered.add(f"{method} {route}")


def get(name: str, path: str, route: Optional[str] = None, **kw) -> None:
    add(name, "GET", path, route or path.split("?")[0], **kw)


def post(name: str, path: str, body: Any = None, route: Optional[str] = None, **kw) -> None:
    add(name, "POST", path, route or path.split("?")[0], body, **kw)


def patch(name: str, path: str, body: Any, route: str) -> None:
    add(name, "PATCH", path, route, body)


def put(name: str, path: str, body: Any, route: Optional[str] = None) -> None:
    add(name, "PUT", path, route or path.split("?")[0], body)


def delete(name: str, path: str, route: Optional[str] = None) -> None:
    add(name, "DELETE", path, route or path.split("?")[0])


def reads() -> None:
    """Everything that only reads, on the fixture as it was built."""
    for p in ("info", "dashboard", "activity", "ai/models", "ai/status", "ai/workflows", "catalogue/check",
              "chats", "collections", "docs", "failed", "fields", "graph", "graph/bans", "graph/centrality",
              "graph/claims", "graph/context", "graph/dbpedia", "graph/duplicates", "graph/export",
              "graph/frequent", "graph/groups", "graph/groups/membership", "graph/groups/stats",
              "graph/link-evidence", "graph/link-types", "graph/merges", "graph/pairs", "graph/path",
              "graph/reading", "graph/recs", "graph/snapshots", "graph/status", "jobs", "logs", "merges",
              "nodes", "page-blobs", "pause", "repair/tools", "rules/fields", "sample", "settings", "sonic",
              "speakers", "sql/tables", "stopwords", "storage", "storage/copies", "storage/providers",
              "storage/snapshots", "system", "system/performance", "voice-rules", "voices", "watch",
              "watch/filters", "words", "words/trend", "workers"):
        get(p.replace("/", "-"), f"/api/{p}")
    for days in (7, 30, 365):
        get(f"analytics-{days}", f"/api/analytics?days={days}")
    get("failed-limit", "/api/failed?limit=1")
    get("failed-1", "/api/failed/1", "/api/failed/{id}")
    # Search: words, phrases, Roman Urdu spellings, Urdu script, filters, sorts, pages, nothing found.
    for name, q in (("party", "party"), ("lahore", "Lahore"), ("phrase", '"twelve lakh"'),
                    ("prefix", "renov"), ("two-words", "budget kitchen"), ("or", "party OR budget"),
                    ("not", "Lahore -party"), ("urdu", "میں"), ("emoji", "👍"), ("nothing", "zzzqqq"),
                    ("empty", "")):
        get(f"search-{name}", f"/api/search?q={quote(q)}", "/api/search")
    for name, qs in (("sort-date", "q=&sort=date"), ("sort-duration", "q=&sort=duration"),
                     ("page-2", "q=&per_page=2&page=2"), ("speaker", "q=&f.speaker=Ali"),
                     ("lang", "q=&f.language=roman-urdu"), ("kind", "q=&f.kind=ok"),
                     ("year", "q=&f.year=2024")):
        get(f"search-{name}", f"/api/search?{qs}", "/api/search")
    for q in ("sha", "lah", "میں"):
        get(f"suggest-{q}", f"/api/search/suggest?q={quote(q)}", "/api/search/suggest")
    for q in ("Ali", "budget", "Sara"):
        get(f"find-{q}", f"/api/find?q={quote(q)}", "/api/find")
        get(f"refs-{q}", f"/api/refs?q={quote(q)}&kinds=media,voice,collection&limit=6", "/api/refs")
    get("refs-ids", "/api/refs?ids=m1", "/api/refs")
    get("graph-search", "/api/graph/search?q=Ali", "/api/graph/search")
    get("graph-search-limit", "/api/graph/search?q=Sara&limit=5", "/api/graph/search")
    get("graph-in-recording", "/api/graph/in-recording?media_id=1", "/api/graph/in-recording")
    for nid in ("e4", "e7", "v1", "v2", "x9", "1"):
        get(f"graph-node-{nid}", f"/api/graph/node/{nid}", "/api/graph/node/{nid}")
    for gid in (1, 2, 3, 4, 99):
        get(f"graph-group-{gid}", f"/api/graph/groups/{gid}", "/api/graph/groups/{id}")
    get("graph-path-e4-e7", "/api/graph/path?from=e4&to=e7", "/api/graph/path")
    get("graph-path-v1-e11", "/api/graph/path?from=v1&to=e11", "/api/graph/path")
    get("graph-evidence-talk", "/api/graph/link-evidence?source=v1&target=v2&kind=talk", "/api/graph/link-evidence")
    get("graph-evidence-relation", "/api/graph/link-evidence?relation_id=1&kind=relation", "/api/graph/link-evidence")
    get("graph-recs-ids", "/api/graph/recs?ids=4,5", "/api/graph/recs")
    get("graph-reading-5", "/api/graph/reading?limit=5", "/api/graph/reading")
    get("graph-pairs-open", "/api/graph/pairs?state=open&limit=5", "/api/graph/pairs")
    get("graph-export-graphml", "/api/graph/export?format=graphml", "/api/graph/export")
    get("graph-centrality-all", "/api/graph/centrality?scope=all", "/api/graph/centrality")
    # One recording, every view of it; then the others where the view depends on the recording.
    for p in ("", "/activity", "/chapters", "/description", "/garbled", "/highlights", "/history", "/iiif",
              "/lines", "/meta", "/notes", "/similar", "/speakers/matches"):
        get(f"file-1{p.replace('/', '-')}", f"/api/files/1{p}", f"/api/files/{{id}}{p}")
    get("file-1-peaks", "/api/files/1/peaks?n=120", "/api/files/{id}/peaks")
    get("file-1-peaks-cached", "/api/files/1/peaks?n=120&cached=1", "/api/files/{id}/peaks")
    for fmt in ("txt", "srt", "vtt", "dialog", "md", "json", "notes", "iiif"):
        get(f"file-1-export-{fmt}", f"/api/files/1/export?format={fmt}", "/api/files/{id}/export")
    get("file-1-version-1", "/api/files/1/versions/1", "/api/files/{id}/versions/{vid}")
    for i in (2, 3, 4, 5):
        get(f"file-{i}", f"/api/files/{i}", "/api/files/{id}")
        get(f"file-{i}-lines", f"/api/files/{i}/lines", "/api/files/{id}/lines")
    get("file-missing", "/api/files/999", "/api/files/{id}")
    get("file-bad-id", "/api/files/abc", "/api/files/{id}")
    get("iiif-1", "/iiif/1/manifest", "/iiif/{id}/manifest")
    get("media-1-range", "/media/1", "/media/{id}", headers={**READ, "Range": "bytes=0-63"})
    get("media-missing", "/media/999", "/media/{id}")
    get("public-media-1", "/public/media/1", "/public/media/{id}", headers={})
    for v in ("Hina", "Ali", "Sara", "Bilal", "Nobody"):
        get(f"person-{v}", f"/api/people/{quote(v)}", "/api/people/{name}")
        get(f"person-{v}-feed", f"/api/people/{quote(v)}/feed", "/api/people/{name}/feed")
        get(f"person-{v}-sentiment", f"/api/people/{quote(v)}/sentiment", "/api/people/{name}/sentiment")
        get(f"voice-{v}-merges", f"/api/voices/{quote(v)}/merges", "/api/voices/{name}/merges")
    get("speaker-1-similar", "/api/speakers/1/similar", "/api/speakers/{id}/similar")
    get("docs-1", "/api/docs/1", "/api/docs/{id}")
    get("docs-1-download", "/api/docs/1/download", "/api/docs/{id}/download")
    get("chats-missing", "/api/chats/1", "/api/chats/{id}")
    get("jobs-missing", "/api/jobs/1", "/api/jobs/{id}")
    get("pages-search", "/api/pages/search", "/api/pages/{target}")
    get("page-blob-missing", "/api/page-blobs/none", "/api/page-blobs/{key}")
    get("field-values-m1", "/api/field-values?target=m1", "/api/field-values")
    get("storage-browse", "/api/storage/browse", "/api/storage/browse")
    get("storage-remote-missing", "/api/storage/remotes/none", "/api/storage/remotes/{name}")
    get("storage-download-missing", "/api/storage/download?path=none:file.txt", "/api/storage/download")
    get("watch-remote-folder", "/api/watch/remote-folder?path=none:folder", "/api/watch/remote-folder")
    get("collection-missing", "/api/collections/99", "/api/collections/{id}")


def changes() -> None:
    """What changes the catalogue, each change read back."""
    # Collections: by hand, by rule (with an Urdu name), starred, seen, renamed, emptied, deleted.
    post("collection-new", "/api/collections", {"name": "Clients", "description": "Meetings and calls"})
    post("collection-new-rule", "/api/collections", {"name": "لانچ کی تیاری", "description": "", "text": "said contains party"})
    post("collection-new-blank", "/api/collections", {"name": "  ", "description": ""})
    post("collection-items-add", "/api/collections/1/items", {"ids": [1, 4], "action": "add"},
         "/api/collections/{id}/items")
    post("collection-seen", "/api/collections/1/seen", None, "/api/collections/{id}/seen")
    patch("collection-star", "/api/collections/1", {"starred": True}, "/api/collections/{id}")
    patch("collection-rename", "/api/collections/1",
          {"name": "Client talks", "description": "Meetings", "text": None}, "/api/collections/{id}")
    get("collections-after", "/api/collections")
    for p in ("", "/iiif", "/voices", "/rag"):
        get(f"collection-1{p.replace('/', '-')}", f"/api/collections/1{p}", f"/api/collections/{{id}}{p}")
        get(f"collection-2{p.replace('/', '-')}", f"/api/collections/2{p}", f"/api/collections/{{id}}{p}")
    put("collection-voices", "/api/collections/1/voices", {"Ali": "Ali Raza"}, "/api/collections/{id}/voices")
    get("search-collection", "/api/search?q=&collection=1", "/api/search")
    post("collection-items-remove", "/api/collections/1/items", {"ids": [4], "action": "remove"},
         "/api/collections/{id}/items")
    get("collection-1-after", "/api/collections/1", "/api/collections/{id}")
    # Fields: a definition, a value, the definition changed, the value removed.
    post("field-new", "/api/fields", {"scope": "recording", "label": "Place", "type": "text",
                                      "help": "Where it was recorded"})
    get("fields-after", "/api/fields")
    put("field-value-set", "/api/field-values", {"target": "m1", "changes": {"place": "Lahore"}})
    get("field-values-after", "/api/field-values?target=m1", "/api/field-values")
    patch("field-def-edit", "/api/field-defs/1", {"label": "City", "help": ""}, "/api/field-defs/{id}")
    patch("field-edit", "/api/fields/1", {"label": "Town"}, "/api/fields/{id}")
    put("field-value-clear", "/api/field-values", {"target": "m1", "changes": {"place": None}})
    post("rules-preview", "/api/rules/preview", {"text": "party", "limit": 6})
    post("rules-preview-bad", "/api/rules/preview", {"text": "speaker:", "limit": 6})
    # A recording: notes, a highlight, its title, a line, chapters, a version, undo.
    post("note-new", "/api/files/1/notes", {"text": "Ask about the launch party card"}, "/api/files/{id}/notes")
    post("note-on-line", "/api/files/1/notes", {"text": "Lahore trip", "idx": 5}, "/api/files/{id}/notes")
    patch("note-edit", "/api/notes/1", {"text": "Ask Sara about the card"}, "/api/notes/{nid}")
    get("file-1-notes-after", "/api/files/1/notes", "/api/files/{id}/notes")
    post("highlight-new", "/api/files/1/highlights", {"idx0": 2, "off0": 0, "idx1": 2, "off1": 10, "color": "yellow"},
         "/api/files/{id}/highlights")
    patch("highlight-color", "/api/highlights/1", {"color": "green"}, "/api/highlights/{hid}")
    get("file-1-highlights-after", "/api/files/1/highlights", "/api/files/{id}/highlights")
    patch("meta-title", "/api/files/1/meta", {"title": "Launch planning (March)"}, "/api/files/{id}/meta")
    patch("meta-notes", "/api/files/1/meta", {"notes": "The client came"}, "/api/files/{id}/meta")
    patch("description", "/api/files/1/description", {"summary": "Launch plans and the party card"},
          "/api/files/{id}/description")
    patch("segment-edit", "/api/files/1/segments/2", {"text": "aur Sara ko bhi bata dena, card aa gaya hai"},
          "/api/files/{id}/segments/{idx}")
    get("file-1-lines-after", "/api/files/1/lines", "/api/files/{id}/lines")
    post("apply-speaker", "/api/files/1/apply",
         {"changes": [{"idx": 3, "speaker": "Sara"}], "source": "hand", "label": "speaker change"},
         "/api/files/{id}/apply")
    get("file-1-history-after", "/api/files/1/history", "/api/files/{id}/history")
    post("undo", "/api/files/1/undo", None, "/api/files/{id}/undo")
    post("revert-batch", "/api/files/1/changes/1/revert", None, "/api/files/{id}/changes/{batch}/revert")
    put("chapters-set", "/api/files/1/chapters",
        {"items": [{"t": 0, "title": "Launch plans", "text": ""}, {"t": 30, "title": "The launch party", "text": ""}]},
        "/api/files/{id}/chapters")
    get("file-1-chapters-after", "/api/files/1/chapters", "/api/files/{id}/chapters")
    delete("chapters-clear", "/api/files/1/chapters", "/api/files/{id}/chapters")
    post("version-save", "/api/files/1/versions", {"label": "Saved by hand"}, "/api/files/{id}/versions")
    get("file-1-version-1-after", "/api/files/1/versions/1", "/api/files/{id}/versions/{vid}")
    post("version-restore", "/api/files/1/versions/2/restore", None, "/api/files/{id}/versions/{vid}/restore")
    delete("segment-delete", "/api/files/1/segments/0", "/api/files/{id}/segments/{idx}")
    delete("highlight-delete", "/api/highlights/1", "/api/highlights/{hid}")
    delete("note-delete", "/api/notes/2", "/api/notes/{nid}")
    post("meta-many", "/api/meta", {"ids": [2, 3], "changes": {"title": "Budget"}})
    post("selection", "/api/selection", {"ids": [1, 2, 3]})
    post("selection-query", "/api/selection", {"query": {"q": "party"}, "except": [4]})
    # Voices and speakers.
    post("speakers-name", "/api/speakers/name", {"ids": [1], "name": "Ali"})
    post("speakers-unname", "/api/speakers/unname", {"ids": [1]})
    post("voice-rename", "/api/voices/Bilal/rename", {"to": "Bilal Khan"}, "/api/voices/{name}/rename")
    get("voices-after", "/api/voices")
    delete("voice-delete", f"/api/voices/{quote('Bilal Khan')}", "/api/voices/{name}")
    post("merge-undo-missing", "/api/merges/1/undo", {}, "/api/merges/{id}/undo")
    # Lists of words, pages, blobs, activity, the pause, settings, the SQL console, the client log.
    put("stopwords-set", "/api/stopwords", {"leave_out": ["hai", "ka"]})
    get("stopwords-after", "/api/stopwords")
    put("page-put", "/api/pages/m1", {"title": "Notes", "doc": {"blocks": []}}, "/api/pages/{target}")
    get("page-get", "/api/pages/m1", "/api/pages/{target}")
    put("page-blob-put", "/api/page-blobs/k1", "hello blob", "/api/page-blobs/{key}")
    get("page-blob-get", "/api/page-blobs/k1", "/api/page-blobs/{key}")
    get("page-blobs-after", "/api/page-blobs")
    delete("page-blob-delete", "/api/page-blobs/k1", "/api/page-blobs/{key}")
    post("activity-add", "/api/activity", {"action": "view", "media_id": 1, "detail": ""})
    post("activity-add-bad", "/api/activity", {"action": "opened", "media_id": 1, "detail": ""})
    get("activity-after", "/api/activity")
    delete("activity-clear", "/api/activity")
    post("pause-now", "/api/pause", {})
    get("pause-after", "/api/pause")
    post("pause-resume", "/api/pause/resume", {})
    post("settings-nothing", "/api/settings", {})
    post("settings-change", "/api/settings", {"remote_poll_minutes": 7})
    post("settings-bad", "/api/settings", {"remote_poll_minutes": "often"})
    post("settings-unknown", "/api/settings", {"no_such_setting": 1})
    put("log-level", "/api/logs/level", {"level": "info"})
    post("log-client", "/api/logs/client", {"level": "info", "message": "from the recording"})
    post("sql-count", "/api/sql", {"query": "SELECT count(*) AS n FROM media"})
    post("sql-write", "/api/sql", {"query": "DELETE FROM media"})
    post("sql-bad", "/api/sql", {"query": "SELEC nothing"})
    # The graph (empty in the fixture): snapshots, names, link types, bans, and edits of missing things.
    post("graph-snapshot", "/api/graph/snapshots", {"name": "Before"})
    get("graph-snapshots-after", "/api/graph/snapshots")
    post("graph-snapshot-revert", "/api/graph/snapshots/1/revert", {"keep": True}, "/api/graph/snapshots/{id}/revert")
    delete("graph-snapshot-delete", "/api/graph/snapshots/1", "/api/graph/snapshots/{id}")
    put("graph-hidden-names", "/api/graph/hidden-names", {"names": ["Khan sahab"]})
    put("graph-link-type", "/api/graph/link-types", {"type": "works with", "symmetric": True})
    get("graph-link-types-after", "/api/graph/link-types")
    delete("graph-link-type-delete", "/api/graph/link-types?type=works%20with", "/api/graph/link-types")
    delete("graph-bans-delete", "/api/graph/bans?key=x", "/api/graph/bans")
    # (A working request starts a background job the next requests race with: an error path here.)
    post("graph-groups-new", "/api/graph/groups", {"max_size": "lots"})
    patch("graph-entity-notes", "/api/graph/entities/11", {"notes": "the contractor"}, "/api/graph/entities/{id}")
    patch("graph-entity-hide", "/api/graph/entities/11", {"hidden": True}, "/api/graph/entities/{id}")
    patch("graph-entity-show", "/api/graph/entities/11", {"hidden": False}, "/api/graph/entities/{id}")
    patch("graph-entity-rename", "/api/graph/entities/1", {"name": "Tariq (designer)"}, "/api/graph/entities/{id}")
    get("graph-node-e1-after", "/api/graph/node/e1", "/api/graph/node/{nid}")
    post("graph-relation-new", "/api/graph/relations", {"src": 4, "dst": 5, "type": "manager of"})
    get("graph-after-relation", "/api/graph")
    patch("graph-relation-edit", "/api/graph/relations/16", {"type": "mentor of"}, "/api/graph/relations/{id}")
    delete("graph-relation-delete", "/api/graph/relations/16", "/api/graph/relations/{id}")
    post("graph-merge", "/api/graph/merge", {"keep": 14, "ids": [12]})
    get("graph-merges-after", "/api/graph/merges")
    post("graph-merge-undo", "/api/graph/merges/1/undo", None, "/api/graph/merges/{id}/undo")
    delete("graph-entity-delete", "/api/graph/entities/2", "/api/graph/entities/{id}")
    get("graph-bans-after", "/api/graph/bans")
    post("graph-merge-missing", "/api/graph/merge", {"keep": 1, "ids": [2]})
    post("graph-merge-undo-missing", "/api/graph/merges/1/undo", None, "/api/graph/merges/{id}/undo")
    post("graph-link", "/api/graph/link", {"a": 1, "b": 2})
    post("graph-relation-missing", "/api/graph/relations", {"src": 1, "dst": 2, "type": "knows"})
    patch("graph-relation-edit-missing", "/api/graph/relations/1", {"type": "knows"}, "/api/graph/relations/{id}")
    delete("graph-relation-delete-missing", "/api/graph/relations/1", "/api/graph/relations/{id}")
    patch("graph-entity-edit-missing", "/api/graph/entities/1", {"name": "Ali"}, "/api/graph/entities/{id}")
    delete("graph-entity-delete-missing", "/api/graph/entities/1", "/api/graph/entities/{id}")
    patch("graph-claim-edit-missing", "/api/graph/claims/1", {"status": "accepted"}, "/api/graph/claims/{id}")
    delete("graph-claim-delete-missing", "/api/graph/claims/1", "/api/graph/claims/{id}")
    post("graph-duplicates-undo", "/api/graph/duplicates/undo", None)
    post("graph-duplicate-pair", "/api/graph/duplicates/1/2", {"action": "different"}, "/api/graph/duplicates/{a}/{b}")
    post("graph-pair", "/api/graph/pairs/1/2", {"action": "dismiss"}, "/api/graph/pairs/{a}/{b}")
    # (Its answer is a zip whose entries carry the time it was made: the request that works is a unit case.)
    post("graph-export-selection", "/api/graph/export-selection", {"ids": [1, 2]})
    # The AI (none is set up in the fixture): every ask says so.
    post("ai-test", "/api/ai/test", None)
    post("ai-ask", "/api/ai/ask", {"question": "Who is coming to the launch party?"})
    post("ai-chat", "/api/ai/chat", {"file_id": 1, "message": "Summarise it"})
    post("ai-run", "/api/ai/run", {"file_id": 1, "workflow": "summary"})
    post("watch-filter-test", "/api/watch/filters/test", {"path": "/tmp/a.wav"})
    post("storage-mkdir-missing", "/api/storage/mkdir", {"path": "none:folder"})
    post("storage-cache-clear", "/api/storage/cache/clear", None)
    # Last: deleting what was made.
    delete("collection-delete", "/api/collections/2", "/api/collections/{id}")
    delete("field-def-delete", "/api/field-defs/1", "/api/field-defs/{id}")
    delete("field-delete-missing", "/api/fields/1", "/api/fields/{id}")
    delete("docs-delete", "/api/docs/1", "/api/docs/{id}")
    get("collections-end", "/api/collections")
    get("dashboard-end", "/api/dashboard")


def errors() -> None:
    """The guard and the error paths."""
    get("no-token", "/api/info", "/api/info", headers={})
    get("wrong-token", "/api/info", "/api/info", headers={"Authorization": "Bearer nope"})
    get("cookie-token", "/api/info", "/api/info", headers={"Cookie": f"pytts_token={TOKEN}"})
    post("no-x-pytts", "/api/settings", {}, headers={**READ, "Content-Type": "application/json"})
    post("bad-json", "/api/collections", "{not json")
    post("not-an-object", "/api/collections", "[1, 2]")
    post("login-wrong", "/api/login", {"token": "nope"}, headers={"X-Pytts": "1", "Content-Type": "application/json"})
    post("login", "/api/login", {"token": TOKEN}, headers={"X-Pytts": "1", "Content-Type": "application/json"})
    post("logout", "/api/logout", None)
    get("unknown-route", "/api/nothing-here", "/api/nothing-here")
    add("wrong-method", "DELETE", "/api/info", "/api/info")


def later() -> None:
    """Added after the first recordings (rust/MAP.md): they run last."""
    get("sample-voice", "/api/sample?voice=Ali", "/api/sample")
    get("sample-speaker", "/api/sample?speaker=1", "/api/sample")
    post("sql-empty", "/api/sql", {})
    get("file-1-version-2", "/api/files/1/versions/2", "/api/files/{id}/versions/{vid}")
    for v in ("Unknown 1",):
        get(f"person-{v}", f"/api/people/{quote(v)}", "/api/people/{name}")
        get(f"person-{v}-feed", f"/api/people/{quote(v)}/feed", "/api/people/{name}/feed")
        get(f"person-{v}-sentiment", f"/api/people/{quote(v)}/sentiment", "/api/people/{name}/sentiment")
        get(f"voice-{v}-merges", f"/api/voices/{quote(v)}/merges", "/api/voices/{name}/merges")
    post("voice-rename-unknown", f"/api/voices/{quote('Unknown 1')}/rename", {"to": "Bilal"},
         "/api/voices/{name}/rename")
    get("voices-renamed", "/api/voices")
    get("person-bilal-now", "/api/people/Bilal", "/api/people/{name}")
    delete("voice-delete-bilal", "/api/voices/Bilal", "/api/voices/{name}")
    get("voices-end", "/api/voices")


def library() -> None:
    """What a recording is (conversation, mixed, music: music kept out of the rest), its cover and tag changes
    kept in the catalogue (added with them: they run last). #6 is a song the speech check skipped as music
    (its cover in the file), #3 a call found to be speech and music mixed."""
    import base64
    song, cls, cover, tags = 6, "/api/files/{id}/class", "/api/files/{id}/cover", "/api/files/{id}/tags"
    get("music", "/api/music")
    get("music-q", "/api/music?q=Launch", "/api/music")
    get("music-q-none", "/api/music?q=zzz", "/api/music")
    get("music-page-2", "/api/music?page=2&per=1", "/api/music")
    get("classes", "/api/classes")
    get("class-song", f"/api/files/{song}/class", cls)
    get("class-mixed", "/api/files/3/class", cls)
    get("class-plain", "/api/files/1/class", cls)
    get("search-class-mixed", "/api/search?f.class=mixed", "/api/search")
    get("search-class-music", "/api/search?f.class=music", "/api/search")
    get("cover-info-song", f"/api/files/{song}/cover/info", "/api/files/{id}/cover/info")
    get("cover-song", f"/api/files/{song}/cover", cover)
    get("cover-none", "/api/files/1/cover", cover)
    get("tags-song", f"/api/files/{song}/tags", tags)
    get("tags-plain", "/api/files/1/tags", tags)
    put("class-2-music", "/api/files/2/class", {"class": "music"}, cls)
    for name, path in (("music", "/api/music"), ("search", "/api/search"), ("dashboard", "/api/dashboard"),
                       ("speakers", "/api/speakers"), ("voices", "/api/voices"), ("find", "/api/find?q=budget"),
                       ("person", "/api/people/Ali"), ("feed", "/api/people/Ali/feed"), ("words", "/api/words"),
                       ("trend", "/api/words/trend?word=budget"), ("graph-status", "/api/graph/status"),
                       ("similar", "/api/files/5/similar"), ("classes", "/api/classes")):
        get(f"{name}-after-music", path, path.split("?")[0].replace("/Ali", "/{name}").replace("/5/", "/{id}/"))
    put("class-2-mixed", "/api/files/2/class", {"class": "mixed"}, cls)
    get("search-after-mixed", "/api/search")
    put("class-2-auto", "/api/files/2/class", {"class": "auto"}, cls)
    get("class-2-after", "/api/files/2/class", cls)
    png = base64.b64encode(bytes.fromhex("89504e470d0a1a0a0000000d4948445200000001000000010806000000"
                                         "1f15c4890000000d49444154789c63f8cfc0f00f0004850180848a8c21"
                                         "0000000049454e44ae426082")).decode()
    put("cover-upload", "/api/files/1/cover", {"data": f"data:image/png;base64,{png}"}, cover)
    get("cover-uploaded", "/api/files/1/cover", cover)
    get("cover-info-uploaded", "/api/files/1/cover/info", "/api/files/{id}/cover/info")
    delete("cover-remove", "/api/files/1/cover", cover)
    get("cover-info-removed", "/api/files/1/cover/info", "/api/files/{id}/cover/info")
    patch("tags-edit", f"/api/files/{song}/tags", {"set": {"title": "Opening Night (live)", "comment": "from the launch"},
                                                   "remove": ["genre"]}, tags)
    get("music-tags-edited", "/api/music")
    get("music-q-edited", "/api/music?q=live", "/api/music")
    patch("tags-reset-one", f"/api/files/{song}/tags", {"reset": ["title"]}, tags)
    patch("tags-reset-all", f"/api/files/{song}/tags", {"reset": True}, tags)
    # the error paths
    put("class-bad", "/api/files/2/class", {"class": "jazz"}, cls)
    put("class-bad-missing", "/api/files/999/class", {"class": "jazz"}, cls)
    put("class-missing", "/api/files/999/class", {"class": "music"}, cls)
    get("class-missing-get", "/api/files/999/class", cls)
    get("cover-missing", "/api/files/999/cover", cover)
    put("cover-not-picture", "/api/files/1/cover", {"data": base64.b64encode(b"not a picture").decode()}, cover)
    put("cover-bad-base64", "/api/files/1/cover", {"data": "%%%"}, cover)
    put("cover-no-data", "/api/files/1/cover", {}, cover)
    put("cover-not-json", "/api/files/1/cover", "{nope", cover)
    put("cover-list", "/api/files/1/cover", [1], cover)
    patch("tags-bad-name", f"/api/files/{song}/tags", {"set": {"a.b": "x"}}, tags)
    patch("tags-bad-set", f"/api/files/{song}/tags", {"set": ["x"]}, tags)
    patch("tags-bad-reset", f"/api/files/{song}/tags", {"reset": 3}, tags)
    patch("tags-long", f"/api/files/{song}/tags", {"set": {"title": "x" * 4001}}, tags)
    get("music-bad-page", "/api/music?page=x", "/api/music")


def main() -> None:
    reads()
    changes()
    errors()
    later()
    library()
    with OUT.open("w") as f:
        for c in cases:
            f.write(json.dumps(c, ensure_ascii=False) + "\n")
    dupes = sorted({n for n in names if names.count(n) > 1})
    if dupes:
        raise SystemExit(f"duplicate case names: {dupes}")
    # Every route of the router: recorded, or skipped with a reason.
    os.environ.setdefault("PYTTS_HOME", str(REPO / "rust" / "fixture" / "home"))
    sys.path.insert(0, str(REPO))
    import pytts.settings as S
    cfg, _ = S.load({"graph_auto": False, "graph_dbpedia": "off"}, None)
    from pytts.web.server import Server
    routes = sorted({f"{r.method} {r.resource.canonical}" for r in Server(cfg, access_token=TOKEN).app.router.routes()
                     if r.method != "HEAD"})
    missing = [r for r in routes if r not in covered and r not in SKIP]
    stale = sorted(k for k in SKIP if k not in routes)
    print(f"{len(cases)} requests -> {OUT.relative_to(REPO)}; {len(routes)} routes: "
          f"{len([r for r in routes if r in covered])} recorded, {len([r for r in routes if r in SKIP and r not in covered])} "
          f"skipped, {len(missing)} neither")
    for r in missing:
        print("  not covered:", r)
    for r in stale:
        print("  skip entry for a route that doesn't exist:", r)


if __name__ == "__main__":
    main()
