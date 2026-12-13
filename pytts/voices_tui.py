"""`pytts voices`: browse the catalogue's voices in the terminal, listen to them, and name, rename,
merge or forget them.

  left    your voices, then "Unknown N" (the same person across files, grouped by pytts: listen, then
          rename to name them), plus (unnamed) and (all)  right  their speakers, one per file
  p play the highlighted speaker (or voice); p again / ] the next sample, [ the previous · s stop
  n name speaker(s) (marked with space, else the
  e rename / merge a voice · x unname speaker / forget      highlighted one) · f speakers that sound like
  a voice · a auto-name matching unnamed speakers           this one · / filter by file · r reload · q quit
"""

import asyncio
import tempfile
from pathlib import Path
from typing import Any, Dict, List, Optional

from textual import work
from textual.app import App, ComposeResult
from textual.binding import Binding
from textual.containers import Horizontal, Vertical
from textual.coordinate import Coordinate
from textual.screen import ModalScreen
from textual.widgets import DataTable, Footer, Header, Input, Label, Static

from .listen import Player, make_sample, plan, sources, title
from .text import hms

UNNAMED, ALL = "__unnamed__", "__all__"
SUGGEST_SIM = 0.45   # show a name suggestion from this similarity
AUTO_SIM = 0.65      # auto-name from this similarity


class Prompt(ModalScreen):
    BINDINGS = [Binding("escape", "cancel", "Cancel")]

    def __init__(self, title: str, value: str = ""):
        super().__init__()
        self.title_text, self.value = title, value

    def compose(self) -> ComposeResult:
        with Vertical(id="dialog"):
            yield Label(self.title_text)
            yield Input(value=self.value, id="answer")
            yield Label("Enter to confirm · Esc to cancel", classes="hint")

    def on_input_submitted(self, event: Input.Submitted) -> None:
        self.dismiss(event.value.strip() or None)

    def action_cancel(self) -> None:
        self.dismiss(None)


class Confirm(ModalScreen):
    BINDINGS = [Binding("y", "yes", "Yes"), Binding("n", "no", "No"), Binding("escape", "no", "No")]

    def __init__(self, question: str):
        super().__init__()
        self.question = question

    def compose(self) -> ComposeResult:
        with Vertical(id="dialog"):
            yield Label(self.question)
            yield Label("y = yes · n / Esc = no", classes="hint")

    def action_yes(self) -> None:
        self.dismiss(True)

    def action_no(self) -> None:
        self.dismiss(False)


class VoicesApp(App):
    TITLE = "pytts voices"
    CSS = """
    #body { height: 1fr; }
    #voices { width: 42; border-right: solid $accent; }
    #speakers { width: 1fr; }
    #detail { height: 8; border-top: solid $accent; padding: 0 1; }
    #dialog { width: 72; height: auto; border: thick $accent; background: $surface; padding: 1 2; }
    Prompt, Confirm { align: center middle; }
    .hint { color: $text-muted; }
    """
    BINDINGS = [
        Binding("p", "play", "Play/next"), Binding("right_square_bracket", "next_sample", "Next"),
        Binding("left_square_bracket", "prev_sample", "Prev"), Binding("s", "stop", "Stop"),
        Binding("n", "name", "Name"),
        Binding("e", "rename", "Rename"), Binding("x", "remove", "Unname/Forget"), Binding("f", "similar", "Similar"),
        Binding("a", "auto", "Auto-name"), Binding("space", "mark", "Mark"), Binding("slash", "filter", "Filter"),
        Binding("r", "reload", "Reload"), Binding("q", "quit", "Quit"),
    ]

    def __init__(self, db: str, seconds: float = 12.0):
        super().__init__()
        self.db_path, self.seconds = db, seconds
        self.store = None
        self.player = Player()
        self.tmp = tempfile.TemporaryDirectory(prefix="pytts_voices_")
        self.view: str = UNNAMED          # UNNAMED | ALL | a voice name | "similar"
        self.similar_title = ""
        self.rows: Dict[str, Dict[str, Any]] = {}
        self.marked: set = set()
        self.path_filter = ""
        self.cents: Dict[int, Any] = {}   # speaker id -> centroid
        self.voice_cents: Dict[str, Any] = {}
        self.first_load = True
        self.samples: List[Dict[str, Any]] = []  # what the play keys step through
        self.sample_i = -1
        self.sample_key = ""

    # ------------------------------------------------------------------ layout
    def compose(self) -> ComposeResult:
        yield Header()
        with Horizontal(id="body"):
            yield DataTable(id="voices", cursor_type="row", zebra_stripes=True)
            yield DataTable(id="speakers", cursor_type="row", zebra_stripes=True)
        yield Static("", id="detail")
        yield Footer()

    async def on_mount(self) -> None:
        from .store import Store
        self.store = await Store(self.db_path).open()
        self.sub_title = self.db_path
        v = self.query_one("#voices", DataTable)
        v.add_column("Voice", key="name")
        v.add_column("Spk", key="speakers")
        v.add_column("Files", key="files")
        v.add_column("Min", key="minutes")
        s = self.query_one("#speakers", DataTable)
        for label, key in (("", "mark"), ("#", "id"), ("Spk", "label"), ("Min", "min"), ("Turns", "turns"),
                           ("Voice", "voice"), ("Match", "match"), ("File", "file")):
            s.add_column(label, key=key)
        await self.reload()

    async def on_unmount(self) -> None:
        self.player.stop()
        if self.store is not None:
            await self.store.close()
        self.tmp.cleanup()

    # ------------------------------------------------------------------ data
    async def reload(self, keep_voice: bool = True) -> None:
        import numpy as np
        from .store import _vec
        rows, mat = await self.store.centroids()
        self.cents = {r["id"]: mat[i] for i, r in enumerate(rows)}
        voices = await self.store.voices()
        self.voice_cents = {}
        for v in voices:
            full = await self.store.voice(v["name"])
            if full and full.get("centroid") is not None:
                c = _vec(full["centroid"])
                self.voice_cents[v["name"]] = c / max(float(np.linalg.norm(c)), 1e-9)
        table = self.query_one("#voices", DataTable)
        table.clear()
        unnamed = sum(1 for r in rows if r["voice"] is None)
        table.add_row("(unnamed)", str(unnamed), "", "", key=UNNAMED)
        table.add_row("(all speakers)", str(len(rows)), "", "", key=ALL)
        from rich.text import Text
        for v in voices:
            label = Text(v["name"], style="dim italic") if v.get("auto") else v["name"]
            table.add_row(label, str(v["speakers"]), str(v["files"]), f"{v['minutes']:.1f}", key=v["name"])
        if self.first_load:  # open on the first Unknown voice (the ones waiting for a name), else the first
            self.first_load = False
            auto = [v["name"] for v in voices if v.get("auto")]
            self.view = auto[0] if auto else (voices[0]["name"] if voices else UNNAMED)
        elif keep_voice and self.view not in (UNNAMED, ALL, "similar") and self.view not in self.voice_cents:
            self.view = UNNAMED
        keys = [UNNAMED, ALL] + [v["name"] for v in voices]
        if self.view in keys:
            table.move_cursor(row=keys.index(self.view))
        await self.show_speakers()

    async def show_speakers(self, similar: Optional[List[Dict[str, Any]]] = None) -> None:
        table = self.query_one("#speakers", DataTable)
        table.clear()
        self.rows = {}
        if similar is not None:
            rows = similar
        elif self.view == UNNAMED:
            rows = await self.store.speakers(unnamed=True)
        elif self.view == ALL:
            rows = await self.store.speakers()
        else:
            rows = await self.store.speakers(voice=self.view)
        if self.path_filter:
            rows = [r for r in rows if self.path_filter.lower() in r["path"].lower()]
        for r in rows:
            key = str(r["id"])
            self.rows[key] = r
            table.add_row("●" if r["id"] in self.marked else "", str(r["id"]), r["label"],
                          f"{(r['seconds'] or 0) / 60:.1f}", str(r["turns"] or 0), r["voice"] or "",
                          self.match_text(r), Path(r["path"]).name, key=key)
        what = self.similar_title if similar is not None else {UNNAMED: "unnamed speakers", ALL: "all speakers"}.get(
            self.view, f"voice {self.view!r}")
        self.sub_title = f"{what} · {len(rows)} shown" + (f" · filter {self.path_filter!r}" if self.path_filter else "")
        await self.show_detail()

    def match_text(self, r: Dict[str, Any]) -> str:
        if "similarity" in r:
            return f"{r['similarity']:.2f}"
        c = self.cents.get(r["id"])
        if c is None or not self.voice_cents:
            return ""
        if self.view not in (UNNAMED, ALL) and self.view in self.voice_cents:
            return f"{float(self.voice_cents[self.view] @ c):.2f}"
        if r["voice"]:
            return ""
        name, sim = max(((n, float(v @ c)) for n, v in self.voice_cents.items()), key=lambda t: t[1])
        return f"{name}? {sim:.2f}" if sim >= SUGGEST_SIM else ""

    def suggestion(self, r: Dict[str, Any]) -> str:
        c = self.cents.get(r["id"])
        if c is None or not self.voice_cents:
            return ""
        name, sim = max(((n, float(v @ c)) for n, v in self.voice_cents.items()), key=lambda t: t[1])
        return name if sim >= SUGGEST_SIM else ""

    def current_speaker(self) -> Optional[Dict[str, Any]]:
        table = self.query_one("#speakers", DataTable)
        if not table.row_count:
            return None
        try:
            key = table.coordinate_to_cell_key(Coordinate(table.cursor_row, 0)).row_key.value
        except Exception:
            return None
        return self.rows.get(key)

    def current_voice(self) -> Optional[str]:
        table = self.query_one("#voices", DataTable)
        try:
            key = table.coordinate_to_cell_key(Coordinate(table.cursor_row, 0)).row_key.value
        except Exception:
            return None
        return None if key in (UNNAMED, ALL) else key

    def targets(self) -> List[int]:
        if self.marked:
            return sorted(self.marked)
        r = self.current_speaker()
        return [r["id"]] if r else []

    async def show_detail(self) -> None:
        r = self.current_speaker()
        detail = self.query_one("#detail", Static)
        if r is None:
            detail.update("no speakers here" + ("" if self.view != UNNAMED else " (every speaker is named)"))
            return
        sp = await self.store.speaker_by_id(r["id"])
        segs = [s for s in await self.store.segments(sp["media_id"]) if s["speaker"] == sp["label"]][:4]
        lines = [f"#{sp['id']} {sp['label']}{' · ' + sp['voice'] if sp['voice'] else ''} · "
                 f"{(sp['seconds'] or 0) / 60:.1f} min · {sp['turns'] or 0} turns · {sp['path']}"]
        lines += [f"  [{hms(s['t0'])}] {s['text'][:110]}" for s in segs]
        if self.marked:
            lines.append(f"  {len(self.marked)} marked")
        detail.update("\n".join(lines))

    # ------------------------------------------------------------------ events
    async def on_data_table_row_highlighted(self, event: DataTable.RowHighlighted) -> None:
        if event.data_table.id == "voices" and event.row_key is not None:
            key = event.row_key.value
            if key != self.view:
                self.view = key
                await self.show_speakers()
        elif event.data_table.id == "speakers":
            await self.show_detail()

    # ------------------------------------------------------------------ actions
    def play_target(self) -> Optional[str]:
        """The voice (left side focused) or speaker (right side) the play keys act on."""
        if self.focused is self.query_one("#voices", DataTable):
            voice = self.current_voice()
            if voice:
                return voice
        r = self.current_speaker()
        return str(r["id"]) if r else None

    @work(exclusive=True, group="play")
    async def step_sample(self, step: int) -> None:
        """Play a sample of the target: the first one when the target is new, else move `step` along."""
        ref = self.play_target()
        if ref is None:
            self.notify("nothing to play here", severity="warning")
            return
        try:
            if ref != self.sample_key or not self.samples:
                self.samples = plan(await sources(self.store, ref), self.seconds)
                self.sample_key, self.sample_i = ref, -1 if step >= 0 else 1  # a new target starts at sample 1
            if not self.samples:
                raise LookupError("no speech stored for it")
            self.sample_i = (self.sample_i + (step or 1)) % len(self.samples)
            smp = self.samples[self.sample_i]
            wav = str(Path(self.tmp.name) / f"sample_{smp['speaker']['id']}_{self.sample_i}.wav")
            secs = await asyncio.to_thread(make_sample, smp["speaker"]["path"], smp["turns"], wav, self.seconds,
                                           True)
            self.player.play(wav)
            self.notify(f"▶ {title(smp['speaker'])} · sample {self.sample_i + 1}/{len(self.samples)} ({secs:.0f}s)"
                        " · p or ] next · [ previous · s stop")
        except Exception as e:
            self.notify(f"can't play: {e}", severity="error")

    def action_play(self) -> None:
        self.step_sample(1)

    def action_next_sample(self) -> None:
        self.step_sample(1)

    def action_prev_sample(self) -> None:
        self.step_sample(-1)

    def action_stop(self) -> None:
        self.player.stop()

    async def action_mark(self) -> None:
        r = self.current_speaker()
        if r is None:
            return
        self.marked.symmetric_difference_update({r["id"]})
        table = self.query_one("#speakers", DataTable)
        table.update_cell(str(r["id"]), "mark", "●" if r["id"] in self.marked else "")
        table.action_cursor_down()
        await self.show_detail()

    @work(exclusive=True, group="edit")
    async def action_name(self) -> None:
        ids = self.targets()
        if not ids:
            self.notify("highlight (or mark with space) the speakers to name", severity="warning")
            return
        first = self.rows.get(str(ids[0])) or {}
        default = first.get("voice") or self.suggestion(first) if first else ""
        if self.view not in (UNNAMED, ALL, "similar") and not default:
            default = self.view
        name = await self.push_screen_wait(Prompt(f"Name for {len(ids)} speaker{'s' * (len(ids) != 1)}:",
                                                  default or ""))
        if not name:
            return
        await self.store.name_speakers(name, ids)
        self.marked.clear()
        self.notify(f"named {len(ids)} speaker{'s' * (len(ids) != 1)} {name!r}")
        await self.reload()

    @work(exclusive=True, group="edit")
    async def action_rename(self) -> None:
        voice = self.current_voice() or (self.view if self.view not in (UNNAMED, ALL, "similar") else None)
        if not voice:
            self.notify("pick a named voice on the left to rename", severity="warning")
            return
        new = await self.push_screen_wait(Prompt(f"Rename {voice!r} to (an existing name merges them):", voice))
        if not new or new == voice:
            return
        how = await self.store.rename_voice(voice, new)
        self.view = new
        self.notify(f"{how} {voice!r} → {new!r}")
        await self.reload()

    @work(exclusive=True, group="edit")
    async def action_remove(self) -> None:
        voices_focused = self.focused is self.query_one("#voices", DataTable)
        voice = self.current_voice() if voices_focused else None
        if voice:
            n = len(await self.store.speakers(voice=voice))
            if await self.push_screen_wait(Confirm(f"Forget the name {voice!r}? Its {n} speaker{'s' * (n != 1)} "
                                                   "stay in the catalogue, unnamed.")):
                await self.store.delete_voice(voice)
                self.view = UNNAMED
                self.notify(f"forgot {voice!r}")
                await self.reload()
            return
        ids = [i for i in self.targets() if (self.rows.get(str(i)) or {}).get("voice")]
        if not ids:
            self.notify("nothing named to unname here", severity="warning")
            return
        if await self.push_screen_wait(Confirm(f"Unname {len(ids)} speaker{'s' * (len(ids) != 1)}?")):
            await self.store.unname_speakers(ids)
            self.marked.clear()
            self.notify(f"unnamed {len(ids)}")
            await self.reload()

    async def action_similar(self) -> None:
        import numpy as np
        from .voice import MATCH_SIM
        voices_focused = self.focused is self.query_one("#voices", DataTable)
        voice = self.current_voice() if voices_focused else None
        r = None if voice else self.current_speaker()
        if voice:
            q, exclude, title = self.voice_cents.get(voice), None, f"sounds like {voice!r}"
        elif r:
            q, exclude = self.cents.get(r["id"]), r["id"]
            title = f"sounds like #{r['id']} {r['label']} · {Path(r['path']).name}"
        else:
            return
        if q is None:
            self.notify("no voiceprint to compare", severity="warning")
            return
        q = q / max(float(np.linalg.norm(q)), 1e-9)
        rows, _ = await self.store.centroids()
        hits = []
        for row in rows:
            if row["id"] == exclude:
                continue
            sim = float(self.cents[row["id"]] @ q)
            if sim >= MATCH_SIM - 0.1:
                hits.append({**row, "similarity": sim})
        hits.sort(key=lambda h: -h["similarity"])
        self.view, self.similar_title = "similar", title
        await self.show_speakers(similar=hits[:100])
        self.query_one("#speakers", DataTable).focus()

    @work(exclusive=True, group="edit")
    async def action_auto(self) -> None:
        voice = self.current_voice() or (self.view if self.view in self.voice_cents else None)
        if not voice or voice not in self.voice_cents:
            self.notify("pick a named voice on the left first", severity="warning")
            return
        q = self.voice_cents[voice]
        rows = await self.store.speakers(unnamed=True)
        ids = [r["id"] for r in rows if r["id"] in self.cents and float(self.cents[r["id"]] @ q) >= AUTO_SIM]
        if not ids:
            self.notify(f"no unnamed speaker sounds like {voice!r} (≥ {AUTO_SIM})")
            return
        if await self.push_screen_wait(Confirm(f"Name {len(ids)} unnamed speaker{'s' * (len(ids) != 1)} that sound "
                                               f"like {voice!r} (≥ {AUTO_SIM})?")):
            await self.store.name_speakers(voice, ids)
            self.notify(f"named {len(ids)} more {voice!r}")
            await self.reload()

    @work(exclusive=True, group="edit")
    async def action_filter(self) -> None:
        text = await self.push_screen_wait(Prompt("Show files whose path contains (empty = all):", self.path_filter))
        self.path_filter = text or ""
        await self.show_speakers()

    async def action_reload(self) -> None:
        self.marked.clear()
        await self.reload()
        self.notify("reloaded")
