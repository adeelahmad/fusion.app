"""What watched folders take: one set of rules for folders here and folders on a remote.

Every watched folder goes by the global rules - the file types (`extensions`), the ignore list (`ignore`, as in
a run), the ready-made lists ticked in `watch_ignore_presets`, the folders never looked in (`watch_skip`), hidden
files (`include_hidden`) and the size limits (`min_size`, `max_size`) - and may add its own in its options:
`ignore` (more to leave out), `only` (take nothing else: `Calls/**`, `*.m4a`), `min_size` / `max_size` (instead
of the global ones), `global_ignore: false` (its own list alone). Patterns are .pyttsignore's: gitignore-style,
case-insensitive; one without a slash matches a name at any depth, one with a slash the path under the folder,
a trailing slash folders only, ! takes back.

`explain()` says why a file is or isn't taken, for the app's "Try a path"."""

from dataclasses import dataclass, field
from typing import Any, Dict, List, Optional, Sequence

from .select import Ignore, parse_size

PRESETS: Dict[str, Dict[str, Any]] = {
    "system": {"label": "System files", "help": "What macOS and Windows leave in folders",
               "patterns": [".DS_Store", "._*", "Thumbs.db", "desktop.ini", "Icon\r", ".Spotlight-V100/", ".fseventsd/",
                            ".Trashes/", ".Trash*/", "$RECYCLE.BIN/", "System Volume Information/", ".TemporaryItems/"]},
    "nas": {"label": "NAS and snapshot folders", "help": "Synology, QNAP, ZFS and other storage boxes' own folders",
            "patterns": ["@eaDir/", "\\#recycle/", "\\#snapshot/", "@Recycle/", ".@__thumb/", "@Recently-Snapshot/",
                         ".snapshot/", ".snapshots/", ".zfs/", "lost+found/"]},
    "partial": {"label": "Files still arriving", "help": "Downloads, copies and saves not finished yet",
                "patterns": ["*.part", "*.partial", "*.crdownload", "*.download", "*.tmp", "*.temp", "~$*", ".~lock.*",
                             "*.!qB", "*.opdownload", "*.icloud", "*.filepart", "*.rclone_chunk.*", ".~tmp~/"]},
    "sync": {"label": "Sync and backup tools' folders", "help": "Dropbox, Syncthing, Git, Time Machine and the like",
             "patterns": [".dropbox.cache/", ".stfolder/", ".stversions/", ".sync/", ".git/", "node_modules/",
                          "Backups.backupdb/", ".DocumentRevisions-V100/", ".Sync*/", "*.sb-*"]},
}
DEFAULT_PRESETS = ["system", "nas", "partial", "sync"]


def preset_patterns(ids: Sequence[str]) -> List[str]:
    out: List[str] = []
    for i in ids or []:
        out += PRESETS.get(str(i), {}).get("patterns", [])
    return out


def clean_patterns(raw: Any) -> List[str]:
    """A list of patterns (a list, or text with one per line), blank lines and # comments out."""
    if raw is None:
        return []
    lines = raw.splitlines() if isinstance(raw, str) else [str(x) for x in raw]
    return [s.strip() for s in lines if s.strip() and not s.strip().startswith("#")]


def clean_options(opts: Dict[str, Any]) -> Dict[str, Any]:
    """A folder's filter options, checked (ValueError says what's wrong)."""
    out = dict(opts or {})
    for k in ("ignore", "only"):
        if k in out:
            pats = clean_patterns(out[k])
            if pats:
                out[k] = pats
            else:
                out.pop(k)
    for k in ("min_size", "max_size"):
        if k in out:
            v = str(out[k] or "").strip()
            if v:
                parse_size(v)  # raises with an example when it doesn't parse
                out[k] = v
            else:
                out.pop(k)
    if "poll_minutes" in out:
        try:
            v = float(out["poll_minutes"])
        except (TypeError, ValueError):
            raise ValueError("check every: a number of minutes") from None
        if not 1 <= v <= 24 * 60:
            raise ValueError("check every: between 1 minute and a day")
        out["poll_minutes"] = v
    for k in ("global_ignore", "upload_outputs"):
        if k in out:
            out[k] = bool(out[k])
    return out


@dataclass
class FolderFilter:
    """The rules for one watched folder: check(rel_path, size) gives '' (taken) or the reason it isn't."""
    extensions: List[str]
    ignore: List[str]
    only: List[str] = field(default_factory=list)
    min_size: Optional[int] = None
    max_size: Optional[int] = None
    include_hidden: bool = False
    _ign: Any = None
    _only: Any = None

    def __post_init__(self) -> None:
        self.extensions = [e.lower().lstrip(".") for e in self.extensions]
        self._ign = Ignore(self.ignore)
        self._only = Ignore(self.only) if self.only else None

    @classmethod
    def of(cls, cfg: Any, options: Optional[Dict[str, Any]] = None, extra_ignore: Sequence[str] = ()) -> "FolderFilter":
        o = options or {}
        ignore: List[str] = []
        if o.get("global_ignore", True):
            ignore += list(getattr(cfg, "ignore", None) or [])
            ignore += preset_patterns(getattr(cfg, "watch_ignore_presets", DEFAULT_PRESETS))
        ignore += list(extra_ignore) + clean_patterns(o.get("ignore"))
        lo = o.get("min_size") or getattr(cfg, "min_size", "") or ""
        hi = o.get("max_size") or getattr(cfg, "max_size", "") or ""
        return cls(extensions=list(getattr(cfg, "extensions", None) or []), ignore=ignore, only=clean_patterns(o.get("only")),
                   min_size=parse_size(lo) if lo else None, max_size=parse_size(hi) if hi else None,
                   include_hidden=bool(getattr(cfg, "include_hidden", False)))

    def _hidden(self, rel: str) -> bool:
        return not self.include_hidden and any(p.startswith(".") for p in rel.split("/") if p)

    def dir_skipped(self, rel_dir: str) -> bool:
        """A folder that isn't entered (ignored, or hidden)."""
        return self._hidden(rel_dir) or self._ign.match(rel_dir, True)

    def check(self, rel: str, size: Optional[int] = None) -> str:
        """'' when taken; else 'type', 'ignored', 'hidden', 'only' or 'size'."""
        rel = rel.strip("/")
        name = rel.rsplit("/", 1)[-1]
        if name.startswith("._") or "." not in name or name.rsplit(".", 1)[-1].lower() not in self.extensions:
            return "type"
        parts = rel.split("/")
        for i in range(1, len(parts)):
            if self.dir_skipped("/".join(parts[:i])):
                return "hidden" if self._hidden("/".join(parts[:i])) else "ignored"
        if self._hidden(rel):
            return "hidden"
        if self._ign.match(rel, False):
            return "ignored"
        if self._only is not None and not self._only.match(rel, False):
            return "only"
        if size is not None:
            if self.min_size is not None and size < self.min_size:
                return "size"
            if self.max_size is not None and size > self.max_size:
                return "size"
        return ""

    def which(self, rel: str, is_dir: bool = False) -> Optional[str]:
        """The pattern that decides a path's fate (the last that matches), for explanations."""
        hit = None
        for raw in self.ignore:
            p = raw.strip()
            if not p or p.startswith("#"):
                continue
            one = Ignore([p.lstrip("!")])
            if one.match(rel, is_dir):
                hit = raw
        return hit

    def rclone_excludes(self) -> List[str]:
        """Folder patterns rclone can skip without listing them (a name at any depth, ending in /): less to list."""
        out = []
        for raw in self.ignore:
            p = raw.strip()
            if not p or p.startswith(("#", "!")):  # (a note, or something taken back: below)
                continue
            if p.startswith(("\\#", "\\!")):
                p = p[1:]
            if p.endswith("/") and "/" not in p[:-1] and not any(c in p for c in "[]{}\\\r"):
                out.append(p[:-1] + "/**")
        if any(p.strip().startswith("!") for p in self.ignore):
            return []  # something taken back: let our own rules decide everything
        return out


def explain(cfg: Any, rel: str, size: Optional[int] = None, options: Optional[Dict[str, Any]] = None) -> Dict[str, Any]:
    """Would a watched folder take this path (relative to the folder)? {taken, reason, why, pattern}."""
    f = FolderFilter.of(cfg, options)
    rel = rel.replace("\\", "/").strip("/")
    reason = f.check(rel, size)
    pattern = None
    if reason == "ignored":
        parts = rel.split("/")
        for i in range(1, len(parts) + 1):
            pattern = f.which("/".join(parts[:i]), is_dir=i < len(parts))
            if pattern:
                break
    if reason == "type":
        why = f"its type isn't one taken ({', '.join(f.extensions[:12])}{'…' if len(f.extensions) > 12 else ''})"
    elif reason == "ignored":
        why = f"the ignore list leaves it out{f' (matches {pattern!r})' if pattern else ''}"
    elif reason == "only":
        why = f"this folder takes only {', '.join(f.only)}"
    elif reason == "size":
        lim = [f"at least {options.get('min_size') if options and options.get('min_size') else getattr(cfg, 'min_size', '')}" if f.min_size else "",
               f"at most {options.get('max_size') if options and options.get('max_size') else getattr(cfg, 'max_size', '')}" if f.max_size else ""]
        why = "its size isn't " + " and ".join(x for x in lim if x)
    elif reason == "hidden":
        why = "a name in its path starts with a dot (hidden files are left out)"
    else:
        why = "it's taken"
    return {"taken": reason == "", "reason": reason, "why": why, "pattern": pattern}
