"""pytts settings.

Precedence (low -> high): defaults < ~/.config/pytts/config.yml < --config FILE (or WFT_CONFIG /
PYTTS_CONFIG) < env vars (PYTTS_<KEY>, and the older WFT__BATCH__<KEY>) < command-line flags.
A YAML file may hold the keys at top level or under `batch:` (the whisper_finetune pipeline layout).
"""

import dataclasses
import os
import re
import platform
import shutil
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Dict, List, Optional, Tuple, get_type_hints

HOME = Path(os.environ.get("PYTTS_HOME") or Path.home() / ".config" / "pytts").expanduser()
CONFIG_FILE = HOME / "config.yml"
DEFAULT_DB = HOME / "pytts.db"
CACHE_DIR = Path(os.environ.get("PYTTS_CACHE") or HOME / "cache").expanduser()
PACKAGE_DIR = Path(__file__).resolve().parent


def _find_root() -> Path:
    """Where relative model/tool paths resolve: $PYTTS_ROOT, else the nearest folder at or above
    pytts's checkout holding runs/ or whisper.cpp/ (the whisper_finetune layout), else the checkout
    (or, for a pip-installed pytts, ~/.config/pytts)."""
    env = os.environ.get("PYTTS_ROOT")
    if env:
        return Path(env).expanduser()
    start = PACKAGE_DIR.parent
    for d in (start, *list(start.parents)[:3]):
        if (d / "runs").is_dir() or (d / "whisper.cpp").is_dir():
            return d
    if not (start / "pyproject.toml").is_file():  # installed as a package: tools live in pytts's home, not site-packages
        return HOME
    return start


ROOT = _find_root()

MODEL_ALIASES = {
    "large-v3": "runs/large-v3-clean/ggml/ggml-model-whisper-large-v3-roman-urdu-v2-q5_0.bin",
    "turbo": "runs/turbo-clean/ggml/ggml-model-whisper-turbo-roman-urdu-v2-q8_0.bin",
}
DEFAULT_EXTENSIONS = ("mp3", "m4a", "m4b", "wav", "flac", "ogg", "oga", "opus", "aac", "wma", "amr", "aif",
                      "aiff", "caf", "mp4", "m4v", "mov", "mkv", "webm", "avi", "3gp", "ts", "whisper")
OUTPUT_KINDS = ("txt", "srt", "json", "dialog")
EXISTING = ("skip", "backup", "overwrite")
SAME_RECORDING = ("reuse", "skip", "transcribe")
DIARIZE = ("off", "auto", "windows", "pyannote")
DEVICES = ("auto", "cuda", "mps", "cpu")
DENOISERS = ("gtcrn", "isolate")  # keep in step with audio.DENOISERS


@dataclass
class Settings:
    # what to process (no inputs = the current directory)
    inputs: List[str] = field(default_factory=lambda: ["."])  # what a plain `pytts` processes (default: this folder)
    extensions: List[str] = field(default_factory=lambda: list(DEFAULT_EXTENSIONS))
    include_hidden: bool = False
    ignore: List[str] = field(default_factory=list)  # globs: *.tmp, Backups.backupdb, 2019/**, cache/ (+ .pyttsignore)
    within: str = ""                  # only files whose date is in the last 7d / 2w / 6mo / 1y
    after: str = ""                   # ... on or after 2024-01-31 (or an age: 30d)
    before: str = ""                  # ... before 2025-01-01
    date_field: str = "created"       # created (birth time; else modified) | modified | recorded (the file's own tag)
    min_size: str = ""                # 500k, 20MB, 1.5G
    max_size: str = ""
    min_duration: str = ""            # 30s, 5m, 1:30:00
    max_duration: str = ""
    # concurrency / hardware
    workers: int = 2                  # whisper.cpp jobs sharing the GPU
    cpu_workers: int = 0              # VAD/classify/voice processes; also prep lookahead (0 = workers)
    translate_workers: int = 0        # translation processes (0 = cpu_workers)
    threads: int = 0                  # CPU threads per job (0 = auto)
    worker_memory_gb: float = 0.0     # restart a worker pool past this footprint (0 = max(8 GB, 15% of RAM))
    device: str = "auto"              # torch/ONNX models: auto | cuda | mps | cpu
    # whisper.cpp
    model: str = "large-v3"           # large-v3 | turbo | path to a ggml .bin | hf:<repo>/<file>
    language: str = "en"
    beam_size: int = 2
    with_context: bool = False
    whisper_bin: str = "whisper.cpp/build/bin/whisper-cli"
    whisper_args: str = ""            # extra whisper.cpp flags, e.g. "-sns -fa"
    # audio
    ffmpeg_path: str = ""             # ffmpeg to use (default: on PATH, Homebrew's, MacPorts', the login shell's PATH)
    prepare: bool = True              # denoise + silence removal + level
    denoise: str = "light"            # the light noise filter before the cut and the lift: light | off
    level: str = "auto"               # quiet voices lifted before transcribing: auto (strong or whisper when the
                                      # speech sits close to the room's noise) | normal | strong | whisper | off
    silence: str = "auto"             # pauses cut before transcribing: auto (gentle with a strong lift) | normal |
                                      # gentle (keeps whispers: closer to the noise, longer pauses only) | off
    enhance: str = "off"              # off | auto | declick,declip,dehum,gtcrn,isolate,lavasr,vocals,audiosep:<what to keep>
    save_restored: bool = False       # also write <file>.restored.flac (the enhance result, for listening)
    denoiser: str = "gtcrn"           # what enhance=auto uses on noisy audio: gtcrn (fast) | isolate (Inworld, 48 kHz)
    classify: bool = True             # inaVAMOS speech/music (skipped when the package isn't installed)
    classify_device: str = "auto"
    classify_batch_size: int = 8      # 30 s windows per inaVAMOS pass: ~0.5 GB each at peak (32 -> ~15-19 GB)
    classify_sample_minutes: float = 10.0  # long files: the music/speech check hears this much, spread over the
    #                                        file (plus wherever Silero heard speech, before calling it music). 0 = all
    vad: bool = True
    vad_min_silence_ms: int = 500
    vad_speech_pad_ms: int = 200
    vad_threshold: float = 0.5        # how sure Silero must be it's speech: lower hears quieter speech (0.3)
    # language
    checkpoint_minutes: float = 15.0  # long files go in pieces of ~this much audio, each saved as it finishes
    #                                   (<file>.transcription.partial; a stopped run resumes there). 0 = one go
    language_probe_seconds: float = 150.0
    only_urdu: bool = False           # English files: keep the probe, write nothing (a later run can finish them)
    only_known_voices: bool = False   # transcribe a file only when a named voice speaks in it; the others are
                                      # catalogued with their voices indexed (name a voice later: transcribed then)
    known_voices: str = "named"       # who's known for that: named (every voice you've named, and the voices of
                                      # collections set to transcribe) | collections (only those collections' voices)
    cleanup: bool = True
    # speakers / voice search
    diarize: str = "auto"             # off | auto | windows | pyannote
    pyannote_model: str = "pyannote/speaker-diarization-3.1"
    voice_model: str = ""             # CAM++ ONNX ("" = download into the cache)
    group_voices: bool = True         # put each new speaker under the voice it matches, or a new "Unknown N"
    group_sim: float = 0.70           # similarity needed to join a voice (same person ~0.95, others < 0.35)
    # translation
    translate: bool = True
    translate_device: str = "auto"
    translator_dir: str = "../roman-urdu-translator"
    audiosep_dir: str = ""            # clone of github.com/Audio-AGI/AudioSep with checkpoint/
    # outputs and re-runs
    outputs: List[str] = field(default_factory=lambda: ["txt", "srt", "dialog"])
    existing: str = "skip"            # skip | backup | overwrite (what to do when a file was done before)
    overwrite: bool = False           # same as existing: overwrite (older configs and flags)
    skip_min_bytes: int = 1           # a transcript this big or bigger counts as done
    same_recording: str = "reuse"     # reuse | skip | transcribe (a copy of a recording done before)
    reuse_parts: bool = True          # lines heard in a recording done before are taken from it, not transcribed
    backfill_voices: bool = True      # files transcribed before: index their voices too (no re-transcription)
    db: str = str(DEFAULT_DB)         # "" or "off" = no database
    report: str = ""                  # also append one JSON line per file here
    root: str = ""                    # where relative model/tool paths resolve ("" = pytts's checkout)
    auto_install: bool = True         # pip-install missing optional packages a requested feature needs
    # AI (off until a provider is configured; transcripts are sent to it)
    ai_provider: str = "openai"       # openai | azure | anthropic | openrouter | ollama | lmstudio | custom
    ai_base_url: str = ""             # "" = the provider's usual one (azure: .../openai/deployments/<name>)
    ai_model: str = ""
    ai_api_key: str = ""              # better: PYTTS_AI_API_KEY / OPENAI_API_KEY / ... or the web UI (secrets.yml)
    ai_api_version: str = "2024-10-21"  # azure only
    ai_context_tokens: int = 32000    # the model's context: long transcripts are split to fit
    ai_max_tokens: int = 2000         # longest answer
    ai_temperature: float = 0.2
    ai_timeout: float = 180.0         # seconds the server may go quiet (replies stream, so long ones are fine)
    ai_reasoning: str = "auto"        # thinking models: none | low | medium | high; auto = none for ollama /
                                      # lmstudio (local models think slowly), the provider's default elsewhere
    ai_tool_calls: int = 8            # archive questions: tool calls (search/read/count) before answering
    ai_deep_tool_calls: int = 30      # ... for a deep search
    ai_output_language: str = "English"
    # AI calls: how many at once, their turn, and trying again (every chat and embeddings call waits its turn)
    ai_concurrent: int = 2            # calls to the AI at once (0: no limit); the rest wait their turn, a chat first
    ai_per_minute: int = 0            # calls started a minute (0: no limit): a provider's rate limit, kept to
    ai_retries: int = 5               # a call that fails in a way trying again can mend (the server busy or
                                      # rate-limiting, not reachable, too slow) is tried again this many times
    ai_retry_forever: bool = False    # ... or until it goes through (cancelling its job stops it)
    ai_backoff_max: float = 300.0     # the longest wait between tries (2 s, 4 s, 8 s ... or as long as the server asks)
    ai_call_timeout: float = 900.0    # a call with no complete answer this many seconds on is given up, and tried
                                      # again (0: no limit)
    # the web app (pytts ui) and the API behind it (pytts api); pytts serve runs both
    web_host: str = "127.0.0.1"       # 0.0.0.0 to reach it from other machines (the token is still required)
    web_port: int = 8765
    api_host: str = "127.0.0.1"       # where pytts api listens (the web app forwards /api and /media there)
    api_port: int = 8767
    api_socket: str = ""              # also listen on a file socket (auto: api.sock beside the catalogue; Windows: a
                                      # named pipe), which pytts serve's web app then forwards through
    downloads_dir: str = ""           # where the desktop app's downloads and exports are saved (empty: Downloads)
    # watched folders (pytts watch / pytts serve --watch)
    watch_dirs: List[str] = field(default_factory=list)
    watch_interval: float = 60.0      # seconds between scans
    watch_settle: float = 120.0       # a new file must stay unchanged this long (still copying / recording?)
    watch_args: str = ""              # extra flags for the runs on watched files, e.g. "--only-urdu"
    watch_only_known_voices: bool = False  # watched folders: transcribe only recordings with a named voice in them,
                                           # just index the voices of the rest (each folder can say otherwise)
    watch_on_start: bool = True       # the API watches its folders as it starts (off: only with --watch / Start watching)
    watch_batch_files: int = 20       # files one run takes (the rest wait in the queue, which can be reordered); 0: all
    watch_skip: List[str] = field(default_factory=lambda: ["~/Library", "~/.Trash", "node_modules/"])  # never looked
                                      # in (globs or paths, as ignore); pytts' own folders never are either
    watch_ignore_presets: List[str] = field(default_factory=lambda: ["system", "nas", "partial", "sync"])  # ready-made
                                      # lists every watched folder leaves out: system (.DS_Store, Thumbs.db, ._*), nas
                                      # (@eaDir, #recycle, snapshots), partial (*.part, *.crdownload: still arriving),
                                      # sync (.git, .stfolder, Backups.backupdb)
    remote_poll_minutes: float = 5.0  # a watched folder on a remote is listed this often (each folder can say otherwise)
    # search
    search_engine: str = "auto"       # auto (Sonic when it's installed here) | sonic | sqlite: Sonic also finds words
                                      # spelled differently (thik: theek); sqlite is the catalogue's own index only
    sonic_bin: str = ""               # Sonic (github.com/valeriansaliou/sonic): default pytts's own, Homebrew's, on PATH
    sonic_port: int = 0               # where pytts's Sonic listens, on 127.0.0.1 only (0: a free port each start)
    stopwords_add: str = ""           # your stop words, comma separated: with the built-in English and Roman Urdu ones
                                      # they're left out of the words a search must find, of word clouds and of the
                                      # names the graph picks out (Settings > Stop words)
    stopwords_keep: str = ""          # built-in stop words to count after all, comma separated
    stopwords_use: str = "search, clouds, graph"  # where stop words apply
    # knowledge graph
    graph_auto: bool = True           # build each transcript's graph when it's done: who talks with whom (named and
                                      # unknown voices), the people, places, dates and occasions they mention, the
                                      # recording's date, place and subjects (words and rules; no AI)
    graph_dbpedia: str = "names"      # DBpedia: off | names (only a name goes out, to type and link it) | text (lines
                                      # go to DBpedia Spotlight to find more names; best with your own Spotlight)
    dbpedia_lookup_url: str = "https://lookup.dbpedia.org/api/search"
    dbpedia_spotlight_url: str = "https://api.dbpedia-spotlight.org/en/annotate"
    dbpedia_sparql_url: str = "https://dbpedia.org/sparql"
    dbpedia_confidence: float = 0.5   # how sure Spotlight must be of a link, 0-1
    graph_refine_chars: int = 6000    # transcript per AI call when you refine recordings' graphs with AI
    graph_owner_names: List[str] = field(default_factory=list)  # your own names: the map's "Hide owner names" rule
                                      # leaves them out (you're in every recording, so you'd link to everything)
    graph_frequent_share: float = 0.25  # "Review frequent names" lists the names in more than this share of recordings
    # the archive
    activity: bool = True             # log what's viewed, played, exported, edited (local, for the dashboard)
    retry_failed: bool = True         # a failed background action (graph, indexes, AI notes, copies...) is tried
                                      # again after 1, 5 and 30 minutes (not transcriptions: watched folders do those)
    sql_console: bool = False         # System > SQL: read-only queries over the catalogue (off: nothing to see)
    iiif_base: str = ""               # IIIF manifests' base URL (default: the address the app is opened at)
    dedup_same: float = 0.97          # transcripts this alike (or more) are duplicates: one stays, the rest can go
    dedup_review: float = 0.80        # ... this alike, up to dedup_same: shown side by side for you (or the AI) to say
    # asking collections from an index (RAG): text embeddings in LanceDB
    embed_provider: str = "auto"      # auto (the AI provider's embeddings when it has them, else local) | ai | fastembed
    embed_model: str = ""             # default: text-embedding-3-small (OpenAI), nomic-embed-text (Ollama), a
                                      # multilingual MiniLM (fastembed, local)
    rag_chunk_seconds: float = 45.0   # each indexed passage covers about this much of a conversation
    rag_passages: int = 12            # passages an answer from a collection's index reads
    # storage (rclone)
    rclone_path: str = ""             # rclone to use (default: on PATH, else fetched into ~/.config/pytts/bin)
    rclone_config: str = ""           # its config (default ~/.config/pytts/rclone.conf: pytts' own remotes)
    remote_cache_dir: str = ""        # where remote recordings are fetched to (default ~/.config/pytts/remote_cache)
    remote_cache_gb: float = 20.0     # the mirror keeps the recently used recordings within this...
    remote_cache_days: float = 30.0   # ...and drops those unused this long
    vfs_cache_gb: float = 10.0        # streaming from remotes: rclone's VFS cache size
    vfs_cache_hours: float = 72.0     # and how long it keeps what was read
    archive_store: str = ""           # the default store (remote: or remote:folder, e.g. vault:pytts): every
                                      # transcribed recording is copied there with its transcripts (empty: off)
    archive_layout: str = "{year}/{month}/{name}"  # where in it: {year} {month} {day} {name} {stem} {ext} {folder}
    archive_outputs: bool = True      # copy its transcripts too (again whenever they change)
    snapshot_minutes: float = 60.0    # the catalogue and its indexes, snapshotted to the store this often when they
                                      # changed (only what changed is sent; 0: off). pytts store restore starts from one
    snapshot_keep: int = 14           # snapshots kept (the newest); older ones, and chunks only they used, go
    snapshot_store: str = ""          # where snapshots go (remote:folder; default .pytts in the default store)
    # repairing garbled lines
    repair_garbled: str = "ask"       # lines that come out garbled: ask (the recording page offers a repair) | auto | off
    repair_steps: str = "denoise,dehum,declip,isolate,level,slow"   # what a repair does to their audio, in order
    repair_slow: float = 0.85         # the "slow" step plays the clip at this speed for whisper
    mains_hz: int = 50                # mains hum to remove (50 in Australia, Pakistan, Europe; 60 in the Americas)
    cathar_path: str = ""             # cathar (cargo install cathar-cli); default: on PATH or ~/.cargo/bin
    repair_tools: list = dataclasses.field(default_factory=list)  # [{name, step, command with {in} {out}}]
    # nodes (other machines running pytts)
    peer_remotes: list = dataclasses.field(default_factory=list)  # another node's recordings play from here through
                                      # an rclone remote rooted at its files: [{node: <its id>, remote: <name>}]
    node_enabled: bool = True         # sync with the nodes you add (Nodes); off: this machine keeps to itself
    node_name: str = ""               # how other nodes show this one (default: the machine's name)
    node_host: str = "0.0.0.0"        # nodes connect here (Noise-encrypted; only nodes whose keys it has get in)
    node_port: int = 8790
    node_sync_seconds: float = 30.0   # how often to sync with each node it can reach
    node_defer_minutes: float = 0.0   # leave new files this long to a faster node seen recently (0: don't)
    node_weight: float = 0.0          # how fast this node is, for that (0: from its hardware)
    node_inbox: str = ""              # recordings other nodes send here (Watched folders > Send to) land in this
                                      # folder, one folder in it per watched folder (default ~/pytts-inbox)
    # exports and word clouds
    wordcloud_stopwords: str = ""     # more words to leave out of word clouds, comma separated
    names_in_outputs: bool = True     # after a run links speakers to named voices, rewrite its files with the names
    pdf_font: str = ""                # a .ttf for PDF exports (default: one found on the system)
    # logs and debugging
    log_level: str = "info"           # what the log files keep: info | debug (also every request, command and
                                      # slow statement) | warning | error. For one run: --debug or PYTTS_DEBUG=1
    log_dir: str = ""                 # where they're kept (default ~/.config/pytts/logs); System reads them


FIELDS = {f.name: f for f in dataclasses.fields(Settings)}
TYPES = get_type_hints(Settings)


def _coerce(name: str, value: Any) -> Any:
    hint = TYPES[name]
    if hint is bool:
        if isinstance(value, bool):
            return value
        return str(value).strip().lower() in ("1", "true", "yes", "on", "y")
    if hint is int:
        return int(value)
    if hint is float:
        return float(value)
    if hint == List[str]:
        if isinstance(value, (list, tuple)):
            return [str(v).strip() for v in value if str(v).strip()]
        return [v.strip() for v in str(value).split(",") if v.strip()]
    if hint is list:  # structured lists (repair_tools): YAML / JSON text from an env var or flag, else as read
        if isinstance(value, str):
            import yaml
            try:
                value = yaml.safe_load(value) if value.strip() else []
            except yaml.YAMLError as e:
                raise ValueError(f"{name}: not a list ({e})") from None
        if value is None:
            return []
        if not isinstance(value, (list, tuple)):
            raise ValueError(f"{name}: expected a list")
        return list(value)
    if isinstance(value, bool):  # YAML reads off/on/no/yes as booleans: `enhance: off` means "off"
        return ("auto" if name in ("enhance", "diarize") else "on") if value else "off"
    return "" if value is None else str(value)


def _yaml(path: Path) -> Dict[str, Any]:
    try:
        import yaml
    except ImportError:
        raise SystemExit(f"{path} needs PyYAML: pip install pyyaml") from None
    with open(path, encoding="utf-8") as f:
        doc = yaml.safe_load(f) or {}
    if not isinstance(doc, dict):
        raise SystemExit(f"{path}: expected a mapping of settings")
    for section in ("pytts", "batch"):
        if isinstance(doc.get(section), dict):
            return dict(doc[section])
    return doc


def _env() -> Dict[str, str]:
    out = {}
    for key, value in os.environ.items():
        for prefix in ("WFT__BATCH__", "PYTTS_"):
            if key.startswith(prefix):
                name = key[len(prefix):].lower()
                if name in FIELDS:
                    out[name] = value
    return out


def load(flags: Dict[str, Any], config: Optional[str] = None) -> Tuple[Settings, List[str]]:
    """Resolve settings from every layer; returns (settings, notes about ignored keys)."""
    data: Dict[str, Any] = {}
    notes: List[str] = []
    layers = []
    if CONFIG_FILE.is_file():
        layers.append(CONFIG_FILE)
    explicit = config or os.environ.get("PYTTS_CONFIG") or os.environ.get("WFT_CONFIG")
    if explicit:
        p = Path(explicit).expanduser()
        if not p.is_file():
            raise SystemExit(f"config file not found: {p}")
        layers.append(p)
    for path in layers:
        for key, value in _yaml(path).items():
            if key in FIELDS:
                data[key] = value
            else:
                notes.append(f"{path.name}: unknown setting {key!r} ignored")
    data.update(read_secrets())
    data.update(_env())
    data.update({k: v for k, v in flags.items() if v is not None and k in FIELDS})
    try:
        s = Settings(**{k: _coerce(k, v) for k, v in data.items()})
    except (TypeError, ValueError) as e:
        raise SystemExit(f"bad setting: {e}") from None
    return finalize(s), notes


def resolve_path(p: str, root: Path) -> str:
    if not p:
        return ""
    path = Path(os.path.expanduser(p))
    return str(path if path.is_absolute() else root / path)


def finalize(s: Settings) -> Settings:
    root = Path(s.root).expanduser() if s.root else ROOT
    workers = max(1, s.workers)
    cpu_workers = max(1, s.cpu_workers or workers)
    existing = "overwrite" if s.overwrite else (s.existing or "skip").lower()
    if existing not in EXISTING:
        raise SystemExit(f"existing must be one of {', '.join(EXISTING)}")
    same = (s.same_recording or "reuse").strip().lower()
    if same not in SAME_RECORDING:
        raise SystemExit(f"same_recording must be one of {', '.join(SAME_RECORDING)}")
    engine = (s.search_engine or "auto").strip().lower()
    if engine not in ("auto", "sonic", "sqlite"):
        raise SystemExit("search_engine must be auto, sonic or sqlite")
    diarize = (s.diarize or "off").lower()
    if diarize not in DIARIZE:
        raise SystemExit(f"diarize must be one of {', '.join(DIARIZE)}")
    device = (s.device or "auto").lower()
    if device not in DEVICES:
        raise SystemExit(f"device must be one of {', '.join(DEVICES)}")
    outputs = [o.lower() for o in s.outputs if o]
    bad = sorted(set(outputs) - set(OUTPUT_KINDS))
    if bad:
        raise SystemExit(f"unknown outputs {bad}; choose from {', '.join(OUTPUT_KINDS)}")
    from .watchfilter import PRESETS
    presets = [str(x).strip().lower() for x in (s.watch_ignore_presets or []) if str(x).strip()]
    bad = sorted(set(presets) - set(PRESETS))
    if bad:
        raise SystemExit(f"unknown watch_ignore_presets {bad}; choose from {', '.join(PRESETS)}")
    s = dataclasses.replace(s, watch_ignore_presets=presets)
    db = "" if s.db.strip().lower() in ("", "off", "none", "false", "0") else os.path.expanduser(s.db)
    try:
        from .select import DATE_FIELDS, Filters
        s = dataclasses.replace(s, date_field=(s.date_field or "created").strip().lower())
        if s.date_field not in DATE_FIELDS:
            raise ValueError(f"date_field must be one of {', '.join(DATE_FIELDS)}")
        Filters(s)
    except ValueError as e:
        raise SystemExit(str(e)) from None
    denoiser = (s.denoiser or "gtcrn").strip().lower()
    denoiser = {"isolator": "isolate", "voice-isolator": "isolate", "inworld": "isolate", "denoise": "gtcrn"}.get(denoiser, denoiser)
    if denoiser not in DENOISERS:
        raise SystemExit(f"denoiser must be one of {', '.join(DENOISERS)}")
    from . import tools
    tools.configure(ffmpeg=s.ffmpeg_path)
    return dataclasses.replace(
        s, root=str(root), workers=workers, cpu_workers=cpu_workers,
        translate_workers=max(1, s.translate_workers or cpu_workers),
        threads=s.threads or max(1, min(8, (os.cpu_count() or 4) // workers)),
        model=s.model if s.model.startswith("hf:") else resolve_path(MODEL_ALIASES.get(s.model, s.model), root),
        whisper_bin=find_whisper(s.whisper_bin, root), translator_dir=resolve_path(s.translator_dir, root),
        audiosep_dir=resolve_path(s.audiosep_dir, root) or (str(HOME / "audiosep") if (HOME / "audiosep").is_dir() else ""),
        voice_model=resolve_path(s.voice_model, root),
        whisper_args=(s.whisper_args or "").strip(), existing=existing, overwrite=existing == "overwrite",
        same_recording=same, search_engine=engine,
        diarize=diarize, device=detect_device() if device == "auto" else device,
        outputs=["txt"] + [o for o in dict.fromkeys(outputs) if o != "txt"],
        extensions=[e.strip().lstrip(".").lower() for e in s.extensions if e.strip()],
        db=db, report=os.path.expanduser(s.report) if s.report else "", enhance=(s.enhance or "off").strip(),
        denoiser=denoiser)


WHISPER_BUILT = ("build/bin/whisper-cli", "build/bin/whisper-cli.exe", "build/bin/Release/whisper-cli.exe")


def built_whisper(checkout: Path) -> Optional[Path]:
    """whisper-cli inside a whisper.cpp build (Ninja/Make, or Visual Studio's Release folder)."""
    for rel in WHISPER_BUILT:
        if (checkout / rel).is_file():
            return checkout / rel
    return None


def find_whisper(setting: str, root: Path) -> str:
    """The whisper.cpp CLI: the setting (relative to root), else one pytts built, else on PATH."""
    first = resolve_path(setting, root)
    if first and Path(first).is_file():
        return first
    if first and Path(first + ".exe").is_file():
        return first + ".exe"
    for cand in (built_whisper(HOME / "whisper.cpp"), shutil.which("whisper-cli"), shutil.which("whisper-cpp")):
        if cand and Path(cand).is_file():
            return str(cand)
    return first


def detect_device() -> str:
    """cuda if an NVIDIA GPU answers, mps on Apple Silicon, else cpu (no torch import needed)."""
    smi = shutil.which("nvidia-smi")
    if smi:
        try:
            if subprocess.run([smi, "-L"], capture_output=True, timeout=10).returncode == 0:
                return "cuda"
        except (OSError, subprocess.SubprocessError):
            pass
    if sys.platform == "darwin" and platform.machine() == "arm64":
        return "mps"
    return "cpu"


def torch_device(pref: str, allow_mps: bool = True) -> str:
    """The device a torch model should use, checked against what torch can actually reach."""
    try:
        import torch
    except ImportError:
        return "cpu"
    pref = detect_device() if pref in ("", "auto") else pref
    if pref == "cuda" and torch.cuda.is_available():
        return "cuda"
    if pref == "mps" and allow_mps and getattr(torch.backends, "mps", None) and torch.backends.mps.is_available():
        return "mps"
    return "cpu"


def ort_providers(pref: str) -> List[str]:
    """ONNX Runtime providers for the device (CUDA when built in; CPU otherwise: these models are small)."""
    try:
        import onnxruntime as ort
        available = set(ort.get_available_providers())
    except ImportError:
        return ["CPUExecutionProvider"]
    if pref == "cuda" and "CUDAExecutionProvider" in available:
        return ["CUDAExecutionProvider", "CPUExecutionProvider"]
    return ["CPUExecutionProvider"]


SECRETS_FILE = HOME / "secrets.yml"  # written by the web UI (0600): the AI key, never in config.yml
SECRET_FIELDS = ("ai_api_key",)


def as_dict(s: Settings) -> Dict[str, Any]:
    """The settings as a mapping (stored with each run, printed by pytts config): secrets masked."""
    d = dataclasses.asdict(s)
    for k in SECRET_FIELDS:
        if d.get(k):
            d[k] = "***"
    return d


def read_secrets() -> Dict[str, Any]:
    try:
        if SECRETS_FILE.is_file():
            import yaml
            doc = yaml.safe_load(SECRETS_FILE.read_text(encoding="utf-8")) or {}
            return {k: v for k, v in doc.items() if k in SECRET_FIELDS and v} if isinstance(doc, dict) else {}
    except Exception:
        pass
    return {}


def write_secret(name: str, value: str) -> None:
    import yaml
    if name not in SECRET_FIELDS:
        raise KeyError(name)
    doc = read_secrets()
    if value:
        doc[name] = value
    else:
        doc.pop(name, None)
    HOME.mkdir(parents=True, exist_ok=True)
    tmp = SECRETS_FILE.with_suffix(".tmp")
    fd = os.open(str(tmp), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    with os.fdopen(fd, "w", encoding="utf-8") as f:
        yaml.safe_dump(doc, f)
    os.replace(tmp, SECRETS_FILE)
    os.chmod(SECRETS_FILE, 0o600)


def set_config_values(values: Dict[str, Any]) -> Path:
    """Change top-level keys in config.yml in place (comments and other keys stay; a key that isn't
    there yet is added at the end). Used by the web UI's settings page."""
    import yaml
    bad = [k for k in values if k not in FIELDS or k in SECRET_FIELDS]
    if bad:
        raise KeyError(", ".join(bad))
    for k, v in values.items():  # must coerce like any other layer
        _coerce(k, v)
    lines = CONFIG_FILE.read_text(encoding="utf-8").splitlines() if CONFIG_FILE.is_file() else []
    for key, value in values.items():
        dumped = yaml.safe_dump({key: value}, default_flow_style=True, allow_unicode=True, width=10_000).strip()
        dumped = dumped[1:-1] if dumped.startswith("{") and dumped.endswith("}") else dumped
        rx = re.compile(rf"^{re.escape(key)}\s*:")
        for i, line in enumerate(lines):
            if rx.match(line):
                end = i + 1  # a block value written over several lines (- item / indented) goes with it
                while end < len(lines) and lines[end].strip() and (lines[end][:1] in (" ", "\t", "-")):
                    end += 1
                note = _comment(line.split(":", 1)[1])
                lines[i:end] = [f"{dumped}  # {note}" if note else dumped]
                break
        else:
            lines.append(dumped)
    CONFIG_FILE.parent.mkdir(parents=True, exist_ok=True)
    tmp = CONFIG_FILE.with_suffix(".tmp")
    tmp.write_text("\n".join(lines) + "\n", encoding="utf-8")
    os.replace(tmp, CONFIG_FILE)
    return CONFIG_FILE


# --------------------------------------------------------------------------- #
# The settings page: every setting, described from this file (the comments in Settings are its help text)
# --------------------------------------------------------------------------- #
GROUPS = (  # the comment above a run of fields -> the page's section, in this order
    ("what to process", "What to process"), ("concurrency / hardware", "Hardware and speed"),
    ("whisper.cpp", "Speech to text (whisper.cpp)"), ("audio", "Audio clean-up"),
    ("language", "Language and long files"), ("speakers / voice search", "Speakers and voices"),
    ("translation", "Translation"), ("outputs and re-runs", "Outputs and re-runs"), ("ai", "AI"),
    ("the web app", "Web app and API"), ("watched folders", "Watched folders"), ("search", "Search"),
    ("knowledge graph", "Knowledge graph"), ("the archive", "Archive"),
    ("asking collections", "Collection indexes"), ("storage", "Storage"),
    ("repairing garbled lines", "Repairing garbled lines"), ("nodes", "Nodes"), ("exports", "Exports"),
    ("logs and debugging", "Logs and debugging"), ("system", "System"))
GROUP_ORDER = [title for _, title in GROUPS]
GROUP_OF = {"audiosep_dir": "Audio clean-up", "cleanup": "System", "db": "System", "root": "System",
            "auto_install": "System"}
LABELS = {
    "inputs": "Folders a plain run processes", "extensions": "File types", "include_hidden": "Include hidden files",
    "ignore": "Leave out (globs)", "within": "Only files from the last", "after": "Only files on or after",
    "before": "Only files before", "date_field": "Date to go by", "min_size": "Smallest file",
    "max_size": "Largest file", "min_duration": "Shortest recording", "max_duration": "Longest recording",
    "workers": "Whisper jobs at once", "cpu_workers": "Helper processes", "translate_workers": "Translation processes",
    "threads": "CPU threads per job", "worker_memory_gb": "Restart workers past (GB)", "device": "Device for models",
    "model": "Whisper model", "language": "Language", "beam_size": "Beam size",
    "with_context": "Carry context between pieces", "whisper_bin": "whisper-cli", "whisper_args": "Extra whisper.cpp flags",
    "ffmpeg_path": "ffmpeg", "prepare": "Prepare the audio", "enhance": "Repair the audio",
    "denoise": "Light noise filter", "level": "Lift quiet voices", "silence": "Cut silences",
    "vad_threshold": "Speech detection threshold",
    "dedup_same": "Duplicates from (alike)", "dedup_review": "Ask me from (alike)",
    "save_restored": "Keep the repaired audio",
    "denoiser": "Denoiser for auto", "classify": "Check for music", "classify_device": "Music check: device",
    "classify_batch_size": "Music check: windows per pass", "classify_sample_minutes": "Music check: listen to (minutes)",
    "vad": "Find speech (Silero VAD)", "vad_min_silence_ms": "Shortest pause (ms)",
    "vad_speech_pad_ms": "Padding around speech (ms)", "audiosep_dir": "AudioSep folder",
    "checkpoint_minutes": "Save progress every (minutes)", "language_probe_seconds": "Language check: listen to (seconds)",
    "only_urdu": "Roman Urdu only", "only_known_voices": "Only recordings with a known voice",
    "known_voices": "Known voices",
    "cleanup": "Remove temporary files", "diarize": "Speakers", "pyannote_model": "pyannote model",
    "voice_model": "Voice model (CAM++ ONNX)", "group_voices": "Group the same voice across recordings",
    "group_sim": "Same voice from similarity", "translate": "Translate Roman Urdu to English",
    "translate_device": "Translation device", "translator_dir": "Translator folder",
    "outputs": "Files written next to each recording", "existing": "When a recording was done before",
    "overwrite": "Overwrite (old setting)", "skip_min_bytes": "Done when its transcript has (bytes)",
    "same_recording": "A copy of a recording done before", "reuse_parts": "Reuse parts heard in other recordings",
    "search_engine": "Search engine", "sonic_bin": "Sonic program", "sonic_port": "Sonic's port",
    "backfill_voices": "Index the voices of earlier transcripts", "db": "Catalogue (database)",
    "report": "Also log each file to (JSON lines)", "root": "Relative paths start from",
    "auto_install": "Install missing packages when needed",
    "log_level": "Log level", "log_dir": "Log folder", "node_inbox": "Recordings sent here go to",
    "ai_provider": "Provider", "ai_base_url": "Server address", "ai_model": "Model", "ai_api_key": "API key",
    "ai_api_version": "Azure API version", "ai_context_tokens": "Context (tokens)",
    "ai_max_tokens": "Longest reply (tokens)", "ai_temperature": "Temperature", "ai_timeout": "Wait for a reply (seconds)",
    "ai_reasoning": "Thinking", "ai_tool_calls": "Steps per question", "ai_deep_tool_calls": "Steps for a deep search",
    "ai_concurrent": "AI calls at once", "ai_per_minute": "AI calls a minute", "ai_retries": "Tries again",
    "ai_retry_forever": "Keep trying until it goes through", "ai_backoff_max": "Longest wait between tries (seconds)",
    "ai_call_timeout": "Give a call up after (seconds)",
    "ai_output_language": "Write notes in", "web_host": "Web app listens on", "web_port": "Web app port",
    "api_host": "API listens on", "api_port": "API port", "watch_dirs": "Folders to watch",
    "watch_interval": "Look every (seconds)", "watch_settle": "A file must be still for (seconds)",
    "watch_args": "Extra options for watched runs", "watch_only_known_voices": "Only recordings with a known voice",
    "watch_on_start": "Watch as the API starts", "watch_skip": "Never look in", "watch_batch_files": "Files per run",
    "watch_ignore_presets": "Always leave out", "remote_poll_minutes": "List remote folders every (minutes)",
    "downloads_dir": "Desktop app downloads go to", "api_socket": "API file socket",
    "retry_failed": "Try failed actions again",
    "activity": "Keep an activity log", "sql_console": "Read-only SQL on the System page", "iiif_base": "IIIF base address", "embed_provider": "Embeddings",
    "embed_model": "Embedding model", "rag_chunk_seconds": "Passage length (seconds)",
    "rag_passages": "Passages per answer", "rclone_path": "rclone", "rclone_config": "rclone config file",
    "remote_cache_dir": "Mirror folder", "remote_cache_gb": "Mirror keeps up to (GB)",
    "remote_cache_days": "Mirror drops unused after (days)", "vfs_cache_gb": "Streaming cache (GB)",
    "vfs_cache_hours": "Streaming cache keeps for (hours)", "archive_store": "Default store",
    "archive_layout": "Folders in the default store", "archive_outputs": "Copy transcripts too",
    "snapshot_minutes": "Snapshot the catalogue every (minutes)", "snapshot_keep": "Snapshots kept",
    "snapshot_store": "Snapshots go to",
    "repair_garbled": "Garbled lines",
    "repair_steps": "Repair steps", "repair_slow": "Slow clips down to", "mains_hz": "Mains hum (Hz)",
    "cathar_path": "cathar", "repair_tools": "Your own repair tools", "node_enabled": "Sync with nodes",
    "peer_remotes": "Other nodes' recordings play through",
    "node_name": "This node's name", "node_host": "Nodes connect to", "node_port": "Node port",
    "node_sync_seconds": "Sync every (seconds)", "node_defer_minutes": "Leave new files to a faster node for (minutes)",
    "node_weight": "This node's speed", "wordcloud_stopwords": "Leave out of word clouds (older list)",
    "stopwords_add": "Your stop words", "stopwords_keep": "Built-in stop words to count",
    "stopwords_use": "Stop words apply to", "graph_auto": "Build the graph as transcripts are done",
    "graph_dbpedia": "DBpedia", "dbpedia_lookup_url": "DBpedia Lookup", "dbpedia_spotlight_url": "DBpedia Spotlight",
    "dbpedia_sparql_url": "DBpedia SPARQL", "dbpedia_confidence": "Spotlight confidence",
    "graph_refine_chars": "Transcript per AI call (characters)", "graph_owner_names": "Your own names",
    "graph_frequent_share": "Frequent names: in more than (share of recordings)",
    "names_in_outputs": "Write speakers' names into the files", "pdf_font": "Font for PDF exports (.ttf)",
}
HELP = {  # for the settings without a comment of their own in Settings
    "dedup_same": "Transcripts this alike, or more (1.0: word for word), are duplicates: one of each stays, the others "
                  "can be hidden in one go (Duplicates). The same file or the same sound always is.",
    "dedup_review": "Transcripts this alike, up to the value above, are shown side by side for you to say (or the AI).",
    "dbpedia_lookup_url": "DBpedia Lookup: asked what a name is (DBpedia: names); answers are cached",
    "dbpedia_spotlight_url": "DBpedia Spotlight: lines are sent to it to find names in (DBpedia: text); your own: "
                             "http://host:2222/rest/annotate",
    "dbpedia_sparql_url": "DBpedia's SPARQL endpoint: a resource's Wikidata id, abstract, picture and its names in "
                          "other scripts",
    "extensions": "file types a run picks up (without the dot)",
    "include_hidden": "also look in hidden files and folders (names starting with a dot)",
    "max_size": "leave out files bigger than this (500k, 20MB, 1.5G)",
    "max_duration": "leave out recordings longer than this (30s, 5m, 1:30:00)",
    "language": "the language code whisper.cpp is given (-l): en, ur, auto...",
    "beam_size": "whisper.cpp's beam search width (-bs): wider is a little more accurate, and slower",
    "with_context": "let whisper read the text before each piece as context (it can also carry mistakes on)",
    "whisper_bin": "the whisper-cli binary (built on the first run when it isn't found)",
    "ffmpeg_path": "the ffmpeg program, or its folder. Empty: pytts looks on PATH, in Homebrew's and MacPorts' folders "
                   "and on your login shell's PATH (an app opened from the Finder doesn't get that one)",
    "classify_device": "the music check's device (cpu avoids MPS memory growth)",
    "vad": "find where people speak (Silero VAD) and transcribe just that",
    "vad_min_silence_ms": "a pause at least this long splits speech",
    "vad_speech_pad_ms": "how much is kept either side of each stretch of speech",
    "vad_threshold": "how sure the speech finder must be: lower (0.3) hears whispers and far voices, and more noise",
    "denoise": "a light noise filter before the silences are cut and quiet voices lifted (Repair the audio has the "
               "stronger ones)",
    "level": "quiet voices made louder before transcribing: normal (+18 dB at most), strong (+24), whisper (+30); "
             "auto picks strong or whisper when the speech sits close to the room's noise",
    "silence": "pauses cut out before transcribing: gentle cuts only long, clearly silent ones (keeps whispers); "
               "auto is gentle when quiet voices are lifted strongly",
    "language_probe_seconds": "how much of each recording the language check listens to",
    "pyannote_model": "the pyannote pipeline used when Speakers is pyannote (needs a Hugging Face token)",
    "translate": "write an English translation next to Roman Urdu transcripts",
    "translate_device": "the translation model's device",
    "translator_dir": "the Roman Urdu translator's folder",
    "outputs": "files written next to each recording (the text is always written)",
    "ai_model": "the model's name at the provider (List models shows them)",
    "ai_temperature": "0 is steadiest; higher varies more",
    "ai_output_language": "the language summaries, notes and answers are written in",
    "web_port": "the web app's port (pytts ui / pytts serve)",
    "api_port": "the API's port (pytts api); the web app forwards /api and /media to it",
    "api_socket": "the API also listens on a file socket only your user can open, and pytts serve's web app talks to it "
                  "there: auto puts api.sock beside the catalogue (on Windows, a named pipe); or give a path; empty: off",
    "watch_dirs": "folders pytts watch and serve --watch take new recordings from (Watched folders adds more)",
    "watch_ignore_presets": "ready-made lists every watched folder leaves out: system (.DS_Store, Thumbs.db, ._*), nas "
                            "(@eaDir, #recycle, snapshots), partial (*.part, *.crdownload: files still arriving), sync "
                            "(.git, .stfolder, Backups.backupdb). Watched folders > Filters shows each list",
    "remote_poll_minutes": "a watched folder on a remote (Google Drive, S3, SFTP...) is listed this often; listing a big "
                           "one costs requests, so not every minute (each folder can say otherwise)",
    "downloads_dir": "the folder the desktop app's downloads and exports are saved to (empty: your Downloads folder); a "
                     "browser downloads the usual way",
    "node_port": "where other nodes reach this one (open it between them)",
    "cleanup": "delete the temporary files a run makes",
}
HELP_FIRST = {  # clearer on the page than the terse comments in Settings
    "workers": "whisper jobs at once on this node; never more than its CPUs (Nodes > This node: a schedule can change "
               "it by day and hour, like 10 at weekends)",
    "cpu_workers": "helper processes (voice activity, voices, the next files' preparation; 0 = as many as workers); "
                   "workers + these are never more than this node's CPUs",
    "ai_retry_forever": "Try a failed call again without limit, waiting longer each time, until it goes through "
                        "(cancelling its job stops it). Off: as many times as Tries again says.",
    "ai_concurrent": "How many calls to the AI go at once (0: no limit). The rest wait their turn: a chat first, then "
                     "work started from a page (summaries, fixes), then work running on its own (indexing).",
    "ai_per_minute": "How many calls may start in a minute (0: no limit), to stay inside a provider's rate limit.",
    "ai_retries": "A call that fails in a way trying again can mend - the server busy or rate-limiting (429, 5xx), "
                  "not reachable, cut off, too slow - is tried again this many times. One it refuses outright (a bad "
                  "key, an unknown model) fails at once.",
    "ai_backoff_max": "The longest wait between tries: waits grow 2 s, 4 s, 8 s ... up to this, or as long as the "
                      "server asks (Retry-After).",
    "ai_call_timeout": "A call without a complete answer after this many seconds is given up, then tried again "
                       "(0: no limit).",
    "within": "only files dated within the last 7d / 2w / 6mo / 1y",
    "after": "only files dated on or after this day (2024-01-31), or this recent (30d)",
    "before": "only files dated before this day (2025-01-01)",
    "date_field": "the date those go by: created (birth time, else modified), modified, or recorded (the file's own "
                  "date tag)",
    "min_size": "leave out files smaller than this (500k, 20MB, 1.5G)",
    "min_duration": "leave out recordings shorter than this (30s, 5m, 1:30:00)",
    "device": "where torch and ONNX models run: auto (CUDA, else Apple's GPU, else the CPU), cuda, mps or cpu",
    "diarize": "telling speakers apart: auto or windows (built in), pyannote (needs pyannote.audio and a Hugging Face "
               "token), off (no speakers, no voices)",
    "existing": "skip it, transcribe it again keeping its old files aside (backup), or transcribe it again over them",
    "same_recording": "the same file somewhere else, or the same sound in another file (re-tagged, re-wrapped). "
                      "reuse: it gets its own entry with the transcript, speakers, translation and AI notes of the "
                      "one done before, and its files next to it - nothing is transcribed; skip: leave it out; "
                      "transcribe: transcribe it again",
    "reuse_parts": "a recording that contains part of one done before (a clip of it, or several joined): the lines "
                   "of that part are taken from it and only the rest is transcribed",
    "ai_provider": "where AI requests go: OpenAI, Azure, Anthropic, OpenRouter, Ollama or LM Studio (on your own "
                   "machines), or any OpenAI-compatible server (custom)",
    "ai_base_url": "empty: the provider's usual address. Azure: https://<resource>.openai.azure.com/openai/"
                   "deployments/<name>; Ollama: http://host:11434",
    "ai_api_key": "kept in the secrets file (readable by you only); PYTTS_AI_API_KEY or the provider's own variable "
                  "(OPENAI_API_KEY...) works too",
    "repair_garbled": "ask: the recording page offers to repair them; auto: repaired after each watched run; off",
    "archive_store": "a remote (or a folder in one, e.g. vault:pytts) every transcribed recording is copied to, "
                     "with its transcripts: other machines and your nodes play it from there, through the caches. "
                     "The recordings here stay where they are. Empty: off",
    "snapshot_minutes": "the catalogue (transcripts, voices, notes), the index of what recordings sound like, the search "
                        "engine's index and the collections' passages, snapshotted to the store this often when they "
                        "changed: only what changed is sent. A new machine starts from one with pytts store restore. "
                        "0: off",
    "snapshot_store": "a remote folder for the snapshots (e.g. vault:pytts-state); empty: .pytts in the default store",
    "archive_layout": "the folders a copy goes in: {year} {month} {day} from the recording's date, {name} (the file "
                      "name), {stem}, {ext}, {folder} (the folder it's in here), {key} (a short content key)",
    "only_known_voices": "transcribe a recording only when a known voice speaks in it (see Known voices); the "
                         "others are catalogued with their voices indexed, and transcribed once a known voice is found "
                         "in them",
    "known_voices": "who counts as known: named (every voice you've named, plus the voices of collections whose "
                    "voice rule is Transcribe) or collections (only those collections' voices). A collection's "
                    "Don't transcribe rule always applies",
    "repair_tools": "other tools a repair can use, each a command with {in} and {out} (and {rate}) in it, e.g. "
                    "QuarkAudio: python infer.py --task se --input {in} --output {out}",
}
CHOICES: Dict[str, Tuple[Any, ...]] = {
    "device": DEVICES, "classify_device": DEVICES, "translate_device": DEVICES, "diarize": DIARIZE,
    "existing": EXISTING, "same_recording": SAME_RECORDING, "search_engine": ("auto", "sonic", "sqlite"), "denoiser": DENOISERS, "date_field": ("created", "modified", "recorded"),
    "ai_reasoning": ("auto", "none", "low", "medium", "high"), "embed_provider": ("auto", "ai", "fastembed"),
    "known_voices": ("named", "collections"), "denoise": ("light", "off"),
    "level": ("auto", "normal", "strong", "whisper", "off"), "silence": ("auto", "normal", "gentle", "off"),
    "repair_garbled": ("ask", "auto", "off"), "graph_dbpedia": ("off", "names", "text"), "mains_hz": (50, 60), "log_level": ("info", "debug", "warning", "error")}
SUGGEST = {"model": tuple(MODEL_ALIASES), "enhance": ("off", "auto", "declick,dehum,gtcrn", "isolate"),
           "language": ("en", "ur", "auto")}
LIMITS: Dict[str, Tuple[Optional[float], Optional[float], Optional[float]]] = {  # min, max, step
    "workers": (1, 32, 1), "cpu_workers": (0, 128, 1), "translate_workers": (0, 128, 1), "threads": (0, 512, 1),
    "worker_memory_gb": (0, None, None), "beam_size": (1, 16, 1), "classify_batch_size": (1, 256, 1),
    "classify_sample_minutes": (0, None, None), "vad_min_silence_ms": (0, 10000, 50), "vad_speech_pad_ms": (0, 5000, 10),
    "vad_threshold": (0.05, 0.95, 0.05),
    "dedup_same": (0.5, 1.0, 0.01), "dedup_review": (0.3, 1.0, 0.01),
    "checkpoint_minutes": (0, None, None), "language_probe_seconds": (10, 3600, None), "group_sim": (0, 1, 0.01),
    "skip_min_bytes": (0, None, 1), "ai_context_tokens": (1000, None, 1000), "ai_max_tokens": (100, None, 100),
    "ai_temperature": (0, 2, 0.1), "ai_timeout": (5, None, None), "ai_tool_calls": (1, 100, 1),
    "ai_concurrent": (0, 64, 1), "ai_per_minute": (0, 100000, 1), "ai_retries": (0, 1000, 1),
    "ai_backoff_max": (1, 86400, None), "ai_call_timeout": (0, None, None),
    "ai_deep_tool_calls": (1, 500, 1), "web_port": (1, 65535, 1), "api_port": (1, 65535, 1),
    "watch_interval": (5, None, None), "watch_settle": (0, None, None), "watch_batch_files": (0, 10000, 1), "rag_chunk_seconds": (5, 600, None),
    "remote_poll_minutes": (1, 1440, None),
    "rag_passages": (1, 100, 1), "remote_cache_gb": (1, None, None), "remote_cache_days": (1, None, None),
    "snapshot_minutes": (0, None, None), "snapshot_keep": (1, 1000, 1),
    "vfs_cache_gb": (1, None, None), "vfs_cache_hours": (1, None, None), "repair_slow": (0.5, 1, 0.05),
    "node_port": (1, 65535, 1), "sonic_port": (0, 65535, 1), "node_sync_seconds": (5, None, None), "node_defer_minutes": (0, None, None),
    "node_weight": (0, None, None), "dbpedia_confidence": (0, 1, 0.05), "graph_refine_chars": (1000, 200000, 500),
    "graph_frequent_share": (0.05, 1, 0.05)}
RESTART = {"web_host", "web_port", "api_host", "api_port", "api_socket", "node_enabled", "node_host", "node_port", "db"}
# (search_engine, sonic_bin and sonic_port start, stop or restart pytts's Sonic as they change)
PLAIN_NUMBERS = {"web_port", "api_port", "node_port", "skip_min_bytes", "sonic_port"}
HIDDEN = {"overwrite"}  # shown only when it's set (it's existing: overwrite now)


def default_of(name: str) -> Any:
    f = FIELDS[name]
    return f.default_factory() if f.default is dataclasses.MISSING else f.default  # type: ignore[misc]


def _comment(code: str) -> str:
    """The comment ending a line ('' when there's none): a # outside quotes, at the start or after a space (so
    a URL's #fragment isn't one)."""
    quote = ""
    for i, ch in enumerate(code):
        if quote:
            quote = "" if ch == quote else quote
        elif ch in "'\"":
            quote = ch
        elif ch == "#" and (i == 0 or code[i - 1] in " \t"):
            return code[i + 1:].strip()
    return ""


def _field_docs() -> Tuple[Dict[str, str], Dict[str, str]]:
    """Each field's help (its comment, with the lines continuing it) and the comment heading its run of fields."""
    import inspect
    try:
        src = inspect.getsource(Settings)
    except (OSError, TypeError):
        return {}, {}
    helps: Dict[str, str] = {}
    heads: Dict[str, str] = {}
    head, last, indent = "", "", 0
    for line in src.splitlines():
        text = line.strip()
        if not text or text.startswith(("@", "class ")):
            continue
        lead = len(line) - len(line.lstrip())
        m = re.match(r"(\w+)\s*:", text)
        if m and m.group(1) in FIELDS:
            indent = indent or lead
            last = m.group(1)
            helps[last], heads[last] = _comment(text), head
        elif text.startswith("#"):
            body = text[1:]
            if last and (lead > indent or body.startswith("   ")):  # continues the comment above
                helps[last] = f"{helps[last]} {body.strip()}".strip()
            else:
                head, last = body.strip(), ""
    return helps, heads


def _group(head: str) -> str:
    h = head.lower()
    for prefix, title in GROUPS:
        if h.startswith(prefix):
            return title
    return "System"


def _label(name: str) -> str:
    words = {"ai": "AI", "api": "API", "vad": "VAD", "gb": "(GB)", "ms": "(ms)", "url": "URL", "iiif": "IIIF"}
    out = " ".join(words.get(w, w) for w in name.split("_"))
    return out[:1].upper() + out[1:]


def describe(providers: Optional[List[str]] = None) -> List[Dict[str, Any]]:
    """Every setting for the settings page: key, label, section, help, type, default, and choices, limits,
    whether it needs a restart."""
    helps, heads = _field_docs()
    out = []
    for name in FIELDS:
        hint = TYPES[name]
        kind = ("bool" if hint is bool else "int" if hint is int else "float" if hint is float else
                "list" if hint == List[str] else "items" if hint is list else "text")
        d: Dict[str, Any] = {"key": name, "label": LABELS.get(name) or _label(name),
                             "group": GROUP_OF.get(name) or _group(heads.get(name, "")),
                             "help": HELP_FIRST.get(name) or helps.get(name) or HELP.get(name, ""), "type": kind,
                             "default": default_of(name)}
        choices = providers if name == "ai_provider" and providers else CHOICES.get(name)
        if choices:
            d["choices"] = list(choices)
        if name in SUGGEST:
            d["suggest"] = list(SUGGEST[name])
        if name in LIMITS:
            d["min"], d["max"], d["step"] = LIMITS[name]
        for flag, keys in (("restart", RESTART), ("secret", SECRET_FIELDS), ("plain", PLAIN_NUMBERS),
                           ("hidden", HIDDEN)):
            if name in keys:
                d[flag] = True
        out.append(d)
    order = {g: i for i, g in enumerate(GROUP_ORDER)}
    return sorted(out, key=lambda d: order.get(d["group"], len(order)))  # stable: fields keep their order


def _env_items() -> List[Tuple[str, str, str]]:
    out = []
    for key, value in os.environ.items():
        for prefix in ("WFT__BATCH__", "PYTTS_"):
            if key.startswith(prefix) and key[len(prefix):].lower() in FIELDS:
                out.append((key[len(prefix):].lower(), key, value))
    return out


def raw_values(config: Optional[str] = None) -> Tuple[Dict[str, Any], Dict[str, str]]:
    """Each setting as set (before pytts works anything out: 'auto' stays auto, 0 stays 0), and where it's set:
    default, config (config.yml), file:<path> (a config given with --config / PYTTS_CONFIG), secrets, or
    env:<VARIABLE>. ValueError when a config file doesn't read."""
    values = {name: default_of(name) for name in FIELDS}
    source = {name: "default" for name in FIELDS}
    layers = [CONFIG_FILE] if CONFIG_FILE.is_file() else []
    explicit = config or os.environ.get("PYTTS_CONFIG") or os.environ.get("WFT_CONFIG")
    if explicit and Path(explicit).expanduser().is_file():
        layers.append(Path(explicit).expanduser())
    for path in layers:
        try:
            doc = _yaml(path)
        except SystemExit as e:
            raise ValueError(str(e)) from None
        except Exception as e:  # YAML that doesn't parse
            raise ValueError(f"{path}: {e}") from None
        for k, v in doc.items():
            if k in FIELDS:
                values[k], source[k] = v, "config" if path == CONFIG_FILE else f"file:{path}"
    for k, v in read_secrets().items():
        values[k], source[k] = v, "secrets"
    for k, var, v in _env_items():
        values[k], source[k] = v, f"env:{var}"
    out = {}
    for k, v in values.items():
        try:
            out[k] = _coerce(k, v)
        except (TypeError, ValueError):
            out[k] = v
    return out, source


def check(values: Dict[str, Any], config: Optional[str] = None) -> None:
    """Would the settings still load with these changed? ValueError saying what's wrong; nothing is written."""
    for k, v in values.items():
        if k not in FIELDS:
            raise ValueError(f"no setting called {k}")
        try:
            _coerce(k, v)
        except (TypeError, ValueError) as e:
            raise ValueError(f"{LABELS.get(k, k)}: {e}") from None
    raw, source = raw_values(config)
    for k, v in values.items():
        if not source[k].startswith(("env:", "file:")):  # those win over config.yml anyway
            raw[k] = _coerce(k, v)
    try:
        finalize(Settings(**raw))
    except SystemExit as e:
        raise ValueError(str(e)) from None
    except (TypeError, ValueError) as e:
        raise ValueError(str(e)) from None


def editable() -> List[str]:
    return [k for k in FIELDS if k not in SECRET_FIELDS]


CONFIG_TEMPLATE = """\
# pytts settings ({path}). Every key is optional; flags and PYTTS_<KEY> env vars override these.
# workers: 2                 # whisper.cpp jobs sharing the GPU
# cpu_workers: 0             # VAD / speaker / classify processes (0 = workers)
# device: auto               # auto | cuda | mps | cpu (for torch / ONNX models)
# classify_device: auto      # the music/speech check's device (cpu avoids MPS memory growth)
# classify_batch_size: 8    # windows per pass; each 30 s window needs ~0.5 GB at peak
# classify_sample_minutes: 10  # long files: the music/speech check samples this much of them (0 = all)
# worker_memory_gb: 0        # restart workers past this much memory (0 = max(8 GB, 15% of RAM))
# model: large-v3            # large-v3 | turbo | /path/to/ggml-model.bin | hf:<repo>/<file.bin>
# whisper_bin: {root}/whisper.cpp/build/bin/whisper-cli
# ffmpeg_path: ""            # ffmpeg (default: on PATH, Homebrew's, MacPorts', the login shell's PATH)
# translator_dir: {root}/../roman-urdu-translator
# only_urdu: false           # true = English files are probed and left for later
# only_known_voices: false   # true = transcribe only files where a named voice speaks; index the voices of the rest
# diarize: auto              # off | auto | windows | pyannote
# group_voices: true         # same person across files -> one voice ("Unknown N" until you name it)
# group_sim: 0.70            # how alike two speakers must be to count as the same person
# enhance: off               # off | auto | declick,declip,dehum,gtcrn,isolate,lavasr,vocals,audiosep:speech
# level: auto                # quiet voices lifted: auto | normal | strong | whisper | off
# silence: auto              # pauses cut: auto | normal | gentle (keeps whispers) | off
# vad_threshold: 0.5         # speech detection: lower hears quieter speech (0.3)
# denoiser: gtcrn            # enhance=auto on noisy files: gtcrn (fast) | isolate (Inworld voice isolator; GPU)
# ignore: ["*.tmp", "Backups.backupdb", "2019/**"]   # globs to leave out (also: .pyttsignore files)
# within: 30d                # only files created in the last 30 days (7d, 2w, 6mo, 1y)
# after: 2024-01-01          # ... on or after this date;  before: 2025-01-01 (strictly before)
# date_field: created        # created | modified | recorded (the recording's own date tag)
# min_size: 100k             # max_size: 2G
# min_duration: 30s          # max_duration: 3h
# checkpoint_minutes: 15      # long files: save progress every ~15 min of audio (resume after a stop)
# outputs: [txt, srt, dialog]   # add json for a structured transcript next to each file
# existing: skip             # skip | backup | overwrite
# skip_min_bytes: 1          # transcripts at least this big count as done
# same_recording: reuse      # reuse | skip | transcribe: a copy of a recording done before
# reuse_parts: true          # lines heard in a recording done before are taken from it, not transcribed again
# backfill_voices: true      # index the voices of files transcribed before (no re-transcription)
# db: {db}
# AI (summaries, workflows, chat, archive search). Off until set; transcripts are sent to the provider.
# ai_provider: openai        # openai | azure | anthropic | openrouter | ollama | lmstudio | custom
# ai_base_url: ""            # custom / azure: https://<resource>.openai.azure.com/openai/deployments/<name>
# ai_model: ""               # pytts ai models lists them; key: PYTTS_AI_API_KEY or the web UI's settings
# ai_context_tokens: 32000   # long transcripts are split to fit (an Ollama server's own num_ctx wins if smaller)
# ai_reasoning: auto         # thinking models: none | low | medium | high (auto: none on ollama / lmstudio)
# ai_output_language: English
# ai_concurrent: 2           # AI calls at once (the rest wait their turn); ai_per_minute: 0 = no rate limit
# ai_retries: 5              # tries again when the server is busy / rate-limiting / unreachable / too slow
# ai_retry_forever: false    # ... or until it goes through; waits grow 2 s, 4 s, 8 s ... to ai_backoff_max
# ai_call_timeout: 900       # seconds before a call with no complete answer is given up (and tried again)
# web_port: 8765             # the web app (pytts ui / serve); web_host: 0.0.0.0 to reach it from other machines
# api_port: 8767             # the API behind it (pytts api); keep api_host 127.0.0.1 - the web app forwards to it
# api_socket: ""             # auto: the API also listens on api.sock beside the catalogue (Windows: a named pipe)
# downloads_dir: ""          # the desktop app saves downloads and exports here (empty: your Downloads folder)
# watch_dirs: [~/Recordings] # pytts watch / pytts serve --watch: new recordings are transcribed automatically
# watch_settle: 120          # seconds a new file must stay unchanged before it's taken
# watch_ignore_presets: [system, nas, partial, sync]   # ready-made lists watched folders leave out
# remote_poll_minutes: 5     # a watched folder on a remote (remote:path) is listed this often
# watch_only_known_voices: false  # watched folders: transcribe only recordings with a named voice; just index
#                            # the voices of the others (they're transcribed once you name one of their voices)
# activity: true             # log views, plays, exports and edits for the dashboard (stays on this machine)
# dedup_same: 0.97          # transcripts this alike are duplicates (Duplicates); dedup_review: 0.80, shown side by side
# retry_failed: true         # a failed background action is tried again after 1, 5 and 30 minutes
# sql_console: false         # System > SQL: read-only queries over the catalogue (no writes, ATTACH or PRAGMA)
# iiif_base: ""              # IIIF manifests' ids start here (default: the address the web app is opened at)
# embed_provider: auto       # collection indexes (RAG): the AI provider's embeddings, else fastembed (local)
# embed_model: ""            # e.g. nomic-embed-text on Ollama (ollama pull nomic-embed-text)
# rag_passages: 12           # passages an answer from a collection's index reads
# rclone_path: ""            # storage: rclone (default: on PATH, else fetched); rclone_config: its config file
# repair_garbled: ask        # garbled lines: ask (the recording page offers to repair them) | auto | off
# repair_steps: denoise,dehum,declip,isolate,level,slow   # also declick, dereverb, restore, upscale
# mains_hz: 50               # the hum to remove; cathar_path: "" (cargo install cathar-cli)
# repair_tools: []           # more tools: [{name: quark, step: restore, command: "python infer.py -i {in} -o {out}"}]
# node_enabled: true         # nodes (other machines running pytts): sync with them, Noise-encrypted on node_port
# node_port: 8790            # node_sync_seconds: 30; node_defer_minutes: 0 (leave new files to a faster node)
# snapshot_minutes: 60       # the catalogue and its indexes snapshotted to the store (only what changed is sent);
# snapshot_keep: 14          # pytts store snapshots / pytts store restore; snapshot_store: "" (.pytts in the store)
# remote_cache_gb: 20        # remote recordings fetched to transcribe or play stay in a mirror within this,
# remote_cache_days: 30      # least recently used out first; vfs_cache_gb / vfs_cache_hours: streaming cache
# wordcloud_stopwords: ""    # more words to leave out of word clouds, e.g. "acha, theek"
# stopwords_add: ""          # your stop words (search, word clouds, graph); stopwords_keep: built-in ones to count
# graph_auto: true           # each transcript's graph built when it's done (people, voices, names, places, dates)
# graph_dbpedia: names       # off | names | text (lines to DBpedia Spotlight); dbpedia_*_url: your own DBpedia
# graph_owner_names: [Sam]   # your own names: the map's "Hide owner names" rule leaves them out
"""
