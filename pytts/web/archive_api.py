"""The API for collections and rules, word clouds, activity, exports, re-processing, waveforms, transcript
history and AI fixes, and people. Registered on the backend app by server.Server.build()."""

import asyncio
import dataclasses
import time
from pathlib import Path
from typing import Any, Dict, List, Optional

from aiohttp import web

from .. import activity as Act
from .. import catalog as C
from .. import collect as K
from .. import export as X
from .. import people as P
from .. import reprocess as RP
from .. import rules as R
from .. import settings as S
from .. import versions as V
from .. import waveform as WF
from .. import stopwords as SW
from .. import words as W

EXPORTS = S.HOME / "exports"


def _ok(data: Any = None, status: int = 200) -> web.Response:
    from .server import ok
    return ok(data, status)


PREP_MEASURES = ("snr_db", "hum_hz", "hum_db", "clipped_ratio", "clicks_per_min", "bandwidth_hz")


def _json(v: Any) -> Any:
    if isinstance(v, str):
        try:
            import json
            return json.loads(v)
        except ValueError:
            return None
    return v


class ArchiveAPI:
    def __init__(self, server):
        self.s = server

    @property
    def store(self):
        return self.s.store

    @property
    def cfg(self):
        return self.s.cfg

    def register(self, r: web.UrlDispatcher) -> None:
        for method, path, fn in (
                ("GET", "/api/collections", self.collections), ("POST", "/api/collections", self.create_collection),
                ("GET", "/api/collections/{id}", self.collection), ("PATCH", "/api/collections/{id}", self.edit_collection),
                ("DELETE", "/api/collections/{id}", self.delete_collection),
                ("POST", "/api/collections/{id}/items", self.collection_items),
                ("POST", "/api/collections/{id}/seen", self.collection_seen),
                ("GET", "/api/collections/{id}/voices", self.collection_voices),
                ("GET", "/api/collections/{id}/duplicates", self.collection_duplicates),
                ("PUT", "/api/collections/{id}/voices", self.set_collection_voices),
                ("GET", "/api/voice-rules", self.voice_rules),
                ("GET", "/api/rules/fields", self.rule_fields), ("POST", "/api/rules/preview", self.rule_preview),
                ("GET", "/api/words", self.words), ("GET", "/api/words/trend", self.trend),
                ("POST", "/api/activity", self.log_activity), ("GET", "/api/activity", self.activity),
                ("DELETE", "/api/activity", self.clear_activity), ("GET", "/api/analytics", self.analytics),
                ("POST", "/api/selection", self.selection),
                ("POST", "/api/export", self.export), ("GET", "/api/exports/{name}", self.download_export),
                ("POST", "/api/reprocess", self.reprocess), ("POST", "/api/forget", self.forget),
                ("GET", "/api/files/{id}/peaks", self.peaks), ("GET", "/api/files/{id}/history", self.history),
                ("POST", "/api/files/prep", self.prep),
                ("POST", "/api/files/{id}/versions", self.save_version),
                ("GET", "/api/files/{id}/versions/{vid}", self.version),
                ("POST", "/api/files/{id}/versions/{vid}/restore", self.restore),
                ("POST", "/api/files/{id}/changes/{batch}/revert", self.revert),
                ("POST", "/api/files/{id}/ai-fix", self.ai_fix), ("POST", "/api/files/{id}/apply", self.apply),
                ("GET", "/api/files/{id}/activity", self.file_activity),
                ("GET", "/api/people/{name}", self.person), ("GET", "/api/people/{name}/feed", self.person_feed),
                ("GET", "/api/people/{name}/sentiment", self.person_sentiment),
                ("POST", "/api/people/{name}/profile", self.person_profile)):
            r.add_route(method, path, fn)

    async def log(self, action: str, **kw: Any) -> None:
        await Act.log(self.store, action, enabled=self.cfg.activity, **kw)

    # ------------------------------------------------------------------ selections
    async def ids_of(self, data: Dict[str, Any], limit: int = 20000) -> List[int]:
        """What a batch action applies to: ids, a search (its parameters), or a collection - less any `except` (a
        whole search picked, with a few left out: across its pages)."""
        ids = await self._ids_of(data, limit + len(data.get("except") or []))
        drop = {int(i) for i in data.get("except") or []}
        return [i for i in ids if i not in drop][:limit] if drop else ids[:limit]

    async def _ids_of(self, data: Dict[str, Any], limit: int) -> List[int]:
        if data.get("ids") is not None:
            return [int(i) for i in data["ids"]][:limit]
        if data.get("collection") is not None:
            return (await K.member_ids(self.store, await K.resolve(self.store, data["collection"])))[:limit]
        if data.get("query") is not None:
            params = {k: (v if isinstance(v, list) else [v]) for k, v in dict(data["query"]).items()}
            q = C.Query.from_params(params)
            q.page, q.per_page = 1, 1
            await q.prepare(self.store)
            cte, cte_args = q.hits_cte(self.store.fts)
            where, args = q.where()
            rows = await self.store.db.execute_fetchall(
                f"{cte}SELECT m.id {q.from_clause()}{where} ORDER BY {C.SORTS[q.sort]}, m.id DESC LIMIT ?",
                cte_args + args + [limit])
            return [r[0] for r in rows]
        raise ValueError("say which recordings: ids, query or collection")

    async def selection(self, request: web.Request) -> web.Response:
        ids = await self.ids_of(await self.s.body(request))
        secs = 0.0
        if ids:
            secs = (await self.store.db.execute_fetchall(
                f"SELECT COALESCE(SUM(duration), 0) FROM media WHERE id IN ({', '.join('?' * len(ids))})", ids))[0][0]
        return _ok({"ids": ids, "count": len(ids), "seconds": secs})

    # ------------------------------------------------------------------ collections
    async def collections(self, request: web.Request) -> web.Response:
        return _ok(await K.listing(self.store))

    async def create_collection(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        rules, text = d.get("rules"), d.get("text")
        skipped: List[str] = []
        if d.get("from_search") is not None:
            q = C.Query.from_params({k: (v if isinstance(v, list) else [v]) for k, v in dict(d["from_search"]).items()})
            rules, skipped = R.from_search(q.q, q.filters, q.date_from, q.date_to, q.min_minutes, q.max_minutes)
            text = None
        add = await self.ids_of(d) if any(d.get(k) is not None for k in ("ids", "query", "collection")) else []
        cid = await K.create(self.store, d.get("name", ""), d.get("description", ""), rules, text, add)
        await self.log("collection", collection_id=cid, detail={"did": "created", "name": d.get("name")})
        self.s.bus.publish({"type": "collections"})
        return _ok({**await K.get(self.store, cid), "skipped": skipped})

    async def collection(self, request: web.Request) -> web.Response:
        cid = await K.resolve(self.store, request.match_info["id"])
        out = await K.get(self.store, cid)
        out["docs"] = await C.docs(self.store, collection_id=cid)
        out["chats"] = await C.chats(self.store, collection_id=cid)
        return _ok(out)

    async def collection_duplicates(self, request: web.Request) -> web.Response:
        """Copies among the collection's recordings, one kept in each group (take the others out with
        POST .../items {"action": "remove", "ids": [...]})."""
        return _ok(await K.duplicates(self.store, await K.resolve(self.store, request.match_info["id"])))

    async def collection_voices(self, request: web.Request) -> web.Response:
        from .. import voicerules as VR
        return _ok(await VR.get(self.store, await K.resolve(self.store, request.match_info["id"])))

    async def set_collection_voices(self, request: web.Request) -> web.Response:
        from .. import voicerules as VR
        cid = await K.resolve(self.store, request.match_info["id"])
        out = await VR.put(self.store, cid, dict(await self.s.body(request)))
        await self.log("collection", collection_id=cid, detail={"voice_rule": out["policy"]})
        return _ok(out)

    async def voice_rules(self, request: web.Request) -> web.Response:
        """Every collection's voice rule that does something, with its voices' names: for People and Settings."""
        from .. import voicerules as VR
        await K.up_to_date(self.store, wait=1.0)
        rules = await VR.active(self.store, refresh=False)
        ids = sorted({v for r in rules for v in r["voices"]})
        names = {}
        if ids:
            names = {r["id"]: r["name"] for r in await self.store._all(
                f"SELECT id, name FROM voices WHERE id IN ({','.join('?' * len(ids))})", ids)}
        return _ok({"rules": [{**r, "label": VR.describe(r), "voice_names": [names[v] for v in r["voices"] if v in names]}
                              for r in rules],
                    "only_known_voices": bool(self.cfg.only_known_voices or self.cfg.watch_only_known_voices or any(
                        (w.get("options") or {}).get("only_known_voices") for w in await C.watches(self.store))),
                    "known_voices": getattr(self.cfg, "known_voices", "named")})

    async def collection_seen(self, request: web.Request) -> web.Response:
        """Opened: its new recordings aren't new any more (the sidebar's count)."""
        cid = await K.resolve(self.store, request.match_info["id"])
        await K.seen(self.store, cid)
        self.s.bus.publish({"type": "collections"})
        return _ok({"id": cid, "new": 0})

    async def edit_collection(self, request: web.Request) -> web.Response:
        cid = await K.resolve(self.store, request.match_info["id"])
        d = await self.s.body(request)
        if "starred" in d:  # starred in the sidebar (this node's own: not synced)
            await K.star(self.store, cid, bool(d["starred"]))
            self.s.bus.publish({"type": "collections"})
        kw = {k: d[k] for k in ("name", "description", "rules", "text") if k in d}
        if not kw:
            return _ok(await K.get(self.store, cid))
        await K.update(self.store, cid, **kw)
        await self.log("collection", collection_id=cid, detail={"did": "changed", "fields": sorted(kw)})
        self.s.bus.publish({"type": "collections"})
        return _ok(await K.get(self.store, cid))

    async def delete_collection(self, request: web.Request) -> web.Response:
        cid = await K.resolve(self.store, request.match_info["id"])
        await K.delete(self.store, cid)
        await self.log("collection", detail={"did": "deleted", "id": cid})
        self.s.bus.publish({"type": "collections"})
        return _ok()

    async def collection_items(self, request: web.Request) -> web.Response:
        cid = await K.resolve(self.store, request.match_info["id"])
        d = await self.s.body(request)
        how = d.get("action", "add")
        if how not in ("add", "remove", "exclude", "include"):
            raise ValueError("action: add, remove, exclude or include")
        ids = await self.ids_of(d)
        done = await K.set_items(self.store, cid, **{how: ids})
        await self.log("collection", collection_id=cid, detail={"did": how, "count": len(ids)})
        return _ok({**done, "collection": await K.get(self.store, cid)})

    async def rule_fields(self, request: web.Request) -> web.Response:
        from .. import metadata as MD
        out = R.describe_fields(await R.known_values(self.store))
        kinds = {"number": "number", "date": "date", "boolean": "bool"}
        for f in await MD.fields(self.store):
            field = R.get_field(f"field.{f['name']}")
            ftype = kinds.get(f["type"], "text")
            try:
                rows = await self.store.db.execute_fetchall(field.values) if field.values else []
            except Exception:
                rows = []
            out.append({"name": f"field.{f['name']}", "label": f["label"] or f["name"], "type": ftype,
                        "group": "Your fields", "help": f.get("help") or MD.TYPE_LABELS.get(f["type"], ""),
                        "line": False, "unit": "",
                        "ops": [{"op": o, "label": R.OP_LABELS[o], "value": None if o in R.NO_VALUE else
                                 ("list" if o in ("in", "not in") else "pattern" if "matches" in o else
                                  "number" if ftype == "number" and o in R.NUMBER_OPS else "text")}
                                for o in R.OPS_BY_TYPE["json"]],
                        "values": (f["options"].get("choices") or [str(r[0]) for r in rows if r[0] not in (None, "")])[:80]})
        return _ok({"fields": out, "json_columns": sorted(R.JSON_COLUMNS)})

    async def rule_preview(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        try:
            return _ok(await K.preview(self.store, d.get("rules"), d.get("text"), int(d.get("limit") or 8)))
        except R.RuleError as e:
            return _ok({"error": str(e), "where": e.where, "at": e.at})

    # ------------------------------------------------------------------ words
    async def _scope(self, q) -> Optional[List[int]]:
        if q.get("file"):
            return [int(q["file"])]
        if q.get("collection"):
            return await K.member_ids(self.store, await K.resolve(self.store, q["collection"]))
        search_keys = [k for k in q.keys() if k == "q" or k.startswith("f.") or k in ("from", "to", "min", "max")]
        if search_keys:
            return await self.ids_of({"query": {k: q.getall(k) for k in search_keys}}, limit=50000)
        return None

    async def words(self, request: web.Request) -> web.Response:
        q = request.query
        ids = await self._scope(q)
        res = await W.counts(self.store, ids, q.get("field", "text"), int(q.get("top", 80)), q.get("mode", "frequent"),
                             q.get("voice") or None, stop=SW.words("clouds"))
        return _ok(res)

    async def trend(self, request: web.Request) -> web.Response:
        q = request.query
        return _ok(await W.trend(self.store, q.get("word", ""), await self._scope(q), q.get("field", "text")))

    # ------------------------------------------------------------------ activity
    async def log_activity(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        action = str(d.get("action", ""))
        if action not in ("view", "play", "download", "search"):
            raise ValueError("the browser can log: view, play, download, search")
        await self.log(action, media_id=d.get("media_id"), detail=d.get("detail"))
        return _ok()

    async def activity(self, request: web.Request) -> web.Response:
        q = request.query
        return _ok(await Act.feed(self.store, int(q.get("limit", 100)), int(q["media"]) if q.get("media") else None,
                                  q.get("action") or None, float(q["before"]) if q.get("before") else None))

    async def file_activity(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        return _ok({"stats": await Act.stats(self.store, mid), "feed": await Act.feed(self.store, 40, mid)})

    async def clear_activity(self, request: web.Request) -> web.Response:
        return _ok({"removed": await Act.clear(self.store)})

    async def analytics(self, request: web.Request) -> web.Response:
        return _ok(await Act.analytics(self.store, int(request.query.get("days", 90))))

    # ------------------------------------------------------------------ exports
    async def export(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        ids = await self.ids_of(d)
        formats = [f for f in d.get("formats") or ["txt", "md"] if f in X.TEXT_FORMATS]
        audio = d.get("audio", "none")
        title = str(d.get("title") or "pytts export")
        EXPORTS.mkdir(parents=True, exist_ok=True)
        X.cleanup(EXPORTS)
        name = X.safe_name(f"{title} {time.strftime('%Y%m%d-%H%M%S')}") + ".zip"

        async def work(job):
            res = await X.bundle(self.store, ids, formats, EXPORTS / name, audio, self.cfg.pdf_font, job.add, title,
                                 base=self.s.meta.base(request), collection=d.get("collection"))
            await self.log("export", many=ids, detail={"formats": formats, "audio": audio, "zip": name})
            return {**res, "url": f"/api/exports/{name}", "name": name}
        job = self.s.new_job("export", f"Export {len(ids)} recording{'s' * (len(ids) != 1)}", work)
        return _ok({"job": job.id, "count": len(ids)})

    async def download_export(self, request: web.Request) -> web.StreamResponse:
        name = request.match_info["name"]
        path = (EXPORTS / name).resolve()
        if path.parent != EXPORTS.resolve() or not path.is_file():
            raise KeyError("that export isn't there any more")
        return web.FileResponse(path, headers={"Content-Disposition": f'attachment; filename="{name}"',
                                               "Content-Type": "application/zip"})

    # ------------------------------------------------------------------ re-processing
    async def reprocess(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        actions = [a for a in d.get("actions") or [] if a in RP.ACTIONS]
        if not actions:
            raise ValueError(f"which: {', '.join(RP.ACTIONS)}")
        ids = await self.ids_of(d)
        # only_stale is about the files next to them: the other steps are for every recording picked
        rewrite = await RP.stale(self.store, ids) if d.get("only_stale") else ids
        if "summary" in actions:
            self.s.need_ai()
        if {"transcribe", "waveforms", "emotions"} & set(actions):
            from .. import audio as A
            await asyncio.to_thread(A.need_ffmpeg)  # say so now, not after the other steps
        from .. import prep as PR
        PR.clean(d.get("prep"))  # the before-transcribing options: what's wrong with them, said now

        async def work(job):
            out: Dict[str, Any] = {"count": len(ids)}
            if "transcribe" in actions:
                from ..watch import Watcher
                import shlex
                extra = (["--overwrite"] + (["--enhance", str(d["enhance"])] if d.get("enhance") else [])
                         + PR.flags(d.get("prep")))
                cfg = dataclasses.replace(self.cfg, watch_args=f"{self.cfg.watch_args} {shlex.join(extra)}".strip())
                w = Watcher(cfg, log=lambda m: job.add({"type": "log", "message": m}), on_event=job.add, use_db=False)
                code = await w.run_batch(await RP.paths(self.store, ids))
                out["transcribe"] = {"code": code}
            if "voices" in actions:
                out["voices"] = await RP.rematch(self.store, ids, float(d.get("min_sim", 0.62)), progress=job.add)
            if "files" in actions:
                out["files"] = await RP.rewrite_files(self.store, rewrite, job.add)
            if "waveforms" in actions:
                out["waveforms"] = await RP.waveforms(self.store, ids, job.add)
            if "emotions" in actions:
                from .. import lines as L
                if not L.sensevoice_ready():
                    job.add({"type": "note", "text": "getting SenseVoice (sherpa-onnx and a 240 MB model, once)"})
                    await asyncio.to_thread(L.ensure_sensevoice, lambda m: job.add({"type": "log", "message": m}))
                heard = 0
                for n, mid in enumerate(ids, 1):
                    try:
                        await L.listen_and_store(self.store, mid)
                        heard += 1
                    except (LookupError, RuntimeError) as e:
                        job.add({"type": "log", "message": f"#{mid}: {e}"})
                    job.add({"type": "progress", "step": "emotions", "done": n, "total": len(ids)})
                out["emotions"] = {"recordings": heard}
            if "summary" in actions:
                from ..ai import Recording, Runner, get_workflow
                client, wf, made = self.s.need_ai(), get_workflow("summary"), 0
                for n, mid in enumerate(ids, 1):
                    try:
                        rec = await Recording.load(self.store, mid)
                    except LookupError:
                        continue
                    res = await asyncio.to_thread(Runner(client, self.cfg, self.s.threadsafe(job)).run, wf, rec)
                    await C.save_doc(self.store, mid, "workflow", f"{wf.title} - {rec.title}", res["content"], wf.name,
                                     "", client.model, {"calls": res["calls"]})
                    made += 1
                    job.add({"type": "progress", "step": "summary", "done": n, "total": len(ids)})
                out["summary"] = {"made": made}
            await self.log("reprocess", many=ids, detail={"actions": actions})
            return out
        job = self.s.new_job("reprocess", f"Re-process {len(ids)} recording{'s' * (len(ids) != 1)}", work)
        return _ok({"job": job.id, "count": len(ids)})

    async def forget(self, request: web.Request) -> web.Response:
        d = await self.s.body(request)
        if not d.get("confirm"):
            raise ValueError("send confirm: true (the recordings leave the catalogue; their files stay)")
        ids = await self.ids_of(d)
        await self.log("forget", detail={"ids": ids[:200], "count": len(ids)})
        return _ok({"removed": await RP.forget(self.store, ids)})

    # ------------------------------------------------------------------ waveform
    async def peaks(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        n = max(100, min(4000, int(request.query.get("n", 1600))))
        got = await WF.get(self.store, mid, n, compute_missing=request.query.get("cached") != "1")
        return _ok(got or {"n": 0, "peaks": [], "duration": None})

    async def prep(self, request: web.Request) -> web.Response:
        """What was done to recordings before they were transcribed, beyond the usual clean-up: the repairs
        (restore steps, with the measurements that called for them), transcripts taken from a copy or from parts
        heard before, and only some voices' parts transcribed (the voice rules). {"items": {id: {...}}}, only the
        recordings with something to show."""
        d = await self.s.body(request)
        ids = sorted({int(i) for i in (d.get("ids") or [])})[:500]
        out: Dict[str, Any] = {}
        if not ids:
            return _ok({"items": out})
        rows = await self.store._all(
            f"SELECT r.media_id, r.restore, r.quality, r.reused_from, r.reused_parts, "
            f"CASE WHEN json_valid(r.settings) THEN json_extract(r.settings, '$.voice_rules') END AS voice_rules, "
            f"CASE WHEN json_valid(r.settings) THEN json_extract(r.settings, '$.known_voices') END AS known_voices, "
            f"(SELECT o.name FROM media o WHERE o.id = r.reused_from) AS reused_from_name FROM results r "
            f"WHERE r.media_id IN ({', '.join('?' * len(ids))}) ORDER BY r.media_id", ids)
        for r in rows:
            restore, quality, parts, rules, known = (_json(r[k]) for k in ("restore", "quality", "reused_parts",
                                                                           "voice_rules", "known_voices"))
            steps = [str(x) for x in (restore or {}).get("steps") or []] if isinstance(restore, dict) else []
            parts = parts if isinstance(parts, list) else []
            rules = rules if isinstance(rules, dict) else {}
            voices = None
            if rules.get("applied") or rules.get("lines_left_out"):  # only some voices' lines were transcribed
                voices = {"rules": [str(x) for x in rules.get("applied") or []],
                          "kept": [str(x) for x in known] if isinstance(known, list) else [],
                          "lines_left_out": int(rules.get("lines_left_out") or 0)}
            if not steps and r["reused_from"] is None and not parts and voices is None:
                continue
            q = quality if isinstance(quality, dict) else {}
            out[str(r["media_id"])] = {
                "restore": steps,
                "measured": {k: q[k] for k in PREP_MEASURES if q.get(k) is not None},
                "reused_from": r["reused_from"], "reused_from_name": r["reused_from_name"],
                "reused_parts": len(parts), "reused_s": round(sum(float(x.get("end", 0)) - float(x.get("start", 0))
                                                                  for x in parts if isinstance(x, dict)), 1),
                "voices": voices}
        return _ok({"items": out})

    # ------------------------------------------------------------------ history and AI fixes
    async def history(self, request: web.Request) -> web.Response:
        return _ok(await V.history(self.store, int(request.match_info["id"])))

    async def save_version(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        await V.ensure_original(self.store, mid)
        vid = await V.snapshot(self.store, mid, str(d.get("label") or "Saved by hand"), "hand")
        return _ok({"id": vid})

    async def version(self, request: web.Request) -> web.Response:
        mid, vid = int(request.match_info["id"]), int(request.match_info["vid"])
        v = await V.version(self.store, vid)
        if v["media_id"] != mid:
            raise KeyError("no such version")
        return _ok({**v, "differences": await V.compare(self.store, mid, vid)})

    async def restore(self, request: web.Request) -> web.Response:
        mid, vid = int(request.match_info["id"]), int(request.match_info["vid"])
        res = await V.restore(self.store, mid, vid)
        await self.log("revert", media_id=mid, detail={"version": vid})
        return _ok(res)

    async def revert(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        res = await V.revert_batch(self.store, mid, request.match_info["batch"])
        await self.log("revert", media_id=mid, detail={"batch": request.match_info["batch"]})
        return _ok(res)

    async def ai_fix(self, request: web.Request) -> web.Response:
        from ..ai import fix_lines
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        client = self.s.need_ai()
        wanted = d.get("lines")
        rows = await self.store._all(
            "SELECT s.idx, s.t0, COALESCE(v.name, s.speaker) AS speaker, s.text FROM segments s LEFT JOIN speakers sp ON "
            "sp.media_id = s.media_id AND sp.label = s.speaker LEFT JOIN voices v ON v.id = sp.voice_id "
            "WHERE s.media_id = ? AND s.text != '' ORDER BY s.idx", (mid,))
        if wanted:
            keep = {int(i) for i in wanted}
            rows = [r for r in rows if r["idx"] in keep]
        if not rows:
            raise ValueError("no lines to fix")
        names = ", ".join(sorted({r["speaker"] for r in rows if r["speaker"]}))
        lang = str(d.get("language") or "same")

        async def work(job):
            props = await asyncio.to_thread(fix_lines, client, self.cfg, rows, lang, str(d.get("instructions") or ""),
                                            names, self.s.threadsafe(job))
            return {"proposals": props, "lines": len(rows), "language": lang, "model": client.model}
        job = self.s.new_job("ai_fix", f"Fix {len(rows)} line{'s' * (len(rows) != 1)} with AI", work)
        return _ok({"job": job.id})

    async def apply(self, request: web.Request) -> web.Response:
        mid = int(request.match_info["id"])
        d = await self.s.body(request)
        source = d.get("source") if d.get("source") in ("ai", "hand") else "hand"
        res = await V.apply_changes(self.store, mid, d.get("changes") or [], source,
                                    str(d.get("label") or ("AI fix" if source == "ai" else "edits")))
        await self.log("ai_fix" if source == "ai" else "edit", media_id=mid, detail={"lines": res["changed"]})
        return _ok(res)

    # ------------------------------------------------------------------ people
    async def person(self, request: web.Request) -> web.Response:
        return _ok(await P.profile(self.store, request.match_info["name"]))

    async def person_feed(self, request: web.Request) -> web.Response:
        q = request.query
        return _ok(await P.feed(self.store, request.match_info["name"], int(q.get("page", 1)), int(q.get("per", 10)),
                                int(q.get("lines", 6)), q.get("q", "")))

    async def person_sentiment(self, request: web.Request) -> web.Response:
        from ..bootstrap import ensure
        await asyncio.to_thread(ensure, ["sentiment"])  # VADER when it can be had; the word lists otherwise
        return _ok(await P.sentiment(self.store, request.match_info["name"]))

    async def person_profile(self, request: web.Request) -> web.Response:
        from ..ai import Recording, Runner, get_workflow
        name = request.match_info["name"]
        client = self.s.need_ai()

        async def work(job):
            rec = await Recording.person(self.store, name)
            res = await asyncio.to_thread(Runner(client, self.cfg, self.s.threadsafe(job)).run,
                                          get_workflow("person_profile"), rec)
            doc_id = await C.save_doc(self.store, None, "profile", f"Profile - {rec.title}", res["content"],
                                      "person_profile", "", client.model, {"calls": res["calls"]}, voice=rec.title)
            await self.log("ai", detail={"workflow": "person_profile", "voice": rec.title})
            return {"content": res["content"], "doc_id": doc_id, "calls": res["calls"]}
        job = self.s.new_job("profile", f"Profile of {name}", work)
        return _ok({"job": job.id})
