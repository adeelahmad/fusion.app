"""The API for what you add to recordings: metadata and fields (one recording or many at once), notes, and
what's read out of the lines (sentiment, SenseVoice emotions and sounds, mentions); and IIIF manifests."""

import json
from typing import Any, Dict

from aiohttp import web

from .. import iiif as I
from .. import lines as L
from .. import metadata as MD


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


class MetaAPI:
    def __init__(self, server):
        self.s = server

    @property
    def store(self):
        return self.s.store

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/fields", self.fields), ("POST", "/api/fields", self.add_field),
                ("PATCH", "/api/fields/{id}", self.edit_field), ("DELETE", "/api/fields/{id}", self.delete_field),
                ("PATCH", "/api/field-defs/{id}", self.edit_def), ("DELETE", "/api/field-defs/{id}", self.delete_def),
                ("GET", "/api/field-values", self.field_values), ("PUT", "/api/field-values", self.set_field_values),
                ("GET", "/api/refs", self.refs),
                ("GET", "/api/files/{id}/fs", self.file_fs), ("POST", "/api/files/{id}/fs", self.capture_fs),
                ("GET", "/api/pages/{target}", self.page), ("PUT", "/api/pages/{target}", self.save_page),
                ("GET", "/api/page-blobs", self.blob_keys), ("GET", "/api/page-blobs/{key}", self.blob),
                ("PUT", "/api/page-blobs/{key}", self.put_blob), ("DELETE", "/api/page-blobs/{key}", self.delete_blob),
                ("GET", "/api/files/{id}/meta", self.meta), ("PATCH", "/api/files/{id}/meta", self.edit_meta),
                ("POST", "/api/meta", self.edit_many),
                ("GET", "/api/files/{id}/notes", self.notes), ("POST", "/api/files/{id}/notes", self.add_note),
                ("PATCH", "/api/notes/{nid}", self.edit_note), ("DELETE", "/api/notes/{nid}", self.delete_note),
                ("GET", "/api/files/{id}/highlights", self.highlights),
                ("POST", "/api/files/{id}/highlights", self.add_highlight),
                ("PATCH", "/api/highlights/{hid}", self.edit_highlight),
                ("DELETE", "/api/highlights/{hid}", self.delete_highlight),
                ("GET", "/api/files/{id}/lines", self.lines), ("POST", "/api/files/{id}/listen", self.listen),
                ("GET", "/api/files/{id}/iiif", self.manifest), ("GET", "/api/collections/{id}/iiif", self.collection),
                ("GET", "/api/files/{id}/chapters", self.chapters), ("PUT", "/api/files/{id}/chapters", self.set_chapters),
                ("DELETE", "/api/files/{id}/chapters", self.reset_chapters),
                ("GET", "/api/files/{id}/speakers/matches", self.matches),
                ("GET", "/api/files/{id}/similar", self.similar),
                ("GET", "/api/files/{id}/description", self.description),
                ("PATCH", "/api/files/{id}/description", self.describe),
                # published (no sign-in): only recordings whose access is public, only the parts it opens
                ("GET", "/iiif/{id}/manifest", self.public_manifest), ("GET", "/public/media/{id}", self.public_media),
                # a collection's semantic index (LanceDB) and searching it
                ("GET", "/api/collections/{id}/rag", self.rag_status), ("POST", "/api/collections/{id}/rag/build", self.rag_build),
                ("POST", "/api/collections/{id}/rag/search", self.rag_search),
                # garbled lines: found, and repaired (their audio cleaned and heard again)
                ("GET", "/api/files/{id}/garbled", self.garbled), ("POST", "/api/files/{id}/repair", self.repair),
                ("GET", "/api/repair/tools", self.repair_tools), ("POST", "/api/repair/tools/install", self.install_tool)):
            r.add_route(method, path, fn)

    def base(self, request: web.Request) -> str:
        if getattr(self.s.cfg, "iiif_base", ""):
            return self.s.cfg.iiif_base.rstrip("/")
        return (f"{request.headers.get('X-Forwarded-Proto') or request.scheme}://"
                f"{request.headers.get('X-Forwarded-Host') or request.host}")

    async def log(self, action: str, **kw: Any) -> None:
        await self.s.archive.log(action, **kw)

    # ------------------------------------------------------------------ fields
    async def fields(self, request: web.Request) -> web.Response:
        """?scope=recording|collection|person|entity|link (recording by default) [&subtype=a type] [&collection=id]."""
        from .. import fieldsets as FS
        q = request.query
        scope = q.get("scope", "recording")
        if scope == "recording":
            rows = await MD.fields(self.store, int(q["collection"]) if q.get("collection") else None)
        else:
            rows = await FS.defs(self.store, scope, q.get("subtype"))
        return _ok({"fields": rows, "scope": scope, "scopes": [{"scope": k, "label": v} for k, v in FS.SCOPES.items()],
                    "types": [{"type": t, "label": MD.TYPE_LABELS[t]} for t in MD.TYPES]})

    async def add_field(self, request: web.Request) -> web.Response:
        """{scope, label, type, options: {choices, kinds, multiple, default}, help, name, subtype (a name's type or a
        link's kind: only those have it), collection_id (recordings: the collection gives it to its members)}."""
        from .. import fieldsets as FS
        d = await self.s.body(request)
        scope = str(d.get("scope") or "recording")
        if scope == "recording":
            cid = d.get("collection_id")
            f = await MD.add_field(self.store, str(d.get("label") or d.get("name") or ""), str(d.get("type") or "text"),
                                   d.get("options") or {}, str(d.get("help") or ""), str(d.get("name") or ""),
                                   int(cid) if cid not in (None, "") else None)
        else:
            f = await FS.add_def(self.store, scope, str(d.get("label") or d.get("name") or ""), str(d.get("type") or "text"),
                                 d.get("options") or {}, str(d.get("help") or ""), str(d.get("name") or ""),
                                 str(d.get("subtype") or ""))
        await self.log("edit", detail={"field_added": f["name"], "scope": scope})
        return _ok(f)

    async def edit_def(self, request: web.Request) -> web.Response:
        from .. import fieldsets as FS
        d = await self.s.body(request)
        return _ok(await FS.update_def(self.store, int(request.match_info["id"]),
                                       **{k: d[k] for k in ("label", "type", "options", "help", "position") if k in d}))

    async def delete_def(self, request: web.Request) -> web.Response:
        from .. import fieldsets as FS
        return _ok({"removed_values": await FS.delete_def(self.store, int(request.match_info["id"]))})

    async def field_values(self, request: web.Request) -> web.Response:
        """?target=m12|c3|v5|e7|r9: the fields it has, with its values (inherited ones marked, links resolved)."""
        from .. import fieldsets as FS
        return _ok(await FS.get(self.store, request.query.get("target", "")))

    async def set_field_values(self, request: web.Request) -> web.Response:
        """{target, changes: {field name: value}} (null or "" removes a value)."""
        from .. import fieldsets as FS
        d = await self.s.body(request)
        out = await FS.put(self.store, str(d.get("target") or ""), d.get("changes") or {})
        await self.log("edit", detail={"fields": list(out.get("fields", {})), "target": d.get("target")})
        return _ok(out)

    # ------------------------------------------------------------------ pages of notes (BlockSuite)
    async def _read(self, request: web.Request, limit: int) -> bytes:
        """The body, up to `limit` bytes (pages and attachments may be bigger than the API's usual limit)."""
        chunks, n = [], 0
        async for chunk in request.content.iter_chunked(1 << 16):
            n += len(chunk)
            if n > limit:
                raise ValueError(f"too big: at most {limit // (1024 * 1024)} MB")
            chunks.append(chunk)
        return b"".join(chunks)

    async def page(self, request: web.Request) -> web.Response:
        from .. import pages as PG
        return _ok(await PG.get(self.store, request.match_info["target"]))

    async def save_page(self, request: web.Request) -> web.Response:
        """{state (base64 Yjs), text, title, mode: page|edgeless, links: [m12, v5, ...]} (any of them)."""
        from .. import pages as PG
        raw = await self._read(request, PG.MAX_STATE * 2)
        try:
            d = json.loads(raw or b"{}")
        except ValueError:
            raise ValueError("expected a JSON body") from None
        if not isinstance(d, dict):
            raise ValueError("expected a JSON object")
        return _ok(await PG.put(self.store, request.match_info["target"], d.get("state"), d.get("text"), d.get("title"),
                                d.get("mode"), d.get("links")))

    async def blob_keys(self, request: web.Request) -> web.Response:
        from .. import pages as PG
        return _ok({"keys": await PG.blob_keys(self.store)})

    async def blob(self, request: web.Request) -> web.StreamResponse:
        from .. import pages as PG
        b = await PG.get_blob(self.store, request.match_info["key"])
        if not b:
            raise KeyError("no such attachment")
        return web.Response(body=b["data"], content_type=b["mime"] or "application/octet-stream",
                            headers={"Cache-Control": "private, max-age=31536000, immutable"})

    async def put_blob(self, request: web.Request) -> web.Response:
        from .. import pages as PG
        data = await self._read(request, PG.MAX_BLOB)
        key = await PG.put_blob(self.store, request.match_info["key"], data,
                                request.headers.get("Content-Type", "application/octet-stream"))
        return _ok({"key": key, "size": len(data)})

    async def delete_blob(self, request: web.Request) -> web.Response:
        from .. import pages as PG
        await PG.delete_blob(self.store, request.match_info["key"])
        return _ok()

    async def refs(self, request: web.Request) -> web.Response:
        """?q=&kinds=recording,person,entity,collection: what a link field can point at, by name (for the picker);
        ?ids=m12,e7: those, by id."""
        from .. import fieldsets as FS, graph as G
        q = request.query
        if q.get("ids"):
            found = await FS.resolve(self.store, [x for x in q["ids"].split(",") if x])
            return _ok({"refs": list(found.values())})
        kinds = [k for k in q.get("kinds", "recording,person,entity,collection").split(",") if k]
        text = q.get("q", "").strip()
        n = max(1, min(int(q.get("limit", 8)), 30))
        like = f"%{text}%"
        out = []
        if "person" in kinds:
            out += [{"ref": f"v{r['id']}", "kind": "person", "name": r["name"], "href": f"/people/{r['name']}"}
                    for r in await self.store._all("SELECT id, name FROM voices WHERE name LIKE ? AND COALESCE(auto, 0) = 0 "
                                                   "ORDER BY name LIMIT ?", (like, n))]
        if "entity" in kinds and text:
            try:
                out += [{"ref": f"e{g['id']}", "kind": "entity", "name": g["name"], "type": g["type"],
                         "href": f"/graph/node/{'v' + str(g['voice_id']) if g.get('voice_id') else 'e' + str(g['id'])}"}
                        for g in await G.search(self.store, text, n)]
            except Exception:
                pass
        if "recording" in kinds:
            out += [{"ref": f"m{r['id']}", "kind": "recording", "name": FS._stem(r["name"]), "href": f"/file/{r['id']}"}
                    for r in await self.store._all("SELECT id, COALESCE(title, name) AS name FROM media WHERE title LIKE ? "
                                                   "OR name LIKE ? ORDER BY dated DESC LIMIT ?", (like, like, n))]
        if "collection" in kinds:
            out += [{"ref": f"c{r['id']}", "kind": "collection", "name": r["name"], "href": f"/collections/{r['id']}"}
                    for r in await self.store._all("SELECT id, name FROM collections WHERE name LIKE ? ORDER BY name "
                                                   "LIMIT ?", (like, n))]
        return _ok({"refs": out})

    async def edit_field(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        return _ok(await MD.update_field(self.store, int(request.match_info["id"]),
                                         **{k: d[k] for k in ("label", "type", "options", "help", "position") if k in d}))

    async def delete_field(self, request: web.Request) -> web.Response:
        return _ok({"removed_values": await MD.delete_field(self.store, int(request.match_info["id"]))})

    # ------------------------------------------------------------------ metadata
    async def meta(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        m = await self.store._one("SELECT id, name, title, description, notes, dated, date_set FROM media WHERE id = ?",
                                  (mid,))
        if not m:
            raise KeyError("no such recording")
        return _ok({**m, "fields": await MD.values(self.store, mid), "notes_list": await MD.notes(self.store, mid)})

    async def _apply(self, ids, d: Dict[str, Any]) -> Dict[str, Any]:
        out: Dict[str, Any] = {}
        built = {k: d[k] for k in MD.EDITABLE if k in d}
        if built:
            out["metadata"] = await MD.edit_media(self.store, ids, built)
        if d.get("fields"):
            if not isinstance(d["fields"], dict):
                raise ValueError("fields: {name: value}")
            out["fields"] = await MD.set_values(self.store, ids, d["fields"], create=d.get("create", True),
                                                types=d.get("types") or {})
        if not out:
            raise ValueError("nothing to change: title, description, notes, date, language or fields")
        return out

    async def edit_meta(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        out = await self._apply([mid], d)
        await self.log("edit", media_id=mid, detail={"what": "metadata", "changed": sorted(
            list((out.get("metadata") or {}).get("changed", [])) + list((out.get("fields") or {}).get("fields", {})))})
        return _ok(out)

    async def edit_many(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        ids = await self.s.archive.ids_of(d)
        out = await self._apply(ids, d)
        await self.log("edit", many=ids, detail={"what": "metadata", "count": len(ids)})
        return _ok({**out, "count": len(ids)})

    # ------------------------------------------------------------------ notes
    async def notes(self, request: web.Request) -> web.Response:
        return _ok(await MD.notes(self.store, int(request.match_info["id"])))

    async def add_note(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        nid = await MD.add_note(self.store, mid, str(d.get("text") or ""),
                                int(d["idx"]) if d.get("idx") is not None else None,
                                float(d["t"]) if d.get("t") is not None else None,
                                int(d["highlight_id"]) if d.get("highlight_id") is not None else None)
        await self.log("edit", media_id=mid, detail={"what": "note"})
        return _ok({"id": nid, "notes": await MD.notes(self.store, mid)})

    # ------------------------------------------------------------------ highlights
    async def highlights(self, request: web.Request) -> web.Response:
        """A recording's highlights, where they are in the lines now, with their comments."""
        return _ok(await MD.highlights(self.store, int(request.match_info["id"])))

    async def add_highlight(self, request: web.Request) -> web.Response:
        """{idx0, off0, idx1, off1, color?, note?}: from character off0 of line idx0 to off1 of line idx1."""
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        try:
            span = [int(d[k]) for k in ("idx0", "off0", "idx1", "off1")]
        except (KeyError, TypeError, ValueError):
            raise ValueError("a highlight needs idx0, off0, idx1 and off1") from None
        hid = await MD.add_highlight(self.store, mid, *span, color=str(d.get("color") or "yellow"),
                                     note=str(d["note"]) if d.get("note") else None)
        await self.log("edit", media_id=mid, detail={"what": "highlight"})
        return _ok({"id": hid, "highlights": await MD.highlights(self.store, mid),
                    "notes": await MD.notes(self.store, mid)})

    async def edit_highlight(self, request: web.Request) -> web.Response:
        """{color}"""
        d = await self.s.body(request)
        mid = await MD.set_highlight(self.store, int(request.match_info["hid"]), str(d.get("color") or ""))
        return _ok({"highlights": await MD.highlights(self.store, mid)})

    async def delete_highlight(self, request: web.Request) -> web.Response:
        mid = await MD.delete_highlight(self.store, int(request.match_info["hid"]))
        await self.log("edit", media_id=mid, detail={"what": "highlight removed"})
        return _ok({"highlights": await MD.highlights(self.store, mid), "notes": await MD.notes(self.store, mid)})

    async def edit_note(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        await MD.edit_note(self.store, int(request.match_info["nid"]), str(d.get("text") or ""))
        return _ok()

    async def delete_note(self, request: web.Request) -> web.Response:
        await MD.delete_note(self.store, int(request.match_info["nid"]))
        return _ok()

    # ------------------------------------------------------------------ line analysis
    async def lines(self, request: web.Request) -> web.Response:
        import asyncio
        from ..bootstrap import ensure
        await asyncio.to_thread(ensure, ["sentiment"])  # VADER when it can be had; word lists otherwise
        return _ok(await L.analyse(self.store, int(request.match_info["id"])))

    async def listen(self, request: web.Request) -> web.Response:
        import asyncio
        mid = int(request.match_info["id"])

        async def work(job):
            if not L.sensevoice_ready():
                job.add({"type": "note", "text": "getting SenseVoice (sherpa-onnx and a 240 MB model, once)"})
                await asyncio.to_thread(L.ensure_sensevoice, lambda m: job.add({"type": "log", "message": m}))
            res = await L.listen_and_store(self.store, mid, job.add)
            await self.log("ai", media_id=mid, detail={"workflow": "sensevoice", **res})
            return res
        job = self.s.new_job("listen", "Emotions and sounds (SenseVoice)", work)
        return _ok({"job": job.id})

    # ------------------------------------------------------------------ IIIF
    async def manifest(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        doc = await I.manifest(self.store, mid, self.base(request))
        headers = {}
        if request.query.get("download"):
            headers["Content-Disposition"] = f'attachment; filename="manifest-{mid}.json"'
            await self.log("download", media_id=mid, detail={"format": "iiif"})
        return web.Response(text=json.dumps(doc, ensure_ascii=False, indent=1), headers=headers,
                            content_type="application/ld+json", charset="utf-8")

    async def collection(self, request: web.Request) -> web.Response:
        doc = await I.collection(self.store, request.match_info["id"], self.base(request))
        headers = {}
        if request.query.get("download"):
            headers["Content-Disposition"] = f'attachment; filename="collection-{request.match_info["id"]}.json"'
        return web.Response(text=json.dumps(doc, ensure_ascii=False, indent=1), headers=headers,
                            content_type="application/ld+json", charset="utf-8")

    # ------------------------------------------------------------------ the recording page
    async def chapters(self, request: web.Request) -> web.Response:
        from .. import detail as D
        return _ok(await D.chapters(self.store, int(request.match_info["id"])))

    async def set_chapters(self, request: web.Request) -> web.Response:
        from .. import detail as D
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        out = await D.save_chapters(self.store, mid, d.get("items") or [])
        await self.log("edit", media_id=mid, detail={"chapters": len(out["items"])})
        return _ok(out)

    async def reset_chapters(self, request: web.Request) -> web.Response:
        from .. import detail as D
        return _ok(await D.save_chapters(self.store, int(request.match_info["id"]), None))

    async def matches(self, request: web.Request) -> web.Response:
        from .. import detail as D
        return _ok({"threshold": float(getattr(self.s.cfg, "group_sim", 0.6) or 0.6),
                    "speakers": await D.speaker_matches(self.store, int(request.match_info["id"]))})

    async def similar(self, request: web.Request) -> web.Response:
        from .. import detail as D
        return _ok(await D.similar(self.store, int(request.match_info["id"]), int(request.query.get("k", 8))))

    async def description(self, request: web.Request) -> web.Response:
        from .. import detail as D
        mid = int(request.match_info["id"])
        out = await D.description(self.store, mid)
        out["published"] = f"{self.base(request)}/iiif/{mid}/manifest" if out["access"] == "public" else None
        return _ok(out)

    async def describe(self, request: web.Request) -> web.Response:
        from .. import detail as D
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        out = await D.describe(self.store, mid, dict(d))
        await self.log("edit", media_id=mid, detail={"description": sorted(d)})
        out["published"] = f"{self.base(request)}/iiif/{mid}/manifest" if out["access"] == "public" else None
        return _ok(out)

    async def public_manifest(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        doc = await I.manifest(self.store, mid, self.base(request), public=True)
        return web.Response(text=json.dumps(doc, ensure_ascii=False, indent=1), content_type="application/ld+json",
                            charset="utf-8", headers={"Access-Control-Allow-Origin": "*",
                                                      "Cache-Control": "public, max-age=300"})

    async def public_media(self, request: web.Request) -> web.StreamResponse:
        from .. import detail as D
        mid = int(request.match_info["id"])
        d = await D.description(self.store, mid)
        if d["access"] != "public" or not (d["description"].get("open") or {}).get("media", True):
            raise KeyError("no such recording")
        resp = await self.s.media(request)
        resp.headers["Access-Control-Allow-Origin"] = "*"
        resp.headers["Cache-Control"] = "public, max-age=3600"
        return resp

    # ------------------------------------------------------------------ semantic index
    async def file_fs(self, request: web.Request) -> web.Response:
        """Everything the filesystem said about the recording when it was catalogued (and its remote's say)."""
        from .. import fsmeta
        return _ok(await fsmeta.get(self.store, int(request.match_info["id"])))

    async def capture_fs(self, request: web.Request) -> web.Response:
        """The same, read again from the file now (one catalogued before pytts kept these)."""
        from .. import fsmeta
        return _ok(await fsmeta.get(self.store, int(request.match_info["id"]), capture_now=True))

    async def rag_status(self, request: web.Request) -> web.Response:
        from .. import rag as G
        return _ok(await G.status(self.store, request.match_info["id"], self.s.cfg))

    async def rag_build(self, request: web.Request) -> web.Response:
        import asyncio
        from .. import rag as G
        from ..bootstrap import ensure
        d = await self.s.body(request)
        cid = request.match_info["id"]

        async def work(job):
            missing = (await asyncio.to_thread(ensure, ["rag"])).get("rag")
            if missing:
                raise RuntimeError(f"the index needs LanceDB: {missing}")
            res = await G.build(self.store, cid, self.s.cfg, job.add, force=bool(d.get("force")))
            await self.log("ai", detail={"index": cid, **{k: res[k] for k in ("indexed", "passages")}})
            return res
        job = self.s.new_job("index", "Indexing the collection", work)
        return _ok({"job": job.id})

    async def rag_search(self, request: web.Request) -> web.Response:
        from .. import rag as G
        d = await self.s.body(request)
        q = str(d.get("q") or "").strip()
        if not q:
            raise ValueError("what to look for?")
        return _ok(await G.search(self.store, request.match_info["id"], self.s.cfg, q, int(d.get("k") or 10)))

    # ------------------------------------------------------------------ garbled lines
    async def garbled(self, request: web.Request) -> web.Response:
        from .. import repair as RP
        mid = int(request.match_info["id"])
        cfg = self.s.cfg
        return _ok({"lines": await RP.garbled(self.store, mid), "mode": cfg.repair_garbled,
                    "steps": [x for x in (cfg.repair_steps or "").split(",") if x in RP.STEPS],
                    "all_steps": [{"id": k, "label": RP.STEP_LABELS[k]} for k in RP.STEPS]})

    def start_repair(self, mid: int, idxs, steps, title: str = "Repairing garbled lines"):
        from .. import repair as RP
        cfg = self.s.cfg

        async def work(job):
            res = await RP.repair(self.store, cfg, mid, idxs, steps or [x for x in (cfg.repair_steps or "").split(",")
                                                                         if x in RP.STEPS], job.add)
            await self.log("edit", media_id=mid, detail={"repaired": res["changed"], "lines": len(res["lines"])})
            return res
        return self.s.new_job("repair", title, work)

    async def repair(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        if d.get("always"):  # "repair them, and from now on without asking"
            from .. import settings as S
            S.set_config_values({"repair_garbled": "auto"})
            await self.s.reload()
        job = self.start_repair(int(request.match_info["id"]), [int(i) for i in d.get("idxs") or []] or None,
                                [str(x) for x in d.get("steps") or []] or None)
        return _ok({"job": job.id})

    async def repair_tools(self, request: web.Request) -> web.Response:
        import asyncio
        from .. import repair as RP
        return _ok(await asyncio.to_thread(RP.tools, self.s.cfg))

    async def install_tool(self, request: web.Request) -> web.Response:
        import asyncio
        import shutil
        import sys
        d = await self.s.body(request)
        tool = str(d.get("tool") or "")
        if tool == "cathar":
            cargo = shutil.which("cargo") or str(__import__("pathlib").Path.home() / ".cargo" / "bin" / "cargo")
            if not __import__("os").path.isfile(cargo):
                raise ValueError("cathar is built with Rust's cargo, which isn't here: install Rust from https://rustup.rs "
                                 "(curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh), then try again")
            cmd = [cargo, "install", "cathar-cli"]
        elif tool == "audiomaister":
            cmd = [sys.executable, "-m", "pip", "install", "--disable-pip-version-check",
                   "git+https://github.com/peterwilli/audio-maister.git"]
        else:
            raise ValueError("pytts installs cathar and audiomaister; add other tools as repair_tools")

        async def work(job):
            proc = await asyncio.create_subprocess_exec(*cmd, stdout=asyncio.subprocess.PIPE,
                                                        stderr=asyncio.subprocess.STDOUT)
            async for line in proc.stdout:
                job.add({"type": "log", "message": line.decode(errors="replace").rstrip()[:300]})
            code = await proc.wait()
            if code != 0:
                raise RuntimeError(f"{' '.join(cmd[:3])} failed (exit {code})")
            return {"tool": tool}
        job = self.s.new_job("install", f"Installing {tool}", work)
        return _ok({"job": job.id})
