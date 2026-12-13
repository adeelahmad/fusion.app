"""AI over the catalogue, with any client from llm.py:

  workflows   summaries and custom prompt pipelines (YAML): steps that see the whole transcript, map over
              chunks, reduce (hierarchically when the parts don't fit), and ask follow-ups in the same
              conversation (multi-turn). Built-ins live in pytts/prompts, yours in ~/.config/pytts/prompts.
  chat        questions about one recording; long transcripts are narrowed to the parts that matter.
  agent       questions about the whole archive: the model searches, lists, counts and reads with tools,
              up to a cap on tool calls (quick or deep), cites [#file @ hh:mm:ss], and can write a report.

Model calls are synchronous (urllib); the agent awaits them in a thread so the catalogue stays usable."""

import asyncio
import json
import re
import string
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Callable, Dict, List, Optional, Sequence

from . import catalog as C
from . import text as T
from .llm import Client, LLMError, Message
from .settings import HOME

BUILTIN_DIR = Path(__file__).resolve().parent / "prompts"
USER_DIR = HOME / "prompts"
Event = Callable[[Dict[str, Any]], None]
CHARS_PER_TOKEN = 3.5
CITE = re.compile(r"\[#(\d+)(?:\s*@\s*(\d{1,2}:\d{2}(?::\d{2})?))?\]")

SYSTEM = ("You work with transcripts of recorded conversations, mostly Roman Urdu (Urdu written in Latin letters) "
          "and English, transcribed automatically: expect misheard words and names, and spelling that varies. "
          "Lines look like '[hh:mm:ss] Speaker: text'; refer to moments by their timestamp. Don't invent what "
          "isn't in the transcript. Write in {output_language}.")
COMBINE = ("Below are results of the same task, each done on one consecutive part of a single recording "
           "(\"{title}\"). Merge them into one result for the whole recording, in the same format: keep every "
           "distinct point and its timestamps, drop repeats, keep the order of events.\n\n{parts}")


class _Vars(dict):
    def __missing__(self, key):  # an unknown {placeholder} stays as written
        return "{" + key + "}"


def fill(template: str, values: Dict[str, Any]) -> str:
    try:
        return string.Formatter().vformat(template, (), _Vars(values))
    except (ValueError, IndexError):  # stray braces in a hand-written prompt: substitute what we can
        out = template
        for k, v in values.items():
            out = out.replace("{" + k + "}", str(v))
        return out


# --------------------------------------------------------------------------- #
# Workflows
# --------------------------------------------------------------------------- #
@dataclass
class Workflow:
    name: str
    title: str = ""
    description: str = ""
    system: str = ""
    steps: List[Dict[str, Any]] = field(default_factory=list)
    output: str = ""
    source: str = "built-in"

    @classmethod
    def from_doc(cls, name: str, doc: Dict[str, Any], source: str) -> "Workflow":
        steps = doc.get("steps") or ([{"prompt": doc["prompt"]}] if doc.get("prompt") else [])
        if not steps:
            raise ValueError(f"workflow {name}: no steps")
        norm = []
        for i, st in enumerate(steps):
            st = dict(st) if isinstance(st, dict) else {"prompt": str(st)}
            kinds = [k for k in ("prompt", "map", "reduce", "ask") if k in st]
            if len(kinds) != 1:
                raise ValueError(f"workflow {name}, step {i + 1}: needs exactly one of prompt / map / reduce / ask")
            st["kind"], st["text"] = kinds[0], str(st[kinds[0]])
            st.setdefault("id", f"step{i + 1}")
            norm.append(st)
        return cls(name, doc.get("title") or name.replace("_", " ").title(), doc.get("description", ""),
                   doc.get("system", ""), norm, doc.get("output", ""), source)

    @classmethod
    def adhoc(cls, prompt: str) -> "Workflow":
        if "{transcript}" not in prompt:
            prompt = prompt.rstrip() + "\n\nTranscript:\n{transcript}"
        return cls.from_doc("custom", {"title": "Custom prompt", "prompt": prompt}, "prompt")

    def summary(self) -> Dict[str, Any]:
        return {"name": self.name, "title": self.title, "description": self.description, "source": self.source,
                "steps": [s["kind"] for s in self.steps]}


def workflows() -> Dict[str, Workflow]:
    import yaml
    out: Dict[str, Workflow] = {}
    for folder, source in ((BUILTIN_DIR, "built-in"), (USER_DIR, "yours")):
        if not folder.is_dir():
            continue
        for f in sorted(folder.glob("*.y*ml")):
            try:
                doc = yaml.safe_load(f.read_text(encoding="utf-8")) or {}
                out[f.stem] = Workflow.from_doc(f.stem, doc, source)
            except Exception as e:  # a broken file of yours shouldn't hide the others
                out[f.stem] = Workflow(f.stem, f.stem, f"BROKEN: {e}", source=source)
    return out


def get_workflow(name_or_prompt: str) -> Workflow:
    wfs = workflows()
    if name_or_prompt in wfs:
        wf = wfs[name_or_prompt]
        if not wf.steps:
            raise ValueError(f"workflow {name_or_prompt}: {wf.description}")
        return wf
    if " " in name_or_prompt.strip() or len(name_or_prompt) > 40:
        return Workflow.adhoc(name_or_prompt)
    raise ValueError(f"no workflow {name_or_prompt!r} (have: {', '.join(sorted(wfs))}); or pass a prompt in quotes")


@dataclass
class Recording:
    """One recording, ready for prompts."""
    media_id: int
    title: str
    date: str
    duration: str
    language: str
    speakers: str
    lines: List[str]

    @classmethod
    async def load(cls, store, media_id: int) -> "Recording":
        doc = await C.file_doc(store, media_id)
        if not doc:
            raise LookupError(f"no file #{media_id} in the catalogue")
        m = doc["media"]
        lines = await C.transcript_lines(store, media_id)
        if not lines:
            raise LookupError(f"#{media_id} {m['name']} has no transcript")
        import datetime
        date = datetime.datetime.fromtimestamp(m["dated"]).strftime("%Y-%m-%d %H:%M") if m.get("dated") else "unknown"
        spk = [f"{s['voice'] or s['label']} ({(s['seconds'] or 0) / 60:.0f} min)" for s in doc["speakers"]]
        return cls(media_id, m["name"], date, T.hms(m.get("duration")), m.get("language") or "", ", ".join(spk) or "unknown",
                   lines)

    note: str = ""                      # added to the system prompt (e.g. how to cite in a collection)
    extra: Dict[str, Any] = field(default_factory=dict)

    @classmethod
    async def collection(cls, store, cid: int, use_summaries: bool = True) -> "Recording":
        """A collection as one long 'recording': each member under a heading, its lines as [#id @ hh:mm:ss];
        a member with an up-to-date summary is represented by that summary (far fewer tokens)."""
        from . import collect as K
        c = await K.get(store, cid)
        ids = await K.member_ids(store, cid)
        if not ids:
            raise LookupError(f"the collection {c['name']} is empty")
        import datetime
        lines: List[str] = []
        names: Dict[str, float] = {}
        langs: Dict[str, int] = {}
        total = 0.0
        dates = []
        used_summaries = 0
        for mid in ids:
            m = await store._one("SELECT m.name, m.dated, m.duration, r.language, r.updated, r.edited FROM media m "
                                 "LEFT JOIN results r ON r.media_id = m.id WHERE m.id = ?", (mid,))
            when = datetime.datetime.fromtimestamp(m["dated"]).strftime("%Y-%m-%d") if m.get("dated") else "undated"
            if m.get("dated"):
                dates.append(when)
            total += m.get("duration") or 0
            langs[m.get("language") or ""] = langs.get(m.get("language") or "", 0) + 1
            for sp in await store._all("SELECT COALESCE(v.name, sp.label) AS name, sp.seconds FROM speakers sp LEFT JOIN "
                                       "voices v ON v.id = sp.voice_id WHERE sp.media_id = ?", (mid,)):
                names[sp["name"]] = names.get(sp["name"], 0) + (sp["seconds"] or 0)
            head = f"=== [#{mid}] {when} {m['name']} ({T.hms(m.get('duration'))}) ==="
            summary = None
            if use_summaries:
                summary = await store._one(
                    "SELECT content FROM ai_docs WHERE media_id = ? AND workflow = 'summary' AND created >= ? "
                    "ORDER BY created DESC LIMIT 1", (mid, max(m.get("updated") or 0, m.get("edited") or 0) - 5))
            if summary:
                used_summaries += 1
                lines.append(head + " (its summary)")
                lines += [ln for ln in summary["content"].splitlines() if ln.strip()]
                continue
            lines.append(head)
            for ln in await C.transcript_lines(store, mid):
                lines.append(re.sub(r"^\[(\d{2}:\d{2}:\d{2})\]", lambda x: f"[#{mid} @ {x.group(1)}]", ln, count=1))
        span = f"{min(dates)} to {max(dates)}" if dates else "undated"
        spk = ", ".join(f"{n} ({s / 60:.0f} min)" for n, s in sorted(names.items(), key=lambda kv: -kv[1])[:15])
        note = ("These are several recordings of one collection, each under a === [#id] date name === heading. Lines "
                "start with [#id @ hh:mm:ss]: cite moments exactly like that, and whole recordings as [#id]. Some "
                "recordings are given by their summary instead of their lines.")
        return cls(0, c["name"], span, T.hms(total), max(langs, key=langs.get) if langs else "", spk or "unknown",
                   lines, note, {"count": len(ids), "collection": c["name"], "description": c.get("description") or "",
                                 "summaries_used": used_summaries})

    @classmethod
    async def person(cls, store, name: str) -> "Recording":
        """Everything one person said, oldest first, as [#id @ hh:mm:ss] lines (for a profile of them)."""
        from . import people as P
        prof = await P.profile(store, name)
        lines = await P.lines_for_ai(store, name)
        if not lines:
            raise LookupError(f"{name} has no lines in the catalogue")
        st = prof["stats"]
        import datetime
        span = " to ".join(datetime.datetime.fromtimestamp(t).strftime("%Y-%m-%d") for t in (st["first"], st["last"])
                           if t) or "undated"
        note = (f"These are only the lines {prof['voice']['name']} said, across {st['recordings']} recordings, each "
                "starting with [#id @ hh:mm:ss]: cite them exactly like that.")
        return cls(0, prof["voice"]["name"], span, T.hms(st["seconds"]), "", prof["voice"]["name"], lines, note,
                   {"person": prof["voice"]["name"], "count": st["recordings"],
                    "together": ", ".join(t["name"] for t in prof["together"][:8])})

    def values(self) -> Dict[str, Any]:
        return {"title": self.title, "file": self.title, "date": self.date, "duration": self.duration,
                "language": self.language, "speakers": self.speakers, "file_id": self.media_id, **self.extra}

    def text(self) -> str:
        return "\n".join(self.lines)


def chunk_lines(lines: Sequence[str], max_chars: int, overlap: int = 2) -> List[str]:
    """Consecutive chunks of whole lines, each under max_chars, with a little overlap for context."""
    chunks, cur, size = [], [], 0
    for line in lines:
        if cur and size + len(line) + 1 > max_chars:
            chunks.append("\n".join(cur))
            cur = cur[-overlap:] if overlap else []
            size = sum(len(x) + 1 for x in cur)
        cur.append(line[:max_chars])
        size += len(line) + 1
    if cur:
        chunks.append("\n".join(cur))
    return chunks


def progress(emit: Callable[[Dict[str, Any]], None], every: float = 1.0) -> Callable[[str], None]:
    """An on_text for replies nobody reads as they arrive: about once a second, how far along it is."""
    state = {"chars": 0, "at": 0.0}

    def on_text(piece: str) -> None:
        state["chars"] += len(piece)
        now = time.monotonic()
        if now - state["at"] >= every:
            state["at"] = now
            emit({"type": "writing", "words": max(1, state["chars"] // 6)})
    return on_text


class Runner:
    """Runs workflows (synchronously: call it from a thread in async code)."""

    def __init__(self, client: Client, cfg: Any, on_event: Optional[Event] = None):
        self.client, self.cfg = client, cfg
        self.on_event = on_event or (lambda e: None)
        self._budget: Optional[int] = None
        self.calls = 0

    @property
    def budget(self) -> int:
        """Characters of transcript that fit in one call: ai_context_tokens, or the server's smaller context
        (asked once, from the worker thread: the first call of a run)."""
        if self._budget is None:
            self._budget = int(self.client.context_tokens(self.cfg.ai_context_tokens) * CHARS_PER_TOKEN * 0.55)
        return self._budget

    def system(self, wf: Optional[Workflow] = None) -> str:
        base = fill(SYSTEM, {"output_language": self.cfg.ai_output_language or "English"})
        return base + ("\n\n" + wf.system if wf and wf.system else "")

    def call(self, messages: List[Message], label: str, stream: bool = False) -> str:
        self.calls += 1
        self.on_event({"type": "call", "label": label, "n": self.calls})
        on_text = (lambda t: self.on_event({"type": "text", "text": t})) if stream else progress(self.on_event)
        reply = self.client.chat(messages, on_text=on_text, what=label)
        return reply.content.strip()

    def run(self, wf: Workflow, rec: Recording) -> Dict[str, Any]:
        values: Dict[str, Any] = {**rec.values(), "output_language": self.cfg.ai_output_language or "English"}
        system = self.system(wf) + ("\n\n" + rec.note if rec.note else "")
        chunks: Optional[List[str]] = None
        outputs: Dict[str, Any] = {}
        conversation: List[Message] = []
        last = ""
        for n, step in enumerate(wf.steps):
            kind, sid = step["kind"], step["id"]
            final = n == len(wf.steps) - 1
            self.on_event({"type": "step", "id": sid, "kind": kind, "of": len(wf.steps), "n": n + 1})
            if kind == "prompt":
                text = rec.text()
                if "{transcript}" not in step["text"] or len(text) <= self.budget:
                    conversation = [{"role": "system", "content": system},
                                    {"role": "user", "content": fill(step["text"], {**values, **outputs,
                                                                                    "transcript": text,
                                                                                    "previous": last})}]
                    last = self.call(conversation, sid, stream=final)
                    conversation.append({"role": "assistant", "content": last})
                else:  # too long for one call: the same prompt per part, then merged
                    chunks = chunks or chunk_lines(rec.lines, self.budget)
                    parts = []
                    for i, ch in enumerate(chunks):
                        msg = fill(step["text"], {**values, **outputs, "previous": last,
                                                  "transcript": f"(part {i + 1} of {len(chunks)})\n{ch}"})
                        parts.append(self.call([{"role": "system", "content": system},
                                                {"role": "user", "content": msg}], f"{sid} part {i + 1}/{len(chunks)}"))
                    last, conversation = self.reduce(parts, fill(COMBINE, {**values, "parts": "{parts}"}), system, sid,
                                                     final)
            elif kind == "map":
                chunks = chunks or chunk_lines(rec.lines, self.budget)
                parts = []
                feeds_reduce = not final and wf.steps[n + 1]["kind"] == "reduce"
                if len(chunks) == 1 and step.get("skip_single") and feeds_reduce:
                    # it fits in one call: the next step reads the transcript itself (one model call, not two)
                    parts.append("(The whole recording fits in one part, so here is its transcript rather than "
                                 "notes.)\n" + chunks[0])
                for i, ch in enumerate(chunks if not parts else []):
                    msg = fill(step["text"], {**values, **outputs, "chunk": ch, "part": i + 1, "parts": len(chunks),
                                              "previous": last})
                    parts.append(self.call([{"role": "system", "content": system}, {"role": "user", "content": msg}],
                                           f"{sid} part {i + 1}/{len(chunks)}"))
                outputs[sid + "_list"] = parts
                last = ("\n\n".join(parts) if step.get("join") == "plain"
                        else "\n\n".join(f"Part {i + 1} of {len(parts)}:\n{p}" for i, p in enumerate(parts)))
            elif kind == "reduce":
                source = step.get("input") or next((s["id"] for s in reversed(wf.steps[:n]) if s["kind"] == "map"), "")
                items = outputs.get(source + "_list") or [outputs.get(source, last)]
                tmpl = step["text"] if "{" + source + "}" in step["text"] or "{previous}" in step["text"] \
                    else step["text"].rstrip() + "\n\n{" + source + "}"
                tmpl = tmpl.replace("{" + source + "}", "{parts}").replace("{previous}", "{parts}")
                last, conversation = self.reduce(items, fill(tmpl, {**values, **outputs}), system, sid, final)
            elif kind == "ask":
                if not conversation:
                    conversation = [{"role": "system", "content": system},
                                    {"role": "user", "content": f"Recording: {rec.title} ({rec.date}).\n\n{last}"},
                                    {"role": "assistant", "content": "Understood."}]
                conversation.append({"role": "user", "content": fill(step["text"], {**values, **outputs,
                                                                                    "previous": last})})
                last = self.call(conversation, sid, stream=final)
                conversation.append({"role": "assistant", "content": last})
            outputs[sid] = last
        if wf.output == "all":
            content = "\n\n".join(f"## {s.get('title') or s['id']}\n\n{outputs[s['id']]}" for s in wf.steps
                                  if s["kind"] != "map")
        else:
            content = outputs.get(wf.output) or last
        return {"content": content, "outputs": {k: v for k, v in outputs.items() if not k.endswith("_list")},
                "calls": self.calls, "chunks": len(chunks or [None])}

    def reduce(self, items: List[str], template: str, system: str, sid: str, final: bool):
        """Merge parts with the template (its {parts}); in rounds when they don't fit one call."""
        rnd = 0
        while len(items) > 1 and sum(len(x) + 20 for x in items) > self.budget:
            rnd += 1
            groups, cur, size = [], [], 0
            for it in items:
                if cur and size + len(it) > self.budget:
                    groups.append(cur)
                    cur, size = [], 0
                cur.append(it)
                size += len(it) + 20
            groups.append(cur)
            if len(groups) == len(items):  # each part alone is already too big: trim them
                items = [it[: self.budget // max(1, len(items))] for it in items]
                break
            items = [self.call([{"role": "system", "content": system},
                                {"role": "user", "content": template.replace("{parts}", _numbered(g))}],
                               f"{sid} merge {rnd}.{j + 1}") for j, g in enumerate(groups)]
        conversation = [{"role": "system", "content": system},
                        {"role": "user", "content": template.replace("{parts}", _numbered(items))}]
        out = self.call(conversation, sid, stream=final)
        conversation.append({"role": "assistant", "content": out})
        return out, conversation


def _numbered(items: Sequence[str]) -> str:
    if len(items) == 1:
        return items[0]
    return "\n\n".join(f"Part {i + 1} of {len(items)}:\n{x}" for i, x in enumerate(items))


# --------------------------------------------------------------------------- #
# Chat with one recording
# --------------------------------------------------------------------------- #
_STOP = set("the a an and or of to in on at for is are was were be it this that with what who when where how why "
            "did do does about from as by ka ki ke hai hain ko se ne mein main aur ye yeh woh wo kya".split())


def _terms(text: str) -> List[str]:
    return [w for w in re.findall(r"[\w']+", text.lower()) if len(w) > 2 and w not in _STOP]


def context_for(rec: Recording, question: str, budget: int, extra: str = "") -> str:
    """The transcript, or (when it's too long) the parts that best match the question, in time order."""
    text = rec.text()
    if len(text) <= budget:
        return text
    size = max(1500, budget // 6)
    chunks = chunk_lines(rec.lines, size, overlap=1)
    q = set(_terms(question + " " + extra))
    scored = []
    for i, ch in enumerate(chunks):
        words = _terms(ch)
        hits = sum(1 for w in words if w in q or any(w.startswith(t[:5]) for t in q if len(t) >= 5))
        scored.append((hits / (1 + len(words) ** 0.5), i))
    keep, used = set(), 0
    for score, i in sorted(scored, reverse=True):
        if used + len(chunks[i]) > budget:
            continue
        keep.add(i)
        used += len(chunks[i])
    return "\n…\n".join(chunks[i] for i in sorted(keep))


def chat_answer(runner: Runner, rec: Recording, history: List[Message], question: str, summary: str = "",
                stream: bool = True) -> str:
    recent = " ".join(m["content"] for m in history[-4:] if m["role"] == "user")
    ctx = context_for(rec, question, runner.budget - len(summary), recent)
    whole = len(ctx) >= len(rec.text())
    system = runner.system() + (
        f"\n\nRecording #{rec.media_id}: {rec.title} · {rec.date} · {rec.duration} · speakers: {rec.speakers}\n"
        + (f"\nSummary:\n{summary}\n" if summary else "")
        + ("\nTranscript:\n" if whole else "\nThe parts of the transcript that match the question (it's longer):\n")
        + ctx)
    messages: List[Message] = [{"role": "system", "content": system}]
    messages += [{"role": m["role"], "content": m["content"]} for m in history if m["role"] in ("user", "assistant")]
    messages.append({"role": "user", "content": question})
    return runner.call(messages, "chat", stream=stream)


# --------------------------------------------------------------------------- #
# The archive agent
# --------------------------------------------------------------------------- #
def _fn(name: str, description: str, props: Dict[str, Any], required: Sequence[str] = ()) -> Dict[str, Any]:
    return {"type": "function", "function": {"name": name, "description": description, "parameters": {
        "type": "object", "properties": props, "required": list(required)}}}


_FILTERS = {"speaker": {"type": "string", "description": "only when the question names a person: a named voice"},
            "language": {"type": "string", "description": "only when the question asks for a language: "
                                                          "roman-urdu | english | mixed"},
            "year": {"type": "string", "description": "e.g. 2023"}, "month": {"type": "string", "description": "YYYY-MM"},
            "after": {"type": "string", "description": "YYYY-MM-DD"}, "before": {"type": "string", "description": "YYYY-MM-DD"},
            "folder": {"type": "string", "description": "part of the folder path"},
            "collection": {"type": "string", "description": "only when the question names a collection"}}
TOOLS = [
    _fn("search_transcripts", "Search the recordings: transcripts, translations, titles, notes, fields, AI notes. "
        "Words are prefix-matched and all must appear somewhere in a recording; \"quoted phrase\", OR, NOT / -word "
        "and ( ) work, e.g. 'budget (lahore OR karachi) -draft'. Use several searches with synonyms and Roman "
        "Urdu spelling variants (e.g. 'theek OR thik'). Returns files with their best matching lines and "
        "timestamps.",
        {"query": {"type": "string"}, **_FILTERS, "limit": {"type": "integer", "description": "files, max 20"}},
        ["query"]),
    _fn("list_files", "List recordings by metadata (no words needed): speaker, language, dates, folder, length.",
        {**_FILTERS, "min_minutes": {"type": "number"}, "max_minutes": {"type": "number"},
         "sort": {"type": "string", "enum": ["newest", "oldest", "longest", "shortest"]},
         "limit": {"type": "integer", "description": "max 50"}}),
    _fn("read_transcript", "Read a recording's transcript from a time on ('hh:mm:ss' or seconds); long ones come in "
        "pages - call again with the start it gives you to continue.",
        {"file_id": {"type": "integer"}, "start": {"type": "string"}, "max_chars": {"type": "integer"}}, ["file_id"]),
    _fn("file_info", "Facts about one recording: date, length, speakers and any AI notes (summaries) saved for it.",
        {"file_id": {"type": "integer"}}, ["file_id"]),
    _fn("count", "Count recordings grouped by a field, within optional filters (for 'how many' / 'when' questions).",
        {"by": {"type": "string", "enum": ["year", "month", "language", "speaker", "folder", "length", "kind"]},
         **_FILTERS, "query": {"type": "string", "description": "only files containing these words"}}, ["by"]),
    _fn("list_speakers", "The named voices (people) in the archive, with how much each speaks.", {}),
    _fn("graph_search", "Find people, places, organisations, dates and other things in the knowledge graph built "
        "from the recordings, by name (or part of one, or another name of it). Returns ids like e12 (a thing) or v3 "
        "(a person who speaks) to pass to graph_node, graph_neighbours or graph_path.",
        {"name": {"type": "string"}, "limit": {"type": "integer", "description": "max 20"}}, ["name"]),
    _fn("graph_node", "One person or thing of the graph in full: its type, other names, notes, how often and where "
        "it's said (recordings with lines and timestamps, who said it), its connections, and the claims about it.",
        {"id": {"type": "string", "description": "a graph id from graph_search, e.g. e12 or v3"}}, ["id"]),
    _fn("graph_neighbours", "Who and what is connected to a node of the graph (talked with, mentioned, typed "
        "relations like 'works at'), the most connected first; up to 2 hops away.",
        {"id": {"type": "string"}, "hops": {"type": "integer", "description": "1 or 2"},
         "limit": {"type": "integer", "description": "max 40"}}, ["id"]),
    _fn("graph_path", "How two nodes of the graph are connected: the shortest chain of links between them, with "
        "each link's kind.", {"from": {"type": "string"}, "to": {"type": "string"}}, ["from", "to"]),
]
AGENT = ("You answer questions about a private archive of transcribed recordings by using the tools. Search before "
         "answering; read the relevant parts of transcripts to confirm. Search with the words people would have said "
         "(Roman Urdu or English, a few words, spelling variants); leave out filters unless the question asks for "
         "a speaker, language, date or folder. For who or what something is and how people and things connect, "
         "the graph tools help (graph_search, then graph_node, graph_neighbours or graph_path). "
         "Cite every fact as [#<file id> @ hh:mm:ss] "
         "(or [#<file id>] for a whole file). If the archive doesn't hold the answer, say so plainly. "
         "You have at most {max_calls} tool calls.")
DEEP = ("This is a deep search: first plan what to look for; search broadly (several phrasings, names, Roman Urdu "
        "spelling variants, English and Urdu words), narrow by speaker or date when it helps, read the strongest "
        "matches, and cross-check. Keep going until you are confident or out of tool calls. Then give a thorough "
        "answer with the evidence (short quotes with citations).")
FALLBACK = ("Tools (reply with ONE JSON object and nothing else):\n{tools}\n\nTo use a tool: {{\"tool\": \"<name>\", "
            "\"args\": {{...}}}}. When you have the answer: {{\"answer\": \"<your answer with citations>\"}}.")
REPORT = ("Write a report in Markdown that answers the question below for the person who asked it, from the "
          "research notes (tool results) and draft answer. Structure: a title (# ...), **Summary** (3-6 sentences), "
          "**Findings** (bullets, each with citations like [#12 @ 00:03:21]), **Details by recording** (a short "
          "section per relevant recording: what was said, by whom, when, with brief quotes), **Gaps and open "
          "questions**, and **Sources** (list of recordings cited). Use only what the notes support. Write in "
          "{output_language}.\n\nQuestion: {question}\n\nDraft answer:\n{answer}\n\nResearch notes:\n{notes}")


def _time(v: Any) -> Optional[float]:
    if v in (None, ""):
        return None
    if isinstance(v, (int, float)):
        return float(v)
    s = str(v).strip()
    try:
        parts = [float(p) for p in s.split(":")]
    except ValueError:
        return None
    return sum(p * 60 ** i for i, p in enumerate(reversed(parts)))


class Agent:
    def __init__(self, store, client: Client, cfg: Any, on_event: Optional[Event] = None, max_calls: int = 8,
                 deep: bool = False, scope: Optional[Sequence[int]] = None, scope_name: str = ""):
        self.store, self.client, self.cfg = store, client, cfg
        self.scope = set(scope) if scope is not None else None    # only these recordings (a collection)
        self.scope_name = scope_name
        self.on_event = on_event or (lambda e: None)
        self.max_calls, self.deep = max(1, int(max_calls)), deep
        self.notes: List[str] = []
        self.cited: Dict[int, str] = {}
        self.calls = 0
        self.json_mode = False

    async def _filters(self, a: Dict[str, Any]) -> C.Query:
        f: Dict[str, List[str]] = {}
        if a.get("speaker"):
            f["voice"] = [str(a["speaker"])]
        for k in ("language", "year", "month"):
            if a.get(k):
                f[k] = [str(a[k])]

        def num(k):
            try:
                return float(a[k]) if a.get(k) not in (None, "") else None
            except (TypeError, ValueError):
                return None
        ids = None
        if a.get("folder"):
            rows = await self.store._all("SELECT id FROM media WHERE dir LIKE ? LIMIT 20000", (f"%{a['folder']}%",))
            ids = [r["id"] for r in rows] or [-1]
        if a.get("collection"):
            from . import collect as K
            try:
                members = set(await K.member_ids(self.store, await K.resolve(self.store, a["collection"])))
            except LookupError:
                members = set()
            ids = sorted(members & set(ids)) if ids is not None else sorted(members)
            ids = ids or [-1]
        if self.scope is not None:
            ids = sorted(self.scope & set(ids)) if ids is not None else sorted(self.scope)
            ids = ids or [-1]
        return C.Query(str(a.get("query") or ""), f, str(a.get("after") or ""), str(a.get("before") or ""),
                       num("min_minutes"), num("max_minutes"), str(a.get("sort") or ""), media_ids=ids)

    async def _filter_values(self) -> str:
        """What the filters can be set to here (so a wrong guess can be put right)."""
        facets = await C.facet_counts(self.store, C.Query(), ("language", "voice", "year"))
        names = {"language": "language", "voice": "speaker", "year": "year"}
        parts = []
        cols = [r["name"] for r in await self.store._all("SELECT name FROM collections ORDER BY name LIMIT 20")]
        if cols:
            parts.append(f"collection: {', '.join(cols)}")
        for key, label in names.items():
            vals = [str(v["value"]) for v in facets.get(key, {}).get("values", []) if not v.get("auto")][:12]
            if vals:
                parts.append(f"{label}: {', '.join(vals)}")
        return "; ".join(parts) or "none yet"

    async def tool(self, name: str, a: Dict[str, Any]) -> str:
        store = self.store
        if name in ("search_transcripts", "list_files"):
            try:
                limit = int(a.get("limit") or 0)
            except (TypeError, ValueError):
                limit = 0
            used = {k: a[k] for k in _FILTERS if a.get(k) not in (None, "")}
            used.update({k: a[k] for k in ("min_minutes", "max_minutes") if a.get(k) not in (None, "")})
            unfiltered = {k: v for k, v in a.items() if k not in used}
            text = str(a.get("query") or "")
            words = [w for w in text.replace("'", " ").replace("-", " ").split() if w]
            plain = len(words) > 1 and not any(op in text for op in ('"', " OR ", " AND ", " NOT ", "NEAR("))
            # what a small model's search often needs: fewer filters, any of the words rather than all in one line
            tries = [(a, "")]
            if used and name == "search_transcripts":
                tries.append((unfiltered, f"Nothing with {_kv(used)}; without that filter"))
            if plain:
                any_words = " OR ".join(f'"{w}"*' for w in words)
                tries.append(({**a, "query": any_words}, "No line has all of those words; lines with any of them"))
                if used:
                    tries.append(({**unfiltered, "query": any_words}, f"No line has all of those words, and nothing "
                                                                     f"with {_kv(used)}; lines with any of the words, "
                                                                     f"without that filter"))
            res, lead = {"results": []}, ""
            for args, why in tries:
                q = await self._filters(args)
                q.per_page = max(1, min(limit or (8 if name == "search_transcripts" else 20),
                                        20 if name == "search_transcripts" else 50))
                res = await C.search(store, q, facets=False, snippets=4)
                if res["results"]:
                    lead = why
                    break
            if not res["results"]:
                if used:
                    values = await self._filter_values()
                    if name == "list_files":
                        return f"no recordings with {_kv(used)}. Values in the archive: {values}"
                    return (f"no matching recordings, with {_kv(used)} or without it. Try other words or spellings "
                            f"(Roman Urdu is spelled many ways). Values in the archive: {values}")
                return ("no matching recordings. Try other words or spellings (Roman Urdu is spelled many ways), "
                        "or fewer words")
            if lead and used:
                lead += f" (values in the archive: {await self._filter_values()})"
            lead = lead + ":\n" if lead else ""
            out = [f"{lead}{res['total']} recording(s){' match' if q.q else ''}; showing {len(res['results'])}:"]
            for r in res["results"]:
                when = _date(r.get("dated"))
                out.append(f"#{r['id']} {r['name']} · {when} · {T.hms(r.get('duration'))} · "
                           f"{', '.join(r['voices']) or 'speakers unnamed'}" + (f" · {r.get('hits')} matching lines" if q.q else ""))
                for sn in r["snippets"]:
                    txt = re.sub(r"</?mark>", "**", sn["html"])
                    out.append(f"   [{T.hms(sn['t0'])}] {sn['speaker'] or ''}: {_unescape(txt)}")
            return "\n".join(out)
        if name == "read_transcript":
            fid = int(a["file_id"])
            start = _time(a.get("start"))
            limit = max(500, min(int(a.get("max_chars") or 6000), 12000))
            lines = await C.transcript_lines(store, fid, start=start)
            if not lines:
                return f"#{fid}: no transcript" + (" after that time" if start else "")
            out, used = [], 0
            for ln in lines:
                if used + len(ln) > limit and out:
                    nxt = ln[1:9]
                    out.append(f"… continues at [{nxt}] (read_transcript file_id={fid} start={nxt})")
                    break
                out.append(ln)
                used += len(ln) + 1
            m = await store._one("SELECT name FROM media WHERE id = ?", (fid,))
            self.cited.setdefault(fid, m["name"] if m else str(fid))
            return f"#{fid} {m['name'] if m else ''}\n" + "\n".join(out)
        if name == "file_info":
            fid = int(a["file_id"])
            doc = await C.file_doc(store, fid)
            if not doc:
                return f"no file #{fid}"
            m = doc["media"]
            spk = ", ".join(f"{s['voice'] or s['label']} {(s['seconds'] or 0) / 60:.1f} min" for s in doc["speakers"])
            notes = await store._all("SELECT title, content FROM ai_docs WHERE media_id = ? ORDER BY created DESC LIMIT 2",
                                     (fid,))
            out = [f"#{fid} {m['name']} · {_date(m.get('dated'))} · {T.hms(m.get('duration'))} · {m.get('language') or ''}",
                   f"folder: {m.get('dir')}", f"speakers: {spk or 'none indexed'}", f"lines: {len(doc['segments'])}"]
            for n in notes:
                out.append(f"AI note '{n['title']}':\n{(n['content'] or '')[:3000]}")
            return "\n".join(out)
        if name == "count":
            q = await self._filters(a)
            by = {"speaker": "voice"}.get(a.get("by"), a.get("by"))
            if by not in C.FACETS:
                return f"can't count by {a.get('by')}"
            facets = await C.facet_counts(store, q, [by])
            vals = facets[by]["values"]
            total = (await C.search(store, q, facets=False, snippets=0))["total"]
            return f"{total} recording(s) in all; by {a.get('by')}:\n" + "\n".join(
                f"  {v['value']}: {v['count']}" for v in vals) if vals else f"{total} recording(s); nothing to group"
        if name == "list_speakers":
            vs = await store.voices()
            named = [v for v in vs if not v.get("auto")]
            return "\n".join(f"{v['name']}: {v['files']} recordings, {v['minutes']} min" for v in named) \
                or "no named voices yet (speakers are 'Unknown N' until someone names them)"
        if name.startswith("graph_"):
            return await self._graph_tool(name, a)
        return f"unknown tool {name}"

    async def _graph_tool(self, name: str, a: Dict[str, Any]) -> str:
        """The knowledge graph, for questions about who and what (and how they connect) rather than what was said."""
        from . import graph as G, graph_ops as GO
        store = self.store
        if name == "graph_search":
            hits = await G.search(store, str(a.get("name") or ""), max(1, min(int(a.get("limit") or 10), 20)))
            if not hits:
                return "nothing in the graph by that name (try part of it, or another spelling)"
            return "\n".join(f"{('v' + str(h['voice_id'])) if h.get('voice_id') else ('e' + str(h['id']))} {h['name']} "
                             f"({h.get('type') or '?'}), said {h.get('mentions') or 0}x" for h in hits)
        nid = str(a.get("id") or a.get("from") or "").strip()
        if name == "graph_node":
            try:
                info = await G.node(store, nid)
            except (LookupError, ValueError):
                return f"no node {nid} (graph_search finds ids)"
            d = info if info.get("kind") == "entity" else info.get("person")
            out = []
            if info.get("kind") == "voice":
                v = info["voice"]
                out.append(f"{nid} {v['name']}: a person who speaks in {v['recordings']} recording(s)")
                out += [f"  talks with {t['name']} ({t['n']}x)" for t in info.get("talks_with", [])[:12]]
                out += [f"  mentions {m['name']} ({m['type']}, {m['n']}x)" for m in info.get("mentions", [])[:15]]
            if d:
                e = d["entity"]
                out.append(f"{e['name']} ({e['type']}): said {d['mentions']}x in {d['recordings']} recording(s)"
                           + (f"; also called {', '.join(x['alias'] for x in d['aliases'][:6])}" if d["aliases"] else "")
                           + (f"; notes: {e['notes']}" if e.get("notes") else "")
                           + (f"; {e['description']}" if e.get("description") else ""))
                for r in d["relations"][:20]:
                    if not r["hidden"]:
                        arrow = f"{e['name']} {r['type']} {r['other_name']}" if r["src"] == e["id"] else \
                            f"{r['other_name']} {r['type']} {e['name']}"
                        out.append(f"  {arrow} ({r['n']} line(s))")
                for f in d["files"][:8]:
                    self.cited.setdefault(f["media_id"], f["name"])
                    for it in f["items"][:3]:
                        if it["idx"] >= 0:
                            out.append(f"  [#{f['media_id']} @ {T.hms(it['t'] or 0)}] {it['said_by'] or ''}: {it['line'] or it['quote']}")
                claims = await store._all("SELECT claim, status, media_id, t FROM kg_claims WHERE subject_id = ? OR object_id = ? "
                                          "LIMIT 12", (e["id"], e["id"]))
                for c in claims:
                    out.append(f"  claim ({c['status']}): {c['claim']} [#{c['media_id']} @ {T.hms(c['t'] or 0)}]")
            return "\n".join(out) or f"{nid}: nothing more is known"
        if name == "graph_neighbours":
            hops = 2 if int(a.get("hops") or 1) >= 2 else 1
            limit = max(1, min(int(a.get("limit") or 25), 40))
            g = await G.view(store, "all", min_links=1, limit=20000)
            names = {n["id"]: n for n in g["nodes"]}
            if nid not in names:
                return f"{nid} isn't on the graph's map (graph_search finds ids)"
            near = GO.neighbourhood(g["edges"], nid, hops)
            ranked = sorted((x for x in near if x != nid), key=lambda x: -(names[x].get("links") or 0))[:limit]
            kinds = {}
            for e in g["edges"]:
                if nid in (e["source"], e["target"]):
                    other = e["target"] if e["source"] == nid else e["source"]
                    kinds.setdefault(other, []).append(e["label"])
            return "\n".join(f"{x} {names[x]['name']} ({names[x]['type']})" + (f": {', '.join(sorted(set(kinds[x])))}"
                                                                                if x in kinds else " (2 hops)")
                             for x in ranked) or "no connections"
        if name == "graph_path":
            to = str(a.get("to") or "").strip()
            try:
                p = await GO.path_between(store, nid, to)
            except (LookupError, ValueError) as e:
                return str(e)
            if not p.get("found"):
                return f"no chain of links joins {nid} and {to}"
            out = [p["nodes"][0]["name"]]
            for n, e in zip(p["nodes"][1:], p["edges"]):
                ev = e.get("evidence") or []
                where = f" [#{ev[0]['media_id']} @ {T.hms(ev[0].get('t') or 0)}]" if ev and ev[0].get("media_id") else ""
                out.append(f"--{e.get('label') or e.get('kind')}{where}--> {n['name']}")
            return " ".join(out)
        return f"unknown tool {name}"

    def _writing(self) -> Callable[[str], None]:
        """Progress from the worker thread, handed to the event loop's thread."""
        loop = asyncio.get_running_loop()
        return progress(lambda ev: loop.call_soon_threadsafe(self.on_event, ev))

    async def _model(self, messages: List[Message], tools: bool) -> Any:
        writing = self._writing()

        def call():
            self._fit(messages)
            return self.client.chat(messages, TOOLS if tools and not self.json_mode else None, writing)
        return await asyncio.to_thread(call)

    def _fit(self, messages: List[Message]) -> None:
        """Keep the conversation inside the model's context: the oldest tool results shrink first (the
        notes for the report keep them whole). Otherwise a server cuts the start, instructions included."""
        limit = int(self.client.context_tokens(self.cfg.ai_context_tokens) * CHARS_PER_TOKEN * 0.7)
        total = sum(len(m.get("content") or "") for m in messages)
        for m in messages[1:-2]:
            if total <= limit:
                break
            content = m.get("content") or ""
            result = m["role"] == "tool" or (self.json_mode and m["role"] == "user" and content.startswith("Result of"))
            if result and len(content) > 700:
                m["content"] = content[:600] + "\n… (shortened to make room; you have seen this result)"
                total -= len(content) - len(m["content"])

    async def run(self, question: str, history: Optional[List[Message]] = None) -> Dict[str, Any]:
        sys_prompt = fill(AGENT, {"max_calls": self.max_calls}) + ("\n\n" + DEEP if self.deep else "")
        sys_prompt += "\n\n" + fill(SYSTEM, {"output_language": self.cfg.ai_output_language or "English"})
        if self.scope is not None:
            sys_prompt += (f"\n\nThis conversation is about the collection \"{self.scope_name}\" ({len(self.scope)} "
                           f"recordings): every search and listing is already limited to it.")
        messages: List[Message] = [{"role": "system", "content": sys_prompt}]
        messages += [m for m in (history or []) if m["role"] in ("user", "assistant") and m.get("content")]
        messages.append({"role": "user", "content": question})
        answer = ""
        steps = 0
        while True:
            steps += 1
            if self.calls >= self.max_calls:
                messages.append({"role": "user", "content": f"You have used all {self.max_calls} tool calls. Write "
                                 "your final answer now from what you found, with citations."})
                reply = await self._model(messages, tools=False)
                answer = reply.content.strip() if not self.json_mode else _json_answer(reply.content)
                break
            try:
                reply = await self._model(messages, tools=True)
            except LLMError as e:
                if e.tools_unsupported and not self.json_mode:
                    self.json_mode = True
                    self.on_event({"type": "note", "text": "this model has no tool calling; using JSON replies"})
                    messages[0]["content"] += "\n\n" + fill(FALLBACK, {"tools": _tool_list()})
                    continue
                raise
            if self.json_mode:
                act = _json_action(reply.content)
                if act is None or "answer" in act:
                    answer = (act or {}).get("answer") or reply.content.strip()
                    break
                calls = [{"id": f"j{self.calls}", "name": act.get("tool", ""), "arguments": act.get("args") or {}}]
                messages.append({"role": "assistant", "content": reply.content})
            else:
                if not reply.tool_calls:
                    answer = reply.content.strip()
                    break
                calls = reply.tool_calls
                messages.append(reply.message())
                if reply.content.strip():
                    self.on_event({"type": "thinking", "text": reply.content.strip()})
            for call in calls:
                if self.calls >= self.max_calls:
                    result = "not run: no tool calls left"
                else:
                    self.calls += 1
                    self.on_event({"type": "tool", "name": call["name"], "args": call["arguments"], "n": self.calls,
                                   "of": self.max_calls})
                    try:
                        result = await self.tool(call["name"], call["arguments"])
                    except Exception as e:
                        result = f"error: {type(e).__name__}: {e}"
                    self.notes.append(f"### {call['name']} {json.dumps(call['arguments'], ensure_ascii=False)}\n{result}")
                    self.on_event({"type": "result", "name": call["name"], "text": result[:4000]})
                if self.json_mode:
                    messages.append({"role": "user", "content": f"Result of {call['name']}:\n{result}"})
                else:
                    messages.append({"role": "tool", "tool_call_id": call["id"], "content": result})
        for fid in {int(m.group(1)) for m in CITE.finditer(answer)}:
            if fid not in self.cited:
                row = await self.store._one("SELECT name FROM media WHERE id = ?", (fid,))
                if row:
                    self.cited[fid] = row["name"]
        self.on_event({"type": "answer", "text": answer})
        return {"answer": answer, "tool_calls": self.calls, "sources": [{"id": k, "name": v} for k, v in self.cited.items()],
                "json_mode": self.json_mode}

    async def report(self, question: str, result: Dict[str, Any]) -> str:
        context = await asyncio.to_thread(self.client.context_tokens, self.cfg.ai_context_tokens)
        budget = int(context * CHARS_PER_TOKEN * 0.6)
        notes = "\n\n".join(self.notes)
        if len(notes) > budget:
            notes = notes[:budget] + "\n… (notes cut)"
        prompt = fill(REPORT, {"question": question, "answer": result.get("answer", ""), "notes": notes,
                               "output_language": self.cfg.ai_output_language or "English"})
        self.on_event({"type": "call", "label": "report"})
        reply = await asyncio.to_thread(self.client.chat, [{"role": "system", "content": fill(
            SYSTEM, {"output_language": self.cfg.ai_output_language or "English"})}, {"role": "user", "content": prompt}],
            None, self._writing(), max(self.cfg.ai_max_tokens, 3000))
        return reply.content.strip()


def _kv(d: Dict[str, Any]) -> str:
    return ", ".join(f"{k}={v}" for k, v in d.items())


def _tool_list() -> str:
    lines = []
    for t in TOOLS:
        f = t["function"]
        args = ", ".join(f"{k}{'*' if k in f['parameters'].get('required', []) else ''}"
                         for k in f["parameters"]["properties"])
        lines.append(f"- {f['name']}({args}): {f['description']}")
    return "\n".join(lines)


def _json_action(text: str) -> Optional[Dict[str, Any]]:
    """The first JSON object in a reply (models wrap them in prose or code fences)."""
    text = text.strip()
    for m in re.finditer(r"\{", text):
        depth = 0
        for j in range(m.start(), len(text)):
            depth += {"{": 1, "}": -1}.get(text[j], 0)
            if depth == 0:
                try:
                    v = json.loads(text[m.start():j + 1])
                    if isinstance(v, dict) and ("tool" in v or "answer" in v):
                        return v
                except ValueError:
                    pass
                break
    return None


def _json_answer(text: str) -> str:
    act = _json_action(text)
    return (act or {}).get("answer") or text.strip()


def _date(ts: Optional[float]) -> str:
    import datetime
    return datetime.datetime.fromtimestamp(ts).strftime("%Y-%m-%d") if ts else "date unknown"


def _unescape(s: str) -> str:
    import html
    return html.unescape(s)


def linkify(md: str) -> str:
    """[#12 @ 00:03:21] -> a markdown link into the web viewer (used in exported reports)."""
    def sub(m):
        t = m.group(2)
        secs = int(_time(t) or 0) if t else None
        return f"[#{m.group(1)}{' @ ' + t if t else ''}](/#/file/{m.group(1)}{'?t=' + str(secs) if secs is not None else ''})"
    return CITE.sub(sub, md)


# --------------------------------------------------------------------------- #
# Fixing what speech recognition got wrong
# --------------------------------------------------------------------------- #
FIX = ("You correct mistakes that automatic speech recognition made in lines of a recorded conversation. Fix "
       "misheard words and names using the context and the people's names ({speakers}); fix obvious spelling and "
       "punctuation. Keep each line's meaning, wording and style: don't summarise, add or drop anything, keep fillers "
       "and repetitions that were said. {language_rule} {instructions}\n\n"
       "You get a JSON list of lines; those with \"context\": true are only there to help you understand. Reply with "
       "JSON only: {{\"lines\": [{{\"i\": <the line's i>, \"text\": \"<the corrected line>\"}}]}} for every other line, "
       "in order, changed or not.")
LANGUAGE_RULES = {
    "same": "Keep every line in the language and script it is in (Roman Urdu stays Roman Urdu in Latin letters, "
            "English stays English); don't translate. Use common Roman Urdu spellings.",
    "roman-urdu": "Write every line in Roman Urdu (Urdu in Latin letters), with common spellings.",
    "urdu": "Write every line in Urdu script.",
    "english": "Write every line in English: translate where needed, keeping what was meant.",
}


def _json_obj(text: str) -> Dict[str, Any]:
    t = re.sub(r"^```(?:json)?\s*|\s*```$", "", (text or "").strip(), flags=re.S)
    start, end = t.find("{"), t.rfind("}")
    if start < 0 or end <= start:
        raise ValueError("the model didn't reply with JSON")
    return json.loads(t[start:end + 1])


def fix_lines(client: Client, cfg: Any, rows: Sequence[Dict[str, Any]], language: str = "same",
              instructions: str = "", speakers: str = "", on_event: Optional[Event] = None,
              chunk: int = 40, context: int = 3) -> List[Dict[str, Any]]:
    """Proposed corrections for transcript lines ({idx, speaker, text, t0}): [{idx, old, new}] for lines the model
    changed. Nothing is applied here."""
    emit = on_event or (lambda e: None)
    rule = LANGUAGE_RULES.get((language or "same").lower(), f"Write every line in {language}.")
    system = fill(FIX, {"speakers": speakers or "unknown", "language_rule": rule,
                        "instructions": (instructions or "").strip()})
    out: List[Dict[str, Any]] = []
    rows = list(rows)
    calls = 0
    for start in range(0, len(rows), chunk):
        part = rows[start:start + chunk]
        before, after = rows[max(0, start - context):start], rows[start + chunk:start + chunk + context]
        payload = ([{"i": r["idx"], "who": r.get("speaker") or "", "text": r["text"], "context": True} for r in before]
                   + [{"i": r["idx"], "who": r.get("speaker") or "", "text": r["text"]} for r in part]
                   + [{"i": r["idx"], "who": r.get("speaker") or "", "text": r["text"], "context": True} for r in after])
        size = sum(len(r["text"]) for r in part)
        calls += 1
        emit({"type": "call", "label": f"lines {start + 1}-{start + len(part)} of {len(rows)}", "n": calls})
        reply = client.chat([{"role": "system", "content": system},
                             {"role": "user", "content": json.dumps(payload, ensure_ascii=False)}],
                            on_text=progress(emit), max_tokens=min(16000, max(cfg.ai_max_tokens, int(size / 2.5) + 400)),
                            what=f"lines {start + 1}-{start + len(part)} of {len(rows)}")
        try:
            data = _json_obj(reply.content)
        except ValueError as e:
            raise RuntimeError(f"{e}: {reply.content[:200]!r}") from None
        got = {}
        for x in data.get("lines", []) if isinstance(data, dict) else []:
            try:
                got[int(x["i"])] = " ".join(str(x.get("text", "")).split())
            except (KeyError, TypeError, ValueError):
                continue
        for r in part:
            new = got.get(r["idx"])
            if new and new != r["text"]:
                out.append({"idx": r["idx"], "t0": r.get("t0"), "speaker": r.get("speaker"), "old": r["text"], "new": new})
        emit({"type": "progress", "done": start + len(part), "total": len(rows)})
    return out
